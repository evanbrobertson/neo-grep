//! Per-file and whole-run counters, the numbers behind `--stats` and the JSON summary.

use std::time::Duration;

const NANOS_PER_SECOND: u64 = 1_000_000_000;

/// Converts nanoseconds to a `Duration`.
fn duration_from_nanos(elapsed_nanos: u64) -> Duration {
    Duration::new(
        elapsed_nanos / NANOS_PER_SECOND,
        u32::try_from(elapsed_nanos % NANOS_PER_SECOND).unwrap_or(0),
    )
}

/// `elapsed` in nanoseconds, saturating at `u64::MAX` (about 584 years).
pub fn nanos_of(elapsed: Duration) -> u64 {
    u64::try_from(elapsed.as_nanos()).unwrap_or(u64::MAX)
}

const _: () = assert!(std::mem::align_of::<FileStats>() <= 8);
const _: () = assert!(std::mem::size_of::<FileStats>() <= 72);
const _: () = assert!(std::mem::size_of::<SearchStats>() <= 56);

/// Counters for one file. A worker fills one and hands it to `PrinterSink::end_file`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct FileStats {
    /// Time spent searching this file.
    pub elapsed_nanos: u64,
    /// 1 once the file was searched, else 0.
    pub searches: u64,
    /// 1 when the file had a match, else 0.
    pub searches_with_match: u64,
    /// Bytes the searcher read.
    pub bytes_searched: u64,
    /// Bytes written outside the printer, by the bulk `-v` copy. A caller adds what the
    /// printer wrote, which leaves out colour and hyperlink escapes as `rg` does.
    pub bytes_printed: u64,
    /// Lines that matched.
    pub matched_lines: u64,
    /// Matches, which can exceed `matched_lines`.
    pub matches: u64,
    /// Lines inside `-U` blocks that a match can span, already part of `matched_lines`.
    pub spanning_lines: u64,
    /// Matches inside those blocks.
    pub spanning_matches: u64,
}

impl FileStats {
    /// Counters for a file that is about to be searched.
    pub fn started() -> Self {
        Self {
            searches: 1,
            ..Self::default()
        }
    }

    /// Records one matching line with `match_count` matches on it.
    pub fn record_matched_line(&mut self, match_count: u64) {
        assert!(self.searches > 0, "a file is searched before it matches");
        self.matched_lines = self.matched_lines.saturating_add(1);
        self.matches = self.matches.saturating_add(match_count);
        self.searches_with_match = 1;
    }

    /// Records a `-U` block of `lines` lines that a match can span, holding `match_count`
    /// matches. `--stats` counts its lines, while `-c` counts its matches.
    pub fn record_spanning_block(&mut self, lines: u64, match_count: u64) {
        assert!(lines > 0, "a block has a line");
        self.record_matched_line(match_count);
        self.matched_lines = self.matched_lines.saturating_add(lines - 1);
        self.spanning_lines = self.spanning_lines.saturating_add(lines);
        self.spanning_matches = self.spanning_matches.saturating_add(match_count);
        assert!(self.spanning_lines <= self.matched_lines);
    }

    /// What `-c` prints. `rg` counts a block that a match can span once per match.
    pub fn counted_lines(&self) -> u64 {
        assert!(self.spanning_lines <= self.matched_lines);
        (self.matched_lines - self.spanning_lines).saturating_add(self.spanning_matches)
    }

    /// True when at least one line matched.
    pub fn has_match(&self) -> bool {
        self.searches_with_match > 0
    }

    /// The time spent as a `Duration`.
    pub fn elapsed(&self) -> Duration {
        duration_from_nanos(self.elapsed_nanos)
    }
}

/// Counters for the whole run, summed over every file.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct SearchStats {
    /// Time spent searching, summed over files.
    pub elapsed_nanos: u64,
    /// Files searched.
    pub searches: u64,
    /// Files with at least one match.
    pub searches_with_match: u64,
    /// Bytes the searcher read.
    pub bytes_searched: u64,
    /// Bytes the printer wrote.
    pub bytes_printed: u64,
    /// Lines that matched.
    pub matched_lines: u64,
    /// Matches.
    pub matches: u64,
}

