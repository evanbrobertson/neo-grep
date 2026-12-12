//! Seeded text generators behind the corpus presets: log lines, prose, and source code.

/// A xorshift64* generator. The corpus must not change between runs or machines.
#[derive(Debug, Clone)]
pub struct Rng(u64);

impl Rng {
    pub fn new(seed: u64) -> Self {
        Self(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1)
    }

    pub fn next_u64(&mut self) -> u64 {
        let mut state = self.0;
        state ^= state >> 12;
        state ^= state << 25;
        state ^= state >> 27;
        self.0 = state;
        state.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }

    /// A value in `0..bound`.
    pub fn below(&mut self, bound: u64) -> u64 {
        assert!(bound > 0);
        (self.next_u64() >> 11) % bound
    }

    pub fn pick<'a>(&mut self, items: &[&'a str]) -> &'a str {
        assert!(!items.is_empty());
        let index = usize::try_from(self.below(items.len() as u64)).unwrap_or(0);
        items[index]
    }

    /// True once in `n` draws.
    pub fn one_in(&mut self, n: u64) -> bool {
        self.below(n) == 0
    }
}

const WORDS: [&str; 16] = [
    "parse", "header", "request", "session", "user", "token", "cache", "queue", "index", "buffer",
    "stream", "config", "route", "auth", "order", "price",
];

const PROSE: [&str; 40] = [
    "the", "quick", "brown", "fox", "jumps", "over", "lazy", "dog", "while", "river", "stone",
    "garden", "window", "market", "silver", "winter", "morning", "ocean", "bridge", "candle",
    "forest", "letter", "harbor", "violin", "meadow", "lantern", "pepper", "orchard", "falcon",
    "marble", "thunder", "compass", "village", "mirror", "shadow", "velvet", "anchor", "ribbon",
    "cobalt", "saddle",
];

const MESSAGE_WORDS: [&str; 24] = [
    "accepted",
    "forwarded",
    "completed",
    "scheduled",
    "validated",
    "persisted",
    "recorded",
    "refreshed",
    "released",
    "resolved",
    "rotated",
    "sampled",
    "queued",
    "applied",
    "synced",
    "flushed",
    "loaded",
    "mapped",
    "routed",
    "signed",
    "stored",
    "tagged",
    "traced",
    "merged",
];

const SERVICES: [&str; 8] = [
    "svc-auth",
    "svc-orders",
    "svc-ledger",
    "svc-search",
    "svc-cart",
    "svc-media",
    "svc-mail",
    "svc-batch",
];

const ENDPOINTS: [&str; 6] = [
    "/api/v2/orders",
    "/api/v1/users",
    "/api/v2/cart",
    "/api/v3/search",
    "/health",
    "/api/v1/auth",
];

const LOG_MESSAGES: [&str; 10] = [
    "Connection lost",
    "connection closed by peer",
    "request timeout",
    "Connection refused",
    "connection reset",
    "cache miss",
    "retrying in 5s",
    "error handling path taken",
    "all good with the data",
    "warn threshold crossed",
];

const LEVELS: [&str; 6] = ["ERROR", "WARNING", "INFO", "FATAL", "DEBUG", "Warning"];

/// Appends `value` in decimal, left-padded with zeros to `width`.
pub fn push_decimal(out: &mut Vec<u8>, value: u64, width: usize) {
    let digits = value.to_string();
    assert!(width <= 20);
    for _ in digits.len()..width {
        out.push(b'0');
    }
    out.extend_from_slice(digits.as_bytes());
}

fn push_hex(out: &mut Vec<u8>, value: u64, width: usize) {
    assert!(width <= 16);
    for shift in (0..width).rev() {
        let nibble = usize::try_from((value >> (shift * 4)) & 0xF).unwrap_or(0);
        out.push(b"0123456789abcdef"[nibble]);
    }
}

fn push_text(out: &mut Vec<u8>, text: &str) {
    out.extend_from_slice(text.as_bytes());
}

fn capitalized(word: &str) -> String {
    let mut chars = word.chars();
    chars.next().map_or_else(String::new, |first| {
        format!("{}{}", first.to_ascii_uppercase(), chars.as_str())
    })
}

