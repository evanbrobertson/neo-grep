//! Patterns and paths: what to search for and where, including every use of stdin.

use std::io::Read;
use std::path::{Path, PathBuf};

use neog_common::{InFileDelimiter, InFileSpec};

use crate::env::CliEnv;
use crate::error::ParseError;
use crate::low::{LowArgs, Mode, PatternSource};

/// Stdin can be read once. Whoever reads it first owns it.
#[derive(Debug, Default)]
pub(crate) struct StdinOwner {
    consumed: bool,
}

impl StdinOwner {
    fn take(&mut self, reader: &str) -> Result<(), ParseError> {
        assert!(!reader.is_empty(), "the message names who reads");
        if self.consumed {
            return Err(ParseError::new(format!(
                "attempted to read {reader} from stdin: stdin has already been consumed"
            )));
        }
        self.consumed = true;
        assert!(self.consumed, "the next reader is refused");
        Ok(())
    }
}

/// The search targets once the pattern has been taken off the positionals.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct ResolvedPaths {
    pub paths: Vec<PathBuf>,
    pub search_stdin: bool,
    /// The paths are the default `.`.
    pub implicit_cwd: bool,
    /// The only thing to search is one file or stdin, so paths are not printed by default.
    pub is_one_file: bool,
    /// The only thing to search is stdin.
    pub is_only_stdin: bool,
}

/// Splits pattern-file contents into lines. A line ends at `\n`, and a `\r` before it goes
/// too. The empty file has no patterns, and one blank line is one empty pattern.
fn split_pattern_lines(contents: &[u8]) -> Result<Vec<String>, String> {
    let body = contents.strip_suffix(b"\n").unwrap_or(contents);
    assert!(body.len() <= contents.len());
    if contents.is_empty() {
        return Ok(Vec::new());
    }
    let mut patterns = Vec::new();
    for (index, line) in body.split(|byte| *byte == b'\n').enumerate() {
        let line = line.strip_suffix(b"\r").unwrap_or(line);
        let text = std::str::from_utf8(line).map_err(|error| {
            format!(
                "{}: found invalid UTF-8 in pattern at byte offset {} (disable Unicode mode \
                 and use hex escape sequences to match arbitrary bytes in a pattern, e.g., \
                 '(?-u)\\xFF')",
                index + 1,
                error.valid_up_to()
            )
        })?;
        patterns.push(text.to_owned());
    }
    assert!(patterns.len() <= contents.len() + 1);
    assert!(
        !patterns.is_empty(),
        "a non-empty file holds at least one line"
    );
    Ok(patterns)
}

/// Reads every pattern from `input`, which stands for stdin and may be read only once.
fn read_stdin_patterns(
    input: &mut dyn Read,
    stdin: &mut StdinOwner,
) -> Result<Vec<String>, ParseError> {
    stdin.take("patterns")?;
    assert!(stdin.consumed, "from here on stdin is spoken for");
    let mut buffer = Vec::new();
    input
        .read_to_end(&mut buffer)
        .map_err(|error| ParseError::new(format!("error reading from stdin: {error}")))?;
    let patterns = split_pattern_lines(&buffer)
        .map_err(|detail| ParseError::new(format!("<stdin>: {detail}")))?;
    assert_eq!(
        buffer.is_empty(),
        patterns.is_empty(),
        "no bytes, no patterns"
    );
    Ok(patterns)
}

fn read_pattern_file(path: &Path, stdin: &mut StdinOwner) -> Result<Vec<String>, ParseError> {
    assert!(!path.as_os_str().is_empty());
    if path == Path::new("-") {
        return read_stdin_patterns(&mut std::io::stdin().lock(), stdin);
    }
    let mut file = std::fs::File::open(path)
        .map_err(|error| ParseError::new(format!("{}: {error}", path.display())))?;
    let mut contents = Vec::new();
    // `rg` words a failed read without a space after the colon.
    std::io::Read::read_to_end(&mut file, &mut contents)
        .map_err(|error| ParseError::new(format!("{}:{error}", path.display())))?;
    let patterns = split_pattern_lines(&contents)
        .map_err(|detail| ParseError::new(format!("{}: {detail}", path.display())))?;
    assert_eq!(
        contents.is_empty(),
        patterns.is_empty(),
        "no bytes, no patterns"
    );
    Ok(patterns)
}

/// The patterns, in order and without repeats. With no `-e` or `-f`, the first positional
/// is the pattern. Modes that do not search take none.
pub(crate) fn resolve_patterns(
    low: &mut LowArgs,
    stdin: &mut StdinOwner,
) -> Result<Vec<String>, ParseError> {
    if !matches!(low.mode, Mode::Search(_)) {
        return Ok(Vec::new());
    }
    assert!(!matches!(low.mode, Mode::Files | Mode::Types));
    if low.patterns.is_empty() {
        if low.positional.is_empty() {
            return Err(ParseError::new(
                "ripgrep requires at least one pattern to execute a search",
            ));
        }
        let pattern = low.positional.remove(0);
        let text = pattern
            .to_str()
            .ok_or_else(|| ParseError::new("pattern given is not valid UTF-8"))?;
        return Ok(vec![text.to_owned()]);
    }
    let mut patterns: Vec<String> = Vec::with_capacity(low.patterns.len());
    for source in std::mem::take(&mut low.patterns) {
        let found = match source {
            PatternSource::Regexp(pattern) => vec![pattern],
            PatternSource::File(path) => read_pattern_file(&path, stdin)?,
        };
        for pattern in found {
            if !patterns.contains(&pattern) {
                patterns.push(pattern);
            }
        }
    }
    assert!(low.patterns.is_empty(), "every source was consumed");
    assert!(
        patterns
            .iter()
            .enumerate()
            .all(|(at, one)| !patterns[..at].contains(one))
    );
    Ok(patterns)
}

