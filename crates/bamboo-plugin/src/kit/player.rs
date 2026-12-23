//! 回调里的玩家，和这次回调够得着多少。 / A player inside a callback, and how much is in reach.
use super::{
    error::{Result, blame},
    id::PlayerId,
    island::Island,
    item::{Holder, Stack},
    math::Vec3,
    server::Server,
    text::Text,
};
use crate::{PersistentKey, PersistentValue, ResourcePack, Status, TitleTimes, abi};
use std::{fmt, marker::PhantomData};

/// 回调能碰到多少世界状态。写在类型上，够不着的操作编译不过。
/// How much of the world a callback reaches. It is part of the type, so what is out of reach does
/// not compile.
pub trait Reach: 'static {
    /// 宿主 `context_kind` 对应的值，网络线程是 0。
    /// The host's `context_kind`, 0 on the network threads.
    const KIND: u8;
}
/// 能读到玩家资料的范围。 / Reaches that can read the player.
#[diagnostic::on_unimplemented(
    message = "这个回调里读不到玩家资料 / this callback cannot read the player",
    label = "`{Self}` 借不到玩家 / `{Self}` does not lend the player",
    note = "用 `player.defer(|me: &Self, player| ..)` 推到下一刻，那时能读写整个玩家 / use `player.defer(|me: &Self, player| ..)` to continue next tick with the whole player"
)]
pub trait Sees: Reach {}
/// 能读方块的范围。 / Reaches that can read blocks.
#[diagnostic::on_unimplemented(
    message = "这个回调里读不到方块 / this callback cannot read blocks",
    note = "用 `server.at(dim, chunk).run(..)` 投到那里去读 / read them from `server.at(dim, chunk).run(..)`"
)]
pub trait Looks: Reach {}
/// 借到了整个岛。 / The whole island is borrowed.
#[diagnostic::on_unimplemented(
    message = "这个回调只借到部分状态，够不着整座岛 / this callback borrows only part of the state, not the whole island",
    label = "`{Self}` 够不着背包、血量、方块写入这些 / `{Self}` does not reach inventories, health or block writes",
    note = "用 `player.defer(|me: &Self, player| ..)` 推到下一刻，那时能读写整个玩家 / use `player.defer(|me: &Self, player| ..)` to continue next tick with the whole player"
)]
pub trait Whole: Sees + Looks {}

macro_rules! reach {
    ($($(#[$doc:meta])* $name:ident = $kind:expr, $($can:ident)*;)*) => {$(
        $(#[$doc])* pub struct $name;
        impl Reach for $name { const KIND: u8 = $kind; }
        $(impl $can for $name {})*
    )*};
}
reach! {
    /// 完整的岛：玩家、方块、实体、背包都能同步读写。
    /// The whole island: players, blocks, entities and inventories, read and written in place.
    Full = abi::CONTEXT_ISLAND, Sees Looks Whole;
    /// 正在放方块：能读方块和放的那个人。 / A placement: its blocks and the one placing them.
    Placing = abi::CONTEXT_PLACING, Sees Looks;
    /// 只借到事件里的那名玩家，只能读。 / Only the event's player, read-only.
    Subject = abi::CONTEXT_SUBJECT, Sees;
    /// 只借到实体快照。 / Only an entity snapshot.
    Mob = abi::CONTEXT_ENTITY, ;
    /// 只能读方块。 / Blocks only, read-only.
    Blocks = abi::CONTEXT_BLOCKS, Looks;
    /// 没有借任何岛。 / No island at all.
    Nowhere = abi::CONTEXT_GLOBAL, ;
    /// 网络线程，没有世界。 / A network thread without a world.
    Wire = 0, ;
}

/// 一名在线玩家，只在这次回调里有效，要存起来就存 [`Self::id`]。`R` 是这次回调够得着的范围，缺省是
/// 整座岛。发消息、标题、声音、踢人这些任何范围都行，不在本岛由宿主转交。
///
/// An online player, valid for this callback only; store [`Self::id`] instead. `R` is how much this
/// callback reaches, the whole island by default. Messages, titles, sounds and kicks work with any
/// reach, and the host forwards them to other islands.
pub struct Player<'a, R = Full> {
    pub(super) server: Server<'a>,
    handle: abi::Handle,
    /// 已经知道时就不用再问。 / Saves asking when already known.
    id: PlayerId,
    reach: PhantomData<fn() -> R>,
}
/// 只知道他在线的一名玩家，[`Server::online`] 给的就是。
/// A player only known to be online, as [`Server::online`] gives.
pub type Seat<'a> = Player<'a, Nowhere>;

impl<R> Clone for Player<'_, R> {
    fn clone(&self) -> Self {
        *self
    }
}
impl<R> Copy for Player<'_, R> {}
impl<R> fmt::Debug for Player<'_, R> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Player({})", self.id())
    }
}

