//! The root view: holds what the engine last reported and draws the window.

use std::cell::Cell;
use std::collections::HashSet;
use std::ops::Range;
use std::path::Path;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use blazify_engine::{Command, Engine, Event, LocalDevice, PlayerCommand, Status, Visibility};
use blazify_model::{
    ClientId, CollectionId, DEVICE_NAME, DeviceId, DurationMs, ImageKey, Playback, PlayingTrack,
    Repeat, TrackId, Volume,
};
use blazify_sdk_host::{Host, HostError, HostEvent};
use gpui::{
    Bounds, ClickEvent, Context, Div, Empty, Entity, FocusHandle, FontWeight, KeyBinding,
    MouseButton, MouseDownEvent, MouseMoveEvent, ObjectFit, Pixels, SharedString, Stateful,
    StyleRefinement, Subscription, Svg, Task, UniformListScrollHandle, WeakEntity, Window,
    WindowVisibility, canvas, div, img, prelude::*, px, relative, rgb, svg, uniform_list,
};

mod overlay;
mod scroll;

use crate::cover_cache::CoverCache;
use crate::rows::{self, Cover, Library, Row, SidebarItem};
use crate::theme;

/// Asset path of the logo.
pub(crate) const LOGO: &str = "logo.svg";
/// Asset path of the play icon.
pub(crate) const ICON_PLAY: &str = "icons/play.svg";
/// Asset path of the pause icon.
pub(crate) const ICON_PAUSE: &str = "icons/pause.svg";
/// Asset path of the next icon.
pub(crate) const ICON_NEXT: &str = "icons/next.svg";
/// Asset path of the previous icon.
pub(crate) const ICON_PREVIOUS: &str = "icons/previous.svg";
/// Asset path of the shuffle icon.
pub(crate) const ICON_SHUFFLE: &str = "icons/shuffle.svg";
/// Asset path of the repeat icon.
pub(crate) const ICON_REPEAT: &str = "icons/repeat.svg";
/// Asset path of the repeat-one-track icon.
pub(crate) const ICON_REPEAT_ONE: &str = "icons/repeat-one.svg";
/// Asset path of the loud volume icon.
pub(crate) const ICON_VOLUME: &str = "icons/volume.svg";
/// Asset path of the quiet volume icon.
pub(crate) const ICON_VOLUME_LOW: &str = "icons/volume-low.svg";
/// Asset path of the muted volume icon.
pub(crate) const ICON_VOLUME_MUTED: &str = "icons/volume-muted.svg";
/// Asset path of the heart that marks the liked songs.
pub(crate) const ICON_HEART: &str = "icons/heart.svg";
/// Asset path of the settings icon.
pub(crate) const ICON_SETTINGS: &str = "icons/settings.svg";
/// Asset path of the close icon.
pub(crate) const ICON_CLOSE: &str = "icons/close.svg";
/// Asset path of the sync icon.
pub(crate) const ICON_SYNC: &str = "icons/sync.svg";
/// Asset path of the folder icon.
pub(crate) const ICON_FOLDER: &str = "icons/folder.svg";
/// Asset path of the phone icon.
pub(crate) const ICON_PHONE: &str = "icons/phone.svg";
/// Asset path of the check icon.
pub(crate) const ICON_CHECK: &str = "icons/check.svg";
/// Asset path of the keyboard icon.
pub(crate) const ICON_KEYBOARD: &str = "icons/keyboard.svg";
/// Asset path of the playback device icon.
pub(crate) const ICON_DEVICE: &str = "icons/device.svg";
/// The key context of the window, which the key bindings apply in.
const KEY_CONTEXT: &str = "Blazify";
/// How far one volume key moves the volume, in percent.
const VOLUME_STEP_PERCENT: i16 = 10;
/// Volumes below this, in percent, show the quiet volume icon.
const LOW_VOLUME_PERCENT: u8 = 50;
/// The step of the shown position, in milliseconds. The progress bar is
/// redrawn when the position crosses one.
const PROGRESS_STEP_MS: u32 = 1000;
/// Most tracks queued behind the one the listener starts.
const QUEUE_LEN: usize = 100;
/// How long engine reports are ignored after the listener seeks or pauses,
/// so a report from before the action does not undo it on screen.
const REPORT_HOLD: Duration = Duration::from_millis(1200);
/// Events the in-app player may leave unread.
const HOST_EVENT_QUEUE_LEN: usize = 64;
/// Longest wait between a cover arriving on disk and the window showing it.
/// Covers arrive one by one, and one redraw per cover would redraw all the time.
const COVER_FLUSH: Duration = Duration::from_millis(100);
/// The name of the liked songs.
const LIKED_SONGS: &str = "Liked Songs";
/// Clicks on a row that start it.
const PLAY_CLICK_COUNT: usize = 2;
/// Widest the progress bar grows, in pixels.
const PROGRESS_MAX_WIDTH: f32 = 640.0;
/// Edge of the icon in the large play button, in pixels.
const HERO_ICON: f32 = 22.0;
/// What a listener does once when the build carries no client id.
const SETUP_STEPS: [&str; 3] = [
    "1. Create an app at developer.spotify.com/dashboard",
    "2. Add the redirect URI http://127.0.0.1:8898/callback",
    "3. Copy its client id, then press Connect",
];

gpui::actions!(
    blazify,
    [
        /// Pauses or continues playback.
        TogglePlay,
        /// Skips to the next track.
        NextTrack,
        /// Goes back to the previous track.
        PreviousTrack,
        /// Turns the volume up one step.
        VolumeUp,
        /// Turns the volume down one step.
        VolumeDown,
        /// Mutes, or brings the volume back.
        ToggleMute,
        /// Turns shuffle on or off.
        ToggleShuffle,
        /// Moves repeat to its next mode.
        CycleRepeat,
        /// Opens the settings.
        OpenSettings,
        /// Closes the open dialog.
        CloseDialog,
    ]
);

