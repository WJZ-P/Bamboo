//! 隐身：谁隐了哪几位、谁看得见他们。主控拿着权威的一份，岛拿不可变的快照，玩家身上再存一个
//! 字节，热路径只看那个字节。
//!
//! Hiding: who is hidden by which bits and who sees them anyway. The master owns it, islands hold
//! an immutable snapshot, and one byte on each player is all the hot paths look at.
use crate::{
    inbound::PlayerId,
    links::Links,
    player::{Player, PlayerMap},
    region::Region,
};
use mc_bamboo_plugin::abi::{HIDE_ANNOUNCED, HIDE_BODY, HIDE_LISTED, HIDE_PHYSICAL};
use mc_bamboo_protocol::packet::play::GameMode;
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
};
use uuid::Uuid;

/// `Player::vanish` 里「他看得见隐身的人」那一位，和 `HIDE_*` 不重叠。
/// The bit of `Player::vanish` for someone who sees hidden players, apart from `HIDE_*`.
const SEES: u8 = 0x80;

/// 按插件分层，几层合起来算。 / Layered per plugin; the layers add up.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Hiding {
    hidden: BTreeMap<Uuid, BTreeMap<usize, u32>>,
    staff: BTreeMap<Uuid, BTreeSet<usize>>,
}

/// 一个人在另一个人的客户端名单里的样子。 / How someone appears in another client's player list.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Listing {
    Shown,
    /// 身体看得见，客户端就得认得他，只是名单上不列。
    /// The body is visible, so the client must know him; he is just not listed.
    Unlisted,
    Unknown,
}

impl Hiding {
    /// 几位隐身。 / The hidden bits.
    pub(crate) fn what(&self, who: &Uuid) -> u32 {
        let layers = self.hidden.get(who).into_iter().flat_map(BTreeMap::values);
        layers.fold(0, |all, what| all | what)
    }

    pub(crate) fn sees(&self, viewer: &Uuid) -> bool {
        self.staff.contains_key(viewer)
    }

    /// 这几位里有没有哪一位对他藏着。自己总看得见自己。
    /// Whether any of these bits hides `who` from this viewer. Nobody is hidden from himself.
    pub(crate) fn hides(&self, who: &Uuid, viewer: &Uuid, bits: u32) -> bool {
        self.what(who) & bits != 0 && who != viewer && !self.sees(viewer)
    }

    pub(crate) fn listing(&self, who: &Uuid, viewer: &Uuid) -> Listing {
        if !self.hides(who, viewer, HIDE_LISTED) {
            Listing::Shown
        } else if self.what(who) & HIDE_BODY == 0 {
            Listing::Unlisted
        } else {
            Listing::Unknown
        }
    }

    /// 对大多数人是什么样子。 / How most viewers see him.
    pub(crate) fn public_listing(&self, who: &Uuid) -> Listing {
        match self.what(who) & (HIDE_LISTED | HIDE_BODY) {
            HIDE_LISTED => Listing::Unlisted,
            both if both & HIDE_LISTED != 0 => Listing::Unknown,
            _ => Listing::Shown,
        }
    }

    pub(crate) fn unlisted(&self) -> impl Iterator<Item = &Uuid> {
        let listed = |who: &&Uuid| self.what(who) & HIDE_LISTED != 0;
        self.hidden.keys().filter(listed)
    }

    /// 改过没有。 / Whether anything changed.
    pub(crate) fn set_hidden(&mut self, plugin: usize, who: Uuid, what: u32) -> bool {
        if what == 0 {
            let Some(layers) = self.hidden.get_mut(&who) else {
                return false;
            };
            let removed = layers.remove(&plugin).is_some();
            if layers.is_empty() {
                self.hidden.remove(&who);
            }
            return removed;
        }
        let layers = self.hidden.entry(who).or_default();
        layers.insert(plugin, what) != Some(what)
    }

