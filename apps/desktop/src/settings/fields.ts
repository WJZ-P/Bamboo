/**
 * 设置页上每一项的声明。
 *
 * 加一个服务端选项时，这里加一条，Rust 侧 `settings.rs` 的 `ServerSettings` 加一个字段，
 * 页面本身不用改。数值范围要和 `settings.rs` 里 `validate` 的边界对上：
 * 这边只负责提示，真正拦住非法值的是 Rust 那一侧。
 *
 * 官方设置写进 `server.properties`，Bamboo 优化设置写进 `bamboo.toml`；
 * 两个文件在「服务器目录」里，命令行版用同一套文件。所有选项都是服务端启动时
 * 读一次，现在没有改完立刻生效的选项。
 */

import type { ServerSettings } from "../api/bamboo";

/** 两个分区。每个分区下面再按用途分小组，页面把分区标题单独渲染。 */
export const SECTIONS = [
  {
    id: "official",
    title: "官方设置",
    hint: "写进 server.properties。键名、写法和默认值都照官方 26.3，从官方服务端迁过来的人可以直接沿用原来的文件。Bamboo 还没实现的官方键会原样保留，但现在不起作用。",
  },
  {
    id: "bamboo",
    title: "Bamboo 优化设置",
    hint: "写进 bamboo.toml。这些是 Bamboo 自己的项，官方服务端没有。缺省就是性能优先：远处的生物降频、休眠，推挤有上限，实体并行算，玩家基本感觉不到；和官方的差别见 README。",
  },
] as const;

export type SectionId = (typeof SECTIONS)[number]["id"];

export const GROUPS = [
  { id: "basic", section: "official", title: "基本", hint: "玩家怎么找到这台服务器。" },
  {
    id: "world",
    section: "official",
    title: "世界生成",
    hint: "只对新建的世界生效：种子、世界类型和超平坦预设在建世界时写进存档，之后改这里不会改变已有的存档。",
  },
  { id: "network", section: "official", title: "网络", hint: "连接本身怎么传数据。" },
  {
    id: "auth",
    section: "official",
    title: "正版验证",
    hint: "要不要让 Mojang 确认每名玩家的账号。和代理转发互斥：代理已经替服务端验过了，两个只能开一个。",
  },
  {
    id: "forwarding",
    section: "bamboo",
    title: "代理转发",
    hint: "服务端藏在 BungeeCord 或 Velocity 后面时才需要改。开启后一定要用防火墙挡住外部直连，否则任何人都能冒充任意玩家进服。",
  },
  {
    id: "advanced",
    section: "bamboo",
    title: "连接护栏",
    hint: "挡住赖着不走的连接，一般不用改。",
  },
  {
    id: "performance",
    section: "bamboo",
    title: "性能",
    hint: "缺省已经按性能优先设好，一般不用改。线程数填 0 是按这台电脑自动算；推挤上限和两个距离填 0 就是官方的做法（不限、不降频、不休眠）。",
  },
  {
    id: "logging",
    section: "bamboo",
    title: "日志",
    hint: "服务端写 logs/latest.log，启动时和每天零点把上一份按日期归档成 .log.gz；panic 和岛判死的报告在 crash-reports 目录。级别缺省 info，RUST_LOG 环境变量优先。改完要重启应用才生效。",
  },
] as const;

export type GroupId = (typeof GROUPS)[number]["id"];

/** 值的类型是 `T` 的那些设置项。 */
type KeysOf<T> = {
  [K in keyof ServerSettings]: ServerSettings[K] extends T ? K : never;
}[keyof ServerSettings];

interface Common<K extends keyof ServerSettings> {
  key: K;
  label: string;
  group: GroupId;
  /** 这一项是什么，显示在控件下面。 */
  hint: string;
  /** 对应的配置文件里的键名。 */
  fileKey: string;
  /** 额外的校验，返回错误文字或者 null。整份草稿都给进来，可以跨项检查。 */
  validate?: (draft: ServerSettings) => string | null;
  /** 当前用不上这一项，灰掉但仍然显示。 */
  disabled?: (draft: ServerSettings) => boolean;
  /** 占满一整行。滑块、多选和长文本都需要。 */
  wide?: boolean;
}

