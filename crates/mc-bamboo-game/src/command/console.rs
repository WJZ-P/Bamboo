//! 服务器控制台这个命令来源（`CommandSourceStack` 的服务器来源）和它的分发。
//!
//! 官方 `DedicatedServer` 的控制台线程读 stdin，把每行排队，主 tick 线程
//! `handleConsoleInputs` 再执行；命令来源是 `createCommandSourceStack()`：
//! 名字 `Server`、权限 4、`entity == null`（不是世界里的实体）、反馈打日志。
//! Bamboo 里读 stdin 在连接层，命令经 [`Inbound::ConsoleCommand`] 交给世界线程，
//! 世界线程从不读 stdin。
//!
//! The server-console command source (`CommandSourceStack` server source) and its
//! dispatch. The official `DedicatedServer` console thread reads stdin and the main
//! tick thread runs each line with a source named `Server`, permission 4, no entity,
//! and feedback to the log. Bamboo reads stdin in the connection layer and hands
//! commands to the world thread via [`Inbound::ConsoleCommand`]; the world thread
//! never reads stdin.

use std::sync::{Arc, Mutex, PoisonError};

use mc_bamboo_command::permission;

#[cfg(test)]
use crate::region::Region;
use crate::{
    command::{CommandWorld, run_prefixed},
    global::Global,
    global_port::GlobalPort,
    inbound::PlayerId,
};

/// 控制台来源的显示名，官方 `createCommandSourceStack` 的 `Component.literal("Server")`。
///
/// The console source's display name: official `Component.literal("Server")`.
pub(crate) const NAME: &str = "Server";

/// 控制台来源的权限，官方 `LevelBasedPermissionSet.OWNER` = 4。
///
/// The console source's permission level: official `LevelBasedPermissionSet.OWNER` = 4.
pub(crate) const PERMISSION: u8 = permission::OWNERS;

/// 控制台来源的占位 `PlayerId`。真实玩家 ID 从 1 起递增，永远取不到这个值；
/// 它不会出现在 `region.players` 里（官方控制台来源 `entity == null`）。
///
/// Sentinel `PlayerId` for the console source. Real player ids start at 1 and increase,
/// so they never reach this value; it is absent from `region.players` because the
/// official console source has `entity == null`.
pub(crate) const SOURCE: PlayerId = PlayerId(i32::MIN);

/// 远程控制台使用独立来源，以便回送反馈和识别广播者。
///
/// A separate source for remote console feedback and broadcasts.
pub(crate) const RCON: PlayerId = PlayerId(i32::MIN + 2);

thread_local! {
    static OUTPUT: std::cell::RefCell<String> = const { std::cell::RefCell::new(String::new()) };
}

/// 一条控制台命令的结果。 / What one console command came to.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Answer {
    /// 这条命令报过错。 / The command reported a failure.
    pub failed: bool,
    /// 给控制台的每一行，翻译好的，和日志里一样。 / Every line for the console, as logged.
    pub output: Vec<String>,
}

/// 收结果的人。在世界线程上调用，不能等。 / Takes the answer on the world thread; must not wait.
pub type Reply = Box<dyn FnOnce(Answer) + Send>;

/// 等着一条控制台命令结果的人，和到现在为止的输出。命令里要等区块的那部分（`/spreadplayers`）
/// 也拿着一份，全部做完、最后一份放下时才交出去。
///
/// Whoever waits for a console command, with the output so far. A part of the command that waits for
/// chunks (`/spreadplayers`) holds it too; the answer goes out when the last holder lets go.
pub(crate) struct Waiting(Mutex<(Answer, Option<Reply>)>);

impl Waiting {
    pub(crate) fn new(reply: Reply) -> Arc<Self> {
        Arc::new(Self(Mutex::new((Answer::default(), Some(reply)))))
    }

    fn note(&self, note: impl FnOnce(&mut Answer)) {
        note(&mut self.0.lock().unwrap_or_else(PoisonError::into_inner).0);
    }
}

impl Drop for Waiting {
    fn drop(&mut self) {
        let (answer, reply) = self.0.get_mut().unwrap_or_else(PoisonError::into_inner);
        if let Some(reply) = reply.take() {
            reply(std::mem::take(answer));
        }
    }
}

thread_local! {
    /// 有人等着看输出时，发给服务器控制台的每一行也记在这里。
    /// While someone waits for the output, each line for the server console is noted here too.
    static WAITING: std::cell::RefCell<Option<Arc<Waiting>>> = const { std::cell::RefCell::new(None) };
}

/// 跑 `work` 时发给控制台的都记给 `waiting`。
/// Note whatever goes to the console during `work` for `waiting`.
pub(crate) fn heard_by<R>(waiting: Option<Arc<Waiting>>, work: impl FnOnce() -> R) -> R {
    let before = WAITING.replace(waiting);
    let result = work();
    WAITING.set(before);
    result
}

/// 现在有谁在等。 / Whoever is waiting right now.
pub(crate) fn waiting() -> Option<Arc<Waiting>> {
    WAITING.with_borrow(Clone::clone)
}

