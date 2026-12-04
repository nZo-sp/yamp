//! Daemon configuration: a TOML file at `$XDG_CONFIG_HOME/yamp/config.toml`
//! (Unix) or `%APPDATA%\yamp\config.toml` (Windows).
//!
//! Missing fields fall back to defaults. On first run the default config is written.

use std::ffi::OsString;
use std::net::{IpAddr, Ipv4Addr};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use yamp_provider::ytdlp::BinarySetting;

pub const DEFAULT_PORT: u16 = 7373;
pub const DEFAULT_VOLUME: u8 = 70;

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
        #[cfg(unix)]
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
    pub providers: ProvidersConfig,
    pub lyrics: LyricsConfig,
    /// Replaces the built-in agent workflow instructions in `/llms.txt` when non-empty.
    pub agent_instruction: String,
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

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ProvidersConfig {
    pub ytdlp: YtDlpConfig,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct YtDlpConfig {
    /// Download folder, relative to `library_path`.
    pub subdir: PathBuf,
    /// Which yt-dlp executable to use: `auto`, `managed` or `path` (spec 023).
    pub binary: BinarySetting,
}

impl Default for YtDlpConfig {
    fn default() -> Self {
        Self {
            subdir: PathBuf::from("downloads"),
            binary: BinarySetting::default(),
        }
    }
}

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
            providers: ProvidersConfig::default(),
            lyrics: LyricsConfig::default(),
            agent_instruction: String::new(),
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
        let mut cfg: Config = toml::from_str(text).context("invalid config")?;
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

    /// Where downloads go: `library_path/providers.ytdlp.subdir`.
    pub fn downloads_dir(&self) -> PathBuf {
        self.library_path.join(&self.providers.ytdlp.subdir)
    }

    pub fn validate(&self) -> Result<()> {
        if self.volume > 100 {
            bail!("volume must be 0..=100, got {}", self.volume);
        }
        if self.providers.ytdlp.subdir.is_absolute() {
            bail!("providers.ytdlp.subdir must be relative to library_path");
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

pub(crate) fn expand_tilde(p: &Path, home: &Path) -> PathBuf {
    match p.strip_prefix("~") {
        Ok(rest) => home.join(rest),
        Err(_) => p.to_path_buf(),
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
        assert_eq!(c.providers.ytdlp.subdir, PathBuf::from("downloads"));
        assert!(c.lyrics.auto_fetch);
        assert_eq!(c.providers.ytdlp.binary, BinarySetting::Auto);
    }

    #[test]
    fn parse_binary_setting() {
        let p = Paths::from_vars(|k| (k == "HOME").then(|| "/h".into())).unwrap();
        let c = Config::parse("[providers.ytdlp]\nbinary = \"path\"\n", &p).unwrap();
        assert_eq!(c.providers.ytdlp.binary, BinarySetting::Path);
        assert_eq!(c.providers.ytdlp.subdir, PathBuf::from("downloads"));
        let m = Config::parse("[providers.ytdlp]\nbinary = \"managed\"\n", &p).unwrap();
        assert_eq!(m.providers.ytdlp.binary, BinarySetting::Managed);
        assert!(Config::parse("[providers.ytdlp]\nbinary = \"nightly\"\n", &p).is_err());
        assert!(Config::parse("[providers.ytdlp]\nbinary = 1\n", &p).is_err());
        let text = toml::to_string_pretty(&Config::defaults(&p)).unwrap();
        assert!(text.contains("binary = \"auto\""), "{text}");
    }

    #[test]
    fn parse_partial_and_tilde() {
        let p = Paths::from_vars(|k| (k == "HOME").then(|| "/h".into())).unwrap();
        let c = Config::parse(
            "library_path = \"~/tunes\"\nport = 9000\n[providers.ytdlp]\nsubdir = \"yt\"\n",
            &p,
        )
        .unwrap();
        assert_eq!(c.library_path, PathBuf::from("/h/tunes"));
        assert_eq!(c.port, 9000);
        assert_eq!(c.volume, DEFAULT_VOLUME);
        assert_eq!(c.db_path, Config::defaults(&p).db_path);
        assert_eq!(c.providers.ytdlp.subdir, PathBuf::from("yt"));
        assert!(c.lyrics.auto_fetch);
        let off = Config::parse("[lyrics]\nauto_fetch = false\n", &p).unwrap();
        assert!(!off.lyrics.auto_fetch);
    }

    #[test]
    fn parse_rejects_bad_values() {
        let p = Paths::from_vars(|k| (k == "HOME").then(|| "/h".into())).unwrap();
        assert!(Config::parse("volume = 101", &p).is_err());
        assert!(Config::parse("bogus = 1", &p).is_err());
        assert!(Config::parse("[providers.ytdlp]\nsubdir = \"/abs\"", &p).is_err());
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
