//! Per-worker mutable state for the engines: caches allocated once, reused for every file.

use regex_automata::meta::Cache;
use regex_automata::util::captures::Captures;

use crate::compile::{CompiledEngine, SearchEngine};
use crate::dfa::DfaScratch;
use crate::nfa::NfaScratch;
use crate::ops::MatchRange;

/// Everything an engine mutates while it searches. A worker builds one at startup. After
/// that no search allocates.
#[derive(Debug)]
pub struct SearchScratch {
    pub(crate) cache: Option<Cache>,
    pub(crate) captures: Option<Captures>,
    pub(crate) groups: Vec<Option<MatchRange>>,
    pub(crate) window_is_ascii: bool,
    pub(crate) dfa: Option<Box<DfaScratch>>,
    pub(crate) nfa: Option<NfaScratch>,
}

impl SearchScratch {
    /// Allocates the scratch an engine built by `compile_engine` needs.
    pub fn new(engine: &CompiledEngine) -> Self {
        let regex = engine.engine().regex();
        let group_count = usize::from(engine.props().slot_group_count());
        let (dfa, nfa) = match engine.engine() {
            SearchEngine::CustomFlatDfa(dfa) => (Some(Box::new(dfa.new_scratch())), None),
            SearchEngine::CustomBoundedNfa(nfa) => (None, Some(NfaScratch::new(nfa.nfa()))),
            _ => (None, None),
        };
        assert!(group_count >= 1, "group 0 always exists");
        let scratch = Self {
            cache: regex.map(regex_automata::meta::Regex::create_cache),
            captures: regex.map(regex_automata::meta::Regex::create_captures),
            groups: vec![None; group_count],
            window_is_ascii: false,
            dfa,
            nfa,
        };
        assert_eq!(scratch.groups.len(), group_count);
        scratch
    }

    /// Forgets that the DFA cache thrashed on an earlier file. A file that thrashes the cache
    /// does not make every later file search with the slow simulator.
    pub fn begin_file(&mut self) {
        if let Some(dfa) = self.dfa.as_mut() {
            dfa.thrashed = false;
        }
        assert!(!self.dfa_fell_back());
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

    /// True when the DFA cache thrashed and the bounded NFA now serves this scratch.
    pub fn dfa_fell_back(&self) -> bool {
        self.dfa.as_ref().is_some_and(|dfa| dfa.thrashed)
    }

    /// Bytes the regex cache and the DFA tables hold, 0 for the literal engines.
    pub fn cache_memory_bytes(&self) -> usize {
        self.cache.as_ref().map_or(0, Cache::memory_usage)
            + self.dfa.as_ref().map_or(0, |dfa| dfa.memory_bytes())
    }
}
