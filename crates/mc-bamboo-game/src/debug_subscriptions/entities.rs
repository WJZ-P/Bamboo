//! 跟踪中的生物调试值。 / Debug values for tracked mobs.

use mc_bamboo_blocks::entity::{
    Entity, JavaRandom,
    mob::{
        Mob, MobType,
        bee_goals::BeeGoal,
        brain::memory::{MemoryType, MemoryValue},
        goals::Goal,
        path::Node,
    },
};
use mc_bamboo_core::BlockPos;
use mc_bamboo_protocol::codec::{
    write_block_pos, write_bool, write_f32, write_i32, write_string, write_varint,
};

use super::{Channel, DebugSubscriptions, PlayerId, Region, Target, Values};

pub(super) fn collect(
    region: &Region,
    id: PlayerId,
    channels: DebugSubscriptions,
    out: &mut Values,
) {
    use Channel::*;
    if ![Bees, Brains, Breezes, EntityPaths, GoalSelectors]
        .into_iter()
        .any(|c| channels.contains(c))
    {
        return;
    }
    for public in region.entities.iter_public() {
        let target = Target::Entity(public.uid);
        if !target.tracked(region, id) {
            continue;
        }
        let Some(entity) = region.entities.get(public.uid) else {
            continue;
        };
        let Some(mob) = entity.kind.mob() else {
            continue;
        };
        if channels.contains(GoalSelectors) {
            let mut bytes = Vec::new();
            write_varint(&mut bytes, mob.goals.goals.len() as i32);
            for wrapped in &mob.goals.goals {
                write_varint(&mut bytes, wrapped.priority);
                write_bool(&mut bytes, wrapped.running);
                let name = wrapped.goal.name_for(mob.mob_type);
                write_string(
                    &mut bytes,
                    mc_bamboo_blocks::entity::mob::goals::subclass_name(mob.mob_type, name),
                );
            }
            out.add(GoalSelectors, target, bytes);
        }
        if channels.contains(Bees) && mob.mob_type == MobType::Bee {
            out.add(Bees, target, bee(mob));
        }
        if channels.contains(EntityPaths)
            && let Some(path) = &mob.navigation.path
            && let Some(debug) = &path.debug
        {
            let mut bytes = Vec::new();
            write_bool(&mut bytes, path.reached);
            write_i32(&mut bytes, path.next_node_index as i32);
            write_block_pos(&mut bytes, path.target);
            nodes(&mut bytes, &path.nodes);
            nodes(&mut bytes, &debug.open);
            nodes(&mut bytes, &[]);
            nodes(&mut bytes, &debug.targets);
            write_f32(&mut bytes, mob.navigation.max_distance_to_waypoint);
            out.add(EntityPaths, target, bytes);
        }
        let Some(brain) = mob.brain.as_deref() else {
            continue;
        };
        if channels.contains(Breezes) && mob.mob_type == MobType::Breeze {
            let mut bytes = Vec::new();
            let enemy = brain.memories.entity(MemoryType::AttackTarget);
            write_bool(&mut bytes, enemy.is_some());
            if let Some(enemy) = enemy {
                write_varint(&mut bytes, enemy);
            }
            optional_pos(
                &mut bytes,
                brain.memories.block_pos(MemoryType::BreezeJumpTarget),
            );
            out.add(Breezes, target, bytes);
        }
        if channels.contains(Brains) {
            out.add(Brains, target, dump(region, &entity, mob, brain));
        }
    }
}

fn nodes(bytes: &mut Vec<u8>, nodes: &[Node]) {
    write_varint(bytes, nodes.len() as i32);
    for node in nodes {
        write_i32(bytes, node.x);
        write_i32(bytes, node.y);
        write_i32(bytes, node.z);
        write_f32(bytes, node.walked_distance);
        write_f32(bytes, node.cost_malus);
        write_bool(bytes, node.closed);
        write_varint(bytes, node.path_type as i32);
        write_f32(bytes, node.f);
    }
}

fn optional_pos(bytes: &mut Vec<u8>, pos: Option<BlockPos>) {
    write_bool(bytes, pos.is_some());
    if let Some(pos) = pos {
        write_block_pos(bytes, pos);
    }
}

fn bee(mob: &Mob) -> Vec<u8> {
    let mut bytes = Vec::new();
    optional_pos(&mut bytes, mob.bee.hive_pos);
    optional_pos(&mut bytes, mob.bee.saved_flower_pos);
    let mut ticks = 0;
    let mut blacklist = &[][..];
    for wrapped in &mob.goals.goals {
        match &wrapped.goal {
            Goal::Bee(BeeGoal::GoToHive(travel)) => {
                ticks = ticks.max(travel.travelling_ticks);
                blacklist = &travel.blacklist;
            }
            Goal::Bee(BeeGoal::GoToFlower(travel)) => ticks = ticks.max(travel.travelling_ticks),
            _ => {}
        }
    }
    write_varint(&mut bytes, ticks);
    write_varint(&mut bytes, blacklist.len() as i32);
    for &pos in blacklist {
        write_block_pos(&mut bytes, pos);
    }
    bytes
}

