//! 脏属性同步改成先借用比较以后，和老写法（[`super::reference`]）逐字节对照，外加一个
//! 手工微基准（`#[ignore]`）。只在 `cfg(test)` 下编译。
//!
//! ```text
//! cargo test -p mc-bamboo-game --release --lib attribute_sync_steady_state -- --ignored --nocapture
//! ```
//!
//! The dirty attribute sync with the borrowed comparison against the old snapshot
//! version ([`super::reference`]), byte for byte, plus a manual micro benchmark
//! (`#[ignore]`). `cfg(test)` only.

use std::{
    sync::{Arc, Mutex},
    time::Instant,
};

use mc_bamboo_blocks::entity::mob::{
    attributes::{Modifier, Operation},
    effects::EffectInstance,
};
use mc_bamboo_core::Vec3;
use mc_bamboo_data::{
    items,
    registries::{attribute, mob_effect},
};
use mc_bamboo_protocol::{
    item::ItemStack,
    packet::play::{ClientInformation, ENTITY_FLAG_SPRINTING, EquipmentSlot, GameMode},
};
use uuid::Uuid;

use crate::{Outgoing, PlayerSink, inbound::PlayerId, player::Player, region::Region};

#[derive(Clone, Default)]
struct Sink(Arc<Mutex<Vec<u8>>>);

impl PlayerSink for Sink {
    fn send(&mut self, frames: Outgoing) -> bool {
        self.0.lock().unwrap().extend(frames.to_raw_bytes());
        true
    }

    fn close(&mut self) {}
}

/// `count` 名玩家，每人被 `viewers` 名别的玩家看着（环形挑邻居，`viewers` 不小于
/// `count - 1` 时人人互见）。`creative` 时全员创造模式（带两条触及距离修饰符）。
///
/// `count` players, each watched by `viewers` others (neighbours on a ring; everyone
/// sees everyone once `viewers` reaches `count - 1`). With `creative` everyone is in
/// creative mode, which carries the two reach modifiers.
fn scene(count: usize, viewers: usize, creative: bool) -> (Region, Vec<(PlayerId, Sink)>) {
    let mut region = Region::new(2, 200, false);
    let mut sinks = Vec::with_capacity(count);
    let mode = if creative {
        GameMode::Creative
    } else {
        GameMode::Survival
    };
    for index in 0..count {
        let id = PlayerId(index as i32 + 1);
        let sink = Sink::default();
        region.links.add(id, Box::new(sink.clone()));
        let player = Player::new(
            id,
            Uuid::from_u128(index as u128 + 1),
            format!("A{index}"),
            mode,
            ClientInformation::default(),
            Vec3::new(index as f64 * 0.5, -60.0, 0.5),
        );
        region.insert_player(player);
        sinks.push((id, sink));
    }
    let viewers = viewers.min(count.saturating_sub(1));
    for index in 0..count {
        let id = PlayerId(index as i32 + 1);
        let seen_by: Vec<PlayerId> = (1..=viewers)
            .map(|step| PlayerId(((index + step) % count) as i32 + 1))
            .collect();
        let player = region.players.get_mut(&id).expect("刚放进去");
        player.sync.seen_by_mut().extend(seen_by);
    }
    (region, sinks)
}

/// 每名玩家这一步收到的全部字节。
/// Every byte each player received in this step.
fn received(region: &mut Region, sinks: &[(PlayerId, Sink)]) -> Vec<(PlayerId, Vec<u8>)> {
    region.links.flush();
    sinks
        .iter()
        .map(|(id, sink)| (*id, std::mem::take(&mut *sink.0.lock().unwrap())))
        .collect()
}

/// 一项已发属性，浮点换成位：(`id`, `base`, 修饰符 (`id`, `amount`, 运算), 脏代数)。
/// One sent attribute with floats as bits: (`id`, `base`, modifiers (`id`, `amount`,
/// operation), dirty generation).
type StateBits = (i32, u64, Vec<(String, u64, i32)>, u64);

/// 每名玩家留下的已发快照，浮点按位记（`-0.0` 和 `0.0` 分得开）。
/// Each player's kept snapshot, floats by their bits (`-0.0` differs from `0.0`).
fn kept(region: &Region) -> Vec<(PlayerId, Vec<StateBits>)> {
    region
        .players
        .values()
        .map(|player| {
            let states = player
                .sync
                .sent_attributes
                .iter()
                .map(|(id, base, modifiers, version)| {
                    let modifiers = modifiers
                        .iter()
                        .map(|(name, amount, operation)| {
                            (name.clone(), amount.to_bits(), *operation)
                        })
                        .collect();
                    (*id, base.to_bits(), modifiers, *version)
                })
                .collect();
            (player.id, states)
        })
        .collect()
}

