//! 假玩家的移动轨迹。每 50 ms 给一个位置，速度按「格/秒」换算。

use std::f64::consts::TAU;

use crate::{
    scenario::{ROAM_CAMPS, roam_camp_spot},
    wire::{SPAWN, WANDER_RADIUS},
};

/// `roam` 在营地里游走的半径（格）。
const ROAM_LINGER_RADIUS: f64 = 24.0;
/// `live` 走动的半径（格）。
const LIVE_RADIUS: f64 = 4.0;
/// `live` 走这么多刻、停这么多刻。
const LIVE_WALK_TICKS: u32 = 160;
const LIVE_REST_TICKS: u32 = 80;
/// `roam` 赶路的速度（格/秒），和 `fly` 的缺省一样。
const ROAM_FLY_SPEED: f64 = 33.0;
/// `roam` 赶路时的高度：比地面高 8 格，起落一步就到。
const ROAM_FLY_HEIGHT: f64 = 8.0;
/// `roam` 选下一个去处时去野外（而不是营地）的概率。
const ROAM_WILD_CHANCE: f64 = 0.3;

/// 移动方式。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Pattern {
    Stand,
    Walk,
    Fly,
    Wander,
    /// 长时间压力：在营地里游走一阵，再飞到别的营地或者野外，被服务端送走就从那里接着来
    /// （`islands-roam`）。
    ///
    /// Long-run stress: wander in a camp for a while, then fly to another camp
    /// or into the wild; after a server teleport carry on from there
    /// (`islands-roam`).
    Roam,
    /// 平常地玩：在站的地方半径 4 格里走一阵、停一阵，挖了又填，隔一会儿开一次箱子
    /// （`tools/mc-bamboo-loadtest/typical-day.py`）。
    ///
    /// Everyday play: walk and rest within 4 blocks, dig and refill, and open
    /// a chest now and then (`tools/mc-bamboo-loadtest/typical-day.py`).
    Live,
}

impl Pattern {
    pub fn parse(value: &str) -> Result<Self, String> {
        match value {
            "stand" => Ok(Self::Stand),
            "walk" => Ok(Self::Walk),
            "fly" => Ok(Self::Fly),
            "wander" => Ok(Self::Wander),
            "roam" => Ok(Self::Roam),
            "live" => Ok(Self::Live),
            other => Err(format!(
                "unknown pattern '{other}', expected stand|walk|fly|wander|roam|live"
            )),
        }
    }

    pub const fn name(self) -> &'static str {
        match self {
            Self::Stand => "stand",
            Self::Walk => "walk",
            Self::Fly => "fly",
            Self::Wander => "wander",
            Self::Roam => "roam",
            Self::Live => "live",
        }
    }

    /// 默认速度，格/秒。`fly` 是鞘翅加烟花的速度估计。
    pub const fn default_speed(self) -> f64 {
        match self {
            Self::Stand => 0.0,
            Self::Walk | Self::Wander | Self::Roam | Self::Live => 4.3,
            Self::Fly => 33.0,
        }
    }

    /// 是否需要开启创造模式的飞行能力。
    pub const fn needs_flying(self) -> bool {
        matches!(self, Self::Fly)
    }
}

/// 起始布局。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Layout {
    Cluster,
    Spread,
}

impl Layout {
    pub fn parse(value: &str) -> Result<Self, String> {
        match value {
            "cluster" => Ok(Self::Cluster),
            "spread" => Ok(Self::Spread),
            other => Err(format!("unknown layout '{other}', expected cluster|spread")),
        }
    }

    pub const fn name(self) -> &'static str {
        match self {
            Self::Cluster => "cluster",
            Self::Spread => "spread",
        }
    }
}

/// `roam` 现在在做什么。
#[derive(Debug, Clone, Copy, PartialEq)]
enum Roam {
    /// 在 `center` 周围游走，还剩 `ticks` 刻。
    Linger { center: (f64, f64), ticks: u32 },
    /// 飞向 `target`。
    Travel { target: (f64, f64) },
}

