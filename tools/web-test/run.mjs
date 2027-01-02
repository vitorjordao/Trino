// The Web target's browser harness (`cargo xtask test web`, issue #47).
//
// One process, every engine: for each browser it opens the build xtask
// serves, runs the self-test page (`?selftest`) and waits for its verdict
// in `globalThis.__trino` (written by trino-platform-web's glue.js), then
// checks what only a browser can show: a save in localStorage survives a
// reload, a click unlocks audio, keys and the mouse reach the game, a lost
// focus is told and a game in a frame gets it back, several
// fingers do at once (issue #199, Chromium and WebKit), and `open_url`
// (issue #200) opens exactly one tab, on a click and not before. The
// self-test's `audio codecs` step needs the audio context running: the
// harness clicks the page once it is up, as a player's first click would
// (Chromium still runs with a gesture required).
//
//   node run.mjs --url http://127.0.0.1:PORT/ --out target/web-test \
//       [--browsers chromium,firefox,webkit] [--headed]
//
// Writes <out>/results.json, <out>/<run>/console.log and the golden frames
// <out>/<run>/<name>.png; xtask compares those with tests/golden/web/.
// Exit code 1 when a run fails.

import { chromium, firefox, webkit } from "playwright";
import fs from "node:fs";
import http from "node:http";
import path from "node:path";
import zlib from "node:zlib";
import { memoryCheck, packsCheck, releaseCheck, textureLossCheck } from "./memory.mjs";

const args = process.argv.slice(2);
const opt = (name, dflt) => {
  const i = args.indexOf(name);
  return i >= 0 ? args[i + 1] : dflt;
};
const base = opt("--url", "http://127.0.0.1:8080/");
const out = opt("--out", "target/web-test");
const browsers = opt("--browsers", "chromium,firefox,webkit").split(",");
const headed = args.includes("--headed");
// --smoke: a project without the engine's self-test (`?frames=N` runs its
// game and stops): no save or golden checks, the rest the same.
const smoke = args.includes("--smoke");
// --own-page: the project has its own page (`[web] template`): nothing of the
// engine's developer page may show in it.
const own_page = args.includes("--own-page");
// --page "?game=castle64&replay=x.trec": open that page instead of the
// self-test, wait for its verdict (`__trino.done`), save the console and,
// with --shot <png>, the canvas (`cargo xtask replay run --platform web`,
// issue #67). The game keeps drawing its last frame after the verdict.
const page_query = opt("--page", null);
const shot = opt("--shot", null);
const timeoutMs = Number(process.env.TRINO_WEB_TIMEOUT || 900) * 1000;

