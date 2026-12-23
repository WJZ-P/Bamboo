//! 事件里能读能改的数据：哪种事件能改什么写在类型上，不能改的事件没有这个方法。监听器正常返回才生效，
//! 观察者只能读。
//!
//! Event data that can be read and changed. What each event allows is part of its type, and others
//! lack the method. Changes count once the listener returns normally; observers only read.
use super::{
    error::{Result, blame},
    event::{Acting, On},
    id::PlayerId,
    item::Stack,
    math::Vec3,
    text::Text,
};
use crate::{ServerList, Status, abi, context::result};

macro_rules! editable {
    ($($name:ident)* => $($body:tt)*) => {
        editable!(@each [$($name)*] { $($body)* });
    };
    (@each [$($name:ident)*] $body:tt) => {
        $(editable!(@one $name $body);)*
    };
    (@one $name:ident { $($body:tt)* }) => {
        impl<'a, M> On<'a, abi::$name, M> { $($body)* }
    };
}

editable! { BlockExplode BlockFertilize SpongeAbsorb StructureGrow =>
    /// 这件事要改的格。 / The cells this is about to change.
    #[track_caller]
    pub fn cells(self) -> Result<Vec<abi::BlockPos>> { blame!(Ok(self.server.core.api.event_blocks()?)) }
    /// 只留下满足条件的格，其余的不动。 / Keeps the cells that pass; the rest stay as they are.
    #[track_caller]
    pub fn retain(self, keep: impl FnMut(&abi::BlockPos) -> bool) -> Result
    where
        M: Acting,
    { blame!(Ok(self.server.core.api.retain_event_blocks(keep)?)) }
}

editable! {
    FurnaceBurn BlockExp FurnaceExtract PlayerItemDamage CookStart BrewingFuel CompostItem
    BlockDamage BlockCanBuild PlayerBedEnter PlayerItemMend EntityDrops =>
    /// 现在的数值，包含前面监听器改过的。每种事件是什么意思见 `docs/plugin-api.md` 的「可编辑的事件数据」。
    /// The current amount, including earlier listeners' changes. See the editable event data in
    /// `docs/plugin-api.md` for what it means in each event.
    #[track_caller]
    pub fn amount(self) -> Result<i32> { blame!(Ok(self.server.core.api.event_amount()?)) }
    /// 换个数值；超出这种事件允许的范围返回错误。
    /// Changes the amount; values outside the event's range are an error.
    #[track_caller]
    pub fn set_amount(self, amount: i32) -> Result
    where
        M: Acting,
    { blame!(Ok(self.server.core.api.set_event_amount(amount)?)) }
}

