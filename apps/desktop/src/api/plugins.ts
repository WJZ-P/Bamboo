import { upload } from "./panel";
import { ApiError, type Text } from "./text";
import { invoke, listen, native } from "./transport";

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

/** 装不上的具体情况，界面照它拼句子；`detail` 是给作者看的英文原文。 / Why it does not load, in fields. */
export type PluginFacts =
  /** `plugin.toml` 写错了；看不出哪行哪项时是 null。 */
  | { kind: "manifest"; line: number | null; key: string | null }
  /**
   * 包的样子不对：`bundle` 几个插件的合集，`folder` 多包了一层文件夹，`nothing` 没有 plugin.toml 或者不是 zip，
   * `unsafe` 里面的文件名会写到外面去或互相盖掉，`huge` 解开太大或文件太多，`damaged` 文件坏了。
   */
  | { kind: "layout"; found: "bundle" | "folder" | "nothing" | "unsafe" | "huge" | "damaged" }
  /** 同一个插件用的是 `other` 这份（文件名）。包还没装时，说明它散装在文件夹里，要先删掉。 */
  | { kind: "duplicateId"; other: string; otherVersion: string }
  /** 插件要的接口和服务端的，例如 "1.4"、"1.3"。 */
  | { kind: "abi"; needs: string; host: string }
  /** 目标三元组。 / Target triples. */
  | { kind: "missingLibrary"; wanted: string; has: string[] }
  /** `system` 别的系统的或者不是库，`cpu` 别的 CPU，`entry` 没有插件入口，`glibc` 要更新的 glibc。 */
  | { kind: "badLibrary"; why: "system" | "cpu" | "entry" | "glibc"; found: string }
  /** `installed` 是盘上的版本；版本够还列在这里，是那个插件自己没装上。 */
  | {
      kind: "dependency";
      needs: { id: string; requirement: string; installed: string | null; off: boolean }[];
    }
  | { kind: "cycle"; ids: string[] };

/** 一个插件。字段和 `src-tauri` 的 `PluginView` 一一对应。 */
export interface PluginView {
  /** 在 `plugins/` 里的名字，例如 "shop-1.4.0.zip"。同一个 id 的几份、读不出 id 的坏包靠它区分，删除用它。 */
  file: string;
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
  /** 只有被跳过的有，自己关掉的、装载时自己报错的是 null。 */
  facts: PluginFacts | null;
  /** 包里有哪些平台的库（目标三元组）。 */
  targets: string[];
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
  /** 回调返回错误的次数。只是那几次没做成，插件还在跑；`wasm_host` 的含各组件的。 */
  errors: number;
  /** 最近一次出的错（英文原文），没有时为空。 */
  lastError: string;
  /** 最近一分钟里每刻占多少毫秒。没在跑时是 0。 */
  msPerTick: number;
  /** 登记了 `reload` 命令：改完配置可以用 {@link reloadPlugin} 马上生效。没在跑时是 false。 */
  canReload: boolean;
  /** 改过、重启后才算数的事。没在跑时是 null。手动拷进来、删掉的也算。 */
  pending: "install" | "update" | "remove" | "on" | "off" | null;
  /** `pending` 是 `update` 时，换上来的版本；`version` 仍是在跑的那个。 */
  pendingVersion: string | null;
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
  /** 没装上的（自己关掉的不算）加上出错停用的，导航上的数字用它。 */
  trouble: number;
  /**
   * `plugins/` 里放错的东西：Bukkit 的 jar、单独一个动态库、多包了一层的文件夹、该放进
   * `plugins/wasm_host/plugins/` 的组件（.wasm）。
   */
  strays: { file: string; why: "bukkit" | "library" | "folder" | "component" }[];
}

/** 运行时是装载结果，没运行时只读扫描 `plugins/`。 */
export const listPlugins = () => invoke<PluginsView>("list_plugins");

/** 选好了、还没装的包。看过再装。 / A chosen package, checked but not installed. */
export interface PluginDraft {
  /** 装它时用；半小时后作废。装不了的包已经删掉，这个没有用。 */
  token: string;
  /** 读不出来时是空的，下面几项也是。 */
  id: string;
  name: string;
  version: string;
  authors: string[];
  description: string;
  targets: string[];
  bytes: number;
  sha256: string;
  /** 在这台机器上装不上的原因；没有时是 null。 */
  problem: SkipReasonName | null;
  detail: string | null;
  facts: PluginFacts | null;
  /** 能不能装。只差前置插件（`problem` 是 `dependency`）的也能，前置接着装就行。 */
  installable: boolean;
  /** 会换掉现在装着的这个版本。 */
  replaces: string | null;
  /** 比装着的旧，是降级：旧版可能读不懂新版写过的配置和数据。 */
  downgrade: boolean;
  /** 还缺哪些前置插件。 */
  missing: string[];
  /** 装之前一定要给人看的安全提示，原样显示。 / Shown as it is before installing. */
  trust: Text;
}

