//! The four benchmark corpus presets (SPEC 7.4), generated deterministically and cached under
//! `target/bench-corpus/`.
//!
//! A stamp file next to each preset records the generator version and the scale, so a re-run
//! reuses the corpus on disk and a generator change rebuilds it. Every byte comes from a fixed
//! seed, so two machines produce the same corpus.

use std::fs::{self, File};
use std::io::{BufWriter, Write};
use std::path::{Path, PathBuf};

use crate::corpus_text::{Rng, dense_line, filler_line, source_line};

/// Bump when a generator changes, so cached corpora rebuild.
const CORPUS_VERSION: u32 = 1;

const MIB: u64 = 1024 * 1024;

/// Bytes of the dense-match log, before scaling.
const DENSE_BYTES: u64 = 50 * MIB;

/// One in this many dense lines does not match, which keeps `-v` output small but nonempty.
const DENSE_MISS_PERIOD: u64 = 22;

/// Bytes of the huge-sparse file, before scaling.
const SPARSE_BYTES: u64 = 500 * MIB;

/// Bytes of the regex-stress file, before scaling.
const STRESS_BYTES: u64 = 20 * MIB;

/// Files in the tiny-tree, before scaling.
const TREE_FILES: u64 = 50_000;

/// Packages in the tiny-tree. Each holds one nested `.gitignore`.
pub const TREE_PACKAGES: u64 = 50;

/// The rare literal planted in huge-sparse, lowercase so `-i` has work to do.
pub const SPARSE_NEEDLE: &str = "zq9x-rare-needle";

/// Matches planted in huge-sparse.
pub const SPARSE_MATCHES: u64 = 5;

/// The literal planted in one of every ten tiny-tree files, ignored ones included.
pub const TREE_NEEDLE: &str = "NEO_TREE_HIT";

/// The four presets.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Preset {
    TinyTree,
    DenseMatch,
    HugeSparse,
    RegexStress,
}

impl Preset {
    pub const ALL: [Self; 4] = [
        Self::TinyTree,
        Self::DenseMatch,
        Self::HugeSparse,
        Self::RegexStress,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Self::TinyTree => "tiny-tree",
            Self::DenseMatch => "dense-match",
            Self::HugeSparse => "huge-sparse",
            Self::RegexStress => "regex-stress",
        }
    }

    pub fn parse(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|preset| preset.name() == name)
    }

    /// The file a single-file preset searches, relative to its directory.
    pub fn data_file(self) -> &'static str {
        match self {
            Self::TinyTree => ".",
            Self::DenseMatch => "dense.log",
            Self::HugeSparse => "sparse.txt",
            Self::RegexStress => "stress.txt",
        }
    }
}

/// Divides every preset size. 1 is the full corpus; tests and quick runs use larger values.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Scale(pub u64);

impl Scale {
    pub const FULL: Self = Self(1);

    fn apply(self, full: u64) -> u64 {
        assert!(self.0 >= 1);
        (full / self.0).max(1)
    }

    fn suffix(self) -> String {
        if self == Self::FULL {
            String::new()
        } else {
            format!("-div{}", self.0)
        }
    }
}

/// A generated corpus: the directory to run in.
#[derive(Debug, Clone)]
pub struct Corpus {
    pub preset: Preset,
    pub dir: PathBuf,
}

fn stamp_text(preset: Preset, scale: Scale) -> String {
    format!("{} v{CORPUS_VERSION} scale={}\n", preset.name(), scale.0)
}

