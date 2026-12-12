//! 生物侧把 [`crate::enchantment::location`] 接进一刻：跨格、换装备、每刻 tick，以及把效果落到
//! 属性表、世界方块和命令上。
//!
//! Mob-side wiring of [`crate::enchantment::location`] into a tick: block changes, equipment
//! changes and per-tick effects, plus landing effects on attributes, world blocks and commands.
//! Without relevant enchantments every entry point is a no-op (no allocation, no RNG draws, no
//! state or packet changes), so existing scenes keep their random streams.

use mc_bamboo_core::{BlockPos, Vec3};
use mc_bamboo_data::enchantment::{AttributeOperation, BlockCheck, HolderSet, Particle};
use mc_bamboo_data::variant::SoundRef;
use mc_bamboo_protocol::packet::play::EquipmentSlot;

use crate::{
    enchantment::{
        eval::{EntityFacts, WorldFacts},
        location::{self, ActiveLocationEffects, BlockQuery, Disk, LocationSite},
    },
    entity::{
        Entity,
        ctx::{BlockView, Command, EntityCtx},
    },
    shape::Aabb,
    state::BlockState,
};

use super::{Mob, MobEvent, attributes::Modifier, attributes::Operation, equipment};

/// 生物在条件里的事实（官方 `THIS_ENTITY`），在这一次求值开始时取下来。
///
/// The mob's facts for conditions (official `THIS_ENTITY`), taken when the evaluation starts.
struct MobFacts {
    entity_type: i32,
    position: [f64; 3],
    on_ground: bool,
    on_fire: bool,
    sprinting: bool,
    baby: bool,
    in_water: bool,
    fall_flying: bool,
    movement: [f64; 3],
    fall_distance: f64,
    on_pos: [i32; 3],
    below: [i32; 3],
    tick_count: i32,
    has_vehicle: bool,
}

impl MobFacts {
    fn of(me: &Entity, mob: &Mob, view: &dyn BlockView) -> Self {
        let block = |pos: BlockPos| [pos.x, pos.y, pos.z];
        Self {
            entity_type: me.kind.entity_type(),
            position: [me.position.x, me.position.y, me.position.z],
            on_ground: me.on_ground,
            on_fire: me.remaining_fire_ticks > 0,
            sprinting: mob.sprinting,
            baby: mob.is_baby(),
            in_water: me.in_water,
            fall_flying: mob.fall_flying,
            // 非玩家的 `getKnownMovement` 就是 `getDeltaMovement`。
            // A non-player's `getKnownMovement` is its `getDeltaMovement`.
            movement: [me.delta.x, me.delta.y, me.delta.z],
            fall_distance: me.fall_distance,
            on_pos: block(me.on_pos(view, 0.2)),
            below: block(me.on_pos(view, 0.500001)),
            tick_count: me.tick_count,
            has_vehicle: me.vehicle.is_some(),
        }
    }
}

impl EntityFacts for MobFacts {
    fn entity_type(&self) -> i32 {
        self.entity_type
    }
    fn position(&self) -> [f64; 3] {
        self.position
    }
    fn on_ground(&self) -> bool {
        self.on_ground
    }
    fn on_fire(&self) -> bool {
        self.on_fire
    }
    fn sprinting(&self) -> bool {
        self.sprinting
    }
    fn baby(&self) -> bool {
        self.baby
    }
    fn in_water(&self) -> bool {
        self.in_water
    }
    fn fall_flying(&self) -> bool {
        self.fall_flying
    }
    fn movement(&self) -> [f64; 3] {
        self.movement
    }
    fn fall_distance(&self) -> f64 {
        self.fall_distance
    }
    fn on_pos(&self) -> [i32; 3] {
        self.on_pos
    }
    fn block_below_affecting_movement(&self) -> [i32; 3] {
        self.below
    }
    fn tick_count(&self) -> i32 {
        self.tick_count
    }
    fn has_vehicle(&self) -> bool {
        self.has_vehicle
    }
}

/// 效果落在这只生物和它所在的世界上。
///
/// Effects land on this mob and its world.
struct MobSite<'a, 'c> {
    me: &'a mut Entity,
    mob: &'a mut Mob,
    ctx: &'a mut (dyn EntityCtx + 'c),
    facts: MobFacts,
    /// 这一遍里用坏的装备槽，跑完再撤它们的效果。
    /// Slots whose item broke during this pass; their effects are stopped afterwards.
    broken: Vec<EquipmentSlot>,
}

