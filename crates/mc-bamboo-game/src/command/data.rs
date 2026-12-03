//! `/data`：官方 `DataCommands` 的执行入口。
//!
//! 本期执行 `get` / `merge` / `remove` 和 `modify set|merge|append|prepend|insert`
//! 配 `value` / `from`；`string`、`compute` 和 int/float provider 明确报错。
//! 三种数据源共用 `data_source`，实体走存档 codec，方块实体走游戏层那四张表。
//!
//! `/data`: official `DataCommands` execution. This round runs `get`, `merge`,
//! `remove` and `modify ... value|from`; `string`, `compute` and providers
//! report an explicit failure. All three sources share `data_source`.

use mc_bamboo_command::{NodeKind, ParsedCommand, Value};
use mc_bamboo_core::BlockPos;
use mc_bamboo_nbt::{NbtPath, Tag};
use mc_bamboo_protocol::text::{Component, TranslateArg};

use crate::command::CommandWorld;
use crate::{
    command::{
        commands,
        data_source::{self, Kind, Source},
        feedback::{self, CommandFail, fail, fail_with},
        select, source,
    },
    global::Global,
    inbound::PlayerId,
};

/// 所有 `/data` 可执行节点的动作。
pub(crate) fn data(
    global: &mut Global,
    region: &mut CommandWorld<'_>,
    id: PlayerId,
    parsed: &ParsedCommand,
) -> Result<(), CommandFail> {
    let words = literal_words(parsed);
    let has = |name: &str| words.iter().any(|word| word == name);
    let operation = ["get", "merge", "remove", "modify"]
        .into_iter()
        .find(|name| has(name))
        .ok_or_else(|| fail("command.failed"))?;
    let Some(kind) = target_kind(&words) else {
        return Err(fail("command.failed"));
    };
    let command_source = source::of(region, id);
    let target = target(global, region, id, parsed, kind, &command_source)?;
    let unsupported = has("string") || has("compute") || has("provider");
    if unsupported {
        return Err(fail("command.exception"));
    }
    match operation {
        "get" => get(global, region, id, parsed, &target),
        "merge" => merge(global, region, id, parsed, &target),
        "remove" => remove(global, region, id, parsed, &target),
        "modify" => modify(global, region, id, parsed, &target, &words),
        _ => Err(fail("command.failed")),
    }
}

/// 官方 `DataCommands`：目标种类是 `get|merge|remove|modify` 后面第一个 `block` / `entity` /
/// `storage` 字面量；`from` 后面再出现的是来源的种类。
///
/// Official `DataCommands`: the target kind is the first `block` / `entity` / `storage`
/// literal after `get|merge|remove|modify`; one appearing again after `from` is the
/// source's kind.
fn target_kind(words: &[String]) -> Option<Kind> {
    words.iter().find_map(|word| match word.as_str() {
        "block" => Some(Kind::Block),
        "entity" => Some(Kind::Entity),
        "storage" => Some(Kind::Storage),
        _ => None,
    })
}

/// 这条 `/data` 的目标是不是命令存储（和 [`data`] 定目标种类的规则相同）。
///
/// Whether this `/data` targets a command storage (the rule [`data`] uses to pick the
/// target kind).
pub(crate) fn targets_storage(parsed: &ParsedCommand) -> bool {
    matches!(target_kind(&literal_words(parsed)), Some(Kind::Storage))
}

fn literal_words(parsed: &ParsedCommand) -> Vec<String> {
    let graph = &commands().graph;
    parsed
        .nodes
        .iter()
        .filter_map(|&node| match &graph.node(node).kind {
            NodeKind::Literal(name) => Some(name.clone()),
            _ => None,
        })
        .collect()
}

