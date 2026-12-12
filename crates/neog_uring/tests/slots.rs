//! No batch leaks a file: a slot holds at most the file of the last batch that used it, a
//! descriptor handed out is the caller's alone, and a dropped ring leaves nothing open. This
//! test runs alone in its process so that no other ring shows up in `/proc/self`.

#![cfg(target_os = "linux")]

use std::ffi::{CStr, CString};
use std::fs::{self, File};
use std::os::fd::AsFd;

use neog_uring::{Outcome, SLOTS, UringBatcher};

/// Small so that many rings in parallel stay below the locked-memory limit.
const BUF: usize = 16 * 1024;

/// The file slots of every ring of this process that still hold a file.
fn occupied_slots() -> Vec<String> {
    let mut found = Vec::new();
    let Ok(descriptors) = fs::read_dir("/proc/self/fd") else {
        panic!("/proc/self/fd lists");
    };
    for entry in descriptors.flatten() {
        let is_ring = fs::read_link(entry.path())
            .is_ok_and(|target| target.to_string_lossy().contains("io_uring"));
        if !is_ring {
            continue;
        }
        let name = entry.file_name();
        let path = format!("/proc/self/fdinfo/{}", name.to_string_lossy());
        let Ok(info) = fs::read_to_string(path) else {
            continue;
        };
        let table = info
            .lines()
            .skip_while(|line| !line.starts_with("UserFiles:"))
            .skip(1)
            .take_while(|line| !line.starts_with("UserBufs:"));
        found.extend(
            table
                .filter(|line| !line.contains("<none>"))
                .map(str::to_owned),
        );
    }
    found
}

/// Descriptors this process has open, by number.
fn open_descriptors() -> usize {
    let Ok(descriptors) = fs::read_dir("/proc/self/fd") else {
        panic!("/proc/self/fd lists");
    };
    descriptors.count()
}

#[test]
fn no_slot_or_descriptor_outlives_its_use() {
    let before = open_descriptors();
    let Some(mut batcher) = UringBatcher::try_new(SLOTS, BUF) else {
        eprintln!("io_uring is unavailable here; skipping");
        return;
    };
    let dir = std::env::temp_dir().join(format!("neog_uring_slots_{}", std::process::id()));
    fs::remove_dir_all(&dir).ok();
    fs::create_dir_all(dir.join("sub")).unwrap();
    fs::write(dir.join("small"), b"x").unwrap();
    fs::write(dir.join("large"), vec![b'y'; BUF * 2]).unwrap();
    let names = ["small", "large", "sub", "missing", "small"];
    let cstrings: Vec<CString> = names.iter().map(|n| CString::new(*n).unwrap()).collect();
    let refs: Vec<&CStr> = cstrings.iter().map(CString::as_c_str).collect();
    let handle = File::open(&dir).unwrap();
    let ring_fd = open_descriptors();
    assert_eq!(ring_fd, before + 2, "the ring and the directory");
    for round in 0..50 {
        batcher.read_batch(handle.as_fd(), &refs, false);
        // Four of the five opens succeed, and each slot holds one file.
        assert_eq!(occupied_slots().len(), 4, "round {round}");
        // The large file's descriptor exists until it is taken or the next batch starts.
        assert_eq!(open_descriptors(), ring_fd + 1, "round {round}");
        if round % 2 == 0 {
            let Outcome::Head(_, file) = batcher.take(1) else {
                panic!("the large file hands out its open file");
            };
            assert_eq!(open_descriptors(), ring_fd + 1);
            drop(file);
            assert_eq!(
                open_descriptors(),
                ring_fd,
                "a taken file closes when dropped"
            );
        }
    }
    drop(batcher);
    assert_eq!(open_descriptors(), ring_fd - 1, "the ring closed its files");
    fs::remove_dir_all(&dir).ok();
}
