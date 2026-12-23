//! 玩家侧的 `location_changed` / `tick` 附魔效果接线，效果和条件都按本世界的附魔定义求值
//! （[`mc_bamboo_blocks::enchantment::location`]）。
//!
//! 官方 `LivingEntity.baseTick` 开头跑 `EnchantmentHelper.tickEffects`，接着在 `baseTick` 里
//! 比较 `blockPosition()` 和 `lastPos`，变了就 `runLocationChangedEffects`；随后 `tick` 里的
//! `detectEquipmentUpdates` 对换了物品的槽先 `stopLocationBasedEffects`（旧物品），再对新物品
//! 立即 `runLocationChangedEffects`。玩家没有生物那样的单一 tick 函数，这一模块把这三处按
//! 顺序放进 [`tick`]，每刻由 `run_island_simulation` 在 `player_hurt::tick`（也就是
//! `entity_ticks` 自增）之前调用。
//!
//! 玩家属性表每刻整体重建临时修饰符，所以 `attribute` 效果挂上的修饰符记在
//! `Player::location_modifiers` 里，由 `player_attributes::transient_modifiers` 读取。没有
//! 相关附魔时本模块不分配、不取随机数、不写方块、不改属性。
//!
//! Player-side wiring of `location_changed` / `tick` enchantment effects; effects and conditions
//! follow the world's enchantment definitions ([`mc_bamboo_blocks::enchantment::location`]).
//! Vanilla runs `tickEffects` at the head of `baseTick`, then `runLocationChangedEffects` when
//! `blockPosition()` differs from `lastPos`; `detectEquipmentUpdates` later stops the old item's
//! effects in each changed slot and runs the new item's at once. Players have no single tick
//! function, so [`tick`] plays those three roles in that order. Attribute modifiers from
//! `attribute` effects live in `Player::location_modifiers` because the attribute table rebuilds
//! every tick. Without relevant enchantments this module allocates, draws and changes nothing.

use mc_bamboo_blocks::block_hooks::Cause;
use mc_bamboo_blocks::{
    Aabb, BlockState,
    enchantment::{
        eval::{EntityFacts, WorldFacts},
        location::{self, ActiveLocationEffects, BlockQuery, Disk, LocationSite},
    },
    entity::mob::{
        attributes::{Modifier, Operation},
        effects::EffectInstance,
        equipment::SLOTS,
    },
    world::World,
};
use mc_bamboo_core::{BlockPos, LightLayer, Vec3};
use mc_bamboo_data::enchantment::{AttributeOperation, BlockCheck, HolderSet, Particle};
use mc_bamboo_data::variant::SoundRef;
use mc_bamboo_protocol::{
    item::ItemStack,
    packet::play::{EquipmentSlot, GameMode},
};

use crate::{inbound::PlayerId, player::Player, region::Region};

/// 玩家在条件里的事实（官方 `THIS_ENTITY`），在这一次求值开始时取下来。
///
/// The player's facts for conditions (official `THIS_ENTITY`), taken when the evaluation starts.
struct PlayerFacts {
    position: [f64; 3],
    on_ground: bool,
    on_fire: bool,
    sneaking: bool,
    sprinting: bool,
    flying: bool,
    fall_flying: bool,
    movement: [f64; 3],
    fall_distance: f64,
    tick_count: i32,
    has_vehicle: bool,
    game_mode: &'static str,
    food_level: i32,
    saturation: f32,
}

impl PlayerFacts {
    fn of(player: &Player, tick_count: i32) -> Self {
        let position = player.position();
        let known = player.motion.known_movement;
        Self {
            position: [position.x, position.y, position.z],
            on_ground: player.on_ground,
            on_fire: player.environment.remaining_fire_ticks > 0,
            sneaking: player.sync.is_crouching(),
            sprinting: player.sync.is_sprinting(),
            flying: player.abilities().flying,
            fall_flying: player.sync.is_fall_flying(),
            movement: [known.x, known.y, known.z],
            fall_distance: player.motion.fall_distance,
            tick_count,
            has_vehicle: player.riding.vehicle.is_some(),
            game_mode: match player.game_mode {
                GameMode::Survival => "survival",
                GameMode::Creative => "creative",
                GameMode::Adventure => "adventure",
                GameMode::Spectator => "spectator",
            },
            food_level: player.health.food.food_level,
            saturation: player.health.food.saturation,
        }
    }
}

