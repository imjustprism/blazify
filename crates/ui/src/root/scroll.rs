//! The track list's own scrollbar and middle-button autoscroll: hold the wheel
//! button and move the pointer away from where it was pressed, and the list
//! scrolls faster the further the pointer goes.

use std::rc::Rc;
use std::time::Duration;

use gpui::{
    AnyElement, Context, Div, MouseButton, MouseDownEvent, MouseMoveEvent, Pixels, Point,
    ScrollEvent, anchored, canvas, deferred, div, point, prelude::*, px, rgb,
};

use super::{Part, Root};
use crate::theme;

/// Shortest the scrollbar thumb gets, in pixels.
const MIN_THUMB: f32 = 36.0;
/// Width of the thumb, in pixels.
const THUMB_WIDTH: f32 = 6.0;
/// Width of the strip right of the rows that holds the thumb, in pixels.
const GUTTER: f32 = 14.0;
/// Color of the thumb at rest.
const THUMB: u32 = 0x3a_36_33;
/// How often autoscroll moves the list.
const AUTOSCROLL_TICK: Duration = Duration::from_millis(16);
/// Distance from the anchor, in pixels, inside which autoscroll stands still.
const AUTOSCROLL_DEAD_ZONE: f32 = 10.0;
/// Pixels scrolled per tick for each pixel the pointer is past the dead zone.
const AUTOSCROLL_GAIN: f32 = 0.22;
/// Edge of the marker drawn where autoscroll was started, in pixels.
const ANCHOR_MARKER: f32 = 28.0;
/// Edge of the dot in the anchor marker, in pixels.
const ANCHOR_DOT: f32 = 6.0;

/// Where the listener started a middle-button autoscroll and where the pointer is now.
#[derive(Debug, Clone, Copy)]
pub(super) struct Autoscroll {
    /// Where the wheel button went down, in window coordinates.
    anchor: Point<Pixels>,
    /// The pointer's height now, in window coordinates.
    pointer_y: Pixels,
}

/// The visible part of the list as a scrollbar sees it.
#[derive(Debug, Clone, Copy)]
struct Thumb {
    /// Distance from the top of the list to the top of the thumb.
    top: Pixels,
    /// Length of the thumb.
    height: Pixels,
    /// Farthest the list scrolls.
    max_scroll: Pixels,
    /// Height of the list's viewport.
    viewport: Pixels,
}

