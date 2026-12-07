//! 爆炸：官方 `ServerExplosion`。TNT 只走和方块有关的那部分，生物爆炸（苦力怕）还伤生物和玩家。
//!
//! Explosions (`ServerExplosion`). TNT runs the block half only; mob explosions (creepers)
//! also hurt mobs and players.
//!
//! TNT 的爆炸，官方 `ServerExplosion` 里和方块有关的那部分。
//!
//! 只走 TNT 这一条路：不伤生物、不点火。被炸掉的方块按战利品表掉物品，不给经验。
//! 破坏哪些方块、按什么顺序破坏都要和官方一样，因为顺序决定世界随机源怎么用，
//! 进而决定连锁点燃的 TNT 拿到什么引信。
//!
//! The block half of `ServerExplosion`, TNT only. Mobs are not hurt and no fire is
//! started. Broken blocks drop through their loot tables, without experience.
//! Which blocks break, and in which order, matches vanilla because that order decides
//! how `level.random` is consumed and therefore which fuse a chained TNT gets.

use std::collections::HashSet;

use mc_bamboo_core::{BlockPos, Vec3, mth};
use mc_bamboo_data::{BlockAncestor, blocks};
use mc_bamboo_protocol::item::ItemStack;

use crate::{
    Effect, ExplosionStyle,
    entity::{
        EntityPublic, EntityUid, KindPublic,
        ctx::{BlockView, PlayerView},
        mob::{
            DamageKind, DamageSource,
            living::{mob_team, public_team},
        },
    },
    shape::{Aabb, CollisionContext},
    state::{BlockState, FluidState},
    world::World,
};

/// `ServerExplosion.calculateExplodedPositions` 的网格边长，只有最外面一层格子发出射线。
const RAY_GRID: i32 = 16;
/// 射线每走一格消耗的爆炸强度，官方写的是 `0.22500001F`。
const POWER_PER_STEP: f32 = 0.225_000_01;
/// 射线每一步走多远，官方的 `0.3F`。
const STEP: f32 = 0.3;
/// 方块抗性之外再加的抗性，官方的 `0.3F`。
const RESISTANCE_BONUS: f32 = 0.3;
/// 每点抗性消耗多少爆炸强度，官方的 `0.3F`。
const RESISTANCE_COST: f32 = 0.3;
/// 改坏确认的取值；正式构建里恒为 0，连 `Level` 上的钩子都不存在。
///
/// The break-test value; always 0 in production, where the `Level` hook is absent.
#[cfg(feature = "oracle-samples")]
fn explosion_break(world: &World<'_>) -> u8 {
    world.level().explosion_break()
}

#[cfg(not(feature = "oracle-samples"))]
const fn explosion_break(_world: &World<'_>) -> u8 {
    0
}

