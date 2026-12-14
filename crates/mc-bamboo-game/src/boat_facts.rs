//! 船第二期的 Java 对拍取样：菜单标题、生物乘客落位和运输船整棵 NBT 往返。
//!
//! 只在 `oracle-samples` 下编译。`EntityOracle.java` 在官方假世界里取同一组事实，
//! 逐键比较，见 `mc-bamboo-vanilla entity-oracle`。
//!
//! Boat oracle samples: menu title, mob passenger landing and full chest-boat NBT
//! round trip. Compiled only under `oracle-samples`.

use std::sync::{Arc, Mutex};

use mc_bamboo_blocks::{
    WorldBorder,
    archive::{read_entity, write_entity},
    entity::{Entity, EntityKind},
};
use mc_bamboo_core::{BlockPos, Vec3};
use mc_bamboo_data::{blocks, items, registries::entity_type as ids};
use mc_bamboo_nbt::Tag;
use mc_bamboo_protocol::{
    codec::{Reader, decode_varint},
    frame::{MAX_FRAME_LEN, find_frame},
    item::ItemStack,
    packet::play::{ClientInformation, GameMode},
};
use mc_bamboo_world::flat;
use uuid::Uuid;

use crate::{
    Outgoing, PlayerSink, inbound::PlayerId, player::Player, region::Region,
    riding::dismount::boat_dismount_location_for_mob,
};

/// `replay_boat_facts` 的返回值：标题翻译键、生物落位、官方整棵 NBT 往返后的
/// Bamboo 存档标签、被抽中的运输船槽 0 物品、随机源抽数前后的内部种子。
///
/// Results for the Java comparison: translation key, mob landing, the Bamboo
/// archive tag after a full official-NBT round trip, the randomly selected
/// container's slot-0 item and the raw world-random seeds around the draw.
#[derive(Debug, Clone, PartialEq)]
pub struct BoatFactsSample {
    pub title: String,
    pub land_x: i64,
    pub land_y: i64,
    pub land_z: i64,
    pub reloaded: String,
    pub selected_item: i32,
    pub seed_before: i64,
    pub seed_after: i64,
}

#[derive(Clone, Default)]
pub(crate) struct Capture(Arc<Mutex<Vec<u8>>>);

impl Capture {
    pub(crate) fn take(&self) -> Vec<u8> {
        std::mem::take(
            &mut *self
                .0
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner()),
        )
    }
}

impl PlayerSink for Capture {
    fn send(&mut self, frames: Outgoing) -> bool {
        self.0
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .extend(frames.to_raw_bytes());
        true
    }

    fn close(&mut self) {}
}

/// 官方 `Entity.save` 的 NBT → Bamboo `read_entity` → `write_entity` 再写出。
fn archive_round_trip(nbt: &str) -> Result<String, String> {
    let official = mc_bamboo_nbt::parse_snbt(nbt).map_err(|error| format!("{error:?}"))?;
    let row = read_entity(&official, 1 << 24)
        .map_err(|error| format!("{error}"))?
        .ok_or("read_entity returned none")?;
    let entity = row.into_entity();
    let again = write_entity(&entity.split()).map_err(|error| format!("{error}"))?;
    Ok(again.to_snbt())
}

/// 取样用的船、乘客和漏斗状态都走生产代码：
/// `menu::open_entity_container`、`riding::dismount::boat_dismount_location_for_mob`、
/// `hopper::suck_from_entity_container`（由 `World::tick_block_entities` 驱动）、
/// `archive::write_entity` / `read_entity`。
///
/// Every sampled fact goes through production code: `menu::open_entity_container`, the mob
/// boat dismount helper, hopper container selection and the entity archive
/// codecs.
pub fn replay_boat_facts(nbt: &str, seed: i64) -> Result<BoatFactsSample, String> {
    let mut region = Region::new(2, 20, false);
    let id = PlayerId(1);
    let capture = Capture::default();
    region.links.add(id, Box::new(capture.clone()));
    region.insert_player(Player::new(
        id,
        Uuid::from_u128(1),
        "Kitten".to_owned(),
        GameMode::Creative,
        ClientInformation::default(),
        Vec3::new(0.5, f64::from(flat::surface_y()), 0.5),
    ));
    // 官方假世界的脚下是 y=63 的石头；落位逻辑只看这一格和四周。
    for x in -2..=2 {
        for z in -2..=2 {
            region
                .chunks
                .set_block(BlockPos::new(x, 63, z), blocks::STONE);
        }
    }
    let at = Vec3::new(0.5, 64.0, 0.5);
    let first = region.entities.spawn(Entity::boat(ids::OAK_CHEST_BOAT, at));
    let second = region
        .entities
        .spawn(Entity::boat(ids::SPRUCE_CHEST_BOAT, at));
    for (uid, item) in [(first, items::DIAMOND), (second, items::BREAD)] {
        region.entities.with_mut(uid, |entity| {
            if let EntityKind::Boat(data) = &mut entity.kind {
                data.chest.as_mut().expect("chest boat").items[0] = ItemStack::new(item, 3);
            }
        });
    }

    // 1. 打开运输船菜单，从真实的 OpenScreen 包里读出标题翻译键。
    if !crate::menu::open_entity_container(&mut region, id, first) {
        return Err("open_entity_container failed".to_owned());
    }
    region.links.flush();
    let bytes = capture.take();
    let mut rest = bytes.as_slice();
    let mut title = None;
    while let Ok(Some(bounds)) = find_frame(rest, MAX_FRAME_LEN) {
        let end = bounds.header_len + bounds.payload_len;
        let payload = &rest[bounds.header_len..end];
        if let Ok((packet_id, consumed)) = decode_varint(payload)
            && packet_id == mc_bamboo_data::packets::play::clientbound::OPEN_SCREEN
        {
            let mut body = Reader::new(&payload[consumed..]);
            let _ = body.varint();
            let _ = body.varint();
            if let Some(tag) = mc_bamboo_nbt::Reader::new(
                body.remaining(),
                mc_bamboo_nbt::Accounter::new(mc_bamboo_nbt::DEFAULT_QUOTA),
            )
            .any_tag()
            .ok()
            .flatten()
                && let Tag::Compound(entries) = tag
            {
                title = entries.into_iter().find_map(|(key, value)| {
                    (key == "translate" && matches!(&value, Tag::String(_))).then(|| match value {
                        Tag::String(text) => text,
                        _ => String::new(),
                    })
                });
            }
        }
        rest = &rest[end..];
    }
    let title = title.ok_or("open screen title not found")?;

    // 3. 生物乘客的落位：猪宽 0.9、高 0.9、朝向 45°，船位置 (0.5, 64, 0.5)。
    let vehicle = region
        .entities
        .public_at(first)
        .ok_or("boat public snapshot missing")?
        .clone();
    let landing = boat_dismount_location_for_mob(
        &region.chunks,
        &WorldBorder::default(),
        0.9,
        0.9,
        45.0,
        0.0,
        64.0,
        vehicle.position,
        1.375,
        vehicle.bounding_box().max_y,
    )
    .ok_or("boat dismount returned none")?;

    // 2. 漏斗上方两艘重叠的运输船：官方 `getEntityContainer` 抽一次 nextInt(2)。
    let hopper = BlockPos::new(0, 63, 0);
    region.chunks.set_block(hopper, blocks::HOPPER);
    {
        let (mut level, ticks) = region.block_level();
        let mut world = mc_bamboo_blocks::World::new(&mut level, ticks);
        world.set_block_entity(Box::new(mc_bamboo_blocks::HopperEntity::new(hopper)));
        world.random().set_seed(seed);
        let seed_before = world.random().seed();
        world.tick_block_entities();
        let seed_after = world.random().seed();
        // 漏斗槽 0 里进来的物品就是被抽中的那只船槽 0 的物品。
        // 漏斗的一格容器由方块实体自己的槽位表提供。
        let contents = world.container_contents(hopper);
        let selected_item = contents
            .first()
            .map(|&(item, _)| item)
            .ok_or("hopper container missing")?;
        let reloaded = archive_round_trip(nbt)?;
        Ok(BoatFactsSample {
            title,
            land_x: landing.x.to_bits() as i64,
            land_y: landing.y.to_bits() as i64,
            land_z: landing.z.to_bits() as i64,
            reloaded,
            selected_item,
            seed_before,
            seed_after,
        })
    }
}

/// 命名载具放置、同步、存档和破坏的对拍字段。
///
/// Placement, metadata, saves and drops for a named vehicle.
pub struct NamedVehicleSample {
    /// 菜单标题。 / Menu title sent to the player.
    pub title: Tag,
    /// 放置后的存档。 / Save immediately after placement.
    pub placed: Tag,
    /// 设置显示名字后的存档。 / Save after enabling name visibility.
    pub visible: Tag,
    /// 读写往返后的存档。 / Save after loading the visible entity.
    pub reloaded: Tag,
    /// 同步的自定义名字。 / Synced custom name.
    pub metadata_name: Tag,
    /// 同步的名字可见性。 / Synced custom-name visibility.
    pub metadata_visible: bool,
    /// 掉出的载具物品 ID 与它的名字。 / Dropped item id and custom name.
    pub drops: Vec<(i32, Option<Tag>)>,
}

