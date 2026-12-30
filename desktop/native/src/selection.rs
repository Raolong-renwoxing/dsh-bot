//! Native transcript text selection and clipboard writes.
//!
//! GPUI 0.3 renders static text without a selection model. Each text surface
//! registers its live `TextLayout`; a selection is two character offsets in
//! that message's block order, so highlighting and copying never depend on
//! HTML, flattened DOM state, or what happened to remain mounted on screen.
use gpui::{
    App, Bounds, ClipboardItem, DispatchPhase, Element, ElementId, FocusHandle, GlobalElementId,
    Hitbox, HitboxBehavior, HighlightStyle, InspectorElementId, LayoutId, MouseButton, MouseDownEvent,
    MouseMoveEvent, MouseUpEvent, Pixels, Point, SharedString, StyledText, TextLayout, Window, fill,
    px, rgba,
};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use std::{
    cell::RefCell,
    cmp::Ordering,
    collections::HashMap,
    ops::Range,
    rc::Rc,
    time::Duration,
};
use unicode_segmentation::UnicodeSegmentation;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TextPoint {
    part: usize,
    cell: usize,
    offset: usize,
}

impl TextPoint {
    fn key(self) -> (usize, usize) {
        (self.part, self.cell)
    }
}

impl Ord for TextPoint {
    fn cmp(&self, other: &Self) -> Ordering {
        self.key()
            .cmp(&other.key())
            .then(self.offset.cmp(&other.offset))
    }
}

impl PartialOrd for TextPoint {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct SurfaceKey {
    message: SharedString,
    part: usize,
    cell: usize,
}

impl SurfaceKey {
    pub fn new(message: impl Into<SharedString>, part: usize, cell: usize) -> Self {
        Self {
            message: message.into(),
            part,
            cell,
        }
    }
}

#[derive(Clone)]
struct Surface {
    text: SharedString,
    layout: TextLayout,
    bounds: Bounds<Pixels>,
    part: usize,
    cell: usize,
    seen: u64,
}

#[derive(Clone)]
struct Current {
    message: SharedString,
    anchor: TextPoint,
    head: TextPoint,
}

impl Current {
    fn ordered(&self) -> (TextPoint, TextPoint) {
        if self.anchor <= self.head {
            (self.anchor, self.head)
        } else {
            (self.head, self.anchor)
        }
    }
}

struct Drag {
    message: SharedString,
    origin: Point<Pixels>,
    moved: bool,
}

#[derive(Default)]
struct Inner {
    frame: u64,
    current: Option<Current>,
    drag: Option<Drag>,
    menu: Option<(Point<Pixels>, String)>,
    surfaces: HashMap<SurfaceKey, Surface>,
}

#[derive(Clone, Default)]
pub struct Selection {
    inner: Rc<RefCell<Inner>>,
}

impl Selection {
    pub fn begin_frame(&self) -> u64 {
        let mut inner = self.inner.borrow_mut();
        inner.frame = inner.frame.wrapping_add(1).max(1);
        inner.frame
    }

    pub fn clear(&self) {
        let mut inner = self.inner.borrow_mut();
        inner.current = None;
        inner.drag = None;
        inner.menu = None;
    }

    pub fn menu(&self) -> Option<(Point<Pixels>, String)> {
        self.inner.borrow().menu.clone()
    }

    pub fn close_menu(&self) {
        self.inner.borrow_mut().menu = None;
    }

    pub fn has_menu(&self) -> bool {
        self.inner.borrow().menu.is_some()
    }

