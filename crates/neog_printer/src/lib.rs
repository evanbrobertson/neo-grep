//! `neog_printer`: output formatting.
//!
//! Three printers implement `neog_common::PrinterSink`: `StandardPrinter`, `SummaryPrinter`,
//! and `JsonPrinter`. The search loop is generic over the printer, so each one is compiled
//! into its own copy of the hot loop. Every printer writes into the worker's output buffer
//! and never touches stdout.

#![deny(unsafe_code)]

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
