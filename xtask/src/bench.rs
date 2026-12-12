//! `cargo xtask bench`: wall-time head-to-head runs of `neog` against the pinned `rg` on the
//! four corpus presets, or the Criterion microbenchmarks with `--criterion`.
//!
//! Every case first runs once per tool with captured output. The exit codes and the output
//! must agree, or the case fails and is never timed. The timed runs send stdout to
//! `/dev/null`, so terminal rendering is not measured.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Instant;

use crate::cases::{Case, Parity, suite};
use crate::corpus::{self, Corpus, Preset, Scale};
use crate::oracle::check_version_output;
use crate::report::{Row, Timing, render_table};
use crate::runner::{capture_command, run_command};

const DEFAULT_RUNS: usize = 5;

/// Command-line options of `cargo xtask bench`.
#[derive(Debug, PartialEq, Eq)]
pub struct Options {
    pub bins: Vec<PathBuf>,
    pub presets: Vec<Preset>,
    pub runs: usize,
    pub criterion: bool,
    pub scale: Scale,
    pub rg: String,
    pub filter: Option<String>,
    pub passthrough: Vec<String>,
}

fn value_of<'a>(flag: &str, rest: &mut std::slice::Iter<'a, String>) -> Result<&'a String, String> {
    rest.next().ok_or_else(|| format!("{flag} needs a value"))
}

/// Parses the arguments after `bench`. Everything after `--` goes to `cargo bench`.
pub fn parse_options(extra: &[String]) -> Result<Options, String> {
    let mut options = Options {
        bins: Vec::new(),
        presets: Vec::new(),
        runs: DEFAULT_RUNS,
        criterion: false,
        scale: Scale::FULL,
        rg: String::from("rg"),
        filter: None,
        passthrough: Vec::new(),
    };
    let mut rest = extra.iter();
    while let Some(argument) = rest.next() {
        match argument.as_str() {
            "--bin" => options
                .bins
                .push(PathBuf::from(value_of("--bin", &mut rest)?)),
            "--preset" => {
                let name = value_of("--preset", &mut rest)?;
                let preset =
                    Preset::parse(name).ok_or_else(|| format!("unknown preset `{name}`"))?;
                options.presets.push(preset);
            }
            "--runs" => options.runs = parse_count("--runs", value_of("--runs", &mut rest)?)?,
            "--scale" => {
                let divisor = parse_count("--scale", value_of("--scale", &mut rest)?)?;
                options.scale = Scale(u64::try_from(divisor).unwrap_or(1));
            }
            "--rg" => options.rg.clone_from(value_of("--rg", &mut rest)?),
            "--filter" => options.filter = Some(value_of("--filter", &mut rest)?.clone()),
            "--criterion" => options.criterion = true,
            "--" => {
                options.passthrough = rest.by_ref().cloned().collect();
            }
            other => return Err(format!("unknown bench option `{other}`")),
        }
    }
    if options.presets.is_empty() {
        options.presets = Preset::ALL.to_vec();
    }
    assert!(options.runs >= 1 && options.scale.0 >= 1);
    Ok(options)
}

fn parse_count(flag: &str, text: &str) -> Result<usize, String> {
    match text.parse::<usize>() {
        Ok(count) if count >= 1 => Ok(count),
        _ => Err(format!(
            "{flag} needs a whole number of at least 1, got `{text}`"
        )),
    }
}

/// What one tool did with one case.
#[derive(Debug)]
pub struct Captured {
    pub code: i32,
    pub stdout: Vec<u8>,
}

fn capture(binary: &Path, case: &Case, dir: &Path) -> Result<Captured, String> {
    let output = Command::new(binary)
        .args(&case.args)
        .current_dir(dir)
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .map_err(|error| format!("cannot run {}: {error}", binary.display()))?;
    let code = output.status.code().unwrap_or(-1);
    assert!(code != -1 || !output.status.success());
    Ok(Captured {
        code,
        stdout: output.stdout,
    })
}

