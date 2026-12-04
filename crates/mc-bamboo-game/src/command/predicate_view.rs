//! `/execute if predicate`：把命令上下文接到 `mc-bamboo-loot` 的条件求值上。
//!
//! 官方 `ExecuteCommand.checkCustomPredicate` 用 `LootContextParamSets.COMMAND` 建上下文：
//! `ORIGIN` 是来源位置，`THIS_ENTITY` 是来源实体（可以没有），随机源是世界的随机源。
//! 这里按同样的参数建 [`LootParams`]，实体侧面由 [`entity_view`] 从玩家表或实体表读，
//! 世界查询由 [`CommandLevel`] 回答。
//!
//! `/execute if predicate`: wires a command context to the condition evaluator in
//! `mc-bamboo-loot`. Official `ExecuteCommand.checkCustomPredicate` builds a
//! `LootContextParamSets.COMMAND` context: `ORIGIN` is the source position, `THIS_ENTITY`
//! the optional source entity, and the random source is the level's.

use mc_bamboo_blocks::{
    BlockState, CollisionContext, PistonMoving, ShulkerBoxEntity,
    entity::{FIRST_ENTITY_ID, KindPublic, KindState},
    shape::block_collision_boxes,
    state::LIT,
};
use mc_bamboo_core::{Aabb, BlockPos, Hand, LightLayer, Vec3};
use mc_bamboo_data::registries::entity_type;
use mc_bamboo_data::tags::block_tags;
use mc_bamboo_loot::{
    AdvancementView, EffectView, EntityView, EquipmentSlot, InputView, LevelView, LootCondition,
    LootContext, LootError, LootParams, PlayerView, Position,
};
use mc_bamboo_nbt::Tag;
use mc_bamboo_protocol::packet::play::{EquipmentSlot as WireSlot, GameMode};
use serde_json::Value as Json;

use crate::{
    command::{
        data_source::{self, Kind, Source},
        feedback::{CommandFail, fail},
        select::Target,
    },
    interaction::level::game_stack_to_loot,
    player::Player,
    region::Region,
};

/// 载具链和乘客链最多各跟几层；官方没有上限，实体骑乘本身不会成环。
///
/// How many vehicle and passenger links are followed. Vanilla has no limit; riding
/// never forms a cycle.
const MAX_VEHICLE_DEPTH: usize = 4;

/// 对一个内联谓词求值。`tag` 是命令里写的 SNBT 值；里面的标签和按名字的引用按世界
/// 当前那一代解析。
///
/// Evaluate one inline predicate. `tag` is the SNBT value written in the command; its tags
/// and references by name resolve in the world's current generation.
pub(crate) fn test(
    region: &mut Region,
    origin: Vec3,
    entity: Option<Target>,
    tag: &Tag,
) -> Result<bool, CommandFail> {
    let json = tag_to_json(tag, None);
    let data = region.global.data.clone();
    let condition = data
        .loot
        .scope(|| LootCondition::parse(&json))
        .map_err(|_| fail("argument.resource_or_id.failed_to_parse"))?;
    let looking_at = json.to_string().contains("looking_at");
    test_condition(region, origin, entity, &condition, looking_at)
}

/// 对世界当前那一代 `predicate` 注册表里的一个名字求值。
///
/// Evaluate one name of the `predicate` registry in the world's current generation.
pub(crate) fn test_named(
    region: &mut Region,
    origin: Vec3,
    entity: Option<Target>,
    name: &str,
) -> Result<bool, CommandFail> {
    use mc_bamboo_loot::data::Kind;
    let data = region.global.data.clone();
    let missing = || {
        crate::command::feedback::fail_with(
            "argument.resource_or_id.no_such_element",
            [name.into(), "minecraft:predicate".into()],
        )
    };
    let condition = data
        .loot
        .predicate(name)
        .map_err(|_| fail("command.failed"))?
        .ok_or_else(missing)?;
    // 引用别的谓词时不往下追原文，直接当作可能用到 `looking_at`。
    // A predicate that references another is not followed through its text; it is taken
    // as possibly using `looking_at`.
    let looking_at = data
        .loot
        .text(Kind::Predicate, name)
        .is_some_and(|text| text.contains("looking_at") || text.contains("reference"));
    test_condition(region, origin, entity, &condition, looking_at)
}

fn test_condition(
    region: &mut Region,
    origin: Vec3,
    entity: Option<Target>,
    condition: &LootCondition,
    looking_at: bool,
) -> Result<bool, CommandFail> {
    let mut this_entity = entity.and_then(|target| entity_view(region, target, 0));
    // `looking_at` 要打射线、借可变的方块视图，只在谓词里真有它时才算：先建好视角树，
    // 再给树里出现的每名玩家（来源本身、载具、乘客、目标）各打一次射线。
    // `looking_at` casts a ray through the mutable block view, so it is computed only when
    // the predicate mentions it: build the view tree first, then cast one ray per player
    // in the tree (the source, vehicles, passengers, targets).
    if looking_at && let Some(view) = this_entity.as_mut() {
        let mut names = Vec::new();
        players_in(view, &mut names);
        let rays: Vec<(String, Option<Target>)> = names
            .into_iter()
            .filter_map(|name| {
                let id = region.players.values().find(|p| p.name == name)?.id;
                Some((name, crate::command::looking_at::target(region, id)))
            })
            .collect();
        fill_looking_at(region, &rays, view);
    }
    let region: &Region = region;
    let level = CommandLevel { region };
    let mut params = LootParams::new(0.0).with_origin(Position::new(origin.x, origin.y, origin.z));
    params.level = Some(&level);
    params.this_entity = this_entity;
    let random = region.random.source();
    match condition.test(&LootContext::new(&params, random)) {
        Ok(passed) => Ok(passed),
        // 还没建模的谓词部分明确报错，不静默判假。
        // A predicate part that is not modelled fails loudly instead of testing false.
        Err(LootError::Unsupported(_) | LootError::Invalid(_)) => Err(fail("command.failed")),
        Err(_) => Err(fail("command.failed")),
    }
}

