//! 生物转化：官方 `ConversionTracker`（受影响计时 → 转化计时）和 `Mob.convertTo` 的
//! `ConversionType.SINGLE`（新建目标实体、搬状态、丢掉原来那只）。
//!
//! 骷髅在细雪里变流浪者用它；僵尸溺水变溺尸在官方是同一个类，以后可以直接复用。
//! 计数全是相对值，没有绝对时刻，岛拆合时随实体行整行搬。
//!
//! Mob conversion: vanilla `ConversionTracker` (affliction timer, then conversion timer)
//! and the `ConversionType.SINGLE` branch of `Mob.convertTo` (create the target, move the
//! state over, discard the source).
//!
//! Skeletons freezing into strays use it; zombies drowning into drowned use the same
//! vanilla class and can reuse this module. All counters are relative, so the tracker
//! moves with the entity row on island splits and merges.

use mc_bamboo_core::Vec3;
use mc_bamboo_nbt::Tag;

use super::{Mob, MobType, brain::memory::MemoryType, equipment::SLOTS, living, spawn};
use crate::{
    archive::tag,
    entity::{
        Entity,
        ctx::{Command, EntityCtx},
    },
    world::World,
};

/// `Entity.addTag` 的上限。
///
/// The cap of `Entity.addTag`.
const MAX_ENTITY_TAGS: usize = 1024;

/// 一个 `ConversionTracker` 的可变状态。`converting` 是那一位同步元数据。
///
/// The mutable state of one `ConversionTracker`. `converting` is its synced boolean.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ConversionTracker {
    /// `afflictionTime`：连续受影响的刻数，不受影响时是 -1。
    pub affliction_time: i32,
    /// `conversionTime`：转化倒计时，减到负数时转化。
    pub conversion_time: i32,
    pub converting: bool,
}

impl ConversionTracker {
    /// `ConversionTracker.tick` 里 `isAlive() && !isNoAi()` 之后的部分。返回真表示这一刻
    /// 该 `doConversion`。
    ///
    /// The body of `ConversionTracker.tick` past the `isAlive() && !isNoAi()` guard.
    /// Returns true when `doConversion` is due this tick.
    pub fn tick(&mut self, afflicted: bool, total_affliction: i32, total_conversion: i32) -> bool {
        if !afflicted {
            self.affliction_time = -1;
            self.converting = false;
            return false;
        }
        if self.converting {
            self.conversion_time -= 1;
            return self.conversion_time < 0;
        }
        self.affliction_time += 1;
        if self.affliction_time >= total_affliction {
            self.start(total_conversion);
        }
        false
    }

    /// `startConversion`。
    pub const fn start(&mut self, time: i32) {
        self.conversion_time = time;
        self.converting = true;
    }

    /// `addAdditionalSaveData`：不在转化 / 不受影响时两项各写 -1。
    ///
    /// `addAdditionalSaveData`: each entry is -1 when not converting / not afflicted.
    pub fn write(
        &self,
        out: &mut Vec<(String, Tag)>,
        conversion_key: &str,
        affliction_key: &str,
        afflicted: bool,
    ) {
        let conversion = if self.converting {
            self.conversion_time
        } else {
            -1
        };
        let affliction = if afflicted { self.affliction_time } else { -1 };
        out.push((conversion_key.to_owned(), Tag::Int(conversion)));
        out.push((affliction_key.to_owned(), Tag::Int(affliction)));
    }

    /// `readAdditionalSaveData`。
    pub fn read(&mut self, source: &Tag, conversion_key: &str, affliction_key: &str) {
        self.affliction_time = tag::int_or(source, affliction_key, 0);
        let conversion = tag::int_or(source, conversion_key, -1);
        if conversion == -1 {
            self.converting = false;
        } else {
            self.start(conversion);
        }
    }
}

/// `Skeleton.freezingTracker` 的参数：140 刻受冻、300 刻转化、世界事件 1048。
///
/// The `Skeleton.freezingTracker` parameters: 140 ticks afflicted, 300 converting, level
/// event 1048.
const FREEZE_TICKS: i32 = 140;
const STRAY_CONVERSION_TICKS: i32 = 300;
const SKELETON_CONVERTED_TO_STRAY: i32 = 1048;
pub(super) const STRAY_CONVERSION_KEY: &str = "StrayConversionTime";

/// 不发世界事件的转化（猪灵、疣猪兽转化只播自己的音效，没有 `levelEvent`）。
///
/// A conversion without a level event (piglins and hoglins only play their own sound).
pub(super) const NO_LEVEL_EVENT: i32 = -1;
pub(super) const FREEZING_KEY: &str = "FreezingTime";