/// Runs the case once with stdout on `/dev/null` and returns the wall time in milliseconds.
pub fn time_once(binary: &Path, case: &Case, dir: &Path) -> Result<f64, String> {
    let started = Instant::now();
    let status = Command::new(binary)
        .args(&case.args)
        .current_dir(dir)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map_err(|error| format!("cannot run {}: {error}", binary.display()))?;
    let elapsed = started.elapsed().as_secs_f64() * 1000.0;
    if status.code().is_none_or(|code| code > 1) {
        return Err(format!("{} failed with {status}", binary.display()));
    }
    Ok(elapsed)
}

/// Replaces the object after every `"elapsed":` or `"elapsed_total":` key with `{}`.
pub fn strip_elapsed(bytes: &[u8]) -> Vec<u8> {
    const KEYS: [&[u8]; 2] = [b"\"elapsed\":{", b"\"elapsed_total\":{"];
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        let rest = &bytes[index..];
        let Some(key) = KEYS.iter().find(|key| rest.starts_with(key)) else {
            out.push(bytes[index]);
            index += 1;
            continue;
        };
        out.extend_from_slice(&key[..key.len() - 1]);
        out.extend_from_slice(b"{}");
        index += rest
            .iter()
            .position(|&byte| byte == b'}')
            .map_or(rest.len(), |at| at + 1);
    }
    out
}

fn sorted_lines(bytes: &[u8]) -> Vec<&[u8]> {
    let mut lines: Vec<&[u8]> = bytes.split_inclusive(|&byte| byte == b'\n').collect();
    lines.sort_unstable();
    lines
}

/// Checks that `ours` matches `theirs` the way the case demands.
pub fn check_parity(case: &Case, ours: &Captured, theirs: &Captured) -> Result<(), String> {
    if ours.code != theirs.code {
        return Err(format!(
            "exit code {} but rg exits {}",
            ours.code, theirs.code
        ));
    }
    let json = case.args.iter().any(|argument| argument == "--json");
    let (left, right) = if json {
        (strip_elapsed(&ours.stdout), strip_elapsed(&theirs.stdout))
    } else {
        (ours.stdout.clone(), theirs.stdout.clone())
    };
    let same = match case.parity {
        Parity::Exact => left == right,
        Parity::SortedLines => sorted_lines(&left) == sorted_lines(&right),
    };
    if same {
        return Ok(());
    }
    Err(format!(
        "output differs: {} bytes but rg prints {}",
        left.len(),
        right.len()
    ))
}

/// Everything a run needs: the tools, the corpora, and the run count.
struct Context {
    rg: PathBuf,
    bins: Vec<PathBuf>,
    corpora: Vec<Corpus>,
    runs: usize,
}

impl Context {
    fn dir_of(&self, preset: Preset) -> Result<&Path, String> {
        let corpus = self.corpora.iter().find(|corpus| corpus.preset == preset);
        corpus
            .map(|corpus| corpus.dir.as_path())
            .ok_or_else(|| format!("no corpus for {}", preset.name()))
    }
}

fn measure_case(context: &Context, case: &Case) -> Result<Row, String> {
    let dir = context.dir_of(case.preset)?;
    let theirs = capture(&context.rg, case, dir)?;
    if theirs.code != 0 {
        return Err(format!(
            "rg exits {} (a benchmark case must match something)",
            theirs.code
        ));
    }
    assert!(!theirs.stdout.is_empty() || case.args.iter().any(|arg| arg == "-q"));
    for binary in &context.bins {
        check_parity(case, &capture(binary, case, dir)?, &theirs)?;
    }
    let mut tools: Vec<&Path> = vec![context.rg.as_path()];
    tools.extend(context.bins.iter().map(PathBuf::as_path));
    let mut samples: Vec<Vec<f64>> = vec![Vec::new(); tools.len()];
    for tool in &tools {
        time_once(tool, case, dir)?;
    }
    for _ in 0..context.runs {
        for (slot, tool) in tools.iter().enumerate() {
            samples[slot].push(time_once(tool, case, dir)?);
        }
    }
    let mut timings = samples.iter().map(|runs| Timing::from_samples(runs));
    let rg = timings.next().ok_or("no rg timing")?;
    Ok(Row {
        name: case.name.clone(),
        rg,
        bins: timings.collect(),
        output_bytes: theirs.stdout.len(),
        summary: false,
    })
}

