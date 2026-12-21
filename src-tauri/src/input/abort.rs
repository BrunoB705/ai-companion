use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

const DOUBLE_ESCAPE_WINDOW_MS: u64 = 1000;
const MAX_MOUSE_DEVIATION_SQ: i128 = 40 * 40;

#[derive(Debug, Default)]
struct AbortState {
    aborted: AtomicBool,
    last_escape_ms: Mutex<Option<u64>>,
}

#[derive(Debug, Clone, Default)]
pub struct AbortMonitor {
    inner: Arc<AbortState>,
}

impl AbortMonitor {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn reset(&self) {
        self.inner.aborted.store(false, Ordering::SeqCst);
        let mut guard = self
            .inner
            .last_escape_ms
            .lock()
            .unwrap_or_else(|err| err.into_inner());
        *guard = None;
    }

    pub fn trigger(&self) {
        self.inner.aborted.store(true, Ordering::SeqCst);
    }

    pub fn is_aborted(&self) -> bool {
        self.inner.aborted.load(Ordering::SeqCst)
    }

    pub fn record_escape_press(&self, now_ms: u64) -> bool {
        let mut guard = self
            .inner
            .last_escape_ms
            .lock()
            .unwrap_or_else(|err| err.into_inner());
        if let Some(prev) = *guard {
            if now_ms.saturating_sub(prev) < DOUBLE_ESCAPE_WINDOW_MS {
                *guard = None;
                self.trigger();
                return true;
            }
        }
        *guard = Some(now_ms);
        false
    }

    pub fn check_mouse_deviation(&self, expected: (i32, i32), actual: (i32, i32)) -> bool {
        let dx = i128::from(actual.0) - i128::from(expected.0);
        let dy = i128::from(actual.1) - i128::from(expected.1);
        if dx * dx + dy * dy > MAX_MOUSE_DEVIATION_SQ {
            self.trigger();
            true
        } else {
            false
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn double_escape_within_1000ms_triggers_abort() {
        let abort = AbortMonitor::new();
        assert!(!abort.record_escape_press(1000));
        assert!(!abort.is_aborted());
        assert!(abort.record_escape_press(1800));
        assert!(abort.is_aborted());

        abort.reset();
        assert!(!abort.is_aborted());
        assert!(!abort.record_escape_press(2000));
        assert!(!abort.record_escape_press(3500));
        assert!(!abort.is_aborted());
    }

    #[test]
    fn double_escape_handles_exact_boundary_and_zero_timestamp() {
        let abort = AbortMonitor::new();
        assert!(!abort.record_escape_press(1000));
        // Exactly 1000ms apart is NOT strictly < 1000ms.
        assert!(!abort.record_escape_press(2000));
        assert!(!abort.is_aborted());

        abort.reset();
        assert!(!abort.record_escape_press(0));
        assert!(abort.record_escape_press(500));
        assert!(abort.is_aborted());
    }

    #[test]
    fn physical_mouse_deviation_over_40px_triggers_abort() {
        let abort = AbortMonitor::new();
        assert!(!abort.check_mouse_deviation((500, 500), (510, 510)));
        assert!(!abort.is_aborted());
        assert!(abort.check_mouse_deviation((500, 500), (550, 500)));
        assert!(abort.is_aborted());
    }

    #[test]
    fn mouse_deviation_boundary_and_extreme_coords() {
        let abort = AbortMonitor::new();
        assert!(!abort.check_mouse_deviation((500, 500), (540, 500)));
        assert!(!abort.is_aborted());
        assert!(abort.check_mouse_deviation((500, 500), (541, 500)));
        assert!(abort.is_aborted());

        abort.reset();
        let clone = abort.clone();
        assert!(clone.check_mouse_deviation((i32::MIN, 0), (i32::MAX, 0)));
        assert!(abort.is_aborted());
    }
}
