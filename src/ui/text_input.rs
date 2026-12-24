use std::ops::Range;

use gpui::{
    App, AvailableSpace, Bounds, ClipboardItem, Context, CursorStyle, ElementId,
    ElementInputHandler, Entity, EntityInputHandler, EventEmitter, FocusHandle, Focusable,
    GlobalElementId, Hsla, KeyBinding, LayoutId, MouseButton, MouseDownEvent, MouseMoveEvent,
    MouseUpEvent, PaintQuad, Pixels, Point, SharedString, Style, TextAlign, TextRun,
    UTF16Selection, UnderlineStyle, Window, WrappedLine, actions, div, fill, point, prelude::*, px,
    relative, size,
};
use smallvec::SmallVec;
use unicode_segmentation::UnicodeSegmentation;

use crate::theme::{KipPalette, ThemeMode};

actions!(
    kip_input,
    [
        Backspace,
        Delete,
        Left,
        Right,
        Up,
        Down,
        SelectLeft,
        SelectRight,
        SelectUp,
        SelectDown,
        SelectHome,
        SelectEnd,
        SelectAll,
        Home,
        End,
        Paste,
        Cut,
        Copy,
        Undo,
        Redo,
        Submit,
        InsertNewline,
    ]
);

pub fn bind_input_keys(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("backspace", Backspace, Some("KipTextInput")),
        KeyBinding::new("delete", Delete, Some("KipTextInput")),
        KeyBinding::new("left", Left, Some("KipTextInput")),
        KeyBinding::new("right", Right, Some("KipTextInput")),
        KeyBinding::new("up", Up, Some("KipTextInput")),
        KeyBinding::new("down", Down, Some("KipTextInput")),
        KeyBinding::new("shift-left", SelectLeft, Some("KipTextInput")),
        KeyBinding::new("shift-right", SelectRight, Some("KipTextInput")),
        KeyBinding::new("shift-up", SelectUp, Some("KipTextInput")),
        KeyBinding::new("shift-down", SelectDown, Some("KipTextInput")),
        KeyBinding::new("shift-home", SelectHome, Some("KipTextInput")),
        KeyBinding::new("shift-end", SelectEnd, Some("KipTextInput")),
        KeyBinding::new("home", Home, Some("KipTextInput")),
        KeyBinding::new("end", End, Some("KipTextInput")),
        KeyBinding::new("enter", Submit, Some("KipTextInput")),
        KeyBinding::new("shift-enter", InsertNewline, Some("KipTextInput")),
        // Windows / Linux bindings
        KeyBinding::new("ctrl-a", SelectAll, Some("KipTextInput")),
        KeyBinding::new("ctrl-v", Paste, Some("KipTextInput")),
        KeyBinding::new("ctrl-c", Copy, Some("KipTextInput")),
        KeyBinding::new("ctrl-x", Cut, Some("KipTextInput")),
        KeyBinding::new("ctrl-z", Undo, Some("KipTextInput")),
        KeyBinding::new("ctrl-y", Redo, Some("KipTextInput")),
        KeyBinding::new("ctrl-shift-z", Redo, Some("KipTextInput")),
        // macOS bindings
        KeyBinding::new("cmd-a", SelectAll, Some("KipTextInput")),
        KeyBinding::new("cmd-v", Paste, Some("KipTextInput")),
        KeyBinding::new("cmd-c", Copy, Some("KipTextInput")),
        KeyBinding::new("cmd-x", Cut, Some("KipTextInput")),
        KeyBinding::new("cmd-z", Undo, Some("KipTextInput")),
        KeyBinding::new("cmd-shift-z", Redo, Some("KipTextInput")),
    ]);
}

#[derive(Clone, Debug)]
pub enum TextInputEvent {
    Changed,
    Submit(String),
    PasteImage,
}

struct LineSpan {
    /// Byte offset of this paragraph start in `content`.
    byte_start: usize,
    /// Top Y offset relative to the element's `bounds.origin.y`.
    y_offset: Pixels,
    /// Total height of this wrapped paragraph.
    height: Pixels,
    line: WrappedLine,
}

struct LaidOutText {
    text: SharedString,
    line_height: Pixels,
    spans: Vec<LineSpan>,
}

impl LaidOutText {
    fn position_for_byte_index(&self, index: usize) -> Point<Pixels> {
        for span in &self.spans {
            let byte_end = span.byte_start + span.line.len();
            if index <= byte_end {
                let local = index.saturating_sub(span.byte_start).min(span.line.len());
                if let Some(pt) = span.line.position_for_index(local, self.line_height) {
                    return point(pt.x, span.y_offset + pt.y);
                }
                return point(px(0.0), span.y_offset);
            }
        }
        if let Some(last) = self.spans.last() {
            let pt = last
                .line
                .position_for_index(last.line.len(), self.line_height)
                .unwrap_or_else(|| point(px(0.0), px(0.0)));
            return point(pt.x, last.y_offset + pt.y);
        }
        point(px(0.0), px(0.0))
    }

