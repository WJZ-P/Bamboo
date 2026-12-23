//! Native combat and living-state entry points. No callback owns a live pointer after it returns.
use super::{Handle, Status, abi, context, fill, output};

pub(crate) unsafe extern "C" fn attribute(
    target: abi::DataTarget,
    attribute: i32,
    out: *mut abi::AttributeInfo,
) -> Status {
    unsafe { fill(out, |ctx, _| ctx.attribute(target, attribute)) }
}
pub(crate) unsafe extern "C" fn set_attribute_base(
    target: abi::DataTarget,
    attribute: i32,
    base: f64,
) -> Status {
    context(|ctx, _| {
        ctx.set_attribute_base(target, attribute, base)
            .map_or_else(|err| err, |()| Status::OK)
    })
}
pub(crate) unsafe extern "C" fn reset_attribute_base(
    target: abi::DataTarget,
    attribute: i32,
) -> Status {
    context(|ctx, _| {
        ctx.reset_attribute_base(target, attribute)
            .map_or_else(|err| err, |()| Status::OK)
    })
}
pub(crate) unsafe extern "C" fn attribute_modifier(
    target: abi::DataTarget,
    attribute: i32,
    key: abi::Str,
    out: *mut abi::AttributeModifier,
) -> Status {
    context(|ctx, plugin| {
        if key.len > 64 {
            return crate::fail!(INVALID, "the key is longer than 64 bytes");
        }
        let Some(key) = (unsafe { key.as_str() }) else {
            return crate::fail!(INVALID, "the key is not valid UTF-8");
        };
        unsafe { output(out, ctx.attribute_modifier(plugin, target, attribute, key)) }
    })
}
pub(crate) unsafe extern "C" fn set_attribute_modifier(
    target: abi::DataTarget,
    attribute: i32,
    key: abi::Str,
    modifier: abi::AttributeModifier,
) -> Status {
    context(|ctx, plugin| {
        if key.len > 64 {
            return crate::fail!(INVALID, "the key is longer than 64 bytes");
        }
        let Some(key) = (unsafe { key.as_str() }) else {
            return crate::fail!(INVALID, "the key is not valid UTF-8");
        };
        ctx.set_attribute_modifier(plugin, target, attribute, key, modifier)
            .map_or_else(|err| err, |()| Status::OK)
    })
}
pub(crate) unsafe extern "C" fn remove_attribute_modifier(
    target: abi::DataTarget,
    attribute: i32,
    key: abi::Str,
) -> Status {
    context(|ctx, plugin| {
        if key.len > 64 {
            return crate::fail!(INVALID, "the key is longer than 64 bytes");
        }
        let Some(key) = (unsafe { key.as_str() }) else {
            return crate::fail!(INVALID, "the key is not valid UTF-8");
        };
        ctx.remove_attribute_modifier(plugin, target, attribute, key)
            .map_or_else(|err| err, |()| Status::OK)
    })
}
pub(crate) unsafe extern "C" fn clear_attribute_modifiers(
    target: abi::DataTarget,
    attribute: i32,
    out: *mut u32,
) -> Status {
    unsafe {
        fill(out, |ctx, plugin| {
            ctx.clear_attribute_modifiers(plugin, target, attribute)
        })
    }
}
pub(crate) unsafe extern "C" fn equipment_drop_chance(
    entity: Handle,
    slot: i32,
    out: *mut f32,
) -> Status {
    unsafe { fill(out, |ctx, _| ctx.equipment_drop_chance(entity, slot)) }
}
pub(crate) unsafe extern "C" fn set_equipment_drop_chance(
    entity: Handle,
    slot: i32,
    chance: f32,
) -> Status {
    context(|ctx, _| {
        ctx.set_equipment_drop_chance(entity, slot, chance)
            .map_or_else(|err| err, |()| Status::OK)
    })
}
pub(crate) unsafe extern "C" fn reset_equipment_drop_chance(entity: Handle, slot: i32) -> Status {
    context(|ctx, _| {
        ctx.reset_equipment_drop_chance(entity, slot)
            .map_or_else(|err| err, |()| Status::OK)
    })
}
pub(crate) unsafe extern "C" fn mob_flags(entity: Handle, out: *mut u32) -> Status {
    unsafe { fill(out, |ctx, _| ctx.mob_flags(entity)) }
}
pub(crate) unsafe extern "C" fn set_mob_flag(entity: Handle, flag: u32, enabled: u8) -> Status {
    context(|ctx, _| {
        if enabled > 1 {
            return crate::fail!(INVALID, "enabled is {enabled}, not 0 or 1");
        }
        ctx.set_mob_flag(entity, flag, enabled == 1)
            .map_or_else(|err| err, |()| Status::OK)
    })
}
pub(crate) unsafe extern "C" fn air_supply(target: abi::DataTarget, out: *mut i32) -> Status {
    unsafe { fill(out, |ctx, _| ctx.air_supply(target)) }
}
pub(crate) unsafe extern "C" fn set_air_supply(target: abi::DataTarget, value: i32) -> Status {
    context(|ctx, _| {
        ctx.set_air_supply(target, value)
            .map_or_else(|err| err, |()| Status::OK)
    })
}
pub(crate) unsafe extern "C" fn freeze_ticks(target: abi::DataTarget, out: *mut i32) -> Status {
    unsafe { fill(out, |ctx, _| ctx.freeze_ticks(target)) }
}
pub(crate) unsafe extern "C" fn set_freeze_ticks(target: abi::DataTarget, value: i32) -> Status {
    context(|ctx, _| {
        ctx.set_freeze_ticks(target, value)
            .map_or_else(|err| err, |()| Status::OK)
    })
}
pub(crate) unsafe extern "C" fn fire_ticks(target: abi::DataTarget, out: *mut i32) -> Status {
    unsafe { fill(out, |ctx, _| ctx.fire_ticks(target)) }
}
pub(crate) unsafe extern "C" fn set_fire_ticks(target: abi::DataTarget, value: i32) -> Status {
    context(|ctx, _| {
        ctx.set_fire_ticks(target, value)
            .map_or_else(|err| err, |()| Status::OK)
    })
}
pub(crate) unsafe extern "C" fn damage_cooldown(target: abi::DataTarget, out: *mut i32) -> Status {
    unsafe { fill(out, |ctx, _| ctx.damage_cooldown(target)) }
}
pub(crate) unsafe extern "C" fn set_damage_cooldown(target: abi::DataTarget, value: i32) -> Status {
    context(|ctx, _| {
        ctx.set_damage_cooldown(target, value)
            .map_or_else(|err| err, |()| Status::OK)
    })
}
pub(crate) unsafe extern "C" fn absorption(target: abi::DataTarget, out: *mut f32) -> Status {
    unsafe { fill(out, |ctx, _| ctx.absorption(target)) }
}
pub(crate) unsafe extern "C" fn set_absorption(target: abi::DataTarget, value: f32) -> Status {
    context(|ctx, _| {
        ctx.set_absorption(target, value)
            .map_or_else(|err| err, |()| Status::OK)
    })
}
pub(crate) unsafe extern "C" fn fall_distance(target: abi::DataTarget, out: *mut f64) -> Status {
    unsafe { fill(out, |ctx, _| ctx.fall_distance(target)) }
}
pub(crate) unsafe extern "C" fn set_fall_distance(target: abi::DataTarget, value: f64) -> Status {
    context(|ctx, _| {
        ctx.set_fall_distance(target, value)
            .map_or_else(|err| err, |()| Status::OK)
    })
}
pub(crate) unsafe extern "C" fn is_grounded(target: abi::DataTarget, out: *mut u8) -> Status {
    unsafe { fill(out, |ctx, _| ctx.is_grounded(target).map(u8::from)) }
}
pub(crate) unsafe extern "C" fn hurt_ticks(target: abi::DataTarget, out: *mut i32) -> Status {
    unsafe { fill(out, |ctx, _| ctx.hurt_ticks(target)) }
}
pub(crate) unsafe extern "C" fn last_damage(target: abi::DataTarget, out: *mut f32) -> Status {
    unsafe { fill(out, |ctx, _| ctx.last_damage(target)) }
}
pub(crate) unsafe extern "C" fn eye_location(
    target: abi::DataTarget,
    out: *mut abi::Location,
) -> Status {
    unsafe { fill(out, |ctx, _| ctx.eye_location(target)) }
}
pub(crate) unsafe extern "C" fn entity_bounds(
    target: abi::DataTarget,
    out: *mut abi::EntityBounds,
) -> Status {
    unsafe { fill(out, |ctx, _| ctx.entity_bounds(target)) }
}
pub(crate) unsafe extern "C" fn player_exhaustion(player: Handle, out: *mut f32) -> Status {
    unsafe { fill(out, |ctx, _| ctx.player_exhaustion(player)) }
}
pub(crate) unsafe extern "C" fn set_player_exhaustion(player: Handle, value: f32) -> Status {
    context(|ctx, _| {
        ctx.set_player_exhaustion(player, value)
            .map_or_else(|err| err, |()| Status::OK)
    })
}
pub(crate) unsafe extern "C" fn event_damage(out: *mut f32) -> Status {
    unsafe { fill(out, |ctx, _| ctx.event_damage()) }
}
pub(crate) unsafe extern "C" fn set_event_damage(value: f32) -> Status {
    context(|ctx, _| {
        ctx.set_event_damage(value)
            .map_or_else(|err| err, |()| Status::OK)
    })
}
pub(crate) unsafe extern "C" fn damage_source(out: *mut abi::DamageInfo) -> Status {
    unsafe { fill(out, |ctx, _| ctx.damage_source()) }
}
