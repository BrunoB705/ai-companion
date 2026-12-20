# Diseño: AI Companion para Windows (estilo Vovy con OpenCode Go)

**Fecha:** 2026-12-20  
**Estado:** Borrador para revisión (pendiente de aprobación del usuario)

---

## 1. Intención y el «por qué»

Construir un **asistente de escritorio para Windows** que ayude a **personas no técnicas** —sin experiencia programando y que muchas veces no se sienten cómodas usando el PC— a entender qué están viendo en pantalla y completar tareas reales en cualquier aplicación.

### Por qué ahora y diferenciación
- **Vovy** está enfocado en *vibe coding* (Lovable, Cursor, Supabase, Vercel) y nació en macOS (su app de Windows es todavía temprana).
- **Skydive (ChatGPT)** cubre propósito general, pero exige planes de \$100–\$500/mes (ChatGPT Pro) y está pensado para usuarios avanzados con streaming continuo.
- **Nuestro hueco:** una app nativa, liviana y amigable para **Windows** (donde está la gran mayoría de usuarios no técnicos), que explica sin tecnicismos, señala visualmente dónde hacer clic y puede tomar el control del ratón y el teclado de forma segura.

---

## 2. Objetivos, No-Objetivos y Anti-Objetivos

### Objetivos (v1)
1. **Mirar y explicar:** capturar la pantalla bajo demanda y explicar en lenguaje sencillo qué hay en pantalla, qué pasó o qué hacer a continuación.
2. **Guiar visualmente:** dibujar sobre cualquier ventana (sin bloquear los clics del usuario) recuadros, flechas, etiquetas y explicaciones claras que señalen exactamente dónde pulsar.
3. **Controlar ratón y teclado:** ejecutar tareas paso a paso en nombre del usuario (clics, escritura, scroll, atajos), verificando visualmente cada paso.
4. **Voz y texto desde el día uno sin API keys extra:** entrada por voz (*push-to-talk*) y respuestas habladas usando modelos locales (`whisper.cpp` + `Piper`), además de chat por texto.
5. **Motor OpenCode Go (BYOK) listo para evolucionar:** funcionar en v1 con la API key de OpenCode Go del usuario, detrás de una capa de proveedor desacoplada que permita enchufar un backend propio con cuentas/créditos más adelante.
6. **Seguridad y control humano:** confirmación explícita antes de acciones delicadas y freno instantáneo en cualquier momento.
7. **Distribuible como producto real:** instalador limpio para Windows (`.msi` / `.exe`), bajo consumo de RAM y experiencia pensada para alguien que no sabe configurar herramientas técnicas.

### No-Objetivos (fuera de v1)
- Soporte para macOS o Linux (la arquitectura lo facilitará después, pero v1 es solo Windows 10/11).
- Backend propio con autenticación de usuarios, facturación o créditos administrados (se resolverá en una fase posterior).
- Streaming continuo de vídeo/audio en tiempo real (tipo Skydive). En v1 todo es bajo demanda / por turnos.
- Cursos integrados tipo Vovy Learn o extensión de navegador separada.
- Firma digital Authenticode y servidor de auto-actualizaciones en producción (en v1 se genera un instalador local sin firma para validar el producto; la firma y el *auto-updater* se activan al preparar el lanzamiento público).
- Tareas simultáneas entre múltiples monitores en un mismo paso (en v1 el agente opera sobre el **monitor activo** donde está el cursor o la ventana enfocada).

### Anti-Objetivos (qué haría fracasar el producto aunque «funcione»)
- **Ejecutar acciones destructivas, pagos, envíos de mensajes/correos o instalaciones sin pedir confirmación clara antes.**
- **Pedir múltiples API keys o pasos técnicos de consola** para poder empezar a usar voz y visión.
- **Ahogar un portátil Windows modesto** (consumo excesivo de RAM/CPU en reposo).
- **Hablar con jerga técnica** en la interfaz o en los mensajes de error (ej. mostrar códigos HTTP crudos o nombres de APIs al usuario final).
- **Perder el control del ratón** sin que el usuario pueda detener al asistente en menos de 1 segundo.

