//! 双份核对（测试和调试构建）：卸载时决定「盘上已经有了、不写」的区块，照样编一份，和盘上的逐字段
//! 比。漏标一处改动，平常要等玩家重新进来才发现东西没了；在这里当场就报出是哪个区块的哪个字段。
//!
//! 盘上那份先照平常读盘读一遍再编回来，这样官方写的键序、省略的缺省值不会当成不同。允许不同的只有
//! 官方也不为它标脏的几项，见 [`ignored`]。
//!
//! Double check (tests and debug builds): a chunk whose unload write is skipped is encoded anyway
//! and compared with the disk field by field. A missed mark otherwise shows only when a player
//! comes back to find something gone; here it names the chunk and field at once. The disk's copy
//! is read and encoded again first, so vanilla's key order and omitted defaults do not count.
//! Only what vanilla does not mark either may differ, see [`ignored`].

use mc_bamboo_core::ChunkPos;
use mc_bamboo_data::dimension::DimensionFacts;
use mc_bamboo_nbt::{Accounter, Tag, read_named};
use mc_bamboo_storage::chunk_io::ChunkIo;

use super::RegionColumn;
use crate::chunk_codec::PackedChunk;

/// 盘上要有 `column` 的方块和上层内容，否则 panic；`all` 是实体也要一样（都没有）。
/// Panics unless the disk holds the blocks and upper content of `column`; with `all`, entities
/// too (none on either side).
pub(crate) fn assert_on_disk(
    io: &ChunkIo,
    pos: ChunkPos,
    column: &RegionColumn,
    facts: &'static DimensionFacts,
    all: bool,
) {
    let [chunk, entities, poi] = io.read_for_check(pos);
    let saved = PackedChunk {
        chunk,
        entities,
        poi,
    };
    assert!(saved.chunk.is_some(), "区块 {pos:?} 没写盘，盘上却没有它");
    let now = crate::chunk_jobs::encode_column(pos, column).expect("收回的盒子编得出");
    if let Err(difference) = same_content(pos, &saved, &now, facts, all) {
        panic!("区块 {pos:?} 改过却没写盘：{difference}");
    }
}

/// 盘上的 `saved` 和现在的 `now` 内容一不一样，不一样时说是哪个字段。
/// Whether `saved` on disk holds the content of `now`, or else which field differs.
pub(crate) fn same_content(
    pos: ChunkPos,
    saved: &PackedChunk,
    now: &PackedChunk,
    facts: &'static DimensionFacts,
    entities: bool,
) -> Result<(), String> {
    let read = crate::chunk_jobs::decode_packed(pos, &saved.pack(), facts)
        .map_err(|error| format!("盘上的读不出来：{error}"))?;
    let saved_entities = saved.entities.clone();
    let saved = crate::chunk_jobs::encode_column(pos, &read.column)?;
    let mut parts = vec![
        ("region", saved.chunk, &now.chunk),
        ("poi", saved.poi, &now.poi),
    ];
    if entities {
        // 不空的实体每次卸载都写，盘上就是刚编的那一份，直接比原文；空的可能是别人存的空列表。
        // Entities, when there are any, are written at every unload: compare the bytes as they
        // are. An empty side may be an empty list someone else saved.
        let entities = now
            .entities
            .as_ref()
            .map_or(saved.entities, |_| saved_entities);
        parts.push(("entities", entities, &now.entities));
    }
    for (part, saved, now) in parts {
        compare(part, &parse(saved.as_deref()), &parse(now.as_deref()))?;
    }
    Ok(())
}

fn parse(bytes: Option<&[u8]>) -> Tag {
    let entries = bytes.map_or_else(Vec::new, |bytes| {
        read_named(bytes, Accounter::uncompressed_quota())
            .expect("自己编的读得出")
            .1
    });
    Tag::Compound(entries)
}