/// 任何回调里都行的。 / Possible in every callback.
impl<'a, R> Player<'a, R> {
    pub(super) fn new(server: Server<'a>, handle: abi::Handle) -> Self {
        Self::known(server, handle, PlayerId::NOBODY)
    }
    pub(super) fn known(server: Server<'a>, handle: abi::Handle, id: PlayerId) -> Self {
        Self {
            server,
            handle,
            id,
            reach: PhantomData,
        }
    }
    /// 可以存起来的身份。 / The identity to store.
    pub fn id(self) -> PlayerId {
        if let Some(id) = self.id.some() {
            return id;
        }
        let id = self.server.core.identify(self.handle);
        id.unwrap_or(PlayerId::NOBODY)
    }
    /// 名字。 / Their name.
    pub fn name(self) -> String {
        let api = self.server.core.api;
        api.player_name(self.handle)
            .or_else(|_| api.known_name(self.id().uuid()))
            .unwrap_or_else(|_| "?".into())
    }
    /// 旧接口要的句柄。 / The handle the lower-level API takes.
    pub fn handle(self) -> abi::Handle {
        self.handle
    }
    /// 所在的服务端。 / The server.
    pub fn server(self) -> Server<'a> {
        self.server
    }
    /// 客户端的语言，例如 `zh_cn`。 / The client's language, such as `zh_cn`.
    pub fn language(self) -> String {
        self.server.core.language(self.handle)
    }
    /// 有没有命名权限。 / Whether they hold a permission node.
    pub fn has(self, node: &str) -> bool {
        let held = self.server.core.api.has_permission(self.handle, node);
        held.unwrap_or(false)
    }
    /// 用他的语言写的一句，见 [`Messages`](super::Messages)。
    /// A phrase in their language, see [`Messages`](super::Messages).
    pub fn phrase(self, key: &str, args: &[(&str, Text)]) -> Text {
        self.server.core.phrase(self.handle, key, args)
    }
    /// 用他的语言说一句：`player.tell("shop.bought", &[("item", name)])`。
    /// Tells them a phrase in their language: `player.tell("shop.bought", &[("item", name)])`.
    #[track_caller]
    pub fn tell(self, key: &str, args: &[(&str, Text)]) -> Result {
        blame!(self.send(self.phrase(key, args)))
    }
    /// 聊天栏消息。 / A chat message.
    #[track_caller]
    pub fn send(self, text: impl Into<Text>) -> Result {
        blame!(Ok(self.server.core.tell(self.handle, &text.into())?))
    }
    /// 快捷栏上方的一行字。 / A line above the hotbar.
    #[track_caller]
    pub fn action_bar(self, text: impl Into<Text>) -> Result {
        blame!({
            let json = text.into().json();
            Ok(self.server.core.api.action_bar_json(self.handle, &json)?)
        })
    }
    /// 屏幕中央的标题和副标题，时间按客户端现在的。
    /// A title and subtitle with the client's current timing.
    #[track_caller]
    pub fn title(self, title: impl Into<Text>, subtitle: impl Into<Text>) -> Result {
        blame!(self.title_for(title, subtitle, TitleTimes::KEEP))
    }
    /// 同上，自己定淡入、停留、淡出几刻。 / As above with your own timing in ticks.
    #[track_caller]
    pub fn title_for(
        self,
        title: impl Into<Text>,
        subtitle: impl Into<Text>,
        times: TitleTimes,
    ) -> Result {
        blame!({
            let (title, subtitle) = (title.into().json(), subtitle.into().json());
            let api = self.server.core.api;
            Ok(api.title_json(self.handle, Some(&title), Some(&subtitle), times)?)
        })
    }
    /// 收起标题。 / Clears the title.
    #[track_caller]
    pub fn clear_title(self) -> Result {
        blame!(Ok(self.server.core.api.clear_title(self.handle, false)?))
    }
    /// 只给他看的侧栏，最多 15 行。每次给整份，只有变了的行会发出去，每刻都调也行。
    /// A sidebar only they see, 15 lines at most. Give all of it each time; only changed lines are
    /// sent, so calling every tick is fine.
    #[track_caller]
    pub fn sidebar<L: Into<Text>>(
        self,
        title: impl Into<Text>,
        lines: impl IntoIterator<Item = L>,
    ) -> Result {
        blame!({
            let title = title.into().json();
            let lines: Vec<_> = lines.into_iter().map(|line| line.into().json()).collect();
            let lines: Vec<_> = lines.iter().map(String::as_str).collect();
            let api = self.server.core.api;
            Ok(api.set_sidebar(self.handle, Some(&title), &lines)?)
        })
    }
    /// 撤掉自己的侧栏。 / Withdraws your sidebar.
    #[track_caller]
    pub fn clear_sidebar(self) -> Result {
        blame!(Ok(self.server.core.api.set_sidebar(
            self.handle,
            None,
            &[]
        )?))
    }
    /// 只改经验条的样子，做倒计时用；两个都是 `None` 时恢复真的。
    /// Changes only what the experience bar shows, for countdowns; two `None`s restore it.
    #[track_caller]
    pub fn show_experience(self, level: Option<i32>, progress: Option<f32>) -> Result {
        blame!({
            let api = self.server.core.api;
            Ok(api.show_experience(self.handle, level, progress)?)
        })
    }
    /// 推送资源包，结果来 `ResourcePackStatus`。
    /// Offers a resource pack; `ResourcePackStatus` tells the outcome.
    #[track_caller]
    pub fn resource_pack(self, pack: ResourcePack<'_>) -> Result {
        blame!({
            let api = self.server.core.api;
            Ok(api.send_resource_pack(self.handle, pack)?)
        })
    }
    /// 回调结束后断开他。 / Disconnects them once the callback ends.
    #[track_caller]
    pub fn kick(self, reason: impl Into<Text>) -> Result {
        blame!({
            let json = reason.into().json();
            Ok(self.server.core.api.kick_json(self.handle, &json)?)
        })
    }
    /// 让他对别人隐身，再现身传 `false`；按身份记，重进还在。1.4 的 `set_hidden`，服务端没接上时返回
    /// 错误。
    ///
    /// Hides them from others, or shows them again. Remembered across logins. Uses 1.4
    /// `set_hidden` and fails where the server does not provide it.
    #[track_caller]
    pub fn set_hidden(self, hidden: bool) -> Result {
        blame!({
            let what = abi::HIDE_BODY | abi::HIDE_LISTED | abi::HIDE_PHYSICAL | abi::HIDE_ANNOUNCED;
            let api = self.server.core.api;
            Ok(api.set_hidden(self.handle, if hidden { what } else { 0 })?)
        })
    }
    /// 有插件把他隐身了，给别人看的名单里不该有他。
    /// Some plugin hides them, so lists shown to others should leave them out.
    pub fn is_hidden(self) -> bool {
        let row = self.server.core.api.player_by_uuid(self.id().uuid());
        row.is_ok_and(|row| row.hidden != 0)
    }
}