---

## 3. Restricciones y Hallazgos Clave

### OpenCode Go (`https://opencode.ai/inference/go`)
Verificado contra la documentación oficial y `GET https://opencode.ai/inference/go/v1/models`:
- **Endpoint OpenAI-compatible:** `https://opencode.ai/inference/go/openai/v1/chat/completions` (OpenCode Console traduce entre APIs nativas).
- **Cabeceras obligatorias por política de OpenCode Go:**
  - `User-Agent` propio de la app (ej. `ai-companion-win/0.1.0`), nunca un nombre genérico de librería HTTP.
  - `x-opencode-session`: UUID estable por conversación para routing y *prompt caching*.
- **Modelos con visión + tool calling disponibles en Go (verificados):** hay 27 modelos multimodales en el catálogo actual, incluyendo:
  - `deepseek-v4.1-flash` (*DeepSeek V4.1 Flash 1214*, explícitamente optimizado para *computer use*, visión + tools, ZDR = 0 días, \$100/mes de cuota equivalente en Go; requiere región *Global* habilitada en OpenCode Privacy).
  - `kimi-k3.1-pro`, `glm-5.3-flash`, `mimo-v2.6-flash`, `hy4-flash`, `step-5` (visión + tools, ZDR, \$60–\$100/mes de cuota en Go).
  - `gpt-6-luna`, `claude-haiku-5-5`, `gemini-4-argon`, `grok-4.7` (visión + tools, \$15/mes de cuota en Go, sin ZDR).
  - La app debe consultar `GET /v1/models` al iniciar y filtrar dinámicamente modelos con `type == "chat"`, `modalities.input` que incluya `image/*` y `capabilities.tools.supported == true`, dejando elegir modelo en Ajustes con un valor por defecto sensato (ej. `kimi-k3.1-pro` o `glm-5.3-flash` si `deepseek-v4.1-flash` no está habilitado por región).
- **Medidor de consumo:** `GET https://opencode.ai/inference/go/v1/usage` devuelve porcentaje y `resetsAt` de las ventanas `rolling` (5h), `weekly` y `monthly`, útil para avisar en lenguaje sencillo antes de quedarse sin cuota.
- **Voz aparte:** OpenCode Go no ofrece STT ni TTS; se resuelven en local.

### Windows y Privacidad
- **Plataforma:** Windows 10 (build 19041+) y Windows 11, con soporte para escalado DPI (100%, 125%, 150%, etc.) y múltiples monitores.
- **Privacidad de capturas:** las capturas se toman solo cuando el usuario invoca al asistente o durante un paso activo del agente; se mantienen en memoria y **no se guardan en disco** por defecto.
- **Credenciales:** la API key de OpenCode Go se guarda en el **Windows Credential Manager** (nunca en texto plano en JSON).
- **Aplicaciones elevadas (UAC):** en Windows, una app sin privilegios de administrador no puede inyectar clics/teclas en ventanas ejecutadas como administrador (ej. instaladores UAC o Administrador de tareas). En v1 la app corre con privilegios normales de usuario y, si detecta una ventana elevada, explica al usuario en lenguaje sencillo que debe hacer ese clic manualmente por seguridad de Windows.

---

## 4. Enfoques Considerados y Elección

Se evaluaron tres arquitecturas antes de diseñar:

1. **Tauri v2 (Rust backend + React/TypeScript frontend) — *ELEGIDO***
   - *A favor:* instalador liviano (~15 MB base usando WebView2 de Windows), bajísimo consumo de RAM, acceso nativo directo a Win32 / DXGI / UI Automation / `SendInput`, *auto-updater* integrado y fácil portabilidad futura a macOS.
   - *En contra:* combina Rust + TypeScript y requiere toolchain de Rust + MSVC en desarrollo.
