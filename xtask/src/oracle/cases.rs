//! A differential case: one command line, its environment, and how its output is judged.

mod binary;
mod context;
mod errors;
mod filtering;
mod fuzz;
mod output;
mod parallel_cases;
mod patterns;
mod regressions;
mod split;

use crate::oracle::parallel::Shape;

/// How a case is run and compared.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// Byte-for-byte stdout, stderr (binary name normalized), and exit code.
    Exact,
    /// Like `Exact`, but stdout is a pseudo-terminal and carries stderr too.
    Pty,
    /// `neog -j 4` against `rg -j 1`: equal sets of per-file blocks, none interleaved.
    Parallel(Shape),
    /// Both binaries run with a stdout that closes after one line; exit codes must match.
    ClosedStdout,
}

/// Something a case needs from the machine; a case is skipped when it is missing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Need {
    Tool(&'static str),
    LockedFiles,
    ProcVersion,
    Pty,
}

/// One differential case.
#[derive(Debug, Clone)]
pub struct Case {
    pub name: String,
    pub args: Vec<String>,
    pub env: Vec<(String, String)>,
    pub stdin: Option<Vec<u8>>,
    /// The directory, relative to the fixture root, the command runs in.
    pub cwd: &'static str,
    pub kind: Kind,
    /// Passes `--no-mmap` to both binaries (`SPEC` 1.3: mid-file NUL boundaries).
    pub no_mmap: bool,
    /// Runs the parallel side with `RIPGREP_THREADS=4` instead of `-j 4`.
    pub threads_from_env: bool,
    /// Runs with the binary's default thread count. Other deterministic cases get `-j 1`,
    /// because `rg` searches several explicit paths in parallel and in no fixed order.
    pub default_threads: bool,
    pub needs: Vec<Need>,
}

impl Case {
    /// A case named after its group and arguments. `@ROOT@` in arguments and environment
    /// values stands for the fixture root.
    pub fn new(group: &str, args: &[&str]) -> Self {
        assert!(!group.is_empty());
        Self {
            name: format!("{group}: {}", args.join(" ")),
            args: args.iter().map(|argument| (*argument).to_owned()).collect(),
            env: Vec::new(),
            stdin: None,
            cwd: "",
            kind: Kind::Exact,
            no_mmap: false,
            threads_from_env: false,
            default_threads: false,
            needs: Vec::new(),
        }
    }

    pub fn env(mut self, key: &str, value: &str) -> Self {
        self.name.extend([" [", key, "=", value, "]"]);
        self.env.push((key.to_owned(), value.to_owned()));
        self
    }

    pub fn stdin(mut self, bytes: &[u8]) -> Self {
        let length = bytes.len().to_string();
        self.name.extend([" <stdin ", length.as_str(), " bytes>"]);
        self.stdin = Some(bytes.to_vec());
        self
    }

    pub fn cwd(mut self, directory: &'static str) -> Self {
        self.name.extend([" (in ", directory, ")"]);
        self.cwd = directory;
        self
    }

    pub fn pty(mut self) -> Self {
        self.name.push_str(" [pty]");
        self.kind = Kind::Pty;
        self.needs.push(Need::Pty);
        self
    }

    pub fn parallel(mut self, shape: Shape) -> Self {
        self.name.push_str(" [-j 4]");
        self.kind = Kind::Parallel(shape);
        self
    }

    pub fn threads_env(mut self) -> Self {
        self.name.push_str(" [RIPGREP_THREADS=4]");
        self.threads_from_env = true;
        self
    }

    pub fn closed_stdout(mut self) -> Self {
        self.name.push_str(" [stdout closed after 1 line]");
        self.kind = Kind::ClosedStdout;
        self
    }

    pub fn default_threads(mut self) -> Self {
        self.default_threads = true;
        self
    }

    pub fn no_mmap(mut self) -> Self {
        self.name.push_str(" [--no-mmap]");
        self.no_mmap = true;
        self
    }