    pub(crate) fn set_sees(&mut self, plugin: usize, viewer: Uuid, sees: bool) -> bool {
        if sees {
            return self.staff.entry(viewer).or_default().insert(plugin);
        }
        let Some(plugins) = self.staff.get_mut(&viewer) else {
            return false;
        };
        let removed = plugins.remove(&plugin);
        if plugins.is_empty() {
            self.staff.remove(&viewer);
        }
        removed
    }

    /// 收回停用了的插件的那几层。 / Withdraw the layers of plugins that stopped.
    pub(crate) fn release(&mut self, gone: impl Fn(usize) -> bool) -> bool {
        let before = (self.hidden.len(), self.staff.len());
        let mut changed = false;
        self.hidden.retain(|_, layers| {
            layers.retain(|&plugin, _| {
                changed |= gone(plugin);
                !gone(plugin)
            });
            !layers.is_empty()
        });
        self.staff.retain(|_, plugins| {
            plugins.retain(|&plugin| {
                changed |= gone(plugin);
                !gone(plugin)
            });
            !plugins.is_empty()
        });
        changed || before != (self.hidden.len(), self.staff.len())
    }

    fn mark(&self, who: &Uuid) -> u8 {
        self.what(who) as u8 | if self.sees(who) { SEES } else { 0 }
    }
}

impl Player {
    /// 世界里当他不在：旁观者，或者插件把他从世界里隐掉了。选敌、碰撞、压力板、捡东西、放方块
    /// 遮挡、睡觉人数都看这个。
    ///
    /// The world acts as if he were not there: a spectator, or hidden from the world by a plugin.
    /// Targeting, collision, pressure plates, pickups, placement and the sleep count ask this.
    #[inline]
    pub(crate) fn absent(&self) -> bool {
        self.game_mode == GameMode::Spectator || u32::from(self.vanish) & HIDE_PHYSICAL != 0
    }

    /// 他的身体、声音、粒子和方块动画不给这个人看。
    /// His body, sounds, particles and block animations are kept from this viewer.
    #[inline]
    pub(crate) fn veiled_from(&self, viewer: &Player) -> bool {
        self.quiet() && viewer.vanish & SEES == 0 && viewer.id != self.id
    }

    /// 身体隐掉了。 / His body is hidden.
    #[inline]
    pub(crate) fn quiet(&self) -> bool {
        u32::from(self.vanish) & HIDE_BODY != 0
    }

    #[inline]
    pub(crate) fn unlisted(&self) -> bool {
        u32::from(self.vanish) & HIDE_LISTED != 0
    }

    #[inline]
    pub(crate) fn unannounced(&self) -> bool {
        u32::from(self.vanish) & HIDE_ANNOUNCED != 0
    }

    #[inline]
    pub(crate) fn sees_hidden(&self) -> bool {
        self.vanish & SEES != 0
    }
}

/// 这个岛上身体隐掉了的人，发声音、粒子和方块动画时用。没有这样的人时整个不存在。
/// The players on this island whose bodies are hidden, for sending sounds, particles and block
/// animations. Absent altogether when there are none.
#[derive(Clone, Debug)]
pub(crate) struct Cloak {
    quiet: Vec<PlayerId>,
    seers: Vec<PlayerId>,
    /// 正在办他的请求：这期间的声音都是他弄出来的。
    /// His request is being handled, so every sound meanwhile is his doing.
    acting: Option<PlayerId>,
}

/// 声音是人发出的，位置在这里。 / A sound made by a person, at this place.
pub(crate) type Voice = Option<mc_bamboo_core::Vec3>;

impl Links {
    /// 是隐身的人弄出来的动静时，还听得见的那几个人；平时是 `None`，照常发给附近的人。
    /// When a hidden player caused it, the few who still notice; normally `None`, and it goes to
    /// whoever is near.
    #[inline]
    pub(crate) fn few(
        &self,
        players: &PlayerMap,
        by: Option<PlayerId>,
        voice: Voice,
    ) -> Option<Vec<PlayerId>> {
        let cloak = self.cloak.as_deref()?;
        cloak.few(players, by, voice)
    }

