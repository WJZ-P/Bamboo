//! 1.4 的实体、战斗和死亡。 / 1.4 entities, combat and death.
#![allow(clippy::too_many_arguments)]
use super::{
    args::{self, Receipt, act, bits, check, one, rows, run},
    items::{self, encode},
};
use crate::abi::{self, DataTarget, Handle, Status};
use mc_bamboo_nbt::Tag;
use mc_bamboo_protocol::item::ItemStack;

const DAMAGE_SPEC_1_4: usize = std::mem::offset_of!(abi::DamageSpec, reserved) + 4;

defaults! {
    /// 契约三和五里战斗、死亡的那几个。 / Section 3 and the combat and death part of section 5.
    pub trait EntitiesContext(&mut self) {
        /// 和 `/summon` 同一条路，照发 `EntitySpawn`。 / The `/summon` path, asking `EntitySpawn`.
        fn spawn_entity_data(kind: i32, at: abi::Location, yaw: f32, pitch: f32, nbt: Tag) -> Handle;
        /// 玩家返回 `INVALID`。 / `INVALID` for players.
        fn entity_data(entity: Handle) -> Tag;
        /// 不许改 UUID、位置和乘客。 / UUID, position and passengers may not change.
        fn merge_entity_data(entity: Handle, nbt: &Tag) -> ();
        /// `None` 不改。 / `None` keeps a value.
        fn set_entity_rotation(entity: Handle, yaw: Option<f32>, pitch: Option<f32>, head_yaw: Option<f32>) -> ();
        /// 返回真正扣掉的。同一插件嵌套超过 4 层 `REFUSED`。
        /// Returns the health lost. `REFUSED` beyond four nested calls of one plugin.
        fn damage(plugin: usize, target: DataTarget, amount: f32, spec: abi::DamageSpec) -> f32;
        /// 加在现有速度上。 / Added to the current motion.
        fn push(target: DataTarget, by: abi::Velocity) -> ();
        /// 没打中 `face = -1`。 / A miss has `face = -1`.
        fn raycast_block(from: abi::Location, to: abi::Location, flags: u32) -> abi::BlockHit;
        /// 站得下。 / Whether the body fits.
        fn is_free(body: DataTarget, at: abi::Location) -> bool;
        /// 要么都到要么都不动。 / Everything arrives or nothing moves.
        fn teleport(who: DataTarget, to: abi::Location, yaw: f32, pitch: f32, flags: u32, receipt: Receipt) -> ();
        /// `None` 下来。 / `None` dismounts.
        fn mount(rider: DataTarget, vehicle: Option<Handle>) -> ();
        /// 没骑着返回 `NOT_FOUND`。 / `NOT_FOUND` when riding nothing.
        fn vehicle_of(rider: DataTarget) -> Handle;
        /// 玩家和实体混着。 / Players and entities together.
        fn passengers_of(vehicle: Handle) -> Vec<DataTarget>;
        /// 本岛的。 / On this island.
        fn leashed_by(holder: DataTarget) -> Vec<Handle>;
        /// 没有返回 `NOT_FOUND`。 / `NOT_FOUND` when there was none.
        fn event_weapon() -> ItemStack;
        /// 145、179。监听器返回后由 [`Self::finish_entity_edits`] 采纳。
        /// 145 and 179. [`Self::finish_entity_edits`] settles it when the listener returns.
        fn set_event_vector(by: abi::Velocity) -> ();
        /// 18，`DEATH_*`，采纳办法同上。 / 18, `DEATH_*`, settled the same way.
        fn set_death_outcome(flags: u32) -> ();
    } then {
        /// 一个监听器返回了：`accept` 时采纳它刚才的修改，否则丢掉。只对本文件 `edits` 列的事件调。
        /// One listener returned: keep its edits when `accept`, else drop them. Called only for
        /// the events `edits` lists in this file.
        fn finish_entity_edits(&mut self, _kind: u16, _accept: bool) {}
    }
}

/// 有本组可改内容的事件。编译期就定下来，别的事件分发时一条指令都不多。
/// Events with edits of this group. Settled at compile time, so others pay nothing.
pub(super) const fn edits(kind: u16) -> bool {
    matches!(
        kind,
        abi::ENTITY_KNOCKBACK | abi::PLAYER_VELOCITY | abi::PLAYER_DEATH
    )
}

