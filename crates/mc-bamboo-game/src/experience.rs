//! 玩家经验值：等级、进度条、总经验以及官方的增减公式。
//!
//! 三个字段和四个方法都照 26.3 的 `Player` / `ServerPlayer` 字节码：进度是 `float`，
//! 每一步只做一次 Java 的 float 运算；总经验是饱和加、夹在 0 和 `i32::MAX` 之间。
//! [`Player`](crate::player::Player) 把状态存在这里，存档和网络包从这里取值。
//!
//! Player experience: level, progress, total and the official arithmetic.
//! The three fields and the formulas follow the 26.3 `Player` / `ServerPlayer`
//! bytecode. Progress is a `float`, each step performs one Java float operation,
//! and the total is clamped between 0 and `i32::MAX`. [`Player`](crate::player::Player)
//! keeps the state here; saves and packets read it from here.

use mc_bamboo_protocol::packet::play::SetExperience;

use crate::region::Region;

/// 官方 `Player` 的 `experienceLevel` / `totalExperience` / `experienceProgress`。
///
/// Vanilla `Player`'s `experienceLevel` / `totalExperience` / `experienceProgress`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Experience {
    /// 等级，官方 `experienceLevel`。
    pub(crate) level: i32,
    /// 累计经验点，官方 `totalExperience`（不是当前级里的点数）。
    pub(crate) total: i32,
    /// 当前级的进度，0 到 1 之间的 `f32`。
    pub(crate) progress: f32,
}

impl Default for Experience {
    fn default() -> Self {
        Self {
            level: 0,
            total: 0,
            progress: 0.0,
        }
    }
}

impl Experience {
    /// 进服时发给客户端的那一包。
    ///
    /// The packet sent to the client when it joins.
    pub(crate) fn packet(self) -> SetExperience {
        SetExperience {
            experience_progress: self.progress,
            experience_level: self.level,
            total_experience: self.total,
        }
    }

    /// 官方 `Player.getXpNeededForNextLevel`。
    pub(crate) fn needed_for_next_level(self) -> i32 {
        xp_needed_for_level(self.level)
    }

    /// 官方 `ExperienceCommand.Type.POINTS.query`：当前级里换算出来的点数。
    ///
    /// Official `ExperienceCommand.Type.POINTS.query`: the points inside the current level.
    pub(crate) fn points_in_level(self) -> i32 {
        mc_bamboo_core::mth::floor_f32(self.progress * self.needed_for_next_level() as f32)
    }

    /// 官方 `Player.giveExperiencePoints`（含 `increaseScore` 的 `score` 字段）。
    ///
    /// `Player.giveExperiencePoints`, including `increaseScore` on `score`.
    ///
    /// 返回一路升级时第一次到的 5 的倍数级，见 [`level_up_sound`]。
    ///
    /// Returns the first multiple of five reached on the way up, see [`level_up_sound`].
    pub(crate) fn give_points(&mut self, points: i32, score: &mut i32) -> Option<i32> {
        *score = score.wrapping_add(points);
        self.progress += points as f32 / self.needed_for_next_level() as f32;
        // Java 的 `totalExperience + points` 先按 int 溢出，再 `Mth.clamp`。
        // Java adds `totalExperience + points` as an int (wrapping) before clamping.
        self.total = self.total.wrapping_add(points).clamp(0, i32::MAX);
        // 负数循环先把这一级退回去，把剩余点数按新的本级需求换算成进度。
        // The negative loop steps back a level and rescales the remaining points
        // with the new level's requirement.
        while self.progress < 0.0 {
            let carry = self.progress * self.needed_for_next_level() as f32;
            if self.level > 0 {
                self.give_levels(-1);
                self.progress = 1.0 + carry / self.needed_for_next_level() as f32;
            } else {
                self.give_levels(-1);
                self.progress = 0.0;
            }
        }
        let mut milestone = None;
        while self.progress >= 1.0 {
            self.progress = (self.progress - 1.0) * self.needed_for_next_level() as f32;
            let reached = self.give_levels(1);
            milestone = milestone.or(reached);
            // 官方把溢出点数换成新一级的进度：`progress = progress / newNeed`。
            // Official converts the overflow into the new level's progress:
            // `progress = progress / newNeed`.
            self.progress /= self.needed_for_next_level() as f32;
        }
        milestone
    }

    /// 官方 `Player.giveExperienceLevels` 的状态部分。升到 5 的倍数级时返回这一级，音效由
    /// [`level_up_sound`] 放。
    ///
    /// The state part of `Player.giveExperienceLevels`. Returns the level when it rose to a
    /// multiple of five; [`level_up_sound`] plays the sound.
    pub(crate) fn give_levels(&mut self, levels: i32) -> Option<i32> {
        self.level = self.level.saturating_add(levels);
        if self.level < 0 {
            self.level = 0;
            self.progress = 0.0;
            self.total = 0;
        }
        (levels > 0 && self.level % 5 == 0).then_some(self.level)
    }

