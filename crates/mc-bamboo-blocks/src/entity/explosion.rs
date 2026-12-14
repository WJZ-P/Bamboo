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
        store::home_section_key,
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
        self.explode_tnt_inner(center, radius, source, owner, false, false);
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
        self.explode_tnt_inner(center, radius, source, owner, true, false);
    }

    pub(super) fn explode_tnt_inner(
        &mut self,
        center: Vec3,
        radius: f32,
        source: Box<EntityPublic>,
        owner: Option<EntityUid>,
        preserve_rails: bool,
        used_portal: bool,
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
        let mut broken = self.calculate_exploded_positions(center, radius, None, None, used_portal);
        if preserve_rails {
            broken.retain(|pos| {
                let here = self.block_state(*pos);
                let above = self.block_state(pos.above());
                !here.is_tagged(mc_bamboo_data::tags::block_tags::RAILS)
                    && !above.is_tagged(mc_bamboo_data::tags::block_tags::RAILS)
            });
        }
        let block_count = broken.len() as i32;
        let source_in_water = self
            .block_state(BlockPos::containing(source.position))
            .fluid()
            .is_water();
        let mut damage = tnt_blast_source(&source, owner);
        damage.position = Some(center);
        // `Explosion.getIndirectSourceEntity`：`PrimedTnt` 返回 `getOwner()`，`MinecartTNT` 恒空。
        // `Explosion.getIndirectSourceEntity` returns `getOwner()` for `PrimedTnt` and `null`
        // for `MinecartTNT`.
        let indirect_owner = (!preserve_rails).then_some(owner).flatten();
        // `hurtEntities` 在打乱方块之前，而且不取 `level.random`。TNT 的交互方式总是破坏方块，
        // 方块类实体（物品、依附实体、盔甲架）都挨炸。
        // 位 0：跳过 `hurtEntities`，实体不掉血不被推、玩家包里没有击退向量。
        //
        // `hurtEntities` runs before the block list is shuffled and does not draw
        // `level.random`. A TNT blast always destroys blocks, so block-like entities (items,
        // attached entities, armour stands) are hit. Bit 0 skips `hurtEntities` entirely.
        let hit_players = if brk & 1 != 0 {
            Vec::new()
        } else {
            hurt_entities(
                self,
                &EntityBlast {
                    source: Some(&source),
                    source_uid: Some(source.uid),
                    source_in_water,
                    indirect: indirect_owner,
                    ..EntityBlast::sourceless(center, radius, damage, true)
                },
            )
        };
        // `ServerLevel.explode` 的 `TNT` 分支：`tnt_explosion_drop_decay` 开着时按半径衰减掉落。
        //
        // The `TNT` branch of `ServerLevel.explode`: drops decay by radius when
        // `tnt_explosion_drop_decay` is on.
        let decay = self
            .block_game_rules()
            .tnt_explosion_drop_decay
            .then_some(radius);
        self.interact_with_blocks(
            &mut broken,
            (center, radius, Some(source.uid)),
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
        self.explode_wind_charge_from(
            center,
            radius,
            knockback,
            WindSource {
                uid: source,
                entity_type: source_type,
                indirect: None,
                in_water: false,
            },
            can_trigger_blocks,
            style,
            play_sound,
        );
    }

    /// [`Self::explode_wind_charge`]，带上 `Explosion.getIndirectSourceEntity()`（风弹的活体主人，
    /// 盘旋落地时是来源生物自己）和来源在不在水里。伤害来源照
    /// `DamageSources.explosion(source, indirect)` 记下主人：被推到的大火球和风弹改认它做主人，
    /// 来源是生物且 `mobGriefing` 关着时载具不理会。
    ///
    /// [`Self::explode_wind_charge`] with `Explosion.getIndirectSourceEntity()` (the charge's
    /// living owner, or the dying entity itself for Wind Charged) and whether the source is in
    /// water. The damage source records the owner as `DamageSources.explosion(source, indirect)`
    /// does: pushed large fireballs and wind charges take it as their owner, and vehicles ignore
    /// a mob's blast without `mobGriefing`.
    #[allow(clippy::too_many_arguments)]
    pub fn explode_wind_charge_from(
        &mut self,
        center: Vec3,
        radius: f32,
        knockback: f32,
        source: WindSource,
        can_trigger_blocks: bool,
        style: ExplosionStyle,
        play_sound: bool,
    ) {
        let WindSource {
            uid: source,
            entity_type: source_type,
            indirect,
            in_water,
        } = source;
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
        damage.attacker = indirect;
        damage.position = Some(center);
        // `shouldAffectBlocklikeEntities`：来源是风弹（玩家的或旋风人的）时恒假；别的来源
        // （盘旋落地的生物）是 `TRIGGER`，跟着 `mobGriefing`。
        // `shouldAffectBlocklikeEntities` is false for a wind charge source (player or breeze);
        // other sources (a Wind Charged entity) use `TRIGGER` and follow `mobGriefing`.
        let wind = source_type == mc_bamboo_data::registries::entity_type::WIND_CHARGE
            || source_type == mc_bamboo_data::registries::entity_type::BREEZE_WIND_CHARGE;
        let hit_players = hurt_entities(
            self,
            &EntityBlast {
                source_uid: Some(source),
                simple: Some((false, knockback)),
                source_in_water: in_water,
                indirect,
                ..EntityBlast::sourceless(
                    center,
                    radius,
                    damage,
                    affects_blocklike(self, false, wind),
                )
            },
        );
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
        // 没有来源实体的 `TRIGGER`：方块类实体跟着 `mobGriefing`。
        // A sourceless `TRIGGER` blast: block-like entities follow `mobGriefing`.
        let hit_players = hurt_entities(
            self,
            &EntityBlast {
                simple: Some((false, knockback_multiplier)),
                ..EntityBlast::sourceless(
                    center,
                    radius,
                    damage,
                    affects_blocklike(self, false, false),
                )
            },
        );
        self.random().shuffle(&mut broken);
        for pos in broken {
            self.trigger_wind_charge_block(pos, true);
        }
        (block_count, hit_players)
    }

    /// 应用玩家的附魔爆炸，返回命中格数、玩家击退和是否使用小粒子。
    /// Apply a player's enchantment explosion and return count, player pushes and particle size.
    pub fn explode_enchantment(
        &mut self,
        center: Vec3,
        effect: &crate::enchantment::attack::AttackerExplosion,
        player: &DamageSource,
    ) -> (i32, Vec<(EntityUid, Vec3)>, bool) {
        use mc_bamboo_data::enchantment::BlockInteraction;

        let radius = effect.radius;
        if effect.block_interaction == BlockInteraction::Trigger
            && !effect.attribute_to_user
            && !effect.create_fire
            && effect.damage.is_none()
            && matches!(effect.immune_blocks.as_deref(),
                Some(mc_bamboo_data::enchantment::HolderSet::Tag(tag))
                    if tag == mc_bamboo_data::tags::block_tags::BLOCKS_WIND_CHARGE_EXPLOSIONS.name)
        {
            let (count, players) =
                self.explode_wind_burst(center, radius, effect.knockback_multiplier);
            return (count, players, radius < 2.0);
        }
        let source = player.attacker.filter(|_| effect.attribute_to_user);
        self.game_event_with_entity(crate::game_event::GameEvent::Explode, center, source, None);
        let rules = self.block_game_rules();
        let interaction = effect.block_interaction;
        let interacts = match interaction {
            BlockInteraction::None => false,
            BlockInteraction::Mob => rules.mob_griefing,
            _ => true,
        };
        // NONE 的计算器拒绝所有格，仍为 16³ 立方体外壳的每条射线取一次随机数。
        // NONE rejects every cell, but each ray on the 16³ cube's surface still draws once.
        let mut broken = if interaction == BlockInteraction::None {
            for _ in 0..RAY_GRID.pow(3) - (RAY_GRID - 2).pow(3) {
                self.random().next_float();
            }
            Vec::new()
        } else if let Some(immune) = effect.immune_blocks.as_deref() {
            self.calculate_filtered_positions(center, radius, |state| {
                immune.contains("minecraft:block", state.block_id() as i32)
            })
        } else {
            self.calculate_exploded_positions(center, radius, None, None, false)
        };
        let mut damage = if let Some(uid) = source {
            let mut damage = DamageSource::player(
                uid,
                player.position.unwrap_or(center),
                player.creative_player,
            );
            damage.attacker_uuid = player.attacker_uuid;
            damage.attacker_may_build = player.attacker_may_build;
            damage.kind = DamageKind::PlayerExplosion;
            damage
        } else {
            let mut damage = DamageSource::environment(DamageKind::Explosion);
            if effect.damage.is_some() {
                damage.position = Some(center);
                damage.raw_position = Some(center);
            }
            damage
        };
        if let Some(kind) = effect.damage {
            damage.kind = kind;
        }
        let hit_players = hurt_entities(
            self,
            &EntityBlast {
                source_uid: source,
                indirect: source,
                simple: Some((effect.damage.is_some(), effect.knockback_multiplier)),
                ..EntityBlast::sourceless(
                    center,
                    radius,
                    damage,
                    affects_blocklike(self, interacts, false),
                )
            },
        );
        if interaction == BlockInteraction::Trigger {
            self.random().shuffle(&mut broken);
            for &pos in &broken {
                self.trigger_wind_charge_block(pos, true);
            }
        } else if interacts {
            let decay = match interaction {
                BlockInteraction::Block => rules.block_explosion_drop_decay,
                BlockInteraction::Mob => rules.mob_explosion_drop_decay,
                BlockInteraction::Tnt => rules.tnt_explosion_drop_decay,
                _ => false,
            };
            self.interact_with_blocks(
                &mut broken,
                (center, radius, source),
                decay.then_some(radius),
                source.map(|_| mc_bamboo_data::registries::entity_type::PLAYER),
                source,
                &damage,
            );
        }
        if effect.create_fire {
            self.create_fire(&broken, source);
        }
        (broken.len() as i32, hit_players, radius < 2.0 || !interacts)
    }

    fn calculate_wind_charge_positions(&mut self, center: Vec3, radius: f32) -> Vec<BlockPos> {
        self.calculate_filtered_positions(center, radius, |state| {
            state.is_tagged(mc_bamboo_data::tags::block_tags::BLOCKS_WIND_CHARGE_EXPLOSIONS)
        })
    }

    fn calculate_filtered_positions(
        &mut self,
        center: Vec3,
        radius: f32,
        immune: impl Fn(BlockState) -> bool,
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
                        // 给出免疫集合时，未命中的方块和流体没有抗性。
                        // An explicit immunity set removes resistance from all nonmembers.
                        if immune(state) {
                            let resistance = 3_600_000.0_f32;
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
        let mut broken =
            self.calculate_exploded_positions(center, radius, None, resistance_cap, false);
        let block_count = broken.len() as i32;
        let source_in_water = match &source.kind {
            KindPublic::Mob(mob) => mob.in_water,
            _ => self
                .block_state(BlockPos::containing(source.position))
                .fluid()
                .is_water(),
        };
        // `Explosion.getIndirectSourceEntity`：生物返回自己，投射物返回其活体主人
        // （`damage.attacker` 在火球 / 凋灵之首处已按活体过滤）。
        //
        // `Explosion.getIndirectSourceEntity`: a mob returns itself; a projectile returns
        // its living owner (`damage.attacker`, already filtered to living entities).
        let indirect_owner = match &source.kind {
            KindPublic::Mob(_) => Some(source.uid),
            _ => damage.attacker,
        };
        // `MOB`（硫磺方块怪是 `TNT` / `NONE`）：方块类实体跟着 `mobGriefing`。
        // `MOB` (the sulfur cube's `TNT` / `NONE`): block-like entities follow `mobGriefing`.
        let hit_players = hurt_entities(
            self,
            &EntityBlast {
                source: Some(source),
                source_uid: Some(source.uid),
                source_in_water,
                indirect: indirect_owner,
                ..EntityBlast::sourceless(center, radius, damage, rules.mob_griefing)
            },
        );
        let interacts = rules.mob_griefing;
        if interacts {
            let decays = if tnt_decay {
                rules.tnt_explosion_drop_decay
            } else {
                rules.mob_explosion_drop_decay
            };
            let decay = decays.then_some(radius);
            self.interact_with_blocks(
                &mut broken,
                (center, radius, Some(source.uid)),
                decay,
                Some(source.kind.entity_type()),
                indirect_owner,
                &damage,
            );
        }
        if fire {
            self.create_fire(&broken, Some(source.uid));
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
        let mut damage = DamageSource::environment(DamageKind::BadRespawnPoint);
        damage.position = Some(center);
        self.explode_sourceless_block(center, 5.0, true, water_resistance, damage);
    }

    /// `Level.explode(null, null, null, center, power, fire, BLOCK)`：没有来源实体、伤害类型
    /// `explosion` 的方块爆炸。官方玩法里没有直接这样调用的地方，插件测试夹具用它在指定
    /// 位置按给定强度引爆；流程和重生锚的爆炸相同。
    ///
    /// A sourceless `BLOCK` explosion with `explosion` damage, used by the plugin test
    /// fixture to blow up a spot at a chosen power; it follows the respawn anchor's flow.
    pub fn explode_block(&mut self, center: Vec3, power: f32, fire: bool) {
        let mut damage = DamageSource::environment(DamageKind::Explosion);
        damage.position = Some(center);
        self.explode_sourceless_block(center, power, fire, None, damage);
    }

    /// 没有来源实体的 `BLOCK` 爆炸。`ServerLevel.explode` 里强度小于 2 时是小爆炸。
    ///
    /// A sourceless `BLOCK` explosion; `ServerLevel.explode` marks power below 2 as small.
    fn explode_sourceless_block(
        &mut self,
        center: Vec3,
        power: f32,
        fire: bool,
        water_resistance: Option<(BlockPos, f32)>,
        damage: DamageSource,
    ) {
        let rules = self.block_game_rules();
        self.game_event_with_entity(crate::game_event::GameEvent::Explode, center, None, None);
        let mut broken =
            self.calculate_exploded_positions(center, power, water_resistance, None, false);
        let block_count = broken.len() as i32;
        let hit_players =
            hurt_entities(self, &EntityBlast::sourceless(center, power, damage, true));
        let decay = rules.block_explosion_drop_decay.then_some(power);
        self.interact_with_blocks(
            &mut broken,
            (center, power, None),
            decay,
            None,
            None,
            &damage,
        );
        if fire {
            self.create_fire(&broken, None);
        }
        self.push_effect(Effect::Explode {
            center,
            radius: power,
            block_count,
            hit_players,
            is_small: power < 2.0,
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
        let mut broken = self.calculate_exploded_positions(center, radius, None, None, false);
        let block_count = broken.len() as i32;
        damage.position = Some(center);
        let hit_players = hurt_entities(
            self,
            &EntityBlast {
                source: Some(source),
                source_uid: Some(source.uid),
                ..EntityBlast::sourceless(center, radius, damage, true)
            },
        );
        let decay = rules.block_explosion_drop_decay.then_some(radius);
        self.interact_with_blocks(
            &mut broken,
            (center, radius, Some(source.uid)),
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
        let mut broken = self.calculate_exploded_positions(center, RADIUS, None, None, false);
        let block_count = broken.len() as i32;
        let damage = DamageSource::environment(DamageKind::Explosion);
        let hit_players =
            hurt_entities(self, &EntityBlast::sourceless(center, RADIUS, damage, true));
        let decay = rules.block_explosion_drop_decay.then_some(RADIUS);
        self.interact_with_blocks(
            &mut broken,
            (center, RADIUS, None),
            decay,
            None,
            None,
            &damage,
        );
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
        let broken = self.calculate_exploded_positions(center, radius, None, None, false);
        let block_count = broken.len() as i32;
        // `explosion(crystal, null)`：`getEntity()` 为空。`NONE` 是 `KEEP`，方块类实体只在
        // `mobGriefing` 开着时挨炸。
        // `explosion(crystal, null)`: `getEntity()` is null. `NONE` is `KEEP`, so block-like
        // entities are hit only under `mobGriefing`.
        let mut damage = DamageSource::environment(DamageKind::Explosion);
        damage.direct = source;
        damage.position = Some(center);
        let public = source
            .and_then(|uid| self.entity(uid))
            .filter(|entity| !entity.removed)
            .map(|entity| entity.split().public);
        let hit_players = hurt_entities(
            self,
            &EntityBlast {
                source: public.as_ref(),
                source_uid: source,
                ..EntityBlast::sourceless(center, radius, damage, rules.mob_griefing)
            },
        );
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
    /// 方块时就放火。点火被拒绝的格跳过，随机数照取。
    ///
    /// `ServerExplosion.createFire`; a refused ignition skips that cell with the same draws.
    fn create_fire(&mut self, broken: &[BlockPos], source: Option<EntityUid>) {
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
            let fire = crate::behaviour::misc::fire::state_at(self, *pos);
            if self.vetoes_ignition(
                source,
                *pos,
                fire,
                crate::block_hooks::IgniteCause::Explosion,
            ) {
                continue;
            }
            self.set_block_and_update(*pos, fire);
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
    #[allow(clippy::too_many_arguments)]
    fn interact_with_blocks(
        &mut self,
        broken: &mut Vec<BlockPos>,
        (center, power, source): (Vec3, f32, Option<EntityUid>),
        decay: Option<f32>,
        source_type: Option<i32>,
        indirect_owner: Option<EntityUid>,
        damage: &DamageSource,
    ) {
        // 世界方块事件：监听方可以删格，拒绝时整次不动方块，后面的 `createFire` 也跟着空列表走。
        // World block event: listeners may drop cells; a veto leaves every block and the
        // following `createFire` walks the emptied list.
        if self.watches(crate::block_hooks::EXPLODE)
            && self.vetoes(crate::block_hooks::BlockChange::Explode {
                center,
                power,
                source,
                source_type,
                blocks: broken,
            })
        {
            broken.clear();
            return;
        }
        // `Util.shuffle(toBlow, level.random)`。
        self.random().shuffle(broken);
        // 循环外查一次间接来源玩家，没有特殊方块的爆炸零额外开销。
        // Resolve the indirect player once outside the loop so plain blasts pay nothing extra.
        let indirect = resolve_blast_indirect(self, indirect_owner);
        // `interactWithBlocks`：先收齐掉落，整圈方块处理完才 `popResource`。
        // `interactWithBlocks` collects drops, then `popResource`s them after every block.
        let mut drops = Vec::new();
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
                {
                    self.with_block_entity::<
                        crate::behaviour::machines::beehive_entity::BeehiveEntity,
                        _,
                    >(pos, |hive, world| {
                        hive.release_all(
                            world,
                            state,
                            crate::behaviour::machines::beehive_entity::ReleaseStatus::Emergency,
                            None,
                        );
                    });
                }
                if let Some(drop_state) = self.effective_drop_state(state, pos) {
                    let mut stacks = match decay {
                        Some(radius) => {
                            self.explosion_block_drops_decayed(drop_state, pos, radius, source_type)
                        }
                        None => self.explosion_block_drops(drop_state, pos, source_type),
                    };
                    // 世界方块事件按格改掉落，在合并进爆炸的总掉落之前。
                    // The world block event edits each cell's drops before they merge.
                    if self.watches(crate::block_hooks::DROP) {
                        self.adjust_drops(
                            indirect.player.map(|(uid, _)| uid),
                            source,
                            pos,
                            state,
                            crate::block_hooks::DropCause::Explosion,
                            &mut stacks,
                        );
                    }
                    for stack in stacks {
                        collect_drop(&mut drops, pos, stack);
                    }
                }
            }
            // `setBlockAndUpdate` 在 `wasExploded` 之前。容器的 `dropContents` 就在这一步取数。
            // `setBlockAndUpdate` runs before `wasExploded`. Container `dropContents` draws here.
            self.set_block_and_update(pos, BlockState::AIR);
            // 点燃被拒绝时这格 TNT 已经炸没了，不生成点燃的 TNT。
            // A refused prime leaves the blasted TNT gone without a primed entity.
            if was_tnt
                && !(self.block_game_rules().tnt_explodes
                    && self.vetoes_prime(
                        source.or(indirect_owner),
                        pos,
                        crate::block_hooks::PrimeCause::Explosion,
                    ))
            {
                self.spawn_short_fuse_tnt_with_owner(pos, indirect.player);
            }
            // `BeehiveBlock.onExplosionHit`：`super.onExplosionHit` 之后激怒附近蜜蜂。刚放出的蜂
            // 当场入表，和官方 `addFreshEntity` 一样一起被查到。
            // `BeehiveBlock.onExplosionHit`: anger nearby bees after `super.onExplosionHit`.
            // Just-released bees entered the table at once and are found with the rest,
            // as with vanilla `addFreshEntity`.
            if is_hive {
                crate::behaviour::machines::beehive_entity::anger_nearby_bees(self, pos);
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
        ignore_portals: bool,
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
                        let ignored = ignore_portals && state.is(blocks::NETHER_PORTAL);
                        if !ignored
                            && (overridden.is_some() || !(state.is_air() && fluid.is_empty()))
                        {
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
                        if !ignored && remaining > 0.0 {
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

/// `ServerExplosion.shouldAffectBlocklikeEntities()`：`mobGriefing` 开着时只看来源是不是风弹，
/// 关着时还要交互方式本身破坏方块（`DESTROY` / `DESTROY_WITH_DECAY`，即 `interacts`）。
///
/// `ServerExplosion.shouldAffectBlocklikeEntities()`: with `mobGriefing` only a wind charge
/// source rules block-like entities out; without it the interaction itself must destroy blocks
/// (`DESTROY` / `DESTROY_WITH_DECAY`, i.e. `interacts`).
fn affects_blocklike(world: &World, interacts: bool, wind: bool) -> bool {
    !wind && (interacts || world.block_game_rules().mob_griefing)
}

/// 触发型（风弹类）爆炸的来源：`ServerExplosion.source` 和 `Explosion.getIndirectSourceEntity()`。
///
/// The source of a trigger (wind-charge-like) explosion: `ServerExplosion.source` and
/// `Explosion.getIndirectSourceEntity()`.
#[derive(Debug, Clone, Copy)]
pub struct WindSource {
    /// `ServerExplosion.source` 的编号。 / The uid of `ServerExplosion.source`.
    pub uid: EntityUid,
    /// 来源的实体类型：爆炸包的 `source_type`，也用来判断来源是不是风弹。
    ///
    /// The source's entity type: the blast packet's `source_type`, also telling whether the
    /// source is a wind charge.
    pub entity_type: i32,
    /// `getIndirectSourceEntity()`：风弹的活体主人，盘旋落地时是来源自己。
    ///
    /// `getIndirectSourceEntity()`: the charge's living owner, or the Wind Charged entity itself.
    pub indirect: Option<EntityUid>,
    /// 来源在水里（`BlockAttachedEntity.ignoreExplosion`）。
    ///
    /// Whether the source is in water (`BlockAttachedEntity.ignoreExplosion`).
    pub in_water: bool,
}

/// 一次爆炸里 `ServerExplosion.hurtEntities` 要用的判据，入口各填一份。
///
/// What `ServerExplosion.hurtEntities` needs from one explosion; each entry point fills one.
#[derive(Clone, Copy)]
struct EntityBlast<'a> {
    center: Vec3,
    radius: f32,
    /// `ServerExplosion.source` 的公开数据：`source.doTeamsAllowDamage` 的队伍、玩家伤害的
    /// 来源实体。风弹和已经不在表里的来源是 `None`。
    ///
    /// The public data of `ServerExplosion.source`: the team for `source.doTeamsAllowDamage`
    /// and the entity behind player damage. `None` for wind charges and sources no longer listed.
    source: Option<&'a EntityPublic>,
    /// `ServerExplosion.source` 的编号：`getEntities(source, area)` 不含它自己。
    ///
    /// The uid of `ServerExplosion.source`: `getEntities(source, area)` leaves it out.
    source_uid: Option<EntityUid>,
    /// `ServerExplosion.damageSource`。
    damage: DamageSource,
    /// `SimpleExplosionDamageCalculator` 的 `(damagesEntities, knockbackMultiplier)`；`None` 是
    /// 基类和 `EntityBasedExplosionDamageCalculator`（实体那两个方法都不覆写：伤实体、倍率 1）。
    ///
    /// The `(damagesEntities, knockbackMultiplier)` of a `SimpleExplosionDamageCalculator`;
    /// `None` for the base and entity-based calculators (they keep both entity methods:
    /// damage on, multiplier 1).
    simple: Option<(bool, f32)>,
    /// `Explosion.shouldAffectBlocklikeEntities()`，见 [`affects_blocklike`]。
    affects_blocklike: bool,
    /// `getDirectSourceEntity() != null && isInWater()`：依附实体不理会水里来源的爆炸。
    ///
    /// Whether the direct source is in water; block-attached entities ignore such blasts.
    source_in_water: bool,
    /// `Explosion.getIndirectSourceEntity()`：是生物且 `mobGriefing` 关着时载具不理会。
    ///
    /// `Explosion.getIndirectSourceEntity()`: vehicles ignore a mob's blast without
    /// `mobGriefing`.
    indirect: Option<EntityUid>,
}

impl EntityBlast<'_> {
    /// 没有来源实体、基类计算器的一次爆炸；入口再按需改字段。
    ///
    /// A sourceless blast with the base calculator; entry points override fields as needed.
    const fn sourceless(
        center: Vec3,
        radius: f32,
        damage: DamageSource,
        affects_blocklike: bool,
    ) -> Self {
        Self {
            center,
            radius,
            source: None,
            source_uid: None,
            damage,
            simple: None,
            affects_blocklike,
            source_in_water: false,
            indirect: None,
        }
    }
}

/// 测试用的 `hurtEntities`：没有来源实体、基类计算器；`source_in_water` 和
/// `affects_blocklike` 直接给。
///
/// `hurtEntities` for tests: no source entity, the base calculator, with `source_in_water`
/// and `affects_blocklike` given directly.
#[cfg(test)]
pub(crate) fn blast_entities_for_test(
    world: &mut World,
    center: Vec3,
    radius: f32,
    source_in_water: bool,
    affects_blocklike: bool,
) -> Vec<(EntityUid, Vec3)> {
    hurt_entities(
        world,
        &EntityBlast {
            source_in_water,
            ..EntityBlast::sourceless(
                center,
                radius,
                DamageSource::environment(DamageKind::Explosion),
                affects_blocklike,
            )
        },
    )
}

/// `ServerExplosion.hurtEntities`：空间索引只查一次，按 `getEntities` 的表逐个处理
/// （`ignoreExplosion`、距离、曝光度、`hurtServer`、击退和 `push`、可转向投射物改主人），
/// 最后是末影龙分体（官方 `Level.getEntities` 把分体排在表尾）。
/// 返回被击退的玩家 `(uid, 击退向量)`，供爆炸包逐玩家带一份。
///
/// 表的顺序照 `EntitySectionStorage.forEachAccessibleNonEmptySection`：只收所在段落在范围里的
/// 实体，段按 `SectionPos.asLong` 有符号升序（外层 x，同一个 x 里 z、y 的负值排在正值后面），
/// 段内是 `ClassInstanceMultiMap` 的进段顺序，这里和
/// [`crate::entity::EntityStore::for_each_row_by_home_section`] 一样用 uid 升序近似。
/// 玩家在官方也是段里的实体：Bamboo 的玩家不在实体表里，按同一个键插进去（玩家的 uid 比
/// 实体小，同一段里排在实体前面）。对拍的 `MobOracle` / `EntityOracle` 在爆炸里也按段顺序查。
///
/// `ServerExplosion.hurtEntities`: one spatial query, then the `getEntities` list in order
/// (`ignoreExplosion`, distance, exposure, `hurtServer`, knockback and `push`, re-owning
/// redirectable projectiles), then ender dragon parts (vanilla `Level.getEntities` appends
/// them last). Returns the hit players as `(uid, knockback)` for the per-player blast packet.
///
/// The list follows `EntitySectionStorage.forEachAccessibleNonEmptySection`: entities whose
/// home section is in range, sections by ascending signed `SectionPos.asLong` (x outside, then
/// z and y with negatives after positives), and within a section the order entities entered it
/// (`ClassInstanceMultiMap`), approximated by ascending uid as in
/// [`crate::entity::EntityStore::for_each_row_by_home_section`]. Players are section entities
/// in vanilla too; Bamboo keeps them outside the entity table, so they are slotted in by the
/// same key (a player's uid is below every entity's, so it leads its section). The oracles'
/// `MobOracle` / `EntityOracle` query in section order inside explosions as well.
fn hurt_entities(world: &mut World, blast: &EntityBlast<'_>) -> Vec<(EntityUid, Vec3)> {
    let hooks = world.level().entity_hooks();
    if hooks.mask & crate::entity::hooks::DAMAGE_EVENTS != 0 {
        return hooks.clone().scope(|| hurt_entities_inner(world, blast));
    }
    hurt_entities_inner(world, blast)
}

fn hurt_entities_inner(world: &mut World, blast: &EntityBlast<'_>) -> Vec<(EntityUid, Vec3)> {
    // `hurtEntities` 在半径小于 `1.0E-5F` 时整段跳过。
    // `hurtEntities` skips the whole pass when the radius is below `1.0E-5F`.
    if blast.radius < 1.0e-5 {
        return Vec::new();
    }
    let double_radius = f64::from(blast.radius * 2.0);
    let floor = |value: f64| f64::from(mth::floor(value));
    let area = Aabb::new(
        floor(blast.center.x - double_radius - 1.0),
        floor(blast.center.y - double_radius - 1.0),
        floor(blast.center.z - double_radius - 1.0),
        floor(blast.center.x + double_radius + 1.0),
        floor(blast.center.y + double_radius + 1.0),
        floor(blast.center.z + double_radius + 1.0),
    );
    let mob_griefing = world.block_game_rules().mob_griefing;
    let (damages, knockback) = blast.simple.unwrap_or((true, 1.0));
    let attacker = blast.damage.attacker;
    let attacker_is_mob = attacker.is_some_and(|uid| is_mob(world, uid, blast.source));
    let facts = BlastFacts {
        damage: blast.damage,
        center: blast.center,
        double_radius,
        area,
        damages,
        knockback,
        simple: blast.simple.is_some(),
        source_team: blast_source_team(world, blast.source),
        attacker_is_mob,
        griefing_blocked: !mob_griefing && attacker_is_mob,
        creative: attacker
            .and_then(|uid| world.level().player_view(uid))
            .is_some_and(|player| player.creative),
    };
    // `VehicleEntity.ignoreExplosion`：间接来源是生物、`mobGriefing` 关着。
    // `VehicleEntity.ignoreExplosion`: a mob indirect source without `mobGriefing`.
    let vehicles_ignore = !mob_griefing
        && blast
            .indirect
            .is_some_and(|uid| is_mob(world, uid, blast.source));
    // `level.getEntities(source, area)`：用空间索引按段顺序借读范围内命中的行，跳过来源实体
    // 自身，不扫整张表、不克隆实体；`ignoreExplosion` 和距离在这里就筛掉。每项记下所在段的
    // 打包键，下面好把玩家按同一个键插进去。
    // `level.getEntities(source, area)`: borrow the matching rows through the spatial index
    // in section order, skipping the source itself, without scanning the table or cloning
    // rows; `ignoreExplosion` and the distance cut are applied here. Each entry keeps its
    // packed home-section key so players can be slotted in by the same key below.
    let mut targets = Vec::new();
    world
        .level()
        .entities_table()
        .for_each_row_by_home_section(area, None, &mut |row| {
            let uid = row.public.uid;
            if Some(uid) == blast.source_uid || row.public.removed {
                return;
            }
            let Some(kind) = blast_target_kind(row, blast, vehicles_ignore) else {
                return;
            };
            let dist = row.public.position.distance_to_sqr(blast.center).sqrt() / double_radius;
            if dist > 1.0 {
                return;
            }
            // 只有来源有队伍时 `doTeamsAllowDamage` 才看目标的队伍。
            // `doTeamsAllowDamage` only reads the target's team when the source has one.
            let team = if facts.source_team.is_some() {
                match &row.state.kind {
                    super::KindState::Mob(mob) => mob_team(&row.public.uuid, mob, world),
                    _ => world.entity_team(&row.public.uuid),
                }
            } else {
                None
            };
            let order = world.level().entities_table().section_order(uid);
            targets.push((
                (home_section_key(row.public.position), order, uid),
                BlastEntry::Entity(BlastTarget {
                    uid,
                    position: row.public.position,
                    bounds: row.public.bounding_box(),
                    // 方向：点燃的 TNT 用脚底 `position()`，别的用 `getEyePosition()`。
                    // Direction: a primed TNT aims from `position()`, others from the eyes.
                    aim_height: if matches!(row.state.kind, super::KindState::Tnt { .. }) {
                        0.0
                    } else {
                        row.eye_height()
                    },
                    context: row.collision_context(),
                    dist,
                    kind,
                    team,
                }),
            ));
        });
    // 玩家与实体共用最近一次入段的顺序，重入后不再按原来的编号排序。
    // A re-entering player or entity follows the section's current occupants.
    world.level().for_each_player(&mut |player| {
        if Some(player.uid) != blast.source_uid
            && player.alive
            && !player.spectator
            && super::minecart::player_bounds(player).intersects(area)
        {
            let order = world.level().player_section_order(player.uid);
            targets.push((
                (home_section_key(player.position), order, player.uid),
                BlastEntry::Player(*player),
            ));
        }
    });
    targets.sort_unstable_by_key(|(key, _)| *key);
    let mut hit_players = Vec::new();
    for (_, target) in targets {
        match target {
            BlastEntry::Entity(target) => blast_entity(world, &facts, target),
            BlastEntry::Player(player) => {
                let Some(knock) = blast_player(world, &facts, blast.source, &player) else {
                    continue;
                };
                // 创造且飞行中的玩家照官方不进 `getHitPlayers`（伤害和 push 照给）。
                // A creative flying player stays out of `getHitPlayers` (damage and push still
                // land).
                if !(player.creative && player.flying) {
                    hit_players.push((player.uid, knock));
                }
            }
        }
    }
    blast_dragon_parts(world, &facts, blast.source_uid);
    hit_players
}

/// `hurtEntities` 表里的一项：实体表的目标，或者按段顺序插进来的玩家。
///
/// One entry of the `hurtEntities` list: an entity-table target or a player slotted in by
/// section order.
enum BlastEntry {
    Entity(BlastTarget),
    Player(PlayerView),
}

/// `DamageSource.getEntity() instanceof Mob` 一类的判断：编号是表里的生物（盔甲架是活体但
/// 不是 `Mob`），或者就是爆炸来源自己（来源在自己的一刻里可能不在表上）。
///
/// Whether `uid` is a `Mob` (an armour stand is living but not a `Mob`): a mob row in the
/// table, or the blast source itself (which may be out of the table during its own tick).
pub(crate) fn is_mob(world: &World, uid: EntityUid, source: Option<&EntityPublic>) -> bool {
    let mob_type = match source.filter(|source| source.uid == uid) {
        Some(source) => source.kind.mob_type(),
        None => world
            .level()
            .entities_table()
            .public_at(uid)
            .and_then(|public| public.kind.mob_type()),
    };
    mob_type.is_some_and(|mob_type| mob_type != crate::entity::mob::MobType::ArmorStand)
}

/// 一次爆炸里所有实体共用的判据（入口给的 [`EntityBlast`] 加上每次爆炸只查一次的事实）。
///
/// What every entity in one blast shares: the entry's [`EntityBlast`] plus the facts looked
/// up once per explosion.
#[derive(Clone, Copy)]
struct BlastFacts {
    damage: DamageSource,
    center: Vec3,
    double_radius: f64,
    area: Aabb,
    /// `calculator.shouldDamageEntity`。
    damages: bool,
    /// `calculator.getKnockbackMultiplier`（玩家飞行时另算）。
    ///
    /// `calculator.getKnockbackMultiplier` (flying players aside).
    knockback: f32,
    /// 是 `SimpleExplosionDamageCalculator`：飞行中的玩家击退倍率是 0。
    ///
    /// A `SimpleExplosionDamageCalculator`: flying players get a zero multiplier.
    simple: bool,
    /// `ServerExplosion.source` 的队伍下标；`None` 表示没有来源实体或来源没队伍，
    /// 两种情况下 `doTeamsAllowDamage` 都为真。
    ///
    /// The team index of `ServerExplosion.source`; `None` means no source entity or
    /// a source with no team, and `doTeamsAllowDamage` is true in both cases.
    source_team: Option<u32>,
    /// `damageSource.getEntity() instanceof Mob`。
    attacker_is_mob: bool,
    /// `!mobGriefing && damageSource.getEntity() instanceof Mob`：物品的 `hurtServer` 直接返回假。
    ///
    /// `!mobGriefing && damageSource.getEntity() instanceof Mob`: an item's `hurtServer`
    /// returns false.
    griefing_blocked: bool,
    /// `damageSource.isCreativePlayer()`：依附实体不掉物品。
    ///
    /// `damageSource.isCreativePlayer()`: attached entities drop nothing.
    creative: bool,
}

/// 爆炸来源实体的队伍（`Entity.getTeam()`），给 `doTeamsAllowDamage` 用。
/// 没有来源实体时返回 `None`，和官方「`source == null` 直接扣血」一致。
///
/// The team of the explosion source (`Entity.getTeam()`) for `doTeamsAllowDamage`.
/// `None` when there is no source entity, matching vanilla's `source == null` branch.
fn blast_source_team(world: &World, source: Option<&EntityPublic>) -> Option<u32> {
    source.and_then(|entity| public_team(entity, world))
}

/// 表里的一个目标：在只读阶段从借用行抽出，不克隆整行。
///
/// One listed target, extracted from a borrowed row without cloning.
#[derive(Clone, Copy)]
struct BlastTarget {
    uid: EntityUid,
    position: Vec3,
    bounds: Aabb,
    /// 击退方向的起点高度：点燃的 TNT 是 0，别的是眼高。
    ///
    /// Height the knockback direction starts from: 0 for primed TNT, the eye height otherwise.
    aim_height: f32,
    context: CollisionContext,
    dist: f64,
    kind: BlastTargetKind,
    /// 目标的队伍，只在来源有队伍时才查。
    ///
    /// The target's team, looked up only when the source has one.
    team: Option<u32>,
}

/// 目标按 `hurtServer` 和 `push` 的覆写分的类。
///
/// Targets grouped by their `hurtServer` and `push` overrides.
#[derive(Clone, Copy)]
enum BlastTargetKind {
    /// 活体（含盔甲架）：`EXPLOSION_KNOCKBACK_RESISTANCE`；`Creaking.push` 在不能动时不推。
    ///
    /// Living entities (armour stands too): `EXPLOSION_KNOCKBACK_RESISTANCE`; `Creaking.push`
    /// does nothing while it cannot move.
    Mob {
        resistance: f64,
        pushable: bool,
    },
    /// `ItemEntity`。
    Item,
    /// `ExperienceOrb`。
    Orb,
    /// `BlockAttachedEntity`：`push` 非零就拆掉并掉落；固定的展示框不推（`ItemFrame.push`）。
    ///
    /// `BlockAttachedEntity`: a nonzero `push` breaks and drops it; a fixed item frame is not
    /// pushed (`ItemFrame.push`).
    Attached {
        pushable: bool,
    },
    /// `VehicleEntity`（船和矿车）。 / `VehicleEntity` (boats and minecarts).
    Vehicle,
    ShulkerBullet,
    EndCrystal,
    /// `Projectile.hurtServer` 只 `markHurt`，`Invulnerable` 时和下落方块一样看
    /// `isInvulnerableToBase`；`AbstractArrow.push` 插在地上时不推。
    ///
    /// `Projectile.hurtServer` only marks hurt, gated by `isInvulnerableToBase` like a falling
    /// block when `Invulnerable`; `AbstractArrow.push` skips arrows in the ground.
    Projectile {
        pushable: bool,
        invulnerable: bool,
    },
    /// `AbstractHurtingProjectile`：`hurtServer` 恒假；`AbstractWindCharge.push` 什么都不做；
    /// 大火球和风弹在 `REDIRECTABLE_PROJECTILE` 里，被炸到就改认伤害的 `getEntity()` 做主人。
    ///
    /// `AbstractHurtingProjectile`: `hurtServer` is false; `AbstractWindCharge.push` does
    /// nothing; large fireballs and wind charges are `REDIRECTABLE_PROJECTILE`s that take the
    /// damage's `getEntity()` as their owner.
    HurtingProjectile {
        pushable: bool,
        redirectable: bool,
    },
    /// `FallingBlockEntity.hurtServer` 只 `markHurt`；`Invulnerable` 时 `isInvulnerableToBase`
    /// 只放行创造模式玩家引起的、绕过无敌的伤害。
    ///
    /// `FallingBlockEntity.hurtServer` only marks hurt; with `Invulnerable`,
    /// `isInvulnerableToBase` only lets creative-player or invulnerability-bypassing damage in.
    FallingBlock {
        invulnerable: bool,
    },
    /// 只被推的：点燃的 TNT、区域效果云、闪电、唤魔者尖牙、不祥物品生成器、末影之眼。
    ///
    /// Pushed only: primed TNT, area effect clouds, lightning, evoker fangs, ominous item
    /// spawners and eyes of ender.
    Plain,
    /// 展示实体、交互实体、标记：只被推，速度不影响它们。
    ///
    /// Displays, interactions and markers: pushed only, without moving.
    Decor,
}

/// `ignoreExplosion` 加上按种类分类：返回 `None` 是这次爆炸不理会它。
///
/// `ignoreExplosion` plus classification: `None` means this blast leaves the entity alone.
fn blast_target_kind(
    row: &super::EntityRow,
    blast: &EntityBlast<'_>,
    vehicles_ignore: bool,
) -> Option<BlastTargetKind> {
    use super::KindState as S;
    use crate::entity::mob::MobType;
    Some(match &row.state.kind {
        S::Mob(mob) => {
            match mob.mob_type {
                // `ArmorStand.ignoreExplosion`：不影响方块类实体时忽略，否则看 `isInvisible()`。
                // `ArmorStand.ignoreExplosion`: ignored unless block-like entities are affected,
                // then whenever invisible.
                MobType::ArmorStand => {
                    let invisible =
                        matches!(&row.public.kind, KindPublic::Mob(public) if public.invisible);
                    if !blast.affects_blocklike || invisible {
                        return None;
                    }
                }
                // `Warden.ignoreExplosion`：钻出 / 钻入地面时。
                // `Warden.ignoreExplosion`: while digging or emerging.
                MobType::Warden if mob.warden.pose.is_digging_or_emerging() => return None,
                _ => {}
            }
            BlastTargetKind::Mob {
                resistance: mob
                    .attributes
                    .value(mc_bamboo_data::registries::attribute::EXPLOSION_KNOCKBACK_RESISTANCE),
                pushable: mob.mob_type != MobType::Creaking || mob.creaking.can_move,
            }
        }
        // `ItemEntity.ignoreExplosion`：不影响方块类实体时忽略。
        // `ItemEntity.ignoreExplosion`: ignored unless block-like entities are affected.
        S::Item(_) if !blast.affects_blocklike => return None,
        S::Item(_) => BlastTargetKind::Item,
        S::ExperienceOrb(_) => BlastTargetKind::Orb,
        // `BlockAttachedEntity.ignoreExplosion`：来源在水里，或不影响方块类实体时忽略。
        // `BlockAttachedEntity.ignoreExplosion`: ignored for a source in water, or unless
        // block-like entities are affected.
        S::Painting(_) | S::LeashKnot(_) | S::ItemFrame(_) | S::Cushion(_)
            if blast.source_in_water || !blast.affects_blocklike =>
        {
            return None;
        }
        S::Painting(_) | S::LeashKnot(_) | S::Cushion(_) => {
            BlastTargetKind::Attached { pushable: true }
        }
        S::ItemFrame(frame) => BlastTargetKind::Attached {
            pushable: !frame.fixed,
        },
        S::Boat(_) | S::Minecart(_) if vehicles_ignore => return None,
        S::Boat(_) | S::Minecart(_) => BlastTargetKind::Vehicle,
        S::ShulkerBullet(_) => BlastTargetKind::ShulkerBullet,
        S::EndCrystal(_) => BlastTargetKind::EndCrystal,
        S::Arrow(arrow) => BlastTargetKind::Projectile {
            pushable: !arrow.in_ground,
            invulnerable: arrow.invulnerable,
        },
        S::LlamaSpit(spit) => BlastTargetKind::Projectile {
            pushable: true,
            invulnerable: spit.invulnerable,
        },
        S::Egg(egg) => BlastTargetKind::Projectile {
            pushable: true,
            invulnerable: egg.invulnerable,
        },
        S::SplashPotion(potion) => BlastTargetKind::Projectile {
            pushable: true,
            invulnerable: potion.invulnerable,
        },
        S::FireworkRocket(rocket) => BlastTargetKind::Projectile {
            pushable: true,
            invulnerable: rocket.invulnerable,
        },
        // 浮漂不存档，`Invulnerable` 恒假。 / Hooks are never saved, so never invulnerable.
        S::FishingHook(_) => BlastTargetKind::Projectile {
            pushable: true,
            invulnerable: false,
        },
        S::SmallFireball(_) | S::WitherSkull(_) | S::DragonFireball(_) => {
            BlastTargetKind::HurtingProjectile {
                pushable: true,
                redirectable: false,
            }
        }
        S::LargeFireball(_) => BlastTargetKind::HurtingProjectile {
            pushable: true,
            redirectable: true,
        },
        S::WindCharge(_) => BlastTargetKind::HurtingProjectile {
            pushable: false,
            redirectable: true,
        },
        S::FallingBlock(falling) => BlastTargetKind::FallingBlock {
            invulnerable: falling.invulnerable,
        },
        S::Tnt { .. }
        | S::AreaEffectCloud(_)
        | S::LightningBolt(_)
        | S::EvokerFangs(_)
        | S::OminousItemSpawner(_)
        | S::EyeOfEnder(_) => BlastTargetKind::Plain,
        S::Decor(_) => BlastTargetKind::Decor,
    })
}

/// 表里一个实体挨这次爆炸：曝光度、`hurtServer`、击退和 `push`、可转向投射物改主人。
///
/// One listed entity takes the blast: exposure, `hurtServer`, knockback and `push`, and the
/// owner change of a redirectable projectile.
fn blast_entity(world: &mut World, facts: &BlastFacts, target: BlastTarget) {
    let BlastTarget {
        uid, dist, kind, ..
    } = target;
    let seen = if facts.damages || facts.knockback != 0.0 {
        crate::entity::item::seen_percent_of(world, facts.center, target.bounds, target.context)
    } else {
        0.0
    };
    // `shouldDamage && (source == null || source.doTeamsAllowDamage(entity))`。
    let damaged = facts.damages && world.teams_allow_damage(facts.source_team, target.team);
    let amount = damaged.then(|| blast_damage(dist, seen, facts.double_radius));
    // `LivingEntity` 读 `EXPLOSION_KNOCKBACK_RESISTANCE`，别的是 0。推力不看 `hurtServer`
    // 的结果，先算好。
    // `LivingEntity` reads `EXPLOSION_KNOCKBACK_RESISTANCE`; everything else uses 0. The push
    // does not depend on what `hurtServer` did, so it is worked out first.
    let resistance = match kind {
        BlastTargetKind::Mob { resistance, .. } => resistance,
        _ => 0.0,
    };
    let power = (1.0 - dist) * f64::from(seen) * f64::from(facts.knockback) * (1.0 - resistance);
    let knock = Vec3::new(
        target.position.x,
        target.position.y + f64::from(target.aim_height),
        target.position.z,
    )
    .subtract(facts.center)
    .normalize()
    .scale(power);
    // `Entity.push(double, double, double)`：三个分量都有限才推。
    // `Entity.push(double, double, double)` only pushes finite components.
    let finite = knock.x.is_finite() && knock.y.is_finite() && knock.z.is_finite();
    let mut hurt_sync = false;
    if let Some(amount) = amount {
        match kind {
            BlastTargetKind::Mob { .. } => {
                world.hurt_mob(uid, facts.damage, amount);
            }
            BlastTargetKind::Attached { .. } => {
                super::hanging::hurt(
                    world,
                    uid,
                    super::hanging::HangingHurt::explosion(facts.attacker_is_mob)
                        .with_source(facts.damage.attacker)
                        .with_creative(facts.creative),
                );
            }
            BlastTargetKind::Vehicle => {
                world.hurt_vehicle(uid, &facts.damage, amount, None);
            }
            BlastTargetKind::ShulkerBullet => {
                super::shulker_bullet::hurt(world, uid);
            }
            BlastTargetKind::EndCrystal => {
                super::end_crystal::hurt(world, uid, &facts.damage);
            }
            // `Projectile` / `FallingBlockEntity.hurtServer`：只 `markHurt`，和推动一起落。
            // `Projectile` / `FallingBlockEntity.hurtServer`: only `markHurt`, applied with the push.
            BlastTargetKind::Projectile { invulnerable, .. }
            | BlastTargetKind::FallingBlock { invulnerable } => {
                hurt_sync =
                    !invulnerable || facts.creative || facts.damage.kind.bypasses_invulnerability();
            }
            // 物品和经验球的 `hurtServer` 和推动在下面合在一次借出里做。
            // Items and orbs take `hurtServer` and the push in one borrow below.
            BlastTargetKind::Item
            | BlastTargetKind::Orb
            | BlastTargetKind::HurtingProjectile { .. }
            | BlastTargetKind::Plain
            | BlastTargetKind::Decor => {}
        }
    }
    match kind {
        BlastTargetKind::Item => {
            super::item::hurt_and_push(
                world,
                uid,
                amount,
                DamageSource {
                    creative_player: facts.creative,
                    ..facts.damage
                },
                facts.griefing_blocked,
                finite.then_some(knock),
            );
        }
        BlastTargetKind::Orb => {
            world.with_entity_mut(uid, &mut |entity| {
                // `ExperienceOrb.hurtServer`：`markHurt`，`(int)(health - damage)`，归零 `discard`。
                // `ExperienceOrb.hurtServer`: mark hurt, `(int)(health - damage)`, discard at zero.
                if let Some(amount) = amount {
                    super::orb::hurt(
                        entity,
                        amount,
                        facts.creative || facts.damage.kind.bypasses_invulnerability(),
                        &facts.damage,
                    );
                }
                if finite && !entity.removed {
                    entity.delta = entity.delta.add(knock);
                    entity.mark_pushed();
                }
            });
        }
        BlastTargetKind::Attached { pushable } => {
            // `BlockAttachedEntity.push`：没被移除、推力非零时 `kill` 加 `dropItem(null)`。
            // `BlockAttachedEntity.push`: a live entity with a nonzero push is killed and
            // drops with no source.
            if pushable && finite && knock.length_sqr() > 0.0 {
                super::hanging::push(world, uid);
            }
        }
        BlastTargetKind::Decor => {
            world.with_entity_mut(uid, &mut |entity| {
                if entity.removed || !finite {
                    return;
                }
                entity.delta = entity.delta.add(knock);
                if let Some(decor) = entity.decor_mut() {
                    decor.push_generation = decor.push_generation.wrapping_add(1);
                }
            });
        }
        _ => {
            let pushable = match kind {
                BlastTargetKind::Mob { pushable, .. }
                | BlastTargetKind::Projectile { pushable, .. }
                | BlastTargetKind::HurtingProjectile { pushable, .. } => pushable,
                _ => true,
            };
            let redirect = matches!(
                kind,
                BlastTargetKind::HurtingProjectile {
                    redirectable: true,
                    ..
                }
            );
            let owner = if redirect {
                Some(blast_owner(world, facts.damage))
            } else {
                None
            };
            world.with_entity_mut(uid, &mut |entity| {
                if entity.removed {
                    return;
                }
                if hurt_sync {
                    entity.mark_hurt_sync();
                }
                if pushable && finite {
                    entity.delta = entity.delta.add(knock);
                    entity.mark_pushed();
                    // 生物另记 `hurt_marked`，逐刻对拍用它对应官方这一刻的同步。
                    // Mobs also keep `hurt_marked`, which the oracles read for this tick's sync.
                    if let Some(mob) = entity.kind.mob_mut() {
                        mob.hurt_marked = true;
                    }
                }
                // `REDIRECTABLE_PROJECTILE` 的 `Projectile.setOwner(damageSource.getEntity())`。
                if let Some((owner, owner_uuid)) = owner {
                    match &mut entity.kind {
                        crate::entity::EntityKind::LargeFireball(fireball) => {
                            fireball.core.owner = owner;
                            fireball.core.owner_uuid = owner_uuid;
                        }
                        crate::entity::EntityKind::WindCharge(charge) => {
                            charge.owner = owner;
                            charge.owner_uuid = owner_uuid;
                        }
                        _ => {}
                    }
                }
            });
        }
    }
}

/// `damageSource.getEntity()` 的编号和 UUID，给可转向投射物的 `setOwner`。
///
/// The uid and UUID of `damageSource.getEntity()`, for a redirectable projectile's `setOwner`.
fn blast_owner(world: &World, damage: DamageSource) -> (Option<EntityUid>, Option<[u8; 16]>) {
    let Some(owner) = damage.attacker else {
        return (None, None);
    };
    let uuid = damage.attacker_uuid.or_else(|| {
        world
            .level()
            .player_view(owner)
            .and_then(|player| player.uuid)
            .or_else(|| {
                world
                    .level()
                    .entities_table()
                    .public_at(owner)
                    .map(|public| public.uuid)
            })
    });
    (Some(owner), uuid)
}

/// `Level.getEntities(source, box)` 排在最后的末影龙分体：碰到范围、离中心不超过两倍半径的
/// 分体各挨一次（`EnderDragonPart.hurtServer` → 龙按分体分派）。分体的推力落在分体自己
/// 身上，没有作用。
///
/// The dragon parts `Level.getEntities` lists last: each part in range takes
/// its own hit, dispatched by the dragon per part. Their push does nothing.
fn blast_dragon_parts(world: &mut World, facts: &BlastFacts, source_uid: Option<EntityUid>) {
    if !facts.damages {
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
        if !bounds.intersects(facts.area) {
            continue;
        }
        let dist = position.distance_to_sqr(facts.center).sqrt() / facts.double_radius;
        if dist > 1.0 {
            continue;
        }
        let exposure = crate::entity::item::seen_percent_of(world, facts.center, bounds, context);
        // 分体没有队伍：`doTeamsAllowDamage` 看来源有没有队伍。
        if world.teams_allow_damage(facts.source_team, None) {
            world.hurt_mob(
                uid,
                facts.damage,
                blast_damage(dist, exposure, facts.double_radius),
            );
        }
    }
}

/// 一名玩家挨这次爆炸：旁观者和死人不算（`EntitySelector.NO_SPECTATORS`）。返回击退向量，
/// 就是 `getHitPlayers` 里那份，客户端按 `ClientboundExplodePacket` 推开玩家。
///
/// One player takes the blast; spectators and the dead are skipped. Returns the knockback,
/// the `getHitPlayers` entry the client applies from `ClientboundExplodePacket`.
fn blast_player(
    world: &mut World,
    facts: &BlastFacts,
    source: Option<&EntityPublic>,
    player: &PlayerView,
) -> Option<Vec3> {
    if player.spectator || !player.alive {
        return None;
    }
    let feet = player.position;
    let bounds = super::minecart::player_bounds(player);
    let dist = feet.distance_to_sqr(facts.center).sqrt() / facts.double_radius;
    if dist > 1.0 {
        return None;
    }
    // `SimpleExplosionDamageCalculator.getKnockbackMultiplier`：飞行中的玩家是 0。
    // `SimpleExplosionDamageCalculator.getKnockbackMultiplier`: zero for a flying player.
    let knockback = if facts.simple && player.flying {
        0.0
    } else {
        facts.knockback
    };
    let seen = if facts.damages || knockback != 0.0 {
        crate::entity::item::seen_percent_of(world, facts.center, bounds, CollisionContext::Empty)
    } else {
        0.0
    };
    if facts.damages && world.teams_allow_damage(facts.source_team, player.team) {
        let amount = blast_damage(dist, seen, facts.double_radius);
        world.hurt_player_from_mob(player.uid, facts.damage, amount, source);
    }
    // 爆炸击退抗性和生物一样，读 `EXPLOSION_KNOCKBACK_RESISTANCE`（爆炸保护、盔甲修饰符）。
    // Like mobs, players read `EXPLOSION_KNOCKBACK_RESISTANCE` (Blast Protection, armour).
    let resistance = player.explosion_knockback_resistance;
    let power = (1.0 - dist) * f64::from(seen) * f64::from(knockback) * (1.0 - resistance);
    Some(
        player
            .eye_position()
            .subtract(facts.center)
            .normalize()
            .scale(power),
    )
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

/// 测试用：基类计算器、方块类实体照常挨炸、带来源实体的一次 `hurtEntities`。
///
/// For tests: one `hurtEntities` with the base calculator, block-like entities affected, and
/// an optional source entity.
#[cfg(test)]
fn default_blast(
    world: &mut World,
    source: Option<&EntityPublic>,
    damage: DamageSource,
    center: Vec3,
    radius: f32,
) -> Vec<(EntityUid, Vec3)> {
    hurt_entities(
        world,
        &EntityBlast {
            source,
            source_uid: source.map(|source| source.uid),
            ..EntityBlast::sourceless(center, radius, damage, true)
        },
    )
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
        let hit = default_blast(&mut world, None, damage, Vec3::new(0.0, 64.0, 0.0), 4.0);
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
        let hit = default_blast(&mut world, None, damage, Vec3::new(0.0, 64.0, 0.0), 4.0);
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
            base_name: None,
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
            outside_sync: Default::default(),
            shared_burning: false,
            ticks_frozen: 0,
            vehicle: None,
            boarding_cooldown: 0,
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

    #[test]
    fn portal_tnt_ignores_portals_for_both_resistance_and_destruction() {
        let pos = BlockPos::new(0, 64, 0);
        let rays = |block, ignore| {
            let mut level = TestLevel::new();
            level.set(pos, BlockState(block));
            let mut ticks = BlockTicks::new();
            let mut world = World::new(&mut level, &mut ticks);
            let mut hits = world.calculate_exploded_positions(
                Vec3::new(0.5, 64.5, 0.5),
                4.0,
                None,
                None,
                ignore,
            );
            hits.sort_unstable_by_key(|p| p.pack());
            hits
        };
        let mut air = rays(blocks::AIR, false);
        air.retain(|p| *p != pos);
        assert_eq!(rays(blocks::NETHER_PORTAL, true), air);
        assert!(rays(blocks::NETHER_PORTAL, false).contains(&pos));
    }

    /// 爆炸开始事件在 TNT 自己的刻里问：精确驱动绑了监听位、监听方拒绝时 TNT 消失但不炸
    /// （牛不掉血、泥土还在、没有爆炸包）；放行或者没绑监听位时照常炸。
    ///
    /// The explosion prime event is asked in the TNT's own tick: with the precise drive
    /// binding the bits and a refusing listener the TNT vanishes without a blast (the cow
    /// keeps its health, the dirt stays, no packet); allowed or unbound it explodes.
    #[test]
    fn a_refused_tnt_prime_vanishes_without_a_blast() {
        use crate::entity::hooks::{PRIME, testing};
        let blast = |mask, refuse| {
            let mut level = TestLevel::new();
            level.set(BlockPos::new(1, 64, 0), BlockState(blocks::DIRT));
            let sink = testing::listen(&mut level, mask, refuse);
            let mut ticks = BlockTicks::new();
            let mut world = World::new(&mut level, &mut ticks);
            let cow =
                world.spawn_entity(Entity::by_mob_type(MobType::Cow, Vec3::new(2.0, 64.0, 0.0)));
            let before = world
                .entity(cow)
                .and_then(|e| e.kind.mob().map(|m| m.health));
            let mut tnt = Entity::primed_tnt(Vec3::new(0.0, 64.0, 0.0), 0.0);
            if let crate::entity::EntityKind::Tnt(data) = &mut tnt.kind {
                data.fuse = 1;
            }
            let tnt = world.spawn_entity(tnt);
            let hooks = world.level().entity_hooks().clone();
            hooks.scope(|| world.tick_entities());
            let after = world
                .entity(cow)
                .and_then(|e| e.kind.mob().map(|m| m.health));
            let packets = world
                .drain_effects()
                .iter()
                .filter(|effect| matches!(effect, Effect::Explode { .. }))
                .count();
            let gone = world.entity(tnt).is_none();
            drop(world);
            (
                before == after,
                level.get(BlockPos::new(1, 64, 0)).is_air(),
                packets,
                gone,
                testing::seen(&sink),
            )
        };
        assert_eq!(blast(0, true), (false, true, 1, true, vec![]));
        assert_eq!(
            blast(PRIME, true),
            (true, false, 0, true, vec!["explosion_prime"])
        );
        assert_eq!(
            blast(PRIME, false),
            (false, true, 1, true, vec!["explosion_prime"])
        );
    }

    /// TNT 矿车引信烧完时问：拒绝时照 Paper 熄掉引信（-1），矿车留着。
    ///
    /// A TNT minecart asks when its fuse runs out: refused, the fuse goes out (-1) and the
    /// cart stays, as in Paper.
    #[test]
    fn a_refused_tnt_minecart_keeps_its_cart() {
        use crate::entity::hooks::{PRIME, testing};
        use crate::entity::minecart::MinecartKind;
        let mut level = TestLevel::new();
        for x in -2..=2 {
            for z in -2..=2 {
                level.set(BlockPos::new(x, 63, z), BlockState(blocks::STONE));
            }
        }
        let sink = testing::listen(&mut level, PRIME, true);
        let mut ticks = BlockTicks::new();
        let mut world = World::new(&mut level, &mut ticks);
        let mut cart = Entity::minecart(MinecartKind::Tnt, Vec3::new(0.5, 64.0, 0.5));
        if let crate::entity::EntityKind::Minecart(data) = &mut cart.kind {
            data.fuse = 0;
        }
        let cart = world.spawn_entity(cart);
        let hooks = world.level().entity_hooks().clone();
        hooks.scope(|| world.tick_entities());
        let fuse = world.entity(cart).and_then(|e| match &e.kind {
            crate::entity::EntityKind::Minecart(data) => Some(data.fuse),
            _ => None,
        });
        assert_eq!(fuse, Some(-1));
        assert!(
            !world
                .drain_effects()
                .iter()
                .any(|effect| matches!(effect, Effect::Explode { .. }))
        );
        drop(world);
        assert_eq!(testing::seen(&sink), vec!["explosion_prime"]);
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
                base_name: None,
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
                outside_sync: Default::default(),
                shared_burning: false,
                ticks_frozen: 0,
                vehicle: None,
                boarding_cooldown: 0,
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
            base_name: None,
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
            outside_sync: Default::default(),
            shared_burning: false,
            ticks_frozen: 0,
            vehicle: None,
            boarding_cooldown: 0,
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
        default_blast(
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
        default_blast(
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
                blast_entities_for_test(&mut world, center, 1.0, false, true);
                assert!(world.entity(uid).is_some());
                blast_entities_for_test(&mut world, center, 1.5, false, true);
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
        default_blast(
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

    /// 爆炸只命中范围内的实体，按 `getEntities` 的段顺序处理（不漏跨段目标、不伤范围外实体）：
    /// 先生成的坐垫在段 x = 1，后生成的在段 x = 0，段 x = 0 的先挨炸、先掉物。
    ///
    /// A blast hits only in-range entities, in the section order of `getEntities` (no target
    /// across a section border is missed, nothing out of range is hurt): the first cushion sits
    /// in section x = 1 and the second in x = 0, so the one in x = 0 is hit and drops first.
    #[test]
    fn explosion_hits_only_in_range_entities_in_section_order() {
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
            (drops[0] - 14.5).abs() < 1.0 && (drops[1] - 17.5).abs() < 1.0,
            "应按段顺序依次掉物，实际顺序 {drops:?}"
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

/// 一张表、一遍处理：点燃的 TNT、下落方块和箭被推，物品照 `shouldAffectBlocklikeEntities`
/// 和 `mobGriefing` 判断，载具躲开没有 `mobGriefing` 的生物爆炸，可转向投射物改主人，
/// 事件按表里的顺序发。
///
/// One list, one pass: primed TNT, falling blocks and arrows are pushed, items follow
/// `shouldAffectBlocklikeEntities` and `mobGriefing`, vehicles ignore a mob blast without
/// `mobGriefing`, redirectable projectiles change owner, and events follow the list order.
#[cfg(test)]
mod entity_pass_tests {
    use mc_bamboo_core::Direction;
    use mc_bamboo_data::{items, registries::entity_type};

    use super::*;
    use crate::{
        BlockTicks,
        entity::{Entity, EntityKind, mob::MobType},
        game_event::GameEvent,
        testing::TestLevel,
    };

    const CENTER: Vec3 = Vec3::new(0.5, 64.0, 0.5);

    fn stone_item(position: Vec3) -> Entity {
        Entity::ground_item(position, ItemStack::new(items::STONE, 1))
    }

    /// TNT 加农炮的推进：旁边点燃的 TNT 从脚底算方向（不抬眼高），2 格外推力
    /// `1 - 2/8 = 0.75` 全在 +x 上；下落方块和飞着的箭也被推，并各记一次受伤同步
    /// （`markHurt`）；插在地上的箭只记受伤同步，不动。
    ///
    /// TNT cannon propulsion: a nearby primed TNT aims from its feet (no eye height), so
    /// two blocks out it gets `1 - 2/8 = 0.75` straight along +x; falling blocks and flying
    /// arrows are pushed too and each mark hurt once; an arrow in the ground only marks hurt.
    #[test]
    fn blast_pushes_primed_tnt_falling_blocks_and_flying_arrows() {
        let mut level = TestLevel::new();
        let mut ticks = BlockTicks::new();
        let mut world = World::new(&mut level, &mut ticks);
        let tnt = world.spawn_tnt(BlockPos::new(2, 64, 0), None);
        let sand = world.spawn_falling_block(BlockPos::new(0, 64, 2), BlockState(blocks::SAND));
        let flying = world.spawn_entity(Entity::arrow(Vec3::new(-1.5, 64.0, 0.5)));
        let mut stuck = Entity::arrow(Vec3::new(0.5, 64.0, -1.5));
        if let EntityKind::Arrow(arrow) = &mut stuck.kind {
            arrow.in_ground = true;
        }
        let stuck = world.spawn_entity(stuck);
        let snapshot = |world: &World, uid| world.entity(uid).expect("still listed");
        let before: Vec<Entity> = [tnt, sand, flying, stuck]
            .iter()
            .map(|&uid| snapshot(&world, uid))
            .collect();
        blast_entities_for_test(&mut world, CENTER, 4.0, false, true);
        let after: Vec<Entity> = [tnt, sand, flying, stuck]
            .iter()
            .map(|&uid| snapshot(&world, uid))
            .collect();

        let push = after[0].delta.subtract(before[0].delta);
        assert!((push.x - 0.75).abs() < 1e-12, "{push:?}");
        assert_eq!(
            (push.y, push.z),
            (0.0, 0.0),
            "a primed TNT aims from its feet"
        );
        assert_eq!(after[0].outside_sync.pushed, 1);
        assert_eq!(
            after[0].outside_sync.hurt, 0,
            "PrimedTnt.hurtServer does not mark hurt"
        );
        for index in [1, 2] {
            assert_ne!(after[index].delta, before[index].delta);
            assert_eq!(after[index].outside_sync.pushed, 1);
            assert_eq!(after[index].outside_sync.hurt, 1);
        }
        assert_eq!(
            after[3].delta, before[3].delta,
            "an arrow in the ground stays put"
        );
        assert_eq!(after[3].outside_sync.pushed, 0);
        assert_eq!(after[3].outside_sync.hurt, 1);
    }

    /// `ItemEntity.ignoreExplosion`：风弹爆炸从不碰物品；生物爆炸在 `mobGriefing` 关着时
    /// 也不碰（不掉血、不推、不发 `ENTITY_DAMAGE`），开着时打中并以生物为来源发事件。
    ///
    /// `ItemEntity.ignoreExplosion`: a wind charge never touches items; a mob blast leaves
    /// them alone without `mobGriefing` (no damage, push or `ENTITY_DAMAGE`), and with it
    /// hits them and posts the event with the mob as its source.
    #[test]
    fn items_ignore_wind_charges_and_mob_blasts_without_griefing() {
        for griefing in [true, false] {
            let mut level = TestLevel::new();
            level.rules.mob_griefing = griefing;
            level.enable_game_event_log();
            let mut ticks = BlockTicks::new();
            let (creeper, item, before, after) = {
                let mut world = World::new(&mut level, &mut ticks);
                let creeper = world.spawn_entity(Entity::by_mob_type(MobType::Creeper, CENTER));
                let item = world.spawn_entity(stone_item(Vec3::new(1.5, 64.0, 0.5)));
                let before = world.entity(item).expect("spawned");
                world.explode_wind_charge(
                    Vec3::new(0.5, 64.5, 0.5),
                    1.2,
                    1.22,
                    0,
                    entity_type::WIND_CHARGE,
                    false,
                    ExplosionStyle::WindCharge,
                    false,
                );
                assert_eq!(
                    world.entity(item).map(|item| item.delta),
                    Some(before.delta)
                );
                let source = world.entity(creeper).expect("spawned").split().public;
                world.explode_mob(&source, CENTER, 3.0, None);
                (creeper, item, before, world.entity(item))
            };
            let damage: Vec<_> = level
                .take_game_event_log()
                .into_iter()
                .filter(|(event, _, _)| *event == GameEvent::EntityDamage)
                .map(|(_, at, context)| (at, context.source_entity))
                .collect();
            if griefing {
                assert!(after.is_none(), "the blast destroys the item");
                assert_eq!(damage, [(before.position, Some(creeper))]);
            } else {
                let after = after.expect("the item is ignored");
                assert_eq!(after.delta, before.delta);
                assert_eq!(
                    after.ground().map(|i| i.health),
                    before.ground().map(|i| i.health)
                );
                assert!(damage.is_empty(), "{damage:?}");
            }
            let _ = item;
        }
    }

    /// `VehicleEntity.ignoreExplosion`：间接来源是生物、`mobGriefing` 关着时船不理会爆炸。
    ///
    /// `VehicleEntity.ignoreExplosion`: a boat ignores a blast whose indirect source is a
    /// mob while `mobGriefing` is off.
    #[test]
    fn vehicles_ignore_mob_blasts_without_griefing() {
        for griefing in [true, false] {
            let mut level = TestLevel::new();
            level.rules.mob_griefing = griefing;
            let mut ticks = BlockTicks::new();
            let mut world = World::new(&mut level, &mut ticks);
            let creeper = world.spawn_entity(Entity::by_mob_type(MobType::Creeper, CENTER));
            let boat = world.spawn_entity(Entity::boat(
                entity_type::OAK_BOAT,
                Vec3::new(2.5, 64.0, 0.5),
            ));
            let before = world.entity(boat).expect("spawned");
            let source = world.entity(creeper).expect("spawned").split().public;
            world.explode_mob(&source, CENTER, 3.0, None);
            let after = world.entity(boat);
            if griefing {
                assert!(after.is_none_or(|boat| boat.delta != before.delta));
            } else {
                assert_eq!(after.map(|boat| boat.delta), Some(before.delta));
            }
        }
    }

    /// `REDIRECTABLE_PROJECTILE`：大火球被炸到改认伤害的 `getEntity()`（这里是苦力怕）做主人
    /// 并被推；风弹也改主人，但 `AbstractWindCharge.push` 什么都不做；小火球不改主人。
    ///
    /// `REDIRECTABLE_PROJECTILE`: a large fireball takes the damage's `getEntity()` (the
    /// creeper) as its owner and is pushed; a wind charge changes owner too but its `push`
    /// does nothing; a small fireball keeps its owner.
    #[test]
    fn blast_redirects_large_fireballs_and_wind_charges() {
        let mut level = TestLevel::new();
        let mut ticks = BlockTicks::new();
        let mut world = World::new(&mut level, &mut ticks);
        let creeper = world.spawn_entity(Entity::by_mob_type(MobType::Creeper, CENTER));
        let large = world.spawn_entity(Entity::new(
            EntityKind::LargeFireball(Box::default()),
            Vec3::new(2.5, 64.0, 0.5),
        ));
        let charge = world.spawn_entity(Entity::new(
            EntityKind::WindCharge(Box::default()),
            Vec3::new(-1.5, 64.0, 0.5),
        ));
        let small = world.spawn_entity(Entity::new(
            EntityKind::SmallFireball(Box::new(crate::entity::small_fireball::SmallFireball::new(
                &ItemStack::empty(),
            ))),
            Vec3::new(0.5, 64.0, 2.5),
        ));
        let creeper_uuid = world.entity(creeper).expect("spawned").uuid;
        let before_charge = world.entity(charge).expect("spawned").delta;
        let source = world.entity(creeper).expect("spawned").split().public;
        world.explode_mob(&source, CENTER, 3.0, None);
        let large = world.entity(large).expect("not hurt");
        let EntityKind::LargeFireball(fireball) = &large.kind else {
            unreachable!()
        };
        assert_eq!(fireball.core.owner, Some(creeper));
        assert_eq!(fireball.core.owner_uuid, Some(creeper_uuid));
        assert_ne!(large.delta, Vec3::default());
        let charge = world.entity(charge).expect("not hurt");
        let EntityKind::WindCharge(wind) = &charge.kind else {
            unreachable!()
        };
        assert_eq!(wind.owner, Some(creeper));
        assert_eq!(
            charge.delta, before_charge,
            "AbstractWindCharge.push does nothing"
        );
        let small = world.entity(small).expect("not hurt");
        let EntityKind::SmallFireball(fireball) = &small.kind else {
            unreachable!()
        };
        assert_eq!(fireball.owner, None);
        assert_ne!(small.delta, Vec3::default());
    }

    /// 事件按表里（段顺序）的顺序发，不再先处理物品：物品在段 (-1, 4, 0)，排在段 (0, 4, 0)
    /// 里先生成的画前面，先 `ENTITY_DAMAGE`，画才 `ENTITY_DIE`。
    ///
    /// Events follow the list (section order) instead of items first: the item in section
    /// (-1, 4, 0) comes before the painting of section (0, 4, 0) despite spawning later, so it
    /// is hurt before the painting dies.
    #[test]
    fn blast_events_follow_the_list_order_across_kinds() {
        let mut level = TestLevel::new();
        level.enable_game_event_log();
        let mut ticks = BlockTicks::new();
        {
            let mut world = World::new(&mut level, &mut ticks);
            world.spawn_entity(Entity::painting(
                BlockPos::new(2, 64, 0),
                Direction::South,
                mc_bamboo_data::painting::DEFAULT_VARIANT,
            ));
            world.spawn_entity(stone_item(Vec3::new(-1.5, 64.0, 0.5)));
            blast_entities_for_test(&mut world, CENTER, 4.0, false, true);
        }
        let events: Vec<GameEvent> = level
            .take_game_event_log()
            .into_iter()
            .map(|(event, _, _)| event)
            .filter(|event| matches!(event, GameEvent::EntityDie | GameEvent::EntityDamage))
            .collect();
        assert_eq!(events, [GameEvent::EntityDamage, GameEvent::EntityDie]);
    }

    #[test]
    fn combat_section_order_paints_before_a_later_player() {
        let mut level = TestLevel::new();
        level.player_order = u64::MAX;
        level
            .players
            .push(crate::entity::mob::throttle::test_player(
                3,
                Vec3::new(2.0, 64.0, 1.5),
            ));
        let mut ticks = BlockTicks::new();
        let mut world = World::new(&mut level, &mut ticks);
        world.spawn_entity(Entity::painting(
            BlockPos::new(3, 64, 1),
            Direction::South,
            mc_bamboo_data::painting::DEFAULT_VARIANT,
        ));
        blast_entities_for_test(&mut world, Vec3::new(1.0, 64.0, 1.0), 4.0, false, true);
        let effects = world.drain_effects();
        let painting = effects
            .iter()
            .position(|e| matches!(e, Effect::Sound { .. }))
            .unwrap();
        let player = effects
            .iter()
            .position(|e| matches!(e, Effect::HurtPlayer { target: 3, .. }))
            .unwrap();
        assert!(painting < player);
    }

    /// 玩家按所在段插进实体的段顺序：段 x = 0 里 uid 小的玩家排在画前面，段 x = 1 的玩家
    /// 虽然 uid 最小也排在最后；同一个 x 里 z 为负的段排在 z 为正的后面。
    ///
    /// Players are slotted into the entities' section order: in section x = 0 the player
    /// (lower uid) comes before the painting, while the player in section x = 1 comes last
    /// despite the lowest uid; within one x a negative-z section sorts after a positive one.
    #[test]
    fn players_take_their_place_in_the_section_order() {
        let mut level = TestLevel::new();
        // 段 (1, 4, 0)、(0, 4, -1)、(0, 4, 0) 各一名玩家。
        // One player each in sections (1, 4, 0), (0, 4, -1) and (0, 4, 0).
        level
            .players
            .push(crate::entity::mob::throttle::test_player(
                0,
                Vec3::new(17.0, 64.0, 1.5),
            ));
        level
            .players
            .push(crate::entity::mob::throttle::test_player(
                1,
                Vec3::new(14.0, 64.0, -0.5),
            ));
        level
            .players
            .push(crate::entity::mob::throttle::test_player(
                2,
                Vec3::new(13.0, 64.0, 2.5),
            ));
        let mut ticks = BlockTicks::new();
        let effects = {
            let mut world = World::new(&mut level, &mut ticks);
            world.spawn_entity(Entity::painting(
                BlockPos::new(15, 64, 1),
                Direction::South,
                mc_bamboo_data::painting::DEFAULT_VARIANT,
            ));
            blast_entities_for_test(&mut world, Vec3::new(15.0, 64.0, 1.0), 4.0, false, true);
            world.drain_effects()
        };
        // 玩家挨炸在测试世界里记成 `HurtPlayer`，画被炸掉时放碎裂音效。按发生先后排。
        // A hurt player is recorded as `HurtPlayer` in the test level and the painting plays
        // its break sound. Ordered by when they happened.
        let order: Vec<String> = effects
            .iter()
            .filter_map(|effect| match effect {
                Effect::HurtPlayer { target, .. } => Some(format!("player {target}")),
                Effect::Sound { .. } => Some("painting".to_owned()),
                _ => None,
            })
            .collect();
        assert_eq!(
            order,
            ["player 2", "painting", "player 1", "player 0"],
            "段 (0,4,0) 的玩家、画，段 (0,4,-1)，段 (1,4,0)"
        );
    }
}
