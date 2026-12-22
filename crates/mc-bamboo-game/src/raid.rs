//! 袭击系统的世界交互层：官方 `Raids`、`BadOmenMobEffect`、`RaidOmenMobEffect`
//! 里需要读写世界的那部分。纯数据、波次表和不碰世界的状态判定在
//! `mc_bamboo_blocks::entity::raid`，这里只编排 `Region`。
//!
//! The world-interaction half of raids: the parts of vanilla `Raids`,
//! `BadOmenMobEffect` and `RaidOmenMobEffect` that touch the world. Pure data,
//! wave tables and world-free predicates live in `mc_bamboo_blocks::entity::raid`;
//! this module only drives a `Region`.

#[cfg(feature = "oracle-samples")]
mod replay;
#[cfg(feature = "oracle-samples")]
pub use replay::*;

use mc_bamboo_blocks::{
    World,
    entity::{
        Entities, Entity, KindPublic,
        mob::{
            MobType,
            effects::EffectInstance,
            spawn::{SpawnReason, finalize_spawn},
        },
        raid::{
            DEFAULT_PRE_RAID_TICKS, DIFFICULTY_HARD, DIFFICULTY_NORMAL, DIFFICULTY_PEACEFUL,
            HERO_OF_THE_VILLAGE_DURATION, MAX_CELEBRATION_TICKS, MAX_RAID_OMEN_LEVEL,
            POST_RAID_TICK_LIMIT, RAID_REMOVAL_THRESHOLD_SQR, RAID_TIMEOUT_TICKS, Raid, RaidStatus,
            RaiderType, VALID_RAID_RADIUS_SQR, num_groups,
        },
    },
};
use mc_bamboo_core::{BlockPos, ChunkPos, Vec3, mth};
use mc_bamboo_data::{gamerules::RAIDS, registries::mob_effect, sounds};
use mc_bamboo_protocol::{
    packet::play::{BossAction, BossEvent, GameMode, Sound},
    text::Component,
};
use mc_bamboo_world::poi::{Occupancy, PoiRecord, is_village_type};
use uuid::Uuid;

use crate::{inbound::PlayerId, links::encode_frames, region::Region};

/// `Raid.raidEvent` 的 Boss 栏颜色（官方 RED）和分段样式（NOTCHED_10）。
const RAID_BAR_COLOR: i32 = 2;
const RAID_BAR_OVERLAY: i32 = 2;

/// `Raid.raidEvent` 的名字组件。剩余数后缀照官方 `RAID_NAME_COMPONENT.copy()`
/// 拼上 " - " 和 `event.minecraft.raid.raiders_remaining`。
///
/// The raid boss-bar name: the remaining-raiders suffix follows the official
/// `RAID_NAME_COMPONENT.copy()` + " - " + translation.
fn bar_name(name: mc_bamboo_blocks::entity::raid::RaidBarName, remaining: i32) -> Component {
    use mc_bamboo_blocks::entity::raid::RaidBarName as Name;
    let key = match name {
        Name::Raid => "event.minecraft.raid",
        Name::RaidersRemaining => "event.minecraft.raid",
        Name::Victory => "event.minecraft.raid.victory.full",
        Name::Defeat => "event.minecraft.raid.defeat.full",
    };
    if name != Name::RaidersRemaining {
        return Component::translate(key, []);
    }
    // 保留网络 NBT 的键序和混合列表里的字面字符串。
    // Preserve network NBT key order and the literal in the mixed list.
    use mc_bamboo_nbt::Tag;
    let count = Tag::Compound(vec![
        ("with".into(), Tag::List(vec![Tag::Int(remaining)])),
        (
            "translate".into(),
            Tag::String("event.minecraft.raid.raiders_remaining".into()),
        ),
    ]);
    Component::trusted(Tag::Compound(vec![
        (
            "extra".into(),
            Tag::List(vec![Tag::String(" - ".into()), count]),
        ),
        ("translate".into(), Tag::String(key.into())),
    ]))
}

/// bossbar 的 add 包。
fn add_frame(raid: &Raid) -> Vec<u8> {
    let name = bar_name(raid.boss_name, raid.boss_raiders_remaining);
    encode_frames(&BossEvent {
        id: Uuid::from_bytes(raid.boss_uuid),
        action: BossAction::Add {
            name: &name,
            progress: raid.boss_progress,
            color: RAID_BAR_COLOR,
            overlay: RAID_BAR_OVERLAY,
            flags: 0,
        },
    })
}

/// bossbar 的 remove 包。
fn remove_frame(raid: &Raid) -> Vec<u8> {
    encode_frames(&BossEvent {
        id: Uuid::from_bytes(raid.boss_uuid),
        action: BossAction::Remove,
    })
}

/// `ServerBossEvent.setProgress`：值变了才广播（官方 `fcmpl` 比较）。
fn set_progress(raid: &mut Raid, progress: f32, out: &mut Vec<(PlayerId, Vec<u8>)>) {
    if raid.boss_progress == progress {
        return;
    }
    raid.boss_progress = progress;
    if raid.boss_visible {
        let frame = encode_frames(&BossEvent {
            id: Uuid::from_bytes(raid.boss_uuid),
            action: BossAction::UpdateProgress(progress),
        });
        for uid in &raid.boss_players {
            out.push((PlayerId(*uid), frame.clone()));
        }
    }
}

/// `ServerBossEvent.setName`：名字和剩余数都变了才广播。
fn set_name(
    raid: &mut Raid,
    name: mc_bamboo_blocks::entity::raid::RaidBarName,
    remaining: i32,
    out: &mut Vec<(PlayerId, Vec<u8>)>,
) {
    if raid.boss_name == name && raid.boss_raiders_remaining == remaining {
        return;
    }
    raid.boss_name = name;
    raid.boss_raiders_remaining = remaining;
    if raid.boss_visible {
        let component = bar_name(name, remaining);
        let frame = encode_frames(&BossEvent {
            id: Uuid::from_bytes(raid.boss_uuid),
            action: BossAction::UpdateName(&component),
        });
        for uid in &raid.boss_players {
            out.push((PlayerId(*uid), frame.clone()));
        }
    }
}

/// `ServerBossEvent.setVisible`：变了就给现有观众补 add / remove。
fn set_visible(raid: &mut Raid, visible: bool, out: &mut Vec<(PlayerId, Vec<u8>)>) {
    if raid.boss_visible == visible {
        return;
    }
    raid.boss_visible = visible;
    let frame = if visible {
        add_frame(raid)
    } else {
        remove_frame(raid)
    };
    for uid in &raid.boss_players {
        out.push((PlayerId(*uid), frame.clone()));
    }
}

/// `Raids.getNearbyRaid` 的一层快照：`updatePlayers` 在 `raids.raids` 被可变借用时
/// 也要按「离玩家最近的那场 active 袭击」判定观众，所以事先抽出 active 场的中心。
fn nearest_raid(active: &[(i32, BlockPos)], pos: BlockPos) -> Option<i32> {
    let mut best: Option<(i32, f64)> = None;
    for &(id, center) in active {
        let dx = f64::from(pos.x - center.x);
        let dy = f64::from(pos.y - center.y);
        let dz = f64::from(pos.z - center.z);
        let dist = dx * dx + dy * dy + dz * dz;
        if dist < f64::from(VALID_RAID_RADIUS_SQR) && best.is_none_or(|(_, d)| dist < d) {
            best = Some((id, dist));
        }
    }
    best.map(|(id, _)| id)
}

/// `Raid.updatePlayers`：只让活着、且 `getRaidAt(玩家位置) == 本场` 的玩家看血条。
/// 玩家以实体 uid 记录，发包时映回 `PlayerId`；`Bamboo` 的玩家 uid 就是 `PlayerId`。
///
/// `Raid.updatePlayers`: only living players whose `getRaidAt(pos)` is this
/// raid see the bar. Player uids and `PlayerId`s are the same value in Bamboo.
fn update_players(
    region: &Region,
    active: &[(i32, BlockPos)],
    raid_id: i32,
    raid: &mut Raid,
    out: &mut Vec<(PlayerId, Vec<u8>)>,
) {
    let mut valid = Vec::new();
    for (&id, player) in &region.players {
        if player.dead {
            continue;
        }
        let pos = BlockPos::containing(player.position());
        if nearest_raid(active, pos) == Some(raid_id) {
            valid.push(id);
        }
    }
    // 离开血条的人：发 remove（可见时）。
    let mut staying = Vec::new();
    for uid in std::mem::take(&mut raid.boss_players) {
        let id = PlayerId(uid);
        if valid.contains(&id) {
            staying.push(uid);
        } else if raid.boss_visible {
            out.push((id, remove_frame(raid)));
        }
    }
    // 新加入的人：发 add（可见时）。
    let add = raid.boss_visible.then(|| add_frame(raid));
    for id in valid {
        let uid = id.0;
        if !staying.contains(&uid) {
            staying.push(uid);
            if let Some(frame) = &add {
                out.push((id, frame.clone()));
            }
        }
    }
    staying.sort_unstable();
    raid.boss_players = staying;
}

/// `Raid.stop` 的 `removeAllPlayers`：给所有观众发 remove 再清空。
fn stop_bar(raid: &mut Raid, out: &mut Vec<(PlayerId, Vec<u8>)>) {
    if raid.boss_visible {
        let frame = remove_frame(raid);
        for uid in &raid.boss_players {
            out.push((PlayerId(*uid), frame.clone()));
        }
    }
    raid.boss_players.clear();
    raid.active = false;
    raid.status = RaidStatus::Stopped;
}

