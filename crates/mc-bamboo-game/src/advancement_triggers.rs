//! 进度触发器的接入层：把游戏里已经发生的事件按触发器类型送给玩家进度。
//!
//! 触发器自己的条件按事件原文判（`matches`），判据的 `player` 谓词在真实世界上用
//! `mc-bamboo-loot` 的条件求值（`fire`）。入口和缺口见 `docs/advancements.md` 的表。
//!
//! The trigger's own conditions are judged on the event (`matches`); the criterion's
//! `player` predicate is evaluated on the real world through `mc-bamboo-loot` (`fire`).
//! All 58 official trigger types parse; `docs/advancements.md` lists the event sources.

use mc_bamboo_advancements::AdvancementTree;
use mc_bamboo_protocol::item::ItemStack;
use serde_json::Value;

use crate::{inbound::PlayerId, region::Region};

/// 已经接上游戏事件来源的触发器。其余见 `docs/advancements.md` 的表。
pub const CONNECTED_TRIGGERS: &[&str] = &[
    "minecraft:tick",
    "minecraft:location",
    "minecraft:inventory_changed",
    "minecraft:recipe_unlocked",
    "minecraft:recipe_crafted",
    "minecraft:placed_block",
    "minecraft:item_used_on_block",
    "minecraft:any_block_use",
    "minecraft:default_block_use",
    "minecraft:consume_item",
    "minecraft:slept_in_bed",
    "minecraft:effects_changed",
    "minecraft:player_hurt_entity",
    "minecraft:player_killed_entity",
    "minecraft:player_interacted_with_entity",
    "minecraft:started_riding",
    "minecraft:shot_crossbow",
    "minecraft:using_item",
    "minecraft:enchanted_item",
    "minecraft:tame_animal",
    "minecraft:bred_animals",
    "minecraft:entity_killed_player",
    "minecraft:entity_hurt_player",
    "minecraft:killed_by_arrow",
    "minecraft:item_durability_changed",
    "minecraft:fall_from_height",
    "minecraft:thrown_item_picked_up_by_player",
    "minecraft:summoned_entity",
    "minecraft:enter_block",
    "minecraft:filled_bucket",
    "minecraft:crafter_recipe_crafted",
    "minecraft:cured_zombie_villager",
    "minecraft:villager_trade",
    "minecraft:fishing_rod_hooked",
    "minecraft:used_ender_eye",
    "minecraft:construct_beacon",
    "minecraft:used_totem",
    "minecraft:target_hit",
    "minecraft:changed_dimension",
    "minecraft:nether_travel",
    "minecraft:ride_entity_in_lava",
    "minecraft:thrown_item_picked_up_by_entity",
    "minecraft:spear_mobs",
    "minecraft:brewed_potion",
    "minecraft:player_generates_container_loot",
    "minecraft:hero_of_the_village",
    "minecraft:voluntary_exile",
    "minecraft:levitation",
    "minecraft:slide_down_block",
    "minecraft:bee_nest_destroyed",
    "minecraft:lightning_strike",
    "minecraft:channeled_lightning",
    "minecraft:fall_after_explosion",
    "minecraft:kill_mob_near_sculk_catalyst",
    "minecraft:avoid_vibration",
    "minecraft:allay_drop_item_on_block",
    "minecraft:player_sheared_equipment",
];

/// `ServerPlayer` 上只给进度触发器用的追踪状态。官方都不存档（`currentExplosionImpactPos`
/// 存，Bamboo 没接这两个键），重生时 `restoreFrom` 只抄被炸到的那一项。
///
/// The `ServerPlayer` state kept only for advancement triggers. None of it is saved here
/// (vanilla saves `currentExplosionImpactPos`; Bamboo does not wire those keys), and on
/// respawn `restoreFrom` copies only the explosion impact.
#[derive(Debug, Clone, Default)]
pub(crate) struct TriggerTracking {
    /// `levitationStartTime` / `levitationStartPos`：漂浮效果新加上那一刻的刻数和位置。
    ///
    /// `levitationStartTime` / `levitationStartPos`: the tick and position when levitation
    /// was newly added.
    pub(crate) levitation: Option<(i32, mc_bamboo_core::Vec3)>,
    /// `startingToFallPosition`。
    pub(crate) starting_to_fall: Option<mc_bamboo_core::Vec3>,
    /// `currentExplosionImpactPos` / `currentExplosionCause`（只留实体类型名）。
    ///
    /// `currentExplosionImpactPos` / `currentExplosionCause` (only the entity type name).
    pub(crate) explosion: Option<(mc_bamboo_core::Vec3, Option<&'static str>)>,
    /// 物品栏上次触发 `inventory_changed` 时的样子。
    ///
    /// The inventory as of the last `inventory_changed`.
    pub(crate) inventory: crate::inventory_triggers::SeenInventory,
}

/// 这名玩家还有没有在听这个触发器（每刻触发的事件先看一眼，省得拼事件原文）。
///
/// Whether the player still listens to this trigger (per-tick events check first so the
/// event is not built for nothing).
pub(crate) fn listens(player: &crate::player::Player, trigger: &str) -> bool {
    player
        .advancements
        .listeners
        .by_trigger
        .get(trigger)
        .is_some_and(|listeners| !listeners.is_empty())
}

/// 方块交互类触发器：`Some(true)` 的上下文带 `TOOL`（`ItemUsedOnLocationTrigger` 的
/// `placed_block` / `item_used_on_block`、`AnyBlockInteractionTrigger`），`Some(false)` 不带
/// （`DefaultBlockInteractionTrigger`）。它们的 `location` 是一条按那一格求值的战利品条件。
///
/// Block-use triggers: `Some(true)` contexts carry `TOOL` (`placed_block` /
/// `item_used_on_block` of `ItemUsedOnLocationTrigger`, `AnyBlockInteractionTrigger`),
/// `Some(false)` do not (`DefaultBlockInteractionTrigger`). Their `location` is a loot
/// condition evaluated at that block.
fn block_use_tool(trigger: &str) -> Option<bool> {
    match trigger {
        "minecraft:placed_block" | "minecraft:item_used_on_block" | "minecraft:any_block_use" => {
            Some(true)
        }
        "minecraft:default_block_use" => Some(false),
        _ => None,
    }
}

/// 记一条方块交互事件：位置、触发那一刻的方块状态和手里物品的副本（官方当场建上下文，
/// Bamboo 到玩家这一刻派发时再判，所以状态要先记下）。没有判据在听时不拼事件。
///
/// Record a block-use event: the position, the block state at the moment of the trigger and
/// a copy of the held item (vanilla builds the context on the spot; Bamboo judges when the
/// player's tick dispatches, so the state is captured now). Nothing is built when no
/// criterion listens.
pub(crate) fn record_block_use(
    region: &mut Region,
    player: PlayerId,
    trigger: &'static str,
    pos: mc_bamboo_core::BlockPos,
    state: u32,
    tool: Option<&ItemStack>,
) {
    if !region
        .players
        .get(&player)
        .is_some_and(|player| listens(player, trigger))
    {
        return;
    }
    let block = mc_bamboo_data::block_of_state(state).map_or("minecraft:air", |block| block.name);
    let mut payload = serde_json::json!({
        "block": block,
        "state": state,
        "x": pos.x, "y": pos.y, "z": pos.z,
    });
    if let Some(tool) = tool {
        payload["item"] = item_stack_json(tool);
    }
    record(region, player, trigger, payload);
}

/// `ServerPlayer.onInsideBlock`：`checkInsideBlocks` 走进的每个方块都触发一次 `enter_block`。
/// 站在水里、草里每刻都来，所以先查有没有判据要这种方块（内置的只有水和末地折跃门），再看
/// 这名玩家还有没有这样的判据没完成，都是才拼事件。
///
/// `ServerPlayer.onInsideBlock`: `enter_block` for every block `checkInsideBlocks` walks into.
/// Standing in water or grass brings one every tick, so the event is built only when some
/// criterion wants this block (just water and the end gateway in the built-in ones) and the
/// player still has such a criterion open.
pub(crate) fn record_entered_block(
    region: &mut Region,
    id: PlayerId,
    state: mc_bamboo_blocks::BlockState,
) {
    let Some(block) = mc_bamboo_data::block_id_of_state(state.0).filter(|&block| {
        let source = &region.global.data.advancements;
        source.conditions().entered.wants(block)
    }) else {
        return;
    };
    let name = mc_bamboo_data::blocks::BLOCKS[block].name;
    crate::advancements::catch_up(region, id);
    let tree = region.global.data.advancements.tree();
    let open = region
        .players
        .get(&id)
        .and_then(|player| player.advancements.listeners.by_trigger.get(ENTER_BLOCK))
        .is_some_and(|listeners| {
            listeners.iter().any(|listener| {
                match listener.criterion(tree).1.conditions.get("blocks") {
                    Some(Value::String(only)) if !only.starts_with('#') => qualified(only) == name,
                    // 标签和列表留给派发时判。 / Tags and lists are judged on dispatch.
                    _ => true,
                }
            })
        });
    if open {
        record(
            region,
            id,
            ENTER_BLOCK,
            serde_json::json!({ "block": name }),
        );
    }
}

/// 事件里那一格的方块状态：游戏里记的是状态 ID（`state`）；对拍的事件写方块名和可选的
/// `properties`。
///
/// The event block's state: the game records a state id (`state`); oracle events give a
/// block name and optional `properties`.
fn event_state(payload: &Value) -> Option<mc_bamboo_blocks::BlockState> {
    if let Some(state) = payload.get("state").and_then(Value::as_u64) {
        return u32::try_from(state).ok().map(mc_bamboo_blocks::BlockState);
    }
    let block = mc_bamboo_data::block_by_name(payload.get("block")?.as_str()?)?;
    let mut state = mc_bamboo_blocks::BlockState(block.default_state);
    for (name, value) in payload
        .get("properties")
        .and_then(Value::as_object)
        .into_iter()
        .flatten()
    {
        state = state.try_with_text(name, value.as_str()?)?;
    }
    Some(state)
}

/// 把事件那一格钉成触发时的状态的世界视图：别的查询交给 `inner`（没有时一律答不上来）。
///
/// A level view pinning the event block to its state at the trigger; other queries go to
/// `inner` (unanswerable without one).
struct PinnedBlock<'a> {
    inner: Option<&'a dyn mc_bamboo_loot::LevelView>,
    pos: (i32, i32, i32),
    state: mc_bamboo_blocks::BlockState,
}

impl mc_bamboo_loot::LevelView for PinnedBlock<'_> {
    fn recipes(&self) -> &mc_bamboo_recipes::RecipeManager<'_> {
        match self.inner {
            Some(inner) => inner.recipes(),
            None => mc_bamboo_recipes::RecipeManager::global(),
        }
    }
    fn loot_data(&self) -> &mc_bamboo_loot::LootData {
        match self.inner {
            Some(inner) => inner.loot_data(),
            None => mc_bamboo_loot::LootData::built_in(),
        }
    }
    fn is_loaded(&self, x: i32, y: i32, z: i32) -> Option<bool> {
        if (x, y, z) == self.pos {
            return Some(true);
        }
        self.inner?.is_loaded(x, y, z)
    }
    fn block_state(&self, x: i32, y: i32, z: i32) -> Option<mc_bamboo_blocks::BlockState> {
        if (x, y, z) == self.pos {
            return Some(self.state);
        }
        self.inner?.block_state(x, y, z)
    }
    fn biome(&self, x: i32, y: i32, z: i32) -> Option<i32> {
        self.inner?.biome(x, y, z)
    }
    fn can_see_sky(&self, x: i32, y: i32, z: i32) -> Option<bool> {
        self.inner?.can_see_sky(x, y, z)
    }
    fn is_raining(&self) -> Option<bool> {
        self.inner?.is_raining()
    }
    fn is_thundering(&self) -> Option<bool> {
        self.inner?.is_thundering()
    }
    fn day_time(&self) -> Option<i64> {
        self.inner?.day_time()
    }
    fn game_time(&self) -> Option<i64> {
        self.inner?.game_time()
    }
    fn dimension(&self) -> Option<&'static str> {
        self.inner?.dimension()
    }
    fn block_entity_nbt(&self, x: i32, y: i32, z: i32) -> Option<mc_bamboo_nbt::Tag> {
        self.inner?.block_entity_nbt(x, y, z)
    }
    fn block_entity_components(
        &self,
        x: i32,
        y: i32,
        z: i32,
    ) -> mc_bamboo_loot::Result<Option<std::collections::BTreeMap<String, Value>>> {
        match self.inner {
            Some(inner) => inner.block_entity_components(x, y, z),
            None => Err(mc_bamboo_loot::LootError::Unsupported(
                "no level behind the event block".to_owned(),
            )),
        }
    }
    fn light(&self, x: i32, y: i32, z: i32) -> Option<i32> {
        self.inner?.light(x, y, z)
    }
    fn is_smokey(&self, x: i32, y: i32, z: i32) -> Option<bool> {
        self.inner?.is_smokey(x, y, z)
    }
    fn clock_time(&self, clock: &str) -> Option<i64> {
        self.inner?.clock_time(clock)
    }
    fn structure_with_piece_at(
        &self,
        x: i32,
        y: i32,
        z: i32,
        structures: &[String],
    ) -> Option<bool> {
        self.inner?.structure_with_piece_at(x, y, z, structures)
    }
    fn score(&self, holder: &str, objective: &str) -> Option<Option<i32>> {
        self.inner?.score(holder, objective)
    }
    fn environment_attribute(&self, name: &str, origin: Option<(i32, i32, i32)>) -> Option<Value> {
        self.inner?.environment_attribute(name, origin)
    }
    fn command_storage(&self, name: &str) -> Option<mc_bamboo_nbt::Tag> {
        self.inner?.command_storage(name)
    }
    fn player_stat(&self, player: &str, stat_type: &str, stat: &str) -> Option<i32> {
        self.inner?.player_stat(player, stat_type, stat)
    }
    fn player_has_recipe(&self, player: &str, recipe: &str) -> Option<bool> {
        self.inner?.player_has_recipe(player, recipe)
    }
    fn player_advancement(
        &self,
        player: &str,
        id: &str,
    ) -> Option<Option<mc_bamboo_loot::AdvancementView>> {
        self.inner?.player_advancement(player, id)
    }
}

/// 官方 `ItemUsedOnLocationTrigger` / `AnyBlockInteractionTrigger` /
/// `DefaultBlockInteractionTrigger` 的上下文：`ORIGIN` 是那一格的中心，`THIS_ENTITY` 是玩家，
/// `BLOCK_STATE` 是触发时的状态，带工具的再加 `TOOL`。`location` 在这上面求值，解析不了或报不
/// 支持都算不匹配。`view` 是这次事件共用的玩家视角，用完放回去。
///
/// The context of vanilla `ItemUsedOnLocationTrigger` / `AnyBlockInteractionTrigger` /
/// `DefaultBlockInteractionTrigger`: `ORIGIN` is the block centre, `THIS_ENTITY` the player,
/// `BLOCK_STATE` the state at the trigger, plus `TOOL` where carried. `location` is evaluated
/// on it; an unparsable condition or an unsupported evaluation is no match. `view` is the
/// player view shared by this event and goes back after use.
fn location_holds(
    level: Option<&dyn mc_bamboo_loot::LevelView>,
    view: &mut Option<mc_bamboo_loot::EntityView>,
    location: &mc_bamboo_loot::LootCondition,
    payload: &Value,
    with_tool: bool,
    random: &dyn mc_bamboo_blocks::random::RandomSource,
) -> bool {
    let coordinate = |key: &str| {
        payload
            .get(key)
            .and_then(Value::as_i64)
            .map_or(Some(0), |value| i32::try_from(value).ok())
    };
    let (Some(x), Some(y), Some(z), Some(state)) = (
        coordinate("x"),
        coordinate("y"),
        coordinate("z"),
        event_state(payload),
    ) else {
        return false;
    };
    let pinned = PinnedBlock {
        inner: level,
        pos: (x, y, z),
        state,
    };
    let mut params = mc_bamboo_loot::LootParams::new(0.0).with_origin(
        mc_bamboo_loot::Position::new(f64::from(x) + 0.5, f64::from(y) + 0.5, f64::from(z) + 0.5),
    );
    params.level = Some(&pinned);
    params.block_state = Some(state);
    if with_tool {
        params.tool = payload.get("item").and_then(loot_stack_of);
    }
    params.this_entity = view.take();
    let held = location
        .test(&mc_bamboo_loot::LootContext::new(&params, random))
        .unwrap_or(false);
    *view = params.this_entity.take();
    held
}

/// 官方 `ServerPlayer.tick` 在 TICK 之后：记着漂浮起点时触发 `LEVITATION(起点, tickCount -
/// 起始刻)`。
///
/// Vanilla `ServerPlayer.tick` after TICK: with a levitation start recorded, fire
/// `LEVITATION(start, tickCount - start tick)`.
pub(crate) fn trigger_levitation(region: &mut Region, id: PlayerId) {
    let Some(player) = region.players.get(&id) else {
        return;
    };
    let Some((start_tick, start)) = player.trigger_tracking.levitation else {
        return;
    };
    if !listens(player, "minecraft:levitation") {
        return;
    }
    let now = player.position();
    let payload = serde_json::json!({
        "start": [start.x, start.y, start.z],
        "end": [now.x, now.y, now.z],
        "duration": player.entity_ticks.wrapping_sub(start_tick),
    });
    fire(region, id, "minecraft:levitation", &payload);
}