/// Returns the preset's corpus, generating it when the stamp is missing or stale.
pub fn ensure(root: &Path, preset: Preset, scale: Scale) -> Result<Corpus, String> {
    let base = root.join("target").join("bench-corpus");
    let label = format!("{}{}", preset.name(), scale.suffix());
    let dir = base.join(&label);
    let stamp = base.join(format!("{label}.stamp"));
    let expected = stamp_text(preset, scale);
    let corpus = Corpus { preset, dir };
    // The stamp holds `expected` and then the summary of what was generated.
    if fs::read_to_string(&stamp).is_ok_and(|text| text.starts_with(&expected))
        && corpus.dir.is_dir()
    {
        return Ok(corpus);
    }
    println!(
        "corpus: generating {label} (cached under {})",
        base.display()
    );
    let wrap = |error: std::io::Error| format!("{label}: {error}");
    fs::create_dir_all(&base).map_err(wrap)?;
    if corpus.dir.exists() {
        fs::remove_dir_all(&corpus.dir).map_err(wrap)?;
    }
    fs::create_dir_all(&corpus.dir).map_err(wrap)?;
    let summary = generate(&corpus, scale).map_err(wrap)?;
    fs::write(&stamp, format!("{expected}{summary}\n")).map_err(wrap)?;
    println!("corpus: {label}: {summary}");
    Ok(corpus)
}

fn generate(corpus: &Corpus, scale: Scale) -> std::io::Result<String> {
    match corpus.preset {
        Preset::TinyTree => write_tree(&corpus.dir, scale),
        Preset::DenseMatch => write_dense(&corpus.dir.join("dense.log"), scale),
        Preset::HugeSparse => write_sparse(&corpus.dir.join("sparse.txt"), scale),
        Preset::RegexStress => write_stress(&corpus.dir.join("stress.txt"), scale),
    }
}

fn open_writer(path: &Path) -> std::io::Result<BufWriter<File>> {
    Ok(BufWriter::with_capacity(1 << 20, File::create(path)?))
}

/// ~50 MiB of structured log lines; about 21 of every 22 hold the token `ERROR`.
fn write_dense(path: &Path, scale: Scale) -> std::io::Result<String> {
    let target = scale.apply(DENSE_BYTES);
    let mut writer = open_writer(path)?;
    let mut rng = Rng::new(0xD3_5E);
    let (mut written, mut lines, mut matches) = (0_u64, 0_u64, 0_u64);
    let mut line = Vec::with_capacity(256);
    while written < target {
        let matching = lines % DENSE_MISS_PERIOD != DENSE_MISS_PERIOD - 1;
        line.clear();
        dense_line(&mut rng, lines, matching, &mut line);
        writer.write_all(&line)?;
        written += line.len() as u64;
        lines += 1;
        matches += u64::from(matching);
    }
    writer.flush()?;
    assert!(matches <= lines && matches > 0);
    Ok(format!(
        "{written} bytes, {lines} lines, {matches} matching lines of ERROR"
    ))
}

/// A block of filler text ending in a newline, about `bytes` long.
fn filler_block(rng: &mut Rng, bytes: usize) -> Vec<u8> {
    let mut block = Vec::with_capacity(bytes + 128);
    while block.len() < bytes {
        filler_line(rng, &mut block);
    }
    assert_eq!(block.last(), Some(&b'\n'));
    block
}

/// ~500 MiB of lowercase prose, in 1 MiB blocks drawn from a pool of distinct blocks, with
/// five lines that hold [`SPARSE_NEEDLE`].
fn write_sparse(path: &Path, scale: Scale) -> std::io::Result<String> {
    const POOL: usize = 16;
    let block_bytes = (MIB / scale.0).max(4096);
    let blocks = (scale.apply(SPARSE_BYTES) / block_bytes).max(SPARSE_MATCHES + 1);
    let block_bytes = usize::try_from(block_bytes).unwrap_or(4096);
    let mut rng = Rng::new(0x5A9E);
    let pool: Vec<Vec<u8>> = (0..POOL)
        .map(|_| filler_block(&mut rng, block_bytes))
        .collect();
    let mut writer = open_writer(path)?;
    let mut written = 0_u64;
    for index in 0..blocks {
        let block = &pool[usize::try_from(rng.below(POOL as u64)).unwrap_or(0)];
        writer.write_all(block)?;
        written += block.len() as u64;
        let planted =
            (1..=SPARSE_MATCHES).find(|step| index == blocks * step / (SPARSE_MATCHES + 1));
        if let Some(step) = planted {
            let text = format!("see the {SPARSE_NEEDLE} marker number {step} here\n");
            writer.write_all(text.as_bytes())?;
            written += text.len() as u64;
        }
    }
    writer.flush()?;
    Ok(format!(
        "{written} bytes, {SPARSE_MATCHES} planted matches of {SPARSE_NEEDLE}"
    ))
}