/// 视角树里出现的玩家（按记分名），顺着载具、乘客和目标往下找。
///
/// The players in a view tree by scoreboard name, following vehicles, passengers and targets.
fn players_in(view: &EntityView, out: &mut Vec<String>) {
    if view.player.is_some()
        && let Some(name) = &view.scoreboard_name
        && !out.contains(name)
    {
        out.push(name.clone());
    }
    for child in child_views(view) {
        players_in(child, out);
    }
}

/// 把射线结果填进视角树里每名玩家的 `looking_at`。
///
/// Fill each player's `looking_at` in the view tree with its ray result.
fn fill_looking_at(region: &Region, rays: &[(String, Option<Target>)], view: &mut EntityView) {
    let name = view.scoreboard_name.clone();
    if let Some(player) = view.player.as_mut()
        && let Some((_, seen)) = rays.iter().find(|(ray, _)| Some(ray) == name.as_ref())
    {
        player.looking_at = Some(
            seen.and_then(|target| entity_view(region, target, 1))
                .map(Box::new),
        );
    }
    if let Some(vehicle) = view.vehicle.as_deref_mut() {
        fill_looking_at(region, rays, vehicle);
    }
    for passenger in &mut view.passengers {
        fill_looking_at(region, rays, passenger);
    }
    if let Some(target) = view.targeted_entity.as_deref_mut() {
        fill_looking_at(region, rays, target);
    }
}

fn child_views(view: &EntityView) -> impl Iterator<Item = &EntityView> {
    view.vehicle
        .as_deref()
        .into_iter()
        .chain(view.passengers.iter())
        .chain(view.targeted_entity.as_deref())
}

/// 把 SNBT 值转成条件解析器吃的 JSON。
///
/// 官方直接用 `NbtOps` 解码，这里借 JSON 这一层，所以有三处约定：字节 0 / 1 当布尔
/// （SNBT 的 `true` / `false` 就是它们）；键叫 `nbt` 或 `minecraft:nbt` 的复合标签转回
/// SNBT 字符串，保住数值类型（官方 `TagParser.LENIENT_CODEC` 两种写法等价）；`type`
/// 的值没写命名空间时补 `minecraft:`。
///
/// Convert an SNBT value into the JSON the condition parser reads. Vanilla decodes with
/// `NbtOps` directly; going through JSON needs three conventions: bytes 0 and 1 become
/// booleans (that is what SNBT `true` and `false` are); a compound under the key `nbt`
/// or `minecraft:nbt` goes back to an SNBT string so number types survive (both spellings
/// are equivalent under `TagParser.LENIENT_CODEC`); and a `type` value without a
/// namespace gets `minecraft:`.
pub(crate) fn tag_to_json(tag: &Tag, key: Option<&str>) -> Json {
    match tag {
        Tag::Byte(value @ (0 | 1)) => Json::Bool(*value == 1),
        Tag::Byte(value) => Json::from(*value),
        Tag::Short(value) => Json::from(*value),
        Tag::Int(value) => Json::from(*value),
        Tag::Long(value) => Json::from(*value),
        Tag::Float(value) => Json::from(*value),
        Tag::Double(value) => Json::from(*value),
        Tag::String(text) => match key {
            Some("type") if !text.contains(':') => Json::String(format!("minecraft:{text}")),
            _ => Json::String(text.clone()),
        },
        Tag::ByteArray(values) => values.iter().map(|value| Json::from(*value)).collect(),
        Tag::IntArray(values) => values.iter().map(|value| Json::from(*value)).collect(),
        Tag::LongArray(values) => values.iter().map(|value| Json::from(*value)).collect(),
        Tag::List(values) => values
            .iter()
            .map(|value| tag_to_json(value, None))
            .collect(),
        Tag::Compound(_) if matches!(key, Some("nbt" | "minecraft:nbt")) => {
            Json::String(tag.to_snbt())
        }
        Tag::Compound(entries) => Json::Object(
            entries
                .iter()
                .map(|(name, value)| (name.clone(), tag_to_json(value, Some(name))))
                .collect(),
        ),
    }
}

/// 一个命令目标在谓词眼里的样子。目标已经不在时返回 `None`（官方的 `THIS_ENTITY` 为空）。
///
/// What a command target looks like to a predicate, or `None` once it is gone, which is
/// an absent `THIS_ENTITY` in vanilla.
pub(crate) fn entity_view(region: &Region, target: Target, depth: usize) -> Option<EntityView> {
    let mut view = match target {
        Target::Player(id) => region
            .players
            .get(&id)
            .map(|player| player_view(region, player)),
        Target::World(uid) => world_entity_view(region, uid, depth),
    }?;
    // `minecraft:slots` 子谓词按 `SlotProvider.getSlot` 逐格问。
    // The `minecraft:slots` sub-predicate queries `SlotProvider.getSlot` per id.
    view.slots = crate::command::slots::entity_slots(region, target);
    Some(view)
}

