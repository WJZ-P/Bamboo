//! 方块状态的名字和编号。表编在程序里，不需要世界，装载插件时就能查。
//! Names and ids of block states. The tables are compiled in and need no world, so plugins can
//! use them while loading.

use super::{
    abi::{Handle, Status},
    fail,
};
use std::{borrow::Cow, fmt::Write};

/// 没写命名空间时补上 `minecraft:`，和官方一样。 / Adds a missing `minecraft:`, as vanilla does.
pub(crate) fn namespaced(name: &str) -> Cow<'_, str> {
    match name.split_once(':') {
        Some((namespace, _)) if !namespace.is_empty() => name.into(),
        Some((_, path)) => format!("minecraft:{path}").into(),
        None => format!("minecraft:{name}").into(),
    }
}

/// 方块的默认状态。 / The default state of a block.
pub(crate) fn find(name: &str) -> Result<Handle, Status> {
    mc_bamboo_data::block_by_name(&namespaced(name))
        .map(|block| block.default_state.into())
        .ok_or_else(|| fail!(NOT_FOUND, "there is no block {name}"))
}

fn block_of(state: Handle) -> Result<(u32, &'static mc_bamboo_data::Block), Status> {
    let id = u32::try_from(state).ok();
    id.and_then(|id| Some((id, mc_bamboo_data::block_of_state(id)?)))
        .ok_or_else(|| fail!(NOT_FOUND, "there is no block state {state}"))
}

/// 状态属于哪种方块。 / The block a state belongs to.
pub(crate) fn name(state: Handle) -> Result<&'static str, Status> {
    block_of(state).map(|(_, block)| block.name)
}

/// 官方 `BlockStateParser` 的写法：`oak_log[axis=x]`，没写的属性是默认值。
/// The notation of vanilla `BlockStateParser`: `oak_log[axis=x]`; properties left out keep their
/// default.
pub(crate) fn parse(text: &str) -> Result<Handle, Status> {
    let (name, properties) = match text.split_once('[') {
        Some((name, tail)) => (
            name,
            tail.strip_suffix(']')
                .ok_or_else(|| fail!(INVALID, "{text:?} has no closing bracket"))?,
        ),
        None => (text, ""),
    };
    if name.is_empty() || name.contains(['{', '}', ']']) {
        return Err(fail!(
            INVALID,
            "{text:?} is not a block state such as minecraft:oak_log[axis=x]"
        ));
    }
    let block = mc_bamboo_data::block_by_name(&namespaced(name))
        .ok_or_else(|| fail!(NOT_FOUND, "there is no block {name}"))?;
    let mut state = block.default_state;
    let mut seen = Vec::new();
    for pair in properties
        .split(',')
        .filter(|_| !properties.trim().is_empty())
    {
        let (key, value) = pair
            .split_once('=')
            .ok_or_else(|| fail!(INVALID, "{pair:?} is not property=value"))?;
        let (key, value) = (key.trim(), value.trim());
        if seen.contains(&key) {
            return Err(fail!(INVALID, "{key} is given twice"));
        }
        seen.push(key);
        state = mc_bamboo_data::state_with_property(state, key, value)
            .ok_or_else(|| fail!(INVALID, "{name} has no property {key}={value}"))?;
    }
    Ok(state.into())
}

/// 方块名和全部属性，[`parse`] 读得回来。 / The block with every property, readable by [`parse`].
pub(crate) fn format(state: Handle) -> Result<String, Status> {
    let (state, block) = block_of(state)?;
    let mut out = block.name.to_owned();
    let mut index = (state - block.first_state) as usize;
    let mut stride: usize = block.properties.iter().map(|p| p.values.len()).product();
    for (nth, property) in block.properties.iter().enumerate() {
        stride /= property.values.len();
        let value = property.values[index / stride];
        index %= stride;
        let open = if nth == 0 { '[' } else { ',' };
        let _ = write!(out, "{open}{}={value}", property.name);
    }
    if !block.properties.is_empty() {
        out.push(']');
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_state_has_one_name_that_reads_back() {
        for (id, block) in mc_bamboo_data::blocks::BLOCKS.iter().enumerate() {
            let default = Handle::from(block.default_state);
            assert_eq!(
                (parse(block.name), find(block.name)),
                (Ok(default), Ok(default))
            );
            for state in block.first_state..block.first_state + mc_bamboo_data::state_count(id) {
                let text = format(state.into()).unwrap();
                assert_eq!(parse(&text), Ok(state.into()), "{text}");
                assert_eq!(name(state.into()), Ok(block.name));
            }
        }
        for state in [u64::MAX, mc_bamboo_data::blocks::TOTAL_STATES.into()] {
            assert_eq!(format(state), Err(Status::NOT_FOUND));
            assert_eq!(name(state), Err(Status::NOT_FOUND));
        }
    }

    #[test]
    fn states_read_like_vanilla_writes_them() {
        let axis = |text| format(parse(text).unwrap()).unwrap();
        for text in [
            "minecraft:oak_log[axis=x]",
            "oak_log[axis=x]",
            ":oak_log[axis=x]",
            "oak_log[ axis = x ]",
        ] {
            assert_eq!(axis(text), "minecraft:oak_log[axis=x]", "{text}");
        }
        for text in ["stone", "stone[]", "stone[ ]", ":stone"] {
            assert_eq!(parse(text), find("minecraft:stone"), "{text}");
        }
        for (text, status) in [
            ("oak_log[axis=x,axis=z]", Status::INVALID),
            ("oak_log[axis=north]", Status::INVALID),
            ("oak_log[axis]", Status::INVALID),
            ("oak_log[axis=x", Status::INVALID),
            ("oak_log[axis=y] trailing", Status::INVALID),
            ("stone[foo=1]", Status::INVALID),
            ("stone{}", Status::INVALID),
            ("", Status::INVALID),
            ("no_such_block", Status::NOT_FOUND),
            ("other:stone", Status::NOT_FOUND),
        ] {
            assert_eq!(parse(text), Err(status), "{text}");
        }
        assert_eq!(find("no_such_block"), Err(Status::NOT_FOUND));
    }
}
