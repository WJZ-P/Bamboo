//! 扔出的鸡蛋对拍：逐刻比蛋、孵出的小鸡、被打的牛和蛋的出站包；另比玩家扔蛋那一刻。
//!
//! Thrown egg comparison: each tick compares the egg, hatched chicks, the struck cow
//! and the egg's packets; a separate case compares a player's throw.

use std::collections::BTreeSet;

use mc_bamboo_blocks::entity::{
    FIRST_ENTITY_ID as FIRST_ID, JavaRandom, KindPublic,
    mob::MobType,
    thrown_egg::{EggShot, ThrowableKind},
};
use mc_bamboo_protocol::{frame::packet_body, item::ItemStack, packet::play::RemoveEntities};

use super::*;

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct EggCase {
    name: String,
    first_id: i32,
    blocks: Vec<[i32; 4]>,
    start: [f64; 3],
    dir: [f64; 3],
    item: i32,
    forced: i64,
    cow: bool,
    fire_ticks: i32,
    /// 蛋的玩家主人的实体号；没有主人时是 -1。有主人的场景里牛开着 AI。
    ///
    /// The entity id of the egg's player owner, -1 without one. With an owner the
    /// cow keeps its AI.
    #[serde(default = "no_owner")]
    owner: i32,
    /// 整段飞行里发出的游戏事件（`名字@x,y,z`）。
    ///
    /// Game events emitted over the whole flight (`name@x,y,z`).
    game_events: Vec<String>,
    frames: Vec<EggFrame>,
}

fn no_owner() -> i32 {
    -1
}

/// 和 `MobOracle.EGG_OWNER` 一样的主人位置。
///
/// The owner's position, as in `MobOracle.EGG_OWNER`.
const EGG_OWNER: Vec3 = Vec3::new(-6.5, 64.0, 0.5);

/// 和官方一侧一样，主人的 UUID 是 (1, 2)。
///
/// The owner's UUID is (1, 2), like on the official side.
const EGG_OWNER_UUID: u128 = (1 << 64) | 2;

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct EggFrame {
    eggs: Vec<EggState>,
    chicks: Vec<ChickState>,
    cow: Option<[i64; 8]>,
    /// 生命、`hurtTime`、随机源、`lastHurtByPlayer` 的实体号（没有是 -1）和它的记忆刻数。
    ///
    /// Health, `hurtTime`, random, the `lastHurtByPlayer` id (-1 if none) and its memory time.
    cow_state: Option<[i64; 5]>,
    packets: Vec<String>,
}

#[derive(Debug, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
struct EggState {
    id: i32,
    motion: [i64; 8],
    seed: i64,
    on_fire: bool,
}

#[derive(Debug, Deserialize, PartialEq)]
struct ChickState {
    id: i32,
    motion: [i64; 8],
    seed: i64,
    uuid: [i64; 2],
    age: i32,
    egg: i32,
    head: i32,
    variant: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct EggThrowCase {
    name: String,
    yaw: i32,
    pitch: i32,
    moving: bool,
    creative: bool,
    motion: [i64; 8],
    seed: i64,
    item: [i32; 2],
    left: i32,
    level_seed: i64,
    item_used: Vec<(i32, i32)>,
}

/// 发射器扔蛋那一刻：蛋的运动、随机源、蛋里的物品、剩下的物品数和世界随机源。
///
/// A dispensed egg right after the shot: its motion, random, carried item, the stack
/// left behind and the level random.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct EggDispenseCase {
    name: String,
    up: bool,
    motion: [i64; 8],
    seed: i64,
    item: [i32; 2],
    left: i32,
    level_seed: i64,
}

/// 发射器用猪刷怪蛋生成的实体：类型、精确位置、朝向、血量、名字、余量、
/// 世界随机源和整棵存档。
///
/// The entity spawned by a dispenser-fired pig spawn egg: type, exact position,
/// facing, health, name, remaining stack, level random and full save NBT.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct DispenserSpawnEggCase {
    name: String,
    entity_type: i32,
    x: u64,
    y: u64,
    z: u64,
    yaw: i64,
    health: i64,
    left: i32,
    level_seed: i64,
    /// `name` 是场景名，这里单独记生成实体身上的名字组件。
    name_component: String,
    nbt: String,
}

impl DispenserSpawnEggCase {
    fn parse(raw: &str) -> Result<mc_bamboo_nbt::Tag, String> {
        mc_bamboo_nbt::parse_snbt(raw)
            .map(|tag| small_mob::canonical_tag(&tag))
            .map_err(|error| format!("{error:?}"))
    }

