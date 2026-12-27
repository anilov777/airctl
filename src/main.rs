#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod audio;
mod camera;
mod commands;
mod config;
mod filter;
mod framing;
mod gate;
mod gestures;
mod hud;
mod input;
mod motion;
mod runtime;
mod tracking;
mod tray;
mod vision;
mod window;

use anyhow::Result;
use std::sync::{Arc, Mutex};

fn main() {
    if let Err(e) = launch() {
        eprintln!("airctl: {e:#}");
        #[cfg(windows)]
        if !std::env::args().any(|a| a == "--check-models") {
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
            matches!(
                arg.as_str(),
                "--cpu"
                    | "--dry-run"
                    | "--hud"
                    | "--zoom"
                    | "--no-zoom"
                    | "--no-voice"
                    | "--check-models"
            ),
            "Unknown option. Use --cpu, --dry-run, --hud, --zoom, --no-zoom, --no-voice or --check-models"
        );
    }
    let flag = |name: &str| args.iter().any(|arg| arg == name);
    let view = Arc::new(Mutex::new(hud::View {
        dry_run: flag("--dry-run"),
        visible: flag("--hud"),
        two_hands: !flag("--no-zoom"),
        notice: "Starting camera".into(),
        ..Default::default()
    }));
    let cpu = flag("--cpu");
    let voice = !flag("--no-voice");
    let path = config::path()?;
    let dir = runtime::models()?;
    runtime::init(&dir, cpu)?;
    if flag("--check-models") {
        let mut vision = vision::Vision::new(&dir, cpu)?;
        let frame = vec![0; 640 * 480 * 3];
        let obs = vision.infer(&frame, 640, 480)?;
        anyhow::ensure!(
            obs.hand.is_none() && obs.mouth.is_none(),
            "Unexpected detection on a blank frame"
        );
        if voice {
            let config = config::load(&path)?.0;
            let model = dir.join(config.voice_model.filename());
            whisper_rs::install_logging_hooks();
            let ctx = whisper_rs::WhisperContext::new_with_params(&model, Default::default())?;
            ctx.create_state()?;
        }
        return Ok(());
    }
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
