//! Paint the rail after the viewport has resolved this frame's overflow.
//! Keeping it out of the content layout also keeps palette item indices intact.
use crate::view::Theme;
use gpui::{prelude::*, *};
use std::{cell::Cell, rc::Rc};

const INSET: f32 = 6.;
const WIDTH: f32 = 12.;
const MIN_THUMB: f32 = 28.;

#[derive(Clone, Copy, Debug, PartialEq)]
struct Thumb {
    height: f32,
    travel: f32,
    top: f32,
}

impl Thumb {
    fn new(viewport: f32, max: f32, offset: f32) -> Option<Self> {
        let track = viewport - 2. * INSET;
        if track <= MIN_THUMB || max <= 0. {
            return None;
        }
        let height = (track * viewport / (viewport + max)).max(MIN_THUMB);
        let travel = track - height;
        (travel > 0.).then(|| Self {
            height,
            travel,
            top: travel * (offset / max).clamp(0., 1.),
        })
    }

    fn grab(self, y: f32) -> f32 {
        if (self.top..=self.top + self.height).contains(&y) {
            y - self.top
        } else {
            self.height / 2.
        }
    }

    fn ratio(self, y: f32, grab: f32) -> f32 {
        ((y - grab) / self.travel).clamp(0., 1.)
    }
}

#[derive(Clone)]
enum Target {
    Chat(ListState),
    Pane(ScrollHandle),
}

impl Target {
    fn metrics(&self) -> (Bounds<Pixels>, f32, f32) {
        let (bounds, max, offset) = match self {
            Self::Chat(list) => (
                list.viewport_bounds(),
                list.max_offset_for_scrollbar(),
                list.scroll_px_offset_for_scrollbar(),
            ),
            Self::Pane(handle) => (handle.bounds(), handle.max_offset(), handle.offset()),
        };
        (bounds, max.y.into(), -f32::from(offset.y))
    }

    fn set_y(&self, y: f32) {
        match self {
            // Pixel zero can resolve past an unmeasured prefix in a virtual list.
            Self::Chat(list) if y <= 0. => list.scroll_to(ListOffset {
                item_ix: 0,
                offset_in_item: px(0.),
            }),
            Self::Chat(list) => list.set_offset_from_scrollbar(point(px(0.), px(-y))),
            Self::Pane(handle) => handle.set_offset(point(handle.offset().x, px(-y))),
        }
    }
}

// Keep each drag scoped to its visible pane. A modal occludes the root's
// hover hitbox, so listen in the window's capture phase until release.
struct Drag {
    target: Target,
    grab: Cell<Option<f32>>,
}

impl Drag {
    fn start(&self, thumb: Thumb, y: f32, max: f32) {
        if let Target::Chat(list) = &self.target {
            list.scrollbar_drag_started();
        }
        let grab = thumb.grab(y);
        if !(thumb.top..=thumb.top + thumb.height).contains(&y) {
            self.target.set_y(max * thumb.ratio(y, grab));
        }
        self.grab.set(Some(grab));
    }

    fn finish(&self) {
        if self.grab.take().is_some() {
            if let Target::Chat(list) = &self.target {
                list.scrollbar_drag_ended();
            }
        }
    }

    fn listen(self: Rc<Self>, window: &mut Window) {
        let drag = self.clone();
        window.on_mouse_event(move |ev: &MouseUpEvent, phase, window, _| {
            if phase.capture() && ev.button == MouseButton::Left && drag.grab.get().is_some() {
                drag.finish();
                window.refresh();
            }
        });
        window.on_mouse_event(move |ev: &MouseMoveEvent, phase, window, _| {
            if !phase.capture() {
                return;
            }
            let Some(grab) = self.grab.get() else { return };
            if !ev.dragging() {
                self.finish();
                return;
            }
            let (bounds, max, offset) = self.target.metrics();
            if let Some(thumb) = Thumb::new(bounds.size.height.into(), max, offset) {
                let y = f32::from(ev.position.y - bounds.top()) - INSET;
                self.target.set_y(max * thumb.ratio(y, grab));
                window.refresh();
            }
        });
    }
}

impl Drop for Drag {
    fn drop(&mut self) {
        self.finish();
    }
}

pub(crate) trait Scrollable {
    fn scrollbar(self, t: Theme) -> AnyElement;
    fn scrollbar_with(self, handle: &ScrollHandle, t: Theme) -> AnyElement;
}

impl Scrollable for Stateful<Div> {
    fn scrollbar(self, t: Theme) -> AnyElement {
        Pane {
            content: self,
            handle: None,
            t,
        }
        .into_any_element()
    }

    fn scrollbar_with(self, handle: &ScrollHandle, t: Theme) -> AnyElement {
        Pane {
            content: self,
            handle: Some(handle.clone()),
            t,
        }
        .into_any_element()
    }
}

#[derive(IntoElement)]
struct Pane {
    content: Stateful<Div>,
    handle: Option<ScrollHandle>,
    t: Theme,
}

impl RenderOnce for Pane {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let id = Element::id(&self.content).expect("stateful scroll pane");
        let handle = self.handle.unwrap_or_else(|| {
            window
                .use_keyed_state((id.clone(), "scroll"), cx, |_, _| ScrollHandle::new())
                .read(cx)
                .clone()
        });
        Area {
            id,
            content: self
                .content
                .overflow_y_scroll()
                .track_scroll(&handle)
                .into_any_element(),
            target: Target::Pane(handle),
            t: self.t,
        }
    }
}

