//! 契约一、二里玩家那几组函数。名单在 [`roster`]，飞行和侧栏在 [`extras`]，存一份、还一份在
//! [`save`]。
//!
//! The player functions of contract sections 1 and 2. The roster is in [`roster`], flight and
//! sidebars in [`extras`], capturing and restoring in [`save`].
use super::*;
use mc_bamboo_plugin::{PlayersContext, Receipt, ResourcePack, Target};
use mc_bamboo_protocol::packet::{
    configuration,
    play::{
        ClearTitles, SetActionBarText, SetExperience, SetHeldSlot, SetSubtitleText, SetTitleText,
        SetTitlesAnimation,
    },
};

mod extras;
mod roster;
pub(super) mod save;
pub(crate) use extras::{PlayerExtras, sweep};
pub(super) use roster::Online;
pub(crate) use roster::{Profile, Roster};

/// 玩家此刻的样子。 / What a player is doing right now.
pub(super) fn view(p: &Player, latency_ms: i32) -> abi::PlayerView {
    let motion = p.motion.known_movement;
    let using = p.use_item.is_some() || p.weapon_use.is_some();
    let flags = [
        (p.sync.shift_key_down, abi::VIEW_SNEAKING),
        (p.sync.is_sprinting(), abi::VIEW_SPRINTING),
        (p.sync.is_fall_flying(), abi::VIEW_GLIDING),
        (p.sync.flying, abi::VIEW_FLYING),
        (p.motion.swimming, abi::VIEW_SWIMMING),
        (p.on_ground, abi::VIEW_ON_GROUND),
        (using, abi::VIEW_USING_ITEM),
        (p.sleep.is_some(), abi::VIEW_SLEEPING),
    ];
    abi::PlayerView {
        yaw: p.yaw,
        pitch: p.pitch,
        selected_slot: i32::from(p.inventory.selected),
        flags: flags
            .into_iter()
            .filter(|&(on, _)| on)
            .fold(0, |all, (_, flag)| all | flag),
        velocity: abi::Velocity {
            x: motion.x,
            y: motion.y,
            z: motion.z,
        },
        latency_ms,
        eye_height: p.eye_height() as f32,
    }
}

/// 和 `request_teleport` 同样的范围。 / The same bounds as `request_teleport`.
fn within_world(at: &abi::Location) -> Result<DimId, Status> {
    let dim = dimension(at.dimension)
        .map_err(|_| fail!(INVALID, "there is no dimension {}", at.dimension))?;
    let flat = -30_000_000.0..30_000_000.0;
    let inside = flat.contains(&at.x)
        && flat.contains(&at.z)
        && (-20_000_000.0..20_000_000.0).contains(&at.y);
    inside
        .then_some(dim)
        .ok_or_else(|| fail!(INVALID, "the location is outside the world"))
}

impl Call<'_, '_> {
    /// 当场就办完了的事，下一刻在主控上收回执。
    /// Something already done, whose receipt comes from the master next tick.
    pub(super) fn settle(&mut self, receipt: Receipt) -> Result<(), Status> {
        let status = self.schedule(receipt.schedule(Target::Global, 1));
        (status == Status::OK).then_some(()).ok_or(status)
    }

    pub(super) fn roster(&self) -> Option<&Roster> {
        match (&self.local, &self.access) {
            (Some(local), _) => Some(&local.session().roster),
            (None, Access::Global(snapshot)) => snapshot.session.as_ref().map(|s| &*s.roster),
            (None, Access::World(world)) => Some(&world.plugins.as_ref()?.session.roster),
            (None, Access::Island(r)) => Some(&r.plugins.as_ref()?.session.roster),
            _ => None,
        }
    }

    /// 此刻在线，不管在哪座岛。 / Online right now, on any island.
    pub(super) fn present(&self, player: Handle) -> Result<PlayerId, Status> {
        let roster = self.roster().ok_or(Status::UNAVAILABLE)?;
        player_id(player)
            .filter(|&id| roster.is_online(id))
            .ok_or_else(|| fail!(GONE, "player {player} is not online"))
    }

