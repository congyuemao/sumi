//! Where the programs keep their files on each system.
//!
//! On Windows these are `%APPDATA%` and `%LOCALAPPDATA%`. Elsewhere those
//! variables do not exist and the XDG base directories take their place
//! (<https://specifications.freedesktop.org/basedir-spec/latest/>). The
//! Windows variables are still looked at first on every system: tests use
//! them to keep a program they start away from the real settings.
//!
//! | what | Windows | elsewhere |
//! |---|---|---|
//! | settings | `%APPDATA%` | `$XDG_CONFIG_HOME`, `~/.config` |
//! | assets | `%APPDATA%` | `$XDG_DATA_HOME`, `~/.local/share` |
//! | history, logs | `%LOCALAPPDATA%` | `$XDG_DATA_HOME`, `~/.local/share` |
//!
//! Each function returns the base folder; callers append `sumi`.

use std::ffi::OsString;
use std::path::PathBuf;

/// Settings: `ui.json`, the MCP server's brush presets.
pub fn config() -> Option<PathBuf> {
    choose(
        |v| std::env::var_os(v),
        "APPDATA",
        "XDG_CONFIG_HOME",
        ".config",
    )
}

/// Assets the user or the program adds: brush shapes, textures, papers.
pub fn data() -> Option<PathBuf> {
    choose(
        |v| std::env::var_os(v),
        "APPDATA",
        "XDG_DATA_HOME",
        ".local/share",
    )
}

/// Large or machine-bound files: the recovery history, crash logs.
pub fn local_data() -> Option<PathBuf> {
    choose(
        |v| std::env::var_os(v),
        "LOCALAPPDATA",
        "XDG_DATA_HOME",
        ".local/share",
    )
}

fn choose(
    var: impl Fn(&str) -> Option<OsString>,
    windows: &str,
    xdg: &str,
    under_home: &str,
) -> Option<PathBuf> {
    var(windows)
        .map(PathBuf::from)
        // the specification tells programs to ignore a relative path here
        .or_else(|| var(xdg).map(PathBuf::from).filter(|p| p.is_absolute()))
        .or_else(|| {
            var("HOME")
                .filter(|h| !h.is_empty())
                .map(|h| PathBuf::from(h).join(under_home))
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn with(vars: &[(&str, &str)]) -> Option<PathBuf> {
        choose(
            |name| {
                vars.iter()
                    .find(|(n, _)| *n == name)
                    .map(|(_, v)| OsString::from(v))
            },
            "APPDATA",
            "XDG_CONFIG_HOME",
            ".config",
        )
    }

    #[test]
    fn windows_variable_then_xdg_then_home() {
        let abs = if cfg!(windows) { r"C:\cfg" } else { "/cfg" };
        let all = [
            ("APPDATA", "roaming"),
            ("XDG_CONFIG_HOME", abs),
            ("HOME", "home"),
        ];
        assert_eq!(with(&all), Some("roaming".into()));
        assert_eq!(with(&all[1..]), Some(abs.into()));
        assert_eq!(with(&all[2..]), Some(PathBuf::from("home").join(".config")));
        assert_eq!(with(&[]), None);
    }

    #[test]
    fn relative_or_empty_values_are_not_folders() {
        let home = Some(PathBuf::from("home").join(".config"));
        assert_eq!(with(&[("XDG_CONFIG_HOME", ""), ("HOME", "home")]), home);
        assert_eq!(with(&[("XDG_CONFIG_HOME", "cfg"), ("HOME", "home")]), home);
        assert_eq!(with(&[("HOME", "")]), None);
    }
}