/// 官方 `ServerPlayer.trackStartFallingPosition`：摔落距离刚变成正数时记下开始下落的位置；
/// 之前被炸到、炸点不高于这里，就触发 `FALL_AFTER_EXPLOSION(炸点, 炸它的实体)`，然后清掉
/// 炸点。Bamboo 在摔落距离归零时清开始下落的位置（官方 `resetFallDistance`）。
///
/// Vanilla `ServerPlayer.trackStartFallingPosition`: when the fall distance first turns
/// positive, remember where the fall began; with an explosion impact no higher than
/// that, fire `FALL_AFTER_EXPLOSION(impact, cause)` and clear the impact. Bamboo clears
/// the fall start whenever the fall distance is back at zero (vanilla
/// `resetFallDistance`).
pub(crate) fn track_start_falling(region: &mut Region, id: PlayerId) {
    let Some(player) = region.players.get_mut(&id) else {
        return;
    };
    if player.motion.fall_distance <= 0.0 {
        player.trigger_tracking.starting_to_fall = None;
        return;
    }
    if player.trigger_tracking.starting_to_fall.is_some() {
        return;
    }
    let start = player.position();
    player.trigger_tracking.starting_to_fall = Some(start);
    let Some((impact, cause)) = player.trigger_tracking.explosion.take() else {
        return;
    };
    if impact.y > start.y {
        return;
    }
    let payload = serde_json::json!({
        "start": [impact.x, impact.y, impact.z],
        "end": [start.x, start.y, start.z],
        "cause": cause.map_or(Value::Null, |kind| serde_json::json!({"type": kind})),
    });
    fire(region, id, "minecraft:fall_after_explosion", &payload);
}

/// `ServerPlayer.onExplosionHit(source)`：记下此刻的位置和炸它的实体类型。
///
/// `ServerPlayer.onExplosionHit(source)`: remember the position now and the type of the
/// exploding entity.
pub(crate) fn note_explosion_hit(region: &mut Region, uid: i32, source_type: Option<i32>) {
    let Some(player) = region.players.get_mut(&PlayerId(uid)) else {
        return;
    };
    let cause = source_type.and_then(|kind| {
        mc_bamboo_data::registries::entity_type::NAMES
            .get(kind as usize)
            .copied()
    });
    player.trigger_tracking.explosion = Some((player.position(), cause));
}

/// 还在世界里的一个实体（玩家或实体表里的）的描述，找不到是 `null`。
///
/// The description of an entity still in the world (a player or a table entity), `null`
/// when it is gone.
fn live_descriptor(region: &Region, uid: i32) -> Value {
    if uid < mc_bamboo_blocks::entity::FIRST_ENTITY_ID {
        player_descriptor(region, PlayerId(uid))
    } else {
        entity_descriptor(region, uid)
    }
}

/// 进度谓词眼里的一个实体：玩家 ID 走 [`player_descriptor`]，其余走 [`entity_descriptor`]；
/// 已经找不到的（被劈得转化了、死了）只剩事件发生时的类型和维度。
///
/// An entity as advancement predicates see it: player ids use [`player_descriptor`],
/// everything else [`entity_descriptor`]; one that is gone (converted, dead) keeps only
/// its type at the time of the event and the dimension.
pub(crate) fn descriptor_of(region: &Region, uid: i32, kind: i32) -> Value {
    let found = live_descriptor(region, uid);
    if found.is_null() {
        let name = mc_bamboo_data::registries::entity_type::NAMES
            .get(kind as usize)
            .copied()
            .unwrap_or("");
        serde_json::json!({"type": name, "dimension": region.facts.key})
    } else {
        found
    }
}

/// `addEffect(effect, source)` 的来源在进度谓词眼里的样子：投射物 / 药水云的
/// `getEffectSource()` 是还找得到的主人，否则是施加效果的实体自己；它正在 tick、不在表里
/// 时只剩类型和维度。没有来源时是 `None`。
///
/// The source of `addEffect(effect, source)` as advancement predicates see it: a projectile
/// or effect cloud's `getEffectSource()` is its owner while it can still be found, otherwise
/// the applying entity itself, which keeps only its type and dimension while it ticks out of
/// the table. `None` without a source.
pub(crate) fn effect_source_descriptor_in(
    players: &crate::player::PlayerMap,
    entities: &mc_bamboo_blocks::entity::Entities,
    dimension: &str,
    source: Option<mc_bamboo_blocks::entity::mob::effects::EffectSource>,
) -> Option<Value> {
    let source = source?;
    let live = |uid: i32| {
        if uid < mc_bamboo_blocks::entity::FIRST_ENTITY_ID {
            player_descriptor_in(players, entities, dimension, PlayerId(uid))
        } else {
            entity_descriptor_in(entities, dimension, uid)
        }
    };
    if let Some(owner) = source.owner.map(live).filter(|owner| !owner.is_null()) {
        return Some(owner);
    }
    let found = live(source.uid);
    if !found.is_null() {
        return Some(found);
    }
    let name = mc_bamboo_data::registries::entity_type::NAMES
        .get(source.kind as usize)
        .copied()
        .unwrap_or("");
    Some(serde_json::json!({"type": name, "dimension": dimension}))
}

/// 方块 / 实体层交回来的进度事件（[`mc_bamboo_blocks::Effect::Advancement`]），拼成事件原文记下。
///
/// An advancement event handed back by block or entity logic
/// ([`mc_bamboo_blocks::Effect::Advancement`]), turned into the event and recorded.
pub(crate) fn record_block_event(
    region: &mut Region,
    player: i32,
    event: &mc_bamboo_blocks::AdvancementEvent,
) {
    use mc_bamboo_blocks::AdvancementEvent;
    let id = PlayerId(player);
    let Some(origin) = region.players.get(&id).map(|player| player.position()) else {
        return;
    };
    let (trigger, payload) = match event {
        AdvancementEvent::LightningStrike {
            bolt,
            blocks_set_on_fire,
            bystanders,
        } => (
            "minecraft:lightning_strike",
            serde_json::json!({
                // `EntityPredicate.createContext(player, bolt)`：原点是玩家。
                // `EntityPredicate.createContext(player, bolt)`: the origin is the player.
                "lightning": {
                    "type": "minecraft:lightning_bolt",
                    "dimension": region.facts.key,
                    "distance": entity_distance(origin, *bolt),
                    "lightning": {"blocks_set_on_fire": blocks_set_on_fire},
                },
                "bystanders": bystanders
                    .iter()
                    .map(|&(uid, kind)| descriptor_of(region, uid, kind))
                    .collect::<Vec<_>>(),
            }),
        ),
        AdvancementEvent::ChanneledLightning { struck } => (
            "minecraft:channeled_lightning",
            serde_json::json!({
                "victims": struck
                    .iter()
                    .map(|&(uid, kind)| descriptor_of(region, uid, kind))
                    .collect::<Vec<_>>(),
            }),
        ),
        AdvancementEvent::KillMobNearSculkCatalyst { victim_type } => (
            "minecraft:kill_mob_near_sculk_catalyst",
            serde_json::json!({
                "entity": {
                    "type": mc_bamboo_data::registries::entity_type::NAMES
                        .get(*victim_type as usize)
                        .copied()
                        .unwrap_or(""),
                    "dimension": region.facts.key,
                },
            }),
        ),
        AdvancementEvent::AvoidVibration => ("minecraft:avoid_vibration", serde_json::json!({})),
        AdvancementEvent::PlayerHurtEntity {
            victim: (uid, kind),
            hurt,
        } => (
            "minecraft:player_hurt_entity",
            serde_json::json!({
                "entity": descriptor_of(region, *uid, *kind),
                "damage": damage_json(hurt, |uid| live_descriptor(region, uid)),
            }),
        ),
        AdvancementEvent::AllayDropItemOnBlock { pos, stack } => {
            let block = region
                .chunks
                .block(*pos)
                .and_then(mc_bamboo_data::block_of_state)
                .map_or("minecraft:air", |block| block.name);
            (
                "minecraft:allay_drop_item_on_block",
                serde_json::json!({"block": block, "item": item_stack_json(stack)}),
            )
        }
        AdvancementEvent::ThrownItemPickedUpByEntity {
            stack,
            entity: (uid, kind),
        } => (
            "minecraft:thrown_item_picked_up_by_entity",
            serde_json::json!({
                "item": item_stack_json(stack),
                "entity": descriptor_of(region, *uid, *kind),
            }),
        ),
        AdvancementEvent::GenerateLoot { loot_table } => {
            crate::container_loot::record_generated(region, id, loot_table.clone());
            return;
        }
    };
    record(region, id, trigger, payload);
}

/// 借用被拆开的地方（实体 tick、`HurtParts`）只压一条事件，玩家 tick 末尾统一 dispatch。
#[derive(Debug, Clone)]
pub struct PendingEvent {
    pub player: PlayerId,
    pub trigger: &'static str,
    pub payload: Value,
}

/// 记录一条事件；不立即判定，避免和 `Region` 的可变借用冲突。
pub(crate) fn record(region: &mut Region, player: PlayerId, trigger: &'static str, payload: Value) {
    region.pending_triggers.push(PendingEvent {
        player,
        trigger,
        payload,
    });
}

/// 从 `events` 里取出 `players` 的事件，先后不变：玩家借去别的岛、还回来或者搬走时带着走。
///
/// Take the events of `players` out of `events`, keeping the order: they go along when players are
/// lent to another island, given back or moved.
pub(crate) fn split_off(
    events: &mut Vec<PendingEvent>,
    players: &std::collections::BTreeSet<PlayerId>,
) -> Vec<PendingEvent> {
    if events.is_empty() || players.is_empty() {
        return Vec::new();
    }
    events
        .extract_if(.., |event| players.contains(&event.player))
        .collect()
}

/// 玩家 tick 里统一 dispatch 这一刻攒下的事件。
pub(crate) fn drain(region: &mut Region) {
    let events = std::mem::take(&mut region.pending_triggers);
    for event in events {
        fire(region, event.player, event.trigger, &event.payload);
    }
}

/// 按触发器名字给一名玩家送出一次事件。`payload` 是事件原文，判定用它。
///
/// 判据里的 `player` 谓词在真实世界上求值（[`player_condition_holds`]），其余条件照
/// [`matches`] 按事件原文判。先判事件，过了才建玩家的视角。
///
/// The criterion's `player` predicate is evaluated against the real world
/// ([`player_condition_holds`]); the other conditions follow [`matches`] on the event.
/// The event part goes first; the player's view is built only once something passes.
pub(crate) fn fire(region: &mut Region, id: PlayerId, trigger: &str, payload: &Value) {
    // 判据原文里的 `#标签` 和按名字的引用在判定时才解析，按世界当前那一代。
    // `#tags` and references by name in the criterion text are resolved while matching,
    // in the world's current generation.
    crate::advancements::catch_up(region, id);
    let data = region.global.data.clone();
    data.loot
        .scope(|| fire_in_generation(region, id, trigger, payload));
}

fn fire_in_generation(region: &mut Region, id: PlayerId, trigger: &str, payload: &Value) {
    let Some(listeners) = region
        .players
        .get(&id)
        .and_then(|player| player.advancements.listeners.by_trigger.get(trigger))
    else {
        return;
    };
    let player = &region.players[&id];
    let source = region.global.data.advancements.clone();
    let tree = source.tree();
    // 先只判事件这一半，记下哪些还要判 `player` 谓词。
    // The event half first, noting which still need the `player` predicate.
    let tool = block_use_tool(trigger);
    let concerned = source.conditions().concerned(trigger, payload);
    let candidates: Vec<_> = concerned
        .unwrap_or(listeners)
        .iter()
        // 点名来的还要看这名玩家做完没有；监听表里的都没做完。
        // The ones looked up by name may be done already; the listeners never are.
        .filter(|&&listener| concerned.is_none() || player.advancements.listens_to(tree, listener))
        .filter_map(|listener| {
            let (criterion, definition) = listener.criterion(tree);
            let conditions = &definition.conditions;
            matches_event(trigger, payload, conditions).then(|| {
                // 方块交互类的 `location` 在真实世界上判（`needs.1`）。
                // A block use's `location` is judged on the real world (`needs.1`).
                let needs = (
                    conditions.get("player").is_some(),
                    tool.is_some() && conditions.get("location").is_some(),
                );
                (*listener, criterion.as_str(), needs)
            })
        })
        .collect();
    let candidates = leave_for_home(region, id, candidates, |(listener, _, needs)| {
        needs.0.then_some(*listener)
    });
    if candidates.is_empty() {
        return;
    }
    let looking_at = candidates.iter().any(|(listener, criterion, needs)| {
        (needs.0 || needs.1)
            && source
                .conditions()
                .get(listener.advancement(), criterion)
                .is_some_and(|cached| cached.looking_at)
    });
    let mut view = candidates
        .iter()
        .any(|(_, _, needs)| needs.0 || needs.1)
        .then(|| crate::command::predicate_view::advancement_player_view(region, id, looking_at))
        .flatten();
    let matched: Vec<(usize, &str)> = {
        let region: &Region = region;
        candidates
            .into_iter()
            .filter(|(listener, criterion, needs)| {
                let cached = source.conditions().get(listener.advancement(), criterion);
                (!needs.0 || player_condition_holds(region, id, &mut view, cached))
                    && (!needs.1
                        || cached
                            .and_then(|cached| cached.location.as_ref())
                            .is_some_and(|location| {
                                let level =
                                    crate::command::predicate_view::CommandLevel::new(region);
                                location_holds(
                                    Some(&level),
                                    &mut view,
                                    location,
                                    payload,
                                    tool == Some(true),
                                    region.random.source(),
                                )
                            }))
            })
            .map(|(listener, criterion, _)| (listener.advancement(), criterion))
            .collect()
    };
    award_each(region, id, tree, matched);
}

/// 触发器自己的条件已经满足的判据，再判 `player` 谓词，过了的授予。
///
/// Of criteria whose own trigger conditions hold, grant those whose `player` predicate holds too.
pub(crate) fn award_matched(
    region: &mut Region,
    id: PlayerId,
    source: &crate::datapack::advancements::AdvancementSource,
    matched: Vec<crate::advancements::Listener>,
) {
    let tree = source.tree();
    let matched = leave_for_home(region, id, matched, |listener| {
        let (_, criterion) = listener.criterion(tree);
        criterion.conditions.get("player").map(|_| *listener)
    });
    let mut view = None;
    let matched = matched
        .into_iter()
        .filter_map(|listener| {
            let (criterion, definition) = listener.criterion(tree);
            let index = listener.advancement();
            if definition.conditions.get("player").is_some() {
                let cached = source.conditions().get(index, criterion);
                // 少有判据带 `player` 谓词，要视线的更少；要的那条自己建一份带视线的。
                // Few criteria carry a `player` predicate and fewer need the gaze; one that does
                // builds its own view with it.
                let looking_at = cached.is_some_and(|cached| cached.looking_at);
                if view.is_none() || looking_at {
                    view = crate::command::predicate_view::advancement_player_view(
                        region, id, looking_at,
                    );
                }
                if !player_condition_holds(region, id, &mut view, cached) {
                    return None;
                }
            }
            Some((index, criterion.as_str()))
        })
        .collect();
    award_each(region, id, tree, matched);
}

/// `player` 谓词看的是玩家脚下的地。命令在别的岛上动他时那块地不在 `region` 里，`needs_player`
/// 挑出来的判据记到他身上，等 [`judge_at_home`]；返回可以当场判的。
///
/// A `player` predicate looks at the ground the player is on. When a command handles them on
/// another island `region` lacks it, so the criteria `needs_player` picks are noted on the player
/// for [`judge_at_home`]; returns those that can be judged now.
fn leave_for_home<T>(
    region: &mut Region,
    id: PlayerId,
    mut matched: Vec<T>,
    needs_player: impl Fn(&T) -> Option<crate::advancements::Listener>,
) -> Vec<T> {
    if matched.is_empty() {
        return matched;
    }
    if !on_own_ground(region, id)
        && let Some(player) = region.players.get_mut(&id)
    {
        let unjudged = &mut player.advancements.unjudged;
        matched.retain(|criterion| {
            let Some(listener) = needs_player(criterion) else {
                return true;
            };
            if !unjudged.contains(&listener) {
                unjudged.push(listener);
            }
            false
        });
    }
    matched
}

/// `region` 里有没有这名玩家脚下的地。 / Whether `region` has the ground this player is on.
pub(crate) fn on_own_ground(region: &Region, id: PlayerId) -> bool {
    region.players.get(&id).is_some_and(|player| {
        player.dim == region.dim && region.chunks.is_loaded(player.chunk_pos())
    })
}

/// 玩家在自己的岛上，补判 [`leave_for_home`] 留下的判据，补发欠着的战利品。
///
/// With the player on their own island, judge the criteria [`leave_for_home`] left and hand out
/// the loot still owed.
pub(crate) fn judge_at_home(region: &mut Region, id: PlayerId) {
    crate::advancement_rewards::pay_loot(region, id, false);
    let Some(player) = region.players.get_mut(&id) else {
        return;
    };
    if player.advancements.unjudged.is_empty() {
        return;
    }
    let left = std::mem::take(&mut player.advancements.unjudged);
    let data = region.global.data.clone();
    data.loot
        .scope(|| award_matched(region, id, &data.advancements, left));
}