2. **Electron (TypeScript/React) + helper nativo**
   - *A favor:* un solo lenguaje principal y ecosistema maduro.
   - *En contra:* binario pesado (~150+ MB antes de modelos de voz), alto consumo de RAM en PCs modestos y fragilidad con addons nativos en Windows.
3. **Python puro (PySide6 / Qt6 + `faster-whisper` + `pywinauto`)**
   - *A favor:* prototipado muy rápido de IA y automatización.
   - *En contra:* empaquetado pesado, falsos positivos frecuentes de Windows Defender, sin buen *auto-update* y mayor esfuerzo para lograr una UI moderna.

**Decisión del usuario:** **Tauri v2 (Rust + React/TypeScript)**, priorizando el rendimiento del backend en Rust y la calidad del producto final en Windows.

---

## 5. Experiencia de Usuario y Flujos Principales

### 5.1 Primer uso (Onboarding guiado)
1. Selector de idioma (**Español** / **English**) y bienvenida en lenguaje claro (sin jerga técnica).
2. Pegar la **API key de OpenCode Go** → la app valida contra `/v1/usage` y `/v1/models`, muestra confirmación verde y elige automáticamente el mejor modelo con visión disponible.
3. **Descarga automática de los pesos de voz local** (modelo `whisper.cpp` multilingüe `base`/`small` + voz `Piper` para el idioma elegido: `es_ES`/`es_MX` o `en_US`, con descarga bajo demanda si cambia de idioma en Ajustes) con barra de progreso desde URLs fijadas de Hugging Face verificadas con SHA-256; mientras descarga, el modo texto ya funciona.
4. Prueba rápida de micrófono y explicación del atajo principal (`Ctrl + Shift + Space`, personalizable) y del freno de emergencia (**doble `Esc`**).

### 5.2 Ventana principal: Barra flotante (Dock)
- Pequeña píldora/panel siempre visible (*always-on-top*), arrastrable a cualquier borde de la pantalla y minimizable a la bandeja del sistema (*system tray*).
- **Controles visibles:**
  - Botón de **Micrófono** (*push-to-talk* o clic para hablar/parar) + campo de **texto**.
  - Selector claro de dos modos:
    - **«Guíame» / «Guide me» (Explain & Guide):** mira la pantalla, explica en voz y texto, y dibuja flechas/recuadros sobre la pantalla indicando qué hacer. **Nunca** mueve el ratón ni escribe. En tareas de varios pasos, el usuario avanza a su ritmo pulsando **«Ya lo hice / Siguiente»** («Done / Next»), lo que evita hooks invasivos de ratón y deja que el usuario decida cuándo seguir.
    - **«Hazlo por mí» / «Do it for me» (Auto):** además de explicar, ejecuta los clics/teclas paso a paso mientras el usuario observa.
  - Botón rojo grande de **«Detener» / «Stop»** visible siempre que el agente esté actuando.
  - Indicador discreto de cuota restante (desde `/v1/usage`) y acceso a Ajustes (idioma ES/EN, modelo, voz, velocidad del ratón, atajos).

### 5.3 Overlay transparente (*Click-Through*)
- Ventana Tauri secundaria sin bordes, transparente, *always-on-top*, ocupando el monitor activo (o uno por monitor) con `set_ignore_cursor_events(true)` para que el usuario pueda hacer clic a través de ella sin perder foco.
- Renderiza:
  - Resaltado/anillo pulsante sobre el elemento objetivo.
  - Flecha o tarjeta flotante con instrucción corta (ej. *«Haz clic aquí para adjuntar el archivo»*).
  - Borde sutil de color en la pantalla mientras el agente tiene el control activo en modo «Hazlo por mí», para que siempre sea obvio cuándo está actuando la IA.

