//! 各插件手里的区域和区块票的名单。回调里当场就要答得出「还在不在、是不是你的、还能不能再要」，
//! 所以名单不经主控；真正挂票、建区域表照旧由主控做。
//!
//! What each plugin holds in regions and chunk tickets. Callbacks need to know at once whether a
//! handle is live, whose it is and whether more may be had, so these lists skip the master, which
//! still places the tickets and builds the region table.
use mc_bamboo_core::DimId;
use mc_bamboo_nbt::Tag;
use mc_bamboo_plugin::{
    HookTable,
    abi::{self, Handle, Status},
    fail,
};
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::{Arc, Mutex, MutexGuard},
};

/// 一个插件同时最多圈这么多片。 / Regions one plugin may watch at a time.
pub(crate) const REGIONS: usize = 65_536;
/// 一个插件同时最多持有这么多张票。 / Tickets one plugin may hold at a time.
pub(crate) const TICKETS: usize = 1024;
/// 这些票一共最多盖住这么多个区块，重叠的各算各的。
/// Chunks those tickets may cover in all, overlaps counted each time.
pub(crate) const COVERED: u64 = 16_384;

/// 一张票盖住几个区块。 / Chunks covered by one ticket.
fn covered(ticket: &abi::ChunkTicket) -> u64 {
    let side = u64::from(ticket.radius.unsigned_abs()) * 2 + 1;
    side * side
}

#[derive(Default)]
struct Holdings {
    watches: BTreeSet<Handle>,
    serial: u32,
    /// 后一项为真的是 `when_loaded` 自己用的，不给插件看。
    /// True for those `when_loaded` uses itself, hidden from the plugin.
    tickets: BTreeMap<Handle, (abi::ChunkTicket, bool)>,
}

/// 存档里的一张票，记着是哪个插件的。 / One saved ticket with the ID of its plugin.
type Saved = (String, abi::ChunkTicket);

pub(crate) struct Shared {
    /// 有没有插件用得着区域表。没有时各岛一概不管。
    /// Whether any plugin needs the region table; islands ignore it otherwise.
    pub(crate) used: bool,
    pub(crate) board: Arc<super::Board>,
    holdings: Box<[Mutex<Holdings>]>,
    /// 存着票、这次没装上的插件的，原样写回去。
    /// Saved tickets of plugins not present this time, written back unchanged.
    absent: Mutex<Vec<Saved>>,
    /// 存过这份文件，票都没了也要写一次空的。
    /// The file exists, so it is rewritten even once no ticket is left.
    saved: std::sync::atomic::AtomicBool,
}

impl Shared {
    pub(crate) fn new(hooks: &HookTable, directory: Option<std::path::PathBuf>) -> Self {
        Self {
            used: hooks.listens(abi::REGION_CROSS) || !hooks.scoped_hooks().is_empty(),
            board: Arc::new(super::Board::new(directory)),
            holdings: hooks.plugins().iter().map(|_| Mutex::default()).collect(),
            absent: Mutex::default(),
            saved: Default::default(),
        }
    }

