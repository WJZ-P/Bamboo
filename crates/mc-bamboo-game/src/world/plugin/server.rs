//! 主控上办插件交来的命令、隐身和名牌。
//! The master's side of plugin commands, hiding and name tags.
use super::*;
use crate::scoreboard::DeathAudience;
use crate::{
    command::{console, source},
    plugin::{
        Errand, Notice, ServerChange,
        hiding::{Hiding, ListFrames, send_veiled},
    },
};
use mc_bamboo_plugin::abi::{ANNOUNCE_DEATH, ANNOUNCE_JOIN, HIDE_ANNOUNCED};
use mc_bamboo_world::director::RegionId;

impl World {
    pub(super) fn apply_plugin_server(&mut self, change: ServerChange) {
        let desk = &mut self.master.global.plugin_desk;
        match change {
            ServerChange::Refresh(None) => desk.everyone = true,
            ServerChange::Refresh(Some(player)) => {
                desk.players.insert(player);
            }
            ServerChange::Run(errand) => desk.errands.push(errand),
            ServerChange::Announce(notice) => self.announce(notice),
            ServerChange::Hidden {
                plugin,
                player,
                what,
            } => self.change_hiding(plugin, player, |hiding, who| {
                hiding.set_hidden(plugin, who, what)
            }),
            ServerChange::SeesHidden {
                plugin,
                viewer,
                sees,
            } => self.change_hiding(plugin, viewer, |hiding, who| {
                hiding.set_sees(plugin, who, sees)
            }),
            ServerChange::NameTag {
                plugin,
                player,
                tag,
            } => {
                let global = &mut self.master.global;
                let name = global.roster_name(player).map(str::to_owned);
                if let (false, Some(name)) = (self.plugin_gone(plugin), name) {
                    let board = self.master.global.scoreboard_mut();
                    board.set_name_tag(plugin, &name, tag);
                }
            }
            ServerChange::TabOrder {
                plugin,
                player,
                order,
            } => {
                if !self.plugin_gone(plugin)
                    && let Some(frames) =
                        self.master
                            .global
                            .set_tab_order(plugin, player, Some(order))
                {
                    self.broadcast_list(frames);
                }
            }
        }
    }

    fn show_name_tags(&mut self) {
        if self.master.global.scoreboard().name_tags_stale() {
            let frames = self.master.global.scoreboard_mut().compose_name_tags();
            self.broadcast_all(&frames);
        }
    }

    fn plugin_gone(&self, plugin: usize) -> bool {
        let session = self.plugins.as_ref();
        session.is_none_or(|session| session.hooks.plugins()[plugin].disabled())
    }

    fn change_hiding(
        &mut self,
        plugin: usize,
        who: PlayerId,
        edit: impl FnOnce(&mut Hiding, uuid::Uuid) -> bool,
    ) {
        if self.plugin_gone(plugin) {
            return;
        }
        if let Some(who) = self.master.global.roster_uuid(who) {
            self.spread_hiding(|hiding| edit(hiding, who));
        }
    }

    /// 改了隐身就让每个岛和服务器列表都换上新的。
    /// Let every island and the server list take a change to who is hidden.
    fn spread_hiding(&mut self, edit: impl FnOnce(&mut Hiding) -> bool) {
        let Some(change) = self.master.global.change_hiding(edit) else {
            return;
        };
        if let Some(publish) = &self.unlisted_listener {
            publish(change.new.unlisted().copied().collect());
        }
        if let Some(session) = &self.master.global.plugin_session {
            session.roster.set_hidden(|who| change.new.what(who));
        }
        self.route_plugin_delivery(Arc::new(move |region| region.take_hiding(&change)));
    }

    /// 收回停用了的插件的隐身、名牌和列表次序。
    /// Take back the hiding, name tags and list orders of plugins that stopped.
    pub(super) fn purge_plugin_server(&mut self) {
        let global = &mut self.master.global;
        let desk = &mut global.plugin_desk;
        if !desk.provider_gone
            && let Some(session) = &self.plugins
            && session.hooks.provider_gone()
        {
            // 记在玩家身上的还是它答的。 / What players keep are still its answers.
            desk.provider_gone = true;
            desk.everyone = true;
        }
        let tagged = global.scoreboard().has_name_tags();
        if global.hiding.is_none() && !global.has_tab_orders() && !tagged {
            return;
        }
        let Some(session) = self.plugins.clone() else {
            return;
        };
        let gone = |plugin: usize| session.hooks.plugins()[plugin].disabled();
        if !(0..session.hooks.plugins().len()).any(gone) {
            return;
        }
        for frames in self.master.global.release_tab_orders(gone) {
            self.broadcast_list(frames);
        }
        if tagged {
            let board = self.master.global.scoreboard_mut();
            board.drop_name_tags(|_, plugin| gone(plugin));
        }
        self.spread_hiding(|hiding| hiding.release(gone));
    }

    /// 给全服发一份名单更新。 / Send a player list update to the whole server.
    pub(in crate::world) fn broadcast_list(&mut self, frames: ListFrames) {
        let ListFrames { all, veil } = frames;
        match veil {
            None => self.broadcast_all(&all),
            Some(veil) => {
                self.route_plugin_delivery(Arc::new(move |region| send_veiled(region, &all, &veil)))
            }
        }
    }

