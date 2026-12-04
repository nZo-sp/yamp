//! TUI preferences: a TOML file at `$XDG_CONFIG_HOME/yamp/tui.toml` (Unix) or
//! `%APPDATA%\yamp\tui.toml` (Windows) (spec 011 S6).
//!
//! A missing file gives the defaults (nothing is written until a setting changes); an
//! unreadable or invalid one gives the defaults and a warning. Values outside the allowed
//! choices fall back to their default the same way.

use std::ffi::OsString;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

/// Spectrum rates the Settings view offers.
pub const FPS_CHOICES: [u32; 3] = [10, 20, 30];

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct TuiSettings {
    /// Live spectrum rate while the equalizer is shown (one of [`FPS_CHOICES`]).
    pub spectrum_fps: u32,
    /// Editor command for lyrics; empty uses VISUAL, EDITOR, then `vi`.
    #[serde(default)]
    pub editor: String,
}

impl Default for TuiSettings {
    fn default() -> Self {
        Self {
            spectrum_fps: 10,
            editor: String::new(),
        }
    }
}

impl TuiSettings {
    /// Reads `path`. Returns the settings and a warning to show when the file couldn't be
    /// used as is (no warning for a missing file).
    pub fn load(path: &Path) -> (Self, Option<String>) {
        let text = match std::fs::read_to_string(path) {
            Ok(t) => t,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return (Self::default(), None),
            Err(e) => {
                return (
                    Self::default(),
                    Some(format!("{}: {e}; using default settings", path.display())),
                );
            }
        };
        match toml::from_str::<Self>(&text) {
            Ok(s) => s.checked(path),
            Err(e) => (
                Self::default(),
                Some(format!(
                    "{}: {}; using default settings",
                    path.display(),
                    e.message()
                )),
            ),
        }
    }

    /// Replaces out-of-range values by their default.
    fn checked(mut self, path: &Path) -> (Self, Option<String>) {
        if FPS_CHOICES.contains(&self.spectrum_fps) {
            return (self, None);
        }
        let bad = self.spectrum_fps;
        self.spectrum_fps = Self::default().spectrum_fps;
        let msg = format!(
            "{}: spectrum_fps {bad} is not one of 10/20/30; using {}",
            path.display(),
            self.spectrum_fps
        );
        (self, Some(msg))
    }

    /// Writes the settings to `path`, creating its folder.
    pub fn save(&self, path: &Path) -> anyhow::Result<()> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        std::fs::write(path, toml::to_string(self)?)?;
        Ok(())
    }
}

/// `$XDG_CONFIG_HOME/yamp/tui.toml` (Unix; relative values ignored, as the XDG
/// spec says), else `$HOME/.config/yamp/tui.toml`; on Windows,
/// `%APPDATA%\yamp\tui.toml`; `None` without a usable home/config variable.
pub fn path_from_env() -> Option<PathBuf> {
    path_from_vars(|k| std::env::var_os(k))
}

fn path_from_vars(get: impl Fn(&str) -> Option<OsString>) -> Option<PathBuf> {
    #[cfg(windows)]
    {
        return get("APPDATA")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
            .map(|p| p.join("yamp/tui.toml"));
    }
    #[cfg(unix)]
    {
        let var = |k: &str| {
            get(k)
                .filter(|v| !v.is_empty())
                .map(PathBuf::from)
                .filter(|p| p.is_absolute())
        };
        let config_home =
            var("XDG_CONFIG_HOME").or_else(|| var("HOME").map(|h| h.join(".config")))?;
        Some(config_home.join("yamp/tui.toml"))
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[test]
    fn path_follows_xdg() {
        let p = path_from_vars(|k| match k {
            "HOME" => Some("/h".into()),
            "XDG_CONFIG_HOME" => Some("/cfg".into()),
            _ => None,
        });
        assert_eq!(p, Some(PathBuf::from("/cfg/yamp/tui.toml")));
        let rel = path_from_vars(|k| match k {
            "HOME" => Some("/h".into()),
            "XDG_CONFIG_HOME" => Some("relative".into()),
            _ => None,
        });
        assert_eq!(rel, Some(PathBuf::from("/h/.config/yamp/tui.toml")));
        assert_eq!(path_from_vars(|_| None), None);
    }

    #[test]
    fn missing_file_is_default_without_warning() {
        let dir = tempfile::tempdir().unwrap();
        let (s, warn) = TuiSettings::load(&dir.path().join("tui.toml"));
        assert_eq!(s, TuiSettings::default());
        assert_eq!(warn, None);
    }

    #[test]
    fn save_then_load() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("yamp/tui.toml");
        let s = TuiSettings {
            spectrum_fps: 30,
            editor: String::new(),
        };
        s.save(&path).unwrap();
        assert_eq!(TuiSettings::load(&path), (s, None));
    }

    #[test]
    fn invalid_files_fall_back_with_a_warning() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("tui.toml");
        for text in [
            "spectrum_fps = \"fast\"",
            "nope = 1",
            "spectrum_fps = 25",
            "[[x",
        ] {
            std::fs::write(&path, text).unwrap();
            let (s, warn) = TuiSettings::load(&path);
            assert_eq!(s, TuiSettings::default(), "{text}");
            assert!(warn.is_some_and(|w| w.contains("tui.toml")), "{text}");
        }
        std::fs::write(&path, "").unwrap();
        assert_eq!(TuiSettings::load(&path), (TuiSettings::default(), None));
    }
}

#[cfg(all(test, windows))]
mod windows_tests {
    use super::*;

    #[test]
    fn path_follows_appdata() {
        let path =
            path_from_vars(|k| (k == "APPDATA").then(|| r"C:\Users\me\AppData\Roaming".into()));
        assert_eq!(
            path,
            Some(PathBuf::from(r"C:\Users\me\AppData\Roaming\yamp\tui.toml"))
        );
        assert_eq!(path_from_vars(|_| None), None);
    }
}
