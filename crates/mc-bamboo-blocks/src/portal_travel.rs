//! 实体过下界传送门的计时：官方 `PortalProcessor`，以及 `Entity.setAsInsidePortal`、
//! `handlePortal`、`setPortalCooldown`、`getDimensionChangingDelay` 和
//! `NetherPortalBlock.getPortalTransitionTime` 里和计时有关的部分。玩家和非玩家实体共用。
//!
//! Nether portal timing shared by players and other entities: vanilla
//! `PortalProcessor` plus the timing parts of `Entity.setAsInsidePortal`,
//! `handlePortal`, `setPortalCooldown`, `getDimensionChangingDelay` and
//! `NetherPortalBlock.getPortalTransitionTime`.

use mc_bamboo_core::BlockPos;

/// 实体在换维度冷却上属于哪一类（官方 `getDimensionChangingDelay` 的各个覆盖）。
///
/// Which `getDimensionChangingDelay` override an entity uses.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DelayKind {
    /// `Player`：10。
    Player,
    /// `VehicleEntity`（矿车、船）：10，不看乘客。
    ///
    /// `VehicleEntity` (minecarts, boats): 10 regardless of passengers.
    Vehicle,
    /// `Projectile`：2。
    Projectile,
    /// 其余实体（`Entity`）：第一个乘客是玩家时取玩家的值，否则 300。
    ///
    /// Every other entity: the player's value when the first passenger is a
    /// player, otherwise 300.
    Other { first_passenger_is_player: bool },
}

impl DelayKind {
    /// `getDimensionChangingDelay`。
    pub fn dimension_changing_delay(self) -> i32 {
        match self {
            Self::Player | Self::Vehicle => 10,
            Self::Projectile => 2,
            Self::Other {
                first_passenger_is_player: true,
            } => 10,
            Self::Other {
                first_passenger_is_player: false,
            } => 300,
        }
    }
}

/// `NetherPortalBlock.getPortalTransitionTime`：玩家取游戏规则
/// `players_nether_portal_creative_delay`（无敌时）或 `players_nether_portal_default_delay`，
/// 下限 0；非玩家是 0。
///
/// `NetherPortalBlock.getPortalTransitionTime`: players use the creative
/// delay rule when invulnerable, otherwise the default delay rule, floored at
/// 0; other entities 0.
pub fn transition_time(
    player_invulnerable: Option<bool>,
    default_delay: i32,
    creative_delay: i32,
) -> i32 {
    match player_invulnerable {
        Some(true) => creative_delay.max(0),
        Some(false) => default_delay.max(0),
        None => 0,
    }
}

/// `PortalProcessor`：这一次站进门里的计时。
///
/// `PortalProcessor`: the timer of one stay in a portal.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PortalProcess {
    /// `entryPosition`：实体碰到的那格传送门方块。
    ///
    /// `entryPosition`: the portal block the entity touched.
    pub entry: BlockPos,
    /// `portalTime`。
    pub time: i32,
    /// `insidePortalThisTick`。
    pub inside_this_tick: bool,
}

/// 实体身上和传送门有关的状态：`portalCooldown` 和 `portalProcess`。换维度时整份跟着走
/// （官方 `restoreFrom` 把两者都抄到新对象上）。
///
/// The portal state on an entity: `portalCooldown` and `portalProcess`. It
/// travels with the entity across dimensions (vanilla `restoreFrom` copies
/// both onto the new object).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct PortalState {
    /// `portalCooldown`。
    pub cooldown: i32,
    /// `portalProcess`；只有下界传送门这一种，所以不记是哪种门。
    ///
    /// `portalProcess`; only the nether portal uses it, so the portal kind is
    /// not stored.
    pub process: Option<PortalProcess>,
}

impl PortalState {
    /// `isOnPortalCooldown`。
    pub fn on_cooldown(&self) -> bool {
        self.cooldown > 0
    }

    /// `Entity.setAsInsidePortal`（`NetherPortalBlock.entityInside` 已经核对过
    /// `canUsePortal(false)`）：冷却中就把冷却重置成满值；否则开始计时，或者在这一刻第一次
    /// 碰到门时换入口格。
    ///
    /// `Entity.setAsInsidePortal` (`NetherPortalBlock.entityInside` already
    /// checked `canUsePortal(false)`): on cooldown the cooldown is refilled;
    /// otherwise the timer starts, or the entry block moves on the first touch
    /// of this tick.
    pub fn set_inside(&mut self, entry: BlockPos, delay: DelayKind) {
        if self.on_cooldown() {
            self.cooldown = delay.dimension_changing_delay();
            return;
        }
        match &mut self.process {
            None => {
                self.process = Some(PortalProcess {
                    entry,
                    time: 0,
                    inside_this_tick: true,
                });
            }
            Some(process) if !process.inside_this_tick => {
                process.entry = entry;
                process.inside_this_tick = true;
            }
            Some(_) => {}
        }
    }

