//! `/attribute`：官方 `AttributeCommand`。
//!
//! 读写一个活体（玩家或生物）的属性：`get [scale]` 读最终值，`base get|set|reset` 读写基础值，
//! `modifier add|remove|value get` 管永久修饰符。读的几条返回 `(int)(值 × scale)`，改的几条
//! 返回 1。反馈都不广播。目标不是活体报 `commands.attribute.failed.entity`，这种实体的
//! `AttributeSupplier` 里没有这个属性报 `failed.no_attribute`。
//!
//! `/attribute`: official `AttributeCommand`. Reads and writes the attributes of a living
//! entity (a player or a mob): `get [scale]` reads the final value, `base get|set|reset`
//! the base value, and `modifier add|remove|value get` manages permanent modifiers. The
//! readers return `(int)(value × scale)`, the writers 1. Feedback is never broadcast. A
//! non-living target fails with `commands.attribute.failed.entity`, an attribute missing
//! from the entity type's `AttributeSupplier` with `failed.no_attribute`.

use std::cell::RefCell;

use mc_bamboo_blocks::entity::KindPublic;
use mc_bamboo_blocks::entity::mob::{
    Mob,
    attributes::{Attribute, Attributes, Modifier, Operation},
};
use mc_bamboo_command::{ParsedCommand, Value, argument::suggest_identifier};
use mc_bamboo_data::registries::attribute;
use mc_bamboo_protocol::text::{Component, TranslateArg};

use crate::command::{CommandWorld, command_world::Dims};
use crate::{
    command::{
        feedback::{self, CommandFail, fail, fail_with},
        select::{self, Target},
        source,
    },
    global_port::GlobalPort,
    inbound::PlayerId,
    region::Region,
};

/// 一条子命令要做的事。
///
/// What one sub-command does.
#[derive(Clone, Copy)]
enum Request {
    Value,
    BaseGet,
    BaseSet,
    BaseReset,
    Add(Operation),
    Remove,
    ModifierGet,
}

/// 官方 `Attribute.getDescriptionId()` 作翻译组件：`attribute.name.<路径>`。
///
/// Official `Attribute.getDescriptionId()` as a translatable: `attribute.name.<path>`.
fn description(id: i32) -> Component {
    let name = attribute::name_of(id).unwrap_or("minecraft:unknown");
    let path = name.split_once(':').map_or(name, |(_, path)| path);
    Component::translate(format!("attribute.name.{path}"), [])
}

fn display(region: &Region, target: Target) -> Component {
    source::display_name(region, target).unwrap_or_else(|| Component::text(""))
}

/// 目标的属性表；不是活体（玩家或生物）时是 `None`。
///
/// The target's attribute table; `None` when it is not living (a player or a mob).
pub(crate) fn attributes_of(region: &Region, target: Target) -> Option<Attributes> {
    match target {
        Target::Player(id) => region
            .players
            .get(&id)
            .map(|player| player.attributes.clone()),
        Target::World(uid) => match &region.entities.public_at(uid)?.kind {
            KindPublic::Mob(mob) => Some(mob.attributes.clone()),
            _ => None,
        },
    }
}

/// 这种实体的 `AttributeSupplier`（基础值的缺省值）。
///
/// This entity type's `AttributeSupplier` (the default bases).
pub(crate) fn supplier_of(region: &Region, target: Target) -> Option<Attributes> {
    match target {
        Target::Player(_) => Some(Attributes::player()),
        Target::World(uid) => match &region.entities.public_at(uid)?.kind {
            KindPublic::Mob(mob) => Some(Mob::default_attributes(mob.mob_type)),
            _ => None,
        },
    }
}

