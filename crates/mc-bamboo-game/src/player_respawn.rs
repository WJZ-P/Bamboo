//! 玩家重生：原地重置 `Player`，发官方 `PlayerList.respawn` 的整套包。
//!
//! 官方重建 `ServerPlayer` 再 `restoreFrom(old, keepEverything)`；Bamboo
//! **只换状态、不换对象**，保留 `EntitySync.seen_by`、菜单、`player_grid`、
//! `links` 和岛里按玩家分的各张表。[`reset_after_respawn`] 是「重置哪些 /
//! 保留哪些」的唯一入口，对应官方 `ServerPlayer.<init>` + `restoreFrom`：
//! 以后若要改成重建对象，只改这一处和包序列。
//!
//! Vanilla rebuilds `ServerPlayer` and calls `restoreFrom`; Bamboo resets the
//! state in place, keeping the entity pairings, menus, grid, links and all
//! per-player island tables. [`reset_after_respawn`] is the single place that
//! decides what is reset and what is kept, mirroring the official constructor
//! plus `restoreFrom`.

use mc_bamboo_data::gamerules;
use mc_bamboo_protocol::{
    item::ItemStack,
    packet::play::{
        ChangeDifficulty, ContainerSetContent, GameEvent, GameMode, InitializeBorder, Respawn,
        SetDefaultSpawnPosition, SetEntityData, SetEquipment, SetExperience, SetHeldSlot,
    },
};

use crate::{
    inbound::PlayerId,
    player::Player,
    player_health::{FoodData, PlayerHealth},
    region::Region,
    world_state::RespawnData,
};

/// `keepInventory` 打开或死者是旁观者时，`restoreFrom` 会搬物品栏 / 经验 /
/// Score；否则这些字段由新 `ServerPlayer` 的构造函数给默认值。`enchantmentSeed`
/// 和 `enderChestInventory` 两种情况下都原样搬。
///
/// `restoreFrom` transfers inventory / XP / score only with `keepInventory`
/// or when the dead player is a spectator. The enchantment seed and ender chest
/// are always kept.
fn transfer_inventory_xp_and_score(player: &mut Player, keep_items: bool, keep_experience: bool) {
    if !keep_items {
        player.inventory = crate::inventory::Inventory::default();
    }
    if !keep_experience {
        player.experience = crate::experience::Experience::default();
        player.score = 0;
    }
}

