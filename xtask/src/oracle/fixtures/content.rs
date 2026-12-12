//! Generated file contents for the fixture tree.

use crate::oracle::rng::Rng;

/// The single line of `long/single.txt`, a multiple of 16 bytes (10 MiB).
pub const LONG_LINE_BYTES: usize = 10 * 1024 * 1024;

/// The number of lines of `many/many.txt`, enough output to fill any pipe.
pub const MANY_LINES: usize = 300_000;

/// `enc/utf8.txt`: case, word, Unicode, tab, and long-line material.
pub fn utf8_text() -> Vec<u8> {
    let long = format!("long {}\n", "word foo ".repeat(40));
    let lines = [
        "foo bar\n",
        "Foo BAR\n",
        "baz foo qux\n",
        "caf\u{e9} au lait\n",
        "CAF\u{c9} AU LAIT\n",
        "test Test TEST tEsT\n",
        "kelvin Kelvin KELVIN\n",
        "the Kelvin sign \u{212a}elvin and long s \u{17f}ome\n",
        "tab\tseparated\tfields\n",
        "trailing space   \n",
        "+plus+ and a+b\n",
        "foo123bar foo_bar foo-bar\n",
        "a\n",
        "aaa baaab\n",
        "\n",
        &long,
        "FooFoo fooFOO\n",
        "x = 1; y = 2\n",
        "greek \u{3b1}\u{3b2}\u{3b3} text\n",
        "dash -n flag\n",
        "end of file\n",
    ];
    lines.concat().into_bytes()
}

/// `enc/fold.txt`: the two non-ASCII case folds of ASCII letters.
pub fn wide_text() -> Vec<u8> {
    let lines = [
        "K\n",
        "k\n",
        "\u{212a}\n",
        "s\n",
        "S\n",
        "\u{17f}\n",
        "kelvin \u{212a}elvin\n",
        "strasse stra\u{17f}\u{17f}e\n",
        "KELVIN\n",
    ];
    lines.concat().into_bytes()
}

/// `text` encoded as UTF-16 with a byte order mark.
pub fn utf16_text(text: &str, little_endian: bool) -> Vec<u8> {
    let mark: [u8; 2] = if little_endian {
        [0xff, 0xfe]
    } else {
        [0xfe, 0xff]
    };
    let mut bytes = mark.to_vec();
    for unit in text.encode_utf16() {
        let pair = if little_endian {
            unit.to_le_bytes()
        } else {
            unit.to_be_bytes()
        };
        bytes.extend_from_slice(&pair);
    }
    bytes
}

/// A file with one NUL at byte `offset`, and `foo` matches before and after it.
pub fn nul_file(offset: usize) -> Vec<u8> {
    const LINE: &[u8] = b"foo before 00001\n";
    let mut bytes = Vec::with_capacity(offset + 64);
    while bytes.len() + LINE.len() <= offset {
        bytes.extend_from_slice(LINE);
    }
    bytes.resize(offset, b'x');
    bytes.push(0);
    bytes.extend_from_slice(b"\nfoo after nul\nlast foo line\n");
    assert_eq!(bytes.iter().position(|&byte| byte == 0), Some(offset));
    bytes
}

/// Where the NUL of each `zip/` file sits: before, inside, and after the 8-byte header that
/// `rg -z` peeks at, and past each size a buffer could end at.
pub const ZIP_NUL_OFFSETS: [usize; 9] = [3, 5, 8, 9, 64, 512, 8192, 8193, 40960];

/// A file with a match on its first line and one NUL at byte `offset`, then another match.
pub fn zip_nul_file(offset: usize) -> Vec<u8> {
    let mut bytes = b"foo1\n".to_vec();
    bytes.resize(offset.max(bytes.len()), b'x');
    bytes.truncate(offset);
    bytes.push(0);
    bytes.extend_from_slice(b"tail\nfoo after nul\n");
    assert_eq!(bytes.iter().position(|&byte| byte == 0), Some(offset));
    bytes
}

/// How many `fuzz/` files there are.
pub const FUZZ_FILES: usize = 24;

/// Words a `fuzz/` line is made of, with empty and blank lines among them.
const FUZZ_LINES: [&str; 10] = ["a", "b", "", "foo", "foo bar", "x", "ab", "  ", "a b", "1"];

/// A small file of short lines, with `\n` or `\r\n` endings, sometimes no final terminator, and
/// sometimes one NUL. Equal `index` gives equal bytes.
pub fn fuzz_file(index: usize) -> Vec<u8> {
    let mut rng = Rng::new(0xF022_0000 + index as u64);
    let lines = 1 + rng.below(7);
    let ending: &[u8] = if rng.chance(25) { b"\r\n" } else { b"\n" };
    let mut bytes = Vec::new();
    for line in 0..lines {
        bytes.extend_from_slice(rng.pick(&FUZZ_LINES).as_bytes());
        if line + 1 < lines || rng.chance(60) {
            bytes.extend_from_slice(ending);
        }
    }
    if rng.chance(15) {
        let at = rng.below(bytes.len() + 1);
        bytes.insert(at, 0);
    }
    bytes
}

/// A deterministic file for the parallel tree: `lines` lines, `foo` on the even ones.
pub fn parallel_file(index: usize, lines: usize) -> Vec<u8> {
    let rows: Vec<String> = (1..=lines)
        .map(|line| {
            let word = if line % 2 == 0 { "foo" } else { "bar" };
            format!("line {line} {word} file {index}\n")
        })
        .collect();
    rows.concat().into_bytes()
}
