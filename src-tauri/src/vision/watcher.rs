use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, RwLock};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use image::imageops::FilterType;
use image::ImageFormat;

use crate::agent::prompts::format_ui_elements_context;
use crate::vision::{
    render_set_of_mark, CapturedScreen, ScreenCapture, UiAutomationReader, UiSnapshot,
};

const WINDOW_POLL_INTERVAL: Duration = Duration::from_millis(250);
const VISUAL_POLL_INTERVAL: Duration = Duration::from_millis(1500);
const DHASH_CHANGE_THRESHOLD: u32 = 12;

#[derive(Debug, Clone)]
pub struct PreparedObservation {
    pub screen: CapturedScreen,
    pub snapshot: UiSnapshot,
    pub image_base64: String,
    pub ui_context: String,
    pub from_cache: bool,
}

#[derive(Debug, Clone)]
struct CachedObservation {
    obs: PreparedObservation,
    captured_at: Instant,
    target_hwnd: isize,
    window_title: String,
    dhash: Option<[u64; 4]>,
}

pub fn encode_base64(input: &[u8]) -> String {
    const TABLE: &[u8; 64] =
        b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    for chunk in input.chunks(3) {
        let b0 = u32::from(chunk[0]);
        let b1 = if chunk.len() > 1 { u32::from(chunk[1]) } else { 0 };
        let b2 = if chunk.len() > 2 { u32::from(chunk[2]) } else { 0 };
        let triple = (b0 << 16) | (b1 << 8) | b2;

        out.push(TABLE[((triple >> 18) & 0x3F) as usize] as char);
        out.push(TABLE[((triple >> 12) & 0x3F) as usize] as char);
        if chunk.len() > 1 {
            out.push(TABLE[((triple >> 6) & 0x3F) as usize] as char);
        } else {
            out.push('=');
        }
        if chunk.len() > 2 {
            out.push(TABLE[(triple & 0x3F) as usize] as char);
        } else {
            out.push('=');
        }
    }
    out
}

/// Calcula un dHash perceptual de 16×16 (256 bits) a partir de una imagen JPEG.
pub fn compute_dhash_16x16(jpeg_bytes: &[u8]) -> Option<[u64; 4]> {
    let img = image::load_from_memory_with_format(jpeg_bytes, ImageFormat::Jpeg).ok()?;
    let gray = img
        .resize_exact(17, 16, FilterType::Triangle)
        .to_luma8();

    let mut hash = [0_u64; 4];
    for y in 0..16_u32 {
        for x in 0..16_u32 {
            let left = gray.get_pixel(x, y)[0];
            let right = gray.get_pixel(x + 1, y)[0];
            if left > right {
                let bit = (y * 16 + x) as usize;
                hash[bit / 64] |= 1_u64 << (bit % 64);
            }
        }
    }
    Some(hash)
}

pub fn hamming_distance(a: &[u64; 4], b: &[u64; 4]) -> u32 {
    (0..4).map(|i| (a[i] ^ b[i]).count_ones()).sum()
}

pub(crate) fn build_prepared_observation(
    screen: CapturedScreen,
    snapshot: UiSnapshot,
    from_cache: bool,
) -> PreparedObservation {
    let image_bytes = if !snapshot.elements.is_empty() {
        render_set_of_mark(&screen.jpeg_bytes, &snapshot.elements, &screen.monitor)
            .unwrap_or_else(|_| screen.jpeg_bytes.clone())
    } else {
        screen.jpeg_bytes.clone()
    };
    let image_base64 = encode_base64(&image_bytes);
    let ui_context = format_ui_elements_context(&snapshot.elements, &snapshot.window_title);

    PreparedObservation {
        screen,
        snapshot,
        image_base64,
        ui_context,
        from_cache,
    }
}

pub struct ScreenContextWatcher {
    screen: Arc<dyn ScreenCapture>,
    uia: Arc<dyn UiAutomationReader>,
    exclude_pid: u32,
    window_info_fn: Arc<dyn Fn(u32) -> Option<(isize, String)> + Send + Sync>,
    cache: Arc<RwLock<Option<CachedObservation>>>,
    enabled: Arc<AtomicBool>,
    stop_flag: Arc<AtomicBool>,
    handle: Mutex<Option<JoinHandle<()>>>,
}

impl ScreenContextWatcher {
    pub fn new(
        screen: Arc<dyn ScreenCapture>,
        uia: Arc<dyn UiAutomationReader>,
        exclude_pid: u32,
    ) -> Self {
        Self::with_window_info_fn(
            screen,
            uia,
            exclude_pid,
            Arc::new(crate::vision::uia::current_target_window_info),
        )
    }

    pub fn with_window_info_fn(
        screen: Arc<dyn ScreenCapture>,
        uia: Arc<dyn UiAutomationReader>,
        exclude_pid: u32,
        window_info_fn: Arc<dyn Fn(u32) -> Option<(isize, String)> + Send + Sync>,
    ) -> Self {
        Self {
            screen,
            uia,
            exclude_pid,
            window_info_fn,
            cache: Arc::new(RwLock::new(None)),
            enabled: Arc::new(AtomicBool::new(true)),
            stop_flag: Arc::new(AtomicBool::new(false)),
            handle: Mutex::new(None),
        }
    }

