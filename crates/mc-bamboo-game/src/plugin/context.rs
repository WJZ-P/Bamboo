use super::*;

impl Context for Call<'_, '_> {
    fn request_teleport(
        &mut self,
        player: Handle,
        location: abi::Location,
        yaw: f32,
        pitch: f32,
        task: Scheduled,
    ) -> Status {
        let (r, id) = match self.owned_region(player) {
            Ok(owner) => owner,
            Err(s) => return s,
        };
        let Some(to) = usize::try_from(location.dimension)
            .ok()
            .and_then(DimId::from_index)
        else {
            return Status::INVALID;
        };
        let pos = mc_bamboo_core::Vec3::new(location.x, location.y, location.z);
        if !yaw.is_finite()
            || !pitch.is_finite()
            || !(-30_000_000.0..30_000_000.0).contains(&pos.x)
            || !(-30_000_000.0..30_000_000.0).contains(&pos.z)
            || !(-20_000_000.0..20_000_000.0).contains(&pos.y)
        {
            return Status::INVALID;
        }
        let p = &r.players[&id];
        if p.dead {
            return Status::REFUSED;
        }
        let landing = crate::dimension_change::DimensionTransition::absolute(
            pos,
            mc_bamboo_command::wrap_degrees(yaw),
            pitch.clamp(-90.0, 90.0),
        );
        crate::dimension_change::request_with_completion(
            r,
            id,
            to,
            crate::dimension_change::TransitTarget::Exact(landing),
            Some(task),
        );
        Status::OK
    }
    fn health(&mut self, player: Handle) -> Result<f32, Status> {
        let (r, id) = self.owned_region(player)?;
        Ok(r.players[&id].health.health)
    }
    fn set_health(&mut self, player: Handle, value: f32) -> Result<(), Status> {
        let (r, id) = self.owned_region(player)?;
        let p = &r.players[&id];
        if !value.is_finite() || value < 0.0 || value > crate::player_effects::max_health(p) {
            return Err(Status::INVALID);
        }
        if p.dead {
            return Err(Status::REFUSED);
        }
        r.players.get_mut(&id).unwrap().health.health = value;
        if value == 0.0 {
            crate::player_hurt::die_at_zero_health(r, id);
        }
        Ok(())
    }
    fn food(&mut self, player: Handle) -> Result<abi::Food, Status> {
        let (r, id) = self.owned_region(player)?;
        let f = r.players[&id].health.food;
        Ok(abi::Food {
            level: f.food_level,
            saturation: f.saturation,
        })
    }
    fn set_food(&mut self, player: Handle, value: abi::Food) -> Result<(), Status> {
        let (r, id) = self.owned_region(player)?;
        if !(0..=20).contains(&value.level)
            || !(0.0..=value.level as f32).contains(&value.saturation)
        {
            return Err(Status::INVALID);
        }
        let p = r.players.get_mut(&id).unwrap();
        if !super::player_events::set_food(
            r.hook_mask,
            &mut r.plugins,
            r.global.time.0,
            p,
            value.level,
            value.saturation,
        ) {
            return Err(Status::REFUSED);
        }
        Ok(())
    }
    fn experience(&mut self, player: Handle) -> Result<abi::Experience, Status> {
        let (r, id) = self.owned_region(player)?;
        let e = r.players[&id].experience;
        Ok(abi::Experience {
            level: e.level,
            total: e.total,
            progress: e.progress,
        })
    }
    fn set_experience(&mut self, player: Handle, value: abi::Experience) -> Result<(), Status> {
        let (r, id) = self.owned_region(player)?;
        if value.level < 0 || value.total < 0 || !(0.0..1.0).contains(&value.progress) {
            return Err(Status::INVALID);
        }
        let p = r.players.get_mut(&id).unwrap();
        let next = crate::experience::Experience {
            level: value.level,
            total: value.total,
            progress: value.progress,
        };
        if r.hook_mask & (1 << abi::EXPERIENCE_CHANGE) != 0
            && super::player_events::experience_change(&mut r.plugins, r.global.time.0, p, next)
        {
            return Err(Status::REFUSED);
        }
        p.experience = next;
        p.last_sent_exp = -1;
        Ok(())
    }
    fn set_game_mode(&mut self, player: Handle, mode: u8) -> Result<(), Status> {
        use mc_bamboo_protocol::packet::play::GameMode;
        let (r, id) = self.owned_region(player)?;
        let mode = match mode {
            0 => GameMode::Survival,
            1 => GameMode::Creative,
            2 => GameMode::Adventure,
            3 => GameMode::Spectator,
            _ => return Err(Status::INVALID),
        };
        if r.players[&id].game_mode == mode {
            return Ok(());
        }
        if !crate::command::set_mode(r, id, mode) {
            return Err(Status::REFUSED);
        }
        self.effects
            .push(GlobalEffect::GameMode { player: id, mode });
        Ok(())
    }
    fn effect(&mut self, player: Handle, effect: i32) -> Result<abi::MobEffect, Status> {
        let (r, id) = self.owned_region(player)?;
        mc_bamboo_data::registries::mob_effect::name_of(effect).ok_or(Status::INVALID)?;
        let e = r.players[&id]
            .effects
            .get(effect)
            .ok_or(Status::NOT_FOUND)?;
        Ok(abi::MobEffect {
            id: effect,
            duration: e.duration,
            amplifier: e.amplifier as u8,
            ambient: e.ambient.into(),
            particles: e.visible.into(),
            icon: e.show_icon.into(),
        })
    }
    fn add_effect(&mut self, player: Handle, value: abi::MobEffect) -> Result<(), Status> {
        let (r, id) = self.owned_region(player)?;
        mc_bamboo_data::registries::mob_effect::name_of(value.id).ok_or(Status::INVALID)?;
        if value.duration < -1
            || value.duration == 0
            || value.ambient > 1
            || value.particles > 1
            || value.icon > 1
        {
            return Err(Status::INVALID);
        }
        let mut e = mc_bamboo_blocks::entity::mob::effects::EffectInstance::with_flags(
            value.id,
            value.duration,
            i32::from(value.amplifier),
            value.ambient != 0,
            value.particles != 0,
        );
        e.show_icon = value.icon != 0;
        crate::player_effects::give(r, id, e);
        Ok(())
    }
    fn remove_effect(&mut self, player: Handle, effect: i32) -> Result<(), Status> {
        let (r, id) = self.owned_region(player)?;
        mc_bamboo_data::registries::mob_effect::name_of(effect).ok_or(Status::INVALID)?;
        crate::player_effects::clear(r, id, Some(effect))
            .then_some(())
            .ok_or(Status::NOT_FOUND)
    }
    fn kick(&mut self, player: Handle, reason: &str) -> Result<(), Status> {
        let target = player_id(player).ok_or(Status::INVALID)?;
        self.effects.push(GlobalEffect::PluginKick {
            target,
            reason: Component::text(reason),
        });
        Ok(())
    }
    fn title(&mut self, player: Handle, title: &str, subtitle: &str) -> Result<(), Status> {
        use mc_bamboo_protocol::packet::play::{SetSubtitleText, SetTitleText};
        let (r, id) = self.owned_region(player)?;
        r.links.send(
            id,
            &SetSubtitleText {
                text: &Component::text(subtitle),
            },
        );
        r.links.send(
            id,
            &SetTitleText {
                text: &Component::text(title),
            },
        );
        Ok(())
    }
    fn action_bar(&mut self, player: Handle, text: &str) -> Result<(), Status> {
        let (r, id) = self.owned_region(player)?;
        r.links.send(
            id,
            &mc_bamboo_protocol::packet::play::SetActionBarText {
                text: &Component::text(text),
            },
        );
        Ok(())
    }
    fn sound(&mut self, player: Handle, sound: i32, volume: f32, pitch: f32) -> Result<(), Status> {
        let (r, id) = self.owned_region(player)?;
        if !(0..mc_bamboo_data::sounds::SOUND_EVENTS.len() as i32).contains(&sound)
            || !volume.is_finite()
            || volume < 0.0
            || !pitch.is_finite()
            || pitch < 0.0
        {
            return Err(Status::INVALID);
        }
        let pos = r.players[&id].position();
        r.links.send(
            id,
            &mc_bamboo_protocol::packet::play::Sound {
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
        );
        Ok(())
    }
    fn particles(&mut self, player: Handle, options: &str, count: i32) -> Result<(), Status> {
        use mc_bamboo_protocol::packet::play::{LevelParticles, Randomization};
        let (r, id) = self.owned_region(player)?;
        let mut reader = mc_bamboo_command::StringReader::new(options);
        let parsed = mc_bamboo_command::argument::particle::parse_particle(&mut reader)
            .map_err(|_| Status::INVALID)?;
        let particle = parsed.as_particle().ok_or(Status::INVALID)?;
        if count < 0 || reader.can_read() {
            return Err(Status::INVALID);
        }
        let pos = r.players[&id].position();
        r.links.send(
            id,
            &LevelParticles {
                options: &particle.bytes,
                override_limiter: false,
                always_show: false,
                x: pos.x,
                y: pos.y,
                z: pos.z,
                x_dist: 0.0,
                y_dist: 0.0,
                z_dist: 0.0,
                max_speed: [0.0; 3],
                count,
                randomization: Randomization::Default,
            },
        );
        Ok(())
    }
    fn inventory_slot(&mut self, player: Handle, slot: i32) -> Result<abi::Item, Status> {
        let (region, id) = self.owned_region(player)?;
        let item = region.players[&id]
            .inventory
            .slots
            .get(inventory_index(slot)?)
            .ok_or(Status::INVALID)?;
        if item.is_empty() {
            return Ok(abi::Item::default());
        }
        Ok(abi::Item {
            id: item.item,
            count: item.count,
        })
    }

    fn set_inventory_slot(
        &mut self,
        player: Handle,
        slot: i32,
        value: abi::Item,
    ) -> Result<(), Status> {
        use mc_bamboo_protocol::item::ItemStack;
        let (region, id) = self.owned_region(player)?;
        let slot = inventory_index(slot)?;
        let p = region.players.get_mut(&id).ok_or(Status::NOT_OWNED)?;
        let current = p.inventory.slots.get_mut(slot).ok_or(Status::INVALID)?;
        if value.count < 0
            || !(0..mc_bamboo_data::items::ITEMS.len() as i32).contains(&value.id)
            || (value.id == mc_bamboo_data::items::AIR) != (value.count == 0)
        {
            return Err(Status::INVALID);
        }
        if current.item == value.id {
            if value.count > current.max_stack_size() {
                return Err(Status::INVALID);
            }
            if current.count == value.count {
                return Ok(());
            }
            current.count = value.count;
        } else {
            let new = ItemStack::new(value.id, value.count);
            if value.count > new.max_stack_size() {
                return Err(Status::INVALID);
            }
            *current = new;
        }
        crate::inventory::send_slot(p, &mut region.links, slot);
        Ok(())
    }

    fn player(&self, id: Handle) -> Result<(abi::PlayerInfo, &str), Status> {
        match &self.access {
            Access::Subject(p) => {
                (handle(p.id) == id).then(|| (player_info(p, p.dim), p.name.as_str()))
            }
            Access::Entity(_) => return Err(Status::UNAVAILABLE),
            Access::Global => None,
            Access::Island(r) => player_id(id)
                .filter(|id| {
                    r.plugins
                        .as_ref()
                        .and_then(|p| p.owner.as_ref())
                        .is_none_or(|o| o.players.contains(id))
                })
                .and_then(|id| r.players.get(&id))
                .map(|p| (player_info(p, p.dim), p.name.as_str())),
            Access::Placing(world, dim, names) => player_id(id).and_then(|id| {
                let p = world.level().player_view(id.0)?;
                let (high, low) = uuid::Uuid::from_bytes(p.uuid?).as_u64_pair();
                let info = abi::PlayerInfo {
                    uuid: abi::Uuid { high, low },
                    dimension: dim.index() as u64,
                    x: p.position.x,
                    y: p.position.y,
                    z: p.position.z,
                    game_mode: p.game_mode as u8,
                };
                Some((info, names.get(&id)?.as_str()))
            }),
        }
        .ok_or(Status::NOT_OWNED)
    }
    fn message(&mut self, id: Handle, text: &str, json: bool) -> Status {
        let content = if json {
            let Ok(value) = serde_json::from_str(text) else {
                return Status::INVALID;
            };
            let Some(c) = mc_bamboo_protocol::components::text::checked_component(
                &mc_bamboo_nbt::json::json_to_tag(&value),
            ) else {
                return Status::INVALID;
            };
            c
        } else {
            Component::text(text)
        };
        let target = if id == 0 {
            None
        } else if let Some(p) = player_id(id) {
            Some(p)
        } else {
            return Status::INVALID;
        };
        if let (Access::Island(r), Some(p)) = (&mut self.access, target)
            && r.players.contains_key(&p)
        {
            chat::send_system_message(r, p, &content, false);
        } else {
            self.effects
                .push(GlobalEffect::PluginMessage { target, content });
        }
        Status::OK
    }
    fn read_block(&self, dim: Handle, pos: abi::BlockPos) -> Result<Handle, Status> {
        let pos = checked_pos(pos)?;
        match &self.access {
            Access::Island(r)
                if r.dim.index() as u64 == dim
                    && r.plugins
                        .as_ref()
                        .and_then(|p| p.owner.as_ref())
                        .is_none_or(|o| o.owns(pos))
                    && r.chunks.is_loaded(pos.chunk()) =>
            {
                r.chunks.block(pos).map(u64::from)
            }
            Access::Placing(w, d, _)
                if d.index() as u64 == dim
                    && w.level().chunk_is_loaded(pos.chunk())
                    && w.is_inside_build_height(pos.y) =>
            {
                Some(u64::from(w.block_state(pos).0))
            }
            Access::Entity(_) | Access::Subject(..) => return Err(Status::UNAVAILABLE),
            _ => None,
        }
        .ok_or(Status::NOT_OWNED)
    }
    fn write_block(&mut self, dim: Handle, pos: abi::BlockPos, state: Handle) -> Status {
        let Ok(pos) = checked_pos(pos) else {
            return Status::NOT_OWNED;
        };
        let Ok(id) = u32::try_from(state) else {
            return Status::INVALID;
        };
        if mc_bamboo_data::block_id_of_state(id).is_none() {
            return Status::INVALID;
        }
        match &mut self.access {
            Access::Island(r)
                if r.dim.index() as u64 == dim
                    && r.plugins
                        .as_ref()
                        .and_then(|p| p.owner.as_ref())
                        .is_none_or(|o| o.owns(pos))
                    && r.chunks.is_loaded(pos.chunk())
                    && r.chunks.height().contains(pos.y) =>
            {
                let (mut level, ticks) = r.block_level();
                let mut w = BlockWorld::new(&mut level, ticks);
                w.set_block(pos, BlockState(id), UPDATE_ALL);
                let effects = w.into_effects();
                crate::interaction::send_effects(r, None, &effects);
            }
            Access::Placing(w, d, _)
                if d.index() as u64 == dim
                    && w.level().chunk_is_loaded(pos.chunk())
                    && w.is_inside_build_height(pos.y) =>
            {
                w.set_block(pos, BlockState(id), UPDATE_ALL);
            }
            Access::Entity(_) | Access::Subject(..) => return Status::UNAVAILABLE,
            _ => return Status::NOT_OWNED,
        }
        Status::OK
    }
    fn find_block(&self, name: &str) -> Result<Handle, Status> {
        mc_bamboo_data::block_by_name(name)
            .map(|b| u64::from(b.default_state))
            .ok_or(Status::NOT_FOUND)
    }
    fn block_name(&self, state: Handle) -> Result<&str, Status> {
        let id = u32::try_from(state)
            .ok()
            .and_then(mc_bamboo_data::block_id_of_state)
            .ok_or(Status::NOT_FOUND)?;
        Ok(mc_bamboo_data::blocks::BLOCKS[id].name)
    }
    fn tick(&self) -> i64 {
        self.now
    }
    fn schedule(&mut self, task: Scheduled) -> Status {
        self.effects.push(GlobalEffect::PluginTask {
            at: self.now.saturating_add(i64::from(task.delay)),
            task,
        });
        Status::OK
    }
}
