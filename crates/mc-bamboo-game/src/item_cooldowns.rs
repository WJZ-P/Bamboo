//! `ItemCooldowns`：官方 `Player.getCooldowns()` 里那张按物品 / 冷却组记结束时刻的表。
//!
//! `ServerPlayerGameMode.useItem` 开头先问 `isOnCooldown(stack)`；26.3 的末影珍珠
//! 带 `use_cooldown` 组件（1 秒 = 20 刻），`ItemStack.use` 成功后由
//! `UseCooldown.apply` 挂上。`tick()` 每刻把 `tickCount` 加一，到点的条目删掉。
//!
//! Vanilla `ItemCooldowns`: the map of cooldown end times keyed by item or
//! cooldown group. `ServerPlayerGameMode.useItem` refuses while a stack is on
//! cooldown; a used ender pearl gets a 20-tick cooldown from its
//! `use_cooldown` component. `tick()` advances the clock and drops expired entries.

use std::collections::BTreeMap;

/// `UseCooldown.ticks()` 的键：显式冷却组优先，否则用物品注册表 ID。
///
/// `UseCooldown.ticks()` key: an explicit cooldown group, else the item id.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub enum CooldownKey {
    Item(i32),
    Group(String),
}

impl CooldownKey {
    /// Explicit groups use the same resource keys as default item groups. Keep
    /// known keys as numeric IDs internally; arbitrary custom groups stay strings.
    fn resolve(item: i32, group: Option<&str>) -> Self {
        match group {
            None => Self::Item(item),
            Some(name) => mc_bamboo_data::item_id_by_name(name)
                .map_or_else(|| Self::Group(name.to_owned()), Self::Item),
        }
    }

    /// `ClientboundCooldownPacket` 里的冷却组名：显式组原样，否则是物品的注册名。
    ///
    /// The group name in `ClientboundCooldownPacket`: an explicit group as is, else the
    /// item's registry name.
    pub fn group_name(&self) -> String {
        match self {
            Self::Group(name) => name.clone(),
            Self::Item(item) => mc_bamboo_data::items::ITEMS
                .get(*item as usize)
                .map_or("minecraft:air", |item| item.name)
                .to_owned(),
        }
    }
}

/// 一个玩家身上的物品冷却。所有倒计时都是相对刻数，跟着玩家整行搬岛。
///
/// One player's item cooldowns. All times are relative ticks, so the whole row
/// moves between islands without rebasing.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ItemCooldowns {
    tick_count: i32,
    cooldowns: BTreeMap<CooldownKey, i32>,
}

impl ItemCooldowns {
    pub fn is_empty(&self) -> bool {
        self.cooldowns.is_empty()
    }

    /// `isOnCooldown(stack)`：`getCooldownPercent(stack, 0) > 0`。
    pub fn is_on_cooldown(&self, item: i32, group: Option<&str>) -> bool {
        self.end_time(item, group)
            .is_some_and(|end| end > self.tick_count)
    }

    /// `addCooldown(stack, ticks)`：`endTime = tickCount + ticks`。
    pub fn add(&mut self, item: i32, group: Option<&str>, ticks: i32) {
        let key = CooldownKey::resolve(item, group);
        self.cooldowns
            .insert(key, self.tick_count.saturating_add(ticks));
    }

    /// `removeCooldown(group)`：原来有就返回 `true`。 / True when there was one.
    pub(crate) fn remove(&mut self, item: i32, group: Option<&str>) -> bool {
        let key = CooldownKey::resolve(item, group);
        self.cooldowns.remove(&key).is_some()
    }

    /// `tick()`：时钟加一，到点的条目移除。返回这一刻结束的冷却
    /// （`ServerItemCooldowns.onCooldownEnded` 要给它们各发一个 0 刻的冷却包）。
    ///
    /// `tick()`: advance the clock and drop expired entries. Returns the cooldowns that
    /// ended this tick (`ServerItemCooldowns.onCooldownEnded` sends a zero-tick packet each).
    pub fn tick(&mut self) -> Vec<CooldownKey> {
        self.tick_count = self.tick_count.saturating_add(1);
        let mut ended = Vec::new();
        self.cooldowns.retain(|key, end| {
            let keep = *end > self.tick_count;
            if !keep {
                ended.push(key.clone());
            }
            keep
        });
        ended
    }

    /// 还剩多少刻（`endTime - tickCount`），没有冷却时是 0。
    ///
    /// Ticks left (`endTime - tickCount`), or 0 without a cooldown.
    pub fn remaining(&self, item: i32, group: Option<&str>) -> i32 {
        self.end_time(item, group)
            .map_or(0, |end| (end - self.tick_count).max(0))
    }

    fn end_time(&self, item: i32, group: Option<&str>) -> Option<i32> {
        let key = CooldownKey::resolve(item, group);
        self.cooldowns.get(&key).copied()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn explicit_registry_names_and_default_item_groups_share_a_timer() {
        use mc_bamboo_data::items;
        let mut cooldowns = ItemCooldowns::default();
        let group = Some("minecraft:wind_charge");
        cooldowns.add(items::WIND_CHARGE, None, 10);
        assert_eq!(cooldowns.remaining(items::SNOWBALL, group), 10);
        cooldowns.add(items::SNOWBALL, group, 2);
        assert_eq!(cooldowns.remaining(items::WIND_CHARGE, None), 2);
        assert!(!cooldowns.is_on_cooldown(items::SNOWBALL, None));
        assert!(cooldowns.tick().is_empty());
        assert_eq!(cooldowns.tick(), [CooldownKey::Item(items::WIND_CHARGE)]);
        assert!(cooldowns.is_empty());
    }

    #[test]
    fn a_twenty_tick_cooldown_expires_on_the_twentieth_tick() {
        let mut cooldowns = ItemCooldowns::default();
        cooldowns.add(1265, None, 20);
        assert!(cooldowns.is_on_cooldown(1265, None));
        for _ in 0..19 {
            cooldowns.tick();
            assert!(cooldowns.is_on_cooldown(1265, None));
        }
        cooldowns.tick();
        assert!(!cooldowns.is_on_cooldown(1265, None));
    }

    #[test]
    fn a_reuse_restarts_the_cooldown_and_groups_are_shared() {
        let mut cooldowns = ItemCooldowns::default();
        cooldowns.add(1265, None, 20);
        for _ in 0..10 {
            cooldowns.tick();
        }
        cooldowns.add(1265, None, 20);
        for _ in 0..19 {
            cooldowns.tick();
        }
        assert!(cooldowns.is_on_cooldown(1265, None));
        cooldowns.add(7, Some("minecraft:ender_pearl"), 5);
        assert!(cooldowns.is_on_cooldown(9, Some("minecraft:ender_pearl")));
        assert!(!cooldowns.is_on_cooldown(9, None));
    }
}