    /// 附魔时先扣除等级，再由玩家更新种子。 / Deduct the enchantment cost before the player draws a seed.
    pub(crate) fn pay_enchantment(&mut self, levels: i32) {
        self.level = self.level.wrapping_sub(levels);
        if self.level < 0 {
            *self = Self::default();
        }
    }

    /// 官方 `ServerPlayer.setExperienceLevels`：等级没变就什么也不做。
    ///
    /// Official `ServerPlayer.setExperienceLevels`: a no-op when the level is unchanged.
    pub(crate) fn set_level(&mut self, level: i32) {
        self.level = level;
    }

    /// 官方 `ServerPlayer.setExperiencePoints`：`Mth.clamp(amount / need, 0, (need-1)/need)`。
    ///
    /// Official `ServerPlayer.setExperiencePoints`:
    /// `Mth.clamp(amount / need, 0, (need-1)/need)`.
    pub(crate) fn set_points(&mut self, points: i32) -> bool {
        let need = self.needed_for_next_level() as f32;
        let max = (need - 1.0) / need;
        let progress = mc_bamboo_core::mth::clamp_f32(points as f32 / need, 0.0, max);
        if progress == self.progress {
            return false;
        }
        self.progress = progress;
        true
    }
}

/// 玩家在本刻请求的经验改动。 / An experience change requested during this tick.
#[derive(Clone, Copy)]
pub(crate) enum Change {
    AddPoints(i32),
    AddLevels(i32),
    SetPoints(i32),
    SetLevel(i32),
}

impl Change {
    /// 返回有没有改动，以及升到的 5 的倍数级。
    ///
    /// Returns whether anything changed and the multiple of five reached.
    fn apply(self, experience: &mut Experience, score: &mut i32) -> (bool, Option<i32>) {
        match self {
            Self::AddPoints(n) if n != 0 => (true, experience.give_points(n, score)),
            Self::AddLevels(n) if n != 0 => (true, experience.give_levels(n)),
            Self::SetPoints(n) => (experience.set_points(n), None),
            Self::SetLevel(n) if experience.level != n => {
                experience.set_level(n);
                (true, None)
            }
            _ => (false, None),
        }
    }

    /// 在写回经验和分数之前通知监听器。 / Notify before writing the experience and score.
    pub(crate) fn on_player(self, r: &mut Region, id: crate::inbound::PlayerId) -> bool {
        let Some(p) = r.players.get_mut(&id) else {
            return false;
        };
        if r.hook_mask & (1 << mc_bamboo_plugin::abi::EXPERIENCE_CHANGE) == 0 {
            let milestone = match self {
                Self::AddPoints(n) => p.give_experience_points(n),
                Self::AddLevels(n) => p.give_experience_levels(n),
                Self::SetPoints(n) => {
                    p.set_experience_points(n);
                    None
                }
                Self::SetLevel(n) => {
                    p.set_experience_levels(n);
                    None
                }
            };
            if let Some(level) = milestone {
                level_up_sound(r, id, level);
            }
            return true;
        }
        let Some(milestone) = self.checked(p, &mut r.plugins, r.global.time.0) else {
            return false;
        };
        if let Some(level) = milestone {
            level_up_sound(r, id, level);
        }
        true
    }

    /// 插件拒绝时是 `None`，否则是升到的 5 的倍数级。
    ///
    /// `None` when a plugin refused, otherwise the multiple of five reached.
    #[cold]
    #[inline(never)]
    fn checked(
        self,
        p: &mut crate::player::Player,
        plugins: &mut Option<Box<crate::plugin::IslandPlugins>>,
        now: i64,
    ) -> Option<Option<i32>> {
        let mut next = p.experience;
        let mut score = p.score;
        let (changed, milestone) = self.apply(&mut next, &mut score);
        if changed {
            if crate::plugin::experience_change(plugins, now, p, next) {
                return None;
            }
            p.experience = next;
            p.score = score;
            p.last_sent_exp = -1;
        }
        Some(milestone)
    }
}

