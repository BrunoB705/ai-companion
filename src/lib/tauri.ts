import { invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";

export type Language = "es" | "en";
export type CompanionMode = "guide" | "auto";
export type MouseSpeed = "slow" | "normal" | "fast";
export type ReasoningMode = "auto" | "none" | "low" | "high";
export type VoiceMode = "pushToTalk" | "handsFree";
export type EchoGuardMode = "standard" | "speakerSafe";

export interface AppSettings {
  language: Language;
  mode: CompanionMode;
  modelId: string | null;
  mouseSpeed: MouseSpeed;
  reasoningMode?: ReasoningMode;
  hotkey: string;
  voiceId: string;
  onboardingComplete: boolean;
  voiceMode?: VoiceMode;
  vadSilenceMs?: number;
  bargeInEnabled?: boolean;
  echoGuardMode?: EchoGuardMode;
}

export interface VoiceDiagnostics {
  handsFreeActive: boolean;
  whisperBackend: string;
  whisperModel: string | null;
  vadReady: boolean;
}

export interface VisionModelInfo {
  id: string;
  name: string;
  zdr: boolean;
  monthlyGoUsd: number | null;
}

export interface UsageMeter {
  status: string;
  percent: number;
  resetsAt: string;
}

export interface UsageSnapshot {
  rolling: UsageMeter;
  weekly: UsageMeter;
  monthly: UsageMeter;
}

export interface ValidateKeyResult {
  models: VisionModelInfo[];
  selectedModel: string;
  usage: UsageSnapshot;
}

export interface VoicePackStatus {
  whisperReady: boolean;
  piperEsReady: boolean;
  piperEnReady: boolean;
}

export type AgentState =
  | "idle"
  | "listening"
  | "capturing"
  | "thinking"
  | "guiding"
  | "awaitingConfirmation"
  | "acting"
  | "verifying"
  | "speaking"
  | "aborted";

export interface LatencyPercentiles {
  count: number;
  p50Ms: number;
  p95Ms: number;
}

export interface LatencySummary {
  totalTurns: number;
  cancelledTurns: number;
  cacheHits: number;
  stt: LatencyPercentiles;
  context: LatencyPercentiles;
  llmTtft: LatencyPercentiles;
  llmTotal: LatencyPercentiles;
  firstSentence: LatencyPercentiles;
  ttsSynthFirst: LatencyPercentiles;
  timeToFirstAudio: LatencyPercentiles;
}

export interface AgentMessagePayload {
  text: string;
  speech?: string | null;
}

export interface ConfirmationRequestPayload {
  id: string;
  summary: string;
  reason: string;
}

export interface VoiceDownloadProgressPayload {
  assetId: string;
  downloaded: number;
  total: number;
}

export interface OverlayHighlightPayload {
  bbox: {
    x: number;
    y: number;
    width: number;
    height: number;
  };
  message: string;
  stepDoneButton: boolean;
}

export const DEFAULT_VOICE_ID: Record<Language, string> = {
  es: "es_ES-davefx-medium",
  en: "en_US-lessac-medium",
};

export function getSettings(): Promise<AppSettings> {
  return invoke<AppSettings>("get_settings");
}

export function saveSettings(settings: AppSettings): Promise<void> {
  return invoke<void>("save_settings", { settings });
}

export function validateAndSaveApiKey(apiKey: string): Promise<ValidateKeyResult> {
  return invoke<ValidateKeyResult>("validate_and_save_api_key", { apiKey });
}

export function listModels(): Promise<VisionModelInfo[]> {
  return invoke<VisionModelInfo[]>("list_models");
}

export function getUsage(): Promise<UsageSnapshot> {
  return invoke<UsageSnapshot>("get_usage");
}

export function startVoiceInput(): Promise<void> {
  return invoke<void>("start_voice_input");
}

export function stopVoiceInput(): Promise<string> {
  return invoke<string>("stop_voice_input");
}

export function setHandsFreeActive(active: boolean): Promise<boolean> {
  return invoke<boolean>("set_hands_free_active", { active });
}

export function getVoiceDiagnostics(): Promise<VoiceDiagnostics> {
  return invoke<VoiceDiagnostics>("get_voice_diagnostics");
}

export function hasDeepgramApiKey(): Promise<boolean> {
  return invoke<boolean>("has_deepgram_api_key");
}

export function saveDeepgramApiKey(apiKey: string): Promise<boolean> {
  return invoke<boolean>("save_deepgram_api_key", { apiKey });
}

export function sendTextMessage(text: string): Promise<void> {
  return invoke<void>("send_text_message", { text });
}

export function advanceGuideStep(): Promise<void> {
  return invoke<void>("advance_guide_step");
}

export function respondConfirmation(approved: boolean): Promise<void> {
  return invoke<void>("respond_confirmation", { approved });
}

export function stopAgent(): Promise<void> {
  return invoke<void>("stop_agent");
}

export function downloadVoicePack(lang: Language): Promise<VoicePackStatus> {
  return invoke<VoicePackStatus>("download_voice_pack", { lang });
}

export function getVoicePackStatus(): Promise<VoicePackStatus> {
  return invoke<VoicePackStatus>("get_voice_pack_status");
}

export function getLatencySummary(): Promise<LatencySummary> {
  return invoke<LatencySummary>("get_latency_summary");
}

export function setDockSize(width: number, height: number): Promise<void> {
  return invoke<void>("set_dock_size", { width, height }).catch(() => {
    // Ignore when running outside the Tauri runtime (e.g. unit tests or browser preview).
  });
}

export function onAgentState(cb: (state: AgentState) => void): Promise<UnlistenFn> {
  return listen<AgentState>("agent:state", (event) => cb(event.payload));
}

export function onAgentTextDelta(cb: (delta: string) => void): Promise<UnlistenFn> {
  return listen<string>("agent:text_delta", (event) => cb(event.payload));
}

export function onVoiceTranscript(cb: (text: string) => void): Promise<UnlistenFn> {
  return listen<string>("voice:transcript", (event) => cb(event.payload));
}

export function onHandsFreeState(cb: (active: boolean) => void): Promise<UnlistenFn> {
  return listen<boolean>("voice:hands_free_state", (event) => cb(event.payload));
}

export function onAgentMessage(
  cb: (payload: AgentMessagePayload) => void,
): Promise<UnlistenFn> {
  return listen<AgentMessagePayload>("agent:message", (event) => cb(event.payload));
}

export function onAgentConfirmation(
  cb: (payload: ConfirmationRequestPayload) => void,
): Promise<UnlistenFn> {
  return listen<ConfirmationRequestPayload>("agent:confirmation", (event) => cb(event.payload));
}

export function onAgentError(cb: (message: string) => void): Promise<UnlistenFn> {
  return listen<string>("agent:error", (event) => cb(event.payload));
}

export function onVoiceDownloadProgress(
  cb: (payload: VoiceDownloadProgressPayload) => void,
): Promise<UnlistenFn> {
  return listen<VoiceDownloadProgressPayload>("voice:download_progress", (event) =>
    cb(event.payload),
  );
}

export function onOpenSettings(cb: () => void): Promise<UnlistenFn> {
  return listen<null>("ui:open_settings", () => cb());
}

export function onOverlayHighlight(
  cb: (payload: OverlayHighlightPayload) => void,
): Promise<UnlistenFn> {
  return listen<OverlayHighlightPayload>("overlay:highlight", (event) => cb(event.payload));
}

export function onOverlayClear(cb: () => void): Promise<UnlistenFn> {
  return listen<null>("overlay:clear", () => cb());
}

export function onOverlayControlBorder(cb: (active: boolean) => void): Promise<UnlistenFn> {
  return listen<boolean>("overlay:control_border", (event) => cb(event.payload));
}
