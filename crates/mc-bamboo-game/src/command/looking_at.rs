//! 玩家谓词 `looking_at` 的射线，官方 `PlayerPredicate.matches` 里那一段。
//!
//! 从眼睛沿视线打 100 格：`ProjectileUtil.getEntityHitResult(level, player, from, to,
//! AABB(from, to).inflate(1), e -> !e.isSpectator(), 0)` 找最近的实体（`AABB.clip` 严格
//! 小于才替换，盒子里的起点不算命中），再要求 `LivingEntity.hasLineOfSight`：
//! 眼睛到目标眼睛不超过 128 格，`COLLIDER` 方块射线（不看流体）什么也没碰到。
//!
//! The ray of the `looking_at` player predicate, the part of official
//! `PlayerPredicate.matches`. A 100-block ray from the eyes finds the nearest entity
//! through `ProjectileUtil.getEntityHitResult(level, player, from, to,
//! AABB(from, to).inflate(1), e -> !e.isSpectator(), 0)` (`AABB.clip`, replaced only
//! when strictly nearer, a start inside the box is no hit), and then
//! `LivingEntity.hasLineOfSight` must hold: at most 128 blocks from eye to eye and a
//! `COLLIDER` block ray, ignoring fluids, that hits nothing.

use mc_bamboo_blocks::{
    BlockState, CollisionContext, EntityContext, PistonMoving, ShulkerBoxEntity,
    entity::arrow::clip_entity, shape,
};
use mc_bamboo_core::{Aabb, BlockPos, Vec3};
use mc_bamboo_protocol::packet::play::GameMode;

use crate::{
    command::{command_world::Sight, select::Target},
    inbound::PlayerId,
    player::Player,
    region::Region,
};

/// 官方 `PlayerPredicate.LOOKING_AT_RANGE`。
const RANGE: f64 = 100.0;

/// `hasLineOfSight` 的最远距离。
///
/// The farthest distance `hasLineOfSight` accepts.
const SIGHT_RANGE: f64 = 128.0;

/// 玩家此刻看着、并且看得见的实体；没有就是 `None`。玩家不在时也是 `None`。
///
/// The entity the player is looking at and can see, or `None`; also `None` when the
/// player is gone.
pub(crate) fn target<'a>(sight: impl Into<Sight<'a>>, id: PlayerId) -> Option<Target> {
    let sight = sight.into();
    let (from, to) = Ray::of(sight.hat.players.get(&id)?).ends();
    let near = sight.grounds.near(
        sight.dim,
        BlockPos::containing(from),
        BlockPos::containing(to),
    );
    // 视线两头都没加载时只看得到玩家。
    // With nothing loaded along the ray only players can be seen.
    let grounds = if near.is_empty() {
        vec![sight.hat]
    } else {
        near
    };
    let scenes: Vec<Scene<'_>> = grounds
        .into_iter()
        .map(|ground| Scene {
            players: &sight.hat.players,
            ..Scene::from(ground)
        })
        .collect();
    seen_by(&scenes, id)
}

/// 玩家的视线：从眼睛出去 [`RANGE`] 格。 / A player's ray, [`RANGE`] blocks from the eyes.
struct Ray {
    from: Vec3,
    to: Vec3,
}

impl Ray {
    fn of(player: &Player) -> Self {
        let from = player
            .position()
            .add(Vec3::new(0.0, player.eye_height(), 0.0));
        let look = Vec3::view_vector(player.head_yaw, player.pitch);
        let to = from.add(Vec3::new(look.x * RANGE, look.y * RANGE, look.z * RANGE));
        Self { from, to }
    }

    fn ends(&self) -> (Vec3, Vec3) {
        (self.from, self.to)
    }
}

