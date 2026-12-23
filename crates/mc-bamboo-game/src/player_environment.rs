//! 玩家的环境伤害：摔落、溺水、着火 / 岩浆 / 火焰方块、窒息（卡在方块里）、
//! 虚空、仙人掌 / 甜浆果 / 岩浆块、细雪冻伤。
//!
//! 官方入口：`Entity.baseTick`（`lavaHurt`、`checkInsideBlocks`、
//! `remainingFireTicks % 20`）、`LivingEntity.baseTick`（`decreaseAirSupply`、
//! `isInWall`、`y < minY-64`）、`Entity.causeFallDamage` →
//! `LivingEntity.calculateFallDamage` / `calculateFallPower`。
//! 伤害统一走 [`crate::player_hurt::hurt_player`]，不复制减伤 / 死亡 / 发包链路。
//!
//! 假世界只跑这几段独立入口（见 `MobOracle.playEnv` 的注释）；完整
//! `ServerPlayer.tick()` 需要连接层和区块票，和本模块比较的字段无关。
//!
//! Player environment damage. Everything routes through the shared hurt path.
//! All new state is a relative countdown, never an island-clock instant.

use mc_bamboo_blocks::{
    BlockState, Effect, World,
    entity::{
        hooks::{CombustCause, EntityHooks, Subject},
        inside_effects::{InsideEffect, StepCollector},
        landing,
        mob::{DamageKind, DamageSource, equipment::is_armor_slot},
    },
    game_event::{GameEvent, dispatch::EventContext},
};
use mc_bamboo_core::{Aabb, BlockPos, Vec3};
use mc_bamboo_data::{
    blocks,
    registries::{attribute, custom_stat, entity_type, mob_effect},
    sounds,
    tags::{fluid_tags, item_tags::FREEZE_IMMUNE_WEARABLES},
};

use mc_bamboo_protocol::packet::play::{GameMode, Sound};

use crate::{inbound::PlayerId, player::Player, player_move, region::Region};

/// 官方 `Entity.MAX_AIR_SUPPLY` / `Player.getMaxAirSupply()`。
pub const MAX_AIR: i32 = 300;
/// `shouldTakeDrowningDamage()` 的阈值：`air <= -20`。
const DROWN_AT: i32 = -20;
/// 官方 `Entity.getFireImmuneTicks()`：玩家是 0，没着火时 `remainingFireTicks`
/// 被设成 `-0`。这里只用一个整数表示剩余刻数。
const FIRE_TICKS_PER_SECOND: i32 = 20;
/// `Player.getFireImmuneTicks()`：没着火时 `remainingFireTicks` 是 -20。
const FIRE_IMMUNE_TICKS: i32 = 20;
/// 细雪每刻涨的冻结值上限，官方 `Entity.TICKS_FROZEN_MAX` = 140。
const MAX_FROZEN: i32 = 140;
const FREEZE_DAMAGE_INTERVAL: i32 = 40;
/// 官方 `LivingEntity.calculateFallPower` 的 `1.0E-6` 容差。
const FALL_EPSILON: f64 = 1.0e-6;

/// 玩家身上按实体存的那部分环境状态。全是相对倒计时 / 累计量。
///
/// Per-player environment state. All relative counters, never absolute time.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Environment {
    /// `Entity.remainingFireTicks`：正数表示着火，0 表示没着火。
    pub remaining_fire_ticks: i32,
    /// `Entity.airSupply`。
    pub air_supply: i32,
    /// 这一刻装备修饰符更新前的氧气加成，仅供本次环境刻读取。
    /// Oxygen bonus before the equipment refresh, consumed by this environment tick.
    pub oxygen_before_equipment: Option<f64>,
    /// `Entity.ticksFrozen`（细雪）。
    pub ticks_frozen: i32,
    /// 这一刻眼睛是否在细雪里（`inPowderSnow`），下一刻清零。
    pub in_powder_snow: bool,
    /// 这一刻的 `applyEffectsFromBlocks` 跑过细雪的 `FREEZE`（官方 `isInPowderSnow` 的来源）：
    /// `baseTick` 开头（[`tick_environment`]）清掉，移动收尾的冻结结算（[`settle_freeze`]）读它。
    ///
    /// Whether this tick's `applyEffectsFromBlocks` ran powder snow's `FREEZE` (where vanilla's
    /// `isInPowderSnow` comes from): cleared at the start of `baseTick` ([`tick_environment`])
    /// and read by the freeze update at the end of the move ([`settle_freeze`]).
    pub froze_this_tick: bool,
}

impl Default for Environment {
    fn default() -> Self {
        Self {
            remaining_fire_ticks: 0,
            air_supply: MAX_AIR,
            oxygen_before_equipment: None,
            ticks_frozen: 0,
            in_powder_snow: false,
            froze_this_tick: false,
        }
    }
}

impl Environment {
    /// 官方 `PlayerData`：Fire / Air / TicksFrozen。
    pub fn save(&self, data: &mut mc_bamboo_storage::player_data::PlayerData) {
        // `Entity.saveWithoutId`：`putShort("Fire", (short) remainingFireTicks)`，按位截断；
        // `Air` 由存档层写的时候截断。
        // `Entity.saveWithoutId`: `putShort("Fire", (short) remainingFireTicks)` keeps the low
        // bits; the storage layer narrows `Air` when it writes.
        data.fire = self.remaining_fire_ticks as i16;
        data.air = self.air_supply;
        data.ticks_frozen = self.ticks_frozen;
    }

    pub fn restore(&mut self, data: &mc_bamboo_storage::player_data::PlayerData) {
        self.remaining_fire_ticks = i32::from(data.fire);
        self.air_supply = data.air;
        self.ticks_frozen = data.ticks_frozen;
        self.in_powder_snow = false;
        self.froze_this_tick = false;
    }
}

/// 以刻数点燃玩家。 / Ignite a player for a duration in ticks.
pub(crate) fn ignite_for_ticks(region: &mut Region, id: PlayerId, ticks: i32) {
    if let Some(player) = region.players.get_mut(&id) {
        ignite_player(player, ticks);
    }
}

/// `LivingEntity.igniteForTicks` 先按属性缩放并向上取整，再交给 Entity 延长燃烧、清除冻结。
/// Scale and round up before extending the burn and clearing freeze.
pub(crate) fn ignite_player(player: &mut Player, ticks: i32) {
    let burning = player.attributes.value(attribute::BURNING_TIME);
    let ticks = mc_bamboo_core::mth::ceil(f64::from(ticks) * burning);
    if player.environment.remaining_fire_ticks < ticks {
        set_player_fire_ticks(player, ticks);
    }
    set_ticks_frozen(player, 0);
    player.sync.metadata_dirty = true;
}

/// 闪电先增加一刻，结果恰为零时才按 8 秒点燃并清除冻结。
///
/// Lightning adds one tick, igniting for eight seconds and clearing freeze when the result is zero.
pub(crate) fn lightning_fire(player: &mut Player, hooks: &EntityHooks, bolt: i32) {
    let ticks = player.environment.remaining_fire_ticks.wrapping_add(1);
    if ticks >= 0
        && rejects_combust(
            hooks,
            player,
            CombustCause::Lightning,
            Some(bolt),
            if ticks == 0 {
                8 * FIRE_TICKS_PER_SECOND
            } else {
                1
            },
        )
    {
        return;
    }
    set_player_fire_ticks(player, ticks);
    if player.environment.remaining_fire_ticks == 0 {
        ignite_player(player, 8 * FIRE_TICKS_PER_SECOND);
    }
    player.sync.metadata_dirty = true;
}

/// `Player.setRemainingFireTicks`：能力无敌（创造和旁观）的玩家最多保留 1 刻。
///
/// `Player.setRemainingFireTicks`: ability invulnerability (creative and spectator) caps the
/// timer at one tick.
pub(crate) fn set_player_fire_ticks(player: &mut Player, ticks: i32) {
    player.environment.remaining_fire_ticks =
        if matches!(player.game_mode, GameMode::Creative | GameMode::Spectator) {
            ticks.min(1)
        } else {
            ticks
        };
}

/// `Entity.clearFire`：`setRemainingFireTicks(min(0, 剩余刻数))`。
///
/// `Entity.clearFire`: `setRemainingFireTicks(min(0, remaining))`.
pub(crate) fn clear_fire(region: &mut Region, id: PlayerId) {
    if let Some(player) = region.players.get_mut(&id) {
        clear_player_fire(player);
    }
}

/// [`clear_fire`] 落在一名玩家上。 / [`clear_fire`] on one player.
fn clear_player_fire(player: &mut Player) {
    if player.environment.remaining_fire_ticks > 0 {
        player.environment.remaining_fire_ticks = 0;
        player.sync.metadata_dirty = true;
    }
}

/// 玩家 `applyEffectsFromBlocks` 的收集器里排着的一个动作。
///
/// One action queued in the collector of the player's `applyEffectsFromBlocks`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum InsideAction {
    /// 收集器自己的五种效果。 / One of the collector's own five effects.
    Effect(InsideEffect),
    /// `BaseFireBlock.entityInside` 排在 `FIRE_IGNITE` 之后的 `hurt(inFire, fireDamage)`。
    ///
    /// The `hurt(inFire, fireDamage)` a fire block queues after `FIRE_IGNITE`.
    HurtInFire(f32),
    /// `Entity.lavaHurt`，排在 `LAVA_IGNITE` 之后。 / `Entity.lavaHurt`, after `LAVA_IGNITE`.
    LavaHurt,
    /// `LayeredCauldronBlock.entityInside` 排在 `EXTINGUISH` 之前的那一步：着火时让锅降一层，
    /// 状态是访问时读到的那一份。
    ///
    /// The step a layered cauldron queues before `EXTINGUISH`: while burning, lower it one
    /// level, with the state read at the visit.
    CauldronOnFire(BlockPos, BlockState),
    /// `PowderSnowBlock.entityInside` 排在 `EXTINGUISH` 之前的那一步：着火时烧掉这格细雪。
    ///
    /// The step powder snow queues before `EXTINGUISH`: while burning, melt the snow.
    MeltPowderSnow(BlockPos),
}

