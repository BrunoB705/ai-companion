# Windows AI Companion (Tauri v2 + Rust + OpenCode Go) Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Build a lightweight Windows 10/11 desktop AI companion for non-technical users (Spanish & English) that sees the active monitor on demand, explains and visually guides via a click-through overlay, safely controls mouse/keyboard step-by-step, uses OpenCode Go (BYOK), and provides local voice (Whisper + Piper) with zero extra API keys.

**Architecture:** Tauri v2 desktop application with a modular Rust backend (`storage`, `provider`, `vision`, `safety`, `input`, `voice`, `agent`) and two React + TypeScript windows: a compact always-on-top floating `dock` window and a transparent click-through `overlay` window. Vision combines DXGI/Win32 active-monitor screenshots with Windows UI Automation and Set-of-Mark badges for high click accuracy on OpenCode Go's open-weight vision models.

**Tech Stack:** Rust 1.100+, Tauri v2, `windows` crate (Win32 `SendInput`, UI Automation, DPI), `xcap`, `keyring`, `reqwest`, `cpal`, `rodio`, React 19, TypeScript, Vite, Tailwind CSS, Vitest, `whisper.cpp` & `Piper` sidecars.

**Spec:** `docs/superpowers/specs/2026-12-20-windows-ai-companion-design.md`

## Global Constraints

- **Target OS (v1):** Windows 10 (build 19041+) and Windows 11 only; no elevated UAC privileges required.
- **Languages (v1):** Spanish (`es`) and English (`en`) across UI, prompts, error messages, STT, and TTS. Zero raw HTTP codes or technical jargon in user-facing copy.
- **Commit language:** Every git commit message MUST be written in **Spanish**.
- **OpenCode Go headers:** Every request to `https://opencode.ai/inference/go/...` MUST send `User-Agent: ai-companion-win/0.1.0` and a stable UUID in `x-opencode-session` per conversation.
- **Privacy & secrets:** API key stored exclusively in Windows Credential Manager (`keyring`), never plaintext JSON. Screenshots remain in memory only and are never written to disk by default.
- **Safety invariants:** Mode `Guide` MUST strip and reject all input-control tools at orchestrator level. `SafetyGuard` MUST deterministically block `type_text` on UIA `IsPassword` fields and require confirmation before risky UIA clicks (ES/EN verbs). Max `15` consecutive autonomous steps before asking user to continue. Triple abort: double `Esc` (<1000ms), Stop button, or sudden physical mouse movement.
- **Voice packaging:** Small native sidecars (`whisper-cli`, `piper`) bundled in installer; model weights downloaded on demand to `%LOCALAPPDATA%/ai-companion/models` from pinned Hugging Face URLs with SHA-256 verification.
- **Distribution (v1):** Local unsigned Windows `.msi`/`.exe` installer (no Authenticode signing or live auto-update server in v1).

## Review Focus

1. **DPI scaling & negative multi-monitor coordinates** (e.g. 150% DPI or monitor at `x = -1920`): coordinate conversion between resized screenshot, UIA bounding boxes, and Win32 `SendInput` must map accurately without offset → tested in Task 3 & Task 4.
2. **LLM ignores prompt safety instructions** (attempts to type into a password field or click a destructive/send/pay button without `request_confirmation`): Rust `SafetyGuard` must deterministically block/intercept → tested in Task 4 & Task 5.
3. **OpenCode Go auth/entitlement/rate-limit errors (`401`, `403`, `429`)**: must surface plain-language ES/EN messages (including reset time on `429`) instead of crashing or showing raw JSON → tested in Task 2 & Task 8.
4. **Corrupted or interrupted voice weight download** (SHA-256 mismatch or network error): must remove `.part` temp file, report clean retryable error, and keep text mode functional → tested in Task 6.
5. **Overlay callout near monitor edges & mid-step abort**: callout card must clamp inside viewport bounds, and aborting mid-loop must halt before the next `SendInput` and clear the overlay → tested in Task 5 & Task 9.

---

## File Structure Map

