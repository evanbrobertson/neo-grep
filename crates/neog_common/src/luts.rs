//! 256-entry lookup tables built at compile time.
//!
//! Indexing a `[T; 256]` with `byte as usize` compiles to one load with no bounds check.

/// Maps `A-Z` to `a-z` and leaves every other byte unchanged.
pub const ASCII_LOWER_LUT: [u8; 256] = build_ascii_lower_lut();

/// True for `[0-9A-Za-z_]`. Non-ASCII bytes are not word bytes in this table.
pub const WORD_BYTE_LUT: [bool; 256] = build_word_byte_lut();

/// Zero when a byte can be copied into a JSON string as is.
///
/// Non-zero values follow the escape letters that `serde_json` writes: the byte itself for
/// `"` and `\`, `n`, `r`, `t`, `b`, `f` for the short escapes, `u` for any other control
/// byte (`\u00XX`), and `1` for a non-ASCII byte that needs UTF-8 validation.
pub const JSON_ESCAPE_LUT: [u8; 256] = build_json_escape_lut();

/// Rank of a byte by how common it is in English and source code. A lower rank means a
/// rarer byte, which makes a better `memchr` anchor.
pub const BYTE_FREQ_RANK: [u8; 256] = build_byte_freq_rank();

/// Every printable ASCII byte exactly once, most common first. Uppercase letters and rare
/// punctuation come last.
const PRINTABLE_BY_FREQUENCY: &[u8; 95] = b" etaoinsrhldcumfpgwybvkxjqz\
_.,(/)=\"';:-{}[]<>*+#&|!?0123456789$%@\\^`~ETAOINSRHLDCUMFPGWYBVKXJQZ";

/// Rank spacing between neighbours in `PRINTABLE_BY_FREQUENCY`.
const RANK_STEP: u8 = 2;

/// Rank of the most common byte (space).
const RANK_TOP: u8 = 255;

/// Rank given to every byte of 0x80 and above.
const RANK_NON_ASCII: u8 = 32;

/// Rank given to control bytes other than tab, newline, and carriage return.
const RANK_CONTROL: u8 = 1;

const fn build_ascii_lower_lut() -> [u8; 256] {
    let mut table = [0_u8; 256];
    let mut byte: u8 = 0;
    loop {
        table[byte as usize] = byte.to_ascii_lowercase();
        if byte == u8::MAX {
            return table;
        }
        byte += 1;
    }
}

const fn build_word_byte_lut() -> [bool; 256] {
    let mut table = [false; 256];
    let mut byte: u8 = 0;
    loop {
        table[byte as usize] = byte.is_ascii_alphanumeric() || byte == b'_';
        if byte == u8::MAX {
            return table;
        }
        byte += 1;
    }
}

const fn json_escape_code(byte: u8) -> u8 {
    match byte {
        b'"' | b'\\' => byte,
        b'\n' => b'n',
        b'\r' => b'r',
        b'\t' => b't',
        0x08 => b'b',
        0x0C => b'f',
        0x00..=0x1F => b'u',
        0x80..=0xFF => 1,
        _ => 0,
    }
}

const fn build_json_escape_lut() -> [u8; 256] {
    let mut table = [0_u8; 256];
    let mut byte: u8 = 0;
    loop {
        table[byte as usize] = json_escape_code(byte);
        if byte == u8::MAX {
            return table;
        }
        byte += 1;
    }
}

const fn build_byte_freq_rank() -> [u8; 256] {
    let mut table = [0_u8; 256];
    let mut seen = [false; 256];
    let mut byte: u8 = 0;
    loop {
        table[byte as usize] = if byte >= 0x80 {
            RANK_NON_ASCII
        } else {
            RANK_CONTROL
        };
        if byte == u8::MAX {
            break;
        }
        byte += 1;
    }
    table[0] = 0;
    table[b'\t' as usize] = 120;
    table[b'\n' as usize] = 110;
    table[b'\r' as usize] = 60;
    let mut index: u8 = 0;
    while (index as usize) < PRINTABLE_BY_FREQUENCY.len() {
        let printable = PRINTABLE_BY_FREQUENCY[index as usize];
        assert!(printable >= 0x20 && printable < 0x7F);
        assert!(!seen[printable as usize]);
        seen[printable as usize] = true;
        // `index` is below 95, so the product stays below 190 and fits in a byte.
        table[printable as usize] = RANK_TOP - RANK_STEP * index;
        index += 1;
    }
    table
}

