import type { ServerSettings } from "../api";
import type { Text } from "../api/text";
import { L } from "../i18n/language.ts";

/**
 * 每个设置项、每条游戏规则叫什么。全局搜索、大事记（「把 视距 从 10 改成 12」）、等重启的提示和设置页
 * 都从这里取，叫法才一样。
 *
 *     t(SETTING_NAMES.viewDistance)      ruleName("minecraft:keep_inventory")
 *
 * What every setting and game rule is called, shared by search, the timeline and the pages.
 */
export type NamedSetting = Exclude<keyof ServerSettings, "serverDirectory">;

export const SETTING_NAMES: Record<NamedSetting, Text> = {
  host: L("监听地址", "Listen address"),
  port: L("端口", "Port"),
  publicAddress: L("给朋友的地址", "Address for friends"),
  levelName: L("世界名字", "World name"),
  motd: L("服务器介绍", "Server description"),
  maxPlayers: L("最多几个人", "Player limit"),
  viewDistance: L("视距", "View distance"),
  gameMode: L("默认游戏模式", "Default game mode"),
  forceGameMode: L("每次进来都换回默认模式", "Reset game mode on join"),
  difficulty: L("难度", "Difficulty"),
  hardcore: L("极限模式", "Hardcore"),
  whiteList: L("白名单", "Whitelist"),
  spawnProtection: L("出生点保护", "Spawn protection"),
  allowFlight: L("允许飞行", "Allow flight"),
  simulationDistance: L("模拟距离", "Simulation distance"),
  playerIdleTimeout: L("挂机多久请出去", "Idle timeout"),
  prePlayTimeoutSeconds: L("进服时限", "Login time limit"),
  maxPrePlayConnections: L("同时几个人在进服", "Logins at a time"),
  keepAliveSeconds: L("心跳间隔", "Keep-alive interval"),
  compressionThreshold: L("压缩阈值", "Compression threshold"),
  onlineMode: L("正版验证", "Online mode"),
  preventProxyConnections: L("禁止代理连接", "Block proxy connections"),
  enforceSecureProfile: L("强制签名聊天", "Require signed chat"),
  forwarding: L("代理转发", "Proxy forwarding"),
  forwardingSecret: L("转发密钥", "Forwarding secret"),
  levelSeed: L("世界种子", "World seed"),
  levelType: L("世界类型", "World type"),
  generateStructures: L("生成结构", "Generate structures"),
  generatorSettings: L("超平坦的层", "Flat world layers"),
  entityThreads: L("实体线程数", "Entity threads"),
  maxEntityCollisions: L("推挤上限", "Collision limit"),
  mobThrottleDistance: L("生物降频距离", "Mob slow-down distance"),
  mobSleepDistance: L("生物休眠距离", "Mob sleep distance"),
  chunkWorkerThreads: L("区块生成线程数", "Chunk threads"),
  spawnPerPlayerCap: L("按玩家算刷怪上限", "Mob cap per player"),
  backupIntervalHours: L("自动备份间隔", "Backup interval"),
  backupKeep: L("留几份自动备份", "Backups to keep"),
  logLevel: L("日志级别", "Log level"),
};