```text
ai-companion\
├── package.json
├── vite.config.ts
├── vitest.config.ts
├── index.html                  # Dock window entry
├── overlay.html                # Transparent click-through overlay entry
├── src/
│   ├── main.tsx                # Dock entry
│   ├── App.tsx                 # Routes Onboarding vs Dock
│   ├── i18n/
│   │   ├── index.ts            # Translator hook & language helpers
│   │   ├── es.ts               # Spanish plain-language copy
│   │   └── en.ts               # English plain-language copy
│   ├── lib/
│   │   └── tauri.ts            # Typed Tauri invoke + event wrappers
│   ├── components/
│   │   ├── Onboarding.tsx      # Language -> API key -> Voice download -> Mic test
│   │   ├── Dock.tsx            # Floating pill, mic PTT, text input, mode toggle, stop, confirm
│   │   └── SettingsModal.tsx   # Language, model, voice, mouse speed, hotkey, API key
│   └── overlay/
│       ├── main.tsx            # Overlay entry
│       ├── OverlayApp.tsx      # Highlight ring, callout card, active control border
│       └── geometry.ts         # Viewport clamping for callout cards
└── src-tauri/
    ├── Cargo.toml
    ├── tauri.conf.json         # Dual windows (dock + overlay), tray, bundler
    ├── binaries/               # Sidecar binaries placeholder + README
    └── src/
        ├── main.rs             # Binary entry calling lib::run()
        ├── lib.rs              # Tauri builder, tray, global shortcut, state setup
        ├── storage.rs          # SecretStore (keyring) + SettingsStore (JSON)
        ├── provider/
        │   ├── mod.rs          # LlmProvider trait, message/tool/usage types
        │   └── opencode_go.rs  # OpenCodeGoProvider HTTP client & error mapping
        ├── vision/
        │   ├── mod.rs          # CapturedScreen, UiElement, VisionPipeline
        │   ├── capture.rs      # Active monitor capture + DPI + resize/JPEG
        │   ├── uia.rs          # Windows UI Automation reader + UAC elevation check
        │   └── som.rs          # Set-of-Mark numbered badge renderer
        ├── safety.rs           # Deterministic SafetyGuard (IsPassword + ES/EN risky verbs)
        ├── input/
        │   ├── mod.rs          # InputController trait & coordinate mapping
        │   ├── win32_input.rs  # Win32 SendInput smooth mouse & Unicode keyboard
        │   └── abort.rs        # AbortMonitor (double-Esc, manual stop, mouse override)
        ├── agent/
        │   ├── mod.rs          # AgentOrchestrator state machine & step loop
        │   ├── tools.rs        # Tool definitions & Guide-mode stripping
        │   └── prompts.rs      # Bilingual ES/EN non-technical system prompts
        ├── voice/
        │   ├── mod.rs          # SttEngine & TtsEngine traits
        │   ├── models.rs       # Pinned HF URLs, SHA-256 verification, downloader
        │   ├── recorder.rs     # cpal mic capture -> 16kHz mono WAV
        │   ├── stt_whisper.rs  # whisper-cli sidecar wrapper
        │   └── tts_piper.rs    # piper sidecar + cancellable rodio playback
        └── commands.rs         # Tauri #[tauri::command] handlers & event payloads
```

---

### Task 1: Project Scaffold, Git Repo, Storage & Settings

**Files:**
- Create: `package.json`, `vite.config.ts`, `vitest.config.ts`, `tsconfig.json`, `index.html`, `overlay.html`, `src-tauri/Cargo.toml`, `src-tauri/tauri.conf.json`, `src-tauri/build.rs`, `src-tauri/src/main.rs`, `src-tauri/src/lib.rs`, `src-tauri/src/storage.rs`
- Test: `src-tauri/src/storage.rs` (`#[cfg(test)] mod tests`)

**Interfaces:**
- Produces:
  - `pub enum Language { Es, En }`
  - `pub enum CompanionMode { Guide, Auto }`
  - `pub enum MouseSpeed { Slow, Normal, Fast }`
  - `pub struct AppSettings { pub language: Language, pub mode: CompanionMode, pub model_id: Option<String>, pub mouse_speed: MouseSpeed, pub hotkey: String, pub voice_id: String, pub onboarding_complete: bool }`
  - `pub trait SecretStore: Send + Sync { fn get_api_key(&self) -> Result<Option<String>, StorageError>; fn set_api_key(&self, key: &str) -> Result<(), StorageError>; fn delete_api_key(&self) -> Result<(), StorageError>; }`
  - `pub struct KeyringSecretStore`
  - `pub struct SettingsStore { ... }` with `load(&self) -> AppSettings` and `save(&self, settings: &AppSettings) -> Result<(), StorageError>`

- [ ] **Step 1: Initialize git repository and Tauri v2 + React + TypeScript + Tailwind + Vitest workspace**

Initialize `git init` at repo root, create `.gitignore` (ignoring `node_modules`, `dist`, `src-tauri/target`, `*.part`), scaffold Vite + React 19 + TS + Tailwind v4 + Vitest (`pnpm`) and Tauri v2 (`src-tauri/Cargo.toml`, `src-tauri/tauri.conf.json` defining windows `dock` [alwaysOnTop, width 420, height 160, resizable] and `overlay` [transparent, decorations false, alwaysOnTop, skipTaskbar, visible false]).

- [ ] **Step 2: Write failing unit tests for `SettingsStore` and `SecretStore` in `src-tauri/src/storage.rs`**

```rust
#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn settings_defaults_and_roundtrip() {
        let dir = tempdir().unwrap();
        let store = SettingsStore::new(dir.path().join("settings.json"));
        let defaults = store.load();
        assert_eq!(defaults.language, Language::Es);
        assert_eq!(defaults.mode, CompanionMode::Guide);
        assert_eq!(defaults.hotkey, "Ctrl+Shift+Space");
        assert!(!defaults.onboarding_complete);

        let updated = AppSettings {
            language: Language::En,
            mode: CompanionMode::Auto,
            model_id: Some("kimi-k3.1-pro".into()),
            onboarding_complete: true,
            ..defaults
        };
        store.save(&updated).unwrap();
        assert_eq!(store.load(), updated);
    }

    #[test]
    fn corrupted_settings_file_falls_back_to_defaults() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("settings.json");
        std::fs::write(&path, "{ invalid json").unwrap();
        let store = SettingsStore::new(path);
        assert_eq!(store.load(), AppSettings::default());
    }
}
```

