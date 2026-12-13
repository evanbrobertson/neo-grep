//! Pattern lowering: from the user's pattern strings to the HIR the engines compile.
//!
//! The steps match what `rg 16.0.0` does through `grep-regex`: join the patterns, parse, run
//! the smart-case analysis on the AST, translate, forbid or remove the line terminator,
//! lower text anchors to line anchors, and wrap for `-w` and `-x`.

use neog_common::{BinaryMode, CaseMode, SearchConfig};
use regex_syntax::ast::{self, Ast};
use regex_syntax::hir::translate::TranslatorBuilder;
use regex_syntax::hir::{Capture, Class, ClassBytes, ClassUnicode, Hir, HirKind, Look};

use crate::error::CompileError;

/// Nesting depth the parser accepts, the same limit `grep-regex` uses.
const NEST_LIMIT: u32 = 250;

/// The result of lowering a pattern set.
#[derive(Debug)]
pub struct Lowered {
    /// The HIR to compile, `-w` and `-x` wrappers included.
    pub hir: Hir,
    /// True when `-w` or `-x` wrapped the pattern, which rules out the literal engines.
    pub wrapped: bool,
    /// True when only `-w` wrapped the pattern: the HIR is a start boundary, the pattern
    /// and an end boundary, with the pattern's own concatenation spliced between them.
    pub word_wrapped: bool,
    /// The patterns, one HIR each, before wrapping. Used to find multi-literal sets.
    pub per_pattern: Vec<Hir>,
    /// Whether matching is case-insensitive after smart-case resolution.
    pub case_insensitive: bool,
}

/// Facts the AST walk collects for smart case.
#[derive(Debug, Default, Clone, Copy)]
struct AstAnalysis {
    any_literal: bool,
    any_uppercase: bool,
}

impl AstAnalysis {
    fn literal(&mut self, literal: &ast::Literal) {
        self.any_literal = true;
        self.any_uppercase = self.any_uppercase || literal.c.is_uppercase();
    }

    fn visit(&mut self, node: &Ast) {
        match node {
            Ast::Literal(literal) => self.literal(literal),
            Ast::ClassBracketed(class) => self.visit_set(&class.kind),
            Ast::Repetition(repetition) => self.visit(&repetition.ast),
            Ast::Group(group) => self.visit(&group.ast),
            Ast::Alternation(alternation) => alternation.asts.iter().for_each(|a| self.visit(a)),
            Ast::Concat(concat) => concat.asts.iter().for_each(|a| self.visit(a)),
            _ => {}
        }
    }

    fn visit_set(&mut self, set: &ast::ClassSet) {
        match set {
            ast::ClassSet::Item(item) => self.visit_item(item),
            ast::ClassSet::BinaryOp(op) => {
                self.visit_set(&op.lhs);
                self.visit_set(&op.rhs);
            }
        }
    }

    fn visit_item(&mut self, item: &ast::ClassSetItem) {
        match item {
            ast::ClassSetItem::Literal(literal) => self.literal(literal),
            ast::ClassSetItem::Range(range) => {
                self.literal(&range.start);
                self.literal(&range.end);
            }
            ast::ClassSetItem::Bracketed(class) => self.visit_set(&class.kind),
            ast::ClassSetItem::Union(union) => union.items.iter().for_each(|i| self.visit_item(i)),
            _ => {}
        }
    }
}

/// Joins patterns as `(?:p1)|(?:p2)`, escaping each one under `-F`.
fn join_patterns(cfg: &SearchConfig) -> String {
    let mut joined = String::new();
    for (index, pattern) in cfg.patterns.iter().enumerate() {
        if index > 0 {
            joined.push('|');
        }
        joined.push_str("(?:");
        if cfg.fixed_strings {
            joined.push_str(&regex_syntax::escape(pattern));
        } else {
            joined.push_str(pattern);
        }
        joined.push(')');
    }
    joined
}

fn parse_ast(pattern: &str) -> Result<Ast, CompileError> {
    ast::parse::ParserBuilder::new()
        .nest_limit(NEST_LIMIT)
        .octal(false)
        .ignore_whitespace(false)
        .build()
        .parse(pattern)
        .map_err(|error| CompileError::Syntax(regex_syntax::Error::Parse(error).to_string()))
}

