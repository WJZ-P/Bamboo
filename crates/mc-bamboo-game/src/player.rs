//! 玩家在世界里的状态。
//!
//! 每个领域的状态放在各自模块的类型里，这里只把它们组合起来。

use mc_bamboo_blocks::entity::{
    JavaRandom,
    ctx::PlayerView,
    mob::{
        attributes::{Attributes, Modifier},
        effects::EffectMap,
    },
};
use mc_bamboo_core::{Aabb, BlockPos, ChunkPos, Hand, Vec3};
use mc_bamboo_protocol::{
    item::ItemStack,
    packet::play::{ClientInformation, EquipmentSlot, GameMode, HumanoidArm, MODEL_PART_HAT, Pose},
};
use uuid::Uuid;

use crate::{
    chat::SpamThrottlers,
    chunk_tracking::{ChunkTracker, MIN_VIEW_DISTANCE},
    container::EnderChest,
    entity_sync::EntitySync,
    experience::Experience,
    inbound::PlayerId,
    interaction::{BlockPrediction, mining::Mining},
    inventory::Inventory,
    menu::station::InventoryCursor,
    movement::Teleport,
    player_grid::PlayerGrid,
    player_health::PlayerHealth,
    player_move::{FALL_FLYING_BODY, Motion},
    secure_chat::PlayerChat,
    world_state::RespawnData,
};

const STANDING_EYE_HEIGHT: f64 = 1.62;
const CROUCHING_EYE_HEIGHT: f64 = 1.27;
const STANDING_HEIGHT: f64 = 1.8;
const CROUCHING_HEIGHT: f64 = 1.5;
/// 碰撞盒宽度的一半。
pub(crate) const HALF_WIDTH: f64 = 0.3;

/// 临时跨岛借玩家时，有序表频繁拆入拆出。只搬指针，避免每次移动完整的玩家状态。
/// Temporary cross-island loans split and reassemble the ordered table.
/// Move only pointers rather than shifting whole player records at every insertion.
pub(crate) type PlayerMap = std::collections::BTreeMap<PlayerId, Box<Player>>;

