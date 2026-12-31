use gpui_kit::base::{h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{Div, Entity, MouseButton, TestSupportExt, div, px};

use crate::components::ui;
use crate::i18n::{t, t_args};
use crate::state::{AppState, DialogId, MenuId};
use crate::tokens::{color, title};
use photrez_core::protocol::CanvasTransform;

const MENU_W: f32 = 224.0;

/// Shortcut hints use the host's primary modifier: Command on macOS, Control elsewhere.
pub(crate) fn shortcut_label(label: &str, is_mac: bool) -> String {
    if is_mac {
        label.replace("Ctrl+", "Cmd+")
    } else {
        label.to_owned()
    }
}

/// Measured minimum width for pointer-anchored context menus.
pub const CTX_W: f32 = 210.0;

const MENU_TOP: f32 = 36.0;

const X_FILE: f32 = 58.0;
const X_EDIT: f32 = 99.0;
const X_IMAGE: f32 = 142.0;
const X_LAYER: f32 = 198.0;
const X_VIEW: f32 = 249.0;
const X_WINDOW: f32 = 298.0;
const X_HELP: f32 = 367.0;
const X_SETTINGS: f32 = 415.0;

const SHELL_PY: f32 = 4.0;

const ROW_H: f32 = 28.0;

const ROW_PX: f32 = 12.0;

const RECENT_TEXT: f32 = 11.0;

const SHELL_R: f32 = 6.0;

fn positioned(x: f32, id: &'static str, menu: Div) -> impl IntoElement {
    menu.absolute()
        .id(id)
        .test_support()
        .block_mouse_except_scroll()
        .on_click(|_, _, cx: &mut gpui_kit::App| cx.stop_propagation())
        .on_mouse_down(MouseButton::Left, |_, _, cx: &mut gpui_kit::App| {
            cx.stop_propagation()
        })
        .left(px(x))
        .top(px(MENU_TOP))
}

#[derive(Clone, Copy, Debug)]
pub struct ClipboardAvailability {
    pub has_selection: bool,
    pub has_copyable_selection: bool,
    pub can_copy: bool,
    pub can_cut: bool,
    pub has_clipboard: bool,
}

/// Render the active popup and close it on outside click.
/// Keyboard navigation and focus rings remain unsupported.
pub fn render_open(
    state: &Entity<AppState>,
    menu: MenuId,
    clipboard: ClipboardAvailability,
    can_undo: bool,
    can_redo: bool,
    cx: &gpui_kit::Context<crate::app::App>,
) -> impl IntoElement {
    let measured_x = state.read(cx).bounds.menu_trigger[menu.index()]
        .get()
        .map(|bounds| f32::from(bounds.origin.x));
    let (x, id, popup) = match menu {
        MenuId::File => (X_FILE, "menu-file-popup", file_menu(state, cx)),
        MenuId::Edit => (
            X_EDIT,
            "menu-edit-popup",
            edit_menu(state, clipboard, can_undo, can_redo, cx),
        ),
        MenuId::Image => (X_IMAGE, "menu-image-popup", image_menu(state, cx)),
        MenuId::Layer => (X_LAYER, "menu-layer-popup", layer_menu(state, cx)),
        MenuId::View => (X_VIEW, "menu-view-popup", view_menu(state, cx)),
        MenuId::Window => (X_WINDOW, "menu-window-popup", window_menu(state, cx)),
        MenuId::Help => (X_HELP, "menu-help-popup", help_menu(state, cx)),
        MenuId::Settings => (X_SETTINGS, "menu-settings-popup", settings_menu(state, cx)),
    };
    let x = measured_x.unwrap_or(x);
    let state_for_close = state.clone();
    let close = cx.listener(
        move |_,
              event: &gpui_kit::MouseDownEvent,
              _window,
              cx: &mut gpui_kit::Context<crate::app::App>| {
            // Let title-bar triggers toggle before click-away, or closing here would reopen the menu.
            if event.position.y < gpui_kit::px(title::HEADER_H) {
                return;
            }
            state_for_close.update(cx, |state, _| state.open_menu = None);
            cx.stop_propagation();
            cx.notify();
        },
    );
    div()
        .id("menu-overlay")
        .test_support()
        .absolute()
        .inset(px(0.0))
        .cursor(gpui_kit::CursorStyle::Arrow)
        .on_mouse_down(MouseButton::Left, close)
        .child(positioned(x, id, popup))
}

/// The empty-state label uses full-strength dim text because the 60% variant has only about 2.2:1 contrast.
fn recent_files_row(
    state: &Entity<AppState>,
    cx: &Context<crate::app::App>,
) -> gpui_kit::AnyElement {
    let entries = state.read(cx).recent_files.clone();
    if entries.is_empty() {
        return h_flex()
            .w_full()
            .h(px(ROW_H))
            .items_center()
            .px(px(ROW_PX))
            .child(
                div()
                    .text_size(px(RECENT_TEXT))
                    .font_family(ui::FONT_UI)
                    .text_color(color::TEXT_DIM)
                    .child(t("menus.items.noRecentFiles")),
            )
            .into_any_element();
    }
    let mut column = v_flex();
    for (index, path) in entries.iter().enumerate() {
        let label = std::path::Path::new(path)
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_else(|| path.clone());
        let path = path.clone();
        let state = state.clone();
        column = column.child(ui::menu_row_action(
            &label,
            None,
            format!("recent-file-{index}"),
            cx.listener(
                move |app, _: &gpui_kit::ClickEvent, _window, cx: &mut Context<crate::app::App>| {
                    state.update(cx, |state, _| {
                        state.open_menu = None;
                        state.context_menu = None;
                    });
                    app.open_recent_path(&path, cx);
                },
            ),
        ));
    }
    let state_for_clear = state.clone();
    column = column
        .child(ui::menu_separator())
        .child(ui::menu_row_action(
            &t("menus.items.clearRecent"),
            None,
            "menu-clear-recent",
            cx.listener(
                move |app, _: &gpui_kit::ClickEvent, _window, cx: &mut Context<crate::app::App>| {
                    state_for_clear.update(cx, |state, _| {
                        state.open_menu = None;
                        state.context_menu = None;
                    });
                    app.clear_recent_files(cx);
                },
            ),
        ));
    column.into_any_element()
}

/// The shell edge uses BORDER; internal separators use DIVIDER.
fn menu_shell(entries: Vec<gpui_kit::AnyElement>) -> Div {
    v_flex()
        .w(px(MENU_W))
        .rounded(px(SHELL_R))
        .border_1()
        .border_color(color::BORDER)
        .bg(color::PANEL)
        .py(px(SHELL_PY))
        .overflow_hidden()
        .shadow(ui::shadow_popover())
        .children(entries)
}

pub(crate) fn shell(entries: Vec<gpui_kit::AnyElement>) -> Div {
    v_flex()
        .w(px(CTX_W))
        .rounded(px(SHELL_R))
        .border_1()
        .border_color(color::BORDER)
        .bg(color::PANEL)
        .py(px(SHELL_PY))
        .overflow_hidden()
        .shadow(ui::shadow_popover())
        .children(entries)
}

fn file_menu(state: &Entity<AppState>, cx: &Context<crate::app::App>) -> Div {
    let has_document = state.read(cx).has_document;
    let new_document = command_row(
        state,
        &t("menus.items.newDocument"),
        Some("Ctrl+N"),
        "menu-new-document",
        cx,
        |app, cx| app.open_new_document(cx),
    );
    menu_shell(vec![
        new_document,
        command_row(
            state,
            &t("menus.items.openImage"),
            Some("Ctrl+O"),
            "menu-file-open",
            cx,
            |app, cx| app.open_document_action(&crate::app::OpenDocument, cx),
        ),
        ui::menu_separator().into_any_element(),
        command_row_enabled(
            state,
            &t("menus.items.save"),
            Some("Ctrl+S"),
            "menu-file-save",
            has_document,
            cx,
            |app, cx| app.save_document_action(&crate::app::SaveDocument, cx),
        ),
        command_row_enabled(
            state,
            &t("menus.items.saveAs"),
            Some("Ctrl+Shift+S"),
            "menu-file-save-as",
            has_document,
            cx,
            |app, cx| app.save_document_as_action(&crate::app::SaveDocumentAs, cx),
        ),
        ui::menu_separator().into_any_element(),
        command_row_enabled(
            state,
            &t("menus.items.export"),
            Some("Ctrl+Alt+E"),
            "menu-file-export",
            has_document,
            cx,
            |app, cx| app.export_document_action(&crate::app::ExportDocument, cx),
        ),
        ui::menu_separator().into_any_element(),
        command_row_enabled(
            state,
            &t("menus.items.print"),
            Some("Ctrl+P"),
            "menu-file-print",
            has_document,
            cx,
            |app, cx| app.print_document_action(&crate::app::PrintDocument, cx),
        ),
        ui::menu_separator().into_any_element(),
        recent_files_row(state, cx),
    ])
}

fn command_row(
    state: &Entity<AppState>,
    label: &str,
    shortcut: Option<&str>,
    id: &'static str,
    cx: &Context<crate::app::App>,
    run: impl Fn(&mut crate::app::App, &mut Context<crate::app::App>) + 'static,
) -> gpui_kit::AnyElement {
    command_row_enabled(state, label, shortcut, id, true, cx, run)
}

fn command_row_enabled(
    state: &Entity<AppState>,
    label: &str,
    shortcut: Option<&str>,
    id: &'static str,
    enabled: bool,
    cx: &Context<crate::app::App>,
    run: impl Fn(&mut crate::app::App, &mut Context<crate::app::App>) + 'static,
) -> gpui_kit::AnyElement {
    if !enabled {
        return disabled_command_row(label, shortcut, id, cx);
    }
    command_row_window(state, label, shortcut, id, cx, move |app, _window, cx| {
        run(app, cx)
    })
}

/// A dimmed row that swallows clicks so a disabled command keeps its popup open.
fn disabled_command_row(
    label: &str,
    shortcut: Option<&str>,
    id: &'static str,
    cx: &Context<crate::app::App>,
) -> gpui_kit::AnyElement {
    let shortcut = shortcut.map(|shortcut| shortcut_label(shortcut, cfg!(target_os = "macos")));
    ui::menu_row(label, shortcut.as_deref(), true, None)
        .id(id)
        .test_support()
        .on_click(cx.listener(
            |_, _: &gpui_kit::ClickEvent, _window, cx: &mut Context<crate::app::App>| {
                cx.stop_propagation();
            },
        ))
        .into_any_element()
}

fn command_row_checked(
    state: &Entity<AppState>,
    label: &str,
    shortcut: Option<&str>,
    checked: bool,
    id: &'static str,
    cx: &Context<crate::app::App>,
    run: impl Fn(&mut crate::app::App, &mut Context<crate::app::App>) + 'static,
) -> gpui_kit::AnyElement {
    let click = menu_row_click(state, move |app, _window, cx| run(app, cx), cx);
    let shortcut = shortcut.map(|shortcut| shortcut_label(shortcut, cfg!(target_os = "macos")));
    ui::menu_row_checked(label, shortcut.as_deref(), checked, id, click).into_any_element()
}

fn command_row_window(
    state: &Entity<AppState>,
    label: &str,
    shortcut: Option<&str>,
    id: &'static str,
    cx: &Context<crate::app::App>,
    run: impl Fn(&mut crate::app::App, &mut gpui_kit::Window, &mut Context<crate::app::App>) + 'static,
) -> gpui_kit::AnyElement {
    let click = menu_row_click(state, run, cx);
    let shortcut = shortcut.map(|shortcut| shortcut_label(shortcut, cfg!(target_os = "macos")));
    ui::menu_row(label, shortcut.as_deref(), false, None)
        .id(id)
        .test_support()
        .active(|style| style.bg(ui::MENU_ROW_HOVER_FILL))
        .on_click(click)
        .into_any_element()
}

/// The shared row click: close every popup, then run the row's command.
fn menu_row_click(
    state: &Entity<AppState>,
    run: impl Fn(&mut crate::app::App, &mut gpui_kit::Window, &mut Context<crate::app::App>) + 'static,
    cx: &Context<crate::app::App>,
) -> impl Fn(&gpui_kit::ClickEvent, &mut gpui_kit::Window, &mut gpui_kit::App) + 'static {
    let state = state.clone();
    cx.listener(
        move |app, _: &gpui_kit::ClickEvent, window, cx: &mut Context<crate::app::App>| {
            cx.stop_propagation();
            state.update(cx, |state, _| {
                state.open_menu = None;
                state.context_menu = None;
                state.layer_context_menu = None;
            });
            run(app, window, cx);
        },
    )
}

