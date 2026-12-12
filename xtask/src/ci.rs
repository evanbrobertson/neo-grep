//! `cargo xtask ci`: every gate a pull request must pass, in order.

use std::path::Path;
use std::time::Instant;

use crate::runner::run_command;
use crate::{oracle, tigerstyle};

type StepFunction = fn(&Path) -> Result<(), String>;

fn format_check(root: &Path) -> Result<(), String> {
    run_command(root, "cargo", &["fmt", "--all", "--", "--check"])
}

fn workspace_tests(root: &Path) -> Result<(), String> {
    run_command(root, "cargo", &["test", "--workspace"])
}

fn alloc_budget(root: &Path) -> Result<(), String> {
    run_command(
        root,
        "cargo",
        &["test", "-p", "neog_bench", "--test", "alloc_budget"],
    )
}

/// The gates in the order they run.
fn steps() -> [(&'static str, StepFunction); 5] {
    [
        ("fmt", format_check),
        ("tigerstyle", tigerstyle::run),
        ("test", workspace_tests),
        ("alloc-budget", alloc_budget),
        ("oracle", oracle::run),
    ]
}

/// The `ci` command. Stops at the first failing step.
pub fn run(root: &Path) -> Result<(), String> {
    let mut summary = Vec::new();
    for (name, step) in steps() {
        println!("\n==> ci: {name}");
        let started = Instant::now();
        step(root).map_err(|error| format!("ci step `{name}` failed: {error}"))?;
        summary.push(format!(
            "{name}: ok in {:.1}s",
            started.elapsed().as_secs_f64()
        ));
    }
    println!("\n==> ci summary");
    for line in &summary {
        println!("{line}");
    }
    assert_eq!(summary.len(), steps().len());
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_gate_order_matches_the_spec() {
        let names: Vec<&str> = steps().iter().map(|(name, _)| *name).collect();
        assert_eq!(
            names,
            ["fmt", "tigerstyle", "test", "alloc-budget", "oracle"]
        );
    }
}
