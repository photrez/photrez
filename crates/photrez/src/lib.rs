//! # photrez - the native application library
//!
//! Owns the application composition shared by every entry point:
//!
//!   1. `gpui_kit::application().run(...)` -> merge the toolkit catalog and
//!      settle the startup locale, then `gpui_kit::init(cx)` before any
//!      control is constructed.
//!   2. The startup locale: stored preference, then the OS locale, then `en`
//!      (`i18n::initial_locale`).
//!   3. Register the bundled UI and document fonts.
//!   4. Open the main window on [`app::App`].
//!
//! [`run`] is the single startup path. `src/main.rs` is a thin binary over it;
//! integration tests and measurement binaries link this library instead of
//! re-implementing startup.
//!
//! The startup path (`run`) must not own: document state (`app/` +
//! `photrez-core`), canvas painting (`display/`), or input policy (`input_policy/`).

#[cfg(feature = "agent-bridge")]
pub(crate) mod agent_bridge;
pub mod app;
pub(crate) mod components;
pub(crate) mod crop_aspect;
pub(crate) mod crop_geometry;
pub mod display;
pub(crate) mod i18n;
pub(crate) mod icons;
pub(crate) mod input_policy;
pub(crate) mod palette;
pub mod services;
pub(crate) mod state;
#[cfg(test)]
pub(crate) mod test_support;
pub(crate) mod text_edit;
pub(crate) mod tokens;
pub(crate) mod units;
pub(crate) mod views;

rust_i18n::i18n!("locales", fallback = "en");

use gpui_kit::{App, AppContext, TitlebarOptions, WindowBounds, WindowOptions, px, size};
use std::ffi::OsString;
use std::path::PathBuf;

use services::settings::SettingsStore as _;

/// Bundled Inter face for the UI and documents. DirectWrite requires TTF.
/// The bytes are owned by `photrez-core`, which the headless paths also use.
pub(crate) use photrez_core::INTER;

/// Client-area size to open at: the default viewport.
const CLIENT_W: f32 = 1366.;
const CLIENT_H: f32 = 820.;

struct StartupArgs {
    open_path: Option<PathBuf>,
}

fn parse_startup_args(args: impl IntoIterator<Item = OsString>) -> StartupArgs {
    let mut args = args.into_iter().peekable();
    let mut open_path = None;
    while let Some(arg) = args.next() {
        match arg.to_str() {
            Some("--open")
                if args
                    .peek()
                    .is_some_and(|value| !value.to_string_lossy().starts_with("--")) =>
            {
                open_path = args.next().map(PathBuf::from)
            }
            _ => {}
        }
    }
    StartupArgs { open_path }
}

/// Whether the OS is currently allowing interface animation. On Windows this is
/// the "show animations in Windows" setting, read through the `windows-sys`
/// feature this crate already enables, so the app asks the system instead of
/// keeping its own motion preference.
#[cfg(windows)]
#[allow(unsafe_code)] // SAFETY: one SystemParametersInfoW call that writes the ANIMATIONINFO it is given a pointer to.
fn system_animations_enabled() -> bool {
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        ANIMATIONINFO, SPI_GETANIMATION, SystemParametersInfoW,
    };
    let mut info = ANIMATIONINFO {
        cbSize: std::mem::size_of::<ANIMATIONINFO>() as u32,
        iMinAnimate: 0,
    };
    let read = unsafe {
        SystemParametersInfoW(
            SPI_GETANIMATION,
            std::mem::size_of::<ANIMATIONINFO>() as u32,
            &mut info as *mut ANIMATIONINFO as *mut core::ffi::c_void,
            0,
        )
    };
    read != 0 && info.iMinAnimate != 0
}

#[cfg(not(windows))]
fn system_animations_enabled() -> bool {
    true
}

/// Wires catalogs, sets startup locale, then initializes GPUI Kit.
/// Shared by production startup, tests, and measurement hosts.
///
/// A test mount must not reset the process-wide locale: the harness mounts
/// many apps, and the locale tests own that global behind the shared lock.
/// The startup locale is therefore settled outside the test build only.
pub fn init_gpui_host(
    cx: &mut gpui_kit::App,
    store: Option<&dyn services::settings::SettingsStore>,
) {
    i18n::wire_component_catalog();
    #[cfg(not(test))]
    i18n::set_locale(i18n::initial_locale(store));
    #[cfg(test)]
    let _ = store;
    gpui_kit::init(cx);
    cx.set_cursor_hide_mode(gpui_kit::CursorHideMode::Never);
}