- [ ] **Step 3: Run test to verify it fails**

Run: `cargo test --manifest-path src-tauri/Cargo.toml storage`
Expected: FAIL (module/types not implemented).

- [ ] **Step 4: Implement `storage.rs` (`AppSettings`, `SettingsStore`, `SecretStore`, `KeyringSecretStore`)**

Implement JSON persistence with atomic write (`write` to `.tmp` then `rename`), graceful fallback to `AppSettings::default()` on missing/corrupt file, and `KeyringSecretStore` backed by `keyring::Entry::new("ai-companion-win", "opencode_go_api_key")`.

- [ ] **Step 5: Run tests to verify pass**

Run: `cargo test --manifest-path src-tauri/Cargo.toml storage`
Expected: PASS (2 tests passed).

- [ ] **Step 6: Commit**

```powershell
git add .
git commit -m "feat: inicializar proyecto Tauri v2 y almacenamiento seguro de ajustes"
```

---

### Task 2: OpenCode Go Provider (`LlmProvider` & `OpenCodeGoProvider`)

**Files:**
- Create: `src-tauri/src/provider/mod.rs`, `src-tauri/src/provider/opencode_go.rs`
- Modify: `src-tauri/src/lib.rs` (export `pub mod provider;`)
- Test: `src-tauri/src/provider/opencode_go.rs` (`#[cfg(test)] mod tests`)

**Interfaces:**
- Consumes: `crate::storage::Language`
- Produces:
  - `pub struct VisionModelInfo { pub id: String, pub name: String, pub zdr: bool, pub monthly_go_usd: Option<f64> }`
  - `pub struct UsageMeter { pub status: String, pub percent: u8, pub resets_at: String }`
  - `pub struct UsageSnapshot { pub rolling: UsageMeter, pub weekly: UsageMeter, pub monthly: UsageMeter }`
  - `pub struct ToolCall { pub id: String, pub name: String, pub arguments: serde_json::Value }`
  - `pub struct TurnResponse { pub text: Option<String>, pub tool_calls: Vec<ToolCall> }`
  - `pub enum ProviderError { InvalidApiKey, SubscriptionRequired, RateLimited { resets_at: Option<String> }, Network(String), Unexpected(String) }` with `pub fn user_message(&self, lang: Language) -> String`
  - `#[async_trait] pub trait LlmProvider: Send + Sync { async fn list_vision_models(&self) -> Result<Vec<VisionModelInfo>, ProviderError>; async fn get_usage(&self) -> Result<UsageSnapshot, ProviderError>; async fn complete_turn(&self, req: TurnRequest) -> Result<TurnResponse, ProviderError>; }`
  - `pub fn pick_default_model(models: &[VisionModelInfo]) -> Option<String>`
  - `pub struct OpenCodeGoProvider` (configurable `base_url` defaulting to `"https://opencode.ai/inference/go"`, `user_agent = "ai-companion-win/0.1.0"`)

- [ ] **Step 1: Write failing tests in `src-tauri/src/provider/opencode_go.rs` using `wiremock`**

Test cases:
1. `filters_vision_tool_models_and_picks_preferred_default`: mocks `GET /v1/models` with a text-only model, a vision-without-tools model, `glm-5.3-flash`, and `deepseek-v4.1-flash`; asserts only vision+tools chat models are returned and `pick_default_model` prefers `deepseek-v4.1-flash` → `kimi-k3.1-pro` → `glm-5.3-flash`.
2. `sends_required_opencode_headers_and_parses_tool_calls`: mocks `POST /openai/v1/chat/completions`, asserts `User-Agent == "ai-companion-win/0.1.0"`, `x-opencode-session == session_id`, `Authorization == "Bearer test-key"`, and parses returned `tool_calls`.
3. `maps_401_403_429_to_friendly_bilingual_errors`: mocks `401`, `403`, and `429` responses; asserts `ProviderError::InvalidApiKey`, `SubscriptionRequired`, `RateLimited`, and checks `user_message(Language::Es)` & `user_message(Language::En)` contain no raw status codes or stack traces.
4. `parses_usage_endpoint`: mocks `GET /v1/usage` with OpenCode Go JSON shape (`rolling`, `weekly`, `monthly`).

- [ ] **Step 2: Run test to verify it fails**

Run: `cargo test --manifest-path src-tauri/Cargo.toml provider`
Expected: FAIL.

- [ ] **Step 3: Implement `provider/mod.rs` and `provider/opencode_go.rs`**

Implement `OpenCodeGoProvider` with `reqwest::Client`, sending `User-Agent` and `x-opencode-session`, filtering `modalities.input` for entries starting with `"image/"`, `type == "chat"`, `capabilities.tools.supported == true`, and mapping HTTP errors to plain-language ES/EN messages.

- [ ] **Step 4: Run tests to verify pass**

Run: `cargo test --manifest-path src-tauri/Cargo.toml provider`
Expected: PASS (4 tests passed).

- [ ] **Step 5: Commit**

```powershell
git add src-tauri/Cargo.toml src-tauri/src/lib.rs src-tauri/src/provider
git commit -m "feat: implementar cliente OpenCode Go con visión, uso y errores amigables"
```

