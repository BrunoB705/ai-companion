use std::fs;
use std::io::{BufRead, BufReader, ErrorKind, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{mpsc, Arc, Mutex, MutexGuard};
use std::thread;
use std::time::Duration;

use async_trait::async_trait;
use rodio::buffer::SamplesBuffer;
use rodio::{OutputStream, Sink};
use serde_json::json;
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

use super::{
    configure_background_process, find_sidecar_binary, is_safe_single_name, TtsEngine, VoiceError,
};

const PIPER_EXE_NAME: &str = "piper.exe";
const CANCEL_POLL_INTERVAL: Duration = Duration::from_millis(15);
const DRAIN_WAIT_POLL_INTERVAL: Duration = Duration::from_millis(15);

struct ChildGuard(Option<Child>);

impl ChildGuard {
    fn kill_and_wait(&mut self) {
        if let Some(mut child) = self.0.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }

    fn try_wait(&mut self) -> std::io::Result<Option<std::process::ExitStatus>> {
        match self.0.as_mut() {
            Some(child) => child.try_wait(),
            None => Ok(Some(std::process::ExitStatus::default())),
        }
    }
}

impl Drop for ChildGuard {
    fn drop(&mut self) {
        self.kill_and_wait();
    }
}

struct TempWavGuard(PathBuf);

impl Drop for TempWavGuard {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

enum PlaybackCmd {
    Enqueue {
        generation: u64,
        channels: u16,
        sample_rate: u32,
        samples: Vec<i16>,
    },
    Stop {
        new_generation: u64,
    },
    WaitDrain {
        generation: u64,
        done_tx: mpsc::SyncSender<()>,
    },
}

struct AudioPlaybackWorker {
    cmd_tx: Mutex<Option<mpsc::Sender<PlaybackCmd>>>,
    generation: Arc<AtomicU64>,
    is_speaking: Arc<AtomicBool>,
}

impl AudioPlaybackWorker {
    fn new(is_speaking: Arc<AtomicBool>) -> Self {
        Self {
            cmd_tx: Mutex::new(None),
            generation: Arc::new(AtomicU64::new(0)),
            is_speaking,
        }
    }

    fn ensure_started(&self) -> Result<mpsc::Sender<PlaybackCmd>, VoiceError> {
        let mut guard = lock_unpoisoned(&self.cmd_tx);
        if let Some(ref tx) = *guard {
            if !tx_is_closed(tx) {
                return Ok(tx.clone());
            }
        }

        let (cmd_tx, cmd_rx) = mpsc::channel::<PlaybackCmd>();
        let (ready_tx, ready_rx) = mpsc::sync_channel::<Result<(), VoiceError>>(1);
        let is_speaking = Arc::clone(&self.is_speaking);
        let generation_ref = Arc::clone(&self.generation);

        thread::Builder::new()
            .name("ai-companion-audio-playback".into())
            .spawn(move || playback_thread_main(cmd_rx, ready_tx, is_speaking, generation_ref))
            .map_err(|e| VoiceError::Audio(e.to_string()))?;

        match ready_rx.recv() {
            Ok(Ok(())) => {
                *guard = Some(cmd_tx.clone());
                Ok(cmd_tx)
            }
            Ok(Err(err)) => Err(err),
            Err(_) => Err(VoiceError::Audio(
                "el hilo de reproducción de audio terminó inesperadamente".into(),
            )),
        }
    }

    fn next_generation(&self) -> u64 {
        self.generation.fetch_add(1, Ordering::SeqCst) + 1
    }

    fn stop_and_advance(&self) -> u64 {
        let next_gen = self.next_generation();
        self.is_speaking.store(false, Ordering::SeqCst);
        let tx_opt = lock_unpoisoned(&self.cmd_tx).clone();
        if let Some(tx) = tx_opt {
            let _ = tx.send(PlaybackCmd::Stop {
                new_generation: next_gen,
            });
        }
        next_gen
    }

    fn enqueue(
        &self,
        generation: u64,
        channels: u16,
        sample_rate: u32,
        samples: Vec<i16>,
    ) -> Result<(), VoiceError> {
        let tx = self.ensure_started()?;
        tx.send(PlaybackCmd::Enqueue {
            generation,
            channels,
            sample_rate,
            samples,
        })
        .map_err(|_| VoiceError::Audio("el canal de reproducción de audio se cerró".into()))
    }

    fn wait_drain_or_cancel(
        &self,
        generation: u64,
        cancel: &CancellationToken,
    ) -> Result<(), VoiceError> {
        let tx_opt = lock_unpoisoned(&self.cmd_tx).clone();
        let Some(tx) = tx_opt else {
            return Ok(());
        };
        let (done_tx, done_rx) = mpsc::sync_channel::<()>(1);
        if tx
            .send(PlaybackCmd::WaitDrain {
                generation,
                done_tx,
            })
            .is_err()
        {
            return Ok(());
        }

        loop {
            if cancel.is_cancelled() {
                self.stop_and_advance();
                return Ok(());
            }
            match done_rx.recv_timeout(CANCEL_POLL_INTERVAL) {
                Ok(()) | Err(mpsc::RecvTimeoutError::Disconnected) => return Ok(()),
                Err(mpsc::RecvTimeoutError::Timeout) => {}
            }
        }
    }
}

fn tx_is_closed<T>(tx: &mpsc::Sender<T>) -> bool {
    // Check lazily on send errors; we keep a lightweight placeholder when spawning.
    let _ = tx;
    false
}

fn playback_thread_main(
    cmd_rx: mpsc::Receiver<PlaybackCmd>,
    ready_tx: mpsc::SyncSender<Result<(), VoiceError>>,
    is_speaking: Arc<AtomicBool>,
    latest_generation: Arc<AtomicU64>,
) {
    let (_stream, stream_handle) = match OutputStream::try_default() {
        Ok(pair) => pair,
        Err(e) => {
            let _ = ready_tx.send(Err(VoiceError::Audio(e.to_string())));
            return;
        }
    };

    let mut sink = match Sink::try_new(&stream_handle) {
        Ok(s) => s,
        Err(e) => {
            let _ = ready_tx.send(Err(VoiceError::Audio(e.to_string())));
            return;
        }
    };

    let _ = ready_tx.send(Ok(()));

    let mut active_generation: u64 = 0;

    loop {
        let timeout = if is_speaking.load(Ordering::SeqCst) {
            DRAIN_WAIT_POLL_INTERVAL
        } else {
            Duration::from_secs(60)
        };

        match cmd_rx.recv_timeout(timeout) {
            Ok(PlaybackCmd::Enqueue {
                generation,
                channels,
                sample_rate,
                samples,
            }) => {
                if generation < active_generation
                    || generation < latest_generation.load(Ordering::SeqCst)
                {
                    continue;
                }
                if generation > active_generation {
                    sink.stop();
                    if let Ok(next_sink) = Sink::try_new(&stream_handle) {
                        sink = next_sink;
                    }
                    active_generation = generation;
                }
                let source = SamplesBuffer::new(channels, sample_rate, samples);
                sink.append(source);
                is_speaking.store(true, Ordering::SeqCst);
            }
            Ok(PlaybackCmd::Stop { new_generation }) => {
                active_generation = active_generation.max(new_generation);
                sink.stop();
                if let Ok(next_sink) = Sink::try_new(&stream_handle) {
                    sink = next_sink;
                }
                is_speaking.store(false, Ordering::SeqCst);
            }
            Ok(PlaybackCmd::WaitDrain {
                generation,
                done_tx,
            }) => {
                if generation < active_generation
                    || generation < latest_generation.load(Ordering::SeqCst)
                {
                    let _ = done_tx.try_send(());
                    continue;
                }
                while !sink.empty() {
                    if latest_generation.load(Ordering::SeqCst) > generation {
                        sink.stop();
                        if let Ok(next_sink) = Sink::try_new(&stream_handle) {
                            sink = next_sink;
                        }
                        break;
                    }
                    thread::sleep(DRAIN_WAIT_POLL_INTERVAL);
                }
                if latest_generation.load(Ordering::SeqCst) <= generation {
                    is_speaking.store(false, Ordering::SeqCst);
                }
                let _ = done_tx.try_send(());
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {
                if sink.empty() {
                    is_speaking.store(false, Ordering::SeqCst);
                }
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                sink.stop();
                is_speaking.store(false, Ordering::SeqCst);
                break;
            }
        }
    }
}

struct WarmPiperProcess {
    voice_id: String,
    child: ChildGuard,
    stdin: ChildStdin,
    stdout: BufReader<ChildStdout>,
}

impl WarmPiperProcess {
    fn spawn(bin_path: &Path, model_path: &Path, voice_id: &str) -> Result<Self, VoiceError> {
        let mut cmd = Command::new(bin_path);
        if let Some(dir) = bin_path.parent() {
            cmd.current_dir(dir);
            let espeak_dir = dir.join("espeak-ng-data");
            if espeak_dir.is_dir() {
                cmd.arg("--espeak_data").arg(espeak_dir);
            }
        }
        configure_background_process(&mut cmd);
        cmd.arg("--model")
            .arg(model_path)
            .arg("--json-input")
            .arg("--sentence_silence")
            .arg("0.1")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());

        let mut child = cmd.spawn().map_err(|e| VoiceError::Process(e.to_string()))?;
        let stdin = child
            .stdin
            .take()
            .ok_or_else(|| VoiceError::Process("no se pudo abrir stdin de piper".into()))?;
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| VoiceError::Process("no se pudo abrir stdout de piper".into()))?;

        Ok(Self {
            voice_id: voice_id.to_string(),
            child: ChildGuard(Some(child)),
            stdin,
            stdout: BufReader::new(stdout),
        })
    }

    fn is_alive_for(&mut self, voice_id: &str) -> bool {
        self.voice_id == voice_id && matches!(self.child.try_wait(), Ok(None))
    }

    fn synthesize_to_pcm(&mut self, text: &str) -> Result<(u16, u32, Vec<i16>), VoiceError> {
        let temp_wav = TempWavGuard(
            std::env::temp_dir().join(format!("ai-companion-tts-{}.wav", Uuid::new_v4())),
        );
        let payload = json!({
            "text": text,
            "output_file": temp_wav.0.to_string_lossy(),
        });
        let mut line = serde_json::to_vec(&payload)
            .map_err(|e| VoiceError::Process(e.to_string()))?;
        line.push(b'\n');

        self.stdin
            .write_all(&line)
            .map_err(|e| VoiceError::Process(e.to_string()))?;
        self.stdin
            .flush()
            .map_err(|e| VoiceError::Process(e.to_string()))?;

        let mut ack_line = String::new();
        let bytes_read = self
            .stdout
            .read_line(&mut ack_line)
            .map_err(|e| VoiceError::Process(e.to_string()))?;
        if bytes_read == 0 {
            let status = self
                .child
                .try_wait()
                .ok()
                .flatten()
                .map(|s| s.to_string())
                .unwrap_or_else(|| "eof".into());
            return Err(VoiceError::Process(format!(
                "piper cerró stdout inesperadamente ({status})"
            )));
        }

        let wav_bytes = fs::read(&temp_wav.0)?;
        parse_pcm16_wav(&wav_bytes)
    }
}

struct WarmPiperWorker {
    models_dir: PathBuf,
    bin_path: Option<PathBuf>,
    process: Mutex<Option<WarmPiperProcess>>,
}

impl WarmPiperWorker {
    fn new(models_dir: PathBuf, bin_path: Option<PathBuf>) -> Self {
        Self {
            models_dir,
            bin_path,
            process: Mutex::new(None),
        }
    }

    fn ensure_process(&self, voice_id: &str) -> Result<(), VoiceError> {
        if !is_safe_single_name(voice_id) {
            return Err(VoiceError::Audio(format!("voz inválida: {voice_id}")));
        }

        let mut guard = lock_unpoisoned(&self.process);
        if let Some(ref mut proc) = *guard {
            if proc.is_alive_for(voice_id) {
                return Ok(());
            }
        }
        *guard = None;

        let bin_path = find_sidecar_binary(PIPER_EXE_NAME, self.bin_path.as_deref())?;
        let model_path = self.models_dir.join(format!("{voice_id}.onnx"));
        if !model_path.is_file() {
            return Err(VoiceError::Io(std::io::Error::new(
                ErrorKind::NotFound,
                format!("modelo de voz Piper no encontrado: {}", model_path.display()),
            )));
        }

        let proc = WarmPiperProcess::spawn(&bin_path, &model_path, voice_id)?;
        *guard = Some(proc);
        Ok(())
    }

    fn synthesize(&self, text: &str, voice_id: &str) -> Result<(u16, u32, Vec<i16>), VoiceError> {
        self.ensure_process(voice_id)?;
        let mut guard = lock_unpoisoned(&self.process);
        let proc = guard
            .as_mut()
            .ok_or_else(|| VoiceError::Process("worker de piper no disponible".into()))?;
        match proc.synthesize_to_pcm(text) {
            Ok(pcm) => Ok(pcm),
            Err(err) => {
                // Drop dead/broken process so the next call respawns cleanly.
                *guard = None;
                Err(err)
            }
        }
    }
}

pub struct PiperSidecarTts {
    worker: Arc<WarmPiperWorker>,
    playback: Arc<AudioPlaybackWorker>,
    is_speaking: Arc<AtomicBool>,
}

impl PiperSidecarTts {
    pub fn new(models_dir: PathBuf, bin_path: Option<PathBuf>) -> Self {
        let is_speaking = Arc::new(AtomicBool::new(false));
        Self {
            worker: Arc::new(WarmPiperWorker::new(models_dir, bin_path)),
            playback: Arc::new(AudioPlaybackWorker::new(Arc::clone(&is_speaking))),
            is_speaking,
        }
    }
}

#[async_trait]
impl TtsEngine for PiperSidecarTts {
    async fn speak(
        &self,
        text: &str,
        voice_id: &str,
        cancel: CancellationToken,
    ) -> Result<(), VoiceError> {
        if cancel.is_cancelled() || text.trim().is_empty() {
            return Ok(());
        }
        if !is_safe_single_name(voice_id) {
            return Err(VoiceError::Audio(format!("voz inválida: {voice_id}")));
        }

        let (tx, rx) = tokio::sync::mpsc::channel(1);
        let _ = tx.send(text.to_string()).await;
        drop(tx);
        self.speak_stream(voice_id, rx, cancel, None).await
    }

    async fn speak_stream(
        &self,
        voice_id: &str,
        mut sentences: tokio::sync::mpsc::Receiver<String>,
        cancel: CancellationToken,
        mut on_first_audio: Option<Box<dyn FnOnce() + Send>>,
    ) -> Result<(), VoiceError> {
        if cancel.is_cancelled() {
            self.playback.stop_and_advance();
            return Ok(());
        }
        if !is_safe_single_name(voice_id) {
            return Err(VoiceError::Audio(format!("voz inválida: {voice_id}")));
        }

        let generation = self.playback.next_generation();
        let mut enqueued_any = false;
        let voice = voice_id.to_string();

        loop {
            let next_sentence = tokio::select! {
                biased;
                _ = cancel.cancelled() => {
                    self.playback.stop_and_advance();
                    return Ok(());
                }
                item = sentences.recv() => item,
            };

            let Some(sentence) = next_sentence else {
                break;
            };
            let trimmed = sentence.trim().to_string();
            if trimmed.is_empty() {
                continue;
            }

            let worker = Arc::clone(&self.worker);
            let voice_clone = voice.clone();
            let synth_res =
                tokio::task::spawn_blocking(move || worker.synthesize(&trimmed, &voice_clone))
                    .await
                    .map_err(|e| VoiceError::Process(e.to_string()))?;

            if cancel.is_cancelled() {
                self.playback.stop_and_advance();
                return Ok(());
            }

            let (channels, sample_rate, samples) = synth_res?;
            if samples.is_empty() {
                continue;
            }

            if !enqueued_any {
                enqueued_any = true;
                if let Some(cb) = on_first_audio.take() {
                    cb();
                }
            }

            self.playback
                .enqueue(generation, channels, sample_rate, samples)?;
        }

        if enqueued_any {
            let playback = Arc::clone(&self.playback);
            let cancel_clone = cancel.clone();
            tokio::task::spawn_blocking(move || {
                playback.wait_drain_or_cancel(generation, &cancel_clone)
            })
            .await
            .map_err(|e| VoiceError::Audio(e.to_string()))??;
        }

        Ok(())
    }

    fn warmup(&self, voice_id: &str) {
        if !is_safe_single_name(voice_id) {
            return;
        }
        let worker = Arc::clone(&self.worker);
        let playback = Arc::clone(&self.playback);
        let voice = voice_id.to_string();
        let _ = thread::Builder::new()
            .name("ai-companion-tts-warmup".into())
            .spawn(move || {
                if let Err(err) = worker.ensure_process(&voice) {
                    eprintln!("Precalentamiento de Piper omitido: {err}");
                }
                if let Err(err) = playback.ensure_started() {
                    eprintln!("Precalentamiento de salida de audio omitido: {err}");
                }
            });
    }

    fn is_speaking(&self) -> bool {
        self.is_speaking.load(Ordering::SeqCst)
    }
}

/// Parsea un archivo WAV PCM-16 sin comprimir y devuelve `(canales, sample_rate, muestras_i16)`.
pub fn parse_pcm16_wav(bytes: &[u8]) -> Result<(u16, u32, Vec<i16>), VoiceError> {
    if bytes.len() < 44 {
        return Err(VoiceError::Audio("WAV demasiado corto".into()));
    }
    if &bytes[0..4] != b"RIFF" || &bytes[8..12] != b"WAVE" {
        return Err(VoiceError::Audio("cabecera RIFF/WAVE inválida".into()));
    }

    let mut offset = 12usize;
    let mut channels: Option<u16> = None;
    let mut sample_rate: Option<u32> = None;
    let mut data_slice: Option<&[u8]> = None;

    while offset + 8 <= bytes.len() {
        let chunk_id = &bytes[offset..offset + 4];
        let chunk_size = u32::from_le_bytes(
            bytes[offset + 4..offset + 8]
                .try_into()
                .map_err(|_| VoiceError::Audio("tamaño de chunk WAV inválido".into()))?,
        ) as usize;
        let payload_start = offset + 8;
        let payload_end = payload_start.saturating_add(chunk_size);
        if payload_end > bytes.len() {
            return Err(VoiceError::Audio("chunk WAV truncado".into()));
        }
        let payload = &bytes[payload_start..payload_end];

        if chunk_id == b"fmt " {
            if payload.len() < 16 {
                return Err(VoiceError::Audio("chunk fmt WAV inválido".into()));
            }
            let audio_format = u16::from_le_bytes([payload[0], payload[1]]);
            let ch = u16::from_le_bytes([payload[2], payload[3]]);
            let sr = u32::from_le_bytes([payload[4], payload[5], payload[6], payload[7]]);
            let bits_per_sample = u16::from_le_bytes([payload[14], payload[15]]);
            if audio_format != 1 || bits_per_sample != 16 || ch == 0 || sr == 0 {
                return Err(VoiceError::Audio(format!(
                    "formato WAV no soportado (fmt={audio_format}, bits={bits_per_sample}, ch={ch}, sr={sr})"
                )));
            }
            channels = Some(ch);
            sample_rate = Some(sr);
        } else if chunk_id == b"data" {
            data_slice = Some(payload);
        }

        // Los chunks RIFF tienen alineación par.
        offset = payload_end + (chunk_size & 1);
    }

    let ch = channels.ok_or_else(|| VoiceError::Audio("falta chunk fmt en WAV".into()))?;
    let sr = sample_rate.ok_or_else(|| VoiceError::Audio("falta sample rate en WAV".into()))?;
    let data = data_slice.ok_or_else(|| VoiceError::Audio("falta chunk data en WAV".into()))?;

    let samples: Vec<i16> = data
        .chunks_exact(2)
        .map(|pair| i16::from_le_bytes([pair[0], pair[1]]))
        .collect();

    Ok((ch, sr, samples))
}

fn lock_unpoisoned<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|err| err.into_inner())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn build_wav(channels: u16, sample_rate: u32, samples: &[i16]) -> Vec<u8> {
        let data_len = (samples.len() * 2) as u32;
        let byte_rate = sample_rate * u32::from(channels) * 2;
        let block_align = channels * 2;
        let riff_size = 36u32 + data_len;

        let mut out = Vec::with_capacity(44 + samples.len() * 2);
        out.extend_from_slice(b"RIFF");
        out.extend_from_slice(&riff_size.to_le_bytes());
        out.extend_from_slice(b"WAVE");
        out.extend_from_slice(b"fmt ");
        out.extend_from_slice(&16u32.to_le_bytes());
        out.extend_from_slice(&1u16.to_le_bytes()); // PCM
        out.extend_from_slice(&channels.to_le_bytes());
        out.extend_from_slice(&sample_rate.to_le_bytes());
        out.extend_from_slice(&byte_rate.to_le_bytes());
        out.extend_from_slice(&block_align.to_le_bytes());
        out.extend_from_slice(&16u16.to_le_bytes());
        out.extend_from_slice(b"data");
        out.extend_from_slice(&data_len.to_le_bytes());
        for &s in samples {
            out.extend_from_slice(&s.to_le_bytes());
        }
        out
    }

    #[test]
    fn parse_pcm16_wav_handles_16k_and_22k_and_rejects_corrupt_inputs() {
        let samples = vec![0i16, 1234, -5678, i16::MAX, i16::MIN];
        let wav_16k = build_wav(1, 16_000, &samples);
        assert_eq!(
            parse_pcm16_wav(&wav_16k).unwrap(),
            (1, 16_000, samples.clone())
        );

        let wav_22k = build_wav(2, 22_050, &samples[..4]);
        assert_eq!(
            parse_pcm16_wav(&wav_22k).unwrap(),
            (2, 22_050, samples[..4].to_vec())
        );

        assert!(parse_pcm16_wav(b"short").is_err());
        let mut bad_magic = wav_16k.clone();
        bad_magic[0..4].copy_from_slice(b"NOPE");
        assert!(parse_pcm16_wav(&bad_magic).is_err());
        assert!(parse_pcm16_wav(&wav_16k[..wav_16k.len() - 2]).is_err());
    }

    #[tokio::test]
    async fn speak_and_speak_stream_reject_unsafe_voice_id_and_honor_pre_cancelled_token() {
        let dir = tempfile::tempdir().unwrap();
        let tts = PiperSidecarTts::new(dir.path().to_path_buf(), None);

        let err = tts
            .speak("hola", "../evil", CancellationToken::new())
            .await
            .unwrap_err();
        assert!(matches!(err, VoiceError::Audio(_)));

        let cancelled = CancellationToken::new();
        cancelled.cancel();
        assert!(tts
            .speak("hola", "es_ES-davefx-medium", cancelled.clone())
            .await
            .is_ok());

        let (tx, rx) = tokio::sync::mpsc::channel(4);
        tx.send("primera frase".into()).await.unwrap();
        drop(tx);
        assert!(tts
            .speak_stream("../evil", rx, CancellationToken::new(), None)
            .await
            .is_err());

        let (tx2, rx2) = tokio::sync::mpsc::channel(4);
        tx2.send("frase".into()).await.unwrap();
        drop(tx2);
        let first_called = Arc::new(AtomicBool::new(false));
        let flag = Arc::clone(&first_called);
        assert!(tts
            .speak_stream(
                "es_ES-davefx-medium",
                rx2,
                cancelled,
                Some(Box::new(move || flag.store(true, Ordering::SeqCst))),
            )
            .await
            .is_ok());
        assert!(!first_called.load(Ordering::SeqCst));
        assert!(!tts.is_speaking());
    }
}
