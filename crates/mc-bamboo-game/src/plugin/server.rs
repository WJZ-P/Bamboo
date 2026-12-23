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
    /// 广播之前先问过插件、按隐身挑人。 / Ask plugins and pick who may hear it before broadcasting.
    Announce(Notice),
    Hidden {
        plugin: usize,
        player: PlayerId,
        what: u32,
    },
    SeesHidden {
        plugin: usize,
        viewer: PlayerId,
        sees: bool,
    },
    NameTag {
        plugin: usize,
        player: PlayerId,
        tag: Option<mc_bamboo_plugin::NameTagLayer>,
    },
    TabOrder {
        plugin: usize,
        player: PlayerId,
        order: i32,
    },
}

/// 一条进出、死亡、进度的广播。 / A join, quit, death or advancement message.
pub(crate) struct Notice {
    /// `ANNOUNCE_*`。
    pub kind: u32,
    pub player: PlayerId,
    pub uuid: uuid::Uuid,
    pub name: String,
    pub killer: Handle,
    pub text: Component,
}

impl Notice {
    pub(crate) fn into_effect(self) -> GlobalEffect {
        GlobalEffect::PluginServer(Box::new(ServerChange::Announce(self)))
    }

    /// 问过监听器以后要发的话，`None` 是取消了。 / What to send after the listeners, `None` if cancelled.
    pub(crate) fn settle(&self, session: &Session, ctx: &mut Call<'_, '_>) -> Option<Component> {
        let text = mc_bamboo_nbt::json::tag_to_json(self.text.tag()).to_string();
        let (high, low) = self.uuid.as_u64_pair();
        let mut event = abi::Announcement {
            header: header::<abi::Announcement>(),
            player: handle(self.player),
            uuid: abi::Uuid { high, low },
            kind: self.kind,
            reserved: 0,
            killer: self.killer,
            text: abi::Str::borrowed(&text),
        };
        let draft = ctx.editing(abi::ANNOUNCEMENT, |ctx| unsafe {
            session.hooks.dispatch(&mut event, ctx, None);
        });
        (event.header.flags & abi::CANCELLED == 0)
            .then(|| draft.text.unwrap_or_else(|| self.text.clone()))
    }
}

/// 这名玩家的公告要不要先交给主控问插件、挑人；都不用时照原来的路直接广播。
/// Whether this player's messages go through the master first, to ask plugins and pick who hears
/// them. Otherwise they are broadcast the usual way.
pub(crate) fn screens_notices(local: Option<&IslandPlugins>, player: &Player) -> bool {
    local
        .is_some_and(|local| player.unannounced() || local.session.hooks.listens(abi::ANNOUNCEMENT))
}

/// 岛上的一件事交给主控办。 / Hand something from an island to the master.
pub(crate) fn submit(local: Option<&IslandPlugins>, effect: GlobalEffect) {
    if let Some(local) = local {
        local.bridge.append(vec![effect]);
    }
}

/// 监听器对一次事件的修改。 / What listeners change about one event.
#[derive(Default)]
pub(crate) struct Draft {
    /// `None` 是所有人。 / `None` is everyone.
    pub recipients: Option<BTreeSet<PlayerId>>,
    pub content: Option<Component>,
    pub text: Option<Component>,
    pub lines: Option<[Component; 4]>,
}

pub(super) struct Edits {
    kind: u16,
    pending: Draft,
    kept: Draft,
}

impl Edits {
    fn finish(&mut self, accept: bool) {
        let pending = std::mem::take(&mut self.pending);
        if !accept {
            return;
        }
        let kept = &mut self.kept;
        // 几个监听器都挑了人时，都挑中的才收得到。
        // When several listeners picked recipients, only those picked by all of them receive it.
        kept.recipients = match (kept.recipients.take(), pending.recipients) {
            (Some(before), Some(now)) => Some(&before & &now),
            (before, now) => before.or(now),
        };
        kept.content = pending.content.or(kept.content.take());
        kept.text = pending.text.or(kept.text.take());
        kept.lines = pending.lines.or(kept.lines.take());
    }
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
    /// 分发一个能改的事件，交出采纳了的修改。 / Dispatch an editable event and return the accepted edits.
    pub(crate) fn editing(&mut self, kind: u16, dispatch: impl FnOnce(&mut Self)) -> Draft {
        self.server = Some(Box::new(Edits {
            kind,
            pending: Draft::default(),
            kept: Draft::default(),
        }));
        dispatch(self);
        self.server
            .take()
            .map_or_else(Draft::default, |edits| edits.kept)
    }

