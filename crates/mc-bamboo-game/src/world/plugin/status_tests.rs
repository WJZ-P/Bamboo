//! 插件出错停用时，管理员听得到、`/plugins` 说得清，其他人不受打扰。
//! When a plugin stops, administrators hear of it and `/plugins` explains it; nobody else is told.
use super::super::tests::{Client, Frame, Harness};
use super::tests::has_message;
use bamboo_plugin::{Plugin, Registrar, Status, abi};
use mc_bamboo_protocol::{
    packet::play::{PlayRequest, SystemChat},
    text::{Color, Component},
};

macro_rules! plugin {
    ($name:ident, $command:literal) => {
        mod $name {
            use super::*;
            struct Fuse;
            impl Plugin for Fuse {
                fn on_load(reg: &Registrar) -> Result<Self, Status> {
                    reg.command($command, 0, 0)?;
                    Ok(Self)
                }
                fn on_enable(&self) -> Status {
                    Status::OK
                }
                fn on_disable(&self) -> Status {
                    Status::OK
                }
                fn on_command(&self, _: abi::Handle, args: &str, _: u64) -> Result<(), Status> {
                    assert_ne!(args, "now", "the fuse is lit");
                    Err(Status::REFUSED)
                }
            }
            bamboo_plugin::export_plugin!(Fuse, static_when = test);
        }
    };
}
plugin!(fuse, "blow");
plugin!(steady, "stay");

const STOPPED: &str = "插件 fuse 停了：它在执行命令时崩溃，已经停用。它的命令和保护现在都不起作用。\
    重启会再试一次；还是这样就把 logs/latest.log 发给作者。";
const LISTED: &str = "  [stopped] fuse: It crashed while running a command and was turned off. Its commands and \
    protections do nothing now. A restart tries again; if it happens again, send its author \
    logs/latest.log.";

fn says(frames: &[Frame], text: &str, color: Color) -> bool {
    let packet = SystemChat {
        content: &Component::text(text).color(color),
        overlay: false,
    };
    let body = super::super::tests::body_of(crate::links::encode_frames(&packet));
    frames.iter().any(|frame| frame.body == body)
}

/// 断言没过时看收到了什么。 / What arrived, for failed assertions.
fn chat(frames: &[Frame]) -> String {
    let chat = frames
        .iter()
        .filter(|frame| frame.id == mc_bamboo_data::packets::play::clientbound::SYSTEM_CHAT);
    let lines: Vec<_> = chat
        .map(|frame| String::from_utf8_lossy(&frame.body))
        .collect();
    lines.join("\n")
}

fn command(h: &mut Harness, client: &Client, line: &str) {
    h.request(client, PlayRequest::unsigned_command(line));
    h.tick();
    h.tick();
}

fn story(threads: usize) {
    let mut h = Harness::new_islands(2, threads);
    if let Some(session) = h.world.plugins.take() {
        session.hooks.disable();
        h.world.master.global.plugin_timers = Default::default();
    }
    let mut loader = mc_bamboo_plugin::Loader::default();
    for (id, entry) in [
        ("fuse", fuse::bamboo_plugin_v1()),
        ("steady", steady::bamboo_plugin_v1()),
    ] {
        let here = std::path::Path::new(".");
        unsafe { loader.register(id, here, entry).unwrap() };
    }
    h.world.install_plugins(loader.freeze().unwrap(), true);
    let admin = h.join_and_settle("Admin");
    let guest = h.join_and_settle("Guest");
    // 两个人在两座岛上，消息要送得到不在场的管理员。 / The administrator is on another island.
    h.move_to(&guest, 640.5, 8.5);
    h.receive_all_chunks(&guest);
    assert_ne!(
        h.world.islands.island_of_player(admin.id),
        h.world.islands.island_of_player(guest.id)
    );
    let player = h.player_region(&admin).players.get_mut(&admin.id).unwrap();
    (player.is_op, player.permission_level) = (true, 4);
    player.client.language = "zh_cn".into();

    command(&mut h, &guest, "stay");
    admin.take_frames();
    guest.take_frames();
    command(&mut h, &guest, "blow now");
    let told = admin.take_frames();
    assert!(says(&told, STOPPED, Color::Red), "{}", chat(&told));
    assert!(!says(&guest.take_frames(), STOPPED, Color::Red));
    // 只说一次。 / Only once.
    h.tick();
    assert!(!says(&admin.take_frames(), STOPPED, Color::Red));

    command(&mut h, &guest, "plugins");
    assert!(has_message(&guest.take_frames(), "fuse, steady"));
    let player = h.player_region(&admin).players.get_mut(&admin.id).unwrap();
    player.client.language = "en_us".into();
    admin.take_frames();
    command(&mut h, &admin, "plugins");
    let listed = admin.take_frames();
    for (text, color) in [
        ("Plugins: 1 running, 1 stopped by an error", Color::White),
        (LISTED, Color::Red),
        (
            "  [running] steady: errors so far: 1, still running; the latest was command stay: REFUSED",
            Color::Yellow,
        ),
    ] {
        assert!(says(&listed, text, color), "{}", chat(&listed));
    }

    // 下次进服的管理员也知道。 / An administrator joining later learns of it too.
    h.inbox_sender()
        .send(crate::inbound::Inbound::Leave { player: guest.id })
        .unwrap();
    h.tick();
    let back = h.join_request("Guest", guest.uuid, |request| {
        (request.permission_level, request.is_op) = (3, true);
    });
    h.tick();
    let greeted = back.take_frames();
    assert!(
        says(
            &greeted,
            "Plugins not working: fuse. Type /plugins for the reasons and what to do",
            Color::Gold
        ),
        "{}",
        chat(&greeted)
    );
    h.world.plugins.as_ref().unwrap().hooks.disable();
}

/// 单线程和各岛并行各一遍。插件在一个进程里只有一份实例，两遍不能同时跑。
/// With one thread, then with islands in parallel. A plugin has one instance per process, so the
/// two cannot run at once.
#[test]
fn administrators_hear_of_a_stopped_plugin() {
    for threads in [0, 2] {
        story(threads);
    }
}
