//! 1.4 的物品、窗口，和事件里能换的物品。 / 1.4 items, windows and the items events let you replace.
#![allow(clippy::too_many_arguments)]
use super::{
    args::{self, Result, act, bits, check, one, rows},
    fault::{early, traced},
    items::{self, ItemCopies, access, valid_item},
};
use crate::abi::{self, DataTarget, Handle, Status, Uuid};
use mc_bamboo_protocol::{item::ItemStack, text::Component};

const WINDOW_SPEC_1_4: usize = std::mem::offset_of!(abi::WindowSpec, user) + 8;
/// 一次能给、拿的件数。 / Items moved in one call.
const AMOUNT: i32 = 1_000_000;
/// 事件里最多换成这么多件。 / Items an event may be replaced with.
const EVENT_ITEMS: u32 = 64;
/// 窗口里全部物品编码以后的上限，和 `open_chest` 一样。
/// Encoded size of all items in a window, as for `open_chest`.
const WINDOW_BYTES: usize = 256 * 1024;
/// 商人一次最多这么多笔。 / Offers in one merchant window.
const OFFERS: u32 = 128;

/// 窗口里的一格。 / One window slot.
#[derive(Clone, Debug, PartialEq)]
pub struct WindowCell {
    /// 物品。 / The stack.
    pub item: ItemStack,
    /// `SLOT_*`。 / `SLOT_*`.
    pub rule: u8,
}

/// 查过的窗口。 / A checked window.
#[derive(Clone, Debug)]
pub struct Window {
    /// 标题。 / Title.
    pub title: Component,
    /// `WINDOW_CHEST` 这一组。 / One of the `WINDOW_CHEST` kinds.
    pub kind: u8,
    /// 锁住自己的背包。 / Lock the own inventory.
    pub lock_inventory: bool,
    /// 上报点自己背包。 / Report clicks in the own inventory.
    pub report_inventory: bool,
    /// 关窗前读格子不算入账。 / Reading a slot before the close does not count as recording it.
    pub settle_on_close: bool,
    /// 各格。 / The slots.
    pub cells: Vec<WindowCell>,
    /// 插件自有值。 / Plugin cookie.
    pub user: u64,
}

/// 商人的一笔交易。 / One merchant offer.
#[derive(Clone, Debug, PartialEq)]
pub struct Trade {
    /// 第一种付款。 / First payment.
    pub first: ItemStack,
    /// 第二种付款，可以为空。 / Second payment, possibly empty.
    pub second: ItemStack,
    /// 卖出的。 / Item sold.
    pub result: ItemStack,
    /// 最多几次。 / Trades before it locks.
    pub max_uses: i32,
    /// 每笔的经验。 / Experience per trade.
    pub experience: i32,
}

