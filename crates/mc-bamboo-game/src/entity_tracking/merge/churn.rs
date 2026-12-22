//! 重复使用两份实体表，让每批实体的编号和 UUID 都是新的。
//! Reuse two entity stores with fresh ids and UUIDs for every batch.

use super::*;
use crate::{
    dimension_change::{self, DimensionTransition, TransitTarget},
    global::Global,
    global_port::GlobalPort,
    region::parking::Parking,
    riding,
};
use mc_bamboo_blocks::entity::mob::leash;
use mc_bamboo_core::DimId;
use mc_bamboo_data::registries::entity_type;

const GROUPS: usize = 8;
const VIEWER: PlayerId = PlayerId(1);

#[derive(Default, Debug, PartialEq, Eq, Clone)]
struct Counts {
    live: usize,
    ids: usize,
    tracked: usize,
    viewers: usize,
    passengers: usize,
    leashes: usize,
    #[cfg(feature = "oracle-samples")]
    slots: usize,
    #[cfg(feature = "oracle-samples")]
    free: usize,
    #[cfg(feature = "oracle-samples")]
    claims: usize,
}

fn inspect(source: &Region, end: &Region, expected: usize, rides: usize) -> Counts {
    let mut counts = Counts::default();
    for region in [source, end] {
        let store = &region.entities;
        counts.ids += store.len();
        let tracked = &region.entity_tracking.tracked;
        counts.tracked += tracked.len();
        for row in store.iter_public() {
            counts.live += 1;
            assert_eq!(store.registered_uid(&row.uuid), Some(row.uid));
            let tracker = &tracked[&row.uid];
            assert!(tracker.seen_by.contains(&VIEWER));
            counts.viewers += tracker.seen_by.len();
            assert_eq!(tracker.last_passengers.as_slice(), &*row.passengers);
            counts.passengers += row.passengers.len();
            for &uid in row.passengers.iter() {
                assert_eq!(store.public_at(uid).unwrap().vehicle, Some(row.uid));
            }
            counts.leashes += usize::from(leash::public_leash_holder(row).is_some());
        }
        assert!(region.dimension_departures.is_empty());
        assert!(region.pending_triggers.is_empty());
        assert!(store.ready_to_move_chunks());
        #[cfg(feature = "oracle-samples")]
        {
            let (slots, free, claims) = store.retained_slots();
            counts.slots += slots;
            counts.free += free;
            counts.claims += claims;
            assert_eq!(claims, store.len());
        }
    }
    assert_eq!(
        (counts.live, counts.ids, counts.tracked, counts.viewers),
        (expected, expected, expected, expected)
    );
    assert_eq!((counts.passengers, counts.leashes), (rides, rides));
    counts
}

fn cow(position: Vec3) -> Entity {
    let mut entity = Entity::cow(position);
    entity.with_mob(|_, mob| mob.no_ai = true);
    entity
}

fn dying(region: &mut Region, uid: i32) {
    region
        .entities
        .with_mut(uid, |row| {
            row.with_mob(|_, mob| {
                mob.health = 0.0;
                mob.dead = true;
                mob.death_time = 19;
            });
        })
        .unwrap();
}

fn populate(source: &mut Region) -> Vec<i32> {
    let mut travelers = Vec::new();
    for i in 0..GROUPS {
        let at = Vec3::new(
            1.5 + 3.0 * (i % 2) as f64,
            -60.0,
            1.5 + 3.0 * (i / 2) as f64,
        );
        for count in [1, 2] {
            let mut item = Entity::ground_item(at, ItemStack::new(items::GRAVEL, count));
            item.tick_count = if count == 1 { 0 } else { 38 };
            item.on_ground = true;
            source.entities.spawn_row(item.split());
        }
        let here = source.players[&VIEWER].position();
        let pickup = Entity::ground_item(here, ItemStack::new(items::STONE, 1));
        source.entities.spawn_row(pickup.split());
        let uid = source
            .entities
            .spawn_row(cow(Vec3::new(6.5, -60.0, 1.5 + i as f64)).split());
        dying(source, uid);
        let uid = source
            .entities
            .spawn_row(cow(Vec3::new(8.5, -60.0, 1.5 + i as f64)).split());
        source.entities.persistent_data_mut().insert(
            uid,
            vec![("test:traveler".into(), mc_bamboo_nbt::Tag::Int(uid))],
        );
        travelers.push(uid);

        let at = Vec3::new(
            10.5 + 2.0 * (i % 2) as f64,
            -60.0,
            2.5 + 2.0 * (i / 2) as f64,
        );
        let mut boat = Entity::boat(entity_type::OAK_BOAT, at);
        let EntityKind::Boat(state) = &mut boat.kind else {
            unreachable!()
        };
        state.leash = Some(leash::LeashData::new(
            VIEWER.0,
            leash::LeashDelayed::Entity(1_u128.to_be_bytes()),
        ));
        let vehicle = source.entities.spawn_row(boat.split());
        source.entities.persistent_data_mut().insert(
            vehicle,
            vec![("test:vehicle".into(), mc_bamboo_nbt::Tag::Int(vehicle))],
        );
        let passenger = source
            .entities
            .spawn_row(Entity::ground_item(at, ItemStack::new(items::DIRT, 1)).split());
        let (mut level, ticks) = source.block_level();
        assert!(mc_bamboo_blocks::World::new(&mut level, ticks).start_riding(passenger, vehicle));
    }
    travelers
}

