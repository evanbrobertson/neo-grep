//! The text of `-h`, `--help`, and `--version`.

pub const SHORT: &str = concat!(
    "neog ",
    env!("CARGO_PKG_VERSION"),
    " (rg 16.0.0 compatible)\n",
    "
USAGE:
    neog [OPTIONS] PATTERN [PATH ...]
    neog [OPTIONS] -e PATTERN ... [PATH ...]
    neog [OPTIONS] -f PATTERNFILE ... [PATH ...]
    neog [OPTIONS] --files [PATH ...]
    neog [OPTIONS] --type-list
    command | neog [OPTIONS] PATTERN

Use --help for the full list of options.
"
);

pub const LONG: &str = concat!(
    "neog ",
    env!("CARGO_PKG_VERSION"),
    " (rg 16.0.0 compatible)\n",
    "
neog recursively searches the current directory for lines matching a regex pattern. It takes
the same flags as ripgrep 16.0.0 and behaves like it: it respects gitignore rules and skips
hidden files and binary files by default.

USAGE:
    neog [OPTIONS] PATTERN [PATH ...]
    neog [OPTIONS] -e PATTERN ... [PATH ...]
    neog [OPTIONS] -f PATTERNFILE ... [PATH ...]
    neog [OPTIONS] --files [PATH ...]
    neog [OPTIONS] --type-list
    command | neog [OPTIONS] PATTERN
    neog [OPTIONS] --help
    neog [OPTIONS] --version

INPUT OPTIONS:
    -e, --regexp=PATTERN      A pattern to search for.
    -f, --file=PATTERNFILE    Search for patterns from the given file.
    --in=FILE, --in0=FILE     Read the paths to search from a file (newline or NUL separated).
    --pre=COMMAND             Search the output of COMMAND for each path.
    --pre-glob=GLOB           Include or exclude files from the preprocessor.
    -z, --search-zip          Search in compressed files.

SEARCH OPTIONS:
    -s, -i, -S                Case sensitive, insensitive, or smart case matching.
    -w, -x                    Match whole words or whole lines.
    -F                        Treat the pattern as a literal string.
    -v                        Invert matching.
    -U                        Search across line terminators.
    -a, --binary              Search binary files as text, or search their text parts.
    -E, --encoding=ENC        Search files in the given text encoding.
    -m, --max-count=NUM       Stop after NUM matching lines per file.

FILTER OPTIONS:
    -g, --glob=GLOB           Include or exclude paths by glob.
    -t, -T, --type-add        Select, exclude, or define file types.
    -., --hidden              Search hidden files and directories.
    -u                        Reduce filtering: -u ignore files, -uu hidden, -uuu binary.
    -L, --follow              Follow symbolic links.
    -j, --threads=NUM         Set the number of worker threads.

OUTPUT OPTIONS:
    -n, -N                    Show or hide line numbers.
    -H, --no-filename         Show or hide file names.
    -c, --count               Print the number of matching lines per file.
    -l, --files-with-matches  Print only the paths with matches.
    -o, --only-matching       Print only the matched parts.
    -r, --replace=TEXT        Replace matches with TEXT.
    -A, -B, -C                Show lines after, before, or around each match.
    --json                    Print results as JSON Lines.
    --stats                   Print statistics about the search.
    -q, --quiet               Print nothing; the exit status says whether anything matched.

EXIT STATUS:
    0 when a match was found, 1 when none was, and 2 on an error.
"
);

pub fn version() -> String {
    concat!(
        "neog ",
        env!("CARGO_PKG_VERSION"),
        " (rg 16.0.0 compatible)\n\nfeatures:-pcre2\n"
    )
    .to_owned()
}

pub const PCRE2_UNAVAILABLE: &str = "PCRE2 is not available in this build of neog.\n";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn help_fits_in_a_terminal() {
        for text in [SHORT, LONG] {
            assert!(text.lines().all(|line| line.len() <= 100));
            assert!(text.starts_with(&format!("neog {} ", env!("CARGO_PKG_VERSION"))));
        }
    }

    #[test]
    fn version_names_the_rg_release() {
        let first = format!(
            "neog {} (rg 16.0.0 compatible)\n",
            env!("CARGO_PKG_VERSION")
        );
        assert!(version().starts_with(&first));
        assert!(PCRE2_UNAVAILABLE.ends_with('\n'));
    }
}