/// 官方 `ServerPlayer.<init>` + `restoreFrom(old, keepEverything=false)` 的等价物。
///
/// **重置**：生命 / 吸收 / 三个受伤倒计时 / 饥饿四字段（构造默认值）、
/// `dead` / `deathTime` / `combat_entries` / 击杀归属 / `in_combat` / `awaiting_respawn`、
/// `lastSent*` 三个同步哨兵、经验 / Score（非 keepInventory）、物品栏（非 keepInventory）、
/// 菜单光标 / 采矿 / 实体移动状态、`takeXpDelay`、`recorded_criteria`、
/// `entity_ticks` 归零（新实体从 0 开始）。
///
/// **保留**：`id` / `uuid` / `name` / `game_mode` / 权限、客户端设置、位置与朝向、
/// `EntitySync`（含 `seen_by`、姿态元数据）、菜单表、`player_grid` 登记、`links`、
/// `inbox`、`random`、`enchantment_seed`、`ender_chest`、`respawn` 配置、
/// `last_death_location`（官方 restoreFrom 搬它）、`chat`、`spam`、
/// `last_action_millis` / `peer_ips`。`last_death_location` 同时写进重生包。
///
/// 所有新增字段都不是绝对时刻；`entity_ticks` 是相对 tick 数，整行随
/// `IslandPart::Players` 搬，岛拆合不需要时钟平移。
///
/// Equivalent of the official constructor + `restoreFrom(old, false)`.
/// Reset: health / absorption / three hurt countdowns / four food fields,
/// death flags, the three last-sent sentinels, XP / score / inventory (unless
/// keepInventory), cursor / mining / entity motion, XP pickup delay,
/// scoreboard criteria and the relative entity tick counter.
/// Kept: identity, game mode, permissions, client settings, position and
/// rotation, `EntitySync` (including `seen_by`), menus, grid, links, inbox,
/// random, enchantment seed, ender chest, respawn config, last death location,
/// chat and throttlers. No absolute instants are stored.
pub(crate) fn reset_after_respawn(region: &mut Region, id: PlayerId, keep_inventory: bool) {
    let spectator = region
        .players
        .get(&id)
        .is_some_and(|p| p.game_mode == GameMode::Spectator);
    let keep = keep_inventory || spectator;
    let asked = crate::plugin::entities::DeathOutcome::take(&mut region.players, id);
    let Some(player) = region.players.get_mut(&id) else {
        return;
    };
    // 官方重建 `ServerPlayer` 再 `restoreFrom(old, false)`：效果表清空，
    // 属性表保留修改过的基础值（`assignBaseValues`），清掉永久修饰符，
    // 再按保留下来的装备与游戏模式重建临时修饰符。
    // Vanilla rebuilds `ServerPlayer` and calls `restoreFrom(old, false)`:
    // effects clear, attribute base values carry over (`assignBaseValues`),
    // permanent modifiers clear, then transient modifiers rebuild.
    player.post_effects.clear();
    player.post_effects_dirty = true;
    player.effects = mc_bamboo_blocks::entity::mob::effects::EffectMap::new();
    // 新对象没有漂浮起点和开始下落的位置；`restoreFrom` 抄被炸到的位置和炸它的实体。
    // A fresh object has no levitation start or fall start; `restoreFrom` copies the
    // explosion impact and its cause.
    player.trigger_tracking = crate::advancement_triggers::TriggerTracking {
        explosion: player.trigger_tracking.explosion,
        ..Default::default()
    };
    player.environment = crate::player_environment::Environment::default();
    player.arrows = Default::default();
    player.stingers = Default::default();
    let mut fresh_attributes = mc_bamboo_blocks::entity::mob::attributes::Attributes::player();
    for old in &player.attributes.entries {
        if let Some(entry) = fresh_attributes
            .entries
            .iter_mut()
            .find(|entry| entry.id == old.id)
            && entry.base.to_bits() != old.base.to_bits()
        {
            entry.base = old.base;
            entry.instantiated = true;
        }
    }
    player.attributes = fresh_attributes;
    player.sync.sent_attributes.clear();
    // 新实体没有上一刻的 location 效果；装备快照也要和（可能清空的）物品栏一致。
    // A fresh entity has no active location effects; the equipment snapshot must
    // match the possibly cleared inventory.
    player.location_effects = Default::default();
    player.location_modifiers.clear();
    player.last_location_pos = None;
    transfer_inventory_xp_and_score(
        player,
        keep || asked.keeps_items(),
        keep || asked.keeps_experience(),
    );
    for (index, slot) in mc_bamboo_blocks::entity::mob::equipment::SLOTS
        .into_iter()
        .enumerate()
    {
        player.last_location_equipment[index] = player
            .inventory
            .equipment(slot)
            .cloned()
            .unwrap_or_else(mc_bamboo_protocol::item::ItemStack::empty);
    }
    crate::player_attributes::rebuild_player(player, false);
    let max_health = player
        .attributes
        .value(mc_bamboo_data::registries::attribute::MAX_HEALTH) as f32;
    player.health = PlayerHealth {
        health: max_health,
        food: FoodData::default(),
        ..PlayerHealth::default()
    };
    player.dead = false;
    player.publish_anger_target(&region.entities);
    player.use_item = None;
    player.weapon_use = None;
    player.sync.flying = player.game_mode == GameMode::Spectator;
    player.fly_speed = crate::region::ABILITIES.flying_speed;
    player.walk_speed = crate::region::ABILITIES.walking_speed;
    player.sync.set_fall_flying(false);
    player.fall_fly_ticks = 0;
    player.awaiting_respawn = false;
    player.in_combat = false;
    player.combat_entries.clear();
    player.combat_idle_ticks = 0;
    player.hurt_by_player = None;
    player.hurt_by_mob = None;
    player.health_sync = crate::player_hurt::HealthSync::INITIAL;
    player.last_sent_exp = -1;
    player.take_xp_delay = 0;
    player.skip_drop_experience = false;
    player.recorded_criteria = crate::scoreboard::UNRECORDED_CRITERIA;
    player.entity_ticks = 0;
    player.last_level_up_time = 0;
    player.swing = Default::default();
    player.combat_memory = Default::default();
    player.inventory_cursor = crate::menu::station::InventoryCursor::new();
    player.mining = crate::interaction::mining::Mining::default();
    player.motion.respawn();
    player.teleport.changing_dimension = false;
    player.sync.metadata_dirty = true;
}