/// 玩家要离开了：等着下一刻的事件和战利品现在就算，存盘里才有。
///
/// The player is leaving: settle the events and loot waiting for the next tick now, so that the
/// save has them.
pub(crate) fn settle_before_leaving(region: &mut Region, id: PlayerId) {
    judge_at_home(region, id);
    let waiting = split_off(
        &mut region.pending_triggers,
        &std::collections::BTreeSet::from([id]),
    );
    for event in waiting {
        fire(region, id, event.trigger, &event.payload);
    }
    crate::advancement_rewards::pay_loot(region, id, true);
}

fn award_each(
    region: &mut Region,
    id: PlayerId,
    tree: &AdvancementTree,
    matched: Vec<(usize, &str)>,
) {
    let Some(player) = region.players.get_mut(&id) else {
        return;
    };
    let mut completed = Vec::new();
    for (index, criterion) in matched {
        let was_done = player
            .advancements
            .progress
            .get(&index)
            .is_some_and(|progress| progress.is_done());
        crate::advancements::award_criterion(
            &region.extended_hooks,
            &mut region.plugins,
            region.global.time.0,
            player,
            tree,
            index,
            criterion,
        );
        if !was_done
            && player
                .advancements
                .progress
                .get(&index)
                .is_some_and(|progress| progress.is_done())
        {
            completed.push(index);
        }
    }
    for index in completed {
        crate::advancement_rewards::grant(region, id, index);
    }
}

const RECIPE_UNLOCKED: &str = "minecraft:recipe_unlocked";
const ENTER_BLOCK: &str = "minecraft:enter_block";

/// `enter_block` 判据想要的方块，见 [`record_entered_block`]。
///
/// The blocks `enter_block` criteria want, see [`record_entered_block`].
#[derive(Debug, Default)]
struct EnteredBlocks {
    /// 有判据没写 `blocks`，哪种方块都要。 / Some criterion leaves `blocks` out and takes any.
    any: bool,
    blocks: std::collections::HashSet<usize>,
}

impl EnteredBlocks {
    fn add(&mut self, conditions: &Value) {
        match conditions.get("blocks") {
            None => self.any = true,
            // 解析不了的判据本来就不会匹配。 / A set that does not parse never matches anyway.
            Some(set) => self.blocks.extend(
                mc_bamboo_loot::holder_set(set, mc_bamboo_loot::Registry::Block, "advancement")
                    .into_iter()
                    .flatten()
                    .filter_map(|block| usize::try_from(block).ok()),
            ),
        }
    }

    fn wants(&self, block: usize) -> bool {
        self.any || self.blocks.contains(&block)
    }
}

/// 一条判据的 `player` 谓词，按 `mc-bamboo-loot` 的 `LootItemCondition` 解析好，整棵进度树
/// 第一次用到时一起解析。`looking_at` 记下它要不要打视线。
///
/// One criterion's `player` predicate parsed as a `mc-bamboo-loot` `LootItemCondition`;
/// the whole tree is parsed on first use. `looking_at` records whether it needs the gaze
/// ray.
#[derive(Debug)]
struct PlayerCondition {
    criterion: String,
    condition: Option<mc_bamboo_loot::LootCondition>,
    /// 方块交互类触发器（[`block_use_tool`]）的 `location` 条件，解析不了是 `None`。
    ///
    /// The `location` condition of a block-use trigger ([`block_use_tool`]); `None` when it
    /// does not parse.
    location: Option<mc_bamboo_loot::LootCondition>,
    looking_at: bool,
}

#[derive(Debug, Default)]
pub(crate) struct PlayerConditions {
    conditions: std::collections::HashMap<usize, Vec<PlayerCondition>>,
    /// 配方 → 条件里写着它的 `recipe_unlocked` 判据。每个配方都有这么一条判据，学会一个就
    /// 把一千多条的条件都比一遍太慢，新玩家进服那一刻就要学。
    ///
    /// Recipe → the `recipe_unlocked` criteria naming it. Every recipe has such a criterion,
    /// and comparing all of their conditions per recipe learnt is slow; a new player learns
    /// one in the very tick of joining.
    unlocked: std::collections::HashMap<String, Vec<crate::advancements::Listener>>,
    inventory: crate::inventory_triggers::InventoryCriteria,
    entered: EnteredBlocks,
}

impl PlayerConditions {
    pub(crate) fn compile(tree: &AdvancementTree) -> Self {
        let mut map = Self {
            inventory: crate::inventory_triggers::InventoryCriteria::compile(tree),
            ..Self::default()
        };
        for (index, node) in tree.nodes.iter().enumerate() {
            for (position, (name, value)) in node.advancement.criteria.iter().enumerate() {
                if value.trigger == RECIPE_UNLOCKED {
                    let names: &[Value] = match value.conditions.get("recipes") {
                        Some(Value::Array(names)) => names,
                        Some(name) => std::slice::from_ref(name),
                        None => &[],
                    };
                    for recipe in names.iter().filter_map(Value::as_str) {
                        map.unlocked
                            .entry(qualified(recipe).into_owned())
                            .or_default()
                            .push(crate::advancements::Listener::new(index, position));
                    }
                }
                if value.trigger == ENTER_BLOCK {
                    map.entered.add(&value.conditions);
                }
                let player = value.conditions.get("player");
                let location = value
                    .conditions
                    .get("location")
                    .filter(|_| block_use_tool(&value.trigger).is_some());
                if player.is_none() && location.is_none() {
                    continue;
                }
                let looks = |condition: Option<&Value>| {
                    condition.is_some_and(|condition| condition.to_string().contains("looking_at"))
                };
                map.conditions
                    .entry(index)
                    .or_default()
                    .push(PlayerCondition {
                        criterion: name.clone(),
                        condition: player
                            .and_then(|player| mc_bamboo_loot::LootCondition::parse(player).ok()),
                        location: location.and_then(|location| {
                            mc_bamboo_loot::LootCondition::parse(location).ok()
                        }),
                        looking_at: looks(player) || looks(location),
                    });
            }
        }
        map
    }

    pub(crate) fn core() -> &'static Self {
        static CORE: std::sync::OnceLock<PlayerConditions> = std::sync::OnceLock::new();
        CORE.get_or_init(|| {
            // 内置进度里的标签照内置的展开，不看第一个用到它的线程正绑着哪个世界。
            // Tags in the built-in advancements expand to the built-in ones, whichever world the
            // first thread to get here has bound.
            let _bound = mc_bamboo_data::world_data::bind_built_in();
            Self::compile(AdvancementTree::global())
        })
    }

    pub(crate) fn inventory(&self) -> &crate::inventory_triggers::InventoryCriteria {
        &self.inventory
    }

    /// 这个事件要看哪些判据：`None` 是要看全部，`Some` 之外的一定不匹配。
    ///
    /// The criteria this event concerns: `None` means all of them, and nothing outside `Some`
    /// can match.
    fn concerned(
        &self,
        trigger: &str,
        payload: &Value,
    ) -> Option<&[crate::advancements::Listener]> {
        if trigger != RECIPE_UNLOCKED {
            return None;
        }
        let recipe = payload.get("recipe")?.as_str()?;
        Some(
            self.unlocked
                .get(&*qualified(recipe))
                .map_or(&[], Vec::as_slice),
        )
    }

    fn get(&self, index: usize, criterion: &str) -> Option<&PlayerCondition> {
        self.conditions
            .get(&index)?
            .iter()
            .find(|cached| cached.criterion == criterion)
    }
}

/// 官方每个触发器实例都先判的 `player` 谓词（`EntityPredicate.createContext(player, player)`：
/// `THIS_ENTITY` 是玩家，`ORIGIN` 是他的位置），在真实世界上用 `mc-bamboo-loot` 的条件求值：
/// 群系、结构、坐标、脚下方块、装备、视线、载具和乘客都看得到。解析不了或者求值报不支持都算
/// 不匹配。`view` 是这次事件共用的玩家视角，用完放回去。
///
/// The `player` predicate every trigger instance checks first
/// (`EntityPredicate.createContext(player, player)`: `THIS_ENTITY` is the player, `ORIGIN`
/// their position), evaluated on the real world through `mc-bamboo-loot`: biomes,
/// structures, coordinates, the block underfoot, equipment, gaze, vehicle and passengers
/// all show. An unparsable predicate or an unsupported evaluation is no match. `view` is
/// the player view shared by this event and goes back after use.
fn player_condition_holds(
    region: &Region,
    id: PlayerId,
    view: &mut Option<mc_bamboo_loot::EntityView>,
    cached: Option<&PlayerCondition>,
) -> bool {
    let Some(condition) = cached.and_then(|cached| cached.condition.as_ref()) else {
        return false;
    };
    let Some(origin) = region.players.get(&id).map(|player| player.position()) else {
        return false;
    };
    let level = crate::command::predicate_view::CommandLevel::new(region);
    let mut params = mc_bamboo_loot::LootParams::new(0.0)
        .with_origin(mc_bamboo_loot::Position::new(origin.x, origin.y, origin.z));
    params.level = Some(&level);
    params.this_entity = view.take();
    if params.this_entity.is_none() {
        return false;
    }
    let held = condition
        .test(&mc_bamboo_loot::LootContext::new(
            &params,
            region.random.source(),
        ))
        .unwrap_or(false);
    *view = params.this_entity.take();
    held
}

/// 一条事件能不能满足一个判据。`matches_trigger` 是它给对拍用的 JSON 版入口。
///
/// 本层只认识 Bamboo 已有系统能表达的条件字段；出现没建模的字段一律不算匹配，
/// 不白送判据。`player` 谓词在这里按事件里的玩家描述（[`player_descriptor`]）判；
/// 游戏里 [`fire`] 改在真实世界上判它（[`player_condition_holds`]）。
///
/// Whether one event satisfies one criterion; `matches_trigger` is its JSON entry for the
/// oracle. Only condition fields Bamboo's systems can express are understood; anything
/// unmodelled fails instead of handing out the criterion. Here the `player` predicate is
/// judged on the event's player description ([`player_descriptor`]); in game, [`fire`]
/// judges it on the real world instead ([`player_condition_holds`]).
#[cfg(any(test, feature = "oracle-samples"))]
pub(crate) fn matches(trigger: &str, payload: &Value, conditions: &Value) -> bool {
    // 全触发器共同的 `player` 谓词：官方在每个 TriggerInstance 里都检查它。事件里要带
    // 玩家描述，没带或用到没建模的条件都判不匹配。
    // The `player` predicate every trigger instance checks. The event must carry a player
    // description; without one, or with unmodelled conditions, it fails.
    if let Some(player) = conditions.get("player")
        && condition_value(player, payload.get("player")) != Some(true)
    {
        return false;
    }
    if let Some(with_tool) = block_use_tool(trigger)
        && let Some(location) = conditions.get("location")
    {
        let held = mc_bamboo_loot::LootCondition::parse(location).is_ok_and(|location| {
            location_holds(
                None,
                &mut None,
                &location,
                payload,
                with_tool,
                &mc_bamboo_blocks::random::LegacyRandom::new(0),
            )
        });
        if !held {
            return false;
        }
    }
    matches_event(trigger, payload, conditions)
}

