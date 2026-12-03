//! Which yt-dlp executable to run (spec 023, M2/M5): the managed copy in the data
//! directory or the one on `PATH`.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

/// The `providers.ytdlp.binary` setting.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum BinarySetting {
    /// Unix: PATH first, managed only without a usable PATH copy. Windows: managed first.
    #[default]
    Auto,
    /// The managed copy (downloaded and updated by yamp); PATH only as a fallback.
    Managed,
    /// Only the executable found on `PATH`; never download.
    Path,
}

/// Where an executable comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum BinarySource {
    Managed,
    Path,
}

impl BinarySource {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Managed => "managed",
            Self::Path => "path",
        }
    }
}

/// Platform family; decides the `auto` precedence and the executable name.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Platform {
    Unix,
    Windows,
}

impl Platform {
    pub const fn current() -> Self {
        if cfg!(windows) {
            Self::Windows
        } else {
            Self::Unix
        }
    }

    /// The yt-dlp executable file name.
    pub const fn ytdlp_name(self) -> &'static str {
        match self {
            Self::Unix => "yt-dlp",
            Self::Windows => "yt-dlp.exe",
        }
    }
}

/// The managed executable: `<data_dir>/bin/yt-dlp` (`yt-dlp.exe` on Windows).
pub fn managed_path(data_dir: &Path, platform: Platform) -> PathBuf {
    data_dir.join("bin").join(platform.ytdlp_name())
}

/// The outcome of applying the setting to a platform.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Resolution {
    /// Sources to try, most preferred first.
    pub order: Vec<BinarySource>,
    /// Whether yamp downloads a missing managed copy and keeps it updated.
    pub manage: bool,
}

impl Resolution {
    /// The first source in `order` that is usable.
    pub fn select(&self, usable: impl Fn(BinarySource) -> bool) -> Option<BinarySource> {
        self.order.iter().copied().find(|&s| usable(s))
    }
}

/// Applies `setting` (M5, M6). `path_usable`: a working yt-dlp is on `PATH`; on Unix in
/// `auto` mode it suppresses the managed copy entirely.
pub fn resolve(setting: BinarySetting, platform: Platform, path_usable: bool) -> Resolution {
    use BinarySource::{Managed, Path};
    let (order, manage) = match (setting, platform) {
        (BinarySetting::Path, _) => (vec![Path], false),
        (BinarySetting::Managed, _) | (BinarySetting::Auto, Platform::Windows) => {
            (vec![Managed, Path], true)
        }
        (BinarySetting::Auto, Platform::Unix) if path_usable => (vec![Path], false),
        (BinarySetting::Auto, Platform::Unix) => (vec![Managed, Path], true),
    };
    Resolution { order, manage }
}

#[cfg(test)]
mod tests {
    use super::BinarySource::{Managed, Path as OnPath};
    use super::*;

    #[test]
    fn managed_paths_per_platform() {
        let d = Path::new("/data/yamp");
        assert_eq!(
            managed_path(d, Platform::Unix),
            PathBuf::from("/data/yamp/bin/yt-dlp")
        );
        assert_eq!(
            managed_path(d, Platform::Windows),
            PathBuf::from("/data/yamp/bin/yt-dlp.exe")
        );
    }

    #[test]
    fn setting_serde() {
        #[derive(Deserialize)]
        struct W {
            b: BinarySetting,
        }
        let parse = |s: &str| serde_json::from_str::<W>(&format!("{{\"b\":\"{s}\"}}")).map(|w| w.b);
        assert_eq!(parse("auto").unwrap(), BinarySetting::Auto);
        assert_eq!(parse("managed").unwrap(), BinarySetting::Managed);
        assert_eq!(parse("path").unwrap(), BinarySetting::Path);
        assert!(parse("Auto").is_err());
        assert!(parse("nightly").is_err());
        assert_eq!(
            serde_json::to_string(&BinarySetting::Managed).unwrap(),
            "\"managed\""
        );
        assert_eq!(BinarySetting::default(), BinarySetting::Auto);
    }

    #[test]
    fn resolution_table() {
        use BinarySetting as S;
        use Platform::{Unix, Windows};
        let cases = [
            (S::Path, Unix, true, vec![OnPath], false),
            (S::Path, Windows, false, vec![OnPath], false),
            (S::Managed, Unix, true, vec![Managed, OnPath], true),
            (S::Managed, Windows, true, vec![Managed, OnPath], true),
            (S::Auto, Windows, true, vec![Managed, OnPath], true),
            (S::Auto, Windows, false, vec![Managed, OnPath], true),
            // Unix auto: a usable PATH copy suppresses managed downloads.
            (S::Auto, Unix, true, vec![OnPath], false),
            (S::Auto, Unix, false, vec![Managed, OnPath], true),
        ];
        for (setting, platform, path_ok, order, manage) in cases {
            assert_eq!(
                resolve(setting, platform, path_ok),
                Resolution { order, manage },
                "{setting:?} {platform:?} path_usable={path_ok}"
            );
        }
    }

    #[test]
    fn select_first_usable() {
        let r = resolve(BinarySetting::Managed, Platform::Unix, true);
        assert_eq!(r.select(|_| true), Some(Managed));
        assert_eq!(r.select(|s| s == OnPath), Some(OnPath));
        assert_eq!(r.select(|_| false), None);
        let p = resolve(BinarySetting::Path, Platform::Windows, false);
        assert_eq!(p.select(|s| s == Managed), None);
    }
}