impl From<InsideEffect> for InsideAction {
    fn from(effect: InsideEffect) -> Self {
        Self::Effect(effect)
    }
}

/// 玩家的 `InsideBlockEffectApplier.StepBasedCollector`。
pub(crate) type InsideCollector = StepCollector<InsideAction>;

/// `BaseFireBlock.entityInside`：火是 1 点、灵魂火是 2 点。
///
/// `BaseFireBlock.entityInside`: 1 damage for fire, 2 for soul fire.
pub(crate) fn fire_inside(collector: &mut InsideCollector, state: BlockState) {
    let damage = if state.is(blocks::SOUL_FIRE) {
        2.0
    } else {
        1.0
    };
    collector.apply(InsideEffect::ClearFreeze);
    collector.apply(InsideEffect::FireIgnite);
    collector.run_after(InsideEffect::FireIgnite, InsideAction::HurtInFire(damage));
}

/// `LavaFluid.entityInside` 和 `LavaCauldronBlock.entityInside`。
pub(crate) fn lava_inside(collector: &mut InsideCollector) {
    collector.apply(InsideEffect::ClearFreeze);
    collector.apply(InsideEffect::LavaIgnite);
    collector.run_after(InsideEffect::LavaIgnite, InsideAction::LavaHurt);
}

/// 流体的 `entityInside`：岩浆点着烫人，水灭火，别的流体没有。
///
/// A fluid's `entityInside`: lava ignites and burns, water extinguishes, nothing else.
pub(crate) fn fluid_inside(collector: &mut InsideCollector, state: BlockState) {
    let fluid = state.fluid();
    if fluid.is_tagged(fluid_tags::LAVA) {
        lava_inside(collector);
    } else if fluid.is_tagged(fluid_tags::WATER) {
        collector.apply(InsideEffect::Extinguish);
    }
}

/// `LayeredCauldronBlock.entityInside`（水锅、细雪锅）。
pub(crate) fn cauldron_inside(collector: &mut InsideCollector, pos: BlockPos, state: BlockState) {
    collector.run_before(
        InsideEffect::Extinguish,
        InsideAction::CauldronOnFire(pos, state),
    );
    collector.apply(InsideEffect::Extinguish);
}

/// `PowderSnowBlock.entityInside` 排进收集器的那部分（卡住和雪花在调用方）。
///
/// The part of `PowderSnowBlock.entityInside` that goes into the collector (the slowdown and
/// the snowflakes stay with the caller).
pub(crate) fn powder_snow_inside(collector: &mut InsideCollector, pos: BlockPos) {
    collector.run_before(InsideEffect::Extinguish, InsideAction::MeltPowderSnow(pos));
    collector.apply(InsideEffect::Freeze);
    collector.apply(InsideEffect::Extinguish);
}

/// 进格子之前记下的火和冻结：`wasOnFire`、`wasFreezing` 和那时的剩余刻数。
///
/// The fire and freeze state before the cells: `wasOnFire`, `wasFreezing` and the remaining
/// ticks at that point.
#[derive(Debug, Clone, Copy)]
pub(crate) struct BlockEffectsStart {
    was_on_fire: bool,
    was_freezing: bool,
    fire_before: i32,
}

impl BlockEffectsStart {
    pub(crate) fn of(player: &Player) -> Self {
        Self {
            was_on_fire: is_on_fire(player),
            was_freezing: player.environment.ticks_frozen > 0,
            fire_before: player.environment.remaining_fire_ticks,
        }
    }
}

/// 玩家 `applyEffectsFromBlocks` 在格子之后的那一段：`applyAndClear` 跑排着的动作（每个之前看
/// 人还活着），`isInRain()` 时 `clearFire`，火灭了或冻结解了就放熄火声，没着火、剩余刻数也没涨
/// 就设成 `-getFireImmuneTicks()`。雨只在着火时才查：不着火时 `clearFire` 什么都不改。
///
/// The part of the player's `applyEffectsFromBlocks` after the cells: `applyAndClear` runs the
/// queued actions (each only while alive), `isInRain()` runs `clearFire`, a fire put out or a
/// freeze cleared plays the extinguish sound, and with no fire and no growth the timer becomes
/// `-getFireImmuneTicks()`. Rain is only checked while burning: otherwise `clearFire` changes
/// nothing.
pub(crate) fn finish_block_effects(
    region: &mut Region,
    id: PlayerId,
    start: BlockEffectsStart,
    mut collector: InsideCollector,
) {
    collector.flush_step();
    for action in collector.take_actions() {
        if !region
            .players
            .get(&id)
            .is_some_and(|player| !player.dead && player.health.health > 0.0)
        {
            break;
        }
        run_inside_action(region, id, action);
    }
    let Some(player) = region.players.get(&id) else {
        return;
    };
    if is_on_fire(player) {
        let cells = rain_cells(player);
        if in_rain(region, cells) {
            clear_fire(region, id);
        }
    }
    let Some(player) = region.players.get_mut(&id) else {
        return;
    };
    if let Some(pitch) = block_effects_tail(player, start) {
        let position = player.position();
        play_player_sound(
            region,
            position,
            sounds::sound_event("minecraft:entity.generic.extinguish_fire"),
            0.7,
            pitch,
        );
    }
}

pub(crate) fn set_ticks_frozen(player: &mut Player, ticks: i32) {
    if player.environment.ticks_frozen != ticks {
        player.environment.ticks_frozen = ticks;
        player.sync.mark_frozen_ticks_dirty();
    }
}

fn can_freeze(player: &Player) -> bool {
    player.game_mode != GameMode::Spectator
        && !crate::entity_sync::EQUIPMENT_SLOTS
            .into_iter()
            .filter(|&slot| is_armor_slot(slot))
            .filter_map(|slot| player.inventory.equipment(slot))
            .any(|stack| {
                !stack.is_empty()
                    && mc_bamboo_blocks::state::item_is_tagged(stack.item, FREEZE_IMMUNE_WEARABLES)
            })
        && !mc_bamboo_data::in_tag(
            "minecraft:entity_type",
            "minecraft:freeze_immune_entity_types",
            entity_type::PLAYER,
        )
}

/// 燃烧或冻伤都可能在本刻让饱食回血计时重新开始。
/// Burning or freezing can restart the food regeneration timer on the same tick.
pub(crate) fn defer_food_for_damage(player: &Player) -> bool {
    let fire = player.environment.remaining_fire_ticks;
    if fire > 0 && fire % FIRE_TICKS_PER_SECOND == 0 {
        return true;
    }
    player.entity_ticks % FREEZE_DAMAGE_INTERVAL == 0
        && !matches!(player.game_mode, GameMode::Creative | GameMode::Spectator)
        && player_move::max_freeze_gain(player)
            >= MAX_FROZEN
                .saturating_sub(player.environment.ticks_frozen)
                .max(0) as usize
}

/// `LivingEntity.aiStep` 在方块效果之后结算冻结，再用本刻的冻结值和实体刻数判冻伤。
///
/// `LivingEntity.aiStep` settles freezing after block effects, then checks the current
/// frozen ticks and entity age for freeze damage.
pub(crate) fn settle_freeze(region: &mut Region, id: PlayerId) {
    let Some(player) = region.players.get_mut(&id) else {
        return;
    };
    let in_powder_snow = std::mem::take(&mut player.environment.froze_this_tick);
    let frozen = player.environment.ticks_frozen;
    if frozen == 0 {
        return;
    }
    let can_freeze = can_freeze(player);
    if !in_powder_snow || !can_freeze {
        set_ticks_frozen(player, frozen.wrapping_sub(2).max(0));
    }
    if player.entity_ticks % FREEZE_DAMAGE_INTERVAL == 0
        && player.environment.ticks_frozen >= MAX_FROZEN
        && can_freeze
    {
        hurt(region, id, DamageKind::Freeze, 1.0);
    }
}

/// `applyEffectsFromBlocks` 雨之后的尾巴：火灭了或冻结解了就取熄火声的音高（玩家自己的随机源，
/// 返回给调用方去放），没着火、剩余刻数也没涨就设成 `-getFireImmuneTicks()`。
///
/// The tail of `applyEffectsFromBlocks` after the rain: a fire put out or a freeze cleared
/// draws the extinguish pitch from the player's own random (returned for the caller to play),
/// and with no fire and no growth the timer becomes `-getFireImmuneTicks()`.
fn block_effects_tail(player: &mut Player, start: BlockEffectsStart) -> Option<f32> {
    let on_fire = is_on_fire(player);
    let extinguished = (start.was_on_fire && !on_fire)
        || (start.was_freezing && player.environment.ticks_frozen <= 0);
    let gained = player.environment.remaining_fire_ticks > start.fire_before;
    let pitch =
        extinguished.then(|| 1.6 + (player.random.next_float() - player.random.next_float()) * 0.4);
    if !on_fire && !gained {
        set_player_fire_ticks(player, -FIRE_IMMUNE_TICKS);
    }
    pitch
}

/// 活塞推一名玩家时的 `applyEffectsFromBlocks(old, new)`：推之前记下的起点、收集器，以及
/// `isAlive()` 为假之后不再进格子的标记。
///
/// `applyEffectsFromBlocks(old, new)` while a piston pushes a player: the start state taken
/// before the push, the collector, and whether `isAlive()` already stopped the cells.
pub(crate) struct PushEffects {
    pub(crate) id: PlayerId,
    pub(crate) start: BlockEffectsStart,
    pub(crate) collector: InsideCollector,
    pub(crate) stopped: bool,
    /// 这次推动里已经贴着蜂蜜块滑过一回（之后的蜂蜜块不再算）。
    /// Already slid down a honey block once in this push (later honey cells do not count).
    pub(crate) honey_slid: bool,
}