/// `Skeleton.tick` 开头的 `freezingTracker.tick()`。`isInPowderSnow` 是上一刻方块效果留下
/// 的值（`baseTick` 还没清）。到点时 `convertTo`：和平难度下 `EntityType.create` 返回空，
/// 什么都不发生；否则造出流浪者，自己 `discard`，这一刻剩下的 `baseTick` 照跑、`aiStep` 不跑。
///
/// The `freezingTracker.tick()` at the head of `Skeleton.tick`. `isInPowderSnow` still holds
/// last tick's block effect. When due, `convertTo` does nothing in peaceful (`EntityType.create`
/// returns null); otherwise the stray is created and the skeleton discards itself, with the
/// rest of `baseTick` still running and `aiStep` skipped.
pub(super) fn tick_freezing(me: &mut Entity, mob: &mut Mob, ctx: &mut dyn EntityCtx) {
    if !living::is_alive(me, mob) || mob.no_ai {
        return;
    }
    let due = mob
        .freeze_conversion
        .tick(mob.in_powder_snow, FREEZE_TICKS, STRAY_CONVERSION_TICKS);
    if !due || ctx.blocks().difficulty() == 0 {
        return;
    }
    convert_and_discard(
        me,
        mob,
        ctx,
        MobType::Stray,
        SKELETON_CONVERTED_TO_STRAY,
        false,
    );
}

/// 生成监听能拒绝替身；两条驱动原有的命令顺序保持不变。
/// A spawn veto preserves the source and all of its links.
pub(super) fn convert_and_discard(
    me: &mut Entity,
    mob: &Mob,
    ctx: &mut dyn EntityCtx,
    to: MobType,
    level_event: i32,
    zombie_attributes: bool,
) -> bool {
    if crate::entity::hooks::active(crate::entity::hooks::SPAWN) {
        let mut admitted = false;
        ctx.with_world(&mut |world| {
            admitted = apply_convert(me, mob, to, level_event, zombie_attributes, world)
        });
        if !admitted {
            return false;
        }
    } else {
        ctx.emit(
            Command::ConvertMob {
                from: Box::new(mob.clone()),
                to,
                level_event,
                zombie_attributes,
            },
            me,
        );
    }
    me.discard_with_reason(crate::entity::hooks::RemoveReason::Conversion);
    true
}

/// 改动乘骑关系之前检查并保留新 UUID。 / Reserve a replacement before transferring any links.
pub(super) fn reserve_replacement(world: &World, source: &mut Entity, entity: &mut Entity) -> bool {
    use crate::entity::hooks::{EntityEvent, SPAWN, SpawnReason, Subject};
    let hooks = world.level().entity_hooks();
    if hooks.mask & SPAWN == 0 {
        return true;
    }
    if hooks.notify(
        Subject::of(entity, entity.kind.entity_type()),
        EntityEvent::Spawn(SpawnReason::Conversion),
    ) || !world.level().entities_table().claim_entity(entity)
    {
        // 并行算阶段已预记原行离场。拒绝替身时撤销标记，保留原槽和关系。
        // Undo the provisional discard from compute, keeping the original slot and links.
        if source.removal_reason == crate::entity::hooks::RemoveReason::Conversion {
            source.removed = false;
            source.removal_reason = crate::entity::hooks::RemoveReason::Other;
        }
        return false;
    }
    entity.uuid_reserved = true;
    true
}

/// 目标成功进表才复制源数据。死亡分裂可能有多个目标。
/// Copy the source compound only after admission. A death split can have several targets.
pub(super) fn add_replacement(world: &mut World, source: i32, entity: Entity) -> i32 {
    let uid = world
        .add_prepared_entity_with_reason(entity, crate::entity::hooks::SpawnReason::Conversion);
    let store = world.level().entities_table();
    if let Some(values) = store.persistent_data().get(&source)
        && store.spawn_was_accepted(uid)
    {
        let values = values.clone();
        world
            .entities_mut()
            .entities_table_mut()
            .persistent_data_mut()
            .insert(uid, values);
    }
    uid
}