impl EntityFacts for PlayerFacts {
    fn entity_type(&self) -> i32 {
        mc_bamboo_data::registries::entity_type::PLAYER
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
    fn sneaking(&self) -> bool {
        self.sneaking
    }
    fn sprinting(&self) -> bool {
        self.sprinting
    }
    fn flying(&self) -> bool {
        self.flying
    }
    fn fall_flying(&self) -> bool {
        self.fall_flying
    }
    /// 玩家的 `getKnownMovement` 是客户端报来、服务端认可的那一段移动。
    /// A player's `getKnownMovement` is the last client movement the server accepted.
    fn movement(&self) -> [f64; 3] {
        self.movement
    }
    fn fall_distance(&self) -> f64 {
        self.fall_distance
    }
    fn tick_count(&self) -> i32 {
        self.tick_count
    }
    fn has_vehicle(&self) -> bool {
        self.has_vehicle
    }
    fn player(&self) -> Option<(&'static str, i32, f32)> {
        Some((self.game_mode, self.food_level, self.saturation))
    }
}

/// 效果落在这名玩家和本岛的世界上。
///
/// Effects land on this player and the island's world.
struct PlayerSite<'a> {
    region: &'a mut Region,
    id: PlayerId,
    facts: PlayerFacts,
    /// 这一遍里用坏的装备槽，跑完再撤它们的效果。
    /// Slots whose item broke during this pass; their effects are stopped afterwards.
    broken: Vec<EquipmentSlot>,
    /// 修饰符变了，跑完要重建属性表。 / Modifiers changed; rebuild attributes afterwards.
    rebuild: bool,
}

impl PlayerSite<'_> {
    fn player(&mut self) -> Option<&mut Player> {
        self.region.players.get_mut(&self.id).map(Box::as_mut)
    }

    /// 在本岛世界上做一件事，把产生的效果发出去。
    /// Do one thing in the island's world and send out the effects it produced.
    fn with_world(&mut self, run: impl FnOnce(&mut World<'_>)) {
        let effects = {
            let (mut level, ticks) = self.region.block_level();
            let mut world = World::new(&mut level, ticks);
            run(&mut world);
            world.into_effects()
        };
        crate::interaction::send_effects(self.region, Some(self.id), &effects);
    }
}

impl WorldFacts for PlayerSite<'_> {
    fn block(&self, pos: [i32; 3]) -> BlockState {
        BlockState(
            self.region
                .chunks
                .block(BlockPos::new(pos[0], pos[1], pos[2]))
                .unwrap_or(mc_bamboo_data::blocks::AIR),
        )
    }
    /// `BlockAndLightGetter.canSeeSky`：天空光亮度达到 15。
    /// `BlockAndLightGetter.canSeeSky`: the sky light level reaches 15.
    fn can_see_sky(&self, pos: [i32; 3]) -> bool {
        self.region
            .chunks
            .light_value(LightLayer::Sky, BlockPos::new(pos[0], pos[1], pos[2]))
            >= 15
    }
    fn raining(&self) -> bool {
        self.region.global.block_weather.is_raining()
    }
    fn thundering(&self) -> bool {
        self.region.global.block_weather.is_thundering()
    }
}

/// 方块谓词读本岛的方块、玩家和实体。
/// Block predicates read the island's blocks, players and entities.
struct RegionBlocks<'a>(&'a Region);

impl BlockQuery for RegionBlocks<'_> {
    fn state(&self, pos: BlockPos) -> BlockState {
        BlockState(
            self.0
                .chunks
                .block(pos)
                .unwrap_or(mc_bamboo_data::blocks::AIR),
        )
    }
    /// 官方 `unobstructed` 看的是挡方块放置的实体：活着的玩家（包括发出者自己）和实体表里的
    /// 实体。
    /// Official `unobstructed` checks entities that block building: living players (the wearer
    /// included) and the entities in the store.
    fn unobstructed(&self, pos: BlockPos) -> bool {
        let cell = Aabb::new(
            f64::from(pos.x),
            f64::from(pos.y),
            f64::from(pos.z),
            f64::from(pos.x.saturating_add(1)),
            f64::from(pos.y.saturating_add(1)),
            f64::from(pos.z.saturating_add(1)),
        );
        if self
            .0
            .players
            .values()
            .any(|other| !other.dead && other.bounding_box().intersects(cell))
        {
            return false;
        }
        let mut blocked = false;
        self.0.entities.for_each_in(cell, &mut |public| {
            if public.bounding_box().intersects(cell) {
                blocked = true;
            }
        });
        !blocked
    }
    fn inside_build_height(&self, y: i32) -> bool {
        let height = self.0.chunks.height();
        y >= height.min_y() && y < height.min_y().saturating_add(height.height())
    }
}