    fn closest_index_for_local_point(&self, pt: Point<Pixels>) -> usize {
        if self.spans.is_empty() {
            return 0;
        }
        if pt.y < px(0.0) {
            return 0;
        }
        for span in &self.spans {
            let bottom = span.y_offset + span.height;
            if pt.y < bottom {
                let local_pt = point(pt.x.max(px(0.0)), (pt.y - span.y_offset).max(px(0.0)));
                let local_idx = match span
                    .line
                    .closest_index_for_position(local_pt, self.line_height)
                {
                    Ok(i) | Err(i) => i,
                };
                return (span.byte_start + local_idx).min(self.text.len());
            }
        }
        self.text.len()
    }

    fn selection_quads(
        &self,
        range: Range<usize>,
        origin: Point<Pixels>,
        color: Hsla,
    ) -> Vec<PaintQuad> {
        let mut quads = Vec::new();
        if range.is_empty() {
            return quads;
        }
        for span in &self.spans {
            let p_start = span.byte_start;
            let p_end = p_start + span.line.len();
            let ov_start = range.start.max(p_start);
            let ov_end = range.end.min(p_end);
            if ov_start >= ov_end
                && !(range.start <= p_end && range.end > p_end && p_start == p_end)
            {
                continue;
            }
            let local_start = ov_start.saturating_sub(p_start);
            let local_end = ov_end.saturating_sub(p_start);

            let start_pt = span
                .line
                .position_for_index(local_start, self.line_height)
                .unwrap_or_else(|| point(px(0.0), px(0.0)));
            let end_pt = span
                .line
                .position_for_index(local_end, self.line_height)
                .unwrap_or(start_pt);

            let start_row = (f32::from(start_pt.y) / f32::from(self.line_height)).floor() as usize;
            let end_row = (f32::from(end_pt.y) / f32::from(self.line_height)).floor() as usize;
            let line_w = span.line.width().max(px(6.0));

            for row in start_row..=end_row {
                let left = if row == start_row {
                    start_pt.x
                } else {
                    px(0.0)
                };
                let right = if row == end_row { end_pt.x } else { line_w };
                let w = (right - left).max(px(4.0));
                let top = origin.y + span.y_offset + self.line_height * (row as f32);
                quads.push(fill(
                    Bounds::new(point(origin.x + left, top), size(w, self.line_height)),
                    color,
                ));
            }
        }
        quads
    }
}

#[derive(Clone)]
struct EditSnapshot {
    content: SharedString,
    selected_range: Range<usize>,
}

pub struct KipTextInput {
    focus_handle: FocusHandle,
    content: SharedString,
    placeholder: SharedString,
    selected_range: Range<usize>,
    selection_reversed: bool,
    marked_range: Option<Range<usize>>,
    last_layout: Option<LaidOutText>,
    last_bounds: Option<Bounds<Pixels>>,
    is_selecting: bool,
    undo_stack: Vec<EditSnapshot>,
    redo_stack: Vec<EditSnapshot>,
    theme_mode: ThemeMode,
    masked: bool,
    multiline: bool,
    min_height_px: f32,
    max_height_px: f32,
    font_size_px: f32,
}

impl EventEmitter<TextInputEvent> for KipTextInput {}

impl KipTextInput {
    pub fn new(
        placeholder: impl Into<SharedString>,
        initial: impl Into<SharedString>,
        theme_mode: ThemeMode,
        cx: &mut Context<Self>,
    ) -> Self {
        let initial_str: SharedString = initial.into();
        let len = initial_str.len();
        Self {
            focus_handle: cx.focus_handle(),
            content: initial_str,
            placeholder: placeholder.into(),
            selected_range: len..len,
            selection_reversed: false,
            marked_range: None,
            last_layout: None,
            last_bounds: None,
            is_selecting: false,
            undo_stack: Vec::new(),
            redo_stack: Vec::new(),
            theme_mode,
            masked: false,
            multiline: false,
            min_height_px: 26.0,
            max_height_px: 32.0,
            font_size_px: 14.5,
        }
    }

    pub fn with_multiline(mut self, min_height_px: f32, max_height_px: f32) -> Self {
        self.multiline = true;
        self.min_height_px = min_height_px;
        self.max_height_px = max_height_px;
        self.font_size_px = 14.0;
        self
    }

    pub fn with_compact(mut self) -> Self {
        self.multiline = false;
        self.font_size_px = 13.0;
        self.min_height_px = 24.0;
        self.max_height_px = 28.0;
        self
    }

    pub fn with_masked(mut self, masked: bool) -> Self {
        self.masked = masked;
        self
    }

    pub fn set_masked(&mut self, masked: bool, cx: &mut Context<Self>) {
        self.masked = masked;
        cx.notify();
    }

    pub fn text(&self) -> &str {
        &self.content
    }

    pub fn is_composing_ime(&self) -> bool {
        self.marked_range.is_some()
    }

    pub fn set_theme_mode(&mut self, mode: ThemeMode, cx: &mut Context<Self>) {
        self.theme_mode = mode;
        cx.notify();
    }

    fn push_undo_snapshot(&mut self) {
        if self.undo_stack.len() >= 100 {
            self.undo_stack.remove(0);
        }
        self.undo_stack.push(EditSnapshot {
            content: self.content.clone(),
            selected_range: self.selected_range.clone(),
        });
        self.redo_stack.clear();
    }

