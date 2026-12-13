//! `Cargo.toml` checks: every crate but `neog_sys` inherits the workspace lints, `neog_sys`
//! keeps a lint table that cannot drift from them, only listed crates depend on `neog_sys`,
//! and the crates that must stay dependency-free do.

use crate::source_scan::Violation;

/// The attribute every crate root but `neog_sys`'s must carry.
pub const DENY_UNSAFE_ATTRIBUTE: &str = "#![forbid(unsafe_code)]";

/// The attribute the `neog_sys` crate root must carry instead.
pub const SYS_ROOT_ATTRIBUTE: &str = "#![deny(unsafe_op_in_unsafe_fn)]";

/// The one crate that may hold `unsafe`.
pub const SYS_CRATE: &str = "neog_sys";

/// The crates that may depend on `neog_sys`. Adding one is a reviewed change to this list.
pub const SYS_DEPENDENTS: [&str; 4] = ["neog_search", "neog_regex", "neog_printer", "neog"];

/// Lints that `neog_sys` must set in addition to every `[workspace.lints.clippy]` entry.
const SYS_EXTRA_CLIPPY_LINTS: [&str; 2] = [
    "undocumented_unsafe_blocks",
    "multiple_unsafe_ops_per_block",
];

/// The workspace lint that `neog_sys` replaces.
const UNSAFE_LINT: &str = "unsafe_code";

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

fn violation(path: &str, message: String) -> Violation {
    Violation {
        path: path.to_owned(),
        line: 0,
        message,
    }
}

/// The `key = value` lines of one table, spaces removed and trailing comments cut.
fn table(manifest: &str, header: &str) -> Vec<(String, String)> {
    let mut found = Vec::new();
    for (section, entry) in entries(manifest) {
        let Some(entry) = entry else { continue };
        if section != header {
            continue;
        }
        let entry = entry.split('#').next().unwrap_or("");
        if let Some((key, value)) = entry.split_once('=') {
            found.push((key.to_owned(), value.to_owned()));
        }
    }
    found
}

fn names_sys_crate(section: &str, entry: Option<&str>) -> bool {
    let Some(entry) = entry else {
        let name = section.trim_matches(|character| character == '[' || character == ']');
        return name.rsplit('.').next() == Some(SYS_CRATE) && name.contains("dependencies");
    };
    let key = entry.split('=').next().unwrap_or("");
    let is_key = key == SYS_CRATE || key.starts_with(&format!("{SYS_CRATE}."));
    is_key || entry.contains(&format!("package=\"{SYS_CRATE}\""))
}

/// Only the crates in [`SYS_DEPENDENTS`] may depend on `neog_sys`, in any dependency table.
fn is_forbidden_sys_dependent(crate_name: &str, found: &[(String, Option<String>)]) -> bool {
    if crate_name == SYS_CRATE || SYS_DEPENDENTS.contains(&crate_name) {
        return false;
    }
    found.iter().any(|(section, entry)| {
        is_dependency_section(section) && names_sys_crate(section, entry.as_deref())
    })
}

/// Checks the manifest of the crate called `crate_name`.
pub fn check_manifest(path: &str, crate_name: &str, manifest: &str) -> Vec<Violation> {
    let mut violations = Vec::new();
    let found = entries(manifest);
    let inherits_lints = found
        .iter()
        .any(|(section, entry)| section == "[lints]" && entry.as_deref() == Some("workspace=true"));
    if crate_name == SYS_CRATE && inherits_lints {
        let message =
            format!("`{SYS_CRATE}` must not inherit the workspace lints; it keeps its own tables");
        violations.push(violation(path, message));
    } else if crate_name != SYS_CRATE && !inherits_lints {
        let message = "missing `[lints]` with `workspace = true`".to_owned();
        violations.push(violation(path, message));
    }
    if is_forbidden_sys_dependent(crate_name, &found) {
        let message =
            format!("`{crate_name}` may not depend on `{SYS_CRATE}`; allowed: {SYS_DEPENDENTS:?}");
        violations.push(violation(path, message));
    }
    if DEPENDENCY_FREE_CRATES.contains(&crate_name) {
        for (section, entry) in &found {
            if is_dependency_section(section) && (entry.is_some() || section.contains('.')) {
                let message = format!("`{crate_name}` must have no dependencies");
                violations.push(violation(path, message));
                break;
            }
        }
    }
    assert!(violations.len() <= 3);
    violations
}

