//! `-U` blocks: one record that spans several lines, against `rg -U`.

use neog_common::{
    ByteOffset, CaptureSlots, ContextConfig, FileOffset, FileStats, LINE_FLAG_FINAL, LineKind,
    LineMatchRecord, LineNumber, MatchBatchView, MatchSpan, OutputMode, PrinterConfig, PrinterSink,
    ReplacementTemplate, SearchStats, SearchTarget, SummaryKind,
};
use neog_printer::{JsonPrinter, StandardPrinter, SummaryPrinter};

use crate::fixtures::{E, M, ML};
use crate::harness::{assert_bytes_eq, golden, normalize_times, to_u32, to_u64};

/// A block of lines that one match covers: the offset and length of the block in the file, its
/// first line number, and the spans of the matches inside it.
struct Block {
    offset: usize,
    len: usize,
    line: u64,
    spans: &'static [(usize, usize)],
}

const ML_BLOCKS: &[Block] = &[
    Block {
        offset: 3,
        len: 8,
        line: 2,
        spans: &[(0, 7)],
    },
    Block {
        offset: 14,
        len: 12,
        line: 5,
        spans: &[(0, 7)],
    },
];

const M_BLOCKS: &[Block] = &[Block {
    offset: 0,
    len: 4,
    line: 1,
    spans: &[(0, 3)],
}];

/// The empty line of `e.txt`, which `^$` matches with an empty span.
const E_BLOCKS: &[Block] = &[Block {
    offset: 2,
    len: 1,
    line: 2,
    spans: &[(0, 0)],
}];

/// How the searcher counts a block: a pattern that can span lines counts its matches for
/// `-c`, which is what `rg -c -U` prints. Both count every line for `--stats`.
#[derive(Clone, Copy, PartialEq)]
enum Counted {
    /// The block is on one line, so `-c` counts the line.
    Lines,
    /// A match can span lines, so `-c` counts one per match.
    Matches,
}

fn drive<P: PrinterSink>(printer: &mut P, bytes: &[u8], blocks: &[Block], file: &str) -> Vec<u8> {
    drive_counting(printer, (bytes, blocks), (file, Counted::Lines))
}

fn drive_counting<P: PrinterSink>(
    printer: &mut P,
    input: (&[u8], &[Block]),
    file: (&str, Counted),
) -> Vec<u8> {
    let ((bytes, blocks), (name, counted)) = (input, file);
    let mut out = Vec::new();
    let path = std::path::Path::new(name);
    printer.begin_file(&SearchTarget::explicit(path), &mut out);
    let mut records = Vec::new();
    let mut spans = Vec::new();
    let mut captures = CaptureSlots::new(1);
    let mut stats = FileStats::started();
    for block in blocks {
        let start = spans.len();
        for &(from, to) in block.spans {
            let span = MatchSpan::from_range(from, to).unwrap_or_else(|| panic!("span"));
            spans.push(span);
            captures.push_match_slots(&[Some(span)]);
        }
        let text = &bytes[block.offset..block.offset + block.len];
        let lines = to_u64(memchr::memchr_iter(b'\n', text).count());
        let matches = to_u64(block.spans.len());
        if counted == Counted::Matches {
            stats.record_spanning_block(lines, matches);
        } else {
            stats.record_matched_line(matches);
            stats.matched_lines += lines - 1;
        }
        records.push(LineMatchRecord {
            line_start_bytes: ByteOffset(to_u32(block.offset)),
            line_end_bytes: ByteOffset(to_u32(block.offset + block.len)),
            submatch_start_index: to_u32(start),
            submatch_count: u16::try_from(block.spans.len()).unwrap_or(0),
            kind: LineKind::Match,
            flags: LINE_FLAG_FINAL,
            line_number: LineNumber(block.line),
            absolute_offset_bytes: FileOffset(to_u64(block.offset)),
        });
    }
    stats.bytes_searched = to_u64(bytes.len());
    let batch = MatchBatchView {
        chunk: bytes,
        records: &records,
        spans: &spans,
        captures: &captures,
    };
    printer.write_batch(&batch, &mut out);
    printer.end_file(None, &stats, &mut out);
    let mut total = SearchStats::default();
    total.add_file(&stats);
    printer.finish(&total, &mut out);
    out
}

