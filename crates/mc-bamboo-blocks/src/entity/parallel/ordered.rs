//! 按原批次顺序在持岛线程裁决实体事件。 / Decide entity events in batch order on the island thread.
use super::{Executor, WorkerPool};
use crate::block_hooks::FishState;
use crate::entity::{
    hooks::{
        BlockHooks, CombustCause, Damaged, EntityEvent, EntityHooks, ORDERED_COMPUTE, PotionChange,
        Subject, UnleashReason, Weapon,
    },
    mob::{DamageSource, effects::EffectInstance},
};
use mc_bamboo_core::{BlockPos, Direction, Hand, Vec3};
use mc_bamboo_protocol::{item::ItemStack, merchant::MerchantOffer};
use parking_lot::{Condvar, Mutex};
use std::{
    cell::{Cell, RefCell},
    sync::{Arc, OnceLock},
};

struct Request {
    subject: Subject,
    decision: Decision,
    weapon: Option<ItemStack>,
}

enum Decision {
    Hurt(DamageSource, f32),
    LivingHurt(DamageSource, Cell<f32>),
    Death(DamageSource),
    Resurrect(Option<(Hand, i32)>),
    Damaged(DamageSource, Damaged),
    Knockback(f64, Cell<Vec3>),
    Hit(Option<EntityUid>, BlockPos, Option<Direction>),
    Split(i32, i32),
    Tame(Option<EntityUid>, [u8; 16]),
    Unleash(Option<EntityUid>, UnleashReason),
    Swim(bool),
    Career(i32, i32),
    // 补货很少发生，报价整份复制。 / Restocks are rare, so the offer is copied whole.
    Replenish(Box<MerchantOffer>),
    // 没有组件的物品堆复制时不分配。 / Copying a stack without components does not allocate.
    Pickup(EntityUid, ItemStack),
    ItemDespawn(ItemStack),
    Fish(EntityUid, Hand, FishState),
    Target(Option<EntityUid>, Option<EntityUid>),
    Teleport(Vec3),
    Prime(f32, bool),
    Combust(CombustCause, Option<EntityUid>, i32),
    Apply(Option<EffectInstance>, EffectInstance),
    Remove(EffectInstance),
    Clear(EffectInstance),
    Expire(EffectInstance),
    Restore(EffectInstance, EffectInstance),
}

impl Decision {
    fn capture(event: EntityEvent<'_>) -> Self {
        // 只传递事件公开的层。隐藏链留在暂停的私有行上。
        // Only expose the event layers. Hidden chains stay on the suspended row.
        fn layer(e: &EffectInstance) -> EffectInstance {
            EffectInstance { hidden: None, ..*e }
        }
        match event {
            EntityEvent::LivingHurt(source, n) => Self::LivingHurt(*source, n.clone()),
            EntityEvent::Hurt(source, n) => Self::Hurt(*source, n),
            EntityEvent::Death(source) => Self::Death(*source),
            EntityEvent::Resurrect(item) => Self::Resurrect(item),
            EntityEvent::Knockback(n, v) => Self::Knockback(n, v.clone()),
            EntityEvent::Damaged(source, hit) => Self::Damaged(*source, hit),
            EntityEvent::ProjectileHit(target, pos, face) => Self::Hit(target, pos, face),
            EntityEvent::Split(size, count) => Self::Split(size, count),
            EntityEvent::Tame(player, owner) => Self::Tame(player, owner),
            EntityEvent::Unleash(holder, reason) => Self::Unleash(holder, reason),
            EntityEvent::Swim(enabled) => Self::Swim(enabled),
            EntityEvent::Career(previous, proposed) => Self::Career(previous, proposed),
            EntityEvent::Replenish(offer) => Self::Replenish(Box::new(offer.clone())),
            EntityEvent::Pickup(item, stack) => Self::Pickup(item, stack.clone()),
            EntityEvent::ItemDespawn(stack) => Self::ItemDespawn(stack.clone()),
            EntityEvent::Fish(player, hand, state) => Self::Fish(player, hand, state),
            EntityEvent::Target(previous, proposed) => Self::Target(previous, proposed),
            EntityEvent::Teleport(to) => Self::Teleport(to),
            EntityEvent::ExplosionPrime(power, fire) => Self::Prime(power, fire),
            EntityEvent::Combust(cause, source, ticks) => Self::Combust(cause, source, ticks),
            EntityEvent::Potion(change) => match change {
                PotionChange::Apply(old, new) => Self::Apply(old.map(layer), layer(new)),
                PotionChange::Remove(old) => Self::Remove(layer(old)),
                PotionChange::Clear(old) => Self::Clear(layer(old)),
                PotionChange::Expire(old) => Self::Expire(layer(old)),
                PotionChange::Restore(old, new) => Self::Restore(layer(old), layer(new)),
            },
            _ => unreachable!("only compute events are bound"),
        }
    }

