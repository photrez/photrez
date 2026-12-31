use super::*;
use crate::app::cross_doc::InsertPosition;
use gpui_kit::BoxShadow;
use rust_i18n::t;

use gpui_kit::component::scroll::ScrollableElement;
use gpui_kit::{Bounds, Pixels, relative};
use std::cell::Cell;
use std::rc::Rc;

use crate::views::option_bar::controls::tooltip;

/// 22px � one reorder chevron.
const MOVE_BTN: f32 = 22.0;

/// 14px � the glyph inside it.
const MOVE_ICON: f32 = 14.0;

/// 4px between the chevrons and on the strip's trailing edge.
const MOVE_GAP: f32 = 4.0;

/// 24px � the adjustments indicator's box.
const ADJUST_BOX: f32 = 24.0;
/// 14px � the sliders glyph inside it.
const ADJUST_ICON: f32 = 14.0;
/// 4px � the indicator's trailing gap before the lock button.
const ADJUST_GAP: f32 = 4.0;
/// A 1.75 stroke width on the indicator's icon.
const ADJUST_STROKE: f32 = 1.75;

/// 36px tall and at most 220px wide: the compact floating drag pill.
const GHOST_H: f32 = 36.0;
const GHOST_MAX_W: f32 = 220.0;

/// 22px thumbnail inside the pill.
const GHOST_THUMB: f32 = 22.0;
const GHOST_THUMB_RADIUS: f32 = 3.0;
const GHOST_THUMB_ICON: f32 = 13.0;

/// The colour of the 1px rule closing every layer row: [`color::BORDER`],
/// rgb(51,51,51), a 21/255 step over the rgb(30,30,30) panel.
/// Kept as a function so the tier is assertable without a window.
pub(super) fn row_hairline_colour() -> Hsla {
    color::BORDER
}

/// The row's own fill in three branches: full `ROW_ACTIVE` on the active row,
/// the same colour at 70% on a selected row, nothing otherwise. The middle tier
/// is a 5/255 step the pixel gate cannot see, so this build does not paint it.
pub(super) fn row_fill(active: bool, selected: bool) -> Hsla {
    if active {
        color::ROW_ACTIVE
    } else if selected {
        Hsla {
            a: 0.7,
            ..color::ROW_ACTIVE
        }
    } else {
        Hsla {
            a: 0.0,
            ..color::ROW_ACTIVE
        }
    }
}

/// White at 3%: the fill an unselected row takes on hover. Only the third
/// branch asks for it; the step over the panel is 7/255.
pub(super) fn row_hover_fill() -> Hsla {
    Hsla {
        h: 0.0,
        s: 0.0,
        l: 1.0,
        a: 0.03,
    }
}

/// The drag pill's leading tile: the real 22px preview, a "T" for text, or the layers glyph.
fn ghost_tile(
    thumb: Option<std::sync::Arc<gpui_kit::RenderImage>>,
    is_text: bool,
) -> impl IntoElement {
    let mut tile = div()
        .id("layer-drag-ghost-tile")
        .test_support()
        .relative()
        .w(px(GHOST_THUMB))
        .h(px(GHOST_THUMB))
        .flex()
        .items_center()
        .justify_center()
        .flex_shrink_0()
        .overflow_hidden()
        .rounded(px(GHOST_THUMB_RADIUS))
        .border_1()
        .border_color(color::WHITE_10)
        // Black at 50% has no token (`BLACK_40` and `BLACK_55` flank it).
        .bg(Hsla {
            h: 0.0,
            s: 0.0,
            l: 0.0,
            a: 0.5,
        });
    if let Some(image) = thumb {
        tile = tile.child(
            gpui_kit::canvas(
                move |bounds, _window, _cx| bounds,
                move |bounds, _paint_bounds, window, _cx| {
                    let _ = window.paint_image(
                        bounds,
                        bounds,
                        gpui_kit::Corners::default(),
                        image.clone(),
                        0,
                        false,
                    );
                },
            )
            .absolute()
            .inset(px(0.0)),
        );
    } else if is_text {
        tile = tile.child(
            div()
                .text_size(px(11.0))
                .font_weight(FontWeight(700.))
                .text_color(color::ACCENT)
                .child("T"), // i18n-exempt: single-letter type glyph on a text-layer badge
        );
    } else {
        tile = tile.child(
            Icon::default()
                .data(icons::LAYERS)
                .size(px(GHOST_THUMB_ICON))
                .text_color(color::TEXT_DIM),
        );
    }
    tile
}

