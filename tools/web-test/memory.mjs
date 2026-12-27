// What a page asks WebGL2 (or WebGPU) to hold, counted from outside the engine
// (issue #287), and a GPU with little memory: `countGpu` is an init script.
//
//   await context.addInitScript(countGpu, { limit: 64 << 20 });
//   // or `{ once: "texture 256x256 0x8058" }`: the first of that name alone
//   await page.evaluate(() => globalThis.__gpu)  // { bytes, peak, denied, .. }
//
// With `limit`, an allocation that would pass it is refused as a driver does:
// the object gets no storage, and WebGL2 says so only to who asks
// (`getError`), WebGPU in an `uncapturederror` event. The canvas's own
// backing store is not counted (the browser's, not the page's).

export function countGpu(options) {
  // (JSON has no Infinity: a script's argument arrives as null.)
  const limit = (options || {}).limit ?? Infinity;
  let once = (options || {}).once;
  const gpu = (globalThis.__gpu = {
    limit,
    bytes: 0,
    peak: 0,
    textures: 0,
    buffers: 0,
    denied: 0,
    // Bytes of every upload into a buffer or a texture's storage, ever.
    uploaded: 0,
    // The biggest things held now, `[what, bytes]`.
    top: () =>
      [...held.values()]
        .sort((a, b) => b.bytes - a.bytes)
        .slice(0, 24)
        .map((h) => [h.what, h.bytes]),
    // The objects refused that the page still has: each is an empty texture or
    // buffer something draws with.
    empty: () => [...empty.values()],
    // What the textures held now were given (WebGL2): a line per texture.
    picture_bytes: () => [...held].filter(([k]) => given.has(k)).reduce((n, [, h]) => n + h.bytes, 0),
    pictures: () => [...held].filter(([k]) => given.has(k)).map(([k, h]) => `${h.what}: ${given.get(k).join(" ")}`).sort(),
  });
  const held = new Map();
  const empty = new Map();
  const given = new Map();
  let next = 1;
  const ids = new WeakMap();
  const id = (o) => ids.get(o) || (ids.set(o, next), next++);
  const free = (o) => {
    const k = o && id(o);
    empty.delete(k);
    given.delete(k);
    const h = held.get(k);
    if (!h) return;
    held.delete(k);
    gpu.bytes -= h.bytes;
    gpu[h.kind] -= h.bytes;
  };
  // May `o` hold `bytes`? Counted when it may.
  const hold = (o, kind, bytes, what) => {
    free(o);
    const chosen = once === what;
    if (chosen) once = undefined;
    if (chosen || gpu.bytes + bytes > gpu.limit) {
      gpu.denied++;
      gpu.last_denied = what;
      empty.set(id(o), what);
      return false;
    }
    held.set(id(o), { kind, bytes, what });
    gpu.bytes += bytes;
    gpu[kind] += bytes;
    gpu.peak = Math.max(gpu.peak, gpu.bytes);
    return true;
  };

  const GL2 = globalThis.WebGL2RenderingContext;
  if (GL2) {
    const p = GL2.prototype;
    // Bytes per texel of the sized formats the engine uses.
    const texel = {
      0x8058: 4, 0x8c43: 4, 0x881a: 8, 0x8cac: 4, 0x8229: 1, 0x822b: 2, 0x822d: 2, 0x822e: 4, 0x8230: 8,
      0x8814: 16, 0x81a5: 2, 0x81a6: 4, 0x88f0: 4, 0x8cad: 8, 0x8236: 4, 0x8c3a: 4,
      // BC1, BC3, BC7 (and their sRGB), ETC2, ASTC 4x4.
      0x83f0: 0.5, 0x83f1: 0.5, 0x83f3: 1, 0x8c4c: 0.5, 0x8c4d: 0.5, 0x8c4f: 1, 0x8e8c: 1, 0x8e8d: 1,
      0x9274: 0.5, 0x9275: 0.5, 0x9278: 1, 0x9279: 1, 0x93b0: 1, 0x93d0: 1,
    };
    const bpp = (f) => {
      if (texel[f] === undefined) console.warn(`gpu count: format 0x${f.toString(16)} counted as 4 bytes`);
      return texel[f] ?? 4;
    };
    const binding = { 0x0de1: 0x8069, 0x806f: 0x806a, 0x8c1a: 0x8c1d, 0x8513: 0x8514, 0x8d41: 0x8ca7 };
    const buffers = {
      0x8892: 0x8894, 0x8893: 0x8895, 0x8a11: 0x8a28, 0x8f36: 0x8f36, 0x8f37: 0x8f37, 0x88eb: 0x88ed, 0x88ec: 0x88ef,
    };
    const errors = new WeakMap();
    const refuse = (gl) => errors.set(gl, true);
    const wrap = (name, f) => {
      const real = p[name];
      p[name] = function (...a) {
        return f.call(this, real, a);
      };
    };
    const levels = (n, w, h, d) => {
      let texels = 0;
      for (let i = 0; i < n; i++) texels += Math.max(1, w >> i) * Math.max(1, h >> i) * d;
      return texels;
    };
    wrap("texStorage2D", function (real, a) {
      const [target, n, format, w, h] = a;
      const faces = target === 0x8513 ? 6 : 1;
      const bytes = levels(n, w, h, faces) * bpp(format);
      const o = this.getParameter(binding[target]);
      if (!hold(o, "textures", bytes, `texture ${w}x${h} 0x${format.toString(16)}`)) return refuse(this);
      return real.apply(this, a);
    });
    wrap("texStorage3D", function (real, a) {
      const [target, n, format, w, h, d] = a;
      const o = this.getParameter(binding[target]);
      const bytes = levels(n, w, h, d) * bpp(format);
      if (!hold(o, "textures", bytes, `texture ${w}x${h}x${d} 0x${format.toString(16)}`)) return refuse(this);
      return real.apply(this, a);
    });
    const rb = function (real, a) {
      const multi = a.length === 5;
      const [samples, format, w, h] = multi ? a.slice(1) : [1, ...a.slice(1)];
      const o = this.getParameter(binding[a[0]]);
      const bytes = w * h * Math.max(1, samples) * bpp(format);
      if (!hold(o, "textures", bytes, `target ${w}x${h}x${samples} 0x${format.toString(16)}`)) return refuse(this);
      return real.apply(this, a);
    };
    wrap("renderbufferStorage", rb);
    wrap("renderbufferStorageMultisample", rb);
    wrap("bufferData", function (real, a) {
      const bytes = typeof a[1] === "number" ? a[1] : a[1] ? a[1].byteLength : 0;
      const o = this.getParameter(buffers[a[0]]);
      if (o && !hold(o, "buffers", bytes, `buffer ${bytes}`)) return refuse(this);
      if (typeof a[1] !== "number") gpu.uploaded += bytes;
      return real.apply(this, a);
    });
    wrap("bufferSubData", function (real, a) {
      gpu.uploaded += a[2] && a[2].byteLength ? (a[4] || a[2].byteLength) : 0;
      return real.apply(this, a);
    });
    // A hash of the texels a texture is given (FNV-1a), and whether as blocks.
    const texels = (blocks, at) =>
      function (real, a) {
        const [data, from = 0, length = 0] = a.slice(at);
        const o = this.getParameter(binding[a[0]]);
        if (o && data && data.buffer) {
          const size = data.BYTES_PER_ELEMENT || 1;
          const bytes = new Uint8Array(data.buffer, data.byteOffset + from * size, length ? length * size : data.byteLength - from * size);
          let h = 0x811c9dc5;
          for (const b of bytes) h = Math.imul(h ^ b, 0x01000193);
          const k = id(o);
          if (!given.has(k)) given.set(k, []);
          given.get(k).push(`${blocks ? "blocks" : "texels"}@${a[1]}:${bytes.length}:${(h >>> 0).toString(16)}`);
        }
        return real.apply(this, a);
      };
    wrap("compressedTexSubImage2D", texels(true, 7));
    wrap("texSubImage2D", texels(false, 8));
    for (const name of ["deleteTexture", "deleteBuffer", "deleteRenderbuffer"]) {
      wrap(name, function (real, a) {
        free(a[0]);
        return real.apply(this, a);
      });
    }
    wrap("getError", function (real, a) {
      gpu.asked = (gpu.asked || 0) + 1;
      if (errors.get(this)) {
        errors.delete(this);
        return 0x0505;
      }
      return real.apply(this, a);
    });
    // A lost context holds nothing.
    addEventListener(
      "webglcontextlost",
      () => {
        for (const h of held.values()) gpu[h.kind] -= h.bytes;
        gpu.bytes = 0;
        held.clear();
        empty.clear();
        given.clear();
      },
      true,
    );
  }

  const Device = globalThis.GPUDevice;
  if (Device) {
    const p = Device.prototype;
    const size = (s) => (Array.isArray(s) ? s : [s.width, s.height ?? 1, s.depthOrArrayLayers ?? 1]);
    const texel = (f) => {
      if (/^bc1/.test(f)) return 0.5;
      if (/^(bc|astc)/.test(f)) return 1;
      const per = /^(r|rg|rgba|bgra|depth)(8|16|24|32)/.exec(f);
      const channels = { r: 1, rg: 2, rgba: 4, bgra: 4, depth: 1 }[per?.[1]] ?? 4;
      return channels * ((per ? Number(per[2]) : 8) / 8);
    };
    const refuse = (device, what) => {
      const error = new GPUOutOfMemoryError(`${what}: refused by the test`);
      // Later, as the browser tells it.
      setTimeout(() => device.dispatchEvent(new GPUUncapturedErrorEvent("uncapturederror", { error, cancelable: true })), 0);
    };
    // An object with nothing behind it: made wrong on purpose, its own
    // validation error kept from the page.
    const invalid = (device, make) => {
      device.pushErrorScope("validation");
      const o = make();
      device.popErrorScope().catch(() => {});
      return o;
    };
    const texture = p.createTexture;
    p.createTexture = function (d) {
      const [w, h = 1, layers = 1] = size(d.size);
      let texels = 0;
      for (let i = 0; i < (d.mipLevelCount || 1); i++) texels += Math.max(1, w >> i) * Math.max(1, h >> i) * layers;
      const bytes = texels * texel(d.format) * (d.sampleCount || 1);
      const what = `${d.label || "texture"} ${w}x${h}`;
      const key = {};
      if (!hold(key, "textures", bytes, what)) {
        refuse(this, what);
        return invalid(this, () => texture.call(this, { ...d, usage: 0 }));
      }
      const t = texture.call(this, d);
      watch(t, key);
      return t;
    };
    const buffer = p.createBuffer;
    p.createBuffer = function (d) {
      const key = {};
      const what = `${d.label || "buffer"} ${d.size}`;
      if (!hold(key, "buffers", d.size, what) && !d.mappedAtCreation) {
        refuse(this, what);
        return invalid(this, () => buffer.call(this, { ...d, usage: 0 }));
      }
      const b = buffer.call(this, d);
      watch(b, key);
      return b;
    };
    // `destroy`, or the last reference gone.
    const gone = new FinalizationRegistry((key) => free(key));
    const keys = new WeakMap();
    const watch = (o, key) => {
      keys.set(o, key);
      gone.register(o, key);
    };
    for (const C of [globalThis.GPUTexture, globalThis.GPUBuffer]) {
      const destroy = C.prototype.destroy;
      C.prototype.destroy = function () {
        free(keys.get(this));
        return destroy.call(this);
      };
    }
  }
}