pub(crate) unsafe extern "C" fn spawn_entity_data(
    kind: i32,
    at: abi::Location,
    yaw: f32,
    pitch: f32,
    nbt: abi::Bytes,
    out: *mut Handle,
) -> Status {
    unsafe {
        one(out, || {
            let at = args::place(at)?;
            args::finite(&[yaw.into(), pitch.into()])?;
            let nbt = args::compound(nbt)?;
            run(|ctx, _| ctx.spawn_entity_data(kind, at, yaw, pitch, nbt))
        })
    }
}
pub(crate) unsafe extern "C" fn entity_data(entity: Handle, out: *mut abi::TextBuffer) -> Status {
    unsafe {
        args::blob(out, || {
            run(|ctx, _| ctx.entity_data(entity)).map(|tag| encode(&tag))
        })
    }
}
pub(crate) unsafe extern "C" fn merge_entity_data(entity: Handle, nbt: abi::Bytes) -> Status {
    act(|ctx, _| {
        let nbt = unsafe { args::compound(nbt) }?;
        ctx.merge_entity_data(entity, &nbt)
    })
}
pub(crate) extern "C" fn set_entity_rotation(
    entity: Handle,
    yaw: f32,
    pitch: f32,
    head_yaw: f32,
) -> Status {
    act(|ctx, _| {
        let [yaw, pitch, head_yaw] = [yaw, pitch, head_yaw].map(args::keep_or_finite);
        ctx.set_entity_rotation(entity, yaw?, pitch?, head_yaw?)
    })
}
pub(crate) unsafe extern "C" fn damage(
    target: DataTarget,
    amount: f32,
    spec: *const abi::DamageSpec,
    dealt: *mut f32,
) -> Status {
    unsafe {
        one(dealt, || {
            check(
                amount.is_finite() && amount >= 0.,
                (),
                "the damage is negative, NaN or infinite",
            )?;
            let spec = args::sized_input(spec, DAMAGE_SPEC_1_4)?;
            bits(
                spec.flags,
                abi::DAMAGE_FROM | abi::DAMAGE_NO_KNOCKBACK | abi::DAMAGE_IGNORE_COOLDOWN,
            )?;
            args::finite(&[spec.x, spec.y, spec.z])?;
            run(|ctx, plugin| ctx.damage(plugin, target, amount, spec))
        })
    }
}
pub(crate) extern "C" fn push(target: DataTarget, by: abi::Velocity) -> Status {
    act(|ctx, _| {
        args::finite(&[by.x, by.y, by.z])?;
        ctx.push(target, by)
    })
}
pub(crate) unsafe extern "C" fn raycast_block(
    from: abi::Location,
    to: abi::Location,
    flags: u32,
    out: *mut abi::BlockHit,
) -> Status {
    unsafe {
        one(out, || {
            let (from, to) = (args::place(from)?, args::place(to)?);
            bits(flags, abi::RAY_OUTLINE | abi::RAY_FLUIDS)?;
            check(
                from.dimension == to.dimension,
                (),
                "the ray ends in another dimension",
            )?;
            run(|ctx, _| ctx.raycast_block(from, to, flags))
        })
    }
}
pub(crate) unsafe extern "C" fn is_free(
    body: DataTarget,
    at: abi::Location,
    out: *mut u8,
) -> Status {
    unsafe {
        one(out, || {
            let at = args::place(at)?;
            run(|ctx, _| ctx.is_free(body, at)).map(u8::from)
        })
    }
}
pub(crate) extern "C" fn teleport(
    who: DataTarget,
    to: abi::Location,
    yaw: f32,
    pitch: f32,
    flags: u32,
    user: u64,
    done: Option<abi::TaskFn>,
    retired: Option<abi::TaskFn>,
) -> Status {
    act(|ctx, plugin| {
        let to = args::place(to)?;
        args::finite(&[yaw.into(), pitch.into()])?;
        bits(
            flags,
            abi::TELEPORT_VEHICLE | abi::TELEPORT_LEASHED | abi::TELEPORT_SAFE,
        )?;
        Receipt::give(plugin, user, done, retired, |receipt| {
            ctx.teleport(who, to, yaw, pitch, flags, receipt)
        })
    })
}
pub(crate) extern "C" fn mount(rider: DataTarget, vehicle: Handle) -> Status {
    act(|ctx, _| ctx.mount(rider, (vehicle != 0).then_some(vehicle)))
}
pub(crate) unsafe extern "C" fn vehicle_of(rider: DataTarget, out: *mut Handle) -> Status {
    unsafe { one(out, || run(|ctx, _| ctx.vehicle_of(rider))) }
}
pub(crate) unsafe extern "C" fn passengers_of(
    vehicle: Handle,
    out: *mut DataTarget,
    capacity: u32,
    count: *mut u32,
) -> Status {
    unsafe {
        rows(out, capacity, count, || {
            run(|ctx, _| ctx.passengers_of(vehicle))
        })
    }
}
pub(crate) unsafe extern "C" fn leashed_by(
    holder: DataTarget,
    out: *mut Handle,
    capacity: u32,
    count: *mut u32,
) -> Status {
    unsafe {
        rows(out, capacity, count, || {
            run(|ctx, _| ctx.leashed_by(holder))
        })
    }
}

