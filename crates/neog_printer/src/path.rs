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
    /// The formatted path followed by a field separator, for lines that print both together.
    joined: Vec<u8>,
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
    /// Allocates the three 4 KiB buffers.
    pub fn new() -> Self {
        let state = Self {
            raw: Vec::with_capacity(PATH_SCRATCH_CAPACITY),
            prefix: Vec::with_capacity(PATH_SCRATCH_CAPACITY),
            joined: Vec::with_capacity(PATH_SCRATCH_CAPACITY),
            hyper: Vec::new(),
            present: false,
            prefix_ready: false,
            hyper_state: HyperState::Unknown,
        };
        assert!(
            state.raw.capacity() >= PATH_SCRATCH_CAPACITY,
            "the raw path is preallocated"
        );
        assert!(
            state.prefix.capacity() >= PATH_SCRATCH_CAPACITY,
            "the prefix is preallocated"
        );
        assert!(
            state.joined.capacity() >= PATH_SCRATCH_CAPACITY,
            "the joined prefix is preallocated"
        );
        state
    }

    /// Copies the path of `target`, with `/` replaced by `separator` when it is set. Nothing
    /// is formatted yet. `wanted` false marks the file as having no path to print.
    pub fn begin(&mut self, target: &SearchTarget<'_>, separator: Option<u8>, wanted: bool) {
        assert!(
            separator != Some(0),
            "a NUL cannot replace the path separator"
        );
        self.raw.clear();
        self.joined.clear();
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
        assert!(self.raw.len() == bytes.len(), "the path is copied whole");
        assert!(!self.raw.is_empty() || bytes.is_empty());
    }

    /// Address of the raw path buffer, for tests that check it never moves.
    #[cfg(test)]
    pub fn raw_ptr(&self) -> usize {
        self.raw.as_ptr() as usize
    }

    /// Capacity of the raw path buffer, for tests that check it never grows.
    #[cfg(test)]
    pub fn raw_capacity(&self) -> usize {
        self.raw.capacity()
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
        assert!(self.present, "only a present path is formatted");
        if self.prefix_ready {
            return;
        }
        self.prefix.clear();
        match style {
            Some(style) => style.write(&mut self.prefix, &self.raw),
            None => self.prefix.extend_from_slice(&self.raw),
        }
        self.prefix_ready = true;
        assert!(
            self.prefix.len() >= self.raw.len(),
            "formatting never drops bytes"
        );
    }

    /// Fills the buffer `joined` returns with the formatted path and `field`. Call
    /// `format_display` first.
    pub fn join_field(&mut self, field: &[u8]) {
        assert!(self.present && self.prefix_ready, "format the path first");
        self.joined.clear();
        self.joined.extend_from_slice(&self.prefix);
        self.joined.extend_from_slice(field);
        assert_eq!(self.joined.len(), self.prefix.len() + field.len());
    }

    /// The formatted path and the field separator from `join_field`.
    pub fn joined(&self) -> &[u8] {
        &self.joined
    }

    /// Formats the path as `"path":{"text":"..."}` for a JSON message.
    pub fn format_json(&mut self, escaper: JsonEscaper) {
        assert!(self.present, "only a present path is formatted");
        if self.prefix_ready {
            return;
        }
        self.prefix.clear();
        self.prefix.extend_from_slice(b"\"path\":");
        escaper.write_data(&mut self.prefix, &self.raw);
        self.prefix_ready = true;
        assert!(
            self.prefix.starts_with(b"\"path\":{"),
            "a JSON path is a keyed object"
        );
    }

    /// Computes the percent-encoded canonical path once per file. False when the path cannot
    /// be linked.
    #[cold]
    #[inline(never)]
    pub fn ensure_link_path(&mut self) -> bool {
        assert!(self.present, "only a present path is linked");
        if self.hyper_state == HyperState::Unknown {
            self.hyper.clear();
            let linked = link::encode_path(&self.raw, &mut self.hyper);
            self.hyper_state = if linked {
                HyperState::Ready
            } else {
                HyperState::Failed
            };
        }
        assert_ne!(self.hyper_state, HyperState::Unknown);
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
        assert_eq!(self.hyper_state, HyperState::Ready);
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
    fn the_joined_prefix_leaves_the_formatted_path_alone() {
        let mut state = PathState::new();
        state.begin(&SearchTarget::explicit(Path::new("a/b.txt")), None, true);
        state.format_display(None);
        state.join_field(b":");
        assert_eq!(state.joined(), b"a/b.txt:");
        assert_eq!(state.formatted(), b"a/b.txt");
        state.begin(&SearchTarget::explicit(Path::new("c")), None, true);
        assert_eq!(
            state.joined(),
            b"",
            "a new file starts with no joined prefix"
        );
        state.format_json(JsonEscaper::new());
        assert_eq!(state.formatted(), br#""path":{"text":"c"}"#);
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
