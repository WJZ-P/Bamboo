//! 插件用 `open_window` / `open_merchant` 开的窗口：格子的规则、点击、关掉时东西归谁。
//!
//! 每一件东西任何时刻只有一个主人。`SLOT_LOCKED`、`SLOT_TAKE` 格里的归插件，关窗时丢掉；
//! `SLOT_PLACE`、`SLOT_FREE` 格里的归玩家，关窗时插件在 `WindowClose` 里读走哪格就归插件，
//! 没读的、读完返回错误的都还给玩家。光标上的一律还给玩家。
//!
//! Windows a plugin opened with `open_window` or `open_merchant`: slot rules, clicks, and who owns
//! what when one closes. Every item has one owner at any time. `SLOT_LOCKED` and `SLOT_TAKE` slots
//! are the plugin's and vanish on close; `SLOT_PLACE` and `SLOT_FREE` slots are the player's, and a
//! slot the plugin reads inside `WindowClose` becomes its own. What it did not read, or read before
//! returning an error, goes back to the player, as does the cursor always.
use super::*;
use mc_bamboo_plugin::{
    Trade, WindowCell,
    abi::{self, Status},
    fail,
};
use mc_bamboo_protocol::packet::play::ContainerSetData;

/// 一个窗口里全部物品编码以后的上限，和开窗时一样。
/// Encoded size of all items in one window, as when opening it.
const BYTES: usize = 256 * 1024;

/// 谁开的、为什么关。 / Who opened it and why it closed.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Opener {
    pub(super) owner: usize,
    pub(super) user: u64,
    reason: u32,
}