    /// 用生产代码的 `dispatch` 重放一次发射器刷怪蛋，逐项比官方生成的猪。
    ///
    /// Replay one spawn-egg dispense through the production `dispatch` and
    /// compare every reported field with the official pig.
    pub(super) fn replay(&self, report: &mut Report, break_test: Option<&str>) {
        report.cases += 1;
        report.steps += 9;
        let mut level = EggCase::empty_level(FIRST_ID);
        let mut stack = ItemStack::new(mc_bamboo_data::items::PIG_SPAWN_EGG, 3);
        let Ok(name_tag) = Self::parse(&self.name_component) else {
            report.mismatch(format!("{}: official name does not parse", self.name));
            return;
        };
        let Some(name) = mc_bamboo_protocol::components::text::checked_component(&name_tag) else {
            report.mismatch(format!("{}: official name is not a component", self.name));
            return;
        };
        let mut patch = mc_bamboo_protocol::components::ComponentPatch::new();
        patch.put(
            mc_bamboo_data::registries::data_component_type::CUSTOM_NAME,
            mc_bamboo_protocol::components::PatchEntry::Set(
                mc_bamboo_protocol::components::ComponentValue::CustomName(name),
            ),
        );
        let (added, removed) = patch.to_opaque();
        stack.added = added;
        stack.removed = removed;
        let mut ticks = BlockTicks::default();
        ticks.set_time(1000);
        let left = {
            let mut world = World::new(&mut level, &mut ticks);
            mc_bamboo_blocks::dispense::execute_at(
                &mut world,
                BlockPos::new(0, 64, 0),
                mc_bamboo_core::Direction::East,
                stack,
            )
        };
        let pigs: Vec<_> = level
            .entities
            .iter()
            .filter(|entity| {
                entity
                    .kind
                    .mob()
                    .is_some_and(|mob| mob.mob_type == MobType::Pig)
            })
            .collect();
        if pigs.len() != 1 {
            report.mismatch(format!("{}: bamboo spawned {} pigs", self.name, pigs.len()));
            return;
        }
        let pig = &pigs[0];
        let mob = pig.kind.mob().expect("pig");
        let pig_type = if break_test == Some("dispenser_spawn_egg_type") {
            MobType::Cow.entity_type()
        } else {
            mob.mob_type.entity_type()
        };
        let expected = [
            (
                "entity type",
                self.entity_type.to_string(),
                pig_type.to_string(),
            ),
            (
                "x",
                self.x.to_string(),
                pig.position.x.to_bits().to_string(),
            ),
            (
                "y",
                self.y.to_string(),
                pig.position.y.to_bits().to_string(),
            ),
            (
                "z",
                self.z.to_string(),
                pig.position.z.to_bits().to_string(),
            ),
            (
                "yaw",
                self.yaw.to_string(),
                (pig.y_rot.to_bits() as i32 as i64).to_string(),
            ),
            (
                "health",
                self.health.to_string(),
                (mob.health.to_bits() as i32 as i64).to_string(),
            ),
            ("left", self.left.to_string(), left.count.to_string()),
            (
                "level seed",
                self.level_seed.to_string(),
                level.random.source().seed().to_string(),
            ),
        ];
        for (field, official, ours) in expected {
            if official != ours {
                report.mismatch(format!(
                    "{} {field}: official {official}, bamboo {ours}",
                    self.name
                ));
            }
        }
        let ours_name = mob
            .custom_name
            .as_ref()
            .map(small_mob::canonical_tag)
            .unwrap_or(mc_bamboo_nbt::Tag::String(String::new()));
        if name_tag != ours_name {
            report.mismatch(format!(
                "{} name: official {name_tag:?}, bamboo {ours_name:?}",
                self.name
            ));
        }
        let Ok(saved) = mc_bamboo_blocks::archive::write_entity(&pig.clone().split()) else {
            report.mismatch(format!("{}: bamboo save failed", self.name));
            return;
        };
        let official = match Self::parse(&self.nbt) {
            Ok(tag) => tag,
            Err(error) => {
                report.mismatch(format!(
                    "{}: official NBT does not parse: {error}",
                    self.name
                ));
                return;
            }
        };
        let ours = small_mob::canonical_tag(&saved);
        if official != ours {
            report.mismatch(format!(
                "{} save: official {}, bamboo {}",
                self.name,
                official.to_snbt(),
                ours.to_snbt()
            ));
        }
    }
}

/// 物品上的 `entity_data` 决定刷怪蛋生成什么：玩家点石头顶面或者发射器用一枚改过组件的
/// 刷怪蛋。官方没有生成实体时，实体那几项为空。
///
/// A spawn egg whose `entity_data` decides what spawns, used on a stone top or fired from
/// a dispenser. The entity fields are empty when vanilla spawned nothing.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct SpawnEggDataCase {
    name: String,
    result: String,
    spawned: usize,
    left: i32,
    level_seed: i64,
    events: Vec<String>,
    entity_type: Option<i32>,
    x: Option<u64>,
    y: Option<u64>,
    z: Option<u64>,
    yaw: Option<i64>,
    health: Option<i64>,
    nbt: Option<String>,
}

