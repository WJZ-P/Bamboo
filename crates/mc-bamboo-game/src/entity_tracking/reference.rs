//! 改成增量之前的同步实现，原样留着只给测试当参照：整表抄快照、建全体 uid 的集合和
//! 乘客索引、每个实体扫全部玩家配对、每刻把元数据算三遍、每个包单独分配。测试让两份
//! 实现在同一场景里逐刻跑，比每名玩家收到的全部字节。
//!
//! The sync as it was before it became incremental, kept verbatim as a test
//! reference: whole-table snapshots, a set of every uid and a passenger index,
//! a scan of every player per entity, metadata computed three times a tick and
//! one allocation per packet. Tests run both side by side and compare every
//! byte each player receives, tick by tick.

use super::*;

/// 改动之前的 `sync`（配对用全表扫描，和空间索引版逐位相同，见性能记录第 22 节）。
///
/// The old `sync` (pairing by full scan, bit-identical to the spatial version).
pub(super) fn sync_reference(region: &mut Region) {
    let mut global = crate::global::Global::default();
    global.set_maps((*region.global.maps).clone());
    let mut port = crate::global_port::GlobalPort::Direct(&mut global);
    sync_reference_with_port(&mut port, region);
    region.global.maps = std::sync::Arc::new(global.maps().clone());
}

fn sync_reference_with_port(port: &mut crate::global_port::GlobalPort<'_>, region: &mut Region) {
    prepare_reference(port, region);
    let rows: Vec<EntityPublic> = region
        .entities
        .iter()
        .map(|entity| entity.split().public)
        .collect();
    let snapshots: Vec<Snapshot<'_>> = rows.iter().map(Snapshot::of).collect();
    let index = PassengerIndex::of(&snapshots);
    let view_distance = region.view_distance;
    let game_time = region.tick.game_time();
    for snapshot in &snapshots {
        let framed_effect = {
            let tracked = &mut region.entity_tracking.tracked;
            tracked
                .entry(snapshot.id)
                .or_insert_with(|| TrackedEntity::new(snapshot));
            let tracked = tracked.get_mut(&snapshot.id).expect("刚放进去");
            update_pairings_full_scan(
                &region.players,
                &mut region.links,
                snapshot,
                tracked,
                view_distance,
                region
                    .global
                    .properties
                    .scaled_tracking_range(passenger_tracking_range(snapshot, &region.entities)),
                &index,
            );
            if let KindData::ItemFrame(frame) = &snapshot.data
                && tracked.tick_count % 10 == 0
            {
                crate::map::build_framed_map_tick(&region.players, snapshot.id, frame, game_time)
            } else {
                None
            }
        };
        if let Some(effect) = framed_effect {
            port.submit(
                region,
                crate::global_port::GlobalEffect::FramedMapTick(effect),
            );
        }
        let tracked = region
            .entity_tracking
            .tracked
            .get_mut(&snapshot.id)
            .expect("刚放进去");
        send_changes_reference(snapshot, tracked, &mut region.links);
    }
}

/// 改动之前的准备阶段：建全体 uid 的有序集合，按它找消失的实体。
fn prepare_reference(port: &mut crate::global_port::GlobalPort<'_>, region: &mut Region) {
    let events = region.entities.take_mob_events();
    send_mob_events(port, region, &events);
    let live: BTreeSet<i32> = region
        .entities
        .iter_public()
        .map(|public| public.uid)
        .collect();
    let stale: Vec<i32> = region
        .entity_tracking
        .tracked
        .keys()
        .copied()
        .filter(|id| !live.contains(id))
        .collect();
    for id in stale {
        let Some(tracked) = region.entity_tracking.tracked.remove(&id) else {
            continue;
        };
        let frames = encode_frames(&RemoveEntities { entity_ids: &[id] });
        for viewer in tracked.seen_by {
            region.links.send_frames(viewer, &frames);
        }
    }
    for public in region.entities.take_spawn_snapshots() {
        let tracked = &mut region.entity_tracking.tracked;
        if let std::collections::btree_map::Entry::Vacant(entry) = tracked.entry(public.uid) {
            let snapshot = Snapshot::of(&public);
            entry.insert(TrackedEntity::new(&snapshot));
        }
    }
}

