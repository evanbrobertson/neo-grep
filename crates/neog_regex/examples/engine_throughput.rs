//! Before/after throughput of the custom engines on a synthetic source-code corpus.
//!
//! `cargo run --release -p neog_regex --example engine_throughput [megabytes | file]`
//!
//! A number sets the size of the synthetic corpus. A path searches that file instead.
//!
//! For each pattern it counts matches window by window, the way `--count-matches` does, with
//! the engine the selector picks and with `regex-automata` forced. Every engine must find
//! the same number of matches.

use std::time::Instant;

use neog_common::{CaseMode, SearchConfig};
use neog_regex::{
    CompiledEngine, EngineOps, ForcedEngine, SearchEngine, SearchScratch, compile_engine,
    compile_forced,
};

const WINDOW_BYTES: usize = 32 * 1024;

/// A pattern and its flags: `i` for `-i`, `w` for `-w`.
const PATTERNS: [(&str, &str); 51] = [
    ("ERR[0-9]{3}", ""),
    ("[A-Z]{2}-[0-9]{4}", ""),
    ("warn[0-9]{2}", "i"),
    ("[0-9]{4}-[0-9]{2}-[0-9]{2}", ""),
    ("0x[0-9a-f]{8}", ""),
    ("[a-z]+@[a-z]+\\.com", ""),
    ("fn [a-z_]+\\(", ""),
    ("TODO|FIXME|XXX", ""),
    ("\\bimpl\\b", ""),
    ("^use ", ""),
    ("\\);$", ""),
    ("let (mut )?[a-z_]+ =", ""),
    ("[a-z]+_[a-z]+_[a-z]+", ""),
    ("https?://[a-z./]+", ""),
    ("[0-9]+\\.[0-9]+", ""),
    ("(foo|bar|baz)[0-9]+", ""),
    ("\\w+Error", ""),
    ("unsafe", "i"),
    ("kernel", "i"),
    ("s[a-z]{3}s", "i"),
    ("\\s+$", ""),
    ("\"[^\"]*\"", ""),
    ("//.*TODO", ""),
    ("[A-Z][a-z]+[A-Z][a-z]+", ""),
    ("needle_that_is_never_present", ""),
    ("data", "w"),
    ("error", "w"),
    ("error", "iw"),
    ("timeout|refused|reset", "i"),
    ("qqqxx|zzzyy|jjjkk", "i"),
    ("tim|ref|res", "i"),
    ("(foo|bar|baz)_[a-z]{3,6}", ""),
    ("(GET|POST|PUT) /api/v[0-9]/[a-z]+", ""),
    ("connection (lost|closed)", "i"),
    ("let mut [a-z_]+", ""),
    ("user_id=[0-9]+", ""),
    ("fn [a-z_]+_handler", ""),
    ("error|warn|fatal", ""),
    ("unsafe\\s*\\{", ""),
    // The rest of the `regex-stress` set of `cargo xtask bench`.
    ("warning", "i"),
    ("[0-9]{1,3}\\.[0-9]{1,3}\\.[0-9]{1,3}\\.[0-9]{1,3}", ""),
    ("\\b[a-f0-9]{8}\\b", ""),
    ("[A-Za-z_][A-Za-z0-9_]*::new", ""),
    ("[0-9]{4}-[0-9]{2}-[0-9]{2}T[0-9]{2}:[0-9]{2}", ""),
    ("\\w+@\\w+\\.com", ""),
    ("[A-Z][a-z]+Error", ""),
    ("0x[0-9a-fA-F]{8}", ""),
    ("^\\s*//.*TODO", ""),
    ("[A-Za-z0-9]{40,}", ""),
    ("status=(4|5)[0-9]{2}", ""),
    ("\\bimpl<[A-Z]>", ""),
];

struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        self.0.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }

    fn below(&mut self, bound: usize) -> usize {
        usize::try_from(self.next() % bound as u64).unwrap_or(0)
    }
}

