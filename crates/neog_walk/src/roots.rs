//! Walk roots: explicit paths, `--in` lists, and the implicit `.`.

use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use neog_common::{Diagnostic, InFileDelimiter, InFileSpec, Severity, WalkConfig};

use crate::backend::{EntryStat, stat_from_metadata};
use crate::entries::FileKind;
use crate::shared::{Ancestor, DirTask, Reports, RootInfo, Shared, diagnostic_path};

/// A path to search, before it is looked at.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct RootSpec {
    pub(crate) path: PathBuf,
    /// The walk was given no path, so this is the implicit `.`.
    pub(crate) implicit: bool,
}

/// What a root is.
pub(crate) enum Root {
    /// A directory to walk.
    Dir(Box<DirTask>),
    /// A file, or anything else that is not a directory. It is visited as named.
    File,
    /// Unusable, and already reported.
    Skip,
}

#[cfg(unix)]
pub(crate) fn path_from_bytes(bytes: &[u8]) -> PathBuf {
    use std::ffi::OsString;
    use std::os::unix::ffi::OsStringExt;
    PathBuf::from(OsString::from_vec(bytes.to_vec()))
}

#[cfg(not(unix))]
pub(crate) fn path_from_bytes(bytes: &[u8]) -> PathBuf {
    PathBuf::from(String::from_utf8_lossy(bytes).into_owned())
}

/// Splits the contents of an `--in` or `--in0` file into paths. The terminator after the last
/// path is optional, and an `--in` line may end in CRLF.
pub(crate) fn split_paths(data: &[u8], delimiter: InFileDelimiter) -> Vec<PathBuf> {
    if data.is_empty() {
        return Vec::new();
    }
    let (separator, trims_carriage_return) = match delimiter {
        InFileDelimiter::Newline => (b'\n', true),
        InFileDelimiter::Nul => (0, false),
    };
    let body = data.strip_suffix(&[separator]).unwrap_or(data);
    let paths: Vec<PathBuf> = body
        .split(|&byte| byte == separator)
        .map(|piece| {
            let trimmed = piece.strip_suffix(b"\r").filter(|_| trims_carriage_return);
            path_from_bytes(trimmed.unwrap_or(piece))
        })
        .collect();
    assert!(!paths.is_empty());
    assert!(
        paths.len() <= data.len() + 1,
        "a path takes at least one separator"
    );
    paths
}

fn read_in_file(spec: &InFileSpec) -> io::Result<Vec<u8>> {
    assert!(!spec.path.as_os_str().is_empty(), "an --in list has a name");
    if spec.path.as_os_str() == "-" {
        let mut data = Vec::new();
        io::stdin().lock().read_to_end(&mut data)?;
        Ok(data)
    } else {
        std::fs::read(&spec.path)
    }
}

/// Every root in order: `paths`, then the entries of each `--in` list. A list that cannot be
/// Every root in order: the entries of each `--in` list, then `paths`. A list that cannot be
/// read is reported and contributes nothing. With no root at all, the root is `.`.
///
/// `rg` keeps the position of `--in` among the positional paths; the configuration does not,
/// so the lists come first, which is where they usually are on a command line.
pub(crate) fn collect_roots(cfg: &WalkConfig, sink: Reports<'_>) -> Vec<RootSpec> {
    let named = |path: &PathBuf| RootSpec {
        path: path.clone(),
        implicit: false,
    };
    let mut roots: Vec<RootSpec> = Vec::new();
    for spec in &cfg.in_files {
        match read_in_file(spec) {
            Ok(data) => {
                let listed = split_paths(&data, spec.delimiter);
                roots.extend(listed.iter().map(named));
            }
            Err(error) => {
                let message = error.to_string();
                sink.report(&Diagnostic::with_path(
                    Severity::NonFatal,
                    &spec.path,
                    message,
                ));
            }
        }
    }
    let lists_only = !cfg.in_files.is_empty() && roots.is_empty() && cfg.paths.is_empty();
    if lists_only && !cfg.search_stdin && !sink.has_nonfatal_error() {
        sink.report(&Diagnostic::new(
            Severity::Fatal,
            "when --in or --in0 are used, ripgrep requires at least one path",
        ));
    }
    roots.extend(
        cfg.paths
            .iter()
            .filter(|path| path.as_os_str() != "-")
            .map(named),
    );
    let implicit = cfg.paths.is_empty() && cfg.in_files.is_empty() && !cfg.search_stdin;
    if implicit {
        roots.push(RootSpec {
            path: PathBuf::from("."),
            implicit: true,
        });
    }
    assert!(
        !implicit || roots.len() == 1,
        "no named root means exactly the implicit one"
    );
    assert!(roots.iter().all(|root| root.implicit == implicit));
    roots
}