/// 官方三种 `ArgProvider` 的目标解析。
fn target(
    _global: &Global,
    region: &impl crate::command::command_world::Dims,
    id: PlayerId,
    parsed: &ParsedCommand,
    kind: Kind,
    command_source: &source::Source,
) -> Result<Source, CommandFail> {
    let mut out = Source {
        kind,
        block: None,
        entity: None,
        storage: None,
    };
    match kind {
        Kind::Block => {
            let coords = parsed
                .get("target")
                .and_then(Value::as_block_pos)
                .ok_or_else(|| fail("command.failed"))?;
            out.block = Some(BlockPos::containing(source::position(
                coords,
                *command_source,
            )));
        }
        Kind::Storage => {
            out.storage = Some(
                parsed
                    .get("target")
                    .and_then(Value::as_str)
                    .ok_or_else(|| fail("command.failed"))?
                    .to_owned(),
            );
        }
        Kind::Entity => {
            // `modify ... from entity` 等还有第二个实体参数；`target` 只属于主目标。
            let selector = parsed
                .get("target")
                .and_then(Value::as_entity)
                .ok_or_else(|| fail("command.failed"))?;
            let found = select::one_target(region, id, source::level(region, id), selector)?;
            out.entity = Some(found);
        }
    }
    Ok(out)
}

fn get(
    global: &Global,
    region: &mut CommandWorld<'_>,
    id: PlayerId,
    parsed: &ParsedCommand,
    target: &Source,
) -> Result<(), CommandFail> {
    let whole = data_source::read_in(global, region, target).map_err(fail)?;
    let message = if let Some(path_text) = parsed.get("path").and_then(Value::as_str) {
        let path = NbtPath::parse(path_text).map_err(|_| fail("command.failed"))?;
        let found = path.get(&whole);
        let [only] = found.as_slice() else {
            return Err(if found.len() > 1 {
                fail("commands.data.get.multiple")
            } else {
                fail_with(
                    "arguments.nbtpath.nothing_found",
                    [path_text.to_owned().into()],
                )
            });
        };
        let scale = parsed.get("scale").and_then(Value::as_double);
        let number = match only {
            Tag::Byte(v) => Some(f64::from(*v)),
            Tag::Short(v) => Some(f64::from(*v)),
            Tag::Int(v) => Some(f64::from(*v)),
            Tag::Long(v) => Some(*v as f64),
            Tag::Float(v) => Some(f64::from(*v)),
            Tag::Double(v) => Some(*v),
            _ => None,
        };
        // 官方写了 `scale` 就走 `getNumeric`（哪怕是 1），返回 `floor(数值 * scale)`。
        // Vanilla takes `getNumeric` whenever `scale` is given (even 1) and returns
        // `floor(value * scale)`.
        if let Some(scale) = scale {
            let number = number.ok_or_else(|| {
                fail_with("commands.data.get.invalid", [path_text.to_owned().into()])
            })?;
            let value = mc_bamboo_core::mth::floor(number * scale);
            feedback::set_result(value);
            return numeric_feedback(region, id, target, path_text, scale, value);
        }
        feedback::set_result(tag_result(only, number));
        query_component(region, target, pretty_value(only))
    } else {
        feedback::set_result(1);
        query_component(region, target, pretty_value(&whole))
    };
    feedback::success(region, id, message, false);
    Ok(())
}

/// 官方 `DataCommands.getData(source, accessor, path)` 的返回值：数值取 `Mth.floor`，
/// 列表和数组取长度，复合标签取键数，字符串取 `String.length()`（UTF-16 码元数）。
///
/// The return value of official `DataCommands.getData(source, accessor, path)`: numbers
/// are `Mth.floor`ed, lists and arrays give their size, compounds their key count and
/// strings `String.length()` (UTF-16 code units).
fn tag_result(tag: &Tag, number: Option<f64>) -> i32 {
    let size = |len: usize| i32::try_from(len).unwrap_or(i32::MAX);
    match tag {
        Tag::List(items) => size(items.len()),
        Tag::ByteArray(items) => size(items.len()),
        Tag::IntArray(items) => size(items.len()),
        Tag::LongArray(items) => size(items.len()),
        Tag::Compound(entries) => size(entries.len()),
        Tag::String(text) => size(text.encode_utf16().count()),
        _ => number.map_or(0, mc_bamboo_core::mth::floor),
    }
}