fn edit_menu(
    state: &Entity<AppState>,
    clipboard: ClipboardAvailability,
    can_undo: bool,
    can_redo: bool,
    cx: &Context<crate::app::App>,
) -> Div {
    use crate::app::{
        CopySelectionAction, CutSelectionAction, DeselectAction, InvertSelectionAction,
        PasteSelectionAction, SelectAllAction,
    };
    let (has_document, can_undo, can_redo) = {
        let current = state.read(cx);
        let (undo_ok, redo_ok) = match current.text_edit.as_ref() {
            Some(session) => (
                !session.undo_stack.is_empty(),
                !session.redo_stack.is_empty(),
            ),
            None => (can_undo, can_redo),
        };
        (current.has_document, undo_ok, redo_ok)
    };
    menu_shell(menu_entries(vec![
        command_row_enabled(
            state,
            &t("menus.items.undo"),
            Some("Ctrl+Z"),
            "menu-edit-undo",
            can_undo,
            cx,
            |app, cx| app.history_shortcut(false, cx),
        ),
        command_row_enabled(
            state,
            &t("menus.items.redo"),
            Some("Ctrl+Shift+Z"),
            "menu-edit-redo",
            can_redo,
            cx,
            |app, cx| app.history_shortcut(true, cx),
        ),
        ui::menu_separator().into_any_element(),
        command_row_enabled(
            state,
            &t("menus.items.cut"),
            Some("Ctrl+X"),
            "menu-edit-cut",
            clipboard.can_cut,
            cx,
            |app, cx| app.cut_selection_action(&CutSelectionAction, cx),
        ),
        command_row_enabled(
            state,
            &t("menus.items.copy"),
            Some("Ctrl+C"),
            "menu-edit-copy",
            clipboard.can_copy,
            cx,
            |app, cx| app.copy_selection_action(&CopySelectionAction, cx),
        ),
        command_row_enabled(
            state,
            &t("menus.items.paste"),
            Some("Ctrl+V"),
            "menu-edit-paste",
            clipboard.has_clipboard,
            cx,
            |app, cx| app.paste_selection_action(&PasteSelectionAction, cx),
        ),
        ui::menu_separator().into_any_element(),
        command_row_enabled(
            state,
            &t("menus.items.selectAll"),
            Some("Ctrl+A"),
            "menu-edit-select-all",
            has_document,
            cx,
            |app, cx| app.select_all_action(&SelectAllAction, cx),
        ),
        command_row_enabled(
            state,
            &t("menus.items.deselect"),
            Some("Ctrl+D"),
            "menu-edit-deselect",
            clipboard.has_selection,
            cx,
            |app, cx| app.deselect_action(&DeselectAction, cx),
        ),
        command_row_enabled(
            state,
            &t("menus.items.invertSelection"),
            Some("Ctrl+Shift+I"),
            "menu-edit-invert",
            has_document,
            cx,
            |app, cx| app.invert_selection_action(&InvertSelectionAction, cx),
        ),
    ]))
}