impl SpawnEggDataCase {
    /// 和官方一样改过组件的那一堆刷怪蛋。
    /// The egg stack with the same component edits as vanilla.
    fn stack(&self) -> ItemStack {
        use mc_bamboo_data::registries::{data_component_type as kinds, entity_type};
        use mc_bamboo_nbt::Tag;
        use mc_bamboo_protocol::components::{
            ComponentPatch, ComponentValue, PatchEntry, TypedEntityData,
        };
        let item = if self.name == "spawn_egg_use_named" {
            mc_bamboo_data::items::COW_SPAWN_EGG
        } else if self.name.starts_with("spawn_egg_water") {
            mc_bamboo_data::items::DOLPHIN_SPAWN_EGG
        } else {
            mc_bamboo_data::items::PIG_SPAWN_EGG
        };
        let mut patch = ComponentPatch::new();
        let data = match self.name.as_str() {
            "spawn_egg_use_stand" | "spawn_egg_dispense_stand" => Some(TypedEntityData {
                kind: entity_type::ARMOR_STAND,
                tag: vec![
                    ("Small".to_owned(), Tag::Byte(1)),
                    ("ShowArms".to_owned(), Tag::Byte(1)),
                ],
            }),
            "spawn_egg_use_boat" | "spawn_egg_water_boat" => Some(TypedEntityData {
                kind: entity_type::OAK_BOAT,
                tag: vec![("Invulnerable".to_owned(), Tag::Byte(1))],
            }),
            "spawn_egg_dispense_cart" => Some(TypedEntityData {
                kind: entity_type::MINECART,
                tag: Vec::new(),
            }),
            "spawn_egg_use_frame" => Some(TypedEntityData {
                kind: entity_type::ITEM_FRAME,
                tag: vec![("Invisible".to_owned(), Tag::Byte(1))],
            }),
            "spawn_egg_use_tnt" => Some(TypedEntityData {
                kind: entity_type::TNT,
                tag: vec![("fuse".to_owned(), Tag::Short(35))],
            }),
            "spawn_egg_use_pig" => Some(TypedEntityData {
                kind: entity_type::PIG,
                tag: vec![
                    ("Health".to_owned(), Tag::Float(4.0)),
                    ("NoAI".to_owned(), Tag::Byte(1)),
                ],
            }),
            _ => None,
        };
        if let Some(data) = data {
            patch.put(
                kinds::ENTITY_DATA,
                PatchEntry::Set(ComponentValue::EntityData(data)),
            );
        } else if self.name == "spawn_egg_use_removed" {
            patch.put(kinds::ENTITY_DATA, PatchEntry::Removed);
        }
        let custom = match self.name.as_str() {
            "spawn_egg_use_boat" => Some("River"),
            "spawn_egg_use_stand" => Some("Statue"),
            "spawn_egg_use_named" => Some("Bessie"),
            _ => None,
        };
        if let Some(custom) = custom {
            patch.put(
                kinds::CUSTOM_NAME,
                PatchEntry::Set(ComponentValue::CustomName(
                    mc_bamboo_protocol::text::Component::text(custom),
                )),
            );
        }
        let mut stack = ItemStack::new(item, 3);
        let (added, removed) = patch.to_opaque();
        stack.added = added;
        stack.removed = removed;
        stack
    }

    /// Java 的 `Double.toString`：整数值也带一位小数。
    /// Java's `Double.toString`: whole numbers keep one decimal.
    pub(super) fn java_double(value: f64) -> String {
        if value.fract() == 0.0 && value.abs() < 1.0e7 {
            format!("{value:.1}")
        } else {
            format!("{value}")
        }
    }

