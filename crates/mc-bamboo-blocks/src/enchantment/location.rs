//! 装备上的附魔随位置和时间跑的效果：官方 `EnchantmentHelper.runLocationChangedEffects`、
//! `tickEffects` 和 `stopLocationBasedEffects`，以及 `Enchantment` 里对应的三个方法。
//!
//! 正在生效的 `location_changed` 效果按（槽、附魔 ID、效果下标）记在穿戴者身上（官方
//! `LivingEntity.activeLocationDependentEnchantments`）。条件在位置上下文（`locationContext`，
//! 带 `ENCHANTMENT_ACTIVE`）或实体上下文（`entityContext`）里求值，`random_chance` 取
//! `level.random`。效果按定义一条条落到 [`LocationSite`] 上，条件和效果的取数交错进行，和
//! 官方一样。没有相关附魔时不分配、不取数。
//!
//! Effects of equipped enchantments that follow position and time: official
//! `EnchantmentHelper.runLocationChangedEffects`, `tickEffects` and `stopLocationBasedEffects`,
//! and the three matching `Enchantment` methods. Active `location_changed` effects are recorded
//! on the wearer by (slot, enchantment id, effect index), as official
//! `LivingEntity.activeLocationDependentEnchantments`. Conditions are tested in location context
//! (with `ENCHANTMENT_ACTIVE`) or entity context, `random_chance` drawing from `level.random`.
//! Effects land on a [`LocationSite`] one by one, condition and effect draws interleaved as in
//! vanilla. Without relevant enchantments nothing allocates or draws.

use mc_bamboo_core::{BlockPos, Vec3};
use mc_bamboo_data::enchantment::{
    AttributeOperation, BlockCheck, Conditional, EntityEffect, EntityTarget, FloatProvider,
    HolderSet, Particle, PositionSource, StateSource, VelocitySource,
};
use mc_bamboo_data::variant::SoundRef;
use mc_bamboo_protocol::{item::ItemStack, packet::play::EquipmentSlot};

use super::eval::{self, EntityFacts, Facts, WorldFacts};
use crate::entity::mob::damage::{for_each_enchantment, matching_slot};
use crate::state::BlockState;

/// 一条正在生效的效果。 / One active effect.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Active {
    slot: EquipmentSlot,
    enchantment: i32,
    effect: u16,
}

/// 穿戴者身上正在生效的 `location_changed` 效果，按生效的先后排。
///
/// The wearer's active `location_changed` effects, in activation order.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ActiveLocationEffects {
    entries: Vec<Active>,
}

impl ActiveLocationEffects {
    /// 一条都没有。 / None at all.
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// 全部忘掉（死亡、重生时实体换了一个）。 / Forget all (a new entity after death or respawn).
    pub fn clear(&mut self) {
        self.entries.clear();
    }

    fn contains(&self, active: Active) -> bool {
        self.entries.contains(&active)
    }

    fn remove(&mut self, active: Active) -> bool {
        match self.entries.iter().position(|entry| *entry == active) {
            Some(index) => {
                self.entries.remove(index);
                true
            }
            None => false,
        }
    }
}

/// `replace_disk` 要换的圆盘。
///
/// The disk `replace_disk` replaces.
#[derive(Debug, Clone, Copy)]
pub struct Disk<'a> {
    /// `BlockPos.containing(position).offset(offset)`。
    pub origin: BlockPos,
    /// 穿戴者的精确位置，`distToCenterSqr` 的水平圆心。
    pub center: Vec3,
    pub radius: i32,
    pub height: i32,
    /// 缺省时每格都通过。 / Every cell passes when absent.
    pub predicate: Option<&'a BlockCheck>,
    pub state: BlockState,
    pub game_event: Option<crate::game_event::GameEvent>,
}

/// 附魔效果落地的穿戴者和它所在的世界。
///
/// The wearer the effects land on, and its world.
pub trait LocationSite {
    /// 穿戴者在条件里的事实。 / The wearer's facts for conditions.
    fn wearer(&self) -> &dyn EntityFacts;
    /// 条件要的世界事实。 / World facts for conditions.
    fn world(&self) -> Option<&dyn WorldFacts>;
    /// `level.random.nextFloat()`，条件用。 / `level.random.nextFloat()`, for conditions.
    fn level_random_float(&mut self) -> f32;
    /// 穿戴者自己的随机源。 / The wearer's own random.
    fn next_float(&mut self) -> f32;
    fn next_double(&mut self) -> f64;
    fn next_gaussian(&mut self) -> f64;
    fn next_int(&mut self, bound: i32) -> i32;
    /// `getBbWidth`、`getBbHeight`。
    fn bounding_size(&self) -> (f32, f32);
    /// `Entity.isSilent`。
    fn silent(&self) -> bool;

