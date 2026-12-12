//! External programs that feed the search: decompressors for `-z` and the `--pre` command.
//!
//! Both match `rg 16.0.0`. A file is decompressed when its extension names a format, or else
//! when its first bytes do. `--pre` runs the command with the path as its argument and the
//! file as its standard input. If a decompressor is not installed the file is searched as it
//! is.

use std::fs::File;
use std::io::{self, BufReader, Read};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdout, Command, Stdio};

use neog_common::{GlobPattern, SearchConfig, SearchTarget};
use neog_ignore::Glob;

/// The dashes `rg` draws around the standard error of a failed child.
const RULE: &str =
    "-------------------------------------------------------------------------------";

/// The bytes needed to tell every format apart.
const MAGIC_BYTES_MAX: usize = 6;

/// A decompressor and the arguments that make it write the plain text to stdout.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tool {
    Gzip,
    Bzip2,
    Xz,
    Lzma,
    Lz4,
    Brotli,
    Zstd,
    Uncompress,
}

impl Tool {
    pub fn program(self) -> &'static str {
        match self {
            Self::Gzip => "gzip",
            Self::Bzip2 => "bzip2",
            Self::Xz | Self::Lzma => "xz",
            Self::Lz4 => "lz4",
            Self::Brotli => "brotli",
            Self::Zstd => "zstd",
            Self::Uncompress => "uncompress",
        }
    }

    pub fn arguments(self) -> &'static [&'static str] {
        match self {
            Self::Gzip | Self::Bzip2 | Self::Xz | Self::Lz4 | Self::Brotli => &["-d", "-c"],
            Self::Lzma => &["--format=lzma", "-d", "-c"],
            Self::Zstd => &["-q", "-d", "-c"],
            Self::Uncompress => &["-c"],
        }
    }

    /// The tool for a file name's extension. `rg` compares extensions exactly.
    pub fn from_extension(path: &Path) -> Option<Self> {
        let extension = path.extension()?.to_string_lossy();
        let tool = match &*extension {
            "gz" | "tgz" => Self::Gzip,
            "bz2" | "tbz2" => Self::Bzip2,
            "xz" | "txz" => Self::Xz,
            "lzma" => Self::Lzma,
            "lz4" => Self::Lz4,
            "br" => Self::Brotli,
            "zst" | "zstd" => Self::Zstd,
            "Z" => Self::Uncompress,
            _ => return None,
        };
        assert!(!tool.arguments().is_empty());
        Some(tool)
    }

    /// The tool for a file's first bytes.
    pub fn from_magic(head: &[u8]) -> Option<Self> {
        assert!(head.len() <= MAGIC_BYTES_MAX);
        let tool = if head.starts_with(&[0x1f, 0x8b]) {
            Self::Gzip
        } else if head.starts_with(b"BZh") {
            Self::Bzip2
        } else if head.starts_with(&[0xfd, b'7', b'z', b'X', b'Z', 0x00]) {
            Self::Xz
        } else if head.starts_with(&[0x04, 0x22, 0x4d, 0x18]) {
            Self::Lz4
        } else if head.starts_with(&[0x28, 0xb5, 0x2f, 0xfd]) {
            Self::Zstd
        } else if head.starts_with(&[0x1f, 0x9d]) {
            Self::Uncompress
        } else {
            return None;
        };
        Some(tool)
    }
}

/// How one file reaches the search.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Route {
    /// Read the file.
    Direct,
    /// Read the output of the `--pre` command.
    Pre,
    /// Read the output of a decompressor.
    Zip(Tool),
}

/// The compiled `--pre-glob` list.
#[derive(Debug, Default)]
pub struct PreGlobs {
    globs: Vec<(Glob, bool, bool)>,
}

