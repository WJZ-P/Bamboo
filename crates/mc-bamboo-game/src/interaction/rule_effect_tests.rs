//! 规则在世界里的效果：`global_sound_events`（`ServerLevel.globalLevelEvent` 的两条分支）、
//! `tnt_explosion_drop_decay`（`ServerLevel.explode` 的 `TNT` 分支）和配置项
//! `max-chained-neighbor-updates`。
//!
//! Rules acting on the world: `global_sound_events` (both branches of
//! `ServerLevel.globalLevelEvent`), `tnt_explosion_drop_decay` (the `TNT` branch of
//! `ServerLevel.explode`) and the `max-chained-neighbor-updates` setting.

use std::sync::{Arc, Mutex};

use mc_bamboo_core::{BlockPos, Vec3};
use mc_bamboo_data::gamerules;
use mc_bamboo_protocol::packet::play::{ClientInformation, GameMode, LevelEvent};

use crate::{
    inbound::{PlayerId, PlayerSink},
    links::encode_frames,
    outgoing::Outgoing,
    player::Player,
    region::Region,
};

#[derive(Clone, Default)]
struct Capture(Arc<Mutex<Vec<u8>>>);

impl PlayerSink for Capture {
    fn send(&mut self, frames: Outgoing) -> bool {
        self.0.lock().unwrap().extend(frames.to_raw_bytes());
        true
    }

    fn close(&mut self) {}
}

fn region_with(players: &[(i32, Vec3)], global: bool) -> (Region, Vec<Capture>) {
    let mut region = Region::new(2, 20, false);
    if !global {
        let _ =
            Arc::make_mut(&mut region.global.rules).assign(gamerules::GLOBAL_SOUND_EVENTS, "false");
    }
    let mut captures = Vec::new();
    for &(id, at) in players {
        let id = PlayerId(id);
        region.insert_player(Player::new(
            id,
            uuid::Uuid::from_u128(id.0 as u128),
            format!("P{}", id.0),
            GameMode::Survival,
            ClientInformation::default(),
            at,
        ));
        let capture = Capture::default();
        region.links.add(id, Box::new(capture.clone()));
        captures.push(capture);
    }
    (region, captures)
}

fn event(pos: BlockPos, global: bool) -> Vec<u8> {
    encode_frames(&LevelEvent {
        event: 1023,
        pos,
        data: 0,
        global,
    })
}

/// 规则开着：所有人收到 `global=true`；32 格内是方块中心所在格，远的在朝声源 32 格处。
/// 规则关着：退成 64 格内的普通等级事件，远处的人收不到。
/// Rule on: everyone gets `global=true`; within 32 blocks at the source block, farther away
/// 32 blocks towards it. Rule off: a plain level event within 64 blocks, so the far player
/// gets nothing.
#[test]
fn global_sound_events_switches_between_the_two_branches() {
    let source = BlockPos::new(0, 64, 0);
    let near = Vec3::new(10.5, 64.0, 0.5);
    let far = Vec3::new(200.5, 64.0, 0.5);
    let (mut region, captures) = region_with(&[(1, near), (2, far)], true);
    super::send_global_level_event(&mut region, 1023, source, 0);
    region.links.flush();
    assert_eq!(*captures[0].0.lock().unwrap(), event(source, true));
    let center = Vec3::new(0.5, 64.5, 0.5);
    let toward = far.add(center.subtract(far).normalize().scale(32.0));
    let far_event = event(BlockPos::containing(toward), true);
    assert_eq!(*captures[1].0.lock().unwrap(), far_event);
    // 改坏确认：远处的人不是收到原位置。 / Break check: not the original position.
    assert_ne!(far_event, event(source, true));

    let (mut other, remote) = region_with(&[(1, near), (3, far), (4, far)], true);
    other.players.get_mut(&PlayerId(4)).unwrap().dim = mc_bamboo_core::DimId::Nether;
    assert_eq!(region.pending_global_sounds.len(), 1);
    region.pending_global_sounds[0](&mut other);
    other.links.flush();
    assert!(remote[0].0.lock().unwrap().is_empty());
    assert_eq!(*remote[1].0.lock().unwrap(), far_event);
    assert_eq!(
        *remote[2].0.lock().unwrap(),
        event(BlockPos::containing(far), true)
    );

    let (mut region, captures) = region_with(&[(1, near), (2, far)], false);
    super::send_global_level_event(&mut region, 1023, source, 0);
    region.links.flush();
    assert_eq!(*captures[0].0.lock().unwrap(), event(source, false));
    assert!(captures[1].0.lock().unwrap().is_empty());
    assert!(region.pending_global_sounds.is_empty());
}