/// 走实际物品入口放置载具，再打开容器、同步、存档并破坏。
///
/// Place a named vehicle through its normal item entry point and sample its behaviour.
pub fn replay_named_vehicle(item: i32, name: &Tag) -> Result<NamedVehicleSample, String> {
    use mc_bamboo_blocks::{BlockHit, InteractionResult};
    use mc_bamboo_core::{Direction, Hand};
    use mc_bamboo_data::{packets::play::clientbound, registries::data_component_type};
    use mc_bamboo_protocol::components::{
        ComponentPatch, ComponentValue, PatchEntry, cursor::Cursor, text::checked_component,
    };

    let mut region = Region::new(2, 20, false);
    let id = PlayerId(1);
    let mut player = Player::new(
        id,
        Uuid::from_u128(1),
        "Witness".to_owned(),
        GameMode::Survival,
        ClientInformation::default(),
        Vec3::new(0.5, 65.5, 16.5),
    );
    player.pitch = 90.0;
    let mut patch = ComponentPatch::new();
    let name = checked_component(name).ok_or("invalid custom name for named vehicle scene")?;
    patch.put(
        data_component_type::CUSTOM_NAME,
        PatchEntry::Set(ComponentValue::CustomName(name)),
    );
    let (added, removed) = patch.to_opaque();
    let stack = ItemStack {
        item,
        count: 1,
        added,
        removed,
        bundle_selected: None,
    };
    let hand_slot = player.inventory.hand_slot(Hand::Main);
    player.inventory.slots[hand_slot] = stack.clone();
    let actor = crate::interaction::actor_of(&player, id);
    region.insert_player(player);
    let capture = Capture::default();
    region.links.add(id, Box::new(capture.clone()));
    let rail = BlockPos::new(0, 64, 16);
    region.chunks.set_block(rail.below(), blocks::STONE);
    let is_boat = item == items::OAK_CHEST_BOAT;
    if !is_boat {
        region.chunks.set_block(rail, blocks::RAIL);
    }
    let (mut level, ticks) = region.block_level();
    let result = if is_boat {
        mc_bamboo_blocks::use_item_with_stack(&mut level, ticks, &actor, Hand::Main, &stack)
    } else {
        mc_bamboo_blocks::use_item_on_with_stack(
            &mut level,
            ticks,
            &actor,
            Hand::Main,
            &BlockHit {
                pos: rail,
                face: Direction::Up,
                location: Vec3::new(0.5, 64.0625, 16.5),
                inside: false,
            },
            &stack,
        )
    };
    if result.result != InteractionResult::Success {
        return Err("the named vehicle did not place".to_owned());
    }
    let uid = region
        .entities
        .ids()
        .first()
        .copied()
        .ok_or("named vehicle is missing")?;
    let saved = |region: &Region| {
        let entity = region.entities.get(uid).ok_or("named vehicle is missing")?;
        write_entity(&entity.split()).map_err(|error| error.to_string())
    };
    let placed = saved(&region)?;
    if !crate::menu::open_entity_container(&mut region, id, uid) {
        return Err("named vehicle menu did not open".to_owned());
    }
    region.links.flush();
    let mut title = None;
    let bytes = capture.take();
    let mut rest = bytes.as_slice();
    while let Ok(Some(bounds)) = find_frame(rest, MAX_FRAME_LEN) {
        let end = bounds.header_len + bounds.payload_len;
        let payload = &rest[bounds.header_len..end];
        let (packet, offset) = decode_varint(payload).map_err(|error| format!("{error:?}"))?;
        if packet == clientbound::OPEN_SCREEN {
            let mut body = Cursor::new(&payload[offset..]);
            body.varint().map_err(|error| format!("{error:?}"))?;
            body.varint().map_err(|error| format!("{error:?}"))?;
            title = Some(body.nbt_tag().map_err(|error| format!("{error:?}"))?);
        }
        rest = &rest[end..];
    }
    let title = title.ok_or("named vehicle menu title is missing")?;
    region
        .entities
        .with_mut(uid, |entity| match &mut entity.kind {
            EntityKind::Boat(boat) => boat.custom_name_visible = true,
            EntityKind::Minecart(cart) => cart.custom_name_visible = true,
            _ => {}
        });
    let visible = saved(&region)?;
    let reloaded = read_entity(&visible, uid)
        .map_err(|error| error.to_string())?
        .ok_or("named vehicle did not load")?;
    let snapshot = crate::entity_tracking::Snapshot::of(&reloaded.public);
    let packets = region
        .entity_tracking
        .tracked_for_oracle(&snapshot)
        .pairing_packets(&snapshot);
    let mut metadata_name = None;
    let mut metadata_visible = false;
    for payload in packets {
        let (packet, offset) = decode_varint(&payload).map_err(|error| format!("{error:?}"))?;
        if packet != clientbound::SET_ENTITY_DATA {
            continue;
        }
        let mut data = Cursor::new(&payload[offset..]);
        data.varint().map_err(|error| format!("{error:?}"))?;
        loop {
            match data.bytes(1).map_err(|error| format!("{error:?}"))? {
                [2] => {
                    if data.varint() != Ok(6) || data.bool() != Ok(true) {
                        return Err("unexpected custom name serializer or presence".to_owned());
                    }
                    metadata_name = Some(data.nbt_tag().map_err(|error| format!("{error:?}"))?);
                }
                [3] => {
                    if data.varint() != Ok(8) {
                        return Err("unexpected name visibility serializer".to_owned());
                    }
                    metadata_visible = data.bool().map_err(|error| format!("{error:?}"))?;
                }
                [255] => break,
                index => return Err(format!("unexpected named vehicle metadata index {index:?}")),
            }
        }
    }
    let reloaded = write_entity(&reloaded).map_err(|error| error.to_string())?;
    crate::player_hurt::hurt_vehicle(&mut region, id, uid, 5.0);
    let drops = region
        .entities
        .iter()
        .filter_map(|entity| {
            let stack = &entity.ground()?.stack;
            Some((
                stack.item,
                mc_bamboo_blocks::entity::hanging::stack_custom_name(stack),
            ))
        })
        .collect();
    Ok(NamedVehicleSample {
        title,
        placed,
        visible,
        reloaded,
        metadata_name: metadata_name.ok_or("custom name metadata missing")?,
        metadata_visible,
        drops,
    })
}

/// 玩家攻击船 / 矿车的取样结果：存活、掉落、游戏事件与幽匿感测体 12 刻读数。
///
/// Sample from a player attacking a boat or minecart: survival, drops, game events
/// and 12 ticks of a nearby sculk sensor.
#[derive(Debug, Clone, PartialEq)]
pub struct VehicleAttackSample {
    pub target_alive: bool,
    pub drops: Vec<i32>,
    pub events: Vec<(mc_bamboo_blocks::game_event::GameEvent, Vec3)>,
    pub sensor_frames: Vec<[i32; 3]>,
}

/// 在真实 `Region` 里让玩家走 `player_hurt::hurt_vehicle` 打载具，观察游戏事件和幽匿感测体响应。
///
/// Attack a boat or minecart through the real `player_hurt::hurt_vehicle` path inside a
/// `Region` and record game events and sensor frames.
pub fn replay_vehicle_attack(is_boat: bool, creative: bool, amount: f32) -> VehicleAttackSample {
    use mc_bamboo_blocks::{
        BlockState,
        behaviour::misc::sculk_entity::{SculkSensorEntity, create_block_entity},
        entity::minecart::MinecartKind,
        state::{POWER, SCULK_SENSOR_PHASE, SculkSensorPhase},
    };

    let mut region = Region::new(2, 20, false);
    let sensor = BlockPos::new(10, 64, 0);
    for x in 0..=11 {
        for z in -2..=2 {
            region
                .chunks
                .set_block(BlockPos::new(x, 63, z), blocks::OBSIDIAN);
        }
    }
    region
        .chunks
        .set_block(sensor, BlockState(blocks::SCULK_SENSOR).default_state().0);
    let id = PlayerId(1);
    let player = Player::new(
        id,
        Uuid::from_u128(1),
        "VehicleDieOracle".to_owned(),
        if creative {
            GameMode::Creative
        } else {
            GameMode::Survival
        },
        ClientInformation::default(),
        Vec3::new(3.0, 64.0, 0.5),
    );
    region.insert_player(player);
    let capture = Capture::default();
    region.links.add(id, Box::new(capture));

    let uid = {
        let (mut level, ticks) = region.block_level();
        let mut world = mc_bamboo_blocks::World::new(&mut level, ticks);
        world.set_block_entity(create_block_entity(sensor, false));
        let entity = if is_boat {
            Entity::boat(ids::OAK_BOAT, Vec3::new(4.5, 64.0, 0.5))
        } else {
            Entity::minecart(MinecartKind::Rideable, Vec3::new(4.5, 64.0, 0.5))
        };
        world.spawn_entity(entity)
    };
    region.game_event_listeners.observed = Some(Vec::new());
    crate::player_hurt::hurt_vehicle(&mut region, id, uid, amount);
    let target_alive = region
        .entities
        .public_at(uid)
        .is_some_and(|public| !public.removed);
    let mut drops: Vec<i32> = region
        .entities
        .iter()
        .filter_map(|entity| Some(entity.ground()?.stack.item))
        .collect();
    drops.sort_unstable();
    let events = region
        .game_event_listeners
        .observed
        .take()
        .unwrap_or_default()
        .into_iter()
        .map(|(event, at, _)| (event, at))
        .collect();
    let mut sensor_frames = Vec::with_capacity(12);
    for step in 1..=12_i64 {
        let now = step;
        let (mut level, ticks) = region.block_level();
        ticks.set_time(now);
        let _ = mc_bamboo_blocks::run_due_ticks(&mut level, ticks, now);
        let _ = mc_bamboo_blocks::run_block_entity_tick(&mut level, ticks);
        let world = mc_bamboo_blocks::World::new(&mut level, ticks);
        let state = world.block_state(sensor);
        let phase = match state.get(SCULK_SENSOR_PHASE) {
            SculkSensorPhase::Inactive => 0,
            SculkSensorPhase::Active => 1,
            SculkSensorPhase::Cooldown => 2,
        };
        let power = state.get(POWER);
        let freq = world
            .block_entity::<SculkSensorEntity>(sensor)
            .map(|entity| entity.last_frequency())
            .unwrap_or(0);
        sensor_frames.push([phase, power, freq]);
    }
    VehicleAttackSample {
        target_alive,
        drops,
        events,
        sensor_frames,
    }
}