fn name(uuid: [u8; 16]) -> String {
    const FIRST: [&str; 33] = [
        "Slim", "Far", "River", "Silly", "Fat", "Thin", "Fish", "Bat", "Dark", "Oak", "Sly",
        "Bush", "Zen", "Bark", "Cry", "Slack", "Soup", "Grim", "Hook", "Dirt", "Mud", "Sad",
        "Hard", "Crook", "Sneak", "Stink", "Weird", "Fire", "Soot", "Soft", "Rough", "Cling",
        "Scar",
    ];
    const LAST: [&str; 30] = [
        "Fox", "Tail", "Jaw", "Whisper", "Twig", "Root", "Finder", "Nose", "Brow", "Blade", "Fry",
        "Seek", "Wart", "Tooth", "Foot", "Leaf", "Stone", "Fall", "Face", "Tongue", "Voice", "Lip",
        "Mouth", "Snail", "Toe", "Ear", "Hair", "Beard", "Shirt", "Fist",
    ];
    let hash = uuid
        .as_chunks::<4>()
        .0
        .iter()
        .fold(0, |v, b| v ^ i32::from_be_bytes(*b));
    let mut rng = JavaRandom::new(i64::from(hash >> 2));
    format!(
        "{}{}",
        FIRST[rng.next_int_bounded(33) as usize],
        LAST[rng.next_int_bounded(30) as usize]
    )
}

fn entity_name(entity: &Entity) -> String {
    if let Some(tag) = entity.custom_name() {
        let mut text = String::new();
        mc_bamboo_protocol::text::append_string(tag, &mut text);
        text
    } else {
        name(entity.uuid)
    }
}

fn write_list(bytes: &mut Vec<u8>, items: &[impl AsRef<str>]) {
    write_varint(bytes, items.len() as i32);
    for item in items {
        write_string(bytes, item.as_ref());
    }
}

fn dump(
    region: &Region,
    entity: &Entity,
    mob: &Mob,
    brain: &mc_bamboo_blocks::entity::mob::brain::Brain,
) -> Vec<u8> {
    let mut bytes = Vec::new();
    let time = region.global.time.0;
    let villager = (mob.mob_type == MobType::Villager).then_some(&mob.villager);
    write_string(&mut bytes, &entity_name(entity));
    let profession = villager
        .and_then(|v| mc_bamboo_data::villager::PROFESSIONS.get(v.profession as usize))
        .map_or("", |p| p.name);
    write_string(&mut bytes, profession);
    write_i32(&mut bytes, villager.map_or(0, |v| v.xp));
    write_f32(&mut bytes, mob.health);
    write_f32(
        &mut bytes,
        mob.attributes
            .value(mc_bamboo_data::registries::attribute::MAX_HEALTH) as f32,
    );
    let mut inventory = String::new();
    if let Some(v) = villager
        && !v.inventory.is_empty()
    {
        let entries: Vec<_> = (0..8)
            .filter_map(|i| {
                let stack = v.inventory.get(i);
                let item = mc_bamboo_data::items::ITEMS.get(stack.item as usize)?;
                (stack.count > 0).then(|| format!("{} {}", stack.count, item.name))
            })
            .collect();
        inventory = format!("[{}]", entries.join(", "));
    }
    write_string(&mut bytes, &inventory);
    write_bool(
        &mut bytes,
        villager.is_some()
            && brain
                .memories
                .long(MemoryType::LastSlept)
                .is_some_and(|slept| time.saturating_sub(slept) < 24000)
            && !brain.memories.has(MemoryType::GolemDetectedRecently),
    );
    write_i32(
        &mut bytes,
        if mob.mob_type == MobType::Warden {
            mob.warden.client_anger_level
        } else {
            -1
        },
    );
    write_list(&mut bytes, &brain.active_names());
    write_list(&mut bytes, &brain.running_names());
    let memories = &brain.memories;
    let mut entries = Vec::new();
    for kind in MemoryType::ALL {
        if !memories.is_registered(kind) {
            continue;
        }
        let mut text = match memories.get(kind) {
            Some(MemoryValue::Long(t)) if kind == MemoryType::HeardBellTime => {
                format!("{} ticks ago", time.saturating_sub(*t))
            }
            Some(value) => short(region, value),
            None => "-".to_owned(),
        };
        let ttl = memories.time_until_expiry(kind);
        if ttl != i64::MAX {
            text.push_str(&format!(" (ttl: {ttl})"));
        }
        let mut row = format!("{}: {text}", kind.name().trim_start_matches("minecraft:"));
        if row.encode_utf16().count() > 255 {
            row = row
                .chars()
                .scan(0, |count, ch| {
                    *count += ch.len_utf16();
                    (*count <= 252).then_some(ch)
                })
                .collect();
            row.push_str("...");
        }
        entries.push(row);
    }
    entries.sort();
    write_list(&mut bytes, &entries);
    let mut gossip = Vec::new();
    if let Some(table) = villager.and_then(|v| v.gossips.as_ref()) {
        for entry in table.unpack() {
            gossip.push(format!(
                "{}: {}: {}",
                name(entry.target),
                entry.kind.name(),
                entry.value
            ));
        }
    }
    write_list(&mut bytes, &gossip);
    use MemoryType::*;
    for kinds in [&[JobSite, Home, MeetingPoint][..], &[PotentialJobSite][..]] {
        let mut positions: Vec<_> = kinds
            .iter()
            .filter_map(|&kind| memories.global_pos(kind).map(|p| p.pos))
            .collect();
        positions.sort_unstable_by_key(|p| p.pack());
        positions.dedup();
        write_varint(&mut bytes, positions.len() as i32);
        for pos in positions {
            write_block_pos(&mut bytes, pos);
        }
    }
    bytes
}