/// 官方 `PassengerPredicate` 看的是 `Entity.getPassengers()` 的完整名单。乘客可能是
/// 玩家（ID 小于 `FIRST_ENTITY_ID`）或非玩家实体，逐个按目标建出完整视角；载具链和
/// 乘客链共用同一个深度上限，骑乘树里万一成环也不会无限递归。
///
/// Official `PassengerPredicate` reads the full `Entity.getPassengers()` list. A
/// passenger is either a player (id below `FIRST_ENTITY_ID`) or a world entity; each is
/// turned into a full view. Vehicle and passenger chains share one depth cap so a
/// cyclic riding tree cannot recurse forever.
fn passenger_views(region: &Region, uid: i32, depth: usize) -> Vec<EntityView> {
    if depth >= MAX_VEHICLE_DEPTH {
        return Vec::new();
    }
    crate::riding::passengers(region, uid)
        .into_iter()
        .filter_map(|passenger| {
            let target = if passenger < FIRST_ENTITY_ID {
                Target::Player(crate::inbound::PlayerId(passenger))
            } else {
                Target::World(passenger)
            };
            entity_view(region, target, depth + 1)
        })
        .collect()
}

fn game_mode_name(mode: GameMode) -> &'static str {
    match mode {
        GameMode::Survival => "survival",
        GameMode::Creative => "creative",
        GameMode::Adventure => "adventure",
        GameMode::Spectator => "spectator",
    }
}

fn effect_views<'a>(
    effects: impl Iterator<Item = &'a mc_bamboo_blocks::entity::mob::effects::EffectInstance>,
) -> Vec<EffectView> {
    effects
        .map(|instance| EffectView {
            effect: instance.effect,
            amplifier: instance.amplifier,
            duration: instance.duration,
            ambient: instance.ambient,
            visible: instance.visible,
        })
        .collect()
}

fn player_view(region: &Region, player: &Player) -> EntityView {
    let mut view = player_entity_view(player);
    player_world_fields(&region.chunks, &region.block_entities, player, &mut view);
    view.team = region
        .global
        .scoreboard
        .team_of(&player.name)
        .map(str::to_owned);
    view
}

/// 玩家自己身上的那部分实体视角（标志、移动、装备、效果、按键、NBT），不读计分板。
/// 命令谓词再补上队伍；生物死亡、开箱、宝库这些掉落路径直接用它。
///
/// The part of a player's entity view that lives on the player (flags, movement,
/// equipment, effects, input, NBT), without the scoreboard. Command predicates add
/// the team; the loot paths for mob deaths, container unpacking and vaults use it as is.
pub(crate) fn player_entity_view(player: &Player) -> EntityView {
    let mut view = player_entity_view_without_nbt(player);
    view.nbt = Some(crate::player_save::entity_tag(player));
    view
}

/// 同 [`player_entity_view`]，不建 NBT（整份玩家存档，代价大）。
///
/// As [`player_entity_view`] without the NBT (the whole player save, which is costly).
fn player_entity_view_without_nbt(player: &Player) -> EntityView {
    let mut view = EntityView::new(entity_type::PLAYER);
    view.is_living = true;
    view.is_on_ground = player.on_ground;
    view.is_on_fire = crate::player_environment::is_on_fire(player);
    view.is_sneaking = player.sync.is_crouching();
    view.is_sprinting = player.sync.is_sprinting();
    view.is_fall_flying = player.sync.is_fall_flying();
    // 官方 `EntityFlagsPredicate`：`isFallFlying() || player.getAbilities().flying`，
    // 创造模式飞行也算「在飞」。
    // Official `EntityFlagsPredicate`: `isFallFlying() || player.getAbilities().flying`;
    // creative flight counts as flying too.
    view.is_flying = view.is_fall_flying || player.sync.flying;
    view.is_swimming = player.motion.swimming;
    let position = player.position();
    view.position = Some(Position::new(position.x, position.y, position.z));
    // `ServerPlayer.getKnownMovement()` 是最近一次客户端位移，不是物理速度；
    // `MovementPredicate` 会再乘 20 变成每秒距离。
    // `ServerPlayer.getKnownMovement()` is the last client displacement, not the physics
    // velocity; `MovementPredicate` scales it by 20 into a per-second speed.
    let known = player.motion.known_movement;
    view.movement = Some(Position::new(known.x, known.y, known.z));
    view.fall_distance = Some(player.motion.fall_distance);
    view.equipment[EquipmentSlot::Mainhand.index()] =
        Some(game_stack_to_loot(player.inventory.held(Hand::Main)));
    view.equipment[EquipmentSlot::Offhand.index()] =
        Some(game_stack_to_loot(player.inventory.held(Hand::Off)));
    for (loot, wire) in [
        (EquipmentSlot::Feet, WireSlot::Feet),
        (EquipmentSlot::Legs, WireSlot::Legs),
        (EquipmentSlot::Chest, WireSlot::Chest),
        (EquipmentSlot::Head, WireSlot::Head),
        (EquipmentSlot::Body, WireSlot::Body),
        (EquipmentSlot::Saddle, WireSlot::Saddle),
    ] {
        view.equipment[loot.index()] = player.inventory.equipment(wire).map(game_stack_to_loot);
    }
    view.effects = effect_views(player.effects.iter());
    view.scoreboard_name = Some(player.name.clone());
    view.tick_count = Some(player.entity_ticks);
    view.player = Some(Box::new(PlayerView {
        experience_level: player.experience.level,
        food_level: player.health.food.food_level,
        saturation: player.health.food.saturation,
        game_mode: game_mode_name(player.game_mode),
        input: Some(input_view(player.sync.last_input_flags)),
        looking_at: None,
    }));
    view
}