/// Adds a row that sums every row of `preset`, so one number tracks the whole group.
fn aggregate(rows: &[Row], preset: Preset) -> Option<Row> {
    let prefix = format!("{} ", preset.name());
    let group: Vec<&Row> = rows
        .iter()
        .filter(|row| row.name.starts_with(&prefix))
        .collect();
    let first = group.first()?;
    let sum = |pick: &dyn Fn(&Row) -> Timing| {
        group
            .iter()
            .fold(Timing::default(), |total, row| total.plus(pick(row)))
    };
    let bins = (0..first.bins.len())
        .map(|slot| sum(&|row| row.bins[slot]))
        .collect();
    Some(Row {
        name: format!("{} TOTAL ({} cases)", preset.name(), group.len()),
        rg: sum(&|row| row.rg),
        bins,
        output_bytes: group.iter().map(|row| row.output_bytes).sum(),
        summary: true,
    })
}

fn tool_version(rg: &str, root: &Path) -> Result<(), String> {
    let output = capture_command(root, rg, &["--version"])?;
    check_version_output(&output).map_err(|error| format!("{rg} is not the pinned rg: {error}"))
}

fn resolve(root: &Path, path: &Path) -> Result<PathBuf, String> {
    let joined = root.join(path);
    joined
        .canonicalize()
        .map_err(|error| format!("{}: {error}", joined.display()))
}

fn resolve_rg(root: &Path, name: &str) -> Result<PathBuf, String> {
    if !name.contains('/') {
        let found = capture_command(root, "which", &[name])?;
        return Ok(PathBuf::from(found.trim()));
    }
    resolve(root, Path::new(name))
}

fn build_context(root: &Path, options: &Options) -> Result<Context, String> {
    tool_version(&options.rg, root)?;
    let mut bins = options.bins.clone();
    if bins.is_empty() {
        run_command(root, "cargo", &["build", "--release", "-p", "neog"])?;
        bins.push(PathBuf::from("target/release/neog"));
    }
    let bins = bins
        .iter()
        .map(|bin| resolve(root, bin))
        .collect::<Result<Vec<_>, _>>()?;
    let mut corpora = Vec::new();
    for preset in &options.presets {
        corpora.push(corpus::ensure(root, *preset, options.scale)?);
    }
    Ok(Context {
        rg: resolve_rg(root, &options.rg)?,
        bins,
        corpora,
        runs: options.runs,
    })
}

fn run_suite(context: &Context, options: &Options) -> Result<(), String> {
    let mut rows = Vec::new();
    let mut failures = Vec::new();
    for case in suite(&options.presets) {
        if options
            .filter
            .as_ref()
            .is_some_and(|filter| !case.name.contains(filter))
        {
            continue;
        }
        match measure_case(context, &case) {
            Ok(row) => {
                println!("bench: ok   {}", case.name);
                rows.push(row);
            }
            Err(error) => {
                println!("bench: FAIL {}: {error}", case.name);
                failures.push(format!("{}: {error}", case.name));
            }
        }
    }
    for preset in &options.presets {
        rows.extend(aggregate(&rows, *preset).filter(|_| options.filter.is_none()));
    }
    let labels: Vec<String> = context
        .bins
        .iter()
        .map(|bin| {
            bin.file_name()
                .map_or_else(String::new, |n| n.to_string_lossy().into_owned())
        })
        .collect();
    println!("\n{}", render_table(&labels, &rows));
    if failures.is_empty() {
        Ok(())
    } else {
        Err(format!(
            "{} case(s) failed parity:\n{}",
            failures.len(),
            failures.join("\n")
        ))
    }
}