    /// 开始办这名玩家的请求。 / Start handling this player's request.
    #[inline]
    pub(crate) fn act_for(&mut self, player: PlayerId) {
        if let Some(cloak) = &mut self.cloak {
            cloak.acting = cloak.quiet.contains(&player).then_some(player);
        }
    }

    /// 办完了；插件自己放的声音也先停下来，交出原来的给 [`Self::act_again`]。
    /// Done, or paused for something a plugin does; hand the result to [`Self::act_again`].
    #[inline]
    pub(crate) fn act_openly(&mut self) -> Option<PlayerId> {
        self.cloak.as_mut()?.acting.take()
    }

    #[inline]
    pub(crate) fn act_again(&mut self, player: Option<PlayerId>) {
        if let Some(cloak) = &mut self.cloak {
            cloak.acting = player;
        }
    }
}

impl Cloak {
    /// 两座岛的人到了一处：两边隐身的、看得见的都算。正在办谁的请求只看这边的，那边的是拆出去时
    /// 抄走的。
    /// The people of two islands are together: count the hidden and the seers of both. Whose request
    /// is being handled is this side's to say; the other's was copied when it was split off.
    #[cold]
    pub(crate) fn join(own: &mut Option<Box<Self>>, other: Self) {
        let Some(own) = own else {
            *own = Some(Box::new(Self {
                acting: None,
                ..other
            }));
            return;
        };
        for (all, more) in [(&mut own.quiet, other.quiet), (&mut own.seers, other.seers)] {
            all.extend(more);
            all.sort_unstable();
            all.dedup();
        }
    }

    #[cold]
    fn few(
        &self,
        players: &PlayerMap,
        by: Option<PlayerId>,
        voice: Voice,
    ) -> Option<Vec<PlayerId>> {
        // 他自己的脚下到头顶，别人要贴在一起才会混。 / From his feet to his head.
        let at = |id: &&PlayerId| {
            let (Some(voice), Some(player)) = (voice, players.get(id)) else {
                return false;
            };
            let gap = voice.subtract(player.position());
            gap.x.abs() < 0.5 && gap.z.abs() < 0.5 && (-0.5..2.5).contains(&gap.y)
        };
        let who = self
            .acting
            .or_else(|| by.filter(|by| self.quiet.contains(by)))
            .or_else(|| self.quiet.iter().find(at).copied())?;
        let mut few = self.seers.clone();
        if let Err(slot) = few.binary_search(&who) {
            few.insert(slot, who);
        }
        Some(few)
    }
}

impl Region {
    /// 数一遍岛上谁的身体隐掉了。每刻开头、有人进来和改隐身时各一次，没有插件用时不做。
    /// Count whose bodies are hidden here: at the start of each tick, when someone arrives and on
    /// changes; never without a plugin using it.
    pub(crate) fn refresh_cloak(&mut self) {
        if self.global.hiding.is_none() {
            return;
        }
        let ids = |keep: fn(&Player) -> bool| -> Vec<PlayerId> {
            let players = self.players.iter().filter(|(_, player)| keep(player));
            players.map(|(&id, _)| id).collect()
        };
        let quiet = ids(Player::quiet);
        self.links.cloak = (!quiet.is_empty()).then(|| {
            Box::new(Cloak {
                quiet,
                seers: ids(Player::sees_hidden),
                acting: None,
            })
        });
    }

    /// 进来的玩家按这个岛手里的那份快照记好。 / Mark an arriving player from this island's snapshot.
    pub(crate) fn mark_vanish(&self, player: &mut Player) {
        player.vanish = match &self.global.hiding {
            Some(hiding) => hiding.mark(&player.uuid),
            None => 0,
        };
    }

