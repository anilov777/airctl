use anyhow::{Context, Result, ensure};
use image::RgbImage;
use nokhwa::{
    Buffer, Camera,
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
    recycle: SyncSender<RgbImage>,
}

impl Frame {
    pub fn into_preview(mut self) -> RgbImage {
        std::mem::take(&mut self.image)
    }
}

impl Drop for Frame {
    fn drop(&mut self) {
        // The preview keeps its own image. Return unused images without
        // blocking on a busy or disconnected capture thread.
        if !self.image.is_empty() {
            let _ = self.recycle.try_send(std::mem::take(&mut self.image));
        }
    }
}

fn decode(buffer: &Buffer, spare: Option<RgbImage>) -> Result<RgbImage> {
    let resolution = buffer.resolution();
    let size = (resolution.width(), resolution.height());
    ensure!(size.0 > 0 && size.1 > 0, "Empty camera frame");
    if let Some(mut image) = spare
        && image.dimensions() == size
        && matches!(
            buffer.source_frame_format(),
            FrameFormat::MJPEG | FrameFormat::YUYV | FrameFormat::NV12
        )
    {
        buffer.decode_image_to_buffer::<RgbFormat>(&mut image)?;
        return Ok(image);
    }
    let image = buffer.decode_image::<RgbFormat>()?;
    ensure!(
        image.len() == size.0 as usize * size.1 as usize * 3,
        "Wrong camera frame size"
    );
    Ok(image)
}

fn open(index: u32) -> Result<Camera> {
    let formats = [FrameFormat::MJPEG, FrameFormat::YUYV, FrameFormat::NV12];
    let choices = formats
        .into_iter()
        .map(|format| RequestedFormatType::Closest(CameraFormat::new_from(640, 480, format, 120)))
        .chain([RequestedFormatType::None]);
    for request in choices {
        if let Ok(mut camera) = Camera::new(
            CameraIndex::Index(index),
            RequestedFormat::new::<RgbFormat>(request),
        ) {
            let initial = camera.camera_format();
            let exact = |mode| RequestedFormat::new::<RgbFormat>(RequestedFormatType::Exact(mode));
            if let Ok(modes) = camera.compatible_camera_formats()
                && let Some(best) = faster_mode(&modes, initial)
                && camera.set_camera_requset(exact(best)).is_ok()
            {
                if camera.open_stream().is_ok() {
                    return Ok(camera);
                }
                let _ = camera.set_camera_requset(exact(initial));
            }
            if camera.open_stream().is_ok() {
                return Ok(camera);
            }
        }
    }
    anyhow::bail!("Cannot open camera {index}. Check its permissions or close other camera apps.")
}

fn faster_mode(modes: &[CameraFormat], current: CameraFormat) -> Option<CameraFormat> {
    modes
        .iter()
        .copied()
        .filter(|m| {
            matches!(
                m.format(),
                FrameFormat::MJPEG | FrameFormat::YUYV | FrameFormat::NV12
            ) && (640..=1280).contains(&m.width())
                && (480..=720).contains(&m.height())
                && m.frame_rate() > current.frame_rate().max(30)
                && m.frame_rate() <= 240
        })
        .max_by_key(|m| (m.frame_rate(), std::cmp::Reverse(m.width() * m.height())))
}

fn stream(index: u32, tx: &SyncSender<Result<Frame>>, stop: &AtomicBool) -> Result<()> {
    let mut camera = open(index)?;
    // At most one image in analysis and one waiting for it.
    let (recycle, spares) = mpsc::sync_channel(2);
    while !stop.load(Ordering::Relaxed) {
        let buffer = camera.frame()?;
        let time = Instant::now();
        let frame = Frame {
            image: decode(&buffer, spares.try_recv().ok())?,
            time,
            recycle: recycle.clone(),
        };
        // Never accumulate a backlog of movements when analysis falls behind.
        if let Err(TrySendError::Disconnected(_)) = tx.try_send(Ok(frame)) {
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

#[cfg(test)]
mod tests {
    use super::*;
    use nokhwa::utils::Resolution;

    #[test]
    fn prefers_fast_tracking_modes_without_dropping_to_tiny_frames() {
        let mode = |w, h, fps| CameraFormat::new_from(w, h, FrameFormat::MJPEG, fps);
        let normal = mode(640, 480, 30);
        let fast = mode(640, 480, 120);
        let modes = [normal, mode(320, 240, 240), mode(1280, 720, 60), fast];
        assert_eq!(faster_mode(&modes, normal), Some(fast));
        assert_eq!(faster_mode(&modes, fast), None);
    }

    #[test]
    fn repeated_decodes_reuse_pixels_even_when_the_format_changes() -> Result<()> {
        let res = Resolution::new(16, 12);
        let rgb: Vec<_> = (0..16 * 12 * 3).map(|x| (x * 17) as u8).collect();
        let mut jpeg = Vec::new();
        image::codecs::jpeg::JpegEncoder::new(&mut jpeg).encode(
            &rgb,
            16,
            12,
            image::ExtendedColorType::Rgb8,
        )?;
        let mut image = RgbImage::new(16, 12);
        let address = image.as_ptr();
        for buffer in [
            Buffer::new(res, &jpeg, FrameFormat::MJPEG),
            Buffer::new(res, &rgb[..16 * 12 * 2], FrameFormat::YUYV),
            Buffer::new(res, &rgb[..16 * 12 * 3 / 2], FrameFormat::NV12),
        ] {
            image = decode(&buffer, Some(image))?;
            assert_eq!(image.as_ptr(), address);
            assert_eq!(image, buffer.decode_image::<RgbFormat>()?);
        }
        let small = Buffer::new(Resolution::new(2, 2), &[91; 8], FrameFormat::YUYV);
        let resized = decode(&small, Some(image))?;
        assert_eq!(resized, small.decode_image::<RgbFormat>()?);
        let short = Buffer::new(Resolution::new(2, 2), &[0; 4], FrameFormat::YUYV);
        assert!(decode(&short, Some(resized)).is_err());
        Ok(())
    }

    #[test]
    fn only_unused_images_return_to_the_same_camera() {
        let (recycle, spares) = mpsc::sync_channel(1);
        let frame = || Frame {
            image: RgbImage::new(2, 2),
            time: Instant::now(),
            recycle: recycle.clone(),
        };
        let preview = frame().into_preview();
        assert!(spares.try_recv().is_err());
        drop(frame());
        drop(frame()); // a full return queue must never block tracking
        assert_ne!(preview.as_ptr(), spares.try_recv().unwrap().as_ptr());
        drop(spares);
        drop(frame()); // the camera has been disconnected
    }
}
