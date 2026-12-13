//! External programs that feed the search: decompressors for `-z` and the `--pre` command.
//!
//! Both match `rg 16.0.0`. A file is decompressed when its extension names a format, or else
//! when its first bytes do. `--pre` runs the command with the path as its argument and the
//! file as its standard input. If a decompressor is not installed the file is searched as it
//! is.

use std::cell::RefCell;
use std::fs::{self, File};
use std::io::{self, BufRead, BufReader, Read};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdout, Command, Stdio};

use ruzstd::decoding::errors::{FrameDecoderError, ReadFrameHeaderError};
use ruzstd::decoding::{BlockDecodingStrategy, FrameDecoder};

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
    /// `None` once `close` has dropped it.
    stdout: Option<ChildStdout>,
    failure_prefix: String,
    checked: bool,
}

/// Read size for in-process decoders, so they do not issue tiny reads.
const DECODE_BUFFER_BYTES: usize = 64 * 1024;

/// A `.zst` file decodes in process only below two sizes, because `ruzstd` needs about 3 ms per
/// megabyte of text where `libzstd` needs 1 ms, and the `zstd` child costs 1.6 ms to start. On
/// text the two paths take equally long at 320 to 380 KB of decoded output, for one file and for
/// a directory of 40, so the limit is 320 KiB.
///
/// The decoded size is what costs time, so it is the first limit: the first frame header
/// declares it unless the file was compressed from a pipe, and a file that decodes to more than
/// this is given up and sent to the child. The file length is the second limit: every file has
/// one, it covers all frames, and it is checked before anything is read. Text shrinks four to
/// eight times, so 80 KiB is roughly the same crossover.
const ZSTD_IN_PROCESS_MAX_CONTENT_BYTES: u64 = 320 * 1024;
const ZSTD_IN_PROCESS_MAX_FILE_BYTES: u64 = 80 * 1024;

/// The largest window a frame may declare and still decode in process. A larger frame goes to
/// the `zstd` child, which sizes its own memory. This covers `zstd` levels up to 19, so every
/// ordinary file stays in process.
const ZSTD_WINDOW_MAX_BYTES: u64 = 8 * 1024 * 1024;

thread_local! {
    /// The decoder of the last `.zst` file this thread read, so the next file reuses its
    /// buffers instead of allocating a window and tables again.
    static SPARE_DECODER: RefCell<Option<FrameDecoder>> = const { RefCell::new(None) };
    /// The decoded bytes of the last `.zst` file this thread read, for the same reason.
    static SPARE_OUTPUT: RefCell<Vec<u8>> = const { RefCell::new(Vec::new()) };
}

/// A `.zst` file decoded to the end, as `zstd -d -c` would write it: every frame, skippable
/// frames skipped, every content checksum verified.
///
/// The file is decoded before the first byte is handed out, and anything unusual (no frame,
/// a dictionary, a large window, a corrupt or truncated frame, a checksum mismatch, a size
/// above the limits) is an error that sends the caller to the `zstd` child. `libzstd` withholds
/// the output of the frame it is decoding when the checksum fails, so only the real tool gives
/// the same output and the same error text as `rg` for a damaged file.
pub struct DecodedZstd {
    bytes: Vec<u8>,
    position: usize,
}

impl DecodedZstd {
    pub fn decode<R: BufRead>(mut source: R) -> io::Result<Self> {
        let mut decoder = SPARE_DECODER
            .with(|spare| spare.borrow_mut().take())
            .unwrap_or_default();
        decoder.set_max_window_size(ZSTD_WINDOW_MAX_BYTES);
        let mut bytes = SPARE_OUTPUT.with(|spare| std::mem::take(&mut *spare.borrow_mut()));
        bytes.clear();
        // A file that was given up is the odd one: its window may be 8 MiB and its output is up
        // to a cap and a block. The next file is probably ordinary, so on an error the thread
        // keeps neither buffer.
        decode_frames(&mut source, &mut decoder, &mut bytes)?;
        SPARE_DECODER.with(|spare| *spare.borrow_mut() = Some(decoder));
        Ok(Self { bytes, position: 0 })
    }
}

impl Drop for DecodedZstd {
    fn drop(&mut self) {
        let bytes = std::mem::take(&mut self.bytes);
        SPARE_OUTPUT.with(|spare| *spare.borrow_mut() = bytes);
    }
}

impl Read for DecodedZstd {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        let rest = &self.bytes[self.position..];
        let count = rest.len().min(buffer.len());
        buffer[..count].copy_from_slice(&rest[..count]);
        self.position += count;
        Ok(count)
    }
}

