//! 菜单：箱子窗口，按钮自带回调，不用记窗口号，也不用自己监听点击。
//! Menus: chest windows whose buttons carry their own callbacks, without tracking window numbers
//! or listening for clicks.
use super::{
    core::{Core, guard},
    error::{Error, Result, blame},
    item::{Icon, Stack},
    player::Player,
    server::Server,
    text::Text,
};
use crate::{Slot, Status, Window, abi};
use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex, PoisonError, atomic::AtomicU32},
};

/// 一次点击。 / One click.
#[derive(Clone, Copy)]
pub struct Press<'a> {
    /// 谁点的。 / Who clicked.
    pub player: Player<'a>,
    /// 右键。 / A right click.
    pub right: bool,
    /// 按着 Shift。 / With shift held.
    pub shift: bool,
    /// 第几格，从 0 起。 / The slot, counted from 0.
    pub slot: usize,
    window: i32,
}
impl<'a> Press<'a> {
    /// 这个菜单里一格现在的东西，看看玩家往 [`input`] 格里放了什么。只是看，东西还是玩家的。
    /// What a slot of this menu holds now, such as what the player put into an [`input`]. This only
    /// looks; the item stays the player's.
    #[track_caller]
    pub fn item(self, slot: usize) -> Result<Option<Stack<'a>>> {
        blame!(item(self.player, self.window, slot))
    }
}
fn item(player: Player<'_>, window: i32, slot: usize) -> Result<Option<Stack<'_>>> {
    let slot = i32::try_from(slot).map_err(|_| Status::INVALID)?;
    let found = player
        .server
        .core
        .api
        .window_item(player.handle(), window, slot);
    Stack::found(player.server, found)
}

/// 点完之后怎么办。 / What happens after a click.
#[allow(clippy::large_enum_variant, reason = "one per click, and never stored")]
pub enum After {
    /// 菜单留着。 / The menu stays.
    Stay,
    /// 关掉。 / It closes.
    Close,
    /// 关掉，然后以玩家身份执行一条命令，等级按 0 算，写了命名权限的照看权限。1.4 的 `run_command`，
    /// 服务端没接上时返回错误。
    /// It closes and the player runs a command at level 0, with named permissions still checked.
    /// Uses 1.4 `run_command` and fails where the server does not provide it.
    Run(String),
    /// 换成另一个菜单；标题和行数都一样时原地换，光标不会跳。
    /// Another menu takes its place. With the same title and size it changes in place, so the
    /// cursor does not jump.
    Open(Menu),
}
/// 按钮回调可以返回的东西。 / What button callbacks may return.
#[diagnostic::on_unimplemented(
    message = "按钮回调不能返回 `{Self}` / a button callback cannot return `{Self}`",
    label = "什么都不返回，或者返回 `After`、`Result<After>` / return nothing, `After` or `Result<After>`"
)]
pub trait Reply {
    /// 统一成 [`After`]。 / As an [`After`].
    fn into_after(self) -> Result<After>;
}
impl Reply for () {
    fn into_after(self) -> Result<After> {
        Ok(After::Stay)
    }
}
impl Reply for After {
    fn into_after(self) -> Result<After> {
        Ok(self)
    }
}
impl Reply for Result<After> {
    fn into_after(self) -> Result<After> {
        self
    }
}
impl Reply for Result {
    fn into_after(self) -> Result<After> {
        self.map(|()| After::Stay)
    }
}

type OnPress = Arc<dyn Fn(&'static Core, Press<'_>) -> Result<After> + Send + Sync>;
type OnClose = Arc<dyn Fn(&'static Core, Closed<'_>) -> Result + Send + Sync>;

/// 菜单里的一格。 / One slot of a menu.
#[derive(Clone)]
pub struct Button {
    icon: Option<Icon>,
    press: Option<OnPress>,
    rule: u8,
}
/// 会响应点击的格子。回调写成 `|me: &Self, press: Press| ..`。
/// A slot that reacts to clicks, with a callback like `|me: &Self, press: Press| ..`.
pub fn button<P: 'static, R: Reply>(
    icon: Icon,
    press: impl Fn(&P, Press<'_>) -> R + Send + Sync + 'static,
) -> Button {
    Button {
        icon: Some(icon),
        press: Some(Arc::new(move |core, at| {
            press(core.plugin()?, at).into_after()
        })),
        rule: abi::SLOT_LOCKED,
    }
}
/// 只看不点的格子。 / A slot just to look at.
pub fn show(icon: Icon) -> Button {
    Button {
        icon: Some(icon),
        press: None,
        rule: abi::SLOT_LOCKED,
    }
}
/// 玩家能放东西、拿东西的空格子。里面的东西一直是玩家的，关窗时还给他，除非 [`Menu::on_close`] 里收走。
/// An empty slot the player puts items into and takes them from. They stay the player's and return
/// on closing, unless [`Menu::on_close`] takes them.
pub fn input() -> Button {
    Button {
        icon: None,
        press: None,
        rule: abi::SLOT_FREE,
    }
}