fn image_menu(state: &Entity<AppState>, cx: &Context<crate::app::App>) -> Div {
    let has_document = state.read(cx).has_document;
    let mut entries = Vec::new();
    for (key, id, op) in [
        (
            "menus.items.rotate90Cw",
            "menu-rotate-90-cw",
            CanvasTransform::Rotate90Cw,
        ),
        (
            "menus.items.rotate90Ccw",
            "menu-rotate-90-ccw",
            CanvasTransform::Rotate90Ccw,
        ),
        (
            "menus.items.rotate180",
            "menu-rotate-180",
            CanvasTransform::Rotate180,
        ),
        (
            "menus.items.flipHorizontal",
            "menu-flip-horizontal",
            CanvasTransform::FlipHorizontal,
        ),
        (
            "menus.items.flipVertical",
            "menu-flip-vertical",
            CanvasTransform::FlipVertical,
        ),
    ] {
        entries.push(command_row_enabled(
            state,
            &t(key),
            None,
            id,
            has_document,
            cx,
            move |app, cx| {
                if let Err(error) = app.transform_canvas(op, cx) {
                    app.set_status_error(Some(format!("Transform: {error}")), cx);
                }
            },
        ));
    }
    entries.push(ui::menu_separator().into_any_element());
    entries.push(if has_document {
        command_row_window(
            state,
            &t("menus.items.resizeCanvas"),
            None,
            "menu-resize-canvas",
            cx,
            |app, window, cx| {
                if let Err(error) = app.begin_resize_canvas(window, cx) {
                    app.set_status_error(Some(format!("Resize: {error}")), cx);
                }
            },
        )
    } else {
        disabled_command_row(
            &t("menus.items.resizeCanvas"),
            None,
            "menu-resize-canvas",
            cx,
        )
    });
    menu_shell(menu_entries(entries))
}

