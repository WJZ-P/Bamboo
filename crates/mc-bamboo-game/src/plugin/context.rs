use super::*;
use mc_bamboo_blocks::entity::mob::plugin_control::Motion;

pub(crate) fn text_component(text: &str, json: bool) -> Result<Component, Status> {
    if !json {
        return Ok(Component::text(text));
    }
    let value =
        serde_json::from_str(text).map_err(|e| fail!(INVALID, "bad text component JSON: {e}"))?;
    mc_bamboo_protocol::components::text::command_component(&mc_bamboo_nbt::json::json_to_tag(
        &value,
    ))
    .map(mc_bamboo_protocol::components::text::component_from_checked_tag)
    .map_err(|e| fail!(INVALID, "not a text component: {e}"))
}

impl Context for Call<'_, '_> {
    fn goal_due(&mut self, owner: usize, entity: Handle, timer: u64) -> Option<bool> {
        let (r, id) = self.entity_owner(entity).ok()?;
        let (_, m) = combat::mob_row(r, id).ok()?;
        let c = m.plugin_control.as_deref()?;
        c.goals
            .iter()
            .find(|g| g.owner == owner && g.timer == timer)?;
        Some(!m.no_ai && c.winner().is_some_and(|g| g.timer == timer))
    }
    fn can_navigate_to(
        &mut self,
        owner: usize,
        entity: abi::Handle,
        point: abi::Location,
        reach: i32,
    ) -> Result<bool, Status> {
        Ok(self
            .plan_route(owner, entity, point, 1., reach, 200)?
            .is_some())
    }
    fn navigate_to(
        &mut self,
        owner: usize,
        entity: abi::Handle,
        point: abi::Location,
        speed: f64,
        reach: i32,
        timeout: u32,
    ) -> Result<u32, Status> {
        let j = self
            .plan_route(owner, entity, point, speed, reach, timeout)?
            .ok_or(Status::NOT_FOUND)?;
        let count = navigation::info(&j).nodes;
        self.edit_control(entity, |c| {
            c.journey = Some(j);
            Ok(count)
        })
    }
    fn navigation(
        &mut self,
        owner: usize,
        entity: abi::Handle,
    ) -> Result<abi::NavigationInfo, Status> {
        let j = self
            .control(entity)?
            .and_then(|c| c.journey.as_ref())
            .filter(|j| j.owner == owner);
        Ok(j.map(navigation::info).unwrap_or_default())
    }
    fn navigation_node(
        &mut self,
        owner: usize,
        entity: abi::Handle,
        index: u32,
    ) -> Result<abi::BlockPos, Status> {
        let n = self
            .control(entity)?
            .and_then(|c| c.journey.as_ref())
            .filter(|j| j.owner == owner)
            .and_then(|j| j.route.path.as_ref())
            .and_then(|p| p.nodes.get(index as usize))
            .ok_or(Status::NOT_FOUND)?;
        Ok(abi::BlockPos {
            x: n.x,
            y: n.y,
            z: n.z,
        })
    }
    fn stop_navigation(&mut self, owner: usize, entity: abi::Handle) -> Result<(), Status> {
        self.route_change(owner, entity, |j| {
            j.state = Motion::Stopped;
            Ok(())
        })
    }
    fn pause_navigation(&mut self, owner: usize, entity: abi::Handle) -> Result<(), Status> {
        self.route_change(owner, entity, |j| {
            j.state = Motion::Paused;
            Ok(())
        })
    }
    fn resume_navigation(&mut self, owner: usize, entity: abi::Handle) -> Result<(), Status> {
        self.route_change(owner, entity, |j| {
            j.state = Motion::Moving;
            Ok(())
        })
    }
    fn set_navigation_speed(
        &mut self,
        owner: usize,
        entity: abi::Handle,
        speed: f64,
    ) -> Result<(), Status> {
        navigation::speed(speed)?;
        self.route_change(owner, entity, |j| {
            j.route.speed_modifier = speed;
            Ok(())
        })
    }
    fn set_home(
        &mut self,
        owner: usize,
        entity: abi::Handle,
        point: abi::Location,
    ) -> Result<(), Status> {
        let pos = self.point_for(entity, point)?;
        self.edit_control(entity, |c| {
            c.homes.retain(|h| h.0 != owner);
            c.homes.push((owner, point.dimension, pos));
            Ok(())
        })
    }
    fn home(&mut self, owner: usize, entity: abi::Handle) -> Result<abi::Location, Status> {
        let (_, dimension, v) = self
            .control(entity)?
            .and_then(|c| c.homes.iter().find(|h| h.0 == owner))
            .copied()
            .ok_or(Status::NOT_FOUND)?;
        Ok(abi::Location {
            dimension,
            x: v.x,
            y: v.y,
            z: v.z,
        })
    }
    fn clear_home(&mut self, owner: usize, entity: abi::Handle) -> Result<(), Status> {
        self.edit_control(entity, |c| {
            let n = c.homes.len();
            c.homes.retain(|h| h.0 != owner);
            (c.homes.len() < n).then_some(()).ok_or(Status::NOT_FOUND)
        })
    }
    fn return_home(
        &mut self,
        owner: usize,
        entity: abi::Handle,
        speed: f64,
        reach: i32,
        timeout: u32,
    ) -> Result<u32, Status> {
        let point = self.home(owner, entity)?;
        self.navigate_to(owner, entity, point, speed, reach, timeout)
    }
    fn look_at(
        &mut self,
        owner: usize,
        entity: abi::Handle,
        point: abi::Location,
    ) -> Result<(), Status> {
        let v = self.point_for(entity, point)?;
        self.mutate_entity(entity, |e| {
            let m = combat::live_mob(e)?;
            navigation::authorize(m, owner)?;
            m.look.set_look_at_default(v.x, v.y, v.z);
            Ok(())
        })
    }
    fn mob_jump(&mut self, owner: usize, entity: abi::Handle) -> Result<(), Status> {
        self.mutate_entity(entity, |e| {
            let m = combat::live_mob(e)?;
            navigation::authorize(m, owner)?;
            m.jump.jump = true;
            Ok(())
        })
    }
    fn add_goal(
        &mut self,
        owner: usize,
        entity: abi::Handle,
        priority: u8,
        interval: u32,
        task: abi::Task,
    ) -> Result<(), Status> {
        self.attach_goal(owner, entity, priority, interval, task)
    }
    fn goal(
        &mut self,
        owner: usize,
        entity: abi::Handle,
        user: u64,
    ) -> Result<abi::GoalInfo, Status> {
        let c = self.control(entity)?.ok_or(Status::NOT_FOUND)?;
        let g = c
            .goals
            .iter()
            .find(|g| g.owner == owner && g.user == user)
            .ok_or(Status::NOT_FOUND)?;
        Ok(abi::GoalInfo {
            user,
            interval: g.interval,
            priority: g.priority,
            enabled: g.enabled.into(),
            running: c.winner().is_some_and(|w| w.timer == g.timer).into(),
        })
    }
    fn set_goal_enabled(
        &mut self,
        owner: usize,
        entity: abi::Handle,
        user: u64,
        enabled: bool,
    ) -> Result<(), Status> {
        self.edit_control(entity, |c| {
            navigation::goal_mut(c, owner, user)?.enabled = enabled;
            Ok(())
        })
    }
    fn set_goal_priority(
        &mut self,
        owner: usize,
        entity: abi::Handle,
        user: u64,
        priority: u8,
    ) -> Result<(), Status> {
        self.edit_control(entity, |c| {
            navigation::goal_mut(c, owner, user)?.priority = priority;
            Ok(())
        })
    }
    fn remove_goal(&mut self, owner: usize, entity: abi::Handle, user: u64) -> Result<(), Status> {
        self.edit_control(entity, |c| {
            let n = c.goals.len();
            c.goals.retain(|g| g.owner != owner || g.user != user);
            (c.goals.len() < n).then_some(()).ok_or(Status::NOT_FOUND)
        })
    }
    fn goal_count(&mut self, owner: usize, entity: abi::Handle) -> Result<u32, Status> {
        Ok(self.control(entity)?.map_or(0, |c| {
            c.goals.iter().filter(|g| g.owner == owner).count() as u32
        }))
    }
    fn clear_goals(&mut self, owner: usize, entity: abi::Handle) -> Result<u32, Status> {
        self.edit_control(entity, |c| {
            let n = c.goals.len();
            c.goals.retain(|g| g.owner != owner);
            Ok((n - c.goals.len()) as u32)
        })
    }
    fn world_clock(&mut self, dim: abi::Handle) -> Result<abi::ClockInfo, Status> {
        let r = self.dimension_region(dim)?;
        environment::clock(r.dim)?;
        let c = if r.dim == DimId::End {
            r.global.end_clock
        } else {
            r.global.clock
        };
        Ok(abi::ClockInfo {
            ticks: c.total_ticks,
            fraction: c.partial_tick,
            rate: c.rate,
            paused: c.paused.into(),
        })
    }
    fn set_world_time(&mut self, dim: abi::Handle, ticks: i64) -> Result<(), Status> {
        self.change_world(dim, WorldChange::Time(ticks))
    }
    fn add_world_time(&mut self, dim: abi::Handle, ticks: i64) -> Result<(), Status> {
        self.change_world(dim, WorldChange::Add(ticks))
    }
    fn set_clock_rate(&mut self, dim: abi::Handle, rate: f32) -> Result<(), Status> {
        self.change_world(dim, WorldChange::Rate(rate))
    }
    fn set_clock_paused(&mut self, dim: abi::Handle, paused: bool) -> Result<(), Status> {
        self.change_world(dim, WorldChange::Pause(paused))
    }
    fn world_weather(&mut self, dim: abi::Handle) -> Result<abi::WeatherInfo, Status> {
        let r = self.dimension_region(dim)?;
        if r.dim != DimId::Overworld {
            return Err(Status::UNAVAILABLE);
        }
        let w = r.global.weather;
        Ok(abi::WeatherInfo {
            kind: world_events::weather_kind(w),
            rain_time: w.rain_time,
            thunder_time: w.thunder_time,
            clear_time: w.clear_time,
            rain_level: w.rain_level,
            thunder_level: w.thunder_level,
        })
    }
    fn set_weather(&mut self, dim: abi::Handle, kind: u8, duration: i32) -> Result<(), Status> {
        self.change_world(dim, WorldChange::Weather(kind, duration))
    }
    fn world_border(&mut self, dim: abi::Handle) -> Result<abi::BorderInfo, Status> {
        let b = &self.dimension_region(dim)?.global.world_border;
        Ok(abi::BorderInfo {
            x: b.center_x(),
            z: b.center_z(),
            size: b.size(),
            target: b.lerp_target(),
            remaining: b.lerp_time(),
            damage: b.damage_per_block(),
            buffer: b.safe_zone(),
            warning_blocks: b.warning_blocks(),
            warning_seconds: b.warning_time(),
        })
    }
    fn set_border_center(&mut self, dim: abi::Handle, x: f64, z: f64) -> Result<(), Status> {
        self.change_world(dim, WorldChange::Center(x, z))
    }
    fn set_border_size(&mut self, dim: abi::Handle, size: f64, ticks: i32) -> Result<(), Status> {
        self.change_world(dim, WorldChange::Size(size, ticks))
    }
    fn set_border_damage(
        &mut self,
        dim: abi::Handle,
        damage: f64,
        buffer: f64,
    ) -> Result<(), Status> {
        self.change_world(dim, WorldChange::Damage(damage, buffer))
    }
    fn set_border_warning(
        &mut self,
        dim: abi::Handle,
        blocks: i32,
        seconds: i32,
    ) -> Result<(), Status> {
        self.change_world(dim, WorldChange::Warning(blocks, seconds))
    }
    fn hide_from(
        &mut self,
        owner: usize,
        viewer: abi::Handle,
        target: abi::DataTarget,
    ) -> Result<(), Status> {
        self.hide(owner, viewer, target, true)
    }
    fn show_to(
        &mut self,
        owner: usize,
        viewer: abi::Handle,
        target: abi::DataTarget,
    ) -> Result<(), Status> {
        self.hide(owner, viewer, target, false)
    }
    fn is_hidden_from(
        &mut self,
        _owner: usize,
        viewer: abi::Handle,
        target: abi::DataTarget,
    ) -> Result<bool, Status> {
        self.is_hidden(None, viewer, target)
    }
    fn is_hidden_by_me(
        &mut self,
        owner: usize,
        viewer: abi::Handle,
        target: abi::DataTarget,
    ) -> Result<bool, Status> {
        self.is_hidden(Some(owner), viewer, target)
    }
    fn hidden_count(&mut self, owner: usize, viewer: abi::Handle) -> Result<u32, Status> {
        Ok(self.hidden_player(viewer)?.hidden.count(owner))
    }
    fn clear_hidden(&mut self, owner: usize, viewer: abi::Handle) -> Result<u32, Status> {
        let p = self.hidden_player(viewer)?;
        let count = p.hidden.clear(owner);
        if count > 0 {
            p.sync.invalidate_pairing()
        }
        Ok(count)
    }
    fn attribute(&mut self, t: abi::DataTarget, id: i32) -> Result<abi::AttributeInfo, Status> {
        self.inspect_attribute(t, id, |a, default_base| {
            let (min, max) = combat::range(id);
            Ok(abi::AttributeInfo {
                base: a.base,
                value: a.value(),
                default_base,
                min,
                max,
                modifiers: a.modifiers.len() as u32,
            })
        })
    }
    fn set_attribute_base(&mut self, t: abi::DataTarget, id: i32, base: f64) -> Result<(), Status> {
        let (min, max) = combat::range(id);
        if !(min..=max).contains(&base) || !base.is_finite() {
            return Err(fail!(INVALID, "base {base} is not within {min} to {max}"));
        }
        self.edit_attribute(t, id, |a, _| {
            a.base = base;
            Ok(())
        })
    }
    fn reset_attribute_base(&mut self, t: abi::DataTarget, id: i32) -> Result<(), Status> {
        self.edit_attribute(t, id, |a, default| {
            a.base = default;
            Ok(())
        })
    }
    fn attribute_modifier(
        &mut self,
        owner: usize,
        t: abi::DataTarget,
        id: i32,
        name: &str,
    ) -> Result<abi::AttributeModifier, Status> {
        use combat::Operation;
        let key = combat::key(&self.namespace(owner)?, name)?;
        self.inspect_attribute(t, id, |a, _| {
            let m = a
                .modifier(&key)
                .filter(|m| !m.permanent)
                .ok_or(Status::NOT_FOUND)?;
            Ok(abi::AttributeModifier {
                amount: m.amount,
                operation: match m.operation {
                    Operation::AddValue => abi::MODIFIER_ADD,
                    Operation::AddMultipliedBase => abi::MODIFIER_MULTIPLY_BASE,
                    Operation::AddMultipliedTotal => abi::MODIFIER_MULTIPLY_TOTAL,
                },
            })
        })
    }
    fn set_attribute_modifier(
        &mut self,
        owner: usize,
        t: abi::DataTarget,
        id: i32,
        name: &str,
        value: abi::AttributeModifier,
    ) -> Result<(), Status> {
        use mc_bamboo_blocks::entity::mob::attributes::Modifier;
        let operation = combat::operation(value.operation)?;
        if !(-1_000_000.0..=1_000_000.0).contains(&value.amount) {
            return Err(fail!(
                INVALID,
                "amount {} is not within a million of 0",
                value.amount
            ));
        }
        let prefix = self.namespace(owner)?;
        let key = combat::key(&prefix, name)?;
        self.edit_attribute(t, id, |a, _| {
            if let Some(m) = a.modifier(&key) {
                if m.permanent {
                    return Err(Status::REFUSED);
                }
                a.remove_modifier(&key);
            } else if a
                .modifiers
                .iter()
                .filter(|m| !m.permanent && m.id.starts_with(&prefix))
                .count()
                >= 32
            {
                return Err(Status::REFUSED);
            }
            a.modifiers.push(Modifier {
                id: key,
                amount: value.amount,
                operation,
                permanent: false,
            });
            Ok(())
        })?;
        if let Some(bridge) = self.local {
            bridge
                .session()
                .controls_used
                .store(true, std::sync::atomic::Ordering::Release);
        }
        Ok(())
    }
    fn remove_attribute_modifier(
        &mut self,
        owner: usize,
        t: abi::DataTarget,
        id: i32,
        name: &str,
    ) -> Result<(), Status> {
        let key = combat::key(&self.namespace(owner)?, name)?;
        self.edit_attribute(t, id, |a, _| {
            if !a.modifier(&key).is_some_and(|m| !m.permanent) {
                return Err(Status::NOT_FOUND);
            }
            a.remove_modifier(&key);
            Ok(())
        })
    }
    fn clear_attribute_modifiers(
        &mut self,
        owner: usize,
        t: abi::DataTarget,
        id: i32,
    ) -> Result<u32, Status> {
        let prefix = self.namespace(owner)?;
        self.edit_attribute(t, id, |a, _| {
            let before = a.modifiers.len();
            a.modifiers
                .retain(|m| m.permanent || !m.id.starts_with(&prefix));
            Ok((before - a.modifiers.len()) as u32)
        })
    }
    fn equipment_drop_chance(&mut self, h: Handle, slot: i32) -> Result<f32, Status> {
        let slot = combat::equipment_slot(slot)?;
        let (r, uid) = self.entity_owner(h)?;
        let (_, m) = combat::mob_row(r, uid)?;
        combat::require_ai(m.mob_type)?;
        Ok(m.equipment.drop_chance(slot))
    }
    fn set_equipment_drop_chance(
        &mut self,
        h: Handle,
        slot: i32,
        chance: f32,
    ) -> Result<(), Status> {
        let slot = combat::equipment_slot(slot)?;
        if !(0.0..=1.0).contains(&chance) && chance != 2.0 {
            return Err(fail!(
                INVALID,
                "chance {chance} is not 0 to 1, or 2 for always"
            ));
        }
        self.mutate_entity(h, |e| {
            let m = combat::live_mob(e)?;
            combat::require_ai(m.mob_type)?;
            m.equipment.set_drop_chance(slot, chance);
            Ok(())
        })
    }
    fn reset_equipment_drop_chance(&mut self, h: Handle, slot: i32) -> Result<(), Status> {
        self.set_equipment_drop_chance(
            h,
            slot,
            mc_bamboo_blocks::entity::mob::equipment::DEFAULT_DROP_CHANCE,
        )
    }
    fn mob_flags(&mut self, h: Handle) -> Result<u32, Status> {
        let (r, uid) = self.entity_owner(h)?;
        let m = combat::public_mob(r, uid)?;
        combat::require_ai(m.mob_type)?;
        Ok(combat::flags(m))
    }
    fn set_mob_flag(&mut self, h: Handle, flag: u32, value: bool) -> Result<(), Status> {
        self.mutate_entity(h, |e| {
            let m = combat::live_mob(e)?;
            combat::require_ai(m.mob_type)?;
            match flag {
                abi::MOB_PERSISTENT => m.persistence_required = value,
                abi::MOB_CAN_PICK_UP_LOOT => m.can_pick_up_loot = value,
                abi::MOB_SILENT => m.silent = value,
                abi::MOB_NO_GRAVITY => m.no_gravity = value,
                abi::MOB_INVULNERABLE => m.invulnerable = value,
                abi::MOB_GLOWING => m.glowing = value,
                _ => return Err(fail!(INVALID, "there is no mob flag {flag}")),
            }
            Ok(())
        })
    }
    fn air_supply(&mut self, t: abi::DataTarget) -> Result<i32, Status> {
        self.read_living(t, |p| p.environment.air_supply, |_, m| m.air_supply)
    }
    fn set_air_supply(&mut self, t: abi::DataTarget, value: i32) -> Result<(), Status> {
        if !(-20..=32767).contains(&value) {
            return Err(fail!(INVALID, "{value} is not -20 to 32767"));
        }
        self.write_living(
            t,
            |p| {
                p.environment.air_supply = value;
                Ok(())
            },
            |e| {
                let m = combat::live_mob(e)?;
                m.air_supply = value;
                Ok(())
            },
        )
    }
    fn freeze_ticks(&mut self, t: abi::DataTarget) -> Result<i32, Status> {
        self.read_living(t, |p| p.environment.ticks_frozen, |_, m| m.ticks_frozen)
    }
    fn set_freeze_ticks(&mut self, t: abi::DataTarget, value: i32) -> Result<(), Status> {
        if !(0..=140).contains(&value) {
            return Err(fail!(INVALID, "{value} is not 0 to 140"));
        }
        self.write_living(
            t,
            |p| {
                crate::player_environment::set_ticks_frozen(p, value);
                Ok(())
            },
            |e| {
                let m = combat::live_mob(e)?;
                m.ticks_frozen = value;
                Ok(())
            },
        )
    }
    fn fire_ticks(&mut self, t: abi::DataTarget) -> Result<i32, Status> {
        self.read_living(
            t,
            |p| p.environment.remaining_fire_ticks,
            |e, _| e.state.remaining_fire_ticks,
        )
    }
    fn set_fire_ticks(&mut self, t: abi::DataTarget, value: i32) -> Result<(), Status> {
        if !(0..=32767).contains(&value) {
            return Err(fail!(INVALID, "{value} is not 0 to 32767"));
        }
        self.write_living(
            t,
            |p| {
                crate::player_environment::set_player_fire_ticks(p, value);
                Ok(())
            },
            |e| {
                e.remaining_fire_ticks = value;
                Ok(())
            },
        )
    }
    fn damage_cooldown(&mut self, t: abi::DataTarget) -> Result<i32, Status> {
        self.read_living(t, |p| p.health.damage_cooldown, |_, m| m.damage_cooldown)
    }
    fn set_damage_cooldown(&mut self, t: abi::DataTarget, value: i32) -> Result<(), Status> {
        if !(0..=1200).contains(&value) {
            return Err(fail!(INVALID, "{value} is not 0 to 1200"));
        }
        self.write_living(
            t,
            |p| {
                p.health.damage_cooldown = value;
                Ok(())
            },
            |e| {
                let m = combat::live_mob(e)?;
                m.damage_cooldown = value;
                Ok(())
            },
        )
    }
    fn absorption(&mut self, t: abi::DataTarget) -> Result<f32, Status> {
        self.read_living(t, |p| p.health.absorption, |_, m| m.absorption)
    }
    fn set_absorption(&mut self, t: abi::DataTarget, value: f32) -> Result<(), Status> {
        self.write_living(
            t,
            |p| {
                combat::check_absorption(&p.attributes, value)?;
                p.health.absorption = value;
                Ok(())
            },
            |e| {
                let m = combat::live_mob(e)?;
                combat::check_absorption(&m.attributes, value)?;
                m.absorption = value;
                Ok(())
            },
        )
    }
    fn fall_distance(&mut self, t: abi::DataTarget) -> Result<f64, Status> {
        self.read_living(t, |p| p.motion.fall_distance, |e, _| e.state.fall_distance)
    }
    fn set_fall_distance(&mut self, t: abi::DataTarget, value: f64) -> Result<(), Status> {
        if !(0.0..=20_000_000.0).contains(&value) {
            return Err(fail!(INVALID, "{value} is not 0 to 20000000"));
        }
        self.write_living(
            t,
            |p| {
                p.motion.fall_distance = value;
                Ok(())
            },
            |e| {
                e.fall_distance = value;
                Ok(())
            },
        )
    }
    fn is_grounded(&mut self, t: abi::DataTarget) -> Result<bool, Status> {
        self.read_living(t, |p| p.on_ground, |e, _| e.public.on_ground)
    }
    fn hurt_ticks(&mut self, t: abi::DataTarget) -> Result<i32, Status> {
        self.read_living(t, |p| p.health.hurt_time, |_, m| m.hurt_time)
    }
    fn last_damage(&mut self, t: abi::DataTarget) -> Result<f32, Status> {
        self.read_living(t, |p| p.health.last_hurt, |_, m| m.last_hurt)
    }
    fn eye_location(&mut self, t: abi::DataTarget) -> Result<abi::Location, Status> {
        let (r, target) = self.living(t)?;
        let (pos, height) = match target {
            crate::command::select::Target::Player(id) => {
                let p = combat::live_player(r, id)?;
                (p.position(), p.eye_height())
            }
            crate::command::select::Target::World(id) => {
                let (row, m) = combat::mob_row(r, id)?;
                (row.public.position, f64::from(m.eye_height))
            }
        };
        Ok(abi::Location {
            dimension: r.dim.index() as u64,
            x: pos.x,
            y: pos.y + height,
            z: pos.z,
        })
    }
    fn entity_bounds(&mut self, t: abi::DataTarget) -> Result<abi::EntityBounds, Status> {
        let a = self.read_living(t, |p| p.bounding_box(), |e, _| e.public.bounding_box())?;
        Ok(abi::EntityBounds {
            min_x: a.min_x,
            min_y: a.min_y,
            min_z: a.min_z,
            max_x: a.max_x,
            max_y: a.max_y,
            max_z: a.max_z,
        })
    }
    fn player_exhaustion(&mut self, h: Handle) -> Result<f32, Status> {
        let (r, id) = self.owned_region(h)?;
        Ok(combat::live_player(r, id)?.health.food.exhaustion)
    }
    fn set_player_exhaustion(&mut self, h: Handle, value: f32) -> Result<(), Status> {
        if !(0.0..=40.0).contains(&value) {
            return Err(fail!(INVALID, "{value} is not 0 to 40"));
        }
        let (r, id) = self.owned_region(h)?;
        combat::live_player(r, id)?.health.food.exhaustion = value;
        Ok(())
    }
    fn has_permission(&self, player: Handle, key: &str) -> Result<bool, Status> {
        use super::permissions::{View, allows};
        let id = player_id(player).ok_or(Status::INVALID)?;
        let query = |view: Option<&View>| -> Result<bool, Status> {
            let Some(view) = view else { return Ok(false) };
            view.allows(id, key).ok_or(Status::NOT_FOUND)
        };
        match &self.access {
            Access::Global(snapshot) => query(snapshot.permissions.as_ref()),
            Access::Island(region) => {
                if let Some((local, player)) = region.plugins.as_ref().zip(region.players.get(&id))
                {
                    return Ok(allows(
                        &local.session.hooks,
                        id,
                        player.uuid,
                        &player.name,
                        player.permission_level,
                        key,
                    ));
                }
                query(region.global.plugin_permissions.as_ref())
            }
            Access::World(world) => {
                let region = world.holder(crate::command::select::Target::Player(id));
                if let Some((local, player)) = region.plugins.as_ref().zip(region.players.get(&id))
                {
                    return Ok(allows(
                        &local.session.hooks,
                        id,
                        player.uuid,
                        &player.name,
                        player.permission_level,
                        key,
                    ));
                }
                query(region.global.plugin_permissions.as_ref())
            }
            Access::Subject(player, _) if player.id == id => {
                let local = self.local.ok_or(Status::UNAVAILABLE)?;
                Ok(allows(
                    &local.session().hooks,
                    id,
                    player.uuid,
                    &player.name,
                    player.permission_level,
                    key,
                ))
            }
            _ => self
                .local
                .ok_or(Status::UNAVAILABLE)?
                .with_global(|snapshot| query(snapshot.permissions.as_ref())),
        }
    }

