//! The blazify window: a sidebar, the liked songs and the player bar, drawn
//! from engine snapshots.

mod cover_cache;
mod root;
mod rows;
mod theme;

use std::borrow::Cow;

use blazify_engine::Engine;
use blazify_model::ClientId;
use gpui::{
    App, AssetSource, Bounds, SharedString, TitlebarOptions, WindowBounds, WindowOptions,
    prelude::*, px, size,
};

/// The window title.
const APP_NAME: &str = "Blazify";
/// The icons built into the binary, by asset path.
const ICONS: &[(&str, &[u8])] = &[
    (root::LOGO, include_bytes!("../assets/logo.svg")),
    (root::ICON_PLAY, include_bytes!("../assets/icons/play.svg")),
    (
        root::ICON_PAUSE,
        include_bytes!("../assets/icons/pause.svg"),
    ),
    (root::ICON_NEXT, include_bytes!("../assets/icons/next.svg")),
    (
        root::ICON_PREVIOUS,
        include_bytes!("../assets/icons/previous.svg"),
    ),
    (
        root::ICON_SHUFFLE,
        include_bytes!("../assets/icons/shuffle.svg"),
    ),
    (
        root::ICON_REPEAT,
        include_bytes!("../assets/icons/repeat.svg"),
    ),
    (
        root::ICON_REPEAT_ONE,
        include_bytes!("../assets/icons/repeat-one.svg"),
    ),
    (
        root::ICON_VOLUME,
        include_bytes!("../assets/icons/volume.svg"),
    ),
    (
        root::ICON_VOLUME_LOW,
        include_bytes!("../assets/icons/volume-low.svg"),
    ),
    (
        root::ICON_VOLUME_MUTED,
        include_bytes!("../assets/icons/volume-muted.svg"),
    ),
    (
        root::ICON_DEVICE,
        include_bytes!("../assets/icons/device.svg"),
    ),
    (
        root::ICON_HEART,
        include_bytes!("../assets/icons/heart.svg"),
    ),
    (
        root::ICON_SETTINGS,
        include_bytes!("../assets/icons/settings.svg"),
    ),
    (
        root::ICON_CLOSE,
        include_bytes!("../assets/icons/close.svg"),
    ),
    (root::ICON_SYNC, include_bytes!("../assets/icons/sync.svg")),
    (
        root::ICON_FOLDER,
        include_bytes!("../assets/icons/folder.svg"),
    ),
    (
        root::ICON_PHONE,
        include_bytes!("../assets/icons/phone.svg"),
    ),
    (
        root::ICON_CHECK,
        include_bytes!("../assets/icons/check.svg"),
    ),
    (
        root::ICON_KEYBOARD,
        include_bytes!("../assets/icons/keyboard.svg"),
    ),
];

/// The assets built into the binary. Hand it to the application before it runs.
#[derive(Debug, Clone, Copy)]
pub struct Assets;

impl AssetSource for Assets {
    fn load(&self, path: &str) -> gpui::Result<Option<Cow<'static, [u8]>>> {
        Ok(ICONS
            .iter()
            .find(|(name, _)| *name == path)
            .map(|(_, bytes)| Cow::Borrowed(*bytes)))
    }

    fn list(&self, path: &str) -> gpui::Result<Vec<SharedString>> {
        Ok(ICONS
            .iter()
            .filter(|(name, _)| name.starts_with(path))
            .map(|(name, _)| SharedString::from(*name))
            .collect())
    }
}

/// Opens the blazify window over `engine` and quits the app when it closes.
///
/// With a `built_in_client_id` the Connect button starts the login directly.
/// Without one it reads the listener's own client id from the clipboard.
pub fn open(engine: Engine, built_in_client_id: Option<ClientId>, cx: &mut App) {
    let bounds = Bounds::centered(
        None,
        size(px(theme::WINDOW_WIDTH), px(theme::WINDOW_HEIGHT)),
        cx,
    );
    cx.bind_keys(root::key_bindings());
    cx.on_window_closed(|cx, _| {
        if cx.windows().is_empty() {
            cx.quit();
        }
    })
    .detach();
    cx.open_window(
        WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            window_min_size: Some(size(
                px(theme::WINDOW_MIN_WIDTH),
                px(theme::WINDOW_MIN_HEIGHT),
            )),
            titlebar: Some(TitlebarOptions {
                title: Some(APP_NAME.into()),
                ..Default::default()
            }),
            ..Default::default()
        },
        |window, cx| cx.new(|cx| root::Root::new(engine, built_in_client_id, window, cx)),
    )
    .detach_and_log_err(cx);
    cx.activate(true);
}