impl World<'_> {
    /// `PrimedTnt.explode` 走到 `ServerLevel.explode` 和 `ServerExplosion.explode`：
    /// 破坏方块、连锁点燃 TNT、伤害掉落物，还伤生物和玩家，并把爆炸包发给范围内玩家。
    ///
    /// `center` 是爆炸中心，`radius` 是爆炸强度。`source` 是点燃的 TNT 这一刻的公开
    /// 数据（死亡消息用它拿 `entity.minecraft.tnt` 显示名）；`owner` 是点燃它的活体，
    /// 有 owner 时伤害来源是 `player_explosion`（`direct` 指 TNT、`causing` 指 owner），
    /// 没有时是 `explosion`（`direct` 指 TNT、`causing` 为空）。
    ///
    /// `center` is the explosion centre and `radius` is its power. `source` is the primed
    /// TNT's public data (the death message reads its `entity.minecraft.tnt` name); `owner`
    /// is the living entity that lit it. With an owner the damage source is `player_explosion`
    /// (`direct` is the TNT, `causing` the owner); without one it is `explosion` (`direct` is
    /// the TNT, no `causing`).
    pub fn explode_tnt(
        &mut self,
        center: Vec3,
        radius: f32,
        source: Box<EntityPublic>,
        owner: Option<EntityUid>,
    ) {
        self.explode_tnt_inner(center, radius, source, owner, false);
    }

    /// `MinecartTNT.explode`：已点燃的 TNT 矿车不破坏铁轨和上方是铁轨的方块
    /// （`shouldBlockExplode` / `getBlockExplosionResistance`）。
    ///
    /// `MinecartTNT.explode`: a primed TNT cart leaves rails and blocks with a
    /// rail above them intact (`shouldBlockExplode` / `getBlockExplosionResistance`).
    pub fn explode_minecart(
        &mut self,
        center: Vec3,
        radius: f32,
        source: Box<EntityPublic>,
        owner: Option<EntityUid>,
    ) {
        self.explode_tnt_inner(center, radius, source, owner, true);
    }

    fn explode_tnt_inner(
        &mut self,
        center: Vec3,
        radius: f32,
        source: Box<EntityPublic>,
        owner: Option<EntityUid>,
        preserve_rails: bool,
    ) {
        // 对拍的改坏确认钩子，正式构建里恒为 0（`Level::explosion_break`）。
        let brk = explosion_break(self);
        // 位 1：丢掉 `PrimedTnt.getY(0.0625)` 的抬升（TNT 高 0.98）。
        let center = if brk & 2 != 0 {
            Vec3::new(center.x, center.y - f64::from(0.98_f32) * 0.0625, center.z)
        } else {
            center
        };
        self.game_event_with_entity(
            crate::game_event::GameEvent::Explode,
            center,
            Some(source.uid),
            None,
        );
        let mut broken = self.calculate_exploded_positions(center, radius, None, None);
        if preserve_rails {
            broken.retain(|pos| {
                let here = self.block_state(*pos);
                let above = self.block_state(pos.above());
                !here.is_tagged(mc_bamboo_data::tags::block_tags::RAILS)
                    && !above.is_tagged(mc_bamboo_data::tags::block_tags::RAILS)
            });
        }
        let block_count = broken.len() as i32;
        // `hurtEntities` 在打乱方块之前，而且不取 `level.random`。
        // `hurtEntities` runs before the block list is shuffled and does not draw `level.random`.
        crate::entity::item::hurt_items_by_explosion(self, center, radius);
        let source_in_water = self
            .block_state(BlockPos::containing(source.position))
            .fluid()
            .is_water();
        let owner_creative = owner
            .and_then(|uid| self.level().player_view(uid))
            .is_some_and(|player| player.creative);
        crate::entity::hanging::hurt_hanging_by_explosion_with_source(
            self,
            center,
            radius,
            source_in_water,
            false,
            owner,
            owner_creative,
        );
        let mut damage = tnt_blast_source(&source, owner);
        damage.position = Some(center);
        // 位 0：跳过 `hurtEntities`，牛不掉血、玩家包里没有击退向量。
        let hit_players = if brk & 1 != 0 {
            Vec::new()
        } else {
            hurt_living_by_explosion(self, Some(&source), damage, center, radius)
        };
        crate::entity::end_crystal::hurt_by_explosion(
            self,
            center,
            radius,
            Some(source.uid),
            &damage,
        );
        // `ServerLevel.explode` 的 `TNT` 分支：`tnt_explosion_drop_decay` 开着时按半径衰减掉落。
        // `Explosion.getIndirectSourceEntity`：`PrimedTnt` 返回 `getOwner()`，`MinecartTNT` 恒空。
        //
        // The `TNT` branch of `ServerLevel.explode`: drops decay by radius when
        // `tnt_explosion_drop_decay` is on. `Explosion.getIndirectSourceEntity` returns
        // `getOwner()` for `PrimedTnt` and `null` for `MinecartTNT`.
        let decay = self
            .block_game_rules()
            .tnt_explosion_drop_decay
            .then_some(radius);
        let indirect_owner = (!preserve_rails).then_some(owner).flatten();
        self.interact_with_blocks(
            &mut broken,
            decay,
            Some(source.kind.entity_type()),
            indirect_owner,
            &damage,
        );
        self.push_effect(Effect::Explode {
            center,
            radius,
            block_count,
            hit_players,
            // TNT 总是破坏方块，`isSmall` 只看半径。
            // TNT always interacts with blocks, so `isSmall` only looks at the radius.
            is_small: radius < 2.0,
            play_sound: true,
            source_type: Some(source.kind.entity_type()),
            style: ExplosionStyle::Default,
        });
    }

    /// `ServerLevel.explode(..., ExplosionInteraction.TRIGGER)`：风弹的爆炸。
    ///
    /// `SimpleExplosionDamageCalculator(true, false, knockback, immuneBlocks)`
    /// 不伤实体，但仍按曝光度击退；`explodesBlocks=true` 所以方块进 `toBlow`，
    /// 先发 `GameEvent.EXPLODE`，射线和 `interactWithBlocks` 的打乱照旧取世界随机源，
    /// `TRIGGER_BLOCK` 下按各块覆写的 `onExplosionHit` 触发蜡烛、钟、按钮、门、栅栏门、
    /// 拉杆、活板门与蜂巢，然后直接返回（不掉落、不破坏）。
    ///
    /// 爆炸包的粒子和音效看 `style`（`WindCharge.explode` 传风弹的小 / 大阵风粒子和
    /// `WIND_CHARGE_BURST`，旋风人风弹和盘旋传 `BREEZE_WIND_CHARGE_BURST`），`isSmall`
    /// 照 `ServerExplosion.isSmall`：`TRIGGER_BLOCK` 算与方块交互，只看半径是否小于 2。
    /// `play_sound` 是 `source == null || !source.isSilent()`。
    ///
    /// Wind charge explosions (`TRIGGER`): emits `GameEvent.EXPLODE`, applies no entity damage
    /// but exposure-scaled knockback, shuffles the hit positions and runs each block's
    /// `TRIGGER_BLOCK` `onExplosionHit` override (candles, bells, buttons, doors, fence gates,
    /// levers, trapdoors and beehives) without drops or removal. The packet's particles and
    /// sound follow `style`; `isSmall` is `radius < 2` because `TRIGGER_BLOCK` counts as
    /// interacting with blocks; `play_sound` is `source == null || !source.isSilent()`.
    #[allow(clippy::too_many_arguments)]
    pub fn explode_wind_charge(
        &mut self,
        center: Vec3,
        radius: f32,
        knockback: f32,
        source: EntityUid,
        source_type: i32,
        can_trigger_blocks: bool,
        style: ExplosionStyle,
        play_sound: bool,
    ) {
        let source_player = self.level().player_view(source).map(|player| player.uid);
        self.game_event(
            crate::game_event::GameEvent::Explode,
            center,
            crate::game_event::dispatch::EventContext {
                source_entity: Some(source),
                source_player,
                ..Default::default()
            },
        );
        let mut broken = self.calculate_wind_charge_positions(center, radius);
        let block_count = broken.len() as i32;
        let mut damage = DamageSource::environment(DamageKind::WindCharge);
        damage.direct = Some(source);
        damage.position = Some(center);
        let hit_players =
            hurt_living_by_explosion_with(self, damage, center, radius, false, knockback);
        // `interactWithBlocks`：打乱之后逐格 `onExplosionHit`。TRIGGER_BLOCK 时
        // `BlockBehaviour.onExplosionHit` 在触发完方块效果后直接返回；`canTriggerBlocks`
        // 对 `BreezeWindCharge` 还看 `mob_griefing`，关着时只剩蜂巢激怒。
        self.random().shuffle(&mut broken);
        for pos in broken {
            self.trigger_wind_charge_block(pos, can_trigger_blocks);
        }
        self.push_effect(Effect::Explode {
            center,
            radius,
            block_count,
            hit_players,
            is_small: radius < 2.0,
            play_sound,
            source_type: Some(source_type),
            style,
        });
    }

    /// 风爆 `wind_burst` 的 `explode`：先发无源 `GameEvent.EXPLODE`，按 `knockback_multiplier`
    /// 推开范围内的实体，打乱命中格并走 `TRIGGER_BLOCK` 触发方块（`source == null`，
    /// `canTriggerBlocks()` 恒真），不伤实体也不破坏方块。返回
    /// `(被炸到的方块数, 被推开的玩家 (uid, 击退向量))`，调用方把攻击者那一份写进
    /// 自己的速度、方块数带进爆炸包。
    ///
    /// The wind burst `explode` (`ExplosionInteraction.TRIGGER`, `source == null`): emits
    /// `GameEvent.EXPLODE`, pushes entities by `knockback_multiplier`, shuffles hit blocks and
    /// triggers them with `canTriggerBlocks() == true` without hurting or breaking blocks.
    /// Returns `(block count, pushed players (uid, knockback))`.
    pub fn explode_wind_burst(
        &mut self,
        center: Vec3,
        radius: f32,
        knockback_multiplier: f32,
    ) -> (i32, Vec<(EntityUid, Vec3)>) {
        self.game_event(
            crate::game_event::GameEvent::Explode,
            center,
            crate::game_event::dispatch::EventContext::default(),
        );
        let mut broken = self.calculate_wind_charge_positions(center, radius);
        let block_count = broken.len() as i32;
        let damage = DamageSource::environment(DamageKind::Explosion);
        let hit_players = hurt_living_by_explosion_with(
            self,
            damage,
            center,
            radius,
            false,
            knockback_multiplier,
        );
        self.random().shuffle(&mut broken);
        for pos in broken {
            self.trigger_wind_charge_block(pos, true);
        }
        (block_count, hit_players)
    }

    /// `ServerExplosion.calculateExplodedPositions`，按 `SimpleExplosionDamageCalculator`
    /// 的免疫方块标签把抗性换成 3600000.0f（射线到此为止）。
    fn calculate_wind_charge_positions(&mut self, center: Vec3, radius: f32) -> Vec<BlockPos> {
        let mut blown = PositionSet::default();
        for xx in 0..RAY_GRID {
            for yy in 0..RAY_GRID {
                for zz in 0..RAY_GRID {
                    if xx != 0
                        && xx != RAY_GRID - 1
                        && yy != 0
                        && yy != RAY_GRID - 1
                        && zz != 0
                        && zz != RAY_GRID - 1
                    {
                        continue;
                    }
                    let xd = f64::from(xx as f32 / 15.0 * 2.0 - 1.0);
                    let yd = f64::from(yy as f32 / 15.0 * 2.0 - 1.0);
                    let zd = f64::from(zz as f32 / 15.0 * 2.0 - 1.0);
                    let length = (xd * xd + yd * yd + zd * zd).sqrt();
                    let (xd, yd, zd) = (xd / length, yd / length, zd / length);
                    let mut remaining = radius * (0.7 + self.random().next_float() * 0.6);
                    let (mut xp, mut yp, mut zp) = (center.x, center.y, center.z);
                    while remaining > 0.0 {
                        let pos = BlockPos::new(mth::floor(xp), mth::floor(yp), mth::floor(zp));
                        if !self.is_in_world_bounds(pos) {
                            break;
                        }
                        let state = self.block_state(pos);
                        let fluid = state.fluid();
                        // `SimpleExplosionDamageCalculator.getBlockExplosionResistance`：
                        // `immuneBlocks` 存在时只判这个标签，命中给 3600000.0f，
                        // 没命中直接返回 `Optional.empty()`，**不**回退到基类的
                        // `max(方块抗性, 流体抗性)`（风弹就是这种计算器）。
                        let resistance = state
                            .is_tagged(
                                mc_bamboo_data::tags::block_tags::BLOCKS_WIND_CHARGE_EXPLOSIONS,
                            )
                            .then_some(3_600_000.0_f32);
                        let _ = fluid;
                        if let Some(resistance) = resistance {
                            remaining -= (resistance + RESISTANCE_BONUS) * RESISTANCE_COST;
                        }
                        if remaining > 0.0 {
                            blown.insert(pos);
                        }
                        xp += xd * f64::from(STEP);
                        yp += yd * f64::from(STEP);
                        zp += zd * f64::from(STEP);
                        remaining -= POWER_PER_STEP;
                    }
                }
            }
        }
        blown.into_java_order()
    }

    /// `BlockBehaviour.onExplosionHit` 在 `TRIGGER_BLOCK` 下的全部分支：蜂巢无条件激怒附近
    /// 蜜蜂；其余方块在 `canTriggerBlocks()` 为真时按类触发（蜡烛 / 蜡烛蛋糕熄灭、钟鸣响、
    /// 按钮按下、门与氧化铜门下半开合、栅栏门开合、拉杆切换、活板门与氧化铜活板门开合）。
    /// 直接按 `BlockClass` 枚举分派，不扫祖先表、不额外查表。
    ///
    /// All `TRIGGER_BLOCK` branches of `BlockBehaviour.onExplosionHit`: beehives always anger
    /// nearby bees; when `canTriggerBlocks()` is true, candles and candle cakes extinguish,
    /// bells ring, buttons press, lower doors toggle, fence gates toggle, levers pull, and
    /// trapdoors toggle. Dispatches directly on `BlockClass` without extra lookups.
    fn trigger_wind_charge_block(&mut self, pos: BlockPos, can_trigger_blocks: bool) {
        let state = self.block_state(pos);
        if state.is_air() {
            return;
        }
        use mc_bamboo_data::BlockClass as C;
        let class = state.block().class;
        // `BeehiveBlock.onExplosionHit`：`TRIGGER_BLOCK` 下 `super` 什么都不做，但之后照样
        // `angerNearbyBees`，也不看 `canTriggerBlocks`。
        // `BeehiveBlock.onExplosionHit`: under `TRIGGER_BLOCK` the `super` call does
        // nothing, yet `angerNearbyBees` still runs, regardless of `canTriggerBlocks`.
        if class == C::BeehiveBlock {
            crate::behaviour::machines::beehive_entity::anger_nearby_bees(self, pos);
            return;
        }
        if !can_trigger_blocks {
            return;
        }
        match class {
            C::CandleBlock | C::CandleCakeBlock if state.get(crate::state::LIT) => {
                crate::behaviour::misc::candle::extinguish(state, self, pos, None);
            }
            C::BellBlock => {
                crate::behaviour::attached::bell::ring(
                    self,
                    pos,
                    None,
                    crate::behaviour::attached::bell::Ringer::default(),
                );
            }
            C::ButtonBlock if !state.get(crate::state::POWERED) => {
                crate::behaviour::attached::button_press(state, self, pos, None);
            }
            C::DoorBlock | C::WeatheringCopperDoorBlock
                if state.get(crate::state::DOUBLE_BLOCK_HALF)
                    == crate::state::DoubleBlockHalf::Lower
                    && !state.get(crate::state::POWERED)
                    && wind_charge_can_open(state) =>
            {
                let open = !state.get(crate::state::OPEN);
                crate::behaviour::building::door_set_open(self, state, pos, open, None);
            }
            C::FenceGateBlock if !state.get(crate::state::POWERED) => {
                crate::behaviour::building::fence_gate_toggle_by_explosion(state, self, pos);
            }
            C::LeverBlock => {
                crate::behaviour::attached::lever_pull(state, self, pos);
            }
            C::TrapDoorBlock | C::WeatheringCopperTrapDoorBlock
                if !state.get(crate::state::POWERED) && wind_charge_can_open(state) =>
            {
                crate::behaviour::building::trapdoor_toggle(state, self, pos, None);
            }
            _ => {}
        }
    }

    /// `ServerLevel.explode(source, ..., ExplosionInteraction.MOB)`：来源是一个生物。
    /// 射线之后先伤实体；`mobGriefing` 关着时方块不动（`BlockInteraction.KEEP`），
    /// 开着时按 `mobExplosionDropDecay` 决定掉落带不带衰减。爆炸包发给范围内玩家。
    ///
    /// `ServerLevel.explode(source, ..., ExplosionInteraction.MOB)` for a mob source.
    /// Entities are hurt after the rays; blocks stay under disabled `mobGriefing`
    /// (`BlockInteraction.KEEP`), otherwise `mobExplosionDropDecay` picks decayed drops.
    /// The blast packet is sent to players in range.
    pub(crate) fn explode_mob(
        &mut self,
        source: &EntityPublic,
        center: Vec3,
        radius: f32,
        resistance_cap: Option<f32>,
    ) {
        let damage = blast_source(source);
        self.explode_mob_with(source, center, radius, resistance_cap, damage, false, false);
    }

    #[cfg(feature = "oracle-samples")]
    pub fn explode_mob_for_oracle(&mut self, source: &EntityPublic, center: Vec3, radius: f32) {
        self.explode_mob(source, center, radius, None);
    }

    #[cfg(feature = "oracle-samples")]
    pub fn explode_end_crystal_for_oracle(
        &mut self,
        source: &EntityPublic,
        center: Vec3,
        damage: DamageSource,
    ) {
        self.explode_end_crystal(source, center, damage);
    }

    #[cfg(feature = "oracle-samples")]
    pub fn explode_bad_respawn_point_for_oracle(&mut self, center: Vec3) {
        self.explode_bad_respawn_point(center, None);
    }

    /// `SulfurCube.tickFuse` 的 `explode(this, getDefaultDamageSource, null, x, getY(0.0625), z,
    /// power, causesFire, mobGriefing ? TNT : NONE)`：伤害来源和苦力怕一样（自己既是直接来源
    /// 也是责任方），`mobGriefing` 关着时是 `NONE`（`KEEP`，不动方块），开着时是 `TNT`，掉落
    /// 衰减看 `tntExplosionDropDecay`；`causesFire` 不受 `mobGriefing` 管。粒子和音效是缺省那套。
    /// 门控 `tntExplodes` 在调用方。传送过门时的 `USED_PORTAL_DAMAGE_CALCULATOR`（不炸下界
    /// 传送门方块）和 TNT 一样没做。
    ///
    /// The `explode(this, getDefaultDamageSource, null, x, getY(0.0625), z, power, causesFire,
    /// mobGriefing ? TNT : NONE)` of `SulfurCube.tickFuse`: the creeper's damage source (the cube
    /// is both direct and causing entity), `NONE` (`KEEP`) without `mobGriefing`, otherwise `TNT`
    /// whose drop decay follows `tntExplosionDropDecay`; `causesFire` ignores `mobGriefing`.
    /// Default particles and sound. The caller gates on `tntExplodes`. The
    /// `USED_PORTAL_DAMAGE_CALCULATOR` after a portal trip is not modelled, as for TNT.
    pub(crate) fn explode_sulfur_cube(
        &mut self,
        source: &EntityPublic,
        center: Vec3,
        radius: f32,
        fire: bool,
    ) {
        let damage = blast_source(source);
        self.explode_mob_with(source, center, radius, None, damage, fire, true);
    }

    /// `LargeFireball.onHit` 的 `level.explode(this, x, y, z, power, mobGriefing, MOB)`：
    /// 和 [`Self::explode_mob`] 同一条 `MOB` 爆炸，伤害来源由火球给（有活体主人是
    /// `player_explosion`，否则 `explosion`），`fire` 为真时最后 `createFire`。
    ///
    /// The `level.explode(this, x, y, z, power, mobGriefing, MOB)` of `LargeFireball.onHit`:
    /// the same `MOB` blast as [`Self::explode_mob`] with the fireball's damage source
    /// (`player_explosion` for a living owner, `explosion` otherwise) and a final
    /// `createFire` when `fire` is set.
    pub(crate) fn explode_fireball(
        &mut self,
        source: &EntityPublic,
        center: Vec3,
        radius: f32,
        fire: bool,
        damage: DamageSource,
    ) {
        self.explode_mob_with(source, center, radius, None, damage, fire, false);
    }

    /// `ServerExplosion.explode` 的 `MOB` 分支：射线、伤实体、`mobGriefing` 时破坏方块，
    /// `fire` 时放火，最后发爆炸包。`tnt_decay` 为真时是硫磺方块怪的
    /// `mobGriefing ? TNT : NONE`：同样只在 `mobGriefing` 开着时动方块，但掉落衰减看
    /// `tntExplosionDropDecay`。
    ///
    /// The `MOB` branch of `ServerExplosion.explode`: rays, entities, blocks under
    /// `mobGriefing`, fire when `fire` is set, then the blast packet. With `tnt_decay` it is
    /// the sulfur cube's `mobGriefing ? TNT : NONE`: blocks still need `mobGriefing`, but the
    /// drop decay follows `tntExplosionDropDecay`.
    #[allow(clippy::too_many_arguments)]
    fn explode_mob_with(
        &mut self,
        source: &EntityPublic,
        center: Vec3,
        radius: f32,
        resistance_cap: Option<f32>,
        damage: DamageSource,
        fire: bool,
        tnt_decay: bool,
    ) {
        let rules = self.block_game_rules();
        self.game_event_with_entity(
            crate::game_event::GameEvent::Explode,
            center,
            Some(source.uid),
            None,
        );
        let mut broken = self.calculate_exploded_positions(center, radius, None, resistance_cap);
        let block_count = broken.len() as i32;
        crate::entity::item::hurt_items_by_explosion(self, center, radius);
        let source_in_water = match &source.kind {
            KindPublic::Mob(mob) => mob.in_water,
            _ => self
                .block_state(BlockPos::containing(source.position))
                .fluid()
                .is_water(),
        };
        crate::entity::hanging::hurt_hanging_by_explosion_with_source(
            self,
            center,
            radius,
            source_in_water,
            true,
            damage.attacker,
            damage.creative_player,
        );
        let hit_players = hurt_living_by_explosion(self, Some(source), damage, center, radius);
        crate::entity::end_crystal::hurt_by_explosion(
            self,
            center,
            radius,
            Some(source.uid),
            &damage,
        );
        let interacts = rules.mob_griefing;
        if interacts {
            let decays = if tnt_decay {
                rules.tnt_explosion_drop_decay
            } else {
                rules.mob_explosion_drop_decay
            };
            let decay = decays.then_some(radius);
            // `Explosion.getIndirectSourceEntity`：生物返回自己，投射物返回其活体主人
            // （`damage.attacker` 在火球 / 凋灵之首处已按活体过滤）。
            //
            // `Explosion.getIndirectSourceEntity`: a mob returns itself; a projectile returns
            // its living owner (`damage.attacker`, already filtered to living entities).
            let indirect_owner = match &source.kind {
                KindPublic::Mob(_) => Some(source.uid),
                _ => damage.attacker,
            };
            self.interact_with_blocks(
                &mut broken,
                decay,
                Some(source.kind.entity_type()),
                indirect_owner,
                &damage,
            );
        }
        if fire {
            self.create_fire(&broken);
        }
        let silent = matches!(&source.kind, KindPublic::Mob(mob) if mob.silent);
        self.push_effect(Effect::Explode {
            center,
            radius,
            block_count,
            hit_players,
            is_small: radius < 2.0 || !interacts,
            play_sound: !silent,
            source_type: Some(source.kind.entity_type()),
            style: ExplosionStyle::Default,
        });
    }

    /// `RespawnAnchorBlock.explode` 走到 `ServerLevel.explode(..., BLOCK)`：强度 5、带火，
    /// 伤害类型 `bad_respawn_point`。`anchor` 是被移除的重生锚那格，近水时按水的抗性算。
    ///
    /// `RespawnAnchorBlock.explode` lands in `ServerLevel.explode(..., BLOCK)`: power 5,
    /// fire, `bad_respawn_point` damage. `anchor` is the removed block position; its
    /// resistance becomes water's when the anchor sat next to water.
    pub(crate) fn explode_respawn_anchor(&mut self, center: Vec3, anchor: BlockPos) {
        // `removeBlock(pos, false)`：先移除重生锚，再算水和爆炸。
        self.remove_block(anchor);
        let water_resistance = self.respawn_anchor_near_water(anchor).then_some((
            anchor,
            BlockState(blocks::WATER).block().explosion_resistance,
        ));
        self.explode_bad_respawn_point(center, water_resistance);
    }

    /// `Level.explode(null, damageSources().badRespawnPointExplosion(center), calculator,
    /// center, 5, true, BLOCK)`：重生锚和下界、末地里的床共用。`water_resistance` 是重生锚
    /// 那个计算器的水特判，床传的是空的计算器。
    ///
    /// The `bad_respawn_point` explosion shared by respawn anchors and beds used where
    /// they explode: power 5, fire, `BLOCK` interaction. `water_resistance` is the
    /// anchor's calculator override; beds pass no calculator.
    pub(crate) fn explode_bad_respawn_point(
        &mut self,
        center: Vec3,
        water_resistance: Option<(BlockPos, f32)>,
    ) {
        let rules = self.block_game_rules();
        self.game_event_with_entity(crate::game_event::GameEvent::Explode, center, None, None);
        let mut broken = self.calculate_exploded_positions(center, 5.0, water_resistance, None);
        let block_count = broken.len() as i32;
        crate::entity::item::hurt_items_by_explosion(self, center, 5.0);
        crate::entity::hanging::hurt_hanging_by_explosion(self, center, 5.0, false, false);
        let mut damage = DamageSource::environment(DamageKind::BadRespawnPoint);
        damage.position = Some(center);
        let hit_players = hurt_living_by_explosion(self, None, damage, center, 5.0);
        crate::entity::end_crystal::hurt_by_explosion(self, center, 5.0, None, &damage);
        let decay = rules.block_explosion_drop_decay.then_some(5.0);
        self.interact_with_blocks(&mut broken, decay, None, None, &damage);
        self.create_fire(&broken);
        self.push_effect(Effect::Explode {
            center,
            radius: 5.0,
            block_count,
            hit_players,
            is_small: false,
            play_sound: true,
            source_type: None,
            style: ExplosionStyle::Default,
        });
    }

    /// `EndCrystal.hurtServer` 的 `level.explode(this, damage, null, x, y, z, 6, false, BLOCK)`：
    /// `BLOCK` 交互不看 `mobGriefing`，掉落带不带衰减看 `blockExplosionDropDecay`；不放火。
    /// 水晶不跑 `baseTick`，`isInWater()` 恒假，挂画和展示框总是挨炸。
    ///
    /// The crystal's `BLOCK` explosion: power 6, no fire; `mobGriefing` is not
    /// consulted, `blockExplosionDropDecay` picks decayed drops. A crystal never
    /// runs `baseTick`, so it is never in water and hanging entities are hit.
    pub(crate) fn explode_end_crystal(
        &mut self,
        source: &EntityPublic,
        center: Vec3,
        mut damage: DamageSource,
    ) {
        let radius = crate::entity::end_crystal::EXPLOSION_POWER;
        let rules = self.block_game_rules();
        self.game_event_with_entity(
            crate::game_event::GameEvent::Explode,
            center,
            Some(source.uid),
            None,
        );
        let mut broken = self.calculate_exploded_positions(center, radius, None, None);
        let block_count = broken.len() as i32;
        crate::entity::item::hurt_items_by_explosion(self, center, radius);
        crate::entity::hanging::hurt_hanging_by_explosion_with_source(
            self,
            center,
            radius,
            false,
            false,
            damage.attacker,
            damage.creative_player,
        );
        damage.position = Some(center);
        let hit_players = hurt_living_by_explosion(self, Some(source), damage, center, radius);
        crate::entity::end_crystal::hurt_by_explosion(
            self,
            center,
            radius,
            Some(source.uid),
            &damage,
        );
        let decay = rules.block_explosion_drop_decay.then_some(radius);
        self.interact_with_blocks(
            &mut broken,
            decay,
            Some(source.kind.entity_type()),
            None,
            &damage,
        );
        self.push_effect(Effect::Explode {
            center,
            radius,
            block_count,
            hit_players,
            is_small: false,
            play_sound: true,
            source_type: Some(source.kind.entity_type()),
            style: ExplosionStyle::Default,
        });
    }

    /// `DragonRespawnStage.SUMMONING_PILLARS` 炸柱顶：`level.explode(null, cx + 0.5, h, cz + 0.5, 5,
    /// BLOCK)`。没有来源实体，伤害是 `explosion(null, null)`（没有来源位置），不带火；`BLOCK`
    /// 交互不看 `mobGriefing`，掉落带不带衰减看 `blockExplosionDropDecay`。
    ///
    /// The pillar-top blast of the respawn sequence: no source entity, damage
    /// `explosion(null, null)`, no fire, `BLOCK` interaction.
    pub fn explode_respawn_pillar(&mut self, center: Vec3) {
        const RADIUS: f32 = 5.0;
        let rules = self.block_game_rules();
        self.game_event_with_entity(crate::game_event::GameEvent::Explode, center, None, None);
        let mut broken = self.calculate_exploded_positions(center, RADIUS, None, None);
        let block_count = broken.len() as i32;
        crate::entity::item::hurt_items_by_explosion(self, center, RADIUS);
        crate::entity::hanging::hurt_hanging_by_explosion(self, center, RADIUS, false, false);
        let damage = DamageSource::environment(DamageKind::Explosion);
        let hit_players = hurt_living_by_explosion(self, None, damage, center, RADIUS);
        crate::entity::end_crystal::hurt_by_explosion(self, center, RADIUS, None, &damage);
        let decay = rules.block_explosion_drop_decay.then_some(RADIUS);
        self.interact_with_blocks(&mut broken, decay, None, None, &damage);
        self.push_effect(Effect::Explode {
            center,
            radius: RADIUS,
            block_count,
            hit_players,
            is_small: false,
            play_sound: true,
            source_type: None,
            style: ExplosionStyle::Default,
        });
    }

    /// `DragonRespawnStage.SUMMONING_DRAGON` 收尾时每颗重生水晶的
    /// `level.explode(crystal, x, y, z, 6, NONE)`：伤害 `explosion(crystal, null)`，不带火；`NONE`
    /// 是 `KEEP`，射线照算（取世界随机源）但不碰方块，挂画和展示框只在 `mobGriefing` 开着时挨炸，
    /// 爆炸包是小爆炸。水晶可能已经被前一颗的爆炸打掉（官方照样在它的位置炸）；`source` 是它的
    /// 编号（伤害的直接来源、排除它自己），表里已经找不到它时是 `None`。
    ///
    /// Each respawn crystal's closing blast: damage `explosion(crystal, null)`,
    /// no fire, `NONE` (= `KEEP`): rays are cast but no block changes, hanging
    /// entities only under `mobGriefing`, a small blast packet. The crystal may
    /// already be dead; `source` is its id when still known.
    pub fn explode_respawn_crystal(&mut self, source: Option<EntityUid>, center: Vec3) {
        let radius = crate::entity::end_crystal::EXPLOSION_POWER;
        let rules = self.block_game_rules();
        self.game_event_with_entity(crate::game_event::GameEvent::Explode, center, source, None);
        let broken = self.calculate_exploded_positions(center, radius, None, None);
        let block_count = broken.len() as i32;
        crate::entity::item::hurt_items_by_explosion(self, center, radius);
        if rules.mob_griefing {
            crate::entity::hanging::hurt_hanging_by_explosion(self, center, radius, false, false);
        }
        let mut damage = DamageSource::environment(DamageKind::Explosion);
        damage.direct = source;
        damage.position = Some(center);
        let public = source
            .and_then(|uid| self.entity(uid))
            .filter(|entity| !entity.removed)
            .map(|entity| entity.split().public);
        let hit_players = hurt_living_by_explosion(self, public.as_ref(), damage, center, radius);
        crate::entity::end_crystal::hurt_by_explosion(self, center, radius, source, &damage);
        self.push_effect(Effect::Explode {
            center,
            radius,
            block_count,
            hit_players,
            is_small: true,
            play_sound: true,
            source_type: public.as_ref().map(|public| public.kind.entity_type()),
            style: ExplosionStyle::Default,
        });
    }

    /// `RespawnAnchorBlock.explode` 的 `inWater`：四个水平邻居之一「会流的水」，
    /// 或者上方是水（`FluidTags.WATER`）。
    fn respawn_anchor_near_water(&self, anchor: BlockPos) -> bool {
        for (dx, dz) in [(1, 0), (-1, 0), (0, 1), (0, -1)] {
            if self.water_would_flow(anchor.offset(dx, 0, dz)) {
                return true;
            }
        }
        self.block_state(anchor.above()).fluid().is_water()
    }

    /// `RespawnAnchorBlock.isWaterThatWouldFlow`：源头水，或高度至少 2 且下方不是水的流水。
    fn water_would_flow(&self, pos: BlockPos) -> bool {
        let fluid = self.block_state(pos).fluid();
        if !fluid.is_water() {
            return false;
        }
        if fluid.is_source() {
            return true;
        }
        if fluid.amount() < 2 {
            return false;
        }
        !self.block_state(pos.below()).fluid().is_water()
    }

    /// `ServerExplosion.createFire`：每个被炸的格 1/3 概率，格子是空气且下方是完整渲染
    /// 方块时就放火。
    fn create_fire(&mut self, broken: &[BlockPos]) {
        for pos in broken {
            if self.random().next_int(3) != 0 {
                continue;
            }
            if !self.block_state(*pos).is_air() {
                continue;
            }
            if !self.block_state(pos.below()).is_solid_render() {
                continue;
            }
            self.set_block_and_update(*pos, BlockState(blocks::FIRE));
        }
    }

    /// `ServerExplosion.interactWithBlocks`：打乱、逐格破坏、最后一起弹出掉落。
    /// `decay` 是 `DESTROY_WITH_DECAY` 下交给战利品表的爆炸半径，`source_type` 是
    /// `getDirectSourceEntity()` 那个 `THIS_ENTITY` 的实体类型（没有来源实体时为 `None`），
    /// `indirect_owner` 是 `Explosion.getIndirectSourceEntity()` 的编号，`damage` 是
    /// `ServerExplosion.getDamageSource()`（嘎吱之心拿它拆护卫）。
    /// 打乱就地发生，后面的 `createFire` 按打乱后的顺序放火（官方用的是同一个列表）。
    ///
    /// `ServerExplosion.interactWithBlocks`: shuffle, break each block, then pop the drops.
    /// `decay` is the radius handed to loot tables under `DESTROY_WITH_DECAY`, `source_type`
    /// the `THIS_ENTITY` of `getDirectSourceEntity()`, `indirect_owner` the uid of
    /// `Explosion.getIndirectSourceEntity()` and `damage` `ServerExplosion.getDamageSource()`
    /// (a creaking heart removes its protector with it). The shuffle is in place, so
    /// `createFire` later walks the same shuffled order.
    fn interact_with_blocks(
        &mut self,
        broken: &mut [BlockPos],
        decay: Option<f32>,
        source_type: Option<i32>,
        indirect_owner: Option<EntityUid>,
        damage: &DamageSource,
    ) {
        // `Util.shuffle(toBlow, level.random)`。
        self.random().shuffle(broken);
        // 循环外查一次间接来源玩家，没有特殊方块的爆炸零额外开销。
        // Resolve the indirect player once outside the loop so plain blasts pay nothing extra.
        let indirect = resolve_blast_indirect(self, indirect_owner);
        // `interactWithBlocks`：先收齐掉落，整圈方块处理完才 `popResource`。
        // `interactWithBlocks` collects drops, then `popResource`s them after every block.
        let mut drops = Vec::new();
        // 这次爆炸从蜂巢里放出的蜂；实体 tick 里它们还在待并入队列，激怒时要补进去。
        // Bees this blast released; during an entity tick they are still pending, so
        // `angerNearbyBees` is handed them explicitly.
        let mut released = Vec::new();
        for pos in broken.iter().copied() {
            let state = self.block_state(pos);
            if state.is_air() {
                continue;
            }
            // `CreakingHeartBlock.onExplosionHit`：所有进 `interact_with_blocks` 的爆炸都是
            // `DESTROY` / `DESTROY_WITH_DECAY`（`shouldAffectBlocklikeEntities() == true`），
            // 在 `super.onExplosionHit` 之前用非空伤害来源拆除护卫，再给符合条件的间接玩家经验。
            //
            // `CreakingHeartBlock.onExplosionHit`: every blast reaching `interact_with_blocks`
            // has `shouldAffectBlocklikeEntities() == true`, so remove the protector with a
            // non-null damage source and try awarding XP to an eligible indirect player before
            // `super.onExplosionHit`.
            if state.is_a(BlockAncestor::CreakingHeartBlock) {
                let had_be = self
                    .with_block_entity::<
                        crate::behaviour::misc::creaking_heart_entity::CreakingHeartEntity,
                        _,
                    >(pos, |heart, world| heart.remove_protector_by(world, damage))
                    .is_some();
                if had_be && indirect.awards_heart_xp {
                    crate::behaviour::misc::creaking_heart::try_award_experience(self, state, pos);
                }
            }
            // `TntBlock.dropFromExplosion` 返回假，别的方块默认掉落。
            // `TntBlock.dropFromExplosion` is false. Every other block drops by default.
            let was_tnt = state.is_a(BlockAncestor::TntBlock);
            // 只有蜂箱和蜂巢是 `BeehiveBlock`，覆写的 `onExplosionHit` / `getDrops` 归它们。
            // Only bee nests and beehives are `BeehiveBlock`s with those overrides.
            let is_hive = state.is_a(BlockAncestor::BeehiveBlock);
            if !was_tnt {
                // 26.3 `BlockBehaviour.onExplosionHit` 先调 `spawnAfterBreak(..., ItemStack.EMPTY, isPlayer)`：
                // 间接来源是玩家时掉矿石/幽匿/刷怪笼经验，虫蚀方块刷出蠹虫；之后才是 `getDrops`。
                //
                // 26.3 `BlockBehaviour.onExplosionHit` calls `spawnAfterBreak(..., ItemStack.EMPTY, isPlayer)`
                // first (block experience for player-attributed blasts and infested silverfish),
                // then `getDrops`.
                self.spawn_after_break(
                    state,
                    pos,
                    &mc_bamboo_protocol::item::ItemStack::empty(),
                    indirect.is_player(),
                );
                // `BeehiveBlock.getDrops`：`THIS_ENTITY` 是点燃的 TNT、苦力怕、凋灵之首、
                // 凋灵或 TNT 矿车时，先 `emptyAllLivingFromHive(null, state, EMERGENCY)` 再掷表。
                // `BeehiveBlock.getDrops`: for primed TNT, creeper, wither skull, wither or
                // TNT minecart, run `emptyAllLivingFromHive(null, state, EMERGENCY)` first.
                if is_hive
                    && source_type
                        .is_some_and(crate::behaviour::machines::beehive_entity::is_blast_source)
                    && let Some(bees) = self.with_block_entity::<
                        crate::behaviour::machines::beehive_entity::BeehiveEntity,
                        _,
                    >(pos, |hive, world| {
                        hive.release_all(
                            world,
                            state,
                            crate::behaviour::machines::beehive_entity::ReleaseStatus::Emergency,
                            None,
                        )
                    })
                {
                    released.extend(bees);
                }
                if let Some(drop_state) = self.effective_drop_state(state, pos) {
                    let stacks = match decay {
                        Some(radius) => {
                            self.explosion_block_drops_decayed(drop_state, pos, radius, source_type)
                        }
                        None => self.explosion_block_drops(drop_state, pos, source_type),
                    };
                    for stack in stacks {
                        collect_drop(&mut drops, pos, stack);
                    }
                }
            }
            // `setBlockAndUpdate` 在 `wasExploded` 之前。容器的 `dropContents` 就在这一步取数。
            // `setBlockAndUpdate` runs before `wasExploded`. Container `dropContents` draws here.
            self.set_block_and_update(pos, BlockState::AIR);
            if was_tnt {
                self.spawn_short_fuse_tnt_with_owner(pos, indirect.player);
            }
            // `BeehiveBlock.onExplosionHit`：`super.onExplosionHit` 之后激怒附近蜜蜂（包含刚放出的）。
            // `BeehiveBlock.onExplosionHit`: anger nearby bees (including just-released ones)
            // after `super.onExplosionHit`.
            if is_hive {
                crate::behaviour::machines::beehive_entity::anger_nearby_bees_with(
                    self, pos, &released,
                );
            }
        }
        for (pos, stack) in drops {
            self.pop_resource(pos, stack);
        }
    }

    /// `ServerExplosion.calculateExplodedPositions`：从 16 立方网格最外层每一格朝外射一条线，
    /// 线上剩多少爆炸强度就炸掉沿途的方块。
    ///
    /// `water_resistance` 是重生锚爆炸的水特判：被移除的那一格在近水时按水的抗性算
    /// （`RespawnAnchorBlock$1.getBlockExplosionResistance`）。
    ///
    /// 每条线开头从世界随机源取一个数，所以这个函数的调用次数和顺序都影响后续的随机数。
    fn calculate_exploded_positions(
        &mut self,
        center: Vec3,
        radius: f32,
        water_resistance: Option<(BlockPos, f32)>,
        resistance_cap: Option<f32>,
    ) -> Vec<BlockPos> {
        let mut blown = PositionSet::default();
        for xx in 0..RAY_GRID {
            for yy in 0..RAY_GRID {
                for zz in 0..RAY_GRID {
                    if xx != 0
                        && xx != RAY_GRID - 1
                        && yy != 0
                        && yy != RAY_GRID - 1
                        && zz != 0
                        && zz != RAY_GRID - 1
                    {
                        continue;
                    }
                    // 官方的坐标和长度都是 `float` 算完才变成 `double`。
                    let xd = f64::from(xx as f32 / 15.0 * 2.0 - 1.0);
                    let yd = f64::from(yy as f32 / 15.0 * 2.0 - 1.0);
                    let zd = f64::from(zz as f32 / 15.0 * 2.0 - 1.0);
                    let length = (xd * xd + yd * yd + zd * zd).sqrt();
                    let (xd, yd, zd) = (xd / length, yd / length, zd / length);
                    let mut remaining = radius * (0.7 + self.random().next_float() * 0.6);
                    let (mut xp, mut yp, mut zp) = (center.x, center.y, center.z);
                    while remaining > 0.0 {
                        let pos = BlockPos::new(mth::floor(xp), mth::floor(yp), mth::floor(zp));
                        let state = self.block_state(pos);
                        let fluid = state.fluid();
                        if !self.is_in_world_bounds(pos) {
                            break;
                        }
                        let overridden = water_resistance
                            .filter(|(anchor, _)| *anchor == pos)
                            .map(|(_, resistance)| resistance);
                        if overridden.is_some() || !(state.is_air() && fluid.is_empty()) {
                            let mut resistance = overridden.unwrap_or_else(|| {
                                let resistance = state.block().explosion_resistance;
                                resistance.max(fluid_resistance(fluid))
                            });
                            // `WitherSkull.getBlockExplosionResistance`：蓝色危险头把
                            // `WitherBoss.canDestroy` 的方块抗性压到 0.8。
                            //
                            // `WitherSkull.getBlockExplosionResistance`: a dangerous
                            // skull caps `WitherBoss.canDestroy` blocks' resistance at 0.8.
                            if let Some(cap) = resistance_cap
                                && super::mob::wither::can_destroy(state)
                            {
                                resistance = resistance.min(cap);
                            }
                            remaining -= (resistance + RESISTANCE_BONUS) * RESISTANCE_COST;
                        }
                        // `ExplosionDamageCalculator.shouldBlockExplode` 恒为真。
                        if remaining > 0.0 {
                            blown.insert(pos);
                        }
                        let step = f64::from(STEP);
                        xp += xd * step;
                        yp += yd * step;
                        zp += zd * step;
                        remaining -= POWER_PER_STEP;
                    }
                }
            }
        }
        blown.into_java_order()
    }
}

