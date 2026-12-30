use std::cell::RefCell;
use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui_kit::prelude::*;
use gpui_kit::{
    App as GpuiApp, Bounds, ContentMask, Context, Element, ElementId, FontWeight, GlobalElementId,
    Hsla, InspectorElementId, IntoElement, KeyDownEvent, LayoutId, MouseButton, MouseDownEvent,
    MouseMoveEvent, MouseUpEvent, Pixels, ShapedLine, SharedString, Style, TextAlign, TextRun,
    Window, div, fill, point, px, size,
};

use crate::tokens::color;

const CARET_WIDTH: f32 = 1.5;
const DOUBLE_CLICK_WINDOW: Duration = Duration::from_millis(400);
const DOUBLE_CLICK_SLOP: f32 = 4.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ActiveTextTarget {
    NumField(&'static str),
    Rename,
    NewDocument(crate::state::NewDocField),
    Resize(u8),
    ColorPickerHex,
    ColorPickerChannel(usize),
    CropEdit,
    FontPickerSearch,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum InputFilter {
    SingleLineText,
    Numeric {
        allow_decimal: bool,
        allow_negative: bool,
        max_len: Option<usize>,
    },
    Hex,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum TextEditOutcome {
    Ignored,
    Moved,
    Changed,
    Copy(String),
    Cut(String),
    Paste,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TextEditBuffer {
    pub text: String,
    pub caret: usize,
    pub selection_anchor: Option<usize>,
}

impl std::ops::Deref for TextEditBuffer {
    type Target = str;

    fn deref(&self) -> &Self::Target {
        &self.text
    }
}

impl AsRef<str> for TextEditBuffer {
    fn as_ref(&self) -> &str {
        &self.text
    }
}

impl std::fmt::Display for TextEditBuffer {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(&self.text)
    }
}

impl PartialEq<str> for TextEditBuffer {
    fn eq(&self, other: &str) -> bool {
        self.text == other
    }
}

impl PartialEq<&str> for TextEditBuffer {
    fn eq(&self, other: &&str) -> bool {
        self.text == *other
    }
}

impl PartialEq<String> for TextEditBuffer {
    fn eq(&self, other: &String) -> bool {
        self.text == *other
    }
}

impl TextEditBuffer {
    pub fn new_selected(text: impl Into<String>) -> Self {
        let text = text.into();
        let caret = text.len();
        let selection_anchor = if text.is_empty() { None } else { Some(0) };
        Self {
            text,
            caret,
            selection_anchor,
        }
    }

    pub fn new_end(text: impl Into<String>) -> Self {
        let text = text.into();
        let caret = text.len();
        Self {
            text,
            caret,
            selection_anchor: None,
        }
    }

    pub fn set_text_selected(&mut self, text: impl Into<String>) {
        *self = Self::new_selected(text);
    }

    pub fn set_text_end(&mut self, text: impl Into<String>) {
        *self = Self::new_end(text);
    }

    pub fn clear(&mut self) {
        self.text.clear();
        self.caret = 0;
        self.selection_anchor = None;
    }

    pub fn as_str(&self) -> &str {
        &self.text
    }

    pub fn selection_range(&self) -> Option<(usize, usize)> {
        let anchor = self.selection_anchor?;
        let caret = clamp_boundary(&self.text, self.caret);
        let anchor = clamp_boundary(&self.text, anchor);
        if anchor == caret {
            None
        } else {
            Some((anchor.min(caret), anchor.max(caret)))
        }
    }

    pub fn selected_text(&self) -> Option<&str> {
        let (start, end) = self.selection_range()?;
        Some(&self.text[start..end])
    }

    pub fn select_all(&mut self) {
        self.caret = self.text.len();
        self.selection_anchor = if self.text.is_empty() { None } else { Some(0) };
    }

    pub fn move_left(&mut self, extend: bool) {
        self.caret = clamp_boundary(&self.text, self.caret);
        if !extend && let Some((start, _)) = self.selection_range() {
            self.caret = start;
            self.selection_anchor = None;
            return;
        }
        self.prepare_selection(extend);
        self.caret = prev_char_boundary(&self.text, self.caret);
        self.collapse_empty_selection();
    }

    pub fn move_right(&mut self, extend: bool) {
        self.caret = clamp_boundary(&self.text, self.caret);
        if !extend && let Some((_, end)) = self.selection_range() {
            self.caret = end;
            self.selection_anchor = None;
            return;
        }
        self.prepare_selection(extend);
        self.caret = next_char_boundary(&self.text, self.caret);
        self.collapse_empty_selection();
    }

    pub fn move_word_left(&mut self, extend: bool) {
        self.caret = clamp_boundary(&self.text, self.caret);
        self.prepare_selection(extend);
        self.caret = prev_word_boundary(&self.text, self.caret);
        self.collapse_empty_selection();
    }

    pub fn move_word_right(&mut self, extend: bool) {
        self.caret = clamp_boundary(&self.text, self.caret);
        self.prepare_selection(extend);
        self.caret = next_word_boundary(&self.text, self.caret);
        self.collapse_empty_selection();
    }

    pub fn move_home(&mut self, extend: bool) {
        self.caret = clamp_boundary(&self.text, self.caret);
        self.prepare_selection(extend);
        self.caret = 0;
        self.collapse_empty_selection();
    }

    pub fn move_end(&mut self, extend: bool) {
        self.caret = clamp_boundary(&self.text, self.caret);
        self.prepare_selection(extend);
        self.caret = self.text.len();
        self.collapse_empty_selection();
    }

    pub fn click_at(&mut self, byte_index: usize, extend: bool) {
        let index = clamp_boundary(&self.text, byte_index);
        self.prepare_selection(extend);
        self.caret = index;
        self.collapse_empty_selection();
    }

    pub fn drag_to(&mut self, byte_index: usize) {
        let index = clamp_boundary(&self.text, byte_index);
        if self.selection_anchor.is_none() {
            self.selection_anchor = Some(clamp_boundary(&self.text, self.caret));
        }
        self.caret = index;
        self.collapse_empty_selection();
    }

    pub fn backspace(&mut self) -> bool {
        self.caret = clamp_boundary(&self.text, self.caret);
        if let Some((start, end)) = self.selection_range() {
            self.text.replace_range(start..end, "");
            self.caret = start;
            self.selection_anchor = None;
            return true;
        }
        if self.caret == 0 {
            return false;
        }
        let prev = prev_char_boundary(&self.text, self.caret);
        self.text.replace_range(prev..self.caret, "");
        self.caret = prev;
        true
    }

    pub fn delete(&mut self) -> bool {
        self.caret = clamp_boundary(&self.text, self.caret);
        if let Some((start, end)) = self.selection_range() {
            self.text.replace_range(start..end, "");
            self.caret = start;
            self.selection_anchor = None;
            return true;
        }
        if self.caret >= self.text.len() {
            return false;
        }
        let next = next_char_boundary(&self.text, self.caret);
        self.text.replace_range(self.caret..next, "");
        true
    }

    pub fn cut_selected(&mut self) -> Option<String> {
        let (start, end) = self.selection_range()?;
        let cut = self.text[start..end].to_string();
        self.text.replace_range(start..end, "");
        self.caret = start;
        self.selection_anchor = None;
        Some(cut)
    }

    pub fn insert_filtered(&mut self, raw: &str, filter: InputFilter) -> bool {
        self.caret = clamp_boundary(&self.text, self.caret);
        let (replace_start, replace_end) =
            self.selection_range().unwrap_or((self.caret, self.caret));
        let prefix = &self.text[..replace_start];
        let suffix = &self.text[replace_end..];
        let filtered = sanitize_insert(raw, prefix, suffix, filter);
        if filtered.is_empty() {
            return false;
        }
        self.text
            .replace_range(replace_start..replace_end, &filtered);
        self.caret = replace_start + filtered.len();
        self.selection_anchor = None;
        true
    }

    pub(crate) fn handle_key(
        &mut self,
        event: &KeyDownEvent,
        filter: InputFilter,
    ) -> TextEditOutcome {
        let key = event.keystroke.key.as_str();
        let modifiers = &event.keystroke.modifiers;
        let is_mac = cfg!(target_os = "macos");
        let secondary = crate::input_policy::secondary(modifiers, is_mac);
        let word_mod = secondary || (is_mac && modifiers.alt);
        let shift = modifiers.shift;

        if secondary && !modifiers.alt && !modifiers.shift {
            match key {
                "a" => {
                    self.select_all();
                    return TextEditOutcome::Moved;
                }
                "c" => {
                    return self
                        .selected_text()
                        .map(|text| TextEditOutcome::Copy(text.to_string()))
                        .unwrap_or(TextEditOutcome::Moved);
                }
                "x" => {
                    return self
                        .cut_selected()
                        .map(TextEditOutcome::Cut)
                        .unwrap_or(TextEditOutcome::Moved);
                }
                "v" => return TextEditOutcome::Paste,
                _ => {}
            }
        }

        match key {
            "left" => {
                if word_mod {
                    self.move_word_left(shift);
                } else {
                    self.move_left(shift);
                }
                TextEditOutcome::Moved
            }
            "right" => {
                if word_mod {
                    self.move_word_right(shift);
                } else {
                    self.move_right(shift);
                }
                TextEditOutcome::Moved
            }
            "home" => {
                self.move_home(shift);
                TextEditOutcome::Moved
            }
            "end" => {
                self.move_end(shift);
                TextEditOutcome::Moved
            }
            "backspace" => {
                if word_mod && self.selection_range().is_none() {
                    self.move_word_left(true);
                }
                if self.backspace() {
                    TextEditOutcome::Changed
                } else {
                    TextEditOutcome::Moved
                }
            }
            "delete" => {
                if word_mod && self.selection_range().is_none() {
                    self.move_word_right(true);
                }
                if self.delete() {
                    TextEditOutcome::Changed
                } else {
                    TextEditOutcome::Moved
                }
            }
            _ => {
                if crate::input_policy::shortcut_chord(modifiers, is_mac) {
                    return TextEditOutcome::Ignored;
                }
                let text = if key == "space" {
                    " ".to_string()
                } else {
                    event
                        .keystroke
                        .key_char
                        .clone()
                        .unwrap_or_else(|| event.keystroke.key.clone())
                };
                if text.chars().count() != 1 || text.chars().any(char::is_control) {
                    return TextEditOutcome::Ignored;
                }
                if self.insert_filtered(&text, filter) {
                    TextEditOutcome::Changed
                } else {
                    TextEditOutcome::Ignored
                }
            }
        }
    }

    fn prepare_selection(&mut self, extend: bool) {
        if extend {
            if self.selection_anchor.is_none() {
                self.selection_anchor = Some(self.caret);
            }
        } else {
            self.selection_anchor = None;
        }
    }

    fn collapse_empty_selection(&mut self) {
        if self.selection_anchor == Some(self.caret) {
            self.selection_anchor = None;
        }
    }
}

pub(crate) fn sanitize_insert(
    raw: &str,
    prefix: &str,
    suffix: &str,
    filter: InputFilter,
) -> String {
    match filter {
        InputFilter::SingleLineText => raw
            .chars()
            .filter(|&ch| ch != '\r' && ch != '\n' && !ch.is_control())
            .collect(),
        InputFilter::Numeric {
            allow_decimal,
            allow_negative,
            max_len,
        } => {
            let mut has_dot = prefix.contains('.') || suffix.contains('.');
            let mut has_minus = prefix.contains('-') || suffix.contains('-');
            let existing_chars = prefix.chars().count() + suffix.chars().count();
            let mut out = String::new();
            for ch in raw.chars() {
                if let Some(limit) = max_len
                    && existing_chars + out.chars().count() >= limit
                {
                    break;
                }
                if ch.is_ascii_digit() {
                    out.push(ch);
                } else if ch == '.' && allow_decimal && !has_dot {
                    has_dot = true;
                    out.push(ch);
                } else if ch == '-'
                    && allow_negative
                    && !has_minus
                    && prefix.is_empty()
                    && out.is_empty()
                {
                    has_minus = true;
                    out.push(ch);
                }
            }
            out
        }
        InputFilter::Hex => {
            let mut has_hash = prefix.contains('#') || suffix.contains('#');
            let existing_hex = prefix
                .chars()
                .chain(suffix.chars())
                .filter(|ch| ch.is_ascii_hexdigit())
                .count();
            let mut added_hex = 0usize;
            let mut out = String::new();
            for ch in raw.chars() {
                if ch == '#' && !has_hash && prefix.is_empty() && out.is_empty() {
                    has_hash = true;
                    out.push('#');
                } else if ch.is_ascii_hexdigit() && existing_hex + added_hex < 6 {
                    added_hex += 1;
                    out.push(ch);
                }
            }
            out
        }
    }
}

pub(crate) fn clamp_boundary(text: &str, index: usize) -> usize {
    let mut index = index.min(text.len());
    while index > 0 && !text.is_char_boundary(index) {
        index -= 1;
    }
    index
}

fn prev_char_boundary(text: &str, index: usize) -> usize {
    let index = clamp_boundary(text, index);
    if index == 0 {
        return 0;
    }
    text[..index]
        .char_indices()
        .next_back()
        .map_or(0, |(pos, _)| pos)
}

fn next_char_boundary(text: &str, index: usize) -> usize {
    let index = clamp_boundary(text, index);
    if index >= text.len() {
        return text.len();
    }
    let ch = text[index..].chars().next().unwrap_or('\0');
    index + ch.len_utf8()
}

fn is_word_char(ch: char) -> bool {
    ch.is_alphanumeric() || ch == '_'
}

fn prev_word_boundary(text: &str, index: usize) -> usize {
    let mut pos = clamp_boundary(text, index);
    while pos > 0 {
        let prev = prev_char_boundary(text, pos);
        let ch = text[prev..pos].chars().next().unwrap_or('\0');
        if is_word_char(ch) {
            break;
        }
        pos = prev;
    }
    while pos > 0 {
        let prev = prev_char_boundary(text, pos);
        let ch = text[prev..pos].chars().next().unwrap_or('\0');
        if !is_word_char(ch) {
            break;
        }
        pos = prev;
    }
    pos
}

fn next_word_boundary(text: &str, index: usize) -> usize {
    let mut pos = clamp_boundary(text, index);
    let len = text.len();
    while pos < len {
        let ch = text[pos..].chars().next().unwrap_or('\0');
        if is_word_char(ch) {
            break;
        }
        pos += ch.len_utf8();
    }
    while pos < len {
        let ch = text[pos..].chars().next().unwrap_or('\0');
        if !is_word_char(ch) {
            break;
        }
        pos += ch.len_utf8();
    }
    pos
}

pub(crate) fn compute_scroll_x(
    caret_x: f32,
    text_width: f32,
    viewport_width: f32,
    previous_scroll: f32,
) -> f32 {
    if viewport_width <= 0.0 || text_width + CARET_WIDTH <= viewport_width {
        return 0.0;
    }
    let mut scroll = previous_scroll.max(0.0);
    if caret_x < scroll {
        scroll = caret_x;
    } else if caret_x + CARET_WIDTH > scroll + viewport_width {
        scroll = caret_x + CARET_WIDTH - viewport_width;
    }
    let max_scroll = (text_width + CARET_WIDTH - viewport_width).max(0.0);
    scroll.clamp(0.0, max_scroll)
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct InlineTextStyle {
    pub font_family: &'static str,
    pub font_size: f32,
    pub font_weight: FontWeight,
    pub text_color: Hsla,
    pub centered: bool,
}

#[derive(Default)]
pub struct InlineTextLayout {
    pub(crate) target: Option<ActiveTextTarget>,
    pub(crate) bounds: Bounds<Pixels>,
    pub(crate) viewport_bounds: Bounds<Pixels>,
    pub(crate) field_bounds: Option<(ActiveTextTarget, Bounds<Pixels>)>,
    pub(crate) scroll_x: f32,
    pub(crate) shaped: Option<ShapedLine>,
    pub(crate) text_len: usize,
    pub(crate) last_click: Option<(ActiveTextTarget, Instant, gpui_kit::Point<Pixels>)>,
    pub(crate) dragging: Option<ActiveTextTarget>,
}

impl std::fmt::Debug for InlineTextLayout {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("InlineTextLayout")
            .field("target", &self.target)
            .field("bounds", &self.bounds)
            .field("scroll_x", &self.scroll_x)
            .field("text_len", &self.text_len)
            .field("dragging", &self.dragging)
            .finish()
    }
}

impl InlineTextLayout {
    pub(crate) fn contains_target(
        &self,
        target: ActiveTextTarget,
        position: gpui_kit::Point<Pixels>,
    ) -> bool {
        if let Some((recorded_target, bounds)) = self.field_bounds
            && recorded_target == target
        {
            return bounds.contains(&position);
        }
        self.target == Some(target) && self.viewport_bounds.contains(&position)
    }

    pub(crate) fn index_for_x(&self, window_x: Pixels) -> usize {
        let Some(shaped) = self.shaped.as_ref() else {
            return self.text_len;
        };
        let local_x = f32::from(window_x - self.bounds.left()) + self.scroll_x;
        let index = shaped.closest_index_for_x(px(local_x.max(0.0)));
        index.min(self.text_len)
    }

    pub(crate) fn record_click(
        &mut self,
        target: ActiveTextTarget,
        position: gpui_kit::Point<Pixels>,
        click_count: usize,
    ) -> bool {
        let now = Instant::now();
        let is_double = click_count >= 2
            || self.last_click.is_some_and(|(prev, at, prev_pos)| {
                prev == target
                    && now.duration_since(at) <= DOUBLE_CLICK_WINDOW
                    && (f32::from(position.x - prev_pos.x)).abs() <= DOUBLE_CLICK_SLOP
                    && (f32::from(position.y - prev_pos.y)).abs() <= DOUBLE_CLICK_SLOP
            });
        self.last_click = if is_double {
            None
        } else {
            Some((target, now, position))
        };
        is_double
    }
}

pub type InlineTextLayoutCell = Rc<RefCell<InlineTextLayout>>;

#[derive(Default)]
pub(crate) struct ActiveTextLayoutGlobal(pub(crate) InlineTextLayoutCell);

impl gpui_kit::Global for ActiveTextLayoutGlobal {}

pub(crate) fn active_field_bounds_probe(target: ActiveTextTarget) -> impl IntoElement {
    gpui_kit::canvas(
        move |field_bounds, _window, cx| {
            let layout_cell = cx.default_global::<ActiveTextLayoutGlobal>().0.clone();
            layout_cell.borrow_mut().field_bounds = Some((target, field_bounds));
        },
        |_bounds, _state, _window, _cx| {},
    )
    .absolute()
    .inset_0()
}

pub(crate) fn inline_text_view(
    target: ActiveTextTarget,
    buffer: &TextEditBuffer,
    style: InlineTextStyle,
    cx: &Context<crate::app::App>,
) -> impl IntoElement + use<> {
    let element = InlineTextElement {
        target,
        buffer: buffer.clone(),
        style,
        app: cx.entity().downgrade(),
    };
    div()
        .flex_1()
        .min_w(px(0.0))
        .h_full()
        .flex()
        .items_center()
        .overflow_hidden()
        .cursor(gpui_kit::CursorStyle::IBeam)
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(move |app, event: &MouseDownEvent, _window, cx| {
                cx.stop_propagation();
                app.inline_text_mouse_down(target, event, cx);
            }),
        )
        .child(element)
}

struct InlineTextElement {
    target: ActiveTextTarget,
    buffer: TextEditBuffer,
    style: InlineTextStyle,
    app: gpui_kit::WeakEntity<crate::app::App>,
}

struct InlineTextPrepaint {
    shaped: ShapedLine,
    scroll_x: f32,
    line_height: Pixels,
    text_origin_x: f32,
}

impl Element for InlineTextElement {
    type RequestLayoutState = ();
    type PrepaintState = InlineTextPrepaint;

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut GpuiApp,
    ) -> (LayoutId, Self::RequestLayoutState) {
        let mut style = Style::default();
        style.size.width = gpui_kit::relative(1.0).into();
        style.size.height = gpui_kit::relative(1.0).into();
        (window.request_layout(style, [], cx), ())
    }

    fn prepaint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _request_layout: &mut Self::RequestLayoutState,
        window: &mut Window,
        cx: &mut GpuiApp,
    ) -> Self::PrepaintState {
        let mut font = window.text_style().font();
        font.family = self.style.font_family.into();
        font.weight = self.style.font_weight;
        let font_size = px(self.style.font_size);
        let text: SharedString = self.buffer.text.clone().into();
        let run = TextRun {
            len: text.len(),
            font,
            color: self.style.text_color,
            background_color: None,
            underline: None,
            strikethrough: None,
        };
        let shaped = if text.is_empty() {
            window
                .text_system()
                .shape_line("".into(), font_size, &[], None)
        } else {
            window
                .text_system()
                .shape_line(text, font_size, &[run], None)
        };
        let caret = clamp_boundary(&self.buffer.text, self.buffer.caret);
        let caret_x = f32::from(shaped.x_for_index(caret));
        let text_width = f32::from(shaped.width);
        let viewport_width = f32::from(bounds.size.width).max(0.0);

        let layout_cell = cx.default_global::<ActiveTextLayoutGlobal>().0.clone();
        let mut cell = layout_cell.borrow_mut();
        let previous_scroll = if cell.target == Some(self.target) {
            cell.scroll_x
        } else {
            cell.dragging = None;
            0.0
        };
        let scroll_x = compute_scroll_x(caret_x, text_width, viewport_width, previous_scroll);
        let text_origin_x = if self.style.centered && text_width + CARET_WIDTH < viewport_width {
            ((viewport_width - text_width) * 0.5).floor()
        } else {
            -scroll_x
        };
        cell.target = Some(self.target);
        cell.viewport_bounds = bounds;
        cell.bounds = Bounds {
            origin: point(bounds.left() + px(text_origin_x + scroll_x), bounds.top()),
            size: bounds.size,
        };
        cell.scroll_x = scroll_x;
        cell.text_len = self.buffer.text.len();
        cell.shaped = Some(shaped.clone());

        let line_height = px((self.style.font_size * 1.35).ceil());
        InlineTextPrepaint {
            shaped,
            scroll_x,
            line_height,
            text_origin_x,
        }
    }

    fn paint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _request_layout: &mut Self::RequestLayoutState,
        prepaint: &mut Self::PrepaintState,
        window: &mut Window,
        cx: &mut GpuiApp,
    ) {
        let line_height = prepaint.line_height;
        let text_top = bounds.top() + (bounds.size.height - line_height) * 0.5;
        let text_left = bounds.left() + px(prepaint.text_origin_x);
        let mask = ContentMask { bounds };

        window.with_content_mask(Some(mask), |window| {
            if let Some((start, end)) = self.buffer.selection_range() {
                let start_x = prepaint.shaped.x_for_index(start);
                let end_x = prepaint.shaped.x_for_index(end);
                let sel_width = (end_x - start_x).max(px(0.0));
                if sel_width > px(0.0) {
                    let sel_bounds = Bounds {
                        origin: point(text_left + start_x, text_top),
                        size: size(sel_width, line_height),
                    };
                    window.paint_quad(fill(sel_bounds, color::ACCENT.opacity(0.3)));
                }
            }

            if !self.buffer.text.is_empty() {
                let _ = prepaint.shaped.paint(
                    point(text_left, text_top),
                    line_height,
                    TextAlign::Left,
                    None,
                    window,
                    cx,
                );
            }

            let caret = clamp_boundary(&self.buffer.text, self.buffer.caret);
            let caret_x = prepaint.shaped.x_for_index(caret);
            let caret_bounds = Bounds {
                origin: point(text_left + caret_x, text_top),
                size: size(px(CARET_WIDTH), line_height),
            };
            window.paint_quad(fill(caret_bounds, color::WHITE));
        });

        let target = self.target;
        let move_app = self.app.clone();
        window.on_mouse_event(move |event: &MouseMoveEvent, phase, _window, cx| {
            if phase != gpui_kit::DispatchPhase::Bubble
                || event.pressed_button != Some(MouseButton::Left)
            {
                return;
            }
            let _ = move_app.update(cx, |app, cx| {
                app.inline_text_mouse_move(target, event, cx);
            });
        });
        let up_app = self.app.clone();
        window.on_mouse_event(move |event: &MouseUpEvent, phase, _window, cx| {
            if phase != gpui_kit::DispatchPhase::Bubble || event.button != MouseButton::Left {
                return;
            }
            let _ = up_app.update(cx, |app, cx| {
                app.inline_text_mouse_up(cx);
            });
        });
        let _ = prepaint.scroll_x;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui_kit::{Keystroke, Modifiers};

    fn key_event(key: &str, key_char: Option<&str>, modifiers: Modifiers) -> KeyDownEvent {
        KeyDownEvent {
            keystroke: Keystroke {
                modifiers,
                key: key.to_string(),
                key_char: key_char.map(str::to_string),
            },
            is_held: false,
            prefer_character_input: false,
        }
    }

    fn ctrl() -> Modifiers {
        Modifiers {
            control: true,
            ..Default::default()
        }
    }

    fn shift() -> Modifiers {
        Modifiers {
            shift: true,
            ..Default::default()
        }
    }

    #[test]
    fn opening_selected_replaces_on_type_or_clears_on_backspace_and_delete() {
        let mut buf = TextEditBuffer::new_selected("1080");
        assert_eq!(buf.selection_range(), Some((0, 4)));
        assert_eq!(buf.selected_text(), Some("1080"));

        let filter = InputFilter::Numeric {
            allow_decimal: true,
            allow_negative: true,
            max_len: None,
        };
        assert_eq!(
            buf.handle_key(&key_event("5", Some("5"), Modifiers::default()), filter),
            TextEditOutcome::Changed
        );
        assert_eq!(buf.as_str(), "5");
        assert_eq!(buf.caret, 1);
        assert_eq!(buf.selection_range(), None);

        let mut buf2 = TextEditBuffer::new_selected("42");
        assert_eq!(
            buf2.handle_key(&key_event("backspace", None, Modifiers::default()), filter),
            TextEditOutcome::Changed
        );
        assert_eq!(buf2.as_str(), "");
        assert_eq!(buf2.caret, 0);

        let mut buf3 = TextEditBuffer::new_selected("42");
        assert_eq!(
            buf3.handle_key(&key_event("delete", None, Modifiers::default()), filter),
            TextEditOutcome::Changed
        );
        assert_eq!(buf3.as_str(), "");
        assert_eq!(buf3.caret, 0);
    }

    #[test]
    fn navigation_selection_and_word_jumps() {
        let mut buf = TextEditBuffer::new_end("Layer One Two");
        buf.handle_key(
            &key_event("left", None, ctrl()),
            InputFilter::SingleLineText,
        );
        assert_eq!(buf.caret, 10);
        buf.handle_key(
            &key_event("left", None, ctrl()),
            InputFilter::SingleLineText,
        );
        assert_eq!(buf.caret, 6);
        buf.handle_key(
            &key_event(
                "right",
                None,
                Modifiers {
                    control: true,
                    shift: true,
                    ..Default::default()
                },
            ),
            InputFilter::SingleLineText,
        );
        assert_eq!(buf.selected_text(), Some("One"));
        buf.handle_key(
            &key_event("home", None, shift()),
            InputFilter::SingleLineText,
        );
        assert_eq!(buf.selected_text(), Some("Layer "));
        buf.handle_key(
            &key_event("end", None, Modifiers::default()),
            InputFilter::SingleLineText,
        );
        assert_eq!(buf.caret, buf.text.len());
        assert_eq!(buf.selection_range(), None);
        buf.handle_key(
            &key_event("a", Some("a"), ctrl()),
            InputFilter::SingleLineText,
        );
        assert_eq!(buf.selected_text(), Some("Layer One Two"));
    }

    #[test]
    fn copy_cut_and_paste_sanitization() {
        let mut num = TextEditBuffer::new_selected("123.45");
        let num_filter = InputFilter::Numeric {
            allow_decimal: true,
            allow_negative: true,
            max_len: None,
        };
        assert_eq!(
            num.handle_key(&key_event("c", Some("c"), ctrl()), num_filter),
            TextEditOutcome::Copy("123.45".to_string())
        );
        assert_eq!(
            num.handle_key(&key_event("x", Some("x"), ctrl()), num_filter),
            TextEditOutcome::Cut("123.45".to_string())
        );
        assert_eq!(num.as_str(), "");
        assert!(num.insert_filtered(" -42.5px\n", num_filter));
        assert_eq!(num.as_str(), "-42.5");

        let mut hex = TextEditBuffer::new_selected("#FFFFFF");
        assert!(hex.insert_filtered("  #1a2b3cZZ\n", InputFilter::Hex));
        assert_eq!(hex.as_str(), "#1a2b3c");

        let mut name = TextEditBuffer::new_selected("Old");
        assert!(name.insert_filtered("Line1\r\nLine2\t!", InputFilter::SingleLineText));
        assert_eq!(name.as_str(), "Line1Line2!");
    }

    #[test]
    fn horizontal_scroll_follows_caret() {
        assert_eq!(compute_scroll_x(20.0, 50.0, 80.0, 10.0), 0.0);
        assert_eq!(compute_scroll_x(90.0, 120.0, 60.0, 0.0), 31.5);
        assert_eq!(compute_scroll_x(10.0, 120.0, 60.0, 31.5), 10.0);
    }
}