// --- The page on a GPU without room (issue #287) -------------------------

// The colors on the canvas, coarsely: 1 is an empty one.
async function colors(page) {
  const png = (await page.locator("canvas").screenshot()).toString("base64");
  return page.evaluate(async (png) => {
    const img = new Image();
    img.src = `data:image/png;base64,${png}`;
    await img.decode();
    const c = document.createElement("canvas");
    [c.width, c.height] = [64, 48];
    const g = c.getContext("2d");
    g.drawImage(img, 0, 0, 64, 48);
    const px = new Uint32Array(g.getImageData(0, 0, 64, 48).data.buffer);
    return new Set(px).size;
  }, png);
}

const told = (page) => page.evaluate(() => (globalThis.__trino || {}).loading || {});
const info = (page) => page.evaluate(() => (globalThis.__trino || {}).info || {});
// `n` more frames of the game, or its failure.
async function frames(page, n, timeout = 120000) {
  const from = Number((await info(page)).frames || 0);
  await page.waitForFunction(
    (want) => {
      const t = globalThis.__trino || {};
      return Number((t.info || {}).frames || 0) >= want || (t.loading || {}).phase === "failed";
    },
    from + n,
    { timeout, polling: 50 },
  );
}
const gpu = (page) =>
  page.evaluate(() => {
    const { limit, bytes, peak, textures, buffers, denied, uploaded, asked, last_denied } = globalThis.__gpu;
    return { limit, bytes, peak, textures, buffers, denied, uploaded, asked, last_denied, top: globalThis.__gpu.top(), empty: globalThis.__gpu.empty() };
  });