/// 一名假玩家的位置序列。
#[derive(Debug, Clone)]
pub struct Motion {
    pattern: Pattern,
    speed: f64,
    /// 每一步的水平方向，单位向量。
    direction: (f64, f64),
    /// 出生点附近的随机游走圆心（cluster）或者出发点（spread）。
    center: (f64, f64),
    position: (f64, f64, f64),
    /// 飞行高度。超平坦是 `SPAWN.1 + 8`；服务端传送（登录 / `/tp`）给的真实落地
    /// 高度可能完全不同（normal 地形地表约 y=70），收到时对齐，否则每刻的位移会带着
    /// 上百格的竖直跳变被「moved too quickly」拉回，飞行玩家就走不出出生区。
    ///
    /// Fly height. Superflat uses `SPAWN.1 + 8`; a server teleport (login / `/tp`)
    /// can carry a very different real ground height (normal terrain surface is
    /// around y=70), so align on receipt — otherwise each step's delta has a
    /// hundred-block vertical jump and is rejected as "moved too quickly",
    /// leaving flying bots stuck at spawn.
    fly_y: f64,
    /// 先原地爬升，到了 `fly_y` 再水平飞（连着被拉回同一点时的一种走法）。
    ///
    /// Climb in place first and fly on once at `fly_y` (one of the moves
    /// tried while pulled back to the same spot).
    climbing: bool,
    /// 上一次被拉回（或传送）到哪里、连着第几次是同一点。
    ///
    /// Where the last pull-back (or teleport) put the bot and how many times
    /// in a row it was that spot.
    pulled_back: Option<((f64, f64, f64), u32)>,
    wander_angle: f64,
    rng: u64,
    roam: Roam,
    /// `live` 走走停停的计数。
    live_ticks: u32,
}

impl Motion {
    /// `index` 用来把 spread 的玩家均匀撒到一圈不同的方向。
    pub fn new(pattern: Pattern, layout: Layout, index: usize, bots: usize, speed: f64) -> Self {
        let angle = TAU * index as f64 / bots.max(1) as f64;
        let direction = (angle.cos(), angle.sin());
        let center = match layout {
            Layout::Cluster => (SPAWN.0, SPAWN.2),
            // spread：起点在出生点，方向彼此不同，越走越远。
            Layout::Spread => (SPAWN.0, SPAWN.2),
        };
        let mut motion = Self {
            pattern,
            speed,
            direction,
            center,
            position: SPAWN,
            fly_y: SPAWN.1 + 8.0,
            climbing: false,
            pulled_back: None,
            wander_angle: angle,
            rng: 0x9e37_79b9_7f4a_7c15_u64 ^ (index as u64).wrapping_mul(0xbf58_476d_1ce4_e5b9),
            roam: Roam::Linger {
                center: (SPAWN.0, SPAWN.2),
                ticks: 0,
            },
            live_ticks: index as u32 * 37,
        };
        // 出发的时刻错开：进服后 5–30 秒才第一次动身。
        // Stagger the first departure: 5–30 s after joining.
        let ticks = motion.ticks_between(100, 600);
        motion.roam = Roam::Linger {
            center: (SPAWN.0, SPAWN.2),
            ticks,
        };
        motion
    }

    /// 换一个随机种子（`roam` 每次重连走不同的路），并重新错开第一次动身的时刻。
    ///
    /// Reseed (a reconnecting `roam` bot takes a different route) and
    /// re-stagger the first departure.
    pub fn reseed(&mut self, salt: u64) {
        self.rng ^= salt.wrapping_mul(0xd6e8_feb8_6659_fd93) | 1;
        if let Roam::Linger { center, .. } = self.roam {
            let ticks = self.ticks_between(100, 600);
            self.roam = Roam::Linger { center, ticks };
        }
    }

    /// `roam` 正在赶路（飞着，不着地）。别的移动方式按 [`Pattern::needs_flying`]。
    ///
    /// Whether a `roam` bot is travelling (flying, off the ground); other
    /// patterns follow [`Pattern::needs_flying`].
    pub fn flying(&self) -> bool {
        match self.pattern {
            Pattern::Roam => matches!(self.roam, Roam::Travel { .. }),
            pattern => pattern.needs_flying(),
        }
    }

    /// `live` 这会儿停着：客户端不动的时候只偶尔发位置包。
    ///
    /// A `live` bot is resting; an idle client only sends its position now and then.
    pub const fn resting(&self) -> bool {
        matches!(self.pattern, Pattern::Live)
            && self.live_ticks % (LIVE_WALK_TICKS + LIVE_REST_TICKS) >= LIVE_WALK_TICKS
    }

    /// 走动绕着的地方。
    /// The place it moves around.
    pub const fn center(&self) -> (f64, f64) {
        self.center
    }

    /// 当前位置。
    /// Current position.
    pub const fn position(&self) -> (f64, f64, f64) {
        self.position
    }

    /// 当前的水平移动方向，单位向量。站立时是布局给定的方向（位移为 0）。
    /// Current horizontal direction as a unit vector; standing bots keep the
    /// layout's direction even though they do not move.
    pub const fn direction(&self) -> (f64, f64) {
        self.direction
    }

