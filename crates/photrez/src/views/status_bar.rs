use gpui_kit::base::h_flex;
use gpui_kit::component::Icon;
use gpui_kit::prelude::*;
use gpui_kit::{Hsla, StyledText, TestSupportExt, TextRun, div, font, px};

use crate::components::ui;
use crate::i18n::t;
use crate::icons;
use crate::tokens::color;

use gpui_kit::Div;

const BAR_H: f32 = 24.0;

/// 12px side inset; at 1366px, content spans x=12 through x=1354.
const BAR_PX: f32 = 12.0;

const TEXT_SIZE: f32 = 10.5;

/// The measured 15px line box paints rows y=5..19, rather than the natural 15.75px height.
const LINE_H: f32 = 15.0;

const GROUP_GAP: f32 = 12.0;

const CELL_PAD: f32 = 12.0;

/// 20px right-group gap retained as part of the component contract.
const RIGHT_GAP: f32 = 20.0;

const BTN_GAP: f32 = 4.0;

const HISTORY_ICON: f32 = 14.0;

/// Override the icon's built-in 1.8-unit stroke with 1.75.
const ICON_STROKE: f32 = 1.75;

/// Symmetric padding gives the 24px minimum target without shifting content.
const HIT_PY: f32 = 4.5;

/// Keeps long save errors from displacing the History button.
const SAVE_ERROR_MAX_W: f32 = 420.0;

/// Uses U+00D7 to match the rendered multiplication sign.
const DOC_SIZE: &str = "800 \u{d7} 600 px"; // i18n-exempt: numeric value

const ZOOM: &str = "88%"; // i18n-exempt: numeric value

/// Measured at 132/202: #CACACA at 60% over the #1E1E1E panel.
const STATUS_COLOR: Hsla = Hsla {
    h: color::TEXT.h,
    s: color::TEXT.s,
    l: color::TEXT.l,
    a: 0.6,
};

/// Measured tail peak is ~94 at 40%; the 60% labels peak ~122 and full text 202.
#[cfg(any(test, feature = "input-measurement"))]
const FRAME_TAIL_COLOR: Hsla = Hsla {
    h: color::TEXT.h,
    s: color::TEXT.s,
    l: color::TEXT.l,
    a: 0.4,
};

/// p50 and p95 draw times over the last 120 frames, in milliseconds.
/// The cell varies by run; its measured segment is x=764..912, y=801..815.
#[derive(Clone, Copy, Debug, Default)]
pub struct FrameMetrics {
    pub p50_ms: f64,
    pub p95_ms: f64,
    pub frames: usize,
}

#[cfg(test)]
const FRAME: FrameMetrics = FrameMetrics {
    p50_ms: 1.1,
    p95_ms: 1.9,
    frames: 1,
};

#[cfg(any(test, feature = "input-measurement"))]
impl FrameMetrics {
    fn p50_str(&self) -> String {
        format!("{:.1}", self.p50_ms)
    }
    fn p95_str(&self) -> String {
        format!("{:.1}", self.p95_ms)
    }
}

/// Nearest-rank percentile over draw durations, in ms. Empty input gives 0.0.
#[cfg(any(test, feature = "input-measurement"))]
pub fn frame_metrics_from_samples(samples: &[std::time::Duration]) -> FrameMetrics {
    if samples.is_empty() {
        return FrameMetrics::default();
    }
    let mut sorted = samples.to_vec();
    sorted.sort_unstable();
    fn rank(len: usize, fraction: f64) -> usize {
        let index = ((len as f64) * fraction).ceil() as usize;
        index.clamp(1, len) - 1
    }
    let p50 = sorted[rank(sorted.len(), 0.50)].as_secs_f64() * 1000.0;
    let p95 = sorted[rank(sorted.len(), 0.95)].as_secs_f64() * 1000.0;
    FrameMetrics {
        p50_ms: p50,
        p95_ms: p95,
        frames: sorted.len(),
    }
}

