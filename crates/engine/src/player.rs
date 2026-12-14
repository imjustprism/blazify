//! The player thread: sends playback commands to the listener's Spotify
//! device and polls what the device is doing.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc::{self, RecvTimeoutError};
use std::thread;
use std::time::{Duration, Instant};

use blazify_model::{
    ContextId, DEVICE_NAME, DeviceId, DurationMs, ImageKey, Playback, PlayingTrack, Repeat,
    TrackId, Volume,
};
use blazify_soloist::{
    ApiKey, Control, Options, PROGRAM_NAME, PlayState, Position, Soloist, SoloistError,
    SoloistEvent,
};
use blazify_spotify_web::{AccessToken, Client, Setting, Transport, WebError, credentials};

use crate::auth::Auth;
use crate::{Event, WorkError};

/// Pause between two looks at the player while a track plays.
const POLL_PLAYING: Duration = Duration::from_secs(2);
/// Pause between two looks at the player while nothing plays.
const POLL_IDLE: Duration = Duration::from_secs(6);
/// How long a device takes to act on a command before its state is worth reading.
const COMMAND_SETTLE: Duration = Duration::from_millis(350);
/// Longest pause honored from a `Retry-After`.
const MAX_RETRY_AFTER: Duration = Duration::from_mins(2);
/// How far a reported position may be from the expected one before it counts as a jump.
const POSITION_TOLERANCE_MS: u32 = 1500;
/// The pause between two looks while Soloist plays. Soloist reports every
/// change itself, so the thread only waits for commands.
const QUIET: Duration = Duration::from_hours(1);
/// Tracks queued after the first when Soloist is told to play a list itself.
const QUEUE_AHEAD: usize = 20;
/// Most tracks sent in one play request.
pub(crate) const MAX_PLAY_TRACKS: usize = 100;

/// News from the in-app player, the Spotify device inside blazify.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LocalDevice {
    /// It asks for an access token.
    TokenWanted,
    /// It is connected under this device id.
    Ready(DeviceId),
    /// It lost its connection.
    Gone,
}

/// Where Soloist lives and the key it starts with.
#[derive(Debug)]
pub(crate) struct SoloistSetup {
    /// The folder for the Soloist executable, its data and its cache.
    home: PathBuf,
    /// The listener's API key.
    api_key: ApiKey,
    /// Where Spotify publishes the Soloist build for this system.
    archive_url: &'static str,
}

impl SoloistSetup {
    /// Returns the setup for `home` when Spotify publishes Soloist for this
    /// system and the keychain holds a usable API key, else `None`.
    ///
    /// # Errors
    ///
    /// Fails when the keychain cannot be read.
    pub(crate) fn find(home: &Path) -> Result<Option<Self>, WebError> {
        let Some(archive_url) = blazify_soloist::ARCHIVE_URL else {
            return Ok(None);
        };
        let stored = credentials::load_soloist_api_key()?;
        Ok(stored
            .and_then(|text| ApiKey::parse(&text).ok())
            .map(|api_key| Self {
                home: home.to_owned(),
                api_key,
                archive_url,
            }))
    }
}

