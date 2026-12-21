use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use uuid::Uuid;

const MAX_LOG_BYTES: u64 = 5 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TurnLatencyRecord {
    pub timestamp_unix_ms: u64,
    pub turn_id: String,
    pub mode: String,
    pub model_id: String,
    pub stt_ms: Option<u64>,
    pub context_ms: Option<u64>,
    pub cache_hit: bool,
    pub llm_ttft_ms: Option<u64>,
    pub llm_total_ms: Option<u64>,
    pub first_sentence_ms: Option<u64>,
    pub tts_synth_first_ms: Option<u64>,
    pub time_to_first_audio_ms: Option<u64>,
    pub cancelled: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LatencyPercentiles {
    pub count: usize,
    pub p50_ms: u64,
    pub p95_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LatencySummary {
    pub total_turns: usize,
    pub cancelled_turns: usize,
    pub cache_hits: usize,
    pub stt: LatencyPercentiles,
    pub context: LatencyPercentiles,
    pub llm_ttft: LatencyPercentiles,
    pub llm_total: LatencyPercentiles,
    pub first_sentence: LatencyPercentiles,
    pub tts_synth_first: LatencyPercentiles,
    pub time_to_first_audio: LatencyPercentiles,
}

struct TrackerInner {
    record: TurnLatencyRecord,
    t_eot: Instant,
    t_llm_start: Option<Instant>,
    t_first_sentence: Option<Instant>,
}

pub struct TurnLatencyTracker {
    inner: Mutex<TrackerInner>,
}

impl TurnLatencyTracker {
    pub fn new(mode: &str, model_id: &str, t_eot: Instant) -> Arc<Self> {
        let timestamp_unix_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_millis() as u64)
            .unwrap_or(0);

        Arc::new(Self {
            inner: Mutex::new(TrackerInner {
                record: TurnLatencyRecord {
                    timestamp_unix_ms,
                    turn_id: Uuid::new_v4().to_string(),
                    mode: mode.to_string(),
                    model_id: model_id.to_string(),
                    stt_ms: None,
                    context_ms: None,
                    cache_hit: false,
                    llm_ttft_ms: None,
                    llm_total_ms: None,
                    first_sentence_ms: None,
                    tts_synth_first_ms: None,
                    time_to_first_audio_ms: None,
                    cancelled: false,
                },
                t_eot,
                t_llm_start: None,
                t_first_sentence: None,
            }),
        })
    }

    pub fn default_log_path() -> PathBuf {
        std::env::var_os("LOCALAPPDATA")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("."))
            .join("ai-companion")
            .join("logs")
            .join("latency.jsonl")
    }

    pub fn set_stt_ms(&self, ms: u64) {
        lock_unpoisoned(&self.inner).record.stt_ms = Some(ms);
    }

    pub fn record_context(&self, elapsed_ms: u64, cache_hit: bool) {
        let mut inner = lock_unpoisoned(&self.inner);
        if inner.record.context_ms.is_none() {
            inner.record.context_ms = Some(elapsed_ms);
            inner.record.cache_hit = cache_hit;
        }
    }

    pub fn mark_llm_start(&self) {
        let mut inner = lock_unpoisoned(&self.inner);
        if inner.t_llm_start.is_none() {
            inner.t_llm_start = Some(Instant::now());
        }
    }

    pub fn record_llm_first_token(&self) {
        let now = Instant::now();
        let mut inner = lock_unpoisoned(&self.inner);
        if inner.record.llm_ttft_ms.is_none() {
            let start = inner.t_llm_start.unwrap_or(inner.t_eot);
            inner.record.llm_ttft_ms = Some(now.saturating_duration_since(start).as_millis() as u64);
        }
    }

    pub fn record_first_sentence(&self) {
        let now = Instant::now();
        let mut inner = lock_unpoisoned(&self.inner);
        if inner.record.first_sentence_ms.is_none() {
            let start = inner.t_llm_start.unwrap_or(inner.t_eot);
            inner.record.first_sentence_ms =
                Some(now.saturating_duration_since(start).as_millis() as u64);
            inner.t_first_sentence = Some(now);
        }
    }

    pub fn record_first_audio(&self) {
        let now = Instant::now();
        let mut inner = lock_unpoisoned(&self.inner);
        if inner.record.time_to_first_audio_ms.is_none() {
            inner.record.time_to_first_audio_ms =
                Some(now.saturating_duration_since(inner.t_eot).as_millis() as u64);
            if let Some(t_sent) = inner.t_first_sentence {
                inner.record.tts_synth_first_ms =
                    Some(now.saturating_duration_since(t_sent).as_millis() as u64);
            }
        }
    }

    pub fn record_llm_done(&self) {
        let now = Instant::now();
        let mut inner = lock_unpoisoned(&self.inner);
        if let Some(start) = inner.t_llm_start {
            let total = now.saturating_duration_since(start).as_millis() as u64;
            inner.record.llm_total_ms = Some(total);
        }
    }

    pub fn mark_cancelled(&self) {
        lock_unpoisoned(&self.inner).record.cancelled = true;
    }

    pub fn snapshot(&self) -> TurnLatencyRecord {
        lock_unpoisoned(&self.inner).record.clone()
    }

    pub fn append_jsonl(&self, path: &Path) -> std::io::Result<()> {
        let record = self.snapshot();
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() {
                fs::create_dir_all(parent)?;
            }
        }

        if let Ok(meta) = fs::metadata(path) {
            if meta.len() >= MAX_LOG_BYTES {
                let mut rotated_os = path.as_os_str().to_os_string();
                rotated_os.push(".1");
                let rotated = PathBuf::from(rotated_os);
                let _ = fs::remove_file(&rotated);
                let _ = fs::rename(path, &rotated);
            }
        }

        let mut line = serde_json::to_vec(&record)
            .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
        line.push(b'\n');

        let mut file = OpenOptions::new().create(true).append(true).open(path)?;
        file.write_all(&line)?;
        Ok(())
    }
}