fn short(region: &Region, value: &MemoryValue) -> String {
    let lookup = |id| {
        region
            .players
            .get(&PlayerId(id))
            .map(|p| p.name.clone())
            .or_else(|| region.entities.get(id).map(|e| entity_name(&e)))
            .unwrap_or_else(|| id.to_string())
    };
    let pos = |p: BlockPos| format!("BlockPos{{x={}, y={}, z={}}}", p.x, p.y, p.z);
    let tracker = |target: &mc_bamboo_blocks::entity::mob::brain::memory::PositionTracker| {
        use mc_bamboo_blocks::entity::mob::brain::memory::PositionTracker;
        match target {
            PositionTracker::Block { pos: p, .. } => pos(*p),
            PositionTracker::Entity { uid, .. } | PositionTracker::Item { uid, .. } => lookup(*uid),
        }
    };
    let list = |ids: &[i32]| {
        format!(
            "[{}]",
            ids.iter()
                .copied()
                .map(lookup)
                .collect::<Vec<_>>()
                .join(", ")
        )
    };
    match value {
        MemoryValue::Bool(v) => v.to_string(),
        MemoryValue::Int(v) => v.to_string(),
        MemoryValue::Long(v) => v.to_string(),
        MemoryValue::Entity(v) => lookup(*v),
        MemoryValue::Entities(ids) => list(ids),
        MemoryValue::Visible(v) => list(&v.entities),
        MemoryValue::WantedItem { uid, .. } => lookup(*uid),
        MemoryValue::Walk(v) => tracker(&v.target),
        MemoryValue::Look(v) => tracker(v),
        MemoryValue::Vec3(v) => format!("({}, {}, {})", v.x, v.y, v.z),
        MemoryValue::GlobalPosList(v) => format!(
            "[{}]",
            v.iter().map(|v| pos(v.pos)).collect::<Vec<_>>().join(", ")
        ),
        MemoryValue::Damage(v) => v
            .attacker
            .map(lookup)
            .unwrap_or_else(|| format!("DamageSource ({})", v.kind.message_id())),
        MemoryValue::Unit => "INSTANCE".to_owned(),
        MemoryValue::BlockPos(p) => pos(*p),
        MemoryValue::GlobalPos(p) => pos(p.pos),
        MemoryValue::Uuid(id) => region
            .players
            .values()
            .find(|p| p.uuid.as_bytes() == id)
            .map(|p| p.name.clone())
            .or_else(|| region.entities.uid_by_uuid(id).map(lookup))
            .unwrap_or_else(|| "-".to_owned()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn debug_names_and_bee_goal_data() {
        assert_eq!(name([0; 16]), "SlimShirt");
        assert_eq!(
            name(0xffffffffffffffff123456789abcdef0u128.to_be_bytes()),
            "SneakNose"
        );
        let mut mob = Mob::new(MobType::Bee);
        assert_eq!(bee(&mob), [0, 0, 0, 0]);
        mob.bee.hive_pos = Some(BlockPos::new(0, 15, 0));
        for goal in &mut mob.goals.goals {
            match &mut goal.goal {
                Goal::Bee(BeeGoal::GoToHive(t)) => {
                    t.travelling_ticks = 55;
                    t.blacklist.push(BlockPos::new(0, 32, 0));
                }
                Goal::Bee(BeeGoal::GoToFlower(t)) => t.travelling_ticks = 130,
                _ => {}
            }
        }
        assert_eq!(
            bee(&mob),
            [
                1, 0, 0, 0, 0, 0, 0, 0, 15, 0, 130, 1, 1, 0, 0, 0, 0, 0, 0, 0, 32
            ]
        );
    }
}