/// 官方 `ServerPlayer.<init>` + `restoreFrom(old, keepEverything=true)`（看完片尾）的等价物：
/// 物品栏、经验、分数、生命、饥饿、效果、属性的基础值和永久修饰符都保留（官方是抄到新对象上），
/// 新对象自带的那些照 [`reset_after_respawn`] 归位：受伤和战斗记录、上次发送的血量 / 经验、
/// 移动和采矿状态、传送门冷却（`portalProcess` 抄过去，冷却不抄）。
///
/// Equivalent of the constructor plus `restoreFrom(old, true)` after the
/// credits: inventory, experience, score, health, food, effects, attribute
/// base values and permanent modifiers are kept (vanilla copies them), and
/// what a fresh object brings is reset as in [`reset_after_respawn`]: hurt
/// and combat records, the last-sent sentinels, movement and mining, the
/// portal cooldown (`portalProcess` is copied, the cooldown is not).
pub(crate) fn reset_after_credits(region: &mut Region, id: PlayerId) {
    let Some(player) = region.players.get_mut(&id) else {
        return;
    };
    player.post_effects.clear();
    player.post_effects_dirty = true;
    // 新对象没有开始下落的位置；效果是 `addEffect` 重新加上的，漂浮起点从此刻重新算；
    // 被炸到的位置照抄。
    // A fresh object has no fall start; effects are re-added through `addEffect`, so the
    // levitation start restarts now; the explosion impact is copied.
    let levitating = player
        .effects
        .has(mc_bamboo_data::registries::mob_effect::LEVITATION);
    player.trigger_tracking = crate::advancement_triggers::TriggerTracking {
        // 新对象的 `tickCount` 从 0 开始（下面清零）。
        // The fresh object's `tickCount` starts at 0 (cleared below).
        levitation: levitating.then(|| (0, player.position())),
        starting_to_fall: None,
        explosion: player.trigger_tracking.explosion,
        inventory: Default::default(),
    };
    player.environment = crate::player_environment::Environment::default();
    player.arrows = Default::default();
    player.stingers = Default::default();
    player.sync.sent_attributes.clear();
    player.location_effects = Default::default();
    player.location_modifiers.clear();
    player.last_location_pos = None;
    player.health = PlayerHealth {
        health: player.health.health,
        absorption: player.health.absorption,
        food: player.health.food,
        ..PlayerHealth::default()
    };
    player.dead = false;
    player.publish_anger_target(&region.entities);
    player.portal.cooldown = 0;
    player.use_item = None;
    player.weapon_use = None;
    player.sync.flying = player.game_mode == GameMode::Spectator;
    player.fly_speed = crate::region::ABILITIES.flying_speed;
    player.walk_speed = crate::region::ABILITIES.walking_speed;
    player.sync.set_fall_flying(false);
    player.fall_fly_ticks = 0;
    player.awaiting_respawn = false;
    player.in_combat = false;
    player.combat_entries.clear();
    player.combat_idle_ticks = 0;
    player.hurt_by_player = None;
    player.hurt_by_mob = None;
    player.health_sync = crate::player_hurt::HealthSync::INITIAL;
    player.last_sent_exp = -1;
    player.take_xp_delay = 0;
    player.skip_drop_experience = false;
    player.recorded_criteria = crate::scoreboard::UNRECORDED_CRITERIA;
    player.entity_ticks = 0;
    player.last_level_up_time = 0;
    player.swing = Default::default();
    player.combat_memory = Default::default();
    player.inventory_cursor = crate::menu::station::InventoryCursor::new();
    player.mining = crate::interaction::mining::Mining::default();
    player.motion.respawn();
    player.teleport.changing_dimension = false;
    player.sync.metadata_dirty = true;
}

