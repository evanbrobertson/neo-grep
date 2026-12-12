//! The input files, embedded so a test never reads the disk.

use crate::harness::Input;

pub const A: &[u8] = include_bytes!("../fixtures/a.txt");
pub const B: &[u8] = include_bytes!("../fixtures/b.txt");
pub const CTX: &[u8] = include_bytes!("../fixtures/ctx.txt");
pub const LONG: &[u8] = include_bytes!("../fixtures/long.txt");
pub const BIN: &[u8] = include_bytes!("../fixtures/bin.dat");
pub const CRLF: &[u8] = include_bytes!("../fixtures/crlf.txt");
pub const MIXED: &[u8] = include_bytes!("../fixtures/mixed.txt");
pub const NUL: &[u8] = include_bytes!("../fixtures/nul.txt");
pub const NOEOL: &[u8] = include_bytes!("../fixtures/noeol.txt");
pub const INVALID: &[u8] = include_bytes!("../fixtures/inv.txt");
pub const ESCAPES: &[u8] = include_bytes!("../fixtures/esc.txt");
pub const UTF8: &[u8] = include_bytes!("../fixtures/utf8.txt");

pub const fn a() -> Input {
    Input::file("a.txt", A)
}

pub const fn b() -> Input {
    Input::file("b.txt", B)
}

pub const fn ctx() -> Input {
    Input::file("ctx.txt", CTX)
}

pub const fn long() -> Input {
    Input::file("long.txt", LONG)
}

pub const fn bin() -> Input {
    Input::file("bin.dat", BIN)
}

pub const fn crlf() -> Input {
    Input::file("crlf.txt", CRLF)
}

pub const fn mixed() -> Input {
    Input::file("mixed.txt", MIXED)
}

pub const fn nul() -> Input {
    Input::file("nul.txt", NUL)
}

pub const fn noeol() -> Input {
    Input::file("noeol.txt", NOEOL)
}

pub const fn dir_a() -> Input {
    Input::file("dir/a.txt", A)
}

pub const fn walked_a() -> Input {
    Input::walked("dir2/a.txt", A)
}

pub const fn walked_bin() -> Input {
    Input::walked("dir2/bin.dat", BIN)
}

pub const fn root_a() -> Input {
    Input::file("tests/fixtures/a.txt", A)
}

pub const fn root_b() -> Input {
    Input::file("tests/fixtures/b.txt", B)
}

pub const fn root_ctx() -> Input {
    Input::file("tests/fixtures/ctx.txt", CTX)
}

pub const fn root_bin() -> Input {
    Input::file("tests/fixtures/bin.dat", BIN)
}

pub const ML: &[u8] = include_bytes!("../fixtures/ml.txt");
pub const M: &[u8] = include_bytes!("../fixtures/m.txt");
pub const E: &[u8] = include_bytes!("../fixtures/e.txt");