const vram = (line) => {
  const m = /bytes=(\d+) \(targets (\d+) textures (\d+) meshes (\d+) buffers (\d+)\) peak=(\d+).* canvas=(\d+)x(\d+) fit=([\d.]+)\/([\d.]+)/.exec(line || "");
  if (!m) return null;
  const [bytes, targets, textures, meshes, buffers, peak, w, h, scene, canvas] = m.slice(1).map(Number);
  return { bytes, targets, textures, meshes, buffers, peak, w, h, scene, canvas };
};

/// What goes wrong when the GPU has little memory, or goes away, on the page at
/// `url` (a running game). `out`: numbers for the log. `ceiling`: the most
/// video memory the page may ask for with all the memory in the world.
export async function memoryCheck(browser, url, { webgl2 = true, ceiling = Infinity } = {}) {
  const bad = [];
  const out = {};
  const open = async (limit, log, query = "") => {
    const context = await browser.newContext({ viewport: { width: 1280, height: 720 }, deviceScaleFactor: 1 });
    await context.addInitScript(countGpu, { limit });
    const page = await context.newPage();
    page.on("console", (m) => log && log.push(m.text()));
    await page.goto(query ? url + (url.includes("?") ? "&" : "?") + query : url);
    await page.waitForFunction(
      () => ["ready", "failed"].includes(((globalThis.__trino || {}).loading || {}).phase),
      null,
      { timeout: 120000, polling: 50 },
    );
    return page;
  };

  // 1) Room for everything: the peak.
  const log = [];
  let page = await open(Infinity, log);
  await frames(page, 45);
  const full = await gpu(page);
  const said = vram((await info(page)).vram);
  out.peak = full.peak;
  out.textures = full.textures;
  out.buffers = full.buffers;
  out.held = full.bytes;
  out.top = full.top;
  if ((await colors(page)) < 8) bad.push("the picture is empty with room for everything");
  // (On WebGPU a dropped object counts here until the page's garbage collector
  // runs: the engine's own peak does not.)
  out.said = said?.peak;
  const most = webgl2 ? full.peak : (said?.peak ?? Infinity);
  if (most > ceiling) {
    bad.push(`a peak of ${most} bytes of video memory, over the ceiling of ${ceiling}: ${JSON.stringify(full.top)}`);
  }
  if (!said) bad.push(`no TRINO_VRAM in __trino.info.vram (${(await info(page)).vram})`);
  // The engine's own count against the one made outside it.
  else if (webgl2 && Math.abs(said.targets + said.textures - full.textures) > full.textures * 0.05 + (1 << 20)) {
    bad.push(`the engine says ${said.targets + said.textures} bytes of textures, the page holds ${full.textures}`);
  }

  // 2) The window grows and the GPU has no room for it: a smaller picture.
  await page.evaluate(() => {
    globalThis.__gpu.limit = globalThis.__gpu.bytes + (4 << 20);
    globalThis.__gpu.denied = 0;
  });
  await page.setViewportSize({ width: 1920, height: 1200 });
  await frames(page, 45);
  let g = await gpu(page);
  let v = vram((await info(page)).vram);
  let t = await told(page);
  out.grown = { denied: g.denied, fit: v && [v.scene, v.canvas], canvas: v && [v.w, v.h], phase: t.phase };
  if (!g.denied) bad.push("a bigger window was not refused: the check proves nothing");
  if (t.phase === "failed") bad.push(`a bigger window without room stopped the game: ${t.error}`);
  else if (!v || v.scene * v.canvas >= 1) bad.push(`a refused window kept its size (${(await info(page)).vram})`);
  else if ((await colors(page)) < 8) bad.push("a refused window is an empty canvas");
  // (WebGPU: an object goes with the page's garbage collector.)
  else if (webgl2 && g.empty.length) bad.push(`a refused window: still empty: ${g.empty}`);

  // The window changes once more and there is no room for anything: the frame
  // that is refused its targets runs on, down to the smallest, and the page is
  // told. It never draws with targets that are gone.
  await page.evaluate(() => {
    globalThis.__gpu.limit = 0;
    globalThis.__gpu.denied = 0;
  });
  await page.setViewportSize({ width: 1024, height: 640 });
  await page
    .waitForFunction(() => globalThis.__trino.loading.phase === "failed", null, { timeout: 30000 })
    .catch(() => bad.push("a window without any room: the page was told nothing"));
  [g, t] = [await gpu(page), await told(page)];
  out.no_room = { denied: g.denied, phase: t.phase, cause: t.cause };
  if (t.phase === "failed" && t.cause !== "memory") bad.push(`a window without any room: the page was told "${t.error}" with cause ${t.cause}`);
  if (log.some((l) => /panicked/.test(l))) bad.push(`a window without room: ${log.find((l) => /panicked/.test(l))}`);
  await page.context().close();

  // 3) Little memory from the start: smaller targets, or the message.
  for (const [what, share] of [["little", 0.8], ["nearly none", 0.02]]) {
    const lines = [];
    page = await open(Math.round(full.peak * share), lines);
    await frames(page, 45);
    [g, v, t] = [await gpu(page), vram((await info(page)).vram), await told(page)];
    out[what] = { limit: g.limit, denied: g.denied, fit: v && [v.scene, v.canvas], phase: t.phase, cause: t.cause };
    if (!g.denied) bad.push(`${what} memory: nothing was refused: the check proves nothing`);
    if (t.phase === "failed") {
      if (t.cause !== "memory") bad.push(`${what} memory: the page was told "${t.error}" with cause ${t.cause}`);
    } else if (share < 0.1) bad.push(`${what} memory: the page was told nothing`);
    else if (!v || v.scene * v.canvas >= 1) bad.push(`${what} memory: the targets kept their size`);
    else if ((await colors(page)) < 8) bad.push(`${what} memory: an empty canvas and no message`);
    // (WebGPU: an object goes with the page's garbage collector.)
    else if (webgl2 && g.empty.length) bad.push(`${what} memory: still empty: ${g.empty}`);
    if (lines.some((l) => /panicked/.test(l))) bad.push(`${what} memory: ${lines.find((l) => /panicked/.test(l))}`);
    await page.context().close();
  }

  if (!webgl2) return { bad, out };

  // 4) The browser takes the context away and gives it back.
  const lines = [];
  page = await open(Infinity, lines);
  await frames(page, 30);
  const before = await colors(page);
  await page.evaluate(() => {
    const gl = document.querySelector("canvas").getContext("webgl2");
    globalThis.__lose = gl.getExtension("WEBGL_lose_context");
    globalThis.__lose.loseContext();
  });
  await page
    .waitForFunction(() => globalThis.__trino.info.context === "lost", null, { timeout: 15000 })
    .catch(() => bad.push(`a lost context: the page was told nothing (${lines.slice(-4).join(" | ")})`));
  await page.evaluate(() => globalThis.__lose.restoreContext());
  await page
    .waitForFunction(() => globalThis.__trino.info.context === "restored", null, { timeout: 60000 })
    .catch(() => bad.push(`a restored context: the game did not come back (${lines.slice(-4).join(" | ")})`));
  await frames(page, 45);
  t = await told(page);
  const after = await colors(page);
  out.restored = { phase: t.phase, colors: [before, after] };
  if (t.phase === "failed") bad.push(`a restored context: ${t.error}`);
  else if (after < before / 3) bad.push(`a restored context: ${after} colors on the canvas, ${before} before`);
  // Taken away and given back between two animation frames, twice: no frame
  // ever sees `isContextLost()`, and the engine must know all the same. The
  // second time the GPU has less room than the assets need beside full targets.
  // The page fetched the pack itself: nobody but the host has its bytes.
  await page.context().close();
  page = await open(Infinity, lines, "pack=bytes");
  await frames(page, 30);
  const { textures } = vram((await info(page)).vram);
  const blink = (share) =>
    page.evaluate(async (share) => {
      const raf = window.requestAnimationFrame;
      const held = [];
      window.requestAnimationFrame = (f) => held.push(f);
      while (!held.length) await new Promise((r) => setTimeout(r, 5));
      const canvas = document.querySelector("canvas");
      const gl = canvas.getContext("webgl2");
      const heard = (what) => new Promise((r) => canvas.addEventListener(what, () => setTimeout(r, 0), { once: true }));
      const ext = gl.getExtension("WEBGL_lose_context");
      const { bytes } = globalThis.__gpu;
      const lost = heard("webglcontextlost");
      ext.loseContext();
      await lost;
      const back = heard("webglcontextrestored");
      ext.restoreContext();
      await back;
      globalThis.__gpu.limit = share ? Math.round(bytes * share) : Infinity;
      globalThis.__gpu.denied = 0;
      globalThis.__trino.info.context = "";
      const unseen = !gl.isContextLost();
      window.requestAnimationFrame = raf;
      held.forEach((f) => raf.call(window, f));
      return unseen;
    }, share);
  for (const share of [0, 0.3]) {
    const what = share ? "a loss no frame saw, little memory" : "a loss no frame saw";
    if (!(await blink(share))) bad.push(`${what}: the context was still lost: the check proves nothing`);
    await page
      .waitForFunction(() => globalThis.__trino.info.context === "restored", null, { timeout: 60000 })
      .catch(() => bad.push(`${what}: the game did not come back (${lines.slice(-4).join(" | ")})`));
    await frames(page, 45);
    [g, v, t] = [await gpu(page), vram((await info(page)).vram), await told(page)];
    const now = await colors(page);
    out[what] = { phase: t.phase, colors: now, denied: g.denied, fit: v && [v.scene, v.canvas], textures: v && [textures, v.textures], empty: g.empty };
    if (t.phase === "failed") bad.push(`${what}: ${t.error}`);
    else if (now < before / 3) bad.push(`${what}: ${now} colors on the canvas, ${before} before`);
    if (v && v.textures < textures) bad.push(`${what}: ${v.textures} bytes of textures, ${textures} before`);
    if (share && !g.denied) bad.push(`${what}: nothing was refused: the check proves nothing`);
    if (g.empty.length) bad.push(`${what}: still empty: ${g.empty}`);
  }
  // Taken for good: said as what it is.
  await page.evaluate(() => {
    const gl = document.querySelector("canvas").getContext("webgl2");
    gl.getExtension("WEBGL_lose_context").loseContext();
  });
  await page
    .waitForFunction(() => globalThis.__trino.loading.phase === "failed", null, { timeout: 30000 })
    .catch(() => bad.push("a context lost for good: the page was told nothing"));
  t = await told(page);
  out.lost = { phase: t.phase, cause: t.cause, error: t.error };
  if (t.cause !== "context-lost" || !/^context lost/.test(t.error || "")) {
    bad.push(`a context lost for good told the page "${t.error}" (cause ${t.cause})`);
  }
  if (lines.some((l) => /panicked/.test(l))) bad.push(`a lost context: ${lines.find((l) => /panicked/.test(l))}`);
  await page.context().close();
  return { bad, out };
}

