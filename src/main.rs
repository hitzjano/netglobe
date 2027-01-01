// No console window next to the app on Windows.
#![cfg_attr(windows, windows_subsystem = "windows")]

mod capture;
mod console;
mod demo;
mod geo;
mod globe;
mod ipfilter;
mod laser;
mod learn;
mod map;
mod model;
mod projection;
mod services;
mod settings;
mod timing;
mod udp;
mod ui;
mod worker;

use std::process::ExitCode;

const HELP: &str = "\
Shows on a world map which program on this computer talks to which server.

Usage: netglobe [OPTIONS]

Options:
      --demo      Show invented connections, does not read or change anything
      --console   Print connections as text instead of opening a window
      --once      With --console: print one time and exit
  -h, --help      Show this help
  -V, --version   Show the version";

fn main() -> ExitCode {
    attach_console();
    let (mut demo, mut console, mut once) = (false, false, false);
    for arg in std::env::args().skip(1) {
        match arg.as_str() {
            "--demo" => demo = true,
            "--console" => console = true,
            "--once" => once = true,
            "-h" | "--help" => {
                println!("netglobe {}\n{HELP}", env!("CARGO_PKG_VERSION"));
                return ExitCode::SUCCESS;
            }
            "-V" | "--version" => {
                println!("netglobe {}", env!("CARGO_PKG_VERSION"));
                return ExitCode::SUCCESS;
            }
            other => {
                eprintln!("Unknown option: {other}\n\n{HELP}");
                return ExitCode::from(2);
            }
        }
    }
    let result = if console { console::run(demo, once) } else { window(demo) };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("netglobe: {e}");
            ExitCode::FAILURE
        }
    }
}

fn window(demo: bool) -> Result<(), String> {
    let icon = eframe::icon_data::from_png_bytes(include_bytes!("../assets/icon.png")).map_err(|e| e.to_string())?;
    let viewport = eframe::egui::ViewportBuilder::default()
        .with_title("netglobe")
        .with_app_id("netglobe")
        .with_icon(icon)
        .with_inner_size([1280.0, 800.0])
        .with_min_inner_size([900.0, 560.0]);
    let options = eframe::NativeOptions { viewport, ..Default::default() };
    eframe::run_native("netglobe", options, Box::new(move |cc| Ok(Box::new(ui::App::new(cc, demo)))))
        .map_err(|e| format!("Cannot open a window: {e}"))
}

/// A Windows GUI program has no console, so borrow the one it was started from for --help and --console.
fn attach_console() {
    #[cfg(windows)]
    // SAFETY: no preconditions; fails harmlessly when there is no parent console.
    unsafe {
        use windows_sys::Win32::System::Console::{ATTACH_PARENT_PROCESS, AttachConsole};
        AttachConsole(ATTACH_PARENT_PROCESS);
    }
}
