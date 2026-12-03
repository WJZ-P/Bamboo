//! 物品和物品谓词参数。
//!
//! Item and item predicate arguments.

use mc_bamboo_data::{item_by_name, items::ITEMS, tags};
use mc_bamboo_protocol::{
    components::{
        ComponentPatch, PatchEntry,
        archive::{components::decode_value, read::name_id, stack::is_transient},
        cursor::Registry,
        defaults,
    },
    item::ItemStack,
};

use crate::{
    ParseError, Value,
    identifier::Identifier,
    reader::StringReader,
    value::{ItemInput, ItemPredicateInput},
};

const SYNTAX_START_COMPONENTS: char = '[';
const SYNTAX_START_TAG: char = '#';

/// 官方 `ItemArgument.item()`。
pub fn parse_item(reader: &mut StringReader) -> Result<Value, ParseError> {
    let start = reader.cursor();
    match parse_item_inner(reader) {
        Ok(item) => Ok(Value::Item(item)),
        Err(error) => {
            // 官方 `ItemParser.parse` 出错时把光标退回参数开头。
            let error = error.at(reader.cursor());
            reader.set_cursor(start);
            Err(error)
        }
    }
}

fn parse_item_inner(reader: &mut StringReader) -> Result<ItemInput, ParseError> {
    let start = reader.cursor();
    let id = Identifier::read(reader)?;
    let name = id.to_registry_name();
    let Some((id, item)) = ITEMS.iter().enumerate().find(|(_, item)| item.name == name) else {
        reader.set_cursor(start);
        return Err(ParseError::text("argument.item.id.invalid", name));
    };
    let id = id as i32;
    let template = if reader.can_read() && reader.peek() == SYNTAX_START_COMPONENTS {
        read_components(reader, id)?.map(std::sync::Arc::new)
    } else {
        None
    };
    Ok(ItemInput { item, id, template })
}

fn read_components(reader: &mut StringReader, id: i32) -> Result<Option<ItemStack>, ParseError> {
    reader.skip();
    let mut patch = ComponentPatch::new();
    let mut seen = Vec::new();
    while reader.can_read() && reader.peek() != ']' {
        reader.skip_whitespace();
        let removed = reader.can_read() && reader.peek() == '!';
        if removed {
            reader.skip();
        }
        let start = reader.cursor();
        if !reader.can_read() {
            return Err(ParseError::new("arguments.item.component.expected"));
        }
        let name = Identifier::read(reader)?.to_registry_name();
        let Some(kind) =
            name_id(Registry::DATA_COMPONENT_TYPE, &name).filter(|&id| !is_transient(id))
        else {
            return Err(ParseError::text("arguments.item.component.unknown", name).at(start));
        };
        if seen.contains(&kind) {
            return Err(
                ParseError::text("arguments.item.component.repeated", name).without_context()
            );
        }
        seen.push(kind);
        let default = defaults::of_item(id).get(kind);
        if removed {
            if default.is_some() {
                patch.put(kind, PatchEntry::Removed);
            }
        } else {
            reader.skip_whitespace();
            reader.expect('=')?;
            reader.skip_whitespace();
            let start = reader.cursor();
            let tag = read_snbt(reader)?;
            let value = decode_value(kind, &tag, 0).map_err(|error| {
                ParseError::with_args(
                    "arguments.item.component.malformed",
                    [name.into(), error.to_string().into()],
                )
                .at(start)
            })?;
            if default != Some(&value) {
                patch.put(kind, PatchEntry::Set(value));
            }
        }
        reader.skip_whitespace();
        if !reader.can_read() || reader.peek() != ',' {
            break;
        }
        reader.skip();
        reader.skip_whitespace();
        if !reader.can_read() {
            return Err(ParseError::new("arguments.item.component.expected"));
        }
    }
    reader.expect(']')?;
    if patch.entries().is_empty() {
        return Ok(None);
    }
    let (added, removed) = patch.to_opaque();
    Ok(Some(ItemStack {
        added,
        removed,
        ..ItemStack::new(id, 1)
    }))
}

fn read_snbt(reader: &mut StringReader) -> Result<mc_bamboo_nbt::Tag, ParseError> {
    let start = reader.cursor();
    let (tag, used) = mc_bamboo_nbt::parse_snbt_argument(&reader.remaining()).map_err(|error| {
        ParseError::text("argument.nbt.invalid", error.message).at(start + error.position)
    })?;
    reader.set_cursor(start + used);
    Ok(tag)
}

/// 官方 `ItemPredicateArgument.itemPredicate()`：通配符、物品和物品标签。
///
/// Vanilla `ItemPredicateArgument.itemPredicate()`: wildcard, item and item tag.
pub fn parse_item_predicate(reader: &mut StringReader) -> Result<Value, ParseError> {
    let start = reader.cursor();
    match parse_item_predicate_inner(reader) {
        Ok(predicate) => Ok(Value::ItemPredicate(predicate)),
        Err(error) => {
            reader.set_cursor(start);
            Err(error)
        }
    }
}

