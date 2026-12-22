//! 跟踪范围、更新间隔、配对包，以及空间索引改动的逐位一致性。

use std::{
    collections::{BTreeMap, BTreeSet},
    sync::{Arc, Mutex},
};

use mc_bamboo_blocks::{
    entity::{
        EntityPublic, EntityRow, EntityState, EntityStore, FallingBlockState, ItemState,
        KindPublic, KindState,
    },
    state::BlockState,
};
use mc_bamboo_core::{BlockPos, Vec3};
use mc_bamboo_data::{blocks, registries::entity_type};
use mc_bamboo_protocol::{
    item::ItemStack,
    packet::play::{ClientInformation, GameMode},
};
use uuid::Uuid;

use crate::{
    inbound::{PlayerId, PlayerSink},
    outgoing::Outgoing,
};

use super::{reference::sync_reference, *};

#[test]
fn projectile_power_accompanies_regular_velocity_only() {
    use mc_bamboo_blocks::entity::{
        Entity, EntityKind,
        wind_charge::{WindCharge, WindChargeVariant},
    };
    let mut charge = WindCharge::new(WindChargeVariant::Breeze);
    charge.acceleration_power = 0.25;
    let mut row = Entity::new(EntityKind::WindCharge(Box::new(charge)), Vec3::default()).split();
    row.public.uid = 300;
    let snapshot = Snapshot::of(&row.public);
    let mut tracked = TrackedEntity::new(&snapshot);
    let power = vec![0x8a, 0x01, 0xac, 0x02, 0x3f, 0xd0, 0, 0, 0, 0, 0, 0];
    assert!(
        tracked
            .pairing_packets(&snapshot)
            .iter()
            .all(|p| !p.starts_with(&[0x8a, 1]))
    );
    row.public.delta = Vec3::new(0.0, 0.5, 0.0);
    let snapshot = Snapshot::of(&row.public);
    let motion = packet_body(&SetEntityMotion {
        entity_id: 300,
        movement: snapshot.delta,
    });
    let bundle = [vec![0], motion.clone(), power, vec![0]];
    assert!(tracked.step(&snapshot, true, false).starts_with(&bundle));
    assert_eq!(tracked.step(&snapshot, true, true), vec![motion]);
}

#[test]
fn generic_custom_name_is_paired_and_cleared_in_slot_two() {
    use mc_bamboo_blocks::entity::Entity;
    use mc_bamboo_nbt::Tag;
    let mut row = Entity::ground_item(Vec3::default(), ItemStack::empty()).split();
    let name = Tag::String("Moss".into());
    row.public.base_name = Some(Box::new(name.clone()));
    let snap = Snapshot::of(&row.public);
    let named = pairing_metadata(&snap);
    assert!(named.contains(&EntityData::CustomName(name)));
    let mut tracked = TrackedEntity::new(&snap);
    tracked.last_data = named;
    row.public.base_name = None;
    let snap = Snapshot::of(&row.public);
    assert_eq!(
        tracked.dirty_items(&snap, &pairing_metadata(&snap)),
        vec![EntityData::NoCustomName]
    );
}

/// 蓝色危险头同步 `WitherSkull.DATA_DANGEROUS`，普通头不发元数据。
///
/// A dangerous (blue) skull syncs `WitherSkull.DATA_DANGEROUS`; a normal skull sends none.
#[test]
fn dangerous_wither_skull_syncs_metadata() {
    use mc_bamboo_blocks::entity::wither_skull::WitherSkullPublic;
    let skull = |dangerous| WitherSkullPublic {
        acceleration_power: 0.1,
        owner: None,
        dangerous,
        pitch: 0.0,
        needs_sync: false,
        sync_velocity: false,
    };
    assert_eq!(
        KindData::WitherSkull(&skull(true)).pairing_values(),
        vec![EntityData::WitherSkullDangerous(true)]
    );
    assert!(
        KindData::WitherSkull(&skull(false))
            .pairing_values()
            .is_empty()
    );
}

/// 静音的船同步 4 号 `DATA_SILENT`；不静音时不发，变回默认时发 `false`。
///
/// A silent boat syncs `DATA_SILENT` (4); a loud one sends nothing, and returning to the default
/// sends `false`.
#[test]
fn boat_syncs_its_silent_flag() {
    use mc_bamboo_blocks::entity::{Entity, EntityKind};
    use mc_bamboo_data::registries::entity_type as ids;

    let mut entity = Entity::boat(ids::OAK_BOAT, Vec3::new(0.5, 64.0, 0.5));
    let loud = Snapshot::of(&entity.clone().split().public)
        .data
        .pairing_values();
    assert!(
        loud.iter()
            .all(|item| !matches!(item, EntityData::Silent(_)))
    );
    if let EntityKind::Boat(boat) = &mut entity.kind {
        boat.silent = true;
    }
    let data = Snapshot::of(&entity.split().public).data.pairing_values();
    assert!(data.contains(&EntityData::Silent(true)));
    assert_eq!(boat_default_data(4), Some(EntityData::Silent(false)));
}

/// 静音的掉落物和烟花同步 4 号 `DATA_SILENT`，排在物品（8 号）前面；不静音时不发，变回默认时
/// 发 `false`。改坏确认：跟踪层不看这两种实体的 `silent` 时这条失败。
///
/// Silent dropped items and fireworks sync `DATA_SILENT` (4) ahead of the item (8); loud ones
/// send nothing, and returning to the default sends `false`.
#[test]
fn items_and_fireworks_sync_their_silent_flag() {
    use mc_bamboo_blocks::entity::{Entity, EntityKind, firework_rocket::FireworkShot};

    let stone = ItemStack::new(mc_bamboo_data::items::STONE, 1);
    let rocket = ItemStack::new(mc_bamboo_data::items::FIREWORK_ROCKET, 1);
    let item = Entity::ground_item(Vec3::new(0.5, 64.0, 0.5), stone.clone());
    let firework = Entity::firework_rocket(&FireworkShot {
        position: Vec3::new(0.5, 64.0, 0.5),
        owner: None,
        owner_uuid: None,
        item: rocket.clone(),
        shot_at_angle: false,
        attached_to_target: None,
        shoot: None,
    });
    for (mut entity, stack) in [(item, stone), (firework, rocket)] {
        let loud_row = entity.clone().split();
        let loud = Snapshot::of(&loud_row.public).data;
        assert_eq!(loud.pairing_values(), vec![EntityData::Item(stack.clone())]);
        assert_eq!(
            default_entity_data(&loud, 4),
            Some(EntityData::Silent(false))
        );
        match &mut entity.kind {
            EntityKind::Item(ground) => ground.silent = true,
            EntityKind::FireworkRocket(rocket) => rocket.silent = true,
            _ => unreachable!(),
        }
        let silent_row = entity.split();
        let silent = Snapshot::of(&silent_row.public).data;
        assert_eq!(
            silent.pairing_values(),
            vec![EntityData::Silent(true), EntityData::Item(stack)]
        );
    }
}

/// 矿车同步 `VehicleEntity` 的 8/9/10（与船共用）和自己的 11/12/13，静音时还有 4 号
/// `DATA_SILENT`；全是默认值时一条都不发。
///
/// A minecart syncs the shared `VehicleEntity` fields 8/9/10 (same as boats), its own
/// 11/12/13 and, when silent, `DATA_SILENT` (4); nothing is sent while every value is the
/// default.
#[test]
fn minecart_syncs_vehicle_and_own_metadata() {
    use mc_bamboo_blocks::entity::{Entity, EntityKind, minecart::MinecartKind};

    let mut entity = Entity::minecart(MinecartKind::Furnace, Vec3::new(0.5, 64.0, 0.5));
    if let EntityKind::Minecart(cart) = &mut entity.kind {
        cart.hurt_time = 7;
        cart.hurt_dir = -1;
        cart.damage = 12.0;
        cart.custom_display_block = Some(BlockState(blocks::STONE));
        cart.display_offset = 9;
        cart.fuel = 100;
        cart.silent = true;
    }
    let data = Snapshot::of(&entity.split().public).data.pairing_values();
    assert!(data.contains(&EntityData::Silent(true)));
    assert!(data.contains(&EntityData::BoatHurtTime(7)));
    assert!(data.contains(&EntityData::BoatHurtDir(-1)));
    assert!(data.contains(&EntityData::BoatDamage(12.0)));
    assert!(data.contains(&EntityData::MinecartDisplayBlock(Some(
        blocks::STONE as i32
    ))));
    assert!(data.contains(&EntityData::MinecartDisplayOffset(9)));
    assert!(data.contains(&EntityData::MinecartFuel(true)));

    // 默认矿车：只有共享项，矿车自己的四项都不发。
    let idle = Entity::minecart(MinecartKind::Rideable, Vec3::new(0.5, 64.0, 0.5));
    let data = Snapshot::of(&idle.split().public).data.pairing_values();
    assert!(
        data.iter().all(|item| !matches!(
            item,
            EntityData::Silent(_)
                | EntityData::BoatHurtTime(_)
                | EntityData::BoatHurtDir(_)
                | EntityData::BoatDamage(_)
                | EntityData::MinecartDisplayBlock(_)
                | EntityData::MinecartDisplayOffset(_)
                | EntityData::MinecartFuel(_)
        )),
        "a default minecart sends no vehicle metadata",
    );

    // 变回默认时发的默认值，运输矿车的展示偏移默认是 8。
    let chest_public = mc_bamboo_blocks::entity::minecart::MinecartPublic::of(
        &mc_bamboo_blocks::entity::minecart::Minecart::new(MinecartKind::Chest),
    );
    assert_eq!(
        minecart_default_data(12, &chest_public),
        Some(EntityData::MinecartDisplayOffset(8))
    );
    assert_eq!(
        minecart_default_data(11, &chest_public),
        Some(EntityData::MinecartDisplayBlock(None))
    );
    assert_eq!(
        minecart_default_data(4, &chest_public),
        Some(EntityData::Silent(false))
    );
}

/// 带物品参数的粒子包按官方 `ItemStackTemplate.STREAM_CODEC` 追加
/// 物品 ID、数量 1、空组件补丁（两个 0 varint）。
#[test]
fn item_particles_carry_the_item_stack_template() {
    use mc_bamboo_blocks::entity::mob::MobEvent;
    use mc_bamboo_data::{items, registries::particle_type};
    let make = |item| {
        vec![(
            1,
            vec![MobEvent::Particles {
                particle: particle_type::ITEM,
                item,
                position: Vec3::new(1.0, 2.0, 3.0),
                offset: Vec3::new(0.2, 0.1, 0.2),
                speed: 0.1,
                count: 20,
            }],
        )]
    };
    let with_item = event_packets(&make(Some(items::ARMADILLO_SCUTE)), || 0);
    let without_item = event_packets(&make(None), || 0);
    assert_eq!(with_item.len(), 1);
    assert_eq!(without_item.len(), 1);
    // ITEM=57, ARMADILLO_SCUTE=1003 (varint EB 07), count=1, empty patch 0,0.
    let options = [0x39u8, 0xEB, 0x07, 0x01, 0x00, 0x00];
    assert!(
        with_item[0]
            .windows(options.len())
            .any(|window| window == options),
        "item particle options missing from {:?}",
        with_item[0]
    );
    // 物品参数正好多 5 字节：物品 ID 两字节 + 数量 1 + 两个 0。
    assert_eq!(with_item[0].len(), without_item[0].len() + 5);
}

#[test]
fn broadcast_percentage_changes_pairing_inside_a_tracked_chunk() {
    let mut pair = Pair::new(4, &[(1, 0.5, 0.5, 4)]);
    pair.settle_chunks();
    let uid = pair.spawn(1, 24.5, 0.5);
    for (percentage, visible) in [(10, false), (15, true), (100, true)] {
        for region in [&mut pair.old, &mut pair.new] {
            region.global.properties.entity_broadcast_range_percentage = percentage;
        }
        let (_, seen) = pair.step();
        assert_eq!(
            seen.iter()
                .find(|(id, _)| *id == uid)
                .unwrap()
                .1
                .contains(&PlayerId(1)),
            visible
        );
    }
}

#[test]
fn tracking_ranges_come_from_the_entity_type() {
    assert_eq!(entity_tracking_range(entity_type::FALLING_BLOCK), 160);
    assert_eq!(entity_tracking_range(entity_type::TNT), 160);
}

#[test]
fn update_intervals_come_from_the_entity_type() {
    assert_eq!(update_interval(entity_type::FALLING_BLOCK), Some(20));
    assert_eq!(update_interval(entity_type::TNT), Some(10));
}

#[test]
fn entity_uuids_are_unique() {
    let mut store = mc_bamboo_blocks::EntityStore::new();
    store.set_entity_seeds(0);
    let mut add = || {
        let entity = mc_bamboo_blocks::entity::Entity::experience_orb(Vec3::default(), 1);
        let uid = store.spawn(entity);
        let row = store.public_at(uid).unwrap();
        *Snapshot::of(row).uuid
    };
    let first = add();
    assert_eq!(
        first,
        0x42ac53f1_1841_413f_8b0d_96f82f7815fa_u128.to_be_bytes()
    );
    assert_ne!(add(), first);
}

#[derive(Default)]
struct RecordingSink(Arc<Mutex<Vec<u8>>>);

impl PlayerSink for RecordingSink {
    fn send(&mut self, frames: Outgoing) -> bool {
        self.0
            .lock()
            .expect("假 sink 不会被别的线程同时写")
            .extend(frames.to_raw_bytes());
        true
    }

    fn close(&mut self) {}
}

fn player(id: i32, x: f64, z: f64, view_distance: i8) -> Player {
    let client = ClientInformation {
        view_distance,
        ..ClientInformation::default()
    };
    Player::new(
        PlayerId(id),
        Uuid::from_u128(id as u128),
        format!("P{id}"),
        GameMode::Creative,
        client,
        Vec3::new(x, -60.0, z),
    )
}

fn entity(kind: u32, x: f64, z: f64) -> EntityRow {
    let pos = Vec3::new(x, -60.0, z);
    let (kind, state) = match kind % 3 {
        0 => (
            KindPublic::Item {
                in_water: false,
                stack: ItemStack::new(1, 1 + (kind % 5) as i32),
                pickup_delay: 0,
                age: 0,
                health: 5,
                target: None,
                silent: false,
            },
            KindState::Item(ItemState {
                bob_offs: 0.0,
                roll_velocity: false,
                invulnerable: false,
                invulnerable_time: 0,
                thrower: None,
            }),
        ),
        1 => (
            KindPublic::FallingBlock {
                state: BlockState(blocks::SAND),
                start_pos: BlockPos::new(x.floor() as i32, -60, z.floor() as i32),
            },
            KindState::FallingBlock(FallingBlockState {
                time: 0,
                drop_item: true,
                cancel_drop: false,
                hurt_entities: false,
                fall_damage_per_distance: 0.0,
                fall_damage_max: 40,
                block_data: None,
                invulnerable: false,
            }),
        ),
        _ => (
            KindPublic::Tnt {
                fuse: (kind % 90) as i32,
            },
            KindState::Tnt {
                used_portal: false,
                owner: None,
                owner_uuid: None,
                invulnerable: false,
            },
        ),
    };
    EntityRow {
        public: EntityPublic {
            base_name: None,
            passengers: Default::default(),
            uuid: [0; 16],
            uid: 0,
            kind,
            position: pos,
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
        },
        state: EntityState {
            kind: state,
            ..Default::default()
        },
    }
}

/// 每个玩家两个 Region 各自的出站字节缓冲。
type SinkPair = (Arc<Mutex<Vec<u8>>>, Arc<Mutex<Vec<u8>>>);
/// 逐刻的结果：每个玩家收到的字节，以及每个实体的观察者名单。
type TickResult = (Vec<(PlayerId, Vec<u8>)>, Vec<(i32, Vec<PlayerId>)>);