/// 世界里的一名玩家。
pub(crate) struct Player {
    /// Entity.getInBlockState 的脚部状态，在自己的 baseTick 或换格时失效。
    /// The feet block cached by Entity.getInBlockState until baseTick or a change of cell.
    pub(crate) in_block_state: std::sync::OnceLock<mc_bamboo_blocks::BlockState>,
    pub(crate) id: PlayerId,
    pub(crate) plugin_channels: std::collections::BTreeSet<String>,
    /// 插件只给他看的方块，没有时是空指针。 / Blocks plugins show only to this player.
    pub(crate) ghosts: Option<Box<crate::plugin::ghosts::Ghosts>>,
    /// 插件听说他在哪、在哪些区域里。 / Where plugins were told they are, and in which regions.
    pub(crate) presence: crate::plugin::regions::Presence,
    /// 玩家和普通实体共用最近一次入段的顺序。
    /// Order of the last section entry, shared with non-player entities.
    pub(crate) push_order: u64,
    /// 玩家列表的加入次序，跨岛迁移时保留。编号可能在登录完成前分配。
    /// Player list insertion order, retained across island transfers. IDs may predate login.
    pub(crate) join_order: u64,
    pub(crate) uuid: Uuid,
    pub(crate) name: String,
    pub(crate) profile_properties: Vec<mc_bamboo_core::profile::Property>,
    pub(crate) game_mode: GameMode,
    pub(crate) fly_speed: f32,
    pub(crate) walk_speed: f32,
    /// 最近一次切换游戏模式前的模式。
    /// The game mode before the most recent change.
    pub(crate) previous_game_mode: Option<GameMode>,
    /// 命令权限等级，0 到 4，来自 `ops.json`。
    ///
    /// Command permission level, 0 through 4, from `ops.json`.
    pub(crate) permission_level: u8,
    /// 是否列在 `ops.json` 里。和权限等级分开，等级 0 的 OP 也算 OP。
    ///
    /// Whether the player is listed in `ops.json`. Separate from the level: a level-0 op still counts.
    pub(crate) is_op: bool,
    pub(crate) debug_subscriptions: mc_bamboo_protocol::packet::play::DebugSubscriptions,
    pub(crate) debug_values: Option<Box<crate::debug_subscriptions::Values>>,
    /// 实体位置，也就是脚底。只能经 [`Player::set_position`] 改，见 [`PlayerGrid`]。
    ///
    /// Entity position, the feet. Changed only through [`Player::set_position`]; see [`PlayerGrid`].
    position: Vec3,
    pub(crate) report_position: Option<std::sync::Arc<crate::diagnostics::PlayerSpot>>,
    pub(crate) yaw: f32,
    pub(crate) pitch: f32,
    /// 每 tick 由派生状态的阶段写成 `yaw`。
    pub(crate) head_yaw: f32,
    pub(crate) on_ground: bool,
    /// 移动校验用的服务端状态，对应 `ServerGamePacketListenerImpl` 里跟位置有关的字段。
    ///
    /// Server-side movement state, the position fields of `ServerGamePacketListenerImpl`.
    pub(crate) motion: Motion,
    /// 最近一次收到的客户端设置。
    pub(crate) client: ClientInformation,
    pub(crate) teleport: Teleport,
    pub(crate) chunks: ChunkTracker,
    pub(crate) sync: EntitySync,
    pub(crate) hidden: crate::plugin::Hidden,
    /// 插件给他的命令权限，问过一次就存着。 / What plugins let him use, kept once asked.
    pub(crate) rights: crate::command::rights::Kept,
    /// 插件让他隐了哪几位、他看不看得见别人隐身，见 [`crate::plugin::hiding`]。
    /// Which parts of him plugins hide and whether he sees hidden players; see
    /// [`crate::plugin::hiding`].
    pub(crate) vanish: u8,
    /// 插件给的飞行许可和侧栏。 / Flight permission and sidebars from plugins.
    pub(crate) extras: crate::plugin::PlayerExtras,
    /// 连续滑翔的刻数，对应 `LivingEntity.fallFlyTicks`。
    /// Consecutive gliding ticks, corresponding to `LivingEntity.fallFlyTicks`.
    pub(crate) fall_fly_ticks: i32,
    pub(crate) prediction: BlockPrediction,
    /// 正在挖哪个方块、挖了多久，官方 `ServerPlayerGameMode` 的那几个字段。
    pub(crate) mining: Mining,
    pub(crate) inventory: Inventory,
    /// 没有方块菜单时，玩家物品栏里的 2×2 合成。光标和远程槽都在这里。
    ///
    /// The 2×2 crafting grid while no block menu is open. The cursor and remote slots live here.
    pub(crate) inventory_cursor: InventoryCursor,
    /// 官方 `containerCounter`，每打开一次菜单加一，100 回绕到 1。
    pub(crate) container_counter: i32,
    /// 这名玩家自己的末影箱，每个玩家一份。
    pub(crate) ender_chest: EnderChest,
    pub(crate) spam: SpamThrottlers,
    /// 丢出物品、铁砧损坏和附魔换种子用的 `this.random`。种子由玩家 ID 决定。
    ///
    /// `this.random` for thrown items, anvil damage and enchantment seeds.
    pub(crate) random: JavaRandom,
    /// 官方 `Player.enchantmentSeed`，进服时从 `this.random` 取。
    ///
    /// Vanilla `Player.enchantmentSeed`, drawn from `this.random` on join.
    pub(crate) enchantment_seed: i32,
    /// 官方 `Player` 的经验等级、进度和总经验。
    ///
    /// Vanilla `Player`'s experience level, progress and total.
    pub(crate) experience: Experience,
    /// 官方 `LivingEntity.skipDropExperience`：幽匿催发体消耗过一次经验后置 `true`，
    /// 直到玩家重生（重建对象）才复位。
    ///
    /// Vanilla `LivingEntity.skipDropExperience`: set once a sculk catalyst consumes
    /// experience and reset only on respawn.
    pub(crate) skip_drop_experience: bool,
    /// 官方 `Player.takeXpDelay`，每刻减 1，为 0 才能碰到经验球。
    ///
    /// Vanilla `Player.takeXpDelay`: decremented each tick; an orb is taken only at zero.
    pub(crate) take_xp_delay: i32,
    /// 官方 `Player.DATA_SCORE_ID`（存档里的 `Score`），`giveExperiencePoints` 也加它。
    ///
    /// Vanilla `Player.DATA_SCORE_ID` (the saved `Score`); `giveExperiencePoints` adds to it too.
    pub(crate) score: i32,
    /// 官方 `ServerPlayer.lastSentExp`，构造时是 `-99999999`；总经验变了才发包。
    ///
    /// Vanilla `ServerPlayer.lastSentExp`, `-99999999` on construction. A packet
    /// goes out only when the total changes.
    pub(crate) last_sent_exp: i32,
    /// 创造模式把物品拖出界面的 `TickThrottler(20, 1480)`。
    ///
    /// Creative drags out of the screen use `TickThrottler(20, 1480)`.
    pub(crate) drop_spam: i32,
    /// 公钥、消息链和已读窗口。没有会话时按无签名处理。
    ///
    /// Public key, message chain, and the seen-message window. Without a session, chat stays unsigned.
    pub(crate) chat: PlayerChat,
    /// 官方 `Player.sleepCounter` / `SLEEPING_POS_ID`：睡在床上时非空。
    ///
    /// Official `Player.sleepCounter` / `SLEEPING_POS_ID`: set while in bed.
    pub(crate) sleep: Option<crate::sleep::Sleeping>,
    /// 醒着时的 `Player.sleepCounter`：`stopSleepInBed(false, ..)` 把它设成 100，之后每刻
    /// 加一，到 110 归零；被迫醒来（换维度）是 0。睡着时看 [`Self::sleep`] 里的计数。
    ///
    /// `Player.sleepCounter` while awake: `stopSleepInBed(false, ..)` sets it to 100,
    /// then it counts up each tick and drops to 0 at 110; a forced wake (changing
    /// dimension) leaves 0. While asleep the counter in [`Self::sleep`] applies.
    pub(crate) awake_sleep_counter: i32,
    /// 官方 `ServerPlayer.respawnConfig`：`/spawnpoint` 设的玩家重生点。
    ///
    /// Official `ServerPlayer.respawnConfig`: the player's spawn set by `/spawnpoint`.
    pub(crate) respawn: Option<RespawnData>,
    /// 进服 / 重生时等搜索覆盖的区块就绪，还没发最终位置包。等待期间不跑物理、
    /// 不受伤、不处理移动包（官方 `PrepareSpawnTask` 在进服前把区块准备好）。
    ///
    /// Join / respawn is waiting for the search-covered chunks before sending
    /// the final position packet. No physics, hurt or movement while waiting
    /// (vanilla `PrepareSpawnTask` prepares chunks before the player enters).
    pub(crate) spawn_pending: Option<crate::spawn_landing::PendingLanding>,
    /// 这名玩家自己的入站队列（岛的实施计划第 6 节第 4 步）。世界线程每刻取一次，
    /// 和主控队列、别的玩家的队列按序号归并；跟着玩家走。
    ///
    /// This player's own inbound queue (island plan, section 6, step 4). The world
    /// drains it each tick and merges it with the master queue and the other
    /// players' queues by number; it moves with the player.
    pub(crate) inbox: crate::inbound::PlayerInbox,
    /// 官方 `ServerPlayer` 的六个 `lastRecorded*` 字段（计分板的只读准则），顺序见
    /// [`tick_criteria`](crate::scoreboard::tick_criteria)。新玩家是构造函数的初值。
    ///
    /// The six official `ServerPlayer.lastRecorded*` fields (the scoreboard's
    /// read-only criteria), ordered as in
    /// [`tick_criteria`](crate::scoreboard::tick_criteria). A new player starts at
    /// the constructor defaults.
    pub(crate) recorded_criteria: [i32; 6],
    /// 官方 `Player` / `LivingEntity` 的生命、受伤冷却和饥饿状态。
    /// 全都是相对倒计时，随 `IslandPart::Players` 整行搬，不需要时钟平移。
    ///
    /// Health, hurt cooldowns and hunger. All relative countdowns, moved with
    /// the whole player row and needing no clock rebasing.
    pub(crate) health: PlayerHealth,
    /// 身上插着的箭（`getArrowCount` / `removeArrowTime`）。
    ///
    /// Arrows stuck in the player (`getArrowCount` / `removeArrowTime`).
    pub(crate) arrows: mc_bamboo_blocks::entity::mob::bee::Stingers,
    pub(crate) stingers: mc_bamboo_blocks::entity::mob::bee::Stingers,
    /// `LivingEntity.activeEffects`：和生物层共用同一份表，只存相对剩余刻数。
    ///
    /// `LivingEntity.activeEffects`: the same shared map as mobs, with
    /// relative countdowns only.
    pub(crate) effects: EffectMap,
    pub(crate) swing: mc_bamboo_blocks::entity::mob::swing::SwingState,
    pub(crate) post_effects: Vec<String>,
    pub(crate) post_effects_dirty: bool,
    /// `ServerPlayer.raidOmenPosition`：不祥之兆转成袭击之兆时记下的村庄坐标，
    /// 袭击之兆倒计时结束用它建袭击，用完清掉。官方不存档。
    ///
    /// Vanilla `ServerPlayer.raidOmenPosition`: the village position recorded when
    /// BAD_OMEN converts into RAID_OMEN; the expiring raid omen uses it to start
    /// the raid, then clears it. Not saved.
    pub(crate) raid_omen_position: Option<BlockPos>,
    /// `ServerPlayer` 上只给进度触发器用的几样追踪状态（漂浮起点、开始下落的位置、
    /// 最近一次被炸到的位置和炸它的实体）。
    ///
    /// The `ServerPlayer` state kept only for advancement triggers (where levitation
    /// began, where the fall began, the last explosion impact and its source).
    pub(crate) trigger_tracking: crate::advancement_triggers::TriggerTracking,
    /// `LivingEntity.attributes`：玩家属性表，基础值来自 `Player.createAttributes`。
    /// 每刻由 [`crate::player_attributes::rebuild`] 从装备 / 效果 / 游戏模式重算修饰符。
    ///
    /// The player attribute map. Every tick
    /// [`crate::player_attributes::rebuild`] recomputes its modifiers from
    /// equipment, effects and game mode.
    pub(crate) attributes: Attributes,
    /// `LivingEntity.activeLocationDependentEnchantments`：正在生效的 `location_changed`
    /// 效果，以及它们挂上的临时属性修饰符（玩家属性表每刻重建，修饰符记在这里）。
    ///
    /// `LivingEntity.activeLocationDependentEnchantments`: the active `location_changed`
    /// effects and the transient attribute modifiers they added (the player's attribute table
    /// is rebuilt every tick, so the modifiers are kept here).
    pub(crate) location_effects: mc_bamboo_blocks::enchantment::location::ActiveLocationEffects,
    pub(crate) location_modifiers: Vec<(i32, Modifier)>,
    /// `LivingEntity.lastPos`：整数方块坐标跨格才重跑 `runLocationChangedEffects`。
    ///
    /// `LivingEntity.lastPos`: `runLocationChangedEffects` re-runs only when
    /// the integer block position changes.
    pub(crate) last_location_pos: Option<BlockPos>,
    /// 上一刻各装备槽的物品（`LivingEntity.lastEquipmentItems` 的附魔一面）；变化的槽先停掉
    /// 旧物品的 location 效果，再对新物品立即重跑。
    ///
    /// Last tick's equipment (the enchantment side of `LivingEntity.lastEquipmentItems`); a
    /// changed slot stops the old item's location effects, then runs the new item's at once.
    pub(crate) last_location_equipment: [ItemStack; 8],
    /// `Entity` 的环境状态：着火、氧气、细雪冻结。全是相对倒计时。
    ///
    /// `Entity` environment state: fire, air, powder-snow freeze. All relative counters.
    pub(crate) environment: crate::player_environment::Environment,
    /// `LivingEntity.useItem` / `useItemRemaining`：正在吃东西 / 喝东西。
    pub(crate) use_item: Option<crate::player_consume::UsingItem>,
    /// `LivingEntity.useItem` 里的弓和弩。
    ///
    /// A bow or crossbow in `LivingEntity.useItem`.
    pub(crate) weapon_use: Option<crate::player_weapon::WeaponUse>,
    /// `LivingEntity` 的自旋攻击状态（激流三叉戟）。
    ///
    /// The `LivingEntity` auto-spin attack state (a riptide trident).
    pub(crate) auto_spin_attack: crate::player_auto_spin::AutoSpinAttack,
    /// 官方 `Player.attackStrengthTicker`：`aiStep` 每刻加一，攻击 / 挥空 / 换物品清零。
    /// 相对计数，随玩家整行搬，不需要时钟平移。
    ///
    /// Vanilla `Player.attackStrengthTicker`: incremented every `aiStep` tick and
    /// reset on attack, air swing or item swap. A relative counter needing no rebasing.
    pub(crate) attack_strength_ticker: i32,
    /// 官方 `Player.lastItemInMainHand`：主手物品变了才检查要不要重置冷却。
    ///
    /// Vanilla `Player.lastItemInMainHand`: the previous main-hand stack, used to
    /// detect the item swap that resets the attack cooldown.
    pub(crate) last_main_hand_item: ItemStack,
    pub(crate) item_use_stats: crate::item_use_stats::ItemUseStats,
    /// `Player.cooldowns`：右键使用后的物品冷却。
    pub(crate) cooldowns: crate::item_cooldowns::ItemCooldowns,
    /// `ServerPlayer.enderPearls`：这名玩家扔出、还在飞的珍珠实体号。
    pub(crate) ender_pearls: mc_bamboo_core::java_set::JavaSet<i32>,
    /// `Player.fishing`：这名玩家当前抛出的浮漂实体号（不存档）。
    ///
    /// `Player.fishing`: entity id of the player's currently cast fishing bobber (not saved).
    pub(crate) fishing: Option<i32>,
    /// `saveEnderPearls` 的 NBT 快照；`runtime_player_data` 是 `&Player` 的纯函数，
    /// 保存玩家前按登记集合的迭代顺序刷新。
    /// Refreshed in registration set order before saving the player.
    pub(crate) saved_ender_pearls: Vec<mc_bamboo_nbt::Tag>,
    /// 读盘带来、运行时没有建模的存档内容（重生点、配方书等），下一次存盘原样写回。
    ///
    /// Saved content loaded from disk that has no runtime model (respawn point,
    /// recipe book, ...), written back verbatim by the next save.
    pub(crate) carried_save: crate::player_save::CarriedSave,
    /// 监守者警告随玩家计时并存档。 / Live warning state saved with the player.
    pub(crate) warden_spawn_tracker: mc_bamboo_blocks::behaviour::misc::warden::WardenSpawnTracker,
    /// 借在别的维度那一份里执行的 `/give` 留下、还没生成的掉落，回到自己的岛后在拾取阶段补上
    /// （`drops::spawn_pending_given_drops`）。不存档。
    ///
    /// `/give` drops made while the player was lent into another dimension's share, not
    /// spawned yet; the pickup phase on the player's own island spawns them
    /// (`drops::spawn_pending_given_drops`). Not saved.
    pub(crate) pending_given_drops: Vec<crate::drops::GivenDrop>,
    /// `Entity.tags`：`/tag` 和选择器 `tag=` 用，按官方 `HashSet` 的遍历顺序存，随存档走。
    ///
    /// `Entity.tags`: used by `/tag` and the `tag=` selector, kept in official `HashSet`
    /// iteration order and saved with the player.
    pub(crate) tags: Vec<String>,
    /// 标签集合扩容后保留的桶数。Bucket count retained after tag set growth.
    pub(crate) tag_capacity: mc_bamboo_protocol::components::java_hash::TagCapacity,
    /// `ServerPlayer.camera`：旁观者附身的实体（玩家 ID 或实体 uid）；`None` 是自己。不存档。
    ///
    /// `ServerPlayer.camera`: the entity a spectator possesses (a player id or an entity
    /// uid); `None` is the player itself. Not saved.
    pub(crate) camera: Option<i32>,
    /// 官方 `ServerPlayer.recipeBook`：已知配方和待高亮配方，随存档走。
    ///
    /// Official `ServerPlayer.recipeBook`: known and highlighted recipes, saved with the
    /// player.
    pub(crate) recipe_book: crate::recipe_book::RecipeBook,
    /// 这一刻累计的饥饿消耗，`player_exhaustion::flush` 在 tick 末尾写入。
    pub(crate) pending_exhaustion: f32,
    /// `ServerPlayer.lastSentHealth` / `lastSentFood` / `lastFoodSaturationZero` 的合并快照。
    /// 官方构造时是 -1e8 / -99999999 / true，进服第一刻必发一包 `set_health`。
    ///
    /// The combined official "last sent health" snapshot. The constructor values
    /// force one `set_health` on the first tick.
    pub(crate) health_sync: crate::player_hurt::HealthSync,
    /// `CombatTracker.inCombat`：第一次被非玩家生物打伤时置真，1b 的死亡消息要用。
    pub(crate) in_combat: bool,
    /// `CombatTracker.entries`：`getDeathMessage` 要按它们找最显著的一次摔落。
    /// 不存绝对时刻；条目的清空时机照官方 `recheckStatus`。
    ///
    /// `CombatTracker.entries`: `getDeathMessage` picks the most significant
    /// fall from them. No absolute instants; cleared like `recheckStatus`.
    pub(crate) combat_entries: Vec<crate::player_death::CombatEntry>,
    /// 距最后一次 `recordDamage` 的刻数（相对倒计时，官方用 tickCount 差）。
    pub(crate) combat_idle_ticks: i32,
    /// 官方 `LivingEntity.lastHurtByPlayer` / `lastHurtByMob`（击杀归属）。
    /// 显示组件在受伤那一刻就定下来；`memory` / `age` 都是相对倒计时，
    /// 岛拆合时整行跟着 `Players` 搬，不需要时钟平移。
    ///
    /// Vanilla `lastHurtByPlayer` / `lastHurtByMob` (kill credit). The display
    /// component is captured at hurt time; `memory` / `age` are relative
    /// countdowns so island splits and merges need no rebasing.
    pub(crate) hurt_by_player: Option<crate::player_death::KillCredit>,
    pub(crate) hurt_by_mob: Option<crate::player_death::KillCredit>,
    /// `ServerPlayer.dead`：一次死亡流程正在跑，重生之前不再触发第二次死亡。
    /// 与 `health.health <= 0` 分开存，因为 `restoreFrom` 会把血量设满。
    ///
    /// `ServerPlayer.dead`: a death is in progress; no second death until
    /// respawn. Separate from zero health because `restoreFrom` refills it.
    pub(crate) dead: bool,
    /// `ServerPlayer.lastDeathLocation`：死亡时写下，`Player.readAdditionalSaveData`
    /// 和 `restoreFrom` 双向保留；重生包的 `CommonPlayerSpawnInfo` 也读它。
    ///
    /// Vanilla `lastDeathLocation`, written at death, saved and restored.
    /// 带维度（官方是 `GlobalPos`）。 / With its dimension (a vanilla `GlobalPos`).
    pub(crate) last_death_location: Option<(mc_bamboo_core::DimId, BlockPos)>,
    /// `Entity.portalCooldown` 和 `portalProcess`：下界传送门的冷却和计时。
    ///
    /// `Entity.portalCooldown` and `portalProcess`: the nether portal cooldown
    /// and timer.
    pub(crate) portal: mc_bamboo_blocks::portal_travel::PortalState,
    /// 官方 `ServerPlayer.wonGame`：在末地进了末地传送门、正在看片尾（主控的片尾表里），
    /// 不存档。置上以后这名玩家不再碰传送门。
    ///
    /// Vanilla `ServerPlayer.wonGame`: entered the end portal in the end and
    /// is watching the credits (in the master's credits table); not saved.
    /// Once set the player no longer touches portals.
    pub(crate) won_game: bool,
    /// 官方 `ServerPlayer.enteredNetherPosition`：从主世界进下界时记下的位置，回主世界时
    /// 触发 `nether_travel`；到达的不是下界就清掉。存档键 `entered_nether_pos`。
    ///
    /// Vanilla `ServerPlayer.enteredNetherPosition`: where the player left the
    /// overworld for the nether; returning fires `nether_travel`, and arriving
    /// anywhere but the nether clears it. Saved as `entered_nether_pos`.
    pub(crate) entered_nether_position: Option<Vec3>,
    /// 玩家所在的维度：就是他所在的岛的维度，进服和换维度时写下，存档的 `Dimension` 读它。
    ///
    /// The player's dimension: that of the island they are on, set on joining
    /// and on changing dimension; the save's `Dimension` reads it.
    pub(crate) dim: mc_bamboo_core::DimId,
    /// 官方 `ServerPlayer.RespawnConfig.forced`：`/spawnpoint` 设的点为真，床和重生锚设的为假。
    ///
    /// Vanilla `ServerPlayer.RespawnConfig.forced`: true for `/spawnpoint`,
    /// false for beds and respawn anchors.
    pub(crate) respawn_forced: bool,
    /// 实体 tick 数（`ServerPlayer.tickCount`），官方和平回血用它的模。
    /// 存相对计数而不是岛时钟的绝对时刻，拆岛 / 并岛无需平移。
    ///
    /// Entity tick count, used modulo 20/10 by peaceful regeneration. Relative,
    /// so island splits and merges need no rebasing.
    pub(crate) entity_ticks: i32,
    /// `Player.lastLevelUpTime`：上一声升级音效时的 `entity_ticks`。不存盘，重生后从 0 开始。
    ///
    /// `Player.lastLevelUpTime`: `entity_ticks` at the last level-up sound. Not saved; a respawn
    /// starts again from 0.
    pub(crate) last_level_up_time: i32,

