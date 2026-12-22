use super::*;

/// A floating options panel stops growing here and scrolls instead.
const PANEL_MAX_H: f32 = 320.0;

// ── Shared parts ───────────────────────────────────────────────────────────────

/// A quiet tool context: icon plus short title, no border and no fill.
pub(super) fn tool_pill(icon: &'static [u8], label: String) -> impl IntoElement {
    h_flex()
        .h(px(CTRL_H))
        .flex_shrink_0()
        .items_center()
        .gap(px(GAP))
        .px(px(4.0))
        .text_size(px(11.5))
        .font_weight(FontWeight(600.))
        .text_color(color::TEXT)
        .child(
            Icon::default()
                .data(icon)
                .size(px(ICON_MD))
                .text_color(color::TEXT_DIM),
        )
        .child(div().child(label))
}

/// A thin vertical divider between control groups.
pub(super) fn divider() -> impl IntoElement {
    div()
        .h(px(DIV_H))
        .w(px(DIV_W))
        .flex_shrink_0()
        .bg(color::DIVIDER)
}

/// Option checkbox row: a borderless desktop checkbox plus its label.
pub(super) fn option_checkbox_action(
    id: &'static str,
    label: String,
    checked: bool,
    focus: Option<gpui_kit::FocusHandle>,
    cx: &Context<crate::app::App>,
    on_click: impl Fn(&mut crate::app::App, &mut Context<crate::app::App>) + 'static,
) -> impl IntoElement {
    let mut el = div()
        .id(id)
        .test_support()
        .aria_label(label.clone())
        .h_flex()
        .h(px(CTRL_H))
        .items_center()
        .gap(px(GAP))
        .rounded(px(RADIUS))
        .px(px(FIELD_PX))
        .text_size(px(TEXT_SM))
        .font_weight(FontWeight(500.))
        .hover(|s| s.bg(color::WHITE_5))
        .active(|s| s.bg(ui::PRESS_FILL))
        .on_click(cx.listener(move |app, _: &gpui_kit::ClickEvent, _window, cx| on_click(app, cx)))
        .child(if checked {
            checked_box()
        } else {
            unchecked_box()
        })
        .child(if checked {
            div()
                .font_weight(FontWeight(600.))
                .text_color(color::TEXT)
                .child(label.to_string())
        } else {
            div().text_color(color::TEXT_DIM).child(label.to_string())
        });
    if let Some(handle) = focus {
        el = ui::tabbable_focus(el, &handle);
    }
    el
}

/// The checked square: accent fill with dark ink and a 1px shadow.
pub(super) fn checked_box() -> Div {
    div()
        .h_flex()
        .size(px(ICON_MD))
        .flex_shrink_0()
        .items_center()
        .justify_center()
        .rounded(px(RADIUS_SM))
        .bg(color::ACCENT)
        .shadow(vec![
            BoxShadow::new(px(0.), px(1.), SHADOW_XS).blur_radius(px(2.)),
        ])
        .child(
            Icon::default()
                .data(icons::with_stroke(icons::CHECK, STROKE_CHECK))
                .size(px(ICON_SM))
                .text_color(color::TOPBAR),
        )
}

/// The unchecked square: field fill with a control border, no tick.
pub(super) fn unchecked_box() -> Div {
    div()
        .h_flex()
        .size(px(ICON_MD))
        .flex_shrink_0()
        .items_center()
        .justify_center()
        .rounded(px(RADIUS_SM))
        .border_1()
        .border_color(color::FIELD_BORDER)
        .bg(color::FIELD)
}

/// An editable numeric field drawn at rest.
pub(super) fn editable_field(
    id: &'static str,
    label: &str,
    width: f32,
    value: &'static str,
    suffix: &'static str,
) -> impl IntoElement {
    editable_field_text(id, label, width, value.to_string(), suffix)
}

