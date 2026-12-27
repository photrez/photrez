use super::*;

const BOUNDED_RASTER: &[u8] = include_bytes!("../../tests/fixtures/bounded-raster.ptz");
const EXPECTED_CANONICAL_RGBA: &[u8] = include_bytes!("../../tests/fixtures/bounded-raster.rgba");

pub(super) use crate::test_support::ScratchDirectory as TestDirectory;

#[test]
fn startup_preparation_loads_bounded_fixture_into_canvas() {
    let directory = TestDirectory::new();
    let fixture_path = directory.path().join("bounded-raster.ptz");
    std::fs::write(&fixture_path, BOUNDED_RASTER).expect("fixture is copied to temp path");
    let file_io = LocalFileIo::new(directory.path(), directory.path().join("approvals.json"))
        .expect("local file boundary opens");

    let (prepared, canvas) = App::prepare_startup_document(&fixture_path, &file_io)
        .expect("production startup preparation accepts fixture");
    let loaded = services::document::load_document_candidate(&file_io, &fixture_path)
        .expect("production loader accepts approved fixture");

    assert_eq!(prepared.document_id(), "bounded-raster-doc");
    assert_eq!(loaded.document_id(), prepared.document_id());
    assert_eq!((prepared.display_width, prepared.display_height), (2, 1));
    let (width, height, rgba) = loaded.canonical_rgba();
    assert_eq!((width, height), (2, 1));
    assert_eq!(rgba.len(), EXPECTED_CANONICAL_RGBA.len());
    assert_eq!(rgba, EXPECTED_CANONICAL_RGBA);
    assert_eq!(canvas.tile_count(), 1);
}

#[gpui_kit::test]
fn open_argument_composes_local_approval_loader_and_canvas(cx: &mut gpui_kit::TestAppContext) {
    use gpui_kit::base::Root;
    use gpui_kit::{AppContext, Bounds, Point, WindowBounds, WindowOptions, px, size};
    use std::ffi::OsString;

    let directory = TestDirectory::new();
    let initial_path = directory.path().join("initial.ptz");
    let rejected_path = directory.path().join("rejected.ptz");
    let later_path = directory.path().join("later.ptz");
    std::fs::write(&initial_path, BOUNDED_RASTER).expect("initial fixture is copied");
    std::fs::write(&rejected_path, b"not a PTZ archive").expect("invalid candidate is written");
    std::fs::write(&later_path, BOUNDED_RASTER).expect("later fixture is copied");

    let settings = FileSettings::at(directory.path().join("settings.json"));
    let approvals_path = settings.trusted_paths_path();
    let startup_args = crate::parse_startup_args([
        OsString::from("--open"),
        initial_path.as_os_str().to_owned(),
    ]);
    let open_path = startup_args
        .open_paths
        .into_iter()
        .next()
        .expect("--open path is parsed");
    assert!(
        services::settings::user_cache_root().is_some(),
        "the app host provides its normal cache root"
    );

    cx.update(|cx| {
        crate::init_gpui_host(cx, None);
        // A repeating animation must not keep the test harness awake.
        cx.set_reduce_motion(true);
        crate::views::title_bar::init(&cx.svg_renderer());
        load_fonts(cx);
    });

    let settings_for_app = settings.clone();
    let (window, content) = cx.update(|cx| {
        let bounds = Bounds {
            origin: Point::default(),
            size: size(px(1366.), px(820.)),
        };
        let (window, content) = gpui_kit::open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                ..Default::default()
            },
            cx,
            move |window, cx| {
                cx.new(|cx| App::new(window, Some(settings_for_app), Some(open_path), cx))
            },
        )
        .expect("open test window");
        (window.downcast::<Root>().expect("base root"), content)
    });

    let approved = |path: &Path| {
        let paths: Vec<String> = serde_json::from_slice(
            &std::fs::read(&approvals_path).expect("local approvals persist"),
        )
        .expect("local approvals are JSON");
        let canonical = std::fs::canonicalize(path).expect("approved fixture is canonical");
        assert!(paths.contains(&canonical.to_string_lossy().into_owned()));
    };

    cx.update_window(window.into(), |_, _window, cx| {
        content.update(cx, |app, cx| {
            let active = app
                .active_document
                .as_ref()
                .expect("startup document is active");
            assert_eq!(active.doc_id, "bounded-raster-doc");
            assert_eq!(active.canvas.tile_count(), 1);
            approved(&initial_path);

            let error = app
                .open_startup_path(&rejected_path, cx)
                .expect_err("malformed candidate is rejected");
            assert!(error.starts_with("document load failed:"));
            let active = app
                .active_document
                .as_ref()
                .expect("failed open preserves active");
            assert_eq!(active.doc_id, "bounded-raster-doc");
            assert_eq!(active.canvas.tile_count(), 1);

            app.open_startup_path(&later_path, cx)
                .expect("later valid fixture opens");
            let active = app
                .active_document
                .as_ref()
                .expect("later document is active");
            assert_eq!(active.doc_id, "bounded-raster-doc");
            assert_eq!(active.canvas.tile_count(), 1);
            approved(&later_path);
        });
    })
    .expect("test window remains open");
}

