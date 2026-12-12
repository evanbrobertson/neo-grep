//! Black-box tests: real files in a temporary directory, read through a real ring. A machine
//! that refuses `io_uring` skips them, as `neog` skips the batcher there.

#![cfg(target_os = "linux")]

use std::ffi::{CStr, CString};
use std::fs::{self, File};
use std::io::{Read, Seek};
use std::os::fd::AsFd;
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;

use neog_uring::{Outcome, SLOTS, UringBatcher};

/// Small, so that a file over it needs little data.
const BUF: usize = 16 * 1024;

struct TempDir(PathBuf);

impl TempDir {
    fn new(label: &str) -> Self {
        let path = std::env::temp_dir().join(format!("neog_uring_{label}_{}", std::process::id()));
        fs::remove_dir_all(&path).ok();
        assert!(
            fs::create_dir_all(&path).is_ok(),
            "the temporary directory is made"
        );
        Self(path)
    }

    fn write(&self, name: &str, bytes: &[u8]) {
        assert!(
            fs::write(self.0.join(name), bytes).is_ok(),
            "the test file is written"
        );
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).ok();
    }
}

fn batcher() -> Option<UringBatcher> {
    let batcher = UringBatcher::try_new(SLOTS, BUF);
    if batcher.is_none() {
        eprintln!("io_uring is unavailable here; skipping");
    }
    batcher
}

fn c_string(name: &str) -> CString {
    let Ok(name) = CString::new(name) else {
        panic!("a test name has no NUL");
    };
    name
}

fn read(batcher: &mut UringBatcher, dir: &TempDir, names: &[&str]) -> Vec<Result<Vec<u8>, String>> {
    let cstrings: Vec<CString> = names.iter().map(|n| c_string(n)).collect();
    let refs: Vec<&CStr> = cstrings.iter().map(CString::as_c_str).collect();
    let Ok(handle) = File::open(&dir.0) else {
        panic!("the temporary directory opens");
    };
    batcher.read_batch(handle.as_fd(), &refs, false);
    (0..names.len())
        .map(|slot| match batcher.take(slot) {
            Outcome::Whole(bytes) => Ok(bytes.to_vec()),
            Outcome::Head(head, fd) => {
                let mut all = head.to_vec();
                let mut file = File::from(fd);
                assert!(file.read_to_end(&mut all).is_ok(), "the rest reads");
                Ok(all)
            }
            Outcome::Failed(errno) => Err(format!("errno {errno}")),
        })
        .collect()
}

#[test]
fn small_files_come_back_whole_and_in_order() {
    let Some(mut batcher) = batcher() else { return };
    let dir = TempDir::new("small");
    dir.write("a", b"alpha\n");
    dir.write("b", b"beta\nbeta\n");
    dir.write("c", &[0, 1, 2, 255, 0]);
    let found = read(&mut batcher, &dir, &["a", "b", "c"]);
    assert_eq!(found[0], Ok(b"alpha\n".to_vec()));
    assert_eq!(found[1], Ok(b"beta\nbeta\n".to_vec()));
    assert_eq!(found[2], Ok(vec![0, 1, 2, 255, 0]));
}

#[test]
fn an_empty_file_is_empty_data() {
    let Some(mut batcher) = batcher() else { return };
    let dir = TempDir::new("empty");
    dir.write("empty", b"");
    assert_eq!(read(&mut batcher, &dir, &["empty"]), [Ok(Vec::new())]);
}

#[test]
fn a_missing_file_fails_with_enoent_and_leaves_the_rest_alone() {
    let Some(mut batcher) = batcher() else { return };
    let dir = TempDir::new("missing");
    dir.write("here", b"x");
    let found = read(&mut batcher, &dir, &["gone", "here"]);
    assert_eq!(found[0], Err(format!("errno {}", libc_enoent())));
    assert_eq!(found[1], Ok(b"x".to_vec()));
}

fn libc_enoent() -> i32 {
    std::io::Error::from(std::io::ErrorKind::NotFound)
        .raw_os_error()
        .unwrap_or(2)
}

#[test]
fn an_unreadable_file_fails_with_eacces() {
    let Some(mut batcher) = batcher() else { return };
    let dir = TempDir::new("denied");
    dir.write("secret", b"hidden");
    dir.write("open", b"fine");
    fs::set_permissions(dir.0.join("secret"), fs::Permissions::from_mode(0o000)).unwrap();
    if File::open(dir.0.join("secret")).is_ok() {
        eprintln!("running as a user that ignores permissions; skipping");
        return;
    }
    let found = read(&mut batcher, &dir, &["secret", "open"]);
    assert_eq!(found[0], Err("errno 13".to_owned()));
    assert_eq!(found[1], Ok(b"fine".to_vec()));
}

