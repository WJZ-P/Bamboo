//! 玩家侧游戏事件对拍的 Bamboo 一侧：一个完整的 [`World`](crate::World)，玩家的动作当成
//! 客户端包（[`PlayRequest`]）从他自己的入站队列发进来，和连接层一样；每刻走整条
//! [`World::tick_unpaced`](crate::World::tick_unpaced)，再读这一刻世界里发出的游戏事件。
//!
//! 场景（方块、玩家、实体、动作）由官方一侧的 `MobOracle.PlayerEvents` 写出来，这里照着摆。
//! 直接伤害、生物攻击和移动等世界动作走各自的正式入口。
//!
//! The Bamboo side of the player game event oracle: a whole [`World`](crate::World) where
//! player actions arrive as client packets ([`PlayRequest`]) on the player's own inbound
//! queue, like the connection layer sends them; every tick runs the full
//! [`World::tick_unpaced`](crate::World::tick_unpaced), then the game events of that tick are
//! read. The scene (blocks, players, entities, actions) is written by `MobOracle.PlayerEvents`
//! on the official side. World actions such as hits, mob attacks and teleports are
//! not client packets; those call the game layer's production entries.

use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex, atomic::AtomicUsize},
};

use mc_bamboo_blocks::{
    entity::{
        Entity, EntityUid,
        minecart::MinecartKind,
        mob::{DamageKind, DamageSource, MobType},
    },
    game_event::GameEvent,
};
use mc_bamboo_core::{BlockPos, Direction, Hand, Vec3};
use mc_bamboo_data::packets::play::{clientbound, serverbound};
use mc_bamboo_protocol::{
    components::{ComponentPatch, ComponentValue, PatchEntry, cursor::Cursor},
    item::ItemStack,
    packet::play::{
        ClientCommandKind, ClientInformation, EquipmentSlot, GameMode, PlayRequest,
        PlayerActionKind, PlayerCommandKind,
    },
};
use serde_json::Value;

use crate::{
    inbound::{InFlight, Inbound, PlayerId, PlayerSender},
    player::Player,
    world_state::Difficulty,
};

/// 一个游戏事件：事件、位置、来源标签（`p0`、`e0`、`-`、`?`）和受影响的方块状态（没有是 -1）。
///
/// One game event: the event, its position, the source label (`p0`, `e0`, `-`, `?`) and the
/// affected block state (-1 when absent).
#[derive(Debug, Clone, PartialEq)]
pub struct PlayerEvent {
    pub event: GameEvent,
    pub at: Vec3,
    pub source: String,
    pub state: i64,
}

/// 一刻的结果：游戏事件，以及场景要逐刻比时每名玩家的着火刻数、被盯的方块状态和熄火 / 岩浆
/// 烧伤声。
///
/// One tick's outcome: the game events and, when the scene asks for per-tick checks, each
/// player's remaining fire ticks, the watched block states and the extinguish / lava burn
/// sounds.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct PlayerEventTick {
    /// 挖掘速度、氧气及七项装备属性的原始位。
    /// Mining speed, air and the raw bits of seven equipment attributes.
    pub gear: Option<[i64; 9]>,
    /// 使用状态、手中物品、头盔、饥饿、冷却和两种效果。
    /// Use state, held stack, helmet, hunger, cooldown and two effects.
    pub item_step: Option<[i32; 10]>,
    /// 乘客标记、钻石、总经验、钻石矿石和工具损伤。
    /// Passenger flag, diamonds, total experience, diamond ore and tool damage.
    pub pickup: Option<[i32; 5]>,
    /// 袭击之兆剩余刻、记录的 X、袭击数、中心和等级。
    /// Raid omen ticks, stored X, raid count, center and level.
    pub raid: Option<[i32; 7]>,
    /// 主手物品、数量、损伤及场中实体类型和掉落堆。
    /// Main hand, count, damage and the scene's entity types and dropped stacks.
    pub block_use: Vec<i32>,
    /// 拉弓刻、装填量、弹药、损伤，随后每支箭的属性、坐标和速度。
    /// Draw ticks, load, ammo and wear followed by each arrow's flags, position and velocity.
    pub shot: Vec<i64>,
    pub events: Vec<PlayerEvent>,
    /// 场景有 `tracePositions` 时每名玩家 `[x, y, z 的原始位, 维度]`，随后每个场景实体
    /// `[x, y, z 的原始位, 0]`（移除了的全 0），否则为空。维度 0 主世界、1 下界、2 末地。
    ///
    /// With `tracePositions`, every player's `[x, y, z bits, dimension]` followed by every
    /// scene entity's `[x, y, z bits, 0]` (all zero once removed), empty otherwise. Dimension
    /// 0 is the overworld, 1 the nether, 2 the end.
    pub trace: Vec<[i64; 4]>,
    /// 场景有 `watch` 时每名玩家的 `remainingFireTicks`，否则为空。
    /// Each player's `remainingFireTicks` when the scene has `watch`, empty otherwise.
    pub fires: Vec<i32>,
    /// 场景有 `watch` 时每名玩家的 `ticksFrozen`，否则为空。
    /// Each player's `ticksFrozen` when the scene has `watch`, empty otherwise.
    pub frozens: Vec<i32>,
    /// `freezeTrace` 场景的逐刻血量。 / Health per tick in a `freezeTrace` scene.
    pub healths: Vec<f32>,
    /// 每名玩家的血量位、受伤时间、伤害冷却、速度三轴原始位、上次伤害位、格挡、盾牌冷却、减伤后的伤害位。
    /// Each player's health bits, hurt time, damage cooldown, velocity bits, last hit bits, blocking, shield cooldown and damage bits after mitigation.
    /// 后七项为五种伤害统计、骑乘标记和传送门冷却。
    /// Five damage statistics followed by passenger status and portal cooldown.
    pub melee_states: Vec<[i64; 17]>,
    /// 生物血量、受击量、实际伤害、计时、缓慢、速度。 / Mob health, incoming and applied damage, timers, slowness and motion.
    pub mob_hits: Vec<[i64; 11]>,
    /// 物品编号和数量（经验球用 -1 和经验值），再接位置和速度的原始位。
    /// Item id and count (-1 and value for an orb), then raw position and velocity bits.
    pub mob_drops: Vec<[i64; 8]>,
    /// 玩家速度包，每包为收件人下标、目标下标和速度编码。
    /// Each motion packet as recipient index, target index and encoded velocity.
    pub motion_packets: Vec<Vec<u8>>,
    /// 玩家收到的伤害、受击动画、效果、进入战斗和爆炸包。
    /// Damage, hurt animation, effect, combat entry and explosion packets to players.
    pub hit_packets: Vec<Vec<i32>>,
    /// 饥饿、缓慢、凋零的剩余时间和等级。 / Remaining duration and amplifier of hunger, slowness and wither.
    pub hit_effects: Vec<[i32; 6]>,
    /// 每位玩家的全部战斗记录伤害位，含同刻多段伤害。
    /// Raw combat entry amounts per player, including multiple hits in one tick.
    pub hit_damage: Vec<Vec<u32>>,
    /// `freezeTrace` 中每位收件人收到的 [玩家下标, 包类型（0 伤害，1 冻结数据）, 值]。
    /// For each recipient in `freezeTrace`: [player index, packet kind (0 damage, 1 freeze data), value].
    pub freeze_packets: Vec<Vec<[i32; 3]>>,
    /// `watch` 里每格的方块状态。
    /// The block state of every `watch` cell.
    pub watched: Vec<u32>,
    /// 世界随机源此刻的内部状态。 / Internal level random state at the end of the tick.
    pub level_seed: i64,
    /// 场景有 `watch` 时这一刻的 `entity.generic.extinguish_fire`、`entity.generic.burn`、
    /// `block.big_dripleaf.tilt_down` / `tilt_up` 和 `block.honey_block.slide`，每条是
    /// `[声音 ID, 声源序号, x, y, z, 音量, 音高]`，数值都是原始位。
    ///
    /// This tick's `entity.generic.extinguish_fire`, `entity.generic.burn`,
    /// `block.big_dripleaf.tilt_down` / `tilt_up` and `block.honey_block.slide` when the scene has
    /// `watch`, each `[sound id, source ordinal, x, y, z, volume, pitch]` as raw bits.
    pub sounds: Vec<[i64; 7]>,
    /// 场景有 `watch` 时这一刻发出的细雪雪花粒子包，按线上字节读回成
    /// `[粒子 ID, overrideLimiter, alwaysShow, x, y, z, xDist, yDist, zDist, xMaxSpeed,
    /// yMaxSpeed, zMaxSpeed, count, 随机化方式]`，数值都是原始位。
    ///
    /// The powder snow snowflake packets sent this tick when the scene has `watch`, read back
    /// from their wire bytes as `[particle id, overrideLimiter, alwaysShow, x, y, z, xDist,
    /// yDist, zDist, xMaxSpeed, yMaxSpeed, zMaxSpeed, count, randomization]`, numbers as raw
    /// bits.
    pub snowflakes: Vec<[i64; 14]>,
    /// 每名玩家开着的菜单编号，0 是自己的物品栏。官方一侧只有场景要比菜单时才写出来。
    /// Each player's open menu id, 0 for their own inventory. The official side writes them
    /// only for scenes that compare menus.
    pub menus: Vec<i32>,
    /// 场景有 `hear` 时每个场景实体的 `[年龄, 锁年龄 1/0, 持久化 1/0]`；不会长大的
    /// （不是 `AgeableMob`）年龄和锁记 0。
    ///
    /// Each scene entity's `[age, age locked 1/0, persistent 1/0]` when the scene has `hear`;
    /// age and lock are 0 for anything that is no `AgeableMob`.
    pub ages: Vec<[i32; 3]>,
    /// 现存生物的类型、年龄、锁、无 AI、血量位、BODY 物品、出桶标记、幼年和持久化。
    /// Live mob type, age, age lock, no AI, health bits, BODY item, bucket flag, baby and persistence.
    pub mob_states: Vec<[i32; 9]>,
    /// 场景有 `hear` 时每名玩家的 `[主手物品, 数量, 副手物品, 数量]`，空手是 `0, 0`。
    /// Each player's `[main hand item, count, off hand item, count]` when the scene has
    /// `hear`, `0, 0` for an empty hand.
    pub hands: Vec<[i32; 4]>,
    /// 场景有 `hear` 时 0 号玩家这一刻收到的、名字在 `hear` 里的声音包，每条是
    /// `[声音 ID, 声源序号, x*8, y*8, z*8, 音量位, 音高位]`（包里的样子）。
    ///
    /// The sound packets player 0 received this tick whose names are in `hear`, when the
    /// scene has it, each `[sound id, source ordinal, x*8, y*8, z*8, volume bits, pitch bits]`
    /// (as in the packet).
    pub heard: Vec<[i64; 7]>,
    /// 每名玩家已完成的场景进度。 / Completed scene advancements for each player.
    pub awarded: Vec<Vec<String>>,
}

/// 官方一侧假世界的起始 `gameTime`（`MobOracle.START_TIME`）。
/// The official fake level's starting `gameTime` (`MobOracle.START_TIME`).
const START_TIME: i64 = 1000;

struct Sink;

impl crate::inbound::PlayerSink for Sink {
    fn send(&mut self, _frames: crate::outgoing::Outgoing) -> bool {
        true
    }

    fn close(&mut self) {}
}

/// 攒下发给一个玩家的帧，逐刻解出场景要对拍的包。
///
/// Keeps a player's frames so the scenario can decode the relevant packets each tick.
#[derive(Clone, Default)]
struct Capture(Arc<Mutex<Vec<u8>>>);

impl Capture {
    fn take(&self) -> Vec<u8> {
        std::mem::take(&mut *self.0.lock().unwrap_or_else(|p| p.into_inner()))
    }
}

impl crate::inbound::PlayerSink for Capture {
    fn send(&mut self, frames: crate::outgoing::Outgoing) -> bool {
        self.0
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .extend(frames.to_raw_bytes());
        true
    }

    fn close(&mut self) {}
}