/// 每波刷出时的号角：`ClientboundSoundPacket(RAID_HORN, NEUTRAL, 64, 1, seed)`。
fn raid_horn(pos: BlockPos, listener: Vec3, watching: bool, seed: i64) -> Option<Sound> {
    let dx = f64::from(pos.x) + 0.5 - listener.x;
    let dz = f64::from(pos.z) + 0.5 - listener.z;
    let distance = (dx * dx + dz * dz).sqrt();
    if distance > 64.0 && !watching {
        return None;
    }
    // 同一水平位置时，官方把两个 NaN 坐标编码为 0。
    // At zero horizontal distance both NaN coordinates encode as zero.
    let scale = 13.0 / distance;
    Some(Sound {
        sound: i32::from(sounds::sound_event("minecraft:event.raid.horn")),
        inline: None,
        source: sounds::NEUTRAL,
        x: listener.x + scale * dx,
        y: listener.y,
        z: listener.z + scale * dz,
        volume: 64.0,
        pitch: 1.0,
        seed,
    })
}

/// `BadOmenMobEffect.applyEffectTick`：玩家带不祥之兆时每刻调用。进村、非和平、
/// 非旁观、且附近袭击没到不祥等级上限时，转成 600 刻的袭击之兆并记下村庄坐标，
/// 返回是否因新增效果而中断本刻的迭代。
///
/// Vanilla `BadOmenMobEffect.applyEffectTick`: called every tick while BAD_OMEN
/// is active. On village entry (non-peaceful, non-spectator, and no nearby raid
/// at the max omen level) convert to a 600-tick RAID_OMEN, record the village
/// position and report whether insertion interrupted the current iteration.
pub(crate) fn bad_omen_check(region: &mut Region, id: PlayerId, amplifier: i32) -> bool {
    let Some((spectator, pos)) = region.players.get(&id).map(|player| {
        (
            player.game_mode == GameMode::Spectator,
            BlockPos::containing(player.position()),
        )
    }) else {
        return false;
    };
    if spectator || region.global.difficulty as i32 == DIFFICULTY_PEACEFUL {
        return false;
    }
    // `ServerLevel.isVillage(pos)` = `sectionsToVillage <= 1`。
    if !region.poi.is_close_to_village(pos, 1) {
        return false;
    }
    // `ServerLevel.getRaidAt(pos)`；已有且满级的袭击不再吸收不祥之兆。
    if let Some(raid_id) = region
        .raids
        .nearby_raid(pos, f64::from(VALID_RAID_RADIUS_SQR))
        && let Some(raid) = region.raids.raids.get(&raid_id)
        && raid.raid_omen_level >= MAX_RAID_OMEN_LEVEL
    {
        return false;
    }
    let inserted = !region.players[&id].effects.has(mob_effect::RAID_OMEN);
    let converted = EffectInstance::with_amplifier(mob_effect::RAID_OMEN, 600, amplifier);
    crate::player_effects::give(region, id, converted);
    // 首次插入使 tickEffects 的迭代器失效，remove 抛出的异常被捕获。
    // 下一刻更新已有条目才会成功移除不祥之兆。
    // The first insertion invalidates the iterator. tickEffects catches the failed
    // remove, which succeeds on the next tick when the entry already exists.
    if !inserted {
        crate::player_effects::clear(region, id, Some(mob_effect::BAD_OMEN));
    }
    if let Some(player) = region.players.get_mut(&id) {
        player.raid_omen_position = Some(pos);
    }
    inserted
}

/// `RaidOmenMobEffect.applyEffectTick`：袭击之兆倒计时最后一刻调用。用记下的
/// 村庄坐标建 / 扩展袭击，然后清掉坐标。`amplifier` 是 RAID_OMEN 的等级。
///
/// Vanilla `RaidOmenMobEffect.applyEffectTick`: called on the final tick. Start
/// or extend a raid at the recorded village position, then clear it. `amplifier`
/// is the RAID_OMEN amplifier.
pub(crate) fn raid_omen_expire(region: &mut Region, id: PlayerId, amplifier: i32) {
    let Some(pos) = region
        .players
        .get(&id)
        .filter(|player| player.game_mode != GameMode::Spectator)
        .and_then(|player| player.raid_omen_position)
    else {
        return;
    };
    create_or_extend_raid(region, id, pos, amplifier);
    if let Some(player) = region.players.get_mut(&id) {
        player.raid_omen_position = None;
    }
}

/// `Raids.createOrExtendRaid(player, pos)`：按 `#minecraft:village` 且已占用的
/// POI 求平均中心（没有就用 `pos`），在该中心的 `VALID_RAID_RADIUS_SQR` 内找现有
/// 袭击，否则用全局 `next_id` 新建一场；把玩家的袭击之兆等级吸收进去。返回袭击 id。
///
/// Vanilla `Raids.createOrExtendRaid`: average the occupied `#village` POIs into
/// a center (falling back to `pos`), find a raid near it or create one with the
/// global `next_id`, then absorb the player's raid omen level. Returns the id.
pub(crate) fn create_or_extend_raid(
    region: &mut Region,
    id: PlayerId,
    pos: BlockPos,
    raid_omen_amplifier: i32,
) -> Option<i32> {
    let spectator = region.players.get(&id)?.game_mode == GameMode::Spectator;
    if spectator || !region.global.rules.bool(RAIDS) {
        return None;
    }
    // `EnvironmentAttributes.CAN_START_RAID`：官方只在主世界允许；Bamboo 目前
    // 只建模主世界，恒真。
    let difficulty = region.global.difficulty as i32;
    let records = region
        .poi
        .get_in_range(is_village_type, pos, 64, Occupancy::IsOccupied);
    let center = village_center(&records, pos);
    let raid_id = match region
        .raids
        .nearby_raid(center, f64::from(VALID_RAID_RADIUS_SQR))
    {
        Some(existing) => existing,
        None => {
            let new_id = region.raids.unique_id();
            region
                .raids
                .raids
                .insert(new_id, Raid::new(center, difficulty));
            new_id
        }
    };
    let raid = region.raids.raids.get_mut(&raid_id)?;
    // 官方：`!started || raidOmenLevel < max` 时 `absorbRaidOmen(player)`。
    if !raid.started || raid.raid_omen_level < MAX_RAID_OMEN_LEVEL {
        raid.absorb_raid_omen(Some(raid_omen_amplifier));
        // `absorbRaidOmen`：第一波还没刷出来时 `awardStat(Stats.RAID_TRIGGER)`。
        // `absorbRaidOmen`: `awardStat(Stats.RAID_TRIGGER)` while the first wave has not
        // spawned yet.
        if !raid.has_first_wave_spawned() {
            crate::item_use_stats::award_custom(
                region,
                id,
                mc_bamboo_data::registries::custom_stat::RAID_TRIGGER,
                1,
            );
            // 同一处 `CriteriaTriggers.RAID_OMEN.trigger(player)`，触发器名是
            // `voluntary_exile`。核心进度不用它，只有数据包碰得到。
            // `CriteriaTriggers.RAID_OMEN.trigger(player)` at the same spot, registered as
            // `voluntary_exile`. No core advancement uses it, only packs.
            crate::advancement_triggers::record(
                region,
                id,
                "minecraft:voluntary_exile",
                serde_json::json!({}),
            );
        }
    }
    Some(raid_id)
}

/// `createOrExtendRaid` 里 POI 位置的平均：`BlockPos.containing(sum / count)`，
/// 没有 POI 时用玩家位置。
fn village_center(records: &[PoiRecord], fallback: BlockPos) -> BlockPos {
    if records.is_empty() {
        return fallback;
    }
    let (mut sx, mut sy, mut sz) = (0.0_f64, 0.0_f64, 0.0_f64);
    for record in records {
        sx += f64::from(record.pos.x);
        sy += f64::from(record.pos.y);
        sz += f64::from(record.pos.z);
    }
    let count = records.len() as f64;
    BlockPos::containing(Vec3::new(sx / count, sy / count, sz / count))
}

/// 一波要生成的袭击者。阶段 A 算出，阶段 B 在世界里落地。
struct SpawnPlan {
    raid_id: i32,
    wave: i32,
    pos: BlockPos,
    /// `Raid.getEnchantOdds()`：`joinRaid` 里给卫道士 / 掠夺者套附魔的门槛。
    enchant_odds: f32,
    /// 第一期刷掠夺者、卫道士、劫掠兽、女巫；唤魔者留到第二期。
    members: Vec<MobType>,
    /// 劫掠兽的骑手：`(劫掠兽在 members 里的下标, 骑手类型)`。第 5 波掠夺者。
    /// 骑手在 `spawn_group` 里紧跟劫掠兽生成并骑上去。
    riders: Vec<(usize, MobType)>,
}