pub(crate) fn can_delete_selected_layers(state: &AppState) -> bool {
    let total_layers = state.layers.len();
    if !state.has_document || total_layers <= 1 || state.selected_layers.is_empty() {
        return false;
    }
    let deletable_count = state
        .layers
        .iter()
        .enumerate()
        .filter(|(index, row)| {
            state.selected_layers.contains(&row.id)
                && !state
                    .layer_flags
                    .get(*index)
                    .is_some_and(|flags| flags.is_background)
        })
        .count();
    deletable_count > 0 && deletable_count < total_layers
}

fn layer_menu(state: &Entity<AppState>, cx: &Context<crate::app::App>) -> Div {
    use crate::app::{DuplicateLayerAction, FlattenDocumentAction, MergeLayerDownAction};
    let (has_document, has_selected, can_delete, can_merge_down, can_flatten) = {
        let current = state.read(cx);
        let has_selected = current.has_document && !current.selected_layers.is_empty();
        let layer_count = current.layers.len();
        let can_delete = can_delete_selected_layers(current);
        let can_merge_down = has_selected
            && (current.selected_layers.len() > 1
                || current
                    .layers
                    .iter()
                    .position(|row| row.id == current.selected_layer)
                    .is_some_and(|index| index + 1 < layer_count));
        let can_flatten = current.has_document && layer_count > 1;
        (
            current.has_document,
            has_selected,
            can_delete,
            can_merge_down,
            can_flatten,
        )
    };
    menu_shell(menu_entries(vec![
        command_row_enabled(
            state,
            &t("menus.items.newLayer"),
            Some("Ctrl+Shift+N"),
            "menu-layer-new",
            has_document,
            cx,
            |app, cx| app.add_empty_layer(cx),
        ),
        command_row_enabled(
            state,
            &t("menus.items.duplicateLayer"),
            Some("Ctrl+J"),
            "menu-layer-duplicate",
            has_selected,
            cx,
            |app, cx| app.duplicate_layer_action(&DuplicateLayerAction, cx),
        ),
        command_row_enabled(
            state,
            &t("menus.items.deleteLayer"),
            None,
            "menu-layer-delete",
            can_delete,
            cx,
            |app, cx| app.delete_selected_layer(cx),
        ),
        command_row_enabled(
            state,
            &t("menus.items.selectAllLayers"),
            Some("Ctrl+Alt+A"),
            "menu-layer-select-all",
            has_document,
            cx,
            |app, cx| app.select_all_layers(cx),
        ),
        ui::menu_separator().into_any_element(),
        command_row_enabled(
            state,
            &t("menus.items.mergeDown"),
            Some("Ctrl+E"),
            "menu-layer-merge",
            can_merge_down,
            cx,
            |app, cx| app.merge_layer_down_action(&MergeLayerDownAction, cx),
        ),
        command_row_enabled(
            state,
            &t("menus.items.stampVisible"),
            Some("Ctrl+Shift+Alt+E"),
            "menu-layer-stamp",
            has_document,
            cx,
            |app, cx| app.stamp_visible_action(&crate::app::StampVisibleAction, cx),
        ),
        ui::menu_separator().into_any_element(),
        command_row_enabled(
            state,
            &t("menus.items.rasterizeLayer"),
            None,
            "menu-layer-rasterize",
            selected_parametric_unlocked(state.read(cx)),
            cx,
            |app, cx| {
                let result = app.rasterize_selected_layer(cx);
                app.report_layer_op_for_view(result, cx);
            },
        ),
        command_row_enabled(
            state,
            &t("menus.items.flattenImage"),
            Some("Ctrl+Shift+E"),
            "menu-layer-flatten",
            can_flatten,
            cx,
            |app, cx| app.flatten_document_action(&FlattenDocumentAction, cx),
        ),
    ]))
}

