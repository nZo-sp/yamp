//! Settings service: the live [`Config`], editable through `settings.set` and saved to the
//! config file.

use std::path::{Component, Path, PathBuf};
use std::sync::{Mutex, MutexGuard};

use yamp_proto::{ApiError, Settings};

use crate::config::{Config, expand_tilde};

/// Fields a `settings.set` call may change.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SettingsPatch {
    pub library_path: Option<String>,
    pub downloads_subdir: Option<String>,
    pub volume: Option<u8>,
    pub lyrics_auto_fetch: Option<bool>,
    pub output_device: Option<Option<String>>,
    pub agent_instruction: Option<String>,
}

/// What an update changed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Applied {
    pub settings: Settings,
    /// The new library folder, if it changed.
    pub library_path: Option<PathBuf>,
    /// The new volume, if it changed.
    pub volume: Option<u8>,
}

pub struct SettingsStore {
    file: PathBuf,
    home: PathBuf,
    state: Mutex<State>,
}

struct State {
    config: Config,
    /// The player volume changed since the last save.
    volume_dirty: bool,
}

impl SettingsStore {
    /// `file` is where changes are saved; `home` expands a leading `~` in paths.
    pub fn new(config: Config, file: PathBuf, home: PathBuf) -> Self {
        Self {
            file,
            home,
            state: Mutex::new(State {
                config,
                volume_dirty: false,
            }),
        }
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        // The state is only replaced whole, so a poisoned lock still holds a valid config.
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn config(&self) -> Config {
        self.lock().config.clone()
    }

    pub fn get(&self) -> Settings {
        to_settings(&self.lock().config)
    }

    /// Validates and applies `patch`, then saves the config file. Nothing changes if
    /// validation or saving fails.
    pub fn update(&self, patch: SettingsPatch) -> Result<Applied, ApiError> {
        let mut state = self.lock();
        let mut next = state.config.clone();
        if let Some(p) = &patch.library_path {
            let path = expand_tilde(Path::new(p.trim()), &self.home);
            if !path.is_absolute() {
                return Err(ApiError::invalid_params(
                    "library_path must be an absolute path",
                ));
            }
            if !path.is_dir() {
                return Err(ApiError::invalid_params(format!(
                    "library_path {} is not a directory",
                    path.display()
                )));
            }
            next.library_path = path;
        }
        if let Some(sub) = &patch.downloads_subdir {
            let sub = PathBuf::from(sub.trim());
            let plain = sub
                .components()
                .all(|c| matches!(c, Component::Normal(_) | Component::CurDir));
            if sub.as_os_str().is_empty() || !plain {
                return Err(ApiError::invalid_params(
                    "downloads_subdir must be a relative path inside the library (no '..')",
                ));
            }
            next.providers.ytdlp.subdir = sub;
        }
        if let Some(v) = patch.volume {
            next.volume = v;
        }
        if let Some(on) = patch.lyrics_auto_fetch {
            next.lyrics.auto_fetch = on;
        }
        if let Some(device) = &patch.output_device {
            next.output_device = device.clone();
        }
        if let Some(instruction) = &patch.agent_instruction {
            next.agent_instruction = instruction.trim().to_string();
        }
        next.validate()
            .map_err(|e| ApiError::invalid_params(e.to_string()))?;
        next.save(&self.file)
            .map_err(|e| ApiError::internal(format!("saving settings: {e:#}")))?;

        let applied = Applied {
            settings: to_settings(&next),
            library_path: (next.library_path != state.config.library_path)
                .then(|| next.library_path.clone()),
            volume: (next.volume != state.config.volume).then_some(next.volume),
        };
        state.config = next;
        state.volume_dirty = false;
        Ok(applied)
    }

    /// Records a player volume change in memory; [`Self::flush`] saves it.
    pub fn note_volume(&self, volume: u8) {
        let mut state = self.lock();
        if state.config.volume != volume {
            state.config.volume = volume;
            state.volume_dirty = true;
        }
    }

    /// Saves pending in-memory changes (the volume), if any.
    pub fn flush(&self) -> anyhow::Result<()> {
        let mut state = self.lock();
        if state.volume_dirty {
            state.config.save(&self.file)?;
            state.volume_dirty = false;
        }
        Ok(())
    }
}

fn to_settings(c: &Config) -> Settings {
    Settings {
        library_path: c.library_path.display().to_string(),
        downloads_subdir: c.providers.ytdlp.subdir.display().to_string(),
        volume: c.volume,
        lyrics_auto_fetch: c.lyrics.auto_fetch,
        output_device: c.output_device.clone(),
        bind: c.bind.to_string(),
        port: c.port,
        agent_instruction: c.agent_instruction.clone(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn store(dir: &Path) -> SettingsStore {
        let config = Config {
            library_path: dir.join("music"),
            db_path: dir.join("lib.db"),
            ..Config::default()
        };
        std::fs::create_dir_all(dir.join("music")).unwrap();
        SettingsStore::new(config, dir.join("config.toml"), dir.to_path_buf())
    }

    fn saved(dir: &Path) -> Config {
        let text = std::fs::read_to_string(dir.join("config.toml")).unwrap();
        toml::from_str(&text).unwrap()
    }

    #[test]
    fn update_validates_saves_and_reports_changes() {
        let dir = tempfile::tempdir().unwrap();
        let s = store(dir.path());
        std::fs::create_dir(dir.path().join("other")).unwrap();

        let a = s
            .update(SettingsPatch {
                library_path: Some("~/other".into()),
                volume: Some(70),
                ..Default::default()
            })
            .unwrap();
        assert_eq!(a.library_path, Some(dir.path().join("other")));
        assert_eq!(a.volume, None, "70 is the default, so unchanged");
        assert_eq!(a.settings, s.get());
        assert_eq!(saved(dir.path()).library_path, dir.path().join("other"));

        let a = s
            .update(SettingsPatch {
                downloads_subdir: Some("yt/new".into()),
                volume: Some(20),
                ..Default::default()
            })
            .unwrap();
        assert_eq!((a.library_path, a.volume), (None, Some(20)));
        assert_eq!(
            saved(dir.path()).providers.ytdlp.subdir,
            Path::new("yt/new")
        );

        assert!(s.get().lyrics_auto_fetch);
        let a = s
            .update(SettingsPatch {
                lyrics_auto_fetch: Some(false),
                ..Default::default()
            })
            .unwrap();
        assert!(!a.settings.lyrics_auto_fetch);
        assert!(!s.config().lyrics.auto_fetch);
        assert!(!saved(dir.path()).lyrics.auto_fetch);

        let before = s.get();
        for bad in [
            SettingsPatch {
                library_path: Some("relative".into()),
                ..Default::default()
            },
            SettingsPatch {
                library_path: Some(dir.path().join("nope").display().to_string()),
                ..Default::default()
            },
            SettingsPatch {
                downloads_subdir: Some("../out".into()),
                ..Default::default()
            },
            SettingsPatch {
                downloads_subdir: Some("/abs".into()),
                ..Default::default()
            },
            SettingsPatch {
                downloads_subdir: Some(" ".into()),
                ..Default::default()
            },
            SettingsPatch {
                volume: Some(101),
                ..Default::default()
            },
        ] {
            let e = s.update(bad.clone()).unwrap_err();
            assert_eq!(e.code, yamp_proto::ErrorCode::InvalidParams, "{bad:?}");
        }
        assert_eq!(s.get(), before);
    }

    #[test]
    fn player_volume_is_saved_on_flush() {
        let dir = tempfile::tempdir().unwrap();
        let s = store(dir.path());
        s.flush().unwrap();
        assert!(!dir.path().join("config.toml").exists(), "nothing to save");
        s.note_volume(33);
        assert_eq!(s.get().volume, 33);
        s.flush().unwrap();
        assert_eq!(saved(dir.path()).volume, 33);
    }
}