/// ~20 MiB of mixed source code and log lines for the 25 stress regexes.
fn write_stress(path: &Path, scale: Scale) -> std::io::Result<String> {
    let target = scale.apply(STRESS_BYTES);
    let mut writer = open_writer(path)?;
    let mut rng = Rng::new(0x57_2E55);
    let (mut written, mut lines) = (0_u64, 0_u64);
    let mut line = Vec::with_capacity(256);
    while written < target {
        line.clear();
        source_line(&mut rng, &mut line);
        writer.write_all(&line)?;
        written += line.len() as u64;
        lines += 1;
    }
    writer.flush()?;
    Ok(format!("{written} bytes, {lines} lines"))
}

/// How many files each group of one package holds, and how many directories they spread over.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Group {
    name: &'static str,
    dirs: u64,
    files: u64,
}

/// Splits `per_package` files into the groups of one package. The first four groups keep the
/// full-size proportions; the rest land in the package root.
fn package_groups(per_package: u64) -> [Group; 5] {
    assert!(per_package >= 5);
    let share = |part: u64| (per_package * part / 1000).max(1);
    let (src, docs, build, logs) = (share(512), share(120), share(240), share(100));
    let root = per_package.saturating_sub(src + docs + build + logs).max(1);
    let groups = [
        Group {
            name: "src",
            dirs: 32,
            files: src,
        },
        Group {
            name: "docs",
            dirs: 6,
            files: docs,
        },
        Group {
            name: "build",
            dirs: 4,
            files: build,
        },
        Group {
            name: "logs",
            dirs: 1,
            files: logs,
        },
        Group {
            name: ".",
            dirs: 1,
            files: root,
        },
    ];
    assert!(
        groups
            .iter()
            .all(|group| group.files >= 1 && group.dirs >= 1)
    );
    groups
}

/// The `.gitignore` of package `index`. Even packages use path rules, odd ones names only, so
/// both ignore fast paths run.
fn package_gitignore(index: u64) -> String {
    let mut rules = String::from("build/\n*.log\n!keep.log\n*.tmp\n");
    if index.is_multiple_of(2) {
        rules.push_str("/local_*.txt\ndocs/generated-*.md\n");
    } else {
        rules.push_str("*.bak\n");
    }
    rules
}

/// The file name for file `ordinal` of `group`. Extensions mix source, text, and ignored kinds.
fn file_name(group: &str, ordinal: u64) -> String {
    match group {
        "src" => match ordinal % 8 {
            0..=5 => format!("f{ordinal}.rs"),
            6 => format!("f{ordinal}.txt"),
            _ => format!("f{ordinal}.md"),
        },
        "docs" if ordinal % 4 == 3 => format!("generated-{ordinal}.md"),
        "docs" => format!("page{ordinal}.md"),
        "build" if ordinal.is_multiple_of(2) => format!("obj{ordinal}.o"),
        "build" => format!("out{ordinal}.txt"),
        "logs" if ordinal == 0 => String::from("keep.log"),
        "logs" => format!("run{ordinal}.log"),
        _ if ordinal < 8 => format!("local_{ordinal}.txt"),
        _ if ordinal < 18 => format!("scratch{ordinal}.tmp"),
        _ => format!("README{ordinal}.md"),
    }
}

