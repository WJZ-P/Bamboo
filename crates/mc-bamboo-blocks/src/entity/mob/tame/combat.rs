//! 有主人的可驯服动物在死亡时使用的战斗记录。
//! Combat history for the death message sent to a tame animal's owner.

use mc_bamboo_data::{blocks, tags::block_tags};

use super::super::{DamageKind, DamageSource, Mob, MobType};
use crate::entity::{Entity, EntityUid, ctx::BlockView};

/// 一次真正扣血的伤害。显示名和命名武器在生成死亡消息时取。
/// One health-damaging hit. Names and named weapons are resolved at death.
#[derive(Debug, Clone, PartialEq)]
pub struct Entry {
    pub kind: DamageKind,
    pub attacker: Option<EntityUid>,
    pub direct: Option<EntityUid>,
    pub attacker_type: Option<i32>,
    pub attacker_uuid: Option<[u8; 16]>,
    pub damage: f32,
    pub fall_distance: f32,
    pub fall_location: Option<&'static str>,
}

/// 供游戏层生成并私发给主人。
/// Facts used by the game layer to build the owner's private message.
#[derive(Debug, Clone, PartialEq)]
pub struct Death {
    pub owner: [u8; 16],
    pub kind: MobType,
    pub uuid: [u8; 16],
    pub custom_name: Option<mc_bamboo_nbt::Tag>,
    pub entries: Vec<Entry>,
    pub kill_credit: Option<EntityUid>,
    pub player_credit: Option<[u8; 16]>,
}

/// 空闲过期只在下一次受伤时检查，使用动物自己的 tickCount。
/// Check idle expiration at the next hit using the animal's own tick count.
#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct History {
    entries: Vec<Entry>,
    last_hit: i32,
    in_combat: bool,
}

pub(in crate::entity::mob) fn record(
    me: &Entity,
    mob: &mut Mob,
    view: &dyn BlockView,
    source: DamageSource,
    damage: f32,
) {
    let location = mob
        .last_climbable_pos
        .map(|pos| {
            let state = view.block_state(pos);
            if state.is(blocks::LADDER) || state.is_tagged(block_tags::TRAPDOORS) {
                "ladder"
            } else if state.is(blocks::VINE) {
                "vines"
            } else if state.is(blocks::TWISTING_VINES) || state.is(blocks::TWISTING_VINES_PLANT) {
                "twisting_vines"
            } else if state.is(blocks::WEEPING_VINES) || state.is(blocks::WEEPING_VINES_PLANT) {
                "weeping_vines"
            } else if state.is(blocks::SCAFFOLDING) {
                "scaffolding"
            } else {
                "other_climbable"
            }
        })
        .or(me.in_water.then_some("water"));
    let history = mob.owned_combat.get_or_insert_with(Box::default);
    if me.tick_count.wrapping_sub(history.last_hit) > if history.in_combat { 300 } else { 100 } {
        history.entries.clear();
        history.in_combat = false;
    }
    history.in_combat |= source.living_attacker().is_some();
    history.last_hit = me.tick_count;
    history.entries.push(Entry {
        kind: source.kind,
        attacker: source.attacker,
        direct: source.direct,
        attacker_type: source.attacker_type,
        attacker_uuid: source.attacker_uuid,
        damage,
        fall_distance: me.fall_distance as f32,
        fall_location: location,
    });
}

pub(in crate::entity::mob) fn death(uuid: [u8; 16], mob: &mut Mob, owner: [u8; 16]) -> Death {
    Death {
        owner,
        kind: mob.mob_type,
        uuid,
        custom_name: mob.custom_name.clone(),
        entries: mob
            .owned_combat
            .take()
            .map_or_else(Vec::new, |history| history.entries),
        kill_credit: mob.last_hurt_by_player.or(mob.last_hurt_by_mob),
        player_credit: mob.last_hurt_by_player_ref,
    }
}