/// 两个 Region 的同一组玩家、区块追踪状态、实体表、追踪状态。
/// 每名玩家两边各有一个同 ID 的假 sink，逐刻比字节。
///
/// One pair of regions with identical players, chunk trackers, entities and
/// tracking state; each player has one fake sink per region so bytes can be
/// compared tick by tick.
struct Pair {
    old: Region,
    new: Region,
    sinks: BTreeMap<PlayerId, SinkPair>,
    /// 有的话 `new` 那边把实体分给它同步。
    /// When present, the `new` side shares its entities among these workers.
    pool: Option<mc_bamboo_blocks::entity::parallel::WorkerPool>,
}

impl Pair {
    fn new(view_distance: i32, players: &[(i32, f64, f64, i8)]) -> Self {
        let mut old = Region::new(view_distance, 20, false);
        let mut new = Region::new(view_distance, 20, false);
        // 两张实体表各从同一个号开始分配：生成顺序一致时 uid 逐个相同。
        old.entities = EntityStore::with_next_id(mc_bamboo_blocks::entity::FIRST_ENTITY_ID);
        new.entities = EntityStore::with_next_id(mc_bamboo_blocks::entity::FIRST_ENTITY_ID);
        let mut pair = Self {
            old,
            new,
            sinks: BTreeMap::new(),
            pool: None,
        };
        for &(id, x, z, distance) in players {
            let a = Arc::new(Mutex::new(Vec::new()));
            let b = Arc::new(Mutex::new(Vec::new()));
            pair.old
                .links
                .add(PlayerId(id), Box::new(RecordingSink(a.clone())));
            pair.new
                .links
                .add(PlayerId(id), Box::new(RecordingSink(b.clone())));
            for region in [&mut pair.old, &mut pair.new] {
                region.insert_player(player(id, x, z, distance));
            }
            pair.sinks.insert(PlayerId(id), (a, b));
        }
        pair
    }

    /// 给两个 Region 各生成一份相同的公开数据；返回 uid。
    fn spawn(&mut self, kind: u32, x: f64, z: f64) -> i32 {
        let source = entity(kind, x, z);
        let uid = self.old.entities.spawn_row(source.clone());
        let new_uid = self.new.entities.spawn_row(source);
        assert_eq!(uid, new_uid, "两边必须拿到同一个 uid");
        uid
    }

    /// 直接改公开数据：拿整行出来，改 public 半边再放回去。
    fn mutate(&mut self, uid: i32, f: impl Fn(&mut EntityPublic)) {
        for store in [&mut self.old.entities, &mut self.new.entities] {
            let mut row = store
                .row_at(store.row_of(uid).expect("实体还在表里"))
                .expect("实体还在表里")
                .clone();
            f(&mut row.public);
            let mut entity = row.clone().into_entity();
            entity.id = uid;
            store
                .with_mut(uid, |existing| *existing = entity)
                .expect("实体还在表里");
            let _ = row;
        }
    }

    /// 给两个 Region 各生成同一个完整实体（生物、矿车等）；返回 uid。
    fn spawn_entity(&mut self, entity: mc_bamboo_blocks::entity::Entity) -> i32 {
        let row = entity.split();
        let uid = self.old.entities.spawn_row(row.clone());
        let new_uid = self.new.entities.spawn_row(row);
        assert_eq!(uid, new_uid, "两边必须拿到同一个 uid");
        uid
    }

    /// 两边对同一个实体做同样的改动。
    fn edit(&mut self, uid: i32, f: impl Fn(&mut mc_bamboo_blocks::entity::Entity)) {
        for store in [&mut self.old.entities, &mut self.new.entities] {
            store
                .with_mut(uid, |entity| f(entity))
                .expect("实体还在表里");
        }
    }

    fn remove(&mut self, uid: i32) {
        self.old.entities.remove(uid);
        self.new.entities.remove(uid);
    }

    fn move_player(&mut self, id: PlayerId, x: f64, z: f64) {
        let pos = Vec3::new(x, -60.0, z);
        for region in [&mut self.old, &mut self.new] {
            region
                .players
                .get_mut(&id)
                .expect("玩家已进服")
                .set_position(&mut region.player_grid, pos);
        }
    }

    fn set_client_view(&mut self, id: PlayerId, view_distance: i8) {
        for region in [&mut self.old, &mut self.new] {
            region
                .players
                .get_mut(&id)
                .expect("玩家已进服")
                .client
                .view_distance = view_distance;
        }
    }

    /// 用正式的 `update_views` / `send_chunks` 把玩家附近的区块发完。
    /// 视图包和区块包是双方一致但和追踪无关的背景流量，比完丢掉。
    fn settle_chunks(&mut self) {
        for region in [&mut self.old, &mut self.new] {
            for _ in 0..200 {
                crate::chunk_tracking::update_views(region);
                crate::chunk_tracking::send_chunks(region);
                region.links.flush();
                // 正式路径靠客户端确认推进配额；测试直接把「在途批次」清零。
                for player in region.players.values_mut() {
                    player.chunks.sender.fill_quota_for_test();
                }
                if region
                    .players
                    .values()
                    .all(|player| player.chunks.sender.pending_is_empty_for_test())
                {
                    break;
                }
            }
        }
        self.clear_sinks();
    }

    fn clear_sinks(&self) {
        for (a, b) in self.sinks.values() {
            a.lock().expect("假 sink 的锁").clear();
            b.lock().expect("假 sink 的锁").clear();
        }
    }

    /// 两边都推进一格：逐刻比对每个玩家收到的全部字节和每个实体的观察者集合。
    fn step(&mut self) -> TickResult {
        sync_reference(&mut self.old);
        sync_on(&mut self.new, Workers::new(self.pool.as_ref(), 0));
        self.old.links.flush();
        self.new.links.flush();
        let mut bytes = Vec::new();
        for (&id, (a, b)) in &self.sinks {
            let first = std::mem::take(&mut *a.lock().expect("假 sink 的锁"));
            let second = std::mem::take(&mut *b.lock().expect("假 sink 的锁"));
            assert_eq!(&first, &second, "玩家 {id:?} 这一刻收到的字节必须逐位相同");
            bytes.push((id, first));
        }
        let old_seen: Vec<_> = self
            .old
            .entity_tracking
            .tracked
            .iter()
            .map(|(&id, tracked)| (id, tracked.seen_by.iter().copied().collect::<Vec<_>>()))
            .collect();
        let new_seen: Vec<_> = self
            .new
            .entity_tracking
            .tracked
            .iter()
            .map(|(&id, tracked)| (id, tracked.seen_by.iter().copied().collect::<Vec<_>>()))
            .collect();
        assert_eq!(old_seen, new_seen, "配对集合必须逐刻相同");
        (bytes, old_seen)
    }

    /// 双方各自推进一格，返回「(实体, 玩家, 开始/停止)」的变化序列。
    fn changes(&mut self) -> (Vec<PairingChange>, Vec<PairingChange>) {
        let before_old: BTreeMap<i32, BTreeSet<PlayerId>> = self
            .old
            .entity_tracking
            .tracked
            .iter()
            .map(|(&id, tracked)| (id, tracked.seen_by.clone()))
            .collect();
        let before_new: BTreeMap<i32, BTreeSet<PlayerId>> = self
            .new
            .entity_tracking
            .tracked
            .iter()
            .map(|(&id, tracked)| (id, tracked.seen_by.clone()))
            .collect();
        self.step();
        (
            pairing_changes(&before_old, &self.old.entity_tracking.tracked),
            pairing_changes(&before_new, &self.new.entity_tracking.tracked),
        )
    }
}

/// 一对「开始 / 停止追踪」的变化，按 (实体 uid, 玩家 ID) 排好序。
type PairingChange = (i32, PlayerId, bool);

fn pairing_changes(
    before: &BTreeMap<i32, BTreeSet<PlayerId>>,
    after: &BTreeMap<i32, TrackedEntity>,
) -> Vec<PairingChange> {
    let mut out = Vec::new();
    for (&id, tracked) in after {
        let was = before.get(&id).cloned().unwrap_or_default();
        for &player in tracked.seen_by.iter() {
            if !was.contains(&player) {
                out.push((id, player, true));
            }
        }
        for player in was.iter().copied() {
            if !tracked.seen_by.contains(&player) {
                out.push((id, player, false));
            }
        }
    }
    for (id, was) in before {
        if !after.contains_key(id) {
            for player in was.iter().copied() {
                out.push((*id, player, false));
            }
        }
    }
    out.sort_unstable();
    out
}

/// 线性同余的伪随机序列，固定种子，不依赖外部 crate。
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 = self
            .0
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        self.0 >> 33
    }

    fn below(&mut self, n: u64) -> u64 {
        self.next() % n
    }
}

/// 随机场景：每刻随机生成 / 移除实体、挪动实体、让玩家进出追踪范围、
/// 改客户端视距、改变已发到客户端的区块。逐刻比对两个实现的发包字节和配对集合。
///
/// Random scenario: spawn/remove/move entities, move players in and out of range,
/// change client view distances and tracked chunks. Compare each tick's bytes and
/// pairing sets against the old full scan.
#[test]
fn spatial_pairing_matches_the_full_scan_tick_by_tick() {
    for seed in [1_u64, 7, 42, 1337] {
        let mut rng = Rng(seed);
        let mut pair = Pair::new(
            8,
            &[
                (1, 0.0, 0.0, 8),
                (2, 0.5, 0.5, 8),
                (3, 1.0, 1.0, 8),
                (4, 1.5, 1.5, 8),
                (5, 2.0, 2.0, 8),
                (6, 2.5, 2.5, 8),
                (7, 95.0, 0.0, 8),
                (8, -100.0, -100.0, 2),
            ],
        );
        pair.settle_chunks();
        let mut live: Vec<i32> = Vec::new();
        let mut observed = 0;
        for _tick in 0..40 {
            // 每次都放几个挤在原点的实体，保证同一刻里多名玩家同时对多个实体
            // 开始追踪；这样「候选名单顺序」会体现在发包顺序里。
            for offset in 0..3 {
                live.push(pair.spawn(
                    rng.below(30) as u32,
                    8.5 + f64::from(offset) * 0.3,
                    8.5 + f64::from(offset) * 0.3,
                ));
            }
            for _ in 0..rng.below(4) {
                let kind = rng.below(30) as u32;
                let x = f64::from((rng.below(400) as i32) - 200) + 0.5;
                let z = f64::from((rng.below(400) as i32) - 200) + 0.5;
                live.push(pair.spawn(kind, x, z));
            }
            for _ in 0..rng.below(3) {
                if !live.is_empty() {
                    let index = rng.below(live.len() as u64) as usize;
                    let uid = live.swap_remove(index);
                    pair.remove(uid);
                }
            }
            if let Some(&uid) = live.first() {
                pair.mutate(uid, |public| {
                    public.delta = Vec3::new(0.01, -0.02, 0.03);
                    public.on_ground = !public.on_ground;
                    public.position.x += 0.125;
                });
            }
            let x = f64::from((rng.below(500) as i32) - 250);
            let z = f64::from((rng.below(500) as i32) - 250);
            let id = PlayerId(1 + rng.below(8) as i32);
            pair.move_player(id, x, z);
            pair.set_client_view(id, (2 + rng.below(7)) as i8);
            // 每 5 刻把几名近处的玩家同时送回原点附近，制造多个玩家同一刻
            // 一起开始 / 停止追踪：候选顺序反了，包在每位玩家缓冲区里的相对
            // 顺序不会变，但多个实体之间的发送顺序会变，对拍能抓到。
            if _tick % 5 == 0 {
                for n in 2..=6 {
                    pair.move_player(PlayerId(n), f64::from(n) * 0.5, f64::from(n) * 0.5);
                }
            }
            pair.settle_chunks();
            let (old_changes, new_changes) = pair.changes();
            assert_eq!(
                new_changes, old_changes,
                "种子 {seed} 第 {_tick} 刻的配对变化序列必须逐项相同"
            );
            if !old_changes.is_empty() {
                observed += 1;
            }
        }
        assert!(
            observed > 5,
            "随机场景要真的产生配对变化（种子 {seed}，共 {observed} 刻）"
        );
    }
}

/// 随机的生物场景：牛、僵尸、马和矿车挤在几名玩家中间，每刻随机挪动、转头、改血量和
/// 名字（元数据）、改属性的修饰符和脏代数、骑上 / 下来（乘客名单）、生成和移除，玩家
/// 随机走动、改视距。改成增量之前的实现（`reference.rs`）和现在的 `sync` 在两份相同的
/// 世界里逐刻跑，每名玩家这一刻收到的全部字节必须逐位相同。
///
/// Random mob scene: cows, zombies, horses and minecarts among a few players;
/// every tick moves, turns, changes health and names (metadata), attribute
/// modifiers and dirty generations, mounts and dismounts (passenger lists),
/// spawns and removals happen at random while players walk and change view
/// distance. The pre-incremental implementation (`reference.rs`) and today's
/// `sync` run side by side; every byte each player gets must match.
#[test]
fn mob_sync_matches_the_snapshot_reference_byte_for_byte() {
    let mut sent = 0;
    for seed in [3_u64, 11, 2024] {
        sent += mob_scene(seed, 0, None).0;
    }
    assert!(sent > 10_000, "场景要真的发出同步包（共 {sent} 字节）");
}

/// 同一个场景开场就有几百只生物，中间夹着装了地图的展示框（同步走到它要停下来交给端口），
/// 实体分给 1、3、4 条线程同步。每名玩家收到的字节仍和参照逐位相同，而且真的分过。
///
/// The same scene opening with hundreds of mobs, with maps in item frames among them (the sync
/// stops at each and goes through the port), its entities shared among 1, 3 and 4 threads.
/// Every player's bytes still equal the reference, and the sync was really shared.
#[test]
fn sharing_the_sync_among_threads_sends_the_same_bytes() {
    for (seed, threads) in [(5_u64, 1), (6, 3), (7, 4)] {
        let pool = mc_bamboo_blocks::entity::parallel::WorkerPool::new("tracking", threads)
            .expect("起得来工作线程");
        let (sent, desks) = mob_scene(seed, 2 * SHARED_ENTITIES, Some(pool));
        assert!(sent > 1_000_000, "场景要真的发出同步包（共 {sent} 字节）");
        assert_eq!(desks, if threads == 1 { 1 } else { threads * 2 });
    }
}