/// Says why Soloist is not running.
#[derive(Debug, thiserror::Error)]
enum SoloistStartError {
    /// The download failed.
    #[error("cannot download soloist: {0}")]
    Download(#[from] WebError),
    /// Installing or starting failed.
    #[error(transparent)]
    Soloist(#[from] SoloistError),
}

/// What Soloist is doing, kept current from its events.
#[derive(Debug)]
struct Here {
    /// Whether Soloist holds a Spotify session. Without one it takes no command.
    is_logged_in: bool,
    /// Whether Soloist is the device that plays.
    is_active: bool,
    /// The track loaded.
    track: Option<PlayingTrack>,
    /// Whether it plays.
    state: PlayState,
    /// Where in the track playback was at `taken_at`.
    position: Position,
    /// When `position` was true.
    taken_at: Instant,
    /// Shuffle and repeat.
    options: Options,
    /// The volume, `None` until Soloist says.
    volume: Option<Volume>,
}

impl Here {
    /// Returns the state before Soloist reported anything.
    fn new() -> Self {
        Self {
            is_logged_in: false,
            is_active: false,
            track: None,
            state: PlayState::Idle,
            position: Position {
                position: DurationMs::new(0),
                is_moving: false,
            },
            taken_at: Instant::now(),
            options: Options::default(),
            volume: None,
        }
    }

    /// Returns the position at `now`.
    fn position_at(&self, now: Instant) -> DurationMs {
        let elapsed = if self.position.is_moving {
            u32::try_from(now.duration_since(self.taken_at).as_millis()).unwrap_or(u32::MAX)
        } else {
            0
        };
        DurationMs::new(self.position.position.as_ms().saturating_add(elapsed))
    }

    /// Applies one event at `now`.
    fn apply(&mut self, event: SoloistEvent, now: Instant) {
        let position = match event {
            SoloistEvent::Session {
                is_logged_in,
                is_active,
            } => {
                self.is_logged_in = is_logged_in;
                self.is_active = is_active;
                return;
            }
            SoloistEvent::Active(is_active) => {
                self.is_active = is_active;
                return;
            }
            SoloistEvent::Closed => {
                self.is_logged_in = false;
                self.is_active = false;
                return;
            }
            SoloistEvent::Refused(_) => return,
            SoloistEvent::Options(options) => {
                self.options = options;
                return;
            }
            SoloistEvent::Volume(volume) => {
                self.volume = Some(volume);
                return;
            }
            SoloistEvent::Snapshot {
                track,
                state,
                position,
                is_active,
                options,
                volume,
            } => {
                self.options = options;
                self.volume = volume.or(self.volume);
                self.track = track;
                self.state = state;
                self.is_active = is_active;
                position
            }
            SoloistEvent::Track(track) => {
                self.track = track;
                Position {
                    position: DurationMs::new(0),
                    is_moving: self.position.is_moving,
                }
            }
            SoloistEvent::State(state) => {
                self.state = state;
                Position {
                    position: self.position_at(now),
                    is_moving: state == PlayState::Playing,
                }
            }
            SoloistEvent::Position(position) => position,
        };
        self.position = position;
        self.taken_at = now;
    }
}

/// Something the listener asked the player to do.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PlayerCommand {
    /// Play these tracks in order, starting with the first.
    Play(Vec<TrackId>),
    /// Play a playlist or album from one of its tracks, and on through it.
    PlayContext {
        /// The playlist or album.
        context: ContextId,
        /// The track to start with.
        start: TrackId,
    },
    /// Pause when playing, continue when paused.
    TogglePlay,
    /// Skip to the next track.
    Next,
    /// Go back to the previous track.
    Previous,
    /// Jump to this position in the track.
    Seek(DurationMs),
    /// Turn shuffle on or off.
    SetShuffle(bool),
    /// Set the repeat mode.
    SetRepeat(Repeat),
    /// Set the volume.
    SetVolume(Volume),
    /// The in-app player reported something.
    Local(LocalDevice),
    /// Soloist reported something.
    Soloist(SoloistEvent),
    /// The window was shown or hidden.
    Window(Visibility),
}

/// Whether the listener can see the window.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Visibility {
    /// At least part of the window is on screen.
    Shown,
    /// The window is minimized or fully covered.
    Hidden,
}

/// Drops every seek and every volume change but the last of each, so a
/// burst of clicks or a drag costs one request.
fn coalesce(batch: Vec<PlayerCommand>) -> Vec<PlayerCommand> {
    let is_seek = |command: &PlayerCommand| matches!(command, PlayerCommand::Seek(_));
    let is_volume = |command: &PlayerCommand| matches!(command, PlayerCommand::SetVolume(_));
    let last_seek = batch.iter().rposition(is_seek);
    let last_volume = batch.iter().rposition(is_volume);
    batch
        .into_iter()
        .enumerate()
        .filter(|(index, command)| {
            if is_seek(command) {
                Some(*index) == last_seek
            } else if is_volume(command) {
                Some(*index) == last_volume
            } else {
                true
            }
        })
        .map(|(_, command)| command)
        .collect()
}