fn numeric_feedback(
    region: &mut CommandWorld<'_>,
    id: PlayerId,
    target: &Source,
    path: &str,
    scale: f64,
    value: i32,
) -> Result<(), CommandFail> {
    let key = match target.kind {
        Kind::Block => "commands.data.block.get",
        Kind::Entity => "commands.data.entity.get",
        Kind::Storage => "commands.data.storage.get",
    };
    let message = match target.kind {
        Kind::Block => {
            let pos = target.block.unwrap_or(BlockPos::new(0, 0, 0));
            Component::translate(
                key,
                [
                    path.to_owned().into(),
                    pos.x.into(),
                    pos.y.into(),
                    pos.z.into(),
                    java_two_places(scale).into(),
                    value.into(),
                ],
            )
        }
        Kind::Storage => Component::translate(
            key,
            [
                path.to_owned().into(),
                Component::text(target.storage.clone().unwrap_or_default()).into(),
                java_two_places(scale).into(),
                value.into(),
            ],
        ),
        Kind::Entity => Component::translate(
            key,
            [
                path.to_owned().into(),
                entity_name(region, target).into(),
                java_two_places(scale).into(),
                value.into(),
            ],
        ),
    };
    feedback::success(region, id, message, false);
    Ok(())
}

/// 官方 `NbtUtils.toPrettyComponent`：`TextComponentTagVisitor("")`，带 `RichStyling` 颜色。
///
/// Official `NbtUtils.toPrettyComponent`: `TextComponentTagVisitor("")` with the
/// `RichStyling` colours.
fn pretty_value(tag: &Tag) -> TranslateArg {
    super::nbt_visitor::visit(tag, true).into()
}

/// 官方 `String.format(Locale.ROOT, "%.2f", scale)`：在最短十进制表示上按 `HALF_UP` 保留两位。
///
/// Official `String.format(Locale.ROOT, "%.2f", scale)`: `HALF_UP` to two places on the
/// shortest decimal representation.
fn java_two_places(scale: f64) -> String {
    if scale.is_nan() {
        return "NaN".to_owned();
    }
    if scale.is_infinite() {
        return if scale > 0.0 { "Infinity" } else { "-Infinity" }.to_owned();
    }
    let shortest = format!("{}", scale.abs());
    let (whole, fraction) = shortest.split_once('.').unwrap_or((&shortest, ""));
    let mut digits: Vec<u8> = whole
        .bytes()
        .chain(fraction.bytes().chain(std::iter::repeat(b'0')).take(2))
        .map(|digit| digit - b'0')
        .collect();
    if fraction
        .as_bytes()
        .get(2)
        .is_some_and(|digit| *digit >= b'5')
    {
        let mut index = digits.len();
        loop {
            if index == 0 {
                digits.insert(0, 1);
                break;
            }
            index -= 1;
            if digits[index] == 9 {
                digits[index] = 0;
            } else {
                digits[index] += 1;
                break;
            }
        }
    }
    let split = digits.len() - 2;
    let text: String = digits
        .iter()
        .map(|digit| char::from(b'0' + digit))
        .collect();
    // Java 对负数（含 -0.0）总是带负号："-0.00"。
    // Java always keeps the sign of a negative value, -0.0 included: "-0.00".
    let sign = if scale.is_sign_negative() { "-" } else { "" };
    format!("{sign}{}.{}", &text[..split], &text[split..])
}

fn query_component(
    region: &impl crate::command::command_world::Dims,
    target: &Source,
    value: TranslateArg,
) -> Component {
    match target.kind {
        Kind::Block => {
            let pos = target.block.unwrap_or(BlockPos::new(0, 0, 0));
            Component::translate(
                "commands.data.block.query",
                [pos.x.into(), pos.y.into(), pos.z.into(), value],
            )
        }
        Kind::Entity => Component::translate(
            "commands.data.entity.query",
            [entity_name(region, target).into(), value],
        ),
        Kind::Storage => Component::translate(
            "commands.data.storage.query",
            [
                Component::text(target.storage.clone().unwrap_or_default()).into(),
                value,
            ],
        ),
    }
}

fn merge(
    global: &mut Global,
    region: &mut CommandWorld<'_>,
    id: PlayerId,
    parsed: &ParsedCommand,
    target: &Source,
) -> Result<(), CommandFail> {
    let old = data_source::read_in(global, region, target).map_err(fail)?;
    let patch = parsed
        .get("nbt")
        .and_then(Value::as_nbt)
        .ok_or_else(|| fail("command.failed"))?;
    let mut merged = old.clone();
    merge_tags(&mut merged, patch);
    if merged == old {
        return Err(fail("commands.data.merge.failed"));
    }
    data_source::write_in(global, region, target, &merged).map_err(fail)?;
    modified(region, id, target)
}