fn collect_player_motion(
    out: &mut Vec<Vec<u8>>,
    hits: &mut Vec<Vec<i32>>,
    attacker: Option<i32>,
    frames: &[u8],
    players: &[(PlayerId, PlayerSender)],
    recipient: usize,
) -> Result<(), String> {
    let mut cursor = Cursor::new(frames);
    while !cursor.remaining().is_empty() {
        let length = cursor.varint().map_err(|e| e.to_string())?;
        let body = cursor.bytes(length as usize).map_err(|e| e.to_string())?;
        let mut packet = Cursor::new(body);
        let packet_id = packet.varint().map_err(|e| e.to_string())?;
        if packet_id == clientbound::SET_ENTITY_MOTION {
            let id = packet.varint().map_err(|e| e.to_string())?;
            let Some(target) = players.iter().position(|(player, _)| player.0 == id) else {
                continue;
            };
            let mut bytes = vec![
                u8::try_from(recipient).map_err(|e| e.to_string())?,
                u8::try_from(target).map_err(|e| e.to_string())?,
            ];
            bytes.extend_from_slice(packet.remaining());
            out.push(bytes);
        } else if let Some(attacker) = attacker {
            let kind = match packet_id {
                clientbound::DAMAGE_EVENT => 1,
                clientbound::HURT_ANIMATION => 2,
                clientbound::UPDATE_MOB_EFFECT => 3,
                clientbound::REMOVE_MOB_EFFECT => 4,
                clientbound::PLAYER_COMBAT_ENTER => 5,
                clientbound::EXPLODE => 6,
                _ => continue,
            };
            let mut hit = vec![recipient as i32, kind];
            if kind < 5 {
                let id = packet.varint().map_err(|e| e.to_string())?;
                let Some(index) = players.iter().position(|(player, _)| player.0 == id) else {
                    continue;
                };
                hit.push(index as i32);
            }
            if packet_id == clientbound::DAMAGE_EVENT {
                hit.push(packet.varint().map_err(|e| e.to_string())?);
                for _ in 0..2 {
                    let source = packet.varint().map_err(|e| e.to_string())?;
                    hit.push(if source == 0 {
                        0
                    } else if source == attacker.wrapping_add(1) {
                        1
                    } else {
                        2
                    });
                }
            }
            hit.extend(packet.remaining().iter().map(|&value| i32::from(value)));
            hits.push(hit);
        }
    }
    Ok(())
}

fn freeze_packets(
    frames: &[u8],
    players: &[(PlayerId, PlayerSender)],
) -> Result<Vec<[i32; 3]>, String> {
    fn frozen_value(packet: &mut Cursor<'_>) -> Result<Option<i32>, String> {
        loop {
            let index = packet.bytes(1).map_err(|e| e.to_string())?[0];
            if index > 7 {
                return Ok(None);
            }
            let serializer = packet.varint().map_err(|e| e.to_string())?;
            match (index, serializer) {
                (0, 0) | (3..=5, 8) => {
                    packet.bytes(1).map_err(|e| e.to_string())?;
                }
                (1, 1) | (6, 20) => {
                    packet.varint().map_err(|e| e.to_string())?;
                }
                (2, 6) => {
                    mc_bamboo_protocol::components::text::read_optional(packet)
                        .map_err(|e| e.to_string())?;
                }
                (7, 1) => return packet.varint().map(Some).map_err(|e| e.to_string()),
                _ => {
                    return Err(format!(
                        "bad serializer {serializer} for entity data {index}"
                    ));
                }
            }
        }
    }

    let mut out = Vec::new();
    let mut cursor = Cursor::new(frames);
    while !cursor.remaining().is_empty() {
        let length = cursor.varint().map_err(|e| e.to_string())?;
        let body = cursor.bytes(length as usize).map_err(|e| e.to_string())?;
        let mut packet = Cursor::new(body);
        let packet_id = packet.varint().map_err(|e| e.to_string())?;
        if !matches!(
            packet_id,
            clientbound::DAMAGE_EVENT | clientbound::SET_ENTITY_DATA
        ) {
            continue;
        }
        let id = packet.varint().map_err(|e| e.to_string())?;
        let Some(index) = players.iter().position(|(player, _)| player.0 == id) else {
            continue;
        };
        if packet_id == clientbound::DAMAGE_EVENT {
            out.push([index as i32, 0, packet.varint().map_err(|e| e.to_string())?]);
        } else if let Some(value) = frozen_value(&mut packet)? {
            out.push([index as i32, 1, value]);
        }
    }
    Ok(out)
}

/// 攒下的帧里 ID 在 `wanted` 里的 `sound` 包：`[ID, 声源, x*8, y*8, z*8, 音量位, 音高位]`。
///
/// The `sound` packets among the kept frames whose ids are in `wanted`: `[id, source, x*8,
/// y*8, z*8, volume bits, pitch bits]`.
fn heard_sounds(frames: &[u8], wanted: &[i32]) -> Vec<[i64; 7]> {
    let mut out = Vec::new();
    let mut cursor = Cursor::new(frames);
    while !cursor.remaining().is_empty() {
        let Ok(length) = cursor.varint() else {
            break;
        };
        let Ok(body) = cursor.bytes(length.max(0) as usize) else {
            break;
        };
        let mut packet = Cursor::new(body);
        if packet.varint().ok() != Some(mc_bamboo_data::packets::play::clientbound::SOUND) {
            continue;
        }
        let (Ok(holder), Ok(source), Ok(x), Ok(y), Ok(z), Ok(volume), Ok(pitch)) = (
            packet.varint(),
            packet.varint(),
            packet.i32(),
            packet.i32(),
            packet.i32(),
            packet.f32(),
            packet.f32(),
        ) else {
            continue;
        };
        if holder > 0 && wanted.contains(&(holder - 1)) {
            out.push([
                i64::from(holder - 1),
                i64::from(source),
                i64::from(x),
                i64::from(y),
                i64::from(z),
                i64::from(volume.to_bits()),
                i64::from(pitch.to_bits()),
            ]);
        }
    }
    out
}

fn field<'a>(value: &'a Value, name: &str) -> Result<&'a Value, String> {
    value
        .get(name)
        .ok_or_else(|| format!("missing {name:?} in {value}"))
}

fn int(value: &Value, name: &str) -> Result<i32, String> {
    field(value, name)?
        .as_i64()
        .and_then(|number| i32::try_from(number).ok())
        .ok_or_else(|| format!("{name:?} is not an int in {value}"))
}

fn number(value: &Value, name: &str) -> Result<f64, String> {
    field(value, name)?
        .as_f64()
        .ok_or_else(|| format!("{name:?} is not a number in {value}"))
}

fn flag(value: &Value, name: &str) -> Result<bool, String> {
    field(value, name)?
        .as_bool()
        .ok_or_else(|| format!("{name:?} is not a bool in {value}"))
}

fn text<'a>(value: &'a Value, name: &str) -> Result<&'a str, String> {
    field(value, name)?
        .as_str()
        .ok_or_else(|| format!("{name:?} is not a string in {value}"))
}

fn list<'a>(value: &'a Value, name: &str) -> Result<&'a [Value], String> {
    field(value, name)?
        .as_array()
        .map(Vec::as_slice)
        .ok_or_else(|| format!("{name:?} is not an array in {value}"))
}

fn ints<const N: usize>(value: &Value) -> Result<[i32; N], String> {
    let mut out = [0; N];
    let cells = value
        .as_array()
        .filter(|cells| cells.len() == N)
        .ok_or_else(|| format!("expected {N} ints, got {value}"))?;
    for (slot, cell) in out.iter_mut().zip(cells) {
        *slot = cell
            .as_i64()
            .and_then(|number| i32::try_from(number).ok())
            .ok_or_else(|| format!("not an int: {cell}"))?;
    }
    Ok(out)
}

fn position(value: &Value) -> Result<Vec3, String> {
    Ok(Vec3::new(
        number(value, "x")?,
        number(value, "y")?,
        number(value, "z")?,
    ))
}

fn hand(action: &Value) -> Result<Hand, String> {
    Ok(if int(action, "hand")? == 1 {
        Hand::Off
    } else {
        Hand::Main
    })
}

fn spawn_data(data: Option<&mc_bamboo_nbt::Tag>) -> [i32; 2] {
    use mc_bamboo_blocks::archive::field;
    use mc_bamboo_nbt::Tag;
    let entity = data.and_then(|v| field(v, "entity"));
    let kind = match entity.and_then(|v| field(v, "id")) {
        Some(Tag::String(name)) => MobType::by_name(name).map_or(-1, MobType::entity_type),
        _ => -1,
    };
    let age = match entity.and_then(|v| field(v, "Age")) {
        Some(Tag::Int(value)) => *value,
        _ => 0,
    };
    [kind, age]
}

fn stack(item: &Value) -> Result<ItemStack, String> {
    if item.get("mapId").is_some() {
        return Ok(crate::map::make_filled_map(int(item, "mapId")?));
    }
    let mut stack = ItemStack::new(int(item, "item")?, int(item, "count")?);
    if item.get("cowAge").is_some() {
        let mut patch = ComponentPatch::new();
        patch.put(
            mc_bamboo_data::registries::data_component_type::ENTITY_DATA,
            PatchEntry::Set(ComponentValue::EntityData(
                mc_bamboo_protocol::components::TypedEntityData {
                    kind: mc_bamboo_data::registries::entity_type::COW,
                    tag: vec![("Age".into(), mc_bamboo_nbt::Tag::Int(int(item, "cowAge")?))],
                },
            )),
        );
        (stack.added, stack.removed) = patch.to_opaque();
    }
    let potion = int(item, "potion")?;
    if potion >= 0 {
        let mut patch = ComponentPatch::new();
        patch.put(
            mc_bamboo_data::registries::data_component_type::POTION_CONTENTS,
            PatchEntry::Set(ComponentValue::PotionContents {
                potion: Some(potion),
                custom_color: None,
                custom_effects: Vec::new(),
                custom_name: None,
            }),
        );
        let (added, removed) = patch.to_opaque();
        stack.added = added;
        stack.removed = removed;
    }
    if let Some(label) = item.get("label").and_then(Value::as_str) {
        let mut patch = ComponentPatch::from_opaque(&stack).map_err(|e| e.to_string())?;
        patch.put(
            mc_bamboo_data::registries::data_component_type::CUSTOM_NAME,
            PatchEntry::Set(ComponentValue::CustomName(
                mc_bamboo_protocol::text::Component::text(label),
            )),
        );
        (stack.added, stack.removed) = patch.to_opaque();
    }
    if item.get("blindnessTicks").is_some() || item.get("omenLevel").is_some() {
        use mc_bamboo_data::registries::{data_component_type as kind, mob_effect};
        let mut patch = ComponentPatch::from_opaque(&stack).map_err(|e| e.to_string())?;
        let (key, value) = if item.get("blindnessTicks").is_some() {
            (
                kind::SUSPICIOUS_STEW_EFFECTS,
                ComponentValue::SuspiciousStewEffects(vec![
                    mc_bamboo_protocol::components::value::StewEffect {
                        effect: mob_effect::BLINDNESS,
                        duration: int(item, "blindnessTicks")?,
                    },
                ]),
            )
        } else {
            (
                kind::OMINOUS_BOTTLE_AMPLIFIER,
                ComponentValue::OminousBottleAmplifier(int(item, "omenLevel")?),
            )
        };
        patch.put(key, PatchEntry::Set(value));
        (stack.added, stack.removed) = patch.to_opaque();
    }
    if item.get("enchantmentId").is_some() {
        let mut patch = ComponentPatch::from_opaque(&stack).map_err(|e| e.to_string())?;
        patch.put(
            mc_bamboo_data::registries::data_component_type::ENCHANTMENTS,
            PatchEntry::Set(ComponentValue::Enchantments(vec![(
                int(item, "enchantmentId")?,
                int(item, "level")?,
            )])),
        );
        (stack.added, stack.removed) = patch.to_opaque();
    }
    let damage = int(item, "damage")?;
    if damage > 0 {
        mc_bamboo_blocks::durability::set_damage_value(&mut stack, damage);
    }
    Ok(stack)
}