    /// `lastHurtByMob` / `lastHurtMob` / `lastDamageSource`，狼保护主人时读。
    ///
    /// Combat memory read by tamed wolves guarding their owner.
    pub(crate) combat_memory: crate::player_combat_memory::CombatMemory,
    /// `LivingEntity.recentKineticEnemies`：长矛蓄力冲刺最近刺中的实体 → 那一刻的
    /// 刻数（相对计数，随玩家整行搬）。`wasRecentlyStabbed` / `rememberStabbedEntity`
    /// / `stabbedEntities` 都读它，接触冷却用它跳过 10 刻内刺过的实体。
    ///
    /// `LivingEntity.recentKineticEnemies`: entity → the tick it was last stabbed
    /// (a relative counter moved with the player row). `wasRecentlyStabbed`,
    /// `rememberStabbedEntity` and `stabbedEntities` all read it; the contact
    /// cooldown skips an entity stabbed within the last 10 ticks.
    pub(crate) recent_kinetic_enemies: std::collections::BTreeMap<i32, i32>,
    /// `ServerPlayer.respawnConfig` 之外，死亡后一律等待客户端发来的
    /// `PERFORM_RESPAWN`：`immediate_respawn` 只影响客户端要不要显示死亡界面，
    /// 服务端不自己重生，客户端不发就一直是死的。
    ///
    /// After death, always wait for the client's `PERFORM_RESPAWN`:
    /// `immediate_respawn` only tells the client whether to show the death
    /// screen. The server never respawns on its own; without a client packet
    /// the player stays dead.
    pub(crate) awaiting_respawn: bool,
    /// 死后还要过几刻才 `remove(KILLED)`（官方 `tickDeath` 第 20 刻）、跑编织 / 盘旋 / 渗浆的
    /// 死亡回调；`None` 表示没有在等（活着，或者已经跑过）。只在内存里，不存档。
    ///
    /// Ticks left after death until `remove(KILLED)` (vanilla `tickDeath` at tick 20) runs
    /// the weaving / wind charged / oozing death callbacks; `None` when not waiting (alive,
    /// or already run). In memory only, never saved.
    pub(crate) death_effects_in: Option<i32>,
    /// 骑乘状态：骑着的载具和载具移动校验用的几个位置。
    ///
    /// Riding state: the vehicle and the positions its movement is checked against.
    pub(crate) riding: crate::riding::Riding,
    /// 官方 `ServerPlayer.getAdvancements()` 的可变状态，跟着玩家在岛之间搬动。
    pub(crate) advancements: crate::advancements::PlayerAdvancements,
    /// `ServerPlayer.shoulderEntityLeft` / `Right`：整只鹦鹉的 `saveWithoutId` NBT。
    /// 空肩是 `None`（官方存空 `CompoundTag`，不写进玩家档）。
    /// 上肩后经过的相对刻数也在共享状态里（`> 20` 才允许离肩）。
    ///
    /// `ServerPlayer.shoulderEntityLeft` / `Right`: the whole parrot's
    /// `saveWithoutId` tag. `None` means an empty shoulder. The shared state
    /// also holds the relative tick count since the last perch.
    pub(crate) shoulder: mc_bamboo_blocks::entity::shoulder::ShoulderState,
    /// 定位栏：作为发射方最后报给主控的状态、作为接收方的连接，跟着玩家在岛之间搬。
    ///
    /// The locator bar: the transmitter state last reported to the master and the
    /// receiver's connections; moves with the player between islands.
    pub(crate) waypoints: crate::waypoints::WaypointState,
}

