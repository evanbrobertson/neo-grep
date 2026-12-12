//! Line arithmetic on a byte buffer: terminators, line starts, and line counts.

use memchr::{memchr, memrchr};

/// Index just past the terminator that ends the line holding `pos`, or `limit` when the
/// line has no terminator before `limit`.
pub(crate) fn line_end_after(buf: &[u8], pos: usize, limit: usize, term: u8) -> usize {
    assert!(pos <= limit && limit <= buf.len());
    match memchr(term, &buf[pos..limit]) {
        Some(index) => pos + index + 1,
        None => limit,
    }
}

/// Index of the first byte of the line holding `pos`, never below `floor`.
pub(crate) fn line_start_before(buf: &[u8], floor: usize, pos: usize, term: u8) -> usize {
    assert!(floor <= pos && pos <= buf.len());
    match memrchr(term, &buf[floor..pos]) {
        Some(index) => floor + index + 1,
        None => floor,
    }
}

/// Start of the line that is `count` lines before the line starting at `pos`, never below
/// `floor`. Returns the start and how many whole lines it found (at most `count`).
pub(crate) fn preceding_lines(
    buf: &[u8],
    floor: usize,
    pos: usize,
    count: u64,
    term: u8,
) -> (usize, u64) {
    assert!(floor <= pos && pos <= buf.len());
    let mut start = pos;
    let mut found = 0_u64;
    while found < count && start > floor {
        let previous_end = start - 1;
        start = match memrchr(term, &buf[floor..previous_end]) {
            Some(index) => floor + index + 1,
            None => floor,
        };
        found += 1;
    }
    (start, found)
}

/// Length of the terminator that ends `buf[start..end]`: 0 when the line is unterminated,
/// 1 for the terminator byte, 2 for `\r\n` when `crlf` is set.
pub(crate) fn terminator_len(buf: &[u8], start: usize, end: usize, term: u8, crlf: bool) -> usize {
    assert!(start <= end && end <= buf.len());
    if end == start || buf[end - 1] != term {
        return 0;
    }
    if crlf && end - start >= 2 && buf[end - 2] == b'\r' {
        return 2;
    }
    1
}

/// Number of `term` bytes in `bytes`.
pub(crate) fn count_terminators(bytes: &[u8], term: u8) -> u64 {
    bytecount::count(bytes, term) as u64
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_line_boundaries() {
        let buf = b"ab\ncd\nef";
        assert_eq!(line_end_after(buf, 0, buf.len(), b'\n'), 3);
        assert_eq!(line_end_after(buf, 6, buf.len(), b'\n'), 8);
        assert_eq!(line_start_before(buf, 0, 4, b'\n'), 3);
        assert_eq!(line_start_before(buf, 0, 2, b'\n'), 0);
        assert_eq!(line_start_before(buf, 3, 4, b'\n'), 3);
    }

    #[test]
    fn walks_back_whole_lines() {
        let buf = b"a\nb\nc\nd\n";
        assert_eq!(preceding_lines(buf, 0, 6, 2, b'\n'), (2, 2));
        assert_eq!(preceding_lines(buf, 0, 6, 9, b'\n'), (0, 3));
        assert_eq!(preceding_lines(buf, 4, 6, 2, b'\n'), (4, 1));
        assert_eq!(preceding_lines(buf, 0, 0, 3, b'\n'), (0, 0));
        assert_eq!(preceding_lines(buf, 0, 6, 0, b'\n'), (6, 0));
        assert_eq!(preceding_lines(b"a\0b\0", 0, 4, 1, 0), (2, 1));
    }

    #[test]
    fn terminator_lengths() {
        assert_eq!(terminator_len(b"ab\n", 0, 3, b'\n', false), 1);
        assert_eq!(terminator_len(b"ab\r\n", 0, 4, b'\n', true), 2);
        assert_eq!(terminator_len(b"ab\r\n", 0, 4, b'\n', false), 1);
        assert_eq!(terminator_len(b"ab", 0, 2, b'\n', false), 0);
        assert_eq!(terminator_len(b"\n", 0, 1, b'\n', true), 1);
        assert_eq!(terminator_len(b"", 0, 0, b'\n', true), 0);
        assert_eq!(terminator_len(b"a\0", 0, 2, 0, false), 1);
    }

    #[test]
    fn counts_terminators() {
        assert_eq!(count_terminators(b"a\nb\n\nc", b'\n'), 3);
        assert_eq!(count_terminators(b"", b'\n'), 0);
    }
}