    fn chat_decorate_inline(&mut self, definition: &str, sender: &str, target: &str) -> Status {
        self.chat.as_mut().map_or(Status::UNAVAILABLE, |changes| {
            changes.decorate_inline(definition, sender, target)
        })
    }

    fn boss_bar_read(&self, owner: usize, id: &str) -> Result<String, Status> {
        use crate::scoreboard::boss::PluginBars;
        let read = |bars: Option<&PluginBars>| {
            bars.and_then(|bars| bars.read(owner, id))
                .ok_or(Status::NOT_FOUND)
        };
        match &self.access {
            Access::Global(snapshot) => read(snapshot.bosses.as_deref()),
            Access::World(world) => read(world.global.plugin_boss_bars.as_deref()),
            Access::Island(region) => read(region.global.plugin_boss_bars.as_deref()),
            _ => self
                .local
                .ok_or(Status::UNAVAILABLE)?
                .with_global(|snapshot| read(snapshot.bosses.as_deref())),
        }
    }

    fn boss_bar_write(
        &mut self,
        owner: usize,
        operation: u8,
        id: &str,
        value: u32,
        player: Handle,
        title: &str,
    ) -> Result<(), Status> {
        if id.is_empty() || id.len() > 32_767 {
            return Err(Status::INVALID);
        }
        let change = crate::scoreboard::boss::Change::parse(operation, value, title)?;
        let player = if matches!(change, crate::scoreboard::boss::Change::Viewer(_)) {
            Some(player_id(player).ok_or(Status::INVALID)?)
        } else {
            None
        };
        self.effects.push(GlobalEffect::PluginBoss {
            owner,
            id: id.to_owned(),
            change,
            player,
        });
        Ok(())
    }

