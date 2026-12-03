//! 羊驼商队。 / Llama caravans.

use mc_bamboo_core::Vec3;
use mc_bamboo_data::registries::entity_type;

use crate::{
    World,
    entity::{
        Entity, EntityPublic, EntityUid, KindPublic,
        ctx::{Command, EntityCtx},
        mob::{Mob, goals::reduced_tick_delay, leash, living},
    },
};

/// 前驱和后继，不写入存档。 / Runtime-only predecessor and successor.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct Links {
    /// 跟随的羊驼。 / The llama this member follows.
    pub head: Option<EntityUid>,
    /// 跟在身后的羊驼。 / The llama following this member.
    pub tail: Option<EntityUid>,
}

/// 跟随商队时的追赶速度和宽限期。 / Catch-up speed and grace period.
#[derive(Debug, Clone, PartialEq)]
pub struct FollowCaravan {
    speed: f64,
    dist_check: i32,
    proposed: Option<EntityUid>,
}

impl Default for FollowCaravan {
    fn default() -> Self {
        Self {
            speed: f64::from(2.1_f32),
            dist_check: 0,
            proposed: None,
        }
    }
}

#[derive(Clone, Copy)]
struct Member {
    uid: EntityUid,
    links: Links,
    leashed: bool,
    alive: bool,
    pos: Vec3,
}

fn member(entity: &EntityPublic) -> Option<Member> {
    let KindPublic::Mob(mob) = &entity.kind else {
        return None;
    };
    if !mob.mob_type.is_llama() || entity.removed {
        return None;
    }
    Some(Member {
        uid: entity.uid,
        links: mob.equine?.caravan,
        leashed: mob.leash_holder.is_some(),
        alive: mob.is_alive(),
        pos: entity.position,
    })
}

fn lookup(ctx: &dyn EntityCtx, uid: EntityUid) -> Option<Member> {
    let mut found = None;
    ctx.with_other(uid, &mut |e| found = member(e));
    found
}

fn anchored(mut parent: Member, ctx: &dyn EntityCtx) -> bool {
    for _ in 0..=8 {
        if parent.leashed {
            return true;
        }
        let Some(next) = parent.links.head.and_then(|id| lookup(ctx, id)) else {
            return false;
        };
        parent = next;
    }
    false
}

impl FollowCaravan {
    pub(in crate::entity::mob) fn can_use(
        &mut self,
        me: &mut Entity,
        mob: &mut Mob,
        ctx: &mut dyn EntityCtx,
    ) -> bool {
        if leash::is_leashed(mob) || mob.equine.as_ref().is_none_or(|e| e.caravan.head.is_some()) {
            return false;
        }
        let mut caravan = None;
        let mut tied = None;
        let area = me.bounding_box().inflate(9.0, 4.0, 9.0);
        ctx.for_each_other_of_types_in(
            area,
            &[entity_type::LLAMA, entity_type::TRADER_LLAMA],
            &mut |public| {
                let Some(other) = member(public) else { return };
                if other.uid == me.id || other.links.tail.is_some() {
                    return;
                }
                let best = if other.links.head.is_some() {
                    &mut caravan
                } else if other.leashed {
                    &mut tied
                } else {
                    return;
                };
                let dist = me.position.distance_to_sqr(other.pos);
                if best.is_none_or(|(d, _)| dist <= d) {
                    *best = Some((dist, other));
                }
            },
        );
        let Some((dist, head)) = caravan.or(tied) else {
            return false;
        };
        if dist < 4.0 || !anchored(head, ctx) {
            return false;
        }
        match ctx.claim_caravan_tail(me, head.uid) {
            Some(false) => return false,
            Some(true) => mob.equine.as_mut().unwrap().caravan.head = Some(head.uid),
            None => self.proposed = Some(head.uid),
        }
        true
    }

