//! The last flag wins, and implied flags give way to later ones.

use neog_common::{
    BinaryMode, BufferMode, CaseMode, ColorChoice, RegexEngineChoice, SortDirection, SortField,
};
use neog_flags::RunMode;

use crate::common::{error_of, parse, parse_in, tty};

#[test]
fn case_flags_override_each_other() {
    assert_eq!(
        parse(&["-i", "-s", "x"]).search.case_mode,
        CaseMode::Sensitive
    );
    assert_eq!(
        parse(&["-s", "-i", "x"]).search.case_mode,
        CaseMode::Insensitive
    );
    assert_eq!(parse(&["-i", "-S", "x"]).search.case_mode, CaseMode::Smart);
    assert_eq!(
        parse(&["-S", "-s", "x"]).search.case_mode,
        CaseMode::Sensitive
    );
    assert_eq!(parse(&["x"]).search.case_mode, CaseMode::Sensitive);
}

#[test]
fn word_and_line_regexp_override_each_other() {
    let parsed = parse(&["-w", "-x", "p"]);
    assert!(parsed.search.line_regexp && !parsed.search.word_regexp);
    let parsed = parse(&["-x", "-w", "p"]);
    assert!(parsed.search.word_regexp && !parsed.search.line_regexp);
}

#[test]
fn color_flag_last_wins() {
    assert_eq!(
        parse(&["--color=always", "--color=never", "x"])
            .printer
            .color_choice,
        ColorChoice::Never
    );
    assert_eq!(
        parse(&["--color=never", "--color=ansi", "x"])
            .printer
            .color_choice,
        ColorChoice::Ansi
    );
}

#[test]
fn heading_and_line_number_last_wins_on_a_terminal() {
    let env = tty();
    assert!(parse_in(&["x", "src", "--heading"], &env).printer.heading);
    assert!(
        !parse_in(&["x", "src", "--heading", "--no-heading"], &env)
            .printer
            .heading
    );
    assert!(
        parse_in(&["x", "src", "--no-heading", "--heading"], &env)
            .printer
            .heading
    );
    assert!(
        !parse_in(&["x", "src", "-n", "-N"], &env)
            .printer
            .line_number
    );
    assert!(
        parse_in(&["x", "src", "-N", "-n"], &env)
            .printer
            .line_number
    );
}

#[test]
fn filename_flags_last_wins() {
    assert!(parse(&["x", "Cargo.toml", "-H"]).printer.with_filename);
    assert!(!parse(&["x", "src", "-H", "-I"]).printer.with_filename);
    assert!(parse(&["x", "src", "-I", "-H"]).printer.with_filename);
    assert!(!parse(&["x", "src", "--no-filename"]).printer.with_filename);
}

#[test]
fn binary_flags_last_wins() {
    assert_eq!(parse(&["x"]).search.binary_mode, BinaryMode::Quit);
    assert_eq!(parse(&["-a", "x"]).search.binary_mode, BinaryMode::Text);
    assert_eq!(
        parse(&["-a", "--binary", "x"]).search.binary_mode,
        BinaryMode::Convert
    );
    assert_eq!(
        parse(&["--binary", "-a", "x"]).search.binary_mode,
        BinaryMode::Text
    );
    assert_eq!(
        parse(&["-a", "--no-text", "x"]).search.binary_mode,
        BinaryMode::Quit
    );
    assert_eq!(
        parse(&["--binary", "--no-binary", "x"]).search.binary_mode,
        BinaryMode::Quit
    );
    let parsed = parse(&["--binary", "x"]);
    assert_eq!(parsed.printer.binary_mode, BinaryMode::Convert);
}

