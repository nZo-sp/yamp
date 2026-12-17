//! Daemon configuration: a TOML file at `$XDG_CONFIG_HOME/yamp/config.toml`
//! (Linux and other Unix), `~/Library/Application Support/yamp/config.toml` (macOS) or
//! `%APPDATA%\yamp\config.toml` (Windows).
//!
//! Missing fields fall back to defaults. On first run the default config is written.

use std::ffi::OsString;
use std::net::{IpAddr, Ipv4Addr};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};

pub const DEFAULT_PORT: u16 = 7373;
pub const DEFAULT_VOLUME: u8 = 70;
/// Default hidden level reserve of the EQ, in dB (spec 045).
pub const DEFAULT_RESERVE_DB: f32 = 6.0;
/// Allowed `[audio] reserve_db` range, in dB.
pub const RESERVE_RANGE_DB: (f32, f32) = (0.0, 12.0);

/// Well-known locations, resolved from the platform's per-user environment.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Paths {
    pub config_file: PathBuf,
    /// Default parent of the DB (`$XDG_DATA_HOME/yamp` or `%LOCALAPPDATA%\yamp`).
    pub data_dir: PathBuf,
    /// Logs of an auto-started daemon (`$XDG_STATE_HOME/yamp` or `%LOCALAPPDATA%\yamp`).
    pub state_dir: PathBuf,
    /// Default library folder (`$HOME/Music` or `%USERPROFILE%\Music`).
    pub music_dir: PathBuf,
    pub home: PathBuf,
}

impl Paths {
    pub fn from_env() -> Result<Self> {
        Self::from_vars(|k| std::env::var_os(k))
    }

    /// Resolves paths through `get`, so tests can inject variables.
    pub fn from_vars(get: impl Fn(&str) -> Option<OsString>) -> Result<Self> {
        let nonempty = |k: &str| get(k).filter(|v| !v.is_empty()).map(PathBuf::from);
        #[cfg(windows)]
        {
            let config_home = nonempty("APPDATA").context("APPDATA is not set")?;
            let local_home = nonempty("LOCALAPPDATA").context("LOCALAPPDATA is not set")?;
            let home = nonempty("USERPROFILE").context("USERPROFILE is not set")?;
            return Ok(Self {
                config_file: config_home.join("yamp/config.toml"),
                data_dir: local_home.join("yamp"),
                state_dir: local_home.join("yamp"),
                music_dir: home.join("Music"),
                home,
            });
        }
        #[cfg(target_os = "macos")]
        {
            let home = nonempty("HOME").context("HOME is not set")?;
            Ok(Self::macos(home))
        }
        #[cfg(all(unix, not(target_os = "macos")))]
        {
            let home = nonempty("HOME").context("HOME is not set")?;
            // The XDG spec says relative values must be ignored.
            let xdg = |k: &str| nonempty(k).filter(|p| p.is_absolute());
            let config_home = xdg("XDG_CONFIG_HOME").unwrap_or_else(|| home.join(".config"));
            let data_home = xdg("XDG_DATA_HOME").unwrap_or_else(|| home.join(".local/share"));
            let state_home = xdg("XDG_STATE_HOME").unwrap_or_else(|| home.join(".local/state"));
            Ok(Self {
                config_file: config_home.join("yamp/config.toml"),
                data_dir: data_home.join("yamp"),
                state_dir: state_home.join("yamp"),
                music_dir: home.join("Music"),
                home,
            })
        }
    }

