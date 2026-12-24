import type { ServerSettings } from "../api";
import type { Text } from "../api/text";
import { L, t } from "../i18n/language.ts";
import { SETTING_NAMES, type NamedSetting } from "./names.ts";

/**
 * 设置页上每一项的声明：在哪一类、什么控件、说明、上下限。名字在 `names.ts`。
 *
 * 加一个服务端选项时，这里加一条，Rust 侧 `settings.rs` 的 `ServerSettings` 加一个字段，页面本身不用改。
 * 数值范围要和 `settings.rs` 里 `validate` 的边界对上：这边只负责提示，真正拦住非法值的是 Rust 那一侧。
 *
 * What the settings page knows of each setting; names are in `names.ts`. Bounds match `validate` in
 * `settings.rs`, which is what really refuses a bad value.
 */
export const GROUPS = [
  { id: "basic", title: L("名字和介绍", "Name and description"), icon: "sign", note: L("朋友在服务器列表里看到什么，填什么地址", "What friends see in their server list, and the address they use") },
  { id: "join", title: L("谁能进来", "Who can join"), icon: "shield", note: L("白名单、正版验证", "Whitelist and account checks") },
  { id: "play", title: L("怎么玩", "Gameplay"), icon: "sword", note: L("难度、游戏模式、出生点保护、挂机", "Difficulty, game mode, spawn protection, idling") },
  { id: "world", title: L("世界", "World"), icon: "grass", note: L("开哪个世界，新世界长什么样", "Which world runs, and how new ones are made") },
  { id: "network", title: L("网络", "Network"), icon: "signal", note: L("端口、代理转发、连接限制", "Port, proxy forwarding, connection limits") },
  { id: "performance", title: L("性能和日志", "Performance and logs"), icon: "bolt", note: L("看多远、动多远、用几个线程、日志写多细", "Distances, threads and how much is logged") },
  { id: "backup", title: L("自动备份", "Automatic backups"), icon: "chest", note: L("隔多久一次，留几份", "How often, and how many to keep") },
] as const;

export type GroupId = (typeof GROUPS)[number]["id"];

/** 一类里再分的小节。`rare` 是平常不用动的，先收起来。 / `rare` ones start folded. */
export const PARTS = {
  fresh: { title: L("只对新世界", "For new worlds only"), note: L("现在的世界不受影响。想用上，先在上面换一个没用过的世界名字。", "The current world stays as it is. To use these, first give the world a name that is not taken yet."), rare: false },
  proxy: { title: L("代理转发", "Proxy forwarding"), note: L("前面架了 Velocity、BungeeCord 才用。开之前先用防火墙挡住外面直接连进来的，不然谁都能冒充别人。", "Only behind Velocity or BungeeCord. Block direct connections with a firewall first, or anyone can pose as anyone."), rare: false },
  guard: { title: L("连接限制，平常不用动", "Connection limits, best left alone"), note: null, rare: true },
  far: { title: L("远处的生物", "Mobs far away"), note: L("离所有玩家都远的生物少动一点，省下来的给近处的。填 0 就和官方一样，不省。", "Mobs far from every player do less, which leaves more for those nearby. 0 behaves like the official server."), rare: false },
  threads: { title: L("线程，平常不用动", "Threads, best left alone"), note: null, rare: true },
  log: { title: L("日志", "Logs"), note: null, rare: false },
} as const satisfies Record<string, { title: Text; note: Text | null; rare: boolean }>;

export type PartId = keyof typeof PARTS;

/**
 * 什么时候用得上：开着服当场生效、要重启、只对新建的世界。只用来提前告诉人，真的生效了哪些看保存的回答。
 * When a change is taken up. A forecast for the reader; saving tells what really happened.
 */
export type Effect = "now" | "restart" | "new";

/** 值的类型是 `T` 的那些设置项。 */
type KeysOf<T> = {
  [K in NamedSetting]: ServerSettings[K] extends T ? K : never;
}[NamedSetting];

interface Common<K extends NamedSetting> {
  key: K;
  group: GroupId;
  part?: PartId;
  /** 这一项是什么，填了会怎样。 */
  hint: Text;
  /** 对应的配置文件里的键名。 */
  fileKey: string;
  effect: Effect;
  /** 额外的校验，返回哪里不对。整份草稿都给进来，可以跨项检查。 */
  validate?: (draft: ServerSettings) => Text | null;
  /** 校验没过时一下就能改好的办法。 / One press that sorts out what `validate` found. */
  remedy?: { label: Text; edits: Partial<ServerSettings> };
  /** 现在用不上这一项，灰掉，写上为什么。 */
  unused?: (draft: ServerSettings) => Text | null;
}

