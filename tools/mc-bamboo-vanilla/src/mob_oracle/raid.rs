//! 袭击逐刻场景：官方 `Raids` / `Raid.tick` 和 Bamboo 的正式 `raid::tick`
//! 比每一刻的存档字段、名册数、全局计数和刷出的袭击者。
//!
//! Raid tick-by-tick scenes: compare official `Raids` / `Raid.tick` against
//! Bamboo's production `raid::tick` on every saved field, roster count, global
//! counters and spawned raider each tick.

use serde::Deserialize;

use super::Report;

/// Java 一侧发来的场景。`steps` 每刻一项。
///
/// The scene from the Java side, with one entry per tick.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Case {
    name: String,
    difficulty: i32,
    omen_level: i32,
    raids_rule: bool,
    created: bool,
    seed: i64,
    ticks: i32,
    spawn_x: i32,
    spawn_y: i32,
    spawn_z: i32,
    #[serde(default)]
    start_wave: i32,
    #[serde(default)]
    start_cooldown: Option<i32>,
    #[serde(default)]
    omens: Vec<[i64; 5]>,
    #[serde(default)]
    listeners: Vec<[f64; 3]>,
    #[serde(default)]
    viewer: Vec<[f64; 4]>,
    steps: Vec<Step>,
}

#[derive(Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Step {
    tick: i32,
    raids: State,
    #[serde(rename = "heroTicks")]
    hero_ticks: i32,
    #[serde(rename = "heroAmplifier")]
    hero_amplifier: i32,
    spawned: Vec<[i32; 10]>,
    spot: Option<i64>,
    #[serde(default)]
    sounds: Vec<Vec<String>>,
    bar_packets: Option<Vec<String>>,
    #[serde(default)]
    roster: Vec<[i64; 8]>,
    bar: Option<String>,
    #[serde(default)]
    visible: bool,
    #[serde(default)]
    watching: bool,
}

#[derive(Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
struct State {
    started: bool,
    active: bool,
    ticks_active: i64,
    raid_omen_level: i32,
    groups_spawned: i32,
    cooldown_ticks: i32,
    post_raid_ticks: i32,
    total_health: i32,
    group_count: i32,
    status: String,
    center_x: i32,
    center_y: i32,
    center_z: i32,
    raiders_alive: i32,
    heroes: i32,
    next_id: i32,
    raid_tick: i32,
    map_size: i32,
}

/// 把 Bamboo 的快照转成和 Java 侧同形的行，方便逐项报错。
fn row(state: &mc_bamboo_game::raid::ReplayRaidState) -> State {
    State {
        started: state.started,
        active: state.active,
        ticks_active: state.ticks_active,
        raid_omen_level: state.raid_omen_level,
        groups_spawned: state.groups_spawned,
        cooldown_ticks: state.cooldown_ticks,
        post_raid_ticks: state.post_raid_ticks,
        total_health: state.total_health_bits,
        group_count: state.group_count,
        status: state.status.to_owned(),
        center_x: state.center_x,
        center_y: state.center_y,
        center_z: state.center_z,
        raiders_alive: state.raiders_alive,
        heroes: state.heroes,
        next_id: state.next_id,
        raid_tick: state.raid_tick,
        map_size: state.map_size,
    }
}