impl PushEffects {
    pub(crate) fn start(player: &Player) -> Self {
        Self {
            id: player.id,
            start: BlockEffectsStart::of(player),
            collector: InsideCollector::new(),
            stopped: false,
            honey_slid: false,
        }
    }
}

/// 活塞推完一名玩家，`applyAndClear` 那一段：玩家身上的效果当场改，写世界的（降锅、烧细雪）
/// 按先后交回。着火和熔岩的伤害不在这里打：玩家同一刻自己的 `applyEffectsFromBlocks` 还会在
/// 原地再收集一次，那一次照打（官方这里先打中，自己那一次落在受伤无敌里）。
///
/// `applyAndClear` after a piston pushed a player: effects on the player apply at once, the
/// world writes (lowering cauldrons, melting snow) come back in order. Fire and lava damage
/// are left out: the player's own `applyEffectsFromBlocks` collects again in place and deals
/// them there (vanilla hits here first and its own pass lands in the hurt cooldown).
pub(crate) fn run_pushed_actions(
    player: &mut Player,
    random: &mc_bamboo_blocks::LevelRandom,
    hooks: &EntityHooks,
    mut collector: InsideCollector,
) -> Vec<mc_bamboo_blocks::world::block_push::PushFollowUp> {
    use mc_bamboo_blocks::world::block_push::PushFollowUp;
    collector.flush_step();
    let mut follow_ups = Vec::new();
    for action in collector.take_actions() {
        if player.dead || player.health.health <= 0.0 {
            break;
        }
        match action {
            InsideAction::Effect(effect) => player_effect(player, hooks, random, effect),
            InsideAction::HurtInFire(_) | InsideAction::LavaHurt => {}
            InsideAction::CauldronOnFire(pos, state) => {
                if is_on_fire(player) {
                    follow_ups.push(PushFollowUp::CauldronOnFire { pos, state });
                }
            }
            InsideAction::MeltPowderSnow(pos) => {
                if is_on_fire(player) {
                    follow_ups.push(PushFollowUp::MeltPowderSnow { pos });
                }
            }
        }
    }
    follow_ups
}

/// 活塞推完一名玩家，收集器之后的那一段：`raining` 是雨的两格查下来的结果（只在着火时才查），
/// 熄火声排在写世界的动作后面。
///
/// After the collector, for a player a piston pushed: `raining` is the two rain cells'
/// answer (only asked while burning); the extinguish sound goes after the world writes.
pub(crate) fn finish_pushed_block_effects(
    player: &mut Player,
    start: BlockEffectsStart,
    raining: bool,
    follow_ups: &mut Vec<mc_bamboo_blocks::world::block_push::PushFollowUp>,
) {
    if raining {
        clear_player_fire(player);
    }
    if let Some(pitch) = block_effects_tail(player, start) {
        follow_ups.push(mc_bamboo_blocks::world::block_push::PushFollowUp::Sound {
            position: player.position(),
            sound: sounds::sound_event("minecraft:entity.generic.extinguish_fire"),
            volume: 0.7,
            pitch,
        });
    }
}

/// `Entity.isInRain` 看的两格：脚下那一格和 `(blockX, 碰撞盒顶, blockZ)`。
///
/// The two cells `Entity.isInRain` checks: the feet cell and `(blockX, box top, blockZ)`.
pub(crate) fn rain_cells(player: &Player) -> [BlockPos; 2] {
    let feet = BlockPos::containing(player.position());
    let top = BlockPos::containing(Vec3::new(
        f64::from(feet.x),
        player_move::movement_box(player).max_y,
        f64::from(feet.z),
    ));
    [feet, top]
}

/// `Entity.isInRain`：[`rain_cells`] 里有一格在下雨。
///
/// `Entity.isInRain`: rain at either of the [`rain_cells`].
fn in_rain(region: &mut Region, [feet, top]: [BlockPos; 2]) -> bool {
    let (mut level, ticks) = region.block_level();
    let world = World::new(&mut level, ticks);
    world.is_raining_at(feet) || world.is_raining_at(top)
}

/// `LivingEntity.igniteForTicks(floor(seconds * 20))`：乘上 `BURNING_TIME` 属性向上取整，再走
/// `Entity.igniteForTicks`。
///
/// `LivingEntity.igniteForTicks(floor(seconds * 20))`: times the `BURNING_TIME` attribute,
/// rounded up, then `Entity.igniteForTicks`.
fn ignite_player_for_seconds(player: &mut Player, seconds: f32) {
    let ticks = mc_bamboo_core::mth::floor_f32(seconds * 20.0);
    ignite_player(player, ticks);
}

/// 和生物共用点火事件，伤害仍由各自的受伤路径结算。
/// Share ignition with mobs while leaving damage to the respective hit paths.
#[inline]
pub(crate) fn rejects_combust(
    hooks: &EntityHooks,
    player: &Player,
    cause: CombustCause,
    source: Option<i32>,
    ticks: i32,
) -> bool {
    hooks.rejects_combust(|| Some(player.entity_subject()), cause, source, ticks)
}

impl Player {
    pub(crate) fn entity_subject(&self) -> Subject {
        Subject {
            uid: self.id.0,
            uuid: *self.uuid.as_bytes(),
            kind: entity_type::PLAYER,
            position: self.position(),
        }
    }
}

/// 收集器的五种效果落在玩家身上。
///
/// The collector's five effects applied to a player.
fn player_effect(
    player: &mut Player,
    hooks: &EntityHooks,
    random: &mc_bamboo_blocks::LevelRandom,
    effect: InsideEffect,
) {
    match effect {
        // `InsideBlockEffectType.FREEZE`：记下在细雪里，冻结刻加一（上限 `getTicksRequiredToFreeze`）。
        // `InsideBlockEffectType.FREEZE`: note the powder snow, then add a frozen tick if susceptible.
        InsideEffect::Freeze => {
            player.environment.froze_this_tick = true;
            if can_freeze(player) {
                let ticks = player
                    .environment
                    .ticks_frozen
                    .wrapping_add(1)
                    .min(MAX_FROZEN);
                set_ticks_frozen(player, ticks);
            }
        }
        InsideEffect::ClearFreeze => set_ticks_frozen(player, 0),
        // `BaseFireBlock.fireIgnite`：还在 `-getFireImmuneTicks()` 里时每刻只加 1；
        // 否则服务端玩家加世界随机源的 `nextInt(1, 3)`；不是负数了就 `igniteForSeconds(8)`。
        // `BaseFireBlock.fireIgnite`: still below zero adds just 1; otherwise a server player
        // adds the level random's `nextInt(1, 3)`; once not negative, `igniteForSeconds(8)`.
        InsideEffect::FireIgnite => {
            let remaining = player.environment.remaining_fire_ticks;
            let step = if remaining < 0 {
                1
            } else {
                random.source().next_int_between(1, 3)
            };
            let next = remaining.wrapping_add(step);
            if next >= 0 && rejects_combust(hooks, player, CombustCause::Fire, None, 160) {
                return;
            }
            set_player_fire_ticks(player, next);
            if player.environment.remaining_fire_ticks >= 0 {
                ignite_player_for_seconds(player, 8.0);
            }
        }
        InsideEffect::LavaIgnite => {
            if !rejects_combust(hooks, player, CombustCause::Lava, None, 300) {
                ignite_player_for_seconds(player, 15.0);
            }
        }
        InsideEffect::Extinguish => clear_player_fire(player),
    }
}

fn run_inside_action(region: &mut Region, id: PlayerId, action: InsideAction) {
    match action {
        InsideAction::Effect(effect) => {
            let Region {
                players, random, ..
            } = region;
            if let Some(player) = players.get_mut(&id) {
                player_effect(player, &region.entities.hooks, random, effect);
            }
        }
        InsideAction::HurtInFire(damage) => hurt(region, id, DamageKind::InFire, damage),
        // `Entity.lavaHurt`：烫到了就放 `GENERIC_BURN`，`playSound(null, ...)`，音量 0.4，
        // 音高 `2 + nextFloat() * 0.4`（玩家自己的随机源）。
        // `Entity.lavaHurt`: a hit plays `GENERIC_BURN` via `playSound(null, ...)` at volume
        // 0.4 and pitch `2 + nextFloat() * 0.4` from the player's own random.
        InsideAction::LavaHurt => {
            let hurt = crate::player_hurt::hurt_player(
                region,
                id,
                DamageSource::environment(DamageKind::Lava),
                4.0,
                &mut None,
            );
            if hurt && let Some(player) = region.players.get_mut(&id) {
                let pitch = 2.0 + player.random.next_float() * 0.4;
                let position = player.position();
                play_player_sound(
                    region,
                    position,
                    sounds::sound_event("minecraft:entity.generic.burn"),
                    0.4,
                    pitch,
                );
            }
        }
        InsideAction::CauldronOnFire(pos, state) => {
            if !region
                .players
                .get(&id)
                .is_some_and(|player| is_on_fire(player))
            {
                return;
            }
            let effects = {
                let (mut level, ticks) = region.block_level();
                let mut world = World::new(&mut level, ticks);
                if world.player_may_interact(id.0, pos) {
                    mc_bamboo_blocks::behaviour::misc::handle_entity_on_fire_inside(
                        &mut world, id.0, pos, state,
                    );
                }
                world.into_effects()
            };
            crate::interaction::send_effects(region, Some(id), &effects);
        }
        // 玩家不看 `mobGriefing`，只要着火并且 `ServerPlayer.mayInteract`。
        // Players ignore `mobGriefing`; burning and `ServerPlayer.mayInteract` suffice.
        InsideAction::MeltPowderSnow(pos) => {
            if !region
                .players
                .get(&id)
                .is_some_and(|player| is_on_fire(player))
            {
                return;
            }
            let effects = {
                let (mut level, ticks) = region.block_level();
                let mut world = World::new(&mut level, ticks);
                if world.player_may_interact(id.0, pos)
                    && !world.vetoes_entity_change(id.0, pos, BlockState::AIR)
                {
                    world.destroy_block(pos, false, 512);
                }
                world.into_effects()
            };
            crate::interaction::send_effects(region, Some(id), &effects);
        }
    }
}