/// A keyboard shortcut, with the words the settings show for it.
struct Shortcut {
    /// The keys, as gpui writes them.
    keys: &'static str,
    /// What the shortcut does, for the listener.
    label: &'static str,
    /// Binds the keys to the shortcut's action in a key context.
    bind: fn(&'static str, Option<&str>) -> KeyBinding,
}

/// The window's keyboard shortcuts, the ones Spotify's desktop app uses.
const SHORTCUTS: [Shortcut; 9] = [
    Shortcut {
        keys: "space",
        label: "Play or pause",
        bind: |keys, context| KeyBinding::new(keys, TogglePlay, context),
    },
    Shortcut {
        keys: "ctrl-right",
        label: "Next",
        bind: |keys, context| KeyBinding::new(keys, NextTrack, context),
    },
    Shortcut {
        keys: "ctrl-left",
        label: "Previous",
        bind: |keys, context| KeyBinding::new(keys, PreviousTrack, context),
    },
    Shortcut {
        keys: "ctrl-s",
        label: "Shuffle",
        bind: |keys, context| KeyBinding::new(keys, ToggleShuffle, context),
    },
    Shortcut {
        keys: "ctrl-up",
        label: "Volume up",
        bind: |keys, context| KeyBinding::new(keys, VolumeUp, context),
    },
    Shortcut {
        keys: "ctrl-down",
        label: "Volume down",
        bind: |keys, context| KeyBinding::new(keys, VolumeDown, context),
    },
    Shortcut {
        keys: "ctrl-shift-down",
        label: "Mute",
        bind: |keys, context| KeyBinding::new(keys, ToggleMute, context),
    },
    Shortcut {
        keys: "ctrl-r",
        label: "Repeat",
        bind: |keys, context| KeyBinding::new(keys, CycleRepeat, context),
    },
    Shortcut {
        keys: "ctrl-,",
        label: "Settings",
        bind: |keys, context| KeyBinding::new(keys, OpenSettings, context),
    },
];

/// Returns the window's key bindings.
pub(crate) fn key_bindings() -> Vec<KeyBinding> {
    SHORTCUTS
        .iter()
        .map(|shortcut| (shortcut.bind)(shortcut.keys, Some(KEY_CONTEXT)))
        .chain([KeyBinding::new("escape", CloseDialog, Some(KEY_CONTEXT))])
        .collect()
}

/// Returns keys as gpui writes them the way people read them: `ctrl-s` as `Ctrl+S`.
fn shown_keys(keys: &str) -> SharedString {
    keys.split('-')
        .map(|key| {
            let mut letters = key.chars();
            letters.next().map_or_else(String::new, |first| {
                first.to_uppercase().chain(letters).collect()
            })
        })
        .collect::<Vec<_>>()
        .join("+")
        .into()
}

/// What the listener is dragging in the player bar.
#[derive(Debug, Clone, Copy)]
enum Drag {
    /// The progress bar, now at this position.
    Progress(DurationMs),
    /// The volume slider, now at this volume.
    Volume(Volume),
}

/// What the device is doing, with the moment it was observed.
#[derive(Debug)]
struct NowPlaying {
    /// The device's state.
    playback: Playback,
    /// When that state was true.
    observed_at: Instant,
    /// The cover of the playing track.
    cover: Option<Cover>,
}

impl NowPlaying {
    /// Returns the position right now: the observed one plus the time since, while playing.
    fn position(&self) -> DurationMs {
        let Some(track) = &self.playback.track else {
            return DurationMs::new(0);
        };
        let observed = self.playback.position.as_ms();
        if !self.playback.is_playing {
            return DurationMs::new(observed.min(track.duration.as_ms()));
        }
        let elapsed = u32::try_from(self.observed_at.elapsed().as_millis()).unwrap_or(u32::MAX);
        DurationMs::new(observed.saturating_add(elapsed).min(track.duration.as_ms()))
    }
}

/// A part of the window that is drawn and cached on its own, so that a
/// change in one part does not redraw the others.
#[derive(Debug, Clone, Copy)]
enum Part {
    /// The sidebar.
    Sidebar,
    /// The heading and the track list.
    Main,
    /// The player bar.
    Player,
    /// The dialog over everything, when one is open.
    Overlay,
}

/// The view of one part of the window. It draws what [`Root`] holds.
#[derive(Debug)]
struct Region {
    /// The view that holds the state.
    root: WeakEntity<Root>,
    /// Which part this view draws.
    part: Part,
}

impl Render for Region {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
        let part = self.part;
        self.root
            .update(cx, |root, cx| root.region(part, cx).into_any_element())
            .unwrap_or_else(|_| Empty.into_any_element())
    }
}

/// A hold on playback reports after a command.
#[derive(Debug)]
struct Hold {
    /// Reports observed before this moment are held.
    until: Instant,
    /// The newest held report and when it was observed.
    latest: Option<(Option<Playback>, Instant)>,
    /// Shows the newest held report when the hold ends.
    _release: Task<()>,
}

/// The root view of the window.
#[derive(Debug)]
pub(crate) struct Root {
    /// The handle commands go through.
    engine: Engine,
    /// The client id this build carries, when it was built with one.
    built_in_client_id: Option<ClientId>,
    /// The tracks on screen, those of `view`.
    library: Arc<Library>,
    /// The liked songs, kept so that going back to them is instant.
    liked: Arc<Library>,
    /// The collection on screen.
    view: CollectionId,
    /// The name of the collection on screen.
    view_title: SharedString,
    /// The listener's playlists and saved albums.
    collections: Vec<SidebarItem>,
    /// The library's last reported status.
    status: Status,
    /// A message about the listener's last action or a failed command.
    notice: Option<SharedString>,
    /// The selected track.
    selected: Option<TrackId>,
    /// What the device is doing, `None` when no device is active.
    now_playing: Option<NowPlaying>,
    /// The covers on disk.
    covers_ready: HashSet<ImageKey>,
    /// The decoded covers, bounded so long lists do not pile them up.
    cover_cache: Entity<CoverCache>,
    /// Redraws the progress bar while a track plays. Dropped to stop.
    progress_ticker: Option<Task<()>>,
    /// Where the progress bar was last drawn, for seeking by click.
    progress_bounds: Rc<Cell<Bounds<Pixels>>>,
    /// The in-app player, `None` when the system webview could not start.
    host: Option<Host>,
    /// The in-app player's device id, while it is connected.
    local_device: Option<DeviceId>,
    /// The hold on playback reports after a command, while one runs.
    hold: Option<Hold>,
    /// What the listener drags in the player bar, `None` when nothing.
    drag: Option<Drag>,
    /// Where the volume slider was last drawn.
    volume_bounds: Rc<Cell<Bounds<Pixels>>>,
    /// The volume to go back to when the listener unmutes.
    unmuted_volume: Volume,
    /// The focus of the window, which the key bindings need.
    focus: FocusHandle,
    /// Whether the start dialog is done: Blazify became the playing device,
    /// or the listener chose to go on without it.
    device_ready: bool,
    /// Whether the settings dialog is open.
    settings_open: bool,
    /// The scroll position of the track list.
    track_scroll: UniformListScrollHandle,
    /// Where the track list was last drawn.
    list_bounds: Rc<Cell<Bounds<Pixels>>>,
    /// Where on the scrollbar thumb the pointer holds it, while it is dragged.
    thumb_grab: Option<Pixels>,
    /// The middle-button autoscroll under way.
    autoscroll: Option<scroll::Autoscroll>,
    /// Moves the list while autoscroll is under way. Dropped to stop.
    autoscroll_ticker: Option<Task<()>>,
    /// The view of the sidebar.
    sidebar_region: Entity<Region>,
    /// The view of the heading and the track list.
    main_region: Entity<Region>,
    /// The view of the player bar.
    player_region: Entity<Region>,
    /// The view of the dialog, apart so that its animation redraws nothing else.
    overlay_region: Entity<Region>,
    /// Shows the covers that arrived since the last redraw. `None` when none are waiting.
    cover_flush: Option<Task<()>>,
    /// Keeps the parts redrawn whenever this view is notified.
    _redraw_parts: Subscription,
    /// Tells the engine when the window is shown or hidden.
    _window_visibility: Subscription,
}

