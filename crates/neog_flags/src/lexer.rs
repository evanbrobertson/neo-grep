//! Splits an argument list into flags with their values, and positional arguments.
//!
//! The rules are those of `lexopt`, which `rg` uses: `--name`, `--name=value`, `--name value`,
//! short clusters such as `-inw` or `-A5` or `-m=3`, a lone `-` as a positional, and `--` to
//! end the flags. Flags and positionals may be mixed.

use std::ffi::{OsStr, OsString};

use crate::error::ParseError;
use crate::table::{FlagSpec, Handler, find_long, find_short};
use crate::values::{os_bytes, os_from_bytes};

/// One unit of the command line.
pub(crate) enum Token {
    /// A flag, with its value when it takes one, and how it was spelled for messages.
    Flag {
        spec: &'static FlagSpec,
        value: Option<OsString>,
        spelled: String,
    },
    /// Anything that is not a flag.
    Positional(OsString),
}

struct Lexer<'a> {
    args: &'a [OsString],
    index: usize,
    tokens: Vec<Token>,
}

fn takes_value(spec: &FlagSpec) -> bool {
    !matches!(spec.handler, Handler::Switch(_) | Handler::TrySwitch(_))
}

fn unrecognized(spelled: &str) -> ParseError {
    ParseError::new(format!("unrecognized flag {spelled}"))
}

fn missing_value(spelled: &str) -> ParseError {
    ParseError::new(format!(
        "missing value for flag {spelled}: missing argument for option '{spelled}'"
    ))
}

fn unexpected_value(spelled: &str, value: &OsStr) -> ParseError {
    ParseError::new(format!(
        "invalid CLI arguments: unexpected argument for option '{spelled}': \"{}\"",
        value.to_string_lossy()
    ))
}

impl Lexer<'_> {
    /// The next argument, used as a flag's value.
    fn next_value(&mut self) -> Option<OsString> {
        assert!(self.index <= self.args.len());
        let value = self.args.get(self.index)?.clone();
        self.index += 1;
        assert!(self.index <= self.args.len());
        Some(value)
    }

    fn push_flag(&mut self, spec: &'static FlagSpec, value: Option<OsString>, spelled: String) {
        assert_eq!(
            takes_value(spec),
            value.is_some(),
            "a value goes with a valued flag"
        );
        assert!(spelled.starts_with('-'));
        let before = self.tokens.len();
        self.tokens.push(Token::Flag {
            spec,
            value,
            spelled,
        });
        assert_eq!(self.tokens.len(), before + 1);
    }

    /// `--name`, `--name=value`, or `--name value`. `body` is the text after the dashes.
    fn long(&mut self, body: &[u8]) -> Result<(), ParseError> {
        assert!(!body.starts_with(b"-"), "the dashes are already stripped");
        let (name_bytes, attached) = match body.iter().position(|byte| *byte == b'=') {
            Some(at) => (&body[..at], Some(&body[at + 1..])),
            None => (body, None),
        };
        let name = String::from_utf8_lossy(name_bytes).into_owned();
        let spelled = format!("--{name}");
        let spec = find_long(&name).ok_or_else(|| unrecognized(&spelled))?;
        let value = match (takes_value(spec), attached) {
            (true, Some(bytes)) => Some(os_from_bytes(bytes)),
            (true, None) => Some(self.next_value().ok_or_else(|| missing_value(&spelled))?),
            (false, Some(bytes)) => return Err(unexpected_value(&spelled, &os_from_bytes(bytes))),
            (false, None) => None,
        };
        assert_eq!(value.is_some(), takes_value(spec));
        assert!(find_long(&name).is_some_and(|found| std::ptr::eq(found, spec)));
        self.push_flag(spec, value, spelled);
        Ok(())
    }

    /// A cluster of short flags; `body` is the text after the dash. A valued flag ends the
    /// cluster and takes the rest of it, minus a leading `=`, or else the next argument.
    fn short_cluster(&mut self, body: &[u8]) -> Result<(), ParseError> {
        assert!(!body.is_empty(), "a cluster has at least one flag");
        for (offset, byte) in body.iter().enumerate() {
            let letter = char::from(*byte);
            let spelled = format!("-{letter}");
            let spec = if byte.is_ascii() {
                find_short(letter)
            } else {
                None
            };
            let spec = spec.ok_or_else(|| {
                let shown = String::from_utf8_lossy(&body[offset..]);
                unrecognized(&format!("-{}", shown.chars().next().unwrap_or(letter)))
            })?;
            if !takes_value(spec) {
                let rest = &body[offset + 1..];
                if let Some(attached) = rest.strip_prefix(b"=") {
                    return Err(unexpected_value(&spelled, &os_from_bytes(attached)));
                }
                self.push_flag(spec, None, spelled);
                continue;
            }
            let rest = &body[offset + 1..];
            let value = if rest.is_empty() {
                self.next_value().ok_or_else(|| missing_value(&spelled))?
            } else {
                os_from_bytes(rest.strip_prefix(b"=").unwrap_or(rest))
            };
            assert!(takes_value(spec), "a valued flag ends its cluster");
            self.push_flag(spec, Some(value), spelled);
            return Ok(());
        }
        assert!(matches!(self.tokens.last(), Some(Token::Flag { .. })));
        Ok(())
    }

    fn run(&mut self) -> Result<(), ParseError> {
        assert_eq!(self.index, 0, "a lexer runs once");
        assert!(self.tokens.is_empty());
        while let Some(arg) = self.args.get(self.index) {
            self.index += 1;
            let bytes = os_bytes(arg);
            if bytes.as_ref() == b"--" {
                let rest = &self.args[self.index..];
                self.tokens
                    .extend(rest.iter().cloned().map(Token::Positional));
                self.index = self.args.len();
            } else if let Some(body) = bytes.strip_prefix(b"--") {
                self.long(body)?;
            } else if bytes.len() > 1 && bytes[0] == b'-' {
                self.short_cluster(&bytes[1..])?;
            } else {
                self.tokens.push(Token::Positional(arg.clone()));
            }
            assert!(self.index <= self.args.len());
        }
        assert_eq!(self.index, self.args.len());
        Ok(())
    }
}

/// Splits `args` (without the program name) into tokens.
pub(crate) fn tokenize(args: &[OsString]) -> Result<Vec<Token>, ParseError> {
    let mut lexer = Lexer {
        args,
        index: 0,
        tokens: Vec::with_capacity(args.len()),
    };
    assert!(args.len() < 1 << 20, "a command line is bounded");
    lexer.run()?;
    assert_eq!(lexer.index, args.len(), "every argument is consumed");
    Ok(lexer.tokens)
}