editable! {
    BlockDropItem BlockShearEntity CrafterCraft BlockDispenseLoot PlayerHarvestBlock
    PlayerShearEntity PlayerFish EntityDrops =>
    /// 这件事产生的物品，带完整组件。 / The items it produces, with all their components.
    #[track_caller]
    pub fn items(self) -> Result<Vec<Stack<'a>>> { blame!({
        let api = self.server.core.api;
        let count = api.event_items()?.len() as u32;
        (0..count)
            .map(|at| Ok(Stack::new(self.server, api.event_item_copy(at)?)))
            .collect()
    }) }
    /// 换成这些物品，可以比原来多，最多 64 件；空的就是什么都不出。
    /// Produces these instead, up to 64 and possibly more than before; none for nothing at all.
    #[track_caller]
    pub fn set_items(self, items: &[Stack<'_>]) -> Result
    where
        M: Acting,
    { blame!({
        let items: Vec<_> = items.iter().map(|item| item.raw()).collect();
        Ok(self.server.core.api.set_event_item_copies(&items)?)
    }) }
}

editable! { PrepareResult CraftResult =>
    /// 成品，没有就是空。 / The result, `None` when there is none.
    #[track_caller]
    pub fn result(self) -> Result<Option<Stack<'a>>> { blame!(Stack::found(self.server, self.server.core.api.event_item_copy(0))) }
    /// 第几格材料，从 0 数。 / An ingredient cell, counted from 0.
    #[track_caller]
    pub fn ingredient(self, at: u32) -> Result<Option<Stack<'a>>> { blame!(Stack::found(self.server, self.server.core.api.event_grid(at))) }
    /// 换掉成品，材料照扣；`None` 是做不成。
    /// Replaces the result while still using the ingredients; `None` makes nothing.
    #[track_caller]
    pub fn set_result(self, item: Option<Stack<'_>>) -> Result
    where
        M: Acting,
    { blame!({
        let item = item.map(|item| item.raw());
        Ok(self.server.core.api.set_event_result(item)?)
    }) }
}

editable! { ContainerChange =>
    /// 变之前那一格的东西。 / What the slot held before.
    #[track_caller]
    pub fn old(self) -> Result<Option<Stack<'a>>> { blame!(Stack::found(self.server, self.server.core.api.event_item_copy(0))) }
    /// 变之后那一格的东西。 / What the slot holds now.
    #[track_caller]
    pub fn new_item(self) -> Result<Option<Stack<'a>>> { blame!(Stack::found(self.server, self.server.core.api.event_item_copy(1))) }
}

editable! { PlayerHurt EntityHurt EntityDeath ProjectileHit EntityDamaged =>
    /// 攻击用的那件物品，弹射物是发射它的那件；空手和环境伤害是空。
    /// The item attacked with, or the one a projectile was shot from; `None` for bare hands and
    /// the environment.
    #[track_caller]
    pub fn weapon(self) -> Result<Option<Stack<'a>>> { blame!(Stack::found(self.server, self.server.core.api.event_weapon())) }
}

editable! { PlayerHurt EntityHurt =>
    /// 现在的伤害，包含前面监听器改过的。 / The damage so far, including earlier changes.
    #[track_caller]
    pub fn damage(self) -> Result<f32> { blame!(Ok(self.server.core.api.event_damage()?)) }
    /// 改伤害，护甲和附魔之前的数。 / Changes the damage before armour and enchantments.
    #[track_caller]
    pub fn set_damage(self, amount: f32) -> Result
    where
        M: Acting,
    { blame!(Ok(self.server.core.api.set_event_damage(amount)?)) }
    /// 伤害来源：种类、攻击者、直接造成伤害的实体。
    /// The source: its type, the attacker and the entity that dealt it directly.
    #[track_caller]
    pub fn source(self) -> Result<abi::DamageInfo> { blame!(Ok(self.server.core.api.damage_source()?)) }
}

editable! { EntityKnockback PlayerVelocity =>
    /// 换掉整个速度，每轴最多 10。 / Replaces the whole velocity, at most 10 per axis.
    #[track_caller]
    pub fn set_velocity(self, to: impl Into<Vec3>) -> Result
    where
        M: Acting,
    { blame!(Ok(self.server.core.api.set_event_vector(to.into().into())?)) }
}

/// 这次死亡留下什么。可以连着写：`Outcome::default().keep_items().keep_experience()`。
/// What this death leaves. Chain them: `Outcome::default().keep_items().keep_experience()`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[must_use = "交给 `e.set_outcome(..)` 才生效 / pass it to `e.set_outcome(..)`"]
pub struct Outcome(u32);
impl Outcome {
    /// 背包留着。 / Keeps the inventory.
    pub fn keep_items(self) -> Self {
        Self(self.0 & !abi::DEATH_VANISH_ITEMS | abi::DEATH_KEEP_ITEMS)
    }
    /// 经验留着。 / Keeps the experience.
    pub fn keep_experience(self) -> Self {
        Self(self.0 | abi::DEATH_KEEP_EXPERIENCE)
    }
    /// 物品直接消失，不掉在地上。 / Items vanish instead of dropping.
    pub fn vanish_items(self) -> Self {
        Self(self.0 & !abi::DEATH_KEEP_ITEMS | abi::DEATH_VANISH_ITEMS)
    }
    /// 不进死亡界面，立刻重生。 / Respawns at once without the death screen.
    pub fn respawn_now(self) -> Self {
        Self(self.0 | abi::DEATH_RESPAWN_NOW)
    }
}
editable! { PlayerDeath =>
    /// 决定这一次死亡留下什么。 / Decides what this death leaves.
    #[track_caller]
    pub fn set_outcome(self, outcome: Outcome) -> Result
    where
        M: Acting,
    { blame!(Ok(self.server.core.api.set_death_outcome(outcome.0)?)) }
}

editable! { PlayerChat =>
    /// 换掉整句话，作为系统消息发出去，不再带签名。
    /// Replaces the whole line, sent as a system message without the signature.
    #[track_caller]
    pub fn replace(self, line: impl Into<Text>) -> Result
    where
        M: Acting,
    { blame!(Ok(self.server.core.api.replace_chat_json(&line.into().json())?)) }
    /// 只换显示的正文，签名照走，客户端会标成改过。1.4 的 `chat_content`，服务端没接上时返回错误。
    /// Replaces only the displayed body and keeps the signature; clients mark it as modified. Uses
    /// 1.4 `chat_content` and fails where the server does not provide it.
    #[track_caller]
    pub fn show_as(self, body: impl Into<Text>) -> Result
    where
        M: Acting,
    { blame!(Ok(self.server.core.api.chat_content(&body.into().json())?)) }
    /// 只发给这些人，发送者自己总收得到。1.4 的 `chat_recipients`，服务端没接上时返回错误。
    /// Sends it to these players only; the sender always sees it. Uses 1.4 `chat_recipients` and
    /// fails where the server does not provide it.
    #[track_caller]
    pub fn only_to(self, players: impl IntoIterator<Item = PlayerId>) -> Result
    where
        M: Acting,
    { blame!({
        let core = self.server.core;
        let handles = players.into_iter().map(|id| core.handle(id));
        let handles: Vec<_> = handles.filter(|handle| *handle != 0).collect();
        Ok(core.api.chat_recipients(&handles)?)
    }) }
}

editable! { SignEdit =>
    /// 玩家写的四行。 / The four lines the player wrote.
    pub fn lines(self) -> [&'a str; 4] {
        [self.first(), self.second(), self.third(), self.fourth()]
    }
    /// 换掉四行。1.4 的 `set_event_sign_lines`，服务端没接上时返回错误。
    /// Replaces the four lines. Uses 1.4 `set_event_sign_lines` and fails where the server does
    /// not provide it.
    #[track_caller]
    pub fn set_lines(self, lines: [Text; 4]) -> Result
    where
        M: Acting,
    { blame!({
        let lines = lines.map(|line| line.json());
        let lines = lines.each_ref().map(String::as_str);
        Ok(self.server.core.api.set_event_sign_lines(lines)?)
    }) }
}

editable! { Announcement =>
    /// 换成别的话。1.4 的 `set_event_text`，服务端没接上时返回错误。
    /// Announces something else. Uses 1.4 `set_event_text` and fails where the server does not
    /// provide it.
    #[track_caller]
    pub fn set_text(self, line: impl Into<Text>) -> Result
    where
        M: Acting,
    { blame!(Ok(self.server.core.api.set_event_text(&line.into().json())?)) }
}

editable! { RegionCross =>
    /// 是进去还是出来。 / Whether they enter rather than leave.
    pub fn is_entering(self) -> bool {
        self.entered != 0
    }
}

editable! { PreLogin LoginVerdict =>
    /// 拒绝登录，写明原因。更旧的服务端只收纯文字，样式会去掉。
    /// Refuses the login with a reason. Older servers take plain text only and drop the style.
    #[track_caller]
    pub fn deny(self, reason: impl Into<Text>) -> Result
    where
        M: Acting,
    { blame!({
        let reason = reason.into();
        let host = self.server.core.host();
        let json = reason.json();
        let styled = host.deny_login_json.map_or(Status::TOO_OLD, |deny| unsafe {
            deny(abi::Str::borrowed(&json))
        });
        match styled {
            Status::TOO_OLD | Status::UNAVAILABLE => {
                let reply = self.reply.ok_or(Status::REFUSED)?;
                // 早先的登录检查收纯文字，1.4 的那个收 JSON。
                // The early check takes plain text, the 1.4 one JSON.
                let text = if self.header.kind == abi::PRE_LOGIN {
                    reason.plain()
                } else {
                    json
                };
                result(unsafe { reply(abi::Str::borrowed(&text)) })?;
            }
            status => result(status)?,
        }
        self.cancelled.set(true);
        Ok(())
    }) }
}

editable! { ServerListPing =>
    /// 服务器列表里显示的各项。 / What the server list shows.
    #[track_caller]
    pub fn listing_fields(self) -> Result<ServerList> { blame!(Ok(serde_json::from_str(self.listing())?)) }
    /// 换掉显示的各项，只管这一次查询。有一项不合格就整份不改。
    /// Replaces what is shown for this query. One bad field leaves everything unchanged.
    #[track_caller]
    pub fn set_listing(self, listing: &ServerList) -> Result
    where
        M: Acting,
    { blame!({
        let reply = self.reply.ok_or(Status::REFUSED)?;
        let json = serde_json::to_string(listing)?;
        Ok(result(unsafe { reply(abi::Str::borrowed(&json)) })?)
    }) }
}
