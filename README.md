# AI Companion

Asistente de escritorio para **Windows 10/11** construido con **Tauri v2 (Rust)** y **React + TypeScript**. Ve la pantalla activa, guía paso a paso con un overlay visual y puede operar mouse/teclado de forma segura usando **OpenCode Go** (BYOK).

## Características principales

- **Modos Guíame / Hazlo por mí:** resalta elementos en pantalla con explicaciones simples o ejecuta acciones paso a paso con confirmación en acciones sensibles.
- **Voz en tiempo real y local:**
  - *Push-to-talk* y *Manos libres* con **Silero VAD** e interrupción por voz (*barge-in*).
  - Palabra clave local opcional (**openWakeWord** / ONNX) para escuchar sin gastar créditos en reposo.
  - Transcripción rápida con **Deepgram Nova-3** (WebSocket opcional, clave guardada en el Administrador de credenciales de Windows) con fallback automático a **Whisper** local.
  - Síntesis de voz local con **Piper**.
- **Control autónomo y rápido:** apertura directa de aplicaciones y accesos directos instalados en Menú Inicio / Escritorio, búsqueda directa en YouTube/Web y caché liviano de contexto de pantalla.
- **Avatar de escritorio opcional:** Rig 2D, imágenes/PNGTuber o modelo 3D `.vrm`.
- **Seguridad:** bloqueo determinista de escritura en campos de contraseña, confirmación previa en acciones riesgosas y aborto inmediato con doble `Esc`, botón Detener o movimiento brusco del mouse.

## Requisitos

- Windows 10 (build 19041+) o Windows 11 x64
- Node.js + `pnpm`
- Rust (toolchain MSVC) y dependencias de Tauri v2
- API key de **OpenCode Go** (opcionalmente una de **Deepgram** para STT por WebSocket)

## Desarrollo

```bash
pnpm install
pnpm tauri dev
```

## Pruebas y compilación

```bash
cargo test --manifest-path src-tauri/Cargo.toml
pnpm test -- --run
pnpm tauri build --no-bundle
```

## Documentación adicional

- [Voz en tiempo real y Whisper/Vulkan](docs/voz-tiempo-real-whisper-vulkan.md)
- [Sidecars y modelos de voz](src-tauri/binaries/README.md)
