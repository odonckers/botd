import { A11Y_ACT, CLIP, EV, NO_CLIP, STRIDE } from "./abi.js";
import { semantics } from "./host.js";
import { decodeHalf, drawQuads2d, labels } from "./render.js";
import { openWindow } from "./window.js";

export const LOGICAL_W = 480;
export const LOGICAL_H = 270;
const SCALE = 2;

const SCENE_HOTKEYS = {
  botd: 1,
  Pulse: 2,
  Oxi: 3,
  Heme: 4,
  memd: 5,
  Wire: 6,
};

const HK_ACTION = 10;
const HK_PAUSE = 11;
const HK_RESUME = 12;
const HK_AMBIENT_ON = 13;
const HK_AMBIENT_OFF = 14;
const HK_STEP_ONCE = 15;

let cachedWasmBytes = null;

async function loadWasmBytes() {
  if (cachedWasmBytes) return cachedWasmBytes;
  cachedWasmBytes = (async () => {
    const response = await fetch("/highlands/highlands.wasm.gz");
    if (!response.ok) throw new Error(`highlands.wasm.gz: HTTP ${response.status}`);
    let bytes = await response.arrayBuffer();
    // Decompress when the host serves raw .gz bytes instead of setting Content-Encoding: gzip.
    if (bytes.byteLength >= 2 && new Uint8Array(bytes, 0, 2)[0] === 0x1f) {
      if (typeof DecompressionStream !== "function") {
        throw new Error("DecompressionStream unavailable");
      }
      const stream = new Blob([bytes]).stream().pipeThrough(new DecompressionStream("gzip"));
      bytes = await new Response(stream).arrayBuffer();
    }
    return bytes;
  })().catch((err) => {
    cachedWasmBytes = null;
    throw err;
  });
  return cachedWasmBytes;
}

function linToSrgbByte(c) {
  if (!(c > 0)) return 0;
  if (c >= 1) return 255;
  const s = c < 0.0031308 ? 12.92 * c : 1.055 * c ** (1 / 2.4) - 0.055;
  return Math.min(255, Math.max(0, Math.round(255 * s)));
}