/// The layer stack: a scrollable column with a 6px reserved gutter, bordered
/// top and bottom. `border_y` is [`color::BORDER`], not [`color::DIVIDER`]:
/// the recorded frame reads `#333333` on both edges (y=164 and y=572).
pub(super) fn layer_list(
    layers: &[LayerRow],
    flags: &[crate::state::LayerFlags],
    selected_layers: &[u64],
    selected: u64,
    thumbs: &[Option<std::sync::Arc<gpui_kit::RenderImage>>],
    state: &Entity<AppState>,
    cx: &Context<crate::app::App>,
) -> gpui_kit::AnyElement {
    if layers.is_empty() {
        // The empty state mirrors the properties panel's no-document branch:
        // 12px from the glyph to the title, 4px to the supporting line.
        return v_flex()
            .key_context("LayersPanel")
            .w_full()
            .flex_1()
            .min_h(px(0.0))
            .overflow_hidden()
            .pr(px(6.0))
            .px(px(24.0))
            .border_y(px(1.0))
            .border_color(color::BORDER)
            .items_center()
            .justify_center()
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_center()
                    .mb(px(12.0))
                    .child(
                        Icon::default()
                            .data(icons::LAYERS)
                            .size(px(24.0))
                            .text_color(color::TEXT_DIM),
                    ),
            )
            .child(
                div()
                    .id("layers-empty-title")
                    .test_support()
                    .text_size(px(13.0))
                    .font_family(ui::FONT_UI)
                    .font_weight(FontWeight(500.))
                    .text_color(color::TEXT)
                    .child(String::from(t!("layers.noLayersYet"))),
            )
            .child(
                div()
                    .id("layers-empty-sub")
                    .test_support()
                    .mt(px(4.0))
                    .text_size(px(12.0))
                    .font_family(ui::FONT_UI)
                    .line_height(relative(1.3))
                    .text_center()
                    .text_color(color::TEXT_DIM)
                    .child(String::from(t!("layers.addAnImage"))),
            )
            .into_any_element();
    }
    let rows_bottom = Rc::new(Cell::new(None::<Pixels>));
    let rows_bottom_for_click = Rc::clone(&rows_bottom);
    v_flex()
        .id("layers-list-scroll")
        .key_context("LayersPanel")
        .w_full()
        .flex_1()
        .min_h(px(0.0))
        .pr(px(6.0))
        // A press below the last row deselects; a press on a row keeps it.
        .on_click(cx.listener(
            move |app: &mut crate::app::App, event: &gpui_kit::ClickEvent, _window, cx| {
                let below_last_row = rows_bottom_for_click
                    .get()
                    .is_none_or(|bottom| event.position().y > bottom);
                if below_last_row {
                    app.deselect_all_layers(cx);
                }
            },
        ))
        .overflow_y_scrollbar()
        .border_y(px(1.0))
        .border_color(color::BORDER)
        .children(layers.iter().enumerate().map(|(index, layer)| {
            let bounds = Rc::new(Cell::new(None::<Bounds<Pixels>>));
            let is_background = flags.get(index).is_some_and(|flag| flag.is_background);
            let next_background = flags.get(index + 1).is_some_and(|flag| flag.is_background);
            layer_row(
                layer,
                RowView {
                    flags: flags.get(index).copied(),
                    active: selected_layers.contains(&layer.id) && layer.id == selected,
                    selected: selected_layers.contains(&layer.id),
                    up_target: (!is_background)
                        .then(|| index.checked_sub(1).map(|up| layers[up].id))
                        .flatten(),
                    down_target: (!is_background && !next_background)
                        .then(|| layers.get(index + 1).map(|down| down.id))
                        .flatten(),
                    thumb: thumbs.get(index).and_then(|thumb| thumb.as_ref()),
                    bounds: Rc::clone(&bounds),
                    rows_bottom: Rc::clone(&rows_bottom),
                },
                state,
                cx,
            )
        }))
        .into_any_element()
}

