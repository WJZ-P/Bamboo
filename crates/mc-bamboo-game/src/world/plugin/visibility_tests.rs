use crate::{
    inbound::PlayerId,
    plugin::{handle, scoped},
    world::tests::{Harness, frames_with_id},
};
use bamboo_plugin::{Plugin, Registrar, Status, abi};
use mc_bamboo_blocks::entity::Entity;
use mc_bamboo_data::packets::play::clientbound;
use mc_bamboo_plugin::Context;
use mc_bamboo_protocol::codec::Reader;

struct Fixture;
impl Plugin for Fixture {
    fn on_load(_: &Registrar) -> Result<Self, Status> {
        Ok(Self)
    }
    fn on_enable(&self) -> Status {
        Status::OK
    }
    fn on_disable(&self) -> Status {
        Status::OK
    }
}
bamboo_plugin::export_plugin!(Fixture, static_when = test);

#[test]
fn visibility_changes_pairings_without_movement_and_sends_actual_packets() {
    let mut h = Harness::new(2);
    super::install_fixture(&mut h, bamboo_plugin_v1);
    let a = h.join_and_settle("Alice");
    let b = h.join_and_settle("Bob");
    let c = h.join_and_settle("Chris");
    let mut pos = h.player(&b).position();
    pos.x += 2.;
    let mut cow = Entity::cow(pos);
    cow.kind.mob_mut().unwrap().no_ai = true;
    let id = h.spawn_entity(cow);
    for _ in 0..4 {
        h.tick()
    }
    let viewer = handle(a.id);
    let target = abi::DataTarget::player(handle(b.id));
    let mob = abi::DataTarget::entity(handle(PlayerId(id)));
    assert!(h.player(&b).sync.seen_by().contains(&a.id));
    a.discard_frames();
    c.discard_frames();
    scoped(h.region(), |_, ctx, _| {
        ctx.hide_from(0, viewer, target).unwrap();
        ctx.hide_from(0, viewer, mob).unwrap();
        assert_eq!(ctx.hidden_count(0, viewer), Ok(2));
        assert!(ctx.is_hidden_by_me(0, viewer, mob).unwrap());
        assert!(ctx.is_hidden_from(0, viewer, target).unwrap());
        assert_eq!(
            ctx.hide_from(0, viewer, abi::DataTarget::player(viewer)),
            Err(Status::INVALID)
        );
    })
    .unwrap();
    h.tick();
    let mut gone = Vec::new();
    for f in frames_with_id(&a.take_frames(), clientbound::REMOVE_ENTITIES) {
        let mut reader = Reader::new(&f.body);
        for _ in 0..reader.varint().unwrap() {
            gone.push(reader.varint().unwrap());
        }
    }
    assert!(
        gone.contains(&b.id.0) && gone.contains(&id),
        "removed {gone:?}"
    );
    assert!(!h.player(&b).sync.seen_by().contains(&a.id));
    assert!(h.player(&b).sync.seen_by().contains(&c.id));
    assert!(frames_with_id(&c.take_frames(), clientbound::REMOVE_ENTITIES).is_empty());
    scoped(h.region(), |_, ctx, _| {
        ctx.show_to(0, viewer, target).unwrap();
        assert_eq!(ctx.clear_hidden(0, viewer), Ok(1));
    })
    .unwrap();
    h.tick();
    let added: Vec<_> = frames_with_id(&a.take_frames(), clientbound::ADD_ENTITY)
        .iter()
        .map(|f| Reader::new(&f.body).varint().unwrap())
        .collect();
    assert!(
        added.contains(&b.id.0) && added.contains(&id),
        "added {added:?}"
    );
    h.shut_down();
}
