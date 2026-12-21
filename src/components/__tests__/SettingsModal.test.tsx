import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { SettingsModal } from "../SettingsModal";
import type { AppSettings, UsageSnapshot } from "../../lib/tauri";

const invokeMock = vi.fn();

vi.mock("@tauri-apps/api/core", () => ({
  invoke: (...args: unknown[]) => invokeMock(...args),
}));

vi.mock("@tauri-apps/api/event", () => ({
  listen: vi.fn(async () => () => {}),
}));

const baseSettings: AppSettings = {
  language: "es",
  mode: "guide",
  modelId: "old-model",
  mouseSpeed: "normal",
  hotkey: "Ctrl+Shift+Space",
  voiceId: "es_ES-davefx-medium",
  onboardingComplete: true,
};

const sampleUsage: UsageSnapshot = {
  rolling: { status: "ok", percent: 15, resetsAt: "2026-12-21T01:00:00Z" },
  weekly: { status: "ok", percent: 10, resetsAt: "2026-12-28T00:00:00Z" },
  monthly: { status: "ok", percent: 5, resetsAt: "2027-01-01T00:00:00Z" },
};

describe("SettingsModal", () => {
  beforeEach(() => {
    invokeMock.mockReset();
    invokeMock.mockImplementation((cmd: string) => {
      if (cmd === "list_models") {
        return Promise.resolve([
          { id: "old-model", name: "Old Model", zdr: true, monthlyGoUsd: null },
        ]);
      }
      if (cmd === "get_voice_pack_status") {
        return Promise.resolve({
          whisperReady: true,
          piperEsReady: true,
          piperEnReady: false,
        });
      }
      if (cmd === "get_usage") {
        return Promise.resolve(sampleUsage);
      }
      if (cmd === "validate_and_save_api_key") {
        return Promise.resolve({
          models: [
            { id: "deepseek-v4.1-flash", name: "DeepSeek V4.1", zdr: true, monthlyGoUsd: null },
          ],
          selectedModel: "deepseek-v4.1-flash",
          usage: sampleUsage,
        });
      }
      return Promise.resolve(undefined);
    });
  });

  it("exposes an accessible label on the API key input and syncs onSettingsSaved with selectedModel after updating the key", async () => {
    const onSettingsSaved = vi.fn();
    const onUsageUpdated = vi.fn();

    render(
      <SettingsModal
        open={true}
        settings={baseSettings}
        onClose={vi.fn()}
        onSettingsSaved={onSettingsSaved}
        onUsageUpdated={onUsageUpdated}
      />,
    );

    const apiKeyInput = await screen.findByLabelText(/Clave de API de OpenCode Go/i);
    expect(apiKeyInput).toBeInTheDocument();

    fireEvent.change(apiKeyInput, { target: { value: "new-valid-key" } });
    fireEvent.click(screen.getByRole("button", { name: "Guardar clave" }));

    await waitFor(() => {
      expect(invokeMock).toHaveBeenCalledWith("validate_and_save_api_key", {
        apiKey: "new-valid-key",
      });
      expect(onSettingsSaved).toHaveBeenCalledWith({
        ...baseSettings,
        modelId: "deepseek-v4.1-flash",
      });
    });

    expect(await screen.findByText(/Tu clave se actualizó correctamente/i)).toBeInTheDocument();
  });
});