/// 跑一遍随机的生物场景，开场有 `crowd` 只。返回发出的字节数和 `new` 那边分成了几段。
///
/// Run the random mob scene, opening with `crowd` mobs. Returns the bytes sent and how many
/// shares the `new` side used.
fn mob_scene(
    seed: u64,
    crowd: usize,
    pool: Option<mc_bamboo_blocks::entity::parallel::WorkerPool>,
) -> (usize, usize) {
    use mc_bamboo_blocks::entity::{
        Entity,
        minecart::MinecartKind,
        mob::{
            MobType,
            attributes::{Modifier, Operation},
        },
    };

    const KINDS: [MobType; 4] = [
        MobType::Cow,
        MobType::Zombie,
        MobType::Horse,
        MobType::Chicken,
    ];
    let mut sent = 0usize;
    let mut rng = Rng(seed);
    let mut pair = Pair::new(
        8,
        &[
            (1, 0.0, 0.0, 8),
            (2, 6.0, 3.0, 8),
            (3, -5.0, 9.0, 4),
            (4, 30.0, -20.0, 8),
            (5, 120.0, 0.0, 8),
        ],
    );
    pair.pool = pool;
    pair.settle_chunks();
    let mut live: Vec<i32> = Vec::new();
    for index in 0..crowd {
        let x = f64::from((rng.below(60) as i32) - 30) + 0.5;
        let z = f64::from((rng.below(60) as i32) - 30) + 0.5;
        let kind = KINDS[rng.below(4) as usize];
        live.push(pair.spawn_entity(Entity::by_mob_type(kind, Vec3::new(x, -60.0, z))));
        if index == 400 {
            let at = mc_bamboo_core::BlockPos::new(x as i32, -60, z as i32);
            let mut frame = Entity::item_frame(at, mc_bamboo_core::Direction::South, false);
            if let mc_bamboo_blocks::entity::EntityKind::ItemFrame(frame) = &mut frame.kind {
                frame.item = crate::map::make_filled_map(0);
            }
            pair.spawn_entity(frame);
        }
    }
    if crowd > 0 {
        for region in [&mut pair.old, &mut pair.new] {
            Arc::make_mut(&mut region.global.maps).insert(
                0,
                crate::map::MapItemSavedData::create_fresh(
                    0.0,
                    0.0,
                    0,
                    true,
                    false,
                    "minecraft:overworld",
                ),
            );
        }
    }
    for tick in 0..60 {
        for _ in 0..rng.below(3) {
            let x = f64::from((rng.below(60) as i32) - 30) + 0.5;
            let z = f64::from((rng.below(60) as i32) - 30) + 0.5;
            let position = Vec3::new(x, -60.0, z);
            let entity = if rng.below(6) == 0 {
                Entity::minecart(MinecartKind::Rideable, position)
            } else {
                Entity::by_mob_type(KINDS[rng.below(4) as usize], position)
            };
            live.push(pair.spawn_entity(entity));
        }
        for _ in 0..(live.len() / 2) {
            let uid = live[rng.below(live.len() as u64) as usize];
            let roll = rng.below(9);
            let step = (rng.below(200) as f64 - 100.0) / 64.0;
            let other = live[rng.below(live.len() as u64) as usize];
            pair.edit(uid, |entity| match roll {
                0 => {
                    entity.position.x += step;
                    entity.position.z -= step / 2.0;
                    entity.delta = Vec3::new(step / 10.0, 0.0, -step / 20.0);
                }
                1 => {
                    entity.y_rot += (step * 30.0) as f32;
                    entity.on_ground = !entity.on_ground;
                }
                2 => {
                    entity.with_mob(|_, mob| {
                        mob.health = (mob.health - 1.0).max(1.0);
                        mob.y_head_rot += (step * 15.0) as f32;
                        mob.x_rot = (step * 5.0) as f32;
                    });
                }
                3 => {
                    entity.with_mob(|_, mob| {
                        mob.custom_name = match mob.custom_name {
                            Some(_) => None,
                            None => Some(mc_bamboo_nbt::Tag::String(format!("m{uid}"))),
                        };
                        mob.custom_name_visible = mob.custom_name.is_some();
                    });
                }
                4 => {
                    entity.with_mob(|_, mob| {
                        for attribute in &mut mob.attributes.entries {
                            if !mc_bamboo_data::is_client_syncable_attribute(attribute.id) {
                                continue;
                            }
                            attribute.instantiated = true;
                            if attribute.remove_modifier("minecraft:test") {
                                continue;
                            }
                            attribute.modifiers.push(Modifier {
                                id: "minecraft:test".to_owned(),
                                amount: step,
                                operation: Operation::AddMultipliedTotal,
                                permanent: false,
                            });
                        }
                        // 直接改了属性表，照生产代码的约定推进缓存代数。
                        // The table was edited directly; advance its cache generation
                        // as production code does.
                        mob.attributes.touch();
                    });
                }
                5 => {
                    entity.with_mob(|_, mob| {
                        if let Some(attribute) = mob.attributes.entries.first_mut() {
                            attribute.instantiated = true;
                            attribute.touch_sync();
                        }
                        mob.attributes.touch();
                    });
                }
                6 if other != uid => {
                    // 骑上：载具的名单和乘客的 `vehicle` 一起改（两边各改各的那一半）。
                    // Mount: the vehicle's list and the rider's `vehicle` change together.
                    if !entity.passengers.contains(&other) {
                        entity.passengers.push(other);
                    }
                }
                7 => {
                    entity.passengers.clear();
                    entity.vehicle = None;
                }
                _ => entity.position.y += step,
            });
            if roll == 6 && other != uid {
                pair.edit(other, |rider| rider.vehicle = Some(uid));
            }
        }
        for _ in 0..rng.below(2) {
            if !live.is_empty() {
                let index = rng.below(live.len() as u64) as usize;
                let uid = live.swap_remove(index);
                pair.remove(uid);
            }
        }
        let id = PlayerId(1 + rng.below(5) as i32);
        let x = f64::from((rng.below(160) as i32) - 80);
        let z = f64::from((rng.below(160) as i32) - 80);
        pair.move_player(id, x, z);
        if tick % 7 == 0 {
            pair.set_client_view(id, (2 + rng.below(7)) as i8);
        }
        pair.settle_chunks();
        let (bytes, _) = pair.step();
        sent += bytes.iter().map(|(_, bytes)| bytes.len()).sum::<usize>();
    }
    (sent, pair.new.entity_tracking.desks.len())
}

/// 配对只对「动过的实体」和「变了的玩家」重判。这里每一刻只改玩家一侧的一个输入，实体
/// 和别的玩家都不动：区块晚一刻才发到（`pending` 变了）、只改客户端视距、只挪一点位置。
/// 每一刻都要和整表重判的参照逐字节相同。改坏确认：玩家的样子里漏掉已发区块的变动计数、
/// 视距或位置，这个测试就会失败。
///
/// Pairing is judged again only for moved entities and changed players. Each
/// tick here changes one player-side input while the entities and the other
/// players stay put: a chunk arriving a tick late (`pending` changes), only
/// the client view distance, only a small step. Every tick must match the
/// full re-judging reference byte for byte. Leaving the sent-chunk count, the
/// range or the position out of the player's key fails this test.
#[test]
fn unchanged_pairs_are_skipped_only_when_nothing_they_read_changed() {
    let mut pair = Pair::new(8, &[(1, 0.5, 0.5, 8), (2, 3.5, 3.5, 8)]);
    pair.settle_chunks();
    // 实体远在 300 格外：玩家 1 传送过去，区块还在 `pending`，看不见。
    // Entities 300 blocks away: player 1 teleports there while the chunks are
    // still pending, so nothing is visible yet.
    let uids: Vec<i32> = (0..6)
        .map(|n| pair.spawn(n, 300.5 + f64::from(n) * 3.0, 0.5))
        .collect();
    pair.step();
    pair.move_player(PlayerId(1), 298.0, 0.5);
    for region in [&mut pair.old, &mut pair.new] {
        crate::chunk_tracking::update_views(region);
        region.links.flush();
    }
    pair.clear_sinks();
    let (_, seen) = pair.step();
    assert!(
        seen.iter()
            .all(|(_, viewers)| !viewers.contains(&PlayerId(1))),
        "区块还没发到时不配对"
    );
    // 只把区块发出去：玩家 1 的位置、视距都没变，只有已发区块变了。
    // Only send the chunks: player 1's position and range are unchanged.
    pair.settle_chunks();
    let (_, seen) = pair.step();
    assert!(
        uids.iter().all(|uid| seen
            .iter()
            .any(|(id, viewers)| id == uid && viewers.contains(&PlayerId(1)))),
        "区块发到以后要配对上：{seen:?}"
    );
    // 只改客户端视距、视图还没跟着变（这一刻没跑 `update_views`）：可见距离按新视距算。
    // Only the client view distance, before the view follows (no
    // `update_views` this tick): the range already uses the new distance.
    pair.move_player(PlayerId(1), 250.0, 0.5);
    pair.settle_chunks();
    pair.step();
    pair.set_client_view(PlayerId(1), 2);
    let (_, seen) = pair.step();
    assert!(
        seen.iter()
            .all(|(_, viewers)| !viewers.contains(&PlayerId(1))),
        "50 格外的实体在 2 区块视距下看不见"
    );
    pair.set_client_view(PlayerId(1), 8);
    pair.step();
    // 只改视距：2 个区块（32 格）以内没有实体，全部停止追踪。
    // Only the view distance: nothing within 2 chunks (32 blocks), so all stop.
    pair.set_client_view(PlayerId(1), 2);
    pair.move_player(PlayerId(1), 260.0, 0.5);
    pair.settle_chunks();
    pair.step();
    pair.set_client_view(PlayerId(1), 8);
    pair.settle_chunks();
    let (_, seen) = pair.step();
    assert!(
        seen.iter()
            .any(|(_, viewers)| viewers.contains(&PlayerId(1))),
        "视距调回来以后重新配对"
    );
    // 只挪一点：玩家 2 走进可见范围。
    // A small step: player 2 walks into range.
    pair.move_player(PlayerId(2), 190.0, 0.5);
    pair.settle_chunks();
    pair.step();
    for _ in 0..3 {
        pair.step();
    }
}

/// 改坏确认之一：空间索引漏掉「已经追踪着、但走出了查询半径」的玩家时，
/// 停止追踪包会丢。把候选里的 `seen_by` 并集去掉，这个测试必须失败。
///
/// Sabotage check: dropping the already-tracked players from the candidate set
/// loses stop-tracking packets when a player teleports away.
#[test]
fn tracked_players_still_get_stop_tracking_after_a_long_teleport() {
    let mut pair = Pair::new(8, &[(1, 0.0, 0.0, 8)]);
    pair.settle_chunks();
    let uid = pair.spawn(0, 8.5, 8.5);
    let (_bytes, seen) = pair.step();
    assert_eq!(seen, vec![(uid, vec![PlayerId(1)])], "第一刻要配对成功");

    // 传送到 1024 格外：不在任何网格候选里，但必须收到停止追踪包。
    pair.move_player(PlayerId(1), 1024.0, 1024.0);
    let (bytes, seen) = pair.step();
    assert_eq!(seen, vec![(uid, vec![])], "传送之后配对必须清掉");
    assert_eq!(bytes.len(), 1);
    let remove = encode_frames(&RemoveEntities { entity_ids: &[uid] });
    assert!(
        bytes[0]
            .1
            .windows(remove.len())
            .any(|window| window == remove.as_slice()),
        "传送走的那名玩家必须收到 remove_entities，实际字节 {:?}",
        bytes[0].1
    );
}

/// 改坏确认之二：查询半径不能按「这个实体类型的跟踪范围」取。
/// 视距变小、玩家走出小半径但仍在实体类型的跟踪范围内时必须停止追踪。
/// 用 TNT（160 格）和视距 8（128 格）的交叉区间钉住这一点。
#[test]
fn candidate_radius_covers_the_largest_visible_range() {
    let mut pair = Pair::new(8, &[(1, 0.0, 0.0, 8)]);
    pair.settle_chunks();
    let uid = pair.spawn(2, 0.5, 0.5); // TNT
    pair.step();
    // 玩家在 100 格外：仍落在 128 格的查询半径内，但客户端视距改成 2（32 格）后不可见。
    pair.move_player(PlayerId(1), 100.0, 0.0);
    pair.set_client_view(PlayerId(1), 2);
    pair.settle_chunks();
    let (bytes, seen) = pair.step();
    assert_eq!(seen, vec![(uid, vec![])], "视距变小后必须停止追踪");
    assert!(!bytes[0].1.is_empty(), "停止追踪包不能丢");
}

/// 同一刻里六名玩家同时开始追踪六个实体：逐刻对拍会比较每名玩家收到的字节
/// 序列，实体外循环反序时会在这里失败。
///
/// Six players start tracking six entities in one tick: the per-tick byte
/// comparison catches a reversed entity loop.
#[test]
fn simultaneous_pairings_keep_the_player_and_entity_order() {
    let players: Vec<(i32, f64, f64, i8)> = (1..=6)
        .map(|id| (id, f64::from(id) * 0.5, f64::from(id) * 0.5, 8))
        .collect();
    let mut pair = Pair::new(8, &players);
    pair.settle_chunks();
    const FIRST: i32 = mc_bamboo_blocks::entity::FIRST_ENTITY_ID;
    let mut uids = Vec::new();
    for offset in 0..6 {
        uids.push(pair.spawn(offset, 8.5 + f64::from(offset) * 0.3, 8.5));
    }
    assert_eq!(uids, (0..6).map(|n| FIRST + n).collect::<Vec<_>>());
    let (bytes, seen) = pair.step();
    assert!(
        seen.iter().all(|(_, viewers)| viewers.len() == 6),
        "六名玩家都要看到六个实体"
    );
    // 每名玩家收到的六个 add_entity 里的实体 ID 必须按 uid 升序；
    // 玩家之间按 PlayerId 升序，因为 `links` 是每名玩家自己的缓冲，
    // 这里的顺序由实体外循环决定，不能因为候选反序而错位。
    for (id, frames) in bytes {
        assert!(!frames.is_empty(), "玩家 {id:?} 应收到六个配对 bundle");
    }
}

/// 格子登记要覆盖相邻格：玩家在 x=200（第 1 格）、TNT 在 x=100.5
/// （第 0 格），距离 100 < 视距 128，仍应配对成功。这是改坏确认之四：
/// 只登记玩家自己那一格时这个测试和随机对拍都会失败。
///
/// Player registration must cover neighbouring cells: a player at x=200 (cell 1)
/// still pairs with a TNT at x=100.5 (cell 0), 100 < 128 blocks away. Registering
/// only the player's own cell fails this test and the random one.
#[test]
fn cell_registration_covers_the_full_view_distance() {
    // 视图中心放在原点，让 T(vd=8) 覆盖 x=100.5 的区块（第 6 格）。
    let mut pair = Pair::new(8, &[(1, 0.5, 0.5, 8)]);
    pair.settle_chunks();
    pair.move_player(PlayerId(1), 200.0, 0.0);
    let uid = pair.spawn(2, 100.5, 0.5); // TNT
    let (_bytes, seen) = pair.step();
    assert_eq!(
        seen,
        vec![(uid, vec![PlayerId(1)])],
        "相邻格里的 TNT 也要配对成功"
    );
}

/// 空间索引的快照和原来整行克隆的快照逐项相同（uid 顺序、跨段、三种实体）。
#[test]
fn public_snapshots_match_the_full_table_in_uid_order() {
    let mut server = crate::world::tests::Harness::new(8);
    for index in 0..80 {
        let x = 8.5 + f64::from(index % 5) * 7.0;
        let z = 8.5 + f64::from(index / 5) * 19.0;
        server
            .region()
            .entities
            .spawn_row(entity(index as u32 * 3 + 1, x, z));
    }
    let region = server.region();
    let rows: Vec<EntityPublic> = region
        .entities
        .iter()
        .map(|entity| entity.split().public)
        .collect();
    let old: Vec<Snapshot<'_>> = rows.iter().map(Snapshot::of).collect();
    let new: Vec<Snapshot> = region.entities.iter_public().map(Snapshot::of).collect();
    assert_eq!(new.len(), 80);
    assert_eq!(new.len(), old.len());
    for (a, b) in old.iter().zip(&new) {
        assert_eq!(a.id, b.id);
        assert_eq!(a.entity_type, b.entity_type);
        assert_eq!(a.position, b.position);
        assert_eq!(a.delta, b.delta);
        assert_eq!(a.on_ground, b.on_ground);
        assert_eq!(a.precise, b.precise);
        assert_eq!(a.yaw, b.yaw);
        assert_eq!(a.chunk, b.chunk);
        assert_eq!(a.data, b.data);
    }
}

