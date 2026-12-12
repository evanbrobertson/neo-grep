//! One directory's listing, held in buffers that a worker reuses for every directory.

use std::ffi::CStr;

use neog_ignore::SeenFlags;

/// What a directory entry is, as far as the listing says.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum FileKind {
    /// A regular file.
    File,
    /// A directory.
    Dir,
    /// A symbolic link.
    Symlink,
    /// A socket, a FIFO, or a device. The walk never visits these.
    Other,
    /// The filesystem did not say (`DT_UNKNOWN`). A `stat` must decide.
    Unknown,
}

#[derive(Debug, Clone, Copy)]
struct Item {
    start: usize,
    len: usize,
    kind: FileKind,
}

/// Entry names and kinds. Names are stored back to back, each followed by a NUL, so a name can
/// be passed to `openat` and `fstatat` without a copy.
#[derive(Debug, Default)]
pub(crate) struct DirEntries {
    names: Vec<u8>,
    items: Vec<Item>,
    seen: SeenFlags,
}

impl DirEntries {
    pub(crate) fn new() -> Self {
        Self {
            names: Vec::with_capacity(16 * 1024),
            items: Vec::with_capacity(256),
            seen: SeenFlags::empty(),
        }
    }

    /// Empties the listing. The buffers keep their capacity.
    pub(crate) fn clear(&mut self) {
        self.names.clear();
        self.items.clear();
        self.seen = SeenFlags::empty();
    }

    /// Adds an entry. `name` is neither `.` nor `..`, and holds no NUL.
    pub(crate) fn push(&mut self, name: &[u8], kind: FileKind) {
        assert!(
            !name.is_empty() && !name.contains(&0),
            "a name is non-empty and NUL free"
        );
        assert!(name != b"." && name != b"..", "the listing omits . and ..");
        if let Some(flag) = SeenFlags::from_name(name) {
            self.seen.insert(flag);
        }
        let start = self.names.len();
        self.names.extend_from_slice(name);
        self.names.push(0);
        self.items.push(Item {
            start,
            len: name.len(),
            kind,
        });
    }

    pub(crate) fn len(&self) -> usize {
        assert!(
            self.items.len() <= self.names.len(),
            "every entry owns at least its NUL"
        );
        self.items.len()
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    /// Which of `.rgignore`, `.ignore`, `.gitignore`, and `.git` the listing holds.
    pub(crate) fn seen(&self) -> SeenFlags {
        self.seen
    }

    pub(crate) fn kind(&self, index: usize) -> FileKind {
        assert!(index < self.items.len());
        self.items[index].kind
    }

    pub(crate) fn name(&self, index: usize) -> &[u8] {
        assert!(index < self.items.len());
        let item = self.items[index];
        assert!(
            item.start + item.len < self.names.len(),
            "a NUL follows the name"
        );
        &self.names[item.start..item.start + item.len]
    }

    pub(crate) fn name_cstr(&self, index: usize) -> &CStr {
        let item = self.items[index];
        let bytes = &self.names[item.start..=item.start + item.len];
        assert_eq!(bytes.last(), Some(&0), "the name is NUL terminated");
        CStr::from_bytes_with_nul(bytes).unwrap_or(c"")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stores_names_with_a_terminator_and_reuses_buffers() {
        let mut entries = DirEntries::new();
        entries.push(b"a.txt", FileKind::File);
        entries.push(b".gitignore", FileKind::File);
        entries.push(b"src", FileKind::Dir);
        assert_eq!(entries.len(), 3);
        assert_eq!(entries.name(0), b"a.txt");
        assert_eq!(entries.name_cstr(2).to_bytes(), b"src");
        assert_eq!(entries.kind(2), FileKind::Dir);
        assert!(entries.seen().contains(SeenFlags::GITIGNORE));
        assert!(!entries.seen().contains(SeenFlags::GIT));
        entries.clear();
        assert_eq!(entries.len(), 0);
        assert!(entries.seen().is_empty());
        entries.push(b".git", FileKind::Dir);
        assert!(entries.seen().contains(SeenFlags::GIT));
    }

    #[test]
    fn invalid_utf8_names_survive() {
        let mut entries = DirEntries::new();
        entries.push(b"\xFF\xFE", FileKind::Unknown);
        assert_eq!(entries.name(0), b"\xFF\xFE");
        assert_eq!(entries.name_cstr(0).to_bytes(), b"\xFF\xFE");
    }
}