#[gpui_kit::test]
fn startup_positional_opens_project_and_raster_with_source_and_recents(
    cx: &mut gpui_kit::TestAppContext,
) {
    use gpui_kit::base::Root;
    use gpui_kit::{AppContext, Bounds, Point, WindowBounds, WindowOptions, px, size};
    use std::ffi::OsString;

    const SAMPLE_PNG: &[u8] = include_bytes!("../../assets/icons/128x128.png");

    let directory = TestDirectory::new();
    let project_path = directory.path().join("project.ptz");
    let raster_path = directory.path().join("sample.png");
    std::fs::write(&project_path, BOUNDED_RASTER).expect("project fixture written");
    std::fs::write(&raster_path, SAMPLE_PNG).expect("png fixture written");

    let startup_args = crate::parse_startup_args([
        project_path.as_os_str().to_owned(),
        OsString::from("--unknown"),
        raster_path.as_os_str().to_owned(),
    ]);
    assert_eq!(
        startup_args.open_paths,
        vec![project_path.clone(), raster_path.clone()]
    );

    let settings = FileSettings::at(directory.path().join("settings.json"));
    let file_io: Arc<dyn FileIo> = Arc::new(
        LocalFileIo::new(directory.path(), settings.trusted_paths_path())
            .expect("local file boundary opens"),
    );

    cx.update(|cx| {
        crate::init_gpui_host(cx, None);
        cx.set_reduce_motion(true);
        crate::views::title_bar::init(&cx.svg_renderer());
        load_fonts(cx);
    });

    let open_paths = startup_args.open_paths;
    let (window, content) = cx.update(|cx| {
        let bounds = Bounds {
            origin: Point::default(),
            size: size(px(1366.), px(820.)),
        };
        let (window, content) = gpui_kit::open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                ..Default::default()
            },
            cx,
            move |window, cx| {
                cx.new(|cx| {
                    App::new_with_paths_and_file_io(window, Some(settings), open_paths, file_io, cx)
                })
            },
        )
        .expect("open test window");
        (window.downcast::<Root>().expect("base root"), content)
    });

    cx.update_window(window.into(), |_, _window, cx| {
        content.update(cx, |app, _cx| {
            assert_eq!(app.document_tabs.len(), 2, "both .ptz and .png must open");
            let active_id = app
                .active_document
                .as_ref()
                .expect("last opened raster is active")
                .doc_id
                .clone();
            assert_eq!(
                app.sessions
                    .get(&active_id)
                    .and_then(|session| session.source_path()),
                Some(raster_path.as_path()),
                "saveable raster import must retain source_path"
            );
            assert!(
                app.recent_files.iter().any(|entry| entry == &raster_path),
                "startup raster open must record recent file"
            );
        });
    })
    .expect("test window remains open");
}

/// Advance the fake clock past the tooltip delay, run the pending notify
/// task, then run `body` in a fresh window frame.
///
/// The settle must happen outside an `update_window` borrow: the promotion
/// task re-enters the app, and the harness's window closure holds the app
/// borrow for its whole body.
pub(super) fn settle_tooltip<R>(
    cx: &mut gpui_kit::TestAppContext,
    window: gpui_kit::WindowHandle<gpui_kit::base::Root>,
    body: impl FnOnce(&mut gpui_kit::Window, &mut gpui_kit::App) -> R,
) -> R {
    cx.background_executor
        .advance_clock(crate::app::TOOLTIP_DELAY + std::time::Duration::from_millis(150));
    cx.run_until_parked();
    cx.update_window(window.into(), |_, window, cx| body(window, cx))
        .expect("test window remains open")
}

/// Mount the production root in a deterministic 1366x820 test window.
fn mount_app(
    cx: &mut gpui_kit::TestAppContext,
    open_path: Option<PathBuf>,
    file_io: Option<Arc<dyn FileIo>>,
) -> (gpui_kit::WindowHandle<gpui_kit::base::Root>, Entity<App>) {
    mount_app_sized(cx, open_path, file_io, 1366.0)
}

/// Dispatch one platform event and paint the frame it produces.
fn dispatch(window: &mut gpui_kit::Window, event: gpui_kit::PlatformInput, cx: &mut gpui_kit::App) {
    use gpui_kit::test::TestWindowExt as _;

    let _ = window.dispatch_event(event, cx);
    window.render_frame(cx);
}

/// Mount the production root at an explicit window width.
fn mount_app_sized(
    cx: &mut gpui_kit::TestAppContext,
    open_path: Option<PathBuf>,
    file_io: Option<Arc<dyn FileIo>>,
    width: f32,
) -> (gpui_kit::WindowHandle<gpui_kit::base::Root>, Entity<App>) {
    open_test_window(cx, width, move |window, cx| match (open_path, file_io) {
        (Some(path), Some(file_io)) => App::new_with_file_io(window, None, Some(path), file_io, cx),
        (None, Some(file_io)) => App::new_with_file_io(window, None, None, file_io, cx),
        _ => App::new(window, None, None, cx),
    })
}