    /// 收到一次传送之后把轨迹对齐到服务端给的位置，避免被拉回。
    pub fn snap_to(&mut self, position: (f64, f64, f64)) {
        // `live` 被拉回时仍绕着原来的地方走；`/tp` 到一格正中才换地方。
        // A `live` bot keeps its place when pulled back; a `/tp` to a block centre moves it.
        let near = (position.0.rem_euclid(1.0), position.2.rem_euclid(1.0)) != (0.5, 0.5);
        self.position = position;
        if self.pattern != Pattern::Live || !near {
            self.center = (position.0, position.2);
        }
        // 对齐到服务端给的落地高度上方 8 格，飞行时不再制造竖直方向的大跳变。
        // Align to 8 blocks above the server's ground height so flying no
        // longer produces a large vertical delta.
        self.fly_y = position.1 + 8.0;
        self.climbing = false;
        if self.pattern == Pattern::Fly {
            // 真实地形里斜着飞进山坡、树冠会被一次次拉回同一点。连着被拉回同一点时轮流换
            // 走法：斜着升 8 格往前（缺省）、原地爬升再往前（每轮爬得更高）、贴着当前高度平飞。
            // On real terrain, cutting into a slope or a tree canopy pulls the
            // bot back to the same spot again and again. While that repeats,
            // cycle through: up 8 while moving on (the default), climb in
            // place and then move on (higher each round), level flight at the
            // current height.
            let tries = match self.pulled_back {
                Some((spot, tries)) if spot == position => tries + 1,
                _ => 0,
            };
            self.pulled_back = Some((position, tries));
            match tries % 3 {
                0 => {}
                1 => {
                    self.fly_y = position.1 + 8.0 * f64::from(tries / 3 + 1);
                    self.climbing = true;
                }
                _ => self.fly_y = position.1,
            }
        }
        if self.pattern == Pattern::Roam {
            // 被送走（`/tp`、场景直接放置）：在落脚处待 10–60 秒再动身。
            // Sent away (`/tp`, a placement): stay 10–60 s before moving on.
            let ticks = self.ticks_between(200, 1200);
            self.roam = Roam::Linger {
                center: (position.0, position.2),
                ticks,
            };
        }
    }

    /// 前进一个客户端 tick（50 ms），返回新位置。
    pub fn step(&mut self, dt: f64) -> (f64, f64, f64) {
        match self.pattern {
            Pattern::Stand => {}
            Pattern::Fly if self.climbing => {
                // 一步最多升 8 格，和起飞那一步一样不超过速度检查。
                // At most 8 up per step, within the speed check like the take-off step.
                self.position.1 = (self.position.1 + 8.0).min(self.fly_y);
                self.climbing = self.position.1 < self.fly_y;
            }
            Pattern::Walk | Pattern::Fly => {
                let distance = self.speed * dt;
                self.position.0 += self.direction.0 * distance;
                self.position.2 += self.direction.1 * distance;
                // 飞行时保持一个固定的高度（对齐到落地高度上方 8 格），不制造竖直方向的碰撞。
                // Fly at a fixed height (8 above the aligned ground height), avoiding vertical collision.
                if self.pattern == Pattern::Fly {
                    self.position.1 = self.fly_y;
                }
            }
            Pattern::Live if self.resting() => self.live_ticks += 1,
            Pattern::Wander | Pattern::Live => {
                self.live_ticks = self.live_ticks.wrapping_add(1);
                let limit = if self.pattern == Pattern::Live {
                    LIVE_RADIUS
                } else {
                    WANDER_RADIUS
                };
                // 每步轻微改向；超出半径时把方向拉回圆心。
                self.wander_angle += (self.next_f64() - 0.5) * 0.5;
                let dx = self.position.0 - self.center.0;
                let dz = self.position.2 - self.center.1;
                let radius = (dx * dx + dz * dz).sqrt();
                if radius > limit {
                    self.wander_angle = (-dz).atan2(-dx) + (self.next_f64() - 0.5) * 0.5;
                }
                let distance = self.speed * dt;
                self.position.0 += self.wander_angle.cos() * distance;
                self.position.2 += self.wander_angle.sin() * distance;
            }
            Pattern::Roam => self.roam_step(dt),
        }
        self.position
    }

