export interface Rect {
  x: number;
  y: number;
  width: number;
  height: number;
}

export type CalloutPlacement = "top" | "bottom" | "left" | "right";

const VIEWPORT_MARGIN = 8;
const CALLOUT_GAP = 12;

function clamp(value: number, min: number, max: number): number {
  return Math.min(Math.max(value, min), max);
}

/**
 * Computes a callout card position near `target`, preferring `bottom`, then
 * `top`, then `right`, then `left`, and always clamping the card strictly
 * inside `[8, Math.max(8, viewport - calloutSize - 8)]` on both axes.
 */
export function placeCallout(
  target: Rect,
  calloutSize: { width: number; height: number },
  viewport: { width: number; height: number },
): { x: number; y: number; placement: CalloutPlacement } {
  const maxX = Math.max(VIEWPORT_MARGIN, viewport.width - calloutSize.width - VIEWPORT_MARGIN);
  const maxY = Math.max(VIEWPORT_MARGIN, viewport.height - calloutSize.height - VIEWPORT_MARGIN);

  const centerX = target.x + target.width / 2 - calloutSize.width / 2;
  const centerY = target.y + target.height / 2 - calloutSize.height / 2;

  const bottomY = target.y + target.height + CALLOUT_GAP;
  if (bottomY + calloutSize.height <= viewport.height - VIEWPORT_MARGIN) {
    return {
      x: clamp(centerX, VIEWPORT_MARGIN, maxX),
      y: clamp(bottomY, VIEWPORT_MARGIN, maxY),
      placement: "bottom",
    };
  }

  const topY = target.y - CALLOUT_GAP - calloutSize.height;
  if (topY >= VIEWPORT_MARGIN) {
    return {
      x: clamp(centerX, VIEWPORT_MARGIN, maxX),
      y: clamp(topY, VIEWPORT_MARGIN, maxY),
      placement: "top",
    };
  }

  const rightX = target.x + target.width + CALLOUT_GAP;
  if (rightX + calloutSize.width <= viewport.width - VIEWPORT_MARGIN) {
    return {
      x: clamp(rightX, VIEWPORT_MARGIN, maxX),
      y: clamp(centerY, VIEWPORT_MARGIN, maxY),
      placement: "right",
    };
  }

  const leftX = target.x - CALLOUT_GAP - calloutSize.width;
  if (leftX >= VIEWPORT_MARGIN) {
    return {
      x: clamp(leftX, VIEWPORT_MARGIN, maxX),
      y: clamp(centerY, VIEWPORT_MARGIN, maxY),
      placement: "left",
    };
  }

  return {
    x: clamp(centerX, VIEWPORT_MARGIN, maxX),
    y: clamp(bottomY, VIEWPORT_MARGIN, maxY),
    placement: "bottom",
  };
}
