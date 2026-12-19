use super::super::tests::Harness;
use super::*;
use bamboo_plugin::{Api, Event, EventData, Plugin, Registrar, Status, abi};
use mc_bamboo_blocks::{
    BlockState,
    entity::{
        Entity,
        mob::{MobType, leash},
    },
    state::LEVEL_CAULDRON,
};
use mc_bamboo_core::{BlockPos, Direction, Hand, Vec3};
use mc_bamboo_data::{blocks, items};
use mc_bamboo_protocol::item::ItemStack;
use std::sync::Mutex;

struct Listener(Api);
static SEEN: Mutex<Vec<(u16, i32, u64, u64)>> = Mutex::new(Vec::new());
impl Plugin for Listener {
    fn on_load(reg: &Registrar) -> Result<Self, Status> {
        for k in [abi::BUCKET_FILL, abi::BUCKET_EMPTY] {
            reg.event(k, abi::NORMAL, false, u64::from(k))?;
        }
        Ok(Self(reg.api()))
    }
    fn on_enable(&self) -> Status {
        Status::OK
    }
    fn on_disable(&self) -> Status {
        Status::OK
    }
    fn on_event(&self, event: &mut Event<'_>, user: u64) -> Result<(), Status> {
        let (pos, dim, item, old, new) = match event.data {
            EventData::BucketFill(e) => (e.pos, e.dimension, e.item, e.previous, e.proposed),
            EventData::BucketEmpty(e) => (e.pos, e.dimension, e.item, e.previous, e.proposed),
            _ => return Err(Status::INVALID),
        };
        assert_eq!(self.0.read_block(dim, pos)?, old);
        assert_eq!(
            self.0.inventory_slot(event.player, 0).err(),
            Some(Status::UNAVAILABLE)
        );
        SEEN.lock().unwrap().push((user as u16, item, old, new));
        event.set_cancelled(true);
        Ok(())
    }
}
bamboo_plugin::export_plugin!(Listener, static_when = test);

#[test]
fn cauldrons_and_mob_buckets_check_the_exchange_before_writing() {
    for threads in [0, 2] {
        let mut h = Harness::new_islands(2, threads);
        if let Some(s) = h.world.plugins.take() {
            s.hooks.disable();
            h.world.master.global.plugin_timers = Default::default();
        }
        let mut loader = mc_bamboo_plugin::Loader::default();
        unsafe {
            loader
                .register("buckets", std::path::Path::new("."), bamboo_plugin_v1())
                .unwrap();
        }
        h.world.install_plugins(loader.freeze().unwrap(), true);
        let c = h.join_and_settle("Guest");
        let pos = BlockPos::containing(h.player(&c).position()).offset(1, 0, 0);
        let full = BlockState(blocks::WATER_CAULDRON).with(LEVEL_CAULDRON, 3).0;
        for (old, item, new, kind) in [
            (full, items::BUCKET, blocks::CAULDRON, abi::BUCKET_FILL),
            (
                blocks::CAULDRON,
                items::WATER_BUCKET,
                full,
                abi::BUCKET_EMPTY,
            ),
        ] {
            let r = h.player_region(&c);
            r.chunks.set_block(pos, old);
            let player = r.players.get_mut(&c.id).unwrap();
            player.inventory.slots[36] = ItemStack::new(item, 1);
            // The cauldron handles these exchanges before the item cooldown gate.
            player.cooldowns.add(item, None, 1);
            h.request(
                &c,
                PlayRequest::UseItemOn {
                    hand: Hand::Main,
                    pos,
                    face: Direction::Up,
                    cursor: (0.5, 1.0, 0.5),
                    inside: false,
                    world_border_hit: false,
                    sequence: 1,
                },
            );
            h.tick();
            assert_eq!(h.player_region(&c).chunks.block(pos), Some(old));
            assert_eq!(h.player(&c).inventory.held(Hand::Main).item, item);
            assert_eq!(
                std::mem::take(&mut *SEEN.lock().unwrap()),
                [(kind, item, u64::from(old), u64::from(new))]
            );
        }
        // Placing powder snow uses the item's own useOn: no pending write or
        // bucket callback should be produced for a stack still on cooldown.
        let r = h.player_region(&c);
        r.chunks.set_block(pos, blocks::AIR);
        let player = r.players.get_mut(&c.id).unwrap();
        player.inventory.slots[36] = ItemStack::new(items::POWDER_SNOW_BUCKET, 1);
        player.cooldowns.add(items::POWDER_SNOW_BUCKET, None, 1);
        h.request(
            &c,
            PlayRequest::UseItemOn {
                hand: Hand::Main,
                pos: pos.below(),
                face: Direction::Up,
                cursor: (0.5, 1.0, 0.5),
                inside: false,
                world_border_hit: false,
                sequence: 2,
            },
        );
        h.tick();
        assert!(SEEN.lock().unwrap().is_empty());
        assert_eq!(h.player_region(&c).chunks.block(pos), Some(blocks::AIR));
        let r = h.player_region(&c);
        r.players.get_mut(&c.id).unwrap().inventory.slots[36] =
            ItemStack::new(items::WATER_BUCKET, 1);
        r.chunks.set_block(pos, blocks::WATER);
        let at = Vec3::new(
            f64::from(pos.x) + 0.5,
            f64::from(pos.y) + 0.2,
            f64::from(pos.z) + 0.5,
        );
        let fish = h.spawn_entity(Entity::by_mob_type(MobType::Cod, at));
        let interact = |entity_id| PlayRequest::Interact {
            entity_id,
            hand: Hand::Main,
            location: Vec3::default(),
            using_secondary_action: false,
        };
        h.request(&c, interact(fish));
        h.tick();
        assert_eq!(
            h.player(&c).inventory.held(Hand::Main).item,
            items::WATER_BUCKET
        );
        assert!(h.player_region(&c).entities.get(fish).is_some());
        assert_eq!(
            std::mem::take(&mut *SEEN.lock().unwrap()),
            [(
                abi::BUCKET_FILL,
                items::WATER_BUCKET,
                u64::from(blocks::WATER),
                u64::from(blocks::WATER)
            )]
        );
        let mut axolotl = Entity::by_mob_type(MobType::Axolotl, at);
        let uuid = *h.player(&c).uuid.as_bytes();
        axolotl
            .with_mob(|_, m| leash::set_leashed_to(m, c.id.0, leash::LeashDelayed::Entity(uuid)));
        let axolotl = h.spawn_entity(axolotl);
        h.request(&c, interact(axolotl));
        h.tick();
        assert!(SEEN.lock().unwrap().is_empty());
        let target = h.player_region(&c).entities.get(axolotl).unwrap();
        assert!(leash::leash_holder(target.kind.mob().unwrap()).is_none());
        h.shut_down();
    }
}