    /// `AttributeInstance.addTransientModifier`。
    fn add_modifier(
        &mut self,
        attribute: i32,
        id: String,
        amount: f64,
        operation: AttributeOperation,
    );
    /// `AttributeInstance.removeModifier`。
    fn remove_modifier(&mut self, attribute: i32, id: String);
    /// `ChangeItemDamage.apply`：`hurtAndBreak` 这个槽里的物品。
    fn damage_item(&mut self, slot: EquipmentSlot, amount: i32);
    /// `ReplaceDisk.apply`。
    fn replace_disk(&mut self, disk: &Disk<'_>);
    /// `ReplaceBlock.apply`：谓词缺省通过。
    fn replace_block(
        &mut self,
        pos: BlockPos,
        predicate: Option<&BlockCheck>,
        state: BlockState,
        game_event: Option<crate::game_event::GameEvent>,
    );
    /// `SetBlockProperties.apply`：改出来和原来一样就不写。
    fn set_block_properties(
        &mut self,
        pos: BlockPos,
        properties: &[(String, String)],
        game_event: Option<crate::game_event::GameEvent>,
    );
    /// `ServerLevel.sendParticles(particle, x, y, z, 0, vx, vy, vz, speed)`。
    fn particles(&mut self, particle: &Particle, position: Vec3, velocity: [f64; 3], speed: f32);
    /// `level.playSound(null, x, y, z, sound, entity.getSoundSource(), volume, pitch)`。
    fn play_sound(&mut self, sound: &SoundRef, position: Vec3, volume: f32, pitch: f32);
    /// `Entity.igniteForTicks`。
    fn ignite(&mut self, _ticks: i32) {}
    /// `LivingEntity.addEffect`。
    fn add_effect(&mut self, _effect: i32, _duration: i32, _amplifier: i32) {}
    /// `SummonEntityEffect.apply`：在 `position` 生成 `entities` 里的一种。
    fn summon(&mut self, _entities: &HolderSet, _join_team: bool, _position: Vec3) {}
}

/// 装备上带 `select` 效果、槽位对得上的附魔（槽、ID、等级），按官方 `EquipmentSlot.VALUES`
/// 和组件顺序。没有时不分配。
///
/// The enchantments on equipment whose `select` effects are non-empty and whose slots match
/// (slot, id, level), in official `EquipmentSlot.VALUES` and component order. Allocates nothing
/// when there are none.
pub fn equipped<'a>(
    equipment: impl IntoIterator<Item = (EquipmentSlot, &'a ItemStack)>,
    select: impl Fn(&mc_bamboo_data::enchantment::Effects) -> &[Conditional<EntityEffect>],
) -> Vec<(EquipmentSlot, i32, i32)> {
    let mut out = Vec::new();
    super::with_table(|table| {
        for (slot, stack) in equipment {
            for_each_enchantment(stack, |id, level| {
                if let Some(definition) = table.get(id)
                    && !select(&definition.effects).is_empty()
                    && matching_slot(definition, slot)
                {
                    out.push((slot, id, level));
                }
            });
        }
    });
    out
}

/// 位置 / 实体上下文。 / Location or entity context.
struct Context<'a> {
    site: &'a mut dyn LocationSite,
    active: Option<bool>,
}

impl Facts for Context<'_> {
    fn entity(&self, target: EntityTarget) -> Option<&dyn EntityFacts> {
        (target == EntityTarget::This).then(|| self.site.wearer())
    }
    fn origin(&self) -> Option<[f64; 3]> {
        Some(self.site.wearer().position())
    }
    fn enchantment_active(&self) -> Option<bool> {
        self.active
    }
    fn world(&self) -> Option<&dyn WorldFacts> {
        self.site.world()
    }
    fn random_float(&mut self) -> f32 {
        self.site.level_random_float()
    }
}

fn wearer_position(site: &dyn LocationSite) -> Vec3 {
    let [x, y, z] = site.wearer().position();
    Vec3::new(x, y, z)
}