// 每种控件各自一个类型，`control` 都是单个字面量：这样 switch 和 if 都能把类型收窄干净。
type Text<K extends keyof ServerSettings> = Common<K> & {
  maxLength?: number;
  /** 用多行文本框，JSON 这类长文本需要。 */
  multiline?: boolean;
};
type Numeric<K extends keyof ServerSettings> = Common<K> & {
  min: number;
  max: number;
  unit?: string;
};

export type TextField = Text<KeysOf<string>> & { control: "text" };
export type PasswordField = Text<KeysOf<string>> & { control: "password" };
export type NumberField = Numeric<KeysOf<number>> & { control: "number" };
export type SliderField = Numeric<KeysOf<number>> & { control: "slider" };
export type ChoiceField = Common<KeysOf<ServerSettings["forwarding"]>> & {
  control: "choice";
  options: readonly { value: ServerSettings["forwarding"]; label: string }[];
};

/**
 * 值是「几个固定字符串之一」的设置项。纯 `string` 的项（种子、JSON 文本）
 * 不在里面：它们可以填任意文字，做不成下拉。
 */
type ChoiceKey = {
  [K in keyof ServerSettings]: ServerSettings[K] extends string
    ? string extends ServerSettings[K]
      ? never
      : K
    : never;
}[keyof ServerSettings];

/** 下拉框，选项的取值类型跟着字段走。 */
export type SelectField = {
  [K in ChoiceKey]: Common<K> & {
    control: "select";
    options: readonly { value: ServerSettings[K]; label: string }[];
  };
}[ChoiceKey];
export type ToggleField = Common<KeysOf<boolean>> & { control: "toggle" };

export type SettingField =
  | TextField
  | PasswordField
  | NumberField
  | SliderField
  | ChoiceField
  | SelectField
  | ToggleField;

/** 心跳必须留出余量：客户端 30 秒收不到任何字节就自己断开。 */
const MAX_KEEP_ALIVE_SECONDS = 29;
/** 帧长度上限是 2 MiB 差一字节，阈值到了这里就等于永远不压缩。 */
const MAX_COMPRESSION_THRESHOLD = 2_097_151;
/** 服务端能接受的实体线程数上限。 */
const MAX_ENTITY_THREADS = 256;
/** 推挤上限的合法上限，和 `MAX_ENTITY_COLLISIONS` 一致（缺省 8，和 Paper 一样）。 */
const MAX_ENTITY_COLLISIONS = 4096;
/** 降频 / 休眠两个距离的上限，和 `MAX_MOB_DISTANCE` 一致。 */
const MAX_MOB_DISTANCE = 4096;
/** 服务端能接受的区块计算线程数上限，和 `MAX_CHUNK_WORKER_THREADS` 一致。 */
const MAX_CHUNK_WORKER_THREADS = 64;

