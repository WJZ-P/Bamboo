//! 1.4 的给拿物品、掉落、冷却、战利品，和自定义窗口、商人窗口。
//! 1.4 giving and taking items, drops, cooldowns, loot, and custom and merchant windows.
use crate::{
    Api, ItemCopy, Status,
    abi::{self, DataTarget, Handle, Uuid},
    context::{list, name, optional, read, result, rows},
};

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
    fn raw(self) -> Handle {
        self.item.map_or(0, |item| item.0)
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
    /// 关窗前 `window_item` 只是看，崩服后读过的照样还给玩家，收和记账都放在 `WindowClose` 里。
    /// Sum of the `WINDOW_*` flag bits. With `WINDOW_SETTLE_ON_CLOSE`, `window_item` before the
    /// close is only a look and a crash still returns what was read; collect and record inside
    /// `WindowClose`.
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

impl Api {
    /// 往玩家背包或方块容器里放，返回放不下的件数。`GIVE_ALL_OR_NOTHING` 放不下就一件不放，
    /// `GIVE_DROP_REST` 放不下掉在脚边。
    ///
    /// Put items into an inventory or block container, returning what did not fit.
    /// `GIVE_ALL_OR_NOTHING` places all or none, `GIVE_DROP_REST` drops the rest at the feet.
    pub fn give_item(
        self,
        target: DataTarget,
        item: ItemCopy,
        count: i32,
        flags: u8,
    ) -> Result<i32, Status> {
        let f = self.0.give_item.ok_or(Status::TOO_OLD)?;
        read(|out| unsafe { f(target, item.0, count, flags, out) })
    }
    /// 按种类和组件拿走，返回拿到的件数。`TAKE_ALL_OR_NOTHING` 不够就一件不拿。
    /// Take items matching kind and components, returning the number taken. With
    /// `TAKE_ALL_OR_NOTHING` nothing is taken when there are too few.
    pub fn take_items(
        self,
        target: DataTarget,
        sample: ItemCopy,
        count: i32,
        flags: u8,
    ) -> Result<i32, Status> {
        let f = self.0.take_items.ok_or(Status::TOO_OLD)?;
        read(|out| unsafe { f(target, sample.0, count, flags, out) })
    }
    /// 有几件，还放得下几件。 / How many there are, and how many more fit.
    pub fn count_items(self, target: DataTarget, sample: ItemCopy) -> Result<(i32, i32), Status> {
        let f = self.0.count_items.ok_or(Status::TOO_OLD)?;
        let mut room = 0;
        let count = read(|out| unsafe { f(target, sample.0, out, &mut room) })?;
        Ok((count, room))
    }
    /// 掉一件物品，返回掉落物；给了 `owner` 就只有他捡得起来。
    /// Drop an item and return its entity; with `owner` only that player can pick it up.
    pub fn drop_item(
        self,
        at: abi::Location,
        item: ItemCopy,
        velocity: Option<abi::Velocity>,
        owner: Option<Uuid>,
    ) -> Result<Handle, Status> {
        let f = self.0.drop_item.ok_or(Status::TOO_OLD)?;
        read(|out| unsafe { f(at, item.0, optional(&velocity), optional(&owner), out) })
    }
    /// 设置一组物品的冷却，0 清掉；组名缺省就是物品的注册名。
    /// Set a cooldown group, zero to clear it; by default the group is the item's registry name.
    pub fn set_cooldown(self, player: Handle, group: &str, ticks: i32) -> Result<(), Status> {
        let f = self.0.set_cooldown.ok_or(Status::TOO_OLD)?;
        result(unsafe { f(player, abi::Str::borrowed(group), ticks) })
    }
    /// 还剩几刻冷却，没有是 0。 / Ticks of cooldown left, zero without one.
    pub fn cooldown(self, player: Handle, group: &str) -> Result<i32, Status> {
        let f = self.0.cooldown.ok_or(Status::TOO_OLD)?;
        read(|out| unsafe { f(player, abi::Str::borrowed(group), out) })
    }
    /// 按官方公式给经验点，负数是扣，照发 `ExperienceChange`。
    /// Give experience points by the vanilla rules, negative to take, asking `ExperienceChange`.
    pub fn give_experience(self, player: Handle, points: i32) -> Result<(), Status> {
        let f = self.0.give_experience.ok_or(Status::TOO_OLD)?;
        result(unsafe { f(player, points) })
    }
    /// 磨损一格里的物品，算耐久附魔、照发事件；槽号同 [`Self::copy_slot`]。
    /// Wear the item in a slot, honoring Unbreaking and asking events; numbered as in
    /// [`Self::copy_slot`].
    pub fn damage_item(self, player: Handle, slot: i32, amount: i32) -> Result<(), Status> {
        let f = self.0.damage_item.ok_or(Status::TOO_OLD)?;
        result(unsafe { f(player, slot, amount) })
    }
    /// 抽一次战利品表。`killer` 和 `tool` 没有就给 0 和 `None`；`seed` 为 0 时随机。
    /// Roll a loot table. Pass 0 and `None` without a killer or tool; a zero `seed` is random.
    pub fn roll_loot(
        self,
        table: &str,
        at: abi::Location,
        killer: Handle,
        tool: Option<ItemCopy>,
        seed: u64,
    ) -> Result<Vec<ItemCopy>, Status> {
        let f = self.0.roll_loot.ok_or(Status::TOO_OLD)?;
        let (table, tool) = (abi::Str::borrowed(table), tool.map_or(0, |item| item.0));
        let items =
            rows(|out, n, count| unsafe { f(table, at, killer, tool, seed, out, n, count) })?;
        Ok(items.into_iter().map(ItemCopy).collect())
    }
}

/// 事件里的物品。修改在监听器正常返回后生效。 / Items of events; edits commit when the listener returns.
impl Api {
    /// 事件里第 `index` 件，带完整组件；[`Self::event_items`] 能用的事件和 `EntityDrops`、
    /// `ContainerChange` 都行。
    ///
    /// Item `index` of the event with all its components, wherever [`Self::event_items`] works and
    /// in `EntityDrops` and `ContainerChange`.
    pub fn event_item_copy(self, index: u32) -> Result<ItemCopy, Status> {
        let f = self.0.event_item_copy.ok_or(Status::TOO_OLD)?;
        read(|out| unsafe { f(index, out) }).map(ItemCopy)
    }
    /// 换掉事件的物品，可以变多，最多 64 件，组件照给的来。
    /// Replace the event's items, up to 64 and more than before if you like, components included.
    pub fn set_event_item_copies(self, items: &[ItemCopy]) -> Result<(), Status> {
        let f = self.0.set_event_item_copies.ok_or(Status::TOO_OLD)?;
        let items: Vec<_> = items.iter().map(|item| item.0).collect();
        let (ptr, count) = list(&items)?;
        result(unsafe { f(ptr, count) })
    }
    /// `PrepareResult` 和 `CraftResult` 的第 `index` 个材料格。
    /// Ingredient cell `index` of `PrepareResult` and `CraftResult`.
    pub fn event_grid(self, index: u32) -> Result<ItemCopy, Status> {
        let f = self.0.event_grid.ok_or(Status::TOO_OLD)?;
        read(|out| unsafe { f(index, out) }).map(ItemCopy)
    }
    /// 换掉 `PrepareResult` 和 `CraftResult` 的成品，`None` 清空。
    /// Replace the result of `PrepareResult` and `CraftResult`, `None` to clear it.
    pub fn set_event_result(self, item: Option<ItemCopy>) -> Result<(), Status> {
        let f = self.0.set_event_result.ok_or(Status::TOO_OLD)?;
        result(unsafe { f(item.map_or(0, |item| item.0)) })
    }
}

/// 自定义窗口。点击从 `WindowClick` 来，关掉从 `WindowClose` 来。
/// Custom windows. Clicks arrive as `WindowClick`, closing as `WindowClose`.
///
/// ```no_run
/// # use bamboo_plugin::{Api, Slot, Status, Window, abi};
/// # fn menu(api: Api, player: u64) -> Result<i32, Status> {
/// let compass = api.registry_id(abi::REGISTRY_ITEM, "minecraft:compass")?;
/// let mut slots = [Slot::EMPTY; 27];
/// slots[13] = Slot::button(api.new_item(compass, 1)?);
/// let window = Window {
///     title: r#""去哪里""#,
///     kind: abi::WINDOW_CHEST,
///     flags: abi::WINDOW_LOCK_INVENTORY,
///     slots: &slots,
///     user: 1,
/// };
/// api.open_window(player, window)
/// # }
/// ```
impl Api {
    /// 打开窗口，返回窗口编号。点击回调里也能调，回调返回后换过去。
    /// Open a window and return its number. Inside a click it opens once the callback returns.
    pub fn open_window(self, player: Handle, window: Window<'_>) -> Result<i32, Status> {
        let f = self.0.open_window.ok_or(Status::TOO_OLD)?;
        let slots: Vec<_> = window
            .slots
            .iter()
            .map(|slot| abi::WindowSlot {
                item: slot.raw(),
                rule: slot.rule,
                ..Default::default()
            })
            .collect();
        let (ptr, count) = list(&slots)?;
        let spec = abi::WindowSpec {
            size: size_of::<abi::WindowSpec>() as u32,
            title: abi::Str::borrowed(window.title),
            kind: window.kind,
            flags: window.flags,
            count,
            slots: ptr,
            user: window.user,
            ..Default::default()
        };
        read(|out| unsafe { f(player, &spec, out) })
    }
    /// 自己窗口里的一格，关掉的回调里也还能读。
    /// One slot of your own window, still readable in its close callback.
    pub fn window_item(self, player: Handle, window: i32, slot: i32) -> Result<ItemCopy, Status> {
        let f = self.0.window_item.ok_or(Status::TOO_OLD)?;
        read(|out| unsafe { f(player, window, slot, out) }).map(ItemCopy)
    }
    /// 改几格，只发变了的，不闪。 / Change some slots; only those are sent, without flicker.
    pub fn set_window_slots(
        self,
        player: Handle,
        window: i32,
        slots: &[(i32, Slot)],
    ) -> Result<(), Status> {
        let f = self.0.set_window_slots.ok_or(Status::TOO_OLD)?;
        let edits: Vec<_> = slots
            .iter()
            .map(|&(slot, value)| abi::WindowEdit {
                slot,
                rule: value.rule,
                item: value.raw(),
                ..Default::default()
            })
            .collect();
        let (ptr, count) = list(&edits)?;
        result(unsafe { f(player, window, ptr, count) })
    }
    /// 铁砧窗口改名框里现在的字。 / What is typed in an anvil window's text field.
    pub fn window_text(self, player: Handle, window: i32) -> Result<String, Status> {
        let f = self.0.window_text.ok_or(Status::TOO_OLD)?;
        name(|out| unsafe { f(player, window, out) })
    }
    /// 关窗口，`None` 是不管开着什么都关。返回之前，光标和合成格里的东西已经退回背包。
    /// Close a window, `None` for whatever is open. By the time it returns the cursor and crafting
    /// grid are back in the inventory.
    pub fn close_window(self, player: Handle, window: Option<i32>) -> Result<(), Status> {
        let f = self.0.close_window.ok_or(Status::TOO_OLD)?;
        result(unsafe { f(player, window.unwrap_or(0)) })
    }
    /// 打开商人窗口，成交走 `PlayerTrade`。付款物品连组件一起比。
    /// Open a merchant window; trades go through `PlayerTrade`. Payments match by components too.
    pub fn open_merchant(
        self,
        player: Handle,
        title: &str,
        offers: &[Trade],
        user: u64,
    ) -> Result<i32, Status> {
        let f = self.0.open_merchant.ok_or(Status::TOO_OLD)?;
        let offers: Vec<_> = offers
            .iter()
            .map(|offer| abi::Offer {
                first: offer.first.0,
                second: offer.second.map_or(0, |item| item.0),
                result: offer.result.0,
                max_uses: offer.max_uses,
                experience: offer.experience,
            })
            .collect();
        let (ptr, count) = list(&offers)?;
        read(|out| unsafe { f(player, abi::Str::borrowed(title), ptr, count, user, out) })
    }
}