struct RowView<'a> {
    flags: Option<crate::state::LayerFlags>,
    active: bool,
    selected: bool,
    up_target: Option<u64>,
    down_target: Option<u64>,
    thumb: Option<&'a std::sync::Arc<gpui_kit::RenderImage>>,
    /// The row's window bounds, tracked by an invisible canvas child. The drop
    /// handler reads it to decide between `Above` and `Below`.
    bounds: Rc<Cell<Option<Bounds<Pixels>>>>,
    /// The bottom edge of the last laid-out row, for the empty-area deselect.
    rows_bottom: Rc<Cell<Option<Pixels>>>,
}

/// The inline rename field: a focused row input over the live buffer.
fn rename_field(
    id: u64,
    session: &crate::state::RenameSession,
    bounds: crate::state::BoundsCell,
    focus: Option<gpui_kit::FocusHandle>,
    cx: &Context<crate::app::App>,
) -> impl IntoElement {
    let mut field = div()
        .id(format!("layer-rename-{id}"))
        .test_support()
        .relative()
        .flex_1()
        .min_w(px(0.0))
        .h(px(24.0))
        .flex()
        .items_center()
        .overflow_hidden()
        .px(px(4.0))
        .rounded(px(4.0))
        .border_1()
        .border_color(color::ACCENT)
        .bg(color::FIELD)
        .text_size(px(ROW_TEXT))
        .font_family(ui::FONT_UI)
        .text_color(color::TEXT)
        .on_key_down(
            cx.listener(|app, event: &gpui_kit::KeyDownEvent, _window, cx| {
                cx.stop_propagation();
                app.rename_key(event, cx);
            }),
        )
        .child(crate::text_edit::inline_text_view(
            crate::text_edit::ActiveTextTarget::Rename,
            &session.edit,
            crate::text_edit::InlineTextStyle {
                font_family: ui::FONT_UI,
                font_size: ROW_TEXT,
                font_weight: FontWeight(400.),
                text_color: color::TEXT,
                centered: false,
            },
            cx,
        ))
        .child(
            gpui_kit::canvas(
                move |row_bounds, _window, _cx| bounds.set(Some(row_bounds)),
                |_bounds, _state, _window, _cx| {},
            )
            .absolute()
            .inset_0(),
        );
    if let Some(focus) = focus {
        field = field.track_focus(&focus);
    }
    field
}