fn permanent(id: &str, amount: f64) -> Modifier {
    Modifier {
        id: id.to_owned(),
        amount,
        operation: Operation::AddValue,
        permanent: true,
    }
}

fn player(region: &mut Region, id: i32) -> &mut Player {
    region
        .players
        .get_mut(&PlayerId(id))
        .expect("场景里有这名玩家")
}

/// 第 `step` 步对世界做的改动；两份世界做同样的改动。返回这一步是否应当有包发出。
/// The change step `step` makes; both worlds get the same one. Returns whether the
/// step should send anything.
fn apply(region: &mut Region, step: usize) -> bool {
    match step {
        // 首次同步：已发快照为空，发全量（只有偏离缺省的项，所以先改一名玩家的 base）。
        // The first sync: the snapshot is empty, so it is a full one (non-default
        // entries only, hence one player's base changes first).
        0 => {
            player(region, 10)
                .attributes
                .set_base(attribute::MAX_HEALTH, 24.0);
            true
        }
        1 | 5 | 10 | 18 => false,
        2 => {
            let p = player(region, 1);
            *p.inventory.equipment_mut(EquipmentSlot::Chest).unwrap() =
                ItemStack::new(items::IRON_CHESTPLATE, 1);
            *p.inventory.equipment_mut(EquipmentSlot::Head).unwrap() =
                ItemStack::new(items::DIAMOND_HELMET, 1);
            true
        }
        3 => {
            let p = player(region, 1);
            *p.inventory.equipment_mut(EquipmentSlot::Chest).unwrap() = ItemStack::empty();
            true
        }
        4 => {
            player(region, 2)
                .effects
                .add(EffectInstance::with_amplifier(mob_effect::SPEED, 200, 1));
            true
        }
        6 => {
            let _ = player(region, 2).effects.remove(mob_effect::SPEED);
            true
        }
        7 => {
            // 强制重发：值没变，只推进脏代数（官方 `setDirty`）。
            // Forced resend: same value, only the dirty generation moves.
            if let Some(entry) = player(region, 3)
                .attributes
                .instance(attribute::MOVEMENT_SPEED)
            {
                entry.touch_sync();
            }
            true
        }
        8 => {
            // 重生：已发快照清空，下一次发全量。
            // Respawn: the sent snapshot is cleared, so the next sync is a full one.
            // 1 号还戴着头盔，全量里有它的修饰符。
            // Player 1 still wears the helmet, whose modifiers are in the full sync.
            player(region, 1).sync.sent_attributes.clear();
            true
        }
        9 => {
            if let Some(entry) = player(region, 5).attributes.instance(attribute::MAX_HEALTH) {
                entry.modifiers.push(permanent("minecraft:test_a", 2.0));
                entry.modifiers.push(permanent("minecraft:test_b", 4.0));
            }
            true
        }
        11 => {
            // 只换修饰符的先后，代数不动：老写法按有序列表比，算变了。
            // Only the modifier order changes, the generation stays: the old version
            // compares ordered lists and counts it as a change.
            if let Some(entry) = player(region, 5).attributes.instance(attribute::MAX_HEALTH) {
                entry.modifiers.swap(0, 1);
            }
            true
        }
        12 => {
            player(region, 6)
                .attributes
                .set_base(attribute::MAX_HEALTH, 30.0);
            true
        }
        13 => {
            player(region, 7).game_mode = GameMode::Creative;
            true
        }
        14 => {
            player(region, 8).sync.shared_flags |= ENTITY_FLAG_SPRINTING;
            true
        }
        15 => {
            // `0.0` 换成 `-0.0`：按值比没变，不发包，但老写法会把 `-0.0` 写回快照。
            // `0.0` becomes `-0.0`: equal by value, so nothing is sent, but the old
            // version writes `-0.0` back into the snapshot.
            player(region, 9)
                .attributes
                .set_base(attribute::ARMOR, -0.0);
            false
        }
        16 => {
            if let Some(entry) = player(region, 5).attributes.instance(attribute::MAX_HEALTH) {
                entry.modifiers[0].amount = 3.5;
            }
            true
        }
        17 => {
            if let Some(entry) = player(region, 5).attributes.instance(attribute::MAX_HEALTH) {
                entry.remove_modifier("minecraft:test_a");
            }
            true
        }
        _ => unreachable!("没有第 {step} 步"),
    }
}

