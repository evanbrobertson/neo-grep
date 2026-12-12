//! The Linux backend: `getdents64`, `d_type`, and `openat` relative to the directory.
//!
//! A directory is listed with one `RawDir` over the worker's own buffer. The kernel's `d_type`
//! answers "file or directory" with no `stat`, and files are opened by name relative to the
//! directory descriptor, so the kernel never resolves the long path again.

use std::ffi::CStr;
use std::fs::File;
use std::io;
use std::os::fd::OwnedFd;
use std::path::Path;

use rustix::fs::{AtFlags, CWD, FileType, Mode, OFlags, RawDir, openat, statat};
use rustix::io::Errno;

use crate::backend::{Backend, EntryStat};
use crate::entries::{DirEntries, FileKind};

/// `getdents64` and `openat`.
pub(crate) struct RustixBackend;

fn kind_of(file_type: FileType) -> FileKind {
    let kind = match file_type {
        FileType::RegularFile => FileKind::File,
        FileType::Directory => FileKind::Dir,
        FileType::Symlink => FileKind::Symlink,
        FileType::Unknown => FileKind::Unknown,
        _ => FileKind::Other,
    };
    assert_eq!(kind == FileKind::File, file_type == FileType::RegularFile);
    assert_eq!(kind == FileKind::Unknown, file_type == FileType::Unknown);
    kind
}

impl Backend for RustixBackend {
    type Dir = OwnedFd;

    const NEEDS_PATH: bool = false;

    fn open_dir(path: &Path) -> io::Result<OwnedFd> {
        assert!(
            !path.as_os_str().as_encoded_bytes().contains(&0),
            "a path has no NUL"
        );
        assert!(
            !path.as_os_str().is_empty(),
            "the caller maps the empty path to ."
        );
        let flags = OFlags::RDONLY | OFlags::DIRECTORY | OFlags::CLOEXEC;
        openat(CWD, path, flags, Mode::empty()).map_err(io::Error::from)
    }

    fn read_entries(
        dir: &mut OwnedFd,
        buffer: &mut Vec<u8>,
        entries: &mut DirEntries,
    ) -> io::Result<()> {
        assert!(entries.is_empty(), "a listing starts empty");
        assert!(
            buffer.is_empty() && buffer.capacity() > 0,
            "the buffer is empty and allocated"
        );
        let before = entries.len();
        let mut raw = RawDir::new(&*dir, buffer.spare_capacity_mut());
        while let Some(entry) = raw.next() {
            let entry = entry.map_err(io::Error::from)?;
            let name = entry.file_name().to_bytes();
            if name != b"." && name != b".." {
                entries.push(name, kind_of(entry.file_type()));
            }
        }
        assert!(entries.len() >= before);
        Ok(())
    }

    fn stat(dir: &OwnedFd, name: &CStr, _path: &Path, follow: bool) -> io::Result<EntryStat> {
        assert!(!name.to_bytes().contains(&b'/'), "a name is one component");
        assert!(!name.is_empty(), "a name is never empty");
        let flags = if follow {
            AtFlags::empty()
        } else {
            AtFlags::SYMLINK_NOFOLLOW
        };
        let stat = statat(dir, name, flags).map_err(io::Error::from)?;
        Ok(EntryStat {
            kind: kind_of(FileType::from_raw_mode(stat.st_mode)),
            size: u64::try_from(stat.st_size).unwrap_or(0),
            dev: stat.st_dev,
            ino: stat.st_ino,
        })
    }

    fn open_file(dir: &OwnedFd, name: &CStr, _path: &Path, noatime: &mut bool) -> io::Result<File> {
        assert!(!name.to_bytes().contains(&b'/'), "a name is one component");
        assert!(!name.is_empty());
        let flags = OFlags::RDONLY | OFlags::CLOEXEC;
        if *noatime {
            match openat(dir, name, flags | OFlags::NOATIME, Mode::empty()) {
                Ok(fd) => return Ok(File::from(fd)),
                Err(Errno::PERM) => *noatime = false,
                Err(errno) => return Err(io::Error::from(errno)),
            }
        }
        let fd = openat(dir, name, flags, Mode::empty()).map_err(io::Error::from)?;
        Ok(File::from(fd))
    }

    #[cfg(feature = "io-uring")]
    fn dir_fd(dir: &OwnedFd) -> Option<std::os::fd::BorrowedFd<'_>> {
        Some(std::os::fd::AsFd::as_fd(dir))
    }
}