/// A 50px row with a 10px child gap and 14px side inset. The ring is an overlay
/// child with its own 1px border, not an inset shadow: the shadow shares its
/// last pixel with the row's bottom rule and loses. The bottom rule is a real
/// border, so content keeps 49px of the 50. The id is the stable
/// `layer-row-<id>` form used by both the drag source and the drop target.
fn layer_row(
    layer: &LayerRow,
    view: RowView<'_>,
    state: &Entity<AppState>,
    cx: &Context<crate::app::App>,
) -> impl IntoElement {
    let RowView {
        flags,
        active,
        selected,
        up_target,
        down_target,
        thumb,
        bounds,
        rows_bottom,
    } = view;
    let id = layer.id;
    let name = layer.name.clone();
    let visible = flags.map(|flags| flags.visible).unwrap_or(true);
    let locked = flags.map(|flags| flags.locked).unwrap_or(false);
    let background = flags.is_some_and(|flags| flags.is_background);
    let has_adjustments = flags.map(|flags| flags.has_adjustments).unwrap_or(false);
    let dragging_source = layer.core_id.is_some()
        && state.read(cx).layer_drag_source.as_deref() == layer.core_id.as_deref();

    let state_for_click = state.clone();
    let on_click = cx.listener(
        move |app: &mut crate::app::App,
              event: &gpui_kit::ClickEvent,
              _,
              cx: &mut Context<crate::app::App>| {
            let modifiers = event.modifiers();
            let toggle = crate::input_policy::secondary(&modifiers, cfg!(target_os = "macos"));
            // Selecting another layer commits an open text session first, so the
            // overlay never edits a layer the panel has stopped highlighting.
            let clicked_core = state_for_click
                .read(cx)
                .layers
                .iter()
                .find(|row| row.id == id)
                .and_then(|row| row.core_id.clone());
            if let Some(core_id) = clicked_core {
                let open_other = state_for_click
                    .read(cx)
                    .text_edit
                    .as_ref()
                    .is_some_and(|session| session.layer_id != core_id);
                if open_other {
                    let _ = app.commit_text_edit(cx);
                }
            }
            app.cancel_layer_backed_color_picker(cx);
            app.clear_brush_anchor();
            state_for_click.update(cx, |s, _| {
                if toggle {
                    if let Some(index) = s.selected_layers.iter().position(|row| *row == id) {
                        s.selected_layers.remove(index);
                        if s.selected_layer == id
                            && let Some(&last) = s.selected_layers.last()
                        {
                            s.selected_layer = last;
                        }
                    } else {
                        s.selected_layers.push(id);
                        s.selected_layer = id;
                    }
                } else if modifiers.shift {
                    let ids: Vec<u64> = s.layers.iter().map(|row| row.id).collect();
                    if let Some(to) = ids.iter().position(|row| *row == id) {
                        let from = ids
                            .iter()
                            .position(|row| *row == s.selected_layer)
                            .unwrap_or(to);
                        let (start, end) = if from <= to { (from, to) } else { (to, from) };
                        s.selected_layers = ids[start..=end].to_vec();
                        s.selected_layer = id;
                    }
                } else {
                    s.selected_layers = vec![id];
                    s.selected_layer = id;
                }
            });
            // Selection changes which row the derived active-layer fields
            // describe, so refresh the projection before the frame reads it.
            app.project_layers_selection_only(cx);
            cx.notify();
        },
    );

    let rename_session = state
        .read(cx)
        .rename_layer
        .clone()
        .filter(|session| layer.core_id.as_deref() == Some(session.layer_id.as_str()));
    let rename_bounds = state.read(cx).bounds.rename_field.clone();
    let rename_focus = state.read(cx).focus.rename_field.clone();
    let rename_core = layer.core_id.clone();
    let name_core = rename_core.clone();

    let name_element: gpui_kit::AnyElement = match rename_session {
        Some(session) => {
            rename_field(id, &session, rename_bounds, rename_focus, cx).into_any_element()
        }
        None => div()
            .id(format!("layer-name-{id}"))
            .test_support()
            .flex_1()
            .min_w(px(0.0))
            .truncate()
            .text_size(px(ROW_TEXT))
            .font_family(ui::FONT_UI)
            .text_color(if locked { color::TEXT_DIM } else { color::TEXT })
            // A double click renames from the name; a single click selects the row.
            .on_click(
                cx.listener(move |app, event: &gpui_kit::ClickEvent, window, cx| {
                    if is_double_click(event) {
                        cx.stop_propagation();
                        if let Some(core_id) = name_core.clone() {
                            app.begin_rename_layer(core_id, window, cx);
                        }
                    }
                }),
            )
            .child(name)
            .into_any_element(),
    };

    let ghost_name = layer.name.clone();
    let ghost_thumb = thumb.cloned();
    let ghost_is_text = flags.is_some_and(|flags| flags.is_text);
    let drag_payload = {
        let app_state = state.read(cx);
        let source_doc_id = app_state.document_id.clone().unwrap_or_default();
        let core_ids = if app_state.selected_layers.contains(&id) {
            app_state
                .layers
                .iter()
                .filter(|row| app_state.selected_layers.contains(&row.id))
                .filter_map(|row| row.core_id.clone())
                .collect()
        } else {
            layer.core_id.clone().into_iter().collect()
        };
        crate::app::cross_doc::LayerDragPayload {
            source_doc_id,
            core_ids,
            row_id: id,
        }
    };
    let on_drag = {
        let state_for_drag = state.clone();
        let drag_source = layer.core_id.clone();
        let ghost_count = drag_payload.core_ids.len().max(1);
        move |_: &crate::app::cross_doc::LayerDragPayload,
              _: Point<gpui_kit::Pixels>,
              _: &mut Window,
              cx: &mut gpui_kit::App| {
            state_for_drag.update(cx, |s, _| {
                s.layer_drag_active = true;
                s.layer_drag_source = drag_source.clone();
            });
            // The ghost is a fixed row-sized chip and does not track the pointer.
            cx.new(|_| LayerDragGhost {
                name: ghost_name.clone(),
                thumb: ghost_thumb.clone(),
                is_text: ghost_is_text,
                count: ghost_count,
            })
        }
    };

    let bounds_for_drop = Rc::clone(&bounds);
    let bounds_for_hint = Rc::clone(&bounds);
    let state_for_hint = state.clone();
    let on_drop = cx.listener(
        move |app,
              payload: &crate::app::cross_doc::LayerDragPayload,
              window,
              cx: &mut Context<crate::app::App>| {
            app.clear_layer_drag_and_hover(cx);
            let position = bounds_for_drop
                .get()
                .map(|row| {
                    let pointer = window.mouse_position().y - row.origin.y;
                    if f32::from(pointer) < f32::from(row.size.height) / 2.0 {
                        crate::app::cross_doc::InsertPosition::Above
                    } else {
                        crate::app::cross_doc::InsertPosition::Below
                    }
                })
                .unwrap_or(crate::app::cross_doc::InsertPosition::Above);
            app.drop_layer_on_row(payload, id, position, window.modifiers().alt, cx);
        },
    );

    // The inner edge in two tiers: accent at 40% on the active row, 20% on a
    // selected one. An overlay ring, not an inset shadow, which loses its last
    // pixel to the bottom rule.
    let accent = |alpha: f32| Hsla {
        h: color::ACCENT.h,
        s: color::ACCENT.s,
        l: color::ACCENT.l,
        a: alpha,
    };
    let ring_alpha = if active {
        Some(0.4)
    } else if selected {
        Some(0.2)
    } else {
        None
    };

    h_flex()
        .id(format!("layer-row-{id}"))
        .test_support()
        .group(format!("layer-row-{id}"))
        .relative()
        .w_full()
        .h(px(ROW_H))
        .flex_shrink_0()
        .items_center()
        .gap(px(ROW_GAP))
        .px(px(PAD_X))
        .border_b_1()
        .border_color(row_hairline_colour())
        .bg(row_fill(active, selected))
        .when(!selected, |el| el.hover(|s| s.bg(row_hover_fill())))
        .when(dragging_source, |el| {
            // The source row dims and announces its state; the ghost carries the content.
            el.opacity(0.35).aria_label("Dragging layer")
        })
        .on_click(on_click)
        .on_mouse_up(
            gpui_kit::MouseButton::Left,
            cx.listener(
                |app: &mut crate::app::App, _: &gpui_kit::MouseUpEvent, _window, cx| {
                    app.clear_layer_drag_and_hover(cx);
                },
            ),
        )
        .on_mouse_up_out(gpui_kit::MouseButton::Left, {
            let weak = cx.weak_entity();
            move |_event, _window, cx| {
                let _ = weak.update(cx, |app, cx| app.clear_layer_drag_and_hover(cx));
            }
        })
        .on_drag(drag_payload, on_drag)
        .on_drop::<crate::app::cross_doc::LayerDragPayload>(on_drop)
        .drag_over::<crate::app::cross_doc::LayerDragPayload>(move |style, payload, window, cx| {
            let above = bounds_for_hint
                .get()
                .map(|row| {
                    f32::from(window.mouse_position().y) - f32::from(row.origin.y)
                        < f32::from(row.size.height) / 2.0
                })
                .unwrap_or(true);
            let shows_line = {
                let app_state = state_for_hint.read(cx);
                let same_document = app_state.document_id.is_none()
                    || app_state.document_id.as_deref() == Some(payload.source_doc_id.as_str());
                if !same_document || payload.core_ids.len() > 1 {
                    None
                } else {
                    let source_index = payload
                        .primary_core_id()
                        .and_then(|core_id| {
                            app_state
                                .layers
                                .iter()
                                .position(|row| row.core_id.as_deref() == Some(core_id))
                        })
                        .or_else(|| {
                            app_state
                                .layers
                                .iter()
                                .position(|row| row.id == payload.row_id)
                        });
                    let target_index = app_state.layers.iter().position(|row| row.id == id);
                    match (source_index, target_index) {
                        (Some(source), Some(target)) => {
                            let source_blocked = app_state
                                .layer_flags
                                .get(source)
                                .is_some_and(|flags| flags.locked || flags.is_background);
                            if source_blocked {
                                None
                            } else {
                                let clamp_above = target + 1 == app_state.layers.len()
                                    && app_state
                                        .layer_flags
                                        .get(target)
                                        .is_some_and(|flags| flags.is_background);
                                let (position, to_index) = crate::app::cross_doc::resolve_row_drop(
                                    source,
                                    target,
                                    if above {
                                        InsertPosition::Above
                                    } else {
                                        InsertPosition::Below
                                    },
                                    clamp_above,
                                    app_state.layers.len(),
                                );
                                (to_index != source)
                                    .then_some(matches!(position, InsertPosition::Above))
                            }
                        }
                        _ => None,
                    }
                }
            };
            let Some(above) = shows_line else {
                return style;
            };
            // One side only: the opposite border drops to zero.
            if above {
                style.border_t_2().border_b_0().border_color(color::ACCENT)
            } else {
                style.border_b_2().border_t_0().border_color(color::ACCENT)
            }
        })
        .when_some(layer.core_id.clone(), |el, core_id| {
            let open_layer_menu = cx.listener(
                move |app,
                      event: &gpui_kit::MouseDownEvent,
                      _window,
                      cx: &mut Context<crate::app::App>| {
                    cx.stop_propagation();
                    let at = (f32::from(event.position.x), f32::from(event.position.y));
                    app.open_layer_context_menu(&core_id, at, cx);
                },
            );
            el.on_mouse_down(gpui_kit::MouseButton::Right, open_layer_menu)
        })
        .when_some(layer.core_id.clone(), |el, core_id| {
            el.child(tooltip(
                state,
                format!("layer-eye-{id}"),
                if visible {
                    String::from(t!("layers.hideLayer"))
                } else {
                    String::from(t!("layers.showLayer"))
                },
                None,
                cx,
                row_icon_button(format!("layer-eye-{id}"))
                    .test_support()
                    .on_click(
                        cx.listener(move |app, _: &gpui_kit::ClickEvent, _window, cx| {
                            cx.stop_propagation();
                            app.toggle_layer_visibility(core_id.clone(), cx);
                        }),
                    )
                    .child(
                        Icon::default()
                            .data(icons::EYE)
                            .size(px(ROW_EYE_ICON))
                            .text_color(color::ICON)
                            .when(!visible, |icon| icon.opacity(0.35)),
                    ),
            ))
        })
        .child({
            let is_text = ghost_is_text;
            let thumb = layer_thumb_with_badge(thumb, is_text, format!("layer-text-badge-{id}"));
            if !is_text {
                thumb.into_any_element()
            } else {
                // A double-click on the text layer's thumbnail also starts a
                // text edit, not just a double-click on its name.
                let thumb_core = rename_core.clone();
                div()
                    .id(format!("layer-text-thumb-{id}"))
                    .test_support()
                    .on_click(
                        cx.listener(move |app, event: &gpui_kit::ClickEvent, window, cx| {
                            if is_double_click(event) {
                                cx.stop_propagation();
                                if let Some(core_id) = thumb_core.clone() {
                                    app.open_layer_row_double_click(core_id, window, cx);
                                }
                            }
                        }),
                    )
                    .child(thumb)
                    .into_any_element()
            }
        })
        .child(name_element)
        .child(
            h_flex()
                .items_center()
                .gap(px(MOVE_GAP))
                .pr(px(MOVE_GAP))
                .opacity(0.0)
                .group_hover(format!("layer-row-{id}"), |style| style.opacity(1.0))
                .child(move_button(
                    id,
                    "up",
                    icons::CHEVRON_UP,
                    "layers.moveLayerUp",
                    up_target,
                    state,
                    cx,
                ))
                .child(move_button(
                    id,
                    "down",
                    icons::CHEVRON_DOWN,
                    "layers.moveLayerDown",
                    down_target,
                    state,
                    cx,
                )),
        )
        .when(has_adjustments, |el| {
            el.child(tooltip(
                state,
                format!("layer-adjustments-{id}"),
                String::from(t!("layers.layerAdjustmentsApplied")),
                None,
                cx,
                div()
                    .id(format!("layer-adjustments-{id}"))
                    .test_support()
                    .w(px(ADJUST_BOX))
                    .h(px(ADJUST_BOX))
                    .mr(px(ADJUST_GAP))
                    .flex()
                    .items_center()
                    .justify_center()
                    .flex_shrink_0()
                    .child(
                        Icon::default()
                            .data(icons::with_stroke(icons::SLIDERS, ADJUST_STROKE))
                            .size(px(ADJUST_ICON))
                            .text_color(color::ACCENT),
                    ),
            ))
        })
        .when_some(layer.core_id.clone(), |el, core_id| {
            let lock_id = core_id.clone();
            el.child(
                row_icon_button(format!("layer-lock-{id}"))
                    .test_support()
                    .on_click(
                        cx.listener(move |app, _: &gpui_kit::ClickEvent, _window, cx| {
                            cx.stop_propagation();
                            if background {
                                // Background layers never toggle their lock; one
                                // only unlocks by being renamed.
                                app.show_toast(
                                    crate::i18n::t("layers.renameToUnlock"),
                                    crate::state::ToastSeverity::Warn,
                                    cx,
                                );
                                return;
                            }
                            app.toggle_layer_locked(lock_id.clone(), cx);
                        }),
                    )
                    .child(
                        Icon::default()
                            .data(if locked || background {
                                icons::LOCK
                            } else {
                                icons::UNLOCK
                            })
                            .size(px(ROW_LOCK_ICON))
                            .text_color(color::ICON),
                    ),
            )
        })
        // The row carries its own bounds so the drop handler can split the
        // pointer between `Above` and `Below` the midline. The canvas paints
        // nothing.
        .child(
            gpui_kit::canvas(
                move |row_bounds, _window, _cx| {
                    bounds.set(Some(row_bounds));
                    rows_bottom.set(Some(row_bounds.origin.y + row_bounds.size.height));
                },
                |_bounds, _state, _window, _cx| {},
            )
            .absolute()
            .inset_0(),
        )
        // The closed ring: a 1px overlay border on the row's padding box, so
        // its bottom edge sits just above the rule instead of losing to it.
        .when_some(ring_alpha, |el, alpha| {
            el.child(
                div()
                    .absolute()
                    .inset_0()
                    .border_1()
                    .border_color(accent(alpha)),
            )
        })
}

