//! 玩家进出区域。
//!
//! 每名玩家记着插件听说他在哪、在哪些区域里。走、骑、传送在动之前先问；别的变化（重生、换维度、
//! 进服、区域增删、没走成又退回来）到玩家这一刻末尾对一次账，差了什么补报什么。所以不管位置是从
//! 哪条路变的，进一次恰好报一次、出一次恰好报一次。
//!
//! Players crossing regions.
//!
//! Each player remembers where plugins were last told they are and in which regions. Walking,
//! riding and teleporting ask first; everything else (respawns, dimension changes, joining,
//! regions coming and going, moves pulled back) is settled at the end of the player's tick by
//! reporting whatever is still different. However a position changed, each entry and each exit is
//! therefore reported exactly once.
use super::{Index, Watch};
use crate::{
    inbound::PlayerId,
    player::Player,
    plugin::{Call, IslandPlugins, handle, header, player_events::location},
    region::Region,
};
use mc_bamboo_core::{BlockPos, DimId, Vec3};
use mc_bamboo_plugin::{Event, abi};
use std::sync::Arc;

/// 插件听说的玩家位置。 / Where plugins were told a player is.
#[derive(Debug)]
pub(crate) struct Presence {
    told: Option<(DimId, Vec3)>,
    /// 按句柄排。 / Ordered by handle.
    inside: Vec<Arc<Watch>>,
    /// `inside` 按哪一版算的。 / The index version `inside` was worked out from.
    version: u64,
    /// 下一次对账时的原因，0 是没有特别的。 / The cause for the next settling, 0 when ordinary.
    hint: u32,
    /// 查询用的，留着不反复分配。 / Lookup scratch, kept to avoid reallocating.
    spare: Vec<Arc<Watch>>,
    /// 已经报过离开。之后还有下坐骑、存盘这些事会挪他，不能再报成进来。
    /// Leaving has been reported. Getting off a mount and the like still move them afterwards and
    /// must not read as coming back.
    gone: bool,
}

impl Default for Presence {
    fn default() -> Self {
        Self {
            told: None,
            inside: Vec::new(),
            version: 0,
            hint: abi::CROSS_JOIN,
            spare: Vec::new(),
            gone: false,
        }
    }
}

impl Presence {
    /// 位置接下来会因为这个变。重生和换维度一起发生时算重生。
    /// Why the position is about to change; a respawn into another dimension counts as a respawn.
    pub(crate) fn expect(&mut self, cause: u32) {
        if self.hint != abi::CROSS_RESPAWN {
            self.hint = cause;
        }
    }

    /// 插件已经听说他走了。 / Plugins were told that they left.
    pub(crate) fn is_gone(&self) -> bool {
        self.gone
    }

    pub(crate) fn go(&mut self) {
        self.gone = true;
    }
}

fn cell(at: Vec3) -> BlockPos {
    BlockPos::containing(at)
}

/// 一次移动里不变的那些。 / What stays the same throughout one move.
struct Trip<'a> {
    local: &'a IslandPlugins,
    now: i64,
    player: &'a Player,
    from: (DimId, Vec3),
    to: (DimId, Vec3),
    cause: u32,
}

impl Trip<'_> {
    /// 告诉圈这片区域的插件，返回它是不是不许。 / Tell the region's owner; true when it refuses.
    fn tell(&self, watch: &Watch, entered: bool, asking: bool, back: bool) -> bool {
        let (from, to) = if back {
            (self.to, self.from)
        } else {
            (self.from, self.to)
        };
        let mut event = abi::RegionCross {
            header: header::<abi::RegionCross>(),
            player: handle(self.player.id),
            region: watch.handle,
            user: watch.user,
            entered: entered.into(),
            cause: self.cause,
            can_cancel: asking.into(),
            from: location(from.0, from.1),
            to: location(to.0, to.1),
            ..Default::default()
        };
        let mut call = Call::watching(self.local, self.player, self.now);
        unsafe {
            self.local.session.hooks.dispatch_to(
                |plugin, _| plugin == watch.plugin,
                &mut event,
                &mut call,
                self.local.lease.as_deref(),
            );
        }
        self.local.bridge.append(call.effects);
        event.header().flags & abi::CANCELLED != 0
    }

    /// 走完这一趟，`ask` 时先问要问的。被拒绝时把已经说过的反着再说一遍，返回真。
    /// Make the trip, first asking those to be asked when `ask`. After a refusal, whatever was
    /// already said is said again in reverse, and the answer is true.
    fn make(&self, index: &Index, presence: &mut Presence, ask: bool) -> bool {
        let mut next = std::mem::take(&mut presence.spare);
        index.at(self.to.0, cell(self.to.1), &mut next);
        let same = next.len() == presence.inside.len()
            && next
                .iter()
                .zip(&presence.inside)
                .all(|(a, b)| a.handle == b.handle);
        if !same && self.report(&presence.inside, &next, ask) {
            next.clear();
            presence.spare = next;
            return true;
        }
        std::mem::swap(&mut presence.inside, &mut next);
        next.clear();
        presence.spare = next;
        presence.told = Some(self.to);
        presence.version = index.version;
        false
    }

    #[cold]
    fn report(&self, before: &[Arc<Watch>], after: &[Arc<Watch>], ask: bool) -> bool {
        let missing = |from: &[Arc<Watch>], other: &[Arc<Watch>]| -> Vec<Arc<Watch>> {
            from.iter()
                .filter(|w| {
                    other
                        .binary_search_by_key(&w.handle, |other| other.handle)
                        .is_err()
                })
                .cloned()
                .collect()
        };
        // 先出后进。 / Exits before entries.
        let steps: Vec<(Arc<Watch>, bool)> = missing(before, after)
            .into_iter()
            .map(|watch| (watch, false))
            .chain(
                missing(after, before)
                    .into_iter()
                    .map(|watch| (watch, true)),
            )
            .collect();
        if ask {
            let mut told: Vec<&(Arc<Watch>, bool)> = Vec::new();
            for step @ (watch, entered) in steps.iter().filter(|(watch, _)| watch.asks()) {
                if self.tell(watch, *entered, true, false) {
                    for (watch, entered) in told.into_iter().rev() {
                        self.tell(watch, !entered, false, true);
                    }
                    return true;
                }
                told.push(step);
            }
        }
        for (watch, entered) in &steps {
            if ask && watch.asks() {
                continue;
            }
            // 位置没出去却不在里面了，是区域没了；本来就站在那儿的，是区域新来的。
            // Leaving without having moved out means the region went; entering a place the player
            // already stood in means it came.
            // 刚进服的人没有从前，不算。 / Someone who just joined has no earlier place to compare.
            let stood = if *entered { self.from } else { self.to };
            let cause = if self.cause != abi::CROSS_JOIN && watch.contains(stood.0, cell(stood.1)) {
                abi::CROSS_REGION
            } else {
                self.cause
            };
            Trip { cause, ..*self }.tell(watch, *entered, false, false);
        }
        false
    }
}

