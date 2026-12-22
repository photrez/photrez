use super::*;

/// A floating options panel stops growing here and scrolls instead.
const PANEL_MAX_H: f32 = 320.0;

// ── Shared parts ───────────────────────────────────────────────────────────────

/// A pill button: an icon plus a label, at the control height.
pub(super) fn tool_pill(icon: &'static [u8], label: String) -> impl IntoElement {
    h_flex()
        .h(px(CTRL_H))
        .flex_shrink_0()
        .items_center()
        .gap(px(GAP))
        .rounded(px(RADIUS))
        .border_1()
        .border_color(color::BORDER)
        .bg(color::FIELD)
        .px(px(PILL_PX))
        .text_size(px(TEXT_SM))
        .font_weight(FontWeight(600.))
        .text_color(ZINC)
        .child(
            Icon::default()
                .data(icon)
                .size(px(ICON_SM))
                .text_color(ZINC),
        )
        .child(div().text_color(color::WHITE).child(label))
}

/// A thin vertical divider between control groups.
pub(super) fn divider() -> impl IntoElement {
    div()
        .h(px(DIV_H))
        .w(px(DIV_W))
        .flex_shrink_0()
        .bg(DIVIDER_LINE)
}

/// Option checkbox row: the Move bar's three are all checked.
/// A checkbox drawn from an explicit `checked` flag.
pub(super) fn option_checkbox_action(
    id: &'static str,
    label: &str,
    checked: bool,
    focus: Option<gpui_kit::FocusHandle>,
    cx: &Context<crate::app::App>,
    on_click: impl Fn(&mut crate::app::App, &mut Context<crate::app::App>) + 'static,
) -> impl IntoElement {
    let mut el = div()
        .id(id)
        .test_support()
        .h_flex()
        .h(px(CTRL_H))
        .items_center()
        .gap(px(GAP))
        .rounded(px(RADIUS))
        .border_1()
        .border_color(color::BORDER)
        .px(px(FIELD_PX))
        .text_size(px(TEXT_SM))
        .font_weight(FontWeight(500.))
        .hover(|s| s.bg(ui::HOVER_FILL))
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
                .text_color(color::WHITE)
                .child(label.to_string())
        } else {
            div().text_color(ZINC).child(label.to_string())
        });
    if let Some(handle) = focus {
        el = ui::tabbable_focus(el, &handle);
    }
    el
}

/// The checked square: accent fill, 1px shadow, tick at stroke 3.5.
pub(super) fn checked_box() -> Div {
    div()
        .h_flex()
        .size(px(ICON_MD))
        .flex_shrink_0()
        .items_center()
        .justify_center()
        .rounded(px(RADIUS_SM))
        .border_1()
        .border_color(color::BORDER)
        .bg(color::ACCENT)
        .shadow(vec![
            BoxShadow::new(px(0.), px(1.), SHADOW_XS).blur_radius(px(2.)),
        ])
        .child(
            Icon::default()
                .data(icons::with_stroke(icons::CHECK, STROKE_CHECK))
                .size(px(ICON_SM))
                .text_color(color::WHITE),
        )
}

/// The unchecked square: field fill, recessed by the same inset well the
/// other fields use, no tick.
pub(super) fn unchecked_box() -> Div {
    div()
        .h_flex()
        .size(px(ICON_MD))
        .flex_shrink_0()
        .items_center()
        .justify_center()
        .rounded(px(RADIUS_SM))
        .border_1()
        .border_color(color::BORDER)
        .bg(FIELD_80)
        .shadow(vec![ui::inset_well()])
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
        // No hover edge: under the pointer these fields keep the
        // border colour they had at rest.
        .when(show_field_labels(), |el| el.child(dim_span(label)))
        .child(div().flex_1().min_w(px(0.)).child(value_text(value)))
        .child(suffix_span(suffix))
}

/// A read-only W/H field: value and suffix packed left.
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
        .border_1()
        .border_color(color::BORDER)
        .bg(color::FIELD)
        .px(px(FIELD_PX))
        .when(show_field_labels(), |el| el.child(dim_span(label)))
        .child(value_text(value))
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
        .text_color(ZINC)
        .child(text.to_string())
}

pub(super) fn suffix_span(s: &'static str) -> impl IntoElement {
    dim_span(s)
}