/// A context lost with an asset group up (issue #309): every texture of the
/// pack and of the group's bundle comes back with the texels it had, as blocks
/// where the browser samples them and as RGBA8 where it doesn't, and none
/// comes back twice. `init`: a script for the page, before its own.
export async function textureLossCheck(browser, url, init) {
  const bad = [];
  const context = await browser.newContext({ viewport: { width: 640, height: 480 }, deviceScaleFactor: 1 });
  await context.addInitScript(countGpu, {});
  if (init) await context.addInitScript(init);
  const page = await context.newPage();
  const lines = [];
  page.on("console", (m) => lines.push(m.text()));
  const pictures = () => page.evaluate(() => globalThis.__gpu.pictures());
  const until = (key, value) =>
    page
      .waitForFunction(([key, value]) => ((globalThis.__trino || {}).info || {})[key] === value, [key, value], { timeout: 60000, polling: 50 })
      .then(() => true, () => (bad.push(`${key} was never "${value}" (${lines.slice(-4).join(" | ")})`), false));
  await page.goto(url);
  await page.waitForFunction(() => Number(((globalThis.__trino || {}).info || {}).frames || 0) > 5, null, { timeout: 120000, polling: 50 });
  const alone = await pictures();
  await page.goto(`${url}&groups=selftest_level`);
  const out = {};
  if (await until("groups", "ready")) {
    await frames(page, 10);
    const before = await pictures();
    const target = (await info(page)).texture_target;
    const bytes = await page.evaluate(() => globalThis.__gpu.picture_bytes());
    const blocks = before.filter((p) => p.includes("blocks@")).length;
    out.texture_loss = { target, textures: before.length, blocks, of_the_group: before.length - alone.length, bytes };
    if (before.length <= alone.length) bad.push("the group brought no texture: the check proves nothing");
    if ((target === "RGBA8") !== (blocks === 0)) bad.push(`${blocks} textures of blocks on a page whose target is ${target}`);
    await page.evaluate(() => {
      const canvas = document.querySelector("canvas");
      const ext = canvas.getContext("webgl2").getExtension("WEBGL_lose_context");
      canvas.addEventListener("webglcontextlost", () => setTimeout(() => ext.restoreContext(), 0), { once: true });
      ext.loseContext();
    });
    if (await until("context", "restored")) {
      await frames(page, 10);
      const after = await pictures();
      const left = [...after];
      const gone = before.filter((p) => {
        const at = left.indexOf(p);
        if (at >= 0) left.splice(at, 1);
        return at < 0;
      });
      out.texture_loss.back = before.length - gone.length;
      out.texture_loss.more = left.length;
      if (gone.length) bad.push(`${gone.length} of ${before.length} textures did not come back as they were: ${gone.slice(0, 3)}`);
      if (left.length) bad.push(`${left.length} textures after the context came back that were not there before: ${left.slice(0, 3)}`);
    }
  }
  if (lines.some((l) => /panicked/.test(l))) bad.push(lines.find((l) => /panicked/.test(l)));
  await context.close();
  return { bad, out };
}

