//! 末影珍珠与扔出它的玩家之间的绑定：使用冷却、飞行中珍珠的注册 / 注销、
//! 区块票、下线 / 上线的存档往返，以及命中落地时的传送。
//!
//! 官方 `ServerPlayer.enderPearls` 是一组 `ThrownEnderpearl` 引用，`setOwner` /
//! `onRemoval` 注册与注销；`saveEnderPearls` 把每枚珍珠整份实体 NBT 写进
//! `ender_pearls` 列表，`loadAndSpawnEnderPearls` 读回来并给落点挂票。
//! `ThrownEnderpearl.tick` 每刻按 `ticketTimer` 续 `TicketType.ENDER_PEARL` 票。
//!
//! Binding between an ender pearl and its player: use cooldown, registration of
//! in-flight pearls, chunk tickets, save/load across sessions, and the landing
//! teleport. Vanilla keeps a `Set<ThrownEnderpearl>` on the player, saves each
//! pearl's full entity NBT in `ender_pearls`, and refreshes the
//! `TicketType.ENDER_PEARL` ticket when its timer expires or it crosses a chunk boundary.

use mc_bamboo_blocks::{
    archive,
    entity::{EntityRow, KindPublic, KindState, thrown_egg::ThrowableKind},
};
use mc_bamboo_core::{DimId, Vec3};
use mc_bamboo_nbt::Tag;
use mc_bamboo_protocol::{
    components::{ComponentValue, defaults},
    item::ItemStack,
};

use crate::{inbound::PlayerId, region::Region};

/// `saveEnderPearls` 里每枚珍珠带的维度键。
const DIMENSION_KEY: &str = "ender_pearl_dimension";

/// 物品堆的 `use_cooldown` 组件：返回（刻数，冷却组）。`ticks()` 是
/// `seconds * 20.0F` 再截成 int，官方的 `UseCooldown.apply` 用它。
///
/// The stack's `use_cooldown` component: (ticks, cooldown group). `ticks()` is
/// `seconds * 20.0F` narrowed to an int.
pub(crate) fn use_cooldown(stack: &ItemStack) -> (i32, Option<String>) {
    let patch = stack.patch();
    let Some(ComponentValue::UseCooldown {
        seconds,
        cooldown_group,
    }) = defaults::resolve(
        stack.item,
        &patch,
        mc_bamboo_data::registries::data_component_type::USE_COOLDOWN,
    )
    else {
        return (0, None);
    };
    ((*seconds * 20.0) as i32, cooldown_group.clone())
}

/// `ServerPlayerGameMode.useItem` 开头的 `getCooldowns().isOnCooldown(stack)`。
pub(crate) fn on_cooldown(player: &crate::player::Player, stack: &ItemStack) -> bool {
    if player.cooldowns.is_empty() {
        return false;
    }
    let (_, group) = use_cooldown(stack);
    player
        .cooldowns
        .is_on_cooldown(stack.item, group.as_deref())
}

/// `ItemStack.use` 成功后 `UseCooldown.apply`：给玩家挂上冷却。返回
/// `ServerItemCooldowns.onCooldownStarted` 要发的冷却包。
///
/// `UseCooldown.apply` after a successful `ItemStack.use`. Returns the packet
/// `ServerItemCooldowns.onCooldownStarted` sends.
#[must_use = "send the returned cooldown to the client or call apply_and_send_cooldown"]
pub(crate) fn apply_cooldown(
    region: &mut Region,
    id: PlayerId,
    stack: &ItemStack,
) -> Option<mc_bamboo_protocol::packet::play::Cooldown> {
    let player = region.players.get_mut(&id)?;
    let (ticks, group) = use_cooldown(stack);
    if ticks <= 0 {
        return None;
    }
    Some(start_cooldown(
        &region.extended_hooks,
        &mut region.plugins,
        region.global.time.0,
        player,
        stack.item,
        group,
        ticks,
    ))
}