/// 官方改了也不标脏的：待过的刻数、方块实体里只是走着的计时、宝库下一次探测的时刻、刷怪笼挑好的
/// 下一只、潮涌核心正在打的目标、信标的层数（读盘时不读）。只认方块实体自己的键：放在里面的物品
/// 带着同名的自定义数据时照比。
/// Changed by vanilla without marking the chunk: inhabited time, timers merely running inside
/// block entities, a vault's next scan, a spawner's next pick, a conduit's current target and a
/// beacon's levels (never read back). Only the block entity's own keys count: an item inside with
/// custom data of the same name is still compared.
fn ignored(path: &str, inside: &[(String, Tag)], key: &str) -> bool {
    if key == "InhabitedTime" {
        return path == "region";
    }
    let Some(rest) = path.strip_prefix("region.block_entities[") else {
        return false;
    };
    let (_, rest) = rest.split_once(']').unwrap_or_default();
    if rest.starts_with(".bees[") && !rest[".bees[".len()..].contains('.') {
        return key == "ticks_in_hive";
    }
    if rest == ".server_data" {
        return key == "state_updating_resumes_at";
    }
    let id = inside.iter().find_map(|(name, value)| match value {
        Tag::String(id) if name == "id" => id.strip_prefix("minecraft:"),
        _ => None,
    });
    rest.is_empty()
        && matches!(
            (id, key),
            (Some("mob_spawner"), "Delay" | "SpawnData")
                | (Some("end_gateway"), "Age")
                | (Some("conduit"), "Target")
                | (Some("beacon"), "Levels")
        )
}

fn compare<'a>(path: &str, saved: &'a Tag, now: &'a Tag) -> Result<(), String> {
    match (saved, now) {
        (Tag::Compound(saved), Tag::Compound(now)) => {
            let find = |entries: &'a [(String, Tag)], key: &str| {
                entries.iter().find(|(k, _)| k == key).map(|(_, v)| v)
            };
            // 两边都有的只比一次：每层比两次的话，嵌套几十层就比不完了。
            // A key on both sides is compared once; twice per level never ends a few dozen deep.
            let added = now.iter().filter(|(key, _)| find(saved, key).is_none());
            for (key, _) in saved.iter().chain(added) {
                if ignored(path, now, key) {
                    continue;
                }
                let at = format!("{path}.{key}");
                match (find(saved, key), find(now, key)) {
                    (Some(saved), Some(now)) if key == "block_ticks" || key == "fluid_ticks" => {
                        compare_ticks(&at, saved, now)?;
                    }
                    (Some(saved), Some(now)) => compare(&at, saved, now)?,
                    (saved, now) => return Err(format!("{at}：盘上 {saved:?}，现在 {now:?}")),
                }
            }
            Ok(())
        }
        (Tag::List(saved), Tag::List(now)) if saved.len() == now.len() => saved
            .iter()
            .zip(now)
            .enumerate()
            .try_for_each(|(i, (saved, now))| compare(&format!("{path}[{i}]"), saved, now)),
        _ if saved == now => Ok(()),
        _ => {
            let short = |tag: &Tag| format!("{tag:?}").chars().take(400).collect::<String>();
            Err(format!(
                "{path}：盘上 {}，现在 {}",
                short(saved),
                short(now)
            ))
        }
    }
}

/// 计划刻：剩下几刻不算。盘上多出来的是跑过了、什么都没改的（官方也不为它标脏）；现在有、盘上没有的
/// 就是丢了。
/// Scheduled ticks: the remaining delay does not count. Extra ones on disk have run without
/// changing anything (vanilla does not mark that either); one missing there is lost.
fn compare_ticks(path: &str, saved: &Tag, now: &Tag) -> Result<(), String> {
    let (Tag::List(saved), Tag::List(now)) = (saved, now) else {
        return Err(format!("{path}：不是列表"));
    };
    let place = |tick: &Tag| match tick {
        Tag::Compound(fields) => ["i", "x", "y", "z", "p"].map(|key| {
            fields
                .iter()
                .find(|(k, _)| k == key)
                .map(|(_, v)| format!("{v:?}"))
        }),
        _ => Default::default(),
    };
    let saved: Vec<_> = saved.iter().map(place).collect();
    match now.iter().map(place).find(|tick| !saved.contains(tick)) {
        Some(tick) => Err(format!("{path}：盘上没有计划刻 {tick:?}")),
        None => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 插件能存四百多层的数据，也要比得完，最里面的差别也要看得出来。
    /// Plugins may store data over four hundred levels deep: the comparison ends and still sees a
    /// difference at the very bottom or a key only one side has.
    #[test]
    fn deeply_nested_data_is_compared_to_the_bottom() {
        let nested = |inner: &str| {
            let leaf = Tag::Compound(vec![(inner.to_owned(), Tag::Int(1))]);
            (0..447).fold(leaf, |tag, _| Tag::Compound(vec![("in".to_owned(), tag)]))
        };
        assert_eq!(compare("", &nested("a"), &nested("a")), Ok(()));
        assert!(compare("", &nested("a"), &nested("b")).is_err());
        let more = Tag::Compound(vec![("only".to_owned(), Tag::Int(1))]);
        assert!(compare("", &Tag::Compound(Vec::new()), &more).is_err());
        assert!(compare("", &more, &Tag::Compound(Vec::new())).is_err());
    }
}