#[test]
fn unrestricted_levels_add_up() {
    let none = parse(&["-u", "x"]).walk;
    assert_eq!(none.unrestricted_level, 1);
    let flags = none.ignore_flags;
    assert!(!flags.vcs && !flags.parent && !flags.global && !flags.dot);
    assert!(!flags.rgignore && !flags.exclude);
    assert!(
        flags.custom_files && flags.require_git,
        "-u leaves --ignore-file and git alone"
    );
    assert!(!none.hidden);
    let twice = parse(&["-uu", "x"]);
    assert!(twice.walk.hidden);
    assert_eq!(twice.search.binary_mode, BinaryMode::Quit);
    let thrice = parse(&["-uuu", "x"]);
    assert_eq!(thrice.search.binary_mode, BinaryMode::Convert);
    assert_eq!(thrice.walk.unrestricted_level, 3);
    assert_eq!(
        parse(&["-u", "-u", "--unrestricted", "x"])
            .walk
            .unrestricted_level,
        3
    );
}

#[test]
fn a_fourth_unrestricted_flag_is_an_error() {
    let fourth: [&[&str]; 3] = [
        &["-uuuu", "x"],
        &["-uuu", "-u", "x"],
        &["-u", "--unrestricted", "-uu", "x"],
    ];
    for args in fourth {
        let message = error_of(args);
        assert!(
            message.contains("flag can only be repeated up to 3 times"),
            "{message}"
        );
        assert!(message.starts_with("error parsing flag"), "{message}");
    }
}

#[test]
fn unrestricted_interacts_with_later_flags() {
    assert!(parse(&["-u", "--ignore", "x"]).walk.ignore_flags.vcs);
    assert!(!parse(&["-uu", "--no-hidden", "x"]).walk.hidden);
    assert_eq!(
        parse(&["-uuu", "-a", "x"]).search.binary_mode,
        BinaryMode::Text
    );
    assert_eq!(
        parse(&["-a", "-uuu", "x"]).search.binary_mode,
        BinaryMode::Convert
    );
}

#[test]
fn no_ignore_family_toggles_each_source() {
    let flags = parse(&["--no-ignore-dot", "x"]).walk.ignore_flags;
    assert!(!flags.dot && !flags.rgignore && flags.vcs);
    let flags = parse(&["--no-ignore-vcs", "x"]).walk.ignore_flags;
    assert!(!flags.vcs && !flags.exclude && !flags.global && flags.dot && flags.parent);
    let flags = parse(&[
        "--no-ignore-vcs",
        "--ignore-exclude",
        "--ignore-global",
        "x",
    ])
    .walk
    .ignore_flags;
    assert!(
        !flags.exclude && !flags.global,
        "--no-ignore-vcs outranks them"
    );
    let flags = parse(&["--no-ignore-vcs", "--ignore-vcs", "x"])
        .walk
        .ignore_flags;
    assert!(flags.vcs && flags.exclude && flags.global);
    let flags = parse(&["--no-ignore-vcs", "--ignore", "x"])
        .walk
        .ignore_flags;
    assert!(flags.vcs && flags.exclude && flags.global);
    let flags = parse(&["--no-ignore", "--ignore-vcs", "x"])
        .walk
        .ignore_flags;
    assert!(flags.vcs && !flags.dot && !flags.global && !flags.exclude && !flags.parent);
    let flags = parse(&[
        "--no-ignore-files",
        "--no-require-git",
        "--ignore-file-case-insensitive",
        "x",
    ])
    .walk
    .ignore_flags;
    assert!(!flags.custom_files && !flags.require_git && flags.case_insensitive);
    let flags = parse(&["--no-ignore-files", "--ignore-files", "x"])
        .walk
        .ignore_flags;
    assert!(flags.custom_files);
}

#[test]
fn context_flags_combine_like_rg() {
    let context = |args: &[&str]| {
        let mut all = args.to_vec();
        all.push("x");
        let parsed = parse(&all);
        (
            parsed.search.context.before,
            parsed.search.context.after,
            parsed.search.passthru,
        )
    };
    assert_eq!(context(&["-A2", "-C1"]), (1, 2, false));
    assert_eq!(context(&["-C1", "-A2"]), (1, 2, false));
    assert_eq!(context(&["-B3", "-C1"]), (3, 1, false));
    assert_eq!(context(&["-C2", "-C4"]), (4, 4, false));
    assert_eq!(context(&["-A1"]), (0, 1, false));
    assert_eq!(context(&["--passthru"]), (0, 0, true));
    assert_eq!(context(&["-A3", "--passthru"]), (0, 0, true));
    assert_eq!(context(&["--passthru", "-A3"]), (0, 3, false));
    assert_eq!(context(&["--passthru", "-C2"]), (2, 2, false));
}

