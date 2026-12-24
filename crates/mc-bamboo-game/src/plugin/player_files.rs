//! 不在线的人的存档，`open_player` 打开的那些。主控的一半在 `world/plugin/player_files.rs`。
//!
//! 同一个人只有一份，放在这里由各岛和主控共用一把锁。他进服时主控把改过的这一份交给他，句柄从
//! 此指着在线的他；没进服就等插件关、插件停用或者关服，那时交给写玩家文件的那条路。所以任何时候
//! 都只有一份是新的，也不会有谁读到旧的。
//!
//! Saves of players who are offline, as opened by `open_player`. The master's half is in
//! `world/plugin/player_files.rs`.
//!
//! There is one copy per person, kept here under a lock shared by the islands and the master. When
//! they join the master hands them the edited copy and the handle stands for the online player from
//! then on. Otherwise it waits until the plugin closes it, is disabled or the server stops, and then
//! takes the usual way of writing player files. So exactly one copy is current at any time and no
//! one reads an old one.
use super::{Call, abi, fail, handle, players::save};
use crate::inventory::{Inventory, menu_slot};
use mc_bamboo_core::DimId;
use mc_bamboo_plugin::{
    Receipt,
    abi::{DataTarget, Handle, Status},
};
use mc_bamboo_protocol::{components::archive::slots::SlottedItem, item::ItemStack};
use mc_bamboo_storage::player_data::PlayerData;
use std::{
    collections::BTreeMap,
    sync::{
        Arc, Mutex, MutexGuard, PoisonError,
        atomic::{AtomicBool, Ordering},
    },
};
use uuid::Uuid;

/// 一个插件同时最多开着这么多份。 / Saves one plugin may have open at once.
pub(crate) const OPEN: usize = 256;

pub(crate) struct Asked {
    pub(crate) file: Handle,
    pub(crate) person: Uuid,
    pub(crate) receipt: Receipt,
}

enum State {
    /// 主控还在读。 / The master is still reading it.
    Opening,
    Open(Saved),
    /// 关了，等主控写。 / Closed, for the master to write.
    Closed(Box<PlayerData>),
    /// 他进服了，或者打开时就在线。 / They joined, or were online when it was opened.
    Online,
}

struct File {
    person: Uuid,
    state: State,
}

/// 开着的一份。 / An open save.
pub(super) struct Saved {
    pub(super) data: Box<PlayerData>,
    changed: bool,
}

#[derive(Default)]
struct Books {
    files: BTreeMap<Handle, File>,
    asked: Vec<Asked>,
    serial: u32,
}

#[derive(Default)]
pub(crate) struct Files {
    /// 有人开过才用得着锁。 / The lock only matters once something was opened.
    used: AtomicBool,
    books: Mutex<Books>,
}

fn owner(file: Handle) -> usize {
    ((file >> 32) as usize).wrapping_sub(1)
}

#[cold]
fn unknown() -> Status {
    fail!(NOT_FOUND, "this save is not open")
}

impl Files {
    fn books(&self) -> MutexGuard<'_, Books> {
        self.books.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn ask(&self, person: Uuid, receipt: Receipt, online: bool) -> Result<(), Status> {
        let plugin = receipt.plugin();
        let mut books = self.books();
        let taken = books.files.values().any(|file| {
            file.person == person && matches!(file.state, State::Opening | State::Open(_))
        });
        // 在线的人谁都能打开，本来就只有他自己那一份。
        // Anyone may open an online player, whose data exists only once anyway.
        if taken && !online {
            return Err(fail!(BUSY, "this player's save is already open"));
        }
        let first = (plugin as u64 + 1) << 32;
        if books.files.range(first..first + (1 << 32)).count() >= OPEN {
            return Err(fail!(REFUSED, "a plugin may have {OPEN} saves open"));
        }
        books.serial = books.serial.wrapping_add(1);
        let file = first | u64::from(books.serial);
        let state = State::Opening;
        books.files.insert(file, File { person, state });
        books.asked.push(Asked {
            file,
            person,
            receipt,
        });
        self.used.store(true, Ordering::Release);
        Ok(())
    }

    fn close(&self, plugin: usize, file: Handle, keep: bool) -> Result<(), Status> {
        let mut books = self.books();
        let usable = |open: &&mut File| matches!(open.state, State::Open(_) | State::Online);
        let open = books.files.get_mut(&file).filter(usable);
        let open = open.filter(|_| owner(file) == plugin).ok_or_else(unknown)?;
        match std::mem::replace(&mut open.state, State::Online) {
            State::Open(saved) if keep && saved.changed => open.state = State::Closed(saved.data),
            _ => {
                books.files.remove(&file);
            }
        }
        Ok(())
    }

    /// 是不是调用的人打开的由 [`Call::saved_player`] 查，读写都先过那里。
    /// Whether the caller opened it is for [`Call::saved_player`], which every access passes first.
    fn with<T>(
        &self,
        file: Handle,
        work: impl FnOnce(&mut Saved) -> Result<T, Status>,
    ) -> Result<T, Status> {
        match self.books().files.get_mut(&file) {
            Some(File {
                state: State::Open(saved),
                ..
            }) => work(saved),
            // 这一瞬间他刚好进服。 / They joined just now.
            Some(File {
                state: State::Online,
                ..
            }) => Err(fail!(BUSY, "this player is joining right now")),
            _ => Err(unknown()),
        }
    }