    /// 换上新的一份：先发名单，再让身体出现或者消失（配对这一刻重判）。
    /// Switch to a new snapshot: the player list first, then bodies appear or vanish as pairs are
    /// judged again this tick.
    pub(crate) fn take_hiding(&mut self, change: &HidingChange) {
        self.global.hiding = Some(change.new.clone());
        let quiet = |who: &Uuid| change.new.what(who) & HIDE_BODY != 0;
        let turned = self.players.values();
        let turned = turned.filter(|player| player.quiet() != quiet(&player.uuid));
        let turned: Vec<_> = turned.map(|player| (player.id, player.quiet())).collect();
        let (shown, hidden): (Vec<_>, Vec<_>) = turned.into_iter().partition(|(_, quiet)| *quiet);
        for (id, _) in hidden {
            crate::menu::recount_lids(self, id, false);
        }
        for player in self.players.values_mut() {
            player.vanish = change.new.mark(&player.uuid);
        }
        self.refresh_cloak();
        for (id, _) in shown {
            crate::menu::recount_lids(self, id, true);
        }
        let none = Hiding::default();
        let old = change.old.as_deref().unwrap_or(&none);
        for (&id, player) in &self.players {
            for entry in &change.entries {
                let listing = |hiding: &Hiding| hiding.listing(&entry.who, &player.uuid);
                let frames = match (listing(old), listing(&change.new)) {
                    (before, after) if before == after => continue,
                    (_, Listing::Unknown) => &entry.forget,
                    (Listing::Unknown, Listing::Shown) => &entry.show,
                    (Listing::Unknown, Listing::Unlisted) => &entry.introduce,
                    (_, Listing::Shown) => &entry.list,
                    (_, Listing::Unlisted) => &entry.unlist,
                };
                self.links.send_frames(id, frames);
            }
        }
        self.sleep.mark_stale();
    }
}

/// 一次改动，给每个岛的那一份。 / One change, as every island takes it.
pub(crate) struct HidingChange {
    pub old: Option<Arc<Hiding>>,
    pub new: Arc<Hiding>,
    /// 样子可能变了的在线玩家。 / Online players who may look different now.
    pub entries: Vec<Entry>,
}

/// 编好的名单包。 / Encoded player list packets.
pub(crate) struct Entry {
    pub who: Uuid,
    pub show: Vec<u8>,
    pub introduce: Vec<u8>,
    pub list: Vec<u8>,
    pub unlist: Vec<u8>,
    pub forget: Vec<u8>,
}

/// 发给所有人的名单更新；有人从名单里隐掉时，不同的人收到不同的一份。
/// A player list update for everyone; with someone hidden from lists, viewers get different copies.
#[derive(Debug, PartialEq)]
pub(crate) struct ListFrames {
    /// 全的那一份。 / The complete copy.
    pub all: Vec<u8>,
    pub veil: Option<Arc<Veil>>,
}

#[derive(Debug, PartialEq)]
pub(crate) struct Veil {
    pub hiding: Arc<Hiding>,
    /// 看不见他们的人收到的，空的就是不发。 / For those who do not see them; empty sends nothing.
    pub public: Vec<u8>,
    /// 隐身的人自己收到的。 / For the hidden players themselves.
    pub own: Vec<(PlayerId, Vec<u8>)>,
}

impl ListFrames {
    pub(crate) fn broadcast(self, region: &mut Region) {
        let Self { all, veil } = self;
        let Some(veil) = veil else {
            region.links.broadcast(&all);
            return;
        };
        let all: Arc<[u8]> = all.into();
        send_veiled(region, &all, &veil);
        region
            .links
            .fan_out(|| Arc::new(move |region: &mut Region| send_veiled(region, &all, &veil)));
    }
}

pub(crate) fn send_veiled(region: &mut Region, all: &[u8], veil: &Veil) {
    for (&id, player) in &region.players {
        let frames = if veil.hiding.sees(&player.uuid) {
            all
        } else if let Some((_, own)) = veil.own.iter().find(|(own, _)| *own == id) {
            own
        } else {
            &veil.public
        };
        if !frames.is_empty() {
            region.links.send_frames(id, frames);
        }
    }
}

/// 插件自己放的声音和粒子，和正在办谁的请求无关。
/// Sounds and particles a plugin makes itself, no matter whose request is being handled.
pub(super) fn send_openly(region: &mut Region, effects: &[mc_bamboo_blocks::Effect]) {
    let acting = region.links.act_openly();
    crate::interaction::send_effects(region, None, effects);
    region.links.act_again(acting);
}