#[test]
fn mode_flags_last_wins() {
    let mode = |args: &[&str]| parse(args).mode;
    assert_eq!(mode(&["--files", "-c", "x"]), RunMode::Search);
    assert_eq!(mode(&["-c", "--files"]), RunMode::Files);
    assert_eq!(mode(&["--files", "--type-list"]), RunMode::TypeList);
    assert_eq!(mode(&["--type-list", "--files"]), RunMode::Files);
    assert_eq!(mode(&["-l", "--files-without-match", "x"]), RunMode::Search);
    let parsed = parse(&["--count-matches", "-c", "x"]);
    assert_eq!(
        parsed.printer.output_mode,
        neog_common::OutputMode::Summary(neog_common::SummaryKind::Count)
    );
    let parsed = parse(&["-c", "--json", "x"]);
    assert_eq!(parsed.printer.output_mode, neog_common::OutputMode::Json);
    let parsed = parse(&["--json", "-c", "x"]);
    assert_ne!(parsed.printer.output_mode, neog_common::OutputMode::Json);
}

#[test]
fn json_can_be_turned_off_but_only_json() {
    let parsed = parse(&["--json", "--no-json", "x"]);
    assert_eq!(
        parsed.printer.output_mode,
        neog_common::OutputMode::Standard
    );
    let parsed = parse(&["-c", "--no-json", "x"]);
    assert_ne!(
        parsed.printer.output_mode,
        neog_common::OutputMode::Standard
    );
}

#[test]
fn regex_engine_flags_override_one_another() {
    let engine = |args: &[&str]| {
        let mut all = args.to_vec();
        all.push("x");
        parse(&all).search.engine
    };
    assert_eq!(engine(&[]), RegexEngineChoice::Default);
    assert_eq!(engine(&["-P"]), RegexEngineChoice::Pcre2);
    assert_eq!(
        engine(&["-P", "--engine=default"]),
        RegexEngineChoice::Default
    );
    assert_eq!(
        engine(&["--engine", "auto", "--no-pcre2"]),
        RegexEngineChoice::Default
    );
    assert_eq!(engine(&["--auto-hybrid-regex"]), RegexEngineChoice::Auto);
    assert_eq!(
        engine(&["--auto-hybrid-regex", "-P"]),
        RegexEngineChoice::Pcre2
    );
}

#[test]
fn crlf_null_data_and_multiline_override_their_partners() {
    let search = parse(&["--crlf", "--null-data", "x"]).search;
    assert!(search.null_data && !search.crlf);
    let search = parse(&["--null-data", "--crlf", "x"]).search;
    assert!(search.crlf && !search.null_data);
    let search = parse(&["--crlf", "--no-crlf", "x"]).search;
    assert!(!search.crlf);
    let search = parse(&["-U", "--stop-on-nonmatch", "x"]).search;
    assert!(search.stop_on_nonmatch && !search.multiline);
    let search = parse(&["--stop-on-nonmatch", "-U", "x"]).search;
    assert!(search.multiline && !search.stop_on_nonmatch);
}

#[test]
fn null_data_implies_text_mode() {
    let parsed = parse(&["--null-data", "x"]);
    assert_eq!(parsed.search.binary_mode, BinaryMode::Text);
    assert_eq!(parsed.printer.binary_mode, BinaryMode::Text);
    assert!(parsed.printer.null_data);
}