impl Player {
    /// 切换模式只改能力标志，速度沿用存档值。
    /// Mode switches update the flags but retain both saved speeds.
    pub(crate) fn abilities(&self) -> mc_bamboo_protocol::packet::play::PlayerAbilities {
        let own = crate::region::abilities_for_player(self.game_mode, self.sync.flying);
        let granted = self.extras.may_fly();
        mc_bamboo_protocol::packet::play::PlayerAbilities {
            flying: own.flying || (granted && self.sync.flying),
            can_fly: own.can_fly || granted,
            flying_speed: self.extras.fly_speed().unwrap_or(self.fly_speed),
            walking_speed: self.walk_speed,
            ..own
        }
    }

    /// 只发布生成时解析仇恨需要的状态，不共享玩家表。
    /// Publish only the eligibility needed for spawn-time anger references.
    pub(crate) fn publish_anger_target(&self, entities: &mc_bamboo_blocks::entity::Entities) {
        entities.update_player_target(
            self.uuid.as_bytes(),
            self.id.0,
            !self.health.is_dead_or_dying()
                && !matches!(self.game_mode, GameMode::Spectator | GameMode::Creative),
        );
    }

    pub(crate) fn new(
        id: PlayerId,
        uuid: Uuid,
        name: String,
        game_mode: GameMode,
        client: ClientInformation,
        position: Vec3,
    ) -> Self {
        let random = crate::drops::player_random(id);
        // 官方 `Player` 构造函数把 `enchantmentSeed` 设为 0；只有读档时
        // `XpSeed == 0` 才从 `this.random` 抽一次（见 player_save 的恢复函数）。
        //
        // Official `Player`'s constructor leaves `enchantmentSeed` at 0; only
        // a load with `XpSeed == 0` draws once from `this.random`
        // (see [`restore_experience_seed`]).
        let enchantment_seed = 0;
        let mut player = Self {
            plugin_channels: Default::default(),
            ghosts: None,
            in_block_state: Default::default(),
            presence: Default::default(),
            id,
            push_order: 0,
            join_order: 0,
            uuid,
            name,
            profile_properties: Vec::new(),
            game_mode,
            previous_game_mode: None,
            fly_speed: crate::region::ABILITIES.flying_speed,
            walk_speed: crate::region::ABILITIES.walking_speed,
            permission_level: 0,
            is_op: false,
            debug_subscriptions: Default::default(),
            debug_values: None,
            position,
            report_position: None,
            yaw: 0.0,
            pitch: 0.0,
            head_yaw: 0.0,
            on_ground: false,
            motion: Motion::new(position),
            sync: EntitySync::new(position, &client),
            hidden: Default::default(),
            rights: Default::default(),
            vanish: 0,
            extras: Default::default(),
            fall_fly_ticks: 0,
            client,
            teleport: Teleport::default(),
            chunks: ChunkTracker::default(),
            prediction: BlockPrediction::default(),
            mining: Mining::default(),
            inventory: Inventory::default(),
            inventory_cursor: InventoryCursor::new(),
            container_counter: 0,
            ender_chest: EnderChest::default(),
            spam: SpamThrottlers::default(),
            random,
            enchantment_seed,
            experience: Experience::default(),
            skip_drop_experience: false,
            take_xp_delay: 0,
            score: 0,
            last_sent_exp: -99_999_999,
            drop_spam: 0,
            chat: PlayerChat::default(),
            sleep: None,
            awake_sleep_counter: 0,
            respawn: None,
            spawn_pending: None,
            inbox: crate::inbound::PlayerInbox::default(),
            recorded_criteria: crate::scoreboard::UNRECORDED_CRITERIA,
            health: PlayerHealth::default(),
            arrows: Default::default(),
            stingers: Default::default(),
            effects: EffectMap::new(),
            post_effects: Vec::new(),
            post_effects_dirty: true,
            attributes: Attributes::player(),
            location_effects: Default::default(),
            location_modifiers: Vec::new(),
            last_location_pos: None,
            last_location_equipment: Default::default(),
            environment: crate::player_environment::Environment::default(),
            use_item: None,
            weapon_use: None,
            auto_spin_attack: crate::player_auto_spin::AutoSpinAttack::default(),
            attack_strength_ticker: 0,
            last_main_hand_item: ItemStack::empty(),
            item_use_stats: Default::default(),
            cooldowns: crate::item_cooldowns::ItemCooldowns::default(),
            ender_pearls: Default::default(),
            fishing: None,
            saved_ender_pearls: Vec::new(),
            carried_save: crate::player_save::CarriedSave::default(),
            warden_spawn_tracker: Default::default(),
            pending_given_drops: Vec::new(),
            tags: Vec::new(),
            tag_capacity: Default::default(),
            camera: None,
            recipe_book: crate::recipe_book::RecipeBook::default(),
            pending_exhaustion: 0.0,
            health_sync: crate::player_hurt::HealthSync::INITIAL,
            in_combat: false,
            combat_entries: Vec::new(),
            combat_idle_ticks: 0,
            hurt_by_player: None,
            hurt_by_mob: None,
            dead: false,
            last_death_location: None,
            portal: mc_bamboo_blocks::portal_travel::PortalState::default(),
            won_game: false,
            entered_nether_position: None,
            dim: mc_bamboo_core::DimId::Overworld,
            respawn_forced: false,
            entity_ticks: 0,
            last_level_up_time: 0,
            swing: Default::default(),

            combat_memory: Default::default(),
            recent_kinetic_enemies: std::collections::BTreeMap::new(),
            awaiting_respawn: false,
            death_effects_in: None,
            riding: crate::riding::Riding::default(),
            advancements: crate::advancements::PlayerAdvancements::default(),
            shoulder: mc_bamboo_blocks::entity::shoulder::ShoulderState::empty(),
            raid_omen_position: None,
            waypoints: crate::waypoints::WaypointState::default(),
            trigger_tracking: Default::default(),
        };
        player.sync.flying = game_mode == GameMode::Spectator;
        crate::player_attributes::rebuild_player(&mut player, false);
        player
    }