/// 一个箱子菜单。 / A chest menu.
#[derive(Clone)]
pub struct Menu {
    title: Text,
    rows: u8,
    slots: BTreeMap<usize, Button>,
    pages: Option<Pages>,
    close: Option<OnClose>,
}
/// 分页的菜单：全部内容、现在第几页、作者另外摆的格子（每一页都在）。
/// A paged menu: everything it lists, the page it is on, and slots placed by hand, shown on all.
#[derive(Clone)]
struct Pages {
    all: Arc<[Button]>,
    at: usize,
    own: Arc<BTreeMap<usize, Button>>,
}
impl Menu {
    /// 1–6 行。 / One to six rows.
    pub fn chest(title: impl Into<Text>, rows: u8) -> Self {
        Self {
            title: title.into(),
            rows: rows.clamp(1, 6),
            slots: BTreeMap::new(),
            pages: None,
            close: None,
        }
    }
    /// 放一格，从 0 数，一行 9 格；超出范围的在打开时报错。
    /// Fills a slot, counted from 0 with 9 in a row. One out of range is an error on opening.
    #[must_use]
    pub fn put(mut self, slot: usize, button: Button) -> Self {
        self.slots.insert(slot, button);
        self
    }
    /// 一长串东西分页显示，最后一行是翻页键。另外 [`Self::put`] 的格子每一页都在，盖在上面。
    /// A long list by pages, with the last row to turn them. Slots you [`Self::put`] besides are on
    /// every page, on top.
    pub fn pages(title: impl Into<Text>, rows: u8, all: Vec<Button>) -> Self {
        let mut menu = Self::chest(title, rows.max(2));
        menu.pages = Some(Pages {
            all: all.into(),
            at: 0,
            own: Arc::default(),
        });
        menu
    }
    /// 关掉时来一次，玩家关的、掉线、被别的窗口换掉都来。[`input`] 格里的东西在这里
    /// [`Closed::take`] 收走，返回 `Err` 就一件都不收，全还给他。
    ///
    /// Runs once on closing, whether the player closed it, quit or another window took over.
    /// [`Closed::take`] collects items from [`input`] slots here; returning `Err` collects nothing
    /// and gives everything back.
    #[must_use]
    pub fn on_close<P: 'static, O: super::Outcome>(
        mut self,
        f: impl Fn(&P, Closed<'_>) -> O + Send + Sync + 'static,
    ) -> Self {
        self.close = Some(Arc::new(move |core, closed| {
            f(core.plugin()?, closed).into_result()
        }));
        self
    }
    /// 一个按钮都没有。 / Whether it has no button at all.
    pub fn is_empty(&self) -> bool {
        self.slots.is_empty() && self.pages.as_ref().is_none_or(|pages| pages.all.is_empty())
    }
    fn size(&self) -> usize {
        usize::from(self.rows) * 9
    }
    fn takes_items(&self) -> bool {
        self.slots
            .values()
            .any(|slot| slot.rule != abi::SLOT_LOCKED)
    }