    pub fn set_text(&mut self, text: impl Into<String>, window: &Window, cx: &mut Context<Self>) {
        let raw = text.into().replace("\r\n", "\n").replace('\r', "\n");
        let s = if self.multiline {
            raw
        } else {
            raw.replace('\n', " ")
        };
        if s != self.content.as_ref() {
            self.push_undo_snapshot();
        }
        let len = s.len();
        self.content = s.into();
        self.selected_range = len..len;
        self.selection_reversed = false;
        self.marked_range = None;
        window.notify_text_input_changed(&self.focus_handle);
        cx.emit(TextInputEvent::Changed);
        cx.notify();
    }

    fn undo(&mut self, _: &Undo, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(prev) = self.undo_stack.pop() {
            self.redo_stack.push(EditSnapshot {
                content: self.content.clone(),
                selected_range: self.selected_range.clone(),
            });
            self.content = prev.content;
            let len = self.content.len();
            self.selected_range =
                prev.selected_range.start.min(len)..prev.selected_range.end.min(len);
            self.selection_reversed = false;
            self.marked_range = None;
            window.notify_text_input_changed(&self.focus_handle);
            cx.emit(TextInputEvent::Changed);
            cx.notify();
        }
    }

    fn redo(&mut self, _: &Redo, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(next) = self.redo_stack.pop() {
            self.undo_stack.push(EditSnapshot {
                content: self.content.clone(),
                selected_range: self.selected_range.clone(),
            });
            self.content = next.content;
            let len = self.content.len();
            self.selected_range =
                next.selected_range.start.min(len)..next.selected_range.end.min(len);
            self.selection_reversed = false;
            self.marked_range = None;
            window.notify_text_input_changed(&self.focus_handle);
            cx.emit(TextInputEvent::Changed);
            cx.notify();
        }
    }

    pub fn clear(&mut self, window: &Window, cx: &mut Context<Self>) {
        self.set_text(String::new(), window, cx);
    }

    fn left(&mut self, _: &Left, window: &mut Window, cx: &mut Context<Self>) {
        if self.selected_range.is_empty() {
            self.move_to(self.previous_boundary(self.cursor_offset()), window, cx);
        } else {
            self.move_to(self.selected_range.start, window, cx);
        }
    }

    fn right(&mut self, _: &Right, window: &mut Window, cx: &mut Context<Self>) {
        if self.selected_range.is_empty() {
            self.move_to(self.next_boundary(self.selected_range.end), window, cx);
        } else {
            self.move_to(self.selected_range.end, window, cx);
        }
    }

    fn up(&mut self, _: &Up, window: &mut Window, cx: &mut Context<Self>) {
        if !self.multiline {
            return;
        }
        if let Some(layout) = self.last_layout.as_ref() {
            let pos = layout.position_for_byte_index(self.cursor_offset());
            let target_y = (pos.y - layout.line_height * 0.6).max(px(0.0));
            let next = layout.closest_index_for_local_point(point(pos.x, target_y));
            self.move_to(next, window, cx);
        }
    }

    fn down(&mut self, _: &Down, window: &mut Window, cx: &mut Context<Self>) {
        if !self.multiline {
            return;
        }
        if let Some(layout) = self.last_layout.as_ref() {
            let pos = layout.position_for_byte_index(self.cursor_offset());
            let target_y = pos.y + layout.line_height * 1.4;
            let next = layout.closest_index_for_local_point(point(pos.x, target_y));
            self.move_to(next, window, cx);
        }
    }

    fn select_left(&mut self, _: &SelectLeft, window: &mut Window, cx: &mut Context<Self>) {
        self.select_to(self.previous_boundary(self.cursor_offset()), window, cx);
    }

    fn select_right(&mut self, _: &SelectRight, window: &mut Window, cx: &mut Context<Self>) {
        self.select_to(self.next_boundary(self.cursor_offset()), window, cx);
    }

    fn select_up(&mut self, _: &SelectUp, window: &mut Window, cx: &mut Context<Self>) {
        if !self.multiline {
            self.select_to(0, window, cx);
            return;
        }
        if let Some(layout) = self.last_layout.as_ref() {
            let pos = layout.position_for_byte_index(self.cursor_offset());
            let target_y = (pos.y - layout.line_height * 0.6).max(px(0.0));
            let next = layout.closest_index_for_local_point(point(pos.x, target_y));
            self.select_to(next, window, cx);
        }
    }

    fn select_down(&mut self, _: &SelectDown, window: &mut Window, cx: &mut Context<Self>) {
        if !self.multiline {
            self.select_to(self.content.len(), window, cx);
            return;
        }
        if let Some(layout) = self.last_layout.as_ref() {
            let pos = layout.position_for_byte_index(self.cursor_offset());
            let target_y = pos.y + layout.line_height * 1.4;
            let next = layout.closest_index_for_local_point(point(pos.x, target_y));
            self.select_to(next, window, cx);
        }
    }

    fn select_home(&mut self, _: &SelectHome, window: &mut Window, cx: &mut Context<Self>) {
        self.select_to(0, window, cx);
    }

