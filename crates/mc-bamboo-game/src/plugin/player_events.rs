use super::*;
use mc_bamboo_core::{Hand, Vec3, sign::SignTextSlot};

#[cold]
#[inline(never)]
pub(crate) fn use_block(
    r: &mut Region,
    id: PlayerId,
    packet: &crate::interaction::UseItemOn,
) -> bool {
    dispatch(
        r,
        abi::UseBlock {
            header: header::<abi::UseBlock>(),
            player: handle(id),
            dimension: r.dim.index() as u64,
            pos: position(packet.pos),
            face: packet.face as u8,
            hand: packet.hand as u8,
            item: r.players[&id].inventory.held(packet.hand).item,
        },
    )
}

#[cold]
#[inline(never)]
pub(crate) fn player_animation(r: &mut Region, id: PlayerId) -> bool {
    let Some(p) = r.players.get(&id) else {
        return false;
    };
    subject_event(
        &mut r.plugins,
        r.global.time.0,
        p,
        abi::PlayerAnimation {
            header: header::<abi::PlayerAnimation>(),
            player: handle(id),
            item: p.inventory.held(Hand::Main).item,
            hand: Hand::Main as u8,
        },
    )
}

#[cold]
#[inline(never)]
pub(crate) fn use_air(r: &mut Region, id: PlayerId, hand: Hand) -> bool {
    let p = &r.players[&id];
    dispatch(
        r,
        abi::UseAir {
            header: header::<abi::UseAir>(),
            player: handle(id),
            dimension: r.dim.index() as u64,
            pos: position(BlockPos::containing(p.position())),
            hand: hand as u8,
            item: p.inventory.held(hand).item,
        },
    )
}

#[cold]
#[inline(never)]
pub(crate) fn use_entity(r: &mut Region, id: PlayerId, entity: i32, pos: Vec3, hand: Hand) -> bool {
    let clicked = PlayerId(entity);
    let target = abi::DataTarget {
        owner: handle(clicked),
        kind: if r.players.contains_key(&clicked) {
            abi::DATA_PLAYER
        } else {
            abi::DATA_ENTITY
        },
        ..Default::default()
    };
    dispatch(
        r,
        abi::UseEntity {
            header: header::<abi::UseEntity>(),
            player: handle(id),
            dimension: r.dim.index() as u64,
            pos: position(BlockPos::containing(pos)),
            entity,
            hand: hand as u8,
            item: r.players[&id].inventory.held(hand).item,
            target,
        },
    )
}

#[cold]
#[inline(never)]
pub(crate) fn sign_edit(
    r: &mut Region,
    id: PlayerId,
    pos: BlockPos,
    side: SignTextSlot,
    lines: &[String; 4],
) -> (bool, Option<[Component; 4]>) {
    let mut event = abi::SignEdit {
        header: header::<abi::SignEdit>(),
        player: handle(id),
        dimension: r.dim.index() as u64,
        pos: position(pos),
        side: side as u8,
        first: abi::Str::borrowed(&lines[0]),
        second: abi::Str::borrowed(&lines[1]),
        third: abi::Str::borrowed(&lines[2]),
        fourth: abi::Str::borrowed(&lines[3]),
    };
    let draft = scoped(r, |session, ctx, lease| {
        ctx.editing(abi::SIGN_EDIT, |ctx| unsafe {
            session.hooks.dispatch(&mut event, ctx, lease);
        })
    });
    let cancelled = event.header.flags & abi::CANCELLED != 0;
    (cancelled, draft.and_then(|draft| draft.lines))
}