/// 就地比较（`pairing_values_unchanged`）对它认的几类和「算出来再比」逐个相同：空的和
/// 不空的物品堆、数量和组件不同的物品堆、经验值、下落方块的起点、默认和缩短过的 TNT 引信、展示框非默认项的组合，
/// 每一种都和各种上一刻的值（空的、自己的、别人的、同类不同值、多一项）比。别的类型一律
/// 不认，照常重算。
///
/// The in-place comparison agrees exactly with computing and comparing for
/// the kinds it handles: empty and non-empty stacks, stacks differing in
/// count or components, experience values, falling block starts, default and
/// shortened TNT fuses and frame metadata combinations, each against many previous values (empty, its own,
/// another kind's, same kind with another value, one item too many). Other
/// kinds are never handled.
#[test]
fn in_place_pairing_comparison_agrees_with_recomputing() {
    let mut tagged = ItemStack::new(mc_bamboo_data::items::STONE, 1);
    tagged.added.push((1, vec![0]));
    let stacks = [
        ItemStack::empty(),
        ItemStack::new(mc_bamboo_data::items::STONE, 1),
        ItemStack::new(mc_bamboo_data::items::STONE, 2),
        ItemStack::new(mc_bamboo_data::items::DIRT, 1),
        tagged,
    ];
    let mut kinds: Vec<KindData<'_>> = stacks
        .iter()
        .map(|stack| KindData::Item {
            stack,
            silent: false,
        })
        .collect();
    let frames: Vec<_> = (0..32)
        .map(|mask| {
            let mut frame = mc_bamboo_blocks::entity::hanging::ItemFrame::new(
                BlockPos::new(2, 64, 3),
                if mask & 1 == 0 {
                    Direction::South
                } else {
                    Direction::West
                },
                true,
            );
            frame.invisible = mask & 2 != 0;
            frame.custom_name =
                (mask & 4 != 0).then(|| mc_bamboo_nbt::Tag::String("Gallery".into()));
            if mask & 8 != 0 {
                frame.item = stacks[4].clone();
            }
            frame.rotation = if mask & 16 == 0 { 0 } else { 5 };
            frame.public()
        })
        .collect();
    kinds.extend(frames.iter().map(KindData::ItemFrame));
    for value in [0, 1, 7] {
        kinds.push(KindData::ExperienceOrb { value });
    }
    for start in [BlockPos::new(0, 64, 0), BlockPos::new(3, -5, 9)] {
        kinds.push(KindData::FallingBlock {
            state: BlockState(blocks::SAND),
            start,
        });
    }
    for fuse in [PrimedTnt::DEFAULT_FUSE, 10, 0] {
        kinds.push(KindData::Tnt { fuse });
    }
    let mut lasts: Vec<Vec<EntityData>> = vec![
        Vec::new(),
        vec![EntityData::SharedFlags(0)],
        vec![EntityData::ExperienceValue(3)],
        vec![EntityData::TntFuse(PrimedTnt::DEFAULT_FUSE)],
        vec![EntityData::FallingBlockStart(BlockPos::new(1, 1, 1))],
    ];
    lasts.extend(kinds.iter().map(KindData::pairing_values));
    lasts.extend(kinds.iter().map(|kind| {
        let mut values = kind.pairing_values();
        values.push(EntityData::NoGravity(true));
        values
    }));
    let mut equal = 0;
    for kind in &kinds {
        for last in &lasts {
            let recomputed = kind.pairing_values() == *last;
            equal += usize::from(recomputed);
            assert_eq!(
                kind.pairing_values_unchanged(last),
                recomputed,
                "{kind:?} against {last:?}"
            );
        }
    }
    assert!(equal > kinds.len(), "每一种都要和自己相同过");
    assert!(!KindData::LightningBolt.pairing_values_unchanged(&[]));
}

/// 没动的实体只和「硬变」的玩家、锚点落在可见边界附近的「小挪」玩家重判。一圈静止的
/// 掉落物摆在 60–102 格（物品的追踪距离和视距取小，正好跨过 64 / 96 两条边），三名玩家在
/// 原点附近小步来回挪、偶尔跳一大段（离开锚点）、偶尔改视距，每刻照正式顺序推进区块视图和
/// 发区块（已发区块变了也是硬变）。和全量重判的老写法逐刻比每人收到的字节和观察者集合，
/// 进出都要出现很多次。
///
/// An unmoved entity re-judges only hard-changed players and soft movers
/// whose anchor lies near the visible edge. A ring of still drops at 60-102
/// blocks (the item tracking range and view distance, whichever is smaller,
/// put edges at 64 and 96); three players take small steps around the
/// origin, sometimes jump far (leaving the anchor) or change view distance,
/// and chunk views and sending advance every tick (a change of sent chunks is
/// hard too). Each tick every player's bytes and every viewer set must match
/// the full re-judging reference, with many pairings and unpairings.
#[test]
fn unmoved_entities_rejudge_only_players_that_may_cross_the_edge() {
    for seed in [5_u64, 17, 99] {
        let mut rng = Rng(seed);
        let mut positions = [(0.5, 0.5), (3.5, -2.5), (-4.5, 6.5)];
        let mut pair = Pair::new(8, &[(1, 0.5, 0.5, 8), (2, 3.5, -2.5, 8), (3, -4.5, 6.5, 6)]);
        pair.settle_chunks();
        for index in 0..96 {
            let angle = f64::from(index) * std::f64::consts::TAU / 96.0;
            let distance = 60.0 + f64::from(index % 8) * 6.0;
            pair.spawn(0, distance * angle.cos(), distance * angle.sin());
        }
        let mut flips = 0;
        let mut last: Vec<(i32, Vec<PlayerId>)> = Vec::new();
        for _ in 0..300 {
            for (index, (x, z)) in positions.iter_mut().enumerate() {
                if rng.below(40) == 0 {
                    *x += (rng.below(25) as f64) - 12.0;
                    *z += (rng.below(25) as f64) - 12.0;
                } else {
                    *x += (rng.below(81) as f64 - 40.0) / 100.0;
                    *z += (rng.below(81) as f64 - 40.0) / 100.0;
                }
                pair.move_player(PlayerId(1 + index as i32), *x, *z);
            }
            if rng.below(50) == 0 {
                let id = PlayerId(1 + rng.below(3) as i32);
                pair.set_client_view(id, 4 + rng.below(9) as i8);
            }
            for region in [&mut pair.old, &mut pair.new] {
                crate::chunk_tracking::update_views(region);
                crate::chunk_tracking::send_chunks(region);
                for player in region.players.values_mut() {
                    player.chunks.sender.fill_quota_for_test();
                }
            }
            let (_, seen) = pair.step();
            flips += seen
                .iter()
                .zip(last.iter().chain(std::iter::repeat(&(0, Vec::new()))))
                .filter(|(now, before)| now.1 != before.1)
                .count();
            last = seen;
        }
        assert!(flips > 100, "种子 {seed} 进出太少：{flips}");
    }
}

/// 走动的实体离所有人的可见边界还远时只和「硬变」的玩家重判，走完余量才和全部玩家重判。
/// 一群掉落物挤在十来名玩家中间（离边界几十格），另一些沿 60–102 格那圈来回跨边；都每刻
/// 挪一点，偶尔瞬移、停住几刻。玩家小步挪、偶尔跳远、改视距、进区块。每刻每人收到的字节和
/// 观察者集合都要和全量重判的老写法相同，中间那群要确实省下了重判。
///
/// Wandering entities far from everybody's visible edge are judged only against hard-changed
/// players, and against everyone again once their clearance is used up. Some drops crowd among
/// a dozen players, dozens of blocks from any edge; others keep crossing the edges along the
/// 60-102 block ring. All shift a little each tick, sometimes teleporting or resting. Players
/// step, sometimes jump, change view distance and cross chunks. Bytes and viewer sets must
/// match the full re-judging reference every tick, and the crowd must really skip judgements.
#[test]
fn wandering_entities_rejudge_everyone_only_after_using_their_clearance() {
    for seed in [3_u64, 41] {
        let mut rng = Rng(seed);
        let mut players: Vec<(i32, f64, f64, i8)> = (1..=12)
            .map(|id| {
                let (x, z) = (rng.below(24) as f64 - 12.0, rng.below(24) as f64 - 12.0);
                (id, x + 0.5, z + 0.5, 8)
            })
            .collect();
        let mut pair = Pair::new(8, &players);
        pair.settle_chunks();
        let mut drops: Vec<(i32, f64, f64)> = (0..80)
            .map(|index| {
                let angle = f64::from(index) * std::f64::consts::TAU / 80.0;
                let distance = if index % 2 == 0 {
                    f64::from(index % 20)
                } else {
                    60.0 + f64::from(index % 8) * 6.0
                };
                let (x, z) = (distance * angle.cos(), distance * angle.sin());
                (pair.spawn(0, x, z), x, z)
            })
            .collect();
        let (mut flips, mut skipped) = (0, 0);
        let mut last: Vec<(i32, Vec<PlayerId>)> = Vec::new();
        for _ in 0..240 {
            for (id, x, z, _) in &mut players {
                let far = rng.below(60) == 0;
                let spread = if far { 60.0 } else { 0.8 };
                *x += (rng.below(1001) as f64 / 1000.0 - 0.5) * spread;
                *z += (rng.below(1001) as f64 / 1000.0 - 0.5) * spread;
                pair.move_player(PlayerId(*id), *x, *z);
            }
            if rng.below(40) == 0 {
                let id = PlayerId(1 + rng.below(12) as i32);
                pair.set_client_view(id, 4 + rng.below(9) as i8);
            }
            for (uid, x, z) in &mut drops {
                let spread = match rng.below(100) {
                    0 => 40.0,
                    1..=30 => continue,
                    _ => 0.6,
                };
                *x += (rng.below(1001) as f64 / 1000.0 - 0.5) * spread;
                *z += (rng.below(1001) as f64 / 1000.0 - 0.5) * spread;
                let (x, z) = (*x, *z);
                pair.edit(*uid, |entity| {
                    entity.position = Vec3::new(x, entity.position.y, z);
                });
            }
            for region in [&mut pair.old, &mut pair.new] {
                crate::chunk_tracking::update_views(region);
                crate::chunk_tracking::send_chunks(region);
                for player in region.players.values_mut() {
                    player.chunks.sender.fill_quota_for_test();
                }
            }
            let (_, seen) = pair.step();
            flips += seen
                .iter()
                .zip(last.iter().chain(std::iter::repeat(&(0, Vec::new()))))
                .filter(|(now, before)| now.1 != before.1)
                .count();
            last = seen;
            skipped += pair
                .new
                .entity_tracking
                .tracked
                .values()
                .filter_map(|tracked| tracked.paired)
                .filter(|paired| {
                    paired.at != (paired.anchor.0.to_bits(), paired.anchor.1.to_bits())
                })
                .count();
        }
        assert!(flips > 100, "种子 {seed} 进出太少：{flips}");
        assert!(skipped > 2000, "种子 {seed} 几乎没省下重判：{skipped}");
    }
}

/// 手工跑的微基准：N 组相距 1024 格的物品和玩家，同一份世界里交替量
/// 全表扫描和空间索引两版 `sync`。用法：
/// `cargo test -p mc-bamboo-game --release --lib entity_tracking::tests::stress -- --ignored --nocapture`。
///
/// Manual microbenchmark: N far-apart groups of items and players, measuring
/// the full scan and the spatial index in the same world, interleaved.
#[test]
#[ignore = "手工跑的微基准"]
fn stress_reports_sync_cost_against_group_count() {
    use std::time::{Duration, Instant};

    fn setup(groups: usize) -> Pair {
        let mut players = Vec::new();
        for group in 0..groups {
            let ox = group as f64 * 1024.0;
            for bot in 0..10 {
                players.push((1 + (group * 10 + bot) as i32, ox + 8.5 + bot as f64, 8.5, 8));
            }
        }
        let mut pair = Pair::new(8, &players);
        pair.settle_chunks();
        for group in 0..groups {
            let ox = group as f64 * 1024.0;
            for index in 0..256 {
                let x = ox + 40.0 + 2.0 * f64::from(index % 16) + 0.5;
                let z = 40.0 + 2.0 * f64::from(index / 16) + 0.5;
                pair.spawn(0, x, z);
            }
        }
        pair.clear_sinks();
        pair
    }

    fn run(pair: &mut Pair, spatial: bool) -> Duration {
        let start = Instant::now();
        for _ in 0..8 {
            if spatial {
                sync(&mut pair.new);
                pair.new.links.flush();
            } else {
                sync_reference(&mut pair.old);
                pair.old.links.flush();
            }
            pair.clear_sinks();
        }
        start.elapsed()
    }

    let groups = [1usize, 2, 4, 8, 16];
    let mut old: Vec<Vec<f64>> = vec![Vec::new(); groups.len()];
    let mut new: Vec<Vec<f64>> = vec![Vec::new(); groups.len()];
    for _ in 0..3 {
        for (i, &g) in groups.iter().enumerate() {
            let mut pair = setup(g);
            run(&mut pair, false);
            run(&mut pair, true);
            // 同轮内 A-B-A 顺序，取两份里的较小值抵消机器负载尖峰。
            let a = run(&mut pair, false).as_secs_f64() * 1e6 / 8.0;
            let b = run(&mut pair, true).as_secs_f64() * 1e6 / 8.0;
            let a2 = run(&mut pair, false).as_secs_f64() * 1e6 / 8.0;
            old[i].push(a.min(a2));
            new[i].push(b);
        }
    }
    for (i, &g) in groups.iter().enumerate() {
        let mut a = old[i].clone();
        let mut b = new[i].clone();
        a.sort_by(f64::total_cmp);
        b.sort_by(f64::total_cmp);
        let items = (g * 256) as f64;
        println!(
            "groups={g:2} items={:5} full_scan={:10.1}us/tick ({:.4}us/item)              spatial={:9.1}us/tick ({:.4}us/item) speedup={:.2}x",
            g * 256,
            a[1],
            a[1] / items,
            b[1],
            b[1] / items,
            a[1] / b[1],
        );
    }
}

/// 原始出站字节里每一帧的包 ID。
fn packet_ids(bytes: &[u8]) -> Vec<i32> {
    use mc_bamboo_protocol::codec::decode_varint;
    let mut rest = bytes;
    let mut ids = Vec::new();
    while !rest.is_empty() {
        let (len, header) = decode_varint(rest).expect("帧长");
        let payload = &rest[header..header + len as usize];
        ids.push(decode_varint(payload).expect("包 ID").0);
        rest = &rest[header + len as usize..];
    }
    ids
}

