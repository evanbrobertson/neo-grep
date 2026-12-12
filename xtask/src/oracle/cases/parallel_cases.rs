//! Unsorted multi-threaded searches: blocks must match a serial run and never interleave.

use super::Case;
use crate::oracle::parallel::Shape;

fn tree_cases() -> Vec<Case> {
    let mut cases = Vec::new();
    for (shape, args) in [
        (Shape::PathPrefix, &["-n", "foo", "par"][..]),
        (Shape::PathPrefix, &["-n", "--no-heading", "foo", "par"]),
        (Shape::PathPrefix, &["-n", "-o", "foo", "par"]),
        (Shape::PathPrefix, &["-n", "--column", "foo", "par"]),
        (Shape::PathPrefix, &["-n", "-b", "foo", "par"]),
        (Shape::PathPrefix, &["--vimgrep", "foo", "par"]),
        (Shape::PathPrefix, &["-n", "-v", "bar", "par"]),
        (Shape::PathPrefix, &["-n", "-i", "FOO", "par"]),
        (Shape::PathPrefix, &["-n", "--hidden", "foo", "par"]),
        (Shape::PathPrefix, &["-n", "-a", "foo", "par"]),
        (Shape::PathPrefix, &["-n", "-r", "X", "foo", "par"]),
        (Shape::PathPrefix, &["-n", "foo", "par", "proj"]),
        (Shape::PathPrefix, &["-n", "foo", "ign", "wt", "par/d1"]),
        (Shape::Heading, &["--heading", "-n", "foo", "par"]),
        (Shape::Heading, &["--heading", "-n", "-o", "foo", "par"]),
        (
            Shape::Heading,
            &["--heading", "-n", "foo", "proj", "par/d2"],
        ),
        (Shape::Json, &["--json", "foo", "par"]),
        (Shape::Json, &["--json", "-v", "bar", "par"]),
        (Shape::Json, &["--json", "foo", "par", "proj"]),
        (Shape::Json, &["--json", "--stats", "foo", "par/d3"]),
        (Shape::Lines, &["-c", "foo", "par"]),
        (Shape::Lines, &["--count-matches", "foo", "par"]),
        (Shape::Lines, &["-c", "--include-zero", "zzz", "par"]),
        (Shape::Lines, &["-l", "foo", "par"]),
        (
            Shape::Lines,
            &["--files-without-match", "line 2[0-9]{3} ", "par"],
        ),
        (Shape::Lines, &["--files", "par"]),
        (Shape::Lines, &["--files", "par", "proj"]),
        (Shape::Lines, &["-uuu", "--files", "ign", "par"]),
    ] {
        cases.push(Case::new("parallel", args).parallel(shape));
    }
    cases
}

fn environment_cases() -> Vec<Case> {
    vec![
        Case::new("parallel", &["-n", "foo", "par"])
            .parallel(Shape::PathPrefix)
            .threads_env(),
        Case::new("parallel", &["--json", "foo", "par"])
            .parallel(Shape::Json)
            .threads_env(),
        Case::new("parallel", &["-c", "foo", "par"])
            .parallel(Shape::Lines)
            .threads_env(),
    ]
}

pub fn cases() -> Vec<Case> {
    let mut cases = tree_cases();
    cases.extend(environment_cases());
    cases
}
