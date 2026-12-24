//! 有人听死亡掉落时，先把一次死亡掉的物品和经验收齐，问过再生成。
//!
//! While someone listens for death drops, the items and experience of one death are gathered,
//! asked about, and only then spawned.
use super::{Entity, EntityUid, ctx::Command, hooks, mob::DamageSource};
use crate::{World, block_hooks::BlockChange};
use mc_bamboo_core::Vec3;
use mc_bamboo_protocol::item::ItemStack;
use std::cell::RefCell;

struct Held {
    owner: EntityUid,
    stacks: Vec<ItemStack>,
    places: Vec<Vec3>,
    experience: i32,
}

thread_local! {
    // 收集期间落地的东西可以再打死别的实体，所以是一叠。
    // A stack, since what lands meanwhile may kill something else.
    static HELD: RefCell<Vec<Held>> = const { RefCell::new(Vec::new()) };
}

/// 开始收 `me` 的掉落。 / Start gathering the drops of `me`.
pub(super) fn begin(me: &Entity) {
    HELD.with_borrow_mut(|held| {
        held.push(Held {
            owner: me.id,
            stacks: Vec::new(),
            places: Vec::new(),
            experience: 0,
        });
    });
}

/// 正在收 `owner` 的就收下，返回空；不然原样交还。
/// Takes the stack when `owner` is being gathered; hands it back otherwise.
pub(super) fn hold(owner: EntityUid, at: Vec3, stack: ItemStack) -> Option<ItemStack> {
    HELD.with_borrow_mut(|held| match held.last_mut() {
        Some(top) if top.owner == owner => {
            if !stack.is_empty() {
                top.stacks.push(stack);
                top.places.push(at);
            }
            None
        }
        _ => Some(stack),
    })
}

/// 经验同上，收下了返回真。 / Experience likewise; true when taken.
pub(super) fn hold_experience(owner: EntityUid, amount: i32) -> bool {
    HELD.with_borrow_mut(|held| match held.last_mut() {
        Some(top) if top.owner == owner => {
            top.experience = top.experience.saturating_add(amount);
            true
        }
        _ => false,
    })
}

/// 收完了：`died` 在就先问，再生成。没有 `died` 是死亡没走完（僵尸转化村民）。
/// Done gathering: ask when `died` is there, then spawn. Without one the death did not
/// complete, as when a zombie converts a villager.
pub(super) fn finish(world: &mut World<'_>, me: &mut Entity, died: Option<&(DamageSource, i32)>) {
    let held = HELD.with_borrow_mut(|held| {
        let at = held.iter().rposition(|h| h.owner == me.id)?;
        held.truncate(at + 1);
        held.pop()
    });
    let Some(Held {
        mut stacks,
        places,
        mut experience,
        ..
    }) = held
    else {
        return;
    };
    if let Some((source, kind)) = died {
        world.level().entity_hooks().block_change(
            world,
            BlockChange::DeathDrops {
                subject: hooks::Subject::of(me, *kind),
                source,
                stacks: &mut stacks,
                experience: &mut experience,
            },
        );
    }
    for (index, stack) in stacks.into_iter().enumerate() {
        let at = places.get(index).copied().unwrap_or(me.position);
        world.drop_from_entity(me, at, stack);
    }
    if experience > 0 {
        super::orb::award(world, me.position, experience);
    }
}

/// 一次死亡的命令前后各排一条。`run` 返回死亡有没有走完。`kind` 是实体类型：这时 `me.kind` 多半借出
/// 去了。
/// Queue one command on each side of a death's own. `run` returns whether the death completed.
/// `kind` is the entity type, as `me.kind` is usually lent out here.
pub(super) fn around<C: super::ctx::EntityCtx + ?Sized>(
    me: &mut Entity,
    kind: i32,
    ctx: &mut C,
    source: &DamageSource,
    run: impl FnOnce(&mut Entity, &mut C) -> bool,
) -> bool {
    if !hooks::active(hooks::DROPS) {
        return run(me, ctx);
    }
    ctx.emit(Command::BeginDeathDrops, me);
    let done = run(me, ctx);
    ctx.emit(
        Command::EndDeathDrops(done.then(|| Box::new((*source, kind)))),
        me,
    );
    done
}