/// The inert field shell behind [`editable_field`]: same box, live value text.
pub(super) fn editable_field_text(
    id: &'static str,
    label: &str,
    width: f32,
    value: String,
    suffix: &'static str,
) -> impl IntoElement {
    div()
        .id(id)
        .test_support()
        .h_flex()
        .h(px(CTRL_H))
        .w(px(width))
        .items_center()
        .gap(px(ITEM_GAP))
        .rounded(px(RADIUS))
        .border_1()
        .border_color(color::BORDER)
        .bg(color::FIELD)
        .px(px(FIELD_PX))
        // These fields keep their resting border under the pointer.
        .when(show_field_labels(), |el| el.child(dim_span(label)))
        .child(div().flex_1().min_w(px(0.)).child(value_text(value)))
        .child(suffix_span(suffix))
}

/// A read-only W/H field: value and suffix packed left, no interactive border.
pub(super) fn num_field(
    label: &str,
    width: f32,
    value: String,
    suffix: &'static str,
) -> impl IntoElement {
    h_flex()
        .h(px(CTRL_H))
        .w(px(width))
        .items_center()
        .gap(px(ITEM_GAP))
        .rounded(px(RADIUS))
        .bg(color::FIELD.opacity(0.5))
        .px(px(FIELD_PX))
        .when(show_field_labels(), |el| el.child(dim_span(label)))
        .child(
            div()
                .font_family(ui::FONT_MONO)
                .text_size(px(TEXT_SM))
                .font_weight(FontWeight(600.))
                .text_color(color::TEXT_DIM)
                .child(value),
        )
        .child(suffix_span(suffix))
}

/// Value run: 11px monospace, semibold, white.
pub(super) fn value_text(value: String) -> impl IntoElement {
    div()
        .font_family(ui::FONT_MONO)
        .text_size(px(TEXT_SM))
        .font_weight(FontWeight(600.))
        .text_color(color::WHITE)
        .child(value)
}

/// Caption run: 10px medium label in `#A1A1AA`.
pub(super) fn dim_span(text: &str) -> impl IntoElement {
    div()
        .text_size(px(TEXT_XS))
        .font_weight(FontWeight(500.))
        .text_color(color::TEXT_DIM)
        .child(text.to_string())
}

pub(super) fn suffix_span(s: &'static str) -> impl IntoElement {
    dim_span(s)
}

/// Hover tooltip: the control publishes its id on hover and a deferred panel paints it.
pub(crate) fn tooltip(
    state: &gpui_kit::Entity<AppState>,
    id: impl Into<String>,
    text: impl Into<String>,
    shortcut: Option<&'static str>,
    cx: &Context<crate::app::App>,
    child: impl IntoElement,
) -> impl IntoElement {
    tooltip_anchored(state, id, text, shortcut, PanelAnchor::Left, cx, child)
}

/// Right-anchored tooltip for controls near the window's right edge.
pub(crate) fn tooltip_right(
    state: &gpui_kit::Entity<AppState>,
    id: impl Into<String>,
    text: impl Into<String>,
    shortcut: Option<&'static str>,
    cx: &Context<crate::app::App>,
    child: impl IntoElement,
) -> impl IntoElement {
    tooltip_anchored(state, id, text, shortcut, PanelAnchor::Right, cx, child)
}