/// 官方 `PlayerList.respawn` 的等价物。先照 `findRespawnPositionAndUseSpawnBlock` 找重生点：
/// 玩家自己的重生点（床、重生锚、`/spawnpoint`）加载在这个岛上时当场找（锚扣充能），
/// 找不到或者没有时用世界出生点。重生点（或者世界出生点）在别的维度时交给主控：刻尾等那边
/// 的区块加载出来，在那边找，再把玩家搬过去（[`crate::dimension_change::TransitTarget::Respawn`]）。
/// 落点在同一个维度的别的岛上时照旧经 `place_player` / `relocate_players` 搬。
///
/// Equivalent of `PlayerList.respawn`. The respawn point is resolved as in
/// `findRespawnPositionAndUseSpawnBlock`: the player's own point (bed,
/// anchor, `/spawnpoint`) in this dimension is looked up here (spending an
/// anchor charge), else the world spawn. A point (or world spawn) in another
/// dimension goes to the master, which waits for that chunk at the tick
/// tail, resolves it there and moves the player
/// ([`crate::dimension_change::TransitTarget::Respawn`]).
pub(crate) fn respawn(region: &mut Region, id: PlayerId) {
    let Some(player) = region.players.get(&id) else {
        return;
    };
    if !player.dead {
        return;
    }
    // `PlayerList.respawn` 的 `removePlayerImmediately(player, KILLED)`：死后不到 20 刻就重生时，
    // 死亡回调（编织 / 盘旋 / 渗浆）在这里跑。
    // `PlayerList.respawn`'s `removePlayerImmediately(player, KILLED)`: a respawn within 20
    // ticks of death runs the death callbacks (weaving, wind charged, oozing) here.
    if player.death_effects_in.is_some() {
        crate::player_trial_effects::on_removed(region, id);
    }
    let Some(player) = region.players.get(&id) else {
        return;
    };
    let personal = player.respawn;
    let forced = player.respawn_forced;
    #[cfg(test)]
    let local =
        crate::dimension_change::broken(crate::dimension_change::TransitBreak::LocalRespawn);
    #[cfg(not(test))]
    let local = false;
    // 重生点在别的维度，或者在这个维度却没加载在这个岛上（在别的岛上，或者哪儿都没加载）：
    // 交给主控等那个区块、在拿着它的岛上找。
    // The point is in another dimension, or in this one but not loaded on
    // this island (on another island, or nowhere): the master waits for the
    // chunk and looks on the island holding it.
    if let Some(spawn) = personal
        && (spawn.dim != region.dim || !region.chunks.is_loaded(spawn.pos.chunk()))
        && !local
    {
        crate::dimension_change::request(
            region,
            id,
            spawn.dim,
            crate::dimension_change::TransitTarget::Respawn { missing: false },
        );
        return;
    }
    let spot = personal.and_then(|spawn| resolve_personal(region, spawn, forced));
    let missing = personal.is_some() && spot.is_none();
    let world_dim = region.global.spawn.dim;
    if spot.is_none() && world_dim != region.dim && !local {
        if missing && let Some(player) = region.players.get_mut(&id) {
            player.respawn = None;
        }
        crate::dimension_change::request(
            region,
            id,
            world_dim,
            crate::dimension_change::TransitTarget::Respawn { missing },
        );
        return;
    }
    respawn_resolved(region, id, spot, missing);
}

/// `ServerPlayer.findRespawnAndUseSpawnBlock(level, config, consume = true)`：在这个岛上找玩家
/// 自己的重生点（`spawn` 要在这个维度）。区块没加载时按找不到（官方同步加载；主控在跨维度时
/// 先等区块）。重生锚扣充能产生的方块更新当场发出。
///
/// `ServerPlayer.findRespawnAndUseSpawnBlock(level, config, consume =
/// true)` on this island (`spawn` must be in this dimension). An unloaded
/// chunk counts as not found (vanilla loads it synchronously; across
/// dimensions the master waits for the chunk first). The block update from
/// spending an anchor charge goes out at once.
pub(crate) fn resolve_personal(
    region: &mut Region,
    spawn: RespawnData,
    forced: bool,
) -> Option<mc_bamboo_blocks::respawn::RespawnSpot> {
    if !region.chunks.is_loaded(spawn.pos.chunk()) {
        return None;
    }
    let (spot, effects) = {
        let (mut level, ticks) = region.block_level();
        let mut world = mc_bamboo_blocks::World::new(&mut level, ticks);
        let spot = mc_bamboo_blocks::respawn::find_respawn(
            &mut world,
            spawn.pos,
            spawn.yaw,
            spawn.pitch,
            forced,
            true,
        );
        (spot, world.drain_effects())
    };
    crate::interaction::send_effects(region, None, &effects);
    spot
}

/// `PlayerList.respawn` 找到重生点以后的那部分：`spot` 是在这个维度找到的玩家自己的重生点，
/// 没有时用世界出生点（`missing` 表示玩家的重生点失效了：发 `NO_RESPAWN_BLOCK_AVAILABLE`、
/// 清掉重生点）。重置状态、发整套包、站到落点上。
///
/// The part of `PlayerList.respawn` after the point is resolved: `spot` is
/// the player's own point found in this dimension, else the world spawn is
/// used (`missing` means the player's point broke: send
/// `NO_RESPAWN_BLOCK_AVAILABLE` and clear it). Reset, send the sequence and
/// stand at the landing.
pub(crate) fn respawn_resolved(
    region: &mut Region,
    id: PlayerId,
    spot: Option<mc_bamboo_blocks::respawn::RespawnSpot>,
    missing: bool,
) {
    if !region.players.get(&id).is_some_and(|player| player.dead) {
        return;
    }
    respawn_placed(region, id, spot, missing, false, true);
}