/// 生物事件按官方的收件人发：伤害和实体事件只给正在跟踪这个实体的玩家
/// （`sendToTrackingPlayersAndSelf`），音效给范围内的玩家（`PlayerList.broadcast`，
/// 音量 1 时 16 格、严格小于）。同一岛上的远处玩家两样都收不到。改坏确认：发给全体
/// （原来的做法）时远处的人会收到，这条测试失败。
///
/// Mob events go to vanilla's recipients: damage and entity events only to the
/// players tracking the entity, sounds to players in range (16 blocks at
/// volume 1, strict). A distant player on the same island gets neither.
#[test]
fn mob_events_reach_trackers_and_sounds_reach_listeners_in_range() {
    use mc_bamboo_blocks::entity::mob::{DamageKind, MobEvent};
    use mc_bamboo_data::packets::play::clientbound::{DAMAGE_EVENT, ENTITY_EVENT, SOUND};

    let mut region = Region::new(2, 20, false);
    let mut sinks = BTreeMap::new();
    // 1：跟踪着；2：没跟踪、离音源 15.9 格；3：没跟踪、离音源 16 格整；4：很远。
    // 1 tracks; 2 does not, 15.9 blocks from the sound; 3 exactly 16; 4 far.
    for (id, x) in [(1, 0.5), (2, 16.4), (3, 16.5), (4, 500.5)] {
        let sink = Arc::new(Mutex::new(Vec::new()));
        region
            .links
            .add(PlayerId(id), Box::new(RecordingSink(sink.clone())));
        let mut player = player(id, x, 0.5, 2);
        player.set_position(&mut region.player_grid, Vec3::new(x, -60.0, 0.5));
        region.insert_player(player);
        sinks.insert(id, sink);
    }
    let uid = region.entities.spawn_row(entity(0, 0.5, 0.5));
    let public = region.entities.public_at(uid).expect("刚生成").clone();
    let mut tracked = TrackedEntity::new(&Snapshot::of(&public));
    tracked.seen_by.insert(PlayerId(1));
    region.entity_tracking.tracked.insert(uid, tracked);
    let events = vec![(
        uid,
        vec![
            MobEvent::Damage {
                kind: DamageKind::Generic,
                attacker: None,
                direct: None,
            },
            MobEvent::Sound {
                sound: "minecraft:entity.cow.ambient",
                volume: 1.0,
                pitch: 1.0,
                position: Vec3::new(0.5, -60.0, 0.5),
                hostile: false,
                seed: None,
            },
            MobEvent::Death,
        ],
    )];
    let mut global = crate::global::Global::default();
    send_mob_events(
        &mut crate::global_port::GlobalPort::Direct(&mut global),
        &mut region,
        &events,
    );
    region.links.flush();
    let received = |id: i32| packet_ids(&sinks[&id].lock().expect("没有别人写"));
    assert_eq!(received(1), [DAMAGE_EVENT, SOUND, ENTITY_EVENT]);
    assert_eq!(received(2), [SOUND], "范围内没跟踪的人只听得到声音");
    assert!(received(3).is_empty(), "正好 16 格听不到（严格小于）");
    assert!(received(4).is_empty(), "远处的人什么都收不到");
}

/// 挂在实体身上的音效（官方 `Level.playSound(except, entity, ..)` → `playSeededSound` 的实体
/// 版本）发 `sound_entity`：实体 ID、音源、音量、音高和种子照官方 `ClientboundSoundEntityPacket`
/// 写，收件人按实体位置和音效范围（音量 2 时 32 格、严格小于），`except` 那名玩家不发。
///
/// A sound attached to an entity (vanilla `Level.playSound(except, entity, ..)` → the entity
/// overload of `playSeededSound`) goes out as `sound_entity`: entity id, source, volume, pitch
/// and seed as vanilla `ClientboundSoundEntityPacket` writes them, to the players within the
/// sound's range of the entity (32 blocks at volume 2, strict), leaving out `except`.
#[test]
fn entity_sounds_follow_the_entity_and_skip_the_excepted_player() {
    use mc_bamboo_blocks::entity::mob::MobEvent;
    use mc_bamboo_protocol::packet::play::SoundEntity;

    let mut region = Region::new(2, 20, false);
    let mut sinks = BTreeMap::new();
    // 1：发起交互的玩家（被排除）；2：离 31.9 格；3：离 32 格整。
    // 1 interacted (excluded); 2 is 31.9 blocks away; 3 exactly 32.
    for (id, x) in [(1, 1.5), (2, 32.4), (3, 32.5)] {
        let sink = Arc::new(Mutex::new(Vec::new()));
        region
            .links
            .add(PlayerId(id), Box::new(RecordingSink(sink.clone())));
        let mut player = player(id, x, 0.5, 2);
        player.set_position(&mut region.player_grid, Vec3::new(x, -60.0, 0.5));
        region.insert_player(player);
        sinks.insert(id, sink);
    }
    let uid = region.entities.spawn_row(entity(0, 0.5, 0.5));
    let events = vec![(
        uid,
        vec![MobEvent::EntitySound(
            mc_bamboo_blocks::level::EntitySound {
                volume: 2.0,
                except: Some(1),
                ..mc_bamboo_blocks::level::EntitySound::new(
                    uid,
                    Vec3::new(0.5, -60.0, 0.5),
                    mc_bamboo_data::sounds::sound_event("minecraft:entity.allay.item_given"),
                    mc_bamboo_data::sounds::NEUTRAL,
                )
            },
        )],
    )];
    let seed = region.sound_seed_generator.clone().source().next_long();
    let mut global = crate::global::Global::default();
    send_mob_events(
        &mut crate::global_port::GlobalPort::Direct(&mut global),
        &mut region,
        &events,
    );
    region.links.flush();
    let expected = encode_frames(&SoundEntity {
        sound: i32::from(mc_bamboo_data::sounds::sound_event(
            "minecraft:entity.allay.item_given",
        )),
        inline: None,
        source: mc_bamboo_data::sounds::NEUTRAL,
        entity_id: uid,
        volume: 2.0,
        pitch: 1.0,
        seed,
    });
    let received = |id: i32| sinks[&id].lock().expect("没有别人写").clone();
    assert!(received(1).is_empty(), "发起交互的玩家不收");
    assert_eq!(received(2), expected);
    assert!(received(3).is_empty(), "正好 32 格听不到（严格小于）");
}

#[test]
fn attached_sounds_follow_the_mob_but_use_range_and_player_exclusion() {
    use mc_bamboo_blocks::entity::mob::MobEvent;
    use mc_bamboo_data::sounds;
    use mc_bamboo_protocol::packet::play::SoundEntity;
    let mut region = Region::new(2, 20, false);
    let mut sinks = BTreeMap::new();
    for (id, x) in [(1, 0.5), (2, 16.4), (3, 16.5), (4, 32.5)] {
        let sink = Arc::new(Mutex::new(Vec::new()));
        region
            .links
            .add(PlayerId(id), Box::new(RecordingSink(sink.clone())));
        region.insert_player(player(id, x, 0.5, 2));
        sinks.insert(id, sink);
    }
    let uid = mc_bamboo_blocks::entity::FIRST_ENTITY_ID;
    let position = Vec3::new(0.5, -60.0, 0.5);
    let mut expected = [Vec::new(), Vec::new(), Vec::new(), Vec::new()];
    let mut global = crate::global::Global::default();
    let seeds = mc_bamboo_blocks::LevelRandom::new(42);
    region.sound_seed_generator = mc_bamboo_blocks::LevelRandom::new(42);
    for (sound, source, volume, except, audience) in [
        (
            "minecraft:item.dye.use",
            sounds::PLAYERS,
            1.0,
            Some(1),
            &[2][..],
        ),
        (
            "minecraft:entity.allay.item_given",
            sounds::NEUTRAL,
            2.0,
            Some(1),
            &[2, 3],
        ),
        (
            "minecraft:entity.sheep.shear",
            sounds::PLAYERS,
            1.0,
            None,
            &[1, 2],
        ),
    ] {
        let event = MobEvent::EntitySound(mc_bamboo_blocks::level::EntitySound {
            volume,
            except,
            ..mc_bamboo_blocks::level::EntitySound::new(
                uid,
                position,
                sounds::sound_event(sound),
                source,
            )
        });
        send_mob_events(
            &mut crate::global_port::GlobalPort::Direct(&mut global),
            &mut region,
            &[(uid, vec![event])],
        );
        let bytes = encode_frames(&SoundEntity {
            sound: i32::from(sounds::sound_event(sound)),
            inline: None,
            source,
            entity_id: uid,
            volume,
            pitch: 1.0,
            seed: seeds.source().next_long(),
        });
        for &id in audience {
            expected[id - 1].extend_from_slice(&bytes);
        }
    }
    region.links.flush();
    for (id, sink) in sinks {
        assert_eq!(
            *sink.lock().unwrap(),
            expected[id as usize - 1],
            "viewer {id}"
        );
    }
}

/// 从致死伤害到两个玩家连接的完整聊天帧。
/// Follow lethal damage through to the complete chat frame on both connections.
#[test]
fn owned_wolf_death_delivers_the_private_chat_frame() {
    use mc_bamboo_blocks::entity::{
        Entity,
        mob::{DamageKind, DamageSource, MobType, tame},
    };
    use mc_bamboo_protocol::{packet::play::SystemChat, text::Component};

    let name = r#"{with:[{insertion:"00000000-0000-0000-0000-000000000011",hover_event:{name:{translate:"entity.minecraft.wolf"},action:"show_entity",id:"minecraft:wolf",uuid:[I;0,0,0,17]},translate:"entity.minecraft.wolf"}],translate:"death.attack.drown"}"#;
    let content = Component::trusted(mc_bamboo_nbt::parse_snbt(name).unwrap());
    let expected = encode_frames(&SystemChat {
        content: &content,
        overlay: false,
    });
    for (owned, show) in [(true, true), (true, false), (false, true)] {
        let mut region = Region::new(2, 20, false);
        Arc::make_mut(&mut region.global.rules).assign(
            mc_bamboo_data::gamerules::SHOW_DEATH_MESSAGES,
            if show { "true" } else { "false" },
        );
        let sinks = [1001, 1002].map(|id| {
            let sink = Arc::new(Mutex::new(Vec::new()));
            region
                .links
                .add(PlayerId(id), Box::new(RecordingSink(sink.clone())));
            region.insert_player(player(id, 200.0, 0.5, 2));
            sink
        });
        let mut wolf = Entity::by_mob_type(MobType::Wolf, Vec3::new(0.5, -60.0, 0.5));
        wolf.set_uuid(17_u128.to_be_bytes());
        let mob = wolf.kind.mob_mut().unwrap();
        if owned {
            tame::tame(mob, 1001_u128.to_be_bytes());
        }
        let id = region.entities.spawn_row(wolf.split());
        let (mut level, ticks) = region.entity_level();
        let mut world = mc_bamboo_blocks::World::new(&mut level, ticks);
        assert!(world.hurt_mob(id, DamageSource::environment(DamageKind::Drown), 100.0));
        let events = region.entities.take_mob_events();
        let mut global = crate::global::Global::default();
        send_mob_events(
            &mut crate::global_port::GlobalPort::Direct(&mut global),
            &mut region,
            &events,
        );
        region.links.flush();
        let owner = sinks[0].lock().unwrap();
        assert_eq!(
            owner.as_slice(),
            if owned && show {
                expected.as_slice()
            } else {
                &[]
            }
        );
        assert!(sinks[1].lock().unwrap().is_empty());
    }
}

#[test]
fn riding_death_reaches_the_remote_owner_queue_once() {
    use crate::global_port::{GlobalEffect, GlobalPort};
    use mc_bamboo_blocks::{
        Effect,
        entity::{
            Entity,
            mob::{DamageKind, DamageSource, MobType, tame},
        },
    };

    let mut region = Region::new(2, 20, false);
    let owner = Uuid::from_u128(1001);
    let mut wolf = Entity::by_mob_type(MobType::Wolf, Vec3::new(0.5, -60.0, 0.5));
    tame::tame(wolf.kind.mob_mut().unwrap(), *owner.as_bytes());
    let id = region.entities.spawn_row(wolf.split());
    let (mut level, ticks) = region.entity_level();
    let mut world = mc_bamboo_blocks::World::new(&mut level, ticks);
    assert!(world.hurt_mob(id, DamageSource::environment(DamageKind::Fall), 100.0));
    for batch in region.entities.take_mob_events() {
        crate::interaction::send_effects(&mut region, None, &[Effect::RidingEvents(batch)]);
    }

    let mut submitted = Vec::new();
    let mut port = GlobalPort::Queued(&mut submitted);
    flush_mob_events(&mut port, &mut region);
    flush_mob_events(&mut port, &mut region);
    assert!(matches!(
        submitted.as_slice(),
        [GlobalEffect::OwnerDeathMessage { owner: recipient, .. }] if *recipient == owner
    ));
}

/// 戴头盔的僵尸：配对包最后是 `set_equipment`（只有头盔一个槽），头盔的护甲修饰符是临时的，
/// 也跟着 `update_attributes` 发出去（官方 `AttributeSnapshot` 带全部修饰符）。
#[test]
fn a_zombie_pairs_with_its_equipment_and_transient_armor() {
    use mc_bamboo_blocks::entity::{Entity, mob::equipment::EquipmentUpdate};
    use mc_bamboo_protocol::packet::play::{EquipmentSlot, SetEquipment};

    let mut zombie = Entity::zombie(Vec3::new(0.5, 64.0, 0.5));
    zombie.id = 7;
    let helmet = ItemStack::new(mc_bamboo_data::items::IRON_HELMET, 1);
    if let Some(mob) = zombie.kind.mob_mut() {
        mob.equipment.set(EquipmentSlot::Head, helmet.clone());
        let update = mob.equipment.detect_updates(&mut mob.attributes);
        assert_eq!(
            update,
            EquipmentUpdate {
                hand_swap: false,
                changes: vec![(EquipmentSlot::Head, helmet.clone())],
            }
        );
    }
    let row = zombie.split();
    let snapshot = Snapshot::of(&row.public);
    let tracked = TrackedEntity::new(&snapshot);
    let packets = tracked.pairing_packets(&snapshot);
    let slots = [(EquipmentSlot::Head, &helmet)];
    let expected = mc_bamboo_protocol::frame::packet_body(&SetEquipment::new(7, &slots).unwrap());
    assert_eq!(packets.last(), Some(&expected));
    let attributes = &packets[packets.len() - 2];
    let needle = b"minecraft:armor.helmet";
    assert!(
        attributes
            .windows(needle.len())
            .any(|window| window == needle),
        "the helmet's armor modifier is synced"
    );
}

/// 配对一个骑手：载具的 bundle 以 `set_passengers(自己)` 结尾，骑手的 bundle 以
/// `set_passengers(载具)` 结尾，名单来自本刻全表索引。
///
/// Pairing a jockey: the vehicle ends with `set_passengers(self)` and the rider
/// with `set_passengers(vehicle)`, using the tick-wide index for the list.
#[test]
fn a_jockey_pairs_with_set_passengers_in_both_directions() {
    use mc_bamboo_blocks::entity::{Entity, mob::MobType};
    use mc_bamboo_protocol::packet::play::SetPassengers;

    let vehicle_id = 1 << 24;
    let rider_id = vehicle_id + 1;
    let mut chicken = Entity::by_mob_type(MobType::Chicken, Vec3::new(0.5, 64.0, 0.5));
    chicken.id = vehicle_id;
    let mut zombie = Entity::by_mob_type(MobType::Zombie, Vec3::new(0.5, 64.0, 0.5));
    zombie.id = rider_id;
    zombie.vehicle = Some(vehicle_id);
    chicken.passengers.push(rider_id);
    let chicken = chicken.split();
    let zombie = zombie.split();
    let snapshots = vec![Snapshot::of(&chicken.public), Snapshot::of(&zombie.public)];
    let index = PassengerIndex::of(&snapshots);
    let expected = mc_bamboo_protocol::frame::packet_body(&SetPassengers {
        vehicle: vehicle_id,
        passengers: &[rider_id],
    });
    for snapshot in &snapshots {
        let tracked = TrackedEntity::new(snapshot);
        let packets = tracked.pairing_packets_in(snapshot, &index);
        assert_eq!(packets.last(), Some(&expected));
    }
    // 没有全表索引时骑手那一侧不知道载具的完整名单，宁可不发也不发错。
    let tracked = TrackedEntity::new(&snapshots[1]);
    let packets = tracked.pairing_packets(&snapshots[1]);
    assert!(packets.last() != Some(&expected));
}

