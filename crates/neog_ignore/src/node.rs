//! The ignore hierarchy: one immutable [`IgnoreNode`] per directory that holds ignore files.
//!
//! A node points at its parent and owns the rules of its own directory, so a worker that
//! enters a subdirectory pays one reference-count increment and shares everything else. Nothing
//! is locked. A directory with no ignore file and no `.git` reuses its parent's node.

use std::io::ErrorKind;
use std::path::Path;
use std::sync::Arc;

use neog_common::limits::MAX_WALK_DEPTH;
use neog_common::{Diagnostic, IgnoreFlags, Severity, WalkConfig};

use crate::ends::EndFilter;
use crate::error::IgnoreError;
use crate::global::IgnoreEnv;
use crate::overrides::Overrides;
use crate::ruleset::RuleSet;
use crate::types::TypeMatcher;

/// Precedence of command-line globs and file types. Lower numbers win.
pub const LEVEL_CLI: u8 = 1;
/// Precedence of `.rgignore`.
pub const LEVEL_RGIGNORE: u8 = 2;
/// Precedence of `.ignore`.
pub const LEVEL_IGNORE: u8 = 3;
/// Precedence of `.gitignore`.
pub const LEVEL_GITIGNORE: u8 = 4;
/// Precedence of `.git/info/exclude`.
pub const LEVEL_EXCLUDE: u8 = 5;
/// Precedence of the global gitignore.
pub const LEVEL_GLOBAL: u8 = 6;
/// Precedence of `--ignore-file`.
pub const LEVEL_EXPLICIT: u8 = 7;
/// Precedence of the hidden-file rule.
pub const LEVEL_HIDDEN: u8 = 8;

/// Which special names `getdents64` showed in a directory.
///
/// A node opens an ignore file only when its flag is set, so a directory without one costs no
/// failed `open`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct SeenFlags(u8);

impl SeenFlags {
    /// A `.rgignore` entry.
    pub const RGIGNORE: Self = Self(1);
    /// An `.ignore` entry.
    pub const IGNORE: Self = Self(2);
    /// A `.gitignore` entry.
    pub const GITIGNORE: Self = Self(4);
    /// A `.git` entry, whether a directory or a `gitdir:` file.
    pub const GIT: Self = Self(8);

    /// No flag set.
    pub const fn empty() -> Self {
        Self(0)
    }

    /// The flag for `name`, if it is one of the four special names.
    pub fn from_name(name: &[u8]) -> Option<Self> {
        let flag = match name {
            b".gitignore" => Some(Self::GITIGNORE),
            b".ignore" => Some(Self::IGNORE),
            b".rgignore" => Some(Self::RGIGNORE),
            b".git" => Some(Self::GIT),
            _ => None,
        };
        assert!(
            flag.is_none_or(|found| found.0.is_power_of_two()),
            "one flag per name"
        );
        assert!(flag.is_none() || name.starts_with(b"."));
        flag
    }

    /// True when every flag in `other` is set.
    pub const fn contains(self, other: Self) -> bool {
        self.0 & other.0 == other.0
    }

    /// Sets the flags in `other`.
    pub fn insert(&mut self, other: Self) {
        self.0 |= other.0;
    }

    /// True when no flag is set.
    pub const fn is_empty(self) -> bool {
        self.0 == 0
    }
}

/// How a node finds the path of an entry relative to its own directory.
#[derive(Debug)]
pub(crate) enum Anchor {
    /// The node's directory is this many components below the walk root.
    Below(u32),
    /// The node's directory is above the walk root. `tail` is the path from it to the root.
    Above(Box<[u8]>),
}

/// State that every node shares.
#[derive(Debug)]
pub(crate) struct Shared {
    pub(crate) flags: IgnoreFlags,
    pub(crate) overrides: Overrides,
    pub(crate) types: TypeMatcher,
    pub(crate) global: Option<RuleSet>,
    pub(crate) explicit: Vec<RuleSet>,
    pub(crate) hide_hidden: bool,
    pub(crate) has_cli_path_rules: bool,
    /// No command-line glob and no `-t`/`-T` is active, so only ignore files and the hidden
    /// rule decide.
    pub(crate) cli_rules_free: bool,
    /// The endings a name can have and match the global gitignore or an `--ignore-file`.
    pub(crate) outer_ends: EndFilter,
}