    /// 问过插件再发一条广播，隐了「广播」那一位的只告诉看得见他的人。
    /// Ask plugins, then send the message; one hidden from announcements reaches only those who
    /// see him.
    fn announce(&mut self, notice: Notice) {
        let Some(session) = self.plugins.clone() else {
            return;
        };
        let mut text = None;
        self.with_global_plugin(|ctx| text = notice.settle(&session, ctx));
        let Some(text) = text else {
            return;
        };
        // 控制台照样看得到隐身的人；队伍规则只让一部分人看的死亡消息，官方不写日志。
        // The console still sees hidden players. A death message that a team rule keeps to some
        // players is not logged, as in vanilla.
        let board = self.master.global.scoreboard();
        if notice.kind != ANNOUNCE_DEATH
            || board.death_audience(&notice.name) == DeathAudience::Everyone
        {
            crate::chat::log_told(&text);
        }
        let frames = crate::chat::system_frames(&text);
        self.route_plugin_delivery(Arc::new(move |region| {
            let board = &region.global.scoreboard;
            let audience =
                (notice.kind == ANNOUNCE_DEATH).then(|| board.death_audience(&notice.name));
            let hiding = region.global.hiding.as_ref();
            for (&id, player) in &region.players {
                let him = id == notice.player;
                let told = hiding
                    .is_none_or(|hiding| !hiding.hides(&notice.uuid, &player.uuid, HIDE_ANNOUNCED))
                    && audience.as_ref().is_none_or(|audience| {
                        crate::scoreboard::hears_death(board, audience, him, &player.name)
                    })
                    && !(him && notice.kind == ANNOUNCE_JOIN);
                if told
                    && crate::chat::accepts_system_messages(player.client.chat_visibility, false)
                {
                    region.links.send_frames(id, &frames);
                }
            }
        }));
    }

    /// 每刻开头一次：先重发命令树，再跑排着的命令。
    /// Once at the start of a tick: resend command trees, then run the queued commands.
    pub(super) fn serve_plugin_desk(&mut self) {
        let desk = &mut self.master.global.plugin_desk;
        if desk.everyone || !desk.players.is_empty() {
            let everyone = std::mem::take(&mut desk.everyone);
            let players = std::mem::take(&mut desk.players);
            self.route_plugin_delivery(Arc::new(move |region| {
                refresh_commands(region, (!everyone).then_some(&players))
            }));
        }
        self.show_name_tags();
        for errand in std::mem::take(&mut self.master.global.plugin_desk.errands) {
            // 和玩家的命令一样等全部岛停好，先来先跑。
            // Like a player's command it waits for every island to park, first come first served.
            self.run_or_hold(Box::new(move |world| world.run_plugin_errand(errand)));
        }
    }

    /// 关服：还排着的命令不跑了，等结果的都告诉它没做成。返回有没有这样的。
    /// Shutting down: queued commands no longer run, and whoever waits for a result hears that it
    /// failed. Returns whether there were any.
    pub(super) fn retire_plugin_errands(&mut self) -> bool {
        let errands = std::mem::take(&mut self.master.global.plugin_desk.errands);
        let Some(session) = self.plugins.clone() else {
            return false;
        };
        let waiting: Vec<_> = errands.into_iter().filter_map(|e| e.done).collect();
        let any = !waiting.is_empty();
        for done in waiting {
            self.with_global_plugin(|ctx| session.hooks.task(done, 0, false, ctx, None));
        }
        any
    }

    fn run_plugin_errand(&mut self, errand: Errand) {
        let Some(session) = self.plugins.clone() else {
            return;
        };
        if session.hooks.plugins()[errand.plugin].disabled() {
            return;
        }
        let (home, id) = match errand.player {
            Some(player) => (self.islands.island_of_player(player), player),
            None => (Some(HOME_REGION), console::SOURCE),
        };
        // 人已经走了就当没做成。 / Someone who left counts as a failed command.
        let result = home.map_or(0, |home| {
            source::with_permission(id, Some(errand.level), || {
                self.run_errand_on(home, id, &errand.line)
            })
        });
        if let Some(done) = errand.done {
            let result = i64::from(result) as u64;
            self.with_global_plugin(|ctx| session.hooks.task(done, result, false, ctx, None));
        }
    }

    fn run_errand_on(&mut self, home: RegionId, id: PlayerId, line: &str) -> i32 {
        let command = line.strip_prefix('/').unwrap_or(line);
        let borrow = crate::command::borrow::plan_borrow(&self.islands, home, id, command);
        self.begin_plugin_borrow(home);
        let result = self.on_master_world(home, borrow, |global, world| {
            console::with_mailbox(world, |world| {
                crate::command::run_errand(global, world, id, line)
            })
        });
        self.finish_plugin_borrow(home);
        result
    }
}

fn refresh_commands(region: &mut Region, only: Option<&std::collections::BTreeSet<PlayerId>>) {
    let players: Vec<_> = region
        .players
        .iter_mut()
        .filter(|(id, _)| only.is_none_or(|only| only.contains(id)))
        .map(|(&id, player)| {
            player.rights.forget();
            (id, player.permission_level)
        })
        .collect();
    for (id, level) in players {
        crate::command::send_session(region, id, level, id.0);
    }
}