/** 一个包最大这么多字节。 / The largest accepted package. */
export const MAX_PLUGIN_BYTES = 64 * 1024 * 1024;

/** 桌面端：弹系统的选文件窗口；没选是 null。 */
export const pickPlugin = () => native<PluginDraft | null>("pick_plugin");
/** 桌面端：文件拖到窗口上、松手了。路径留在后端，这里是第几个和名字。 / Files dragged onto the window. */
export const onDragged = (handler: (event: { over: boolean; files: [number: number, name: string][] }) => void) =>
  listen("bamboo://dragged", handler);
/** 桌面端：查一遍拖进来的第几个文件。 */
export const droppedPlugin = (number: number) => native<PluginDraft>("dropped_plugin", { number });
/** 网页面板：从浏览器上传一个包，最多 64 MB，同时最多两个。 */
export const uploadPlugin = async (file: File, progress: (sent: number) => void) => {
  // 太大的不用传：服务端中途断开时，浏览器只会说连接断了。
  // Not worth sending: when the server cuts it off, browsers only report a lost connection.
  if (file.size > MAX_PLUGIN_BYTES) {
    throw new ApiError({
      zh: "这个文件太大了，插件包最大 64 MB。",
      en: "This file is too large; a plugin package is 64 MB at most.",
    });
  }
  return upload<PluginDraft>("/upload", file, progress);
};
/**
 * 装上或换掉，重启后算数。换下来的旧包在 `plugins/.trash/` 里留 30 天。
 *
 * 网页面板要把管理令牌再输一次，放进 `key`；没输、输错会报错，登录还在，这个包还能接着装。
 * 桌面端不用 `key`，会弹系统的确认框，用户没答应时返回 null。
 *
 * On the web panel the user enters the panel's token once more as `key`; without it or with a wrong
 * one this fails, while the session and the package stay. The desktop shows a system dialog instead
 * and returns null when the user declines.
 */
export const installPlugin = (token: string, key?: string) =>
  invoke<PluginsView | null>("install_plugin", { token, key });
/** 停用或启用，重启后算数。插件的数据都留着。 */
export const setPlugin = (id: string, on: boolean) => invoke<PluginsView>("set_plugin", { id, on });
/**
 * 删掉 {@link PluginView.file} 这一份。`keepData` 是 false 时连 `plugins/<id>/` 里的配置和数据一起；
 * 删掉的都在 `plugins/.trash/` 里留 30 天。存在玩家、实体、区块存档里的记录删不掉。
 */
export const removePlugin = (file: string, keepData: boolean) =>
  invoke<PluginsView>("remove_plugin", { file, keepData });
/** 让插件重读配置，和在控制台打 `<id>:reload` 一样。 / Have a plugin read its config again. */
export const reloadPlugin = (id: string) =>
  invoke<{ ok: boolean; output: string[] }>("reload_plugin", { id });

export interface PluginFile {
  /** 相对插件自己的目录。 */
  name: string;
  bytes: number;
  /** 能在界面里改的配置（toml、json、yml、properties，256 KB 以内）。 */
  editable: boolean;
  /**
   * 保存前会不会检查写没写错。yml 是 false：能改，但是照原样存，编辑时要写明「这种文件不检查，写错了
   * 插件会读不出来」。 / Whether saving looks for mistakes. Say so in the editor when it does not.
   */
  checked: boolean;
}

export const pluginFiles = (id: string) => invoke<PluginFile[]>("plugin_files", { id });
export const readPluginFile = (id: string, name: string) =>
  invoke<{ text: string; hash: string }>("read_plugin_file", { id, name });
/**
 * `hash` 是读到时的，别处改过就不覆盖；写之前会解析一遍，解析不了不写，报错里有行号（`checked` 是 false 的不检查）。
 * 换行、BOM 和文件权限照原来的。
 */
export const writePluginFile = (id: string, name: string, text: string, hash: string) =>
  invoke<{ hash: string }>("write_plugin_file", { id, name, text, hash });