pub(crate) unsafe extern "C" fn event_weapon(item: *mut Handle) -> Status {
    unsafe {
        one(item, || {
            items::access(|_, ctx, items| items.add(ctx.event_weapon()?))
        })
    }
}
pub(crate) extern "C" fn set_event_vector(x: f64, y: f64, z: f64) -> Status {
    act(|ctx, _| {
        // NaN 也过不了。 / Also refuses NaN.
        check(
            [x, y, z].iter().all(|v| v.abs() <= 10.),
            (),
            "a vector is at most 10 along each axis",
        )?;
        ctx.set_event_vector(abi::Velocity { x, y, z })
    })
}
pub(crate) extern "C" fn set_death_outcome(flags: u32) -> Status {
    act(|ctx, _| {
        bits(
            flags,
            abi::DEATH_KEEP_ITEMS
                | abi::DEATH_KEEP_EXPERIENCE
                | abi::DEATH_VANISH_ITEMS
                | abi::DEATH_RESPAWN_NOW,
        )?;
        // 又留着又消失说不通。 / Keeping and vanishing contradict each other.
        let both = abi::DEATH_KEEP_ITEMS | abi::DEATH_VANISH_ITEMS;
        check(
            flags & both != both,
            (),
            "items cannot both stay and vanish",
        )?;
        ctx.set_death_outcome(flags)
    })
}

#[cfg(test)]
#[allow(unused_unsafe)]
mod tests {
    use super::{
        super::{
            TASK,
            probe::{done, judge},
        },
        *,
    };
    use std::ptr::null_mut;

    #[test]
    fn arguments_are_checked_before_the_game_sees_them() {
        let at = abi::Location::default();
        let far = abi::Location {
            dimension: 1,
            ..Default::default()
        };
        let lost = abi::Location {
            x: f64::INFINITY,
            ..Default::default()
        };
        let who = DataTarget::default();
        let spec = abi::DamageSpec {
            size: size_of::<abi::DamageSpec>() as u32,
            flags: abi::DAMAGE_FROM,
            ..Default::default()
        };
        let old = abi::DamageSpec { size: 8, ..spec };
        let odd = abi::DamageSpec { flags: 8, ..spec };
        let nowhere = abi::DamageSpec {
            x: f64::NAN,
            ..spec
        };
        let none = abi::Bytes::default();
        let text = abi::Bytes::borrowed(&[8, 0, 0]);
        let (mut handle, mut dealt, mut hit, mut free, mut count) =
            (0, 0f32, abi::BlockHit::default(), 0u8, 0u32);
        let handle: *mut Handle = &mut handle;
        let dealt: *mut f32 = &mut dealt;
        let hit: *mut abi::BlockHit = &mut hit;
        let free: *mut u8 = &mut free;
        let count: *mut u32 = &mut count;
        let mut buffer = abi::TextBuffer::default();
        let buffer: *mut abi::TextBuffer = &mut buffer;
        let by = |x| abi::Velocity { x, y: 0., z: 0. };
        judge!(Some(TASK), passes {
            spawn_entity_data(1, at, 0., 0., none, handle);
            entity_data(1, buffer);
            merge_entity_data(1, none);
            set_entity_rotation(1, f32::NAN, 1., f32::NAN);
            damage(who, 1., &spec, dealt);
            push(who, by(1.));
            raycast_block(at, at, abi::RAY_OUTLINE | abi::RAY_FLUIDS, hit);
            is_free(who, at, free);
            teleport(who, at, 0., 0., 7, 0, Some(done), Some(done));
            mount(who, 0);
            vehicle_of(who, handle);
            passengers_of(1, null_mut(), 0, count);
            leashed_by(who, null_mut(), 0, count);
            event_weapon(handle);
            set_event_vector(10., -10., 0.);
            set_death_outcome(abi::DEATH_KEEP_ITEMS | abi::DEATH_RESPAWN_NOW);
        } fails {
            spawn_entity_data(1, lost, 0., 0., none, handle);
            spawn_entity_data(1, at, f32::NAN, 0., none, handle);
            spawn_entity_data(1, at, 0., 0., text, handle);
            spawn_entity_data(1, at, 0., 0., none, null_mut());
            entity_data(1, null_mut());
            merge_entity_data(1, text);
            set_entity_rotation(1, 0., f32::INFINITY, 0.);
            damage(who, -1., &spec, dealt);
            damage(who, f32::NAN, &spec, dealt);
            damage(who, 1., &old, dealt);
            damage(who, 1., &odd, dealt);
            damage(who, 1., &nowhere, dealt);
            damage(who, 1., std::ptr::null(), dealt);
            damage(who, 1., &spec, null_mut());
            push(who, by(f64::NAN));
            raycast_block(at, far, 0, hit);
            raycast_block(at, at, 4, hit);
            is_free(who, lost, free);
            teleport(who, lost, 0., 0., 0, 0, Some(done), Some(done));
            teleport(who, at, 0., 0., 8, 0, Some(done), Some(done));
            teleport(who, at, 0., 0., 0, 0, Some(done), None);
            passengers_of(1, null_mut(), 1, count);
            leashed_by(who, null_mut(), 0, null_mut());
            event_weapon(null_mut());
            set_event_vector(10.5, 0., 0.);
            set_event_vector(0., f64::NAN, 0.);
            set_death_outcome(16);
            set_death_outcome(abi::DEATH_KEEP_ITEMS | abi::DEATH_VANISH_ITEMS);
        });
    }
}