fn tooltip_anchored(
    state: &gpui_kit::Entity<AppState>,
    id: impl Into<String>,
    text: impl Into<String>,
    shortcut: Option<&'static str>,
    anchor: PanelAnchor,
    cx: &Context<crate::app::App>,
    child: impl IntoElement,
) -> impl IntoElement {
    let id: String = id.into();
    let shown = {
        let s = state.read(cx);
        s.tooltip.as_deref() == Some(id.as_str())
            && s.tooltip_since.is_some_and(|since| {
                cx.background_executor().now().duration_since(since) >= crate::app::TOOLTIP_DELAY
            })
    };
    let hover_id = id.clone();
    let mut wrapper = h_flex()
        .id(format!("{id}-hover"))
        .test_support()
        .relative()
        .flex_shrink_0()
        .items_center()
        .on_hover(cx.listener(move |app, hovered: &bool, _window, cx| {
            if *hovered {
                app.set_tooltip(Some(hover_id.clone()), cx);
            } else {
                app.clear_tooltip(&hover_id, cx);
            }
        }))
        .child(child);
    if shown {
        let mut panel = div()
            .id(format!("{id}-tooltip"))
            .test_support()
            .absolute()
            .bottom(px(CTRL_H + 6.0))
            .when(anchor == PanelAnchor::Left, |panel| panel.left(px(0.0)))
            .when(anchor == PanelAnchor::Right, |panel| panel.right(px(0.0)))
            .flex()
            .items_center()
            .gap(px(GAP))
            .rounded(px(RADIUS))
            .border_1()
            .border_color(color::BORDER)
            .bg(color::TOOLBAR)
            .px(px(PILL_PX))
            .py(px(4.0))
            .text_size(px(TEXT_SM))
            .text_color(color::WHITE)
            .shadow(vec![
                BoxShadow::new(px(0.), px(6.), SHADOW_XS).blur_radius(px(14.)),
            ])
            .child(text.into());
        if let Some(shortcut) = shortcut {
            panel = panel.child(dim_span(shortcut));
        }
        wrapper = wrapper.child(gpui_kit::deferred(panel));
    }
    wrapper
}

/// Which trigger edge a floating panel aligns to.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum PanelAnchor {
    Left,
    Right,
}

/// A live dropdown: closed chrome plus a deferred option panel when open.
#[allow(clippy::too_many_arguments)] // flat args mirror the dropdown's option props
pub(crate) fn live_select(
    id: &'static str,
    icon: Option<&'static [u8]>,
    prefix: Option<&str>,
    value: String,
    options: &'static [&'static str],
    active: usize,
    open: bool,
    panel_bounds: std::rc::Rc<std::cell::Cell<Option<gpui_kit::Bounds<gpui_kit::Pixels>>>>,
    cx: &Context<crate::app::App>,
) -> impl IntoElement {
    let owned: Vec<String> = options.iter().map(|option| option.to_string()).collect();
    live_select_sized(
        id,
        icon,
        prefix,
        value,
        owned,
        active,
        open,
        panel_bounds,
        false,
        cx,
    )
}

/// [`live_select`] over a runtime-built option list, e.g. the font families.
#[allow(clippy::too_many_arguments)] // flat args mirror the dropdown's option props
pub(crate) fn live_select_owned(
    id: &'static str,
    value: String,
    options: Vec<String>,
    active: usize,
    open: bool,
    panel_bounds: std::rc::Rc<std::cell::Cell<Option<gpui_kit::Bounds<gpui_kit::Pixels>>>>,
    cx: &Context<crate::app::App>,
) -> impl IntoElement {
    live_select_sized(
        id,
        None,
        None,
        value,
        options,
        active,
        open,
        panel_bounds,
        false,
        cx,
    )
}

/// [`live_select_owned`] stretched to its slot, for inspector rows.
pub(crate) fn live_select_owned_full_width(
    id: &'static str,
    value: String,
    options: Vec<String>,
    active: usize,
    open: bool,
    panel_bounds: std::rc::Rc<std::cell::Cell<Option<gpui_kit::Bounds<gpui_kit::Pixels>>>>,
    cx: &Context<crate::app::App>,
) -> impl IntoElement {
    live_select_sized(
        id,
        None,
        None,
        value,
        options,
        active,
        open,
        panel_bounds,
        true,
        cx,
    )
}

