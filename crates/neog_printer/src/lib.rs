//! `neog_printer`: output formatting for `neog`.
//!
//! Three printers implement `neog_common::PrinterSink`: [`StandardPrinter`],
//! [`SummaryPrinter`], and [`JsonPrinter`]. The search loop is generic over the printer, so each
//! one gets its own copy of the hot loop. A printer appends to the worker's output buffer and
//! never touches stdout. [`Printer`] picks one from a `PrinterConfig`, and [`FilesPrinter`]
//! prints the paths of `--files`.
//!
//! The output matches `rg 16.0.0` byte for byte. The tests in `tests/` compare each printer with
//! golden files that `rg` wrote, and sample over a thousand flag combinations the same way.
//!
//! # Cost model
//!
//! * `begin_file` copies the path into a 4 KiB buffer and formats nothing. The first line that
//!   prints (or `end_file`, for a binary-file message) formats the path once per file.
//! * A line prints with a few `extend_from_slice` calls. Line numbers bump their ASCII digits in
//!   place when the next line follows the last.
//! * `--json` scans each line body with a `pulp` SIMD kernel. A body with no escape and no byte
//!   above 0x7F is copied as is. Anything else takes the cold scalar path.
//! * `begin_file`, `write_match_line`, `write_batch`, and `end_file` allocate nothing once the
//!   printer exists. Hyperlinks are the exception: `std::fs::canonicalize` allocates, so a
//!   hyperlink-enabled printer allocates once per file that prints.
//!
//! # What the printers expect from the searcher
//!
//! * `PrinterConfig::color_choice` is already resolved: `Auto` prints no colour.
//! * `StandardPrinter::new` takes the `-A`/`-B`/`-C` settings, because `rg` separates the output
//!   of two files with the context separator only when context is on.
//! * A line that carries more matches than one call holds is sent in chunks. The first chunk has
//!   no `LINE_FLAG_CONTINUATION`, later ones have it, and the last has `LINE_FLAG_FINAL`. A call
//!   with neither flag and fewer than `MATCH_SPAN_SLAB_CAPACITY` spans is a whole line.
//! * `FileStats::matched_lines` is the line count for `--stats` and the JSON stats. `rg` counts
//!   a `-U` match as its lines there and as one match in `-c`, so the searcher reports a block
//!   that a match can span with `FileStats::record_spanning_block`, and the summary printer
//!   prints `FileStats::counted_lines`. For `-c --count-matches -v` the summary printer expects
//!   at least one match per matched line, as `rg` counts.
//! * Under `-U`, `rg` prints every matching block line by line when the pattern can match a
//!   line terminator or holds an anchor, even a block of one line: a replacement is split into
//!   lines and `-o` skips empty matches. The caller turns this on with
//!   `Printer::set_block_output`, since only the compiled pattern knows.
//! * `MatchLineView::line_number` is ignored unless `PrinterConfig::line_number` is set, as in
//!   `rg`, so a searcher may always count lines.
//! * `ColorValue::Ansi(0..=7)` prints as a named colour (`\x1b[31m`), which is what `--colors
//!   match:fg:red` gives. `rg` prints a numeric `--colors match:fg:1` as `\x1b[38;5;1m`, and
//!   the frozen `ColorValue` cannot tell the two apart.
//! * `bytes printed` in `--stats` and in the JSON `end` message counts the bytes a printer
//!   appended for the file, without colour and hyperlink escapes. The printers keep that count,
//!   so a searcher may leave `FileStats::bytes_printed` at zero. A caller that sums
//!   `FileStats` over files takes the count from `Printer::bytes_printed`.

#![forbid(unsafe_code)]

mod emit;
mod escape;
mod item;
mod json;
mod lineno;
mod link;
mod multiline;
mod path;
mod printer;
mod report;
mod settings;
mod standard;
mod style;
mod summary;
mod text;

pub use escape::JsonEscaper;
pub use json::JsonPrinter;
pub use lineno::LineNumberFormatter;
pub use printer::{FilesPrinter, Printer};
pub use standard::StandardPrinter;
pub use summary::SummaryPrinter;

/// Every printer moves to a worker thread.
const _: () = {
    const fn assert_send<T: Send>() {}
    assert_send::<StandardPrinter>();
    assert_send::<SummaryPrinter>();
    assert_send::<JsonPrinter>();
    assert_send::<FilesPrinter>();
    assert_send::<Printer>();
};
