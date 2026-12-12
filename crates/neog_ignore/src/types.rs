//! File types: the built-in table, `--type-add` and `--type-clear`, and `-t` / `-T` matching.

use std::collections::BTreeMap;

use neog_common::{TypeConfig, TypeEdit};

use crate::error::IgnoreError;
use crate::ruleset::{RuleSet, RuleSetBuilder, Verdict};
use crate::type_table::BUILTIN_TYPES;

/// The name `-t all` and `-T all` use for every type.
const ALL_TYPES: &str = "all";

/// File type names mapped to their globs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TypeTable {
    types: BTreeMap<String, Vec<String>>,
}

fn is_valid_type_name(name: &str) -> bool {
    !name.is_empty() && name != ALL_TYPES && name.chars().all(char::is_alphanumeric)
}

impl TypeTable {
    /// The built-in types of `rg 16.0.0`.
    pub fn builtin() -> Self {
        let types = BUILTIN_TYPES
            .iter()
            .map(|&(name, globs)| {
                let globs: Vec<String> = globs.iter().map(|&glob| glob.to_owned()).collect();
                (name.to_owned(), globs)
            })
            .collect::<BTreeMap<_, _>>();
        assert!(types.len() >= 200, "the table lists every built-in type");
        assert!(
            types.values().all(|globs| !globs.is_empty()),
            "no built-in type is empty"
        );
        Self { types }
    }

    /// The built-in table with every `--type-add` and `--type-clear` applied in order.
    ///
    /// A [`TypeEdit::Add`] carries a name and globs, and each pair is read as the definition
    /// `name:glob`. A glob such as `include:rust,c` therefore gives `name:include:rust,c`. A
    /// definition may also arrive whole in the name, with no globs.
    pub fn from_config(config: &TypeConfig) -> Result<Self, IgnoreError> {
        let mut table = Self::builtin();
        let before = table.len();
        assert!(before >= 200);
        for edit in &config.edits {
            match edit {
                TypeEdit::Add(definition) if definition.globs.is_empty() => {
                    table.add_definition(&definition.name)?;
                }
                TypeEdit::Add(definition) => {
                    for glob in &definition.globs {
                        table.add_definition(&format!("{}:{glob}", definition.name))?;
                    }
                }
                TypeEdit::Clear(name) => {
                    table.types.remove(name);
                }
            }
        }
        assert!(table.types.keys().all(|name| is_valid_type_name(name)));
        Ok(table)
    }

    /// Adds one `name:glob` or `name:include:a,b` definition.
    pub fn add_definition(&mut self, definition: &str) -> Result<(), IgnoreError> {
        let parts: Vec<&str> = definition.split(':').collect();
        match parts[..] {
            [name, glob] if is_valid_type_name(name) && !glob.is_empty() => {
                self.types
                    .entry(name.to_owned())
                    .or_default()
                    .push(glob.to_owned());
                assert!(self.types.contains_key(name));
                Ok(())
            }
            [name, "include", list] if is_valid_type_name(name) => {
                let mut globs = Vec::new();
                for included in list.split(',') {
                    let known = self.types.get(included);
                    globs.extend(known.ok_or(IgnoreError::InvalidTypeDefinition)?.clone());
                }
                self.types.entry(name.to_owned()).or_default().extend(globs);
                assert!(self.types.contains_key(name));
                Ok(())
            }
            _ => Err(IgnoreError::InvalidTypeDefinition),
        }
    }

    /// The globs of one type.
    pub fn globs(&self, name: &str) -> Option<&[String]> {
        self.types.get(name).map(Vec::as_slice)
    }

    /// Number of types.
    pub fn len(&self) -> usize {
        self.types.len()
    }

    /// True when the table holds no type.
    pub fn is_empty(&self) -> bool {
        self.types.is_empty()
    }
}

/// The text of `rg --type-list`: one `name: glob, glob` line per type, sorted by name, with the
/// globs of each type sorted.
pub fn format_type_list(config: &TypeConfig) -> Result<String, IgnoreError> {
    let table = TypeTable::from_config(config)?;
    assert!(table.types.keys().all(|name| !name.contains(':')));
    let mut text = String::new();
    for (name, globs) in &table.types {
        let mut sorted = globs.clone();
        sorted.sort();
        text.push_str(name);
        text.push_str(": ");
        text.push_str(&sorted.join(", "));
        text.push('\n');
    }
    assert!(text.is_empty() || text.ends_with('\n'));
    Ok(text)
}