defaults! {
    /// 契约四、六和五里物品、容器的那几个。物品都已经查过。
    /// Sections 4 and 6 and the item part of section 5. Every stack is already validated.
    pub trait StacksContext(&mut self) {
        /// 返回放不下的件数。`all` 要么全放要么不动，`drop` 放不下掉在脚边。
        /// Returns what did not fit. `all` places everything or nothing; `drop` drops the rest.
        fn give_item(target: DataTarget, item: &ItemStack, count: i32, all: bool, drop: bool) -> i32;
        /// 返回拿走的件数。`all` 不够就一件不拿。 / Returns what was taken; `all` takes nothing when short.
        fn take_items(target: DataTarget, sample: &ItemStack, count: i32, all: bool) -> i32;
        /// 有几件、还放得下几件。 / How many there are and how many more fit.
        fn count_items(target: DataTarget, sample: &ItemStack) -> (i32, i32);
        /// 返回掉落物。 / Returns the item entity.
        fn drop_item(at: abi::Location, item: &ItemStack, velocity: Option<abi::Velocity>, owner: Option<Uuid>) -> Handle;
        /// 0 清掉。 / Zero clears it.
        fn set_cooldown(player: Handle, group: &str, ticks: i32) -> ();
        /// 没有就是 0。 / Zero when there is none.
        fn cooldown(player: Handle, group: &str) -> i32;
        /// 官方公式，照发 `ExperienceChange`。 / Vanilla formula, asking `ExperienceChange`.
        fn give_experience(player: Handle, points: i32) -> ();
        /// 算上耐久附魔，照发事件。 / Honors Unbreaking and asks the usual events.
        fn damage_item(player: Handle, slot: i32, amount: i32) -> ();
        /// `seed` 为 0 用随机种子。 / A zero `seed` draws one at random.
        fn roll_loot(table: &str, at: abi::Location, killer: Handle, tool: Option<&ItemStack>, seed: u64) -> Vec<ItemStack>;
        /// 有 `event_items` 的事件。 / Events that have `event_items`.
        fn event_item_copy(index: u32) -> ItemStack;
        /// 由 [`Self::finish_item_edits`] 采纳。 / Settled by [`Self::finish_item_edits`].
        fn set_event_item_copies(items: Vec<ItemStack>) -> ();
        /// 41、123 的材料格。 / Ingredient cells of 41 and 123.
        fn event_grid(index: u32) -> ItemStack;
        /// `None` 清空。采纳办法同上。 / `None` clears it; settled the same way.
        fn set_event_result(item: Option<ItemStack>) -> ();
        /// 返回窗口编号。点击回调里也能调，回调返回后换。
        /// Returns the window number. Inside a click it opens once the callback returns.
        fn open_window(plugin: usize, player: Handle, window: Window) -> i32;
        /// 只认自己的窗口。 / Own windows only.
        fn window_item(plugin: usize, player: Handle, window: i32, slot: i32) -> ItemStack;
        /// 只发变了的格。 / Sends changed slots only.
        fn set_window_slots(plugin: usize, player: Handle, window: i32, edits: Vec<(i32, WindowCell)>) -> ();
        /// 铁砧改名框。 / The anvil's text field.
        fn window_text(plugin: usize, player: Handle, window: i32) -> String;
        /// `None` 不管开着什么。返回之前光标和合成格已经退回背包。
        /// `None` closes anything. The cursor and crafting grid are back in the inventory on return.
        fn close_window(plugin: usize, player: Handle, window: Option<i32>) -> ();
        /// 成交走 `PlayerTrade`。 / Trades go through `PlayerTrade`.
        fn open_merchant(plugin: usize, player: Handle, title: Component, offers: Vec<Trade>, user: u64) -> i32;
    } then {
        /// 一个监听器返回了：`accept` 时采纳它刚才的修改，否则丢掉。只对本文件 `edits` 列的事件调。
        /// One listener returned: keep its edits when `accept`, else drop them. Called only for
        /// the events `edits` lists in this file.
        fn finish_item_edits(&mut self, _kind: u16, _accept: bool) {}
    }
}

/// 有本组可改内容的事件。编译期就定下来，别的事件分发时一条指令都不多。
/// Events with edits of this group. Settled at compile time, so others pay nothing.
pub(super) const fn edits(kind: u16) -> bool {
    matches!(
        kind,
        abi::CRAFT_RESULT
            | abi::PREPARE_RESULT
            | abi::BLOCK_DROP_ITEM
            | abi::BLOCK_SHEAR_ENTITY
            | abi::CRAFTER_CRAFT
            | abi::BLOCK_DISPENSE_LOOT
            | abi::PLAYER_HARVEST_BLOCK
            | abi::PLAYER_SHEAR_ENTITY
            | abi::PLAYER_FISH
            | abi::ENTITY_DROPS
            | abi::WINDOW_CLOSE
    )
}

/// 不能为空的一件。 / A stack that may not be empty.
fn stack(items: &mut ItemCopies, handle: Handle) -> Result<&ItemStack> {
    let item = &*items.item(handle)?;
    valid_item(item)?;
    check(!item.is_empty(), item, "the item is empty")
}

/// 零是空格。 / Zero means an empty slot.
fn slot(items: &mut ItemCopies, handle: Handle) -> Result<ItemStack> {
    if handle == 0 {
        return Ok(ItemStack::empty());
    }
    let item = items.item(handle)?;
    valid_item(item)?;
    Ok(item.clone())
}

fn rule(value: u8) -> Result<u8> {
    check(
        value <= abi::SLOT_FREE,
        value,
        "a slot has no such SLOT_* rule",
    )
}

/// 一批格子编码以后太大就不收，客户端也收不下。
/// Refuse slots that encode too large for the client.
fn within_budget<'a>(stacks: impl IntoIterator<Item = &'a ItemStack>) -> Result<()> {
    let mut encoded = Vec::new();
    for stack in stacks {
        stack.write(&mut encoded);
        check(
            encoded.len() <= WINDOW_BYTES,
            (),
            "the items take more than 256 KiB",
        )?;
    }
    Ok(())
}