impl Root {
    /// Builds the root view and starts the bridge that applies engine events.
    pub(crate) fn new(
        engine: Engine,
        built_in_client_id: Option<ClientId>,
        window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) -> Self {
        let focus = cx.focus_handle();
        window.focus(&focus, cx);
        let (host, notice) = if engine.plays_with_soloist() {
            (None, None)
        } else {
            Self::start_host(&engine, window, cx)
        };
        let region = |part, cx: &mut Context<'_, Self>| {
            let root = cx.weak_entity();
            cx.new(|_| Region { root, part })
        };
        Self::start_bridge(&engine, cx);
        Self {
            engine,
            built_in_client_id,
            library: Arc::default(),
            liked: Arc::default(),
            view: CollectionId::Liked,
            view_title: LIKED_SONGS.into(),
            collections: Vec::new(),
            status: Status::Disconnected,
            notice,
            selected: None,
            now_playing: None,
            covers_ready: HashSet::new(),
            cover_cache: cx.new(|_| CoverCache::default()),
            progress_ticker: None,
            progress_bounds: Rc::default(),
            host,
            local_device: None,
            hold: None,
            drag: None,
            volume_bounds: Rc::default(),
            unmuted_volume: Volume::MAX,
            focus,
            device_ready: false,
            settings_open: false,
            track_scroll: UniformListScrollHandle::new(),
            list_bounds: Rc::default(),
            thumb_grab: None,
            autoscroll: None,
            autoscroll_ticker: None,
            sidebar_region: region(Part::Sidebar, cx),
            main_region: region(Part::Main, cx),
            player_region: region(Part::Player, cx),
            overlay_region: region(Part::Overlay, cx),
            cover_flush: None,
            _window_visibility: cx.observe_window_visibility(window, Self::tell_visibility),
            _redraw_parts: cx.observe_self(|this, cx| {
                for part in [Part::Sidebar, Part::Main, Part::Player, Part::Overlay] {
                    this.redraw(part, cx);
                }
            }),
        }
    }

    /// Starts the one task that carries engine events to this view. Track
    /// lists are shaped into rows off the UI thread, and only for the liked
    /// songs and the list on screen.
    fn start_bridge(engine: &Engine, cx: &mut Context<'_, Self>) {
        let events = engine.events();
        let image_folder: Arc<Path> = Arc::from(engine.image_folder());
        cx.spawn(async move |this, cx| {
            while let Ok(event) = events.recv().await {
                let (collection, tracks) = match event {
                    Event::Library(tracks) => (CollectionId::Liked, tracks),
                    Event::Tracks { context, tracks } => (CollectionId::Context(context), tracks),
                    other @ (Event::Status(_)
                    | Event::OpenBrowser(_)
                    | Event::Playback { .. }
                    | Event::PlayerNotice(_)
                    | Event::NeedsPairing
                    | Event::ImagesReady(_)
                    | Event::Collections(_)
                    | Event::LocalToken(_)) => {
                        if this.update(cx, |this, cx| this.apply(other, cx)).is_err() {
                            break;
                        }
                        continue;
                    }
                };
                let Ok(is_wanted) = this.update(cx, |this, _| {
                    collection == CollectionId::Liked || collection == this.view
                }) else {
                    break;
                };
                if !is_wanted {
                    continue;
                }
                let folder = Arc::clone(&image_folder);
                let now = SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .map_or(0, |since_epoch| since_epoch.as_secs());
                let library = cx
                    .background_spawn(async move { rows::shape(&tracks, now, &folder) })
                    .await;
                let applied = this.update(cx, |this, cx| {
                    let library = Arc::new(library);
                    if collection == CollectionId::Liked {
                        this.liked = Arc::clone(&library);
                    }
                    if collection == this.view {
                        this.library = library;
                    }
                    cx.notify();
                });
                if applied.is_err() {
                    break;
                }
            }
        })
        .detach();
    }

    /// Tells the engine whether the window is on screen.
    fn tell_visibility(
        &mut self,
        visibility: WindowVisibility,
        _: &mut Window,
        _: &mut Context<'_, Self>,
    ) {
        let visibility = match visibility {
            WindowVisibility::Visible => Visibility::Shown,
            WindowVisibility::Hidden => Visibility::Hidden,
        };
        self.engine
            .send(Command::Player(PlayerCommand::Window(visibility)));
    }

    /// Draws one part of the window.
    fn region(&self, part: Part, cx: &mut Context<'_, Self>) -> Div {
        match part {
            Part::Sidebar => self.sidebar(cx),
            Part::Main => self.main_area(cx),
            Part::Player => self.player_bar(cx),
            Part::Overlay => div().children(self.overlay(cx)),
        }
        .size_full()
    }

    /// Redraws one part of the window and leaves the others cached.
    fn redraw(&self, part: Part, cx: &mut Context<'_, Self>) {
        let region = match part {
            Part::Sidebar => &self.sidebar_region,
            Part::Main => &self.main_region,
            Part::Player => &self.player_region,
            Part::Overlay => &self.overlay_region,
        };
        region.update(cx, |_, cx| cx.notify());
    }

    /// Starts the in-app player and the task that applies what it reports.
    ///
    /// Returns the player, or the message to show when it could not start.
    ///
    /// It must run before this view starts any other task. Creating the
    /// system webview runs the window's message loop until the webview is
    /// ready, and a task of this view run from inside that loop would reach
    /// for the app state while this call still holds it.
    fn start_host(
        engine: &Engine,
        window: &Window,
        cx: &mut Context<'_, Self>,
    ) -> (Option<Host>, Option<SharedString>) {
        let (sender, receiver) = async_channel::bounded(HOST_EVENT_QUEUE_LEN);
        let started = Host::start(window, engine.player_profile_folder(), move |event| {
            if sender.try_send(event).is_err() {
                eprintln!("blazify: an in-app player event was dropped");
            }
        });
        cx.spawn(async move |this, cx| {
            while let Ok(event) = receiver.recv().await {
                if this
                    .update(cx, |this, cx| this.apply_host(event, cx))
                    .is_err()
                {
                    break;
                }
            }
        })
        .detach();
        match started {
            Ok(host) => (Some(host), None),
            Err(error) => (None, Some(SharedString::from(error.to_string()))),
        }
    }

    /// Applies what the in-app player reported.
    fn apply_host(&mut self, event: HostEvent, cx: &mut Context<'_, Self>) {
        let news = match event {
            HostEvent::TokenWanted => LocalDevice::TokenWanted,
            HostEvent::Ready(device) => {
                self.local_device = Some(device.clone());
                self.device_ready = true;
                LocalDevice::Ready(device)
            }
            HostEvent::NotReady => {
                self.local_device = None;
                LocalDevice::Gone
            }
            HostEvent::Failed(message) => {
                self.notice = Some(message.into());
                cx.notify();
                return;
            }
        };
        self.engine
            .send(Command::Player(PlayerCommand::Local(news)));
        cx.notify();
    }

    /// Says whether the sound comes out of the in-app player.
    fn plays_here(&self) -> bool {
        let playing_on = self
            .now_playing
            .as_ref()
            .and_then(|now| now.playback.device.as_ref());
        self.local_device.is_some() && playing_on == self.local_device.as_ref()
    }

    /// Runs a playback action: directly on the in-app player when the sound
    /// comes out of it, else through Spotify to the device that plays.
    fn control(
        &mut self,
        local: impl FnOnce(&Host) -> Result<(), HostError>,
        remote: PlayerCommand,
        cx: &mut Context<'_, Self>,
    ) {
        self.hold_reports(cx);
        match self.host.as_ref().filter(|_| self.plays_here()) {
            Some(host) => {
                if let Err(error) = local(host) {
                    self.notice = Some(SharedString::from(error.to_string()));
                }
            }
            None => self.send_player(remote, cx),
        }
    }

    /// Sends `command` to the engine and holds back reports from before it.
    fn send_player(&mut self, command: PlayerCommand, cx: &mut Context<'_, Self>) {
        self.hold_reports(cx);
        self.engine.send(Command::Player(command));
    }

    /// Changes the shown playback state at once, before the device confirms it.
    fn predict(&mut self, change: impl FnOnce(&mut Playback), cx: &mut Context<'_, Self>) {
        if let Some(now) = self.now_playing.as_mut() {
            change(&mut now.playback);
        }
        self.redraw(Part::Player, cx);
    }

    /// Turns shuffle on or off.
    fn toggle_shuffle(&mut self, cx: &mut Context<'_, Self>) {
        let shuffle = !self
            .now_playing
            .as_ref()
            .is_some_and(|now| now.playback.shuffle);
        self.predict(|playback| playback.shuffle = shuffle, cx);
        self.redraw(Part::Main, cx);
        self.send_player(PlayerCommand::SetShuffle(shuffle), cx);
    }

    /// Moves repeat to its next mode.
    fn cycle_repeat(&mut self, cx: &mut Context<'_, Self>) {
        let repeat = self
            .now_playing
            .as_ref()
            .map_or(Repeat::Off, |now| now.playback.repeat)
            .next();
        self.predict(|playback| playback.repeat = repeat, cx);
        self.send_player(PlayerCommand::SetRepeat(repeat), cx);
    }

    /// Returns the volume on screen, `None` when the device does not report one.
    fn volume(&self) -> Option<Volume> {
        if let Some(Drag::Volume(volume)) = self.drag {
            return Some(volume);
        }
        self.now_playing.as_ref()?.playback.volume
    }

    /// Sets the volume.
    fn set_volume(&mut self, volume: Volume, cx: &mut Context<'_, Self>) {
        if !volume.is_muted() {
            self.unmuted_volume = volume;
        }
        self.predict(|playback| playback.volume = Some(volume), cx);
        self.send_player(PlayerCommand::SetVolume(volume), cx);
    }

    /// Mutes, or brings back the volume from before muting.
    fn toggle_mute(&mut self, cx: &mut Context<'_, Self>) {
        let muted = self.volume().is_some_and(Volume::is_muted);
        let volume = if muted {
            self.unmuted_volume
        } else {
            Volume::MUTED
        };
        self.set_volume(volume, cx);
    }

    /// Moves the volume by `delta` percent.
    fn nudge_volume(&mut self, delta: i16, cx: &mut Context<'_, Self>) {
        let volume = self.volume().unwrap_or(self.unmuted_volume).moved_by(delta);
        self.set_volume(volume, cx);
    }

    /// Applies one engine event that needs no background work.
    fn apply(&mut self, event: Event, cx: &mut Context<'_, Self>) {
        match event {
            Event::Library(_) | Event::Tracks { .. } => {}
            Event::Collections(collections) => {
                self.collections =
                    rows::shape_collections(&collections, self.engine.image_folder());
            }
            Event::Status(status) => self.status = status,
            Event::OpenBrowser(url) => cx.open_url(&url),
            Event::PlayerNotice(message) => self.notice = Some(message.into()),
            Event::NeedsPairing => self.device_ready = false,
            Event::ImagesReady(keys) => {
                self.covers_ready.extend(keys);
                self.flush_covers_soon(cx);
                return;
            }
            Event::LocalToken(token) => {
                let delivered = self
                    .host
                    .as_ref()
                    .map(|host| host.deliver_token(token.expose()));
                if let Some(Err(error)) = delivered {
                    self.notice = Some(SharedString::from(error.to_string()));
                }
            }
            Event::Playback {
                playback,
                observed_at,
            } => {
                if playback
                    .as_ref()
                    .is_some_and(|playback| playback.device_name == DEVICE_NAME)
                {
                    self.device_ready = true;
                }
                if let Some(hold) = self.hold.as_mut()
                    && observed_at < hold.until
                {
                    hold.latest = Some((playback, observed_at));
                    return;
                }
                self.show_playback(playback, observed_at, cx);
                return;
            }
        }
        cx.notify();
    }

    /// Returns the cover a list on screen shows for `track`, which is often on
    /// disk already. Runs once per playback report, not per frame.
    fn listed_cover(&self, track: &TrackId) -> Option<Cover> {
        [&self.library, &self.liked]
            .into_iter()
            .find_map(|library| library.rows.iter().find(|row| &row.id == track))
            .and_then(|row| row.cover.clone())
    }

    /// Shows a playback report: the track, its cover and where it stands.
    fn show_playback(
        &mut self,
        playback: Option<Playback>,
        observed_at: Instant,
        cx: &mut Context<'_, Self>,
    ) {
        let playing_before = self.playing_id().cloned();
        let shuffle_before = self.now_playing.as_ref().map(|now| now.playback.shuffle);
        if let Some(volume) = playback
            .as_ref()
            .and_then(|playback| playback.volume)
            .filter(|volume| !volume.is_muted())
        {
            self.unmuted_volume = volume;
        }
        let cover = playback
            .as_ref()
            .and_then(|playback| playback.track.as_ref())
            .and_then(|track| {
                self.listed_cover(&track.id).or_else(|| {
                    let key = track.image.clone()?;
                    Some(Cover::new(key, self.engine.image_folder()))
                })
            });
        self.set_now_playing(
            playback.map(|playback| NowPlaying {
                playback,
                observed_at,
                cover,
            }),
            cx,
        );
        let shuffle_now = self.now_playing.as_ref().map(|now| now.playback.shuffle);
        if playing_before.as_ref() != self.playing_id() || shuffle_before != shuffle_now {
            self.redraw(Part::Main, cx);
        }
        self.redraw(Part::Player, cx);
    }

    /// Holds back playback reports for a moment, so a report from before a
    /// command does not undo what the screen already shows. The newest held
    /// report is shown when the hold ends.
    fn hold_reports(&mut self, cx: &mut Context<'_, Self>) {
        let release = cx.spawn(async move |this, cx| {
            cx.background_executor().timer(REPORT_HOLD).await;
            this.update(cx, Self::release_reports).unwrap_or_default();
        });
        self.hold = Some(Hold {
            until: Instant::now() + REPORT_HOLD,
            latest: None,
            _release: release,
        });
    }

    /// Ends the hold and shows the newest report that came during it.
    fn release_reports(&mut self, cx: &mut Context<'_, Self>) {
        if let Some(Hold {
            latest: Some((playback, observed_at)),
            ..
        }) = self.hold.take()
        {
            self.show_playback(playback, observed_at, cx);
        }
    }

    /// Redraws the window once, a moment from now, for all covers that arrive until then.
    fn flush_covers_soon(&mut self, cx: &mut Context<'_, Self>) {
        if self.cover_flush.is_some() {
            return;
        }
        self.cover_flush = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(COVER_FLUSH).await;
            let flushed = this.update(cx, |this, cx| {
                this.cover_flush = None;
                cx.notify();
            });
            if flushed.is_err() {
                eprintln!("blazify: the window closed before the covers were shown");
            }
        }));
    }

    /// Stores the playback state and runs the progress ticker only while a track plays.
    fn set_now_playing(&mut self, now_playing: Option<NowPlaying>, cx: &mut Context<'_, Self>) {
        let is_playing = now_playing
            .as_ref()
            .is_some_and(|now| now.playback.is_playing);
        self.now_playing = now_playing;
        if !is_playing {
            self.progress_ticker = None;
        } else if self.progress_ticker.is_none() {
            self.progress_ticker = Some(cx.spawn(async move |this, cx| {
                let mut wait = Duration::ZERO;
                loop {
                    cx.background_executor().timer(wait).await;
                    let Ok(next) = this.update(cx, |this, cx| {
                        this.redraw(Part::Player, cx);
                        this.until_next_step()
                    }) else {
                        break;
                    };
                    wait = next;
                }
            }));
        }
    }

    /// Returns the time until the shown position reaches its next whole second.
    fn until_next_step(&self) -> Duration {
        let position = self
            .now_playing
            .as_ref()
            .map_or(0, |now| now.position().as_ms());
        let left_ms = PROGRESS_STEP_MS - position % PROGRESS_STEP_MS;
        Duration::from_millis(u64::from(left_ms))
    }

    /// Starts the login, with the built-in client id or the one on the clipboard.
    fn connect(&mut self, cx: &mut Context<'_, Self>) {
        let client_id = match &self.built_in_client_id {
            Some(client_id) => Ok(client_id.clone()),
            None => ClientId::parse(
                &cx.read_from_clipboard()
                    .and_then(|item| item.text())
                    .unwrap_or_default(),
            ),
        };
        match client_id {
            Ok(client_id) => {
                self.notice = None;
                self.engine.send(Command::Connect(client_id));
            }
            Err(error) => {
                self.notice = Some(SharedString::from(format!(
                    "Copy your client id first. The clipboard did not hold one: {error}."
                )));
            }
        }
        cx.notify();
    }

    /// Shows the liked songs.
    fn open_liked(&mut self, cx: &mut Context<'_, Self>) {
        self.view = CollectionId::Liked;
        self.view_title = LIKED_SONGS.into();
        self.library = Arc::clone(&self.liked);
        self.selected = None;
        cx.notify();
    }

    /// Shows the playlist or album at `index` of the sidebar and asks for its tracks.
    fn open_collection(&mut self, index: usize, cx: &mut Context<'_, Self>) {
        let Some(item) = self.collections.get(index) else {
            return;
        };
        self.view = CollectionId::Context(item.context.clone());
        self.view_title = item.name.clone();
        self.library = Arc::default();
        self.selected = None;
        self.engine.send(Command::Open(item.context.clone()));
        cx.notify();
    }

    /// Draws the playlists and albums of `range` for the sidebar.
    fn collection_rows(
        &self,
        range: Range<usize>,
        cx: &mut Context<'_, Self>,
    ) -> Vec<Stateful<Div>> {
        range
            .filter_map(|index| self.collections.get(index).map(|item| (index, item)))
            .map(|(index, item)| {
                let is_open =
                    matches!(&self.view, CollectionId::Context(open) if open == &item.context);
                div()
                    .id(index)
                    .w_full()
                    .h(px(theme::SIDEBAR_ROW_HEIGHT))
                    .px_2()
                    .rounded(px(theme::ROW_RADIUS))
                    .flex()
                    .items_center()
                    .gap_3()
                    .cursor_pointer()
                    .when(is_open, |row| row.bg(rgb(theme::SURFACE_HOVER)))
                    .hover(|row| row.bg(rgb(theme::SURFACE_HOVER)))
                    .on_click(cx.listener(move |this, _, _, cx| this.open_collection(index, cx)))
                    .child(self.cover(item.cover.as_ref(), theme::SIDEBAR_COVER))
                    .child(
                        div()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .child(div().truncate().child(item.name.clone()))
                            .child(
                                div()
                                    .truncate()
                                    .text_xs()
                                    .text_color(rgb(theme::TEXT_MUTED))
                                    .child(item.detail.clone()),
                            ),
                    )
            })
            .collect()
    }

    /// Plays from the selected row, or from the top when none is selected.
    fn play_selected(&mut self, cx: &mut Context<'_, Self>) {
        let start = self
            .selected
            .as_ref()
            .and_then(|id| self.library.rows.iter().position(|row| &row.id == id))
            .unwrap_or(0);
        self.play_from(start, cx);
    }

    /// Plays the row at `index` and queues the rows after it. Shows it as playing at once.
    fn play_from(&mut self, index: usize, cx: &mut Context<'_, Self>) {
        let Some(row) = self.library.rows.get(index) else {
            return;
        };
        let queue: Vec<TrackId> = self
            .library
            .rows
            .iter()
            .skip(index)
            .take(QUEUE_LEN)
            .map(|row| row.id.clone())
            .collect();
        let predicted = NowPlaying {
            playback: Playback {
                track: Some(PlayingTrack {
                    id: row.id.clone(),
                    name: row.name.to_string(),
                    artists: row.artists.to_string(),
                    duration: DurationMs::new(0),
                    image: row.cover.as_ref().map(|cover| cover.key.clone()),
                }),
                is_playing: false,
                position: DurationMs::new(0),
                device_name: self
                    .now_playing
                    .as_ref()
                    .map_or_else(String::new, |now| now.playback.device_name.clone()),
                device: self.local_device.clone().or_else(|| {
                    self.now_playing
                        .as_ref()
                        .and_then(|now| now.playback.device.clone())
                }),
                shuffle: self
                    .now_playing
                    .as_ref()
                    .is_some_and(|now| now.playback.shuffle),
                repeat: self
                    .now_playing
                    .as_ref()
                    .map_or(Repeat::Off, |now| now.playback.repeat),
                volume: self
                    .now_playing
                    .as_ref()
                    .and_then(|now| now.playback.volume),
            },
            observed_at: Instant::now(),
            cover: row.cover.clone(),
        };
        let play = match &self.view {
            CollectionId::Liked => PlayerCommand::Play(queue),
            CollectionId::Context(context) => PlayerCommand::PlayContext {
                context: context.clone(),
                start: row.id.clone(),
            },
        };
        self.selected = Some(row.id.clone());
        self.notice = None;
        self.set_now_playing(Some(predicted), cx);
        self.engine.send(Command::Player(play));
        cx.notify();
    }

    /// Pauses or continues, and shows the new state at once.
    fn toggle_play(&mut self, cx: &mut Context<'_, Self>) {
        if let Some(now) = self.now_playing.take() {
            let position = now.position();
            let playback = Playback {
                is_playing: !now.playback.is_playing,
                position,
                ..now.playback
            };
            self.set_now_playing(
                Some(NowPlaying {
                    playback,
                    observed_at: Instant::now(),
                    cover: now.cover,
                }),
                cx,
            );
        }
        self.control(Host::toggle_play, PlayerCommand::TogglePlay, cx);
        cx.notify();
    }

    /// Moves the position shown to where the pointer is on the progress bar.
    /// Nothing is sent to the player until the listener lets go.
    fn drag_progress_to(&mut self, pointer_x: Pixels, cx: &mut Context<'_, Self>) {
        let duration = self
            .now_playing
            .as_ref()
            .and_then(|now| now.playback.track.as_ref())
            .map(|track| track.duration);
        let pointed = pointed_fraction(&self.progress_bounds, pointer_x);
        let (Some(duration), Some(pointed)) = (duration, pointed) else {
            return;
        };
        self.drag = Some(Drag::Progress(rows::position_at(pointed, duration)));
        self.redraw(Part::Player, cx);
    }

    /// Moves the volume shown to where the pointer is on the volume slider.
    /// Nothing is sent to the player until the listener lets go.
    fn drag_volume_to(&mut self, pointer_x: Pixels, cx: &mut Context<'_, Self>) {
        let Some(pointed) = pointed_fraction(&self.volume_bounds, pointer_x) else {
            return;
        };
        self.drag = Some(Drag::Volume(rows::volume_at(pointed)));
        self.redraw(Part::Player, cx);
    }

    /// Follows the pointer while the listener drags, and ends the drag when
    /// the button is up again.
    fn follow_drag(&mut self, event: &MouseMoveEvent, cx: &mut Context<'_, Self>) {
        match self.drag {
            None => {}
            Some(_) if !event.dragging() => self.finish_drag(cx),
            Some(Drag::Progress(_)) => self.drag_progress_to(event.position.x, cx),
            Some(Drag::Volume(_)) => self.drag_volume_to(event.position.x, cx),
        }
    }

    /// Sends what the listener dragged to.
    fn finish_drag(&mut self, cx: &mut Context<'_, Self>) {
        match self.drag.take() {
            None => {}
            Some(Drag::Progress(position)) => {
                if let Some(now) = self.now_playing.as_mut() {
                    now.playback.position = position;
                    now.observed_at = Instant::now();
                }
                self.control(
                    |host| host.seek(position),
                    PlayerCommand::Seek(position),
                    cx,
                );
                self.redraw(Part::Player, cx);
            }
            Some(Drag::Volume(volume)) => self.set_volume(volume, cx),
        }
    }

    /// Returns the id of the track on the device.
    fn playing_id(&self) -> Option<&TrackId> {
        self.now_playing
            .as_ref()?
            .playback
            .track
            .as_ref()
            .map(|track| &track.id)
    }

    /// Returns the status line text.
    fn status_text(&self) -> SharedString {
        match &self.status {
            Status::Disconnected => "Not connected".into(),
            Status::WaitingForLogin => "Waiting for the login in your browser".into(),
            Status::Syncing { loaded, total } => format!("Syncing {loaded} of {total}").into(),
            Status::Ready => "Up to date".into(),
            Status::SignInFailed(message) | Status::Failed(message) => {
                SharedString::from(message.clone())
            }
        }
    }

    /// Draws a cover, or a plain square until the image is on disk.
    fn cover(&self, cover: Option<&Cover>, edge: f32) -> Div {
        let frame = div()
            .size(px(edge))
            .flex_none()
            .rounded(px(edge * theme::COVER_RADIUS_RATIO))
            .overflow_hidden()
            .bg(rgb(theme::SURFACE_RAISED));
        match cover.filter(|cover| self.covers_ready.contains(&cover.key)) {
            Some(cover) => frame.child(
                img(Arc::clone(&cover.path))
                    .image_cache(&self.cover_cache)
                    .size(px(edge))
                    .rounded(px(edge * theme::COVER_RADIUS_RATIO))
                    .object_fit(ObjectFit::Cover),
            ),
            None => frame,
        }
    }

    /// Draws the sidebar: the wordmark, the library entry and the account area.
    fn sidebar(&self, cx: &mut Context<'_, Self>) -> Div {
        div()
            .w(px(theme::SIDEBAR_WIDTH))
            .flex_none()
            .flex()
            .flex_col()
            .bg(rgb(theme::SURFACE))
            .rounded(px(theme::PANEL_RADIUS))
            .overflow_hidden()
            .child(
                div()
                    .h_16()
                    .px_5()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(icon(LOGO, theme::LOGO, theme::ACCENT))
                    .child(
                        div()
                            .font_family(theme::FONT_DISPLAY)
                            .text_lg()
                            .font_weight(FontWeight::BOLD)
                            .child("blazify"),
                    ),
            )
            .child(
                div()
                    .px_3()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(label("Library").px_2().pb_1())
                    .child(
                        div()
                            .id("liked-songs-entry")
                            .h(px(theme::SIDEBAR_ROW_HEIGHT))
                            .px_2()
                            .gap_3()
                            .rounded(px(theme::ROW_RADIUS))
                            .when(self.view == CollectionId::Liked, |entry| {
                                entry.bg(rgb(theme::SURFACE_HOVER))
                            })
                            .hover(|entry| entry.bg(rgb(theme::SURFACE_HOVER)))
                            .cursor_pointer()
                            .on_click(cx.listener(|this, _, _, cx| this.open_liked(cx)))
                            .flex()
                            .items_center()
                            .child(liked_tile(theme::SIDEBAR_COVER, theme::ICON))
                            .child(
                                div()
                                    .min_w_0()
                                    .flex()
                                    .flex_col()
                                    .child(div().font_weight(FontWeight::MEDIUM).child(LIKED_SONGS))
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(rgb(theme::TEXT_FAINT))
                                            .child(format!("{} songs", self.liked.rows.len())),
                                    ),
                            ),
                    ),
            )
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .flex_col()
                    .px_3()
                    .pt_1()
                    .child(
                        uniform_list(
                            "collections",
                            self.collections.len(),
                            cx.processor(|this, range: Range<usize>, _window, cx| {
                                this.collection_rows(range, cx)
                            }),
                        )
                        .flex_1(),
                    ),
            )
            .child(Self::sidebar_foot(cx))
    }

    /// Draws the foot of the sidebar: the settings entry.
    fn sidebar_foot(cx: &mut Context<'_, Self>) -> Div {
        div().p_2().flex().flex_col().gap_1().child(
            div()
                .id("settings-entry")
                .h_10()
                .px_3()
                .flex()
                .items_center()
                .gap_2p5()
                .rounded(px(theme::ROW_RADIUS))
                .text_color(rgb(theme::TEXT_MUTED))
                .cursor_pointer()
                .hover(|entry| entry.bg(rgb(theme::SURFACE_HOVER)))
                .on_click(cx.listener(|this, _, _, cx| this.open_settings(cx)))
                .child(icon(ICON_SETTINGS, theme::ICON, theme::TEXT_MUTED))
                .child(div().font_weight(FontWeight::MEDIUM).child("Settings"))
                .child(
                    div()
                        .ml_auto()
                        .text_xs()
                        .text_color(rgb(theme::TEXT_FAINT))
                        .child(shown_keys("ctrl-,")),
                ),
        )
    }

    /// Draws the heading of the main area with the play button.
    fn heading(&self, cx: &mut Context<'_, Self>) -> Div {
        let (kind, cover) = match &self.view {
            CollectionId::Liked => (
                "Playlist",
                liked_tile(theme::HEADING_COVER, theme::HEADING_HEART),
            ),
            CollectionId::Context(context) => {
                let item = self
                    .collections
                    .iter()
                    .find(|item| &item.context == context);
                (
                    "Playlist or album",
                    self.cover(
                        item.and_then(|item| item.cover.as_ref()),
                        theme::HEADING_COVER,
                    ),
                )
            }
        };
        let shuffle = self
            .now_playing
            .as_ref()
            .is_some_and(|now| now.playback.shuffle);
        div()
            .px_8()
            .pt_8()
            .pb_6()
            .flex()
            .items_end()
            .gap_6()
            .child(cover)
            .child(
                div()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(label(kind))
                    .child(
                        div()
                            .font_family(theme::FONT_DISPLAY)
                            .text_size(px(theme::HEADING_SIZE))
                            .line_height(relative(1.0))
                            .font_weight(FontWeight::BOLD)
                            .truncate()
                            .child(self.view_title.clone()),
                    )
                    .child(
                        div()
                            .text_color(rgb(theme::TEXT_MUTED))
                            .child(self.library.summary.clone()),
                    )
                    .child(
                        div()
                            .pt_2()
                            .flex()
                            .items_center()
                            .gap_4()
                            .child(
                                round_button(
                                    "play-library",
                                    theme::HERO_PLAY_BUTTON,
                                    theme::ACCENT,
                                )
                                .child(icon(ICON_PLAY, HERO_ICON, theme::ON_ACCENT))
                                .on_click(cx.listener(|this, _, _, cx| this.play_selected(cx))),
                            )
                            .child(
                                icon_button(
                                    "heading-shuffle",
                                    ICON_SHUFFLE,
                                    theme::HEADING_SHUFFLE_ICON,
                                    if shuffle {
                                        theme::ACCENT
                                    } else {
                                        theme::TEXT_MUTED
                                    },
                                )
                                .size(px(theme::HEADING_SHUFFLE_BUTTON))
                                .bg(rgb(theme::SURFACE_SUNKEN))
                                .on_click(cx.listener(|this, _, _, cx| this.toggle_shuffle(cx))),
                            ),
                    ),
            )
    }

    /// Draws the main area: the heading, the column names and the track list.
    fn main_area(&self, cx: &mut Context<'_, Self>) -> Div {
        let list = uniform_list(
            "liked-songs",
            self.library.rows.len(),
            cx.processor(|this, range: Range<usize>, _window, cx| this.track_rows(range, cx)),
        )
        .track_scroll(&self.track_scroll)
        .flex_1();
        div()
            .flex_1()
            .min_w_0()
            .flex()
            .flex_col()
            .bg(rgb(theme::SURFACE))
            .rounded(px(theme::PANEL_RADIUS))
            .overflow_hidden()
            .child(self.heading(cx))
            .child(
                track_columns(
                    div().child("#"),
                    div().child("Title"),
                    div().child("Album"),
                    div().child("Added"),
                    div().child("Time"),
                )
                .h_9()
                .mx_6()
                .text_xs()
                .text_color(rgb(theme::TEXT_FAINT))
                .border_b_1()
                .border_color(rgb(theme::LINE)),
            )
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .flex_col()
                    .px_3()
                    .pt_1()
                    .child(self.scroll_layer(list.into_any_element(), cx)),
            )
    }

    /// Draws the track rows of `range`.
    fn track_rows(&self, range: Range<usize>, cx: &mut Context<'_, Self>) -> Vec<Stateful<Div>> {
        let library = Arc::clone(&self.library);
        let playing_id = self.playing_id();
        range
            .filter_map(|index| library.rows.get(index).map(|row| (index, row)))
            .map(|(index, row)| self.track_row(index, row, playing_id == Some(&row.id), cx))
            .collect()
    }

    /// Draws one track row.
    fn track_row(
        &self,
        index: usize,
        row: &Row,
        is_playing: bool,
        cx: &mut Context<'_, Self>,
    ) -> Stateful<Div> {
        let is_selected = self.selected.as_ref() == Some(&row.id);
        let lead = if is_playing {
            theme::ACCENT
        } else {
            theme::TEXT
        };
        let row_group = SharedString::from(format!("track-row-{index}"));
        track_columns(
            div()
                .relative()
                .child(
                    div()
                        .text_color(rgb(if is_playing {
                            theme::ACCENT
                        } else {
                            theme::TEXT_FAINT
                        }))
                        .group_hover(row_group.clone(), |number| number.opacity(0.0))
                        .child((index + 1).to_string()),
                )
                .child(
                    div()
                        .absolute()
                        .top_0()
                        .bottom_0()
                        .right_0()
                        .flex()
                        .items_center()
                        .opacity(0.0)
                        .group_hover(row_group.clone(), |play| play.opacity(1.0))
                        .child(icon(ICON_PLAY, theme::ROW_PLAY_ICON, lead)),
                ),
            div()
                .flex()
                .items_center()
                .gap_3()
                .child(self.cover(row.cover.as_ref(), theme::ROW_COVER))
                .child(
                    div()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .child(
                            div()
                                .truncate()
                                .text_color(rgb(lead))
                                .child(row.name.clone()),
                        )
                        .child(
                            div()
                                .truncate()
                                .text_xs()
                                .text_color(rgb(theme::TEXT_MUTED))
                                .child(row.artists.clone()),
                        ),
                ),
            div()
                .truncate()
                .text_color(rgb(theme::TEXT_MUTED))
                .child(row.album.clone()),
            div()
                .text_color(rgb(theme::TEXT_MUTED))
                .child(row.added.clone()),
            div()
                .text_color(rgb(theme::TEXT_MUTED))
                .child(row.duration.clone()),
        )
        .id(index)
        .group(row_group)
        .w_full()
        .h(px(theme::ROW_HEIGHT))
        .rounded(px(theme::ROW_RADIUS))
        .when(is_selected, |row| row.bg(rgb(theme::SURFACE_RAISED)))
        .hover(|row| row.bg(rgb(theme::SURFACE_HOVER)))
        .on_click(cx.listener(move |this, event: &ClickEvent, _, cx| {
            if event.click_count() >= PLAY_CLICK_COUNT {
                this.play_from(index, cx);
            } else {
                this.selected = this.library.rows.get(index).map(|row| row.id.clone());
                cx.notify();
            }
        }))
    }

    /// Draws the left of the player bar: the cover, title and artists of the playing track.
    fn player_track(&self) -> Div {
        let side = div()
            .w(px(theme::PLAYER_SIDE_WIDTH))
            .flex_none()
            .flex()
            .items_center()
            .gap_3();
        let Some(now) = &self.now_playing else {
            return side;
        };
        let Some(track) = &now.playback.track else {
            return side;
        };
        side.child(self.cover(now.cover.as_ref(), theme::PLAYER_COVER))
            .child(
                div()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .truncate()
                            .font_weight(FontWeight::MEDIUM)
                            .child(SharedString::from(track.name.clone())),
                    )
                    .child(
                        div()
                            .truncate()
                            .text_xs()
                            .text_color(rgb(theme::TEXT_MUTED))
                            .child(SharedString::from(track.artists.clone())),
                    ),
            )
    }

    /// Draws shuffle, previous, play or pause, next and repeat.
    fn transport_buttons(&self, cx: &mut Context<'_, Self>) -> Div {
        let playback = self.now_playing.as_ref().map(|now| &now.playback);
        let is_playing = playback.is_some_and(|playback| playback.is_playing);
        let shuffle = playback.is_some_and(|playback| playback.shuffle);
        let repeat = playback.map_or(Repeat::Off, |playback| playback.repeat);
        let toggle_icon = if is_playing { ICON_PAUSE } else { ICON_PLAY };
        let repeat_icon = match repeat {
            Repeat::Off | Repeat::Context => ICON_REPEAT,
            Repeat::Track => ICON_REPEAT_ONE,
        };
        div()
            .flex()
            .items_center()
            .gap_4()
            .child(
                toggle_button("shuffle", ICON_SHUFFLE, shuffle)
                    .on_click(cx.listener(|this, _, _, cx| this.toggle_shuffle(cx))),
            )
            .child(
                icon_button("previous", ICON_PREVIOUS, theme::ICON, theme::TEXT_MUTED).on_click(
                    cx.listener(|this, _, _, cx| {
                        this.control(Host::previous, PlayerCommand::Previous, cx);
                    }),
                ),
            )
            .child(
                round_button("toggle", theme::PLAY_BUTTON, theme::TEXT)
                    .child(icon(toggle_icon, theme::ICON, theme::SURFACE_LOW))
                    .on_click(cx.listener(|this, _, _, cx| this.toggle_play(cx))),
            )
            .child(
                icon_button("next", ICON_NEXT, theme::ICON, theme::TEXT_MUTED).on_click(
                    cx.listener(|this, _, _, cx| {
                        this.control(Host::next, PlayerCommand::Next, cx);
                    }),
                ),
            )
            .child(
                toggle_button("repeat", repeat_icon, repeat != Repeat::Off)
                    .on_click(cx.listener(|this, _, _, cx| this.cycle_repeat(cx))),
            )
    }

    /// Draws the progress bar with the position and the track length.
    fn progress(&self, cx: &mut Context<'_, Self>) -> Div {
        let (position, duration) = self.now_playing.as_ref().map_or_else(
            || (DurationMs::new(0), DurationMs::new(0)),
            |now| {
                let duration = now
                    .playback
                    .track
                    .as_ref()
                    .map_or(DurationMs::new(0), |track| track.duration);
                let position = match self.drag {
                    Some(Drag::Progress(position)) => position,
                    Some(Drag::Volume(_)) | None => now.position(),
                };
                (position, duration)
            },
        );
        let is_dragging = matches!(self.drag, Some(Drag::Progress(_)));
        div()
            .w_full()
            .max_w(px(PROGRESS_MAX_WIDTH))
            .flex()
            .items_center()
            .gap_3()
            .text_xs()
            .text_color(rgb(theme::TEXT_MUTED))
            .child(div().w_8().flex().justify_end().child(position.to_string()))
            .child(
                slider(
                    "progress",
                    rows::fraction(position, duration),
                    &self.progress_bounds,
                    is_dragging,
                )
                .flex_1()
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, event: &MouseDownEvent, _, cx| {
                        this.drag_progress_to(event.position.x, cx);
                    }),
                ),
            )
            .child(div().w_8().child(duration.to_string()))
    }

    /// Draws the device name, the mute button and the volume slider.
    fn device_and_volume(&self, cx: &mut Context<'_, Self>) -> Div {
        let device = self.now_playing.as_ref().map_or_else(
            || SharedString::from("No device is active"),
            |now| SharedString::from(now.playback.device_name.clone()),
        );
        let volume = self.volume();
        let volume_icon = match volume {
            Some(volume) if volume.is_muted() => ICON_VOLUME_MUTED,
            Some(volume) if volume.percent() < LOW_VOLUME_PERCENT => ICON_VOLUME_LOW,
            Some(_) | None => ICON_VOLUME,
        };
        let is_dragging = matches!(self.drag, Some(Drag::Volume(_)));
        div()
            .w(px(theme::PLAYER_SIDE_WIDTH))
            .flex_none()
            .flex()
            .items_center()
            .justify_end()
            .gap_3()
            .child(
                div()
                    .min_w_0()
                    .flex()
                    .items_center()
                    .gap_1p5()
                    .px_2p5()
                    .py_1p5()
                    .rounded_full()
                    .bg(rgb(theme::SURFACE_SUNKEN))
                    .text_xs()
                    .text_color(rgb(theme::TEXT_MUTED))
                    .child(icon(ICON_DEVICE, theme::DEVICE_ICON, theme::TEXT_MUTED))
                    .child(div().truncate().child(device)),
            )
            .child(
                icon_button("mute", volume_icon, theme::TOGGLE_ICON, theme::TEXT_MUTED)
                    .on_click(cx.listener(|this, _, _, cx| this.toggle_mute(cx))),
            )
            .child(
                slider(
                    "volume",
                    volume.map_or(0.0, rows::volume_fraction),
                    &self.volume_bounds,
                    is_dragging,
                )
                .w(px(theme::VOLUME_SLIDER_WIDTH))
                .flex_none()
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, event: &MouseDownEvent, _, cx| {
                        this.drag_volume_to(event.position.x, cx);
                    }),
                ),
            )
    }

    /// Draws the player bar.
    fn player_bar(&self, cx: &mut Context<'_, Self>) -> Div {
        div()
            .on_mouse_move(cx.listener(|this, event: &MouseMoveEvent, _, cx| {
                this.follow_drag(event, cx);
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| this.finish_drag(cx)),
            )
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| this.finish_drag(cx)),
            )
            .h(px(theme::PLAYER_BAR_HEIGHT))
            .flex_none()
            .flex()
            .items_center()
            .px_4()
            .gap_4()
            .bg(rgb(theme::SURFACE))
            .rounded(px(theme::PANEL_RADIUS))
            .child(self.player_track())
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap_1()
                    .child(self.transport_buttons(cx))
                    .child(self.progress(cx)),
            )
            .child(self.device_and_volume(cx))
    }
}