/// 进度触发器的 `player` 谓词眼里的这名玩家（`EntityPredicate.createContext(player, player)`）：
/// 和命令谓词同一份视角，载具照 `Entity.getVehicle()` 补上（乘客在载具的视角里）；不建 NBT
/// 和槽位（官方进度的玩家谓词不用，用到时求值报不支持、判不匹配）；`looking_at` 只在要的时候
/// 打一次射线。
///
/// The player as an advancement trigger's `player` predicate sees it
/// (`EntityPredicate.createContext(player, player)`): the command predicate view plus the
/// vehicle from `Entity.getVehicle()` (whose view lists the passengers); no NBT or slots
/// (official advancement player predicates use neither, and using them evaluates as
/// unsupported, so no match); `looking_at` casts its ray only when asked.
pub(crate) fn advancement_player_view(
    region: &mut Region,
    id: crate::inbound::PlayerId,
    looking_at: bool,
) -> Option<EntityView> {
    let seen = if looking_at {
        super::looking_at::target(region, id)
    } else {
        None
    };
    let region: &Region = region;
    let player = region.players.get(&id)?;
    let mut view = player_entity_view_without_nbt(player);
    player_world_fields(&region.chunks, &region.block_entities, player, &mut view);
    view.team = region
        .global
        .scoreboard
        .team_of(&player.name)
        .map(str::to_owned);
    if let Some(vehicle) = player.riding.vehicle {
        view.vehicle = entity_view(region, Target::World(vehicle), 1).map(Box::new);
    }
    if looking_at && let Some(player) = view.player.as_mut() {
        player.looking_at = Some(
            seen.and_then(|target| entity_view(region, target, 1))
                .map(Box::new),
        );
    }
    Some(view)
}

/// 官方 `Entity.getOnPos()` 的偏移。
/// The offset of vanilla `Entity.getOnPos()`.
const ON_POS_OFFSET: f32 = 1.0e-5;

/// 官方 `Entity.getBlockPosBelowThatAffectsMyMovement()` 的偏移。
/// The offset of vanilla `Entity.getBlockPosBelowThatAffectsMyMovement()`.
const MOVEMENT_POS_OFFSET: f32 = 0.500001;

/// 玩家脚下要读世界的三项：`getOnPos()`（`stepping_on`）、
/// `getBlockPosBelowThatAffectsMyMovement()`（`movement_affected_by`）和 `isInWater()`
/// （`flags.is_in_water`）。命令谓词和掉落路径共用。
///
/// The three player facts that read the world: `getOnPos()` (`stepping_on`),
/// `getBlockPosBelowThatAffectsMyMovement()` (`movement_affected_by`) and `isInWater()`
/// (`flags.is_in_water`). Shared by command predicates and the loot paths.
pub(crate) fn player_world_fields(
    chunks: &mc_bamboo_world::store::ChunkStore,
    block_entities: &mc_bamboo_blocks::BlockEntities,
    player: &Player,
    view: &mut EntityView,
) {
    let blocks = crate::player_move::PlayerBlocks::new(chunks, block_entities);
    let supporting = supporting_block(player, &blocks);
    let position = player.position();
    let at = |offset| {
        let pos =
            mc_bamboo_blocks::entity::on_pos(position, supporting, offset, |pos| blocks.state(pos));
        (pos.x, pos.y, pos.z)
    };
    view.on_pos = Some(at(ON_POS_OFFSET));
    view.movement_affected_by_pos = Some(at(MOVEMENT_POS_OFFSET));
    view.is_in_water =
        crate::player_move::touches_fluid(player, &blocks, mc_bamboo_data::tags::fluid_tags::WATER);
}

/// 玩家的 `mainSupportingBlockPos`。官方每次接受移动都在 `checkSupportingBlock` 里
/// 记下它；Bamboo 不存，按同一条规则（脚下一薄片，找不到时退回上一步的位移再找）现算。
///
/// The player's `mainSupportingBlockPos`. Vanilla records it in `checkSupportingBlock`
/// on every accepted move; Bamboo does not store it and recomputes it with the same rule
/// (a thin slab under the feet, retried against the last displacement when empty).
fn supporting_block(
    player: &Player,
    blocks: &crate::player_move::PlayerBlocks<'_>,
) -> Option<BlockPos> {
    if !player.on_ground {
        return None;
    }
    let body = crate::player_move::movement_box(player);
    let slab = mc_bamboo_blocks::shape::Aabb::new(
        body.min_x,
        body.min_y - 1.0e-6,
        body.min_z,
        body.max_x,
        body.min_y,
        body.max_z,
    );
    let find = |area| {
        mc_bamboo_blocks::entity::find_supporting_block(
            player.position(),
            area,
            crate::player_move::move_context(player),
            mc_bamboo_blocks::world::CollisionBlocks {
                block_at: |pos| blocks.state(pos),
                piston_at: |pos| blocks.piston(pos),
                shulker_at: |pos| blocks.shulker(pos),
            },
        )
    };
    let movement = player.motion.known_movement;
    find(slab).or_else(|| find(slab.moved(-movement.x, 0.0, -movement.z)))
}