/// `-t` and `-T`: selects or rejects files by name.
#[derive(Debug, Default)]
pub struct TypeMatcher {
    rules: RuleSet,
    has_selected: bool,
}

impl TypeMatcher {
    /// Compiles the selections in `config`. Globs of types that nobody selects are never
    /// compiled, so a bad glob in an unused type is harmless.
    pub fn new(config: &TypeConfig) -> Result<Self, IgnoreError> {
        if config.select.is_empty() && config.negate.is_empty() && config.edits.is_empty() {
            return Ok(Self::default());
        }
        let table = TypeTable::from_config(config)?;
        let mut builder = RuleSetBuilder::new();
        for (names, negated) in [(&config.select, false), (&config.negate, true)] {
            for name in names {
                add_selection(&table, &mut builder, name, negated)?;
            }
        }
        assert!(builder.is_empty() || !config.select.is_empty() || !config.negate.is_empty());
        let matcher = Self {
            has_selected: !config.select.is_empty(),
            rules: builder.build(),
        };
        assert_eq!(
            matcher.is_empty(),
            config.select.is_empty() && matcher.rules.is_empty()
        );
        Ok(matcher)
    }

    /// True when no `-t` or `-T` is active.
    pub fn is_empty(&self) -> bool {
        self.rules.is_empty() && !self.has_selected
    }

    pub(crate) fn matched(&self, name: &[u8], is_dir: bool) -> Option<Verdict> {
        assert!(!name.contains(&b'/'), "types match names, never paths");
        if is_dir {
            return None;
        }
        match self.rules.find(name, Some(name), false) {
            Some(hit) if hit.is_negated => Some(Verdict::Ignore),
            Some(_) => Some(Verdict::Whitelist),
            None if self.has_selected => Some(Verdict::Ignore),
            None => None,
        }
    }
}

