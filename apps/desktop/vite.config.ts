import react from "@vitejs/plugin-react";
import { defineConfig } from "vite";

import { pixelFont } from "./scripts/ui/font.mjs";

// Tauri 要求固定端口；清屏会把 Rust 的编译错误刷掉，所以关掉。
export default defineConfig({
  plugins: [react(), pixelFont()],
  clearScreen: false,
  server: {
    port: 1420,
    strictPort: true,
    watch: { ignored: ["**/src-tauri/**"] },
  },
});