struct TreeBuilder {
    rng: Rng,
    pool: Vec<u8>,
    file_index: u64,
    scratch: Vec<u8>,
}

impl TreeBuilder {
    /// Writes one file of 1–4 KiB cut from the text pool on line boundaries.
    fn write_file(&mut self, path: &Path) -> std::io::Result<()> {
        let size = 1024 + usize::try_from(self.rng.below(3 * 1024)).unwrap_or(0);
        let pool_len = self.pool.len();
        let mut start = usize::try_from(self.rng.below(pool_len as u64)).unwrap_or(0);
        start = self.pool[..start]
            .iter()
            .rposition(|&byte| byte == b'\n')
            .map_or(0, |at| at + 1);
        self.scratch.clear();
        while self.scratch.len() < size {
            let end = (start + size - self.scratch.len()).min(pool_len);
            self.scratch.extend_from_slice(&self.pool[start..end]);
            start = if end == pool_len { 0 } else { end };
        }
        let cut = self.scratch.iter().rposition(|&byte| byte == b'\n');
        self.scratch.truncate(cut.map_or(size, |at| at + 1));
        if self.file_index.is_multiple_of(10) {
            self.scratch
                .extend_from_slice(format!("// {TREE_NEEDLE} {}\n", self.file_index).as_bytes());
        }
        self.file_index += 1;
        assert!(!self.scratch.is_empty());
        fs::write(path, &self.scratch)
    }

    fn write_group(&mut self, package: &Path, group: Group) -> std::io::Result<()> {
        let dirs = group.dirs.min(group.files);
        for directory in 0..dirs {
            let path = match group.name {
                "." => package.to_path_buf(),
                "logs" => package.join("logs"),
                name => package.join(name).join(format!("d{directory}")),
            };
            fs::create_dir_all(&path)?;
            let mut ordinal = directory;
            while ordinal < group.files {
                self.write_file(&path.join(file_name(group.name, ordinal)))?;
                ordinal += dirs;
            }
        }
        Ok(())
    }
}