/// The rules and git state of one directory.
#[derive(Debug)]
pub struct IgnoreNode {
    pub(crate) shared: Arc<Shared>,
    pub(crate) parent: Option<Arc<IgnoreNode>>,
    pub(crate) anchor: Anchor,
    /// `.rgignore`, `.ignore`, `.gitignore`, `.git/info/exclude`, in that order.
    pub(crate) local: [Option<Box<RuleSet>>; 4],
    pub(crate) has_git: bool,
    pub(crate) any_git: bool,
    pub(crate) has_path_rules: bool,
    /// The endings a name can have and match a rule on this chain or in the shared sources.
    pub(crate) ends: EndFilter,
}

/// Which local sources to read, and whether the directory is a git repository.
struct Wanted {
    read: [bool; 4],
    has_git: bool,
}

impl Wanted {
    fn none(has_git: bool) -> Self {
        Self {
            read: [false; 4],
            has_git,
        }
    }

    fn is_empty(&self) -> bool {
        !self.has_git && !self.read.iter().any(|&want| want)
    }
}

/// The compiled command line and the global state. Build one per run.
#[derive(Debug)]
pub struct IgnoreRoot {
    shared: Arc<Shared>,
    warnings: Vec<Diagnostic>,
}

/// Reads one ignore file. A missing file is not an error unless `report_missing`.
fn read_rules(
    path: &Path,
    case_insensitive: bool,
    report_missing: bool,
    warnings: &mut Vec<Diagnostic>,
) -> Option<RuleSet> {
    assert!(!path.as_os_str().is_empty(), "an ignore file has a path");
    match std::fs::read(path) {
        Ok(contents) => {
            let (set, messages) = RuleSet::from_ignore_file(&contents, case_insensitive);
            assert!(
                messages.len() <= contents.len() + 1,
                "a message needs a line"
            );
            for message in messages {
                warnings.push(Diagnostic::with_path(Severity::Warning, path, message));
            }
            (!set.is_empty()).then_some(set)
        }
        Err(error) => {
            let absent = matches!(error.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory);
            if report_missing || !absent {
                let message = error.to_string();
                warnings.push(Diagnostic::with_path(Severity::Warning, path, message));
            }
            None
        }
    }
}

/// `rg` looks for `.git` whenever a git source is on, and `require_git` only decides whether a
/// chain without one may use `.gitignore`.
fn git_state_is_probed(flags: &IgnoreFlags) -> bool {
    flags.vcs || flags.exclude || flags.global
}

impl IgnoreRoot {
    /// Compiles the globs, types, global gitignore, and `--ignore-file` sources of `config`.
    pub fn new(config: &WalkConfig, env: &IgnoreEnv) -> Result<Self, IgnoreError> {
        let flags = config.ignore_flags;
        let cwd = std::env::current_dir().unwrap_or_default();
        let cwd = cwd.as_os_str().as_encoded_bytes();
        let overrides = Overrides::new(&config.globs, cwd)?;
        let types = TypeMatcher::new(&config.types)?;
        let mut warnings = Vec::new();
        let global = env
            .global_ignore_path()
            .filter(|_| flags.global)
            .and_then(|path| read_rules(&path, flags.case_insensitive, false, &mut warnings));
        let mut explicit = Vec::new();
        for path in config.ignore_files.iter().filter(|_| flags.custom_files) {
            let rules = read_rules(path, flags.case_insensitive, true, &mut warnings);
            explicit.extend(rules);
        }
        let has_cli_path_rules = overrides.has_path_rules()
            || global.as_ref().is_some_and(RuleSet::has_path_rules)
            || explicit.iter().any(RuleSet::has_path_rules);
        assert!(explicit.len() <= config.ignore_files.len());
        assert!(global.is_none() || flags.global);
        let mut outer_ends = EndFilter::EMPTY;
        for set in global.iter().chain(&explicit) {
            outer_ends.union(&set.ends());
        }
        let shared = Arc::new(Shared {
            flags,
            cli_rules_free: overrides.is_empty() && types.is_empty(),
            outer_ends,
            overrides,
            types,
            global,
            explicit,
            hide_hidden: !config.hidden,
            has_cli_path_rules,
        });
        Ok(Self { shared, warnings })
    }