const WORDS: [&str; 24] = [
    "let",
    "mut",
    "fn",
    "impl",
    "use",
    "self",
    "value",
    "buffer",
    "index",
    "kernel",
    "state",
    "Result",
    "Option",
    "parse_line",
    "next_match",
    "ParseError",
    "sizes",
    "stats",
    "foo",
    "bar",
    "unsafe",
    "return",
    "match",
    "while",
];

fn make_line(rng: &mut Rng, out: &mut Vec<u8>) {
    let kind = rng.below(40);
    let line = match kind {
        0 => format!("// TODO: handle {} here", WORDS[rng.below(WORDS.len())]),
        1 => format!(
            "ERR{} failed at 0x{:08x}",
            100 + rng.below(900),
            u32::try_from(rng.next() & 0xFFFF_FFFF).unwrap_or(0)
        ),
        2 => format!(
            "WARN{:02} slow path in {}",
            rng.below(100),
            WORDS[rng.below(24)]
        ),
        3 => format!(
            "{}-{:04} 2024-{:02}-{:02}",
            "QX",
            rng.below(10_000),
            1 + rng.below(12),
            1 + rng.below(28)
        ),
        4 => "see https://example.com/docs/index.html and mail me@host.com".to_owned(),
        5 => format!(
            "use std::{}::{};",
            WORDS[rng.below(24)],
            WORDS[rng.below(24)]
        ),
        6 => "    return Err(ParseError::new(\"bad input\"));   ".to_owned(),
        _ => {
            let count = 2 + rng.below(9);
            let words: Vec<&str> = (0..count).map(|_| WORDS[rng.below(WORDS.len())]).collect();
            format!(
                "    let {} = {}({}.{});",
                words.join("_"),
                words[0],
                rng.below(1000),
                rng.below(100)
            )
        }
    };
    out.extend_from_slice(line.as_bytes());
    out.push(b'\n');
}

fn corpus(megabytes: usize) -> Vec<u8> {
    let mut rng = Rng(0x00C0_FFEE);
    let mut text = Vec::with_capacity(megabytes << 20);
    while text.len() < megabytes << 20 {
        make_line(&mut rng, &mut text);
    }
    text
}

fn windows(text: &[u8]) -> Vec<&[u8]> {
    let mut windows = Vec::new();
    let mut start = 0;
    while start < text.len() {
        let mut end = (start + WINDOW_BYTES).min(text.len());
        if let Some(newline) = text[start..end].iter().rposition(|&b| b == b'\n') {
            end = start + newline + 1;
        }
        windows.push(&text[start..end]);
        start = end;
    }
    windows
}

fn count_window<E: EngineOps>(engine: &E, scratch: &mut SearchScratch, hay: &[u8]) -> u64 {
    engine.begin_window(hay, scratch);
    let (mut at, mut count) = (0, 0);
    while let Some(found) = engine.find_next_match(hay, at, scratch) {
        count += 1;
        at = if found.is_empty() {
            found.end + 1
        } else {
            found.end
        };
        if at > hay.len() {
            break;
        }
    }
    count
}

fn count_all(compiled: &CompiledEngine, windows: &[&[u8]]) -> u64 {
    let mut scratch = SearchScratch::new(compiled);
    let mut total = 0;
    for hay in windows {
        total += match compiled.engine() {
            SearchEngine::SingleLiteral(e) => count_window(e, &mut scratch, hay),
            SearchEngine::AsciiCaseInsensitiveLiteral(e) => count_window(e, &mut scratch, hay),
            SearchEngine::MultiLiteral(e) => count_window(&**e, &mut scratch, hay),
            SearchEngine::RegexAutomata(e) => count_window(&**e, &mut scratch, hay),
            SearchEngine::ShortBitap(e) => count_window(&**e, &mut scratch, hay),
            SearchEngine::CustomFlatDfa(e) => count_window(&**e, &mut scratch, hay),
            SearchEngine::CustomBoundedNfa(e) => count_window(&**e, &mut scratch, hay),
        };
    }
    total
}