/// 点了自定义动作，只告诉命名空间那个插件。 / A custom action was clicked; only the plugin it names hears.
pub(crate) fn custom_click(
    r: &mut Region,
    id: PlayerId,
    action: &mc_bamboo_protocol::packet::dialog::CustomClickAction,
) {
    let mut payload = Vec::new();
    if let Some(tag) = &action.payload {
        tag.write_network(&mut payload);
    }
    let space = action
        .id
        .split_once(':')
        .map_or("minecraft", |(space, _)| space);
    let mut event = abi::CustomClick {
        header: header::<abi::CustomClick>(),
        player: handle(id),
        id: abi::Str::borrowed(&action.id),
        payload: abi::Bytes::borrowed(&payload),
    };
    scoped(r, |session, ctx, lease| unsafe {
        let plugins = session.hooks.plugins();
        let to = |plugin: usize, _: &mut abi::CustomClick| plugins[plugin].id() == space;
        session.hooks.dispatch_to(to, &mut event, ctx, lease);
    });
}

pub(super) fn subject_event<E: Event>(
    local: &mut Option<Box<IslandPlugins>>,
    now: i64,
    player: &Player,
    event: E,
) -> bool {
    let Some(local) = local else { return false };
    dispatch_subject(local, now, player, event, None)
}

pub(super) fn dispatch_subject<E: Event>(
    local: &IslandPlugins,
    now: i64,
    player: &Player,
    event: E,
    amount: Option<block_events::Amount<'_>>,
) -> bool {
    dispatch_player(local, now, player, event, amount, None)
}
pub(super) fn dispatch_player<E: Event>(
    local: &IslandPlugins,
    now: i64,
    player: &Player,
    mut event: E,
    amount: Option<block_events::Amount<'_>>,
    damage: Option<combat::Fight<'_>>,
) -> bool {
    let listed = amount.is_some();
    let mut call = Call {
        local: Some(&local.bridge),
        access: Access::Subject(player, amount),
        now,
        chat: None,
        server: None,
        damage,
        stacks: None,
        effects: Vec::new(),
    };
    unsafe {
        let hooks = &local.session.hooks;
        if listed {
            hooks.dispatch_listed(&mut event, &mut call, local.lease.as_deref());
        } else {
            hooks.dispatch(&mut event, &mut call, local.lease.as_deref());
        }
    }
    local.bridge.append(call.effects);
    event.header().flags & abi::CANCELLED != 0
}

#[cold]
#[inline(never)]
pub(crate) fn mend(
    local: &IslandPlugins,
    player: &Player,
    orb: i32,
    slot: mc_bamboo_protocol::packet::play::EquipmentSlot,
    item: i32,
    experience: i32,
    repair: &mut i32,
) -> bool {
    let original = *repair;
    dispatch_subject(
        local,
        local.bridge.now(),
        player,
        abi::PlayerItemMend {
            header: header::<abi::PlayerItemMend>(),
            player: handle(player.id),
            orb: handle(PlayerId(orb)),
            item,
            slot: slot as u8,
            experience,
            original,
        },
        Some(block_events::Amount::new(repair, 0..=original)),
    )
}

#[cold]
#[inline(never)]
pub(crate) fn equipment_damage(
    local: &IslandPlugins,
    player: &Player,
    slot: u8,
    item: i32,
    original: i32,
    loss: &mut i32,
) -> bool {
    dispatch_subject(
        local,
        local.bridge.now(),
        player,
        abi::PlayerItemDamage {
            header: header::<abi::PlayerItemDamage>(),
            player: handle(player.id),
            item,
            hand: slot,
            original,
        },
        Some(block_events::Amount::new(loss, 0..=i32::MAX)),
    )
}

#[cold]
#[inline(never)]
pub(crate) fn equipment_break(local: &IslandPlugins, player: &Player, slot: u8, item: i32) {
    dispatch_subject(
        local,
        local.bridge.now(),
        player,
        abi::PlayerItemBreak {
            header: header::<abi::PlayerItemBreak>(),
            player: handle(player.id),
            item,
            hand: slot,
        },
        None,
    );
}