### 5.4 Seguridad y control humano (Human-in-the-Loop)
- **Doble capa de seguridad (modelo + guardias deterministas en Rust):**
  - El modelo dispone de `request_confirmation` para pausar antes de acciones sensibles.
  - Además, el **backend en Rust aplica reglas deterministas** antes de inyectar cualquier entrada:
    - **Bloquea siempre** `type_text` sobre campos marcados como `IsPassword` en Windows UI Automation (pide al usuario escribir la contraseña manualmente).
    - **Intercepta y pide confirmación** antes de hacer clic sobre elementos UIA cuyo nombre/etiqueta coincida con acciones sensibles en español o inglés (ej. *Enviar/Send, Eliminar/Borrar/Delete, Pagar/Comprar/Pay/Buy, Instalar/Install, Publicar/Publish*).
- **Confirmación obligatoria antes de acciones sensibles:** el agente pausa y muestra una tarjeta de confirmación clara («¿Quieres que envíe este correo?», «¿Confirmas eliminar este archivo?», «¿Confirmas completar esta compra?») antes de enviar correos/mensajes, borrar datos, pagar, instalar programas o cambiar seguridad del sistema.
- **Freno instantáneo:**
  - Pulsar `Esc` dos veces en menos de 1 segundo (hook global de teclado en Rust).
  - Pulsar el botón «Detener» en la barra flotante.
  - Mover el ratón físicamente de forma brusca (detección de intervención del usuario: pausa inmediata y devuelve el control).
- **Límite de seguridad por turno:** máximo de pasos autónomos consecutivos (propuesta: 15 pasos) antes de preguntar si desea continuar, evitando bucles infinitos y consumo accidental de cuota.

---

## 6. Arquitectura Técnica

```
┌─────────────────────────────────────────────────────────────┐
│                 Frontend (React + TypeScript)               │
│  ┌──────────────────────┐   ┌────────────────────────────┐  │
│  │  Dock / Chat / Setup │   │  Transparent Overlay Window│  │
│  │  (Tauri Window #1)   │   │  (Click-through Window #2) │  │
│  └──────────┬───────────┘   └─────────────▲──────────────┘  │
└─────────────┼─────────────────────────────┼─────────────────┘
              │ Tauri Commands & Events     │ Overlay draw events
┌─────────────▼─────────────────────────────┴─────────────────┐
│                     Backend (Rust / Tauri v2)               │
│                                                             │
│  ┌───────────────────┐   ┌───────────────────────────────┐  │
│  │ Agent Orchestrator│◄─►│ Provider Layer (trait)        │  │
│  │ (State Machine)   │   │ - OpenCodeGoProvider (v1)     │  │
│  └────┬──────┬───────┘   │ - Future: ManagedBackend      │  │
│       │      │           └───────────────────────────────┘  │
│       │      │                                              │
│  ┌────▼────┐ │ ┌─────────────────────┐  ┌────────────────┐  │
│  │ Vision  │ │ │ Input & Hotkeys     │  │ Voice (traits) │  │
│  │ DXGI +  │ │ │ Win32 SendInput +   │  │ cpal +         │  │
│  │ UIA +   │ │ │ Global Hook (Escx2) │  │ whisper.cpp +  │  │
│  │ SoM     │ │ │ Mouse Override Det. │  │ Piper TTS      │  │
│  └─────────┘ │ └─────────────────────┘  └────────────────┘  │
│              │                                              │
│  ┌───────────▼───────────────────────────────────────────┐  │
│  │ Storage & Security (Windows Credential Manager + JSON)│  │
│  └───────────────────────────────────────────────────────┘  │
└─────────────────────────────────────────────────────────────┘
```