/// 官方 `EnchantmentHelper.runLocationChangedEffects(level, entity)` 的一件装备一个附魔：
/// `enchants` 由 [`equipped`] 按 `location_changed` 挑出来。
///
/// Official `EnchantmentHelper.runLocationChangedEffects(level, entity)` over `enchants`, which
/// [`equipped`] picks by `location_changed`.
pub fn run_location_changed(
    enchants: &[(EquipmentSlot, i32, i32)],
    active: &mut ActiveLocationEffects,
    site: &mut dyn LocationSite,
) {
    for &(slot, id, level) in enchants {
        super::with_enchantment(id, |definition| {
            for (index, effect) in definition.effects.location_changed.iter().enumerate() {
                let key = Active {
                    slot,
                    enchantment: id,
                    effect: index as u16,
                };
                let was_active = active.contains(key);
                let matches = effect.requirements.as_ref().is_none_or(|condition| {
                    let mut facts = Context {
                        site: &mut *site,
                        active: Some(was_active),
                    };
                    eval::test(condition, level, &mut facts)
                });
                if matches {
                    if !was_active {
                        active.entries.push(key);
                    }
                    on_changed_block(&effect.effect, level, slot, !was_active, site);
                } else if active.remove(key) {
                    on_deactivated(&effect.effect, slot, &mut |attribute, id| {
                        site.remove_modifier(attribute, id);
                    });
                }
            }
        });
    }
}

/// 一个槽里还生效的效果按生效先后全部撤掉（官方 `stopLocationBasedEffects`：旧物品换下或者用坏）。
/// 撤效果只会去掉属性修饰符，交给 `remove(属性, ID)`。
///
/// Deactivate every effect still active in a slot, in activation order (official
/// `stopLocationBasedEffects`: the old item was swapped out or broke). Deactivation only removes
/// attribute modifiers, handed to `remove(attribute, id)`.
pub fn stop_slot(
    slot: EquipmentSlot,
    active: &mut ActiveLocationEffects,
    remove: &mut dyn FnMut(i32, String),
) {
    let mut index = 0;
    while index < active.entries.len() {
        let entry = active.entries[index];
        if entry.slot != slot {
            index += 1;
            continue;
        }
        active.entries.remove(index);
        super::with_enchantment(entry.enchantment, |definition| {
            if let Some(effect) = definition
                .effects
                .location_changed
                .get(usize::from(entry.effect))
            {
                on_deactivated(&effect.effect, slot, remove);
            }
        });
    }
}

/// 官方 `EnchantmentHelper.tickEffects`：`enchants` 由 [`equipped`] 按 `tick` 挑出来。
///
/// Official `EnchantmentHelper.tickEffects` over `enchants`, which [`equipped`] picks by `tick`.
pub fn tick_effects(enchants: &[(EquipmentSlot, i32, i32)], site: &mut dyn LocationSite) {
    for &(slot, id, level) in enchants {
        super::with_enchantment(id, |definition| {
            for effect in &definition.effects.tick {
                let matches = effect.requirements.as_ref().is_none_or(|condition| {
                    let mut facts = Context {
                        site: &mut *site,
                        active: None,
                    };
                    eval::test(condition, level, &mut facts)
                });
                if matches {
                    let position = wearer_position(site);
                    apply(&effect.effect, level, slot, position, site);
                }
            }
        });
    }
}

/// `EnchantmentLocationBasedEffect.onChangedBlock`：属性只在刚生效时加；实体效果每次都跑。
///
/// `EnchantmentLocationBasedEffect.onChangedBlock`: attributes only on activation; entity effects
/// every time.
fn on_changed_block(
    effect: &EntityEffect,
    level: i32,
    slot: EquipmentSlot,
    fresh: bool,
    site: &mut dyn LocationSite,
) {
    match effect {
        EntityEffect::Attribute(attribute) => {
            if fresh {
                site.add_modifier(
                    attribute.attribute,
                    slot_id(&attribute.id, slot),
                    f64::from(attribute.amount.calculate(level)),
                    attribute.operation,
                );
            }
        }
        EntityEffect::AllOf(parts) => {
            for part in parts {
                on_changed_block(part, level, slot, fresh, site);
            }
        }
        other => {
            let position = wearer_position(site);
            apply(other, level, slot, position, site);
        }
    }
}