/// Decodes every frame of `source` into `out`. At least one frame must hold data.
fn decode_frames<R: BufRead>(
    source: &mut R,
    decoder: &mut FrameDecoder,
    out: &mut Vec<u8>,
) -> io::Result<()> {
    let mut frames = 0_u32;
    while next_frame(source, decoder)? {
        frames += 1;
        if decoder.content_size() > ZSTD_IN_PROCESS_MAX_CONTENT_BYTES {
            return Err(io::Error::other("the frame declares too much output"));
        }
        // `ruzstd` keeps a window's worth of bytes back before it hands any out, so the output
        // collected so far is no measure of the work done: a frame with an 8 MiB window and no
        // declared size would decode 8 MiB before the cap tripped. The strategy stops decoding
        // after the first block that passes the cap, so the work is the cap plus one block.
        let cap = usize::try_from(ZSTD_IN_PROCESS_MAX_CONTENT_BYTES).unwrap_or(usize::MAX);
        assert!(out.len() <= cap, "an earlier frame went over the cap");
        let budget = (cap - out.len()).saturating_add(1);
        let finished = decoder
            .decode_blocks(&mut *source, BlockDecodingStrategy::UptoBytes(budget))
            .map_err(io::Error::other)?;
        if !finished {
            return Err(io::Error::other("the file decodes to too much output"));
        }
        decoder
            .collect_to_writer(&mut *out)
            .map_err(io::Error::other)?;
        if out.len() as u64 > ZSTD_IN_PROCESS_MAX_CONTENT_BYTES {
            return Err(io::Error::other("the file decodes to too much output"));
        }
        let stored = decoder.get_checksum_from_data();
        if stored.is_some_and(|stored| Some(stored) != decoder.get_calculated_checksum()) {
            return Err(io::Error::other("content checksum mismatch"));
        }
    }
    if frames == 0 {
        return Err(io::ErrorKind::UnexpectedEof.into());
    }
    Ok(())
}

/// Moves to the next frame that holds data, skipping skippable frames. Returns false at the end
/// of the input.
fn next_frame<R: BufRead>(source: &mut R, decoder: &mut FrameDecoder) -> io::Result<bool> {
    while !source.fill_buf()?.is_empty() {
        match decoder.reset(&mut *source) {
            Ok(()) => return Ok(true),
            Err(FrameDecoderError::ReadFrameHeaderError(ReadFrameHeaderError::SkipFrame {
                length,
                ..
            })) => {
                let wanted = u64::from(length);
                let skipped = io::copy(&mut source.take(wanted), &mut io::sink())?;
                if skipped != wanted {
                    return Err(io::ErrorKind::UnexpectedEof.into());
                }
            }
            Err(error) => return Err(io::Error::other(error)),
        }
    }
    Ok(false)
}

/// The output of a decompressor. `.gz` decodes in process, and a stream error is replaced by
/// the standard error of the real tool, which keeps the message identical. Small, ordinary
/// `.zst` files decode in process too (see `DecodedZstd`). Every other format, and every `.zst`
/// file the in-process decoder is not made for, runs the real tool.
pub enum Unpacked {
    Child(ChildReader),
    Gzip {
        decoder: flate2::read::MultiGzDecoder<BufReader<File>>,
        path: PathBuf,
    },
    Zstd(DecodedZstd),
}

impl Unpacked {
    /// Starts decompressing `path`. Any failure means the decompressor is unusable.
    ///
    /// Only a regular file is decoded in process. A decode error sends the file to the tool,
    /// which opens the path again, and a FIFO or a device has nothing left for it: the tool
    /// would wait for ever for a writer. So anything else goes to the tool at once, without
    /// being opened here.
    pub fn open(tool: Tool, path: &Path) -> io::Result<Self> {
        let regular = fs::metadata(path).ok().filter(fs::Metadata::is_file);
        match (tool, regular) {
            (Tool::Gzip, Some(_)) => {
                // An unreadable file goes to the real tool, which words the error.
                let Ok(file) = File::open(path) else {
                    return ChildReader::decompress(tool, path).map(Self::Child);
                };
                let file = BufReader::with_capacity(DECODE_BUFFER_BYTES, file);
                let decoder = flate2::read::MultiGzDecoder::new(file);
                Ok(Self::Gzip {
                    decoder,
                    path: path.to_path_buf(),
                })
            }
            (Tool::Zstd, Some(metadata)) if metadata.len() <= ZSTD_IN_PROCESS_MAX_FILE_BYTES => {
                Self::open_zstd(path)
            }
            _ => ChildReader::decompress(tool, path).map(Self::Child),
        }
    }

    /// Decodes the small, regular file `path` in process, else runs the `zstd` child. The
    /// child, not an error, is the answer to anything the decoder rejects, so that `zstd` words
    /// the error and writes whatever it writes before it fails.
    fn open_zstd(path: &Path) -> io::Result<Self> {
        let child = || ChildReader::decompress(Tool::Zstd, path).map(Self::Child);
        let Ok(file) = File::open(path) else {
            return child();
        };
        let file = BufReader::with_capacity(DECODE_BUFFER_BYTES, file);
        match DecodedZstd::decode(file) {
            Ok(decoded) => Ok(Self::Zstd(decoded)),
            Err(_) => child(),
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
            Self::Zstd(decoded) => decoded.read(buffer),
        }
    }
}

