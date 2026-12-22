import { StrictMode } from "react";
import { createRoot } from "react-dom/client";

import { PanelLogin } from "./PanelLogin";
import { isPanel } from "./api/panel";
import { App } from "./App";
import { watchAttention } from "./state/attention";
import { startLogStream } from "./state/logStore";
import { startMetricsStream } from "./state/metricsStore";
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
function start() {
  void startLogStream();
  void startMetricsStream();
  view.render(
    <StrictMode>
      <App />
    </StrictMode>,
  );
}
if (isPanel) {
  window.addEventListener("panel-disconnected", () => view.render(<PanelLogin lost start={start} />));
  view.render(<PanelLogin start={start} />);
} else start();