/// 世界实体脚下的三项，读实体自己记的 `mainSupportingBlockPos` 和 `wasTouchingWater`。
///
/// The same three facts for a world entity, from its own `mainSupportingBlockPos` and
/// `wasTouchingWater`.
fn entity_world_fields(region: &Region, uid: i32, view: &mut EntityView) {
    let Some(entity) = region.entities.get(uid) else {
        return;
    };
    let at = |offset| {
        let pos = mc_bamboo_blocks::entity::on_pos(
            entity.position,
            entity.main_supporting_block,
            offset,
            |pos| region.chunks.block(pos).map_or(BlockState::AIR, BlockState),
        );
        (pos.x, pos.y, pos.z)
    };
    view.on_pos = Some(at(ON_POS_OFFSET));
    view.movement_affected_by_pos = Some(at(MOVEMENT_POS_OFFSET));
    view.is_in_water = entity.in_water;
}

/// 官方 `Input.STREAM_CODEC` 的七位按键；`sneak` 对应 `Input.shift()`。
///
/// The seven key bits of the official `Input.STREAM_CODEC`; `sneak` is `Input.shift()`.
fn input_view(flags: u8) -> InputView {
    InputView {
        forward: flags & 0x01 != 0,
        backward: flags & 0x02 != 0,
        left: flags & 0x04 != 0,
        right: flags & 0x08 != 0,
        jump: flags & 0x10 != 0,
        sneak: flags & 0x20 != 0,
        sprint: flags & 0x40 != 0,
    }
}

fn loot_slot(slot: WireSlot) -> EquipmentSlot {
    match slot {
        WireSlot::MainHand => EquipmentSlot::Mainhand,
        WireSlot::OffHand => EquipmentSlot::Offhand,
        WireSlot::Feet => EquipmentSlot::Feet,
        WireSlot::Legs => EquipmentSlot::Legs,
        WireSlot::Chest => EquipmentSlot::Chest,
        WireSlot::Head => EquipmentSlot::Head,
        WireSlot::Body => EquipmentSlot::Body,
        WireSlot::Saddle => EquipmentSlot::Saddle,
    }
}

fn world_entity_view(region: &Region, uid: i32, depth: usize) -> Option<EntityView> {
    let public = region.entities.public_at(uid)?;
    let mut view = EntityView::new(public.kind.entity_type());
    view.position = Some(Position::new(
        public.position.x,
        public.position.y,
        public.position.z,
    ));
    view.movement = Some(Position::new(
        public.delta.x,
        public.delta.y,
        public.delta.z,
    ));
    view.is_on_ground = public.on_ground;
    entity_world_fields(region, uid, &mut view);
    if let KindPublic::Mob(mob) = &public.kind {
        view.is_living = true;
        view.is_baby = mob.baby;
        view.is_on_fire = mob.on_fire;
        view.effects = effect_views(mob.status_effects.iter());
        for (slot, stack) in &mob.equipment {
            view.equipment[loot_slot(*slot).index()] = Some(game_stack_to_loot(stack));
        }
    }
    let row = region
        .entities
        .row_of(uid)
        .and_then(|row| region.entities.row_at(row));
    if let Some(row) = row {
        // 官方 `Entity.getScoreboardName()`：非玩家实体用带连字符的 UUID 字符串。
        // 生物从 `KindPublic::Mob.uuid` 取，其余实体由实体 ID 确定性派生；这样
        // `entity_scores` 对非生物会去查计分板并判假，而不是报「不支持」。
        // Official `Entity.getScoreboardName()`: the hyphenated UUID string for a
        // non-player entity. Mobs read `KindPublic::Mob.uuid`, others derive it from
        // the entity id, so `entity_scores` on a non-living entity queries the
        // scoreboard and tests false instead of reporting unsupported.
        let name = uuid::Uuid::from_bytes(mc_bamboo_blocks::archive::entity::entity_uuid_of(row))
            .to_string();
        view.team = region.global.scoreboard.team_of(&name).map(str::to_owned);
        view.scoreboard_name = Some(name);
        if let KindState::Mob(mob) = &row.state.kind {
            view.scoreboard_tags = mob.tags.clone();
            // 官方 `targeted_entity`：`Mob.getTarget()`；玩家目标的 uid 落在玩家 ID 段。
            // Vanilla `targeted_entity` is `Mob.getTarget()`; a player target's uid is
            // in the player id range.
            if depth < MAX_VEHICLE_DEPTH
                && let Some(target) = mob.target
            {
                let target = if target < FIRST_ENTITY_ID {
                    Target::Player(crate::inbound::PlayerId(target))
                } else {
                    Target::World(target)
                };
                view.targeted_entity = entity_view(region, target, depth + 1).map(Box::new);
            }
        }
    }
    view.nbt = data_source::read_view(
        &region.global,
        region,
        &Source {
            kind: Kind::Entity,
            block: None,
            entity: Some(Target::World(uid)),
            storage: None,
        },
    )
    .ok();
    // 载具链里的每一层也带上自己的槽位视图（`vehicle` 里嵌 `slots` 时要用）。
    // Each vehicle link carries its own slot view too (for a `slots` nested in
    // a `vehicle` predicate).
    view.slots = crate::command::slots::entity_slots(region, Target::World(uid));
    if depth < MAX_VEHICLE_DEPTH
        && let Some(vehicle) = public.vehicle
    {
        view.vehicle = world_entity_view(region, vehicle, depth + 1).map(Box::new);
    }
    view.passengers = passenger_views(region, uid, depth);
    Some(view)
}