#[test]
fn a_file_that_fills_the_buffer_comes_back_whole_through_its_open_file() {
    let Some(mut batcher) = batcher() else { return };
    let dir = TempDir::new("large");
    let patterned = |len: usize| {
        (0..len)
            .map(|i| u8::try_from(i % 251).unwrap_or(0))
            .collect::<Vec<u8>>()
    };
    dir.write("below", &patterned(BUF - 1));
    dir.write("exact", &patterned(BUF));
    dir.write("above", &patterned(BUF * 3 + 17));
    let found = read(&mut batcher, &dir, &["below", "exact", "above"]);
    assert_eq!(found[0], Ok(patterned(BUF - 1)));
    assert_eq!(found[1], Ok(patterned(BUF)));
    assert_eq!(found[2], Ok(patterned(BUF * 3 + 17)));
}

#[test]
fn the_open_file_continues_right_after_the_head() {
    let Some(mut batcher) = batcher() else { return };
    let dir = TempDir::new("position");
    dir.write("big", &vec![b'q'; BUF * 2]);
    let Ok(handle) = File::open(&dir.0) else {
        panic!("the temporary directory opens");
    };
    batcher.read_batch(handle.as_fd(), &[c"big"], false);
    let Outcome::Head(head, fd) = batcher.take(0) else {
        panic!("a file over the buffer hands out its open file");
    };
    let mut file = File::from(fd);
    assert_eq!(head.len(), BUF);
    assert_eq!(file.stream_position().unwrap(), BUF as u64);
    let mut rest = Vec::new();
    file.read_to_end(&mut rest).unwrap();
    assert_eq!(rest.len(), BUF);
}

#[test]
fn a_directory_name_fails_on_the_read() {
    let Some(mut batcher) = batcher() else { return };
    let dir = TempDir::new("isdir");
    fs::create_dir(dir.0.join("sub")).unwrap();
    dir.write("file", b"ok");
    let found = read(&mut batcher, &dir, &["sub", "file"]);
    assert_eq!(found[0], Err("errno 21".to_owned()));
    assert_eq!(found[1], Ok(b"ok".to_vec()));
}

#[test]
fn a_ring_serves_many_batches_of_every_size() {
    let Some(mut batcher) = batcher() else { return };
    let dir = TempDir::new("reuse");
    let names: Vec<String> = (0..SLOTS).map(|i| format!("f{i}")).collect();
    for name in &names {
        dir.write(name, name.as_bytes());
    }
    for round in 0..200 {
        let count = 1 + round % SLOTS;
        let refs: Vec<&str> = names[..count].iter().map(String::as_str).collect();
        let found = read(&mut batcher, &dir, &refs);
        for (slot, result) in found.iter().enumerate() {
            assert_eq!(
                result.as_deref(),
                Ok(names[slot].as_bytes()),
                "round {round}"
            );
        }
    }
}

#[test]
fn files_of_different_sizes_do_not_bleed_into_each_other() {
    let Some(mut batcher) = batcher() else { return };
    let dir = TempDir::new("bleed");
    dir.write("long", &vec![b'z'; 10_000]);
    dir.write("short", b"s");
    assert_eq!(
        read(&mut batcher, &dir, &["long", "short"])[1],
        Ok(b"s".to_vec())
    );
    let again = read(&mut batcher, &dir, &["short", "long"]);
    assert_eq!(again[0], Ok(b"s".to_vec()));
    assert_eq!(again[1].as_ref().map(Vec::len), Ok(10_000));
}

const LIMITED: &str = "NEOG_URING_LIMITED_CHILD";

/// Buffers that need no locked memory leave a ring unaffected by `RLIMIT_MEMLOCK`, which the
/// kernel charges to the whole user for pinned pages and releases late after a process exits.
#[test]
fn a_ring_needs_no_locked_memory() {
    if std::env::var_os(LIMITED).is_some() {
        let ring = UringBatcher::try_new(SLOTS, 64 * 1024);
        assert!(
            ring.is_some(),
            "a ring is made with 64 KiB of lockable memory"
        );
        return;
    }
    if batcher().is_none() {
        return;
    }
    let Ok(exe) = std::env::current_exe() else {
        panic!("the test binary has a path");
    };
    let status = std::process::Command::new("sh")
        .args([
            "-c",
            "ulimit -l 64 && exec \"$0\" --exact a_ring_needs_no_locked_memory",
        ])
        .arg(exe)
        .env(LIMITED, "1")
        .status();
    assert!(status.is_ok_and(|status| status.success()));
}