pub(crate) fn note(line: &str) {
    if let Some(waiting) = waiting() {
        waiting.note(|answer| answer.output.extend(line.split('\n').map(str::to_owned)));
    }
}

pub(crate) fn note_failure() {
    if let Some(waiting) = waiting() {
        waiting.note(|answer| answer.failed = true);
    }
}

pub(crate) fn name(id: PlayerId) -> &'static str {
    if id == RCON { "Rcon" } else { NAME }
}

pub(crate) fn capture(content: &mc_bamboo_protocol::text::Component) {
    OUTPUT.with_borrow_mut(|out| super::rcon_text::append(content.tag(), out));
}

pub(crate) fn on_rcon_command_in(
    global: &mut Global,
    world: &mut CommandWorld<'_>,
    line: &str,
) -> String {
    OUTPUT.with_borrow_mut(String::clear);
    run_console(global, world, RCON, line);
    OUTPUT.take()
}

/// 这个来源是不是服务器控制台。
///
/// Whether a source is the server console.
pub(crate) fn is_console(id: PlayerId) -> bool {
    id == SOURCE || id == RCON
}

/// 官方 `DedicatedServer.handleConsoleInputs` → `Commands.performPrefixedCommand`：
/// 去掉一个可选的前导 `/`，按权限 4 解析，把结果交给玩家命令共用的动作表执行。
/// 控制台命令不走签名聊天（那是玩家聊天命令才有的）。
///
/// Official `DedicatedServer.handleConsoleInputs` → `Commands.performPrefixedCommand`:
/// strip one optional leading `/`, parse at permission 4, and run the result through the
/// same action table player commands use. Console commands skip signed-chat handling.
///
/// 控制台没有岛，命令全部在主控以直接实现执行（岛的实施计划 2 节第 8 条）。
///
/// The console has no island; every command runs on the master with the direct
/// port (island plan, section 2, item 8).
#[cfg(test)]
pub(crate) fn on_console_command(global: &mut Global, region: &mut Region, line: &str) {
    on_console_command_in(global, &mut CommandWorld::single(region), line);
}

/// 同 [`on_console_command`]，在主控借来的几个维度上执行。
///
/// Like [`on_console_command`], on the dimensions the master lent.
pub(crate) fn on_console_command_in(global: &mut Global, world: &mut CommandWorld<'_>, line: &str) {
    run_console(global, world, SOURCE, line);
}

fn run_console(global: &mut Global, world: &mut CommandWorld<'_>, source: PlayerId, line: &str) {
    with_mailbox(world, |world| {
        run_prefixed(&mut GlobalPort::Direct(global), world, source, line);
    });
}

