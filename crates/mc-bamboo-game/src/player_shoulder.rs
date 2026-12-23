//! 真实玩家的肩膀状态：把 [`ShoulderState`] 接到 `Player` / `Region` 上。
//!
//! Real players' shoulder state: wiring the shared [`ShoulderState`] to
//! `Player` and `Region`. The perching, removal and respawn rules themselves live
//! in `mc-bamboo-blocks`, so the oracle fake world runs the same production code.

use mc_bamboo_blocks::{
    archive::tag,
    entity::{KindPublic, mob::parrot::MOB_SOUNDS, shoulder},
};
use mc_bamboo_core::Vec3;
use mc_bamboo_data::sounds;
use mc_bamboo_nbt::Tag;
use mc_bamboo_protocol::packet::play::Sound;

use crate::{inbound::PlayerId, player::Player, region::Region, world_state::Difficulty};

/// 一次离肩要造回世界的鹦鹉：位置、NBT、主人 UUID。
struct SpawnBack {
    position: Vec3,
    tags: Vec<Tag>,
    owner: Option<[u8; 16]>,
}

/// `ServerPlayer.setEntityOnShoulder`。
pub fn set_entity_on_shoulder(player: &mut Player, tag: Tag) -> bool {
    let mut state = player.shoulder_state();
    let ok = shoulder::set_entity_on_shoulder(&mut state, tag);
    player.apply_shoulder_state(state);
    ok
}

/// `ServerPlayer.handleShoulderEntities`：先左后右叫一声；每刻推进相对倒计时；上肩 20 刻后
/// 遇到离肩判据就把两只鹦鹉放回世界。
///
/// `ServerPlayer.handleShoulderEntities`: left then right may call; advance the relative counter
/// and, after 20 ticks, respawn both parrots when a removal condition holds.
pub fn tick(region: &mut Region) {
    let carriers: Vec<PlayerId> = region
        .players
        .values()
        .filter(|player| {
            (player.shoulder.left.is_some() || player.shoulder.right.is_some()) && !player.dead
        })
        .map(|player| player.id)
        .collect();
    for id in carriers {
        for left in [true, false] {
            if rolls_a_call(region, id, left) {
                call(region, id);
            }
        }
    }
    let mut spawn_back = Vec::new();
    for player in region.players.values_mut() {
        let mut state = player.shoulder_state();
        let facts = shoulder::RemovalFacts {
            fall_distance: player.motion.fall_distance,
            in_water: player.motion.was_touching_water,
            flying: player.sync.flying,
            sleeping: player.sleep.is_some(),
            in_powder_snow: player.environment.in_powder_snow,
            hurt: false,
        };
        if let Some(removed) = shoulder::step(&mut state, facts, player.position()) {
            spawn_back.push(SpawnBack {
                position: removed.position,
                tags: removed.tags,
                owner: Some(*player.uuid.as_bytes()),
            });
        }
        player.apply_shoulder_state(state);
    }
    for batch in spawn_back {
        respawn_into(&mut region.entities, batch);
    }
}

/// `ServerPlayer.playShoulderEntityAmbientSound` 的前半：这一肩的鹦鹉没静音，两百次里抽中一次。
///
/// The first half of `ServerPlayer.playShoulderEntityAmbientSound`: the parrot on this shoulder
/// is not silent and hits a one in 200 roll.
fn rolls_a_call(region: &mut Region, id: PlayerId, left: bool) -> bool {
    let Some(player) = region.players.get_mut(&id) else {
        return false;
    };
    let parrot = if left {
        &player.shoulder.left
    } else {
        &player.shoulder.right
    };
    let Some(tag) = parrot else {
        return false;
    };
    !tag::bool_or(tag, "Silent", false)
        && player.random.next_int_bounded(200) == 0
        && tag::string_or(tag, "id") == Some("minecraft:parrot")
}

