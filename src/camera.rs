use anyhow::{Context, Result, ensure};
use image::RgbImage;
use nokhwa::{
    Camera,
    pixel_format::RgbFormat,
    utils::{CameraFormat, CameraIndex, FrameFormat, RequestedFormat, RequestedFormatType},
};
use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver, SyncSender, TrySendError},
    },
    thread,
    time::{Duration, Instant},
};

pub struct Frame {
    pub image: RgbImage,
    pub time: Instant,
}

fn open(index: u32) -> Result<Camera> {
    let formats = [FrameFormat::MJPEG, FrameFormat::YUYV, FrameFormat::NV12];
    let choices = formats
        .into_iter()
        .map(|format| RequestedFormatType::Closest(CameraFormat::new_from(640, 480, format, 30)))
        .chain([RequestedFormatType::None]);
    for request in choices {
        if let Ok(mut camera) = Camera::new(
            CameraIndex::Index(index),
            RequestedFormat::new::<RgbFormat>(request),
        ) && camera.open_stream().is_ok()
        {
            return Ok(camera);
        }
    }
    anyhow::bail!("Cannot open camera {index}. Check its permissions or close other camera apps.")
}

fn stream(index: u32, tx: &SyncSender<Result<Frame>>, stop: &AtomicBool) -> Result<()> {
    let mut camera = open(index)?;
    while !stop.load(Ordering::Relaxed) {
        let buffer = camera.frame()?;
        let time = Instant::now();
        let image = buffer.decode_image::<RgbFormat>()?;
        ensure!(
            image.width() > 0 && image.height() > 0,
            "Empty camera frame"
        );
        // Never accumulate a backlog of movements when analysis falls behind.
        if let Err(TrySendError::Disconnected(_)) = tx.try_send(Ok(Frame { image, time })) {
            break;
        }
    }
    Ok(())
}

pub fn start(index: u32, stop: Arc<AtomicBool>) -> Result<Receiver<Result<Frame>>> {
    let (ready, permission) = mpsc::sync_channel(1);
    nokhwa::nokhwa_initialize(move |granted| {
        let _ = ready.try_send(granted);
    });
    ensure!(
        permission
            .recv_timeout(Duration::from_secs(90))
            .context("Camera permission timed out")?,
        "Grant camera access and restart airctl"
    );
    let (tx, rx) = mpsc::sync_channel(1);
    thread::Builder::new()
        .name("camera".into())
        .spawn(move || {
            while !stop.load(Ordering::Relaxed) {
                let result = std::panic::catch_unwind(|| stream(index, &tx, &stop))
                    .unwrap_or_else(|_| Err(anyhow::anyhow!("Camera driver stopped")));
                match result {
                    Ok(()) => break,
                    Err(err) => {
                        if tx.send(Err(err)).is_err() {
                            break;
                        }
                        thread::sleep(Duration::from_secs(2));
                    }
                }
            }
        })?;
    Ok(rx)
}