### Módulos del backend en Rust
1. **`provider` (trait `LlmProvider`):**
   - Implementación v1: `OpenCodeGoProvider`.
   - Llama a `https://opencode.ai/inference/go/openai/v1/chat/completions` con soporte de imágenes (base64 JPEG/WebP redimensionado para ahorrar tokens y latencia) y *tool calling*.
   - Envía `User-Agent` propio y `x-opencode-session` estable por conversación.
   - Expone `list_vision_models()` (`GET /v1/models`) y `get_usage()` (`GET /v1/usage`).
   - Desacoplado para poder añadir un `ManagedBackendProvider` (con login + créditos) u otros proveedores OpenAI-compatibles sin tocar el orquestador ni la UI.
2. **`vision` (Captura + UI Automation + Set-of-Mark):**
   - Captura el **monitor activo** (donde está la ventana enfocada o el cursor) respetando el factor DPI de Windows, excluyendo las propias ventanas del companion (Dock y Overlay) para no confundirse consigo mismo.
   - Extrae el árbol de **Windows UI Automation (UIA)** de la ventana activa (botones, campos de texto, enlaces, menús con sus rectángulos en coordenadas reales y propiedades como `IsPassword`).
   - Genera una versión anotada (*Set-of-Mark*, etiquetas numeradas `[1]`, `[2]`, ...) + lista compacta JSON de elementos interactivos para enviar al modelo junto con la imagen. Esto multiplica la precisión de clic en modelos open-weight de OpenCode Go.
   - Si una app no expone UIA (ej. canvas web, PDF, juegos), permite caer a coordenadas normalizadas `(x, y)` sobre la imagen.
3. **`input` (Control de ratón/teclado y hooks):**
   - Acciones atómicas sobre Win32 `SendInput`: mover ratón con trayectoria suave (velocidad configurable para que el usuario no técnico pueda seguirlo con la vista), clic izquierdo/derecho/doble, escribir texto Unicode, pulsar combinaciones de teclas, hacer scroll.
   - Conversión exacta entre coordenadas de imagen/UIA y coordenadas virtuales del monitor activo (normalización DPI).
   - Hook global de atajos (`Ctrl+Shift+Space` para invocar/hablar) y detección de doble `Esc` o movimiento físico del ratón para abortar al instante.
4. **`voice` (traits `SttEngine` y `TtsEngine`):**
   - Captura de micrófono en Rust (`cpal`).
   - **Empaquetado:** los binarios runtime pequeños (`whisper.cpp`, `piper`, `onnxruntime`, `espeak-ng-data`) van incluidos en el instalador (~45–60 MB total) para evitar descargar ejecutables en tiempo de ejecución y reducir alertas de Windows Defender. Solo se descargan los **pesos de los modelos** (`.bin`/`.onnx`) bajo demanda en `%LOCALAPPDATA%` desde URLs fijadas de Hugging Face con verificación SHA-256.
   - **STT local:** `whisper.cpp` con modelo multilingüe `ggml-base` (o `ggml-small` opcional), soportando **español e inglés** según el idioma elegido en Ajustes (o autodetección ES/EN).
   - **TTS local:** `piper` sidecar con catálogo inicial de voces para **español** (`es_ES` / `es_MX`) e **inglés** (`en_US`), reproduciendo audio sin bloquear la UI.
   - Interrumpible: si el usuario empieza a hablar o pulsa Detener, corta la reproducción de TTS al instante.
5. **`agent` (Orquestador / Máquina de estados):**
   - Estados: `Idle` → `Listening` → `Capturing` → `Thinking` → (`Guiding` | `AwaitingConfirmation` | `Acting` → `Verifying`) → `Idle` / `Aborted`.
   - **Herramientas (*tools*) expuestas al modelo:**
     - `highlight_and_explain(element_id | bbox, message, speech)` — modo guía o explicación.
     - `click(element_id | x, y, button, double)` — clic seguro.
     - `type_text(text, press_enter)` — escritura Unicode.
     - `press_keys(keys)` — atajos (ej. `["ctrl", "c"]`).
     - `scroll(direction, amount, x, y)` — desplazamiento.
     - `request_confirmation(summary, risk_reason)` — pausa obligatoria ante acción sensible.
     - `ask_user(question)` — cuando falta un dato (ej. «¿A qué dirección lo envío?»).
     - `finish(summary, speech)` — cierre claro en lenguaje sencillo.
   - En modo **«Guíame»**, las herramientas de control (`click`, `type_text`, `press_keys`, `scroll`) se deshabilitan a nivel de orquestador (no solo en el prompt), garantizando que el agente nunca pueda actuar sin permiso.
