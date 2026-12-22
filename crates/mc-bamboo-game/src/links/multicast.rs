//! 同一份字节发给许多人时只记一条，每条链路用到自己的缓冲时再一次补齐。
//!
//! 人扎堆时每名玩家的移动包都要发给其他所有人。逐个写进每人的缓冲是人数的平方次小拷贝，
//! 还全落在岛的那条线程上。这里把一次多播记成一条：字节进共用的一份，收件人是一张位图。每条
//! 链路记着自己补到了第几条；写它的缓冲、踢人、刷出之前先补齐（[`Link::catch_up`]），所以
//! 每名玩家收到的字节和先后与逐个写完全一样。挨着的几条常常都有他，合成一次拷贝。补齐只碰
//! 这条链路自己的缓冲，刻末可以分给几条线程同时做（[`Links::settle`]）。
//!
//! Sending the same bytes to many players records one entry, and each link catches up when its
//! own buffer is needed.
//!
//! In a crowd every player's movement goes to everybody else. Writing each buffer separately is
//! a quadratic number of small copies, all on the island's one thread. Here a multicast is one
//! entry: the bytes go into a shared arena and the receivers are a bitmap. Every link remembers
//! which entry it has reached and catches up before anything else touches its buffer, kicks it
//! or flushes it ([`Link::catch_up`]), so each player's bytes and their order equal writing them
//! one by one. Neighbouring entries mostly share a receiver and become one copy. Catching up
//! touches only the link's own buffer, so at the end of the tick several threads can do it at
//! once ([`Links::settle`]).

use std::{
    collections::BTreeSet,
    ops::{Deref, DerefMut},
    sync::atomic::{AtomicU64, Ordering},
};

use crate::{inbound::PlayerId, workers::Workers};

use super::{Link, Links};

/// 收件人有这么多才记成一条多播；再少逐个写就够快。
///
/// How many receivers make a multicast entry worthwhile; fewer are written one by one.
const LEAST_RECEIVERS: usize = 16;

/// 有这么多条链路才把补齐分给工作池。
///
/// How many links make sharing the catch-up among workers worthwhile.
const SHARED_LINKS: usize = 64;

/// 共用的字节攒到这么多就先让所有链路补齐，免得一直没有刷出时无限增长。
///
/// Once the arena holds this much every link catches up, so it cannot grow without bound when
/// nothing is flushed.
const ARENA_LIMIT: usize = 64 << 20;

/// 看得见一名玩家或一个实体的人，连同他们在链路表里的位图。
///
/// 当普通的集合用；只要改过（经 [`DerefMut`]）或者链路有进出，位图下次多播时重算。
///
/// The players who see a player or an entity, with their bitmap in the link table. Used like a
/// plain set; after any change (through [`DerefMut`]) or a link coming or going the bitmap is
/// rebuilt at the next multicast.
#[derive(Debug, Default)]
pub(crate) struct Viewers {
    ids: BTreeSet<PlayerId>,
    mask: Vec<u64>,
    /// 位图是按哪一份链路名单算的；0 是要重算。
    /// The link roster the bitmap was built for; 0 means rebuild.
    roster: u64,
}

impl Deref for Viewers {
    type Target = BTreeSet<PlayerId>;

    fn deref(&self) -> &Self::Target {
        &self.ids
    }
}

impl DerefMut for Viewers {
    fn deref_mut(&mut self) -> &mut Self::Target {
        self.roster = 0;
        &mut self.ids
    }
}

