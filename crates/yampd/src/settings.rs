//! Settings service: the live [`Config`], editable through `settings.set` and saved to the
//! config file.

use std::path::{Component, Path, PathBuf};
use std::sync::{Mutex, MutexGuard};

use yamp_proto::{ApiError, ErrorCode, Settings};

use crate::config::{Config, ProviderEntry, expand_tilde};

/// Fields a `settings.set` call may change.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct SettingsPatch {
    pub library_path: Option<String>,
    pub downloads_subdir: Option<String>,
    pub volume: Option<u8>,
    pub lyrics_auto_fetch: Option<bool>,
    pub output_device: Option<Option<String>>,
    pub agent_instruction: Option<String>,
    pub reserve_db: Option<f32>,
    /// Replaces the saved `[[providers]]` entries (spec 044 E11).
    pub providers: Option<Vec<yamp_proto::ProviderEntry>>,
}

/// What an update changed.
#[derive(Debug, Clone, PartialEq)]
pub struct Applied {
    pub settings: Settings,
    /// The new library folder, if it changed.
    pub library_path: Option<PathBuf>,
    /// The new volume, if it changed.
    pub volume: Option<u8>,
    /// The new requested output device (`Some(None)` = system default), if it changed.
    pub output_device: Option<Option<String>>,
    /// The new EQ level reserve, if it changed.
    pub reserve_db: Option<f32>,
}

pub struct SettingsStore {
    file: PathBuf,
    home: PathBuf,
    /// The `[[providers]]` entries the daemon started with.
    started: Vec<ProviderEntry>,
    /// Names of the providers built into this build; config entries can't take them.
    embedded: Vec<String>,
    /// The started `bind` is a loopback address, so provider entries may change (E11).
    providers_editable: bool,
    state: Mutex<State>,
}

struct State {
    config: Config,
    /// The player volume changed since the last save.
    volume_dirty: bool,
}

impl SettingsStore {
    /// `file` is where changes are saved; `home` expands a leading `~` in paths. `config`
    /// is the started one: its providers and `bind` are kept (E11).
    pub fn new(config: Config, file: PathBuf, home: PathBuf) -> Self {
        Self {
            file,
            home,
            started: config.providers.clone(),
            embedded: Vec::new(),
            providers_editable: config.bind.is_loopback(),
            state: Mutex::new(State {
                config,
                volume_dirty: false,
            }),
        }
    }

