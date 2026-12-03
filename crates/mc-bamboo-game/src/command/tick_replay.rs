use super::feedback;
use crate::{global::Global, inbound::PlayerId, region::Region};

thread_local! {
    static SERVER_MESSAGES: std::cell::RefCell<Option<Vec<serde_json::Value>>> = const { std::cell::RefCell::new(None) };
}

pub(super) fn record_server_message(message: &mc_bamboo_protocol::text::Component) {
    SERVER_MESSAGES.with_borrow_mut(|slot| {
        if let Some(messages) = slot {
            messages.push(mc_bamboo_loot::tag_to_json(message.tag()));
        }
    });
}

/// 在同一份主控状态下依次运行节拍命令，记录执行结果和完整反馈。
/// Run consecutive tick commands against one clock and record results and feedback.
pub fn replay_tick_commands(lines: &[&str]) -> Vec<serde_json::Value> {
    use mc_bamboo_protocol::packet::play::{ClientInformation, GameMode};
    let mut global = Global::default();
    global.increment_server_ticks();
    global
        .tick_rate
        .record_tick(std::time::Duration::from_millis(15));
    global.increment_server_ticks();
    let mut region = Region::new(2, 20, false);
    global.publish(&mut region);
    let id = PlayerId(1);
    let mut player = crate::player::Player::new(
        id,
        uuid::Uuid::from_u128(1),
        "Kitten".into(),
        GameMode::Creative,
        ClientInformation::default(),
        mc_bamboo_core::Vec3::default(),
    );
    player.permission_level = 3;
    region.insert_player(player);
    let mut rows = Vec::new();
    for &line in lines {
        feedback::take_result();
        SERVER_MESSAGES.with_borrow_mut(|slot| *slot = Some(Vec::new()));
        let before = crate::chat::oracle_feedback::len();
        super::on_command_public(&mut global, &mut region, id, line);
        let messages: Vec<_> = crate::chat::oracle_feedback::from(before)
            .iter()
            .map(|component| mc_bamboo_loot::tag_to_json(component.tag()))
            .collect();
        let reports = SERVER_MESSAGES.with_borrow_mut(Option::take);
        rows.push(serde_json::json!({
            "line": line, "result": feedback::take_result(), "feedback": messages, "reports": reports
        }));
        if line == "tick sprint 1s" {
            let start = std::time::Instant::now();
            global.tick_rate.tick();
            assert!(global.tick_rate.start_sprint_tick(start));
            global
                .tick_rate
                .end_sprint_tick(start + std::time::Duration::from_micros(4125));
        }
    }
    rows
}

/// 用正式世界循环逐刻读游戏时间、无人车、载人车的刻数和待执行的方块刻数。
/// Sample game time, empty and occupied minecart ages, and pending block ticks in the world loop.
pub fn replay_tick_world() -> Vec<[i64; 4]> {
    use mc_bamboo_blocks::{
        entity::{Entity, minecart::MinecartKind},
        ticks::TickPriority,
    };
    use mc_bamboo_core::{BlockPos, Vec3};
    use mc_bamboo_protocol::packet::play::{ClientInformation, GameMode};
    let (_inbox, receiver) = crate::inbound::channel();
    let mut world = crate::World::new_infinite_flat_for_tests(
        crate::WorldConfig {
            islands: false,
            island_threads: 0,
            ..Default::default()
        },
        receiver,
    );
    let region = &mut world.islands.region;
    let id = PlayerId(1);
    let position = Vec3::new(8.5, -60.0, 8.5);
    region.insert_player(crate::player::Player::new(
        id,
        uuid::Uuid::from_u128(1),
        "Kitten".into(),
        GameMode::Creative,
        ClientInformation::default(),
        position,
    ));
    let empty = region.entities.spawn(Entity::minecart(
        MinecartKind::Rideable,
        Vec3::new(4.5, -60.0, 4.5),
    ));
    let ridden = region
        .entities
        .spawn(Entity::minecart(MinecartKind::Rideable, position));
    crate::riding::mount(region, id, ridden);
    region.block_ticks.schedule(
        BlockPos::new(5, -59, 5),
        mc_bamboo_data::blocks::STONE as usize,
        3,
        TickPriority::Normal,
    );
    let mut trace = Vec::new();
    for i in 0..10 {
        let snapshot = &mut world.master.global.tick_rate.snapshot;
        match i {
            1 => snapshot.state.frozen = true,
            3 => snapshot.step.0 = 3,
            8 => snapshot.state.frozen = false,
            _ => {}
        }
        world.tick_unpaced();
        let region = &world.islands.region;
        trace.push([
            region.tick.game_time(),
            region.entities.get(empty).unwrap().tick_count.into(),
            region.entities.get(ridden).unwrap().tick_count.into(),
            region.block_ticks.pending().count() as i64,
        ]);
    }
    trace
}