    fn select_end(&mut self, _: &SelectEnd, window: &mut Window, cx: &mut Context<Self>) {
        self.select_to(self.content.len(), window, cx);
    }

    fn select_all(&mut self, _: &SelectAll, window: &mut Window, cx: &mut Context<Self>) {
        self.move_to(0, window, cx);
        self.select_to(self.content.len(), window, cx);
    }

    fn home(&mut self, _: &Home, window: &mut Window, cx: &mut Context<Self>) {
        self.move_to(0, window, cx);
    }

    fn end(&mut self, _: &End, window: &mut Window, cx: &mut Context<Self>) {
        self.move_to(self.content.len(), window, cx);
    }

    fn submit(&mut self, _: &Submit, _window: &mut Window, cx: &mut Context<Self>) {
        cx.emit(TextInputEvent::Submit(self.content.to_string()));
    }

    fn insert_newline(&mut self, _: &InsertNewline, window: &mut Window, cx: &mut Context<Self>) {
        if self.multiline {
            self.replace_text_in_range(None, "\n", window, cx);
        } else {
            cx.emit(TextInputEvent::Submit(self.content.to_string()));
        }
    }

    fn backspace(&mut self, _: &Backspace, window: &mut Window, cx: &mut Context<Self>) {
        if self.selected_range.is_empty() {
            let prev = self.previous_boundary(self.cursor_offset());
            if self.cursor_offset() == prev {
                return;
            }
            self.select_to(prev, window, cx);
        }
        self.replace_text_in_range(None, "", window, cx);
    }

    fn delete(&mut self, _: &Delete, window: &mut Window, cx: &mut Context<Self>) {
        if self.selected_range.is_empty() {
            let next = self.next_boundary(self.cursor_offset());
            if self.cursor_offset() == next {
                return;
            }
            self.select_to(next, window, cx);
        }
        self.replace_text_in_range(None, "", window, cx);
    }

    fn paste(&mut self, _: &Paste, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(text) = cx
            .read_from_clipboard()
            .and_then(|item| item.text())
            .filter(|s| !s.is_empty())
        {
            let norm = text.replace("\r\n", "\n").replace('\r', "\n");
            let cleaned = if self.multiline {
                norm
            } else {
                norm.replace('\n', " ")
            };
            self.replace_text_in_range(None, &cleaned, window, cx);
        } else if self.multiline {
            // Clipboard has no text — notify parent to check for an image (screenshot/file) for OCR.
            cx.emit(TextInputEvent::PasteImage);
        }
    }

    fn copy(&mut self, _: &Copy, _: &mut Window, cx: &mut Context<Self>) {
        if !self.selected_range.is_empty() {
            cx.write_to_clipboard(ClipboardItem::new_string(
                self.content[self.selected_range.clone()].to_string(),
            ));
        }
    }

    fn cut(&mut self, _: &Cut, window: &mut Window, cx: &mut Context<Self>) {
        if !self.selected_range.is_empty() {
            cx.write_to_clipboard(ClipboardItem::new_string(
                self.content[self.selected_range.clone()].to_string(),
            ));
            self.replace_text_in_range(None, "", window, cx);
        }
    }

    fn on_mouse_down(
        &mut self,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let pos = self.index_for_mouse_position(event.position);
        if event.click_count >= 3 {
            // Triple-click selects the entire paragraph
            let (start, end) = self.paragraph_bounds_at(pos);
            self.is_selecting = false;
            self.selected_range = start..end;
            self.selection_reversed = false;
            window.notify_text_selection_changed(&self.focus_handle);
            cx.notify();
            return;
        }
        if event.click_count == 2 {
            // Double-click selects the clicked word
            let (start, end) = self.word_bounds_at(pos);
            self.is_selecting = false;
            self.selected_range = start..end;
            self.selection_reversed = false;
            window.notify_text_selection_changed(&self.focus_handle);
            cx.notify();
            return;
        }
        self.is_selecting = true;
        if event.modifiers.shift {
            self.select_to(pos, window, cx);
        } else {
            self.move_to(pos, window, cx);
        }
    }

    fn word_bounds_at(&self, offset: usize) -> (usize, usize) {
        let s = self.content.as_ref();
        if s.is_empty() {
            return (0, 0);
        }
        let target = offset.min(s.len());
        for (idx, word) in s.split_word_bound_indices() {
            let end = idx + word.len();
            if target >= idx && target <= end {
                return (idx, end);
            }
        }
        (target, target)
    }

    fn paragraph_bounds_at(&self, offset: usize) -> (usize, usize) {
        let s = self.content.as_ref();
        if s.is_empty() {
            return (0, 0);
        }
        let target = offset.min(s.len());
        let start = s[..target].rfind('\n').map(|i| i + 1).unwrap_or(0);
        let end = s[target..]
            .find('\n')
            .map(|rel| target + rel)
            .unwrap_or(s.len());
        (start, end)
    }

    fn on_mouse_up(&mut self, _: &MouseUpEvent, _: &mut Window, _: &mut Context<Self>) {
        self.is_selecting = false;
    }

    fn on_mouse_move(
        &mut self,
        event: &MouseMoveEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.is_selecting {
            self.select_to(self.index_for_mouse_position(event.position), window, cx);
        }
    }