/// 落地 [`crate::entity::ctx::Command::ConvertMob`]：`Mob.convertTo(type,
/// ConversionParams.single(mob, true, true), afterConversion)`。原来那只由发起的 tick
/// 自己 `discard`；这里造新的一只、搬状态、放进世界，再发转化音效的世界事件。
///
/// Lands [`crate::entity::ctx::Command::ConvertMob`]: `Mob.convertTo(type,
/// ConversionParams.single(mob, true, true), afterConversion)`. The source discards itself
/// in its tick; this creates the target, moves the state, adds it to the world and then
/// plays the conversion level event.
pub(crate) fn apply_convert(
    me: &mut Entity,
    from: &Mob,
    to: MobType,
    level_event: i32,
    zombie_attributes: bool,
    world: &mut World,
) -> bool {
    // `EntityType.create`：构造函数取种子、UUID 和朝向，和 `/summon` 同一条路。
    // `EntityType.create`: the constructor draws the seed, UUID and facing as `/summon` does.
    let mut entity = world.prepare_entity(Entity::by_mob_type(to, Vec3::default()));
    let cure = from.mob_type == MobType::ZombieVillager && to == MobType::Villager;
    copy_single(
        me,
        from,
        &mut entity,
        ConversionParams {
            keep_equipment: !cure,
            preserve_can_pick_up_loot: !cure && from.mob_type != MobType::Hoglin,
        },
    );
    if !reserve_replacement(world, me, &mut entity) {
        return false;
    }
    transfer_single_links(world, me, &mut entity);
    // `ZombieVillager.finishConversion`：`getPlayerByUUID(conversionStarter)` 是在线玩家才
    // 发进度和 `ZOMBIE_VILLAGER_CURED` 声望。
    // `ZombieVillager.finishConversion`: the advancement and the `ZOMBIE_VILLAGER_CURED`
    // reputation only fire when `getPlayerByUUID(conversionStarter)` is an online player.
    let curer_online = cure
        && from.zombie_villager.conversion_player.is_some_and(|uuid| {
            let mut found = false;
            crate::entity::ctx::BlockView::for_each_player(&*world, &mut |player| {
                found |= player.uuid == Some(uuid);
            });
            found
        });
    let source = &*me;
    entity.with_mob(|me, mob| {
        // `ZombieVillager` 与 `Villager` 的互转：官方的 `AfterConversion` 把
        // `VillagerData` / `Gossips` / `Offers` / `Xp` 和 finalized 一起搬过去。
        //
        // `ZombieVillager` <-> `Villager` conversions: the official
        // `AfterConversion` carries `VillagerData`, `Gossips`, `Offers`, `Xp`
        // and the finalized flag over.
        if matches!(
            (from.mob_type, to),
            (super::MobType::Villager, super::MobType::ZombieVillager)
                | (super::MobType::ZombieVillager, super::MobType::Villager)
        ) {
            super::zombie_villager::copy_villager_state(from, mob);
        }
        if cure {
            if let Some(player) = from.zombie_villager.conversion_player {
                mob.events
                    .push(super::MobEvent::CuredZombieVillager { player });
                if curer_online {
                    mob.villager.on_reputation_event(
                        super::villager::ReputationEvent::ZombieVillagerCured,
                        player,
                    );
                }
            }
            // 治疗完成：新村民带 200 刻反胃；治疗者的进度事件由游戏层按
            // `ConversionPlayer` 发，声望在上面记进新村民的八卦。
            //
            // Cure complete: the new villager gets 200 ticks of nausea. The
            // player's advancement trigger is emitted by the game layer from
            // `ConversionPlayer`; the reputation went into the gossip above.
            super::zombie_villager::restore_cured_equipment(from, mob, world, source, me.position);
            super::zombie_villager::after_cure(me, mob);
        }
        // `Hoglin.finishConversion` 和 `AbstractPiglin.finishConversion` 的
        // `AfterConversion`：新的僵尸疣猪兽 / 僵尸猪灵带 200 刻反胃。
        // The `AfterConversion` of `Hoglin.finishConversion` and
        // `AbstractPiglin.finishConversion`: the new zoglin or zombified piglin gets 200
        // ticks of nausea.
        if (from.mob_type == MobType::Hoglin && to == MobType::Zoglin)
            || super::piglin::is_piglin(from.mob_type)
        {
            let _ = living::add_effect(
                mob,
                super::effects::EffectInstance::new(
                    mc_bamboo_data::registries::mob_effect::NAUSEA,
                    200,
                ),
            );
        }
    });
    if zombie_attributes {
        // 僵尸的 `postConversionStep`：`converted.handleAttributes(specialMultiplier,
        // CONVERSION)`，取新实体自己的随机源。
        //
        // The zombie `postConversionStep`: `converted.handleAttributes(specialMultiplier,
        // CONVERSION)` on the new entity's own random.
        let special = super::zombie_spawn::special_multiplier(
            crate::entity::ctx::BlockView::effective_difficulty(world, entity.block_position()),
        );
        entity.with_mob(|me, mob| {
            super::zombie_spawn::handle_attributes(mob, &mut me.random, special);
        });
    }
    // `Zombie.convertVillagerToZombieVillager` 的 `AfterConversion`：
    // `finalizeSpawn(CONVERSION, ZombieGroupData(false, true))`，然后按村民的
    // 数据覆盖职业 / 八卦 / 交易 / 经验。僵尸侧 `finalizeSpawn` 的随机数用
    // 世界随机源；Bamboo 在构造时已经取过实体的构造随机数，这里只补世界那一段。
    //
    // `Zombie.convertVillagerToZombieVillager`'s `AfterConversion`:
    // `finalizeSpawn(CONVERSION, ZombieGroupData(false, true))`, then the villager's
    // data overwrites profession / gossip / offers / XP.
    let infected = from.mob_type == MobType::Villager && to == MobType::ZombieVillager;
    if infected {
        let mut group = Some(super::spawn::SpawnGroup::Zombie(
            super::zombie_spawn::ZombieGroupData {
                is_baby: false,
                can_spawn_jockey: true,
            },
        ));
        super::zombie_spawn::finalize_spawn(
            world,
            to,
            &mut entity,
            super::spawn::SpawnReason::Conversion,
            &mut group,
        );
    }
    if from.mob_type == MobType::ZombieVillager && to == MobType::Villager {
        // 治疗完成：官方让新村民跑一次 `finalizeSpawn(CONVERSION, null)`，
        // 已 finalized 时只会给跟随距离加成和左撇子；这里只需把治疗者的
        // UUID 交给游戏层发进度触发器。
        //
        // Cure complete: vanilla runs `finalizeSpawn(CONVERSION, null)` on the
        // new villager; a finalized one only gets the follow-range bonus and
        // left-handedness. The game layer uses the starter UUID for the trigger.
    }
    let pos = entity.block_position();
    add_replacement(world, me.id, entity);
    if !from.silent && level_event != NO_LEVEL_EVENT {
        world.push_effect(crate::Effect::LevelEvent {
            event: level_event,
            pos,
            data: 0,
            except_initiator: false,
        });
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 受影响计数达到 140 时开始转化，倒计时从 300 减到 -1 时转化，离开细雪会中断。
    ///
    /// Conversion starts after 140 afflicted ticks and fires 301 ticks later when the
    /// countdown goes negative; leaving the affliction resets everything.
    #[test]
    fn tracker_follows_the_vanilla_counters() {
        let mut tracker = ConversionTracker::default();
        for _ in 0..139 {
            assert!(!tracker.tick(true, 140, 300));
            assert!(!tracker.converting);
        }
        assert!(!tracker.tick(true, 140, 300));
        assert!(tracker.converting);
        assert_eq!(tracker.conversion_time, 300);
        for _ in 0..300 {
            assert!(!tracker.tick(true, 140, 300));
        }
        assert!(tracker.tick(true, 140, 300));
        assert!(!tracker.tick(false, 140, 300));
        assert_eq!((tracker.affliction_time, tracker.converting), (-1, false));
    }

    #[test]
    fn submerged_husk_becomes_a_zombie_and_plays_1041() {
        use crate::{BlockState, BlockTicks, testing::TestLevel};
        use mc_bamboo_core::BlockPos;

        let mut level = TestLevel::new();
        for y in 64..=66 {
            level.set(
                BlockPos::new(0, y, 0),
                BlockState(mc_bamboo_data::blocks::WATER),
            );
        }
        let mut ticks = BlockTicks::default();
        let mut world = World::new(&mut level, &mut ticks);
        let mut husk = Entity::by_mob_type(MobType::Husk, Vec3::new(0.5, 64.0, 0.5));
        husk.with_mob(|_, mob| mob.drown_conversion.start(0));
        let id = world.spawn_entity(husk);
        let values = vec![("example:count".into(), Tag::Long(5))];
        world
            .entities_mut()
            .entities_table_mut()
            .persistent_data_mut()
            .insert(id, values.clone());
        world.tick_entities();
        assert_eq!(
            world
                .level()
                .entities_table()
                .persistent_data()
                .get(&(id + 1)),
            Some(&values)
        );
        assert!(
            !world
                .level()
                .entities_table()
                .persistent_data()
                .contains_key(&id)
        );
        assert!(world.entity(id).is_none());
        assert_eq!(
            world.entity(id + 1).unwrap().kind.mob().unwrap().mob_type,
            MobType::Zombie
        );
        assert!(
            world
                .into_effects()
                .iter()
                .any(|effect| matches!(effect, crate::Effect::LevelEvent { event: 1041, .. }))
        );
    }

    #[test]
    fn converting_hoglin_keeps_its_leash_and_sleeping_position() {
        use super::super::leash::{self, LeashDelayed};
        use crate::{BlockTicks, testing::TestLevel};

        let mut level = TestLevel::new();
        let mut ticks = BlockTicks::default();
        let mut world = World::new(&mut level, &mut ticks);
        let holder = world.spawn_entity(Entity::by_mob_type(MobType::Cow, Vec3::default()));
        let target = world.entity(holder).unwrap();
        let mut source = Entity::by_mob_type(MobType::Hoglin, Vec3::default());
        let bed = mc_bamboo_core::BlockPos::new(1, 64, 3);
        source.with_mob(|_, mob| {
            mob.villager.sleeping_pos = Some(bed);
            leash::set_leashed_to(mob, holder, LeashDelayed::Entity(target.uuid));
            mob.can_pick_up_loot = true;
        });
        apply_convert(
            &mut source.clone(),
            source.kind.mob().unwrap(),
            MobType::Zoglin,
            NO_LEVEL_EVENT,
            false,
            &mut world,
        );
        let result = world.entity(holder + 1).unwrap();
        let mob = result.kind.mob().unwrap();
        assert_eq!(leash::leash_holder(mob), Some(holder));
        assert_eq!(mob.villager.sleeping_pos, Some(bed));
        assert!(!mob.can_pick_up_loot);
    }

    #[test]
    fn freezing_skeleton_transfers_links_and_visible_fire_without_the_timer() {
        use super::super::leash::{self, LeashDelayed};

        let mut skeleton = Entity::by_mob_type(MobType::Skeleton, Vec3::default());
        let mut stray = Entity::by_mob_type(MobType::Stray, Vec3::default());
        let initial_fire = stray.remaining_fire_ticks;
        let bed = mc_bamboo_core::BlockPos::new(3, 64, 1);
        skeleton.remaining_fire_ticks = 80;
        skeleton.with_mob(|_, mob| {
            mob.villager.sleeping_pos = Some(bed);
            leash::set_leashed_to(mob, 7, LeashDelayed::Entity([1; 16]));
        });
        convert_single(
            &skeleton,
            &mut stray,
            ConversionParams {
                keep_equipment: true,
                preserve_can_pick_up_loot: true,
            },
        );
        let mob = stray.kind.mob().unwrap();
        assert_eq!(leash::leash_holder(mob), Some(7));
        assert_eq!(mob.villager.sleeping_pos, Some(bed));
        assert!(mob.visible_fire);
        assert_eq!(stray.remaining_fire_ticks, initial_fire);
    }

    #[test]
    fn tracker_nbt_uses_minus_one_for_idle_entries() {
        let mut out = Vec::new();
        let mut tracker = ConversionTracker::default();
        tracker.write(&mut out, "StrayConversionTime", "FreezingTime", false);
        assert_eq!(
            out,
            vec![
                ("StrayConversionTime".to_owned(), Tag::Int(-1)),
                ("FreezingTime".to_owned(), Tag::Int(-1)),
            ]
        );
        tracker.start(17);
        tracker.affliction_time = 140;
        let mut out = Vec::new();
        tracker.write(&mut out, "StrayConversionTime", "FreezingTime", true);
        let mut loaded = ConversionTracker::default();
        loaded.read(&Tag::Compound(out), "StrayConversionTime", "FreezingTime");
        assert_eq!(loaded, tracker);
    }
}

/// `ConversionParams.single(mob, keepEquipment, preserveCanPickUpLoot)` 的两个开关。
///
/// The two switches of `ConversionParams.single`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct ConversionParams {
    pub keep_equipment: bool,
    pub preserve_can_pick_up_loot: bool,
}