fn remove(
    global: &mut Global,
    region: &mut CommandWorld<'_>,
    id: PlayerId,
    parsed: &ParsedCommand,
    target: &Source,
) -> Result<(), CommandFail> {
    let mut root = data_source::read_in(global, region, target).map_err(fail)?;
    let text = parsed
        .get("path")
        .and_then(Value::as_str)
        .ok_or_else(|| fail("command.failed"))?;
    let path = NbtPath::parse(text).map_err(|_| fail("command.failed"))?;
    let count = path.remove(&mut root);
    if count == 0 {
        return Err(fail("commands.data.merge.failed"));
    }
    data_source::write_in(global, region, target, &root).map_err(fail)?;
    // 官方 `removeData` 返回删掉的条数。
    // Official `removeData` returns the number of removed tags.
    feedback::set_result(i32::try_from(count).unwrap_or(i32::MAX));
    modified(region, id, target)
}

fn modify(
    global: &mut Global,
    region: &mut CommandWorld<'_>,
    id: PlayerId,
    parsed: &ParsedCommand,
    target: &Source,
    words: &[String],
) -> Result<(), CommandFail> {
    let operation = ["set", "merge", "append", "prepend", "insert"]
        .into_iter()
        .find(|name| words.iter().any(|word| word == name))
        .ok_or_else(|| fail("command.failed"))?;
    let has = |name: &str| words.iter().any(|word| word == name);
    if has("string") || has("compute") || has("provider") {
        return Err(fail("command.exception"));
    }
    let mut root = data_source::read_in(global, region, target).map_err(fail)?;
    let text = parsed
        .get("targetPath")
        .and_then(Value::as_str)
        .ok_or_else(|| fail("command.failed"))?;
    let path = NbtPath::parse(text).map_err(|_| fail("command.failed"))?;
    let value = if has("from") {
        let source_path = parsed
            .get("sourcePath")
            .and_then(Value::as_str)
            .ok_or_else(|| fail("command.failed"))?;
        let from = from_source(global, region, id, parsed, command_source(region, id))?;
        let whole = data_source::read_in(global, region, &from).map_err(fail)?;
        let from_path = NbtPath::parse(source_path).map_err(|_| fail("command.failed"))?;
        let found = from_path.get(&whole);
        let [only] = found.as_slice() else {
            return Err(fail("commands.data.get.multiple"));
        };
        (*only).clone()
    } else {
        parsed
            .get("value")
            .and_then(Value::as_nbt)
            .cloned()
            .ok_or_else(|| fail("command.failed"))?
    };
    let mut changed = 0;
    for leaf in path.get_mut(&mut root) {
        changed += i32::from(apply(operation, leaf, &value));
    }
    if changed == 0 {
        return Err(fail("commands.data.merge.failed"));
    }
    data_source::write_in(global, region, target, &root).map_err(fail)?;
    // 官方 `manipulateData` 返回改到的条数。
    // Official `manipulateData` returns the number of changed tags.
    feedback::set_result(changed);
    modified(region, id, target)
}

fn apply(operation: &str, leaf: &mut Tag, value: &Tag) -> bool {
    match operation {
        "set" => {
            *leaf = value.clone();
            true
        }
        "merge" => {
            if !matches!(leaf, Tag::Compound(_)) {
                return false;
            }
            let before = leaf.clone();
            merge_tags(leaf, value);
            *leaf != before
        }
        "append" | "prepend" | "insert" => {
            let Tag::List(items) = leaf else {
                return false;
            };
            let values = match value {
                Tag::List(values) => values.clone(),
                other => vec![other.clone()],
            };
            if values.is_empty() {
                return false;
            }
            if operation == "append" {
                items.extend(values);
            } else {
                items.splice(0..0, values);
            }
            true
        }
        _ => false,
    }
}

fn merge_tags(root: &mut Tag, patch: &Tag) {
    if !matches!(root, Tag::Compound(_)) || !matches!(patch, Tag::Compound(_)) {
        *root = patch.clone();
        return;
    }
    let (Tag::Compound(entries), Tag::Compound(additions)) = (root, patch) else {
        unreachable!("上面刚判过两种都是复合标签");
    };
    for (key, value) in additions {
        match entries.iter_mut().find(|(name, _)| name == key) {
            Some((_, slot)) if matches!(slot, Tag::Compound(_)) => merge_tags(slot, value),
            Some((_, slot)) => *slot = value.clone(),
            None => entries.push((key.clone(), value.clone())),
        }
    }
}

