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

pub mod agent;
pub(crate) mod agent_bridge;
pub mod app;
pub mod components;
pub(crate) mod crop_aspect;
pub(crate) mod crop_geometry;
pub mod display;
pub mod i18n;
pub mod icons;
pub mod input_policy;
pub mod palette;
pub mod services;
pub mod shot;
pub mod state;
pub mod tokens;
pub mod units;
pub mod views;

rust_i18n::i18n!("locales", fallback = "en");

use gpui_kit::{App, AppContext, TitlebarOptions, WindowBounds, WindowOptions, px, size};
use std::ffi::OsString;
use std::path::PathBuf;

use services::settings::SettingsStore as _;

/// Bundled Inter face for the UI and documents. DirectWrite requires TTF.
pub(crate) const INTER: &[u8] = include_bytes!("../assets/inter-latin.ttf");

/// Client-area size to open at: the default viewport.
const CLIENT_W: f32 = 1366.;
const CLIENT_H: f32 = 820.;

struct StartupArgs {
    shot: Option<String>,
    open_path: Option<PathBuf>,
    zoom: Option<f32>,
    pan: Option<(f32, f32)>,
}

/// A page origin written as `x,y` in element-local screen pixels (`41,73`).
///
/// Refused unless both halves parse to finite numbers. Negative offsets are
/// legal, because a page can legitimately sit partly outside the view.
fn parse_pan(value: &str) -> Option<(f32, f32)> {
    let (x, y) = value.trim().split_once(',')?;
    let x: f32 = x.trim().parse().ok()?;
    let y: f32 = y.trim().parse().ok()?;
    if x.is_finite() && y.is_finite() {
        Some((x, y))
    } else {
        None
    }
}

/// A `--zoom` scale written as a percent (`88`, `97.5`).
///
/// Rejected unless it parses to a finite positive number, because a zoom of
/// `0` or `NaN` would leave the page unscaled rather than telling the operator
/// the flag was wrong.
fn parse_zoom(value: &str) -> Option<f32> {
    let percent: f32 = value.trim().parse().ok()?;
    if !percent.is_finite() || percent <= 0. {
        return None;
    }
    Some(percent / 100.)
}

fn parse_startup_args(args: impl IntoIterator<Item = OsString>) -> StartupArgs {
    let mut args = args.into_iter().peekable();
    let mut shot = None;
    let mut open_path = None;
    let mut zoom = None;
    let mut pan = None;
    while let Some(arg) = args.next() {
        match arg.to_str() {
            Some("--shot")
                if args
                    .peek()
                    .is_some_and(|value| !value.to_string_lossy().starts_with("--")) =>
            {
                shot = args.next().and_then(|value| value.into_string().ok())
            }
            Some("--open")
                if args
                    .peek()
                    .is_some_and(|value| !value.to_string_lossy().starts_with("--")) =>
            {
                open_path = args.next().map(PathBuf::from)
            }
            Some("--zoom")
                if args
                    .peek()
                    .and_then(|value| value.to_str())
                    .is_some_and(|value| parse_zoom(value).is_some()) =>
            {
                zoom = args
                    .next()
                    .and_then(|value| value.into_string().ok())
                    .and_then(|value| parse_zoom(&value));
            }
            Some("--pan")
                if args
                    .peek()
                    .and_then(|value| value.to_str())
                    .is_some_and(|value| parse_pan(value).is_some()) =>
            {
                pan = args
                    .next()
                    .and_then(|value| value.into_string().ok())
                    .and_then(|value| parse_pan(&value));
            }
            _ => {}
        }
    }
    let has_shot = shot.is_some();
    StartupArgs {
        shot,
        open_path: if has_shot { None } else { open_path },
        zoom,
        pan,
    }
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
}