/// One reorder chevron, hover-revealed by the row's group. It sits at 20%
/// opacity when the row already sits at that end of the stack.
///
/// A disabled button keeps its paint but gets no handler, as elsewhere in the row.
fn move_button(
    row_id: u64,
    direction: &'static str,
    icon: &'static [u8],
    tooltip_key: &'static str,
    target: Option<u64>,
    state: &Entity<AppState>,
    cx: &Context<crate::app::App>,
) -> impl IntoElement {
    let button = div()
        .id(format!("layer-{direction}-{row_id}"))
        .test_support()
        .w(px(MOVE_BTN))
        .h(px(MOVE_BTN))
        .flex()
        .items_center()
        .justify_center()
        .flex_shrink_0()
        .rounded(px(R3))
        .child(
            Icon::default()
                .data(icon)
                .size(px(MOVE_ICON))
                .text_color(color::ICON),
        );
    let button = match target {
        Some(target) => button
            .hover(|style| style.bg(color::WHITE_10))
            .active(|style| style.bg(ui::PRESS_FILL))
            .on_click(
                cx.listener(move |app, _: &gpui_kit::ClickEvent, _window, cx| {
                    cx.stop_propagation();
                    app.reorder_layer_rows(row_id, target, cx);
                }),
            ),
        None => button.opacity(0.2),
    };
    tooltip(
        state,
        format!("layer-{direction}-{row_id}"),
        String::from(t!(tooltip_key)),
        None,
        cx,
        button,
    )
}