    fn move_to(&mut self, offset: usize, window: &Window, cx: &mut Context<Self>) {
        let clamped = offset.min(self.content.len());
        self.selected_range = clamped..clamped;
        self.selection_reversed = false;
        window.notify_text_selection_changed(&self.focus_handle);
        cx.notify();
    }

    fn select_to(&mut self, offset: usize, window: &Window, cx: &mut Context<Self>) {
        let clamped = offset.min(self.content.len());
        if self.selection_reversed {
            self.selected_range.start = clamped;
        } else {
            self.selected_range.end = clamped;
        }
        if self.selected_range.end < self.selected_range.start {
            self.selection_reversed = !self.selection_reversed;
            self.selected_range = self.selected_range.end..self.selected_range.start;
        }
        window.notify_text_selection_changed(&self.focus_handle);
        cx.notify();
    }

    fn cursor_offset(&self) -> usize {
        if self.selection_reversed {
            self.selected_range.start
        } else {
            self.selected_range.end
        }
    }

    fn index_for_mouse_position(&self, position: Point<Pixels>) -> usize {
        if self.content.is_empty() {
            return 0;
        }
        let (Some(bounds), Some(layout)) = (self.last_bounds.as_ref(), self.last_layout.as_ref())
        else {
            return 0;
        };
        let local = point(position.x - bounds.left(), position.y - bounds.top());
        let layout_idx = layout.closest_index_for_local_point(local);
        if self.masked {
            masked_byte_offset_to_raw(self.content.as_ref(), layout_idx)
        } else {
            layout_idx.min(self.content.len())
        }
    }

    fn offset_from_utf16(&self, offset: usize) -> usize {
        let mut utf8_offset = 0;
        let mut utf16_count = 0;
        for ch in self.content.chars() {
            if utf16_count >= offset {
                break;
            }
            utf16_count += ch.len_utf16();
            utf8_offset += ch.len_utf8();
        }
        utf8_offset
    }

    fn offset_to_utf16(&self, offset: usize) -> usize {
        let mut utf16_offset = 0;
        let mut utf8_count = 0;
        for ch in self.content.chars() {
            if utf8_count >= offset {
                break;
            }
            utf8_count += ch.len_utf8();
            utf16_offset += ch.len_utf16();
        }
        utf16_offset
    }

    fn range_to_utf16(&self, range: &Range<usize>) -> Range<usize> {
        self.offset_to_utf16(range.start)..self.offset_to_utf16(range.end)
    }

    fn range_from_utf16(&self, range_utf16: &Range<usize>) -> Range<usize> {
        self.offset_from_utf16(range_utf16.start)..self.offset_from_utf16(range_utf16.end)
    }

    fn previous_boundary(&self, offset: usize) -> usize {
        self.content
            .grapheme_indices(true)
            .rev()
            .find_map(|(idx, _)| (idx < offset).then_some(idx))
            .unwrap_or(0)
    }

    fn next_boundary(&self, offset: usize) -> usize {
        self.content
            .grapheme_indices(true)
            .find_map(|(idx, _)| (idx > offset).then_some(idx))
            .unwrap_or(self.content.len())
    }
}

