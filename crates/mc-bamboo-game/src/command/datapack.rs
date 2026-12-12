//! `/datapack` 和 `/reload`（官方 `DataPackCommand`、`ReloadCommand`）。
//!
//! 建包在主控命令动作中完成。启用和禁用发出重载请求；发现包和加载在后台线程，结果在之后某一刻的
//! 刻首换进来（`docs/datapack-design.md` 第 2.3 节）。
//!
//! `/datapack` and `/reload` (official `DataPackCommand` and `ReloadCommand`).
//!
//! Pack creation completes on the controller. Enable and disable request a reload; discovery and
//! loading happen on a background thread and the result is swapped in at the start of a
//! later tick (`docs/datapack-design.md`, section 2.3).

use mc_bamboo_command::{ParsedCommand, Value};
use mc_bamboo_datapack::Pack;
use mc_bamboo_protocol::text::Component;

use crate::command::CommandWorld;
use crate::{
    command::{
        feedback::{self, CommandFail, fail, fail_with},
        function::format_list,
    },
    datapack::{self, Selection, exec::Bound},
    global::Global,
    inbound::PlayerId,
    region::Region,
};

/// 官方 `DataPackCommand.getPack`。
///
/// Official `DataPackCommand.getPack`.
fn pack(
    global: &Global,
    parsed: &ParsedCommand,
    argument: &str,
    enabling: bool,
) -> Result<Pack, CommandFail> {
    let id = parsed
        .get(argument)
        .and_then(Value::as_str)
        .ok_or_else(|| fail("command.failed"))?;
    let repository = &global.packs.repository;
    let name = || id.to_owned().into();
    let Some(pack) = repository.pack(id) else {
        // 默认特性下内置实验包仍可按名查询，不能选中。
        // Built-in experiments are known by name but unavailable with default flags.
        if matches!(
            id,
            "minecart_improvements" | "redstone_experiments" | "trade_rebalance"
        ) {
            return Err(if enabling {
                fail_with(
                    "commands.datapack.enable.failed.no_flags",
                    [name(), format!("minecraft:{id}").into()],
                )
            } else {
                fail_with("commands.datapack.disable.failed", [name()])
            });
        }
        return Err(fail_with("commands.datapack.unknown", [name()]));
    };
    let enabled = global.packs.is_selected(id);
    if enabling && enabled {
        return Err(fail_with("commands.datapack.enable.failed", [name()]));
    }
    if !enabling && !enabled {
        return Err(fail_with("commands.datapack.disable.failed", [name()]));
    }
    if !pack.features_enabled() {
        return Err(fail_with(
            "commands.datapack.enable.failed.no_flags",
            [name(), pack.missing_features().join(", ").into()],
        ));
    }
    Ok(pack.clone())
}

/// 官方 `DataPackCommand.enablePack`：`place` 把包插进选中表。
///
/// Official `DataPackCommand.enablePack`: `place` inserts the pack into the selection.
fn enable_with(
    global: &mut Global,
    region: &mut Region,
    id: PlayerId,
    parsed: &ParsedCommand,
    place: impl FnOnce(&Global, &mut Vec<String>, &Pack) -> Result<(), CommandFail>,
) -> Result<(), CommandFail> {
    let pack = pack(global, parsed, "name", true)?;
    let mut selected = global.packs.selection();
    place(global, &mut selected, &pack)?;
    let message = Component::translate(
        "commands.datapack.modify.enable",
        [datapack::chat_link(&pack, true).into()],
    );
    feedback::success(region, id, message, true);
    // 官方 `enablePack` 返回启用后选中的包数。
    // Official `enablePack` returns the number of selected packs afterwards.
    feedback::set_count(selected.len());
    let source = Bound::current(region, id);
    global
        .packs
        .request_reload(Selection::Explicit(selected), source);
    Ok(())
}

/// `enable <name>`：按包的默认位置插入。
///
/// `enable <name>`: insert at the pack's default position.
pub(crate) fn enable(
    global: &mut Global,
    region: &mut CommandWorld<'_>,
    id: PlayerId,
    parsed: &ParsedCommand,
) -> Result<(), CommandFail> {
    enable_with(global, region, id, parsed, |global, selected, pack| {
        let index = global.packs.repository.default_position(pack, selected);
        selected.insert(index, pack.id.clone());
        Ok(())
    })
}

