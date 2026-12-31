import { Suspense, lazy, useEffect, useRef, useState } from "react";
import { getCurrentWindow } from "@tauri-apps/api/window";
import {
  DEFAULT_AVATAR_SETTINGS,
  getSettings,
  onAgentState,
  onAvatarAudioLevel,
  onAvatarSettingsUpdated,
  setAvatarAlwaysOnTop,
  setAvatarLocked,
  setAvatarPosition,
  setAvatarRotation,
  setAvatarSitMode,
  setAvatarSize,
  toggleAvatarVisible,
  toggleDockFromAvatar,
  type AgentState,
  type AvatarSettings,
} from "../lib/tauri";
import { ImageAvatar } from "./ImageAvatar";
import { Rig2dAvatar } from "./Rig2dAvatar";

// Carga diferida: Three.js y @pixiv/three-vrm ocupan 0 MB de RAM/VRAM si el usuario usa Rig 2D o Imagen.
const VrmAvatar = lazy(() => import("./VrmAvatar"));

export default function AvatarApp() {
  const [avatar, setAvatar] = useState<AvatarSettings>(DEFAULT_AVATAR_SETTINGS);
  const [agentState, setAgentState] = useState<AgentState>("idle");
  const [audioLevel, setAudioLevel] = useState(0);
  const [hovered, setHovered] = useState(false);
  const [justUnlocked, setJustUnlocked] = useState(false);
  const [dragImpulse, setDragImpulse] = useState<{ x: number; y: number; seq: number }>({
    x: 0,
    y: 0,
    seq: 0,
  });

  const smoothedLevelRef = useRef(0);
  const lastWinPosRef = useRef<{ x: number; y: number } | null>(null);
  const rotateDragRef = useRef<{ startX: number; startDeg: number; lastDeg: number } | null>(null);

  const wrapDeg = (deg: number): number => {
    let w = ((((deg + 180) % 360) + 360) % 360) - 180;
    if (w <= -180) w = 180;
    return Math.round(w * 10) / 10;
  };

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
          // Ignorar fuera del runtime Tauri (tests unitarios / preview).
        });
    };

    void getSettings()
      .then((loaded) => {
        if (!disposed && loaded.avatar) {
          setAvatar({ ...DEFAULT_AVATAR_SETTINGS, ...loaded.avatar });
        }
      })
      .catch(() => {});

    let unlockHintTimer: number | undefined;
    register(
      onAvatarSettingsUpdated((next) => {
        setAvatar((prev) => {
          if (prev.locked && !next.locked) {
            setJustUnlocked(true);
            if (unlockHintTimer !== undefined) window.clearTimeout(unlockHintTimer);
            unlockHintTimer = window.setTimeout(() => setJustUnlocked(false), 2600);
          } else if (next.locked) {
            setJustUnlocked(false);
          }
          return { ...DEFAULT_AVATAR_SETTINGS, ...next };
        });
      }),
    );

    register(
      onAgentState((nextState) => {
        setAgentState(nextState);
        if (nextState !== "speaking") {
          smoothedLevelRef.current = 0;
          setAudioLevel(0);
        }
      }),
    );

    register(
      onAvatarAudioLevel((raw) => {
        const clamped = Number.isFinite(raw) ? Math.max(0, Math.min(1, raw)) : 0;
        // Ataque rápido al abrir boca, decaimiento suave al cerrar.
        const prev = smoothedLevelRef.current;
        const next =
          clamped === 0
            ? 0
            : clamped > prev
              ? prev * 0.25 + clamped * 0.75
              : prev * 0.65 + clamped * 0.35;
        smoothedLevelRef.current = next;
        setAudioLevel(next);
      }),
    );

    // Guardar posición tras arrastrar la ventana (con debounce).
    let moveDebounce: number | undefined;
    try {
      const win = getCurrentWindow();
      register(
        win.onMoved(({ payload }) => {
          const prev = lastWinPosRef.current;
          if (prev) {
            const dx = Math.max(-60, Math.min(60, payload.x - prev.x));
            const dy = Math.max(-60, Math.min(60, payload.y - prev.y));
            if (Math.abs(dx) > 1 || Math.abs(dy) > 1) {
              setDragImpulse((cur) => ({ x: dx, y: dy, seq: cur.seq + 1 }));
            }
          }
          lastWinPosRef.current = { x: payload.x, y: payload.y };
          if (moveDebounce !== undefined) {
            window.clearTimeout(moveDebounce);
          }
          moveDebounce = window.setTimeout(() => {
            void setAvatarPosition(payload.x, payload.y);
          }, 300);
        }),
      );
    } catch {
      // Ignorar fuera de Tauri.
    }

    return () => {
      disposed = true;
      if (moveDebounce !== undefined) {
        window.clearTimeout(moveDebounce);
      }
      for (const unlisten of unlisteners) {
        unlisten();
      }
    };
  }, []);

  // Si el avatar está desactivado, desmontamos completamente el renderizador (0% CPU, 0 MB VRAM).
  if (!avatar.enabled) {
    return <div data-testid="avatar-disabled" className="h-screen w-screen bg-transparent" />;
  }

  const canInteract = !avatar.locked;

  const handlePointerDown = (e: React.PointerEvent<HTMLDivElement>) => {
    if (!canInteract) return;
    if ((e.target as HTMLElement).closest("button")) return;

    // Clic derecho + arrastrar: rotar modelo 3D libremente 360°.
    if (e.button === 2 && avatar.mode === "vrm") {
      e.preventDefault();
      const startDeg = avatar.vrmRotationDeg ?? 0;
      rotateDragRef.current = { startX: e.clientX, startDeg, lastDeg: startDeg };

      const onMove = (ev: PointerEvent) => {
        const drag = rotateDragRef.current;
        if (!drag) return;
        const nextDeg = wrapDeg(drag.startDeg + (ev.clientX - drag.startX) * 0.75);
        drag.lastDeg = nextDeg;
        setAvatar((prev) => ({ ...prev, vrmRotationDeg: nextDeg }));
      };

      const onUp = () => {
        const drag = rotateDragRef.current;
        rotateDragRef.current = null;
        window.removeEventListener("pointermove", onMove);
        window.removeEventListener("pointerup", onUp);
        if (drag) {
          void setAvatarRotation(drag.lastDeg);
        }
      };

      window.addEventListener("pointermove", onMove);
      window.addEventListener("pointerup", onUp);
      return;
    }

    if (e.button !== 0) return;
    try {
      void getCurrentWindow().startDragging();
    } catch {
      // Ignorar en entorno de pruebas.
    }
  };

  const adjustRotation = (deltaDeg: number) => {
    const next = wrapDeg((avatar.vrmRotationDeg ?? 0) + deltaDeg);
    setAvatar((prev) => ({ ...prev, vrmRotationDeg: next }));
    void setAvatarRotation(next);
  };

  const handleDoubleClick = (e: React.MouseEvent<HTMLDivElement>) => {
    if (!canInteract) return;
    if ((e.target as HTMLElement).closest("button")) return;
    void toggleDockFromAvatar();
  };

  const adjustSize = (delta: number) => {
    const next = Math.max(120, Math.min(720, avatar.sizePx + delta));
    if (next === avatar.sizePx) return;
    setAvatar((prev) => ({ ...prev, sizePx: next }));
    void setAvatarSize(next);
  };

  const handleWheel = (e: React.WheelEvent<HTMLDivElement>) => {
    if (!canInteract) return;
    const delta = e.deltaY < 0 ? 20 : -20;
    adjustSize(delta);
  };

  return (
    <div
      data-testid="avatar-root"
      onPointerDown={handlePointerDown}
      onContextMenu={(e) => e.preventDefault()}
      onDoubleClick={handleDoubleClick}
      onWheel={handleWheel}
      onMouseEnter={() => setHovered(true)}
      onMouseLeave={() => setHovered(false)}
      className={`relative h-screen w-screen overflow-hidden bg-transparent select-none ${
        canInteract ? "cursor-grab active:cursor-grabbing" : "cursor-default"
      }`}
    >
      {/* Controles rápidos al pasar el mouse (o brevemente al desbloquear con Ctrl+Shift+A) */}
      {canInteract && (hovered || justUnlocked) && (
        <div
          data-testid="avatar-quick-controls"
          className="absolute top-1.5 right-1.5 z-20 flex items-center gap-1 rounded-full bg-stone-900/75 px-1.5 py-1 text-[11px] text-white shadow-md backdrop-blur-xs"
        >
          {justUnlocked && (
            <span className="rounded-full bg-emerald-500/30 px-1.5 py-0.5 text-[10px] font-semibold text-emerald-200">
              Libre
            </span>
          )}
          <button
            type="button"
            title="Achicar avatar"
            onClick={() => adjustSize(-30)}
            className="rounded-full px-1.5 py-0.5 font-bold text-stone-200 transition hover:bg-white/20"
          >
            −
          </button>
          <button
            type="button"
            title="Agrandar avatar"
            onClick={() => adjustSize(30)}
            className="rounded-full px-1.5 py-0.5 font-bold text-stone-200 transition hover:bg-white/20"
          >
            +
          </button>
          {avatar.mode === "vrm" && (
            <>
              <button
                type="button"
                title="Rotar a la izquierda (o clic derecho + arrastrar)"
                onClick={() => adjustRotation(-30)}
                className="rounded-full px-1 py-0.5 text-stone-200 transition hover:bg-white/20"
              >
                ↺
              </button>
              <button
                type="button"
                title="Rotar a la derecha (o clic derecho + arrastrar)"
                onClick={() => adjustRotation(30)}
                className="rounded-full px-1 py-0.5 text-stone-200 transition hover:bg-white/20"
              >
                ↻
              </button>
              <button
                type="button"
                title={avatar.vrmSitMode ? "Ponerse de pie" : "Quedarse sentada"}
                onClick={() => {
                  const next = !avatar.vrmSitMode;
                  setAvatar((prev) => ({ ...prev, vrmSitMode: next }));
                  void setAvatarSitMode(next);
                }}
                className={`rounded-full px-1.5 py-0.5 transition hover:bg-white/20 ${
                  avatar.vrmSitMode ? "text-sky-300" : "text-stone-300"
                }`}
              >
                🪑
              </button>
            </>
          )}
          <button
            type="button"
            title={avatar.alwaysOnTop ? "Dejar de superponer" : "Superponer siempre"}
            onClick={() => void setAvatarAlwaysOnTop(!avatar.alwaysOnTop)}
            className={`rounded-full px-1.5 py-0.5 transition hover:bg-white/20 ${
              avatar.alwaysOnTop ? "text-sky-300" : "text-stone-400"
            }`}
          >
            {avatar.alwaysOnTop ? "📌" : "📍"}
          </button>
          <button
            type="button"
            title="Bloquear posición (click-through — Ctrl+Shift+A para alternar)"
            onClick={() => void setAvatarLocked(true)}
            className="rounded-full px-1.5 py-0.5 text-stone-200 transition hover:bg-white/20"
          >
            🔒
          </button>
          <button
            type="button"
            title="Ocultar avatar"
            onClick={() => void toggleAvatarVisible()}
            className="rounded-full px-1.5 py-0.5 text-stone-200 transition hover:bg-white/20"
          >
            ✕
          </button>
        </div>
      )}

      {/* Renderizador activo según modo */}
      {avatar.mode === "rig2d" && (
        <Rig2dAvatar
          agentState={agentState}
          audioLevel={audioLevel}
          bounceEnabled={avatar.bounceEnabled}
        />
      )}

      {avatar.mode === "image" && (
        <ImageAvatar
          slots={avatar.imageSlots}
          agentState={agentState}
          audioLevel={audioLevel}
          bounceEnabled={avatar.bounceEnabled}
          talkThreshold={avatar.talkThreshold}
        />
      )}

      {avatar.mode === "vrm" && (
        <Suspense
          fallback={
            <div className="flex h-full w-full items-center justify-center text-xs font-medium text-stone-200">
              ...
            </div>
          }
        >
          <VrmAvatar
            vrmFile={avatar.vrmFile}
            agentState={agentState}
            audioLevel={audioLevel}
            springBonesEnabled={avatar.vrmSpringBones}
            sitMode={Boolean(avatar.vrmSitMode)}
            rotationDeg={avatar.vrmRotationDeg ?? 0}
            dragImpulse={dragImpulse}
          />
        </Suspense>
      )}
    </div>
  );
}