/// [`live_select`] stretched to its slot, for inspector rows with no sibling.
#[allow(clippy::too_many_arguments)] // flat args mirror the dropdown's option props
pub(crate) fn live_select_full_width(
    id: &'static str,
    value: String,
    options: &'static [&'static str],
    active: usize,
    open: bool,
    panel_bounds: std::rc::Rc<std::cell::Cell<Option<gpui_kit::Bounds<gpui_kit::Pixels>>>>,
    cx: &Context<crate::app::App>,
) -> impl IntoElement {
    let owned: Vec<String> = options.iter().map(|option| option.to_string()).collect();
    live_select_sized(
        id,
        None,
        None,
        value,
        owned,
        active,
        open,
        panel_bounds,
        true,
        cx,
    )
}

#[allow(clippy::too_many_arguments)] // flat args mirror the dropdown's option props
fn live_select_sized(
    id: &'static str,
    icon: Option<&'static [u8]>,
    prefix: Option<&str>,
    value: String,
    options: Vec<String>,
    active: usize,
    open: bool,
    panel_bounds: std::rc::Rc<std::cell::Cell<Option<gpui_kit::Bounds<gpui_kit::Pixels>>>>,
    full_width: bool,
    cx: &Context<crate::app::App>,
) -> impl IntoElement {
    let mut trigger = div()
        .id(id)
        .test_support()
        .h(px(CTRL_H))
        .flex_shrink_0()
        .h_flex()
        .items_center()
        .gap(px(GAP))
        .rounded(px(RADIUS))
        .border_1()
        .border_color(color::BORDER)
        .bg(color::FIELD)
        .px(px(PILL_PX))
        .text_size(px(TEXT_SM))
        .font_weight(FontWeight(500.))
        .when(full_width, |el| el.w_full().justify_between());
    let label = match prefix {
        Some(p) => h_flex()
            .child(div().text_color(color::TEXT_DIM).child(p.to_string()))
            .child(
                div()
                    .font_weight(FontWeight(600.))
                    .text_color(color::WHITE)
                    .child(value),
            ),
        None => div()
            .font_weight(FontWeight(600.))
            .text_color(color::WHITE)
            .child(value),
    };
    if let Some(data) = icon {
        trigger = trigger.child(
            Icon::default()
                .data(icons::with_stroke(data, STROKE_DROPDOWN))
                .size(px(ICON_MD))
                .text_color(color::ACCENT),
        );
    }
    trigger = trigger.child(label).child(
        Icon::default()
            .data(icons::with_stroke(icons::CHEVRON_DOWN, STROKE_DROPDOWN))
            .size(px(ICON_SM))
            .text_color(color::TEXT_DIM),
    );
    let option_count = options.len();
    let trigger = trigger.on_click(cx.listener(
        move |app, _: &gpui_kit::ClickEvent, window, cx| {
            app.toggle_select(id, active, option_count, window, cx);
        },
    ));
    let mut wrapper = div()
        .relative()
        .flex_shrink_0()
        .when(full_width, |el| el.flex_1().min_w(px(0.0)))
        .child(trigger);
    if open {
        let panel = floating_options_panel(id, &options, active, CTRL_H + 4.0, 0.0, 140.0, cx);
        wrapper = wrapper.child(gpui_kit::deferred(SelectPanelSurface::new(
            panel,
            panel_bounds,
        )));
    }
    wrapper
}