/// 玩家攻击运输船、运输矿车、TNT 矿车的取样：存活、伤害、引信、按生成顺序的掉落、音效、
/// 实体事件和游戏事件（有无来源）。
///
/// Sample from a player hitting a chest boat, chest minecart or TNT minecart.
#[derive(Debug, Clone, PartialEq)]
pub struct VehiclePlayerHurtSample {
    pub target_alive: bool,
    pub damage: f32,
    pub fuse: i32,
    pub drops: Vec<[i32; 2]>,
    pub sounds: Vec<i32>,
    pub entity_events: Vec<i32>,
    pub events: Vec<(mc_bamboo_blocks::game_event::GameEvent, bool)>,
}

/// 在真实 `Region` 里让玩家走 `player_hurt::hurt_vehicle` 打 `name` 指定的载具
/// （`chest_boat`、`chest_minecart`、`tnt_minecart_moving`、`tnt_minecart_still`，带
/// `_creative` 后缀时是创造模式）。
///
/// Hit the vehicle `name` names through the real `player_hurt::hurt_vehicle` path.
pub fn replay_vehicle_player_hurt(name: &str) -> VehiclePlayerHurtSample {
    use mc_bamboo_blocks::{
        Effect,
        entity::{JavaRandom, minecart::MinecartKind},
    };

    let creative = name.ends_with("_creative");
    let mut region = Region::new(2, 20, false);
    for x in 0..=11 {
        for z in -2..=2 {
            region
                .chunks
                .set_block(BlockPos::new(x, 63, z), blocks::OBSIDIAN);
        }
    }
    let id = PlayerId(1);
    let player = Player::new(
        id,
        Uuid::from_u128(1),
        "VehicleHurtOracle".to_owned(),
        if creative {
            GameMode::Creative
        } else {
            GameMode::Survival
        },
        ClientInformation::default(),
        Vec3::new(3.0, 64.0, 0.5),
    );
    region.insert_player(player);
    region.links.add(id, Box::new(Capture::default()));

    let at = Vec3::new(4.5, 64.0, 0.5);
    let uid = {
        let (mut level, ticks) = region.block_level();
        let mut world = mc_bamboo_blocks::World::new(&mut level, ticks);
        let mut entity = if name.contains("_chest_boat") {
            let mut boat = Entity::boat(ids::OAK_CHEST_BOAT, at);
            if let EntityKind::Boat(data) = &mut boat.kind
                && let Some(chest) = data.chest.as_mut()
            {
                chest.items[0] = ItemStack::new(items::DIAMOND, 3);
                chest.items[5] = ItemStack::new(items::BREAD, 1);
                chest.items[26] = ItemStack::new(items::IRON_INGOT, 7);
            }
            boat
        } else if name.contains("_chest_minecart") {
            let mut cart = Entity::minecart(MinecartKind::Chest, at);
            if let EntityKind::Minecart(data) = &mut cart.kind {
                data.items[1] = ItemStack::new(items::EMERALD, 2);
                data.items[20] = ItemStack::new(items::APPLE, 4);
            }
            cart
        } else {
            let mut cart = Entity::minecart(MinecartKind::Tnt, at);
            if name.ends_with("_moving") {
                cart.delta = Vec3::new(0.3, 0.0, 0.0);
            }
            cart
        };
        entity.random = JavaRandom::new(91);
        let uid = world.spawn_entity(entity);
        world.with_entity_mut(uid, &mut |entity| entity.random = JavaRandom::new(91));
        uid
    };
    let before: Vec<i32> = region.entities.iter().map(|entity| entity.id).collect();
    region.game_event_listeners.observed = Some(Vec::new());
    let amount = if creative { 1.0 } else { 5.0 };
    let effects = crate::player_hurt::hurt_vehicle_effects(&mut region, id, uid, amount);
    crate::interaction::send_effects(&mut region, Some(id), &effects);

    let mut sounds = Vec::new();
    let mut entity_events = Vec::new();
    for effect in &effects {
        match effect {
            Effect::Sound { sound, .. } => sounds.push(*sound),
            Effect::EntityEvent { event, .. } => entity_events.push(i32::from(*event)),
            _ => {}
        }
    }
    let target = region.entities.iter().find(|entity| entity.id == uid);
    let target_alive = target.as_ref().is_some_and(|entity| !entity.removed);
    let (damage, fuse) = target.map_or((0.0, -1), |entity| match &entity.kind {
        EntityKind::Boat(boat) => (boat.damage, -1),
        EntityKind::Minecart(cart) => (
            cart.damage,
            if cart.kind() == MinecartKind::Tnt {
                cart.fuse
            } else {
                -1
            },
        ),
        _ => (0.0, -1),
    });
    let mut spawned: Vec<(i32, [i32; 2])> = region
        .entities
        .iter()
        .filter(|entity| !before.contains(&entity.id))
        .filter_map(|entity| {
            let stack = &entity.ground()?.stack;
            Some((entity.id, [stack.item, stack.count]))
        })
        .collect();
    spawned.sort_unstable_by_key(|(uid, _)| *uid);
    let events = region
        .game_event_listeners
        .observed
        .take()
        .unwrap_or_default()
        .into_iter()
        .map(|(event, _, context)| (event, context.source_entity.is_some()))
        .collect();
    VehiclePlayerHurtSample {
        target_alive,
        damage,
        fuse,
        drops: spawned.into_iter().map(|(_, drop)| drop).collect(),
        sounds,
        entity_events,
        events,
    }
}

/// 依附实体 / 盔甲架在幽匿催发体旁边被摧毁的取样结果。
///
/// Sample from destroying a block-attached entity or armour stand beside a sculk catalyst.
#[derive(Debug, Clone, PartialEq)]
pub struct CatalystAttachedSample {
    pub bloom: bool,
    pub bloom_sounds: usize,
    pub cursors: Vec<[i32; 7]>,
    pub sculk_blocks: usize,
}

