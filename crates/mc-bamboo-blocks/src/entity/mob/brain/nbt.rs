//! 大脑的存档：官方 `Brain.Packed.CODEC`，也就是 `{memories: {<记忆名>: {value, ttl}}}`。
//! 只写带编解码器的记忆（`MemoryModuleType.canSerialize`），`ttl` 只在会过期时写。
//!
//! Brain persistence: vanilla `Brain.Packed.CODEC`, `{memories: {<name>: {value, ttl}}}`.
//! Only memories with a codec are written (`MemoryModuleType.canSerialize`); `ttl` only
//! when the memory expires.

use mc_bamboo_core::BlockPos;
use mc_bamboo_nbt::Tag;
use mc_bamboo_protocol::components::value::GlobalPos;

use super::{
    Brain,
    memory::{MemoryType, MemoryValue},
};
use crate::archive::tag::{self, put};

/// `Brain.pack()` 加 `Brain.Packed.CODEC`。
///
/// `Brain.pack()` plus `Brain.Packed.CODEC`.
pub fn write(brain: Option<&Brain>) -> Tag {
    let mut memories = Vec::new();
    for (kind, value, ttl) in brain.into_iter().flat_map(|brain| brain.memories.filled()) {
        if !kind.serializable() {
            continue;
        }
        let Some(value) = value_tag(value) else {
            continue;
        };
        let mut entry = vec![("value".to_owned(), value)];
        if let Some(ttl) = ttl {
            put(&mut entry, "ttl", Tag::Long(ttl));
        }
        put(
            &mut memories,
            &format!("minecraft:{}", kind.name()),
            Tag::Compound(entry),
        );
    }
    Tag::Compound(vec![("memories".to_owned(), Tag::Compound(memories))])
}

fn value_tag(value: &MemoryValue) -> Option<Tag> {
    match value {
        MemoryValue::Bool(value) => Some(Tag::Byte(i8::from(*value))),
        MemoryValue::Int(value) => Some(Tag::Int(*value)),
        MemoryValue::Long(value) => Some(Tag::Long(*value)),
        MemoryValue::Unit => Some(Tag::Compound(Vec::new())),
        // `UUIDUtil.CODEC`：`IntArray[4]`，Java 的 `UUID` 高 64 位在前。
        MemoryValue::Uuid(uuid) => Some(Tag::IntArray(
            uuid.chunks(4)
                .map(|word| i32::from_be_bytes(word.try_into().unwrap_or_default()))
                .collect(),
        )),
        MemoryValue::GlobalPos(pos) => Some(Tag::Compound(vec![
            ("dimension".to_owned(), Tag::String(pos.dimension.clone())),
            (
                "pos".to_owned(),
                Tag::IntArray(vec![pos.pos.x, pos.pos.y, pos.pos.z]),
            ),
        ])),
        // `GlobalPos.CODEC.listOf()`：`List<Compound>`，每个是 `{dimension, pos}`。
        // `GlobalPos.CODEC.listOf()`: a list of `{dimension, pos}` compounds.
        MemoryValue::GlobalPosList(list) => Some(Tag::List(
            list.iter()
                .map(|pos| {
                    Tag::Compound(vec![
                        ("dimension".to_owned(), Tag::String(pos.dimension.clone())),
                        (
                            "pos".to_owned(),
                            Tag::IntArray(vec![pos.pos.x, pos.pos.y, pos.pos.z]),
                        ),
                    ])
                })
                .collect(),
        )),
        _ => None,
    }
}