/// 在插件指定的地方重生（`respawn` 带位置）。不用玩家自己的重生点，也不扣锚。区块不在这个岛上时
/// 交给主控等它加载，再把人搬过去。
///
/// Respawn at a place a plugin chose. The player's own point is not used and no anchor is spent.
/// When the chunk is not on this island the master waits for it and moves the player there.
pub(crate) fn respawn_at(
    region: &mut Region,
    id: PlayerId,
    to: mc_bamboo_core::DimId,
    spot: crate::dimension_change::DimensionTransition,
) {
    if region
        .players
        .get(&id)
        .is_some_and(|player| player.death_effects_in.is_some())
    {
        crate::player_trial_effects::on_removed(region, id);
    }
    let chunk = mc_bamboo_core::ChunkPos::containing(spot.pos.x, spot.pos.z);
    if to == region.dim && region.chunks.is_loaded(chunk) {
        respawn_chosen(region, id, spot);
    } else {
        let target = crate::dimension_change::TransitTarget::RespawnAt(spot);
        crate::dimension_change::request(region, id, to, target);
    }
}

/// [`respawn_at`] 的后一半：人和区块已经在这个岛上。
/// The second half of [`respawn_at`], with the player and the chunk on this island.
pub(crate) fn respawn_chosen(
    region: &mut Region,
    id: PlayerId,
    spot: crate::dimension_change::DimensionTransition,
) {
    if region.players.get(&id).is_some_and(|player| player.dead) {
        let spot = mc_bamboo_blocks::respawn::RespawnSpot {
            position: spot.pos,
            yaw: spot.yaw,
            pitch: spot.pitch,
        };
        respawn_placed(region, id, Some(spot), false, false, false);
    }
}

/// 看完片尾以后的 `PlayerList.respawn(player, true, CHANGED_DIMENSION)`：和死亡重生同一套包，
/// 但 `keepAllPlayerData` 为真（[`reset_after_credits`]）：重生包 `dataToKeep` 是保留属性
/// 修饰符、不扣重生锚的电、不放锚的耗尽音效。玩家已经并进这个岛。
///
/// `PlayerList.respawn(player, true, CHANGED_DIMENSION)` after the credits:
/// the death respawn's packets with `keepAllPlayerData` set
/// ([`reset_after_credits`]): the respawn packet keeps attribute modifiers,
/// no anchor charge is spent and no depletion sound plays. The player is
/// already on this island.
pub(crate) fn respawn_after_credits(
    region: &mut Region,
    id: PlayerId,
    spot: Option<mc_bamboo_blocks::respawn::RespawnSpot>,
    missing: bool,
) {
    respawn_placed(region, id, spot, missing, true, true);
}