/// Says whether polling would show nothing: the window is hidden and
/// nothing plays.
fn is_unseen_and_idle(window: Visibility, last: Option<&Playback>) -> bool {
    window == Visibility::Hidden && !last.is_some_and(|playback| playback.is_playing)
}

/// The state of the player thread.
pub(crate) struct PlayerWorker {
    /// Where the cover of the playing track is asked for.
    images: mpsc::Sender<Vec<ImageKey>>,
    /// The shared login.
    auth: Arc<Auth>,
    /// The Spotify client of this thread.
    client: Client,
    /// Where events for the UI go.
    events: async_channel::Sender<Event>,
    /// What the device was doing at the last look.
    last: Option<Playback>,
    /// What the UI was last told, with when it was observed. `None` before the first report.
    reported: Option<(Option<Playback>, Instant)>,
    /// The in-app player's device id, while it is connected.
    local: Option<DeviceId>,
    /// Whether the window is on screen. Nothing is polled for a hidden
    /// window while nothing plays.
    window: Visibility,
    /// Whether the in-app player waits for an access token.
    token_wanted: bool,
    /// Where Soloist is, until it is started. `None` when it is not installed.
    soloist_setup: Option<SoloistSetup>,
    /// The running Soloist.
    soloist: Option<Soloist>,
    /// What Soloist is doing.
    here: Here,
    /// This thread's own command queue, where Soloist's events are put.
    inbox: mpsc::Sender<PlayerCommand>,
}

impl PlayerWorker {
    /// Returns a worker that reports to `events`, plays with Soloist when
    /// `soloist_setup` is given, and takes Soloist's events through `inbox`.
    pub(crate) fn new(
        auth: Arc<Auth>,
        events: async_channel::Sender<Event>,
        soloist_setup: Option<SoloistSetup>,
        inbox: mpsc::Sender<PlayerCommand>,
        client: Client,
        images: mpsc::Sender<Vec<ImageKey>>,
    ) -> Self {
        Self {
            images,
            auth,
            client,
            events,
            last: None,
            reported: None,
            local: None,
            token_wanted: false,
            soloist_setup,
            soloist: None,
            here: Here::new(),
            window: Visibility::Shown,
            inbox,
        }
    }

    /// Asks for the cover of the track in `playback`, so the player bar can
    /// show it even when the track is in no list on screen.
    fn want_cover(&self, playback: Option<&Playback>) {
        let Some(image) = playback.and_then(|playback| playback.track.as_ref()?.image.clone())
        else {
            return;
        };
        if self.images.send(vec![image]).is_err() {
            eprintln!("blazify: the cover thread is gone, the playing cover is not fetched");
        }
    }

    /// Sends an event to the UI.
    fn emit(&self, event: Event) -> Result<(), WorkError> {
        self.events
            .send_blocking(event)
            .map_err(|_| WorkError::UiClosed)
    }

    /// Runs `send`, and when no device is active, wakes the in-app player or
    /// else the first device and runs it again.
    fn on_a_device(
        &self,
        access: &AccessToken,
        send: impl Fn(&Client) -> Result<(), WebError>,
    ) -> Result<(), WebError> {
        match send(&self.client) {
            Err(WebError::NoActiveDevice) => {}
            result => return result,
        }
        let target = if let Some(local) = &self.local {
            local.clone()
        } else {
            let devices = self.client.devices(access)?;
            let device = devices
                .iter()
                .find(|device| device.is_active)
                .or(devices.first());
            device.ok_or(WebError::NoActiveDevice)?.id.clone()
        };
        self.client.transfer(access, &target)?;
        thread::sleep(COMMAND_SETTLE);
        send(&self.client)
    }

    /// Hands the in-app player the access token it waits for, once there is a login.
    fn answer_token(&mut self) -> Result<(), WorkError> {
        if !self.token_wanted {
            return Ok(());
        }
        match self.auth.access(&self.client) {
            Ok(access) => {
                self.token_wanted = false;
                self.emit(Event::LocalToken(access))
            }
            Err(WorkError::NotConnected) => Ok(()),
            Err(error) => Err(error),
        }
    }

