import { useEffect, useRef, useState } from "react";
import { loadAvatarAsset, type AgentState, type AvatarImageSlots } from "../lib/tauri";

export interface ImageAvatarProps {
  slots: AvatarImageSlots;
  agentState: AgentState;
  audioLevel: number;
  bounceEnabled: boolean;
  talkThreshold: number;
  onFallbackEmpty?: () => void;
}

type SlotKey = keyof AvatarImageSlots;

function mimeFromFileName(fileName: string): string {
  const lower = fileName.toLowerCase();
  if (lower.endsWith(".png")) return "image/png";
  if (lower.endsWith(".webp")) return "image/webp";
  return "image/jpeg";
}

export function selectActiveImageSlot(params: {
  urls: Partial<Record<SlotKey, string>>;
  agentState: AgentState;
  isTalkingFrame: boolean;
  isBlinking: boolean;
}): { slot: SlotKey; url: string } | null {
  const { urls, agentState, isTalkingFrame, isBlinking } = params;

  if (
    (agentState === "thinking" || agentState === "capturing" || agentState === "acting") &&
    urls.thinking
  ) {
    return { slot: "thinking", url: urls.thinking };
  }

  if (isTalkingFrame && urls.talking) {
    return { slot: "talking", url: urls.talking };
  }

  if (isBlinking && urls.blink) {
    return { slot: "blink", url: urls.blink };
  }

  if (urls.idle) {
    return { slot: "idle", url: urls.idle };
  }

  // Si no hay idle pero el usuario cargó algún otro slot, usar el primero disponible.
  for (const key of ["talking", "thinking", "blink"] as SlotKey[]) {
    if (urls[key]) {
      return { slot: key, url: urls[key]! };
    }
  }

  return null;
}

export function ImageAvatar({
  slots,
  agentState,
  audioLevel,
  bounceEnabled,
  talkThreshold,
}: ImageAvatarProps) {
  const [urls, setUrls] = useState<Partial<Record<SlotKey, string>>>({});
  const [blinking, setBlinking] = useState(false);
  const [talkingHold, setTalkingHold] = useState(false);
  const holdTimerRef = useRef<number | undefined>(undefined);

  // Cargar las imágenes configuradas en ObjectURLs y liberar memoria al cambiar/desmontar.
  useEffect(() => {
    let disposed = false;
    const createdUrls: string[] = [];

    const loadAll = async () => {
      const next: Partial<Record<SlotKey, string>> = {};
      const entries: Array<[SlotKey, string | null]> = [
        ["idle", slots.idle],
        ["talking", slots.talking],
        ["blink", slots.blink],
        ["thinking", slots.thinking],
      ];

      await Promise.all(
        entries.map(async ([key, fileName]) => {
          if (!fileName) return;
          try {
            const buf = await loadAvatarAsset(fileName);
            if (disposed) return;
            const blob = new Blob([buf], { type: mimeFromFileName(fileName) });
            const url = URL.createObjectURL(blob);
            createdUrls.push(url);
            next[key] = url;
          } catch {
            // Ignorar si el archivo fue borrado externamente.
          }
        }),
      );

      if (!disposed) {
        setUrls(next);
      }
    };

    void loadAll();

    return () => {
      disposed = true;
      for (const url of createdUrls) {
        URL.revokeObjectURL(url);
      }
    };
  }, [slots.idle, slots.talking, slots.blink, slots.thinking]);

  // Histéresis corta (~90ms) para que el sprite de boca abierta no parpadee entre sílabas.
  useEffect(() => {
    const threshold = Math.max(0.02, Math.min(0.5, talkThreshold));
    if (audioLevel >= threshold) {
      if (holdTimerRef.current !== undefined) {
        window.clearTimeout(holdTimerRef.current);
        holdTimerRef.current = undefined;
      }
      setTalkingHold(true);
    } else if (talkingHold) {
      if (holdTimerRef.current === undefined) {
        holdTimerRef.current = window.setTimeout(() => {
          holdTimerRef.current = undefined;
          setTalkingHold(false);
        }, 90);
      }
    }
  }, [audioLevel, talkThreshold, talkingHold]);

  useEffect(() => {
    return () => {
      if (holdTimerRef.current !== undefined) {
        window.clearTimeout(holdTimerRef.current);
      }
    };
  }, []);

  // Parpadeo periódico solo si existe imagen de parpadeo.
  useEffect(() => {
    if (!urls.blink) {
      setBlinking(false);
      return;
    }
    let blinkTimeout: number | undefined;
    let reopenTimeout: number | undefined;
    let disposed = false;

    const schedule = () => {
      const delay = 3000 + Math.random() * 3200;
      blinkTimeout = window.setTimeout(() => {
        if (disposed) return;
        setBlinking(true);
        reopenTimeout = window.setTimeout(() => {
          if (disposed) return;
          setBlinking(false);
          schedule();
        }, 140);
      }, delay);
    };
    schedule();

    return () => {
      disposed = true;
      if (blinkTimeout !== undefined) window.clearTimeout(blinkTimeout);
      if (reopenTimeout !== undefined) window.clearTimeout(reopenTimeout);
    };
  }, [urls.blink]);

  const active = selectActiveImageSlot({
    urls,
    agentState,
    isTalkingFrame: talkingHold,
    isBlinking: blinking,
  });

  if (!active) {
    return (
      <div
        data-testid="image-avatar-empty"
        className="flex h-full w-full items-center justify-center rounded-2xl border border-dashed border-stone-400/70 bg-stone-900/70 p-4 text-center text-xs font-medium text-stone-100"
      >
        Sin imagen configurada
      </div>
    );
  }

  const clamped = Math.max(0, Math.min(1, audioLevel));
  // Si solo hay 1 imagen (sin talking), siempre aplicamos un movimiento reactivo suave al hablar.
  const shouldBounce = bounceEnabled || !urls.talking;
  const translateY = shouldBounce ? -clamped * 12 : 0;
  const scaleX = shouldBounce ? 1 + clamped * 0.045 : 1;
  const scaleY = shouldBounce ? 1 - clamped * 0.03 + (talkingHold ? 0.04 : 0) : 1;
  const rotateDeg = shouldBounce ? (talkingHold ? clamped * 2.5 : 0) : 0;

  return (
    <div
      data-testid="image-avatar"
      data-active-slot={active.slot}
      className="flex h-full w-full items-center justify-center p-2"
    >
      <img
        src={active.url}
        alt="AI Companion Avatar"
        draggable={false}
        className="avatar-breathe max-h-full max-w-full rounded-2xl object-contain select-none transition-transform duration-75 will-change-transform drop-shadow-[0_10px_18px_rgba(15,23,42,0.28)]"
        style={{
          transform: `translate3d(0, ${translateY.toFixed(1)}px, 0) scale(${scaleX.toFixed(3)}, ${scaleY.toFixed(3)}) rotate(${rotateDeg.toFixed(1)}deg)`,
        }}
      />
    </div>
  );
}