/// Returns how far along the slider drawn at `bounds` the pointer at
/// `pointer_x` is, from 0 to 1, `None` before the slider was drawn.
fn pointed_fraction(bounds: &Rc<Cell<Bounds<Pixels>>>, pointer_x: Pixels) -> Option<f32> {
    let bounds = bounds.get();
    (bounds.size.width > px(0.0)).then(|| (pointer_x - bounds.origin.x) / bounds.size.width)
}

/// Returns a slider filled to `fraction`, which records where it is drawn in
/// `bounds`. Its knob shows on hover and while it is dragged.
fn slider(
    id: &'static str,
    fraction: f32,
    bounds: &Rc<Cell<Bounds<Pixels>>>,
    is_dragging: bool,
) -> Stateful<Div> {
    let bounds = Rc::clone(bounds);
    let knob = div()
        .absolute()
        .top(px((4.0 - theme::SLIDER_KNOB) / 2.0))
        .left(relative(fraction))
        .ml(px(-theme::SLIDER_KNOB / 2.0))
        .size(px(theme::SLIDER_KNOB))
        .rounded_full()
        .bg(rgb(theme::TEXT))
        .opacity(if is_dragging { 1.0 } else { 0.0 })
        .group_hover(id, |knob| knob.opacity(1.0));
    let fill = div()
        .h_full()
        .rounded_full()
        .bg(rgb(if is_dragging {
            theme::ACCENT
        } else {
            theme::TEXT
        }))
        .group_hover(id, |fill| fill.bg(rgb(theme::ACCENT)))
        .w(relative(fraction));
    div()
        .id(id)
        .group(id)
        .h_4()
        .flex()
        .items_center()
        .cursor_pointer()
        .child(
            div()
                .relative()
                .w_full()
                .h_1()
                .rounded_full()
                .bg(rgb(theme::SURFACE_RAISED))
                .child(fill)
                .child(
                    canvas(move |drawn, _, _| bounds.set(drawn), |_, (), _, _| {})
                        .absolute()
                        .size_full(),
                )
                .child(knob),
        )
}