    fn event(&self) -> EntityEvent<'_> {
        match self {
            Self::LivingHurt(source, n) => EntityEvent::LivingHurt(source, n),
            Self::Hurt(source, n) => EntityEvent::Hurt(source, *n),
            Self::Death(source) => EntityEvent::Death(source),
            Self::Resurrect(item) => EntityEvent::Resurrect(*item),
            Self::Knockback(n, v) => EntityEvent::Knockback(*n, v),
            Self::Damaged(source, hit) => EntityEvent::Damaged(source, *hit),
            Self::Hit(target, pos, face) => EntityEvent::ProjectileHit(*target, *pos, *face),
            Self::Split(size, count) => EntityEvent::Split(*size, *count),
            Self::Tame(player, owner) => EntityEvent::Tame(*player, *owner),
            Self::Unleash(holder, reason) => EntityEvent::Unleash(*holder, *reason),
            Self::Swim(enabled) => EntityEvent::Swim(*enabled),
            Self::Career(previous, proposed) => EntityEvent::Career(*previous, *proposed),
            Self::Replenish(offer) => EntityEvent::Replenish(offer),
            Self::Pickup(item, stack) => EntityEvent::Pickup(*item, stack),
            Self::ItemDespawn(stack) => EntityEvent::ItemDespawn(stack),
            Self::Fish(player, hand, state) => EntityEvent::Fish(*player, *hand, *state),
            Self::Target(previous, proposed) => EntityEvent::Target(*previous, *proposed),
            Self::Teleport(to) => EntityEvent::Teleport(*to),
            Self::Prime(power, fire) => EntityEvent::ExplosionPrime(*power, *fire),
            Self::Combust(cause, source, ticks) => EntityEvent::Combust(*cause, *source, *ticks),
            Self::Apply(old, new) => EntityEvent::Potion(PotionChange::Apply(old.as_ref(), new)),
            Self::Remove(old) => EntityEvent::Potion(PotionChange::Remove(old)),
            Self::Clear(old) => EntityEvent::Potion(PotionChange::Clear(old)),
            Self::Expire(old) => EntityEvent::Potion(PotionChange::Expire(old)),
            Self::Restore(old, new) => EntityEvent::Potion(PotionChange::Restore(old, new)),
        }
    }
}

/// 只有标量跨线程，借用的格子留在助手上。 / Only scalars cross; the borrowed cell stays on the worker.
#[derive(Clone, Copy)]
enum Reply {
    None,
    Damage(f32),
    Velocity(Vec3),
}

#[derive(Default)]
enum Phase {
    #[default]
    Running,
    Answer(bool, Reply),
    Done,
    Stopped,
}

#[derive(Default)]
struct State {
    request: Option<Request>,
    phase: Phase,
}

#[derive(Default)]
struct Slot {
    state: Mutex<State>,
    changed: Condvar,
}

impl BlockHooks for Slot {
    fn entity_event(&self, subject: Subject, event: EntityEvent<'_>) -> bool {
        self.ask(subject, event, None)
    }