/// Packs a page loads in other ways than one by its address (WebGL2).
export async function packsCheck(browser, url) {
  const bad = [];
  const out = {};
  const lines = [];
  const open = async (query, options) => {
    const context = await browser.newContext({ viewport: { width: 640, height: 480 }, deviceScaleFactor: 1 });
    await context.addInitScript(countGpu, options);
    const page = await context.newPage();
    page.on("console", (m) => lines.push(m.text()));
    await page.goto(`${url}&${query}`);
    await page.waitForFunction(() => ["ready", "failed"].includes(((globalThis.__trino || {}).loading || {}).phase), null, { timeout: 120000, polling: 50 });
    await frames(page, 10);
    return page;
  };
  const pictures = (page) => page.evaluate(() => globalThis.__gpu.pictures());

  // A texture of a pack that came as bytes is refused, and the next pack's load
  // is the first to hear of it: what was refused goes up again, whose it was.
  let page = await open("pack=bytes", {});
  const area = (p) => Number(/ (\d+)x/.exec(p)[1]) * Number(/x(\d+)/.exec(p.slice(8))[1]);
  const alone = (await pictures(page)).filter((p) => p.startsWith("texture "));
  const big = alone.reduce((a, b) => (area(b) > area(a) ? b : a));
  await page.context().close();
  page = await open("pack=two", { once: big.split(":")[0] });
  let [g, t, now] = [await gpu(page), await told(page), await pictures(page)];
  const gone = alone.filter((p) => !now.includes(p));
  out.two_packs = { refused: big.split(":")[0], denied: g.denied, phase: t.phase, textures: [alone.length, now.length], gone: gone.length, empty: g.empty };
  if (g.denied !== 1) bad.push(`two packs: ${g.denied} allocations refused, not 1: the check proves nothing`);
  if (now.length <= alone.length) bad.push("two packs: the second brought no texture: the check proves nothing");
  if (t.phase !== "ready") bad.push(`two packs: ${t.phase}: ${t.error}`);
  if (g.empty.length) bad.push(`two packs: still empty: ${g.empty}`);
  if (gone.length) bad.push(`two packs: ${gone.length} textures of the first are not there: ${gone.slice(0, 3)}`);
  await page.context().close();

  // An address without a pack, and then the right one: a lost context reads
  // again only what had loaded.
  page = await open("pack=again", {});
  const before = await colors(page);
  await page.evaluate(() => {
    const canvas = document.querySelector("canvas");
    const ext = canvas.getContext("webgl2").getExtension("WEBGL_lose_context");
    canvas.addEventListener("webglcontextlost", () => setTimeout(() => ext.restoreContext(), 0), { once: true });
    ext.loseContext();
  });
  await page
    .waitForFunction(() => globalThis.__trino.info.context === "restored" || globalThis.__trino.loading.phase === "failed", null, { timeout: 60000, polling: 50 })
    .catch(() => bad.push("a second address: the game did not come back"));
  await frames(page, 10);
  t = await told(page);
  const after = await colors(page);
  out.second_address = { phase: t.phase, colors: [before, after] };
  if (t.phase !== "ready") bad.push(`a second address, after a lost context: ${t.phase}: ${t.error}`);
  else if (after < before / 3) bad.push(`a second address, after a lost context: ${after} colors, ${before} before`);
  if (lines.some((l) => /panicked/.test(l))) bad.push(lines.find((l) => /panicked/.test(l)));
  await page.context().close();
  return { bad, out };
}

