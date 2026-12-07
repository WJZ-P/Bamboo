//! 气泡柱对实体的作用：`BubbleColumnBlock.entityInside` 和各类实体的
//! `onAboveBubbleColumn` / `onInsideBubbleColumn`。船自己的覆写在 [`super::boat`]。
//!
//! The bubble column's effect on entities: `BubbleColumnBlock.entityInside` and the
//! `onAboveBubbleColumn` / `onInsideBubbleColumn` overrides. The boat's own override lives
//! in [`super::boat`].

use mc_bamboo_core::{BlockPos, Vec3, mth};
use mc_bamboo_data::registries::particle_type;

use crate::{
    level::Effect,
    random::LegacyRandom,
    shape::{self, CollisionContext},
};

use super::{Entity, EntityKind, ctx::BlockView, thrown_egg::ThrowableKind};

/// `BubbleColumnBlock.entityInside` 的分支：上方格没有碰撞箱也没有流体时是
/// `onAboveBubbleColumn`。官方拿上方格的状态、在气泡柱自己的格子上取碰撞箱。
///
/// The `BubbleColumnBlock.entityInside` branch: `onAboveBubbleColumn` when the block above
/// has neither a collision shape nor a fluid. Vanilla reads the shape of the state above at
/// the column's own position.
pub(crate) fn open_above(view: &dyn BlockView, pos: BlockPos) -> bool {
    open_above_state(view.block_state(pos.above()), pos)
}

/// [`open_above`]，上方格的状态由调用方读好。
///
/// [`open_above`] with the state above read by the caller.
pub fn open_above_state(above: crate::BlockState, pos: BlockPos) -> bool {
    shape::collision_boxes(above, pos, CollisionContext::Empty).is_empty()
        && above.fluid().is_empty()
}

/// `Entity.handleOnAboveBubbleColumn` / `handleOnInsideBubbleColumn` 里改的竖直速度。
///
/// The vertical speed `Entity.handleOnAboveBubbleColumn` / `handleOnInsideBubbleColumn` set.
pub fn entity_speed(delta: Vec3, down: bool, above: bool) -> Vec3 {
    let y = match (above, down) {
        (true, true) => mth::java_max(-0.9, delta.y - 0.03),
        (true, false) => mth::java_min(1.8, delta.y + 0.1),
        (false, true) => mth::java_max(-0.3, delta.y - 0.03),
        (false, false) => mth::java_min(0.7, delta.y + 0.06),
    };
    Vec3::new(delta.x, y, delta.z)
}

/// `Projectile.onAboveBubbleColumn` / `onInsideBubbleColumn`：直接加一个竖直分量，
/// 不看 `canSimulateMovement`。
///
/// `Projectile.onAboveBubbleColumn` / `onInsideBubbleColumn`: add a vertical component,
/// without the `canSimulateMovement` check.
fn projectile_speed(delta: Vec3, down: bool, above: bool) -> Vec3 {
    let dy = match (above, down) {
        (_, true) => -0.03,
        (true, false) => 0.1,
        (false, false) => 0.06,
    };
    delta.add(Vec3::new(0.0, dy, 0.0))
}

impl Entity {
    /// 非船、非生物实体在一格气泡柱里（`isPrecise` 已经由调用方判过）。返回要不要
    /// `sendBubbleColumnParticles`：只有 `onAboveBubbleColumn` 发。
    ///
    /// 这些实体的 `canSimulateMovement()` 在服务端都为真：弹射物、掉落物、经验球、TNT、
    /// 下落方块是 `SERVER_AND_CLIENT`，其余的 `getControllingPassenger()` 恒为 null。
    ///
    /// A non-boat, non-mob entity in a bubble-column cell (the caller checked `isPrecise`).
    /// Returns whether to `sendBubbleColumnParticles`, which only `onAboveBubbleColumn` does.
    pub(crate) fn bubble_column_inside(
        &mut self,
        view: &dyn BlockView,
        pos: BlockPos,
        down: bool,
    ) -> bool {
        let projectile = match &self.kind {
            // `AbstractArrow`：插在地里时两个回调都直接返回。
            // `AbstractArrow`: both callbacks return at once while stuck in the ground.
            EntityKind::Arrow(arrow) if arrow.in_ground => return false,
            // `ThrownEnderpearl` 两个回调都改回 `Entity` 的版本。
            // `ThrownEnderpearl` routes both callbacks back to the `Entity` versions.
            EntityKind::Egg(egg) => egg.kind != ThrowableKind::EnderPearl,
            EntityKind::Arrow(_)
            | EntityKind::LlamaSpit(_)
            | EntityKind::SplashPotion(_)
            | EntityKind::SmallFireball(_)
            | EntityKind::LargeFireball(_)
            | EntityKind::WindCharge(_)
            | EntityKind::WitherSkull(_)
            | EntityKind::DragonFireball(_)
            | EntityKind::ShulkerBullet(_)
            | EntityKind::FireworkRocket(_)
            | EntityKind::FishingHook(_) => true,
            _ => false,
        };
        let above = open_above(view, pos);
        self.delta = if projectile {
            projectile_speed(self.delta, down, above)
        } else {
            entity_speed(self.delta, down, above)
        };
        if !above {
            self.reset_fall_distance();
        }
        above
    }
}

/// `Entity.sendBubbleColumnParticles`：两轮，每轮一个 `SPLASH` 一个 `BUBBLE`，坐标各取
/// 两次世界随机数，共 8 次。
///
/// `Entity.sendBubbleColumnParticles`: two rounds of one `SPLASH` and one `BUBBLE`, each
/// drawing two level-random doubles for its position, eight draws in all.
pub fn particles(random: &LegacyRandom, pos: BlockPos) -> [Effect; 4] {
    let x = f64::from(pos.x);
    let y = f64::from(pos.y + 1);
    let z = f64::from(pos.z);
    let round = || {
        let splash = Vec3::new(x + random.next_double(), y, z + random.next_double());
        let bubble = Vec3::new(x + random.next_double(), y, z + random.next_double());
        [
            Effect::Particles {
                particle: particle_type::SPLASH,
                position: splash,
                offset: Vec3::default(),
                speed: 1.0,
                count: 1,
            },
            Effect::Particles {
                particle: particle_type::BUBBLE,
                position: bubble,
                offset: Vec3::new(0.0, 0.01, 0.0),
                speed: 0.2,
                count: 1,
            },
        ]
    };
    let [first, second] = round();
    let [third, fourth] = round();
    [first, second, third, fourth]
}

/// 在世界上发 [`particles`]。
///
/// Push [`particles`] into the world.
pub(crate) fn send_particles(world: &mut crate::World<'_>, pos: BlockPos) {
    for effect in particles(world.random(), pos) {
        world.push_effect(effect);
    }
}