/// 两份相同的世界做同样的改动（装备穿脱、速度药水加上又去掉、只推进脏代数的强制重发、
/// 重生清空快照后的全量、永久修饰符增删、只换先后、改数值、改 base、`0.0` 换 `-0.0`、
/// 换创造、疾跑），每一步先照常重建修饰符，再一份跑现在的 `sync_dirty`、一份跑老写法，
/// 每名玩家（自己和观察者）收到的字节逐字节相同，留下的已发快照逐位相同。
///
/// Two identical worlds get the same changes (equipment on and off, a speed potion
/// added and removed, a forced resend that only moves the dirty generation, a full
/// sync after a respawn clears the snapshot, permanent modifiers added, reordered,
/// changed and removed, a base change, `0.0` to `-0.0`, creative mode, sprinting).
/// Each step rebuilds the modifiers as usual, then one world runs the current
/// `sync_dirty` and the other the old one: every player (self and observers) receives
/// the same bytes and keeps a bit-identical sent snapshot.
#[test]
fn borrowed_comparison_sends_what_the_snapshot_reference_sends() {
    let (mut current, current_sinks) = scene(12, 4, false);
    let (mut old, old_sinks) = scene(12, 4, false);
    let mut sent_steps = 0;
    for step in 0..19 {
        let expect_packets = apply(&mut current, step);
        assert_eq!(apply(&mut old, step), expect_packets);
        super::rebuild(&mut current);
        super::rebuild(&mut old);
        super::sync_dirty(&mut current);
        super::reference::sync_dirty(&mut old);
        let got = received(&mut current, &current_sinks);
        assert_eq!(
            got,
            received(&mut old, &old_sinks),
            "第 {step} 步发出的字节"
        );
        assert_eq!(kept(&current), kept(&old), "第 {step} 步留下的快照");
        let any = got.iter().any(|(_, bytes)| !bytes.is_empty());
        assert_eq!(any, expect_packets, "第 {step} 步有没有包");
        sent_steps += usize::from(any);
    }
    assert_eq!(sent_steps, 14);
}

/// 稳定态：属性不变时现在的写法一次分配都没有，老写法每名玩家都要抄快照。
/// Steady state: with nothing changed the current version allocates nothing, the old
/// one copies a snapshot per player.
#[test]
fn a_steady_sync_allocates_nothing() {
    let (mut region, sinks) = scene(20, 19, true);
    super::rebuild(&mut region);
    super::sync_dirty(&mut region);
    let _ = received(&mut region, &sinks);
    super::rebuild(&mut region);
    let ((), count) = crate::alloc_count::allocations(|| super::sync_dirty(&mut region));
    assert_eq!(count, 0);
    let ((), count) = crate::alloc_count::allocations(|| super::reference::sync_dirty(&mut region));
    assert!(count >= 20, "老写法每名玩家至少一次：{count}");
    assert!(
        received(&mut region, &sinks)
            .iter()
            .all(|(_, b)| b.is_empty())
    );
}

/// 微基准：`ATTR_BENCH_PLAYERS` 名已同步的创造模式玩家（人人互见），属性不变，
/// 老写法和现在的写法交替（A/B/A/B），各 `ATTR_BENCH_CALLS` 次调用，报每次调用的
/// 平均微秒数和分配次数。
///
/// Micro benchmark: `ATTR_BENCH_PLAYERS` synced creative players who all see each
/// other, nothing changing; the old and current versions alternate (A/B/A/B) for
/// `ATTR_BENCH_CALLS` calls each, reporting mean µs and allocations per call.
#[test]
#[ignore = "基准，用 release 手动跑"]
fn attribute_sync_steady_state() {
    let players = std::env::var("ATTR_BENCH_PLAYERS")
        .ok()
        .and_then(|raw| raw.parse().ok())
        .unwrap_or(80_usize);
    let calls = std::env::var("ATTR_BENCH_CALLS")
        .ok()
        .and_then(|raw| raw.parse().ok())
        .unwrap_or(150_u32);
    let (mut region, sinks) = scene(players, players, true);
    super::rebuild(&mut region);
    super::sync_dirty(&mut region);
    let _ = received(&mut region, &sinks);
    super::rebuild(&mut region);
    type Sync = fn(&mut Region);
    let versions: [(&str, Sync); 2] = [
        ("A old", super::reference::sync_dirty),
        ("B new", super::sync_dirty),
    ];
    for round in 1..=2 {
        for (name, sync) in versions {
            for _ in 0..20 {
                sync(&mut region);
            }
            let started = Instant::now();
            let ((), allocations) = crate::alloc_count::allocations(|| {
                for _ in 0..calls {
                    sync(&mut region);
                }
            });
            let micros = started.elapsed().as_secs_f64() * 1e6 / f64::from(calls);
            println!(
                "round {round} {name}: players={players} calls={calls} {micros:.3} µs/call, {:.1} allocations/call",
                allocations as f64 / f64::from(calls)
            );
        }
    }
    assert!(
        received(&mut region, &sinks)
            .iter()
            .all(|(_, b)| b.is_empty())
    );
}
