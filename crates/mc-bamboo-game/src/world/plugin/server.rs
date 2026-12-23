//! 主控上办插件交来的命令、隐身和名牌。
//! The master's side of plugin commands, hiding and name tags.
use super::*;
use crate::{
    command::{console, source},
    plugin::{Errand, ServerChange},
};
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
        }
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
        for errand in std::mem::take(&mut self.master.global.plugin_desk.errands) {
            // 和玩家的命令一样等全部岛停好，先来先跑。
            // Like a player's command it waits for every island to park, first come first served.
            self.run_or_hold(Box::new(move |world| world.run_plugin_errand(errand)));
        }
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
        let borrow = crate::command::borrow::plan_borrow(&self.islands, home, id, line);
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
