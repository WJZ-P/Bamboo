/**
 * 设置页上每一项的声明。
 *
 * 加一个服务端选项时，这里加一条，Rust 侧 `settings.rs` 的 `ServerSettings` 加一个字段，
 * 页面本身不用改。数值范围要和 `settings.rs` 里 `validate` 的边界对上：
 * 这边只负责提示，真正拦住非法值的是 Rust 那一侧。
 *
 * 官方设置写进 `server.properties`，Bamboo 优化设置写进 `bamboo.toml`；
 * 两个文件在「服务器目录」里，命令行版用同一套文件。开着服改了马上生效的那几项见
 * {@link LIVE_FIELDS}，其余的重启后生效。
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
    id: "play",
    section: "official",
    title: "玩法",
    hint: "难度多高、怎么玩、谁能进。对老存档和老玩家的影响见各项说明。",
  },
  {
    id: "world",
    section: "official",
    title: "世界生成",
    hint: "以下设置只影响新世界，已有存档沿用原来的生成参数。",
  },
  { id: "network", section: "official", title: "网络", hint: "按带宽和处理器负载调整传输压缩。" },
  {
    id: "auth",
    section: "official",
    title: "正版验证",
    hint: "启用代理转发时，请将账号验证交给代理并关闭这里的正版验证。",
  },
  {
    id: "forwarding",
    section: "bamboo",
    title: "代理转发",
    hint: "仅在代理后方使用。开启转发前，请用防火墙限制外部直连，防止身份冒用。",
  },
  {
    id: "advanced",
    section: "bamboo",
    title: "连接护栏",
    hint: "限制尚未进入游戏的连接占用的资源。",
  },
  {
    id: "performance",
    section: "bamboo",
    title: "性能",
    hint: "线程数设为 0 时自动分配。推挤上限、降频和休眠距离设为 0 时分别取消限制。",
  },
  {
    id: "backup",
    section: "bamboo",
    title: "自动备份",
    hint: "开服时定时备份世界，不用停服。没有玩家进过服或磁盘空间不够时跳过。",
  },
  {
    id: "logging",
    section: "bamboo",
    title: "日志",
    hint: "运行日志保存在 logs/latest.log，崩溃报告保存在 crash-reports 目录。",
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
/** 官方配置里整数键的上限，Java 的 `int`。 */
const MAX_INT = 2_147_483_647;
/** 模拟距离再大也没有区别了，和 `settings.rs` 的 `MAX_SIMULATION_DISTANCE` 一致。 */
const MAX_SIMULATION_DISTANCE = 32;
/** 服务端能接受的实体线程数上限。 */
const MAX_ENTITY_THREADS = 256;
/** 推挤上限的合法上限，和 `MAX_ENTITY_COLLISIONS` 一致（缺省 8，和 Paper 一样）。 */
const MAX_ENTITY_COLLISIONS = 4096;
/** 降频 / 休眠两个距离的上限，和 `MAX_MOB_DISTANCE` 一致。 */
const MAX_MOB_DISTANCE = 4096;
/** 服务端能接受的区块计算线程数上限，和 `MAX_CHUNK_WORKER_THREADS` 一致。 */
const MAX_CHUNK_WORKER_THREADS = 64;

/** 开着服改了马上生效的，和后端 `live_changes` 一样。 / Taken up by a running server at once. */
export const LIVE_FIELDS: readonly (keyof ServerSettings)[] = [
  "maxPlayers", "motd", "viewDistance", "simulationDistance", "gameMode", "forceGameMode", "difficulty",
  "whiteList", "spawnProtection", "allowFlight", "playerIdleTimeout", "publicAddress",
];