    /// 用生产代码重放一次，逐项比官方。
    /// Replay once through production code and compare every field with vanilla.
    pub(super) fn replay(&self, report: &mut Report, break_test: Option<&str>) {
        use mc_bamboo_blocks::{Actor, BlockHit, InteractionResult};
        report.cases += 1;
        report.steps += 1;
        let mut level = EggCase::empty_level(FIRST_ID);
        level.game_event_listeners.observed = Some(Vec::new());
        let stack = self.stack();
        let mut ticks = BlockTicks::default();
        ticks.set_time(1000);
        let (result, left) = if self.name.starts_with("spawn_egg_water") {
            let stone_top = self.name == "spawn_egg_water_stone";
            for y in 60..=64 {
                let state = if stone_top && y == 64 {
                    BlockState(mc_bamboo_data::blocks::STONE)
                } else {
                    BlockState(mc_bamboo_data::blocks::WATER).default_state()
                };
                level.blocks.insert(BlockPos::new(0, y, 0), state);
            }
            let actor = Actor {
                uid: 0,
                uuid: [0; 16],
                position: Vec3::new(0.5, 65.0, 0.5),
                yaw: 0.0,
                head_yaw: 0.0,
                pitch: 90.0,
                secondary_use: false,
                main_hand: stack.item,
                off_hand: mc_bamboo_data::items::AIR,
                eye_height: 1.62,
                block_interaction_range: 5.0,
                may_build: true,
                prevents_block_drops: false,
                can_use_game_master_blocks: false,
                text_filtering: false,
                respawn: None,
            };
            let outcome = mc_bamboo_blocks::use_item_with_stack(
                &mut level,
                &mut ticks,
                &actor,
                mc_bamboo_core::Hand::Main,
                &stack,
            );
            let result = match outcome.result {
                InteractionResult::Success
                | InteractionResult::SuccessServer
                | InteractionResult::Consume => "Success",
                InteractionResult::Fail => "Fail",
                _ => "Pass",
            };
            let shrunk = matches!(
                outcome.item_exchange,
                Some(mc_bamboo_blocks::ItemExchange::Shrink)
            );
            (result.to_owned(), stack.count - i32::from(shrunk))
        } else if self.name.starts_with("spawn_egg_dispense") {
            let mut world = World::new(&mut level, &mut ticks);
            let left = mc_bamboo_blocks::dispense::execute_at(
                &mut world,
                BlockPos::new(0, 64, 0),
                mc_bamboo_core::Direction::East,
                stack,
            );
            ("dispense".to_owned(), left.count)
        } else {
            let stone = BlockPos::new(0, 63, 0);
            level
                .blocks
                .insert(stone, BlockState(mc_bamboo_data::blocks::STONE));
            let actor = Actor {
                uid: 0,
                uuid: [0; 16],
                position: Vec3::new(0.5, 70.0, 0.5),
                yaw: 0.0,
                head_yaw: 0.0,
                pitch: 0.0,
                secondary_use: false,
                main_hand: stack.item,
                off_hand: mc_bamboo_data::items::AIR,
                eye_height: 1.62,
                block_interaction_range: 5.0,
                may_build: true,
                prevents_block_drops: false,
                can_use_game_master_blocks: false,
                text_filtering: false,
                respawn: None,
            };
            let hit = BlockHit {
                pos: stone,
                face: mc_bamboo_core::Direction::Up,
                location: Vec3::new(0.5, 64.0, 0.5),
                inside: false,
            };
            let outcome = mc_bamboo_blocks::use_item_on_checked_with_stack(
                &mut level,
                &mut ticks,
                &actor,
                mc_bamboo_core::Hand::Main,
                &hit,
                Some(&stack),
                |_| true,
            );
            let result = match outcome.result {
                InteractionResult::Success
                | InteractionResult::SuccessServer
                | InteractionResult::Consume => "Success",
                InteractionResult::Fail => "Fail",
                _ => "Pass",
            };
            let shrunk = matches!(
                outcome.item_exchange,
                Some(mc_bamboo_blocks::ItemExchange::Shrink)
            );
            (result.to_owned(), stack.count - i32::from(shrunk))
        };
        let events: Vec<String> = level
            .game_event_listeners
            .observed
            .take()
            .unwrap_or_default()
            .into_iter()
            .map(|(event, at, _)| {
                format!(
                    "{}@{},{},{}",
                    event.full_name(),
                    Self::java_double(at.x),
                    Self::java_double(at.y),
                    Self::java_double(at.z)
                )
            })
            .collect();
        let entities: Vec<_> = level.entities.iter().collect();
        let mut fields = vec![
            ("result", self.result.clone(), result),
            (
                "spawned",
                self.spawned.to_string(),
                entities.len().to_string(),
            ),
            ("left", self.left.to_string(), left.to_string()),
            (
                "level seed",
                self.level_seed.to_string(),
                level.random.source().seed().to_string(),
            ),
            ("events", self.events.join(" "), events.join(" ")),
        ];
        if let (Some(entity), Some(official_type)) = (entities.first(), self.entity_type) {
            let mob = entity.kind.mob();
            let ours_type = if break_test == Some("spawn_egg_data_type") {
                MobType::Pig.entity_type()
            } else {
                entity.kind.entity_type()
            };
            let bits = |value: Option<u64>| value.map_or(String::new(), |v| v.to_string());
            let ints = |value: Option<i64>| value.map_or(String::new(), |v| v.to_string());
            fields.extend([
                (
                    "entity type",
                    official_type.to_string(),
                    ours_type.to_string(),
                ),
                ("x", bits(self.x), entity.position.x.to_bits().to_string()),
                ("y", bits(self.y), entity.position.y.to_bits().to_string()),
                ("z", bits(self.z), entity.position.z.to_bits().to_string()),
                (
                    "yaw",
                    ints(self.yaw),
                    (entity.y_rot.to_bits() as i32 as i64).to_string(),
                ),
                (
                    "health",
                    ints(self.health),
                    mob.map_or(0, |mob| mob.health.to_bits() as i32 as i64)
                        .to_string(),
                ),
            ]);
            let saved = mc_bamboo_blocks::archive::write_entity(&entity.clone().split())
                .map(|tag| small_mob::canonical_tag(&tag).to_snbt())
                .unwrap_or_default();
            let official = self
                .nbt
                .as_deref()
                .and_then(|raw| mc_bamboo_nbt::parse_snbt(raw).ok())
                .map(|tag| small_mob::canonical_tag(&tag).to_snbt())
                .unwrap_or_default();
            fields.push(("save", official, saved));
        }
        for (field, official, ours) in fields {
            if official != ours {
                report.mismatch(format!(
                    "{} {field}: official {official}, bamboo {ours}",
                    self.name
                ));
            }
        }
    }
}

/// 刷怪蛋对着鱿鱼 / 发光鱿鱼：走 `World::interact_mob`（官方 `Mob.interact`），比结果、
/// 剩下几枚、生成数、父母是否还拴着、游戏事件、世界随机源和幼崽。
///
/// A spawn egg on a squid or glow squid through `World::interact_mob` (vanilla
/// `Mob.interact`): compares the result, eggs left, spawn count, whether the parent is
/// still leashed, game events, the level random and the baby.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct SquidEggCase {
    name: String,
    result: String,
    spawned: usize,
    left: i32,
    leashed: bool,
    level_seed: i64,
    events: Vec<String>,
    entity_type: Option<i32>,
    x: Option<u64>,
    y: Option<u64>,
    z: Option<u64>,
    yaw: Option<i64>,
    age: Option<i32>,
    nbt: Option<String>,
}