/// `ConversionType.SINGLE.convert`：`to` 已经构造好（ID、种子、UUID、朝向都取过），
/// 这里只抄状态。血量不抄，新生物是满血；`yHeadRot` 保留构造时抽的值。
///
/// `ConversionType.SINGLE.convert` onto an already constructed `to`. Health is not
/// copied, and `yHeadRot` keeps the constructor's draw.
pub(crate) fn convert_single(from: &Entity, to: &mut Entity, params: ConversionParams) {
    let Some(old) = from.kind.mob() else {
        return;
    };
    copy_single(from, old, to, params);
}

/// 为正在 tick 或已从表中取出的源实体复制单体转化状态。
/// Copy single-conversion state while the source mob may be checked out for its tick.
pub(super) fn copy_single(from: &Entity, old: &Mob, to: &mut Entity, params: ConversionParams) {
    spawn::snap_to(to, from.position, from.y_rot, old.x_rot);
    to.delta = from.delta;
    to.fall_distance = from.fall_distance;
    to.on_ground = from.on_ground;
    to.with_mob(|me, mob| {
        if params.keep_equipment {
            for slot in SLOTS {
                let stack = old.equipment.get(slot);
                if !stack.is_empty() {
                    mob.equipment.set(slot, stack.clone());
                    mob.equipment
                        .set_drop_chance(slot, old.equipment.drop_chance(slot));
                }
            }
        }
        mob.fall_flying = old.fall_flying;
        mob.last_hurt_by_player_memory_time = old.last_hurt_by_player_memory_time;
        mob.hurt_time = old.hurt_time;
        mob.y_body_rot = old.y_body_rot;
        if let Some(pos) = old.villager.sleeping_pos {
            mob.villager.sleeping_pos = Some(pos);
        }
        if let Some(leash) = &old.leash
            && let Some(holder) = leash.holder
        {
            super::leash::set_leashed_to(mob, holder, leash.attachment.clone());
        }
        convert_common(from, old, me, mob, params.preserve_can_pick_up_loot);
    });
}