impl Report {
    pub(super) fn replay_raid(&mut self, case: &Case) {
        self.cases += 1;
        let scene = mc_bamboo_game::raid::ReplayRaidScene {
            difficulty: case.difficulty,
            listeners: case.listeners.clone(),
            viewer: case.viewer.clone(),
            omen_level: case.omen_level,
            raids_rule: case.raids_rule,
            seed: case.seed,
            ticks: case.ticks,
            spawn_x: case.spawn_x,
            spawn_y: case.spawn_y,
            spawn_z: case.spawn_z,
            victory: case.name.starts_with("raid_victory"),
            flow: case.name.starts_with("raid_flow_"),
            refind: case.name.ends_with("_refind"),
            loss: case.name.ends_with("_loss"),
            reload: case.name.ends_with("_reload"),
            return_tick: case
                .name
                .starts_with("raid_reload_")
                .then_some(if case.name.ends_with("_late") { 23 } else { 4 }),
            restart: case.name.starts_with("raid_reload_")
                && (case.name.ends_with("_restart") || case.name.ends_with("_loss")),
            start_wave: case.start_wave,
            start_cooldown: case.start_cooldown,
        };
        let run = mc_bamboo_game::raid::replay_raid(&scene);
        if run.created != case.created {
            self.mismatch(format!(
                "{} created: official {}, Bamboo {}",
                case.name, case.created, run.created
            ));
        }
        if case.omens.len() != run.omens.len() {
            self.mismatch(format!(
                "{} omen ticks: official {}, Bamboo {}",
                case.name,
                case.omens.len(),
                run.omens.len()
            ));
        }
        self.steps += run.omens.len();
        for (tick, (expected, actual)) in case.omens.iter().zip(&run.omens).enumerate() {
            if expected != actual {
                self.mismatch(format!(
                    "{} omen tick {tick}: official {expected:?}, Bamboo {actual:?}",
                    case.name
                ));
            }
        }
        let mut ours = run.steps;
        // 改坏确认：故意把冷却的初值改错、把首波刷出的数量改错、把胜利状态改错、
        // 把英雄数改错。每一处都应该被逐刻比较抓到。
        let break_test = self.break_test.as_deref();
        match break_test {
            Some("raid_no_cooldown") if ours.len() > 1 => {
                for step in &mut ours {
                    step.state.cooldown_ticks = 0;
                }
            }
            Some("raid_no_rejoin") => {
                if let Some(roster) = ours.get_mut(4).and_then(|step| step.roster.as_mut()) {
                    roster.members.pop();
                }
            }
            Some("raid_no_bar") => {
                if let Some((_, packets)) = ours
                    .iter_mut()
                    .filter_map(|step| step.viewer.as_mut())
                    .find(|(_, packets)| !packets.is_empty())
                {
                    packets.pop();
                }
            }
            Some("raid_no_horn") => {
                for step in &mut ours {
                    for sounds in &mut step.sounds {
                        sounds.clear();
                    }
                }
            }
            Some("raid_no_banner") => {
                for member in ours.iter_mut().flat_map(|s| &mut s.spawned) {
                    member.head[2] = 0;
                }
            }
            Some("raid_stale_spot") if scene.refind => {
                ours[1].spot = Some(mc_bamboo_core::BlockPos::new(256, -62, 4).pack());
            }
            Some("raid_no_spawn") => {
                for step in &mut ours {
                    step.spawned.clear();
                }
            }
            Some("raid_no_victory") => {
                for step in &mut ours {
                    if step.state.status == "VICTORY" {
                        step.state.status = "ONGOING";
                    }
                }
            }
            Some("raid_fake_hero") => {
                for step in &mut ours {
                    step.state.heroes += 1;
                }
            }
            _ => {}
        }
        let label = match break_test {
            Some(
                test @ ("raid_no_bar" | "raid_no_rejoin" | "raid_no_horn" | "raid_no_cooldown"
                | "raid_stale_spot" | "raid_no_banner" | "raid_no_spawn"
                | "raid_no_victory" | "raid_fake_hero"),
            ) => format!("{test}: {}", case.name),
            _ => case.name.clone(),
        };
        if ours.len() != case.steps.len() {
            self.mismatch(format!(
                "{}: official has {} ticks, Bamboo has {}",
                label,
                case.steps.len(),
                ours.len()
            ));
        }
        self.steps += ours.len();
        for (index, (expected, actual)) in case.steps.iter().zip(ours.iter()).enumerate() {
            if expected.spot != actual.spot {
                self.mismatch(format!(
                    "{label} tick {index} spot: official {:?}, Bamboo {:?}",
                    expected.spot, actual.spot
                ));
            }
            if expected.tick != index as i32 {
                self.mismatch(format!(
                    "{} tick {index}: official tick {}, out of order",
                    label, expected.tick
                ));
            }
            let sounds: Result<Vec<Vec<Vec<u8>>>, _> = expected
                .sounds
                .iter()
                .map(|packets| {
                    packets
                        .iter()
                        .map(|p| super::base64_stub::decode(p))
                        .collect()
                })
                .collect();
            if sounds.as_ref().ok() != Some(&actual.sounds) {
                self.mismatch(format!(
                    "{label} tick {index} sounds: official {sounds:?}, Bamboo {:?}",
                    actual.sounds
                ));
            }
            let viewer = expected.bar_packets.as_ref().map(|packets| {
                let bytes = packets
                    .iter()
                    .map(|p| super::base64_stub::decode(p).expect("boss bar packet"))
                    .collect();
                (expected.watching, bytes)
            });
            if viewer != actual.viewer {
                self.mismatch(format!(
                    "{label} tick {index} viewer: official {viewer:?}, Bamboo {:?}",
                    actual.viewer
                ));
            }
            match (&expected.bar, &actual.roster) {
                (Some(bar), Some(roster)) => {
                    let mut vanilla = expected.roster.clone();
                    let mut bamboo = roster.members.clone();
                    // 官方名册是集合，只规范遍历次序，保留每个字段和重复项。
                    // Sort the set's traversal order, retaining every field and duplicate.
                    vanilla.sort_unstable();
                    bamboo.sort_unstable();
                    if vanilla != bamboo {
                        self.mismatch(format!(
                            "{label} tick {index} roster: official {vanilla:?}, Bamboo {bamboo:?}"
                        ));
                    }
                    let bytes = super::base64_stub::decode(bar).expect("boss bar bytes");
                    if bytes != roster.bar
                        || (expected.visible, expected.watching)
                            != (roster.visible, roster.watching)
                    {
                        self.mismatch(format!(
                            "{label} tick {index} bar: official {}/{} {}, Bamboo {}/{} {}",
                            expected.visible,
                            expected.watching,
                            super::hex(&bytes),
                            roster.visible,
                            roster.watching,
                            super::hex(&roster.bar)
                        ));
                    }
                }
                (None, None) => {}
                _ => self.mismatch(format!("{label} tick {index} missing bar")),
            }
            let ours_row = row(&actual.state);
            if ours_row != expected.raids {
                self.mismatch(format!(
                    "{} tick {index}: official {:?}, Bamboo {ours_row:?}",
                    label, expected.raids
                ));
            }
            let hero = (expected.hero_ticks, expected.hero_amplifier);
            if hero != actual.hero {
                self.mismatch(format!(
                    "{} tick {index} hero: official {hero:?}, Bamboo {:?}",
                    label, actual.hero
                ));
            }
            let spawned: Vec<[i32; 10]> = actual
                .spawned
                .iter()
                .map(|member| {
                    [
                        member.entity_type,
                        member.x2,
                        member.y,
                        member.z2,
                        member.vehicle_type,
                        i32::from(member.leader),
                        member.head[0],
                        member.head[1],
                        member.head[2],
                        member.head[3],
                    ]
                })
                .collect();
            if spawned != expected.spawned {
                self.mismatch(format!(
                    "{} tick {index} spawned: official {:?}, Bamboo {spawned:?}",
                    label, expected.spawned
                ));
            }
        }
    }
}