    pub(super) fn read<T>(
        &self,
        file: Handle,
        work: impl FnOnce(&PlayerData) -> Result<T, Status>,
    ) -> Result<T, Status> {
        self.with(file, |saved| work(&saved.data))
    }

    pub(super) fn edit<T>(
        &self,
        file: Handle,
        work: impl FnOnce(&mut PlayerData) -> Result<T, Status>,
    ) -> Result<T, Status> {
        self.with(file, |saved| {
            let done = work(&mut saved.data)?;
            saved.changed = true;
            Ok(done)
        })
    }

    pub(crate) fn used(&self) -> bool {
        self.used.load(Ordering::Acquire)
    }

    pub(crate) fn take_asked(&self) -> Vec<Asked> {
        std::mem::take(&mut self.books().asked)
    }

    /// 读好了。 / It has been read.
    pub(crate) fn opened(&self, file: Handle, data: Box<PlayerData>) {
        if let Some(open) = self.books().files.get_mut(&file) {
            open.state = State::Open(Saved {
                data,
                changed: false,
            });
        }
    }

    /// 他在线。 / They are online.
    pub(crate) fn online(&self, file: Handle) {
        if let Some(open) = self.books().files.get_mut(&file) {
            open.state = State::Online;
        }
    }

    pub(crate) fn forget(&self, file: Handle) {
        self.books().files.remove(&file);
    }

    /// 别处已经打开了这个人的。 / Someone else has this person's save open.
    pub(crate) fn is_open(&self, person: Uuid) -> bool {
        let books = self.books();
        let mut files = books.files.values();
        files.any(|file| file.person == person && matches!(file.state, State::Open(_)))
    }

    /// 他进服了：改过的、关了还没写的，都交给他。 / They join and get whatever was edited or not
    /// yet written.
    pub(crate) fn hand_back(&self, person: Uuid) -> Option<Box<PlayerData>> {
        let mut books = self.books();
        let mut latest = None;
        books.files.retain(|_, file| {
            if file.person != person || matches!(file.state, State::Opening) {
                return true;
            }
            match std::mem::replace(&mut file.state, State::Online) {
                State::Open(saved) if saved.changed => latest = Some(saved.data),
                State::Closed(data) => {
                    latest.get_or_insert(data);
                    return false;
                }
                _ => {}
            }
            true
        });
        latest
    }

    /// 要写回去的：关了的，和 `ended` 的插件没关的。
    /// What is to be written: closed saves, and those left open by plugins that `ended`.
    pub(crate) fn take_closed(
        &self,
        ended: impl Fn(usize) -> bool,
    ) -> Vec<(Uuid, Box<PlayerData>)> {
        let mut write = Vec::new();
        self.books().files.retain(|&handle, file| {
            let ended = ended(owner(handle));
            if !ended && !matches!(file.state, State::Closed(_)) {
                return true;
            }
            match std::mem::replace(&mut file.state, State::Online) {
                State::Closed(data) => write.push((file.person, data)),
                State::Open(saved) if saved.changed => write.push((file.person, saved.data)),
                _ => {}
            }
            false
        });
        write
    }
}

impl Call<'_, '_> {
    pub(super) fn open_file(&mut self, uuid: abi::Uuid, receipt: Receipt) -> Result<(), Status> {
        let person = Uuid::from_u64_pair(uuid.high, uuid.low);
        let session = self.session()?;
        let online = session.roster.id_of(person).is_some();
        session.files.ask(person, receipt, online)
    }

    pub(super) fn close_file(
        &mut self,
        plugin: usize,
        file: Handle,
        keep: bool,
    ) -> Result<(), Status> {
        self.session()?.files.close(plugin, file, keep)
    }

    /// 离线存档的目标，只认调用的插件自己打开的。他已经在线时把目标换成他本人，返回 `None`，照在线的办。
    /// A saved player's target, for the plugin that opened it only. Once they are online it becomes the player and the answer is
    /// `None`, to be treated as any online player.
    pub(super) fn saved_player(
        &self,
        target: &mut DataTarget,
    ) -> Result<Option<Arc<super::Session>>, Status> {
        if target.kind != abi::DATA_PLAYER_FILE {
            return Ok(None);
        }
        // 高 32 位就是谁打开的，不是自己的和没开着一样。
        // The high 32 bits tell who opened it; someone else's is as good as not open.
        if mc_bamboo_plugin::caller() != Some(owner(target.owner)) {
            return Err(unknown());
        }
        let session = self.session()?;
        let person = match session.files.books().files.get(&target.owner) {
            Some(File {
                state: State::Open(_),
                ..
            }) => None,
            Some(File {
                state: State::Online,
                person,
            }) => Some(*person),
            _ => return Err(unknown()),
        };
        let Some(person) = person else {
            return Ok(Some(session.clone()));
        };
        let player = session.roster.id_of(person).ok_or_else(|| {
            fail!(
                GONE,
                "this player joined and left again; open the save anew"
            )
        })?;
        *target = DataTarget::player(handle(player));
        Ok(None)
    }

