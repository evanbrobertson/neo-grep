//! Black-box tests: drive each printer through `PrinterSink` and compare its output, byte for
//! byte, with `rg 16.0.0`.

mod binary;
mod chunks;
mod fixtures;
mod harness;
mod hyperlink;
mod json;
mod matrix;
mod matrix_more;
mod multiline;
mod standard;
mod summary;