/// 每个实体扫全部玩家的配对。
pub(super) fn update_pairings_full_scan(
    players: &BTreeMap<PlayerId, Player>,
    links: &mut Links,
    snapshot: &Snapshot<'_>,
    tracked: &mut TrackedEntity,
    view_distance: i32,
    entity_range: i32,
    index: &PassengerIndex,
) {
    let mut visible: Vec<PlayerId> = Vec::new();
    for player in players.values() {
        if is_visible(player, snapshot, view_distance, entity_range) {
            visible.push(player.id);
        }
    }
    let lost: Vec<PlayerId> = tracked
        .seen_by
        .iter()
        .copied()
        .filter(|id| !visible.contains(id))
        .collect();
    let gained: Vec<PlayerId> = visible
        .into_iter()
        .filter(|id| !tracked.seen_by.contains(id))
        .collect();

    if !lost.is_empty() {
        let frames = encode_frames(&RemoveEntities {
            entity_ids: &[snapshot.id],
        });
        for viewer in lost {
            tracked.seen_by.remove(&viewer);
            links.send_frames(viewer, &frames);
        }
    }
    if !gained.is_empty() {
        let mut frames = encode_frames(&BundleDelimiter);
        for body in tracked.pairing_packets_in(snapshot, index) {
            frames.extend(frame_from_body(&body));
        }
        frames.extend(encode_frames(&BundleDelimiter));
        for viewer in gained {
            tracked.seen_by.insert(viewer);
            links.send_frames(viewer, &frames);
        }
    }
}

/// 改动之前的 `send_changes`：每个包一份「ID + 包体」再加帧长。
fn send_changes_reference(snapshot: &Snapshot<'_>, tracked: &mut TrackedEntity, links: &mut Links) {
    if snapshot.passengers != tracked.last_passengers.as_slice() {
        let body = packet_body(&SetPassengers {
            vehicle: snapshot.id,
            passengers: snapshot.passengers,
        });
        let frames = frame_from_body(&body);
        for &viewer in &tracked.seen_by {
            links.send_frames(viewer, &frames);
        }
        tracked.last_passengers = snapshot.passengers.to_vec();
    }
    let needs_sync = snapshot.needs_sync;
    let sync_velocity = snapshot.sync_velocity;
    let mut frames = Vec::new();
    for body in tracked.reference_step(snapshot, needs_sync, sync_velocity) {
        frames.extend(frame_from_body(&body));
    }
    if !frames.is_empty() {
        tracked.send_to_viewers(links, &frames);
    }
}

