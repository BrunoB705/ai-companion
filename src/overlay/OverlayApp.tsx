import { useEffect, useLayoutEffect, useRef, useState } from "react";
import {
  onOverlayClear,
  onOverlayControlBorder,
  onOverlayHighlight,
  type OverlayHighlightPayload,
} from "../lib/tauri";
import { placeCallout } from "./geometry";

const RING_PADDING = 4;
const DEFAULT_CALLOUT_SIZE = { width: 300, height: 96 };

function readViewportSize(): { width: number; height: number } {
  if (typeof window === "undefined") {
    return { width: 1920, height: 1080 };
  }
  return {
    width: window.innerWidth,
    height: window.innerHeight,
  };
}

export default function OverlayApp() {
  const [highlight, setHighlight] = useState<OverlayHighlightPayload | null>(null);
  const [controlBorder, setControlBorder] = useState(false);
  const [viewport, setViewport] = useState(readViewportSize);
  const [calloutSize, setCalloutSize] = useState(DEFAULT_CALLOUT_SIZE);
  const calloutRef = useRef<HTMLDivElement | null>(null);

  useEffect(() => {
    const handleResize = () => setViewport(readViewportSize());
    window.addEventListener("resize", handleResize);
    return () => window.removeEventListener("resize", handleResize);
  }, []);

  useEffect(() => {
    let disposed = false;
    const unlisteners: Array<() => void> = [];

    const register = (promise: Promise<() => void>) => {
      void promise
        .then((fn) => {
          if (disposed) {
            fn();
          } else {
            unlisteners.push(fn);
          }
        })
        .catch(() => {
          // Ignore when rendered outside the Tauri runtime.
        });
    };

    register(
      onOverlayHighlight((payload) => {
        setHighlight(payload);
      }),
    );

    register(
      onOverlayClear(() => {
        setHighlight(null);
      }),
    );

    register(
      onOverlayControlBorder((active) => {
        setControlBorder(Boolean(active));
      }),
    );

    return () => {
      disposed = true;
      for (const unlisten of unlisteners) {
        unlisten();
      }
    };
  }, []);

  useLayoutEffect(() => {
    if (!highlight || !calloutRef.current) {
      return;
    }
    const width = calloutRef.current.offsetWidth;
    const height = calloutRef.current.offsetHeight;
    if (width > 0 && height > 0) {
      setCalloutSize((prev) =>
        prev.width === width && prev.height === height ? prev : { width, height },
      );
    }
  }, [highlight]);

  const calloutPosition = highlight
    ? placeCallout(highlight.bbox, calloutSize, viewport)
    : null;

  const ringLeft = highlight ? Math.max(0, highlight.bbox.x - RING_PADDING) : 0;
  const ringTop = highlight ? Math.max(0, highlight.bbox.y - RING_PADDING) : 0;
  const ringWidth = highlight ? Math.max(12, highlight.bbox.width + RING_PADDING * 2) : 0;
  const ringHeight = highlight ? Math.max(12, highlight.bbox.height + RING_PADDING * 2) : 0;

  return (
    <div
      className="pointer-events-none fixed inset-0 h-screen w-screen overflow-hidden bg-transparent select-none"
      aria-live="polite"
    >
      {controlBorder && (
        <div
          data-testid="overlay-control-border"
          className="overlay-control-border pointer-events-none fixed inset-0 rounded-sm"
          aria-hidden="true"
        />
      )}

      {highlight && calloutPosition && (
        <>
          <div
            data-testid="overlay-highlight-ring"
            className="overlay-ring pointer-events-none fixed rounded-xl border-[3px] border-blue-500 bg-blue-500/10"
            style={{
              left: `${ringLeft}px`,
              top: `${ringTop}px`,
              width: `${ringWidth}px`,
              height: `${ringHeight}px`,
            }}
            aria-hidden="true"
          />

          <div
            ref={calloutRef}
            role="status"
            data-testid="overlay-callout"
            data-placement={calloutPosition.placement}
            data-step-done={highlight.stepDoneButton ? "true" : "false"}
            className="pointer-events-none fixed max-w-xs rounded-2xl border-2 border-blue-500 bg-white/95 px-4 py-3 text-base leading-snug font-medium text-stone-900 shadow-2xl"
            style={{
              left: `${calloutPosition.x}px`,
              top: `${calloutPosition.y}px`,
            }}
          >
            <p className="whitespace-pre-wrap">{highlight.message}</p>
          </div>
        </>
      )}
    </div>
  );
}