    /// 在他所在的岛上做一件只涉及他的事：在手里当场做，不在就交给主控转过去。
    /// Do something that only concerns one player on their island: at once when they are at hand,
    /// otherwise through the master.
    fn on_player_island(
        &mut self,
        player: Handle,
        work: impl Fn(&mut Region, PlayerId) + Send + Sync + 'static,
    ) -> Result<(), Status> {
        let id = self.present(player)?;
        // 和消息、标题同一个「在不在手里」，先后才一致。
        // The same notion of "at hand" as messages and titles, so their order holds.
        if let Some(r) = self.at_hand(id) {
            work(r, id);
            return Ok(());
        }
        self.effects.push(GlobalEffect::PluginDeliver {
            target: id,
            task: Arc::new(move |r| {
                if r.players.contains_key(&id) {
                    work(r, id);
                }
            }),
        });
        Ok(())
    }
}

impl PlayersContext for Call<'_, '_> {
    fn player_view(&mut self, player: Handle) -> Result<abi::PlayerView, Status> {
        let id = player_id(player).ok_or(Status::NOT_OWNED)?;
        let latency = self.roster().map_or(0, |roster| roster.latency(id));
        match &self.access {
            Access::Subject(p, _) if p.id == id => return Ok(view(p, latency)),
            Access::Placing(.., Some((actor, view))) if *actor == id => return Ok(*view),
            _ => {}
        }
        let (r, id) = self.owned_region(player)?;
        Ok(view(&r.players[&id], latency))
    }

    fn set_held_slot(&mut self, player: Handle, slot: i32) -> Result<(), Status> {
        let (r, id) = self.owned_region(player)?;
        let selected = |r: &Region| i32::from(r.players[&id].inventory.selected);
        if selected(r) == slot {
            return Ok(());
        }
        crate::inventory::on_set_carried_item(r, id, slot as i16);
        if selected(r) != slot {
            return Err(fail!(REFUSED, "a HeldSlotChange listener refused"));
        }
        r.links.send(id, &SetHeldSlot { slot });
        Ok(())
    }

    fn set_flight(
        &mut self,
        plugin: usize,
        player: Handle,
        allowed: bool,
        flying: bool,
        speed: Option<f32>,
    ) -> Result<(), Status> {
        if speed.is_some_and(|speed| !(0.0..=1.0).contains(&speed)) {
            return Err(fail!(INVALID, "the speed is not between 0 and 1"));
        }
        let (r, id) = self.owned_region(player)?;
        extras::set_flight(r, id, plugin, allowed, flying, speed);
        Ok(())
    }

    fn respawn(&mut self, player: Handle, at: Option<abi::Location>) -> Result<(), Status> {
        let at = at
            .map(|at| Ok::<_, Status>((within_world(&at)?, at)))
            .transpose()?;
        let (r, id) = self.owned_region(player)?;
        let dead = &r.players[&id];
        if !dead.dead {
            return Err(fail!(REFUSED, "the player is not dead"));
        }
        match at {
            None => crate::player_respawn::respawn(r, id),
            Some((dim, at)) => {
                let spot = crate::dimension_change::DimensionTransition::absolute(
                    mc_bamboo_core::Vec3::new(at.x, at.y, at.z),
                    dead.yaw,
                    0.0,
                );
                crate::player_respawn::respawn_at(r, id, dim, spot);
            }
        }
        // 极限模式：和自己点「重生」一样转成旁观。 / Hardcore turns them into a spectator, as clicking does.
        if r.global.hardcore {
            let _ = self.set_game_mode(player, 3);
        }
        Ok(())
    }

    fn effects(&mut self, target: abi::DataTarget) -> Result<Vec<abi::MobEffect>, Status> {
        use crate::command::select::Target;
        let entries = if target.kind == abi::DATA_PLAYER {
            let (r, id) = self.owned_region(target.owner)?;
            r.players[&id].effects.entries()
        } else {
            match self.living(target)? {
                (r, Target::World(id)) => combat::public_mob(r, id)?.status_effects.entries(),
                (_, Target::Player(_)) => return Err(Status::INVALID),
            }
        };
        Ok(entries.iter().map(entity_events::mob_effect).collect())
    }