/// `level.playSound(null, x, y, z, sound, PLAYERS, volume, pitch)`：谁都听得见。
///
/// `level.playSound(null, x, y, z, sound, PLAYERS, volume, pitch)`: heard by everyone.
fn play_player_sound(region: &mut Region, position: Vec3, sound: u16, volume: f32, pitch: f32) {
    let effects = {
        let (mut level, ticks) = region.block_level();
        let mut world = World::new(&mut level, ticks);
        world.play_sound(position, sound, sounds::PLAYERS, volume, pitch, false);
        world.drain_effects()
    };
    crate::interaction::send_effects(region, None, &effects);
}

/// `Entity.playEntityOnFireExtinguishedSound`：`playSound(null, ...)`，谁都听得见，声源是玩家的
/// `PLAYERS`，音量 0.7，音高 `1.6 + (nextFloat() - nextFloat()) * 0.4`（玩家自己的随机源）。
///
/// `Entity.playEntityOnFireExtinguishedSound`: `playSound(null, ...)`, heard by everyone, in the
/// player's `PLAYERS` source at volume 0.7 and pitch `1.6 + (nextFloat() - nextFloat()) * 0.4`
/// from the player's own random.
fn play_extinguished_sound(region: &mut Region, id: PlayerId) {
    let Some(player) = region.players.get_mut(&id) else {
        return;
    };
    let pitch = 1.6 + (player.random.next_float() - player.random.next_float()) * 0.4;
    let position = player.position();
    play_player_sound(
        region,
        position,
        sounds::sound_event("minecraft:entity.generic.extinguish_fire"),
        0.7,
        pitch,
    );
}

/// `LivingEntity.extinguishFire`：活着且着火的玩家放灭火声（音高用玩家自己的随机源），
/// 再 `clearFire`。
///
/// `LivingEntity.extinguishFire`: a living, burning player plays the extinguish sound (the
/// pitch from the player's own random), then `clearFire`.
pub(crate) fn extinguish_fire(region: &mut Region, id: PlayerId) {
    let Some(player) = region.players.get(&id) else {
        return;
    };
    if player.health.health <= 0.0 || !is_on_fire(player) {
        return;
    }
    play_extinguished_sound(region, id);
    clear_fire(region, id);
}

/// 玩家有没有着火（实体数据位 0 用）。
pub(crate) fn is_on_fire(player: &Player) -> bool {
    player.environment.remaining_fire_ticks > 0
}

/// 移动包的落地记录，包含这一包位移和追加这段位移之前的摔落距离。
/// Landing record for a move packet, with its movement and pre-packet fall distance.
pub(crate) struct Landing {
    pub movement: Vec3,
    pub before: f64,
}

fn fall_power(player: &Player, distance: f64) -> f64 {
    distance + FALL_EPSILON - player.attributes.value(attribute::SAFE_FALL_DISTANCE)
}

fn calculate_fall_damage(player: &Player, distance: f64, multiplier: f32) -> i32 {
    let power = fall_power(player, distance);
    mc_bamboo_core::mth::floor(
        power * f64::from(multiplier) * player.attributes.value(attribute::FALL_DAMAGE_MULTIPLIER),
    )
    .max(0)
}

/// 普通方块的摔落伤害，用于独立的伤害场景。
/// Fall damage on an ordinary block, for isolated damage cases.
#[cfg(any(test, feature = "oracle-samples"))]
pub(crate) fn fall_damage(player: &Player, distance: f64) -> i32 {
    calculate_fall_damage(player, distance, 1.0)
}

/// `Entity.doCheckFallDamage` 的落地分支。
/// The landing branch of `Entity.doCheckFallDamage`.
pub(crate) fn on_land(region: &mut Region, id: PlayerId, impact: Landing) {
    let Some(player) = region.players.get(&id) else {
        return;
    };
    let distance = player.motion.fall_distance;
    let position = player.position();
    let body = player_move::movement_box(player);
    let mut collision = player_move::move_context(player);
    if let mc_bamboo_blocks::CollisionContext::Entity(context) = &mut collision {
        context.fall_distance = impact.before;
    }
    let context = EventContext {
        sneaking: player.sync.shift_key_down,
        spectator: player.game_mode == GameMode::Spectator,
        source_player: Some(id.0),
        source_entity: Some(id.0),
        ..Default::default()
    };
    let power = fall_power(player, impact.before);
    let supports = landing::support_slice(body);
    let (supporting, pos, state) = {
        let (mut level, ticks) = region.block_level();
        let world = World::new(&mut level, ticks);
        let supporting = world
            .find_supporting_block(position, supports, collision)
            .or_else(|| {
                let previous = supports.moved(-impact.movement.x, 0.0, -impact.movement.z);
                world.find_supporting_block(position, previous, collision)
            });
        let pos = landing::on_pos_legacy(position, supporting, |pos| world.block_state(pos));
        (supporting, pos, world.block_state(pos))
    };
    if impact.before > 0.0
        && let Some((at, count)) = landing::fall_particles(position, pos, state, power)
    {
        crate::entity_tracking::send_landing_particles(region, at, state, count);
    }
    match state.block().default_state {
        blocks::FARMLAND | blocks::TURTLE_EGG => {
            let width = (body.max_x - body.min_x) as f32;
            let height = (body.max_y - body.min_y) as f32;
            // 官方 `FarmlandBlock.fallOn` / `TurtleEggBlock.canDestroyEgg`：玩家踩踏只看
            // 出生点保护。农田先取随机数再判保护；海龟蛋先判保护，受保护时不取随机数。
            // Official `FarmlandBlock.fallOn` / `TurtleEggBlock.canDestroyEgg`: a
            // player's trampling depends only on spawn protection. Farmland rolls
            // before the check; turtle eggs check first and do not roll when protected.
            let protected = crate::spawn_protection::protects(region, id, pos);
            let (mut level, ticks) = region.block_level();
            let mut world = World::new(&mut level, ticks);
            if state.is(blocks::FARMLAND) {
                let roll = world.random().next_float();
                if f64::from(roll) < distance - 0.5
                    && !protected
                    && landing::can_trample_farmland(width, height)
                    && !world.vetoes_entity_change(id.0, pos, BlockState(blocks::DIRT))
                {
                    landing::turn_farmland_to_dirt(&mut world, pos, context, None);
                }
            } else if !protected {
                landing::trample_turtle_egg(&mut world, id.0, pos, 3);
            }
            let effects = world.into_effects();
            crate::interaction::send_effects(region, Some(id), &effects);
        }
        blocks::HONEY_BLOCK => {
            play_landing_sound(
                region,
                id,
                sounds::sound_event("minecraft:block.honey_block.slide"),
                1.0,
                1.0,
            );
            crate::interaction::send_effects(
                region,
                Some(id),
                &[Effect::EntityEvent {
                    entity: id.0,
                    event: 54,
                }],
            );
        }
        blocks::POWDER_SNOW if distance >= 4.0 => {
            play_player_fall_sound(region, id, distance >= 7.0);
        }
        _ => {}
    }
    if let Some((adjusted, multiplier, kind)) =
        landing::fall_damage(state, distance, context.sneaking)
        && cause_fall_damage(region, id, adjusted, multiplier, kind)
        && state.is(blocks::HONEY_BLOCK)
    {
        play_block_fall_sound(region, id, state);
    }
    let Some(player) = region.players.get(&id) else {
        return;
    };
    let position = player.position();
    let alive = player.health.health > 0.0;
    let (mut level, ticks) = region.block_level();
    let mut world = World::new(&mut level, ticks);
    let affected = supporting.map_or(state, |pos| world.block_state(pos));
    world.game_event(
        GameEvent::HitGround,
        position,
        EventContext {
            affected_state: Some(affected),
            ..context
        },
    );
    let effects = world.into_effects();
    crate::interaction::send_effects(region, Some(id), &effects);
    if alive {
        // Bamboo 由落点和累计距离估算 `startingToFallPosition`。
        // Bamboo infers `startingToFallPosition` from landing position and total distance.
        crate::advancement_triggers::record(
            region,
            id,
            "minecraft:fall_from_height",
            serde_json::json!({
                "start_y": position.y + distance,
                "distance": {"y": distance},
                "player_y": position.y,
            }),
        );
    }
    if let Some(player) = region.players.get_mut(&id) {
        player.motion.fall_distance = 0.0;
    }
}

pub(crate) fn cause_fall_damage(
    region: &mut Region,
    id: PlayerId,
    distance: f64,
    multiplier: f32,
    kind: DamageKind,
) -> bool {
    let Some(player) = region.players.get_mut(&id) else {
        return false;
    };
    if matches!(player.game_mode, GameMode::Creative | GameMode::Spectator) {
        return false;
    }
    if distance >= 2.0 {
        let centimeters = (distance * 100.0 + 0.5).floor() as i64 as i32;
        player
            .item_use_stats
            .award_custom(custom_stat::FALL_ONE_CM, centimeters);
    }
    // 统计仍用完整落差。冲量只保护起点以上的部分。
    // Statistics retain the full fall. Only the distance above the impulse origin is protected.
    let mut distance = distance;
    if let Some(origin) = player.carried_save.impulse_impact {
        distance = distance.min(origin.y - player.position().y);
        if distance <= 0.0 || player.carried_save.impulse_grace == 0 {
            player.carried_save.reset_impulse_context();
        }
    }
    let amount = calculate_fall_damage(player, distance, multiplier);
    if amount == 0 {
        return false;
    }
    player.carried_save.reset_impulse_context();
    let pos = landing::fall_sound_pos(player.position());
    let state = BlockState(region.chunks.block(pos).unwrap_or(blocks::VOID_AIR));
    play_player_fall_sound(region, id, amount > 4);
    play_block_fall_sound(region, id, state);
    let defer_health = region
        .players
        .get(&id)
        .is_some_and(|player| player.riding.is_passenger());
    crate::player_hurt::hurt_player_with_health_sync(
        region,
        id,
        DamageSource::environment(kind),
        amount as f32,
        &mut None,
        defer_health,
    );
    true
}