    /// 把这一页摆出来，加上翻页键。 / Lays out the page with its turning buttons.
    fn laid_out(mut self, player: Player<'_>) -> Self {
        let Some(Pages { all, at, own }) = &self.pages else {
            return self;
        };
        let mut own = own.clone();
        if !self.slots.is_empty() {
            Arc::make_mut(&mut own).append(&mut self.slots);
        }
        let size = self.size() - 9;
        let last = all.len().saturating_sub(1) / size;
        let at = (*at).min(last);
        let mut slots: BTreeMap<_, _> = all
            .iter()
            .skip(at * size)
            .take(size)
            .cloned()
            .enumerate()
            .collect();
        let phrase = |key: &str, args: &[(&str, Text)]| player.phrase(key, args);
        let turn = |to: usize, key: &str| {
            let (title, rows, close) = (self.title.clone(), self.rows, self.close.clone());
            let pages = Pages {
                all: all.clone(),
                at: to,
                own: own.clone(),
            };
            Button {
                icon: Some(Icon::new("arrow").name(phrase(key, &[]))),
                press: Some(Arc::new(move |_, _| {
                    Ok(After::Open(Self {
                        title: title.clone(),
                        rows,
                        slots: BTreeMap::new(),
                        pages: Some(pages.clone()),
                        close: close.clone(),
                    }))
                })),
                rule: abi::SLOT_LOCKED,
            }
        };
        if at > 0 {
            slots.insert(size, turn(at - 1, "bamboo.previous"));
        }
        if at < last {
            slots.insert(size + 8, turn(at + 1, "bamboo.next"));
        }
        if last > 0 {
            let args = [("page", (at + 1).into()), ("pages", (last + 1).into())];
            let name = phrase("bamboo.page", &args);
            slots.insert(size + 4, show(Icon::new("paper").name(name)));
        }
        // 自己摆的在上面，可以盖住翻页键。 / Your own slots go on top and may cover the turning keys.
        slots.extend(own.iter().map(|(slot, button)| (*slot, button.clone())));
        self.slots = slots;
        self
    }
    fn build(&self, server: Server<'_>) -> Result<Vec<Slot>> {
        let mut slots = vec![Slot::EMPTY; self.size()];
        for (at, button) in &self.slots {
            let Some(slot) = slots.get_mut(*at) else {
                return Err(Error::new(format!(
                    "菜单只有 {} 格，没有第 {at} 格 / the menu has {0} slots and no slot {at}",
                    self.size()
                )));
            };
            let icon = button.icon.as_ref();
            *slot = Slot {
                item: icon
                    .map(|icon| icon.build(server))
                    .transpose()?
                    .map(Stack::raw),
                rule: button.rule,
            };
        }
        Ok(slots)
    }
    /// 打开，换掉他正开着的窗口。人死着、被别的插件拦下时告诉他现在打不开。
    /// Opens it in place of whatever window is open. When they are dead or another plugin refuses,
    /// they are told so.
    #[track_caller]
    pub fn open(self, player: Player<'_>) -> Result {
        blame!({
            let server = player.server;
            let core = server.core;
            let menu = self.laid_out(player);
            let slots = menu.build(server)?;
            let flags = match menu.takes_items() {
                true => abi::WINDOW_SETTLE_ON_CLOSE,
                false => abi::WINDOW_LOCK_INVENTORY,
            };
            let title = menu.title.json();
            let open = Arc::new(Open {
                menu: Mutex::new(Arc::new(menu)),
                strikes: AtomicU32::new(0),
            });
            // 打开的同时可能就有回调来问它，所以先登记。
            // Callbacks may ask for it while it opens, so it is listed first.
            let user = core.screens.send(open);
            let window = Window {
                title: &title,
                kind: abi::WINDOW_CHEST,
                flags,
                slots: &slots,
                user,
            };
            match core.api.open_window(player.handle(), window) {
                Ok(_) => Ok(()),
                Err(status) => {
                    core.screens.finish(user);
                    match status {
                        Status::REFUSED => {
                            Err(Error::say(player.phrase("bamboo.window_busy", &[])))
                        }
                        status => Err(status.into()),
                    }
                }
            }
        })
    }
    /// 能不能不关窗口直接换成 `next`。 / Whether `next` can take its place without reopening.
    fn becomes(&self, next: &Self) -> bool {
        self.rows == next.rows
            && self.title == next.title
            && !self.takes_items()
            && !next.takes_items()
            && match (&self.close, &next.close) {
                (None, None) => true,
                // 翻页前后是同一个。 / The same one across pages.
                (Some(a), Some(b)) => Arc::ptr_eq(a, b),
                _ => false,
            }
    }
}

/// 开着的一个窗口，`user` 指向名册里的它。 / An open window; `user` names it in the roster.
pub(super) struct Open {
    menu: Mutex<Arc<Menu>>,
    strikes: AtomicU32,
}
impl Open {
    fn menu(&self) -> Arc<Menu> {
        self.menu
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }
}

