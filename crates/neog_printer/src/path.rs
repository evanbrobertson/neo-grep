//! The per-file path: copied at `begin_file`, formatted on the first event that needs it.

use neog_common::SearchTarget;
use neog_common::limits::PATH_SCRATCH_CAPACITY;

use crate::escape::JsonEscaper;
use crate::link::{self, LinkConfig, OSC8_END, OSC8_START};
use crate::style::Style;

/// What `rg` calls standard input in paths.
pub const STDIN_PATH: &[u8] = b"<stdin>";

/// Whether the percent-encoded hyperlink path of the current file has been computed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum HyperState {
    Unknown,
    Ready,
    Failed,
}

/// The path of the file being searched, in the forms each printer needs.
#[derive(Debug)]
pub struct PathState {
    raw: Vec<u8>,
    prefix: Vec<u8>,
    hyper: Vec<u8>,
    present: bool,
    prefix_ready: bool,
    hyper_state: HyperState,
}

impl Default for PathState {
    fn default() -> Self {
        Self::new()
    }
}

impl PathState {
    /// Allocates the two 4 KiB buffers.
    pub fn new() -> Self {
        Self {
            raw: Vec::with_capacity(PATH_SCRATCH_CAPACITY),
            prefix: Vec::with_capacity(PATH_SCRATCH_CAPACITY),
            hyper: Vec::new(),
            present: false,
            prefix_ready: false,
            hyper_state: HyperState::Unknown,
        }
    }

    /// Copies the path of `target`, with `/` replaced by `separator` when it is set. Nothing
    /// is formatted yet. `wanted` false marks the file as having no path to print.
    pub fn begin(&mut self, target: &SearchTarget<'_>, separator: Option<u8>, wanted: bool) {
        self.raw.clear();
        self.prefix_ready = false;
        self.hyper_state = HyperState::Unknown;
        self.present = wanted;
        if !wanted {
            return;
        }
        let bytes = match target.path {
            Some(path) if !target.is_stdin => path.as_os_str().as_encoded_bytes(),
            _ => STDIN_PATH,
        };
        match separator {
            Some(replacement) => self.raw.extend(
                bytes
                    .iter()
                    .map(|&byte| if byte == b'/' { replacement } else { byte }),
            ),
            None => self.raw.extend_from_slice(bytes),
        }
    }

    /// True when this file has a path to print.
    pub fn is_present(&self) -> bool {
        self.present
    }

    /// The formatted path. Call one of the `format_*` methods first.
    pub fn formatted(&self) -> &[u8] {
        assert!(self.prefix_ready || !self.present);
        &self.prefix
    }

    /// Formats the path as `<style>path<reset>`, or as plain text when `style` is `None`.
    pub fn format_display(&mut self, style: Option<&Style>) {
        if self.prefix_ready {
            return;
        }
        self.prefix.clear();
        match style {
            Some(style) => style.write(&mut self.prefix, &self.raw),
            None => self.prefix.extend_from_slice(&self.raw),
        }
        self.prefix_ready = true;
    }

    /// Formats the path as `"path":{"text":"..."}` for a JSON message.
    pub fn format_json(&mut self, escaper: JsonEscaper) {
        if self.prefix_ready {
            return;
        }
        self.prefix.clear();
        self.prefix.extend_from_slice(b"\"path\":");
        escaper.write_data(&mut self.prefix, &self.raw);
        self.prefix_ready = true;
    }

    /// Computes the percent-encoded canonical path once per file. False when the path cannot
    /// be linked.
    #[cold]
    #[inline(never)]
    pub fn ensure_link_path(&mut self) -> bool {
        if self.hyper_state == HyperState::Unknown {
            self.hyper.clear();
            let linked = link::encode_path(&self.raw, &mut self.hyper);
            self.hyper_state = if linked {
                HyperState::Ready
            } else {
                HyperState::Failed
            };
        }
        self.hyper_state == HyperState::Ready
    }

    /// Appends the OSC 8 opening for this path to `out`. Call `ensure_link_path` first.
    #[cold]
    #[inline(never)]
    pub fn write_link_open(
        &self,
        config: &LinkConfig,
        position: (Option<u64>, Option<u64>),
        out: &mut Vec<u8>,
    ) {
        assert!(self.hyper_state == HyperState::Ready);
        out.extend_from_slice(OSC8_START);
        config.render(&self.hyper, position.0, position.1, out);
        out.extend_from_slice(OSC8_END);
    }
}

/// Appends the OSC 8 closing.
#[cold]
#[inline(never)]
pub fn write_link_close(out: &mut Vec<u8>) {
    out.extend_from_slice(OSC8_START);
    out.extend_from_slice(OSC8_END);
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    #[test]
    fn begin_copies_and_replaces_separators() {
        let mut state = PathState::new();
        let target = SearchTarget::explicit(Path::new("dir/sub/a.txt"));
        state.begin(&target, None, true);
        assert_eq!(state.raw, b"dir/sub/a.txt");
        state.begin(&target, Some(b'@'), true);
        assert_eq!(state.raw, b"dir@sub@a.txt");
        state.begin(&target, None, false);
        assert!(!state.is_present());
        assert_eq!(state.raw, b"");
    }

    #[test]
    fn stdin_is_named() {
        let mut state = PathState::new();
        state.begin(&SearchTarget::stdin(), None, true);
        assert_eq!(state.raw, STDIN_PATH);
    }

    #[test]
    fn formatting_is_lazy_and_cached() {
        let mut state = PathState::new();
        state.begin(&SearchTarget::explicit(Path::new("a\"b")), None, true);
        state.format_json(JsonEscaper::new());
        assert_eq!(state.formatted(), br#""path":{"text":"a\"b"}"#);
        state.begin(&SearchTarget::explicit(Path::new("a")), None, true);
        state.format_display(None);
        assert_eq!(state.formatted(), b"a");
    }

    #[test]
    fn begin_does_not_reallocate_the_buffers() {
        let mut state = PathState::new();
        let target = SearchTarget::explicit(Path::new("some/dir/file.txt"));
        state.begin(&target, None, true);
        state.format_display(None);
        let (raw_ptr, prefix_ptr) = (state.raw.as_ptr(), state.prefix.as_ptr());
        for _ in 0..100 {
            state.begin(&target, Some(b'\\'), true);
            state.format_display(None);
        }
        assert_eq!(state.raw.as_ptr(), raw_ptr);
        assert_eq!(state.prefix.as_ptr(), prefix_ptr);
    }
}