fn standard(name: &str, args: &[&str], edit: impl FnOnce(&mut PrinterConfig)) {
    let mut config = PrinterConfig::default();
    edit(&mut config);
    let mut printer = StandardPrinter::new(&config, &ContextConfig::default());
    printer.set_block_output(true);
    let (file, bytes, blocks) = if args.contains(&"m.txt") {
        ("m.txt", M, M_BLOCKS)
    } else if args.contains(&"e.txt") {
        ("e.txt", E, E_BLOCKS)
    } else {
        ("ml.txt", ML, ML_BLOCKS)
    };
    let actual = drive(&mut printer, bytes, blocks, file);
    let expected = golden(name, args, None);
    assert_bytes_eq(&normalize_times(&actual), &normalize_times(&expected), name);
}

const PATTERN: &str = "foo\\nbar";

#[test]
fn blocks_print_line_by_line() {
    standard("ml_plain", &["-U", "-n", PATTERN, "ml.txt"], |c| {
        c.line_number = true;
    });
    standard("ml_plain_no_numbers", &["-U", PATTERN, "ml.txt"], |_| {});
    standard(
        "ml_two_line_pattern",
        &["-U", "-n", "a\\nb", "m.txt"],
        |c| c.line_number = true,
    );
}

#[test]
fn only_matching_splits_a_match_across_lines() {
    standard(
        "ml_only_matching",
        &["-U", "-n", "-b", "--column", "-o", PATTERN, "ml.txt"],
        |c| {
            c.only_matching = true;
            c.line_number = true;
            c.byte_offset = true;
            c.column = true;
        },
    );
}

#[test]
fn colour_follows_the_match_across_lines() {
    standard(
        "ml_color",
        &["-U", "--color=always", "-n", PATTERN, "ml.txt"],
        |c| {
            c.line_number = true;
            c.color_choice = neog_common::ColorChoice::Always;
        },
    );
    standard(
        "ml_color_only_matching",
        &["-U", "--color=always", "-o", "-n", PATTERN, "ml.txt"],
        |c| {
            c.line_number = true;
            c.only_matching = true;
            c.color_choice = neog_common::ColorChoice::Always;
        },
    );
}

#[test]
fn column_and_offset_use_the_first_match() {
    standard(
        "ml_column",
        &["-U", "-n", "-b", "--column", PATTERN, "ml.txt"],
        |c| {
            c.line_number = true;
            c.byte_offset = true;
            c.column = true;
        },
    );
}

#[test]
fn vimgrep_prints_the_first_line_of_a_match() {
    standard("ml_vimgrep", &["-U", "--vimgrep", PATTERN, "ml.txt"], |c| {
        c.vimgrep = true;
        c.column = true;
        c.line_number = true;
        c.with_filename = true;
    });
    standard(
        "ml_vimgrep_color",
        &["-U", "--vimgrep", "--color=always", PATTERN, "ml.txt"],
        |c| {
            c.vimgrep = true;
            c.column = true;
            c.line_number = true;
            c.with_filename = true;
            c.color_choice = neog_common::ColorChoice::Always;
        },
    );
}

#[test]
fn max_columns_applies_per_line_of_a_block() {
    standard(
        "ml_max_columns",
        &["-U", "-M", "4", PATTERN, "ml.txt"],
        |c| c.max_columns = Some(4),
    );
    standard(
        "ml_max_columns_preview",
        &["-U", "-M", "2", "--max-columns-preview", PATTERN, "ml.txt"],
        |c| {
            c.max_columns = Some(2);
            c.max_columns_preview = true;
        },
    );
}

#[test]
fn trim_applies_per_line_of_a_block() {
    standard("ml_trim", &["-U", "--trim", PATTERN, "ml.txt"], |c| {
        c.trim_ascii = true;
    });
}

