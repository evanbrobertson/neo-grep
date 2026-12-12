//! Binary files that match before their first NUL. The expected text comes from `rg 16.0.0`
//! run on a file with `foo first`, 80,000 filler bytes, and a NUL at offset 80020.

use std::num::NonZeroU64;
use std::path::Path;

use neog_common::{
    BinaryMode, CaptureSlots, ColorChoice, ContextConfig, FileOffset, FileStats, LINE_FLAG_FINAL,
    MatchLineView, MatchSpan, OutputMode, PrinterConfig, PrinterSink, SearchStats, SearchTarget,
    SummaryKind,
};
use neog_printer::{JsonPrinter, StandardPrinter, SummaryPrinter};

use crate::harness::{assert_bytes_eq, must, normalize_times};

const NUL_OFFSET: u64 = 80_020;

fn first_match(printer: &mut impl PrinterSink, target: &SearchTarget<'_>, out: &mut Vec<u8>) {
    printer.begin_file(target, out);
    let line = b"foo first\n";
    let span = must(MatchSpan::from_range(0, 3), "span");
    let view = MatchLineView {
        line,
        line_number: NonZeroU64::new(1),
        absolute_offset_bytes: FileOffset(0),
        first_span: Some(span),
        extra_spans: &[],
        flags: LINE_FLAG_FINAL,
    };
    printer.write_match_line(&view, &CaptureSlots::new(1), out);
}

fn stats() -> FileStats {
    let mut stats = FileStats::started();
    stats.record_matched_line(1);
    stats.bytes_searched = 65_536;
    stats
}

fn standard(config: &PrinterConfig, walked: bool, detect_late: bool) -> Vec<u8> {
    let mut printer = StandardPrinter::new(config, &ContextConfig::default());
    let path = Path::new("bigdir/big.dat");
    let target = if walked {
        SearchTarget::walked(path, None)
    } else {
        SearchTarget::explicit(path)
    };
    let mut out = Vec::new();
    first_match(&mut printer, &target, &mut out);
    if detect_late {
        printer.on_binary_detected(FileOffset(NUL_OFFSET));
        let more = b"foo second\0\n";
        let span = must(MatchSpan::from_range(0, 3), "span");
        let view = MatchLineView {
            line: more,
            line_number: NonZeroU64::new(2),
            absolute_offset_bytes: FileOffset(80_010),
            first_span: Some(span),
            extra_spans: &[],
            flags: LINE_FLAG_FINAL,
        };
        printer.write_match_line(&view, &CaptureSlots::new(1), &mut out);
    }
    printer.end_file(Some(FileOffset(NUL_OFFSET)), &stats(), &mut out);
    out
}

#[test]
fn implicit_binary_after_a_match_warns() {
    let config = PrinterConfig {
        with_filename: true,
        ..PrinterConfig::default()
    };
    let actual = standard(&config, true, false);
    let expected = b"bigdir/big.dat:foo first\nbigdir/big.dat: WARNING: stopped searching binary \
file after match (found \"\\0\" byte around offset 80020)\n";
    assert_bytes_eq(&actual, expected, "warning with path");
}

#[test]
fn the_warning_follows_colour_heading_and_missing_paths() {
    let config = PrinterConfig {
        with_filename: true,
        color_choice: ColorChoice::Always,
        ..PrinterConfig::default()
    };
    let expected = b"\x1b[0m\x1b[35mbigdir/big.dat\x1b[0m:\x1b[0m\x1b[1m\x1b[31mfoo\x1b[0m first\n\
\x1b[0m\x1b[35mbigdir/big.dat\x1b[0m: WARNING: stopped searching binary file after match \
(found \"\\0\" byte around offset 80020)\n";
    assert_bytes_eq(&standard(&config, true, false), expected, "colour");
    let heading = PrinterConfig {
        with_filename: true,
        heading: true,
        ..PrinterConfig::default()
    };
    let expected = b"bigdir/big.dat\nfoo first\nbigdir/big.dat: WARNING: stopped searching binary \
file after match (found \"\\0\" byte around offset 80020)\n";
    assert_bytes_eq(&standard(&heading, true, false), expected, "heading");
    let numbered = PrinterConfig {
        line_number: true,
        ..PrinterConfig::default()
    };
    let expected =
        b"1:foo first\nWARNING: stopped searching binary file after match (found \"\\0\" \
byte around offset 80020)\n";
    assert_bytes_eq(&standard(&numbered, true, false), expected, "no path");
}