    /// Messages from startup: unreadable `--ignore-file` paths and bad globs inside them.
    pub fn warnings(&self) -> &[Diagnostic] {
        &self.warnings
    }

    /// The node that holds no local rules: command-line rules only.
    pub fn base_node(&self) -> Arc<IgnoreNode> {
        assert!(Arc::strong_count(&self.shared) >= 1);
        let node = Arc::new(IgnoreNode {
            shared: Arc::clone(&self.shared),
            parent: None,
            anchor: Anchor::Below(0),
            local: [None, None, None, None],
            has_git: false,
            any_git: !self.shared.flags.require_git,
            has_path_rules: self.shared.has_cli_path_rules,
            ends: self.shared.outer_ends,
        });
        assert!(node.parent.is_none() && node.local.iter().all(Option::is_none));
        node
    }

    /// The node for the parent chain of the walk root `dir`: every ignore file from the
    /// filesystem root down to the parent of `dir`, and the `.git` state of each. The walk root
    /// itself is added later, by [`IgnoreNode::child_for_dir`].
    ///
    /// This is the one place that probes for files, once per walk root.
    pub fn ancestor_node(&self, dir: &Path, warnings: &mut Vec<Diagnostic>) -> Arc<IgnoreNode> {
        let base = self.base_node();
        let flags = &self.shared.flags;
        if !flags.parent && !git_state_is_probed(flags) {
            return base;
        }
        let Ok(canonical) = dir.canonicalize() else {
            return base;
        };
        assert!(canonical.is_absolute(), "canonical paths are absolute");
        let mut node = base;
        let ancestors: Vec<&Path> = canonical.ancestors().skip(1).collect();
        for ancestor in ancestors.into_iter().rev() {
            let tail = canonical.strip_prefix(ancestor).unwrap_or(&canonical);
            let tail = tail.as_os_str().as_encoded_bytes().into();
            assert!(ancestor.is_absolute());
            node = node.ancestor_child(ancestor, Anchor::Above(tail), warnings);
        }
        node
    }
}

impl IgnoreNode {
    /// True when any rule on the chain needs the entry's path, not only its name.
    pub fn has_path_rules(&self) -> bool {
        self.has_path_rules
    }

    /// True when the chain holds a `.git` entry or git is not required.
    pub fn any_git(&self) -> bool {
        self.any_git
    }

    fn wanted(&self, seen: SeenFlags, has_git: bool, load_vcs: bool, probing: bool) -> Wanted {
        let flags = &self.shared.flags;
        let present = |flag: SeenFlags| probing || seen.contains(flag);
        let read = [
            present(SeenFlags::RGIGNORE) && flags.rgignore && flags.dot,
            present(SeenFlags::IGNORE) && flags.dot,
            present(SeenFlags::GITIGNORE) && flags.vcs && load_vcs,
            has_git && flags.exclude,
        ];
        assert!(
            !read[2] || load_vcs,
            ".gitignore is read only where git applies"
        );
        assert!(
            !read[3] || has_git,
            "the exclude file belongs to a repository"
        );
        Wanted { read, has_git }
    }