type Words<K extends NamedSetting> = Common<K> & {
  maxLength?: number;
  placeholder?: Text;
  /** 地址、种子这类要逐字核对的。 */
  mono?: boolean;
};
type Numeric<K extends NamedSetting> = Common<K> & {
  min: number;
  max: number;
  unit?: Text;
  /** 填 `at` 有特别的意思。 / What one special value means. */
  special?: { at: number; means: Text };
};

export type TextField = Words<KeysOf<string>> & { control: "text" };
export type AreaField = Words<KeysOf<string>> & { control: "area" };
export type PasswordField = Words<KeysOf<string>> & { control: "password" };
export type NumberField = Numeric<KeysOf<number>> & { control: "number" };
export type SliderField = Numeric<KeysOf<number>> & { control: "slider" };
export type ToggleField = Common<KeysOf<boolean>> & { control: "toggle" };

/** 值是「几个固定字符串之一」的设置项。种子、地址这种能填任意文字的不在里面。 */
type ChoiceKey = {
  [K in NamedSetting]: ServerSettings[K] extends string ? (string extends ServerSettings[K] ? never : K) : never;
}[NamedSetting];

export type SelectField = {
  [K in ChoiceKey]: Common<K> & {
    control: "select";
    options: readonly { value: ServerSettings[K]; label: Text; note?: Text }[];
  };
}[ChoiceKey];

export type SettingField = TextField | AreaField | PasswordField | NumberField | SliderField | SelectField | ToggleField;

/** 心跳必须留出余量：客户端 30 秒收不到任何字节就自己断开。 */
const MAX_KEEP_ALIVE_SECONDS = 29;
/** 帧长度上限是 2 MiB 差一字节，阈值到了这里就等于永远不压缩。 */
const MAX_COMPRESSION_THRESHOLD = 2_097_151;
/** 官方配置里整数键的上限，Java 的 `int`。 */
const MAX_INT = 2_147_483_647;
/** 下面几个和 `settings.rs` 里同名的一致。 / As in `settings.rs`. */
const MAX_SIMULATION_DISTANCE = 32;
const MAX_ENTITY_THREADS = 256;
const MAX_ENTITY_COLLISIONS = 4096;
const MAX_MOB_DISTANCE = 4096;
const MAX_CHUNK_WORKER_THREADS = 64;
const MAX_ADDRESS = 260;

const CHUNKS = L("区块", "chunks");
const BLOCKS = L("格", "blocks");
const SECONDS = L("秒", "s");
const BOTH_CHECK = L(
  "正版验证和代理转发不能一起开：身份已经由代理验过了。",
  "Online mode and proxy forwarding cannot both be on: the proxy already checks who players are.",
);
const checkedTwice = (draft: ServerSettings) => (draft.onlineMode && draft.forwarding !== "off" ? BOTH_CHECK : null);