/// 一块 9×9×5 的泥土里炸一颗 TNT，数掉出来的泥土总数（物品实体可能合并，数量照加）。
/// Blows up a TNT inside a 9×9×5 dirt block and counts the dirt dropped (item entities may
/// merge; their counts are summed).
fn tnt_dirt(decay: bool) -> i32 {
    use mc_bamboo_blocks::entity::{EntityPublic, KindPublic};
    let mut region = Region::new(2, 20, false);
    region.use_infinite_flat_chunks();
    if decay {
        let _ = Arc::make_mut(&mut region.global.rules)
            .assign(gamerules::TNT_EXPLOSION_DROP_DECAY, "true");
        region.global.block_rules = region.global.rules.block_snapshot();
    }
    for x in -4..=4 {
        for y in 60..=64 {
            for z in -4..=4 {
                region
                    .chunks
                    .set_block(BlockPos::new(x, y, z), mc_bamboo_data::blocks::DIRT);
            }
        }
    }
    let center = Vec3::new(0.5, 62.0, 0.5);
    {
        let (mut level, ticks) = region.block_level();
        let mut world = mc_bamboo_blocks::World::new(&mut level, ticks);
        world.explode_tnt(
            center,
            4.0,
            Box::new(EntityPublic {
                base_name: None,
                passengers: Default::default(),
                uuid: [0; 16],
                uid: 99,
                kind: KindPublic::Tnt { fuse: 0 },
                position: center,
                known_speed: Default::default(),
                delta: Vec3::default(),
                on_ground: false,
                yaw: 0.0,
                removed: false,
                precise: false,
                sync_position: false,
                outside_sync: Default::default(),
                shared_burning: false,
                ticks_frozen: 0,
                vehicle: None,
                boarding_cooldown: 0,
            }),
            None,
        );
    }
    region
        .entities
        .iter_public()
        .filter_map(|public| match &public.kind {
            KindPublic::Item { stack, .. } if stack.item == mc_bamboo_data::items::DIRT => {
                Some(stack.count)
            }
            _ => None,
        })
        .sum()
}

/// `tnt_explosion_drop_decay`：缺省关着，每块炸掉的泥土都掉落；开着时 `survives_explosion`
/// 按 1/半径 取数，掉得少得多。
/// `tnt_explosion_drop_decay`: off by default, every blown dirt block drops; on, the
/// `survives_explosion` check rolls 1/radius and far fewer drop.
#[test]
fn tnt_explosion_drop_decay_thins_the_drops() {
    let full = tnt_dirt(false);
    let decayed = tnt_dirt(true);
    assert!(full > 20, "{full}");
    assert!(decayed * 2 < full, "{decayed} vs {full}");
}

#[test]
fn creaking_trail_reaches_distant_players_but_excludes_the_boundary() {
    for (x, expected) in [(511.5, true), (512.5, false)] {
        let (mut region, captures) = region_with(&[(1, Vec3::new(x, 64.5, 0.5))], true);
        super::send_effects(
            &mut region,
            None,
            &[mc_bamboo_blocks::Effect::TrailParticle {
                forced: true,
                position: Vec3::new(0.5, 64.5, 0.5),
                target: Vec3::default(),
                color: 6_250_335,
                duration: 10,
            }],
        );
        region.links.flush();
        assert_eq!(!captures[0].0.lock().unwrap().is_empty(), expected);
    }
}