fn translate(
    pattern: &str,
    ast: &Ast,
    cfg: &SearchConfig,
    case_insensitive: bool,
) -> Result<Hir, CompileError> {
    TranslatorBuilder::new()
        .utf8(false)
        .case_insensitive(case_insensitive)
        .multi_line(true)
        .dot_matches_new_line(cfg.multiline_dotall)
        .crlf(cfg.crlf)
        .swap_greed(false)
        .unicode(cfg.unicode)
        .build()
        .translate(pattern, ast)
        .map_err(|error| CompileError::Syntax(regex_syntax::Error::Translate(error).to_string()))
}

/// Resolves `-i`, `-s`, and `-S` against the pattern text, as `grep-regex` does.
fn resolve_case(cfg: &SearchConfig, analysis: AstAnalysis) -> bool {
    match cfg.case_mode {
        CaseMode::Insensitive => true,
        CaseMode::Sensitive => false,
        CaseMode::Smart => analysis.any_literal && !analysis.any_uppercase,
    }
}

/// What to do when a stripped byte shows up as a literal in the pattern.
#[derive(Debug, Clone, Copy)]
enum Forbidden {
    LineTerminator,
    Nul,
}

impl Forbidden {
    fn error(self, byte: u8) -> CompileError {
        match self {
            Self::LineTerminator => CompileError::LineTerminatorNotAllowed { byte },
            Self::Nul => CompileError::NulByteBanned,
        }
    }
}

fn strip_unicode_class(class: ClassUnicode, byte: u8, why: Forbidden) -> Result<Hir, CompileError> {
    let mut class = class;
    if class.ranges().is_empty() {
        return Ok(Hir::class(Class::Unicode(class)));
    }
    let remove = ClassUnicode::new([regex_syntax::hir::ClassUnicodeRange::new(
        char::from(byte),
        char::from(byte),
    )]);
    class.difference(&remove);
    if class.ranges().is_empty() {
        return Err(why.error(byte));
    }
    Ok(Hir::class(Class::Unicode(class)))
}

fn strip_bytes_class(class: ClassBytes, byte: u8, why: Forbidden) -> Result<Hir, CompileError> {
    let mut class = class;
    if class.ranges().is_empty() {
        return Ok(Hir::class(Class::Bytes(class)));
    }
    let remove = ClassBytes::new([regex_syntax::hir::ClassBytesRange::new(byte, byte)]);
    class.difference(&remove);
    if class.ranges().is_empty() {
        return Err(why.error(byte));
    }
    Ok(Hir::class(Class::Bytes(class)))
}

/// Removes `byte` from every class and rejects it in every literal.
fn strip_byte(hir: Hir, byte: u8, why: Forbidden) -> Result<Hir, CompileError> {
    assert!(byte.is_ascii(), "only ASCII terminators are stripped");
    Ok(match hir.into_kind() {
        HirKind::Empty => Hir::empty(),
        HirKind::Literal(literal) => {
            if literal.0.contains(&byte) {
                return Err(why.error(byte));
            }
            Hir::literal(literal.0)
        }
        HirKind::Class(Class::Unicode(class)) => strip_unicode_class(class, byte, why)?,
        HirKind::Class(Class::Bytes(class)) => strip_bytes_class(class, byte, why)?,
        HirKind::Look(look) => Hir::look(look),
        HirKind::Repetition(mut repetition) => {
            let sub = std::mem::replace(&mut *repetition.sub, Hir::empty());
            *repetition.sub = strip_byte(sub, byte, why)?;
            Hir::repetition(repetition)
        }
        HirKind::Capture(capture) => Hir::capture(Capture {
            index: capture.index,
            name: capture.name,
            sub: Box::new(strip_byte(*capture.sub, byte, why)?),
        }),
        HirKind::Concat(subs) => Hir::concat(strip_all(subs, byte, why)?),
        HirKind::Alternation(subs) => Hir::alternation(strip_all(subs, byte, why)?),
    })
}

fn strip_all(subs: Vec<Hir>, byte: u8, why: Forbidden) -> Result<Vec<Hir>, CompileError> {
    subs.into_iter()
        .map(|sub| strip_byte(sub, byte, why))
        .collect()
}