    /// `Stats.CUSTOM.get(Stats.TIME_SINCE_REST)`：没睡觉的每一刻 +1，开始睡觉和死亡时
    /// 清零。幻翼自定义刷怪器读它决定要不要在玩家头顶刷怪。
    ///
    /// `Stats.CUSTOM.get(Stats.TIME_SINCE_REST)`: +1 on every non-sleeping tick, reset
    /// when sleep starts and on death. The phantom custom spawner reads it.
    pub(crate) fn time_since_rest(&self) -> i32 {
        self.item_use_stats
            .custom(mc_bamboo_data::registries::custom_stat::TIME_SINCE_REST)
    }

    /// 实体位置，也就是脚底。
    ///
    /// Entity position, the feet.
    pub(crate) fn position(&self) -> Vec3 {
        self.position
    }

    /// 官方 `ServerPlayer.giveExperiencePoints`（0 是空操作，改动强制下一刻发包）。
    ///
    /// Official `ServerPlayer.giveExperiencePoints`: zero is a no-op; changes
    /// force a packet on the next tick.
    ///
    /// 返回升到的 5 的倍数级，见 [`crate::experience::Experience::give_points`]。
    ///
    /// Returns the multiple of five reached, see
    /// [`crate::experience::Experience::give_points`].
    pub(crate) fn give_experience_points(&mut self, points: i32) -> Option<i32> {
        if points == 0 {
            return None;
        }
        self.last_sent_exp = -1;
        self.experience.give_points(points, &mut self.score)
    }

