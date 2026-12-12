//! `--type-list` parity with the pinned `rg`.

#![cfg(test)]

use std::process::Command;

use neog_common::{TypeConfig, TypeDef, TypeEdit};
use neog_ignore::format_type_list;

fn rg_type_list(args: &[&str]) -> Option<String> {
    let version = Command::new("rg").arg("--version").output().ok()?;
    if !String::from_utf8_lossy(&version.stdout).starts_with("ripgrep 16.") {
        return None;
    }
    let output = Command::new("rg")
        .arg("--no-config")
        .args(args)
        .arg("--type-list")
        .output();
    Some(String::from_utf8_lossy(&output.ok()?.stdout).into_owned())
}

fn add(name: &str, glob: &str) -> TypeEdit {
    TypeEdit::Add(TypeDef {
        name: name.to_owned(),
        globs: vec![glob.to_owned()],
    })
}

#[test]
fn the_builtin_list_is_byte_identical_to_rg() {
    let ours = format_type_list(&TypeConfig::default()).unwrap();
    assert_eq!(ours.lines().count(), 231);
    let Some(theirs) = rg_type_list(&[]) else {
        eprintln!("skipped the comparison, ripgrep 16 is not on PATH");
        return;
    };
    assert_eq!(ours, theirs);
}

#[test]
fn edited_lists_match_rg() {
    let cases: Vec<(Vec<&str>, Vec<TypeEdit>)> = vec![
        (vec!["--type-add", "mine:*.zz"], vec![add("mine", "*.zz")]),
        (
            vec!["--type-add", "a:*.zz", "--type-add", "a:*.aa"],
            vec![add("a", "*.zz"), add("a", "*.aa")],
        ),
        (
            vec!["--type-add", "m:include:rust,c"],
            vec![add("m", "include:rust,c")],
        ),
        (
            vec!["--type-clear", "rust"],
            vec![TypeEdit::Clear("rust".to_owned())],
        ),
        (
            vec!["--type-clear", "rust", "--type-add", "rust:*.rr"],
            vec![TypeEdit::Clear("rust".to_owned()), add("rust", "*.rr")],
        ),
        (vec!["--type-add", "rust:*.rr"], vec![add("rust", "*.rr")]),
    ];
    for (flags, edits) in cases {
        let Some(theirs) = rg_type_list(&flags) else {
            eprintln!("skipped the comparison, ripgrep 16 is not on PATH");
            return;
        };
        let config = TypeConfig {
            edits,
            ..TypeConfig::default()
        };
        assert_eq!(format_type_list(&config).unwrap(), theirs, "{flags:?}");
    }
}