impl LocationSite for PlayerSite<'_> {
    fn wearer(&self) -> &dyn EntityFacts {
        &self.facts
    }
    fn world(&self) -> Option<&dyn WorldFacts> {
        Some(self)
    }
    fn level_random_float(&mut self) -> f32 {
        self.region.random.source().next_float()
    }
    fn next_float(&mut self) -> f32 {
        self.player()
            .map_or(0.0, |player| player.random.next_float())
    }
    fn next_double(&mut self) -> f64 {
        self.player()
            .map_or(0.0, |player| player.random.next_double())
    }
    fn next_gaussian(&mut self) -> f64 {
        self.player()
            .map_or(0.0, |player| player.random.next_gaussian())
    }
    fn next_int(&mut self, bound: i32) -> i32 {
        self.player()
            .map_or(0, |player| player.random.next_int_bounded(bound))
    }
    fn bounding_size(&self) -> (f32, f32) {
        self.region
            .players
            .get(&self.id)
            .map_or((0.6, 1.8), |player| {
                let bounds = player.bounding_box();
                (
                    (bounds.max_x - bounds.min_x) as f32,
                    (bounds.max_y - bounds.min_y) as f32,
                )
            })
    }
    fn silent(&self) -> bool {
        false
    }
    fn add_modifier(
        &mut self,
        attribute: i32,
        id: String,
        amount: f64,
        operation: AttributeOperation,
    ) {
        let Some(player) = self.player() else {
            return;
        };
        // `addTransientModifier` 不会重复加同一个 ID。
        // `addTransientModifier` never adds the same id twice.
        if player
            .location_modifiers
            .iter()
            .any(|(at, modifier)| *at == attribute && modifier.id == id)
        {
            return;
        }
        player.location_modifiers.push((
            attribute,
            Modifier {
                id,
                amount,
                operation: operation_of(operation),
                permanent: false,
            },
        ));
        self.rebuild = true;
    }
    fn remove_modifier(&mut self, attribute: i32, id: String) {
        if let Some(player) = self.player() {
            remove_location_modifier(player, attribute, &id);
            self.rebuild = true;
        }
    }
    fn damage_item(&mut self, slot: EquipmentSlot, amount: i32) {
        let id = self.id;
        {
            let mut parts = self.region.hurt_parts();
            crate::player_armor::hurt_slot_by_effect(&mut parts, id, slot, amount);
        }
        let broke = self.region.players.get(&id).is_some_and(|player| {
            player
                .inventory
                .equipment(slot)
                .is_none_or(ItemStack::is_empty)
        });
        if broke {
            self.broken.push(slot);
        }
    }
    fn replace_disk(&mut self, disk: &Disk<'_>) {
        let cells = {
            let query = RegionBlocks(self.region);
            location::disk_cells(disk, |pos| {
                disk.predicate
                    .is_none_or(|predicate| location::block_check(predicate, pos, &query))
            })
        };
        if cells.is_empty() {
            return;
        }
        let id = self.id;
        self.with_world(|world| {
            for pos in cells {
                // 插件的实体结冰事件（冰霜行者）可以逐格拒绝。
                // The plugin's entity block-form event (frost walker) may veto each cell.
                if !world.vetoes_entity_form(id.0, pos, disk.state)
                    && world.set_block_and_update(pos, disk.state)
                    && let Some(event) = disk.game_event
                {
                    world.game_event_at_block(event, pos, Some(id.0), None);
                }
            }
        });
    }
    fn replace_block(
        &mut self,
        pos: BlockPos,
        predicate: Option<&BlockCheck>,
        state: BlockState,
        game_event: Option<mc_bamboo_blocks::game_event::GameEvent>,
    ) {
        let passes = predicate.is_none_or(|predicate| {
            location::block_check(predicate, pos, &RegionBlocks(self.region))
        });
        if passes {
            edit_block(self.region, self.id, pos, game_event, state);
        }
    }
    fn set_block_properties(
        &mut self,
        pos: BlockPos,
        properties: &[(String, String)],
        game_event: Option<mc_bamboo_blocks::game_event::GameEvent>,
    ) {
        let old = RegionBlocks(self.region).state(pos);
        let state = location::apply_block_properties(old, properties);
        if state != old {
            edit_block(self.region, self.id, pos, game_event, state);
        }
    }
    fn particles(&mut self, particle: &Particle, position: Vec3, velocity: [f64; 3], speed: f32) {
        self.with_world(|world| {
            world.enchantment_particles(
                particle,
                position,
                Vec3::new(velocity[0], velocity[1], velocity[2]),
                speed,
            );
        });
    }
    fn play_sound(&mut self, sound: &SoundRef, position: Vec3, volume: f32, pitch: f32) {
        // 玩家的 `getSoundSource()` 是 `PLAYERS`。 / A player's `getSoundSource()` is `PLAYERS`.
        self.with_world(|world| {
            mc_bamboo_blocks::entity::weapon::play_effect_sound(
                world,
                position,
                sound,
                mc_bamboo_data::sounds::PLAYERS,
                volume,
                pitch,
            );
        });
    }
    fn ignite(&mut self, ticks: i32) {
        crate::player_environment::ignite_for_ticks(self.region, self.id, ticks);
    }
    fn add_effect(&mut self, effect: i32, duration: i32, amplifier: i32) {
        crate::player_effects::give(
            self.region,
            self.id,
            EffectInstance::with_amplifier(effect, duration, amplifier),
        );
    }
    fn summon(&mut self, entities: &HolderSet, join_team: bool, position: Vec3) {
        // 闪电记下穿戴者为 `cause`（官方 `SummonEntityEffect`：物品主人是 `ServerPlayer` 时）。
        // A bolt records the wearer as its `cause` (official `SummonEntityEffect`: when the item's
        // owner is a `ServerPlayer`).
        let cause = Some(self.id.0);
        let team_of = if join_team {
            self.region
                .players
                .get(&self.id)
                .map(|player| *player.uuid.as_bytes())
        } else {
            None
        };
        self.with_world(|world| {
            mc_bamboo_blocks::entity::weapon::summon_at(world, position, entities, cause, team_of);
        });
    }
}