/// [`matches`] 去掉 `player` 谓词的那一半：触发器自己的条件。
///
/// The half of [`matches`] without the `player` predicate: the trigger's own conditions.
fn matches_event(trigger: &str, payload: &Value, conditions: &Value) -> bool {
    let empty = serde_json::Map::new();
    let fields = conditions.as_object().unwrap_or(&empty);
    let object = conditions.as_object();
    let known_conditions = |allowed: &[&str]| {
        fields
            .keys()
            .all(|key| key == "player" || allowed.contains(&key.as_str()))
    };
    match trigger {
        // 官方 `SimpleCriterionTrigger` 的判据没有条件字段（或只有 player）。
        "minecraft:tick" | "minecraft:cured_zombie_villager" => {
            known_conditions(&["zombie", "villager"])
                && ["zombie", "villager"].iter().all(|key| {
                    fields.get(*key).is_none_or(|expected| {
                        entity_predicate_matches(expected, payload.get(*key))
                    })
                })
        }
        // `StartRidingTrigger`、`PlayerTrigger`（`slept_in_bed`、`voluntary_exile`）：只有
        // player 谓词。
        // `StartRidingTrigger` and `PlayerTrigger` (`slept_in_bed`, `voluntary_exile`): only
        // the player predicate.
        "minecraft:started_riding" | "minecraft:slept_in_bed" | "minecraft:voluntary_exile" => {
            known_conditions(&[])
        }
        // `ShotCrossbowTrigger` / `UsingItemTrigger`：一个物品谓词，比射出用的弩、正在用的物品。
        // `ShotCrossbowTrigger` / `UsingItemTrigger`: one item predicate on the crossbow shot
        // or the item in use.
        "minecraft:shot_crossbow" | "minecraft:using_item" => {
            known_conditions(&["item"]) && matches_item_field(conditions, payload)
        }
        // `EffectsChangedTrigger`：`effects` 是玩家现有效果的 `MobEffectsPredicate`；写了
        // `source` 时要有施加效果的实体并满足它（官方上下文为 null 时直接不匹配）。
        // `EffectsChangedTrigger`: `effects` is a `MobEffectsPredicate` on the player's active
        // effects; with `source` there must be an entity that applied the effect and it must
        // pass (vanilla fails at once on a null context).
        "minecraft:effects_changed" => {
            known_conditions(&["effects", "source"])
                && fields
                    .get("effects")
                    .is_none_or(|effects| effects_match(effects, payload.get("effects")))
                && fields
                    .get("source")
                    .is_none_or(|source| entity_predicate_matches(source, payload.get("source")))
        }
        // 方块交互类只有 `player` 和 `location`；`location` 要在那一格上求值，由调用方判
        // （游戏里 [`fire`] 在真实世界上，对拍入口 [`matches`] 在事件给的方块上）。
        // Block uses carry only `player` and `location`; `location` needs the block, so the
        // caller judges it ([`fire`] on the real world in game, [`matches`] on the event's
        // block for the oracle).
        "minecraft:placed_block"
        | "minecraft:item_used_on_block"
        | "minecraft:any_block_use"
        | "minecraft:default_block_use" => known_conditions(&["location"]),
        // 只用事件里的一个 id / 物品名字。
        "minecraft:consume_item" => {
            known_conditions(&[
                "item", "recipe", "recipes", "block", "blocks", "id", "location", "biome",
            ]) && matches_item_or_id(conditions, payload)
        }
        "minecraft:recipe_unlocked" => {
            known_conditions(&["recipes"])
                && fields
                    .get("recipes")
                    .is_some_and(|set| id_set_contains(set, payload.get("recipe")))
        }
        "minecraft:recipe_crafted" | "minecraft:crafter_recipe_crafted" => {
            let event_key = if trigger == "minecraft:recipe_crafted" {
                "recipe_id"
            } else {
                "recipes"
            };
            known_conditions(&["recipes", "ingredients"])
                && recipe_crafted_matches(fields, payload, event_key)
        }
        // 游戏里不走这里，见 [`crate::inventory_triggers`]。
        // Not used in game, see [`crate::inventory_triggers`].
        #[cfg(any(test, feature = "oracle-samples"))]
        crate::inventory_triggers::INVENTORY_CHANGED => {
            crate::inventory_triggers::matches_event(conditions, payload)
        }
        "minecraft:location" => location_matches(conditions, payload),
        // `PlayerKilledEntityTrigger`：被杀实体的实体谓词，加上 `killing_blow` 的
        // `DamageSourcePredicate`（标签、直接实体、造成者、`is_direct`）。
        // `PlayerKilledEntityTrigger`: the victim's entity predicate plus the
        // `killing_blow` `DamageSourcePredicate` (tags, direct entity, cause, `is_direct`).
        "minecraft:player_killed_entity" | "minecraft:kill_mob_near_sculk_catalyst" => {
            known_conditions(&["entity", "killing_blow"])
                && entity_field_matches(conditions, payload, "entity")
                && fields
                    .get("killing_blow")
                    .is_none_or(|blow| damage_source_matches(blow, payload.get("killing_blow")))
        }
        // `PlayerHurtEntityTrigger`：`damage` 的 `DamagePredicate`（[`damage_matches`]）和受伤
        // 实体的条件。
        // `PlayerHurtEntityTrigger`: the `damage` `DamagePredicate` ([`damage_matches`]) and
        // the hurt entity's condition.
        "minecraft:player_hurt_entity" => {
            known_conditions(&["entity", "damage"])
                && fields
                    .get("damage")
                    .is_none_or(|damage| damage_matches(damage, payload.get("damage")))
                && entity_field_matches(conditions, payload, "entity")
        }
        "minecraft:player_interacted_with_entity" => {
            known_conditions(&["item", "entity"])
                && fields.get("item").is_none_or(|expected| {
                    let actual = payload.get("item");
                    if actual.is_some_and(Value::is_object) {
                        item_stack_matches(expected, actual)
                    } else {
                        item_predicate_matches(expected, actual)
                    }
                })
                && entity_field_matches(conditions, payload, "entity")
        }
        "minecraft:player_sheared_equipment" => {
            known_conditions(&["item", "entity"])
                && matches_item_field(conditions, payload)
                && entity_field_matches(conditions, payload, "entity")
        }
        // `DistanceTrigger`（`ride_entity_in_lava`）：进岩浆时的位置到此刻位置的距离谓词；
        // `start_position` 的位置谓词没建模。
        // `DistanceTrigger` (`ride_entity_in_lava`): the distance predicate from where the
        // vehicle entered lava to now; the `start_position` location predicate is unmodelled.
        "minecraft:ride_entity_in_lava" => {
            known_conditions(&["distance", "start_position"])
                && !fields.contains_key("start_position")
                && fields.get("distance").is_none_or(|expected| {
                    distance_between(payload.get("start"), payload.get("end"))
                        .is_some_and(|actual| distance_matches(expected, Some(&actual)))
                })
        }
        // 交易：`TradeTrigger` 判据带结果物品谓词和村民实体谓词。
        "minecraft:villager_trade" => {
            known_conditions(&["item", "villager"])
                && fields
                    .get("item")
                    .is_none_or(|item| item_predicate_matches(item, payload.get("item")))
                && fields.get("villager").is_none_or(|villager| {
                    entity_predicate_matches(villager, payload.get("villager"))
                })
        }
        // 下面这一组是本期新接的入口。
        "minecraft:enchanted_item" => {
            known_conditions(&["item", "levels"])
                && matches_item_field(conditions, payload)
                && min_max_matches(fields.get("levels"), payload.get("level"))
        }
        // `UsedTotemTrigger`：只有一个物品谓词，比用掉的那件。
        // `UsedTotemTrigger`: a single item predicate against the item used.
        "minecraft:used_totem" => {
            known_conditions(&["item"]) && matches_item_field(conditions, payload)
        }
        "minecraft:item_durability_changed" => {
            known_conditions(&["item", "durability", "delta"])
                && matches_item_field(conditions, payload)
        }
        "minecraft:filled_bucket" => {
            known_conditions(&["item"]) && matches_item_field(conditions, payload)
        }
        // `EnterBlockTrigger`：方块 HolderSet；`state` 官方判据没用到，出现就不匹配。
        // `EnterBlockTrigger`: the block holder set; `state` is unused by the official criteria
        // and fails when present.
        ENTER_BLOCK => {
            known_conditions(&["blocks"])
                && fields
                    .get("blocks")
                    .is_none_or(|set| block_set_matches(set, payload.get("block")))
        }
        "minecraft:tame_animal" | "minecraft:summoned_entity" => {
            known_conditions(&["entity"]) && entity_field_matches(conditions, payload, "entity")
        }
        "minecraft:bred_animals" => {
            known_conditions(&["child", "parent", "partner"])
                && ["child", "parent", "partner"].iter().all(|key| {
                    fields.get(*key).is_none_or(|expected| {
                        entity_predicate_matches(expected, payload.get(*key))
                    })
                })
        }
        "minecraft:entity_killed_player" => {
            known_conditions(&["entity", "killing_blow"])
                && fields.get("killing_blow").is_none()
                && entity_field_matches(conditions, payload, "entity")
        }
        // `EntityHurtPlayerTrigger`：同一套 `DamagePredicate`。
        // `EntityHurtPlayerTrigger`: the same `DamagePredicate`.
        "minecraft:entity_hurt_player" => {
            known_conditions(&["damage"])
                && fields
                    .get("damage")
                    .is_none_or(|damage| damage_matches(damage, payload.get("damage")))
        }
        "minecraft:killed_by_arrow" => {
            known_conditions(&["fired_from_weapon", "victims", "unique_entity_types"])
                && fields.get("victims").is_none_or(|victims| {
                    victims.as_array().is_some_and(|expected| {
                        let actual = payload.get("victims").and_then(Value::as_array);
                        actual.is_some_and(|actual| {
                            actual.len() >= expected.len()
                                && expected.iter().enumerate().all(|(index, value)| {
                                    entity_predicate_matches(value, actual.get(index))
                                })
                        })
                    })
                })
                && fields.get("fired_from_weapon").is_none_or(|weapon| {
                    item_predicate_matches(weapon, payload.get("fired_from_weapon"))
                })
                && min_max_matches(
                    fields.get("unique_entity_types"),
                    payload.get("unique_entity_types"),
                )
        }
        "minecraft:fall_from_height" => {
            known_conditions(&["start_position", "distance"])
                && fields.get("start_position").is_none_or(|start| {
                    let Some(position) = start.get("position") else {
                        return false;
                    };
                    bound_matches(
                        position.get("y"),
                        payload.get("start_y").and_then(Value::as_f64),
                    )
                })
                && fields.get("distance").is_none_or(|distance| {
                    bound_matches(
                        distance.get("y"),
                        payload
                            .get("distance")
                            .and_then(|d| d.get("y"))
                            .and_then(Value::as_f64),
                    )
                })
        }
        "minecraft:thrown_item_picked_up_by_player"
        | "minecraft:thrown_item_picked_up_by_entity" => {
            known_conditions(&["item", "entity"])
                && fields
                    .get("item")
                    .is_none_or(|item| item_stack_matches(item, payload.get("item")))
                && entity_field_matches(conditions, payload, "entity")
        }
        // `FishingRodHookedTrigger`：`rod`、`entity`（被钩实体或浮漂）与 `item`（钓上物品或被钩掉落物）。
        "minecraft:fishing_rod_hooked" => {
            known_conditions(&["rod", "entity", "item"])
                && fields
                    .get("rod")
                    .is_none_or(|rod| item_predicate_matches(rod, payload.get("rod")))
                && fields
                    .get("entity")
                    .is_none_or(|entity| entity_predicate_matches(entity, payload.get("entity")))
                && fields.get("item").is_none_or(|expected| {
                    let hooked_match = payload
                        .get("hooked_item")
                        .is_some_and(|actual| item_predicate_matches(expected, Some(actual)));
                    let caught_match =
                        payload
                            .get("items")
                            .and_then(Value::as_array)
                            .is_some_and(|items| {
                                items
                                    .iter()
                                    .any(|actual| item_predicate_matches(expected, Some(actual)))
                            });
                    hooked_match || caught_match
                })
        }
        // `UsedEnderEyeTrigger`：`distance` 是 `MinMaxBounds.Doubles`，按水平距离平方判定。
        "minecraft:used_ender_eye" => {
            known_conditions(&["distance"])
                && bound_sqr_matches(
                    fields.get("distance"),
                    payload.get("distance_sqr").and_then(Value::as_f64),
                )
        }
        // `TargetBlockTrigger`：信号强度满足 `signal_strength` 整数区间，弹射物满足
        // `projectile` 实体谓词（上下文原点是玩家）。
        // `TargetBlockTrigger`: the signal meets `signal_strength` and the projectile meets the
        // `projectile` entity predicate (the context origin is the player).
        "minecraft:target_hit" => {
            known_conditions(&["signal_strength", "projectile"])
                && min_max_matches(
                    fields.get("signal_strength"),
                    payload.get("signal_strength"),
                )
                && entity_field_matches(conditions, payload, "projectile")
        }
        // `ConstructBeaconTrigger`：塔层数满足 `level` 整数区间（精确值或 min/max）。
        "minecraft:construct_beacon" => {
            known_conditions(&["level"])
                && min_max_matches(fields.get("level"), payload.get("level"))
        }
        // `ChangeDimensionTrigger`：`from` / `to` 是可空的维度键，写了就要相同。
        // `ChangeDimensionTrigger`: `from` / `to` are optional dimension keys
        // that must match when given.
        "minecraft:changed_dimension" => {
            known_conditions(&["from", "to"])
                && ["from", "to"].iter().all(|key| {
                    fields
                        .get(*key)
                        .is_none_or(|expected| same_dimension(expected, payload.get(*key)))
                })
        }
        // `DistanceTrigger`（`NETHER_TRAVEL`）：`start_position` 是起点的位置谓词，`distance`
        // 是起点到玩家现在位置的 `DistancePredicate`。
        // `DistanceTrigger` (`NETHER_TRAVEL`): `start_position` is a location
        // predicate on the start, `distance` a `DistancePredicate` from the
        // start to where the player is now.
        "minecraft:nether_travel" => {
            known_conditions(&["start_position", "distance"])
                && fields.get("start_position").is_none_or(|start| {
                    payload
                        .get("start")
                        .is_some_and(|actual| location_matches(start, actual))
                })
                && fields
                    .get("distance")
                    .is_none_or(|distance| distance_matches(distance, payload.get("distance")))
        }
        // `SpearMobsTrigger`：`count` 是正整数，这一击刺中（还活着）的实体数不少于它。
        // `SpearMobsTrigger`: `count` is a positive int; the stabbed (still alive) entities
        // of this hit must reach it.
        "minecraft:spear_mobs" => {
            known_conditions(&["count"])
                && fields.get("count").is_none_or(|count| {
                    count.as_i64().is_some_and(|count| {
                        payload
                            .get("count")
                            .and_then(Value::as_i64)
                            .is_some_and(|actual| actual >= count)
                    })
                })
        }
        // `PlayerTrigger`（`RAID_WIN`、`AVOID_VIBRATION`）只有 player；`BrewedPotionTrigger`
        // 的 `potion` 官方判据没用到，不建模。
        // `PlayerTrigger` (`RAID_WIN`, `AVOID_VIBRATION`) only has `player`; the official
        // criteria never use `BrewedPotionTrigger.potion`, so it is not modelled.
        "minecraft:hero_of_the_village"
        | "minecraft:avoid_vibration"
        | "minecraft:brewed_potion" => known_conditions(&[]),
        // `LootTableTrigger`：解包的表在 `loot_tables` 这个 HolderSet 里。
        // `LootTableTrigger`: the unpacked table is in the `loot_tables` holder set.
        "minecraft:player_generates_container_loot" => {
            known_conditions(&["loot_tables"])
                && fields
                    .get("loot_tables")
                    .is_some_and(|set| id_set_contains(set, payload.get("loot_table")))
        }
        // `LevitationTrigger`：漂浮开始的位置到此刻位置的 `DistancePredicate`，持续刻数的整数区间。
        // `LevitationTrigger`: the distance from where levitation started to now, and the
        // integer bounds on the elapsed ticks.
        "minecraft:levitation" => {
            known_conditions(&["distance", "duration"])
                && fields.get("distance").is_none_or(|expected| {
                    distance_between(payload.get("start"), payload.get("end"))
                        .is_some_and(|actual| distance_matches(expected, Some(&actual)))
                })
                && min_max_matches(fields.get("duration"), payload.get("duration"))
        }
        // `SlideDownBlockTrigger`：方块 HolderSet；`state` 官方判据没用到，出现就不匹配。
        // `SlideDownBlockTrigger`: the block holder set; `state` is unused by the official
        // criteria and fails when present.
        "minecraft:slide_down_block" => {
            known_conditions(&["blocks", "state"])
                && !fields.contains_key("state")
                && fields
                    .get("blocks")
                    .is_none_or(|set| block_set_matches(set, payload.get("block")))
        }
        // `BeeNestDestroyedTrigger`：方块、工具（完整的 `ItemPredicate`）、巢里剩下的蜂数。
        // `BeeNestDestroyedTrigger`: the block, the tool (a full `ItemPredicate`) and the
        // bees left inside.
        "minecraft:bee_nest_destroyed" => {
            known_conditions(&["blocks", "state", "item", "num_bees_inside"])
                && !fields.contains_key("state")
                && fields
                    .get("blocks")
                    .is_none_or(|set| block_set_matches(set, payload.get("block")))
                && fields
                    .get("item")
                    .is_none_or(|item| item_stack_matches(item, payload.get("item")))
                && min_max_matches(
                    fields.get("num_bees_inside"),
                    payload.get("num_bees_inside"),
                )
        }
        // `LightningStrikeTrigger`：闪电本身（原点是玩家）和至少一个旁观者各满足条件。
        // `LightningStrikeTrigger`: the bolt (origin at the player) and at least one bystander.
        "minecraft:lightning_strike" => {
            known_conditions(&["lightning", "bystander"])
                && entity_field_matches(conditions, payload, "lightning")
                && fields.get("bystander").is_none_or(|expected| {
                    payload
                        .get("bystanders")
                        .and_then(Value::as_array)
                        .is_some_and(|list| {
                            list.iter()
                                .any(|entity| entity_predicate_matches(expected, Some(entity)))
                        })
                })
        }
        // `ChanneledLightningTrigger`：`victims` 里每个谓词都要命中这一刻被劈的某个实体。
        // `ChanneledLightningTrigger`: every `victims` predicate must hit some entity struck
        // this tick.
        "minecraft:channeled_lightning" => {
            known_conditions(&["victims"])
                && fields.get("victims").is_none_or(|expected| {
                    let struck = payload.get("victims").and_then(Value::as_array);
                    expected.as_array().is_some_and(|expected| {
                        expected.iter().all(|predicate| {
                            struck.is_some_and(|list| {
                                list.iter()
                                    .any(|entity| entity_predicate_matches(predicate, Some(entity)))
                            })
                        })
                    })
                })
        }
        // `FallAfterExplosionTrigger`：被炸到的位置到开始下落位置的距离，炸它的实体；
        // `start_position` 的位置谓词官方判据没用到，出现就不匹配。
        // `FallAfterExplosionTrigger`: the distance from the impact to where the fall began
        // and the exploding entity; `start_position` is unused officially and fails.
        "minecraft:fall_after_explosion" => {
            known_conditions(&["start_position", "distance", "cause"])
                && !fields.contains_key("start_position")
                && fields.get("distance").is_none_or(|expected| {
                    distance_between(payload.get("start"), payload.get("end"))
                        .is_some_and(|actual| distance_matches(expected, Some(&actual)))
                })
                && entity_field_matches(conditions, payload, "cause")
        }
        // `ItemUsedOnLocationTrigger`（悦灵把东西丢到方块上）：`location` 是一条
        // `ADVANCEMENT_LOCATION` 上下文的战利品条件，这里认 `all_of` / `any_of` /
        // `inverted`、只写了方块集合的 `location_check` 和 `match_tool`。
        // `ItemUsedOnLocationTrigger` (an allay dropping an item on a block): `location` is a
        // loot condition in the `ADVANCEMENT_LOCATION` context; `all_of` / `any_of` /
        // `inverted`, a blocks-only `location_check` and `match_tool` are understood.
        "minecraft:allay_drop_item_on_block" => {
            known_conditions(&["location"])
                && fields.get("location").is_none_or(|location| {
                    location_condition_value(location, payload) == Some(true)
                })
        }
        _ => object.is_some_and(|map| map.is_empty()),
    }
}

/// 维度键按 `Identifier.parse` 比（不带命名空间的 `the_nether` 也算下界）。
///
/// Compare dimension keys as `Identifier.parse` does (`the_nether` without a
/// namespace is the nether too).
fn same_dimension(expected: &Value, actual: Option<&Value>) -> bool {
    let (Some(expected), Some(actual)) = (expected.as_str(), actual.and_then(Value::as_str)) else {
        return false;
    };
    match (
        mc_bamboo_core::DimId::from_key(expected),
        mc_bamboo_core::DimId::from_key(actual),
    ) {
        (Some(expected), Some(actual)) => expected == actual,
        _ => expected == actual,
    }
}

/// `ServerPlayer.triggerDimensionChangeTriggers` 的两个事件：`CHANGED_DIMENSION(from, to)`，
/// 从下界回主世界且记着进下界的位置时 `NETHER_TRAVEL(进下界的位置)`（距离量到玩家现在的位置）。
///
/// The two events of `ServerPlayer.triggerDimensionChangeTriggers`:
/// `CHANGED_DIMENSION(from, to)`, and `NETHER_TRAVEL(entered position)`
/// (measured to the player's position now) when returning from the nether to
/// the overworld with an entered position recorded.
pub(crate) fn record_dimension_change(
    region: &mut Region,
    player: PlayerId,
    from: mc_bamboo_core::DimId,
    to: mc_bamboo_core::DimId,
    entered_nether: Option<mc_bamboo_core::Vec3>,
    now: mc_bamboo_core::Vec3,
) {
    record(
        region,
        player,
        "minecraft:changed_dimension",
        serde_json::json!({"from": from.key(), "to": to.key()}),
    );
    if from == mc_bamboo_core::DimId::Nether
        && to == mc_bamboo_core::DimId::Overworld
        && let Some(start) = entered_nether
    {
        let (dx, dy, dz) = (start.x - now.x, start.y - now.y, start.z - now.z);
        record(
            region,
            player,
            "minecraft:nether_travel",
            serde_json::json!({
                "start": {"x": start.x, "y": start.y, "z": start.z, "dimension": to.key()},
                "distance": {
                    "x": dx.abs(),
                    "y": dy.abs(),
                    "z": dz.abs(),
                    "horizontal_sqr": dx * dx + dz * dz,
                    "absolute_sqr": dx * dx + dy * dy + dz * dz,
                },
            }),
        );
    }
}

/// 官方 `Criterion.CODEC` 实例的判定对拍入口。事件和条件都是 JSON 文本。
#[cfg(any(test, feature = "oracle-samples"))]
pub fn matches_trigger(trigger: &str, event: &str, conditions: &str) -> bool {
    let payload = event.split_once('|').map(|(_, json)| json).unwrap_or("{}");
    let payload: Value = serde_json::from_str(payload).unwrap_or(Value::Null);
    let conditions: Value = serde_json::from_str(conditions).unwrap_or(Value::Null);
    matches(trigger, &payload, &conditions)
}

/// JSON 里的 `id` / `item` / `recipe` / `block` 等字段和事件同名字段相等时算匹配，
/// 也接受 `{"item":{"items":"..."}}` 这种 ItemPredicate。
fn matches_item_or_id(conditions: &Value, payload: &Value) -> bool {
    let keys = [
        "item", "recipe", "recipes", "block", "blocks", "id", "location", "biome",
    ];
    keys.iter().all(|&key| {
        let Some(expected) = conditions.get(key) else {
            return true;
        };
        let Some(actual) = payload.get(key) else {
            return false;
        };
        expected == actual || item_predicate_matches(expected, Some(actual))
    })
}