fn play_player_fall_sound(region: &mut Region, id: PlayerId, big: bool) {
    let name = if big {
        "minecraft:entity.player.big_fall"
    } else {
        "minecraft:entity.player.small_fall"
    };
    play_landing_sound(region, id, sounds::sound_event(name), 1.0, 1.0);
}

fn play_block_fall_sound(region: &mut Region, id: PlayerId, state: BlockState) {
    if !state.is_air() {
        let sound = state.sound_type();
        play_landing_sound(
            region,
            id,
            sound.fall_sound,
            sound.volume * 0.5,
            sound.pitch * 0.75,
        );
    }
}

fn play_landing_sound(region: &mut Region, id: PlayerId, sound: u16, volume: f32, pitch: f32) {
    let Some(player) = region.players.get(&id) else {
        return;
    };
    let position = player.position();
    let packet = Sound {
        sound: i32::from(sound),
        inline: None,
        source: sounds::PLAYERS,
        x: position.x,
        y: position.y,
        z: position.z,
        volume,
        pitch,
        seed: region.sound_seed_generator.source().next_long(),
    };
    crate::interaction::send_sound(region, Some(id), &packet);
}

/// 一刻度环境判定：`Entity.baseTick` / `LivingEntity.baseTick` 的等价拆分。
/// 不跑移动物理 / `ServerPlayer.doTick` 的其它阶段（对拍两侧同样不跑）。
///
/// One environment tick: the equivalent split of the two official base ticks.
pub(crate) fn tick_environment(region: &mut Region) {
    let ids: Vec<PlayerId> = region.players.keys().copied().collect();
    for id in ids {
        tick_player(region, id);
        // LivingEntity.baseTick 在 Entity.baseTick 的燃烧伤害之后才减 hurtTime。
        // LivingEntity.baseTick decrements hurtTime after the fire damage in Entity.baseTick.
        if let Some(player) = region.players.get_mut(&id) {
            player.health.tick_hurt_time();
        }
    }
}

/// `Player.tick` 里 `Avatar.tick()` 之后的一段：眼睛不在水里、海龟壳穿在它的装备槽上，就
/// `turtleHelmetTick`：200 刻水下呼吸，只显示图标。每刻都补，所以下水那一刻总还剩 200 刻。
///
/// The part of `Player.tick` after `Avatar.tick()`: with the eyes out of water and a turtle shell
/// worn in its slot, `turtleHelmetTick` gives 200 ticks of water breathing, icon only. It tops up
/// every tick, so there are always 200 ticks left on going under.
pub(crate) fn tick_turtle_helmets(region: &mut Region) {
    use mc_bamboo_blocks::entity::mob::effects::EffectInstance;
    use mc_bamboo_protocol::components::ComponentPatch;

    let view = EnvironmentView::new(&region.chunks);
    let wearing: Vec<PlayerId> = region
        .players
        .values()
        .filter(|player| {
            crate::entity_sync::EQUIPMENT_SLOTS.into_iter().any(|slot| {
                player.inventory.equipment(slot).is_some_and(|stack| {
                    stack.item == mc_bamboo_data::items::TURTLE_HELMET
                        && ComponentPatch::from_opaque(stack)
                            .is_ok_and(|patch| crate::player_glide::worn_in(stack, &patch, slot))
                })
            }) && !player.dead
                && player.spawn_pending.is_none()
                && {
                    let at = player.position();
                    let eye = Vec3::new(at.x, at.y + player.eye_height(), at.z);
                    !view
                        .state(BlockPos::containing(eye))
                        .fluid()
                        .is_tagged(fluid_tags::WATER)
                }
        })
        .map(|player| player.id)
        .collect();
    for id in wearing {
        let mut effect = EffectInstance::with_flags(
            mc_bamboo_data::registries::mob_effect::WATER_BREATHING,
            200,
            0,
            false,
            false,
        );
        effect.show_icon = true;
        crate::player_effects::give(region, id, effect);
    }
}

/// 只推进给定玩家（对拍假世界里的观察者不参与）。
///
/// Advances only the given players (an oracle observer does not take part).
#[cfg(any(test, feature = "oracle-samples"))]
pub(crate) fn tick_environment_players(region: &mut Region, ids: &[PlayerId]) {
    for &id in ids {
        tick_player(region, id);
    }
}