/// 海龟的 18、19 变回默认时要发两条布尔，不能落到牛的花色上。
///
/// A turtle's 18 and 19 must fall back to the two booleans, not to the cow
/// variants.
#[test]
fn turtle_metadata_defaults_are_the_two_booleans() {
    use mc_bamboo_blocks::entity::mob::MobType;
    use mc_bamboo_data::entity_types as facts;
    use mc_bamboo_protocol::packet::play::EntityData;

    assert_eq!(
        default_data_for_type(facts::TURTLE_HAS_EGG, MobType::Turtle),
        Some(EntityData::TurtleHasEgg(false))
    );
    assert_eq!(
        default_data_for_type(facts::TURTLE_LAYING_EGG, MobType::Turtle),
        Some(EntityData::TurtleLayingEgg(false))
    );
}

/// 嗅探兽的两项元数据按官方下标同步：非默认时出现在配对包里，变回默认时
/// `default_data_for_type` 发 0，而不是落到牛的花色/叫声上。
///
/// The sniffer's two metadata items sync at the vanilla indices: they appear in
/// the pairing packet when non-default, and `default_data_for_type` sends 0 when
/// they return to default instead of falling through to the cow variants.
#[test]
fn sniffer_metadata_uses_state_and_drop_seed_indices() {
    use mc_bamboo_blocks::entity::{
        Entity,
        mob::{MobType, sniffer},
    };
    use mc_bamboo_data::entity_types as facts;
    use mc_bamboo_protocol::packet::play::EntityData;

    // 非默认：状态 DIGGING(5)、掉种子时刻 120。
    // Non-default: state DIGGING (5) and drop-seed tick 120.
    let mut entity = Entity::by_mob_type(MobType::Sniffer, Vec3::new(0.5, 64.0, 0.5));
    entity.with_mob(|_, mob| {
        mob.sniffer.state = sniffer::State::Digging;
        mob.sniffer.drop_seed_at_tick = 120;
    });
    let data = Snapshot::of(&entity.split().public).data.pairing_values();
    assert!(data.contains(&EntityData::SnifferState(5)));
    assert!(data.contains(&EntityData::SnifferDropSeedAtTick(120)));
    // 没有落到牛的 18/19。
    // They do not fall through to the cow variants at 18/19.
    assert!(!data.iter().any(|item| matches!(
        item,
        EntityData::CowVariant(_) | EntityData::CowSoundVariant(_)
    )));

    // 默认：只有通用项，两项都不发。
    // Default: only the shared items; neither sniffer item is sent.
    let idle = Entity::by_mob_type(MobType::Sniffer, Vec3::new(0.5, 64.0, 0.5));
    let data = Snapshot::of(&idle.split().public).data.pairing_values();
    assert!(!data.iter().any(|item| matches!(
        item,
        EntityData::SnifferState(_) | EntityData::SnifferDropSeedAtTick(_)
    )));

    // 变回默认时发的两条默认值。
    // The two defaults sent when they return to default.
    assert_eq!(
        default_data_for_type(facts::SNIFFER_STATE, MobType::Sniffer),
        Some(EntityData::SnifferState(0))
    );
    assert_eq!(
        default_data_for_type(facts::SNIFFER_DROP_SEED_AT_TICK, MobType::Sniffer),
        Some(EntityData::SnifferDropSeedAtTick(0))
    );
}

/// `ServerEntity.sendChanges`：玩家和生物共用一份乘客名单时，名单变化只发一次
/// `set_passengers`，内容就是这一份名单；名单不变就不再发。
#[test]
fn passenger_list_changes_send_exactly_one_set_passengers() {
    use mc_bamboo_blocks::entity::{Entity, FIRST_ENTITY_ID, mob::MobType};
    use mc_bamboo_protocol::frame::packet_body;
    use mc_bamboo_protocol::packet::play::SetPassengers;

    use crate::{
        inbound::{PlayerId, PlayerSink},
        links::Links,
        outgoing::Outgoing,
    };

    #[derive(Clone, Default)]
    struct Sink(std::sync::Arc<std::sync::Mutex<Vec<u8>>>);
    impl PlayerSink for Sink {
        fn send(&mut self, frames: Outgoing) -> bool {
            self.0.lock().unwrap().extend(frames.to_raw_bytes());
            true
        }
        fn close(&mut self) {}
        fn second_handle(&self) -> Option<Box<dyn PlayerSink>> {
            Some(Box::new(self.clone()))
        }
    }

    let vehicle = 1 << 24;
    let player = 7;
    let mob = FIRST_ENTITY_ID + 1;
    let mut horse = Entity::by_mob_type(MobType::Horse, Vec3::new(8.5, 64.0, 8.5));
    horse.id = vehicle;
    horse.passengers.push(player);
    horse.passengers.push(mob);
    let public = horse.split().public;
    let mut links = Links::default();
    let sink = Sink::default();
    links.add(PlayerId(1), Box::new(sink.clone()));

    let full = packet_body(&SetPassengers {
        vehicle,
        passengers: &[player, mob],
    });
    let snapshot = Snapshot::of(&public);
    let mut tracked = TrackedEntity::new(&snapshot);
    tracked.seen_by.insert(PlayerId(1));
    // 从「空名单」到「玩家 + 生物」：发一次，内容含两份乘客。
    send_changes(&snapshot, &mut tracked, &mut links, &mut Vec::new());
    links.flush();
    let bytes = sink.0.lock().unwrap().clone();
    assert_eq!(
        bytes.windows(full.len()).filter(|w| *w == full).count(),
        1,
        "one set_passengers with the shared list"
    );
    // 名单没变时不再发。
    sink.0.lock().unwrap().clear();
    send_changes(&snapshot, &mut tracked, &mut links, &mut Vec::new());
    links.flush();
    assert!(
        sink.0
            .lock()
            .unwrap()
            .windows(full.len())
            .all(|w| w != full)
    );
}

/// 村民入睡时元数据发出 `Pose::Sleeping` 与 `SleepingPos(Some(pos))`，醒来时回退到
/// `Pose::Standing` 与 `SleepingPos(None)`，客户端能看到村民躺床和起床。
#[test]
fn villager_sleeping_metadata_syncs_pose_and_bed_pos() {
    use mc_bamboo_blocks::entity::{Entity, mob::MobType};
    use mc_bamboo_core::BlockPos;
    use mc_bamboo_protocol::packet::play::{EntityData, Pose};

    let bed = BlockPos::new(4, 64, 2);
    let mut villager = Entity::by_mob_type(MobType::Villager, Vec3::new(4.5, 64.6875, 2.5));
    villager.id = 42;
    villager.with_mob(|_, mob| {
        mob.villager.sleeping = true;
        mob.villager.sleeping_pos = Some(bed);
    });
    let sleeping_public = villager.clone().split().public;
    let sleeping_snap = Snapshot::of(&sleeping_public);
    let sleeping_data = sleeping_snap.data.pairing_values();
    assert!(sleeping_data.contains(&EntityData::Pose(Pose::Sleeping)));
    assert!(sleeping_data.contains(&EntityData::SleepingPos(Some(bed))));

    let mut tracked = TrackedEntity::new(&sleeping_snap);
    // 先消费出生首刻的 `pending_dirty`（含初始血量），再测试起床时的增量元数据。
    let _ = tracked.step(&sleeping_snap, false, false);
    villager.with_mob(|_, mob| {
        mob.villager.sleeping = false;
        mob.villager.sleeping_pos = None;
    });
    let awake_public = villager.split().public;
    let awake_snap = Snapshot::of(&awake_public);
    let packets = tracked.step(&awake_snap, false, false);
    let expected =
        mc_bamboo_protocol::frame::packet_body(&mc_bamboo_protocol::packet::play::SetEntityData {
            entity_id: 42,
            items: &[
                EntityData::Pose(Pose::Standing),
                EntityData::SleepingPos(None),
            ],
        });
    assert!(
        packets.contains(&expected),
        "waking villager should send Pose::Standing + SleepingPos(None)"
    );
    assert_eq!(
        default_data_for_type(14, MobType::Villager),
        Some(EntityData::SleepingPos(None))
    );
}

/// 画和展示框的 `AddEntity` 位置（方块角点）与朝向 `data`、配对元数据以及回到默认值的脏项更新。
#[test]
fn hanging_entities_sync_add_packet_and_metadata_deltas() {
    use mc_bamboo_blocks::entity::{Entity, EntityKind};
    use mc_bamboo_core::{BlockPos, Direction};
    use mc_bamboo_data::{items, painting as painting_data};
    use mc_bamboo_protocol::packet::play::{AddEntity, ENTITY_FLAG_INVISIBLE_BIT, EntityData};

    let pos = BlockPos::new(3, 65, -2);
    let variant = painting_data::id_of("minecraft:kebab").unwrap();
    let mut painting = Entity::painting(pos, Direction::North, variant);
    painting.id = 77;
    let p_public = painting.split().public;
    let p_snap = Snapshot::of(&p_public);
    let p_tracked = TrackedEntity::new(&p_snap);
    let p_pairing = p_tracked.pairing_packets(&p_snap);
    let expected_add = mc_bamboo_protocol::frame::packet_body(&AddEntity {
        entity_id: 77,
        uuid: Uuid::from_bytes(*p_snap.uuid),
        entity_type: mc_bamboo_data::registries::entity_type::PAINTING,
        position: pos.corner(),
        movement: Vec3::default(),
        pitch: 0,
        yaw: pack_degrees(180.0),
        head_yaw: 0,
        data: Direction::North.id(),
    });
    assert!(
        p_pairing.contains(&expected_add),
        "painting AddEntity uses block corner and facing id"
    );
    let p_values = p_snap.data.pairing_values();
    assert!(p_values.contains(&EntityData::HangingDirection(Direction::North)));
    assert!(p_values.contains(&EntityData::PaintingVariant(variant)));

    // ItemFrame: non-default direction, item, rotation, invisible -> reset back to empty & visible.
    let mut frame = Entity::item_frame(pos, Direction::Up, true);
    frame.id = 78;
    if let EntityKind::ItemFrame(f) = &mut frame.kind {
        f.item = ItemStack::new(items::GOLD_INGOT, 1);
        f.rotation = 3;
        f.invisible = true;
    }
    let f_public = frame.clone().split().public;
    let f_snap = Snapshot::of(&f_public);
    let f_values = f_snap.data.pairing_values();
    assert!(f_values.contains(&EntityData::SharedFlags(ENTITY_FLAG_INVISIBLE_BIT)));
    assert!(f_values.contains(&EntityData::HangingDirection(Direction::Up)));
    assert!(f_values.contains(&EntityData::ItemFrameItem(ItemStack::new(
        items::GOLD_INGOT,
        1
    ))));
    assert!(f_values.contains(&EntityData::ItemFrameRotation(3)));

    let mut f_tracked = TrackedEntity::new(&f_snap);
    // 先消费构造首刻的 `pending_dirty`（含非默认朝向），再测清空物品与隐身时的回退包。
    let _ = f_tracked.step(&f_snap, false, false);
    if let EntityKind::ItemFrame(f) = &mut frame.kind {
        f.item = ItemStack::empty();
        f.rotation = 0;
        f.invisible = false;
    }
    let f_cleared_public = frame.split().public;
    let f_cleared_snap = Snapshot::of(&f_cleared_public);
    let packets = f_tracked.step(&f_cleared_snap, false, false);
    let expected_meta =
        mc_bamboo_protocol::frame::packet_body(&mc_bamboo_protocol::packet::play::SetEntityData {
            entity_id: 78,
            items: &[
                EntityData::SharedFlags(0),
                EntityData::ItemFrameItem(ItemStack::empty()),
                EntityData::ItemFrameRotation(0),
            ],
        });
    assert!(
        packets.contains(&expected_meta),
        "clearing item frame must emit default metadata values"
    );
}

fn decor_text_display(text: &str) -> mc_bamboo_blocks::entity::Entity {
    use mc_bamboo_blocks::entity::decor::DecorKind;
    let mut entity = mc_bamboo_blocks::entity::Entity::decor(
        entity_type::TEXT_DISPLAY,
        Vec3::new(2.5, -60.0, 2.5),
    )
    .expect("类型");
    if let Some(data) = entity.decor_mut()
        && let DecorKind::Text { text: data, .. } = &mut data.kind
    {
        data.text = mc_bamboo_nbt::Tag::String(text.to_owned());
    }
    entity
}

/// 改了文字的展示实体要在下一刻发出 index 23；没改过的不发任何东西。
///
/// A display whose text changed sends index 23 next tick; an untouched one sends nothing.
#[test]
fn a_changed_text_is_sent_and_an_idle_one_is_not() {
    let mut entity = decor_text_display("Hello");
    entity.id = 1 << 24;
    let row = entity.clone().split();
    let snapshot = Snapshot::of(&row.public);
    let mut tracked = TrackedEntity::new(&snapshot);
    let _ = tracked.pairing_packets(&snapshot);
    let _ = tracked.step(&snapshot, false, false);
    let idle = tracked.step(&snapshot, false, false);
    assert!(idle.is_empty(), "静止的展示实体不该发包：{idle:?}");
    let mut changed = row.into_entity();
    if let Some(data) = changed.decor_mut()
        && let mc_bamboo_blocks::entity::decor::DecorKind::Text { text, .. } = &mut data.kind
    {
        text.text = mc_bamboo_nbt::Tag::String("Bye".to_owned());
    }
    let row = changed.split();
    let snapshot = Snapshot::of(&row.public);
    let packets = tracked.step(&snapshot, false, false);
    let expected =
        mc_bamboo_protocol::frame::packet_body(&mc_bamboo_protocol::packet::play::SetEntityData {
            entity_id: 1 << 24,
            items: &[EntityData::IndexedComponent {
                index: 23,
                value: mc_bamboo_nbt::Tag::String("Bye".to_owned()),
            }],
        });
    assert_eq!(packets, vec![expected]);
}

#[test]
fn a_pushed_interaction_sends_its_motion_before_the_next_interval() {
    let mut entity = mc_bamboo_blocks::entity::Entity::decor(
        entity_type::INTERACTION,
        Vec3::new(0.0, 64.0, 0.0),
    )
    .unwrap();
    entity.id = 777;
    let row = entity.clone().split();
    let initial = Snapshot::of(&row.public);
    let mut tracked = TrackedEntity::new(&initial);
    let _ = tracked.step(&initial, false, false);
    entity.delta = Vec3::new(0.25, 0.0, 0.0);
    entity.decor_mut().unwrap().push_generation += 1;
    let row = entity.split();
    let pushed = Snapshot::of(&row.public);
    let expected = mc_bamboo_protocol::frame::packet_body(&SetEntityMotion {
        entity_id: pushed.id,
        movement: pushed.delta,
    });
    assert_eq!(tracked.step(&pushed, false, false), vec![expected]);
    assert!(tracked.step(&pushed, false, false).is_empty());
}