/// `EnchantmentLocationBasedEffect.onDeactivated`：只有属性要撤。
/// `EnchantmentLocationBasedEffect.onDeactivated`: only attributes undo anything.
fn on_deactivated(effect: &EntityEffect, slot: EquipmentSlot, remove: &mut dyn FnMut(i32, String)) {
    match effect {
        EntityEffect::Attribute(attribute) => {
            remove(attribute.attribute, slot_id(&attribute.id, slot));
        }
        EntityEffect::AllOf(parts) => {
            for part in parts {
                on_deactivated(part, slot, remove);
            }
        }
        _ => {}
    }
}

/// `EnchantmentAttributeEffect.idForSlot`：`id/槽名`。
fn slot_id(id: &str, slot: EquipmentSlot) -> String {
    format!("{id}/{}", crate::entity::mob::equipment::slot_name(slot))
}

/// `EnchantmentEntityEffect.apply(level, enchantmentLevel, item, entity, position)`。
fn apply(
    effect: &EntityEffect,
    level: i32,
    slot: EquipmentSlot,
    position: Vec3,
    site: &mut dyn LocationSite,
) {
    match effect {
        EntityEffect::AllOf(parts) => {
            for part in parts {
                apply(part, level, slot, position, site);
            }
        }
        // 属性作为实体效果跑时（`tick` 里）官方什么也不做：它只有位置效果的那一面。
        // As an entity effect (under `tick`) an attribute does nothing: it only has the
        // location-effect side.
        EntityEffect::Attribute(_) => {}
        EntityEffect::ChangeItemDamage(amount) => {
            site.damage_item(slot, amount.calculate(level) as i32);
        }
        EntityEffect::ReplaceDisk {
            radius,
            height,
            offset,
            predicate,
            block_state,
            trigger_game_event,
        } => {
            let StateSource::Simple(state) = block_state;
            site.replace_disk(&Disk {
                origin: containing_offset(position, *offset),
                center: position,
                radius: radius.calculate(level) as i32,
                height: height.calculate(level) as i32,
                predicate: predicate.as_ref(),
                state: BlockState(*state),
                game_event: trigger_game_event.as_deref().and_then(game_event),
            });
        }
        EntityEffect::ReplaceBlock {
            offset,
            predicate,
            block_state,
            trigger_game_event,
        } => {
            let StateSource::Simple(state) = block_state;
            site.replace_block(
                containing_offset(position, *offset),
                predicate.as_ref(),
                BlockState(*state),
                trigger_game_event.as_deref().and_then(game_event),
            );
        }
        EntityEffect::SetBlockProperties {
            properties,
            offset,
            trigger_game_event,
        } => site.set_block_properties(
            containing_offset(position, *offset),
            properties,
            trigger_game_event.as_deref().and_then(game_event),
        ),
        EntityEffect::SpawnParticles {
            particle,
            horizontal_position,
            vertical_position,
            horizontal_velocity,
            vertical_velocity,
            speed,
        } => {
            // `SpawnParticlesEffect.apply`：参数按 x、y、z 位置，x、y、z 速度，速度大小的顺序
            // 从穿戴者的随机源取。
            // `SpawnParticlesEffect.apply`: x, y, z positions, then x, y, z velocities, then the
            // speed, drawn from the wearer's random in that order.
            let (width, height) = site.bounding_size();
            let [mx, my, mz] = site.wearer().movement();
            let x = coordinate(horizontal_position, position.x, position.x, width, site);
            let y = coordinate(
                vertical_position,
                position.y,
                position.y + f64::from(height / 2.0),
                height,
                site,
            );
            let z = coordinate(horizontal_position, position.z, position.z, width, site);
            let vx = velocity(horizontal_velocity, mx, site);
            let vy = velocity(vertical_velocity, my, site);
            let vz = velocity(horizontal_velocity, mz, site);
            let speed = sample(speed, site);
            site.particles(particle, Vec3::new(x, y, z), [vx, vy, vz], speed);
        }
        EntityEffect::PlaySound {
            sounds,
            volume,
            pitch,
        } => {
            // `PlaySoundEffect.apply`：静音不播；按等级挑，音量、音高依次从穿戴者的随机源取。
            // `PlaySoundEffect.apply`: nothing when silent; picked by level, volume then pitch
            // drawn from the wearer's random.
            if sounds.is_empty() || site.silent() {
                return;
            }
            let index = level.saturating_sub(1).clamp(0, sounds.len() as i32 - 1) as usize;
            let volume = sample(volume, site);
            let pitch = sample(pitch, site);
            site.play_sound(&sounds[index], position, volume, pitch);
        }
        EntityEffect::Ignite(duration) => {
            site.ignite((duration.calculate(level) * 20.0).floor() as i32);
        }
        EntityEffect::ApplyMobEffect {
            effects,
            min_duration,
            max_duration,
            min_amplifier,
            max_amplifier,
        } => {
            // `ApplyMobEffect.apply`：穿戴者的随机源依次挑效果、时长、等级。
            // `ApplyMobEffect.apply`: the wearer's random picks the effect, the duration, then
            // the amplifier.
            let Some(mob_effect) =
                effects.random_element("minecraft:mob_effect", |bound| site.next_int(bound))
            else {
                return;
            };
            let seconds = crate::entity::post_attack::random_between(
                site.next_float(),
                min_duration.calculate(level),
                max_duration.calculate(level),
            );
            let amplifier = crate::entity::post_attack::random_between(
                site.next_float(),
                min_amplifier.calculate(level),
                max_amplifier.calculate(level),
            );
            site.add_effect(
                mob_effect,
                (seconds * 20.0).round() as i32,
                amplifier.round().max(0.0) as i32,
            );
        }
        EntityEffect::SummonEntity {
            entities,
            join_team,
        } => site.summon(entities, *join_team, position),
        _ => {}
    }
}

