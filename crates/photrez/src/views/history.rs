use crate::components::ui;
use crate::i18n::t;
use crate::icons;
use crate::state::AppState;
use crate::tokens::color;

use gpui_kit::base::{h_flex, v_flex};
use gpui_kit::component::Icon;
use gpui_kit::component::scroll::ScrollableElement;
use gpui_kit::prelude::*;
use gpui_kit::{Div, FontWeight, Hsla, TestSupportExt, div, px};

/// Baseline height: 527px = 611 - 84; the flex root adapts to other window heights.
#[expect(
    dead_code,
    reason = "documents baseline geometry; root is flex_1 and absorbs window height"
)]
const PANEL_H: f32 = 527.0;

/// GPUI reserves no scrollbar space, so 6px padding leaves 254px rows in the 260px panel.
const SCROLLBAR_GUTTER: f32 = 6.0;

/// Baseline row bounds: x=273..526, y=38..75.
const ROW_H: f32 = 38.0;

const PAD_X: f32 = 16.0;

const ROW_PY: f32 = 4.0;

const ROW_GAP: f32 = 10.0;

const HINT_PY: f32 = 8.0;

/// Baseline ink: icon x=290..303/y=50..63 at #f28e42; label x=315..344 at #cacaca.
const ICON_ROW: f32 = 16.0;

/// GPUI's 14.5px line box can round down and place the 12px label 1px high.
const TEXT_ROW: f32 = 12.0;

/// The 11px hint uses greyscale rasterization; the 0.1 build has LCD fringes (#c4793f/#398aae).
const TEXT_HINT: f32 = 11.0;

/// A 2.0 stroke width on the *current* row's icon; icons are baked at 1.8-1.85.
const STROKE_ACTIVE: f32 = 2.0;

/// Non-current row icons use a 1.75px stroke.
const STROKE_IDLE: f32 = 1.75;

/// 12% white over `color::PANEL` measures #393939 (RGB 57,57,57).
/// The panel stays #1e1e1e from y=98 through y=564.
const WHITE_12: Hsla = Hsla {
    h: 0.0,
    s: 0.0,
    l: 1.0,
    a: 0.12,
};

const HINT_TEXT_KEY: &str = "history.editsAppearHere";

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Step {
    Current,
    Future,
    Past,
}

impl Step {
    fn for_row(row: &crate::state::HistoryRow) -> Self {
        if row.current {
            Self::Current
        } else if row.applied {
            Self::Past
        } else {
            Self::Future
        }
    }
}