/// 把首乘客从源实体摘下。表外的玩家在游戏层完成下车和重新挂接。
/// Detach the first rider. The game layer completes a player's dismount and remount.
pub(super) fn transfer_first_passenger(
    world: &mut World,
    source: &mut Entity,
    target: Option<&mut Entity>,
) {
    use crate::entity::{FIRST_ENTITY_ID, riding};

    let Some(&uid) = source.passengers.first() else {
        return;
    };
    source.passengers.remove_uid(uid);
    let player = uid < FIRST_ENTITY_ID;
    use crate::entity::hooks::{RideReason, Subject};
    let hooks = world.level().entity_hooks().clone();
    let accepts_mount = |to: &Entity| {
        !hooks.rejects_ride(
            || Subject::of(to, to.kind.entity_type()),
            uid,
            to.id,
            true,
            RideReason::Voluntary,
        )
    };
    let mount = if player {
        let Some(view) = world.level().player_view(uid) else {
            return;
        };
        !view.sneaking && target.as_deref().is_some_and(accepts_mount)
    } else {
        let mut linked = false;
        let mut boarded = false;
        world.with_entity_mut(uid, &mut |rider| {
            if rider.vehicle != Some(source.id) || rider.removed {
                return;
            }
            linked = true;
            hooks.rejects_ride(
                || Subject::of(rider, rider.kind.entity_type()),
                uid,
                source.id,
                false,
                RideReason::VehicleRemoved,
            );
            riding::dismount(rider, None);
            if let Some(to) = target.as_deref().filter(|to| accepts_mount(to)) {
                rider.boarding_cooldown = 0;
                rider.vehicle = Some(to.id);
                boarded = true;
            }
        });
        if !linked {
            return;
        }
        boarded
    };
    world.dismount_events(&[uid], source.position, true);
    if let Some(to) = target.filter(|_| mount) {
        riding::add_passenger(&mut to.passengers, uid, player);
        if player {
            world.push_effect(crate::Effect::TransferPlayerRide {
                player: uid,
                from: source.id,
                to: to.id,
            });
        }
        world.finish_vehicle_pickup(to.position, uid, to.id);
    } else if player {
        world
            .entities_mut()
            .entities_table_mut()
            .enqueue_ejected_player(uid);
    }
}