    fn capture_player(
        &mut self,
        mut player: Handle,
        parts: u32,
    ) -> Result<mc_bamboo_nbt::Tag, Status> {
        if let Some(session) = self.saved_or_player(&mut player)? {
            return session.files.read(player, |data| {
                if player_files::dead(data) {
                    return Err(fail!(REFUSED, "the player is dead"));
                }
                save::parts_of(data, parts)
            });
        }
        let (r, id) = self.owned_region(player)?;
        save::capture(r, id, parts)
    }

    fn restore_player(
        &mut self,
        mut player: Handle,
        data: &mc_bamboo_nbt::Tag,
        parts: u32,
        receipt: Receipt,
    ) -> Result<(), Status> {
        if let Some(session) = self.saved_or_player(&mut player)? {
            let save = save::Save::read(data, parts)?;
            if let Some((at, ..)) = save.landing() {
                within_world(&at)?;
            }
            session.files.edit(player, |file| {
                if player_files::dead(file) {
                    return Err(fail!(REFUSED, "the player is dead"));
                }
                save.apply_to_file(file)
            })?;
            return self.settle(receipt);
        }
        let (r, id) = self.owned_region(player)?;
        let who = &r.players[&id];
        if who.dead || who.health.is_dead_or_dying() {
            return Err(fail!(REFUSED, "the player is dead"));
        }
        let uuid = player_info(who, r.dim).uuid;
        let save = save::Save::read(data, parts)?;
        let landing = save.landing();
        if let Some((at, ..)) = &landing {
            within_world(at)?;
        }
        // 只有模式会被监听器拦下，所以排最前：拦下了就什么都没写。
        // Only the game mode can be vetoed, so it goes first: a veto leaves nothing written.
        if let Some(mode) = save.game_mode() {
            self.set_game_mode(player, mode)?;
        }
        let (r, id) = self.owned_region(player)?;
        save.apply(r, id)?;
        let done = receipt.schedule(Target::Arrival(uuid, player), 1);
        let status = match landing {
            Some((at, yaw, pitch)) => self.request_teleport(player, at, yaw, pitch, done),
            None => self.schedule(done),
        };
        (status == Status::OK).then_some(()).ok_or(status)
    }

    fn open_player(&mut self, uuid: abi::Uuid, receipt: Receipt) -> Result<(), Status> {
        self.open_file(uuid, receipt)
    }

    fn close_player(&mut self, plugin: usize, data: Handle, keep: bool) -> Result<(), Status> {
        self.close_file(plugin, data, keep)
    }

    fn player_spawn(&mut self, player: Handle) -> Result<abi::SpawnPoint, Status> {
        let (r, id) = self.owned_region(player)?;
        let spawn = r.players[&id]
            .respawn
            .ok_or_else(|| fail!(NOT_FOUND, "the player has no spawn point of their own"))?;
        Ok(abi::SpawnPoint {
            at: abi::Location {
                dimension: spawn.dim.index() as u64,
                x: f64::from(spawn.pos.x),
                y: f64::from(spawn.pos.y),
                z: f64::from(spawn.pos.z),
            },
            yaw: spawn.yaw,
            pitch: spawn.pitch,
        })
    }

    fn set_player_spawn(
        &mut self,
        player: Handle,
        at: Option<abi::SpawnPoint>,
        forced: bool,
    ) -> Result<(), Status> {
        let spawn = at
            .map(|spawn| {
                let dim = within_world(&spawn.at)?;
                let [x, y, z] = [spawn.at.x, spawn.at.y, spawn.at.z].map(|v| v.floor() as i32);
                let pos = BlockPos::new(x, y, z);
                Ok::<_, Status>(crate::world_state::RespawnData::of(
                    dim,
                    pos,
                    spawn.yaw,
                    spawn.pitch,
                ))
            })
            .transpose()?;
        let (r, id) = self.owned_region(player)?;
        let player = r.players.get_mut(&id).ok_or(Status::NOT_OWNED)?;
        if let Some(spawn) = spawn
            && r.extended_hooks.contains(abi::PLAYER_SET_SPAWN)
            && player_events::refuses_spawn(
                &mut r.plugins,
                r.global.time.0,
                player,
                spawn,
                abi::SET_SPAWN_COMMAND,
                forced,
            )
        {
            return Err(fail!(REFUSED, "a PlayerSetSpawn listener refused"));
        }
        player.respawn = spawn;
        player.respawn_forced = forced && spawn.is_some();
        Ok(())
    }