fn parse_item_predicate_inner(reader: &mut StringReader) -> Result<ItemPredicateInput, ParseError> {
    if reader.can_read() && reader.peek() == '*' {
        reader.skip();
        reject_components(reader)?;
        return Ok(ItemPredicateInput::Any);
    }
    if reader.can_read() && reader.peek() == SYNTAX_START_TAG {
        reader.skip();
        let id = Identifier::read(reader)?;
        let name = id.to_registry_name();
        let Some(ids) = item_tag(&name) else {
            return Err(ParseError::text("arguments.item.tag.unknown", name));
        };
        reject_components(reader)?;
        return Ok(ItemPredicateInput::Tag {
            tag: name,
            item_ids: ids.to_vec(),
        });
    }
    let start = reader.cursor();
    let id = Identifier::read(reader)?;
    let name = id.to_registry_name();
    let Some(item) = item_by_name(&name) else {
        reader.set_cursor(start);
        return Err(ParseError::text("argument.item.id.invalid", name));
    };
    reject_components(reader)?;
    Ok(ItemPredicateInput::Item(item))
}

fn reject_components(reader: &mut StringReader) -> Result<(), ParseError> {
    if reader.can_read() && reader.peek() == SYNTAX_START_COMPONENTS {
        reader.skip();
        return Err(ParseError::text(
            "command.exception",
            "item data components are not supported by Bamboo",
        ));
    }
    Ok(())
}

/// 官方物品标签的条目 ID。`name` 要带命名空间。
fn item_tag(name: &str) -> Option<&'static [i32]> {
    let group = mc_bamboo_data::tag_set::parse_tags()
        .groups
        .get(tags::item_tags::GROUP)?;
    let tag = group.tags.iter().find(|tag| tag.name == name)?;
    Some(tag.ids)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ErrorArg;

    fn item(input: &str) -> ItemInput {
        match parse_item(&mut StringReader::new(input)).unwrap() {
            Value::Item(item) => item,
            other => panic!("不是物品：{other:?}"),
        }
    }

    fn predicate(input: &str) -> ItemPredicateInput {
        match parse_item_predicate(&mut StringReader::new(input)).unwrap() {
            Value::ItemPredicate(predicate) => predicate,
            other => panic!("不是物品谓词：{other:?}"),
        }
    }

    #[test]
    fn items_use_the_default_namespace() {
        assert_eq!(item("diamond").item.name, "minecraft:diamond");
        assert_eq!(item("minecraft:diamond").item.name, "minecraft:diamond");
    }

    #[test]
    fn unknown_items_use_the_official_key() {
        let mut reader = StringReader::new("not_an_item");
        let error = parse_item(&mut reader).unwrap_err();
        assert_eq!(error.key, "argument.item.id.invalid");
        assert_eq!(error.args, [ErrorArg::Text("minecraft:not_an_item".into())]);
        assert_eq!(reader.cursor(), 0);
    }

    #[test]
    fn predicates_accept_items_and_tags() {
        assert_eq!(
            predicate("stick"),
            ItemPredicateInput::Item(item_by_name("minecraft:stick").unwrap())
        );
        let ItemPredicateInput::Tag { tag, item_ids } = predicate("#minecraft:axes") else {
            panic!("不是标签谓词");
        };
        assert_eq!(tag, "minecraft:axes");
        assert!(!item_ids.is_empty());
        assert_eq!(
            parse_item_predicate(&mut StringReader::new("#minecraft:not_a_tag"))
                .unwrap_err()
                .key,
            "arguments.item.tag.unknown"
        );
    }

    #[test]
    fn components_decode_through_the_archive_codec() {
        use mc_bamboo_data::registries::data_component_type as kinds;
        use mc_bamboo_protocol::components::ComponentValue;
        let stack = item("diamond_sword[enchantments={sharpness:5}, !damage]").stack(1);
        assert!(matches!(stack.patch().get(kinds::ENCHANTMENTS),
            Some(ComponentValue::Enchantments(values)) if values.len() == 1 && values[0].1 == 5));
        assert_eq!(stack.removed, [kinds::DAMAGE]);
        assert_eq!(
            item("stick[damage=1]").stack(1).patch().get(kinds::DAMAGE),
            Some(&ComponentValue::Damage(1))
        );
        assert_eq!(
            item("stick[max_stack_size=64,!max_damage]").stack(1),
            item("stick").stack(1)
        );
    }

    #[test]
    fn invalid_components_keep_the_exception_location_when_rewinding() {
        for (input, key, cursor) in [
            ("stick[damage]", "parsing.expected", Some(12)),
            ("stick[nope=1]", "arguments.item.component.unknown", Some(6)),
            (
                "stick[!creative_slot_lock]",
                "arguments.item.component.unknown",
                Some(7),
            ),
            (
                "stick[damage=one]",
                "arguments.item.component.malformed",
                Some(13),
            ),
            (
                "stick[damage=1,",
                "arguments.item.component.expected",
                Some(15),
            ),
            (
                "stick[damage=1,!damage]",
                "arguments.item.component.repeated",
                None,
            ),
        ] {
            let mut reader = StringReader::new(input);
            let error = parse_item(&mut reader).unwrap_err();
            assert_eq!(error.key, key, "{input}");
            assert_eq!(reader.cursor(), 0);
            assert_eq!(error.context_cursor(reader.cursor()), cursor, "{input}");
        }
    }
}
