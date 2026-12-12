//! The operating-system layer: list a directory, stat an entry, open a file.
//!
//! [`StdBackend`] uses `std::fs` and runs everywhere. Linux also has a faster backend that
//! lists with `getdents64` and works relative to the directory descriptor.

use std::ffi::CStr;
use std::fs::{File, Metadata};
use std::io;
use std::path::Path;

use crate::entries::{DirEntries, FileKind};

/// What `stat` found.
#[derive(Debug, Clone, Copy)]
pub(crate) struct EntryStat {
    pub(crate) kind: FileKind,
    pub(crate) size: u64,
    pub(crate) dev: u64,
    pub(crate) ino: u64,
}

/// Operations the walk needs from the system.
pub(crate) trait Backend {
    /// An open directory.
    type Dir;

    /// True when `stat` and `open_file` read the entry's full path. When false they use the
    /// directory descriptor and the name, and the caller need not build the path.
    const NEEDS_PATH: bool;

    /// Opens a directory for listing.
    fn open_dir(path: &Path) -> io::Result<Self::Dir>;

    /// Appends every entry except `.` and `..` to `entries`. `buffer` is the worker's
    /// `getdents64` buffer, and a backend that does not need one leaves it alone.
    fn read_entries(
        dir: &mut Self::Dir,
        buffer: &mut Vec<u8>,
        entries: &mut DirEntries,
    ) -> io::Result<()>;

    /// Stats `name` in `dir`. `path` is its full path, valid when `NEEDS_PATH` holds. Follows a
    /// symlink when `follow` is set.
    fn stat(dir: &Self::Dir, name: &CStr, path: &Path, follow: bool) -> io::Result<EntryStat>;

    /// Opens the regular file `name` for reading. A backend that sets `O_NOATIME` clears
    /// `noatime` when the kernel refuses it, so later files in the directory skip the attempt.
    fn open_file(dir: &Self::Dir, name: &CStr, path: &Path, noatime: &mut bool)
    -> io::Result<File>;

    /// The descriptor of `dir`, for a backend whose files can be opened relative to it by
    /// `io_uring`.
    #[cfg(all(target_os = "linux", feature = "io-uring"))]
    fn dir_fd(_dir: &Self::Dir) -> Option<std::os::fd::BorrowedFd<'_>> {
        None
    }
}

/// The portable backend. Linux walks with the faster one, and keeps this one for tests.
#[cfg(any(test, not(target_os = "linux")))]
pub(crate) struct StdBackend;

fn kind_of(file_type: std::fs::FileType) -> FileKind {
    assert!(
        !(file_type.is_file() && file_type.is_dir()),
        "a file type is one kind"
    );
    if file_type.is_file() {
        FileKind::File
    } else if file_type.is_dir() {
        FileKind::Dir
    } else if file_type.is_symlink() {
        FileKind::Symlink
    } else {
        assert!(!file_type.is_file() && !file_type.is_dir() && !file_type.is_symlink());
        FileKind::Other
    }
}

#[cfg(unix)]
fn device_and_inode(metadata: &Metadata) -> (u64, u64) {
    use std::os::unix::fs::MetadataExt;
    (metadata.dev(), metadata.ino())
}

#[cfg(not(unix))]
fn device_and_inode(_metadata: &Metadata) -> (u64, u64) {
    (0, 0)
}

/// Converts `std` metadata, which is what [`StdBackend`] stats with.
pub(crate) fn stat_from_metadata(metadata: &Metadata) -> EntryStat {
    assert!(!(metadata.is_file() && metadata.is_dir()));
    let (dev, ino) = device_and_inode(metadata);
    let kind = kind_of(metadata.file_type());
    assert!(
        kind != FileKind::Unknown,
        "std always knows the kind of what it stats"
    );
    EntryStat {
        kind,
        size: metadata.len(),
        dev,
        ino,
    }
}

#[cfg(any(test, not(target_os = "linux")))]
impl Backend for StdBackend {
    type Dir = std::fs::ReadDir;

    const NEEDS_PATH: bool = true;

    fn open_dir(path: &Path) -> io::Result<std::fs::ReadDir> {
        std::fs::read_dir(path)
    }

    fn read_entries(
        dir: &mut std::fs::ReadDir,
        _buffer: &mut Vec<u8>,
        entries: &mut DirEntries,
    ) -> io::Result<()> {
        assert!(entries.is_empty(), "a listing starts empty");
        let before = entries.len();
        for item in dir {
            let item = item?;
            let kind = item.file_type().map_or(FileKind::Unknown, kind_of);
            entries.push(item.file_name().as_encoded_bytes(), kind);
        }
        assert!(entries.len() >= before);
        Ok(())
    }

    fn stat(
        _dir: &std::fs::ReadDir,
        _name: &CStr,
        path: &Path,
        follow: bool,
    ) -> io::Result<EntryStat> {
        assert!(
            path.file_name().is_some(),
            "the path ends in the entry name"
        );
        assert!(
            !path.as_os_str().is_empty(),
            "this backend stats by full path"
        );
        let metadata = if follow {
            std::fs::metadata(path)?
        } else {
            std::fs::symlink_metadata(path)?
        };
        Ok(stat_from_metadata(&metadata))
    }

    fn open_file(
        _dir: &std::fs::ReadDir,
        _name: &CStr,
        path: &Path,
        _noatime: &mut bool,
    ) -> io::Result<File> {
        assert!(path.file_name().is_some(), "the path ends in the file name");
        assert!(
            !path.as_os_str().is_empty(),
            "this backend opens by full path"
        );
        File::open(path)
    }
}

/// The backend the walks use: the fast one on Linux and the portable one elsewhere.
#[cfg(target_os = "linux")]
pub(crate) type DefaultBackend = crate::backend_linux::RustixBackend;
/// The backend the walks use: the fast one on Linux and the portable one elsewhere.
#[cfg(not(target_os = "linux"))]
pub(crate) type DefaultBackend = StdBackend;