/// 命令谓词要问的世界：方块、群系、流体、天空可见、亮度和结构走区块表与世界生成数据，
/// 天气、时间、积分板走岛上的全局快照，进度和配方书走玩家表。烟雾（营火）和统计没接，
/// 结构标签没能从官方导出，问到就报不支持。
///
/// The world a command predicate can ask. Blocks, biomes, fluids, sky visibility, light
/// and structures come from the chunk store and world-gen data; weather, time and the
/// scoreboard from the island's global snapshot; advancements and the recipe book from
/// the player table. Campfire smoke and statistics are not wired in, and structure tags
/// are not exported from vanilla, so those report unsupported.
pub(crate) struct CommandLevel<'a> {
    pub(crate) region: &'a Region,
}

impl LevelView for CommandLevel<'_> {
    fn command_storage(&self, name: &str) -> Option<mc_bamboo_nbt::Tag> {
        Some(self.region.global.command_storage.get(name))
    }

    fn is_loaded(&self, x: i32, y: i32, z: i32) -> Option<bool> {
        Some(self.region.chunks.block(BlockPos::new(x, y, z)).is_some())
    }

    fn block_state(&self, x: i32, y: i32, z: i32) -> Option<BlockState> {
        self.region
            .chunks
            .block(BlockPos::new(x, y, z))
            .map(BlockState)
    }

    fn loot_data(&self) -> &mc_bamboo_loot::LootData {
        &self.region.global.data.loot
    }

    fn loot_table_tag(&self, name: &str) -> Option<Vec<String>> {
        self.region
            .global
            .data
            .server_tags
            .get("loot_table", name)
            .map(<[String]>::to_vec)
    }

    fn recipes(&self) -> &mc_bamboo_recipes::RecipeManager<'_> {
        self.region.global.data.recipe_source.manager()
    }

    fn biome(&self, x: i32, y: i32, z: i32) -> Option<i32> {
        biome_at(self.region, BlockPos::new(x, y, z))
    }

    /// `BlockAndLightGetter.canSeeSky`：天空光亮度是否达到 15。
    ///
    /// `BlockAndLightGetter.canSeeSky`: whether the sky light level reaches 15.
    fn can_see_sky(&self, x: i32, y: i32, z: i32) -> Option<bool> {
        Some(
            self.region
                .chunks
                .light_value(LightLayer::Sky, BlockPos::new(x, y, z))
                >= 15,
        )
    }

    fn is_smokey(&self, x: i32, y: i32, z: i32) -> Option<bool> {
        let pos = BlockPos::new(x, y, z);
        // `CampfireBlock.isSmokeyPos`：五格内检查中心柱；阻挡时只检查它下方一格。
        // `CampfireBlock.isSmokeyPos`: check the central post for five blocks; when
        // blocked, check only the block directly below the obstruction.
        let post = Aabb::new(6.0 / 16.0, 0.0, 6.0 / 16.0, 10.0 / 16.0, 1.0, 10.0 / 16.0);
        let lit = |state: BlockState| state.is_tagged(block_tags::CAMPFIRES) && state.get(LIT);
        let state_at = |pos| {
            self.region
                .chunks
                .block(pos)
                .map_or(BlockState::AIR, BlockState)
        };
        for distance in 1..=5 {
            let check = pos.offset(0, -distance, 0);
            let state = state_at(check);
            if lit(state) {
                return Some(true);
            }
            let piston = self
                .region
                .block_entities
                .get::<PistonMoving>(pos)
                .map(PistonMoving::collision_shape);
            let shulker = self
                .region
                .block_entities
                .get::<ShulkerBoxEntity>(pos)
                .map(|block| block.bounding_box(state));
            if block_collision_boxes(
                state,
                pos,
                CollisionContext::Empty,
                piston.as_deref(),
                shulker,
            )
            .iter()
            .any(|bounds| bounds.intersects(post))
            {
                return Some(lit(state_at(check.offset(0, -1, 0))));
            }
        }
        Some(false)
    }

    fn is_raining(&self) -> Option<bool> {
        Some(self.region.global.block_weather.is_raining())
    }

    fn is_thundering(&self) -> Option<bool> {
        Some(self.region.global.block_weather.is_thundering())
    }

    /// `Level.getDayTime()`：默认（主世界）时钟的总刻数。
    ///
    /// `Level.getDayTime()`: total ticks of the default (overworld) clock.
    fn day_time(&self) -> Option<i64> {
        Some(self.region.global.clock.total_ticks)
    }

    /// `Level.getGameTime()`。
    fn game_time(&self) -> Option<i64> {
        Some(self.region.global.time.0)
    }

    /// `clockManager().getInstance(clock).totalTicks()`，`time_check` 用。
    ///
    /// `clockManager().getInstance(clock).totalTicks()` for `time_check`.
    fn clock_time(&self, clock: &str) -> Option<i64> {
        self.region
            .global
            .clocks()
            .into_iter()
            .find(|(name, _)| *name == clock)
            .map(|(_, instance)| instance.total_ticks)
    }

    fn dimension(&self) -> Option<&'static str> {
        Some(self.region.facts.key)
    }

    /// `LevelReader.getMaxLocalRawBrightness(pos)`：水平越界按官方返回 15，
    /// 否则为 `max(方块光, 天空光 - skyDarken)`。
    ///
    /// `LevelReader.getMaxLocalRawBrightness(pos)`: 15 outside the horizontal
    /// world bounds as in vanilla, otherwise `max(block light, sky light - skyDarken)`.
    fn light(&self, x: i32, y: i32, z: i32) -> Option<i32> {
        if !(-30_000_000..30_000_000).contains(&x) || !(-30_000_000..30_000_000).contains(&z) {
            return Some(15);
        }
        let pos = BlockPos::new(x, y, z);
        let sky = i32::from(self.region.chunks.light_value(LightLayer::Sky, pos));
        let block = i32::from(self.region.chunks.light_value(LightLayer::Block, pos));
        Some(block.max(sky - self.region.global.sky_darken))
    }

    /// `StructureManager.getStructureWithPieceAt(pos, structures).isValid()`：
    /// 从已交付列读取结构引用和起点，测试各结构件的包围盒，不重新生成结构。
    ///
    /// `StructureManager.getStructureWithPieceAt(pos, structures).isValid()`:
    /// read references and starts from delivered columns and test individual piece boxes
    /// without regenerating structures.
    fn structure_with_piece_at(
        &self,
        x: i32,
        y: i32,
        z: i32,
        structures: &[String],
    ) -> Option<bool> {
        if structures.iter().any(|name| name.starts_with('#')) {
            return None;
        }
        Some(super::structure_predicate::matches(
            &self.region.chunks,
            BlockPos::new(x, y, z),
            structures,
        ))
    }

    fn score(&self, holder: &str, objective: &str) -> Option<Option<i32>> {
        let board = &self.region.global.scoreboard;
        if !board.objective_exists(objective) {
            return Some(None);
        }
        Some(board.score_value(holder, objective))
    }

    fn player_stat(&self, player: &str, stat_type: &str, stat: &str) -> Option<i32> {
        let player = self
            .region
            .players
            .values()
            .find(|candidate| candidate.name == player)?;
        match stat_type {
            "minecraft:used" => {
                let id = mc_bamboo_data::items::ITEMS
                    .iter()
                    .position(|item| item.name == stat)?;
                Some(player.item_use_stats.item_used(id as i32))
            }
            "minecraft:custom" => {
                let id = mc_bamboo_data::registries::custom_stat::NAMES
                    .iter()
                    .position(|&name| name == stat)? as i32;
                Some(player.item_use_stats.custom(id))
            }
            _ => None,
        }
    }

    fn player_has_recipe(&self, player: &str, recipe: &str) -> Option<bool> {
        let player = self
            .region
            .players
            .values()
            .find(|candidate| candidate.name == player)?;
        Some(player.recipe_book.contains(recipe))
    }

    fn player_advancement(&self, player: &str, id: &str) -> Option<Option<AdvancementView>> {
        let player = self
            .region
            .players
            .values()
            .find(|candidate| candidate.name == player)?;
        let tree = self.region.global.data.advancements.tree();
        let Some(index) = tree.index(id) else {
            return Some(None);
        };
        // 官方 `getOrStartProgress`：还没有记录时是一份全未完成的进度。
        // Official `getOrStartProgress`: no record yet means nothing is done.
        let started;
        let progress = match player.advancements.progress.get(&index) {
            Some(progress) => progress,
            None => {
                started = mc_bamboo_advancements::progress_file::AdvancementProgress::start(
                    &tree.nodes[index].advancement,
                );
                &started
            }
        };
        Some(Some(AdvancementView {
            done: progress.is_done(),
            criteria: progress
                .criteria
                .iter()
                .map(|(name, obtained)| (name.clone(), obtained.is_some()))
                .collect(),
        }))
    }
}

