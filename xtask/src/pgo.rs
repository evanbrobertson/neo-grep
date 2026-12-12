//! `cargo xtask build-pgo`: a two-stage profile-guided release build, then optional BOLT.
//!
//! Stage 1 builds `neog` with `-Cprofile-generate` into `target/pgo-gen` and runs it over the
//! benchmark suite and the single-thread cases of `cases::single_thread`, so every hot path
//! writes counters. `llvm-profdata` merges them. Stage 2
//! rebuilds with `-Cprofile-use` into `target/pgo-release` and copies the binary to
//! `target/release/neog-pgo`. `bolt` then optionally reorders that binary after link time.
//! `--features` builds a feature variant (`neog-uring-pgo` for `io-uring`) the same way.
//!
//! Both builds pass `--target <host>`, so the flags reach only `neog` and its libraries and
//! never the build scripts, which would otherwise write counters of their own.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Instant;

use crate::bolt;
use crate::cases::{single_thread, suite};
use crate::corpus::{self, Corpus, Preset, Scale};
use crate::runner::capture_command;

/// Options of `cargo xtask build-pgo`.
#[derive(Debug, PartialEq, Eq)]
pub struct Options {
    /// Divides the training corpora. 1 trains on the full presets.
    pub scale: Scale,
    pub bolt: bool,
    /// Cargo features of `neog`, passed to both builds as `--features`.
    pub features: Option<String>,
    /// File name of the binary in `target/release`.
    pub name: String,
}

/// The binary name of a plain PGO build.
const DEFAULT_NAME: &str = "neog-pgo";

/// The binary name of a PGO build with the `io-uring` feature.
const URING_NAME: &str = "neog-uring-pgo";

pub fn parse_options(extra: &[String]) -> Result<Options, String> {
    let mut options = Options {
        scale: Scale::FULL,
        bolt: true,
        features: None,
        name: String::from(DEFAULT_NAME),
    };
    let mut named = false;
    let mut rest = extra.iter();
    while let Some(argument) = rest.next() {
        match argument.as_str() {
            "--no-bolt" => options.bolt = false,
            "--scale" => {
                let text = rest.next().ok_or("--scale needs a value")?;
                match text.parse::<u64>() {
                    Ok(divisor) if divisor >= 1 => options.scale = Scale(divisor),
                    _ => return Err(format!("--scale needs a whole number, got `{text}`")),
                }
            }
            "--features" => {
                let list = rest.next().ok_or("--features needs a value")?;
                if list.is_empty() {
                    return Err(String::from("--features needs a non-empty list"));
                }
                options.features = Some(list.clone());
            }
            "--name" => {
                let name = rest.next().ok_or("--name needs a value")?;
                if name.is_empty() || name.contains('/') {
                    return Err(format!("--name needs a plain file name, got `{name}`"));
                }
                options.name.clone_from(name);
                named = true;
            }
            other => return Err(format!("unknown build-pgo option `{other}`")),
        }
    }
    if let (Some(list), false) = (&options.features, named) {
        // A feature build must not overwrite `neog-pgo`.
        if list.split(',').any(|feature| feature.ends_with("io-uring")) {
            options.name = String::from(URING_NAME);
        } else {
            return Err(String::from("--features needs --name for the binary"));
        }
    }
    Ok(options)
}

/// The host triple, from `rustc -vV`.
fn host_triple(root: &Path) -> Result<String, String> {
    let version = capture_command(root, "rustc", &["-vV"])?;
    let host = version.lines().find_map(|line| line.strip_prefix("host: "));
    host.map(str::to_owned)
        .ok_or_else(|| String::from("`rustc -vV` names no host"))
}