/// 50 packages with nested `.gitignore` files, 50,000 files of 1–4 KiB in all.
fn write_tree(dir: &Path, scale: Scale) -> std::io::Result<String> {
    let total = scale.apply(TREE_FILES).max(TREE_PACKAGES * 5);
    let per_package = total / TREE_PACKAGES;
    fs::create_dir_all(dir.join(".git"))?;
    fs::write(dir.join(".git").join("HEAD"), "ref: refs/heads/main\n")?;
    fs::write(dir.join(".gitignore"), "*.o\nnode_modules/\n")?;
    let mut pool_rng = Rng::new(0x7_EE);
    let mut pool = Vec::with_capacity(70_000);
    while pool.len() < 64 * 1024 {
        source_line(&mut pool_rng, &mut pool);
    }
    let mut builder = TreeBuilder {
        rng: Rng::new(0xB_01D),
        pool,
        file_index: 0,
        scratch: Vec::new(),
    };
    for package in 0..TREE_PACKAGES {
        let path = dir.join(format!("pkg{package:02}"));
        fs::create_dir_all(&path)?;
        fs::write(path.join(".gitignore"), package_gitignore(package))?;
        for group in package_groups(per_package) {
            builder.write_group(&path, group)?;
        }
    }
    assert_eq!(builder.file_index, per_package * TREE_PACKAGES);
    Ok(format!(
        "{} files in {TREE_PACKAGES} packages, {TREE_PACKAGES} nested .gitignore files",
        builder.file_index
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch_root(label: &str) -> PathBuf {
        let root =
            std::env::temp_dir().join(format!("xtask_corpus_{label}_{}", std::process::id()));
        fs::remove_dir_all(&root).ok();
        fs::create_dir_all(&root).unwrap();
        root
    }

    fn read_tree_files(dir: &Path, found: &mut Vec<PathBuf>) {
        for entry in fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                read_tree_files(&path, found);
            } else {
                found.push(path);
            }
        }
    }

    #[test]
    fn package_groups_add_up_at_every_scale() {
        for per_package in [5, 10, 100, 1000] {
            let groups = package_groups(per_package);
            let total: u64 = groups.iter().map(|group| group.files).sum();
            assert!(total >= per_package, "{per_package}");
        }
        let full: u64 = package_groups(1000).iter().map(|group| group.files).sum();
        assert_eq!(full, 1000);
    }

    #[test]
    fn corpora_are_deterministic_and_cached() {
        let root = scratch_root("determinism");
        let first = ensure(&root, Preset::DenseMatch, Scale(100)).unwrap();
        let bytes = fs::read(first.dir.join("dense.log")).unwrap();
        let again = ensure(&root, Preset::DenseMatch, Scale(100)).unwrap();
        assert_eq!(fs::read(again.dir.join("dense.log")).unwrap(), bytes);
        fs::remove_dir_all(root.join("target")).unwrap();
        let rebuilt = ensure(&root, Preset::DenseMatch, Scale(100)).unwrap();
        assert_eq!(fs::read(rebuilt.dir.join("dense.log")).unwrap(), bytes);
        let text = String::from_utf8(bytes).unwrap();
        let misses = text.lines().filter(|line| !line.contains("ERROR")).count();
        assert!(misses > 0 && misses * 15 < text.lines().count());
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn a_corpus_with_a_current_stamp_is_not_generated_again() {
        let root = scratch_root("current");
        let corpus = ensure(&root, Preset::DenseMatch, Scale(100)).unwrap();
        let data = corpus.dir.join("dense.log");
        fs::write(&data, "marker").unwrap();
        ensure(&root, Preset::DenseMatch, Scale(100)).unwrap();
        assert_eq!(fs::read(&data).unwrap(), b"marker");
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn stale_stamps_regenerate() {
        let root = scratch_root("stale");
        let corpus = ensure(&root, Preset::RegexStress, Scale(200)).unwrap();
        let data = corpus.dir.join("stress.txt");
        fs::write(&data, "tampered").unwrap();
        fs::write(
            root.join("target/bench-corpus/regex-stress-div200.stamp"),
            "old v0\n",
        )
        .unwrap();
        ensure(&root, Preset::RegexStress, Scale(200)).unwrap();
        assert_ne!(fs::read(&data).unwrap(), b"tampered");
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn sparse_holds_exactly_five_needles() {
        let root = scratch_root("sparse");
        let corpus = ensure(&root, Preset::HugeSparse, Scale(500)).unwrap();
        let text = fs::read_to_string(corpus.dir.join("sparse.txt")).unwrap();
        assert_eq!(text.matches(SPARSE_NEEDLE).count() as u64, SPARSE_MATCHES);
        assert_eq!(
            text.to_uppercase()
                .matches(&SPARSE_NEEDLE.to_uppercase())
                .count(),
            5
        );
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn tree_has_nested_ignores_and_hits() {
        let root = scratch_root("tree");
        let corpus = ensure(&root, Preset::TinyTree, Scale(100)).unwrap();
        let mut files = Vec::new();
        read_tree_files(&corpus.dir, &mut files);
        let ignores = files
            .iter()
            .filter(|path| path.ends_with(".gitignore"))
            .count();
        assert_eq!(ignores as u64, TREE_PACKAGES + 1);
        let data: Vec<_> = files
            .iter()
            .filter(|path| !path.to_string_lossy().contains("/.git"))
            .collect();
        assert!(data.len() as u64 >= TREE_PACKAGES * 5);
        let hits = data
            .iter()
            .filter(|path| fs::read_to_string(path).is_ok_and(|text| text.contains(TREE_NEEDLE)))
            .count();
        assert!(hits > 0 && hits < data.len());
        assert!(files.iter().any(|path| path.ends_with("keep.log")));
        fs::remove_dir_all(&root).unwrap();
    }
}