impl Unpacked {
    /// Ends the read after the search stopped, and returns the error of a child that failed on
    /// its own, as `rg` does when `-l` or `-q` quits at the first match.
    pub fn close(&mut self) -> io::Result<()> {
        match self {
            Self::Child(child) => child.close(),
            Self::Gzip { .. } | Self::Zstd(_) => Ok(()),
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
            stdout: Some(stdout),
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

    /// Waits for the child and turns a failure into an error that carries its standard error.
    /// With `forgive_signal`, a child that a signal ended has failed for no fault of its own.
    fn check_exit(&mut self, forgive_signal: bool) -> io::Result<()> {
        let mut stderr = Vec::new();
        if let Some(mut pipe) = self.child.stderr.take() {
            pipe.read_to_end(&mut stderr).ok();
        }
        let status = self.child.wait()?;
        if status.success() || (forgive_signal && status.code().is_none()) {
            return Ok(());
        }
        let text = String::from_utf8_lossy(&stderr);
        Err(io::Error::other(format!(
            "{}{}",
            self.failure_prefix,
            framed(&text)
        )))
    }

    /// Ends the read before the output is over, as `rg` does when a search stops early (`-l`,
    /// `-q`, `-m`). The pipe is closed, so a child with more to write stops, and the child is
    /// waited for. A child that failed on its own (a damaged file, trailing bytes) still
    /// reports its error, which a child that the closed pipe stopped does not: it dies of
    /// `SIGPIPE`, so it has no exit code.
    pub fn close(&mut self) -> io::Result<()> {
        if self.checked {
            return Ok(());
        }
        self.checked = true;
        drop(self.stdout.take());
        self.check_exit(true)
    }
}

impl Read for ChildReader {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        let Some(stdout) = self.stdout.as_mut() else {
            return Ok(0);
        };
        let count = stdout.read(buffer)?;
        if count == 0 && !buffer.is_empty() && !self.checked {
            self.checked = true;
            self.check_exit(false)?;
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
    use std::process::Stdio;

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
    fn a_child_that_failed_on_its_own_reports_when_the_read_ends_early() {
        let mut command = Command::new("sh");
        command.args(["-c", "echo line; echo oops >&2; exit 3"]);
        let mut reader = ChildReader::spawn(command, "failed: ".to_owned()).unwrap();
        let mut first = [0_u8; 2];
        reader.read_exact(&mut first).unwrap();
        let error = reader.close().unwrap_err();
        assert_eq!(error.to_string(), format!("failed: \n{RULE}\noops\n{RULE}"));
        assert!(reader.close().is_ok(), "the error comes once");
    }

    #[test]
    fn a_child_that_the_closed_pipe_stopped_reports_nothing() {
        let mut command = Command::new("yes");
        command.stdin(Stdio::null());
        let mut reader = ChildReader::spawn(command, "failed: ".to_owned()).unwrap();
        let mut first = [0_u8; 2];
        reader.read_exact(&mut first).unwrap();
        assert!(reader.close().is_ok());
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

    /// `zstd` output of `text` compressed from a pipe, so the frame declares no size.
    fn zstd_piped(text: Vec<u8>, level: &str) -> Vec<u8> {
        use std::io::Write;
        let mut child = Command::new("zstd")
            .args(["-q", "-c", level])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let mut input = child.stdin.take().unwrap();
        let writer = std::thread::spawn(move || input.write_all(&text).unwrap());
        let packed = child.wait_with_output().unwrap().stdout;
        writer.join().unwrap();
        packed
    }

    #[test]
    fn a_frame_with_a_big_window_and_no_size_is_given_up_after_about_the_cap() {
        // About 20 MiB of text in a few hundred bytes, with the 8 MiB window of `-19`.
        let text = b"hit aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa\n".repeat(400_000);
        let packed = zstd_piped(text, "-19");
        assert!(packed.len() < 4 * 1024);
        let mut decoder = FrameDecoder::new();
        decoder.set_max_window_size(ZSTD_WINDOW_MAX_BYTES);
        let mut out = Vec::new();
        let result = decode_frames(&mut &packed[..], &mut decoder, &mut out);
        assert!(result.is_err(), "the file decodes to far more than the cap");
        // A block is at most 128 KiB, so the cap is passed after three.
        let blocks = decoder.blocks_decoded();
        assert!(blocks <= 4, "decoded {blocks} blocks before it gave up");
    }

    #[test]
    fn a_frame_that_fits_is_decoded_whatever_its_window() {
        let text = b"hit aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa\n".repeat(2_000);
        let packed = zstd_piped(text.clone(), "-19");
        let mut decoded = DecodedZstd::decode(&packed[..]).unwrap();
        let mut bytes = Vec::new();
        decoded.read_to_end(&mut bytes).unwrap();
        assert!(bytes == text);
    }
}