#[cold]
#[inline(never)]
pub(crate) fn hurt(
    parts: &mut crate::player_hurt::HurtParts<'_>,
    id: PlayerId,
    source: &mc_bamboo_blocks::entity::mob::DamageSource,
    amount: &mut f32,
) -> bool {
    let Some((p, local)) = parts.players.get(&id).zip(parts.plugins.as_deref()) else {
        return false;
    };
    let mut damage = combat::DamageEdit::new(&local.session, source, *amount, true);
    dispatch_player(
        local,
        *parts.now,
        p,
        abi::PlayerHurt {
            header: header::<abi::PlayerHurt>(),
            player: handle(id),
            damage_type: damage.info.damage_type,
            amount: *amount,
        },
        None,
        Some(combat::Fight::damage(&mut damage, &|| {
            entities::attacking_item(parts.players, parts.entities, source)
        })),
    ) || damage.apply(amount)
}

pub(super) fn location(dim: DimId, pos: Vec3) -> abi::Location {
    abi::Location {
        dimension: dim.index() as u64,
        x: pos.x,
        y: pos.y,
        z: pos.z,
    }
}

#[cold]
#[inline(never)]
pub(crate) fn player_move(
    local: &mut Option<Box<IslandPlugins>>,
    now: i64,
    p: &Player,
    to: Vec3,
    angles: (f32, f32),
    on_ground: bool,
) -> bool {
    let (yaw, pitch) = crate::movement::normalized_rotation(angles.0, angles.1);
    if p.position() == to && p.yaw == yaw && p.pitch == pitch {
        return false;
    }
    subject_event(
        local,
        now,
        p,
        abi::PlayerMove {
            header: header::<abi::PlayerMove>(),
            player: handle(p.id),
            from: location(p.dim, p.position()),
            to: location(p.dim, to),
            from_yaw: p.yaw,
            from_pitch: p.pitch,
            yaw,
            pitch,
            on_ground: u8::from(on_ground),
        },
    )
}

/// 骑手换格之前有没有插件要问。 / Whether any plugin is asked before riders change cells.
#[inline]
pub(crate) fn hears_steps(r: &Region) -> bool {
    r.hook_mask & STEPS != 0 || r.extended_hooks.contains(abi::REGION_CROSS)
}

/// 玩家自己走，或者被坐骑带着，从 `from` 到了另一格的 `to`。返回真表示不许去。
/// A player walked, or was carried by a mount, from `from` to `to` in another cell. True
/// refuses it.
#[cold]
#[inline(never)]
pub(crate) fn crossing(
    local: &mut Option<Box<IslandPlugins>>,
    now: i64,
    p: &Player,
    from: Vec3,
    to: Vec3,
    mask: mc_bamboo_plugin::HookMask,
) -> bool {
    let chunk = |at: Vec3| mc_bamboo_core::ChunkPos::containing(at.x, at.z);
    let new_chunk = chunk(from) != chunk(to);
    let from = location(p.dim, from);
    let to = location(p.dim, to);
    let player = handle(p.id);
    if mask & (1 << abi::MOVE_BLOCK) != 0
        && subject_event(
            local,
            now,
            p,
            abi::MoveBlock {
                header: header::<abi::MoveBlock>(),
                player,
                from,
                to,
            },
        )
    {
        return true;
    }
    mask & (1 << abi::MOVE_CHUNK) != 0
        && new_chunk
        && subject_event(
            local,
            now,
            p,
            abi::MoveChunk {
                header: header::<abi::MoveChunk>(),
                player,
                from,
                to,
            },
        )
}

#[cold]
#[inline(never)]
pub(crate) fn respawn(r: &mut Region, id: PlayerId) {
    let p = &r.players[&id];
    dispatch(
        r,
        abi::PlayerRespawn {
            header: header::<abi::PlayerRespawn>(),
            player: handle(id),
            location: location(p.dim, p.position()),
        },
    );
}

