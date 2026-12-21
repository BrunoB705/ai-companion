import { type FormEvent, useEffect, useState } from "react";
import { t, toFriendlyError } from "../i18n";
import {
  advanceGuideStep,
  onAgentConfirmation,
  onAgentError,
  onAgentMessage,
  onAgentState,
  onAgentTextDelta,
  onHandsFreeState,
  onVoiceTranscript,
  respondConfirmation,
  sendTextMessage,
  setHandsFreeActive,
  startVoiceInput,
  stopAgent,
  stopVoiceInput,
  type AgentMessagePayload,
  type AgentState,
  type AppSettings,
  type CompanionMode,
  type ConfirmationRequestPayload,
  type UsageSnapshot,
} from "../lib/tauri";

export interface DockProps {
  settings: AppSettings;
  usage: UsageSnapshot | null;
  onModeChange: (mode: CompanionMode) => Promise<void> | void;
  onOpenSettings: () => void;
}

const STOP_VISIBLE_STATES = new Set<AgentState>([
  "acting",
  "thinking",
  "capturing",
  "verifying",
  "speaking",
]);

function computeRemainingPercent(usage: UsageSnapshot): {
  lowest: number;
  rolling: number;
  weekly: number;
  monthly: number;
} {
  const clamp = (used: number) => Math.max(0, Math.min(100, Math.round(100 - used)));
  const rolling = clamp(usage.rolling.percent);
  const weekly = clamp(usage.weekly.percent);
  const monthly = clamp(usage.monthly.percent);
  return {
    lowest: Math.min(rolling, weekly, monthly),
    rolling,
    weekly,
    monthly,
  };
}

function stateBadgeClass(state: AgentState): string {
  switch (state) {
    case "acting":
    case "verifying":
      return "bg-amber-100 text-amber-900 border-amber-300";
    case "guiding":
    case "speaking":
      return "bg-emerald-100 text-emerald-900 border-emerald-300";
    case "awaitingConfirmation":
      return "bg-orange-100 text-orange-950 border-orange-300";
    case "aborted":
      return "bg-red-100 text-red-900 border-red-300";
    case "thinking":
    case "capturing":
    case "listening":
      return "bg-blue-100 text-blue-900 border-blue-300";
    default:
      return "bg-stone-100 text-stone-700 border-stone-200";
  }
}