/// Keep the local timer and the client's cooldown indicator in sync. A veto
/// can return a zero-duration correction that must also reach the client.
pub(crate) fn apply_and_send_cooldown(region: &mut Region, id: PlayerId, stack: &ItemStack) {
    if let Some(packet) = apply_cooldown(region, id, stack) {
        region.links.send(id, &packet);
    }
}

/// 三种入口共用同一组键。拒绝时回发旧的剩余时间以修正客户端预测。
/// All sources share one key. On refusal correct prediction with the old time left.
pub(crate) fn start_cooldown(
    hooks: &mc_bamboo_plugin::ExtendedHooks,
    plugins: &mut Option<Box<crate::plugin::IslandPlugins>>,
    now: i64,
    player: &mut crate::player::Player,
    item: i32,
    group: Option<String>,
    ticks: i32,
) -> mc_bamboo_protocol::packet::play::Cooldown {
    use crate::item_cooldowns::CooldownKey;
    let name = group.map_or(CooldownKey::Item(item), CooldownKey::Group);
    let group = match &name {
        CooldownKey::Item(_) => None,
        CooldownKey::Group(key) => Some(key.as_str()),
    };
    let key = name.group_name();
    let duration = if hooks.contains(mc_bamboo_plugin::abi::PLAYER_ITEM_COOLDOWN)
        && crate::plugin::refuses_cooldown(plugins, now, player, item, ticks, &key)
    {
        player.cooldowns.remaining(item, group)
    } else {
        player.cooldowns.add(item, group, ticks);
        ticks
    };
    mc_bamboo_protocol::packet::play::Cooldown {
        group: key,
        duration,
    }
}

/// 玩家扔出一枚珍珠，注册到他的 `enderPearls` 集合里。
pub(crate) fn register(region: &mut Region, id: PlayerId, pearl: i32) {
    if let Some(player) = region.players.get_mut(&id) {
        player.ender_pearls.insert(pearl);
    }
}

/// 原地读 Owner 时更新运行时引用和登记；读档本身不续区块票。
/// Update references and registration when reloading Owner, without refreshing the ticket.
pub(crate) fn reload_owner(region: &mut Region, before: &EntityRow, after: &mut EntityRow) {
    use mc_bamboo_blocks::entity::thrown_egg::PearlEvent;
    if let (KindState::Egg(old), KindState::Egg(new)) = (&before.state.kind, &mut after.state.kind)
        && new.kind == ThrowableKind::EnderPearl
    {
        new.keep_pearl_timer(old);
        if new.owner_uuid == old.owner_uuid {
            new.owner = old.owner;
        } else {
            new.owner = new.owner_uuid.and_then(|uuid| {
                region
                    .players
                    .values()
                    .find(|p| p.uuid.as_bytes() == &uuid)
                    .map(|p| p.id.0)
            });
        }
        if let KindPublic::Egg(public) = &mut after.public.kind {
            public.owner = new.owner;
        }
        if old.owner_uuid != new.owner_uuid {
            let uid = after.public.uid;
            let event = match new.owner_uuid {
                Some(owner) => PearlEvent::Register {
                    uid,
                    owner,
                    chunk: after.public.chunk_position(),
                },
                None => PearlEvent::Remove(uid),
            };
            region.entities.pearl_events.push(event);
        }
    }
}

/// `ThrownEnderpearl.onRemoval`：注销一枚珍珠。
pub(crate) fn unregister(region: &mut Region, owner: [u8; 16], pearl: i32) {
    for player in region.players.values_mut() {
        if *player.uuid.as_bytes() == owner {
            player.ender_pearls.remove(pearl);
        }
    }
}

