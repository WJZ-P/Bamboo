import { StrictMode } from "react";
import { createRoot } from "react-dom/client";

import { PanelLogin } from "./PanelLogin";
import { watchZoomKeys } from "./api/desktop";
import { connect, isPanel, SignedOut } from "./api/panel";
import { App } from "./App";
import { watchAttention } from "./state/attention";
import { startLogStream } from "./state/logStore";
import { startMetricsStream } from "./state/metricsStore";
import { startStores } from "./state/start";
import { installTextures } from "./theme/textures";

// 浏览器预览：开发模式下页面不在 Tauri 里时，先装上假后端再启动界面。
// `import.meta.env.DEV` 在生产构建里是常量 false，整段连同假数据模块都会被摇掉。
// Browser preview: in development outside Tauri, install the fake backend first.
// `import.meta.env.DEV` is a constant false in production builds, so this block and
// the mock module are tree-shaken away.
if (import.meta.env.DEV && !("__TAURI_INTERNALS__" in window)) {
  const { installMock } = await import("./mock");
  installMock();
}

installTextures();
watchAttention();

const root = document.getElementById("root");
if (!root) {
  throw new Error("index.html 里缺少 #root 节点");
}

const view = createRoot(root);
let streaming = false;
function start() {
  // 令牌失效后重新登录会再走一遍，订阅只接一次。
  if (!streaming) {
    streaming = true;
    void startLogStream();
    void startMetricsStream();
    startStores();
  }
  view.render(
    <StrictMode>
      <App />
    </StrictMode>,
  );
}
if (isPanel) {
  let shown = 0;
  const login = (reason?: Error) =>
    view.render(<PanelLogin key={shown++} reason={reason} start={start} onExpired={login} />);
  // 登录过的浏览器直接进去；头一次来的不说「登录失效」。
  // A browser that signed in before goes straight in. A new one is not told that it was signed out.
  connect(login).then(start, (reason: Error) => login(reason instanceof SignedOut ? undefined : reason));
} else {
  watchZoomKeys();
  start();
}