    /// `roam` 的一步：游走时到点就挑下一个去处（多半是营地，有时是野外），赶路时直线飞过去，
    /// 到了落地再游走 15–90 秒。
    ///
    /// One `roam` step: when lingering runs out pick the next place (mostly a
    /// camp, sometimes the wild); travel there in a straight line, land and
    /// linger 15–90 s.
    fn roam_step(&mut self, dt: f64) {
        match self.roam {
            Roam::Linger { center, ticks } => {
                if ticks == 0 {
                    let target = self.next_destination();
                    self.roam = Roam::Travel { target };
                    self.position.1 = SPAWN.1 + ROAM_FLY_HEIGHT;
                    return;
                }
                self.roam = Roam::Linger {
                    center,
                    ticks: ticks - 1,
                };
                self.wander_angle += (self.next_f64() - 0.5) * 0.5;
                let dx = self.position.0 - center.0;
                let dz = self.position.2 - center.1;
                if dx.hypot(dz) > ROAM_LINGER_RADIUS {
                    self.wander_angle = (-dz).atan2(-dx) + (self.next_f64() - 0.5) * 0.5;
                }
                let distance = self.speed * dt;
                self.position.0 += self.wander_angle.cos() * distance;
                self.position.1 = SPAWN.1;
                self.position.2 += self.wander_angle.sin() * distance;
            }
            Roam::Travel { target } => {
                let dx = target.0 - self.position.0;
                let dz = target.1 - self.position.2;
                let left = dx.hypot(dz);
                let step = ROAM_FLY_SPEED * dt;
                if left <= step {
                    self.position = (target.0, SPAWN.1, target.1);
                    let ticks = self.ticks_between(300, 1800);
                    self.roam = Roam::Linger {
                        center: target,
                        ticks,
                    };
                    return;
                }
                self.direction = (dx / left, dz / left);
                self.position.0 += self.direction.0 * step;
                self.position.1 = SPAWN.1 + ROAM_FLY_HEIGHT;
                self.position.2 += self.direction.1 * step;
            }
        }
    }

    /// 下一个去处：一个营地里离中心不远的地方，或者某个营地外 40–64 个区块的野外（营地连同
    /// 里面的人约 20 个区块宽，这样野外的人多半和营地分得开）。
    ///
    /// The next place: near the centre of a camp, or 40–64 chunks out from
    /// some camp into the wild (a camp with its bots is about 20 chunks wide,
    /// so a bot in the wild is usually apart from it).
    fn next_destination(&mut self) -> (f64, f64) {
        let camp = (self.next_f64() * ROAM_CAMPS as f64) as usize % ROAM_CAMPS;
        let (x, z) = roam_camp_spot(camp);
        if self.next_f64() < ROAM_WILD_CHANCE {
            let angle = self.next_f64() * TAU;
            let distance = (40.0 + self.next_f64() * 24.0) * 16.0;
            return (x + angle.cos() * distance, z + angle.sin() * distance);
        }
        (
            x + (self.next_f64() - 0.5) * 32.0,
            z + (self.next_f64() - 0.5) * 32.0,
        )
    }

    /// `low..high` 之间的一个刻数。
    fn ticks_between(&mut self, low: u32, high: u32) -> u32 {
        low + (self.next_f64() * f64::from(high - low)) as u32
    }

