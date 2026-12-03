//! 全服节拍命令和发给操作员的冲刺报告。
//! Server tick controls and sprint reports to administrators.

use mc_bamboo_command::{NodeKind, ParsedCommand, Value};
use mc_bamboo_protocol::text::Component;

use super::{
    CommandWorld, commands, console,
    feedback::{self, CommandFail, fail},
};
use crate::{
    global::Global,
    inbound::PlayerId,
    links::encode_frames,
    region::Region,
    tick_rate::{ServerTickRateManager, tenths},
};

pub(super) fn suggest(choices: &[&str], prefix: &str, out: &mut Vec<String>) {
    out.extend(
        choices
            .iter()
            .filter(|s| s.starts_with(prefix))
            .map(|s| (*s).to_owned()),
    );
}

fn state(manager: &ServerTickRateManager, region: &mut Region) {
    region
        .links
        .broadcast(&encode_frames(&manager.snapshot.state));
}

fn step(manager: &mut ServerTickRateManager, region: &mut Region, ticks: i32) {
    manager.snapshot.step.0 = ticks;
    region
        .links
        .broadcast(&encode_frames(&manager.snapshot.step));
}

/// 冲刺报告总从服务器来源发出，随后恢复冲刺前的冻结状态。
/// Report the sprint as the server, then synchronize the restored freeze state.
pub(crate) fn finish(manager: &mut ServerTickRateManager, region: &mut Region) {
    if let Some(message) = manager.finish_sprint() {
        feedback::with_silence(false, || {
            feedback::success(region, console::SOURCE, message, true)
        });
        state(manager, region);
    }
}