#[cold]
#[inline(never)]
pub(crate) fn change_mode(
    local: &mut Option<Box<IslandPlugins>>,
    now: i64,
    p: &Player,
    proposed: u8,
) -> bool {
    subject_event(
        local,
        now,
        p,
        abi::ChangeGameMode {
            header: header::<abi::ChangeGameMode>(),
            player: handle(p.id),
            previous: p.game_mode as u8,
            proposed,
        },
    )
}

pub(crate) fn set_food(
    mask: mc_bamboo_plugin::HookMask,
    local: &mut Option<Box<IslandPlugins>>,
    now: i64,
    player: &mut Player,
    level: i32,
    saturation: f32,
) -> bool {
    if mask & (1 << abi::FOOD_CHANGE) != 0 && food_change(local, now, player, level, saturation) {
        return false;
    }
    player.health.food.food_level = level;
    player.health.food.saturation = saturation;
    true
}

#[cold]
#[inline(never)]
fn food_change(
    local: &mut Option<Box<IslandPlugins>>,
    now: i64,
    p: &Player,
    proposed: i32,
    saturation: f32,
) -> bool {
    let prev = p.health.food;
    if prev.food_level == proposed && prev.saturation == saturation {
        return false;
    }
    subject_event(
        local,
        now,
        p,
        abi::FoodChange {
            header: header::<abi::FoodChange>(),
            player: handle(p.id),
            previous: prev.food_level,
            proposed,
            previous_saturation: prev.saturation,
            saturation,
        },
    )
}
#[cold]
#[inline(never)]
pub(crate) fn experience_change(
    local: &mut Option<Box<IslandPlugins>>,
    now: i64,
    p: &Player,
    next: crate::experience::Experience,
) -> bool {
    let prev = p.experience;
    if prev == next {
        return false;
    }
    subject_event(
        local,
        now,
        p,
        abi::ExperienceChange {
            header: header::<abi::ExperienceChange>(),
            player: handle(p.id),
            old_level: prev.level,
            old_progress: prev.progress,
            level: next.level,
            progress: next.progress,
            old_total: prev.total,
            total: next.total,
        },
    )
}

#[inline]
pub(crate) fn refuses_teleport(
    r: &mut Region,
    id: PlayerId,
    to_dim: DimId,
    to: Vec3,
    cause: u32,
) -> bool {
    hears_teleports(r) && teleport_events(r, id, to_dim, to, cause)
}

/// 传送之前有没有插件要问。 / Whether any plugin is asked before a teleport.
#[inline]
pub(crate) fn hears_teleports(r: &Region) -> bool {
    r.hook_mask & ((1 << abi::PLAYER_TELEPORT) | (1 << abi::CHANGE_DIMENSION)) != 0
        || r.extended_hooks.contains(abi::REGION_CROSS)
}

#[cold]
#[inline(never)]
fn teleport_events(r: &mut Region, id: PlayerId, to_dim: DimId, to: Vec3, cause: u32) -> bool {
    let Some(p) = r.players.get(&id) else {
        return false;
    };
    let from = location(p.dim, p.position());
    let to = location(to_dim, to);
    let player = handle(id);
    if r.hook_mask & (1 << abi::PLAYER_TELEPORT) != 0
        && subject_event(
            &mut r.plugins,
            r.global.time.0,
            p,
            abi::PlayerTeleport {
                header: header::<abi::PlayerTeleport>(),
                player,
                from,
                to,
                cause,
                ..Default::default()
            },
        )
    {
        return true;
    }
    if from.dimension == to.dimension {
        // 换维度拦不了区域，到了以后再报。
        // Regions cannot stop a dimension change; it is reported on arrival.
        let to = Vec3::new(to.x, to.y, to.z);
        return r.extended_hooks.contains(abi::REGION_CROSS)
            && r.players.get_mut(&id).is_some_and(|p| {
                let now = r.global.time.0;
                regions::refuses_region(&r.plugins, now, p, to, abi::CROSS_TELEPORT)
            });
    }
    r.hook_mask & (1 << abi::CHANGE_DIMENSION) != 0
        && subject_event(
            &mut r.plugins,
            r.global.time.0,
            p,
            abi::ChangeDimension {
                header: header::<abi::ChangeDimension>(),
                player,
                from,
                to,
            },
        )
}