    /// Applies news from the in-app player.
    fn apply_local(&mut self, news: LocalDevice) -> Result<(), WorkError> {
        match news {
            LocalDevice::TokenWanted => self.token_wanted = true,
            LocalDevice::Ready(device) => self.local = Some(device),
            LocalDevice::Gone => self.local = None,
        }
        self.answer_token()
    }

    /// Downloads the current Soloist build from Spotify and puts it in its folder.
    fn install_soloist(&self, setup: &SoloistSetup) -> Result<(), SoloistStartError> {
        let archive = self.client.soloist_archive(setup.archive_url)?;
        Ok(blazify_soloist::unpack(&archive, &setup.home)?)
    }

    /// Starts Soloist, installing it first when it is missing and installing
    /// the current build when the installed one has expired.
    fn launch_soloist(&self, setup: &SoloistSetup) -> Result<Soloist, SoloistStartError> {
        if !setup.home.join(PROGRAM_NAME).is_file() {
            self.install_soloist(setup)?;
        }
        let start = || {
            let inbox = self.inbox.clone();
            Soloist::start(&setup.home, DEVICE_NAME, &setup.api_key, move |event| {
                if inbox.send(PlayerCommand::Soloist(event)).is_err() {
                    eprintln!("blazify: a soloist event came after the player thread stopped");
                }
            })
        };
        match start() {
            Err(SoloistError::Expired) => {
                self.install_soloist(setup)?;
                Ok(start()?)
            }
            started => Ok(started?),
        }
    }

    /// Starts Soloist when the listener has set it up.
    fn start_soloist(&mut self) -> Result<(), WorkError> {
        let Some(setup) = self.soloist_setup.take() else {
            return Ok(());
        };
        match self.launch_soloist(&setup) {
            Ok(soloist) => {
                self.soloist = Some(soloist);
                Ok(())
            }
            Err(error) => self.emit(Event::PlayerNotice(error.to_string())),
        }
    }

    /// Applies what Soloist reported and tells the UI what plays here.
    fn apply_soloist(&mut self, event: SoloistEvent) -> Result<(), WorkError> {
        let was_active = self.here.is_active;
        match &event {
            SoloistEvent::Session {
                is_logged_in: false,
                ..
            } => self.emit(Event::NeedsPairing)?,
            SoloistEvent::Refused(message) => {
                self.emit(Event::PlayerNotice(format!("Soloist: {message}")))?;
            }
            SoloistEvent::Closed => {
                self.soloist = None;
                self.local = None;
                self.emit(Event::PlayerNotice("Soloist stopped.".to_owned()))?;
            }
            SoloistEvent::Session { .. }
            | SoloistEvent::Snapshot { .. }
            | SoloistEvent::Track(_)
            | SoloistEvent::State(_)
            | SoloistEvent::Position(_)
            | SoloistEvent::Options(_)
            | SoloistEvent::Volume(_)
            | SoloistEvent::Active(_) => {}
        }
        let observed_at = Instant::now();
        self.here.apply(event, observed_at);
        if !self.here.is_active {
            if was_active {
                self.reported = None;
            }
            return Ok(());
        }
        let playback = Some(Playback {
            track: self.here.track.clone(),
            is_playing: self.here.state == PlayState::Playing,
            position: self.here.position_at(observed_at),
            device_name: DEVICE_NAME.to_owned(),
            device: self.local.clone(),
            shuffle: self.here.options.shuffle,
            repeat: self.here.options.repeat,
            volume: self.here.volume,
        });
        self.last.clone_from(&playback);
        self.reported = Some((playback.clone(), observed_at));
        self.want_cover(playback.as_ref());
        self.emit(Event::Playback {
            playback,
            observed_at,
        })
    }