/// 源和目标均可在表外。处理骑乘关系后，再由调用方运行转化回调和登记新实体。
/// Both mobs can be checked out. Link their peers before the callback and insertion.
pub(super) fn transfer_single_links(world: &mut World, source: &mut Entity, target: &mut Entity) {
    use crate::{
        entity::{EntityKind, riding},
        game_event::GameEvent,
    };
    transfer_first_passenger(world, source, Some(target));
    world
        .entities_mut()
        .entities_table_mut()
        .record_team_conversion(source.uuid, vec![target.uuid]);
    let Some(vehicle) = source.vehicle.take() else {
        return;
    };
    let hooks = world.level().entity_hooks().clone();
    let mut detached = false;
    let mut boarded = false;
    let mut view = None;
    let mut at = Vec3::default();
    world.with_entity_mut(vehicle, &mut |v| {
        if v.removed || !v.passengers.contains(&source.id) {
            return;
        }
        hooks.rejects_ride(
            || crate::entity::hooks::Subject::of(source, source.kind.entity_type()),
            source.id,
            vehicle,
            false,
            crate::entity::hooks::RideReason::PassengerRemoved,
        );
        detached = true;
        v.passengers.remove_uid(source.id);
        at = v.position;
        if !riding::accepts_passengers(v.kind.entity_type()) {
            return;
        }
        let count = v.passengers.len();
        let accepts = match &v.kind {
            EntityKind::Boat(boat) => {
                !boat.eye_in_water && count < if boat.is_chest() { 1 } else { 2 }
            }
            EntityKind::Mob(m) => match m.mob_type {
                MobType::HappyGhast => super::happy_ghast::can_add_passenger(count),
                MobType::Camel | MobType::CamelHusk => count <= 2,
                MobType::Strider => {
                    count == 0 && !living::eye_in_fluid(m, mc_bamboo_data::tags::fluid_tags::LAVA)
                }
                _ => count == 0,
            },
            _ => count == 0,
        };
        if accepts
            && !hooks.rejects_ride(
                || crate::entity::hooks::Subject::of(target, target.kind.entity_type()),
                target.id,
                vehicle,
                true,
                crate::entity::hooks::RideReason::Voluntary,
            )
        {
            boarded = true;
            target.vehicle = Some(vehicle);
            riding::add_passenger(&mut v.passengers, target.id, false);
            view = riding::horse_mount_view(v);
        }
    });
    // `AbstractHorse.addPassenger`：转化出来的骑手转成马的视角。
    // `AbstractHorse.addPassenger`: the converted rider snaps to the horse's view.
    if let Some((y_rot, x_rot)) = view {
        riding::abs_snap_rotation_to(target, y_rot, x_rot);
    }
    if detached {
        source.boarding_cooldown = 60;
        world.game_event_with_entity(GameEvent::EntityDismount, at, Some(source.id), None);
    }
    if boarded
        && target
            .kind
            .mob()
            .and_then(super::leash::leash_holder)
            .is_some()
    {
        world.stop_riding_with_reason(target, crate::entity::hooks::RideReason::Other);
        world.game_event_with_entity(GameEvent::EntityDismount, at, Some(target.id), None);
    }
}

