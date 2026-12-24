// 用本机装的 Chrome 打开界面，走调试协议，不装别的东西。没装 Chrome 时 `chromePath()` 是空的，测试就跳过。
// Drives the installed Chrome over its debugging protocol, with no dependencies.
import { spawn } from "node:child_process";
import { existsSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

export const chromePath = () =>
  [
    process.env.CHROME,
    "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome",
    "/usr/bin/google-chrome", "/usr/bin/chromium", "/usr/bin/chromium-browser",
    "C:\\Program Files\\Google\\Chrome\\Application\\chrome.exe",
  ].find((path) => path && existsSync(path));

const sleep = (ms) => new Promise((done) => setTimeout(done, ms));
const KEYS = { Tab: 9, Enter: 13, Escape: 27, " ": 32, End: 35, Home: 36, ArrowLeft: 37, ArrowUp: 38, ArrowRight: 39, ArrowDown: 40 };

export async function openChrome() {
  const profile = mkdtempSync(join(tmpdir(), "bamboo-ui-"));
  const chrome = spawn(
    chromePath(),
    [
      "--headless=new", "--remote-debugging-port=0", `--user-data-dir=${profile}`, "--no-first-run", "--no-default-browser-check",
      "--enable-gpu", "--ignore-gpu-blocklist", "--disable-background-timer-throttling", "--disable-renderer-backgrounding",
      // CI 的容器里开不了它的沙箱；那里只打开我们自己的页面。 / CI containers cannot start its sandbox.
      ...(process.env.CI ? ["--no-sandbox"] : []), "about:blank",
    ],
    { stdio: ["ignore", "ignore", "pipe"] },
  );
  // 端口由系统挑，写在它的第一行输出里。 / The system picks the port; Chrome prints it.
  const address = await new Promise((done, fail) => {
    let said = "";
    const timer = setTimeout(() => fail(new Error("Chrome 没起来")), 15_000);
    chrome.once("exit", () => fail(new Error(`Chrome 退了：${said}`)));
    chrome.stderr.on("data", (part) => {
      said += part;
      const found = /ws:\/\/([^/]+)\//.exec(said);
      if (found) {
        clearTimeout(timer);
        done(found[1]);
      }
    });
  });

  const tab = async () => {
    const { webSocketDebuggerUrl, id } = await (await fetch(`http://${address}/json/new?about:blank`, { method: "PUT" })).json();
    const socket = new WebSocket(webSocketDebuggerUrl);
    await new Promise((done, fail) => {
      socket.onopen = done;
      socket.onerror = fail;
    });
    let count = 0;
    const waiting = new Map();
    const heard = new Map();
    /** 报错、警告和没接住的异常。 */
    const errors = [];
    socket.onmessage = ({ data }) => {
      const { id, error, result, method, params } = JSON.parse(data);
      if (id) {
        const { done, fail } = waiting.get(id);
        waiting.delete(id);
        if (error) fail(new Error(error.message));
        else done(result);
        return;
      }
      if (method === "Runtime.exceptionThrown") errors.push(params.exceptionDetails.exception?.description ?? params.exceptionDetails.text);
      if (method === "Runtime.consoleAPICalled" && ["error", "warning"].includes(params.type)) {
        errors.push(params.args.map((arg) => arg.value ?? arg.description ?? "").join(" "));
      }
      heard.get(method)?.forEach((listener) => listener(params));
    };
    const send = (method, params = {}) =>
      new Promise((done, fail) => {
        waiting.set(++count, { done, fail });
        socket.send(JSON.stringify({ id: count, method, params }));
      });
    await Promise.all(["Page.enable", "Runtime.enable", "Accessibility.enable"].map((method) => send(method)));
    await send("Page.bringToFront");

    const run = async (code, ...args) => {
      const expression = typeof code === "function" ? `(${code})(${args.map((arg) => JSON.stringify(arg)).join(",")})` : code;
      const { result, exceptionDetails } = await send("Runtime.evaluate", { expression, awaitPromise: true, returnByValue: true });
      if (exceptionDetails) throw new Error(exceptionDetails.exception?.description ?? exceptionDetails.text);
      return result.value;
    };
    const mouse = (type, x, y, more) => send("Input.dispatchMouseEvent", { type, x, y, ...more });
    const page = {
      send, run, errors, wait: sleep,
      on: (method, listener) => heard.set(method, [...(heard.get(method) ?? []), listener]),
      size: (width, height, { scale = 1, touch = false } = {}) =>
        Promise.all([
          send("Emulation.setDeviceMetricsOverride", { width, height, deviceScaleFactor: scale, mobile: touch }),
          send("Emulation.setTouchEmulationEnabled", { enabled: touch }),
        ]),
      /** 打开一页，等到字体到了、`ready` 说的东西画出来了。 */
      async open(url, ready = "main") {
        errors.length = 0;
        await send("Page.navigate", { url: "about:blank" });
        await send("Page.navigate", { url });
        for (let left = 100; ; left -= 1) {
          await sleep(100);
          if (await run((ready) => document.readyState === "complete" && document.querySelector(ready) !== null, ready).catch(() => false)) break;
          if (left === 0) throw new Error(`${url} 10 秒还没画出来：${errors.join("\n")}`);
        }
        await run(() => document.fonts.ready.then(() => undefined));
        // 进场的动画走完再量；一直在转的那几个（忙、出错）不等。 / Let entrances finish before measuring.
        await run(() => {
          const ending = document.getAnimations().filter((animation) => Number.isFinite(animation.effect.getComputedTiming().endTime));
          return Promise.race([Promise.allSettled(ending.map((animation) => animation.finished)), new Promise((done) => setTimeout(done, 1500))]).then(() => undefined);
        });
      },
      async shot(path, clip) {
        const { data } = await send("Page.captureScreenshot", { format: "png", ...(clip && { clip: { scale: 1, ...clip } }) });
        writeFileSync(path, Buffer.from(data, "base64"));
      },
      /** 一个元素的正中间；先滚到看得见。 */
      async spot(selector) {
        const at = await run(async (selector) => {
          const element = document.querySelector(selector);
          element?.scrollIntoView({ block: "center" });
          // 等滚动真的发生完，不然它的事件会把刚出来的提示收掉。
          await new Promise((done) => requestAnimationFrame(() => requestAnimationFrame(done)));
          const box = element?.getBoundingClientRect();
          return box && { x: box.x + box.width / 2, y: box.y + box.height / 2 };
        }, selector);
        if (!at) throw new Error(`找不到 ${selector}`);
        return at;
      },
      async hover(selector) {
        const { x, y } = await page.spot(selector);
        await mouse("mouseMoved", x, y);
        return { x, y };
      },
      async press(selector) {
        const { x, y } = await page.hover(selector);
        await mouse("mousePressed", x, y, { button: "left", clickCount: 1, buttons: 1 });
        return () => mouse("mouseReleased", x, y, { button: "left", clickCount: 1 });
      },
      async click(selector) {
        await (await page.press(selector))();
      },
      async key(key, { shift = false, up = true } = {}) {
        const text = key === "Enter" ? "\r" : key.length === 1 ? key : undefined;
        const what = { key, code: key === " " ? "Space" : key, windowsVirtualKeyCode: KEYS[key] ?? 0, modifiers: shift ? 8 : 0 };
        await send("Input.dispatchKeyEvent", { type: text ? "keyDown" : "rawKeyDown", ...what, text });
        if (up) await send("Input.dispatchKeyEvent", { type: "keyUp", ...what });
      },
      async close() {
        socket.close();
        await fetch(`http://${address}/json/close/${id}`);
      },
    };
    return page;
  };

  return {
    tab,
    async close() {
      const gone = new Promise((done) => chrome.once("exit", done));
      chrome.removeAllListeners("exit");
      chrome.once("exit", () => {});
      chrome.kill("SIGKILL");
      await Promise.race([gone, sleep(500)]);
      rmSync(profile, { recursive: true, force: true, maxRetries: 5 });
    },
  };
}