function createInkPainter() {
  const colorCache = new Map();
  function strokeCss(k0, k1) {
    const key = k0 * 4294967296 + k1;
    let css = colorCache.get(key);
    if (css !== undefined) return css;
    const rawA = decodeHalf(k1 >>> 16);
    if (!(rawA > 0) || !Number.isFinite(rawA)) {
      colorCache.set(key, "");
      return "";
    }
    const r = linToSrgbByte(decodeHalf(k0 & 0xffff) / rawA);
    const g = linToSrgbByte(decodeHalf(k0 >>> 16) / rawA);
    const bl = linToSrgbByte(decodeHalf(k1 & 0xffff) / rawA);
    const a = Math.min(1, rawA);
    css = `rgba(${r},${g},${bl},${a})`;
    colorCache.set(key, css);
    return css;
  }

  return function drawInk(ctx, strokes, strokeCount, clips, clipCount, scale) {
    if (!strokes || !(strokeCount > 0)) return;
    const count = Math.min(strokeCount, Math.floor(strokes.byteLength / STRIDE.stroke));
    if (!count) return;
    const dv = new DataView(strokes.buffer, strokes.byteOffset, count * STRIDE.stroke);
    const clipDv = clips && clipCount > 0 ? new DataView(clips.buffer, clips.byteOffset, clipCount * STRIDE.clip) : null;

    ctx.setTransform(scale, 0, 0, scale, 0, 0);
    ctx.globalAlpha = 1;
    ctx.globalCompositeOperation = "source-over";
    ctx.imageSmoothingEnabled = false;

    let activeClip = NO_CLIP;
    let clipOpen = false;
    let batchOpen = false;
    let batchK0 = 0;
    let batchK1 = 0;

    const flushBatch = () => {
      if (!batchOpen) return;
      ctx.fill();
      batchOpen = false;
    };

    const setClip = (clip) => {
      const next = clip !== NO_CLIP && clipDv && clip < clipCount ? clip : NO_CLIP;
      if (next === activeClip) return;
      flushBatch();
      if (clipOpen) {
        ctx.restore();
        clipOpen = false;
      }
      activeClip = next;
      if (next !== NO_CLIP) {
        const cp = next * STRIDE.clip;
        ctx.save();
        ctx.setTransform(scale, 0, 0, scale, 0, 0);
        ctx.beginPath();
        ctx.rect(
          clipDv.getFloat32(cp + CLIP.rect, true),
          clipDv.getFloat32(cp + CLIP.rect + 4, true),
          clipDv.getFloat32(cp + CLIP.rect + 8, true),
          clipDv.getFloat32(cp + CLIP.rect + 12, true),
        );
        ctx.clip();
        clipOpen = true;
      }
    };

    for (let i = 0; i < count; i++) {
      const p = i * STRIDE.stroke;
      const k0 = dv.getUint32(p + 40, true);
      const k1 = dv.getUint32(p + 44, true);
      if (((k1 >>> 16) & 0x7fff) === 0) continue;
      const hw = dv.getFloat32(p + 24, true);
      if (!(hw > 0)) continue;
      const css = strokeCss(k0, k1);
      if (!css) continue;

      const clip = dv.getUint32(p + 48, true);
      setClip(clip);

      const kind = dv.getUint32(p + 60, true);
      const x0 = dv.getFloat32(p, true);
      const y0 = dv.getFloat32(p + 4, true);

      if (kind === 0) {
        const x1 = dv.getFloat32(p + 16, true);
        const y1 = dv.getFloat32(p + 20, true);
        const isHoriz = Math.abs(y1 - y0) <= 0.001;
        const isVert = Math.abs(x1 - x0) <= 0.001;
        if (isHoriz || isVert) {
          const rx = isHoriz ? (x0 < x1 ? x0 : x1) : x0 - hw;
          const ry = isHoriz ? y0 - hw : (y0 < y1 ? y0 : y1);
          const rw = isHoriz ? Math.abs(x1 - x0) : hw * 2;
          const rh = isHoriz ? hw * 2 : Math.abs(y1 - y0);
          if (!(rw > 0 && rh > 0)) continue;
          if (!batchOpen || batchK0 !== k0 || batchK1 !== k1) {
            flushBatch();
            ctx.fillStyle = css;
            ctx.beginPath();
            batchOpen = true;
            batchK0 = k0;
            batchK1 = k1;
          }
          ctx.rect(rx, ry, rw, rh);
        } else {
          flushBatch();
          ctx.strokeStyle = css;
          ctx.lineWidth = hw * 2;
          ctx.lineCap = "butt";
          ctx.beginPath();
          ctx.moveTo(x0, y0);
          ctx.lineTo(x1, y1);
          ctx.stroke();
        }
      } else if (kind === 1) {
        flushBatch();
        const cx = dv.getFloat32(p + 8, true);
        const cy = dv.getFloat32(p + 12, true);
        const x1 = dv.getFloat32(p + 16, true);
        const y1 = dv.getFloat32(p + 20, true);
        ctx.strokeStyle = css;
        ctx.lineWidth = hw * 2;
        ctx.lineCap = "round";
        ctx.beginPath();
        ctx.moveTo(x0, y0);
        ctx.quadraticCurveTo(cx, cy, x1, y1);
        ctx.stroke();
      } else if (kind === 2) {
        flushBatch();
        const a0 = dv.getFloat32(p + 8, true);
        const a1 = dv.getFloat32(p + 12, true);
        const r = dv.getFloat32(p + 16, true);
        if (!(r > 0)) continue;
        ctx.strokeStyle = css;
        ctx.lineWidth = hw * 2;
        ctx.lineCap = "butt";
        ctx.beginPath();
        ctx.arc(x0, y0, r, a0, a1, a1 < a0);
        ctx.stroke();
      }
    }

    flushBatch();
    if (clipOpen) ctx.restore();
  };
}

