//! Client-side copy of the daemon state, fed by the `snapshot` event and kept up to date
//! by the other events. Pure data, no I/O.

use std::collections::BTreeMap;
use std::time::{Duration, Instant};

use yamp_proto::{
    AudioStatus, DownloadJob, EqState, Event, PlaybackState, PlaylistInfo, Queue, RecorderState,
    RecorderStatus, SPECTRUM_BANDS, Song, SongId, Status,
};

use crate::lrc::Lrc;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Conn {
    Connecting,
    Connected,
    Disconnected { error: String, retry_in: Duration },
}

#[derive(Debug)]
pub struct Store {
    pub conn: Conn,
    /// `None` until the first snapshot.
    pub status: Option<Status>,
    /// The daemon's current output inventory and active output.
    pub audio: AudioStatus,
    pub queue: Queue,
    /// Download jobs seen in events, by job id.
    pub downloads: BTreeMap<u64, DownloadJob>,
    /// The library song each finished download became, by job id (from
    /// `download_finished`; jobs finished before this client connected have none).
    pub downloaded_songs: BTreeMap<u64, SongId>,
    /// Bumped on `library_changed`, so views know to refetch their lists.
    pub library_rev: u64,
    /// When `status.position_ms` was last set, so the position can be estimated between
    /// the daemon's `position` events (see [`Store::position_now`]).
    pub position_at: Option<Instant>,
    /// Lyrics of the current song (the app fetches them with `library.song`). Cleared
    /// when the current song changes.
    pub lyrics: Option<CurrentLyrics>,
    /// The live spectrum (`spectrum` events), smoothed for drawing.
    pub spectrum: SpectrumBars,
    /// The equalizer (snapshot + `eq_changed`).
    pub eq: EqState,
    /// The recorder (snapshot + `recorder_state`; `recorder_level` updates the elapsed
    /// time, bytes and dropped frames).
    pub recorder: RecorderStatus,
    /// The recorder's L/R input levels (`recorder_level`), smoothed for the meters.
    pub rec_levels: RecorderLevels,
    /// Bumped on every `recorder_state` (and snapshot), so the Recorder view refetches
    /// its sessions.
    pub recorder_rev: u64,
    /// Every playlist, sorted by name (snapshot + `playlists_changed`).
    pub playlists: Vec<PlaylistInfo>,
}

/// `recorder_level` arrives about 20 times a second.
const REC_LEVEL_FPS: f32 = 20.0;
/// How long a meter's peak marker holds, and how long it takes to fall the full height.
const REC_PEAK_HOLD: Duration = Duration::from_millis(600);
const REC_PEAK_FALL: Duration = Duration::from_millis(1000);

/// The recorder's smoothed L/R levels with peak markers (the spectrum's channel meters'
/// rules, at the `recorder_level` rate).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct RecorderLevels {
    channels: Bars<2>,
    last_frame: Option<Instant>,
}

impl RecorderLevels {
    pub fn push(&mut self, left: u8, right: u8, now: Instant) {
        if !self.fresh(now) {
            self.channels = Bars::default();
        }
        let fall = SPECTRUM_FALL_PER_SEC / REC_LEVEL_FPS;
        let peak_fall = 255.0 / REC_PEAK_FALL.as_secs_f32() / REC_LEVEL_FPS;
        self.channels
            .push(&[left, right], now, fall, peak_fall, REC_PEAK_HOLD);
        self.last_frame = Some(now);
    }

    fn fresh(&self, now: Instant) -> bool {
        self.last_frame
            .is_some_and(|t| now.saturating_duration_since(t) < SPECTRUM_STALE)
    }

    /// The L/R levels and their peak markers at `now` (0..=255); 0 once levels stopped.
    pub fn get(&self, now: Instant) -> ([u8; 2], [u8; 2]) {
        if !self.fresh(now) {
            return ([0; 2], [0; 2]);
        }
        (
            to_levels(&self.channels.bars),
            to_levels(&self.channels.peaks),
        )
    }
}