    /// 官方 `ServerPlayer.giveExperienceLevels`。
    pub(crate) fn give_experience_levels(&mut self, levels: i32) -> Option<i32> {
        if levels == 0 {
            return None;
        }
        self.last_sent_exp = -1;
        self.experience.give_levels(levels)
    }

    /// 官方 `ServerPlayer.setExperiencePoints`。
    pub(crate) fn set_experience_points(&mut self, points: i32) -> bool {
        let changed = self.experience.set_points(points);
        if changed {
            self.last_sent_exp = -1;
        }
        changed
    }

    /// 官方 `ServerPlayer.setExperienceLevels`。
    pub(crate) fn set_experience_levels(&mut self, level: i32) {
        if level == self.experience.level {
            return;
        }
        self.experience.set_level(level);
        self.last_sent_exp = -1;
    }

    /// 官方 `Player.onEnchantmentPerformed`：扣等级并从玩家随机源换新种子，
    /// 返回新种子（菜单的 `enchantmentSeed` DataSlot 要用）。
    ///
    /// Official `Player.onEnchantmentPerformed`: subtracts levels, draws a new
    /// seed from the player's random source, and returns it for the menu's
    /// `enchantmentSeed` DataSlot.
    pub(crate) fn on_enchantment_performed(&mut self, levels: i32) -> i32 {
        self.experience.pay_enchantment(levels);
        self.enchantment_seed = self.random.next_int();
        self.last_sent_exp = -1;
        self.enchantment_seed
    }

    /// 改位置，网格跟着更新。广播靠网格找附近的玩家，绕过这里改位置会让玩家漏收包。
    ///
    /// Moves the player and updates the grid. Broadcasts find nearby players through the grid,
    /// so changing the position any other way would make the player miss packets.
    pub(crate) fn set_position(&mut self, grid: &mut PlayerGrid, position: Vec3) {
        let crossed = BlockPos::containing(self.position) != BlockPos::containing(position);
        self.set_position_after_cell_check(grid, position, crossed);
    }

    /// 沿用移动校验的跨格结果更新位置。 / Reuse the movement check when updating position.
    pub(crate) fn set_position_after_cell_check(
        &mut self,
        grid: &mut PlayerGrid,
        position: Vec3,
        crossed: bool,
    ) {
        if crossed {
            use mc_bamboo_blocks::entity::store::{home_section_key, next_section_order};
            if home_section_key(self.position) != home_section_key(position) {
                self.push_order = next_section_order();
            }
            self.in_block_state.take();
        }
        self.position = position;
        if let Some(spot) = &self.report_position {
            spot.update(position);
        }
        grid.place(self.id, position);
    }

    /// 玩家所在的区块。
    pub(crate) fn chunk_pos(&self) -> ChunkPos {
        ChunkPos::containing(self.position.x, self.position.z)
    }