/// The hint appears when the history has at most one row.
/// The 88px dashed "No image open" fallback is not implemented here.
/// Hover/focus fills (2%/7.5%), transitions, selection lock, and scrolling are not reproduced.
/// The baseline list is 67px tall in the 527px column.
pub fn render(
    state: &gpui_kit::Entity<AppState>,
    cx: &gpui_kit::Context<crate::app::App>,
) -> impl IntoElement {
    let (has_document, rows) = {
        let current = state.read(cx);
        (current.has_document, current.history.clone())
    };
    let content = if !has_document {
        v_flex()
            .id("history-empty-no-doc")
            .test_support()
            .w_full()
            .p(px(12.0))
            .child(
                div()
                    .w_full()
                    .h(px(88.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(6.0))
                    .border_1()
                    .border_dashed()
                    .border_color(color::FIELD_BORDER)
                    .font_family(ui::FONT_UI)
                    .text_size(px(12.0))
                    .text_color(color::TEXT_DIM)
                    .child(t("history.noImageOpen")),
            )
            .into_any_element()
    } else {
        let mut list = list_column(&rows, cx);
        if rows.len() <= 1 {
            list = list.child(hint());
        }
        list.id("history-list")
            .overflow_y_scrollbar()
            .pr(px(SCROLLBAR_GUTTER))
            .into_any_element()
    };

    v_flex()
        .id("history-root")
        .test_support()
        .w_full()
        .flex_1()
        .min_h(px(0.0))
        .bg(color::PANEL)
        .child(content)
}

fn list_column(rows: &[crate::state::HistoryRow], cx: &gpui_kit::Context<crate::app::App>) -> Div {
    let mut list = v_flex().flex_1().min_h(px(0.0));
    for (index, item) in rows.iter().enumerate() {
        list = list.child(history_row(index, item, cx));
    }
    list
}

fn history_row(
    index: usize,
    item: &crate::state::HistoryRow,
    cx: &gpui_kit::Context<crate::app::App>,
) -> impl IntoElement {
    let step = Step::for_row(item);
    let (icon_tint, label_color) = match step {
        Step::Current => (color::ACCENT, color::TEXT),
        Step::Future => (color::ICON, color::TEXT_DIM),
        Step::Past => (color::TEXT_DIM, color::TEXT_DIM),
    };
    let stroke = if step == Step::Current {
        STROKE_ACTIVE
    } else {
        STROKE_IDLE
    };

    // "Open" occupies 30px of the 196px label box in the baseline.
    let mut label = div()
        .font_family(ui::FONT_UI)
        .text_size(px(TEXT_ROW))
        .font_weight(FontWeight(500.))
        .text_color(label_color)
        .overflow_hidden()
        .text_ellipsis()
        .whitespace_nowrap()
        .child(item.label.clone());
    if step == Step::Future {
        label = label.italic();
    }

    let on_click = cx.listener(move |app, _, _, cx| {
        app.jump_history_action(index as u64, cx);
    });

    h_flex()
        .id(format!("history-row-{index}"))
        .test_support()
        .h(px(ROW_H))
        .w_full()
        .items_center()
        .gap(px(ROW_GAP))
        .px(px(PAD_X))
        .py(px(ROW_PY))
        .text_color(icon_tint)
        .when(step == Step::Current, |el| el.bg(WHITE_12))
        .when(step != Step::Current, |el| {
            el.hover(|s| s.bg(color::WHITE_10).text_color(color::TEXT))
        })
        .on_click(on_click)
        .child(
            Icon::default()
                .data(icons::with_stroke(action_icon(&item.label), stroke))
                .size(px(ICON_ROW)),
        )
        .child(label)
}

/// Baseline hint ink is #4e4e4e at x=290..373, y=88..97; its brightest pixel is 78.
fn hint() -> Div {
    div()
        .px(px(PAD_X))
        .py(px(HINT_PY))
        .text_size(px(TEXT_HINT))
        // 55% dim text measures about 2.1:1 over the panel, so use full dim strength.
        .text_color(color::TEXT_DIM)
        .child(t(HINT_TEXT_KEY))
}

fn action_icon(label: &str) -> &'static [u8] {
    let l = label.to_lowercase();
    if l == "open" || l.contains("new document") {
        return icons::IMAGE;
    }
    if l.contains("brush") {
        return icons::BRUSH;
    }
    if l.contains("eraser") {
        return icons::ERASER;
    }
    if l.contains("layer") {
        return icons::LAYERS;
    }
    if l.contains("crop") {
        return icons::CROP;
    }
    if l.contains("resize") {
        return icons::MAXIMIZE;
    }
    if l.contains("cut") {
        return icons::SCISSORS;
    }
    if l.contains("paste") {
        return icons::CLIPBOARD;
    }
    if l.contains("selection") || l.contains("deselect") {
        return icons::SQUARE_DASHED;
    }
    icons::HISTORY
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn action_icon_map() {
        assert_eq!(action_icon("Open"), icons::IMAGE);
        assert_eq!(action_icon("New Document"), icons::IMAGE);
        assert_eq!(action_icon("new document"), icons::IMAGE);
        assert_eq!(action_icon("Brush"), icons::BRUSH);
        assert_eq!(action_icon("Eraser"), icons::ERASER);
        assert_eq!(action_icon("Layer"), icons::LAYERS);
        assert_eq!(action_icon("Crop"), icons::CROP);
        assert_eq!(action_icon("Resize"), icons::MAXIMIZE);
        assert_eq!(action_icon("Cut"), icons::SCISSORS);
        assert_eq!(action_icon("Paste"), icons::CLIPBOARD);
        assert_eq!(action_icon("Selection"), icons::SQUARE_DASHED);
        assert_eq!(action_icon("Deselect"), icons::SQUARE_DASHED);
        assert_eq!(action_icon("Unknown"), icons::HISTORY);
    }

    #[test]
    fn step_for_row_maps_cursor() {
        use crate::state::HistoryRow;
        let past = HistoryRow {
            label: "Brush".into(),
            applied: true,
            current: false,
        };
        let current = HistoryRow {
            label: "Brush".into(),
            applied: true,
            current: true,
        };
        let future = HistoryRow {
            label: "Brush".into(),
            applied: false,
            current: false,
        };
        assert_eq!(Step::for_row(&past), Step::Past);
        assert_eq!(Step::for_row(&current), Step::Current);
        assert_eq!(Step::for_row(&future), Step::Future);
    }

    #[test]
    fn hint_text_is_the_single_row_copy() {
        assert_eq!(t(HINT_TEXT_KEY), "Edits appear here");
    }

    #[test]
    fn step_variants_are_distinct() {
        assert_ne!(Step::Current, Step::Future);
        assert_ne!(Step::Current, Step::Past);
        assert_ne!(Step::Future, Step::Past);
    }
}