/// [`respawn_resolved`] 和 [`respawn_after_credits`] 共用的部分；`keep_all` 是官方
/// `keepAllPlayerData`。
///
/// The part shared by [`respawn_resolved`] and [`respawn_after_credits`];
/// `keep_all` is vanilla `keepAllPlayerData`. `vanilla_spot` 为假时地方是插件指定的，没用上重生锚。
/// With `vanilla_spot` false a plugin chose the place and no anchor was involved.
fn respawn_placed(
    region: &mut Region,
    id: PlayerId,
    spot: Option<mc_bamboo_blocks::respawn::RespawnSpot>,
    missing: bool,
    keep_all: bool,
    vanilla_spot: bool,
) {
    let Some(player) = region.players.get_mut(&id) else {
        return;
    };
    player.dim = region.dim;
    // `handleClientCommand` 在重生前清掉 `wonGame`（新对象本来就是假）。
    // `handleClientCommand` clears `wonGame` before respawning (false on the
    // new object anyway).
    player.won_game = false;
    if missing {
        player.respawn = None;
    }
    let keep_inventory = region.global.rules.bool(gamerules::KEEP_INVENTORY);
    let personal = player.respawn;
    let permission_level = player.permission_level;
    let difficulty = region.global.difficulty as u8;
    let difficulty_locked = region.global.difficulty_locked;
    let border = region.global.world_border.clone();
    let weather = region.global.weather;
    let time = region.global.time;
    // `PlayerList.respawn` 的出生点包和 `sendLevelInfo` 都发 `level.getRespawnData()`：
    // 按边界调整过的那份。
    // The spawn packets of `PlayerList.respawn` and `sendLevelInfo` both carry
    // `level.getRespawnData()`, the border-adjusted spawn.
    let world_spawn = region.effective_spawn();
    let landing = match spot {
        Some(spot) => Ok(crate::spawn_landing::Landing {
            position: spot.position,
            yaw: spot.yaw,
            pitch: spot.pitch,
            candidate: None,
            radius: 0,
            offset: 0,
            random_state: 0,
        }),
        None => crate::spawn_landing::start_world_spawn(region, false),
    };
    let (position, spawn, pending_finder) = match landing {
        Ok(landing) => (
            landing.position,
            RespawnData::of(
                region.dim,
                mc_bamboo_core::BlockPos::new(
                    landing.position.x.floor() as i32,
                    landing.position.y.floor() as i32,
                    landing.position.z.floor() as i32,
                ),
                landing.yaw,
                landing.pitch,
            ),
            None,
        ),
        Err(finder) => (
            crate::region::temporary_position(region),
            world_spawn,
            Some(finder),
        ),
    };
    let ready = pending_finder.is_none();
    // 官方 `PlayerList.respawn` 先 `removePlayerImmediately` 旧玩家 → `Player.remove`：
    // 光标、合成格和还开着的菜单里的东西掉在旧玩家所在的地方（死亡地点），
    // `keepInventory` 开着也一样。要在位置和物品栏重置之前做。
    // Official `PlayerList.respawn` first removes the old player →
    // `Player.remove`: the carried stack, the crafting grid and whatever a still-open
    // menu holds drop where the old player is (the death spot), with `keepInventory`
    // too. This has to precede the position and inventory reset.
    // 片尾的那一次，旧玩家早在 `showEndCredits` 时就移除了（[`crate::dimension_change::depart`]）。
    // For the credits the old player was removed back in `showEndCredits`
    // ([`crate::dimension_change::depart`]).
    #[cfg(test)]
    let keeps = keep_all
        && !crate::dimension_change::broken(crate::dimension_change::TransitBreak::CreditsDropData);
    #[cfg(not(test))]
    let keeps = keep_all;
    if keeps {
        reset_after_credits(region, id);
    } else {
        crate::menu::on_removed(region, id);
        reset_after_respawn(region, id, keep_inventory);
    }
    let player = region.players.get(&id).expect("玩家刚才还在");
    let experience = player.experience;
    let abilities = player.abilities();

    // 官方 `PlayerList.respawn` 的 `connection.send` 顺序：
    // 1) 可选的 NO_RESPAWN_BLOCK_AVAILABLE（Bamboo 的出生点总是可用）
    // 2) Respawn(CommonPlayerSpawnInfo, dataToKeep=0)
    // 3) teleport → player_position
    // 4) set_default_spawn_position
    // 5) change_difficulty
    // 6) set_experience
    // 7) sendActivePlayerEffects：重生后效果表已清空，正常不发包。
    // 8) sendLevelInfo：initialize_border / set_time /
    //    set_default_spawn_position / 雨三个 game_event / game_event 13
    // 9) sendPlayerPermissionLevel（entity_event 权限 + 命令树）
    // 10) addRespawnedPlayer 的配对包、initInventoryMenu 的整套物品栏 /
    //     装备 / 属性 / 手持槽 / 能力包
    // 官方下一刻 `doTick` 再补 set_health / set_experience，这里不提前发。
    let Some(info) = crate::dimension_change::spawn_info(region, id) else {
        return;
    };
    // `ServerPlayer.restoreFrom` 里 `onUpdateAbilities` 最先发；`TeleportTransition.missingRespawnBlock`
    // 的那一包在它之后、Respawn 之前。
    // `onUpdateAbilities` in `ServerPlayer.restoreFrom` goes first; the
    // `TeleportTransition.missingRespawnBlock` packet follows, before Respawn.
    region.links.send(id, &abilities);
    if missing {
        region.links.send(
            id,
            &GameEvent {
                event: GameEvent::NO_RESPAWN_BLOCK_AVAILABLE,
                param: 0.0,
            },
        );
    }
    region.links.send(
        id,
        &Respawn {
            info,
            data_to_keep: if keep_all {
                mc_bamboo_protocol::packet::play::respawn_keep::ATTRIBUTE_MODIFIERS
            } else {
                0
            },
        },
    );
    // `ServerGamePacketListenerImpl.teleport`：绝对坐标、绝对朝向、速度 0。
    // 搜索覆盖的区块没就绪时这一包等 `finish_pending` 补发。
    // `ServerGamePacketListenerImpl.teleport`: absolute position / rotation,
    // zero velocity. When the covered chunks are not ready `finish_pending`
    // sends this packet later.
    if ready {
        crate::command::place_player_at_respawn(region, id, position, spawn.yaw, spawn.pitch);
    } else if let Some(player) = region.players.get_mut(&id) {
        player.set_position(&mut region.player_grid, position);
        player.teleport.awaiting_position = None;
    }
    let spawn_packet = SetDefaultSpawnPosition {
        dimension: world_spawn.dim.key(),
        pos: world_spawn.pos,
        yaw: world_spawn.yaw,
        pitch: world_spawn.pitch,
    };
    region.links.send(id, &spawn_packet);
    region.links.send(
        id,
        &ChangeDifficulty {
            difficulty,
            locked: difficulty_locked,
        },
    );
    region.links.send(
        id,
        &SetExperience {
            experience_progress: experience.progress,
            experience_level: experience.level,
            total_experience: experience.total,
        },
    );
    // `PlayerList.sendActivePlayerEffects`（第 7 步）。重生后为空，
    // 但保留调用点：改成功效保留规则时这里会按官方补发。
    crate::player_effects::send_active(region, id);
    crate::player_effects::send_post_effects(region, id);

    // `PlayerList.sendLevelInfo`。
    region.links.send(
        id,
        &InitializeBorder {
            center_x: border.center_x(),
            center_z: border.center_z(),
            old_size: border.size(),
            new_size: border.lerp_target(),
            lerp_time: border.lerp_time(),
            absolute_max_size: border.absolute_max_size(),
            warning_blocks: border.warning_blocks(),
            warning_time: border.warning_time(),
        },
    );
    region.send_time(id, time);
    region.links.send(id, &spawn_packet);
    if weather.is_raining() {
        region.links.send(
            id,
            &GameEvent {
                event: GameEvent::START_RAINING,
                param: 0.0,
            },
        );
        region.links.send(
            id,
            &GameEvent {
                event: GameEvent::RAIN_LEVEL_CHANGE,
                param: weather.rain_level,
            },
        );
        region.links.send(
            id,
            &GameEvent {
                event: GameEvent::THUNDER_LEVEL_CHANGE,
                param: weather.rain_level * weather.thunder_level,
            },
        );
    }
    region.links.send(
        id,
        &GameEvent {
            event: GameEvent::LEVEL_CHUNKS_LOAD_START,
            param: 0.0,
        },
    );
    region.send_ticking_state(id);
    crate::command::send_session(region, id, permission_level, id.0);
    send_pairing_packets(region, id);

    if let Some(finder) = pending_finder {
        region
            .players
            .get_mut(&id)
            .expect("玩家刚才还在")
            .spawn_pending = Some(crate::spawn_landing::PendingLanding::respawn(finder));
    }
    // `PlayerList.respawn` 末尾：保留下来的重生点是重生锚时给这名玩家放 `RESPAWN_ANCHOR_DEPLETE`
    // （方块角上，`BLOCKS`，音量音高 1，种子取 `level.getRandom()`）。
    // The end of `PlayerList.respawn`: when the kept respawn point is an
    // anchor, play `RESPAWN_ANCHOR_DEPLETE` to this player (block corner,
    // `BLOCKS`, volume and pitch 1, seed from `level.getRandom()`).
    if let Some(spawn) = personal
        && !keep_all
        && vanilla_spot
        && spawn.dim == region.dim
        && region.chunks.block(spawn.pos).is_some_and(|state| {
            mc_bamboo_blocks::BlockState(state).is(mc_bamboo_data::blocks::RESPAWN_ANCHOR)
        })
    {
        let seed = region.random.source().next_long();
        region.links.send(
            id,
            &mc_bamboo_protocol::packet::play::Sound {
                sound: i32::from(mc_bamboo_data::sounds::sound_event(
                    "minecraft:block.respawn_anchor.deplete",
                )),
                inline: None,
                source: mc_bamboo_data::sounds::BLOCKS,
                x: f64::from(spawn.pos.x),
                y: f64::from(spawn.pos.y),
                z: f64::from(spawn.pos.z),
                volume: 1.0,
                pitch: 1.0,
                seed,
            },
        );
    }
}