/// At 1366x820, the 24px bar spans the client width at y=796.
#[allow(clippy::too_many_arguments)] // six live cells plus the state the trigger writes
pub fn render(
    status_error: Option<&str>,
    zoom_percent: Option<u32>,
    doc_size: Option<(u32, u32)>,
    tool: crate::state::ToolId,
    selection_shape: crate::state::SelectionShape,
    layer_name: Option<&str>,
    autosave: crate::state::AutosaveStatus,
    frame: FrameMetrics,
    status_tip: String,
    state: &gpui_kit::Entity<crate::state::AppState>,
    cx: &Context<crate::app::App>,
) -> impl IntoElement {
    let (history_open, selected_count) = {
        let current = state.read(cx);
        (
            current.layer_tab == crate::state::LayerTab::History,
            current.selected_layers.len(),
        )
    };
    let has_document = doc_size.is_some();
    h_flex()
        .relative()
        .h(px(BAR_H))
        .flex_shrink_0()
        .justify_between()
        .border_t_1()
        // The global #333333 border overrides #2e2e2e; the top rule measures #333 across 1366px.
        .border_color(color::BORDER)
        .bg(color::PANEL)
        .px(px(BAR_PX))
        // Use Inter because GPUI's default `.SystemUIFont` is Segoe UI here.
        .font_family(ui::FONT_UI)
        .text_size(px(TEXT_SIZE))
        .line_height(px(LINE_H))
        .text_color(color::TEXT_DIM)
        // Keep the empty left child so `justify_between` leaves History on the right.
        .child(if has_document {
            ui::clip(left_group(
                zoom_percent,
                doc_size,
                tool,
                selection_shape,
                layer_name,
                selected_count,
                state.read(cx).heavy_op,
                frame,
                &status_tip,
            ))
            .into_any_element()
        } else {
            div().into_any_element()
        })
        .child(ui::pin(right_group(
            status_error,
            autosave,
            &state.read(cx).save_progress,
            history_open,
            has_document,
            cx,
        )))
}

/// With Inter at 1366px, separators land at x=125, 204, 314, 608 and ~760.
#[cfg_attr(not(feature = "input-measurement"), allow(unused_variables))]
#[allow(clippy::too_many_arguments)] // flat status cells, same as `render`
fn left_group(
    zoom_percent: Option<u32>,
    doc_size: Option<(u32, u32)>,
    tool: crate::state::ToolId,
    selection_shape: crate::state::SelectionShape,
    layer_name: Option<&str>,
    selected_count: usize,
    heavy: Option<&'static str>,
    frame: FrameMetrics,
    status_tip: &str,
) -> Div {
    let zoom = zoom_percent
        .map(|percent| format!("{percent}%"))
        .unwrap_or_else(|| ZOOM.to_string());
    let doc = doc_size
        .map(|(width, height)| format!("{width} \u{d7} {height} px"))
        .unwrap_or_else(|| DOC_SIZE.to_string());
    let tool_label = t(tool_key(tool, selection_shape));
    let layer_cell = if selected_count > 1 {
        let count = selected_count.to_string();
        divided_tip(&crate::i18n::t_args(
            "status.selectedLayers",
            &[("count", &count)],
        ))
        .into_any_element()
    } else {
        let layer = layer_name
            .map(str::to_string)
            .unwrap_or_else(|| t("status.noActiveLayer"));
        divided_field(&format!("{}: ", t("status.selectedLayer")), &layer).into_any_element()
    };
    let group = h_flex()
        .gap(px(GROUP_GAP))
        .child(field(&format!("{}: ", t("status.canvas")), &doc))
        .child(divided_field(&format!("{}: ", t("status.zoom")), &zoom))
        .child(divided_field(
            &format!("{}: ", t("status.active")),
            &tool_label,
        ))
        .child(divided_tip(status_tip))
        .child(layer_cell)
        .when_some(heavy, |el, heavy| {
            el.child(divided_field(&format!("{}: ", t("common.loading")), heavy))
        });
    #[cfg(feature = "input-measurement")]
    let group = group.child(divided_frame(frame));
    group
}

fn tool_key(
    tool: crate::state::ToolId,
    selection_shape: crate::state::SelectionShape,
) -> &'static str {
    use crate::state::{SelectionShape, ToolId};
    match tool {
        ToolId::Move => "tools.move",
        ToolId::Selection => match selection_shape {
            SelectionShape::Rect => "tools.rectSelect",
            SelectionShape::Ellipse => "tools.ellipseSelect",
        },
        ToolId::Crop => "tools.crop",
        ToolId::Eyedropper => "tools.eyedropper",
        ToolId::Brush => "tools.brush",
        ToolId::Eraser => "tools.eraser",
        ToolId::PaintBucket => "tools.paintBucket",
        ToolId::Gradient => "tools.gradient",
        ToolId::Shape => "tools.shape",
        ToolId::Text => "tools.text",
    }
}

