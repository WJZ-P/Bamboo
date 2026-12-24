//! `Entity.interact` 的剪刀那一支（`shearOffAllLeashConnections`）：对着牵着动物的玩家、被牵着的
//! 动物和拴绳结右键，绳子断开掉拴绳、扣一点耐久、在那一格放剪刀声。
//!
//! The shears branch of `Entity.interact` (`shearOffAllLeashConnections`): right-clicking a
//! player holding animals, a leashed animal or a leash knot cuts the leads, drops them, costs one
//! durability and plays the snip in that block.

use mc_bamboo_blocks::entity::{
    Entity, KindPublic,
    mob::leash::{self, LeashDelayed},
};
use mc_bamboo_core::{BlockPos, Hand, Vec3};
use mc_bamboo_data::{blocks, items, sounds};
use mc_bamboo_protocol::{
    codec::Reader,
    item::ItemStack,
    packet::play::{GameMode, PlayRequest},
};

use super::*;
use crate::{interaction::on_interact_entity, region::Region};

/// 单岛齐步和两个工作线程的多岛。
///
/// One lockstep island, and several islands on two worker threads.
fn servers() -> [Harness; 2] {
    [
        Harness::new_loaded_with_drive(2, crate::island::IslandDrive::Lockstep),
        Harness::new_islands(2, 2),
    ]
}

fn region_of<'a>(server: &'a mut Harness, client: &Client) -> &'a mut Region {
    let islands = &mut server.world.islands;
    let island = islands.island_of_player(client.id).expect("on an island");
    &mut islands.get_mut(island).expect("in the table").region
}

/// 拿剪刀的人和站在旁边牵绳的人。
///
/// The one with the shears and the one standing beside, holding the leads.
fn pair(server: &mut Harness, held: i32) -> (Client, Client) {
    let cutter = server.join_and_settle("Cutter");
    let holder = server.join_and_settle("Holder");
    let region = region_of(server, &cutter);
    let player = region.players.get_mut(&cutter.id).unwrap();
    player.game_mode = GameMode::Survival;
    player.inventory.slots[36] = ItemStack::new(held, 1);
    assert!(region.players.contains_key(&holder.id));
    (cutter, holder)
}

fn cow(server: &mut Harness, client: &Client, holder: i32, by: LeashDelayed, offset: f64) -> i32 {
    let region = region_of(server, client);
    let at = region.players[&client.id].position();
    let id = region
        .entities
        .spawn(Entity::cow(Vec3::new(at.x + offset, at.y, at.z + 1.0)));
    region.entities.with_mut(id, |entity| {
        let mob = entity.kind.mob_mut().unwrap();
        mob.no_ai = true;
        leash::set_leashed_to(mob, holder, by);
    });
    id
}

fn click(server: &mut Harness, client: &Client, entity_id: i32) {
    server.request(
        client,
        PlayRequest::Interact {
            entity_id,
            hand: Hand::Main,
            location: Vec3::default(),
            using_secondary_action: false,
        },
    );
    server.tick();
}

fn leashed(server: &mut Harness, client: &Client, cow: i32) -> bool {
    let region = region_of(server, client);
    let cow = region.entities.get(cow).expect("a cow");
    cow.kind.mob().is_some_and(leash::is_leashed)
}

fn leads(server: &mut Harness, client: &Client) -> usize {
    let entities = &region_of(server, client).entities;
    entities
        .ids()
        .into_iter()
        .filter(|&id| {
            entities.public_at(id).is_some_and(
                |row| matches!(&row.kind, KindPublic::Item { stack, .. } if stack.item == items::LEAD),
            )
        })
        .count()
}

fn wear(server: &mut Harness, client: &Client) -> i32 {
    let stack = &region_of(server, client).players[&client.id]
        .inventory
        .slots[36];
    mc_bamboo_blocks::durability::damage_of(stack).unwrap_or(0)
}

/// 听到的剪刀声：音源和位置（方块坐标的八分之一格）。
///
/// The snips heard: the source and the position in eighths of a block.
fn snips(client: &Client) -> Vec<(i32, [i32; 3])> {
    let snip = i32::from(sounds::sound_event("minecraft:item.shears.snip"));
    frames_with_id(&client.take_frames(), clientbound::SOUND)
        .into_iter()
        .filter_map(|frame| {
            let mut reader = Reader::new(&frame.body);
            (reader.varint().unwrap() - 1 == snip).then(|| {
                let source = reader.varint().unwrap();
                (source, [(); 3].map(|()| reader.i32().unwrap()))
            })
        })
        .collect()
}

fn block_center(at: Vec3) -> [i32; 3] {
    let pos = BlockPos::containing(at);
    [pos.x, pos.y, pos.z].map(|axis| axis * 8 + 4)
}

