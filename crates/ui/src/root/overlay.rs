//! The dialogs drawn over the window: connecting the account, waiting for the
//! listener to pick Blazify as the playing device, and the settings.

use std::time::Duration;

use blazify_engine::{Command, Status};
use gpui::{
    Animation, AnimationExt, AnyElement, Context, Div, FontWeight, SharedString, Stateful, div,
    prelude::*, px, rgb, rgba,
};

use super::{
    ICON_CHECK, ICON_CLOSE, ICON_DEVICE, ICON_FOLDER, ICON_KEYBOARD, ICON_PHONE, ICON_SETTINGS,
    ICON_SYNC, LOGO, Root, SETUP_STEPS, SHORTCUTS, icon, shown_keys,
};
use crate::theme;

/// The dimmed layer behind a dialog, ember-black at 84 percent.
const SCRIM: u32 = 0x0a_09_09_d6;
/// Width of the connect and waiting dialogs, in pixels.
const SMALL_DIALOG_WIDTH: f32 = 440.0;
/// Width of the settings dialog, in pixels.
const SETTINGS_WIDTH: f32 = 600.0;
/// Corner radius of a dialog, in pixels.
const DIALOG_RADIUS: f32 = 24.0;
/// Corner radius of a row inside a dialog, in pixels.
const CARD_RADIUS: f32 = 16.0;
/// Edge of the round badge holding the logo, in pixels.
const BADGE: f32 = 72.0;
/// Edge of the logo inside the badge, in pixels.
const BADGE_LOGO: f32 = 34.0;
/// How far the pulsing ring grows past the badge, as a share of its edge.
const RING_GROWTH: f32 = 0.9;
/// Frames per second of the waiting animations. A slow pulse looks the same
/// at 30 as at the screen's rate, for a fraction of the redraws.
const DIALOG_ANIMATION_FPS: f32 = 30.0;
/// How long one pulse of the ring takes.
const RING_PERIOD: Duration = Duration::from_millis(1800);
/// How long one blink of the waiting dot takes.
const DOT_PERIOD: Duration = Duration::from_millis(1200);
/// Edge of the square tile holding a step or setting icon, in pixels.
const TILE: f32 = 32.0;
/// Edge of the larger setting icon tile, in pixels.
const SETTING_TILE: f32 = 40.0;
/// Edge of the waiting dot, in pixels.
const DOT: f32 = 8.0;
/// Size of a dialog title, in pixels.
const TITLE_SIZE: f32 = 24.0;
/// Dark tint behind the logo badge.
const BADGE_FILL: u32 = 0x2a_1a_12;

impl Root {
    /// Says whether the listener must sign in before anything else works.
    fn needs_sign_in(&self) -> bool {
        match self.status {
            Status::Disconnected | Status::WaitingForLogin | Status::SignInFailed(_) => true,
            Status::Syncing { .. } | Status::Ready | Status::Failed(_) => false,
        }
    }

    /// Returns the dialog to draw over the window, `None` when the window is free.
    pub(super) fn overlay(&self, cx: &mut Context<'_, Self>) -> Option<AnyElement> {
        let dialog = if self.needs_sign_in() {
            self.connect_dialog(cx)
        } else if self.settings_open {
            self.settings_dialog(cx)
        } else if let Some(notice) = self.notice.clone() {
            notice_dialog(notice, cx)
        } else if !self.device_ready {
            Self::waiting_dialog(cx)
        } else {
            return None;
        };
        Some(
            div()
                .id("scrim")
                .absolute()
                .inset_0()
                .occlude()
                .bg(rgba(SCRIM))
                .flex()
                .items_center()
                .justify_center()
                .child(dialog)
                .into_any_element(),
        )
    }