impl Opener {
    fn new(owner: usize, user: u64) -> Self {
        Self {
            owner,
            user,
            // 别处调 `close_menu` 都是要开别的菜单。
            // Every other caller of `close_menu` is about to open another menu.
            reason: abi::CLOSED_REPLACED,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Window {
    pub(super) opener: Opener,
    pub(super) items: Vec<ItemStack>,
    rules: Vec<u8>,
    lock_inventory: bool,
    report_inventory: bool,
    /// 插件说好关窗才入账，平时读格子只是看。 / The plugin records at the close, so a read is a look.
    settle_on_close: bool,
    /// 铁砧窗口改名框里的字。 / The text field of an anvil window.
    text: Option<String>,
    /// 能放的格子里，插件自己可能另有记录的有几件，每种一堆：它放进来的，和它读过的。自动存盘时
    /// 这些不跟着玩家存，不然服务器崩了以后插件那边有一份，玩家又拿回一份。
    ///
    /// How many items in placeable slots the plugin may have on record itself, one stack per kind:
    /// those it put in and those it has read. An autosave leaves them out, or a crash would give
    /// the player a second copy of what the plugin still has.
    known: Vec<ItemStack>,
}

/// 每种有几件。 / Totals per kind.
fn totals<'a>(stacks: impl IntoIterator<Item = &'a ItemStack>) -> Vec<ItemStack> {
    let mut all: Vec<ItemStack> = Vec::new();
    for stack in stacks {
        add(&mut all, stack, stack.count);
    }
    all
}

fn add(all: &mut Vec<ItemStack>, kind: &ItemStack, count: i32) {
    if kind.is_empty() || count <= 0 {
        return;
    }
    match all
        .iter_mut()
        .find(|have| have.is_same_item_same_components(kind))
    {
        Some(have) => have.count += count,
        None => all.push(copy_with_count(kind, count)),
    }
}

fn count_of(all: &[ItemStack], kind: &ItemStack) -> i32 {
    all.iter()
        .find(|have| have.is_same_item_same_components(kind))
        .map_or(0, |have| have.count)
}

impl Window {
    /// 归玩家的格子里的东西。 / What lies in the slots that belong to the player.
    fn placed(&self) -> impl Iterator<Item = &ItemStack> {
        self.items
            .iter()
            .zip(&self.rules)
            .filter(|(_, rule)| *rule & abi::SLOT_PLACE != 0)
            .map(|(stack, _)| stack)
    }

    /// 插件改过格子：多出来的是它的；少了的先算玩家的被收走，最多只剩现在这么多还是它的。
    /// After an edit by the plugin: whatever was added is its own. What disappeared counts as the
    /// player's first, so at most what is left can still be the plugin's.
    fn note_edit(&mut self, before: &[ItemStack], carried: &ItemStack) {
        let after = totals(self.placed().chain([carried]));
        for now in &after {
            add(&mut self.known, now, now.count - count_of(before, now));
        }
        for own in &mut self.known {
            let now = count_of(&after, own);
            if now < count_of(before, own) {
                own.count = own.count.min(now);
            }
        }
        self.known.retain(|own| own.count > 0);
    }

    /// 插件读了一格，这一种就当它全知道了。 / The plugin read a slot: assume it recorded that kind.
    fn note_read(&mut self, slot: usize) {
        if self.rules[slot] & abi::SLOT_PLACE == 0 || self.items[slot].is_empty() {
            return;
        }
        let kind = self.items[slot].clone();
        let here = count_of(&totals(self.placed()), &kind);
        let more = here - count_of(&self.known, &kind);
        add(&mut self.known, &kind, more);
    }
}

/// 自动存盘时玩家开着插件的窗口：光标、付款格和他放进格子里的东西跟着他存一份，服务器崩了也不丢。
/// 官方的菜单不管，和官方一样。
///
/// An autosave with a plugin's window open: the cursor, the payments and what the player put into
/// slots are saved along with him, so a crash loses nothing. Vanilla menus stay as in vanilla.
pub(crate) fn outside_items(r: &Region, id: PlayerId) -> Vec<ItemStack> {
    let Some(menu) = r.menus.get(&id) else {
        return Vec::new();
    };
    let (all, known) = match &menu.target {
        Target::Window(window) => (
            totals(window.placed().chain([&menu.carried])),
            &window.known[..],
        ),
        Target::Merchant(_) => (
            totals(
                menu.merchant
                    .iter()
                    .flat_map(|state| &state.payment)
                    .chain([&menu.carried]),
            ),
            &[][..],
        ),
        _ => return Vec::new(),
    };
    let mut owed = Vec::new();
    for kind in all {
        let mut left = kind.count - count_of(known, &kind);
        while left > 0 {
            let part = left.min(item_max(&kind));
            owed.push(copy_with_count(&kind, part));
            left -= part;
        }
    }
    owed
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Merchant {
    pub(super) opener: Opener,
    pub(crate) offers: Vec<MerchantOffer>,
}

impl Merchant {
    pub(crate) fn valid(&self, r: &Region, id: PlayerId) -> bool {
        valid(r, id, &self.opener)
    }
}

/// 开好了还没换上去的窗口，见 [`Menu::next`]。 / An opened window not shown yet, see [`Menu::next`].
#[derive(Clone)]
pub(crate) struct Pending {
    menu: Menu,
    menu_type: i32,
    title: Component,
}

/// 正在问 `WindowClose` 的窗口：读过的格子等监听器正常返回才算收走。
/// A window inside `WindowClose`: slots read so far count as collected once the listener returns.
pub(crate) struct Closing {
    player: PlayerId,
    container: i32,
    owner: usize,
    items: Vec<ItemStack>,
    seen: u64,
    taken: u64,
}

/// 点击逻辑看到的规则。 / The rules the click logic consults.
#[derive(Clone, Copy)]
pub(super) struct Rules<'a> {
    cells: &'a [u8],
    lock_inventory: bool,
}

impl Rules<'_> {
    pub(super) fn may_take(&self, index: usize) -> bool {
        self.cells
            .get(index)
            .map_or(!self.lock_inventory, |rule| rule & abi::SLOT_TAKE != 0)
    }
    /// 锁住背包只是不许动自己的东西，拿到手里的还是能放回去。
    /// A locked inventory keeps its own items in place; what is on the cursor may still go in.
    pub(super) fn may_place(&self, index: usize) -> bool {
        self.cells
            .get(index)
            .is_none_or(|rule| rule & abi::SLOT_PLACE != 0)
    }
}

impl Target {
    pub(super) fn opener(&self) -> Option<&Opener> {
        match self {
            Self::Window(window) => Some(&window.opener),
            Self::Merchant(merchant) => Some(&merchant.opener),
            _ => None,
        }
    }
}

impl Menu {
    pub(super) fn close_because(&mut self, why: u32) {
        match &mut self.target {
            Target::Window(window) => window.opener.reason = why,
            Target::Merchant(merchant) => merchant.opener.reason = why,
            _ => {}
        }
    }
}

pub(super) fn dead(r: &Region, id: PlayerId) -> bool {
    r.players
        .get(&id)
        .is_none_or(|p| p.health.is_dead_or_dying())
}

/// 人活着、开窗的插件还在用。 / The player lives and the opening plugin is still enabled.
pub(super) fn valid(r: &Region, id: PlayerId, opener: &Opener) -> bool {
    !dead(r, id)
        && r.plugins
            .as_ref()
            .and_then(|p| p.session.hooks.plugins().get(opener.owner))
            .is_some_and(|p| !p.disabled())
}

/// 这名玩家的窗口正在关：这时再开一个会被调用方盖掉，里面的东西就没了。
/// The player's window is closing; one opened now would be overwritten by the caller, items and all.
pub(super) fn closing(r: &Region, id: PlayerId) -> bool {
    r.plugins
        .as_ref()
        .is_some_and(|local| local.closing.iter().any(|window| window.player == id))
}

/// 标上关掉的原因，只对插件开的窗口有意义。 / Note why it closes; only plugin windows report it.
pub(super) fn because(r: &mut Region, id: PlayerId, why: u32) {
    if let Some(menu) = r.menus.get_mut(&id) {
        menu.close_because(why);
    }
}

/// 每刻查出来不该再开着：人死了，或者插件停了。
/// Found expired on a tick: the player died or the plugin stopped.
pub(super) fn expire(r: &mut Region, id: PlayerId) {
    let why = if dead(r, id) {
        abi::CLOSED_GONE
    } else {
        abi::CLOSED_OTHER
    };
    because(r, id, why);
}

/// 人已经死了的话背包重生时会清掉，东西掉在地上。
/// A dead player's inventory is wiped on respawn, so items go to the ground.
fn how(r: &Region, id: PlayerId, how: GiveBack) -> GiveBack {
    if dead(r, id) { GiveBack::Ground } else { how }
}

/// 离服和关服前把插件开的窗口关掉，这时人还在，东西回背包，插件也还收得到事件。
/// Close plugin windows before a player quits or the server stops, while the inventory can still
/// take the items and the plugin still hears about it.
///
/// 返回有没有关掉什么。 / Whether anything was closed.
pub(crate) fn leave(r: &mut Region, id: PlayerId) -> bool {
    let open = r
        .menus
        .get(&id)
        .is_some_and(|menu| menu.target.opener().is_some());
    if open {
        because(r, id, abi::CLOSED_GONE);
        close_menu(r, id);
    }
    open
}

/// 关服：[`leave`] 用在所有人身上。 / Server stop: [`leave`] for everyone.
pub(crate) fn leave_all(r: &mut Region) {
    let ids: Vec<_> = r.menus.keys().copied().collect();
    for id in ids {
        leave(r, id);
    }
}

pub(crate) fn open(
    r: &mut Region,
    id: PlayerId,
    owner: usize,
    window: mc_bamboo_plugin::Window,
) -> Result<i32, Status> {
    let menu_type = match (window.kind, window.cells.len()) {
        (abi::WINDOW_CHEST, 9) => menu::GENERIC_9X1,
        (abi::WINDOW_CHEST, 18) => menu::GENERIC_9X2,
        (abi::WINDOW_CHEST, 27) => menu::GENERIC_9X3,
        (abi::WINDOW_CHEST, 36) => menu::GENERIC_9X4,
        (abi::WINDOW_CHEST, 45) => menu::GENERIC_9X5,
        (abi::WINDOW_CHEST, 54) => menu::GENERIC_9X6,
        (abi::WINDOW_HOPPER, 5) => menu::HOPPER,
        (abi::WINDOW_DISPENSER, 9) => menu::GENERIC_3X3,
        (abi::WINDOW_ANVIL, 3) => menu::ANVIL,
        (kind, cells) => {
            return Err(fail!(
                INVALID,
                "window kind {kind} cannot have {cells} slots"
            ));
        }
    };
    let size = window.cells.len();
    let (items, rules) = window
        .cells
        .into_iter()
        .map(|cell| (cell.item, cell.rule))
        .unzip();
    let title = window.title;
    let mut window = Window {
        opener: Opener::new(owner, window.user),
        items,
        rules,
        lock_inventory: window.lock_inventory,
        report_inventory: window.report_inventory,
        settle_on_close: window.settle_on_close,
        text: (menu_type == menu::ANVIL).then(String::new),
        known: Vec::new(),
    };
    window.known = totals(window.placed());
    let target = Target::Window(Box::new(window));
    let menu = Menu::new(0, ContainerKind::Chest, target, size);
    offer(r, id, menu, menu_type, title)
}

pub(crate) fn open_merchant(
    r: &mut Region,
    id: PlayerId,
    owner: usize,
    title: Component,
    trades: Vec<Trade>,
    user: u64,
) -> Result<i32, Status> {
    let offers = trades
        .into_iter()
        .map(merchant_offer)
        .collect::<Result<_, _>>()?;
    let mut menu = Menu::merchant(0, NO_VILLAGER);
    menu.target = Target::Merchant(Box::new(Merchant {
        opener: Opener::new(owner, user),
        offers,
    }));
    offer(r, id, menu, menu::MERCHANT, title)
}

/// 插件商人背后没有生物。 / No mob stands behind a plugin merchant.
const NO_VILLAGER: i32 = -1;

fn merchant_offer(trade: Trade) -> Result<MerchantOffer, Status> {
    use mc_bamboo_protocol::{
        components::{PatchEntry, predicate::TypedComponent},
        merchant::ItemCost,
    };
    let cost = |stack: &ItemStack| {
        let mut cost = ItemCost::new(stack.item, stack.count);
        cost.components = stack
            .patch()
            .entries()
            .iter()
            .filter_map(|(kind, entry)| match entry {
                PatchEntry::Set(value) => Some(TypedComponent {
                    kind: *kind,
                    value: value.clone(),
                }),
                PatchEntry::Removed => None,
            })
            .collect();
        cost
    };
    // 官方按物品缺省的堆叠上限封顶第一种付款，超过了就会少收。
    // Vanilla caps the first cost at the item's default stack size, so more would be undercharged.
    if trade.first.count > ItemStack::new(trade.first.item, 1).max_stack_size() {
        return Err(fail!(
            INVALID,
            "the first cost is over a full stack: {}",
            trade.first.count
        ));
    }
    Ok(MerchantOffer {
        base_cost_a: cost(&trade.first),
        cost_b: (!trade.second.is_empty()).then(|| cost(&trade.second)),
        result: trade.result,
        uses: 0,
        max_uses: trade.max_uses,
        reward_exp: trade.experience > 0,
        special_price_diff: 0,
        demand: 0,
        price_multiplier: 0.0,
        xp: trade.experience,
    })
}

#[cold]
fn not_now() -> Status {
    fail!(REFUSED, "the player is dead or a window is being closed")
}

/// 问过 `ContainerOpen` 就开；正在点别的插件窗口时先记着，点完再换。
/// Open once `ContainerOpen` agrees; inside a click on a plugin window it waits for the click.
fn offer(
    r: &mut Region,
    id: PlayerId,
    mut menu: Menu,
    menu_type: i32,
    title: Component,
) -> Result<i32, Status> {
    if dead(r, id) || closing(r, id) {
        return Err(not_now());
    }
    let container = virtual_chest::next_id()?;
    menu.container_id = container;
    virtual_chest::ask_open(r, id, menu_type, container)?;
    // 回调里人可能死了，窗口也可能正在关。 / The callback may have killed him or closed windows.
    if dead(r, id) || closing(r, id) {
        return Err(not_now());
    }
    let pending = Pending {
        menu,
        menu_type,
        title,
    };
    match r.menus.get_mut(&id) {
        Some(current) if current.clicking => {
            let old = current.next.replace(Box::new(pending));
            if let Some(mut old) = old {
                old.menu.close_because(abi::CLOSED_REPLACED);
                discard(r, id, *old, GiveBack::Inventory);
            }
        }
        _ => show(r, id, pending),
    }
    Ok(container)
}

/// 没换上去的窗口也当开过一次来关，里面归玩家的东西照样还。
/// A window never shown still closes like any other, returning what belongs to the player.
fn discard(r: &mut Region, id: PlayerId, mut pending: Pending, how: GiveBack) {
    finish_menu(r, id, &mut pending.menu, how);
}

/// 收掉现在的菜单给插件窗口腾地方。插件窗口换插件窗口不发关窗包，客户端直接换，鼠标不会跳回中间。
/// Wind up the current menu for a plugin window. Between plugin windows no close packet goes out,
/// so the client's mouse stays put.
pub(super) fn replace(r: &mut Region, id: PlayerId) {
    if !virtual_chest::plugin_menu(r, id) {
        close_menu(r, id);
    } else if let Some(mut old) = r.menus.remove(&id) {
        old.close_because(abi::CLOSED_REPLACED);
        finish_menu(r, id, &mut old, GiveBack::Inventory);
    }
}

fn show(r: &mut Region, id: PlayerId, pending: Pending) {
    let Pending {
        mut menu,
        menu_type,
        title,
    } = pending;
    crate::lectern::close_for_other_menu(r, id);
    replace(r, id);
    station::return_player_grid(r, id, GiveBack::Inventory);
    let container_id = menu.container_id;
    r.links.send(
        id,
        &OpenScreen {
            container_id,
            menu_type,
            title: &title,
        },
    );
    if menu.merchant.is_some() {
        crate::merchant::send_offers(r, id, &menu);
        r.menus.insert(id, menu);
        broadcast_merchant_state(r, id);
    } else {
        send_all(r, id, &mut menu);
        r.menus.insert(id, menu);
    }
}

fn send_all(r: &mut Region, id: PlayerId, menu: &mut Menu) {
    broadcast_full_state(r, id, menu);
    fix_anvil(r, id, menu);
}

/// 客户端自己算铁砧的成品和花费，每次改了前两格或名字都要把这两样重发一遍。
/// The client works out an anvil's result and cost by itself, so after any change of the inputs or
/// the name both are sent again.
fn fix_anvil(r: &mut Region, id: PlayerId, menu: &mut Menu) {
    let Target::Window(window) = &menu.target else {
        return;
    };
    if window.text.is_none() {
        return;
    }
    let stack = window.items[RESULT_SLOT].clone();
    let container_id = menu.container_id;
    menu.remote_slots[RESULT_SLOT].force(&stack);
    let state_id = menu.next_state_id();
    r.links.send(
        id,
        &ContainerSetSlot {
            container_id,
            state_id,
            slot: RESULT_SLOT as i16,
            stack: &stack,
        },
    );
    r.links.send(
        id,
        &ContainerSetData {
            container_id,
            id: 0,
            value: 0,
        },
    );
}

#[cold]
fn not_open(container: i32) -> Status {
    fail!(
        NOT_FOUND,
        "window {container} is not open, or not this plugin's"
    )
}

/// 自己的窗口，换上去的和还没换上去的都算。 / One's own window, shown or waiting.
fn own(r: &mut Region, id: PlayerId, owner: usize, container: i32) -> Result<&mut Menu, Status> {
    let menu = r.menus.get_mut(&id).ok_or_else(|| not_open(container))?;
    let menu = if menu.container_id == container {
        menu
    } else {
        let next = menu.next.as_mut().ok_or_else(|| not_open(container))?;
        &mut next.menu
    };
    (menu.container_id == container
        && menu
            .target
            .opener()
            .is_some_and(|opener| opener.owner == owner))
    .then_some(menu)
    .ok_or_else(|| not_open(container))
}

fn own_window(
    r: &mut Region,
    id: PlayerId,
    owner: usize,
    container: i32,
) -> Result<&mut Window, Status> {
    match &mut own(r, id, owner, container)?.target {
        Target::Window(window) => Ok(window),
        _ => Err(fail!(NOT_FOUND, "window {container} is a merchant")),
    }
}

#[cold]
fn no_slot(slot: impl std::fmt::Display) -> Status {
    fail!(INVALID, "the window has no slot {slot}")
}

pub(crate) fn item(
    r: &mut Region,
    id: PlayerId,
    owner: usize,
    container: i32,
    slot: i32,
) -> Result<ItemStack, Status> {
    let slot = usize::try_from(slot).map_err(|_| no_slot(slot))?;
    let shut = r.plugins.as_mut().and_then(|local| {
        local
            .closing
            .iter_mut()
            .rev()
            .find(|w| (w.player, w.container, w.owner) == (id, container, owner))
    });
    let stack = if let Some(shut) = shut {
        let stack = shut.items.get(slot).ok_or_else(|| no_slot(slot))?;
        // 前一个监听器收走的不再给第二次。 / What an earlier listener collected is gone.
        if shut.taken >> slot & 1 != 0 {
            return Err(fail!(
                NOT_FOUND,
                "an earlier listener collected slot {slot}"
            ));
        }
        shut.seen |= 1 << slot;
        stack.clone()
    } else {
        let window = own_window(r, id, owner, container)?;
        let stack = window.items.get(slot).ok_or_else(|| no_slot(slot))?.clone();
        if !window.settle_on_close {
            window.note_read(slot);
        }
        stack
    };
    (!stack.is_empty())
        .then_some(stack)
        .ok_or_else(|| fail!(NOT_FOUND, "slot {slot} is empty"))
}

pub(crate) fn text(
    r: &mut Region,
    id: PlayerId,
    owner: usize,
    container: i32,
) -> Result<String, Status> {
    own_window(r, id, owner, container)?
        .text
        .clone()
        .ok_or_else(|| fail!(INVALID, "only an anvil window has a text"))
}

fn weight(stack: &ItemStack) -> usize {
    stack
        .added
        .iter()
        .map(|(_, bytes)| bytes.len() + 5)
        .sum::<usize>()
}

pub(crate) fn edit(
    r: &mut Region,
    id: PlayerId,
    owner: usize,
    container: i32,
    edits: Vec<(i32, WindowCell)>,
) -> Result<(), Status> {
    let menu = own(r, id, owner, container)?;
    let Target::Window(window) = &mut menu.target else {
        return Err(fail!(NOT_FOUND, "window {container} is a merchant"));
    };
    let mut weights: Vec<_> = window.items.iter().map(weight).collect();
    for (slot, cell) in &edits {
        *weights
            .get_mut(*slot as usize)
            .ok_or_else(|| no_slot(slot))? = weight(&cell.item);
    }
    if weights.iter().sum::<usize>() > BYTES {
        return Err(fail!(
            INVALID,
            "the items of a window are at most {BYTES} bytes together"
        ));
    }
    let mut changed = Vec::new();
    // 只改看的和拿的那几格不用记，动画菜单都是这样。
    // Edits of display and take-only slots, such as animations, need no bookkeeping.
    let before = edits
        .iter()
        .any(|(slot, cell)| (window.rules[*slot as usize] | cell.rule) & abi::SLOT_PLACE != 0)
        .then(|| totals(window.placed().chain([&menu.carried])));
    for (slot, cell) in edits {
        let slot = slot as usize;
        window.rules[slot] = cell.rule;
        if window.items[slot] != cell.item {
            window.items[slot] = cell.item;
            changed.push(slot);
        }
    }
    if let Some(before) = before {
        window.note_edit(&before, &menu.carried);
    }
    // 还没换上去的窗口等换的时候一起发。 / A waiting window is sent when it is shown.
    let Some(menu) = r
        .menus
        .get_mut(&id)
        .filter(|menu| menu.container_id == container && !changed.is_empty())
    else {
        return Ok(());
    };
    let Target::Window(window) = &menu.target else {
        return Ok(());
    };
    let changed: Vec<_> = changed
        .into_iter()
        .map(|slot| (slot, window.items[slot].clone()))
        .collect();
    let anvil = window.text.is_some();
    for (slot, stack) in changed {
        menu.remote_slots[slot].force(&stack);
        r.links.send(
            id,
            &ContainerSetSlot {
                container_id: container,
                state_id: menu.next_state_id(),
                slot: slot as i16,
                stack: &stack,
            },
        );
    }
    if anvil && let Some(mut menu) = r.menus.remove(&id) {
        fix_anvil(r, id, &mut menu);
        r.menus.insert(id, menu);
    }
    Ok(())
}

/// 改名框里打了字。返回真表示是插件的窗口。 / Text typed into the field; true for a plugin window.
pub(super) fn rename(r: &mut Region, id: PlayerId, name: &str) -> bool {
    let Some(menu) = r.menus.get_mut(&id) else {
        return false;
    };
    let Target::Window(window) = &mut menu.target else {
        return false;
    };
    if let (Some(text), Some(name)) = (&mut window.text, anvil::validate_name(name)) {
        *text = name;
        if let Some(mut menu) = r.menus.remove(&id) {
            fix_anvil(r, id, &mut menu);
            r.menus.insert(id, menu);
        }
    }
    true
}

pub(crate) fn close(r: &mut Region, id: PlayerId, container: Option<i32>) -> Result<(), Status> {
    if let Some(container) = container {
        if let Some(menu) = r.menus.get_mut(&id)
            && menu
                .next
                .as_ref()
                .is_some_and(|next| next.menu.container_id == container)
            && let Some(mut next) = menu.next.take()
        {
            next.menu.close_because(abi::CLOSED_BY_PLUGIN);
            let how = how(r, id, GiveBack::Inventory);
            discard(r, id, *next, how);
            return Ok(());
        }
        let current = r
            .menus
            .get(&id)
            .is_some_and(|menu| menu.container_id == container)
            || crate::lectern::view_id(r, id) == Some(container);
        if !current {
            return Err(not_open(container));
        }
    }
    let how = how(r, id, GiveBack::Inventory);
    crate::lectern::close_for_other_menu(r, id);
    if let Some(mut menu) = r.menus.remove(&id) {
        menu.close_because(abi::CLOSED_BY_PLUGIN);
        if let Some(next) = &mut menu.next {
            next.menu.close_because(abi::CLOSED_BY_PLUGIN);
        }
        r.links.send(
            id,
            &ContainerClose {
                container_id: menu.container_id,
            },
        );
        finish_menu(r, id, &mut menu, how);
    } else if container.is_none() {
        // 客户端开着自己背包时服务端不知道，照官方 `closeContainer` 发 0 号。
        // The server cannot tell the inventory screen is open; `closeContainer` sends id 0.
        r.links.send(id, &ContainerClose { container_id: 0 });
    }
    station::return_player_grid(r, id, how);
    Ok(())
}

/// 收尾：光标、付款格先还，再问 `WindowClose`，最后还插件没收走的。
/// Wind up: the cursor and payments go back first, then `WindowClose` is asked, and last what the
/// plugin did not collect.
pub(super) fn finish(r: &mut Region, id: PlayerId, menu: &mut Menu, give: GiveBack) {
    let give = how(r, id, give);
    let carried = std::mem::take(&mut menu.carried);
    give_back(r, id, carried, give);
    if let Some(state) = menu.merchant.take() {
        for stack in state.payment {
            give_back(r, id, stack, give);
        }
    }
    let (opener, items, rules) = match &mut menu.target {
        Target::Window(window) => (
            window.opener.clone(),
            std::mem::take(&mut window.items),
            std::mem::take(&mut window.rules),
        ),
        Target::Merchant(merchant) => (merchant.opener.clone(), Vec::new(), Vec::new()),
        _ => return,
    };
    let mut taken = 0;
    let items = if r.extended_hooks.contains(abi::WINDOW_CLOSE)
        && let Some(local) = &mut r.plugins
    {
        local.closing.push(Closing {
            player: id,
            container: menu.container_id,
            owner: opener.owner,
            items,
            seen: 0,
            taken: 0,
        });
        crate::plugin::window_close(
            r,
            opener.owner,
            abi::WindowClose {
                player: crate::plugin::handle(id),
                window: menu.container_id,
                user: opener.user,
                reason: opener.reason,
                ..Default::default()
            },
        );
        let shut = r.plugins.as_mut().and_then(|local| local.closing.pop());
        let Some(shut) = shut else { return };
        taken = shut.taken;
        shut.items
    } else {
        items
    };
    let give = how(r, id, give);
    for (slot, (stack, rule)) in items.into_iter().zip(rules).enumerate() {
        if rule & abi::SLOT_PLACE != 0 && taken >> slot & 1 == 0 {
            give_back(r, id, stack, give);
        }
    }
    if let Some(next) = menu.next.take() {
        discard(r, id, *next, give);
    }
}

/// 一个 `WindowClose` 监听器返回了：正常返回时它读过的格子归它。
/// One `WindowClose` listener returned; when it succeeded the slots it read are its own.
pub(crate) fn settle(r: &mut Region, accept: bool) {
    if let Some(shut) = r
        .plugins
        .as_mut()
        .and_then(|local| local.closing.last_mut())
    {
        let seen = std::mem::take(&mut shut.seen);
        if accept {
            shut.taken |= seen;
        }
    }
}

/// 一次点击报成什么；`None` 是不用报。外层的 `None` 是官方也不理的包。
/// What a click is reported as, `None` when it is not; an outer `None` is a packet vanilla ignores.
#[allow(clippy::option_option)]
fn classify(packet: &ClickPacket, size: usize, len: usize) -> Option<Option<(u32, i32)>> {
    use ContainerInput::*;
    let (slot, button) = (i32::from(packet.slot), i32::from(packet.button));
    let known = match packet.input {
        Pickup | QuickMove | Throw | PickupAll => matches!(button, 0 | 1),
        Swap => is_hotbar_button(button) || button == 40,
        Clone => true,
        // 拖动的开头和结尾不带格子，每划过一格各报一次。
        // The start and end of a drag name no slot; each slot it crosses is reported once.
        QuickCraft if matches!(button & 3, 0 | 2) => return Some(None),
        QuickCraft => button & 3 == 1,
    };
    if !known {
        return None;
    }
    if slot == -999 {
        return matches!(packet.input, Pickup | QuickMove | Throw)
            .then_some(Some((abi::CLICK_OUTSIDE, -1)));
    }
    let index = usize::try_from(slot).ok().filter(|&index| index < len)?;
    Some(Some(match index.checked_sub(size) {
        None => (abi::CLICK_WINDOW, slot),
        // 自己背包按 `copy_slot` 的编号报。 / The own inventory is numbered as in `copy_slot`.
        Some(own) => (
            abi::CLICK_INVENTORY,
            if own < 27 { own + 9 } else { own - 27 } as i32,
        ),
    }))
}

/// 点了插件窗口：先问开窗的插件，没拦下就照格子的规则做，最后换上它在回调里开的窗口。
/// A click on a plugin window: the opening plugin is asked, an allowed click follows the slot
/// rules, and a window it opened meanwhile is shown last.
pub(super) fn click(r: &mut Region, id: PlayerId, packet: &ClickPacket) {
    let Some(menu) = r.menus.get_mut(&id) else {
        return;
    };
    let Target::Window(window) = &menu.target else {
        return;
    };
    if menu.container_id != packet.container_id {
        return;
    }
    let (opener, report) = (window.opener.clone(), window.report_inventory);
    let stale = packet.state_id != menu.state_id;
    let clicked = classify(packet, menu.container_size, menu.slots_len());
    if !valid(r, id, &opener) {
        // 下一刻就关掉。 / It closes on the next tick.
        return;
    }
    let Some(clicked) = clicked else {
        resend_current_menu(r, id);
        return;
    };
    let mut cancelled = false;
    if let Some((area, slot)) = clicked
        && (report || area != abi::CLICK_INVENTORY)
        && r.extended_hooks.contains(abi::WINDOW_CLICK)
    {
        if let Some(menu) = r.menus.get_mut(&id) {
            menu.clicking = true;
        }
        cancelled = crate::plugin::window_click(
            r,
            opener.owner,
            abi::WindowClick {
                player: crate::plugin::handle(id),
                window: packet.container_id,
                slot,
                input: packet.input as i32,
                button: i32::from(packet.button),
                region: area,
                user: opener.user,
                ..Default::default()
            },
        );
    }
    let Some(menu) = r
        .menus
        .get_mut(&id)
        .filter(|menu| menu.container_id == packet.container_id)
    else {
        // 回调里关掉或换掉了。客户端已经照自己的预测动过背包，发一遍真的。
        // Closed or replaced inside. The client already moved items by prediction, so resend.
        resend_current_menu(r, id);
        return;
    };
    menu.clicking = false;
    if cancelled {
        if packet.input != ContainerInput::QuickCraft {
            menu.quickcraft_status = 0;
            menu.quickcraft_slots.clear();
        }
    } else if !is_spectator(r, id) && valid(r, id, &opener) {
        apply(r, id, packet);
    }
    let Some(mut menu) = r.menus.remove(&id) else {
        return;
    };
    let next = menu.next.take();
    if next.is_none() {
        for (&slot, hash) in &packet.changed_slots {
            if let Some(remote) = usize::try_from(slot)
                .ok()
                .and_then(|slot| menu.remote_slots.get_mut(slot))
            {
                remote.receive(hash.clone());
            }
        }
        menu.remote_carried.receive(packet.carried.clone());
        if stale || is_spectator(r, id) {
            broadcast_full_state(r, id, &mut menu);
        } else {
            let slots = display(r, id, &menu);
            send_changes(r, id, &mut menu, &slots);
        }
        fix_anvil(r, id, &mut menu);
    }
    r.menus.insert(id, menu);
    if let Some(next) = next {
        if dead(r, id) {
            discard(r, id, *next, GiveBack::Ground);
        } else {
            show(r, id, *next);
        }
    }
}

fn apply(r: &mut Region, id: PlayerId, packet: &ClickPacket) {
    let Some(mut menu) = r.menus.remove(&id) else {
        return;
    };
    let Some(player) = r.players.get_mut(&id) else {
        r.menus.insert(id, menu);
        return;
    };
    // 丢东西可以被 `ItemDrop` 拦下，那时整次点击都不算。
    // `ItemDrop` may refuse a throw, and then the whole click is undone.
    let saved = (r.hook_mask & (1 << abi::ITEM_DROP) != 0)
        .then(|| (menu.clone(), player.inventory.clone()));
    let (mut thrown, mut sounds) = (Vec::new(), Vec::new());
    let Menu {
        kind,
        container_size,
        target,
        carried,
        quickcraft_status,
        quickcraft_type,
        quickcraft_slots,
        ..
    } = &mut menu;
    if let Target::Window(window) = target {
        let mut ctx = Ctx {
            kind: *kind,
            container_size: *container_size,
            container: &mut window.items,
            inventory: &mut player.inventory,
            carried,
            quickcraft_status,
            quickcraft_type,
            quickcraft_slots,
            creative: player.game_mode == GameMode::Creative,
            thrown: &mut thrown,
            merchant: None,
            rules: Some(Rules {
                cells: &window.rules,
                lock_inventory: window.lock_inventory,
            }),
            sounds: &mut sounds,
        };
        do_click(
            &mut ctx,
            i32::from(packet.slot),
            i32::from(packet.button),
            packet.input,
        );
    }
    if let Some((old_menu, old_inventory)) = saved
        && thrown.iter().any(|stack| {
            crate::plugin::drop_stack(
                &mut r.plugins,
                r.global.time.0,
                player,
                stack.item,
                stack.count,
            )
        })
    {
        menu = old_menu;
        player.inventory = old_inventory;
        thrown.clear();
        sounds.clear();
    }
    r.menus.insert(id, menu);
    for stack in thrown {
        crate::drops::throw_from_hand(r, id, stack);
    }
    bundle::send_sounds(r, id, &sounds);
}

/// 收纳袋选中的那件：自己能随便动的格子才认。 / Bundle selection, only in freely usable slots.
pub(super) fn select_bundle_item(menu: &mut Menu, slot: usize, index: i32) {
    if let Target::Window(window) = &mut menu.target
        && window.rules.get(slot) == Some(&abi::SLOT_FREE)
    {
        bundle_component::toggle_selected(&mut window.items[slot], index);
    }
}

/// 插件商人成交以后：记下用了几次，记统计，给经验球。
/// After trades with a plugin merchant: keep the uses, award the statistic, drop the experience.
pub(super) fn traded(
    r: &mut Region,
    id: PlayerId,
    menu: &mut Menu,
    offers: Vec<MerchantOffer>,
    trades: &[(usize, ItemStack)],
) {
    let Target::Merchant(merchant) = &mut menu.target else {
        return;
    };
    if trades.is_empty() {
        return;
    }
    merchant.offers = offers;
    let mut experience = 0;
    for (index, sold) in trades {
        experience += i64::from(merchant.offers[*index].xp);
        crate::item_use_stats::award_stat(
            r,
            id,
            crate::stats::Stat::new(crate::stats::StatKind::Crafted, sold.item),
            sold.count,
        );
    }
    if experience > 0
        && let Some(at) = r.players.get(&id).map(|p| p.position())
    {
        let (mut level, ticks) = r.block_level();
        let mut world = World::new(&mut level, ticks);
        mc_bamboo_blocks::entity::spawn_experience_orb(
            &mut world,
            Vec3::new(at.x, at.y + 0.5, at.z),
            experience.min(i64::from(i16::MAX)) as i32,
        );
        let effects = world.into_effects();
        crate::interaction::send_effects(r, None, &effects);
    }
    crate::merchant::send_offers(r, id, menu);
}

#[cfg(test)]
impl Menu {
    pub(crate) fn slot_count(&self) -> usize {
        self.station.as_ref().map_or(self.slots_len(), |station| {
            (0..).take_while(|&at| station.has_slot(at)).count()
        })
    }
}

/// 这份菜单（连同排在后面的）里真有主的东西，数总数用。成品预览不算。
/// Everything really held by a menu and any waiting one, for totals; result previews do not count.
#[cfg(test)]
pub(crate) fn held(menu: &Menu) -> Vec<ItemStack> {
    let mut all = vec![menu.carried().clone()];
    if let Some(station) = &menu.station {
        all.extend(station.clone().grids_to_return());
    }
    if let Target::Window(window) = &menu.target {
        all.extend(window.items.iter().cloned());
    }
    if let Some(merchant) = &menu.merchant {
        all.extend(merchant.payment.iter().cloned());
    }
    if let Some(next) = &menu.next {
        all.extend(held(&next.menu));
    }
    all
}