pub fn read_jsonl(path: &Path) -> Vec<TurnLatencyRecord> {
    let Ok(content) = fs::read_to_string(path) else {
        return Vec::new();
    };
    content
        .lines()
        .filter(|line| !line.trim().is_empty())
        .filter_map(|line| serde_json::from_str::<TurnLatencyRecord>(line).ok())
        .collect()
}

pub fn compute_summary(records: &[TurnLatencyRecord]) -> LatencySummary {
    let total_turns = records.len();
    let cancelled_turns = records.iter().filter(|r| r.cancelled).count();
    let cache_hits = records.iter().filter(|r| r.cache_hit).count();

    let stt_vals: Vec<u64> = records.iter().filter_map(|r| r.stt_ms).collect();
    let context_vals: Vec<u64> = records.iter().filter_map(|r| r.context_ms).collect();
    let ttft_vals: Vec<u64> = records.iter().filter_map(|r| r.llm_ttft_ms).collect();
    let llm_total_vals: Vec<u64> = records.iter().filter_map(|r| r.llm_total_ms).collect();
    let first_sent_vals: Vec<u64> = records.iter().filter_map(|r| r.first_sentence_ms).collect();
    let tts_first_vals: Vec<u64> = records.iter().filter_map(|r| r.tts_synth_first_ms).collect();
    let ttfa_vals: Vec<u64> = records
        .iter()
        .filter_map(|r| r.time_to_first_audio_ms)
        .collect();

    LatencySummary {
        total_turns,
        cancelled_turns,
        cache_hits,
        stt: compute_percentiles(&stt_vals),
        context: compute_percentiles(&context_vals),
        llm_ttft: compute_percentiles(&ttft_vals),
        llm_total: compute_percentiles(&llm_total_vals),
        first_sentence: compute_percentiles(&first_sent_vals),
        tts_synth_first: compute_percentiles(&tts_first_vals),
        time_to_first_audio: compute_percentiles(&ttfa_vals),
    }
}

fn compute_percentiles(values: &[u64]) -> LatencyPercentiles {
    if values.is_empty() {
        return LatencyPercentiles::default();
    }
    let mut sorted = values.to_vec();
    sorted.sort_unstable();
    let n = sorted.len();
    let p50_ms = percentile_nearest_rank(&sorted, 50);
    let p95_ms = percentile_nearest_rank(&sorted, 95);
    LatencyPercentiles {
        count: n,
        p50_ms,
        p95_ms,
    }
}

fn percentile_nearest_rank(sorted: &[u64], pct: usize) -> u64 {
    let n = sorted.len();
    let rank = (n * pct).div_ceil(100).max(1);
    sorted[(rank - 1).min(n - 1)]
}

