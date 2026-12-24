//! 插件加在一名玩家身上的飞行许可和侧栏。跟着玩家换岛、换维度，不存盘。
//! Flight permission and sidebars plugins put on one player. They follow the player between islands
//! and dimensions and are never saved.
use crate::{inbound::PlayerId, links::Links, player::Player, region::Region};
use mc_bamboo_protocol::{
    packet::play::{
        GameMode, NumberFormat, ResetScore, SetDisplayObjective, SetObjective, SetScore,
    },
    text::Component,
};
use std::sync::{Arc, atomic::Ordering};

/// 客户端里那个只给他看的目标。命令起不出带冒号的名字，不会和真的撞上。
/// The objective only this client knows. Commands cannot create a name with a colon.
const OBJECTIVE: &str = "bamboo:sidebar";
/// 侧栏的位置：普通的一个，和队伍颜色的十六个。
/// Sidebar slots: the plain one and the sixteen for team colours.
const SIDEBAR: u8 = 1;
const TEAM_SIDEBARS: std::ops::RangeInclusive<u8> = 3..=18;

pub(crate) type Displays = Arc<[Option<String>; 19]>;

struct Flight {
    owner: usize,
    speed: Option<f32>,
}

struct Sidebar {
    owner: usize,
    title: Component,
    lines: Vec<Component>,
}

/// 客户端现在看到的样子。 / What the client shows now.
struct Shown {
    title: Component,
    lines: Vec<Component>,
    /// 盖住了哪几个位置，按位。 / The slots covered, one bit each.
    slots: u32,
    /// 盖上去时真的计分板。拿着它，之后任何改动都会换一份新的，比指针就知道。
    /// The real slots when it was put up. Holding this makes any later change allocate anew, so
    /// comparing pointers is enough.
    displays: Displays,
}

#[derive(Default)]
struct Extras {
    flights: Vec<Flight>,
    /// 后写的在后面，显示最后一份。 / The latest is last and shown.
    sidebars: Vec<Sidebar>,
    shown: Option<Shown>,
}

/// 没有插件碰过的人只多一个空指针。 / Costs one null pointer for untouched players.
#[derive(Default)]
pub(crate) struct PlayerExtras(Option<Box<Extras>>);

impl PlayerExtras {
    #[cfg(test)]
    pub(crate) fn is_empty(&self) -> bool {
        self.0.is_none()
    }
    pub(crate) fn may_fly(&self) -> bool {
        self.0.as_ref().is_some_and(|x| !x.flights.is_empty())
    }
    /// 插件定的飞行速度，最后授权的优先。 / The flying speed set by plugins, latest grant first.
    pub(crate) fn fly_speed(&self) -> Option<f32> {
        self.0.as_ref()?.flights.iter().rev().find_map(|f| f.speed)
    }

    /// 只留 `keep` 说留的插件。返回飞行许可变没变。
    /// Keep only the plugins `keep` accepts. Returns whether the flight layers changed.
    fn retain(&mut self, keep: impl Fn(usize) -> bool) -> bool {
        let Some(extras) = &mut self.0 else {
            return false;
        };
        let before = extras.flights.len();
        extras.flights.retain(|f| keep(f.owner));
        extras.sidebars.retain(|s| keep(s.owner));
        before != extras.flights.len()
    }
}

fn mark_used(r: &Region) {
    if let Some(local) = &r.plugins {
        local.session.extras_used.store(true, Ordering::Release);
    }
}

fn own_flight(mode: GameMode) -> bool {
    matches!(mode, GameMode::Creative | GameMode::Spectator)
}

/// 许可变了以后：不能再飞的落下来，把能力发给他。
/// After a change of permission: ground whoever may no longer fly and send the abilities.
fn send_flight(player: &mut Player, links: &mut Links) {
    player.sync.flying &= player.may_fly();
    links.send(player.id, &player.abilities());
}

pub(super) fn set_flight(
    r: &mut Region,
    id: PlayerId,
    owner: usize,
    allowed: bool,
    flying: bool,
    speed: Option<f32>,
) {
    mark_used(r);
    let Some(player) = r.players.get_mut(&id) else {
        return;
    };
    let flights = &mut player.extras.0.get_or_insert_default().flights;
    let old = flights
        .iter()
        .position(|f| f.owner == owner)
        .map(|at| flights.remove(at));
    if allowed {
        let speed = speed.or(old.and_then(|f| f.speed));
        flights.push(Flight { owner, speed });
        // 旁观模式一直在飞；死着的人重生时再归整。
        // Spectators always fly; the dead are settled when they respawn.
        player.sync.flying = player.game_mode == GameMode::Spectator || (flying && !player.dead);
    }
    send_flight(player, &mut r.links);
}

