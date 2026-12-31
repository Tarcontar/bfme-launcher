//! bfme-launcher — a portable Rust/egui port of the BFME All in One Launcher.
//!
//! With arguments it is a command line program that only installs game files (see [`cli`]). Built
//! without the `gui` feature, that is all it is.
#![cfg_attr(all(feature = "gui", not(debug_assertions)), windows_subsystem = "windows")]
// The command line shares modules with the launcher and does not need everything in them.
#![cfg_attr(not(feature = "gui"), allow(dead_code))]

#[cfg(all(feature = "gui", not(any(windows, target_os = "linux"))))]
compile_error!("The launcher window needs Windows or Linux. Build the command line with --no-default-features.");

#[cfg(feature = "gui")]
mod actions;
#[cfg(feature = "gui")]
mod bfme;
mod cli;
#[cfg(all(windows, feature = "gui"))]
mod dx;
mod files_only;
mod folder;
mod http;
#[cfg(feature = "gui")]
mod hub;
#[cfg(feature = "gui")]
mod i18n;
#[cfg(feature = "gui")]
mod launch_options;
#[cfg(feature = "gui")]
mod platform;
#[cfg(all(target_os = "linux", feature = "gui"))]
mod runner;
#[cfg(feature = "gui")]
mod settings;
#[cfg(feature = "gui")]
mod ui;
mod util;
mod workshop;

fn main() -> std::process::ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    #[cfg(feature = "gui")]
    if args.is_empty() {
        return match launcher() {
            Ok(()) => std::process::ExitCode::SUCCESS,
            Err(e) => {
                eprintln!("Error: {e}");
                std::process::ExitCode::FAILURE
            }
        };
    }
    cli::run(&args)
}

#[cfg(feature = "gui")]
fn launcher() -> eframe::Result<()> {
    // Single instance: bring the running launcher to the front instead of starting a second one.
    let Some(_guard) = platform::acquire_single_instance("bfme-launcher-single-instance") else {
        platform::focus_existing_instance(ui::app::WINDOW_TITLE);
        return Ok(());
    };

    let (w, h) = platform::work_area_logical();
    let icon = image::load_from_memory(include_bytes!("../assets/icon.ico"))
        .ok()
        .map(|i| i.to_rgba8())
        .map(|i| egui::IconData { width: i.width(), height: i.height(), rgba: i.into_raw() });

    let mut viewport = egui::ViewportBuilder::default()
        .with_title(ui::app::WINDOW_TITLE)
        .with_app_id("bfme-launcher")
        .with_inner_size([w * 0.72, h * 0.85])
        .with_min_inner_size([850.0, 600.0]);
    if let Some(icon) = icon {
        viewport = viewport.with_icon(icon);
    }

    let options = eframe::NativeOptions { viewport, centered: true, ..Default::default() };
    eframe::run_native(ui::app::WINDOW_TITLE, options, Box::new(|cc| Ok(Box::new(ui::app::LauncherApp::new(cc)))))
}