/// Best of three runs, as megabytes per second, with the match count.
fn measure(compiled: &CompiledEngine, windows: &[&[u8]], bytes: usize) -> (f64, u64) {
    let mut best = f64::MAX;
    let mut count = 0;
    for _ in 0..3 {
        let started = Instant::now();
        count = count_all(compiled, windows);
        best = best.min(started.elapsed().as_secs_f64());
    }
    let kib = f64::from(u32::try_from(bytes >> 10).unwrap_or(u32::MAX));
    (kib * 1024.0 / best / 1e6, count)
}

/// MB/s of a forced engine, or a dash when the pattern is not eligible for it.
fn forced_column(
    cfg: &SearchConfig,
    kind: ForcedEngine,
    windows: &[&[u8]],
    bytes: usize,
) -> String {
    match compile_forced(cfg, kind) {
        Ok(Some(compiled)) => format!("{:.0}", measure(&compiled, windows, bytes).0),
        _ => "-".to_owned(),
    }
}

fn main() {
    let arg = std::env::args().nth(1);
    let text = match arg.as_deref() {
        Some(path) if std::path::Path::new(path).is_file() => match std::fs::read(path) {
            Ok(bytes) => bytes,
            Err(error) => {
                eprintln!("{path}: {error}");
                return;
            }
        },
        other => corpus(other.and_then(|arg| arg.parse().ok()).unwrap_or(20)),
    };
    let windows = windows(&text);
    let sample = &windows[..windows.len().min(64)];
    let sample_bytes: usize = sample.iter().map(|window| window.len()).sum();
    println!("corpus {} bytes, {} windows", text.len(), windows.len());
    println!(
        "{:<30} {:<2} {:<12} {:>8} {:>8} {:>8} {:>8} {:>8} {:>9}",
        "pattern", "fl", "selected", "MB/s", "meta", "bitap", "dfa", "nfa", "matches"
    );
    let only = std::env::args().nth(2).filter(|only| !only.is_empty());
    let quick = std::env::args().nth(3).is_some();
    for (pattern, flags) in PATTERNS {
        if only.as_deref().is_some_and(|only| !pattern.contains(only)) {
            continue;
        }
        let cfg = SearchConfig {
            patterns: vec![pattern.to_owned()],
            word_regexp: flags.contains('w'),
            case_mode: if flags.contains('i') {
                CaseMode::Insensitive
            } else {
                CaseMode::Sensitive
            },
            ..SearchConfig::default()
        };
        let Ok(selected) = compile_engine(&cfg) else {
            continue;
        };
        let Ok(Some(meta)) = compile_forced(&cfg, ForcedEngine::RegexAutomata) else {
            continue;
        };
        let (fast, fast_count) = measure(&selected, &windows, text.len());
        let (slow, slow_count) = measure(&meta, &windows, text.len());
        assert_eq!(fast_count, slow_count, "{pattern}: engines disagree");
        let (bitap, dfa, nfa) = if quick {
            (String::new(), String::new(), String::new())
        } else {
            (
                forced_column(&cfg, ForcedEngine::ShortBitap, &windows, text.len()),
                forced_column(&cfg, ForcedEngine::FlatDfa, &windows, text.len()),
                forced_column(&cfg, ForcedEngine::BoundedNfa, sample, sample_bytes),
            )
        };
        let name = selected
            .engine()
            .kind_name()
            .replace("ascii-case-insensitive-literal", "ascii-ci-lit");
        let row = format!("{fast:>8.0} {slow:>8.0} {bitap:>8} {dfa:>8} {nfa:>8} {fast_count:>9}");
        println!("{pattern:<30} {flags:<2} {name:<12} {row}");
    }
}