impl PreGlobs {
    /// Compiles the globs. A leading `!` excludes. A glob with a `/` is anchored at the
    /// working directory; one without matches the file name at any depth.
    pub fn new(patterns: &[GlobPattern]) -> Result<Self, neog_ignore::GlobError> {
        let mut globs = Vec::with_capacity(patterns.len());
        for pattern in patterns {
            let (negated, text) = match pattern.pattern.strip_prefix('!') {
                Some(rest) => (true, rest),
                None => (false, pattern.pattern.as_str()),
            };
            let anchored = text.contains('/');
            let text = text.strip_prefix('/').unwrap_or(text);
            globs.push((
                Glob::new(text, pattern.case_insensitive)?,
                negated,
                anchored,
            ));
        }
        assert_eq!(globs.len(), patterns.len());
        Ok(Self { globs })
    }

    pub fn is_empty(&self) -> bool {
        self.globs.is_empty()
    }

    /// True when the last glob that matches `path` includes it.
    pub fn includes(&self, path: &Path) -> bool {
        let whole = path.to_string_lossy();
        let relative = whole.strip_prefix("./").unwrap_or(&whole);
        let name_text = path.file_name().map(|name| name.to_string_lossy());
        let name = name_text.as_deref().unwrap_or(relative);
        let mut included = false;
        for (glob, negated, anchored) in &self.globs {
            let text = if *anchored { relative } else { name };
            if glob.is_match(text.as_bytes()) {
                included = !*negated;
            }
        }
        included
    }
}

/// What `--pre` and `-z` ask for, ready to route each file.
#[derive(Debug, Default)]
pub struct External {
    pre: Option<PathBuf>,
    pre_globs: PreGlobs,
    zip: bool,
}

impl External {
    pub fn new(cfg: &SearchConfig) -> Result<Self, neog_ignore::GlobError> {
        let external = Self {
            pre: cfg.pre_command.clone(),
            pre_globs: PreGlobs::new(&cfg.pre_globs)?,
            zip: cfg.search_zip,
        };
        assert!(!external.pre_globs.is_empty() || cfg.pre_globs.is_empty());
        Ok(external)
    }

    #[cfg(all(target_os = "linux", feature = "io-uring"))]
    /// True when `--pre` or `-z` may route a file through a child process.
    pub fn is_active(&self) -> bool {
        self.pre.is_some() || self.zip
    }

    pub fn pre_command(&self) -> Option<&Path> {
        self.pre.as_deref()
    }

    /// Picks the route for `target`. Standard input is always read directly.
    pub fn route(&self, target: &SearchTarget<'_>) -> Route {
        let Some(path) = target.path.filter(|_| !target.is_stdin) else {
            return Route::Direct;
        };
        if self.pre.is_some() && (self.pre_globs.is_empty() || self.pre_globs.includes(path)) {
            return Route::Pre;
        }
        if !self.zip {
            return Route::Direct;
        }
        match Tool::from_extension(path).or_else(|| sniff(path)) {
            Some(tool) => Route::Zip(tool),
            None => Route::Direct,
        }
    }
}

/// Reads the first bytes of `path`. A file that cannot be read has no known format; the
/// search reports the failure.
fn sniff(path: &Path) -> Option<Tool> {
    let mut file = File::open(path).ok()?;
    let mut head = [0_u8; MAGIC_BYTES_MAX];
    let mut filled = 0;
    while filled < head.len() {
        match file.read(&mut head[filled..]) {
            Ok(0) | Err(_) => break,
            Ok(count) => filled += count,
        }
    }
    assert!(filled <= head.len());
    Tool::from_magic(&head[..filled])
}

/// The output of a child process, as a reader. At the end of the output the exit status is
/// checked, and a failure becomes a read error that carries the child's standard error.
pub struct ChildReader {
    child: Child,
    stdout: ChildStdout,
    failure_prefix: String,
    checked: bool,
}

/// Read size for in-process decoders, so they do not issue tiny reads.
const DECODE_BUFFER_BYTES: usize = 64 * 1024;

type ZstdDecoder =
    ruzstd::decoding::StreamingDecoder<BufReader<File>, ruzstd::decoding::FrameDecoder>;