impl TrackedEntity {
    /// 官方 `ServerEntity.sendChanges` 这一刻的全部包，按发出顺序。
    /// 返回每个包「ID + 包体」的字节。`needs_sync` 是 `Entity.needsSync`，
    /// `sync_velocity` 是 `Entity.syncVelocity`（`hurtMarked`）。
    ///
    /// All packets of vanilla `ServerEntity.sendChanges` for one tick, in send
    /// order, as "id + body" bytes. `needs_sync` is `Entity.needsSync` and
    /// `sync_velocity` is `Entity.syncVelocity` (`hurtMarked`).
    pub(super) fn reference_step(
        &mut self,
        snapshot: &Snapshot<'_>,
        needs_sync: bool,
        sync_velocity: bool,
    ) -> Vec<Vec<u8>> {
        let mut packets = Vec::new();
        // 官方 `ServerEntity.sendChanges` 开头：`ItemFrame` 每 10 刻（含第 0 刻）先发一次
        // 脏元数据（`sendDirtyEntityData`），再进入移动/朝向判定分支。
        // Vanilla `ServerEntity.sendChanges`: for `ItemFrame`, every 10 ticks (including tick 0)
        // flush dirty entity data before the movement/rotation branch.
        if matches!(snapshot.data, KindData::ItemFrame(_)) && self.tick_count % 10 == 0 {
            let data = snapshot.data.pairing_values();
            let mut items = if data != self.last_data {
                self.reference_dirty_items(snapshot)
            } else {
                Vec::new()
            };
            for item in std::mem::take(&mut self.pending_dirty) {
                if !items
                    .iter()
                    .any(|other| EntityData::index(other) == EntityData::index(&item))
                {
                    items.push(item);
                }
            }
            items.sort_by_key(EntityData::index);
            self.last_data = data;
            if !items.is_empty() {
                packets.push(packet_body(&SetEntityData {
                    entity_id: snapshot.id,
                    items: &items,
                }));
            }
        }
        // `SteppedInterpolationTracker.updateTracking` 每刻都加一，`getPositionPath`
        // 在发位置包时把攒下的刻数记成一步，然后清空。
        if !snapshot.data.is_projectile() {
            self.ticks_since_step += 1;
        }
        if snapshot.sync_position {
            self.ticks_since_step = 0;
        }
        let interval = update_interval(snapshot.entity_type);
        // `syncPosition` 时先把 tickCount 对齐到下一个周期，官方在周期判定之前做。
        // Vanilla aligns tickCount to the next interval before testing it.
        if let (true, Some(period)) = (snapshot.sync_position, interval) {
            self.tick_count = self.tick_count / period * period + period;
        }
        let due = interval.is_some_and(|period| self.tick_count % period == 0);
        let data = snapshot.data.pairing_values();
        // 官方 `ServerEntity.sendChanges` 只要 `entityData.isDirty()` 为真就会发，
        // 含构造阶段记进 `pending_dirty` 的初始脏项（例如 `updateInterval = Integer.MAX_VALUE` 的画和展示框）。
        // Vanilla `ServerEntity.sendChanges` triggers whenever `entityData.isDirty()`,
        // including constructor-time `pending_dirty` items (e.g. paintings/frames with max interval).
        let dirty = data != self.last_data || !self.pending_dirty.is_empty();
        let mut head_packet = None;
        if needs_sync || due || dirty {
            let yaw = pack_degrees(snapshot.yaw);
            let pitch = snapshot.data.mob_x_rot().map_or(0, pack_degrees);
            let rotation_changed = yaw != self.last_yaw || pitch != self.last_pitch;
            self.teleport_delay += 1;
            let movement = self.choose_movement(snapshot, rotation_changed);
            // `trackDelta` 为真、或者生物在滑翔、或者 needsSync 时都查速度。
            // Vanilla checks velocity for trackDelta, fall-flying mobs, or needsSync.
            // 官方：`!needsSync && !trackDelta && !fallFlying` 时才跳过速度检查。
            // Vanilla skips the velocity check only for `!needsSync && !trackDelta && !fallFlying`.
            if needs_sync || snapshot.track_deltas() || snapshot.fall_flying {
                let diff = snapshot.delta.distance_to_sqr(self.last_movement);
                if diff > MOTION_TOLERANCE || (diff > 0.0 && snapshot.delta.length_sqr() == 0.0) {
                    self.last_movement = snapshot.delta;
                    packets.push(packet_body(&SetEntityMotion {
                        entity_id: snapshot.id,
                        movement: snapshot.delta,
                    }));
                }
            }
            if let Some(movement) = movement {
                packets.push(self.reference_movement_body(snapshot, movement, yaw, pitch));
                if movement.has_position() {
                    self.base = snapshot.position;
                }
                if movement.has_rotation() {
                    self.last_yaw = yaw;
                    self.last_pitch = pitch;
                }
            }
            // `sendDirtyEntityData` 排在移动包后面；没有移动包时也照样发。
            // `sendDirtyEntityData` follows the movement packet, or stands alone.
            let mut items = if dirty {
                self.reference_dirty_items(snapshot)
            } else {
                Vec::new()
            };
            for item in std::mem::take(&mut self.pending_dirty) {
                if !items
                    .iter()
                    .any(|other| EntityData::index(other) == EntityData::index(&item))
                {
                    items.push(item);
                }
            }
            // `packDirty` 按 ID 顺序遍历，补进来的脏项也要排进去。
            // `packDirty` walks the IDs in order, including the forced items.
            items.sort_by_key(EntityData::index);
            self.last_data = data;
            if !items.is_empty() {
                packets.push(packet_body(&SetEntityData {
                    entity_id: snapshot.id,
                    items: &items,
                }));
            }
            // `sendDirtyEntityData` 里紧接着发 `update_attributes`。
            packets.extend(self.reference_attribute_packets(snapshot));
            // 官方每个周期都 `interpolationTracker.clear()`，把攒下的刻数清零。
            self.ticks_since_step = 0;
        }
        // 官方只在周期分支里查头部朝向；`Math.abs(byte差)` 等于打包字节不等。
        // Vanilla checks head rotation only inside the cycle branch.
        let head = snapshot.data.mob_head_rot().map_or(0, pack_degrees);
        if (needs_sync || due || dirty) && head != self.last_head {
            self.last_head = head;
            head_packet = Some(packet_body(&RotateHead {
                entity_id: snapshot.id,
                head_yaw: head,
            }));
        }
        if let Some(packet) = head_packet {
            packets.push(packet);
        }
        self.tick_count += 1;
        if sync_velocity {
            // 箭的 syncVelocity 来自 markHurt；官方这个分支不更新常规速度基线。
            // Arrow syncVelocity comes from markHurt; vanilla leaves its regular velocity baseline intact.
            if !snapshot.data.is_projectile() {
                self.last_movement = snapshot.delta;
            }
            packets.push(packet_body(&SetEntityMotion {
                entity_id: snapshot.id,
                movement: snapshot.delta,
            }));
        }
        packets
    }

