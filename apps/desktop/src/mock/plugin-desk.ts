import type { PluginDraft, PluginFile, PluginsView, PluginView } from "../api";
import { pluginOf, pluginsView } from "./plugins";
import { me, running } from "./server";
import { remember } from "./timeline";
import { fails, number, params, refuse, sleep } from "./stage";

const DIRECTORY = "/Users/steve/Library/Application Support/com.wjz.bamboo/server/plugins";

/** 盘上的样子和原来的比改了什么。 */
interface Disk {
  /** 停用着；没写就照原来的。 */
  off?: boolean;
  removed?: boolean;
  /** 换上来的版本。 */
  version?: string;
}
let disk = new Map<string, Disk>();
/** 这次开服时盘上的样子，在跑的照它。 */
let loaded = new Map<string, Disk>();
/** 后来装的，和它是什么时候进来的。 */
const added: PluginView[] = [];
let known = new Set<string>();
let generation = 0;
let ran = running();
const change = (file: string, next: Disk) => disk.set(file, { ...disk.get(file), ...next });

export function view(): PluginsView {
  // 重启过了，改动就算数了。 / A restart puts the changes into effect.
  if (running() !== ran) {
    ran = running();
    if (ran) generation += 1;
    loaded = new Map(disk);
    known = new Set(added.map(({ file }) => file));
  }
  const base = pluginsView(DIRECTORY, ran, generation, params.first ? 0 : number("plugins", -1));
  const plugins = [...added, ...base.plugins].flatMap((plugin): PluginView[] => {
    const now = disk.get(plugin.file) ?? {};
    const used = ran ? loaded.get(plugin.file) ?? {} : now;
    if (used.removed) return [];
    const wasOff = plugin.reason === "turnedOff";
    const off = used.off ?? wasOff;
    const fresh = ran && added.includes(plugin) && !known.has(plugin.file);
    const shown: PluginView = {
      ...plugin,
      version: used.version ?? plugin.version,
      ...(off ? { state: "skipped", reason: "turnedOff", detail: null, facts: null, commands: [], errors: 0, lastError: "" }
        : wasOff || plugin.state === "ready" ? { state: ran && !fresh ? "enabled" : "ready", reason: null } : {}),
    };
    if (!ran) return [shown];
    if (fresh) return now.removed ? [] : [{ ...shown, pending: "install" }];
    if (now.removed) return [{ ...shown, pending: "remove" }];
    if (now.version !== used.version) return [{ ...shown, pending: "update", pendingVersion: now.version ?? null }];
    if ((now.off ?? wasOff) !== off) return [{ ...shown, pending: off ? "on" : "off" }];
    return [shown];
  });
  return {
    ...base,
    plugins,
    restartNeeded: plugins.some((plugin) => plugin.pending),
    trouble: plugins.filter(({ state, reason }) => state === "disabled" || (state === "skipped" && reason !== "turnedOff")).length,
  };
}

const drafts = new Map<string, PluginDraft>();
/**
 * 按文件名演：`shops-0.5.0.zip` 换掉装着的，`shops-0.1.0.zip` 是降级，名字没见过的是新装，`needs-` 开头的缺前置，
 * `windows-` 开头的不是给这台的，不是 zip 的装不了。 / The file name picks what to act out.
 */
export function draftOf(file: string, bytes: number): PluginDraft {
  const [, id = "", version = "1.0.0"] = /^([a-z_-]+?)(?:-(\d[\d.]*))?\.zip$/.exec(file) ?? [];
  const bad = fails("plugin") || !id;
  const other = id.startsWith("windows");
  const needs = id.startsWith("needs");
  const old = bad ? undefined : view().plugins.find((each) => each.id === id && each.state !== "skipped");
  const draft: PluginDraft = {
    token: `draft-${drafts.size + 1}`,
    id: bad ? "" : id,
    name: bad ? "" : old?.name ?? id.replace(/(^|-)([a-z])/g, (_, gap: string, letter: string) => (gap && " ") + letter.toUpperCase()),
    version: bad ? "" : version,
    authors: bad ? [] : old?.authors ?? ["Lantern_Lu"],
    description: bad ? "" : old?.description ?? "天黑以后自动给出生点附近点上灯笼。",
    targets: bad ? [] : [other ? "x86_64-pc-windows-msvc" : "aarch64-apple-darwin"],
    bytes,
    sha256: "9f86d081884c7d659a2feaa0c55ad015a3bf4f1b2b0b822cd15d6c15b0f00a08",
    problem: bad ? "manifest" : other ? "missingLibrary" : needs ? "dependency" : null,
    detail: bad ? `${file}: no plugin.toml in the package` : other ? "missing library for aarch64-apple-darwin" : null,
    facts: bad ? { kind: "layout", found: "nothing" }
      : other ? { kind: "missingLibrary", wanted: "aarch64-apple-darwin", has: ["x86_64-pc-windows-msvc"] }
      : needs ? { kind: "dependency", needs: [{ id: "mail", requirement: "^1.2", installed: null, off: false }] } : null,
    installable: !bad && !other,
    replaces: old?.version ?? null,
    downgrade: Boolean(old && old.version.localeCompare(version, undefined, { numeric: true }) > 0),
    missing: needs ? ["mail"] : [],
    trust: {
      zh: "插件是在服务器里直接运行的程序，能读写这台电脑上的文件。只装你信得过的人做的。",
      en: "A plugin is a program that runs inside the server and can read and change files on this computer. Only install ones from people you trust.",
    },
  };
  drafts.set(draft.token, draft);
  return draft;
}