    fn context_click(
        &self,
        key: &SurfaceKey,
        offset: usize,
        position: Point<Pixels>,
    ) {
        let Some(surface) = self.surface(key) else {
            return;
        };
        let reuse = self.inner.borrow().current.as_ref().is_some_and(|current| {
            current.message == key.message && current.anchor != current.head
        });
        if !reuse {
            let offset = boundary(&surface.text, offset);
            let range = word_range(&surface.text, offset);
            let range = if range.is_empty() && offset < surface.text.len() {
                let end = offset
                    + surface.text[offset..]
                        .chars()
                        .next()
                        .map_or(0, char::len_utf8);
                offset..end
            } else {
                range
            };
            let mut inner = self.inner.borrow_mut();
            inner.current = Some(Current {
                message: key.message.clone(),
                anchor: TextPoint {
                    part: key.part,
                    cell: key.cell,
                    offset: range.start,
                },
                head: TextPoint {
                    part: key.part,
                    cell: key.cell,
                    offset: range.end,
                },
            });
            inner.drag = None;
        }
        let text = if reuse {
            self.selected_text()
        } else {
            let inner = self.inner.borrow();
            let current = inner.current.as_ref();
            current.and_then(|current| {
                let (start, end) = current.ordered();
                let from = boundary(&surface.text, start.offset);
                let to = boundary(&surface.text, end.offset);
                (from < to).then(|| surface.text[from..to].to_string())
            })
        };
        if let Some(text) = text {
            self.inner.borrow_mut().menu = Some((position, text));
        }
    }

    pub fn selected_text(&self) -> Option<String> {
        let inner = self.inner.borrow();
        let current = inner.current.as_ref()?;
        let (start, end) = current.ordered();
        if start == end {
            return None;
        }
        let mut surfaces: Vec<_> = inner
            .surfaces
            .iter()
            .filter(|(key, _)| key.message == current.message)
            .filter(|(_, surface)| {
                (surface.part, surface.cell) >= start.key()
                    && (surface.part, surface.cell) <= end.key()
            })
            .collect();
        surfaces.sort_by_key(|(_, surface)| (surface.part, surface.cell));
        let mut text = String::new();
        let mut previous: Option<(usize, usize)> = None;
        for (key, surface) in surfaces {
            let from = if (key.part, key.cell) == start.key() {
                boundary(&surface.text, start.offset)
            } else {
                0
            };
            let to = if (key.part, key.cell) == end.key() {
                boundary(&surface.text, end.offset)
            } else {
                boundary(&surface.text, surface.text.len())
            };
            if from >= to {
                continue;
            }
            if let Some(last) = previous {
                // Cells in one table row read as tab-separated columns. Blocks,
                // code lines and rows keep their line break.
                text.push(if last.0 == key.part { '\t' } else { '\n' });
            }
            text.push_str(&surface.text[from..to]);
            previous = Some((key.part, key.cell));
        }
        (!text.is_empty()).then_some(text)
    }

    fn click(
        &self,
        key: &SurfaceKey,
        offset: usize,
        click_count: usize,
        shift: bool,
        position: Point<Pixels>,
    ) {
        let Some(surface) = self.surface(key) else {
            return;
        };
        let offset = boundary(&surface.text, offset);
        let mut inner = self.inner.borrow_mut();
        inner.menu = None;
        if click_count >= 3 {
            inner.current = Some(Current {
                message: key.message.clone(),
                anchor: TextPoint {
                    part: key.part,
                    cell: key.cell,
                    offset: 0,
                },
                head: TextPoint {
                    part: key.part,
                    cell: key.cell,
                    offset: surface.text.len(),
                },
            });
            inner.drag = None;
            return;
        }
        if click_count == 2 {
            let range = word_range(&surface.text, offset);
            inner.current = Some(Current {
                message: key.message.clone(),
                anchor: TextPoint {
                    part: key.part,
                    cell: key.cell,
                    offset: range.start,
                },
                head: TextPoint {
                    part: key.part,
                    cell: key.cell,
                    offset: range.end,
                },
            });
            inner.drag = None;
            return;
        }
        let point = TextPoint {
            part: key.part,
            cell: key.cell,
            offset,
        };
        if shift && let Some(current) = inner.current.as_mut().filter(|c| c.message == key.message)
        {
            current.head = point;
            inner.drag = None;
            return;
        }
        inner.current = Some(Current {
            message: key.message.clone(),
            anchor: point,
            head: point,
        });
        inner.drag = Some(Drag {
            message: key.message.clone(),
            origin: position,
            moved: false,
        });
    }

