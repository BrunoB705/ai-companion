import { act, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { Dock } from "../Dock";
import type { AppSettings, UsageSnapshot } from "../../lib/tauri";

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
  modelId: "deepseek-v4.1-flash",
  mouseSpeed: "normal",
  hotkey: "Ctrl+Shift+Space",
  voiceId: "es_ES-davefx-medium",
  onboardingComplete: true,
};

const sampleUsage: UsageSnapshot = {
  rolling: { status: "ok", percent: 20, resetsAt: "2026-12-21T01:00:00Z" },
  weekly: { status: "ok", percent: 15, resetsAt: "2026-12-28T00:00:00Z" },
  monthly: { status: "ok", percent: 10, resetsAt: "2027-01-01T00:00:00Z" },
};

describe("Dock", () => {
  beforeEach(() => {
    invokeMock.mockReset();
    invokeMock.mockResolvedValue(undefined);
    eventListeners.clear();
  });

  it("toggles between Guíame (guide) and Hazlo por mí (auto)", async () => {
    const onModeChange = vi.fn();
    render(
      <Dock
        settings={baseSettings}
        usage={sampleUsage}
        onModeChange={onModeChange}
        onOpenSettings={vi.fn()}
      />,
    );

    const guideBtn = screen.getByRole("button", { name: "Guíame" });
    const autoBtn = screen.getByRole("button", { name: "Hazlo por mí" });
    expect(guideBtn).toHaveAttribute("aria-pressed", "true");
    expect(autoBtn).toHaveAttribute("aria-pressed", "false");

    fireEvent.click(autoBtn);
    await waitFor(() => {
      expect(onModeChange).toHaveBeenCalledWith("auto");
    });
  });

  it("shows Ya lo hice / Siguiente when agent state is guiding and calls advance_guide_step", async () => {
    render(
      <Dock
        settings={baseSettings}
        usage={sampleUsage}
        onModeChange={vi.fn()}
        onOpenSettings={vi.fn()}
      />,
    );

    await waitFor(() => {
      expect(eventListeners.has("agent:state")).toBe(true);
    });

    act(() => {
      eventListeners.get("agent:state")?.({ payload: "guiding" });
    });

    const nextBtn = await screen.findByRole("button", { name: /Ya lo hice \/ Siguiente/i });
    fireEvent.click(nextBtn);

    await waitFor(() => {
      expect(invokeMock).toHaveBeenCalledWith("advance_guide_step");
    });
  });

  it("shows red Detener button when agent state is acting or thinking and calls stop_agent", async () => {
    render(
      <Dock
        settings={baseSettings}
        usage={sampleUsage}
        onModeChange={vi.fn()}
        onOpenSettings={vi.fn()}
      />,
    );

    await waitFor(() => {
      expect(eventListeners.has("agent:state")).toBe(true);
    });

    act(() => {
      eventListeners.get("agent:state")?.({ payload: "thinking" });
    });

    let stopBtn = await screen.findByRole("button", { name: /Detener/i });
    expect(stopBtn.className).toMatch(/bg-red-/);
    fireEvent.click(stopBtn);
    await waitFor(() => {
      expect(invokeMock).toHaveBeenCalledWith("stop_agent");
    });

    invokeMock.mockClear();
    act(() => {
      eventListeners.get("agent:state")?.({ payload: "acting" });
    });

    stopBtn = await screen.findByRole("button", { name: /Detener/i });
    fireEvent.click(stopBtn);
    await waitFor(() => {
      expect(invokeMock).toHaveBeenCalledWith("stop_agent");
    });
  });

  it("renders confirmation card on agent:confirmation event and calls respond_confirmation(true/false)", async () => {
    render(
      <Dock
        settings={baseSettings}
        usage={sampleUsage}
        onModeChange={vi.fn()}
        onOpenSettings={vi.fn()}
      />,
    );

    await waitFor(() => {
      expect(eventListeners.has("agent:confirmation")).toBe(true);
    });

    act(() => {
      eventListeners.get("agent:confirmation")?.({
        payload: {
          id: "conf-1",
          summary: "Eliminar archivo facturas.pdf",
          reason: "Esta acción no se puede deshacer fácilmente",
        },
      });
    });

    expect(await screen.findByText("Eliminar archivo facturas.pdf")).toBeInTheDocument();
    expect(screen.getByText("Esta acción no se puede deshacer fácilmente")).toBeInTheDocument();

    fireEvent.click(screen.getByRole("button", { name: "Confirmar" }));
    await waitFor(() => {
      expect(invokeMock).toHaveBeenCalledWith("respond_confirmation", { approved: true });
    });

    // Trigger another confirmation and cancel it
    invokeMock.mockClear();
    act(() => {
      eventListeners.get("agent:confirmation")?.({
        payload: {
          id: "conf-2",
          summary: "Enviar correo a banco",
          reason: "Confirmación antes de enviar información importante",
        },
      });
    });

    fireEvent.click(await screen.findByRole("button", { name: "Cancelar" }));
    await waitFor(() => {
      expect(invokeMock).toHaveBeenCalledWith("respond_confirmation", { approved: false });
    });
  });

  it("renders incremental text deltas and shows Detener button during speaking state", async () => {
    render(
      <Dock
        settings={baseSettings}
        usage={sampleUsage}
        onModeChange={vi.fn()}
        onOpenSettings={vi.fn()}
      />,
    );

    await waitFor(() => {
      expect(eventListeners.has("agent:text_delta")).toBe(true);
      expect(eventListeners.has("agent:state")).toBe(true);
    });

    act(() => {
      eventListeners.get("agent:text_delta")?.({ payload: "Hola " });
      eventListeners.get("agent:text_delta")?.({ payload: "mundo." });
      eventListeners.get("agent:state")?.({ payload: "speaking" });
    });

    expect(await screen.findByText("Hola mundo.")).toBeInTheDocument();
    expect(screen.getByText("Hablando...")).toBeInTheDocument();
    const stopBtn = screen.getByRole("button", { name: /Detener/i });
    expect(stopBtn.className).toMatch(/bg-red-/);

    act(() => {
      eventListeners.get("agent:message")?.({
        payload: { text: "Hola mundo completo.", speech: null },
      });
      eventListeners.get("agent:state")?.({ payload: "idle" });
    });

    expect(await screen.findByText("Hola mundo completo.")).toBeInTheDocument();
  });

  it("toggles hands-free mode and displays incoming voice transcripts", async () => {
    invokeMock.mockImplementation((cmd: string, args?: { active?: boolean }) => {
      if (cmd === "set_hands_free_active") {
        return Promise.resolve(Boolean(args?.active));
      }
      return Promise.resolve(undefined);
    });

    render(
      <Dock
        settings={baseSettings}
        usage={sampleUsage}
        onModeChange={vi.fn()}
        onOpenSettings={vi.fn()}
      />,
    );

    const toggleBtn = await screen.findByRole("button", { name: "Manos libres" });
    fireEvent.click(toggleBtn);

    await waitFor(() => {
      expect(invokeMock).toHaveBeenCalledWith("set_hands_free_active", { active: true });
    });
    expect(await screen.findByRole("button", { name: "Manos libres activo" })).toHaveAttribute(
      "aria-pressed",
      "true",
    );

    act(() => {
      eventListeners.get("voice:transcript")?.({ payload: "Abrime Chrome" });
    });
    expect(await screen.findByText("Abrime Chrome")).toBeInTheDocument();

    act(() => {
      eventListeners.get("voice:hands_free_state")?.({ payload: false });
    });
    expect(await screen.findByRole("button", { name: "Manos libres" })).toHaveAttribute(
      "aria-pressed",
      "false",
    );
  });
});