/// `ServerEntity.sendChanges` 末尾的 `syncVelocity`（`markHurt`）只发速度包，不改
/// `lastSentMovement`。物品在两次周期之间挨了一下（着火、仙人掌、爆炸里只受伤），这一刻只有
/// 这一个速度包；之后配对的玩家拿到的仍是上次常规发出的零速度；到下一个 20 刻周期，常规检查
/// 拿当前速度和零比，再发一次。以前这一支把基线改成当前速度，周期那次就少发了。
///
/// The `syncVelocity` (`markHurt`) tail of `ServerEntity.sendChanges` only sends; it leaves
/// `lastSentMovement` alone. An item hurt between two intervals (fire, a cactus, a hurt-only
/// blast) gets just that velocity packet; a player paired afterwards still gets the zero
/// velocity last sent regularly; and at the next 20-tick interval the regular check compares
/// the current velocity with zero and sends it again. The branch used to move the baseline to
/// the current velocity, which dropped the interval send.
#[test]
fn a_hurt_velocity_sync_leaves_the_regular_baseline_alone() {
    use mc_bamboo_protocol::packet::play::AddEntity;

    let mut item = mc_bamboo_blocks::entity::Entity::ground_item_with_delta(
        Vec3::new(0.5, 64.0, 0.5),
        ItemStack::new(mc_bamboo_data::items::STONE, 1),
        Vec3::default(),
    );
    item.id = 4243;
    let row = item.clone().split();
    let resting = Snapshot::of(&row.public);
    let mut tracked = TrackedEntity::new(&resting);
    // 第 0 刻是周期刻，送出构造时的脏项；速度仍是零，不发速度包。
    // Tick 0 is an interval tick that flushes the initial dirty items; the velocity stays zero.
    let _ = tracked.step(&resting, false, false);
    let moving = Vec3::new(0.1, 0.0, 0.0);
    item.delta = moving;
    let row = item.split();
    let hurt = Snapshot::of(&row.public);
    let motion = mc_bamboo_protocol::frame::packet_body(&SetEntityMotion {
        entity_id: hurt.id,
        movement: moving,
    });
    assert_eq!(
        tracked.step(&hurt, false, true),
        vec![motion.clone()],
        "tick 1: only the syncVelocity packet"
    );
    let add = mc_bamboo_protocol::frame::packet_body(&AddEntity {
        entity_id: hurt.id,
        uuid: Uuid::from_bytes(*hurt.uuid),
        entity_type: entity_type::ITEM,
        position: hurt.position,
        movement: Vec3::default(),
        pitch: 0,
        yaw: pack_degrees(hurt.yaw),
        head_yaw: 0,
        data: hurt.add_data(),
    });
    assert_eq!(
        tracked.pairing_packets(&hurt)[0],
        add,
        "pairing still carries the last regular velocity"
    );
    for tick in 2..20 {
        assert!(tracked.step(&hurt, false, false).is_empty(), "tick {tick}");
    }
    assert!(
        tracked.step(&hurt, false, false).contains(&motion),
        "tick 20: the regular check sends the velocity again"
    );
}

/// 配对包的速度是上次发出去的速度：官方 `ClientboundAddEntityPacket` 读
/// `ServerEntity.getLastSentMovement()`，`sendChanges` 每发一次 `set_entity_motion` 就把它换掉。
/// 扔出去的物品生成时配对，带的是扔出去的速度；等它停稳、零速度发出去以后才看到它的玩家拿到
/// 的是零，客户端不会把一个停着的物品再扔一遍。
///
/// The pairing packet carries the velocity last sent: vanilla's `ClientboundAddEntityPacket`
/// reads `ServerEntity.getLastSentMovement()`, which `sendChanges` replaces with every
/// `set_entity_motion`. A thrown item paired as it spawns carries the throw; a player who
/// first sees it after it came to rest and the zero velocity went out gets zero, so the
/// client does not throw a resting item again.
#[test]
fn a_later_pairing_carries_the_velocity_last_sent() {
    use mc_bamboo_protocol::packet::play::AddEntity;

    let throw = Vec3::new(0.3, 0.2, -0.1);
    let mut item = mc_bamboo_blocks::entity::Entity::ground_item_with_delta(
        Vec3::new(0.5, 64.0, 0.5),
        ItemStack::new(mc_bamboo_data::items::STONE, 1),
        throw,
    );
    item.id = 4242;
    let row = item.clone().split();
    let thrown = Snapshot::of(&row.public);
    let mut tracked = TrackedEntity::new(&thrown);
    let add = |snapshot: &Snapshot<'_>, movement: Vec3| {
        mc_bamboo_protocol::frame::packet_body(&AddEntity {
            entity_id: snapshot.id,
            uuid: Uuid::from_bytes(*snapshot.uuid),
            entity_type: entity_type::ITEM,
            position: snapshot.position,
            movement,
            pitch: 0,
            yaw: pack_degrees(snapshot.yaw),
            head_yaw: 0,
            data: snapshot.add_data(),
        })
    };
    assert_eq!(tracked.pairing_packets(&thrown)[0], add(&thrown, throw));

    // 落地停稳：这一刻的同步把零速度发出去。
    // At rest: this tick's sync sends the zero velocity.
    item.delta = Vec3::default();
    let row = item.split();
    let resting = Snapshot::of(&row.public);
    let stopped = mc_bamboo_protocol::frame::packet_body(&SetEntityMotion {
        entity_id: resting.id,
        movement: Vec3::default(),
    });
    assert!(tracked.step(&resting, false, false).contains(&stopped));
    assert_eq!(
        tracked.pairing_packets(&resting)[0],
        add(&resting, Vec3::default()),
        "a viewer arriving later must not get the spawn velocity again"
    );
}