/// 视线扫过的几块地合在一起看：最近的实体，而且哪块地上的方块都没挡住它。
///
/// The grounds a ray crosses seen as one: the nearest entity, with no block of any ground in
/// the way.
fn seen_by(scenes: &[Scene<'_>], id: PlayerId) -> Option<Target> {
    let first = scenes.first()?;
    let (from, to) = Ray::of(first.players.get(&id)?).ends();
    let context = collision_context(first, id)?;
    let (hit, scene) = scenes
        .iter()
        .filter_map(|scene| Some((nearest_hit(scene, id, from, to)?, scene)))
        .min_by(|((_, a), _), ((_, b), _)| a.total_cmp(b))
        .map(|((hit, _), scene)| (hit, scene))?;
    let eye = eye_of(scene, hit)?;
    // `hasLineOfSight` 从 `(getX(), getEyeY(), getZ())` 出发，就是射线的起点。
    // `hasLineOfSight` starts at `(getX(), getEyeY(), getZ())`, the ray's own start.
    scenes
        .iter()
        .all(|scene| sees(scene, from, eye, context))
        .then_some(hit)
}

/// 命令与掉落共用的射线输入。掉落时整个岛已经分借。
/// Inputs to the same ray for commands and drops, when the region is borrowed in parts.
pub(crate) struct Scene<'a> {
    pub(crate) chunks: &'a mc_bamboo_world::store::ChunkStore,
    pub(crate) block_entities: &'a mc_bamboo_blocks::BlockEntities,
    pub(crate) entities: &'a mc_bamboo_blocks::entity::Entities,
    pub(crate) players: &'a crate::player::PlayerMap,
}

impl<'a> From<&'a Region> for Scene<'a> {
    fn from(region: &'a Region) -> Self {
        Self {
            chunks: &region.chunks,
            block_entities: &region.block_entities,
            entities: &region.entities,
            players: &region.players,
        }
    }
}

impl Scene<'_> {
    pub(crate) fn target(&self, id: PlayerId) -> Option<Target> {
        seen_by(std::slice::from_ref(self), id)
    }
}

/// 目标的眼睛位置。 / Eye position of the target.
fn eye_of(region: &Scene<'_>, target: Target) -> Option<Vec3> {
    let (position, eye_height) = match target {
        Target::Player(id) => {
            let player = region.players.get(&id)?;
            (player.position(), player.eye_height())
        }
        Target::World(uid) => {
            let row = region
                .entities
                .row_of(uid)
                .and_then(|slot| region.entities.row_at(slot))?;
            let eye = if let mc_bamboo_blocks::entity::KindState::Mob(mob) = &row.state.kind {
                mob.eye_height
            } else {
                let dims = row.public.kind.dimensions();
                let facts = usize::try_from(row.public.kind.entity_type())
                    .ok()
                    .and_then(|index| mc_bamboo_data::entity_types::FACTS.get(index));
                match facts {
                    Some(facts) if (facts.width, facts.height) == dims => facts.eye_height,
                    _ => dims.1 * 0.85_f32,
                }
            };
            (row.public.position, f64::from(eye))
        }
    };
    Some(Vec3::new(position.x, position.y + eye_height, position.z))
}

/// 玩家的 `CollisionContext.of(entity)`。
///
/// The player's `CollisionContext.of(entity)`.
fn collision_context(region: &Scene<'_>, id: PlayerId) -> Option<CollisionContext> {
    let player = region.players.get(&id)?;
    Some(CollisionContext::Entity(EntityContext {
        fall_distance: player.motion.fall_distance,
        bottom: player.position().y,
        falling_block: false,
        descending: player.sync.is_crouching(),
        placement: false,
        powder_snow_walkable: false,
        stands_on_lava: false,
    }))
}

/// `getEntityHitResult`：搜索盒里除自己以外、不是旁观者的实体，`AABB.clip` 最近的一个。
///
/// `getEntityHitResult`: among the non-spectator entities other than the player inside
/// the search box, the nearest `AABB.clip`.
fn nearest_hit(region: &Scene<'_>, id: PlayerId, from: Vec3, to: Vec3) -> Option<(Target, f64)> {
    let area = Aabb::new(
        from.x.min(to.x),
        from.y.min(to.y),
        from.z.min(to.z),
        from.x.max(to.x),
        from.y.max(to.y),
        from.z.max(to.z),
    )
    .inflated(1.0);
    let mut nearest = f64::MAX;
    let mut found = None;
    let mut consider = |target: Target, bounds: Aabb| {
        if !bounds.intersects(area) {
            return;
        }
        if let Some(point) = clip_entity(bounds, from, to) {
            let distance = from.distance_to_sqr(point);
            if distance < nearest {
                nearest = distance;
                found = Some(target);
            }
        }
    };
    for other in region.players.values() {
        if other.id == id || other.id.0 == 0 || other.game_mode == GameMode::Spectator {
            continue;
        }
        consider(Target::Player(other.id), other.bounding_box());
    }
    region
        .entities
        .for_each_row_by_home_section(area, None, &mut |row| {
            if !row.public.removed {
                consider(Target::World(row.public.uid), row.public.bounding_box());
            }
        });
    found.map(|target| (target, nearest))
}

