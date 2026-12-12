//! `-g`, `--iglob`, `-G`, and `--glob-not`: command-line globs that beat every ignore file.
//!
//! A glob without `!` includes a match, and a glob with `!` excludes it. This is the inverse of
//! a gitignore line. When any including glob exists, a file that matches no glob is excluded,
//! but a directory that matches none is left alone, so the walk can still reach the files
//! inside it.

use neog_common::GlobPattern;

use crate::error::IgnoreError;
use crate::ruleset::{RuleSet, RuleSetBuilder, Verdict, parse_line};

/// The compiled command-line globs.
#[derive(Debug, Default)]
pub struct Overrides {
    rules: RuleSet,
    includes: usize,
    cwd: Vec<u8>,
}

/// `display` without a leading `./`, and without `cwd` when it starts with it.
fn relativize<'a>(display: &'a [u8], cwd: &[u8]) -> &'a [u8] {
    assert!(
        !cwd.ends_with(b"/") || cwd == b"/",
        "the working directory has no trailing slash"
    );
    let display = display.strip_prefix(b"./").unwrap_or(display);
    if cwd.is_empty() || !display.contains(&b'/') {
        return display;
    }
    let relative = match display.strip_prefix(cwd) {
        Some(rest) if rest.first() == Some(&b'/') => &rest[1..],
        _ => display,
    };
    assert!(relative.len() <= display.len());
    relative
}

impl Overrides {
    /// Compiles `globs`. `cwd` is the working directory, which anchors absolute paths.
    pub fn new(globs: &[GlobPattern], cwd: &[u8]) -> Result<Self, IgnoreError> {
        let mut builder = RuleSetBuilder::new();
        let mut includes = 0;
        for glob in globs {
            if let Some(spec) = parse_line(&glob.pattern) {
                includes += usize::from(!spec.negated);
                builder.add_spec(&spec, glob.case_insensitive)?;
            }
        }
        let cwd = cwd.strip_suffix(b"/").unwrap_or(cwd).to_vec();
        assert!(includes <= globs.len());
        assert!(builder.len() <= globs.len());
        Ok(Self {
            rules: builder.build(),
            includes,
            cwd,
        })
    }

    /// True when no glob was given.
    pub fn is_empty(&self) -> bool {
        self.rules.is_empty()
    }

    /// True when some glob needs the path, not just the entry name.
    pub fn has_path_rules(&self) -> bool {
        self.rules.has_path_rules()
    }

    pub(crate) fn matched(&self, name: &[u8], display: &[u8], is_dir: bool) -> Option<Verdict> {
        if self.rules.is_empty() {
            assert_eq!(self.includes, 0, "an include glob is a rule");
            return None;
        }
        assert!(display.is_empty() || display.ends_with(name));
        let path = relativize(display, &self.cwd);
        match self.rules.find(name, Some(path), is_dir) {
            Some(hit) if hit.is_negated => Some(Verdict::Ignore),
            Some(_) => Some(Verdict::Whitelist),
            None if self.includes > 0 && !is_dir => Some(Verdict::Ignore),
            None => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn globs(patterns: &[&str]) -> Overrides {
        let list: Vec<GlobPattern> = patterns
            .iter()
            .map(|&pattern| GlobPattern {
                pattern: pattern.to_owned(),
                case_insensitive: false,
            })
            .collect();
        Overrides::new(&list, b"/work/proj").unwrap()
    }

    fn verdict(overrides: &Overrides, path: &str, is_dir: bool) -> Option<Verdict> {
        let name = path.rsplit('/').next().unwrap();
        overrides.matched(name.as_bytes(), path.as_bytes(), is_dir)
    }

    #[test]
    fn include_globs_keep_matches_and_drop_other_files_but_not_directories() {
        let overrides = globs(&["*.rs"]);
        assert_eq!(verdict(&overrides, "a.rs", false), Some(Verdict::Whitelist));
        assert_eq!(verdict(&overrides, "a.py", false), Some(Verdict::Ignore));
        assert_eq!(verdict(&overrides, "src", true), None);
        assert_eq!(
            verdict(&overrides, "src/a.rs", false),
            Some(Verdict::Whitelist)
        );
    }

    #[test]
    fn exclude_globs_prune_directories() {
        let overrides = globs(&["!target"]);
        assert_eq!(verdict(&overrides, "target", true), Some(Verdict::Ignore));
        assert_eq!(
            verdict(&overrides, "a/target", false),
            Some(Verdict::Ignore)
        );
        assert_eq!(verdict(&overrides, "src", true), None);
        assert_eq!(verdict(&overrides, "a.rs", false), None);
    }

    #[test]
    fn last_glob_wins() {
        let overrides = globs(&["*.rs", "!gen.rs", "gen.rs"]);
        assert_eq!(
            verdict(&overrides, "gen.rs", false),
            Some(Verdict::Whitelist)
        );
        let overrides = globs(&["*.rs", "!gen.rs"]);
        assert_eq!(verdict(&overrides, "gen.rs", false), Some(Verdict::Ignore));
    }

    #[test]
    fn path_globs_match_relative_to_the_working_directory() {
        let overrides = globs(&["src/*.rs"]);
        assert!(overrides.has_path_rules());
        assert_eq!(
            verdict(&overrides, "./src/a.rs", false),
            Some(Verdict::Whitelist)
        );
        assert_eq!(
            verdict(&overrides, "src/sub/a.rs", false),
            Some(Verdict::Ignore)
        );
        let absolute = verdict(&overrides, "/work/proj/src/a.rs", false);
        assert_eq!(absolute, Some(Verdict::Whitelist));
        let elsewhere = verdict(&overrides, "/work/projx/src/a.rs", false);
        assert_eq!(elsewhere, Some(Verdict::Ignore));
    }

    #[test]
    fn case_insensitive_globs() {
        let list = [GlobPattern {
            pattern: "*.MD".to_owned(),
            case_insensitive: true,
        }];
        let overrides = Overrides::new(&list, b"/").unwrap();
        assert_eq!(verdict(&overrides, "x.md", false), Some(Verdict::Whitelist));
    }

    #[test]
    fn empty_set_matches_nothing() {
        let overrides = globs(&[]);
        assert!(overrides.is_empty());
        assert_eq!(verdict(&overrides, "a", false), None);
    }

    #[test]
    fn bad_glob_is_an_error() {
        let list = [GlobPattern {
            pattern: "[".to_owned(),
            case_insensitive: false,
        }];
        assert!(matches!(
            Overrides::new(&list, b"/"),
            Err(IgnoreError::Glob(_))
        ));
    }
}