// 约束写在方法上而不是 impl 上：范围不够时编译器报的才是上面那几句。
// Bounds sit on the methods, not the impl, so too little reach reports the messages above.
impl<'a, R: Reach> Player<'a, R> {
    /// UUID、维度、坐标、游戏模式。 / UUID, dimension, coordinates and game mode.
    #[track_caller]
    pub fn info(self) -> Result<abi::PlayerInfo>
    where
        R: Sees,
    {
        blame!(Ok(self.server.core.api.player(self.handle)?))
    }
    /// 所在位置。 / Where they are.
    #[track_caller]
    pub fn location(self) -> Result<abi::Location>
    where
        R: Sees,
    {
        blame!({
            let info = self.info()?;
            Ok(abi::Location {
                dimension: info.dimension,
                x: info.x,
                y: info.y,
                z: info.z,
            })
        })
    }
    /// 朝向、姿态、手上第几格、延迟。 / Where they look, their pose, held slot and latency.
    #[track_caller]
    pub fn view(self) -> Result<abi::PlayerView>
    where
        R: Sees,
    {
        blame!(Ok(self.server.core.api.player_view(self.handle)?))
    }
    /// 只给他听的一声，在他耳边。 / A sound only they hear, right where they are.
    #[track_caller]
    pub fn sound(self, sound: &str, volume: f32, pitch: f32) -> Result
    where
        R: Sees,
    {
        blame!({
            let (at, only) = (self.location()?, [self.handle]);
            let source = abi::SOURCE_MASTER;
            let api = self.server.core.api;
            Ok(api.sound_at(at, sound, source, volume, pitch, Some(&only))?)
        })
    }