fn entity(spec: &Value) -> Result<Entity, String> {
    let at = position(spec)?;
    let kind = text(spec, "kind")?;
    if let Some((prefix, name)) = kind.split_once(':') {
        let mut entity = named_mob(prefix, name, at)?;
        entity.with_mob(|_, mob| {
            if let Some(health) = spec.get("health").and_then(Value::as_f64) {
                mob.health = health as f32;
            }
            if let Some(hand) = spec.get("hand").and_then(Value::as_i64) {
                mob.equipment
                    .set(EquipmentSlot::MainHand, ItemStack::new(hand as i32, 1));
            }
            if let Some(chest) = spec.get("chest").and_then(Value::as_i64) {
                mob.equipment
                    .set(EquipmentSlot::Chest, ItemStack::new(chest as i32, 1));
            }
            if let Some(body) = spec.get("body").and_then(Value::as_i64) {
                mc_bamboo_blocks::entity::mob::sulfur_cube::collect_equipment_changes(
                    mob,
                    ItemStack::new(body as i32, 1),
                );
            }
            if let Some(locked) = spec.get("ageLocked").and_then(Value::as_bool) {
                mob.age_locked = locked;
            }
        });
        return Ok(entity);
    }
    Ok(match kind {
        "map_frame" => Entity::item_frame(BlockPos::new(4, 64, 0), Direction::West, false),
        "diamond" | "delayed_diamond" => {
            let mut drop = Entity::ground_item_with_delta(
                at,
                ItemStack::new(mc_bamboo_data::items::DIAMOND, 1),
                Vec3::default(),
            );
            if kind == "delayed_diamond" {
                drop.ground_mut().ok_or("missing drop")?.set_pickup_delay(5);
            }
            drop
        }
        "orb" => Entity::experience_orb(at, 7),
        "oak_boat" => Entity::boat(mc_bamboo_data::registries::entity_type::OAK_BOAT, at),
        "minecart" => Entity::minecart(MinecartKind::Rideable, at),
        // 马和猪都不带 AI：站着不动，只等玩家来骑。
        // Horses and pigs have no AI: they stand still and wait for a rider.
        "horse" | "horse_wild" => {
            let mut horse = Entity::by_mob_type(MobType::Horse, at);
            horse.with_mob(|_, mob| {
                mob.no_ai = true;
                if kind == "horse" {
                    mob.equine.get_or_insert_default().tame = true;
                    mob.equipment.set(
                        EquipmentSlot::Saddle,
                        ItemStack::new(mc_bamboo_data::items::SADDLE, 1),
                    );
                }
            });
            horse
        }
        "villager" | "villager_farmer" | "villager_dead" => {
            let mut villager = Entity::by_mob_type(MobType::Villager, at);
            let farmer = mc_bamboo_data::villager::profession_id("minecraft:farmer");
            villager.with_mob(|_, mob| {
                mob.no_ai = true;
                if kind == "villager_farmer"
                    && let Some(profession) = farmer
                {
                    mob.villager.set_profession(profession);
                }
                if kind == "villager_dead" {
                    mob.health = 0.0;
                }
            });
            villager
        }
        "happy_ghast" => {
            let mut ghast = Entity::by_mob_type(MobType::HappyGhast, at);
            ghast.with_mob(|_, mob| mob.no_ai = true);
            ghast
        }
        "pig" | "pig_saddled" => {
            let mut pig = Entity::by_mob_type(MobType::Pig, at);
            pig.with_mob(|_, mob| {
                mob.no_ai = true;
                if kind == "pig_saddled" {
                    mob.equipment.set(
                        EquipmentSlot::Saddle,
                        ItemStack::new(mc_bamboo_data::items::SADDLE, 1),
                    );
                }
            });
            pig
        }
        // 骆驼本来就算驯服的；带鞍。`camel_sitting` 照存档的 `LastPoseTick = -1` 读进来：
        // 早就坐下了，不在过渡里；`camel_standing_up` / `camel_sitting_down` 是
        // `LastPoseTick = ±START_TIME`，第 0 刻刚开始站起 / 坐下。小骆驼不带鞍。
        // Camels always count as tamed; this one is saddled. `camel_sitting` loads as a saved
        // `LastPoseTick = -1` would: seated long ago, out of any transition;
        // `camel_standing_up` / `camel_sitting_down` have `LastPoseTick = ±START_TIME`, just
        // starting to stand up / sit down on tick 0. The baby camel has no saddle.
        "camel" | "camel_sitting" | "camel_baby" | "camel_standing_up" | "camel_sitting_down" => {
            let mut camel = Entity::by_mob_type(MobType::Camel, at);
            camel.with_mob(|me, mob| {
                mob.no_ai = true;
                if kind == "camel_baby" {
                    make_baby(me, mob);
                } else {
                    mob.equipment.set(
                        EquipmentSlot::Saddle,
                        ItemStack::new(mc_bamboo_data::items::SADDLE, 1),
                    );
                }
                let pose_tick = match kind {
                    "camel_sitting" => Some(-1),
                    "camel_sitting_down" => Some(-START_TIME),
                    "camel_standing_up" => Some(START_TIME),
                    _ => None,
                };
                if let Some(pose_tick) = pose_tick {
                    mc_bamboo_blocks::entity::mob::camel::read_pose(mob, pose_tick);
                    me.dimensions = mob.dimensions();
                }
            });
            camel
        }
        // 没驯服的小马。 / An untamed foal.
        "horse_baby" => {
            let mut horse = Entity::by_mob_type(MobType::Horse, at);
            horse.with_mob(|me, mob| {
                mob.no_ai = true;
                make_baby(me, mob);
            });
            horse
        }
        // 驯服、带鞍、驮箱子的驴和骡，驯服驮箱子的羊驼，野羊驼；物品栏按有箱子的大小。
        // Tamed, saddled donkeys and mules carrying chests, a tamed llama carrying a chest
        // and a wild llama; the inventory has the chested size.
        "donkey_chest" | "mule_chest" | "llama" | "llama_wild" => {
            let mob_type = match kind {
                "donkey_chest" => MobType::Donkey,
                "mule_chest" => MobType::Mule,
                _ => MobType::Llama,
            };
            let mut chested = Entity::by_mob_type(mob_type, at);
            chested.with_mob(|_, mob| {
                mob.no_ai = true;
                if kind != "llama_wild" {
                    let state = mob.equine.get_or_insert_default();
                    state.tame = true;
                    state.chested = true;
                    let size =
                        mc_bamboo_blocks::entity::mob::equine::chest_size(mob_type, state.strength);
                    state.chest_items = vec![ItemStack::empty(); size];
                }
                if mob_type != MobType::Llama {
                    mob.equipment.set(
                        EquipmentSlot::Saddle,
                        ItemStack::new(mc_bamboo_data::items::SADDLE, 1),
                    );
                }
            });
            chested
        }
        other => return Err(format!("unknown entity kind {other:?}")),
    })
}

/// `adult:<实体类型>` 是不带 AI 的成年生物。
/// `adult:<entity type>` is an adult without AI.
///
/// `baby:<实体类型>` / `baby_locked:<实体类型>`：不带 AI 的幼年，会长大的走正式的
/// `setAge(-24000)`（[`set_age`](mc_bamboo_blocks::entity::mob::living::set_age)），僵尸一类
/// 换幼年标志；`baby_locked` 开局已锁年龄。
///
/// `baby:<entity type>` / `baby_locked:<entity type>`: a baby without AI; anything that grows
/// up takes the production `setAge(-24000)`
/// ([`set_age`](mc_bamboo_blocks::entity::mob::living::set_age)), the zombie kinds flip their
/// baby flag; `baby_locked` starts with the age locked.
fn named_mob(prefix: &str, name: &str, at: Vec3) -> Result<Entity, String> {
    let mob_type = MobType::by_name(&format!("minecraft:{name}"))
        .ok_or_else(|| format!("unknown mob {name:?}"))?;
    let locked = match prefix {
        "adult" | "baby" => false,
        "baby_locked" => true,
        other => return Err(format!("unknown entity prefix {other:?}")),
    };
    let mut entity = Entity::by_mob_type(mob_type, at);
    entity.with_mob(|me, mob| {
        mob.no_ai = true;
        if prefix == "adult" {
            if mob_type == MobType::SulfurCube {
                mc_bamboo_blocks::entity::mob::sulfur_cube::set_size(me, mob, 2, true);
            }
            if mob_type.is_llama()
                && let Some(equine) = mob.equine.as_mut()
            {
                equine.strength = 2;
            }
        } else if mob_type.is_ageable() {
            mc_bamboo_blocks::entity::mob::living::set_age(me, mob, -24000);
            mob.age_locked = locked;
        } else {
            mob.set_zombie_baby(true);
            me.dimensions = mob.dimensions();
        }
    });
    Ok(entity)
}

/// `setAge(-24000)`：跨过 0，换成幼年尺寸。
/// `setAge(-24000)`: crosses zero and switches to the baby size.
fn make_baby(me: &mut Entity, mob: &mut mc_bamboo_blocks::entity::mob::Mob) {
    mob.age = -24000;
    let (width, height, eye) = mob.mob_type.dimensions(true);
    me.dimensions = (width, height);
    mob.eye_height = eye;
}

fn current_player(world: &crate::World, id: PlayerId) -> Option<&Player> {
    world
        .islands
        .parked()
        .find_map(|island| island.region.players.get(&id))
        .map(Box::as_ref)
}

/// 客户端对位置同步的回应：官方 `ClientPacketListener.handleMovePlayer` 收到
/// `player_position` 就回 `accept_teleportation`。服务端在第 `t` 刻发出的同步，客户端在第
/// `t + delay` 刻开头确认（`delay` 是 0 时永远不确认），坐标用服务端等着的位置，朝向用玩家
/// 这时的朝向。同一刻发了几次只确认最后一次：前面那几次的确认 ID 对不上，官方也不理。
///
/// The client's answer to position syncs: vanilla `ClientPacketListener.handleMovePlayer`
/// answers every `player_position` with `accept_teleportation`. A sync the server sent on tick
/// `t` is confirmed at the start of tick `t + delay` (never when `delay` is 0), with the
/// position the server waits for and the player's facing at that time. Of several syncs in one
/// tick only the last is confirmed: the earlier confirmations carry a stale id, which vanilla
/// ignores as well.
struct ClientTeleports {
    delay: i32,
    /// 每名玩家最近看到的传送 ID 和要确认它的那一刻。
    /// Per player, the latest teleport id seen and the tick it is to be confirmed on.
    seen: Vec<(i32, Option<i32>)>,
}

impl ClientTeleports {
    fn new(players: usize, delay: i32) -> Self {
        Self {
            delay,
            seen: vec![(0, None); players],
        }
    }

    /// 这一刻到期的确认。 / The confirmations due on this tick.
    fn confirm(
        &mut self,
        world: &crate::World,
        tick: i32,
        send: &impl Fn(usize, PlayRequest) -> Result<(), String>,
    ) -> Result<(), String> {
        for (index, (teleport, due)) in self.seen.iter_mut().enumerate() {
            if *due != Some(tick) {
                continue;
            }
            *due = None;
            let id = PlayerId(1 + index as i32);
            let Some((at, yaw, pitch)) = current_player(world, id).and_then(|player| {
                Some((player.teleport.awaiting_position?, player.yaw, player.pitch))
            }) else {
                continue;
            };
            send(
                index,
                PlayRequest::AcceptTeleportation {
                    id: *teleport,
                    x: at.x,
                    y: at.y,
                    z: at.z,
                    yaw,
                    pitch,
                },
            )?;
        }
        Ok(())
    }