/// 链路名单的编号：每次有链路进出都换一个，全进程不重复，所以观察者跟着实体搬到别的岛以后
/// 旧位图不会被误认。
///
/// Roster numbers: a fresh one whenever a link comes or goes, unique in the process, so a bitmap
/// carried to another island is never mistaken for a current one.
fn next_roster() -> u64 {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

#[derive(Debug, Clone, Copy)]
struct Cast {
    /// 在 [`Multicasts::bytes`] 里的范围。 / The range in [`Multicasts::bytes`].
    start: usize,
    end: usize,
    /// 位图在 [`Multicasts::masks`] 里的范围。 / The bitmap's range in [`Multicasts::masks`].
    mask: usize,
    words: usize,
}

/// 这一刻攒下的多播。 / The multicasts gathered this tick.
#[derive(Debug, Default)]
pub(super) struct Multicasts {
    bytes: Vec<u8>,
    casts: Vec<Cast>,
    masks: Vec<u64>,
    /// 见 [`next_roster`]。 / See [`next_roster`].
    roster: u64,
    /// 链路走了以后空出来的位。 / Slots freed by departed links.
    free: Vec<usize>,
    slots: usize,
}

impl Multicasts {
    /// 新链路的位和起点：它收不到在它之前记下的多播。
    ///
    /// A new link's slot and starting point: it does not receive earlier multicasts.
    pub(super) fn join(&mut self) -> Reader {
        self.roster = next_roster();
        let slot = self.free.pop().unwrap_or_else(|| {
            self.slots += 1;
            self.slots - 1
        });
        Reader {
            slot,
            next: self.casts.len(),
        }
    }

    pub(super) fn leave(&mut self, reader: Reader) {
        self.roster = next_roster();
        self.free.push(reader.slot);
    }
}

/// 一条链路在多播里的位和补到了第几条。
///
/// A link's slot in the multicasts and the entry it has reached.
#[derive(Debug, Clone, Copy)]
pub(super) struct Reader {
    slot: usize,
    next: usize,
}

impl Link {
    /// 把还没写进来的多播按先后补进缓冲。已经关闭的链路什么都不收。
    ///
    /// Copy the multicasts not written yet into the buffer, in order. A closed link takes none.
    pub(super) fn catch_up(&mut self, multicasts: &Multicasts) {
        let from = std::mem::replace(&mut self.reader.next, multicasts.casts.len());
        if !self.open || from == multicasts.casts.len() {
            return;
        }
        let (word, bit) = (self.reader.slot / 64, 1_u64 << (self.reader.slot % 64));
        let (mut start, mut end) = (0, 0);
        for cast in &multicasts.casts[from..] {
            if word >= cast.words || multicasts.masks[cast.mask + word] & bit == 0 {
                continue;
            }
            if cast.start != end {
                if start != end {
                    self.buffer.push_raw(&multicasts.bytes[start..end]);
                }
                start = cast.start;
            }
            end = cast.end;
        }
        if start != end {
            self.buffer.push_raw(&multicasts.bytes[start..end]);
        }
    }
}

impl Links {
    /// 同一批已经编码好的帧发给一名实体的全部观察者，结果和对每人调一次
    /// [`Links::send_frames`] 逐字节相同。
    ///
    /// Send one batch of encoded frames to all observers of an entity; byte for byte the same as
    /// one [`Links::send_frames`] each.
    pub(crate) fn multicast(&mut self, to: &mut Viewers, frames: &[u8]) {
        if frames.is_empty() {
            return;
        }
        if !self.worth_a_cast(to.len()) {
            self.send_frames_to_each(&to.ids, frames);
            return;
        }
        if to.roster != self.multicasts.roster {
            to.mask.clear();
            self.mask_of(&to.ids, &mut to.mask);
            to.roster = self.multicasts.roster;
        }
        self.record(frames);
        self.multicasts.masks.extend_from_slice(&to.mask);
    }

    /// 同 [`Self::multicast`]，发给一份临时的名单（编号升序、不重复）。
    ///
    /// As [`Self::multicast`], to a list made for this once (ids ascending, no duplicates).
    pub(crate) fn multicast_to(&mut self, to: &[PlayerId], frames: &[u8]) {
        debug_assert!(to.is_sorted_by(|a, b| a < b));
        if !self.worth_a_cast(to.len()) {
            for &id in to {
                self.send_frames(id, frames);
            }
            return;
        }
        self.record(frames);
        let mut masks = std::mem::take(&mut self.multicasts.masks);
        self.mask_of(to, &mut masks);
        self.multicasts.masks = masks;
    }

    /// 这么多收件人值得记成一条多播。只占一小部分时也逐个写：补齐时每条链路都要翻过每一条
    /// 多播。
    ///
    /// Whether this many receivers are worth a multicast entry. A small share of the links is
    /// written one by one too: every link steps over every entry when it catches up.
    fn worth_a_cast(&self, receivers: usize) -> bool {
        receivers >= LEAST_RECEIVERS
            && receivers * 4 >= self.links.len()
            && !self.posting()
            && self.absent.is_none()
    }

    /// 这些玩家（编号升序）的位图，接在 `masks` 后面。
    ///
    /// Append the bitmap of these players (ids ascending) to `masks`.
    fn mask_of<'i>(&self, ids: impl IntoIterator<Item = &'i PlayerId>, masks: &mut Vec<u64>) {
        let first = masks.len();
        masks.resize(first + self.multicasts.slots.div_ceil(64), 0);
        let mask = &mut masks[first..];
        let mut links = self.links.iter().peekable();
        for &id in ids {
            while links.next_if(|(linked, _)| **linked < id).is_some() {}
            if let Some((_, link)) = links.next_if(|(linked, _)| **linked == id) {
                mask[link.reader.slot / 64] |= 1 << (link.reader.slot % 64);
            }
        }
    }

    /// 记下一条多播的字节；它的位图由调用方紧接着写进 [`Multicasts::masks`]。
    ///
    /// Record a multicast's bytes; the caller writes its bitmap to [`Multicasts::masks`] next.
    fn record(&mut self, frames: &[u8]) {
        if self.multicasts.bytes.len() >= ARENA_LIMIT {
            self.settle_here();
        }
        let multicasts = &mut self.multicasts;
        let start = multicasts.bytes.len();
        multicasts.bytes.extend_from_slice(frames);
        multicasts.casts.push(Cast {
            start,
            end: multicasts.bytes.len(),
            mask: multicasts.masks.len(),
            words: multicasts.slots.div_ceil(64),
        });
    }

    /// 让每条链路都补齐，清空攒下的多播。链路多时分给 `workers`。
    ///
    /// Bring every link up to date and drop the gathered multicasts, sharing the links among
    /// `workers` when there are many.
    pub(crate) fn settle(&mut self, workers: Workers<'_>) {
        if self.multicasts.casts.is_empty() {
            return;
        }
        let multicasts = &self.multicasts;
        let mut links: Vec<&mut Link> = self.links.values_mut().collect();
        workers.share(&mut links, SHARED_LINKS, |links| {
            for link in links {
                link.catch_up(multicasts);
                link.reader.next = 0;
            }
        });
        let multicasts = &mut self.multicasts;
        multicasts.bytes.clear();
        multicasts.casts.clear();
        multicasts.masks.clear();
    }

    /// 只用当前线程的 [`Self::settle`]。 / [`Self::settle`] on the current thread only.
    pub(super) fn settle_here(&mut self) {
        self.settle(Workers::NONE);
    }
}