/// 把改过的属性表写回目标。玩家另外按官方 `refreshDirtyAttributes` 把血量 / 吸收夹到上限
/// （生物每刻自己夹）。
///
/// Write a changed attribute table back to the target. A player also clamps health and
/// absorption like official `refreshDirtyAttributes` (mobs clamp on their own tick).
pub(crate) fn store(region: &mut Region, target: Target, attribute: i32, attributes: Attributes) {
    match target {
        Target::Player(id) => {
            if let Some(player) = region.players.get_mut(&id) {
                player.attributes.replace(attributes);
            }
            crate::player_effects::refresh_limits(region, id);
        }
        Target::World(uid) => {
            if attribute == attribute::WAYPOINT_TRANSMIT_RANGE && attributes.value(attribute) > 0.0
            {
                crate::waypoints::observe_mob_range(region, uid);
            }
            region.entities.with_mut(uid, |entity| {
                if let Some(mob) = entity.kind.mob_mut() {
                    mob.attributes.replace(attributes);
                }
            });
        }
    }
}

/// 官方 `AttributeInstance.getModifier(id).amount()`。
///
/// Official `AttributeInstance.getModifier(id).amount()`.
fn modifier_of<'a>(instance: &'a Attribute, id: &str) -> Option<&'a Modifier> {
    instance.modifier(id)
}

fn scale(parsed: &ParsedCommand) -> f64 {
    parsed
        .get("scale")
        .and_then(Value::as_double)
        .unwrap_or(1.0)
}

fn run(
    region: &mut CommandWorld<'_>,
    id: PlayerId,
    parsed: &ParsedCommand,
    request: Request,
) -> Result<(), CommandFail> {
    let selector = parsed
        .get("target")
        .and_then(Value::as_entity)
        .ok_or_else(|| fail("command.failed"))?;
    let target = select::one_target(region, id, source::level(region, id), selector)?;
    // 在目标所在的维度里读写它的属性。
    // Read and write the target's attributes in its own dimension.
    let dim = region.dim_of(target).unwrap_or(region.current());
    region.region_of(target);
    region.with_dim(dim, |region| run_on(region, id, parsed, request, target))
}