#[test]
fn explicit_binary_converts_and_hides_later_matches() {
    let config = PrinterConfig {
        with_filename: true,
        ..PrinterConfig::default()
    };
    let actual = standard(&config, false, true);
    let expected = b"bigdir/big.dat:foo first\nbigdir/big.dat: binary file matches (found \"\\0\" \
byte around offset 80020)\n";
    assert_bytes_eq(&actual, expected, "explicit file");
    let single = standard(&PrinterConfig::default(), false, true);
    let expected = b"foo first\nbinary file matches (found \"\\0\" byte around offset 80020)\n";
    assert_bytes_eq(&single, expected, "single explicit file");
}

#[test]
fn text_mode_never_prints_a_binary_message() {
    let config = PrinterConfig {
        binary_mode: BinaryMode::Text,
        ..PrinterConfig::default()
    };
    let actual = standard(&config, true, false);
    assert_bytes_eq(&actual, b"foo first\n", "text mode");
}

#[test]
fn a_binary_file_without_a_match_prints_no_message() {
    let mut printer = StandardPrinter::new(&PrinterConfig::default(), &ContextConfig::default());
    let mut out = Vec::new();
    printer.begin_file(&SearchTarget::walked(Path::new("x"), None), &mut out);
    printer.end_file(Some(FileOffset(9)), &FileStats::started(), &mut out);
    assert!(out.is_empty());
}

#[test]
fn standard_printer_asks_the_searcher_to_stop_after_a_binary_match() {
    let printer = StandardPrinter::new(&PrinterConfig::default(), &ContextConfig::default());
    assert!(printer.stop_after_binary_match());
}

#[test]
fn json_reports_the_offset_and_keeps_printing() {
    let config = PrinterConfig {
        output_mode: OutputMode::Json,
        ..PrinterConfig::default()
    };
    let mut printer = JsonPrinter::new(&config);
    let mut out = Vec::new();
    first_match(
        &mut printer,
        &SearchTarget::walked(Path::new("bigdir/big.dat"), None),
        &mut out,
    );
    printer.end_file(Some(FileOffset(NUL_OFFSET)), &stats(), &mut out);
    let mut total = SearchStats::default();
    total.add_file(&stats());
    printer.finish(&total, &mut out);
    let expected = "\
        {\"type\":\"begin\",\"data\":{\"path\":{\"text\":\"bigdir/big.dat\"}}}\n\
        {\"type\":\"match\",\"data\":{\"path\":{\"text\":\"bigdir/big.dat\"},\
        \"lines\":{\"text\":\"foo first\\n\"},\"line_number\":1,\"absolute_offset\":0,\
        \"submatches\":[{\"match\":{\"text\":\"foo\"},\"start\":0,\"end\":3}]}}\n\
        {\"type\":\"end\",\"data\":{\"path\":{\"text\":\"bigdir/big.dat\"},\
        \"binary_offset\":80020,\"stats\":{\"elapsed\":{\"secs\":T,\"nanos\":T,\
        \"human\":\"T\"},\"searches\":1,\"searches_with_match\":1,\
        \"bytes_searched\":65536,\"bytes_printed\":243,\"matched_lines\":1,\"matches\":1}}}\n\
        {\"data\":{\"elapsed_total\":{\"human\":\"T\",\"nanos\":T,\"secs\":T},\
        \"stats\":{\"bytes_printed\":243,\"bytes_searched\":65536,\
        \"elapsed\":{\"human\":\"T\",\"nanos\":T,\"secs\":T},\"matched_lines\":1,\
        \"matches\":1,\"searches\":1,\"searches_with_match\":1}},\"type\":\"summary\"}\n";
    assert_bytes_eq(&normalize_times(&out), expected.as_bytes(), "json quit");
}

#[test]
fn summary_squashes_a_file_that_quit_at_a_nul() {
    let config = PrinterConfig {
        output_mode: OutputMode::Summary(SummaryKind::Count),
        with_filename: true,
        include_zero: true,
        ..PrinterConfig::default()
    };
    let mut printer = SummaryPrinter::new(&config, SummaryKind::Count);
    let mut out = Vec::new();
    first_match(
        &mut printer,
        &SearchTarget::walked(Path::new("bigdir/big.dat"), None),
        &mut out,
    );
    printer.end_file(Some(FileOffset(NUL_OFFSET)), &stats(), &mut out);
    assert!(
        out.is_empty(),
        "a quit binary file prints nothing, even with --include-zero"
    );
    printer.begin_file(
        &SearchTarget::explicit(Path::new("bigdir/big.dat")),
        &mut out,
    );
    printer.end_file(Some(FileOffset(NUL_OFFSET)), &stats(), &mut out);
    assert_bytes_eq(
        &out,
        b"bigdir/big.dat:1\n",
        "an explicit binary file still counts",
    );
}