/// `existing` 在选中表里的下标。它必须已经启用（官方 `getPack(c, "existing", false)`）。
///
/// The index of `existing` in the selection. It must be enabled (official
/// `getPack(c, "existing", false)`).
fn existing_index(
    global: &Global,
    parsed: &ParsedCommand,
    selected: &[String],
) -> Result<usize, CommandFail> {
    let existing = pack(global, parsed, "existing", false)?;
    selected
        .iter()
        .position(|id| *id == existing.id)
        .ok_or_else(|| fail("command.failed"))
}

pub(crate) fn enable_after(
    global: &mut Global,
    region: &mut CommandWorld<'_>,
    id: PlayerId,
    parsed: &ParsedCommand,
) -> Result<(), CommandFail> {
    enable_with(global, region, id, parsed, |global, selected, pack| {
        let index = existing_index(global, parsed, selected)?;
        selected.insert(index + 1, pack.id.clone());
        Ok(())
    })
}

pub(crate) fn enable_before(
    global: &mut Global,
    region: &mut CommandWorld<'_>,
    id: PlayerId,
    parsed: &ParsedCommand,
) -> Result<(), CommandFail> {
    enable_with(global, region, id, parsed, |global, selected, pack| {
        let index = existing_index(global, parsed, selected)?;
        selected.insert(index, pack.id.clone());
        Ok(())
    })
}

pub(crate) fn enable_last(
    global: &mut Global,
    region: &mut CommandWorld<'_>,
    id: PlayerId,
    parsed: &ParsedCommand,
) -> Result<(), CommandFail> {
    enable_with(global, region, id, parsed, |_, selected, pack| {
        selected.push(pack.id.clone());
        Ok(())
    })
}

pub(crate) fn enable_first(
    global: &mut Global,
    region: &mut CommandWorld<'_>,
    id: PlayerId,
    parsed: &ParsedCommand,
) -> Result<(), CommandFail> {
    enable_with(global, region, id, parsed, |_, selected, pack| {
        selected.insert(0, pack.id.clone());
        Ok(())
    })
}

/// 官方 `DataPackCommand.disablePack`。
///
/// Official `DataPackCommand.disablePack`.
pub(crate) fn disable(
    global: &mut Global,
    region: &mut CommandWorld<'_>,
    id: PlayerId,
    parsed: &ParsedCommand,
) -> Result<(), CommandFail> {
    let pack = pack(global, parsed, "name", false)?;
    let mut selected = global.packs.selection();
    selected.retain(|selected| *selected != pack.id);
    // 官方这里传的也是 `getChatLink(true)`。
    // The official code also passes `getChatLink(true)` here.
    let message = Component::translate(
        "commands.datapack.modify.disable",
        [datapack::chat_link(&pack, true).into()],
    );
    feedback::success(region, id, message, true);
    // 官方 `disablePack` 返回停用后选中的包数。
    // Official `disablePack` returns the number of selected packs afterwards.
    feedback::set_count(selected.len());
    let source = Bound::current(region, id);
    global
        .packs
        .request_reload(Selection::Explicit(selected), source);
    Ok(())
}

/// 官方 `listEnabledPacks`。官方先 `repository.reload()` 重新读盘；Bamboo 的世界线程不读盘，
/// 列的是上一次发现的结果（`/reload` 会重新发现）。
///
/// Official `listEnabledPacks`. The official code rereads the disk with
/// `repository.reload()` first; Bamboo's world thread does no disk IO, so this lists the
/// last discovery (`/reload` rediscovers).
fn list_enabled_message(global: &Global) -> (Component, usize) {
    let packs: Vec<Component> = global
        .packs
        .selection()
        .iter()
        .filter_map(|id| global.packs.repository.pack(id))
        .map(|pack| datapack::chat_link(pack, true))
        .collect();
    let count = packs.len();
    if packs.is_empty() {
        return (
            Component::translate("commands.datapack.list.enabled.none", []),
            count,
        );
    }
    (
        Component::translate(
            "commands.datapack.list.enabled.success",
            [(count as i32).into(), format_list(packs).into()],
        ),
        count,
    )
}