    /// 这名玩家实际的视距：客户端请求的值，但不超过服务端视距，这样区块不会落到客户端范围外。
    pub(crate) fn view_distance(&self, server_view_distance: i32) -> i32 {
        i32::from(self.client.view_distance).clamp(MIN_VIEW_DISTANCE, server_view_distance)
    }

    pub(crate) fn shows_hat(&self) -> bool {
        shows_hat(&self.client)
    }

    /// 四格盔甲里非空的比例，官方 `getArmorCoverPercentage()`。
    pub(crate) fn armor_cover(&self) -> f32 {
        let empty = mc_bamboo_protocol::item::ItemStack::empty();
        let equipment = self.equipment_stacks(&empty);
        PlayerHealth::armor_cover(&equipment)
    }

    /// 按官方枚举顺序读取装备。Equipment in wire ordinal order.
    pub(crate) fn equipment_stacks<'a>(&'a self, fallback: &'a ItemStack) -> [&'a ItemStack; 8] {
        crate::entity_sync::EQUIPMENT_SLOTS
            .map(|slot| self.inventory.equipment(slot).unwrap_or(fallback))
    }

    /// `Entity.getPose()`。别的玩家看到的姿势完全由它（index 6）决定，客户端不会自己推算。
    /// 潜行键按下的那一刻就算蹲下，松开要等 `updatePlayerPose` 查过站不站得直。
    ///
    /// `Entity.getPose()`. Other players see exactly this pose (index 6); clients derive nothing
    /// themselves. Pressing sneak crouches at once, while letting go waits for `updatePlayerPose`
    /// to find room to stand.
    pub(crate) fn pose(&self) -> Pose {
        if self.sync.sleeping {
            return Pose::Sleeping;
        }
        match self.motion.pose() {
            Pose::Standing if self.sync.is_crouching() => Pose::Crouching,
            pose => pose,
        }
    }

    /// 眼睛离脚底多高。
    pub(crate) fn eye_height(&self) -> f64 {
        // 官方 `Avatar.POSES`：睡觉是 `fixed(0.2, 0.2).withEyeHeight(0.2)`；滑翔、游泳（和
        // 爬行）、激流自旋的身体高度都是 0.6，眼高 0.4。
        // Official `Avatar.POSES`: sleeping is `fixed(0.2, 0.2).withEyeHeight(0.2)`;
        // gliding, swimming (also crawling) and the riptide spin all have a 0.6 body and a 0.4
        // eye height.
        if self.sleep.is_some() {
            return f64::from(0.2_f32);
        }
        match self.pose() {
            Pose::FallFlying | Pose::Swimming | Pose::SpinAttack => f64::from(0.4_f32),
            Pose::Crouching => CROUCHING_EYE_HEIGHT,
            _ => STANDING_EYE_HEIGHT,
        }
    }

    /// `Player.getSleepTimer()`：睡着时是床上的计数，醒着时是醒来后的那段计数。
    ///
    /// `Player.getSleepTimer()`: the in-bed counter while asleep, the after-waking
    /// counter otherwise.
    pub(crate) fn sleep_timer(&self) -> i32 {
        self.sleep
            .map_or(self.awake_sleep_counter, |sleep| sleep.counter)
    }

    /// 实体逻辑使用的玩家高度，按 `Avatar.POSES`：趴着的姿势 0.6，蹲下 1.5，其余 1.8。
    ///
    /// Player height for entity logic from `Avatar.POSES`: 0.6 for the low poses, 1.5 crouching,
    /// 1.8 otherwise.
    pub(crate) fn height(&self) -> f32 {
        match self.pose() {
            Pose::FallFlying | Pose::Swimming | Pose::SpinAttack => FALL_FLYING_BODY as f32,
            Pose::Crouching => CROUCHING_HEIGHT as f32,
            _ => STANDING_HEIGHT as f32,
        }
    }

    /// 实体逻辑看到的玩家视图，对应官方 `Level.players()` 里的一个 `Player`。
    /// 这里不筛选旁观者或死亡状态：`getNearestPlayer` 的谓词、
    /// `TargetingConditions` 和 `ExperienceOrb.followNearbyPlayer` 各自按官方条件过滤。
    ///
    /// The player view seen by entity logic, one entry of `Level.players()`.
    /// Spectators and dead players are not filtered here: `getNearestPlayer`'s
    /// predicate, `TargetingConditions` and `ExperienceOrb.followNearbyPlayer`
    /// each apply the official conditions themselves.
    pub(crate) fn view(&self, id: PlayerId) -> PlayerView {
        let main = self.inventory.held(Hand::Main);
        let off = self.inventory.held(Hand::Off);
        PlayerView {
            uid: id.0,
            uuid: Some(*self.uuid.as_bytes()),
            fall_flying: self.sync.is_fall_flying(),
            main_arm_right: self.client.main_hand == HumanoidArm::Right,
            position: self.position,
            delta: self.motion.delta,
            width: (HALF_WIDTH * 2.0) as f32,
            height: self.height(),
            eye_height: self.eye_height() as f32,
            health: self.health.health,
            look_direction: Vec3::view_vector(self.yaw, self.pitch),
            gaze_disguise: self
                .inventory
                .equipment(EquipmentSlot::Head)
                .is_some_and(|stack| {
                    !stack.is_empty()
                        && mc_bamboo_blocks::state::item_is_tagged(
                            stack.item,
                            mc_bamboo_data::tags::item_tags::GAZE_DISGUISE_EQUIPMENT,
                        )
                }),
            // `PiglinAi.isWearingSafeArmor`：按 `EquipmentSlotGroup.ARMOR` 逐槽查 `#piglin_safe_armor`。
            // `PiglinAi.isWearingSafeArmor`: each `EquipmentSlotGroup.ARMOR` slot against
            // `#piglin_safe_armor`.
            piglin_safe_armor: [
                EquipmentSlot::Feet,
                EquipmentSlot::Legs,
                EquipmentSlot::Chest,
                EquipmentSlot::Head,
            ]
            .into_iter()
            .any(|slot| {
                self.inventory.equipment(slot).is_some_and(|stack| {
                    !stack.is_empty()
                        && mc_bamboo_blocks::state::item_is_tagged(
                            stack.item,
                            mc_bamboo_data::tags::item_tags::PIGLIN_SAFE_ARMOR,
                        )
                })
            }),
            // 隐身仍按默认假处理；`armor_cover` 按四格盔甲里非空的比例算。
            // Invisibility stays false; armor cover follows the worn slots.
            alive: !self.health.is_dead_or_dying(),
            spectator: self.absent(),
            creative: self.game_mode == GameMode::Creative,
            flying: self.sync.flying,
            explosion_knockback_resistance: self
                .attributes
                .value(mc_bamboo_data::registries::attribute::EXPLOSION_KNOCKBACK_RESISTANCE),
            game_mode: self.game_mode as i32,
            mining_fatigue: self
                .effects
                .get(mc_bamboo_data::registries::mob_effect::MINING_FATIGUE)
                .map(|instance| (instance.amplifier, instance.duration)),
            sneaking: self.sync.is_crouching(),
            sprinting: self.sync.is_sprinting(),
            swimming: self.motion.swimming,
            invisible: false,
            armor_cover: self.armor_cover(),
            main_hand: if main.is_empty() { 0 } else { main.item },
            off_hand: if off.is_empty() { 0 } else { off.item },
            team: None,
            yaw: self.yaw,
            pitch: self.pitch,
            combat: mc_bamboo_blocks::entity::ctx::PlayerCombat {
                known_movement: self.motion.known_movement,
                in_water: self.motion.was_touching_water,
                in_powder_snow: self.environment.in_powder_snow,
                vehicle: self.riding.vehicle,
                ..self.combat_memory.view(self.entity_ticks)
            },
            effects: mc_bamboo_blocks::entity::ctx::TargetEffects::from_map(&self.effects),
            shoulder_left: self.shoulder.left_variant(),
            shoulder_right: self.shoulder.right_variant(),
        }
    }

    /// 把肩膀字段拆成共享状态，交给 `mc-bamboo-blocks` 的同一份生产逻辑。
    pub(crate) fn shoulder_state(&self) -> mc_bamboo_blocks::entity::shoulder::ShoulderState {
        mc_bamboo_blocks::entity::shoulder::ShoulderState {
            left: self.shoulder.left.clone(),
            right: self.shoulder.right.clone(),
            since: self.shoulder.since,
        }
    }

    /// 把共享状态写回玩家的三个肩膀字段。
    pub(crate) fn apply_shoulder_state(
        &mut self,
        state: mc_bamboo_blocks::entity::shoulder::ShoulderState,
    ) {
        self.shoulder = state;
    }

    /// [`view`](Self::view) 加上按名字查到的队伍。
    pub(crate) fn view_in(
        &self,
        id: PlayerId,
        board: &crate::scoreboard::Scoreboard,
    ) -> PlayerView {
        PlayerView {
            team: board.team_index_of(&self.name),
            ..self.view(id)
        }
    }

    /// 碰撞盒，世界坐标。
    pub(crate) fn bounding_box(&self) -> Aabb {
        self.bounding_box_at(self.position)
    }

    /// 使用当前姿势在指定位置计算碰撞盒。 / Use the current pose at a given position.
    pub(crate) fn bounding_box_at(&self, position: Vec3) -> Aabb {
        let (half_width, height) = match self.pose() {
            Pose::FallFlying | Pose::Swimming | Pose::SpinAttack => {
                (f64::from(0.3_f32), FALL_FLYING_BODY)
            }
            Pose::Crouching => (HALF_WIDTH, CROUCHING_HEIGHT),
            _ => (HALF_WIDTH, STANDING_HEIGHT),
        };
        let Vec3 { x, y, z } = position;
        Aabb::new(
            x - half_width,
            y,
            z - half_width,
            x + half_width,
            y + height,
            z + half_width,
        )
    }
}

