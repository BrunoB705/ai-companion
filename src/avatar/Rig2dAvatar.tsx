import { useEffect, useState } from "react";
import type { AgentState } from "../lib/tauri";

export interface Rig2dAvatarProps {
  agentState: AgentState;
  audioLevel: number;
  bounceEnabled: boolean;
}

function accentColorForState(state: AgentState): string {
  switch (state) {
    case "listening":
      return "#3b82f6";
    case "thinking":
    case "capturing":
      return "#8b5cf6";
    case "acting":
    case "verifying":
      return "#f59e0b";
    case "speaking":
    case "guiding":
      return "#10b981";
    case "awaitingConfirmation":
      return "#f97316";
    case "aborted":
      return "#ef4444";
    default:
      return "#38bdf8";
  }
}

export function Rig2dAvatar({
  agentState,
  audioLevel,
  bounceEnabled,
}: Rig2dAvatarProps) {
  const [blinking, setBlinking] = useState(false);

  // Parpadeo natural cada 2.8 - 5.8 segundos (sin loop rAF, consumo ~0% CPU).
  useEffect(() => {
    let blinkTimeout: number | undefined;
    let reopenTimeout: number | undefined;
    let disposed = false;

    const scheduleBlink = () => {
      const delay = 2800 + Math.random() * 3000;
      blinkTimeout = window.setTimeout(() => {
        if (disposed) return;
        setBlinking(true);
        reopenTimeout = window.setTimeout(() => {
          if (disposed) return;
          setBlinking(false);
          scheduleBlink();
        }, 140);
      }, delay);
    };

    scheduleBlink();
    return () => {
      disposed = true;
      if (blinkTimeout !== undefined) window.clearTimeout(blinkTimeout);
      if (reopenTimeout !== undefined) window.clearTimeout(reopenTimeout);
    };
  }, []);

  const accent = accentColorForState(agentState);
  const clamped = Math.max(0, Math.min(1, audioLevel));
  const isThinking = agentState === "thinking" || agentState === "capturing";
  const isListening = agentState === "listening";
  const isAsking = agentState === "awaitingConfirmation";
  const isSpeaking = clamped > 0.04 || agentState === "speaking";

  const mouthHeight = 3 + clamped * 19;
  const mouthWidth = 22 + clamped * 8;
  const bounceY = bounceEnabled ? -clamped * 7 : 0;
  const tiltDeg = isThinking ? -4 : isListening ? 3 : clamped * 2.5;
  const pupilOffsetX = isThinking ? 3.5 : 0;
  const pupilOffsetY = isThinking ? -2 : 0;

  return (
    <div
      data-testid="rig2d-avatar"
      className="flex h-full w-full items-center justify-center"
    >
      <div
        className="avatar-breathe h-full w-full transition-transform duration-75 will-change-transform"
        style={{
          transform: `translate3d(0, ${bounceY.toFixed(1)}px, 0) rotate(${tiltDeg.toFixed(1)}deg)`,
        }}
      >
        <svg
          viewBox="0 0 220 250"
          className="h-full w-full drop-shadow-[0_10px_18px_rgba(15,23,42,0.28)]"
          role="img"
          aria-label="AI Companion Avatar"
        >
          <defs>
            <linearGradient id="bodyGrad" x1="0%" y1="0%" x2="0%" y2="100%">
              <stop offset="0%" stopColor="#f8fafc" />
              <stop offset="100%" stopColor="#dbeafe" />
            </linearGradient>
            <linearGradient id="visorGrad" x1="0%" y1="0%" x2="100%" y2="100%">
              <stop offset="0%" stopColor="#1e293b" />
              <stop offset="100%" stopColor="#0f172a" />
            </linearGradient>
          </defs>

          {/* Aura sutil cuando habla o escucha */}
          {(isSpeaking || isListening) && (
            <ellipse
              cx="110"
              cy="128"
              rx={78 + clamped * 10}
              ry={84 + clamped * 10}
              fill={accent}
              opacity={0.14 + clamped * 0.16}
            />
          )}

          {/* Antena superior reactiva */}
          <line
            x1="110"
            y1="38"
            x2="110"
            y2="18"
            stroke="#94a3b8"
            strokeWidth="4.5"
            strokeLinecap="round"
          />
          <circle
            cx="110"
            cy="14"
            r={isSpeaking ? 7 + clamped * 2.5 : 6.5}
            fill={accent}
          />

          {/* Cuerpo / hombros */}
          <path
            d="M 56 198 C 56 172, 164 172, 164 198 L 172 232 C 172 240, 164 244, 154 244 L 66 244 C 56 244, 48 240, 48 232 Z"
            fill="url(#bodyGrad)"
            stroke="#cbd5e1"
            strokeWidth="2.5"
          />
          {/* Luz de núcleo en el pecho */}
          <rect
            x="92"
            y="204"
            width="36"
            height="10"
            rx="5"
            fill={accent}
            opacity={0.75 + clamped * 0.25}
          />

          {/* Auriculares laterales */}
          <rect x="26" y="94" width="16" height="44" rx="8" fill="#334155" />
          <rect x="178" y="94" width="16" height="44" rx="8" fill="#334155" />
          <rect x="29" y="104" width="6" height="24" rx="3" fill={accent} />
          <rect x="185" y="104" width="6" height="24" rx="3" fill={accent} />

          {/* Cabeza */}
          <rect
            x="38"
            y="38"
            width="144"
            height="142"
            rx="56"
            fill="url(#bodyGrad)"
            stroke="#cbd5e1"
            strokeWidth="3"
          />

          {/* Visor facial */}
          <rect
            x="54"
            y="62"
            width="112"
            height="92"
            rx="34"
            fill="url(#visorGrad)"
          />

          {/* Cejas expresivas */}
          <path
            d={
              isAsking
                ? "M 72 82 Q 84 74 96 81"
                : isThinking
                  ? "M 72 84 Q 84 82 96 86"
                  : "M 72 84 Q 84 79 96 83"
            }
            stroke={accent}
            strokeWidth="3.5"
            strokeLinecap="round"
            fill="none"
            opacity="0.85"
          />
          <path
            d={
              isAsking
                ? "M 124 81 Q 136 74 148 82"
                : isThinking
                  ? "M 124 86 Q 136 80 148 81"
                  : "M 124 83 Q 136 79 148 84"
            }
            stroke={accent}
            strokeWidth="3.5"
            strokeLinecap="round"
            fill="none"
            opacity="0.85"
          />

          {/* Ojos (con parpadeo) */}
          {blinking ? (
            <>
              <line
                x1="74"
                y1="102"
                x2="94"
                y2="102"
                stroke="#f8fafc"
                strokeWidth="4"
                strokeLinecap="round"
              />
              <line
                x1="126"
                y1="102"
                x2="146"
                y2="102"
                stroke="#f8fafc"
                strokeWidth="4"
                strokeLinecap="round"
              />
            </>
          ) : (
            <>
              <ellipse cx="84" cy="102" rx="10" ry="12" fill="#f8fafc" />
              <ellipse cx="136" cy="102" rx="10" ry="12" fill="#f8fafc" />
              <circle
                cx={84 + pupilOffsetX}
                cy={102 + pupilOffsetY}
                r="5.2"
                fill={accent}
              />
              <circle
                cx={136 + pupilOffsetX}
                cy={102 + pupilOffsetY}
                r="5.2"
                fill={accent}
              />
              <circle
                cx={86.5 + pupilOffsetX}
                cy={98.5 + pupilOffsetY}
                r="2"
                fill="#ffffff"
              />
              <circle
                cx={138.5 + pupilOffsetX}
                cy={98.5 + pupilOffsetY}
                r="2"
                fill="#ffffff"
              />
            </>
          )}

          {/* Boca articulada por amplitud real del audio */}
          {clamped > 0.03 ? (
            <ellipse
              data-testid="rig2d-mouth-open"
              cx="110"
              cy="132"
              rx={mouthWidth / 2}
              ry={mouthHeight / 2}
              fill={accent}
            />
          ) : (
            <path
              data-testid="rig2d-mouth-closed"
              d={
                isThinking
                  ? "M 99 133 Q 110 131 121 133"
                  : isAsking
                    ? "M 103 134 Q 110 130 117 134"
                    : "M 97 130 Q 110 139 123 130"
              }
              stroke={accent}
              strokeWidth="4"
              strokeLinecap="round"
              fill="none"
            />
          )}
        </svg>
      </div>
    </div>
  );
}