    fn move_drag(&self, position: Point<Pixels>) -> bool {
        let message = {
            let inner = self.inner.borrow();
            let Some(drag) = inner.drag.as_ref() else {
                return false;
            };
            if !drag.moved
                && (position.x - drag.origin.x).abs() < px(3.)
                && (position.y - drag.origin.y).abs() < px(3.)
            {
                return false;
            }
            drag.message.clone()
        };
        let hit = {
            let inner = self.inner.borrow();
            inner.hit_test(&message, position)
        };
        let mut inner = self.inner.borrow_mut();
        if let Some(drag) = inner.drag.as_mut() {
            drag.moved = true;
        }
        if let Some((key, offset)) = hit
            && let Some(current) = inner.current.as_mut()
            && current.message == key.message
        {
            current.head = TextPoint {
                part: key.part,
                cell: key.cell,
                offset,
            };
        }
        true
    }

    /// Returns whether this release ended an actual drag rather than a click.
    fn end_drag(&self) -> bool {
        let mut inner = self.inner.borrow_mut();
        let Some(drag) = inner.drag.take() else {
            return false;
        };
        if !drag.moved {
            inner.current = None;
        }
        drag.moved
    }

    fn touch(
        &self,
        key: SurfaceKey,
        text: SharedString,
        layout: TextLayout,
        bounds: Bounds<Pixels>,
        frame: u64,
    ) {
        let mut inner = self.inner.borrow_mut();
        let (part, cell) = (key.part, key.cell);
        inner.surfaces.insert(
            key,
            Surface {
                text,
                layout,
                bounds,
                part,
                cell,
                seen: frame,
            },
        );
    }

    fn surface(&self, key: &SurfaceKey) -> Option<Surface> {
        let inner = self.inner.borrow();
        inner
            .surfaces
            .get(key)
            .filter(|surface| surface.seen == inner.frame)
            .cloned()
    }

    fn range_for(&self, key: &SurfaceKey, len: usize) -> Option<Range<usize>> {
        let inner = self.inner.borrow();
        let current = inner.current.as_ref()?;
        if current.message != key.message {
            return None;
        }
        let (start, end) = current.ordered();
        let here = (key.part, key.cell);
        if here < start.key() || here > end.key() {
            return None;
        }
        let from = if here == start.key() { start.offset } else { 0 };
        let to = if here == end.key() { end.offset } else { len };
        (from < to).then_some(from..to.min(len))
    }