/// 按 `PlayerId` 升序列出本岛的玩家，和官方 `ServerLevel.players()` 的进服顺序一致：
/// 实体 ID 单调递增，进服时追加到表尾，离开时删掉。
///
/// Lists this island's players by ascending `PlayerId`, matching the join order
/// of `ServerLevel.players()`: entity ids grow monotonically, joins append and
/// leaves remove.
pub(crate) fn player_views(
    players: &crate::player::PlayerMap,
    board: &crate::scoreboard::Scoreboard,
) -> Vec<PlayerView> {
    players
        .iter()
        .map(|(id, player)| player.view_in(*id, board))
        .collect()
}

/// 算阶段的睡眠快照：按 `PlayerId` 升序，只列睡着或醒来计数还没归零的玩家。
///
/// The compute phase's sleep snapshot, in `PlayerId` order; only players asleep or
/// with a running after-waking counter are listed.
pub(crate) fn player_sleeps(
    players: &crate::player::PlayerMap,
) -> Vec<(i32, mc_bamboo_blocks::entity::ctx::PlayerSleep)> {
    players
        .iter()
        .filter(|(_, player)| player.sleep.is_some() || player.awake_sleep_counter > 0)
        .map(|(id, player)| {
            (
                id.0,
                mc_bamboo_blocks::entity::ctx::PlayerSleep {
                    sleeping: player.sleep.is_some(),
                    timer: player.sleep_timer(),
                },
            )
        })
        .collect()
}

/// 客户端设置里帽子层是不是打开的。
pub(crate) fn shows_hat(client: &ClientInformation) -> bool {
    client.model_customisation & MODEL_PART_HAT != 0
}

#[cfg(test)]
mod tests {
    use super::*;

    fn player_requesting(view_distance: i8) -> Player {
        let client = ClientInformation {
            view_distance,
            ..ClientInformation::default()
        };
        Player::new(
            PlayerId(1),
            Uuid::nil(),
            "Kitten".to_owned(),
            GameMode::Creative,
            client,
            Vec3::default(),
        )
    }

    #[test]
    fn requested_view_distance_stays_between_two_and_the_server_value() {
        assert_eq!(player_requesting(12).view_distance(8), 8);
        assert_eq!(player_requesting(5).view_distance(8), 5);
        assert_eq!(player_requesting(2).view_distance(8), 2);
        assert_eq!(player_requesting(1).view_distance(8), 2);
        assert_eq!(player_requesting(0).view_distance(8), 2);
        assert_eq!(player_requesting(-5).view_distance(8), 2);
        assert_eq!(player_requesting(i8::MAX).view_distance(32), 32);
        assert_eq!(player_requesting(i8::MIN).view_distance(2), 2);
    }

    #[test]
    fn chunk_position_rounds_down() {
        let mut player = player_requesting(2);

        let mut grid = PlayerGrid::default();
        player.set_position(&mut grid, Vec3::new(-0.5, 500.0, 16.0));
        assert_eq!(player.chunk_pos(), ChunkPos::new(-1, 1));

        player.set_position(&mut grid, Vec3::new(3.0e7, 0.0, -3.0e7));
        assert_eq!(player.chunk_pos(), ChunkPos::new(1_875_000, -1_875_000));
    }

    #[test]
    fn hat_follows_the_model_customisation_bit() {
        let mut player = player_requesting(2);

        assert!(!player.shows_hat());
        player.client.model_customisation = 0x7f;
        assert!(player.shows_hat());
        player.client.model_customisation = 0x3f;
        assert!(!player.shows_hat());
    }
}
