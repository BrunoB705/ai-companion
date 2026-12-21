use std::sync::{mpsc, Arc, Mutex};
use std::thread::{self, JoinHandle};

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::SampleFormat;

use super::VoiceError;

const TARGET_SAMPLE_RATE: u32 = 16_000;

/// Codifica muestras PCM mono de 16 bits a 16 kHz en un WAV estándar con cabecera RIFF de 44 bytes.
pub fn encode_wav_16k_mono(samples_i16: &[i16]) -> Vec<u8> {
    let data_len = (samples_i16.len() * 2) as u32;
    let riff_chunk_size = 36_u32.saturating_add(data_len);
    let byte_rate = TARGET_SAMPLE_RATE * 2; // 1 canal * 16 bits / 8

    let mut out = Vec::with_capacity(44 + samples_i16.len() * 2);
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&riff_chunk_size.to_le_bytes());
    out.extend_from_slice(b"WAVE");
    out.extend_from_slice(b"fmt ");
    out.extend_from_slice(&16_u32.to_le_bytes()); // tamaño de subchunk PCM
    out.extend_from_slice(&1_u16.to_le_bytes()); // formato PCM
    out.extend_from_slice(&1_u16.to_le_bytes()); // mono
    out.extend_from_slice(&TARGET_SAMPLE_RATE.to_le_bytes());
    out.extend_from_slice(&byte_rate.to_le_bytes());
    out.extend_from_slice(&2_u16.to_le_bytes()); // block align
    out.extend_from_slice(&16_u16.to_le_bytes()); // bits por muestra
    out.extend_from_slice(b"data");
    out.extend_from_slice(&data_len.to_le_bytes());

    for &sample in samples_i16 {
        out.extend_from_slice(&sample.to_le_bytes());
    }

    out
}

fn resample_to_16k_mono(samples: &[f32], channels: usize, input_sample_rate: u32) -> Vec<i16> {
    if samples.is_empty() || channels == 0 || input_sample_rate == 0 {
        return Vec::new();
    }

    let frame_count = samples.len() / channels;
    if frame_count == 0 {
        return Vec::new();
    }

    let mut mono = Vec::with_capacity(frame_count);
    let inv_ch = 1.0 / channels as f32;
    let mut peak = 0.0_f32;
    for frame in samples.chunks_exact(channels) {
        let sum: f32 = frame.iter().copied().sum();
        let sample = sum * inv_ch;
        let abs = sample.abs();
        if abs > peak {
            peak = abs;
        }
        mono.push(sample);
    }

    // Gently boost quiet microphones so Whisper hears consonants clearly,
    // without amplifying pure silence or clipping normal speech.
    let gain = if peak > 0.01 && peak < 0.5 {
        (0.85 / peak).min(12.0)
    } else {
        1.0
    };
    if gain > 1.0 {
        for s in &mut mono {
            *s = (*s * gain).clamp(-1.0, 1.0);
        }
    }

    let to_i16 = |s: f32| -> i16 {
        let clamped = s.clamp(-1.0, 1.0);
        if clamped < 0.0 {
            (clamped * 32_768.0).round() as i16
        } else {
            (clamped * 32_767.0).round() as i16
        }
    };

    if input_sample_rate == TARGET_SAMPLE_RATE {
        return mono.into_iter().map(to_i16).collect();
    }

    let ratio = input_sample_rate as f64 / TARGET_SAMPLE_RATE as f64;
    let out_len = ((frame_count as f64) / ratio).round().max(1.0) as usize;
    let mut out = Vec::with_capacity(out_len);

    if ratio > 1.0 {
        // Windowed box average when downsampling (e.g. 48 kHz -> 16 kHz)
        // prevents high-frequency consonants from aliasing into the speech band.
        for i in 0..out_len {
            let start = ((i as f64) * ratio).floor() as usize;
            let end = (((i + 1) as f64) * ratio).ceil() as usize;
            let start = start.min(mono.len() - 1);
            let end = end.clamp(start + 1, mono.len());
            let sum: f32 = mono[start..end].iter().copied().sum();
            out.push(to_i16(sum / (end - start) as f32));
        }
    } else {
        for i in 0..out_len {
            let src_pos = i as f64 * ratio;
            let idx = src_pos.floor() as usize;
            let frac = (src_pos - idx as f64) as f32;
            let s0 = mono[idx.min(mono.len() - 1)];
            let s1 = mono[(idx + 1).min(mono.len() - 1)];
            out.push(to_i16(s0 + (s1 - s0) * frac));
        }
    }

    out
}

