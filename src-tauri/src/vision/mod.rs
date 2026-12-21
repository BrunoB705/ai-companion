pub mod capture;
pub mod som;
pub mod uia;
pub mod watcher;

pub use som::render_set_of_mark;
pub use watcher::{
    compute_dhash_16x16, hamming_distance, PreparedObservation, ScreenContextWatcher,
};

use serde::{Deserialize, Serialize};
use thiserror::Error;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MonitorGeometry {
    pub origin_x: i32,
    pub origin_y: i32,
    pub physical_width: u32,
    pub physical_height: u32,
    pub dpi_scale: f32,
}

#[derive(Debug, Clone)]
pub struct CapturedScreen {
    pub jpeg_bytes: Vec<u8>,
    pub image_width: u32,
    pub image_height: u32,
    pub monitor: MonitorGeometry,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UiElement {
    pub id: usize,
    pub name: String,
    pub control_type: String,
    pub bbox: Rect,
    pub is_password: bool,
    pub is_enabled: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UiSnapshot {
    pub window_title: String,
    pub is_elevated: bool,
    pub elements: Vec<UiElement>,
    #[serde(default)]
    pub focused_is_password: bool,
}

#[derive(Debug, Error)]
pub enum VisionError {
    #[error("screen capture error: {0}")]
    Capture(String),
    #[error("UI Automation error: {0}")]
    Uia(String),
    #[error("image processing error: {0}")]
    Image(String),
}

pub trait ScreenCapture: Send + Sync {
    fn capture_active_monitor(&self) -> Result<CapturedScreen, VisionError>;
}

pub trait UiAutomationReader: Send + Sync {
    fn read_foreground_window(
        &self,
        exclude_pid: u32,
        monitor: &MonitorGeometry,
    ) -> Result<UiSnapshot, VisionError>;
}

pub fn image_coords_to_screen(x_norm: f32, y_norm: f32, monitor: &MonitorGeometry) -> (i32, i32) {
    let x = if x_norm.is_nan() {
        0.0
    } else {
        x_norm.clamp(0.0, 1.0)
    };
    let y = if y_norm.is_nan() {
        0.0
    } else {
        y_norm.clamp(0.0, 1.0)
    };

    let sx = monitor
        .origin_x
        .saturating_add((x * monitor.physical_width as f32).round() as i32);
    let sy = monitor
        .origin_y
        .saturating_add((y * monitor.physical_height as f32).round() as i32);
    (sx, sy)
}

pub(crate) fn clip_rect_to_monitor(rect: &Rect, monitor: &MonitorGeometry) -> Option<Rect> {
    if rect.width <= 0
        || rect.height <= 0
        || monitor.physical_width == 0
        || monitor.physical_height == 0
    {
        return None;
    }

    let mon_l = i64::from(monitor.origin_x);
    let mon_t = i64::from(monitor.origin_y);
    let mon_r = mon_l + i64::from(monitor.physical_width);
    let mon_b = mon_t + i64::from(monitor.physical_height);

    let r_l = i64::from(rect.x);
    let r_t = i64::from(rect.y);
    let r_r = r_l + i64::from(rect.width);
    let r_b = r_t + i64::from(rect.height);

    let clip_l = r_l.max(mon_l);
    let clip_t = r_t.max(mon_t);
    let clip_r = r_r.min(mon_r);
    let clip_b = r_b.min(mon_b);

    if clip_r <= clip_l || clip_b <= clip_t {
        return None;
    }

    Some(Rect {
        x: clip_l as i32,
        y: clip_t as i32,
        width: (clip_r - clip_l) as i32,
        height: (clip_b - clip_t) as i32,
    })
}

pub fn screen_rect_to_image(
    rect: &Rect,
    monitor: &MonitorGeometry,
    img_w: u32,
    img_h: u32,
) -> Option<Rect> {
    if img_w == 0 || img_h == 0 {
        return None;
    }

    let clipped = clip_rect_to_monitor(rect, monitor)?;

    let rel_l = (i64::from(clipped.x) - i64::from(monitor.origin_x)) as f64;
    let rel_t = (i64::from(clipped.y) - i64::from(monitor.origin_y)) as f64;
    let rel_r = rel_l + f64::from(clipped.width);
    let rel_b = rel_t + f64::from(clipped.height);

    let scale_x = f64::from(img_w) / f64::from(monitor.physical_width);
    let scale_y = f64::from(img_h) / f64::from(monitor.physical_height);

    let img_l = (rel_l * scale_x).round().clamp(0.0, f64::from(img_w)) as i32;
    let img_t = (rel_t * scale_y).round().clamp(0.0, f64::from(img_h)) as i32;
    let img_r = (rel_r * scale_x).round().clamp(0.0, f64::from(img_w)) as i32;
    let img_b = (rel_b * scale_y).round().clamp(0.0, f64::from(img_h)) as i32;

    let width = img_r - img_l;
    let height = img_b - img_t;
    if width <= 0 || height <= 0 {
        return None;
    }

    Some(Rect {
        x: img_l,
        y: img_t,
        width,
        height,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_normalized_coords_on_negative_secondary_monitor_with_150_dpi() {
        let monitor = MonitorGeometry {
            origin_x: -2880,
            origin_y: -180,
            physical_width: 2880,
            physical_height: 1620,
            dpi_scale: 1.5,
        };

        assert_eq!(image_coords_to_screen(0.0, 0.0, &monitor), (-2880, -180));
        assert_eq!(image_coords_to_screen(0.5, 0.5, &monitor), (-1440, 630));
        assert_eq!(image_coords_to_screen(1.0, 1.0, &monitor), (0, 1440));
        // Out-of-range values clamp cleanly to [0.0, 1.0].
        assert_eq!(image_coords_to_screen(-0.5, 1.8, &monitor), (-2880, 1440));
    }

    #[test]
    fn screen_rect_to_image_clips_out_of_monitor_elements() {
        let monitor = MonitorGeometry {
            origin_x: -1920,
            origin_y: 0,
            physical_width: 1920,
            physical_height: 1080,
            dpi_scale: 1.0,
        };

        // Completely outside the monitor on the left.
        let outside = Rect {
            x: -2500,
            y: 100,
            width: 200,
            height: 50,
        };
        assert_eq!(screen_rect_to_image(&outside, &monitor, 960, 540), None);

        // Completely outside to the right (starts at origin_x + physical_width = 0).
        let outside_right = Rect {
            x: 0,
            y: 100,
            width: 100,
            height: 50,
        };
        assert_eq!(screen_rect_to_image(&outside_right, &monitor, 960, 540), None);

        // Partially overlapping left and top edge: clips to [-1920.. -1720, 0..100] -> image [0..100, 0..50].
        let partial = Rect {
            x: -2020,
            y: -40,
            width: 300,
            height: 140,
        };
        assert_eq!(
            screen_rect_to_image(&partial, &monitor, 960, 540),
            Some(Rect {
                x: 0,
                y: 0,
                width: 100,
                height: 50,
            })
        );

        // Fully inside monitor: [-960.. -576, 540..756] -> half scale [480..672, 270..378].
        let inside = Rect {
            x: -960,
            y: 540,
            width: 384,
            height: 216,
        };
        assert_eq!(
            screen_rect_to_image(&inside, &monitor, 960, 540),
            Some(Rect {
                x: 480,
                y: 270,
                width: 192,
                height: 108,
            })
        );

        // Zero-sized rect yields None.
        let empty = Rect {
            x: -1000,
            y: 200,
            width: 0,
            height: 40,
        };
        assert_eq!(screen_rect_to_image(&empty, &monitor, 960, 540), None);
    }
}