/// Reports each lint in `required` that `actual` lacks or sets to another value.
fn missing_lints(
    path: &str,
    header: &str,
    required: &[(String, String)],
    actual: &[(String, String)],
    out: &mut Vec<Violation>,
) {
    for (name, value) in required {
        if !actual
            .iter()
            .any(|(key, found)| key == name && found == value)
        {
            let message = format!("`{header}` must hold `{name} = {value}`");
            out.push(violation(path, message));
        }
    }
}

/// Checks that the `neog_sys` lint tables hold every workspace entry (except `unsafe_code`)
/// at the same level, plus the `unsafe` lints, so the tables cannot drift from the workspace's.
pub fn check_sys_lints(path: &str, manifest: &str, workspace: &str) -> Vec<Violation> {
    let mut violations = Vec::new();
    let workspace_clippy = table(workspace, "[workspace.lints.clippy]");
    let workspace_rust = table(workspace, "[workspace.lints.rust]");
    if workspace_clippy.is_empty() || workspace_rust.is_empty() {
        let message = "the workspace manifest has no `[workspace.lints.*]` tables".to_owned();
        violations.push(violation(path, message));
    }
    let mut clippy = workspace_clippy;
    for name in SYS_EXTRA_CLIPPY_LINTS {
        clippy.push((name.to_owned(), "\"deny\"".to_owned()));
    }
    let mut rust: Vec<(String, String)> = workspace_rust
        .into_iter()
        .filter(|(name, _)| name != UNSAFE_LINT)
        .collect();
    rust.push(("unsafe_op_in_unsafe_fn".to_owned(), "\"deny\"".to_owned()));
    missing_lints(
        path,
        "[lints.clippy]",
        &clippy,
        &table(manifest, "[lints.clippy]"),
        &mut violations,
    );
    missing_lints(
        path,
        "[lints.rust]",
        &rust,
        &table(manifest, "[lints.rust]"),
        &mut violations,
    );
    violations
}