/// 24px � the row's eye and lock buttons.
const ROW_BTN: f32 = 24.0;

/// 16px / 14px � the glyphs inside those buttons.
const ROW_EYE_ICON: f32 = 16.0;
const ROW_LOCK_ICON: f32 = 14.0;

/// The compact drag pill: thumbnail or text badge, truncated name, and optional count badge.
struct LayerDragGhost {
    name: String,
    thumb: Option<std::sync::Arc<gpui_kit::RenderImage>>,
    is_text: bool,
    count: usize,
}

impl Render for LayerDragGhost {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        h_flex()
            .h(px(GHOST_H))
            .max_w(px(GHOST_MAX_W))
            .items_center()
            .gap(px(8.0))
            .px(px(8.0))
            .rounded(px(6.0))
            .border_1()
            .border_color(color::BORDER)
            .bg(color::PANEL)
            .shadow(vec![
                BoxShadow::new(
                    px(0.),
                    px(8.),
                    Hsla {
                        h: 0.0,
                        s: 0.0,
                        l: 0.0,
                        a: 0.45,
                    },
                )
                .blur_radius(px(24.)),
            ])
            .child(ghost_tile(self.thumb.clone(), self.is_text))
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.0))
                    .truncate()
                    .text_size(px(ROW_TEXT))
                    .font_family(ui::FONT_UI)
                    .text_color(color::TEXT)
                    .child(self.name.clone()),
            )
            .when(self.count > 1, |el| {
                el.child(
                    div()
                        .id("layer-drag-ghost-count")
                        .test_support()
                        .px(px(6.0))
                        .h(px(18.0))
                        .flex()
                        .items_center()
                        .justify_center()
                        .flex_shrink_0()
                        .rounded(px(9.0))
                        .bg(color::ACCENT)
                        .text_color(color::TOPBAR)
                        .text_size(px(11.0))
                        .font_weight(FontWeight(600.))
                        .child(self.count.to_string()), // i18n-exempt: numeric layer count badge
                )
            })
    }
}