/// Without a `spectrum` frame for this long, the bars drop to zero (S8).
pub const SPECTRUM_STALE: Duration = Duration::from_millis(300);
/// How fast a band may fall, in levels (0..=255) per second; each frame falls by this over
/// the subscribed rate, so 10 and 30 fps look alike.
const SPECTRUM_FALL_PER_SEC: f32 = 425.0;
/// The smoothed spectrum bands (S8): a band rises at once to a new frame's value and falls
/// at most [`SPECTRUM_FALL_PER_SEC`] / `fps` per frame. Each band also has a peak: it
/// jumps up with the band, holds for `peak_hold`, then falls the full height in
/// `peak_fall`, never below the band. The left/right channel peaks of the frame are
/// smoothed the same way, as two more bars.
#[derive(Debug, Clone, PartialEq)]
pub struct SpectrumBars {
    bands: Bars<SPECTRUM_BANDS>,
    channels: Bars<2>,
    /// When the last frame arrived.
    pub last_frame: Option<Instant>,
    /// The rate frames are expected at (the last `spectrum.subscribe` sent); scales the fall.
    pub fps: u32,
    /// How long a peak stays put before it falls (TUI setting `peak_hold_ms`).
    pub peak_hold: Duration,
    /// How long a peak takes to fall the full height (TUI setting `peak_fall_ms`).
    pub peak_fall: Duration,
    /// The daemon answered `spectrum.subscribe` with `unknown_method` (S9); reset on connect.
    pub unsupported: bool,
}

impl Default for SpectrumBars {
    fn default() -> Self {
        Self {
            bands: Bars::default(),
            channels: Bars::default(),
            last_frame: None,
            fps: 10,
            peak_hold: Duration::from_millis(400),
            peak_fall: Duration::from_millis(750),
            unsupported: false,
        }
    }
}

/// Smoothed bars with falling peak markers; see [`SpectrumBars`].
#[derive(Debug, Clone, PartialEq)]
struct Bars<const N: usize> {
    bars: [f32; N],
    peaks: [f32; N],
    /// When each peak was last pushed up.
    peak_at: [Option<Instant>; N],
}

impl<const N: usize> Default for Bars<N> {
    fn default() -> Self {
        Self {
            bars: [0.0; N],
            peaks: [0.0; N],
            peak_at: [None; N],
        }
    }
}

impl<const N: usize> Bars<N> {
    /// `fall`, `peak_fall`: levels per frame.
    fn push(&mut self, frame: &[u8], now: Instant, fall: f32, peak_fall: f32, hold: Duration) {
        for (i, bar) in self.bars.iter_mut().enumerate() {
            let v = f32::from(frame.get(i).copied().unwrap_or(0));
            *bar = v.max(*bar - fall).max(0.0);
            let peak = &mut self.peaks[i];
            if *bar >= *peak {
                *peak = *bar;
                self.peak_at[i] = Some(now);
            } else if self.peak_at[i].is_none_or(|t| now.saturating_duration_since(t) >= hold) {
                *peak = (*peak - peak_fall).max(*bar);
            }
        }
    }
}

fn to_levels<const N: usize>(v: &[f32; N]) -> [u8; N] {
    v.map(|b| b.round().clamp(0.0, 255.0) as u8)
}

impl SpectrumBars {
    /// Takes in a frame received at `now`. Missing bands count as 0, extra ones are ignored.
    /// Without channel `peaks` (an older daemon) both channels follow the loudest band.
    pub fn push(&mut self, frame: &[u8], peaks: Option<[u8; 2]>, now: Instant) {
        if !self.fresh(now) {
            // After a gap the old shape is stale: start from zero, not from it.
            self.bands = Bars::default();
            self.channels = Bars::default();
        }
        let fps = self.fps.max(1) as f32;
        let fall = SPECTRUM_FALL_PER_SEC / fps;
        let peak_fall = 255.0 / self.peak_fall.as_secs_f32().max(0.001) / fps;
        self.bands.push(frame, now, fall, peak_fall, self.peak_hold);
        let loudest = frame
            .iter()
            .take(SPECTRUM_BANDS)
            .copied()
            .max()
            .unwrap_or(0);
        let channels = peaks.unwrap_or([loudest; 2]);
        self.channels
            .push(&channels, now, fall, peak_fall, self.peak_hold);
        self.last_frame = Some(now);
    }

    /// Whether a frame arrived within [`SPECTRUM_STALE`] of `now`.
    pub fn fresh(&self, now: Instant) -> bool {
        self.last_frame
            .is_some_and(|t| now.saturating_duration_since(t) < SPECTRUM_STALE)
    }

