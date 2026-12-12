//! `--stats` text and the JSON `end` and `summary` statistics.

use std::io::Write;
use std::time::Duration;

use neog_common::{FileStats, SearchStats};

/// Appends the decimal digits of `value`.
pub fn push_u64(out: &mut Vec<u8>, value: u64) {
    let before = out.len();
    out.extend_from_slice(itoa::Buffer::new().format(value).as_bytes());
    assert!(out.len() > before, "a number has at least one digit");
    assert!(out.len() - before <= 20, "a u64 has at most 20 digits");
}

/// Bytes of ANSI colour and OSC 8 hyperlink escapes in `region`. `rg` leaves them out of the
/// `bytes printed` figure, because its counter sits below the colour layer.
pub fn escape_len(region: &[u8]) -> usize {
    assert!(region.len() < usize::MAX / 2, "a region has a real length");
    let mut total = 0;
    let mut from = 0;
    while let Some(found) = memchr::memchr(0x1b, &region[from..]) {
        let start = from + found;
        let end = match region.get(start + 1) {
            Some(b'[') => region[start..]
                .iter()
                .position(|&byte| byte == b'm')
                .map(|index| start + index + 1),
            Some(b']') => region[start..]
                .windows(2)
                .position(|pair| pair == b"\x1b\\")
                .map(|index| start + index + 2),
            _ => None,
        };
        match end {
            Some(end) => {
                total += end - start;
                from = end;
            }
            None => from = start + 1,
        }
    }
    assert!(total <= region.len(), "escapes are part of the region");
    total
}

/// Appends formatted text. Writing to a `Vec` cannot fail, so a failure is a bug.
fn push_fmt(out: &mut Vec<u8>, args: std::fmt::Arguments<'_>) {
    let written = out.write_fmt(args);
    assert!(written.is_ok(), "writing to a Vec cannot fail");
}

/// Appends the `--stats` block, which starts with a blank line.
pub fn write_stats_text(
    out: &mut Vec<u8>,
    total: &SearchStats,
    bytes_printed: u64,
    run_elapsed: Duration,
) {
    assert!(
        total.searches_with_match <= total.searches,
        "a match needs a search"
    );
    let search_seconds = total.elapsed().as_secs_f64();
    let run_seconds = run_elapsed.as_secs_f64();
    push_fmt(
        out,
        format_args!(
            "\n{} matches\n{} matched lines\n{} files contained matches\n{} files searched\n\
             {} bytes printed\n{} bytes searched\n{:0.6} seconds spent searching\n\
             {:0.6} seconds total\n",
            total.matches,
            total.matched_lines,
            total.searches_with_match,
            total.searches,
            bytes_printed,
            total.bytes_searched,
            search_seconds,
            run_seconds,
        ),
    );
}

/// Appends `{"secs":S,"nanos":N,"human":"0.000001s"}`, or the same keys in alphabetical order
/// when `sorted`, which is how the `summary` message writes them.
pub fn write_json_duration(out: &mut Vec<u8>, elapsed: Duration, sorted: bool) {
    let before = out.len();
    let secs = elapsed.as_secs();
    let nanos = elapsed.subsec_nanos();
    let human = elapsed.as_secs_f64();
    if sorted {
        push_fmt(
            out,
            format_args!("{{\"human\":\"{human:0.6}s\",\"nanos\":{nanos},\"secs\":{secs}}}"),
        );
    } else {
        push_fmt(
            out,
            format_args!("{{\"secs\":{secs},\"nanos\":{nanos},\"human\":\"{human:0.6}s\"}}"),
        );
    }
    assert!(out[before..].starts_with(b"{\""), "a duration is an object");
    assert!(out.ends_with(b"}"), "a duration object is closed");
}

/// Appends the `stats` object of an `end` message.
pub fn write_json_file_stats(out: &mut Vec<u8>, stats: &FileStats, bytes_printed: u64) {
    assert!(
        stats.searches_with_match <= stats.searches,
        "a match needs a search"
    );
    let before = out.len();
    out.extend_from_slice(b"{\"elapsed\":");
    write_json_duration(out, stats.elapsed(), false);
    push_fmt(
        out,
        format_args!(
            ",\"searches\":{},\"searches_with_match\":{},\"bytes_searched\":{},\
             \"bytes_printed\":{bytes_printed},\"matched_lines\":{},\"matches\":{}}}",
            stats.searches,
            stats.searches_with_match,
            stats.bytes_searched,
            stats.matched_lines,
            stats.matches,
        ),
    );
    assert!(
        out[before..].starts_with(b"{\"elapsed\":"),
        "stats start with the elapsed time"
    );
    assert!(out.ends_with(b"}"), "the stats object is closed");
}