/// The directories above the root, outermost first, as a chain for loop detection.
fn ancestor_chain(root_path: &Path, root_display: PathBuf, root: EntryStat) -> Arc<Ancestor> {
    assert!(
        !root_display.as_os_str().is_empty(),
        "a message always names the root"
    );
    assert_eq!(root.kind, FileKind::Dir);
    let mut parent: Option<Arc<Ancestor>> = None;
    if let Ok(canonical) = root_path.canonicalize() {
        let above: Vec<&Path> = canonical.ancestors().skip(1).collect();
        for directory in above.into_iter().rev() {
            let Ok(metadata) = std::fs::metadata(directory) else {
                continue;
            };
            let stat = stat_from_metadata(&metadata);
            parent = Some(Arc::new(Ancestor {
                parent,
                dev: stat.dev,
                ino: stat.ino,
                display: directory.to_path_buf(),
            }));
        }
    }
    let chain = Arc::new(Ancestor {
        parent,
        dev: root.dev,
        ino: root.ino,
        display: root_display,
    });
    assert!(
        chain
            .parent
            .as_ref()
            .is_none_or(|above| above.display.is_absolute())
    );
    chain
}

/// Looks at a root. A missing or unreadable root is reported and skipped.
pub(crate) fn resolve_root(shared: &Shared<'_>, spec: &RootSpec) -> Root {
    assert!(!spec.implicit || spec.path == Path::new("."));
    let metadata = match std::fs::metadata(&spec.path) {
        Ok(metadata) => metadata,
        Err(error) => {
            shared.report(&spec.path, &error);
            return Root::Skip;
        }
    };
    if !metadata.is_dir() {
        return Root::File;
    }
    let cfg = shared.cfg;
    let hides_dot = cfg.strip_cwd_prefix && (spec.implicit || spec.path == Path::new("."));
    let path = if hides_dot {
        PathBuf::new()
    } else {
        spec.path.clone()
    };
    let stat = stat_from_metadata(&metadata);
    assert!(
        stat.kind == FileKind::Dir,
        "a directory root has the directory kind"
    );
    let root = Arc::new(RootInfo {
        root_len: path.as_os_str().as_encoded_bytes().len(),
        dev: stat.dev,
        hides_dot,
    });
    let mut warnings = Vec::new();
    let node = shared.ignore.ancestor_node(&spec.path, &mut warnings);
    for warning in &warnings {
        shared.sink.report(warning);
    }
    assert_eq!(hides_dot, path.as_os_str().is_empty());
    let ancestors = cfg
        .follow_symlinks
        .then(|| ancestor_chain(&spec.path, diagnostic_path(&root, &path), stat));
    Root::Dir(Box::new(DirTask {
        path,
        depth: 0,
        node,
        root,
        ancestors,
    }))
}

#[cfg(test)]
mod tests {
    use std::io::Write;
    use std::process::{Command, Stdio};

    use neog_common::ErrorSink;

    use super::*;

    fn paths(data: &[u8], delimiter: InFileDelimiter) -> Vec<String> {
        let listed = split_paths(data, delimiter);
        listed
            .iter()
            .map(|path| path.to_string_lossy().into_owned())
            .collect()
    }

    #[test]
    fn newline_lists_accept_lf_crlf_and_no_final_terminator() {
        use InFileDelimiter::Newline;
        assert_eq!(paths(b"a\nb\n", Newline), ["a", "b"]);
        assert_eq!(paths(b"a\r\nb", Newline), ["a", "b"]);
        assert_eq!(paths(b"a\n\nb\n", Newline), ["a", "", "b"]);
        assert!(paths(b"", Newline).is_empty());
        assert_eq!(paths(b"with space.txt\n", Newline), ["with space.txt"]);
    }

    #[test]
    fn nul_lists_keep_newlines_and_carriage_returns() {
        use InFileDelimiter::Nul;
        assert_eq!(paths(b"a\nb\0c\r\0", Nul), ["a\nb", "c\r"]);
        assert_eq!(paths(b"a\0b", Nul), ["a", "b"]);
        assert!(paths(b"", Nul).is_empty());
    }

    #[cfg(unix)]
    #[test]
    fn invalid_utf8_paths_survive() {
        use std::os::unix::ffi::OsStrExt;
        let listed = split_paths(b"\xFF\xFE\n", InFileDelimiter::Newline);
        assert_eq!(listed[0].as_os_str().as_bytes(), b"\xFF\xFE");
    }

    const CHILD_MARKER: &str = "NEOG_WALK_STDIN_CHILD";

    /// Runs the test body in a child process whose stdin is a pipe that the parent fills.
    #[test]
    fn a_path_of_dash_reads_the_list_from_standard_input() {
        if std::env::var_os(CHILD_MARKER).is_some() {
            let cfg = WalkConfig {
                paths: vec![PathBuf::from("first")],
                in_files: vec![InFileSpec {
                    path: PathBuf::from("-"),
                    delimiter: InFileDelimiter::Newline,
                }],
                ..WalkConfig::default()
            };
            let sink = ErrorSink::new(true);
            let roots = collect_roots(&cfg, Reports::from(&sink));
            let found: Vec<&Path> = roots.iter().map(|root| root.path.as_path()).collect();
            assert_eq!(
                found,
                [Path::new("a b"), Path::new("c"), Path::new("first")]
            );
            assert!(roots.iter().all(|root| !root.implicit));
            return;
        }
        let name = "roots::tests::a_path_of_dash_reads_the_list_from_standard_input";
        let mut child = Command::new(std::env::current_exe().unwrap())
            .args([name, "--exact", "--test-threads=1"])
            .env(CHILD_MARKER, "1")
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::inherit())
            .spawn()
            .unwrap();
        child.stdin.take().unwrap().write_all(b"a b\nc\n").unwrap();
        assert!(child.wait().unwrap().success());
    }
}