fn field(label: &str, value: &str) -> impl IntoElement {
    div().child(labeled(label, value))
}

fn divided_field(label: &str, value: &str) -> impl IntoElement {
    ruled(labeled(label, value))
}

#[cfg(feature = "input-measurement")]
fn divided_frame(frame: FrameMetrics) -> impl IntoElement {
    ruled(frame_text(&frame, STATUS_COLOR))
}

#[cfg(any(test, feature = "input-measurement"))]
struct FrameRun {
    text: String,
    color: Hsla,
    bold: bool,
}

#[cfg(any(test, feature = "input-measurement"))]
fn frame_run_specs(metrics: &FrameMetrics, status_color: Hsla) -> Vec<FrameRun> {
    // Avoid showing fixed values as measurements when there are no samples.
    let measured = metrics.frames > 0;
    let (p50, p95, unit) = if measured {
        (metrics.p50_str(), metrics.p95_str(), "ms")
    } else {
        ("--".to_string(), "--".to_string(), "")
    };
    vec![
        FrameRun {
            text: "Frame: ".to_string(), // i18n-exempt: not in catalog
            color: status_color,
            bold: false,
        },
        FrameRun {
            text: format!("{p50}{unit} p50"),
            color: color::TEXT,
            bold: true,
        },
        FrameRun {
            text: format!(" p95 {p95}{unit}"),
            color: FRAME_TAIL_COLOR,
            bold: false,
        },
    ]
}

fn status_font(bold: bool) -> gpui_kit::Font {
    let mut text_font = if bold {
        font(ui::FONT_UI).bold()
    } else {
        font(ui::FONT_UI)
    };
    text_font.fallbacks = crate::i18n::locale().font_fallbacks().map(|families| {
        gpui_kit::FontFallbacks::from_fonts(
            families.iter().map(|family| (*family).to_owned()).collect(),
        )
    });
    text_font
}

#[cfg(any(test, feature = "input-measurement"))]
fn frame_runs(specs: &[FrameRun]) -> Vec<TextRun> {
    specs
        .iter()
        .map(|run| TextRun {
            len: run.text.len(),
            font: status_font(run.bold),
            color: run.color,
            ..Default::default()
        })
        .collect()
}

/// Keep the three differently styled runs in one line because GPUI stacks text children.
#[cfg(feature = "input-measurement")]
fn frame_text(metrics: &FrameMetrics, status_color: Hsla) -> StyledText {
    let specs = frame_run_specs(metrics, status_color);
    let joined: String = specs.iter().map(|r| r.text.as_str()).collect();

    StyledText::new(joined).with_runs(frame_runs(&specs))
}

/// Keep the tooltip color separate from its 1px left rule with nested layers.
fn divided_tip(tip: &str) -> impl IntoElement {
    ruled(div().text_color(STATUS_COLOR).child(tip.to_string()))
}

/// Add the measured 1px rule and 12px inset to each cell after the first.
fn ruled(content: impl IntoElement) -> impl IntoElement {
    div()
        .border_l_1()
        .border_color(color::BORDER)
        .pl(px(CELL_PAD))
        .child(content)
}

fn labeled_runs(label: &str, value: &str) -> Vec<TextRun> {
    vec![
        TextRun {
            len: label.len(),
            font: status_font(false),
            color: color::TEXT_DIM,
            ..Default::default()
        },
        TextRun {
            len: value.len(),
            font: status_font(true),
            color: color::TEXT,
            ..Default::default()
        },
    ]
}

/// Use inline runs because GPUI stacks text children instead of flowing them.
fn labeled(label: &str, value: &str) -> StyledText {
    StyledText::new(format!("{label}{value}")).with_runs(labeled_runs(label, value))
}

