//! TUI preferences: a TOML file at `$XDG_CONFIG_HOME/yamp/tui.toml` (Unix) or
//! `%APPDATA%\yamp\tui.toml` (Windows) (spec 011 S6).
//!
//! A missing file gives the defaults (nothing is written until a setting changes); an
//! unreadable or invalid one gives the defaults and a warning. Values outside the allowed
//! choices fall back to their default the same way.

use std::ffi::OsString;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::theme::{Palette, Theme, UiStyle};
use crate::views::now_playing::NowPane;

/// Spectrum rates the Settings view offers.
pub const FPS_CHOICES: [u32; 3] = [10, 20, 30];
/// Spectrum peak hold times (ms) the Settings view offers.
pub const PEAK_HOLD_CHOICES: [u32; 8] = [0, 100, 200, 300, 400, 500, 700, 1000];
/// Spectrum peak fall times (ms from full height to the bottom) the Settings view offers.
pub const PEAK_FALL_CHOICES: [u32; 6] = [250, 500, 750, 1000, 1500, 2000];

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct TuiSettings {
    /// Live spectrum rate while the equalizer is shown (one of [`FPS_CHOICES`]).
    pub spectrum_fps: u32,
    /// How long a spectrum peak stays put, in ms (one of [`PEAK_HOLD_CHOICES`]).
    pub peak_hold_ms: u32,
    /// How long a spectrum peak takes to fall from full height, in ms (one of
    /// [`PEAK_FALL_CHOICES`]).
    pub peak_fall_ms: u32,
    /// Editor command for lyrics; empty uses VISUAL, EDITOR, then `vi`.
    #[serde(default)]
    pub editor: String,
    /// Panes under the full Now playing box (spec 046 D4).
    pub show_spectrum: bool,
    pub show_lyrics: bool,
    pub show_queue: bool,
    /// Ids of the one-time notices already closed (spec 048 D5); unknown ids are kept.
    pub seen_notices: Vec<String>,
    /// How the TUI is drawn (spec 049 D1): one of [`UiStyle::NAMES`].
    pub style: String,
    /// The colour palette (spec 049 D5): one of [`Palette::NAMES`].
    pub palette: String,
}

impl Default for TuiSettings {
    fn default() -> Self {
        Self {
            spectrum_fps: 30,
            peak_hold_ms: 400,
            peak_fall_ms: 750,
            editor: String::new(),
            show_spectrum: false,
            show_lyrics: true,
            show_queue: true,
            seen_notices: Vec::new(),
            style: UiStyle::default().name().to_string(),
            palette: Theme::default().palette.name.to_string(),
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
        let default = Self::default();
        let mut bad = Vec::new();
        for (name, value, choices, fallback) in [
            (
                "spectrum_fps",
                &mut self.spectrum_fps,
                &FPS_CHOICES[..],
                default.spectrum_fps,
            ),
            (
                "peak_hold_ms",
                &mut self.peak_hold_ms,
                &PEAK_HOLD_CHOICES[..],
                default.peak_hold_ms,
            ),
            (
                "peak_fall_ms",
                &mut self.peak_fall_ms,
                &PEAK_FALL_CHOICES[..],
                default.peak_fall_ms,
            ),
        ] {
            if !choices.contains(value) {
                let list: Vec<String> = choices.iter().map(u32::to_string).collect();
                bad.push(format!(
                    "{name} {value} is not one of {}; using {fallback}",
                    list.join("/")
                ));
                *value = fallback;
            }
        }
        for (name, value, choices, fallback) in [
            ("style", &mut self.style, &UiStyle::NAMES[..], default.style),
            (
                "palette",
                &mut self.palette,
                &Palette::NAMES[..],
                default.palette,
            ),
        ] {
            if !choices.contains(&value.as_str()) {
                bad.push(format!(
                    "{name} {value:?} is not one of {}; using {fallback}",
                    choices.join("/")
                ));
                *value = fallback;
            }
        }
        if bad.is_empty() {
            return (self, None);
        }
        let msg = format!("{}: {}", path.display(), bad.join("; "));
        (self, Some(msg))
    }

    /// Whether Now playing shows `pane`.
    pub fn shows(&self, pane: NowPane) -> bool {
        match pane {
            NowPane::Spectrum => self.show_spectrum,
            NowPane::Lyrics => self.show_lyrics,
            NowPane::Queue => self.show_queue,
        }
    }

    /// Shows a hidden `pane` or hides a shown one.
    pub fn toggle(&mut self, pane: NowPane) {
        let flag = match pane {
            NowPane::Spectrum => &mut self.show_spectrum,
            NowPane::Lyrics => &mut self.show_lyrics,
            NowPane::Queue => &mut self.show_queue,
        };
        *flag = !*flag;
    }

    /// The theme the `style` and `palette` names select (unknown names: the default's
    /// part; `load` already replaced them).
    pub fn theme(&self) -> Theme {
        let default = Theme::default();
        Theme {
            style: UiStyle::named(&self.style).unwrap_or(default.style),
            palette: Palette::named(&self.palette).unwrap_or(default.palette),
        }
    }

    /// The spectrum peak hold and fall times.
    pub fn peak_times(&self) -> (std::time::Duration, std::time::Duration) {
        let ms = |v: u32| std::time::Duration::from_millis(u64::from(v));
        (ms(self.peak_hold_ms), ms(self.peak_fall_ms))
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
/// spec says), else `$HOME/.config/yamp/tui.toml`; on macOS,
/// `~/Library/Application Support/yamp/tui.toml` (XDG ignored, spec 048 D1); on Windows,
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
    #[cfg(target_os = "macos")]
    {
        get("HOME")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
            .map(macos_path)
    }
    #[cfg(all(unix, not(target_os = "macos")))]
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

/// The macOS `tui.toml` below `home` (pure, tested on every host).
#[cfg_attr(not(any(target_os = "macos", test)), allow(dead_code))]
fn macos_path(home: PathBuf) -> PathBuf {
    home.join("Library/Application Support/yamp/tui.toml")
}

#[cfg(test)]
mod macos_tests {
    use super::*;

    #[test]
    fn macos_path_is_in_application_support() {
        assert_eq!(
            macos_path(PathBuf::from("/Users/u")),
            PathBuf::from("/Users/u/Library/Application Support/yamp/tui.toml")
        );
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[test]
    #[cfg(not(target_os = "macos"))]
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
            peak_hold_ms: 0,
            peak_fall_ms: 2000,
            editor: String::new(),
            show_spectrum: true,
            show_lyrics: false,
            show_queue: true,
            seen_notices: vec!["a".into(), "future-id".into()],
            style: "filled".into(),
            palette: "amber".into(),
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
            "peak_hold_ms = 450",
            "peak_fall_ms = 0",
            "style = \"fancy\"",
            "palette = \"Amber\"",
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

    #[test]
    fn pane_toggles_default_to_lyrics_and_queue() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("tui.toml");
        // An older file without the fields: the current look.
        std::fs::write(&path, "spectrum_fps = 20").unwrap();
        let (mut s, warn) = TuiSettings::load(&path);
        assert_eq!(warn, None);
        assert!(!s.shows(NowPane::Spectrum));
        assert!(s.shows(NowPane::Lyrics) && s.shows(NowPane::Queue));
        s.toggle(NowPane::Spectrum);
        s.toggle(NowPane::Queue);
        assert!(s.show_spectrum && !s.show_queue);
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