/// 官方 `Raids.tick(ServerLevel)` 的一刻：门控、逐场推进、移除 stopped、
/// 每 200 刻标脏（Bamboo 存盘是全量写，这里只保留 tick 计数）。
///
/// Vanilla `Raids.tick`: gate on the raids rule, tick every raid, drop stopped
/// ones. The work is staged: advance state on `&Region`, spawn entities in a
/// short `World` borrow, then put the roster back, send boss-bar / horn packets
/// and apply player effects.
pub(crate) fn tick(region: &mut Region) {
    let rules_on = region.global.rules.bool(RAIDS);
    let difficulty = region.global.difficulty as i32;
    let mut raids = std::mem::take(&mut region.raids);
    raids.tick += 1;
    let mut plans = Vec::new();
    let mut rewards: Vec<([u8; 16], i32)> = Vec::new();
    let mut frames: Vec<(PlayerId, Vec<u8>)> = Vec::new();
    let mut horns: Vec<(i32, BlockPos, i64)> = Vec::new();
    let active: Vec<(i32, BlockPos)> = raids
        .raids
        .iter()
        .filter(|(_, raid)| raid.active)
        .map(|(&id, raid)| (id, raid.center))
        .collect();
    for (&raid_id, raid) in raids.raids.iter_mut() {
        if !rules_on {
            stop_bar(raid, &mut frames);
            continue;
        }
        if raid.is_stopped() {
            continue;
        }
        step_one(
            region,
            &active,
            raid_id,
            raid,
            difficulty,
            &mut plans,
            &mut rewards,
            &mut frames,
            &mut horns,
        );
    }

    let effects = if plans.is_empty() {
        Vec::new()
    } else {
        let data = region
            .global
            .data
            .enchantment_providers()
            .map(|_| std::sync::Arc::clone(&region.global.data));
        let providers = data.as_ref().and_then(|data| data.enchantment_providers());
        let (mut level, ticks) = region.block_level();
        let mut world = World::new(&mut level, ticks);
        let mut spawned = Vec::new();
        for plan in &plans {
            let (members, leader) = spawn_group(&mut world, plan, providers);
            spawned.push((plan.raid_id, plan.wave, members, leader));
        }
        let fx = world.into_effects();
        for (raid_id, wave, members, leader) in spawned {
            let health: f32 = members.iter().map(|(_, hp)| *hp).sum();
            if let Some(raid) = raids.raids.get_mut(&raid_id) {
                // `setLeader(wave, raider)` 在 `joinRaid` 之前：队长先进 `groupToLeaderMap`。
                // `setLeader(wave, raider)` runs before `joinRaid`.
                if let Some(leader) = leader {
                    raid.leaders.insert(wave, leader);
                }
                for (uid, hp) in members {
                    raid.add_wave_mob(wave, uid, hp, true);
                }
                // 官方 spawnGroup 里实体已经进世界，updateBossbar 读到的是满血之和。
                // The mobs are already in the world at official spawnGroup's
                // updateBossbar, so the living health is the sum of full health.
                let progress = raid.bossbar_progress(health);
                set_progress(raid, progress, &mut frames);
            }
        }
        fx
    };
    raids.raids.retain(|_, raid| !raid.is_stopped());
    region.raids = raids;
    crate::interaction::send_effects(region, None, &effects);
    for (raid_id, pos, seed) in horns {
        let raid = region.raids.raids.get(&raid_id);
        for (&id, player) in &region.players {
            if !region.links.is_open(id) {
                continue;
            }
            let watching = raid.is_some_and(|r| r.boss_players.binary_search(&id.0).is_ok());
            if let Some(sound) = raid_horn(pos, player.position(), watching, seed) {
                region.links.send(id, &sound);
            }
        }
    }
    for (id, frame) in frames {
        if region.links.is_open(id) {
            region.links.send_frames(id, &frame);
        }
    }
    for (uuid, amplifier) in rewards {
        give_hero_of_the_village(region, uuid, amplifier);
    }
}

/// `Raid.tick` 的一刻，推进自身状态、血条和要刷的波次。
#[allow(clippy::too_many_arguments, reason = "忠实照官方 Raid.tick 的多项状态")]
fn step_one(
    view: &Region,
    active: &[(i32, BlockPos)],
    raid_id: i32,
    raid: &mut Raid,
    difficulty: i32,
    plans: &mut Vec<SpawnPlan>,
    rewards: &mut Vec<([u8; 16], i32)>,
    frames: &mut Vec<(PlayerId, Vec<u8>)>,
    horns: &mut Vec<(i32, BlockPos, i64)>,
) {
    if raid.status == RaidStatus::Ongoing {
        let was_active = raid.active;
        let center_chunk = ChunkPos::new(raid.center.x >> 4, raid.center.z >> 4);
        raid.active = view.chunks.is_loaded(center_chunk);
        if difficulty == DIFFICULTY_PEACEFUL {
            stop_bar(raid, frames);
            return;
        }
        if was_active != raid.active {
            set_visible(raid, raid.active, frames);
        }
        if !raid.active {
            return;
        }
        if !view.poi.is_close_to_village(raid.center, 1)
            && let Some(new_center) = nearby_village_center(view, raid.center)
        {
            raid.center = new_center;
        }
        if !view.poi.is_close_to_village(raid.center, 1) {
            if raid.groups_spawned > 0 {
                raid.status = RaidStatus::Loss;
            } else {
                stop_bar(raid, frames);
            }
        }
        raid.ticks_active += 1;
        if raid.ticks_active >= RAID_TIMEOUT_TICKS {
            stop_bar(raid, frames);
            return;
        }
        let alive = raid.total_raiders();
        if alive == 0 && raid.has_more_waves() {
            if raid.cooldown_ticks > 0 {
                // 官方：波次位置缺失且 cooldown%5==0，或已有位置但不再实体 tick
                // （`isPositionEntityTicking`），都重新找一次位置。
                // Vanilla re-finds the spot when it is missing and cooldown%5==0, or when
                // the stored one is no longer entity-ticking (`isPositionEntityTicking`).
                let refind = match raid.wave_spawn_pos {
                    None => raid.cooldown_ticks % 5 == 0,
                    Some(pos) => !position_entity_ticking(view, pos),
                };
                if refind {
                    raid.wave_spawn_pos = find_random_spawn_pos(view, raid);
                }
                if raid.cooldown_ticks == DEFAULT_PRE_RAID_TICKS || raid.cooldown_ticks % 20 == 0 {
                    update_players(view, active, raid_id, raid, frames);
                }
                raid.cooldown_ticks -= 1;
                set_progress(raid, raid.cooldown_progress(), frames);
            } else if raid.groups_spawned > 0 {
                raid.cooldown_ticks = DEFAULT_PRE_RAID_TICKS;
                set_name(
                    raid,
                    mc_bamboo_blocks::entity::raid::RaidBarName::Raid,
                    0,
                    frames,
                );
                return;
            }
        }
        if raid.ticks_active % 20 == 0 {
            update_players(view, active, raid_id, raid, frames);
            update_raiders(view, raid, frames);
            use mc_bamboo_blocks::entity::raid::RaidBarName as Name;
            let (name, remaining) = if (1..=2).contains(&alive) {
                (Name::RaidersRemaining, alive)
            } else {
                (Name::Raid, 0)
            };
            set_name(raid, name, remaining, frames);
        }
        // `getTotalRaidersAlive()` 在官方循环里每轮重算；这里用刷出的成员数
        // 模拟名册增长，让一次 tick 只刷一波。
        let mut alive_now = alive;
        let mut failed = 0;
        let mut first_sound = false;
        while raid.should_spawn_group(alive_now) {
            let pos = raid
                .wave_spawn_pos
                .or_else(|| find_random_spawn_pos(view, raid));
            if let Some(pos) = pos {
                raid.started = true;
                let (members, riders) = spawn_group_plan(raid, difficulty, pos, alive_now);
                alive_now = (members.len() + riders.len()) as i32;
                plans.push(SpawnPlan {
                    raid_id,
                    wave: raid.groups_spawned,
                    pos,
                    enchant_odds: raid.enchant_odds(),
                    members,
                    riders,
                });
                if !first_sound {
                    // playSound 从袭击随机源取 nextLong，会影响下一波的位置和人数。
                    // The horn draws nextLong from the raid RNG before the next wave.
                    let high = i64::from(raid.next_bits(32)) << 32;
                    let seed = high.wrapping_add(i64::from(raid.next_bits(32)));
                    horns.push((raid_id, pos, seed));
                    first_sound = true;
                }
            } else {
                failed += 1;
                if failed > 5 {
                    stop_bar(raid, frames);
                    break;
                }
            }
        }
        if raid.started && !raid.has_more_waves() && alive == 0 {
            if raid.post_raid_ticks < POST_RAID_TICK_LIMIT {
                raid.post_raid_ticks += 1;
            } else {
                raid.status = RaidStatus::Victory;
                let amplifier = raid.raid_omen_level - 1;
                for hero in &raid.heroes_of_the_village {
                    rewards.push((*hero, amplifier));
                }
            }
        }
    } else if raid.is_over() {
        raid.celebration_ticks += 1;
        if raid.celebration_ticks >= MAX_CELEBRATION_TICKS {
            stop_bar(raid, frames);
            return;
        }
        if raid.celebration_ticks % 20 == 0 {
            update_players(view, active, raid_id, raid, frames);
            set_visible(raid, true, frames);
            if raid.is_victory() {
                set_progress(raid, 0.0, frames);
                set_name(
                    raid,
                    mc_bamboo_blocks::entity::raid::RaidBarName::Victory,
                    0,
                    frames,
                );
            } else {
                set_name(
                    raid,
                    mc_bamboo_blocks::entity::raid::RaidBarName::Defeat,
                    0,
                    frames,
                );
            }
        }
    }
}

/// `spawnGroup` 的纯部分：算这一波刷哪些类型（第一期只有掠夺者 / 女巫），
/// 更新波次数、清空 `waveSpawnPos`，并给第 5 波的劫掠兽配上掠夺者骑手。
/// 实体在阶段 B 生成。
fn spawn_group_plan(
    raid: &mut Raid,
    difficulty: i32,
    pos: BlockPos,
    alive: i32,
) -> (Vec<MobType>, Vec<(usize, MobType)>) {
    let wave = raid.groups_spawned + 1;
    raid.total_health = 0.0;
    let bonus = raid.should_spawn_bonus_group(alive);
    let mut members = Vec::new();
    let mut riders = Vec::new();
    // 官方 `RaiderType.VALUES` 有五个类型，spawnGroup 每个都要走一次
    // `getPotentialBonusSpawns`（后面几期未建模的类型不刷实体，但仍取其随机
    // 数，否则随机源状态会和官方错开）。
    //
    // Official `RaiderType.VALUES` has five entries; `spawnGroup` calls
    // `getPotentialBonusSpawns` for each, so even types not modelled yet draw
    // from the same random source.
    // 官方 `spawnGroup` 里数劫掠兽的计数器：困难第 7 波起第一只唤魔者骑手，其余卫道士。
    // The ravager counter in vanilla `spawnGroup`: on hard wave 7 the first ravager
    // gets an evoker rider, the rest vindicators.
    let mut ravagers = 0;
    for kind in RaiderType::VALUES {
        let def = raid.default_num_spawns(kind, wave, bonus);
        let extra =
            Raid::potential_bonus_spawns(kind, wave, difficulty, bonus, &mut |b| raid.next_int(b));
        let mob = match kind {
            RaiderType::Pillager => Some(MobType::Pillager),
            RaiderType::Vindicator => Some(MobType::Vindicator),
            RaiderType::Ravager => Some(MobType::Ravager),
            RaiderType::Witch => Some(MobType::Witch),
            RaiderType::Evoker => Some(MobType::Evoker),
        };
        if let Some(mob) = mob {
            for _ in 0..(def + extra) {
                // 官方 `spawnGroup`：第 5 波（普通波次表最后一波）每只劫掠兽带一只
                // 掠夺者骑手；困难第 7 波起第一只劫掠兽带唤魔者，其余带卫道士。
                //
                // Official `spawnGroup`: on wave 5 (the normal wave count) every
                // ravager gets a pillager rider; from hard wave 7 the first ravager
                // gets an evoker, the rest vindicators.
                if mob == MobType::Ravager && wave == num_groups(DIFFICULTY_NORMAL) {
                    riders.push((members.len(), MobType::Pillager));
                } else if mob == MobType::Ravager && wave >= num_groups(DIFFICULTY_HARD) {
                    let rider = if ravagers == 0 {
                        MobType::Evoker
                    } else {
                        MobType::Vindicator
                    };
                    riders.push((members.len(), rider));
                }
                if mob == MobType::Ravager {
                    ravagers += 1;
                }
                members.push(mob);
            }
        }
    }
    raid.wave_spawn_pos = None;
    raid.groups_spawned += 1;
    let _ = pos;
    (members, riders)
}

