//! 箭「离开主人」的对拍：`Projectile.isOutsideOwnerCollisionRange` 看主人的根载具连同它身上
//! 全部乘客。猪坐在船上射箭，箭的范围碰到船、碰不到猪；对照题猪不坐船。官方侧场景见
//! `MobOracle.playArrowLeftOwner`；只 tick 箭，比每刻的 `leftOwner` 和位置。
//!
//! Oracle replays for an arrow leaving its owner: `Projectile.isOutsideOwnerCollisionRange`
//! checks the owner's root vehicle and every passenger on it. A pig in a boat owns the arrow,
//! whose range touches the boat but not the pig; the control case has no boat. The reference
//! scene is `MobOracle.playArrowLeftOwner`; only the arrow ticks, and `leftOwner` and the
//! position are compared per tick.

use super::*;

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct ArrowLeftOwnerCase {
    name: String,
    riding: bool,
    /// `刻:leftOwner@x,y,z`。 / `tick:leftOwner@x,y,z`.
    frames: Vec<String>,
}

impl Report {
    /// 船（可选）、坐在上面的猪和猪射出的一支慢箭；只 tick 箭 6 刻。
    ///
    /// An optional boat, a pig sitting in it and a slow arrow the pig owns; only the
    /// arrow ticks, for 6 ticks.
    pub(super) fn replay_arrow_left_owner(&mut self, case: &ArrowLeftOwnerCase) {
        use mc_bamboo_blocks::{
            BlockTicks, World,
            entity::{Entity, EntityKind, JavaRandom, mob::MobType},
        };
        use mc_bamboo_data::registries::entity_type as ids;

        self.cases += 1;
        let name = case.name.as_str();
        let boat = name.ends_with("_boat");
        let mut level = super::arrow_deflect::projectile_level(1 << 24);
        for x in -4..=6 {
            for z in -4..=4 {
                level.blocks.insert(
                    BlockPos::new(x, 63, z),
                    BlockState(mc_bamboo_data::blocks::STONE),
                );
            }
        }
        let mut ticks = BlockTicks::default();
        ticks.set_time(1000);
        let (pig, arrow) = {
            let mut world = World::new(&mut level, &mut ticks);
            let vehicle = boat.then(|| {
                world.spawn_entity(Entity::boat(ids::OAK_BOAT, Vec3::new(0.5, 64.0, 0.5)))
            });
            let pig =
                world.spawn_entity(Entity::by_mob_type(MobType::Pig, Vec3::new(0.5, 64.0, 0.5)));
            world.with_entity_mut(pig, &mut |e| {
                if let Some(state) = e.kind.mob_mut() {
                    state.no_ai = true;
                }
            });
            if let Some(vehicle) = vehicle {
                world.start_riding(pig, vehicle);
            }
            world.with_entity_mut(pig, &mut |e| e.position = Vec3::new(0.5, 64.2, 0.5));
            let pig_uuid = world.entity(pig).map(|e| e.uuid);
            let mut entity = Entity::arrow(Vec3::new(2.3, 65.0, 0.5));
            entity.delta = Vec3::new(0.05, 0.2, 0.0);
            if let EntityKind::Arrow(data) = &mut entity.kind {
                data.owner = Some(pig);
                data.owner_uuid = pig_uuid;
            }
            let arrow = world.spawn_entity(entity);
            world.with_entity_mut(arrow, &mut |e| {
                e.random = JavaRandom::new(11);
                e.y_rot = 0.0;
                if let EntityKind::Arrow(data) = &mut e.kind {
                    data.pitch = 0.0;
                }
            });
            let _ = world.drain_effects();
            (pig, arrow)
        };
        let mut frames = Vec::new();
        for tick in 1..=6 {
            ticks.set_time(1000 + tick);
            let mut world = World::new(&mut level, &mut ticks);
            let kept = world.tick_one_entity_kept(arrow);
            let _ = world.drain_effects();
            let Some(kept) = kept else {
                break;
            };
            let left = matches!(&kept.kind, EntityKind::Arrow(data) if data.left_owner);
            frames.push(format!(
                "{tick}:{left}@{},{},{}",
                egg::SpawnEggDataCase::java_double(kept.position.x),
                egg::SpawnEggDataCase::java_double(kept.position.y),
                egg::SpawnEggDataCase::java_double(kept.position.z),
            ));
        }
        let riding = level.entities.get(pig).is_some_and(|e| e.vehicle.is_some());
        self.steps += 1;
        if riding != case.riding {
            self.mismatch(format!(
                "{name} riding: official {}, bamboo {riding}",
                case.riding
            ));
        }
        self.steps += 1;
        if frames != case.frames {
            self.mismatch(format!(
                "{name} frames: official {:?}, bamboo {frames:?}",
                case.frames
            ));
        }
    }
}
