mod audio;
mod camera;
mod commands;
mod filter;
mod gate;
mod gestures;
mod input;
mod runtime;
mod vision;

use anyhow::{Result, bail};
use gestures::{GestureConfig, Gestures};
use input::Desktop;
use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc::RecvTimeoutError,
    },
    time::{Duration, Instant},
};

fn main() -> Result<()> {
    #[cfg(windows)]
    unsafe {
        use windows_sys::Win32::UI::HiDpi::*;
        SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    }
    let cpu = std::env::args().any(|a| a == "--cpu");
    let dry = std::env::args().any(|a| a == "--dry-run");
    let dir = runtime::models()?;
    runtime::init(&dir, cpu)?;
    let mut vision = vision::Vision::new(&dir, cpu)?;
    let mut desktop = Desktop::new(dry)?;
    let config = GestureConfig::default();
    config.validate().map_err(anyhow::Error::msg)?;
    let mut gestures = Gestures::new(config);
    let mut paused = false;
    let router = commands::LocalCommandRouter::new(&Default::default())?;
    let mut voice = match audio::Voice::new(&dir.join("ggml-tiny.en.bin")) {
        Ok(v) => Some(v),
        Err(e) => {
            eprintln!("Voice unavailable: {e:#}");
            None
        }
    };
    let start = Instant::now();
    let stop = Arc::new(AtomicBool::new(false));
    let quit = stop.clone();
    ctrlc::set_handler(move || quit.store(true, Ordering::Relaxed))?;
    let rx = camera::start(0, stop.clone())?;
    while !stop.load(Ordering::Relaxed) {
        let frame = match rx.recv_timeout(Duration::from_millis(350)) {
            Ok(Ok(frame)) if frame.time.elapsed() < Duration::from_millis(350) => frame,
            Err(RecvTimeoutError::Disconnected) => bail!("Camera thread stopped"),
            other => {
                if let Ok(Err(e)) = other {
                    eprintln!("{e:#}");
                }
                desktop.apply(gestures.reset(), &mut paused)?;
                if let Some(v) = &mut voice {
                    v.update(None, 0.1, true, Instant::now());
                }
                continue;
            }
        };
        let image = &frame.image;
        let obs = vision.infer(image, image.width(), image.height())?;
        let actions = gestures.update(
            obs.hand.as_ref(),
            frame.time.duration_since(start),
            input::bounds(),
            paused,
        );
        desktop.apply(actions, &mut paused)?;
        if let Some(v) = &mut voice {
            v.update(obs.mouth, 0.1, paused, frame.time);
            while let Some(result) = v.poll() {
                match result {
                    Ok(text) => {
                        if let Some(command) = router.parse(&text) {
                            desktop.command(command, &mut paused)?;
                            if paused {
                                gestures.reset();
                                v.update(None, 0.1, true, Instant::now());
                                break;
                            }
                        }
                    }
                    Err(e) => eprintln!("Voice: {e:#}"),
                }
            }
        }
        if dry {
            println!("{} paused={paused}", gestures.label());
        }
    }
    Ok(())
}