---

### Task 3: Windows Vision Pipeline (Active Monitor Capture, UI Automation & Set-of-Mark)

**Files:**
- Create: `src-tauri/src/vision/mod.rs`, `src-tauri/src/vision/capture.rs`, `src-tauri/src/vision/uia.rs`, `src-tauri/src/vision/som.rs`
- Modify: `src-tauri/src/lib.rs` (export `pub mod vision;`)
- Test: `src-tauri/src/vision/som.rs`, `src-tauri/src/vision/mod.rs` (`#[cfg(test)] mod tests`)

**Interfaces:**
- Produces:
  - `pub struct Rect { pub x: i32, pub y: i32, pub width: i32, pub height: i32 }` (physical screen pixels)
  - `pub struct MonitorGeometry { pub origin_x: i32, pub origin_y: i32, pub physical_width: u32, pub physical_height: u32, pub dpi_scale: f32 }`
  - `pub struct CapturedScreen { pub jpeg_bytes: Vec<u8>, pub image_width: u32, pub image_height: u32, pub monitor: MonitorGeometry }`
  - `pub struct UiElement { pub id: usize, pub name: String, pub control_type: String, pub bbox: Rect, pub is_password: bool, pub is_enabled: bool }`
  - `pub struct UiSnapshot { pub window_title: String, pub is_elevated: bool, pub elements: Vec<UiElement> }`
  - `pub trait ScreenCapture: Send + Sync { fn capture_active_monitor(&self) -> Result<CapturedScreen, VisionError>; }`
  - `pub trait UiAutomationReader: Send + Sync { fn read_foreground_window(&self, exclude_pid: u32, monitor: &MonitorGeometry) -> Result<UiSnapshot, VisionError>; }`
  - `pub fn image_coords_to_screen(x_norm: f32, y_norm: f32, monitor: &MonitorGeometry) -> (i32, i32)`
  - `pub fn screen_rect_to_image(rect: &Rect, monitor: &MonitorGeometry, img_w: u32, img_h: u32) -> Option<Rect>`
  - `pub fn render_set_of_mark(jpeg_bytes: &[u8], elements: &[UiElement], monitor: &MonitorGeometry) -> Result<Vec<u8>, VisionError>`

- [ ] **Step 1: Write failing unit tests in `src-tauri/src/vision/mod.rs` and `som.rs`**

Test cases:
1. `maps_normalized_coords_on_negative_secondary_monitor_with_150_dpi`: `monitor = { origin_x: -1920, origin_y: 0, physical_width: 1920, physical_height: 1080, dpi_scale: 1.5 }`, asserts `(0.5, 0.5)` maps to `(-960, 540)` and `(0.0, 0.0)` maps to `(-1920, 0)`.
2. `screen_rect_to_image_clips_out_of_monitor_elements`: verifies elements outside the active monitor return `None` and elements inside scale proportionally when image is resized from `2560x1440` to `1440x810`.
3. `render_set_of_mark_produces_valid_jpeg_differing_from_input`: generates a synthetic `400x300` white JPEG, draws 2 numbered badges `[1]`, `[2]`, asserts output decodes as valid JPEG of same dimensions and pixels at badge coordinates changed.

- [ ] **Step 2: Run test to verify it fails**

Run: `cargo test --manifest-path src-tauri/Cargo.toml vision`
Expected: FAIL.

- [ ] **Step 3: Implement `vision/capture.rs`, `vision/uia.rs`, `vision/som.rs`, `vision/mod.rs`**

- `capture.rs`: use `xcap::Monitor::from_point` (at current cursor position via Win32 `GetCursorPos`) to capture active monitor, resize to max width `1440` preserving aspect ratio (`image` crate), encode JPEG quality `80`.
- `uia.rs`: use Windows `IUIAutomation` (`windows` crate) to walk visible enabled interactive controls (`Button`, `Edit`, `Hyperlink`, `MenuItem`, `ListItem`, `TabItem`, `CheckBox`, `ComboBox`) of the foreground window (skipping `exclude_pid`), cap at 60 elements, read `UIA_IsPasswordPropertyId`, and detect elevated foreground process via `OpenProcess` / `GetTokenInformation(TokenElevation)` (`ERROR_ACCESS_DENIED` on `OpenProcess` also indicates elevated/protected process).
- `som.rs`: draw high-contrast badge rectangles + crisp pixel digits at top-left of each `UiElement` using `image` / `imageproc`.

- [ ] **Step 4: Run tests to verify pass**

Run: `cargo test --manifest-path src-tauri/Cargo.toml vision`
Expected: PASS (3 tests passed).

- [ ] **Step 5: Commit**

```powershell
git add src-tauri/Cargo.toml src-tauri/src/lib.rs src-tauri/src/vision
git commit -m "feat: implementar captura de monitor activo, UI Automation y Set-of-Mark"
```

---

### Task 4: Safety Policy Engine & Windows Input Controller

**Files:**
- Create: `src-tauri/src/safety.rs`, `src-tauri/src/input/mod.rs`, `src-tauri/src/input/win32_input.rs`, `src-tauri/src/input/abort.rs`
- Modify: `src-tauri/src/lib.rs` (export `pub mod safety; pub mod input;`)
- Test: `src-tauri/src/safety.rs`, `src-tauri/src/input/abort.rs` (`#[cfg(test)] mod tests`)