/// 配方标签在加载时展开。每条原料谓词消费一个尚未匹配的输入格。
/// Recipe tags are expanded at load time. Each predicate consumes a distinct input slot.
fn recipe_crafted_matches(
    fields: &serde_json::Map<String, Value>,
    payload: &Value,
    event_key: &str,
) -> bool {
    if !fields
        .get("recipes")
        .is_some_and(|set| id_set_contains(set, payload.get(event_key)))
    {
        return false;
    }
    let Some(predicates) = fields.get("ingredients") else {
        return true;
    };
    let Some(predicates) = predicates.as_array() else {
        return false;
    };
    let mut items: Vec<&Value> = payload
        .get("ingredients")
        .and_then(Value::as_array)
        .map(|items| items.iter().collect())
        .unwrap_or_default();
    predicates.iter().all(|predicate| {
        let found = items
            .iter()
            .position(|item| item_predicate_matches(predicate, Some(item)));
        found.map(|index| items.remove(index)).is_some()
    })
}

/// `item` / `recipes` 字段：条件里的物品 / 配方 HolderSet 和事件里的名字。
fn matches_item_field(conditions: &Value, payload: &Value) -> bool {
    for key in ["item", "recipes"] {
        let Some(expected) = conditions.get(key) else {
            continue;
        };
        let Some(actual) = payload.get(key) else {
            return false;
        };
        if !item_predicate_matches(expected, Some(actual)) {
            return false;
        }
    }
    true
}

/// `MinMaxBounds.Doubles` 的 `{"min": ...}` / `{"max": ...}`。
fn bound_matches(expected: Option<&Value>, actual: Option<f64>) -> bool {
    let Some(expected) = expected else {
        return true;
    };
    let Some(actual) = actual else {
        return false;
    };
    let min_ok = expected
        .get("min")
        .and_then(Value::as_f64)
        .is_none_or(|min| actual >= min);
    let max_ok = expected
        .get("max")
        .and_then(Value::as_f64)
        .is_none_or(|max| actual <= max);
    min_ok && max_ok
}

/// `MinMaxBounds.Doubles.matchesSqr`：比较 `distance_sqr` 与 `min^2` / `max^2`。
///
/// `MinMaxBounds.Doubles.matchesSqr`: compare `distance_sqr` against `min^2` and `max^2`.
fn bound_sqr_matches(expected: Option<&Value>, actual_sqr: Option<f64>) -> bool {
    let Some(expected) = expected else {
        return true;
    };
    let Some(actual_sqr) = actual_sqr else {
        return false;
    };
    if let Some(exact) = expected.as_f64() {
        return actual_sqr == exact * exact;
    }
    let min_ok = expected
        .get("min")
        .and_then(Value::as_f64)
        .is_none_or(|min| actual_sqr >= min * min);
    let max_ok = expected
        .get("max")
        .and_then(Value::as_f64)
        .is_none_or(|max| actual_sqr <= max * max);
    min_ok && max_ok
}

/// 一个 `ItemPredicate`（或单个名字、名字数组）和事件里的物品名字比。
fn item_predicate_matches(expected: &Value, actual: Option<&Value>) -> bool {
    let Some(actual) = actual.and_then(Value::as_str) else {
        return false;
    };
    let names: Vec<&str> = match expected {
        Value::String(name) => vec![name.as_str()],
        Value::Array(names) => names.iter().filter_map(Value::as_str).collect(),
        Value::Object(_) => match expected.get("items") {
            Some(Value::String(name)) => vec![name.as_str()],
            Some(Value::Array(names)) => names.iter().filter_map(Value::as_str).collect(),
            _ => Vec::new(),
        },
        _ => Vec::new(),
    };
    names.iter().any(|name| {
        *name == actual
            || name.strip_prefix('#').is_some_and(|tag| {
                mc_bamboo_data::item_tag(tag).is_some_and(|ids| {
                    ids.iter().any(|&id| {
                        mc_bamboo_data::items::ITEMS
                            .get(id as usize)
                            .is_some_and(|item| item.name == actual)
                    })
                })
            })
    })
}

/// 方块的 `HolderSet`（一个名字、`#标签` 或名字列表）里有没有事件里的方块。
///
/// Whether the event's block is in a block `HolderSet` (a name, a `#tag` or a list).
fn block_set_matches(expected: &Value, actual: Option<&Value>) -> bool {
    let Some(block) = actual
        .and_then(Value::as_str)
        .and_then(mc_bamboo_loot::block_id)
    else {
        return false;
    };
    mc_bamboo_loot::holder_set(expected, mc_bamboo_loot::Registry::Block, "advancement")
        .is_ok_and(|ids| ids.contains(&block))
}

/// 与单个或一组注册名比较，省略命名空间时补 `minecraft:`。
/// Compare a single identifier or a list, applying the default namespace.
fn id_set_contains(expected: &Value, actual: Option<&Value>) -> bool {
    let Some(actual) = actual.and_then(Value::as_str) else {
        return false;
    };
    let actual = qualified(actual);
    let same = |name: &Value| name.as_str().is_some_and(|name| qualified(name) == actual);
    match expected {
        Value::Array(names) => names.iter().any(same),
        name => same(name),
    }
}

/// 官方 `MobEffectsPredicate.matches(Map)`：条件里的每个效果玩家都要有，并且满足等级、
/// 时长（`MinMaxBounds.Ints`）和写了的 `ambient` / `visible`。事件里的效果是
/// `[{"id", "amplifier", "duration", "ambient", "visible"}]`。
///
/// Vanilla `MobEffectsPredicate.matches(Map)`: the player must have every effect in the
/// condition, meeting the amplifier and duration (`MinMaxBounds.Ints`) and any `ambient` /
/// `visible` given. The event's effects are `[{"id", "amplifier", "duration", "ambient",
/// "visible"}]`.
fn effects_match(expected: &Value, actual: Option<&Value>) -> bool {
    let Some(expected) = expected.as_object() else {
        return false;
    };
    let active = actual.and_then(Value::as_array);
    expected.iter().all(|(effect, predicate)| {
        let effect = qualified(effect);
        let Some(instance) = active.and_then(|active| {
            active.iter().find(|instance| {
                instance
                    .get("id")
                    .and_then(Value::as_str)
                    .is_some_and(|id| qualified(id) == effect)
            })
        }) else {
            return false;
        };
        let flag = |key: &str| {
            predicate
                .get(key)
                .is_none_or(|wanted| wanted.as_bool() == instance.get(key).and_then(Value::as_bool))
        };
        min_max_matches(predicate.get("amplifier"), instance.get("amplifier"))
            && min_max_matches(predicate.get("duration"), instance.get("duration"))
            && flag("ambient")
            && flag("visible")
    })
}

fn qualified(name: &str) -> std::borrow::Cow<'_, str> {
    if name.contains(':') {
        std::borrow::Cow::Borrowed(name)
    } else {
        std::borrow::Cow::Owned(format!("minecraft:{name}"))
    }
}

/// 官方 `ItemPredicate.test`：用 `mc-bamboo-loot` 的完整物品谓词（物品集合、数量、精确组件、
/// 部分谓词）判事件里的物品。物品是一个名字，或者 `ItemStack.CODEC` 形状的
/// `{"id", "count", "components"}`。
///
/// The official `ItemPredicate.test` through the full item predicate of `mc-bamboo-loot`
/// (items, count, exact components, sub-predicates). The event's item is a name or an
/// `ItemStack.CODEC` shaped `{"id", "count", "components"}`.
fn item_stack_matches(expected: &Value, actual: Option<&Value>) -> bool {
    let Some(stack) = actual.and_then(loot_stack_of) else {
        return false;
    };
    mc_bamboo_loot::ItemPredicate::parse(expected, "advancement")
        .and_then(|predicate| predicate.matches(&stack))
        .unwrap_or(false)
}

fn loot_stack_of(value: &Value) -> Option<mc_bamboo_loot::LootStack> {
    let (id, count, components) = match value {
        Value::String(id) => (id.as_str(), 1, None),
        Value::Object(map) => (
            map.get("id")?.as_str()?,
            map.get("count")
                .and_then(Value::as_i64)
                .and_then(|count| i32::try_from(count).ok())
                .unwrap_or(1),
            map.get("components").and_then(Value::as_object),
        ),
        _ => return None,
    };
    let mut stack = mc_bamboo_loot::LootStack::new(mc_bamboo_loot::item_id(id)?, count);
    for (name, component) in components.into_iter().flatten() {
        stack.set_component(name, component.clone());
    }
    Some(stack)
}

/// 一堆游戏物品写成 `ItemStack.CODEC` 的形状，给 [`item_stack_matches`] 用。
///
/// A game stack in the `ItemStack.CODEC` shape, for [`item_stack_matches`].
pub(crate) fn item_stack_json(stack: &ItemStack) -> Value {
    use mc_bamboo_protocol::components::PatchEntry;
    let patch = stack.patch();
    let mut components = crate::loot_stacks::component_json(&patch);
    for (kind, entry) in patch.entries() {
        if matches!(entry, PatchEntry::Removed)
            && let Some(name) =
                mc_bamboo_data::registries::data_component_type::NAMES.get(*kind as usize)
        {
            components.insert(format!("!{name}"), serde_json::json!({}));
        }
    }
    serde_json::json!({
        "id": item_name(stack.item),
        "count": stack.count,
        "components": components,
    })
}

/// `ItemUsedOnLocationTrigger` 的 `location` 条件对事件求值：事件给出那一格的方块名
/// （`block`）和物品（`item`）。`None` 是用到了没建模的条件。
///
/// Evaluates the `location` condition of `ItemUsedOnLocationTrigger` against the event's
/// block name (`block`) and item (`item`). `None` means an unmodelled condition.
fn location_condition_value(condition: &Value, payload: &Value) -> Option<bool> {
    let all = |terms: &[Value]| {
        terms.iter().try_fold(true, |all, term| {
            Some(location_condition_value(term, payload)? && all)
        })
    };
    let map = match condition {
        Value::Array(terms) => return all(terms),
        Value::Object(map) => map,
        _ => return None,
    };
    match map.get("type").and_then(Value::as_str)? {
        "minecraft:all_of" => all(map.get("terms")?.as_array()?),
        "minecraft:any_of" => map
            .get("terms")?
            .as_array()?
            .iter()
            .try_fold(false, |any, term| {
                Some(location_condition_value(term, payload)? || any)
            }),
        "minecraft:inverted" => location_condition_value(map.get("term")?, payload).map(|v| !v),
        "minecraft:location_check" => {
            // 只认不偏移、谓词里只有 `block.blocks` 的写法。
            // Only an unshifted check whose predicate is `block.blocks` alone.
            if map
                .keys()
                .any(|key| !matches!(key.as_str(), "type" | "predicate"))
            {
                return None;
            }
            let predicate = map.get("predicate")?.as_object()?;
            if predicate.keys().any(|key| key != "block") {
                return None;
            }
            let Some(block) = predicate.get("block") else {
                return Some(true);
            };
            let block = block.as_object()?;
            if block.keys().any(|key| key != "blocks") {
                return None;
            }
            Some(
                block
                    .get("blocks")
                    .is_none_or(|set| block_set_matches(set, payload.get("block"))),
            )
        }
        "minecraft:match_tool" => Some(
            map.get("predicate")
                .is_none_or(|predicate| item_stack_matches(predicate, payload.get("item"))),
        ),
        _ => None,
    }
}

/// `MinMaxBounds.Ints`：`{"min": n}` / `{"max": n}` / 一个整数 / 缺省。
fn min_max_matches(expected: Option<&Value>, actual: Option<&Value>) -> bool {
    let Some(expected) = expected else {
        return true;
    };
    let Some(actual) = actual.and_then(Value::as_i64) else {
        return false;
    };
    if let Some(exact) = expected.as_i64() {
        return exact == actual;
    }
    let min_ok = expected
        .get("min")
        .and_then(Value::as_i64)
        .is_none_or(|min| actual >= min);
    let max_ok = expected
        .get("max")
        .and_then(Value::as_i64)
        .is_none_or(|max| actual <= max);
    min_ok && max_ok
}

/// 官方 `LocationTrigger`：条件里的 `position` / `biome` / `dimension` 都要对得上。
fn location_matches(conditions: &Value, payload: &Value) -> bool {
    // `location` / `position` / `smokey` / `light` 等本层没建模：出现就不算匹配。
    let known = [
        "biome",
        "dimension",
        "feature",
        "position",
        "x",
        "y",
        "z",
        "player",
    ];
    if conditions
        .as_object()
        .is_some_and(|map| map.keys().any(|key| !known.contains(&key.as_str())))
    {
        return false;
    }
    for key in ["biome", "dimension", "feature"] {
        if let Some(expected) = conditions.get(key)
            && payload.get(key) != Some(expected)
        {
            return false;
        }
    }
    if let Some(position) = conditions.get("position") {
        // 只有数据包给了明确坐标时才比较，范围谓词留给战利品层的谓词实现。
        for key in ["x", "y", "z"] {
            if let (Some(expected), Some(actual)) = (
                position.get(key).and_then(Value::as_f64),
                payload.get(key).and_then(Value::as_f64),
            ) && expected != actual
            {
                return false;
            }
        }
    }
    true
}

/// 26.3 的实体条件字段：`{"type":"minecraft:entity_properties","predicate":{...}}`，或者
/// `inverted` / `any_of` / `all_of` 套着它。事件里的实体描述见 [`entity_predicate_value`]。
fn entity_predicate_matches(expected: &Value, actual: Option<&Value>) -> bool {
    condition_value(expected, actual) == Some(true)
}

/// 一条 `LootItemCondition`（或条件数组，全部成立）对事件里的一个实体求值。`None` 表示用到了
/// 没建模的条件或字段：调用方一律按不匹配处理，套在 `inverted` 里也不会翻成匹配。
///
/// Evaluates a `LootItemCondition` (or an array of them, all required) against one entity of
/// the event. `None` means an unmodelled condition or field: callers treat it as a mismatch,
/// and an `inverted` around it does not turn it into a match.
fn condition_value(expected: &Value, actual: Option<&Value>) -> Option<bool> {
    let all = |terms: &[Value]| {
        terms.iter().try_fold(true, |all, term| {
            Some(condition_value(term, actual)? && all)
        })
    };
    match expected {
        Value::Array(terms) => all(terms),
        Value::Object(map) => match map.get("type").and_then(Value::as_str) {
            Some("minecraft:inverted") => condition_value(map.get("term")?, actual).map(|v| !v),
            Some("minecraft:any_of") => map
                .get("terms")?
                .as_array()?
                .iter()
                .try_fold(false, |any, term| {
                    Some(condition_value(term, actual)? || any)
                }),
            Some("minecraft:all_of") => all(map.get("terms")?.as_array()?),
            Some("minecraft:entity_properties") => {
                if map
                    .get("entity")
                    .and_then(Value::as_str)
                    .is_some_and(|entity| entity != "this")
                {
                    return None;
                }
                let actual = actual.filter(|actual| !actual.is_null())?;
                match map.get("predicate") {
                    None => Some(true),
                    Some(predicate) => entity_predicate_value(predicate, actual),
                }
            }
            // 没写 `type` 的是直接给出的实体谓词（`EntityPredicate.ADVANCEMENT_CODEC` 的另一种写法）。
            // Without `type` it is a bare entity predicate (the other `ADVANCEMENT_CODEC` form).
            None => entity_predicate_value(expected, actual.filter(|actual| !actual.is_null())?),
            Some(_) => None,
        },
        _ => None,
    }
}