/// 在真实 `Region` 里放一台幽匿催发体和目标实体（画 / 两幅画 / 盔甲架），
/// 跑破坏动作和 8 刻催发体 `tick`，检查催发体是否 `bloom`、充能游标与幽匿蔓延。
///
/// Place a sculk catalyst and target entity in a real `Region`, run the break action
/// and 8 catalyst ticks, and observe `bloom`, bloom sounds, charge cursors and sculk spread.
pub fn replay_catalyst_attached(name: &str) -> CatalystAttachedSample {
    use mc_bamboo_blocks::{
        BlockState, Effect,
        behaviour::misc::sculk_catalyst::{SculkCatalystEntity, create_block_entity},
        entity::{
            hanging::HangingHurt,
            mob::{DamageKind, DamageSource, MobType},
        },
        state::BLOOM,
    };
    use mc_bamboo_core::Direction;
    use mc_bamboo_data::{gamerules, sounds};

    let mut region = Region::new(2, 20, false);
    if name.ends_with("_keep_inv") {
        let _ = std::sync::Arc::make_mut(&mut region.global.rules)
            .assign(gamerules::KEEP_INVENTORY, "true");
    }
    let catalyst = BlockPos::new(6, 63, 1);
    for x in 0..=10 {
        for z in -2..=4 {
            region
                .chunks
                .set_block(BlockPos::new(x, 63, z), blocks::STONE);
        }
    }
    for x in 3..=6 {
        for y in 64..=65 {
            region
                .chunks
                .set_block(BlockPos::new(x, y, 0), blocks::STONE);
        }
    }
    if name == "catalyst_attached_tnt_painting" {
        region
            .chunks
            .set_block(BlockPos::new(4, 64, 0), blocks::OBSIDIAN);
    }
    region.chunks.set_block(
        catalyst,
        BlockState(blocks::SCULK_CATALYST).default_state().0,
    );

    let id = PlayerId(1);
    let mut player = Player::new(
        id,
        Uuid::from_u128(1),
        "CatalystOracle".to_owned(),
        GameMode::Survival,
        ClientInformation::default(),
        Vec3::new(4.5, 64.0, 2.5),
    );
    if name.contains("_xp5_") {
        player.set_experience_levels(5);
    }
    if name != "catalyst_attached_tnt_painting" && name != "catalyst_attached_armor_stand_explosion"
    {
        region.insert_player(player);
        let capture = Capture::default();
        region.links.add(id, Box::new(capture));
    }

    let (target_uid, second_uid) = {
        let (mut level, ticks) = region.block_level();
        let mut world = mc_bamboo_blocks::World::new(&mut level, ticks);
        world.set_block_entity(create_block_entity(catalyst));
        if name == "catalyst_attached_armor_stand_explosion" {
            let stand = world.spawn_entity(Entity::by_mob_type(
                MobType::ArmorStand,
                Vec3::new(4.5, 64.0, 1.5),
            ));
            (stand, None)
        } else {
            let first = world.spawn_entity(Entity::painting(
                BlockPos::new(4, 64, 1),
                Direction::South,
                mc_bamboo_data::painting::DEFAULT_VARIANT,
            ));
            let second = if name == "catalyst_attached_player_xp5_second_painting" {
                Some(world.spawn_entity(Entity::painting(
                    BlockPos::new(5, 64, 1),
                    Direction::South,
                    mc_bamboo_data::painting::DEFAULT_VARIANT,
                )))
            } else {
                None
            };
            (first, second)
        }
    };

    let bloom_sound_id = i32::from(sounds::sound_event("minecraft:block.sculk_catalyst.bloom"));
    let mut bloom_sounds = 0;
    {
        let (mut level, ticks) = region.block_level();
        let mut world = mc_bamboo_blocks::World::new(&mut level, ticks);
        match name {
            "catalyst_attached_tnt_painting" => {
                let tnt_uid =
                    world.spawn_entity(Entity::primed_tnt(Vec3::new(3.5, 64.0, 2.5), 0.0));
                let source = Box::new(world.entity(tnt_uid).expect("tnt").split().public);
                world.remove_entity(tnt_uid);
                world.explode_tnt(
                    Vec3::new(3.5, 64.0 + f64::from(0.98_f32) * 0.0625, 2.5),
                    4.0,
                    source,
                    None,
                );
            }
            "catalyst_attached_armor_stand_explosion" => {
                world.hurt_mob(
                    target_uid,
                    DamageSource::environment(DamageKind::Explosion),
                    10.0,
                );
            }
            _ => {
                let _ = world.hurt_hanging(
                    target_uid,
                    HangingHurt::player(false).with_source(Some(id.0)),
                );
                if let Some(second) = second_uid {
                    let _ = world
                        .hurt_hanging(second, HangingHurt::player(false).with_source(Some(id.0)));
                }
            }
        }
        for eff in world.drain_effects() {
            if let Effect::Sound { sound, .. } = eff
                && sound == bloom_sound_id
            {
                bloom_sounds += 1;
            }
        }
    }

    let bloom = BlockState(region.chunks.block(catalyst).unwrap_or(0)).get(BLOOM);
    let cursors: Vec<[i32; 7]> = {
        let (mut level, ticks) = region.block_level();
        let world = mc_bamboo_blocks::World::new(&mut level, ticks);
        world
            .block_entity::<SculkCatalystEntity>(catalyst)
            .map(|be| {
                be.spreader
                    .cursors
                    .iter()
                    .map(|c| {
                        [
                            c.pos.x,
                            c.pos.y,
                            c.pos.z,
                            c.charge,
                            c.update_delay,
                            c.decay_delay,
                            0,
                        ]
                    })
                    .collect()
            })
            .unwrap_or_default()
    };

    for step in 1..=8_i64 {
        let (mut level, ticks) = region.block_level();
        ticks.set_time(step);
        let _ = mc_bamboo_blocks::run_due_ticks(&mut level, ticks, step);
        let _ = mc_bamboo_blocks::run_block_entity_tick(&mut level, ticks);
    }

    let mut sculk_blocks = 0;
    for x in 0..=10 {
        for y in 63..=65 {
            for z in -2..=4 {
                let state = BlockState(region.chunks.block(BlockPos::new(x, y, z)).unwrap_or(0));
                if state.is(blocks::SCULK) {
                    sculk_blocks += 1;
                }
            }
        }
    }

    CatalystAttachedSample {
        bloom,
        bloom_sounds,
        cursors,
        sculk_blocks,
    }
}

/// 幽匿催发体旁击杀活体生物的对拍结果。
///
/// Sample from killing a living mob beside one or two sculk catalysts.
#[derive(Debug, Clone, PartialEq)]
pub struct CatalystMobXpSample {
    pub bloom: bool,
    pub far_bloom: bool,
    pub bloom_sounds: usize,
    pub cursors: Vec<[i32; 4]>,
    pub far_cursors: Vec<[i32; 4]>,
    pub xp_orbs: usize,
    pub xp_total: i32,
    pub xp_consumed: bool,
}

/// 在真实 `Region` 里让玩家攻击击杀活体生物（僵尸 / 成年牛 / 幼年牛），检查催发体是否
/// 消耗经验、是否跳过经验球掉落、双催发体只消费一次、以及羊毛不阻挡催发体。
///
/// Kill a living mob via `player_hurt` inside a real `Region` and inspect catalyst
/// blooming, cursors, experience orbs, and `skip_drop_experience`.
pub fn replay_catalyst_mob_xp(name: &str) -> CatalystMobXpSample {
    use mc_bamboo_blocks::{
        BlockState, Effect,
        behaviour::misc::sculk_catalyst::{SculkCatalystEntity, create_block_entity},
        entity::{
            EntityKind, JavaRandom,
            mob::{DamageSource, MobType},
        },
        state::BLOOM,
    };
    use mc_bamboo_data::sounds;

    let near_cat = BlockPos::new(6, 63, 1);
    let far_cat = BlockPos::new(9, 63, 1);
    let has_catalyst = name != "catalyst_mob_xp_no_catalyst";
    let two_catalysts = name == "catalyst_mob_xp_two_catalysts";
    let wool_between = name == "catalyst_mob_xp_wool_between";

    let mut region = Region::new(2, 20, false);
    // 经验球 `tryMergeToExisting` 取 `Level.random`；照官方一侧的 `RandomSource.create(1L)`
    // 固定种子，合不合并每次都一样。
    // `tryMergeToExisting` draws from `Level.random`; seed it like the official side's
    // `RandomSource.create(1L)` so merging is the same on every run.
    region.random = mc_bamboo_blocks::LevelRandom::new(1);
    for x in 0..=12 {
        for z in -3..=5 {
            region
                .chunks
                .set_block(BlockPos::new(x, 63, z), blocks::STONE);
        }
    }
    if wool_between {
        for y in 62..=66 {
            for z in -2..=4 {
                region
                    .chunks
                    .set_block(BlockPos::new(5, y, z), blocks::WHITE_WOOL);
            }
        }
    }
    if has_catalyst {
        region.chunks.set_block(
            near_cat,
            BlockState(blocks::SCULK_CATALYST).default_state().0,
        );
    }
    if two_catalysts {
        region.chunks.set_block(
            far_cat,
            BlockState(blocks::SCULK_CATALYST).default_state().0,
        );
    }

    let id = PlayerId(1);
    let player = Player::new(
        id,
        Uuid::from_u128((1_u128 << 64) | 2),
        "CatalystMobOracle".to_owned(),
        GameMode::Survival,
        ClientInformation::default(),
        Vec3::new(3.5, 64.0, 1.5),
    );
    region.insert_player(player);
    region.links.add(id, Box::new(Capture::default()));

    let victim_uid = {
        let (mut level, ticks) = region.block_level();
        let mut world = mc_bamboo_blocks::World::new(&mut level, ticks);
        if has_catalyst {
            world.set_block_entity(create_block_entity(near_cat));
        }
        if two_catalysts {
            world.set_block_entity(create_block_entity(far_cat));
        }
        let mob_type = if name == "catalyst_mob_xp_cow" || name == "catalyst_mob_xp_baby_cow" {
            MobType::Cow
        } else {
            MobType::Zombie
        };
        let mut entity = Entity::by_mob_type(mob_type, Vec3::new(4.5, 64.0, 1.5));
        entity.random = JavaRandom::new(42);
        entity.with_mob(|_, mob| {
            mob.health = 1.0;
            if name == "catalyst_mob_xp_baby_cow" {
                mob.age = -24_000;
            }
        });
        world.spawn_entity(entity)
    };

    let bloom_sound_id = i32::from(sounds::sound_event("minecraft:block.sculk_catalyst.bloom"));
    let mut bloom_sounds = 0;
    {
        let (mut level, ticks) = region.block_level();
        let mut world = mc_bamboo_blocks::World::new(&mut level, ticks);
        let source = DamageSource::player(id.0, Vec3::new(3.5, 64.0, 1.5), false);
        world.hurt_mob(victim_uid, source, 20.0);
        for eff in world.drain_effects() {
            if let Effect::Sound { sound, .. } = eff
                && sound == bloom_sound_id
            {
                bloom_sounds += 1;
            }
        }
    }

    let mut xp_orbs = 0;
    let mut xp_total = 0;
    for entity in region.entities.iter() {
        if let EntityKind::ExperienceOrb(orb) = &entity.kind {
            xp_orbs += 1;
            xp_total += orb.value * orb.count;
        }
    }
    let xp_consumed = region
        .entities
        .get(victim_uid)
        .is_some_and(|e| e.kind.mob().is_some_and(|mob| mob.skip_drop_experience));

    let bloom = has_catalyst && BlockState(region.chunks.block(near_cat).unwrap_or(0)).get(BLOOM);
    let far_bloom =
        two_catalysts && BlockState(region.chunks.block(far_cat).unwrap_or(0)).get(BLOOM);
    let read_cursors = |region: &mut Region, pos: BlockPos| -> Vec<[i32; 4]> {
        let (mut level, ticks) = region.block_level();
        let world = mc_bamboo_blocks::World::new(&mut level, ticks);
        world
            .block_entity::<SculkCatalystEntity>(pos)
            .map(|be| {
                be.spreader
                    .cursors
                    .iter()
                    .map(|c| [c.pos.x, c.pos.y, c.pos.z, c.charge])
                    .collect()
            })
            .unwrap_or_default()
    };
    let cursors = if has_catalyst {
        read_cursors(&mut region, near_cat)
    } else {
        Vec::new()
    };
    let far_cursors = if two_catalysts {
        read_cursors(&mut region, far_cat)
    } else {
        Vec::new()
    };

    CatalystMobXpSample {
        bloom,
        far_bloom,
        bloom_sounds,
        cursors,
        far_cursors,
        xp_orbs,
        xp_total,
        xp_consumed,
    }
}