    fn tab_header_footer(
        &mut self,
        player: Handle,
        header: &str,
        footer: &str,
    ) -> Result<(), Status> {
        let player = player_id(player).ok_or(Status::INVALID)?;
        let header = text_component(header, !header.is_empty())?;
        let footer = text_component(footer, !footer.is_empty())?;
        self.effects.push(GlobalEffect::PluginTabHeader {
            player,
            header,
            footer,
        });
        Ok(())
    }

    fn tab_display_name(&mut self, player: Handle, name: &str) -> Result<(), Status> {
        let player = player_id(player).ok_or(Status::INVALID)?;
        let name = (!name.is_empty())
            .then(|| text_component(name, true))
            .transpose()?;
        self.effects
            .push(GlobalEffect::PluginTabName { player, name });
        Ok(())
    }

    fn scoreboard_read(
        &self,
        query: u8,
        id: &str,
        argument: &str,
        slot: u8,
    ) -> Result<String, Status> {
        use crate::scoreboard::plugin_api::read;
        match &self.access {
            Access::Global(snapshot) => read(&snapshot.scoreboard, query, id, argument, slot),
            Access::World(world) => read(&world.global.scoreboard, query, id, argument, slot),
            Access::Island(region) => read(&region.global.scoreboard, query, id, argument, slot),
            _ => self
                .local
                .ok_or(Status::UNAVAILABLE)?
                .with_global(|snapshot| read(&snapshot.scoreboard, query, id, argument, slot)),
        }
    }