/// A selected Text or Shape layer that is unlocked can be rasterized.
fn selected_parametric_unlocked(state: &AppState) -> bool {
    if state.selected_layers.is_empty() {
        return false;
    }
    if !matches!(state.selected_layer_type.as_deref(), Some("text" | "shape")) {
        return false;
    }
    !state
        .layers
        .iter()
        .position(|row| row.id == state.selected_layer)
        .and_then(|index| state.layer_flags.get(index))
        .is_some_and(|flags| flags.locked)
}

fn view_menu(state: &Entity<AppState>, cx: &Context<crate::app::App>) -> Div {
    use crate::app::{
        ActualSizeAction, FitToScreenAction, ZoomInAction, ZoomOutAction, ZoomToSelectionAction,
    };
    let (snap_enabled, snap_to_layers, snap_to_canvas, dock_open, stacked) = {
        let current = state.read(cx);
        (
            current.snap_enabled,
            current.snap_to_layers,
            current.snap_to_canvas,
            current.dock_open,
            current.right_dock_layout == crate::state::RightDockLayout::Stacked,
        )
    };
    let side_panels_label = if dock_open {
        t("menus.items.hideSidePanels")
    } else {
        t("menus.items.showSidePanels")
    };
    let dock_label = if stacked {
        t("menus.items.useSideBySideSideDock")
    } else {
        t("menus.items.useStackedSideDock")
    };
    let has_document = state.read(cx).has_document;
    menu_shell(menu_entries(vec![
        command_row_enabled(
            state,
            &t("menus.items.zoomIn"),
            Some("Ctrl++"),
            "menu-view-zoom-in",
            has_document,
            cx,
            |app, cx| app.zoom_in_action(&ZoomInAction, cx),
        ),
        command_row_enabled(
            state,
            &t("menus.items.zoomOut"),
            Some("Ctrl+-"),
            "menu-view-zoom-out",
            has_document,
            cx,
            |app, cx| app.zoom_out_action(&ZoomOutAction, cx),
        ),
        command_row_enabled(
            state,
            &t("menus.items.actualSize"),
            Some("Ctrl+1"),
            "menu-view-actual",
            has_document,
            cx,
            |app, cx| app.actual_size_action(&ActualSizeAction, cx),
        ),
        command_row_enabled(
            state,
            &t("menus.items.fitCanvas"),
            Some("Ctrl+0"),
            "menu-view-fit",
            has_document,
            cx,
            |app, cx| app.fit_to_screen_action(&FitToScreenAction, cx),
        ),
        command_row_enabled(
            state,
            &t("menus.items.zoomToSelection"),
            Some("Ctrl+Alt+0"),
            "menu-view-zoom-selection",
            has_document,
            cx,
            |app, cx| app.zoom_to_selection_action(&ZoomToSelectionAction, cx),
        ),
        ui::menu_separator().into_any_element(),
        command_row_checked(
            state,
            &t("menus.items.snap"),
            Some("Shift+Ctrl+;"),
            snap_enabled,
            "menu-view-snap",
            cx,
            |app, cx| app.toggle_snap(cx),
        ),
        command_row_checked(
            state,
            &t("menus.items.snapToLayers"),
            None,
            snap_to_layers,
            "menu-view-snap-layers",
            cx,
            |app, cx| app.toggle_snap_to_layers(cx),
        ),
        command_row_checked(
            state,
            &t("menus.items.snapToCanvas"),
            None,
            snap_to_canvas,
            "menu-view-snap-canvas",
            cx,
            |app, cx| app.toggle_snap_to_canvas(cx),
        ),
        ui::menu_separator().into_any_element(),
        command_row(
            state,
            &side_panels_label,
            Some("Ctrl+Shift+P"),
            "menu-view-side-panels",
            cx,
            |app, cx| {
                app.toggle_side_panels_action(&crate::app::ToggleSidePanelsAction, cx);
            },
        ),
        command_row(
            state,
            &dock_label,
            None,
            "menu-view-dock-layout",
            cx,
            |app, cx| app.toggle_dock_layout(cx),
        ),
    ]))
}

fn window_menu(state: &Entity<AppState>, cx: &Context<crate::app::App>) -> Div {
    menu_shell(menu_entries(vec![
        command_row_window(
            state,
            &t("menus.items.minimize"),
            None,
            "menu-window-minimize",
            cx,
            |_app, window, _cx| window.minimize_window(),
        ),
        command_row_window(
            state,
            &t("menus.items.maximize"),
            None,
            "menu-window-maximize",
            cx,
            |_app, window, _cx| window.zoom_window(),
        ),
        ui::menu_separator().into_any_element(),
        command_row_window(
            state,
            &t("menus.items.closeWindow"),
            Some("Alt+F4"),
            "menu-window-close",
            cx,
            |app, window, cx| app.close_window_from_title_bar(window, cx),
        ),
    ]))
}

fn help_menu(state: &Entity<AppState>, cx: &Context<crate::app::App>) -> Div {
    menu_shell(vec![dialog_row(
        &t("menus.items.about"),
        None,
        "menu-about",
        DialogId::About,
        state,
        cx,
    )])
}