pub(crate) fn transcript(
    content: impl IntoElement,
    list: &ListState,
    t: Theme,
) -> impl IntoElement {
    Area {
        id: "transcript".into(),
        content: content.into_any_element(),
        target: Target::Chat(list.clone()),
        t,
    }
}

struct Area {
    id: ElementId,
    content: AnyElement,
    target: Target,
    t: Theme,
}

impl Element for Area {
    type RequestLayoutState = ();
    type PrepaintState = Option<(AnyElement, Rc<Drag>)>;

    fn id(&self) -> Option<ElementId> {
        Some((self.id.clone(), "rail").into())
    }

    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        (self.content.request_layout(window, cx), ())
    }

    fn prepaint(
        &mut self,
        id: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) -> Self::PrepaintState {
        self.content.prepaint(window, cx);
        let (bounds, max, offset) = self.target.metrics();
        let thumb = Thumb::new(bounds.size.height.into(), max, offset)?;
        let left = match self.target {
            Target::Chat(_) => bounds.right(),
            Target::Pane(_) => bounds.right() - px(WIDTH),
        };
        let top = bounds.top() + px(INSET);
        let height = bounds.size.height - px(2. * INSET);
        let drag = window.with_element_state(id.unwrap(), |prev: Option<Rc<Drag>>, _| {
            let drag = prev.unwrap_or_else(|| {
                Rc::new(Drag {
                    target: self.target.clone(),
                    grab: Cell::new(None),
                })
            });
            (drag.clone(), drag)
        });
        let pressed = drag.clone();
        let t = self.t;
        let mut rail = div()
            .id("track")
            .relative()
            .w(px(WIDTH))
            .h(height)
            .block_mouse_except_scroll()
            .on_mouse_down(MouseButton::Left, move |ev, window, cx| {
                pressed.start(thumb, f32::from(ev.position.y - top), max);
                cx.stop_propagation();
                window.refresh();
            })
            .child(
                div()
                    .id("thumb")
                    .absolute()
                    .top(px(thumb.top))
                    .right(px(1.))
                    .w(px(4.))
                    .h(px(thumb.height))
                    .rounded_full()
                    .bg(rgb(t.scroll_thumb()))
                    .hover(move |s| s.w(px(6.)).bg(rgb(t.accent))),
            )
            .into_any_element();
        rail.prepaint_as_root(
            point(left, top),
            size(px(WIDTH).into(), height.into()),
            window,
            cx,
        );
        Some((rail, drag))
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut (),
        rail: &mut Self::PrepaintState,
        window: &mut Window,
        cx: &mut App,
    ) {
        // GPUI applies wheel deltas to every hovered scroll container. Register
        // before the content so our bubble callback runs after the inner div,
        // but before its parent. Pass through only at a scroll boundary.
        if let Target::Pane(handle) = &self.target {
            let handle = handle.clone();
            let mut before = px(0.);
            window.on_mouse_event(move |_: &ScrollEvent, phase, _, cx| {
                if phase.capture() {
                    before = handle.offset().y;
                } else {
                    let mut offset = handle.offset();
                    if offset.y == before {
                        return;
                    }
                    offset.y = offset.y.clamp(-handle.max_offset().y, px(0.));
                    handle.set_offset(offset);
                    if offset.y != before {
                        cx.stop_propagation();
                    }
                }
            });
        }
        self.content.paint(window, cx);
        if let Some((rail, drag)) = rail {
            drag.clone().listen(window);
            rail.paint(window, cx);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Target, Thumb};
    use gpui::{ListAlignment, ListOffset, ListState, px};

    #[test]
    fn jumping_to_top_includes_unmeasured_messages() {
        let list = ListState::new(100, ListAlignment::Top, px(180.));
        list.scroll_to(ListOffset {
            item_ix: 96,
            offset_in_item: px(4.),
        });
        Target::Chat(list.clone()).set_y(0.);
        assert_eq!(list.logical_scroll_top().item_ix, 0);
        assert_eq!(list.logical_scroll_top().offset_in_item, px(0.));
    }

    #[test]
    fn hides_when_content_fits_or_composer_leaves_no_room() {
        for height in [0., 12., 27., 40.] {
            assert!(Thumb::new(height, 100., 0.).is_none());
        }
        assert!(Thumb::new(100., 0., 0.).is_none());
    }

    #[test]
    fn track_click_centers_and_drag_preserves_grab_outside_track() {
        let thumb = Thumb::new(100., 100., 50.).unwrap();
        assert_eq!(
            thumb,
            Thumb {
                height: 44.,
                travel: 44.,
                top: 22.
            }
        );
        let grab = thumb.grab(26.);
        assert_eq!(grab, 4.);
        assert_eq!(thumb.ratio(26., grab), 0.5);
        assert_eq!(thumb.ratio(-30., grab), 0.);
        assert_eq!(thumb.ratio(100., grab), 1.);
        let long = Thumb::new(100., 900., 950.).unwrap();
        assert_eq!(
            long,
            Thumb {
                height: 28.,
                travel: 60.,
                top: 60.
            }
        );
        assert_eq!(long.ratio(44., long.grab(44.)), 0.5);
    }
}