const FILES: Record<string, string> = {
  "config.toml": '# 每天登录送多少\ndaily = 50\n\n[shop]\ntax = 0.05\nname = "竹林商店"\n',
  "messages.yml": "prefix: '&a[金币]'\npaid: '你付给 {player} {amount} 金币'\n",
};
const hashOf = (text: string) => `h${text.length}-${[...text].reduce((sum, char) => (sum * 31 + char.charCodeAt(0)) | 0, 7)}`;
const plugin = (file: string) => {
  const found = view().plugins.find((each) => each.file === file || each.id === file);
  if (!found) throw refuse("没有这个插件了，列表已经变了。", "That plugin is gone; the list has changed.");
  return found;
};

export const plugins = {
  list_plugins: view,
  async install_plugin({ token, key }: { token: string; key?: string }) {
    const draft = drafts.get(token);
    if (!draft) throw refuse("这个包放太久，已经收走了，再选一次。", "This package has expired. Choose it again.");
    if (params.host === "panel" && (!key || key === "wrong")) throw refuse("令牌不对，再输一次。", "Wrong token. Enter it again.");
    await sleep(500);
    drafts.delete(token);
    const old = view().plugins.find((each) => each.id === draft.id && each.state !== "skipped");
    if (old) change(old.file, { version: draft.version, removed: false });
    else {
      const { id, name, version, authors, description, targets } = draft;
      added.unshift(pluginOf(DIRECTORY, id, {
        name, version, authors, description, targets, state: "ready",
        source: { kind: "archive", path: `${DIRECTORY}/${id}.zip`, target: targets[0] },
      }));
    }
    remember({ kind: "plugin", by: me(), plugin: draft.id, what: old ? "updated" : "installed", detail: old ? `${old.version} → ${draft.version}` : draft.version });
    return view();
  },
  set_plugin({ id, on }: { id: string; on: boolean }) {
    change(plugin(id).file, { off: !on });
    remember({ kind: "plugin", by: me(), plugin: id, what: on ? "on" : "off", detail: null });
    return view();
  },
  remove_plugin({ file }: { file: string; keepData: boolean }) {
    const { id, version } = plugin(file);
    change(file, { removed: true });
    remember({ kind: "plugin", by: me(), plugin: id, what: "removed", detail: version });
    return view();
  },
  plugin_files({ id }: { id: string }): PluginFile[] {
    plugin(id);
    return [
      ...Object.entries(FILES).map(([name, text]) => ({ name, bytes: text.length, editable: true, checked: !name.endsWith(".yml") })),
      { name: "data/balances.db", bytes: 418_000, editable: false, checked: false },
    ];
  },
  read_plugin_file({ name }: { id: string; name: string }) {
    const text = FILES[name];
    if (text === undefined) throw refuse("没有这个文件。", "There is no such file.");
    return { text, hash: hashOf(text) };
  },
  write_plugin_file({ name, text, hash }: { id: string; name: string; text: string; hash: string }) {
    if (hash !== hashOf(FILES[name])) throw refuse("别处已经改过这个文件，先重新打开再改。", "This file was changed elsewhere. Open it again first.");
    const lines = text.split("\n");
    const broken = lines.findIndex((line) => name.endsWith(".toml") && line.trim() && !/^\s*(#|\[|[\w.-]+\s*=\s*\S)/.test(line));
    if (broken >= 0) throw refuse(`第 ${broken + 1} 行写错了，没有保存。`, `Line ${broken + 1} is wrong; nothing was saved.`);
    FILES[name] = text;
    return { hash: hashOf(text) };
  },
  reload_plugin: ({ id }: { id: string }) => ({ ok: true, output: [`[${id}] config reloaded`] }),
};