/// 阶段 B：在世界里生成一波的实体，返回 (uid, 血量) 供回填名册，以及这一波的队长。
/// 第 5 波的劫掠兽在生成后紧接着生成一只掠夺者骑手并 `startRiding`。
///
/// 官方 `spawnGroup` 用 `EntitySpawnReason.EVENT` 生成（`finalizeSpawn` 不抽 6% 的队长）；
/// 这一波第一只 `canBeLeader` 的袭击者（劫掠兽和女巫不行）先 `setPatrolLeader(true)`，再
/// `setLeader(wave, raider)` 戴上灾厄旗帜（掉率 2.0）。骑手不参与选队长。
///
/// Phase B: spawn one wave and return (uid, health) for the roster plus the wave leader.
/// Vanilla `spawnGroup` spawns with `EntitySpawnReason.EVENT` (no 6% leader roll in
/// `finalizeSpawn`); the wave's first raider that `canBeLeader` (not ravagers or witches)
/// gets `setPatrolLeader(true)` and then `setLeader(wave, raider)`, which puts on the ominous
/// banner with drop chance 2.0. Riders never lead.
fn spawn_group(
    world: &mut World,
    plan: &SpawnPlan,
    providers: Option<&dyn mc_bamboo_blocks::enchantment::EnchantmentProviders>,
) -> (Vec<(i32, f32)>, Option<i32>) {
    let mut out = Vec::new();
    let mut leader = None;
    for (index, &mob) in plan.members.iter().enumerate() {
        let at = Vec3::new(
            f64::from(plan.pos.x) + 0.5,
            f64::from(plan.pos.y) + 1.0,
            f64::from(plan.pos.z) + 0.5,
        );
        let buffs = providers.map(|providers| {
            let difficulty = mc_bamboo_blocks::entity::ctx::BlockView::effective_difficulty(
                world,
                BlockPos::containing(at),
            );
            (providers, ((difficulty - 2.0) / 2.0).clamp(0.0, 1.0))
        });
        let mut entity = world.prepare_entity(Entity::by_mob_type(mob, at));
        let leads = leader.is_none() && !matches!(mob, MobType::Ravager | MobType::Witch);
        if leads {
            entity.with_mob(|_, mob| {
                mob.raider.patrol_leader = true;
                mob.equipment.set(
                    mc_bamboo_protocol::packet::play::EquipmentSlot::Head,
                    mc_bamboo_blocks::entity::mob::raider::ominous_banner(),
                );
                mob.equipment
                    .set_drop_chance(mc_bamboo_protocol::packet::play::EquipmentSlot::Head, 2.0);
            });
        }
        finalize_spawn(world, mob, &mut entity, SpawnReason::Event);
        let health = entity.kind.mob().map_or(0.0, |m| m.health);
        let uid = world.add_prepared_entity_with_reason(
            entity,
            mc_bamboo_blocks::entity::hooks::SpawnReason::Natural,
        );
        if uid < 0 {
            continue;
        }
        if leads {
            leader = Some(uid);
        }
        join_mob(
            world,
            uid,
            plan.raid_id,
            plan.wave,
            plan.enchant_odds,
            buffs,
        );
        out.push((uid, health));
        for &(vehicle_index, rider) in &plan.riders {
            if vehicle_index != index {
                continue;
            }
            // 官方 `spawnGroup`：骑手 `joinRaid` 后 `snapTo(pos, 0.0F, 0.0F)` 再
            // `startRiding(ravager, false, false)`。`snapTo(BlockPos, ...)` 落在
            // 方块底心 `(x+0.5, y, z+0.5)`。
            let rider_pos = Vec3::new(
                f64::from(plan.pos.x) + 0.5,
                f64::from(plan.pos.y),
                f64::from(plan.pos.z) + 0.5,
            );
            let mut rider_entity = world.prepare_entity(Entity::by_mob_type(rider, rider_pos));
            finalize_spawn(world, rider, &mut rider_entity, SpawnReason::Event);
            let rider_health = rider_entity.kind.mob().map_or(0.0, |m| m.health);
            let rider_uid = world.add_prepared_entity_with_reason(
                rider_entity,
                mc_bamboo_blocks::entity::hooks::SpawnReason::Natural,
            );
            if rider_uid < 0 {
                continue;
            }
            join_mob(
                world,
                rider_uid,
                plan.raid_id,
                plan.wave,
                plan.enchant_odds,
                buffs,
            );
            world.with_entity_mut(rider_uid, &mut |rider_entity| {
                rider_entity.position = rider_pos;
                rider_entity.old_position = rider_pos;
                rider_entity.y_rot = 0.0;
                rider_entity.with_mob(|_, mob| {
                    mob.x_rot = 0.0;
                    mob.y_rot_o = 0.0;
                    mob.x_rot_o = 0.0;
                });
            });
            world.start_riding(rider_uid, uid);
            out.push((rider_uid, rider_health));
        }
    }
    (out, leader)
}

/// `Raid.joinRaid` 里写回实体的那部分：登记 `RaidId`、波次、能加入袭击、清零离队
/// 计时，并按波次套袭击附魔（卫道士锋利、掠夺者快速装填）。
///
/// The entity-side half of `Raid.joinRaid`: record the `RaidId` and wave, allow
/// joining, reset the outside-raid timer and apply the wave enchantment.
fn join_mob(
    world: &mut World,
    uid: i32,
    raid_id: i32,
    wave: i32,
    enchant_odds: f32,
    providers: Option<(
        &dyn mc_bamboo_blocks::enchantment::EnchantmentProviders,
        f32,
    )>,
) {
    world.with_entity_mut(uid, &mut |entity| {
        entity.with_mob(|me, mob| {
            mob.raider.raid_id = Some(raid_id);
            mob.raider.wave = wave;
            mob.raider.can_join_raid = true;
            mob.raider.ticks_outside_raid = 0;
            mc_bamboo_blocks::entity::mob::raider::apply_raid_buffs_in(
                me,
                mob,
                enchant_odds,
                wave,
                providers,
            );
        });
    });
}

/// `updateRaiders`：每 20 刻清掉已移除 / 离中心太远的袭击者（其余离队条件
/// 依赖 Raider 上的 `noActionTime` / `ticksOutsideRaid`，后续补）。
fn update_raiders(view: &Region, raid: &mut Raid, frames: &mut Vec<(PlayerId, Vec<u8>)>) {
    let center = raid.center;
    let mut changed = false;
    for (&wave, members) in &mut raid.raiders {
        members.retain(|uid| {
            let unloaded = raid.unloaded_raiders.remove(uid);
            let health = if let Some(public) = view.entities.public_at(*uid) {
                let pos = public.block_position();
                let dx = f64::from(pos.x) - f64::from(center.x);
                let dy = f64::from(pos.y) - f64::from(center.y);
                let dz = f64::from(pos.z) - f64::from(center.z);
                if !public.removed && dx * dx + dy * dy + dz * dz < RAID_REMOVAL_THRESHOLD_SQR {
                    return true;
                }
                match &public.kind {
                    KindPublic::Mob(mob) => mob.health,
                    _ => 0.0,
                }
            } else {
                unloaded.map_or(0.0, |(_, health)| health)
            };
            if raid.leaders.get(&wave) == Some(uid) {
                raid.leaders.remove(&wave);
            }
            raid.total_health -= health;
            changed = true;
            false
        });
    }
    if changed {
        set_progress(raid, roster_progress(raid, &view.entities), frames);
    }
}

/// `moveRaidCenterToNearbyVillageSection` 的简化：取半径 32 内已占用的村庄
/// POI 平均中心。
fn nearby_village_center(view: &Region, center: BlockPos) -> Option<BlockPos> {
    let records = view
        .poi
        .get_in_range(is_village_type, center, 32, Occupancy::IsOccupied);
    (!records.is_empty()).then(|| village_center(&records, center))
}