    /// Finds Soloist's device id in Spotify's device list, once. When the
    /// list does not hold it, Soloist is asked to become the active device
    /// and the list is read again.
    fn find_soloist_device(&mut self, access: &AccessToken) -> Result<(), WebError> {
        let Some(soloist) = &self.soloist else {
            return Ok(());
        };
        if self.local.is_some() || !self.here.is_logged_in {
            return Ok(());
        }
        let named = |client: &Client| -> Result<Option<DeviceId>, WebError> {
            let devices = client.devices(access)?;
            let found = devices
                .into_iter()
                .find(|device| device.name == DEVICE_NAME);
            Ok(found.map(|device| device.id))
        };
        self.local = named(&self.client)?;
        if self.local.is_none() && soloist.send(Control::Activate).is_ok() {
            thread::sleep(COMMAND_SETTLE);
            self.local = named(&self.client)?;
        }
        Ok(())
    }

    /// Sends `control` to Soloist. A failure is shown to the listener.
    fn control_here(&self, control: Control) -> Result<(), WorkError> {
        let sent = self.soloist.as_ref().map(|soloist| soloist.send(control));
        match sent {
            Some(Err(error)) => self.emit(Event::PlayerNotice(error.to_string())),
            Some(Ok(())) | None => Ok(()),
        }
    }

    /// Says whether a list must be started through Soloist itself, because
    /// Spotify refuses Web API requests for now and Soloist has a session.
    fn must_play_here(&self) -> bool {
        self.soloist.is_some() && self.here.is_logged_in && self.client.blocked_for().is_some()
    }

    /// Has Soloist play the first of `tracks` and queue some of the rest.
    fn play_here(&self, tracks: &[TrackId]) -> Result<(), WorkError> {
        let mut tracks = tracks.iter().take(QUEUE_AHEAD + 1).cloned();
        if let Some(first) = tracks.next() {
            self.control_here(Control::Play(first))?;
        }
        tracks.try_for_each(|track| self.control_here(Control::Queue(track)))
    }

    /// Returns the Soloist command for `command` when the sound comes out of
    /// Soloist and Soloist takes this command itself.
    fn here_control(&self, command: &PlayerCommand) -> Option<Control> {
        if !self.here.is_active || self.soloist.is_none() {
            return None;
        }
        match command {
            PlayerCommand::TogglePlay => Some(self.here.state.toggled()),
            PlayerCommand::Next => Some(Control::Next),
            PlayerCommand::Previous => Some(Control::Previous),
            PlayerCommand::Seek(position) => Some(Control::Seek(*position)),
            PlayerCommand::SetShuffle(on) => Some(Control::SetShuffle(*on)),
            PlayerCommand::SetRepeat(repeat) => Some(Control::SetRepeat(*repeat)),
            PlayerCommand::SetVolume(volume) => Some(Control::SetVolume(*volume)),
            PlayerCommand::Play(_)
            | PlayerCommand::PlayContext { .. }
            | PlayerCommand::Local(_)
            | PlayerCommand::Soloist(_)
            | PlayerCommand::Window(_) => None,
        }
    }