export const FIELDS: readonly SettingField[] = [
  {
    key: "motd", group: "basic", fileKey: "motd", effect: "now", control: "area",
    hint: L("朋友在「多人游戏」里看到的那两行。第一行也当服务器的名字用。", "The two lines friends see in their server list. The first also names the server here."),
  },
  {
    key: "publicAddress", group: "basic", fileKey: "public_address", effect: "now", control: "text", mono: true,
    placeholder: L("play.example.com", "play.example.com"),
    hint: L("外地的朋友填的域名或公网 IP，端口不是 25565 要带上。只用来显示和复制；空着就给他们看局域网地址。", "The domain or public IP that friends elsewhere type in, with the port unless it is 25565. Only shown and copied; when empty the local network address is shown."),
    validate: ({ publicAddress }) =>
      /\s/.test(publicAddress.trim()) || [...publicAddress].length > MAX_ADDRESS
        ? L("只填一个域名或 IP，可以带端口，中间不能有空格。", "One domain or IP with an optional port, without spaces.")
        : null,
  },
  {
    key: "maxPlayers", group: "basic", fileKey: "max-players", effect: "now", control: "number", min: 1, max: 4_294_967_295,
    unit: L("人", "players"),
    hint: L("满了以后别人就进不来。", "Nobody else can join once it is full."),
  },
  {
    key: "whiteList", group: "join", fileKey: "white-list", effect: "now", control: "toggle",
    hint: L("开了以后只有名单里的人和管理员能进来，名单是空的就谁也进不来。", "Only the people on the list and operators can join. With an empty list, nobody can."),
  },
  {
    key: "onlineMode", group: "join", fileKey: "online-mode", effect: "restart", control: "toggle",
    hint: L("进来时向微软核对账号，要能上外网。关了以后没有正版的人也能进，但谁都能冒用别人的名字，最好把白名单也开上。", "Checks accounts with Microsoft, which needs internet access. Turned off, people without a paid account can join, but anyone can use anyone's name, so turn on the whitelist too."),
    validate: checkedTwice,
    remedy: { label: L("关掉代理转发", "Turn off forwarding"), edits: { forwarding: "off" } },
  },
  {
    key: "enforceSecureProfile", group: "join", fileKey: "enforce-secure-profile", effect: "restart", control: "toggle",
    unused: ({ onlineMode }) => (onlineMode ? null : L("要先开正版验证。", "Needs online mode.")),
    hint: L("聊天要带微软的签名，冒名说话会被拒绝。个别改版客户端会因此说不了话。", "Chat must carry Microsoft's signature, so nobody can speak as someone else. Some modified clients cannot chat with this on."),
  },
  {
    key: "preventProxyConnections", group: "join", fileKey: "prevent-proxy-connections", effect: "restart", control: "toggle",
    unused: ({ onlineMode }) => (onlineMode ? null : L("要先开正版验证。", "Needs online mode.")),
    hint: L("登录账号和连进来的 IP 不一样就拒绝。开着 VPN、加速器的朋友可能进不来。", "Refuses players whose sign-in came from another IP. Friends using a VPN may not get in."),
  },
  {
    key: "difficulty", group: "play", fileKey: "difficulty", effect: "now", control: "select",
    options: [
      { value: "peaceful", label: L("和平", "Peaceful"), note: L("没有怪物，不会饿", "No monsters, no hunger") },
      { value: "easy", label: L("简单", "Easy") },
      { value: "normal", label: L("普通", "Normal") },
      { value: "hard", label: L("困难", "Hard"), note: L("会饿死，僵尸能砸门", "Hunger can kill, zombies break doors") },
    ],
    hint: L("每次开服都照这里来，用命令改过的也会变回这个。极限模式的世界一直是困难。", "Applied at every start, over whatever a command set. Hardcore worlds stay on hard."),
  },
  {
    key: "gameMode", group: "play", fileKey: "gamemode", effect: "now", control: "select",
    options: [
      { value: "survival", label: L("生存", "Survival") },
      { value: "creative", label: L("创造", "Creative") },
      { value: "adventure", label: L("冒险", "Adventure") },
      { value: "spectator", label: L("旁观", "Spectator") },
    ],
    hint: L("第一次来的人用这个模式。来过的人还是原来的，要改就去玩家页，或者打开下面这一项。", "For people joining for the first time. Others keep theirs: change it on the players page or turn on the next one."),
  },
  {
    key: "forceGameMode", group: "play", fileKey: "force-gamemode", effect: "now", control: "toggle",
    hint: L("所有人每次进来都变成上面的模式，管理员也一样。", "Everyone gets the mode above each time they join, operators too."),
  },
  {
    key: "spawnProtection", group: "play", fileKey: "spawn-protection", effect: "now", control: "number", min: 0, max: MAX_INT,
    unit: BLOCKS, special: { at: 0, means: L("不保护", "no protection") },
    hint: L("离出生点这么近的方块只有管理员能动。一个管理员都没有时不保护。", "Only operators can change blocks this close to spawn. Without any operator nothing is protected."),
  },
  {
    key: "allowFlight", group: "play", fileKey: "allow-flight", effect: "now", control: "toggle",
    hint: L("关着的时候，生存模式里悬空 4 秒以上会被请出去，有时会误伤卡住的人。开了只是不请出去，不会让人飞起来。", "While off, survival players hovering for over 4 seconds are kicked, which sometimes hits people who merely lag. Turning it on does not let anyone fly."),
  },
  {
    key: "playerIdleTimeout", group: "play", fileKey: "player-idle-timeout", effect: "now", control: "number", min: 0, max: MAX_INT,
    unit: L("分钟", "min"), special: { at: 0, means: L("不管", "never") },
    hint: L("这么久一动不动就请出去。", "Players who do nothing for this long are kicked."),
  },
  {
    key: "levelName", group: "world", fileKey: "level-name", effect: "restart", control: "text", maxLength: 80, mono: true,
    hint: L("世界存在服务器目录里同名的文件夹。写别的名字就是换一个世界，没有就新建；原来的还留在原处。", "The world lives in the folder of this name in the server directory. Another name means another world, made if missing; the old one stays where it is."),
    validate: ({ levelName }) => {
      if (!levelName.trim()) return L("世界总要有个名字。", "The world needs a name.");
      return /[/\\]/.test(levelName) ? L("名字里不能有斜杠。", "The name cannot contain slashes.") : null;
    },
  },
  {
    key: "levelSeed", group: "world", part: "fresh", fileKey: "level-seed", effect: "new", control: "text", mono: true,
    placeholder: L("空着就随机", "Random when empty"),
    hint: L("同一个种子长出来的地形一样。数字、文字都行。", "The same seed grows the same land. Numbers or words."),
  },
  {
    key: "levelType", group: "world", part: "fresh", fileKey: "level-type", effect: "new", control: "select",
    options: [
      { value: "normal", label: L("普通", "Normal") },
      { value: "flat", label: L("超平坦", "Superflat") },
      { value: "largeBiomes", label: L("巨型生物群系", "Large biomes") },
      { value: "amplified", label: L("放大化", "Amplified"), note: L("山特别高，很吃性能", "Huge mountains, heavy on the machine") },
    ],
    hint: L("地形是什么样。", "What the land looks like."),
  },
  {
    key: "generatorSettings", group: "world", part: "fresh", fileKey: "generator-settings", effect: "new", control: "area", mono: true,
    unused: ({ levelType }) => (levelType === "flat" ? null : L("世界类型是超平坦才用得上。", "Only used by superflat worlds.")),
    hint: L("一段 JSON：layers 从下往上写每一层，biome 是生物群系。空着用缺省的。", "JSON: layers from the bottom up and a biome. Empty uses the default."),
    validate: ({ levelType, generatorSettings }) => {
      if (levelType !== "flat" || !generatorSettings.trim()) return null;
      try {
        const parsed: unknown = JSON.parse(generatorSettings);
        if (typeof parsed === "object" && parsed !== null && !Array.isArray(parsed)) return null;
      } catch {
        // 和不是对象的一样说。 / Same answer as for anything but an object.
      }
      return L("这不是一段完整的 JSON，看看括号和引号是不是成对。", "This is not a complete JSON object. Check that brackets and quotes pair up.");
    },
  },
  {
    key: "generateStructures", group: "world", part: "fresh", fileKey: "generate-structures", effect: "new", control: "toggle",
    hint: L("村庄、要塞、神殿这些。", "Villages, strongholds, temples and so on."),
  },
  {
    key: "hardcore", group: "world", part: "fresh", fileKey: "hardcore", effect: "new", control: "toggle",
    hint: L("只有一条命，死了只能旁观，难度一直是困难。", "One life: the dead can only watch, and the difficulty stays on hard."),
  },
  {
    key: "port", group: "network", fileKey: "server-port", effect: "restart", control: "number", min: 1, max: 65535,
    hint: L("一般不用改。被别的程序占了，或者一台电脑开几个服时才换；换了以后朋友的地址后面要带上它。", "Rarely needs changing, unless another program holds it or one computer runs several servers. Friends must then add it to the address."),
  },
  {
    key: "host", group: "network", fileKey: "server-ip", effect: "restart", control: "text", mono: true,
    hint: L("0.0.0.0 是谁都能连，127.0.0.1 是只有这台电脑能连。公网 IP 和域名不填在这里。", "0.0.0.0 lets everyone connect, 127.0.0.1 only this computer. A public IP or domain does not go here."),
    validate: ({ host }) => (host.trim() ? null : L("监听地址不能空着，不知道填什么就填 0.0.0.0。", "This cannot be empty. When in doubt, use 0.0.0.0.")),
  },
  {
    key: "forwarding", group: "network", part: "proxy", fileKey: "forwarding", effect: "restart", control: "select",
    options: [
      { value: "off", label: L("不用", "Off") },
      { value: "legacy", label: L("BungeeCord 旧式", "BungeeCord (legacy)"), note: L("不验签名，一定要有防火墙", "Unsigned, so a firewall is a must") },
      { value: "modern", label: L("Velocity 现代", "Velocity (modern)"), note: L("带签名，要填密钥", "Signed, needs the secret") },
    ],
    hint: L("和代理那边选一样的。", "Pick the same as on the proxy."),
    validate: checkedTwice,
    remedy: { label: L("关掉正版验证", "Turn off online mode"), edits: { onlineMode: false } },
  },
  {
    key: "forwardingSecret", group: "network", part: "proxy", fileKey: "forwarding_secret", effect: "restart", control: "password",
    unused: ({ forwarding }) => (forwarding === "modern" ? null : L("Velocity 现代转发才用得上。", "Only used by Velocity's modern forwarding.")),
    hint: L("代理目录里 forwarding.secret 文件的内容。", "What the proxy's forwarding.secret file says."),
    validate: ({ forwarding, forwardingSecret }) =>
      forwarding === "modern" && !forwardingSecret ? L("现代转发一定要填密钥。", "Modern forwarding needs its secret.") : null,
  },
  {
    key: "compressionThreshold", group: "network", part: "guard", fileKey: "network-compression-threshold", effect: "restart", control: "number",
    min: -1, max: MAX_COMPRESSION_THRESHOLD, unit: L("字节", "bytes"), special: { at: -1, means: L("不压缩", "no compression") },
    hint: L("比这大的数据才压缩。调大省处理器，调小省流量。", "Only data larger than this is compressed. Higher saves CPU, lower saves bandwidth."),
  },
  {
    key: "keepAliveSeconds", group: "network", part: "guard", fileKey: "keep_alive_seconds", effect: "restart", control: "number",
    min: 1, max: MAX_KEEP_ALIVE_SECONDS, unit: SECONDS,
    hint: L("隔这么久问一次对方还在不在，下一次问的时候还没回话就断开。", "How often players are asked whether they are still there. No answer by the next time disconnects them."),
  },
  {
    key: "prePlayTimeoutSeconds", group: "network", part: "guard", fileKey: "pre_play_timeout_seconds", effect: "restart", control: "number",
    min: 1, max: 3600, unit: SECONDS,
    hint: L("从连上到进到世界里最多等这么久。", "The longest anyone may take from connecting to being in the world."),
  },
  {
    key: "maxPrePlayConnections", group: "network", part: "guard", fileKey: "max_pre_play_connections", effect: "restart", control: "number",
    min: 1, max: 1_000_000,
    hint: L("同时在排队进来的连接最多这么多，防着有人用一大堆连接占满服务器。", "How many connections may be on their way in at once, against floods of them."),
  },
  {
    key: "viewDistance", group: "performance", fileKey: "view-distance", effect: "now", control: "slider", min: 2, max: 32, unit: CHUNKS,
    hint: L("能看多远。调大了走路和进服都要多传不少地形。", "How far players see. Larger means much more terrain to send."),
  },
  {
    key: "simulationDistance", group: "performance", fileKey: "simulation-distance", effect: "now", control: "slider",
    min: 0, max: MAX_SIMULATION_DISTANCE, unit: CHUNKS,
    hint: L("玩家周围这么远以内，生物、庄稼和机器才会动。卡的时候先调小它；比视距大没有用。", "Mobs, crops and machines only run this close to players. Lower it first when the server is slow; more than the view distance does nothing."),
  },
  {
    key: "mobThrottleDistance", group: "performance", part: "far", fileKey: "mob_throttle_distance", effect: "restart", control: "number",
    min: 0, max: MAX_MOB_DISTANCE, unit: BLOCKS, special: { at: 0, means: L("不降频", "never") },
    hint: L("比这远的生物想事情慢一点，走路照常。", "Mobs farther than this think less often and still walk normally."),
  },
  {
    key: "mobSleepDistance", group: "performance", part: "far", fileKey: "mob_sleep_distance", effect: "restart", control: "number",
    min: 0, max: MAX_MOB_DISTANCE, unit: BLOCKS, special: { at: 0, means: L("不休眠", "never") },
    hint: L("比这远的生物几乎不动，远处的刷怪塔会变慢。", "Mobs farther than this hardly move, which slows distant mob farms."),
  },
  {
    key: "maxEntityCollisions", group: "performance", part: "far", fileKey: "max_entity_collisions", effect: "restart", control: "number",
    min: 0, max: MAX_ENTITY_COLLISIONS, unit: L("次", "pushes"), special: { at: 0, means: L("不限", "no limit") },
    hint: L("一只生物一刻最多被推几下。挤成一堆的牧场靠它不卡，挤死的规则不变。", "How often one mob is pushed per tick. Keeps crowded farms fast; mobs still suffocate by the usual rule."),
  },
  {
    key: "spawnPerPlayerCap", group: "performance", part: "far", fileKey: "spawn_per_player_cap", effect: "restart", control: "toggle",
    hint: L("每个人身边都有自己的一份怪，不会全刷在一个人那里。", "Everyone gets their own share of monsters instead of one player drawing them all."),
  },
  {
    key: "entityThreads", group: "performance", part: "threads", fileKey: "entity_threads", effect: "restart", control: "number",
    min: 0, max: MAX_ENTITY_THREADS, unit: L("个", "threads"), special: { at: 0, means: L("自动", "automatic") },
    hint: L("算生物用几个线程，1 是不并行。", "Threads for mobs; 1 means one after another."),
  },
  {
    key: "chunkWorkerThreads", group: "performance", part: "threads", fileKey: "chunk_worker_threads", effect: "restart", control: "number",
    min: 0, max: MAX_CHUNK_WORKER_THREADS, unit: L("个", "threads"), special: { at: 0, means: L("自动", "automatic") },
    hint: L("生成、读取和保存地形用几个线程。", "Threads that generate, load and save terrain."),
  },
  {
    key: "logLevel", group: "performance", part: "log", fileKey: "log_level", effect: "restart", control: "select",
    options: [
      { value: "error", label: L("只记错误", "Errors only") },
      { value: "warn", label: L("警告和错误", "Warnings and errors") },
      { value: "info", label: L("平常", "Normal") },
      { value: "debug", label: L("详细", "Detailed (debug)"), note: L("查问题时用，日志会多很多", "For tracking down problems; logs grow a lot") },
      { value: "trace", label: L("全部", "Everything (trace)"), note: L("非常多，会变慢", "A flood, and slower") },
    ],
    hint: L("控制台和 logs/latest.log 写多细。设了 RUST_LOG 环境变量的话听它的。", "How much goes to the console and logs/latest.log. The RUST_LOG environment variable wins over this."),
  },
  {
    key: "backupIntervalHours", group: "backup", fileKey: "backup_interval_hours", effect: "restart", control: "number", min: 0, max: 720,
    unit: L("小时", "h"), special: { at: 0, means: L("不自动备份", "no automatic backups") },
    hint: L("开着服时隔这么久备份一次，不影响玩。这段时间没人玩过就跳过。", "Backs up this often while running, without disturbing play. Skipped when nobody has played since."),
  },
  {
    key: "backupKeep", group: "backup", fileKey: "backup_keep", effect: "restart", control: "number", min: 1, max: 50, unit: L("份", "backups"),
    hint: L("多了就从最旧的自动备份删起，自己手动做的不会删。", "Beyond this the oldest automatic one goes. Backups made by hand are never deleted."),
  },
];

