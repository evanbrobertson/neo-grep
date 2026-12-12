//! Running one case against `rg` and `neog` and judging the result.

use std::path::{Path, PathBuf};

use crate::oracle::cases::{Case, Kind, Need};
use crate::oracle::diff::compare_runs;
use crate::oracle::exec::{Captured, Invocation, execute, execute_closing_stdout};
use crate::oracle::fixtures::Fixture;
use crate::oracle::normalize::{binary_name, stdout_for};
use crate::oracle::parallel::{Shape, compare_block_sets};
use crate::oracle::pty::{script_args, script_works, shell_quote};

/// The marker in arguments and environment values for the fixture root.
const ROOT_MARKER: &str = "@ROOT@";

/// How often the parallel side runs, to give a race several chances.
const PARALLEL_RUNS: usize = 3;

/// The result of one case.
#[derive(Debug, PartialEq, Eq)]
pub enum Outcome {
    /// The case passed; the text says what the reference run produced.
    Pass(String),
    Fail(String),
    Skip(String),
}

/// Which binary a command line is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Side {
    Reference,
    Candidate,
}

/// What every case shares.
#[derive(Debug)]
pub struct Context<'a> {
    fixture: &'a Fixture,
    binary: &'a Path,
    base_env: Vec<(String, String)>,
    pty_works: bool,
}

impl<'a> Context<'a> {
    pub fn new(fixture: &'a Fixture, binary: &'a Path) -> Self {
        let home = fixture.root().join("home");
        let path = std::env::var("PATH").unwrap_or_else(|_| String::from("/usr/bin:/bin"));
        let text = |path: PathBuf| path.display().to_string();
        let base_env = vec![
            (String::from("PATH"), path),
            (String::from("HOME"), text(home.clone())),
            (String::from("XDG_CONFIG_HOME"), text(home.join(".config"))),
        ];
        let pty_works = script_works(fixture.root(), &base_env);
        Self {
            fixture,
            binary,
            base_env,
            pty_works,
        }
    }

    fn program(&self, side: Side) -> &Path {
        match side {
            Side::Reference => Path::new("rg"),
            Side::Candidate => self.binary,
        }
    }

    fn substitute(&self, text: &str) -> String {
        text.replace(ROOT_MARKER, &self.fixture.root().display().to_string())
    }

    /// Deterministic cases run with `-j 1` unless they already control the order.
    fn needs_serial_flag(case: &Case) -> bool {
        let serial_kind = !matches!(case.kind, Kind::Parallel(_));
        let controls = |argument: &String| {
            let name = argument.split('=').next().unwrap_or("");
            matches!(
                name,
                "-j" | "--threads" | "--sort" | "--sortr" | "--sort-files"
            ) || (argument.starts_with("-j") && argument.len() > 2)
        };
        let env_threads = case.env.iter().any(|(key, _)| key == "RIPGREP_THREADS");
        serial_kind && !case.default_threads && !env_threads && !case.args.iter().any(controls)
    }

    fn arguments(&self, case: &Case, side: Side) -> Vec<String> {
        let mut args: Vec<String> = Vec::new();
        if case.no_mmap {
            args.push(String::from("--no-mmap"));
        }
        if matches!(case.kind, Kind::Parallel(_)) {
            let threads = match (side, case.threads_from_env) {
                (Side::Reference, _) => Some("1"),
                (Side::Candidate, false) => Some("4"),
                (Side::Candidate, true) => None,
            };
            if let Some(count) = threads {
                args.extend([String::from("-j"), String::from(count)]);
            }
        }
        if Self::needs_serial_flag(case) {
            args.extend([String::from("-j"), String::from("1")]);
        }
        args.extend(case.args.iter().map(|argument| self.substitute(argument)));
        args
    }

    fn environment(&self, case: &Case, side: Side) -> Vec<(String, String)> {
        let mut env = self.base_env.clone();
        if case.kind == Kind::Pty {
            env.push((String::from("TERM"), String::from("xterm-256color")));
        }
        env.extend(
            case.env
                .iter()
                .map(|(key, value)| (key.clone(), self.substitute(value))),
        );
        if case.threads_from_env && side == Side::Candidate {
            env.push((String::from("RIPGREP_THREADS"), String::from("4")));
        }
        env
    }