    /// 这一刻末看一眼每名玩家有没有新的位置同步在等确认。
    /// At the end of the tick, note any new position sync waiting for confirmation.
    fn receive(&mut self, world: &crate::World, tick: i32) {
        for (index, (teleport, due)) in self.seen.iter_mut().enumerate() {
            let Some(player) = current_player(world, PlayerId(1 + index as i32)) else {
                continue;
            };
            if player.teleport.awaiting_position.is_none() || player.teleport.latest_id == *teleport
            {
                continue;
            }
            *teleport = player.teleport.latest_id;
            *due = (self.delay > 0).then_some(tick + self.delay);
        }
    }
}

/// 照场景摆一个世界，按脚本发包、逐刻 tick，返回每刻的结果（下标 0 是第 1 刻）。
///
/// Build the scene's world, send the scripted packets, tick, and return each tick's outcome
/// (index 0 is tick 1).
pub fn replay_player_events(scene: &Value) -> Result<Vec<PlayerEventTick>, String> {
    let (inbox, receiver) = crate::inbound::channel();
    let nether_blocks = match scene.get("netherBlocks") {
        Some(_) => Some(list(scene, "netherBlocks")?),
        None => None,
    };
    let end = scene.get("end").and_then(Value::as_bool) == Some(true);
    let split = scene.get("splitPearl").and_then(Value::as_bool) == Some(true);
    let mut world = match (nether_blocks, end) {
        (None, false) if !split => crate::World::new_infinite_flat_for_tests(
            crate::WorldConfig {
                islands: false,
                island_threads: 0,
                entity_threads: if scene.get("parallel").and_then(Value::as_bool) == Some(true) {
                    2
                } else {
                    0
                },
                ..Default::default()
            },
            receiver,
        ),
        (cells, end) => dimension_world(receiver, cells, end, split)?,
    };
    // 夹具直接在岛里放玩家，不经过登录。长场景也要跑过空服暂停的默认时限。
    // Fixture players bypass login. Keep long replays running past the empty server timeout.
    world.master.global.properties.pause_when_empty_seconds = 0;
    world
        .master
        .global
        .set_difficulty(match int(scene, "difficulty")? {
            0 => Difficulty::Peaceful,
            1 => Difficulty::Easy,
            3 => Difficulty::Hard,
            _ => Difficulty::Normal,
        });
    // 官方一侧的假世界不跑自然刷怪（没有区块图）；这边的无限超平坦每个区块都算加载，
    // 地下会刷出怪来，它们落地、走路的事件不属于场景，按官方规则 `SPAWN_MOBS` 关掉。
    // The official fake level never runs natural spawning (it has no chunk map); every chunk of
    // this infinite flat world counts as loaded, so mobs would spawn underground and their
    // landing and stepping events are no part of the scene. Turn the official `SPAWN_MOBS`
    // rule off.
    let _ = world
        .master
        .global
        .rules_mut()
        .assign(mc_bamboo_data::gamerules::SPAWN_MOBS, "false");
    // 官方一侧的假世界没有存档数据，重生点固定在 Bamboo 超平坦地表的 `(8.5,-60,8.5)`，
    // 等价于官方 `respawn_radius = 0`；这边也用半径 0（和生死对拍一样）。
    // The official fake level has no save data and respawns at `(8.5,-60,8.5)` on Bamboo's
    // superflat surface, which is vanilla with `respawn_radius = 0`; use radius 0 here too (as
    // the life cycle oracle does).
    let _ = world
        .master
        .global
        .rules_mut()
        .assign(mc_bamboo_data::gamerules::RESPAWN_RADIUS, "0");
    // 官方假世界也不推天气：天气倒计时会从世界随机源取数，着火玩家踩火时
    // `BaseFireBlock.fireIgnite` 也从它取。
    // The fake level never advances the weather either: its timers draw from the level random,
    // which `BaseFireBlock.fireIgnite` also uses for a burning player.
    let _ = world
        .master
        .global
        .rules_mut()
        .assign(mc_bamboo_data::gamerules::ADVANCE_WEATHER, "false");
    // 官方假世界不跑区块随机刻，这边的随机刻（草方块蔓延等）也从世界随机源取数。
    // The fake level runs no random ticks; here they (grass spreading and so on) draw from the
    // level random too.
    let _ = world
        .master
        .global
        .rules_mut()
        .assign(mc_bamboo_data::gamerules::RANDOM_TICK_SPEED, "0");
    if scene.get("noPvp").and_then(Value::as_bool) == Some(true) {
        let _ = world
            .master
            .global
            .rules_mut()
            .assign(mc_bamboo_data::gamerules::PVP, "false");
    }
    if let Some(allowed) = scene.get("friendlyFire").and_then(Value::as_bool) {
        let board = world.master.global.scoreboard_mut();
        board.insert_team("PlayerEvent0", 0);
        board.insert_team("PlayerEvent1", 0);
        board.set_team_friendly_fire("t0", allowed, &mut world.islands.region);
    }
    if flag(scene, "keepInventory")? {
        let _ = world
            .master
            .global
            .rules_mut()
            .assign(mc_bamboo_data::gamerules::KEEP_INVENTORY, "true");
    }
    // 关掉 `mobGriefing` 的场景。 / Scenes with `mobGriefing` off.
    if scene.get("noGrief").and_then(Value::as_bool) == Some(true) {
        let _ = world
            .master
            .global
            .rules_mut()
            .assign(mc_bamboo_data::gamerules::MOB_GRIEFING, "false");
    }
    // 下雨的场景：官方一侧让 `isRaining()` 为真、处处看得见天，按方块表算高度图。
    // Rainy scenes: the official side makes `isRaining()` true and every cell see the sky, with
    // the heightmap from the block table.
    if scene.get("rain").and_then(Value::as_bool) == Some(true) {
        let weather = &mut world.master.global.state_mut().weather;
        weather.raining = true;
        weather.rain_level = 1.0;
        weather.o_rain_level = 1.0;
    }
    // 官方一侧的假世界从 `gameTime = 1000` 起，每刻开头加一；骆驼的姿势时间
    // （`gameTime - |LastPoseTick|`）跟着它算。
    // The official fake level starts at `gameTime = 1000` and adds one at the start of each
    // tick; a camel's pose time (`gameTime - |LastPoseTick|`) follows it.
    let definitions: BTreeMap<String, Value> = scene
        .get("advancements")
        .map(|value| serde_json::from_value(value.clone()))
        .transpose()
        .map_err(|error| error.to_string())?
        .unwrap_or_default();
    if !definitions.is_empty() {
        let tree = mc_bamboo_advancements::AdvancementTree::from_definitions(&definitions)
            .map_err(|error| error.to_string())?;
        world.master.global.packs.data = Arc::new(crate::datapack::DataGeneration {
            advancements: crate::datapack::advancements::AdvancementSource::from_tree(tree),
            ..Default::default()
        });
    }
    let use_kind = scene
        .get("blockUseKind")
        .and_then(Value::as_str)
        .unwrap_or_default();
    if use_kind.starts_with("map_") {
        let map = crate::map::MapItemSavedData::create_fresh(
            0.0,
            0.0,
            0,
            true,
            false,
            "minecraft:overworld",
        );
        world.master.global.maps_mut().insert(7, map.locked());
    }
    world.master.global.restore_game_time(START_TIME);
    let time = world.master.global.time();
    for island in world.islands.parked_mut() {
        island.region.start_clock(time);
        if scene.get("traceShots").and_then(Value::as_bool) == Some(true) {
            island
                .region
                .entities
                .set_entity_seeds(mc_bamboo_blocks::entity::ENTITY_RANDOM_SEED);
        }
    }
    world.publish_global();

    // 场景有 `hear` 时逐刻比实体年龄、两只手和 0 号玩家收到的这几种声音。
    // Scenes with `hear` compare entity ages, both hands and these sounds as player 0 receives
    // them every tick.
    let hear = match scene.get("hear") {
        Some(_) => Some(
            list(scene, "hear")?
                .iter()
                .map(|name| {
                    name.as_str()
                        .map(|name| {
                            i32::from(mc_bamboo_data::sounds::sound_event(&format!(
                                "minecraft:{name}"
                            )))
                        })
                        .ok_or_else(|| format!("bad sound name {name}"))
                })
                .collect::<Result<Vec<_>, _>>()?,
        ),
        None => None,
    };
    let incoming = scene.get("incoming").and_then(Value::as_bool) == Some(true);
    let melee_trace = scene.get("meleeTrace").and_then(Value::as_bool) == Some(true);
    let freeze_trace = scene.get("freezeTrace").and_then(Value::as_bool) == Some(true);
    let trace_positions = scene.get("tracePositions").and_then(Value::as_bool) == Some(true);
    let mut captures = Vec::new();
    let mut senders: Vec<(PlayerId, PlayerSender)> = Vec::new();
    let mut uids: Vec<EntityUid> = Vec::new();
    for cell in list(scene, "blocks")? {
        let [x, y, z, state] = ints::<4>(cell)?;
        let state = u32::try_from(state).map_err(|_| format!("bad block state {state}"))?;
        let pos = BlockPos::new(x, y, z);
        let region = if split {
            let island = world
                .islands
                .island_of_chunk(pos.chunk())
                .ok_or("missing scene chunk")?;
            &mut world
                .islands
                .get_mut(island)
                .ok_or("missing scene island")?
                .region
        } else {
            &mut world.islands.region
        };
        region.chunks.set_block(pos, state);
        if scene.get("traceBlockUse").is_some() {
            use mc_bamboo_blocks::behaviour::{
                machines::spawner::SpawnerBlockEntity, trial_spawner::TrialSpawnerBlockEntity,
            };
            use mc_bamboo_data::blocks;
            let block = mc_bamboo_blocks::BlockState(state);
            if let Some(kind) = mc_bamboo_world::poi::poi_for_state(state) {
                region.poi.add(pos, kind);
            }
            if block.is(blocks::SPAWNER) {
                region
                    .block_entities
                    .insert(Box::new(SpawnerBlockEntity::new(pos)));
            } else if block.is(blocks::TRIAL_SPAWNER) {
                region
                    .block_entities
                    .insert(Box::new(TrialSpawnerBlockEntity::new(
                        pos,
                        Default::default(),
                    )));
            } else if block.is_a(mc_bamboo_data::BlockAncestor::SignBlock) {
                let mut sign = mc_bamboo_core::sign::SignContent::default();
                sign.front.messages[0] = mc_bamboo_nbt::Tag::String("A".to_owned());
                sign.front.glowing = flag(scene, "glowingSign")?;
                region.chunks.set_sign(pos, sign);
            }
        }
    }
    {
        let region = &mut world.islands.region;
        // 官方假世界的 `Level.random` 是 `RandomSource.create(1)`，`soundSeedGenerator` 是
        // `RandomSource.create(12345)`。
        // The vanilla fake level seeds `Level.random` with 1 and `soundSeedGenerator` with 12345.
        region.random = mc_bamboo_blocks::LevelRandom::new(1);
        region.sound_seed_generator = mc_bamboo_blocks::LevelRandom::new(12345);
        for (index, spec) in list(scene, "players")?.iter().enumerate() {
            let id = PlayerId(1 + index as i32);
            let mut player = Player::new(
                id,
                uuid::Uuid::from_u128(0x7_0000_0000_0000_0000 + 1 + index as u128),
                format!("PlayerEvent{index}"),
                match int(spec, "mode")? {
                    1 => GameMode::Creative,
                    2 => GameMode::Adventure,
                    3 => GameMode::Spectator,
                    _ => GameMode::Survival,
                },
                ClientInformation::default(),
                position(spec)?,
            );
            player.yaw = number(spec, "yaw")? as f32;
            player.head_yaw = player.yaw;
            player.pitch = number(spec, "pitch")? as f32;
            player.random = mc_bamboo_blocks::entity::JavaRandom::new(
                mc_bamboo_blocks::entity::ENTITY_RANDOM_SEED.wrapping_add(index as i64),
            );
            player.health.health = number(spec, "health")? as f32;
            player.health.food.food_level = int(spec, "food")?;
            if spec.get("fire").is_some() {
                crate::player_environment::set_player_fire_ticks(&mut player, int(spec, "fire")?);
            }
            if spec.get("frozen").is_some() {
                player.environment.ticks_frozen = int(spec, "frozen")?;
            }
            player.health_sync = crate::player_hurt::HealthSync::of(&player);
            // 场景里要执行命令的玩家（`rideCommand`）是 4 级管理员，和官方一侧的
            // `LevelBasedPermissionSet.GAMEMASTER` 一样够用。
            // Players who run commands in the scene (`rideCommand`) are level 4 operators,
            // enough for the official side's `LevelBasedPermissionSet.GAMEMASTER` as well.
            if spec.get("op").is_some() && flag(spec, "op")? {
                player.permission_level = 4;
                player.is_op = true;
            }
            for item in list(spec, "items")? {
                use mc_bamboo_blocks::entity::mob::equipment::{SLOTS, slot_name};
                let name = text(item, "slot")?;
                if let Some(offset) = name.strip_prefix("hotbar") {
                    let offset: usize = offset
                        .parse()
                        .map_err(|_| format!("unknown slot {name:?}"))?;
                    let selected = player.inventory.hand_slot(Hand::Main);
                    let slot = player
                        .inventory
                        .slots
                        .get_mut(selected.saturating_add(offset))
                        .ok_or_else(|| format!("unknown slot {name:?}"))?;
                    *slot = stack(item)?;
                } else {
                    let equipment = match name {
                        "main" => Some(EquipmentSlot::MainHand),
                        "off" => Some(EquipmentSlot::OffHand),
                        _ => SLOTS.into_iter().find(|&slot| slot_name(slot) == name),
                    };
                    let slot = equipment
                        .and_then(|slot| player.inventory.equipment_mut(slot))
                        .ok_or_else(|| format!("unknown slot {name:?}"))?;
                    *slot = stack(item)?;
                }
            }
            if spec.get("invulnerable").is_some() {
                player.health.invulnerable_time = i32::MAX;
            }
            if spec.get("raidX").is_some() {
                player.raid_omen_position = Some(BlockPos::new(int(spec, "raidX")?, 67, -3));
            }
            if let Some(value) = spec.get("bounciness").and_then(Value::as_f64) {
                player
                    .attributes
                    .set_base(mc_bamboo_data::registries::attribute::BOUNCINESS, value);
            }
            if spec.get("effectId").is_some() {
                player.effects.add(
                    mc_bamboo_blocks::entity::mob::effects::EffectInstance::with_amplifier(
                        int(spec, "effectId")?,
                        spec.get("duration").and_then(Value::as_i64).unwrap_or(200) as i32,
                        spec.get("amplifier").and_then(Value::as_i64).unwrap_or(0) as i32,
                    ),
                );
                crate::player_attributes::rebuild_player(&mut player, false);
            }
            player.motion.mark_loaded();
            if !definitions.is_empty() {
                player
                    .advancements
                    .rebuild_listeners(region.global.data.advancements.tree());
            }
            let (sender, player_inbox) = inbox.player_channel();
            player.inbox = player_inbox;
            if melee_trace || freeze_trace || index == 0 && hear.is_some() {
                let capture = Capture::default();
                region.links.add(id, Box::new(capture.clone()));
                captures.push(capture);
            } else {
                region.links.add(id, Box::new(Sink));
            }
            if melee_trace {
                // 珍珠命中按全局在线名单里的 UUID 找主人。
                // Pearl impacts resolve the owner by UUID in the global roster.
                world.master.global.add_player(
                    id,
                    crate::global::RosterEntry {
                        uuid: player.uuid,
                        name: player.name.clone(),
                        properties: Vec::new(),
                        game_mode: player.game_mode,
                        latency: 0,
                        permission_level: player.permission_level,
                        joined_ms: 0,
                        show_hat: true,
                        chat_session: None,
                    },
                );
            }
            region.insert_player(player);
            senders.push((id, sender));
        }
        for spec in list(scene, "entities")? {
            let entity = entity(spec)?;
            let uid = {
                let (mut level, ticks) = region.block_level();
                let mut blocks = mc_bamboo_blocks::World::new(&mut level, ticks);
                blocks.spawn_entity(entity)
            };
            // 构造时随机取的朝向摆正成 0，和官方一侧一样（那边的 `Math.random()` 每次都不同）。
            // Square the facing drawn at construction to 0, as on the official side (whose
            // `Math.random()` differs on every run).
            region.entities.with_mut(uid, |row| {
                if let Some(seed) = spec.get("seed").and_then(Value::as_i64) {
                    row.random = mc_bamboo_blocks::entity::JavaRandom::new(seed);
                }
                row.y_rot = 0.0;
                if spec["kind"] == "orb" {
                    row.delta = Vec3::default();
                }
                row.with_mob(|_, mob| {
                    mob.y_head_rot = 0.0;
                    mob.y_head_rot_o = 0.0;
                    mob.y_body_rot = 0.0;
                    mob.y_body_rot_o = 0.0;
                });
            });
            uids.push(uid);
        }
        region.game_event_listeners.observed = Some(Vec::new());
        region.sound_effects.clear();
        region.snowflakes.clear();
    }
    // 别的维度的岛也录游戏事件：玩家换过去以后他的事件在那边。
    // Record game events on the other dimensions' islands too: a player who moved there
    // posts their events there.
    for island in world.islands.parked_mut() {
        island.region.game_event_listeners.observed = Some(Vec::new());
    }

    let quota = Arc::new(AtomicUsize::new(0));
    let send = |player: usize, request: PlayRequest| -> Result<(), String> {
        let (id, sender) = senders
            .get(player)
            .ok_or_else(|| format!("no player {player}"))?;
        let in_flight = InFlight::acquire(&quota, usize::MAX).ok_or("no inbound quota")?;
        sender
            .send(Inbound::Request {
                player: *id,
                request,
                in_flight,
            })
            .map_err(|_| "the world dropped the player queue".to_owned())
    };

    let watch = match scene.get("watch") {
        Some(_) => list(scene, "watch")?
            .iter()
            .map(|cell| ints::<3>(cell).map(|[x, y, z]| BlockPos::new(x, y, z)))
            .collect::<Result<Vec<_>, _>>()?,
        None => Vec::new(),
    };
    let actions = list(scene, "actions")?;
    let ticks = int(scene, "ticks")?;
    // 客户端在收到位置同步之后第几刻确认它（0 是永远不确认），见 [`ClientTeleports`]。
    // How many ticks after a position sync the client confirms it (0 never), see
    // [`ClientTeleports`].
    let mut client = ClientTeleports::new(senders.len(), int(scene, "teleportAck")?);
    let mut sequence = 0;
    let mut out = Vec::new();
    for tick in 1..=ticks {
        // 这一刻已经发过包：包要到 `tick_unpaced` 的收包阶段才处理，之后再直接动世界，
        // 先后就和官方一侧的脚本顺序不一样了。
        // A packet was already sent this tick: packets only run in the inbound phase of
        // `tick_unpaced`, so touching the world directly after one would reorder the script.
        let mut sent = false;
        // 这一刻该发的传送确认排在直接动作之后、脚本里的第一个包之前，和官方一侧一样。
        // This tick's teleport confirmations go after the direct actions and before the
        // script's first packet, as on the official side.
        let mut confirmed = false;
        for action in actions {
            if int(action, "tick")? != tick {
                continue;
            }
            let kind = text(action, "kind")?;
            let direct = matches!(
                kind,
                "hurt" | "mobAttack" | "pearlCooldown" | "remotePearl" | "teleport" | "setBlock"
            );
            if direct && sent {
                return Err(format!(
                    "tick {tick}: a direct action ({kind}) must come before this tick's packets"
                ));
            }
            if !direct && !confirmed {
                confirmed = true;
                client.confirm(&world, tick, &send)?;
            }
            sent |= !direct;
            let player = usize::try_from(int(action, "player")?).map_err(|_| "bad player")?;
            let id = senders
                .get(player)
                .map(|(id, _)| *id)
                .ok_or_else(|| format!("no player {player}"))?;
            match kind {
                "useItemOn" => {
                    let [x, y, z] = ints::<3>(field(action, "pos")?)?;
                    let face = Direction::from_id(int(action, "face")?);
                    // 点在被点那一面的正中。
                    // The click lands on the centre of the clicked face.
                    let (dx, dy, dz) = face.normal();
                    sequence += 1;
                    send(
                        player,
                        PlayRequest::UseItemOn {
                            hand: hand(action)?,
                            pos: BlockPos::new(x, y, z),
                            face,
                            cursor: (
                                0.5 + 0.5 * dx as f32,
                                0.5 + 0.5 * dy as f32,
                                0.5 + 0.5 * dz as f32,
                            ),
                            inside: false,
                            world_border_hit: false,
                            sequence,
                        },
                    )?;
                }
                "closeContainer" => {
                    let container_id = world
                        .islands
                        .region
                        .players
                        .get(&id)
                        .map_or(0, |player| player.container_counter);
                    send(player, PlayRequest::ContainerClose { container_id })?;
                }
                "useItem" => {
                    let actor = current_player(&world, id).ok_or("missing item user")?;
                    let (yaw, pitch) = (actor.yaw, actor.pitch);
                    sequence += 1;
                    send(
                        player,
                        PlayRequest::UseItem {
                            hand: hand(action)?,
                            sequence,
                            yaw,
                            pitch,
                        },
                    )?;
                }
                "release" => send(
                    player,
                    PlayRequest::PlayerAction {
                        action: PlayerActionKind::ReleaseUseItem,
                        pos: BlockPos::new(0, 0, 0),
                        face: Direction::Down,
                        sequence: 0,
                    },
                )?,
                "carried" => send(
                    player,
                    PlayRequest::SetCarriedItem {
                        slot: int(action, "slot")? as i16,
                    },
                )?,
                "drop" => send(
                    player,
                    PlayRequest::PlayerAction {
                        action: if action.get("all").and_then(Value::as_bool) == Some(true) {
                            PlayerActionKind::DropAllItems
                        } else {
                            PlayerActionKind::DropItem
                        },
                        pos: BlockPos::new(0, 0, 0),
                        face: Direction::Down,
                        sequence: 0,
                    },
                )?,
                "interact" => {
                    let target = usize::try_from(int(action, "entity")?)
                        .ok()
                        .and_then(|index| uids.get(index).copied())
                        .ok_or("no such entity")?;
                    send(
                        player,
                        PlayRequest::Interact {
                            entity_id: target,
                            hand: hand(action)?,
                            location: Vec3::new(0.0, 0.0, 0.0),
                            using_secondary_action: flag(action, "sneaking")?,
                        },
                    )?;
                }
                "input" => send(
                    player,
                    PlayRequest::PlayerInput {
                        flags: if flag(action, "shift")? {
                            mc_bamboo_protocol::packet::play::INPUT_FLAG_SHIFT
                        } else {
                            0
                        },
                    },
                )?,
                "attackPlayer" => {
                    let target = usize::try_from(int(action, "target")?)
                        .ok()
                        .and_then(|index| senders.get(index))
                        .map(|(id, _)| id.0)
                        .ok_or("no such target")?;
                    send(player, PlayRequest::Attack { entity_id: target })?;
                }
                "attack" => {
                    let target = usize::try_from(int(action, "entity")?)
                        .ok()
                        .and_then(|index| uids.get(index).copied())
                        .ok_or("no such entity")?;
                    send(player, PlayRequest::Attack { entity_id: target })?;
                }
                // 直接动作不经过客户端包。脚本里它们排在这一刻的
                // 包之前（上面检查过）。
                // Direct actions precede this tick's packets, as checked above.
                "remotePearl" => {
                    let home = &mut world.islands.region;
                    let uid = home.players[&id]
                        .ender_pearls
                        .iter()
                        .next()
                        .ok_or("no pearl")?;
                    home.entities
                        .with_mut(uid, |entity| {
                            entity.teleport_preserving_motion(
                                entity.position.add(Vec3::new(2048.0, 0.0, 0.0)),
                            );
                        })
                        .ok_or("missing pearl")?;
                    if split {
                        let wall = BlockPos::new(2053, 65, 4);
                        let pearl = home.entities.take_row(uid).ok_or("missing pearl row")?;
                        let target = world
                            .islands
                            .island_of_chunk(wall.chunk())
                            .filter(|&i| i != mc_bamboo_world::director::HOME_REGION)
                            .ok_or("pearl and thrower must be on separate islands")?;
                        let remote = &mut world
                            .islands
                            .get_mut(target)
                            .ok_or("missing remote island")?
                            .region;
                        remote.entities.insert_row_preserving(pearl);
                    }
                }
                "pearlCooldown" => {
                    let region = &mut world.islands.region;
                    let uid = region.players[&id]
                        .ender_pearls
                        .iter()
                        .next()
                        .ok_or("no thrown pearl")?;
                    region
                        .entities
                        .with_mut(uid, |entity| entity.portal_cooldown = 8)
                        .ok_or("missing pearl")?;
                }
                "mobAttack" => {
                    let attacker = *uids.first().ok_or("no attacker")?;
                    let region = &mut world.islands.region;
                    let (mut level, ticks) = region.entity_level();
                    let mut blocks = mc_bamboo_blocks::World::new(&mut level, ticks);
                    let mut entity = blocks
                        .take_entity_for_oracle(attacker)
                        .ok_or("missing attacker")?;
                    entity.random = mc_bamboo_blocks::entity::JavaRandom::new(7351);
                    let mut ctx =
                        mc_bamboo_blocks::entity::ctx::PreciseCtx::new(&mut blocks, attacker);
                    mc_bamboo_blocks::entity::mob::living::attack_for_oracle(
                        &mut entity,
                        &mut ctx,
                        id.0,
                    );
                    blocks.put_entity_for_oracle(entity);
                    let effects = blocks.into_effects();
                    crate::interaction::send_effects(region, None, &effects);
                }
                "hurt" => {
                    let kind = match int(action, "source")? {
                        1 => DamageKind::Magic,
                        2 => DamageKind::Starve,
                        _ => DamageKind::Generic,
                    };
                    let amount = number(action, "amount")? as f32;
                    crate::player_hurt::hurt_player(
                        &mut world.islands.region,
                        id,
                        DamageSource::environment(kind),
                        amount,
                        &mut None,
                    );
                }
                "teleport" => {
                    let to = position(action)?;
                    let crate::region::Region {
                        players,
                        player_grid,
                        ..
                    } = &mut world.islands.region;
                    if let Some(player) = players.get_mut(&id) {
                        player.set_position(player_grid, to);
                        player.motion.sync_goods(to);
                    }
                }
                // 客户端一刻的移动：带坐标的移动包，再 `client_tick_end`。
                // One client tick of movement: a move packet with a position, then
                // `client_tick_end`.
                "setBlock" => {
                    // 直接写一格方块，flags 3（带邻居更新），和官方一侧一样排在这一刻的包之前。
                    // Write one cell directly with flags 3 (neighbour updates), before this
                    // tick's packets as on the official side.
                    let [x, y, z] = ints::<3>(field(action, "pos")?)?;
                    let state = u32::try_from(int(action, "state")?)
                        .map_err(|_| "bad block state".to_owned())?;
                    let region = &mut world.islands.region;
                    let (mut level, ticks) = region.block_level();
                    let mut blocks = mc_bamboo_blocks::World::new(&mut level, ticks);
                    blocks.set_block(
                        BlockPos::new(x, y, z),
                        mc_bamboo_blocks::BlockState(state),
                        3,
                    );
                }
                "moveVehicle" => {
                    send(
                        player,
                        PlayRequest::MoveVehicle {
                            position: position(action)?,
                            yaw: number(action, "yaw")? as f32,
                            pitch: 0.0,
                            on_ground: flag(action, "onGround")?,
                        },
                    )?;
                    send(player, PlayRequest::Other(serverbound::CLIENT_TICK_END))?;
                }
                "move" => {
                    send(
                        player,
                        PlayRequest::MovePlayer {
                            position: Some(position(action)?),
                            rotation: None,
                            on_ground: flag(action, "onGround")?,
                            horizontal_collision: false,
                        },
                    )?;
                    send(player, PlayRequest::Other(serverbound::CLIENT_TICK_END))?;
                }
                "destroy" | "finishDestroy" => {
                    let [x, y, z] = ints::<3>(field(action, "pos")?)?;
                    sequence += 1;
                    send(
                        player,
                        PlayRequest::PlayerAction {
                            action: if kind == "finishDestroy" {
                                PlayerActionKind::StopDestroyBlock
                            } else {
                                PlayerActionKind::StartDestroyBlock
                            },
                            pos: BlockPos::new(x, y, z),
                            face: Direction::from_id(int(action, "face")?),
                            sequence,
                        },
                    )?;
                }
                "respawn" => send(
                    player,
                    PlayRequest::ClientCommand {
                        action: ClientCommandKind::PerformRespawn,
                    },
                )?,
                "loaded" => send(player, PlayRequest::Other(serverbound::PLAYER_LOADED))?,
                "openInventory" | "startSprint" => send(
                    player,
                    PlayRequest::PlayerCommand {
                        action: if kind == "startSprint" {
                            PlayerCommandKind::StartSprinting
                        } else {
                            PlayerCommandKind::OpenInventory
                        },
                        data: 0,
                    },
                )?,
                // `/ride @s mount <载具的 UUID>`，和客户端发的命令包一样。
                // `/ride @s mount <vehicle uuid>`, as the client's command packet.
                "rideCommand" => {
                    let target = usize::try_from(int(action, "entity")?)
                        .ok()
                        .and_then(|index| uids.get(index).copied())
                        .ok_or("no such entity")?;
                    let uuid = world
                        .islands
                        .region
                        .entities
                        .get(target)
                        .map(|entity| uuid::Uuid::from_bytes(entity.uuid))
                        .ok_or("the ride target is gone")?;
                    send(
                        player,
                        PlayRequest::ChatCommand {
                            command: format!("ride @s mount {uuid}"),
                            signed: None,
                        },
                    )?;
                }
                other => return Err(format!("unknown action {other:?}")),
            }
        }
        if !confirmed {
            client.confirm(&world, tick, &send)?;
        }
        world.tick_unpaced();
        client.receive(&world, tick);
        // 位置轨迹按玩家现在所在的岛找（换了维度就在那个维度的岛上）。
        // The position trace looks each player up on the island they are on now (the other
        // dimension's island after a change).
        let trace = if trace_positions {
            let mut rows: Vec<[i64; 4]> = senders
                .iter()
                .map(|(id, _)| {
                    world
                        .islands
                        .parked()
                        .find_map(|island| {
                            let player = island.region.players.get(id)?;
                            let dimension = match crate::island::dim_of(island.id) {
                                mc_bamboo_core::DimId::Overworld => 0,
                                mc_bamboo_core::DimId::Nether => 1,
                                mc_bamboo_core::DimId::End => 2,
                            };
                            let [x, y, z] = position_bits(player.position());
                            Some([x, y, z, dimension])
                        })
                        .unwrap_or([0; 4])
                })
                .collect();
            let home = &world.islands.region;
            rows.extend(uids.iter().map(|&uid| {
                home.entities.get(uid).map_or([0; 4], |entity| {
                    let [x, y, z] = position_bits(entity.position);
                    [x, y, z, 0]
                })
            }));
            rows
        } else {
            Vec::new()
        };
        // 家岛之外的岛这一刻录下的游戏事件排在家岛的之后。
        // Game events the other islands recorded this tick come after home's.
        let mut elsewhere = Vec::new();
        for island in world.islands.parked_mut() {
            if island.id == mc_bamboo_world::director::HOME_REGION {
                continue;
            }
            if let Some(events) = island.region.game_event_listeners.observed.as_mut() {
                elsewhere.append(events);
            }
        }
        let region = &mut world.islands.region;
        let mut seen = region
            .game_event_listeners
            .observed
            .replace(Vec::new())
            .unwrap_or_default();
        seen.append(&mut elsewhere);
        let heard = std::mem::take(&mut region.sound_effects);
        let level_seed = region.random.source().seed();
        let sounds = if watch.is_empty() {
            Vec::new()
        } else {
            heard.iter().filter_map(fire_sound).collect()
        };
        let flakes = std::mem::take(&mut region.snowflakes);
        let region = &world.islands.region;
        let snowflakes = if watch.is_empty() {
            Vec::new()
        } else {
            flakes
                .iter()
                .map(snowflake_fields)
                .collect::<Result<_, _>>()?
        };
        let (fires, frozens, watched) = if watch.is_empty() {
            (Vec::new(), Vec::new(), Vec::new())
        } else {
            (
                senders
                    .iter()
                    .map(|(id, _)| {
                        region
                            .players
                            .get(id)
                            .map_or(0, |player| player.environment.remaining_fire_ticks)
                    })
                    .collect(),
                senders
                    .iter()
                    .map(|(id, _)| {
                        region
                            .players
                            .get(id)
                            .map_or(0, |player| player.environment.ticks_frozen)
                    })
                    .collect(),
                watch
                    .iter()
                    .map(|&pos| region.chunks.block(pos).unwrap_or(0))
                    .collect(),
            )
        };
        let events = seen
            .into_iter()
            .map(|(event, at, context)| {
                let source = match context.source_entity {
                    None => "-".to_owned(),
                    Some(uid) => {
                        if let Some(index) = senders.iter().position(|(id, _)| id.0 == uid) {
                            format!("p{index}")
                        } else if let Some(index) = uids.iter().position(|&id| id == uid) {
                            format!("e{index}")
                        } else {
                            "?".to_owned()
                        }
                    }
                };
                PlayerEvent {
                    event,
                    at,
                    source,
                    state: context
                        .affected_state
                        .map_or(-1, |state| i64::from(state.0)),
                }
            })
            .collect();
        let menus = senders
            .iter()
            .map(|(id, _)| region.menus.get(id).map_or(0, |menu| menu.container_id))
            .collect();
        let frames: Vec<_> = captures.iter().map(Capture::take).collect();
        let mut melee_states = Vec::new();
        let mut motion_packets = Vec::new();
        let mut hit_packets = Vec::new();
        let mut hit_effects = Vec::new();
        let mut hit_damage = Vec::new();
        if melee_trace {
            use mc_bamboo_data::registries::custom_stat;
            for (index, (id, _)) in senders.iter().enumerate() {
                let player_region = if split {
                    &world
                        .islands
                        .parked()
                        .find(|i| i.region.players.contains_key(id))
                        .ok_or("missing player")?
                        .region
                } else {
                    region
                };
                let player = &player_region.players[id];
                let (delta, _) = crate::player_move::melee_motion(&player_region.chunks, player);
                melee_states.push([
                    i64::from(player.health.health.to_bits()),
                    i64::from(player.health.hurt_time),
                    i64::from(player.health.damage_cooldown),
                    delta.x.to_bits() as i64,
                    delta.y.to_bits() as i64,
                    delta.z.to_bits() as i64,
                    i64::from(player.health.last_hurt.to_bits()),
                    i64::from(crate::player_shield::blocking_item(player).is_some()),
                    i64::from(
                        player
                            .cooldowns
                            .is_on_cooldown(mc_bamboo_data::items::SHIELD, None),
                    ),
                    i64::from(
                        player
                            .combat_entries
                            .last()
                            .map_or(0, |entry| entry.damage.to_bits()),
                    ),
                    i64::from(player.item_use_stats.custom(custom_stat::DAMAGE_DEALT)),
                    i64::from(player.item_use_stats.custom(custom_stat::DAMAGE_TAKEN)),
                    i64::from(
                        player
                            .item_use_stats
                            .custom(custom_stat::DAMAGE_BLOCKED_BY_SHIELD),
                    ),
                    i64::from(player.item_use_stats.custom(custom_stat::DAMAGE_RESISTED)),
                    i64::from(
                        player
                            .item_use_stats
                            .custom(custom_stat::DAMAGE_DEALT_RESISTED),
                    ),
                    i64::from(player.riding.is_passenger()),
                    i64::from(player.portal.cooldown),
                ]);
                if incoming {
                    use mc_bamboo_data::registries::mob_effect;
                    let mut effects = [0; 6];
                    for (entry, effect) in effects.as_chunks_mut::<2>().0.iter_mut().zip([
                        mob_effect::HUNGER,
                        mob_effect::SLOWNESS,
                        mob_effect::WITHER,
                    ]) {
                        if let Some(active) = player.effects.get(effect) {
                            *entry = [active.duration, active.amplifier];
                        }
                    }
                    hit_effects.push(effects);
                    hit_damage.push(
                        player
                            .combat_entries
                            .iter()
                            .map(|entry| entry.damage.to_bits())
                            .collect(),
                    );
                }
                collect_player_motion(
                    &mut motion_packets,
                    &mut hit_packets,
                    uids.first().copied().filter(|_| incoming),
                    &frames[index],
                    &senders,
                    index,
                )?;
            }
        }
        let (healths, freeze_packets) = if freeze_trace {
            let healths = senders
                .iter()
                .map(|(id, _)| region.players[id].health.health)
                .collect();
            let packets = frames
                .iter()
                .map(|bytes| freeze_packets(bytes, &senders))
                .collect::<Result<_, _>>()?;
            (healths, packets)
        } else {
            (Vec::new(), Vec::new())
        };
        let (ages, hands, heard) = match &hear {
            None => (Vec::new(), Vec::new(), Vec::new()),
            Some(wanted) => {
                let ages = uids
                    .iter()
                    .map(|&uid| {
                        region.entities.get(uid).map_or([0; 3], |entity| {
                            entity.kind.mob().map_or([0; 3], |mob| {
                                let ageable = mob.mob_type.is_ageable();
                                [
                                    if ageable { mob.age } else { 0 },
                                    i32::from(ageable && mob.age_locked),
                                    i32::from(mob.persistence_required),
                                ]
                            })
                        })
                    })
                    .collect();
                let hands = senders
                    .iter()
                    .map(|(id, _)| {
                        region.players.get(id).map_or([0; 4], |player| {
                            let [main, off] = [Hand::Main, Hand::Off].map(|hand| {
                                let stack = player.inventory.held(hand);
                                if stack.is_empty() {
                                    (0, 0)
                                } else {
                                    (stack.item, stack.count)
                                }
                            });
                            [main.0, main.1, off.0, off.1]
                        })
                    })
                    .collect();
                let heard = frames
                    .first()
                    .map_or_else(Vec::new, |bytes| heard_sounds(bytes, wanted));
                (ages, hands, heard)
            }
        };
        let awarded = if definitions.is_empty() {
            Vec::new()
        } else {
            let tree = region.global.data.advancements.tree();
            senders
                .iter()
                .map(|(id, _)| {
                    let Some(player) = region.players.get(id) else {
                        return Vec::new();
                    };
                    definitions
                        .keys()
                        .filter(|key| {
                            tree.index(key)
                                .and_then(|index| player.advancements.progress.get(&index))
                                .is_some_and(|progress| progress.is_done())
                        })
                        .cloned()
                        .collect()
                })
                .collect()
        };
        let mut mob_hits = Vec::new();
        let mut mob_drops = Vec::new();
        if scene.get("traceDrops").and_then(Value::as_bool) == Some(true) {
            for entity in region.entities.iter() {
                use mc_bamboo_blocks::entity::EntityKind;
                let (kind, count) = match &entity.kind {
                    EntityKind::Item(item) => (item.stack.item, item.stack.count),
                    EntityKind::ExperienceOrb(orb) => (-1, orb.value),
                    _ => continue,
                };
                mob_drops.push([
                    i64::from(kind),
                    i64::from(count),
                    entity.position.x.to_bits() as i64,
                    entity.position.y.to_bits() as i64,
                    entity.position.z.to_bits() as i64,
                    entity.delta.x.to_bits() as i64,
                    entity.delta.y.to_bits() as i64,
                    entity.delta.z.to_bits() as i64,
                ]);
            }
        }
        if scene.get("traceMobHits").and_then(Value::as_bool) == Some(true) {
            for &uid in &uids {
                let Some(entity) = region.entities.get(uid) else {
                    continue;
                };
                let Some(mob) = entity.kind.mob() else {
                    continue;
                };
                let slow = mob
                    .effects
                    .get(mc_bamboo_data::registries::mob_effect::SLOWNESS);
                mob_hits.push([
                    i64::from(mob.health.to_bits()),
                    i64::from(mob.last_hurt.to_bits()),
                    i64::from(mob.combat_damage_bits),
                    i64::from(mob.hurt_time),
                    i64::from(mob.damage_cooldown),
                    i64::from(entity.remaining_fire_ticks),
                    slow.map_or(0, |effect| i64::from(effect.duration)),
                    slow.map_or(0, |effect| i64::from(effect.amplifier)),
                    entity.delta.x.to_bits() as i64,
                    entity.delta.y.to_bits() as i64,
                    entity.delta.z.to_bits() as i64,
                ]);
            }
        }
        let mut mob_states = Vec::new();
        if scene.get("traceMobs").and_then(Value::as_bool) == Some(true) {
            let only_offspring = scene.get("onlyOffspring").and_then(Value::as_bool) == Some(true);
            mob_states.extend(region.entities.iter().filter_map(|entity| {
                if only_offspring && uids.contains(&entity.id) {
                    return None;
                }
                let mob = entity.kind.mob()?;
                Some([
                    entity.kind.entity_type(),
                    if mob.mob_type.is_ageable() {
                        mob.age
                    } else {
                        0
                    },
                    i32::from(mob.mob_type.is_ageable() && mob.age_locked),
                    i32::from(mob.no_ai),
                    mob.health.to_bits() as i32,
                    mob.equipment.get(EquipmentSlot::Body).item,
                    i32::from(mob.sulfur_cube.from_bucket),
                    i32::from(mob.is_baby()),
                    i32::from(mob.persistence_required),
                ])
            }));
        }
        let mut shot = Vec::new();
        if scene.get("traceShots").and_then(Value::as_bool) == Some(true) {
            let id = senders.first().ok_or("missing shooter")?.0;
            let region = &world
                .islands
                .parked()
                .find(|island| island.region.players.contains_key(&id))
                .ok_or("missing shooter island")?
                .region;
            let player = &region.players[&id];
            let held = player.inventory.held(Hand::Main);
            let charged = match held
                .patch()
                .get(mc_bamboo_data::registries::data_component_type::CHARGED_PROJECTILES)
            {
                Some(ComponentValue::ChargedProjectiles(stacks)) => stacks.len(),
                _ => 0,
            };
            shot.extend([
                player
                    .weapon_use
                    .as_ref()
                    .map_or(0, |using| i64::from(using.time_held())),
                charged as i64,
                i64::from(player.inventory.held(Hand::Off).count),
                i64::from(mc_bamboo_blocks::durability::damage_of(held).unwrap_or(0)),
            ]);
            if region.dim == mc_bamboo_core::DimId::End {
                shot.push(i64::from(player.on_ground));
                shot.extend(position_bits(crate::player_weapon::known_movement(
                    region, player,
                )));
                shot.extend(position_bits(player.motion.delta));
            }
            for entity in region.entities.iter() {
                if let mc_bamboo_blocks::entity::EntityKind::Arrow(arrow) = &entity.kind {
                    shot.extend([
                        i64::from(arrow.pierce),
                        arrow.pickup as i64,
                        i64::from(entity.remaining_fire_ticks),
                        i64::from(arrow.critical),
                    ]);
                    shot.extend(position_bits(entity.position));
                    shot.extend(position_bits(entity.delta));
                }
            }
        }
        let mut block_use = Vec::new();
        if scene.get("traceBlockUse").and_then(Value::as_bool) == Some(true) {
            let player = &region.players[&senders.first().ok_or("missing user")?.0];
            let hand = player.inventory.held(Hand::Main);
            block_use.extend([
                if hand.is_empty() {
                    mc_bamboo_data::items::AIR
                } else {
                    hand.item
                },
                hand.count,
                mc_bamboo_blocks::durability::damage_of(hand).unwrap_or(0),
            ]);
            for entity in region.entities.iter() {
                block_use.push(entity.kind.entity_type());
                if let mc_bamboo_blocks::entity::EntityKind::Item(drop) = &entity.kind {
                    block_use.extend([drop.stack.item, drop.stack.count]);
                }
            }
            match use_kind {
                "jukebox_finish" => {
                    let elapsed = region
                        .redstone
                        .playing_jukeboxes()
                        .into_iter()
                        .find_map(|(pos, ticks)| (pos == BlockPos::new(5, 64, 0)).then_some(ticks))
                        .unwrap_or(-1);
                    block_use.push(elapsed as i32);
                }
                "compass" => {
                    use mc_bamboo_data::registries::data_component_type::LODESTONE_TRACKER;
                    if let Some(ComponentValue::LodestoneTracker { tracked, target }) =
                        hand.patch().get(LODESTONE_TRACKER)
                    {
                        block_use.push(i32::from(*tracked));
                        if let Some(at) = target {
                            block_use.extend([
                                i32::from(at.dimension == "minecraft:overworld"),
                                at.pos.x,
                                at.pos.y,
                                at.pos.z,
                            ]);
                        }
                    } else {
                        block_use.push(0);
                    }
                }
                "lead" | "name" | "name_creative" | "name_blank" => {
                    let entity = region
                        .entities
                        .get(*uids.first().ok_or("missing cow")?)
                        .ok_or("cow vanished")?;
                    let cow = entity.kind.mob().ok_or("not a cow")?;
                    let holder = match mc_bamboo_blocks::entity::mob::leash::leash_holder(cow) {
                        None => 0,
                        Some(uid) if uid == player.id.0 => 1,
                        Some(uid)
                            if region.entities.public_at(uid).is_some_and(|entity| {
                                entity.kind.entity_type()
                                    == mc_bamboo_data::registries::entity_type::LEASH_KNOT
                            }) =>
                        {
                            2
                        }
                        _ => -1,
                    };
                    let name = mc_bamboo_protocol::text::Component::text("Fern");
                    block_use.extend([
                        holder,
                        i32::from(cow.custom_name.as_ref() == Some(name.tag())),
                        i32::from(cow.persistence_required),
                    ]);
                }
                "map_frame" => {
                    let entity = region
                        .entities
                        .get(*uids.first().ok_or("missing frame")?)
                        .ok_or("frame vanished")?;
                    let mc_bamboo_blocks::entity::EntityKind::ItemFrame(frame) = entity.kind else {
                        return Err("not a frame".into());
                    };
                    block_use.extend([
                        crate::map::stack_map_id(&frame.item).unwrap_or(-1),
                        frame.rotation,
                    ]);
                }
                "map_banner" => {
                    let markers = world
                        .master
                        .global
                        .maps()
                        .get(7)
                        .ok_or("missing map")?
                        .banner_markers();
                    block_use.push(markers.len() as i32);
                    for marker in markers.values() {
                        block_use.extend([
                            marker.pos.x,
                            marker.pos.y,
                            marker.pos.z,
                            i32::from(marker.color),
                        ]);
                    }
                }
                _ => {}
            }
            let pos = BlockPos::new(5, 64, 0);
            use mc_bamboo_blocks::behaviour::{
                machines::spawner::SpawnerBlockEntity, trial_spawner::TrialSpawnerBlockEntity,
            };
            if let Some(sign) = region.chunks.sign(pos) {
                for text in [&sign.back, &sign.front] {
                    block_use.extend([text.color.id(), i32::from(text.glowing)]);
                }
                let spec = list(scene, "players")?.first().ok_or("missing player")?;
                let first = list(spec, "items")?.first().ok_or("missing applicator")?;
                block_use.extend([
                    i32::from(sign.waxed),
                    player.item_use_stats.item_used(int(first, "item")?),
                ]);
            } else if region.chunks.block(pos).is_some_and(|state| {
                mc_bamboo_blocks::BlockState(state).is(mc_bamboo_data::blocks::JUKEBOX)
            }) {
                let record = region
                    .containers
                    .get(&pos)
                    .and_then(|entry| entry.slots.first());
                block_use.push(record.map_or(0, |s| s.item));
                let label =
                    ComponentValue::CustomName(mc_bamboo_protocol::text::Component::text("Song"));
                block_use.push(i32::from(record.is_some_and(|s| {
                    s.patch()
                        .get(mc_bamboo_data::registries::data_component_type::CUSTOM_NAME)
                        == Some(&label)
                })));
            } else if let Some(spawner) = region.block_entities.get::<SpawnerBlockEntity>(pos) {
                let tag = mc_bamboo_nbt::Tag::Compound(spawner.additional());
                block_use.extend(spawn_data(mc_bamboo_blocks::archive::field(
                    &tag,
                    "SpawnData",
                )));
            } else if let Some(trial) = region.block_entities.get::<TrialSpawnerBlockEntity>(pos) {
                let config = &trial.trial_spawner().config;
                for table in [&config.normal, &config.ominous] {
                    block_use.push(table.spawn_potentials.len() as i32);
                    for entry in &table.spawn_potentials {
                        block_use.push(entry.weight);
                        block_use.extend(spawn_data(Some(&entry.data)));
                    }
                }
            }
        }
        let raid = if scene.get("traceRaid").and_then(Value::as_bool) == Some(true) {
            let player = &region.players[&senders.first().ok_or("missing raid player")?.0];
            let active = region.raids.raids.values().next();
            let center = active.map_or(BlockPos::new(0, 0, 0), |raid| raid.center);
            Some([
                player
                    .effects
                    .get(mc_bamboo_data::registries::mob_effect::RAID_OMEN)
                    .map_or(0, |e| e.duration),
                player.raid_omen_position.map_or(0, |pos| pos.x),
                region.raids.raids.len() as i32,
                center.x,
                center.y,
                center.z,
                active.map_or(0, |raid| raid.raid_omen_level),
            ])
        } else {
            None
        };
        let pickup = if scene.get("tracePickup").and_then(Value::as_bool) == Some(true) {
            let player = &region.players[&senders.first().ok_or("missing rider")?.0];
            let count = |item| {
                player
                    .inventory
                    .slots
                    .iter()
                    .filter(|stack| stack.item == item)
                    .map(|stack| stack.count)
                    .sum()
            };
            Some([
                i32::from(player.riding.is_passenger()),
                count(mc_bamboo_data::items::DIAMOND),
                player.experience.total,
                count(mc_bamboo_data::items::DIAMOND_ORE),
                mc_bamboo_blocks::durability::damage_of(player.inventory.held(Hand::Main))
                    .unwrap_or(0),
            ])
        } else {
            None
        };
        let item_step = if scene.get("traceItems").and_then(Value::as_bool) == Some(true) {
            use mc_bamboo_data::registries::mob_effect;
            let player = &region.players[&senders.first().ok_or("missing user")?.0];
            let hand = &player.inventory.slots[player.inventory.hand_slot(Hand::Main)];
            let mut row = [0; 10];
            row[..6].copy_from_slice(&[
                i32::from(player.use_item.is_some()),
                hand.item,
                hand.count,
                player
                    .inventory
                    .equipment(EquipmentSlot::Head)
                    .ok_or("missing head slot")?
                    .item,
                player.health.food.food_level,
                i32::from(
                    player
                        .cooldowns
                        .is_on_cooldown(mc_bamboo_data::items::CHORUS_FRUIT, None),
                ),
            ]);
            for (entry, effect) in row[6..]
                .as_chunks_mut::<2>()
                .0
                .iter_mut()
                .zip([mob_effect::BLINDNESS, mob_effect::BAD_OMEN])
            {
                if let Some(active) = player.effects.get(effect) {
                    *entry = [active.duration, active.amplifier];
                }
            }
            Some(row)
        } else {
            None
        };
        let gear = if scene.get("traceGear").and_then(Value::as_bool) == Some(true) {
            let region = &mut world.islands.region;
            use mc_bamboo_data::registries::attribute as attr;
            let id = senders.first().ok_or("missing miner")?.0;
            let speed =
                crate::interaction::mining::speed_for_oracle(region, id, BlockPos::new(5, 64, 0))
                    .ok_or("missing miner")?;
            let player = &region.players[&id];
            let bits = |key| player.attributes.value(key).to_bits() as i64;
            Some([
                i64::from(speed.to_bits()),
                i64::from(player.environment.air_supply),
                bits(attr::MINING_EFFICIENCY),
                bits(attr::SUBMERGED_MINING_SPEED),
                bits(attr::WATER_MOVEMENT_EFFICIENCY),
                bits(attr::SNEAKING_SPEED),
                bits(attr::MOVEMENT_SPEED),
                bits(attr::MOVEMENT_EFFICIENCY),
                bits(attr::OXYGEN_BONUS),
            ])
        } else {
            None
        };
        out.push(PlayerEventTick {
            trace,
            gear,
            item_step,
            block_use,
            raid,
            pickup,
            shot,
            awarded,
            events,
            fires,
            frozens,
            healths,
            melee_states,
            mob_hits,
            mob_drops,
            motion_packets,
            hit_packets,
            hit_effects,
            hit_damage,
            freeze_packets,
            watched,
            level_seed,
            sounds,
            snowflakes,
            menus,
            ages,
            mob_states,
            hands,
            heard,
        });
    }
    Ok(out)
}