/// Checks that a crate root file carries `#![forbid(unsafe_code)]`, or for `neog_sys`
/// `#![deny(unsafe_op_in_unsafe_fn)]`.
pub fn check_crate_root(path: &str, crate_name: &str, source: &str) -> Vec<Violation> {
    let required = if crate_name == SYS_CRATE {
        SYS_ROOT_ATTRIBUTE
    } else {
        DENY_UNSAFE_ATTRIBUTE
    };
    if source.lines().any(|line| line.trim() == required) {
        return Vec::new();
    }
    vec![violation(
        path,
        format!("crate root must contain `{required}`"),
    )]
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
        let good = "//! doc\n\n#![forbid(unsafe_code)]\n";
        assert!(check_crate_root("lib.rs", "neog_a", good).is_empty());
        assert_eq!(check_crate_root("lib.rs", "neog_a", "//! doc\n").len(), 1);
        let commented = "// #![forbid(unsafe_code)]\n";
        assert_eq!(check_crate_root("lib.rs", "neog_a", commented).len(), 1);
    }

    const WORKSPACE: &str = concat!(
        "[workspace.lints.rust]\nunsafe_code = \"forbid\"\nunused_must_use = \"deny\"\n\n",
        "[workspace.lints.clippy]\nall = { level = \"deny\", priority = -1 }\n",
        "unwrap_used = \"deny\"\n# a comment\ncollapsible_if = \"allow\"\n",
    );

    const SYS: &str = concat!(
        "[package]\nname = \"neog_sys\"\n\n",
        "[lints.rust]\nunused_must_use = \"deny\"\nunsafe_op_in_unsafe_fn = \"deny\"\n\n",
        "[lints.clippy]\nall = { level = \"deny\", priority = -1 }\n",
        "unwrap_used = \"deny\"\ncollapsible_if = \"allow\"\n",
        "undocumented_unsafe_blocks = \"deny\"\nmultiple_unsafe_ops_per_block = \"deny\"\n",
    );

    fn sys_lint_messages(manifest: &str) -> Vec<String> {
        check_sys_lints("c/Cargo.toml", manifest, WORKSPACE)
            .iter()
            .map(ToString::to_string)
            .collect()
    }

    #[test]
    fn the_sys_crate_keeps_its_own_lint_tables_and_other_crates_may_not() {
        assert!(check_manifest("c/Cargo.toml", SYS_CRATE, SYS).is_empty());
        assert!(sys_lint_messages(SYS).is_empty());
        let inheriting = format!("{SYS}\n[lints]\nworkspace = true\n");
        let found = check_manifest("c/Cargo.toml", SYS_CRATE, &inheriting);
        assert_eq!(found.len(), 1);
        assert!(found[0].message.contains("must not inherit"));
        assert_eq!(check_manifest("c/Cargo.toml", "neog_a", SYS).len(), 1);
    }

    #[test]
    fn the_sys_clippy_table_cannot_drift_from_the_workspace() {
        let drifted = [
            SYS.replace("unwrap_used = \"deny\"\n", ""),
            SYS.replace("unwrap_used = \"deny\"", "unwrap_used = \"warn\""),
            SYS.replace("collapsible_if = \"allow\"", "collapsible_if = \"deny\""),
            SYS.replace("priority = -1", "priority = 0"),
            SYS.replace("all = { level = \"deny\", priority = -1 }\n", ""),
        ];
        for manifest in drifted {
            assert_eq!(sys_lint_messages(&manifest).len(), 1, "{manifest}");
        }
        let extra = SYS.replace("[lints.clippy]\n", "[lints.clippy]\nsome_lint = \"warn\"\n");
        assert!(sys_lint_messages(&extra).is_empty());
    }

    #[test]
    fn the_sys_tables_hold_the_unsafe_lints() {
        for lint in [
            "undocumented_unsafe_blocks",
            "multiple_unsafe_ops_per_block",
        ] {
            let weak = SYS.replace(&format!("{lint} = \"deny\""), &format!("{lint} = \"warn\""));
            assert_eq!(sys_lint_messages(&weak).len(), 1, "{lint}");
            let gone = SYS.replace(&format!("{lint} = \"deny\"\n"), "");
            assert_eq!(sys_lint_messages(&gone).len(), 1, "{lint}");
        }
        for (from, to) in [
            ("unsafe_op_in_unsafe_fn = \"deny\"\n", ""),
            (
                "unsafe_op_in_unsafe_fn = \"deny\"",
                "unsafe_op_in_unsafe_fn = \"warn\"",
            ),
            ("unused_must_use = \"deny\"\n", ""),
        ] {
            assert_eq!(sys_lint_messages(&SYS.replace(from, to)).len(), 1, "{from}");
        }
    }

    #[test]
    fn a_workspace_without_lint_tables_fails_the_sys_check() {
        let found = check_sys_lints("c/Cargo.toml", SYS, "[workspace]\n");
        assert_eq!(found.len(), 1);
        assert!(found[0].message.contains("no `[workspace.lints.*]`"));
    }

    #[test]
    fn only_listed_crates_may_depend_on_the_sys_crate() {
        let forms = [
            "[dependencies]\nneog_sys = { workspace = true }\n",
            "[dependencies]\nneog_sys.workspace = true\n",
            "[dependencies]\nneog_sys = { path = \"../neog_sys\" }\n",
            "[dev-dependencies]\nneog_sys = { workspace = true }\n",
            "[build-dependencies]\nneog_sys = { workspace = true }\n",
            "[dependencies.neog_sys]\nworkspace = true\n",
            "[dependencies]\nsys = { workspace = true, package = \"neog_sys\" }\n",
            "[target.'cfg(unix)'.dependencies]\nneog_sys = { workspace = true }\n",
        ];
        for form in forms {
            let manifest = format!("{GOOD}{form}");
            let found = check_manifest("c/Cargo.toml", "neog_walk", &manifest);
            assert_eq!(found.len(), 1, "{form}");
            assert!(found[0].message.contains("may not depend on `neog_sys`"));
            for allowed in SYS_DEPENDENTS {
                assert!(check_manifest("c/Cargo.toml", allowed, &manifest).is_empty());
            }
        }
        let unrelated = format!("{GOOD}[dependencies]\nneog_sys_tools = \"1\"\nmemchr = \"2\"\n");
        assert!(check_manifest("c/Cargo.toml", "neog_walk", &unrelated).is_empty());
    }

    #[test]
    fn the_sys_root_needs_its_own_attribute() {
        let deny = "//! doc\n\n#![deny(unsafe_op_in_unsafe_fn)]\n";
        assert!(check_crate_root("lib.rs", SYS_CRATE, deny).is_empty());
        let forbid = "//! doc\n\n#![forbid(unsafe_code)]\n";
        assert_eq!(check_crate_root("lib.rs", SYS_CRATE, forbid).len(), 1);
        assert_eq!(check_crate_root("lib.rs", "neog_a", deny).len(), 1);
    }
}