pub(crate) unsafe extern "C" fn give_item(
    target: DataTarget,
    item: Handle,
    count: i32,
    flags: u8,
    left: *mut i32,
) -> Status {
    unsafe {
        one(left, || {
            check(
                (1..=AMOUNT).contains(&count),
                (),
                "the count is not between 1 and 1,000,000",
            )?;
            let all = u32::from(abi::GIVE_ALL_OR_NOTHING);
            let drop = u32::from(abi::GIVE_DROP_REST);
            let flags = bits(flags.into(), all | drop)?;
            access(|_, ctx, items| {
                let item = stack(items, item)?;
                ctx.give_item(target, item, count, flags & all != 0, flags & drop != 0)
            })
        })
    }
}
pub(crate) unsafe extern "C" fn take_items(
    target: DataTarget,
    sample: Handle,
    count: i32,
    flags: u8,
    taken: *mut i32,
) -> Status {
    unsafe {
        one(taken, || {
            check(
                (1..=AMOUNT).contains(&count),
                (),
                "the count is not between 1 and 1,000,000",
            )?;
            let all = bits(flags.into(), abi::TAKE_ALL_OR_NOTHING.into())? != 0;
            access(|_, ctx, items| ctx.take_items(target, stack(items, sample)?, count, all))
        })
    }
}
pub(crate) unsafe extern "C" fn count_items(
    target: DataTarget,
    sample: Handle,
    count: *mut i32,
    room: *mut i32,
) -> Status {
    if room.is_null() {
        return early!(INVALID, "the room pointer is null");
    }
    unsafe {
        one(count, || {
            let (count, free) =
                access(|_, ctx, items| ctx.count_items(target, stack(items, sample)?))?;
            room.write(free);
            Ok(count)
        })
    }
}
pub(crate) unsafe extern "C" fn drop_item(
    at: abi::Location,
    item: Handle,
    velocity: *const abi::Velocity,
    owner: *const Uuid,
    out: *mut Handle,
) -> Status {
    unsafe {
        one(out, || {
            let at = args::place(at)?;
            let velocity = args::optional(velocity);
            if let Some(by) = velocity {
                args::finite(&[by.x, by.y, by.z])?;
            }
            let owner = args::optional(owner);
            access(|_, ctx, items| ctx.drop_item(at, stack(items, item)?, velocity, owner))
        })
    }
}
pub(crate) unsafe extern "C" fn set_cooldown(
    player: Handle,
    group: abi::Str,
    ticks: i32,
) -> Status {
    act(|ctx, _| {
        check(ticks >= 0, (), "the ticks are negative")?;
        ctx.set_cooldown(player, unsafe { args::name(group) }?, ticks)
    })
}
pub(crate) unsafe extern "C" fn cooldown(
    player: Handle,
    group: abi::Str,
    left: *mut i32,
) -> Status {
    unsafe {
        one(left, || {
            let group = args::name(group)?;
            args::run(|ctx, _| ctx.cooldown(player, group))
        })
    }
}
pub(crate) extern "C" fn give_experience(player: Handle, points: i32) -> Status {
    act(|ctx, _| ctx.give_experience(player, points))
}
pub(crate) extern "C" fn damage_item(player: Handle, slot: i32, amount: i32) -> Status {
    act(|ctx, _| {
        check(
            slot >= 0 && amount >= 0,
            (),
            "the slot or the amount is negative",
        )?;
        ctx.damage_item(player, slot, amount)
    })
}
pub(crate) unsafe extern "C" fn roll_loot(
    table: abi::Str,
    at: abi::Location,
    killer: Handle,
    tool: Handle,
    seed: u64,
    out: *mut Handle,
    capacity: u32,
    count: *mut u32,
) -> Status {
    unsafe {
        rows(out, capacity, count, || {
            let table = args::name(table)?;
            let at = args::place(at)?;
            access(|_, ctx, items| {
                let tool = (tool != 0).then(|| stack(items, tool)).transpose()?;
                let rolled = ctx.roll_loot(table, at, killer, tool, seed)?;
                // 装不下时只报个数，不留没人知道的副本。
                // When they do not fit only the count goes back, leaving no unreachable copies.
                if rolled.len() > capacity as usize {
                    return Ok(vec![0; rolled.len()]);
                }
                rolled.into_iter().map(|item| items.add(item)).collect()
            })
        })
    }
}