impl<'a, 'c> MobSite<'a, 'c> {
    fn new(me: &'a mut Entity, mob: &'a mut Mob, ctx: &'a mut (dyn EntityCtx + 'c)) -> Self {
        let facts = MobFacts::of(me, mob, ctx.blocks());
        Self {
            me,
            mob,
            ctx,
            facts,
            broken: Vec::new(),
        }
    }
}

impl WorldFacts for MobSite<'_, '_> {
    fn block(&self, pos: [i32; 3]) -> BlockState {
        self.ctx
            .blocks()
            .block_state(BlockPos::new(pos[0], pos[1], pos[2]))
    }
    fn can_see_sky(&self, pos: [i32; 3]) -> bool {
        self.ctx
            .blocks()
            .can_see_sky(BlockPos::new(pos[0], pos[1], pos[2]))
    }
    fn raining(&self) -> bool {
        self.ctx.blocks().is_raining()
    }
    fn thundering(&self) -> bool {
        self.ctx.blocks().is_thundering()
    }
}

/// 读世界判方块谓词：方块状态、实体挡格、建筑高度。
/// Block predicates read the world: block states, entities in the cell, build height.
struct MobBlocks<'a, 'c>(&'a (dyn EntityCtx + 'c));

impl BlockQuery for MobBlocks<'_, '_> {
    fn state(&self, pos: BlockPos) -> BlockState {
        self.0.blocks().block_state(pos)
    }
    fn unobstructed(&self, pos: BlockPos) -> bool {
        let cell = Aabb::new(
            f64::from(pos.x),
            f64::from(pos.y),
            f64::from(pos.z),
            f64::from(pos.x.saturating_add(1)),
            f64::from(pos.y.saturating_add(1)),
            f64::from(pos.z.saturating_add(1)),
        );
        let mut blocked = false;
        self.0.for_each_other_in(cell, &mut |public| {
            if public.bounding_box().intersects(cell) {
                blocked = true;
            }
        });
        !blocked
    }
    fn inside_build_height(&self, y: i32) -> bool {
        let view = self.0.blocks();
        y >= view.min_y() && y <= view.max_y()
    }
}