/// 26.3 的实体谓词（`minecraft:` 子谓词表）对一份实体描述求值。描述是 `{"type": 名字}`，
/// 另可带 `dimension`（所在维度）、`flags`（`is_baby` 等）、`vehicle`（载具描述，`null` 是
/// 没骑东西）、`equipment`（槽位名 → 物品名，空槽不写）和 `distance`；描述里没给的字段算没建模。
///
/// Evaluates a 26.3 entity predicate (the `minecraft:` sub-predicate map) against an entity
/// description: `{"type": name}` plus optional `dimension`, `flags` (`is_baby` and so on),
/// `vehicle` (a description, `null` when riding nothing), `equipment` (slot name to item
/// name, empty slots left out) and `distance`. Fields missing from the description count as
/// unmodelled.
fn entity_predicate_value(predicate: &Value, actual: &Value) -> Option<bool> {
    let actual_type = actual
        .get("type")
        .and_then(Value::as_str)
        .or_else(|| actual.as_str())
        .unwrap_or("");
    let mut matched = true;
    for (key, wanted) in predicate.as_object()? {
        let ok = match key.as_str() {
            // 一个名字、`#标签` 或列表（`EntityTypePredicate` 的 HolderSet）。
            // A name, a `#tag` or a list (the `EntityTypePredicate` holder set).
            "minecraft:entity_type" => {
                let id = mc_bamboo_loot::entity_type_id(actual_type);
                let ids = mc_bamboo_loot::holder_set(
                    wanted,
                    mc_bamboo_loot::Registry::EntityType,
                    "advancement",
                )
                .ok()?;
                id.is_some_and(|id| ids.contains(&id))
            }
            // `LightningBoltPredicate`：不是闪电就不匹配；`blocks_set_on_fire` 比这道闪电引着的
            // 格数，`entity_struck` 没建模。
            // `LightningBoltPredicate`: false for anything but a bolt; `blocks_set_on_fire`
            // compares the bolt's fire count, `entity_struck` is unmodelled.
            "minecraft:type_specific/lightning" => {
                if actual_type != "minecraft:lightning_bolt" {
                    false
                } else {
                    let facts = actual.get("lightning")?;
                    let mut all = true;
                    for (field, expected) in wanted.as_object()? {
                        all &= match field.as_str() {
                            "blocks_set_on_fire" => {
                                min_max_matches(Some(expected), facts.get("blocks_set_on_fire"))
                            }
                            _ => return None,
                        };
                    }
                    all
                }
            }
            "minecraft:distance" => distance_matches(wanted, actual.get("distance")),
            "minecraft:vehicle" => match actual.get("vehicle")? {
                Value::Null => false,
                vehicle => entity_predicate_value(wanted, vehicle)?,
            },
            "minecraft:location" => {
                let wanted = wanted.as_object()?;
                if wanted.keys().any(|key| key != "dimension") {
                    return None;
                }
                let dimension = actual.get("dimension")?.as_str()?;
                wanted
                    .get("dimension")
                    .is_none_or(|expected| expected.as_str() == Some(dimension))
            }
            "minecraft:flags" => {
                let flags = actual.get("flags")?;
                let mut all = true;
                for (flag, expected) in wanted.as_object()? {
                    all &= flags.get(flag)?.as_bool()? == expected.as_bool()?;
                }
                all
            }
            // `DataComponentExactPredicate`：每个写出来的组件都要在实体上、值相等。描述里只有
            // [`variant_components`] 那几个；问到别的组件算没建模。
            // `DataComponentExactPredicate`: every listed component must be on the entity
            // with an equal value. Descriptions only carry [`variant_components`]; anything
            // else is unmodelled.
            "minecraft:components" => {
                let components = actual.get("components")?.as_object()?;
                let mut all = true;
                for (component, expected) in wanted.as_object()? {
                    if !matches!(
                        component.as_str(),
                        "minecraft:cat/variant"
                            | "minecraft:wolf/variant"
                            | "minecraft:frog/variant"
                    ) {
                        return None;
                    }
                    let expected = expected.as_str()?;
                    let expected = if expected.contains(':') {
                        std::borrow::Cow::Borrowed(expected)
                    } else {
                        std::borrow::Cow::Owned(format!("minecraft:{expected}"))
                    };
                    all &= components.get(component).and_then(Value::as_str)
                        == Some(expected.as_ref());
                }
                all
            }
            // 槽位里是物品名（只认只写了 `items` 的谓词）或者 `ItemStack.CODEC` 形状的整堆
            // （完整的 `ItemPredicate`，组件也比）。描述带 `known_slots` 时其它槽没建模。
            // 空槽是空气，哪个物品谓词都不认。
            // A slot holds an item name (only `items`-only predicates) or a whole
            // `ItemStack.CODEC` stack (the full `ItemPredicate`, components included). With
            // `known_slots` in the description the other slots are unmodelled. An empty slot
            // is air and matches no item predicate.
            "minecraft:equipment" => {
                let equipment = actual.get("equipment")?;
                let known = actual.get("known_slots").and_then(Value::as_array);
                let mut all = true;
                for (slot, expected) in wanted.as_object()? {
                    if known.is_some_and(|known| !known.iter().any(|name| name == slot)) {
                        return None;
                    }
                    all &= match equipment.get(slot) {
                        None => false,
                        Some(Value::String(name)) => {
                            if expected.as_object()?.keys().any(|key| key != "items") {
                                return None;
                            }
                            name != "minecraft:air"
                                && item_predicate_matches(
                                    expected,
                                    Some(&Value::from(name.as_str())),
                                )
                        }
                        Some(stack) => item_stack_matches(expected, Some(stack)),
                    };
                }
                all
            }
            _ => return None,
        };
        matched &= ok;
    }
    Some(matched)
}

/// `DistancePredicate.matches(起点, 终点)` 要的那几项：坐标差先转成 `float`，`x` / `y` / `z`
/// 取绝对值，水平和三维距离的平方也在 `float` 里算。
///
/// The values `DistancePredicate.matches(start, end)` compares: the coordinate differences
/// are narrowed to `float` first, `x` / `y` / `z` take their absolute values and the
/// horizontal and 3D squared lengths are summed in `float`.
fn distance_between(start: Option<&Value>, end: Option<&Value>) -> Option<Value> {
    let coord = |value: Option<&Value>, index: usize| value?.get(index)?.as_f64();
    let position = |v| {
        Some(mc_bamboo_core::Vec3::new(
            coord(v, 0)?,
            coord(v, 1)?,
            coord(v, 2)?,
        ))
    };
    Some(entity_distance(position(start)?, position(end)?))
}

/// 两个实体脚底间的距离，按官方的单精度差值计算。
///
/// Distances between entity positions, using the official single-precision deltas.
pub(crate) fn entity_distance(start: mc_bamboo_core::Vec3, end: mc_bamboo_core::Vec3) -> Value {
    let dx = (start.x - end.x) as f32;
    let dy = (start.y - end.y) as f32;
    let dz = (start.z - end.z) as f32;
    serde_json::json!({
        "x": f64::from(dx.abs()),
        "y": f64::from(dy.abs()),
        "z": f64::from(dz.abs()),
        "horizontal_sqr": f64::from(dx * dx + dz * dz),
        "absolute_sqr": f64::from(dx * dx + dy * dy + dz * dz),
    })
}

/// 进度谓词看到的一名玩家：所在维度、载具（`null` 是没骑东西）、四个盔甲槽和两只手。
///
/// A player as advancement predicates see it: the dimension, the vehicle (`null` when riding
/// nothing), the four armour slots and both hands.
pub(crate) fn player_descriptor(region: &Region, id: PlayerId) -> Value {
    player_descriptor_in(&region.players, &region.entities, region.facts.key, id)
}

/// 同 [`player_descriptor`]，借用拆开的玩家表和实体表（受伤链路里没有整个 `Region`）。
///
/// As [`player_descriptor`] on the split player and entity tables (the hurt path has no
/// whole `Region`).
pub(crate) fn player_descriptor_in(
    players: &crate::player::PlayerMap,
    entities: &mc_bamboo_blocks::entity::Entities,
    dimension: &str,
    id: PlayerId,
) -> Value {
    use mc_bamboo_protocol::packet::play::EquipmentSlot;
    let Some(player) = players.get(&id) else {
        return Value::Null;
    };
    let vehicle = player.riding.vehicle.map_or(Value::Null, |uid| {
        entity_descriptor_in(entities, dimension, uid)
    });
    let mut equipment = serde_json::Map::new();
    for (slot, name) in [
        (EquipmentSlot::Head, "head"),
        (EquipmentSlot::Body, "body"),
        (EquipmentSlot::Saddle, "saddle"),
        (EquipmentSlot::Chest, "chest"),
        (EquipmentSlot::Legs, "legs"),
        (EquipmentSlot::Feet, "feet"),
        (EquipmentSlot::MainHand, "mainhand"),
        (EquipmentSlot::OffHand, "offhand"),
    ] {
        if let Some(stack) = player.inventory.equipment(slot)
            && !stack.is_empty()
        {
            equipment.insert(name.to_owned(), item_name(stack.item).into());
        }
    }
    serde_json::json!({
        "type": "minecraft:player",
        "dimension": dimension,
        "flags": {"is_baby": false},
        "vehicle": vehicle,
        "equipment": equipment,
    })
}

/// 进度谓词看到的一个实体：类型、所在维度；生物再带 `is_baby`、装备和载具。
///
/// An entity as advancement predicates see it: type and dimension; mobs also carry
/// `is_baby`, their equipment and their vehicle.
pub(crate) fn entity_descriptor(region: &Region, uid: i32) -> Value {
    entity_descriptor_in(&region.entities, region.facts.key, uid)
}

/// 同 [`entity_descriptor`]，只借实体表。
///
/// As [`entity_descriptor`], borrowing only the entity table.
pub(crate) fn entity_descriptor_in(
    entities: &mc_bamboo_blocks::entity::Entities,
    dimension: &str,
    uid: i32,
) -> Value {
    use mc_bamboo_blocks::entity::KindPublic;
    let Some(public) = entities.public_at(uid) else {
        return Value::Null;
    };
    let name = mc_bamboo_data::registries::entity_type::NAMES
        .get(public.kind.entity_type() as usize)
        .copied()
        .unwrap_or("");
    let mut out = serde_json::json!({"type": name, "dimension": dimension});
    if let KindPublic::Mob(mob) = &public.kind {
        let equipment: serde_json::Map<String, Value> = mob
            .equipment
            .iter()
            .filter(|(_, stack)| !stack.is_empty())
            .map(|(slot, stack)| (slot_name(*slot).to_owned(), item_stack_json(stack)))
            .collect();
        out["flags"] = serde_json::json!({"is_baby": mob.baby});
        out["equipment"] = Value::Object(equipment);
        out["components"] = variant_components(mob);
        out["vehicle"] = public.vehicle.map_or(Value::Null, |vehicle| {
            entities
                .public_at(vehicle)
                .and_then(|public| {
                    mc_bamboo_data::registries::entity_type::NAMES
                        .get(public.kind.entity_type() as usize)
                        .copied()
                })
                .map_or(Value::Null, |name| serde_json::json!({"type": name}))
        });
    }
    out
}

/// 生物身上能被 `minecraft:components` 子谓词读到的变种组件（`Entity.get(DataComponents.X)`）：
/// 只放官方进度用到的猫、狼、青蛙的品种。
///
/// The variant components a `minecraft:components` sub-predicate can read off a mob
/// (`Entity.get(DataComponents.X)`): only the cat, wolf and frog variants the official
/// advancements use.
fn variant_components(mob: &mc_bamboo_blocks::entity::mob::MobPublic) -> Value {
    use mc_bamboo_blocks::entity::mob::MobType;
    // 变种 ID 按当前世界的表解成键。
    // Variant ids resolve to keys through the bound world's tables.
    let synced = mc_bamboo_data::variant::key;
    let variant = match mob.mob_type {
        MobType::Cat => synced("minecraft:cat_variant", mob.cat.variant)
            .map(|name| ("minecraft:cat/variant", name)),
        MobType::Wolf => synced("minecraft:wolf_variant", mob.wolf_variant)
            .map(|name| ("minecraft:wolf/variant", name)),
        MobType::Frog => Some((
            "minecraft:frog/variant",
            mc_bamboo_blocks::entity::mob::frog::variant_key(mob.frog.variant),
        )),
        _ => None,
    };
    let mut components = serde_json::Map::new();
    if let Some((component, name)) = variant {
        components.insert(component.to_owned(), name.into());
    }
    Value::Object(components)
}

fn item_name(item: i32) -> &'static str {
    mc_bamboo_data::items::ITEMS
        .get(item as usize)
        .map_or("minecraft:air", |item| item.name)
}

/// `EquipmentSlot` 的序列化名字（`EquipmentSlot.byName` 的反向）。
fn slot_name(slot: mc_bamboo_protocol::packet::play::EquipmentSlot) -> &'static str {
    use mc_bamboo_protocol::packet::play::EquipmentSlot;
    match slot {
        EquipmentSlot::MainHand => "mainhand",
        EquipmentSlot::OffHand => "offhand",
        EquipmentSlot::Feet => "feet",
        EquipmentSlot::Legs => "legs",
        EquipmentSlot::Chest => "chest",
        EquipmentSlot::Head => "head",
        EquipmentSlot::Body => "body",
        EquipmentSlot::Saddle => "saddle",
    }
}

/// `DistancePredicate`：`x` / `y` / `z` 比坐标差的绝对值，`horizontal` / `absolute` 按平方比
/// （`matchesSqr`）。事件里要先算好原点到实体的这几项。
///
/// `DistancePredicate`: `x` / `y` / `z` compare absolute coordinate differences,
/// `horizontal` / `absolute` compare squares (`matchesSqr`). The event carries those values
/// from the origin to the entity.
fn distance_matches(expected: &Value, actual: Option<&Value>) -> bool {
    let Some(actual) = actual else {
        return false;
    };
    let value = |key: &str| actual.get(key).and_then(Value::as_f64);
    ["x", "y", "z"]
        .into_iter()
        .all(|axis| bound_matches(expected.get(axis), value(axis)))
        && bound_sqr_matches(expected.get("horizontal"), value("horizontal_sqr"))
        && bound_sqr_matches(expected.get("absolute"), value("absolute_sqr"))
}

/// 条件里的 `entity` 是实体谓词，事件里同名字段给出被比较的实体。
fn entity_field_matches(conditions: &Value, payload: &Value, field: &str) -> bool {
    let Some(expected) = conditions.get(field) else {
        return true;
    };
    entity_predicate_matches(expected, payload.get(field))
}

/// `PLAYER_KILLED_ENTITY` 的事件：`entity` 是被杀实体的类型名和所在维度，`killing_blow` 是
/// 伤害类型、直接实体和造成者的类型、`is_direct`。
///
/// The `PLAYER_KILLED_ENTITY` event: `entity` names the victim's type and dimension,
/// `killing_blow` carries the damage type, the direct and causing entity types and
/// `is_direct`.
///
/// 死者只带头盔槽（`known_slots`）：「自愿流放」判的灾厄旗帜在那一格，别的槽算没建模。
///
/// The victim carries only its head slot (`known_slots`): Voluntary Exile's ominous banner
/// is there, and other slots count as unmodelled.
pub(crate) fn killed_entity_payload(
    victim: i32,
    dimension: &str,
    blow: &mc_bamboo_blocks::KillingBlow,
    head: Option<&ItemStack>,
) -> Value {
    let mut equipment = serde_json::Map::new();
    if let Some(head) = head {
        equipment.insert("head".to_owned(), item_stack_json(head));
    }
    serde_json::json!({
        "entity": {
            "type": entity_type_name(victim),
            "dimension": dimension,
            "equipment": equipment,
            "known_slots": ["head"],
        },
        "killing_blow": damage_source_json(blow, |kind| type_only(Some(kind))),
    })
}

fn entity_type_name(kind: i32) -> &'static str {
    mc_bamboo_data::registries::entity_type::NAMES
        .get(kind as usize)
        .copied()
        .unwrap_or("")
}

fn type_only(kind: Option<i32>) -> Value {
    kind.map_or(
        Value::Null,
        |kind| serde_json::json!({"type": entity_type_name(kind)}),
    )
}

/// `DamageSource` 交给 `DamageSourcePredicate` 的样子：伤害类型、直接实体、造成者、`isDirect()`。
/// `entity` 把一个实体类型变成描述（调用方能查到实体时给完整描述）。
///
/// A `DamageSource` as `DamageSourcePredicate` sees it: the damage type, the direct entity,
/// the cause and `isDirect()`. `entity` turns an entity type into a description (callers
/// that can look the entity up give the full one).
fn damage_source_json(
    blow: &mc_bamboo_blocks::KillingBlow,
    mut entity: impl FnMut(i32) -> Value,
) -> Value {
    serde_json::json!({
        "type": blow.damage_type.name(),
        "direct_entity": blow.direct_type.map_or(Value::Null, &mut entity),
        "source_entity": blow.source_type.map_or(Value::Null, &mut entity),
        "is_direct": blow.is_direct,
    })
}

/// 受伤事件的 `damage`：`DamagePredicate` 比的 `dealt` / `taken`（`float` 转 `double`）、
/// `blocked`，和 `type` 里的伤害来源。直接实体和造成者按 uid 查到就给完整描述，查不到用类型。
///
/// The hurt event's `damage`: `dealt` / `taken` (float widened to double) and `blocked` for
/// `DamagePredicate`, and the damage source under `type`. The direct entity and the cause
/// get full descriptions when their uids resolve, their types otherwise.
pub(crate) fn damage_json(
    hurt: &mc_bamboo_blocks::HurtFacts,
    mut describe: impl FnMut(i32) -> Value,
) -> Value {
    let mut entity = |uid: Option<i32>, kind: Option<i32>| {
        let found = uid.map_or(Value::Null, &mut describe);
        if found.is_null() {
            type_only(kind)
        } else {
            found
        }
    };
    let direct = entity(hurt.direct, hurt.blow.direct_type);
    let source = entity(hurt.source, hurt.blow.source_type);
    serde_json::json!({
        "dealt": f64::from(hurt.dealt),
        "taken": f64::from(hurt.taken),
        "blocked": hurt.blocked,
        "type": {
            "type": hurt.blow.damage_type.name(),
            "direct_entity": direct,
            "source_entity": source,
            "is_direct": hurt.blow.is_direct,
        },
    })
}