/// [`run`] 的主体：目标在当前维度那一份里。
///
/// The body of [`run`]: the target is in the current share.
fn run_on(
    region: &mut Region,
    id: PlayerId,
    parsed: &ParsedCommand,
    request: Request,
    target: Target,
) -> Result<(), CommandFail> {
    let attribute = parsed
        .get("attribute")
        .and_then(Value::as_str)
        .and_then(attribute::by_name)
        .ok_or_else(|| fail("command.failed"))?;
    let modifier_id = parsed.get("id").and_then(Value::as_str).map(str::to_owned);
    // `getLivingEntity`：先确认是活体。
    // `getLivingEntity`: a living entity first.
    let Some(mut attributes) = attributes_of(region, target) else {
        return Err(fail_with(
            "commands.attribute.failed.entity",
            [display(region, target).into()],
        ));
    };
    let no_attribute = |region: &Region| {
        fail_with(
            "commands.attribute.failed.no_attribute",
            [
                display(region, target).into(),
                description(attribute).into(),
            ],
        )
    };
    let no_modifier = |region: &Region, modifier: &str| {
        fail_with(
            "commands.attribute.failed.no_modifier",
            [
                description(attribute).into(),
                display(region, target).into(),
                TranslateArg::from(modifier.to_owned()),
            ],
        )
    };
    // `AttributeMap.hasAttribute` / `getInstance`：实例在不在都看这种实体的 supplier 有没有它，
    // 表里就是这一份。
    // `AttributeMap.hasAttribute` / `getInstance`: either way it is whether the entity
    // type's supplier has it, which is exactly this table.
    if attributes.get(attribute).is_none() {
        return Err(no_attribute(region));
    }
    let (message, result) = match request {
        Request::Value => {
            let value = attributes.value(attribute);
            (
                Component::translate(
                    "commands.attribute.value.get.success",
                    [
                        description(attribute).into(),
                        display(region, target).into(),
                        TranslateArg::from(value),
                    ],
                ),
                (value * scale(parsed)) as i32,
            )
        }
        Request::BaseGet => {
            let value = attributes.base(attribute);
            (
                Component::translate(
                    "commands.attribute.base_value.get.success",
                    [
                        description(attribute).into(),
                        display(region, target).into(),
                        TranslateArg::from(value),
                    ],
                ),
                (value * scale(parsed)) as i32,
            )
        }
        Request::BaseSet => {
            let value = parsed
                .get("value")
                .and_then(Value::as_double)
                .ok_or_else(|| fail("command.failed"))?;
            if let Some(instance) = attributes.instance(attribute)
                && instance.base != value
            {
                instance.base = value;
                instance.touch_sync();
            }
            store(region, target, attribute, attributes);
            (
                Component::translate(
                    "commands.attribute.base_value.set.success",
                    [
                        description(attribute).into(),
                        display(region, target).into(),
                        TranslateArg::from(value),
                    ],
                ),
                1,
            )
        }
        Request::BaseReset => {
            // `AttributeMap.resetBaseValue`：实例已经建过才改回 supplier 的基础值。
            // `AttributeMap.resetBaseValue`: only an existing instance goes back to the
            // supplier's base.
            let default = supplier_of(region, target)
                .map_or(attributes.base(attribute), |supplier| {
                    supplier.base(attribute)
                });
            if let Some(instance) = attributes
                .entries
                .iter_mut()
                .find(|entry| entry.id == attribute && entry.instantiated)
                && instance.base != default
            {
                instance.base = default;
                instance.touch_sync();
                attributes.touch();
            }
            let value = attributes.base(attribute);
            store(region, target, attribute, attributes);
            (
                Component::translate(
                    "commands.attribute.base_value.reset.success",
                    [
                        description(attribute).into(),
                        display(region, target).into(),
                        TranslateArg::from(value),
                    ],
                ),
                1,
            )
        }
        Request::Add(operation) => {
            let name = modifier_id.ok_or_else(|| fail("command.failed"))?;
            let amount = parsed
                .get("value")
                .and_then(Value::as_double)
                .ok_or_else(|| fail("command.failed"))?;
            let instance = attributes
                .instance(attribute)
                .ok_or_else(|| no_attribute(region))?;
            if modifier_of(instance, &name).is_some() {
                return Err(fail_with(
                    "commands.attribute.failed.modifier_already_present",
                    [
                        TranslateArg::from(name.clone()),
                        description(attribute).into(),
                        display(region, target).into(),
                    ],
                ));
            }
            instance.modifiers.push(Modifier {
                id: name.clone(),
                amount,
                operation,
                permanent: true,
            });
            instance.touch_sync();
            store(region, target, attribute, attributes);
            (
                Component::translate(
                    "commands.attribute.modifier.add.success",
                    [
                        Component::text(name).into(),
                        description(attribute).into(),
                        display(region, target).into(),
                    ],
                ),
                1,
            )
        }
        Request::Remove => {
            let name = modifier_id.ok_or_else(|| fail("command.failed"))?;
            let instance = attributes
                .instance(attribute)
                .ok_or_else(|| no_attribute(region))?;
            if !instance.remove_modifier(&name) {
                return Err(no_modifier(region, &name));
            }
            instance.touch_sync();
            store(region, target, attribute, attributes);
            (
                Component::translate(
                    "commands.attribute.modifier.remove.success",
                    [
                        Component::text(name).into(),
                        description(attribute).into(),
                        display(region, target).into(),
                    ],
                ),
                1,
            )
        }
        Request::ModifierGet => {
            let name = modifier_id.ok_or_else(|| fail("command.failed"))?;
            // `AttributeMap.hasModifier`：没建过实例时 supplier 的缺省实例里没有修饰符。
            // `AttributeMap.hasModifier`: before an instance exists the supplier's default
            // instance has no modifiers.
            let amount = attributes
                .get(attribute)
                .filter(|instance| instance.instantiated)
                .and_then(|instance| modifier_of(instance, &name))
                .map(|modifier| modifier.amount);
            let Some(amount) = amount else {
                return Err(no_modifier(region, &name));
            };
            (
                Component::translate(
                    "commands.attribute.modifier.value.get.success",
                    [
                        Component::text(name).into(),
                        description(attribute).into(),
                        display(region, target).into(),
                        TranslateArg::from(amount),
                    ],
                ),
                (amount * scale(parsed)) as i32,
            )
        }
    };
    feedback::success(region, id, message, false);
    feedback::set_result(result);
    Ok(())
}