/// `2025-03-DDTHH:MM:SS` for the `seconds`-th second of the run.
fn push_timestamp(out: &mut Vec<u8>, seconds: u64) {
    push_text(out, "2025-03-");
    push_decimal(out, 1 + (seconds / 86_400) % 28, 2);
    out.push(b'T');
    push_decimal(out, (seconds / 3600) % 24, 2);
    out.push(b':');
    push_decimal(out, (seconds / 60) % 60, 2);
    out.push(b':');
    push_decimal(out, seconds % 60, 2);
}

/// One dense-match log line of about 100 bytes. A matching line holds the token `ERROR`.
pub fn dense_line(rng: &mut Rng, index: u64, matching: bool, out: &mut Vec<u8>) {
    let before = out.len();
    push_timestamp(out, index / 40);
    out.push(b'.');
    push_decimal(out, rng.below(1000), 3);
    push_text(out, "Z ");
    push_text(
        out,
        if matching {
            "ERROR"
        } else {
            rng.pick(&["INFO", "DEBUG", "WARN"])
        },
    );
    out.push(b' ');
    push_text(out, rng.pick(&SERVICES));
    out.push(b'-');
    push_decimal(out, rng.below(64), 2);
    out.push(b' ');
    push_text(out, rng.pick(&ENDPOINTS));
    push_text(out, " latency=");
    push_decimal(out, rng.below(2000), 0);
    push_text(out, "ms msg=");
    for _ in 0..=rng.below(3) {
        push_text(out, rng.pick(&MESSAGE_WORDS));
        out.push(b'_');
    }
    push_text(out, "done\n");
    assert!(out.len() - before > 60);
    assert_eq!(out.last(), Some(&b'\n'));
}

/// One lowercase prose line of 6–14 words, with no digits and no uppercase letters.
pub fn filler_line(rng: &mut Rng, out: &mut Vec<u8>) {
    let words = 6 + rng.below(9);
    for position in 0..words {
        if position > 0 {
            out.push(b' ');
        }
        push_text(out, rng.pick(&PROSE));
    }
    out.push(b'\n');
}

fn log_line(rng: &mut Rng, out: &mut Vec<u8>) {
    push_timestamp(out, rng.below(2_000_000));
    out.push(b' ');
    push_text(out, rng.pick(&LEVELS));
    if rng.one_in(2) {
        push_text(out, " ERR");
        push_decimal(out, rng.below(1000), 3);
    }
    if rng.one_in(2) {
        let letters = [b'A' + u8::try_from(rng.below(26)).unwrap_or(0)];
        let second = [b'A' + u8::try_from(rng.below(26)).unwrap_or(0)];
        out.extend_from_slice(b" [");
        out.extend_from_slice(&letters);
        out.extend_from_slice(&second);
        out.push(b'-');
        push_decimal(out, rng.below(10_000), 4);
        out.push(b']');
    }
    push_log_fields(rng, out);
    out.push(b' ');
    push_text(out, rng.pick(&LOG_MESSAGES));
    out.push(b'\n');
}

fn push_log_fields(rng: &mut Rng, out: &mut Vec<u8>) {
    if !rng.one_in(3) {
        let octets = [
            rng.below(256),
            rng.below(256),
            rng.below(256),
            rng.below(256),
        ];
        push_text(
            out,
            &format!(" {}.{}.{}.{}", octets[0], octets[1], octets[2], octets[3]),
        );
    }
    if rng.one_in(2) {
        push_text(out, " ");
        push_text(out, rng.pick(&["GET", "POST", "PUT", "DELETE"]));
        push_text(out, &format!(" /api/v{}/", 1 + rng.below(3)));
        push_text(out, rng.pick(&WORDS));
    }
    if rng.one_in(2) {
        push_text(out, &format!(" status={}", 200 + rng.below(400)));
    }
    if rng.one_in(2) {
        push_text(out, &format!(" user_id={}", rng.below(100_000)));
    }
    if rng.one_in(3) {
        push_text(out, " h=");
        push_hex(out, rng.next_u64(), 8);
    }
    if rng.one_in(4) {
        push_text(out, " addr=0x");
        push_hex(out, rng.next_u64(), 8);
    }
    if rng.one_in(6) {
        push_text(out, &format!(" mail={}@example.com", rng.pick(&WORDS)));
    }
}