/// `Effect::EnderPearlTeleport`：走正式的传送入口，清下落距离。
/// 官方 `ServerPlayer.teleport` 成功后调 `resetFallDistance()` 和
/// `resetCurrentImpulseContext()`，再受 5 点 `ender_pearl` 伤害。
///
/// `Effect::EnderPearlTeleport`: use the normal teleport entry and clear fall
/// distance.
pub(crate) fn teleport(region: &mut Region, target: i32, position: Vec3) {
    let id = PlayerId(target);
    let now = region.tick;
    // 不是作为乘客传送：官方 `ServerPlayer.teleport` 先 `removeVehicle`。
    // Not a passenger teleport: vanilla `ServerPlayer.teleport` calls `removeVehicle` first.
    crate::riding::remove_vehicle(region, id);
    let Some(player) = region.players.get_mut(&id) else {
        return;
    };
    teleport_unmounted(
        player,
        &mut region.links,
        &mut region.player_grid,
        now,
        position,
    );
}

/// 同岛命中时直接更新玩家和空间索引。 / Update the player and spatial index on a local landing.
pub(crate) fn teleport_unmounted(
    player: &mut crate::player::Player,
    links: &mut crate::links::Links,
    grid: &mut crate::player_grid::PlayerGrid,
    now: crate::region::RegionTick,
    position: Vec3,
) {
    crate::movement::teleport_with_relative_rotation(player, links, grid, now, position);
    player.motion.delta = Vec3::default();
    player.motion.fall_distance = 0.0;
    player.on_ground = false;
}

/// `ServerPlayer.saveEnderPearls`：每枚未移除的珍珠写整份实体 NBT 加
/// `ender_pearl_dimension`。空集合返回空表，编码时整个键都不写。
///
/// `ServerPlayer.saveEnderPearls`: one full entity tag plus
/// `ender_pearl_dimension` per live pearl. An empty set omits the key.
pub(crate) fn save_tag(
    dim: DimId,
    row: &EntityRow,
    data: Option<&Vec<(String, Tag)>>,
) -> Option<Tag> {
    if row.public.removed {
        return None;
    }
    let mut tag = archive::write_entity(row).ok()?;
    if let Tag::Compound(entries) = &mut tag {
        if let Some(values) = data {
            entries.push(("BukkitValues".into(), Tag::Compound(values.clone())));
        }
        entries.push((DIMENSION_KEY.to_owned(), Tag::String(dim.key().to_owned())));
    }
    Some(tag)
}

/// 交付前一枚珍珠的存档状态。 / A saved pearl awaiting delivery to its owning island.
pub(crate) struct SavedPearl {
    pub(crate) dim: DimId,
    pub(crate) row: EntityRow,
    pub(crate) data: Option<Vec<(String, Tag)>>,
}

/// 按实体标签里的维度和主人恢复，不改写 Owner。
/// Restore the saved dimension and owner without rewriting the Owner tag.
pub(crate) fn read_tag(tag: &Tag) -> Option<SavedPearl> {
    let Tag::Compound(entries) = tag else {
        return None;
    };
    let (_, Tag::String(key)) = entries.iter().find(|(key, _)| key == DIMENSION_KEY)? else {
        return None;
    };
    let dim = DimId::from_key(key)?;
    let row = archive::read_entity(tag, 0).ok()??;
    if !matches!(&row.state.kind,KindState::Egg(egg) if egg.kind == ThrowableKind::EnderPearl) {
        return None;
    }
    let data = match archive::field(tag, "BukkitValues") {
        Some(Tag::Compound(values)) => Some(values.clone()),
        _ => None,
    };
    Some(SavedPearl { dim, row, data })
}