pub(crate) unsafe extern "C" fn event_item_copy(index: u32, item: *mut Handle) -> Status {
    unsafe {
        one(item, || {
            access(|_, ctx, items| items.add(ctx.event_item_copy(index)?))
        })
    }
}
pub(crate) unsafe extern "C" fn set_event_item_copies(
    handles: *const Handle,
    count: u32,
) -> Status {
    traced!(items::status(access(|_, ctx, items| {
        let handles = unsafe { args::list(handles, count, EVENT_ITEMS) }?;
        let next = handles
            .iter()
            .map(|&handle| stack(items, handle).cloned())
            .collect::<Result<_>>()?;
        ctx.set_event_item_copies(next)
    })))
}
pub(crate) unsafe extern "C" fn event_grid(index: u32, item: *mut Handle) -> Status {
    unsafe {
        one(item, || {
            access(|_, ctx, items| items.add(ctx.event_grid(index)?))
        })
    }
}
pub(crate) extern "C" fn set_event_result(item: Handle) -> Status {
    traced!(items::status(access(|_, ctx, items| {
        let item = (item != 0)
            .then(|| stack(items, item).cloned())
            .transpose()?;
        ctx.set_event_result(item)
    })))
}

pub(crate) unsafe extern "C" fn open_window(
    player: Handle,
    spec: *const abi::WindowSpec,
    window: *mut i32,
) -> Status {
    unsafe {
        one(window, || {
            let spec = args::sized_input(spec, WINDOW_SPEC_1_4)?;
            let size = match spec.kind {
                abi::WINDOW_CHEST => (9..=54).contains(&spec.count) && spec.count.is_multiple_of(9),
                abi::WINDOW_HOPPER => spec.count == 5,
                abi::WINDOW_DISPENSER => spec.count == 9,
                abi::WINDOW_ANVIL => spec.count == 3,
                _ => false,
            };
            check(
                size,
                (),
                "no window of this kind has that many slots: chests 9 to 54 in nines, hoppers 5, \
                 dispensers 9, anvils 3",
            )?;
            let lock = u32::from(abi::WINDOW_LOCK_INVENTORY);
            let report = u32::from(abi::WINDOW_REPORT_INVENTORY);
            let settle = u32::from(abi::WINDOW_SETTLE_ON_CLOSE);
            let flags = bits(spec.flags.into(), lock | report | settle)?;
            let title = args::component(spec.title)?;
            let slots = args::list(spec.slots, spec.count, 54)?;
            access(|frame, ctx, items| {
                let cells = slots
                    .iter()
                    .map(|cell| {
                        Ok(WindowCell {
                            item: slot(items, cell.item)?,
                            rule: rule(cell.rule)?,
                        })
                    })
                    .collect::<Result<Vec<_>>>()?;
                within_budget(cells.iter().map(|cell| &cell.item))?;
                let window = Window {
                    title,
                    kind: spec.kind,
                    lock_inventory: flags & lock != 0,
                    report_inventory: flags & report != 0,
                    settle_on_close: flags & settle != 0,
                    cells,
                    user: spec.user,
                };
                ctx.open_window(frame.index, player, window)
            })
        })
    }
}
pub(crate) unsafe extern "C" fn window_item(
    player: Handle,
    window: i32,
    index: i32,
    item: *mut Handle,
) -> Status {
    unsafe {
        one(item, || {
            check(index >= 0, (), "the slot is negative")?;
            access(|frame, ctx, items| {
                items.add(ctx.window_item(frame.index, player, window, index)?)
            })
        })
    }
}
pub(crate) unsafe extern "C" fn set_window_slots(
    player: Handle,
    window: i32,
    edits: *const abi::WindowEdit,
    count: u32,
) -> Status {
    traced!(items::status(access(|frame, ctx, items| {
        let edits = unsafe { args::list(edits, count, 54) }?;
        let mut seen = 0u64;
        let edits = edits
            .iter()
            .map(|edit| {
                // 同一格改两次，谁算数说不清。 / Two edits of one slot leave the winner unclear.
                check(
                    (0..54).contains(&edit.slot) && seen >> edit.slot & 1 == 0,
                    (),
                    "a slot is outside the window or listed twice",
                )?;
                seen |= 1 << edit.slot;
                let cell = WindowCell {
                    item: slot(items, edit.item)?,
                    rule: rule(edit.rule)?,
                };
                Ok((edit.slot, cell))
            })
            .collect::<Result<Vec<_>>>()?;
        within_budget(edits.iter().map(|(_, cell)| &cell.item))?;
        ctx.set_window_slots(frame.index, player, window, edits)
    })))
}
pub(crate) unsafe extern "C" fn window_text(
    player: Handle,
    window: i32,
    out: *mut abi::TextBuffer,
) -> Status {
    unsafe {
        args::blob(out, || {
            args::run(|ctx, plugin| ctx.window_text(plugin, player, window))
        })
    }
}
pub(crate) extern "C" fn close_window(player: Handle, window: i32) -> Status {
    act(|ctx, plugin| {
        check(window >= 0, (), "the window is negative")?;
        ctx.close_window(plugin, player, (window != 0).then_some(window))
    })
}
pub(crate) unsafe extern "C" fn open_merchant(
    player: Handle,
    title: abi::Str,
    offers: *const abi::Offer,
    count: u32,
    user: u64,
    window: *mut i32,
) -> Status {
    unsafe {
        one(window, || {
            let title = args::component(title)?;
            check(count > 0, (), "there are no offers")?;
            let offers = args::list(offers, count, OFFERS)?;
            access(|frame, ctx, items| {
                let trades = offers
                    .iter()
                    .map(|offer| {
                        check(
                            offer.max_uses > 0 && offer.experience >= 0,
                            (),
                            "an offer has no uses or negative experience",
                        )?;
                        Ok(Trade {
                            first: stack(items, offer.first)?.clone(),
                            second: slot(items, offer.second)?,
                            result: stack(items, offer.result)?.clone(),
                            max_uses: offer.max_uses,
                            experience: offer.experience,
                        })
                    })
                    .collect::<Result<Vec<_>>>()?;
                within_budget(
                    trades
                        .iter()
                        .flat_map(|trade| [&trade.first, &trade.second, &trade.result]),
                )?;
                ctx.open_merchant(frame.index, player, title, trades, user)
            })
        })
    }
}

