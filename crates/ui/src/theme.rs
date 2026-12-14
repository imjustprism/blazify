//! The colors, type and sizes of the dark theme.
//!
//! The look: flat regions divided by hairlines, warm charcoal neutrals, and
//! one ember accent kept for what is playing and what starts playback.

/// Background of the sidebar and the player bar.
pub(crate) const SURFACE_LOW: u32 = 0x0f_0e_0d;
/// Background of the main area.
pub(crate) const SURFACE: u32 = 0x15_14_13;
/// Background of a hovered row or control.
pub(crate) const SURFACE_HOVER: u32 = 0x22_1f_1d;
/// Background of the selected row, and of a cover that has not loaded.
pub(crate) const SURFACE_RAISED: u32 = 0x2a_27_24;
/// Hairlines between regions.
pub(crate) const LINE: u32 = 0x26_23_21;
/// Main text.
pub(crate) const TEXT: u32 = 0xf4_f1_ee;
/// Secondary text.
pub(crate) const TEXT_MUTED: u32 = 0xb8_b1_ab;
/// Text that only labels, such as column names.
pub(crate) const TEXT_FAINT: u32 = 0x9a_92_8b;
/// The ember accent.
pub(crate) const ACCENT: u32 = 0xff_5c_22;
/// Text and icons on the accent.
pub(crate) const ON_ACCENT: u32 = 0x1a_0a_03;

/// The typeface of headings.
#[cfg(windows)]
pub(crate) const FONT_DISPLAY: &str = "Segoe UI Variable Display";
/// The typeface of everything else.
#[cfg(windows)]
pub(crate) const FONT_TEXT: &str = "Segoe UI Variable Text";
/// The typeface of headings: the system's own, which GPUI resolves.
#[cfg(not(windows))]
pub(crate) const FONT_DISPLAY: &str = ".SystemUIFont";
/// The typeface of everything else: the system's own, which GPUI resolves.
#[cfg(not(windows))]
pub(crate) const FONT_TEXT: &str = ".SystemUIFont";

/// Width of the sidebar, in pixels.
pub(crate) const SIDEBAR_WIDTH: f32 = 240.0;
/// Height of the player bar, in pixels.
pub(crate) const PLAYER_BAR_HEIGHT: f32 = 80.0;
/// Width of each side of the player bar, in pixels.
pub(crate) const PLAYER_SIDE_WIDTH: f32 = 300.0;
/// Height of one track row, in pixels.
pub(crate) const ROW_HEIGHT: f32 = 56.0;
/// Edge of a cover in a track row, in pixels.
pub(crate) const ROW_COVER: f32 = 40.0;
/// Height of one playlist or album in the sidebar, in pixels.
pub(crate) const SIDEBAR_ROW_HEIGHT: f32 = 52.0;
/// Edge of a cover in the sidebar, in pixels.
pub(crate) const SIDEBAR_COVER: f32 = 40.0;
/// Edge of the cover in the player bar, in pixels.
pub(crate) const PLAYER_COVER: f32 = 52.0;
/// Edge of the round play buttons, in pixels.
pub(crate) const PLAY_BUTTON: f32 = 38.0;
/// Edge of the large play button beside the heading, in pixels.
pub(crate) const HERO_PLAY_BUTTON: f32 = 52.0;
/// Edge of a transport icon, in pixels.
pub(crate) const ICON: f32 = 18.0;
/// Edge of a shuffle, repeat or volume icon, in pixels.
pub(crate) const TOGGLE_ICON: f32 = 16.0;
/// Edge of the small icon beside the device name, in pixels.
pub(crate) const DEVICE_ICON: f32 = 14.0;
/// Edge of the play icon a hovered track row shows, in pixels.
pub(crate) const ROW_PLAY_ICON: f32 = 14.0;
/// Edge of the logo beside the wordmark, in pixels.
pub(crate) const LOGO: f32 = 24.0;
/// Edge of the round knob of a slider, in pixels.
pub(crate) const SLIDER_KNOB: f32 = 12.0;
/// Width of the volume slider, in pixels.
pub(crate) const VOLUME_SLIDER_WIDTH: f32 = 96.0;
/// Edge of the dot under an active toggle, in pixels.
pub(crate) const TOGGLE_DOT: f32 = 4.0;
/// Corner radius of a cover as a share of its edge, so small and large covers look alike.
pub(crate) const COVER_RADIUS_RATIO: f32 = 0.18;
/// Corner radius of the sidebar, the main area and the player bar, in pixels.
pub(crate) const PANEL_RADIUS: f32 = 16.0;
/// Space around and between the panels, in pixels.
pub(crate) const PANEL_GAP: f32 = 8.0;
/// Corner radius of a list row, in pixels.
pub(crate) const ROW_RADIUS: f32 = 12.0;
/// Cards inside a panel or a dialog.
pub(crate) const SURFACE_SUNKEN: u32 = 0x1b_19_18;
/// Edge of an icon in a settings row, in pixels.
pub(crate) const DIALOG_ICON: f32 = 20.0;
/// Edge of the round shuffle button beside the large play button, in pixels.
pub(crate) const HEADING_SHUFFLE_BUTTON: f32 = 44.0;
/// The window behind the panels.
pub(crate) const BACKGROUND: u32 = 0x0a_09_09;
/// Size of the page heading, in pixels.
pub(crate) const HEADING_SIZE: f32 = 56.0;
/// Edge of the cover beside the heading, in pixels.
pub(crate) const HEADING_COVER: f32 = 152.0;
/// Edge of the heart on the large liked songs tile, in pixels.
pub(crate) const HEADING_HEART: f32 = 64.0;
/// Edge of the shuffle icon beside the large play button, in pixels.
pub(crate) const HEADING_SHUFFLE_ICON: f32 = 20.0;
/// Width of the row number column, in pixels.
pub(crate) const INDEX_COLUMN_WIDTH: f32 = 36.0;
/// Width of the date column, in pixels.
pub(crate) const DATE_COLUMN_WIDTH: f32 = 120.0;
/// Width of the duration column, in pixels.
pub(crate) const DURATION_COLUMN_WIDTH: f32 = 56.0;
/// Width of the first window, in pixels.
pub(crate) const WINDOW_WIDTH: f32 = 1320.0;
/// Height of the first window, in pixels.
pub(crate) const WINDOW_HEIGHT: f32 = 840.0;
/// Smallest window width, in pixels.
pub(crate) const WINDOW_MIN_WIDTH: f32 = 900.0;
/// Smallest window height, in pixels.
pub(crate) const WINDOW_MIN_HEIGHT: f32 = 540.0;