#[test]
fn shears_on_a_player_cut_every_lead_they_hold() {
    for mut server in servers() {
        let (cutter, holder) = pair(&mut server, items::SHEARS);
        let uuid = *region_of(&mut server, &holder).players[&holder.id]
            .uuid
            .as_bytes();
        let cows = [1.0, 2.0].map(|offset| {
            cow(
                &mut server,
                &holder,
                holder.id.0,
                LeashDelayed::Entity(uuid),
                offset,
            )
        });
        // 拿剪刀的人自己牵的那头不归他剪。
        // The cow held by the one with the shears is not cut.
        let own_uuid = *region_of(&mut server, &cutter).players[&cutter.id]
            .uuid
            .as_bytes();
        let own = cow(
            &mut server,
            &cutter,
            cutter.id.0,
            LeashDelayed::Entity(own_uuid),
            3.0,
        );
        server.tick();
        cutter.take_frames();
        holder.take_frames();

        let at = region_of(&mut server, &holder).players[&holder.id].position();
        click(&mut server, &cutter, holder.id.0);
        for id in cows {
            assert!(!leashed(&mut server, &cutter, id));
        }
        assert!(leashed(&mut server, &cutter, own));
        assert_eq!(leads(&mut server, &cutter), 2);
        assert_eq!(wear(&mut server, &cutter), 1);
        let heard = vec![(i32::from(sounds::PLAYERS.id()), block_center(at))];
        assert_eq!(snips(&cutter), heard);
        let frames = holder.take_frames();
        assert_eq!(
            frames_with_id(&frames, clientbound::SWING_ANIMATION).len(),
            1
        );
        assert!(sound_ids(&frames).contains(&i32::from(sounds::sound_event(
            "minecraft:item.shears.snip"
        ))));

        // 再点一次没有绳子可剪，什么也不发生。
        // Clicking again finds nothing to cut and does nothing.
        click(&mut server, &cutter, holder.id.0);
        assert_eq!(leads(&mut server, &cutter), 2);
        assert_eq!(wear(&mut server, &cutter), 1);
        assert_eq!(snips(&cutter), []);
    }
}

#[test]
fn only_shears_within_reach_cut_a_players_leads() {
    for case in ["stick", "far", "spectator"] {
        for mut server in servers() {
            let held = if case == "stick" {
                items::STICK
            } else {
                items::SHEARS
            };
            let (cutter, holder) = pair(&mut server, held);
            let region = region_of(&mut server, &holder);
            let uuid = *region.players[&holder.id].uuid.as_bytes();
            let cow = cow(
                &mut server,
                &holder,
                holder.id.0,
                LeashDelayed::Entity(uuid),
                1.0,
            );
            let region = region_of(&mut server, &cutter);
            let player = region.players.get_mut(&cutter.id).unwrap();
            if case == "spectator" {
                player.game_mode = GameMode::Spectator;
            }
            if case == "far" {
                let at = player.position();
                region.move_player(cutter.id, Vec3::new(at.x + 12.0, at.y, at.z));
            }
            on_interact_entity(region, cutter.id, holder.id.0, Hand::Main, false);
            assert!(leashed(&mut server, &cutter, cow), "{case}");
            assert_eq!(leads(&mut server, &cutter), 0, "{case}");
        }
    }
}

/// 被牵的动物、拴绳结：声音也在那一格、按玩家的音源放。
///
/// A leashed animal and a knot: the snip also plays in their block with the player's source.
#[test]
fn shears_on_a_leashed_cow_or_a_knot_are_heard() {
    for on_knot in [false, true] {
        for mut server in servers() {
            let (cutter, _holder) = pair(&mut server, items::SHEARS);
            let region = region_of(&mut server, &cutter);
            let at = region.players[&cutter.id].position();
            let fence = BlockPos::containing(at).offset(2, 0, 0);
            region.chunks.set_block(fence, blocks::OAK_FENCE);
            let knot = region.entities.spawn(Entity::leash_knot(fence));
            let cow = cow(&mut server, &cutter, knot, LeashDelayed::Knot(fence), 1.0);
            server.tick();
            let region = region_of(&mut server, &cutter);
            let target = if on_knot { knot } else { cow };
            let at = region.entities.public_at(target).unwrap().position;
            cutter.take_frames();
            click(&mut server, &cutter, target);
            assert!(!leashed(&mut server, &cutter, cow));
            assert_eq!(leads(&mut server, &cutter), 1);
            assert_eq!(wear(&mut server, &cutter), 1);
            assert_eq!(
                snips(&cutter),
                [(i32::from(sounds::PLAYERS.id()), block_center(at))],
                "knot: {on_knot}"
            );
            let region = region_of(&mut server, &cutter);
            assert!(region.entities.get(knot).is_none_or(|knot| knot.removed));
        }
    }
}