    fn draft(&mut self, kind: u16) -> Result<&mut Draft, Status> {
        let edits = self
            .server
            .as_deref_mut()
            .filter(|edits| edits.kind == kind);
        edits
            .map(|edits| &mut edits.pending)
            .ok_or(Status::UNAVAILABLE)
    }

    /// 这一刻的在线名单上有他。 / He is on this tick's roster.
    fn online(&self, player: Handle) -> Result<PlayerId, Status> {
        let id = player_id(player).ok_or(Status::GONE)?;
        let view = match &self.access {
            Access::Island(region) if region.players.contains_key(&id) => return Ok(id),
            Access::Island(region) => region.global.plugin_permissions.as_ref(),
            Access::Global(snapshot) => snapshot.permissions.as_ref(),
            _ => None,
        };
        let gone = view.is_some_and(|view| !view.players.contains_key(&id));
        if gone { Err(Status::GONE) } else { Ok(id) }
    }

    fn ask_master(&mut self, change: ServerChange) {
        self.effects
            .push(GlobalEffect::PluginServer(Box::new(change)));
    }
}

impl ServerContext for Call<'_, '_> {
    fn refresh_commands(&mut self, player: Option<Handle>) -> Result<(), Status> {
        let player = player.map(|player| self.online(player)).transpose()?;
        self.ask_master(ServerChange::Refresh(player));
        Ok(())
    }

    fn set_hidden(&mut self, plugin: usize, player: Handle, what: u32) -> Result<(), Status> {
        let player = self.online(player)?;
        self.ask_master(ServerChange::Hidden {
            plugin,
            player,
            what,
        });
        Ok(())
    }

    fn set_sees_hidden(&mut self, plugin: usize, viewer: Handle, sees: bool) -> Result<(), Status> {
        let viewer = self.online(viewer)?;
        self.ask_master(ServerChange::SeesHidden {
            plugin,
            viewer,
            sees,
        });
        Ok(())
    }

    fn set_name_tag(
        &mut self,
        plugin: usize,
        player: Handle,
        tag: Option<mc_bamboo_plugin::NameTagLayer>,
    ) -> Result<(), Status> {
        let player = self.online(player)?;
        self.ask_master(ServerChange::NameTag {
            plugin,
            player,
            tag,
        });
        Ok(())
    }

    fn set_tab_order(&mut self, plugin: usize, player: Handle, order: i32) -> Result<(), Status> {
        let player = self.online(player)?;
        self.ask_master(ServerChange::TabOrder {
            plugin,
            player,
            order,
        });
        Ok(())
    }

    fn chat_recipients(&mut self, players: &[Handle]) -> Result<(), Status> {
        let draft = self.draft(abi::PLAYER_CHAT)?;
        let players = players
            .iter()
            .map(|&player| player_id(player).ok_or(Status::GONE));
        draft.recipients = Some(players.collect::<Result<_, _>>()?);
        Ok(())
    }

    fn chat_content(&mut self, text: Component) -> Result<(), Status> {
        self.draft(abi::PLAYER_CHAT)?.content = Some(text);
        Ok(())
    }

    fn set_event_text(&mut self, text: Component) -> Result<(), Status> {
        self.draft(abi::ANNOUNCEMENT)?.text = Some(text);
        Ok(())
    }

    fn set_event_sign_lines(&mut self, lines: [Component; 4]) -> Result<(), Status> {
        self.draft(abi::SIGN_EDIT)?.lines = Some(lines);
        Ok(())
    }

    fn finish_server_edits(&mut self, _kind: u16, accept: bool) {
        if let Some(edits) = &mut self.server {
            edits.finish(accept);
        }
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
        let player = (as_player != 0)
            .then(|| self.online(as_player))
            .transpose()?;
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