    pub fn set_enabled(&self, enabled: bool) {
        self.enabled.store(enabled, Ordering::SeqCst);
        if !enabled {
            self.invalidate();
        }
    }

    pub fn start(&self) {
        let mut guard = lock_unpoisoned(&self.handle);
        if guard.is_some() {
            return;
        }
        self.stop_flag.store(false, Ordering::SeqCst);

        let screen = Arc::clone(&self.screen);
        let uia = Arc::clone(&self.uia);
        let exclude_pid = self.exclude_pid;
        let window_info_fn = Arc::clone(&self.window_info_fn);
        let cache = Arc::clone(&self.cache);
        let enabled = Arc::clone(&self.enabled);
        let stop_flag = Arc::clone(&self.stop_flag);

        let thread = thread::Builder::new()
            .name("ai-companion-screen-watcher".into())
            .spawn(move || {
                let mut last_visual_check = Instant::now() - VISUAL_POLL_INTERVAL;
                while !stop_flag.load(Ordering::SeqCst) {
                    if !enabled.load(Ordering::SeqCst) {
                        thread::sleep(WINDOW_POLL_INTERVAL);
                        continue;
                    }

                    let Some((hwnd, title)) = window_info_fn(exclude_pid) else {
                        thread::sleep(WINDOW_POLL_INTERVAL);
                        continue;
                    };

                    let (needs_full, prev_dhash) = {
                        let guard = read_unpoisoned(&cache);
                        match guard.as_ref() {
                            None => (true, None),
                            Some(entry) if entry.target_hwnd != hwnd || entry.window_title != title => {
                                (true, None)
                            }
                            Some(entry) => (false, entry.dhash),
                        }
                    };

                    if needs_full {
                        if let Ok(captured) = screen.capture_active_monitor() {
                            let dhash = compute_dhash_16x16(&captured.jpeg_bytes);
                            if let Ok(snapshot) =
                                uia.read_foreground_window(exclude_pid, &captured.monitor)
                            {
                                let obs = build_prepared_observation(captured, snapshot, false);
                                let mut w = write_unpoisoned(&cache);
                                *w = Some(CachedObservation {
                                    obs,
                                    captured_at: Instant::now(),
                                    target_hwnd: hwnd,
                                    window_title: title,
                                    dhash,
                                });
                            }
                        }
                        last_visual_check = Instant::now();
                    } else if last_visual_check.elapsed() >= VISUAL_POLL_INTERVAL {
                        last_visual_check = Instant::now();
                        if let Ok(captured) = screen.capture_active_monitor() {
                            let new_dhash = compute_dhash_16x16(&captured.jpeg_bytes);
                            let visually_changed = match (prev_dhash, new_dhash) {
                                (Some(a), Some(b)) => hamming_distance(&a, &b) >= DHASH_CHANGE_THRESHOLD,
                                _ => true,
                            };
                            if visually_changed {
                                if let Ok(snapshot) =
                                    uia.read_foreground_window(exclude_pid, &captured.monitor)
                                {
                                    let obs =
                                        build_prepared_observation(captured, snapshot, false);
                                    let mut w = write_unpoisoned(&cache);
                                    *w = Some(CachedObservation {
                                        obs,
                                        captured_at: Instant::now(),
                                        target_hwnd: hwnd,
                                        window_title: title,
                                        dhash: new_dhash,
                                    });
                                }
                            } else {
                                // Sin cambio visual significativo: extender vigencia sin re-ejecutar UIA.
                                let mut w = write_unpoisoned(&cache);
                                if let Some(entry) = w.as_mut() {
                                    if entry.target_hwnd == hwnd {
                                        entry.captured_at = Instant::now();
                                    }
                                }
                            }
                        }
                    }

                    thread::sleep(WINDOW_POLL_INTERVAL);
                }
            });

        if let Ok(jh) = thread {
            *guard = Some(jh);
        }
    }

    pub fn stop(&self) {
        self.stop_flag.store(true, Ordering::SeqCst);
        if let Some(handle) = lock_unpoisoned(&self.handle).take() {
            let _ = handle.join();
        }
    }

    pub fn get_fresh(&self, max_age: Duration) -> Option<PreparedObservation> {
        let (current_hwnd, _) = (self.window_info_fn)(self.exclude_pid)?;
        let guard = read_unpoisoned(&self.cache);
        let entry = guard.as_ref()?;
        if entry.target_hwnd != current_hwnd || entry.captured_at.elapsed() > max_age {
            return None;
        }
        let mut obs = entry.obs.clone();
        obs.from_cache = true;
        Some(obs)
    }