    /// 收玩家句柄的函数也收存档句柄；存档句柄的高 32 位不是 0，玩家的一定是。
    /// Functions taking a player's handle take a save's too, told apart by the high 32 bits, which
    /// are zero for players only.
    pub(super) fn saved_or_player(
        &self,
        player: &mut Handle,
    ) -> Result<Option<Arc<super::Session>>, Status> {
        if *player >> 32 == 0 {
            return Ok(None);
        }
        let mut target = DataTarget::player_file(*player);
        let session = self.saved_player(&mut target)?;
        *player = target.owner;
        Ok(session)
    }
}

/// 存档里的背包，排成在线时的样子。 / The saved inventory laid out as it is online.
pub(super) fn inventory(data: &PlayerData) -> Inventory {
    let mut inventory = Inventory::default();
    save::fill_inventory(&mut inventory, data);
    inventory
}

pub(super) fn store_inventory(data: &mut PlayerData, inventory: &Inventory) {
    let slots = &inventory.slots;
    let filled = |disk: &usize| !slots[menu_slot(*disk)].is_empty();
    let item = |disk: usize| SlottedItem {
        slot: disk as i32,
        stack: slots[menu_slot(disk)].clone(),
    };
    data.inventory = (0..36).filter(filled).map(item).collect();
    let worn = &mut data.equipment;
    let cells = [
        (5, &mut worn.head),
        (6, &mut worn.chest),
        (7, &mut worn.legs),
        (8, &mut worn.feet),
        (45, &mut worn.offhand),
    ];
    for (menu, stack) in cells {
        stack.clone_from(&slots[menu]);
    }
}

/// 末影箱从 200 号起，和 `/item` 一样。 / The ender chest starts at 200, as for `/item`.
const ENDER_CHEST: std::ops::Range<i32> = 200..227;

pub(super) fn slot(data: &PlayerData, slot: i32) -> Result<ItemStack, Status> {
    if ENDER_CHEST.contains(&slot) {
        let slot = slot - ENDER_CHEST.start;
        let found = data.ender_items.iter().find(|item| item.slot == slot);
        return Ok(found.map_or_else(ItemStack::empty, |item| item.stack.clone()));
    }
    let inventory = inventory(data);
    let index = super::slot_of(i32::from(inventory.selected), slot)?;
    Ok(inventory.slots[index].clone())
}

pub(super) fn set_slot(data: &mut PlayerData, slot: i32, item: &ItemStack) -> Result<(), Status> {
    if ENDER_CHEST.contains(&slot) {
        let slot = slot - ENDER_CHEST.start;
        data.ender_items.retain(|item| item.slot != slot);
        if !item.is_empty() {
            let stack = item.clone();
            data.ender_items.push(SlottedItem { slot, stack });
            data.ender_items.sort_unstable_by_key(|item| item.slot);
        }
        return Ok(());
    }
    let mut inventory = inventory(data);
    let index = super::slot_of(i32::from(inventory.selected), slot)?;
    inventory.slots[index].clone_from(item);
    store_inventory(data, &inventory);
    Ok(())
}

pub(super) fn dead(data: &PlayerData) -> bool {
    data.health <= 0.0
}

/// 下次进服落在这里。骑着的东西跟着走，不然进服时又被带回它那里；床、坠落和冲劲都不算数了。
/// They join here next time. What they ride comes along, or joining would put them back on it over
/// there. The bed, the fall and the momentum no longer count.
pub(crate) fn move_to(data: &mut PlayerData, dim: DimId, at: [f64; 3], angles: [f32; 2]) {
    data.dimension = dim.key().to_owned();
    data.position = at;
    data.rotation = angles;
    data.unread.dimension = false;
    data.unread.position = false;
    data.unread.rotation = false;
    data.motion = [0.0; 3];
    data.fall_distance = 0.0;
    data.sleeping_pos = None;
    data.sleep_timer = 0;
    if let Some(mc_bamboo_nbt::Tag::Compound(root)) = &mut data.root_vehicle {
        for (key, vehicle) in root {
            if key == "Entity" {
                move_vehicle(vehicle, at);
            }
        }
    }
}

fn move_vehicle(vehicle: &mut mc_bamboo_nbt::Tag, at: [f64; 3]) {
    use mc_bamboo_nbt::Tag;
    let Tag::Compound(keys) = vehicle else { return };
    for (key, value) in keys {
        match (key.as_str(), value) {
            ("Pos", value) => *value = Tag::List(at.map(Tag::Double).into()),
            ("Motion", value) => *value = Tag::List([0.0; 3].map(Tag::Double).into()),
            ("Passengers", Tag::List(riders)) => {
                riders.iter_mut().for_each(|rider| move_vehicle(rider, at));
            }
            _ => {}
        }
    }
}
