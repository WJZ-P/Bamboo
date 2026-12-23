//! 只给一名玩家看、听的东西：标题、动作栏、声音、粒子。人在当前岛就当场发；不在就交给主控送到他
//! 在的那座岛，按他那时站的地方发。
//!
//! What only one player sees or hears: titles, the action bar, sounds and particles. A player on
//! this island gets them at once; for anyone else the master takes them to that player's island,
//! where they go out at the place the player then stands.
use super::*;
use mc_bamboo_protocol::packet::play::{
    LevelParticles, Randomization, SetActionBarText, SetSubtitleText, SetTitleText, Sound,
};

#[derive(Clone)]
pub(crate) enum Show {
    Title {
        title: Component,
        subtitle: Component,
    },
    ActionBar(Component),
    Sound {
        id: i32,
        volume: f32,
        pitch: f32,
    },
    Particles {
        options: Vec<u8>,
        count: i32,
    },
}

impl Show {
    /// 发给 `r` 上的 `id`，他不在这座岛上就什么都不做。
    /// Send to `id` on `r`; nothing happens when the player is not on this island.
    pub(crate) fn send(&self, r: &mut Region, id: PlayerId) {
        let Some(player) = r.players.get(&id) else {
            return;
        };
        let pos = player.position();
        match self {
            Self::Title { title, subtitle } => {
                r.links.send(id, &SetSubtitleText { text: subtitle });
                r.links.send(id, &SetTitleText { text: title });
            }
            Self::ActionBar(text) => r.links.send(id, &SetActionBarText { text }),
            &Self::Sound {
                id: sound,
                volume,
                pitch,
            } => r.links.send(
                id,
                &Sound {
                    sound,
                    inline: None,
                    source: mc_bamboo_data::sounds::MASTER,
                    x: pos.x,
                    y: pos.y,
                    z: pos.z,
                    volume,
                    pitch,
                    seed: 0,
                },
            ),
            Self::Particles { options, count } => r.links.send(
                id,
                &LevelParticles {
                    options,
                    override_limiter: false,
                    always_show: false,
                    x: pos.x,
                    y: pos.y,
                    z: pos.z,
                    x_dist: 0.0,
                    y_dist: 0.0,
                    z_dist: 0.0,
                    max_speed: [0.0; 3],
                    count: *count,
                    randomization: Randomization::Default,
                },
            ),
        }
    }

    /// 主控在 `r` 上做这件事时：人在这里就发，在别的岛上就让那座岛发。
    /// Done by the master on `r`: sent here when the player is here, otherwise by the island
    /// that has the player.
    pub(crate) fn deliver(self, r: &mut Region, id: PlayerId) {
        if r.players.contains_key(&id) {
            self.send(r, id);
        } else {
            r.links
                .fan_out(|| Arc::new(move |r: &mut Region| self.send(r, id)));
        }
    }
}

impl Call<'_, '_> {
    /// 名单由主控维护，任何线程都读得到，只在进服、离服的那一刻可能晚一步。
    /// The master keeps the roster and any thread may read it; it only lags at the very moment
    /// somebody joins or leaves.
    fn is_online(&self, id: PlayerId) -> bool {
        let roster = match (&self.access, self.local) {
            (_, Some(local)) => Some(&local.session().roster),
            (Access::Global(snapshot), None) => snapshot.roster.as_ref(),
            _ => None,
        };
        roster.is_some_and(|roster| roster.read().unwrap().contains_key(&id))
    }

    /// 这名玩家就在手边时给出他所在的 `Region`，包可以当场发。主控为命令临时拼岛时别的岛上的人也在
    /// 手边：读写他们要守 [`Ownership`]，给他们发包不用。消息和展示都走这里，先后才一致。
    ///
    /// The `Region` holding this player when they are at hand, so packets can go out at once.
    /// While the master joins islands for a command, players of other islands are at hand too:
    /// reading or changing them respects [`Ownership`], sending to them need not. Messages and
    /// displays share this so that their order holds.
    pub(super) fn at_hand(&mut self, id: PlayerId) -> Option<&mut Region> {
        let region = match &mut self.access {
            Access::Island(r) => r,
            Access::World(world) => world.holder_mut(crate::command::select::Target::Player(id)),
            _ => return None,
        };
        region.players.contains_key(&id).then_some(region)
    }

    /// 人在手边就当场给他看，不在就排给主控送过去。不在线返回 `NOT_OWNED`。
    /// Show it at once to a player at hand, otherwise queue it for the master. `NOT_OWNED` when
    /// nobody online has that handle.
    pub(super) fn show(&mut self, player: Handle, show: Show) -> Result<(), Status> {
        let target = player_id(player).ok_or(Status::NOT_OWNED)?;
        if let Some(r) = self.at_hand(target) {
            show.send(r, target);
        } else if self.is_online(target) {
            self.effects.push(GlobalEffect::PluginShow { target, show });
        } else {
            return Err(Status::NOT_OWNED);
        }
        Ok(())
    }
}