    fn skip_reason(&self, case: &Case) -> Option<String> {
        case.needs.iter().find_map(|need| match need {
            Need::Tool(name) if !self.fixture.has_tool(name) => Some(format!("{name} is missing")),
            Need::LockedFiles if !self.fixture.locked_files_work() => {
                Some(String::from("mode 000 does not block this user"))
            }
            Need::ProcVersion if !Path::new("/proc/version").is_file() => {
                Some(String::from("no /proc/version"))
            }
            Need::Pty if !self.pty_works => Some(String::from("`script` cannot allocate a pty")),
            _ => None,
        })
    }

    fn run(&self, case: &Case, side: Side) -> Result<Captured, String> {
        let args = self.arguments(case, side);
        let env = self.environment(case, side);
        let cwd = self.fixture.root().join(case.cwd);
        let program = self.program(side);
        let wrapped = script_args(program, &args);
        let invocation = if case.kind == Kind::Pty {
            Invocation {
                program: Path::new("script"),
                args: &wrapped,
                env: &env,
                stdin: None,
                cwd: &cwd,
            }
        } else {
            Invocation {
                program,
                args: &args,
                env: &env,
                stdin: case.stdin.as_deref(),
                cwd: &cwd,
            }
        };
        if case.kind == Kind::ClosedStdout {
            return execute_closing_stdout(&invocation);
        }
        execute(&invocation)
    }

    fn command_line(&self, case: &Case, side: Side) -> String {
        let words: Vec<String> = self
            .arguments(case, side)
            .iter()
            .map(|argument| shell_quote(argument))
            .collect();
        let program = shell_quote(&self.program(side).display().to_string());
        let envs: Vec<String> = case
            .env
            .iter()
            .map(|(key, value)| format!("{key}={value} "))
            .collect();
        format!(
            "cd {}/{} && {}{program} {}",
            self.fixture.root().display(),
            case.cwd,
            envs.concat(),
            words.join(" ")
        )
    }
}

fn normalized(case: &Case, side: Side, run: &Captured) -> Captured {
    let stderr = match side {
        Side::Candidate => binary_name(&run.stderr),
        Side::Reference => run.stderr.clone(),
    };
    let stdout = match side {
        Side::Candidate if case.kind == Kind::Pty => binary_name(&run.stdout),
        _ => run.stdout.clone(),
    };
    Captured {
        exit_code: run.exit_code,
        stdout: stdout_for(&case.args, &stdout),
        stderr,
    }
}

fn judge_exact(case: &Case, expected: &Captured, actual: &Captured) -> Vec<String> {
    let want = normalized(case, Side::Reference, expected);
    let got = normalized(case, Side::Candidate, actual);
    compare_runs(&want, &got)
}

fn judge_parallel(
    case: &Case,
    shape: Shape,
    expected: &Captured,
    actual: &Captured,
) -> Vec<String> {
    let want = normalized(case, Side::Reference, expected);
    let got = normalized(case, Side::Candidate, actual);
    let mut problems = compare_runs(
        &Captured {
            stdout: Vec::new(),
            ..want.clone()
        },
        &Captured {
            stdout: Vec::new(),
            ..got.clone()
        },
    );
    if let Err(why) = compare_block_sets(shape, &want.stdout, &got.stdout) {
        problems.push(format!("stdout blocks: {why}"));
    }
    problems
}

fn describe(context: &Context<'_>, case: &Case, problems: &[String]) -> String {
    let mut lines = vec![
        format!(
            "  reference: {}",
            context.command_line(case, Side::Reference)
        ),
        format!(
            "  candidate: {}",
            context.command_line(case, Side::Candidate)
        ),
    ];
    if let Some(stdin) = &case.stdin {
        lines.push(format!("  stdin: {} bytes", stdin.len()));
    }
    lines.extend(
        problems
            .iter()
            .map(|problem| format!("  {}", problem.replace('\n', "\n  "))),
    );
    lines.push(format!(
        "  replay: cargo xtask oracle --filter '{}'",
        case.name
    ));
    lines.join("\n")
}