    pub fn need(mut self, need: Need) -> Self {
        self.needs.push(need);
        self
    }
}

/// One case per argument list, all in the same group.
pub fn batch(group: &str, table: &[&[&str]]) -> Vec<Case> {
    table.iter().map(|args| Case::new(group, args)).collect()
}

/// Single-file and stdin searches that keep the default thread count.
fn default_thread_cases() -> Vec<Case> {
    let u = "enc/utf8.txt";
    let tables: [(&str, &[&[&str]]); 6] = [
        (
            "single",
            &[
                &["foo", u],
                &["-n", "--column", "foo", u],
                &["-o", "foo", u],
            ],
        ),
        (
            "single",
            &[&["-c", "foo", u], &["-l", "foo", u], &["-q", "foo", u]],
        ),
        (
            "single",
            &[
                &["--json", "foo", u],
                &["--stats", "foo", u],
                &["-v", "foo", u],
            ],
        ),
        (
            "single",
            &[
                &["-A", "1", "-n", "match", "ctx/ctx.txt"],
                &["-m", "1", "foo", u],
            ],
        ),
        (
            "single",
            &[&["-U", "foo\\nbar", "enc/multiline.txt"], &["-w", "foo", u]],
        ),
        (
            "single",
            &[&["--color=always", "-n", "foo", u], &["-i", "-F", "FOO", u]],
        ),
    ];
    let mut cases = Vec::new();
    for (group, table) in tables {
        cases.extend(batch(group, table).into_iter().map(Case::default_threads));
    }
    cases.push(
        Case::new("single", &["foo"])
            .stdin(b"foo\nbar\n")
            .default_threads(),
    );
    cases.push(
        Case::new("single", &["--json", "foo"])
            .stdin(b"foo\n")
            .default_threads(),
    );
    cases.push(
        Case::new("single", &["-n", "-o", "o+", "-"])
            .stdin(b"foo\n")
            .default_threads(),
    );
    cases.push(Case::new("single", &["foo", "enc/missing.txt"]).default_threads());
    cases
}

/// Every case, in the order they run.
pub fn all() -> Vec<Case> {
    let mut cases = default_thread_cases();
    cases.extend(output::cases());
    cases.extend(context::cases());
    cases.extend(patterns::cases());
    cases.extend(binary::cases());
    cases.extend(filtering::cases());
    cases.extend(errors::cases());
    cases.extend(parallel_cases::cases());
    cases.extend(regressions::cases());
    cases.extend(split::cases());
    cases.extend(fuzz::cases());
    assert!(!cases.is_empty());
    cases
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_suite_is_large_and_every_name_is_unique() {
        let cases = all();
        assert!(cases.len() >= 120, "{} cases", cases.len());
        let mut names: Vec<&str> = cases.iter().map(|case| case.name.as_str()).collect();
        names.sort_unstable();
        let total = names.len();
        names.dedup();
        assert_eq!(names.len(), total, "duplicate case names");
    }

    #[test]
    fn builders_record_their_changes_in_the_name() {
        let case = Case::new("g", &["-n", "x"])
            .env("K", "V")
            .stdin(b"ab")
            .pty();
        assert_eq!(case.name, "g: -n x [K=V] <stdin 2 bytes> [pty]");
        assert_eq!(case.kind, Kind::Pty);
        assert_eq!(case.needs, [Need::Pty]);
        assert_eq!(case.env, [(String::from("K"), String::from("V"))]);
    }

    #[test]
    fn every_case_covers_each_kind_of_run() {
        let cases = all();
        for kind in [Kind::Exact, Kind::Pty, Kind::ClosedStdout] {
            assert!(cases.iter().any(|case| case.kind == kind), "{kind:?}");
        }
        assert!(
            cases
                .iter()
                .any(|case| matches!(case.kind, Kind::Parallel(_)))
        );
    }
}
