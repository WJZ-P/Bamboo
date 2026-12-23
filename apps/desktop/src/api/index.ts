/**
 * 界面和后端之间的全部接口，按题目分文件。类型和 `src-tauri/src/api/` 里序列化的结构一一对应。
 * 三种数据：变了才推的（`on…Changed`）、有人看才有的（先 `watch`）、按范围查的（历史、大事记、日志）。
 *
 * Everything between the UI and the backend. Types match what `src-tauri/src/api/` serializes.
 */
export * from "./backups";
export * from "./islands";
export * from "./logs";
export * from "./map";
export * from "./performance";
export * from "./players";
export * from "./plugins";
export * from "./server";
export * from "./settings";
export * from "./text";
export * from "./timeline";
export * from "./world";
