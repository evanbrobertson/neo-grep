//! A printer that remembers one fact about the file it just printed.
//!
//! `rg` prints nothing for `-c` and `--count-matches` on a file that stopped at a NUL byte,
//! and the file does not count as a match, so the exit status needs to know.

use neog_common::{
    BinaryMode, CaptureSlots, FileOffset, FileStats, MatchBatchView, MatchLineView, OutputMode,
    PrinterConfig, PrinterSink, SearchStats, SearchTarget, SummaryKind,
};
use neog_printer::Printer;

pub struct Observed {
    inner: Printer,
    /// `-c` or `--count-matches`.
    counting: bool,
    configured: BinaryMode,
    /// The file being printed stops at its first NUL.
    quits_at_nul: bool,
    /// The last file stopped at a NUL, so a count printer printed nothing for it.
    stopped_at_nul: bool,
}

impl Observed {
    pub fn new(inner: Printer, config: &PrinterConfig) -> Self {
        let counting = matches!(
            config.output_mode,
            OutputMode::Summary(SummaryKind::Count | SummaryKind::CountMatches)
        );
        Self {
            inner,
            counting,
            configured: config.binary_mode,
            quits_at_nul: false,
            stopped_at_nul: false,
        }
    }

    /// Bytes the printer has written over all files.
    pub fn bytes_printed(&self) -> u64 {
        self.inner.bytes_printed()
    }

    /// True when the last file printed no count because it stopped at a NUL byte.
    pub fn count_discarded(&self) -> bool {
        self.counting && self.stopped_at_nul
    }
}

impl PrinterSink for Observed {
    fn begin_file(&mut self, target: &SearchTarget<'_>, out: &mut Vec<u8>) {
        self.quits_at_nul = target.binary_mode(self.configured) == BinaryMode::Quit;
        self.stopped_at_nul = false;
        self.inner.begin_file(target, out);
    }

    fn write_match_line(
        &mut self,
        view: &MatchLineView<'_>,
        captures: &CaptureSlots,
        out: &mut Vec<u8>,
    ) {
        self.inner.write_match_line(view, captures, out);
    }

    fn write_batch(&mut self, batch: &MatchBatchView<'_>, out: &mut Vec<u8>) {
        self.inner.write_batch(batch, out);
    }

    fn on_binary_detected(&mut self, offset: FileOffset) {
        self.inner.on_binary_detected(offset);
    }

    fn plain_chunk_prefix(&mut self) -> Option<&[u8]> {
        self.inner.plain_chunk_prefix()
    }

    fn account_direct_bytes(&mut self, bytes: u64) {
        self.inner.account_direct_bytes(bytes);
    }

    fn needs_match_spans(&self) -> bool {
        self.inner.needs_match_spans()
    }

    fn joins_adjacent_blocks(&self) -> bool {
        self.inner.joins_adjacent_blocks()
    }

    fn counts_empty_match_at_end(&self) -> bool {
        self.inner.counts_empty_match_at_end()
    }

    fn quit_after_first_match(&self) -> bool {
        self.inner.quit_after_first_match()
    }

    fn stop_after_binary_match(&self) -> bool {
        self.inner.stop_after_binary_match()
    }

    fn end_file(
        &mut self,
        binary_offset: Option<FileOffset>,
        stats: &FileStats,
        out: &mut Vec<u8>,
    ) {
        self.stopped_at_nul = self.quits_at_nul && binary_offset.is_some();
        self.inner.end_file(binary_offset, stats, out);
    }

    fn finish(&mut self, total: &SearchStats, out: &mut Vec<u8>) {
        self.inner.finish(total, out);
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use neog_common::SearchConfig;

    use super::*;

    fn observed(output_mode: OutputMode) -> Observed {
        let config = PrinterConfig {
            output_mode,
            ..PrinterConfig::default()
        };
        let printer = Printer::new(&config, &SearchConfig::default());
        Observed::new(printer, &config)
    }

    fn file(observed: &mut Observed, target: &SearchTarget<'_>, binary: Option<u64>) {
        let mut out = Vec::new();
        observed.begin_file(target, &mut out);
        observed.end_file(binary.map(FileOffset), &FileStats::started(), &mut out);
    }

    #[test]
    fn only_a_walked_file_that_stops_at_a_nul_discards_its_count() {
        let mut counting = observed(OutputMode::Summary(SummaryKind::Count));
        let walked = SearchTarget::walked(Path::new("a"), None);
        file(&mut counting, &walked, Some(70_000));
        assert!(counting.count_discarded());
        file(&mut counting, &walked, None);
        assert!(!counting.count_discarded(), "the next file starts clean");
        file(
            &mut counting,
            &SearchTarget::explicit(Path::new("b")),
            Some(5),
        );
        assert!(
            !counting.count_discarded(),
            "an explicit file converts, so it counts"
        );
    }

    #[test]
    fn other_printers_never_discard() {
        let mut listing = observed(OutputMode::Summary(SummaryKind::FilesWithMatches));
        file(
            &mut listing,
            &SearchTarget::walked(Path::new("a"), None),
            Some(1),
        );
        assert!(!listing.count_discarded());
    }
}
