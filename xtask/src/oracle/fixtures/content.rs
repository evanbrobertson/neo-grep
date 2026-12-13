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

/// `enc/words.txt`: a word between every kind of neighbour, for `-w` on a literal. ASCII
/// word and non-word bytes, letters, marks and digits beyond ASCII, symbols, and bytes that
/// are not UTF-8.
pub fn words_text() -> Vec<u8> {
    let lines: [&[u8]; 30] = [
        b"data\n",
        b"metadata database data_x _data\n",
        b"data.data data-data (data)\n",
        b"data9 9data DATA Data dAtA\n",
        b"data data data\n",
        "caf\u{e9}data data\u{e9}\n".as_bytes(),
        "\u{e9}data data\u{e9} data \u{e9}\n".as_bytes(),
        "\u{2014}data\u{2014} data\u{2014}\n".as_bytes(),
        "\u{17f}data data\u{17f}\n".as_bytes(),
        "\u{212a}data data\u{212a}\n".as_bytes(),
        "data\u{301} \u{301}data data\u{301}x\n".as_bytes(),
        "data\u{661} \u{661}data\n".as_bytes(),
        "\u{65e5}data\u{65e5} \u{3000}data\u{3000}\n".as_bytes(),
        b"data\xff \xffdata data\xc3\n",
        b"\xc3data data\x80\n",
        b"error errors error_code Error ERROR\n",
        b"an error, the error. error\n",
        b"terror errorx x_error -error-\n",
        "\u{e9}rror error\u{e9}\n".as_bytes(),
        b"kelvin ask task Ask ASK\n",
        "ask\u{212a} \u{212a}ask a\u{17f}k as\u{212a}\n".as_bytes(),
        "\u{17f}ome some \u{17f}ome\n".as_bytes(),
        b"\n",
        b"data\terror\tdata\n",
        b"data\r\n",
        b"  data  \n",
        b"d\n",
        b"dat\n",
        b"datadata\n",
        b"data",
    ];
    lines.concat()
}

/// `enc/wordinv.txt` and `enc/wordinv1.txt`: a word with a byte that is not UTF-8 right before
/// or after it, on lines that follow other lines. `rg` decides a word boundary from the line
/// alone, so a line that starts with such a byte never starts a word. `first` puts that
/// line first in the file.
pub fn invalid_word_text(first: bool) -> Vec<u8> {
    let lines: [&[u8]; 16] = [
        b"data\n",
        b"\x80data\n",
        b"data\x80\n",
        b"x\n",
        b"\xc3data\n",
        b"data\xc3\n",
        b"\xffdata\n",
        b"data\xff\n",
        b"y \x80data\n",
        b"\x80\x80data\n",
        b"\x80\x80\x80\x80data\n",
        b"\xe2\x80data data\n",
        b"\x80\xc3data\n",
        b"ok data ok\n",
        b"\x80\n\xc3\n",
        b"\x80data",
    ];
    let mut text = lines.concat();
    if first {
        let mut start = lines[1].to_vec();
        start.extend_from_slice(&text);
        text = start;
    }
    text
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

/// Where the lines of `split_text` end.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SplitEndings {
    Lf,
    /// `\r\n` on two lines in three, `\n` on the rest.
    Mixed,
}

/// A file of 3 MiB and a few lines, big enough that `neog` searches it in chunks on several
/// threads. Words, a counter on every line, `needle_N` on one line in five, and no terminator
/// after the last line. Equal arguments give equal bytes.
pub fn split_text(endings: SplitEndings) -> Vec<u8> {
    const WORDS: [&str; 9] = [
        "alpha",
        "beta",
        "gamma",
        "delta",
        "error",
        "data",
        "timeout",
        "caf\u{e9}",
        "x",
    ];
    let mut rng = Rng::new(0x5B11_7000);
    let mut text = Vec::with_capacity(3 * 1024 * 1024 + 256);
    let mut line = 0_usize;
    while text.len() < 3 * 1024 * 1024 {
        for _ in 0..rng.below(9) {
            text.extend_from_slice(rng.pick(&WORDS).as_bytes());
            text.push(b' ');
        }
        if rng.chance(20) {
            text.extend_from_slice(format!("needle_{}", rng.below(1000)).as_bytes());
        }
        text.extend_from_slice(format!(" {line}").as_bytes());
        let crlf = endings == SplitEndings::Mixed && !line.is_multiple_of(3);
        text.extend_from_slice(if crlf { b"\r\n" } else { b"\n" });
        line += 1;
    }
    text.extend_from_slice(b"the last line has needle_7 and no terminator");
    text
}

/// Where `long_line_text` puts its NUL.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NulAt {
    Middle,
    NearEnd,
}

/// About 3 MiB of lines of 100 KB to 700 KB, `needle` in most of them, and one NUL. `rg`'s line
/// buffer grows to hold such a line and keeps its size, so it reads the NUL with many lines
/// at once, and fewer lines come before the binary message than with the 64 KiB windows.
pub fn long_line_text(nul: NulAt) -> Vec<u8> {
    let mut rng = Rng::new(0x10C0_0000);
    let mut text = Vec::with_capacity(3 * 1024 * 1024 + 700 * 1024);
    while text.len() < 3 * 1024 * 1024 {
        let length = 100 * 1024 + rng.below(600 * 1024);
        let filler = *rng.pick(b"qwe");
        let at = text.len();
        text.resize(at + length, filler);
        if rng.chance(80) {
            let place = at + rng.below(length - 8);
            text[place..place + 6].copy_from_slice(b"needle");
        }
        text.push(b'\n');
    }
    let nul_at = match nul {
        NulAt::Middle => text.len() / 2,
        NulAt::NearEnd => text.len() - 100,
    };
    text[nul_at] = 0;
    text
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

/// A frame that names dictionary 7 and holds `foo in a raw block\n` as one raw block, so a
/// decoder without that dictionary must refuse it. Single segment, one byte of content size
/// (19), a last raw block header of 19 bytes (`19 << 3 | 1`), then the text.
pub const ZSTD_DICTIONARY_FRAME: [u8; 29] = [
    0x28, 0xb5, 0x2f, 0xfd, 0x21, 0x07, 19, 0x99, 0, 0, b'f', b'o', b'o', b' ', b'i', b'n', b' ',
    b'a', b' ', b'r', b'a', b'w', b' ', b'b', b'l', b'o', b'c', b'k', b'\n',
];

/// A skippable `zstd` frame that carries three bytes.
pub const ZSTD_SKIPPABLE_FRAME: [u8; 11] = [0x5a, 0x2a, 0x4d, 0x18, 3, 0, 0, 0, b'f', b'o', b'o'];

/// Lines of pseudo-random hex ending in `foo`, which `zstd` shrinks to about half.
pub fn noisy_foo_lines(bytes: usize) -> Vec<u8> {
    let mut rng = Rng::new(0x257D_0000);
    let mut text = Vec::with_capacity(bytes + 80);
    while text.len() < bytes {
        for _ in 0..4 {
            text.extend_from_slice(format!("{:016x}", rng.next()).as_bytes());
        }
        text.extend_from_slice(b" foo\n");
    }
    text
}
