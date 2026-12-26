use image::codecs::jpeg::JpegEncoder;
use image::imageops::FilterType;
use image::DynamicImage;
use windows::Win32::Foundation::POINT;
use windows::Win32::UI::WindowsAndMessaging::GetCursorPos;
use xcap::Monitor;

use crate::vision::{CapturedScreen, MonitorGeometry, ScreenCapture, VisionError};

const MAX_CAPTURE_WIDTH: u32 = 1024;
const JPEG_QUALITY: u8 = 60;

pub struct ActiveMonitorCapture;

impl ScreenCapture for ActiveMonitorCapture {
    fn capture_active_monitor(&self) -> Result<CapturedScreen, VisionError> {
        let mut cursor = POINT::default();
        unsafe { GetCursorPos(&mut cursor) }
            .map_err(|e| VisionError::Capture(format!("GetCursorPos failed: {e}")))?;

        let xcap_monitor = Monitor::from_point(cursor.x, cursor.y)
            .map_err(|e| VisionError::Capture(format!("Monitor::from_point failed: {e}")))?;

        let origin_x = xcap_monitor
            .x()
            .map_err(|e| VisionError::Capture(format!("failed to read monitor x: {e}")))?;
        let origin_y = xcap_monitor
            .y()
            .map_err(|e| VisionError::Capture(format!("failed to read monitor y: {e}")))?;
        let physical_width = xcap_monitor
            .width()
            .map_err(|e| VisionError::Capture(format!("failed to read monitor width: {e}")))?;
        let physical_height = xcap_monitor
            .height()
            .map_err(|e| VisionError::Capture(format!("failed to read monitor height: {e}")))?;
        let dpi_scale = xcap_monitor
            .scale_factor()
            .map_err(|e| VisionError::Capture(format!("failed to read monitor scale factor: {e}")))?;

        let rgba = xcap_monitor
            .capture_image()
            .map_err(|e| VisionError::Capture(format!("monitor capture failed: {e}")))?;

        let rgb = DynamicImage::ImageRgba8(rgba).to_rgb8();
        let (src_w, src_h) = rgb.dimensions();
        let rgb = if src_w > MAX_CAPTURE_WIDTH {
            let scaled_h = ((u64::from(src_h) * u64::from(MAX_CAPTURE_WIDTH)) / u64::from(src_w))
                .max(1) as u32;
            image::imageops::resize(&rgb, MAX_CAPTURE_WIDTH, scaled_h, FilterType::Triangle)
        } else {
            rgb
        };

        let (image_width, image_height) = rgb.dimensions();
        let mut jpeg_bytes = Vec::with_capacity(64 * 1024);
        let mut encoder = JpegEncoder::new_with_quality(&mut jpeg_bytes, JPEG_QUALITY);
        encoder
            .encode_image(&rgb)
            .map_err(|e| VisionError::Image(format!("JPEG encoding failed: {e}")))?;

        Ok(CapturedScreen {
            jpeg_bytes,
            image_width,
            image_height,
            monitor: MonitorGeometry {
                origin_x,
                origin_y,
                physical_width,
                physical_height,
                dpi_scale,
            },
        })
    }
}