/// Returns the ember tile with a heart that stands for the liked songs.
fn liked_tile(edge: f32, heart: f32) -> Div {
    div()
        .size(px(edge))
        .flex_none()
        .rounded(px(edge * theme::COVER_RADIUS_RATIO))
        .bg(rgb(theme::ACCENT))
        .flex()
        .items_center()
        .justify_center()
        .child(icon(ICON_HEART, heart, theme::ON_ACCENT))
}

/// Returns an icon button that shows whether its setting is on: the icon in
/// the accent with a dot under it when on.
fn toggle_button(id: &'static str, path: &'static str, is_on: bool) -> Stateful<Div> {
    let color = if is_on {
        theme::ACCENT
    } else {
        theme::TEXT_MUTED
    };
    div()
        .id(id)
        .relative()
        .size_8()
        .rounded_full()
        .flex()
        .items_center()
        .justify_center()
        .cursor_pointer()
        .hover(|button| button.bg(rgb(theme::SURFACE_HOVER)))
        .child(icon(path, theme::TOGGLE_ICON, color))
        .child(
            div()
                .absolute()
                .bottom(px(1.0))
                .left(relative(0.5))
                .ml(px(-theme::TOGGLE_DOT / 2.0))
                .size(px(theme::TOGGLE_DOT))
                .rounded_full()
                .bg(rgb(theme::ACCENT))
                .opacity(if is_on { 1.0 } else { 0.0 }),
        )
}