    /// 所在的岛。 / The island they are on.
    pub fn island(self) -> Island<'a>
    where
        R: Whole,
    {
        Island::new(self.server)
    }
    /// 随存档保存的数据目标，给旧接口用。
    /// The data target saved with the player, for the lower-level API.
    pub fn data(self) -> abi::DataTarget
    where
        R: Whole,
    {
        abi::DataTarget::player(self.handle)
    }
    /// 读一项随存档走的数据，没有就是空。 / Reads data saved with the player, if any.
    #[track_caller]
    pub fn read<T: PersistentValue>(self, key: &PersistentKey<'_, T>) -> Result<Option<T>>
    where
        R: Whole,
    {
        blame!(Ok(key.get(self.server.core.api, self.data())?))
    }
    /// 写一项随存档走的数据。 / Writes data saved with the player.
    #[track_caller]
    pub fn write<T: PersistentValue>(self, key: &PersistentKey<'_, T>, value: &T) -> Result
    where
        R: Whole,
    {
        blame!(Ok(key.set(self.server.core.api, self.data(), value)?))
    }

    /// 背包，格号同原版：0–35 背包、36–39 靴到盔、40 副手、98 手里那件。
    /// The inventory with the usual slots: 0-35 inventory, 36-39 boots to helmet, 40 off hand and
    /// 98 for the held item.
    pub fn items(self) -> Holder<'a>
    where
        R: Whole,
    {
        Holder::new(self.server, abi::DataTarget::player(self.handle))
    }
    /// 手里那件。 / The held item.
    #[track_caller]
    pub fn held(self) -> Result<Option<Stack<'a>>>
    where
        R: Whole,
    {
        blame!(self.items().slot(HELD))
    }
    /// 给一件东西，放不下的掉在脚边。 / Gives an item, dropping what does not fit.
    #[track_caller]
    pub fn give(self, item: Stack<'_>) -> Result
    where
        R: Whole,
    {
        blame!({
            let (api, count) = (self.server.core.api, item.count()?);
            let to = self.data();
            api.give_item(to, item.raw(), count, abi::GIVE_DROP_REST)?;
            Ok(())
        })
    }
    /// 正好收走这么多件同样的东西；不够就一件不拿，返回 `false`。
    /// Takes exactly this many of the same item, or none and returns `false` when there are too few.
    #[track_caller]
    pub fn take(self, item: Stack<'_>, count: i32) -> Result<bool>
    where
        R: Whole,
    {
        blame!(self.items().take(item, count))
    }

    /// 血量，满血一般是 20。 / Health, usually 20 when full.
    #[track_caller]
    pub fn health(self) -> Result<f32>
    where
        R: Whole,
    {
        blame!(Ok(self.server.core.api.health(self.handle)?))
    }
    /// 改血量，0 就死了。 / Sets the health; 0 kills.
    #[track_caller]
    pub fn set_health(self, health: f32) -> Result
    where
        R: Whole,
    {
        blame!(Ok(self.server.core.api.set_health(self.handle, health)?))
    }
    /// 饥饿和饱和度。 / Hunger and saturation.
    #[track_caller]
    pub fn food(self) -> Result<abi::Food>
    where
        R: Whole,
    {
        blame!(Ok(self.server.core.api.food(self.handle)?))
    }
    /// 改饥饿和饱和度，喂饱是 `(20, 5.0)`。 / Sets hunger and saturation, `(20, 5.0)` when fed.
    #[track_caller]
    pub fn set_food(self, level: i32, saturation: f32) -> Result
    where
        R: Whole,
    {
        blame!({
            let food = abi::Food { level, saturation };
            Ok(self.server.core.api.set_food(self.handle, food)?)
        })
    }
    /// 等级、总点数和进度。 / Level, total points and progress.
    #[track_caller]
    pub fn experience(self) -> Result<abi::Experience>
    where
        R: Whole,
    {
        blame!(Ok(self.server.core.api.experience(self.handle)?))
    }
    /// 按官方公式给经验点，负数是扣。 / Gives experience points by the vanilla rules, or takes them.
    #[track_caller]
    pub fn give_experience(self, points: i32) -> Result
    where
        R: Whole,
    {
        blame!(Ok(self
            .server
            .core
            .api
            .give_experience(self.handle, points)?))
    }
    /// 换游戏模式：0 生存、1 创造、2 冒险、3 旁观。
    /// Changes the game mode: 0 survival, 1 creative, 2 adventure and 3 spectator.
    #[track_caller]
    pub fn set_game_mode(self, mode: u8) -> Result
    where
        R: Whole,
    {
        blame!(Ok(self.server.core.api.set_game_mode(self.handle, mode)?))
    }
    /// 允不允许飞。只管自己给的，创造模式照样能飞，下线和插件停用时收回。
    /// Allows flight, or takes back only what you gave. Creative players still fly, and it ends on
    /// quit and when the plugin is disabled.
    #[track_caller]
    pub fn set_flight(self, allowed: bool) -> Result
    where
        R: Whole,
    {
        blame!({
            // 收回时不能还留着「正在飞」；允许时不动他现在的姿态。
            // Withdrawing must not leave them flying; allowing keeps what they do now.
            let flying = allowed && self.view()?.flags & abi::VIEW_FLYING != 0;
            let api = self.server.core.api;
            Ok(api.set_flight(self.handle, allowed, flying, None)?)
        })
    }
    /// 身上全部效果。 / All active effects.
    #[track_caller]
    pub fn effects(self) -> Result<Vec<abi::MobEffect>>
    where
        R: Whole,
    {
        blame!(Ok(self.server.core.api.effects(self.data())?))
    }
    /// 施加效果，`effect` 是注册名，`level` 从 1 数，`ticks` -1 是一直有。
    /// Applies an effect by registry key. `level` counts from 1 and -1 ticks last forever.
    #[track_caller]
    pub fn add_effect(self, effect: &str, level: u8, ticks: i32) -> Result
    where
        R: Whole,
    {
        blame!({
            let api = self.server.core.api;
            let effect = abi::MobEffect {
                id: api.registry_id(abi::REGISTRY_EFFECT, effect)?,
                duration: ticks,
                amplifier: level.saturating_sub(1),
                ambient: 0,
                particles: 1,
                icon: 1,
            };
            Ok(api.add_effect(self.handle, effect)?)
        })
    }
    /// 去掉一种效果，本来没有也不算错。 / Removes an effect; not having it is no error.
    #[track_caller]
    pub fn remove_effect(self, effect: &str) -> Result
    where
        R: Whole,
    {
        blame!({
            let api = self.server.core.api;
            let id = api.registry_id(abi::REGISTRY_EFFECT, effect)?;
            match api.remove_effect(self.handle, id) {
                Err(Status::NOT_FOUND) | Ok(()) => Ok(()),
                Err(status) => Err(status.into()),
            }
        })
    }
    /// 去掉全部效果。 / Removes every effect.
    #[track_caller]
    pub fn clear_effects(self) -> Result
    where
        R: Whole,
    {
        blame!({
            for effect in self.effects()? {
                self.server.core.api.remove_effect(self.handle, effect.id)?;
            }
            Ok(())
        })
    }
    /// 在现有速度上推一把。 / Pushes them, adding to their velocity.
    #[track_caller]
    pub fn push(self, by: impl Into<Vec3>) -> Result
    where
        R: Whole,
    {
        blame!(Ok(self
            .server
            .core
            .api
            .push(self.data(), by.into().into())?))
    }
    /// 造成伤害，和 `/damage` 同一条路，返回打掉多少。
    /// Damages them the way `/damage` does and returns how much they lost.
    #[track_caller]
    pub fn hurt(self, amount: f32, kind: &str, by: Option<Player<'_>>) -> Result<f32>
    where
        R: Whole,
    {
        blame!(super::island::hurt(
            self.server.core,
            self.data(),
            amount,
            kind,
            by
        ))
    }
    /// 让正死着的人重生，`None` 是官方规则定的地方。`PlayerDeath` 里要先 [`Self::defer`]。
    /// Respawns a dead player, at the vanilla place for `None`. In `PlayerDeath`, [`Self::defer`]
    /// first.
    #[track_caller]
    pub fn respawn(self, at: Option<abi::Location>) -> Result
    where
        R: Whole,
    {
        blame!(Ok(self.server.core.api.respawn(self.handle, at)?))
    }
    /// 把几部分存成一份数据，`parts` 是 `PART_*` 相加，进小游戏前存背包用。写回去见
    /// [`Flow::restore`](super::Flow::restore)。
    ///
    /// Saves parts of the player, a sum of `PART_*`, such as the inventory before a minigame.
    /// [`Flow::restore`](super::Flow::restore) puts them back.
    #[track_caller]
    pub fn capture(self, parts: u32) -> Result<Vec<u8>>
    where
        R: Whole,
    {
        blame!(Ok(self
            .server
            .core
            .api
            .capture_player(self.handle, parts)?))
    }
}
pub(super) const HELD: i32 = 98;