/// Rewrites `\A` and `\z` to line anchors, which is how a line-oriented `rg` treats them.
fn lower_text_anchors(hir: Hir, crlf: bool) -> Hir {
    match hir.into_kind() {
        HirKind::Look(Look::Start) => Hir::look(if crlf { Look::StartCRLF } else { Look::StartLF }),
        HirKind::Look(Look::End) => Hir::look(if crlf { Look::EndCRLF } else { Look::EndLF }),
        HirKind::Repetition(mut repetition) => {
            let sub = std::mem::replace(&mut *repetition.sub, Hir::empty());
            *repetition.sub = lower_text_anchors(sub, crlf);
            Hir::repetition(repetition)
        }
        HirKind::Capture(capture) => Hir::capture(Capture {
            index: capture.index,
            name: capture.name,
            sub: Box::new(lower_text_anchors(*capture.sub, crlf)),
        }),
        HirKind::Concat(subs) => Hir::concat(
            subs.into_iter()
                .map(|s| lower_text_anchors(s, crlf))
                .collect(),
        ),
        HirKind::Alternation(subs) => Hir::alternation(
            subs.into_iter()
                .map(|s| lower_text_anchors(s, crlf))
                .collect(),
        ),
        HirKind::Literal(literal) => Hir::literal(literal.0),
        HirKind::Class(class) => Hir::class(class),
        HirKind::Look(look) => Hir::look(look),
        HirKind::Empty => Hir::empty(),
    }
}

/// Parses and translates one pattern string with the flags of `cfg`.
fn lower_one(
    pattern: &str,
    cfg: &SearchConfig,
    case_insensitive: Option<bool>,
) -> Result<(Hir, bool), CompileError> {
    let ast = parse_ast(pattern)?;
    let mut analysis = AstAnalysis::default();
    analysis.visit(&ast);
    let insensitive = case_insensitive.unwrap_or_else(|| resolve_case(cfg, analysis));
    let hir = translate(pattern, &ast, cfg, insensitive)?;
    Ok((hir, insensitive))
}

/// Applies terminator stripping, the NUL ban, and anchor lowering to a translated HIR.
fn restrict(hir: Hir, cfg: &SearchConfig) -> Result<Hir, CompileError> {
    let mut hir = hir;
    if !cfg.multiline {
        hir = strip_byte(hir, cfg.line_terminator(), Forbidden::LineTerminator)?;
        if cfg.crlf {
            hir = strip_byte(hir, b'\r', Forbidden::LineTerminator)?;
            hir = strip_byte(hir, b'\n', Forbidden::LineTerminator)?;
        }
    }
    if cfg.binary_mode != BinaryMode::Text && !cfg.null_data {
        hir = strip_byte(hir, 0, Forbidden::Nul)?;
    }
    if !cfg.multiline {
        hir = lower_text_anchors(hir, cfg.crlf);
    }
    Ok(hir)
}

/// Wraps `hir` for `-x` (line anchors) or `-w` (half word boundaries).
fn wrap(hir: Hir, cfg: &SearchConfig) -> (Hir, bool) {
    if cfg.line_regexp {
        let (start, end) = if cfg.crlf {
            (Look::StartCRLF, Look::EndCRLF)
        } else {
            (Look::StartLF, Look::EndLF)
        };
        return (
            Hir::concat(vec![Hir::look(start), hir, Hir::look(end)]),
            true,
        );
    }
    if cfg.word_regexp {
        let (start, end) = if cfg.unicode {
            (Look::WordStartHalfUnicode, Look::WordEndHalfUnicode)
        } else {
            (Look::WordStartHalfAscii, Look::WordEndHalfAscii)
        };
        return (
            Hir::concat(vec![Hir::look(start), hir, Hir::look(end)]),
            true,
        );
    }
    (hir, false)
}

/// Lowers the whole pattern set of `cfg`.
pub fn lower(cfg: &SearchConfig) -> Result<Lowered, CompileError> {
    if cfg.patterns.is_empty() {
        return Ok(Lowered {
            hir: Hir::fail(),
            wrapped: false,
            word_wrapped: false,
            per_pattern: Vec::new(),
            case_insensitive: false,
        });
    }
    let joined = join_patterns(cfg);
    let (translated, case_insensitive) = lower_one(&joined, cfg, None)?;
    let hir = restrict(translated, cfg)?;
    let mut per_pattern = Vec::new();
    if cfg.patterns.len() > 1 {
        for pattern in &cfg.patterns {
            let text = if cfg.fixed_strings {
                regex_syntax::escape(pattern)
            } else {
                pattern.clone()
            };
            let (single, _) = lower_one(&format!("(?:{text})"), cfg, Some(case_insensitive))?;
            per_pattern.push(restrict(single, cfg)?);
        }
    }
    let (hir, wrapped) = wrap(hir, cfg);
    assert!(!wrapped || (cfg.line_regexp || cfg.word_regexp));
    Ok(Lowered {
        hir,
        wrapped,
        word_wrapped: wrapped && !cfg.line_regexp,
        per_pattern,
        case_insensitive,
    })
}