#[test]
fn json_writes_one_message_per_connected_run_of_lines() {
    let mut printer = JsonPrinter::new(&PrinterConfig {
        output_mode: OutputMode::Json,
        ..PrinterConfig::default()
    });
    let actual = drive(&mut printer, ML, ML_BLOCKS, "ml.txt");
    let expected = golden("ml_json", &["--json", "-U", PATTERN, "ml.txt"], None);
    assert_bytes_eq(
        &normalize_times(&actual),
        &normalize_times(&expected),
        "ml_json",
    );
}

#[test]
fn json_block_with_two_lines() {
    let mut printer = JsonPrinter::new(&PrinterConfig {
        output_mode: OutputMode::Json,
        ..PrinterConfig::default()
    });
    let actual = drive(&mut printer, M, M_BLOCKS, "m.txt");
    let expected = golden("ml_json_small", &["--json", "-U", "a\\nb", "m.txt"], None);
    assert_bytes_eq(
        &normalize_times(&actual),
        &normalize_times(&expected),
        "ml_json_small",
    );
}

#[test]
fn summary_counts_a_block_once() {
    let config = PrinterConfig {
        output_mode: OutputMode::Summary(SummaryKind::Count),
        ..PrinterConfig::default()
    };
    let mut printer = SummaryPrinter::new(&config, SummaryKind::Count);
    let actual = drive_counting(&mut printer, (M, M_BLOCKS), ("m.txt", Counted::Matches));
    let expected = golden("ml_count", &["-U", "-c", "a\\nb", "m.txt"], None);
    assert_bytes_eq(&actual, &expected, "ml_count");
}

fn replacing(config: &mut PrinterConfig, template: &[u8]) {
    config.line_number = true;
    config.replacement = Some(ReplacementTemplate::parse(template));
}

#[test]
fn a_replacement_that_shortens_a_block_prints_the_lines_it_has() {
    standard(
        "ml_replace_fewer",
        &["-U", "-n", "-r", "X", PATTERN, "ml.txt"],
        |c| replacing(c, b"X"),
    );
    standard(
        "ml_replace_empty",
        &["-U", "-n", "-r", "", PATTERN, "ml.txt"],
        |c| replacing(c, b""),
    );
}

#[test]
fn a_replacement_that_lengthens_a_block_prints_the_lines_it_has() {
    standard(
        "ml_replace_more",
        &[
            "-U", "-n", "-b", "--column", "-r", "X\nY\nZ", PATTERN, "ml.txt",
        ],
        |c| {
            replacing(c, b"X\nY\nZ");
            c.byte_offset = true;
            c.column = true;
        },
    );
    standard(
        "ml_replace_more_color",
        &[
            "-U",
            "--color=always",
            "-n",
            "-r",
            "X\nY",
            PATTERN,
            "ml.txt",
        ],
        |c| {
            replacing(c, b"X\nY");
            c.color_choice = neog_common::ColorChoice::Always;
        },
    );
}

#[test]
fn a_replacement_is_split_for_only_matching_and_vimgrep() {
    standard(
        "ml_replace_only_matching",
        &["-U", "-n", "-o", "-r", "X\nY", PATTERN, "ml.txt"],
        |c| {
            replacing(c, b"X\nY");
            c.only_matching = true;
        },
    );
    standard(
        "ml_replace_vimgrep",
        &["-U", "--vimgrep", "-r", "X\nY", PATTERN, "ml.txt"],
        |c| {
            replacing(c, b"X\nY");
            c.vimgrep = true;
            c.column = true;
            c.with_filename = true;
        },
    );
}

#[test]
fn only_matching_skips_an_empty_match_in_a_block() {
    standard(
        "ml_only_matching_empty",
        &["-U", "-o", "^$", "e.txt"],
        |c| {
            c.only_matching = true;
        },
    );
    standard("ml_plain_empty_line", &["-U", "-n", "^$", "e.txt"], |c| {
        c.line_number = true;
    });
}