**Interfaces:**
- Consumes: `crate::vision::{MonitorGeometry, Rect, UiElement}`
- Produces:
  - `pub enum InputAction { ClickElement { element_id: usize, button: MouseButton, double: bool }, ClickPoint { x_norm: f32, y_norm: f32, button: MouseButton, double: bool }, TypeText { text: String, press_enter: bool }, PressKeys { keys: Vec<String> }, Scroll { direction: ScrollDir, amount: i32, x_norm: Option<f32>, y_norm: Option<f32> } }`
  - `pub enum SafetyDecision { Allow, BlockPasswordField, RequireConfirmation { matched_verb: String, element_label: String } }`
  - `pub struct SafetyGuard;` with `pub fn evaluate(action: &InputAction, elements: &[UiElement], focused_is_password: bool) -> SafetyDecision`
  - `pub struct AbortMonitor` with `new()`, `reset()`, `trigger()`, `is_aborted() -> bool`, `record_escape_press(now_ms: u64) -> bool`, `check_mouse_deviation(expected: (i32, i32), actual: (i32, i32)) -> bool`
  - `pub trait InputController: Send + Sync { fn execute(&self, action: &InputAction, elements: &[UiElement], monitor: &MonitorGeometry, speed: MouseSpeed, abort: &AbortMonitor) -> Result<(), InputError>; }`
  - `pub struct Win32InputController`

- [ ] **Step 1: Write failing tests in `safety.rs` and `input/abort.rs`**

Test cases:
1. `blocks_type_text_when_focused_is_password`: asserts `SafetyGuard::evaluate(&TypeText{..}, &[], true) == SafetyDecision::BlockPasswordField`.
2. `intercepts_risky_spanish_and_english_button_labels`: tests `"Enviar mensaje"`, `"Eliminar archivo"`, `"Pagar ahora"`, `"Send"`, `"Delete"`, `"Checkout"`, `"Install"`, `"Publish"` all return `RequireConfirmation`, while `"Abrir carpeta"` and `"Siguiente"` return `Allow`.
3. `double_escape_within_1000ms_triggers_abort`: `record_escape_press(1000)` -> `false`, `record_escape_press(1800)` -> `true` and `is_aborted() == true`; separate test `record_escape_press(1000)` then `record_escape_press(2500)` -> `false`.
4. `physical_mouse_deviation_over_40px_triggers_abort`: `check_mouse_deviation((500, 500), (510, 510))` -> `false`; `check_mouse_deviation((500, 500), (550, 500))` -> `true` and `is_aborted() == true`.

- [ ] **Step 2: Run test to verify it fails**

Run: `cargo test --manifest-path src-tauri/Cargo.toml safety` and `cargo test --manifest-path src-tauri/Cargo.toml input`
Expected: FAIL.

- [ ] **Step 3: Implement `safety.rs`, `input/abort.rs`, `input/win32_input.rs`, `input/mod.rs`**

- `safety.rs`: case-insensitive / accent-folded word-boundary check for ES/EN risky verbs (`enviar`, `send`, `eliminar`, `borrar`, `delete`, `remove`, `pagar`, `comprar`, `pay`, `buy`, `checkout`, `instalar`, `install`, `desinstalar`, `uninstall`, `publicar`, `publish`).
- `win32_input.rs`: smooth interpolated cursor movement via `SetCursorPos` checking `abort.is_aborted()` and `check_mouse_deviation` at every step (delay per step governed by `MouseSpeed`), `SendInput` for clicks, Unicode `KEYEVENTF_UNICODE` typing, key combos, and scroll.

- [ ] **Step 4: Run tests to verify pass**

Run: `cargo test --manifest-path src-tauri/Cargo.toml safety` and `cargo test --manifest-path src-tauri/Cargo.toml input`
Expected: PASS.

- [ ] **Step 5: Commit**

```powershell
git add src-tauri/src/lib.rs src-tauri/src/safety.rs src-tauri/src/input
git commit -m "feat: agregar guardias deterministas de seguridad y control Win32 con freno"
```

---

### Task 5: Agent Orchestrator State Machine & Tool Schema

**Files:**
- Create: `src-tauri/src/agent/mod.rs`, `src-tauri/src/agent/tools.rs`, `src-tauri/src/agent/prompts.rs`
- Modify: `src-tauri/src/lib.rs` (export `pub mod agent;`)
- Test: `src-tauri/src/agent/mod.rs` (`#[cfg(test)] mod tests`)

**Interfaces:**
- Consumes: `LlmProvider`, `ScreenCapture`, `UiAutomationReader`, `SafetyGuard`, `InputController`, `AbortMonitor`, `Language`, `CompanionMode`, `MouseSpeed`
- Produces:
  - `pub enum AgentState { Idle, Listening, Capturing, Thinking, Guiding, AwaitingConfirmation, Acting, Verifying, Aborted }`
  - `pub enum AgentEvent { StateChanged(AgentState), AssistantMessage { text: String, speech: Option<String> }, Highlight { bbox: Rect, message: String, step_done_button: bool }, ClearOverlay, ControlBorder(bool), ConfirmationRequested { id: String, summary: String, reason: String }, Error(String) }`
  - `pub struct AgentOrchestrator` with:
    - `pub async fn run_turn(&self, user_text: String, mode: CompanionMode, lang: Language, model_id: String, speed: MouseSpeed, emit: Arc<dyn Fn(AgentEvent) + Send + Sync>)`
    - `pub fn resolve_confirmation(&self, approved: bool)`
    - `pub fn abort(&self)`
    - `pub fn reset_session(&self)`

