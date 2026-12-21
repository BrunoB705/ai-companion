use std::io::{ErrorKind, Read, Write};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::mpsc;
use std::thread;
use std::time::Duration;

use async_trait::async_trait;
use rodio::buffer::SamplesBuffer;
use rodio::{OutputStream, Sink};
use tokio_util::sync::CancellationToken;

use super::{
    configure_background_process, find_sidecar_binary, is_safe_single_name, TtsEngine, VoiceError,
};

const PIPER_EXE_NAME: &str = "piper.exe";
const PIPER_SAMPLE_RATE: u32 = 22_050;
const CANCEL_POLL_INTERVAL: Duration = Duration::from_millis(25);
const READ_CHUNK_BYTES: usize = 8192;

struct ChildGuard(Option<Child>);

impl ChildGuard {
    fn kill_and_wait(&mut self) {
        if let Some(mut child) = self.0.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }

    fn wait(mut self) -> Result<std::process::ExitStatus, std::io::Error> {
        match self.0.take() {
            Some(mut child) => child.wait(),
            None => Ok(std::process::ExitStatus::default()),
        }
    }
}

impl Drop for ChildGuard {
    fn drop(&mut self) {
        self.kill_and_wait();
    }
}

pub struct PiperSidecarTts {
    models_dir: PathBuf,
    bin_path: Option<PathBuf>,
}

impl PiperSidecarTts {
    pub fn new(models_dir: PathBuf, bin_path: Option<PathBuf>) -> Self {
        Self {
            models_dir,
            bin_path,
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

        let bin_path = find_sidecar_binary(PIPER_EXE_NAME, self.bin_path.as_deref())?;
        let model_path = self.models_dir.join(format!("{voice_id}.onnx"));
        if !model_path.is_file() {
            return Err(VoiceError::Io(std::io::Error::new(
                ErrorKind::NotFound,
                format!("modelo de voz Piper no encontrado: {}", model_path.display()),
            )));
        }

        let text = text.to_string();
        tokio::task::spawn_blocking(move || run_piper_playback(bin_path, model_path, text, cancel))
            .await
            .map_err(|e| VoiceError::Process(e.to_string()))?
    }
}

fn run_piper_playback(
    bin_path: PathBuf,
    model_path: PathBuf,
    text: String,
    cancel: CancellationToken,
) -> Result<(), VoiceError> {
    if cancel.is_cancelled() {
        return Ok(());
    }

    let mut cmd = Command::new(&bin_path);
    if let Some(dir) = bin_path.parent() {
        cmd.current_dir(dir);
        let espeak_dir = dir.join("espeak-ng-data");
        if espeak_dir.is_dir() {
            cmd.arg("--espeak_data").arg(espeak_dir);
        }
    }
    configure_background_process(&mut cmd);
    cmd.arg("--model")
        .arg(&model_path)
        .arg("--output-raw")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());

    let mut child = cmd.spawn().map_err(|e| VoiceError::Process(e.to_string()))?;

    let mut stdin = child
        .stdin
        .take()
        .ok_or_else(|| VoiceError::Process("no se pudo abrir stdin de piper".into()))?;
    let mut stdout = child
        .stdout
        .take()
        .ok_or_else(|| VoiceError::Process("no se pudo abrir stdout de piper".into()))?;

    let mut guard = ChildGuard(Some(child));

    let (_stream, stream_handle) = match OutputStream::try_default() {
        Ok(pair) => pair,
        Err(e) => {
            drop(stdin);
            drop(stdout);
            guard.kill_and_wait();
            return Err(VoiceError::Audio(e.to_string()));
        }
    };
    let sink = match Sink::try_new(&stream_handle) {
        Ok(s) => s,
        Err(e) => {
            drop(stdin);
            drop(stdout);
            guard.kill_and_wait();
            return Err(VoiceError::Audio(e.to_string()));
        }
    };

    // Iniciar primero el lector de stdout y luego el escritor de stdin en hilos separados
    // para drenar ambos pipes de forma concurrente y evitar deadlocks con textos largos.
    let (chunk_tx, chunk_rx) = mpsc::channel::<Result<Vec<i16>, std::io::Error>>();
    let reader_handle = thread::spawn(move || {
        let mut buf = [0_u8; READ_CHUNK_BYTES];
        let mut carry: Option<u8> = None;

        loop {
            match stdout.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => {
                    let mut bytes = Vec::with_capacity(n + usize::from(carry.is_some()));
                    if let Some(prev) = carry.take() {
                        bytes.push(prev);
                    }
                    bytes.extend_from_slice(&buf[..n]);

                    if bytes.len() % 2 == 1 {
                        carry = bytes.pop();
                    }
                    if bytes.is_empty() {
                        continue;
                    }

                    let samples: Vec<i16> = bytes
                        .chunks_exact(2)
                        .map(|pair| i16::from_le_bytes([pair[0], pair[1]]))
                        .collect();
                    if chunk_tx.send(Ok(samples)).is_err() {
                        break;
                    }
                }
                Err(err) => {
                    let _ = chunk_tx.send(Err(err));
                    break;
                }
            }
        }
    });

    let writer_handle = thread::spawn(move || {
        let res = stdin.write_all(text.as_bytes());
        drop(stdin);
        res
    });

    loop {
        if cancel.is_cancelled() {
            sink.stop();
            guard.kill_and_wait();
            let _ = writer_handle.join();
            let _ = reader_handle.join();
            return Ok(());
        }

        match chunk_rx.recv_timeout(CANCEL_POLL_INTERVAL) {
            Ok(Ok(samples)) => {
                let source = SamplesBuffer::new(1, PIPER_SAMPLE_RATE, samples);
                sink.append(source);
            }
            Ok(Err(err)) => {
                sink.stop();
                guard.kill_and_wait();
                let _ = writer_handle.join();
                let _ = reader_handle.join();
                return Err(VoiceError::Process(err.to_string()));
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
        }
    }

    let _ = reader_handle.join();
    let write_res = writer_handle
        .join()
        .map_err(|_| VoiceError::Process("hilo de escritura de piper falló".into()))?;
    let status = guard
        .wait()
        .map_err(|e| VoiceError::Process(e.to_string()))?;

    while !sink.empty() {
        if cancel.is_cancelled() {
            sink.stop();
            return Ok(());
        }
        thread::sleep(CANCEL_POLL_INTERVAL);
    }

    if !status.success() {
        return Err(VoiceError::Process(format!(
            "piper terminó con estado {status}"
        )));
    }

    if let Err(err) = write_res {
        return Err(VoiceError::Process(err.to_string()));
    }

    Ok(())
}
