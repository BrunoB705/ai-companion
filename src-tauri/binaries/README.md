# Binarios de voz (sidecars) — AI Companion

Este directorio se reserva para los ejecutables locales opcionales de voz (STT y TTS) en Windows 10 (build 19041+) / Windows 11 x64.

> **Importante (v1):** Estos ejecutables **no** se incluyen en el repositorio y **no** deben declararse en `externalBin` de `src-tauri/tauri.conf.json` mientras no estén presentes localmente, ya que Tauri fallaría al compilar el paquete.

## Nombres de archivo exactos

La aplicación busca exactamente estos ejecutables:

| Función | Archivo exacto | Origen |
| --- | --- | --- |
| Voz a texto (STT) | `whisper-cli.exe` | [whisper.cpp releases](https://github.com/ggml-org/whisper.cpp/releases) |
| Texto a voz (TTS) | `piper.exe` | [rhasspy/piper releases](https://github.com/rhasspy/piper/releases) |

Si algún ejecutable requiere librerías dinámicas o datos auxiliares (por ejemplo `whisper.dll`, `ggml*.dll`, `onnxruntime.dll` o la carpeta `espeak-ng-data`), deben colocarse junto al `.exe` correspondiente.

## Rutas de búsqueda en tiempo de ejecución

El backend (`src-tauri/src/voice/mod.rs` → `find_sidecar_binary`) busca cada ejecutable en este orden:

1. Ruta explícita (si se configuró programáticamente).
2. Directorio del ejecutable principal (`<exe_dir>\`).
3. `<exe_dir>\resources\`
4. `<exe_dir>\binaries\`
5. Rutas de desarrollo desde el directorio de trabajo actual:
   - `<cwd>\src-tauri\binaries\`
   - `<cwd>\binaries\`
6. `%LOCALAPPDATA%\ai-companion\bin\`

Si el ejecutable no se encuentra, la aplicación sigue funcionando con entrada y salida de texto y muestra un aviso amigable en el idioma seleccionado.

## Modelos de voz (Hugging Face)

Los modelos no se empaquetan en el instalador. Se descargan bajo demanda en:

```text
%LOCALAPPDATA%\ai-companion\models\
```

Archivos declarados en `src-tauri/src/voice/models.rs`:

| ID | Archivo | URL en Hugging Face (commit fijado) |
| --- | --- | --- |
| `whisper-base` | `ggml-base.bin` | `https://huggingface.co/ggerganov/whisper.cpp/resolve/5359861c739e955e79d9a303bcbc70fb988958b1/ggml-base.bin` |
| `piper-es-es-model` | `es_ES-davefx-medium.onnx` | `https://huggingface.co/rhasspy/piper-voices/resolve/496a42ec36e99a5b544de784a102fbbb35b9967d/es/es_ES/davefx/medium/es_ES-davefx-medium.onnx` |
| `piper-es-es-config` | `es_ES-davefx-medium.onnx.json` | `https://huggingface.co/rhasspy/piper-voices/resolve/496a42ec36e99a5b544de784a102fbbb35b9967d/es/es_ES/davefx/medium/es_ES-davefx-medium.onnx.json` |
| `piper-en-us-model` | `en_US-lessac-medium.onnx` | `https://huggingface.co/rhasspy/piper-voices/resolve/496a42ec36e99a5b544de784a102fbbb35b9967d/en/en_US/lessac/medium/en_US-lessac-medium.onnx` |
| `piper-en-us-config` | `en_US-lessac-medium.onnx.json` | `https://huggingface.co/rhasspy/piper-voices/resolve/496a42ec36e99a5b544de784a102fbbb35b9967d/en/en_US/lessac/medium/en_US-lessac-medium.onnx.json` |
| `piper-es-mx-model` | `es_MX-ald-medium.onnx` | `https://huggingface.co/rhasspy/piper-voices/resolve/496a42ec36e99a5b544de784a102fbbb35b9967d/es/es_MX/ald/medium/es_MX-ald-medium.onnx` |
| `piper-es-mx-config` | `es_MX-ald-medium.onnx.json` | `https://huggingface.co/rhasspy/piper-voices/resolve/496a42ec36e99a5b544de784a102fbbb35b9967d/es/es_MX/ald/medium/es_MX-ald-medium.onnx.json` |

### Verificación e integridad

- Todas las URLs en `src-tauri/src/voice/models.rs` están fijadas a revisiones de commit específicas de Hugging Face y a sus digests SHA-256 reales de 64 caracteres hexadecimales. La descarga verifica estrictamente el hash y elimina el archivo `.part` si no coincide.
- Para empaquetar `whisper-cli.exe` y `piper.exe` dentro del instalador mediante `bundle.externalBin` de Tauri en el futuro, deben renombrarse con el sufijo del target triple de Windows (p. ej. `whisper-cli-x86_64-pc-windows-msvc.exe` y `piper-x86_64-pc-windows-msvc.exe`).