    // 助手的借用过不了线程，有人听时先取一份。 / Worker borrows cannot cross threads, so fetch first.
    fn attack_event(&self, subject: Subject, event: EntityEvent<'_>, weapon: Weapon<'_>) -> bool {
        self.ask(subject, event, weapon())
    }
}

impl Slot {
    fn ask(&self, subject: Subject, event: EntityEvent<'_>, weapon: Option<ItemStack>) -> bool {
        let (damage, velocity) = match &event {
            EntityEvent::LivingHurt(_, value) => (Some(*value), None),
            EntityEvent::Knockback(_, value) => (None, Some(*value)),
            _ => (None, None),
        };
        let decision = Decision::capture(event);
        let mut state = self.state.lock();
        if matches!(state.phase, Phase::Stopped) {
            return false;
        }
        state.request = Some(Request {
            subject,
            decision,
            weapon,
        });
        self.changed.notify_one();
        loop {
            self.changed.wait(&mut state);
            match state.phase {
                Phase::Answer(veto, reply) => {
                    match (reply, damage, velocity) {
                        (Reply::Damage(value), Some(cell), _) => cell.set(value),
                        (Reply::Velocity(value), _, Some(cell)) => cell.set(value),
                        _ => {}
                    }
                    state.phase = Phase::Running;
                    return veto;
                }
                Phase::Stopped => return false,
                _ => {}
            }
        }
    }

    fn serve(&self, hooks: &EntityHooks) {
        let mut state = self.state.lock();
        loop {
            if matches!(state.phase, Phase::Done) {
                return;
            }
            let Some(request) = state.request.take() else {
                self.changed.wait(&mut state);
                continue;
            };
            drop(state);
            let weapon = || request.weapon.clone();
            let veto = hooks.notify_attack(request.subject, request.decision.event(), &weapon);
            state = self.state.lock();
            let reply = match &request.decision {
                Decision::LivingHurt(_, n) => Reply::Damage(n.get()),
                Decision::Knockback(_, v) => Reply::Velocity(v.get()),
                _ => Reply::None,
            };
            state.phase = Phase::Answer(veto, reply);
            self.changed.notify_one();
        }
    }
}

struct Finish<'a>(&'a Slot);
impl Drop for Finish<'_> {
    fn drop(&mut self) {
        self.0.state.lock().phase = Phase::Done;
        self.0.changed.notify_one();
    }
}

// 岛线程展开栈时也要唤醒尚未到达和正在等待的助手。
// Release both waiting and future requests if the owner unwinds.
struct Abort<'a>(&'a [Arc<Slot>]);
impl Drop for Abort<'_> {
    fn drop(&mut self) {
        if std::thread::panicking() {
            for slot in self.0 {
                slot.state.lock().phase = Phase::Stopped;
                slot.changed.notify_one();
            }
        }
    }
}

thread_local! {
    static SLOTS: RefCell<Vec<Arc<Slot>>> = const { RefCell::new(Vec::new()) };
}

pub(super) struct Decisions<'a> {
    pub(super) pool: &'a WorkerPool,
    pub(super) hooks: &'a EntityHooks,
}

impl Executor for Decisions<'_> {
    fn parallelism(&self) -> usize {
        self.pool.parallelism()
    }

    fn run<'a>(&self, jobs: Vec<Box<dyn FnOnce() + Send + 'a>>) {
        run(self.pool, self.hooks, jobs);
    }
}