impl LocationSite for MobSite<'_, '_> {
    fn wearer(&self) -> &dyn EntityFacts {
        &self.facts
    }
    fn world(&self) -> Option<&dyn WorldFacts> {
        Some(self)
    }
    fn level_random_float(&mut self) -> f32 {
        // `random_chance` 用官方 `level.getRandom()`；只有精确模式有世界随机源。
        // `random_chance` uses vanilla `level.getRandom()`; only precise mode has it.
        self.ctx.blocks().level_random_float()
    }
    fn next_float(&mut self) -> f32 {
        self.me.random.next_float()
    }
    fn next_double(&mut self) -> f64 {
        self.me.random.next_double()
    }
    fn next_gaussian(&mut self) -> f64 {
        self.me.random.next_gaussian()
    }
    fn next_int(&mut self, bound: i32) -> i32 {
        self.me.random.next_int_bounded(bound)
    }
    fn bounding_size(&self) -> (f32, f32) {
        self.me.kind.dimensions()
    }
    fn silent(&self) -> bool {
        self.mob.silent
    }
    fn add_modifier(
        &mut self,
        attribute: i32,
        id: String,
        amount: f64,
        operation: AttributeOperation,
    ) {
        if let Some(instance) = self.mob.attributes.instance(attribute) {
            // `addTransientModifier` 不会重复加同一个 ID。
            // `addTransientModifier` never adds the same id twice.
            if instance.modifiers.iter().any(|modifier| modifier.id == id) {
                return;
            }
            instance.modifiers.push(Modifier {
                id,
                amount,
                operation: operation_of(operation),
                permanent: false,
            });
            instance.touch_sync();
        }
    }
    fn remove_modifier(&mut self, attribute: i32, id: String) {
        if let Some(instance) = self.mob.attributes.instance(attribute) {
            instance.remove_modifier(&id);
            instance.touch_sync();
        }
    }
    fn damage_item(&mut self, slot: EquipmentSlot, amount: i32) {
        if hurt_item(self.mob, self.ctx, slot, amount) {
            self.broken.push(slot);
        }
    }
    fn replace_disk(&mut self, disk: &Disk<'_>) {
        // 谓词在算阶段读世界，写方块和发事件交给命令。
        // Predicates read the world now; writes and events go through a command.
        let query = MobBlocks(&*self.ctx);
        let cells = location::disk_cells(disk, |pos| {
            disk.predicate
                .is_none_or(|predicate| location::block_check(predicate, pos, &query))
        });
        if !cells.is_empty() {
            self.ctx.emit(
                Command::EnchantmentReplaceCells {
                    cells,
                    state: disk.state,
                    game_event: disk.game_event,
                },
                self.me,
            );
        }
    }
    fn replace_block(
        &mut self,
        pos: BlockPos,
        predicate: Option<&BlockCheck>,
        state: BlockState,
        game_event: Option<crate::game_event::GameEvent>,
    ) {
        let query = MobBlocks(&*self.ctx);
        if predicate.is_none_or(|predicate| location::block_check(predicate, pos, &query)) {
            self.ctx.emit(
                Command::EnchantmentSetBlock {
                    pos,
                    state,
                    game_event,
                },
                self.me,
            );
        }
    }
    fn set_block_properties(
        &mut self,
        pos: BlockPos,
        properties: &[(String, String)],
        game_event: Option<crate::game_event::GameEvent>,
    ) {
        let old = self.ctx.blocks().block_state(pos);
        let state = location::apply_block_properties(old, properties);
        if state != old {
            self.ctx.emit(
                Command::EnchantmentSetBlock {
                    pos,
                    state,
                    game_event,
                },
                self.me,
            );
        }
    }
    fn particles(&mut self, particle: &Particle, position: Vec3, velocity: [f64; 3], speed: f32) {
        self.ctx.emit(
            Command::EnchantmentParticles {
                particle: particle.clone(),
                position,
                velocity: Vec3::new(velocity[0], velocity[1], velocity[2]),
                speed,
            },
            self.me,
        );
    }
    fn play_sound(&mut self, sound: &SoundRef, position: Vec3, volume: f32, pitch: f32) {
        let source = if self.mob.mob_type.sound_is_hostile() {
            mc_bamboo_data::sounds::HOSTILE
        } else {
            mc_bamboo_data::sounds::NEUTRAL
        };
        self.ctx.emit(
            Command::EnchantmentSound {
                sound: sound.clone(),
                position,
                source,
                volume,
                pitch,
            },
            self.me,
        );
    }
    fn ignite(&mut self, ticks: i32) {
        if ticks > self.me.remaining_fire_ticks {
            self.me.remaining_fire_ticks = ticks;
        }
    }
    fn add_effect(&mut self, effect: i32, duration: i32, amplifier: i32) {
        let instance = super::effects::EffectInstance::with_amplifier(effect, duration, amplifier);
        super::living::add_effect(self.mob, instance);
    }
    fn summon(&mut self, entities: &HolderSet, join_team: bool, position: Vec3) {
        self.ctx.emit(
            Command::EnchantmentSummon {
                entities: entities.clone(),
                join_team,
                position,
            },
            self.me,
        );
    }
}

fn operation_of(operation: AttributeOperation) -> Operation {
    match operation {
        AttributeOperation::AddValue => Operation::AddValue,
        AttributeOperation::AddMultipliedBase => Operation::AddMultipliedBase,
        AttributeOperation::AddMultipliedTotal => Operation::AddMultipliedTotal,
    }
}

/// 生物这一刻装备上带 `location_changed` 效果的附魔。
fn location_enchants(mob: &Mob) -> Vec<(EquipmentSlot, i32, i32)> {
    location::equipped(
        equipment::SLOTS
            .iter()
            .map(|&slot| (slot, mob.equipment.get(slot))),
        |effects| &effects.location_changed,
    )
}

/// 跑一遍效果：正在生效的表先拿出来，跑完把用坏的槽撤掉再放回去。
///
/// Run one pass: take the active table out, stop broken slots afterwards, then put it back.
fn with_site(
    me: &mut Entity,
    mob: &mut Mob,
    ctx: &mut dyn EntityCtx,
    run: impl FnOnce(&mut ActiveLocationEffects, &mut MobSite<'_, '_>),
) {
    let mut active = std::mem::take(&mut mob.active_location_effects);
    {
        let mut site = MobSite::new(me, mob, ctx);
        run(&mut active, &mut site);
        let broken = std::mem::take(&mut site.broken);
        for slot in broken {
            location::stop_slot(slot, &mut active, &mut |attribute, id| {
                site.remove_modifier(attribute, id);
            });
        }
    }
    mob.active_location_effects = active;
}