    /// Draws the dialog that signs the listener in.
    fn connect_dialog(&self, cx: &mut Context<'_, Self>) -> Div {
        let steps: &[&str] = if self.built_in_client_id.is_some() {
            &[]
        } else {
            &SETUP_STEPS
        };
        let is_waiting = matches!(self.status, Status::WaitingForLogin);
        small_dialog()
            .child(logo_badge(false))
            .child(title("Connect your Spotify account"))
            .child(lead(
                "Blazify reads your library and controls playback through Spotify. You sign in on Spotify's own page.",
            ))
            .children(steps.iter().map(|step| {
                div()
                    .w_full()
                    .text_xs()
                    .text_color(rgb(theme::TEXT_MUTED))
                    .child(*step)
            }))
            .when(is_waiting, |dialog| dialog.child(waiting_line(self.status_text())))
            .children(self.notice.clone().map(|notice| {
                div()
                    .text_center()
                    .text_xs()
                    .text_color(rgb(theme::ACCENT))
                    .child(notice)
            }))
            .child(
                pill_button("connect", "Connect Spotify", true)
                    .on_click(cx.listener(|this, _, _, cx| this.connect(cx))),
            )
    }

    /// Draws the dialog that waits until Blazify is the playing device.
    fn waiting_dialog(cx: &mut Context<'_, Self>) -> Div {
        small_dialog()
            .child(logo_badge(true))
            .child(title("Choose Blazify in Spotify"))
            .child(lead(
                "Blazify plays through Spotify Connect. Pick it once in any Spotify app and the music starts here.",
            ))
            .child(
                div()
                    .w_full()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(step(ICON_PHONE, "Open Spotify on your phone or computer", false))
                    .child(step(ICON_DEVICE, "Tap the devices button next to play", false))
                    .child(step(ICON_CHECK, "Choose Blazify", true)),
            )
            .child(waiting_line(SharedString::from("Waiting for Spotify")))
            .child(
                pill_button("continue-without", "Continue without it", false)
                    .on_click(cx.listener(|this, _, _, cx| this.finish_waiting(cx))),
            )
    }

    /// Draws the settings dialog.
    fn settings_dialog(&self, cx: &mut Context<'_, Self>) -> Div {
        let player = if self.engine.plays_with_soloist() {
            "Spotify's headless player, shown as Blazify"
        } else {
            "The in-app web player, shown as Blazify"
        };
        let folder = SharedString::from(self.engine.data_folder().display().to_string());
        div()
            .w(px(SETTINGS_WIDTH))
            .p_6()
            .flex()
            .flex_col()
            .gap_4()
            .bg(rgb(theme::SURFACE))
            .border_1()
            .border_color(rgb(theme::SURFACE_RAISED))
            .rounded(px(DIALOG_RADIUS))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .font_family(theme::FONT_DISPLAY)
                            .text_xl()
                            .font_weight(FontWeight::BOLD)
                            .child("Settings"),
                    )
                    .child(
                        super::icon_button(
                            "close-settings",
                            ICON_CLOSE,
                            theme::ICON,
                            theme::TEXT_MUTED,
                        )
                        .size_9()
                        .on_click(cx.listener(|this, _, _, cx| this.close_dialog(cx))),
                    ),
            )
            .child(
                setting(ICON_SYNC, "Spotify account", self.status_text()).child(
                    pill_button("sync-now", "Sync now", false)
                        .on_click(cx.listener(|this, _, _, _| this.engine.send(Command::Sync))),
                ),
            )
            .child(setting(ICON_DEVICE, "Player", player.into()))
            .child(setting(ICON_FOLDER, "Data folder", folder).child(
                pill_button("open-folder", "Open", false).on_click(
                    cx.listener(|this, _, _, cx| cx.reveal_path(this.engine.data_folder())),
                ),
            ))
            .child(setting(
                ICON_SETTINGS,
                "Blazify",
                format!("Version {}", env!("CARGO_PKG_VERSION")).into(),
            ))
            .child(shortcuts())
    }

    /// Marks the window ready, whether or not Blazify plays.
    pub(super) fn finish_waiting(&mut self, cx: &mut Context<'_, Self>) {
        self.device_ready = true;
        cx.notify();
    }

    /// Opens the settings, unless the listener must sign in first.
    pub(super) fn open_settings(&mut self, cx: &mut Context<'_, Self>) {
        if self.needs_sign_in() {
            return;
        }
        self.settings_open = true;
        cx.notify();
    }

    /// Closes the dialog in front: the settings, else the notice.
    pub(super) fn close_dialog(&mut self, cx: &mut Context<'_, Self>) {
        if self.settings_open {
            self.settings_open = false;
        } else {
            self.notice = None;
        }
        cx.notify();
    }
}