#[cold]
#[inline(never)]
pub(crate) fn refuses_passenger_teleport(
    r: &mut Region,
    root: i32,
    shift: Vec3,
    cause: u32,
    depth: u8,
) -> bool {
    if depth > 64 {
        return false;
    }
    crate::riding::passengers(r, root).into_iter().any(|rider| {
        if rider >= mc_bamboo_blocks::entity::FIRST_ENTITY_ID {
            return refuses_passenger_teleport(r, rider, shift, cause, depth + 1);
        }
        let id = PlayerId(rider);
        let Some(pos) = r.players.get(&id).map(|player| player.position()) else {
            return false;
        };
        teleport_events(r, id, r.dim, pos.add(shift), cause)
    })
}

/// 收取生物时，桶改变的是实体和手持物，目标方块状态保持原值。
/// Capturing a mob changes the entity and held stack while leaving the cell unchanged.
#[cold]
#[inline(never)]
pub(crate) fn refuses_bucket_capture(
    r: &mut Region,
    id: PlayerId,
    entity: i32,
    request: &mc_bamboo_blocks::entity::mob::interact::MobInteractRequest,
) -> bool {
    use mc_bamboo_blocks::entity::mob::{MobType, bucketable, leash, sulfur_cube};
    use mc_bamboo_data::items;
    let item = request.held.item;
    if !matches!(item, items::WATER_BUCKET | items::BUCKET) {
        return false;
    }
    let Some(target) = r.entities.get(entity) else {
        return false;
    };
    let Some(mob) = target.kind.mob() else {
        return false;
    };
    if bucketable::bucket_item(mob.mob_type).is_none()
        || target.removed
        || mob.health <= 0.0
        || leash::leash_holder(mob) == Some(id.0)
    {
        return false;
    }
    let sulfur = mob.mob_type == MobType::SulfurCube;
    if sulfur != (item == items::BUCKET)
        || (sulfur
            && (mob.is_baby()
                || sulfur_cube::is_primed(&mob.sulfur_cube)
                || sulfur_cube::is_swallowable(&request.held)))
    {
        return false;
    }
    use mc_bamboo_blocks::entity::boat::is_mob_controlled;
    let now = r.global.time.0;
    if request.sneaking
        && !mob.is_baby()
        && leash::can_be_leashed(mob, is_mob_controlled(&r.entities, &target.passengers), now)
    {
        // 转移拴绳优先于装桶。 / A successful leash transfer consumes the interaction before capture.
        let area = leash::leashable_area(target.bounding_box().center());
        let mut transfers = false;
        r.entities
            .for_each_row_by_home_section(area, None, &mut |row| {
                if !transfers
                    && row.public.uid != entity
                    && leash::public_leash_holder(&row.public) == Some(id.0)
                {
                    let other = row.clone().into_entity();
                    transfers = leash::of(&other.kind).is_some_and(|leashed| {
                        leash::can_have_a_leash_attached_to(
                            leashed,
                            is_mob_controlled(&r.entities, &other.passengers),
                            other.position,
                            other.dimensions.1,
                            target.position,
                            target.dimensions.1,
                            now,
                        )
                    });
                }
            });
        if transfers {
            return false;
        }
    }
    let pos = target.block_position();
    let dimension = r.dim.index() as u64;
    let (allowed, effects) = super::with_block_dispatch(r, id, |mut w, listener| {
        let state = u64::from(w.block_state(pos).0);
        let allowed = listener.allows(
            &mut w,
            abi::BucketFill {
                header: header::<abi::BucketFill>(),
                player: handle(id),
                dimension,
                pos: position(pos),
                previous: state,
                proposed: state,
                item,
                hand: request.hand as u8,
            },
        );
        (allowed, w.into_effects())
    });
    crate::interaction::send_effects(r, None, &effects);
    !allowed
}