/// The output of a decompressor. `.gz` and `.zst` decode in process; a stream error is
/// replaced by the standard error of the real tool, which keeps the message identical.
pub enum Unpacked {
    Child(ChildReader),
    Gzip {
        decoder: flate2::read::MultiGzDecoder<BufReader<File>>,
        path: PathBuf,
    },
    Zstd {
        decoder: Box<ZstdDecoder>,
        path: PathBuf,
    },
}

impl Unpacked {
    /// Starts decompressing `path`. Any failure means the decompressor is unusable.
    pub fn open(tool: Tool, path: &Path) -> io::Result<Self> {
        let owned = path.to_path_buf();
        match tool {
            Tool::Gzip => {
                let file = BufReader::with_capacity(DECODE_BUFFER_BYTES, File::open(path)?);
                let decoder = flate2::read::MultiGzDecoder::new(file);
                Ok(Self::Gzip {
                    decoder,
                    path: owned,
                })
            }
            Tool::Zstd => {
                let file = BufReader::with_capacity(DECODE_BUFFER_BYTES, File::open(path)?);
                // A bad header goes to the real tool, which words the error.
                match ruzstd::decoding::StreamingDecoder::new(file) {
                    Ok(decoder) => Ok(Self::Zstd {
                        decoder: Box::new(decoder),
                        path: owned,
                    }),
                    Err(_) => ChildReader::decompress(tool, path).map(Self::Child),
                }
            }
            _ => ChildReader::decompress(tool, path).map(Self::Child),
        }
    }

    /// Turns an in-process decode error into the real tool's error, when it reports one.
    fn failure(tool: Tool, path: &Path, error: io::Error) -> io::Error {
        let Ok(mut child) = ChildReader::decompress(tool, path) else {
            return error;
        };
        match io::copy(&mut child, &mut io::sink()) {
            Err(failed) => failed,
            Ok(_) => error,
        }
    }
}

impl Read for Unpacked {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        match self {
            Self::Child(child) => child.read(buffer),
            Self::Gzip { decoder, path } => decoder
                .read(buffer)
                .map_err(|error| Self::failure(Tool::Gzip, path, error)),
            Self::Zstd { decoder, path } => decoder
                .read(buffer)
                .map_err(|error| Self::failure(Tool::Zstd, path, error)),
        }
    }
}

/// The message `rg` shows for a child's standard error, which it trims first.
fn framed(stderr: &str) -> String {
    format!("\n{RULE}\n{}\n{RULE}", stderr.trim())
}

impl ChildReader {
    fn spawn(mut command: Command, failure_prefix: String) -> io::Result<Self> {
        command.stdout(Stdio::piped()).stderr(Stdio::piped());
        let mut child = command.spawn()?;
        let Some(stdout) = child.stdout.take() else {
            return Err(io::Error::other("the child has no standard output"));
        };
        Ok(Self {
            child,
            stdout,
            failure_prefix,
            checked: false,
        })
    }

    /// Starts `tool` on `path`. Any failure means the tool is unusable.
    pub fn decompress(tool: Tool, path: &Path) -> io::Result<Self> {
        let mut command = Command::new(tool.program());
        command
            .args(tool.arguments())
            .arg(path)
            .stdin(Stdio::null());
        Self::spawn(command, String::new())
    }

    /// Starts the `--pre` command with `path` as its argument and the file as its input.
    pub fn preprocess(program: &Path, path: &Path) -> io::Result<Self> {
        let input = File::open(path).map_err(|error| {
            io::Error::other(format!(
                "IO error for operation on {}: {error}",
                path.display()
            ))
        })?;
        let mut command = Command::new(program);
        command.arg(path).stdin(Stdio::from(input));
        let text = format!("{command:?}");
        let prefix = format!("preprocessor command failed: '{text}': ");
        Self::spawn(command, prefix).map_err(|error| {
            io::Error::other(format!(
                "preprocessor command could not start: '{text}': {error}"
            ))
        })
    }

