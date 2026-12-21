import { act, render, screen, waitFor } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import OverlayApp from "../OverlayApp";

const eventListeners = new Map<string, (event: { payload: unknown }) => void>();

vi.mock("@tauri-apps/api/event", () => ({
  listen: vi.fn(async (eventName: string, handler: (event: { payload: unknown }) => void) => {
    eventListeners.set(eventName, handler);
    return () => {
      eventListeners.delete(eventName);
    };
  }),
}));

describe("OverlayApp", () => {
  beforeEach(() => {
    eventListeners.clear();
    Object.defineProperty(window, "innerWidth", { configurable: true, value: 1920 });
    Object.defineProperty(window, "innerHeight", { configurable: true, value: 1080 });
  });

  it("renders pulsing ring and clamped callout on overlay:highlight and clears on overlay:clear", async () => {
    const { container } = render(<OverlayApp />);
    const root = container.firstElementChild as HTMLElement;
    expect(root.className).toContain("pointer-events-none");
    expect(root.className).toContain("bg-transparent");

    await waitFor(() => {
      expect(eventListeners.has("overlay:highlight")).toBe(true);
      expect(eventListeners.has("overlay:clear")).toBe(true);
      expect(eventListeners.has("overlay:control_border")).toBe(true);
    });

    act(() => {
      eventListeners.get("overlay:highlight")?.({
        payload: {
          bbox: { x: 1900, y: 1060, width: 20, height: 20 },
          message: "Pulsa este botón para continuar",
          stepDoneButton: true,
        },
      });
    });

    const callout = await screen.findByTestId("overlay-callout");
    expect(callout).toHaveTextContent("Pulsa este botón para continuar");
    expect(callout).toHaveAttribute("data-placement", "top");
    expect(callout).toHaveAttribute("data-step-done", "true");
    expect(callout.className).toContain("pointer-events-none");
    expect(screen.getByTestId("overlay-highlight-ring")).toBeInTheDocument();

    const left = Number.parseFloat(callout.style.left);
    const top = Number.parseFloat(callout.style.top);
    expect(left).toBeGreaterThanOrEqual(8);
    expect(left).toBeLessThanOrEqual(1920 - 300 - 8);
    expect(top).toBeGreaterThanOrEqual(8);
    expect(top).toBeLessThanOrEqual(1080 - 96 - 8);

    act(() => {
      eventListeners.get("overlay:clear")?.({ payload: null });
    });

    expect(screen.queryByTestId("overlay-callout")).not.toBeInTheDocument();
    expect(screen.queryByTestId("overlay-highlight-ring")).not.toBeInTheDocument();
  });

  it("toggles subtle animated screen border on overlay:control_border", async () => {
    render(<OverlayApp />);

    await waitFor(() => {
      expect(eventListeners.has("overlay:control_border")).toBe(true);
    });

    expect(screen.queryByTestId("overlay-control-border")).not.toBeInTheDocument();

    act(() => {
      eventListeners.get("overlay:control_border")?.({ payload: true });
    });

    expect(screen.getByTestId("overlay-control-border")).toBeInTheDocument();

    act(() => {
      eventListeners.get("overlay:control_border")?.({ payload: false });
    });

    expect(screen.queryByTestId("overlay-control-border")).not.toBeInTheDocument();
  });
});
