/**
 * 假后端能演的场面和地址栏参数。冒烟测试、截图、样张都从这里取名字，不要在别处手写。
 * 这个文件不碰浏览器，Node 里也能直接引用。
 *
 *     sceneUrl("http://localhost:1420/", "lag", { lang: "en" }, "#/perf")
 *
 * What the fake backend can act out, and its address-bar parameters. Smoke tests and screenshots take
 * the names from here. Nothing in this file needs a browser.
 */
export const PARAMS = {
  /** 下面 {@link SCENES} 里的一个，等于一次给好几个参数；单独给的参数盖过它。 */
  scene: "scene",
  /** `running`（缺省）、`stopped`、`starting`、`stopping`。后两个停在半路不动。 */
  state: "state",
  /** 几个人在线，最多 1000。 */
  players: "players",
  /** `panel` 扮成网页面板，连接、登录、断线都走真的那一套。缺省是桌面窗口。 */
  host: "host",
  /** 要先输令牌才进得去（只有 `host=panel` 有）。令牌随便输，`wrong` 会被说成不对。 */
  login: "login",
  /** 开着几秒以后断线，断这么久（秒）再好（只有 `host=panel` 有）。`0` 是一直不好。 */
  offline: "offline",
  /** `zh`、`en`。 */
  lang: "lang",
  /** 正在卡：`mobs`、`machines`、`cpu`；刚卡过：`past`；一刻跑了很久没回来：`stuck`。 */
  lag: "lag",
  /** 上次停得不正常：`failed`、`unsaved`、`killed`。 */
  problem: "problem",
  /** 还没有世界，第一次开服。 */
  first: "first",
  /** 坏掉的东西：`settings` 设置文件写坏了，`world` 停着时存档读不出来。 */
  broken: "broken",
  /** 做什么会失败，用逗号隔开：`start`、`backup`、`restore`、`save`、`settings`、`say`、`plugin`；`all` 是全部。 */
  fail: "fail",
  /** `server.properties` 里有手写的注释。 */
  notes: "notes",
  /** 每个请求等这么多毫秒，缺省 40。 */
  slow: "slow",
  /** 有几个插件；`0` 是一个都没装。 */
  plugins: "plugins",
  /** 不自己进出人、不刷日志，时间也停住，截图时画面稳定。 */
  quiet: "quiet",
  /** 不给实况，看「没有新数据」的样子。 */
  silent: "silent",
  /** 有一处在有人来看之前就卡住了：上面的人只知道在哪个区块，血量那些都没有。常和 `lag=stuck` 一起。 */
  blind: "blind",
  /** 每秒多灌这么多行日志。 */
  flood: "flood",
  /** 开场的日志级别：`debug`、`trace`。 */
  loglevel: "loglevel",
  /** 世界几点，0–23999。 */
  time: "time",
  /** `clear`、`rain`、`thunder`。 */
  weather: "weather",
  /** 正在做的事：`backup`。 */
  job: "job",
  /** 扮成哪个系统：`windows`、`macos`、`linux`。 */
  os: "os",
} as const;

export type Param = keyof typeof PARAMS;
export type Params = Partial<Record<Param, string>>;

export const SCENES = {
  /** 平常开着，几个人在玩。 */
  running: { state: "running", players: "9" },
  /** 开着，一个人都没有。 */
  empty: { state: "running", players: "0" },
  /** 有一处怪物太多，那边慢了。 */
  lag: { state: "running", players: "9", lag: "mobs" },
  /** 别的程序把 CPU 占满了，整台都慢。 */
  busy: { state: "running", players: "9", lag: "cpu" },
  /** 一个岛一刻跑了好多秒还没回来。 */
  stuck: { state: "running", players: "9", lag: "stuck" },
  /** 开着，但是三秒多没有新数据。 */
  silent: { state: "running", players: "9", silent: "1" },
  /** 没开服。 */
  stopped: { state: "stopped" },
  /** 正在开。 */
  starting: { state: "starting" },
  /** 正在存盘。 */
  stopping: { state: "stopping" },
  /** 头一次打开，什么都还没有。 */
  first: { state: "stopped", first: "1" },
  /** 上次出错自己停了。 */
  crashed: { state: "stopped", problem: "failed" },
  /** 上次没存完。 */
  unsaved: { state: "stopped", problem: "unsaved" },
  /** 上次进程被杀掉、断电。 */
  killed: { state: "stopped", problem: "killed" },
  /** 设置文件写坏了，读不了。 */
  broken: { state: "stopped", broken: "settings" },
  /** 存档读不出来。 */
  lost: { state: "stopped", broken: "world" },
  /** 几十人。 */
  crowd: { state: "running", players: "60" },
  /** 几百人。 */
  packed: { state: "running", players: "300" },
  /** 正在备份。 */
  backup: { state: "running", players: "9", job: "backup" },
  /** 网页面板。 */
  panel: { state: "running", players: "9", host: "panel" },
  /** 网页面板，还没登录。 */
  login: { state: "running", players: "9", host: "panel", login: "1" },
  /** 网页面板断线，好不了。 */
  offline: { state: "running", players: "9", host: "panel", offline: "0" },
  /** 网页面板断线几秒又好了，中间有人进出。 */
  reconnect: { state: "running", players: "9", host: "panel", offline: "6" },
} as const satisfies Record<string, Params>;

export type Scene = keyof typeof SCENES;

/** 地址栏里的参数，场面里带的先铺上。 */
export function readParams(search: string): Params {
  const given = Object.fromEntries(new URLSearchParams(search)) as Params;
  const scene: Params = SCENES[(given.scene ?? "running") as Scene] ?? SCENES.running;
  return { ...scene, ...given };
}

/** 摆好一个场面的地址。`hash` 是页面，例如 `#/players`。截图默认不自己动，要看动的给 `quiet: ""`。 */
export function sceneUrl(base: string, scene: Scene, more: Params = {}, hash = "#/home") {
  // `host` 在页面很早就要看，得明写在地址里。 / `host` is read before the scene is, so spell it out.
  const params: Params = { scene, ...("host" in SCENES[scene] && { host: "panel" }), quiet: "1", ...more };
  const shown = Object.entries(params).filter(([, value]) => value !== "");
  return `${base}?${new URLSearchParams(shown)}${hash}`;
}
