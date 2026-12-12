//! A file the walk read the start of, handed over as those bytes plus the open file, searches
//! exactly like the file from byte 0, wherever the split falls.

use neog_common::SearchConfig;

use crate::support::{config, run_file, run_file_headed, scratch};

fn write(name: &str, data: &[u8]) -> std::path::PathBuf {
    let path = scratch("headed").join(name);
    std::fs::write(&path, data).expect("write corpus");
    path
}

/// Lines of varying length, a needle every so often, and no final terminator.
fn text(len: usize) -> Vec<u8> {
    let mut data = Vec::with_capacity(len + 64);
    let mut line = 0_usize;
    while data.len() < len {
        data.extend(std::iter::repeat_n(
            b'a' + u8::try_from(line % 23).unwrap_or(0),
            line % 97,
        ));
        if line.is_multiple_of(41) {
            data.extend_from_slice(b" needle ");
        }
        data.push(b'\n');
        line += 1;
    }
    data.truncate(len);
    data
}

fn assert_same(cfg: &SearchConfig, path: &std::path::Path, head_len: usize) {
    let whole = run_file(cfg, path, true);
    let headed = run_file_headed(cfg, path, true, head_len);
    assert!(headed.result.is_ok(), "head {head_len}");
    let (shown, expected) = (headed.rendered(), whole.rendered());
    assert_eq!(shown.len(), expected.len(), "head {head_len}");
    assert!(shown == expected, "head {head_len}: the output differs");
    assert_eq!(
        headed.stats().bytes_searched,
        whole.stats().bytes_searched,
        "head {head_len}"
    );
}

#[test]
fn every_head_length_searches_like_the_whole_file() {
    let data = text(300_000);
    let path = write("plain", &data);
    for head in [
        1,
        3,
        8,
        4096,
        32 * 1024,
        65_536,
        100_001,
        262_144,
        299_999,
        300_000,
    ] {
        assert_same(&config(&["needle"]), &path, head);
        assert_same(&config(&["-c", "needle"]), &path, head);
        assert_same(&config(&["-n", "a{20}b"]), &path, head);
    }
}

#[test]
fn a_nul_after_the_head_is_still_found() {
    let mut data = text(200_000);
    data[150_000] = 0;
    let path = write("nul", &data);
    for head in [1000, 65_536, 149_999, 150_000, 150_001] {
        assert_same(&config(&["needle"]), &path, head);
    }
}

#[test]
fn a_file_above_the_read_ahead_threshold_keeps_its_fast_paths() {
    let data = text(20 * 1024 * 1024);
    let path = write("large", &data);
    assert_same(&config(&["needle"]), &path, 32 * 1024);
}