fn tick_player(region: &mut Region, id: PlayerId) {
    let Some(player) = region.players.get_mut(&id) else {
        return;
    };
    // `Entity.baseTick` 开头：`isInPowderSnow = false`（活塞推进细雪留下的也在这里清掉）。
    // The start of `Entity.baseTick`: `isInPowderSnow = false` (one left by a piston push into
    // powder snow is cleared here too).
    player.environment.froze_this_tick = false;
    let Some(player) = region.players.get(&id) else {
        return;
    };
    if player.dead || player.spawn_pending.is_some() {
        // 官方 `Entity.applyEffectsFromBlocks` 即使死了也把没点着的
        // `remainingFireTicks` 设成 `-getFireImmuneTicks()`。
        if let Some(player) = region.players.get_mut(&id)
            && player.environment.remaining_fire_ticks == 0
        {
            player.environment.remaining_fire_ticks = -FIRE_IMMUNE_TICKS;
        }
        return;
    }
    let creative = player.game_mode == mc_bamboo_protocol::packet::play::GameMode::Creative;
    let position = player.position();
    let fire = player.environment.remaining_fire_ticks;
    let air = player.environment.air_supply;
    let eye_y = position.y + player.eye_height();
    let eye = BlockPos::containing(Vec3::new(position.x, eye_y, position.z));
    let view = EnvironmentView {
        chunks: &region.chunks,
    };
    let eye_state = view.state(eye);
    let body = view.body_states(position, eye_y);
    // `LivingEntity.isInWall`：眼睛那一小片（宽 = 体型宽 * 0.8，上下各 5e-7）
    // 和会让人窒息的方块碰撞形状相交才算。整盒扫会把站在方块旁边的玩家误伤。
    // Vanilla `isInWall`: only a thin slice at eye height intersects the
    // suffocating block's collision shapes.
    let in_wall = {
        let width = 0.6_f64 * 0.8;
        let slice = Aabb::new(
            position.x - width / 2.0,
            eye_y - 0.5e-6,
            position.z - width / 2.0,
            position.x + width / 2.0,
            eye_y + 0.5e-6,
            position.z + width / 2.0,
        );
        let min = BlockPos::containing(Vec3::new(slice.min_x, slice.min_y, slice.min_z));
        let max = BlockPos::containing(Vec3::new(slice.max_x, slice.max_y, slice.max_z));
        let mut found = false;
        'outer: for x in min.x..=max.x {
            for y in min.y..=max.y {
                for z in min.z..=max.z {
                    let pos = BlockPos::new(x, y, z);
                    let state = view.state(pos);
                    if state.is_air() || !state.is_suffocating() {
                        continue;
                    }
                    let boxes = mc_bamboo_blocks::shape::collision_boxes(
                        state,
                        pos,
                        mc_bamboo_blocks::CollisionContext::Empty,
                    );
                    if boxes.iter().any(|part| part.at(pos).intersects(slice)) {
                        found = true;
                        break 'outer;
                    }
                }
            }
        }
        found
    };
    let in_lava = body
        .iter()
        .any(|(state, _)| state.fluid().is_tagged(fluid_tags::LAVA));
    let in_water_eye = eye_state.fluid().is_tagged(fluid_tags::WATER);
    let bubble = eye_state.is(blocks::BUBBLE_COLUMN);
    let in_cactus = body.iter().any(|(state, _)| state.is(blocks::CACTUS));
    let in_powder = body.iter().any(|(state, _)| state.is(blocks::POWDER_SNOW));
    let victim_died = player.combat_memory.victim_died(region);
    // `Entity.applyEffectsFromBlocks`：`isAffectedByBlocks`（旁观者没有物理）且 `onGround` 时，
    // 对 `getOnPosLegacy` 那一格调 `Block.stepOn`。
    // `Entity.applyEffectsFromBlocks`: with `isAffectedByBlocks` (spectators have no physics)
    // and `onGround`, call `Block.stepOn` on the `getOnPosLegacy` cell.
    let stepped_on = (player.on_ground && !player.motion.no_physics).then(|| {
        let pos =
            mc_bamboo_blocks::entity::on_pos(position, player.motion.supporting_block, 0.2, |p| {
                view.state(p)
            });
        (pos, view.state(pos))
    });
    // `MagmaBlock.stepOn`：`isSteppingCarefully()`（按着潜行键）不受伤。
    // `MagmaBlock.stepOn`: `isSteppingCarefully()` (holding sneak) takes no damage.
    let on_magma =
        !player.sync.shift_key_down && stepped_on.is_some_and(|(_, st)| st.is(blocks::MAGMA_BLOCK));
    let sculk_sensor_step = stepped_on.and_then(|(pos, st)| {
        ((st.is(blocks::SCULK_SENSOR) || st.is(blocks::CALIBRATED_SCULK_SENSOR))
            && st.get(mc_bamboo_blocks::state::SCULK_SENSOR_PHASE)
                == mc_bamboo_blocks::state::SculkSensorPhase::Inactive)
            .then_some((pos, st, player.uuid))
    });
    // `SculkShriekerBlock.stepOn`：玩家自己就是 `tryGetPlayer` 的结果，潜行和游戏模式都不看。
    // `SculkShriekerBlock.stepOn`: the player is its own `tryGetPlayer`; sneaking and the game
    // mode do not matter.
    let shrieker_step =
        stepped_on.and_then(|(pos, st)| st.is(blocks::SCULK_SHRIEKER).then_some(pos));
    // `LivingEntity.baseTick`：`isInWall()` 时扣 `inWall`，否则只有玩家才看世界边界。
    // `LivingEntity.baseTick`: `isInWall()` takes `inWall`; otherwise only players check
    // the world border.
    let border_damage = if in_wall {
        None
    } else {
        outside_border_damage(
            &region.global.world_border,
            position,
            f64::from(player.height()),
        )
    };

    // `Entity.baseTick`：着火时每 20 刻 1 点 `onFire`（岩浆里不扣），再减一刻。没着火的
    // 剩余刻数（`-getFireImmuneTicks()` 那一段）这里不动；点燃、灭火和回到 `-20` 都在
    // 移动收尾的 `applyEffectsFromBlocks` 里（[`finish_block_effects`]）。
    // `Entity.baseTick`: while burning, 1 `onFire` damage every 20 ticks (not in lava), then one
    // tick less. A timer that is not burning (the `-getFireImmuneTicks()` stretch) is left alone;
    // ignition, extinguishing and the return to `-20` happen in the `applyEffectsFromBlocks` at
    // the end of the move ([`finish_block_effects`]).
    if fire > 0 && fire % FIRE_TICKS_PER_SECOND == 0 && !in_lava {
        hurt(region, id, DamageKind::OnFire, 1.0);
    }
    if let Some(player) = region.players.get_mut(&id) {
        if victim_died {
            player.combat_memory.forget_victim();
        }
        let remaining = player.environment.remaining_fire_ticks;
        if remaining > 0 {
            set_player_fire_ticks(player, remaining - 1);
        }
    }
    // `Entity.checkBelowWorld`：`getY() < getMinY() - 64`，主世界 -128，下界和末地 -64。
    // `Entity.checkBelowWorld`: `getY() < getMinY() - 64`, -128 in the overworld and -64 in the
    // nether and the end.
    if position.y < f64::from(region.chunks.height().min_y() - 64) {
        hurt(region, id, DamageKind::OutOfWorld, 4.0);
    }
    // 边界伤害在 `Entity.baseTick` 之后、氧气之前。
    // The border damage comes after `Entity.baseTick` and before the air supply.
    if let Some(amount) = border_damage {
        hurt(region, id, DamageKind::OutsideBorder, amount);
    }
    // `LivingEntity.baseTick`：眼睛在水里且不是气泡柱时减氧气；
    // `MobEffectUtil.hasWaterBreathing` 包含水下呼吸 / 潮涌能量 / 鹦鹉螺之息；
    // `LivingEntity.decreaseAirSupply` 读 `Attributes.OXYGEN_BONUS`（水下呼吸附魔等），
    // 概率 `1/(bonus+1)` 减氧，取玩家实体随机源。
    let (oxygen_bonus, water_breathing, refill_air, roll) = {
        let Some(player) = region.players.get_mut(&id) else {
            return;
        };
        let bonus = player
            .environment
            .oxygen_before_equipment
            .take()
            .unwrap_or_else(|| player.attributes.value(attribute::OXYGEN_BONUS));
        let has_wb = player.effects.has(mob_effect::WATER_BREATHING);
        let has_conduit = player.effects.has(mob_effect::CONDUIT_POWER);
        let has_nautilus = player.effects.has(mob_effect::BREATH_OF_THE_NAUTILUS);
        let water_breathing = has_wb || has_conduit || has_nautilus;
        // 眼睛不在水里（或在气泡柱里）总是回氧；在水里看
        // `MobEffectUtil.shouldEffectsRefillAirsupply`：只有鹦鹉螺之息时停氧但不补氧。
        // Air always refills with the eyes out of water (or in a bubble column); under water
        // `MobEffectUtil.shouldEffectsRefillAirsupply` decides: Breath of the Nautilus alone
        // pauses without refilling.
        let refill_air = !in_water_eye || bubble || !has_nautilus || has_wb || has_conduit;
        let roll = if in_water_eye && !bubble && !water_breathing && !creative && bonus > 0.0 {
            player.random.next_double()
        } else {
            0.0
        };
        (bonus, water_breathing, refill_air, roll)
    };
    let skip_air_loss = oxygen_bonus > 0.0 && roll >= 1.0 / (oxygen_bonus + 1.0);
    let air = if in_water_eye && !bubble && !water_breathing && !creative {
        if skip_air_loss { air } else { air - 1 }
    } else if refill_air {
        (air + 4).min(MAX_AIR)
    } else {
        air
    };
    let drown = air <= DROWN_AT;
    let air = if drown { 0 } else { air };
    if drown {
        // `broadcastEntityEvent(this, 67)`：溺水气泡。
        region.links.send(
            id,
            &mc_bamboo_protocol::packet::play::EntityEvent {
                entity_id: id.0,
                event: 67,
            },
        );
    }
    if let Some(player) = region.players.get_mut(&id) {
        player.environment.air_supply = air;
        player.environment.in_powder_snow = in_powder;
    }
    if drown {
        // `damageSources().drown()` 2 点。
        hurt(region, id, DamageKind::Drown, 2.0);
    }
    // 同一支里 `isPassenger() && getVehicle().dismountsUnderwater()` 就 `stopRiding`。
    // In the same branch, `isPassenger() && getVehicle().dismountsUnderwater()` dismounts.
    if in_water_eye
        && !bubble
        && let Some(vehicle) = region.players.get(&id).and_then(|p| p.riding.vehicle)
        && region.entities.public_at(vehicle).is_some_and(|public| {
            matches!(&public.kind, mc_bamboo_blocks::entity::KindPublic::Mob(mob)
                if mob.mob_type.dismounts_underwater())
        })
    {
        crate::riding::stop_riding(region, id);
    }
    // 卡墙 / 仙人掌 / 岩浆块。甜浆果丛的伤害要看位移，在 `player_move` 的
    // `applyEffectsFromBlocks` 里逐格分发。
    if in_wall {
        // `ServerPlayer.onInsideBlock`：每刻在方块里都触发 ENTER_BLOCK。
        let block = mc_bamboo_data::blocks::BLOCKS
            .get(eye_state.0 as usize)
            .map(|block| block.name)
            .unwrap_or("minecraft:air");
        crate::advancement_triggers::record(
            region,
            id,
            "minecraft:enter_block",
            serde_json::json!({"block": block, "blocks": block}),
        );
        hurt(region, id, DamageKind::InWall, 1.0);
    }
    if in_cactus {
        hurt(region, id, DamageKind::Cactus, 1.0);
    }
    if on_magma {
        hurt(region, id, DamageKind::HotFloor, 1.0);
    }
    if let Some((pos, state, uuid)) = sculk_sensor_step {
        let (mut level, ticks) = region.block_level();
        let mut world = World::new(&mut level, ticks);
        mc_bamboo_blocks::behaviour::misc::sculk_entity::step_on(
            &mut world,
            pos,
            state,
            position,
            Some(id.0),
            Some(id.0),
            Some(*uuid.as_bytes()),
        );
    }
    if let Some(pos) = shrieker_step {
        let effects = {
            let (mut level, ticks) = region.block_level();
            let mut world = World::new(&mut level, ticks);
            mc_bamboo_blocks::behaviour::misc::sculk_shrieker::step_on(&mut world, pos, id.0);
            world.into_effects()
        };
        crate::interaction::send_effects(region, None, &effects);
    }
}

/// `LivingEntity.baseTick` 里玩家的边界伤害：碰撞盒不在边界里
/// （`isWithinBounds(getBoundingBox())`），`getDistanceToBorder(this) + getSafeZone()`
/// 为负，且每格伤害大于 0 时，伤害是 `max(1, floor(-距离 * 每格伤害))`。
///
/// The player border damage in `LivingEntity.baseTick`: with the bounding box outside
/// the border (`isWithinBounds(getBoundingBox())`), `getDistanceToBorder(this) +
/// getSafeZone()` negative and a positive per-block damage, the damage is
/// `max(1, floor(-distance * per_block))`.
pub(crate) fn outside_border_damage(
    border: &mc_bamboo_blocks::WorldBorder,
    position: Vec3,
    height: f64,
) -> Option<f32> {
    let half = crate::player::HALF_WIDTH;
    let bounds = Aabb::new(
        position.x - half,
        position.y,
        position.z - half,
        position.x + half,
        position.y + height,
        position.z + half,
    );
    if border.is_within_bounds_aabb(bounds) {
        return None;
    }
    let distance = border.distance_to_border(position.x, position.z) + border.safe_zone();
    let per_block = border.damage_per_block();
    (distance < 0.0 && per_block > 0.0)
        .then(|| mc_bamboo_core::mth::floor(-distance * per_block).max(1) as f32)
}

fn hurt(region: &mut Region, id: PlayerId, kind: DamageKind, amount: f32) {
    crate::player_hurt::hurt_player(
        region,
        id,
        DamageSource::environment(kind),
        amount,
        &mut None,
    );
}