export const fieldOf = (key: string) => FIELDS.find((field) => field.key === key);
export const nameOf = (field: SettingField) => t(SETTING_NAMES[field.key]);

/** 一项哪里不对，没有问题时是 null。用不上的项不管它填了什么。 */
export function fieldError(field: SettingField, draft: ServerSettings): string | null {
  if (field.unused?.(draft)) return null;
  if (field.control === "number" || field.control === "slider") {
    const value = draft[field.key];
    if (!Number.isInteger(value)) return t("要填一个整数。", "This has to be a whole number.");
    if (value < field.min || value > field.max) return t(`要在 ${field.min} 到 ${field.max} 之间。`, `It has to be between ${field.min} and ${field.max}.`);
  }
  const wrong = field.validate?.(draft);
  return wrong ? t(wrong) : null;
}

/** 一个值怎么说给人听：「10 区块」「开」「困难」。密钥不说出来。 / A value in words; secrets stay secret. */
export function describe(field: SettingField, value: ServerSettings[NamedSetting]): string {
  switch (field.control) {
    case "number":
    case "slider": {
      if (field.special && value === field.special.at) return t(field.special.means);
      return field.unit ? `${value} ${t(field.unit)}` : String(value);
    }
    case "select": {
      const options: readonly { value: string; label: Text }[] = field.options;
      const option = options.find((each) => each.value === value);
      return option ? t(option.label) : String(value);
    }
    case "toggle":
      return value ? t("开", "On") : t("关", "Off");
    case "password":
      return value ? t("填过了", "Set") : t("空着", "Empty");
    default:
      return String(value) || t("空着", "Empty");
  }
}
