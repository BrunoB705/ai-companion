import { useState } from "react";
import { act, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { Onboarding } from "../Onboarding";
import type { AppSettings, Language } from "../../lib/tauri";

const invokeMock = vi.fn();
const eventListeners = new Map<string, (event: { payload: unknown }) => void>();

vi.mock("@tauri-apps/api/core", () => ({
  invoke: (...args: unknown[]) => invokeMock(...args),
}));

vi.mock("@tauri-apps/api/event", () => ({
  listen: vi.fn(async (eventName: string, handler: (event: { payload: unknown }) => void) => {
    eventListeners.set(eventName, handler);
    return () => {
      eventListeners.delete(eventName);
    };
  }),
}));

const baseSettings: AppSettings = {
  language: "es",
  mode: "guide",
  modelId: null,
  mouseSpeed: "normal",
  hotkey: "Ctrl+Shift+Space",
  voiceId: "es_ES-davefx-medium",
  onboardingComplete: false,
};

describe("Onboarding", () => {
  beforeEach(() => {
    invokeMock.mockReset();
    eventListeners.clear();
  });

  it("switches UI labels immediately between Español and English", () => {
    const onLanguageChange = vi.fn();

    function Harness() {
      const [settings, setSettings] = useState<AppSettings>(baseSettings);
      const handleLang = (lang: Language) => {
        onLanguageChange(lang);
        setSettings((prev) => ({ ...prev, language: lang }));
      };
      return (
        <Onboarding
          settings={settings}
          onLanguageChange={handleLang}
          onComplete={vi.fn()}
        />
      );
    }

    render(<Harness />);

    expect(screen.getByText(/Elige tu idioma/i)).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Continuar" })).toBeInTheDocument();

    fireEvent.click(screen.getByRole("button", { name: /English/i }));
    expect(onLanguageChange).toHaveBeenCalledWith("en");
    expect(screen.getByText(/Choose your language/i)).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Continue" })).toBeInTheDocument();

    fireEvent.click(screen.getByRole("button", { name: /Español/i }));
    expect(onLanguageChange).toHaveBeenCalledWith("es");
    expect(screen.getByText(/Elige tu idioma/i)).toBeInTheDocument();
  });

  it("validates API key, shows friendly error without HTTP codes on failure, and advances to voice step on success", async () => {
    invokeMock.mockRejectedValueOnce("HTTP 401 Unauthorized: invalid_api_key");

    render(
      <Onboarding
        settings={baseSettings}
        onLanguageChange={vi.fn()}
        onComplete={vi.fn()}
      />,
    );

    fireEvent.click(screen.getByRole("button", { name: "Continuar" }));

    const input = screen.getByLabelText(/clave de acceso|clave de API/i);
    fireEvent.change(input, { target: { value: "bad-key" } });
    fireEvent.click(screen.getByRole("button", { name: /Validar y continuar/i }));

    await waitFor(() => {
      expect(invokeMock).toHaveBeenCalledWith("validate_and_save_api_key", {
        apiKey: "bad-key",
      });
    });

    const alert = await screen.findByRole("alert");
    expect(alert).toBeInTheDocument();
    expect(alert.textContent).not.toMatch(/HTTP|\b401\b|\b403\b|\b500\b|errno/i);

    invokeMock.mockResolvedValueOnce({
      models: [{ id: "deepseek-v4.1-flash", name: "DeepSeek", zdr: true, monthlyGoUsd: null }],
      selectedModel: "deepseek-v4.1-flash",
      usage: {
        rolling: { status: "ok", percent: 10, resetsAt: "2026-12-21T01:00:00Z" },
        weekly: { status: "ok", percent: 5, resetsAt: "2026-12-28T00:00:00Z" },
        monthly: { status: "ok", percent: 2, resetsAt: "2027-01-01T00:00:00Z" },
      },
    });

    fireEvent.change(input, { target: { value: "valid-key-123" } });
    fireEvent.click(screen.getByRole("button", { name: /Validar y continuar/i }));

    await waitFor(() => {
      expect(invokeMock).toHaveBeenCalledWith("validate_and_save_api_key", {
        apiKey: "valid-key-123",
      });
    });

    expect(await screen.findByText(/Paquete de voz/i)).toBeInTheDocument();
  });

  it("tracks voice download progress and allows skipping to text mode, then completes onboarding", async () => {
    let resolveDownload!: (value: unknown) => void;
    invokeMock.mockImplementation((cmd: string) => {
      if (cmd === "validate_and_save_api_key") {
        return Promise.resolve({
          models: [{ id: "deepseek-v4.1-flash", name: "DeepSeek", zdr: true, monthlyGoUsd: null }],
          selectedModel: "deepseek-v4.1-flash",
          usage: {
            rolling: { status: "ok", percent: 10, resetsAt: "2026-12-21T01:00:00Z" },
            weekly: { status: "ok", percent: 5, resetsAt: "2026-12-28T00:00:00Z" },
            monthly: { status: "ok", percent: 2, resetsAt: "2027-01-01T00:00:00Z" },
          },
        });
      }
      if (cmd === "download_voice_pack") {
        return new Promise((resolve) => {
          resolveDownload = resolve;
        });
      }
      if (cmd === "save_settings") {
        return Promise.resolve();
      }
      return Promise.resolve();
    });

    const onComplete = vi.fn();
    render(
      <Onboarding
        settings={baseSettings}
        onLanguageChange={vi.fn()}
        onComplete={onComplete}
      />,
    );

    fireEvent.click(screen.getByRole("button", { name: "Continuar" }));
    fireEvent.change(screen.getByLabelText(/clave de acceso|clave de API/i), {
      target: { value: "valid-key" },
    });
    fireEvent.click(screen.getByRole("button", { name: /Validar y continuar/i }));

    await screen.findByText(/Paquete de voz/i);

    fireEvent.click(screen.getByRole("button", { name: /Descargar voz/i }));
    expect(invokeMock).toHaveBeenCalledWith("download_voice_pack", { lang: "es" });

    const progressHandler = eventListeners.get("voice:download_progress");
    expect(progressHandler).toBeDefined();
    act(() => {
      progressHandler?.({
        payload: { assetId: "whisper-base", downloaded: 50, total: 100 },
      });
    });

    expect(screen.getByRole("progressbar")).toHaveAttribute("aria-valuenow", "50");

    // Prominent button to continue using text mode while downloading / skip for now
    fireEvent.click(screen.getByRole("button", { name: /Continuar en modo texto/i }));

    // Ready step shows hotkeys summary
    expect(await screen.findByText(/Ctrl\+Shift\+Space/)).toBeInTheDocument();
    expect(screen.getByText(/Esc/)).toBeInTheDocument();

    fireEvent.click(screen.getByRole("button", { name: /Empezar/i }));

    await waitFor(() => {
      expect(invokeMock).toHaveBeenCalledWith(
        "save_settings",
        expect.objectContaining({
          settings: expect.objectContaining({
            onboardingComplete: true,
            modelId: "deepseek-v4.1-flash",
          }),
        }),
      );
      expect(onComplete).toHaveBeenCalled();
    });

    await act(async () => {
      resolveDownload?.({
        whisperReady: true,
        piperEsReady: true,
        piperEnReady: false,
      });
    });
  });
});