    /// The bands to draw at `now` (0..=255); all 0 once frames stopped coming.
    pub fn levels(&self, now: Instant) -> [u8; SPECTRUM_BANDS] {
        if !self.fresh(now) {
            return [0; SPECTRUM_BANDS];
        }
        to_levels(&self.bands.bars)
    }

    /// The peaks to draw at `now` (0..=255, each at least its band); all 0 once frames
    /// stopped coming.
    pub fn peaks(&self, now: Instant) -> [u8; SPECTRUM_BANDS] {
        if !self.fresh(now) {
            return [0; SPECTRUM_BANDS];
        }
        to_levels(&self.bands.peaks)
    }

    /// The left/right channel levels and their peak markers to draw at `now` (0..=255,
    /// each peak at least its level); all 0 once frames stopped coming.
    pub fn channels(&self, now: Instant) -> ([u8; 2], [u8; 2]) {
        if !self.fresh(now) {
            return ([0; 2], [0; 2]);
        }
        (
            to_levels(&self.channels.bars),
            to_levels(&self.channels.peaks),
        )
    }

    /// Forgets the bands and the fallback flag (a new connection).
    pub fn reset(&mut self) {
        *self = Self {
            fps: self.fps,
            peak_hold: self.peak_hold,
            peak_fall: self.peak_fall,
            ..Self::default()
        };
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CurrentLyrics {
    pub song: SongId,
    pub body: LyricsBody,
    /// Timed for another duration (spec 008): shown without a highlighted line.
    pub needs_sync: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LyricsBody {
    /// `lrc` lyrics with at least one stamp: they roll with the position.
    Timed(Lrc),
    /// Plain lyrics (or `lrc` without stamps): static text, one entry per line.
    Plain(Vec<String>),
}

impl LyricsBody {
    /// The body for lyrics `text` in `format`; `None` when there is nothing to show.
    pub fn parse(text: &str, format: yamp_proto::LyricsFormat) -> Option<Self> {
        if format == yamp_proto::LyricsFormat::Lrc {
            let lrc = Lrc::parse(text);
            if !lrc.is_empty() {
                return Some(Self::Timed(lrc));
            }
        }
        let lines: Vec<String> = text.lines().map(|l| l.trim_end().to_string()).collect();
        let start = lines.iter().position(|l| !l.trim().is_empty())?;
        let end = lines.iter().rposition(|l| !l.trim().is_empty())? + 1;
        Some(Self::Plain(lines[start..end].to_vec()))
    }
}

impl Default for Store {
    fn default() -> Self {
        Self {
            conn: Conn::Connecting,
            status: None,
            audio: AudioStatus::default(),
            queue: Queue::default(),
            downloads: BTreeMap::new(),
            downloaded_songs: BTreeMap::new(),
            library_rev: 0,
            position_at: None,
            lyrics: None,
            spectrum: SpectrumBars::default(),
            eq: EqState::default(),
            recorder: RecorderStatus::default(),
            rec_levels: RecorderLevels::default(),
            recorder_rev: 0,
            playlists: Vec::new(),
        }
    }
}

impl Store {
    pub fn apply(&mut self, ev: Event) {
        self.apply_at(ev, Instant::now());
    }

    /// [`Store::apply`] with the time the event arrived.
    pub fn apply_at(&mut self, ev: Event, now: Instant) {
        // Every event that sets the position (or starts/stops its clock) restarts the
        // estimate from `now`.
        let restart = matches!(
            ev,
            Event::Snapshot(_)
                | Event::StatusChanged { .. }
                | Event::TrackChanged { .. }
                | Event::Position { .. }
        );
        if let Event::StatusChanged { .. } = ev {
            // Keep the position reached so far, so pausing doesn't jump back to the last
            // `position` event.
            let pos = self.position_now(now);
            if let Some(s) = &mut self.status {
                s.position_ms = pos;
            }
        }
        if restart {
            self.position_at = Some(now);
        }
        match ev {
            Event::Snapshot(snap) => {
                self.status = Some(snap.status);
                self.queue = snap.queue;
                self.audio = snap.audio;
                self.eq = snap.eq;
                self.recorder = snap.recorder;
                self.recorder_rev += 1;
                self.playlists = snap.playlists;
                // Job ids restart with the daemon, so old jobs (and their songs) can't be
                // trusted; the download view refetches the list after each connect.
                self.downloads.clear();
                self.downloaded_songs.clear();
            }
            Event::StatusChanged { state } => {
                if let Some(s) = &mut self.status {
                    s.state = state;
                    if state == PlaybackState::Stopped {
                        s.position_ms = 0;
                    }
                }
            }
            Event::TrackChanged {
                index,
                song,
                duration_ms,
            } => {
                if let Some(s) = &mut self.status {
                    s.current = index;
                    s.song = song;
                    s.duration_ms = duration_ms;
                    s.position_ms = 0;
                }
                self.queue.current = index;
            }
            Event::Position { position_ms } => {
                if let Some(s) = &mut self.status {
                    s.position_ms = position_ms;
                }
            }
            Event::QueueChanged(q) => {
                if let Some(s) = &mut self.status {
                    s.current = q.current;
                }
                self.queue = q;
            }
            Event::VolumeChanged { volume } => {
                if let Some(s) = &mut self.status {
                    s.volume = volume;
                }
            }
            Event::LoopChanged { enabled } => {
                if let Some(s) = &mut self.status {
                    s.loop_on = enabled;
                }
            }
            Event::LibraryChanged {} => self.library_rev += 1,
            Event::PlaylistsChanged(list) => self.playlists = list,
            Event::SongUpdated(song) => self.update_song(&song),
            Event::DownloadProgress(job) | Event::DownloadFailed(job) => {
                self.downloads.insert(job.id, *job);
            }
            // The rescan behind it already sent `library_changed`.
            Event::DownloadFinished { job, song } => {
                if let Some(song) = song {
                    self.downloaded_songs.insert(job.id, song.id);
                }
                self.downloads.insert(job.id, *job);
            }
            // Shown by the app; nothing to store.
            Event::Error { .. } => {}
            // Provider status is not kept in the store.
            Event::ProviderChanged(_) => {}
            Event::Spectrum { bands, peaks } => self.spectrum.push(&bands, peaks, now),
            Event::EqChanged(eq) => self.eq = *eq,
            Event::AudioDevicesChanged(audio) | Event::AudioOutputChanged(audio) => {
                self.audio = audio;
            }
            Event::RecorderState(r) => {
                self.recorder = *r;
                self.recorder_rev += 1;
            }
            Event::RecorderLevel {
                left,
                right,
                elapsed_ms,
                bytes,
                dropped_frames,
            } => {
                // A late level after the stop must not bring the counter back.
                if self.recorder.state != RecorderState::Idle {
                    let r = &mut self.recorder;
                    r.elapsed_ms = elapsed_ms;
                    r.bytes = bytes;
                    r.dropped_frames = dropped_frames;
                    self.rec_levels.push(left, right, now);
                }
            }
            // The Recorder editor handles saving (plan 047 part 4).
            Event::RecorderPreview { .. }
            | Event::RecorderSaveProgress { .. }
            | Event::RecorderSaved { .. } => {}
        }
        let current = self.current_song().map(|s| s.id);
        if self
            .lyrics
            .as_ref()
            .is_some_and(|l| Some(l.song) != current)
        {
            self.lyrics = None;
        }
    }

    fn update_song(&mut self, song: &Song) {
        let same = |s: &&mut Song| s.id == song.id;
        for s in self.queue.songs.iter_mut().filter(|s| same(s)) {
            *s = song.clone();
        }
        if let Some(cur) = self.status.as_mut().and_then(|s| s.song.as_mut())
            && cur.id == song.id
        {
            *cur = song.clone();
        }
    }

    /// Replaces the jobs with a `downloads.list` reply (the snapshot has no jobs).
    pub fn set_downloads(&mut self, jobs: Vec<DownloadJob>) {
        self.downloads = jobs.into_iter().map(|j| (j.id, j)).collect();
        self.downloaded_songs
            .retain(|id, _| self.downloads.contains_key(id));
    }

    /// The position at `now`: while playing, the last known position plus the time since
    /// it was set, clamped to the duration; otherwise the last known position.
    pub fn position_now(&self, now: Instant) -> u64 {
        let Some(s) = &self.status else {
            return 0;
        };
        let mut pos = s.position_ms;
        if s.state == PlaybackState::Playing
            && let Some(at) = self.position_at
        {
            let elapsed = now.saturating_duration_since(at).as_millis();
            pos = pos.saturating_add(u64::try_from(elapsed).unwrap_or(u64::MAX));
        }
        s.duration_ms.map_or(pos, |d| pos.min(d))
    }

    /// Sets the position (an optimistic seek), restarting the estimate from `now`.
    pub fn set_position(&mut self, position_ms: u64, now: Instant) {
        if let Some(s) = &mut self.status {
            s.position_ms = position_ms;
            self.position_at = Some(now);
        }
    }

    /// The song playing (or paused/selected) now.
    pub fn current_song(&self) -> Option<&Song> {
        self.status.as_ref()?.song.as_ref()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use yamp_proto::Snapshot;

    fn song(id: i64, title: &str) -> Song {
        Song {
            id,
            path: format!("{title}.mp3"),
            title: title.into(),
            artist: None,
            album: None,
            duration_ms: Some(1000),
            year: None,
            genre: None,
            missing: false,
            play_count: 0,
            last_played: None,
            tags: vec![],
        }
    }

    fn snapshot() -> Event {
        Event::Snapshot(Box::new(Snapshot {
            status: Status {
                state: PlaybackState::Playing,
                current: Some(0),
                song: Some(song(1, "a")),
                position_ms: 300,
                duration_ms: Some(1000),
                volume: 50,
                loop_on: false,
            },
            queue: Queue {
                playlist: None,
                current: Some(0),
                songs: vec![song(1, "a"), song(2, "b")],
            },
            audio: yamp_proto::AudioStatus::default(),
            eq: yamp_proto::EqState::default(),
            recorder: yamp_proto::RecorderStatus::default(),
            playlists: vec![],
        }))
    }

    #[test]
    fn eq_state_follows_snapshot_and_eq_changed() {
        let mut st = Store::default();
        let eq = yamp_proto::EqState {
            loudness: true,
            ..Default::default()
        };
        st.apply(Event::EqChanged(Box::new(eq)));
        assert!(st.eq.loudness);
        // A snapshot replaces it (a daemon without EQ sends the default).
        st.apply(snapshot());
        assert_eq!(st.eq, yamp_proto::EqState::default());
    }

    #[test]
    fn events_before_snapshot_are_harmless() {
        let mut st = Store::default();
        st.apply(Event::Position { position_ms: 5 });
        st.apply(Event::VolumeChanged { volume: 3 });
        assert!(st.status.is_none());
    }

    #[test]
    fn snapshot_then_events_track_state() {
        let mut st = Store::default();
        st.apply(snapshot());
        st.apply(Event::Position { position_ms: 800 });
        assert_eq!(st.status.as_ref().unwrap().position_ms, 800);

        st.apply(Event::TrackChanged {
            index: Some(1),
            song: Some(song(2, "b")),
            duration_ms: Some(2000),
        });
        let s = st.status.as_ref().unwrap();
        assert_eq!(
            (s.current, s.position_ms, s.duration_ms),
            (Some(1), 0, Some(2000))
        );
        assert_eq!(st.queue.current, Some(1));

        st.apply(Event::VolumeChanged { volume: 80 });
        st.apply(Event::LoopChanged { enabled: true });
        st.apply(Event::StatusChanged {
            state: PlaybackState::Stopped,
        });
        let s = st.status.as_ref().unwrap();
        assert_eq!(
            (s.volume, s.loop_on, s.state),
            (80, true, PlaybackState::Stopped)
        );

        st.apply(Event::QueueChanged(Queue::default()));
        assert!(st.queue.songs.is_empty());
        assert_eq!(st.status.as_ref().unwrap().current, None);
    }

    #[test]
    fn position_is_estimated_while_playing() {
        let t0 = Instant::now();
        let ms = Duration::from_millis;
        let mut st = Store::default();
        assert_eq!(st.position_now(t0), 0);
        st.apply_at(snapshot(), t0); // playing at 300 of 1000
        assert_eq!(st.position_now(t0 + ms(200)), 500);
        // Clamped to the duration.
        assert_eq!(st.position_now(t0 + ms(5000)), 1000);
        // An event resets the estimate.
        st.apply_at(Event::Position { position_ms: 400 }, t0 + ms(200));
        assert_eq!(st.position_now(t0 + ms(300)), 500);
        // Pausing keeps the position reached, then it stays put.
        let paused = Event::StatusChanged {
            state: PlaybackState::Paused,
        };
        st.apply_at(paused, t0 + ms(350));
        assert_eq!(st.position_now(t0 + ms(350)), 550);
        assert_eq!(st.position_now(t0 + ms(900)), 550);
        // Resuming counts from the resume, not from the pause.
        let playing = Event::StatusChanged {
            state: PlaybackState::Playing,
        };
        st.apply_at(playing, t0 + ms(1000));
        assert_eq!(st.position_now(t0 + ms(1100)), 650);
        // An optimistic seek restarts it too.
        st.set_position(100, t0 + ms(1100));
        assert_eq!(st.position_now(t0 + ms(1150)), 150);
        // Stopped: back to 0.
        let stopped = Event::StatusChanged {
            state: PlaybackState::Stopped,
        };
        st.apply_at(stopped, t0 + ms(1200));
        assert_eq!(st.position_now(t0 + ms(1500)), 0);
    }

    #[test]
    fn song_updated_patches_queue_and_current() {
        let mut st = Store::default();
        st.apply(snapshot());
        let mut a = song(1, "a");
        a.tags = vec!["rock".into()];
        st.apply(Event::SongUpdated(a.clone()));
        assert_eq!(st.queue.songs[0], a);
        assert_eq!(st.current_song(), Some(&a));
        assert!(st.queue.songs[1].tags.is_empty());
    }

    #[test]
    fn snapshot_forgets_downloads() {
        let mut st = Store::default();
        st.downloaded_songs.insert(1, 42);
        st.set_downloads(vec![]);
        assert!(st.downloaded_songs.is_empty());
        st.downloaded_songs.insert(1, 42);
        st.apply(snapshot());
        assert!(st.downloaded_songs.is_empty() && st.downloads.is_empty());
    }

    #[test]
    fn spectrum_rises_at_once_falls_by_rate_and_goes_stale() {
        let t0 = Instant::now();
        let ms = Duration::from_millis;
        let mut b = SpectrumBars::default();
        assert_eq!(b.levels(t0), [0; SPECTRUM_BANDS], "no frame yet");
        b.push(&[200, 50], None, t0);
        let l = b.levels(t0);
        assert_eq!((l[0], l[1], l[2]), (200, 50, 0));
        // 10 fps: a band falls at most 42.5 per frame; a higher value rises at once.
        b.push(&[0, 100], None, t0 + ms(100));
        let l = b.levels(t0 + ms(100));
        assert_eq!((l[0], l[1]), (158, 100));
        // 30 fps: a third of that per frame.
        b.fps = 30;
        b.push(&[0, 100], None, t0 + ms(133));
        assert_eq!(b.levels(t0 + ms(133))[0], 143);
        // No frame for 300 ms: all zero, and the next frame starts from zero.
        assert_eq!(b.levels(t0 + ms(433)), [0; SPECTRUM_BANDS]);
        b.push(&[10], None, t0 + ms(500));
        assert_eq!(b.levels(t0 + ms(500))[..2], [10, 0]);
        // A reset keeps the rate but forgets the rest.
        b.unsupported = true;
        b.reset();
        assert_eq!((b.fps, b.unsupported, b.last_frame), (30, false, None));
    }

    #[test]
    fn spectrum_peaks_hold_then_fall_onto_the_bars() {
        let t0 = Instant::now();
        let ms = Duration::from_millis;
        let mut b = SpectrumBars::default();
        b.push(&[200], None, t0);
        assert_eq!(b.peaks(t0)[0], 200);
        // Held for 400 ms while the band falls (42.5 per frame at 10 fps).
        for i in 1..4 {
            b.push(&[0], None, t0 + ms(100 * i));
        }
        assert_eq!(b.peaks(t0 + ms(300))[0], 200);
        assert_eq!(b.levels(t0 + ms(300))[0], 73);
        // Then it falls 34 per frame (full height in 750 ms), never below the band.
        for i in 4..7 {
            b.push(&[0], None, t0 + ms(100 * i));
        }
        assert_eq!(b.peaks(t0 + ms(600))[0], 98);
        b.push(&[0], None, t0 + ms(700));
        b.push(&[190], None, t0 + ms(800));
        assert_eq!(
            b.peaks(t0 + ms(800))[0],
            190,
            "a band above the peak lifts it"
        );
        // Stale: gone, and the next frame starts over.
        assert_eq!(b.peaks(t0 + ms(1100)), [0; SPECTRUM_BANDS]);
        b.push(&[10], None, t0 + ms(1200));
        assert_eq!(b.peaks(t0 + ms(1200))[0], 10);
    }

    #[test]
    fn spectrum_events_feed_the_bars() {
        let t0 = Instant::now();
        let mut st = Store::default();
        st.apply_at(
            Event::Spectrum {
                bands: vec![7; SPECTRUM_BANDS],
                peaks: Some([90, 40]),
            },
            t0,
        );
        assert_eq!(st.spectrum.levels(t0), [7; SPECTRUM_BANDS]);
        assert_eq!(st.spectrum.channels(t0), ([90, 40], [90, 40]));
        // An older daemon sends no peaks: both channels follow the loudest band.
        let mut bands = vec![0; SPECTRUM_BANDS];
        bands[3] = 120;
        st.apply_at(Event::Spectrum { bands, peaks: None }, t0);
        assert_eq!(st.spectrum.channels(t0).0, [120, 120]);
    }

    #[test]
    fn recorder_follows_snapshot_state_and_levels() {
        let t0 = Instant::now();
        let mut st = Store::default();
        let level = |l, r, ms| Event::RecorderLevel {
            left: l,
            right: r,
            elapsed_ms: ms,
            bytes: ms * 10,
            dropped_frames: 1,
        };
        // Idle: levels are ignored.
        st.apply_at(level(100, 50, 5), t0);
        assert_eq!(st.recorder.elapsed_ms, 0);
        assert_eq!(st.rec_levels.get(t0), ([0; 2], [0; 2]));
        let rec = RecorderStatus {
            state: RecorderState::Recording,
            session_id: Some("s1".into()),
            ..Default::default()
        };
        st.apply_at(Event::RecorderState(Box::new(rec.clone())), t0);
        st.apply_at(level(100, 50, 1500), t0);
        assert_eq!(
            (
                st.recorder.elapsed_ms,
                st.recorder.bytes,
                st.recorder.dropped_frames
            ),
            (1500, 15000, 1)
        );
        assert_eq!(st.rec_levels.get(t0), ([100, 50], [100, 50]));
        // Levels fall like the spectrum's and vanish once stale.
        let ms = Duration::from_millis;
        st.apply_at(level(0, 0, 1550), t0 + ms(50));
        let (l, p) = st.rec_levels.get(t0 + ms(50));
        assert!(l[0] < 100 && p[0] == 100, "{l:?} {p:?}");
        assert_eq!(st.rec_levels.get(t0 + ms(400)), ([0; 2], [0; 2]));
        // A snapshot replaces the status.
        st.apply(snapshot());
        assert_eq!(st.recorder, RecorderStatus::default());
    }

    #[test]
    fn playlists_follow_snapshot_and_event() {
        let info = |id, name: &str| PlaylistInfo {
            id,
            name: name.into(),
            songs: 2,
            duration_ms: 2000,
            updated_ms: 0,
        };
        let mut st = Store::default();
        st.apply(Event::PlaylistsChanged(vec![info(1, "a"), info(2, "b")]));
        assert_eq!(st.playlists.len(), 2);
        // A snapshot replaces the list (an older daemon sends none).
        st.apply(snapshot());
        assert!(st.playlists.is_empty());
        let Event::Snapshot(mut snap) = snapshot() else {
            unreachable!()
        };
        snap.playlists = vec![info(3, "c")];
        st.apply(Event::Snapshot(snap));
        assert_eq!(st.playlists, vec![info(3, "c")]);
    }

    #[test]
    fn library_changes_bump_revision() {
        let mut st = Store::default();
        st.apply(Event::LibraryChanged {});
        assert_eq!(st.library_rev, 1);
    }
}