/// 玩家碰撞盒里那几格的方块状态，只用来判「在里面」。
/// 和官方 `Entity.checkInsideBlocks` 的 Aabb 收缩一致：`0.001` 内缩，
/// 遍历盒覆盖的每个方块坐标。
/// `Entity.isInWaterOrRain()`：身体接触水，或者脚下 / 头顶那一格在下 RAIN。
/// 激流三叉戟的 `use` / `releaseUsing` 用它判断能不能用；放在通用层供别处复用。
///
/// `Entity.isInWaterOrRain()`: the body touches water, or the feet / bounding-box
/// top is being rained on. Used by riptide's `use` / `releaseUsing` gates.
pub(crate) fn is_in_water_or_rain(region: &mut Region, id: PlayerId) -> bool {
    let Some(player) = region.players.get(&id) else {
        return false;
    };
    let position = player.position();
    let eye_y = position.y + player.eye_height();
    let in_water = {
        let view = EnvironmentView {
            chunks: &region.chunks,
        };
        view.body_states(position, eye_y)
            .iter()
            .any(|(state, _)| state.fluid().is_tagged(fluid_tags::WATER))
    };
    if in_water {
        return true;
    }
    let cells = rain_cells(player);
    in_rain(region, cells)
}

pub(crate) struct EnvironmentView<'a> {
    chunks: &'a mc_bamboo_world::store::ChunkStore,
}

impl<'a> EnvironmentView<'a> {
    pub(crate) const fn new(chunks: &'a mc_bamboo_world::store::ChunkStore) -> Self {
        Self { chunks }
    }

    fn state(&self, pos: BlockPos) -> BlockState {
        BlockState(self.chunks.block(pos).unwrap_or(blocks::VOID_AIR))
    }