/// `llvm-profdata` of the active toolchain (the `llvm-tools` component) when installed,
/// otherwise the one on `PATH`.
fn find_profdata(root: &Path, host: &str) -> Result<PathBuf, String> {
    let sysroot = capture_command(root, "rustc", &["--print", "sysroot"])?;
    let bundled = Path::new(sysroot.trim())
        .join("lib/rustlib")
        .join(host)
        .join("bin/llvm-profdata");
    if bundled.is_file() {
        return Ok(bundled);
    }
    capture_command(root, "llvm-profdata", &["--version"]).map_err(|_| {
        String::from(
            "llvm-profdata is missing: run `rustup component add llvm-tools` or install LLVM",
        )
    })?;
    Ok(PathBuf::from("llvm-profdata"))
}

/// The major version in the first `LLVM version X.Y.Z` or `LLVM version: X.Y.Z` of `text`.
fn llvm_major(text: &str) -> Option<u32> {
    let after = text.split("LLVM version").nth(1)?;
    let number = after.trim_start_matches([':', ' ']);
    number.split('.').next()?.trim().parse().ok()
}

/// A raw profile written by one LLVM major cannot be merged by another, so the tool and the
/// compiler must agree.
fn check_llvm_match(root: &Path, profdata: &Path) -> Result<(), String> {
    let compiler = capture_command(root, "rustc", &["-vV"])?;
    let tool = capture_command(root, &profdata.to_string_lossy(), &["--version"])?;
    let (compiler_major, tool_major) = (llvm_major(&compiler), llvm_major(&tool));
    if compiler_major.is_none() || compiler_major != tool_major {
        return Err(format!(
            "rustc uses LLVM {compiler_major:?} but {} is LLVM {tool_major:?}; use a matching \
             toolchain (`cargo +1.100.0 xtask build-pgo`) or `rustup component add llvm-tools`",
            profdata.display()
        ));
    }
    Ok(())
}

/// What one `build_neog` call builds.
pub struct Build<'a> {
    pub target_dir: &'a Path,
    pub rustflags: &'a str,
    pub features: Option<&'a str>,
    pub env: &'a [(&'a str, &'a str)],
}

/// Builds `neog` in release mode as `build` says, and returns the binary.
pub fn build_neog(root: &Path, build: &Build<'_>) -> Result<PathBuf, String> {
    let Build {
        target_dir,
        rustflags,
        features,
        env: extra_env,
    } = *build;
    let host = host_triple(root)?;
    let mut command = Command::new("cargo");
    command
        .args(["build", "--release", "-p", "neog", "--target", &host])
        .args(features.map_or_else(Vec::new, |list| vec!["--features", list]))
        .arg("--target-dir")
        .arg(target_dir)
        .current_dir(root)
        .env("RUSTFLAGS", rustflags)
        .env_remove("CARGO_ENCODED_RUSTFLAGS");
    for (name, value) in extra_env {
        command.env(name, value);
    }
    let extra = features.map_or_else(String::new, |list| format!(" --features {list}"));
    println!("+ RUSTFLAGS='{rustflags}' cargo build --release -p neog --target {host}{extra}");
    let status = command
        .status()
        .map_err(|error| format!("cannot run cargo: {error}"))?;
    if !status.success() {
        return Err(format!("cargo build failed with {status}"));
    }
    let binary = target_dir.join(&host).join("release").join("neog");
    assert!(binary.is_file(), "a successful build leaves the binary");
    Ok(binary)
}

/// Removes the files in `dir` that end in `extension`, one by name.
fn remove_files(dir: &Path, extension: &str) -> Result<(), String> {
    fs::create_dir_all(dir).map_err(|error| format!("{}: {error}", dir.display()))?;
    let listing = fs::read_dir(dir).map_err(|error| format!("{}: {error}", dir.display()))?;
    for entry in listing {
        let path = entry.map_err(|error| error.to_string())?.path();
        if path.extension().is_some_and(|found| found == extension) {
            fs::remove_file(&path).map_err(|error| format!("{}: {error}", path.display()))?;
        }
    }
    Ok(())
}

