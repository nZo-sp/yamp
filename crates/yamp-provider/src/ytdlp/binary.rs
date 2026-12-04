//! Which yt-dlp executable to run (spec 023 M2, spec 026 WMD3): the managed copy in the
//! data directory or the one on `PATH`.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

/// The `providers.ytdlp.binary` setting.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum BinarySetting {
    /// PATH first, then the managed copy (if installed).
    #[default]
    Auto,
    /// The managed copy (installed on request, updated by yamp); PATH as a fallback.
    Managed,
    /// Only the executable found on `PATH`; never install or update.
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

/// Platform family; decides the executable name.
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

/// The outcome of applying the setting: the sources to try.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Resolution {
    /// Sources to try, most preferred first.
    pub order: Vec<BinarySource>,
}

impl Resolution {
    /// The first source in `order` that is usable.
    pub fn select(&self, usable: impl Fn(BinarySource) -> bool) -> Option<BinarySource> {
        self.order.iter().copied().find(|&s| usable(s))
    }
}

/// Applies `setting` (spec 026 WMD3, the same on every platform). Whether the managed
/// copy is updated depends only on it being selected (WMD5), not on the setting.
pub fn resolve(setting: BinarySetting) -> Resolution {
    use BinarySource::{Managed, Path};
    let order = match setting {
        BinarySetting::Auto => vec![Path, Managed],
        BinarySetting::Managed => vec![Managed, Path],
        BinarySetting::Path => vec![Path],
    };
    Resolution { order }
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
        for (setting, order) in [
            (S::Auto, vec![OnPath, Managed]),
            (S::Managed, vec![Managed, OnPath]),
            (S::Path, vec![OnPath]),
        ] {
            assert_eq!(resolve(setting), Resolution { order }, "{setting:?}");
        }
    }

    #[test]
    fn select_first_usable() {
        let r = resolve(BinarySetting::Managed);
        assert_eq!(r.select(|_| true), Some(Managed));
        assert_eq!(r.select(|s| s == OnPath), Some(OnPath));
        assert_eq!(r.select(|_| false), None);
        let p = resolve(BinarySetting::Path);
        assert_eq!(p.select(|s| s == Managed), None);
    }
}