/// `new Brain(..., packed.memories, ...)` 里的 `setMemoryInternal`：认识的、登记过的
/// 记忆按存档的值和 `ttl` 放回去。
///
/// The `setMemoryInternal` loop of `new Brain(..., packed.memories, ...)`: known,
/// registered memories come back with their saved value and `ttl`.
pub fn read(brain: &mut Brain, saved: &Tag) {
    let Some(Tag::Compound(entries)) = tag::field(saved, "memories") else {
        return;
    };
    for (name, entry) in entries {
        let Some(kind) = MemoryType::by_name(name) else {
            continue;
        };
        if !kind.serializable() {
            continue;
        }
        let Some(raw) = tag::field(entry, "value") else {
            continue;
        };
        let Some(value) = value_of(kind, raw) else {
            continue;
        };
        match tag::field(entry, "ttl").and_then(|ttl| tag::java_i64(ttl).ok()) {
            Some(ttl) => brain.memories.set_with_ttl(kind, value, ttl),
            None => brain.memories.set(kind, value),
        }
    }
}

fn value_of(kind: MemoryType, raw: &Tag) -> Option<MemoryValue> {
    match kind {
        MemoryType::IsPanicking
        | MemoryType::DangerDetectedRecently
        | MemoryType::HuntingCooldown
        | MemoryType::GolemDetectedRecently
        | MemoryType::UniversalAnger
        | MemoryType::AdmiringItem
        | MemoryType::AdmiringDisabled
        | MemoryType::HuntedRecently => match raw {
            Tag::Byte(value) => Some(MemoryValue::Bool(*value != 0)),
            _ => None,
        },
        // `Unit.CODEC` 存成空 compound，读回来是 `Unit`。嗅探兽的 `sniff_cooldown`
        // 也是 Unit（`SNIFF_COOLDOWN`），不是整数。
        // `Unit.CODEC` writes an empty compound; reading it back yields `Unit`. The
        // sniffer's `sniff_cooldown` is a Unit too, not an int.
        MemoryType::IsInWater | MemoryType::IsPregnant | MemoryType::SniffCooldown => match raw {
            Tag::Compound(_) => Some(MemoryValue::Unit),
            _ => None,
        },
        // `GlobalPos.CODEC`：`{dimension: String, pos: IntArray[3]}`。
        // `GlobalPos.CODEC`: `{dimension: String, pos: IntArray[3]}`.
        MemoryType::Home
        | MemoryType::JobSite
        | MemoryType::PotentialJobSite
        | MemoryType::MeetingPoint
        | MemoryType::LikedNoteblockPosition => {
            let dimension = tag::string_or(raw, "dimension")?.to_owned();
            let Some(Tag::IntArray(coords)) = tag::field(raw, "pos") else {
                return None;
            };
            let [x, y, z] = coords.as_slice() else {
                return None;
            };
            Some(MemoryValue::GlobalPos(GlobalPos {
                dimension,
                pos: BlockPos::new(*x, *y, *z),
            }))
        }
        MemoryType::LastWorkedAtPoi | MemoryType::LastSlept | MemoryType::LastWoken => {
            tag::java_i64(raw).ok().map(MemoryValue::Long)
        }
        MemoryType::LikedPlayer | MemoryType::AngryAt => {
            let Tag::IntArray(words) = raw else {
                return None;
            };
            let [a, b, c, d] = words.as_slice() else {
                return None;
            };
            let mut uuid = [0; 16];
            for (index, word) in [a, b, c, d].into_iter().enumerate() {
                uuid[index * 4..index * 4 + 4].copy_from_slice(&word.to_be_bytes());
            }
            Some(MemoryValue::Uuid(uuid))
        }
        MemoryType::SnifferExploredPositions
        | MemoryType::VisitedBlockPositions
        | MemoryType::UnreachableTransportBlockPositions => {
            let Tag::List(entries) = raw else {
                return None;
            };
            let mut list = Vec::with_capacity(entries.len());
            for entry in entries {
                let dimension = tag::string_or(entry, "dimension")?.to_owned();
                let Some(Tag::IntArray(coords)) = tag::field(entry, "pos") else {
                    return None;
                };
                let [x, y, z] = coords.as_slice() else {
                    return None;
                };
                list.push(GlobalPos {
                    dimension,
                    pos: BlockPos::new(*x, *y, *z),
                });
            }
            Some(MemoryValue::GlobalPosList(list))
        }
        _ => tag::java_i32(raw).ok().map(MemoryValue::Int),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 会过期的危险记忆连同 `ttl` 往返；不能存的记忆不写。
    ///
    /// An expiring danger memory round-trips with its `ttl`; unserialisable ones are skipped.
    #[test]
    fn memories_round_trip_with_ttl() {
        let mut brain = super::super::super::armadillo::brain();
        brain.memories.set_with_ttl(
            MemoryType::DangerDetectedRecently,
            MemoryValue::Bool(true),
            42,
        );
        brain
            .memories
            .set(MemoryType::WalkTarget, MemoryValue::Unit);
        let saved = write(Some(&brain));
        let mut loaded = super::super::super::armadillo::brain();
        read(&mut loaded, &saved);
        assert_eq!(
            loaded
                .memories
                .time_until_expiry(MemoryType::DangerDetectedRecently),
            42
        );
        assert!(!loaded.memories.has(MemoryType::WalkTarget));
    }

    /// 村民带编解码器的记忆（`GlobalPos` / `Long` / `Bool` / `Int`）按官方 `Brain.Packed` 格式往返，
    /// 不带编解码器的记忆（如 `nearest_hostile`）不写盘。
    #[test]
    fn villager_serializable_memories_round_trip() {
        use super::super::{Activity, ActivityData, Brain, behavior::Kind};

        let build = || {
            let mut brain = Brain::new(
                &[],
                vec![ActivityData::sequential(
                    Activity::Core,
                    0,
                    vec![Kind::DoNothing { min: 10, max: 10 }],
                )],
            );
            for kind in [
                MemoryType::Home,
                MemoryType::JobSite,
                MemoryType::LastSlept,
                MemoryType::LastWoken,
                MemoryType::LastWorkedAtPoi,
                MemoryType::GolemDetectedRecently,
                MemoryType::ItemPickupCooldownTicks,
                MemoryType::NearestHostile,
            ] {
                brain.memories.register(kind);
            }
            brain
        };

        let mut brain = build();
        let home = GlobalPos {
            dimension: "minecraft:overworld".to_owned(),
            pos: BlockPos::new(10, 64, -20),
        };
        let job = GlobalPos {
            dimension: "minecraft:overworld".to_owned(),
            pos: BlockPos::new(14, 64, -18),
        };
        brain
            .memories
            .set(MemoryType::Home, MemoryValue::GlobalPos(home.clone()));
        brain
            .memories
            .set(MemoryType::JobSite, MemoryValue::GlobalPos(job.clone()));
        brain
            .memories
            .set(MemoryType::LastSlept, MemoryValue::Long(12_345));
        brain
            .memories
            .set(MemoryType::LastWoken, MemoryValue::Long(24_001));
        brain
            .memories
            .set(MemoryType::LastWorkedAtPoi, MemoryValue::Long(3_000));
        brain.memories.set_with_ttl(
            MemoryType::GolemDetectedRecently,
            MemoryValue::Bool(true),
            599,
        );
        brain
            .memories
            .set(MemoryType::ItemPickupCooldownTicks, MemoryValue::Int(40));
        brain
            .memories
            .set(MemoryType::NearestHostile, MemoryValue::Entity(99));

        let saved = write(Some(&brain));
        let mut loaded = build();
        read(&mut loaded, &saved);

        assert_eq!(loaded.memories.global_pos(MemoryType::Home), Some(&home));
        assert_eq!(loaded.memories.global_pos(MemoryType::JobSite), Some(&job));
        assert_eq!(loaded.memories.long(MemoryType::LastSlept), Some(12_345));
        assert_eq!(loaded.memories.long(MemoryType::LastWoken), Some(24_001));
        assert_eq!(
            loaded.memories.long(MemoryType::LastWorkedAtPoi),
            Some(3_000)
        );
        assert_eq!(
            loaded.memories.bool(MemoryType::GolemDetectedRecently),
            Some(true)
        );
        assert_eq!(
            loaded
                .memories
                .time_until_expiry(MemoryType::GolemDetectedRecently),
            599
        );
        assert_eq!(
            loaded.memories.int(MemoryType::ItemPickupCooldownTicks),
            Some(40)
        );
        assert!(!loaded.memories.has(MemoryType::NearestHostile));
    }

    /// 嗅探兽两项可序列化记忆按官方 `Brain.Packed` 格式往返：`sniffer_explored_positions`
    /// 是 `GlobalPos.CODEC.listOf()`，`sniff_cooldown` 是 `Unit.CODEC` 加 ttl；挖掘标志不写盘。
    ///
    /// The sniffer's two serialisable memories round-trip in vanilla's `Brain.Packed`
    /// format: `sniffer_explored_positions` is a `GlobalPos` list and `sniff_cooldown` a
    /// Unit with a ttl; the digging flag is not saved.
    #[test]
    fn sniffer_serializable_memories_round_trip() {
        let build = || super::super::super::sniffer::brain();
        let mut brain = build();
        let positions = vec![
            GlobalPos {
                dimension: "minecraft:overworld".to_owned(),
                pos: BlockPos::new(3, 63, -5),
            },
            GlobalPos {
                dimension: "minecraft:overworld".to_owned(),
                pos: BlockPos::new(8, 62, 2),
            },
        ];
        brain.memories.set(
            MemoryType::SnifferExploredPositions,
            MemoryValue::GlobalPosList(positions.clone()),
        );
        brain
            .memories
            .set_with_ttl(MemoryType::SniffCooldown, MemoryValue::Unit, 9600);
        brain
            .memories
            .set(MemoryType::SnifferDigging, MemoryValue::Bool(true));

        let saved = write(Some(&brain));
        let mut loaded = build();
        read(&mut loaded, &saved);

        assert_eq!(
            loaded
                .memories
                .global_pos_list(MemoryType::SnifferExploredPositions),
            Some(positions.as_slice())
        );
        assert!(loaded.memories.has(MemoryType::SniffCooldown));
        assert_eq!(
            loaded.memories.time_until_expiry(MemoryType::SniffCooldown),
            9600
        );
        assert!(!loaded.memories.has(MemoryType::SnifferDigging));
    }
}

/// 铜傀儡的两处搬运位置集合按 `GlobalPos.CODEC.listOf()` 写盘、带 `ttl` 读回。
#[test]
fn copper_golem_transport_memories_round_trip() {
    use crate::entity::mob::copper_golem;

    let mut brain = copper_golem::brain();
    let pos = GlobalPos {
        dimension: "minecraft:overworld".to_owned(),
        pos: BlockPos::new(3, 63, 0),
    };
    brain.memories.set_with_ttl(
        MemoryType::VisitedBlockPositions,
        MemoryValue::GlobalPosList(vec![pos.clone()]),
        6000,
    );
    brain.memories.set_with_ttl(
        MemoryType::UnreachableTransportBlockPositions,
        MemoryValue::GlobalPosList(vec![pos.clone()]),
        6000,
    );
    brain.memories.set(
        MemoryType::TransportItemsCooldownTicks,
        MemoryValue::Int(140),
    );
    let saved = write(Some(&brain));
    let mut loaded = copper_golem::brain();
    read(&mut loaded, &saved);
    assert_eq!(
        loaded
            .memories
            .global_pos_list(MemoryType::VisitedBlockPositions),
        Some(&[pos.clone()][..])
    );
    assert_eq!(
        loaded
            .memories
            .global_pos_list(MemoryType::UnreachableTransportBlockPositions),
        Some(&[pos][..])
    );
    assert_eq!(
        loaded
            .memories
            .time_until_expiry(MemoryType::VisitedBlockPositions),
        6000
    );
    // 无编解码器的搬运冷却不进存档。
    assert!(!loaded.memories.has(MemoryType::TransportItemsCooldownTicks));
}