/// Draws the dialog that tells the listener something went wrong.
fn notice_dialog(notice: SharedString, cx: &mut Context<'_, Root>) -> Div {
    small_dialog()
        .child(logo_badge(false))
        .child(title("Something went wrong"))
        .child(lead(notice))
        .child(
            pill_button("dismiss-notice", "OK", true)
                .on_click(cx.listener(|this, _, _, cx| this.close_dialog(cx))),
        )
}

/// Returns the frame of the connect and waiting dialogs.
fn small_dialog() -> Div {
    div()
        .w(px(SMALL_DIALOG_WIDTH))
        .px_8()
        .pt_9()
        .pb_6()
        .flex()
        .flex_col()
        .items_center()
        .gap_4()
        .bg(rgb(theme::SURFACE))
        .border_1()
        .border_color(rgb(theme::SURFACE_RAISED))
        .rounded(px(DIALOG_RADIUS))
}

/// Returns the logo in a round badge, with a pulsing ring when `pulses`.
fn logo_badge(pulses: bool) -> Div {
    let badge = div()
        .absolute()
        .inset_0()
        .rounded_full()
        .bg(rgb(BADGE_FILL))
        .flex()
        .items_center()
        .justify_center()
        .child(icon(LOGO, BADGE_LOGO, theme::ACCENT));
    let ring = div()
        .absolute()
        .rounded_full()
        .bg(rgb(theme::ACCENT))
        .with_animation(
            "ring",
            Animation::new(RING_PERIOD)
                .repeat()
                .with_max_fps(DIALOG_ANIMATION_FPS),
            |ring, delta| {
                let edge = BADGE * (1.0 + RING_GROWTH * delta);
                let inset = (BADGE - edge) / 2.0;
                ring.top(px(inset))
                    .left(px(inset))
                    .size(px(edge))
                    .opacity(0.55 * (1.0 - delta))
            },
        );
    div()
        .relative()
        .size(px(BADGE))
        .when(pulses, |frame| frame.child(ring))
        .child(badge)
}

/// Returns a dialog title.
fn title(text: &'static str) -> Div {
    div()
        .font_family(theme::FONT_DISPLAY)
        .text_size(px(TITLE_SIZE))
        .font_weight(FontWeight::BOLD)
        .child(text)
}

/// Returns the line under a dialog title.
fn lead(text: impl Into<SharedString>) -> Div {
    div()
        .text_center()
        .text_color(rgb(theme::TEXT_MUTED))
        .line_height(px(21.0))
        .child(text.into())
}

/// Returns one numbered step of the waiting dialog, in the accent when `is_last`.
fn step(path: &'static str, text: &'static str, is_last: bool) -> Div {
    let (tile, color) = if is_last {
        (theme::ACCENT, theme::ON_ACCENT)
    } else {
        (theme::SURFACE_HOVER, theme::TEXT)
    };
    div()
        .flex()
        .items_center()
        .gap_3()
        .px_3p5()
        .py_3()
        .rounded(px(theme::ROW_RADIUS + 2.0))
        .bg(rgb(theme::SURFACE_SUNKEN))
        .child(
            div()
                .size(px(TILE))
                .flex_none()
                .rounded(px(10.0))
                .bg(rgb(tile))
                .flex()
                .items_center()
                .justify_center()
                .child(icon(path, theme::ICON, color)),
        )
        .child(text)
}