/// `ConversionType.convertCommon`。
///
/// `ConversionType.convertCommon`.
pub(super) fn convert_common(
    source: &Entity,
    old: &Mob,
    me: &mut Entity,
    mob: &mut Mob,
    preserve_can_pick_up_loot: bool,
) {
    mob.absorption = old.absorption;
    for effect in old.effects.entries() {
        living::add_effect(mob, effect);
    }
    // `if (oldMob.isBaby()) newMob.setBaby(true)`：小猪被劈成小僵尸猪灵。僵尸一支的幼年是
    // 同步标志，改完要按新尺寸刷新碰撞箱；动物之间下面直接抄年龄。
    // `if (oldMob.isBaby()) newMob.setBaby(true)`: a piglet becomes a baby zombified
    // piglin. The zombie-branch baby is a synced flag, so the box is refreshed to the new
    // size; animals copy the age just below.
    if old.is_baby() && mob.mob_type.uses_baby_metadata() {
        mob.set_zombie_baby(true);
        me.dimensions = mob.dimensions();
    }
    if old.is_baby() && mob.mob_type.is_ageable() {
        living::set_age(me, mob, mob.baby_start_age());
    }
    if old.mob_type.is_ageable() && mob.mob_type.is_ageable() {
        living::set_age(me, mob, old.age);
        mob.forced_age = old.forced_age;
        mob.forced_age_timer = old.forced_age_timer;
    }
    if let Some(anger) = old
        .brain
        .as_deref()
        .and_then(|b| b.memories.get(MemoryType::AngryAt))
        && let Some(brain) = &mut mob.brain
    {
        brain.memories.set(MemoryType::AngryAt, anger.clone());
    }
    if preserve_can_pick_up_loot {
        mob.can_pick_up_loot = old.can_pick_up_loot;
    }
    mob.left_handed = old.left_handed;
    mob.no_ai = old.no_ai;
    if old.persistence_required {
        mob.persistence_required = true;
    }
    mob.custom_name_visible = old.custom_name_visible;
    mob.visible_fire = living::is_on_fire(source.remaining_fire_ticks, old);
    mob.invulnerable = old.invulnerable;
    mob.invulnerable_time = old.invulnerable_time;
    mob.no_gravity = old.no_gravity;
    mob.portal_cooldown = old.portal_cooldown;
    mob.silent = old.silent;
    for tag in &old.tags {
        if mob.tags.len() < MAX_ENTITY_TAGS && !mob.tags.contains(tag) {
            mob.tags.push(tag.clone());
        }
    }
    // `COMPONENTS_TO_COPY`：`CUSTOM_NAME` 和 `CUSTOM_DATA`（存档里的 `data`）。
    // `COMPONENTS_TO_COPY`: `CUSTOM_NAME` and `CUSTOM_DATA` (the saved `data` key).
    if old.custom_name.is_some() {
        mob.custom_name = old.custom_name.clone();
    }
    if let Some(data) = old.passthrough.iter().find(|(key, _)| key == "data") {
        mob.passthrough.retain(|(key, _)| key != "data");
        mob.passthrough.push(data.clone());
    }
    if old.mob_type.is_zombie() && mob.mob_type.is_zombie() && old.can_break_doors {
        super::zombie_spawn::set_can_break_doors(mob, true);
    }
}