/// 一个菜单关掉了。 / A menu that closed.
#[derive(Clone, Copy)]
pub struct Closed<'a> {
    /// 谁的。 / Whose it was.
    pub player: Player<'a>,
    /// `CLOSED_*`：玩家关的、插件关的、被换掉、人走了。
    /// `CLOSED_*`: by the player, by a plugin, replaced, or the player left.
    pub reason: u32,
    window: i32,
}
impl<'a> Closed<'a> {
    /// 收走 [`input`] 格里的东西，空着是 `None`。没收的都还给玩家。
    /// Takes what is in an [`input`] slot, `None` when empty. What you leave goes back to the player.
    #[track_caller]
    pub fn take(self, slot: usize) -> Result<Option<Stack<'a>>> {
        blame!(item(self.player, self.window, slot))
    }
}

/// 名册里的一个窗口。隔着这层，没用菜单的插件里就没有菜单的代码。
/// A window in the roster. Behind this, a plugin without menus carries no menu code.
pub(super) trait Screen: Send + Sync {
    fn click(&self, core: &'static Core, click: &abi::WindowClick) -> Status;
    fn close(&self, core: &'static Core, close: &abi::WindowClose) -> Status;
}
pub(super) unsafe extern "C" fn clicked(event: *mut abi::EventHeader, user: u64) -> Status {
    let core = unsafe { &*(user as *const Core) };
    let click = unsafe { &*event.cast::<abi::WindowClick>() };
    // 不在名册里的是插件用旧接口开的。 / Not listed: opened through the lower-level API.
    match core.screens.get(click.user) {
        Some(open) => open.click(core, click),
        None => Status::OK,
    }
}
pub(super) unsafe extern "C" fn closed(event: *mut abi::EventHeader, user: u64) -> Status {
    let core = unsafe { &*(user as *const Core) };
    let close = unsafe { &*event.cast::<abi::WindowClose>() };
    match core.screens.finish(close.user) {
        Some(open) => open.close(core, close),
        None => Status::OK,
    }
}
impl Screen for Open {
    fn click(&self, core: &'static Core, click: &abi::WindowClick) -> Status {
        // 拖动和双击都跟在普通点击后面，按钮只认一次。
        // Drags and double clicks follow an ordinary click, and a button counts it once.
        let slot = usize::try_from(click.slot).unwrap_or(usize::MAX);
        if click.region != abi::CLICK_WINDOW || !matches!(click.input, 0..=2) {
            return Status::OK;
        }
        let menu = self.menu();
        let Some(press) = menu.slots.get(&slot).and_then(|slot| slot.press.as_ref()) else {
            return Status::OK;
        };
        let run = || {
            let player = Player::new(Server::new(core), click.player);
            let after = press(
                core,
                Press {
                    player,
                    right: click.button == 1,
                    shift: click.input == 1,
                    slot,
                    window: click.window,
                },
            )?;
            let close = || core.api.close_window(player.handle(), Some(click.window));
            match after {
                After::Stay => {}
                After::Close => close()?,
                After::Run(command) => {
                    let line = command.strip_prefix('/').unwrap_or(&command);
                    core.api.run_command(Some(player.handle()), 0, line, None)?;
                    close()?;
                }
                After::Open(next) if menu.becomes(&next) => {
                    let next = next.laid_out(player);
                    let slots: Vec<_> = (0..).zip(next.build(player.server)?).collect();
                    core.api
                        .set_window_slots(player.handle(), click.window, &slots)?;
                    *self.menu.lock().unwrap_or_else(PoisonError::into_inner) = Arc::new(next);
                }
                After::Open(next) => next.open(player)?,
            }
            Ok(())
        };
        guard(core, "menu button", &self.strikes, run, || click.player)
    }
    fn close(&self, core: &'static Core, close: &abi::WindowClose) -> Status {
        let menu = self.menu();
        let Some(on_close) = &menu.close else {
            return Status::OK;
        };
        let mut kept = true;
        let run = || {
            let closed = Closed {
                player: Player::new(Server::new(core), close.player),
                reason: close.reason,
                window: close.window,
            };
            on_close(core, closed).inspect_err(|_| kept = false)
        };
        let status = guard(core, "Menu::on_close", &self.strikes, run, || close.player);
        // `say` 的话对宿主是正常返回，但这里正常返回就等于收下了东西。
        // A spoken line counts as success for the host, which here would keep the items.
        match status {
            Status::OK if !kept => Status::REFUSED,
            status => status,
        }
    }
}