#[cfg(test)]
#[allow(unused_unsafe)]
mod tests {
    use super::{
        super::{
            TASK,
            probe::{inside, judge, str},
        },
        *,
    };
    use mc_bamboo_data::items as ids;
    use std::ptr::{null, null_mut};

    fn new(id: i32, count: i32) -> Handle {
        let mut item = 0;
        let status = unsafe { items::item_new(abi::Item { id, count }, &mut item) };
        assert_eq!(status, Status::OK);
        item
    }

    #[test]
    fn plain_arguments_are_checked_before_the_game_sees_them() {
        let at = abi::Location::default();
        let lost = abi::Location {
            z: f64::NAN,
            ..Default::default()
        };
        let (mut handle, mut left, mut count) = (0, 0i32, 0u32);
        let handle: *mut Handle = &mut handle;
        let left: *mut i32 = &mut left;
        let count: *mut u32 = &mut count;
        let mut buffer = abi::TextBuffer::default();
        let buffer: *mut abi::TextBuffer = &mut buffer;
        let who = DataTarget::default();
        let edit = abi::WindowEdit::default();
        let twice = [edit; 2];
        let beyond = abi::WindowEdit { slot: 54, ..edit };
        let ruled = abi::WindowEdit { rule: 4, ..edit };
        judge!(Some(TASK), passes {
            set_cooldown(1, str("minecraft:ender_pearl"), 0);
            cooldown(1, str("minecraft:ender_pearl"), left);
            give_experience(1, -5);
            damage_item(1, 40, 1);
            roll_loot(str("minecraft:chests/igloo_chest"), at, 0, 0, 0, null_mut(), 0, count);
            event_item_copy(0, handle);
            set_event_item_copies(null(), 0);
            event_grid(8, handle);
            set_event_result(0);
            window_item(1, 1, 0, handle);
            set_window_slots(1, 1, &edit, 1);
            window_text(1, 1, buffer);
            close_window(1, 0);
        } fails {
            give_item(who, 1, 0, 0, left);
            give_item(who, 1, 1, 4, left);
            give_item(who, 1, 1, 0, null_mut());
            take_items(who, 1, AMOUNT + 1, 0, left);
            take_items(who, 1, 1, 2, left);
            count_items(who, 1, left, null_mut());
            count_items(who, 1, null_mut(), left);
            drop_item(lost, 1, null(), null(), handle);
            set_cooldown(1, str(""), 0);
            set_cooldown(1, str("a"), -1);
            damage_item(1, -1, 1);
            damage_item(1, 0, -1);
            roll_loot(str(""), at, 0, 0, 0, null_mut(), 0, count);
            roll_loot(str("a"), at, 0, 0, 0, null_mut(), 1, count);
            set_event_item_copies(null(), 1);
            open_window(1, null(), left);
            window_item(1, 1, -1, handle);
            set_window_slots(1, 1, twice.as_ptr(), 2);
            set_window_slots(1, 1, &beyond, 1);
            set_window_slots(1, 1, &ruled, 1);
            close_window(1, -1);
            open_merchant(1, str("\"a\""), null(), 0, 0, left);
        });
    }

