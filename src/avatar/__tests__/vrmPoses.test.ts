import { describe, expect, it } from "vitest";
import { computeVrmPose, type IdleGestureKind } from "../vrmPoses";
import type { AgentState } from "../../lib/tauri";

const POSES: Array<{
  name: string;
  agentState: AgentState;
  gesture: IdleGestureKind;
  audioLevel: number;
}> = [
  { name: "idle", agentState: "idle", gesture: "none", audioLevel: 0 },
  { name: "wave", agentState: "idle", gesture: "wave", audioLevel: 0 },
  { name: "kawaiiTilt", agentState: "idle", gesture: "kawaiiTilt", audioLevel: 0 },
  { name: "happySway", agentState: "idle", gesture: "happySway", audioLevel: 0 },
  { name: "sit", agentState: "idle", gesture: "sit", audioLevel: 0 },
  { name: "thinking", agentState: "thinking", gesture: "none", audioLevel: 0 },
  { name: "speaking", agentState: "speaking", gesture: "none", audioLevel: 0.72 },
];

describe("computeVrmPose", () => {
  it("produces finite bone targets for all 7 poses in both VRM 0.0 and VRM 1.0", () => {
    for (const isVrm0 of [true, false]) {
      for (const spec of POSES) {
        const pose = computeVrmPose({
          t: 0.35,
          isVrm0,
          extraArmDrop: 0.57,
          baseHipsY: 1.02,
          agentState: spec.agentState,
          audioLevel: spec.audioLevel,
          gesture: spec.gesture,
        });

        for (const [key, value] of Object.entries(pose)) {
          if (typeof value === "number") {
            expect(Number.isFinite(value), `${spec.name} vrm0=${isVrm0} ${key}`).toBe(true);
          }
        }
      }
    }
  });

  it("mirrors axis-dependent angles between VRM 0.0 and VRM 1.0", () => {
    const vrm0 = computeVrmPose({
      t: 0.35,
      isVrm0: true,
      extraArmDrop: 0.57,
      baseHipsY: 1.02,
      agentState: "idle",
      audioLevel: 0,
      gesture: "sit",
    });
    const vrm1 = computeVrmPose({
      t: 0.35,
      isVrm0: false,
      extraArmDrop: 0.57,
      baseHipsY: 1.02,
      agentState: "idle",
      audioLevel: 0,
      gesture: "sit",
    });

    expect(vrm0.lLegX).toBeCloseTo(-vrm1.lLegX, 5);
    expect(vrm0.lKneeX).toBeCloseTo(-vrm1.lKneeX, 5);
    expect(vrm0.lUpperZ).toBeCloseTo(-vrm1.lUpperZ, 5);
    expect(vrm0.hipsY).toBeLessThan(0.75);
  });

  it("opens mouth on speaking and suppresses blink during happy kawaii gestures", () => {
    const speaking = computeVrmPose({
      t: 0.35,
      isVrm0: true,
      extraArmDrop: 0.57,
      baseHipsY: 1.02,
      agentState: "speaking",
      audioLevel: 0.72,
      gesture: "none",
    });
    expect(speaking.exprAa).toBeCloseTo(0.72, 5);
    expect(speaking.suppressBlink).toBe(false);

    const kawaii = computeVrmPose({
      t: 0.2,
      isVrm0: true,
      extraArmDrop: 0.57,
      baseHipsY: 1.02,
      agentState: "idle",
      audioLevel: 0,
      gesture: "kawaiiTilt",
    });
    expect(kawaii.suppressBlink).toBe(true);
    expect(kawaii.exprHappy).toBeGreaterThan(0.7);
  });

  it("keeps character seated while speaking or thinking when sitMode is enabled", () => {
    const seatedSpeak = computeVrmPose({
      t: 0.35,
      isVrm0: true,
      extraArmDrop: 0.57,
      baseHipsY: 1.02,
      agentState: "speaking",
      audioLevel: 0.65,
      gesture: "none",
      sitMode: true,
    });
    expect(seatedSpeak.hipsY).toBeLessThan(0.75);
    expect(seatedSpeak.lLegX).toBeGreaterThan(1.2);
    expect(seatedSpeak.exprAa).toBeCloseTo(0.65, 5);
    expect(seatedSpeak.suppressBlink).toBe(false);
  });
});
