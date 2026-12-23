//! 契约八：命令、权限、公告、登录、聊天、隐身、名牌。
//! Section 8: commands, permissions, announcements, login, chat, hiding and name tags.
use super::*;
use crate::command::{console, feedback, source};
use mc_bamboo_plugin::{ServerAnywhere, ServerContext};
use std::{cell::Cell, collections::BTreeSet};

/// 权限节点表，装插件时就定下来。 / The permission nodes, settled when plugins are installed.
pub(crate) struct Nodes(pub Vec<(String, u8)>);

impl ServerAnywhere for Nodes {
    fn permission_node_at(&self, index: u32) -> Result<(String, u8), Status> {
        self.0.get(index as usize).cloned().ok_or(Status::NOT_FOUND)
    }
}

/// 交给主控的一件事。 / Something for the master to do.
pub(crate) enum ServerChange {
    /// 重发命令树，`None` 是所有人。 / Resend command trees; `None` is everyone.
    Refresh(Option<PlayerId>),
    Run(Errand),
}

/// 插件排的一条命令。 / A command queued by a plugin.
pub(crate) struct Errand {
    pub plugin: usize,
    /// `None` 是控制台。 / `None` is the console.
    pub player: Option<PlayerId>,
    pub level: u8,
    pub line: String,
    pub done: Option<Scheduled>,
}

/// 主控上攒着、每刻开头办一次的事。 / What the master gathers and serves once at each tick's start.
#[derive(Default)]
pub(crate) struct Desk {
    pub errands: Vec<Errand>,
    pub everyone: bool,
    pub players: BTreeSet<PlayerId>,
}

thread_local! {
    static SENDER: Cell<Option<PlayerId>> = const { Cell::new(None) };
}

/// 插件的命令回调期间记住命令来源，回话和查来源都认它。
/// Remember the command source during a plugin's command callback, for replies and lookups.
pub(crate) fn during_command<T>(id: PlayerId, work: impl FnOnce() -> T) -> T {
    struct Restore(Option<PlayerId>);
    impl Drop for Restore {
        fn drop(&mut self) {
            SENDER.set(self.0);
        }
    }
    let _restore = Restore(SENDER.replace(Some(id)));
    work()
}

/// 真正敲命令的玩家，不是玩家时是 0。 / The player who typed the command, or zero.
pub(crate) fn typist(world: &impl Dims, id: PlayerId) -> Handle {
    let region = world.holder(source::Entity::Player(id));
    region.players.get(&id).map_or(0, |_| handle(id))
}

fn describe(world: &impl Dims, id: PlayerId) -> abi::SenderInfo {
    let source = source::of(world, id);
    let player = typist(world, id);
    let kind = if crate::datapack::exec::in_function() {
        abi::SENDER_FUNCTION
    } else if crate::base_command_block::tracks_output(id).is_some() {
        abi::SENDER_COMMAND_BLOCK
    } else if id == console::RCON {
        abi::SENDER_RCON
    } else if console::is_console(id) {
        abi::SENDER_CONSOLE
    } else if player != 0 {
        abi::SENDER_PLAYER
    } else {
        abi::SENDER_ENTITY
    };
    let entity = match source.entity {
        Some(source::Entity::Player(id)) => handle(id),
        Some(source::Entity::World(uid)) => handle(PlayerId(uid)),
        None => 0,
    };
    abi::SenderInfo {
        kind,
        player,
        entity,
        level: source::level(world, id).into(),
        location: abi::Location {
            dimension: source.dim.unwrap_or_else(|| world.here_dim()).index() as u64,
            x: source.position.x,
            y: source.position.y,
            z: source.position.z,
        },
        ..Default::default()
    }
}

impl Call<'_, '_> {
    fn ask_master(&mut self, change: ServerChange) {
        self.effects
            .push(GlobalEffect::PluginServer(Box::new(change)));
    }
}

/// 0 之外的句柄要像样。 / A handle other than zero has to look like one.
fn known(player: Handle) -> Result<PlayerId, Status> {
    player_id(player).ok_or(Status::GONE)
}

impl ServerContext for Call<'_, '_> {
    fn refresh_commands(&mut self, player: Option<Handle>) -> Result<(), Status> {
        let player = player.map(known).transpose()?;
        self.ask_master(ServerChange::Refresh(player));
        Ok(())
    }

    fn reply(&mut self, text: Component) -> Result<(), Status> {
        let id = SENDER.get().ok_or(Status::NO_CONTEXT)?;
        let region: &mut Region = match &mut self.access {
            Access::Island(region) => region,
            Access::World(world) => world,
            _ => return Err(Status::UNAVAILABLE),
        };
        // 官方 `sendSystemMessage`：静默的来源（函数、告示牌）什么都收不到。
        // As in vanilla `sendSystemMessage`, silent sources (functions, signs) hear nothing.
        if !feedback::is_silent() {
            feedback::send_system(region, id, &text);
        }
        Ok(())
    }

    fn sender_info(&mut self) -> Result<abi::SenderInfo, Status> {
        let id = SENDER.get().ok_or(Status::NO_CONTEXT)?;
        match &self.access {
            Access::Island(region) => Ok(describe(&**region, id)),
            Access::World(world) => Ok(describe(&**world, id)),
            _ => Err(Status::UNAVAILABLE),
        }
    }

    fn run_command(
        &mut self,
        plugin: usize,
        as_player: Handle,
        level: u8,
        line: &str,
        done: Option<Scheduled>,
    ) -> Result<(), Status> {
        let player = (as_player != 0).then(|| known(as_player)).transpose()?;
        self.ask_master(ServerChange::Run(Errand {
            plugin,
            player,
            level,
            line: line.to_owned(),
            done,
        }));
        Ok(())
    }
}