impl SquidEggCase {
    /// 和官方一样的那一堆刷怪蛋。
    /// The egg stack vanilla used.
    fn stack(&self, glow: bool) -> ItemStack {
        use mc_bamboo_data::{items, registries::data_component_type as kinds};
        use mc_bamboo_protocol::components::{ComponentPatch, ComponentValue, PatchEntry};
        let item = match self.name.as_str() {
            "squid_egg_other" => items::COW_SPAWN_EGG,
            "squid_egg_glow" => items::GLOW_SQUID_SPAWN_EGG,
            _ if glow => items::GLOW_SQUID_SPAWN_EGG,
            _ => items::SQUID_SPAWN_EGG,
        };
        let mut stack = ItemStack::new(item, 3);
        if self.name == "squid_egg_named" {
            let mut patch = ComponentPatch::new();
            patch.put(
                kinds::CUSTOM_NAME,
                PatchEntry::Set(ComponentValue::CustomName(
                    mc_bamboo_protocol::text::Component::text("Inky"),
                )),
            );
            patch.put(
                kinds::CUSTOM_DATA,
                PatchEntry::Set(ComponentValue::CustomData(vec![(
                    "mark".to_owned(),
                    mc_bamboo_nbt::Tag::Byte(1),
                )])),
            );
            let (added, removed) = patch.to_opaque();
            stack.added = added;
            stack.removed = removed;
        }
        stack
    }

    /// 用生产代码重放一次，逐项比官方。
    /// Replay once through production code and compare every field with vanilla.
    pub(super) fn replay(&self, report: &mut Report) {
        use mc_bamboo_blocks::entity::{Entity, mob::leash};
        report.cases += 1;
        report.steps += 1;
        let glow = self.name.starts_with("glow_squid_egg");
        let kind = if glow {
            MobType::GlowSquid
        } else {
            MobType::Squid
        };
        let mut level = EggCase::empty_level(FIRST_ID);
        level.game_event_listeners.observed = Some(Vec::new());
        let stack = self.stack(glow);
        let mut ticks = BlockTicks::default();
        let player_uid = FIRST_ID + 100;
        let player_uuid = [7; 16];
        let (outcome, leashed) = {
            let mut world = World::new(&mut level, &mut ticks);
            let mut parent =
                world.prepare_entity(Entity::by_mob_type(kind, Vec3::new(0.5, 62.0, 0.5)));
            if self.name == "squid_egg_leashed" {
                parent.with_leashable(|_, mob| {
                    leash::set_leashed_to(mob, player_uid, leash::LeashDelayed::Entity(player_uuid))
                });
            }
            let parent = world.add_prepared_entity(parent);
            let request = mc_bamboo_blocks::entity::mob::interact::MobInteractRequest {
                player_uid,
                player_uuid,
                hand: mc_bamboo_core::Hand::Main,
                held: stack.clone(),
                other_item: mc_bamboo_data::items::AIR,
                creative: self.name == "squid_egg_creative",
                position: Vec3::new(2.5, 62.0, 0.5),
                player_height: 1.8,
                sneaking: false,
                difficulty: 2,
                hit_pos: Some(Vec3::new(0.5, 62.0, 0.5)),
                spectator: false,
            };
            let outcome = world.interact_mob(parent, &request);
            let leashed = world
                .entity(parent)
                .and_then(|mut entity| entity.with_leashable(|_, mob| leash::is_leashed(mob)))
                .unwrap_or(false);
            (outcome, leashed)
        };
        let result = if outcome.result.consumes_action() {
            "Success"
        } else {
            "Pass"
        };
        let left = stack.count - i32::from(outcome.shrink_held);
        let events: Vec<String> = level
            .game_event_listeners
            .observed
            .take()
            .unwrap_or_default()
            .into_iter()
            .map(|(event, at, _)| {
                format!(
                    "{}@{},{},{}",
                    event.full_name(),
                    SpawnEggDataCase::java_double(at.x),
                    SpawnEggDataCase::java_double(at.y),
                    SpawnEggDataCase::java_double(at.z)
                )
            })
            .collect();
        let babies: Vec<_> = level
            .entities
            .iter()
            .filter(|entity| entity.id != FIRST_ID)
            .collect();
        let mut fields = vec![
            ("result", self.result.clone(), result.to_owned()),
            (
                "spawned",
                self.spawned.to_string(),
                babies.len().to_string(),
            ),
            ("left", self.left.to_string(), left.to_string()),
            ("leashed", self.leashed.to_string(), leashed.to_string()),
            (
                "level seed",
                self.level_seed.to_string(),
                level.random.source().seed().to_string(),
            ),
            ("events", self.events.join(" "), events.join(" ")),
        ];
        if let (Some(baby), Some(official_type)) = (babies.first(), self.entity_type) {
            let mob = baby.kind.mob();
            let bits = |value: Option<u64>| value.map_or(String::new(), |v| v.to_string());
            fields.extend([
                (
                    "entity type",
                    official_type.to_string(),
                    mob.map_or(-1, |mob| mob.mob_type.entity_type()).to_string(),
                ),
                ("x", bits(self.x), baby.position.x.to_bits().to_string()),
                ("y", bits(self.y), baby.position.y.to_bits().to_string()),
                ("z", bits(self.z), baby.position.z.to_bits().to_string()),
                (
                    "yaw",
                    self.yaw.map_or(String::new(), |v| v.to_string()),
                    (baby.y_rot.to_bits() as i32 as i64).to_string(),
                ),
                (
                    "age",
                    self.age.map_or(String::new(), |v| v.to_string()),
                    mob.map_or(0, |mob| mob.age).to_string(),
                ),
            ]);
            let saved = mc_bamboo_blocks::archive::write_entity(&baby.clone().split())
                .map(|tag| small_mob::canonical_tag(&tag).to_snbt())
                .unwrap_or_default();
            let official = self
                .nbt
                .as_deref()
                .and_then(|raw| mc_bamboo_nbt::parse_snbt(raw).ok())
                .map(|tag| small_mob::canonical_tag(&tag).to_snbt())
                .unwrap_or_default();
            fields.push(("save", official, saved));
        }
        for (field, official, ours) in fields {
            if official != ours {
                report.mismatch(format!(
                    "{} {field}: official {official}, bamboo {ours}",
                    self.name
                ));
            }
        }
    }
}

