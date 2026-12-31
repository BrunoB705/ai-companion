# Voz en tiempo real: optimización de Whisper, GPU Vulkan y control de eco

Esta guía resume cómo acelerar el reconocimiento de voz local (`stt_whisper.rs`) y medir la latencia real de punta a punta en **AI Companion** sin costos extra en APIs.

## 1. Modelo cuantizado `ggml-small-q5_1.bin`

AI Companion prioriza automáticamente los modelos locales en este orden:

1. `ggml-small-q5_1.bin` (~190 MB — recomendado: mucho más liviano y rápido que `small` FP16 con precisión muy similar en comandos cortos en español e inglés).
2. `ggml-small.bin` (~487 MB).
3. `ggml-base.bin` (~148 MB — máxima velocidad en CPU de baja potencia).
4. `ggml-large-v3-turbo-q5_0.bin` (respaldo).

Para activarlo manualmente, descarga `ggml-small-q5_1.bin` (commit fijado `5359861c739e955e79d9a303bcbc70fb988958b1`) en:

```text
%LOCALAPPDATA%\ai-companion\models\ggml-small-q5_1.bin
```

SHA-256 esperado: `ae85e4a935d7a567bd102fe55afc16bb595bdb618e11b2fc7591bc08120411bb`.

Además, `whisper-server.exe` se inicia con flags de baja latencia:
- `-fa` (Flash Attention)
- `-nt` (sin timestamps)
- `-sns` (supresión de tokens no verbales)
- `-bs 1 -bo 1` (decodificación *greedy*)

## 2. Aceleración GPU con Vulkan (opcional)

Por defecto, el binario `whisper-server.exe` instalado en `%LOCALAPPDATA%\ai-companion\bin\` es CPU-only (`ggml-cpu-*.dll`). En equipos con GPU compatible con **Vulkan** (AMD, Intel o NVIDIA), puedes usar el build con backend Vulkan de `whisper.cpp` para Windows:

1. Descarga el paquete `whisper-bin-x64` con soporte Vulkan (`ggml-vulkan.dll`) desde los releases oficiales de `whisper.cpp`.
2. Copia `whisper-server.exe`, `whisper-cli.exe`, `ggml.dll`, `ggml-base.dll`, `ggml-vulkan.dll` y las DLL `ggml-cpu-*.dll` en:
   ```text
   %LOCALAPPDATA%\ai-companion\bin\
   ```
3. Al iniciar el servidor, `WhisperSidecarStt` detecta automáticamente `ggml-vulkan.dll`:
   - Primero intenta arrancar en GPU Vulkan (sin `-ng`).
   - Si falla el arranque, realiza fallback automático a CPU (`-ng`).
   - Puedes confirmar el backend activo con el comando Tauri `get_voice_diagnostics` (`whisperBackend: "vulkan" | "cpu"`).

## 3. Métricas de latencia P50 / P95

Cada turno registra sus tiempos en:

```text
%LOCALAPPDATA%\ai-companion\logs\latency.jsonl
```

Etapas medidas:
- `sttMs`: transcripción local en `whisper-server`.
- `contextMs` y `cacheHit`: captura + UIA + Set-of-Mark (o lectura desde caché en Fase 3).
- `llmTtftMs`: tiempo hasta el primer token SSE de OpenCode Go.
- `firstSentenceMs`: tiempo hasta completar la primera oración/cláusula en `SentenceChunker`.
- `ttsSynthFirstMs`: tiempo de síntesis de la primera oración en Piper caliente.
- `timeToFirstAudioMs`: latencia percibida total (`EOT → primer sonido`).

El frontend/backend puede consultar el resumen agregado P50 y P95 en cualquier momento con `get_latency_summary`.

## 4. Recomendaciones anti-eco para *barge-in*

- **Con auriculares:** usa el perfil **Estándar / Auriculares** (`echoGuardMode: "standard"`, umbral VAD `0.78`, `~224 ms` sostenidos, `RMS >= 0.025`).
- **Con parlantes abiertos:** usa el perfil **Seguro para parlantes** (`echoGuardMode: "speakerSafe"`, umbral VAD `0.88`, `~320 ms` sostenidos, `RMS >= 0.05`) o desactiva *barge-in* desde Configuración si hay acoplamiento fuerte.
- **Seguridad garantizada:** *barge-in* por voz **nunca** se activa ni cancela acciones cuando el asistente está en `awaitingConfirmation` o ejecutando clics/teclado (`acting`).