pub(super) fn execute(
    global: &mut Global,
    region: &mut CommandWorld<'_>,
    id: PlayerId,
    parsed: &ParsedCommand,
) -> Result<(), CommandFail> {
    let mut literals = parsed
        .nodes
        .iter()
        .filter_map(|&node| match &commands().graph.node(node).kind {
            NodeKind::Literal(s) => Some(s.as_str()),
            _ => None,
        })
        .skip_while(|s| *s != "tick")
        .skip(1);
    let count = global.server_ticks();
    let manager = &mut global.tick_rate;
    let time = parsed.get("time").and_then(Value::as_time).unwrap_or(1);
    let (message, result) = match (literals.next(), literals.next()) {
        (Some("query"), _) => {
            for message in manager.query(count) {
                feedback::success(region, id, message, false);
            }
            feedback::set_result(manager.snapshot.state.rate as i32);
            return Ok(());
        }
        (Some("rate"), _) => {
            let rate = parsed
                .get("rate")
                .and_then(Value::as_float)
                .ok_or_else(|| fail("command.failed"))?;
            manager.set_rate(rate, count);
            state(manager, region);
            (
                Component::translate("commands.tick.rate.success", [tenths(rate).into()]),
                rate as i32,
            )
        }
        (Some("step"), Some("stop")) => {
            if manager.snapshot.step.0 == 0 {
                return Err(fail("commands.tick.step.stop.fail"));
            }
            step(manager, region, 0);
            (
                Component::translate("commands.tick.step.stop.success", []),
                1,
            )
        }
        (Some("step"), _) => {
            if !manager.snapshot.state.frozen {
                return Err(fail("commands.tick.step.fail"));
            }
            step(manager, region, time);
            (
                Component::translate("commands.tick.step.success", [time.into()]),
                1,
            )
        }
        (Some("sprint"), Some("stop")) => {
            if !manager.can_stop_sprint() {
                return Err(fail("commands.tick.sprint.stop.fail"));
            }
            finish(manager, region);
            (
                Component::translate("commands.tick.sprint.stop.success", []),
                1,
            )
        }
        (Some("sprint"), _) => {
            let replaced = manager.start_sprint(time);
            state(manager, region);
            if replaced {
                feedback::success(
                    region,
                    id,
                    Component::translate("commands.tick.sprint.stop.success", []),
                    true,
                );
            }
            (
                Component::translate("commands.tick.status.sprinting", []),
                1,
            )
        }
        (Some("freeze"), _) => {
            if manager.can_stop_sprint() {
                finish(manager, region);
            }
            if manager.snapshot.step.0 > 0 {
                step(manager, region, 0);
            }
            manager.snapshot.state.frozen = true;
            state(manager, region);
            (Component::translate("commands.tick.status.frozen", []), 1)
        }
        (Some("unfreeze"), _) => {
            manager.snapshot.state.frozen = false;
            state(manager, region);
            (Component::translate("commands.tick.status.running", []), 0)
        }
        _ => return Err(fail("command.failed")),
    };
    feedback::success(region, id, message, true);
    feedback::set_result(result);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::command::test_support::Scene;
    use mc_bamboo_protocol::packet::{
        ClientboundPacket,
        play::{TickingState, TickingStep},
    };
    use std::time::Duration;

    #[test]
    fn tick_feedback_and_broadcasts_follow_each_transition() {
        let mut scene = Scene::new(&[("Operator", 3), ("Observer", 0)]);
        assert_eq!(
            scene.run("tick query"),
            (
                vec![
                    "commands.tick.status.running".into(),
                    "commands.tick.query.rate.running(20.0, 0.0, 50.0)".into(),
                    "commands.tick.query.percentiles(0.0, 0.0, 0.0, 100)".into(),
                ],
                Some(20)
            )
        );
        assert_eq!(scene.run("tick step").0, ["commands.tick.step.fail"]);
        assert_eq!(
            scene.run("tick rate 1.25"),
            (vec!["commands.tick.rate.success(1.3)".into()], Some(1))
        );
        assert_eq!(scene.global.tick_rate.interval, Duration::from_millis(800));
        assert_eq!(
            scene.run("tick freeze"),
            (vec!["commands.tick.status.frozen".into()], Some(1))
        );
        assert_eq!(
            scene.packets(1, TickingState::ID).collect::<Vec<_>>(),
            [&[0x3f, 0xa0, 0, 0, 1]]
        );
        assert_eq!(
            scene.run("tick step 0.25s").0,
            ["commands.tick.step.success(5)"]
        );
        assert_eq!(
            scene.packets(1, TickingStep::ID).collect::<Vec<_>>(),
            [&[5]]
        );
        for _ in 0..5 {
            scene.global.tick_rate.tick();
            assert!(scene.global.tick_rate.snapshot.runs_normally);
        }
        scene.global.tick_rate.tick();
        assert!(!scene.global.tick_rate.snapshot.runs_normally);
        assert_eq!(
            scene.run("tick step stop").0,
            ["commands.tick.step.stop.fail"]
        );
        assert_eq!(scene.run("tick step 2").1, Some(1));
        assert_eq!(
            scene.run("tick step stop").0,
            ["commands.tick.step.stop.success"]
        );
        assert_eq!(
            scene.packets(1, TickingStep::ID).collect::<Vec<_>>(),
            [&[0]]
        );
        assert_eq!(
            scene.run("tick unfreeze"),
            (vec!["commands.tick.status.running".into()], Some(0))
        );
    }

    #[test]
    fn replacing_a_sprint_discards_the_old_ticks_elapsed_time() {
        let mut rate = ServerTickRateManager::default();
        let start = std::time::Instant::now();
        rate.start_sprint(5);
        assert!(rate.start_sprint_tick(start));
        assert!(rate.start_sprint(1));
        rate.end_sprint_tick(start + Duration::from_secs(10));
        assert!(rate.start_sprint_tick(start + Duration::from_secs(12)));
        rate.end_sprint_tick(start + Duration::from_millis(12_005));
        assert_eq!(
            rate.finish_sprint().unwrap(),
            Component::translate_typed("commands.tick.sprint.report", [200.into(), "5.00".into()])
        );
    }

    #[test]
    fn tick_sprint_restores_freeze_after_its_last_measured_tick() {
        let mut scene = Scene::new(&[("Operator", 3)]);
        scene.run("tick freeze");
        scene.global.tick_rate.tick();
        assert_eq!(
            scene.run("tick sprint 2").0,
            ["commands.tick.status.sprinting"]
        );
        let rate = &mut scene.global.tick_rate;
        assert!(!rate.snapshot.state.frozen);
        let now = std::time::Instant::now();
        assert!(!rate.start_sprint_tick(now));
        rate.tick();
        for _ in 0..2 {
            assert!(rate.start_sprint_tick(now));
            rate.end_sprint_tick(now + Duration::from_millis(4));
        }
        assert!(!rate.start_sprint_tick(now));
        assert!(rate.sprinting());
        assert!(!rate.can_stop_sprint());
        let report = rate.finish_sprint().unwrap();
        assert_eq!(
            report,
            Component::translate_typed("commands.tick.sprint.report", [250.into(), "4.00".into()])
        );
        assert!(rate.snapshot.state.frozen);
        assert!(!rate.sprinting());
        assert_eq!(
            scene.run("tick sprint stop").0,
            ["commands.tick.sprint.stop.fail"]
        );
    }
}