/// `LivingEntity.hasLineOfSight(target, COLLIDER, NONE, target.getEyeY())`。
fn sees(region: &Scene<'_>, from: Vec3, to: Vec3, context: CollisionContext) -> bool {
    if to.distance_to_sqr(from).sqrt() > SIGHT_RANGE {
        return false;
    }
    mc_bamboo_blocks::world::traverse_blocks(from, to, |pos| {
        clip_at(region, from, to, pos, context)
    })
    .is_none()
}

/// Shared block-shape test. The caller must check visibility before reading the block.
pub(crate) fn clip_at(
    region: &Scene<'_>,
    from: Vec3,
    to: Vec3,
    pos: BlockPos,
    context: CollisionContext,
) -> Option<mc_bamboo_blocks::BlockHit> {
    let state = region.chunks.block(pos).map_or(BlockState::AIR, BlockState);
    let piston = region
        .block_entities
        .get::<PistonMoving>(pos)
        .map(PistonMoving::collision_shape);
    let shulker = region
        .block_entities
        .get::<ShulkerBoxEntity>(pos)
        .map(|entity| entity.bounding_box(state));
    let boxes = shape::block_collision_boxes(state, pos, context, piston.as_deref(), shulker);
    shape::clip(&boxes, from, to, pos)
}

#[cfg(test)]
mod tests {
    use mc_bamboo_world::flat;

    use crate::command::{predicate_view, tests::world_with};

    use super::*;

    fn looks_at_cow(region: &mut Region, id: PlayerId) -> bool {
        let tag = mc_bamboo_nbt::parse_snbt(
            r#"{type:"entity_properties",entity:"this",predicate:{"type_specific/player":{looking_at:{entity_type:"cow"}}}}"#,
        )
        .expect("valid SNBT");
        let origin = region.players[&id].position();
        predicate_view::test(region, origin, Some(Target::Player(id)), &tag)
            .is_ok_and(|passed| passed)
    }

    #[test]
    fn the_ray_finds_a_visible_cow_and_stops_at_blocks() {
        let (_, mut region, id) = world_with("Kitten", 2);
        let y = f64::from(flat::surface_y() + 1);
        let cow = region
            .entities
            .spawn(mc_bamboo_blocks::entity::Entity::cow(Vec3::new(
                8.5, y, 14.5,
            )));
        {
            let player = region.players.get_mut(&id).expect("player");
            player.head_yaw = 0.0;
            // 眼睛（1.62）比牛（1.4）高，往下看一点才扫得到。
            // The eyes (1.62) are above the cow (1.4), so look slightly down.
            player.pitch = 5.0;
        }
        assert_eq!(target(&region, id), Some(Target::World(cow)));
        assert!(
            looks_at_cow(&mut region, id),
            "yaw 0 looks along +z at the cow"
        );

        region.players.get_mut(&id).expect("player").head_yaw = 180.0;
        assert!(!looks_at_cow(&mut region, id), "looking away sees nothing");

        region.players.get_mut(&id).expect("player").head_yaw = 0.0;
        let eye_row = flat::surface_y() + 2;
        for z in 10..12 {
            for dy in 0..2 {
                region.chunks.set_block(
                    BlockPos::new(8, eye_row - 1 + dy, z),
                    mc_bamboo_data::blocks::STONE,
                );
            }
        }
        assert!(
            !looks_at_cow(&mut region, id),
            "a wall between the eyes blocks the line of sight"
        );
    }
}
