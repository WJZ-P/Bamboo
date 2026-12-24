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

pub(super) enum Show {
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
    fn send(&self, r: &mut Region, id: PlayerId) {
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
}

impl Call<'_, '_> {
    /// 这名玩家就在手边时给出岛上的 `Region`，包可以当场发。主控为命令临时拼岛时别的岛上的人也在
    /// 手边：读写他们要守 [`Ownership`]，给他们发包不用。消息和展示都走这里，先后才一致。
    ///
    /// The island's `Region` when this player is at hand, so packets can go out at once. While
    /// the master joins islands for a command, players of other islands are at hand too: reading
    /// or changing them respects [`Ownership`], sending to them need not. Messages and displays
    /// share this so that their order holds.
    pub(super) fn at_hand(&mut self, id: PlayerId) -> Option<&mut Region> {
        match &mut self.access {
            Access::Island(r) if r.players.contains_key(&id) => Some(r),
            _ => None,
        }
    }

    /// 人在手边就当场给他看，不在就排给主控送过去。不在线返回 `NOT_OWNED`。
    /// Show it at once to a player at hand, otherwise queue it for the master. `NOT_OWNED` when
    /// nobody online has that handle.
    pub(super) fn show(&mut self, player: Handle, show: Show) -> Result<(), Status> {
        let target = player_id(player).ok_or_else(|| absent(player))?;
        if let Some(r) = self.at_hand(target) {
            show.send(r, target);
        } else {
            self.online(player)?;
            self.effects.push(GlobalEffect::PluginDeliver {
                target,
                task: Arc::new(move |r| show.send(r, target)),
            });
        }
        Ok(())
    }
}
