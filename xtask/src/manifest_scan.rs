//! `Cargo.toml` checks: every crate inherits the workspace lints, and the crates that must
//! stay dependency-free do.

use crate::source_scan::Violation;

/// The attribute every crate root must carry.
pub const DENY_UNSAFE_ATTRIBUTE: &str = "#![deny(unsafe_code)]";

/// The one file in the workspace that may hold `unsafe`, behind the `io-uring` feature.
pub const AUDITED_UNSAFE_FILE: &str = "crates/neog_uring/src/ring.rs";

/// Crates that may not declare a dependency of any kind.
pub const DEPENDENCY_FREE_CRATES: [&str; 2] = ["neog_common", "xtask"];

fn is_dependency_section(header: &str) -> bool {
    let name = header.trim_matches(|character| character == '[' || character == ']');
    let last = name.rsplit('.').next().unwrap_or(name);
    let table_of_one = name.split('.').any(|part| part.ends_with("dependencies"));
    last.ends_with("dependencies") || table_of_one
}

/// Splits a manifest into `(section header, entry)` pairs. A header with no entries is
/// reported as an entry-less pair so `[dependencies.foo]` still counts.
fn entries(manifest: &str) -> Vec<(String, Option<String>)> {
    let mut found = Vec::new();
    let mut section = String::new();
    for line in manifest.lines().map(str::trim) {
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if line.starts_with('[') {
            line.clone_into(&mut section);
            found.push((section.clone(), None));
        } else {
            found.push((section.clone(), Some(line.replace(' ', ""))));
        }
    }
    found
}

/// Checks the manifest of the crate called `crate_name`.
pub fn check_manifest(path: &str, crate_name: &str, manifest: &str) -> Vec<Violation> {
    let mut violations = Vec::new();
    let found = entries(manifest);
    let inherits_lints = found
        .iter()
        .any(|(section, entry)| section == "[lints]" && entry.as_deref() == Some("workspace=true"));
    if !inherits_lints {
        let message = "missing `[lints]` with `workspace = true`".to_owned();
        violations.push(Violation {
            path: path.to_owned(),
            line: 0,
            message,
        });
    }
    if DEPENDENCY_FREE_CRATES.contains(&crate_name) {
        for (section, entry) in &found {
            if is_dependency_section(section) && (entry.is_some() || section.contains('.')) {
                let message = format!("`{crate_name}` must have no dependencies");
                violations.push(Violation {
                    path: path.to_owned(),
                    line: 0,
                    message,
                });
                break;
            }
        }
    }
    assert!(violations.len() <= 2);
    violations
}

/// Checks that a crate root file carries `#![deny(unsafe_code)]`.
pub fn check_crate_root(path: &str, source: &str) -> Vec<Violation> {
    let present = source
        .lines()
        .any(|line| line.trim() == DENY_UNSAFE_ATTRIBUTE);
    if present {
        return Vec::new();
    }
    let message = format!("crate root must contain `{DENY_UNSAFE_ATTRIBUTE}`");
    vec![Violation {
        path: path.to_owned(),
        line: 0,
        message,
    }]
}

#[cfg(test)]
mod tests {
    use super::*;

    const GOOD: &str = "[package]\nname = \"x\"\n\n[lints]\nworkspace = true\n\n[dependencies]\n";

    #[test]
    fn inheriting_the_workspace_lints_passes() {
        assert!(check_manifest("c/Cargo.toml", "x", GOOD).is_empty());
        assert!(check_manifest("c/Cargo.toml", "x", "[lints]\nworkspace=true\n").is_empty());
    }

    #[test]
    fn missing_or_wrong_lints_fail() {
        for manifest in [
            "[package]\nname = \"x\"\n",
            "[package]\nname = \"x\"\n[lints]\n",
            "[package]\nname = \"x\"\n[lints]\nworkspace = false\n",
            "[package]\nworkspace = true\n",
            "[lints.rust]\nunsafe_code = \"allow\"\n",
        ] {
            assert_eq!(
                check_manifest("c/Cargo.toml", "x", manifest).len(),
                1,
                "{manifest}"
            );
        }
    }

    #[test]
    fn dependency_free_crates_reject_any_dependency() {
        for section in ["dependencies", "dev-dependencies", "build-dependencies"] {
            let manifest = format!("{GOOD}\n[{section}]\nserde = \"1\"\n");
            let violations = check_manifest("c/Cargo.toml", "neog_common", &manifest);
            assert_eq!(violations.len(), 1, "{section}");
        }
        let table = format!("{GOOD}\n[dependencies.serde]\nversion = \"1\"\n");
        assert_eq!(check_manifest("c/Cargo.toml", "xtask", &table).len(), 1);
        let target = format!("{GOOD}\n[target.'cfg(unix)'.dependencies]\nlibc = \"0.2\"\n");
        assert_eq!(check_manifest("c/Cargo.toml", "xtask", &target).len(), 1);
    }

    #[test]
    fn dependency_free_crates_pass_with_empty_tables_and_other_crates_may_depend() {
        assert!(check_manifest("c/Cargo.toml", "neog_common", GOOD).is_empty());
        let with_dependency = format!("{GOOD}memchr = \"2\"\n");
        assert!(check_manifest("c/Cargo.toml", "neog_walk", &with_dependency).is_empty());
    }

    #[test]
    fn crate_roots_need_the_deny_attribute() {
        assert!(check_crate_root("lib.rs", "//! doc\n\n#![deny(unsafe_code)]\n").is_empty());
        assert_eq!(check_crate_root("lib.rs", "//! doc\n").len(), 1);
        assert_eq!(
            check_crate_root("lib.rs", "// #![deny(unsafe_code)]\n").len(),
            1
        );
    }
}