/// The `bench` command.
pub fn run(root: &Path, extra: &[String]) -> Result<(), String> {
    let options = parse_options(extra)?;
    if options.criterion {
        let mut args = vec!["bench", "-p", "neog_bench"];
        args.extend(options.passthrough.iter().map(String::as_str));
        return run_command(root, "cargo", &args);
    }
    let context = build_context(root, &options)?;
    println!(
        "bench: {} runs after 1 warmup, rg {}, binaries {:?}",
        options.runs,
        context.rg.display(),
        context.bins
    );
    run_suite(&context, &options)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(parts: &[&str]) -> Vec<String> {
        parts.iter().map(|&part| String::from(part)).collect()
    }

    fn captured(code: i32, text: &str) -> Captured {
        Captured {
            code,
            stdout: text.as_bytes().to_vec(),
        }
    }

    fn case_with(parity: Parity, flags: &[&str]) -> Case {
        Case {
            name: String::from("t"),
            preset: Preset::DenseMatch,
            args: args(flags),
            parity,
        }
    }

    #[test]
    fn options_default_to_every_preset_and_five_runs() {
        let options = parse_options(&[]).unwrap();
        assert_eq!(options.presets, Preset::ALL.to_vec());
        assert_eq!(options.runs, 5);
        assert!(options.bins.is_empty() && !options.criterion);
    }

    #[test]
    fn options_parse_every_flag() {
        let given = args(&[
            "--bin",
            "a",
            "--bin",
            "b",
            "--preset",
            "tiny-tree",
            "--runs",
            "9",
            "--scale",
            "50",
            "--rg",
            "/x/rg",
            "--filter",
            "-n",
            "--criterion",
            "--",
            "--quick",
        ]);
        let options = parse_options(&given).unwrap();
        assert_eq!(options.bins, [PathBuf::from("a"), PathBuf::from("b")]);
        assert_eq!(options.presets, [Preset::TinyTree]);
        assert_eq!((options.runs, options.scale), (9, Scale(50)));
        assert_eq!(options.filter.as_deref(), Some("-n"));
        assert!(options.criterion);
        assert_eq!(options.passthrough, ["--quick"]);
    }

    #[test]
    fn bad_options_are_named() {
        for bad in [
            &["--runs", "0"][..],
            &["--runs"],
            &["--preset", "x"],
            &["--nope"],
        ] {
            assert!(parse_options(&args(bad)).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn parity_checks_exit_code_and_bytes() {
        let exact = case_with(Parity::Exact, &["-c"]);
        assert!(check_parity(&exact, &captured(0, "a\nb\n"), &captured(0, "a\nb\n")).is_ok());
        assert!(check_parity(&exact, &captured(0, "a\nb\n"), &captured(0, "b\na\n")).is_err());
        assert!(check_parity(&exact, &captured(1, ""), &captured(0, "")).is_err());
        let sorted = case_with(Parity::SortedLines, &[]);
        assert!(check_parity(&sorted, &captured(0, "a\nb\n"), &captured(0, "b\na\n")).is_ok());
        assert!(check_parity(&sorted, &captured(0, "a\n"), &captured(0, "b\n")).is_err());
    }

    #[test]
    fn json_parity_ignores_elapsed_times_only() {
        let json = case_with(Parity::Exact, &["--json"]);
        let ours = captured(
            0,
            "{\"elapsed\":{\"secs\":0,\"nanos\":5,\"human\":\"0.1s\"},\"n\":1}\n",
        );
        let theirs = captured(
            0,
            "{\"elapsed\":{\"secs\":0,\"nanos\":9,\"human\":\"0.2s\"},\"n\":1}\n",
        );
        assert!(check_parity(&json, &ours, &theirs).is_ok());
        let other = captured(
            0,
            "{\"elapsed\":{\"secs\":0,\"nanos\":9,\"human\":\"0.2s\"},\"n\":2}\n",
        );
        assert!(check_parity(&json, &ours, &other).is_err());
        let total = strip_elapsed(b"x\"elapsed_total\":{\"secs\":1}y");
        assert_eq!(total, b"x\"elapsed_total\":{}y");
    }

    #[test]
    fn times_a_real_process_and_rejects_failures() {
        let case = case_with(Parity::Exact, &[]);
        let here = Path::new(".");
        assert!(time_once(Path::new("/bin/true"), &case, here).unwrap() >= 0.0);
        assert!(
            time_once(Path::new("/bin/false"), &case, here).is_ok(),
            "exit 1 is no match"
        );
        assert!(time_once(Path::new("/no/such/tool"), &case, here).is_err());
        let echoed = capture(
            Path::new("/bin/echo"),
            &case_with(Parity::Exact, &["hi"]),
            here,
        );
        assert_eq!(echoed.unwrap().stdout, b"hi\n");
    }
}