/// Run the host setup every mounted test needs, then open the production root
/// in a test window of `width` x 820.
pub(super) fn open_test_window(
    cx: &mut gpui_kit::TestAppContext,
    width: f32,
    build: impl FnOnce(&mut gpui_kit::Window, &mut gpui_kit::Context<App>) -> App,
) -> (gpui_kit::WindowHandle<gpui_kit::base::Root>, Entity<App>) {
    use gpui_kit::base::Root;
    use gpui_kit::{AppContext, Bounds, Point, WindowBounds, WindowOptions, px, size};

    cx.update(|cx| {
        crate::init_gpui_host(cx, None);
        // A repeating animation must not keep the test harness awake.
        cx.set_reduce_motion(true);
        crate::views::title_bar::init(&cx.svg_renderer());
        load_fonts(cx);
    });
    cx.update(|cx| {
        let bounds = Bounds {
            origin: Point::default(),
            size: size(px(width), px(820.)),
        };
        let (window, content) = gpui_kit::open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                ..Default::default()
            },
            cx,
            move |window, cx| cx.new(|cx| build(window, cx)),
        )
        .expect("open test window");
        (window.downcast::<Root>().expect("base root"), content)
    })
}

/// Mount an app whose startup recovery reads a cache the test owns, so the
/// startup order (explicit open first, then the recovery offer) runs through the
/// production constructor instead of being re-implemented in the test.
fn mount_app_with_cache_root(
    cx: &mut gpui_kit::TestAppContext,
    open_path: PathBuf,
    file_io: Arc<dyn FileIo>,
    cache_root: PathBuf,
) -> (gpui_kit::WindowHandle<gpui_kit::base::Root>, Entity<App>) {
    open_test_window(cx, 1366.0, move |window, cx| {
        App::new_with_cache_root(window, None, Some(open_path), file_io, cache_root, cx)
    })
}

/// Mount an app whose active document is the bounded fixture, backed by a
/// real approval store so the save path can be exercised end to end.
pub(super) fn mount_fixture_app(
    cx: &mut gpui_kit::TestAppContext,
    directory: &TestDirectory,
) -> (
    gpui_kit::WindowHandle<gpui_kit::base::Root>,
    Entity<App>,
    PathBuf,
) {
    mount_fixture_app_sized(cx, directory, 1366.0)
}

/// Mount the bounded fixture at the target viewport width (1536 layout px, the
/// 1920x1080 client area at 125% scaling).
fn mount_fixture_app_sized(
    cx: &mut gpui_kit::TestAppContext,
    directory: &TestDirectory,
    width: f32,
) -> (
    gpui_kit::WindowHandle<gpui_kit::base::Root>,
    Entity<App>,
    PathBuf,
) {
    let source = directory.path().join("source.ptz");
    std::fs::write(&source, BOUNDED_RASTER).expect("fixture is copied");
    let file_io = Arc::new(
        LocalFileIo::new(directory.path(), directory.path().join("approvals.json"))
            .expect("local file boundary opens"),
    );
    file_io.approve_path(&source).expect("fixture is approved");

    let (window, content) = mount_app_sized(cx, Some(source.clone()), Some(file_io), width);
    (window, content, source)
}

/// Mount an app with a real settings store (locale/recent persistence).
fn mount_settings_app(
    cx: &mut gpui_kit::TestAppContext,
    settings: FileSettings,
    directory: &TestDirectory,
) -> (gpui_kit::WindowHandle<gpui_kit::base::Root>, Entity<App>) {
    let file_io = Arc::new(
        LocalFileIo::new(directory.path(), directory.path().join("approvals.json"))
            .expect("local file boundary opens"),
    );
    mount_app_with_settings(cx, Some(settings), Some(file_io))
}

fn mount_app_with_settings(
    cx: &mut gpui_kit::TestAppContext,
    settings: Option<FileSettings>,
    file_io: Option<Arc<dyn FileIo>>,
) -> (gpui_kit::WindowHandle<gpui_kit::base::Root>, Entity<App>) {
    open_test_window(cx, 1366.0, move |window, cx| {
        App::new_with_file_io(
            window,
            settings,
            None,
            file_io.expect("settings mount passes a file boundary"),
            cx,
        )
    })
}

/// Ctrl+S must reach the session's SaveStream: the archive is rewritten
/// from the loaded core document and the dirty revision becomes saved.
mod color_picker;

mod layers_footer;

mod option_bar;

mod close_guard;

mod commands;

mod tab_strip;

mod save_as_cancel;

mod crop;

mod adjustments;

mod empty_state;
mod modal_input;

mod brush_menu;

mod dialogs_locale;

mod documents;

mod open_loading;

mod print;
mod print_parity;

mod export;

mod recovery;

mod canvas_input;

mod layers_panel;

mod menus;

mod rail;

mod selection_clipboard;

mod selection;

mod tools;

mod transform;

mod transform_locks;

mod rotate_hover;

mod history;

mod viewport;

mod cross_doc;

mod picker_channels;

mod picker_eyedropper;

mod properties;

mod canvas_shortcuts_and_transform;
mod combined_workflows;
mod io_parity;
mod keyboard;
mod logic_regressions;
mod nav_regression;
mod paint_prompts_and_color_preview;