/// Returns a small upper-case label above a group.
fn label(text: &'static str) -> Div {
    div()
        .text_xs()
        .text_color(rgb(theme::TEXT_FAINT))
        .child(text.to_uppercase())
}

/// Returns a monochrome icon.
fn icon(path: &'static str, edge: f32, color: u32) -> Svg {
    svg()
        .path(path)
        .size(px(edge))
        .flex_none()
        .text_color(rgb(color))
}

/// Returns a round button filled with `color`.
fn round_button(id: &'static str, edge: f32, color: u32) -> Stateful<Div> {
    div()
        .id(id)
        .size(px(edge))
        .flex_none()
        .rounded_full()
        .bg(rgb(color))
        .flex()
        .items_center()
        .justify_center()
        .cursor_pointer()
        .hover(|button| button.opacity(0.9))
}

/// Returns a bare icon button with an icon of `edge` pixels in `color`.
fn icon_button(id: &'static str, path: &'static str, edge: f32, color: u32) -> Stateful<Div> {
    div()
        .id(id)
        .size_8()
        .rounded_full()
        .flex()
        .items_center()
        .justify_center()
        .cursor_pointer()
        .hover(|button| button.bg(rgb(theme::SURFACE_HOVER)))
        .child(icon(path, edge, color))
}