/// The page lets go of its copy of the meshes the GPU holds (`?release_meshes`)
/// and the game goes on.
export async function releaseCheck(browser, url) {
  const bad = [];
  const context = await browser.newContext({ viewport: { width: 640, height: 480 }, deviceScaleFactor: 1 });
  const page = await context.newPage();
  const lines = [];
  page.on("console", (m) => lines.push(m.text()));
  await page.goto(`${url}&release_meshes=1`);
  const ram = async () => Number((/ram=\(meshes (\d+)/.exec((await info(page)).vram || "") || [])[1]);
  // The most it said (the first line comes before the models do), then less.
  await page
    .waitForFunction(
      () => {
        const now = Number((/ram=\(meshes (\d+)/.exec(((globalThis.__trino || {}).info || {}).vram || "") || [])[1] || 0);
        globalThis.__most = Math.max(globalThis.__most || 0, now);
        return now < globalThis.__most;
      },
      null,
      { timeout: 180000, polling: 50 },
    )
    .catch(() => bad.push("the page kept its copy of every mesh"));
  const before = await page.evaluate(() => globalThis.__most);
  await frames(page, 30);
  const after = await ram();
  if ((await colors(page)) < 8) bad.push("an empty picture without the copies");
  if (lines.some((l) => /panicked/.test(l))) bad.push(lines.find((l) => /panicked/.test(l)));
  await context.close();
  return { bad, out: { mesh_copies: [before, after] } };
}

// node memory.mjs <page url> [webgl2|webgpu] [chromium|firefox]: this check alone.
if (process.argv[1] && import.meta.url.endsWith(process.argv[1].split("/").pop()) && process.argv[2]) {
  const playwright = await import("playwright");
  const [url, backend = "webgl2", name = "chromium"] = process.argv.slice(2);
  const browser = await playwright[name].launch({
    firefoxUserPrefs: name === "firefox" ? { "webgl.force-enabled": true } : undefined,
    // (`run.mjs` says why each: without them Chromium drops the device.)
    ...(backend === "webgpu"
      ? {
          channel: "chromium",
          args: [
            "--enable-unsafe-webgpu",
            "--enable-features=Vulkan",
            "--use-angle=swiftshader",
            "--use-vulkan=swiftshader",
            "--use-webgpu-adapter=swiftshader",
          ],
        }
      : {}),
    ...(name === "firefox" && process.env.TRINO_WEB_FIREFOX
      ? { channel: "moz-firefox", executablePath: process.env.TRINO_WEB_FIREFOX }
      : {}),
  });
  const address = `${url}${url.includes("?") ? "&" : "?"}backend=${backend}`;
  const r = await memoryCheck(browser, address, { webgl2: backend === "webgl2" });
  const more = [await releaseCheck(browser, address)];
  if (backend === "webgl2") more.push(await textureLossCheck(browser, address), await packsCheck(browser, address));
  for (const m of more) {
    r.bad.push(...m.bad);
    Object.assign(r.out, m.out);
  }
  await browser.close();
  console.log(JSON.stringify(r, null, 1));
  process.exit(r.bad.length ? 1 : 0);
}