/// 自己走、骑着坐骑、或者在本维度里传送到 `to` 之前问一声，返回真表示不许。许了就已经报过了。
/// Ask before a player walks, rides or teleports within the dimension to `to`; true refuses it.
/// What is allowed has been reported.
#[cold]
#[inline(never)]
pub(crate) fn refuses_region(
    local: &Option<Box<IslandPlugins>>,
    now: i64,
    player: &mut Player,
    to: Vec3,
    cause: u32,
) -> bool {
    let Some(local) = local else { return false };
    if player.presence.gone {
        return false;
    }
    let index = local.index.as_ref();
    let mut presence = std::mem::take(&mut player.presence);
    // 骑手报过的位置走在人前面，从那儿算；走路和传送从人现在的地方算。
    // What was told about riders runs ahead of them and is where they start; walking and
    // teleporting start from where the player is.
    let ahead = cause == abi::CROSS_RIDE && presence.told.is_some_and(|told| told.0 == player.dim);
    let here = match presence.told {
        Some(told) if ahead => told,
        _ => (player.dim, player.position()),
    };
    if !matches!(presence.told, Some(told) if (told.0, cell(told.1)) == (here.0, cell(here.1)))
        || presence.version != index.version
    {
        catch_up(local, now, player, &mut presence, here);
    }
    let trip = Trip {
        local,
        now,
        player,
        from: here,
        to: (player.dim, to),
        cause,
    };
    let refused = trip.make(index, &mut presence, true);
    player.presence = presence;
    refused
}

/// 把还没报的补上，人在 `here`。 / Report what has not been, with the player at `here`.
fn catch_up(
    local: &IslandPlugins,
    now: i64,
    player: &Player,
    presence: &mut Presence,
    here: (DimId, Vec3),
) {
    let cause = match std::mem::take(&mut presence.hint) {
        0 if presence.told.is_none() => abi::CROSS_REGION,
        0 if player.riding.is_passenger() => abi::CROSS_RIDE,
        0 => abi::CROSS_TELEPORT,
        hint => hint,
    };
    let trip = Trip {
        local,
        now,
        player,
        from: presence.told.unwrap_or(here),
        to: here,
        cause,
    };
    trip.make(&local.index, presence, false);
}

/// 岛这一刻的玩家都动完了，对一次账。 / Every player of the island has moved this tick; settle.
pub(crate) fn settle_regions(r: &mut Region) {
    let Some(local) = r.plugins.as_deref() else {
        return;
    };
    let version = local.index.version;
    for player in r.players.values_mut() {
        let here = (player.dim, player.position());
        let presence = &mut player.presence;
        if presence.version == version
            && matches!(presence.told, Some(told) if (told.0, cell(told.1)) == (here.0, cell(here.1)))
        {
            presence.hint = 0;
            continue;
        }
        // 落点还没定，人站在哪不作数。 / The landing is not known yet, so the position means nothing.
        if player.spawn_pending.is_some() || presence.gone {
            continue;
        }
        let mut presence = std::mem::take(presence);
        catch_up(local, r.global.time.0, player, &mut presence, here);
        player.presence = presence;
    }
}

/// 玩家要走了，把他在的区域都报一次出。 / The player is quitting; report leaving every region.
pub(crate) fn leave_regions(r: &mut Region, id: PlayerId) {
    let (Some(local), Some(player)) = (r.plugins.as_deref(), r.players.get_mut(&id)) else {
        return;
    };
    let mut presence = std::mem::take(&mut player.presence);
    let here = presence.told.unwrap_or((player.dim, player.position()));
    for watch in presence.inside.drain(..) {
        let trip = Trip {
            local,
            now: r.global.time.0,
            player,
            from: here,
            to: here,
            cause: abi::CROSS_QUIT,
        };
        trip.tell(&watch, false, false, false);
    }
}

/// 全服一片要报进出的区域都没有了（或者刚有第一片）：把剩下的报完，忘掉记着的位置。
/// The last region reporting crossings went away, or the first came: report what is left and
/// forget remembered positions.
pub(super) fn forget_everyone(r: &mut Region) {
    let gone = r.plugins.as_deref();
    if gone.is_some_and(|local| !local.index.reports_crossings()) {
        settle_regions(r);
    }
    for player in r.players.values_mut() {
        player.presence.told = None;
        player.presence.hint = 0;
    }
}