/// The layer thumbnail's frame: 34x34, 1px border, 3px corners, checker inside.
/// Shared by the layers rows and the properties panel's Selected Layer card.
pub(crate) fn layer_thumb(
    thumb: Option<&std::sync::Arc<gpui_kit::RenderImage>>,
    is_text: bool,
) -> Div {
    layer_thumb_with_badge(thumb, is_text, "layer-text-badge")
}

/// The same frame with a caller-chosen badge id, so panels do not collide.
pub(crate) fn layer_thumb_with_badge(
    thumb: Option<&std::sync::Arc<gpui_kit::RenderImage>>,
    is_text: bool,
    badge_id: impl Into<gpui_kit::ElementId>,
) -> Div {
    // A row without a core layer is the seeded display-only Background, whose
    // document image is the white 800x600 canvas; that is the swatch the
    // capture paints. Anything with pixels keeps the checkerboard frame.
    let mut frame = div()
        .relative()
        .w(px(THUMB))
        .h(px(THUMB))
        .rounded(px(R3))
        .border(px(1.0))
        .border_color(color::DIVIDER)
        .bg(if thumb.is_some() || is_text {
            CHECKER_MEAN
        } else {
            color::WHITE
        })
        .flex_shrink_0();
    if let Some(image) = thumb.cloned() {
        frame = frame.child(
            gpui_kit::canvas(
                move |bounds, _window, _cx| bounds,
                move |bounds, _paint_bounds, window, _cx| {
                    let _ = window.paint_image(
                        bounds,
                        bounds,
                        gpui_kit::Corners::default(),
                        image.clone(),
                        0,
                        false,
                    );
                },
            )
            .absolute()
            .inset(px(1.0)),
        );
    }
    if is_text {
        // A text layer's thumbnail carries a 14px accent "T".
        frame = frame.child(
            div()
                .id(badge_id)
                .test_support()
                .absolute()
                .bottom(px(-3.0))
                .right(px(-3.0))
                .w(px(14.0))
                .h(px(14.0))
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(3.0))
                .bg(color::ACCENT)
                .text_color(color::TOPBAR)
                .text_size(px(9.0))
                .font_weight(gpui_kit::FontWeight(700.0))
                .child("T"), // i18n-exempt: single-letter type glyph on a text-layer badge
        );
    }
    frame
}

fn row_icon_button(id: String) -> gpui_kit::Stateful<Div> {
    div()
        .id(id)
        .w(px(ROW_BTN))
        .h(px(ROW_BTN))
        .flex()
        .items_center()
        .justify_center()
        .flex_shrink_0()
        .rounded(px(3.0))
        .hover(|s| s.bg(color::WHITE_5))
        .active(|s| s.bg(ui::PRESS_FILL))
}

fn is_double_click(event: &gpui_kit::ClickEvent) -> bool {
    match event {
        gpui_kit::ClickEvent::Mouse(click) => click.up.click_count >= 2,
        _ => false,
    }
}