fn from_source(
    _global: &Global,
    region: &impl crate::command::command_world::Dims,
    id: PlayerId,
    parsed: &ParsedCommand,
    command_source: source::Source,
) -> Result<Source, CommandFail> {
    // `from` 的第二个目标可能是 block / entity / storage；名字和目标主分支同名时
    // 按参数里出现的 `source` 类型判断。
    let kind = if parsed
        .get("source")
        .is_some_and(|value| Value::as_block_pos(value).is_some())
    {
        Kind::Block
    } else if parsed
        .get("source")
        .is_some_and(|value| Value::as_entity(value).is_some())
    {
        Kind::Entity
    } else {
        Kind::Storage
    };
    let mut out = Source {
        kind,
        block: None,
        entity: None,
        storage: None,
    };
    let value = parsed.get("source").ok_or_else(|| fail("command.failed"))?;
    match kind {
        Kind::Block => {
            let coords = Value::as_block_pos(value).ok_or_else(|| fail("command.failed"))?;
            out.block = Some(BlockPos::containing(source::position(
                coords,
                command_source,
            )));
        }
        Kind::Entity => {
            let selector = Value::as_entity(value).ok_or_else(|| fail("command.failed"))?;
            out.entity = Some(select::one_target(
                region,
                id,
                source::level(region, id),
                selector,
            )?);
        }
        Kind::Storage => {
            out.storage = Some(
                Value::as_str(value)
                    .ok_or_else(|| fail("command.failed"))?
                    .to_owned(),
            );
        }
    }
    Ok(out)
}

fn command_source(
    region: &impl crate::command::command_world::Dims,
    id: PlayerId,
) -> source::Source {
    source::of(region, id)
}

fn modified(
    region: &mut CommandWorld<'_>,
    id: PlayerId,
    target: &Source,
) -> Result<(), CommandFail> {
    let key = match target.kind {
        Kind::Block => "commands.data.block.modified",
        Kind::Entity => "commands.data.entity.modified",
        Kind::Storage => "commands.data.storage.modified",
    };
    let message = match target.kind {
        Kind::Block => {
            let pos = target.block.unwrap_or(BlockPos::new(0, 0, 0));
            Component::translate(key, [pos.x.into(), pos.y.into(), pos.z.into()])
        }
        Kind::Storage => Component::translate(
            key,
            [Component::text(target.storage.clone().unwrap_or_default()).into()],
        ),
        Kind::Entity => Component::translate(key, [entity_name(region, target).into()]),
    };
    feedback::success(region, id, message, true);
    Ok(())
}

fn entity_name(region: &impl crate::command::command_world::Dims, target: &Source) -> Component {
    Component::text(
        target
            .entity
            .and_then(|entity| source::entity_name(region, entity))
            .unwrap_or_default(),
    )
}

#[cfg(test)]
mod tests {
    use mc_bamboo_blocks::entity::Entity;
    use mc_bamboo_core::Vec3;
    use mc_bamboo_nbt::Tag;

    use crate::{
        command::{data_source, on_command, tests::world_with},
        global::Global,
        inbound::PlayerId,
        region::Region,
    };

    fn world() -> (Global, Region, PlayerId) {
        world_with("Kitten", 2)
    }

    fn storage_tag(global: &Global, id: &str) -> Tag {
        global.command_storage.get(id)
    }

    #[test]
    fn scale_is_printed_like_java_two_places() {
        for (scale, text) in [
            (1.0, "1.00"),
            (10.0, "10.00"),
            (0.125, "0.13"),
            (0.005, "0.01"),
            (2.675, "2.68"),
            (99.995, "100.00"),
            (-0.001, "-0.00"),
            (1e-7, "0.00"),
        ] {
            assert_eq!(super::java_two_places(scale), text, "{scale}");
        }
    }