impl SearchStats {
    /// Adds one file's counters.
    pub fn add_file(&mut self, file: &FileStats) {
        assert!(file.searches_with_match <= file.searches);
        self.elapsed_nanos = self.elapsed_nanos.saturating_add(file.elapsed_nanos);
        self.searches = self.searches.saturating_add(file.searches);
        self.searches_with_match = self
            .searches_with_match
            .saturating_add(file.searches_with_match);
        self.bytes_searched = self.bytes_searched.saturating_add(file.bytes_searched);
        self.bytes_printed = self.bytes_printed.saturating_add(file.bytes_printed);
        self.matched_lines = self.matched_lines.saturating_add(file.matched_lines);
        self.matches = self.matches.saturating_add(file.matches);
    }

    /// Adds another worker's totals.
    pub fn merge(&mut self, other: &SearchStats) {
        assert!(other.searches_with_match <= other.searches);
        self.elapsed_nanos = self.elapsed_nanos.saturating_add(other.elapsed_nanos);
        self.searches = self.searches.saturating_add(other.searches);
        self.searches_with_match = self
            .searches_with_match
            .saturating_add(other.searches_with_match);
        self.bytes_searched = self.bytes_searched.saturating_add(other.bytes_searched);
        self.bytes_printed = self.bytes_printed.saturating_add(other.bytes_printed);
        self.matched_lines = self.matched_lines.saturating_add(other.matched_lines);
        self.matches = self.matches.saturating_add(other.matches);
    }

    /// True when at least one file matched.
    pub fn has_match(&self) -> bool {
        self.searches_with_match > 0
    }

    /// The time spent as a `Duration`.
    pub fn elapsed(&self) -> Duration {
        duration_from_nanos(self.elapsed_nanos)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matched_lines_accumulate_matches() {
        let mut file = FileStats::started();
        assert!(!file.has_match());
        file.record_matched_line(3);
        file.record_matched_line(1);
        assert!(file.has_match());
        assert_eq!(
            (file.matched_lines, file.matches, file.searches_with_match),
            (2, 4, 1)
        );
    }

    #[test]
    fn a_spanning_block_counts_lines_for_stats_and_matches_for_c() {
        let mut file = FileStats::started();
        file.record_matched_line(1);
        file.record_spanning_block(3, 2);
        assert_eq!((file.matched_lines, file.matches), (4, 3));
        assert_eq!(file.counted_lines(), 3);
    }

    #[test]
    #[should_panic(expected = "searched before")]
    fn a_match_needs_a_search() {
        FileStats::default().record_matched_line(1);
    }

    #[test]
    fn run_totals_sum_files_and_workers() {
        let mut matched = FileStats::started();
        matched.record_matched_line(2);
        matched.bytes_searched = 100;
        matched.bytes_printed = 10;
        matched.elapsed_nanos = 1_500_000_000;
        let quiet = FileStats {
            bytes_searched: 50,
            ..FileStats::started()
        };
        let mut worker = SearchStats::default();
        worker.add_file(&matched);
        worker.add_file(&quiet);
        assert_eq!(worker.searches, 2);
        assert_eq!(worker.searches_with_match, 1);
        assert_eq!(worker.bytes_searched, 150);
        let mut total = SearchStats::default();
        total.merge(&worker);
        total.merge(&worker);
        assert_eq!(
            (total.searches, total.matches, total.bytes_printed),
            (4, 4, 20)
        );
        assert!(total.has_match());
        assert_eq!(total.elapsed(), Duration::from_secs(3));
    }

    #[test]
    fn counters_saturate_instead_of_wrapping() {
        let mut total = SearchStats {
            matches: u64::MAX,
            ..SearchStats::default()
        };
        total.merge(&SearchStats {
            matches: 5,
            ..SearchStats::default()
        });
        assert_eq!(total.matches, u64::MAX);
        assert_eq!(nanos_of(Duration::MAX), u64::MAX);
        assert_eq!(duration_from_nanos(u64::MAX).as_secs(), 18_446_744_073);
    }

    #[test]
    fn elapsed_keeps_sub_second_precision() {
        let stats = FileStats {
            elapsed_nanos: 2_000_000_123,
            ..FileStats::default()
        };
        assert_eq!(stats.elapsed(), Duration::new(2, 123));
    }
}