    /// Sends one command to Spotify.
    fn execute(&mut self, command: PlayerCommand) -> Result<(), WorkError> {
        let transport = |transport| {
            let access = self.auth.access(&self.client)?;
            Ok(self.on_a_device(&access, |client| client.transport(&access, transport))?)
        };
        let setting = |setting| {
            let access = self.auth.access(&self.client)?;
            Ok(self.on_a_device(&access, |client| client.set(&access, setting))?)
        };
        if let Some(control) = self.here_control(&command) {
            return self.control_here(control);
        }
        match command {
            PlayerCommand::Local(news) => self.apply_local(news),
            PlayerCommand::Window(visibility) => {
                self.window = visibility;
                Ok(())
            }
            PlayerCommand::Soloist(event) => self.apply_soloist(event),
            PlayerCommand::Play(tracks) if self.must_play_here() => self.play_here(&tracks),
            PlayerCommand::PlayContext { start, .. } if self.must_play_here() => {
                self.play_here(&[start])
            }
            PlayerCommand::Play(tracks) => {
                let access = self.auth.access(&self.client)?;
                self.find_soloist_device(&access)?;
                let tracks = tracks.get(..MAX_PLAY_TRACKS).unwrap_or(&tracks);
                let device = self.local.as_ref();
                Ok(self.on_a_device(&access, |client| {
                    client.play_tracks(&access, tracks, device)
                })?)
            }
            PlayerCommand::PlayContext { context, start } => {
                let access = self.auth.access(&self.client)?;
                self.find_soloist_device(&access)?;
                let device = self.local.as_ref();
                Ok(self.on_a_device(&access, |client| {
                    client.play_context(&access, &context, &start, device)
                })?)
            }
            PlayerCommand::Seek(position) => {
                let access = self.auth.access(&self.client)?;
                Ok(self.on_a_device(&access, |client| client.seek(&access, position))?)
            }
            PlayerCommand::TogglePlay
                if self
                    .last
                    .as_ref()
                    .is_some_and(|playback| playback.is_playing) =>
            {
                transport(Transport::Pause)
            }
            PlayerCommand::TogglePlay => transport(Transport::Resume),
            PlayerCommand::Next => transport(Transport::Next),
            PlayerCommand::SetShuffle(on) => setting(Setting::Shuffle(on)),
            PlayerCommand::SetRepeat(repeat) => setting(Setting::Repeat(repeat)),
            PlayerCommand::SetVolume(volume) => setting(Setting::Volume(volume)),
            PlayerCommand::Previous => transport(Transport::Previous),
        }
    }

    /// Reads what the device is doing and tells the UI.
    fn poll(&mut self) -> Result<(), WorkError> {
        self.answer_token()?;
        let access = self.auth.access(&self.client)?;
        let playback = self.client.playback(&access)?;
        self.last.clone_from(&playback);
        let observed_at = Instant::now();
        if !self.is_news(playback.as_ref(), observed_at) {
            return Ok(());
        }
        self.reported = Some((playback.clone(), observed_at));
        self.want_cover(playback.as_ref());
        self.emit(Event::Playback {
            playback,
            observed_at,
        })
    }

    /// Says whether `playback` differs from what the UI can work out itself
    /// from the last report: another track, device or play state, or a
    /// position that is not where the clock puts it.
    fn is_news(&self, playback: Option<&Playback>, observed_at: Instant) -> bool {
        let Some((reported, reported_at)) = &self.reported else {
            return true;
        };
        let (Some(old), Some(new)) = (reported.as_ref(), playback) else {
            return reported.is_some() != playback.is_some();
        };
        let elapsed = if old.is_playing {
            u32::try_from(observed_at.duration_since(*reported_at).as_millis()).unwrap_or(u32::MAX)
        } else {
            0
        };
        let expected = old.position.as_ms().saturating_add(elapsed);
        old.track != new.track
            || old.is_playing != new.is_playing
            || old.device != new.device
            || old.shuffle != new.shuffle
            || old.repeat != new.repeat
            || old.volume != new.volume
            || expected.abs_diff(new.position.as_ms()) > POSITION_TOLERANCE_MS
    }

    /// Turns a failure into what the thread does next: the pause before the
    /// next look, or `None` when the UI is gone.
    fn after(&self, result: Result<(), WorkError>) -> Option<Duration> {
        let playing = self
            .last
            .as_ref()
            .is_some_and(|playback| playback.is_playing);
        let usual = if playing { POLL_PLAYING } else { POLL_IDLE };
        match result {
            Ok(()) | Err(WorkError::NotConnected) => Some(usual),
            Err(WorkError::UiClosed) => None,
            Err(WorkError::Web(WebError::RateLimited { retry_after })) => {
                Some(retry_after.duration().min(MAX_RETRY_AFTER).max(usual))
            }
            Err(WorkError::Web(WebError::LoginExpired)) => {
                self.auth.expire_access();
                Some(usual)
            }
            Err(error @ (WorkError::Web(_) | WorkError::Store(_))) => self
                .emit(Event::PlayerNotice(error.to_string()))
                .ok()
                .map(|()| usual),
        }
    }