/// One segment of a segmented control: icon or text, active on the field fill.
pub(super) fn bar_segment(
    id: &'static str,
    label: Option<String>,
    icon: Option<&'static [u8]>,
    active: bool,
    cx: &Context<crate::app::App>,
    on_click: impl Fn(&mut crate::app::App, &mut Context<crate::app::App>) + 'static,
) -> gpui_kit::AnyElement {
    let mut segment = div()
        .id(id)
        .test_support()
        .h(px(18.0))
        .px(px(6.0))
        .flex()
        .items_center()
        .justify_center()
        .gap(px(ICON_GAP))
        .rounded(px(RADIUS_SM))
        .text_size(px(TEXT_SM))
        .font_weight(FontWeight(500.))
        .text_color(if active { color::TEXT } else { color::TEXT_DIM })
        .hover(move |s| {
            if active {
                s
            } else {
                s.bg(color::WHITE_5).text_color(color::TEXT)
            }
        })
        .on_click(
            cx.listener(move |app, _: &gpui_kit::ClickEvent, _window, cx| {
                on_click(app, cx);
            }),
        );
    if active {
        segment = segment.bg(color::FIELD).shadow(vec![
            BoxShadow::new(px(0.), px(1.), SHADOW_XS).blur_radius(px(2.)),
        ]);
    }
    if let Some(icon) = icon {
        segment = segment.child(Icon::default().data(icon).size(px(ICON_MD)).text_color(
            if active {
                color::ACCENT
            } else {
                color::TEXT_DIM
            },
        ));
    }
    if let Some(label) = label {
        segment = segment.child(label);
    }
    segment.into_any_element()
}

/// The segmented track: a recessed 24px row of mutually exclusive segments.
pub(super) fn bar_segmented(segments: Vec<gpui_kit::AnyElement>) -> Div {
    h_flex()
        .h(px(CTRL_H))
        .flex_shrink_0()
        .p(px(2.0))
        .gap(px(2.0))
        .items_center()
        .rounded(px(RADIUS))
        .border_1()
        .border_color(color::BORDER)
        .bg(color::BG)
        .children(segments)
}

/// The shared floating options panel for every select in the app.
pub(crate) fn floating_options_panel(
    id: &'static str,
    options: &[String],
    active: usize,
    anchor_top: f32,
    anchor_left: f32,
    min_w: f32,
    cx: &Context<crate::app::App>,
) -> impl IntoElement {
    floating_options_panel_with_footer(
        id,
        options,
        active,
        anchor_top,
        anchor_left,
        min_w,
        None,
        cx,
    )
}

/// [`floating_options_panel`] plus an optional footer kept inside the surface.
#[allow(clippy::too_many_arguments)] // flat args mirror the dropdown's option props
pub(crate) fn floating_options_panel_with_footer(
    id: &'static str,
    options: &[String],
    active: usize,
    anchor_top: f32,
    anchor_left: f32,
    min_w: f32,
    footer: Option<gpui_kit::AnyElement>,
    cx: &Context<crate::app::App>,
) -> impl IntoElement {
    floating_options_panel_anchored(
        id,
        options,
        active,
        anchor_top,
        anchor_left,
        min_w,
        PanelAnchor::Left,
        footer,
        cx,
    )
}

/// The right-aligned variant: the panel's right edge meets the trigger's.
pub(crate) fn floating_options_panel_right(
    id: &'static str,
    options: &[String],
    active: usize,
    anchor_top: f32,
    min_w: f32,
    cx: &Context<crate::app::App>,
) -> impl IntoElement {
    floating_options_panel_anchored(
        id,
        options,
        active,
        anchor_top,
        0.0,
        min_w,
        PanelAnchor::Right,
        None,
        cx,
    )
}