/// Runs `binary` once over every suite case and every single-thread case, stdout discarded.
/// Returns the number of runs.
///
/// A file searched with `-j 1` never takes the chunked path, so the suite alone leaves the
/// sequential loops with little of the profile.
pub fn train(binary: &Path, corpora: &[Corpus], env: &[(&str, &str)]) -> Result<usize, String> {
    let presets: Vec<Preset> = corpora.iter().map(|corpus| corpus.preset).collect();
    let mut cases = suite(&presets);
    assert!(!cases.is_empty());
    cases.extend(single_thread(&presets));
    let started = Instant::now();
    for case in &cases {
        let corpus = corpora.iter().find(|corpus| corpus.preset == case.preset);
        let dir = corpus
            .map(|corpus| corpus.dir.as_path())
            .ok_or("missing corpus")?;
        let mut command = Command::new(binary);
        command
            .args(&case.args)
            .current_dir(dir)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        for (name, value) in env {
            command.env(name, value);
        }
        let status = command
            .status()
            .map_err(|error| format!("{}: {error}", case.name))?;
        if status.code().is_none_or(|code| code > 1) {
            return Err(format!("training run `{}` failed with {status}", case.name));
        }
    }
    println!(
        "pgo: trained on {} runs in {:.1}s",
        cases.len(),
        started.elapsed().as_secs_f64()
    );
    Ok(cases.len())
}

fn merge_profiles(root: &Path, profdata: &Path, directory: &Path) -> Result<PathBuf, String> {
    let merged = directory.join("merged.profdata");
    let status = Command::new(profdata)
        .args(["merge", "-o"])
        .arg(&merged)
        .arg(directory)
        .current_dir(root)
        .status()
        .map_err(|error| format!("cannot run llvm-profdata: {error}"))?;
    if !status.success() || !merged.is_file() {
        return Err(format!("llvm-profdata merge failed with {status}"));
    }
    println!("pgo: merged profiles into {}", merged.display());
    Ok(merged)
}

fn ensure_all(root: &Path, scale: Scale) -> Result<Vec<Corpus>, String> {
    Preset::ALL
        .iter()
        .map(|preset| corpus::ensure(root, *preset, scale))
        .collect()
}

/// The `build-pgo` command.
pub fn run(root: &Path, extra: &[String]) -> Result<(), String> {
    let options = parse_options(extra)?;
    let host = host_triple(root)?;
    let profdata = find_profdata(root, &host)?;
    check_llvm_match(root, &profdata)?;
    println!("pgo: llvm-profdata {}", profdata.display());
    // BOLT writes `neog-bolt`, which a feature build would overwrite.
    let use_bolt = options.bolt && options.features.is_none() && bolt::available(root);
    let profiles = root.join("target/pgo-profiles");
    remove_files(&profiles, "profraw")?;
    remove_files(&profiles, "profdata")?;
    let generate = format!("-Cprofile-generate={}", profiles.display());
    let features = options.features.as_deref();
    let gen_dir = root.join("target/pgo-gen");
    let instrumented = build_neog(
        root,
        &Build {
            target_dir: &gen_dir,
            rustflags: &generate,
            features,
            env: &[],
        },
    )?;
    let corpora = ensure_all(root, options.scale)?;
    train(&instrumented, &corpora, &[])?;
    let merged = merge_profiles(root, &profdata, &profiles)?;
    let binary = build_pgo_release(root, &merged, features, use_bolt)?;
    let released = root.join("target/release");
    fs::create_dir_all(&released).map_err(|error| error.to_string())?;
    let destination = released.join(&options.name);
    fs::copy(&binary, &destination)
        .map_err(|error| format!("copy to {}: {error}", options.name))?;
    println!("pgo: wrote {}", destination.display());
    if use_bolt {
        bolt::optimize(root, &destination, &corpora);
    } else {
        println!(
            "pgo: no BOLT (llvm-bolt missing, --no-bolt, or --features): keeping the PGO binary"
        );
    }
    Ok(())
}