impl EggCase {
    fn level(&self) -> MobLevel {
        let mut level = Self::empty_level(self.first_id);
        level.blocks = self
            .blocks
            .iter()
            .map(|&[x, y, z, state]| (BlockPos::new(x, y, z), BlockState(state as u32)))
            .collect();
        if self.owner >= 0 {
            level.players.push(PlayerView {
                main_arm_right: true,
                fall_flying: false,
                shoulder_left: None,
                shoulder_right: None,
                uuid: Some(EGG_OWNER_UUID.to_be_bytes()),
                uid: self.owner,
                position: EGG_OWNER,
                delta: Vec3::default(),
                width: 0.6,
                height: 1.8,
                eye_height: 1.62,
                health: 20.0,
                look_direction: Vec3::default(),
                gaze_disguise: false,
                piglin_safe_armor: false,
                yaw: 0.0,
                pitch: 0.0,
                alive: true,
                spectator: false,
                game_mode: 0,
                mining_fatigue: None,
                creative: false,
                flying: false,
                explosion_knockback_resistance: 0.0,
                sneaking: false,
                // 投掷者站着扔蛋，没有疾跑；犰狳才读这个标志。
                // The thrower stands still, not sprinting; only armadillos read this flag.
                sprinting: false,
                swimming: false,
                invisible: false,
                armor_cover: 0.0,
                main_hand: 0,
                off_hand: 0,
                team: None,
                combat: Default::default(),
                effects: Default::default(),
            });
        }
        level.shoulder = Default::default();
        level
    }

    /// 没有方块、世界随机源种子为 1 的普通难度假世界。
    ///
    /// A blockless normal-difficulty fake level whose level random is seeded with 1.
    pub(super) fn empty_level(first_id: i32) -> MobLevel {
        MobLevel {
            raid: None,
            blocks: HashMap::new(),
            random: LevelRandom::new(1),
            loot_sequences: mc_bamboo_loot::RandomSequences::new(0),
            looting: Vec::new(),
            rules: mc_bamboo_blocks::BlockGameRules::vanilla(),
            facts: ZombieFacts {
                difficulty: 2,
                ..ZombieFacts::default()
            },
            redstone: mc_bamboo_blocks::RedstoneMemory::default(),
            block_entities: BlockEntities::default(),
            block_events: BlockEvents::default(),
            game_event_listeners: Default::default(),
            warden_warnings: Default::default(),
            darkness_ticks: 0,
            poi: mc_bamboo_world::poi::PoiStore::new(),
            entities: Entities::with_next_id(first_id),
            players: Vec::new(),
            game: None,
            inhabited: Default::default(),
            mob_teams: Default::default(),
            ignore_bed_monsters: false,
            short_hunger: false,
            wrong_was_hurt: false,
            containers: Default::default(),
            container_open_counts: Default::default(),
            explosion_break: 0,
            shoulder: Default::default(),
            natural_spawn: None,
            biome: None,
        }
    }

    /// 和官方一侧同样的顺序：先蛋（种子、UUID、散布），再按需换种子，再牛。
    ///
    /// Same order as the official side: the egg (seed, UUID, spread), the forced
    /// seed if any, then the cow.
    fn spawn(&self, world: &mut World<'_>) -> i32 {
        let [x, y, z] = self.start;
        let [dx, dy, dz] = self.dir;
        let shot = EggShot {
            position: Vec3::new(x, y, z),
            direction: Vec3::new(dx, dy, dz),
            power: 1.5,
            uncertainty: 1.0,
            source_movement: None,
            owner: (self.owner >= 0).then_some(self.owner),
            owner_uuid: (self.owner >= 0).then_some(EGG_OWNER_UUID.to_be_bytes()),
            item: ItemStack::new(self.item, 16),
            projectile: ThrowableKind::Egg,
        };
        let mut egg = world.prepare_entity(Entity::thrown_egg(&shot));
        egg.shoot_egg(&shot);
        egg.remaining_fire_ticks = self.fire_ticks;
        if self.name != "egg_floor" {
            egg.random = JavaRandom::new(self.forced);
        }
        let id = world.add_prepared_entity(egg);
        if self.cow {
            let mut cow = Entity::by_mob_type(MobType::Cow, Vec3::new(4.5, 64.0, 0.5));
            let no_ai = self.owner < 0;
            cow.with_mob(|_, mob| mob.no_ai = no_ai);
            world.spawn_entity(cow);
        }
        id
    }
}