fn lock_unpoisoned<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|err| err.into_inner())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    fn make_record(ttfa: Option<u64>, stt: Option<u64>, cancelled: bool, cache_hit: bool) -> TurnLatencyRecord {
        TurnLatencyRecord {
            timestamp_unix_ms: 1,
            turn_id: "t".into(),
            mode: "ptt".into(),
            model_id: "deepseek-v4.1-flash".into(),
            stt_ms: stt,
            context_ms: Some(120),
            cache_hit,
            llm_ttft_ms: Some(300),
            llm_total_ms: Some(900),
            first_sentence_ms: Some(450),
            tts_synth_first_ms: Some(80),
            time_to_first_audio_ms: ttfa,
            cancelled,
        }
    }

    #[test]
    fn compute_summary_handles_0_1_10_and_20_records() {
        let empty = compute_summary(&[]);
        assert_eq!(empty.total_turns, 0);
        assert_eq!(empty.time_to_first_audio, LatencyPercentiles::default());

        let one = compute_summary(&[make_record(Some(420), Some(180), false, true)]);
        assert_eq!(one.total_turns, 1);
        assert_eq!(one.cache_hits, 1);
        assert_eq!(one.cancelled_turns, 0);
        assert_eq!(
            one.time_to_first_audio,
            LatencyPercentiles {
                count: 1,
                p50_ms: 420,
                p95_ms: 420,
            }
        );

        let ten_records: Vec<_> = (1..=10)
            .map(|i| make_record(Some(i * 100), None, i == 10, false))
            .collect();
        let ten = compute_summary(&ten_records);
        assert_eq!(ten.total_turns, 10);
        assert_eq!(ten.cancelled_turns, 1);
        assert_eq!(ten.time_to_first_audio.count, 10);
        assert_eq!(ten.time_to_first_audio.p50_ms, 500);
        assert_eq!(ten.time_to_first_audio.p95_ms, 1000);
        assert_eq!(ten.stt.count, 0);

        let twenty_records: Vec<_> = (1..=20)
            .rev()
            .map(|i| make_record(Some(i * 50), Some(i * 10), false, i % 2 == 0))
            .collect();
        let twenty = compute_summary(&twenty_records);
        assert_eq!(twenty.total_turns, 20);
        assert_eq!(twenty.cache_hits, 10);
        assert_eq!(twenty.time_to_first_audio.p50_ms, 500); // rank 10 -> 10 * 50
        assert_eq!(twenty.time_to_first_audio.p95_ms, 950); // rank 19 -> 19 * 50
        assert_eq!(twenty.stt.p50_ms, 100);
        assert_eq!(twenty.stt.p95_ms, 190);
    }

    #[test]
    fn tracker_milestones_are_idempotent() {
        let t0 = Instant::now() - Duration::from_millis(50);
        let tracker = TurnLatencyTracker::new("ptt", "deepseek-v4.1-flash", t0);
        tracker.set_stt_ms(120);
        tracker.record_context(80, false);
        tracker.record_context(999, true);
        tracker.mark_llm_start();
        std::thread::sleep(Duration::from_millis(5));
        tracker.record_llm_first_token();
        let snap1 = tracker.snapshot();
        std::thread::sleep(Duration::from_millis(10));
        tracker.record_llm_first_token();
        assert_eq!(tracker.snapshot().llm_ttft_ms, snap1.llm_ttft_ms);
        assert_eq!(tracker.snapshot().context_ms, Some(80));
        assert!(!tracker.snapshot().cache_hit);

        tracker.record_first_sentence();
        let first_sent = tracker.snapshot().first_sentence_ms;
        assert!(first_sent.is_some());
        std::thread::sleep(Duration::from_millis(10));
        tracker.record_first_sentence();
        assert_eq!(tracker.snapshot().first_sentence_ms, first_sent);

        tracker.record_first_audio();
        let snap_audio = tracker.snapshot();
        assert!(snap_audio.time_to_first_audio_ms.unwrap() >= 50);
        assert!(snap_audio.tts_synth_first_ms.is_some());
        std::thread::sleep(Duration::from_millis(10));
        tracker.record_first_audio();
        assert_eq!(
            tracker.snapshot().time_to_first_audio_ms,
            snap_audio.time_to_first_audio_ms
        );
        assert_eq!(
            tracker.snapshot().tts_synth_first_ms,
            snap_audio.tts_synth_first_ms
        );

        tracker.record_llm_done();
        assert!(tracker.snapshot().llm_total_ms.is_some());
        tracker.mark_cancelled();
        assert!(tracker.snapshot().cancelled);
    }

    #[test]
    fn jsonl_roundtrip_and_skips_invalid_lines() {
        let dir = tempfile::tempdir().unwrap();
        let log_path = dir.path().join("logs").join("latency.jsonl");

        let t1 = TurnLatencyTracker::new("ptt", "m1", Instant::now());
        t1.set_stt_ms(210);
        t1.record_context(50, true);
        t1.append_jsonl(&log_path).unwrap();

        let mut f = OpenOptions::new().append(true).open(&log_path).unwrap();
        writeln!(f, "{{corrupt-json-line").unwrap();

        let t2 = TurnLatencyTracker::new("text", "m2", Instant::now());
        t2.record_context(300, false);
        t2.mark_cancelled();
        t2.append_jsonl(&log_path).unwrap();

        let records = read_jsonl(&log_path);
        assert_eq!(records.len(), 2);
        assert_eq!(records[0].mode, "ptt");
        assert_eq!(records[0].stt_ms, Some(210));
        assert!(records[0].cache_hit);
        assert_eq!(records[1].mode, "text");
        assert!(records[1].cancelled);
    }
}