/// 爆炸间接来源（`Explosion.getIndirectSourceEntity()`）对块交互的预解结果。
///
/// Pre-resolved `Explosion.getIndirectSourceEntity()` facts for the block loop.
#[derive(Clone, Copy)]
struct BlastIndirect {
    /// 间接来源是玩家时的 `(编号, UUID)`：连锁点燃的 TNT 记它为点燃者。
    ///
    /// `(uid, UUID)` when the indirect source is a player: chained TNT records it as the
    /// igniter.
    player: Option<(EntityUid, Option<[u8; 16]>)>,
    /// `CreakingHeartBlock.tryAwardExperience` 的玩家前置条件：
    /// 是玩家且 `!preventsBlockDrops() && !isSpectator()`。
    ///
    /// The player preconditions of `CreakingHeartBlock.tryAwardExperience`.
    awards_heart_xp: bool,
}

impl BlastIndirect {
    /// `explosion.getIndirectSourceEntity() instanceof Player`。
    const fn is_player(self) -> bool {
        self.player.is_some()
    }
}

/// 每次爆炸只查一次玩家表；没有间接来源的爆炸直接返回。
///
/// One player lookup per explosion; blasts without an indirect source return at once.
fn resolve_blast_indirect(world: &World, owner: Option<EntityUid>) -> BlastIndirect {
    let player = owner.and_then(|uid| world.level().player_view(uid));
    BlastIndirect {
        player: player.map(|view| (view.uid, view.uuid)),
        awards_heart_xp: player.is_some_and(|view| !view.creative && !view.spectator),
    }
}

