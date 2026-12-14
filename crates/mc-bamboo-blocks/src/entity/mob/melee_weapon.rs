//! 生物普通近战中主手武器的命中和穿刺后效果。
//! Held weapon hit and post-piercing effects for ordinary mob melee.

use mc_bamboo_core::{Aabb, BlockPos, Vec3};
use mc_bamboo_data::{items, registries::attribute};
use mc_bamboo_protocol::{item::ItemStack, packet::play::EquipmentSlot};

use super::{Mob, living};
use crate::{
    World,
    entity::{
        Entity, KindPublic,
        arrow::enchantment_level,
        ctx::{BlockView, EntityCtx},
        post_attack::Victim,
    },
};

/// 重锤冲击的半径。 / Mace impact radius.
pub const RADIUS: f64 = 3.5;

/// 重锤下砸的分段基础加伤。 / Base smash bonus from fall distance.
pub fn smash_damage(fall: f64) -> f64 {
    if fall <= 3.0 {
        4.0 * fall
    } else if fall <= 8.0 {
        12.0 + 2.0 * (fall - 3.0)
    } else {
        22.0 + fall - 8.0
    }
}

/// 包含致密附魔的武器加伤。 / Weapon bonus including Density.
pub fn damage_bonus(held: &ItemStack, fall: f64, level_random: &mut dyn FnMut() -> f32) -> f32 {
    if held.item != items::MACE || fall <= 1.5 {
        return 0.0;
    }
    let density = crate::enchantment::attack::smash_damage_per_fallen_block(
        held,
        None,
        super::DamageKind::Mace,
        level_random,
    );
    (smash_damage(fall) + f64::from(density) * fall) as f32
}

/// 重锤冲击音效。 / Sound played at impact.
pub fn impact_sound(ground: bool, fall: f64) -> &'static str {
    match (ground, fall > 5.0) {
        (false, _) => "minecraft:item.mace.smash_air",
        (true, false) => "minecraft:item.mace.smash_ground",
        (true, true) => "minecraft:item.mace.smash_ground_heavy",
    }
}

/// 以受害者为中心的范围击退。 / Area knockback centered on the victim.
pub fn impact_push(offset: Vec3, resistance: f64, fall: f64) -> Option<Vec3> {
    let factor = f64::from(0.7_f32);
    let power = (RADIUS - offset.length())
        * factor
        * if fall > 5.0 { 2.0 } else { 1.0 }
        * (1.0 - resistance);
    if power <= 0.0 {
        return None;
    }
    let unit = offset.normalize();
    Some(Vec3::new(unit.x * power, factor, unit.z * power))
}

struct Target {
    position: Vec3,
    uuid: Option<[u8; 16]>,
    on_ground: bool,
    supporting: Option<BlockPos>,
    bounds: Aabb,
}

fn target(world: &World, victim: Victim) -> Option<Target> {
    match victim {
        Victim::Mob(uid) => {
            let store = world.level().entities_table();
            let row = store.row_at(store.row_of(uid)?)?;
            Some(Target {
                position: row.public.position,
                uuid: Some(row.public.uuid),
                on_ground: row.public.on_ground,
                supporting: row.state.main_supporting_block,
                bounds: row.public.bounding_box(),
            })
        }
        Victim::Player(uid) => {
            let view = world.player_by_uid(uid)?;
            let (on_ground, supporting) = world.level().player_footing(uid);
            let pos = view.position;
            let half = f64::from(view.width) * 0.5;
            Some(Target {
                position: pos,
                uuid: view.uuid,
                on_ground,
                supporting,
                bounds: Aabb::new(
                    pos.x - half,
                    pos.y,
                    pos.z - half,
                    pos.x + half,
                    pos.y + f64::from(view.height),
                    pos.z + half,
                ),
            })
        }
    }
}

