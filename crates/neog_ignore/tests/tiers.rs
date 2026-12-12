//! The tiered rule lookup against a naive reference: the last matching rule wins.
//!
//! The reference matches every rule's glob against the whole path, in order, with no tiers and
//! no short-circuit. Random rule sets and paths must give the same answer from both.

#![cfg(test)]

use neog_ignore::{Glob, RuleSetBuilder};

struct Random(u64);

impl Random {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    fn below(&mut self, bound: usize) -> usize {
        usize::try_from(self.next() % u64::try_from(bound).unwrap()).unwrap()
    }

    fn pick<'a>(&mut self, items: &[&'a str]) -> &'a str {
        items[self.below(items.len())]
    }
}

const BODIES: &[&str] = &[
    "a",
    "b",
    "ab",
    "a.rs",
    "b.rs",
    "*.rs",
    "*.txt",
    "*.r?",
    "a*",
    "b*",
    "*",
    "?",
    "??",
    "[ab]*",
    "[!a]*",
    "*b",
    "a*b",
    "src",
    "src/a",
    "src/*.rs",
    "src/**",
    "**/a",
    "**/src/a",
    "a/**/b",
    "**",
    "x/y",
    "x/*/z",
    "*.tar.gz",
    "*.gz",
    ".git*",
    "a?",
    "{a,b}",
    "{a,b}*.rs",
    "*.{rs,txt}",
];

const SEGMENTS: &[&str] = &[
    "a", "b", "ab", "a.rs", "b.rs", "x", "y", "z", "src", "c.txt", "a.tar.gz",
];

struct Rule {
    negated: bool,
    dir_only: bool,
    anchored: bool,
    body: &'static str,
}

fn rule_line(rule: &Rule) -> String {
    let lead = if rule.negated { "!" } else { "" };
    let slash = if rule.anchored { "/" } else { "" };
    let trail = if rule.dir_only { "/" } else { "" };
    format!("{lead}{slash}{}{trail}", rule.body)
}

/// The glob text `git` compiles for the rule, matched against the path from the source's root.
fn reference_glob(rule: &Rule) -> String {
    let has_slash = rule.anchored || rule.body.contains('/');
    let mut glob = rule.body.to_owned();
    if glob.ends_with("/**") {
        glob.push_str("/*");
    }
    if has_slash || glob.starts_with("**/") || glob == "**" {
        glob
    } else {
        format!("**/{glob}")
    }
}

fn reference(rules: &[Rule], globs: &[Glob], path: &str, is_dir: bool) -> Option<(u32, bool)> {
    for (index, rule) in rules.iter().enumerate().rev() {
        if (!rule.dir_only || is_dir) && globs[index].is_match(path.as_bytes()) {
            return Some((u32::try_from(index).unwrap(), rule.negated));
        }
    }
    None
}

#[test]
fn tiered_lookup_agrees_with_the_naive_reference() {
    let mut random = Random(0x9E37_79B9_7F4A_7C15);
    let mut checked = 0_u32;
    let mut matched = 0_u32;
    for _ in 0..400 {
        let count = 1 + random.below(6);
        let rules: Vec<Rule> = (0..count)
            .map(|_| Rule {
                negated: random.below(3) == 0,
                dir_only: random.below(4) == 0,
                anchored: random.below(5) == 0,
                body: random.pick(BODIES),
            })
            .collect();
        let mut builder = RuleSetBuilder::new();
        let mut globs = Vec::new();
        for rule in &rules {
            builder.add_line(&rule_line(rule), false).unwrap();
            globs.push(Glob::new(&reference_glob(rule), false).unwrap());
        }
        let set = builder.build();
        assert_eq!(set.len(), rules.len());
        for _ in 0..40 {
            let depth = 1 + random.below(3);
            let parts: Vec<&str> = (0..depth).map(|_| random.pick(SEGMENTS)).collect();
            let path = parts.join("/");
            let is_dir = random.below(3) == 0;
            let name = parts[depth - 1];
            let found = set
                .find(name.as_bytes(), Some(path.as_bytes()), is_dir)
                .map(|hit| (hit.rule_index, hit.is_negated));
            let expected = reference(&rules, &globs, &path, is_dir);
            let lines: Vec<String> = rules.iter().map(rule_line).collect();
            assert_eq!(found, expected, "rules {lines:?} path {path} dir {is_dir}");
            checked += 1;
            matched += u32::from(expected.is_some());
        }
    }
    assert!(
        checked == 16_000 && matched > 1_500,
        "{matched} of {checked} paths matched a rule"
    );
}

#[test]
fn rules_without_a_slash_never_need_the_path() {
    let mut builder = RuleSetBuilder::new();
    for line in ["*.rs", "a*", "name", "**/deep", "**", "[ab]?", "{x,y}.z"] {
        builder.add_line(line, false).unwrap();
    }
    let set = builder.build();
    assert!(!set.has_path_rules());
    assert!(set.find(b"deep", None, false).is_some());
    let mut with_slash = RuleSetBuilder::new();
    with_slash.add_line("a/b", false).unwrap();
    assert!(with_slash.build().has_path_rules());
}