/// `ExplosionDamageCalculator.getEntityDamageAmount`。
fn blast_damage(dist: f64, exposure: f32, double_radius: f64) -> f32 {
    let power = (1.0 - dist) * f64::from(exposure);
    ((power * power + power) / 2.0 * 7.0 * double_radius + 1.0) as f32
}

/// `Explosion.getDefaultDamageSource(level, tnt)`：
/// `DamageSources.explosion(tnt, tnt.getIndirectSourceEntity())`。有 owner 时两个来源
/// 实体都在，是 `player_explosion`（`direct` 指 TNT、`causing` 指 owner）；没有时是
/// `explosion`（`direct` 指 TNT、`causing` 为空）。
///
/// `Explosion.getDefaultDamageSource(level, tnt)`, i.e.
/// `DamageSources.explosion(tnt, tnt.getIndirectSourceEntity())`. With an owner both
/// source entities exist and the kind is `player_explosion` (`direct` is the TNT,
/// `causing` the owner); otherwise `explosion` (`direct` is the TNT, no `causing`).
fn tnt_blast_source(source: &EntityPublic, owner: Option<EntityUid>) -> DamageSource {
    let mut damage = DamageSource::environment(if owner.is_some() {
        DamageKind::PlayerExplosion
    } else {
        DamageKind::Explosion
    });
    damage.direct = Some(source.uid);
    if let Some(owner) = owner {
        damage.attacker = Some(owner);
        damage.attacker_is_player = true;
    }
    damage
}