impl Root {
    /// Wraps the track list with its scrollbar and autoscroll handling.
    pub(super) fn scroll_layer(&self, list: AnyElement, cx: &mut Context<'_, Self>) -> Div {
        let bounds = Rc::clone(&self.list_bounds);
        let thumb = self.thumb().map(|thumb| {
            let is_grabbed = self.thumb_grab.is_some();
            div()
                .id("track-scrollbar")
                .absolute()
                .top(thumb.top)
                .right_0()
                .w(px(GUTTER))
                .h(thumb.height)
                .flex()
                .justify_center()
                .group("track-scrollbar")
                .cursor_pointer()
                .child(
                    div()
                        .w(px(THUMB_WIDTH))
                        .h_full()
                        .rounded_full()
                        .bg(rgb(if is_grabbed { theme::ACCENT } else { THUMB }))
                        .group_hover("track-scrollbar", |bar| bar.bg(rgb(theme::ACCENT))),
                )
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, event: &MouseDownEvent, _, cx| {
                        cx.stop_propagation();
                        this.grab_thumb(event.position.y);
                    }),
                )
        });
        let marker = self
            .autoscroll
            .map(|autoscroll| anchor_marker(autoscroll.anchor));
        div()
            .relative()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .flex_col()
                    .pr(px(GUTTER))
                    .child(list),
            )
            .child(
                canvas(move |drawn, _, _| bounds.set(drawn), |_, (), _, _| {})
                    .absolute()
                    .size_full(),
            )
            .children(thumb)
            .children(marker)
            .on_scroll(cx.listener(|this, _: &ScrollEvent, _, cx| {
                this.redraw(Part::Main, cx);
            }))
            .on_mouse_down(
                MouseButton::Middle,
                cx.listener(|this, event: &MouseDownEvent, _, cx| {
                    this.start_autoscroll(event.position, cx);
                }),
            )
            .on_mouse_up(
                MouseButton::Middle,
                cx.listener(|this, _, _, cx| this.stop_autoscroll(cx)),
            )
            .on_mouse_up_out(
                MouseButton::Middle,
                cx.listener(|this, _, _, cx| this.stop_autoscroll(cx)),
            )
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| this.release_thumb(cx)),
            )
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| this.release_thumb(cx)),
            )
            .on_mouse_move(cx.listener(|this, event: &MouseMoveEvent, _, cx| {
                this.follow_list_pointer(event, cx);
            }))
    }

    /// Returns where the thumb goes, `None` when the whole list fits.
    fn thumb(&self) -> Option<Thumb> {
        let state = self.track_scroll.0.borrow();
        let handle = &state.base_handle;
        let viewport = handle.bounds().size.height;
        let max_scroll = handle.max_offset().y;
        if max_scroll <= px(0.0) || viewport <= px(0.0) {
            return None;
        }
        let share = viewport / (viewport + max_scroll);
        let height = (viewport * share).max(px(MIN_THUMB)).min(viewport);
        let scrolled = (-handle.offset().y).clamp(px(0.0), max_scroll);
        let top = (viewport - height) * (scrolled / max_scroll);
        Some(Thumb {
            top,
            height,
            max_scroll,
            viewport,
        })
    }

    /// Scrolls the list so it is `scrolled` pixels from the top, kept in range.
    fn scroll_list_to(&self, scrolled: Pixels, max_scroll: Pixels) {
        let scrolled = scrolled.clamp(px(0.0), max_scroll);
        self.track_scroll
            .0
            .borrow()
            .base_handle
            .set_offset(point(px(0.0), -scrolled));
    }

    /// Starts dragging the thumb, remembering where on it the pointer is.
    fn grab_thumb(&mut self, pointer_y: Pixels) {
        if let Some(thumb) = self.thumb() {
            let top = self.list_bounds.get().origin.y + thumb.top;
            self.thumb_grab = Some(pointer_y - top);
        }
    }

    /// Ends a thumb drag.
    fn release_thumb(&mut self, cx: &mut Context<'_, Self>) {
        if self.thumb_grab.take().is_some() {
            self.redraw(Part::Main, cx);
        }
    }

    /// Moves the list with a dragged thumb, and follows the pointer while autoscrolling.
    fn follow_list_pointer(&mut self, event: &MouseMoveEvent, cx: &mut Context<'_, Self>) {
        if let Some(autoscroll) = self.autoscroll.as_mut() {
            autoscroll.pointer_y = event.position.y;
        }
        let Some(grab) = self.thumb_grab else {
            return;
        };
        if !event.dragging() {
            self.thumb_grab = None;
            self.redraw(Part::Main, cx);
            return;
        }
        let Some(thumb) = self.thumb() else {
            return;
        };
        let track = thumb.viewport - thumb.height;
        if track <= px(0.0) {
            return;
        }
        let top = event.position.y - self.list_bounds.get().origin.y - grab;
        self.scroll_list_to(thumb.max_scroll * (top / track), thumb.max_scroll);
        self.redraw(Part::Main, cx);
    }

    /// Starts autoscrolling from `anchor`.
    fn start_autoscroll(&mut self, anchor: Point<Pixels>, cx: &mut Context<'_, Self>) {
        self.autoscroll = Some(Autoscroll {
            anchor,
            pointer_y: anchor.y,
        });
        self.autoscroll_ticker = Some(cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(AUTOSCROLL_TICK).await;
                if this.update(cx, Self::step_autoscroll).is_err() {
                    break;
                }
            }
        }));
        self.redraw(Part::Main, cx);
    }

    /// Scrolls one tick by how far the pointer is from the anchor.
    fn step_autoscroll(&mut self, cx: &mut Context<'_, Self>) {
        let (Some(autoscroll), Some(thumb)) = (self.autoscroll, self.thumb()) else {
            return;
        };
        let distance = (autoscroll.pointer_y - autoscroll.anchor.y) / px(1.0);
        let past_dead_zone = (distance.abs() - AUTOSCROLL_DEAD_ZONE).max(0.0);
        if past_dead_zone == 0.0 {
            return;
        }
        let step = px(past_dead_zone * AUTOSCROLL_GAIN * distance.signum());
        let scrolled = -self.track_scroll.0.borrow().base_handle.offset().y;
        self.scroll_list_to(scrolled + step, thumb.max_scroll);
        self.redraw(Part::Main, cx);
    }

    /// Ends autoscroll.
    fn stop_autoscroll(&mut self, cx: &mut Context<'_, Self>) {
        self.autoscroll_ticker = None;
        if self.autoscroll.take().is_some() {
            self.redraw(Part::Main, cx);
        }
    }
}

/// Returns the round marker drawn where autoscroll started, at `anchor` in window coordinates.
fn anchor_marker(anchor: Point<Pixels>) -> impl IntoElement {
    let half = px(ANCHOR_MARKER / 2.0);
    deferred(
        anchored().position(anchor - point(half, half)).child(
            div()
                .size(px(ANCHOR_MARKER))
                .rounded_full()
                .border_2()
                .border_color(rgb(theme::ACCENT))
                .bg(rgb(theme::SURFACE_RAISED))
                .flex()
                .items_center()
                .justify_center()
                .child(
                    div()
                        .size(px(ANCHOR_DOT))
                        .rounded_full()
                        .bg(rgb(theme::ACCENT)),
                ),
        ),
    )
}