/// Install bridge consent without hiding a startup recovery prompt.
///
/// The installer is injected so the recovery regression test exercises this
/// order without binding a socket or changing the bridge environment.
#[cfg(feature = "agent-bridge")]
pub(crate) fn start_bridge_after_recovery(
    app: &gpui_kit::Entity<app::App>,
    cx: &mut App,
    install: impl FnOnce(&gpui_kit::Entity<app::App>, &mut App),
) {
    let recovery_at_startup =
        app.read(cx).state.read(cx).active_dialog == Some(crate::state::DialogId::Recovery);
    install(app, cx);
    // The bridge can install consent over the startup recovery choice.
    // Keep recovery in front and release consent when it closes.
    if recovery_at_startup {
        app.update(cx, |app, cx| app.defer_bridge_consent(cx));
    }
}

/// Runs the application: toolkit init, locale, fonts, and the main window.
///
/// This is the only startup path. `main.rs` calls it; tests and measurement
/// binaries link the same library so they exercise production composition.
pub fn run() {
    let startup_args = parse_startup_args(std::env::args_os().skip(1));
    let open_path = startup_args.open_path;
    let settings = services::settings::FileSettings::user_default();
    gpui_kit::application().run(move |cx: &mut App| {
        // The toolkit catalog merges before the toolkit reads a string, and the
        // locale settles before any control renders. Both run ahead of
        // `gpui_kit::init`, which is the order the toolkit documents.
        init_gpui_host(
            cx,
            settings
                .as_ref()
                .map(|store| store as &dyn services::settings::SettingsStore),
        );

        // A user who told the OS they do not want animation gets a static
        // interface: the runtime paints each animation's settled state and
        // schedules no animation frames at all.
        cx.set_reduce_motion(!system_animations_enabled());

        // Rasterise the logo once, before any window opens. `title_bar::init`
        // fills the `LOGO_IMAGE` cache that `title_bar::logo` reads per frame;
        // the same call the shipped release made in its startup path.
        views::title_bar::init(&cx.svg_renderer());

        app::load_fonts(cx);

        // Restore the geometry the last session left behind, when it still
        // lands on a display; otherwise open centered at the baseline size.
        let displays = cx.displays();
        let layout: Vec<_> = displays
            .iter()
            .map(|display| display.visible_bounds())
            .collect();
        let restored = settings
            .as_ref()
            .and_then(|store| store.read(services::window_state::KEY))
            .and_then(|text| services::window_state::decode(&text))
            .and_then(|geometry| services::window_state::restore(geometry, &layout));
        let (window_bounds, display_id) = match restored {
            // The record names the monitor it belongs to. Creating the window
            // against that monitor (instead of the primary) is what lets the
            // platform validate a placement on a second screen.
            Some((index, geometry)) => (
                // A maximized record carries its restore bounds, so the window
                // opens maximized without losing the size behind it.
                if geometry.maximized {
                    WindowBounds::Maximized(geometry.bounds())
                } else {
                    WindowBounds::Windowed(geometry.bounds())
                },
                displays.get(index).map(|display| display.id()),
            ),
            None => (
                // Open maximized on first run. Keep the baseline centred rect
                // as the restore bounds so unmaximizing returns to a usable
                // size rather than the whole display. A saved geometry still
                // wins, so a window the user resized last session is restored.
                WindowBounds::Maximized(
                    WindowBounds::centered(size(px(CLIENT_W), px(CLIENT_H)), cx).get_bounds(),
                ),
                None,
            ),
        };

        // `appears_transparent` hands the whole top edge to our own title bar.
        // Without it the window shows two title bars: the OS caption plus the
        // native 46px one, including an inert second set of window buttons.
        let options = WindowOptions {
            titlebar: Some(TitlebarOptions {
                title: Some("Photrez".into()),
                appears_transparent: true,
                ..Default::default()
            }),
            window_bounds: Some(window_bounds),
            display_id,
            is_resizable: true,
            // This is the minimum `docs/UI_GUIDE.md` states, and the layouts
            // assume it, so 960 by 640 is the smallest arrangement a reader
            // ever gets.
            window_min_size: Some(size(px(960.), px(640.))),
            ..Default::default()
        };

        #[allow(clippy::expect_used)]
        // startup cannot proceed without a window; the message is the diagnostic
        gpui_kit::open_window(options, cx, move |window, cx| {
            let app = cx.new(|cx| app::App::new(window, settings, open_path, cx));
            #[cfg(feature = "agent-bridge")]
            start_bridge_after_recovery(&app, cx, agent_bridge::start);
            app
        })
        .expect("failed to open window");
    });
}

#[cfg(test)]
mod startup_args_tests {
    use super::*;
    use std::ffi::OsString;

    fn parse(args: &[&str]) -> StartupArgs {
        parse_startup_args(args.iter().map(OsString::from))
    }

    #[test]
    fn explicit_open_path_is_parsed() {
        assert_eq!(
            parse(&["--open", "image.ptz"]).open_path,
            Some("image.ptz".into())
        );
    }

    #[test]
    fn open_without_value_is_ignored() {
        assert_eq!(parse(&["--open"]).open_path, None);
    }

    #[test]
    fn unknown_positional_arguments_are_ignored() {
        assert_eq!(parse(&["image.ptz", "--unknown"]).open_path, None);
    }
}