/// Appends the whole `summary` message, newline included. Keys are alphabetical, as
/// `serde_json` writes a map.
pub fn write_json_summary(
    out: &mut Vec<u8>,
    total: &SearchStats,
    bytes_printed: u64,
    run_elapsed: Duration,
) {
    assert!(
        total.searches_with_match <= total.searches,
        "a match needs a search"
    );
    let before = out.len();
    out.extend_from_slice(b"{\"data\":{\"elapsed_total\":");
    write_json_duration(out, run_elapsed, true);
    push_fmt(
        out,
        format_args!(
            ",\"stats\":{{\"bytes_printed\":{bytes_printed},\"bytes_searched\":{},\"elapsed\":",
            total.bytes_searched,
        ),
    );
    write_json_duration(out, total.elapsed(), true);
    push_fmt(
        out,
        format_args!(
            ",\"matched_lines\":{},\"matches\":{},\"searches\":{},\"searches_with_match\":{}}}}},\
             \"type\":\"summary\"}}\n",
            total.matched_lines, total.matches, total.searches, total.searches_with_match,
        ),
    );
    assert!(
        out[before..].starts_with(b"{\"data\""),
        "a summary starts with its data"
    );
    assert!(out.ends_with(b"}\n"), "a summary is one line");
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(out: &[u8]) -> &str {
        std::str::from_utf8(out).unwrap()
    }

    #[test]
    fn escapes_are_measured() {
        assert_eq!(escape_len(b"plain"), 0);
        assert_eq!(
            escape_len(b"\x1b[0m\x1b[1m\x1b[31mfoo\x1b[0m"),
            4 + 4 + 5 + 4
        );
        assert_eq!(escape_len(b"\x1b]8;;zed://x\x1b\\a\x1b]8;;\x1b\\"), 14 + 7);
        assert_eq!(escape_len(b"\x1bx\x1b["), 0);
    }

    #[test]
    fn durations_render_like_rg() {
        let mut out = Vec::new();
        write_json_duration(&mut out, Duration::new(0, 9991), false);
        assert_eq!(text(&out), r#"{"secs":0,"nanos":9991,"human":"0.000010s"}"#);
        out.clear();
        write_json_duration(&mut out, Duration::new(3, 412_528_000), true);
        assert_eq!(
            text(&out),
            r#"{"human":"3.412528s","nanos":412528000,"secs":3}"#
        );
    }

    #[test]
    fn stats_block_has_leading_blank_line_and_no_plural_rules() {
        let total = SearchStats {
            elapsed_nanos: 125_000,
            searches: 2,
            searches_with_match: 1,
            bytes_searched: 44,
            bytes_printed: 60,
            matched_lines: 1,
            matches: 1,
        };
        let mut out = Vec::new();
        write_stats_text(&mut out, &total, 60, Duration::from_micros(2054));
        assert_eq!(
            text(&out),
            "\n1 matches\n1 matched lines\n1 files contained matches\n2 files searched\n\
             60 bytes printed\n44 bytes searched\n0.000125 seconds spent searching\n\
             0.002054 seconds total\n"
        );
    }

    #[test]
    fn end_stats_keep_struct_order_and_summary_is_sorted() {
        let mut stats = FileStats::started();
        stats.record_matched_line(2);
        stats.bytes_searched = 32;
        stats.elapsed_nanos = 1_000;
        let mut out = Vec::new();
        write_json_file_stats(&mut out, &stats, 618);
        assert_eq!(
            text(&out),
            "{\"elapsed\":{\"secs\":0,\"nanos\":1000,\"human\":\"0.000001s\"},\"searches\":1,\
             \"searches_with_match\":1,\"bytes_searched\":32,\"bytes_printed\":618,\
             \"matched_lines\":1,\"matches\":2}"
        );
        out.clear();
        let mut total = SearchStats::default();
        total.add_file(&stats);
        write_json_summary(&mut out, &total, 618, Duration::from_nanos(412_528));
        assert_eq!(
            text(&out),
            "{\"data\":{\"elapsed_total\":{\"human\":\"0.000413s\",\"nanos\":412528,\"secs\":0},\
             \"stats\":{\"bytes_printed\":618,\"bytes_searched\":32,\"elapsed\":\
             {\"human\":\"0.000001s\",\"nanos\":1000,\"secs\":0},\"matched_lines\":1,\
             \"matches\":2,\"searches\":1,\"searches_with_match\":1}},\"type\":\"summary\"}\n"
        );
    }
}