/// `findRandomSpawnPos(level, 8)`：照官方的螺旋候选 + WORLD_SURFACE 高度图，
/// 半径 / 村庄 / 区块加载 / 高度差各道门槛。
fn find_random_spawn_pos(view: &Region, raid: &mut Raid) -> Option<BlockPos> {
    let i = raid.cooldown_ticks / 20;
    let f = 0.22 * (i as f32) - 0.24;
    let angle = raid.next_float() * std::f32::consts::TAU;
    for j in 0..8 {
        let a = angle + std::f32::consts::PI * (j as f32) / 8.0;
        let cos = f64::from(mth::cos(f64::from(a)));
        let sin = f64::from(mth::sin(f64::from(a)));
        let x = raid.center.x
            + (cos * 32.0 * f64::from(f)).floor() as i32
            + raid.next_int(3) * (f.floor() as i32);
        let z = raid.center.z
            + (sin * 32.0 * f64::from(f)).floor() as i32
            + raid.next_int(3) * (f.floor() as i32);
        let y = view
            .chunks
            .world_surface_y(BlockPos::new(x, raid.center.y, z))
            .unwrap_or(raid.center.y);
        if (y - raid.center.y).abs() > 96 {
            continue;
        }
        let pos = BlockPos::new(x, y, z);
        if view.poi.is_close_to_village(pos, 1) && i > 7 {
            continue;
        }
        let (cx0, cx1) = ((x - 10) >> 4, (x + 10) >> 4);
        let (cz0, cz1) = ((z - 10) >> 4, (z + 10) >> 4);
        let mut loaded = true;
        for cx in cx0..=cx1 {
            for cz in cz0..=cz1 {
                if !view.chunks.is_loaded(ChunkPos::new(cx, cz)) {
                    loaded = false;
                }
            }
        }
        if !loaded || !position_entity_ticking(view, pos) {
            continue;
        }
        // 劫掠兽的 `ON_GROUND` 落点，或者雪层上的空气。
        // The ravager's `ON_GROUND` spot, or air on snow layers.
        let state =
            |pos: BlockPos| mc_bamboo_blocks::BlockState(view.chunks.block(pos).unwrap_or(0));
        let within_border = view.global.world_border.is_within_bounds_pos(pos);
        if !mc_bamboo_blocks::entity::mob::natural::raid_spawn_position_ok(
            within_border,
            state(pos.below()),
            state(pos),
            state(pos.above()),
        ) {
            continue;
        }
        return Some(pos);
    }
    None
}

/// `ServerLevel.isPositionEntityTicking`：实体分区能 tick（区块到了 `ENTITY_TICKING`），
/// 且在模拟距离里（`inEntityTickingRange`）。
///
/// `ServerLevel.isPositionEntityTicking`: the entity section can tick (the chunk reached
/// `ENTITY_TICKING`) and it is within the simulation distance (`inEntityTickingRange`).
fn position_entity_ticking(view: &Region, pos: BlockPos) -> bool {
    let chunk = ChunkPos::new(pos.x >> 4, pos.z >> 4);
    view.chunks.is_loaded(chunk)
        && view.tick_levels.has_entity_ticking_status(chunk)
        && view.tick_levels.chunk_ticks_entities(chunk)
}

/// 胜利分支：给英雄（按 UUID 找在线玩家）加 HERO_OF_THE_VILLAGE。
fn give_hero_of_the_village(region: &mut Region, uuid: [u8; 16], amplifier: i32) {
    // 官方跳过旁观者：不给效果、不记统计、不触发进度。
    // Vanilla skips spectators: no effect, no stat, no advancement trigger.
    let Some(id) = region
        .players
        .iter()
        .find(|(_, player)| {
            *player.uuid.as_bytes() == uuid
                && player.game_mode != mc_bamboo_protocol::packet::play::GameMode::Spectator
        })
        .map(|(id, _)| *id)
    else {
        return;
    };
    // 官方 `MobEffectInstance(HERO, 48000, amplifier, false, false, true)`。
    let mut effect = EffectInstance::with_flags(
        mob_effect::HERO_OF_THE_VILLAGE,
        HERO_OF_THE_VILLAGE_DURATION,
        amplifier,
        false,
        false,
    );
    effect.show_icon = true;
    crate::player_effects::give(region, id, effect);
    // 官方给玩家英雄加完效果后 `awardStat(Stats.RAID_WIN)`。
    // Official awards `Stats.RAID_WIN` to a player hero after the effect.
    crate::item_use_stats::award_custom(
        region,
        id,
        mc_bamboo_data::registries::custom_stat::RAID_WIN,
        1,
    );
    // 然后 `CriteriaTriggers.RAID_WIN.trigger(player)`（`hero_of_the_village`）。
    // Then `CriteriaTriggers.RAID_WIN.trigger(player)` (`hero_of_the_village`).
    crate::advancement_triggers::record(
        region,
        id,
        "minecraft:hero_of_the_village",
        serde_json::json!({}),
    );
}

/// `Raid.setLeader(wave, raider)` 的镜像：捡起灾厄旗帜的袭击者成为这一波的队长。
///
/// Mirror of `Raid.setLeader(wave, raider)`: the raider that picked up the
/// ominous banner becomes this wave's leader.
pub(crate) fn set_leader(region: &mut Region, id: i32, wave: i32, leader: i32) {
    if let Some(raid) = region.raids.raids.get_mut(&id) {
        raid.leaders.insert(wave, leader);
        raid.add_wave_mob(wave, leader, 0.0, false);
    }
}

/// 官方名册保留卸载的对象到清点时，区块交还时只记下还要用的两项。
/// Retain the two fields still needed from a removed raider until the next sweep.
pub(crate) fn remember_unloaded_raider(
    raids: &mut mc_bamboo_blocks::entity::raid::Raids,
    row: &mc_bamboo_blocks::entity::EntityRow,
) {
    if let mc_bamboo_blocks::entity::KindState::Mob(mob) = &row.state.kind
        && let Some(id) = mob.raider.raid_id
        && let Some(raid) = raids.raids.get_mut(&id)
        && raid
            .raiders
            .get(&mob.raider.wave)
            .is_some_and(|members| members.contains(&row.public.uid))
        && let KindPublic::Mob(public) = &row.public.kind
    {
        raid.unloaded_raiders
            .insert(row.public.uid, (row.public.uuid, public.health));
    }
}

fn roster_progress(raid: &Raid, entities: &Entities) -> f32 {
    let mut living = 0.0;
    for &uid in raid.raiders.values().flatten() {
        if let Some(public) = entities.public_at(uid)
            && let KindPublic::Mob(mob) = &public.kind
        {
            living += mob.health;
        } else if let Some((_, health)) = raid.unloaded_raiders.get(&uid) {
            living += health;
        }
    }
    raid.bossbar_progress(living)
}

fn publish_progress(raid: &mut Raid, entities: &Entities, links: &mut crate::links::Links) {
    let mut frames = Vec::new();
    set_progress(raid, roster_progress(raid, entities), &mut frames);
    for (id, frame) in frames {
        if links.is_open(id) {
            links.send_frames(id, &frame);
        }
    }
}

/// `Raider.readAdditionalSaveData` 里袭击那一段：读盘的袭击者按存档里的 `RaidId`
/// 找到袭击，`addWaveMob(level, wave, this, false)` 登记回名册（不动总血量），
/// 它是巡逻队长的话再 `setLeader`。袭击不在这张表里（已经结束）就什么都不做。
///
/// The raid part of `Raider.readAdditionalSaveData`: a raider read from disk
/// finds its raid by the saved `RaidId`, is entered in the roster again with
/// `addWaveMob(level, wave, this, false)` (total health untouched) and, as a
/// patrol leader, becomes the wave's leader. A raid no longer in the table (it
/// is over) leaves nothing to do.
pub(crate) fn rejoin_loaded_raider(
    region: &mut Region,
    raider: mc_bamboo_blocks::entity::LoadedRaider,
) {
    let Some(raid) = region.raids.raids.get_mut(&raider.raid_id) else {
        return;
    };
    if let Some(public) = region.entities.public_at(raider.uid)
        && let Some(members) = raid.raiders.get(&raider.wave)
        && let Some(&old) = members.iter().find(|uid| {
            raid.unloaded_raiders
                .get(uid)
                .is_some_and(|(uuid, _)| *uuid == public.uuid)
        })
    {
        raid.remove_raider(raider.wave, old, 0.0, false);
    }
    raid.add_wave_mob(raider.wave, raider.uid, 0.0, false);
    publish_progress(raid, &region.entities, &mut region.links);
    if raider.patrol_leader {
        raid.leaders.insert(raider.wave, raider.uid);
    }
}