#[cold]
#[inline(never)]
pub(crate) fn toggle(
    local: &mut Option<Box<IslandPlugins>>,
    now: i64,
    p: &Player,
    toggle: u8,
    state: bool,
) -> bool {
    subject_event(
        local,
        now,
        p,
        abi::PlayerToggle {
            header: header::<abi::PlayerToggle>(),
            player: handle(p.id),
            toggle,
            state: u8::from(state),
        },
    )
}

#[cold]
#[inline(never)]
pub(crate) fn client_options(
    local: &mut Option<Box<IslandPlugins>>,
    now: i64,
    p: &Player,
    next: &mc_bamboo_protocol::packet::play::ClientInformation,
    hooks: &mc_bamboo_plugin::ExtendedHooks,
) {
    if hooks.contains(abi::CLIENT_OPTIONS) && p.client != *next {
        subject_event(
            local,
            now,
            p,
            abi::ClientOptions {
                header: header::<abi::ClientOptions>(),
                player: handle(p.id),
                language: abi::Str::borrowed(&next.language),
                view_distance: i32::from(next.view_distance),
                chat_visibility: next.chat_visibility as u8,
                chat_colors: u8::from(next.chat_colors),
                model_customisation: next.model_customisation,
                main_hand: next.main_hand as u8,
                text_filtering: u8::from(next.text_filtering_enabled),
                allows_listing: u8::from(next.allows_listing),
                particle_status: next.particle_status as u8,
            },
        );
    }
    if hooks.contains(abi::PLAYER_CHANGED_MAIN_HAND) && p.client.main_hand != next.main_hand {
        subject_event(
            local,
            now,
            p,
            abi::PlayerChangedMainHand {
                header: header::<abi::PlayerChangedMainHand>(),
                player: handle(p.id),
                previous: p.client.main_hand as u8,
                current: next.main_hand as u8,
            },
        );
    }
    if hooks.contains(abi::LOCALE_CHANGE) && p.client.language != next.language {
        subject_event(
            local,
            now,
            p,
            abi::LocaleChange {
                header: header::<abi::LocaleChange>(),
                player: handle(p.id),
                previous: abi::Str::borrowed(&p.client.language),
                language: abi::Str::borrowed(&next.language),
            },
        );
    }
}

#[cold]
#[inline(never)]
pub(crate) fn resource_pack_status(
    r: &mut Region,
    id: PlayerId,
    pack: uuid::Uuid,
    action: mc_bamboo_protocol::packet::configuration::ResourcePackAction,
) {
    let Some(p) = r.players.get(&id) else { return };
    let (high, low) = pack.as_u64_pair();
    subject_event(
        &mut r.plugins,
        r.global.time.0,
        p,
        abi::ResourcePackStatus {
            header: header::<abi::ResourcePackStatus>(),
            player: handle(id),
            pack: abi::Uuid { high, low },
            action: action as u8,
        },
    );
}

#[cold]
#[inline(never)]
pub(crate) fn player_input(
    local: &mut Option<Box<IslandPlugins>>,
    now: i64,
    p: &Player,
    flags: u8,
) {
    let previous = p.sync.last_input_flags & 0x7f;
    let flags = flags & 0x7f;
    if previous != flags {
        subject_event(
            local,
            now,
            p,
            abi::PlayerInput {
                header: header::<abi::PlayerInput>(),
                player: handle(p.id),
                previous,
                flags,
            },
        );
    }
}

#[cold]
#[inline(never)]
pub(crate) fn player_jump(
    local: &mut Option<Box<IslandPlugins>>,
    now: i64,
    p: &Player,
    to: Vec3,
) -> bool {
    subject_event(
        local,
        now,
        p,
        abi::PlayerJump {
            header: header::<abi::PlayerJump>(),
            player: handle(p.id),
            from: location(p.dim, p.position()),
            to: location(p.dim, to),
        },
    )
}

