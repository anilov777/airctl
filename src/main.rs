#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod audio;
mod camera;
mod commands;
mod config;
mod filter;
mod gate;
mod gestures;
mod hud;
mod input;
mod runtime;
mod tracking;
mod tray;
mod vision;

use anyhow::Result;
use std::sync::{Arc, Mutex};

fn main() {
    if let Err(e) = launch() {
        eprintln!("airctl: {e:#}");
        #[cfg(windows)]
        {
            use windows_sys::Win32::UI::WindowsAndMessaging::{MB_ICONERROR, MessageBoxW};
            let message: Vec<_> = format!("{e:#}").encode_utf16().chain([0]).collect();
            unsafe {
                MessageBoxW(
                    std::ptr::null_mut(),
                    message.as_ptr(),
                    windows_sys::w!("airctl"),
                    MB_ICONERROR,
                );
            }
        }
        std::process::exit(1);
    }
}

fn launch() -> Result<()> {
    #[cfg(windows)]
    unsafe {
        use windows_sys::Win32::UI::HiDpi::*;
        SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    }
    let args = std::env::args().skip(1).collect::<Vec<_>>();
    for arg in &args {
        anyhow::ensure!(
            matches!(arg.as_str(), "--cpu" | "--dry-run" | "--hud" | "--no-voice"),
            "Unknown option {arg}"
        );
    }
    let flag = |name: &str| args.iter().any(|arg| arg == name);
    let view = Arc::new(Mutex::new(hud::View {
        dry_run: flag("--dry-run"),
        visible: flag("--hud"),
        notice: "Starting camera".into(),
        ..Default::default()
    }));
    let cpu = flag("--cpu");
    let voice = !flag("--no-voice");
    let path = config::path()?;
    let dir = runtime::models()?;
    runtime::init(&dir, cpu)?;
    let tracker = tracking::Tracker {
        view: view.clone(),
        path,
        dir,
        cpu,
        voice,
    };
    tray::run(view, move |control, wake, stop| {
        tracker.run(control, wake, stop)
    })
}