    fn scoreboard_write(
        &mut self,
        operation: u8,
        id: &str,
        argument: &str,
        number: i32,
        component: &str,
    ) -> Result<(), Status> {
        let change =
            crate::scoreboard::plugin_api::Change::new(operation, id, argument, number, component)?;
        self.effects.push(GlobalEffect::PluginScoreboard(change));
        Ok(())
    }

    fn chat_replace(&mut self, content: &str, json: bool) -> Status {
        let Some(changes) = &mut self.chat else {
            return Status::UNAVAILABLE;
        };
        match text_component(content, json) {
            Ok(content) => changes.replace(content),
            Err(status) => status,
        }
    }

    fn chat_decorate(&mut self, chat_type: &str, sender: &str, target: &str) -> Status {
        let Some(changes) = &mut self.chat else {
            return Status::UNAVAILABLE;
        };
        changes.decorate(chat_type, sender, target)
    }

    fn finish_chat_listener(&mut self, accept: bool, flags: &mut u16) {
        if let Some(changes) = &mut self.chat {
            changes.finish_listener(accept, flags);
        }
    }

    fn event_block_count(&self) -> Result<usize, Status> {
        match &self.access {
            Access::Blocks(b) => b.event_block_count(),
            _ => Err(Status::UNAVAILABLE),
        }
    }

    fn event_block(&self, index: usize) -> Option<abi::BlockPos> {
        match &self.access {
            Access::Blocks(b) => b.event_block(index),
            _ => None,
        }
    }

    fn set_event_blocks(&mut self, kept: &[abi::BlockPos]) -> Status {
        match &mut self.access {
            Access::Blocks(b) => b.set_event_blocks(kept),
            _ => Status::UNAVAILABLE,
        }
    }

    fn charge(&mut self, plugin: usize, nanos: u64) {
        if let Some(local) = self.local {
            local.charge(plugin, nanos);
        }
        super::charge_thread(plugin, nanos);
    }

    fn event_amount(&self) -> Result<i32, Status> {
        match &self.access {
            Access::Blocks(b) => b.event_amount(),
            Access::Subject(_, Some(a)) => Ok(a.get()),
            _ => Err(Status::UNAVAILABLE),
        }
    }

    fn event_item_count(&self) -> Result<usize, Status> {
        match &self.access {
            Access::Blocks(b) => b.event_item_count(),
            _ => Err(Status::UNAVAILABLE),
        }
    }
    fn event_item(&self, index: usize) -> Option<abi::Item> {
        match &self.access {
            Access::Blocks(b) => b.event_item(index),
            _ => None,
        }
    }
    fn set_event_items(&mut self, items: &[abi::Item]) -> Status {
        match &mut self.access {
            Access::Blocks(b) => b.set_event_items(items),
            _ => Status::UNAVAILABLE,
        }
    }
    fn set_event_amount(&mut self, value: i32) -> Status {
        match &mut self.access {
            Access::Blocks(b) => b.set_event_amount(value),
            Access::Subject(_, Some(a)) => a.set(value),
            _ => Status::UNAVAILABLE,
        }
    }