/// Stage 2. BOLT needs relocations and symbols in the input, so it changes two flags.
fn build_pgo_release(
    root: &Path,
    merged: &Path,
    features: Option<&str>,
    for_bolt: bool,
) -> Result<PathBuf, String> {
    let mut flags = format!(
        "-Cprofile-use={} -Cllvm-args=-pgo-warn-missing-function",
        merged.display()
    );
    let mut env: Vec<(&str, &str)> = Vec::new();
    if for_bolt {
        flags.push_str(" -Clink-arg=-Wl,--emit-relocs");
        env.push(("CARGO_PROFILE_RELEASE_STRIP", "none"));
    }
    let release_dir = root.join("target/pgo-release");
    build_neog(
        root,
        &Build {
            target_dir: &release_dir,
            rustflags: &flags,
            features,
            env: &env,
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(parts: &[&str]) -> Vec<String> {
        parts.iter().map(|&part| String::from(part)).collect()
    }

    #[test]
    fn options_default_to_full_training_with_bolt() {
        let options = parse_options(&[]).unwrap();
        assert_eq!(
            options,
            Options {
                scale: Scale::FULL,
                bolt: true,
                features: None,
                name: String::from("neog-pgo"),
            }
        );
        let quick = parse_options(&args(&["--scale", "20", "--no-bolt"])).unwrap();
        assert_eq!(
            quick,
            Options {
                scale: Scale(20),
                bolt: false,
                features: None,
                name: String::from("neog-pgo"),
            }
        );
    }

    #[test]
    fn a_feature_build_gets_its_own_binary_name() {
        let uring = parse_options(&args(&["--features", "neog/io-uring,neog_walk/io-uring"]));
        let uring = uring.unwrap();
        assert_eq!(uring.name, "neog-uring-pgo");
        assert_eq!(
            uring.features.as_deref(),
            Some("neog/io-uring,neog_walk/io-uring")
        );
        let named = parse_options(&args(&["--features", "other", "--name", "neog-other"]));
        assert_eq!(named.unwrap().name, "neog-other");
        assert!(parse_options(&args(&["--features", "other"])).is_err());
        assert!(parse_options(&args(&["--name", "a/b"])).is_err());
        assert!(parse_options(&args(&["--features", ""])).is_err());
    }

    #[test]
    fn bad_options_are_rejected() {
        for bad in [
            &["--scale"][..],
            &["--scale", "0"],
            &["--scale", "x"],
            &["--features"],
            &["--name"],
            &["--fast"],
        ] {
            assert!(parse_options(&args(bad)).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn the_host_triple_and_profdata_are_found_or_named() {
        let root = Path::new(".");
        let host = host_triple(root).unwrap();
        assert!(host.contains('-'), "{host}");
        match find_profdata(root, &host) {
            Ok(path) => assert!(path.to_string_lossy().contains("llvm-profdata")),
            Err(message) => assert!(message.contains("llvm-profdata is missing")),
        }
    }

    #[test]
    fn llvm_majors_are_read_from_both_tools() {
        assert_eq!(
            llvm_major("release: 1.100.0\nLLVM version: 23.1.5\n"),
            Some(23)
        );
        assert_eq!(
            llvm_major("LLVM (http://llvm.org/):\n  LLVM version 22.1.2\n"),
            Some(22)
        );
        assert_eq!(llvm_major("no such line"), None);
    }

    #[test]
    fn remove_files_deletes_only_the_named_extension() {
        let dir = std::env::temp_dir().join(format!("xtask_pgo_{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("a.profraw"), "x").unwrap();
        fs::write(dir.join("keep.txt"), "x").unwrap();
        remove_files(&dir, "profraw").unwrap();
        assert!(!dir.join("a.profraw").exists() && dir.join("keep.txt").exists());
        fs::remove_file(dir.join("keep.txt")).unwrap();
        fs::remove_dir(&dir).unwrap();
    }

    #[test]
    fn training_fails_on_a_bad_exit_code() {
        let dir = std::env::temp_dir();
        let corpora = [Corpus {
            preset: Preset::DenseMatch,
            dir,
        }];
        assert!(
            train(Path::new("/bin/false"), &corpora, &[]).is_ok(),
            "exit 1 is no match"
        );
        assert!(train(Path::new("/no/such/binary"), &corpora, &[]).is_err());
    }
}