fn settings_menu(state: &Entity<AppState>, cx: &Context<crate::app::App>) -> Div {
    menu_shell(vec![dialog_row(
        &t("menus.items.preferences"),
        None,
        "menu-preferences",
        DialogId::Settings,
        state,
        cx,
    )])
}

fn menu_entries(entries: Vec<impl IntoElement>) -> Vec<gpui_kit::AnyElement> {
    entries
        .into_iter()
        .map(|entry| entry.into_any_element())
        .collect()
}

fn dialog_row(
    label: &str,
    shortcut: Option<&str>,
    id: &'static str,
    dialog: DialogId,
    state: &Entity<AppState>,
    cx: &Context<crate::app::App>,
) -> gpui_kit::AnyElement {
    let state = state.clone();
    let listener = cx.listener(move |app, _, window, cx: &mut Context<crate::app::App>| {
        state.update(cx, |state, _| {
            state.open_menu = None;
            state.open_dialog(dialog);
        });
        // The dialog chrome owns Escape; focus it as `DesktopDialog`'s
        // managed focus does on mount.
        window.focus(&app.dialog_focus, cx);
        cx.notify();
    });
    ui::menu_row_action(label, shortcut, id, listener).into_any_element()
}

pub(crate) const CANVAS_MENU_H: f32 = 308.0;
pub(crate) const LAYER_MENU_SINGLE_H: f32 = 457.0;
pub(crate) const LAYER_MENU_MULTI_H: f32 = 401.0;

/// Shift the popup left or up when it would cross a window edge.
pub(crate) fn clamp_popup(x: f32, y: f32, w: f32, h: f32, vw: f32, vh: f32) -> (f32, f32) {
    let x = if x + w > vw {
        (vw - w).max(0.0)
    } else {
        x.max(0.0)
    };
    let y = if y + h > vh {
        (vh - h).max(0.0)
    } else {
        y.max(0.0)
    };
    (x, y)
}

pub fn render_context(
    state: &Entity<AppState>,
    position: (f32, f32),
    clipboard: ClipboardAvailability,
    cx: &Context<crate::app::App>,
) -> impl IntoElement {
    use crate::app::{ActualSizeAction, FitToScreenAction, ZoomToSelectionAction};
    use crate::app::{
        CopySelectionAction, CutSelectionAction, DeselectAction, InvertSelectionAction,
        PasteSelectionAction, SelectAllAction,
    };
    let close_state = state.clone();
    let popup = shell(menu_entries(vec![
        command_row_enabled(
            state,
            &t("menus.items.cut"),
            Some("Ctrl+X"),
            "ctx-cut",
            clipboard.can_cut,
            cx,
            |app, cx| app.cut_selection_action(&CutSelectionAction, cx),
        ),
        command_row_enabled(
            state,
            &t("menus.items.copy"),
            Some("Ctrl+C"),
            "ctx-copy",
            clipboard.can_copy,
            cx,
            |app, cx| app.copy_selection_action(&CopySelectionAction, cx),
        ),
        command_row_enabled(
            state,
            &t("menus.items.paste"),
            Some("Ctrl+V"),
            "ctx-paste",
            clipboard.has_clipboard,
            cx,
            |app, cx| app.paste_selection_action(&PasteSelectionAction, cx),
        ),
        ui::menu_separator().into_any_element(),
        command_row(
            state,
            &t("menus.items.selectAll"),
            Some("Ctrl+A"),
            "ctx-select-all",
            cx,
            |app, cx| app.select_all_action(&SelectAllAction, cx),
        ),
        command_row_enabled(
            state,
            &t("menus.items.deselect"),
            Some("Ctrl+D"),
            "ctx-deselect",
            clipboard.has_selection,
            cx,
            |app, cx| app.deselect_action(&DeselectAction, cx),
        ),
        command_row(
            state,
            &t("menus.items.invertSelection"),
            Some("Ctrl+Shift+I"),
            "ctx-invert",
            cx,
            |app, cx| app.invert_selection_action(&InvertSelectionAction, cx),
        ),
        ui::menu_separator().into_any_element(),
        command_row(
            state,
            &t("menus.items.actualSize"),
            Some("Ctrl+1"),
            "ctx-actual-size",
            cx,
            |app, cx| app.actual_size_action(&ActualSizeAction, cx),
        ),
        command_row(
            state,
            &t("menus.items.fitCanvas"),
            Some("Ctrl+0"),
            "ctx-fit-canvas",
            cx,
            |app, cx| app.fit_to_screen_action(&FitToScreenAction, cx),
        ),
        command_row_enabled(
            state,
            &t("menus.items.zoomToSelection"),
            Some("Ctrl+Alt+0"),
            "ctx-zoom-selection",
            clipboard.has_selection,
            cx,
            |app, cx| app.zoom_to_selection_action(&ZoomToSelectionAction, cx),
        ),
    ]))
    .absolute()
    .left(px(position.0))
    .top(px(position.1))
    .id("canvas-context-popup")
    .test_support()
    .block_mouse_except_scroll()
    .on_click(|_, _, cx: &mut gpui_kit::App| cx.stop_propagation());
    div()
        .id("context-menu-overlay")
        .test_support()
        .absolute()
        .inset(px(0.0))
        .occlude()
        .cursor(gpui_kit::CursorStyle::Arrow)
        .on_click(
            cx.listener(move |app, _: &gpui_kit::ClickEvent, _window, cx| {
                cx.stop_propagation();
                close_state.update(cx, |state, _| state.context_menu = None);
                app.close_context_menu(cx);
            }),
        )
        .child(popup)
}

