import { useCallback, useEffect, useState } from "react";
import { Dock } from "./components/Dock";
import { Onboarding } from "./components/Onboarding";
import { SettingsModal } from "./components/SettingsModal";
import { t, toFriendlyError } from "./i18n";
import {
  DEFAULT_VOICE_ID,
  getSettings,
  getUsage,
  onOpenSettings,
  saveSettings,
  setDockSize,
  type AppSettings,
  type CompanionMode,
  type Language,
  type UsageSnapshot,
} from "./lib/tauri";

const FALLBACK_LANG: Language = "es";

export default function App() {
  const [settings, setSettings] = useState<AppSettings | null>(null);
  const [usage, setUsage] = useState<UsageSnapshot | null>(null);
  const [settingsOpen, setSettingsOpen] = useState(false);
  const [loadError, setLoadError] = useState<string | null>(null);

  const loadInitialState = useCallback(async () => {
    setLoadError(null);
    try {
      const loaded = await getSettings();
      setSettings(loaded);
      document.documentElement.lang = loaded.language;

      if (loaded.onboardingComplete) {
        void getUsage()
          .then(setUsage)
          .catch(() => {
            // Usage pill is optional if the user is offline or key needs refresh.
          });
      }
    } catch (err) {
      setLoadError(toFriendlyError(err, FALLBACK_LANG));
    }
  }, []);

  useEffect(() => {
    void loadInitialState();

    let disposed = false;
    let unlisten: (() => void) | undefined;
    void onOpenSettings(() => {
      if (!disposed) {
        setSettingsOpen(true);
      }
    }).then((fn) => {
      if (disposed) {
        fn();
      } else {
        unlisten = fn;
      }
    });

    return () => {
      disposed = true;
      unlisten?.();
    };
  }, [loadInitialState]);

  const handleLanguageChange = useCallback((lang: Language) => {
    document.documentElement.lang = lang;
    setSettings((current) =>
      current
        ? {
            ...current,
            language: lang,
            voiceId: DEFAULT_VOICE_ID[lang],
          }
        : current,
    );
  }, []);

  const handleModeChange = useCallback(
    async (mode: CompanionMode) => {
      if (!settings) return;
      const previous = settings;
      const updated: AppSettings = { ...settings, mode };
      setSettings(updated);
      try {
        await saveSettings(updated);
      } catch {
        setSettings(previous);
      }
    },
    [settings],
  );

  const handleOnboardingComplete = useCallback((updated: AppSettings) => {
    document.documentElement.lang = updated.language;
    setSettings(updated);
    void getUsage()
      .then(setUsage)
      .catch(() => {});
  }, []);

  const handleOpenSettings = useCallback(() => setSettingsOpen(true), []);
  const handleCloseSettings = useCallback(() => setSettingsOpen(false), []);

  const handleSettingsSaved = useCallback((updated: AppSettings) => {
    document.documentElement.lang = updated.language;
    setSettings(updated);
  }, []);

  useEffect(() => {
    if (!settings) return;
    if (!settings.onboardingComplete || settingsOpen) {
      void setDockSize(480, 620);
    } else {
      void setDockSize(460, 340);
    }
  }, [settings?.onboardingComplete, settingsOpen]);

  if (loadError) {
    const dict = t(FALLBACK_LANG);
    return (
      <main className="flex min-h-screen flex-col items-center justify-center gap-3 bg-stone-50 p-4 text-center text-stone-900">
        <p className="text-sm font-medium text-stone-800">{dict.app.loadError}</p>
        <button
          type="button"
          onClick={() => void loadInitialState()}
          className="min-h-10 rounded-xl bg-blue-700 px-4 py-2 text-sm font-semibold text-white hover:bg-blue-800 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-blue-600"
        >
          {dict.app.retry}
        </button>
      </main>
    );
  }

  if (!settings) {
    const dict = t(FALLBACK_LANG);
    return (
      <main className="flex min-h-screen items-center justify-center bg-stone-50 p-4 text-stone-700">
        <p className="text-sm font-medium">{dict.app.loading}</p>
      </main>
    );
  }

  if (!settings.onboardingComplete) {
    return (
      <Onboarding
        settings={settings}
        onLanguageChange={handleLanguageChange}
        onComplete={handleOnboardingComplete}
      />
    );
  }

  return (
    <>
      <Dock
        settings={settings}
        usage={usage}
        onModeChange={handleModeChange}
        onOpenSettings={handleOpenSettings}
      />
      <SettingsModal
        open={settingsOpen}
        settings={settings}
        onClose={handleCloseSettings}
        onSettingsSaved={handleSettingsSaved}
        onUsageUpdated={setUsage}
      />
    </>
  );
}