/// 撤掉一个槽里还生效的 location 效果（物品已经不在了）。
///
/// Stop the location effects still active in a slot (the item is gone).
pub fn stop_slot(mob: &mut Mob, slot: EquipmentSlot) {
    if mob.active_location_effects.is_empty() {
        return;
    }
    let mut active = std::mem::take(&mut mob.active_location_effects);
    location::stop_slot(slot, &mut active, &mut |attribute, id| {
        if let Some(instance) = mob.attributes.instance(attribute) {
            instance.remove_modifier(&id);
            instance.touch_sync();
        }
    });
    mob.active_location_effects = active;
}

/// `LivingEntity.onChangedBlock` → `EnchantmentHelper.runLocationChangedEffects`（全装备）。
///
/// `LivingEntity.onChangedBlock` → `EnchantmentHelper.runLocationChangedEffects`.
pub fn run_location(me: &mut Entity, mob: &mut Mob, ctx: &mut dyn EntityCtx) {
    let enchants = location_enchants(mob);
    if enchants.is_empty() && mob.active_location_effects.is_empty() {
        return;
    }
    with_site(me, mob, ctx, |active, site| {
        location::run_location_changed(&enchants, active, site);
    });
}

/// `LivingEntity.baseTick` 开头的 `EnchantmentHelper.tickEffects`（TICK 组件）。
///
/// `EnchantmentHelper.tickEffects` at the head of `LivingEntity.baseTick`.
pub fn tick(me: &mut Entity, mob: &mut Mob, ctx: &mut dyn EntityCtx) {
    let enchants = location::equipped(
        equipment::SLOTS
            .iter()
            .map(|&slot| (slot, mob.equipment.get(slot))),
        |effects| &effects.tick,
    );
    if enchants.is_empty() {
        return;
    }
    with_site(me, mob, ctx, |_, site| {
        location::tick_effects(&enchants, site);
    });
}

/// `LivingEntity.collectEquipmentChanges` 的附魔部分：换了物品的槽先撤掉旧物品的 location
/// 效果，再对新物品立即跑一次（不等跨格）。
///
/// The enchantment part of `LivingEntity.collectEquipmentChanges`: for a changed slot, stop the
/// old item's location effects, then run the new item's at once (without waiting for a block
/// change).
pub fn reequip(me: &mut Entity, mob: &mut Mob, ctx: &mut dyn EntityCtx, changed: &[EquipmentSlot]) {
    for &slot in changed {
        let enchants = location::equipped(
            std::iter::once((slot, mob.equipment.get(slot))),
            |effects| &effects.location_changed,
        );
        if enchants.is_empty() && mob.active_location_effects.is_empty() {
            continue;
        }
        with_site(me, mob, ctx, |active, site| {
            location::stop_slot(slot, active, &mut |attribute, id| {
                site.remove_modifier(attribute, id);
            });
            location::run_location_changed(&enchants, active, site);
        });
    }
}

/// `hurtAndBreak`：用坏时广播破损事件、撤掉这件的属性修饰符，返回用坏了没有。
///
/// `hurtAndBreak`: on break, broadcast the break event and remove the item's attribute
/// modifiers; returns whether it broke.
fn hurt_item(mob: &mut Mob, ctx: &mut dyn EntityCtx, slot: EquipmentSlot, amount: i32) -> bool {
    let before = mob.equipment.get(slot).clone();
    let mut broke = false;
    {
        let view = ctx.blocks();
        mob.equipment.edit(slot, |stack| {
            broke = view.hurt_mob_equipment(stack, amount);
        });
    }
    if broke {
        mob.events.push(MobEvent::EntityEvent {
            event: equipment::break_event(slot),
        });
        equipment::remove_stack_modifiers(&before, slot, &mut mob.attributes);
    }
    broke
}

/// 附魔效果之外扣装备耐久（`post_attack`、突进）；用坏时当场撤掉这件的 location 效果。
///
/// Damage equipment outside location effects (`post_attack`, lunge); on break, stop the item's
/// location effects at once.
pub(crate) fn damage_item(
    _me: &mut Entity,
    mob: &mut Mob,
    ctx: &mut dyn EntityCtx,
    slot: EquipmentSlot,
    amount: i32,
) {
    if hurt_item(mob, ctx, slot, amount) {
        stop_slot(mob, slot);
    }
}