    /// 一个不需要额外依赖的确定性伪随机数，只用来挑游走方向。
    fn next_f64(&mut self) -> f64 {
        self.rng ^= self.rng << 13;
        self.rng ^= self.rng >> 7;
        self.rng ^= self.rng << 17;
        (self.rng >> 11) as f64 / (1_u64 << 53) as f64
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stand_does_not_move() {
        let mut motion = Motion::new(Pattern::Stand, Layout::Cluster, 0, 1, 4.3);
        for _ in 0..100 {
            assert_eq!(motion.step(0.05), SPAWN);
        }
    }

    #[test]
    fn one_tick_of_walking_matches_the_requested_speed() {
        let mut motion = Motion::new(Pattern::Walk, Layout::Spread, 0, 1, 4.3);
        let before = motion.position();
        let after = motion.step(0.05);
        let distance = (after.0 - before.0).hypot(after.2 - before.2);
        assert!((distance - 0.215).abs() < 1e-9, "distance {distance}");
    }

    #[test]
    fn one_tick_of_flying_stays_under_the_speed_check() {
        let mut motion = Motion::new(Pattern::Fly, Layout::Spread, 3, 20, 33.0);
        // 第一包要从服务端给的出生点跳到飞行高度，这一步也不超过 10 格。
        let first = motion.step(0.05);
        assert!((first.1 - SPAWN.1 - 8.0).abs() < 1e-9);
        for _ in 0..20 {
            let before = motion.position();
            let after = motion.step(0.05);
            let distance = (after.0 - before.0).hypot(after.2 - before.2);
            assert!((distance - 1.65).abs() < 1e-9, "distance {distance}");
            assert!(distance < 10.0);
        }
    }

    #[test]
    fn spread_uses_different_directions() {
        let mut a = Motion::new(Pattern::Walk, Layout::Spread, 0, 4, 4.3);
        let mut b = Motion::new(Pattern::Walk, Layout::Spread, 2, 4, 4.3);
        a.step(1.0);
        b.step(1.0);
        assert!((a.position().0 - b.position().0).abs() > 4.0);
    }

    #[test]
    fn wander_stays_near_the_spawn_point() {
        let mut motion = Motion::new(Pattern::Wander, Layout::Cluster, 7, 200, 4.3);
        for _ in 0..20_000 {
            let position = motion.step(0.05);
            let distance = (position.0 - SPAWN.0).hypot(position.2 - SPAWN.2);
            assert!(distance < WANDER_RADIUS + 1.0, "wandered {distance}");
        }
    }

    #[test]
    fn roam_moves_within_the_speed_check_and_lands_at_camps() {
        let mut motion = Motion::new(Pattern::Roam, Layout::Cluster, 3, 40, 4.3);
        let mut flights = 0;
        let mut was_flying = false;
        for _ in 0..40_000 {
            let before = motion.position();
            let after = motion.step(0.05);
            let (dx, dy, dz) = (after.0 - before.0, after.1 - before.1, after.2 - before.2);
            assert!(
                dx * dx + dy * dy + dz * dz < 100.0,
                "a step under 10 blocks"
            );
            let flying = motion.flying();
            if flying {
                assert_eq!(after.1, SPAWN.1 + ROAM_FLY_HEIGHT);
            } else {
                assert_eq!(after.1, SPAWN.1);
            }
            if was_flying && !flying {
                flights += 1;
            }
            was_flying = flying;
        }
        assert!(flights >= 5, "flew and landed {flights} times");
    }

    #[test]
    fn roam_lingers_where_the_server_put_it() {
        let mut motion = Motion::new(Pattern::Roam, Layout::Cluster, 0, 1, 4.3);
        motion.snap_to((5000.5, -60.0, 300.5));
        for _ in 0..200 {
            let position = motion.step(0.05);
            assert!(!motion.flying());
            assert!((position.0 - 5000.5).hypot(position.2 - 300.5) < ROAM_LINGER_RADIUS + 1.0);
        }
    }

    #[test]
    fn snap_to_follows_a_server_teleport() {
        let mut motion = Motion::new(Pattern::Walk, Layout::Spread, 0, 1, 4.3);
        motion.snap_to((100.5, -60.0, -20.5));
        assert_eq!(motion.position(), (100.5, -60.0, -20.5));
        let after = motion.step(0.05);
        assert!(after.0 > 100.5);
    }

    #[test]
    fn pull_backs_to_the_same_spot_cycle_through_moves() {
        let mut motion = Motion::new(Pattern::Fly, Layout::Spread, 0, 1, 33.0);
        let spot = (90.5, 132.0, -40.5);
        motion.snap_to(spot);
        let first = motion.step(0.05);
        assert_eq!((first.1, first.0 > 90.5), (140.0, true));
        // 第二次同一点：原地爬升 8 格，再往前。
        // Second time at the spot: climb 8 in place, then move on.
        motion.snap_to(spot);
        assert_eq!(motion.step(0.05), (90.5, 140.0, -40.5));
        let on = motion.step(0.05);
        assert_eq!((on.1, on.0 > 90.5), (140.0, true));
        // 第三次：贴着当前高度平飞。
        // Third time: level flight at the current height.
        motion.snap_to(spot);
        let level = motion.step(0.05);
        assert_eq!((level.1, level.0 > 90.5), (132.0, true));
        // 下一轮爬得更高。
        // The next round climbs higher.
        motion.snap_to(spot);
        assert_eq!(motion.step(0.05).1, 140.0);
        motion.snap_to(spot);
        assert_eq!(motion.step(0.05), (90.5, 140.0, -40.5));
        assert_eq!(motion.step(0.05), (90.5, 148.0, -40.5));
        // 换了一点就从缺省走法重来。
        // A different spot starts over with the default move.
        motion.snap_to((95.0, 150.0, -40.5));
        let fresh = motion.step(0.05);
        assert_eq!((fresh.1, fresh.0 > 95.0), (158.0, true));
    }
}
