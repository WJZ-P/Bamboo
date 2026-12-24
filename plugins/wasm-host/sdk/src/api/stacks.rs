//! 1.4 的给拿物品、掉落、战利品，和自定义窗口、商人窗口。
//! 1.4 giving and taking items, drops, loot, and custom and merchant windows.
use super::ok;
use crate::{DataTarget, ItemCopy, Location, Status, Uuid, Velocity, abi, bindings};

fn raw(item: Option<ItemCopy>) -> u64 {
    item.map_or(0, |item| item.0)
}

/// 窗口里的一格。 / One window slot.
#[derive(Clone, Copy)]
pub struct Slot {
    /// 物品，`None` 是空格。 / The stack, `None` when empty.
    pub item: Option<ItemCopy>,
    /// `SLOT_*`，缺省只读。 / `SLOT_*`, locked by default.
    pub rule: u8,
}
impl Slot {
    /// 空的只读格。 / An empty locked slot.
    pub const EMPTY: Self = Self {
        item: None,
        rule: abi::SLOT_LOCKED,
    };
    /// 只给看的物品，做按钮用。 / An item to look at, for buttons.
    pub fn button(item: ItemCopy) -> Self {
        Self {
            item: Some(item),
            rule: abi::SLOT_LOCKED,
        }
    }
}

/// 要打开的窗口。 / A window to open.
#[derive(Clone, Copy)]
pub struct Window<'a> {
    /// JSON 标题。 / JSON title.
    pub title: &'a str,
    /// `WINDOW_CHEST` 这一组；格数要对得上：箱子 9–54、漏斗 5、发射器 9、铁砧 3。
    /// One of the `WINDOW_CHEST` kinds with its slot count: chest 9-54, hopper 5, dispenser 9, anvil 3.
    pub kind: u8,
    /// `WINDOW_LOCK_INVENTORY`、`WINDOW_REPORT_INVENTORY`、`WINDOW_SETTLE_ON_CLOSE` 相加。带最后一个时，
    /// 关窗前 `window_item` 只是看，收和记账都放在 `WindowClose` 里。
    /// Sum of the `WINDOW_*` flag bits. With `WINDOW_SETTLE_ON_CLOSE`, `window_item` before the
    /// close is only a look; collect and record inside `WindowClose`.
    pub flags: u8,
    /// 各格。 / The slots.
    pub slots: &'a [Slot],
    /// 点击和关闭事件里带回来的值。 / Handed back in click and close events.
    pub user: u64,
}

/// 商人的一笔交易。 / One merchant offer.
#[derive(Clone, Copy)]
pub struct Trade {
    /// 第一种付款。 / First payment.
    pub first: ItemCopy,
    /// 第二种付款。 / Second payment.
    pub second: Option<ItemCopy>,
    /// 卖出的。 / Item sold.
    pub result: ItemCopy,
    /// 卖几次以后锁上。 / Trades before it locks.
    pub max_uses: i32,
    /// 每笔给的经验。 / Experience per trade.
    pub experience: i32,
}

/// 往玩家背包或方块容器里放，返回放不下的件数。`GIVE_ALL_OR_NOTHING` 放不下就一件不放，
/// `GIVE_DROP_REST` 放不下掉在脚边。
///
/// Put items into an inventory or block container, returning what did not fit.
/// `GIVE_ALL_OR_NOTHING` places all or none, `GIVE_DROP_REST` drops the rest at the feet.
pub fn give_item(target: DataTarget, item: ItemCopy, count: i32, flags: u8) -> Result<i32, Status> {
    ok(bindings::give_item(target, item.0, count, flags))
}
/// 按种类和组件拿走，返回拿到的件数。`TAKE_ALL_OR_NOTHING` 不够就一件不拿。
/// Take items matching kind and components, returning the number taken. With `TAKE_ALL_OR_NOTHING`
/// nothing is taken when there are too few.
pub fn take_items(
    target: DataTarget,
    sample: ItemCopy,
    count: i32,
    flags: u8,
) -> Result<i32, Status> {
    ok(bindings::take_items(target, sample.0, count, flags))
}
/// 有几件，还放得下几件。 / How many there are, and how many more fit.
pub fn count_items(target: DataTarget, sample: ItemCopy) -> Result<(i32, i32), Status> {
    ok(bindings::count_items(target, sample.0)).map(|found| (found.count, found.room))
}
/// 掉一件物品，返回掉落物；给了 `owner` 就只有他捡得起来。
/// Drop an item and return its entity; with `owner` only that player can pick it up.
pub fn drop_item(
    at: Location,
    item: ItemCopy,
    velocity: Option<Velocity>,
    owner: Option<Uuid>,
) -> Result<u64, Status> {
    ok(bindings::drop_item(at, item.0, velocity, owner))
}
/// 抽一次战利品表。`killer` 和 `tool` 没有就给 0 和 `None`；`seed` 为 0 时随机。
/// Roll a loot table. Pass 0 and `None` without a killer or tool; a zero `seed` is random.
pub fn roll_loot(
    table: &str,
    at: Location,
    killer: u64,
    tool: Option<ItemCopy>,
    seed: u64,
) -> Result<Vec<ItemCopy>, Status> {
    let items = ok(bindings::roll_loot(table, at, killer, raw(tool), seed))?;
    Ok(items.into_iter().map(ItemCopy).collect())
}

