import * as THREE from "three";
import type { VRM } from "@pixiv/three-vrm";
import type { AgentState } from "../lib/tauri";

export type IdleGestureKind = "none" | "wave" | "kawaiiTilt" | "happySway" | "sit";

export interface PoseInput {
  t: number;
  isVrm0: boolean;
  extraArmDrop: number;
  baseHipsY: number;
  agentState: AgentState;
  audioLevel: number;
  gesture: IdleGestureKind;
  sitMode?: boolean;
  inertiaOx?: number;
}

export interface VrmPoseTargets {
  hipsY: number;
  hipsRotY: number;
  hipsRotZ: number;
  spineX: number;
  spineZ: number;
  chestX: number;
  headX: number;
  headY: number;
  headZ: number;
  lUpperX: number;
  lUpperY: number;
  lUpperZ: number;
  lLowerX: number;
  lLowerY: number;
  lLowerZ: number;
  lHandX: number;
  lHandY: number;
  lHandZ: number;
  rUpperX: number;
  rUpperY: number;
  rUpperZ: number;
  rLowerX: number;
  rLowerY: number;
  rLowerZ: number;
  rHandX: number;
  rHandY: number;
  rHandZ: number;
  lLegX: number;
  lLegY: number;
  lLegZ: number;
  lKneeX: number;
  lFootX: number;
  rLegX: number;
  rLegY: number;
  rLegZ: number;
  rKneeX: number;
  rFootX: number;
  exprAa: number;
  exprHappy: number;
  exprRelaxed: number;
  exprSurprised: number;
  suppressBlink: boolean;
}

export function lerp(current: number, target: number, alpha: number): number {
  return current + (target - current) * Math.min(1, alpha);
}

/**
 * Calcula cuánto hay que bajar los brazos desde la pose de reposo del modelo
 * usando los huesos RAW reales dentro de `vrm.scene`.
 */
export function computeExtraArmDrop(vrm: VRM): number {
  const humanoid = vrm.humanoid;
  if (!humanoid) return 0.7;
  const upper = humanoid.getRawBoneNode("leftUpperArm");
  const lower = humanoid.getRawBoneNode("leftLowerArm");
  if (!upper || !lower) return 0.7;
  const uPos = new THREE.Vector3();
  const lPos = new THREE.Vector3();
  upper.getWorldPosition(uPos);
  lower.getWorldPosition(lPos);
  const dy = uPos.y - lPos.y;
  const dx = Math.abs(lPos.x - uPos.x);
  const currentAngle = Math.atan2(dy, Math.max(0.001, dx));
  // Objetivo: brazos descansando a ~68° hacia abajo (1.18 rad).
  return Math.max(0.1, 1.18 - currentAngle);
}

/**
 * Encuadra el cuerpo completo usando los huesos RAW reales dentro de `vrm.scene`
 * (cabeza → pies) para ignorar vértices invisibles/accesorios y llenar bien la ventana.
 */
export function frameCameraFullBody(
  vrm: VRM,
  camera: THREE.PerspectiveCamera,
  yawOffsetRad = 0,
) {
  vrm.scene.updateMatrixWorld(true);
  const head = vrm.humanoid?.getRawBoneNode("head");
  const lFoot = vrm.humanoid?.getRawBoneNode("leftFoot");
  const rFoot = vrm.humanoid?.getRawBoneNode("rightFoot");

  let minY = 0;
  let maxY = 1.72;

  if (head) {
    const headPos = new THREE.Vector3();
    head.getWorldPosition(headPos);
    if (headPos.y > 0.6) {
      maxY = headPos.y + 0.34;
    }
  }
  if (lFoot || rFoot) {
    const fPos = new THREE.Vector3();
    (lFoot ?? rFoot)!.getWorldPosition(fPos);
    minY = Math.max(0, fPos.y - 0.12);
  }

  if (maxY - minY < 0.8) {
    minY = 0;
    maxY = 1.72;
  }

  const bodyHeight = maxY - minY;
  const centerY = (minY + maxY) * 0.5;
  const framedHeight = bodyHeight * 1.06;
  const fovRad = THREE.MathUtils.degToRad(camera.fov);
  const distance = framedHeight / (2 * Math.tan(fovRad / 2));

  camera.position.set(
    Math.sin(yawOffsetRad) * distance,
    centerY,
    Math.cos(yawOffsetRad) * distance,
  );
  camera.lookAt(0, centerY, 0);
}