/// `DamageSources.explosion(direct, causing)`：两个来源实体都有时是 `player_explosion`。
///
/// `DamageSources.explosion(direct, causing)`: `player_explosion` when both exist.
fn blast_source(source: &EntityPublic) -> DamageSource {
    let mut damage = DamageSource::environment(DamageKind::PlayerExplosion);
    damage.attacker = Some(source.uid);
    damage.direct = Some(source.uid);
    damage.position = Some(source.position);
    if let KindPublic::Mob(mob) = &source.kind {
        damage.attacker_uuid = Some(source.uuid);
        damage.charged_creeper =
            mob.mob_type == crate::entity::mob::MobType::Creeper && mob.creeper_powered;
    }
    damage
}

/// `ServerExplosion.hurtEntities` 里生物和玩家的那部分：按距离和曝光度算伤害，
/// 生物再按爆炸击退抗性被推开，玩家记下自己那份击退向量（`getHitPlayers`）。
/// 掉落物由 [`crate::entity::item::hurt_items_by_explosion`] 处理。
/// 官方按实体分区的遍历顺序走一遍；这里先生物（uid 升序）后玩家。
/// 返回被击退的玩家 `(uid, 击退向量)`，供爆炸包逐玩家带一份。
///
/// The mob and player part of `ServerExplosion.hurtEntities`: damage from distance and
/// exposure, plus knockback for mobs scaled by explosion knockback resistance; players
/// record their own knockback (`getHitPlayers`). Items go through
/// [`crate::entity::item::hurt_items_by_explosion`]. Vanilla walks entity sections once;
/// this goes mobs (ascending uid) then players. Returns the hit players as
/// `(uid, knockback)` for the per-player blast packet.
fn hurt_living_by_explosion(
    world: &mut World,
    source: Option<&EntityPublic>,
    damage: DamageSource,
    center: Vec3,
    radius: f32,
) -> Vec<(EntityUid, Vec3)> {
    hurt_living_by_explosion_with_source(world, source, damage, center, radius, true, 1.0)
}

/// `ServerExplosion.hurtEntities` 的通用入口：`damages_entities` 决定是否扣血，
/// `knockback_multiplier` 是 `SimpleExplosionDamageCalculator` 的可选倍率
/// （风弹是 1.22f，旋风人风弹用基类缺省 1）。
fn hurt_living_by_explosion_with(
    world: &mut World,
    damage: DamageSource,
    center: Vec3,
    radius: f32,
    damages_entities: bool,
    knockback_multiplier: f32,
) -> Vec<(EntityUid, Vec3)> {
    hurt_living_by_explosion_with_source(
        world,
        None,
        damage,
        center,
        radius,
        damages_entities,
        knockback_multiplier,
    )
}

fn hurt_living_by_explosion_with_source(
    world: &mut World,
    source: Option<&EntityPublic>,
    damage: DamageSource,
    center: Vec3,
    radius: f32,
    damages_entities: bool,
    knockback_multiplier: f32,
) -> Vec<(EntityUid, Vec3)> {
    if radius < 1.0e-5 {
        return Vec::new();
    }
    let double_radius = f64::from(radius * 2.0);
    let floor = |value: f64| f64::from(mth::floor(value));
    let area = Aabb::new(
        floor(center.x - double_radius - 1.0),
        floor(center.y - double_radius - 1.0),
        floor(center.z - double_radius - 1.0),
        floor(center.x + double_radius + 1.0),
        floor(center.y + double_radius + 1.0),
        floor(center.z + double_radius + 1.0),
    );
    // `ServerExplosion.hurtEntities`：伤害还要过 `source == null ||
    // source.doTeamsAllowDamage(entity)`。击退不受这道门禁影响，仍照常给。
    //
    // `ServerExplosion.hurtEntities`: damage also needs `source == null ||
    // source.doTeamsAllowDamage(entity)`. Knockback is not gated and still applies.
    let blast = Blast {
        damage,
        center,
        double_radius,
        area,
        damages_entities,
        knockback_multiplier,
        source_team: blast_source_team(world, source),
    };
    let source_uid = source.map(|entity| entity.uid);
    let mob_griefing = world.block_game_rules().mob_griefing;
    // `ServerExplosion.hurtEntities` 调 `level.getEntities(source, area)`：用空间索引借读
    // 范围内命中的行，跳过来源实体自身，不扫整张表、不克隆实体。
    // 注：官方真实 `EntitySectionStorage` 按所在段顺序，`MobOracle` 的 `TrackedEntities`
    // 按加入顺序（等价 uid 升序，且 `wither_skeleton_creeper_skull` 依赖它），此处保持
    // uid 升序。
    //
    // `ServerExplosion.hurtEntities` calls `level.getEntities(source, area)`: borrow
    // matching rows through the spatial index, skipping the source entity itself,
    // without scanning the table or cloning rows. Keeps ascending uid order to match
    // `MobOracle`'s `TrackedEntities` (vanilla `EntitySectionStorage` uses section order).
    let mut candidates = Vec::new();
    world
        .level()
        .entities_table()
        .for_each_row_in(area, None, &mut |row| {
            let uid = row.public.uid;
            if Some(uid) == source_uid || row.public.removed {
                return;
            }
            let kind = match &row.state.kind {
                super::KindState::Cushion(_)
                    if !blast.damages_entities
                        && blast.damage.kind == DamageKind::Explosion
                        && mob_griefing =>
                {
                    BlastTargetKind::WindBurstSeat
                }
                super::KindState::Mob(mob) => BlastTargetKind::Mob {
                    resistance: mob.attributes.value(
                        mc_bamboo_data::registries::attribute::EXPLOSION_KNOCKBACK_RESISTANCE,
                    ),
                    team: mob_team(&row.public.uuid, mob, world),
                },
                super::KindState::Decor(_) => BlastTargetKind::Decor,
                super::KindState::ShulkerBullet(_) => BlastTargetKind::ShulkerBullet {
                    team: world.entity_team(&row.public.uuid),
                },
                super::KindState::Boat(_) | super::KindState::Minecart(_) => {
                    BlastTargetKind::Vehicle {
                        team: world.entity_team(&row.public.uuid),
                    }
                }
                _ => return,
            };
            let dist =
                row.public.position.distance_to_sqr(blast.center).sqrt() / blast.double_radius;
            if dist > 1.0 {
                return;
            }
            candidates.push(BlastCandidate {
                uid,
                position: row.public.position,
                bounds: row.public.bounding_box(),
                eye_height: row.eye_height(),
                context: row.collision_context(),
                dist,
                kind,
            });
        });
    for candidate in candidates {
        let Some(knock) = blast_candidate(world, blast, candidate) else {
            continue;
        };
        world.with_entity_mut(candidate.uid, &mut |entity| {
            if entity.removed {
                return;
            }
            entity.delta = entity.delta.add(knock);
            // `Entity.push(Vec3)` 置 `needsSync`：速度要同步出去。
            // `Entity.push(Vec3)` sets `needsSync` so the velocity is sent.
            if let Some(mob) = entity.kind.mob_mut() {
                mob.hurt_marked = true;
            } else if let Some(decor) = entity.decor_mut() {
                decor.push_generation = decor.push_generation.wrapping_add(1);
            }
        });
    }
    let mut players = Vec::new();
    world
        .level()
        .for_each_player(&mut |player| players.push(*player));
    let mut hit_players = Vec::new();
    for player in players {
        let Some(knock) = blast_player(world, blast, source, &player) else {
            continue;
        };
        // 创造且飞行中的玩家照官方不进 `getHitPlayers`（伤害和 push 照给）。
        if !(player.creative && player.flying) {
            hit_players.push((player.uid, knock));
        }
    }
    blast_dragon_parts(world, blast, source_uid);
    hit_players
}

/// `Level.getEntities(source, box)` 排在最后的末影龙分体：碰到范围、离中心不超过两倍半径的
/// 分体各挨一次（`EnderDragonPart.hurtServer` → 龙按分体分派）。分体的推力落在分体自己
/// 身上，没有作用。
///
/// The dragon parts `Level.getEntities` lists last: each part in range takes
/// its own hit, dispatched by the dragon per part. Their push does nothing.
fn blast_dragon_parts(world: &mut World, blast: Blast, source_uid: Option<EntityUid>) {
    if !blast.damages_entities {
        return;
    }
    let mut parts = Vec::new();
    let table = world.level().entities_table();
    for id in table.uids_of_type(mc_bamboo_data::registries::entity_type::ENDER_DRAGON) {
        if Some(id) == source_uid {
            continue;
        }
        let Some(row) = table.row_of(id).and_then(|slot| table.row_at(slot)) else {
            continue;
        };
        if row.public.removed {
            continue;
        }
        let super::KindState::Mob(mob) = &row.state.kind else {
            continue;
        };
        let context = row.collision_context();
        for (index, bounds) in mob.dragon.part_boxes().into_iter().enumerate() {
            parts.push((
                id + 1 + index as i32,
                mob.dragon.parts[index].position,
                bounds,
                context,
            ));
        }
    }
    for (uid, position, bounds, context) in parts {
        if !bounds.intersects(blast.area) {
            continue;
        }
        let dist = position.distance_to_sqr(blast.center).sqrt() / blast.double_radius;
        if dist > 1.0 {
            continue;
        }
        let exposure = crate::entity::item::seen_percent_of(world, blast.center, bounds, context);
        // 分体没有队伍：`doTeamsAllowDamage` 看来源有没有队伍。
        if world.teams_allow_damage(blast.source_team, None) {
            world.hurt_mob(
                uid,
                blast.damage,
                blast_damage(dist, exposure, blast.double_radius),
            );
        }
    }
}

/// 一次爆炸里所有实体共用的判据。
#[derive(Debug, Clone, Copy)]
struct Blast {
    damage: DamageSource,
    center: Vec3,
    double_radius: f64,
    area: Aabb,
    damages_entities: bool,
    knockback_multiplier: f32,
    /// `ServerExplosion.source` 的队伍下标；`None` 表示没有来源实体或来源没队伍，
    /// 两种情况下 `doTeamsAllowDamage` 都为真。
    ///
    /// The team index of `ServerExplosion.source`; `None` means no source entity or
    /// a source with no team, and `doTeamsAllowDamage` is true in both cases.
    source_team: Option<u32>,
}

/// 爆炸来源实体的队伍（`Entity.getTeam()`），给 `doTeamsAllowDamage` 用。
/// 没有来源实体时返回 `None`，和官方「`source == null` 直接扣血」一致。
///
/// The team of the explosion source (`Entity.getTeam()`) for `doTeamsAllowDamage`.
/// `None` when there is no source entity, matching vanilla's `source == null` branch.
fn blast_source_team(world: &World, source: Option<&EntityPublic>) -> Option<u32> {
    source.and_then(|entity| public_team(entity, world))
}

/// 爆炸范围内命中的非玩家实体候选：在只读阶段从借用行抽出，不克隆整行。
///
/// A non-player blast candidate extracted from a borrowed row without cloning.
#[derive(Clone, Copy)]
struct BlastCandidate {
    uid: EntityUid,
    position: Vec3,
    bounds: Aabb,
    eye_height: f32,
    context: CollisionContext,
    dist: f64,
    kind: BlastTargetKind,
}

#[derive(Clone, Copy)]
enum BlastTargetKind {
    Mob { resistance: f64, team: Option<u32> },
    Decor,
    ShulkerBullet { team: Option<u32> },
    Vehicle { team: Option<u32> },
    WindBurstSeat,
}