/// 位置的三个原始位。 / The raw bits of a position.
fn position_bits(at: mc_bamboo_core::Vec3) -> [i64; 3] {
    [
        at.x.to_bits() as i64,
        at.y.to_bits() as i64,
        at.z.to_bits() as i64,
    ]
}

/// 有下界或末地的场景用的世界：不是无限超平坦（那里只有主世界），下界和末地交付测试模板（最底下
/// 四层超平坦，上面全空）。主世界原点、下界原点（有下界的方块时）和末地落点
/// （`END_SPAWN_POINT` 所在区块，有末地时）周围 3×3 个区块强制加载好，再按场景放好下界的方块
/// （flags 18，不更新邻居，照常登记传送门的 POI）。加载时就关掉刷怪和随机刻。
///
/// The world for scenes with a nether or an end: not infinite flat (which has only the
/// overworld); the nether and end deliver the test template (four superflat layers at the
/// bottom, air above). The 3×3 chunks around the overworld origin, the nether origin (with
/// nether blocks) and the end landing (the chunk of `END_SPAWN_POINT`, with an end) are
/// force-loaded, then the scene's nether blocks are placed (flags 18, no neighbour updates,
/// portal POIs registered as usual). Spawning and random ticks are off while loading.
fn dimension_world(
    receiver: crate::inbound::InboundReceiver,
    cells: Option<&[Value]>,
    end: bool,
    split: bool,
) -> Result<crate::World, String> {
    use mc_bamboo_core::{ChunkPos, DimId};
    let mut world = crate::World::new(
        crate::WorldConfig {
            view_distance: 2,
            max_players: 20,
            island_threads: 0,
            islands: split,
            chunk_worker_threads: 0,
            ..Default::default()
        },
        receiver,
    );
    world.master.host_setup.template_other_dimensions = true;
    // 官方一侧的末地假世界没有龙战（`ServerLevel.dragonFight` 是空的）：这边也不打。
    // The official end fake level has no dragon fight (`ServerLevel.dragonFight` is null):
    // none here either.
    world.master.dragon_fight = None;
    for (rule, value) in [
        (mc_bamboo_data::gamerules::SPAWN_MOBS, "false"),
        (mc_bamboo_data::gamerules::RANDOM_TICK_SPEED, "0"),
    ] {
        let _ = world.master.global.rules_mut().assign(rule, value);
    }
    let mut centres = vec![(DimId::Overworld, ChunkPos::new(0, 0))];
    if split {
        centres.push((DimId::Overworld, ChunkPos::new(128, 0)));
    }
    if cells.is_some() {
        centres.push((DimId::Nether, ChunkPos::new(0, 0)));
    }
    if end {
        centres.push((DimId::End, ChunkPos::new(6, 0)));
    }
    for (dim, centre) in centres {
        for x in centre.x - 1..=centre.x + 1 {
            for z in centre.z - 1..=centre.z + 1 {
                let chunk = ChunkPos::new(x, z);
                world.force_chunk_in(dim, chunk, true);
                for _ in 0..32 {
                    if world.islands.island_of_chunk_in(dim, chunk).is_some() {
                        break;
                    }
                    let _ = world.tick_unpaced();
                }
                if world.islands.island_of_chunk_in(dim, chunk).is_none() {
                    return Err(format!("{dim:?} chunk {x},{z} did not load"));
                }
            }
        }
    }
    for cell in cells.unwrap_or_default() {
        let [x, y, z, state] = ints::<4>(cell)?;
        let state = u32::try_from(state).map_err(|_| format!("bad block state {state}"))?;
        let pos = BlockPos::new(x, y, z);
        let island = world
            .islands
            .island_of_chunk_in(DimId::Nether, pos.chunk())
            .ok_or_else(|| format!("nether cell {x},{y},{z} is not loaded"))?;
        let region = &mut world
            .islands
            .get_mut(island)
            .ok_or("the nether island went away")?
            .region;
        let (mut level, ticks) = region.block_level();
        let mut blocks = mc_bamboo_blocks::World::new(&mut level, ticks);
        blocks.set_block(pos, mc_bamboo_blocks::BlockState(state), 18);
    }
    Ok(world)
}

