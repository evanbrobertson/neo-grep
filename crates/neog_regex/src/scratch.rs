//! Per-worker mutable state for the engines: caches allocated once, reused for every file.

use regex_automata::meta::Cache;
use regex_automata::util::captures::Captures;

use crate::compile::CompiledEngine;
use crate::ops::MatchRange;

/// Everything an engine mutates while it searches. A worker builds one at startup. After
/// that no search allocates.
#[derive(Debug)]
pub struct SearchScratch {
    pub(crate) cache: Option<Cache>,
    pub(crate) captures: Option<Captures>,
    pub(crate) groups: Vec<Option<MatchRange>>,
    pub(crate) window_is_ascii: bool,
}

impl SearchScratch {
    /// Allocates the scratch an engine built by `compile_engine` needs.
    pub fn new(engine: &CompiledEngine) -> Self {
        let regex = engine.engine().regex();
        let group_count = usize::from(engine.props().slot_group_count());
        assert!(group_count >= 1, "group 0 always exists");
        let scratch = Self {
            cache: regex.map(regex_automata::meta::Regex::create_cache),
            captures: regex.map(regex_automata::meta::Regex::create_captures),
            groups: vec![None; group_count],
            window_is_ascii: false,
        };
        assert_eq!(scratch.groups.len(), group_count);
        scratch
    }

    /// The capture groups of the last `find_captures` call. Index 0 is the whole match.
    pub fn group_ranges(&self) -> &[Option<MatchRange>] {
        &self.groups
    }

    /// True when the current window holds only ASCII. Meaningful only for engines that
    /// gate on it.
    pub fn window_is_ascii(&self) -> bool {
        self.window_is_ascii
    }

    /// Bytes the regex cache holds, 0 for the literal engines.
    pub fn cache_memory_bytes(&self) -> usize {
        self.cache.as_ref().map_or(0, Cache::memory_usage)
    }
}