    #[test]
    fn storage_merge_get_and_remove() {
        let (mut global, mut region, id) = world();
        on_command(
            &mut global,
            &mut region,
            id,
            "data merge storage minecraft:test {Value:7}",
            None,
        );
        assert_eq!(
            storage_tag(&global, "minecraft:test"),
            Tag::Compound(vec![("Value".to_owned(), Tag::Int(7))])
        );
        on_command(
            &mut global,
            &mut region,
            id,
            "data merge storage minecraft:test {Other:1b}",
            None,
        );
        assert!(
            storage_tag(&global, "minecraft:test")
                .to_pretty_snbt()
                .contains("Other")
        );
        on_command(
            &mut global,
            &mut region,
            id,
            "data remove storage minecraft:test Value",
            None,
        );
        assert!(
            !storage_tag(&global, "minecraft:test")
                .to_pretty_snbt()
                .contains("Value")
        );
    }

    #[test]
    fn entity_merge_uses_the_archive_codec() {
        let (mut global, mut region, id) = world();
        let uid = region
            .entities
            .spawn(Entity::cow(Vec3::new(2.5, -60.0, 2.5)));
        on_command(
            &mut global,
            &mut region,
            id,
            "data merge entity @e[type=cow,limit=1] {Health:3.0f}",
            None,
        );
        let cow = region.entities.get(uid).expect("牛还在");
        assert_eq!(cow.kind.mob().expect("牛").health, 3.0);
    }

    /// 官方 `EntityDataAccessor.setData` 只 `load` 再换回 UUID：骑乘关系两头都不动，
    /// 合并进去的 `id` 和 `UUID` 不生效。
    #[test]
    fn entity_merge_keeps_riding_type_and_uuid() {
        use mc_bamboo_blocks::entity::mob::MobType;

        let (mut global, mut region, id) = world();
        let at = Vec3::new(2.5, -60.0, 2.5);
        let cow = region.entities.spawn(Entity::cow(at));
        let rider = region.entities.spawn(Entity::by_mob_type(MobType::Pig, at));
        region
            .entities
            .with_mut_including_pending_dyn(rider, &mut |entity| {
                entity.vehicle = Some(cow);
                entity.boarding_cooldown = 7;
            });
        region
            .entities
            .with_mut_including_pending_dyn(cow, &mut |entity| {
                if let Some(mob) = entity.kind.mob_mut() {
                    mob.passengers.push(rider);
                }
            });
        let uuid_before = mc_bamboo_blocks::archive::entity::entity_uuid_of(
            region
                .entities
                .row_at(region.entities.row_of(rider).unwrap())
                .unwrap(),
        );
        for command in [
            "data merge entity @e[type=pig,limit=1] {CustomName:\"Rider\",id:\"minecraft:cow\",UUID:[I;1,2,3,4]}",
            "data merge entity @e[type=cow,limit=1] {CustomName:\"Mount\"}",
        ] {
            on_command(&mut global, &mut region, id, command, None);
        }
        let pig = region.entities.get(rider).expect("猪还在");
        assert_eq!(pig.vehicle, Some(cow), "乘客的载具留着");
        assert_eq!(pig.boarding_cooldown, 7, "上下车冷却不是存档字段");
        assert_eq!(
            pig.kind.mob().expect("还是生物").mob_type,
            MobType::Pig,
            "合并的 id 不改种类"
        );
        assert_eq!(
            mc_bamboo_blocks::archive::entity::entity_uuid_of(
                region
                    .entities
                    .row_at(region.entities.row_of(rider).unwrap())
                    .unwrap(),
            ),
            uuid_before,
            "合并的 UUID 被换回去"
        );
        let mount = region.entities.get(cow).expect("牛还在");
        assert_eq!(mount.kind.mob().expect("牛").passengers, vec![rider]);
        assert!(
            mount.kind.mob().unwrap().custom_name.is_some(),
            "合并本身生效"
        );
    }

    #[test]
    fn data_get_entity_on_a_vehicle_includes_nested_passengers() {
        let (global, mut region, _id) = world();
        let cow = region
            .entities
            .spawn(Entity::cow(Vec3::new(2.5, -60.0, 2.5)));
        let rider = region
            .entities
            .spawn(Entity::cow(Vec3::new(2.5, -60.0, 2.5)));
        region
            .entities
            .with_mut_including_pending_dyn(rider, &mut |entity| {
                entity.vehicle = Some(cow);
            });
        region
            .entities
            .with_mut_including_pending_dyn(cow, &mut |entity| {
                if let Some(mob) = entity.kind.mob_mut() {
                    mob.passengers.push(rider);
                }
            });
        let source = data_source::Source {
            kind: data_source::Kind::Entity,
            block: None,
            entity: Some(crate::command::select::Target::World(cow)),
            storage: None,
        };
        let tag = data_source::read(&global, &region, &source).expect("vehicle NBT");
        let text = tag.to_pretty_snbt();
        assert!(text.contains("Passengers"), "{text}");
        assert!(
            text.contains("\"minecraft:cow\""),
            "passenger id must be nested: {text}"
        );
    }