    fn check_exit(&mut self) -> io::Result<()> {
        let mut stderr = Vec::new();
        if let Some(mut pipe) = self.child.stderr.take() {
            pipe.read_to_end(&mut stderr).ok();
        }
        let status = self.child.wait()?;
        if status.success() {
            return Ok(());
        }
        let text = String::from_utf8_lossy(&stderr);
        Err(io::Error::other(format!(
            "{}{}",
            self.failure_prefix,
            framed(&text)
        )))
    }
}

impl Read for ChildReader {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        let count = self.stdout.read(buffer)?;
        if count == 0 && !buffer.is_empty() && !self.checked {
            self.checked = true;
            self.check_exit()?;
        }
        Ok(count)
    }
}

impl Drop for ChildReader {
    fn drop(&mut self) {
        if !self.checked {
            self.child.kill().ok();
            self.child.wait().ok();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn glob(pattern: &str) -> GlobPattern {
        GlobPattern {
            pattern: pattern.to_owned(),
            case_insensitive: false,
        }
    }

    #[test]
    fn extensions_pick_the_tool() {
        let tool = |name: &str| Tool::from_extension(Path::new(name));
        assert_eq!(tool("a.gz"), Some(Tool::Gzip));
        assert_eq!(tool("a.tar.tgz"), Some(Tool::Gzip));
        assert_eq!(tool("a.lzma"), Some(Tool::Lzma));
        assert_eq!(tool("a.Z"), Some(Tool::Uncompress));
        assert_eq!(tool("a.z"), None);
        assert_eq!(tool("gz"), None);
        assert_eq!(tool("a.txt"), None);
    }

    #[test]
    fn magic_bytes_pick_the_tool() {
        assert_eq!(Tool::from_magic(&[0x1f, 0x8b, 8]), Some(Tool::Gzip));
        assert_eq!(Tool::from_magic(b"BZh9"), Some(Tool::Bzip2));
        assert_eq!(
            Tool::from_magic(&[0xfd, 0x37, 0x7a, 0x58, 0x5a, 0]),
            Some(Tool::Xz)
        );
        assert_eq!(
            Tool::from_magic(&[0x28, 0xb5, 0x2f, 0xfd]),
            Some(Tool::Zstd)
        );
        assert_eq!(Tool::from_magic(&[0x04, 0x22, 0x4d, 0x18]), Some(Tool::Lz4));
        assert_eq!(Tool::from_magic(&[0x1f, 0x9d]), Some(Tool::Uncompress));
        assert_eq!(Tool::from_magic(b"plain"), None);
        assert_eq!(Tool::from_magic(b""), None);
    }

    #[test]
    fn pre_globs_follow_gitignore_rules() {
        let globs = PreGlobs::new(&[glob("*.pdf"), glob("!secret.pdf")]).unwrap();
        assert!(globs.includes(Path::new("a/b.pdf")));
        assert!(!globs.includes(Path::new("a/secret.pdf")));
        assert!(!globs.includes(Path::new("a/b.txt")));
        let anchored = PreGlobs::new(&[glob("docs/*.pdf")]).unwrap();
        assert!(anchored.includes(Path::new("./docs/a.pdf")));
        assert!(!anchored.includes(Path::new("other/a.pdf")));
        assert!(
            !PreGlobs::new(&[glob("!*.txt")])
                .unwrap()
                .includes(Path::new("a.txt"))
        );
    }

    #[test]
    fn a_failed_child_is_a_framed_read_error() {
        let mut command = Command::new("sh");
        command.args(["-c", "echo oops >&2; exit 3"]);
        let mut reader = ChildReader::spawn(command, "failed: ".to_owned()).unwrap();
        let mut sink = Vec::new();
        let error = reader.read_to_end(&mut sink).unwrap_err();
        assert_eq!(error.to_string(), format!("failed: \n{RULE}\noops\n{RULE}"));
    }

    #[test]
    fn a_successful_child_ends_cleanly() {
        let mut command = Command::new("sh");
        command.args(["-c", "echo fine"]);
        let mut reader = ChildReader::spawn(command, String::new()).unwrap();
        let mut sink = Vec::new();
        reader.read_to_end(&mut sink).unwrap();
        assert_eq!(sink, b"fine\n");
    }
}