/// 在记录的维度生成珍珠，用已解析的主人编号重建运行时引用。
/// Spawn in the saved dimension and rebuild the runtime reference to the resolved owner.
pub(crate) fn restore(
    region: &mut Region,
    saved: SavedPearl,
    owner: Option<PlayerId>,
) -> Option<i32> {
    let mut row = saved.row;
    if let KindState::Egg(egg) = &mut row.state.kind {
        egg.owner = owner.map(|p| p.0);
    }
    if let KindPublic::Egg(egg) = &mut row.public.kind {
        egg.owner = owner.map(|p| p.0);
    }
    let uid = region.entities.spawn_row(row);
    region.entities.public_at(uid)?;
    if let Some(values) = saved.data {
        region.entities.persistent_data_mut().insert(uid, values);
    }
    if let Some(owner) = owner {
        register(region, owner, uid);
    }
    Some(uid)
}

/// 在主人维度检查死亡规则；片尾中的玩家仍保留珍珠。
/// Check the death rule in the owner's dimension. Players in the credits retain their pearls.
pub(crate) fn remove_dead_owners_pearls(region: &mut Region, vanish: bool) {
    let doomed: Vec<(i32, [u8; 16])> = region
        .players
        .iter()
        .filter(|(_, player)| {
            vanish
                && (player.dead || player.health.health <= 0.0)
                && !player.won_game
                && !player.ender_pearls.is_empty()
        })
        .flat_map(|(_, player)| {
            let uuid = *player.uuid.as_bytes();
            player.ender_pearls.iter().map(move |uid| (uid, uuid))
        })
        .collect();
    for (uid, uuid) in doomed {
        if region
            .edit_entity(uid, |entity| entity.removed = true)
            .is_none()
        {
            region.entities.pearl_events.push(
                mc_bamboo_blocks::entity::thrown_egg::PearlEvent::OwnerDied { uid, owner: uuid },
            );
        }
        unregister(region, uuid, uid);
    }
}

/// `PlayerList.remove`：先把珍珠写进玩家存档，再按 `UNLOADED_WITH_PLAYER` 把
/// 世界里的珍珠标记移除。调用方在 `save_one_player` 之前刷新快照，之后调用这里。
///
/// `PlayerList.remove`: save the in-flight pearls into the player file, then mark
/// them removed with `UNLOADED_WITH_PLAYER`. The caller refreshes the snapshot
/// before saving and calls this afterwards.
pub(crate) fn remove_on_leave(region: &mut Region, id: PlayerId) {
    let Some(player) = region.players.get_mut(&id) else {
        return;
    };
    for uid in std::mem::take(&mut player.ender_pearls).iter() {
        if let Some(entity) = region.entities.public_at(uid) {
            region.dirty.mark_entities(entity.chunk_position());
            region.entities.unload(uid);
            crate::entity_tracking::remove_tracked(region, uid);
        }
    }
}

/// 在本岛取一枚珍珠的存档。 / Snapshot one pearl on this island.
pub(crate) fn local_tag(region: &Region, uid: i32) -> Option<Tag> {
    let entity = region.entities.get(uid)?;
    save_tag(
        region.dim,
        &entity.split(),
        region.entities.persistent_data().get(&uid),
    )
}

/// 同一玩家在各岛的珍珠必须按同一个集合遍历，不能按岛串接。
/// Traverse the player's set across all islands, without grouping by island.
pub(crate) fn ordered_tags(
    player: &crate::player::Player,
    lookup: impl FnMut(i32) -> Option<Tag>,
) -> Vec<Tag> {
    player.ender_pearls.iter().filter_map(lookup).collect()
}

/// 推进玩家的物品冷却。 / Advance item cooldowns.
pub(crate) fn tick(region: &mut Region) {
    for (id, player) in &mut region.players {
        // `ServerItemCooldowns.onCooldownEnded`：到点的冷却各发一个 0 刻的冷却包。
        // `ServerItemCooldowns.onCooldownEnded`: a zero-tick packet per ended cooldown.
        for ended in player.cooldowns.tick() {
            region.links.send(
                *id,
                &mc_bamboo_protocol::packet::play::Cooldown {
                    group: ended.group_name(),
                    duration: 0,
                },
            );
        }
    }
}

#[cfg(test)]
mod tests;