    /// Names of the embedded providers, refused as `[[providers]]` names.
    pub fn with_embedded(mut self, names: Vec<String>) -> Self {
        self.embedded = names;
        self
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        // The state is only replaced whole, so a poisoned lock still holds a valid config.
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn config(&self) -> Config {
        self.lock().config.clone()
    }

    pub fn get(&self) -> Settings {
        self.to_settings(&self.lock().config)
    }

    /// Validates and applies `patch`, then saves the config file. Nothing changes if
    /// validation or saving fails.
    pub fn update(&self, patch: SettingsPatch) -> Result<Applied, ApiError> {
        let mut state = self.lock();
        let mut next = state.config.clone();
        if let Some(list) = &patch.providers {
            next.providers = self.provider_entries(list)?;
        }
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
            next.downloads.subdir = sub;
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
        if let Some(r) = patch.reserve_db {
            next.audio.reserve_db = r;
        }
        next.validate()
            .map_err(|e| ApiError::invalid_params(e.to_string()))?;
        next.save(&self.file)
            .map_err(|e| ApiError::internal(format!("saving settings: {e:#}")))?;

        let applied = Applied {
            settings: self.to_settings(&next),
            library_path: (next.library_path != state.config.library_path)
                .then(|| next.library_path.clone()),
            volume: (next.volume != state.config.volume).then_some(next.volume),
            output_device: (next.output_device != state.config.output_device)
                .then(|| next.output_device.clone()),
            reserve_db: (next.audio.reserve_db != state.config.audio.reserve_db)
                .then_some(next.audio.reserve_db),
        };
        state.config = next;
        state.volume_dirty = false;
        Ok(applied)
    }

    /// Saves `source` as the recorder source if it changed (spec 047 D2).
    pub fn remember_recorder_source(&self, source: &str) -> anyhow::Result<()> {
        let mut state = self.lock();
        if state.config.recorder.source.as_deref() == Some(source) {
            return Ok(());
        }
        let mut next = state.config.clone();
        next.recorder.source = Some(source.to_owned());
        next.save(&self.file)?;
        state.config = next;
        state.volume_dirty = false;
        Ok(())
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

impl SettingsStore {
    /// A `settings.set` providers list as config entries: `forbidden` unless editable, and
    /// no embedded name. `Config::validate` checks the rest.
    fn provider_entries(
        &self,
        list: &[yamp_proto::ProviderEntry],
    ) -> Result<Vec<ProviderEntry>, ApiError> {
        if !self.providers_editable {
            return Err(ApiError::new(
                ErrorCode::Forbidden,
                "providers can be changed only when the daemon listens on a loopback address \
                 (bind); edit config.toml instead",
            ));
        }
        list.iter()
            .map(|e| {
                let name = e.name.trim();
                if self.embedded.iter().any(|n| n == name) {
                    return Err(ApiError::invalid_params(format!(
                        "providers: the name {name:?} is already taken by a provider built \
                         into this build"
                    )));
                }
                Ok(ProviderEntry {
                    name: name.to_owned(),
                    command: PathBuf::from(e.command.trim()),
                    args: e.args.clone(),
                    auto_update: e.auto_update,
                })
            })
            .collect()
    }

    fn to_settings(&self, c: &Config) -> Settings {
        Settings {
            providers: c.providers.iter().map(to_entry).collect(),
            providers_started: self.started.iter().map(to_entry).collect(),
            providers_editable: self.providers_editable,
            providers_restart: c.providers != self.started,
            ..to_settings(c)
        }
    }
}

fn to_entry(e: &ProviderEntry) -> yamp_proto::ProviderEntry {
    yamp_proto::ProviderEntry {
        name: e.name.clone(),
        command: e.command.display().to_string(),
        args: e.args.clone(),
        auto_update: e.auto_update,
    }
}

/// The settings without the provider fields (filled by [`SettingsStore::to_settings`]).
fn to_settings(c: &Config) -> Settings {
    Settings {
        library_path: c.library_path.display().to_string(),
        downloads_subdir: c.downloads.subdir.display().to_string(),
        volume: c.volume,
        lyrics_auto_fetch: c.lyrics.auto_fetch,
        output_device: c.output_device.clone(),
        reserve_db: c.audio.reserve_db,
        bind: c.bind.to_string(),
        port: c.port,
        agent_instruction: c.agent_instruction.clone(),
        providers: Vec::new(),
        providers_started: Vec::new(),
        providers_editable: false,
        providers_restart: false,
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
    fn reserve_db_is_validated_saved_and_reported() {
        let dir = tempfile::tempdir().unwrap();
        let s = store(dir.path());
        let patch = |r| SettingsPatch {
            reserve_db: Some(r),
            ..Default::default()
        };
        let a = s.update(patch(3.0)).unwrap();
        assert_eq!(a.reserve_db, Some(3.0));
        assert_eq!(a.settings.reserve_db, 3.0);
        assert_eq!(saved(dir.path()).audio.reserve_db, 3.0);
        assert_eq!(s.update(patch(3.0)).unwrap().reserve_db, None, "unchanged");
        for bad in [-1.0, 12.5, f32::NAN] {
            assert!(s.update(patch(bad)).is_err(), "{bad}");
        }
        assert_eq!(s.get().reserve_db, 3.0);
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
        assert_eq!(saved(dir.path()).downloads.subdir, Path::new("yt/new"));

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

    fn entry(name: &str, command: &str) -> yamp_proto::ProviderEntry {
        yamp_proto::ProviderEntry {
            name: name.into(),
            command: command.into(),
            args: vec![],
            auto_update: true,
        }
    }

    fn providers(list: Vec<yamp_proto::ProviderEntry>) -> SettingsPatch {
        SettingsPatch {
            providers: Some(list),
            ..Default::default()
        }
    }

    #[test]
    fn providers_are_validated_saved_and_flagged_for_restart() {
        let dir = tempfile::tempdir().unwrap();
        let started = ProviderEntry {
            name: "one".into(),
            command: "/opt/one".into(),
            args: vec!["-v".into()],
            auto_update: false,
        };
        let config = Config {
            library_path: dir.path().to_path_buf(),
            providers: vec![started.clone()],
            ..Config::default()
        };
        let s = SettingsStore::new(config, dir.path().join("config.toml"), dir.path().into())
            .with_embedded(vec!["emb".into()]);
        let got = s.get();
        assert!(got.providers_editable && !got.providers_restart);
        assert_eq!(got.providers, got.providers_started);
        assert_eq!(got.providers[0].command, "/opt/one");

        let mut two = entry(" two ", " two-bin ");
        two.args = vec![" a ".into()];
        let a = s
            .update(providers(vec![got.providers[0].clone(), two]))
            .unwrap();
        assert!(a.settings.providers_restart);
        assert_eq!(a.settings.providers_started, got.providers_started);
        let list = saved(dir.path()).providers;
        assert_eq!(list[0], started);
        // Name and command trimmed, args kept as given.
        assert_eq!(
            (list[1].name.as_str(), list[1].command.as_path()),
            ("two", Path::new("two-bin"))
        );
        assert_eq!(list[1].args, [" a "]);

        let before = s.get();
        for bad in [
            vec![entry("Bad", "x")],
            vec![entry("a", "x"), entry("a", "y")],
            vec![entry("a", " ")],
            vec![entry("emb", "x")],
        ] {
            let e = s.update(providers(bad.clone())).unwrap_err();
            assert_eq!(e.code, ErrorCode::InvalidParams, "{bad:?}");
        }
        assert_eq!(s.get(), before);
        assert_eq!(saved(dir.path()).providers.len(), 2);

        // Back to the started list: no restart needed.
        let a = s.update(providers(got.providers.clone())).unwrap();
        assert!(!a.settings.providers_restart);
        let a = s.update(providers(vec![])).unwrap();
        assert!(a.settings.providers_restart && a.settings.providers.is_empty());
    }

    #[test]
    fn providers_are_read_only_off_loopback() {
        let dir = tempfile::tempdir().unwrap();
        for (bind, editable) in [
            ("127.0.0.1", true),
            ("127.1.2.3", true),
            ("::1", true),
            ("0.0.0.0", false),
            ("192.168.1.2", false),
            ("::", false),
        ] {
            let config = Config {
                library_path: dir.path().to_path_buf(),
                bind: bind.parse().unwrap(),
                ..Config::default()
            };
            let s = SettingsStore::new(config, dir.path().join("config.toml"), dir.path().into());
            assert_eq!(s.get().providers_editable, editable, "{bind}");
            let r = s.update(SettingsPatch {
                volume: Some(5),
                providers: Some(vec![entry("a", "x")]),
                ..Default::default()
            });
            if editable {
                r.unwrap();
            } else {
                assert_eq!(r.unwrap_err().code, ErrorCode::Forbidden, "{bind}");
                assert_eq!(s.get().volume, 70, "nothing applied");
                // Other settings still change.
                s.update(SettingsPatch {
                    volume: Some(5),
                    ..Default::default()
                })
                .unwrap();
            }
        }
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