    /// Runs until the engine or the UI is gone.
    pub(crate) fn run(mut self, commands: &mpsc::Receiver<PlayerCommand>) {
        if matches!(self.start_soloist(), Err(WorkError::UiClosed)) {
            return;
        }
        let mut pause = Duration::ZERO;
        loop {
            match commands.recv_timeout(pause) {
                Ok(first) => {
                    let mut batch = vec![first];
                    batch.extend(commands.try_iter());
                    for command in coalesce(batch) {
                        let sent = self.execute(command);
                        if self.after(sent).is_none() {
                            return;
                        }
                    }
                    self.reported = None;
                    pause = COMMAND_SETTLE;
                    continue;
                }
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => return,
            }
            if self.here.is_active || is_unseen_and_idle(self.window, self.last.as_ref()) {
                pause = QUIET;
                continue;
            }
            let polled = self.poll();
            let Some(next_pause) = self.after(polled) else {
                return;
            };
            pause = next_pause;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn polling_rests_only_while_hidden_and_not_playing() {
        let playback = |is_playing| Playback {
            track: None,
            is_playing,
            position: DurationMs::new(0),
            device_name: DEVICE_NAME.to_owned(),
            device: None,
            shuffle: false,
            repeat: Repeat::Off,
            volume: None,
        };
        let (playing, paused) = (playback(true), playback(false));
        assert!(is_unseen_and_idle(Visibility::Hidden, None));
        assert!(is_unseen_and_idle(Visibility::Hidden, Some(&paused)));
        assert!(!is_unseen_and_idle(Visibility::Hidden, Some(&playing)));
        assert!(!is_unseen_and_idle(Visibility::Shown, None));
        assert!(!is_unseen_and_idle(Visibility::Shown, Some(&paused)));
    }

    #[test]
    fn only_the_last_seek_of_a_burst_is_kept() {
        let seek = |ms| PlayerCommand::Seek(DurationMs::new(ms));
        assert_eq!(
            coalesce(vec![
                seek(1),
                PlayerCommand::Next,
                seek(2),
                seek(3),
                PlayerCommand::TogglePlay
            ]),
            vec![PlayerCommand::Next, seek(3), PlayerCommand::TogglePlay]
        );
        assert_eq!(
            coalesce(vec![PlayerCommand::Next]),
            vec![PlayerCommand::Next]
        );
    }

    #[test]
    fn the_position_here_follows_the_clock_only_while_playing() {
        let start = Instant::now();
        let later = |ms| start + Duration::from_millis(ms);
        let mut here = Here::new();
        here.apply(
            SoloistEvent::Snapshot {
                track: None,
                state: PlayState::Playing,
                position: Position {
                    position: DurationMs::new(10_000),
                    is_moving: true,
                },
                is_active: true,
                options: Options::default(),
                volume: None,
            },
            start,
        );
        assert_eq!(here.position_at(later(2_000)), DurationMs::new(12_000));
        here.apply(SoloistEvent::State(PlayState::Paused), later(3_000));
        assert_eq!(here.position_at(later(9_000)), DurationMs::new(13_000));
        here.apply(SoloistEvent::State(PlayState::Playing), later(9_000));
        here.apply(SoloistEvent::Track(None), later(10_000));
        assert_eq!(here.position_at(later(10_500)), DurationMs::new(500));
        here.apply(SoloistEvent::Closed, later(11_000));
        assert!(!here.is_active);
    }

    #[test]
    fn only_the_last_volume_of_a_drag_is_kept() {
        let volume = |percent| PlayerCommand::SetVolume(Volume::from_percent(percent));
        assert_eq!(
            coalesce(vec![
                volume(10),
                PlayerCommand::SetShuffle(true),
                volume(20),
                PlayerCommand::Seek(DurationMs::new(5)),
                volume(30),
            ]),
            vec![
                PlayerCommand::SetShuffle(true),
                PlayerCommand::Seek(DurationMs::new(5)),
                volume(30)
            ]
        );
    }
}