/** 不带 `minecraft:`。官方 26.3 的全部规则。 / Every rule of 26.3, without the namespace. */
export const RULE_NAMES: Readonly<Record<string, Text>> = {
  advance_time: L("时间会走", "Time passes"),
  advance_weather: L("天气会变", "Weather changes"),
  allow_entering_nether_using_portals: L("能用传送门去下界", "Nether portals work"),
  block_drops: L("挖掉方块会掉东西", "Blocks drop items"),
  block_explosion_drop_decay: L("方块爆炸会炸没一部分掉落", "Block explosions destroy some drops"),
  command_blocks_work: L("命令方块能用", "Command blocks work"),
  command_block_output: L("命令方块的结果告诉管理员", "Tell operators about command blocks"),
  drowning_damage: L("溺水会受伤", "Drowning damage"),
  elytra_movement_check: L("检查鞘翅飞得对不对", "Check elytra movement"),
  ender_pearls_vanish_on_death: L("死了以后末影珍珠消失", "Ender pearls vanish on death"),
  entity_drops: L("矿车、画这些会掉东西", "Entities drop items"),
  fall_damage: L("摔落会受伤", "Fall damage"),
  fire_damage: L("着火会受伤", "Fire damage"),
  fire_spread_radius_around_player: L("玩家周围多远火会蔓延", "Fire spreads this near players"),
  forgive_dead_players: L("人死了中立生物就消气", "Mobs forgive dead players"),
  freeze_damage: L("冻着会受伤", "Freeze damage"),
  global_sound_events: L("大事的声音全服听见", "Global sounds"),
  immediate_respawn: L("死了马上重生", "Respawn at once"),
  keep_inventory: L("死亡不掉落", "Keep inventory"),
  lava_source_conversion: L("岩浆能无限", "Infinite lava"),
  limited_crafting: L("没解锁的配方不能做", "Only unlocked recipes"),
  locator_bar: L("显示定位栏", "Locator bar"),
  log_admin_commands: L("管理员的命令写进日志", "Log operator commands"),
  max_block_modifications: L("一条命令最多改几个方块", "Blocks one command may change"),
  max_command_forks: L("一条命令最多分几支", "Command fork limit"),
  max_command_sequence_length: L("一串命令最多几条", "Command chain limit"),
  max_entity_cramming: L("一格最多挤几只", "Mobs in one block"),
  max_snow_accumulation_height: L("雪最多积几层", "Snow layers"),
  mob_drops: L("生物会掉东西", "Mobs drop loot"),
  mob_explosion_drop_decay: L("生物爆炸会炸没一部分掉落", "Mob explosions destroy some drops"),
  mob_griefing: L("生物会破坏方块", "Mobs change blocks"),
  natural_health_regeneration: L("吃饱了会回血", "Natural healing"),
  player_movement_check: L("检查玩家走得对不对", "Check player movement"),
  players_nether_portal_creative_delay: L("创造模式过传送门等多久", "Portal delay in creative"),
  players_nether_portal_default_delay: L("过传送门等多久", "Portal delay"),
  players_sleeping_percentage: L("几成的人睡觉就天亮", "Sleepers needed to skip the night"),
  projectiles_can_break_blocks: L("射出去的东西能打碎方块", "Projectiles break blocks"),
  pvp: L("玩家可以互相伤害", "Players can hurt each other"),
  raids: L("会有袭击", "Raids"),
  random_tick_speed: L("作物长得多快", "Growth speed"),
  reduced_debug_info: L("F3 里少显示一些", "Shorter F3 screen"),
  respawn_radius: L("出生点散开多远", "Spawn spread"),
  send_command_feedback: L("命令做完说一声", "Command feedback"),
  show_advancement_messages: L("取得进度告诉大家", "Announce advancements"),
  show_death_messages: L("有人死了告诉大家", "Announce deaths"),
  spawner_blocks_work: L("刷怪笼能用", "Spawners work"),
  spawn_mobs: L("会刷生物", "Mobs spawn"),
  spawn_monsters: L("会刷怪物", "Monsters spawn"),
  spawn_patrols: L("会来掠夺者巡逻队", "Pillager patrols"),
  spawn_phantoms: L("会来幻翼", "Phantoms"),
  spawn_wandering_traders: L("会来流浪商人", "Wandering traders"),
  spawn_wardens: L("会来监守者", "Wardens"),
  spectators_generate_chunks: L("旁观的人也生成新地形", "Spectators generate terrain"),
  spread_vines: L("藤蔓会蔓延", "Vines spread"),
  tnt_explodes: L("TNT 会炸", "TNT explodes"),
  tnt_explosion_drop_decay: L("TNT 会炸没一部分掉落", "TNT destroys some drops"),
  universal_anger: L("中立生物见谁打谁", "Angry mobs attack everyone"),
  water_source_conversion: L("水能无限", "Infinite water"),
};
const short = (id: string) => id.replace(/^minecraft:/, "");
/** 不认识的（新版本加的）照写原名。 / Unknown rules keep their id. */
export const ruleName = (id: string): Text => RULE_NAMES[short(id)] ?? { zh: short(id), en: short(id) };