/// Up to `limit` entries of an `--in` or `--in0` list, or `None` when the list cannot be
/// read ahead (stdin). An unreadable list yields no entries; the walker reports it.
fn peek_in_file(spec: &InFileSpec, limit: usize) -> Option<Vec<PathBuf>> {
    assert!(limit >= 1);
    if spec.path == Path::new("-") {
        return None;
    }
    let contents = std::fs::read(&spec.path).unwrap_or_default();
    let delimiter = match spec.delimiter {
        InFileDelimiter::Newline => b'\n',
        InFileDelimiter::Nul => b'\0',
    };
    let entries = contents
        .split(|byte| *byte == delimiter)
        .map(|entry| match spec.delimiter {
            InFileDelimiter::Newline => entry.strip_suffix(b"\r").unwrap_or(entry),
            InFileDelimiter::Nul => entry,
        })
        .filter(|entry| !entry.is_empty())
        .take(limit)
        .map(|entry| PathBuf::from(crate::values::os_from_bytes(entry)))
        .collect::<Vec<PathBuf>>();
    assert!(entries.len() <= limit);
    assert!(entries.iter().all(|entry| !entry.as_os_str().is_empty()));
    Some(entries)
}

/// True when the explicit targets are one file or stdin: one path that is not a directory.
fn targets_one_file(positional: &[PathBuf], in_files: &[InFileSpec]) -> bool {
    let mut entries: Vec<PathBuf> = positional.iter().take(2).cloned().collect();
    assert!(entries.len() <= 2);
    for spec in in_files {
        if entries.len() > 1 {
            break;
        }
        match peek_in_file(spec, 2) {
            Some(found) => entries.extend(found),
            None => entries.extend([PathBuf::from("-"), PathBuf::from("-")]),
        }
    }
    assert!(
        entries.len() <= 4,
        "at most two from the paths and two from each list"
    );
    match entries.as_slice() {
        [only] => only == Path::new("-") || !only.is_dir(),
        _ => false,
    }
}

/// Settles what to search. A `-` path is stdin. With no path and no list, a readable stdin
/// is searched in a search, and the current directory otherwise.
pub(crate) fn resolve_paths(
    low: &mut LowArgs,
    env: &CliEnv,
    stdin: &mut StdinOwner,
) -> Result<ResolvedPaths, ParseError> {
    let positional: Vec<PathBuf> = std::mem::take(&mut low.positional)
        .into_iter()
        .map(PathBuf::from)
        .collect();
    assert!(low.patterns.is_empty(), "patterns are resolved first");
    let in_files = &low.walk.in_files;
    for spec in in_files.iter().filter(|spec| spec.path == Path::new("-")) {
        let flag = if spec.delimiter == InFileDelimiter::Nul {
            "--in0"
        } else {
            "--in"
        };
        stdin.take(flag)?;
    }
    if !positional.is_empty() || !in_files.is_empty() {
        let is_one_file = targets_one_file(&positional, in_files);
        let has_dash = positional.iter().any(|path| path == Path::new("-"));
        if has_dash && stdin.consumed {
            return Err(ParseError::new(
                "error: attempted to read from stdin: stdin has already been consumed",
            ));
        }
        let paths: Vec<PathBuf> = positional
            .into_iter()
            .filter(|path| path != Path::new("-"))
            .collect();
        let is_only_stdin = has_dash && paths.is_empty() && in_files.is_empty();
        assert!(!is_only_stdin || is_one_file, "stdin alone is one file");
        assert!(paths.iter().all(|path| path != Path::new("-")));
        return Ok(ResolvedPaths {
            paths,
            search_stdin: has_dash,
            implicit_cwd: false,
            is_one_file,
            is_only_stdin,
        });
    }
    let use_stdin =
        env.is_stdin_readable_pipe && !stdin.consumed && matches!(low.mode, Mode::Search(_));
    assert!(!use_stdin || !stdin.consumed);
    assert!(in_files.is_empty());
    Ok(ResolvedPaths {
        paths: if use_stdin {
            Vec::new()
        } else {
            vec![PathBuf::from(".")]
        },
        search_stdin: use_stdin,
        implicit_cwd: !use_stdin,
        is_one_file: use_stdin,
        is_only_stdin: use_stdin,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stdin_patterns_are_read_once() {
        let mut owner = StdinOwner::default();
        let mut input: &[u8] = b"foo\nbar\n";
        assert_eq!(
            read_stdin_patterns(&mut input, &mut owner).unwrap(),
            ["foo", "bar"]
        );
        let mut again: &[u8] = b"baz\n";
        let error = read_stdin_patterns(&mut again, &mut owner).unwrap_err();
        assert!(error.message.contains("already been consumed"), "{error}");
    }

    #[test]
    fn pattern_files_split_like_rg() {
        let lines = |text: &[u8]| split_pattern_lines(text).unwrap();
        assert_eq!(lines(b""), Vec::<String>::new());
        assert_eq!(lines(b"\n"), [""]);
        assert_eq!(lines(b"a\n"), ["a"]);
        assert_eq!(lines(b"a\nb"), ["a", "b"]);
        assert_eq!(lines(b"a\r\nb\r\n"), ["a", "b"]);
        assert_eq!(lines(b"foo\n\nbar\n"), ["foo", "", "bar"]);
        assert!(
            split_pattern_lines(b"ok\n\xff\n")
                .unwrap_err()
                .contains("2: found invalid")
        );
    }
}