/// Each autosave state uses an 8px status-colored dot; the busy dot stays static.
fn autosave_cell(autosave: crate::state::AutosaveStatus) -> Option<gpui_kit::AnyElement> {
    use crate::state::AutosaveStatus;
    let (label, dot, text) = match autosave {
        AutosaveStatus::Saving => (t("common.saving"), color::YELLOW_400, color::TEXT_DIM),
        AutosaveStatus::Saved => (t("common.saved"), color::GREEN_400, color::TEXT_DIM),
        AutosaveStatus::Error => (t("common.saveFailed"), color::RED_400, color::RED_400),
        AutosaveStatus::Idle => return None,
    };
    Some(
        h_flex()
            .id("autosave-status")
            .test_support()
            .items_center()
            .gap(px(4.0))
            .child(
                div()
                    .id("autosave-dot")
                    .test_support()
                    .size(px(8.0))
                    .rounded_full()
                    .bg(dot),
            )
            .child(div().text_color(text).child(label))
            .into_any_element(),
    )
}

fn save_progress_cell(
    progress: &crate::state::SaveProgressState,
    cx: &Context<crate::app::App>,
) -> Option<gpui_kit::AnyElement> {
    use crate::state::SaveProgressPhase;
    let (dot, text) = match progress.phase {
        SaveProgressPhase::Idle => return None,
        SaveProgressPhase::Encoding | SaveProgressPhase::Writing => {
            (color::YELLOW_400, color::TEXT_DIM)
        }
        SaveProgressPhase::Done => (color::GREEN_400, color::TEXT_DIM),
        SaveProgressPhase::Cancelled | SaveProgressPhase::Error => (color::RED_400, color::RED_400),
    };
    let mut row = h_flex()
        .id("save-progress")
        .test_support()
        .items_center()
        .gap(px(4.0))
        .child(div().size(px(8.0)).rounded_full().bg(dot))
        .child(div().text_color(text).child(progress.label.clone()));
    if progress.cancellable {
        row = row.child(
            div()
                .id("save-cancel")
                .test_support()
                .px(px(4.0))
                .cursor_pointer()
                .text_color(color::TEXT_DIM)
                .hover(|s| s.text_color(color::TEXT))
                .on_click(cx.listener(|app, _: &gpui_kit::ClickEvent, _window, cx| {
                    cx.stop_propagation();
                    app.cancel_active_save(cx);
                }))
                .child("Cancel"),
        );
    }
    Some(row.into_any_element())
}

fn right_group(
    status_error: Option<&str>,
    autosave: crate::state::AutosaveStatus,
    save_progress: &crate::state::SaveProgressState,
    history_open: bool,
    has_document: bool,
    cx: &Context<crate::app::App>,
) -> Div {
    h_flex()
        .flex_shrink_0()
        .gap(px(RIGHT_GAP))
        .when_some(save_progress_cell(save_progress, cx), |row, cell| {
            row.child(cell)
        })
        .when_some(autosave_cell(autosave), |row, cell| row.child(cell))
        .when_some(status_error, |row, message| {
            row.child(
                div()
                    .id("status-error")
                    .test_support()
                    .max_w(px(SAVE_ERROR_MAX_W))
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_color(color::RED_500)
                    .child(message.to_string()),
            )
        })
        .child(history_button(history_open, has_document, cx))
}

