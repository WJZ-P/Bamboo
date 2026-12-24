//! 界面递来的请求（[`crate::management::panel`]）在世界这一头怎么办。
//! The world's side of requests from the admin UI, see [`crate::management::panel`].

use mc_bamboo_data::world_data;
use mc_bamboo_world::director::HOME_REGION;

use super::World;
use crate::{
    island::{Borrow, BorrowClass, dim_of},
    management::{
        carried::Carried,
        panel::{Ask, Counts, Kind, SaveEnd, View, rule_values},
    },
    player_save,
};

impl World {
    /// 只看一眼：岛在不在手里都当场答，不让谁停。
    /// Only a look: answered at once wherever the islands are, stopping nobody.
    pub(super) fn answer_look(&self, ask: Ask) {
        match ask.0 {
            Kind::Look(reply) => {
                let mut view = View::of(&self.master.global);
                // 没人在线歇着的时候，时间也停着。 / Paused while empty, time stands still too.
                view.time_running &= !self.master.paused;
                view.islands = self
                    .islands
                    .parked()
                    .map(|island| Counts {
                        id: island.id,
                        dim: dim_of(island.id),
                        players: island.region.players.len(),
                        chunks: island.region.chunks.loaded_count().unwrap_or(0),
                        entities: island.region.entities.len(),
                    })
                    .collect();
                view.away = self.islands.away_ids();
                reply(view);
            }
            Kind::Rules(reply) => reply(rule_values(&self.master.global)),
            Kind::Carried(..) | Kind::Work(..) | Kind::Save(_) => {}
        }
    }

    /// 一个人身上的东西。他的岛还在外面跑就把请求还回来。不借岛：停放着的直接看就行。
    /// What someone carries, or the request back while their island is still running. Nothing is
    /// borrowed, since a parked island can simply be read.
    pub(super) fn answer_carried(&self, ask: Ask) -> Result<(), Ask> {
        let Kind::Carried(uuid, reply) = ask.0 else {
            return Err(ask);
        };
        let found = self.master.global.player_with_uuid(uuid);
        let home = found.and_then(|id| Some((id, self.islands.island_of_player(id)?)));
        let player = match home {
            Some((_, island)) if !self.islands.is_parked(island) => {
                return Err(Ask(Kind::Carried(uuid, reply)));
            }
            Some((id, island)) => self
                .islands
                .parked()
                .find(|parked| parked.id == island)
                .and_then(|parked| parked.region.players.get(&id))
                .map(|player| &**player),
            // 看末地片尾的人不在任何岛上，东西还在身上。
            // Someone watching the end credits is on no island and still has their things.
            None => found.and_then(|id| self.master.dim_transits.credits.player(id)),
        };
        let player = player.map(|player| Box::new(player_save::snapshot_without_recipes(player)));
        let world = world_data::current().unwrap_or_default();
        reply(Carried { world, player });
        Ok(())
    }

    /// 命令改了东西、改了名单时当场交给 `take`，赶在被踢的人离开之前。它在世界线程上调用，不能等磁盘。
    /// Hand `take` whatever commands change, the admin lists included, at once and before anyone it
    /// kicks has left. It is called on the world thread and must not wait for a disk.
    pub fn note_changes(&mut self, take: impl Fn(crate::admin::Note) + Send + 'static) {
        self.master.global.notes = Some(Box::new(take));
    }

    /// 要改的和存盘。全部岛这时一定停放着。
    /// Changes and saving. Every island is parked here.
    pub(super) fn answer_panel(&mut self, ask: Ask) {
        match ask.0 {
            Kind::Work(everywhere, work) => {
                // 只碰玩家和全局的借玩家就够；要看人脚下的地、要换地方的让全部岛坐着，谁也不先拼，
                // 都和同类命令一样。
                // Players suffice for what only touches them and global state. What looks at the
                // ground under someone or moves them gets every island seated with none joined up
                // front. Commands of either kind do the same.
                let borrow = if everywhere {
                    Borrow::Seats(BorrowClass::Other)
                } else {
                    Borrow::All
                };
                if self.plugins.is_some() {
                    self.begin_plugin_borrow(HOME_REGION);
                }
                self.on_master_world(HOME_REGION, borrow, work);
                if self.plugins.is_some() {
                    self.finish_plugin_borrow(HOME_REGION);
                }
                self.follow_player_limit();
            }
            Kind::Save(reply) => {
                // 界面上点一下存盘不值得让备份重来。
                // A click on "save" is not worth starting a backup over.
                if self
                    .master
                    .save
                    .as_ref()
                    .is_some_and(|save| save.backing_up())
                {
                    reply(SaveEnd::BackingUp);
                    return;
                }
                let done = Box::new(move |ok| {
                    reply(if ok { SaveEnd::Done } else { SaveEnd::Failed });
                });
                self.save_all_then(true, crate::command::console::SOURCE, Some(done));
            }
            Kind::Look(_) | Kind::Rules(_) | Kind::Carried(..) => {}
        }
    }

    /// 玩家上限改了就告诉每个岛：登录包里写着它。
    /// Tell every island when the player limit has changed: the login packet carries it.
    pub(super) fn follow_player_limit(&mut self) {
        let Some(live) = &self.master.global.live_settings else {
            return;
        };
        let limit = live.max_players();
        if self.master.hybrid.max_players != limit {
            self.master.hybrid.max_players = limit;
            for island in self.islands.parked_mut() {
                island.region.max_players = limit;
            }
        }
    }
}