/// 生物和装饰实体共用脚底距离、眼睛方向和方块曝光度。
///
/// Mobs and decor share the foot distance, eye direction and block exposure.
fn blast_candidate(world: &mut World, blast: Blast, candidate: BlastCandidate) -> Option<Vec3> {
    let exposure = crate::entity::item::seen_percent_of(
        world,
        blast.center,
        candidate.bounds,
        candidate.context,
    );
    let mut power =
        (1.0 - candidate.dist) * f64::from(exposure) * f64::from(blast.knockback_multiplier);
    match candidate.kind {
        BlastTargetKind::ShulkerBullet { team } => {
            if blast.damages_entities && world.teams_allow_damage(blast.source_team, team) {
                super::shulker_bullet::hurt(world, candidate.uid);
            }
        }
        BlastTargetKind::Vehicle { team } => {
            if blast.damages_entities && world.teams_allow_damage(blast.source_team, team) {
                world.hurt_vehicle(
                    candidate.uid,
                    &blast.damage,
                    blast_damage(candidate.dist, exposure, blast.double_radius),
                    None,
                );
            }
        }
        BlastTargetKind::Mob { resistance, team } => {
            power *= 1.0 - resistance;
            if blast.damages_entities && world.teams_allow_damage(blast.source_team, team) {
                world.hurt_mob(
                    candidate.uid,
                    blast.damage,
                    blast_damage(candidate.dist, exposure, blast.double_radius),
                );
            }
        }
        BlastTargetKind::Decor | BlastTargetKind::WindBurstSeat => {}
    }
    let direction = candidate
        .position
        .add(Vec3::new(0.0, f64::from(candidate.eye_height), 0.0))
        .subtract(blast.center)
        .normalize();
    let knock = direction.scale(power);
    if matches!(candidate.kind, BlastTargetKind::WindBurstSeat) {
        if knock.length_sqr() > 0.0 {
            super::cushion::break_and_drop(world, candidate.uid, false);
        }
        return None;
    }
    Some(knock)
}

fn blast_player(
    world: &mut World,
    blast: Blast,
    source: Option<&EntityPublic>,
    player: &PlayerView,
) -> Option<Vec3> {
    let (amount, knock) =
        player_blast(world, player, blast.center, blast.double_radius, blast.area)?;
    if blast.damages_entities && world.teams_allow_damage(blast.source_team, player.team) {
        world.hurt_player_from_mob(player.uid, blast.damage, amount, source);
    }
    Some(knock.scale(f64::from(blast.knockback_multiplier)))
}

/// 一名玩家在爆炸里受的伤害和击退向量。旁观者和死人不算（`EntitySelector.NO_SPECTATORS`）。
/// 击退向量就是 `getHitPlayers` 里那份，客户端按 `ClientboundExplodePacket` 推开玩家。
///
/// The damage and knockback one player takes. Spectators and the dead are skipped; the
/// knockback is the `getHitPlayers` entry the client applies from `ClientboundExplodePacket`.
fn player_blast(
    world: &World,
    player: &PlayerView,
    center: Vec3,
    double_radius: f64,
    area: Aabb,
) -> Option<(f32, Vec3)> {
    if player.spectator || !player.alive {
        return None;
    }
    let half = f64::from(0.6_f32) / 2.0;
    let height = f64::from(if player.sneaking { 1.5_f32 } else { 1.8_f32 });
    let feet = player.position;
    let bounds = Aabb::new(
        feet.x - half,
        feet.y,
        feet.z - half,
        feet.x + half,
        feet.y + height,
        feet.z + half,
    );
    if !bounds.intersects(area) {
        return None;
    }
    let dist = feet.distance_to_sqr(center).sqrt() / double_radius;
    if dist > 1.0 {
        return None;
    }
    let exposure =
        crate::entity::item::seen_percent_of(world, center, bounds, CollisionContext::Empty);
    // 爆炸击退抗性和生物一样，读 `EXPLOSION_KNOCKBACK_RESISTANCE`（爆炸保护、盔甲修饰符）。
    let resistance = player.explosion_knockback_resistance;
    let push = (1.0 - dist) * f64::from(exposure) * (1.0 - resistance);
    let knock = player
        .eye_position()
        .subtract(center)
        .normalize()
        .scale(push);
    Some((blast_damage(dist, exposure, double_radius), knock))
}

/// `ServerExplosion.addOrAppendStack`：先按 16 的上限并进已有的堆，剩下的另起一堆。
///
/// `ServerExplosion.addOrAppendStack`: merge into an existing stack with a cap of 16, then keep
/// whatever is left as a new stack.
fn collect_drop(stacks: &mut Vec<(BlockPos, ItemStack)>, pos: BlockPos, mut stack: ItemStack) {
    for (_, existing) in stacks.iter_mut() {
        crate::entity::merge_explosion(existing, &mut stack);
        if stack.is_empty() {
            return;
        }
    }
    stacks.push((pos, stack));
}

/// `FluidState.getExplosionResistance()`。数值来自生成的流体表。
///
/// `FluidState.getExplosionResistance()`, from the generated fluid table.
fn fluid_resistance(fluid: FluidState) -> f32 {
    fluid.explosion_resistance()
}

/// `BlockSetType.canOpenByWindCharge()`：门与活板门都生成在 `type.canOpenByWindCharge`，
/// 保留 `type.setType.canOpenByWindCharge` 兜底；字段不存在时按官方缺省（false）处理。
fn wind_charge_can_open(state: BlockState) -> bool {
    let block = state.block();
    for name in [
        "type.canOpenByWindCharge",
        "type.setType.canOpenByWindCharge",
    ] {
        if let Some(value) = crate::behaviour::common::try_bool(block, name) {
            return value;
        }
    }
    false
}

/// 爆炸破坏的方块表，官方的 `HashSet<BlockPos>`。
///
/// 遍历顺序是官方 `HashMap` 的桶顺序：桶数从 16 开始翻倍到装得下为止，按桶下标升序，
/// 同一个桶里按加入顺序。桶里的元素多到 8 个又会树化，那时顺序就不一样了；TNT 的半径
/// 只有 4，一组爆炸远到不了那一步。
#[derive(Debug, Default)]
struct PositionSet {
    positions: Vec<BlockPos>,
    seen: HashSet<BlockPos>,
}

impl PositionSet {
    /// `HashSet.add`。
    fn insert(&mut self, pos: BlockPos) {
        if self.seen.insert(pos) {
            self.positions.push(pos);
        }
    }

    /// `new ObjectArrayList(set)`：按哈希表的遍历顺序排好。
    fn into_java_order(self) -> Vec<BlockPos> {
        let capacity = table_capacity(self.positions.len());
        let mut buckets = vec![Vec::new(); capacity];
        for pos in self.positions {
            buckets[block_pos_bucket(pos, capacity)].push(pos);
        }
        buckets.into_iter().flatten().collect()
    }
}

/// `HashMap` 装下这么多个元素后的桶数。
fn table_capacity(len: usize) -> usize {
    let mut capacity = 16;
    while len > capacity / 4 * 3 {
        capacity *= 2;
    }
    capacity
}

/// `BlockPos` 落在哪个桶里：`Vec3i.hashCode()`，再按 `HashMap.hash` 和桶数取下标。
fn block_pos_bucket(pos: BlockPos, capacity: usize) -> usize {
    let hash = pos
        .y
        .wrapping_add(pos.z.wrapping_mul(31))
        .wrapping_mul(31)
        .wrapping_add(pos.x);
    let spread = hash ^ ((hash as u32) >> 16) as i32;
    (spread as u32 & (capacity as u32 - 1)) as usize
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{BlockTicks, testing::TestLevel};

    /// 站在 `(2, 64, 0)` 的生存玩家视图，可改击退抗性和飞行状态。
    fn player(uid: i32, resistance: f64, creative: bool, flying: bool) -> PlayerView {
        let mut view = crate::entity::mob::throttle::test_player(uid, Vec3::new(2.0, 64.0, 0.0));
        view.explosion_knockback_resistance = resistance;
        view.creative = creative;
        view.flying = flying;
        view
    }

    /// 爆炸击退按 `1 - EXPLOSION_KNOCKBACK_RESISTANCE` 缩放：抗性 0.5 的玩家
    /// 击退只有抗性 0 的一半。两个玩家站在同一格，曝光度和方向完全一致。
    #[test]
    fn blast_knockback_scales_with_explosion_resistance() {
        let mut level = TestLevel::new();
        level.players.push(player(0, 0.0, false, false));
        level.players.push(player(1, 0.5, false, false));
        let mut ticks = BlockTicks::new();
        let mut world = World::new(&mut level, &mut ticks);
        let damage = DamageSource::environment(DamageKind::Explosion);
        let hit =
            hurt_living_by_explosion(&mut world, None, damage, Vec3::new(0.0, 64.0, 0.0), 4.0);
        let knock = |uid: i32| {
            hit.iter()
                .find(|(u, _)| *u == uid)
                .map(|(_, k)| k.length())
                .expect("the player is knocked back")
        };
        let full = knock(0);
        let half = knock(1);
        assert!(full > 0.0);
        assert!(
            (half - full * 0.5).abs() < 1.0e-6,
            "half resistance halves the knockback: {half} vs {full}"
        );
    }

    /// 创造且飞行中的玩家照官方不进 `getHitPlayers`，但同格子的普通玩家照常进。
    #[test]
    fn creative_flying_player_is_left_out_of_hit_players() {
        let mut level = TestLevel::new();
        level.players.push(player(0, 0.0, false, false));
        level.players.push(player(1, 0.0, true, true));
        let mut ticks = BlockTicks::new();
        let mut world = World::new(&mut level, &mut ticks);
        let damage = DamageSource::environment(DamageKind::Explosion);
        let hit =
            hurt_living_by_explosion(&mut world, None, damage, Vec3::new(0.0, 64.0, 0.0), 4.0);
        assert_eq!(hit.len(), 1);
        assert_eq!(
            hit[0].0, 0,
            "the creative flying player is left out of getHitPlayers"
        );
    }
}

#[cfg(test)]
mod tnt_tests {
    use super::*;
    use crate::{
        BlockTicks,
        entity::{Entity, mob::MobType},
        testing::TestLevel,
    };

    /// `tnt_blast_source`：有 owner 是 `player_explosion`（`direct` 指 TNT、`attacker` 指 owner），
    /// 没有 owner 是 `explosion`（只有 `direct`）。
    #[test]
    fn tnt_blast_source_sets_direct_and_owner() {
        let tnt = EntityPublic {
            passengers: Default::default(),
            uuid: [0; 16],
            uid: 7,
            kind: KindPublic::Tnt { fuse: 0 },
            position: Vec3::default(),
            known_speed: Default::default(),
            delta: Vec3::default(),
            on_ground: false,
            yaw: 0.0,
            removed: false,
            precise: false,
            sync_position: false,
            vehicle: None,
        };
        let plain = tnt_blast_source(&tnt, None);
        assert_eq!(plain.kind, DamageKind::Explosion);
        assert_eq!(plain.direct, Some(7));
        assert_eq!(plain.attacker, None);
        let owned = tnt_blast_source(&tnt, Some(3));
        assert_eq!(owned.kind, DamageKind::PlayerExplosion);
        assert_eq!(owned.direct, Some(7));
        assert_eq!(owned.attacker, Some(3));
        assert!(owned.attacker_is_player);
    }

    /// TNT 也伤生物：爆炸范围内的牛掉血，并被推开（速度变了）。
    #[test]
    fn tnt_hurts_a_nearby_mob() {
        let mut level = TestLevel::new();
        let mut ticks = BlockTicks::new();
        let mut world = World::new(&mut level, &mut ticks);
        let id = world.spawn_entity(Entity::by_mob_type(MobType::Cow, Vec3::new(2.0, 64.0, 0.0)));
        let before = world.entity(id).expect("the cow is in the world");
        let before_health = before.kind.mob().expect("a cow is a mob").health;
        world.explode_tnt(
            Vec3::new(0.0, 64.0, 0.0),
            4.0,
            Box::new(EntityPublic {
                passengers: Default::default(),
                uuid: [0; 16],
                uid: 0,
                kind: KindPublic::Tnt { fuse: 0 },
                position: Vec3::new(0.0, 64.0, 0.0),
                known_speed: Default::default(),
                delta: Vec3::default(),
                on_ground: false,
                yaw: 0.0,
                removed: false,
                precise: false,
                sync_position: false,
                vehicle: None,
            }),
            None,
        );
        let after = world.entity(id).expect("the cow survives");
        let after_mob = after.kind.mob().expect("a cow is a mob");
        assert!(
            after_mob.health < before_health,
            "the TNT blast should hurt the cow: {before_health} -> {}",
            after_mob.health
        );
        assert_ne!(
            after.delta, before.delta,
            "the blast should knock the cow back"
        );
    }