- [ ] **Step 1: Write failing tests in `src-tauri/src/agent/mod.rs` with mock traits**

Test cases:
1. `guide_mode_strips_control_tools_and_emits_highlight`: verifies `TurnRequest.tools` in `Guide` mode contains ONLY `highlight_and_explain`, `ask_user`, `finish` (never `click`/`type_text`/`press_keys`/`scroll`), and if a rogue mock LLM still emits `click`, `InputController::execute` is NEVER called.
2. `auto_mode_executes_click_then_verifies_and_finishes`: mock LLM returns `click` on step 1, then `finish` on step 2 after re-capture; asserts `InputController` called once, `ControlBorder(true)` then `ControlBorder(false)`, and `ClearOverlay` emitted.
3. `safety_guard_intercepts_risky_click_without_llm_confirmation`: mock LLM emits `click` on element `"Enviar"` directly; orchestrator transitions to `AwaitingConfirmation`, waits until `resolve_confirmation(false)`, and does NOT call `InputController::execute`.
4. `password_field_blocks_type_text_and_asks_user`: mock UIA has `is_password = true`; mock LLM emits `type_text`; asserts `InputController` not called and plain-language password message emitted.
5. `elevated_uac_window_pauses_and_explains_manual_click`: mock UIA has `is_elevated = true`; asserts `InputController` not called and plain-language UAC notice emitted.
6. `step_limit_15_stops_and_asks_before_step_16`: mock LLM emits non-risky `click` repeatedly; asserts loop pauses at step 15 with `ConfirmationRequested`.
7. `abort_mid_loop_stops_before_next_input_and_clears_overlay`: calls `abort()` during step 1; asserts step 2 never calls `InputController` and `ClearOverlay` + `StateChanged(Aborted)` are emitted.

- [ ] **Step 2: Run test to verify it fails**

Run: `cargo test --manifest-path src-tauri/Cargo.toml agent`
Expected: FAIL.

- [ ] **Step 3: Implement `agent/tools.rs`, `agent/prompts.rs`, and `agent/mod.rs`**

Implement tool schema definitions, bilingual ES/EN system prompts (plain language, short steps, always explain what you are doing), stable `x-opencode-session` UUID per conversation, and the turn/verification loop with `tokio::sync::oneshot` confirmation gating.

- [ ] **Step 4: Run tests to verify pass**

Run: `cargo test --manifest-path src-tauri/Cargo.toml agent`
Expected: PASS (7 tests passed).

- [ ] **Step 5: Commit**

```powershell
git add src-tauri/src/lib.rs src-tauri/src/agent
git commit -m "feat: implementar orquestador del agente con modos Guíame y Hazlo por mí"
```

---

### Task 6: Local Voice Subsystem (Mic Capture, Whisper STT, Piper TTS & Model Manager)

**Files:**
- Create: `src-tauri/src/voice/mod.rs`, `src-tauri/src/voice/models.rs`, `src-tauri/src/voice/recorder.rs`, `src-tauri/src/voice/stt_whisper.rs`, `src-tauri/src/voice/tts_piper.rs`
- Modify: `src-tauri/src/lib.rs` (export `pub mod voice;`)
- Test: `src-tauri/src/voice/models.rs`, `src-tauri/src/voice/recorder.rs` (`#[cfg(test)] mod tests`)

**Interfaces:**
- Consumes: `crate::storage::Language`
- Produces:
  - `pub struct VoiceAssetSpec { pub id: &'static str, pub url: &'static str, pub sha256: &'static str, pub filename: &'static str }`
  - `pub struct VoicePackStatus { pub whisper_ready: bool, pub piper_es_ready: bool, pub piper_en_ready: bool }`
  - `pub struct VoiceModelManager` with `status(&self) -> VoicePackStatus`, `download_asset(&self, spec: &VoiceAssetSpec, on_progress: impl Fn(u64, u64)) -> Result<PathBuf, VoiceError>`
  - `#[async_trait] pub trait SttEngine: Send + Sync { async fn transcribe(&self, wav_bytes: Vec<u8>, lang: Language) -> Result<String, VoiceError>; }`
  - `#[async_trait] pub trait TtsEngine: Send + Sync { async fn speak(&self, text: &str, voice_id: &str, cancel: CancellationToken) -> Result<(), VoiceError>; }`
  - `pub struct AudioRecorder` (`start()`, `stop_to_wav_16k() -> Result<Vec<u8>, VoiceError>`)
  - `pub struct WhisperSidecarStt`, `pub struct PiperSidecarTts`

- [ ] **Step 1: Write failing tests in `voice/models.rs` and `voice/recorder.rs`**