fn transfer(source: &mut Region, end: &mut Region, uid: i32) {
    let at = source.entities.public_at(uid).unwrap().position;
    assert!(dimension_change::send_entity(
        source,
        uid,
        DimId::End,
        TransitTarget::Exact(DimensionTransition::absolute(at, 0.0, 0.0))
    ));
    let trip = source.dimension_departures.pop().unwrap();
    dimension_change::arrive_entities(end, trip.rows, trip.persistent_data, at, 0.0, 0.0, true);
    assert!(end.entities.persistent_data().contains_key(&uid));
    dying(end, uid);
}

fn flush(region: &mut Region, capture: &Capture, global: &mut Global) -> usize {
    sync_with_port(&mut GlobalPort::Direct(global), region, Workers::NONE);
    capture
        .take(region)
        .iter()
        .filter(|packet| {
            packet.first()
                == Some(&(mc_bamboo_data::packets::play::clientbound::TAKE_ITEM_ENTITY as u8))
        })
        .count()
}

fn run(threads: usize, batches: usize) {
    let (mut source, src) = scene();
    let (mut end, dst) = scene();
    let mut global = Global::default();
    source.entities.ids_handle().track_entity_handoffs();
    end.entities = EntityStore::with_ids(source.entities.ids_handle().clone());
    end.dim = DimId::End;
    end.entities.set_dimension(end.dim);
    end.facts = mc_bamboo_data::dimension::DimensionFacts::of(end.dim);
    let chunk = ChunkPos::new(0, 0);
    let chunks = [chunk].into_iter().collect();
    let mut parking = Parking::default();
    let mut baseline = None;
    for batch in 1..=batches {
        let travelers = populate(&mut source);
        flush(&mut source, &src, &mut global);
        for uid in travelers {
            transfer(&mut source, &mut end, uid);
        }
        flush(&mut source, &src, &mut global);
        flush(&mut end, &dst, &mut global);
        let live = inspect(&source, &end, 7 * GROUPS, GROUPS);
        for tick in 1..=2 {
            let mut picked_up = 0;
            for (region, capture) in [(&mut source, &src), (&mut end, &dst)] {
                region.advance_tick();
                interaction::run_entity_ticks(threads, region, None);
                riding::tick(region);
                // 拾取会追加得分变更，和正常岛刻一样在跟踪同步之前结算。
                // Settle pickup scores before tracking just as in the island tick.
                crate::scoreboard::tick_criteria(&mut GlobalPort::Direct(&mut global), region);
                picked_up += flush(region, capture, &mut global);
            }
            assert_eq!(picked_up, if tick == 1 { GROUPS } else { 0 });
            assert!(end.entities.is_empty());
            assert_eq!(source.entities.len(), (5 - tick) * GROUPS);
        }
        let merged = source
            .entities
            .iter_public()
            .filter(|p| {
                matches!(&p.kind, mc_bamboo_blocks::entity::KindPublic::Item { stack, .. }
                if stack.item == items::GRAVEL && stack.count == 3)
            })
            .count();
        assert_eq!(merged, GROUPS);
        source.chunks.finish_light_updates();
        let column = source
            .reclaim_columns(&chunks)
            .unwrap()
            .remove(&chunk)
            .unwrap();
        assert_eq!(column.entities().rows().len(), 3 * GROUPS);
        assert_eq!(column.entities().persistent_data().len(), GROUPS);
        assert!(source.entity_tracking.tracked.is_empty());
        parking.park(chunk, column);
        assert_eq!(parking.len(), 1);
        flush(&mut source, &src, &mut global);
        let empty = inspect(&source, &end, 0, 0);
        let sample = (live, empty);
        assert_eq!(&sample, baseline.get_or_insert_with(|| sample.clone()));
        if batches >= 256 && (batch == 1 || batch % 256 == 0) {
            println!(
                "churn threads={threads} ticks={} spawned={} rss_kib={:?} {sample:?}",
                2 * batch,
                7 * GROUPS * batch,
                rss_kib()
            );
        }
    }
    if threads != 0 {
        interaction::release_local_entity_pool();
    }
}

fn rss_kib() -> Option<u64> {
    let result = std::process::Command::new("ps")
        .args(["-o", "rss=", "-p", &std::process::id().to_string()])
        .output()
        .ok()?;
    std::str::from_utf8(&result.stdout)
        .ok()?
        .trim()
        .parse()
        .ok()
}

#[test]
fn removal_reuses_slots_and_releases_viewers() {
    for threads in [0, 2] {
        run(threads, 4);
    }
}

#[cfg(feature = "oracle-samples")]
#[test]
#[ignore = "4096 ticks, run in an isolated process"]
fn sustained_entity_removal_exact() {
    run(0, 2048);
}

#[cfg(feature = "oracle-samples")]
#[test]
#[ignore = "4096 ticks, run in an isolated process"]
fn sustained_entity_removal_parallel() {
    run(2, 2048);
}
