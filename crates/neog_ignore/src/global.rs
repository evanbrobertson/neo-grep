//! Where the global gitignore lives: `core.excludesFile`, else the XDG default.

use std::path::{Path, PathBuf};

/// The environment that locates the global gitignore.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct IgnoreEnv {
    /// `$HOME`.
    pub home: Option<PathBuf>,
    /// `$XDG_CONFIG_HOME`, when set and not empty.
    pub xdg_config_home: Option<PathBuf>,
}

impl IgnoreEnv {
    /// Reads `HOME` and `XDG_CONFIG_HOME` from the process environment.
    pub fn from_process() -> Self {
        let variable = |name| std::env::var_os(name).filter(|value| !value.is_empty());
        Self {
            home: variable("HOME").map(PathBuf::from),
            xdg_config_home: variable("XDG_CONFIG_HOME").map(PathBuf::from),
        }
    }

    fn config_home(&self) -> Option<PathBuf> {
        match (&self.xdg_config_home, &self.home) {
            (Some(xdg), _) => Some(xdg.clone()),
            (None, Some(home)) => Some(home.join(".config")),
            (None, None) => None,
        }
    }

    /// The file the global gitignore is read from, if any can be named.
    pub fn global_ignore_path(&self) -> Option<PathBuf> {
        assert!(
            self.home
                .as_ref()
                .is_none_or(|home| !home.as_os_str().is_empty())
        );
        let from_home = self.home.as_ref().map(|home| home.join(".gitconfig"));
        let from_xdg = self.config_home().map(|dir| dir.join("git").join("config"));
        for config in [from_home, from_xdg].into_iter().flatten() {
            let Ok(contents) = std::fs::read(&config) else {
                continue;
            };
            if let Some(value) = parse_excludes_file(&contents) {
                let path = expand_tilde(&value, self.home.as_deref());
                assert!(!path.as_os_str().is_empty());
                return Some(path);
            }
        }
        let default = self.config_home().map(|dir| dir.join("git").join("ignore"));
        assert!(default.is_some() || (self.home.is_none() && self.xdg_config_home.is_none()));
        default
    }
}

fn expand_tilde(value: &str, home: Option<&Path>) -> PathBuf {
    assert!(!value.is_empty(), "an empty setting is never a path");
    match (value.strip_prefix("~/"), home) {
        (Some(rest), Some(home)) => home.join(rest),
        _ => PathBuf::from(value),
    }
}

/// The first `excludesfile = value` line of a git config.
pub(crate) fn parse_excludes_file(contents: &[u8]) -> Option<String> {
    const KEY: &str = "excludesfile";
    let text = String::from_utf8_lossy(contents);
    for line in text.lines() {
        let line = line.trim_start();
        let Some(head) = line.get(..KEY.len()) else {
            continue;
        };
        if !head.eq_ignore_ascii_case(KEY) {
            continue;
        }
        let Some(value) = line[KEY.len()..].trim_start().strip_prefix('=') else {
            continue;
        };
        let value = value.trim();
        let value = value
            .strip_prefix('"')
            .and_then(|v| v.strip_suffix('"'))
            .unwrap_or(value);
        if !value.is_empty() {
            assert!(!value.contains('\n'), "the value is one line");
            return Some(value.to_owned());
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_the_first_excludesfile_line() {
        let config =
            b"[user]\n\tname = x\n[core]\n\tExcludesFile = ~/.gitignore_global\n\tother = 1\n";
        assert_eq!(
            parse_excludes_file(config).as_deref(),
            Some("~/.gitignore_global")
        );
        assert_eq!(
            parse_excludes_file(b"[core]\nexcludesfile=\"/a b\"\n").as_deref(),
            Some("/a b")
        );
        assert_eq!(parse_excludes_file(b"[core]\nexcludesfilex = 1\n"), None);
        assert_eq!(parse_excludes_file(b"# excludesfile = x\n"), None);
        assert_eq!(parse_excludes_file(b""), None);
    }

    #[test]
    fn default_path_follows_xdg_then_home() {
        let home_only = IgnoreEnv {
            home: Some(PathBuf::from("/nonexistent-home")),
            xdg_config_home: None,
        };
        assert_eq!(
            home_only.global_ignore_path(),
            Some(PathBuf::from("/nonexistent-home/.config/git/ignore"))
        );
        let xdg = IgnoreEnv {
            home: Some(PathBuf::from("/nonexistent-home")),
            xdg_config_home: Some(PathBuf::from("/nonexistent-xdg")),
        };
        assert_eq!(
            xdg.global_ignore_path(),
            Some(PathBuf::from("/nonexistent-xdg/git/ignore"))
        );
        assert_eq!(IgnoreEnv::default().global_ignore_path(), None);
    }

    #[test]
    fn tilde_expands_against_home() {
        let home = Path::new("/h");
        assert_eq!(expand_tilde("~/x", Some(home)), PathBuf::from("/h/x"));
        assert_eq!(expand_tilde("/abs", Some(home)), PathBuf::from("/abs"));
        assert_eq!(expand_tilde("~/x", None), PathBuf::from("~/x"));
    }
}