    /// 只发变了的元数据；`last_data` 是上一刻发出去的非默认值。
    /// 官方 `packDirty` 的关键是：从「非默认」变回「默认」也要发一条默认值
    /// （例如小牛长大时 index 16 发 `false`），所以按 index 做并集比较。
    ///
    /// Only changed metadata is sent. Crucially, vanilla's `packDirty` also
    /// sends the default value when an item goes from non-default back to
    /// default (e.g. a baby growing up sends `false` at index 16), so this is
    /// an index-based union diff rather than a diff of non-default lists.
    fn reference_dirty_items(&self, snapshot: &Snapshot<'_>) -> Vec<EntityData> {
        let current = snapshot.data.pairing_values();
        let mut indices: Vec<u8> = current
            .iter()
            .chain(&self.last_data)
            .map(EntityData::index)
            .collect();
        indices.sort_unstable();
        indices.dedup();
        let mut out = Vec::new();
        for index in indices {
            let now = current.iter().find(|item| EntityData::index(item) == index);
            let before = self
                .last_data
                .iter()
                .find(|item| EntityData::index(item) == index);
            let item = match now {
                Some(item) if Some(item) != before => item.clone(),
                None if matches!(snapshot.data, KindData::Arrow(_)) => match index {
                    0 => EntityData::SharedFlags(0),
                    5 => EntityData::NoGravity(false),
                    entity_types::ARROW_FLAGS => EntityData::ArrowFlags(0),
                    entity_types::ARROW_PIERCE => EntityData::ArrowPierce(0),
                    entity_types::ARROW_IN_GROUND => EntityData::ArrowInGround(false),
                    entity_types::ARROW_COLOR => EntityData::ArrowColor(-1),
                    _ => continue,
                },
                None if matches!(snapshot.data, KindData::Painting(_)) => match index {
                    2 => EntityData::NoCustomName,
                    8 => EntityData::HangingDirection(Direction::South),
                    9 => EntityData::PaintingVariant(mc_bamboo_data::painting::DEFAULT_VARIANT),
                    _ => continue,
                },
                None if matches!(snapshot.data, KindData::ItemFrame(_)) => match index {
                    0 => EntityData::SharedFlags(0),
                    2 => EntityData::NoCustomName,
                    8 => EntityData::HangingDirection(Direction::South),
                    9 => EntityData::ItemFrameItem(ItemStack::empty()),
                    10 => EntityData::ItemFrameRotation(0),
                    _ => continue,
                },
                None if matches!(snapshot.data, KindData::AreaEffectCloud(_)) => match index {
                    8 => EntityData::CloudRadius(
                        mc_bamboo_blocks::entity::area_effect_cloud::DEFAULT_RADIUS,
                    ),
                    9 => EntityData::CloudWaiting(false),
                    _ => continue,
                },
                None if matches!(snapshot.data, KindData::EndCrystal(_)) => match index {
                    8 => EntityData::CrystalBeamTarget(None),
                    9 => EntityData::CrystalShowBottom(true),
                    _ => continue,
                },
                None if matches!(snapshot.data, KindData::FishingHook(_)) => match index {
                    8 => EntityData::FishingHookedEntity(0),
                    9 => EntityData::FishingBiting(false),
                    _ => continue,
                },
                None if before.is_some() => match &snapshot.data {
                    KindData::Boat(_) => boat_default_data(index),
                    KindData::Minecart(cart) => minecart_default_data(index, cart),
                    KindData::Mob(mob) => default_data_for_type(index, mob.mob_type),
                    _ => default_data_for_type(index, mc_bamboo_blocks::entity::mob::MobType::Cow),
                },
                _ => continue,
            };
            out.push(item);
        }
        out
    }