/// `DamageSourcePredicate.matches`：`tags`（伤害类型在不在标签里）、`direct_entity` /
/// `source_entity`（`getDirectEntity()` / `getEntity()` 的实体谓词，按事件里的实体描述判；
/// 实体为空不匹配）、`is_direct`。没建模的字段一律不匹配。
///
/// `DamageSourcePredicate.matches`: `tags` (damage type membership), `direct_entity` /
/// `source_entity` (entity predicates on `getDirectEntity()` / `getEntity()`, judged on the
/// event's descriptions; a missing entity fails) and `is_direct`. Any unmodelled field fails.
fn damage_source_matches(expected: &Value, actual: Option<&Value>) -> bool {
    let Some(actual) = actual else {
        return false;
    };
    let Some(map) = expected.as_object() else {
        return false;
    };
    let damage_type = actual
        .get("type")
        .and_then(Value::as_str)
        .and_then(mc_bamboo_data::damage_type_id);
    map.iter().all(|(key, wanted)| match key.as_str() {
        "tags" => wanted.as_array().is_some_and(|tags| {
            tags.iter().all(|tag| {
                let id = tag.get("id").and_then(Value::as_str).unwrap_or("");
                let expected = tag.get("expected").and_then(Value::as_bool).unwrap_or(true);
                let present = damage_type.is_some_and(|kind| {
                    mc_bamboo_data::in_tag(
                        "minecraft:damage_type",
                        id.trim_start_matches('#'),
                        kind,
                    )
                });
                present == expected
            })
        }),
        "direct_entity" | "source_entity" => actual
            .get(key)
            .filter(|entity| !entity.is_null())
            .is_some_and(|entity| entity_predicate_value(wanted, entity) == Some(true)),
        "is_direct" => actual.get("is_direct") == Some(wanted),
        _ => false,
    })
}

/// `DamagePredicate.matches(player, source, dealt, taken, blocked)`：`dealt` / `taken` 的
/// `MinMaxBounds.Doubles`、`source_entity`（`getEntity()` 的实体谓词）、`blocked`、`type`
/// （[`damage_source_matches`]）。没建模的字段一律不匹配。
///
/// `DamagePredicate.matches(player, source, dealt, taken, blocked)`: the `dealt` / `taken`
/// `MinMaxBounds.Doubles`, `source_entity` (an entity predicate on `getEntity()`),
/// `blocked` and `type` ([`damage_source_matches`]). Any unmodelled field fails.
fn damage_matches(expected: &Value, actual: Option<&Value>) -> bool {
    let (Some(expected), Some(actual)) = (expected.as_object(), actual) else {
        return false;
    };
    expected.iter().all(|(key, wanted)| match key.as_str() {
        "dealt" | "taken" => doubles_match(wanted, actual.get(key).and_then(Value::as_f64)),
        "source_entity" => actual
            .get("type")
            .and_then(|source| source.get("source_entity"))
            .filter(|entity| !entity.is_null())
            .is_some_and(|entity| entity_predicate_value(wanted, entity) == Some(true)),
        "blocked" => actual.get("blocked") == Some(wanted),
        "type" => damage_source_matches(wanted, actual.get("type")),
        _ => false,
    })
}

/// `MinMaxBounds.Doubles.matches`：一个数是精确值，对象是 `min` / `max`。
///
/// `MinMaxBounds.Doubles.matches`: a number is exact, an object has `min` / `max`.
fn doubles_match(expected: &Value, actual: Option<f64>) -> bool {
    let Some(actual) = actual else {
        return false;
    };
    if let Some(exact) = expected.as_f64() {
        return actual == exact;
    }
    expected.is_object() && bound_matches(Some(expected), Some(actual))
}

/// 官方 `ServerPlayer.tick` 每刻触发 TICK（26.3 字节码里没有模 20）。
pub(crate) fn trigger_tick(region: &mut Region, player: PlayerId) {
    fire(region, player, "minecraft:tick", &Value::Null);
}

/// 官方 `ServerPlayer.doTick` 在 `tickCount % 20 == 0` 时触发 LOCATION。
pub(crate) fn trigger_location(region: &mut Region, player: PlayerId) {
    let Some(player) = region.players.get(&player) else {
        return;
    };
    let pos = player.position();
    // 官方 `LocationPredicate.matches` 在 `BlockPos.containing(x, y, z)` 上问
    // `level.getBiome`（八角插值），再映射到完整名字。
    // Vanilla `LocationPredicate.matches` asks `level.getBiome` (octant interpolated) at
    // `BlockPos.containing(x, y, z)`; map the id to its full name.
    let biomes = crate::biome_lookup::LevelBiomes::new(&region.chunks, &region.global.world_gen);
    let biome = region
        .global
        .world_gen
        .biome_name(biomes.biome(mc_bamboo_core::BlockPos::new(
            pos.x.floor() as i32,
            pos.y.floor() as i32,
            pos.z.floor() as i32,
        )))
        .unwrap_or("minecraft:plains");
    let payload = serde_json::json!({
        "x": pos.x,
        "y": pos.y,
        "z": pos.z,
        "biome": biome,
        "dimension": "minecraft:overworld",
    });
    fire(region, player.id, "minecraft:location", &payload);
}