function grainLayer(seed) {
  const layer = document.createElement("canvas");
  layer.width = LOGICAL_W;
  layer.height = LOGICAL_H;
  const ctx = layer.getContext("2d");
  const image = ctx.createImageData(LOGICAL_W, LOGICAL_H);
  const pixels = image.data;
  for (let i = 0; i < pixels.length; i += 4) {
    seed = (Math.imul(seed, 1664525) + 1013904223) >>> 0;
    const tone = seed >>> 24;
    if (tone < 148) continue;
    const warm = tone > 214;
    pixels[i] = warm ? 255 : 4;
    pixels[i + 1] = warm ? 125 + ((seed >>> 8) & 63) : 3;
    pixels[i + 2] = warm ? 112 + ((seed >>> 16) & 63) : 24;
    pixels[i + 3] = warm ? 6 + (seed & 31) : 16 + (seed & 63);
  }
  ctx.putImageData(image, 0, 0);
  return layer;
}

function get2dContext(canvas) {
  try {
    const linear = canvas.getContext("2d", { colorSpace: "srgb-linear", colorType: "float16" });
    if (linear) return linear;
  } catch {}
  return canvas.getContext("2d");
}

export async function mountHighlands({
  name,
  canvas,
  controls,
  stage,
  viewport,
  ambient = false,
  paused = false,
  reduced = false,
  onStatus,
  onInteract,
  onWink,
}) {
  if (typeof WebAssembly === "undefined") throw new Error("WebAssembly unavailable");
  const ctx = get2dContext(canvas);
  if (!ctx) throw new Error("2D context unavailable");
  const bytes = await loadWasmBytes();
  const app = await openWindow(bytes, LOGICAL_W, LOGICAL_H, reduced || paused);
  const drawInk = createInkPainter();
  const grain = grainLayer(SCENE_HOTKEYS[name]);

  canvas.width = LOGICAL_W * SCALE;
  canvas.height = LOGICAL_H * SCALE;

  let destroyed = false;
  let isVisible = false;
  let isPaused = paused || reduced;
  let isReduced = reduced;
  let raf = 0;
  let timer = 0;
  let lastStatus = "";
  let lastLid = -1;
  let lastWinkStart = performance.now();

  const clearSchedule = () => {
    if (raf) {
      cancelAnimationFrame(raf);
      raf = 0;
    }
    if (timer) {
      clearTimeout(timer);
      timer = 0;
    }
  };

  const targetViewport = viewport ?? stage;

  const syncScale = () => {
    const rect = stage.getBoundingClientRect();
    const vw = rect.width;
    const vh = rect.height;
    if (!(vw > 0 && vh > 0)) return;
    // Full-bleed cover on landscape and ambient banners; keep full width framed on tall portrait screens.
    const portrait = !ambient && vw < vh * 0.95;
    const scale = portrait
      ? Math.max(vw / LOGICAL_W, Math.min(vw / 350, (vh * 0.62) / LOGICAL_H))
      : Math.max(vw / LOGICAL_W, vh / LOGICAL_H);
    const rw = LOGICAL_W * scale;
    const rh = LOGICAL_H * scale;
    const ox = (vw - rw) * 0.5;
    const oy = portrait ? (vh - rh) * 0.44 : (vh - rh) * 0.5;
    if (viewport) {
      viewport.style.width = `${rw}px`;
      viewport.style.height = `${rh}px`;
      viewport.style.transform = `translate3d(${ox}px, ${oy}px, 0)`;
    }
    controls.style.setProperty("--scale", String(scale));
  };
  const resizeObserver = new ResizeObserver(syncScale);
  resizeObserver.observe(stage);
  syncScale();

  const updateWink = (now) => {
    if (!onWink || name !== "botd") return;
    if (isPaused || isReduced || !isVisible || document.hidden) {
      if (lastLid !== 0) {
        lastLid = 0;
        onWink(0);
      }
      return;
    }
    const phaseMs = (now - lastWinkStart) % 8000;
    const distance = Math.abs(phaseMs - 3160);
    const rows = distance >= 120 ? 0 : distance < 60 ? 2 : 1;
    if (rows !== lastLid) {
      lastLid = rows;
      onWink(rows);
    }
  };

  const sync = semantics(controls, null, (type, mods, a, b) => {
    if (type === EV.a11yAction && mods === A11Y_ACT.press) {
      onInteract?.();
    }
    step(type, mods, a, b);
  }, null);

  function step(type = 0, mods = 0, a = 0, b = 0) {
    if (destroyed || app.dead) return null;
    clearSchedule();
    const now = performance.now();
    const frame = app.step(now, type, mods, a, b);
    drawQuads2d(ctx, frame, LOGICAL_W, LOGICAL_H, SCALE);
    drawInk(ctx, frame.strokes, frame.strokeCount, frame.clips, frame.clipCount, SCALE);
    ctx.save();
    ctx.resetTransform();
    ctx.imageSmoothingEnabled = false;
    ctx.drawImage(grain, 0, 0, canvas.width, canvas.height);
    ctx.restore();
    labels(ctx, frame.runs, LOGICAL_W, LOGICAL_H, SCALE, "all", false);
    sync(frame, false);
    syncScale();

    const nextStatus = frame.controls?.[0]?.value || "";
    if (nextStatus && nextStatus !== lastStatus) {
      lastStatus = nextStatus;
      onStatus?.(nextStatus);
    }
    updateWink(now);

    if (!isVisible || document.hidden || isPaused) return frame;

    if (frame.wakeup.kind === "now") {
      raf = requestAnimationFrame(() => {
        raf = 0;
        step();
      });
    } else if (frame.wakeup.kind === "at") {
      const wait = Math.max(0, Math.min(2_147_483_647, frame.wakeup.deadline - performance.now()));
      if (wait <= 20) {
        raf = requestAnimationFrame(() => {
          raf = 0;
          step();
        });
      } else {
        timer = window.setTimeout(() => {
          timer = 0;
          step();
        }, wait);
      }
    }
    return frame;
  }

  const onPointerMove = (e) => {
    if (destroyed || !e.isPrimary || e.pointerType === "touch") return;
    const r = targetViewport.getBoundingClientRect();
    if (!(r.width > 0 && r.height > 0)) return;
    const x = Math.round(((e.clientX - r.left) / r.width) * LOGICAL_W * 16);
    const y = Math.round(((e.clientY - r.top) / r.height) * LOGICAL_H * 16);
    step(EV.move, 0, x, y);
  };
  const onPointerLeave = () => {
    if (!destroyed) step(EV.move, 0, -16, -16);
  };
  const onMouseDownCapture = (e) => {
    e.preventDefault();
    if (controls.contains(document.activeElement)) {
      document.activeElement?.blur?.();
    }
  };

  controls.addEventListener("pointermove", onPointerMove);
  controls.addEventListener("pointerleave", onPointerLeave);
  controls.addEventListener("mousedown", onMouseDownCapture, true);

  // First tick registers Blood hotkeys; then configure scene, mode, and pause state.
  step();
  step(EV.hotkey, 0, ambient ? HK_AMBIENT_ON : HK_AMBIENT_OFF, 0);
  const sceneHotkey = SCENE_HOTKEYS[name] ?? SCENE_HOTKEYS.botd;
  step(EV.hotkey, 0, sceneHotkey, 0);
  step(EV.hotkey, 0, isPaused ? HK_PAUSE : HK_RESUME, 0);

  return {
    setVisible(visible) {
      if (destroyed) return;
      isVisible = visible;
      if (!visible) {
        clearSchedule();
        updateWink(performance.now());
      } else {
        step();
      }
    },
    setPaused(nextPaused, nextReduced = isReduced) {
      if (destroyed) return;
      isPaused = nextPaused;
      isReduced = nextReduced;
      step(EV.hotkey, 0, isPaused ? HK_PAUSE : HK_RESUME, 0);
    },
    triggerAction() {
      if (destroyed) return;
      if (isPaused) {
        step(EV.hotkey, 0, HK_STEP_ONCE, 0);
      } else {
        step(EV.hotkey, 0, HK_ACTION, 0);
      }
    },
    destroy() {
      if (destroyed) return;
      destroyed = true;
      clearSchedule();
      resizeObserver.disconnect();
      controls.removeEventListener("pointermove", onPointerMove);
      controls.removeEventListener("pointerleave", onPointerLeave);
      controls.removeEventListener("mousedown", onMouseDownCapture, true);
      sync.destroy();
      controls.replaceChildren();
      try {
        app.close();
      } catch {}
    },
  };
}