    pub(in crate::entity::mob) fn can_continue(
        &mut self,
        me: &Entity,
        mob: &Mob,
        ctx: &dyn EntityCtx,
    ) -> bool {
        self.proposed = None;
        let Some(head) = mob
            .equine
            .as_ref()
            .and_then(|e| e.caravan.head)
            .and_then(|uid| lookup(ctx, uid))
        else {
            return false;
        };
        if !head.alive || !anchored(head, ctx) {
            return false;
        }
        if me.position.distance_to_sqr(head.pos) > 676.0 {
            if self.speed <= 3.0 {
                self.speed *= 1.2;
                self.dist_check = reduced_tick_delay(40);
                return true;
            }
            if self.dist_check == 0 {
                return false;
            }
        }
        if self.dist_check > 0 {
            self.dist_check -= 1;
        }
        true
    }

    pub(in crate::entity::mob) fn stop(
        &mut self,
        me: &mut Entity,
        mob: &mut Mob,
        ctx: &mut dyn EntityCtx,
    ) {
        if let Some(head) = mob.equine.as_mut().and_then(|e| e.caravan.head.take()) {
            ctx.emit(Command::LeaveCaravan { head }, me);
        }
        self.proposed = None;
        self.speed = 2.1;
    }

    pub(in crate::entity::mob) fn tick(&self, me: &Entity, mob: &mut Mob, ctx: &dyn EntityCtx) {
        let Some(head) = mob
            .equine
            .as_ref()
            .and_then(|e| e.caravan.head)
            .or(self.proposed)
            .and_then(|uid| lookup(ctx, uid))
        else {
            return;
        };
        if leash::leash_holder(mob)
            .and_then(|id| ctx.other(id))
            .is_some_and(|p| matches!(p.kind, KindPublic::LeashKnot { .. }))
        {
            return;
        }
        let delta = head.pos.subtract(me.position);
        let (x, y, z) = (delta.x as f32, delta.y as f32, delta.z as f32);
        let distance = f64::from((x * x + y * y + z * z).sqrt());
        let target = me
            .position
            .add(delta.normalize().scale((distance - 2.0).max(0.0)));
        let view = ctx.blocks();
        let nav = living::nav_mob(me, mob, view);
        mob.navigation.move_to(view, &nav, target, self.speed);
    }
}

/// 只在认领时走链，防止已被重新拴住的队员接回自己的后继。
/// Check for cycles when claiming a tail, including re-leashed caravan members.
pub(in crate::entity) fn claim_tail(
    world: &mut World,
    follower: EntityUid,
    head: EntityUid,
) -> bool {
    let table = world.level().entities_table();
    let Some(first) = table.public_at(head).and_then(member) else {
        return false;
    };
    if first.links.tail.is_some() {
        return false;
    }
    let mut current = first;
    loop {
        if current.uid == follower {
            return false;
        }
        let Some(next) = current.links.head else {
            break;
        };
        if next == follower {
            return false;
        }
        let Some(parent) = table.public_at(next).and_then(member) else {
            return false;
        };
        current = parent;
    }
    world.with_entity_mut(head, &mut |entity| {
        if let Some(state) = entity.kind.mob_mut().and_then(|mob| mob.equine.as_mut()) {
            state.caravan.tail = Some(follower);
        }
    })
}

/// 并行快照可能让两只羊驼选中同一个队尾。落地时先到者占位，后来者下次目标调度重选。
/// Two llamas can choose the same tail from a parallel snapshot. The first claim wins;
/// the other retries on its next goal selection.
pub(in crate::entity) fn commit_join(world: &mut World, me: &mut Entity, head: EntityUid) {
    let Some(mob) = me.kind.mob_mut() else { return };
    if me.removed || leash::is_leashed(mob) {
        return;
    }
    let Some(e) = mob.equine.as_mut() else { return };
    if e.caravan.head.is_some() {
        return;
    }
    if claim_tail(world, me.id, head) {
        e.caravan.head = Some(head);
    } else {
        mob.navigation.stop();
    }
}

pub(in crate::entity) fn release_tail(world: &mut World, follower: EntityUid, head: EntityUid) {
    world.with_entity_mut(head, &mut |e| {
        if let Some(state) = e.kind.mob_mut().and_then(|mob| mob.equine.as_mut())
            && state.caravan.tail == Some(follower)
        {
            state.caravan.tail = None;
        }
    });
}