/// 潜行玩家踩在幽匿感测体上的 5 刻感测体状态取样。
///
/// Sample 5 ticks of a sculk sensor with a sneaking player standing on top of it.
pub fn replay_sculk_sensor_step_on_player() -> Vec<[i32; 3]> {
    use mc_bamboo_blocks::{
        BlockState,
        behaviour::misc::sculk_entity::{SculkSensorEntity, create_block_entity},
        state::{POWER, SCULK_SENSOR_PHASE, SculkSensorPhase},
    };

    let sensor_pos = BlockPos::new(4, 64, 4);
    let mut region = Region::new(2, 20, false);
    for x in 0..=10 {
        for z in 0..=10 {
            region
                .chunks
                .set_block(BlockPos::new(x, 63, z), blocks::STONE);
        }
    }
    region.chunks.set_block(
        sensor_pos,
        BlockState(blocks::SCULK_SENSOR).default_state().0,
    );
    {
        let (mut level, ticks) = region.block_level();
        let mut world = mc_bamboo_blocks::World::new(&mut level, ticks);
        world.set_block_entity(create_block_entity(sensor_pos, false));
    }
    let id = PlayerId(1);
    let mut player = Player::new(
        id,
        Uuid::from_u128((1_u128 << 64) | 3),
        "StepOnOracle".to_owned(),
        GameMode::Survival,
        ClientInformation::default(),
        Vec3::new(4.5, 64.5, 4.5),
    );
    player.on_ground = true;
    player.sync.shift_key_down = true;
    region.insert_player(player);
    region.links.add(id, Box::new(Capture::default()));

    let mut frames = Vec::with_capacity(5);
    for tick in 1..=5_i64 {
        let now = 1000 + tick;
        region.block_ticks.set_time(now);
        crate::player_environment::tick_environment_players(&mut region, &[id]);
        let (mut level, ticks) = region.block_level();
        let _ = mc_bamboo_blocks::run_due_ticks(&mut level, ticks, now);
        let _ = mc_bamboo_blocks::run_block_entity_tick(&mut level, ticks);
        let world = mc_bamboo_blocks::World::new(&mut level, ticks);
        let state = world.block_state(sensor_pos);
        let phase = match state.get(SCULK_SENSOR_PHASE) {
            SculkSensorPhase::Inactive => 0,
            SculkSensorPhase::Active => 1,
            SculkSensorPhase::Cooldown => 2,
        };
        let power = state.get(POWER);
        let freq = world
            .block_entity::<SculkSensorEntity>(sensor_pos)
            .map(|be| be.last_frequency())
            .unwrap_or(0);
        frames.push([phase, power, freq]);
    }
    frames
}

/// 玩家站在尖啸体上的逐刻样本：每刻 `[尖叫中, 方块实体警告等级, 追踪器警告等级, 冷却,
/// 距上次警告的刻数, 黑暗]`，和每刻的 3007 世界事件、游戏事件的源（`刻:事件 源`）。
///
/// Per-tick sample of a player standing on a sculk shrieker: `[shrieking, block entity warning
/// level, tracker warning level, cooldown, ticks since the last warning, darkness]` each tick,
/// plus each tick's 3007 level events and game event sources (`tick:event source`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SculkShriekerStepSample {
    pub frames: Vec<[i32; 6]>,
    pub events: Vec<String>,
}

/// `SculkShriekerBlock.stepOn` 的玩家场景，和 `MobOracle.playSculkShriekerStepOn` 同名同序：
/// 每刻先跑计划刻，再推进追踪器（实体阶段的 `ServerPlayer.tick`），最后跑玩家的环境刻
/// （连接阶段 `aiStep` 里的 `applyEffectsFromBlocks`）。
///
/// The player scenes of `SculkShriekerBlock.stepOn`, named and ordered as in
/// `MobOracle.playSculkShriekerStepOn`: each tick runs the scheduled ticks, then advances the
/// tracker (the entity phase `ServerPlayer.tick`), then the player's environment tick (the
/// `applyEffectsFromBlocks` in the connection phase `aiStep`).
pub fn replay_sculk_shrieker_step_on(name: &str, ticks: i32) -> SculkShriekerStepSample {
    use mc_bamboo_blocks::{
        BlockState,
        behaviour::misc::sculk_shrieker::{SculkShriekerEntity, create_block_entity},
        state::{CAN_SUMMON, SHRIEKING},
    };

    let shrieker = BlockPos::new(4, 64, 4);
    let mut region = Region::new(2, 20, false);
    region.global.difficulty = if name.ends_with("_peaceful") {
        crate::world_state::Difficulty::Peaceful
    } else {
        crate::world_state::Difficulty::Normal
    };
    for x in 0..=10 {
        for z in 0..=10 {
            region
                .chunks
                .set_block(BlockPos::new(x, 63, z), blocks::STONE);
        }
    }
    let state = BlockState(blocks::SCULK_SHRIEKER)
        .default_state()
        .with(CAN_SUMMON, !name.ends_with("_player_placed"))
        .with(SHRIEKING, name.ends_with("_shrieking"));
    region.chunks.set_block(shrieker, state.0);
    region.block_ticks.set_time(1000);
    {
        let (mut level, ticks) = region.block_level();
        let mut world = mc_bamboo_blocks::World::new(&mut level, ticks);
        world.set_block_entity(create_block_entity(shrieker));
        if name.ends_with("_shrieking") {
            // 已经在尖叫，复位的计划刻排在第 30 刻。
            // Already shrieking, with the reset scheduled for tick 30.
            world.schedule_tick(shrieker, state.block(), 30);
        }
    }
    let id = PlayerId(1);
    let mut player = Player::new(
        id,
        Uuid::from_u128((1_u128 << 64) | 4),
        "ShriekStep".to_owned(),
        GameMode::Survival,
        ClientInformation::default(),
        Vec3::new(4.5, 64.5, 4.5),
    );
    player.on_ground = !name.ends_with("_airborne");
    player.sync.shift_key_down = name.ends_with("_sneaking_player");
    if name.ends_with("_creative_player") {
        player.game_mode = GameMode::Creative;
    } else if name.ends_with("_spectator") {
        player.game_mode = GameMode::Spectator;
        player.motion.no_physics = true;
    }
    if name.ends_with("_cooldown") {
        player.warden_spawn_tracker.warning_level = 1;
        player.warden_spawn_tracker.cooldown_ticks = 60;
    } else if name.ends_with("_warned_player") {
        player.warden_spawn_tracker.warning_level = 2;
        player.warden_spawn_tracker.ticks_since_last_warning = 500;
    }
    region.insert_player(player);
    let capture = Capture::default();
    region.links.add(id, Box::new(capture.clone()));
    region.links.flush();
    capture.take();
    region.game_event_listeners.observed = Some(Vec::new());

    let mut frames = Vec::with_capacity(ticks.max(0) as usize);
    let mut events = Vec::new();
    for tick in 1..=ticks {
        let now = 1000 + i64::from(tick);
        if name.ends_with("_peaceful_later") && tick == 50 {
            // 尖叫途中改成和平：复位那一刻 `tryRespond` 要再看一次 `canRespond`。
            // Peaceful mid-shriek: `tryRespond` checks `canRespond` again at the reset.
            region.global.difficulty = crate::world_state::Difficulty::Peaceful;
        }
        region.block_ticks.set_time(now);
        let outcome = {
            let (mut level, ticks) = region.block_level();
            mc_bamboo_blocks::run_due_ticks(&mut level, ticks, now)
        };
        crate::interaction::send_effects(&mut region, None, &outcome.effects);
        crate::player_hurt::tick_warden_trackers(&mut region);
        crate::player_environment::tick_environment_players(&mut region, &[id]);
        region.links.flush();

        let shrieking =
            i32::from(BlockState(region.chunks.block(shrieker).unwrap_or(0)).get(SHRIEKING));
        let block_level = {
            let (mut level, ticks) = region.block_level();
            let world = mc_bamboo_blocks::World::new(&mut level, ticks);
            world
                .block_entity::<SculkShriekerEntity>(shrieker)
                .and_then(|entity| {
                    entity.additional().into_iter().find_map(|(key, value)| {
                        match (key.as_str(), value) {
                            ("warning_level", Tag::Int(level)) => Some(level),
                            _ => None,
                        }
                    })
                })
                .unwrap_or(-1)
        };
        let player = &region.players[&id];
        let tracker = player.warden_spawn_tracker;
        let darkness = i32::from(
            player
                .effects
                .has(mc_bamboo_data::registries::mob_effect::DARKNESS),
        );
        frames.push([
            shrieking,
            block_level,
            tracker.warning_level,
            tracker.cooldown_ticks,
            tracker.ticks_since_last_warning,
            darkness,
        ]);

        let bytes = capture.take();
        let mut rest = bytes.as_slice();
        while let Ok(Some(bounds)) = find_frame(rest, MAX_FRAME_LEN) {
            let end = bounds.header_len + bounds.payload_len;
            let payload = &rest[bounds.header_len..end];
            if let Ok((packet_id, consumed)) = decode_varint(payload)
                && packet_id == mc_bamboo_data::packets::play::clientbound::LEVEL_EVENT
                && let Some(kind) = payload.get(consumed..consumed + 4)
            {
                let kind = i32::from_be_bytes([kind[0], kind[1], kind[2], kind[3]]);
                events.push(format!("{tick}:level {kind}"));
            }
            rest = &rest[end..];
        }
        for (event, _, context) in region
            .game_event_listeners
            .observed
            .replace(Vec::new())
            .unwrap_or_default()
        {
            let who = match context.source_entity.or(context.source_player) {
                None => "none",
                Some(uid) if uid == id.0 => "player",
                Some(_) => "other",
            };
            events.push(format!("{tick}:{} {who}", event.full_name()));
        }
    }
    SculkShriekerStepSample { frames, events }
}