#[test]
fn sorting_overrides_and_forces_one_thread() {
    let sort = |args: &[&str]| {
        let mut all = args.to_vec();
        all.extend(["x", "."]);
        parse(&all).walk
    };
    let walk = sort(&["--sort", "path", "--sortr", "modified"]);
    assert_eq!(walk.sort.field, SortField::Modified);
    assert_eq!(walk.sort.direction, SortDirection::Descending);
    assert_eq!(walk.threads, 1);
    assert_eq!(
        sort(&["--sort", "path", "--sort", "none"]).sort.field,
        SortField::None
    );
    assert_eq!(sort(&["--sort", "none"]).threads, 8);
    let walk = sort(&["--sort-files"]);
    assert_eq!(
        (walk.sort.field, walk.sort.direction),
        (SortField::Path, SortDirection::Ascending)
    );
    assert_eq!(
        sort(&["--sort-files", "--sort", "none"]).sort.field,
        SortField::None
    );
    assert_eq!(
        sort(&["--sort-files", "--no-sort-files"]).sort.field,
        SortField::None
    );
    assert_eq!(sort(&["-j4", "--sort", "created"]).effective_threads(), 1);
}

#[test]
fn pretty_sets_defaults_that_later_flags_undo() {
    let parsed = parse(&["-p", "x", "src"]);
    assert_eq!(parsed.printer.color_choice, ColorChoice::Always);
    assert!(parsed.printer.heading && parsed.printer.line_number);
    let parsed = parse(&["-p", "--color=never", "-N", "--no-heading", "x", "src"]);
    assert_eq!(parsed.printer.color_choice, ColorChoice::Never);
    assert!(!parsed.printer.heading && !parsed.printer.line_number);
    let parsed = parse(&["--color=never", "-p", "x", "src"]);
    assert_eq!(parsed.printer.color_choice, ColorChoice::Always);
}

#[test]
fn buffer_flags_and_noops_are_accepted() {
    assert_eq!(
        parse(&["--line-buffered", "x"]).printer.buffer_mode,
        BufferMode::Line
    );
    assert_eq!(
        parse(&["--line-buffered", "--block-buffered", "x"])
            .printer
            .buffer_mode,
        BufferMode::Block
    );
    assert_eq!(
        parse(&["--block-buffered", "--no-block-buffered", "x"])
            .printer
            .buffer_mode,
        BufferMode::Auto
    );
    assert_eq!(parse(&["--mmap", "--no-mmap", "x"]), parse(&["x"]));
    assert_eq!(parse(&["--mmap", "x"]), parse(&["x"]));
}

#[test]
fn simple_toggles_have_negations() {
    let parsed = parse(&["-F", "--no-fixed-strings", "-v", "--no-invert-match", "x"]);
    assert!(!parsed.search.fixed_strings && !parsed.search.invert_match);
    let parsed = parse(&["--no-unicode", "x"]);
    assert!(!parsed.search.unicode);
    assert!(parse(&["--no-unicode", "--unicode", "x"]).search.unicode);
    assert!(!parse(&["-z", "--no-search-zip", "x"]).search.search_zip);
    let zip_then_pre = parse(&["-z", "--pre", "cat", "x"]).search;
    assert!(!zip_then_pre.search_zip && zip_then_pre.pre_command.is_some());
    let pre_then_zip = parse(&["--pre", "cat", "-z", "x"]).search;
    assert!(pre_then_zip.search_zip && pre_then_zip.pre_command.is_none());
    let empty_pre = parse(&["-z", "--pre", "", "x"]).search;
    assert!(empty_pre.search_zip && empty_pre.pre_command.is_none());
    assert!(
        parse(&["-U", "--multiline-dotall", "x"])
            .search
            .multiline_dotall
    );
    assert!(!parse(&["--hidden", "--no-hidden", "x"]).walk.hidden);
    assert!(parse(&["-L", "x"]).walk.follow_symlinks);
    assert!(!parse(&["-L", "--no-follow", "x"]).walk.follow_symlinks);
    assert!(parse(&["--one-file-system", "x"]).walk.one_file_system);
    assert!(
        parse(&[
            "--glob-case-insensitive",
            "-g",
            "A",
            "--no-glob-case-insensitive",
            "x"
        ])
        .walk
        .globs
        .iter()
        .all(|glob| !glob.case_insensitive)
    );
}