export function Dock({ settings, usage, onModeChange, onOpenSettings }: DockProps) {
  const [agentState, setAgentState] = useState<AgentState>("idle");
  const [lastMessage, setLastMessage] = useState<AgentMessagePayload | null>(null);
  const [streamingText, setStreamingText] = useState("");
  const [lastUserText, setLastUserText] = useState<string | null>(null);
  const [confirmation, setConfirmation] = useState<ConfirmationRequestPayload | null>(
    null,
  );
  const [errorMessage, setErrorMessage] = useState<string | null>(null);
  const [inputText, setInputText] = useState("");
  const [recording, setRecording] = useState(false);
  const [handsFreeActive, setHandsFreeActiveState] = useState(false);
  const [busyVoice, setBusyVoice] = useState(false);

  const dict = t(settings.language);
  const showStop = STOP_VISIBLE_STATES.has(agentState);
  const quota = usage ? computeRemainingPercent(usage) : null;

  useEffect(() => {
    let disposed = false;
    const unlisteners: Array<() => void> = [];

    const register = (promise: Promise<() => void>) => {
      void promise.then((fn) => {
        if (disposed) {
          fn();
        } else {
          unlisteners.push(fn);
        }
      });
    };

    register(
      onAgentState((nextState) => {
        setAgentState(nextState);
        if (nextState !== "awaitingConfirmation") {
          setConfirmation((current) =>
            nextState === "idle" || nextState === "aborted" ? null : current,
          );
        }
      }),
    );

    register(
      onAgentTextDelta((delta) => {
        setStreamingText((prev) => prev + delta);
        setErrorMessage(null);
      }),
    );

    register(
      onAgentMessage((payload) => {
        setStreamingText("");
        setLastMessage(payload);
        setErrorMessage(null);
      }),
    );

    register(
      onAgentConfirmation((payload) => {
        setConfirmation(payload);
        setAgentState("awaitingConfirmation");
      }),
    );

    register(
      onAgentError((message) => {
        setErrorMessage(toFriendlyError(message, settings.language));
      }),
    );

    register(
      onVoiceTranscript((text) => {
        const trimmed = text.trim();
        if (trimmed) {
          setStreamingText("");
          setLastUserText(trimmed);
          setErrorMessage(null);
        }
      }),
    );

    register(
      onHandsFreeState((active) => {
        setHandsFreeActiveState(active);
      }),
    );

    return () => {
      disposed = true;
      for (const unlisten of unlisteners) {
        unlisten();
      }
    };
  }, [settings.language]);

  async function handleSendText(e: FormEvent) {
    e.preventDefault();
    const trimmed = inputText.trim();
    if (!trimmed) return;
    setErrorMessage(null);
    setStreamingText("");
    setLastUserText(trimmed);
    setInputText("");
    try {
      await sendTextMessage(trimmed);
    } catch (err) {
      setErrorMessage(toFriendlyError(err, settings.language));
      setInputText(trimmed);
    }
  }

  async function handleMicToggle() {
    if (busyVoice) return;
    setErrorMessage(null);

    if (!recording) {
      setBusyVoice(true);
      try {
        await startVoiceInput();
        setHandsFreeActiveState(false);
        setRecording(true);
        setAgentState("listening");
      } catch (err) {
        setErrorMessage(toFriendlyError(err, settings.language));
      } finally {
        setBusyVoice(false);
      }
      return;
    }

    setBusyVoice(true);
    setRecording(false);
    setAgentState("thinking");
    try {
      const transcript = await stopVoiceInput();
      const trimmed = transcript.trim();
      if (trimmed) {
        setLastUserText(trimmed);
        await sendTextMessage(trimmed);
      } else {
        setAgentState("idle");
      }
    } catch (err) {
      setAgentState("idle");
      setErrorMessage(toFriendlyError(err, settings.language));
    } finally {
      setBusyVoice(false);
    }
  }

  async function handleToggleHandsFree() {
    if (busyVoice) return;
    setErrorMessage(null);
    setBusyVoice(true);
    try {
      const next = await setHandsFreeActive(!handsFreeActive);
      setHandsFreeActiveState(next);
      if (next) {
        setRecording(false);
      }
    } catch (err) {
      setErrorMessage(toFriendlyError(err, settings.language));
    } finally {
      setBusyVoice(false);
    }
  }

  async function handleAdvanceGuide() {
    setErrorMessage(null);
    try {
      await advanceGuideStep();
    } catch (err) {
      setErrorMessage(toFriendlyError(err, settings.language));
    }
  }

  async function handleStop() {
    setErrorMessage(null);
    setConfirmation(null);
    try {
      await stopAgent();
    } catch (err) {
      setErrorMessage(toFriendlyError(err, settings.language));
    }
  }

  async function handleConfirmation(approved: boolean) {
    setErrorMessage(null);
    setConfirmation(null);
    try {
      await respondConfirmation(approved);
    } catch (err) {
      setErrorMessage(toFriendlyError(err, settings.language));
    }
  }

  return (
    <div className="flex min-h-screen flex-col gap-2.5 bg-stone-50 p-3 text-stone-900">
      {/* Header row: mode toggle, status, quota, settings */}
      <header className="flex flex-wrap items-center justify-between gap-2">
        <div
          role="group"
          aria-label={dict.dock.modeLabel}
          className="flex rounded-xl border border-stone-200 bg-stone-100 p-0.5"
        >
          {(
            [
              { id: "guide" as const, label: dict.dock.modeGuide },
              { id: "auto" as const, label: dict.dock.modeAuto },
            ] as const
          ).map((item) => {
            const active = settings.mode === item.id;
            return (
              <button
                key={item.id}
                type="button"
                aria-pressed={active}
                onClick={() => void onModeChange(item.id)}
                className={`min-h-9 rounded-lg px-3 py-1.5 text-sm font-semibold transition focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-blue-600 ${
                  active
                    ? "bg-white text-blue-800 shadow-xs"
                    : "text-stone-700 hover:text-stone-950"
                }`}
              >
                {item.label}
              </button>
            );
          })}
        </div>

        <div className="flex items-center gap-1.5">
          {quota && (
            <span
              title={dict.dock.quotaTooltip(quota.rolling, quota.weekly, quota.monthly)}
              className={`rounded-full border px-2.5 py-1 text-xs font-semibold ${
                quota.lowest <= 15
                  ? "border-amber-300 bg-amber-50 text-amber-900"
                  : "border-stone-200 bg-white text-stone-700"
              }`}
            >
              {dict.dock.quotaRemaining(quota.lowest)}
            </span>
          )}

          <button
            type="button"
            onClick={onOpenSettings}
            aria-label={dict.dock.settingsBtn}
            title={dict.dock.settingsBtn}
            className="flex h-9 w-9 items-center justify-center rounded-xl border border-stone-200 bg-white text-stone-700 transition hover:bg-stone-100 hover:text-stone-950 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-blue-600"
          >
            <svg
              className="h-5 w-5"
              viewBox="0 0 24 24"
              fill="none"
              stroke="currentColor"
              strokeWidth={2}
              strokeLinecap="round"
              strokeLinejoin="round"
              aria-hidden="true"
            >
              <circle cx="12" cy="12" r="3" />
              <path d="M19.4 15a1.65 1.65 0 0 0 .33 1.82l.06.06a2 2 0 1 1-2.83 2.83l-.06-.06a1.65 1.65 0 0 0-1.82-.33 1.65 1.65 0 0 0-1 1.51V21a2 2 0 1 1-4 0v-.09a1.65 1.65 0 0 0-1-1.51 1.65 1.65 0 0 0-1.82.33l-.06.06a2 2 0 1 1-2.83-2.83l.06-.06a1.65 1.65 0 0 0 .33-1.82 1.65 1.65 0 0 0-1.51-1H3a2 2 0 1 1 0-4h.09a1.65 1.65 0 0 0 1.51-1 1.65 1.65 0 0 0-.33-1.82l-.06-.06a2 2 0 1 1 2.83-2.83l.06.06a1.65 1.65 0 0 0 1.82.33h.09A1.65 1.65 0 0 0 10 3.09V3a2 2 0 1 1 4 0v.09a1.65 1.65 0 0 0 1 1.51 1.65 1.65 0 0 0 1.82-.33l.06-.06a2 2 0 1 1 2.83 2.83l-.06.06a1.65 1.65 0 0 0-.33 1.82v.09a1.65 1.65 0 0 0 1.51 1H21a2 2 0 1 1 0 4h-.09a1.65 1.65 0 0 0-1.51 1z" />
            </svg>
          </button>
        </div>
      </header>

      {/* Live status pill & contextual actions */}
      <div className="flex flex-wrap items-center justify-between gap-2">
        <div className="flex items-center gap-1.5">
          <span
            role="status"
            aria-live="polite"
            className={`inline-flex items-center gap-1.5 rounded-full border px-2.5 py-0.5 text-xs font-semibold ${stateBadgeClass(agentState)}`}
          >
            <span className="h-2 w-2 rounded-full bg-current opacity-80" aria-hidden="true" />
            {dict.dock.states[agentState]}
          </span>

          <button
            type="button"
            onClick={() => void handleToggleHandsFree()}
            disabled={busyVoice}
            aria-pressed={handsFreeActive}
            className={`rounded-full border px-2.5 py-0.5 text-xs font-semibold transition focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-blue-600 disabled:opacity-60 ${
              handsFreeActive
                ? "border-emerald-300 bg-emerald-100 text-emerald-900"
                : "border-stone-200 bg-white text-stone-700 hover:bg-stone-100"
            }`}
          >
            {handsFreeActive ? dict.dock.handsFreeOn : dict.dock.handsFreeOff}
          </button>
        </div>

        {showStop && (
          <button
            type="button"
            onClick={handleStop}
            className="min-h-10 rounded-xl bg-red-600 px-4 py-1.5 text-sm font-bold text-white shadow-xs transition hover:bg-red-700 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-red-600 focus-visible:ring-offset-2"
          >
            {dict.dock.stopBtn}
          </button>
        )}

        {agentState === "guiding" && (
          <button
            type="button"
            onClick={handleAdvanceGuide}
            className="min-h-10 rounded-xl bg-emerald-700 px-4 py-1.5 text-sm font-bold text-white shadow-xs transition hover:bg-emerald-800 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-emerald-600 focus-visible:ring-offset-2"
          >
            {dict.dock.nextStepBtn}
          </button>
        )}
      </div>

      {/* Confirmation card */}
      {confirmation && (
        <section
          role="alertdialog"
          aria-labelledby="confirmation-title"
          className="space-y-2.5 rounded-2xl border-2 border-amber-400 bg-amber-50 p-3.5 shadow-sm"
        >
          <h2 id="confirmation-title" className="text-sm font-bold text-amber-950">
            {dict.dock.confirmation.title}
          </h2>
          <p className="text-sm font-semibold text-stone-900">{confirmation.summary}</p>
          <p className="text-xs leading-relaxed text-stone-700">
            <span className="font-semibold">{dict.dock.confirmation.reasonLabel} </span>
            {confirmation.reason}
          </p>
          <div className="flex gap-2">
            <button
              type="button"
              onClick={() => void handleConfirmation(true)}
              className="min-h-10 flex-1 rounded-xl bg-blue-700 px-3 py-2 text-sm font-bold text-white transition hover:bg-blue-800 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-blue-600 focus-visible:ring-offset-2"
            >
              {dict.dock.confirmation.confirmBtn}
            </button>
            <button
              type="button"
              onClick={() => void handleConfirmation(false)}
              className="min-h-10 flex-1 rounded-xl border border-stone-300 bg-white px-3 py-2 text-sm font-bold text-stone-900 transition hover:bg-stone-100 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-stone-500 focus-visible:ring-offset-2"
            >
              {dict.dock.confirmation.cancelBtn}
            </button>
          </div>
        </section>
      )}

      {/* Friendly error notice */}
      {errorMessage && (
        <div
          role="alert"
          className="flex items-start justify-between gap-2 rounded-xl border border-red-200 bg-red-50 px-3 py-2 text-sm text-red-900"
        >
          <p className="leading-snug">{errorMessage}</p>
          <button
            type="button"
            onClick={() => setErrorMessage(null)}
            aria-label={dict.dock.dismissError}
            className="rounded-md px-1.5 text-sm font-bold text-red-800 hover:bg-red-100 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-red-600"
          >
            ×
          </button>
        </div>
      )}

      {/* Assistant message area */}
      <main className="flex-1 space-y-2 rounded-xl border border-stone-200 bg-white p-3 text-sm leading-relaxed text-stone-800">
        {lastUserText && (
          <p className="rounded-lg bg-stone-100 px-2.5 py-1.5 text-xs text-stone-700">
            <span className="font-semibold">{dict.dock.youSaidLabel} </span>
            {lastUserText}
          </p>
        )}
        {streamingText ? (
          <p className="whitespace-pre-wrap">{streamingText}</p>
        ) : lastMessage ? (
          <p className="whitespace-pre-wrap">{lastMessage.text}</p>
        ) : (
          <p className="text-stone-600">{dict.dock.welcomeHint}</p>
        )}
      </main>

      {/* Voice + text input bar */}
      <form onSubmit={handleSendText} className="flex items-center gap-2">
        <button
          type="button"
          onClick={handleMicToggle}
          disabled={busyVoice}
          aria-label={recording ? dict.dock.micStop : dict.dock.micStart}
          aria-pressed={recording}
          title={recording ? dict.dock.micStop : dict.dock.micStart}
          className={`flex h-11 w-11 shrink-0 items-center justify-center rounded-xl text-white shadow-xs transition focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-offset-2 disabled:opacity-60 ${
            recording
              ? "animate-pulse bg-red-600 hover:bg-red-700 focus-visible:ring-red-600"
              : "bg-blue-700 hover:bg-blue-800 focus-visible:ring-blue-600"
          }`}
        >
          <svg
            className="h-5 w-5"
            viewBox="0 0 24 24"
            fill="none"
            stroke="currentColor"
            strokeWidth={2}
            strokeLinecap="round"
            strokeLinejoin="round"
            aria-hidden="true"
          >
            <path d="M12 2a3 3 0 0 0-3 3v7a3 3 0 0 0 6 0V5a3 3 0 0 0-3-3Z" />
            <path d="M19 10v2a7 7 0 0 1-14 0v-2" />
            <line x1="12" x2="12" y1="19" y2="22" />
          </svg>
        </button>

        <input
          type="text"
          value={inputText}
          onChange={(e) => setInputText(e.target.value)}
          placeholder={dict.dock.inputPlaceholder}
          aria-label={dict.dock.inputLabel}
          className="min-h-11 min-w-0 flex-1 rounded-xl border border-stone-300 bg-white px-3 py-2 text-sm text-stone-900 placeholder:text-stone-400 focus:border-blue-700 focus:outline-none focus:ring-2 focus:ring-blue-600/30"
        />

        <button
          type="submit"
          disabled={!inputText.trim()}
          className="min-h-11 shrink-0 rounded-xl bg-stone-900 px-4 py-2 text-sm font-semibold text-white transition hover:bg-stone-800 disabled:cursor-not-allowed disabled:opacity-40 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-stone-700 focus-visible:ring-offset-2"
        >
          {dict.dock.sendBtn}
        </button>
      </form>
    </div>
  );
}