/// 箱船 / 运输矿车 / 漏斗矿车开关菜单的样本：菜单开没开、这期间发的游戏事件（事件、来源
/// 是不是玩家、位置）。
///
/// One chest boat / chest cart / hopper cart open-and-close sample: whether the menu opened
/// and the game events posted meanwhile (event, whether the player is the source, position).
#[derive(Debug, Clone, PartialEq)]
pub struct VehicleContainerSample {
    pub opened: bool,
    pub events: Vec<(mc_bamboo_blocks::game_event::GameEvent, Option<i32>, Vec3)>,
}

/// 照 `MobOracle.playVehicleContainer` 的场景：玩家潜行右键打开载具上的容器（骑箱船的那道
/// 按物品栏键），再由服务端关掉菜单。走生产代码 `menu::open_entity_container`、
/// `riding::open_vehicle_inventory` 和 `menu::close_menu`。`_broken` 几道开着菜单时玩家一下
/// （5 点，`player_hurt::hurt_vehicle_effects`）打掉载具，再由 `menu::tick` 发现失效关上。
///
/// The `MobOracle.playVehicleContainer` scene: a sneaking player opens the vehicle's container
/// (the riding chest boat case presses the inventory key), then the server closes the menu,
/// through the production `menu::open_entity_container`, `riding::open_vehicle_inventory` and
/// `menu::close_menu`. The `_broken` cases break the vehicle with one 5-point hit
/// (`player_hurt::hurt_vehicle_effects`) while the menu is open; `menu::tick` then closes it.
pub fn replay_vehicle_container(name: &str) -> VehicleContainerSample {
    use mc_bamboo_blocks::entity::minecart::MinecartKind;

    let mut region = Region::new(2, 20, false);
    for x in 0..=11 {
        for z in -2..=2 {
            region
                .chunks
                .set_block(BlockPos::new(x, 63, z), blocks::OBSIDIAN);
        }
    }
    let id = PlayerId(1);
    let player = Player::new(
        id,
        Uuid::from_u128(1),
        "VehicleContainerOracle".to_owned(),
        GameMode::Survival,
        ClientInformation::default(),
        Vec3::new(3.0, 64.0, 0.5),
    );
    region.insert_player(player);
    region.links.add(id, Box::new(Capture::default()));

    let at = Vec3::new(4.5, 64.0, 0.5);
    let uid = {
        let (mut level, ticks) = region.block_level();
        let mut world = mc_bamboo_blocks::World::new(&mut level, ticks);
        let entity = if name.contains("_chest_boat") {
            Entity::boat(ids::OAK_CHEST_BOAT, at)
        } else if name.contains("_chest_minecart") {
            Entity::minecart(MinecartKind::Chest, at)
        } else {
            Entity::minecart(MinecartKind::Hopper, at)
        };
        world.spawn_entity(entity)
    };
    let riding = name.ends_with("_riding");
    if riding {
        crate::riding::mount(&mut region, id, uid);
    }
    region.game_event_listeners.observed = Some(Vec::new());
    if riding {
        crate::riding::open_vehicle_inventory(&mut region, id);
    } else {
        crate::menu::open_entity_container(&mut region, id, uid);
    }
    let opened = region.menus.contains_key(&id);
    if name.ends_with("_broken") {
        let effects = crate::player_hurt::hurt_vehicle_effects(&mut region, id, uid, 5.0);
        crate::interaction::send_effects(&mut region, Some(id), &effects);
        crate::menu::tick(&mut region);
    } else {
        crate::menu::close_menu(&mut region, id);
    }
    let events = region
        .game_event_listeners
        .observed
        .take()
        .unwrap_or_default()
        .into_iter()
        .map(|(event, at, context)| (event, context.source_entity, at))
        .collect();
    VehicleContainerSample { opened, events }
}

/// 载具被玩家打掉时乘客下车的样本：载具还在不在、游戏事件（事件、来源、位置）。来源
/// 是 `player` / `vehicle` / `passengerN` / `none`。
///
/// One sample of passengers getting off a vehicle a player breaks: whether the vehicle is
/// still there and the game events (event, source, position). The source is `player`,
/// `vehicle`, `passengerN` or `none`.
#[derive(Debug, Clone, PartialEq)]
pub struct VehicleDismountSample {
    pub vehicle_alive: bool,
    /// 第二个乘客是否还骑在第一个身上（`_nested`）。
    ///
    /// Whether the second passenger still rides the first (`_nested`).
    pub nested_riding: bool,
    pub events: Vec<(mc_bamboo_blocks::game_event::GameEvent, String, Vec3)>,
}

