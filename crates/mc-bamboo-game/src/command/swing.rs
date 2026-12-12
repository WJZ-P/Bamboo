//! `/swing`：官方 `SwingCommand`。
//!
//! 每个活体目标走 `LivingEntity.swing(hand, SwingAnimation(type, duration), true)`：
//! `swing_animation` 发给看得见它的玩家和它自己（玩家）。不是活体的目标跳过；一个活体都没有
//! 报 `commands.swing.failed.notliving`。返回挥手的活体数。
//!
//! `/swing`: official `SwingCommand`. Each living target goes through
//! `LivingEntity.swing(hand, SwingAnimation(type, duration), true)`: `swing_animation`
//! reaches the players tracking it and itself (a player). Non-living targets are
//! skipped; none living fails with `commands.swing.failed.notliving`. The result is the
//! number of living entities swung.

use mc_bamboo_command::{ParsedCommand, Value};
use mc_bamboo_core::Hand;
use mc_bamboo_protocol::{
    packet::play::{SwingAnimation, SwingAnimationType},
    text::Component,
};

use crate::command::CommandWorld;
use crate::{
    command::{
        feedback::{self, CommandFail, fail},
        response::Tracker,
        select::{self, Target},
        source,
    },
    global_port::GlobalPort,
    inbound::PlayerId,
    links::encode_frames,
    region::Region,
};

/// 官方 `SwingAnimation.DEFAULT` 的时长。
///
/// The duration of official `SwingAnimation.DEFAULT`.
const DEFAULT_DURATION: i32 = 6;

fn animation_of(name: &str) -> SwingAnimationType {
    match name {
        "none" => SwingAnimationType::None,
        "stab" => SwingAnimationType::Stab,
        _ => SwingAnimationType::Whack,
    }
}

fn is_living(region: &Region, target: Target) -> bool {
    match target {
        Target::Player(id) => region.players.contains_key(&id),
        Target::World(uid) => region.entities.public_at(uid).is_some_and(|public| {
            matches!(public.kind, mc_bamboo_blocks::entity::KindPublic::Mob(_))
        }),
    }
}

/// 官方 `swing(hand, animation, true)` 的发包：`sendToTrackingPlayersAndSelf`。
///
/// The packets of official `swing(hand, animation, true)`: `sendToTrackingPlayersAndSelf`.
fn broadcast(
    region: &mut Region,
    target: Target,
    hand: Hand,
    animation: SwingAnimationType,
    duration: i32,
) {
    let entity_id = match target {
        Target::Player(id) => id.0,
        Target::World(uid) => uid,
    };
    let packet = SwingAnimation {
        entity_id,
        hand,
        animation,
        duration,
    };
    match target {
        Target::Player(_) => crate::entity_sync::send_swing(region, packet, true),
        Target::World(uid) => {
            let started = region.entities.with_mut(uid, |entity| {
                entity.kind.mob_mut().is_some_and(|mob| {
                    mob.swing
                        .start_if_able(entity.tick_count, duration, &mob.effects)
                })
            });
            if started != Some(true) {
                return;
            }
            let frames = encode_frames(&packet);
            for viewer in region.entity_tracking.viewers(uid) {
                region.links.send_frames(viewer, &frames);
            }
        }
    }
}

/// `/swing`、`/swing <targets>`、`/swing <targets> mainhand [animation [duration]]`。
pub(crate) fn main_hand(
    _port: &mut GlobalPort<'_>,
    region: &mut CommandWorld<'_>,
    id: PlayerId,
    parsed: &ParsedCommand,
) -> Result<(), CommandFail> {
    swing(region, id, parsed, Hand::Main)
}

/// `/swing <targets> offhand [animation [duration]]`。
pub(crate) fn off_hand(
    _port: &mut GlobalPort<'_>,
    region: &mut CommandWorld<'_>,
    id: PlayerId,
    parsed: &ParsedCommand,
) -> Result<(), CommandFail> {
    swing(region, id, parsed, Hand::Off)
}

fn swing(
    region: &mut CommandWorld<'_>,
    id: PlayerId,
    parsed: &ParsedCommand,
    hand: Hand,
) -> Result<(), CommandFail> {
    let targets = match parsed.get("targets").and_then(Value::as_entity) {
        Some(selector) => select::targets(region, id, source::level(region, id), selector)?,
        None => vec![source::entity_or_exception(source::of(region, id))?],
    };
    let animation = parsed
        .get("animation")
        .and_then(Value::as_str)
        .map_or(SwingAnimationType::Whack, animation_of);
    let duration = parsed
        .get("duration")
        .and_then(Value::as_time)
        .unwrap_or(DEFAULT_DURATION);
    let mut tracker = Tracker::new();
    for target in targets {
        // 挥手动画发给看得见目标的人，在目标自己那一份里。
        // The swing goes to those who see the target, in the target's own share.
        let region = region.region_of(target);
        if is_living(region, target) {
            broadcast(region, target, hand, animation, duration);
            // 官方丢弃 swing 的返回值，动画被抑制的目标仍计数。
            // The command counts living targets even when the animation is suppressed.
            tracker.track(target, 1);
        }
    }
    let message = match tracker.non_zero() {
        (_, 0) => return Err(fail("commands.swing.failed.notliving")),
        (Some(&only), _) => Component::translate(
            "commands.swing.success.single",
            [source::display_name(region, only)
                .unwrap_or_else(|| Component::text(""))
                .into()],
        ),
        (None, count) => Component::translate("commands.swing.success.multiple", [count.into()]),
    };
    feedback::success(region, id, message, true);
    feedback::set_result(tracker.total());
    Ok(())
}

#[cfg(test)]
mod tests;