fn operation_of(operation: AttributeOperation) -> Operation {
    match operation {
        AttributeOperation::AddValue => Operation::AddValue,
        AttributeOperation::AddMultipliedBase => Operation::AddMultipliedBase,
        AttributeOperation::AddMultipliedTotal => Operation::AddMultipliedTotal,
    }
}

/// 撤一个 location 修饰符：记录里去掉，属性表里当场也去掉（下一次重建前读到的值就对）。
///
/// Remove one location modifier: from the record and at once from the attribute table, so reads
/// before the next rebuild are right.
fn remove_location_modifier(player: &mut Player, attribute: i32, id: &str) {
    player
        .location_modifiers
        .retain(|(at, modifier)| !(*at == attribute && modifier.id == id));
    if let Some(instance) = player.attributes.instance(attribute) {
        instance.remove_modifier(id);
    }
}

/// 撤掉一个槽里还生效的 location 效果（物品用坏或者换下）。
///
/// Stop the location effects still active in a slot (the item broke or was swapped out).
/// 撤掉了修饰符时返回真。 / Returns true when a modifier went.
pub(crate) fn stop_slot(player: &mut Player, slot: EquipmentSlot) -> bool {
    if player.location_effects.is_empty() {
        return false;
    }
    let mut active = std::mem::take(&mut player.location_effects);
    let mut removed = false;
    location::stop_slot(slot, &mut active, &mut |attribute, id| {
        remove_location_modifier(player, attribute, &id);
        removed = true;
    });
    player.location_effects = active;
    removed
}

/// 这名玩家装备上带 `select` 效果的附魔（槽、ID、等级），按 `EquipmentSlot.VALUES`。
fn equipped(
    player: &Player,
    select: impl Fn(
        &mc_bamboo_data::enchantment::Effects,
    ) -> &[mc_bamboo_data::enchantment::Conditional<
        mc_bamboo_data::enchantment::EntityEffect,
    >],
) -> Vec<(EquipmentSlot, i32, i32)> {
    let empty = ItemStack::empty();
    location::equipped(
        SLOTS
            .iter()
            .map(|&slot| (slot, player.inventory.equipment(slot).unwrap_or(&empty))),
        select,
    )
}