export const FIELDS: readonly SettingField[] = [
  {
    key: "host",
    group: "basic",
    fileKey: "server-ip",
    label: "监听地址",
    control: "text",
    hint: "0.0.0.0 让别的电脑也能连进来，127.0.0.1 只有这台电脑能连。",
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
    key: "publicAddress",
    group: "basic",
    fileKey: "public_address",
    label: "给朋友的地址",
    control: "text",
    maxLength: 260,
    wide: true,
    hint: "域名或公网 IP，端口不是 25565 时要写上。写进 bamboo.toml，只在总览页显示和复制，不影响监听；空着就给局域网地址。",
    validate: (draft) => (/\s/.test(draft.publicAddress.trim()) ? "地址中间不能有空格" : null),
  },
  {
    key: "levelName",
    group: "basic",
    fileKey: "level-name",
    label: "世界名字",
    control: "text",
    maxLength: 80,
    hint: "改名会切换世界目录，原存档不会自动迁移。",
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
    hint: "显示在多人游戏列表的服务器名称下方。",
  },
  {
    key: "maxPlayers",
    group: "basic",
    fileKey: "max-players",
    label: "最大玩家数",
    control: "number",
    min: 1,
    max: 4_294_967_295, // 服务端使用非零 u32。
    unit: "人",
    hint: "同时在线人数上限，也会显示在服务器列表中。",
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
    hint: "渲染半径越大，玩家进服时传输的区块越多。",
  },
  {
    key: "difficulty",
    group: "play",
    fileKey: "difficulty",
    label: "难度",
    control: "select",
    options: [
      { value: "peaceful", label: "和平" },
      { value: "easy", label: "简单" },
      { value: "normal", label: "普通" },
      { value: "hard", label: "困难" },
    ],
    hint: "老存档也按这里来：每次开服都会盖过存档里的难度，用 /difficulty 改的只管到停服。极限模式的世界固定为困难。",
  },
  {
    key: "gameMode",
    group: "play",
    fileKey: "gamemode",
    label: "默认游戏模式",
    control: "select",
    options: [
      { value: "survival", label: "生存" },
      { value: "creative", label: "创造" },
      { value: "adventure", label: "冒险" },
      { value: "spectator", label: "旁观" },
    ],
    hint: "只管第一次进服的玩家，来过的玩家还是原来的模式。要改他们，用 /gamemode 或打开下一项。",
  },
  {
    key: "forceGameMode",
    group: "play",
    fileKey: "force-gamemode",
    label: "每次进服都换回默认模式",
    control: "toggle",
    hint: "打开后所有人进服时都换成上面的默认模式，管理员也一样。",
  },
  {
    key: "whiteList",
    group: "play",
    fileKey: "white-list",
    label: "白名单",
    control: "toggle",
    hint: "打开后只有名单里的玩家和管理员（OP）能进。加人和看名单在「玩家」页的「白名单」里，那里也能直接开关。",
  },
  {
    key: "spawnProtection",
    group: "play",
    fileKey: "spawn-protection",
    label: "出生点保护",
    control: "number",
    min: 0,
    max: MAX_INT,
    unit: "格",
    hint: "离出生点这么近的方块只有管理员（OP）能动，0 为不保护。一个 OP 都没设时不保护。",
  },
  {
    key: "playerIdleTimeout",
    group: "play",
    fileKey: "player-idle-timeout",
    label: "挂机踢出",
    control: "number",
    min: 0,
    max: MAX_INT,
    unit: "分钟",
    hint: "玩家这么久没有操作就断开，0 为不踢。",
  },
  {
    key: "allowFlight",
    group: "play",
    fileKey: "allow-flight",
    label: "允许飞行",
    control: "toggle",
    hint: "关闭时，生存玩家悬空超过 4 秒会被踢出。打开只是不踢人，不会让玩家飞起来。",
  },
  {
    key: "simulationDistance",
    group: "play",
    fileKey: "simulation-distance",
    label: "模拟距离",
    control: "slider",
    min: 0,
    max: MAX_SIMULATION_DISTANCE,
    unit: "区块",
    wide: true,
    hint: "玩家周围这么多区块内，生物、作物和机器才会动。调小能省性能，比视距大没有用。",
  },
  {
    key: "hardcore",
    group: "play",
    fileKey: "hardcore",
    label: "极限模式",
    control: "toggle",
    hint: "只对新建的世界生效，已有存档改这里没有用。难度固定为困难，玩家死后只能旁观。",
  },
  {
    key: "levelSeed",
    group: "world",
    fileKey: "level-seed",
    label: "世界种子",
    control: "text",
    wide: true,
    hint: "留空随机生成。可填写整数或文字，无法解析为 64 位整数时使用文本哈希值。",
  },
  {
    key: "levelType",
    group: "world",
    fileKey: "level-type",
    label: "世界类型",
    control: "select",
    options: [
      { value: "normal", label: "噪声地形" },
      { value: "flat", label: "超平坦" },
      { value: "largeBiomes", label: "巨型生物群系" },
      { value: "amplified", label: "放大化" },
    ],
    hint: "选择超平坦后，可在下方编辑方块层和生物群系。",
  },
  {
    key: "generateStructures",
    group: "world",
    fileKey: "generate-structures",
    label: "生成结构",
    control: "toggle",
    wide: true,
    hint: "关闭后不生成村庄、要塞等结构。",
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
    hint: "layers 按从下到上的顺序设置方块层，biome 指定群系。留空或填 {} 使用默认预设。",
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
    hint: "-1 关闭压缩，0 压缩所有包。提高阈值可减少小包压缩开销。",
  },
  {
    key: "onlineMode",
    group: "auth",
    fileKey: "online-mode",
    label: "正版验证",
    control: "toggle",
    wide: true,
    hint: "加密登录并在线验证账号，需要外网。关闭后可用离线账号直连，玩家名不再经过验证。",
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
    hint: "核对客户端与登录时的 IP，使用代理或 VPN 的玩家可能无法登录。",
  },
  {
    key: "enforceSecureProfile",
    group: "auth",
    fileKey: "enforce-secure-profile",
    label: "强制签名聊天",
    control: "toggle",
    wide: true,
    hint: "启用正版验证并取得公钥后，拒绝未签名的聊天和缺少必要签名的命令。",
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
    hint: "旧式转发信任握手中的玩家 IP 和 UUID，现代转发还会验证签名。启用转发需关闭正版验证。",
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
    hint: "现代转发需填入代理的 forwarding.secret 文件内容。",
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
    hint: "从握手到进入游戏的总时限，超时将断开连接。",
  },
  {
    key: "maxPrePlayConnections",
    group: "advanced",
    fileKey: "max_pre_play_connections",
    label: "进服连接数上限",
    control: "number",
    min: 1,
    max: 1_000_000,
    hint: "限制握手、登录和配置阶段的连接总数，超出上限的连接将被丢弃。",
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
    hint: "发送心跳时，上一次仍未收到回应就断开。间隔需小于 30 秒。",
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
    hint: "1 为串行，2 及以上指定并行线程数。并行时物品合并可能晚一刻。",
  },
  {
    key: "maxEntityCollisions",
    group: "performance",
    fileKey: "max_entity_collisions",
    label: "推挤上限",
    control: "number",
    min: 0,
    max: MAX_ENTITY_COLLISIONS,
    hint: "每只生物每刻被推挤的次数上限，不影响挤压伤害。",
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
    hint: "超出距离后每 2–4 刻决策一次，移动照常。",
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
    hint: "超出距离后生物减少活动，远处刷怪塔可能变慢。",
  },
  {
    key: "chunkWorkerThreads",
    group: "performance",
    fileKey: "chunk_worker_threads",
    label: "区块生成线程数",
    control: "number",
    min: 0,
    max: MAX_CHUNK_WORKER_THREADS,
    hint: "分配给区块解析、生成和存盘序列化的后台线程。",
  },
  {
    key: "spawnPerPlayerCap",
    group: "performance",
    fileKey: "spawn_per_player_cap",
    label: "按玩家算刷怪上限",
    control: "toggle",
    wide: true,
    hint: "关闭后只保留全局上限，玩家间刷怪可能不均。",
  },
  {
    key: "backupIntervalHours",
    group: "backup",
    fileKey: "backup_interval_hours",
    label: "自动备份间隔",
    control: "number",
    min: 0,
    max: 720,
    unit: "小时",
    hint: "0 为不自动备份。备份存在服务器目录的 backups 文件夹。",
  },
  {
    key: "backupKeep",
    group: "backup",
    fileKey: "backup_keep",
    label: "保留份数",
    control: "number",
    min: 1,
    max: 50,
    unit: "份",
    hint: "超出时从最旧的自动备份删起，手动备份不会被删。",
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
    hint: "DEBUG 和 TRACE 会显著增加日志量。设置了 RUST_LOG 时，以环境变量为准。",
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