/// `Player.giveExperienceLevels` 末尾：升到 5 的倍数级，离上一声超过 100 刻就放
/// `entity.player.levelup`，音量按等级到 30 级封顶。是 `level.playSound(null, …)`：客户端不自己放，
/// 本人和旁人都由这里发。
///
/// The end of `Player.giveExperienceLevels`: reaching a multiple of five plays
/// `entity.player.levelup` when the last one is over 100 ticks old, louder up to level 30. It is
/// `level.playSound(null, …)`: no client plays it by itself, so the player and everyone nearby
/// get it from here.
fn level_up_sound(region: &mut Region, id: crate::inbound::PlayerId, level: i32) {
    let Some(player) = region.players.get_mut(&id) else {
        return;
    };
    // 官方两边都转成 `float` 再比。
    // Vanilla compares both as `float`.
    if player.last_level_up_time as f32 >= player.entity_ticks as f32 - 100.0 {
        return;
    }
    player.last_level_up_time = player.entity_ticks;
    let at = player.position();
    let volume = if level > 30 { 1.0 } else { level as f32 / 30.0 };
    let packet = mc_bamboo_protocol::packet::play::Sound {
        sound: i32::from(mc_bamboo_data::sounds::sound_event(
            "minecraft:entity.player.levelup",
        )),
        inline: None,
        source: mc_bamboo_data::sounds::PLAYERS,
        x: at.x,
        y: at.y,
        z: at.z,
        volume: volume * 0.75,
        pitch: 1.0,
        seed: region.sound_seed_generator.source().next_long(),
    };
    crate::interaction::send_sound(region, None, &packet);
}

/// 官方 `ServerPlayer.doTick` 末尾：总经验和上次发包时不同才补发一包。
/// `set_experience` 系列方法会把 `lastSentExp` 改成 `-1` 强制下一刻发。
///
/// At the end of `ServerPlayer.doTick`: a packet goes out when the total differs
/// from the last sent one. The `set_experience` methods set `lastSentExp` to
/// `-1` to force a packet on the next tick.
pub(crate) fn sync_dirty(region: &mut Region) {
    let mut pending = Vec::new();
    for (id, player) in &mut region.players {
        if player.experience.total != player.last_sent_exp {
            player.last_sent_exp = player.experience.total;
            pending.push((*id, player.experience.packet()));
        }
    }
    for (id, packet) in pending {
        region.links.send(id, &packet);
    }
}

/// 官方 `Player.getXpNeededForNextLevel`，三段折线。
///
/// Vanilla `Player.getXpNeededForNextLevel`: a three-piece step function.
pub(crate) fn xp_needed_for_level(level: i32) -> i32 {
    if level >= 30 {
        112_i32.wrapping_add(level.wrapping_sub(30).wrapping_mul(9))
    } else if level >= 15 {
        37_i32.wrapping_add(level.wrapping_sub(15).wrapping_mul(5))
    } else {
        7_i32.wrapping_add(level.wrapping_mul(2))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn level_thresholds_match_the_official_piecewise_formula() {
        assert_eq!(xp_needed_for_level(0), 7);
        assert_eq!(xp_needed_for_level(14), 35);
        assert_eq!(xp_needed_for_level(15), 37);
        assert_eq!(xp_needed_for_level(29), 107);
        assert_eq!(xp_needed_for_level(30), 112);
        assert_eq!(xp_needed_for_level(31), 121);
    }

    #[test]
    fn points_level_up_uses_the_official_float_sequence() {
        let mut xp = Experience::default();
        let mut score = 0;
        xp.give_points(7, &mut score);
        assert_eq!((xp.level, xp.total, xp.progress), (1, 7, 0.0));
        // 升级之后本级需求从 7 变成 9，剩余的点数要按 9 重算。
        xp.give_points(10, &mut score);
        assert_eq!(xp.level, 2);
        assert_eq!(xp.total, 17);
        assert!((xp.progress - 1.0 / 11.0).abs() < 1.0e-6);
        assert_eq!(score, 17);
    }

    #[test]
    fn negative_points_walk_back_levels_and_zeroes_at_level_zero() {
        let mut xp = Experience {
            level: 2,
            total: 17,
            progress: 1.0 / 11.0,
        };
        let mut score = 0;
        xp.give_points(-8, &mut score);
        assert_eq!(xp.level, 1);
        assert_eq!(xp.total, 9);
        // `1 + (-7)/9`：退一级后溢出点数按 9 重算。
        // `1 + (-7)/9`: the overflow is rescaled with the new level's 9.
        assert!((xp.progress - 2.0 / 9.0).abs() < 1.0e-6);
        xp.give_points(-100, &mut score);
        assert_eq!(xp.level, 0);
        assert_eq!(xp.total, 0);
        assert_eq!(xp.progress, 0.0);
    }

    #[test]
    fn set_points_clamps_to_just_below_the_next_level() {
        let mut xp = Experience::default();
        assert!(xp.set_points(6));
        assert_eq!(xp.progress, 6.0 / 7.0);
        assert!(!xp.set_points(6));
        let need = xp.needed_for_next_level() as f32;
        assert_eq!(xp.points_in_level(), 6);
        assert!(xp.progress <= (need - 1.0) / need);
    }
}