#[cold]
#[inline(never)]
pub(crate) fn refuses_criterion(
    local: &mut Option<Box<IslandPlugins>>,
    now: i64,
    p: &Player,
    key: &str,
    name: &str,
) -> bool {
    subject_event(
        local,
        now,
        p,
        abi::AdvancementCriterion {
            header: header::<abi::AdvancementCriterion>(),
            player: handle(p.id),
            advancement: abi::Str::borrowed(key),
            criterion: abi::Str::borrowed(name),
        },
    )
}

#[cold]
#[inline(never)]
pub(crate) fn advancement_done(
    local: &mut Option<Box<IslandPlugins>>,
    now: i64,
    p: &Player,
    key: &str,
) {
    subject_event(
        local,
        now,
        p,
        abi::AdvancementDone {
            header: header::<abi::AdvancementDone>(),
            player: handle(p.id),
            advancement: abi::Str::borrowed(key),
        },
    );
}

#[cold]
#[inline(never)]
pub(crate) fn refuses_cooldown(
    local: &mut Option<Box<IslandPlugins>>,
    now: i64,
    p: &Player,
    item: i32,
    ticks: i32,
    group: &str,
) -> bool {
    subject_event(
        local,
        now,
        p,
        abi::PlayerItemCooldown {
            header: header::<abi::PlayerItemCooldown>(),
            player: handle(p.id),
            item,
            ticks,
            group: abi::Str::borrowed(group),
        },
    )
}

#[cold]
pub(crate) fn refuses_riptide(r: &mut Region, id: PlayerId, hand: Hand, strength: f32) -> bool {
    subject_event(
        &mut r.plugins,
        r.global.time.0,
        &r.players[&id],
        abi::PlayerRiptide {
            header: header::<abi::PlayerRiptide>(),
            player: handle(id),
            hand: hand as u8,
            strength,
        },
    )
}
#[cold]
pub(crate) fn refuses_boost(r: &mut Region, id: PlayerId, hand: Hand, count: i32) -> bool {
    subject_event(
        &mut r.plugins,
        r.global.time.0,
        &r.players[&id],
        abi::PlayerElytraBoost {
            header: header::<abi::PlayerElytraBoost>(),
            player: handle(id),
            hand: hand as u8,
            count,
        },
    )
}
#[cold]
pub(crate) fn armor_changed(
    local: &mut Option<Box<IslandPlugins>>,
    now: i64,
    p: &Player,
    slot: mc_bamboo_protocol::packet::play::EquipmentSlot,
    previous: i32,
    current: i32,
) {
    subject_event(
        local,
        now,
        p,
        abi::PlayerArmorChange {
            header: header::<abi::PlayerArmorChange>(),
            player: handle(p.id),
            slot: slot as u8,
            previous,
            current,
        },
    );
}
#[cold]
pub(crate) fn refuses_spawn(
    local: &mut Option<Box<IslandPlugins>>,
    now: i64,
    p: &Player,
    spawn: crate::world_state::RespawnData,
    cause: u8,
    forced: bool,
) -> bool {
    subject_event(
        local,
        now,
        p,
        abi::PlayerSetSpawn {
            header: header::<abi::PlayerSetSpawn>(),
            player: handle(p.id),
            dimension: spawn.dim.index() as u64,
            pos: position(spawn.pos),
            yaw: spawn.yaw,
            pitch: spawn.pitch,
            cause,
            forced: u8::from(forced),
        },
    )
}

#[cold]
pub(crate) fn stopped_using(
    local: &mut Option<Box<IslandPlugins>>,
    now: i64,
    p: &Player,
    hand: Hand,
    item_id: i32,
    ticks: i32,
) {
    subject_event(
        local,
        now,
        p,
        abi::PlayerStopUsingItem {
            header: header::<abi::PlayerStopUsingItem>(),
            player: handle(p.id),
            hand: hand as u8,
            item_id,
            ticks,
        },
    );
}