pub(super) fn smash(world: &mut World, me: &mut Entity, mob: &mut Mob, victim: Victim, fall: f64) {
    let Some(target) = target(world, victim) else {
        return;
    };
    me.delta.y = f64::from(0.01_f32);
    if mob.impulse_impact.is_none_or(|pos| pos.y > me.position.y) {
        mob.impulse_impact = Some(me.position);
    }
    mob.impulse_grace_time = mob.impulse_grace_time.max(40);
    world.play_sound(
        me.position,
        mc_bamboo_data::sounds::sound_event(impact_sound(target.on_ground, fall)),
        if mob.mob_type.sound_is_hostile() || super::rabbit::is_evil(mob) {
            mc_bamboo_data::sounds::HOSTILE
        } else {
            mc_bamboo_data::sounds::NEUTRAL
        },
        1.0,
        1.0,
        false,
    );
    let on_pos =
        crate::entity::physics::on_pos(target.position, target.supporting, 1.0e-5_f32, |pos| {
            world.block_state(pos)
        });
    world.level_event(2013, on_pos, 750);
    let team = living::mob_team(&me.uuid, mob, world);
    let mut pushes = Vec::new();
    world.level().entities_table().for_each_row_by_home_section(
        target.bounds.inflated(RADIUS),
        None,
        &mut |row| {
            let candidate = &row.public;
            let KindPublic::Mob(other) = &candidate.kind else {
                return;
            };
            if candidate.removed
                || candidate.uid == me.id
                || candidate.uid == victim.uid()
                || other.armor_stand.is_marker()
                || (other.tame_flags & super::tame::FLAG_TAME != 0
                    && other
                        .owner
                        .is_some_and(|uuid| Some(uuid) == target.uuid || uuid == me.uuid))
                || team.is_some_and(|team| Some(team) == living::public_team(candidate, world))
            {
                return;
            }
            let offset = candidate.position.subtract(target.position);
            if let Some(push) = impact_push(
                offset,
                other.attributes.value(attribute::KNOCKBACK_RESISTANCE),
                fall,
            ) {
                pushes.push((Victim::Mob(candidate.uid), push));
            }
        },
    );
    world.for_each_player(&mut |player| {
        if player.uid == victim.uid()
            || player.spectator
            || (player.creative && player.flying)
            || (team.is_some() && team == player.team)
            || (mob.tame.is_tame() && mob.tame.owner.is_some() && mob.tame.owner == player.uuid)
        {
            return;
        }
        let offset = player.position.subtract(target.position);
        if let Some(push) = impact_push(offset, world.player_knockback_resistance(player.uid), fall)
        {
            pushes.push((Victim::Player(player.uid), push));
        }
    });
    for (other, push) in pushes {
        match other {
            Victim::Mob(uid) => world.push_mob(uid, push),
            Victim::Player(uid) => {
                let borrowed = world.level_mut().set_parallel_melee_players(true);
                world.push_player(uid, push);
                if borrowed {
                    world.level_mut().set_parallel_melee_players(false);
                }
            }
        }
    }
}

pub(super) fn post_piercing(me: &mut Entity, mob: &mut Mob, ctx: &mut dyn EntityCtx) {
    let slot = EquipmentSlot::MainHand;
    let held = mob.equipment.get(slot);
    if held.is_empty() || me.vehicle.is_some() || mob.fall_flying || me.in_water {
        return;
    }
    let level = enchantment_level(held, "minecraft:lunge");
    if level <= 0 {
        return;
    }
    super::enchantment_wiring::damage_item(me, mob, ctx, slot, 1);
    let look = Vec3::view_vector(me.y_rot, mob.x_rot);
    let magnitude = f64::from(0.458_f32 + 0.458_f32 * (level - 1) as f32);
    me.delta = me
        .delta
        .add(Vec3::new(look.x * magnitude, 0.0, look.z * magnitude));
    let sound = [
        "minecraft:item.spear.lunge_1",
        "minecraft:item.spear.lunge_2",
        "minecraft:item.spear.lunge_3",
    ][(level - 1).min(2) as usize];
    living::play_sound(me, mob, sound, 1.0, 1.0);
}