/// 雪花粒子包按线上字节读回成和官方一侧一样的字段原始位。
///
/// A snowflake packet read back from its wire bytes into the same raw field bits as the
/// official side.
fn snowflake_fields(
    flake: &mc_bamboo_blocks::entity::powder_snow::Snowflake,
) -> Result<[i64; 14], String> {
    let body = crate::entity_tracking::snowflake_body(flake);
    let mut reader = mc_bamboo_protocol::codec::Reader::new(&body);
    let mut read = || -> Result<[i64; 14], mc_bamboo_protocol::codec::DecodeError> {
        // 包体开头是包 ID。 / The body starts with the packet id.
        reader.varint()?;
        let particle = i64::from(reader.varint()?);
        let override_limiter = i64::from(reader.bool()?);
        let always_show = i64::from(reader.bool()?);
        let mut fields = [
            particle,
            override_limiter,
            always_show,
            0,
            0,
            0,
            0,
            0,
            0,
            0,
            0,
            0,
            0,
            0,
        ];
        for field in &mut fields[3..6] {
            *field = reader.f64()?.to_bits() as i64;
        }
        for field in &mut fields[6..12] {
            *field = i64::from(reader.f32()?.to_bits());
        }
        fields[12] = i64::from(reader.varint()?);
        fields[13] = i64::from(reader.varint()?);
        Ok(fields)
    };
    read().map_err(|error| format!("snowflake packet: {error}"))
}