    /// `Entity.handlePortal` 的计时部分：冷却减一；这一刻在门里且 `can_use`
    /// （`canUsePortal(false)`：不是乘客、活着）时累计，旧值到了 `transition` 就设冷却并返回
    /// 入口格，调用方接着解析目的地；不在门里时每刻减 4，减到 0 清掉。
    ///
    /// The timing part of `Entity.handlePortal`: the cooldown counts down; a
    /// tick inside the portal with `can_use` (`canUsePortal(false)`: not a
    /// passenger, alive) advances the timer, and once the old value reaches
    /// `transition` the cooldown is set and the entry block returned for the
    /// caller to resolve the destination; a tick outside decays the timer by
    /// 4 and clears it at 0.
    pub fn tick(&mut self, can_use: bool, transition: i32, delay: DelayKind) -> Option<BlockPos> {
        if self.on_cooldown() {
            self.cooldown -= 1;
        }
        let process = self.process.as_mut()?;
        let fire = if process.inside_this_tick {
            process.inside_this_tick = false;
            if can_use {
                let old = process.time;
                process.time = process.time.wrapping_add(1);
                old >= transition
            } else {
                false
            }
        } else {
            process.time = (process.time - 4).max(0);
            false
        };
        if fire {
            let entry = process.entry;
            self.cooldown = delay.dimension_changing_delay();
            return Some(entry);
        }
        if process.time <= 0 {
            self.process = None;
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const AT: BlockPos = BlockPos::new(3, 64, -2);
    const NEXT: BlockPos = BlockPos::new(4, 64, -2);
    const MOB: DelayKind = DelayKind::Other {
        first_passenger_is_player: false,
    };

    #[test]
    fn delays_follow_the_overrides() {
        assert_eq!(DelayKind::Player.dimension_changing_delay(), 10);
        assert_eq!(DelayKind::Vehicle.dimension_changing_delay(), 10);
        assert_eq!(DelayKind::Projectile.dimension_changing_delay(), 2);
        assert_eq!(MOB.dimension_changing_delay(), 300);
        assert_eq!(
            DelayKind::Other {
                first_passenger_is_player: true
            }
            .dimension_changing_delay(),
            10
        );
        assert_eq!(transition_time(Some(false), 80, 0), 80);
        assert_eq!(transition_time(Some(true), 80, 1), 1);
        assert_eq!(transition_time(Some(false), -5, 0), 0);
        assert_eq!(transition_time(None, 80, 1), 0);
    }

    #[test]
    fn a_mob_goes_through_on_the_first_tick_inside() {
        let mut state = PortalState::default();
        state.set_inside(AT, MOB);
        assert_eq!(state.tick(true, 0, MOB), Some(AT));
        assert_eq!(state.cooldown, 300);
        // 冷却中再碰门只把冷却重置回满值。
        // Touching the portal on cooldown only refills the cooldown.
        assert_eq!(state.tick(true, 0, MOB), None);
        assert_eq!(state.cooldown, 299);
        state.set_inside(NEXT, MOB);
        assert_eq!(state.cooldown, 300);
    }

    #[test]
    fn a_player_waits_the_delay_and_the_timer_decays_outside() {
        let mut state = PortalState::default();
        let mut fired = None;
        for tick in 0..=80 {
            state.set_inside(AT, DelayKind::Player);
            if let Some(entry) = state.tick(true, 80, DelayKind::Player) {
                fired = Some(tick);
                assert_eq!(entry, AT);
                break;
            }
        }
        // 旧值和 80 比：第 81 次在门里的那一刻（下标 80）走。
        // The old value is compared with 80: the 81st tick inside fires.
        assert_eq!(fired, Some(80));
        assert_eq!(state.cooldown, 10);

        let mut state = PortalState::default();
        for _ in 0..10 {
            state.set_inside(AT, DelayKind::Player);
            state.tick(true, 80, DelayKind::Player);
        }
        assert_eq!(state.process.map(|p| p.time), Some(10));
        state.tick(true, 80, DelayKind::Player);
        assert_eq!(state.process.map(|p| p.time), Some(6));
        state.tick(true, 80, DelayKind::Player);
        state.tick(true, 80, DelayKind::Player);
        assert_eq!(state.process, None);
    }

    #[test]
    fn the_entry_moves_once_per_tick_and_passengers_do_not_count() {
        let mut state = PortalState::default();
        state.set_inside(AT, DelayKind::Player);
        state.set_inside(NEXT, DelayKind::Player);
        assert_eq!(state.process.map(|p| p.entry), Some(AT));
        state.tick(true, 80, DelayKind::Player);
        state.set_inside(NEXT, DelayKind::Player);
        assert_eq!(state.process.map(|p| p.entry), Some(NEXT));
        // 在门里但不能用门：不累计、不衰减；时间是 0 时清掉。
        // Inside but unable to use the portal: no advance or decay; cleared
        // at time 0.
        let mut state = PortalState::default();
        state.set_inside(AT, MOB);
        assert_eq!(state.tick(false, 0, MOB), None);
        assert_eq!(state.process, None);
    }
}