/// `Raider.die` 按当前袭击归属记英雄。波次生成点可能已在村庄查找半径之外。
///
/// Credit the raider's own raid. A wave can spawn outside the village lookup radius.
pub(crate) fn raider_died(region: &mut Region, uid: i32, killer: Option<[u8; 16]>) {
    let Some((raid, wave)) = region.raids.raids.values_mut().find_map(|raid| {
        let wave = raid
            .raiders
            .iter()
            .find_map(|(&wave, members)| members.contains(&uid).then_some(wave))?;
        Some((raid, wave))
    }) else {
        return;
    };
    if let Some(uuid) = killer {
        raid.add_hero_of_the_village(uuid);
    }
    // 官方 `Raider.die` 走 `removeFromRaid(level, raider, false)`：不扣
    // `totalHealth`，血条分子随剩下的幸存者血量下降。
    //
    // Official `Raider.die` calls `removeFromRaid(level, raider, false)`:
    // `totalHealth` stays, and the bar's numerator falls with the survivors.
    raid.remove_raider(wave, uid, 0.0, false);
    if raid.leaders.get(&wave) == Some(&uid) {
        raid.leaders.remove(&wave);
    }
    publish_progress(raid, &region.entities, &mut region.links);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Outgoing, PlayerSink, player::Player, region::Region, world_state::Difficulty};
    use mc_bamboo_blocks::entity::mob::effects::EffectInstance;
    use mc_bamboo_core::Vec3;
    use mc_bamboo_protocol::packet::play::{ClientInformation, GameMode};
    use std::sync::{Arc, Mutex};
    use uuid::Uuid;

    #[derive(Clone, Default)]
    struct Recorder(Arc<Mutex<Vec<u8>>>);

    impl PlayerSink for Recorder {
        fn send(&mut self, frames: Outgoing) -> bool {
            self.0.lock().unwrap().extend(frames.to_raw_bytes());
            true
        }

        fn close(&mut self) {}
    }

    impl Recorder {
        fn bytes(&self) -> Vec<u8> {
            self.0.lock().unwrap().clone()
        }

        /// 把攒下的帧拆成 (包 id, body)。
        fn frames(&self) -> Vec<(i32, Vec<u8>)> {
            use mc_bamboo_protocol::{
                codec::Reader,
                frame::{MAX_FRAME_LEN, find_frame},
            };
            let bytes = self.bytes();
            let mut rest = bytes.as_slice();
            let mut out = Vec::new();
            while !rest.is_empty() {
                let bounds = find_frame(rest, MAX_FRAME_LEN)
                    .expect("合法的帧")
                    .expect("完整的帧");
                let end = bounds.header_len + bounds.payload_len;
                let mut reader = Reader::new(&rest[bounds.header_len..end]);
                let id = reader.varint().unwrap();
                out.push((id, reader.rest().to_vec()));
                rest = &rest[end..];
            }
            out
        }
    }

    fn region_with_player() -> (Region, PlayerId, Recorder) {
        let mut region = Region::new(2, 20, false);
        let id = PlayerId(1);
        let recorder = Recorder::default();
        region.links.add(id, Box::new(recorder.clone()));
        let player = Player::new(
            id,
            Uuid::nil(),
            "Test".to_owned(),
            GameMode::Survival,
            ClientInformation::default(),
            Vec3::new(0.5, 64.0, 0.5),
        );
        region.insert_player(player);
        region.global.difficulty = Difficulty::Normal;
        (region, id, recorder)
    }

    /// 在玩家脚下的段放一个被占用的「钟」POI，让 `isVillage` 成立。
    fn make_village(region: &mut Region) -> BlockPos {
        let pos = BlockPos::new(0, 64, 0);
        let meeting = mc_bamboo_data::poi::poi_type_id("meeting").unwrap();
        region.poi.add(pos, meeting);
        let taken = region.poi.take(|_| true, |_, _| true, pos, 8);
        assert_eq!(taken, Some(pos));
        pos
    }

    fn give_bad_omen(region: &mut Region, id: PlayerId, amplifier: i32) {
        region
            .players
            .get_mut(&id)
            .unwrap()
            .effects
            .add(EffectInstance::with_amplifier(
                mob_effect::BAD_OMEN,
                120000,
                amplifier,
            ));
    }

    /// 进村把不祥之兆转成袭击之兆，沿用等级、记下坐标、移除不祥之兆。
    #[test]
    fn bad_omen_converts_to_raid_omen_in_a_village() {
        let (mut region, id, _) = region_with_player();
        make_village(&mut region);
        give_bad_omen(&mut region, id, 2);
        assert!(bad_omen_check(&mut region, id, 2));
        assert_eq!(
            region.players[&id]
                .effects
                .get(mob_effect::BAD_OMEN)
                .unwrap()
                .duration,
            120000
        );
        assert!(!bad_omen_check(&mut region, id, 2));
        let player = &region.players[&id];
        assert!(player.effects.has(mob_effect::RAID_OMEN));
        assert!(!player.effects.has(mob_effect::BAD_OMEN));
        let raid_omen = player.effects.get(mob_effect::RAID_OMEN).unwrap();
        assert_eq!(raid_omen.duration, 600);
        assert_eq!(raid_omen.amplifier, 2);
        assert_eq!(player.raid_omen_position, Some(BlockPos::new(0, 64, 0)));
        // 改坏确认：转换后不该还留着 BAD_OMEN。
        assert_ne!(player.effects.amplifier(mob_effect::BAD_OMEN), Some(2));
    }

    /// 不在村庄 / 和平 / 旁观都不转换。
    #[test]
    fn bad_omen_stays_when_gates_fail() {
        // 无村庄 POI。
        let (mut region, id, _) = region_with_player();
        give_bad_omen(&mut region, id, 0);
        bad_omen_check(&mut region, id, 0);
        assert!(region.players[&id].effects.has(mob_effect::BAD_OMEN));
        assert!(!region.players[&id].effects.has(mob_effect::RAID_OMEN));

        // 和平难度。
        let (mut region, id, _) = region_with_player();
        make_village(&mut region);
        region.global.difficulty = Difficulty::Peaceful;
        give_bad_omen(&mut region, id, 0);
        bad_omen_check(&mut region, id, 0);
        assert!(region.players[&id].effects.has(mob_effect::BAD_OMEN));

        // 旁观者。
        let (mut region, id, _) = region_with_player();
        make_village(&mut region);
        region.players.get_mut(&id).unwrap().game_mode = GameMode::Spectator;
        give_bad_omen(&mut region, id, 0);
        bad_omen_check(&mut region, id, 0);
        assert!(region.players[&id].effects.has(mob_effect::BAD_OMEN));
    }

    /// 附近已有满级不祥等级的袭击时不转换。
    #[test]
    fn bad_omen_stops_at_a_maxed_raid() {
        let (mut region, id, _) = region_with_player();
        make_village(&mut region);
        let raid_id = region.raids.unique_id();
        let mut raid = Raid::new(BlockPos::new(0, 64, 0), 2);
        raid.raid_omen_level = MAX_RAID_OMEN_LEVEL;
        region.raids.raids.insert(raid_id, raid);
        give_bad_omen(&mut region, id, 0);
        bad_omen_check(&mut region, id, 0);
        assert!(region.players[&id].effects.has(mob_effect::BAD_OMEN));
        assert!(!region.players[&id].effects.has(mob_effect::RAID_OMEN));
    }

    /// createOrExtendRaid 新建一场、吸收等级，再调用复用同一场并夹到上限。
    #[test]
    fn create_or_extend_raid_makes_then_reuses() {
        let (mut region, id, _) = region_with_player();
        let poi = make_village(&mut region);
        let first = create_or_extend_raid(&mut region, id, poi, 2).unwrap();
        assert_eq!(region.raids.raids.len(), 1);
        let raid = &region.raids.raids[&first];
        assert_eq!(raid.center, poi);
        assert_eq!(raid.raid_omen_level, 3); // amplifier 2 + 1
        assert_eq!(raid.group_count, 5); // 普通难度 numGroups
        assert_eq!(region.raids.next_id.get(), 2);

        // 同中心复用，不新建。
        let second = create_or_extend_raid(&mut region, id, poi, 4).unwrap();
        assert_eq!(first, second);
        assert_eq!(region.raids.raids.len(), 1);
        assert_eq!(
            region.raids.raids[&first].raid_omen_level,
            MAX_RAID_OMEN_LEVEL
        );
        assert_eq!(region.raids.next_id.get(), 2);
    }

    /// 没有村庄 POI 时用玩家位置当中心。
    #[test]
    fn create_or_extend_raid_falls_back_to_player_position() {
        let (mut region, id, _) = region_with_player();
        let pos = BlockPos::new(7, 64, -3);
        let raid_id = create_or_extend_raid(&mut region, id, pos, 0).unwrap();
        assert_eq!(region.raids.raids[&raid_id].center, pos);
        assert_eq!(region.raids.raids[&raid_id].raid_omen_level, 1);
    }

    /// 冷却倒数到 0 后刷出第一波，实体进名册、类型只含掠夺者 / 女巫。
    #[test]
    fn raid_tick_spawns_first_wave_after_cooldown() {
        let (mut region, _id, _) = region_with_player();
        make_village(&mut region);
        let raid_id = region.raids.unique_id();
        let mut raid = Raid::new(BlockPos::new(0, 64, 0), 2);
        // 预设刷怪点，绕开 findRandomSpawnPos 的随机取数。
        raid.wave_spawn_pos = Some(BlockPos::new(0, 64, 0));
        region.raids.raids.insert(raid_id, raid);
        for _ in 0..(DEFAULT_PRE_RAID_TICKS + 2) {
            tick(&mut region);
        }
        let raid = &region.raids.raids[&raid_id];
        assert!(raid.started, "首波已刷");
        assert_eq!(raid.groups_spawned, 1);
        assert!(raid.total_raiders() > 0, "名册里有袭击者");
        // 刷出来的实体类型只有掠夺者 / 女巫（第一期）。
        for uid in raid.raiders.values().flatten() {
            let mob = region.entities.public_at(*uid).unwrap();
            assert!(matches!(
                mob.kind,
                mc_bamboo_blocks::entity::KindPublic::Mob(_)
            ));
        }
    }

    /// 官方 `spawnGroup`：这一波第一只能当队长的袭击者 `setPatrolLeader(true)` 再
    /// `setLeader(wave, raider)`，戴灾厄旗帜（掉率 2.0）、进 `groupToLeaderMap`；其余的
    /// 用 `EVENT` 原因生成，不抽 6% 的队长，所以每波正好一个队长。
    ///
    /// Vanilla `spawnGroup`: the wave's first raider able to lead gets
    /// `setPatrolLeader(true)` and `setLeader(wave, raider)` (ominous banner, drop chance 2.0,
    /// `groupToLeaderMap`); the rest spawn with `EVENT` and roll no 6% leader, so each wave has
    /// exactly one leader.
    #[test]
    fn each_wave_crowns_its_first_raider_with_the_ominous_banner() {
        use mc_bamboo_protocol::packet::play::EquipmentSlot;
        let (mut region, _id, _) = region_with_player();
        make_village(&mut region);
        let raid_id = region.raids.unique_id();
        let mut raid = Raid::new(BlockPos::new(0, 64, 0), 2);
        raid.wave_spawn_pos = Some(BlockPos::new(0, 64, 0));
        region.raids.raids.insert(raid_id, raid);
        for _ in 0..(DEFAULT_PRE_RAID_TICKS + 2) {
            tick(&mut region);
        }
        let raid = &region.raids.raids[&raid_id];
        assert_eq!(raid.groups_spawned, 1);
        let leader = *raid.leaders.get(&1).expect("第一波有队长");
        let first = *raid.raiders[&1].iter().min().expect("第一波有人");
        assert_eq!(leader, first, "队长是这一波第一只");
        let mut leaders = 0;
        for &uid in &raid.raiders[&1] {
            let entity = region.entities.get(uid).expect("袭击者");
            let mob = entity.kind.mob().expect("生物");
            if mob.raider.patrol_leader {
                leaders += 1;
                assert!(mc_bamboo_blocks::entity::mob::raider::is_captain(mob));
                assert_eq!(mob.equipment.drop_chance(EquipmentSlot::Head), 2.0);
            } else {
                assert!(mob.equipment.get(EquipmentSlot::Head).is_empty());
            }
        }
        assert_eq!(leaders, 1, "每波正好一个队长");
    }

    /// 一个就要刷第一波的袭击，旁边一层紫水晶母岩，随机刻速度调高。返回刷波之前还要
    /// 跑几次 `raid::tick`。
    ///
    /// A raid about to spawn its first wave beside a layer of budding amethyst, with a high
    /// random tick speed. Returns how many `raid::tick` calls come before the wave.
    fn raid_beside_budding_amethyst() -> (Region, i32) {
        let (mut region, _id, _) = region_with_player();
        region.random = mc_bamboo_blocks::LevelRandom::new(1);
        make_village(&mut region);
        region.global.block_rules.random_tick_speed = 4096;
        let budding = mc_bamboo_blocks::BlockState(mc_bamboo_data::blocks::BUDDING_AMETHYST).0;
        for x in 0..16 {
            for z in 0..16 {
                region.chunks.set_block(BlockPos::new(x, 80, z), budding);
            }
        }
        let raid_id = region.raids.unique_id();
        let mut raid = Raid::new(BlockPos::new(0, 64, 0), 2);
        raid.wave_spawn_pos = Some(BlockPos::new(0, 64, 0));
        region.raids.raids.insert(raid_id, raid);
        let mut probe = region_with_player().0;
        probe.random = mc_bamboo_blocks::LevelRandom::new(1);
        make_village(&mut probe);
        let mut raid = Raid::new(BlockPos::new(0, 64, 0), 2);
        raid.wave_spawn_pos = Some(BlockPos::new(0, 64, 0));
        let probe_id = probe.raids.unique_id();
        probe.raids.raids.insert(probe_id, raid);
        let mut before = 0;
        while probe.raids.raids[&probe_id].groups_spawned == 0 {
            tick(&mut probe);
            before += 1;
            assert!(before < 10_000, "袭击一直不刷波");
        }
        (region, before - 1)
    }

    /// 紫水晶母岩那一层上下两格的方块，看随机刻取到了哪些随机数。
    ///
    /// The cells around the budding layer, showing which random values the random ticks drew.
    fn amethyst_layer(region: &Region) -> Vec<Option<u32>> {
        (79..=81)
            .flat_map(|y| (0..16).flat_map(move |x| (0..16).map(move |z| BlockPos::new(x, y, z))))
            .map(|pos| region.chunks.block(pos))
            .collect()
    }

    /// 官方 `ServerLevel.tick`：`raids.tick` 在 `chunkSource.tick`（随机刻）之前。刷波的
    /// `finalizeSpawn` 和随机刻都从世界随机源取数，先后换了，随机刻取到的数就变了。
    ///
    /// Vanilla `ServerLevel.tick` runs `raids.tick` before `chunkSource.tick` (the random
    /// ticks). The wave's `finalizeSpawn` and the random ticks both draw from the level random,
    /// so swapping them changes what the random ticks get.
    /// `chunkSource.tick` 的几段，按官方先后。
    ///
    /// The parts of `chunkSource.tick`, in vanilla order.
    fn chunk_source(region: &mut Region) {
        let spawning = crate::natural_spawn::tick(region);
        crate::interaction::run_random_ticks(region, spawning);
        crate::phantom_spawn::tick(region);
        crate::patrol_spawn::tick(region);
        crate::village_spawn::tick(region);
        let mut effects = Vec::new();
        let mut port = crate::global_port::GlobalPort::Queued(&mut effects);
        crate::wandering_trader_spawn::tick(region, &mut port);
    }

    #[test]
    fn raids_tick_before_the_random_ticks() {
        let step = |raid_first: bool| {
            let (mut region, before) = raid_beside_budding_amethyst();
            for _ in 0..before {
                tick(&mut region);
            }
            assert_eq!(
                region.raids.raids.values().next().unwrap().groups_spawned,
                0
            );
            if raid_first {
                tick(&mut region);
                chunk_source(&mut region);
            } else {
                chunk_source(&mut region);
                tick(&mut region);
            }
            assert_eq!(
                region.raids.raids.values().next().unwrap().groups_spawned,
                1
            );
            amethyst_layer(&region)
        };
        let vanilla = step(true);
        assert_eq!(vanilla, step(true), "同样的先后要得到同样的结果");
        assert_ne!(vanilla, step(false), "两种先后要分得出来");

        let (mut region, before) = raid_beside_budding_amethyst();
        for _ in 0..before {
            tick(&mut region);
        }
        let mut effects = Vec::new();
        let mut port = crate::global_port::GlobalPort::Queued(&mut effects);
        crate::world::run_raids_and_chunk_source(&mut region, &mut port);
        assert_eq!(amethyst_layer(&region), vanilla);
    }

    /// 第 5 波（普通波次表最后一波）每只劫掠兽带一只掠夺者骑手。
    #[test]
    fn wave_5_ravagers_get_pillager_riders() {
        let mut raid = Raid::new(BlockPos::new(0, 64, 0), DIFFICULTY_NORMAL);
        // groupsSpawned = 4 → 这一波是第 5 波。
        raid.groups_spawned = 4;
        let (members, riders) =
            spawn_group_plan(&mut raid, DIFFICULTY_NORMAL, BlockPos::new(0, 64, 0), 0);
        let ravagers: Vec<usize> = members
            .iter()
            .enumerate()
            .filter(|(_, mob)| **mob == MobType::Ravager)
            .map(|(index, _)| index)
            .collect();
        assert!(!ravagers.is_empty(), "第 5 波有劫掠兽");
        assert_eq!(riders.len(), ravagers.len(), "每只劫掠兽一个骑手");
        for (vehicle, rider) in riders {
            assert_eq!(members[vehicle], MobType::Ravager);
            assert_eq!(rider, MobType::Pillager);
        }
    }

    /// 困难第 7 波（`wave >= numGroups(HARD)`）第一只劫掠兽带唤魔者，其余带卫道士。
    #[test]
    fn hard_wave_7_ravagers_get_evoker_then_vindicator_riders() {
        let mut raid = Raid::new(BlockPos::new(0, 64, 0), DIFFICULTY_HARD);
        // groupsSpawned = 6 → 这一波是第 7 波。
        raid.groups_spawned = 6;
        let (members, riders) =
            spawn_group_plan(&mut raid, DIFFICULTY_HARD, BlockPos::new(0, 64, 0), 0);
        let ravagers: Vec<usize> = members
            .iter()
            .enumerate()
            .filter(|(_, mob)| **mob == MobType::Ravager)
            .map(|(index, _)| index)
            .collect();
        assert!(!ravagers.is_empty(), "困难第 7 波有劫掠兽");
        assert_eq!(riders.len(), ravagers.len(), "每只劫掠兽一个骑手");
        // 官方 `Raid.spawnGroup`：第一只唤魔者，其余卫道士。
        for (position, (vehicle, rider)) in riders.iter().enumerate() {
            assert_eq!(members[*vehicle], MobType::Ravager);
            let expected = if position == 0 {
                MobType::Evoker
            } else {
                MobType::Vindicator
            };
            assert_eq!(*rider, expected, "第 {position} 只劫掠兽的骑手");
        }
    }

    /// 唤魔者真的出现在波次表里（普通第 5、6 波）。
    #[test]
    fn evokers_spawn_from_the_wave_table() {
        let mut raid = Raid::new(BlockPos::new(0, 64, 0), DIFFICULTY_NORMAL);
        // groupsSpawned = 4 → 这一波是第 5 波（唤魔者 1 只）。
        raid.groups_spawned = 4;
        let (members, _) =
            spawn_group_plan(&mut raid, DIFFICULTY_NORMAL, BlockPos::new(0, 64, 0), 0);
        assert!(
            members.contains(&MobType::Evoker),
            "第 5 波按官方波次表刷出一只唤魔者"
        );
    }

    /// 所有波次刷完、名册清空后转胜利，并给英雄加 HERO_OF_THE_VILLAGE。
    #[test]
    fn raid_tick_wins_and_rewards_heroes() {
        let (mut region, id, _) = region_with_player();
        make_village(&mut region);
        let uuid_bytes = *region.players[&id].uuid.as_bytes();
        let raid_id = region.raids.unique_id();
        let mut raid = Raid::new(BlockPos::new(0, 64, 0), 2);
        raid.started = true;
        raid.groups_spawned = raid.group_count;
        raid.raid_omen_level = 1; // 不触发奖励波，hasMoreWaves 为假
        raid.add_hero_of_the_village(uuid_bytes);
        region.raids.raids.insert(raid_id, raid);
        for _ in 0..(POST_RAID_TICK_LIMIT + 2) {
            tick(&mut region);
        }
        assert_eq!(
            region.raids.raids.get(&raid_id).map(|r| r.status),
            Some(RaidStatus::Victory)
        );
        assert!(
            region.players[&id]
                .effects
                .has(mob_effect::HERO_OF_THE_VILLAGE)
        );
        assert_eq!(
            region.players[&id]
                .item_use_stats
                .custom(mc_bamboo_data::registries::custom_stat::RAID_WIN),
            1
        );
    }

    /// 胜利时给英雄的 `RAID_WIN` 触发「村庄英雄」，增量包里带着它；旁观者英雄什么都拿不到。
    ///
    /// The victory's `RAID_WIN` awards hero_of_the_village and the delta carries it; a
    /// spectating hero gets nothing.
    #[test]
    fn winning_a_raid_awards_hero_of_the_village() {
        let id_name = "minecraft:adventure/hero_of_the_village";
        for spectator in [false, true] {
            let (mut region, id, recorder) = region_with_player();
            make_village(&mut region);
            let tree = mc_bamboo_advancements::AdvancementTree::global();
            let player = region.players.get_mut(&id).unwrap();
            player.advancements.rebuild_listeners(tree);
            if spectator {
                player.game_mode = GameMode::Spectator;
            }
            let uuid_bytes = *player.uuid.as_bytes();
            crate::advancements::tick(&mut region);
            let raid_id = region.raids.unique_id();
            let mut raid = Raid::new(BlockPos::new(0, 64, 0), 2);
            raid.started = true;
            raid.groups_spawned = raid.group_count;
            raid.raid_omen_level = 1;
            raid.add_hero_of_the_village(uuid_bytes);
            region.raids.raids.insert(raid_id, raid);
            for _ in 0..(POST_RAID_TICK_LIMIT + 2) {
                tick(&mut region);
            }
            region.links.flush();
            let before = recorder.frames().len();
            crate::advancements::tick(&mut region);
            region.links.flush();
            let index = tree.index(id_name).unwrap();
            let done = region.players[&id]
                .advancements
                .progress
                .get(&index)
                .is_some_and(|progress| progress.is_done());
            let sent = recorder.frames()[before..].iter().any(|(packet, body)| {
                *packet == mc_bamboo_data::packets::play::clientbound::UPDATE_ADVANCEMENTS
                    && body
                        .windows(id_name.len())
                        .any(|window| window == id_name.as_bytes())
            });
            assert_eq!(done && sent, !spectator, "spectator {spectator}");
            assert_eq!(
                region.players[&id]
                    .effects
                    .has(mob_effect::HERO_OF_THE_VILLAGE),
                !spectator
            );
        }
    }

    /// 首波之前：冷却第 300 刻给附近玩家发 boss_event add（RED / NOTCHED_10 /
    /// 进度 0），之后每刻发 update_progress；进度按 `(300 - cooldown)/300` 走。
    #[test]
    fn raid_bossbar_adds_and_tracks_cooldown_progress() {
        let (mut region, id, recorder) = region_with_player();
        make_village(&mut region);
        let raid_id = region.raids.unique_id();
        let mut raid = Raid::new(BlockPos::new(0, 64, 0), 2);
        raid.wave_spawn_pos = Some(BlockPos::new(0, 64, 0));
        region.raids.raids.insert(raid_id, raid);
        tick(&mut region);
        region.links.flush();
        let boss = mc_bamboo_data::packets::play::clientbound::BOSS_EVENT;
        let frames: Vec<_> = recorder
            .frames()
            .into_iter()
            .filter(|(packet, _)| *packet == boss)
            .collect();
        assert_eq!(frames.len(), 2, "add + 一次 update_progress");
        let add = &frames[0].1;
        // UUID(16) + 动作 0 + 名字组件 + 进度 float + 颜色 / 分段 / flags。
        assert_eq!(add[16], 0, "ADD 动作");
        let name_end = add.len() - 4 - 1 - 1 - 1;
        assert_eq!(add[name_end..name_end + 4], 0.0_f32.to_be_bytes());
        assert_eq!(add[name_end + 4], 2, "RED");
        assert_eq!(add[name_end + 5], 2, "NOTCHED_10");
        assert_eq!(frames[1].1[16], 2, "UPDATE_PROGRESS");
        assert_eq!(
            frames[1].1[17..21],
            (1.0_f32 / 300.0).to_be_bytes(),
            "冷却递减 1 刻"
        );
        // 观众集合里记着玩家。
        assert_eq!(region.raids.raids[&raid_id].boss_players, vec![id.0]);
    }

    #[test]
    fn horn_projects_from_each_listener_and_includes_distant_bar_viewers() {
        let pos = BlockPos::new(104, -61, 4);
        let boundary = Vec3::new(168.5, 190.25, 4.5);
        let horn = raid_horn(pos, boundary, false, 123).unwrap();
        assert_eq!(
            (horn.x, horn.y, horn.z, horn.seed),
            (155.5, 190.25, 4.5, 123)
        );
        let far = Vec3::new(168.625, -60.0, 4.5);
        assert!(raid_horn(pos, far, false, 123).is_none());
        assert_eq!(raid_horn(pos, far, true, 123).unwrap().x, 155.625);
    }

    /// 首波刷出时：号角音效 + 血条进度变满；progress 用刷出的总血量算。
    #[test]
    fn first_wave_plays_horn_and_fills_the_bossbar() {
        let (mut region, _id, recorder) = region_with_player();
        make_village(&mut region);
        let raid_id = region.raids.unique_id();
        let mut raid = Raid::new(BlockPos::new(0, 64, 0), 2);
        raid.wave_spawn_pos = Some(BlockPos::new(0, 64, 0));
        region.raids.raids.insert(raid_id, raid);
        for tick in 0..=DEFAULT_PRE_RAID_TICKS {
            crate::raid::tick(&mut region);
            if tick == DEFAULT_PRE_RAID_TICKS - 1 {
                // 首波之前的进度已到 1。
                assert_eq!(region.raids.raids[&raid_id].boss_progress, 1.0);
            }
        }
        region.links.flush();
        let sound = mc_bamboo_data::packets::play::clientbound::SOUND;
        let frames = recorder.frames();
        let horn = frames.iter().find(|(packet, _)| *packet == sound);
        assert!(horn.is_some(), "首波有一份号角音效包");
        assert_eq!(region.raids.raids[&raid_id].boss_progress, 1.0);
    }

    /// 袭击者死亡：记英雄、从名册移除、扣回血量、清队长登记。
    #[test]
    fn raider_death_credits_hero_and_leaves_the_roster() {
        let (mut region, id, _) = region_with_player();
        make_village(&mut region);
        let uuid = *region.players[&id].uuid.as_bytes();
        let raid_id = region.raids.unique_id();
        let mut raid = Raid::new(BlockPos::new(0, 64, 0), 2);
        raid.started = true;
        raid.add_wave_mob(1, 42, 24.0, true);
        raid.leaders.insert(1, 42);
        region.raids.raids.insert(raid_id, raid);
        raider_died(&mut region, 43, Some(uuid));
        assert!(
            region.raids.raids[&raid_id]
                .heroes_of_the_village
                .is_empty()
        );
        raider_died(&mut region, 42, Some(uuid));
        let raid = &region.raids.raids[&raid_id];
        assert_eq!(raid.heroes_of_the_village, vec![uuid]);
        assert!(raid.raiders.values().all(|members| members.is_empty()));
        assert!(raid.leaders.is_empty());
        assert_eq!(
            raid.total_health, 24.0,
            "官方 removeFromRaid(..., false) 不扣总血量"
        );
    }

    /// `Raid.tick` 冷却期里存着的波次位置不再 `isPositionEntityTicking`（区块不在实体 tick
    /// 档位）就重新找；还在实体 tick 的位置不动。模板区块是空气，重找的结果是「没找到」。
    ///
    /// During the cooldown of `Raid.tick` a stored wave spot that is no longer
    /// `isPositionEntityTicking` (its chunk is out of the entity-ticking tier) is searched
    /// again; one still entity-ticking stays. The template chunks are air, so the new search
    /// finds nothing.
    #[test]
    fn a_wave_spot_that_stops_entity_ticking_is_searched_again() {
        use mc_bamboo_world::director::Desired;
        let template = mc_bamboo_world::column::ChunkColumn::from_template();
        for (spot, kept) in [
            (BlockPos::new(8, 64, 8), true),
            (BlockPos::new(8 + 16 * 8, 64, 8), false),
        ] {
            let (mut region, _id, _) = region_with_player();
            let mut store = mc_bamboo_world::store::ChunkStore::loaded();
            let mut delivered = Vec::new();
            for x in -6..=12 {
                for z in -6..=6 {
                    let pos = ChunkPos::new(x, z);
                    store.load(pos, Box::new(template.clone()));
                    let level = if x <= 3 { 31 } else { 33 };
                    delivered.push((pos, Desired::new(level, level)));
                }
            }
            region.chunks = store;
            region.tick_levels = crate::tick_levels::TickLevels::new(true);
            region.tick_levels.deliver(delivered);
            assert_eq!(position_entity_ticking(&region, spot), kept, "{spot:?}");
            make_village(&mut region);
            let raid_id = region.raids.unique_id();
            let mut raid = Raid::new(BlockPos::new(0, 64, 0), 2);
            raid.wave_spawn_pos = Some(spot);
            region.raids.raids.insert(raid_id, raid);
            tick(&mut region);
            let raid = &region.raids.raids[&raid_id];
            assert!(
                raid.cooldown_ticks < DEFAULT_PRE_RAID_TICKS,
                "在冷却里走了一刻"
            );
            assert_eq!(raid.wave_spawn_pos == Some(spot), kept, "{spot:?}");
        }
    }

    /// 袭击之兆到期建袭击并清掉坐标。
    #[test]
    fn raid_omen_expire_starts_the_raid_and_clears_position() {
        let (mut region, id, _) = region_with_player();
        make_village(&mut region);
        region.players.get_mut(&id).unwrap().raid_omen_position = Some(BlockPos::new(0, 64, 0));
        raid_omen_expire(&mut region, id, 1);
        assert_eq!(region.raids.raids.len(), 1);
        assert_eq!(
            region.raids.raids.values().next().unwrap().raid_omen_level,
            2
        );
        assert_eq!(region.players[&id].raid_omen_position, None);
        // 第一波之前吸收不祥之兆记一次 `raid_trigger`。
        // Absorbing the omen before the first wave awards one `raid_trigger`.
        assert_eq!(
            region.players[&id]
                .item_use_stats
                .custom(mc_bamboo_data::registries::custom_stat::RAID_TRIGGER),
            1
        );
        assert!(
            region
                .pending_triggers
                .iter()
                .any(|event| event.trigger == "minecraft:voluntary_exile")
        );
    }
}
