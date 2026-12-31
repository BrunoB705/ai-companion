import { type FormEvent, useEffect, useRef, useState } from "react";
import { t, toFriendlyError } from "../i18n";
import {
  DEFAULT_VOICE_ID,
  downloadVoicePack,
  getUsage,
  getVoicePackStatus,
  hasDeepgramApiKey,
  listModels,
  onVoiceDownloadProgress,
  saveDeepgramApiKey,
  saveSettings,
  validateAndSaveApiKey,
  type AppSettings,
  type EchoGuardMode,
  type Language,
  type MouseSpeed,
  type ReasoningMode,
  type UsageSnapshot,
  type VisionModelInfo,
  type VoicePackStatus,
} from "../lib/tauri";

export interface SettingsModalProps {
  open: boolean;
  settings: AppSettings;
  onClose: () => void;
  onSettingsSaved: (updated: AppSettings) => void;
  onUsageUpdated: (usage: UsageSnapshot) => void;
}

export function SettingsModal({
  open,
  settings,
  onClose,
  onSettingsSaved,
  onUsageUpdated,
}: SettingsModalProps) {
  const [language, setLanguage] = useState<Language>(settings.language);
  const [modelId, setModelId] = useState<string>(settings.modelId ?? "");
  const [mouseSpeed, setMouseSpeed] = useState<MouseSpeed>(settings.mouseSpeed);
  const [reasoningMode, setReasoningMode] = useState<ReasoningMode>(
    settings.reasoningMode ?? "auto",
  );
  const [bargeInEnabled, setBargeInEnabled] = useState<boolean>(
    settings.bargeInEnabled ?? true,
  );
  const [echoGuardMode, setEchoGuardMode] = useState<EchoGuardMode>(
    settings.echoGuardMode ?? "standard",
  );
  const [vadSilenceMs, setVadSilenceMs] = useState<number>(
    settings.vadSilenceMs ?? 600,
  );
  const [hotkey, setHotkey] = useState<string>(settings.hotkey);

  const [models, setModels] = useState<VisionModelInfo[]>([]);
  const [loadingModels, setLoadingModels] = useState(false);

  const [voiceStatus, setVoiceStatus] = useState<VoicePackStatus | null>(null);
  const [downloadingVoice, setDownloadingVoice] = useState(false);
  const [voiceProgress, setVoiceProgress] = useState(0);

  const [usage, setUsage] = useState<UsageSnapshot | null>(null);

  const [newApiKey, setNewApiKey] = useState("");
  const [updatingKey, setUpdatingKey] = useState(false);
  const [keyNotice, setKeyNotice] = useState<string | null>(null);

  const [deepgramConfigured, setDeepgramConfigured] = useState(false);
  const [deepgramKey, setDeepgramKey] = useState("");
  const [savingDeepgram, setSavingDeepgram] = useState(false);
  const [deepgramNotice, setDeepgramNotice] = useState<string | null>(null);

  const [saving, setSaving] = useState(false);
  const [savedNotice, setSavedNotice] = useState<string | null>(null);
  const [errorMessage, setErrorMessage] = useState<string | null>(null);

  const onCloseRef = useRef(onClose);
  const onUsageUpdatedRef = useRef(onUsageUpdated);
  const settingsRef = useRef(settings);

  useEffect(() => {
    onCloseRef.current = onClose;
    onUsageUpdatedRef.current = onUsageUpdated;
    settingsRef.current = settings;
  }, [onClose, onUsageUpdated, settings]);

  const dict = t(language);

  useEffect(() => {
    if (!open) return;
    const current = settingsRef.current;
    setLanguage(current.language);
    setModelId(current.modelId ?? "");
    setMouseSpeed(current.mouseSpeed);
    setReasoningMode(current.reasoningMode ?? "auto");
    setBargeInEnabled(current.bargeInEnabled ?? true);
    setEchoGuardMode(current.echoGuardMode ?? "standard");
    setVadSilenceMs(current.vadSilenceMs ?? 600);
    setHotkey(current.hotkey);
    setErrorMessage(null);
    setSavedNotice(null);
    setKeyNotice(null);
    setDeepgramNotice(null);

    let cancelled = false;

    setLoadingModels(true);
    void listModels()
      .then((result) => {
        if (!cancelled) {
          setModels(result);
        }
      })
      .catch(() => {
        // Keep current model list empty if unavailable (e.g., key missing).
      })
      .finally(() => {
        if (!cancelled) {
          setLoadingModels(false);
        }
      });

    void getVoicePackStatus()
      .then((status) => {
        if (!cancelled) setVoiceStatus(status);
      })
      .catch(() => {});

    void hasDeepgramApiKey()
      .then((configured) => {
        if (!cancelled) setDeepgramConfigured(Boolean(configured));
      })
      .catch(() => {});

    void getUsage()
      .then((snap) => {
        if (!cancelled) {
          setUsage(snap);
          onUsageUpdatedRef.current(snap);
        }
      })
      .catch(() => {});

    let unlisten: (() => void) | undefined;
    void onVoiceDownloadProgress((payload) => {
      if (cancelled) return;
      const pct =
        payload.total > 0
          ? Math.min(100, Math.max(0, Math.round((payload.downloaded / payload.total) * 100)))
          : 0;
      setVoiceProgress(pct);
    }).then((fn) => {
      if (cancelled) {
        fn();
      } else {
        unlisten = fn;
      }
    });

    const onKeyDown = (event: KeyboardEvent) => {
      if (event.key === "Escape") {
        onCloseRef.current();
      }
    };
    window.addEventListener("keydown", onKeyDown);

    return () => {
      cancelled = true;
      unlisten?.();
      window.removeEventListener("keydown", onKeyDown);
    };
  }, [open]);

  if (!open) return null;

  async function handleSave(e: FormEvent) {
    e.preventDefault();
    setErrorMessage(null);
    setSavedNotice(null);
    setSaving(true);

    const updated: AppSettings = {
      ...settings,
      language,
      modelId: modelId || null,
      mouseSpeed,
      reasoningMode,
      bargeInEnabled,
      echoGuardMode,
      vadSilenceMs,
      hotkey: hotkey.trim() || "Ctrl+Shift+Space",
      voiceId:
        language !== settings.language
          ? DEFAULT_VOICE_ID[language]
          : settings.voiceId,
    };

    try {
      await saveSettings(updated);
      onSettingsSaved(updated);
      setSavedNotice(dict.settings.savedNotice);
    } catch (err) {
      setErrorMessage(toFriendlyError(err, language));
    } finally {
      setSaving(false);
    }
  }

  async function handleUpdateApiKey() {
    const trimmed = newApiKey.trim();
    if (!trimmed) {
      setErrorMessage(dict.onboarding.apiKeyEmpty);
      return;
    }

    setErrorMessage(null);
    setKeyNotice(null);
    setUpdatingKey(true);
    try {
      const result = await validateAndSaveApiKey(trimmed);
      setModels(result.models);
      setModelId(result.selectedModel);
      onSettingsSaved({ ...settingsRef.current, modelId: result.selectedModel });
      setUsage(result.usage);
      onUsageUpdated(result.usage);
      setNewApiKey("");
      setKeyNotice(dict.settings.apiKeyUpdated);
    } catch (err) {
      setErrorMessage(toFriendlyError(err, language));
    } finally {
      setUpdatingKey(false);
    }
  }

  async function handleSaveDeepgramKey(clear = false) {
    const value = clear ? "" : deepgramKey.trim();
    if (!clear && !value) return;
    setErrorMessage(null);
    setDeepgramNotice(null);
    setSavingDeepgram(true);
    try {
      const configured = await saveDeepgramApiKey(value);
      setDeepgramConfigured(configured);
      setDeepgramKey("");
      setDeepgramNotice(
        configured ? dict.settings.deepgramSaved : dict.settings.deepgramCleared,
      );
    } catch (err) {
      setErrorMessage(toFriendlyError(err, language));
    } finally {
      setSavingDeepgram(false);
    }
  }

  async function handleDownloadVoice() {
    setErrorMessage(null);
    setDownloadingVoice(true);
    setVoiceProgress(0);
    try {
      const status = await downloadVoicePack(language);
      setVoiceStatus(status);
      setVoiceProgress(100);
    } catch (err) {
      setErrorMessage(toFriendlyError(err, language));
    } finally {
      setDownloadingVoice(false);
    }
  }

  const remaining = (used: number) =>
    Math.max(0, Math.min(100, Math.round(100 - used)));

  return (
    <div
      className="fixed inset-0 z-50 flex items-start justify-center overflow-y-auto bg-stone-900/50 p-3 backdrop-blur-xs"
      role="presentation"
    >
      <div
        role="dialog"
        aria-modal="true"
        aria-labelledby="settings-title"
        className="w-full max-w-md space-y-4 rounded-2xl border border-stone-200 bg-white p-4 text-stone-900 shadow-xl"
      >
        <div className="flex items-center justify-between gap-2 border-b border-stone-200 pb-3">
          <h2 id="settings-title" className="text-lg font-bold text-stone-900">
            {dict.settings.title}
          </h2>
          <button
            type="button"
            onClick={onClose}
            aria-label={dict.settings.closeBtn}
            className="min-h-9 rounded-lg border border-stone-200 px-3 py-1 text-sm font-semibold text-stone-700 hover:bg-stone-100 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-blue-600"
          >
            {dict.settings.closeBtn}
          </button>
        </div>

        {errorMessage && (
          <div
            role="alert"
            className="rounded-xl border border-amber-300 bg-amber-50 px-3 py-2 text-sm font-medium text-amber-950"
          >
            {errorMessage}
          </div>
        )}

        <form onSubmit={handleSave} className="space-y-4">
          {/* Language */}
          <div className="space-y-1.5">
            <label
              htmlFor="settings-language"
              className="block text-sm font-semibold text-stone-800"
            >
              {dict.settings.languageLabel}
            </label>
            <select
              id="settings-language"
              value={language}
              onChange={(e) => setLanguage(e.target.value as Language)}
              className="min-h-10 w-full rounded-xl border border-stone-300 bg-white px-3 text-sm text-stone-900 focus:border-blue-700 focus:outline-none focus:ring-2 focus:ring-blue-600/30"
            >
              <option value="es">{dict.languages.es}</option>
              <option value="en">{dict.languages.en}</option>
            </select>
          </div>

          {/* Model selector */}
          <div className="space-y-1.5">
            <label
              htmlFor="settings-model"
              className="block text-sm font-semibold text-stone-800"
            >
              {dict.settings.modelLabel}
            </label>
            <select
              id="settings-model"
              value={modelId}
              onChange={(e) => setModelId(e.target.value)}
              disabled={loadingModels || models.length === 0}
              className="min-h-10 w-full rounded-xl border border-stone-300 bg-white px-3 text-sm text-stone-900 disabled:bg-stone-100 focus:border-blue-700 focus:outline-none focus:ring-2 focus:ring-blue-600/30"
            >
              {loadingModels && <option value="">{dict.settings.modelLoading}</option>}
              {!loadingModels && models.length === 0 && (
                <option value={modelId}>{modelId || dict.settings.modelEmpty}</option>
              )}
              {models.map((m) => (
                <option key={m.id} value={m.id}>
                  {m.name}
                </option>
              ))}
            </select>
            <p className="text-xs text-stone-600">{dict.settings.modelHint}</p>
          </div>

          {/* Reasoning / thinking level */}
          <div className="space-y-1.5">
            <label
              htmlFor="settings-reasoning"
              className="block text-sm font-semibold text-stone-800"
            >
              {dict.settings.reasoningLabel}
            </label>
            <select
              id="settings-reasoning"
              value={reasoningMode}
              onChange={(e) => setReasoningMode(e.target.value as ReasoningMode)}
              className="min-h-10 w-full rounded-xl border border-stone-300 bg-white px-3 text-sm text-stone-900 focus:border-blue-700 focus:outline-none focus:ring-2 focus:ring-blue-600/30"
            >
              {(["auto", "none", "low", "high"] as const).map((mode) => (
                <option key={mode} value={mode}>
                  {dict.settings.reasoningModes[mode]}
                </option>
              ))}
            </select>
            <p className="text-xs text-stone-600">{dict.settings.reasoningHint}</p>
          </div>

          {/* Mouse speed */}
          <div className="space-y-1.5">
            <span className="block text-sm font-semibold text-stone-800">
              {dict.settings.mouseSpeedLabel}
            </span>
            <div className="grid grid-cols-3 gap-2">
              {(["slow", "normal", "fast"] as const).map((speed) => {
                const active = mouseSpeed === speed;
                return (
                  <button
                    key={speed}
                    type="button"
                    aria-pressed={active}
                    onClick={() => setMouseSpeed(speed)}
                    className={`min-h-10 rounded-xl border text-sm font-semibold transition focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-blue-600 ${
                      active
                        ? "border-blue-700 bg-blue-50 text-blue-900"
                        : "border-stone-200 bg-white text-stone-700 hover:bg-stone-50"
                    }`}
                  >
                    {dict.settings.mouseSpeeds[speed]}
                  </button>
                );
              })}
            </div>
          </div>

          {/* Hotkey */}
          <div className="space-y-1.5">
            <label
              htmlFor="settings-hotkey"
              className="block text-sm font-semibold text-stone-800"
            >
              {dict.settings.hotkeyLabel}
            </label>
            <input
              id="settings-hotkey"
              type="text"
              value={hotkey}
              onChange={(e) => setHotkey(e.target.value)}
              className="min-h-10 w-full rounded-xl border border-stone-300 bg-white px-3 text-sm text-stone-900 focus:border-blue-700 focus:outline-none focus:ring-2 focus:ring-blue-600/30"
            />
            <p className="text-xs text-stone-600">{dict.settings.hotkeyHint}</p>
          </div>

          {/* Hands-free voice tuning */}
          <div className="space-y-2.5 rounded-xl border border-stone-200 bg-stone-50 p-3">
            <label className="flex items-center gap-2 text-sm font-medium text-stone-800">
              <input
                type="checkbox"
                checked={bargeInEnabled}
                onChange={(e) => setBargeInEnabled(e.target.checked)}
                className="h-4 w-4 rounded border-stone-300 text-blue-700 focus:ring-blue-600"
              />
              {dict.settings.bargeInLabel}
            </label>

            <div className="grid grid-cols-2 gap-2">
              <div className="space-y-1">
                <label
                  htmlFor="settings-echo-guard"
                  className="block text-xs font-semibold text-stone-700"
                >
                  {dict.settings.echoGuardLabel}
                </label>
                <select
                  id="settings-echo-guard"
                  value={echoGuardMode}
                  onChange={(e) => setEchoGuardMode(e.target.value as EchoGuardMode)}
                  className="min-h-9 w-full rounded-lg border border-stone-300 bg-white px-2 text-xs text-stone-900 focus:border-blue-700 focus:outline-none focus:ring-2 focus:ring-blue-600/30"
                >
                  <option value="standard">{dict.settings.echoGuardStandard}</option>
                  <option value="speakerSafe">{dict.settings.echoGuardSpeakerSafe}</option>
                </select>
              </div>
              <div className="space-y-1">
                <label
                  htmlFor="settings-vad-silence"
                  className="block text-xs font-semibold text-stone-700"
                >
                  {dict.settings.vadSilenceLabel}
                </label>
                <select
                  id="settings-vad-silence"
                  value={vadSilenceMs}
                  onChange={(e) => setVadSilenceMs(Number(e.target.value))}
                  className="min-h-9 w-full rounded-lg border border-stone-300 bg-white px-2 text-xs text-stone-900 focus:border-blue-700 focus:outline-none focus:ring-2 focus:ring-blue-600/30"
                >
                  <option value={450}>450 ms</option>
                  <option value={600}>600 ms</option>
                  <option value={900}>900 ms</option>
                </select>
              </div>
            </div>
          </div>

          {savedNotice && (
            <p className="rounded-xl border border-emerald-200 bg-emerald-50 px-3 py-2 text-sm font-medium text-emerald-900">
              {savedNotice}
            </p>
          )}

          <button
            type="submit"
            disabled={saving}
            className="min-h-11 w-full rounded-xl bg-blue-700 px-4 py-2 text-sm font-bold text-white transition hover:bg-blue-800 disabled:opacity-60 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-blue-600 focus-visible:ring-offset-2"
          >
            {saving ? dict.settings.saving : dict.settings.saveBtn}
          </button>
        </form>

        {/* Usage snapshot */}
        {usage && (
          <section className="space-y-2 border-t border-stone-200 pt-3">
            <h3 className="text-sm font-bold text-stone-900">
              {dict.settings.usageTitle}
            </h3>
            <div className="grid grid-cols-3 gap-2 text-center">
              {(
                [
                  { label: dict.settings.usageRolling, pct: remaining(usage.rolling.percent) },
                  { label: dict.settings.usageWeekly, pct: remaining(usage.weekly.percent) },
                  { label: dict.settings.usageMonthly, pct: remaining(usage.monthly.percent) },
                ] as const
              ).map((item) => (
                <div
                  key={item.label}
                  className="rounded-xl border border-stone-200 bg-stone-50 p-2"
                >
                  <p className="text-xs text-stone-600">{item.label}</p>
                  <p className="text-sm font-bold text-stone-900">
                    {dict.settings.usageRemaining(item.pct)}
                  </p>
                </div>
              ))}
            </div>
          </section>
        )}

        {/* Voice pack status */}
        <section className="space-y-2.5 border-t border-stone-200 pt-3">
          <h3 className="text-sm font-bold text-stone-900">
            {dict.settings.voiceTitle}
          </h3>
          {voiceStatus && (
            <ul className="space-y-1 text-xs text-stone-700">
              <li className="flex justify-between">
                <span>{dict.settings.voiceWhisper}</span>
                <span
                  className={
                    voiceStatus.whisperReady
                      ? "font-semibold text-emerald-700"
                      : "font-semibold text-stone-500"
                  }
                >
                  {voiceStatus.whisperReady
                    ? dict.settings.voiceReady
                    : dict.settings.voiceMissing}
                </span>
              </li>
              <li className="flex justify-between">
                <span>{dict.settings.voiceSpanish}</span>
                <span
                  className={
                    voiceStatus.piperEsReady
                      ? "font-semibold text-emerald-700"
                      : "font-semibold text-stone-500"
                  }
                >
                  {voiceStatus.piperEsReady
                    ? dict.settings.voiceReady
                    : dict.settings.voiceMissing}
                </span>
              </li>
              <li className="flex justify-between">
                <span>{dict.settings.voiceEnglish}</span>
                <span
                  className={
                    voiceStatus.piperEnReady
                      ? "font-semibold text-emerald-700"
                      : "font-semibold text-stone-500"
                  }
                >
                  {voiceStatus.piperEnReady
                    ? dict.settings.voiceReady
                    : dict.settings.voiceMissing}
                </span>
              </li>
            </ul>
          )}

          {downloadingVoice && (
            <div className="h-2.5 w-full overflow-hidden rounded-full bg-stone-200">
              <div
                role="progressbar"
                aria-valuemin={0}
                aria-valuemax={100}
                aria-valuenow={voiceProgress}
                className="h-full rounded-full bg-blue-700 transition-all"
                style={{ width: `${voiceProgress}%` }}
              />
            </div>
          )}

          <button
            type="button"
            onClick={handleDownloadVoice}
            disabled={downloadingVoice}
            className="min-h-10 w-full rounded-xl border border-stone-300 bg-white px-3 py-2 text-sm font-semibold text-stone-900 hover:bg-stone-100 disabled:opacity-60 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-blue-600"
          >
            {downloadingVoice
              ? dict.settings.voiceDownloading
              : dict.settings.voiceDownloadBtn}
          </button>
        </section>

        {/* Update API Key */}
        <section className="space-y-2 border-t border-stone-200 pt-3">
          <h3 className="text-sm font-bold text-stone-900">
            {dict.settings.apiKeyTitle}
          </h3>
          <label
            htmlFor="settings-api-key"
            className="block text-xs font-semibold text-stone-700"
          >
            {dict.onboarding.apiKeyLabel}
          </label>
          <div className="flex gap-2">
            <input
              id="settings-api-key"
              type="password"
              value={newApiKey}
              onChange={(e) => setNewApiKey(e.target.value)}
              placeholder={dict.settings.apiKeyPlaceholder}
              autoComplete="off"
              className="min-h-10 min-w-0 flex-1 rounded-xl border border-stone-300 bg-white px-3 text-sm text-stone-900 focus:border-blue-700 focus:outline-none focus:ring-2 focus:ring-blue-600/30"
            />
            <button
              type="button"
              onClick={handleUpdateApiKey}
              disabled={updatingKey}
              className="min-h-10 shrink-0 rounded-xl bg-stone-900 px-3.5 text-sm font-semibold text-white hover:bg-stone-800 disabled:opacity-60 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-stone-700"
            >
              {updatingKey
                ? dict.settings.apiKeySaving
                : dict.settings.apiKeySaveBtn}
            </button>
          </div>
          {keyNotice && (
            <p className="rounded-lg bg-emerald-50 px-3 py-1.5 text-xs font-medium text-emerald-900">
              {keyNotice}
            </p>
          )}
        </section>

        {/* Optional Deepgram STT key */}
        <section className="space-y-2 border-t border-stone-200 pt-3">
          <div className="flex items-center justify-between gap-2">
            <h3 className="text-sm font-bold text-stone-900">
              {dict.settings.deepgramTitle}
            </h3>
            <span
              className={`text-xs font-semibold ${
                deepgramConfigured ? "text-emerald-700" : "text-stone-500"
              }`}
            >
              {deepgramConfigured
                ? dict.settings.deepgramConfigured
                : dict.settings.deepgramNotConfigured}
            </span>
          </div>
          <p className="text-xs text-stone-600">{dict.settings.deepgramHint}</p>
          <div className="flex gap-2">
            <input
              id="settings-deepgram-key"
              type="password"
              value={deepgramKey}
              onChange={(e) => setDeepgramKey(e.target.value)}
              placeholder={dict.settings.deepgramPlaceholder}
              autoComplete="off"
              className="min-h-10 min-w-0 flex-1 rounded-xl border border-stone-300 bg-white px-3 text-sm text-stone-900 focus:border-blue-700 focus:outline-none focus:ring-2 focus:ring-blue-600/30"
            />
            <button
              type="button"
              onClick={() => void handleSaveDeepgramKey(false)}
              disabled={savingDeepgram || !deepgramKey.trim()}
              className="min-h-10 shrink-0 rounded-xl bg-stone-900 px-3.5 text-sm font-semibold text-white hover:bg-stone-800 disabled:opacity-50 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-stone-700"
            >
              {dict.settings.deepgramSaveBtn}
            </button>
            {deepgramConfigured && (
              <button
                type="button"
                onClick={() => void handleSaveDeepgramKey(true)}
                disabled={savingDeepgram}
                className="min-h-10 shrink-0 rounded-xl border border-stone-300 bg-white px-3 text-sm font-semibold text-stone-700 hover:bg-stone-100 disabled:opacity-50"
              >
                {dict.settings.deepgramClearBtn}
              </button>
            )}
          </div>
          {deepgramNotice && (
            <p className="rounded-lg bg-emerald-50 px-3 py-1.5 text-xs font-medium text-emerald-900">
              {deepgramNotice}
            </p>
          )}
        </section>
      </div>
    </div>
  );
}