/// 照 `MobOracle.playVehicleDismount` 的场景：船或矿车载着僵尸（和猪）或者玩家自己，玩家打
/// 一下（5 点）把它打掉。走生产代码 `riding::mount`、`World::start_riding_with_limit` 和
/// `player_hurt::hurt_vehicle_effects`。`_nested` 是船上的猪驮着僵尸；`_discarded` /
/// `_removed` 不打船，船上的僵尸自己 `discard`（`World::with_entity_mut` /
/// `World::with_listed_entity_mut`）。
///
/// The `MobOracle.playVehicleDismount` scene: a boat or minecart carrying a zombie (and a
/// pig) or the player, broken by one 5-point hit, through the production `riding::mount`,
/// `World::start_riding_with_limit` and `player_hurt::hurt_vehicle_effects`. In `_nested` the
/// pig in the boat carries the zombie; in `_discarded` / `_removed` the boat is not hit and the
/// zombie in it discards itself (`World::with_entity_mut` / `World::with_listed_entity_mut`).
pub fn replay_vehicle_dismount(name: &str) -> VehicleDismountSample {
    use mc_bamboo_blocks::entity::{JavaRandom, minecart::MinecartKind, mob::MobType};

    let mut region = Region::new(2, 20, false);
    for x in 0..=11 {
        for z in -2..=2 {
            region
                .chunks
                .set_block(BlockPos::new(x, 63, z), blocks::OBSIDIAN);
        }
    }
    let id = PlayerId(1);
    let player = Player::new(
        id,
        Uuid::from_u128(1),
        "VehicleDismountOracle".to_owned(),
        GameMode::Survival,
        ClientInformation::default(),
        Vec3::new(3.0, 64.0, 0.5),
    );
    region.insert_player(player);
    region.links.add(id, Box::new(Capture::default()));

    let at = Vec3::new(4.5, 64.0, 0.5);
    let nested = name.ends_with("_nested");
    let mob_types: &[MobType] = if name.ends_with("_player") || name.ends_with("_boat_crystal") {
        &[]
    } else if name.ends_with("_two") {
        &[MobType::Zombie, MobType::Pig]
    } else if nested {
        &[MobType::Pig, MobType::Zombie]
    } else {
        &[MobType::Zombie]
    };
    let (uid, passengers) = {
        let (mut level, ticks) = region.block_level();
        let mut world = mc_bamboo_blocks::World::new(&mut level, ticks);
        let entity = if name.contains("_crystal_mob") {
            mc_bamboo_blocks::entity::end_crystal::entity(at)
        } else if name.contains("_painting") {
            Entity::painting(
                BlockPos::new(4, 64, 0),
                mc_bamboo_core::Direction::South,
                mc_bamboo_data::painting::DEFAULT_VARIANT,
            )
        } else if name.contains("_boat") {
            Entity::boat(ids::OAK_BOAT, at)
        } else {
            Entity::minecart(MinecartKind::Rideable, at)
        };
        let uid = world.spawn_entity(entity);
        world.with_entity_mut(uid, &mut |entity| entity.random = JavaRandom::new(91));
        let mut passengers = Vec::new();
        if name.ends_with("_boat_crystal") {
            let crystal = world.spawn_entity(mc_bamboo_blocks::entity::end_crystal::entity(at));
            world.start_riding_with_limit(crystal, uid, 2);
            passengers.push(crystal);
        }
        for &mob_type in mob_types {
            let mob = world.spawn_entity(Entity::by_mob_type(mob_type, at));
            world.with_entity_mut(mob, &mut |entity| {
                if let Some(state) = entity.kind.mob_mut() {
                    state.no_ai = true;
                }
            });
            // `_nested`：僵尸骑猪，猪骑船。 / `_nested`: the zombie rides the pig in the boat.
            match passengers.first() {
                Some(&pig) if nested => world.start_riding_with_limit(mob, pig, 1),
                _ => world.start_riding_with_limit(mob, uid, 2),
            };
            passengers.push(mob);
        }
        (uid, passengers)
    };
    if name.ends_with("_player") {
        crate::riding::mount(&mut region, id, uid);
    }
    region.game_event_listeners.observed = Some(Vec::new());
    if name.ends_with("_discarded") || name.ends_with("_removed") {
        // 僵尸自己 `discard`：`_discarded` 走就地改（`World::with_entity_mut`，当场离表），
        // `_removed` 走取出再放（`World::with_listed_entity_mut` → `depart_taken_entity`）。
        // The zombie discards itself: `_discarded` in place (`World::with_entity_mut`),
        // `_removed` taken out and departed (`with_listed_entity_mut` → `depart_taken_entity`).
        let (mut level, ticks) = region.entity_level();
        let mut world = mc_bamboo_blocks::World::new(&mut level, ticks);
        if name.ends_with("_discarded") {
            world.with_entity_mut(passengers[0], &mut |entity| entity.discard());
        } else {
            world.with_listed_entity_mut(passengers[0], &mut |entity| entity.discard());
        }
    } else if name.ends_with("_crystal_mob") || name.ends_with("_boat_crystal") {
        // `hurtServer(explosion(null, null), 1)`：爆炸伤害打掉的水晶不再炸。
        // `hurtServer(explosion(null, null), 1)`: a crystal broken by explosion damage does not
        // blow up again.
        let crystal = if name.ends_with("_boat_crystal") {
            passengers[0]
        } else {
            uid
        };
        let (mut level, ticks) = region.block_level();
        let mut world = mc_bamboo_blocks::World::new(&mut level, ticks);
        let source = mc_bamboo_blocks::entity::mob::DamageSource::environment(
            mc_bamboo_blocks::entity::mob::DamageKind::Explosion,
        );
        mc_bamboo_blocks::entity::end_crystal::hurt(&mut world, crystal, &source);
    } else if name.contains("_painting") {
        let (mut level, ticks) = region.block_level();
        let mut world = mc_bamboo_blocks::World::new(&mut level, ticks);
        world.hurt_hanging(
            uid,
            mc_bamboo_blocks::entity::hanging::HangingHurt::player(false).with_source(Some(id.0)),
        );
    } else {
        let effects = crate::player_hurt::hurt_vehicle_effects(&mut region, id, uid, 5.0);
        crate::interaction::send_effects(&mut region, Some(id), &effects);
    }
    crate::riding::tick(&mut region);
    let vehicle_alive = region
        .entities
        .get(uid)
        .is_some_and(|entity| !entity.removed);
    let nested_riding = passengers.len() >= 2
        && region
            .entities
            .get(passengers[1])
            .is_some_and(|entity| entity.vehicle == Some(passengers[0]));
    let events = region
        .game_event_listeners
        .observed
        .take()
        .unwrap_or_default()
        .into_iter()
        .map(|(event, at, context)| {
            let source = match context.source_entity {
                None => "none".to_owned(),
                Some(source) if source == id.0 => "player".to_owned(),
                Some(source) if source == uid => "vehicle".to_owned(),
                Some(source) => passengers
                    .iter()
                    .position(|&passenger| passenger == source)
                    .map_or_else(|| "other".to_owned(), |index| format!("passenger{index}")),
            };
            (event, source, at)
        })
        .collect();
    VehicleDismountSample {
        vehicle_alive,
        nested_riding,
        events,
    }
}

/// 玩家左键打载具的对拍场景，和 `MobOracle.playVehicleMelee` 一一对应。`kind`：0 船、1 矿车、
/// 2 永久无敌的船。玩家站在 (0.5, 64, 0.5) 朝 +z，目标在 (0.5, 64, 2.5)。
///
/// One player-melee-on-a-vehicle scene, matching `MobOracle.playVehicleMelee`. `kind`: 0 boat,
/// 1 minecart, 2 permanently invulnerable boat. The player stands at (0.5, 64, 0.5) facing +z
/// and the target sits at (0.5, 64, 2.5).
#[derive(Debug, Clone, PartialEq)]
pub struct VehicleMeleeScene {
    pub kind: i32,
    pub item: i32,
    pub enchants: Vec<(String, i32)>,
    pub charge: i32,
    pub sprint: bool,
    pub fall: f64,
    pub ground: bool,
}

/// [`replay_vehicle_melee`] 的结果：攻击者这一下收到的包（含包 ID），目标的状态（还在时
/// `[伤害位, 受伤时间, 受伤方向, dx, dy, dz, 火刻数]`，速度是原始位），攻击者的饥饿消耗位、
/// 速度、疾跑、充能，以及 `DAMAGE_DEALT` 统计的值和是否标脏。
///
/// What [`replay_vehicle_melee`] returns: the packets the attacker received for the hit (with
/// their ids), the target's state while present (`[damage bits, hurt time, hurt dir, dx, dy,
/// dz, fire ticks]`, velocity as raw bits), and the attacker's exhaustion bits, velocity,
/// sprint flag, charge, and the `DAMAGE_DEALT` stat's value and dirtiness.
#[derive(Debug, Clone, PartialEq)]
pub struct VehicleMeleeSample {
    pub packets: Vec<Vec<u8>>,
    pub target: Option<[i64; 7]>,
    pub exhaustion: i32,
    pub delta: [i64; 3],
    pub sprinting: bool,
    pub ticker: i32,
    pub damage_dealt: i32,
    pub damage_dealt_dirty: bool,
}