/// 官方 `ServerPlayer.trackEnteredOrExitedLavaOnVehicle`：载具在岩浆里时，第一刻记下玩家位置，
/// 之后每刻拿它触发 `ride_entity_in_lava`；不骑了或载具出了岩浆就清掉。
///
/// Vanilla `ServerPlayer.trackEnteredOrExitedLavaOnVehicle`: while the vehicle is in lava,
/// remember the player's position on the first tick and fire `ride_entity_in_lava` from it
/// on later ticks; clear it once off the vehicle or out of lava.
pub(crate) fn track_lava_vehicle(region: &mut Region, id: PlayerId) {
    let Some(player) = region.players.get(&id) else {
        return;
    };
    let in_lava = player
        .riding
        .vehicle
        .and_then(|uid| region.entities.public_at(uid))
        .is_some_and(|public| {
            matches!(&public.kind, mc_bamboo_blocks::entity::KindPublic::Mob(mob) if mob.in_lava)
        });
    let position = player.position();
    let mut entered = player.riding.entered_lava_on_vehicle_position;
    if in_lava {
        match entered {
            None => entered = Some(position),
            Some(start) => {
                let payload = serde_json::json!({
                    "start": [start.x, start.y, start.z],
                    "end": [position.x, position.y, position.z],
                    "player": player_descriptor(region, id),
                });
                record(region, id, "minecraft:ride_entity_in_lava", payload);
            }
        }
    }
    if entered.is_some() && !in_lava {
        entered = None;
    }
    if let Some(player) = region.players.get_mut(&id) {
        player.riding.entered_lava_on_vehicle_position = entered;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn connected_triggers_are_unique_and_known() {
        let tree = AdvancementTree::global();
        let set: std::collections::BTreeSet<&str> = CONNECTED_TRIGGERS.iter().copied().collect();
        assert_eq!(set.len(), CONNECTED_TRIGGERS.len());
        assert_eq!(CONNECTED_TRIGGERS.len(), 57);
        for trigger in CONNECTED_TRIGGERS {
            assert!(tree.triggers.contains(trigger), "{trigger} 不在注册表里");
        }
        assert!(CONNECTED_TRIGGERS.contains(&"minecraft:used_totem"));
        assert!(CONNECTED_TRIGGERS.contains(&"minecraft:target_hit"));
    }

    /// 学会一个配方只看写着它的判据：每个配方都和把全部判据比一遍找出来的一样。
    ///
    /// Learning a recipe looks only at the criteria naming it: for every recipe the same ones
    /// a comparison with all of them finds.
    #[test]
    fn a_learnt_recipe_concerns_the_criteria_that_match_it() {
        let tree = AdvancementTree::global();
        let conditions = PlayerConditions::core();
        let listeners = &crate::advancements::Listeners::of(tree).by_trigger[RECIPE_UNLOCKED];
        let recipes = mc_bamboo_recipes::RecipeManager::global();
        let mut found = 0;
        for recipe in recipes
            .all()
            .iter()
            .map(|recipe| recipe.id)
            .chain(["example:gone"])
        {
            let payload = serde_json::json!({ "recipe": recipe });
            let matching: Vec<_> = listeners
                .iter()
                .copied()
                .filter(|listener| {
                    let (_, definition) = listener.criterion(tree);
                    matches_event(RECIPE_UNLOCKED, &payload, &definition.conditions)
                })
                .collect();
            let concerned = conditions.concerned(RECIPE_UNLOCKED, &payload);
            assert_eq!(concerned, Some(matching.as_slice()), "{recipe}");
            found += matching.len();
        }
        assert_eq!(found, listeners.len());
        let tick = serde_json::json!({});
        assert!(conditions.concerned("minecraft:tick", &tick).is_none());
    }

    #[test]
    fn horizontal_entity_distance_rounds_before_squaring() {
        use mc_bamboo_core::Vec3;
        for (x, matches) in [(29.9999999, true), (29.99999, false)] {
            let distance = entity_distance(Vec3::default(), Vec3::new(x, 80.0, 0.0));
            assert_eq!(
                distance_matches(
                    &serde_json::json!({"horizontal": {"min": 30}}),
                    Some(&distance)
                ),
                matches
            );
        }
    }

    /// `adventure/bullseye`：信号 15，弹射物离玩家水平距离至少 30。
    ///
    /// `adventure/bullseye`: signal 15 and the projectile at least 30 blocks away horizontally.
    #[test]
    fn target_hit_checks_the_signal_and_the_projectile_distance() {
        let conditions = serde_json::json!({
            "projectile": {"type": "minecraft:entity_properties", "entity": "this",
                           "predicate": {"minecraft:distance": {"horizontal": {"min": 30.0}}}},
            "signal_strength": 15
        });
        let event = |signal: i32, horizontal: f64| {
            serde_json::json!({
                "signal_strength": signal,
                "projectile": {"type": "minecraft:arrow", "distance": {
                    "x": horizontal, "y": 0.0, "z": 0.0,
                    "horizontal_sqr": horizontal * horizontal,
                    "absolute_sqr": horizontal * horizontal,
                }},
            })
        };
        assert!(matches(
            "minecraft:target_hit",
            &event(15, 31.0),
            &conditions
        ));
        assert!(!matches(
            "minecraft:target_hit",
            &event(15, 29.0),
            &conditions
        ));
        assert!(!matches(
            "minecraft:target_hit",
            &event(14, 31.0),
            &conditions
        ));
    }

    /// `recipe_crafted`：配方 ID 要相同，`ingredients` 每条谓词各吃掉一件不同的物品。
    ///
    /// `recipe_crafted`: the recipe id must match and each `ingredients` predicate takes a
    /// different item.
    #[test]
    fn recipe_crafted_matches_the_recipe_and_consumes_ingredients() {
        let payload = serde_json::json!({
            "recipe_id": "minecraft:iron_ingot_from_smelting_raw_iron",
            "ingredients": ["minecraft:raw_iron", "minecraft:coal", "minecraft:iron_ingot"],
        });
        let recipe = serde_json::json!({"recipes": "minecraft:iron_ingot_from_smelting_raw_iron"});
        assert!(matches("minecraft:recipe_crafted", &payload, &recipe));
        let listed = serde_json::json!({
            "recipes": ["minecraft:glass", "minecraft:iron_ingot_from_smelting_raw_iron"],
        });
        assert!(matches("minecraft:recipe_crafted", &payload, &listed));
        let other = serde_json::json!({"recipes": "minecraft:glass"});
        assert!(!matches("minecraft:recipe_crafted", &payload, &other));
        // 25.x 以前的字段名 `recipe_id` 在 26.3 不认识，整条判据不命中。
        // The pre-26 field name `recipe_id` is unknown in 26.3, so the criterion fails.
        let old_name =
            serde_json::json!({"recipe_id": "minecraft:iron_ingot_from_smelting_raw_iron"});
        assert!(!matches("minecraft:recipe_crafted", &payload, &old_name));
        let one_coal = serde_json::json!({
            "recipes": "minecraft:iron_ingot_from_smelting_raw_iron",
            "ingredients": [{"items": "minecraft:coal"}],
        });
        assert!(matches("minecraft:recipe_crafted", &payload, &one_coal));
        let two_coal = serde_json::json!({
            "recipes": "minecraft:iron_ingot_from_smelting_raw_iron",
            "ingredients": [{"items": "minecraft:coal"}, {"items": "minecraft:coal"}],
        });
        assert!(!matches("minecraft:recipe_crafted", &payload, &two_coal));
        let crafter = serde_json::json!({
            "recipes": "minecraft:iron_ingot_from_smelting_raw_iron",
            "ingredients": ["minecraft:raw_iron", "minecraft:coal", "minecraft:iron_ingot"],
        });
        assert!(matches(
            "minecraft:crafter_recipe_crafted",
            &crafter,
            &one_coal
        ));
        assert!(!matches(
            "minecraft:crafter_recipe_crafted",
            &crafter,
            &two_coal
        ));
    }

    #[test]
    fn entity_predicates_compare_the_official_entity_type_name() {
        let conditions = serde_json::json!({
            "entity": {"type": "minecraft:entity_properties", "entity": "this",
                       "predicate": {"minecraft:entity_type": "minecraft:cow"}}
        });
        assert!(matches(
            "minecraft:tame_animal",
            &serde_json::json!({"entity": {"type": "minecraft:cow"}}),
            &conditions,
        ));
        assert!(!matches(
            "minecraft:tame_animal",
            &serde_json::json!({"entity": {"type": "minecraft:wolf"}}),
            &conditions,
        ));
    }

    #[test]
    fn used_ender_eye_matches_distance_squared_bounds() {
        let conditions = serde_json::json!({"distance": {"min": 10.0, "max": 20.0}});
        assert!(matches(
            "minecraft:used_ender_eye",
            &serde_json::json!({"distance_sqr": 100.0}),
            &conditions,
        ));
        assert!(matches(
            "minecraft:used_ender_eye",
            &serde_json::json!({"distance_sqr": 400.0}),
            &conditions,
        ));
        assert!(!matches(
            "minecraft:used_ender_eye",
            &serde_json::json!({"distance_sqr": 99.9}),
            &conditions,
        ));
        assert!(!matches(
            "minecraft:used_ender_eye",
            &serde_json::json!({"distance_sqr": 400.1}),
            &conditions,
        ));
    }

    /// 内置进度里一条判据的条件原文。
    ///
    /// The conditions of one criterion of a built-in advancement.
    fn official(id: &str, criterion: &str) -> Value {
        let tree = AdvancementTree::global();
        let index = tree.index(id).unwrap_or_else(|| panic!("没有 {id}"));
        tree.nodes[index]
            .advancement
            .criteria
            .iter()
            .find(|(name, _)| name == criterion)
            .map(|(_, value)| value.conditions.clone())
            .unwrap_or_else(|| panic!("{id} 没有判据 {criterion}"))
    }

    /// `adventure/spear_many_mobs`：`count: 5`，刺中 5 个才算。
    #[test]
    fn spear_mobs_needs_the_count() {
        let conditions = official("minecraft:adventure/spear_many_mobs", "spear_many_mobs");
        let event = |count: i32| serde_json::json!({ "count": count });
        assert!(matches("minecraft:spear_mobs", &event(5), &conditions));
        assert!(matches("minecraft:spear_mobs", &event(6), &conditions));
        assert!(!matches("minecraft:spear_mobs", &event(4), &conditions));
    }

    /// 战利品表判据：表名要在 `loot_tables` 里，没写命名空间按 `minecraft:`。
    #[test]
    fn generated_loot_compares_the_table() {
        let bridge = official("minecraft:nether/loot_bastion", "loot_bastion_bridge");
        let event = |table: &str| serde_json::json!({ "loot_table": table });
        let trigger = "minecraft:player_generates_container_loot";
        assert!(matches(
            trigger,
            &event("minecraft:chests/bastion_bridge"),
            &bridge
        ));
        assert!(matches(trigger, &event("chests/bastion_bridge"), &bridge));
        assert!(!matches(
            trigger,
            &event("minecraft:chests/bastion_other"),
            &bridge
        ));
    }

    /// `end/levitate`：漂浮起点到此刻的竖直距离至少 50。
    #[test]
    fn levitation_measures_from_the_start() {
        let conditions = official("minecraft:end/levitate", "levitated");
        let event = |y: f64| serde_json::json!({"start": [0.5, 64.0, 0.5], "end": [0.5, y, 0.5], "duration": 40});
        assert!(matches("minecraft:levitation", &event(114.0), &conditions));
        assert!(!matches("minecraft:levitation", &event(113.5), &conditions));
    }

    /// `husbandry/silk_touch_nest`：蜂巢、精准采集、巢里 3 只蜂。
    #[test]
    fn bee_nest_needs_silk_touch_and_three_bees() {
        let conditions = official("minecraft:husbandry/silk_touch_nest", "silk_touch_nest");
        let tool = |enchantments: Value| {
            serde_json::json!({
                "id": "minecraft:wooden_axe",
                "count": 1,
                "components": {"minecraft:enchantments": enchantments},
            })
        };
        let event = |block: &str, tool: Value, bees: i32| serde_json::json!({"block": block, "item": tool, "num_bees_inside": bees});
        let silk = tool(serde_json::json!({"minecraft:silk_touch": 1}));
        let trigger = "minecraft:bee_nest_destroyed";
        assert!(matches(
            trigger,
            &event("minecraft:bee_nest", silk.clone(), 3),
            &conditions
        ));
        assert!(!matches(
            trigger,
            &event("minecraft:bee_nest", silk.clone(), 2),
            &conditions
        ));
        assert!(!matches(
            trigger,
            &event("minecraft:beehive", silk, 3),
            &conditions
        ));
        assert!(!matches(
            trigger,
            &event(
                "minecraft:bee_nest",
                tool(serde_json::json!({"minecraft:efficiency": 1})),
                3
            ),
            &conditions
        ));
    }

    /// `adventure/lightning_rod_with_villager_no_fire`：30 格内、没引火、旁边有村民。
    #[test]
    fn lightning_strike_checks_the_bolt_and_a_bystander() {
        let conditions = official(
            "minecraft:adventure/lightning_rod_with_villager_no_fire",
            "lightning_rod_with_villager_no_fire",
        );
        let event = |distance: f64, fires: i32, bystander: &str| {
            serde_json::json!({
                "lightning": {
                    "type": "minecraft:lightning_bolt",
                    "distance": distance_between(
                        Some(&serde_json::json!([0.0, 0.0, 0.0])),
                        Some(&serde_json::json!([distance, 0.0, 0.0])),
                    ),
                    "lightning": {"blocks_set_on_fire": fires},
                },
                "bystanders": [{"type": "minecraft:cow"}, {"type": bystander}],
            })
        };
        let trigger = "minecraft:lightning_strike";
        assert!(matches(
            trigger,
            &event(30.0, 0, "minecraft:villager"),
            &conditions
        ));
        assert!(!matches(
            trigger,
            &event(30.5, 0, "minecraft:villager"),
            &conditions
        ));
        assert!(!matches(
            trigger,
            &event(10.0, 1, "minecraft:villager"),
            &conditions
        ));
        assert!(!matches(
            trigger,
            &event(10.0, 0, "minecraft:pig"),
            &conditions
        ));
    }

    /// `adventure/very_very_frightening`：被劈的里面要有村民。
    #[test]
    fn channeled_lightning_needs_a_struck_villager() {
        let conditions = official(
            "minecraft:adventure/very_very_frightening",
            "struck_villager",
        );
        let event = |victims: Value| serde_json::json!({ "victims": victims });
        let trigger = "minecraft:channeled_lightning";
        assert!(matches(
            trigger,
            &event(serde_json::json!([{"type": "minecraft:pig"}, {"type": "minecraft:villager"}])),
            &conditions
        ));
        assert!(!matches(
            trigger,
            &event(serde_json::json!([{"type": "minecraft:pig"}])),
            &conditions
        ));
    }

    /// `adventure/who_needs_rockets`：风弹炸起来之后升高至少 7 格才开始下落。
    #[test]
    fn fall_after_explosion_needs_a_wind_charge_and_seven_blocks() {
        let conditions = official("minecraft:adventure/who_needs_rockets", "who_needs_rockets");
        let event = |rise: f64, cause: Value| serde_json::json!({"start": [0.5, 64.0, 0.5], "end": [0.5, 64.0 + rise, 0.5], "cause": cause});
        let wind = serde_json::json!({"type": "minecraft:wind_charge"});
        let trigger = "minecraft:fall_after_explosion";
        assert!(matches(trigger, &event(7.0, wind.clone()), &conditions));
        assert!(!matches(trigger, &event(6.9, wind), &conditions));
        assert!(!matches(
            trigger,
            &event(9.0, serde_json::json!({"type": "minecraft:tnt"})),
            &conditions
        ));
        assert!(!matches(trigger, &event(9.0, Value::Null), &conditions));
    }

    /// `husbandry/allay_deliver_cake_to_note_block`：落点下面是音符盒、扔的是蛋糕。
    #[test]
    fn allay_drop_checks_the_block_and_the_item() {
        let conditions = official(
            "minecraft:husbandry/allay_deliver_cake_to_note_block",
            "allay_deliver_cake_to_note_block",
        );
        let event = |block: &str, item: &str| serde_json::json!({"block": block, "item": item});
        let trigger = "minecraft:allay_drop_item_on_block";
        assert!(matches(
            trigger,
            &event("minecraft:note_block", "minecraft:cake"),
            &conditions
        ));
        assert!(!matches(
            trigger,
            &event("minecraft:jukebox", "minecraft:cake"),
            &conditions
        ));
        assert!(!matches(
            trigger,
            &event("minecraft:note_block", "minecraft:bread"),
            &conditions
        ));
    }

    /// `adventure/honey_block_slide` 和 `husbandry/remove_wolf_armor`。
    #[test]
    fn slide_and_shear_compare_the_block_item_and_entity() {
        let honey = official("minecraft:adventure/honey_block_slide", "honey_block_slide");
        let slide = |block: &str| serde_json::json!({ "block": block });
        assert!(matches(
            "minecraft:slide_down_block",
            &slide("minecraft:honey_block"),
            &honey
        ));
        assert!(!matches(
            "minecraft:slide_down_block",
            &slide("minecraft:slime_block"),
            &honey
        ));
        let armor = official("minecraft:husbandry/remove_wolf_armor", "remove_wolf_armor");
        let shear = |item: &str, entity: &str| serde_json::json!({"item": item, "entity": {"type": entity}});
        let trigger = "minecraft:player_sheared_equipment";
        assert!(matches(
            trigger,
            &shear("minecraft:wolf_armor", "minecraft:wolf"),
            &armor
        ));
        assert!(!matches(
            trigger,
            &shear("minecraft:saddle", "minecraft:wolf"),
            &armor
        ));
        assert!(!matches(
            trigger,
            &shear("minecraft:wolf_armor", "minecraft:horse"),
            &armor
        ));
    }

    /// 没有条件的四个判据（酿造、袭击英雄、躲振动、催发体旁击杀）任何事件都算；
    /// 带着没建模的条件的判据不白送。
    #[test]
    fn plain_criteria_match_and_unknown_fields_do_not() {
        for (id, criterion, trigger) in [
            (
                "minecraft:nether/brew_potion",
                "potion",
                "minecraft:brewed_potion",
            ),
            (
                "minecraft:adventure/hero_of_the_village",
                "hero_of_the_village",
                "minecraft:hero_of_the_village",
            ),
            (
                "minecraft:adventure/avoid_vibration",
                "avoid_vibration",
                "minecraft:avoid_vibration",
            ),
            (
                "minecraft:adventure/kill_mob_near_sculk_catalyst",
                "kill_mob_near_sculk_catalyst",
                "minecraft:kill_mob_near_sculk_catalyst",
            ),
        ] {
            let conditions = official(id, criterion);
            assert!(
                matches(
                    trigger,
                    &serde_json::json!({"entity": {"type": "minecraft:zombie"}}),
                    &conditions
                ),
                "{id}"
            );
        }
        assert!(!matches(
            "minecraft:brewed_potion",
            &serde_json::json!({}),
            &serde_json::json!({"potion": "minecraft:awkward"}),
        ));
        assert!(!matches(
            "minecraft:slide_down_block",
            &serde_json::json!({"block": "minecraft:honey_block"}),
            &serde_json::json!({"blocks": "minecraft:honey_block", "state": {}}),
        ));
    }

    /// 一次受伤的 `damage`：伤害类型、直接实体（`null` 是没有）、造成者是玩家、数值。
    fn hurt(kind: &str, direct: Value, dealt: f64, blocked: bool) -> Value {
        serde_json::json!({
            "dealt": dealt,
            "taken": dealt,
            "blocked": blocked,
            "type": {
                "type": kind,
                "direct_entity": direct,
                "source_entity": {"type": "minecraft:player"},
                "is_direct": false,
            },
        })
    }

    fn hurts(id: &str, criterion: &str, trigger: &str, damage: Value) -> bool {
        let event = serde_json::json!({
            "entity": {"type": "minecraft:zombie", "dimension": "minecraft:overworld"},
            "damage": damage,
        });
        matches(trigger, &event, &official(id, criterion))
    }

    /// 「过度杀伤」：重锤下砸（`#mace_smash`）、直接实体是主手拿重锤的玩家、`dealt` 至少 100。
    /// 差一样都不给。
    #[test]
    fn overoverkill_needs_a_mace_smash_of_at_least_100() {
        let id = "minecraft:adventure/overoverkill";
        let holding = |item: &str| {
            serde_json::json!({
                "type": "minecraft:player",
                "dimension": "minecraft:overworld",
                "equipment": {"mainhand": item},
            })
        };
        let smash = |item: &str, dealt: f64| {
            let mut damage = hurt("minecraft:mace_smash", holding(item), dealt, false);
            damage["type"]["is_direct"] = true.into();
            damage
        };
        let trigger = "minecraft:player_hurt_entity";
        assert!(hurts(
            id,
            "overoverkill",
            trigger,
            smash("minecraft:mace", 100.0)
        ));
        assert!(!hurts(
            id,
            "overoverkill",
            trigger,
            smash("minecraft:mace", 99.5)
        ));
        assert!(!hurts(
            id,
            "overoverkill",
            trigger,
            smash("minecraft:iron_sword", 120.0)
        ));
        let mut swing = smash("minecraft:mace", 120.0);
        swing["type"]["type"] = "minecraft:player_attack".into();
        assert!(!hurts(id, "overoverkill", trigger, swing));
    }

    /// 「瞄准目标」「抛掷玩笑」：直接实体是箭（`#arrows`）/ 三叉戟、伤害带 `#is_projectile`。
    /// 近战、换了弹射物、直接实体丢了都不给。
    #[test]
    fn projectile_hurt_criteria_check_the_direct_entity() {
        let trigger = "minecraft:player_hurt_entity";
        let arrow = ("minecraft:adventure/shoot_arrow", "shot_arrow");
        let trident = ("minecraft:adventure/throw_trident", "shot_trident");
        let by =
            |kind: &str, direct: &str| hurt(kind, serde_json::json!({"type": direct}), 6.0, false);
        assert!(hurts(
            arrow.0,
            arrow.1,
            trigger,
            by("minecraft:arrow", "minecraft:arrow")
        ));
        assert!(hurts(
            arrow.0,
            arrow.1,
            trigger,
            by("minecraft:arrow", "minecraft:spectral_arrow")
        ));
        assert!(!hurts(
            arrow.0,
            arrow.1,
            trigger,
            by("minecraft:trident", "minecraft:trident")
        ));
        assert!(!hurts(
            arrow.0,
            arrow.1,
            trigger,
            hurt("minecraft:arrow", Value::Null, 6.0, false)
        ));
        assert!(hurts(
            trident.0,
            trident.1,
            trigger,
            by("minecraft:trident", "minecraft:trident")
        ));
        assert!(!hurts(
            trident.0,
            trident.1,
            trigger,
            by("minecraft:arrow", "minecraft:arrow")
        ));
        assert!(!hurts(
            trident.0,
            trident.1,
            trigger,
            by("minecraft:player_attack", "minecraft:trident")
        ));
    }

    /// 「不吃这套，谢谢」：`entity_hurt_player` 的同一套 `DamagePredicate`，弹射物伤害要被盾挡下。
    #[test]
    fn deflect_arrow_needs_a_blocked_projectile() {
        let id = "minecraft:story/deflect_arrow";
        let trigger = "minecraft:entity_hurt_player";
        let arrow = serde_json::json!({"type": "minecraft:arrow"});
        let hit = |kind: &str, blocked: bool| serde_json::json!({"damage": hurt(kind, arrow.clone(), 3.0, blocked)});
        let official = official(id, "deflected_projectile");
        assert!(matches(trigger, &hit("minecraft:arrow", true), &official));
        assert!(!matches(trigger, &hit("minecraft:arrow", false), &official));
        assert!(!matches(
            trigger,
            &hit("minecraft:mob_attack", true),
            &official
        ));
    }

    /// 「自愿流放」：死者是袭击者、头盔槽是灾厄旗帜（八层图案 + 名字组件都要对上）。
    #[test]
    fn voluntary_exile_reads_the_victims_head_slot() {
        let official = official("minecraft:adventure/voluntary_exile", "voluntary_exile");
        let blow = mc_bamboo_blocks::KillingBlow {
            damage_type: mc_bamboo_blocks::entity::mob::DamageKind::PlayerAttack,
            direct_type: Some(mc_bamboo_data::registries::entity_type::PLAYER),
            source_type: Some(mc_bamboo_data::registries::entity_type::PLAYER),
            is_direct: true,
        };
        let banner = mc_bamboo_blocks::entity::mob::raider::ominous_banner();
        let plain = ItemStack::new(mc_bamboo_data::items::WHITE_BANNER, 1);
        let kill = |victim: i32, head: Option<&ItemStack>| {
            let event = killed_entity_payload(victim, "minecraft:overworld", &blow, head);
            matches("minecraft:player_killed_entity", &event, &official)
        };
        use mc_bamboo_data::registries::entity_type as types;
        assert!(kill(types::PILLAGER, Some(&banner)));
        assert!(kill(types::VINDICATOR, Some(&banner)));
        assert!(!kill(types::PILLAGER, Some(&plain)));
        assert!(!kill(types::PILLAGER, None));
        assert!(!kill(types::ZOMBIE, Some(&banner)));
    }

    /// 官方每条判据的 `player` 谓词都能解析成 `mc-bamboo-loot` 的条件：解析不了的在游戏里
    /// 恒判不匹配（[`player_condition_holds`]），这条进度就拿不到。
    ///
    /// Every official criterion's `player` predicate parses into an `mc-bamboo-loot`
    /// condition: one that does not is never matched in game ([`player_condition_holds`]) and
    /// the advancement could not be earned.
    #[test]
    fn official_player_predicates_all_parse() {
        let tree = AdvancementTree::global();
        let conditions = PlayerConditions::compile(tree);
        let mut checked = 0;
        let mut broken = Vec::new();
        for (index, node) in tree.nodes.iter().enumerate() {
            for (name, criterion) in &node.advancement.criteria {
                if criterion.conditions.get("player").is_none() {
                    continue;
                }
                checked += 1;
                if conditions
                    .get(index, name)
                    .and_then(|cached| cached.condition.as_ref())
                    .is_none()
                {
                    broken.push(format!("{} / {name}", node.id));
                }
            }
        }
        assert!(checked > 50, "只查到 {checked} 条");
        assert!(broken.is_empty(), "{broken:#?}");
    }

    /// 官方每条判据里 `player` 以外的实体谓词（直接写的实体字段，加上伤害来源的
    /// `direct_entity` / `source_entity`）用到的子谓词都已建模：对一份字段齐全的实体描述
    /// 求值不会落到「没建模」（`None`）。官方判据新用到别的子谓词（比如别的品种组件）时
    /// 这里会报出来。
    ///
    /// Every entity sub-predicate the official criteria use outside `player` (entity fields
    /// written directly, plus the damage source's `direct_entity` / `source_entity`) is
    /// modelled: evaluating them against a description with every field never lands on
    /// "unmodelled" (`None`). A new sub-predicate in the official criteria (another variant
    /// component, say) shows up here.
    #[test]
    fn official_entity_predicates_are_all_modelled() {
        const ENTITY_FIELDS: &[&str] = &[
            "entity",
            "villager",
            "zombie",
            "child",
            "parent",
            "partner",
            "lightning",
            "bystander",
            "cause",
            "projectile",
            "victims",
        ];
        let descriptor = |kind: &str| {
            serde_json::json!({
                "type": kind,
                "dimension": "minecraft:overworld",
                "flags": {"is_baby": false},
                "vehicle": null,
                "equipment": {},
                "components": {},
                "distance": entity_distance(
                    mc_bamboo_core::Vec3::default(),
                    mc_bamboo_core::Vec3::new(1.0, 2.0, 3.0),
                ),
                "lightning": {"blocks_set_on_fire": 0},
            })
        };
        let (zombie, bolt) = (
            descriptor("minecraft:zombie"),
            descriptor("minecraft:lightning_bolt"),
        );
        let mut checked = 0;
        let mut unmodelled = Vec::new();
        let tree = AdvancementTree::global();
        for node in &tree.nodes {
            for (name, criterion) in &node.advancement.criteria {
                let Some(fields) = criterion.conditions.as_object() else {
                    continue;
                };
                let label = format!("{} / {name}", node.id);
                for (key, value) in fields {
                    if ENTITY_FIELDS.contains(&key.as_str()) {
                        let terms = match value {
                            Value::Array(terms) if key == "victims" => terms.iter().collect(),
                            _ => vec![value],
                        };
                        for term in terms {
                            checked += 1;
                            for actual in [&zombie, &bolt] {
                                if condition_value(term, Some(actual)).is_none() {
                                    unmodelled.push(format!("{label}: {key}"));
                                }
                            }
                        }
                    }
                    if key == "killing_blow" || key == "damage" {
                        let source = if key == "damage" {
                            value.get("type")
                        } else {
                            Some(value)
                        };
                        let entities = [
                            value.get("source_entity"),
                            source.and_then(|source| source.get("direct_entity")),
                            source.and_then(|source| source.get("source_entity")),
                        ];
                        for predicate in entities.into_iter().flatten() {
                            checked += 1;
                            if entity_predicate_value(predicate, &zombie).is_none() {
                                unmodelled.push(format!("{label}: {key}"));
                            }
                        }
                    }
                }
            }
        }
        assert!(checked >= 40, "只查到 {checked} 条实体谓词");
        assert!(unmodelled.is_empty(), "没建模的实体谓词：{unmodelled:#?}");
    }

    /// 品种组件：驯服的黑猫只算「恋猫狂」的 `black`。
    #[test]
    fn tamed_cat_variants_compare_the_component() {
        let event = serde_json::json!({"entity": {
            "type": "minecraft:cat",
            "components": {"minecraft:cat/variant": "minecraft:black"},
        }});
        let catalogue = "minecraft:husbandry/complete_catalogue";
        assert!(matches(
            "minecraft:tame_animal",
            &event,
            &official(catalogue, "minecraft:black")
        ));
        assert!(!matches(
            "minecraft:tame_animal",
            &event,
            &official(catalogue, "minecraft:all_black")
        ));
    }
}