/**
 * Calcula los ángulos objetivo de cada hueso y expresión para el estado/gesto actual.
 * Convención de ejes normalizados:
 * - En VRM 0.0 (frente = -Z, brazo izq = -X, der = +X): v0 = +1
 * - En VRM 1.0 (frente = +Z, brazo izq = +X, der = -X): v0 = -1
 */
export function computeVrmPose(input: PoseInput): VrmPoseTargets {
  const { t, isVrm0, extraArmDrop, baseHipsY, agentState, audioLevel, gesture } = input;
  const v0 = isVrm0 ? 1 : -1;
  const level = Math.max(0, Math.min(1, audioLevel));
  const isSeated = Boolean(input.sitMode) || gesture === "sit";

  // === POSE DEFAULT ESTILIZADA (Contrapposto: mano izq. en cintura, brazo der. relajado) ===
  let hipsY = baseHipsY + Math.sin(t * 1.4) * 0.004;
  let hipsRotY = 0.14 + Math.sin(t * 0.4) * 0.02;
  let hipsRotZ = 0.045 * v0 + Math.sin(t * 0.55) * 0.012 + (input.inertiaOx ?? 0) * 0.9;
  let spineX = (agentState === "listening" ? -0.05 : 0) * v0 + Math.sin(t * 1.4) * 0.015;
  let spineZ = -0.04 * v0;
  let chestX = Math.sin(t * 1.4 - 0.4) * 0.014;

  let headX = -0.02 * v0 + Math.sin(t * 0.7) * 0.018;
  let headY = -0.1 + Math.sin(t * 0.45) * 0.035;
  let headZ = -0.04 * v0 + Math.sin(t * 0.6) * 0.018;

  // Brazo izquierdo: mano en la cintura (codo afuera, antebrazo doblado hacia adentro apoyado en la cadera).
  let lUpperX = 0.0;
  let lUpperY = 0.0;
  let lUpperZ = 0.08 * v0 + Math.sin(t * 1.4) * 0.012;
  let lLowerX = 0.0;
  let lLowerY = -2.28 * v0;
  let lLowerZ = 0.35 * v0;
  let lHandX = 0.0;
  let lHandY = 0.0;
  let lHandZ = 0.15 * v0;

  // Brazo derecho: relajado naturalmente al costado.
  let rUpperX = 0.0;
  let rUpperY = 0.04 * v0;
  let rUpperZ = -extraArmDrop * 1.15 * v0 - Math.sin(t * 1.4) * 0.014;
  let rLowerX = 0.0;
  let rLowerY = 0.14 * v0;
  let rLowerZ = -0.02 * v0;
  let rHandX = -0.1 * v0;
  let rHandY = 0.0;
  let rHandZ = 0.04 * v0;

  // Piernas: peso en la derecha, izquierda suavemente flexionada adelante.
  let lLegX = 0.18 * v0;
  let lLegY = -0.05 * v0;
  let lLegZ = -0.04 * v0;
  let lKneeX = -0.32 * v0;
  let lFootX = 0.12 * v0;
  let rLegX = -0.02 * v0;
  let rLegY = 0.0;
  let rLegZ = 0.02 * v0;
  let rKneeX = -0.03 * v0;
  let rFootX = 0.02 * v0;

  // === MODO SENTADA (persistente o animación poco frecuente) ===
  if (isSeated) {
    const legSwing = Math.sin(t * 2.2) * 0.1;
    hipsY = baseHipsY - 0.34 + Math.sin(t * 1.4) * 0.005;
    hipsRotY = 0.1;
    hipsRotZ = 0.02 * v0;
    spineX = 0.02 * v0 + Math.sin(t * 1.4) * 0.014;
    spineZ = -0.02 * v0;
    headZ = Math.sin(t * 1.1) * 0.05 * v0;
    headY = -0.06 + Math.sin(t * 0.7) * 0.06;

    lLegX = 1.44 * v0;
    lLegZ = -0.02 * v0;
    lKneeX = (-1.52 + legSwing) * v0;
    lFootX = 0.06 * v0;
    rLegX = 1.44 * v0;
    rLegZ = 0.02 * v0;
    rKneeX = (-1.52 - legSwing) * v0;
    rFootX = 0.06 * v0;

    // Manos descansando suavemente sobre la parte superior de los muslos.
    lUpperX = 0.0;
    lUpperZ = 0.68 * v0;
    lUpperY = -0.26 * v0;
    lLowerX = 0.0;
    lLowerZ = 0.05 * v0;
    lLowerY = -1.08 * v0;
    lHandX = 0.0;
    lHandY = 0.0;
    lHandZ = 0.1 * v0;
    rUpperX = 0.0;
    rUpperZ = -0.68 * v0;
    rUpperY = 0.26 * v0;
    rLowerX = 0.0;
    rLowerZ = -0.05 * v0;
    rLowerY = 1.08 * v0;
    rHandX = 0.0;
    rHandY = 0.0;
    rHandZ = -0.1 * v0;
  } else if (gesture === "wave") {
    // Saludo claro: antebrazo sube recto con rLowerZ y la palma gira hacia el frente con rHandX (no rLowerX).
    const waveSwing = Math.sin(t * 7.5);
    hipsRotY = 0.06;
    headZ = 0.09 * v0;
    headY = -0.04;
    rUpperX = 0.0;
    rUpperZ = 0.34 * v0;
    rUpperY = 0.22 * v0;
    rLowerX = 0.0;
    rLowerZ = (1.36 + waveSwing * 0.16) * v0;
    rLowerY = 0.08 * v0;
    rHandX = 1.5 * v0;
    rHandY = 0.0;
    rHandZ = 0.0;
  } else if (gesture === "kawaiiTilt") {
    const sway = Math.sin(t * 2.8);
    hipsRotZ = (0.05 + sway * 0.03) * v0;
    spineZ = -0.05 * v0;
    headZ = (-0.17 + sway * 0.035) * v0;
    headY = -0.04;
    headX = -0.04 * v0;
    lUpperX = 0.0;
    lUpperZ = 0.74 * v0;
    lUpperY = -0.24 * v0;
    lLowerX = 0.0;
    lLowerZ = -0.58 * v0;
    lLowerY = -1.48 * v0;
    lHandX = 0.0;
    lHandY = 0.0;
    lHandZ = 0.22 * v0;
    rUpperX = 0.0;
    rUpperZ = -0.74 * v0;
    rUpperY = 0.24 * v0;
    rLowerX = 0.0;
    rLowerZ = 0.58 * v0;
    rLowerY = 1.48 * v0;
    rHandX = 0.0;
    rHandY = 0.0;
    rHandZ = -0.22 * v0;
  } else if (gesture === "happySway") {
    const sway = Math.sin(t * 3.0);
    hipsY = baseHipsY + Math.abs(sway) * 0.012;
    hipsRotZ = (0.05 + sway * 0.05) * v0;
    spineZ = (-0.04 - sway * 0.035) * v0;
    headZ = sway * 0.12 * v0;
    headY = sway * 0.06;
    lUpperX = 0.0;
    lUpperZ = 0.78 * v0;
    lUpperY = -0.2 * v0;
    lLowerX = 0.0;
    lLowerZ = -0.15 * v0;
    lLowerY = -0.42 * v0;
    rUpperX = 0.0;
    rUpperZ = -0.78 * v0;
    rUpperY = 0.2 * v0;
    rLowerX = 0.0;
    rLowerZ = 0.15 * v0;
    rLowerY = 0.42 * v0;
  }

  // === REACCIONES A ESTADOS DEL AGENTE ===
  if (agentState === "thinking" || agentState === "capturing") {
    headX = 0.08 * v0;
    headZ = -0.14 * v0;
    headY = -0.1;
    // Mano derecha elevada con los dedos cerca del mentón en pose pensativa clásica.
    rUpperX = 0.0;
    rUpperZ = -0.22 * v0;
    rUpperY = 0.72 * v0;
    rLowerX = 0.0;
    rLowerZ = 1.24 * v0;
    rLowerY = 1.38 * v0;
    rHandX = 0.0;
    rHandY = 0.0;
    rHandZ = -0.32 * v0;
  } else if (level > 0.04 || agentState === "speaking") {
    const amp = Math.max(level, 0.2);
    headX += -level * 0.08 * Math.sin(t * 10) * v0;
    // Brazo derecho en ademán conversacional natural a la altura del torso.
    rUpperX = 0.0;
    rUpperZ = (-0.68 + Math.sin(t * 4.2) * 0.09 * amp) * v0;
    rUpperY = (0.25 + Math.sin(t * 3.6) * 0.08 * amp) * v0;
    rLowerX = 0.0;
    rLowerZ = (0.22 + Math.sin(t * 5.0) * 0.12 * amp) * v0;
    rLowerY = (0.88 + Math.sin(t * 4.0) * 0.1 * amp) * v0;
    rHandX = 0.0;
    rHandY = 0.0;
    rHandZ = -0.1 * v0;
  }

  const suppressBlink = !isSeated && (gesture === "kawaiiTilt" || gesture === "happySway");
  const exprHappy = isSeated
    ? 0.55
    : gesture === "wave" || gesture === "happySway"
      ? 0.8
      : gesture === "kawaiiTilt"
        ? 0.78
        : agentState === "speaking" || agentState === "guiding"
          ? 0.4
          : 0.2;
  const exprRelaxed = isSeated
    ? 0.25
    : gesture === "kawaiiTilt" || gesture === "happySway"
      ? 0.65
      : 0.1;
  const exprSurprised = agentState === "awaitingConfirmation" ? 0.45 : 0;

  return {
    hipsY,
    hipsRotY,
    hipsRotZ,
    spineX,
    spineZ,
    chestX,
    headX,
    headY,
    headZ,
    lUpperX,
    lUpperY,
    lUpperZ,
    lLowerX,
    lLowerY,
    lLowerZ,
    lHandX,
    lHandY,
    lHandZ,
    rUpperX,
    rUpperY,
    rUpperZ,
    rLowerX,
    rLowerY,
    rLowerZ,
    rHandX,
    rHandY,
    rHandZ,
    lLegX,
    lLegY,
    lLegZ,
    lKneeX,
    lFootX,
    rLegX,
    rLegY,
    rLegZ,
    rKneeX,
    rFootX,
    exprAa: level,
    exprHappy,
    exprRelaxed,
    exprSurprised,
    suppressBlink,
  };
}

