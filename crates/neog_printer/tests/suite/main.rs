//! Black-box tests: drive each printer through `PrinterSink` and compare its output, byte for
//! byte, with `rg 16.0.0`.

mod fixtures;
mod harness;
mod json;
mod standard;
mod summary;