macro_rules! action {
    ($name:ident, $request:expr) => {
        pub(crate) fn $name(
            _port: &mut GlobalPort<'_>,
            region: &mut CommandWorld<'_>,
            id: PlayerId,
            parsed: &ParsedCommand,
        ) -> Result<(), CommandFail> {
            run(region, id, parsed, $request)
        }
    };
}

action!(value, Request::Value);
action!(base_get, Request::BaseGet);
action!(base_set, Request::BaseSet);
action!(base_reset, Request::BaseReset);
action!(add_value, Request::Add(Operation::AddValue));
action!(
    add_multiplied_base,
    Request::Add(Operation::AddMultipliedBase)
);
action!(
    add_multiplied_total,
    Request::Add(Operation::AddMultipliedTotal)
);
action!(remove, Request::Remove);
action!(modifier_get, Request::ModifierGet);

thread_local! {
    /// 一次补全计算期间 `modifier remove|value get <id>` 的候选：目标这个属性上的修饰符 ID。
    ///
    /// Candidates of `modifier remove|value get <id>` during one suggestion computation:
    /// the modifier ids on the target's attribute.
    static SUGGESTING: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
}

/// 准备 `modifier remove|value get` 的补全候选：这一行是 `attribute <目标> <属性> ...` 时
/// 按来源解析目标和属性，取那个属性上全部修饰符的 ID（官方 `getAttributeModifiers`）。
///
/// Prepare the `modifier remove|value get` candidates: when the line is
/// `attribute <target> <attribute> ...`, resolve the target and the attribute for the
/// source and take every modifier id on that attribute (official `getAttributeModifiers`).
pub(crate) fn while_suggesting<T>(
    world: &impl Dims,
    id: PlayerId,
    line: &str,
    compute: impl FnOnce() -> T,
) -> T {
    let candidates = line
        .strip_prefix("attribute ")
        .and_then(|rest| {
            let mut reader = mc_bamboo_command::StringReader::new(rest);
            let Value::Entity(selector) =
                mc_bamboo_command::argument::entity::parse_entity(&mut reader, true, false).ok()?
            else {
                return None;
            };
            reader.skip_whitespace();
            let name = mc_bamboo_command::ArgumentType::Resource {
                registry: "minecraft:attribute",
            }
            .parse(&mut reader)
            .ok()?;
            let attribute = name.as_str().and_then(attribute::by_name)?;
            let target = select::one_target(world, id, source::level(world, id), &selector).ok()?;
            let attributes = attributes_of(world.holder(target), target)?;
            let instance = attributes.get(attribute)?;
            Some(
                instance
                    .modifiers
                    .iter()
                    .map(|modifier| modifier.id.clone())
                    .collect(),
            )
        })
        .unwrap_or_default();
    SUGGESTING.with(|cell| *cell.borrow_mut() = candidates);
    let result = compute();
    SUGGESTING.with(|cell| cell.borrow_mut().clear());
    result
}

/// 官方 `SharedSuggestionProvider.suggestResource(getAttributeModifiers(...))`。
///
/// Official `SharedSuggestionProvider.suggestResource(getAttributeModifiers(...))`.
pub(crate) fn suggest_modifiers(
    _arguments: &[(String, Value)],
    lower: &str,
    out: &mut Vec<String>,
) {
    SUGGESTING.with(|cell| {
        for id in cell.borrow().iter() {
            suggest_identifier(id, lower, out);
        }
    });
}

#[cfg(test)]
mod tests;
