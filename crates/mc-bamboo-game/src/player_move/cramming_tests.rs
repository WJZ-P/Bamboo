//! 玩家的挤压伤害（`LivingEntity.pushEntities` 的 `max_entity_cramming`）。
//!
//! Cramming damage to players (`max_entity_cramming` in `LivingEntity.pushEntities`).

use mc_bamboo_blocks::entity::{Entity, EntityUid};
use mc_bamboo_core::{ChunkPos, Vec3};
use mc_bamboo_protocol::packet::play::{ClientInformation, GameMode};
use mc_bamboo_world::{column::ChunkColumn, store::ChunkStore};
use uuid::Uuid;

use crate::{inbound::PlayerId, player::Player, region::Region};

const SPOT: Vec3 = Vec3::new(8.0, -60.0, 8.0);

/// 超平坦上 `players` 名玩家和 `cows` 头牛都站在 [`SPOT`]，挤压上限 24。
///
/// Flat ground with `players` players and `cows` cows all standing at [`SPOT`], cramming 24.
fn pit(players: i32, cows: usize) -> (Region, Vec<EntityUid>) {
    let mut region = Region::new(2, 20, false);
    region.chunks = ChunkStore::loaded();
    region
        .chunks
        .load(ChunkPos::new(0, 0), Box::new(ChunkColumn::from_template()));
    region.chunks.finish_light_updates();
    region.tick_levels.disable();
    region.global.block_rules.max_entity_cramming = 24;
    region.global.ticking.runs_normally = true;
    for id in 1..=players {
        let mut player = Player::new(
            PlayerId(id),
            Uuid::from_u128(id as u128),
            format!("Pit{id}"),
            GameMode::Survival,
            ClientInformation::default(),
            SPOT,
        );
        player.motion.mark_loaded();
        // 站着不动的玩家不推人（`check_push` 为假）。
        // Players standing still push nobody (`check_push` false).
        player.motion.tick_count = 10;
        player.motion.travel_active = false;
        region.insert_player(player);
    }
    let cows = (0..cows)
        .map(|_| region.entities.spawn(Entity::cow(SPOT)))
        .collect();
    (region, cows)
}

/// 跑 60 刻，1 号玩家有没有掉血（一次 6 点）。
///
/// Whether player 1 is hurt (6 at a time) within 60 ticks.
fn hurt(region: &mut Region) -> bool {
    for _ in 0..60 {
        super::finish_tick(region);
        let health = region.players[&PlayerId(1)].health.health;
        if health < 20.0 {
            assert_eq!(health, 14.0);
            return true;
        }
    }
    false
}

#[test]
fn a_player_in_a_pit_of_animals_is_crushed() {
    assert!(hurt(&mut pit(1, 24).0));
    assert!(!hurt(&mut pit(1, 23).0), "不够上限");
}

#[test]
fn other_players_count_even_when_everyone_stands_still() {
    assert!(hurt(&mut pit(25, 0).0));
    assert!(!hurt(&mut pit(24, 0).0));
    assert!(hurt(&mut pit(13, 12).0), "玩家和生物合起来算");
}

#[test]
fn riders_do_not_count() {
    let (mut region, cows) = pit(1, 24);
    let mount = region
        .entities
        .spawn(Entity::cow(Vec3::new(3.0, -60.0, 3.0)));
    region
        .entities
        .with_mut(cows[0], |cow| cow.vehicle = Some(mount));
    assert!(!hurt(&mut region));
}

#[test]
fn players_who_cannot_be_pushed_do_not_count() {
    let (mut region, _) = pit(25, 0);
    region.players.get_mut(&PlayerId(2)).unwrap().game_mode = GameMode::Spectator;
    assert!(!hurt(&mut region));
}

#[test]
fn the_rule_the_game_mode_and_the_freeze_turn_it_off() {
    let (mut region, _) = pit(1, 24);
    region.global.block_rules.max_entity_cramming = 0;
    assert!(!hurt(&mut region));
    let (mut region, _) = pit(1, 24);
    region.players.get_mut(&PlayerId(1)).unwrap().game_mode = GameMode::Creative;
    assert!(!hurt(&mut region));
    let (mut region, _) = pit(1, 24);
    region.global.ticking.runs_normally = false;
    assert!(!hurt(&mut region));
}

#[test]
fn the_push_cap_does_not_hide_the_crowd() {
    let (mut region, _) = pit(1, 24);
    region.max_entity_collisions = 8;
    assert!(hurt(&mut region));
    let (mut region, _) = pit(1, 23);
    region.max_entity_collisions = 8;
    assert!(!hurt(&mut region));
}

/// 官方 `LivingEntity.isPushable`：抓着梯子的人不会被别人挤走，自己推别人时也不动。
///
/// Vanilla `LivingEntity.isPushable`: nobody shoves a player off a ladder, and pushing others
/// does not move them either.
#[test]
fn players_on_ladders_are_not_pushed() {
    use mc_bamboo_core::BlockPos;
    use mc_bamboo_data::blocks;

    // 1 号推 2 号。返回两人的水平速度变没变。
    // Player 1 pushes player 2. Returns whether each one's horizontal motion changed.
    let push = |ladders: &[i32]| {
        let (mut region, _) = pit(2, 0);
        // 两人相距 0.4 格，脚在相邻的两格里。
        // The two are 0.4 blocks apart with their feet in neighbouring blocks.
        let spots = [
            SPOT.add(Vec3::new(-0.2, 0.0, 0.5)),
            SPOT.add(Vec3::new(0.2, 0.0, 0.5)),
        ];
        for (id, spot) in (1..).zip(spots) {
            super::place_player(&mut region, PlayerId(id), spot);
            if ladders.contains(&id) {
                region
                    .chunks
                    .set_block(BlockPos::containing(spot), blocks::LADDER);
            }
        }
        super::push_entities(&mut region, PlayerId(1), spots[0], true);
        [1, 2].map(|id| region.players[&PlayerId(id)].motion.delta.x != 0.0)
    };
    assert_eq!(push(&[]), [true, true]);
    assert_eq!(push(&[1]), [false, true]);
    assert_eq!(push(&[2]), [false, false]);
    assert_eq!(push(&[1, 2]), [false, false]);
}