impl EntityInputHandler for KipTextInput {
    fn text_for_range(
        &mut self,
        range_utf16: Range<usize>,
        actual_range: &mut Option<Range<usize>>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<String> {
        let range = self.range_from_utf16(&range_utf16);
        actual_range.replace(self.range_to_utf16(&range));
        Some(self.content[range].to_string())
    }

    fn selected_text_range(
        &mut self,
        _ignore_disabled_input: bool,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        Some(UTF16Selection {
            range: self.range_to_utf16(&self.selected_range),
            reversed: self.selection_reversed,
        })
    }

    fn set_selected_text_range(
        &mut self,
        range_utf16: Range<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.selected_range = self.range_from_utf16(&range_utf16);
        self.selection_reversed = false;
        window.notify_text_selection_changed(&self.focus_handle);
        cx.notify();
    }

    fn text_length_utf16(
        &mut self,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<usize> {
        Some(self.content.encode_utf16().count())
    }

    fn marked_text_range(
        &self,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<Range<usize>> {
        self.marked_range
            .as_ref()
            .map(|range| self.range_to_utf16(range))
    }

    fn unmark_text(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.marked_range = None;
        window.notify_text_input_changed(&self.focus_handle);
        cx.notify();
    }

    fn replace_text_in_range(
        &mut self,
        range_utf16: Option<Range<usize>>,
        new_text: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let range = range_utf16
            .as_ref()
            .map(|r| self.range_from_utf16(r))
            .or(self.marked_range.clone())
            .unwrap_or(self.selected_range.clone());

        self.push_undo_snapshot();
        let updated =
            self.content[0..range.start].to_owned() + new_text + &self.content[range.end..];
        self.content = updated.into();
        let caret = range.start + new_text.len();
        self.selected_range = caret..caret;
        self.selection_reversed = false;
        self.marked_range.take();
        window.notify_text_input_changed(&self.focus_handle);
        cx.emit(TextInputEvent::Changed);
        cx.notify();
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        range_utf16: Option<Range<usize>>,
        new_text: &str,
        new_selected_range_utf16: Option<Range<usize>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let range = range_utf16
            .as_ref()
            .map(|r| self.range_from_utf16(r))
            .or(self.marked_range.clone())
            .unwrap_or(self.selected_range.clone());

        let updated =
            self.content[0..range.start].to_owned() + new_text + &self.content[range.end..];
        self.content = updated.into();
        if !new_text.is_empty() {
            self.marked_range = Some(range.start..range.start + new_text.len());
        } else {
            self.marked_range = None;
        }
        let insertion_start_utf16 = self.offset_to_utf16(range.start);
        let inserted_length_utf16 = new_text.encode_utf16().count();
        self.selected_range = new_selected_range_utf16
            .map(|selected| {
                self.range_from_utf16(
                    &(insertion_start_utf16 + selected.start.min(inserted_length_utf16)
                        ..insertion_start_utf16 + selected.end.min(inserted_length_utf16)),
                )
            })
            .unwrap_or_else(|| range.start + new_text.len()..range.start + new_text.len());
        self.selection_reversed = false;

        window.notify_text_input_changed(&self.focus_handle);
        cx.notify();
    }

    fn bounds_for_range(
        &mut self,
        range_utf16: Range<usize>,
        bounds: Bounds<Pixels>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        let layout = self.last_layout.as_ref()?;
        if layout.text != self.content {
            return None;
        }
        let range = self.range_from_utf16(&range_utf16);
        let start_pt = layout.position_for_byte_index(range.start);
        let end_pt = layout.position_for_byte_index(range.end);
        Some(Bounds::from_corners(
            point(bounds.left() + start_pt.x, bounds.top() + start_pt.y),
            point(
                bounds.left() + end_pt.x,
                bounds.top() + end_pt.y + layout.line_height,
            ),
        ))
    }

    fn selection_bounds_for_range(
        &mut self,
        range_utf16: Range<usize>,
        bounds: Bounds<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<Bounds<Pixels>> {
        self.bounds_for_range(range_utf16, bounds, window, cx)
            .into_iter()
            .collect()
    }

    fn character_index_for_point(
        &mut self,
        point: Point<Pixels>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<usize> {
        let local = self.last_bounds?.localize(&point)?;
        let layout = self.last_layout.as_ref()?;
        if layout.text != self.content {
            return None;
        }
        let utf8_index = layout.closest_index_for_local_point(local);
        Some(self.offset_to_utf16(utf8_index))
    }
}

fn shape_input_layout(
    display_text: SharedString,
    text_color: Hsla,
    marked_range: Option<&Range<usize>>,
    caret_color: Hsla,
    wrap_width: Option<Pixels>,
    window: &mut Window,
) -> LaidOutText {
    let style = window.text_style();
    let font_size = style.font_size.to_pixels(window.rem_size());
    let line_height = window.line_height();

    let run = TextRun {
        len: display_text.len(),
        font: style.font(),
        color: text_color,
        background_color: None,
        underline: None,
        strikethrough: None,
    };

    let runs: Vec<TextRun> = if let Some(mr) = marked_range
        && mr.end <= display_text.len()
        && mr.start < mr.end
    {
        vec![
            TextRun {
                len: mr.start,
                ..run.clone()
            },
            TextRun {
                len: mr.end - mr.start,
                underline: Some(UnderlineStyle {
                    color: Some(caret_color),
                    thickness: px(1.5),
                    wavy: false,
                }),
                ..run.clone()
            },
            TextRun {
                len: display_text.len().saturating_sub(mr.end),
                ..run
            },
        ]
        .into_iter()
        .filter(|r| r.len > 0)
        .collect()
    } else if display_text.is_empty() {
        vec![]
    } else {
        vec![run]
    };

    let wrapped: SmallVec<[WrappedLine; 1]> = window
        .text_system()
        .shape_text(display_text.clone(), font_size, &runs, wrap_width, None)
        .unwrap_or_default();

    let mut spans = Vec::with_capacity(wrapped.len());
    let mut byte_cursor = 0usize;
    let mut y_cursor = px(0.0);

    for line in wrapped {
        let len = line.len();
        let h = line.size(line_height).height.max(line_height);
        spans.push(LineSpan {
            byte_start: byte_cursor,
            y_offset: y_cursor,
            height: h,
            line,
        });
        // Advance past the paragraph bytes + the '\n' delimiter that shape_text split on.
        byte_cursor = (byte_cursor + len + 1).min(display_text.len());
        y_cursor += h;
    }

    LaidOutText {
        text: display_text,
        line_height,
        spans,
    }
}

struct InputTextElement {
    input: Entity<KipTextInput>,
    placeholder_color: Hsla,
    selection_color: Hsla,
    caret_color: Hsla,
}

struct InputPrepaint {
    layout: Option<LaidOutText>,
    cursor: Option<PaintQuad>,
    selections: Vec<PaintQuad>,
}

impl Element for InputTextElement {
    type RequestLayoutState = ();
    type PrepaintState = InputPrepaint;

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&gpui::InspectorElementId>,
        window: &mut Window,
        _cx: &mut App,
    ) -> (LayoutId, Self::RequestLayoutState) {
        let input_entity = self.input.clone();
        let placeholder_color = self.placeholder_color;
        let caret_color = self.caret_color;
        let mut style = Style::default();
        style.size.width = relative(1.0).into();

        let layout_id = window.request_measured_layout(
            style,
            move |known_dimensions, available_space, window, cx| {
                let input = input_entity.read(cx);
                let line_height = window.line_height();
                if !input.multiline {
                    let w = known_dimensions
                        .width
                        .unwrap_or_else(|| match available_space.width {
                            AvailableSpace::Definite(x) => x,
                            _ => px(200.0),
                        });
                    return size(w, line_height);
                }

                let width = known_dimensions
                    .width
                    .or_else(|| match available_space.width {
                        AvailableSpace::Definite(x) => Some(x),
                        AvailableSpace::MaxContent => None,
                        AvailableSpace::MinContent => Some(px(120.0)),
                    })
                    .unwrap_or(px(380.0))
                    .max(px(60.0));

                let content = input.content.clone();
                let (display_text, text_color) = if content.is_empty() {
                    (input.placeholder.clone(), placeholder_color)
                } else {
                    (content, window.text_style().color)
                };
                let mr = input.marked_range.clone();
                let laid = shape_input_layout(
                    display_text,
                    text_color,
                    mr.as_ref(),
                    caret_color,
                    Some(width),
                    window,
                );
                let total_h = laid
                    .spans
                    .last()
                    .map(|s| s.y_offset + s.height)
                    .unwrap_or(line_height)
                    .max(px(input.min_height_px));

                size(width, total_h)
            },
        );

        (layout_id, ())
    }

    fn prepaint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&gpui::InspectorElementId>,
        bounds: Bounds<Pixels>,
        _request_layout: &mut Self::RequestLayoutState,
        window: &mut Window,
        cx: &mut App,
    ) -> Self::PrepaintState {
        let input = self.input.read(cx);
        let content = input.content.clone();
        let masked = input.masked;
        let multiline = input.multiline;
        let selected_range = input.selected_range.clone();
        let cursor = input.cursor_offset();
        let style = window.text_style();

        let (display_text, text_color, effective_cursor, effective_sel) = if content.is_empty() {
            (
                input.placeholder.clone(),
                self.placeholder_color,
                0usize,
                0..0,
            )
        } else if masked {
            let masked_str: String = content.chars().map(|_| '•').collect();
            let map_idx = |byte_idx: usize| -> usize {
                let char_count = content[..byte_idx.min(content.len())].chars().count();
                char_count * '•'.len_utf8()
            };
            (
                SharedString::from(masked_str),
                style.color,
                map_idx(cursor),
                map_idx(selected_range.start)..map_idx(selected_range.end),
            )
        } else {
            (content, style.color, cursor, selected_range)
        };

        let wrap_width = if multiline {
            Some(bounds.size.width.max(px(60.0)))
        } else {
            None
        };

        let marked_ref = if !masked {
            input.marked_range.as_ref()
        } else {
            None
        };

        let layout = shape_input_layout(
            display_text,
            text_color,
            marked_ref,
            self.caret_color,
            wrap_width,
            window,
        );

        let (selections, cursor_quad) = if effective_sel.is_empty() {
            let pt = layout.position_for_byte_index(effective_cursor);
            (
                vec![],
                Some(fill(
                    Bounds::new(
                        point(bounds.left() + pt.x, bounds.top() + pt.y + px(2.0)),
                        size(px(1.8), (layout.line_height - px(4.0)).max(px(12.0))),
                    ),
                    self.caret_color,
                )),
            )
        } else {
            (
                layout.selection_quads(effective_sel, bounds.origin, self.selection_color),
                None,
            )
        };

        InputPrepaint {
            layout: Some(layout),
            cursor: cursor_quad,
            selections,
        }
    }

    fn paint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&gpui::InspectorElementId>,
        bounds: Bounds<Pixels>,
        _request_layout: &mut Self::RequestLayoutState,
        prepaint: &mut Self::PrepaintState,
        window: &mut Window,
        cx: &mut App,
    ) {
        let focus_handle = self.input.read(cx).focus_handle.clone();
        window.handle_input(
            &focus_handle,
            ElementInputHandler::new(bounds, self.input.clone()),
            cx,
        );

        for quad in prepaint.selections.drain(..) {
            window.paint_quad(quad);
        }

        if let Some(layout) = prepaint.layout.take() {
            for span in &layout.spans {
                let origin = point(bounds.origin.x, bounds.origin.y + span.y_offset);
                let _ = span.line.paint(
                    origin,
                    layout.line_height,
                    TextAlign::Left,
                    None,
                    window,
                    cx,
                );
            }
            self.input.update(cx, |input, _| {
                input.last_layout = Some(layout);
                input.last_bounds = Some(bounds);
            });
        }

        if focus_handle.is_focused(window)
            && let Some(cursor) = prepaint.cursor.take()
        {
            window.paint_quad(cursor);
        }
    }
}

impl Render for KipTextInput {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = KipPalette::for_mode(self.theme_mode);
        let entity_id = cx.entity_id();
        let line_h = if self.multiline {
            22.0
        } else {
            self.font_size_px + 7.5
        };

        let inner = InputTextElement {
            input: cx.entity(),
            placeholder_color: p.text_muted,
            selection_color: p.selection,
            caret_color: p.accent,
        };

        let container = if self.multiline {
            div()
                .id(SharedString::from(format!("kip-ml-scroll-{entity_id:?}")))
                .w_full()
                .min_h(px(self.min_height_px))
                .max_h(px(self.max_height_px))
                .overflow_y_scroll()
                .child(div().w_full().py(px(6.0)).pr(px(4.0)).child(inner))
                .into_any_element()
        } else {
            div()
                .w_full()
                .h(px(self.min_height_px))
                .flex()
                .items_center()
                .overflow_hidden()
                .child(inner)
                .into_any_element()
        };

        div()
            .flex()
            .w_full()
            .key_context("KipTextInput")
            .track_focus(&self.focus_handle)
            .cursor(CursorStyle::IBeam)
            .on_action(cx.listener(Self::backspace))
            .on_action(cx.listener(Self::delete))
            .on_action(cx.listener(Self::left))
            .on_action(cx.listener(Self::right))
            .on_action(cx.listener(Self::up))
            .on_action(cx.listener(Self::down))
            .on_action(cx.listener(Self::select_left))
            .on_action(cx.listener(Self::select_right))
            .on_action(cx.listener(Self::select_up))
            .on_action(cx.listener(Self::select_down))
            .on_action(cx.listener(Self::select_home))
            .on_action(cx.listener(Self::select_end))
            .on_action(cx.listener(Self::select_all))
            .on_action(cx.listener(Self::home))
            .on_action(cx.listener(Self::end))
            .on_action(cx.listener(Self::paste))
            .on_action(cx.listener(Self::cut))
            .on_action(cx.listener(Self::copy))
            .on_action(cx.listener(Self::undo))
            .on_action(cx.listener(Self::redo))
            .on_action(cx.listener(Self::submit))
            .on_action(cx.listener(Self::insert_newline))
            .on_mouse_down(MouseButton::Left, cx.listener(Self::on_mouse_down))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::on_mouse_up))
            .on_mouse_up_out(MouseButton::Left, cx.listener(Self::on_mouse_up))
            .on_mouse_move(cx.listener(Self::on_mouse_move))
            .text_size(px(self.font_size_px))
            .line_height(px(line_h))
            .text_color(p.text_primary)
            .child(container)
    }
}