impl Report {
    pub(super) fn replay_egg(&mut self, case: &EggCase) {
        self.cases += 1;
        let mut level = case.level();
        level.game_event_listeners.observed = Some(Vec::new());
        let mut ticks = BlockTicks::default();
        ticks.set_time(1000);
        let egg_id = case.spawn(&mut World::new(&mut level, &mut ticks));
        let cow_id = case.cow.then_some(egg_id + 1);
        let mut tracking = EntityTracking::default();
        let mut previous = BTreeSet::new();
        let mut chick_ids = Vec::new();
        for (tick, expected) in case.frames.iter().enumerate() {
            if tick != 0 {
                ticks.set_time(1000 + tick as i64);
                World::new(&mut level, &mut ticks).tick_entities();
            }
            let events: Vec<_> = level
                .entities
                .take_mob_events()
                .into_iter()
                .filter(|(uid, _)| *uid == egg_id)
                .collect();
            let mut packets = event_packets(&events, || 0);
            let active: BTreeSet<_> = level
                .entities
                .ids()
                .into_iter()
                .filter(|&id| {
                    level
                        .entities
                        .public_at(id)
                        .is_some_and(|public| matches!(public.kind, KindPublic::Egg(_)))
                })
                .collect();
            for &uid in previous.difference(&active) {
                packets.push(packet_body(&RemoveEntities { entity_ids: &[uid] }));
            }
            for public in level.entities.take_spawn_snapshots() {
                match public.kind {
                    KindPublic::Egg(_) => {
                        let snapshot = Snapshot::of(&public);
                        packets.extend(
                            tracking
                                .tracked_for_oracle(&snapshot)
                                .pairing_packets(&snapshot),
                        );
                    }
                    KindPublic::Mob(ref mob) if mob.mob_type == MobType::Chicken => {
                        chick_ids.push(public.uid);
                    }
                    _ => {}
                }
            }
            if tick != 0 {
                for &uid in &active {
                    let snapshot = Snapshot::of(level.entities.public_at(uid).unwrap());
                    packets.extend(tracking.tracked_for_oracle(&snapshot).step(
                        &snapshot,
                        snapshot.needs_sync,
                        snapshot.sync_velocity,
                    ));
                }
            }
            let label = format!("{} tick {tick}", case.name);
            let eggs: Vec<_> = active
                .iter()
                .map(|&id| {
                    let entity = level.entities.get(id).unwrap();
                    let EntityKind::Egg(egg) = &entity.kind else {
                        unreachable!()
                    };
                    EggState {
                        id,
                        motion: projectile_motion(&entity, egg.x_rot),
                        seed: entity.random.state(),
                        on_fire: entity.remaining_fire_ticks > 0,
                    }
                })
                .collect();
            if eggs != expected.eggs {
                self.mismatch(format!(
                    "{label} eggs: official {:?}, bamboo {eggs:?}",
                    expected.eggs
                ));
            }
            let chicks: Vec<_> = chick_ids
                .iter()
                .map(|&id| chick_state(&level.entities.get(id).unwrap(), id))
                .collect();
            if chicks != expected.chicks {
                self.mismatch(format!(
                    "{label} chicks: official {:?}, bamboo {chicks:?}",
                    expected.chicks
                ));
            }
            if let (Some(theirs), Some(id)) = (expected.cow, cow_id) {
                let cow = level.entities.get(id).unwrap();
                let mob = cow.kind.mob().unwrap();
                let ours = projectile_motion(&cow, mob.x_rot);
                if ours != theirs {
                    self.mismatch(format!(
                        "{label} cow motion: official {theirs:?}, bamboo {ours:?}"
                    ));
                }
                let state = [
                    i64::from(mob.health.to_bits() as i32),
                    i64::from(mob.hurt_time),
                    cow.random.state(),
                    i64::from(mob.last_hurt_by_player.unwrap_or(-1)),
                    i64::from(mob.last_hurt_by_player_memory_time),
                ];
                if Some(state) != expected.cow_state {
                    self.mismatch(format!(
                        "{label} cow health/hurtTime/seed/hurtByPlayer/memory: official {:?}, bamboo {state:?}",
                        expected.cow_state
                    ));
                }
            }
            compare_packet_list(
                &mut self.mismatches,
                &self.show,
                &case.name,
                tick,
                &packets,
                &expected.packets,
            );
            previous = active;
            self.steps += 1;
        }
        let events: Vec<String> = level
            .game_event_listeners
            .observed
            .take()
            .unwrap_or_default()
            .into_iter()
            .map(|(event, at, _)| {
                format!(
                    "{}@{},{},{}",
                    event.full_name(),
                    SpawnEggDataCase::java_double(at.x),
                    SpawnEggDataCase::java_double(at.y),
                    SpawnEggDataCase::java_double(at.z)
                )
            })
            .collect();
        if events != case.game_events {
            self.mismatch(format!(
                "{} game events: official {:?}, bamboo {events:?}",
                case.name, case.game_events
            ));
        }
        println!(
            "{}: {} ticks, {} chicks",
            case.name,
            case.frames.len(),
            chick_ids.len()
        );
    }

    pub(super) fn replay_egg_throw(&mut self, case: &EggThrowCase) {
        self.cases += 1;
        let movement = case.moving.then(|| Vec3::new(0.125, -0.25, 0.0625));
        let Some(ours) = mc_bamboo_game::player_egg::replay_throw(
            f32::from_bits(case.yaw as u32),
            f32::from_bits(case.pitch as u32),
            movement,
            case.creative,
        ) else {
            self.mismatch(format!("{}: bamboo threw no egg", case.name));
            return;
        };
        let theirs = mc_bamboo_game::player_egg::ReplayEggThrow {
            motion: case.motion,
            seed: case.seed,
            item: case.item,
            left: case.left,
            level_seed: case.level_seed,
            item_used: case.item_used.clone(),
            cooldown: false,
        };
        if ours != theirs {
            self.mismatch(format!(
                "{}: official {theirs:?}, bamboo {ours:?}",
                case.name
            ));
        }
        self.steps += 1;
        println!("{}: egg thrown, {} left", case.name, ours.left);
    }