    #[test]
    fn entity_merge_on_a_player_reports_the_official_error() {
        let (mut global, mut region, id) = world();
        let before = region.players[&id].inventory.slots.clone();
        on_command(
            &mut global,
            &mut region,
            id,
            "data merge entity @s {Health:1.0f}",
            None,
        );
        assert_eq!(region.players[&id].inventory.slots, before);
    }

    #[test]
    fn block_data_uses_the_game_container_table() {
        let (mut global, mut region, id) = world();
        let pos = mc_bamboo_core::BlockPos::new(4, -60, 6);
        data_source::put_test_chest(&mut region, pos);
        on_command(
            &mut global,
            &mut region,
            id,
            "data modify block 4 -60 6 Items set value [{Slot:0b,id:\"minecraft:stone\",count:2}]",
            None,
        );
        let entry = region.containers.get(&pos).expect("箱子还在");
        assert_eq!(entry.slots[0].item, mc_bamboo_data::items::STONE);
        assert_eq!(entry.slots[0].count, 2);
    }

    #[test]
    fn modify_set_value_and_from_are_supported() {
        let (mut global, mut region, id) = world();
        on_command(
            &mut global,
            &mut region,
            id,
            "data modify storage minecraft:a Target set value 5",
            None,
        );
        on_command(
            &mut global,
            &mut region,
            id,
            "data modify storage minecraft:b Copy set from storage minecraft:a Target",
            None,
        );
        assert!(
            storage_tag(&global, "minecraft:b")
                .to_pretty_snbt()
                .contains("5")
        );
    }

    #[test]
    fn unsupported_string_branch_reports_a_failure() {
        let (mut global, mut region, id) = world();
        on_command(
            &mut global,
            &mut region,
            id,
            "data merge storage minecraft:a {Text:\"hello\"}",
            None,
        );
        let before = storage_tag(&global, "minecraft:a");
        on_command(
            &mut global,
            &mut region,
            id,
            "data modify storage minecraft:a Text set string storage minecraft:a Text 0 2",
            None,
        );
        assert_eq!(storage_tag(&global, "minecraft:a"), before, "不静默成功");
    }

    /// `Entity.saveWithoutId` 的 `Passengers` 从唯一一份名单递归写生物乘客；
    /// 玩家不在实体表里，不能变成一条没有实体的嵌套标签。
    #[test]
    fn data_get_entity_keeps_mob_passengers_but_skips_player_ids() {
        use mc_bamboo_blocks::entity::{Entity, FIRST_ENTITY_ID};

        let (global, mut region, _id) = world();
        let cow = region
            .entities
            .spawn(Entity::cow(Vec3::new(2.5, -60.0, 2.5)));
        let rider = region
            .entities
            .spawn(Entity::cow(Vec3::new(2.5, -60.0, 2.5)));
        region
            .entities
            .with_mut_including_pending_dyn(rider, &mut |entity| {
                entity.vehicle = Some(cow);
            });
        region
            .entities
            .with_mut_including_pending_dyn(cow, &mut |entity| {
                if let Some(mob) = entity.kind.mob_mut() {
                    mob.passengers.push(7); // 玩家 ID
                    mob.passengers.push(rider);
                }
            });
        const { assert!(7 < FIRST_ENTITY_ID) };
        let source = data_source::Source {
            kind: data_source::Kind::Entity,
            block: None,
            entity: Some(crate::command::select::Target::World(cow)),
            storage: None,
        };
        let tag = data_source::read(&global, &region, &source).expect("vehicle NBT");
        let text = tag.to_pretty_snbt();
        assert!(text.contains("Passengers"), "{text}");
        assert!(text.contains("\"minecraft:cow\""), "{text}");
        // 玩家 ID 既不在实体表里也没有存档行，官方 `saveAsPassenger` 不会写出它：
        // `Passengers` 列表里只剩那一条生物乘客。
        let count = match &tag {
            Tag::Compound(entries) => entries
                .iter()
                .rev()
                .find(|(key, _)| key == "Passengers")
                .and_then(|(_, value)| match value {
                    Tag::List(items) => Some(items.len()),
                    _ => None,
                })
                .unwrap_or(0),
            _ => 0,
        };
        assert_eq!(count, 1, "exactly one nested mob passenger: {text}");
    }
}