/// Returns a blinking dot with `text`, for a step that waits on Spotify.
fn waiting_line(text: SharedString) -> Div {
    div()
        .flex()
        .items_center()
        .gap_2()
        .text_xs()
        .text_color(rgb(theme::TEXT_FAINT))
        .child(
            div()
                .size(px(DOT))
                .rounded_full()
                .bg(rgb(theme::ACCENT))
                .with_animation(
                    "dot",
                    Animation::new(DOT_PERIOD)
                        .repeat()
                        .with_max_fps(DIALOG_ANIMATION_FPS),
                    |dot, delta| dot.opacity(0.25 + 0.75 * (1.0 - (2.0 * delta - 1.0).abs())),
                ),
        )
        .child(text)
}

/// Returns a round-ended text button, filled with the accent when `is_primary`.
fn pill_button(id: &'static str, text: &'static str, is_primary: bool) -> Stateful<Div> {
    let button = div()
        .id(id)
        .h_10()
        .px_5()
        .flex_none()
        .rounded_full()
        .flex()
        .items_center()
        .justify_center()
        .font_weight(FontWeight::MEDIUM)
        .cursor_pointer()
        .child(text);
    if is_primary {
        button
            .bg(rgb(theme::ACCENT))
            .text_color(rgb(theme::ON_ACCENT))
            .font_weight(FontWeight::SEMIBOLD)
            .hover(|button| button.opacity(0.9))
    } else {
        button
            .bg(rgb(theme::SURFACE_HOVER))
            .text_color(rgb(theme::TEXT))
            .hover(|button| button.bg(rgb(theme::SURFACE_RAISED)))
    }
}

/// Returns one settings row: an icon tile, a name and a detail line.
/// Callers add a button as the last child.
fn setting(path: &'static str, name: &'static str, detail: SharedString) -> Div {
    div()
        .flex()
        .items_center()
        .gap_3p5()
        .p_3p5()
        .rounded(px(CARD_RADIUS))
        .bg(rgb(theme::SURFACE_SUNKEN))
        .child(
            div()
                .size(px(SETTING_TILE))
                .flex_none()
                .rounded(px(theme::ROW_RADIUS))
                .bg(rgb(theme::SURFACE_HOVER))
                .flex()
                .items_center()
                .justify_center()
                .child(icon(path, theme::DIALOG_ICON, theme::TEXT)),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap_0p5()
                .child(div().font_weight(FontWeight::SEMIBOLD).child(name))
                .child(
                    div()
                        .text_xs()
                        .text_color(rgb(theme::TEXT_FAINT))
                        .truncate()
                        .child(detail),
                ),
        )
}

/// Returns the list of keyboard shortcuts.
fn shortcuts() -> Div {
    div()
        .p_3p5()
        .flex()
        .flex_col()
        .gap_2p5()
        .rounded(px(CARD_RADIUS))
        .bg(rgb(theme::SURFACE_SUNKEN))
        .child(
            div()
                .flex()
                .items_center()
                .gap_2p5()
                .font_weight(FontWeight::SEMIBOLD)
                .child(icon(ICON_KEYBOARD, theme::ICON, theme::TEXT))
                .child("Shortcuts"),
        )
        .child(
            div()
                .grid()
                .grid_cols(2)
                .gap_x_6()
                .gap_y_2()
                .text_color(rgb(theme::TEXT_MUTED))
                .children(SHORTCUTS.iter().map(|shortcut| {
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .child(shortcut.label)
                        .child(
                            div()
                                .px_2()
                                .py_0p5()
                                .rounded(px(8.0))
                                .bg(rgb(theme::SURFACE_HOVER))
                                .border_1()
                                .border_color(rgb(theme::SURFACE_RAISED))
                                .text_xs()
                                .text_color(rgb(theme::TEXT))
                                .child(shown_keys(shortcut.keys)),
                        )
                })),
        )
}