pub fn render_layer_context(
    state: &Entity<AppState>,
    position: (f32, f32),
    core_id: String,
    has_clipboard: bool,
    cx: &Context<crate::app::App>,
) -> impl IntoElement {
    use crate::app::PasteSelectionAction;

    let (layers, flags, selected) = {
        let s = state.read(cx);
        (
            s.layers.clone(),
            s.layer_flags.clone(),
            s.selected_layers.clone(),
        )
    };
    let multi = selected.len() > 1;
    let index = layers
        .iter()
        .position(|row| row.core_id.as_deref() == Some(core_id.as_str()));
    let clicked_flags = index
        .map(|i| flags[i])
        .unwrap_or_else(|| crate::state::LayerFlags {
            visible: true,
            locked: true,
            has_adjustments: false,
            lock_transparency: false,
            lock_position: false,
            lock_rotation: false,
            is_background: true,
            is_text: false,
        });
    let background = clicked_flags.is_background;
    let locked = clicked_flags.locked;
    let visible = clicked_flags.visible;
    let too_few = layers.len() <= 1;
    let next_background = index
        .filter(|i| i + 1 < layers.len())
        .map(|i| flags[i + 1].is_background)
        .unwrap_or(false);
    let entries: Vec<gpui_kit::AnyElement> = {
        let mut rows: Vec<gpui_kit::AnyElement> = Vec::new();
        rows.push(command_row(
            state,
            &t("layers.newLayer"),
            Some("Ctrl+Shift+N"),
            "ctx-layer-new",
            cx,
            |app, cx| app.add_empty_layer(cx),
        ));
        let duplicate_label = if multi {
            let count = selected.len().to_string();
            t_args("layers.duplicateCount", &[("count", count.as_str())])
        } else {
            t("menus.items.duplicateLayer")
        };
        rows.push(command_row(
            state,
            &duplicate_label,
            Some("Ctrl+J"),
            "ctx-layer-duplicate",
            cx,
            |app, cx| {
                let result = app.duplicate_selected_layer(cx);
                app.report_layer_op_for_view(result, cx);
            },
        ));
        rows.push(command_row_enabled(
            state,
            &t("menus.items.copy"),
            Some("Ctrl+C"),
            "ctx-layer-copy",
            !selected.is_empty(),
            cx,
            |app, cx| app.copy_selected_layers_action(cx),
        ));
        rows.push(command_row_enabled(
            state,
            &t("menus.items.paste"),
            Some("Ctrl+V"),
            "ctx-layer-paste",
            has_clipboard,
            cx,
            |app, cx| app.paste_selection_action(&PasteSelectionAction, cx),
        ));
        if !multi {
            let rename_id = core_id.clone();
            let rename_label = t("layers.renameLayer");
            rows.push(if locked {
                disabled_command_row(&rename_label, None, "ctx-layer-rename", cx)
            } else {
                command_row_window(
                    state,
                    &rename_label,
                    None,
                    "ctx-layer-rename",
                    cx,
                    move |app, window, cx| app.begin_rename_layer(rename_id.clone(), window, cx),
                )
            });
        }
        if !multi {
            rows.push(command_row_enabled(
                state,
                &t("menus.items.rasterizeLayer"),
                None,
                "ctx-layer-rasterize",
                !locked
                    && matches!(
                        state.read(cx).selected_layer_type.as_deref(),
                        Some("text" | "shape")
                    ),
                cx,
                |app, cx| {
                    let result = app.rasterize_selected_layer(cx);
                    app.report_layer_op_for_view(result, cx);
                },
            ));
        }
        rows.push(ui::menu_separator().into_any_element());
        let visibility_label = if visible {
            t("layers.hideLayer")
        } else {
            t("layers.showLayer")
        };
        rows.push(command_row(
            state,
            &visibility_label,
            None,
            "ctx-layer-toggle-visibility",
            cx,
            {
                let core_id = core_id.clone();
                move |app, cx| app.toggle_layer_visibility(core_id.clone(), cx)
            },
        ));
        let lock_label = if locked {
            t("layers.unlockLayer")
        } else {
            t("layers.lockLayer")
        };
        rows.push(command_row_enabled(
            state,
            &lock_label,
            None,
            "ctx-layer-toggle-lock",
            !background,
            cx,
            {
                let core_id = core_id.clone();
                move |app, cx| app.toggle_layer_locked(core_id.clone(), cx)
            },
        ));
        rows.push(ui::menu_separator().into_any_element());
        if !multi {
            rows.push(command_row_enabled(
                state,
                &t("layers.moveLayerUp"),
                None,
                "ctx-layer-move-up",
                index.is_some_and(|i| i > 0 && !background),
                cx,
                {
                    let core_id = core_id.clone();
                    move |app, cx| app.move_layer(&core_id, true, cx)
                },
            ));
            rows.push(command_row_enabled(
                state,
                &t("layers.moveLayerDown"),
                None,
                "ctx-layer-move-down",
                index.is_some_and(|i| i < layers.len().saturating_sub(1) && !next_background),
                cx,
                {
                    let core_id = core_id.clone();
                    move |app, cx| app.move_layer(&core_id, false, cx)
                },
            ));
            rows.push(command_row_enabled(
                state,
                &t("menus.items.mergeDown"),
                Some("Ctrl+E"),
                "ctx-layer-merge-down",
                index.is_some_and(|i| i < layers.len().saturating_sub(1)),
                cx,
                |app, cx| {
                    let result = app.merge_selected_layer_down(cx);
                    app.report_layer_op_for_view(result, cx);
                },
            ));
        } else {
            let count = selected.len().to_string();
            let merge_label = t_args("layers.mergeCount", &[("count", count.as_str())]);
            rows.push(command_row(
                state,
                &merge_label,
                Some("Ctrl+E"),
                "ctx-layer-merge-selected",
                cx,
                |app, cx| {
                    let result = app.merge_selected_layers(cx);
                    app.report_layer_op_for_view(result, cx);
                },
            ));
        }
        rows.push(command_row_enabled(
            state,
            &t("menus.items.flattenImage"),
            Some("Ctrl+Shift+E"),
            "ctx-layer-flatten",
            !too_few,
            cx,
            |app, cx| {
                let result = app.flatten_document(cx);
                app.report_layer_op_for_view(result, cx);
            },
        ));
        if !multi {
            rows.push(command_row_enabled(
                state,
                &t("layers.applyAdjustment"),
                None,
                "ctx-layer-apply-adjustment",
                clicked_flags.has_adjustments && !clicked_flags.locked,
                cx,
                |app, cx| app.apply_basic_adjustment_for_view(cx),
            ));
        }
        rows.push(ui::menu_separator().into_any_element());
        let can_delete_ctx = can_delete_selected_layers(state.read(cx));
        if multi {
            let count = selected.len().to_string();
            let delete_label = t_args("layers.deleteCount", &[("count", count.as_str())]);
            rows.push(command_row_enabled(
                state,
                &delete_label,
                Some("Delete"),
                "ctx-layer-delete",
                can_delete_ctx,
                cx,
                |app, cx| {
                    app.delete_selected_layer(cx);
                },
            ));
        } else {
            rows.push(command_row_enabled(
                state,
                &t("layers.deleteLayer"),
                Some("Delete"),
                "ctx-layer-delete",
                can_delete_ctx,
                cx,
                |app, cx| {
                    app.delete_selected_layer(cx);
                },
            ));
        }
        rows
    };
    let close_state = state.clone();
    let popup = shell(menu_entries(entries))
        .absolute()
        .left(px(position.0))
        .top(px(position.1))
        .id("layer-context-popup")
        .test_support()
        .block_mouse_except_scroll()
        .on_click(|_, _, cx: &mut gpui_kit::App| cx.stop_propagation());
    div()
        .id("layer-context-menu-overlay")
        .test_support()
        .absolute()
        .inset(px(0.0))
        .occlude()
        .cursor(gpui_kit::CursorStyle::Arrow)
        .on_click(
            cx.listener(move |app, _: &gpui_kit::ClickEvent, _window, cx| {
                cx.stop_propagation();
                close_state.update(cx, |state, _| state.layer_context_menu = None);
                app.close_layer_context_menu(cx);
            }),
        )
        .child(popup)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shortcut_labels_follow_the_host_primary_modifier() {
        assert_eq!(shortcut_label("Ctrl+Shift+N", true), "Cmd+Shift+N");
        assert_eq!(shortcut_label("Shift+Ctrl+;", true), "Shift+Cmd+;");
        assert_eq!(shortcut_label("Ctrl+Shift+N", false), "Ctrl+Shift+N");
        assert_eq!(shortcut_label("Shift+Ctrl+;", false), "Shift+Ctrl+;");
    }

    #[test]
    fn trigger_origins_match_manifest() {
        assert_eq!(X_FILE, 58.0);
        assert_eq!(X_EDIT, 99.0);
        assert_eq!(X_IMAGE, 142.0);
        assert_eq!(X_LAYER, 198.0);
        assert_eq!(X_VIEW, 249.0);
        assert_eq!(X_WINDOW, 298.0);
        assert_eq!(X_HELP, 367.0);
        assert_eq!(X_SETTINGS, 415.0);
    }

    #[test]
    fn file_menu_height_is_242px() {
        let sep_my = 4.0; // 4px margins; `ui::menu_separator` owns the real value
        let computed = SHELL_PY + 6.0 * ROW_H + 4.0 * (2.0 * sep_my + 1.0) + ROW_H + SHELL_PY + 2.0;
        assert_eq!(computed, 242.0);
    }

    #[test]
    fn clamp_popup_keeps_menu_inside_window() {
        assert_eq!(
            clamp_popup(40.0, 60.0, 210.0, 300.0, 1366.0, 816.0),
            (40.0, 60.0)
        );
        assert_eq!(
            clamp_popup(1255.0, 180.0, 210.0, 401.0, 1366.0, 816.0),
            (1156.0, 180.0)
        );
        assert_eq!(
            clamp_popup(40.0, 700.0, 210.0, 401.0, 1366.0, 816.0),
            (40.0, 415.0)
        );
        assert_eq!(
            clamp_popup(-20.0, -30.0, 210.0, 401.0, 1366.0, 816.0),
            (0.0, 0.0)
        );
    }
}