    pub(super) fn replay_egg_dispense(&mut self, case: &EggDispenseCase) {
        self.cases += 1;
        self.steps += 1;
        let mut level = EggCase::empty_level(FIRST_ID);
        let mut ticks = BlockTicks::default();
        ticks.set_time(1000);
        let facing = if case.up {
            mc_bamboo_core::Direction::Up
        } else {
            mc_bamboo_core::Direction::East
        };
        let left = mc_bamboo_blocks::dispense::dispense_arrow_at(
            &mut World::new(&mut level, &mut ticks),
            BlockPos::new(0, 64, 0),
            facing,
            ItemStack::new(mc_bamboo_data::items::BLUE_EGG, 3),
        );
        let eggs: Vec<_> = level
            .entities
            .iter()
            .filter_map(|entity| match &entity.kind {
                EntityKind::Egg(egg) => Some((
                    projectile_motion(&entity, egg.x_rot),
                    entity.random.state(),
                    [egg.item.item, egg.item.count],
                )),
                _ => None,
            })
            .collect();
        let ours = (eggs, left.count, level.random.source().seed());
        let theirs = (
            vec![(case.motion, case.seed, case.item)],
            case.left,
            case.level_seed,
        );
        if ours != theirs {
            self.mismatch(format!(
                "{}: official {theirs:?}, bamboo {ours:?}",
                case.name
            ));
        }
        println!("{}: egg dispensed, {} left", case.name, left.count);
    }
}

fn chick_state(entity: &Entity, id: i32) -> ChickState {
    let mob = entity.kind.mob().unwrap();
    let uuid = u128::from_be_bytes(entity.uuid);
    ChickState {
        id,
        motion: projectile_motion(entity, mob.x_rot),
        seed: entity.random.state(),
        uuid: [(uuid >> 64) as i64, uuid as i64],
        age: mob.age,
        egg: mob.egg_time,
        head: mob.y_head_rot.to_bits() as i32,
        variant: mc_bamboo_blocks::entity::mob::farm_variant::coat_name(mob.mob_type, mob.variant)
            .into_owned(),
    }
}

pub(super) fn projectile_motion(entity: &Entity, pitch: f32) -> [i64; 8] {
    let (p, v) = (entity.position, entity.delta);
    [
        p.x.to_bits() as i64,
        p.y.to_bits() as i64,
        p.z.to_bits() as i64,
        v.x.to_bits() as i64,
        v.y.to_bits() as i64,
        v.z.to_bits() as i64,
        i64::from(entity.y_rot.to_bits() as i32),
        i64::from(pitch.to_bits() as i32),
    ]
}

/// 蛙卵计划刻，含失去支撑的对照。 / Frogspawn ticks, including loss of support.
#[derive(Debug, Deserialize)]
pub(super) struct FrogspawnCase {
    name: String,
    seed: i64,
    supported: bool,
    after: i64,
    sounds: Vec<i32>,
    rows: Vec<[i64; 4]>,
}

impl FrogspawnCase {
    pub(super) fn replay(&self, report: &mut Report) {
        use mc_bamboo_data::blocks;
        report.cases += 1;
        report.steps += 1;
        let mut level = EggCase::empty_level(FIRST_ID);
        let pos = BlockPos::new(-3, 64, 5);
        let spawn = BlockState(blocks::FROGSPAWN);
        level.blocks.insert(pos, spawn);
        let supported = self.supported && report.break_test.as_deref() != Some("frogspawn");
        level.blocks.insert(
            pos.below(),
            BlockState(if supported {
                blocks::WATER
            } else {
                blocks::STONE
            }),
        );
        level.random = LevelRandom::new(self.seed);
        let mut ticks = BlockTicks::new();
        let mut world = World::new(&mut level, &mut ticks);
        spawn.tick(&mut world, pos);
        let sounds: Vec<_> = world
            .into_effects()
            .into_iter()
            .filter_map(|effect| match effect {
                mc_bamboo_blocks::Effect::Sound { sound, .. } => Some(sound),
                _ => None,
            })
            .collect();
        let mut rows = Vec::new();
        for entity in level.entities.iter() {
            if !entity
                .kind
                .mob()
                .is_some_and(|mob| mob.mob_type == MobType::Tadpole && mob.persistence_required)
            {
                report.mismatch(format!(
                    "frogspawn: {} expected a persistent tadpole",
                    self.name
                ));
            }
            rows.push([
                entity.position.x.to_bits() as i64,
                entity.position.y.to_bits() as i64,
                entity.position.z.to_bits() as i64,
                i64::from(entity.y_rot.to_bits() as i32),
            ]);
        }
        let after = level.random.source().seed();
        let state = level.block_state(pos);
        if !state.is_air() || after != self.after || sounds != self.sounds || rows != self.rows {
            report.mismatch(format!(
                "frogspawn: official {self:?}, bamboo {state:?} {after} {sounds:?} {rows:?}"
            ));
        }
    }
}