/// 官方 `listAvailablePacks`：没选中、而且要求的 feature flag 都开着的包。
///
/// Official `listAvailablePacks`: packs that are not selected and whose requested feature
/// flags are all enabled.
fn list_available_message(global: &Global) -> (Component, usize) {
    let repository = &global.packs.repository;
    let packs: Vec<Component> = repository
        .available()
        .filter(|pack| !global.packs.is_selected(&pack.id) && pack.features_enabled())
        .map(|pack| datapack::chat_link(pack, false))
        .collect();
    let count = packs.len();
    if packs.is_empty() {
        return (
            Component::translate("commands.datapack.list.available.none", []),
            count,
        );
    }
    (
        Component::translate(
            "commands.datapack.list.available.success",
            [(count as i32).into(), format_list(packs).into()],
        ),
        count,
    )
}

pub(crate) fn list(
    global: &mut Global,
    region: &mut CommandWorld<'_>,
    id: PlayerId,
    _parsed: &ParsedCommand,
) -> Result<(), CommandFail> {
    global.packs.repository.list_created();
    let (enabled, enabled_count) = list_enabled_message(global);
    feedback::success(region, id, enabled, false);
    let (available, available_count) = list_available_message(global);
    feedback::success(region, id, available, false);
    // 官方 `listPacks` 返回两个列表的条数之和。
    // Official `listPacks` returns the sum of both list sizes.
    feedback::set_count(enabled_count + available_count);
    Ok(())
}

pub(crate) fn list_available(
    global: &mut Global,
    region: &mut CommandWorld<'_>,
    id: PlayerId,
    _parsed: &ParsedCommand,
) -> Result<(), CommandFail> {
    global.packs.repository.list_created();
    let (message, count) = list_available_message(global);
    feedback::success(region, id, message, false);
    feedback::set_count(count);
    Ok(())
}

pub(crate) fn list_enabled(
    global: &mut Global,
    region: &mut CommandWorld<'_>,
    id: PlayerId,
    _parsed: &ParsedCommand,
) -> Result<(), CommandFail> {
    global.packs.repository.list_created();
    let (message, count) = list_enabled_message(global);
    feedback::success(region, id, message, false);
    feedback::set_count(count);
    Ok(())
}

pub(crate) fn create(
    global: &mut Global,
    region: &mut CommandWorld<'_>,
    id: PlayerId,
    parsed: &ParsedCommand,
) -> Result<(), CommandFail> {
    let name = parsed
        .get("id")
        .and_then(Value::as_str)
        .ok_or_else(|| fail("command.failed"))?;
    let description =
        super::text::resolved_component(global.scoreboard(), region, id, parsed, "description")?;
    let encoded = mc_bamboo_protocol::components::archive::text::encode(&description, 0).map_err(
        |error| {
            fail_with(
                "commands.datapack.create.metadata_encode_failure",
                [name.to_owned().into(), error.to_string().into()],
            )
        },
    )?;
    global
        .packs
        .repository
        .create_pack(name, &crate::loot_stacks::dyn_to_json(&encoded))
        .map_err(|error| fail_with(error.translation_key(), [name.to_owned().into()]))?;
    feedback::success(
        region,
        id,
        Component::translate("commands.datapack.create.success", [name.to_owned().into()]),
        true,
    );
    feedback::set_result(1);
    Ok(())
}

/// 官方 `ReloadCommand`：先发成功反馈，再重载「当前选中的，加上新出现且没被禁用的包」。
///
/// Official `ReloadCommand`: send the success feedback, then reload the current selection
/// plus new packs that are not disabled.
pub(crate) fn reload(
    global: &mut Global,
    region: &mut CommandWorld<'_>,
    id: PlayerId,
    _parsed: &ParsedCommand,
) -> Result<(), CommandFail> {
    feedback::success(
        region,
        id,
        Component::translate("commands.reload.success", []),
        true,
    );
    // 官方 `ReloadCommand` 成功也返回 0。
    // Official `ReloadCommand` returns 0 even on success.
    feedback::set_result(0);
    let source = Bound::current(region, id);
    global.packs.request_reload(Selection::Discover, source);
    Ok(())
}
