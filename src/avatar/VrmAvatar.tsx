import { useEffect, useRef, useState } from "react";
import * as THREE from "three";
import { GLTFLoader } from "three/examples/jsm/loaders/GLTFLoader.js";
import { VRM, VRMLoaderPlugin, VRMUtils } from "@pixiv/three-vrm";
import { loadAvatarAsset, type AgentState } from "../lib/tauri";
import {
  applyVrmPose,
  computeExtraArmDrop,
  computeVrmPose,
  frameCameraFullBody,
  type IdleGestureKind,
} from "./vrmPoses";

export interface VrmAvatarProps {
  vrmFile: string | null;
  agentState: AgentState;
  audioLevel: number;
  springBonesEnabled: boolean;
  sitMode?: boolean;
  rotationDeg?: number;
  dragImpulse?: { x: number; y: number; seq: number };
}

const ACTIVE_FPS = 45;
const SPRING_ACTIVE_FPS = 60;
const SPRING_IDLE_FPS = 30;
const IDLE_FPS = 12;

interface GestureState {
  kind: IdleGestureKind;
  startedAt: number;
  durationMs: number;
  nextAt: number;
}

function disposeObject3D(root: THREE.Object3D) {
  root.traverse((obj) => {
    const mesh = obj as THREE.Mesh;
    if (mesh.geometry) {
      mesh.geometry.dispose();
    }
    const mat = mesh.material;
    if (Array.isArray(mat)) {
      for (const m of mat) {
        disposeMaterial(m);
      }
    } else if (mat) {
      disposeMaterial(mat);
    }
  });
}

function disposeMaterial(mat: THREE.Material) {
  for (const value of Object.values(mat)) {
    if (value && typeof value === "object" && "isTexture" in value) {
      (value as THREE.Texture).dispose();
    }
  }
  mat.dispose();
}

function pickNextIdleGesture(now: number, previous: IdleGestureKind): GestureState {
  // Sentarse queda reservado exclusivamente para el toggle manual (🪑 / voz / Ajustes).
  const weighted: Array<{ kind: IdleGestureKind; weight: number }> = [
    { kind: "kawaiiTilt", weight: 40 },
    { kind: "happySway", weight: 40 },
    { kind: "wave", weight: 20 },
  ];
  const candidates = weighted.filter((c) => c.kind !== previous);
  const totalWeight = candidates.reduce((acc, c) => acc + c.weight, 0);
  let roll = Math.random() * totalWeight;
  let kind: IdleGestureKind = candidates[0].kind;
  for (const c of candidates) {
    roll -= c.weight;
    if (roll <= 0) {
      kind = c.kind;
      break;
    }
  }
  const durationMs = kind === "wave" ? 3_200 : 4_200;
  // Espera larga (35 a 75 segundos) entre animaciones autónomas.
  const cooldownMs = 35_000 + Math.random() * 40_000;
  return {
    kind,
    startedAt: now,
    durationMs,
    nextAt: now + durationMs + cooldownMs,
  };
}