    #[test]
    fn stacks_and_window_shapes_are_checked() {
        inside(TASK, &mut (), || unsafe {
            let diamond = new(ids::DIAMOND, 3);
            let air = new(ids::AIR, 0);
            let mut left = 0;
            let who = DataTarget::default();
            let mut give = |item| give_item(who, item, 1, 0, &mut left);
            assert_eq!(give(diamond), Status::UNAVAILABLE);
            assert_eq!(give(air), Status::INVALID);
            // 别的回调里的编号在这里不存在。 / A number from another callback does not exist here.
            assert_eq!(give(diamond + 100), Status::NO_CONTEXT);
            assert_eq!(set_event_result(diamond), Status::UNAVAILABLE);
            assert_eq!(set_event_item_copies(&diamond, 1), Status::UNAVAILABLE);
            assert_eq!(set_event_item_copies(&air, 1), Status::INVALID);

            let slots = [abi::WindowSlot {
                item: diamond,
                rule: abi::SLOT_TAKE,
                ..Default::default()
            }; 54];
            let mut window = 0;
            let mut open = |kind, count, flags| {
                let spec = abi::WindowSpec {
                    size: size_of::<abi::WindowSpec>() as u32,
                    title: str("\"shop\""),
                    kind,
                    flags,
                    count,
                    slots: slots.as_ptr(),
                    ..Default::default()
                };
                open_window(1, &spec, &mut window)
            };
            for (kind, count) in [
                (abi::WINDOW_CHEST, 9),
                (abi::WINDOW_CHEST, 54),
                (abi::WINDOW_HOPPER, 5),
                (abi::WINDOW_DISPENSER, 9),
                (abi::WINDOW_ANVIL, 3),
            ] {
                assert_eq!(open(kind, count, 7), Status::UNAVAILABLE, "{kind} {count}");
            }
            for (kind, count, flags) in [
                (abi::WINDOW_CHEST, 0, 0),
                (abi::WINDOW_CHEST, 10, 0),
                (abi::WINDOW_CHEST, 63, 0),
                (abi::WINDOW_HOPPER, 9, 0),
                (abi::WINDOW_ANVIL, 3, 8),
                (4, 9, 0),
            ] {
                assert_eq!(open(kind, count, flags), Status::INVALID, "{kind} {count}");
            }

            let offer = abi::Offer {
                first: diamond,
                second: 0,
                result: diamond,
                max_uses: 1,
                experience: 0,
            };
            let mut trade =
                |offer: abi::Offer| open_merchant(1, str("\"shop\""), &offer, 1, 0, &mut window);
            assert_eq!(trade(offer), Status::UNAVAILABLE);
            assert_eq!(
                trade(abi::Offer {
                    max_uses: 0,
                    ..offer
                }),
                Status::INVALID
            );
            assert_eq!(trade(abi::Offer { result: 0, ..offer }), Status::NO_CONTEXT);
        });
    }

    #[test]
    fn short_loot_buffers_report_the_count_without_leaving_copies() {
        struct Game;
        impl crate::PlayersContext for Game {}
        impl crate::EntitiesContext for Game {}
        impl crate::BlocksContext for Game {}
        impl crate::RegionsContext for Game {}
        impl crate::ServerContext for Game {}
        impl crate::Context for Game {}
        impl StacksContext for Game {
            fn roll_loot(
                &mut self,
                _: &str,
                _: abi::Location,
                _: Handle,
                _: Option<&ItemStack>,
                _: u64,
            ) -> Result<Vec<ItemStack>> {
                Ok(vec![ItemStack::new(ids::DIAMOND, 2); 3])
            }
        }
        inside(TASK, &mut Game, || unsafe {
            let mut out = [0; 3];
            let mut count = 0;
            let at = abi::Location::default();
            let mut roll = |capacity| {
                let ptr = out.as_mut_ptr();
                let status = roll_loot(str("a"), at, 0, 0, 0, ptr, capacity, &mut count);
                (status, count)
            };
            assert_eq!(roll(2), (Status::TOO_SMALL, 3));
            assert_eq!(roll(3), (Status::OK, 3));
            for item in out {
                let mut info = abi::Item::default();
                assert_eq!(items::item_info(item, &mut info), Status::OK);
                assert_eq!((info.id, info.count), (ids::DIAMOND, 2));
            }
        });
    }
}
