//! A line with more matches than one call carries arrives in chunks. Printing it in chunks
//! must give the same bytes as printing it in one call.

use std::num::NonZeroU64;
use std::path::Path;

use neog_common::limits::MATCH_SPAN_SLAB_CAPACITY;
use neog_common::{
    CaptureSlots, ColorChoice, ContextConfig, FileOffset, FileStats, LINE_FLAG_CONTINUATION,
    LINE_FLAG_FINAL, MatchLineView, MatchSpan, OutputMode, PrinterConfig, PrinterSink,
    ReplacementTemplate, SearchTarget,
};
use neog_printer::{JsonPrinter, StandardPrinter};

use crate::harness::{assert_bytes_eq, must};

const MATCHES: usize = 2 * MATCH_SPAN_SLAB_CAPACITY + 1_000;

fn line() -> Vec<u8> {
    let mut line = vec![b'a'; MATCHES];
    line.extend_from_slice(b"\n");
    line
}

fn spans(count: usize) -> Vec<MatchSpan> {
    (0..count)
        .map(|index| must(MatchSpan::from_range(index, index + 1), "span"))
        .collect()
}

/// Sends the line in chunks of `sizes` spans, flagged the way the searcher does.
fn drive<P: PrinterSink>(printer: &mut P, sizes: &[usize]) -> Vec<u8> {
    let line = line();
    let all = spans(MATCHES);
    let mut out = Vec::new();
    printer.begin_file(&SearchTarget::explicit(Path::new("long.txt")), &mut out);
    let mut from = 0;
    for (index, &size) in sizes.iter().enumerate() {
        let chunk = &all[from..from + size];
        let mut captures = CaptureSlots::new(1);
        for span in chunk {
            captures.push_match_slots(&[Some(*span)]);
        }
        let last = index + 1 == sizes.len();
        let flags = if last { LINE_FLAG_FINAL } else { 0 }
            | if index > 0 { LINE_FLAG_CONTINUATION } else { 0 };
        let view = MatchLineView {
            line: &line,
            line_number: NonZeroU64::new(7),
            absolute_offset_bytes: FileOffset(100),
            first_span: chunk.first().copied(),
            extra_spans: chunk.get(1..).unwrap_or(&[]),
            flags,
        };
        printer.write_match_line(&view, &captures, &mut out);
        from += size;
    }
    let mut stats = FileStats::started();
    stats.record_matched_line(to_u64(MATCHES));
    printer.end_file(None, &stats, &mut out);
    out
}

fn to_u64(value: usize) -> u64 {
    must(u64::try_from(value).ok(), "fits")
}

const CHUNKED: &[usize] = &[MATCH_SPAN_SLAB_CAPACITY, MATCH_SPAN_SLAB_CAPACITY, 1_000];

fn same_in_chunks(config: &PrinterConfig, what: &str) {
    let whole = drive(
        &mut StandardPrinter::new(config, &ContextConfig::default()),
        &[MATCHES],
    );
    let chunked = drive(
        &mut StandardPrinter::new(config, &ContextConfig::default()),
        CHUNKED,
    );
    assert!(!whole.is_empty());
    assert_bytes_eq(&chunked, &whole, what);
}

#[test]
fn plain_line_prints_once() {
    let config = PrinterConfig {
        line_number: true,
        ..PrinterConfig::default()
    };
    same_in_chunks(&config, "plain");
}

#[test]
fn coloured_line_keeps_one_prelude_and_one_terminator() {
    let config = PrinterConfig {
        line_number: true,
        byte_offset: true,
        column: true,
        with_filename: true,
        color_choice: ColorChoice::Always,
        ..PrinterConfig::default()
    };
    same_in_chunks(&config, "colour");
}

#[test]
fn replacement_is_built_across_chunks() {
    let config = PrinterConfig {
        color_choice: ColorChoice::Always,
        replacement: Some(ReplacementTemplate::parse(b"[$0]")),
        ..PrinterConfig::default()
    };
    same_in_chunks(&config, "replacement");
}

#[test]
fn only_matching_prints_each_match_in_its_chunk() {
    let config = PrinterConfig {
        only_matching: true,
        column: true,
        ..PrinterConfig::default()
    };
    same_in_chunks(&config, "only matching");
}

#[test]
fn vimgrep_prints_each_match() {
    let config = PrinterConfig {
        vimgrep: true,
        column: true,
        line_number: true,
        with_filename: true,
        ..PrinterConfig::default()
    };
    same_in_chunks(&config, "vimgrep");
}

#[test]
fn max_columns_counts_every_chunk() {
    let config = PrinterConfig {
        max_columns: Some(80),
        color_choice: ColorChoice::Always,
        ..PrinterConfig::default()
    };
    same_in_chunks(&config, "max columns");
    let message = drive(
        &mut StandardPrinter::new(&config, &ContextConfig::default()),
        CHUNKED,
    );
    assert_bytes_eq(
        &message,
        b"[Omitted long line with 17384 matches]\n",
        "message",
    );
}

#[test]
fn json_streams_one_message_for_the_whole_line() {
    let config = PrinterConfig {
        output_mode: OutputMode::Json,
        ..PrinterConfig::default()
    };
    let whole = drive(&mut JsonPrinter::new(&config), &[MATCHES]);
    let chunked = drive(&mut JsonPrinter::new(&config), CHUNKED);
    assert_bytes_eq(&chunked, &whole, "json");
    let text = String::from_utf8_lossy(&chunked);
    assert_eq!(text.matches("\"type\":\"match\"").count(), 1);
    assert_eq!(text.matches("\"match\":").count(), MATCHES);
}

#[test]
fn a_line_without_flags_is_a_whole_line() {
    let config = PrinterConfig {
        line_number: true,
        ..PrinterConfig::default()
    };
    let mut printer = StandardPrinter::new(&config, &ContextConfig::default());
    let mut out = Vec::new();
    printer.begin_file(&SearchTarget::explicit(Path::new("a")), &mut out);
    let view = MatchLineView {
        line: b"foo\n",
        line_number: NonZeroU64::new(1),
        absolute_offset_bytes: FileOffset(0),
        first_span: None,
        extra_spans: &[],
        flags: 0,
    };
    printer.write_match_line(&view, &CaptureSlots::new(1), &mut out);
    assert_bytes_eq(&out, b"1:foo\n", "flags 0");
}