    fn hit_local(&self, key: &SurfaceKey, layout: &TextLayout, position: Point<Pixels>) -> usize {
        match layout.index_for_position(position) {
            Ok(index) | Err(index) => boundary_for_surface(self, key, index),
        }
    }
}

impl Inner {
    fn hit_test(&self, message: &SharedString, position: Point<Pixels>) -> Option<(SurfaceKey, usize)> {
        let mut best: Option<(&SurfaceKey, &Surface)> = None;
        for (key, surface) in &self.surfaces {
            if &key.message != message || surface.seen != self.frame {
                continue;
            }
            if surface.bounds.contains(&position) {
                let index = match surface.layout.index_for_position(position) {
                    Ok(index) | Err(index) => boundary(&surface.text, index),
                };
                return Some((key.clone(), index));
            }
            let distance = if position.y < surface.bounds.top() {
                surface.bounds.top() - position.y
            } else if position.y > surface.bounds.bottom() {
                position.y - surface.bounds.bottom()
            } else {
                px(0.)
            };
            if best.as_ref().is_none_or(|(_, current)| {
                let current_distance = if position.y < current.bounds.top() {
                    current.bounds.top() - position.y
                } else if position.y > current.bounds.bottom() {
                    position.y - current.bounds.bottom()
                } else {
                    px(0.)
                };
                distance < current_distance
            }) {
                best = Some((key, surface));
            }
        }
        let (key, surface) = best?;
        // Clamp an x outside the text box to the nearest cursor in the line.
        let x = position.x.clamp(surface.bounds.left(), surface.bounds.right());
        let y = position
            .y
            .clamp(surface.bounds.top(), surface.bounds.bottom() - px(0.5));
        let point = Point::new(x, y);
        let index = match surface.layout.index_for_position(point) {
            Ok(index) | Err(index) => boundary(&surface.text, index),
        };
        Some((key.clone(), index))
    }
}

// The registry is shared while a native element is painted. This helper lets
// the local hit test clamp through the same registry without cloning a layout.
fn boundary_for_surface(selection: &Selection, key: &SurfaceKey, index: usize) -> usize {
    selection
        .inner
        .borrow()
        .surfaces
        .get(key)
        .map_or(index, |surface| boundary(&surface.text, index))
}

fn boundary(text: &str, index: usize) -> usize {
    let mut index = index.min(text.len());
    while index > 0 && !text.is_char_boundary(index) {
        index -= 1;
    }
    index
}

fn word_range(text: &str, index: usize) -> Range<usize> {
    let index = boundary(text, index);
    let index = if index == text.len() && index > 0 {
        text[..index]
            .char_indices()
            .next_back()
            .map_or(0, |(at, _)| at)
    } else {
        index
    };
    for (at, word) in text.split_word_bound_indices() {
        let end = at + word.len();
        if at <= index && index < end {
            if !word.chars().any(char::is_whitespace) {
                return at..end;
            }
            return index..(index + text[index..].chars().next().map_or(0, char::len_utf8));
        }
    }
    index..index
}

/// Copy text, retrying the brief periods when another Windows process owns the
/// clipboard. GPUI's writer reports no error, so read back before claiming success.
pub fn copy_text(cx: &mut App, text: &str) -> bool {
    if text.is_empty() {
        return false;
    }
    for attempt in 0..5 {
        cx.write_to_clipboard(ClipboardItem::new_string(text.to_owned()));
        if cx
            .read_from_clipboard()
            .and_then(|item| item.text())
            .is_some_and(|copied| copied == text)
        {
            return true;
        }
        if attempt < 4 {
            std::thread::sleep(Duration::from_millis(12));
        }
    }
    false
}

/// The composer is a Win32 child edit. Clicking transcript text must move real
/// keyboard focus back to the GPUI window or Ctrl+C would copy the draft.
fn focus_native(window: &Window) {
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::SetFocus;
    if let Ok(handle) = HasWindowHandle::window_handle(window)
        && let RawWindowHandle::Win32(win32) = handle.as_raw()
    {
        unsafe {
            SetFocus(win32.hwnd.get() as _);
        }
    }
}

fn paint_range(
    layout: &TextLayout,
    text: &str,
    range: Range<usize>,
    window: &mut Window,
    color: gpui::Rgba,
) {
    let bounds = layout.bounds();
    let line_height = layout.line_height();
    let mut index = boundary(text, range.start);
    let end = boundary(text, range.end);
    while index < end {
        let next = text[index..]
            .chars()
            .next()
            .map_or(end, |ch| (index + ch.len_utf8()).min(end));
        let Some(start_pos) = layout.position_for_index(index) else {
            break;
        };
        let Some(end_pos) = layout.position_for_index(next) else {
            break;
        };
        if (end_pos.y - start_pos.y).abs() < px(0.5) {
            let left = start_pos.x.min(end_pos.x);
            let right = start_pos.x.max(end_pos.x);
            if right > left {
                window.paint_quad(fill(
                    Bounds::new(Point::new(left, start_pos.y), gpui::size(right - left, line_height)),
                    color,
                ));
            }
        } else {
            // The selection continues on the next wrapped visual line.
            let left = start_pos.x;
            let right = bounds.right().max(left);
            window.paint_quad(fill(
                Bounds::new(Point::new(left, start_pos.y), gpui::size(right - left, line_height)),
                color,
            ));
        }
        index = next;
    }
}

/// A styled text surface that registers its layout, paints selection under the
/// glyphs and handles drag, word, paragraph, Shift-click and link gestures.
pub struct SelectableText {
    key: SurfaceKey,
    raw: SharedString,
    styled: StyledText,
    links: Vec<(Range<usize>, String)>,
    selection: Selection,
    focus: FocusHandle,
    frame: u64,
}

impl SelectableText {
    pub fn new(
        key: SurfaceKey,
        raw: SharedString,
        highlights: impl IntoIterator<Item = (Range<usize>, HighlightStyle)>,
        links: Vec<(Range<usize>, String)>,
        selection: Selection,
        focus: FocusHandle,
        frame: u64,
    ) -> Self {
        let styled = StyledText::new(raw.clone()).with_highlights(highlights);
        Self {
            key,
            raw,
            styled,
            links,
            selection,
            focus,
            frame,
        }
    }
}

pub struct SelectableTextState {
    hitbox: Hitbox,
    layout: TextLayout,
}

impl Element for SelectableText {
    type RequestLayoutState = ();
    type PrepaintState = SelectableTextState;