    /// 把选中的移动包写成「ID + 包体」字节。
    fn reference_movement_body(
        &mut self,
        snapshot: &Snapshot<'_>,
        movement: Movement,
        yaw: u8,
        pitch: u8,
    ) -> Vec<u8> {
        match movement {
            Movement::Sync => packet_body(&EntityPositionSync {
                entity_id: snapshot.id,
                path: self.position_path(snapshot.position),
                yaw: snapshot.yaw,
                pitch: snapshot.data.mob_x_rot().unwrap_or(0.0),
                on_ground: snapshot.on_ground,
            }),
            Movement::Position(delta) => packet_body(&MoveEntityPos {
                entity_id: snapshot.id,
                delta: self.vec_delta(delta),
                on_ground: snapshot.on_ground,
            }),
            Movement::PositionRotation(delta) => packet_body(&MoveEntityPosRot {
                entity_id: snapshot.id,
                delta: self.vec_delta(delta),
                yaw,
                pitch,
                on_ground: snapshot.on_ground,
            }),
            Movement::Rotation => packet_body(&MoveEntityRot {
                entity_id: snapshot.id,
                yaw,
                pitch,
                on_ground: snapshot.on_ground,
            }),
        }
    }

    /// `SteppedInterpolationTracker` 的一步：`ticks` 是攒下来的刻数。
    /// 没有攒够一步时是 `Linear`（stepCount 0）。
    /// `sendDirtyEntityData` 里的 `getAttributesToSync`：把变了的可同步属性
    /// 合成一个 `update_attributes` 包。
    fn reference_attribute_packets(&mut self, snapshot: &Snapshot<'_>) -> Vec<Vec<u8>> {
        let KindData::Mob(mob) = &snapshot.data else {
            return Vec::new();
        };
        let mut current = Vec::new();
        for entry in &mob.attributes.entries {
            if !entry.instantiated || !is_client_syncable_attribute(entry.id) {
                continue;
            }
            let modifiers = entry
                .modifiers
                .iter()
                .map(|modifier| {
                    let operation = match modifier.operation {
                        mc_bamboo_blocks::entity::mob::attributes::Operation::AddValue => 0,
                        mc_bamboo_blocks::entity::mob::attributes::Operation::AddMultipliedBase => 1,
                        mc_bamboo_blocks::entity::mob::attributes::Operation::AddMultipliedTotal => 2,
                    };
                    (modifier.id.clone(), modifier.amount, operation)
                })
                .collect();
            current.push((entry.id, entry.base, modifiers, entry.sync_version));
        }
        if current == self.last_attributes {
            return Vec::new();
        }
        let changed: Vec<i32> = current
            .iter()
            .filter(|entry| {
                !self.last_attributes.iter().any(|previous| {
                    previous.0 == entry.0
                        && previous.1 == entry.1
                        && previous.2 == entry.2
                        && previous.3 == entry.3
                })
            })
            .map(|entry| entry.0)
            .collect();
        self.last_attributes = current.clone();
        if changed.is_empty() {
            return Vec::new();
        }
        let mut snapshots = Vec::new();
        let mut modifiers: Vec<Vec<AttributeModifier<'_>>> = Vec::new();
        for (id, base, list, _) in &current {
            if !changed.contains(id) {
                continue;
            }
            modifiers.push(
                list.iter()
                    .map(|(id, amount, operation)| AttributeModifier {
                        id,
                        amount: *amount,
                        operation: match operation {
                            0 => AttributeOperation::AddValue,
                            1 => AttributeOperation::AddMultipliedBase,
                            _ => AttributeOperation::AddMultipliedTotal,
                        },
                    })
                    .collect(),
            );
            snapshots.push((*id, *base));
        }
        let attributes: Vec<AttributeSnapshot<'_>> = snapshots
            .iter()
            .zip(&modifiers)
            .map(|(&(id, base), list)| AttributeSnapshot {
                attribute: id,
                base,
                modifiers: list,
            })
            .collect();
        vec![packet_body(&UpdateAttributes {
            entity_id: snapshot.id,
            attributes: &attributes,
        })]
    }
}