export default function VrmAvatar({
  vrmFile,
  agentState,
  audioLevel,
  springBonesEnabled,
  sitMode = false,
  rotationDeg = 0,
  dragImpulse,
}: VrmAvatarProps) {
  const containerRef = useRef<HTMLDivElement | null>(null);
  const audioRef = useRef(audioLevel);
  const stateRef = useRef(agentState);
  const springRef = useRef(springBonesEnabled);
  const sitRef = useRef(sitMode);
  const rotDegRef = useRef(rotationDeg);
  const inertiaRef = useRef({ vx: 0, vy: 0, ox: 0, oy: 0 });
  const lastSeqRef = useRef(0);
  const [statusMessage, setStatusMessage] = useState<string | null>(null);

  audioRef.current = audioLevel;
  stateRef.current = agentState;
  springRef.current = springBonesEnabled;
  sitRef.current = sitMode;
  rotDegRef.current = rotationDeg;

  if (dragImpulse && dragImpulse.seq !== lastSeqRef.current) {
    lastSeqRef.current = dragImpulse.seq;
    // Impulso de inercia al arrastrar la ventana para que el pelo/falda/cintas se balanceen.
    inertiaRef.current.vx = Math.max(-0.9, Math.min(0.9, inertiaRef.current.vx - dragImpulse.x * 0.012));
    inertiaRef.current.vy = Math.max(-0.6, Math.min(0.6, inertiaRef.current.vy + dragImpulse.y * 0.008));
  }

  useEffect(() => {
    const container = containerRef.current;
    if (!container || !vrmFile) {
      setStatusMessage(vrmFile ? null : "Sin archivo .vrm cargado");
      return;
    }

    let disposed = false;
    let rafId = 0;
    let currentVrm: VRM | null = null;
    let renderer: THREE.WebGLRenderer | null = null;
    let baseHipsY = 0;
    let extraArmDrop = 0.65;
    let isVrm0 = true;
    const scene = new THREE.Scene();

    const width = Math.max(container.clientWidth, 180);
    const height = Math.max(container.clientHeight, 260);
    const camera = new THREE.PerspectiveCamera(30, width / height, 0.1, 25);
    camera.position.set(0, 0.95, 3.6);

    try {
      renderer = new THREE.WebGLRenderer({
        alpha: true,
        antialias: false,
        powerPreference: "low-power",
        preserveDrawingBuffer: false,
      });
    } catch {
      setStatusMessage("WebGL no disponible");
      return;
    }

    renderer.setPixelRatio(Math.min(window.devicePixelRatio || 1, 1.25));
    renderer.setSize(width, height);
    renderer.setClearColor(0x000000, 0);
    renderer.shadowMap.enabled = false;
    container.innerHTML = "";
    container.appendChild(renderer.domElement);

    const keyLight = new THREE.DirectionalLight(0xffffff, 1.55);
    keyLight.position.set(0.8, 2.0, 2.4);
    scene.add(keyLight);
    scene.add(new THREE.AmbientLight(0xffffff, 1.15));

    const handleResize = () => {
      if (!container || !renderer) return;
      const w = Math.max(container.clientWidth, 120);
      const h = Math.max(container.clientHeight, 160);
      camera.aspect = w / h;
      camera.updateProjectionMatrix();
      renderer.setSize(w, h);
      if (currentVrm) {
        frameCameraFullBody(currentVrm, camera);
      }
    };
    window.addEventListener("resize", handleResize);

    const loader = new GLTFLoader();
    loader.register((parser) => new VRMLoaderPlugin(parser));

    setStatusMessage("Cargando VRM...");

    void loadAvatarAsset(vrmFile)
      .then((arrayBuffer) => {
        if (disposed) return;
        loader.parse(
          arrayBuffer,
          "",
          (gltf) => {
            if (disposed) return;
            const vrm = gltf.userData.vrm as VRM | undefined;
            if (!vrm) {
              setStatusMessage("Archivo .vrm inválido");
              return;
            }
            VRMUtils.removeUnnecessaryVertices(gltf.scene);
            VRMUtils.combineSkeletons(gltf.scene);
            VRMUtils.rotateVRM0(vrm);

            currentVrm = vrm;
            isVrm0 = vrm.meta?.metaVersion === "0";
            vrm.scene.rotation.y =
              (isVrm0 ? Math.PI : 0) + THREE.MathUtils.degToRad(rotDegRef.current);
            scene.add(vrm.scene);
            vrm.scene.updateMatrixWorld(true);
            extraArmDrop = computeExtraArmDrop(vrm);
            const hips = vrm.humanoid?.getNormalizedBoneNode("hips");
            baseHipsY = hips ? hips.position.y : 0;
            frameCameraFullBody(vrm, camera);
            setStatusMessage(null);
          },
          () => {
            if (!disposed) {
              setStatusMessage("No se pudo leer el modelo .vrm");
            }
          },
        );
      })
      .catch(() => {
        if (!disposed) {
          setStatusMessage("Archivo .vrm no encontrado");
        }
      });

    let lastRenderTs = 0;
    let nextBlinkAt = performance.now() + 2400;
    let blinkEndAt = 0;
    let lastGestureKind: IdleGestureKind = "none";
    let gesture: GestureState = {
      kind: "none",
      startedAt: 0,
      durationMs: 0,
      nextAt: performance.now() + 20_000,
    };

    const animate = (now: number) => {
      if (disposed) return;
      rafId = window.requestAnimationFrame(animate);

      // Pausa total (0% GPU) si la ventana está oculta.
      if (document.hidden || !renderer || !currentVrm) {
        return;
      }

      const state = stateRef.current;
      const level = Math.max(0, Math.min(1, audioRef.current));

      // Ciclo autónomo calmado en reposo (desactivado si el modo sentada está fijado).
      if (!sitRef.current && state === "idle" && level < 0.02) {
        if (gesture.kind !== "none" && now > gesture.startedAt + gesture.durationMs) {
          lastGestureKind = gesture.kind;
          gesture.kind = "none";
        } else if (gesture.kind === "none" && now >= gesture.nextAt) {
          gesture = pickNextIdleGesture(now, lastGestureKind);
        }
      } else {
        gesture.kind = "none";
      }

      const targetRotY = (isVrm0 ? Math.PI : 0) + THREE.MathUtils.degToRad(rotDegRef.current);
      const rawRotDelta = targetRotY - currentVrm.scene.rotation.y;
      const shortestRotDelta = Math.atan2(Math.sin(rawRotDelta), Math.cos(rawRotDelta));

      const isActive =
        level > 0.02 ||
        state === "speaking" ||
        state === "listening" ||
        state === "acting" ||
        gesture.kind !== "none" ||
        Math.abs(shortestRotDelta) > 0.004 ||
        Math.abs(inertiaRef.current.vx) > 0.01 ||
        Math.abs(inertiaRef.current.ox) > 0.005;
      const targetFps = springRef.current
        ? isActive
          ? SPRING_ACTIVE_FPS
          : SPRING_IDLE_FPS
        : isActive
          ? ACTIVE_FPS
          : IDLE_FPS;
      const minInterval = 1000 / targetFps;
      const elapsedMs = now - lastRenderTs;
      if (elapsedMs < minInterval) {
        return;
      }
      const dt = Math.min(elapsedMs / 1000, 0.08);
      lastRenderTs = now;

      const t = now / 1000;
      const smooth = dt * 4.8;

      // Parpadeo natural.
      let blinkWeight = 0;
      if (now >= nextBlinkAt) {
        blinkEndAt = now + 140;
        nextBlinkAt = now + 2600 + Math.random() * 3200;
      }
      if (now < blinkEndAt) {
        blinkWeight = 1;
      }

      // Actualizar inercia elástica por arrastre de ventana (mueve el cuerpo y dispara SpringBones).
      const ine = inertiaRef.current;
      ine.vx += (-ine.ox * 28 - ine.vx * 6.5) * dt;
      ine.vy += (-ine.oy * 28 - ine.vy * 6.5) * dt;
      ine.ox = Math.max(-0.18, Math.min(0.18, ine.ox + ine.vx * dt));
      ine.oy = Math.max(-0.12, Math.min(0.12, ine.oy + ine.vy * dt));
      currentVrm.scene.position.x = ine.ox;
      currentVrm.scene.position.y = ine.oy;
      currentVrm.scene.rotation.y += shortestRotDelta * Math.min(1, dt * 12);

      const pose = computeVrmPose({
        t,
        isVrm0,
        extraArmDrop,
        baseHipsY,
        agentState: state,
        audioLevel: level,
        gesture: gesture.kind,
        sitMode: sitRef.current,
        inertiaOx: ine.ox,
      });
      applyVrmPose(currentVrm, pose, smooth, blinkWeight);

      // Actualizar VRM; SpringBones opcionales para ahorrar CPU.
      if (springRef.current) {
        currentVrm.update(dt);
      } else {
        currentVrm.expressionManager?.update();
        currentVrm.humanoid?.update();
      }

      renderer.render(scene, camera);
    };

    rafId = window.requestAnimationFrame(animate);

    return () => {
      disposed = true;
      window.cancelAnimationFrame(rafId);
      window.removeEventListener("resize", handleResize);
      if (currentVrm) {
        scene.remove(currentVrm.scene);
        disposeObject3D(currentVrm.scene);
        currentVrm = null;
      }
      if (renderer) {
        renderer.dispose();
        const gl = renderer.getContext();
        gl.getExtension("WEBGL_lose_context")?.loseContext();
        renderer.domElement.remove();
        renderer = null;
      }
    };
  }, [vrmFile]);

  return (
    <div
      data-testid="vrm-avatar"
      className="relative flex h-full w-full items-center justify-center"
    >
      <div ref={containerRef} className="h-full w-full" />
      {statusMessage && (
        <div className="pointer-events-none absolute inset-x-3 bottom-4 rounded-xl bg-stone-900/75 px-2.5 py-1.5 text-center text-xs font-medium text-stone-100">
          {statusMessage}
        </div>
      )}
    </div>
  );
}