Test cases:
1. `verify_sha256_accepts_valid_and_deletes_corrupt_part_file`: downloads from a local `wiremock` server; valid SHA-256 renames `.part` to final file; mismatched SHA-256 returns `VoiceError::ChecksumMismatch` and leaves neither `.part` nor final file on disk.
2. `voice_pack_status_reflects_present_files`: checks `status()` before and after placing `ggml-base.bin` and `es_ES` / `en_US` `.onnx` files in tempdir.
3. `encode_wav_16k_mono_produces_valid_riff_header`: verifies 16kHz 16-bit mono WAV header bytes (`RIFF`, `WAVE`, sample rate `16000`, channels `1`) from sample buffer.

- [ ] **Step 2: Run test to verify it fails**

Run: `cargo test --manifest-path src-tauri/Cargo.toml voice`
Expected: FAIL.

- [ ] **Step 3: Implement `voice/models.rs`, `voice/recorder.rs`, `voice/stt_whisper.rs`, `voice/tts_piper.rs`, `voice/mod.rs`**

- Pin Hugging Face URLs + SHA-256 for `ggml-base.bin` (multilingual) and Piper voices (`es_ES-davefx-medium`, `es_MX-ald-medium`, `en_US-lessac-medium` with `.onnx` + `.onnx.json`).
- `WhisperSidecarStt`: write temp WAV in memory/tempdir (deleted immediately after transcription), spawn `whisper-cli.exe` with `-l es|en --no-timestamps`, return trimmed text.
- `PiperSidecarTts`: spawn `piper.exe --model <path> --output-raw`, stream PCM to `rodio::Sink` while watching `CancellationToken` to stop playback within <50ms on interrupt.

- [ ] **Step 4: Run tests to verify pass**

Run: `cargo test --manifest-path src-tauri/Cargo.toml voice`
Expected: PASS (3 tests passed).

- [ ] **Step 5: Commit**

```powershell
git add src-tauri/Cargo.toml src-tauri/src/lib.rs src-tauri/src/voice
git commit -m "feat: implementar voz local con Whisper, Piper y descarga verificada SHA-256"
```

---

### Task 7: Tauri Command Bridge, Global Hotkeys & Tray Integration

**Files:**
- Create: `src-tauri/src/commands.rs`
- Modify: `src-tauri/src/lib.rs`, `src-tauri/src/main.rs`
- Test: `src-tauri/src/commands.rs` (`#[cfg(test)] mod tests`)

**Interfaces:**
- Consumes: `storage`, `provider`, `vision`, `safety`, `input`, `agent`, `voice`
- Produces (Tauri IPC commands callable from frontend):
  - `get_settings() -> AppSettings`
  - `save_settings(settings: AppSettings) -> Result<(), String>`
  - `validate_and_save_api_key(api_key: String) -> Result<ValidateKeyResult, String>` (returns available vision models, selected default model, usage snapshot)
  - `list_models() -> Result<Vec<VisionModelInfo>, String>`
  - `get_usage() -> Result<UsageSnapshot, String>`
  - `start_voice_input() -> Result<(), String>`
  - `stop_voice_input() -> Result<String, String>`
  - `send_text_message(text: String) -> Result<(), String>`
  - `advance_guide_step() -> Result<(), String>`
  - `respond_confirmation(approved: bool) -> Result<(), String>`
  - `stop_agent() -> Result<(), String>`
  - `download_voice_pack(lang: Language) -> Result<VoicePackStatus, String>`
  - `get_voice_pack_status() -> VoicePackStatus`
- Produces (Tauri events emitted to windows):
  - `agent:state`, `agent:message`, `agent:confirmation`, `agent:error`, `overlay:highlight`, `overlay:clear`, `overlay:control_border`, `voice:download_progress`

- [ ] **Step 1: Write failing test for IPC payload serialization & `advance_guide_step` prompt helper in `commands.rs`**

Assert `advance_guide_step_prompt(Language::Es)` returns `"Ya hice ese paso. Mira la pantalla de nuevo y dime el siguiente paso."` and `Language::En` returns `"I completed that step. Look at the screen again and guide me to the next step."`, and verify `OverlayHighlightPayload` serializes `bbox`, `message`, `step_done_button` in camelCase for TypeScript.

- [ ] **Step 2: Run test to verify it fails**

Run: `cargo test --manifest-path src-tauri/Cargo.toml commands`
Expected: FAIL.

- [ ] **Step 3: Implement `commands.rs` and wire `lib.rs`**

Wire `AppState` into Tauri `manage()`, configure system tray (Open / Settings / Quit), register global shortcut (`Ctrl+Shift+Space` via `tauri-plugin-global-shortcut`) and background low-level `Esc` hook for double-`Esc` abort, set `overlay.set_ignore_cursor_events(true)` on startup, and position `overlay` over active monitor before showing highlights.

- [ ] **Step 4: Run tests and `cargo check`**

Run: `cargo test --manifest-path src-tauri/Cargo.toml`
Expected: PASS (all backend unit tests pass, zero compile errors).

- [ ] **Step 5: Commit**

```powershell
git add src-tauri/src/commands.rs src-tauri/src/lib.rs src-tauri/src/main.rs
git commit -m "feat: conectar comandos Tauri, atajos globales, bandeja y eventos de overlay"
```