    /// 爆炸中心的一颗 TNT，作为 `ServerExplosion.source` 传给 `hurtEntities`。
    ///
    /// A TNT at the blast centre, used as `ServerExplosion.source` in `hurtEntities`.
    fn tnt_source() -> EntityPublic {
        EntityPublic {
            passengers: Default::default(),
            uuid: [0; 16],
            uid: 99,
            kind: KindPublic::Tnt { fuse: 0 },
            position: Vec3::new(0.0, 64.0, 0.0),
            known_speed: Default::default(),
            delta: Vec3::default(),
            on_ground: false,
            yaw: 0.0,
            removed: false,
            precise: false,
            sync_position: false,
            vehicle: None,
        }
    }

    /// `ServerExplosion.hurtEntities`：`source.doTeamsAllowDamage(entity)` 为假时
    /// 伤害被拦掉，但曝光和击退照算（官方把伤害单独放进那道门禁里）。
    ///
    /// `ServerExplosion.hurtEntities`: when `source.doTeamsAllowDamage(entity)` is
    /// false the damage is blocked, but exposure and knockback are still computed
    /// (vanilla puts only the damage behind that gate).
    #[test]
    fn same_team_explosion_spares_damage_but_keeps_knockback() {
        let mut level = TestLevel::new();
        level.teams_allow_damage = Some(false);
        let mut ticks = BlockTicks::new();
        let mut world = World::new(&mut level, &mut ticks);
        let id = world.spawn_entity(Entity::by_mob_type(MobType::Cow, Vec3::new(2.0, 64.0, 0.0)));
        let before = world.entity(id).expect("the cow is in the world");
        let before_health = before.kind.mob().expect("a cow is a mob").health;
        let source = tnt_source();
        let damage = DamageSource::environment(DamageKind::Explosion);
        hurt_living_by_explosion(
            &mut world,
            Some(&source),
            damage,
            Vec3::new(0.0, 64.0, 0.0),
            4.0,
        );
        let after = world.entity(id).expect("the cow survives");
        assert_eq!(
            after.kind.mob().unwrap().health,
            before_health,
            "same-team damage is blocked"
        );
        assert_ne!(after.delta, before.delta, "knockback still applies");
    }

    /// 门禁放行时（不同队或允许友军伤害）爆炸照常扣血。
    ///
    /// When the gate passes (different team, or friendly fire allowed) the blast
    /// still deals damage.
    #[test]
    fn explosion_damage_lands_when_teams_allow_it() {
        let mut level = TestLevel::new();
        level.teams_allow_damage = Some(true);
        let mut ticks = BlockTicks::new();
        let mut world = World::new(&mut level, &mut ticks);
        let id = world.spawn_entity(Entity::by_mob_type(MobType::Cow, Vec3::new(2.0, 64.0, 0.0)));
        let before = world.entity(id).expect("the cow is in the world");
        let before_health = before.kind.mob().expect("a cow is a mob").health;
        let source = tnt_source();
        let damage = DamageSource::environment(DamageKind::Explosion);
        hurt_living_by_explosion(
            &mut world,
            Some(&source),
            damage,
            Vec3::new(0.0, 64.0, 0.0),
            4.0,
        );
        let after = world.entity(id).expect("the cow survives");
        assert!(
            after.kind.mob().unwrap().health < before_health,
            "damage lands when teams allow it"
        );
    }
}

#[cfg(test)]
mod sulfur_cube_tests {
    use super::*;
    use crate::{
        BlockTicks,
        entity::{Entity, mob::MobType},
        state::BlockState,
        testing::TestLevel,
    };

    fn cube_source(center: Vec3) -> EntityPublic {
        Entity::by_mob_type(MobType::SulfurCube, center)
            .split()
            .public
    }

    fn blast(level: &mut TestLevel, sulfur: bool) -> Vec<Effect> {
        for dx in -1..=1 {
            for dz in -1..=1 {
                level.set(BlockPos::new(dx, 63, dz), BlockState(blocks::DIRT));
            }
        }
        let center = Vec3::new(0.5, 64.0, 0.5);
        let source = cube_source(center);
        let mut ticks = BlockTicks::new();
        let mut world = World::new(level, &mut ticks);
        if sulfur {
            world.explode_sulfur_cube(&source, center, 3.0, false);
        } else {
            world.explode_mob(&source, center, 3.0, None);
        }
        world.into_effects()
    }

    fn branches(level: &TestLevel) -> (usize, usize) {
        let count = |name: &str| {
            level
                .drop_order
                .iter()
                .filter(|(kind, _)| *kind == name)
                .count()
        };
        (count("explosion"), count("explosion_decayed"))
    }

    /// 硫磺方块怪是 `mobGriefing ? TNT : NONE`：缺省规则下 `tntExplosionDropDecay` 关着，
    /// 掉落不衰减；同一处苦力怕式的 `MOB` 爆炸看 `mobExplosionDropDecay`（缺省开），会衰减。
    #[test]
    fn sulfur_cube_drops_follow_the_tnt_decay_rule() {
        let mut level = TestLevel::new();
        assert!(!level.rules.tnt_explosion_drop_decay);
        assert!(level.rules.mob_explosion_drop_decay);
        blast(&mut level, true);
        let (plain, decayed) = branches(&level);
        assert!(plain > 0, "the cube breaks blocks");
        assert_eq!(decayed, 0, "no decay under the default TNT rule");

        let mut level = TestLevel::new();
        blast(&mut level, false);
        let (plain, decayed) = branches(&level);
        assert_eq!(plain, 0);
        assert!(decayed > 0, "a MOB blast decays under the default rule");

        let mut level = TestLevel::new();
        level.rules.tnt_explosion_drop_decay = true;
        blast(&mut level, true);
        assert_eq!(branches(&level).0, 0, "the TNT rule turns decay on");
    }

    /// `mobGriefing` 关着时是 `NONE`：方块不动，`isSmall` 为真，粒子和音效是缺省那套。
    #[test]
    fn sulfur_cube_keeps_blocks_without_mob_griefing() {
        let mut level = TestLevel::new();
        level.rules.mob_griefing = false;
        let effects = blast(&mut level, true);
        assert_eq!(branches(&level), (0, 0));
        assert_eq!(level.get(BlockPos::new(0, 63, 0)), BlockState(blocks::DIRT));
        let packet = effects.iter().find_map(|effect| match effect {
            Effect::Explode {
                is_small, style, ..
            } => Some((*is_small, *style)),
            _ => None,
        });
        assert_eq!(packet, Some((true, ExplosionStyle::Default)));
    }
}

#[cfg(test)]
mod wind_charge_tests {
    use super::*;
    use crate::{
        BlockTicks,
        entity::{Entity, EntityKind},
        testing::TestLevel,
    };
    use mc_bamboo_data::blocks;

    #[test]
    fn nonzero_blast_push_breaks_even_an_invulnerable_cushion() {
        let mut level = TestLevel::new();
        let mut ticks = BlockTicks::new();
        let mut world = World::new(&mut level, &mut ticks);
        let center = Vec3::new(0.0, 64.0, 0.0);
        for wind_burst in [false, true] {
            let mut seat = Entity::cushion(Vec3::new(2.0, 64.0, 0.0), 14);
            let EntityKind::Cushion(c) = &mut seat.kind else {
                unreachable!()
            };
            c.base.invulnerable = true;
            let uid = world.spawn_entity(seat);
            if wind_burst {
                world.explode_wind_burst(center, 1.0, 1.5);
                assert!(world.entity(uid).is_some());
                world.explode_wind_burst(center, 1.5, 1.5);
            } else {
                crate::entity::hanging::hurt_hanging_by_explosion(
                    &mut world, center, 1.0, false, false,
                );
                assert!(world.entity(uid).is_some());
                crate::entity::hanging::hurt_hanging_by_explosion(
                    &mut world, center, 1.5, false, false,
                );
            }
            assert!(world.entity(uid).is_none());
        }
    }

    #[test]
    fn explosion_pushes_idle_displays_interactions_and_markers_without_moving_them() {
        use mc_bamboo_data::registries::entity_type as types;
        let mut level = TestLevel::new();
        let mut ticks = BlockTicks::new();
        let mut world = World::new(&mut level, &mut ticks);
        let position = Vec3::new(2.0, 64.0, 0.0);
        for kind in [
            types::TEXT_DISPLAY,
            types::BLOCK_DISPLAY,
            types::ITEM_DISPLAY,
            types::INTERACTION,
            types::MARKER,
        ] {
            let entity = Entity::decor(kind, position).unwrap();
            let center = Vec3::new(0.0, position.y + f64::from(entity.eye_height()), 0.0);
            let power = 1.0 - position.distance_to_sqr(center).sqrt() / 4.0;
            let id = world.spawn_entity(entity);
            world.explode_wind_burst(center, 2.0, 1.5);
            world.tick_entities();
            let after = world.entity(id).unwrap();
            assert_eq!(after.position, position);
            assert_eq!(after.delta, Vec3::new(power * 1.5, 0.0, 0.0));
        }
    }

    /// TRIGGER 爆炸不伤生物、不破坏方块，但把生物推开；方块仍在世界里。
    #[test]
    fn wind_charge_only_knocks_back_and_keeps_blocks() {
        let mut level = TestLevel::new();
        let pos = BlockPos::new(0, 63, 0);
        level.set(pos, BlockState(blocks::STONE));
        let mut ticks = BlockTicks::new();
        let mut world = World::new(&mut level, &mut ticks);
        let cow = world.spawn_entity(Entity::by_mob_type(
            crate::entity::mob::MobType::Cow,
            Vec3::new(1.0, 64.0, 0.5),
        ));
        let before = world.entity(cow).expect("cow").kind.mob().unwrap().health;
        world.explode_wind_charge(
            Vec3::new(1.5, 64.5, 0.5),
            1.2,
            1.22,
            0,
            mc_bamboo_data::registries::entity_type::WIND_CHARGE,
            true,
            ExplosionStyle::WindCharge,
            true,
        );
        let after = world.entity(cow).expect("cow still there");
        assert_eq!(
            after.kind.mob().unwrap().health,
            before,
            "TRIGGER explosions deal no damage"
        );
        assert_ne!(after.delta, Vec3::default(), "the cow is pushed");
        assert_eq!(world.block_state(pos), BlockState(blocks::STONE));
    }

    /// `Level.getEntities(source, aabb)` 跳过爆炸来源实体自身（既不扣血也不击退）。
    #[test]
    fn explosion_skips_its_own_source_entity() {
        let mut level = TestLevel::new();
        let mut ticks = BlockTicks::new();
        let mut world = World::new(&mut level, &mut ticks);
        let source_uid = world.spawn_entity(Entity::by_mob_type(
            crate::entity::mob::MobType::Cow,
            Vec3::new(0.5, 64.0, 0.5),
        ));
        let bystander = world.spawn_entity(Entity::by_mob_type(
            crate::entity::mob::MobType::Cow,
            Vec3::new(2.5, 64.0, 0.5),
        ));
        let source = world.entity(source_uid).unwrap().split().public;
        let damage = blast_source(&source);
        hurt_living_by_explosion(
            &mut world,
            Some(&source),
            damage,
            Vec3::new(0.5, 64.0, 0.5),
            4.0,
        );
        let after_source = world.entity(source_uid).unwrap();
        assert_eq!(after_source.kind.mob().unwrap().health, 10.0);
        assert_eq!(after_source.delta, Vec3::default());
        let after_other = world.entity(bystander).unwrap();
        assert!(after_other.kind.mob().unwrap().health < 10.0);
        assert_ne!(after_other.delta, Vec3::default());
    }

