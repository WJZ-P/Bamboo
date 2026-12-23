use super::*;
use mc_bamboo_blocks::entity::{Entity, EntityPublic, KindPublic, hooks::Subject, mob::MobType};
use mc_bamboo_core::Vec3;
use mc_bamboo_protocol::packet::play::GameMode;

pub(super) fn valid_position(
    r: &Region,
    location: abi::Location,
    whole: bool,
) -> Result<Vec3, Status> {
    let p = Vec3::new(location.x, location.y, location.z);
    if !(-30_000_000.0..30_000_000.0).contains(&p.x)
        || !(-30_000_000.0..30_000_000.0).contains(&p.z)
        || !(-20_000_000.0..20_000_000.0).contains(&p.y)
    {
        return Err(fail!(INVALID, "position {p:?} is outside the world"));
    }
    let pos = BlockPos::containing(p);
    if location.dimension != r.dim.index() as u64
        || !whole && !owns(r, pos)
        || !r.chunks.is_loaded(pos.chunk())
    {
        return Err(Status::NOT_OWNED);
    }
    Ok(p)
}
fn owns(r: &Region, pos: BlockPos) -> bool {
    r.plugins
        .as_ref()
        .and_then(|local| local.owner.as_ref())
        .is_none_or(|owner| owner.owns(pos))
}
fn owned(r: &Region, id: i32) -> Result<&EntityPublic, Status> {
    r.entities
        .public_at(id)
        .filter(|p| !p.removed && owns(r, BlockPos::containing(p.position)))
        .ok_or(Status::NOT_OWNED)
}
impl Call<'_, '_> {
    pub(super) fn region(&mut self) -> Result<&mut Region, Status> {
        match &mut self.access {
            Access::Island(r) => Ok(r),
            Access::World(world) => Ok(world.here_mut()),
            Access::Global(_) => Err(Status::NOT_OWNED),
            _ => Err(Status::UNAVAILABLE),
        }
    }
    pub(super) fn entity_owner(&mut self, entity: Handle) -> Result<(&mut Region, i32), Status> {
        let id = player_id(entity).ok_or(Status::NOT_OWNED)?.0;
        match &mut self.access {
            Access::World(world) => {
                let region = world.holder_mut(crate::command::select::Target::World(id));
                region
                    .entities
                    .public_at(id)
                    .filter(|p| !p.removed)
                    .ok_or(Status::NOT_OWNED)?;
                Ok((region, id))
            }
            Access::Island(region) => {
                owned(region, id)?;
                Ok((region, id))
            }
            Access::Global(_) => Err(Status::NOT_OWNED),
            _ => Err(Status::UNAVAILABLE),
        }
    }
    pub(super) fn entity_snapshot(&mut self, entity: Handle) -> Result<Entity, Status> {
        let (r, id) = self.entity_owner(entity)?;
        r.entities.get(id).ok_or(Status::NOT_OWNED)
    }
    pub(super) fn mutate_entity<T>(
        &mut self,
        entity: Handle,
        change: impl FnOnce(&mut Entity) -> Result<T, Status>,
    ) -> Result<T, Status> {
        let (r, uid) = self.entity_owner(entity)?;
        let chunk = owned(r, uid)?.chunk_position();
        let value = r
            .entities
            .with_mut(uid, change)
            .ok_or(Status::NOT_OWNED)??;
        r.dirty.mark_entities(chunk);
        Ok(value)
    }
    pub(super) fn subject_by_handle(
        &mut self,
        entity: Handle,
    ) -> Result<abi::EntitySubject, Status> {
        if let Access::Entity(s) = self.access {
            return (s.entity == entity).then_some(s).ok_or(Status::UNAVAILABLE);
        }
        let (r, id) = self.entity_owner(entity)?;
        Ok(entity_events::subject(
            r.dim,
            Subject::published(r.entities.public_at(id).ok_or(Status::NOT_OWNED)?),
        ))
    }
}
pub(super) fn block_world<T>(r: &mut Region, work: impl FnOnce(&mut BlockWorld<'_>) -> T) -> T {
    let (mut level, ticks) = r.block_level();
    let mut world = BlockWorld::new(&mut level, ticks);
    let value = world.blamed(super::block_log::PLUGIN, work);
    let effects = world.into_effects();
    crate::interaction::send_effects(r, None, &effects);
    value
}

/// 会打人、目标记在 `Mob.target` 里的生物。大脑驱动的把目标记在记忆里，末影龙按阶段来，不打人的
/// 设了也没用，都不收，免得插件以为设上了。
/// Mobs that attack and keep their target in `Mob.target`. Brain-driven ones use memories, the
/// dragon follows its phases and peaceful ones would ignore it; all are refused rather than
/// silently accepted.
fn hunts(kind: MobType) -> bool {
    matches!(
        kind,
        MobType::Fox
            | MobType::Wolf
            | MobType::PolarBear
            | MobType::Panda
            | MobType::Ocelot
            | MobType::Cat
            | MobType::Zombie
            | MobType::Husk
            | MobType::ZombieVillager
            | MobType::Drowned
            | MobType::ZombifiedPiglin
            | MobType::Skeleton
            | MobType::Stray
            | MobType::Bogged
            | MobType::Parched
            | MobType::WitherSkeleton
            | MobType::Slime
            | MobType::MagmaCube
            | MobType::Witch
            | MobType::Pillager
            | MobType::Vindicator
            | MobType::Evoker
            | MobType::Illusioner
            | MobType::Ravager
            | MobType::Vex
            | MobType::Creeper
            | MobType::Spider
            | MobType::CaveSpider
            | MobType::Enderman
            | MobType::Silverfish
            | MobType::Endermite
            | MobType::Phantom
            | MobType::Guardian
            | MobType::ElderGuardian
            | MobType::Shulker
            | MobType::Blaze
            | MobType::Ghast
            | MobType::Wither
            | MobType::Dolphin
            | MobType::Llama
            | MobType::TraderLlama
            | MobType::Bee
            | MobType::IronGolem
            | MobType::SnowGolem
    )
}

/// 用目标选择器的生物和它现在的目标（官方 `Mob.target`）。
/// A goal-driven mob and its current target, the official `Mob.target`.
fn hunter(r: &Region, id: i32) -> Result<(&EntityPublic, Option<i32>), Status> {
    let actor = owned(r, id)?;
    let KindPublic::Mob(mob) = &actor.kind else {
        return Err(Status::UNAVAILABLE);
    };
    if !hunts(mob.mob_type) {
        return Err(Status::UNAVAILABLE);
    }
    if !mob.is_alive() {
        return Err(Status::NOT_FOUND);
    }
    Ok((actor, mob.target))
}

fn live_target(r: &Region, actor: &EntityPublic, id: i32) -> Result<abi::AttackTarget, Status> {
    if actor.uid == id {
        return Err(Status::INVALID);
    }
    let board = &r.global.scoreboard;
    let team = board.entity_team_index(&actor.uuid);
    let (kind, uuid) = if let Some(player) = r.players.get(&PlayerId(id)) {
        if r.plugins
            .as_ref()
            .and_then(|p| p.owner.as_ref())
            .is_some_and(|o| !o.players.contains(&player.id))
            || !owns(r, BlockPos::containing(player.position()))
        {
            return Err(Status::NOT_OWNED);
        }
        if !r.links.is_open(player.id) || player.dead || player.health.is_dead_or_dying() {
            return Err(Status::NOT_FOUND);
        }
        if r.global.difficulty as i32 == 0
            || matches!(player.game_mode, GameMode::Creative | GameMode::Spectator)
            || team.is_some_and(|t| board.team_index_of(&player.name) == Some(t))
        {
            return Err(Status::INVALID);
        }
        (abi::ATTACK_TARGET_PLAYER, player.uuid)
    } else {
        let row = owned(r, id)?;
        let KindPublic::Mob(mob) = &row.kind else {
            return Err(Status::INVALID);
        };
        if !mob.is_alive() {
            return Err(Status::NOT_FOUND);
        }
        if mob.invulnerable
            || matches!(mob.mob_type, MobType::ArmorStand | MobType::Mannequin)
            || team.is_some_and(|t| board.entity_team_index(&row.uuid) == Some(t))
        {
            return Err(Status::INVALID);
        }
        (abi::ATTACK_TARGET_MOB, uuid::Uuid::from_bytes(row.uuid))
    };
    let (high, low) = uuid.as_u64_pair();
    Ok(abi::AttackTarget {
        entity: handle(PlayerId(id)),
        uuid: abi::Uuid { high, low },
        kind,
    })
}

pub(super) fn current_target(r: &Region, id: i32) -> Result<abi::AttackTarget, Status> {
    let (actor, Some(target)) = hunter(r, id)? else {
        return Ok(abi::AttackTarget::default());
    };
    // A goal can retain a stale UID until its next AI tick. Never return a
    // handle to an absent/dead target, nor edit AI from this read-only query.
    if !r.players.contains_key(&PlayerId(target)) && r.entities.public_at(target).is_none() {
        return Ok(abi::AttackTarget::default());
    }
    match live_target(r, actor, target) {
        Err(Status::INVALID | Status::NOT_FOUND) => Ok(abi::AttackTarget::default()),
        result => result,
    }
}

pub(super) fn change_target(
    r: &mut Region,
    id: i32,
    next: Option<abi::Uuid>,
) -> Result<(), Status> {
    let (actor, previous) = hunter(r, id)?;
    let proposed = if let Some(request) = next {
        let uuid = uuid::Uuid::from_u64_pair(request.high, request.low);
        let uid = r.entities.registered_uid(uuid.as_bytes()).ok_or_else(|| {
            if r.entities.registered_elsewhere(uuid.as_bytes()) {
                Status::NOT_OWNED
            } else {
                Status::NOT_FOUND
            }
        })?;
        let target = live_target(r, actor, uid)?;
        if (target.uuid.high, target.uuid.low) != (request.high, request.low) {
            return Err(Status::NOT_OWNED);
        }
        Some(uid)
    } else {
        None
    };
    if previous == proposed {
        return Ok(());
    }
    // EntityStore::edit installs the actor and TARGET mask. A nested listener
    // receives Access::Entity (snapshot only), never the borrowed island.
    r.entities
        .with_mut(id, |entity| {
            let mob = entity.kind.mob_mut().ok_or(Status::UNAVAILABLE)?;
            if mob.dead || mob.is_dead_or_dying() {
                return Err(Status::NOT_FOUND);
            }
            if !mob.set_attack_target(proposed) {
                return Err(Status::REFUSED);
            }
            Ok(())
        })
        .ok_or(Status::NOT_OWNED)?
}
