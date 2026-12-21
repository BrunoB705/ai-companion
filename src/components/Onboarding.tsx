import { type FormEvent, useEffect, useRef, useState } from "react";
import { t, toFriendlyError } from "../i18n";
import {
  DEFAULT_VOICE_ID,
  downloadVoicePack,
  onVoiceDownloadProgress,
  saveSettings,
  startVoiceInput,
  stopVoiceInput,
  validateAndSaveApiKey,
  type AppSettings,
  type Language,
} from "../lib/tauri";

type OnboardingStep = "language" | "apiKey" | "voice" | "ready";

const STEP_ORDER: OnboardingStep[] = ["language", "apiKey", "voice", "ready"];

export interface OnboardingProps {
  settings: AppSettings;
  onLanguageChange: (lang: Language) => void;
  onComplete: (updated: AppSettings) => Promise<void> | void;
}

export function Onboarding({
  settings,
  onLanguageChange,
  onComplete,
}: OnboardingProps) {
  const [step, setStep] = useState<OnboardingStep>("language");
  const [apiKey, setApiKey] = useState("");
  const [selectedModelId, setSelectedModelId] = useState<string | null>(
    settings.modelId,
  );
  const [apiError, setApiError] = useState<string | null>(null);
  const [validating, setValidating] = useState(false);

  const [downloadingVoice, setDownloadingVoice] = useState(false);
  const [voiceReady, setVoiceReady] = useState(false);
  const [voiceProgress, setVoiceProgress] = useState(0);
  const [voiceError, setVoiceError] = useState<string | null>(null);

  const [testingMic, setTestingMic] = useState(false);
  const [micResult, setMicResult] = useState<string | null>(null);
  const [micNotice, setMicNotice] = useState<string | null>(null);

  const [saving, setSaving] = useState(false);
  const [saveError, setSaveError] = useState<string | null>(null);

  const mountedRef = useRef(true);
  const dict = t(settings.language);
  const stepIndex = STEP_ORDER.indexOf(step) + 1;

  useEffect(() => {
    mountedRef.current = true;
    let disposed = false;
    let unlisten: (() => void) | undefined;

    void onVoiceDownloadProgress((payload) => {
      if (disposed || !mountedRef.current) return;
      const pct =
        payload.total > 0
          ? Math.min(100, Math.max(0, Math.round((payload.downloaded / payload.total) * 100)))
          : 0;
      setVoiceProgress(pct);
    }).then((fn) => {
      if (disposed) {
        fn();
      } else {
        unlisten = fn;
      }
    });

    return () => {
      mountedRef.current = false;
      disposed = true;
      unlisten?.();
    };
  }, []);

  async function handleValidateApiKey(e: FormEvent) {
    e.preventDefault();
    setApiError(null);

    const trimmed = apiKey.trim();
    if (!trimmed) {
      setApiError(dict.onboarding.apiKeyEmpty);
      return;
    }

    setValidating(true);
    try {
      const result = await validateAndSaveApiKey(trimmed);
      if (!mountedRef.current) return;
      setSelectedModelId(result.selectedModel);
      setStep("voice");
    } catch (err) {
      if (!mountedRef.current) return;
      setApiError(toFriendlyError(err, settings.language));
    } finally {
      if (mountedRef.current) {
        setValidating(false);
      }
    }
  }

  function handleDownloadVoice() {
    setVoiceError(null);
    setDownloadingVoice(true);
    setVoiceProgress(0);

    void downloadVoicePack(settings.language)
      .then(() => {
        if (!mountedRef.current) return;
        setVoiceProgress(100);
        setVoiceReady(true);
      })
      .catch((err) => {
        if (!mountedRef.current) return;
        setVoiceError(toFriendlyError(err, settings.language));
      })
      .finally(() => {
        if (mountedRef.current) {
          setDownloadingVoice(false);
        }
      });
  }

  async function handleMicTestToggle() {
    setMicNotice(null);
    setMicResult(null);

    if (!testingMic) {
      try {
        await startVoiceInput();
        if (mountedRef.current) {
          setTestingMic(true);
        }
      } catch (err) {
        if (mountedRef.current) {
          setMicNotice(toFriendlyError(err, settings.language));
        }
      }
      return;
    }

    try {
      const transcript = await stopVoiceInput();
      if (!mountedRef.current) return;
      setTestingMic(false);
      if (transcript.trim()) {
        setMicResult(transcript.trim());
      } else {
        setMicNotice(dict.onboarding.micTestNoSpeech);
      }
    } catch (err) {
      if (!mountedRef.current) return;
      setTestingMic(false);
      setMicNotice(toFriendlyError(err, settings.language));
    }
  }

  async function handleFinish() {
    setSaveError(null);
    setSaving(true);
    const updated: AppSettings = {
      ...settings,
      modelId: selectedModelId ?? settings.modelId,
      voiceId: DEFAULT_VOICE_ID[settings.language],
      onboardingComplete: true,
    };

    try {
      await saveSettings(updated);
      if (mountedRef.current) {
        await onComplete(updated);
      }
    } catch (err) {
      if (mountedRef.current) {
        setSaveError(toFriendlyError(err, settings.language));
      }
    } finally {
      if (mountedRef.current) {
        setSaving(false);
      }
    }
  }

  return (
    <div className="min-h-screen bg-stone-50 p-4 text-stone-900">
      <div className="mx-auto max-w-md rounded-2xl border border-stone-200 bg-white p-5 shadow-sm">
        <header className="mb-4 flex items-center justify-between gap-2">
          <div>
            <p className="text-xs font-semibold uppercase tracking-wide text-blue-700">
              {dict.onboarding.stepLabel(stepIndex, STEP_ORDER.length)}
            </p>
            <h1 className="text-lg font-bold text-stone-900">
              {dict.onboarding.welcomeTitle}
            </h1>
          </div>

          <div
            className="flex rounded-lg border border-stone-200 bg-stone-100 p-0.5"
            role="group"
            aria-label={dict.settings.languageLabel}
          >
            {(["es", "en"] as const).map((code) => {
              const active = settings.language === code;
              return (
                <button
                  key={code}
                  type="button"
                  onClick={() => onLanguageChange(code)}
                  aria-pressed={active}
                  className={`rounded-md px-2.5 py-1 text-xs font-semibold transition focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-blue-600 ${
                    active
                      ? "bg-white text-blue-800 shadow-xs"
                      : "text-stone-600 hover:text-stone-900"
                  }`}
                >
                  {code.toUpperCase()}
                </button>
              );
            })}
          </div>
        </header>

        <div className="mb-5 flex gap-1.5" aria-hidden="true">
          {STEP_ORDER.map((item, idx) => (
            <div
              key={item}
              className={`h-1.5 flex-1 rounded-full ${
                idx < stepIndex ? "bg-blue-700" : "bg-stone-200"
              }`}
            />
          ))}
        </div>

        {step === "language" && (
          <section className="space-y-4">
            <p className="text-sm leading-relaxed text-stone-700">
              {dict.onboarding.welcomeSubtitle}
            </p>

            <div>
              <h2 className="text-base font-bold text-stone-900">
                {dict.onboarding.chooseLanguageTitle}
              </h2>
              <p className="mt-1 text-sm text-stone-600">
                {dict.onboarding.chooseLanguageHint}
              </p>
            </div>

            <div className="grid grid-cols-2 gap-3">
              {(["es", "en"] as const).map((code) => {
                const selected = settings.language === code;
                return (
                  <button
                    key={code}
                    type="button"
                    onClick={() => onLanguageChange(code)}
                    aria-pressed={selected}
                    className={`min-h-14 rounded-xl border-2 px-4 py-3 text-base font-semibold transition focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-blue-600 focus-visible:ring-offset-2 ${
                      selected
                        ? "border-blue-700 bg-blue-50 text-blue-900"
                        : "border-stone-200 bg-white text-stone-800 hover:border-stone-300 hover:bg-stone-50"
                    }`}
                  >
                    {dict.languages[code]}
                  </button>
                );
              })}
            </div>

            <button
              type="button"
              onClick={() => setStep("apiKey")}
              className="min-h-11 w-full rounded-xl bg-blue-700 px-4 py-2.5 text-base font-semibold text-white transition hover:bg-blue-800 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-blue-600 focus-visible:ring-offset-2"
            >
              {dict.onboarding.continueBtn}
            </button>
          </section>
        )}

        {step === "apiKey" && (
          <form onSubmit={handleValidateApiKey} className="space-y-4">
            <div>
              <h2 className="text-base font-bold text-stone-900">
                {dict.onboarding.apiKeyTitle}
              </h2>
              <p className="mt-1 text-sm leading-relaxed text-stone-700">
                {dict.onboarding.apiKeyDescription}
              </p>
            </div>

            <div className="space-y-1.5">
              <label
                htmlFor="onboarding-api-key"
                className="block text-sm font-semibold text-stone-800"
              >
                {dict.onboarding.apiKeyLabel}
              </label>
              <input
                id="onboarding-api-key"
                type="password"
                value={apiKey}
                onChange={(e) => setApiKey(e.target.value)}
                placeholder={dict.onboarding.apiKeyPlaceholder}
                autoComplete="off"
                className="min-h-11 w-full rounded-xl border border-stone-300 bg-white px-3.5 py-2 text-base text-stone-900 placeholder:text-stone-400 focus:border-blue-700 focus:outline-none focus:ring-2 focus:ring-blue-600/30"
              />
              <p className="text-xs text-stone-600">
                {dict.onboarding.apiKeyPrivacyNote}
              </p>
            </div>

            {apiError && (
              <div
                role="alert"
                className="rounded-xl border border-amber-300 bg-amber-50 px-3.5 py-2.5 text-sm font-medium text-amber-950"
              >
                {apiError}
              </div>
            )}

            <div className="flex gap-2.5">
              <button
                type="button"
                onClick={() => setStep("language")}
                className="min-h-11 rounded-xl border border-stone-300 bg-white px-4 py-2.5 text-sm font-semibold text-stone-800 hover:bg-stone-100 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-blue-600"
              >
                {dict.onboarding.backBtn}
              </button>
              <button
                type="submit"
                disabled={validating}
                className="min-h-11 flex-1 rounded-xl bg-blue-700 px-4 py-2.5 text-base font-semibold text-white transition hover:bg-blue-800 disabled:cursor-not-allowed disabled:opacity-60 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-blue-600 focus-visible:ring-offset-2"
              >
                {validating
                  ? dict.onboarding.validating
                  : dict.onboarding.validateAndContinue}
              </button>
            </div>
          </form>
        )}

        {step === "voice" && (
          <section className="space-y-4">
            <div>
              <h2 className="text-base font-bold text-stone-900">
                {dict.onboarding.voiceTitle}
              </h2>
              <p className="mt-1 text-sm leading-relaxed text-stone-700">
                {dict.onboarding.voiceDescription}
              </p>
            </div>

            {(downloadingVoice || voiceProgress > 0) && !voiceReady && (
              <div className="space-y-2 rounded-xl border border-stone-200 bg-stone-50 p-3">
                <div className="flex items-center justify-between text-sm font-semibold text-stone-800">
                  <span>{dict.onboarding.voiceDownloadProgress(voiceProgress)}</span>
                </div>
                <div className="h-3 w-full overflow-hidden rounded-full bg-stone-200">
                  <div
                    role="progressbar"
                    aria-valuemin={0}
                    aria-valuemax={100}
                    aria-valuenow={voiceProgress}
                    className="h-full rounded-full bg-blue-700 transition-all duration-200"
                    style={{ width: `${voiceProgress}%` }}
                  />
                </div>
              </div>
            )}

            {voiceReady && (
              <div className="rounded-xl border border-emerald-300 bg-emerald-50 px-3.5 py-2.5 text-sm font-semibold text-emerald-900">
                {dict.onboarding.voiceDownloadComplete}
              </div>
            )}

            {voiceError && (
              <div
                role="alert"
                className="rounded-xl border border-amber-300 bg-amber-50 px-3.5 py-2.5 text-sm font-medium text-amber-950"
              >
                {voiceError}
              </div>
            )}

            <div className="space-y-2.5">
              {!voiceReady && (
                <button
                  type="button"
                  onClick={handleDownloadVoice}
                  disabled={downloadingVoice}
                  className="min-h-11 w-full rounded-xl bg-blue-700 px-4 py-2.5 text-base font-semibold text-white transition hover:bg-blue-800 disabled:cursor-not-allowed disabled:opacity-60 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-blue-600 focus-visible:ring-offset-2"
                >
                  {downloadingVoice
                    ? dict.onboarding.downloadingVoice
                    : dict.onboarding.downloadVoiceBtn}
                </button>
              )}

              <button
                type="button"
                onClick={() => setStep("ready")}
                className={`min-h-11 w-full rounded-xl px-4 py-2.5 text-base font-semibold transition focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-blue-600 focus-visible:ring-offset-2 ${
                  voiceReady
                    ? "bg-blue-700 text-white hover:bg-blue-800"
                    : "border-2 border-stone-300 bg-white text-stone-900 hover:bg-stone-100"
                }`}
              >
                {voiceReady
                  ? dict.onboarding.continueBtn
                  : dict.onboarding.skipToTextBtn}
              </button>
            </div>
          </section>
        )}

        {step === "ready" && (
          <section className="space-y-4">
            <div>
              <h2 className="text-base font-bold text-stone-900">
                {dict.onboarding.readyTitle}
              </h2>
              <p className="mt-1 text-sm leading-relaxed text-stone-700">
                {dict.onboarding.readyDescription}
              </p>
            </div>

            <div className="space-y-2 rounded-xl border border-stone-200 bg-stone-50 p-3.5">
              <h3 className="text-sm font-bold text-stone-900">
                {dict.onboarding.micTestTitle}
              </h3>
              <p className="text-xs text-stone-600">
                {dict.onboarding.micTestHint}
              </p>
              <button
                type="button"
                onClick={handleMicTestToggle}
                className={`min-h-10 w-full rounded-lg px-3.5 py-2 text-sm font-semibold transition focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-blue-600 ${
                  testingMic
                    ? "bg-red-600 text-white hover:bg-red-700"
                    : "border border-stone-300 bg-white text-stone-900 hover:bg-stone-100"
                }`}
              >
                {testingMic
                  ? dict.onboarding.micTestStop
                  : dict.onboarding.micTestStart}
              </button>

              {micResult && (
                <p className="rounded-lg bg-emerald-50 px-3 py-2 text-sm font-medium text-emerald-900">
                  {dict.onboarding.micTestResult(micResult)}
                </p>
              )}
              {micNotice && (
                <p className="rounded-lg bg-amber-50 px-3 py-2 text-xs font-medium text-amber-950">
                  {micNotice}
                </p>
              )}
            </div>

            <div className="space-y-2 rounded-xl border border-stone-200 bg-stone-50 p-3.5">
              <h3 className="text-sm font-bold text-stone-900">
                {dict.onboarding.hotkeysTitle}
              </h3>
              <ul className="space-y-2 text-sm text-stone-800">
                <li className="flex items-center justify-between gap-2">
                  <span>{dict.onboarding.hotkeyShowHide}</span>
                  <kbd className="rounded-md border border-stone-300 bg-white px-2 py-0.5 font-mono text-xs font-bold text-stone-900 shadow-xs">
                    {settings.hotkey || "Ctrl+Shift+Space"}
                  </kbd>
                </li>
                <li className="flex items-center justify-between gap-2">
                  <span>{dict.onboarding.hotkeyEmergencyStop}</span>
                  <kbd className="rounded-md border border-stone-300 bg-white px-2 py-0.5 font-mono text-xs font-bold text-red-700 shadow-xs">
                    Esc × 2
                  </kbd>
                </li>
              </ul>
            </div>

            {saveError && (
              <div
                role="alert"
                className="rounded-xl border border-amber-300 bg-amber-50 px-3.5 py-2.5 text-sm font-medium text-amber-950"
              >
                {saveError}
              </div>
            )}

            <button
              type="button"
              onClick={handleFinish}
              disabled={saving}
              className="min-h-11 w-full rounded-xl bg-emerald-700 px-4 py-2.5 text-base font-semibold text-white transition hover:bg-emerald-800 disabled:cursor-not-allowed disabled:opacity-60 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-emerald-600 focus-visible:ring-offset-2"
            >
              {saving ? dict.onboarding.saving : dict.onboarding.finishBtn}
            </button>
          </section>
        )}
      </div>
    </div>
  );
}