    fn id(&self) -> Option<ElementId> {
        Some(ElementId::Name(
            format!(
                "select-{}-{}-{}",
                self.key.message, self.key.part, self.key.cell
            )
            .into(),
        ))
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        id: Option<&GlobalElementId>,
        inspector: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, Self::RequestLayoutState) {
        self.styled.request_layout(id, inspector, window, cx)
    }

    fn prepaint(
        &mut self,
        id: Option<&GlobalElementId>,
        inspector: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        request: &mut Self::RequestLayoutState,
        window: &mut Window,
        cx: &mut App,
    ) -> Self::PrepaintState {
        self.styled
            .prepaint(id, inspector, bounds, request, window, cx);
        let layout = self.styled.layout().clone();
        self.selection.touch(
            self.key.clone(),
            self.raw.clone(),
            layout.clone(),
            bounds,
            self.frame,
        );
        let hitbox = window.insert_hitbox(bounds, HitboxBehavior::Normal);
        SelectableTextState { hitbox, layout }
    }

    fn paint(
        &mut self,
        id: Option<&GlobalElementId>,
        inspector: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        request: &mut Self::RequestLayoutState,
        state: &mut Self::PrepaintState,
        window: &mut Window,
        cx: &mut App,
    ) {
        if let Some(range) = self.selection.range_for(&self.key, self.raw.len()) {
            paint_range(&state.layout, &self.raw, range, window, rgba(0x4c8dff66));
        }
        self.styled.paint(
            id,
            inspector,
            bounds,
            request,
            &mut (),
            window,
            cx,
        );

        let hitbox = state.hitbox.clone();
        let layout = state.layout.clone();
        let key = self.key.clone();
        let selection = self.selection.clone();
        let focus = self.focus.clone();
        let links = self.links.clone();
        window.on_mouse_event({
            let hitbox = hitbox.clone();
            let layout = layout.clone();
            let key = key.clone();
            let selection = selection.clone();
            let focus = focus.clone();
            move |event: &MouseDownEvent, phase, window, cx| {
                if phase != DispatchPhase::Bubble || !hitbox.is_hovered(window) {
                    return;
                }
                if event.button == MouseButton::Right {
                    focus_native(window);
                    window.focus(&focus, cx);
                    let offset = selection.hit_local(&key, &layout, event.position);
                    selection.context_click(&key, offset, event.position);
                    cx.stop_propagation();
                    window.refresh();
                    return;
                }
                if !event.is_focusing() {
                    return;
                }
                focus_native(window);
                window.focus(&focus, cx);
                let offset = selection.hit_local(&key, &layout, event.position);
                selection.click(
                    &key,
                    offset,
                    event.click_count,
                    event.modifiers.shift,
                    event.position,
                );
                cx.stop_propagation();
                window.refresh();
            }
        });
        window.on_mouse_event({
            let selection = selection.clone();
            move |event: &MouseMoveEvent, phase, window, _| {
                if phase == DispatchPhase::Bubble
                    && event.dragging()
                    && selection.move_drag(event.position)
                {
                    window.refresh();
                }
            }
        });
        window.on_mouse_event({
            let selection = selection.clone();
            let layout = layout.clone();
            let key = key.clone();
            let links = links.clone();
            move |event: &MouseUpEvent, phase, window, cx| {
                if phase != DispatchPhase::Bubble || event.button != MouseButton::Left {
                    return;
                }
                let active = selection.inner.borrow().drag.is_some();
                let moved = selection.end_drag();
                if !active || moved || event.click_count > 1 || !hitbox.is_hovered(window) {
                    if active {
                        window.refresh();
                    }
                    return;
                }
                let offset = selection.hit_local(&key, &layout, event.position);
                if let Some((_, url)) = links.iter().find(|(range, _)| range.contains(&offset)) {
                    cx.stop_propagation();
                    cx.open_url(url);
                }
                window.refresh();
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    impl Selection {
        fn test_surface(&self, part: usize, cell: usize, text: &str) {
            self.touch(
                SurfaceKey::new("m", part, cell),
                SharedString::from(text.to_owned()),
                TextLayout::default(),
                Bounds::default(),
                1,
            );
        }

        fn test_select(&self, anchor: TextPoint, head: TextPoint) {
            self.inner.borrow_mut().current = Some(Current {
                message: SharedString::from("m"),
                anchor,
                head,
            });
        }
    }

    fn point(part: usize, cell: usize, offset: usize) -> TextPoint {
        TextPoint {
            part,
            cell,
            offset,
        }
    }

    #[test]
    fn word_and_unicode_boundaries_are_safe() {
        assert_eq!(boundary("中文🙂abc", 4), 3);
        let text = "hello world";
        let range = word_range(text, 7);
        assert_eq!(&text[range], "world");
        let range = word_range("你好，世界", 4);
        assert!(!&"你好，世界"[range].is_empty());
    }

    #[test]
    fn selection_spans_blocks_code_and_table_cells() {
        let selection = Selection::default();
        selection.test_surface(0, 0, "hello world");
        selection.test_surface(1, 0, "第二段🙂");
        selection.test_surface(2, 0, "A");
        selection.test_surface(2, 1, "B");
        selection.test_select(point(2, 1, 1), point(0, 0, 6));
        assert_eq!(
            selection.selected_text().as_deref(),
            Some("world\n第二段🙂\nA\tB")
        );
    }

    #[test]
    fn another_surface_releasing_the_mouse_keeps_a_finished_drag() {
        let selection = Selection::default();
        selection.test_surface(0, 0, "hello world");
        selection.test_select(point(0, 0, 0), point(0, 0, 5));
        selection.inner.borrow_mut().drag = Some(Drag {
            message: SharedString::from("m"),
            origin: Point::default(),
            moved: true,
        });
        assert!(selection.end_drag());
        assert_eq!(selection.selected_text().as_deref(), Some("hello"));
        // Every visible surface gets the release event. The ones that no longer
        // own the drag must not treat it as a click and clear the selection.
        assert!(!selection.end_drag());
        assert_eq!(selection.selected_text().as_deref(), Some("hello"));
    }

    #[test]
    fn a_caret_and_invalid_byte_offsets_never_copy_partial_glyphs() {
        let selection = Selection::default();
        selection.test_surface(0, 0, "中文🙂");
        selection.test_select(point(0, 0, 1), point(0, 0, 1));
        assert_eq!(selection.selected_text(), None);
        selection.test_select(point(0, 0, 0), point(0, 0, 4));
        assert_eq!(selection.selected_text().as_deref(), Some("中"));
        selection.test_select(point(0, 0, 0), point(0, 0, 999));
        assert_eq!(selection.selected_text().as_deref(), Some("中文🙂"));
    }
}
