mod camera;
mod filter;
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
        if dry {
            println!("{} paused={paused}", gestures.label());
        }
    }
    Ok(())
}