#[cfg(test)]
mod tests {
    use std::io::Read;
    use std::os::unix::fs::MetadataExt;

    use super::*;

    fn temp_dir(label: &str) -> std::path::PathBuf {
        let path =
            std::env::temp_dir().join(format!("neog_backend_{label}_{}", std::process::id()));
        std::fs::remove_dir_all(&path).ok();
        std::fs::create_dir_all(&path).unwrap();
        path
    }

    #[test]
    fn listing_reports_kinds_without_dots() {
        let root = temp_dir("list");
        std::fs::write(root.join("file"), "x").unwrap();
        std::fs::create_dir(root.join("dir")).unwrap();
        std::os::unix::fs::symlink("file", root.join("link")).unwrap();
        let mut dir = RustixBackend::open_dir(&root).unwrap();
        let mut buffer = Vec::with_capacity(32 * 1024);
        let mut entries = DirEntries::new();
        RustixBackend::read_entries(&mut dir, &mut buffer, &mut entries).unwrap();
        let mut found: Vec<(Vec<u8>, FileKind)> = (0..entries.len())
            .map(|index| (entries.name(index).to_vec(), entries.kind(index)))
            .collect();
        found.sort_by(|left, right| left.0.cmp(&right.0));
        let expected = vec![
            (b"dir".to_vec(), FileKind::Dir),
            (b"file".to_vec(), FileKind::File),
            (b"link".to_vec(), FileKind::Symlink),
        ];
        assert_eq!(found, expected);
        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn stat_follows_a_symlink_only_when_asked() {
        let root = temp_dir("stat");
        std::fs::write(root.join("file"), "12345").unwrap();
        std::os::unix::fs::symlink("file", root.join("link")).unwrap();
        let dir = RustixBackend::open_dir(&root).unwrap();
        let path = root.join("link");
        let plain = RustixBackend::stat(&dir, c"link", &path, false).unwrap();
        assert_eq!(plain.kind, FileKind::Symlink);
        let followed = RustixBackend::stat(&dir, c"link", &path, true).unwrap();
        assert_eq!((followed.kind, followed.size), (FileKind::File, 5));
        let metadata = std::fs::metadata(root.join("file")).unwrap();
        assert_eq!(
            (followed.dev, followed.ino),
            (metadata.dev(), metadata.ino())
        );
        let missing = RustixBackend::stat(&dir, c"nothing", &path, true).unwrap_err();
        assert_eq!(missing.kind(), io::ErrorKind::NotFound);
        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn noatime_is_kept_for_own_files_and_dropped_when_refused() {
        let root = temp_dir("noatime");
        std::fs::write(root.join("mine"), "payload").unwrap();
        let dir = RustixBackend::open_dir(&root).unwrap();
        let mut noatime = true;
        let mut file = RustixBackend::open_file(&dir, c"mine", &root, &mut noatime).unwrap();
        let mut text = String::new();
        file.read_to_string(&mut text).unwrap();
        assert_eq!(text, "payload");
        assert!(noatime, "the kernel accepts O_NOATIME on a file we own");
        let etc = RustixBackend::open_dir(Path::new("/etc")).unwrap();
        let mine = std::fs::metadata("/proc/self").unwrap().uid();
        let owner = std::fs::metadata("/etc/passwd").unwrap().uid();
        let mut flag = true;
        let mut passwd = RustixBackend::open_file(&etc, c"passwd", &root, &mut flag).unwrap();
        let mut content = String::new();
        passwd.read_to_string(&mut content).unwrap();
        assert!(
            !content.is_empty(),
            "the file opens without O_NOATIME after EPERM"
        );
        assert_eq!(
            flag,
            mine == owner,
            "the flag drops exactly when the kernel refuses"
        );
        let mut skipped = false;
        RustixBackend::open_file(&etc, c"passwd", &root, &mut skipped).unwrap();
        assert!(!skipped);
        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn opening_a_missing_directory_or_file_fails_with_the_os_error() {
        let missing = RustixBackend::open_dir(Path::new("/nonexistent-neog-dir"))
            .err()
            .unwrap();
        assert_eq!(missing.kind(), io::ErrorKind::NotFound);
        let etc = RustixBackend::open_dir(Path::new("/etc")).unwrap();
        let mut noatime = true;
        let no_file = RustixBackend::open_file(&etc, c"neog-missing", Path::new("/"), &mut noatime);
        assert_eq!(no_file.unwrap_err().kind(), io::ErrorKind::NotFound);
        assert!(noatime, "only EPERM clears the flag");
    }
}