    pub fn update_cache(&self, obs: PreparedObservation, target_hwnd: isize, window_title: String) {
        let dhash = compute_dhash_16x16(&obs.screen.jpeg_bytes);
        let mut guard = write_unpoisoned(&self.cache);
        *guard = Some(CachedObservation {
            obs,
            captured_at: Instant::now(),
            target_hwnd,
            window_title,
            dhash,
        });
    }

    pub fn invalidate(&self) {
        *write_unpoisoned(&self.cache) = None;
    }

    pub fn current_window_info(&self) -> Option<(isize, String)> {
        (self.window_info_fn)(self.exclude_pid)
    }
}

impl Drop for ScreenContextWatcher {
    fn drop(&mut self) {
        self.stop();
    }
}

fn lock_unpoisoned<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|err| err.into_inner())
}

fn read_unpoisoned<T>(lock: &RwLock<T>) -> std::sync::RwLockReadGuard<'_, T> {
    lock.read().unwrap_or_else(|err| err.into_inner())
}

fn write_unpoisoned<T>(lock: &RwLock<T>) -> std::sync::RwLockWriteGuard<'_, T> {
    lock.write().unwrap_or_else(|err| err.into_inner())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::vision::{MonitorGeometry, VisionError};
    use image::codecs::jpeg::JpegEncoder;
    use image::{Rgb, RgbImage};

    fn make_jpeg_pattern(dark_left: bool) -> Vec<u8> {
        let mut img = RgbImage::new(64, 32);
        for y in 0..32 {
            for x in 0..64 {
                let left_half = x < 32;
                let v = if left_half == dark_left {
                    ((x * 3) as u8).saturating_add(10)
                } else {
                    240_u8.saturating_sub((y * 2) as u8)
                };
                img.put_pixel(x, y, Rgb([v, v, v]));
            }
        }
        let mut out = Vec::new();
        JpegEncoder::new_with_quality(&mut out, 85)
            .encode_image(&img)
            .unwrap();
        out
    }

    struct DummyScreen;
    impl ScreenCapture for DummyScreen {
        fn capture_active_monitor(&self) -> Result<CapturedScreen, VisionError> {
            Ok(CapturedScreen {
                jpeg_bytes: make_jpeg_pattern(true),
                image_width: 64,
                image_height: 32,
                monitor: MonitorGeometry {
                    origin_x: 0,
                    origin_y: 0,
                    physical_width: 64,
                    physical_height: 32,
                    dpi_scale: 1.0,
                },
            })
        }
    }

    struct DummyUia;
    impl UiAutomationReader for DummyUia {
        fn read_foreground_window(
            &self,
            _exclude_pid: u32,
            _monitor: &MonitorGeometry,
        ) -> Result<UiSnapshot, VisionError> {
            Ok(UiSnapshot {
                window_title: "Test".into(),
                is_elevated: false,
                elements: vec![],
                focused_is_password: false,
            })
        }
    }

    #[test]
    fn dhash_and_hamming_distance_distinguish_identical_vs_changed_images() {
        let a = make_jpeg_pattern(true);
        let b = make_jpeg_pattern(true);
        let c = make_jpeg_pattern(false);

        let ha = compute_dhash_16x16(&a).unwrap();
        let hb = compute_dhash_16x16(&b).unwrap();
        let hc = compute_dhash_16x16(&c).unwrap();

        assert_eq!(hamming_distance(&ha, &hb), 0);
        assert!(hamming_distance(&ha, &hc) >= DHASH_CHANGE_THRESHOLD);
    }

    #[test]
    fn watcher_cache_honors_ttl_hwnd_change_and_invalidation() {
        let active_hwnd = Arc::new(Mutex::new((100_isize, "WinA".to_string())));
        let hwnd_ref = Arc::clone(&active_hwnd);
        let watcher = ScreenContextWatcher::with_window_info_fn(
            Arc::new(DummyScreen),
            Arc::new(DummyUia),
            999,
            Arc::new(move |_| Some(hwnd_ref.lock().unwrap().clone())),
        );

        assert!(watcher.get_fresh(Duration::from_secs(5)).is_none());

        let obs = build_prepared_observation(
            DummyScreen.capture_active_monitor().unwrap(),
            UiSnapshot {
                window_title: "WinA".into(),
                is_elevated: false,
                elements: vec![],
                focused_is_password: false,
            },
            false,
        );
        watcher.update_cache(obs, 100, "WinA".into());

        let hit = watcher.get_fresh(Duration::from_secs(5)).expect("cache hit");
        assert!(hit.from_cache);

        // TTL expirado -> miss.
        std::thread::sleep(Duration::from_millis(15));
        assert!(watcher.get_fresh(Duration::from_millis(1)).is_none());

        // Cambio de hwnd -> miss.
        *active_hwnd.lock().unwrap() = (200, "WinB".into());
        assert!(watcher.get_fresh(Duration::from_secs(5)).is_none());

        // Invalidación manual -> miss incluso volviendo al hwnd original.
        *active_hwnd.lock().unwrap() = (100, "WinA".into());
        watcher.invalidate();
        assert!(watcher.get_fresh(Duration::from_secs(5)).is_none());
    }
}