struct RecordingSession {
    stop_tx: Option<mpsc::Sender<()>>,
    handle: Option<JoinHandle<Result<Vec<i16>, VoiceError>>>,
}

impl Drop for RecordingSession {
    fn drop(&mut self) {
        if let Some(tx) = self.stop_tx.take() {
            let _ = tx.send(());
        }
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

pub struct AudioRecorder {
    session: Mutex<Option<RecordingSession>>,
}

impl AudioRecorder {
    pub fn new() -> Self {
        Self {
            session: Mutex::new(None),
        }
    }

    pub fn start(&self) -> Result<(), VoiceError> {
        let mut guard = self
            .session
            .lock()
            .map_err(|_| VoiceError::Audio("estado del grabador bloqueado".into()))?;
        if guard.is_some() {
            return Err(VoiceError::Audio("la grabación ya está activa".into()));
        }

        let (ready_tx, ready_rx) = mpsc::sync_channel::<Result<(), VoiceError>>(1);
        let (stop_tx, stop_rx) = mpsc::channel::<()>();

        let handle = thread::spawn(move || capture_thread(ready_tx, stop_rx));

        match ready_rx.recv() {
            Ok(Ok(())) => {
                *guard = Some(RecordingSession {
                    stop_tx: Some(stop_tx),
                    handle: Some(handle),
                });
                Ok(())
            }
            Ok(Err(err)) => {
                let _ = handle.join();
                Err(err)
            }
            Err(_) => {
                let _ = handle.join();
                Err(VoiceError::Audio(
                    "el hilo de grabación terminó inesperadamente".into(),
                ))
            }
        }
    }

    pub fn stop_to_wav_16k(&self) -> Result<Vec<u8>, VoiceError> {
        let mut session = self
            .session
            .lock()
            .map_err(|_| VoiceError::Audio("estado del grabador bloqueado".into()))?
            .take()
            .ok_or_else(|| VoiceError::Audio("no hay grabación activa".into()))?;

        if let Some(tx) = session.stop_tx.take() {
            let _ = tx.send(());
        }

        let handle = session
            .handle
            .take()
            .ok_or_else(|| VoiceError::Audio("hilo de grabación ausente".into()))?;

        let samples = handle
            .join()
            .map_err(|_| VoiceError::Audio("falló el hilo de grabación".into()))??;

        Ok(encode_wav_16k_mono(&samples))
    }
}

impl Default for AudioRecorder {
    fn default() -> Self {
        Self::new()
    }
}

fn capture_thread(
    ready_tx: mpsc::SyncSender<Result<(), VoiceError>>,
    stop_rx: mpsc::Receiver<()>,
) -> Result<Vec<i16>, VoiceError> {
    let host = cpal::default_host();
    let device = match host.default_input_device() {
        Some(dev) => dev,
        None => {
            let err = VoiceError::Audio("no se encontró un micrófono predeterminado".into());
            let _ = ready_tx.send(Err(VoiceError::Audio(err.to_string())));
            return Err(err);
        }
    };

    let config = match device.default_input_config() {
        Ok(cfg) => cfg,
        Err(e) => {
            let err = VoiceError::Audio(e.to_string());
            let _ = ready_tx.send(Err(VoiceError::Audio(err.to_string())));
            return Err(err);
        }
    };

    let channels = config.channels() as usize;
    let sample_rate = config.sample_rate().0;
    let buffer = Arc::new(Mutex::new(Vec::<f32>::new()));
    let buf_clone = Arc::clone(&buffer);

    let err_fn = |err| {
        eprintln!("error en flujo de entrada de audio: {err}");
    };

    let stream_result = match config.sample_format() {
        SampleFormat::F32 => device.build_input_stream(
            &config.into(),
            move |data: &[f32], _| {
                if let Ok(mut guard) = buf_clone.lock() {
                    guard.extend_from_slice(data);
                }
            },
            err_fn,
            None,
        ),
        SampleFormat::I16 => device.build_input_stream(
            &config.into(),
            move |data: &[i16], _| {
                if let Ok(mut guard) = buf_clone.lock() {
                    guard.extend(data.iter().map(|&s| s as f32 / 32_768.0));
                }
            },
            err_fn,
            None,
        ),
        SampleFormat::U16 => device.build_input_stream(
            &config.into(),
            move |data: &[u16], _| {
                if let Ok(mut guard) = buf_clone.lock() {
                    guard.extend(data.iter().map(|&s| (s as f32 - 32_768.0) / 32_768.0));
                }
            },
            err_fn,
            None,
        ),
        other => {
            let err = VoiceError::Audio(format!("formato de muestra no soportado: {other:?}"));
            let _ = ready_tx.send(Err(VoiceError::Audio(err.to_string())));
            return Err(err);
        }
    };

    let stream = match stream_result {
        Ok(s) => s,
        Err(e) => {
            let err = VoiceError::Audio(e.to_string());
            let _ = ready_tx.send(Err(VoiceError::Audio(err.to_string())));
            return Err(err);
        }
    };

    if let Err(e) = stream.play() {
        let err = VoiceError::Audio(e.to_string());
        let _ = ready_tx.send(Err(VoiceError::Audio(err.to_string())));
        return Err(err);
    }

    let _ = ready_tx.send(Ok(()));
    let _ = stop_rx.recv();
    drop(stream);

    let captured = buffer
        .lock()
        .map(|mut g| std::mem::take(&mut *g))
        .unwrap_or_default();

    Ok(resample_to_16k_mono(&captured, channels, sample_rate))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encode_wav_16k_mono_produces_valid_riff_header() {
        let samples = vec![0_i16, 1000, -1000, i16::MAX, i16::MIN];
        let wav = encode_wav_16k_mono(&samples);

        assert_eq!(wav.len(), 44 + samples.len() * 2);
        assert_eq!(&wav[0..4], b"RIFF");
        assert_eq!(&wav[8..12], b"WAVE");
        assert_eq!(&wav[12..16], b"fmt ");
        assert_eq!(u32::from_le_bytes(wav[16..20].try_into().unwrap()), 16);
        assert_eq!(u16::from_le_bytes(wav[20..22].try_into().unwrap()), 1); // PCM
        assert_eq!(u16::from_le_bytes(wav[22..24].try_into().unwrap()), 1); // mono
        assert_eq!(u32::from_le_bytes(wav[24..28].try_into().unwrap()), 16_000); // 16 kHz
        assert_eq!(u32::from_le_bytes(wav[28..32].try_into().unwrap()), 32_000); // byte rate
        assert_eq!(u16::from_le_bytes(wav[32..34].try_into().unwrap()), 2); // block align
        assert_eq!(u16::from_le_bytes(wav[34..36].try_into().unwrap()), 16); // bits/sample
        assert_eq!(&wav[36..40], b"data");
        assert_eq!(
            u32::from_le_bytes(wav[40..44].try_into().unwrap()),
            (samples.len() * 2) as u32
        );
        assert_eq!(
            u32::from_le_bytes(wav[4..8].try_into().unwrap()),
            36 + (samples.len() * 2) as u32
        );
        assert_eq!(i16::from_le_bytes(wav[44..46].try_into().unwrap()), 0);
        assert_eq!(i16::from_le_bytes(wav[46..48].try_into().unwrap()), 1000);
        assert_eq!(i16::from_le_bytes(wav[48..50].try_into().unwrap()), -1000);
        assert_eq!(i16::from_le_bytes(wav[50..52].try_into().unwrap()), i16::MAX);
        assert_eq!(i16::from_le_bytes(wav[52..54].try_into().unwrap()), i16::MIN);
    }

    #[test]
    fn resample_boosts_quiet_speech_and_keeps_silence_flat() {
        let quiet = vec![0.1_f32, -0.1, 0.05, -0.05];
        let boosted = resample_to_16k_mono(&quiet, 1, 16_000);
        assert!(boosted[0] > 20_000, "expected quiet speech to be boosted, got {}", boosted[0]);

        let silence = vec![0.002_f32, -0.002, 0.0, 0.001];
        let flat = resample_to_16k_mono(&silence, 1, 16_000);
        assert!(flat[0].abs() < 200, "expected silence to stay quiet, got {}", flat[0]);
    }

    #[test]
    fn downsample_48k_to_16k_averages_window_to_prevent_aliasing() {
        // High-frequency Nyquist-like alternation at 48 kHz should average near zero at 16 kHz.
        let mut high_freq = Vec::with_capacity(480);
        for i in 0..480 {
            high_freq.push(if i % 3 == 0 { 0.8_f32 } else { -0.4_f32 });
        }
        let down = resample_to_16k_mono(&high_freq, 1, 48_000);
        assert_eq!(down.len(), 160);
        assert!(
            down.iter().all(|s| s.abs() < 50),
            "expected windowed downsampling to attenuate aliasing"
        );
    }
}