    fn of(&self, plugin: usize) -> Result<MutexGuard<'_, Holdings>, Status> {
        let holdings = self.holdings.get(plugin).ok_or(Status::NOT_OWNED)?;
        Ok(holdings.lock().unwrap_or_else(|p| p.into_inner()))
    }

    /// 编一个区域句柄。 / A new region handle.
    pub(super) fn watch(&self, plugin: usize) -> Result<Handle, Status> {
        let mut holdings = self.of(plugin)?;
        if holdings.watches.len() >= REGIONS {
            return Err(fail!(
                REFUSED,
                "this plugin already watches {REGIONS} regions"
            ));
        }
        holdings.serial = holdings.serial.checked_add(1).ok_or(Status::REFUSED)?;
        let owner = u32::try_from(plugin + 1).map_err(|_| Status::REFUSED)?;
        let handle = u64::from(owner) << 32 | u64::from(holdings.serial);
        holdings.watches.insert(handle);
        Ok(handle)
    }

    /// 别人的 `NOT_OWNED`，撤过的 `NOT_FOUND`。
    /// `NOT_OWNED` for another plugin's, `NOT_FOUND` for one already gone.
    pub(super) fn unwatch(&self, plugin: usize, region: Handle) -> Result<(), Status> {
        if region >> 32 != plugin as u64 + 1 {
            return Err(fail!(
                NOT_OWNED,
                "region {region} belongs to another plugin"
            ));
        }
        let gone = self.of(plugin)?.watches.remove(&region);
        gone.then_some(())
            .ok_or_else(|| fail!(NOT_FOUND, "region {region} is gone already"))
    }

    /// 停用的插件，区域已经由主控撤了。 / A disabled plugin whose regions the master has removed.
    pub(crate) fn forget_watches(&self, plugin: usize) {
        if let Ok(mut holdings) = self.of(plugin) {
            holdings.watches.clear();
        }
    }

    /// 记下一张票；`limited` 时超过上限就 `REFUSED`。
    /// Record a ticket, `REFUSED` past the limits when `limited`.
    pub(crate) fn hold(
        &self,
        plugin: usize,
        ticket: abi::ChunkTicket,
        hidden: bool,
        limited: bool,
    ) -> Result<(), Status> {
        let mut holdings = self.of(plugin)?;
        if limited {
            let all = holdings.tickets.values().map(|(held, _)| covered(held));
            if holdings.tickets.len() >= TICKETS || all.sum::<u64>() + covered(&ticket) > COVERED {
                return Err(fail!(
                    REFUSED,
                    "a plugin may hold {TICKETS} tickets over {COVERED} chunks in all"
                ));
            }
        }
        holdings.tickets.insert(ticket.ticket, (ticket, hidden));
        Ok(())
    }

    /// 放掉一张。 / Let one go.
    pub(crate) fn release(&self, ticket: Handle) {
        let owner = (ticket >> 32) as usize;
        if let Some(plugin) = owner.checked_sub(1)
            && let Ok(mut holdings) = self.of(plugin)
        {
            holdings.tickets.remove(&ticket);
        }
    }

    pub(super) fn tickets(&self, plugin: usize) -> Result<Vec<abi::ChunkTicket>, Status> {
        let holdings = self.of(plugin)?;
        let shown = holdings.tickets.values().filter(|(_, hidden)| !hidden);
        Ok(shown.map(|(ticket, _)| *ticket).collect())
    }

    /// 读回存档里的票，返回这次要挂上的。没装上的插件的先留着。
    /// Take saved tickets back and return those to place; the rest wait for their plugins.
    pub(crate) fn restore(&self, hooks: &HookTable, tag: &Tag) -> Vec<abi::ChunkTicket> {
        self.saved.store(true, std::sync::atomic::Ordering::Relaxed);
        let mut place = Vec::new();
        for (id, mut ticket) in decode(tag) {
            let owner = hooks.plugins().iter().position(|p| p.id() == id);
            match owner.and_then(|plugin| Some((plugin, hooks.next_ticket(plugin)?))) {
                Some((plugin, handle)) => {
                    ticket.ticket = handle;
                    if self.hold(plugin, ticket, false, false).is_ok() {
                        place.push(ticket);
                    }
                }
                None => self.absent.lock().unwrap().push((id, ticket)),
            }
        }
        place
    }

    /// 要写进存档的，没有文件也没有票时是 `None`。
    /// What to save, `None` without a file and without tickets.
    pub(crate) fn save(&self, hooks: &HookTable) -> Option<Tag> {
        let mut all: Vec<Saved> = self.absent.lock().unwrap().clone();
        for (index, plugin) in hooks.plugins().iter().enumerate() {
            let held = self.tickets(index).unwrap_or_default().into_iter();
            all.extend(
                held.filter(|ticket| ticket.persist != 0)
                    .map(|ticket| (plugin.id().to_owned(), ticket)),
            );
        }
        let known = &self.saved;
        if all.is_empty() && !known.load(std::sync::atomic::Ordering::Relaxed) {
            return None;
        }
        known.store(true, std::sync::atomic::Ordering::Relaxed);
        Some(encode(&all))
    }
}

fn encode(all: &[Saved]) -> Tag {
    let tickets = all.iter().filter_map(|(id, ticket)| {
        let dim = DimId::from_index(usize::try_from(ticket.dimension).ok()?)?;
        Some(Tag::Compound(vec![
            ("plugin".into(), Tag::String(id.clone())),
            ("dimension".into(), Tag::String(dim.key().into())),
            ("x".into(), Tag::Int(ticket.x)),
            ("z".into(), Tag::Int(ticket.z)),
            ("radius".into(), Tag::Int(ticket.radius)),
            ("level".into(), Tag::Byte(ticket.level as i8)),
        ]))
    });
    Tag::Compound(vec![("tickets".into(), Tag::List(tickets.collect()))])
}

fn field<'a>(tag: &'a Tag, key: &str) -> Option<&'a Tag> {
    let Tag::Compound(entries) = tag else {
        return None;
    };
    entries
        .iter()
        .find(|(name, _)| name == key)
        .map(|(_, value)| value)
}