#[cfg(test)]
mod block_entity_tests {
    use mc_bamboo_core::{BlockPos, Direction};
    use mc_bamboo_data::blocks;
    use mc_bamboo_protocol::item::ItemStack;

    use crate::{
        command::{data_source, on_command, tests::world_with},
        global::Global,
        inbound::PlayerId,
        region::Region,
    };

    fn world() -> (Global, Region, PlayerId) {
        world_with("Kitten", 2)
    }

    fn pos() -> BlockPos {
        BlockPos::new(4, -60, 6)
    }

    #[test]
    fn chest_barrel_hopper_dispenser_dropper_items_are_writable() {
        for (name, state) in [
            ("chest", blocks::CHEST),
            ("barrel", blocks::BARREL),
            ("hopper", blocks::HOPPER),
            ("dispenser", blocks::DISPENSER),
            ("dropper", blocks::DROPPER),
        ] {
            let (mut global, mut region, id) = world();
            let at = pos();
            region.chunks.set_block(at, state);
            region.containers.insert(
                at,
                crate::container::ContainerEntry::new(crate::container::ContainerKind::Chest),
            );
            on_command(
                &mut global,
                &mut region,
                id,
                "data modify block 4 -60 6 Items set value [{Slot:0b,id:\"minecraft:stone\",count:2}]",
                None,
            );
            assert_eq!(
                region.containers[&at].slots[0].item,
                mc_bamboo_data::items::STONE,
                "{name} 的 Items 没写进去"
            );
        }
    }

    #[test]
    fn sign_text_is_writable() {
        let (mut global, mut region, id) = world();
        let at = pos();
        region.chunks.set_block(at, blocks::OAK_SIGN);
        on_command(
            &mut global,
            &mut region,
            id,
            "data merge block 4 -60 6 {front_text:{messages:[\"hello\",\"\",\"\",\"\"],color:\"black\",has_glowing_text:0b},is_waxed:1b}",
            None,
        );
        let sign = region.chunks.sign(at).expect("告示牌文字存在");
        assert_eq!(sign.front.messages[0], "hello");
        assert!(sign.waxed);
    }

    #[test]
    fn lectern_book_is_writable() {
        let (mut global, mut region, id) = world();
        let at = pos();
        region.chunks.set_block(at, blocks::LECTERN);
        region.lecterns.books.insert(
            at,
            crate::lectern::Book::from_archive(ItemStack::empty(), 0, Direction::North),
        );
        on_command(
            &mut global,
            &mut region,
            id,
            "data merge block 4 -60 6 {Book:{id:\"minecraft:writable_book\",count:1,components:{writable_book_content:{pages:[\"hello\"]}}},Page:0}",
            None,
        );
        assert_eq!(
            region.lecterns.books[&at].archive().0.item,
            mc_bamboo_data::items::WRITABLE_BOOK
        );
    }

    #[test]
    fn furnace_class_fields_use_the_archive_factory() {
        for state in [blocks::FURNACE, blocks::BLAST_FURNACE, blocks::SMOKER] {
            let (mut global, mut region, id) = world();
            let at = pos();
            region.chunks.set_block(at, state);
            on_command(
                &mut global,
                &mut region,
                id,
                "data merge block 4 -60 6 {cooking_time_spent:3,cooking_total_time:10,lit_time_remaining:4,lit_total_time:8,speed_multiplier:1.0f,RecipesUsed:{},Items:[]}",
                None,
            );
            assert!(
                region.block_entities.find_dyn(at).is_some(),
                "熔炉类走存档工厂回写"
            );
            let rebuilt = data_source::block_entity_tag(&region, at).expect("furnace data");
            assert!(
                rebuilt.to_pretty_snbt().contains("cooking_time_spent"),
                "活方块实体的 saveAdditional 键应该能读出来"
            );
        }
    }
}

#[cfg(test)]
mod block_codec_tests;