export function applyVrmPose(
  vrm: VRM,
  pose: VrmPoseTargets,
  smooth: number,
  blinkWeight: number,
) {
  const expr = vrm.expressionManager;
  if (expr) {
    expr.setValue("aa", pose.exprAa);
    expr.setValue("blink", pose.suppressBlink ? 0 : blinkWeight);
    expr.setValue("happy", pose.exprHappy);
    expr.setValue("surprised", pose.exprSurprised);
    expr.setValue("relaxed", pose.exprRelaxed);
  }

  const humanoid = vrm.humanoid;
  if (!humanoid) return;

  const setVal = (cur: number, target: number, s: number) =>
    s >= 1 ? target : lerp(cur, target, s);

  const hips = humanoid.getNormalizedBoneNode("hips");
  const spine = humanoid.getNormalizedBoneNode("spine");
  const chest = humanoid.getNormalizedBoneNode("chest");
  const neck = humanoid.getNormalizedBoneNode("neck");
  const head = humanoid.getNormalizedBoneNode("head");
  const lUpper = humanoid.getNormalizedBoneNode("leftUpperArm");
  const lLower = humanoid.getNormalizedBoneNode("leftLowerArm");
  const lHand = humanoid.getNormalizedBoneNode("leftHand");
  const rUpper = humanoid.getNormalizedBoneNode("rightUpperArm");
  const rLower = humanoid.getNormalizedBoneNode("rightLowerArm");
  const rHand = humanoid.getNormalizedBoneNode("rightHand");
  const lUpperLeg = humanoid.getNormalizedBoneNode("leftUpperLeg");
  const lLowerLeg = humanoid.getNormalizedBoneNode("leftLowerLeg");
  const lFoot = humanoid.getNormalizedBoneNode("leftFoot");
  const rUpperLeg = humanoid.getNormalizedBoneNode("rightUpperLeg");
  const rLowerLeg = humanoid.getNormalizedBoneNode("rightLowerLeg");
  const rFoot = humanoid.getNormalizedBoneNode("rightFoot");

  if (hips) {
    hips.position.y = setVal(hips.position.y, pose.hipsY, smooth >= 1 ? 1 : smooth * 1.4);
    hips.rotation.y = setVal(hips.rotation.y, pose.hipsRotY, smooth);
    hips.rotation.z = setVal(hips.rotation.z, pose.hipsRotZ, smooth);
  }
  if (spine) {
    spine.rotation.x = setVal(spine.rotation.x, pose.spineX, smooth);
    spine.rotation.z = setVal(spine.rotation.z, pose.spineZ, smooth);
  }
  if (chest) {
    chest.rotation.x = setVal(chest.rotation.x, pose.chestX, smooth);
  }
  if (neck) {
    neck.rotation.y = setVal(neck.rotation.y, pose.headY * 0.35, smooth);
  }
  if (head) {
    head.rotation.x = setVal(head.rotation.x, pose.headX, smooth);
    head.rotation.y = setVal(head.rotation.y, pose.headY * 0.65, smooth);
    head.rotation.z = setVal(head.rotation.z, pose.headZ, smooth);
  }

  if (lUpper) {
    lUpper.rotation.x = setVal(lUpper.rotation.x, pose.lUpperX, smooth);
    lUpper.rotation.y = setVal(lUpper.rotation.y, pose.lUpperY, smooth);
    lUpper.rotation.z = setVal(lUpper.rotation.z, pose.lUpperZ, smooth);
  }
  if (lLower) {
    lLower.rotation.x = setVal(lLower.rotation.x, pose.lLowerX, smooth);
    lLower.rotation.y = setVal(lLower.rotation.y, pose.lLowerY, smooth);
    lLower.rotation.z = setVal(lLower.rotation.z, pose.lLowerZ, smooth);
  }
  if (lHand) {
    lHand.rotation.x = setVal(lHand.rotation.x, pose.lHandX, smooth);
    lHand.rotation.y = setVal(lHand.rotation.y, pose.lHandY, smooth);
    lHand.rotation.z = setVal(lHand.rotation.z, pose.lHandZ, smooth);
  }

  if (rUpper) {
    rUpper.rotation.x = setVal(rUpper.rotation.x, pose.rUpperX, smooth);
    rUpper.rotation.y = setVal(rUpper.rotation.y, pose.rUpperY, smooth);
    rUpper.rotation.z = setVal(rUpper.rotation.z, pose.rUpperZ, smooth);
  }
  if (rLower) {
    rLower.rotation.x = setVal(rLower.rotation.x, pose.rLowerX, smooth);
    rLower.rotation.y = setVal(rLower.rotation.y, pose.rLowerY, smooth);
    rLower.rotation.z = setVal(rLower.rotation.z, pose.rLowerZ, smooth);
  }
  if (rHand) {
    rHand.rotation.x = setVal(rHand.rotation.x, pose.rHandX, smooth);
    rHand.rotation.y = setVal(rHand.rotation.y, pose.rHandY, smooth);
    rHand.rotation.z = setVal(rHand.rotation.z, pose.rHandZ, smooth);
  }

  if (lUpperLeg) {
    lUpperLeg.rotation.x = setVal(lUpperLeg.rotation.x, pose.lLegX, smooth);
    lUpperLeg.rotation.y = setVal(lUpperLeg.rotation.y, pose.lLegY, smooth);
    lUpperLeg.rotation.z = setVal(lUpperLeg.rotation.z, pose.lLegZ, smooth);
  }
  if (lLowerLeg) {
    lLowerLeg.rotation.x = setVal(lLowerLeg.rotation.x, pose.lKneeX, smooth);
  }
  if (lFoot) {
    lFoot.rotation.x = setVal(lFoot.rotation.x, pose.lFootX, smooth);
  }
  if (rUpperLeg) {
    rUpperLeg.rotation.x = setVal(rUpperLeg.rotation.x, pose.rLegX, smooth);
    rUpperLeg.rotation.y = setVal(rUpperLeg.rotation.y, pose.rLegY, smooth);
    rUpperLeg.rotation.z = setVal(rUpperLeg.rotation.z, pose.rLegZ, smooth);
  }
  if (rLowerLeg) {
    rLowerLeg.rotation.x = setVal(rLowerLeg.rotation.x, pose.rKneeX, smooth);
  }
  if (rFoot) {
    rFoot.rotation.x = setVal(rFoot.rotation.x, pose.rFootX, smooth);
  }
}
