import { upload } from "./panel";
import { invoke, native } from "./transport";

/** 插件状态：已启用、因回调出错被禁用、被跳过，或者没运行时扫描到的「启动时会装」。 */
export type PluginStateName = "enabled" | "disabled" | "skipped" | "ready";

/** 跳过的原因分类，和 Rust 侧 `SkipReason` 一一对应。`turnedOff` 是服主自己停用的。 */
export type SkipReasonName =
  | "turnedOff"
  | "manifest"
  | "duplicateId"
  | "abi"
  | "missingLibrary"
  | "dependency"
  | "cycle"
  | "loadFailed";

export interface PluginSourceView {
  kind: "directory" | "archive";
  path: string;
  /** zip 包里选中的目标三元组；散装目录没有。 */
  target: string | null;
}

/** 一个插件。字段和 `src-tauri` 的 `PluginView` 一一对应。 */
export interface PluginView {
  id: string;
  name: string;
  version: string;
  description: string;
  authors: string[];
  /** 清单声明的版本范围，不代表当前已装版本匹配。 */
  dependencies: { id: string; requirement: string; optional: boolean }[];
  /** 装上的插件是「主.小」，否则是清单写的主版本；读不出来时为空。 */
  abi: string;
  source: PluginSourceView;
  state: PluginStateName;
  /** 只有被跳过的插件有。 */
  reason: SkipReasonName | null;
  /** 被跳过或被禁用的具体说明（英文原文）。 */
  detail: string | null;
  commands: string[];
  permissions: string[];
  /** 登记的插件消息通道。 */
  channels: string[];
  /** 随插件的数据包 id（`plugin/<id>`）；没有时是 null。 */
  datapack: string | null;
  /** 回调累计耗时的估算（纳秒，不含嵌套进别的插件的时间，不含 run_async 任务）：每种回调每 32 次抽一次计时，乘 32。 */
  callbackNanos: number;
  /** 回调次数（不含 run_async 任务），精确值。 */
  callbackCalls: number;
  /** run_async 任务的耗时估算，抽样同上。 */
  asyncNanos: number;
  /** run_async 任务的次数，精确值。 */
  asyncCalls: number;
  /** 最近一分钟里每刻占多少毫秒。没在跑时是 0。 */
  msPerTick: number;
  /** 改过、重启后才算数的事。 */
  pending: "install" | "update" | "remove" | "on" | "off" | null;
}

export interface PluginsView {
  /** 服务器在运行：列表是装载结果；否则是只读扫描，不装载。 */
  running: boolean;
  /** 这次运行能做开发重启（装上了至少一个插件）。 */
  devRestart: boolean;
  /** `plugins/` 目录。 */
  directory: string;
  plugins: PluginView[];
  /** 有装、停、删、换过的，重启后才算数。 */
  restartNeeded: boolean;
}

/** 运行时是装载结果，没运行时只读扫描 `plugins/`。 */
export const listPlugins = () => invoke<PluginsView>("list_plugins");

/** 选好了、还没装的包。看过再装。 / A chosen package, checked but not installed. */
export interface PluginDraft {
  /** 装它时用；半小时后作废。 */
  token: string;
  id: string;
  name: string;
  version: string;
  authors: string[];
  description: string;
  /** 在这台机器上装不上的原因；能装时是空的。 */
  problem: SkipReasonName | null;
  detail: string | null;
  /** 会换掉现在装着的这个版本。 */
  replaces: string | null;
  /** 还缺哪些前置插件。 */
  missing: string[];
}

/** 桌面端：弹系统的选文件窗口；没选是 null。 */
export const pickPlugin = () => native<PluginDraft | null>("pick_plugin");
/** 网页面板：从浏览器上传一个包，最多 64 MB。 */
export const uploadPlugin = (file: File, progress: (sent: number) => void) =>
  upload<PluginDraft>("/upload", file, progress);
export const installPlugin = (token: string) => invoke<PluginsView>("install_plugin", { token });
/** 停用或启用，重启后算数。插件的数据都留着。 */
export const setPlugin = (id: string, on: boolean) => invoke<PluginsView>("set_plugin", { id, on });
export const removePlugin = (id: string, keepData: boolean) =>
  invoke<PluginsView>("remove_plugin", { id, keepData });

export interface PluginFile {
  /** 相对插件自己的目录。 */
  name: string;
  bytes: number;
  /** 能在界面里改的配置（toml、json、yml、properties，256 KB 以内）。 */
  editable: boolean;
}

export const pluginFiles = (id: string) => invoke<PluginFile[]>("plugin_files", { id });
export const readPluginFile = (id: string, name: string) =>
  invoke<{ text: string; hash: string }>("read_plugin_file", { id, name });
/** `hash` 是读到时的，别处改过就不覆盖；写之前会解析一遍，解析不了不写。 */
export const writePluginFile = (id: string, name: string, text: string, hash: string) =>
  invoke<{ hash: string }>("write_plugin_file", { id, name, text, hash });