    fn damage_source(&mut self) -> Result<abi::DamageInfo, Status> {
        Ok(self.damage.as_ref().ok_or(Status::UNAVAILABLE)?.info)
    }
    fn event_damage(&mut self) -> Result<f32, Status> {
        Ok(self.damage.as_ref().ok_or(Status::UNAVAILABLE)?.value())
    }
    fn set_event_damage(&mut self, value: f32) -> Result<(), Status> {
        self.damage
            .as_mut()
            .ok_or(Status::UNAVAILABLE)?
            .stage(value)
    }
    fn finish_damage_listener(&mut self, accept: bool) {
        if let Some(d) = self.damage.as_mut() {
            d.finish(accept)
        }
    }
    fn finish_block_listener(&mut self, accept: bool) {
        match &mut self.access {
            Access::Blocks(b) => b.finish_listener(accept),
            Access::Subject(_, Some(a)) => a.finish(accept),
            _ => {}
        }
    }

    fn send_payload(&mut self, player: Handle, channel: &str, data: &[u8]) -> Result<(), Status> {
        let (r, id) = self.owned_region(player)?;
        let packet = mc_bamboo_protocol::packet::play::CustomPayload::new(channel, data)
            .map_err(|e| fail!(INVALID, "{e}"))?;
        r.links.send(id, &packet);
        Ok(())
    }

    fn player_channel(&mut self, player: Handle, channel: &str) -> Result<bool, Status> {
        let (r, id) = self.owned_region(player)?;
        Ok(r.players[&id].plugin_channels.contains(channel))
    }

    fn chunk_ticket(&mut self, change: mc_bamboo_plugin::TicketChange) -> Status {
        if let mc_bamboo_plugin::TicketChange::Acquire { dim, .. } = change
            && dimension(dim).is_err()
        {
            return Status::NOT_OWNED;
        }
        self.effects.push(GlobalEffect::PluginTicket(change));
        Status::OK
    }

    fn world_stats(&mut self) -> Result<abi::WorldStats, Status> {
        let Access::World(world) = &self.access else {
            return Err(Status::NOT_OWNED);
        };
        let mut stats = abi::WorldStats::default();
        for region in world.shares() {
            stats.players += region.players.len() as u64;
            stats.entities += region.entities.len() as u64;
            stats.chunks += region.chunks.loaded_count().unwrap_or(0) as u64;
        }
        Ok(stats)
    }

    fn read_block_entity(&mut self, dim: Handle, pos: abi::BlockPos) -> Result<Vec<u8>, Status> {
        Call::read_block_entity(self, dim, pos)
    }
    fn write_block_entity(
        &mut self,
        dim: Handle,
        pos: abi::BlockPos,
        bytes: &[u8],
    ) -> Result<(), Status> {
        Call::write_block_entity(self, dim, pos, bytes)
    }
    fn container_slot(
        &mut self,
        dim: Handle,
        pos: abi::BlockPos,
        slot: i32,
    ) -> Result<abi::Item, Status> {
        Call::container_slot(self, dim, pos, slot)
    }
    fn set_container_slot(
        &mut self,
        dim: Handle,
        pos: abi::BlockPos,
        slot: i32,
        value: abi::Item,
    ) -> Result<(), Status> {
        Call::set_container_slot(self, dim, pos, slot, value)
    }
    fn biome(&mut self, dim: Handle, pos: abi::BlockPos) -> Result<u32, Status> {
        Call::biome(self, dim, pos)
    }
    fn heightmap(&mut self, dim: Handle, x: i32, z: i32, kind: u8) -> Result<i32, Status> {
        Call::heightmap(self, dim, x, z, kind)
    }