/// `SpawnParticlesEffect.PositionSource.getCoordinate`：`entity_position` 取 `current`，
/// `in_bounding_box` 取 `center + (nextDouble − 0.5) × size × scale`，再加 `offset`。
fn coordinate(
    source: &PositionSource,
    current: f64,
    center: f64,
    size: f32,
    site: &mut dyn LocationSite,
) -> f64 {
    let base = if source.in_bounding_box {
        center + (site.next_double() - 0.5) * f64::from(size * source.scale)
    } else {
        current
    };
    base + f64::from(source.offset)
}

/// `SpawnParticlesEffect.VelocitySource.getVelocity`：`movement × movement_scale + base.sample`。
fn velocity(source: &VelocitySource, movement: f64, site: &mut dyn LocationSite) -> f64 {
    movement * f64::from(source.movement_scale) + f64::from(sample(&source.base, site))
}

/// 官方 `FloatProvider.sample`，从穿戴者的随机源取。
/// Official `FloatProvider.sample` from the wearer's random.
fn sample(provider: &FloatProvider, site: &mut dyn LocationSite) -> f32 {
    match *provider {
        FloatProvider::Constant(value) => value,
        FloatProvider::Uniform {
            min_inclusive,
            max_exclusive,
        } => site.next_float() * (max_exclusive - min_inclusive) + min_inclusive,
        FloatProvider::ClampedNormal {
            mean,
            deviation,
            min,
            max,
        } => {
            let normal = mean + site.next_gaussian() as f32 * deviation;
            mc_bamboo_core::mth::clamp_f32(normal, min, max)
        }
        FloatProvider::Trapezoid { min, max, plateau } => {
            let range = max - min;
            let half = (range - plateau) / 2.0;
            let start = range - half;
            let first = site.next_float();
            let second = site.next_float();
            min + first * start + second * half
        }
    }
}

/// `BlockPos.containing(position).offset(offset)`，整数加法按官方回绕。
fn containing_offset(position: Vec3, offset: [i32; 3]) -> BlockPos {
    let at = BlockPos::containing(position);
    BlockPos::new(
        at.x.wrapping_add(offset[0]),
        at.y.wrapping_add(offset[1]),
        at.z.wrapping_add(offset[2]),
    )
}

fn game_event(name: &str) -> Option<crate::game_event::GameEvent> {
    crate::game_event::GameEvent::from_name(name)
}

/// 方块谓词读世界的地方。 / Where block predicates read the world.
pub trait BlockQuery {
    fn state(&self, pos: BlockPos) -> BlockState;
    /// `unobstructed`：这一格没有挡方块放置的实体。
    fn unobstructed(&self, pos: BlockPos) -> bool;
    /// `!isOutsideBuildHeight(y)`。
    fn inside_build_height(&self, y: i32) -> bool;
}