/// `Zombie.killedEntity` 里僵尸杀死村民的转化分支。
///
/// 官方在 `Monster.killedEntity` 之后判断：难度为 NORMAL 或 HARD、死者是 `Villager`
/// 且攻击者是僵尸时，NORMAL 先用僵尸自己的随机源 `nextBoolean()` 掷一次（为真就不转化），
/// HARD 必定，然后 `convertVillagerToZombieVillager` 生成僵尸村民；转化成功时
/// `killedEntity` 返回假，`LivingEntity.die` 跳过 `ENTITY_DIE`、掉落和凋灵玫瑰（调用方
/// `die_impl` 按返回值处理）。简单难度不转化、也不抽数。
/// 抽签已经在攻击者那一侧的 `doHurtTarget` 里完成，随 [`super::DamageSource`] 带过来。
///
/// The villager conversion branch of `Zombie.killedEntity`. Vanilla converts a villager
/// killed by a zombie on NORMAL (after the zombie's own `nextBoolean()` roll) or HARD;
/// EASY neither converts nor draws. A conversion makes `killedEntity` return false, so
/// `LivingEntity.die` skips `ENTITY_DIE`, the drops and the wither rose. The roll is made
/// on the attacker side in `doHurtTarget` and carried in [`super::DamageSource`].
pub(crate) fn zombie_killed_villager(
    me: &mut Entity,
    mob: &mut super::Mob,
    ctx: &mut dyn EntityCtx,
    source: &super::DamageSource,
) -> bool {
    let difficulty = crate::entity::ctx::BlockView::difficulty(ctx.blocks());
    if !matches!(difficulty, 2 | 3) || mob.mob_type != super::MobType::Villager {
        return false;
    }
    if !source.attacker_is_zombie {
        return false;
    }
    // `nextBoolean()` 为真直接返回，不转化也不生成。
    // A true `nextBoolean()` returns without converting.
    if source.villager_conversion_roll.is_some_and(|roll| roll) {
        return false;
    }
    if !convert_and_discard(me, mob, ctx, MobType::ZombieVillager, NO_LEVEL_EVENT, false) {
        return false;
    }
    // 感染事件由攻击者发出。近战时攻击者可能正在推进，三叉戟则要回查溺尸。
    // The attacker emits the infection event. A melee attacker may be ticking outside
    // the store, while a trident needs the drowned's position instead of its own.
    let mut silent = source.zombie_silent;
    let mut pos = source
        .position
        .map_or_else(|| me.block_position(), mc_bamboo_core::BlockPos::containing);
    if source.direct != source.attacker
        && let Some(uid) = source.attacker
    {
        ctx.with_other(uid, &mut |attacker| {
            if let crate::entity::KindPublic::Mob(mob) = &attacker.kind {
                silent = mob.silent;
                pos = mc_bamboo_core::BlockPos::containing(attacker.position);
            }
        });
    }
    if !silent {
        ctx.emit(
            Command::MobLevelEvent {
                event: super::zombie_villager::ZOMBIE_INFECTED_EVENT,
                pos,
                data: 0,
            },
            me,
        );
    }
    true
}
