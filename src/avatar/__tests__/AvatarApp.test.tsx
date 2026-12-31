import { act, render, screen } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { selectActiveImageSlot } from "../ImageAvatar";

const listeners = new Map<string, (payload: unknown) => void>();

vi.mock("@tauri-apps/api/window", () => ({
  getCurrentWindow: () => ({
    startDragging: vi.fn().mockResolvedValue(undefined),
    onMoved: vi.fn().mockResolvedValue(() => {}),
  }),
}));

vi.mock("../../lib/tauri", async () => {
  const actual = await vi.importActual<typeof import("../../lib/tauri")>("../../lib/tauri");
  return {
    ...actual,
    getSettings: vi.fn().mockResolvedValue({
      language: "es",
      mode: "guide",
      modelId: null,
      mouseSpeed: "normal",
      hotkey: "Ctrl+Shift+Space",
      voiceId: "es_ES-davefx-medium",
      onboardingComplete: true,
      avatar: actual.DEFAULT_AVATAR_SETTINGS,
    }),
    onAvatarSettingsUpdated: vi.fn((cb: (s: unknown) => void) => {
      listeners.set("avatar:settings_updated", cb);
      return Promise.resolve(() => listeners.delete("avatar:settings_updated"));
    }),
    onAvatarAltHeld: vi.fn((cb: (held: unknown) => void) => {
      listeners.set("avatar:alt_held", cb);
      return Promise.resolve(() => listeners.delete("avatar:alt_held"));
    }),
    onAgentState: vi.fn((cb: (s: unknown) => void) => {
      listeners.set("agent:state", cb);
      return Promise.resolve(() => listeners.delete("agent:state"));
    }),
    onAvatarAudioLevel: vi.fn((cb: (l: unknown) => void) => {
      listeners.set("avatar:audio_level", cb);
      return Promise.resolve(() => listeners.delete("avatar:audio_level"));
    }),
    loadAvatarAsset: vi.fn().mockResolvedValue(new ArrayBuffer(8)),
    setAvatarPosition: vi.fn().mockResolvedValue(undefined),
    setAvatarLocked: vi.fn().mockResolvedValue(undefined),
    setAvatarAlwaysOnTop: vi.fn().mockResolvedValue(undefined),
    toggleAvatarVisible: vi.fn().mockResolvedValue(false),
    toggleDockFromAvatar: vi.fn().mockResolvedValue(undefined),
  };
});

import AvatarApp from "../AvatarApp";
import { DEFAULT_AVATAR_SETTINGS } from "../../lib/tauri";

describe("selectActiveImageSlot", () => {
  it("prioritizes thinking, talking, blink, and falls back to idle", () => {
    const urls = {
      idle: "blob:idle",
      talking: "blob:talking",
      blink: "blob:blink",
      thinking: "blob:thinking",
    };

    expect(
      selectActiveImageSlot({
        urls,
        agentState: "thinking",
        isTalkingFrame: true,
        isBlinking: true,
      }),
    ).toEqual({ slot: "thinking", url: "blob:thinking" });

    expect(
      selectActiveImageSlot({
        urls,
        agentState: "speaking",
        isTalkingFrame: true,
        isBlinking: true,
      }),
    ).toEqual({ slot: "talking", url: "blob:talking" });

    expect(
      selectActiveImageSlot({
        urls,
        agentState: "idle",
        isTalkingFrame: false,
        isBlinking: true,
      }),
    ).toEqual({ slot: "blink", url: "blob:blink" });

    expect(
      selectActiveImageSlot({
        urls: { idle: "blob:single-jpg" },
        agentState: "speaking",
        isTalkingFrame: true,
        isBlinking: false,
      }),
    ).toEqual({ slot: "idle", url: "blob:single-jpg" });
  });
});

describe("AvatarApp", () => {
  beforeEach(() => {
    listeners.clear();
  });

  it("renders Rig 2D by default and opens mouth on audio level events", async () => {
    render(<AvatarApp />);
    expect(await screen.findByTestId("rig2d-avatar")).toBeInTheDocument();
    expect(screen.getByTestId("rig2d-mouth-closed")).toBeInTheDocument();

    act(() => {
      listeners.get("avatar:audio_level")?.(0.65);
    });
    expect(screen.getByTestId("rig2d-mouth-open")).toBeInTheDocument();

    act(() => {
      listeners.get("avatar:audio_level")?.(0);
    });
    expect(screen.getByTestId("rig2d-mouth-closed")).toBeInTheDocument();
  });

  it("unmounts renderer completely when disabled to save CPU/VRAM", async () => {
    render(<AvatarApp />);
    expect(await screen.findByTestId("rig2d-avatar")).toBeInTheDocument();

    act(() => {
      listeners.get("avatar:settings_updated")?.({
        ...DEFAULT_AVATAR_SETTINGS,
        enabled: false,
      });
    });

    expect(screen.getByTestId("avatar-disabled")).toBeInTheDocument();
    expect(screen.queryByTestId("rig2d-avatar")).not.toBeInTheDocument();
  });
});