/// 官方世界生成 `BlockPredicate.test(level, pos)`。
///
/// Official worldgen `BlockPredicate.test(level, pos)`.
pub fn block_check(check: &BlockCheck, pos: BlockPos, query: &dyn BlockQuery) -> bool {
    let at = |offset: &[i32; 3]| {
        BlockPos::new(
            pos.x.wrapping_add(offset[0]),
            pos.y.wrapping_add(offset[1]),
            pos.z.wrapping_add(offset[2]),
        )
    };
    match check {
        BlockCheck::MatchingBlockTag { offset, tag } => {
            let state = query.state(at(offset));
            mc_bamboo_data::in_tag("minecraft:block", tag, state.block_id() as i32)
        }
        BlockCheck::MatchingBlocks { offset, blocks } => {
            blocks.contains("minecraft:block", query.state(at(offset)).block_id() as i32)
        }
        BlockCheck::MatchingFluids { offset, fluids } => {
            fluids.contains("minecraft:fluid", query.state(at(offset)).fluid().fluid())
        }
        BlockCheck::Unobstructed { offset } => query.unobstructed(at(offset)),
        BlockCheck::Solid { offset } => query.state(at(offset)).is_solid(),
        BlockCheck::Replaceable { offset } => query.state(at(offset)).is_replaceable(),
        BlockCheck::InsideWorldBounds { offset } => query.inside_build_height(at(offset).y),
        BlockCheck::AllOf(terms) => terms.iter().all(|term| block_check(term, pos, query)),
        BlockCheck::AnyOf(terms) => terms.iter().any(|term| block_check(term, pos, query)),
        BlockCheck::Not(term) => !block_check(term, pos, query),
        BlockCheck::True => true,
        BlockCheck::Unsupported(_) => false,
    }
}

/// `ReplaceDisk.apply` 的格子：`betweenClosed(origin + (−r, 0, −r), origin + (r, min(h − 1, 0), r))`
/// （x 最快，其次 y，最后 z），留下 `distToCenterSqr(center.x, y + 0.5, center.z) < r²` 且 `test`
/// 通过的格子。`r²` 按 Java 的 `int` 乘法回绕。
///
/// The cells of `ReplaceDisk.apply`: `betweenClosed(origin + (−r, 0, −r), origin + (r,
/// min(h − 1, 0), r))` (x fastest, then y, then z), keeping those with `distToCenterSqr(center.x,
/// y + 0.5, center.z) < r²` that pass `test`. `r²` wraps like Java `int` multiplication.
pub fn disk_cells(disk: &Disk<'_>, mut test: impl FnMut(BlockPos) -> bool) -> Vec<BlockPos> {
    let r = disk.radius;
    let corner = |dx: i32, dy: i32, dz: i32| {
        [
            disk.origin.x.wrapping_add(dx),
            disk.origin.y.wrapping_add(dy),
            disk.origin.z.wrapping_add(dz),
        ]
    };
    let from = corner(r.wrapping_neg(), 0, r.wrapping_neg());
    let to = corner(r, disk.height.wrapping_sub(1).min(0), r);
    let lo = |axis: usize| i64::from(from[axis].min(to[axis]));
    let hi = |axis: usize| i64::from(from[axis].max(to[axis]));
    let r2 = f64::from(r.wrapping_mul(r));
    let mut out = Vec::new();
    for z in lo(2)..=hi(2) {
        for y in lo(1)..=hi(1) {
            for x in lo(0)..=hi(0) {
                let dx = x as f64 + 0.5 - disk.center.x;
                let dz = z as f64 + 0.5 - disk.center.z;
                if dx * dx + dz * dz >= r2 {
                    continue;
                }
                let pos = BlockPos::new(x as i32, y as i32, z as i32);
                if test(pos) {
                    out.push(pos);
                }
            }
        }
    }
    out
}

/// `BlockItemStateProperties.apply(state)`：逐项按名字改属性，方块没有这个属性或值读不出来时
/// 跳过这一项。
///
/// `BlockItemStateProperties.apply(state)`: set each named property, skipping names the block
/// lacks and values that do not parse.
pub fn apply_block_properties(state: BlockState, properties: &[(String, String)]) -> BlockState {
    properties.iter().fold(state, |state, (name, value)| {
        state.try_with_text(name, value).unwrap_or(state)
    })
}
