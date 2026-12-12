//! Running a command with a pseudo-terminal as stdout, through util-linux `script`.

use std::path::Path;

use crate::oracle::exec::{Invocation, execute};

/// Quotes one word for `sh -c`.
pub fn shell_quote(word: &str) -> String {
    let plain =
        |character: char| character.is_ascii_alphanumeric() || "_-./=:,+@%".contains(character);
    if !word.is_empty() && word.chars().all(plain) {
        return word.to_owned();
    }
    assert!(!word.contains('\0'), "a shell word has no NUL");
    format!("'{}'", word.replace('\'', "'\\''"))
}

/// The `script` arguments that run `program args` in a pty, returning its exit code.
/// `script` merges stderr into the terminal stream and turns `\n` into `\r\n`.
pub fn script_args(program: &Path, args: &[String]) -> Vec<String> {
    let mut words = vec![shell_quote(&program.display().to_string())];
    words.extend(args.iter().map(|argument| shell_quote(argument)));
    vec![
        String::from("-qefc"),
        words.join(" "),
        String::from("/dev/null"),
    ]
}

/// Whether `script` can run a command in a pty here.
pub fn script_works(cwd: &Path, env: &[(String, String)]) -> bool {
    let args = script_args(Path::new("true"), &[]);
    let invocation = Invocation {
        program: Path::new("script"),
        args: &args,
        env,
        stdin: None,
        cwd,
    };
    execute(&invocation).is_ok_and(|run| run.exit_code == 0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quoting_survives_the_shell() {
        assert_eq!(shell_quote("plain-word_1.txt"), "plain-word_1.txt");
        assert_eq!(shell_quote(""), "''");
        assert_eq!(shell_quote("a b"), "'a b'");
        assert_eq!(shell_quote("it's"), "'it'\\''s'");
        assert_eq!(shell_quote("$1*"), "'$1*'");
    }

    #[test]
    fn script_runs_a_command_on_a_terminal() {
        let env = [(String::from("PATH"), String::from("/usr/bin:/bin"))];
        if !script_works(Path::new("."), &env) {
            return;
        }
        let args = script_args(Path::new("test"), &[String::from("-t"), String::from("1")]);
        let invocation = Invocation {
            program: Path::new("script"),
            args: &args,
            env: &env,
            stdin: None,
            cwd: Path::new("."),
        };
        assert_eq!(execute(&invocation).unwrap().exit_code, 0);
    }
}