/// 跑一遍效果：正在生效的表先从玩家身上拿出来，跑完放回，再撤掉这一遍用坏的槽、按需重建属性。
///
/// Run one pass: take the active table off the player, put it back afterwards, then stop the
/// slots that broke during the pass and rebuild attributes when needed.
fn with_site(
    region: &mut Region,
    id: PlayerId,
    tick_count: i32,
    run: impl FnOnce(&mut ActiveLocationEffects, &mut PlayerSite<'_>),
) {
    let Some(player) = region.players.get_mut(&id) else {
        return;
    };
    let facts = PlayerFacts::of(player, tick_count);
    let mut active = std::mem::take(&mut player.location_effects);
    let (broken, rebuild) = {
        let mut site = PlayerSite {
            region: &mut *region,
            id,
            facts,
            broken: Vec::new(),
            rebuild: false,
        };
        run(&mut active, &mut site);
        (site.broken, site.rebuild)
    };
    let Some(player) = region.players.get_mut(&id) else {
        return;
    };
    player.location_effects = active;
    for slot in broken {
        let _ = stop_slot(player, slot);
    }
    if rebuild {
        let on_solid = {
            let Region {
                players, chunks, ..
            } = &*region;
            players
                .get(&id)
                .is_some_and(|player| crate::player_attributes::frost_block_solid(player, chunks))
        };
        if let Some(player) = region.players.get_mut(&id) {
            crate::player_attributes::rebuild_player(player, on_solid);
        }
    }
}

/// 这一刻的玩家附魔效果：TICK 组件、跨格、装备变化。
///
/// One tick of player enchantment effects: TICK components, the block-position check, then
/// equipment changes.
pub(crate) fn tick(region: &mut Region) {
    let ids: Vec<PlayerId> = region.players.keys().copied().collect();
    for id in ids {
        region.blamed(Cause::Player, Some(id), |region| tick_player(region, id));
    }
}

fn tick_player(region: &mut Region, id: PlayerId) {
    let Some(player) = region.players.get(&id) else {
        return;
    };
    // 官方 `commonTick` 在 `ServerPlayer.tick` 之前把 tickCount 加一；这一模块在
    // `player_hurt::tick`（下一次自增）之前跑。
    // Vanilla's `commonTick` bumps tickCount before `ServerPlayer.tick`; this module runs before
    // `player_hurt::tick` (the next bump).
    let tick_count = player.entity_ticks.wrapping_add(1);
    let block = BlockPos::containing(player.position());
    let crossed = player.last_location_pos != Some(block);
    let mut changed = [EquipmentSlot::MainHand; 8];
    let mut changed_count = 0;
    for (index, &slot) in SLOTS.iter().enumerate() {
        let current = player.inventory.equipment(slot);
        let last = &player.last_location_equipment[index];
        let same = match current {
            Some(stack) => stack == last,
            None => last.is_empty(),
        };
        if !same {
            changed[changed_count] = slot;
            changed_count += 1;
        }
    }
    let changed = &changed[..changed_count];

    // `tickEffects`。
    let ticking = equipped(player, |effects| &effects.tick);
    if !ticking.is_empty() {
        with_site(region, id, tick_count, |_, site| {
            location::tick_effects(&ticking, site);
        });
    }
    // `onChangedBlock` → `runLocationChangedEffects`（全装备）。
    if crossed {
        if let Some(player) = region.players.get_mut(&id) {
            player.last_location_pos = Some(block);
        }
        let enchants = region.players.get(&id).map_or_else(Vec::new, |player| {
            equipped(player, |effects| &effects.location_changed)
        });
        let active = region
            .players
            .get(&id)
            .is_some_and(|player| !player.location_effects.is_empty());
        if !enchants.is_empty() || active {
            with_site(region, id, tick_count, |active, site| {
                location::run_location_changed(&enchants, active, site);
            });
        }
    }
    // `detectEquipmentUpdates` → `collectEquipmentChanges`：先对所有换了的槽停旧效果，再逐槽对
    // 新物品立即重跑。
    // `detectEquipmentUpdates` → `collectEquipmentChanges`: stop the old effects of every changed
    // slot first, then run each new item at once.
    if changed.is_empty() {
        return;
    }
    let Some(player) = region.players.get_mut(&id) else {
        return;
    };
    let empty = ItemStack::empty();
    let mut modifiers_changed = false;
    for &slot in changed {
        modifiers_changed |= stop_slot(player, slot);
        let index = SLOTS.iter().position(|&at| at == slot).unwrap_or(0);
        player.last_location_equipment[index] =
            player.inventory.equipment(slot).unwrap_or(&empty).clone();
    }
    for &slot in changed {
        let Some(player) = region.players.get(&id) else {
            return;
        };
        let stack = player.inventory.equipment(slot).unwrap_or(&empty);
        if stack.is_empty() {
            continue;
        }
        let enchants = location::equipped(std::iter::once((slot, stack)), |effects| {
            &effects.location_changed
        });
        if enchants.is_empty() {
            continue;
        }
        with_site(region, id, tick_count, |active, site| {
            location::run_location_changed(&enchants, active, site);
        });
    }
    // 停旧效果时撤了修饰符，重建一次让这一刻读到的属性和同步包一致。
    // Stopping old effects removed modifiers; rebuild so this tick's attributes and sync agree.
    if !modifiers_changed {
        return;
    }
    let on_solid = {
        let Region {
            players, chunks, ..
        } = &*region;
        players
            .get(&id)
            .is_some_and(|player| crate::player_attributes::frost_block_solid(player, chunks))
    };
    if let Some(player) = region.players.get_mut(&id) {
        crate::player_attributes::rebuild_player(player, on_solid);
    }
}

/// 附魔 `replace_block` / `set_block_properties` 的落地：`setBlockAndUpdate` 成功时以玩家为来源
/// 在方块中心发 `trigger_game_event`（`Level.gameEvent(Entity, Holder, BlockPos)`）。
///
/// Apply enchantment `replace_block` / `set_block_properties`: a successful `setBlockAndUpdate`
/// emits `trigger_game_event` at the block centre sourced by the player.
fn edit_block(
    region: &mut Region,
    id: PlayerId,
    pos: BlockPos,
    game_event: Option<mc_bamboo_blocks::game_event::GameEvent>,
    state: BlockState,
) {
    let effects = {
        let (mut level, ticks) = region.block_level();
        let mut world = World::new(&mut level, ticks);
        if world.set_block_and_update(pos, state)
            && let Some(event) = game_event
        {
            world.game_event_at_block(event, pos, Some(id.0), None);
        }
        world.into_effects()
    };
    crate::interaction::send_effects(region, Some(id), &effects);
}

#[cfg(test)]
mod tests {
    use mc_bamboo_data::registries::attribute;
    use mc_bamboo_protocol::components::{ComponentPatch, ComponentValue, PatchEntry};

    use super::*;

    const SOUL_SPEED: &str = "minecraft:soul_speed";
    const FROST_WALKER: &str = "minecraft:frost_walker";
    const SOUL_MODIFIER: &str = "minecraft:enchantment.soul_speed/feet";

    /// 一双带这些附魔的钻石靴子。
    fn boots_with(enchantments: &[(&str, i32)]) -> ItemStack {
        let levels = enchantments
            .iter()
            .map(|&(name, level)| {
                (
                    mc_bamboo_blocks::enchantment::id(name).expect("enchantment exists"),
                    level,
                )
            })
            .collect();
        let mut patch = ComponentPatch::new();
        patch.put(
            mc_bamboo_data::registries::data_component_type::ENCHANTMENTS,
            PatchEntry::Set(ComponentValue::Enchantments(levels)),
        );
        let (added, removed) = patch.to_opaque();
        ItemStack {
            item: mc_bamboo_data::items::DIAMOND_BOOTS,
            count: 1,
            bundle_selected: None,
            added,
            removed,
        }
    }

    fn boots(name: &str, level: i32) -> ItemStack {
        boots_with(&[(name, level)])
    }

    fn player_at(id: PlayerId, position: Vec3, mode: GameMode) -> Player {
        let mut player = Player::new(
            id,
            uuid::Uuid::from_u128(1),
            "Wearer".to_owned(),
            mode,
            mc_bamboo_protocol::packet::play::ClientInformation::default(),
            position,
        );
        player.on_ground = true;
        player
    }

    fn soul_modifier(player: &Player, attribute: i32) -> Option<f64> {
        player
            .location_modifiers
            .iter()
            .find(|(at, modifier)| *at == attribute && modifier.id == SOUL_MODIFIER)
            .map(|(_, modifier)| modifier.amount)
    }

    /// 站上灵魂沙时按定义挂两个修饰符（移速 `linear(0.0405, 0.0105)`、移动效率 1），属性同步里也有；
    /// 走到石头上（跨格、站在地上）后撤掉。
    #[test]
    fn soul_speed_follows_the_definition_on_and_off_soul_sand() {
        let id = PlayerId(1);
        let mut player = player_at(id, Vec3::new(0.5, 1.0, 0.5), GameMode::Survival);
        player.inventory.slots[8] = boots(SOUL_SPEED, 3);
        let mut region = Region::new(2, 20, false);
        region
            .chunks
            .set_block(BlockPos::new(0, 0, 0), mc_bamboo_data::blocks::SOUL_SAND);
        region
            .chunks
            .set_block(BlockPos::new(3, 0, 0), mc_bamboo_data::blocks::STONE);
        region.insert_player(player);
        tick(&mut region);
        let player = &region.players[&id];
        assert_eq!(
            soul_modifier(player, attribute::MOVEMENT_SPEED),
            Some(f64::from(0.0405_f32 + 0.0105_f32 * 2.0))
        );
        assert_eq!(
            soul_modifier(player, attribute::MOVEMENT_EFFICIENCY),
            Some(1.0)
        );
        let synced = crate::player_attributes::syncable_states(player);
        assert!(
            synced
                .iter()
                .filter(|state| state.0 == attribute::MOVEMENT_SPEED)
                .flat_map(|state| state.2.iter())
                .any(|(id, _, _)| id == SOUL_MODIFIER)
        );

        let player = region.players.get_mut(&id).expect("player");
        player.set_position(&mut region.player_grid, Vec3::new(3.5, 1.0, 0.5));
        tick(&mut region);
        let player = &region.players[&id];
        assert!(player.location_modifiers.is_empty());
        assert!(player.location_effects.is_empty());
        let synced = crate::player_attributes::syncable_states(player);
        assert!(
            synced
                .iter()
                .flat_map(|state| state.2.iter())
                .all(|(id, _, _)| id != SOUL_MODIFIER)
        );
    }

    /// 一名站在水面上方、穿冰霜行者靴子的玩家。
    fn frost_region(level: i32) -> (Region, PlayerId) {
        let id = PlayerId(1);
        let mut player = player_at(id, Vec3::new(0.5, 1.0, 0.5), GameMode::Survival);
        player.inventory.slots[8] = boots(FROST_WALKER, level);
        let mut region = Region::new(2, 20, false);
        // 玩家脚下 y=0 一片水，y=1 是空气（超平坦的地面在 y=-63，不碍事）。
        for x in -6..=6 {
            for z in -6..=6 {
                region
                    .chunks
                    .set_block(BlockPos::new(x, 0, z), mc_bamboo_data::blocks::WATER);
                region
                    .chunks
                    .set_block(BlockPos::new(x, 1, z), mc_bamboo_data::blocks::AIR);
            }
        }
        region.insert_player(player);
        (region, id)
    }

    fn frosted_cells(region: &Region) -> Vec<BlockPos> {
        (-6..=6)
            .flat_map(|x| (-6..=6).map(move |z| BlockPos::new(x, 0, z)))
            .filter(|pos| region.chunks.block(*pos) == Some(mc_bamboo_data::blocks::FROSTED_ICE))
            .collect()
    }

    /// 冰霜行者按定义的 `replace_disk` 结冰：半径 `clamp(linear(3, 1), 0, 16)`，圆心是玩家的
    /// 水平位置（`distToCenterSqr < r²`），每格都排了融化计划刻。
    #[test]
    fn frost_walker_freezes_a_disk_of_the_defined_radius() {
        for level in [1, 2] {
            let (mut region, _) = frost_region(level);
            tick(&mut region);
            let radius = 2 + level;
            let mut expected = Vec::new();
            for x in -6..=6 {
                for z in -6..=6 {
                    let (dx, dz) = (f64::from(x) + 0.5 - 0.5, f64::from(z) + 0.5 - 0.5);
                    if dx * dx + dz * dz < f64::from(radius * radius) {
                        expected.push(BlockPos::new(x, 0, z));
                    }
                }
            }
            let mut ice = frosted_cells(&region);
            ice.sort_by_key(|pos| (pos.x, pos.z));
            expected.sort_by_key(|pos| (pos.x, pos.z));
            assert_eq!(ice, expected, "level {level}");
            let scheduled = region
                .block_ticks
                .pending()
                .filter(|tick| {
                    mc_bamboo_data::blocks::BLOCKS
                        .get(tick.block)
                        .is_some_and(|block| {
                            block.default_state == mc_bamboo_data::blocks::FROSTED_ICE
                        })
                })
                .count();
            assert_eq!(scheduled, expected.len());
        }
    }

    /// 换掉靴子时停旧效果：撤掉灵魂疾行修饰符，没附魔的新靴子不产生新效果。
    #[test]
    fn swapping_boots_stops_their_effects() {
        let id = PlayerId(1);
        let mut player = player_at(id, Vec3::new(0.5, 1.0, 0.5), GameMode::Survival);
        player.inventory.slots[8] = boots(SOUL_SPEED, 3);
        let mut region = Region::new(2, 20, false);
        region
            .chunks
            .set_block(BlockPos::new(0, 0, 0), mc_bamboo_data::blocks::SOUL_SAND);
        region.insert_player(player);
        tick(&mut region);
        assert!(soul_modifier(&region.players[&id], attribute::MOVEMENT_SPEED).is_some());
        region.players.get_mut(&id).expect("player").inventory.slots[8] =
            ItemStack::new(mc_bamboo_data::items::DIAMOND_BOOTS, 1);
        tick(&mut region);
        let player = &region.players[&id];
        assert!(player.location_modifiers.is_empty());
        assert!(player.location_effects.is_empty());
        // 只剩基础值（`0.1f` 存成 double）。 / Only the base value (`0.1f` stored as a double).
        let speed = player.attributes.value(attribute::MOVEMENT_SPEED);
        assert_eq!(speed, f64::from(0.1_f32));
    }

    /// 一双同时带灵魂疾行和耐久 III 的靴子；世界随机源和玩家随机源用不同的种子。
    fn boots_region(mode: GameMode) -> (Region, PlayerId) {
        let id = PlayerId(1);
        let mut player = player_at(id, Vec3::new(0.5, 1.0, 0.5), mode);
        player.inventory.slots[8] = boots_with(&[(SOUL_SPEED, 1), ("minecraft:unbreaking", 3)]);
        player.random = mc_bamboo_blocks::entity::JavaRandom::new(99);
        let mut region = Region::new(2, 20, false);
        region.random = mc_bamboo_blocks::random::LevelRandom::new(12345);
        region.insert_player(player);
        (region, id)
    }

    fn damage_feet(region: &mut Region, id: PlayerId, amount: i32) {
        with_site(region, id, 0, |_, site| {
            site.damage_item(EquipmentSlot::Feet, amount);
        });
    }

    /// `change_item_damage` 的耐久附魔从 `level.random` 取数，玩家自己的随机源不动；每次真扣了
    /// 耐久都触发 ITEM_DURABILITY_CHANGED。
    #[test]
    fn boots_damage_draws_from_level_random() {
        let (mut region, id) = boots_region(GameMode::Survival);
        let player_state = region.players[&id].random.state();
        let replica = mc_bamboo_blocks::LegacyRandom::new(12345);
        let mut expected = boots_with(&[(SOUL_SPEED, 1), ("minecraft:unbreaking", 3)]);
        let mut changes = 0;
        for _ in 0..40 {
            damage_feet(&mut region, id, 1);
            let before = mc_bamboo_blocks::durability::damage_of(&expected);
            mc_bamboo_blocks::durability::hurt_equipment(&mut expected, 1, &replica);
            if mc_bamboo_blocks::durability::damage_of(&expected) != before {
                changes += 1;
            }
        }
        assert_eq!(region.random.source().seed(), replica.seed());
        assert_eq!(region.players[&id].random.state(), player_state);
        let worn = region.players[&id]
            .inventory
            .equipment(EquipmentSlot::Feet)
            .expect("boots");
        assert_eq!(
            mc_bamboo_blocks::durability::damage_of(worn),
            mc_bamboo_blocks::durability::damage_of(&expected)
        );
        // 耐久 III 每次只有四分之一的机会真扣，40 次里既有扣的也有不扣的。
        assert!(changes > 0 && changes < 40);
        let triggers = region
            .pending_triggers
            .iter()
            .filter(|event| event.trigger == "minecraft:item_durability_changed")
            .count();
        assert_eq!(triggers, changes);
    }

    /// 创造模式（`hasInfiniteMaterials`）不扣耐久，也不从任何随机源取数。
    #[test]
    fn creative_boots_take_no_damage_and_draw_nothing() {
        let (mut region, id) = boots_region(GameMode::Creative);
        let level_seed = region.random.source().seed();
        let player_state = region.players[&id].random.state();
        for _ in 0..10 {
            damage_feet(&mut region, id, 1);
        }
        assert_eq!(region.random.source().seed(), level_seed);
        assert_eq!(region.players[&id].random.state(), player_state);
        let worn = region.players[&id]
            .inventory
            .equipment(EquipmentSlot::Feet)
            .expect("boots");
        assert_eq!(mc_bamboo_blocks::durability::damage_of(worn), Some(0));
        assert!(region.pending_triggers.is_empty());
    }

    /// 附魔 `replace_block`：谓词不过不写；写成功后以玩家为来源在方块中心发事件。
    /// `set_block_properties`：状态不变不写也不发事件。
    #[test]
    fn enchantment_block_effects_write_and_emit() {
        use mc_bamboo_blocks::{
            behaviour::misc::sculk_entity::{SculkSensorEntity, create_block_entity},
            game_event::GameEvent,
        };
        let on_stone = BlockCheck::MatchingBlocks {
            offset: [0, -1, 0],
            blocks: HolderSet::Ids(vec![
                BlockState(mc_bamboo_data::blocks::STONE).block_id() as i32
            ]),
        };
        let (mut region, id) = boots_region(GameMode::Survival);
        let sensor = BlockPos::new(4, 64, 0);
        let target = BlockPos::new(0, 64, 0);
        region
            .chunks
            .set_block(sensor, mc_bamboo_data::blocks::SCULK_SENSOR);
        {
            let (mut level, ticks) = region.block_level();
            let mut world = World::new(&mut level, ticks);
            world.set_block_entity(create_block_entity(sensor, false));
        }
        let candidate = |region: &Region| {
            region
                .block_entities
                .get::<SculkSensorEntity>(sensor)
                .and_then(SculkSensorEntity::candidate)
                .map(|(event, pos, _)| (event, pos))
        };
        let furnace = BlockState(mc_bamboo_data::blocks::FURNACE);
        region
            .chunks
            .set_block(target.below(), mc_bamboo_data::blocks::DIRT);
        with_site(&mut region, id, 0, |_, site| {
            site.replace_block(
                target,
                Some(&on_stone),
                furnace,
                Some(GameEvent::BlockPlace),
            );
        });
        assert_ne!(
            region.chunks.block(target),
            Some(mc_bamboo_data::blocks::FURNACE)
        );
        assert_eq!(candidate(&region), None);
        region
            .chunks
            .set_block(target.below(), mc_bamboo_data::blocks::STONE);
        with_site(&mut region, id, 0, |_, site| {
            site.replace_block(
                target,
                Some(&on_stone),
                furnace,
                Some(GameEvent::BlockPlace),
            );
        });
        assert_eq!(
            region.chunks.block(target),
            Some(mc_bamboo_data::blocks::FURNACE)
        );
        assert_eq!(
            candidate(&region),
            Some((GameEvent::BlockPlace, Vec3::new(0.5, 64.5, 0.5)))
        );
        let property = |value: &str| vec![("lit".to_owned(), value.to_owned())];
        with_site(&mut region, id, 0, |_, site| {
            site.set_block_properties(target, &property("false"), Some(GameEvent::BlockChange));
        });
        assert_eq!(
            region.chunks.block(target),
            Some(mc_bamboo_data::blocks::FURNACE)
        );
        assert_eq!(
            candidate(&region),
            Some((GameEvent::BlockPlace, Vec3::new(0.5, 64.5, 0.5)))
        );
        with_site(&mut region, id, 0, |_, site| {
            site.set_block_properties(target, &property("true"), None);
        });
        let state = BlockState(region.chunks.block(target).expect("loaded"));
        assert_eq!(state.property_text("lit"), Some("true"));
    }

    /// 冰霜行者结冰时向监听者发 `BLOCK_PLACE`（来源为玩家，位置在冰格中心）。
    #[test]
    fn frost_walker_emits_block_place_for_frozen_water() {
        use mc_bamboo_blocks::{
            behaviour::misc::sculk_entity::{SculkSensorEntity, create_block_entity},
            game_event::GameEvent,
        };
        let id = PlayerId(1);
        let mut player = player_at(id, Vec3::new(0.5, 64.0, 0.5), GameMode::Survival);
        player.inventory.slots[8] = boots(FROST_WALKER, 1);
        let mut region = Region::new(2, 20, false);
        let water = BlockPos::new(0, 63, 0);
        let sensor = BlockPos::new(4, 64, 0);
        region
            .chunks
            .set_block(water, mc_bamboo_data::blocks::WATER);
        region
            .chunks
            .set_block(sensor, mc_bamboo_data::blocks::SCULK_SENSOR);
        {
            let (mut level, ticks) = region.block_level();
            let mut world = World::new(&mut level, ticks);
            world.set_block_entity(create_block_entity(sensor, false));
        }
        region.insert_player(player);
        tick(&mut region);
        assert_eq!(
            region.chunks.block(water),
            Some(mc_bamboo_data::blocks::FROSTED_ICE)
        );
        let candidate = region
            .block_entities
            .get::<SculkSensorEntity>(sensor)
            .and_then(SculkSensorEntity::candidate);
        assert_eq!(
            candidate.map(|(event, pos, _)| (event, pos)),
            Some((GameEvent::BlockPlace, Vec3::new(0.5, 63.5, 0.5)))
        );
    }
}