/// The button opens the History dock and uses an accent color while that panel is open.
/// GPUI has no pressed-state attribute, so color is the only open-state cue.
fn history_button(open: bool, enabled: bool, cx: &Context<crate::app::App>) -> impl IntoElement {
    let ink = if open && enabled {
        color::ACCENT
    } else {
        color::TEXT_DIM
    };
    let hover_ink = if open { color::ACCENT } else { color::TEXT };
    h_flex()
        .id("status-history")
        .test_support()
        .gap(px(BTN_GAP))
        .py(px(HIT_PY))
        .text_color(ink)
        .when(!enabled, |el| el.opacity(0.5))
        .when(enabled, |el| {
            el.hover(move |s| s.text_color(hover_ink))
                .on_click(cx.listener(
                    |app, _: &gpui_kit::ClickEvent, _window, cx: &mut Context<crate::app::App>| {
                        app.show_history_panel(cx);
                    },
                ))
        })
        .child(
            Icon::default()
                .data(icons::with_stroke(icons::HISTORY, ICON_STROKE))
                .size(px(HISTORY_ICON))
                .text_color(ink),
        )
        .child(t("panels.history"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frame_cell_runs_match_resting_literal() {
        let runs = frame_run_specs(&FRAME, STATUS_COLOR);

        assert_eq!(runs.len(), 3, "frame cell must have exactly three runs");

        let full: String = runs.iter().map(|r| r.text.as_str()).collect();
        assert_eq!(
            full, "Frame: 1.1ms p50 p95 1.9ms",
            "frame cell text must match the resting literal"
        );

        assert_eq!(runs[0].text, "Frame: ");
        assert!(!runs[0].bold);
        assert_eq!(runs[0].color.a, STATUS_COLOR.a);

        assert_eq!(runs[1].text, "1.1ms p50");
        assert!(runs[1].bold);
        assert_eq!(runs[1].color.a, color::TEXT.a);

        assert_eq!(runs[2].text, " p95 1.9ms");
        assert!(!runs[2].bold);
        assert_eq!(runs[2].color.a, FRAME_TAIL_COLOR.a);
    }

    /// The Selection tool's Active label follows its sub-variant.
    #[test]
    fn selection_tool_reports_its_shape() {
        use crate::state::{SelectionShape, ToolId};
        assert_eq!(
            tool_key(ToolId::Selection, SelectionShape::Rect),
            "tools.rectSelect"
        );
        assert_eq!(
            tool_key(ToolId::Selection, SelectionShape::Ellipse),
            "tools.ellipseSelect"
        );
    }

    #[test]
    fn frame_metrics_source_values() {
        assert_eq!(FRAME.p50_str(), "1.1");
        assert_eq!(FRAME.p95_str(), "1.9");
    }

    #[test]
    fn frame_cell_reports_unavailable_without_samples() {
        let runs = frame_run_specs(&FrameMetrics::default(), STATUS_COLOR);
        let full: String = runs.iter().map(|r| r.text.as_str()).collect();
        assert_eq!(full, "Frame: -- p50 p95 --");
    }

    #[test]
    fn frame_metrics_from_samples_computes_percentiles() {
        use std::time::Duration;
        let samples: Vec<Duration> = (1..=100).map(Duration::from_millis).collect();
        let metrics = frame_metrics_from_samples(&samples);
        assert_eq!(metrics.frames, 100);
        assert_eq!(metrics.p50_ms, 50.0);
        assert_eq!(metrics.p95_ms, 95.0);
        let empty = frame_metrics_from_samples(&[]);
        assert_eq!(empty.frames, 0);
    }

    #[test]
    fn every_tool_label_resolves() {
        use crate::state::ToolId;
        let tools = [
            ToolId::Move,
            ToolId::Selection,
            ToolId::Crop,
            ToolId::Eyedropper,
            ToolId::Brush,
            ToolId::Eraser,
            ToolId::PaintBucket,
            ToolId::Gradient,
            ToolId::Shape,
            ToolId::Text,
        ];
        for tool in tools {
            let key = tool_key(tool, crate::state::SelectionShape::Rect);
            assert_ne!(
                crate::i18n::t(key),
                key,
                "the Active cell renders {key} verbatim: no catalog entry answers it"
            );
        }
    }

    #[test]
    fn status_bar_runs_preserve_cjk_font_fallbacks() {
        let _guard = crate::i18n::TEST_LOCALE_LOCK
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let previous = crate::i18n::locale();

        for code in ["zh-CN", "ja", "ko"] {
            let locale = crate::i18n::Locale::normalize(code);
            let expected = locale.font_fallbacks().map(|families| {
                gpui_kit::FontFallbacks::from_fonts(
                    families.iter().map(|family| (*family).to_owned()).collect(),
                )
            });
            crate::i18n::set_locale(locale);

            for run in labeled_runs("Canvas: ", "800 x 600 px") {
                assert_eq!(
                    run.font.fallbacks, expected,
                    "{code}: labeled TextRun must carry locale CJK font fallbacks"
                );
            }
            for run in frame_runs(&frame_run_specs(&FRAME, STATUS_COLOR)) {
                assert_eq!(
                    run.font.fallbacks, expected,
                    "{code}: frame TextRun must carry locale CJK font fallbacks"
                );
            }
        }

        crate::i18n::set_locale(crate::i18n::Locale::En);
        for run in labeled_runs("Canvas: ", "800 x 600 px") {
            assert_eq!(run.font.fallbacks, None);
        }
        crate::i18n::set_locale(previous);
    }
}