#[test]
fn particle_range_uses_the_center_of_the_players_block() {
    use mc_bamboo_blocks::Effect;
    use mc_bamboo_data::registries::particle_type;
    for (x, particle_x, reaches_player) in [
        (32.99, 0.75, true),
        (-31.01, 0.75, false),
        (32.01, 0.5, false),
        (31.99, 0.5, true),
    ] {
        let (mut region, captures) = region_with(&[(1, Vec3::new(x, 64.5, 0.5))], true);
        let position = Vec3::new(particle_x, 64.5, 0.5);
        let offset = Vec3::default();
        for effect in [
            Effect::Particles {
                particle: particle_type::SNOWFLAKE,
                position,
                offset,
                speed: 0.0,
                count: 1,
            },
            Effect::BlockParticles {
                particle: particle_type::BLOCK,
                state: mc_bamboo_blocks::BlockState(mc_bamboo_data::blocks::STONE),
                position,
                offset,
                speed: 0.0,
                count: 1,
            },
            Effect::TrailParticle {
                forced: false,
                position,
                target: position,
                color: 0,
                duration: 10,
            },
        ] {
            super::send_effects(&mut region, None, &[effect]);
            region.links.flush();
            let frames = std::mem::take(&mut *captures[0].0.lock().unwrap());
            assert_eq!(
                !frames.is_empty(),
                reaches_player,
                "viewer x={x}, particle x={particle_x}"
            );
        }
    }
}

/// `max-chained-neighbor-updates` 经 `GlobalView` 的配置到岛上的方块世界：上限 0 时放红石块的
/// 那一次邻居更新就被跳过，旁边的红石灯不亮；默认上限点亮它。
///
/// `max-chained-neighbor-updates` reaches the island's block world through the
/// `GlobalView` properties: with a limit of 0 the one neighbor update of placing a redstone
/// block is skipped and the lamp beside it stays off; the default limit lights it.
#[test]
fn the_configured_neighbor_update_limit_reaches_block_logic() {
    use mc_bamboo_blocks::BlockState;
    use mc_bamboo_data::blocks;
    for (limit, lit) in [(None, true), (Some(0), false)] {
        let mut region = Region::new(2, 20, false);
        region.use_infinite_flat_chunks();
        if let Some(limit) = limit {
            region.global.properties.max_chained_neighbor_updates = limit;
        }
        let lamp = BlockPos::new(1, 64, 0);
        region.chunks.set_block(lamp, blocks::REDSTONE_LAMP);
        {
            let (mut level, ticks) = region.block_level();
            let mut world = mc_bamboo_blocks::World::new(&mut level, ticks);
            world.set_block_and_update(BlockPos::new(0, 64, 0), BlockState(blocks::REDSTONE_BLOCK));
        }
        let state = BlockState(region.chunks.block(lamp).expect("灯在"));
        assert_eq!(
            state.get(mc_bamboo_blocks::state::LIT),
            lit,
            "limit {limit:?}"
        );
    }
}

/// 包里定义的内联音效：声音包的 Holder 写 0 再写标识符和固定听距（官方 `ByteBufCodecs.holder`、
/// `SoundEvent.DIRECT_STREAM_CODEC`），听距按固定值算，超出的玩家收不到。
///
/// A pack's inline sound: the sound packet's holder writes 0, the identifier and the fixed range
/// (official `ByteBufCodecs.holder` and `SoundEvent.DIRECT_STREAM_CODEC`); hearing uses the fixed
/// range, so players beyond it receive nothing.
#[test]
fn an_inline_sound_writes_its_identifier_and_fixed_range() {
    use mc_bamboo_blocks::Effect;
    let (mut region, captures) = region_with(
        &[
            (1, Vec3::new(4.5, 64.0, 0.5)),
            (2, Vec3::new(20.5, 64.0, 0.5)),
        ],
        true,
    );
    super::send_effects(
        &mut region,
        None,
        &[Effect::InlineSound {
            except_initiator: false,
            id: "probe:chime".to_owned(),
            range: Some(8.0),
            source: mc_bamboo_data::sounds::PLAYERS,
            position: Vec3::new(0.5, 64.0, 0.5),
            volume: 1.0,
            pitch: 1.0,
        }],
    );
    region.links.flush();
    let near = std::mem::take(&mut *captures[0].0.lock().unwrap());
    let far = std::mem::take(&mut *captures[1].0.lock().unwrap());
    assert!(
        far.is_empty(),
        "the fixed range of 8 keeps the far player out"
    );
    let mut holder = vec![0x00, 0x0b];
    holder.extend_from_slice(b"probe:chime");
    holder.push(0x01);
    holder.extend_from_slice(&8.0_f32.to_be_bytes());
    assert!(
        near.windows(holder.len())
            .any(|window| window == holder.as_slice()),
        "the packet carries the inline holder"
    );
}