---

### Task 8: Frontend — i18n (ES/EN), Onboarding, Floating Dock & Settings

**Files:**
- Create: `src/i18n/es.ts`, `src/i18n/en.ts`, `src/i18n/index.ts`, `src/lib/tauri.ts`, `src/components/Onboarding.tsx`, `src/components/Dock.tsx`, `src/components/SettingsModal.tsx`
- Modify: `src/App.tsx`, `src/main.tsx`, `index.html`
- Test: `src/components/__tests__/Dock.test.tsx`, `src/components/__tests__/Onboarding.test.tsx`

**Interfaces:**
- Consumes: Tauri commands & events from Task 7 via `src/lib/tauri.ts`
- Produces: Complete Dock & Onboarding React UI with ES/EN dictionary parity.

- [ ] **Step 1: Write failing Vitest + Testing Library tests**

1. `Onboarding.test.tsx`:
   - Switches UI labels immediately between Español and English.
   - Submits API key -> calls `validate_and_save_api_key`, shows friendly error on invalid key (no raw HTTP code), advances to voice download step on success, allows skipping to text mode while downloading.
2. `Dock.test.tsx`:
   - Toggles between «Guíame» / «Hazlo por mí» (`Guide` / `Auto`).
   - Shows «Ya lo hice / Siguiente» button when state is `Guiding` and invokes `advance_guide_step` on click.
   - Shows prominent red «Detener» button when state is `Acting` or `Thinking` and invokes `stop_agent`.
   - Renders Confirmation Card on `agent:confirmation` event and calls `respond_confirmation(true/false)`.

- [ ] **Step 2: Run test to verify it fails**

Run: `pnpm test`
Expected: FAIL.

- [ ] **Step 3: Implement `src/i18n/*`, `src/lib/tauri.ts`, `Onboarding.tsx`, `Dock.tsx`, `SettingsModal.tsx`, `App.tsx`**

Use warm, accessible, high-contrast UI tailored for non-technical users (large readable buttons, clear icons, plain Spanish/English copy, subtle usage pill showing remaining Go quota).

- [ ] **Step 4: Run tests to verify pass**

Run: `pnpm test`
Expected: PASS.

- [ ] **Step 5: Commit**

```powershell
git add src/ index.html
git commit -m "feat: crear interfaz bilingüe de onboarding, barra flotante y ajustes"
```

---

### Task 9: Transparent Click-Through Overlay Window & Windows Packaging Verification

**Files:**
- Create: `src/overlay/geometry.ts`, `src/overlay/OverlayApp.tsx`, `src/overlay/main.tsx`, `src-tauri/binaries/README.md`
- Modify: `overlay.html`, `vite.config.ts` (multi-page build for `index.html` + `overlay.html`), `src-tauri/tauri.conf.json` (Windows NSIS/MSI bundler & sidecar declarations)
- Test: `src/overlay/__tests__/geometry.test.ts`

**Interfaces:**
- Consumes: Tauri events `overlay:highlight`, `overlay:clear`, `overlay:control_border`
- Produces:
  - `export function placeCallout(target: Rect, calloutSize: { width: number; height: number }, viewport: { width: number; height: number }): { x: number; y: number; placement: 'top' | 'bottom' | 'left' | 'right' }`

- [ ] **Step 1: Write failing test in `src/overlay/__tests__/geometry.test.ts`**

Test that `placeCallout` keeps the callout card strictly within `[8, viewport.width - callout.width - 8]` and `[8, viewport.height - callout.height - 8]` when target is at top-left `(0, 0)`, bottom-right `(1900, 1060)`, and center `(900, 500)`.

- [ ] **Step 2: Run test to verify it fails**

Run: `pnpm test src/overlay/__tests__/geometry.test.ts`
Expected: FAIL.

- [ ] **Step 3: Implement `geometry.ts`, `OverlayApp.tsx`, `overlay/main.tsx`, `overlay.html`, `vite.config.ts`, and `src-tauri/binaries/README.md`**

- `OverlayApp.tsx`: full-viewport transparent canvas/DOM with `pointer-events: none`; renders pulsing accent ring around `target.bbox`, clamped callout card with plain-language step text, and subtle animated screen border while `controlBorder` is true. Clears immediately on `overlay:clear`.
- `src-tauri/binaries/README.md`: exact instructions & filenames (`whisper-cli-x86_64-pc-windows-msvc.exe`, `piper-x86_64-pc-windows-msvc.exe`) for bundling local voice sidecars into the Windows `.msi`/`.exe` installer.

- [ ] **Step 4: Run full verification suite**

Run:
- `pnpm test` → Expected: PASS (all frontend + overlay tests pass).
- `pnpm build` → Expected: PASS (builds both `index.html` and `overlay.html`).
- `cargo test --manifest-path src-tauri/Cargo.toml` → Expected: PASS (all Rust unit tests pass).
- `cargo check --manifest-path src-tauri/Cargo.toml` → Expected: PASS (zero errors).

- [ ] **Step 5: Commit**

```powershell
git add src/overlay overlay.html vite.config.ts src-tauri/tauri.conf.json src-tauri/binaries/README.md
git commit -m "feat: agregar overlay transparente y configuración de empaquetado Windows"
```