/// One line of mixed Rust-like source, comments, prose, or log text.
pub fn source_line(rng: &mut Rng, out: &mut Vec<u8>) {
    let (first, second) = (rng.pick(&WORDS), rng.pick(&WORDS));
    let number = rng.below(4096);
    let text = match rng.below(20) {
        0..=2 => format!(
            "    fn {first}_{second}_handler(&mut self, request: &Request) \
             -> Result<(), Error> {{\n"
        ),
        3 => format!("    pub fn {first}_{second}(&self) -> usize {{\n"),
        4 | 5 => format!("        let mut {first}_{second} = Vec::new();\n"),
        6 => format!("    // TODO: revisit the {first} {second} path\n"),
        7 => format!("// plain comment about {first}\n"),
        8 => format!(
            "impl<T> {}Service<T> for {}Impl {{\n",
            capitalized(first),
            capitalized(second)
        ),
        9 => format!(
            "        let value = {}::new({number});\n",
            capitalized(first)
        ),
        10 => format!("        unsafe {{ *ptr.add({number}) }}\n"),
        11..=13 | 19 => return log_line(rng, out),
        14 => format!(
            "        return Err({}Error::new(\"{first} {second}\"));\n",
            capitalized(first)
        ),
        15 => format!("use crate::{first}::{second};\n"),
        16 => format!("the data layer reads {first} data from the {second} store and database\n"),
        17 => long_token_line(rng),
        _ => format!(
            "    let x = {}_{second}(bar_{first});\n",
            rng.pick(&["foo", "baz", "bar"])
        ),
    };
    push_text(out, &text);
}

fn long_token_line(rng: &mut Rng) -> String {
    let alphabet = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789";
    let token: String = (0..48)
        .map(|_| char::from(alphabet[usize::try_from(rng.below(62)).unwrap_or(0)]))
        .collect();
    format!("    const KEY: &str = \"{token}\";\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rng_is_deterministic_and_bounded() {
        let mut left = Rng::new(7);
        let mut right = Rng::new(7);
        for _ in 0..100 {
            let value = left.below(10);
            assert_eq!(value, right.below(10));
            assert!(value < 10);
        }
        assert_ne!(Rng::new(7).next_u64(), Rng::new(8).next_u64());
    }

    #[test]
    fn dense_lines_hold_error_only_when_matching() {
        let mut rng = Rng::new(1);
        let mut out = Vec::new();
        for index in 0..200 {
            out.clear();
            dense_line(&mut rng, index, index % 2 == 0, &mut out);
            let text = String::from_utf8(out.clone()).unwrap();
            assert_eq!(text.contains("ERROR"), index % 2 == 0, "{text}");
            assert_eq!(text.matches('\n').count(), 1);
        }
    }

    #[test]
    fn dense_lines_average_about_one_hundred_bytes() {
        let mut rng = Rng::new(2);
        let mut out = Vec::new();
        for index in 0..10_000 {
            dense_line(&mut rng, index, true, &mut out);
        }
        let average = out.len() / 10_000;
        assert!((90..=112).contains(&average), "average {average}");
    }

    #[test]
    fn filler_is_lowercase_prose() {
        let mut rng = Rng::new(3);
        let mut out = Vec::new();
        for _ in 0..500 {
            filler_line(&mut rng, &mut out);
        }
        assert!(
            out.iter()
                .all(|&byte| byte == b'\n' || byte == b' ' || byte.is_ascii_lowercase())
        );
    }

    #[test]
    fn source_lines_cover_the_stress_shapes() {
        let mut rng = Rng::new(4);
        let mut out = Vec::new();
        for _ in 0..20_000 {
            source_line(&mut rng, &mut out);
        }
        let text = String::from_utf8(out).unwrap();
        for needle in [
            "_handler(",
            "ERR",
            "unsafe {",
            "impl<T>",
            "0x",
            "@example.com",
            "TODO",
        ] {
            assert!(text.contains(needle), "{needle}");
        }
    }
}