pub(super) fn run(
    pool: &WorkerPool,
    hooks: &EntityHooks,
    jobs: Vec<Box<dyn FnOnce() + Send + '_>>,
) {
    let count = jobs.len();
    if count < 2 || pool.parallelism() == 1 {
        pool.run(jobs);
        return;
    }
    let mut cache = SLOTS.take();
    while cache.len() < count {
        cache.push(Arc::new(Slot::default()));
    }
    let slots = &cache[..count];
    for slot in slots {
        slot.state.lock().phase = Phase::Running;
    }
    let mut batches = jobs.into_iter().enumerate();
    let first = Mutex::new(batches.next());
    let pending = Mutex::new(batches.peekable());
    let owner = std::thread::current().id();
    let ready = OnceLock::new();
    let runner = || {
        if std::thread::current().id() != owner {
            // 池中最多 P-1 个助手在这里等，P 个入口至少留一个给持岛线程。
            // At most P-1 helpers can wait here, leaving an entry for the owner.
            ready.wait();
            loop {
                let next = pending.lock().next();
                let Some((index, job)) = next else { break };
                let _finish = Finish(&slots[index]);
                EntityHooks::new(hooks.mask & ORDERED_COMPUTE, slots[index].clone()).scope(job);
            }
        } else {
            let first = first.lock().take();
            let Some((_, job)) = first else { return };
            let _abort = Abort(slots);
            let _ = ready.set(());
            job();
            for (index, slot) in slots.iter().enumerate().skip(1) {
                let mine = pending.lock().next_if(|(i, _)| *i == index);
                if let Some((_, job)) = mine {
                    job();
                } else {
                    slot.serve(hooks);
                }
            }
        }
    };
    pool.run(
        (0..pool.parallelism())
            .map(|_| Box::new(runner) as Box<dyn FnOnce() + Send>)
            .collect(),
    );
    SLOTS.set(cache);
}

use super::{
    BlockView, ChunkPos, CommandBuffer, Entity, EntityUid, ParallelCtx, PlayerView, Shared,
    ThrottlePlan, player_melee, player_melee_candidate, with_batch_blocks, with_entity_blocks,
};

#[derive(Default)]
pub(super) struct Replays {
    pub(super) uids: Vec<EntityUid>,
    pub(super) candidates: usize,
}

// 先用原快照和临时行确认是否会丢弃试算。只保留需要提交重跑的 UID。
// Predict against the same snapshot before handing out rows. Only replay UIDs survive.
pub(super) fn predict(
    blocks: &(dyn BlockView + Sync),
    shared: &Shared<'_>,
    plans: &[ThrottlePlan],
) -> Replays {
    let mut replay = Replays::default();
    let attackable = |p: &PlayerView| p.alive && !p.creative && !p.spectator;
    if shared.lone_player.is_some_and(|p| !attackable(p)) {
        return replay;
    }
    EntityHooks::default().scope(|| {
        with_batch_blocks(blocks, |blocks| {
            for (index, &row) in shared.rows.iter().enumerate() {
                let row = shared.entities.row_at(row).expect("indexed row is live");
                let p = &row.public;
                let crate::entity::KindState::Mob(mob) = &row.state.kind else {
                    continue;
                };
                if mob.no_ai || p.removed || p.vehicle.is_some() || !p.passengers.is_empty() {
                    continue;
                }
                let Some(target) = super::melee_target(mob) else {
                    continue;
                };
                let Some(player) = shared
                    .lone_player
                    .copied()
                    .or_else(|| blocks.player_by_uid(target))
                else {
                    continue;
                };
                if player.uid != target
                    || !attackable(&player)
                    || p.position.distance_to_sqr(player.position) > 16.0
                {
                    continue;
                }
                let plan = plans.get(index).copied().unwrap_or(ThrottlePlan::FULL);
                let mut me = Entity::from_public_ref_and_state(p, row.state.clone());
                if !player_melee_candidate(&me, blocks, plan, shared.lone_player)
                    || !blocks
                        .chunk_ticks_entities(ChunkPos::containing(p.position.x, p.position.z))
                {
                    continue;
                }
                replay.candidates += 1;
                let uid = shared.uids[index];
                let mut commands = CommandBuffer::default();
                with_entity_blocks(blocks, uid, |blocks| {
                    me.tick(&mut ParallelCtx {
                        uid,
                        shared,
                        blocks,
                        commands: &mut commands,
                        plan,
                    });
                });
                if commands.commands.iter().any(player_melee) {
                    replay.uids.push(uid);
                }
            }
        })
    });
    replay
}