/// `Level.getBiome(pos)` 的注册表 ID，走游戏层的 [`crate::biome_lookup::LevelBiomes`]：
/// 八角插值选 quart，区块在就读调色板（quart y 夹进世界），区块没加载就问群系源。
/// 官方这条路总有答案，所以这里总是 `Some`。
///
/// The registry id of `Level.getBiome(pos)` through the game-side
/// [`crate::biome_lookup::LevelBiomes`]: octant-interpolated quart, the chunk palette when
/// loaded (quart y clamped into the world), the biome source otherwise. Vanilla always
/// answers, so this is always `Some`.
pub(crate) fn biome_at(region: &Region, pos: BlockPos) -> Option<i32> {
    let biomes = crate::biome_lookup::LevelBiomes::new(&region.chunks, &region.global.world_gen);
    i32::try_from(biomes.biome(pos)).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn smoke_checks_below_the_first_blocking_shape() {
        use mc_bamboo_data::blocks::{CAMPFIRE, STONE};
        let (_, mut region, _) = crate::command::tests::world_with("Kitten", 2);
        let probe = BlockPos::new(4, -54, 6);
        let lit = BlockState(CAMPFIRE).with(LIT, true).0;
        assert!(region.chunks.set_block(probe.offset(0, -5, 0), lit));
        assert_eq!(
            CommandLevel { region: &region }.is_smokey(probe.x, probe.y, probe.z),
            Some(true)
        );
        assert!(region.chunks.set_block(probe.offset(0, -2, 0), STONE));
        assert_eq!(
            CommandLevel { region: &region }.is_smokey(probe.x, probe.y, probe.z),
            Some(false)
        );
        assert!(region.chunks.set_block(probe.offset(0, -3, 0), lit));
        assert_eq!(
            CommandLevel { region: &region }.is_smokey(probe.x, probe.y, probe.z),
            Some(true)
        );
    }

    #[test]
    fn player_view_reports_the_official_flags_movement_input_and_armor() {
        use crate::command::select::Target;
        let (_, mut region, id) = crate::command::tests::world_with("Kitten", 2);
        {
            let player = region.players.get_mut(&id).unwrap();
            player.sync.flying = true;
            player.motion.swimming = true;
            player.motion.known_movement = Vec3::new(0.1, -0.2, 0.3);
            player.motion.fall_distance = 2.5;
            // forward | jump | sneak | sprint
            player.sync.last_input_flags = 0x01 | 0x10 | 0x20 | 0x40;
            *player
                .inventory
                .equipment_mut(mc_bamboo_protocol::packet::play::EquipmentSlot::Head)
                .unwrap() = mc_bamboo_protocol::item::ItemStack::new(1, 1);
        }
        let view = entity_view(&region, Target::Player(id), 0).unwrap();
        // 创造飞行 + 滑翔任一都算 `is_flying`。
        // Creative flight alone makes `is_flying` true.
        assert!(view.is_flying);
        assert!(view.is_swimming);
        assert_eq!(
            view.movement,
            Some(Position::new(0.1, -0.2, 0.3)),
            "raw known movement, not scaled"
        );
        assert_eq!(view.fall_distance, Some(2.5));
        assert_eq!(
            view.equipment[EquipmentSlot::Head.index()]
                .as_ref()
                .map(|stack| stack.item),
            Some(1),
            "the head armor slot is filled"
        );
        let input = view.player.as_ref().unwrap().input.unwrap();
        assert!(input.forward && input.jump && input.sneak && input.sprint);
        assert!(!input.backward && !input.left && !input.right);
    }

    fn passes(region: &mut Region, id: crate::inbound::PlayerId, predicate: &str) -> bool {
        let tag = mc_bamboo_nbt::parse_snbt(predicate).expect("valid SNBT");
        let origin = region.players[&id].position();
        test(region, origin, Some(Target::Player(id)), &tag)
            .unwrap_or_else(|_| panic!("unsupported predicate {predicate}"))
    }

    #[test]
    fn player_stepping_on_movement_affected_by_and_in_water_read_the_world() {
        use mc_bamboo_data::blocks::{STONE, WATER};
        let (_, mut region, id) = crate::command::tests::world_with("Kitten", 2);
        let feet = BlockPos::containing(region.players[&id].position());
        let below = feet.offset(0, -1, 0);
        assert!(region.chunks.set_block(below, STONE));
        region.players.get_mut(&id).unwrap().on_ground = true;
        let stepping = r#"{type:"entity_properties",entity:"this",predicate:{stepping_on:{block:{blocks:"minecraft:stone"}}}}"#;
        let affected = r#"{type:"entity_properties",entity:"this",predicate:{movement_affected_by:{block:{blocks:"minecraft:stone"}}}}"#;
        let in_water =
            r#"{type:"entity_properties",entity:"this",predicate:{flags:{is_in_water:true}}}"#;
        assert!(passes(&mut region, id, stepping), "standing on stone");
        assert!(passes(&mut region, id, affected), "stone affects movement");
        assert!(!passes(&mut region, id, in_water), "dry");
        assert!(region.chunks.set_block(feet, WATER));
        assert!(passes(&mut region, id, in_water), "feet in water");
    }

    #[test]
    fn looking_at_is_cast_for_a_passenger_player_and_targets_are_followed() {
        let (_, mut region, id) = crate::command::tests::world_with("Kitten", 2);
        let cow = region
            .entities
            .spawn(mc_bamboo_blocks::entity::Entity::cow(Vec3::new(
                8.5,
                region.players[&id].position().y,
                8.5,
            )));
        // 玩家只出现在牛的 `targeted_entity` 里：嵌套的玩家也要有自己的射线结果。
        // The player only appears as the cow's target: the nested player gets its own ray.
        region.entities.with_mut(cow, |entity| {
            if let mc_bamboo_blocks::entity::EntityKind::Mob(mob) = &mut entity.kind {
                mob.target = Some(id.0);
            }
        });
        let tag = mc_bamboo_nbt::parse_snbt(
            r#"{type:"entity_properties",entity:"this",predicate:{targeted_entity:{"type_specific/player":{looking_at:{entity_type:"pig"}}}}}"#,
        )
        .expect("valid SNBT");
        let origin = region.players[&id].position();
        // 看不到猪：判假，而不是报「不支持」。
        // No pig in sight: false, not unsupported.
        assert!(matches!(
            test(&mut region, origin, Some(Target::World(cow)), &tag),
            Ok(false)
        ));
    }

    #[test]
    fn snbt_converts_with_the_three_conventions() {
        let tag = mc_bamboo_nbt::parse_snbt(
            "{type:\"entity_properties\",flag:true,count:3b,predicate:{nbt:{Health:10.0f}}}",
        )
        .expect("valid SNBT");
        let json = tag_to_json(&tag, None);
        assert_eq!(json["type"], "minecraft:entity_properties");
        assert_eq!(json["flag"], true);
        assert_eq!(json["count"], 3);
        assert_eq!(json["predicate"]["nbt"], "{Health:10.0f}");
    }
}