/// 事件里第 `index` 件，带完整组件；[`event_items`](super::event_items) 能用的事件和 `EntityDrops`、
/// `ContainerChange` 都行。
///
/// Item `index` of the event with all its components, wherever
/// [`event_items`](super::event_items) works and in `EntityDrops` and `ContainerChange`.
pub fn event_item_copy(index: u32) -> Result<ItemCopy, Status> {
    ok(bindings::event_item_copy(index)).map(ItemCopy)
}
/// 换掉事件的物品，可以变多，最多 64 件，组件照给的来。
/// Replace the event's items, up to 64 and more than before if you like, components included.
pub fn set_event_item_copies(items: &[ItemCopy]) -> Result<(), Status> {
    let items: Vec<_> = items.iter().map(|item| item.0).collect();
    ok(bindings::set_event_item_copies(&items))
}
/// `PrepareResult` 和 `CraftResult` 的第 `index` 个材料格。
/// Ingredient cell `index` of `PrepareResult` and `CraftResult`.
pub fn event_grid(index: u32) -> Result<ItemCopy, Status> {
    ok(bindings::event_grid(index)).map(ItemCopy)
}
/// 换掉 `PrepareResult` 和 `CraftResult` 的成品，`None` 清空。
/// Replace the result of `PrepareResult` and `CraftResult`, `None` to clear it.
pub fn set_event_result(item: Option<ItemCopy>) -> Result<(), Status> {
    ok(bindings::set_event_result(raw(item)))
}

/// 打开窗口，返回窗口编号。点击从 `WindowClick` 来，关掉从 `WindowClose` 来；点击回调里也能调，回调
/// 返回后换过去。
///
/// Open a window and return its number. Clicks arrive as `WindowClick`, closing as `WindowClose`.
/// Inside a click it opens once the callback returns.
pub fn open_window(player: u64, window: Window<'_>) -> Result<i32, Status> {
    let slots = window.slots.iter().map(|slot| bindings::WindowSlot {
        item: raw(slot.item),
        rule: slot.rule,
    });
    let spec = bindings::WindowSpec {
        title: window.title.to_owned(),
        kind: window.kind,
        flags: window.flags,
        slots: slots.collect(),
        user: window.user,
    };
    ok(bindings::open_window(player, &spec))
}
/// 自己窗口里的一格，关掉的回调里也还能读。
/// One slot of your own window, still readable in its close callback.
pub fn window_item(player: u64, window: i32, slot: i32) -> Result<ItemCopy, Status> {
    ok(bindings::window_item(player, window, slot)).map(ItemCopy)
}
/// 改几格，只发变了的，不闪。 / Change some slots; only those are sent, without flicker.
pub fn set_window_slots(player: u64, window: i32, slots: &[(i32, Slot)]) -> Result<(), Status> {
    let edits: Vec<_> = slots
        .iter()
        .map(|&(slot, value)| bindings::WindowEdit {
            slot,
            rule: value.rule,
            item: raw(value.item),
        })
        .collect();
    ok(bindings::set_window_slots(player, window, &edits))
}
/// 关窗口，`None` 是不管开着什么都关。返回之前，光标和合成格里的东西已经退回背包。
/// Close a window, `None` for whatever is open. By the time it returns the cursor and crafting grid
/// are back in the inventory.
pub fn close_window(player: u64, window: Option<i32>) -> Result<(), Status> {
    ok(bindings::close_window(player, window.unwrap_or(0)))
}
/// 打开商人窗口，成交走 `PlayerTrade`。付款物品连组件一起比。
/// Open a merchant window; trades go through `PlayerTrade`. Payments match by components too.
pub fn open_merchant(player: u64, title: &str, offers: &[Trade], user: u64) -> Result<i32, Status> {
    let offers: Vec<_> = offers
        .iter()
        .map(|offer| bindings::Offer {
            first: offer.first.0,
            second: raw(offer.second),
            result: offer.result.0,
            max_uses: offer.max_uses,
            experience: offer.experience,
        })
        .collect();
    ok(bindings::open_merchant(player, title, &offers, user))
}