    fn make_child(
        self: &Arc<Self>,
        dir: &Path,
        anchor: Anchor,
        wanted: &Wanted,
        warnings: &mut Vec<Diagnostic>,
    ) -> Arc<Self> {
        assert!(
            !wanted.is_empty(),
            "a node is made only when there is something to keep"
        );
        let case_insensitive = self.shared.flags.case_insensitive;
        let names = [".rgignore", ".ignore", ".gitignore", ".git/info/exclude"];
        let mut local = [None, None, None, None];
        for (slot, name) in names.iter().enumerate() {
            if wanted.read[slot] {
                let rules = read_rules(&dir.join(name), case_insensitive, false, warnings);
                local[slot] = rules.map(Box::new);
            }
        }
        let local_paths = local.iter().flatten().any(|set| set.has_path_rules());
        assert!(local.iter().flatten().all(|set| !set.is_empty()));
        let mut ends = self.ends;
        for set in local.iter().flatten() {
            ends.union(&set.ends());
        }
        Arc::new(Self {
            shared: Arc::clone(&self.shared),
            parent: Some(Arc::clone(self)),
            anchor,
            has_git: wanted.has_git,
            any_git: !self.shared.flags.require_git || self.any_git || wanted.has_git,
            has_path_rules: local_paths || self.has_path_rules,
            ends,
            local,
        })
    }

    /// The node for the child directory `dir`, `depth` components below the walk root.
    ///
    /// `seen` says which special names its listing held. Only those files are opened. A
    /// directory with none of them and no `.git` returns this node.
    pub fn child_for_dir(
        self: &Arc<Self>,
        dir: &Path,
        depth: u32,
        seen: SeenFlags,
        warnings: &mut Vec<Diagnostic>,
    ) -> Arc<Self> {
        assert!(usize::try_from(depth).is_ok_and(|deep| deep <= MAX_WALK_DEPTH + 1));
        let flags = &self.shared.flags;
        let has_git = seen.contains(SeenFlags::GIT) && git_state_is_probed(flags);
        let load_vcs = !flags.require_git || self.any_git || has_git;
        let wanted = self.wanted(seen, has_git, load_vcs, false);
        if wanted.is_empty() {
            assert!(!has_git && !wanted.has_git);
            return Arc::clone(self);
        }
        self.make_child(dir, Anchor::Below(depth), &wanted, warnings)
    }

    /// An ancestor of the walk root. It has no listing, so it probes for each file.
    fn ancestor_child(
        self: &Arc<Self>,
        dir: &Path,
        anchor: Anchor,
        warnings: &mut Vec<Diagnostic>,
    ) -> Arc<Self> {
        assert!(dir.is_absolute(), "ancestors are canonical");
        let flags = &self.shared.flags;
        let has_git = flags.vcs && std::fs::metadata(dir.join(".git")).is_ok();
        let load_vcs = !flags.require_git || self.any_git || has_git;
        let mut wanted = self.wanted(SeenFlags::empty(), has_git, load_vcs, flags.parent);
        if !flags.parent {
            wanted = Wanted::none(has_git);
        }
        assert!(flags.parent || !wanted.read.iter().any(|&read| read));
        if wanted.is_empty() {
            return Arc::clone(self);
        }
        self.make_child(dir, anchor, &wanted, warnings)
    }
}

const _: () = assert!(std::mem::size_of::<IgnoreNode>() <= 256);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn seen_flags_name_the_four_special_entries() {
        let mut seen = SeenFlags::empty();
        assert!(seen.is_empty());
        for (name, flag) in [
            (&b".rgignore"[..], SeenFlags::RGIGNORE),
            (b".ignore", SeenFlags::IGNORE),
            (b".gitignore", SeenFlags::GITIGNORE),
            (b".git", SeenFlags::GIT),
        ] {
            assert_eq!(SeenFlags::from_name(name), Some(flag));
            assert!(!seen.contains(flag));
            seen.insert(flag);
            assert!(seen.contains(flag));
        }
        assert_eq!(SeenFlags::from_name(b".gitattributes"), None);
        assert_eq!(SeenFlags::from_name(b"gitignore"), None);
    }

    #[test]
    fn levels_are_ordered_by_precedence() {
        let levels = [
            LEVEL_CLI,
            LEVEL_RGIGNORE,
            LEVEL_IGNORE,
            LEVEL_GITIGNORE,
            LEVEL_EXCLUDE,
            LEVEL_GLOBAL,
            LEVEL_EXPLICIT,
            LEVEL_HIDDEN,
        ];
        assert!(levels.windows(2).all(|pair| pair[0] < pair[1]));
    }
}