/// 官方重建玩家后 `ChunkMap.addEntity` 的 `sendPairingData` 和
/// `initInventoryMenu`：元数据、属性、装备、整套物品栏、手持槽、能力。
///
/// Pairing data of the newly added player plus `initInventoryMenu`.
fn send_pairing_packets(region: &mut Region, id: PlayerId) {
    let Some(player) = region.players.get(&id) else {
        return;
    };
    // 官方 `ServerEntity.sendPairingData` 从 `entityData.packDirty` 起，
    // 新玩家全部元数据都算脏：Health（按当前最大生命）、主手、模型层，留下来的吸收和分数。
    let mut items = vec![
        mc_bamboo_protocol::packet::play::EntityData::Health(player.health.health),
        mc_bamboo_protocol::packet::play::EntityData::MainHand(player.client.main_hand),
        mc_bamboo_protocol::packet::play::EntityData::ModelCustomisation(
            player.client.model_customisation,
        ),
    ];
    if player.health.absorption != 0.0 {
        items.push(
            mc_bamboo_protocol::packet::play::EntityData::PlayerAbsorption(
                player.health.absorption,
            ),
        );
    }
    if player.score != 0 {
        items.push(mc_bamboo_protocol::packet::play::EntityData::PlayerScore(
            player.score,
        ));
    }
    region.links.send(
        id,
        &SetEntityData {
            entity_id: id.0,
            items: &items,
        },
    );
    let empty = ItemStack::empty();
    let stacks = player.equipment_stacks(&empty);
    let equipment: Vec<_> = crate::entity_sync::EQUIPMENT_SLOTS
        .into_iter()
        .zip(stacks)
        .filter(|(slot, stack)| (*slot as u8) < 6 || !stack.is_empty())
        .collect();
    if let Some(packet) = SetEquipment::new(id.0, &equipment) {
        region.links.send(id, &packet);
    }
    let abilities = player.abilities();
    send_all_player_info(region, id);
    region.links.send(id, &abilities);
    // 重生给玩家自己发全量可同步属性（官方 restoreFrom 后重建属性表）。
    // 放在所有 `player` 只读借用结束之后，好把 `&mut Region` 交出去。
    //
    // Full syncable attributes to the player after respawn. Placed after the
    // last immutable `player` borrow so `&mut Region` is free.
    crate::player_attributes::send_full_to_self(region, id);
    // 下一刻 `player_hurt::tick` 会按 lastSent* 哨兵补 set_health，
    // `experience::sync_dirty` 补 set_experience，和官方 `doTick` 一致。
}