/// 看不懂的条目跳过。 / Entries that make no sense are skipped.
fn decode(tag: &Tag) -> Vec<Saved> {
    let Some(Tag::List(rows)) = field(tag, "tickets") else {
        return Vec::new();
    };
    let read = |row: &Tag| {
        let text = |name| match field(row, name) {
            Some(Tag::String(text)) => Some(text.clone()),
            _ => None,
        };
        let number = |name| match field(row, name) {
            Some(&Tag::Int(value)) => Some(value),
            Some(&Tag::Byte(value)) => Some(value.into()),
            _ => None,
        };
        let edge = -1_875_000..1_875_000;
        let place = |name| number(name).filter(|value| edge.contains(value));
        Some((
            text("plugin")?,
            abi::ChunkTicket {
                dimension: DimId::from_key(&text("dimension")?)?.index() as u64,
                x: place("x")?,
                z: place("z")?,
                radius: number("radius").filter(|radius| (0..=32).contains(radius))?,
                level: u8::try_from(number("level")?)
                    .ok()
                    .filter(|&level| level <= abi::TICKET_ENTITIES)?,
                persist: 1,
                ..Default::default()
            },
        ))
    };
    rows.iter().filter_map(read).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shared() -> (HookTable, Shared) {
        let hooks = mc_bamboo_plugin::noop();
        let shared = Shared::new(&hooks, None);
        (hooks, shared)
    }

    fn ticket(handle: Handle, radius: i32, persist: u8) -> abi::ChunkTicket {
        abi::ChunkTicket {
            ticket: handle,
            dimension: 1,
            x: -4,
            z: 9,
            radius,
            level: abi::TICKET_BLOCKS,
            persist,
            ..Default::default()
        }
    }

    #[test]
    fn handles_belong_to_one_plugin_and_die_once() {
        let (_, shared) = shared();
        let region = shared.watch(0).unwrap();
        assert_eq!(shared.unwatch(1, region), Err(Status::NOT_OWNED));
        assert_eq!(shared.unwatch(0, region), Ok(()));
        assert_eq!(shared.unwatch(0, region), Err(Status::NOT_FOUND));
        assert_ne!(shared.watch(0).unwrap(), region);
        assert_eq!(shared.watch(7), Err(Status::NOT_OWNED));
    }

    #[test]
    fn tickets_run_out_by_number_and_by_area() {
        let (_, shared) = shared();
        for handle in 0..TICKETS as u64 {
            let held = shared.hold(0, ticket(1 << 32 | handle, 0, 0), false, true);
            assert_eq!(held, Ok(()));
        }
        let one_more = ticket(1 << 32 | 5000, 0, 0);
        assert_eq!(shared.hold(0, one_more, false, true), Err(Status::REFUSED));
        shared.release(1 << 32);
        assert_eq!(shared.hold(0, one_more, false, true), Ok(()));
        for handle in 0..=TICKETS as u64 {
            shared.release(1 << 32 | handle);
        }
        // 最大的一张 4,225 块，放得下三张。 / The largest covers 4,225 chunks, so three fit.
        let wide = |n: u64| shared.hold(0, ticket(1 << 32 | (9000 + n), 32, 0), true, true);
        assert_eq!([wide(0), wide(1), wide(2)], [Ok(()); 3]);
        assert_eq!(wide(3), Err(Status::REFUSED));
        // 内部用的不给看，算进上限。 / Internal ones count towards the limit without being listed.
        assert_eq!(shared.tickets(0).unwrap().len(), 1);
    }

    #[test]
    fn saved_tickets_come_back_and_wait_for_missing_plugins() {
        let (hooks, first) = shared();
        assert_eq!(first.save(&hooks), None);
        first
            .hold(0, ticket(1 << 32 | 1, 3, 1), false, true)
            .unwrap();
        first
            .hold(0, ticket(1 << 32 | 2, 5, 0), false, true)
            .unwrap();
        let elsewhere = ("gone".to_owned(), ticket(0, 7, 1));
        first.absent.lock().unwrap().push(elsewhere.clone());
        let tag = first.save(&hooks).unwrap();

        let (hooks, second) = shared();
        let [placed] = second.restore(&hooks, &tag)[..] else {
            panic!("one ticket belongs to a loaded plugin")
        };
        let listed = second.tickets(0).unwrap();
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].ticket, placed.ticket);
        assert_eq!((placed.radius, placed.level), (3, abi::TICKET_BLOCKS));
        assert_eq!((placed.x, placed.z, placed.dimension), (-4, 9, 1));
        let absent = second.absent.lock().unwrap().clone();
        assert_eq!(absent.len(), 1);
        assert_eq!((&absent[0].0, absent[0].1.radius), (&elsewhere.0, 7));
        // 放掉以后存的就只剩没装上的那个的。 / Once released only the absent plugin's remains.
        second.release(placed.ticket);
        let rest = decode(&second.save(&hooks).unwrap());
        assert_eq!(rest.len(), 1);
        assert_eq!(rest[0].0, "gone");

        let broken = Tag::Compound(vec![(
            "tickets".into(),
            Tag::List(vec![Tag::Int(3), Tag::Compound(vec![])]),
        )]);
        assert!(second.restore(&hooks, &broken).is_empty());
    }
}