export const FIELDS: readonly SettingField[] = [
  {
    key: "host",
    group: "basic",
    fileKey: "server-ip",
    label: "监听地址",
    control: "text",
    hint: "0.0.0.0 对应官方默认的空 server-ip（监听所有网卡），127.0.0.1 只有本机能连。",
    validate: (draft) => (draft.host.trim().length > 0 ? null : "监听地址不能为空"),
  },
  {
    key: "port",
    group: "basic",
    fileKey: "server-port",
    label: "端口",
    control: "number",
    min: 1,
    max: 65535,
    hint: "客户端添加服务器时填的端口。",
  },
  {
    key: "levelName",
    group: "basic",
    fileKey: "level-name",
    label: "世界名字",
    control: "text",
    maxLength: 80,
    hint: "服务器目录里的世界目录名。改了之后服务端会去读写另一个世界目录，原来的存档不会自动搬过去。",
    validate: (draft) => {
      const name = draft.levelName.trim();
      if (name.length === 0) return "世界名字不能为空";
      if (name.includes("/") || name.includes("\\")) return "世界名字不能带路径分隔符";
      return null;
    },
  },
  {
    key: "motd",
    group: "basic",
    fileKey: "motd",
    label: "服务器介绍",
    control: "text",
    maxLength: 120,
    wide: true,
    hint: "服务器列表里显示在名字下面的那行字，对应官方的 motd。",
  },
  {
    key: "maxPlayers",
    group: "basic",
    fileKey: "max-players",
    label: "最大玩家数",
    control: "slider",
    min: 1,
    max: 100,
    wide: true,
    hint: "同时在线的玩家上限，服务器列表里也会显示，对应官方的 max-players。",
  },
  {
    key: "viewDistance",
    group: "basic",
    fileKey: "view-distance",
    label: "视距",
    control: "slider",
    min: 2,
    max: 32,
    unit: "区块",
    wide: true,
    hint: "客户端的渲染半径，对应官方的 view-distance。越大，玩家进服时要传输的区块越多。",
  },
  {
    key: "levelSeed",
    group: "world",
    fileKey: "level-seed",
    label: "世界种子",
    control: "text",
    wide: true,
    hint: "留空表示新建世界时随机取一个。数字按 Long.parseLong 解释，其它字符串按 Java 的 String.hashCode 算成种子，和官方一致。只对新建的世界生效，已有存档的种子以存档里的为准。",
  },
  {
    key: "levelType",
    group: "world",
    fileKey: "level-type",
    label: "世界类型",
    control: "select",
    options: [
      { value: "normal", label: "默认（噪声地形）" },
      { value: "flat", label: "超平坦" },
      { value: "largeBiomes", label: "巨型生物群系" },
      { value: "amplified", label: "放大化" },
    ],
    hint: "新世界用的世界预设，对应官方的 level-type。默认是官方同款噪声地形；选超平坦才能用下面的超平坦设置。只对新建的世界生效，已有存档按存档里的世界类型继续生成。",
  },
  {
    key: "generateStructures",
    group: "world",
    fileKey: "generate-structures",
    label: "生成结构",
    control: "toggle",
    wide: true,
    hint: "对应官方的 generate-structures，默认打开。关掉后新世界不生成村庄、要塞这些结构，只有地形和地物。只对新建的世界生效。",
  },
  {
    key: "generatorSettings",
    group: "world",
    fileKey: "generator-settings",
    label: "超平坦设置",
    control: "text",
    multiline: true,
    wide: true,
    disabled: (draft) => draft.levelType !== "flat",
    hint: "世界类型是超平坦时才生效，对应官方的 generator-settings。layers 是从世界底部往上叠的方块层，biome 是群系；官方默认是基岩 1 层、泥土 2 层、草方块 1 层、平原群系，留空或 {} 就是这套默认值。",
    validate: (draft) => {
      if (draft.levelType !== "flat") return null;
      const text = draft.generatorSettings.trim();
      if (text.length === 0) return null;
      try {
        const parsed: unknown = JSON.parse(text);
        if (typeof parsed !== "object" || parsed === null || Array.isArray(parsed)) {
          return "超平坦设置必须是一个 JSON 对象";
        }
      } catch {
        return "超平坦设置不是合法的 JSON";
      }
      return null;
    },
  },
  {
    key: "compressionThreshold",
    group: "network",
    fileKey: "network-compression-threshold",
    label: "压缩阈值",
    control: "number",
    min: -1,
    max: MAX_COMPRESSION_THRESHOLD,
    unit: "字节",
    hint: "负载超过这么多字节的包才压缩，对应官方的 network-compression-threshold。-1 关闭压缩，0 压缩每一个包。",
  },
  {
    key: "onlineMode",
    group: "auth",
    fileKey: "online-mode",
    label: "正版验证",
    control: "toggle",
    wide: true,
    hint: "对应官方的 online-mode，默认打开。打开后登录过程会加密，每名玩家都要经过 Mojang 的 session server 确认，皮肤也由 Mojang 提供；服务端因此需要能访问外网。关掉才能用离线账号直连：既不加密也不验证，UUID 由玩家名算出来。打开了代理转发就不能再打开这一项。",
    validate: (draft) =>
      draft.onlineMode && draft.forwarding !== "off"
        ? "正版验证和代理转发不能同时打开：代理已经替服务端验过身份了"
        : null,
  },
  {
    key: "preventProxyConnections",
    group: "auth",
    fileKey: "prevent-proxy-connections",
    label: "禁止代理连接",
    control: "toggle",
    wide: true,
    disabled: (draft) => !draft.onlineMode,
    hint: "对应官方的 prevent-proxy-connections。打开后向 Mojang 提问时带上客户端的 IP，Mojang 会比对玩家登录时报备的那个，对不上就不认这次登录。玩家经过 VPN 或者代理进来时两边的 IP 不一样，会被挡住。",
  },
  {
    key: "enforceSecureProfile",
    group: "auth",
    fileKey: "enforce-secure-profile",
    label: "强制签名聊天",
    control: "toggle",
    wide: true,
    hint: "对应官方的 enforce-secure-profile，默认打开。正版验证也打开、并且取到了 Mojang 的公钥之后，没有签名的聊天和需要签名的命令会被拒绝。没开正版验证时这一项不起作用。",
  },
  {
    key: "forwarding",
    group: "forwarding",
    fileKey: "forwarding",
    label: "转发模式",
    control: "choice",
    wide: true,
    options: [
      { value: "off", label: "不转发" },
      { value: "legacy", label: "BungeeCord 旧式" },
      { value: "modern", label: "Velocity 现代" },
    ],
    hint: "玩家的 IP 和 UUID 由谁提供。不转发时由本服务端自己生成离线 UUID；旧式转发信任握手包里带的信息；现代转发会在登录时向代理索要并验证签名。开启转发就要把正版验证关掉。",
    validate: (draft) =>
      draft.onlineMode && draft.forwarding !== "off"
        ? "打开代理转发就要把正版验证关掉，服务端不能自己再验一次"
        : null,
  },
  {
    key: "forwardingSecret",
    group: "forwarding",
    fileKey: "forwarding_secret",
    label: "转发密钥",
    control: "password",
    wide: true,
    disabled: (draft) => draft.forwarding !== "modern",
    hint: "只有现代转发用得上，内容就是 Velocity 的 forwarding.secret 文件。",
    validate: (draft) =>
      draft.forwarding === "modern" && draft.forwardingSecret.length === 0
        ? "现代转发必须填写转发密钥"
        : null,
  },
  {
    key: "prePlayTimeoutSeconds",
    group: "advanced",
    fileKey: "pre_play_timeout_seconds",
    label: "进服时限",
    control: "number",
    min: 1,
    max: 3600,
    unit: "秒",
    hint: "一个连接从握手到真正进入游戏的总时限，超时就断开。官方没有这一项，它用来挡住连上来不说话的连接。",
  },
  {
    key: "maxPrePlayConnections",
    group: "advanced",
    fileKey: "max_pre_play_connections",
    label: "进服连接数上限",
    control: "number",
    min: 1,
    max: 1_000_000,
    hint: "同时处于握手、登录、配置阶段的连接上限，超出的连接直接丢弃。已经进入游戏的玩家不占名额。",
  },
  {
    key: "keepAliveSeconds",
    group: "advanced",
    fileKey: "keep_alive_seconds",
    label: "心跳间隔",
    control: "number",
    min: 1,
    max: MAX_KEEP_ALIVE_SECONDS,
    unit: "秒",
    hint: "服务端每隔这么久发一次心跳，上一次还没有回应就断开。客户端 30 秒收不到任何数据就会自己断开，所以这里必须小于 30 秒。",
  },
  {
    key: "entityThreads",
    group: "performance",
    fileKey: "entity_threads",
    label: "实体并行线程数",
    control: "number",
    min: 0,
    max: MAX_ENTITY_THREADS,
    wide: true,
    hint: "生物、掉落物这些实体用几条线程一起算。0 = 自动（缺省）：CPU 逻辑核数的一半，最多 8 条，一般不用改。1 = 不并行，一个一个算，和官方逐位一致但慢。2 以上 = 用这么多条线程。并行时实体看到的是这一刻开始时的样子，物品合并最多晚一刻，玩家基本感觉不到。",
  },
  {
    key: "maxEntityCollisions",
    group: "performance",
    fileKey: "max_entity_collisions",
    label: "推挤上限",
    control: "number",
    min: 0,
    max: MAX_ENTITY_COLLISIONS,
    hint: "每只生物每刻最多被别的生物推几次。缺省 8（和 Paper 一样）：挤成一团的生物散开得慢一点，挤压伤害照旧。0 = 不限，和官方一样；刷怪塔里挤着几百只生物时会非常卡（350 头牛挤在一格里，每刻从 4 毫秒涨到 130 毫秒）。",
  },
  {
    key: "mobThrottleDistance",
    group: "performance",
    fileKey: "mob_throttle_distance",
    label: "生物降频距离",
    control: "number",
    min: 0,
    max: MAX_MOB_DISTANCE,
    unit: "格",
    hint: "离最近的玩家超过这么多格的生物，每 2–4 刻才想一次下一步做什么，反应慢 0.1–0.2 秒；走路、掉落这些物理照常。缺省 32。0 = 不降频。",
  },
  {
    key: "mobSleepDistance",
    group: "performance",
    fileKey: "mob_sleep_distance",
    label: "生物休眠距离",
    control: "number",
    min: 0,
    max: MAX_MOB_DISTANCE,
    unit: "格",
    hint: "离最近的玩家超过这么多格的生物基本不动，每秒才完整活动一次，休眠久了会轮流醒一会儿。缺省 64。靠生物自己走进陷阱的远处刷怪塔会变慢，想让它们照常跑就调大，或者设成 0（不休眠）。",
  },
  {
    key: "chunkWorkerThreads",
    group: "performance",
    fileKey: "chunk_worker_threads",
    label: "区块生成线程数",
    control: "number",
    min: 0,
    max: MAX_CHUNK_WORKER_THREADS,
    hint: "生成新区块、读写存档里的区块放到几条后台线程上做。0 = 自动（缺省）：真实地形用 CPU 逻辑核数减一（至少 2 条，和官方一样），留一个核给每刻都要等的线程；超平坦世界不用。区块内容和线程数无关，只有到达的时刻可能不同。",
  },
  {
    key: "spawnPerPlayerCap",
    group: "performance",
    fileKey: "spawn_per_player_cap",
    label: "按玩家算刷怪上限",
    control: "toggle",
    wide: true,
    hint: "缺省打开：每名玩家附近的同类生物不超过官方的上限，玩家扎堆或分散时刷怪都比较均匀。关掉只剩官方的全局上限（全服按刷怪区块数算一个总数）。",
  },
  {
    key: "logLevel",
    group: "logging",
    fileKey: "log_level",
    label: "日志级别",
    control: "select",
    options: [
      { value: "error", label: "ERROR" },
      { value: "warn", label: "WARN" },
      { value: "info", label: "INFO" },
      { value: "debug", label: "DEBUG" },
      { value: "trace", label: "TRACE" },
    ],
    hint: "控制台（这个界面和终端）和 logs/latest.log 按这个级别记，缺省 INFO。排查问题时才设成 DEBUG / TRACE，日志会多很多；RUST_LOG 环境变量设了就盖过这里。",
  },
];

/** 一项的错误提示，没有问题时返回 null。 */
export function fieldError(field: SettingField, draft: ServerSettings): string | null {
  if (field.control === "number" || field.control === "slider") {
    const value = draft[field.key];
    if (!Number.isInteger(value)) {
      return "请填一个整数";
    }
    if (value < field.min || value > field.max) {
      return `范围是 ${field.min} 到 ${field.max}`;
    }
  }
  return field.validate?.(draft) ?? null;
}

/** 默认值的说明文字。默认值由 Rust 侧给出，这里只管怎么显示。 */
export function describeDefault(field: SettingField, defaults: ServerSettings): string {
  if (field.control === "number" || field.control === "slider") {
    const value = defaults[field.key];
    return field.unit ? `${value} ${field.unit}` : String(value);
  }
  if (field.control === "choice" || field.control === "select") {
    const value = defaults[field.key];
    return field.options.find((option) => option.value === value)?.label ?? value;
  }
  if (field.control === "toggle") {
    return defaults[field.key] ? "开" : "关";
  }
  return defaults[field.key].length > 0 ? defaults[field.key] : "留空";
}