const _: () = assert!(ASCII_LOWER_LUT[b'A' as usize] == b'a');
const _: () = assert!(ASCII_LOWER_LUT[b'Z' as usize] == b'z');
const _: () = assert!(ASCII_LOWER_LUT[b'a' as usize] == b'a');
const _: () = assert!(ASCII_LOWER_LUT[b'@' as usize] == b'@');
const _: () = assert!(ASCII_LOWER_LUT[b'[' as usize] == b'[');
const _: () = assert!(ASCII_LOWER_LUT[0xC1] == 0xC1);
const _: () = assert!(WORD_BYTE_LUT[b'a' as usize]);
const _: () = assert!(WORD_BYTE_LUT[b'Z' as usize]);
const _: () = assert!(WORD_BYTE_LUT[b'0' as usize]);
const _: () = assert!(WORD_BYTE_LUT[b'_' as usize]);
const _: () = assert!(!WORD_BYTE_LUT[b'-' as usize]);
const _: () = assert!(!WORD_BYTE_LUT[b' ' as usize]);
const _: () = assert!(!WORD_BYTE_LUT[0xE9]);
const _: () = assert!(JSON_ESCAPE_LUT[b'a' as usize] == 0);
const _: () = assert!(JSON_ESCAPE_LUT[b' ' as usize] == 0);
const _: () = assert!(JSON_ESCAPE_LUT[0x7F] == 0);
const _: () = assert!(JSON_ESCAPE_LUT[b'"' as usize] == b'"');
const _: () = assert!(JSON_ESCAPE_LUT[b'\\' as usize] == b'\\');
const _: () = assert!(JSON_ESCAPE_LUT[b'\n' as usize] == b'n');
const _: () = assert!(JSON_ESCAPE_LUT[0x00] == b'u');
const _: () = assert!(JSON_ESCAPE_LUT[0x1F] == b'u');
const _: () = assert!(JSON_ESCAPE_LUT[0x80] == 1);
const _: () = assert!(JSON_ESCAPE_LUT[0xFF] == 1);
const _: () = assert!(BYTE_FREQ_RANK[b' ' as usize] > BYTE_FREQ_RANK[b'e' as usize]);
const _: () = assert!(BYTE_FREQ_RANK[b'e' as usize] > BYTE_FREQ_RANK[b't' as usize]);
const _: () = assert!(BYTE_FREQ_RANK[b't' as usize] > BYTE_FREQ_RANK[b'a' as usize]);
const _: () = assert!(BYTE_FREQ_RANK[b'a' as usize] > BYTE_FREQ_RANK[b'o' as usize]);
const _: () = assert!(BYTE_FREQ_RANK[b'o' as usize] > BYTE_FREQ_RANK[b'i' as usize]);
const _: () = assert!(BYTE_FREQ_RANK[b'i' as usize] > BYTE_FREQ_RANK[b'n' as usize]);
const _: () = assert!(BYTE_FREQ_RANK[b'n' as usize] > BYTE_FREQ_RANK[b'z' as usize]);
const _: () = assert!(BYTE_FREQ_RANK[b'z' as usize] > BYTE_FREQ_RANK[b'Q' as usize]);
const _: () = assert!(BYTE_FREQ_RANK[b'Q' as usize] > BYTE_FREQ_RANK[0x80]);
const _: () = assert!(BYTE_FREQ_RANK[0x80] > BYTE_FREQ_RANK[0x01]);
const _: () = assert!(BYTE_FREQ_RANK[0x01] > BYTE_FREQ_RANK[0x00]);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lower_matches_std_for_every_byte() {
        for byte in 0..=u8::MAX {
            assert_eq!(
                ASCII_LOWER_LUT[usize::from(byte)],
                byte.to_ascii_lowercase()
            );
        }
    }

    #[test]
    fn word_bytes_match_the_ascii_word_class() {
        for byte in 0..=u8::MAX {
            let expected = byte.is_ascii_alphanumeric() || byte == b'_';
            assert_eq!(
                WORD_BYTE_LUT[usize::from(byte)],
                expected,
                "byte {byte:#04x}"
            );
        }
        assert_eq!(WORD_BYTE_LUT.iter().filter(|word| **word).count(), 63);
    }

    #[test]
    fn json_escape_marks_exactly_the_bytes_that_need_it() {
        for byte in 0..=u8::MAX {
            let needs_escape = byte < 0x20 || byte == b'"' || byte == b'\\' || byte >= 0x80;
            let code = JSON_ESCAPE_LUT[usize::from(byte)];
            assert_eq!(code != 0, needs_escape, "byte {byte:#04x}");
        }
    }

    #[test]
    fn json_escape_codes_follow_serde_json() {
        assert_eq!(JSON_ESCAPE_LUT[0x08], b'b');
        assert_eq!(JSON_ESCAPE_LUT[0x0C], b'f');
        assert_eq!(JSON_ESCAPE_LUT[b'\t' as usize], b't');
        assert_eq!(JSON_ESCAPE_LUT[b'\r' as usize], b'r');
        assert_eq!(JSON_ESCAPE_LUT[0x0B], b'u');
    }

    #[test]
    fn frequency_rank_orders_common_bytes_above_rare_ones() {
        let rank = |byte: u8| BYTE_FREQ_RANK[usize::from(byte)];
        for common in *b" etaoin" {
            for rare in [b'Q', b'Z', b'~', b'`', b'^', 0x00, 0x01, 0xFF] {
                assert!(rank(common) > rank(rare), "{common} vs {rare}");
            }
        }
        assert!(rank(b'e') > rank(b'E'));
        assert!(rank(b'(') > rank(b'~'));
    }

    #[test]
    fn frequency_rank_lists_each_printable_byte_once() {
        let mut seen = [false; 256];
        for byte in PRINTABLE_BY_FREQUENCY {
            assert!(!seen[usize::from(*byte)]);
            seen[usize::from(*byte)] = true;
        }
        assert_eq!(seen.iter().filter(|present| **present).count(), 95);
    }
}