    fn title_json(
        &mut self,
        player: Handle,
        title: Option<Component>,
        subtitle: Option<Component>,
        [fade_in, stay, fade_out]: [i32; 3],
    ) -> Result<(), Status> {
        self.on_player_island(player, move |r, id| {
            // 客户端不理负数，-1 就是不改。 / The client ignores negatives, so -1 keeps a value.
            if [fade_in, stay, fade_out] != [-1; 3] {
                let times = SetTitlesAnimation {
                    fade_in,
                    stay,
                    fade_out,
                };
                r.links.send(id, &times);
            }
            if title.is_some() || subtitle.is_some() {
                // 标题那一包才让它显示出来，副标题要在前面。
                // The title packet is what shows it, so the subtitle goes first.
                let empty = Component::text("");
                let text = subtitle.as_ref().unwrap_or(&empty);
                r.links.send(id, &SetSubtitleText { text });
                let text = title.as_ref().unwrap_or(&empty);
                r.links.send(id, &SetTitleText { text });
            }
        })
    }

    fn clear_title(&mut self, player: Handle, reset_times: bool) -> Result<(), Status> {
        self.on_player_island(player, move |r, id| {
            r.links.send(id, &ClearTitles { reset_times });
        })
    }

    fn action_bar_json(&mut self, player: Handle, text: Component) -> Result<(), Status> {
        self.on_player_island(player, move |r, id| {
            r.links.send(id, &SetActionBarText { text: &text });
        })
    }

    fn kick_json(&mut self, player: Handle, reason: Component) -> Result<(), Status> {
        let target = self.present(player)?;
        // 和 `kick` 走同一条路，回调跑完才断开。 / The same path as `kick`: they go once the callback ends.
        self.effects
            .push(GlobalEffect::PluginKick { target, reason });
        Ok(())
    }

    fn set_sidebar(
        &mut self,
        plugin: usize,
        player: Handle,
        title: Option<Component>,
        lines: Vec<Component>,
    ) -> Result<(), Status> {
        let content = title.map(|title| (title, lines));
        self.on_player_island(player, move |r, id| {
            extras::set_sidebar(r, id, plugin, content.clone());
        })
    }

    fn show_experience(
        &mut self,
        player: Handle,
        level: Option<i32>,
        progress: Option<f32>,
    ) -> Result<(), Status> {
        self.on_player_island(player, move |r, id| {
            let real = r.players[&id].experience;
            let packet = SetExperience {
                experience_progress: progress.unwrap_or(real.progress),
                experience_level: level.unwrap_or(real.level),
                total_experience: real.total,
            };
            r.links.send(id, &packet);
        })
    }

    fn send_resource_pack(
        &mut self,
        player: Handle,
        pack: ResourcePack<'_>,
        prompt: Option<Component>,
    ) -> Result<(), Status> {
        let id = uuid::Uuid::from_u64_pair(pack.id.high, pack.id.low);
        let (url, hash) = (pack.url.to_owned(), pack.sha1.to_owned());
        let required = pack.required;
        self.on_player_island(player, move |r, target| {
            let push = configuration::ResourcePackPush {
                id,
                url: &url,
                hash: &hash,
                required,
                prompt: prompt.as_ref(),
            };
            let push = mc_bamboo_protocol::packet::play::ResourcePackPush(push);
            r.links.send(target, &push);
        })
    }

    fn remove_resource_pack(
        &mut self,
        player: Handle,
        id: Option<abi::Uuid>,
    ) -> Result<(), Status> {
        let id = id.map(|id| uuid::Uuid::from_u64_pair(id.high, id.low));
        self.on_player_island(player, move |r, target| {
            let pop = mc_bamboo_protocol::packet::play::ResourcePackPop { id };
            r.links.send(target, &pop);
        })
    }
}