// How long each of the self-test's steps took, from its `TRINO_STEP:` lines:
// a step lasts until the line of another. A line that starts with the step's
// own name (`save recovery 2/7`, `ribbon hash=..`) is still that step.
function stepTimes() {
  const total = new Map();
  let now = null;
  const close = () => {
    if (now) total.set(now.name, (total.get(now.name) || 0) + Date.now() - now.at);
    now = null;
  };
  return {
    mark(text) {
      const line = /TRINO_STEP:([^\n]*?)(?: color:#.*)?$/.exec(text);
      const name = line && line[1].trim();
      if (!name || (now && `${name} `.startsWith(`${now.name} `))) return;
      close();
      now = { name, at: Date.now() };
    },
    // In seconds, the slowest first.
    seconds() {
      close();
      const all = [...total].sort((a, b) => b[1] - a[1]);
      return Object.fromEntries(all.map(([name, ms]) => [name, Math.round(ms / 100) / 10]));
    },
  };
}

// Keep the value `__trino.info[key]` has and every one it takes from now on
// (the page writes it only when it changes). Calling again starts over.
const watch = (page, key) =>
  page.evaluate((key) => {
    const info = globalThis.__trino.info;
    globalThis.__history ||= {};
    if (globalThis.__history[key]) {
      globalThis.__history[key].splice(0, Infinity, info[key]);
      return;
    }
    const log = (globalThis.__history[key] = [info[key]]);
    let value = info[key];
    Object.defineProperty(info, key, {
      configurable: true,
      enumerable: true,
      get: () => value,
      set: (v) => {
        value = v;
        log.push(v);
      },
    });
  }, key);
const history = (page, key) => page.evaluate((key) => globalThis.__history[key], key);
// The first value since `watch` that matches, "" after 15 s without one.
const until = async (page, key, pattern) => {
  try {
    const found = await page.waitForFunction(
      ([key, pattern]) => globalThis.__history[key].find((l) => new RegExp(pattern).test(l)) || null,
      [key, pattern.source],
      { timeout: 15000, polling: 50 },
    );
    return await found.jsonValue();
  } catch {
    return "";
  }
};

// A WebGL2 browser without one compressed texture format.
const hideBlocks = () => {
  const gl = WebGL2RenderingContext.prototype;
  const { getExtension, getSupportedExtensions } = gl;
  const blocks = /compress/i;
  gl.getSupportedExtensions = function () {
    return getSupportedExtensions.call(this).filter((name) => !blocks.test(name));
  };
  gl.getExtension = function (name) {
    return blocks.test(name) ? null : getExtension.call(this, name);
  };
};
// What the pack's load said of its textures: every KTX2 file up, as RGBA8.
// Returns what went wrong.
function noblocksBad(log) {
  const line = log.find((l) => l.includes("TRINO_ASSETS:")) || "";
  const told = Object.fromEntries([...line.matchAll(/(\w+)=(\w+)/g)].map((m) => [m[1], m[2]]));
  // A small project may have no KTX2 file at all.
  const some = smoke || told.ktx2 > 0;
  const good = some && told.target === "RGBA8" && told.ktx2_rgba8 === told.ktx2 && told.ktx2_gpu === "0";
  return good ? [] : [`no compressed format, but the load said "${line}"`];
}

// Events in one task, so no frame runs between them.
const blurAndFocus = () => {
  window.dispatchEvent(new Event("blur"));
  window.dispatchEvent(new Event("focus"));
};
const hideAndShow = () => {
  for (const state of ["hidden", "visible"]) {
    Object.defineProperty(document, "visibilityState", { configurable: true, get: () => state });
    document.dispatchEvent(new Event("visibilitychange", { bubbles: true }));
  }
  delete document.visibilityState;
};

// What the page is told while it loads (`trino-loading`, issue #201), and
// whether its `#loading` element, if it has one, shows meanwhile (`visible` is
// null without one).
const recordLoading = () => {
  const log = (globalThis.__loading = []);
  window.addEventListener("trino-loading", (e) => {
    const el = document.getElementById("loading");
    log.push({ ...e.detail, visible: el && el.getClientRects().length > 0 });
  });
};
// Bytes that only grow, a last one that is all of them, then ready. Returns
// what went wrong.
function loadingBad(log) {
  const bad = [];
  const down = log.filter((l) => l.phase === "download");
  const last = down[down.length - 1];
  if (!last) return ["the page was told of no download"];
  if (down.some((l, i) => i && l.loaded < down[i - 1].loaded)) bad.push("the bytes went back");
  if (down.some((l) => l.total !== null && l.loaded > l.total)) bad.push("more bytes than the total");
  if (!last.loaded || last.loaded !== last.total) bad.push(`it ended at ${last.loaded} of ${last.total} bytes`);
  const after = log.slice(log.indexOf(last) + 1).map((l) => l.phase).join(",");
  if (after !== "prepare,ready") bad.push(`after the download came "${after}"`);
  if (down.some((l) => l.visible === false)) bad.push("#loading was not on the page during the download");
  return bad;
}
// The project's own page (`--own-page`): no developer toolbar or log, a
// compressed pack, and a pack that isn't there. What the page was told is read
// from `__trino.loading`: how it shows it is its own. A page that kept the
// starter's `#loading`, `#failed` or `#rotate` is held to what they do there.
// Returns what went wrong.
async function ownPageCheck(browser, url) {
  const bad = [];
  const context = await browser.newContext({ viewport: { width: 800, height: 600 } });
  await context.addInitScript(recordLoading);
  const page = await context.newPage();
  // The same build behind a server that compresses the pack, as hosts do (the
  // length it gives is then the compressed one), or has lost it.
  let lost = false;
  const host = http.createServer(async (request, response) => {
    const pack = request.url.endsWith("/trino.pak");
    if (pack && lost) return response.writeHead(404).end();
    const answer = await fetch(new URL(request.url, url));
    let body = Buffer.from(await answer.arrayBuffer());
    const headers = { "content-type": answer.headers.get("content-type") };
    if (pack) {
      body = zlib.gzipSync(body);
      headers["content-encoding"] = "gzip";
    }
    response.writeHead(answer.status, { ...headers, "content-length": body.length }).end(body);
  });
  await new Promise((listening) => host.listen(0, "127.0.0.1", listening));
  const address = `http://127.0.0.1:${host.address().port}/${new URL(url).search}`;
  const phase = (want) =>
    page.waitForFunction((want) => globalThis.__loading.some((l) => l.phase === want), want, { timeout: 60000 });
  await page.goto(address);
  await phase("ready");
  bad.push(...loadingBad(await page.evaluate(() => globalThis.__loading)).map((b) => `a compressed pack: ${b}`));
  const told = () => page.evaluate(() => globalThis.__trino.loading);
  if ((await told()).phase !== "ready") bad.push(`__trino.loading is ${JSON.stringify(await told())} on a running game`);
  const shown = await page.evaluate(() => {
    const visible = (el) => el && el.getClientRects().length > 0;
    return ["toolbar", "btn-lock", "btn-full", "trino-log", "loading"].filter((id) => visible(document.getElementById(id)));
  });
  if (shown.length) bad.push(`#${shown.join(", #")} on the running game's page`);
  lost = true;
  await page.goto(address);
  await phase("failed");
  const { phase: last, error } = await told();
  if (last !== "failed" || !/HTTP 404/.test(error || "")) bad.push(`a missing pack told the page "${last}: ${error}"`);
  const message = () =>
    page.evaluate(() => {
      const el = document.getElementById("failed");
      return el && (el.getClientRects().length > 0 ? el.innerText : "");
    });
  const start = await message();
  if (start === "") bad.push("#failed is not on the page after a missing pack");
  lost = false;
  bad.push(...(await uprightCheck(page, address, phase)));
  // A failure of a running game, as the engine tells it.
  if (start && (await page.evaluate(() => !!document.querySelector("#failed [data-text=failed]")))) {
    await page.evaluate((error) => {
      const detail = { phase: "failed", loaded: 1, total: 1, error };
      window.dispatchEvent(new CustomEvent("trino-loading", { detail }));
    }, error);
    const crash = await message();
    if (!crash || crash === start) bad.push(`a crash of the running game shows "${crash}"`);
  }
  host.closeAllConnections();
  host.close();
  await context.close();
  return bad;
}

// A phone held upright while the game loads: the game under the starter's
// `#rotate` message reads no focus, also after a trip to another tab, and has
// it back once turned. Leaves the page on a running game.
async function uprightCheck(page, address, phase) {
  const bad = [];
  // This machine's pointer is a mouse: only the shape of the window counts.
  await page.addInitScript(() => {
    const real = globalThis.matchMedia.bind(globalThis);
    globalThis.matchMedia = (query) => real(query.replace(/ and \(pointer: coarse\)/, ""));
  });
  await page.setViewportSize({ width: 400, height: 800 });
  await page.goto(address);
  await phase("ready");
  const reads = async (pattern, what) => {
    try {
      await page.waitForFunction((p) => new RegExp(p).test(globalThis.__trino.info.input || ""), pattern.source, {
        timeout: 15000,
        polling: 50,
      });
      // It stays so.
      await page.waitForTimeout(300);
      const input = await page.evaluate(() => globalThis.__trino.info.input);
      if (!pattern.test(input)) bad.push(`${what}: then "${input}"`);
    } catch {
      bad.push(`${what}: "${await page.evaluate(() => globalThis.__trino.info.input)}"`);
    }
  };
  const prompt = await page.evaluate(() => {
    const el = document.getElementById("rotate");
    return !!el && el.getClientRects().length > 0;
  });
  if (prompt) {
    await reads(/ unfocused$/, "loaded upright, the game plays behind #rotate");
    await page.evaluate(hideAndShow);
    await reads(/ unfocused$/, "back on the tab upright, the game plays behind #rotate");
    await page.evaluate(() => window.dispatchEvent(new Event("focus")));
    await reads(/ unfocused$/, "a focus while upright, the game plays behind #rotate");
  }
  await page.setViewportSize({ width: 800, height: 400 });
  await reads(/pointer=[^ ]*$/, "turned sideways, the game has no focus");
  return bad;
}

// A game embedded in another site's page, touched with a finger (issue
// #199): the frame starts without the keyboard, and the game must read it
// back, or a game that pauses on a lost focus never resumes. The mouse too:
// Firefox gives a frame the focus back on the document alone. Returns what
// went wrong.
async function frameCheck(browser, url, fingers) {
  const bad = [];
  const context = await browser.newContext({ viewport: { width: 800, height: 600 }, hasTouch: true });
  // A real server for the outer page, under the other loopback name: another
  // site, and Chromium's local network checks block a frame of this machine
  // inside a page that `context.route` made up.
  const site = http.createServer((_, response) => {
    response.writeHead(200, { "content-type": "text/html" });
    response.end(
      `<!doctype html><body style="margin:0"><input id="out" style="display:block;height:30px">` +
        `<iframe src="${url}" style="width:640px;height:480px;border:0"></iframe>`,
    );
  });
  await new Promise((listening) => site.listen(0, "127.0.0.1", listening));
  const name = new URL(url).hostname === "localhost" ? "127.0.0.1" : "localhost";
  const page = await context.newPage();
  await page.goto(`http://${name}:${site.address().port}/`);
  await page.locator("iframe").waitFor();
  const frame = await (await page.locator("iframe").elementHandle()).contentFrame();
  await frame.waitForFunction(() => globalThis.__trino && globalThis.__trino.info.frames > 5, null, {
    timeout: 120000,
  });
  await watch(frame, "input");
  const reads = async (pattern, what) => {
    if (!(await until(frame, "input", pattern))) bad.push(what);
  };
  const box = await page.locator("iframe").boundingBox();
  const presses = [
    ["a finger", () => page.touchscreen.tap(box.x + 200, box.y + 150)],
    ["the mouse", () => page.mouse.click(box.x + 200, box.y + 150)],
  ];
  if (!fingers) presses.shift();
  for (const [how, press] of presses) {
    await watch(frame, "input");
    await page.click("#out");
    await reads(/ unfocused$/, `the frame kept the focus before ${how}`);
    // Let the loss be told before looking for the focus again.
    await page.waitForTimeout(200);
    await watch(frame, "input");
    await press();
    await reads(/pointer=[0-9,a-z]+( cancelled)?$/, `${how} did not give the game in a frame the focus`);
  }
  await context.close();
  site.close();
  return bad;
}

// Several fingers (issue #199), on a touch screen of two physical pixels per
// CSS pixel. Chromium takes real touches through the DevTools protocol.
// Desktop WebKit has no such channel and can't construct a `Touch`
// ("Illegal constructor"), so there the page dispatches touch events that
// carry their lists as plain objects: the page's handlers run in WebKit, the
// system's touch input does not. Returns what went wrong, and every value `info.touches` took.
async function touchCheck(browser, run, url) {
  const bad = [];
  // WebKit plays a phone, Chromium a laptop with a touch screen.
  const phone = run.browser === "webkit";
  const context = await browser.newContext({
    viewport: { width: 800, height: 600 },
    deviceScaleFactor: 2,
    hasTouch: true,
    ...(phone
      ? {
          userAgent:
            "Mozilla/5.0 (iPhone; CPU iPhone OS 17_5 like Mac OS X) AppleWebKit/605.1.15 " +
            "(KHTML, like Gecko) Version/17.5 Mobile/15E148 Safari/604.1",
        }
      : {}),
  });
  const page = await context.newPage();
  const cdp = run.browser === "chromium" ? await context.newCDPSession(page) : null;
  // Every finger held, by the harness's own name for it.
  const held = new Map();
  const send = async (type, changed) => {
    if (cdp && type === "touchcancel") {
      // CDP cancels every finger at once.
      await cdp.send("Input.dispatchTouchEvent", { type: "touchCancel", touchPoints: [] });
      held.clear();
      return;
    }
    if (cdp) {
      // A release names the fingers that lift; a move, every finger held.
      for (const f of changed) {
        if (type === "touchend") {
          await cdp.send("Input.dispatchTouchEvent", { type: "touchEnd", touchPoints: [f] });
          held.delete(f.id);
          continue;
        }
        held.set(f.id, f);
        if (type === "touchstart") {
          await cdp.send("Input.dispatchTouchEvent", { type: "touchStart", touchPoints: [...held.values()] });
        }
      }
      if (type === "touchmove") {
        await cdp.send("Input.dispatchTouchEvent", { type: "touchMove", touchPoints: [...held.values()] });
      }
      return;
    }
    for (const f of changed) {
      if (type === "touchend" || type === "touchcancel") held.delete(f.id);
      else held.set(f.id, f);
    }
    await dispatch(type, changed, [...held.values()]);
  };
  const dispatch = (type, changed, all) =>
    page.evaluate(
      ({ type, changed, all }) => {
        const canvas = document.querySelector("canvas");
        const touch = (f) => ({ identifier: f.id, target: canvas, clientX: f.x, clientY: f.y });
        const event = new Event(type, { bubbles: true, cancelable: true });
        Object.defineProperties(event, {
          touches: { value: all.map(touch) },
          targetTouches: { value: all.map(touch) },
          changedTouches: { value: changed.map(touch) },
        });
        canvas.dispatchEvent(event);
      },
      { type, changed, all },
    );
  const open = async (query) => {
    held.clear();
    await page.goto(`${url}${query}`);
    await page.waitForFunction(() => globalThis.__trino && globalThis.__trino.info.frames > 5, null, {
      timeout: 120000,
    });
    await page.evaluate(() => {
      const info = globalThis.__trino.info;
      let value = info.touches;
      globalThis.__touchLog = [];
      Object.defineProperty(info, "touches", {
        configurable: true,
        enumerable: true,
        get: () => value,
        set: (v) => {
          value = v;
          globalThis.__touchLog.push(v);
        },
      });
    });
  };
  const log = () => page.evaluate(() => globalThis.__touchLog);
  // Wait until a published value matches, and return it (else note `what`).
  const seen = async (pattern, what) => {
    try {
      const found = await page.waitForFunction(
        (p) => globalThis.__touchLog.find((l) => new RegExp(p).test(l)) || null,
        pattern.source,
        { timeout: 15000, polling: 50 },
      );
      return await found.jsonValue();
    } catch {
      bad.push(what);
      return "";
    }
  };
  // Where the mouse's pointer lands for a CSS point: fingers map the same.
  const pointerAt = async (x, y) => {
    await page.mouse.move(x + 7, y + 7);
    await page.mouse.move(x, y);
    await page.waitForTimeout(150);
    const input = await page.evaluate(() => globalThis.__trino.info.input);
    return (/pointer=(\d+,\d+)/.exec(input) || [])[1];
  };

  await open("&size=640x480");
  const box = await page.locator("canvas").boundingBox();
  const a = { id: 0, x: Math.round(box.x) + 120, y: Math.round(box.y) + 300 };
  const b = { id: 1, x: Math.round(box.x) + 500, y: Math.round(box.y) + 340 };
  const atA = await pointerAt(a.x, a.y);
  const atB = await pointerAt(b.x, b.y);
  if (!atA || !atB) bad.push("no mouse pointer to compare with");

  // Two fingers at once, both read in one frame.
  await send("touchstart", [a, b]);
  if (cdp) {
    // One CDP message per landing: the two may fall in two frames.
    await seen(/^Touch 1:\w+@\d+,\d+ 2:\w+@\d+,\d+$/, "two fingers in one frame");
  } else {
    await seen(/^Touch 1:Began@\d+,\d+ 2:Began@\d+,\d+$/, "two fingers landing in one frame");
  }
  await seen(new RegExp(`1:\\w+@${atA}`), `finger 1 is not where the pointer was (${atA})`);
  await seen(new RegExp(`2:\\w+@${atB}`), `finger 2 is not where the pointer was (${atB})`);
  const input = await page.evaluate(() => globalThis.__trino.info.input);
  if (!input.includes(`pointer=${atA}`)) bad.push(`the oldest finger is not the pointer (${input})`);
  await send("touchmove", [{ ...a, x: a.x + 40 }]);
  await seen(/1:Moved@/, "a moved finger");
  await send("touchend", [b]);
  await seen(/2:Ended@/, "a lifted finger");
  // A lost focus cancels what is down.
  await page.evaluate(() => {
    window.dispatchEvent(new Event("blur"));
    window.dispatchEvent(new Event("focus"));
  });
  await seen(/1:Cancelled@/, "blur cancels the finger");
  await send("touchend", [{ ...a, x: a.x + 40 }]);
  // The system's name (0) again is a new finger; a turned screen cancels it.
  await send("touchstart", [a]);
  await seen(/3:Began@/, "a new id for a reused name");
  await page.evaluate(() => window.dispatchEvent(new Event("orientationchange")));
  await seen(/3:Cancelled@/, "a rotation cancels the finger");
  await send("touchend", [a]);
  // A tap shorter than a frame still begins and ends: both events in one
  // task, so no frame runs between them.
  await page.evaluate((f) => {
    const canvas = document.querySelector("canvas");
    const t = { identifier: 9, target: canvas, clientX: f.x, clientY: f.y };
    for (const [type, touches] of [["touchstart", [t]], ["touchend", []]]) {
      const event = new Event(type, { bubbles: true, cancelable: true });
      Object.defineProperties(event, { touches: { value: touches }, changedTouches: { value: [t] } });
      canvas.dispatchEvent(event);
    }
  }, a);
  await seen(/4:Began@/, "a tap's beginning");
  await seen(/4:Ended@/, "a tap's end");
  // The system takes the finger (`touchcancel`): no release to click with.
  await send("touchstart", [a]);
  await seen(/5:Began@/, "a finger to cancel");
  await watch(page, "input");
  await send("touchcancel", [a]);
  await seen(/5:Cancelled@/, "touchcancel cancels the finger");
  if (!(await until(page, "input", / cancelled/))) bad.push("touchcancel let go as a click");
  // The mouse takes the pointer back.
  await pointerAt(b.x, b.y);
  await seen(/^Mouse$/, "the mouse is the pointer's source again");
  // The game is told what it runs on.
  const device = await page.evaluate(() => globalThis.__trino.info.device);
  const want = `touch=1 mobile=${phone ? 1 : 0}`;
  if (device !== want) bad.push(`device: wanted ${want}, got ${device}`);
  const first = await log();

  // A canvas that changes size cancels the fingers.
  await open("");
  const full = await page.locator("canvas").boundingBox();
  await send("touchstart", [{ id: 0, x: Math.round(full.x) + 60, y: Math.round(full.y) + 60 }]);
  await seen(/1:Began@/, "a finger on the filled canvas");
  await page.setViewportSize({ width: 600, height: 800 });
  await seen(/1:Cancelled@/, "a resize cancels the finger");
  const second = await log();
  await context.close();
  return { bad, log: [...first, ...second] };
}

// Chromium runs twice: WebGPU (its primary API; SwiftShader's Vulkan on a
// GPU-less runner) and WebGL2. Firefox and WebKit run WebGL2, the API
// every version of them has.
const plan = [];
for (const b of browsers) {
  if (b === "chromium") {
    plan.push({ name: "chromium-webgl2", browser: "chromium", backend: "webgl2", args: [] });
    // A browser that samples no compressed texture (issue #309): the same
    // frames, from KTX2 files decoded to RGBA8.
    plan.push({ name: "chromium-webgl2-noblocks", browser: "chromium", backend: "webgl2", noblocks: true, args: [] });
    // The full Chromium (not the headless shell, which has no WebGPU
    // adapter): the machine's GPU, or SwiftShader's Vulkan on a GPU-less
    // Linux runner.
    plan.push({
      name: "chromium-webgpu",
      browser: "chromium",
      backend: "webgpu",
      channel: "chromium",
      args: [
        "--enable-unsafe-webgpu",
        ...(process.platform === "linux"
          ? // ANGLE on SwiftShader too: with `--disable-vulkan-surface` the canvas
            // swap chain found no shared-image backing, and Chromium destroyed the
            // device after a few hundred frames.
            ["--enable-features=Vulkan", "--use-angle=swiftshader", "--use-vulkan=swiftshader", "--use-webgpu-adapter=swiftshader"]
          : []),
      ],
    });
  } else if (b === "firefox") {
    plan.push({ name: "firefox-webgl2", browser: "firefox", backend: "webgl2" });
  } else if (b === "webkit") {
    plan.push({ name: "webkit-webgl2", browser: "webkit", backend: "webgl2" });
  } else {
    console.error(`unknown browser ${b}`);
    process.exit(2);
  }
}

const engines = { chromium, firefox, webkit };

// The most video memory castle64 may ask for at 1280x720 on High (issue #287):
// it asks for 24.3 MB, and asked for 26.8 when every mesh went up with the load
// and every target was made at once.
// WebGPU's has 4x MSAA, and with it the occlusion's copy of the depth: 0.9 MB
// at 640x360 (issue #310, ADR 0137), which raised its ceiling from 27.6 MB.
const GPU_CEILING = { webgl2: 24_600_000, webgpu: 28_500_000 };

function launch(run) {
  return engines[run.browser].launch({
    // Headless Firefox on a GPU-less Linux has no WebGL at all ("Exhausted
    // GL driver options"); headed under Xvfb it gets Mesa's llvmpipe. CI
    // sets TRINO_WEB_FIREFOX_HEADED=1 and runs the harness in xvfb-run.
    headless: !headed && !(run.browser === "firefox" && process.env.TRINO_WEB_FIREFOX_HEADED === "1"),
    // Chromium: audio waits for a gesture, as on a real page.
    args: run.browser === "chromium" ? [...run.args, "--autoplay-policy=user-gesture-required"] : [],
    channel: run.channel,
    // TRINO_WEB_FIREFOX=/usr/bin/firefox: the system's own Firefox over
    // WebDriver BiDi, where Playwright's build of it isn't installed.
    ...(run.browser === "firefox" && process.env.TRINO_WEB_FIREFOX
      ? { channel: "moz-firefox", executablePath: process.env.TRINO_WEB_FIREFOX }
      : {}),
    firefoxUserPrefs:
      run.browser === "firefox"
        ? { "webgl.force-enabled": true, "media.autoplay.default": 1 }
        : undefined,
  });
}

// WebGPU compiles the linear light's pipelines in software for minutes, one at
// a time: a second browser runs that part of the self-test (`?part=linear`,
// `BlendWarm` and the frames it must cover) while the first runs the rest.
async function linearPart(run, dir) {
  const r = { pass: false };
  const log = [];
  const steps = stepTimes();
  const started = Date.now();
  let browser;
  try {
    browser = await launch(run);
    const context = await browser.newContext({ viewport: { width: 800, height: 600 }, deviceScaleFactor: 1 });
    const page = await context.newPage();
    page.on("console", (m) => {
      log.push(`[${m.type()}] ${m.text()}`);
      steps.mark(m.text());
    });
    page.on("pageerror", (e) => log.push(`[pageerror] ${e.message}`));
    await page.goto(`${base}?selftest&part=linear&backend=${run.backend}&size=640x480`);
    await page.waitForFunction(() => globalThis.__trino && globalThis.__trino.done, null, {
      timeout: timeoutMs,
      polling: 500,
    });
    const state = await page.evaluate(() => globalThis.__trino);
    r.pass = state.pass;
    r.error = state.error;
  } catch (e) {
    r.error = String(e && e.message ? e.message : e).split("\n")[0];
  } finally {
    if (browser) await browser.close();
  }
  r.ms = Date.now() - started;
  fs.writeFileSync(path.join(dir, "console-linear.log"), log.join("\n") + "\n");
  r.steps = steps.seconds();
  return r;
}

fs.mkdirSync(out, { recursive: true });
const results = { url: base, runs: [] };

for (const run of plan) {
  const dir = path.join(out, run.name);
  fs.mkdirSync(dir, { recursive: true });
  const started = Date.now();
  const r = { name: run.name, browser: run.browser, backend: run.backend, pass: false };
  const log = [];
  const steps = stepTimes();
  const split = run.backend === "webgpu" && !smoke && !page_query;
  const linear = split ? linearPart(run, dir) : null;
  let browser;
  try {
    browser = await launch(run);
    r.version = browser.version();
    const context = await browser.newContext({ viewport: { width: 800, height: 600 }, deviceScaleFactor: 1 });
    const page = await context.newPage();
    page.on("console", (m) => {
      log.push(`[${m.type()}] ${m.text()}`);
      steps.mark(m.text());
    });
    page.on("pageerror", (e) => log.push(`[pageerror] ${e.message}`));
    // The tabs the page opens (`Platform::open_url`, issue #200). The address
    // answers from here: the harness's server has no such file.
    const tabs = [];
    context.on("page", (tab) => tabs.push(tab));
    await context.route("**/trino-open-url-test", (route) =>
      route.fulfill({ contentType: "text/html", body: "<title>trino open_url</title>" }),
    );

    await context.addInitScript(recordLoading);
    if (run.noblocks) await context.addInitScript(hideBlocks);
    // What the page asks `fetch` for, and with which cache mode: only the
    // browser sees the option (a failed group's next download, issue #236).
    await context.addInitScript(() => {
      const fetch = globalThis.fetch;
      const log = (globalThis.__fetches = []);
      globalThis.fetch = function (what, init) {
        log.push({ url: String((what && what.url) || what), cache: (init && init.cache) || "default" });
        return fetch.call(this, what, init);
      };
    });

    if (page_query) {
      await page.goto(`${base}${page_query}&backend=${run.backend}&size=640x480`);
      await page.waitForFunction(() => globalThis.__trino && globalThis.__trino.done, null, {
        timeout: timeoutMs,
        polling: 250,
      });
      const state = await page.evaluate(() => globalThis.__trino);
      r.pass = state.pass;
      r.error = state.error;
      r.info = state.info;
      if (shot) {
        await page.waitForTimeout(250);
        await page.locator("canvas").screenshot({ path: shot });
        r.shot = shot;
      }
      await context.close();
      r.ms = Date.now() - started;
      fs.writeFileSync(path.join(dir, "console.log"), log.join("\n") + "\n");
      results.runs.push(r);
      continue;
    }

    // 1) The self-test.
    const first = smoke ? "?frames=120" : split ? "?selftest&part=main" : "?selftest";
    await page.goto(`${base}${first}&backend=${run.backend}&size=640x480`);
    if (!smoke) {
      // The gesture that lets audio run (`audio codecs` waits for it).
      await page
        .waitForFunction(() => globalThis.__trino && globalThis.__trino.info && globalThis.__trino.info.audio, null, {
          timeout: 120000,
        })
        .then(() => page.mouse.click(4, 4))
        .catch(() => {});
    }
    if (!smoke) {
      // `open url` (#200): the self-test has already refused a good address
      // with no gesture (it fails otherwise). Now it waits for a new click:
      // no tab may exist yet, a click opens one, and one only.
      await page.waitForFunction(
        () => globalThis.__trino && (globalThis.__trino.done || (globalThis.__trino.info || {}).open_url === "waiting"),
        null,
        { timeout: timeoutMs, polling: 100 },
      );
      if (await page.evaluate(() => (globalThis.__trino.info || {}).open_url === "waiting")) {
        r.tabs_before_click = tabs.length;
        const opened = context.waitForEvent("page", { timeout: 15000 }).catch(() => null);
        await page.mouse.click(4, 4);
        const tab = await opened;
        if (tab) await tab.waitForLoadState("commit").catch(() => {});
        r.open_url_tab = tab ? tab.url() : null;
      }
    }
    await page.waitForFunction(() => globalThis.__trino && globalThis.__trino.done, null, {
      timeout: timeoutMs,
      polling: 500,
    });
    const state = await page.evaluate(() => globalThis.__trino);
    r.pass = state.pass;
    r.error = state.error;
    r.steps = state.steps;
    r.info = state.info;
    // `audio codecs` (#53): its verdict and the backend's counters.
    r.audio_codecs = (state.steps || []).find((l) => l.startsWith("audio codecs ok") || l.startsWith("audio codecs skipped"));
    r.audio_lines = (state.log || []).filter((l) => l.startsWith("TRINO_AUDIO:"));
    for (const [name, url] of Object.entries(state.frames || {})) {
      const png = Buffer.from(url.split(",")[1], "base64");
      fs.writeFileSync(path.join(dir, `${name}.png`), png);
    }
    r.frames = Object.keys(state.frames || {});
    // Only the renderer's own "no adapter" error: a panic inside wgpu's WebGPU
    // backend (its path names "webgpu") is a failure, not a skip.
    const noAdapter = /no compatible GPU adapter/.test(state.error || "");
    if (!r.pass && run.backend === "webgpu" && noAdapter) {
      // A browser without a WebGPU adapter here (no GPU and no software
      // Vulkan): reported, not failed. The WebGL2 run covers the browser.
      r.skipped = `no WebGPU adapter: ${state.error}`;
    }

    if (r.pass && !smoke) {
      // `open_url`: one tab, at the page's own address, opened by the click.
      const want = `${new URL(base).origin}/trino-open-url-test`;
      const opens = state.info && state.info.open_url;
      const bad = [];
      if (r.tabs_before_click !== 0) bad.push(`${r.tabs_before_click} tab(s) opened before any click`);
      if (opens !== want) bad.push(`the page reported open_url=${opens}, not ${want}`);
      if (tabs.length !== 1) bad.push(`${tabs.length} tabs opened, not 1`);
      else if (!(r.open_url_tab || "").startsWith(want)) bad.push(`the tab is at ${r.open_url_tab}`);
      if (bad.length) {
        r.pass = false;
        r.error = `open_url: ${bad.join("; ")}`;
      }
    }

    steps.mark("TRINO_STEP:harness loading");
    if (r.pass) {
      const log = await page.evaluate(() => globalThis.__loading);
      const first = log.slice(0, log.findIndex((l) => l.phase === "ready") + 1 || undefined);
      const bad = smoke ? loadingBad(first) : [];
      r.loading = { events: log.length, last: first.filter((l) => l.phase === "download").pop() };
      if (own_page && !run.noblocks) bad.push(...(await ownPageCheck(browser, `${base}?backend=${run.backend}`)));
      if (bad.length) {
        r.pass = false;
        r.error = `loading: ${bad.join("; ")}`;
      }
    }

    if (r.pass && !smoke) {
      // `asset groups` (#236): the self-test's first download fails, and the
      // next one must go past the browser's cache.
      const bundles = await page.evaluate(() =>
        globalThis.__fetches.filter((f) => f.url.endsWith(".selftest_level.tbnd")),
      );
      r.group_fetches = bundles.map((f) => `${f.url.split("/").pop()} ${f.cache}`);
      const modes = bundles.map((f) => f.cache).join(",");
      // Once it is up its bytes are gone (#287): a later visit reads the browser's copy.
      if (!/^default,reload(,force-cache)*$/.test(modes)) {
        r.pass = false;
        r.error = `a failed group's downloads used the cache modes "${modes}", not "default,reload" and then "force-cache"`;
      }
    }

    steps.mark("TRINO_STEP:harness noblocks");
    if (r.pass && run.noblocks) {
      const bad = noblocksBad(log);
      if (!smoke) {
        const loss = await textureLossCheck(browser, `${base}?game=castle64&quality=high&backend=${run.backend}`, hideBlocks);
        r.memory = loss.out;
        bad.push(...loss.bad.map((b) => `a lost context: ${b}`));
      }
      r.pass = bad.length === 0;
      r.error = bad.join("; ");
    }

    // The rest is not of textures: the other runs have it.
    if (r.pass && !run.noblocks) {
      // 2) The save the self-test wrote is still there after a reload,
      // and the game reads it (castle64 boots with it).
      // The save's A/B slots (issue #68: `<key>.a`, `<key>.b`).
      const slots = () =>
        ["a", "b"].map((s) => localStorage.getItem(`trino-save:selftest.${s}`)).join("|");
      steps.mark("TRINO_STEP:harness save reload");
      const saved = await page.evaluate(slots);
      const game = smoke ? "" : "game=castle64&";
      await page.goto(`${base}?${game}backend=${run.backend}&size=640x480`);
      await page.waitForFunction(() => globalThis.__trino && globalThis.__trino.info.frames > 5, null, {
        timeout: 120000,
      });
      const after = await page.evaluate(slots);
      // Leaving the page made the self-test's last call write one more save
      // (issue #221), into the older slot: once, though the browser tells of
      // it twice (hidden, then left).
      const [was, is] = [saved.split("|"), after.split("|")];
      const written = is.filter((s, i) => s !== was[i]).length;
      r.save_persisted = smoke || (saved !== "|" && written < 2);
      r.save_on_leaving = smoke || written === 1;

      steps.mark("TRINO_STEP:harness audio, input, focus");
      // 3) Audio: suspended until a gesture, running after a click.
      r.audio_before = await page.evaluate(() => globalThis.__trino.info.audio);
      await page.click("canvas", { position: { x: 320, y: 240 } });
      await page.waitForFunction(() => globalThis.__trino.info.audio === "running", null, { timeout: 10000 }).catch(() => {});
      r.audio_after = await page.evaluate(() => globalThis.__trino.info.audio);

      // 4) Input reaches the game: a held key, the stick, the pointer.
      await page.mouse.move(100, 120);
      await page.keyboard.down("KeyZ");
      await page.keyboard.down("KeyD");
      // Wait for every part: a frame between the two key presses shows
      // A with the stick still at rest.
      const inputOk = (i) => /A/.test(i || "") && /stick=1,0/.test(i || "") && /pointer=/.test(i || "");
      await page
        .waitForFunction(`(${inputOk})(globalThis.__trino.info.input)`, null, { timeout: 10000 })
        .catch(() => {});
      r.input_keys = await page.evaluate(() => globalThis.__trino.info.input);
      await page.keyboard.up("KeyZ");
      await page.keyboard.up("KeyD");
      r.input_ok = inputOk(r.input_keys);

      const extra = [];
      if (!r.save_persisted) extra.push("the save did not survive a reload");
      if (!r.save_on_leaving) extra.push(`leaving the page wrote ${written} save slot(s), not 1`);
      if (r.audio_before === "none") {
        // A browser build without Web Audio (Playwright's WebKit on
        // Windows): the backend runs silent, which the self-test covered.
        r.audio_note = "no Web Audio in this browser build: silent backend";
      } else if (r.audio_after !== "running") {
        extra.push(`audio did not unlock on a click (${r.audio_before} -> ${r.audio_after})`);
      }
      if (!r.input_ok) extra.push(`keys/pointer did not reach the game (${r.input_keys})`);
      const device = await page.evaluate(() => globalThis.__trino.info.device);
      if (device !== "touch=0 mobile=0") extra.push(`a desktop reads ${device}`);

      // 5) A lost focus lets go of a held key, and the game is told.
      await page.keyboard.down("KeyZ");
      const focusState = async (want) => {
        try {
          await page.waitForFunction(
            (w) => new RegExp(w).test(globalThis.__trino.info.input || ""),
            want,
            { timeout: 15000, polling: 50 },
          );
        } catch {
          extra.push(`focus: wanted ${want}, got ${await page.evaluate(() => globalThis.__trino.info.input)}`);
        }
      };
      await focusState("^A ");
      await page.evaluate(() => window.dispatchEvent(new Event("blur")));
      await focusState("^ .* unfocused$");
      await page.evaluate(() => window.dispatchEvent(new Event("focus")));
      await focusState("^ stick=0,0 pointer=[0-9,a-z]+$");
      await page.keyboard.up("KeyZ");
      // A loss that is over before the next frame still reaches the game: no
      // frame runs while a page is hidden.
      await watch(page, "input");
      for (const [what, lose] of [
        ["a blur", blurAndFocus],
        ["a hidden page", hideAndShow],
      ]) {
        await watch(page, "input");
        await page.evaluate(lose);
        if (!(await until(page, "input", / unfocused$/))) extra.push(`focus: ${what} between two frames never read`);
        await focusState("^ stick=0,0 pointer=[0-9,a-z]+$");
      }
      // Hidden, then left: one last call for the game; back and hidden
      // again: another (issue #221).
      const closings = () => page.evaluate(() => Number(globalThis.__trino.info.closing || 0));
      for (let i = 0; i < 2; i++) {
        const [calls, frames] = [await closings(), await page.evaluate(() => Number(globalThis.__trino.info.frames))];
        await page.evaluate(hideAndShow);
        await page.evaluate(() => window.dispatchEvent(new Event("pagehide")));
        const told = (await closings()) - calls;
        const ran = (await page.evaluate(() => Number(globalThis.__trino.info.frames))) - frames;
        // A frame between the two events makes the second one news.
        if (told < 1 || told > 1 + Math.min(ran, 1)) extra.push(`closing: ${told} calls for one hidden page (${ran} frames)`);
        await page.waitForFunction((f) => Number(globalThis.__trino.info.frames) > f + 1, frames, { timeout: 15000 });
      }
      // A tab opened in the background and closed unseen: loaded, not one
      // frame, so its game has not read its save and must not write one.
      const unseen = await context.newPage();
      await unseen.addInitScript(() => {
        globalThis.__held = 0;
        globalThis.requestAnimationFrame = () => ++globalThis.__held;
      });
      await unseen.goto(`${base}?game=castle64&backend=${run.backend}&size=640x480`);
      // The host listens for the end before it asks for its first frame.
      const waits = await unseen
        .waitForFunction(() => globalThis.__held > 0, null, { timeout: 60000, polling: 100 })
        .catch(() => null);
      if (!waits) extra.push("closing: a page with no frames never asked for one");
      const unseenCalls = await unseen.evaluate(() => {
        window.dispatchEvent(new Event("pagehide"));
        return Number(((globalThis.__trino || {}).info || {}).closing || 0);
      });
      if (unseenCalls !== 0) extra.push(`closing: ${unseenCalls} calls before the first update`);
      await unseen.close();
      // A click that begins and ends in one frame is down in the next one,
      // where it was, and up in the one after (issue #291); two are one.
      const click = (lost) => {
        const c = document.querySelector("canvas");
        const r = c.getBoundingClientRect();
        const send = (type, x) =>
          c.dispatchEvent(new MouseEvent(type, { clientX: r.left + x, clientY: r.top + 90, bubbles: true }));
        send("mousemove", 60);
        for (const type of ["mousedown", "mouseup", "mousedown", "mouseup"]) send(type, 60);
        send("mousemove", 300);
        if (lost) window.dispatchEvent(new Event("blur"));
        if (lost) window.dispatchEvent(new Event("focus"));
      };
      const told = async (lost) => {
        await page.waitForTimeout(200);
        await watch(page, "buttons");
        await watch(page, "input");
        const from = await page.evaluate(() => Number(globalThis.__trino.info.frames));
        await page.evaluate(click, lost);
        await page.waitForFunction((f) => Number(globalThis.__trino.info.frames) > f + 5, from, { timeout: 15000 });
        return (await history(page, "buttons")).slice(1);
      };
      const short = await told(false);
      const place = (short[0] || "").split(" ")[1];
      const moved = ((await history(page, "input")).at(-1) || "").match(/pointer=(\S+)/);
      if (short.length !== 2 || short[0] !== `1 ${place}` || short[1] !== `0 ${place}` || !moved || moved[1] === place) {
        extra.push(`a short click read as ${JSON.stringify(short)}, then ${moved}`);
      }
      const lost = await told(true);
      if (lost.some((l) => Number(l.split(" ")[0]) & 7)) extra.push(`a click lost with the focus read as ${JSON.stringify(lost)}`);
      // A held mouse button is cancelled, not released.
      await page.mouse.down();
      await page.waitForTimeout(200);
      await watch(page, "input");
      await page.evaluate(blurAndFocus);
      if (!(await until(page, "input", / cancelled/))) extra.push("focus: a held button let go as a click");
      await page.mouse.up();

      // A page that froze for half a second: the game gets the limit
      // (`WebConfig::max_dt`, 0.1 s; issue #245).
      await watch(page, "long_frame");
      await page.evaluate(() => {
        const end = performance.now() + 600;
        while (performance.now() < end);
      });
      if (!(await until(page, "long_frame", /^(0\.[4-9]|[1-9]).* -> 0\.100$/))) {
        extra.push(`frame time: ${JSON.stringify(await history(page, "long_frame"))}`);
      }

      steps.mark("TRINO_STEP:harness frame check");
      // 6) The focus of a game in another page's frame.
      // Playwright sends no touch to the system's own Firefox (its WebDriver
      // BiDi `touchscreen.tap` does nothing, on any page): there the finger is
      // skipped, and said. CI runs Playwright's Firefox and does check it.
      const fingers = !(run.browser === "firefox" && process.env.TRINO_WEB_FIREFOX);
      if (!fingers) {
        r.touch_note = "a finger in a frame: skipped, Playwright sends no touch to TRINO_WEB_FIREFOX";
        console.log(`[web-test] ${run.name}: ${r.touch_note}`);
      }
      extra.push(...(await frameCheck(browser, `${base}?${game}backend=${run.backend}`, fingers)));

      steps.mark("TRINO_STEP:harness touch check");
      // 7) Several fingers at once.
      if (run.browser !== "firefox") {
        const touch = await touchCheck(browser, run, `${base}?${game}backend=${run.backend}`);
        r.touches = touch.log;
        if (touch.bad.length) extra.push(`touch: ${touch.bad.join(", ")} (${touch.log.join(" | ")})`);
      }

      steps.mark("TRINO_STEP:harness memory checks");
      // 8) A GPU with little memory, or none left (issue #287). Not in WebKit.
      if (!smoke && run.browser !== "webkit") {
        const at = `${base}?game=castle64&quality=high&backend=${run.backend}`;
        const ceiling = GPU_CEILING[run.backend];
        // One after the other: Firefox draws only the page in front.
        const checks = [
          await memoryCheck(browser, at, { webgl2: run.backend === "webgl2", ceiling }),
          await releaseCheck(browser, at),
        ];
        if (run.backend === "webgl2") checks.push(await textureLossCheck(browser, at), await packsCheck(browser, at));
        r.memory = Object.assign({}, ...checks.map((c) => c.out));
        console.log(`[web-test] ${run.name}: castle64 asks for ${r.memory.peak} bytes of video memory at most (ceiling ${ceiling})`);
        extra.push(...checks.flatMap((c) => c.bad).map((b) => `memory: ${b}`));
      }
      if (extra.length) {
        r.pass = false;
        r.error = extra.join("; ");
      }
    }
    await context.close();
  } catch (e) {
    r.pass = false;
    r.error = String(e && e.message ? e.message : e).split("\n")[0];
    // The full Chromium missing (it has WebGPU, the headless shell not).
    if (run.backend === "webgpu" && !browser) r.skipped = `WebGPU run did not start: ${r.error}`;
  } finally {
    if (browser) await browser.close();
  }
  const main = (Date.now() - started) / 1000;
  const part = linear && (await linear);
  if (part && !part.pass && !r.skipped) {
    r.pass = false;
    r.error = [r.error, `linear part: ${part.error}`].filter(Boolean).join("; ");
  }
  r.ms = Date.now() - started;
  fs.writeFileSync(path.join(dir, "console.log"), log.join("\n") + "\n");
  r.steps = steps.seconds();
  const verdict = r.pass ? "PASS" : r.skipped ? "SKIP" : "FAIL";
  console.log(`[web-test] ${run.name} (${r.version || "?"}): ${verdict} in ${(r.ms / 1000).toFixed(1)} s` +
    (r.info ? ` · ${r.info.adapter || ""} · textures ${r.info.texture_target || "?"}` : "") +
    (r.error ? ` · ${r.error}` : ""));
  const slow = Object.entries(r.steps).slice(0, 10).map(([name, t]) => `${name} ${t} s`);
  if (slow.length) console.log(`[web-test] ${run.name}: slowest steps: ${slow.join(", ")}`);
  if (part) {
    const its = Object.entries(part.steps).slice(0, 5).map(([name, t]) => `${name} ${t} s`);
    console.log(`[web-test] ${run.name}: ${main.toFixed(1)} s the main page, ${(part.ms / 1000).toFixed(1)} s beside it the linear part: ${its.join(", ")}`);
    r.linear = part;
  }
  if (r.audio_codecs) console.log(`[web-test] ${run.name}: ${r.audio_codecs}`);
  for (const l of r.audio_lines || []) console.log(`[web-test] ${run.name}: ${l}`);
  results.runs.push(r);
}

// A skipped WebGPU run is not a failure, and it carries no frames.
results.runs = results.runs.map((r) => (r.skipped ? { ...r, pass: true, frames: [], skippedRun: true } : r));
fs.writeFileSync(path.join(out, "results.json"), JSON.stringify(results, null, 2));
const failed = results.runs.filter((r) => !r.pass);
process.exit(failed.length ? 1 : 0);