fn add_selection(
    table: &TypeTable,
    builder: &mut RuleSetBuilder,
    name: &str,
    negated: bool,
) -> Result<(), IgnoreError> {
    let selected: Vec<&String> = if name == ALL_TYPES {
        table.types.values().flatten().collect()
    } else {
        let known = table.types.get(name);
        known
            .ok_or_else(|| IgnoreError::UnrecognizedType(name.to_owned()))?
            .iter()
            .collect()
    };
    let before = builder.len();
    let count = selected.len();
    for glob in selected {
        builder.add_name_glob(glob, negated)?;
    }
    assert_eq!(
        builder.len(),
        before + count,
        "every glob of the type became a rule"
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use neog_common::TypeDef;

    use super::*;

    fn add(name: &str, globs: &[&str]) -> TypeEdit {
        TypeEdit::Add(TypeDef {
            name: name.to_owned(),
            globs: globs.iter().map(|&glob| glob.to_owned()).collect(),
        })
    }

    fn config(select: &[&str], negate: &[&str], edits: Vec<TypeEdit>) -> TypeConfig {
        TypeConfig {
            edits,
            select: select.iter().map(|&name| name.to_owned()).collect(),
            negate: negate.iter().map(|&name| name.to_owned()).collect(),
        }
    }

    fn verdict(matcher: &TypeMatcher, name: &str) -> Option<Verdict> {
        matcher.matched(name.as_bytes(), false)
    }

    #[test]
    fn builtin_table_is_complete_and_sorted() {
        let table = TypeTable::builtin();
        assert_eq!(table.len(), 231);
        assert_eq!(table.globs("rust").unwrap(), ["*.rs"]);
        assert_eq!(
            table.globs("c").unwrap(),
            ["*.[chH]", "*.[chH].in", "*.cats"]
        );
        let list = format_type_list(&TypeConfig::default()).unwrap();
        assert_eq!(list.lines().count(), 231);
        assert!(list.starts_with("ada: *.adb, *.ads\n"));
        assert!(list.contains("\nrust: *.rs\n"));
    }

    #[test]
    fn select_and_negate() {
        let matcher = TypeMatcher::new(&config(&["rust"], &[], vec![])).unwrap();
        assert_eq!(verdict(&matcher, "a.rs"), Some(Verdict::Whitelist));
        assert_eq!(verdict(&matcher, "a.py"), Some(Verdict::Ignore));
        assert_eq!(matcher.matched(b"src", true), None);
        let matcher = TypeMatcher::new(&config(&[], &["rust"], vec![])).unwrap();
        assert_eq!(verdict(&matcher, "a.rs"), Some(Verdict::Ignore));
        assert_eq!(verdict(&matcher, "a.py"), None);
        let both = TypeMatcher::new(&config(&["rust", "py"], &["py"], vec![])).unwrap();
        assert_eq!(verdict(&both, "a.py"), Some(Verdict::Ignore));
        assert_eq!(verdict(&both, "a.rs"), Some(Verdict::Whitelist));
        assert!(TypeMatcher::new(&TypeConfig::default()).unwrap().is_empty());
    }

    #[test]
    fn type_add_extends_and_creates_types() {
        let edits = vec![add("rust", &["*.rsx"]), add("mine", &["*.zz", "Makefile"])];
        let table = TypeTable::from_config(&config(&[], &[], edits)).unwrap();
        assert_eq!(table.globs("rust").unwrap(), ["*.rs", "*.rsx"]);
        assert_eq!(table.globs("mine").unwrap(), ["*.zz", "Makefile"]);
    }

    #[test]
    fn include_copies_globs_at_that_moment() {
        let edits = vec![add("mine", &["include:rust,c"]), add("rust", &["*.late"])];
        let table = TypeTable::from_config(&config(&[], &[], edits)).unwrap();
        assert_eq!(
            table.globs("mine").unwrap(),
            ["*.rs", "*.[chH]", "*.[chH].in", "*.cats"]
        );
        let whole = vec![add("two:include:rust,toml", &[])];
        let table = TypeTable::from_config(&config(&[], &[], whole)).unwrap();
        assert_eq!(table.globs("two").unwrap().len(), 3);
    }

    #[test]
    fn clear_removes_the_type() {
        let edits = vec![TypeEdit::Clear("rust".to_owned())];
        let cleared = config(&["rust"], &[], edits.clone());
        let error = TypeMatcher::new(&cleared).unwrap_err();
        assert_eq!(error, IgnoreError::UnrecognizedType("rust".to_owned()));
        let list = format_type_list(&config(&[], &[], edits)).unwrap();
        assert!(!list.contains("\nrust:") && !list.starts_with("rust:"));
        let readded = vec![TypeEdit::Clear("rust".to_owned()), add("rust", &["*.rr"])];
        let matcher = TypeMatcher::new(&config(&["rust"], &[], readded)).unwrap();
        assert_eq!(verdict(&matcher, "x.rr"), Some(Verdict::Whitelist));
        assert_eq!(verdict(&matcher, "x.rs"), Some(Verdict::Ignore));
    }

    #[test]
    fn invalid_definitions_are_rejected() {
        for bad in [
            "a:",
            "a b:*.x",
            "a_b:*.x",
            ":*.x",
            "all:*.x",
            "x:foo:bar",
            "a:include:",
        ] {
            let result = TypeTable::from_config(&config(&[], &[], vec![add(bad, &[])]));
            assert_eq!(result, Err(IgnoreError::InvalidTypeDefinition), "{bad}");
        }
        let unknown = vec![add("a:include:nonexist", &[])];
        let result = TypeTable::from_config(&config(&[], &[], unknown));
        assert_eq!(result, Err(IgnoreError::InvalidTypeDefinition));
        assert!(TypeTable::from_config(&config(&[], &[], vec![add("é", &["*.x"])])).is_ok());
    }

    #[test]
    fn list_output_sorts_globs_and_types() {
        let edits = vec![add("zeta", &["*.zz", "*.aa"])];
        let list = format_type_list(&config(&[], &[], edits)).unwrap();
        assert!(list.contains("\nzeta: *.aa, *.zz\n"));
    }

    #[test]
    fn all_selects_every_type() {
        let matcher = TypeMatcher::new(&config(&["all"], &[], vec![])).unwrap();
        assert_eq!(verdict(&matcher, "a.rs"), Some(Verdict::Whitelist));
        assert_eq!(verdict(&matcher, "a.unknownext"), Some(Verdict::Ignore));
        let none = TypeMatcher::new(&config(&[], &["all"], vec![])).unwrap();
        assert_eq!(verdict(&none, "a.txt"), Some(Verdict::Ignore));
    }

    #[test]
    fn bad_globs_surface_only_when_selected() {
        let edits = vec![add("weird", &["[x"])];
        assert!(TypeMatcher::new(&config(&[], &[], edits.clone())).is_ok());
        let selected = config(&["weird"], &[], edits);
        assert!(matches!(
            TypeMatcher::new(&selected),
            Err(IgnoreError::Glob(_))
        ));
    }
}
