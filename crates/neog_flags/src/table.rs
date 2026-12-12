//! The flag table's row type and lookups. The rows are in `flags`.
//!
//! One row is one spelling, so `--no-heading` and `--heading` are two rows. A row holds a
//! plain function, which keeps every function in the crate short and lets the lexer find a
//! flag with one search.

use std::ffi::OsStr;

use crate::flags::FLAGS;
use crate::low::LowArgs;

/// How a flag takes its value.
#[derive(Clone, Copy)]
pub(crate) enum Handler {
    /// No value.
    Switch(fn(&mut LowArgs)),
    /// No value, but the flag may be refused, as a fourth `-u` is.
    TrySwitch(fn(&mut LowArgs) -> Result<(), String>),
    /// A value that cannot be wrong.
    Text(fn(&mut LowArgs, &OsStr)),
    /// A value that may be rejected; the error is the detail of the message.
    Value(fn(&mut LowArgs, &OsStr) -> Result<(), String>),
}

/// One spelling of one flag.
pub(crate) struct FlagSpec {
    /// The long name without dashes. Empty for a short-only flag.
    pub name: &'static str,
    /// The one-letter form.
    pub short: Option<char>,
    pub handler: Handler,
}

/// A row for a flag with no value.
pub(crate) const fn sw(name: &'static str, short: Option<char>, f: fn(&mut LowArgs)) -> FlagSpec {
    assert!(!name.is_empty() || short.is_some(), "a row has a spelling");
    FlagSpec {
        name,
        short,
        handler: Handler::Switch(f),
    }
}

/// A row for a flag with no value that may be refused.
pub(crate) const fn try_sw(
    name: &'static str,
    short: Option<char>,
    f: fn(&mut LowArgs) -> Result<(), String>,
) -> FlagSpec {
    assert!(!name.is_empty() || short.is_some(), "a row has a spelling");
    FlagSpec {
        name,
        short,
        handler: Handler::TrySwitch(f),
    }
}

/// A row for a flag whose value is always usable.
pub(crate) const fn text(
    name: &'static str,
    short: Option<char>,
    f: fn(&mut LowArgs, &OsStr),
) -> FlagSpec {
    assert!(!name.is_empty() || short.is_some(), "a row has a spelling");
    FlagSpec {
        name,
        short,
        handler: Handler::Text(f),
    }
}

/// A row for a flag whose value may be rejected.
pub(crate) const fn val(
    name: &'static str,
    short: Option<char>,
    f: fn(&mut LowArgs, &OsStr) -> Result<(), String>,
) -> FlagSpec {
    assert!(!name.is_empty() || short.is_some(), "a row has a spelling");
    FlagSpec {
        name,
        short,
        handler: Handler::Value(f),
    }
}

/// The flag spelled `--name`.
pub(crate) fn find_long(name: &str) -> Option<&'static FlagSpec> {
    let found = FLAGS
        .iter()
        .find(|spec| !spec.name.is_empty() && spec.name == name);
    assert!(found.is_none_or(|spec| spec.name == name));
    found
}

/// The flag spelled `-c`.
pub(crate) fn find_short(letter: char) -> Option<&'static FlagSpec> {
    let found = FLAGS.iter().find(|spec| spec.short == Some(letter));
    assert!(found.is_none_or(|spec| spec.short == Some(letter)));
    found
}

/// True for the row of `--no-config`, which the config pre-scan looks for.
pub(crate) fn is_no_config(spec: &FlagSpec) -> bool {
    spec.name == "no-config"
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn every_spelling_is_unique() {
        let mut longs = HashSet::new();
        let mut shorts = HashSet::new();
        for spec in FLAGS {
            assert!(
                spec.name.is_empty() || longs.insert(spec.name),
                "{}",
                spec.name
            );
            if let Some(letter) = spec.short {
                assert!(shorts.insert(letter), "-{letter}");
            }
            assert!(
                !spec.name.is_empty() || spec.short.is_some(),
                "a row has a spelling"
            );
        }
        assert!(FLAGS.len() >= 150, "the table lists every rg flag");
    }

    #[test]
    fn lookups_find_each_spelling() {
        assert!(find_long("max-count").is_some());
        assert!(find_long("").is_none());
        assert!(find_long("nonexistent").is_none());
        assert_eq!(find_short('m').map(|spec| spec.name), Some("max-count"));
        assert_eq!(find_short('h').map(|spec| spec.name), Some(""));
        assert!(find_short('Z').is_none());
        assert!(find_long("no-config").is_some_and(is_no_config));
    }
}