/// `playShoulderEntityAmbientSound` 抽中之后：先试 `Parrot.imitateNearbyMobs`，没学成
/// 就放 `Parrot.getAmbient`。两声都是 `level.playSound(null, …)`，本人也收，来源是玩家。学舌的
/// 取数用世界随机源，自己的叫声用玩家随机源。
///
/// `playShoulderEntityAmbientSound` once the roll hits: try
/// `Parrot.imitateNearbyMobs`, else play `Parrot.getAmbient`. Both are `level.playSound(null, …)`
/// from the player, who hears them too. Imitating draws from the level random, the parrot's own
/// call from the player's random.
fn call(region: &mut Region, id: PlayerId) {
    if let Some((sound, pitch)) = imitate(region, id) {
        play(region, id, sound, 0.7, pitch);
        return;
    }
    let peaceful = region.global.difficulty == Difficulty::Peaceful;
    let Some(player) = region.players.get_mut(&id) else {
        return;
    };
    let random = &mut player.random;
    let sound = if !peaceful && random.next_int_bounded(1000) == 0 {
        MOB_SOUNDS[random.next_int_bounded(MOB_SOUNDS.len() as i32) as usize].1
    } else {
        "minecraft:entity.parrot.ambient"
    };
    let pitch = pitch(random.next_float(), random.next_float());
    play(region, id, sound, 1.0, pitch);
}

/// `Parrot.imitateNearbyMobs`：一半的机会挑一只 20 格内的怪物，返回它的模仿音和音高。
///
/// `Parrot.imitateNearbyMobs`: half the time pick a monster within twenty blocks and return its
/// imitation and the pitch.
fn imitate(region: &Region, id: PlayerId) -> Option<(&'static str, f32)> {
    let random = region.random.source();
    if random.next_int(2) != 0 {
        return None;
    }
    let area = region
        .players
        .get(&id)?
        .bounding_box()
        .inflate(20.0, 20.0, 20.0);
    let mut candidates = Vec::new();
    region.entities.for_each_in(area, &mut |public| {
        if let KindPublic::Mob(mob) = &public.kind
            && !public.removed
            && let Some((_, sound)) = MOB_SOUNDS
                .iter()
                .find(|(name, _)| *name == mob.mob_type.name())
        {
            candidates.push((*sound, mob.silent));
        }
    });
    if candidates.is_empty() {
        return None;
    }
    let (sound, silent) = candidates[random.next_int(candidates.len() as i32) as usize];
    (!silent).then(|| (sound, pitch(random.next_float(), random.next_float())))
}

/// `Parrot.getPitch`。
fn pitch(first: f32, second: f32) -> f32 {
    (first - second) * 0.2 + 1.0
}

fn play(region: &mut Region, id: PlayerId, name: &str, volume: f32, pitch: f32) {
    let Some(at) = region.players.get(&id).map(|player| player.position()) else {
        return;
    };
    let sound = Sound {
        sound: i32::from(sounds::sound_event(name)),
        inline: None,
        source: sounds::PLAYERS,
        x: at.x,
        y: at.y,
        z: at.z,
        volume,
        pitch,
        seed: region.sound_seed_generator.source().next_long(),
    };
    crate::interaction::send_sound(region, None, &sound);
}

/// `Player.hurtServer` 一开头就调 `removeEntitiesOnShoulder()`：受伤立刻离肩，
/// 不看 `handleShoulderEntities` 的判据，也不看 20 刻锁。
///
/// `Player.hurtServer` calls `removeEntitiesOnShoulder()` first thing: being hurt
/// removes the parrots right away, bypassing the 20-tick lock.
pub fn remove_on_hurt(player: &mut Player, entities: &mut mc_bamboo_blocks::entity::Entities) {
    let mut state = player.shoulder_state();
    let facts = shoulder::RemovalFacts {
        hurt: true,
        ..shoulder::RemovalFacts::default()
    };
    let position = player.position();
    state.since = i32::MAX;
    if let Some(removed) = shoulder::step(&mut state, facts, position) {
        player.apply_shoulder_state(state);
        respawn_into(
            entities,
            SpawnBack {
                position: removed.position,
                tags: removed.tags,
                owner: Some(*player.uuid.as_bytes()),
            },
        );
    } else {
        player.apply_shoulder_state(state);
    }
}

/// `ServerPlayer.respawnEntityOnShoulder`：从 NBT 造回鹦鹉，认回主人。
fn respawn_into(entities: &mut mc_bamboo_blocks::entity::Entities, batch: SpawnBack) {
    for tag in batch.tags {
        if let Some(entity) = shoulder::respawn(&tag, batch.position, batch.owner) {
            entities.spawn(entity);
        }
    }
}