/// A closed select; a disabled one drops the chevron and dims.
pub(super) fn select_dropdown(
    icon: Option<&'static [u8]>,
    prefix: Option<&str>,
    value: String,
    enabled: bool,
) -> Div {
    let mut btn = div()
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
        .font_weight(FontWeight(500.));
    if !enabled {
        btn = btn.opacity(0.4);
    }

    if let Some(data) = icon {
        btn = btn.child(
            Icon::default()
                .data(icons::with_stroke(data, STROKE_DROPDOWN))
                .size(px(ICON_MD))
                .text_color(color::ACCENT),
        );
    }

    let label = match prefix {
        Some(p) => h_flex()
            .child(div().text_color(ZINC).child(p.to_string()))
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

    btn.child(label).when(enabled, |el| {
        el.child(
            Icon::default()
                .data(icons::with_stroke(icons::CHEVRON_DOWN, STROKE_DROPDOWN))
                .size(px(ICON_SM))
                .text_color(ZINC),
        )
    })
}

/// Hover tooltip: the control publishes its id on hover and a
/// deferred panel paints above it; leaving clears the id.
///
/// The id is owned rather than `&'static str` so callers whose rows carry a
/// per-row id (the layer list) can key both the hover state and the element.
pub(crate) fn tooltip(
    state: &gpui_kit::Entity<AppState>,
    id: impl Into<String>,
    text: impl Into<String>,
    shortcut: Option<&'static str>,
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
            app.set_tooltip(
                if *hovered {
                    Some(hover_id.clone())
                } else {
                    None
                },
                cx,
            );
        }))
        .child(child);
    if shown {
        let mut panel = div()
            .id(format!("{id}-tooltip"))
            .test_support()
            .absolute()
            .bottom(px(CTRL_H + 6.0))
            .left(px(0.0))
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
    live_select_sized(
        id,
        icon,
        prefix,
        value,
        options,
        active,
        open,
        panel_bounds,
        false,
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

#[allow(clippy::too_many_arguments)] // flat args mirror the dropdown's option props
fn live_select_sized(
    id: &'static str,
    icon: Option<&'static [u8]>,
    prefix: Option<&str>,
    value: String,
    options: &'static [&'static str],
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
            .child(div().text_color(ZINC).child(p.to_string()))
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
            .text_color(ZINC),
    );
    let trigger = trigger.on_click(cx.listener(
        move |app, _: &gpui_kit::ClickEvent, window, cx| {
            app.toggle_select(id, active, options.len(), window, cx);
        },
    ));
    let mut wrapper = div()
        .relative()
        .flex_shrink_0()
        .when(full_width, |el| el.flex_1().min_w(px(0.0)))
        .child(trigger);
    if open {
        let owned_options: Vec<String> = options.iter().map(|option| option.to_string()).collect();
        let panel =
            floating_options_panel(id, &owned_options, active, CTRL_H + 4.0, 0.0, 140.0, cx);
        wrapper = wrapper.child(gpui_kit::deferred(SelectPanelSurface::new(
            panel,
            panel_bounds,
        )));
    }
    wrapper
}

/// The shared floating options panel: one dropdown body for every select in
/// the app — option-bar controls, the layer blend modes, the export menu and
/// dialog fields. Positioned under the trigger in the trigger's own
/// coordinate space, it highlights on hover, marks the active option with the
/// accent and a check, and choosing one routes through
/// [`crate::app::App::choose_select`].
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

/// [`floating_options_panel`] plus an optional footer kept inside the floating
/// surface, so extra information never reflows the column under it.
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
        .text_color(ZINC)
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

/// A brush-bar numeric field. Clicking starts an inline edit; valid keystrokes
/// commit live, Enter ends, Escape restores the value.
///
/// An accent focus outline is the target here, but its
/// compiled result and pointer-focus behaviour are not verified.
#[allow(clippy::too_many_arguments)] // flat args mirror the paint field's many props
pub(super) fn brush_field(
    id: &'static str,
    label: &str,
    input_w: f32,
    value: String,
    suffix: &'static str,
    editing: Option<String>,
    focus: Option<gpui_kit::FocusHandle>,
    cx: &Context<crate::app::App>,
) -> impl IntoElement {
    let active = editing.is_some();
    let text = match editing {
        Some(buffer) if buffer.is_empty() => "|".to_string(),
        Some(buffer) => format!("{buffer}|"),
        None => value,
    };
    let mut field = h_flex()
        .id(id)
        .test_support()
        .h(px(CTRL_H))
        .flex_shrink_0()
        .items_center()
        .gap(px(ITEM_GAP))
        .rounded(px(RADIUS))
        .border_1()
        .border_color(color::BORDER)
        .shadow(ui::outline_cue(active))
        .bg(color::FIELD)
        .px(px(FIELD_PX))
        .on_click(
            cx.listener(move |app, _: &gpui_kit::ClickEvent, window, cx| {
                app.begin_brush_field(id, window, cx);
            }),
        )
        .child(dim_span(label))
        .child(
            div()
                .w(px(input_w))
                .flex_none()
                .font_family(ui::FONT_MONO)
                .text_size(px(TEXT_SM))
                .font_weight(FontWeight(600.))
                .text_color(color::WHITE)
                .child(text),
        )
        .child(dim_span(suffix));
    if let Some(handle) = focus {
        field = ui::tabbable_focus(field, &handle).on_key_down(cx.listener(
            move |app, event: &gpui_kit::KeyDownEvent, window, cx| {
                app.num_field_key_in_row(
                    id,
                    event,
                    window,
                    move |app, window, cx| {
                        app.begin_brush_field(id, window, cx);
                    },
                    cx,
                );
            },
        ));
    }
    field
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