    /// macOS (spec 048 D1): every file in `~/Library/Application Support/yamp` (data and
    /// state in one folder, as on Windows), `XDG_*` ignored. Pure, so tested on every host.
    #[cfg_attr(not(any(target_os = "macos", test)), allow(dead_code))]
    fn macos(home: PathBuf) -> Self {
        let dir = home.join("Library/Application Support/yamp");
        Self {
            config_file: dir.join("config.toml"),
            data_dir: dir.clone(),
            state_dir: dir,
            music_dir: home.join("Music"),
            home,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
    pub library_path: PathBuf,
    pub bind: IpAddr,
    pub port: u16,
    pub db_path: PathBuf,
    /// Output volume, 0..=100.
    pub volume: u8,
    /// Preferred output device name; absent means the system default.
    pub output_device: Option<String>,
    pub audio: AudioConfig,
    pub downloads: DownloadsConfig,
    pub lyrics: LyricsConfig,
    pub recorder: RecorderConfig,
    /// Replaces the built-in agent workflow instructions in `/llms.txt` when non-empty.
    pub agent_instruction: String,
    /// External download providers (`[[providers]]`, spec 044); none → downloads disabled.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub providers: Vec<ProviderEntry>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct AudioConfig {
    /// Hidden level reserve in dB that the EQ uses to match curve loudness (spec 045).
    /// Read at startup only.
    pub reserve_db: f32,
}

impl Default for AudioConfig {
    fn default() -> Self {
        Self {
            reserve_db: DEFAULT_RESERVE_DB,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct LyricsConfig {
    /// Look up lyrics (lrclib.net) the first time a song without lyrics plays.
    pub auto_fetch: bool,
}

impl Default for LyricsConfig {
    fn default() -> Self {
        Self { auto_fetch: true }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct RecorderConfig {
    /// The last source recorded from (spec 047 D2); absent or gone → the default source.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
    /// Where saved recordings go, relative to `library_path`.
    pub subdir: PathBuf,
}

impl Default for RecorderConfig {
    fn default() -> Self {
        Self {
            source: None,
            subdir: PathBuf::from("recordings"),
        }
    }
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct DownloadsConfig {
    /// Download folder, relative to `library_path`.
    pub subdir: PathBuf,
}

impl Default for DownloadsConfig {
    fn default() -> Self {
        Self {
            subdir: PathBuf::from("downloads"),
        }
    }
}

/// One `[[providers]]` entry: an external provider executable (spec 044).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProviderEntry {
    /// `[a-z0-9_-]+`, unique.
    pub name: String,
    /// An absolute path, or a bare name looked up in `PATH`.
    pub command: PathBuf,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub args: Vec<String>,
    /// Run the provider's `update` in the background at daemon start.
    #[serde(default = "yes")]
    pub auto_update: bool,
}

fn yes() -> bool {
    true
}

/// Whether `name` is a valid provider name: `[a-z0-9_-]+`.
pub fn valid_provider_name(name: &str) -> bool {
    !name.is_empty()
        && name
            .bytes()
            .all(|b| matches!(b, b'a'..=b'z' | b'0'..=b'9' | b'_' | b'-'))
}

const OLD_PROVIDERS_HINT: &str = "the `[providers.<name>]` tables are no longer \
supported: download providers are now external programs, each listed as a `[[providers]]` \
entry with `name`, `command` and optional `args` and `auto_update`, and the download \
folder moved to `[downloads] subdir`. Remove the old table (see docs/providers.md)";

impl Default for Config {
    /// Placeholder paths; use [`Config::defaults`] for real ones.
    fn default() -> Self {
        Self {
            library_path: PathBuf::new(),
            bind: IpAddr::V4(Ipv4Addr::LOCALHOST),
            port: DEFAULT_PORT,
            db_path: PathBuf::new(),
            volume: DEFAULT_VOLUME,
            output_device: None,
            audio: AudioConfig::default(),
            downloads: DownloadsConfig::default(),
            lyrics: LyricsConfig::default(),
            recorder: RecorderConfig::default(),
            agent_instruction: String::new(),
            providers: Vec::new(),
        }
    }
}

impl Config {
    pub fn defaults(paths: &Paths) -> Self {
        Self {
            library_path: paths.music_dir.clone(),
            db_path: paths.data_dir.join("library.db"),
            ..Self::default()
        }
    }

    /// Parses TOML; fields left out (or empty paths) take their defaults.
    pub fn parse(text: &str, paths: &Paths) -> Result<Self> {
        let raw: toml::Table = toml::from_str(text).context("invalid config")?;
        if matches!(raw.get("providers"), Some(toml::Value::Table(_))) {
            bail!("invalid config: {OLD_PROVIDERS_HINT}");
        }
        let mut cfg: Config = raw.try_into().context("invalid config")?;
        let defaults = Self::defaults(paths);
        if cfg.library_path.as_os_str().is_empty() {
            cfg.library_path = defaults.library_path;
        }
        if cfg.db_path.as_os_str().is_empty() {
            cfg.db_path = defaults.db_path;
        }
        cfg.library_path = expand_tilde(&cfg.library_path, &paths.home);
        cfg.db_path = expand_tilde(&cfg.db_path, &paths.home);
        cfg.validate()?;
        Ok(cfg)
    }

    /// Where downloads go: `library_path/downloads.subdir`.
    pub fn downloads_dir(&self) -> PathBuf {
        self.library_path.join(&self.downloads.subdir)
    }

    pub fn validate(&self) -> Result<()> {
        if self.volume > 100 {
            bail!("volume must be 0..=100, got {}", self.volume);
        }
        let (lo, hi) = RESERVE_RANGE_DB;
        if !(lo..=hi).contains(&self.audio.reserve_db) {
            bail!(
                "audio.reserve_db must be {lo:.1}..={hi:.1}, got {}",
                self.audio.reserve_db
            );
        }
        if self.downloads.subdir.is_absolute() {
            bail!("downloads.subdir must be relative to library_path");
        }
        for (i, p) in self.providers.iter().enumerate() {
            if !valid_provider_name(&p.name) {
                bail!(
                    "providers: invalid name {:?} (use lowercase letters, digits, '_' and '-')",
                    p.name
                );
            }
            if self.providers[..i].iter().any(|q| q.name == p.name) {
                bail!("providers: duplicate name {:?}", p.name);
            }
            if p.command.as_os_str().is_empty() {
                bail!("providers: {:?} has an empty command", p.name);
            }
        }
        if !inside(&self.recorder.subdir) {
            bail!("recorder.subdir must be a relative path inside library_path (no '..')");
        }
        Ok(())
    }

    /// Loads the config file, writing the defaults first if it does not exist.
    pub fn load_or_init(paths: &Paths) -> Result<Self> {
        let file = &paths.config_file;
        match std::fs::read_to_string(file) {
            Ok(text) => Self::parse(&text, paths).with_context(|| format!("{}", file.display())),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                let cfg = Self::defaults(paths);
                cfg.save(file)?;
                tracing::info!(path = %file.display(), "wrote default config");
                Ok(cfg)
            }
            Err(e) => Err(e).with_context(|| format!("reading {}", file.display())),
        }
    }

    /// Writes the config atomically (temp file + rename).
    pub fn save(&self, file: &Path) -> Result<()> {
        if let Some(dir) = file.parent() {
            std::fs::create_dir_all(dir).with_context(|| format!("creating {}", dir.display()))?;
        }
        let text = toml::to_string_pretty(self)?;
        let tmp = file.with_extension("toml.tmp");
        std::fs::write(&tmp, text).with_context(|| format!("writing {}", tmp.display()))?;
        std::fs::rename(&tmp, file).with_context(|| format!("writing {}", file.display()))?;
        Ok(())
    }
}

/// A non-empty relative path without `..` (stays inside the folder it is joined to).
pub(crate) fn inside(p: &Path) -> bool {
    !p.as_os_str().is_empty()
        && p.components().all(|c| {
            matches!(
                c,
                std::path::Component::Normal(_) | std::path::Component::CurDir
            )
        })
}

pub(crate) fn expand_tilde(p: &Path, home: &Path) -> PathBuf {
    match p.strip_prefix("~") {
        Ok(rest) => home.join(rest),
        Err(_) => p.to_path_buf(),
    }
}

#[cfg(test)]
mod macos_tests {
    use super::*;

    #[test]
    fn macos_paths_live_in_application_support() {
        let p = Paths::macos(PathBuf::from("/Users/u"));
        let dir = PathBuf::from("/Users/u/Library/Application Support/yamp");
        assert_eq!(p.config_file, dir.join("config.toml"));
        assert_eq!(p.data_dir, dir);
        assert_eq!(p.state_dir, dir);
        assert_eq!(p.music_dir, PathBuf::from("/Users/u/Music"));
        assert_eq!(p.home, PathBuf::from("/Users/u"));
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    fn paths(root: &Path) -> Paths {
        let root = root.to_path_buf();
        Paths::from_vars(move |k| match k {
            "HOME" => Some(root.join("home").into()),
            "XDG_CONFIG_HOME" => Some(root.join("cfg").into()),
            _ => None,
        })
        .unwrap()
    }

    #[test]
    #[cfg(not(target_os = "macos"))]
    fn xdg_fallbacks() {
        let p = Paths::from_vars(|k| (k == "HOME").then(|| "/h".into())).unwrap();
        assert_eq!(p.config_file, PathBuf::from("/h/.config/yamp/config.toml"));
        assert_eq!(p.data_dir, PathBuf::from("/h/.local/share/yamp"));
        assert_eq!(p.music_dir, PathBuf::from("/h/Music"));
        assert_eq!(p.state_dir, PathBuf::from("/h/.local/state/yamp"));
        assert!(Paths::from_vars(|_| None).is_err());

        let rel = Paths::from_vars(|k| match k {
            "HOME" => Some("/h".into()),
            "XDG_CONFIG_HOME" | "XDG_DATA_HOME" => Some("relative".into()),
            _ => None,
        })
        .unwrap();
        assert_eq!(
            rel.config_file,
            PathBuf::from("/h/.config/yamp/config.toml")
        );
        assert_eq!(rel.data_dir, PathBuf::from("/h/.local/share/yamp"));
    }

    #[test]
    fn defaults() {
        let p = Paths::from_vars(|k| (k == "HOME").then(|| "/h".into())).unwrap();
        let c = Config::defaults(&p);
        assert_eq!(c.port, 7373);
        assert_eq!(c.bind, IpAddr::V4(Ipv4Addr::LOCALHOST));
        assert_eq!(c.db_path, PathBuf::from("/h/.local/share/yamp/library.db"));
        assert_eq!(c.library_path, PathBuf::from("/h/Music"));
        assert_eq!(c.downloads.subdir, PathBuf::from("downloads"));
        assert!(c.lyrics.auto_fetch);
        assert!(c.providers.is_empty());
        assert_eq!(c.audio.reserve_db, DEFAULT_RESERVE_DB);
        let text = toml::to_string_pretty(&c).unwrap();
        assert!(text.contains("[audio]\nreserve_db = 6.0"), "{text}");
        assert!(
            text.contains("[downloads]\nsubdir = \"downloads\""),
            "{text}"
        );
        assert!(!text.contains("providers"), "{text}");
    }

    #[test]
    fn parse_audio_reserve() {
        let p = Paths::from_vars(|k| (k == "HOME").then(|| "/h".into())).unwrap();
        let c = Config::parse("[audio]\nreserve_db = 0\n", &p).unwrap();
        assert_eq!(c.audio.reserve_db, 0.0);
        let c = Config::parse("[audio]\nreserve_db = 12.0\n", &p).unwrap();
        assert_eq!(c.audio.reserve_db, 12.0);
        assert_eq!(Config::parse("", &p).unwrap().audio.reserve_db, 6.0);
        for bad in ["-0.5", "12.5", "nan", "inf", "\"6\""] {
            let text = format!("[audio]\nreserve_db = {bad}\n");
            assert!(Config::parse(&text, &p).is_err(), "{bad}");
        }
        assert!(Config::parse("[audio]\nbogus = 1\n", &p).is_err());
    }

    #[test]
    fn parse_recorder() {
        let p = Paths::from_vars(|k| (k == "HOME").then(|| "/h".into())).unwrap();
        let c = Config::parse("", &p).unwrap();
        assert_eq!(c.recorder, RecorderConfig::default());
        assert_eq!(c.recorder.subdir, PathBuf::from("recordings"));
        let c = Config::parse(
            "[recorder]\nsource = \"x.monitor\"\nsubdir = \"rec/live\"\n",
            &p,
        )
        .unwrap();
        assert_eq!(c.recorder.source.as_deref(), Some("x.monitor"));
        assert_eq!(c.recorder.subdir, PathBuf::from("rec/live"));
        for bad in ["/abs", "../out", ""] {
            let text = format!("[recorder]\nsubdir = \"{bad}\"\n");
            assert!(Config::parse(&text, &p).is_err(), "{bad}");
        }
        // No source: not written.
        assert!(
            !toml::to_string(&Config::defaults(&p))
                .unwrap()
                .contains("source")
        );
    }

    #[test]
    fn parse_providers() {
        let p = Paths::from_vars(|k| (k == "HOME").then(|| "/h".into())).unwrap();
        let text = "[[providers]]\nname = \"one\"\ncommand = \"/opt/one\"\n\
                    [[providers]]\nname = \"two_2-b\"\ncommand = \"two\"\n\
                    args = [\"--x\", \"y\"]\nauto_update = false\n";
        let c = Config::parse(text, &p).unwrap();
        assert_eq!(
            c.providers,
            vec![
                ProviderEntry {
                    name: "one".into(),
                    command: "/opt/one".into(),
                    args: vec![],
                    auto_update: true,
                },
                ProviderEntry {
                    name: "two_2-b".into(),
                    command: "two".into(),
                    args: vec!["--x".into(), "y".into()],
                    auto_update: false,
                },
            ]
        );
        // Round trip through save's format.
        let saved = toml::to_string_pretty(&c).unwrap();
        assert_eq!(Config::parse(&saved, &p).unwrap(), c, "{saved}");

        let entry = |name: &str| format!("[[providers]]\nname = {name:?}\ncommand = \"x\"\n");
        for bad in ["", "Up", "a b", "a/b", "é"] {
            assert!(Config::parse(&entry(bad), &p).is_err(), "{bad:?}");
        }
        let dup = format!("{}{}", entry("a"), entry("a"));
        let err = format!("{:#}", Config::parse(&dup, &p).unwrap_err());
        assert!(err.contains("duplicate name \"a\""), "{err}");
        let empty = "[[providers]]\nname = \"a\"\ncommand = \"\"\n";
        assert!(Config::parse(empty, &p).is_err());
        assert!(Config::parse("[[providers]]\nname = \"a\"\n", &p).is_err());
        let unknown = format!("{}bogus = 1\n", entry("a"));
        assert!(Config::parse(&unknown, &p).is_err());
    }

    #[test]
    fn old_provider_tables_fail_with_a_hint() {
        let p = Paths::from_vars(|k| (k == "HOME").then(|| "/h".into())).unwrap();
        for text in ["[providers.old]\nsubdir = \"yt\"\n", "[providers]\n"] {
            let err = format!("{:#}", Config::parse(text, &p).unwrap_err());
            assert!(err.contains("[[providers]]"), "{err}");
            assert!(err.contains("[downloads] subdir"), "{err}");
        }
    }

    #[test]
    fn parse_partial_and_tilde() {
        let p = Paths::from_vars(|k| (k == "HOME").then(|| "/h".into())).unwrap();
        let c = Config::parse(
            "library_path = \"~/tunes\"\nport = 9000\n[downloads]\nsubdir = \"yt\"\n",
            &p,
        )
        .unwrap();
        assert_eq!(c.library_path, PathBuf::from("/h/tunes"));
        assert_eq!(c.port, 9000);
        assert_eq!(c.volume, DEFAULT_VOLUME);
        assert_eq!(c.db_path, Config::defaults(&p).db_path);
        assert_eq!(c.downloads.subdir, PathBuf::from("yt"));
        assert!(c.lyrics.auto_fetch);
        let off = Config::parse("[lyrics]\nauto_fetch = false\n", &p).unwrap();
        assert!(!off.lyrics.auto_fetch);
    }

    #[test]
    fn parse_rejects_bad_values() {
        let p = Paths::from_vars(|k| (k == "HOME").then(|| "/h".into())).unwrap();
        assert!(Config::parse("volume = 101", &p).is_err());
        assert!(Config::parse("bogus = 1", &p).is_err());
        assert!(Config::parse("[downloads]\nsubdir = \"/abs\"", &p).is_err());
    }

    #[test]
    fn first_run_writes_defaults_then_reloads() {
        let dir = tempfile::tempdir().unwrap();
        let p = paths(dir.path());
        assert!(!p.config_file.exists());
        let first = Config::load_or_init(&p).unwrap();
        assert!(p.config_file.exists());
        assert_eq!(Config::load_or_init(&p).unwrap(), first);

        let mut changed = first.clone();
        changed.volume = 10;
        changed.save(&p.config_file).unwrap();
        assert_eq!(Config::load_or_init(&p).unwrap().volume, 10);
    }
}

#[cfg(all(test, windows))]
mod windows_tests {
    use super::*;

    #[test]
    fn windows_paths_use_native_user_locations() {
        let p = Paths::from_vars(|k| match k {
            "APPDATA" => Some(r"C:\Users\me\AppData\Roaming".into()),
            "LOCALAPPDATA" => Some(r"C:\Users\me\AppData\Local".into()),
            "USERPROFILE" => Some(r"C:\Users\me".into()),
            _ => None,
        })
        .unwrap();
        assert_eq!(
            p.config_file,
            PathBuf::from(r"C:\Users\me\AppData\Roaming\yamp\config.toml")
        );
        assert_eq!(p.data_dir, PathBuf::from(r"C:\Users\me\AppData\Local\yamp"));
        assert_eq!(p.state_dir, p.data_dir);
        assert_eq!(p.music_dir, PathBuf::from(r"C:\Users\me\Music"));
        assert!(Paths::from_vars(|_| None).is_err());
    }
}