#[test]
fn disk_display_waits_for_remote_data_and_pairs_with_the_same_bytes_as_one_island() {
    use crate::{
        command::text::display,
        director_host::MailBudget,
        island::{Island, Islands, MailOrder, MailReport, Posted},
        region::{Region, chunk_content},
    };
    use mc_bamboo_core::{BlockPos, ChunkPos};
    use mc_bamboo_storage::chunk_content::EntityFile;
    use mc_bamboo_world::director::{Desired, Event, HOME_REGION};
    use std::collections::BTreeSet;

    let pos = ChunkPos::new(0, 0);
    let remote_pos = BlockPos::new(162, -60, 2);
    let make_column = move || {
        let mut source = Region::new(2, 20, false);
        source
            .chunks
            .set_block(BlockPos::new(2, -60, 2), mc_bamboo_data::blocks::CHEST);
        source.chunks.finish_light_updates();
        let column = source
            .take_columns(&BTreeSet::from([pos]))
            .unwrap()
            .remove(&pos)
            .unwrap();
        let chunk = chunk_content::encode(&column, pos).unwrap().chunk;
        let mut file = EntityFile::empty(pos);
        file.entities.push(mc_bamboo_nbt::parse_snbt(r#"{id:"minecraft:text_display",Pos:[2d,-60d,2d],CustomName:"First",UUID:[I;1,2,3,4],text:{text:"",extra:[{nbt:"id",block:"~ ~ ~",interpret:1b},{nbt:"id",block:"~160 ~ ~",interpret:1b},{selector:"@a"}]}}"#).unwrap());
        chunk_content::decode(pos, &chunk, file.encode().as_ref())
            .unwrap()
            .column
    };
    let deliver = move |column, generation| Posted::Deliver {
        pos,
        column,
        generation,
        desired: Desired::new(31, 31),
    };
    let order = MailOrder {
        demand: Default::default(),
        centers: vec![pos],
        skip_reclaims: false,
    };
    let run = move |multiple: bool| {
        let (_, mut home, viewer) = crate::command::tests::world_with("Observer", 2);
        home.chunks = mc_bamboo_world::store::ChunkStore::loaded();
        home.chunks.load(
            remote_pos.chunk(),
            Box::new(mc_bamboo_world::column::ChunkColumn::from_template()),
        );
        assert!(
            home.chunks
                .set_block(remote_pos, mc_bamboo_data::blocks::BARREL)
        );
        home.chunks.finish_light_updates();
        let mut islands = Islands::new(Box::new(Island::new(
            HOME_REGION,
            home,
            MailBudget::default(),
        )));
        let mut letters = vec![deliver(make_column(), 3)];
        let mut report = MailReport::default();
        if multiple {
            let home = islands.home_mut();
            let random = home
                .region
                .derive_island_random(0, crate::island_partition::SectionPos::new(1, 0));
            let other = home
                .split_off_island_boxed(
                    1,
                    &BTreeSet::from([remote_pos.chunk()]),
                    &BTreeSet::from([viewer]),
                    random,
                )
                .unwrap();
            islands.insert(other);
            let away = islands.slot_mut(1).unwrap().take(1);
            assert!(islands.take_mail(HOME_REGION, &mut letters, &order, &mut report));
            assert!(!islands.take_mail(HOME_REGION, &mut letters, &order, &mut report));
            assert!(report.is_empty());
            let home = &islands.get(HOME_REGION).unwrap().region;
            assert!(!home.chunks.is_loaded(pos));
            assert!(home.entities.ids().is_empty());
            let plain = ChunkPos::new(-8, 0);
            letters.push(Posted::Deliver {
                pos: plain,
                generation: 1,
                desired: Desired::new(31, 31),
                column: Box::new(crate::region::RegionColumn::from_template()),
            });
            assert!(!islands.take_mail(HOME_REGION, &mut letters, &order, &mut report));
            assert_eq!(report.moves, [(plain, true)]);
            report = MailReport::default();
            letters.push(Posted::Reclaim(vec![(pos, 3)]));
            assert!(!islands.take_mail(HOME_REGION, &mut letters, &order, &mut report));
            let Event::Returned {
                generation: 3,
                column: Some(raw),
                ..
            } = report.events.pop().unwrap()
            else {
                panic!("原代数应退回待交付柱");
            };
            assert!(raw.has_pending_reads());
            let saved = chunk_content::encode(&raw, pos).unwrap();
            let raw = chunk_content::decode(pos, &saved.chunk, saved.entities.as_ref())
                .unwrap()
                .column;
            letters.push(deliver(raw, 4));
            assert!(islands.take_mail(HOME_REGION, &mut letters, &order, &mut report));
            islands.slot_mut(1).unwrap().put(away);
        }
        let next = ChunkPos::new(1, 0);
        let chunk = chunk_content::encode(&crate::region::RegionColumn::from_template(), next)
            .unwrap()
            .chunk;
        let mut file = EntityFile::empty(next);
        file.entities.push(mc_bamboo_nbt::parse_snbt(r#"{id:"minecraft:text_display",Pos:[17d,-60d,2d],text:{selector:"@e[type=text_display,name=First]"}}"#).unwrap());
        let column = chunk_content::decode(next, &chunk, file.encode().as_ref())
            .unwrap()
            .column;
        letters.push(Posted::Deliver {
            pos: next,
            column,
            generation: 1,
            desired: Desired::new(31, 31),
        });
        assert!(!islands.take_mail(HOME_REGION, &mut letters, &order, &mut report));
        assert_eq!(report.moves, [(pos, true), (next, true)]);
        let region = &mut islands.get_mut(HOME_REGION).unwrap().region;
        assert!(region.dirty.entity_marks().contains(&pos));
        let ids = region.entities.ids();
        let later = region.entities.get(ids[1]).unwrap().split();
        assert!(display::text(&later).unwrap().to_snbt().contains("First"));
        let uid = ids[0];
        let row = region.entities.get(uid).unwrap().split();
        let text = display::text(&row).unwrap();
        let encoded = text.to_snbt();
        for name in ["minecraft:chest", "minecraft:barrel", "Observer"] {
            assert!(encoded.contains(name), "{name}: {encoded}");
        }
        let snapshot = Snapshot::of(&row.public);
        let packets = TrackedEntity::new(&snapshot).pairing_packets(&snapshot);
        region.chunks.finish_light_updates();
        let column = region
            .reclaim_columns(&BTreeSet::from([pos]))
            .unwrap()
            .remove(&pos)
            .unwrap();
        let saved = chunk_content::encode(&column, pos).unwrap();
        let reread = chunk_content::decode(pos, &saved.chunk, saved.entities.as_ref())
            .unwrap()
            .column;
        assert!(!reread.has_pending_reads());
        assert_eq!(display::text(&reread.entities().rows()[0]), Some(text));
        if multiple {
            let away = islands.slot_mut(1).unwrap().take(2);
            let mut report = MailReport::default();
            letters.push(deliver(reread, 5));
            assert!(!islands.take_mail(HOME_REGION, &mut letters, &order, &mut report));
            assert_eq!(report.moves, [(pos, true)]);
            islands.slot_mut(1).unwrap().put(away);
        }
        packets
    };
    crate::world::with_stack(move || assert_eq!(run(false), run(true)));
}

/// 手工跑的微基准，照 islands-8 的一个岛：`BENCH_PLAYERS`（缺省 10）名玩家在 (8.5, 8.5) 半径
/// 8 格里游走（每刻 0.215 格），`BENCH_DROPS`（缺省 256）个掉落物每行 16 个、间距 2 格摆在约
/// 60–100 格外，`BENCH_MOBS`（缺省 90）只牛和僵尸散在 100 格内、每刻都挪一点。每刻照正式顺序推进区块视图和发区块（不计时），
/// 再计一次 `sync` 加刷出。`BENCH_ROUNDS` 轮（缺省 4）× `BENCH_TICKS` 刻（缺省 400）。
/// 用法：`cargo test -p mc-bamboo-game --release --lib
/// entity_tracking::tests::island_tracking_bench -- --ignored --nocapture`。
///
/// Manual microbenchmark shaped like one islands-8 island: `BENCH_PLAYERS`
/// (10) players wandering within 8 blocks of (8.5, 8.5) at 0.215 blocks a
/// tick, `BENCH_DROPS` (256) drops 16 a row 2 blocks apart some 60-100 blocks
/// away, and `BENCH_MOBS` (90) cows and zombies within 100 blocks that all
/// move a little every tick.
/// Each tick advances chunk views and chunk sending as the server does
/// (untimed), then times one `sync` plus flush.
#[test]
#[ignore = "手工跑的微基准"]
fn island_tracking_bench() {
    use std::time::{Duration, Instant};

    use mc_bamboo_blocks::entity::{Entity, mob::MobType};

    let number = |name: &str, default: u64| {
        std::env::var(name)
            .ok()
            .and_then(|value| value.parse().ok())
            .unwrap_or(default)
    };
    let mobs = number("BENCH_MOBS", 90);
    let count = i32::try_from(number("BENCH_PLAYERS", 10)).expect("人数不大");
    let drops = i32::try_from(number("BENCH_DROPS", 256)).expect("掉落物不多");
    let rounds = number("BENCH_ROUNDS", 4);
    let ticks = number("BENCH_TICKS", 400);
    let mut rng = Rng(20_261_204);
    let center = (8.5, 8.5);
    // 起点排成方阵：人少时每行 4 个，人多时每行 9 个，都在游走半径以内。
    // Start in a grid: 4 a row for few players, 9 for many, inside the wander radius.
    let columns = if count <= 12 { 4 } else { 9 };
    let rows = (count + columns - 1) / columns;
    let players: Vec<(i32, f64, f64, i8)> = (0..count)
        .map(|bot| {
            let x = center.0 + f64::from(bot % columns) - f64::from(columns - 1) / 2.0;
            let z = center.1 + f64::from(bot / columns) - f64::from(rows - 1) / 2.0;
            (1 + bot, x, z, 8)
        })
        .collect();
    let mut positions: Vec<(f64, f64)> = players.iter().map(|&(_, x, z, _)| (x, z)).collect();
    let mut pair = Pair::new(8, &players);
    pair.settle_chunks();
    for index in 0..drops {
        let x = 64.0 + 2.0 * f64::from(index % 16) + 0.5;
        let z = -16.0 + 2.0 * f64::from(index / 16) + 0.5;
        pair.spawn(0, x, z);
    }
    let mut herd = Vec::new();
    for index in 0..mobs {
        let kind = if index % 2 == 0 {
            MobType::Cow
        } else {
            MobType::Zombie
        };
        let x = f64::from((rng.below(200) as i32) - 100) + 0.5;
        let z = f64::from((rng.below(200) as i32) - 100) + 0.5;
        herd.push(pair.spawn_entity(Entity::by_mob_type(kind, Vec3::new(x, -60.0, z))));
    }
    let region = &mut pair.new;
    let tick_once = |region: &mut Region, rng: &mut Rng, positions: &mut [(f64, f64)]| {
        for (index, (x, z)) in positions.iter_mut().enumerate() {
            let angle = rng.below(360) as f64 * std::f64::consts::PI / 180.0;
            let (mut nx, mut nz) = (*x + 0.215 * angle.cos(), *z + 0.215 * angle.sin());
            if (nx - center.0).hypot(nz - center.1) > 8.0 {
                (nx, nz) = (*x - 0.215 * angle.cos(), *z - 0.215 * angle.sin());
            }
            (*x, *z) = (nx, nz);
            let id = PlayerId(1 + index as i32);
            region
                .players
                .get_mut(&id)
                .expect("玩家已进服")
                .set_position(&mut region.player_grid, Vec3::new(nx, -60.0, nz));
        }
        for &uid in &herd {
            let step = (rng.below(200) as f64 - 100.0) / 1000.0;
            let turn = rng.below(4) == 0;
            region
                .entities
                .with_mut(uid, |entity| {
                    entity.position.x += step;
                    entity.position.z -= step / 2.0;
                    entity.delta = Vec3::new(step, 0.0, -step / 2.0);
                    if turn {
                        entity.y_rot += 10.0;
                    }
                })
                .expect("生物还在");
        }
        crate::chunk_tracking::update_views(region);
        crate::chunk_tracking::send_chunks(region);
        region.links.flush();
        for player in region.players.values_mut() {
            player.chunks.sender.fill_quota_for_test();
        }
        let started = Instant::now();
        sync(region);
        region.links.flush();
        started.elapsed()
    };
    for _ in 0..40 {
        tick_once(region, &mut rng, &mut positions);
    }
    for round in 0..rounds {
        let mut spent = Duration::ZERO;
        for _ in 0..ticks {
            spent += tick_once(region, &mut rng, &mut positions);
            for (a, b) in pair.sinks.values() {
                a.lock().expect("假 sink 的锁").clear();
                b.lock().expect("假 sink 的锁").clear();
            }
        }
        println!(
            "ISLAND-TRACKING-BENCH round={round} players={count} entities={} mobs={mobs} \
             sync={:.3}us",
            u64::try_from(drops).expect("不是负数") + mobs,
            spent.as_secs_f64() * 1e6 / ticks as f64
        );
    }
}

/// 地上掉落物被合并/拾取变空堆时，index 8 必须发空 `ItemStack`（序列化器 7），
/// 不能落到 `LivingEntity.DATA_LIVING_ENTITY_FLAGS`（字节序列化器 0），否则客户端
/// `SynchedEntityData.assignValue` 直接抛 `IllegalStateException` 崩溃。
/// 同时覆盖其余非生物实体的回默认序列化器（不祥物品生成器、烟花、TNT、经验球、凋灵头、三叉戟）。
/// 全部实体类型对官方同步数据表的逐槽核对在 `mc-bamboo-vanilla entity-data`。
///
/// Emptying a ground item entity must emit an empty `ItemStack` (serializer 7) at
/// index 8 rather than falling through to `LivingEntity.DATA_LIVING_ENTITY_FLAGS`
/// (byte serializer 0), which crashes vanilla `SynchedEntityData.assignValue`.
/// Also covers default resets for other non-mob entities. Every entity type is checked
/// slot by slot against the official tables by `mc-bamboo-vanilla entity-data`.
#[test]
fn non_mob_metadata_resets_use_matching_serializers() {
    use mc_bamboo_blocks::entity::{
        Entity, PrimedTnt, firework_rocket::FireworkRocketPublic, wither_skull::WitherSkullPublic,
    };
    use mc_bamboo_protocol::{frame::packet_body, packet::play::SetEntityData};

    // 1. ItemEntity 变空：必须发出 `EntityData::Item(ItemStack::empty())`。
    let mut item = Entity::ground_item(
        Vec3::new(0.5, 64.0, 0.5),
        ItemStack::new(mc_bamboo_data::items::GRAVEL, 1),
    );
    item.id = 9001;
    let initial_row = item.clone().split();
    let initial = Snapshot::of(&initial_row.public);
    let mut tracked = TrackedEntity::new(&initial);
    let _ = tracked.pairing_packets(&initial);
    let _ = tracked.step(&initial, false, false);

    item.ground_mut().expect("ground item").stack = ItemStack::empty();
    let empty_row = item.split();
    let empty_snapshot = Snapshot::of(&empty_row.public);
    let packets = tracked.step(&empty_snapshot, false, false);
    let expected = packet_body(&SetEntityData {
        entity_id: 9001,
        items: &[EntityData::Item(ItemStack::empty())],
    });
    assert!(
        packets.contains(&expected),
        "emptied ItemEntity must emit EntityData::Item(empty) at slot 8; got {packets:?}"
    );
    let wrong_living = packet_body(&SetEntityData {
        entity_id: 9001,
        items: &[EntityData::LivingFlags(0)],
    });
    assert!(
        !packets.contains(&wrong_living),
        "emptied ItemEntity must never emit LivingFlags(0) at slot 8"
    );

    // 2. 其他非生物实体回默认时的槽位与序列化器。
    let empty_stack = ItemStack::empty();
    assert_eq!(
        default_entity_data(
            &KindData::Item {
                stack: &empty_stack,
                silent: false,
            },
            8
        ),
        Some(EntityData::Item(ItemStack::empty()))
    );
    assert_eq!(
        default_entity_data(&KindData::OminousItemSpawner(&empty_stack), 8),
        Some(EntityData::Item(ItemStack::empty()))
    );
    assert_eq!(
        default_entity_data(&KindData::Tnt { fuse: 80 }, 8),
        Some(EntityData::TntFuse(PrimedTnt::DEFAULT_FUSE))
    );
    assert_eq!(
        default_entity_data(&KindData::ExperienceOrb { value: 0 }, 8),
        Some(EntityData::ExperienceValue(0))
    );
    let skull = WitherSkullPublic {
        acceleration_power: 0.1,
        owner: None,
        dangerous: false,
        pitch: 0.0,
        needs_sync: false,
        sync_velocity: false,
    };
    assert_eq!(
        default_entity_data(&KindData::WitherSkull(&skull), 8),
        Some(EntityData::WitherSkullDangerous(false))
    );
    let firework = FireworkRocketPublic {
        owner: None,
        pitch: 0.0,
        item: ItemStack::empty(),
        attached_to_target: None,
        shot_at_angle: false,
        needs_sync: false,
        sync_velocity: false,
        silent: false,
    };
    // 烟花的物品官方缺省是一枚烟花、总算非默认值，配对时总发，不回默认。
    // A firework's item defaults to one rocket and is always non-default: always
    // paired, never reset.
    assert_eq!(
        default_entity_data(&KindData::FireworkRocket(&firework), 8),
        None
    );
    assert_eq!(
        default_entity_data(&KindData::FireworkRocket(&firework), 9),
        Some(EntityData::FireworksAttached(None))
    );
    assert_eq!(
        default_entity_data(&KindData::FireworkRocket(&firework), 10),
        Some(EntityData::FireworksShotAtAngle(false))
    );
    let trident_row = Entity::trident(Vec3::new(0.5, 64.0, 0.5)).split();
    let trident_snapshot = Snapshot::of(&trident_row.public);
    assert_eq!(
        default_entity_data(&trident_snapshot.data, entity_types::TRIDENT_LOYALTY),
        Some(EntityData::TridentLoyalty(0))
    );
    assert_eq!(
        default_entity_data(&trident_snapshot.data, entity_types::TRIDENT_FOIL),
        Some(EntityData::TridentFoil(false))
    );
}

/// 生物元数据回默认时保留父类槽位（含药水粒子 10 / 11）且不串到牛的 18 / 19。
///
/// Mob metadata resets preserve inherited slots (including effect particles 10 / 11)
/// and never fall through to cow variants at 18 / 19.
#[test]
fn mob_metadata_resets_preserve_base_slots_and_avoid_cow_fallthrough() {
    use mc_bamboo_blocks::entity::mob::MobType;

    for kind in [
        MobType::Creaking,
        MobType::Allay,
        MobType::ZombieVillager,
        MobType::Bee,
        MobType::HappyGhast,
        MobType::Zombie,
        MobType::Villager,
    ] {
        assert_eq!(
            default_data_for_type(10, kind),
            Some(EntityData::EffectParticles(Vec::new())),
            "{kind:?} slot 10"
        );
        assert_eq!(
            default_data_for_type(11, kind),
            Some(EntityData::EffectAmbience(false)),
            "{kind:?} slot 11"
        );
        assert_eq!(
            default_data_for_type(9, kind),
            Some(EntityData::Health(1.0)),
            "{kind:?} slot 9"
        );
    }
    assert_eq!(
        default_data_for_type(16, MobType::ZombieVillager),
        Some(EntityData::Baby(false))
    );
    assert_eq!(
        default_data_for_type(17, MobType::ZombieVillager),
        Some(EntityData::SpecialType(0))
    );
    assert_eq!(
        default_data_for_type(17, MobType::Witch),
        Some(EntityData::WitchUsingItem(false))
    );
    assert_eq!(
        default_data_for_type(17, MobType::Pillager),
        Some(EntityData::WitchUsingItem(false))
    );
    assert_eq!(default_data_for_type(18, MobType::Skeleton), None);
    assert_eq!(default_data_for_type(19, MobType::Skeleton), None);
    assert_eq!(
        default_data_for_type(18, MobType::Cow),
        Some(EntityData::CowVariant(1))
    );
}

/// 爆炸这类在实体自己一刻之外的推动（官方 `push` 置 `needsSync`）靠 `OutsideSync` 的计数
/// 带到追踪器：点燃的 TNT 每 10 刻才同步一次，两个周期之间被推时当刻补发速度；只改速度、
/// 计数不变时要等下一个周期。
///
/// Pushes from outside the entity's own tick (vanilla `push` sets `needsSync`) reach the
/// tracker through the `OutsideSync` counters: a primed TNT syncs every 10 ticks, and a push
/// between two cycles is sent at once; a bare velocity change waits for the next cycle.
#[test]
fn outside_pushes_sync_between_update_intervals() {
    use mc_bamboo_data::packets::play::clientbound::SET_ENTITY_MOTION;

    fn push(pair: &mut Pair, uid: i32, counted: bool) {
        pair.mutate(uid, |public| {
            public.delta = public.delta.add(Vec3::new(0.25, 0.0, 0.0));
            if counted {
                public.outside_sync.pushed = public.outside_sync.pushed.wrapping_add(1);
            }
        });
    }
    fn motion_sent(pair: &mut Pair) -> bool {
        let (bytes, _) = pair.step();
        bytes
            .iter()
            .any(|(_, bytes)| packet_ids(bytes).contains(&SET_ENTITY_MOTION))
    }

    let mut pair = Pair::new(2, &[(1, 0.5, 0.5, 2)]);
    pair.settle_chunks();
    let uid = pair.spawn(2, 2.5, 0.5);
    for _ in 0..12 {
        pair.step();
    }
    // 只改速度：到周期那一刻才发，借此找到周期的相位。
    // A bare velocity change goes out on the cycle tick, which finds the phase.
    push(&mut pair, uid, false);
    let mut waited = 0;
    while !motion_sent(&mut pair) {
        waited += 1;
        assert!(waited < 10, "the cycle sends the velocity within 10 ticks");
    }
    push(&mut pair, uid, false);
    assert!(
        !motion_sent(&mut pair),
        "a bare velocity change waits for the next cycle"
    );
    push(&mut pair, uid, true);
    assert!(motion_sent(&mut pair), "a counted push syncs at once");
}

#[test]
fn late_bat_knockback_reaches_the_next_tracking_pass_once() {
    use mc_bamboo_blocks::entity::{Entity, mob::MobType};
    let mut pair = Pair::new(2, &[(1, 0.5, 0.5, 2)]);
    pair.settle_chunks();
    let uid = pair.spawn_entity(Entity::by_mob_type(
        MobType::Bat,
        Vec3::new(1.5, -60.0, 0.5),
    ));
    pair.step();
    pair.step();
    let movement = Vec3::new(0.25, 0.4, -0.5);
    pair.edit(uid, |entity| {
        entity.delta = movement;
        entity.kind.mob_mut().unwrap().knockback_sync = true;
    });
    assert_eq!(
        pair.step().0[0].1,
        encode_frames(&SetEntityMotion {
            entity_id: uid,
            movement
        })
    );
    assert!(
        !pair
            .new
            .entities
            .get(uid)
            .unwrap()
            .kind
            .mob()
            .unwrap()
            .knockback_sync
    );
    assert!(pair.step().0[0].1.is_empty());
}

#[test]
fn hurt_mob_sends_the_same_velocity_frame_twice_then_consumes_the_mark() {
    use mc_bamboo_blocks::entity::{Entity, mob::MobType};
    let mut pair = Pair::new(2, &[(1, 0.5, 0.5, 2)]);
    pair.settle_chunks();
    let uid = pair.spawn_entity(Entity::by_mob_type(
        MobType::Cow,
        Vec3::new(1.5, -60.0, 0.5),
    ));
    pair.step();
    let movement = Vec3::new(0.25, 0.4, -0.5);
    pair.edit(uid, |entity| {
        entity.delta = movement;
        let mob = entity.kind.mob_mut().unwrap();
        mob.needs_sync = true;
        mob.hurt_marked = true;
    });
    let velocity = encode_frames(&SetEntityMotion {
        entity_id: uid,
        movement,
    });
    assert_eq!(pair.step().0[0].1, velocity.repeat(2));
    assert!(pair.step().0[0].1.is_empty());
    pair.edit(uid, |entity| {
        entity.kind.mob_mut().unwrap().hurt_marked = true
    });
    assert_eq!(pair.step().0[0].1, velocity);
}

#[test]
fn a_ridden_mobs_landing_sound_follows_its_pending_entity_event() {
    use mc_bamboo_blocks::entity::{
        Entity,
        ctx::PreciseCtx,
        mob::{MobEvent, MobType},
    };
    use mc_bamboo_data::packets::play::clientbound::{ENTITY_EVENT, SOUND};
    let mut pair = Pair::new(2, &[(1, 0.5, 0.5, 2)]);
    pair.settle_chunks();
    let uid = pair.spawn_entity(Entity::by_mob_type(
        MobType::Horse,
        Vec3::new(1.5, -60.0, 0.5),
    ));
    pair.step();
    let region = &mut pair.new;
    let mut horse = region.entities.get(uid).unwrap();
    horse
        .kind
        .mob_mut()
        .unwrap()
        .events
        .push(MobEvent::EntityEvent { event: 7 });
    horse.passengers = vec![1].into();
    horse.fall_distance = 2.0;
    let effects = {
        let (mut level, ticks) = region.block_level();
        let mut world = mc_bamboo_blocks::World::new(&mut level, ticks);
        horse.check_client_vehicle_fall(
            &mut PreciseCtx::new(&mut world, uid),
            Vec3::default(),
            true,
        );
        world.drain_effects()
    };
    region
        .entities
        .with_mut(uid, |entity| *entity = horse)
        .unwrap();
    crate::interaction::send_effects(region, None, &effects);
    let mut global = crate::global::Global::default();
    flush_mob_events(
        &mut crate::global_port::GlobalPort::Direct(&mut global),
        region,
    );
    region.links.flush();
    let bytes = pair.sinks[&PlayerId(1)].1.lock().unwrap();
    let packets: Vec<_> = packet_ids(&bytes)
        .into_iter()
        .filter(|id| matches!(*id, ENTITY_EVENT | SOUND))
        .collect();
    assert_eq!(packets, [ENTITY_EVENT, SOUND]);
    assert!(bytes.starts_with(&encode_frames(
        &mc_bamboo_protocol::packet::play::EntityEvent {
            entity_id: uid,
            event: 7,
        }
    )));
}