/// 熄火声、岩浆烧伤声、大型垂滴叶的倾倒声和蜂蜜块滑落声换成和官方一侧一样的原始位，别的声音不比。
///
/// The extinguish, lava burn, big dripleaf tilt and honey slide sounds as the same raw bits as
/// the official side; other sounds are not compared.
fn fire_sound(effect: &mc_bamboo_blocks::Effect) -> Option<[i64; 7]> {
    let mc_bamboo_blocks::Effect::Sound {
        sound,
        source,
        x,
        y,
        z,
        volume,
        pitch,
        ..
    } = *effect
    else {
        return None;
    };
    let wanted = [
        "minecraft:entity.generic.extinguish_fire",
        "minecraft:entity.generic.burn",
        "minecraft:block.big_dripleaf.tilt_down",
        "minecraft:block.big_dripleaf.tilt_up",
        "minecraft:block.honey_block.slide",
    ];
    if !wanted
        .iter()
        .any(|name| i32::from(mc_bamboo_data::sounds::sound_event(name)) == sound)
    {
        return None;
    }
    Some([
        i64::from(sound),
        i64::from(source.id()),
        x.to_bits() as i64,
        y.to_bits() as i64,
        z.to_bits() as i64,
        i64::from(volume.to_bits()),
        i64::from(pitch.to_bits()),
    ])
}