6. **`storage`:**
   - API key cifrada en Windows Credential Manager (`keyring`).
   - Preferencias de usuario (modo, modelo, voz, velocidad del ratón, atajos, historial de texto opcional) en `%APPDATA%`.

---

## 7. Decisiones del Usuario vs. Propuestas y Margen del Implementador

### Decidido explícitamente por el usuario
- **Producto:** AI companion de escritorio estilo Vovy, pensado para lanzarse a otros usuarios.
- **Público objetivo:** personas no técnicas, sin experiencia en programación y con poca soltura usando el PC.
- **Sistema operativo v1:** Windows primero.
- **Idiomas v1:** **español e inglés** (interfaz, STT y TTS).
- **Capacidades principales:** mirar pantalla, explicar, guiar visualmente y controlar ratón/teclado.
- **Motor IA v1:** OpenCode Go por API key (BYOK), dejando para después el modelo comercial/backend gestionado.
- **Voz v1:** voz y texto desde el arranque, usando solución local (`whisper` + `Piper`) para no requerir API keys adicionales.
- **Stack:** Tauri v2 con backend en Rust (y frontend React/TypeScript).

### Propuestas nuestras incluidas en el diseño (sujetas a tu visto bueno)
- **Avance manual en «Guíame»:** botón «Ya lo hice / Siguiente» («Done / Next») para que el usuario avance a su ritmo sin hooks invasivos de ratón (detección automática de clic para v1.1).
- **Distribución v1:** instalador local `.msi`/`.exe` sin firma Authenticode ni servidor de auto-updates todavía, dejando la estructura lista para activar firma y *auto-updater* al lanzamiento público.
- **Seguridad híbrida (modelo + Rust):** además de `request_confirmation`, el backend en Rust bloquea deterministamente `type_text` en campos `IsPassword` e intercepta clics sobre botones UIA con verbos sensibles en ES/EN.
- **Empaquetado de voz:** los ejecutables pequeños (`whisper.cpp`, `piper`) van dentro del instalador (~45–60 MB) y solo se descargan los pesos de los modelos desde Hugging Face con verificación SHA-256 (menos alertas de Windows Defender).
- **Monitor activo en v1:** captura y overlay sobre el monitor activo con normalización DPI (flujos simultáneos entre múltiples monitores para v1.1).
- **Captura bajo demanda + Set-of-Mark + UI Automation** en lugar de solo píxeles crudos, para maximizar precisión con modelos de OpenCode Go.
- **Modo *push-to-talk*** (o clic para hablar), límite de 15 pasos consecutivos y triple freno (doble `Esc`, botón Detener, movimiento brusco del ratón).
- **Ejecución sin privilegios elevados (no UAC)** en v1, avisando claramente si una ventana de administrador requiere clic manual.

### Decisiones dejadas al implementador / plan
- Selección exacta de crates de Rust específicos (`windows`, `xcap`/`scrap`, `enigo`, `cpal`, `keyring`, etc.) y versión exacta de binarios sidecar de `whisper.cpp` y `piper`.
- Estructura exacta de carpetas, componentes React y librería de estilos (Tailwind/shadcn).
- Detalles de compresión/redimensionado de capturas (ej. ancho máximo 1280–1600px en JPEG/WebP) y gestión de ventana de contexto del historial.
- Diseño visual fino de la píldora flotante y animaciones del overlay.