pub(super) fn set_sidebar(
    r: &mut Region,
    id: PlayerId,
    owner: usize,
    content: Option<(Component, Vec<Component>)>,
) {
    mark_used(r);
    let Some(player) = r.players.get_mut(&id) else {
        return;
    };
    let sidebars = &mut player.extras.0.get_or_insert_default().sidebars;
    sidebars.retain(|s| s.owner != owner);
    if let Some((title, lines)) = content {
        sidebars.push(Sidebar {
            owner,
            title,
            lines,
        });
    }
    redraw(player, &mut r.links, r.global.scoreboard.displays());
}

/// 让客户端和最上面那份侧栏对上，只发变了的。
/// Bring the client in line with the topmost sidebar, sending only what changed.
fn redraw(player: &mut Player, links: &mut Links, displays: &Displays) {
    let id = player.id;
    let Some(extras) = &mut player.extras.0 else {
        return;
    };
    let objective = |method, display: &Component, links: &mut Links| {
        links.send(
            id,
            &SetObjective {
                name: OBJECTIVE,
                method,
                display,
                render_type: 0,
                number_format: Some(&NumberFormat::Blank),
            },
        );
    };
    let place = |slot: u8, objective: &str, links: &mut Links| {
        links.send(
            id,
            &SetDisplayObjective {
                slot: i32::from(slot),
                objective,
            },
        );
    };
    let Some(top) = extras.sidebars.last() else {
        if let Some(shown) = extras.shown.take() {
            // 先把真的放回去再删，中间不会闪一下空的。
            // Put the real ones back before removing ours, so nothing flashes empty.
            for slot in (0..19).filter(|slot| shown.slots & (1 << slot) != 0) {
                let real = displays[usize::from(slot)].as_deref();
                place(slot, real.unwrap_or_default(), links);
            }
            objective(1, &shown.title, links);
        }
        if extras.flights.is_empty() {
            player.extras.0 = None;
        }
        return;
    };
    let fresh = extras.shown.is_none();
    let shown = extras.shown.get_or_insert_with(|| {
        objective(0, &top.title, links);
        Shown {
            title: top.title.clone(),
            lines: Vec::new(),
            slots: 0,
            displays: displays.clone(),
        }
    });
    if shown.title != top.title {
        objective(2, &top.title, links);
        shown.title.clone_from(&top.title);
    }
    for (index, line) in top.lines.iter().enumerate() {
        if shown.lines.get(index) != Some(line) {
            links.send(
                id,
                &SetScore {
                    owner: &holder(index),
                    objective: OBJECTIVE,
                    score: 15 - index as i32,
                    display: Some(line),
                    number_format: None,
                },
            );
        }
    }
    for index in top.lines.len()..shown.lines.len() {
        links.send(
            id,
            &ResetScore {
                owner: &holder(index),
                objective: Some(OBJECTIVE),
            },
        );
    }
    shown.lines.clone_from(&top.lines);
    if fresh || !Arc::ptr_eq(&shown.displays, displays) {
        // 队伍颜色那几个位置有真东西时客户端优先显示它们，一起盖住；空出来的不用再管。
        // The client prefers an occupied team-colour slot, so cover those too. Vacated ones need
        // nothing: whatever emptied them already told the client.
        shown.slots = 0;
        for slot in std::iter::once(SIDEBAR).chain(TEAM_SIDEBARS) {
            if slot == SIDEBAR || displays[usize::from(slot)].is_some() {
                place(slot, OBJECTIVE, links);
                shown.slots |= 1 << slot;
            }
        }
        shown.displays = displays.clone();
    }
}

/// 每行一个固定的名字，文字在显示名里。 / One fixed holder per line; the text is its display name.
fn holder(index: usize) -> String {
    format!("bamboo:{index}")
}

/// 岛的一刻末尾：收回停用的插件给的，真的计分板换过侧栏时重新盖上。
/// At the end of an island's tick: withdraw what disabled plugins gave, and cover the sidebar again
/// after the real scoreboard changed it.
pub(crate) fn sweep(r: &mut Region, shutdown: bool) {
    let Some(local) = &r.plugins else {
        return;
    };
    if !local.session.extras_used.load(Ordering::Acquire) {
        return;
    }
    let plugins = local.session.hooks.plugins();
    let alive = |owner: usize| !shutdown && plugins.get(owner).is_some_and(|p| !p.disabled());
    let displays = r.global.scoreboard.displays();
    for player in r.players.values_mut() {
        if player.extras.0.is_none() {
            continue;
        }
        if player.extras.retain(alive) {
            send_flight(player, &mut r.links);
        }
        redraw(player, &mut r.links, displays);
    }
}

impl Player {
    /// 官方 `Abilities.mayfly`，加上插件给的。 / Vanilla `Abilities.mayfly` plus plugin grants.
    pub(crate) fn may_fly(&self) -> bool {
        own_flight(self.game_mode) || self.extras.may_fly()
    }
}