/// Install bridge consent without hiding a startup recovery prompt.
///
/// The installer is injected so the recovery regression test exercises this
/// order without binding a socket or changing the bridge environment.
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
    if let Some(id) = startup_args.shot {
        shot::set_active(id);
    }
    if let Some(zoom) = startup_args.zoom {
        shot::set_zoom(zoom);
    }
    if let Some((x, y)) = startup_args.pan {
        shot::set_pan(x, y);
    }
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

        // A `--shot` launch must never catch a dialog half-faded, and a user
        // who told the OS they do not want animation gets a static interface.
        // With the flag set the runtime paints each animation's settled state
        // and schedules no animation frames at all.
        cx.set_reduce_motion(shot::active().is_some() || !system_animations_enabled());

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
                // Open maximized on first run, matching the legacy layout's
                // maximized window. Keep the baseline centred rect as the
                // restore bounds so unmaximizing returns to a usable size
                // rather than the whole display. A saved geometry still wins,
                // so a window the user resized last session is restored.
                WindowBounds::Maximized(
                    WindowBounds::centered(size(px(CLIENT_W), px(CLIENT_H)), cx).get_bounds(),
                ),
                None,
            ),
        };

        // `appears_transparent` hands the whole top edge to our own title bar.
        // Without it the window shows two title bars: the OS caption plus the
        // the native 46px one, including an inert second set of window buttons.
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

    /// A launch that names its scale must survive to the camera, or the
    /// display live-fits and the page grows whenever chrome is hidden.
    #[test]
    fn zoom_percent_is_parsed_as_a_scale() {
        assert_eq!(parse(&["--zoom", "88"]).zoom, Some(0.88));
        assert_eq!(parse(&["--zoom", "97.5"]).zoom, Some(0.975));
        assert_eq!(parse(&["--zoom", "abc"]).zoom, None);
        assert_eq!(parse(&["--zoom", "0"]).zoom, None);
        assert_eq!(parse(&["--zoom"]).zoom, None);
    }

    #[test]
    fn pan_origin_is_parsed_as_two_numbers() {
        assert_eq!(parse(&["--pan", "41,73"]).pan, Some((41.0, 73.0)));
        assert_eq!(parse(&["--pan", "-12.5, 0"]).pan, Some((-12.5, 0.0)));
        assert_eq!(parse(&["--pan", "41"]).pan, None);
        assert_eq!(parse(&["--pan", "a,b"]).pan, None);
        assert_eq!(parse(&["--pan"]).pan, None);
    }

    #[test]
    fn parse_zoom_refuses_non_positive_input() {
        assert_eq!(parse_zoom("88"), Some(0.88));
        assert_eq!(parse_zoom("-12"), None);
        assert_eq!(parse_zoom(""), None);
    }

    #[test]
    fn open_without_value_does_not_consume_a_following_shot() {
        let args = parse(&["--open", "--shot", "dock-closed"]);
        assert_eq!(args.shot.as_deref(), Some("dock-closed"));
        assert_eq!(args.open_path, None);
    }

    #[test]
    fn shot_without_value_does_not_consume_a_following_open() {
        let args = parse(&["--shot", "--open", "image.ptz"]);
        assert_eq!(args.shot, None);
        assert_eq!(args.open_path, Some("image.ptz".into()));
    }

    #[test]
    fn unknown_positional_arguments_are_ignored() {
        assert_eq!(parse(&["image.ptz", "--unknown"]).open_path, None);
    }

    #[test]
    fn shot_takes_precedence_when_open_comes_first() {
        let args = parse(&["--open", "image.ptz", "--shot", "dock-closed"]);
        assert_eq!(args.shot.as_deref(), Some("dock-closed"));
        assert_eq!(args.open_path, None);
    }

    #[test]
    fn shot_takes_precedence_when_open_comes_last() {
        let args = parse(&["--shot", "dock-closed", "--open", "image.ptz"]);
        assert_eq!(args.shot.as_deref(), Some("dock-closed"));
        assert_eq!(args.open_path, None);
    }
}