fn observed(run: &Captured) -> String {
    format!(
        "exit {}, stdout {} bytes, stderr {} bytes",
        run.exit_code,
        run.stdout.len(),
        run.stderr.len()
    )
}

fn problems_of(context: &Context<'_>, case: &Case) -> Result<(Vec<String>, String), String> {
    let expected = context
        .run(case, Side::Reference)
        .map_err(|e| format!("rg: {e}"))?;
    let repeats = if matches!(case.kind, Kind::Parallel(_)) {
        PARALLEL_RUNS
    } else {
        1
    };
    let mut problems = Vec::new();
    for _ in 0..repeats {
        let actual = context
            .run(case, Side::Candidate)
            .map_err(|e| format!("binary: {e}"))?;
        problems = match case.kind {
            Kind::Parallel(shape) => judge_parallel(case, shape, &expected, &actual),
            _ => judge_exact(case, &expected, &actual),
        };
        if !problems.is_empty() {
            break;
        }
    }
    Ok((problems, observed(&expected)))
}

/// Runs one case and reports pass, fail with a diagnosis, or skip with a reason.
pub fn run_case(context: &Context<'_>, case: &Case) -> Outcome {
    assert!(!case.name.is_empty());
    if let Some(reason) = context.skip_reason(case) {
        return Outcome::Skip(reason);
    }
    match problems_of(context, case) {
        Ok((problems, seen)) if problems.is_empty() => Outcome::Pass(seen),
        Ok((problems, _)) => Outcome::Fail(describe(context, case, &problems)),
        Err(why) => Outcome::Fail(describe(context, case, &[why])),
    }
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::os::unix::fs::PermissionsExt;

    use super::*;

    /// A binary under test that is `rg` with a deliberate defect, written as a shell script.
    struct Mutant {
        directory: PathBuf,
        program: PathBuf,
    }

    impl Mutant {
        fn new(label: &str, body: &str) -> Self {
            let directory =
                std::env::temp_dir().join(format!("neog-mutant-{}-{label}", std::process::id()));
            fs::create_dir_all(&directory).unwrap();
            let program = directory.join("mutant.sh");
            fs::write(&program, format!("#!/bin/bash\n{body}\n")).unwrap();
            fs::set_permissions(&program, fs::Permissions::from_mode(0o755)).unwrap();
            Self { directory, program }
        }

        fn outcome(&self, case: &Case) -> Outcome {
            let fixture = Fixture::build().unwrap();
            let context = Context::new(&fixture, &self.program);
            run_case(&context, case)
        }

        fn failure(&self, case: &Case) -> String {
            match self.outcome(case) {
                Outcome::Fail(why) => why,
                other => panic!("expected a failure, got {other:?}"),
            }
        }
    }

    impl Drop for Mutant {
        fn drop(&mut self) {
            fs::remove_dir_all(&self.directory).unwrap();
        }
    }

    const U: &str = "enc/utf8.txt";

    #[test]
    fn an_exact_copy_of_rg_passes() {
        let mutant = Mutant::new("exact", "exec rg \"$@\"");
        for case in [
            Case::new("t", &["-n", "foo", U]),
            Case::new("t", &["--json", "--stats", "foo", U]),
            Case::new("t", &["foo", "nonexistent"]),
            Case::new("t", &["foo", "many"]).closed_stdout(),
            Case::new("t", &["-c", "foo", "par"]).parallel(Shape::Lines),
        ] {
            assert!(
                matches!(mutant.outcome(&case), Outcome::Pass(_)),
                "{}",
                case.name
            );
        }
    }

    #[test]
    fn a_changed_stdout_byte_is_reported_with_its_offset() {
        let mutant = Mutant::new("stdout", "rg \"$@\" | sed 's/foo bar/foo baz/'");
        let why = mutant.failure(&Case::new("t", &["foo", U]));
        assert!(why.contains("stdout differs at byte offset 6"), "{why}");
        assert!(why.contains("cargo xtask oracle --filter"), "{why}");
    }

    #[test]
    fn a_different_exit_code_is_reported() {
        let mutant = Mutant::new("exit", "rg \"$@\"; exit 9");
        let why = mutant.failure(&Case::new("t", &["foo", U]));
        assert!(
            why.contains("exit code differs: expected 0 (rg), actual 9 (neog)"),
            "{why}"
        );
    }

    #[test]
    fn extra_stderr_is_reported_and_the_binary_name_is_forgiven() {
        let noisy = Mutant::new("stderr", "rg \"$@\"; code=$?; echo oops >&2; exit $code");
        let why = noisy.failure(&Case::new("t", &["foo", U]));
        assert!(why.contains("stderr differs"), "{why}");
        let renamed = Mutant::new("name", "rg \"$@\" 2> >(sed 's/^rg:/neog:/' >&2)");
        let case = Case::new("t", &["foo", "nonexistent"]);
        assert!(matches!(renamed.outcome(&case), Outcome::Pass(_)));
    }

    #[test]
    fn interleaved_files_fail_a_parallel_case() {
        let mutant = Mutant::new("interleave", "rg \"$@\" | sort -t: -k2,2n -s");
        let case = Case::new("t", &["-n", "foo", "par"]).parallel(Shape::PathPrefix);
        let why = mutant.failure(&case);
        assert!(why.contains("interleaved"), "{why}");
    }

    #[test]
    fn a_missing_block_fails_a_parallel_case() {
        let mutant = Mutant::new("drop", "rg \"$@\" | head -n -1");
        let why = mutant.failure(&Case::new("t", &["-l", "foo", "par"]).parallel(Shape::Lines));
        assert!(why.contains("stdout blocks"), "{why}");
    }

    #[test]
    fn a_wrong_exit_code_after_a_closed_stdout_fails() {
        let mutant = Mutant::new("pipe", "rg \"$@\"; exit 5");
        let why = mutant.failure(&Case::new("t", &["foo", "many"]).closed_stdout());
        assert!(why.contains("exit code differs"), "{why}");
    }

    #[test]
    fn a_changed_terminal_stream_fails_a_pty_case() {
        let mutant = Mutant::new("pty", "rg \"$@\" | sed 's/foo/FOO/'");
        let fixture = Fixture::build().unwrap();
        let context = Context::new(&fixture, &mutant.program);
        if !context.pty_works {
            return;
        }
        let outcome = run_case(&context, &Case::new("t", &["-n", "foo", U]).pty());
        assert!(matches!(outcome, Outcome::Fail(_)), "{outcome:?}");
    }

    #[test]
    fn a_missing_tool_skips_and_a_failing_binary_is_not_a_pass() {
        let mutant = Mutant::new("skip", "exit 3");
        let missing = Case::new("t", &["foo", U]).need(Need::Tool("no-such-compressor"));
        assert_eq!(
            mutant.outcome(&missing),
            Outcome::Skip(String::from("no-such-compressor is missing"))
        );
        let broken = mutant.failure(&Case::new("t", &["foo", U]));
        assert!(broken.contains("exit code differs"), "{broken}");
    }

    #[test]
    fn serial_flags_are_added_only_to_unordered_deterministic_cases() {
        let fixture = Fixture::build().unwrap();
        let context = Context::new(&fixture, Path::new("rg"));
        let plain = Case::new("t", &["foo", U]);
        assert_eq!(
            &context.arguments(&plain, Side::Candidate)[..2],
            ["-j", "1"]
        );
        let sorted = Case::new("t", &["--sort", "path", "foo", U]);
        assert_eq!(context.arguments(&sorted, Side::Candidate)[0], "--sort");
        let parallel = Case::new("t", &["foo", "par"]).parallel(Shape::Lines);
        assert_eq!(
            &context.arguments(&parallel, Side::Candidate)[..2],
            ["-j", "4"]
        );
        assert_eq!(
            &context.arguments(&parallel, Side::Reference)[..2],
            ["-j", "1"]
        );
        let mapped = Case::new("t", &["foo", "@ROOT@/x"]).default_threads();
        let root = fixture.root().display().to_string();
        assert_eq!(
            context.arguments(&mapped, Side::Candidate)[1],
            format!("{root}/x")
        );
    }
}