/// 官方 `PlayerList.sendAllPlayerInfo` 的包：`InventoryMenu.sendAllDataToRemote`（46 个槽 +
/// 光标）和手持槽。`resetSentInfo` 让下一刻重发血量，由调用方置哨兵。
///
/// The packets of vanilla `PlayerList.sendAllPlayerInfo`:
/// `InventoryMenu.sendAllDataToRemote` (46 slots plus the cursor) and the held
/// slot. The caller resets the sentinels for `resetSentInfo`.
pub(crate) fn send_all_player_info(region: &mut Region, id: PlayerId) {
    send_inventory_menu(region, id);
    let Some(player) = region.players.get(&id) else {
        return;
    };
    let selected = player.inventory.selected;
    region.links.send(
        id,
        &SetHeldSlot {
            slot: i32::from(selected),
        },
    );
}

/// 官方 `InventoryMenu.sendAllDataToRemote`：整套物品栏（46 个槽）加光标，一个包发完，
/// 并把远程槽记成一致。进服的 `initInventoryMenu`、重生和换维度共用。
///
/// Vanilla `InventoryMenu.sendAllDataToRemote`: all 46 inventory slots plus the cursor in one
/// packet, with the remote slots marked as matching. Shared by `initInventoryMenu` on join,
/// respawning and changing dimension.
pub(crate) fn send_inventory_menu(region: &mut Region, id: PlayerId) {
    let Some(player) = region.players.get_mut(&id) else {
        return;
    };
    let mut inventory = player.inventory.slots.clone();
    if inventory.len() < 46 {
        inventory.resize(46, ItemStack::empty());
    }
    region.links.send(
        id,
        &ContainerSetContent {
            container_id: 0,
            state_id: 0,
            items: &inventory[..46],
            carried: player.inventory_cursor.carried(),
        },
    );
    crate::menu::station::note_inventory_sent(player);
}