    /// 爆炸只命中范围内的实体，并保持 uid 升序处理（不漏跨段目标、不伤范围外实体）。
    #[test]
    fn explosion_hits_only_in_range_entities_in_uid_order() {
        let mut level = TestLevel::new();
        let mut ticks = BlockTicks::new();
        let mut world = World::new(&mut level, &mut ticks);
        // 第一个 uid 在段 x=1 (x=17.5)，第二个 uid 在段 x=0 (x=14.5)，第三个在范围外 (x=40.5)。
        let in_sec_1 = world.spawn_entity(Entity::cushion(Vec3::new(17.5, 64.0, 0.5), 0));
        let in_sec_0 = world.spawn_entity(Entity::cushion(Vec3::new(14.5, 64.0, 0.5), 14));
        let far = world.spawn_entity(Entity::cushion(Vec3::new(40.5, 64.0, 0.5), 1));
        assert!(in_sec_1 < in_sec_0);
        world.explode_wind_burst(Vec3::new(16.0, 64.0, 0.5), 4.0, 1.5);
        assert!(world.entity(far).is_some(), "范围外的坐垫不应受影响");
        let drops: Vec<f64> = world
            .level()
            .entities_table()
            .uids_of_type(mc_bamboo_data::registries::entity_type::ITEM)
            .filter_map(|uid| world.level().entities_table().public_at(uid))
            .map(|public| public.position.x)
            .collect();
        assert_eq!(drops.len(), 2);
        assert!(
            (drops[0] - 17.5).abs() < 1.0 && (drops[1] - 14.5).abs() < 1.0,
            "应按 uid 升序依次掉物，实际顺序 {drops:?}"
        );
    }

    /// 爆炸包的样式和 `isSmall`：`TRIGGER_BLOCK` 算与方块交互，所以只看半径；
    /// 玩家风弹（1.2）是小阵风粒子，旋风人风弹（3.0）是大阵风粒子。
    #[test]
    fn wind_charge_packets_carry_their_style_and_size() {
        let mut level = TestLevel::new();
        let mut ticks = BlockTicks::new();
        let mut world = World::new(&mut level, &mut ticks);
        world.explode_wind_charge(
            Vec3::new(0.5, 64.5, 0.5),
            1.2,
            1.22,
            0,
            mc_bamboo_data::registries::entity_type::WIND_CHARGE,
            true,
            ExplosionStyle::WindCharge,
            true,
        );
        world.explode_wind_charge(
            Vec3::new(0.5, 64.5, 0.5),
            3.0,
            1.0,
            0,
            mc_bamboo_data::registries::entity_type::BREEZE_WIND_CHARGE,
            true,
            ExplosionStyle::BreezeWindCharge,
            false,
        );
        let blasts: Vec<_> = world
            .into_effects()
            .into_iter()
            .filter_map(|effect| match effect {
                Effect::Explode {
                    is_small,
                    play_sound,
                    style,
                    ..
                } => Some((is_small, play_sound, style)),
                _ => None,
            })
            .collect();
        assert_eq!(
            blasts,
            vec![
                (true, true, ExplosionStyle::WindCharge),
                (false, false, ExplosionStyle::BreezeWindCharge),
            ]
        );
    }

    /// `TRIGGER_BLOCK` 触发全部覆写 `onExplosionHit` 的方块：蜡烛 / 蜡烛蛋糕熄灭、钟排方块事件与鸣响、
    /// 按钮按下并排计划刻且通知支撑背后、门（含氧化铜门）只改下半并同步上半、栅栏门翻转且发带旧状态的
    /// 游戏事件、拉杆翻转并通知支撑背后、含水活板门翻转并排水流体刻；铁门 / 铁活板门和已充能的不动；
    /// `can_trigger_blocks = false` 时都不触发。
    ///
    /// `TRIGGER_BLOCK` triggers every block overriding `onExplosionHit`: candles and candle cakes
    /// extinguish, bells queue block event + ring, buttons press with tick + support neighbour
    /// updates, lower doors toggle and update their upper half, fence gates toggle with old-state
    /// game event, levers pull with support neighbour updates, waterlogged trapdoors toggle and
    /// schedule a water fluid tick; iron/powered doors and trapdoors stay put; nothing triggers
    /// when `can_trigger_blocks` is false.
    #[test]
    fn trigger_wind_charge_blocks_matches_all_overrides() {
        use crate::{
            game_event::GameEvent,
            level::LevelTables as _,
            state::{
                ATTACH_FACE, AttachFace, BELL_ATTACHMENT, BellAttachType, DOUBLE_BLOCK_HALF,
                DoubleBlockHalf, HORIZONTAL_FACING, LIT, OPEN, POWERED, WATERLOGGED,
            },
        };
        use mc_bamboo_core::Direction;

        let setup = |level: &mut TestLevel| {
            for x in -2..=2 {
                for z in -2..=2 {
                    level.set(BlockPos::new(x, 63, z), BlockState(blocks::STONE));
                }
            }
            level.set(BlockPos::new(1, 62, 1), BlockState(blocks::REDSTONE_LAMP));
            level.set(BlockPos::new(1, 62, -1), BlockState(blocks::REDSTONE_LAMP));
            level.set(
                BlockPos::new(1, 64, 0),
                BlockState(blocks::CANDLE).with(LIT, true),
            );
            level.set(
                BlockPos::new(-1, 64, 0),
                BlockState(blocks::CANDLE_CAKE).with(LIT, true),
            );
            level.set(
                BlockPos::new(0, 64, -1),
                BlockState(blocks::BELL)
                    .with(HORIZONTAL_FACING, Direction::East)
                    .with(BELL_ATTACHMENT, BellAttachType::Floor),
            );
            level.set(
                BlockPos::new(1, 64, 1),
                BlockState(blocks::OAK_BUTTON)
                    .with(ATTACH_FACE, AttachFace::Floor)
                    .with(HORIZONTAL_FACING, Direction::North),
            );
            level.set(
                BlockPos::new(1, 64, -1),
                BlockState(blocks::LEVER)
                    .with(ATTACH_FACE, AttachFace::Floor)
                    .with(HORIZONTAL_FACING, Direction::North),
            );
            level.set(
                BlockPos::new(-1, 64, -1),
                BlockState(blocks::OAK_FENCE_GATE).with(HORIZONTAL_FACING, Direction::North),
            );
            level.set(
                BlockPos::new(0, 65, 0),
                BlockState(blocks::OAK_TRAPDOOR)
                    .with(HORIZONTAL_FACING, Direction::North)
                    .with(WATERLOGGED, true),
            );
            let door =
                BlockState(blocks::EXPOSED_COPPER_DOOR).with(HORIZONTAL_FACING, Direction::North);
            level.set(
                BlockPos::new(0, 64, 1),
                door.with(DOUBLE_BLOCK_HALF, DoubleBlockHalf::Lower),
            );
            level.set(
                BlockPos::new(0, 65, 1),
                door.with(DOUBLE_BLOCK_HALF, DoubleBlockHalf::Upper),
            );
            let iron = BlockState(blocks::IRON_DOOR).with(HORIZONTAL_FACING, Direction::North);
            level.set(
                BlockPos::new(-1, 64, 1),
                iron.with(DOUBLE_BLOCK_HALF, DoubleBlockHalf::Lower),
            );
            level.set(
                BlockPos::new(-1, 65, 1),
                iron.with(DOUBLE_BLOCK_HALF, DoubleBlockHalf::Upper),
            );
        };

        // `can_trigger_blocks = true`：全触发，且发出 `Explode` 与各方块事件。
        let mut level = TestLevel::new();
        setup(&mut level);
        level.game_event_listeners_mut().unwrap().observed = Some(Vec::new());
        let mut ticks = BlockTicks::new();
        {
            let mut world = World::new(&mut level, &mut ticks);
            world.explode_wind_charge(
                Vec3::new(0.5, 64.5, 0.5),
                1.2,
                1.22,
                10,
                mc_bamboo_data::registries::entity_type::WIND_CHARGE,
                true,
                ExplosionStyle::WindCharge,
                true,
            );
        }
        assert!(!level.get(BlockPos::new(1, 64, 0)).get(LIT));
        assert!(!level.get(BlockPos::new(-1, 64, 0)).get(LIT));
        assert!(level.get(BlockPos::new(1, 64, 1)).get(POWERED));
        assert!(level.get(BlockPos::new(1, 62, 1)).get(LIT));
        assert!(level.get(BlockPos::new(1, 64, -1)).get(POWERED));
        assert!(level.get(BlockPos::new(1, 62, -1)).get(LIT));
        assert!(level.get(BlockPos::new(-1, 64, -1)).get(OPEN));
        assert!(level.get(BlockPos::new(0, 65, 0)).get(OPEN));
        assert!(level.get(BlockPos::new(0, 64, 1)).get(OPEN));
        assert!(level.get(BlockPos::new(0, 65, 1)).get(OPEN));
        assert!(!level.get(BlockPos::new(-1, 64, 1)).get(OPEN));
        assert!(ticks.has_scheduled_tick(
            BlockPos::new(1, 64, 1),
            BlockState(blocks::OAK_BUTTON).block_id(),
        ));
        assert!(ticks.has_scheduled_fluid(
            BlockPos::new(0, 65, 0),
            mc_bamboo_data::registries::fluid::WATER,
        ));
        let event = level
            .block_events_table_mut()
            .pop()
            .expect("bell block event");
        assert_eq!(event.pos, BlockPos::new(0, 64, -1));
        assert_eq!((event.param_a, event.param_b), (1, Direction::East.id()));
        let observed = level
            .game_event_listeners_mut()
            .unwrap()
            .observed
            .take()
            .unwrap();
        assert_eq!(observed[0].0, GameEvent::Explode);
        assert_eq!(observed[0].2.source_entity, Some(10));

        // `can_trigger_blocks = false`（旋风人风弹且 `mob_griefing` 关）：全部不触发，仅发 `Explode`。
        let mut level = TestLevel::new();
        setup(&mut level);
        level.game_event_listeners_mut().unwrap().observed = Some(Vec::new());
        let mut ticks = BlockTicks::new();
        {
            let mut world = World::new(&mut level, &mut ticks);
            world.explode_wind_charge(
                Vec3::new(0.5, 64.5, 0.5),
                1.2,
                1.0,
                10,
                mc_bamboo_data::registries::entity_type::BREEZE_WIND_CHARGE,
                false,
                ExplosionStyle::BreezeWindCharge,
                true,
            );
        }
        assert!(level.get(BlockPos::new(1, 64, 0)).get(LIT));
        assert!(level.get(BlockPos::new(-1, 64, 0)).get(LIT));
        assert!(!level.get(BlockPos::new(1, 64, 1)).get(POWERED));
        assert!(!level.get(BlockPos::new(1, 64, -1)).get(POWERED));
        assert!(!level.get(BlockPos::new(-1, 64, -1)).get(OPEN));
        assert!(!level.get(BlockPos::new(0, 65, 0)).get(OPEN));
        assert!(!level.get(BlockPos::new(0, 64, 1)).get(OPEN));
        assert!(level.block_events_table_mut().pop().is_none());
        let observed = level
            .game_event_listeners_mut()
            .unwrap()
            .observed
            .take()
            .unwrap();
        assert_eq!(observed.len(), 1);
        assert_eq!(observed[0].0, GameEvent::Explode);
    }

    /// 重锤风爆 `explode_wind_burst` 同样是 `TRIGGER_BLOCK`（无源实体）：发无源 `Explode` 并触发方块。
    ///
    /// Mace `explode_wind_burst` is also `TRIGGER_BLOCK` with no source entity: emits sourceless
    /// `Explode` and triggers blocks.
    #[test]
    fn wind_burst_triggers_blocks_with_sourceless_explode_event() {
        use crate::{game_event::GameEvent, level::LevelTables as _, state::LIT};

        let mut level = TestLevel::new();
        level.set(BlockPos::new(1, 63, 0), BlockState(blocks::STONE));
        level.set(
            BlockPos::new(1, 64, 0),
            BlockState(blocks::CANDLE).with(LIT, true),
        );
        level.game_event_listeners_mut().unwrap().observed = Some(Vec::new());
        let mut ticks = BlockTicks::new();
        {
            let mut world = World::new(&mut level, &mut ticks);
            world.explode_wind_burst(Vec3::new(0.5, 64.5, 0.5), 3.5, 1.2);
        }
        assert!(!level.get(BlockPos::new(1, 64, 0)).get(LIT));
        let observed = level
            .game_event_listeners_mut()
            .unwrap()
            .observed
            .take()
            .unwrap();
        assert_eq!(observed[0].0, GameEvent::Explode);
        assert_eq!(observed[0].2.source_entity, None);
        assert!(
            observed
                .iter()
                .any(|(ev, _, _)| *ev == GameEvent::BlockChange)
        );
    }
}