/// Lays five cells out in the columns of the track table.
fn track_columns(index: Div, title: Div, album: Div, added: Div, duration: Div) -> Div {
    div()
        .flex()
        .items_center()
        .gap_4()
        .px_2()
        .child(
            index
                .w(px(theme::INDEX_COLUMN_WIDTH))
                .flex_none()
                .flex()
                .justify_end(),
        )
        .child(title.flex_1().min_w_0())
        .child(album.flex_1().min_w_0())
        .child(added.w(px(theme::DATE_COLUMN_WIDTH)).flex_none())
        .child(
            duration
                .w(px(theme::DURATION_COLUMN_WIDTH))
                .flex_none()
                .flex()
                .justify_end(),
        )
}

impl Render for Root {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
        let part = StyleRefinement::default;
        div()
            .key_context(KEY_CONTEXT)
            .track_focus(&self.focus)
            .on_action(cx.listener(|this, _: &TogglePlay, _, cx| this.toggle_play(cx)))
            .on_action(cx.listener(|this, _: &NextTrack, _, cx| {
                this.control(Host::next, PlayerCommand::Next, cx);
            }))
            .on_action(cx.listener(|this, _: &PreviousTrack, _, cx| {
                this.control(Host::previous, PlayerCommand::Previous, cx);
            }))
            .on_action(cx.listener(|this, _: &VolumeUp, _, cx| {
                this.nudge_volume(VOLUME_STEP_PERCENT, cx);
            }))
            .on_action(cx.listener(|this, _: &VolumeDown, _, cx| {
                this.nudge_volume(-VOLUME_STEP_PERCENT, cx);
            }))
            .on_action(cx.listener(|this, _: &ToggleMute, _, cx| this.toggle_mute(cx)))
            .on_action(cx.listener(|this, _: &ToggleShuffle, _, cx| this.toggle_shuffle(cx)))
            .on_action(cx.listener(|this, _: &CycleRepeat, _, cx| this.cycle_repeat(cx)))
            .on_action(cx.listener(|this, _: &OpenSettings, _, cx| this.open_settings(cx)))
            .on_action(cx.listener(|this, _: &CloseDialog, _, cx| this.close_dialog(cx)))
            .relative()
            .size_full()
            .flex()
            .flex_col()
            .p(px(theme::PANEL_GAP))
            .gap(px(theme::PANEL_GAP))
            .bg(rgb(theme::BACKGROUND))
            .text_color(rgb(theme::TEXT))
            .font_family(theme::FONT_TEXT)
            .text_sm()
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .gap(px(theme::PANEL_GAP))
                    .child(
                        self.sidebar_region
                            .clone()
                            .cached(part().w(px(theme::SIDEBAR_WIDTH)).h_full().flex_none()),
                    )
                    .child(
                        self.main_region
                            .clone()
                            .cached(part().flex_1().min_w_0().h_full()),
                    ),
            )
            .child(
                self.player_region
                    .clone()
                    .cached(part().w_full().h(px(theme::PLAYER_BAR_HEIGHT)).flex_none()),
            )
            .child(
                self.overlay_region
                    .clone()
                    .cached(part().absolute().inset_0()),
            )
    }
}