    pub(crate) fn body_states(&self, position: Vec3, eye_y: f64) -> Vec<(BlockState, BlockPos)> {
        let half = 0.3_f64 - 0.001;
        let bounds = Aabb::new(
            position.x - half,
            position.y + 0.001,
            position.z - half,
            position.x + half,
            (position.y + 1.8_f64)
                .min(eye_y + 0.2)
                .max(position.y + 0.001),
            position.z + half,
        );
        let min = BlockPos::containing(Vec3::new(bounds.min_x, bounds.min_y, bounds.min_z));
        let max = BlockPos::containing(Vec3::new(bounds.max_x, bounds.max_y, bounds.max_z));
        let mut out = Vec::new();
        for x in min.x..=max.x {
            for y in min.y..=max.y {
                for z in min.z..=max.z {
                    let pos = BlockPos::new(x, y, z);
                    let state = self.state(pos);
                    if !state.is_air() {
                        out.push((state, pos));
                    }
                }
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mc_bamboo_core::Vec3;
    use mc_bamboo_protocol::packet::play::{ClientInformation, GameMode};
    use uuid::Uuid;

    fn region_with_player() -> (Region, PlayerId) {
        let mut region = Region::new(2, 20, false);
        let id = PlayerId(1);
        let player = Player::new(
            id,
            Uuid::nil(),
            "Test".to_owned(),
            GameMode::Survival,
            ClientInformation::default(),
            Vec3::new(0.5, 64.0, 0.5),
        );
        region.insert_player(player);
        (region, id)
    }

    #[test]
    fn ignite_extends_but_clear_fire_and_save_round_trip_keep_relative_ticks() {
        let (mut region, id) = region_with_player();
        ignite_for_ticks(&mut region, id, 160);
        assert_eq!(region.players[&id].environment.remaining_fire_ticks, 160);
        ignite_for_ticks(&mut region, id, 80);
        assert_eq!(region.players[&id].environment.remaining_fire_ticks, 160);
        assert!(is_on_fire(&region.players[&id]));
        clear_fire(&mut region, id);
        assert!(!is_on_fire(&region.players[&id]));
        // 存档往返：Fire / Air / TicksFrozen 都是相对量，拆岛不用平移。
        region.players.get_mut(&id).unwrap().environment = Environment {
            remaining_fire_ticks: 200,
            air_supply: 137,
            oxygen_before_equipment: None,
            ticks_frozen: 77,
            in_powder_snow: true,
            froze_this_tick: true,
        };
        let mut data = mc_bamboo_storage::player_data::PlayerData::default();
        region.players[&id].environment.save(&mut data);
        let mut restored = Environment::default();
        restored.restore(&data);
        assert_eq!(restored.remaining_fire_ticks, 200);
        assert_eq!(restored.air_supply, 137);
        assert_eq!(restored.ticks_frozen, 77);
        assert!(!restored.in_powder_snow);
        assert!(!restored.froze_this_tick);
    }

    /// `SculkShriekerBlockEntity.tryGetPlayer` 的掉落物一支：玩家扔出的物品落在尖啸体上，
    /// 以扔出者的名义尖叫；没有扔出者的物品不会。
    ///
    /// The item branch of `SculkShriekerBlockEntity.tryGetPlayer`: an item thrown by a player
    /// landing on a shrieker makes it shriek for the thrower; an item without a thrower does not.
    #[test]
    fn a_thrown_item_on_a_shrieker_shrieks_for_its_thrower() {
        use mc_bamboo_blocks::{
            BlockState,
            behaviour::misc::sculk_shrieker::create_block_entity,
            entity::{Entity, EntityKind},
            state::SHRIEKING,
        };
        use mc_bamboo_data::items;
        use mc_bamboo_protocol::item::ItemStack;

        for thrown in [true, false] {
            let mut region = Region::new(2, 20, false);
            let shrieker = mc_bamboo_core::BlockPos::new(2, 64, 2);
            for x in 0..=10 {
                for z in 0..=10 {
                    region
                        .chunks
                        .set_block(mc_bamboo_core::BlockPos::new(x, 63, z), blocks::STONE);
                }
            }
            region.chunks.set_block(
                shrieker,
                BlockState(blocks::SCULK_SHRIEKER).default_state().0,
            );
            let id = PlayerId(1);
            let uuid = Uuid::from_u128(7);
            region.insert_player(Player::new(
                id,
                uuid,
                "Thrower".to_owned(),
                GameMode::Survival,
                ClientInformation::default(),
                Vec3::new(8.5, 64.0, 8.5),
            ));
            let mut item =
                Entity::ground_item(Vec3::new(2.5, 64.6, 2.5), ItemStack::new(items::STONE, 1));
            if let EntityKind::Item(ground) = &mut item.kind {
                ground.thrower = thrown.then_some(*uuid.as_bytes());
            }
            {
                let (mut level, ticks) = region.block_level();
                let mut world = World::new(&mut level, ticks);
                world.set_block_entity(create_block_entity(shrieker));
                world.spawn_entity(item);
            }
            for _ in 0..10 {
                let effects = {
                    let (mut level, ticks) = region.block_level();
                    let mut world = World::new(&mut level, ticks);
                    world.tick_entities();
                    world.into_effects()
                };
                crate::interaction::send_effects(&mut region, None, &effects);
            }
            let state = BlockState(region.chunks.block(shrieker).unwrap_or(0));
            assert_eq!(state.get(SHRIEKING), thrown, "thrown by a player: {thrown}");
        }
    }

    /// `SculkShriekerBlockEntity.tryGetPlayer` 的控制者一支：船看第一位乘客，上了鞍的猪看
    /// 拿着胡萝卜钓竿的骑手。空船、骑手手里没有钓竿的猪都不会让尖啸体尖叫。
    ///
    /// The controller branch of `SculkShriekerBlockEntity.tryGetPlayer`: a boat answers with its
    /// first passenger, a saddled pig with a rider holding a carrot on a stick. An empty boat or a
    /// pig whose rider holds no stick leaves the shrieker silent.
    #[test]
    fn a_vehicle_on_a_shrieker_shrieks_for_its_controlling_player() {
        use mc_bamboo_blocks::{
            BlockState,
            behaviour::misc::sculk_shrieker::create_block_entity,
            entity::{Entity, mob::MobType},
            state::SHRIEKING,
        };
        use mc_bamboo_data::items;
        use mc_bamboo_protocol::{item::ItemStack, packet::play::EquipmentSlot};

        for (name, boat, ridden, stick, expected) in [
            ("boat with a player", true, true, false, true),
            ("empty boat", true, false, false, false),
            ("pig steered with a stick", false, true, true, true),
            ("pig without a stick", false, true, false, false),
        ] {
            let mut region = Region::new(2, 20, false);
            let shrieker = mc_bamboo_core::BlockPos::new(2, 64, 2);
            for x in 0..=10 {
                for z in 0..=10 {
                    region
                        .chunks
                        .set_block(mc_bamboo_core::BlockPos::new(x, 63, z), blocks::STONE);
                }
            }
            region.chunks.set_block(
                shrieker,
                BlockState(blocks::SCULK_SHRIEKER).default_state().0,
            );
            let id = PlayerId(1);
            region.insert_player(Player::new(
                id,
                Uuid::from_u128(9),
                "Rider".to_owned(),
                GameMode::Survival,
                ClientInformation::default(),
                Vec3::new(8.5, 64.0, 8.5),
            ));
            if stick {
                let slot = region.players[&id]
                    .inventory
                    .hand_slot(mc_bamboo_core::Hand::Main);
                region.players.get_mut(&id).unwrap().inventory.slots[slot] =
                    ItemStack::new(items::CARROT_ON_A_STICK, 1);
            }
            {
                let (mut level, ticks) = region.block_level();
                let mut world = World::new(&mut level, ticks);
                world.set_block_entity(create_block_entity(shrieker));
            }
            let at = Vec3::new(2.5, 64.6, 2.5);
            let vehicle = if boat {
                region.entities.spawn(Entity::boat(
                    mc_bamboo_data::registries::entity_type::OAK_BOAT,
                    at,
                ))
            } else {
                // 没有 AI 的猪不自己落地，直接放在尖啸体顶面上。
                // A pig without AI does not fall by itself; put it on the shrieker's top face.
                let pig = region
                    .entities
                    .spawn(Entity::by_mob_type(MobType::Pig, Vec3::new(2.5, 64.5, 2.5)));
                region.entities.with_mut(pig, |entity| {
                    entity.on_ground = true;
                    entity.with_mob(|_, mob| {
                        mob.no_ai = true;
                        mob.equipment
                            .set(EquipmentSlot::Saddle, ItemStack::new(items::SADDLE, 1));
                    })
                });
                pig
            };
            // 先让载具落地再上去：玩家控制的载具服务端不移动，`onGround` 跟着客户端走。
            // Land the vehicle before mounting: the server does not move a player-controlled
            // vehicle, whose `onGround` follows the client.
            for tick in 0..10 {
                if tick == 5 && ridden {
                    crate::riding::mount(&mut region, id, vehicle);
                }
                let effects = {
                    let (mut level, ticks) = region.block_level();
                    let mut world = World::new(&mut level, ticks);
                    world.tick_entities();
                    world.into_effects()
                };
                crate::interaction::send_effects(&mut region, None, &effects);
            }
            let state = BlockState(region.chunks.block(shrieker).unwrap_or(0));
            assert_eq!(state.get(SHRIEKING), expected, "{name}");
        }
    }

    #[test]
    fn fall_damage_follows_the_official_formula() {
        let (_, id) = region_with_player();
        let player = Player::new(
            id,
            Uuid::nil(),
            "Test".to_owned(),
            GameMode::Survival,
            ClientInformation::default(),
            Vec3::new(0.5, 64.0, 0.5),
        );
        // `floor(d + 1e-6 - 3)`：4 格 1 点，3 格 0 点，0 格负无穷取 0。
        assert_eq!(fall_damage(&player, 4.0), 1);
        assert_eq!(fall_damage(&player, 3.0), 0);
        assert_eq!(fall_damage(&player, 0.0), 0);
        // 改坏确认：跳跃提升 I 把安全距离抬到 5，4 格不再掉血。
        let mut boosted = Player::new(
            id,
            Uuid::nil(),
            "Boosted".to_owned(),
            GameMode::Survival,
            ClientInformation::default(),
            Vec3::new(0.5, 64.0, 0.5),
        );
        boosted.effects.add(
            mc_bamboo_blocks::entity::mob::effects::EffectInstance::with_amplifier(
                mob_effect::JUMP_BOOST,
                600,
                1,
            ),
        );
        crate::player_attributes::rebuild_player(&mut boosted, false);
        assert_eq!(fall_damage(&boosted, 4.0), 0);
        assert_ne!(fall_damage(&boosted, 4.0), fall_damage(&player, 4.0));
    }

    /// 站在 (0.5, 64, 0.5) 的玩家，客户端已加载，周围是无限的空气。
    ///
    /// A player at (0.5, 64, 0.5) whose client has loaded, in endless air.
    fn loaded_player() -> (Region, PlayerId) {
        let (mut region, id) = region_with_player();
        region.use_infinite_flat_chunks();
        region.players.get_mut(&id).unwrap().motion.mark_loaded();
        (region, id)
    }

    /// `MagmaBlock.stepOn`：没按潜行键踩在岩浆块上扣 1 点 `hotFloor`，`isSteppingCarefully()`
    /// （按着潜行键）不扣。
    ///
    /// `MagmaBlock.stepOn`: standing on magma without sneak costs 1 `hotFloor`;
    /// `isSteppingCarefully()` (sneak held) costs nothing.
    #[test]
    fn sneaking_on_magma_does_not_hurt() {
        for (sneaking, health) in [(false, 19.0), (true, 20.0)] {
            let (mut region, id) = loaded_player();
            region
                .chunks
                .set_block(BlockPos::new(0, 63, 0), blocks::MAGMA_BLOCK);
            let player = region.players.get_mut(&id).unwrap();
            player.on_ground = true;
            player.sync.shift_key_down = sneaking;
            tick_player(&mut region, id);
            assert_eq!(region.players[&id].health.health, health);
        }
    }

    /// `Entity.checkBelowWorld`：`getY() < getMinY() - 64` 才扣 4 点 `fellOutOfWorld`。下界的
    /// 最低 y 是 0，掉到 -64 以下就开始扣；主世界是 -64，要到 -128。
    ///
    /// `Entity.checkBelowWorld`: 4 `fellOutOfWorld` only at `getY() < getMinY() - 64`. The
    /// nether's lowest y is 0, so it starts below -64; the overworld's is -64, so below -128.
    #[test]
    fn the_void_starts_64_blocks_below_each_dimension() {
        use mc_bamboo_data::dimension::{DimId, DimensionFacts};
        for (dimension, y, health) in [
            (DimId::Overworld, -100.0, 20.0),
            (DimId::Overworld, -128.5, 16.0),
            (DimId::Nether, -63.5, 20.0),
            (DimId::Nether, -64.5, 16.0),
            (DimId::End, -64.5, 16.0),
        ] {
            let (mut region, id) = loaded_player();
            region.chunks =
                mc_bamboo_world::store::ChunkStore::loaded_for(DimensionFacts::of(dimension));
            crate::player_move::place_player(&mut region, id, Vec3::new(0.5, y, 0.5));
            tick_player(&mut region, id);
            assert_eq!(
                region.players[&id].health.health, health,
                "{dimension:?} {y}"
            );
        }
    }

    /// `LivingEntity.baseTick`：眼睛在水里时鹦鹉螺之息只停住氧气
    /// （`MobEffectUtil.shouldEffectsRefillAirsupply` 为假），出水后照常每刻回 4。
    ///
    /// `LivingEntity.baseTick`: with the eyes under water Breath of the Nautilus only holds the
    /// air (`MobEffectUtil.shouldEffectsRefillAirsupply` is false); out of it the air refills by
    /// 4 a tick as usual.
    #[test]
    fn breath_of_the_nautilus_refills_air_out_of_water() {
        for (block, air) in [(blocks::AIR, 104), (blocks::WATER, 100)] {
            let (mut region, id) = loaded_player();
            for y in 64..=66 {
                region.chunks.set_block(BlockPos::new(0, y, 0), block);
            }
            crate::player_effects::give(
                &mut region,
                id,
                mc_bamboo_blocks::entity::mob::effects::EffectInstance::new(
                    mob_effect::BREATH_OF_THE_NAUTILUS,
                    600,
                ),
            );
            let player = region.players.get_mut(&id).unwrap();
            player.environment.air_supply = 100;
            tick_player(&mut region, id);
            assert_eq!(region.players[&id].environment.air_supply, air);
        }
    }

    /// `Player.updatePlayerPose`：站不直就蹲下（1.5 高、眼高 1.27），再不行就趴下爬行
    /// （0.6 高、眼高 0.4）。`isInWall` 看的是这个眼睛，所以在一格高的通道里爬、松开潜行键
    /// 还蹲在一格半的缝里都不会窒息。
    ///
    /// `Player.updatePlayerPose`: without room to stand the player crouches (1.5 tall, eyes at
    /// 1.27), and without room for that lies down and crawls (0.6 tall, eyes at 0.4). `isInWall`
    /// looks at those eyes, so neither crawling through a one-block tunnel nor letting go of
    /// sneak in a block-and-a-half gap suffocates.
    #[test]
    fn low_ceilings_make_players_crouch_or_crawl_without_suffocating() {
        use mc_bamboo_protocol::packet::play::Pose;
        for (feet, pose, eyes) in [
            (64.0, Pose::Swimming, f64::from(0.4_f32)),
            (63.5, Pose::Crouching, 1.27),
        ] {
            let (mut region, id) = loaded_player();
            for x in -2..=2 {
                for z in -2..=2 {
                    let floor = if feet == 64.0 {
                        blocks::STONE
                    } else {
                        blocks::STONE_SLAB
                    };
                    region.chunks.set_block(BlockPos::new(x, 63, z), floor);
                    region
                        .chunks
                        .set_block(BlockPos::new(x, 65, z), blocks::STONE);
                }
            }
            crate::player_move::place_player(&mut region, id, Vec3::new(0.5, feet, 0.5));
            region.players.get_mut(&id).unwrap().on_ground = true;
            for _ in 0..20 {
                crate::player_move::finish_tick(&mut region);
                tick_player(&mut region, id);
            }
            let player = &region.players[&id];
            assert_eq!(player.pose(), pose);
            assert_eq!(player.eye_height(), eyes);
            assert_eq!(player.health.health, 20.0, "{pose:?}");
        }
    }

    /// 贴着水面游泳：`Avatar.POSES` 的 `SWIMMING` 眼高 0.4，眼睛还在水里，照样每刻少一点氧气
    /// （`LivingEntity.baseTick`）；别的玩家看到的是游泳姿势。
    ///
    /// Swimming just under the surface: `SWIMMING` in `Avatar.POSES` puts the eyes at 0.4, still
    /// under water, so a point of air goes every tick (`LivingEntity.baseTick`), and others see
    /// the swimming pose.
    #[test]
    fn swimming_under_the_surface_uses_up_air() {
        use mc_bamboo_protocol::packet::play::{ENTITY_FLAG_SPRINTING, Pose};
        let (mut region, id) = loaded_player();
        for y in 62..=65 {
            for x in -1..=1 {
                for z in -1..=1 {
                    region
                        .chunks
                        .set_block(BlockPos::new(x, y, z), blocks::WATER);
                }
            }
        }
        // 先潜下去才能开始游泳。 / Swimming only starts with the eyes under water.
        crate::player_move::place_player(&mut region, id, Vec3::new(0.5, 63.0, 0.5));
        region.players.get_mut(&id).unwrap().sync.shared_flags |= ENTITY_FLAG_SPRINTING;
        crate::player_move::finish_tick(&mut region);
        assert_eq!(region.players[&id].pose(), Pose::Swimming);
        crate::player_move::place_player(&mut region, id, Vec3::new(0.5, 65.1, 0.5));
        let before = region.players[&id].environment.air_supply;
        for _ in 0..10 {
            crate::player_move::finish_tick(&mut region);
            tick_player(&mut region, id);
        }
        let player = &region.players[&id];
        assert_eq!(player.pose(), Pose::Swimming);
        assert_eq!(player.height(), 0.6);
        assert_eq!(player.environment.air_supply, before - 10);
    }
}