/// 在真实 `Region` 里让玩家走 [`crate::player_hurt::on_attack`] 左键打一下载具。
///
/// One left-click on a vehicle through the real [`crate::player_hurt::on_attack`] inside a
/// `Region`.
pub fn replay_vehicle_melee(scene: &VehicleMeleeScene) -> VehicleMeleeSample {
    use crate::stats::{Stat, StatKind};
    use mc_bamboo_blocks::entity::minecart::MinecartKind;
    use mc_bamboo_data::registries::custom_stat::DAMAGE_DEALT;

    let mut region = Region::new(2, 20, false);
    // 官方假世界的 `Level.random` 播种 1，风爆的爆炸射线读它。
    // The official fake level's `Level.random` is seeded 1; the wind burst's rays read it.
    region.random = mc_bamboo_blocks::LevelRandom::new(1);
    for x in -4..=4 {
        for z in -4..=6 {
            region
                .chunks
                .set_block(BlockPos::new(x, 63, z), blocks::OBSIDIAN);
        }
    }
    let id = PlayerId((1 << 24) + 100);
    let mut player = Player::new(
        id,
        Uuid::from_u128(1),
        "VehicleMelee".to_owned(),
        GameMode::Survival,
        ClientInformation::default(),
        Vec3::new(0.5, 64.0, 0.5),
    );
    if scene.item != 0 {
        let slot = player.inventory.hand_slot(mc_bamboo_core::Hand::Main);
        player.inventory.slots[slot] = if scene.enchants.is_empty() {
            ItemStack::new(scene.item, 1)
        } else {
            crate::enchanted_weapon(scene.item, &scene.enchants)
        };
    }
    player.attack_strength_ticker = scene.charge;
    player.motion.fall_distance = scene.fall;
    player.on_ground = scene.ground;
    player.last_main_hand_item = player.inventory.held(mc_bamboo_core::Hand::Main).clone();
    crate::player_attributes::rebuild_player(&mut player, false);
    region.insert_player(player);
    if scene.sprint {
        crate::entity_sync::set_sprinting(&mut region, id, true);
    }
    let capture = Capture::default();
    region.links.add(id, Box::new(capture.clone()));
    let position = Vec3::new(0.5, 64.0, 2.5);
    // 3 无敌画、4 放着钻石的无敌展示框、5 放着钻石的固定展示框，挂在 (0, 64, 2) 朝北的一面。
    // 3 an invulnerable painting, 4 an invulnerable frame holding a diamond, 5 a fixed frame
    // holding a diamond, hung on the north face of (0, 64, 2).
    if scene.kind >= 3 {
        region
            .chunks
            .set_block(BlockPos::new(0, 64, 2), blocks::OBSIDIAN);
    }
    let attach = BlockPos::new(0, 64, 1);
    // 6–13 是长矛穿刺：6 受伤冷却里的僵尸、7 `response` 为真的交互实体、8 大火球、9 下落方块；
    // 10–13 `Invulnerable`：10 下落方块、11 点燃的 TNT、12 潜影弹、13 风弹，都在眼睛高度。
    // 14 是左键打点燃的 TNT。
    // 6–13 are spear stabs: 6 a zombie in its hurt cooldown, 7 an interaction with `response`
    // set, 8 a large fireball, 9 a falling block; 10–13 are `Invulnerable`: 10 a falling block,
    // 11 primed TNT, 12 a shulker bullet, 13 a wind charge, all at eye height. 14 is a left
    // click on primed TNT.
    let mut target = match scene.kind {
        1 => Entity::minecart(MinecartKind::Rideable, position),
        9 | 10 => Entity::falling_block(
            BlockPos::new(0, 65, 2),
            mc_bamboo_blocks::state::BlockState(blocks::SAND),
        ),
        11 => {
            let mut tnt = Entity::primed_tnt(Vec3::new(0.5, 65.0, 2.5), 0.0);
            tnt.delta = Vec3::default();
            tnt
        }
        // 14 左键点燃的 TNT（不是长矛）。 / 14 left-clicking primed TNT (no spear).
        14 => {
            let mut tnt = Entity::primed_tnt(position, 0.0);
            tnt.delta = Vec3::default();
            tnt
        }
        12 => Entity::new(
            EntityKind::ShulkerBullet(Box::default()),
            Vec3::new(0.5, 65.5, 2.5),
        ),
        13 => Entity::new(
            EntityKind::WindCharge(Box::new(
                mc_bamboo_blocks::entity::wind_charge::WindCharge::new(
                    mc_bamboo_blocks::entity::wind_charge::WindChargeVariant::Player,
                ),
            )),
            Vec3::new(0.5, 65.5, 2.5),
        ),
        6 => Entity::by_mob_type(
            mc_bamboo_blocks::entity::mob::MobType::Zombie,
            Vec3::new(0.5, 64.0, 2.5),
        ),
        7 => Entity::decor(ids::INTERACTION, Vec3::new(0.5, 65.0, 2.5)).expect("交互实体"),
        3 => Entity::painting(
            attach,
            mc_bamboo_core::Direction::North,
            mc_bamboo_data::painting::DEFAULT_VARIANT,
        ),
        4 | 5 => Entity::item_frame(attach, mc_bamboo_core::Direction::North, false),
        _ => Entity::boat(ids::OAK_BOAT, position),
    };
    if let Some(mob) = target.kind.mob_mut() {
        mob.no_ai = true;
        mob.damage_cooldown = 20;
        mob.last_hurt = 1000.0;
    }
    if let Some(mc_bamboo_blocks::entity::decor::DecorKind::Interaction(interaction)) =
        target.decor_mut().map(|decor| &mut decor.kind)
    {
        interaction.response = true;
    }
    let locked = (10..=13).contains(&scene.kind);
    match &mut target.kind {
        EntityKind::Boat(boat) if scene.kind == 2 => boat.invulnerable = true,
        EntityKind::FallingBlock(falling) => falling.invulnerable = locked,
        EntityKind::Tnt(tnt) => tnt.invulnerable = locked,
        EntityKind::ShulkerBullet(bullet) => bullet.invulnerable = locked,
        EntityKind::WindCharge(charge) => charge.invulnerable = locked,
        EntityKind::Painting(painting) => painting.invulnerable = true,
        EntityKind::ItemFrame(frame) => {
            frame.item = ItemStack::new(items::DIAMOND, 1);
            frame.invulnerable = scene.kind == 4;
            frame.fixed = scene.kind == 5;
        }
        _ => {}
    }
    let uid = if scene.kind == 8 {
        let (mut level, ticks) = region.block_level();
        let mut world = mc_bamboo_blocks::World::new(&mut level, ticks);
        let uid = world.spawn_large_fireball(
            &mc_bamboo_blocks::entity::small_fireball::FireballShot {
                position: Vec3::new(0.5, 65.2, 2.5),
                direction: Vec3::new(0.0, 0.0, 1.0),
                shoot: None,
                owner: None,
                owner_uuid: None,
                item: ItemStack::empty(),
                rotation: None,
            },
            mc_bamboo_blocks::entity::large_fireball::DEFAULT_EXPLOSION_POWER,
        );
        world.with_entity_mut(uid, &mut |entity| entity.delta = Vec3::default());
        uid
    } else {
        region.entities.spawn(target)
    };
    region.links.flush();
    let _ = capture.take();
    let hurt_before = region
        .entities
        .get(uid)
        .map(|entity| entity.split().public.outside_sync.hurt);
    if let Some(player) = region.players.get_mut(&id) {
        let _ = player
            .item_use_stats
            .counter
            .take_dirty_of(StatKind::Custom);
    }

    if (6..=13).contains(&scene.kind) {
        crate::player_attack::on_stab(&mut region, id);
    } else {
        crate::player_hurt::on_attack(&mut region, id, uid);
    }
    crate::player_exhaustion::flush(&mut region);
    region.links.flush();

    let bytes = capture.take();
    let mut rest = bytes.as_slice();
    let mut packets = Vec::new();
    while let Ok(Some(bounds)) = find_frame(rest, MAX_FRAME_LEN) {
        let end = bounds.header_len + bounds.payload_len;
        packets.push(rest[bounds.header_len..end].to_vec());
        rest = &rest[end..];
    }
    let target = region
        .entities
        .get(uid)
        .filter(|entity| !entity.removed)
        .and_then(|entity| {
            // 依附实体的第一位是框里的物品数（画是 0），后两位是 0。
            // For attached entities the first slot is the framed item count (0 for a
            // painting) and the next two are 0.
            let (damage, hurt_time, hurt_dir) = match &entity.kind {
                EntityKind::Boat(boat) => (boat.damage.to_bits(), boat.hurt_time, boat.hurt_dir),
                EntityKind::Minecart(cart) => {
                    (cart.damage.to_bits(), cart.hurt_time, cart.hurt_dir)
                }
                EntityKind::Painting(_)
                | EntityKind::Decor(_)
                | EntityKind::LargeFireball(_)
                | EntityKind::ShulkerBullet(_)
                | EntityKind::WindCharge(_) => (0, 0, 0),
                // 下落方块和点燃的 TNT 的第一位是这一下有没有 `markHurt`。
                // For falling blocks and primed TNT the first slot is whether the hit marked
                // hurt.
                EntityKind::FallingBlock(_) | EntityKind::Tnt(_) => {
                    let hurt = entity.clone().split().public.outside_sync.hurt;
                    (u32::from(Some(hurt) != hurt_before), 0, 0)
                }
                EntityKind::ItemFrame(frame) => (frame.item.count as u32, 0, 0),
                EntityKind::Mob(mob) => (mob.health.to_bits(), mob.hurt_time, 0),
                _ => return None,
            };
            Some([
                i64::from(damage),
                i64::from(hurt_time),
                i64::from(hurt_dir),
                entity.delta.x.to_bits() as i64,
                entity.delta.y.to_bits() as i64,
                entity.delta.z.to_bits() as i64,
                i64::from(entity.remaining_fire_ticks),
            ])
        });
    let player = region.players.get_mut(&id).expect("攻击者");
    let damage_dealt_dirty = player
        .item_use_stats
        .counter
        .take_dirty_of(StatKind::Custom)
        .iter()
        .any(|&(stat, _)| stat == DAMAGE_DEALT);
    VehicleMeleeSample {
        packets,
        target,
        exhaustion: player.health.food.exhaustion.to_bits() as i32,
        delta: [
            player.motion.delta.x.to_bits() as i64,
            player.motion.delta.y.to_bits() as i64,
            player.motion.delta.z.to_bits() as i64,
        ],
        sprinting: player.sync.is_sprinting(),
        ticker: player.attack_strength_ticker,
        damage_dealt: player
            .item_use_stats
            .counter
            .get(Stat::custom(DAMAGE_DEALT)),
        damage_dealt_dirty,
    }
}

#[cfg(test)]
mod tests {
    /// 没有催发体时僵尸掉的 1 点经验球合不合并取决于 `Level.random`；回放照官方一侧
    /// （`RandomSource.create(1L)`）固定种子，连跑多次结果一样。
    ///
    /// Without a catalyst, whether the zombie's 1-point orbs merge depends on `Level.random`;
    /// the replay fixes its seed like the official side (`RandomSource.create(1L)`), so repeated
    /// runs agree.
    #[test]
    fn catalyst_mob_xp_without_catalyst_is_deterministic() {
        let first = super::replay_catalyst_mob_xp("catalyst_mob_xp_no_catalyst");
        assert_eq!((first.xp_orbs, first.xp_total), (3, 5));
        for _ in 0..120 {
            assert_eq!(
                super::replay_catalyst_mob_xp("catalyst_mob_xp_no_catalyst"),
                first
            );
        }
    }
}
