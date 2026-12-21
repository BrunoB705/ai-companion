import { describe, expect, it } from "vitest";
import { placeCallout, type Rect } from "../geometry";

const MARGIN = 8;

function assertStrictlyClamped(
  result: { x: number; y: number },
  calloutSize: { width: number; height: number },
  viewport: { width: number; height: number },
) {
  const maxX = Math.max(MARGIN, viewport.width - calloutSize.width - MARGIN);
  const maxY = Math.max(MARGIN, viewport.height - calloutSize.height - MARGIN);
  expect(result.x).toBeGreaterThanOrEqual(MARGIN);
  expect(result.x).toBeLessThanOrEqual(maxX);
  expect(result.y).toBeGreaterThanOrEqual(MARGIN);
  expect(result.y).toBeLessThanOrEqual(maxY);
}

describe("placeCallout", () => {
  const viewport = { width: 1920, height: 1080 };
  const calloutSize = { width: 300, height: 120 };

  it("clamps callout inside viewport when target is at top-left (0, 0)", () => {
    const target: Rect = { x: 0, y: 0, width: 80, height: 32 };
    const result = placeCallout(target, calloutSize, viewport);

    assertStrictlyClamped(result, calloutSize, viewport);
    expect(result.placement).toBe("bottom");
    expect(result.x).toBe(MARGIN);
    expect(result.y).toBeGreaterThanOrEqual(target.y + target.height);
  });

  it("clamps callout inside viewport when target is at bottom-right (1900, 1060)", () => {
    const target: Rect = { x: 1900, y: 1060, width: 20, height: 20 };
    const result = placeCallout(target, calloutSize, viewport);

    assertStrictlyClamped(result, calloutSize, viewport);
    expect(result.placement).toBe("top");
    expect(result.y + calloutSize.height).toBeLessThanOrEqual(target.y);
  });

  it("prefers bottom placement and clamps when target is centered (900, 500)", () => {
    const target: Rect = { x: 900, y: 500, width: 120, height: 40 };
    const result = placeCallout(target, calloutSize, viewport);

    assertStrictlyClamped(result, calloutSize, viewport);
    expect(result.placement).toBe("bottom");
    expect(result.x).toBe(810);
    expect(result.y).toBeGreaterThan(target.y + target.height);
  });

  it("falls back to right then left when bottom and top do not fit", () => {
    const tallTargetLeft: Rect = { x: 100, y: 50, width: 100, height: 980 };
    const rightResult = placeCallout(tallTargetLeft, calloutSize, viewport);
    assertStrictlyClamped(rightResult, calloutSize, viewport);
    expect(rightResult.placement).toBe("right");

    const tallTargetRight: Rect = { x: 1700, y: 50, width: 100, height: 980 };
    const leftResult = placeCallout(tallTargetRight, calloutSize, viewport);
    assertStrictlyClamped(leftResult, calloutSize, viewport);
    expect(leftResult.placement).toBe("left");
  });

  it("clamps to minimum margin (8, 8) when viewport is smaller than callout", () => {
    const tinyViewport = { width: 200, height: 100 };
    const target: Rect = { x: 50, y: 20, width: 40, height: 20 };
    const result = placeCallout(target, calloutSize, tinyViewport);

    assertStrictlyClamped(result, calloutSize, tinyViewport);
    expect(result.x).toBe(MARGIN);
    expect(result.y).toBe(MARGIN);
  });
});