    fn entity_by_uuid(&mut self, uuid: abi::Uuid) -> Result<Handle, Status> {
        if let Access::Entity(s) = self.access {
            return (s.uuid.high == uuid.high && s.uuid.low == uuid.low)
                .then_some(s.entity)
                .ok_or(Status::UNAVAILABLE);
        }
        let uuid_bytes = *uuid::Uuid::from_u64_pair(uuid.high, uuid.low).as_bytes();
        if let Access::World(world) = &self.access {
            let uid = world
                .shares()
                .find_map(|r| r.entities.uid_by_uuid(&uuid_bytes))
                .ok_or(Status::NOT_OWNED)?;
            return self.entity_by_id(uid);
        }
        let r = self.region()?;
        let id = r
            .entities
            .uid_by_uuid(&uuid_bytes)
            .ok_or(Status::NOT_OWNED)?;
        self.entity_by_id(id)
    }
    fn entity_by_id(&mut self, id: i32) -> Result<Handle, Status> {
        self.subject_by_handle(handle(PlayerId(id)))
            .map(|s| s.entity)
    }
    fn entity_subject(&mut self, entity: Handle) -> Result<abi::EntitySubject, Status> {
        self.subject_by_handle(entity)
    }
    fn entity_velocity(&mut self, entity: Handle) -> Result<abi::Velocity, Status> {
        let v = if self.owned_region(entity).is_ok() {
            let (r, id) = self.owned_region(entity)?;
            r.players[&id].motion.delta
        } else {
            let (r, id) = self.entity_owner(entity)?;
            r.entities.public_at(id).ok_or(Status::NOT_OWNED)?.delta
        };
        Ok(abi::Velocity {
            x: v.x,
            y: v.y,
            z: v.z,
        })
    }
    fn set_entity_velocity(&mut self, entity: Handle, value: abi::Velocity) -> Result<(), Status> {
        if ![value.x, value.y, value.z]
            .iter()
            .all(|v| v.is_finite() && v.abs() <= 10.0)
        {
            return Err(fail!(
                INVALID,
                "a velocity is finite and at most 10 along each axis"
            ));
        }
        let value = mc_bamboo_core::Vec3::new(value.x, value.y, value.z);
        if self.owned_region(entity).is_ok() {
            // 和官方推人走同一条路，速度事件能拒绝。玩家自己的移动由客户端算，要像官方受击那样
            // （`hurtMarked`）标上，追踪器才把速度也发给他自己。
            // The official push path, which the velocity event may veto. A player's own movement
            // is computed by the client, so mark it as an official hit does (`hurtMarked`) for the
            // tracker to send the motion to that player too.
            let (r, id) = self.owned_region(entity)?;
            let now = combat::live_player(r, id)?.motion.delta;
            let push = value.add(mc_bamboo_core::Vec3::new(-now.x, -now.y, -now.z));
            crate::player_hurt::push_player(&mut r.hurt_parts(), id, push)
                .ok_or(Status::REFUSED)?;
            r.players
                .get_mut(&id)
                .ok_or(Status::NOT_OWNED)?
                .sync
                .sync_velocity = true;
            return Ok(());
        }
        self.mutate_entity(entity, |e| {
            e.set_velocity(value);
            Ok(())
        })
    }
    fn set_entity_position(
        &mut self,
        entity: Handle,
        location: abi::Location,
    ) -> Result<(), Status> {
        let whole = matches!(self.access, Access::World(_));
        let (r, _) = self.entity_owner(entity)?;
        let pos = entity_api::valid_position(r, location, whole)?;
        self.mutate_entity(entity, |e| {
            e.teleport_preserving_motion(pos);
            Ok(())
        })?;
        self.entity_owner(entity)?
            .0
            .dirty
            .mark_entities(BlockPos::containing(pos).chunk());
        Ok(())
    }
    fn set_entity_type(&mut self, entity: Handle, kind: i32) -> Result<(), Status> {
        use mc_bamboo_nbt::Tag;
        let (r, id) = self.entity_owner(entity)?;
        let old = r.entities.public_at(id).ok_or(Status::NOT_OWNED)?;
        if kind == old.kind.entity_type() {
            return Ok(());
        }
        if old.vehicle.is_some()
            || !old.passengers.is_empty()
            || kind == mc_bamboo_data::registries::entity_type::ENDER_DRAGON
            || old.is_ender_dragon()
        {
            return Err(Status::REFUSED);
        }
        let name = mc_bamboo_data::registries::entity_type::name_of(kind)
            .ok_or_else(|| fail!(INVALID, "there is no entity type {kind}"))?;
        let tag = Tag::Compound(vec![("id".into(), Tag::String(name.to_owned()))]);
        let replacement = mc_bamboo_blocks::archive::read_entity(&tag, id)
            .map_err(|_| Status::REFUSED)?
            .ok_or(Status::REFUSED)?
            .into_entity();
        self.mutate_entity(entity, |e| {
            let tags = e.tags().to_vec();
            let name = e.custom_name().cloned();
            let mut kind = replacement.kind;
            if let (Some(old), Some(new)) = (e.kind.mob(), kind.mob_mut()) {
                new.follow_tables_of(old);
            }
            e.kind = kind;
            e.dimensions = replacement.dimensions;
            e.box_override = replacement.box_override;
            *e.tags_mut() = tags;
            e.set_custom_name(name);
            Ok(())
        })?;
        let (r, _) = self.entity_owner(entity)?;
        r.entities.cancel_spawn_snapshot(id);
        crate::entity_tracking::remove_tracked(r, id);
        Ok(())
    }
    fn entity_ai(&mut self, entity: Handle) -> Result<bool, Status> {
        self.entity_snapshot(entity)?
            .kind
            .mob()
            .map(|mob| !mob.no_ai)
            .ok_or(Status::REFUSED)
    }
    fn set_entity_ai(&mut self, entity: Handle, enabled: bool) -> Result<(), Status> {
        use mc_bamboo_blocks::entity::mob::MobType;
        self.mutate_entity(entity, |e| {
            let mob = e.kind.mob_mut().ok_or(Status::REFUSED)?;
            if mob.dead
                || mob.is_dead_or_dying()
                || matches!(mob.mob_type, MobType::ArmorStand | MobType::Mannequin)
            {
                return Err(Status::REFUSED);
            }
            mob.no_ai = !enabled;
            Ok(())
        })
    }
    fn entity_target(&mut self, entity: Handle) -> Result<abi::AttackTarget, Status> {
        let (region, id) = self.entity_owner(entity)?;
        entity_api::current_target(region, id)
    }
    fn change_entity_target(
        &mut self,
        entity: Handle,
        target: Option<abi::Uuid>,
    ) -> Result<(), Status> {
        let (region, id) = self.entity_owner(entity)?;
        entity_api::change_target(region, id, target)
    }
    fn entity_health(&mut self, entity: Handle) -> Result<f32, Status> {
        self.entity_snapshot(entity)?
            .kind
            .mob()
            .map(|m| m.health)
            .ok_or(Status::REFUSED)
    }
    fn set_entity_health(&mut self, entity: Handle, value: f32) -> Result<(), Status> {
        use mc_bamboo_blocks::entity::mob::{DamageKind, DamageSource};
        let (r, uid) = self.entity_owner(entity)?;
        let row = r.entities.get(uid).ok_or(Status::NOT_OWNED)?;
        let mob = row.kind.mob().ok_or(Status::REFUSED)?;
        if mob.dead || mob.is_dead_or_dying() {
            return Err(Status::REFUSED);
        }
        let max = mob
            .attributes
            .value(mc_bamboo_data::registries::attribute::MAX_HEALTH) as f32;
        if !(0.0..=max).contains(&value) {
            return Err(fail!(INVALID, "{value} is not 0 to the maximum of {max}"));
        }
        if value == 0.0 {
            return entity_api::block_world(r, |w| {
                w.hurt_mob(
                    uid,
                    DamageSource::environment(DamageKind::GenericKill),
                    f32::MAX,
                )
            })
            .then_some(())
            .ok_or(Status::REFUSED);
        }
        self.mutate_entity(entity, |e| {
            e.kind.mob_mut().ok_or(Status::REFUSED)?.health = value;
            Ok(())
        })
    }
    fn entity_name(&mut self, entity: Handle) -> Result<String, Status> {
        Ok(self
            .entity_snapshot(entity)?
            .custom_name()
            .map(|n| mc_bamboo_nbt::json::tag_to_json(n).to_string())
            .unwrap_or_default())
    }
    fn set_entity_name(&mut self, entity: Handle, value: &str) -> Result<(), Status> {
        let name = if value.is_empty() {
            None
        } else {
            Some(text_component(value, true)?.tag().clone())
        };
        self.mutate_entity(entity, |e| {
            e.set_custom_name(name);
            Ok(())
        })
    }
    fn entity_tags(&mut self, entity: Handle) -> Result<String, Status> {
        serde_json::to_string(self.entity_snapshot(entity)?.tags()).map_err(|_| Status::INVALID)
    }
    fn set_entity_tag(&mut self, entity: Handle, name: &str, present: u8) -> Result<(), Status> {
        if present > 1 {
            return Err(Status::INVALID);
        }
        self.mutate_entity(entity, |e| {
            let mut capacity = e.tag_capacity.clone();
            let tags = e.tags_mut();
            if present == 0 {
                capacity.remove(tags, name);
            } else if !tags.iter().any(|s| s == name) {
                if !crate::command::tag::would_add(tags, name) {
                    return Err(Status::REFUSED);
                }
                crate::command::tag::insert(tags, &mut capacity, name);
            }
            e.tag_capacity = capacity;
            Ok(())
        })
    }
    fn spawn_entity(&mut self, kind: i32, location: abi::Location) -> Result<Handle, Status> {
        let whole = matches!(self.access, Access::World(_));
        let r = self.dimension_region(location.dimension)?;
        let pos = entity_api::valid_position(r, location, whole)?;
        let name = mc_bamboo_data::registries::entity_type::name_of(kind)
            .ok_or_else(|| fail!(INVALID, "there is no entity type {kind}"))?;
        entity_api::block_world(r, |w| {
            let tree = mc_bamboo_blocks::entity::mob::spawn::prepare_summon(w, name, pos, None)
                .map_err(|_| Status::REFUSED)?;
            let uid = tree
                .add_with_reason(w, mc_bamboo_blocks::entity::hooks::SpawnReason::Summon)
                .map_err(|_| Status::REFUSED)?;
            w.entity(uid)
                .is_some()
                .then(|| handle(PlayerId(uid)))
                .ok_or(Status::REFUSED)
        })
    }
    fn remove_entity(&mut self, entity: Handle) -> Result<(), Status> {
        let (r, id) = self.entity_owner(entity)?;
        entity_api::block_world(r, |w| w.remove_entity(id));
        Ok(())
    }
    fn ride_entity(&mut self, entity: Handle, vehicle: Handle) -> Result<(), Status> {
        use crate::command::{ride, select::Target};
        if vehicle != 0 {
            self.entity_owner(vehicle)?;
        }
        let (r, id) = self.entity_owner(entity)?;
        let rider = Target::World(id);
        let old = r.entities.public_at(id).and_then(|p| p.vehicle);
        if let Some(v) = player_id(vehicle) {
            if old.is_some() || ride::would_loop(r, rider, v.0) || !ride::force_mount(r, rider, v.0)
            {
                return Err(Status::REFUSED);
            }
        } else if !ride::force_dismount(r, rider, old.ok_or(Status::REFUSED)?) {
            return Err(Status::REFUSED);
        }
        Ok(())
    }
    fn island_random(&mut self, plugin: usize) -> Result<u64, Status> {
        self.local.ok_or(Status::NOT_OWNED)?.random(plugin)
    }
    fn island_value(&mut self, plugin: usize, slot: u64) -> Result<String, Status> {
        self.local
            .ok_or(Status::NOT_OWNED)?
            .state
            .lock()
            .unwrap()
            .slots
            .get(&(plugin, slot))
            .cloned()
            .ok_or(Status::NOT_FOUND)
    }
    fn set_island_value(&mut self, plugin: usize, slot: u64, value: &str) -> Result<(), Status> {
        self.local
            .ok_or(Status::NOT_OWNED)?
            .state
            .lock()
            .unwrap()
            .slots
            .insert((plugin, slot), value.to_owned());
        Ok(())
    }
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
            return fail!(INVALID, "there is no dimension {}", location.dimension);
        };
        let pos = mc_bamboo_core::Vec3::new(location.x, location.y, location.z);
        if !yaw.is_finite()
            || !pitch.is_finite()
            || !(-30_000_000.0..30_000_000.0).contains(&pos.x)
            || !(-30_000_000.0..30_000_000.0).contains(&pos.z)
            || !(-20_000_000.0..20_000_000.0).contains(&pos.y)
        {
            return fail!(
                INVALID,
                "the target or its angles are not finite, or outside the world"
            );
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
            return Err(fail!(
                INVALID,
                "{value} is not 0 to the maximum of {}",
                crate::player_effects::max_health(p)
            ));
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
            return Err(fail!(
                INVALID,
                "food is 0 to 20, and saturation 0 to the food level"
            ));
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
            return Err(fail!(
                INVALID,
                "levels are not negative, and progress is 0 up to but not including 1"
            ));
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
            _ => return Err(fail!(INVALID, "there is no game mode {mode}")),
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
    fn effect(&mut self, target: Handle, effect: i32) -> Result<abi::MobEffect, Status> {
        use crate::command::select::Target;
        let (r, target) = self.living_holder(target)?;
        mc_bamboo_data::registries::mob_effect::name_of(effect)
            .ok_or_else(|| fail!(INVALID, "there is no effect {effect}"))?;
        let found = match target {
            Target::Player(id) => r.players[&id].effects.get(effect),
            Target::World(id) => combat::public_mob(r, id)?.status_effects.get(effect),
        };
        Ok(super::entity_events::mob_effect(
            found.ok_or(Status::NOT_FOUND)?,
        ))
    }
    fn add_effect(&mut self, target: Handle, value: abi::MobEffect) -> Result<(), Status> {
        use crate::command::select::Target;
        let (r, target) = self.living_holder(target)?;
        mc_bamboo_data::registries::mob_effect::name_of(value.id)
            .ok_or_else(|| fail!(INVALID, "there is no effect {}", value.id))?;
        if value.duration < -1
            || value.duration == 0
            || value.ambient > 1
            || value.particles > 1
            || value.icon > 1
        {
            return Err(fail!(
                INVALID,
                "a duration is -1 or at least 1 tick, and each flag 0 or 1"
            ));
        }
        let mut e = mc_bamboo_blocks::entity::mob::effects::EffectInstance::with_flags(
            value.id,
            value.duration,
            i32::from(value.amplifier),
            value.ambient != 0,
            value.particles != 0,
        );
        e.show_icon = value.icon != 0;
        match target {
            Target::Player(id) => {
                crate::player_effects::give(r, id, e);
                Ok(())
            }
            // 免疫、已经有更强的同种效果、被监听器拒绝。
            // Immune, already under a stronger one, or vetoed by a listener.
            Target::World(id) => {
                let chunk = r.entities.public_at(id).map(|row| row.chunk_position());
                let added = entity_api::block_world(r, |world| world.add_mob_effect(id, e));
                if let Some(chunk) = chunk {
                    r.dirty.mark_entities(chunk);
                }
                added.then_some(()).ok_or(Status::REFUSED)
            }
        }
    }
    fn remove_effect(&mut self, target: Handle, effect: i32) -> Result<(), Status> {
        use crate::command::select::Target;
        let (r, target) = self.living_holder(target)?;
        // -1 是全部。 / -1 means every effect.
        let effect = match effect {
            -1 => None,
            id => Some(
                mc_bamboo_data::registries::mob_effect::name_of(id)
                    .map(|_| id)
                    .ok_or_else(|| fail!(INVALID, "there is no effect {id}"))?,
            ),
        };
        let removed = match target {
            Target::Player(id) => crate::player_effects::clear(r, id, effect),
            Target::World(id) => {
                let chunk = r.entities.public_at(id).map(|row| row.chunk_position());
                if let Some(chunk) = chunk {
                    r.dirty.mark_entities(chunk);
                }
                entity_api::block_world(r, |world| world.clear_mob_effects(id, effect))
            }
        };
        removed.then_some(()).ok_or(Status::NOT_FOUND)
    }
    fn kick(&mut self, player: Handle, reason: &str) -> Result<(), Status> {
        let target = self.online(player)?;
        self.effects.push(GlobalEffect::PluginKick {
            target,
            reason: Component::text(reason),
        });
        Ok(())
    }
    fn open_chest(
        &mut self,
        owner: usize,
        player: Handle,
        title: &str,
        slots: Vec<mc_bamboo_protocol::item::ItemStack>,
        user: u64,
    ) -> Result<i32, Status> {
        let (r, id) = self.owned_region(player)?;
        crate::menu::virtual_chest::open(r, id, owner, title, slots, user)
    }
    fn chest_user(&mut self, owner: usize, player: Handle, container: i32) -> Result<u64, Status> {
        let (r, id) = self.owned_region(player)?;
        crate::menu::virtual_chest::user(r, id, owner, container)
    }
    fn finish_chest(
        &mut self,
        owner: usize,
        player: Handle,
        container: i32,
        command: &str,
    ) -> Result<(), Status> {
        let (r, id) = self.owned_region(player)?;
        crate::menu::virtual_chest::finish(r, id, owner, container, command)
    }
    fn show_dialog(&mut self, player: Handle, json: &str) -> Result<(), Status> {
        use mc_bamboo_protocol::packet::dialog::{ShowDialog, inline_definition};
        if player == 0 || json.len() > 65_535 {
            return Err(fail!(
                INVALID,
                "a dialog goes to one player and is at most 65535 bytes"
            ));
        }
        let (r, id) = self.owned_region(player)?;
        let value =
            serde_json::from_str(json).map_err(|e| fail!(INVALID, "bad dialog JSON: {e}"))?;
        let dialog = inline_definition(&mc_bamboo_nbt::json::json_to_tag(&value))
            .map_err(|e| fail!(INVALID, "not a dialog: {e}"))?;
        r.links.send(id, &ShowDialog::Inline(&dialog));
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
            return Err(fail!(
                INVALID,
                "there is no sound {sound}, or the volume or pitch is negative"
            ));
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
            .map_err(|e| fail!(INVALID, "particle {options:?}: {e:?}"))?;
        let particle = parsed.as_particle().ok_or(Status::INVALID)?;
        if count < 0 || reader.can_read() {
            return Err(fail!(
                INVALID,
                "a negative count, or text left over after the particle"
            ));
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
    fn look_persistent(
        &mut self,
        target: abi::DataTarget,
        look: &mut mc_bamboo_plugin::fields::Look<'_>,
    ) -> Result<(), Status> {
        self.look_owner_data(target, look)
    }
    fn edit_persistent(
        &mut self,
        target: abi::DataTarget,
        edit: &mut mc_bamboo_plugin::fields::Edit<'_>,
    ) -> Result<(), Status> {
        self.edit_owner_data(target, edit)
    }
    fn copy_slot(
        &mut self,
        target: abi::DataTarget,
        slot: i32,
    ) -> Result<mc_bamboo_protocol::item::ItemStack, Status> {
        if target.kind == abi::DATA_BLOCK_ENTITY {
            return self.copy_container_slot(target.owner, target.pos, slot);
        }
        use crate::command::{select::Target, slots};
        if target.kind == abi::DATA_ENTITY {
            // 装备直接读快照；掉落物、展示框、物品展示、箱船和生物的背包走官方的槽位表。
            // Equipment comes from the snapshot; ground items, frames, item displays, chest
            // boats and mob inventories go through the official slot table.
            if let Some(slot) = slots::equipment_slot_of_id(slot)
                && let Some(mob) = self.entity_snapshot(target.owner)?.kind.mob()
            {
                return Ok(mob.equipment.get(slot).clone());
            }
            let (r, uid) = self.entity_owner(target.owner)?;
            slots::unpack_vehicle(r, Target::World(uid), &[slot]);
            return slots::entity_items(r, Target::World(uid))
                .remove(&slot)
                .ok_or(Status::INVALID);
        }
        if target.kind != abi::DATA_PLAYER {
            return Err(Status::INVALID);
        }
        let (r, id) = self.owned_region(target.owner)?;
        let player = &r.players[&id];
        match player_slot(player, slot) {
            Ok(index) => player.inventory.slots.get(index).cloned(),
            // 末影箱、光标和随身合成格。 / The ender chest, the cursor and the crafting grid.
            Err(_) => slots::entity_items(r, Target::Player(id)).remove(&slot),
        }
        .ok_or(Status::INVALID)
    }
    fn write_slot(
        &mut self,
        target: abi::DataTarget,
        slot: i32,
        item: &mc_bamboo_protocol::item::ItemStack,
    ) -> Result<(), Status> {
        if target.kind == abi::DATA_BLOCK_ENTITY {
            return self.write_container_slot(target.owner, target.pos, slot, item);
        }
        use crate::command::{select::Target, slots};
        if target.kind == abi::DATA_ENTITY {
            let (r, uid) = self.entity_owner(target.owner)?;
            let chunk = r
                .entities
                .public_at(uid)
                .ok_or(Status::NOT_OWNED)?
                .chunk_position();
            if slots::equipment_slot_of_id(slot).is_none()
                && !slots::entity_items(r, Target::World(uid)).contains_key(&slot)
            {
                return Err(Status::INVALID);
            }
            if !slots::set_entity_slot(r, Target::World(uid), slot, item.clone()) {
                return Err(Status::REFUSED);
            }
            r.dirty.mark_entities(chunk);
            return Ok(());
        }
        if target.kind != abi::DATA_PLAYER {
            return Err(Status::INVALID);
        }
        let (r, id) = self.owned_region(target.owner)?;
        let p = r.players.get_mut(&id).ok_or(Status::NOT_OWNED)?;
        let Ok(index) = player_slot(p, slot) else {
            return slots::set_entity_slot(r, Target::Player(id), slot, item.clone())
                .then_some(())
                .ok_or(Status::REFUSED);
        };
        *p.inventory.slots.get_mut(index).ok_or(Status::INVALID)? = item.clone();
        crate::inventory::send_slot(p, &mut r.links, index);
        Ok(())
    }
    fn inventory_slot(&mut self, player: Handle, slot: i32) -> Result<abi::Item, Status> {
        let (region, id) = self.owned_region(player)?;
        let player = &region.players[&id];
        let item = (player.inventory.slots)
            .get(player_slot(player, slot)?)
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
        let p = region.players.get_mut(&id).ok_or(Status::NOT_OWNED)?;
        let slot = player_slot(p, slot)?;
        let current = p.inventory.slots.get_mut(slot).ok_or(Status::INVALID)?;
        if value.count < 0
            || !(0..mc_bamboo_data::items::ITEMS.len() as i32).contains(&value.id)
            || (value.id == mc_bamboo_data::items::AIR) != (value.count == 0)
        {
            return Err(fail!(
                INVALID,
                "there is no item with id {} and count {}",
                value.id,
                value.count
            ));
        }
        if current.item == value.id {
            if value.count > current.max_stack_size() {
                return Err(fail!(INVALID, "{} is over a full stack", value.count));
            }
            if current.count == value.count {
                return Ok(());
            }
            current.count = value.count;
        } else {
            let new = ItemStack::new(value.id, value.count);
            if value.count > new.max_stack_size() {
                return Err(fail!(INVALID, "{} is over a full stack", value.count));
            }
            *current = new;
        }
        crate::inventory::send_slot(p, &mut region.links, slot);
        Ok(())
    }

    fn player(&self, id: Handle) -> Result<(abi::PlayerInfo, &str), Status> {
        match &self.access {
            Access::Subject(p, _) => {
                (handle(p.id) == id).then(|| (player_info(p, p.dim), p.name.as_str()))
            }
            Access::Entity(_) | Access::Blocks(_) => return Err(Status::UNAVAILABLE),
            Access::Global(_) => None,
            Access::World(world) => player_id(id)
                .and_then(|id| {
                    world
                        .holder(crate::command::select::Target::Player(id))
                        .players
                        .get(&id)
                })
                .map(|p| (player_info(p, p.dim), p.name.as_str())),
            Access::Island(r) => player_id(id)
                .filter(|id| {
                    r.plugins
                        .as_ref()
                        .and_then(|p| p.owner.as_ref())
                        .is_none_or(|o| o.players.contains(id))
                })
                .and_then(|id| r.players.get(&id))
                .map(|p| (player_info(p, p.dim), p.name.as_str())),
            Access::Placing(world, dim, names, _) => player_id(id).and_then(|id| {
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
        .ok_or_else(|| absent(id))
    }
    fn message(&mut self, id: Handle, text: &str, json: bool) -> Status {
        let content = match text_component(text, json) {
            Ok(content) => content,
            Err(status) => return status,
        };
        let target = if id == 0 {
            None
        } else {
            match self.online(id) {
                Ok(player) => Some(player),
                Err(status) => return status,
            }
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
    fn context_kind(&self) -> Result<u8, Status> {
        Ok(match &self.access {
            Access::Island(_) => abi::CONTEXT_ISLAND,
            Access::World(_) => abi::CONTEXT_WORLD,
            Access::Entity(_) => abi::CONTEXT_ENTITY,
            Access::Subject(..) => abi::CONTEXT_SUBJECT,
            Access::Placing(..) => abi::CONTEXT_PLACING,
            Access::Blocks(_) => abi::CONTEXT_BLOCKS,
            Access::Global(_) => abi::CONTEXT_GLOBAL,
        })
    }
    fn owns_chunk(&mut self, dim: Handle, x: i32, z: i32) -> Result<bool, Status> {
        if x.unsigned_abs() > 1_875_000 || z.unsigned_abs() > 1_875_000 {
            return Err(fail!(INVALID, "chunk {x}, {z} is outside the world"));
        }
        let whole = matches!(self.access, Access::World(_));
        if !whole && !matches!(self.access, Access::Island(_)) {
            return Err(Status::UNAVAILABLE);
        }
        match self.dimension_region(dim) {
            Ok(r) => Ok(world_api::owns_chunk(
                r,
                mc_bamboo_core::ChunkPos::new(x, z),
                whole,
            )),
            Err(Status::NOT_OWNED) => Ok(false),
            Err(e) => Err(e),
        }
    }
    fn players_in(&mut self, area: abi::Area) -> Result<Vec<Handle>, Status> {
        self.nearby_players(area)
    }
    fn entities_in(
        &mut self,
        area: abi::Area,
        kind: Option<i32>,
    ) -> Result<Vec<abi::EntitySubject>, Status> {
        self.nearby_entities(area, kind)
    }
    fn raycast_entity(
        &mut self,
        from: abi::Location,
        to: abi::Location,
        exclude: Handle,
    ) -> Result<abi::EntityHit, Status> {
        self.trace_entity(from, to, exclude)
    }
    fn parse_state(&self, input: &str) -> Result<Handle, Status> {
        queries::parse(input)
    }
    fn format_state(&self, state: Handle) -> Result<String, Status> {
        queries::format(state)
    }
    fn commit_slots(
        &mut self,
        target: abi::DataTarget,
        edits: &[mc_bamboo_plugin::SlotChange],
    ) -> Result<i32, Status> {
        self.compare_and_set(target, edits)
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
            Access::World(world) => {
                let dim = dimension(dim)?;
                world.shares().find(|r| r.dim == dim).and_then(|r| {
                    r.chunks
                        .is_loaded(pos.chunk())
                        .then(|| r.chunks.block(pos).map(u64::from))
                        .flatten()
                })
            }
            Access::Placing(w, d, ..)
                if d.index() as u64 == dim
                    && w.level().chunk_is_loaded(pos.chunk())
                    && w.is_inside_build_height(pos.y) =>
            {
                Some(u64::from(w.block_state(pos).0))
            }
            Access::Blocks(b) => b.read_block(dim, pos),
            Access::Entity(_) | Access::Subject(..) => return Err(Status::UNAVAILABLE),
            _ => None,
        }
        .ok_or(Status::NOT_OWNED)
    }
    fn read_blocks(
        &self,
        area: abi::Area,
        out: &mut [std::mem::MaybeUninit<Handle>],
    ) -> Result<(), Status> {
        self.copy_area(area, out)
    }
    fn write_block(&mut self, dim: Handle, pos: abi::BlockPos, state: Handle) -> Status {
        let Ok(pos) = checked_pos(pos) else {
            return Status::NOT_OWNED;
        };
        let Ok(id) = u32::try_from(state) else {
            return fail!(INVALID, "there is no block state {state}");
        };
        if mc_bamboo_data::block_id_of_state(id).is_none() {
            return fail!(INVALID, "there is no block state {state}");
        }
        match &mut self.access {
            Access::World(world) => {
                let Some(r) = dimension(dim)
                    .ok()
                    .and_then(|dim| world.region_mut(dim))
                    .filter(|r| {
                        r.chunks.is_loaded(pos.chunk()) && r.chunks.height().contains(pos.y)
                    })
                else {
                    return Status::NOT_OWNED;
                };
                write_region_block(r, pos, id);
            }
            Access::Island(r)
                if r.dim.index() as u64 == dim
                    && r.plugins
                        .as_ref()
                        .and_then(|p| p.owner.as_ref())
                        .is_none_or(|o| o.owns(pos))
                    && r.chunks.is_loaded(pos.chunk())
                    && r.chunks.height().contains(pos.y) =>
            {
                write_region_block(r, pos, id);
            }
            Access::Placing(w, d, ..)
                if d.index() as u64 == dim
                    && w.level().chunk_is_loaded(pos.chunk())
                    && w.is_inside_build_height(pos.y) =>
            {
                w.set_block(pos, BlockState(id), UPDATE_ALL);
            }
            Access::Entity(_) | Access::Subject(..) | Access::Blocks(_) => {
                return Status::UNAVAILABLE;
            }
            _ => return Status::NOT_OWNED,
        }
        Status::OK
    }
    fn find_block(&self, name: &str) -> Result<Handle, Status> {
        mc_bamboo_data::block_by_name(name)
            .map(|b| u64::from(b.default_state))
            .ok_or_else(|| fail!(NOT_FOUND, "there is no block {name}"))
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

fn write_region_block(region: &mut Region, pos: BlockPos, state: u32) {
    let (mut level, ticks) = region.block_level();
    let mut world = BlockWorld::new(&mut level, ticks);
    world.set_block(pos, BlockState(state), UPDATE_ALL);
    let effects = world.into_effects();
    crate::interaction::send_effects(region, None, &effects);
}
