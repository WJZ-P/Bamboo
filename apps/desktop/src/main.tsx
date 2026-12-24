import { createRoot } from "react-dom/client";

import { watchZoomKeys } from "./api/desktop";
import { connect, isPanel, SignedOut } from "./api/panel";
import { startAnnouncing } from "./app/announce";
import { App } from "./app/App";
import { startTitle } from "./app/title";
import { PanelLogin } from "./PanelLogin";
import { watchAttention } from "./state/attention";
import { startStores } from "./state/start";
import { installTextures, startTheme } from "./theme";

// 普通浏览器里预览时先装上假后端。正式构建里这个条件是常量 false，整段连同假数据都不进包。
// Previewing in a plain browser installs the fake backend first. The condition is a constant false in
// real builds, so the fake data never ships.
if ((import.meta.env.DEV || import.meta.env.MODE === "mock") && !("__TAURI_INTERNALS__" in window)) {
  await (await import("./mock")).installMock();
}

startTheme();
installTextures();
watchAttention();

const root = createRoot(document.getElementById("root")!);
let started = false;
function start() {
  startStores();
  if (!started) {
    startAnnouncing();
    startTitle();
  }
  started = true;
  root.render(<App />);
}

if (isPanel) {
  let shown = 0;
  const login = (reason?: Error) =>
    root.render(<PanelLogin key={shown++} reason={reason} start={start} onExpired={login} />);
  // 登录过的浏览器直接进去；头一次来的不说「登录失效」。
  // A browser that signed in before goes straight in. A new one is not told that it was signed out.
  connect(login).then(start, (reason: Error) => login(reason instanceof SignedOut ? undefined : reason));
} else {
  watchZoomKeys();
  start();
}