/// 控制台命令在主控执行：写给玩家的帧经岛的出站信箱（见 `global_port::apply`）。借了几个维度时
/// 不开信箱：合池要在几份之间搬玩家，信箱开着搬不了；这时岛都停放着，直接写和信箱交付的先后、
/// 时点一样。
///
/// A console command runs on the master: frames go through the island's outbound mailbox (see
/// `global_port::apply`). With several dimensions lent the mailbox stays closed: pooling moves
/// players between shares, which an open mailbox forbids; every island is parked then, so direct
/// writes land in the same order and at the same point.
pub(crate) fn with_mailbox<R>(
    world: &mut CommandWorld<'_>,
    work: impl FnOnce(&mut CommandWorld<'_>) -> R,
) -> R {
    let several = world.dims().nth(1).is_some();
    if !several {
        world.links.open_mailbox();
    }
    let result = work(world);
    if !several {
        world.links.deliver_mailbox();
    }
    result
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use mc_bamboo_protocol::packet::play::{ClientInformation, GameMode};
    use mc_bamboo_world::flat;
    use uuid::Uuid;

    use super::*;
    use crate::{
        inbound::{PlayerId, PlayerSink},
        outgoing::Outgoing,
        player::Player,
    };

    #[derive(Default, Clone)]
    struct Sink(Arc<Mutex<Vec<u8>>>);

    impl PlayerSink for Sink {
        fn send(&mut self, frames: Outgoing) -> bool {
            self.0
                .lock()
                .expect("测试输出锁不该中毒")
                .extend(frames.to_raw_bytes());
            true
        }

        fn close(&mut self) {}
    }

    /// 一名等级 4 的在线 OP，能收到控制台命令广播的 `chat.type.admin`。
    ///
    /// One level-4 online op that can receive the console command's `chat.type.admin`.
    fn world_with_op() -> (Global, Region, Sink) {
        let mut region = Region::new(2, 20, false);
        region.global.send_command_feedback = true;
        region.broadcast_console_to_ops = true;
        let id = PlayerId(1);
        let mut player = Player::new(
            id,
            Uuid::from_u128(1),
            "Mochi".to_owned(),
            GameMode::Creative,
            ClientInformation::default(),
            mc_bamboo_core::Vec3::new(8.5, f64::from(flat::surface_y() + 1), 8.5),
        );
        player.permission_level = 4;
        player.is_op = true;
        region.insert_player(player);
        let sink = Sink::default();
        region.links.add(id, Box::new(sink.clone()));
        (Global::default(), region, sink)
    }

    /// `chat.type.admin` 和来源名都写进 `SystemChat` 的 NBT，直接找这两段文本。
    ///
    /// `chat.type.admin` and the source name appear in the `SystemChat` NBT bytes.
    fn broadcasted(sink: &Sink) -> bool {
        let bytes = sink.0.lock().expect("测试输出锁不该中毒").clone();
        let text = String::from_utf8_lossy(&bytes);
        text.contains("chat.type.admin") && text.contains(NAME)
    }

    #[test]
    fn console_stop_requests_shutdown_at_owner_permission() {
        let (mut global, mut region, _sink) = world_with_op();
        // `/stop` 要等级 4：命令能到达 stop 节点，说明控制台按等级 4 解析。
        // `/stop` needs level 4: reaching the node proves the console parses at level 4.
        on_console_command(&mut global, &mut region, "stop");
        assert!(global.admin.stop_requested);
    }

    /// 带选择器、写明目标的命令从控制台都能用：权限按 4 级算，也不要求来源是实体。
    ///
    /// Commands with explicit selector targets all work from the console: permission 4,
    /// and no entity source needed.
    #[test]
    fn selectors_with_explicit_targets_work_from_the_console() {
        for line in [
            "give @a minecraft:oak_log 3",
            "clear @a minecraft:dirt",
            "tp @a 1 100 1",
            "tp @a 1 100 1 90 0",
            "teleport @a @r",
            "tellraw @a {\"text\":\"hi\"}",
            "title @a title {\"text\":\"hi\"}",
            "msg @a hi",
            "ride @r dismount",
            "enchant @a minecraft:sharpness",
            "effect give @a minecraft:speed",
            "gamemode creative @a",
            "xp add @a 1",
            "item replace entity @a weapon.mainhand with minecraft:stone",
            "loot give @a loot minecraft:blocks/stone",
            "playsound minecraft:block.note_block.harp master @a",
            "stopsound @a",
            "particle minecraft:flame 0 100 0 0 0 0 0 1 force @a",
            "spawnpoint @a 0 100 0",
            "spectate @r @r",
            "recipe give @a *",
            "advancement grant @a everything",
            "tag @a add x",
            "damage @r 1",
            "swing @a",
            "kick @a",
            "kill @a",
        ] {
            let (mut global, mut region, _sink) = world_with_op();
            let out = on_rcon_command_in(&mut global, &mut CommandWorld::single(&mut region), line);
            assert!(
                !out.contains("Selector not allowed") && !out.contains("entity is required"),
                "{line}: {out}"
            );
            println!("{line} => {out}");
        }
    }

    /// 官方 `BlockPosArgument.getLoadedBlockPos`：区块没加载时说没加载，不说放不了。
    /// Official `getLoadedBlockPos`: an unloaded chunk is reported as unloaded.
    #[test]
    fn block_commands_report_an_unloaded_position() {
        for line in [
            "setblock 100000 100 100000 minecraft:stone",
            "fill 100000 100 100000 100001 100 100001 minecraft:stone",
        ] {
            let (mut global, mut region, _sink) = world_with_op();
            region.chunks = mc_bamboo_world::store::ChunkStore::loaded();
            let out = on_rcon_command_in(&mut global, &mut CommandWorld::single(&mut region), line);
            assert!(out.contains("not loaded"), "{line}: {out}");
        }
    }

    #[test]
    fn a_leading_slash_is_optional() {
        let (mut global, mut region, _sink) = world_with_op();
        on_console_command(&mut global, &mut region, "/stop");
        assert!(global.admin.stop_requested);
    }

    #[test]
    fn an_unknown_command_does_not_request_shutdown() {
        let (mut global, mut region, _sink) = world_with_op();
        on_console_command(&mut global, &mut region, "definitely-not-a-command");
        assert!(!global.admin.stop_requested);
    }

    #[test]
    fn console_feedback_broadcasts_to_ops_when_enabled() {
        let (mut global, mut region, sink) = world_with_op();
        region.broadcast_console_to_ops = true;
        on_console_command(&mut global, &mut region, "stop");
        region.links.flush();
        assert!(broadcasted(&sink));
    }

    #[test]
    fn remote_feedback_uses_the_remote_broadcast_setting() {
        for broadcast in [false, true] {
            let (mut global, mut region, sink) = world_with_op();
            region.global.properties.broadcast_rcon_to_ops = broadcast;
            region.broadcast_console_to_ops = !broadcast;
            let out =
                on_rcon_command_in(&mut global, &mut CommandWorld::single(&mut region), "stop");
            assert_eq!(out, "Stopping the server");
            assert!(global.admin.stop_requested);
            region.links.flush();
            let bytes = sink.0.lock().unwrap();
            let text = String::from_utf8_lossy(&bytes);
            assert_eq!(
                text.contains("chat.type.admin") && text.contains("Rcon"),
                broadcast
            );
        }
    }

    #[test]
    fn console_feedback_does_not_broadcast_when_disabled() {
        let (mut global, mut region, sink) = world_with_op();
        region.broadcast_console_to_ops = false;
        on_console_command(&mut global, &mut region, "stop");
        region.links.flush();
        assert!(!broadcasted(&sink));
    }
}