#[cfg(test)]
mod tests {
    use std::{
        collections::BTreeMap,
        sync::{Arc, Mutex},
    };

    use mc_bamboo_blocks::{entity::parallel::WorkerPool, random::LegacyRandom};
    use mc_bamboo_protocol::{
        packet::play::{EntityEvent, KeepAlive},
        text::Component,
    };

    use super::*;
    use crate::{
        inbound::PlayerSink,
        links::encode_frames,
        outgoing::{Outgoing, SharedFrames},
    };

    #[derive(Debug, Default, PartialEq)]
    struct Seen {
        batches: Vec<Vec<u8>>,
        closes: usize,
        refuses: bool,
    }

    #[derive(Clone, Default)]
    struct Sink(Arc<Mutex<Seen>>);

    impl PlayerSink for Sink {
        fn send(&mut self, frames: Outgoing) -> bool {
            let mut seen = self.0.lock().unwrap();
            if !seen.refuses {
                seen.batches.push(frames.to_raw_bytes());
            }
            !seen.refuses
        }

        fn close(&mut self) {
            self.0.lock().unwrap().closes += 1;
        }
    }

    /// 多播和逐个写，每名玩家收到的字节、分成几批、什么时候被关都一样：和单发、共用帧、
    /// 广播、实体事件、各人自己的出口、信箱、踢人、拒收、进出、拆合岛穿插在一起，观察者名单
    /// 也一直在变，链路多于一个位图字。
    ///
    /// Multicasts and one write per viewer give every player the same bytes in the same batches
    /// with the same closes, interleaved with single sends, shared frames, broadcasts, entity
    /// events, own outlets, the mailbox, kicks, refusals, joining, leaving and island splits and
    /// merges, while the viewer sets keep changing and the links need several bitmap words.
    #[test]
    fn multicasts_match_writing_each_viewer_separately() {
        let pool = WorkerPool::new("multicast", 4).unwrap();
        let mut gathered = 0;
        for seed in 1..=6 {
            let random = LegacyRandom::new(seed);
            let below = |bound: usize| random.next_int(bound as i32) as usize;
            let mut sides = [Links::default(), Links::default()];
            let mut sinks: [BTreeMap<PlayerId, Vec<Sink>>; 2] = Default::default();
            let mut crowds: Vec<Viewers> = (0..12).map(|_| Viewers::default()).collect();
            let mut away: Option<[Links; 2]> = None;
            for id in 1..=100 {
                for (links, sinks) in sides.iter_mut().zip(&mut sinks) {
                    let sink = Sink::default();
                    links.add(PlayerId(id), Box::new(sink.clone()));
                    sinks.entry(PlayerId(id)).or_default().push(sink);
                }
            }
            for step in 0..6000 {
                let id = PlayerId(1 + below(150) as i32);
                let frames: Vec<u8> = encode_frames(&KeepAlive { id: step });
                let frames = frames.repeat(1 + below(4));
                match below(100) {
                    0..=54 => {
                        let [direct, cast] = &mut sides;
                        let crowd = &mut crowds[below(12)];
                        for &viewer in crowd.iter() {
                            direct.send_frames(viewer, &frames);
                        }
                        if below(4) == 0 {
                            let list: Vec<PlayerId> = crowd.iter().copied().collect();
                            cast.multicast_to(&list, &frames);
                        } else {
                            cast.multicast(crowd, &frames);
                        }
                        gathered = gathered.max(cast.multicasts.casts.len());
                    }
                    55..=69 => {
                        let crowd = &mut crowds[below(12)];
                        match below(10) {
                            0 => crowd.clear(),
                            1..=4 => crowd.extend((1..=150).filter(|_| below(5) > 0).map(PlayerId)),
                            5..=7 => _ = crowd.insert(id),
                            _ => _ = crowd.remove(&id),
                        }
                    }
                    70..=76 => sides
                        .iter_mut()
                        .for_each(|links| links.send_frames(id, &frames)),
                    77 => {
                        let shared = Arc::new(SharedFrames::new(frames));
                        for links in &mut sides {
                            links.send_shared(id, Arc::clone(&shared));
                        }
                    }
                    78 => sides.iter_mut().for_each(|links| links.broadcast(&frames)),
                    79..=80 => {
                        let event = EntityEvent {
                            entity_id: id.0,
                            event: 3,
                        };
                        let crowd = &crowds[below(12)];
                        for links in &mut sides {
                            links.send_entity_event(crowd, Some(id), &event);
                        }
                    }
                    81..=82 => {
                        let one_in = 1 + below(9) as i32;
                        for links in &mut sides {
                            for mut outlet in links.outlets().unwrap() {
                                if outlet.id().0 % one_in == 0 {
                                    outlet.send_encoded(&frames);
                                }
                            }
                        }
                    }
                    83 => {
                        for links in &mut sides {
                            links.open_mailbox();
                            links.send_frames(id, &frames);
                        }
                        let [direct, cast] = &mut sides;
                        let crowd = &mut crowds[below(12)];
                        for &viewer in crowd.iter() {
                            direct.send_frames(viewer, &frames);
                        }
                        cast.multicast(crowd, &frames);
                        for links in &mut sides {
                            links.deliver_mailbox();
                        }
                    }
                    84 => {
                        for links in &mut sides {
                            links.kick(id, &Component::text("bye"));
                        }
                    }
                    85 if below(3) == 0 => {
                        for sinks in &sinks {
                            if let Some(sink) = sinks.get(&id).and_then(|sinks| sinks.last()) {
                                sink.0.lock().unwrap().refuses = true;
                            }
                        }
                    }
                    86..=88 => sides.iter_mut().for_each(|links| links.remove(id)),
                    89..=93 => {
                        let elsewhere = away
                            .as_ref()
                            .is_some_and(|away| away[0].links.contains_key(&id));
                        if !elsewhere {
                            for (links, sinks) in sides.iter_mut().zip(&mut sinks) {
                                let sink = Sink::default();
                                links.add(id, Box::new(sink.clone()));
                                sinks.entry(id).or_default().push(sink);
                            }
                        }
                    }
                    94 => match away.take() {
                        Some(others) => {
                            for (links, other) in sides.iter_mut().zip(others) {
                                links.absorb(other);
                            }
                        }
                        None => {
                            let going = (1..=150).filter(|_| below(3) == 0).map(PlayerId).collect();
                            away = Some(sides.each_mut().map(|links| links.split_off(&going)));
                        }
                    },
                    // 观察者跟着实体搬到另一个岛，位图不能沿用。
                    // Viewers move to the other island with their entity: no stale bitmap.
                    95..=96 => {
                        if let Some([direct, cast]) = &mut away {
                            let crowd = &mut crowds[below(12)];
                            for &viewer in crowd.iter() {
                                direct.send_frames(viewer, &frames);
                            }
                            cast.multicast(crowd, &frames);
                        }
                    }
                    97 => sides[1].settle(Workers::new(Some(&pool), 0)),
                    _ => {
                        let bytes = sides.each_mut().map(Links::flush);
                        assert_eq!(bytes[0], bytes[1]);
                        if let Some(away) = &mut away {
                            away.iter_mut().for_each(|links| _ = links.flush());
                        }
                        assert!(sides[1].multicasts.casts.is_empty());
                    }
                }
            }
            for links in sides.iter_mut().chain(away.iter_mut().flatten()) {
                links.flush();
            }
            let [direct, cast] = &sinks;
            assert_eq!(direct.len(), cast.len());
            for (id, sinks) in direct {
                for (direct, cast) in sinks.iter().zip(&cast[id]) {
                    let (direct, cast) = (direct.0.lock().unwrap(), cast.0.lock().unwrap());
                    assert!(*direct == *cast, "seed {seed}: player {} differs", id.0);
                }
            }
        }
        assert!(gathered > 20, "at most {gathered} multicasts at once");
    }
}