impl Focusable for KipTextInput {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

/// Convert a UTF-8 byte offset inside a `'•'`-masked string (3 bytes per char) back into a
/// valid UTF-8 character-boundary byte offset inside `raw`.
fn masked_byte_offset_to_raw(raw: &str, masked_byte_offset: usize) -> usize {
    let bullet_len = '•'.len_utf8(); // 3 bytes
    let char_idx = masked_byte_offset / bullet_len;
    raw.char_indices()
        .nth(char_idx)
        .map(|(byte_idx, _)| byte_idx)
        .unwrap_or(raw.len())
}

#[cfg(test)]
mod tests {
    use super::masked_byte_offset_to_raw;
    use unicode_segmentation::UnicodeSegmentation;

    #[test]
    fn masked_offset_mapping_respects_unicode_char_boundaries() {
        let raw = "a测b🔑";
        assert_eq!(masked_byte_offset_to_raw(raw, 0), 0);
        assert_eq!(masked_byte_offset_to_raw(raw, 3), 1);
        assert_eq!(masked_byte_offset_to_raw(raw, 6), 4);
        assert_eq!(masked_byte_offset_to_raw(raw, 9), 5);
        assert_eq!(masked_byte_offset_to_raw(raw, 12), 9);
        assert_eq!(masked_byte_offset_to_raw(raw, 999), 9);
        for byte_off in 0..=15 {
            let mapped = masked_byte_offset_to_raw(raw, byte_off);
            assert!(raw.is_char_boundary(mapped));
        }
    }

    fn utf8_to_utf16(content: &str, offset: usize) -> usize {
        let mut utf16 = 0;
        let mut utf8 = 0;
        for ch in content.chars() {
            if utf8 >= offset {
                break;
            }
            utf8 += ch.len_utf8();
            utf16 += ch.len_utf16();
        }
        utf16
    }

    fn utf16_to_utf8(content: &str, offset: usize) -> usize {
        let mut utf8 = 0;
        let mut utf16 = 0;
        for ch in content.chars() {
            if utf16 >= offset {
                break;
            }
            utf16 += ch.len_utf16();
            utf8 += ch.len_utf8();
        }
        utf8
    }

    #[test]
    fn utf8_utf16_offset_roundtrip_with_emoji_cjk_and_newlines() {
        let sample = "a🙂中\n文Z";
        for (byte_idx, _) in sample.grapheme_indices(true) {
            let u16_off = utf8_to_utf16(sample, byte_idx);
            assert_eq!(utf16_to_utf8(sample, u16_off), byte_idx);
        }
        let end_u16 = utf8_to_utf16(sample, sample.len());
        assert_eq!(end_u16, sample.encode_utf16().count());
        assert_eq!(utf16_to_utf8(sample, end_u16), sample.len());
    }
}