#[allow(clippy::too_many_arguments)] // flat args mirror the dropdown's option props
fn floating_options_panel_anchored(
    id: &'static str,
    options: &[String],
    active: usize,
    anchor_top: f32,
    anchor_left: f32,
    min_w: f32,
    anchor: PanelAnchor,
    footer: Option<gpui_kit::AnyElement>,
    cx: &Context<crate::app::App>,
) -> impl IntoElement {
    let mut panel = div()
        .id(format!("{id}-panel"))
        .test_support()
        .absolute()
        .top(px(anchor_top))
        .min_w(px(min_w))
        .flex()
        .flex_col()
        .rounded(px(6.0))
        .border_1()
        .border_color(color::BORDER)
        .bg(color::PANEL)
        .py(px(4.0))
        .occlude()
        // A long list stays reachable in a short window instead of running off.
        .max_h(px(PANEL_MAX_H))
        .overflow_y_scroll()
        .shadow(vec![
            BoxShadow::new(px(0.), px(6.), SHADOW_XS).blur_radius(px(18.)),
        ]);
    panel = match anchor {
        PanelAnchor::Left => panel.left(px(anchor_left)),
        PanelAnchor::Right => panel.right(px(anchor_left)),
    };
    for (index, option) in options.iter().enumerate() {
        panel = panel.child(
            div()
                .id(format!("{id}-option-{index}"))
                .test_support()
                .h(px(26.0))
                .px(px(FIELD_PX))
                .flex()
                .items_center()
                .justify_between()
                .text_size(px(11.5))
                .font_family(ui::FONT_UI)
                .text_color(if index == active {
                    color::ACCENT
                } else {
                    color::TEXT
                })
                .hover(|s| s.bg(ui::MENU_ROW_HOVER_FILL))
                .active(|s| s.bg(ui::MENU_ROW_HOVER_FILL))
                .on_click(
                    cx.listener(move |app, _: &gpui_kit::ClickEvent, _window, cx| {
                        app.choose_select(id, index, cx);
                    }),
                )
                .child(option.clone())
                .when(index == active, |el| {
                    el.child(
                        Icon::default()
                            .data(icons::CHECK)
                            .size(px(ICON_SM))
                            .text_color(color::ACCENT),
                    )
                }),
        );
    }
    if let Some(footer) = footer {
        panel = panel.child(footer);
    }
    panel
}

/// A 1.75-stroke chevron used by the text bar's custom buttons.
pub(super) fn chevron_175() -> impl IntoElement {
    Icon::default()
        .data(icons::with_stroke(icons::CHEVRON_DOWN, STROKE_PILL))
        .size(px(ICON_SM))
        .text_color(color::TEXT_DIM)
}

/// A subtle drop shadow as two layered shadows.
pub(super) fn shadow_sm_layers() -> Vec<BoxShadow> {
    vec![
        BoxShadow::new(px(0.), px(1.), hsla(0.0, 0.0, 0.0, 0.10)).blur_radius(px(3.)),
        BoxShadow::new(px(0.), px(1.), hsla(0.0, 0.0, 0.0, 0.10))
            .blur_radius(px(2.))
            .spread_radius(px(-1.)),
    ]
}

/// A 1px white ring at 20% opacity, as a spread shadow.
pub(super) fn ring_white_20() -> BoxShadow {
    BoxShadow::new(px(0.), px(0.), color::WHITE_20).spread_radius(px(1.))
}

// ── Brush bar ────────────────────────────────────────────────────────────────

/// The shared look of one option-bar numeric field.
pub(super) struct FieldLook {
    pub id: &'static str,
    pub label: String,
    pub width: f32,
    pub suffix: &'static str,
}

/// A brush-bar numeric field: click to edit, live commit, Enter ends, Escape restores.
pub(super) fn brush_field(
    look: FieldLook,
    value: String,
    editing: Option<String>,
    focus: Option<gpui_kit::FocusHandle>,
    cx: &Context<crate::app::App>,
) -> impl IntoElement {
    numeric_field(
        look.id,
        look.label,
        FieldWidth::Value(look.width),
        value,
        look.suffix,
        editing,
        focus,
        crate::app::App::begin_brush_field,
        cx,
    )
}

/// A 40%-opacity wrapper for the selection bar's disabled fields.
pub(super) fn dimmed(el: impl IntoElement) -> Div {
    div().opacity(0.4).child(el)
}

/// One centred, never-squeezed row with a 4px gap, around paired fields.
pub(super) fn field_pair(first: impl IntoElement, second: impl IntoElement) -> Div {
    h_flex()
        .flex_shrink_0()
        .items_center()
        .gap(px(ITEM_GAP))
        .child(first)
        .child(second)
}

// ── Paint Bucket ───────────────────────────────────────────────────────────────
