//! 战利品对拍使用的只读游戏世界夹具。
//!
//! Read-only game world fixture used by the loot oracle.

use mc_bamboo_loot::LevelView;
use mc_bamboo_nbt::Tag;
use mc_bamboo_protocol::text::Component;

use crate::{
    block_drops::ChunkLevel,
    region::Region,
    scoreboard::{Holder, Scoreboard},
};

/// 用真实的区域世界视图求值，计分板上只有一个已记分的持有人。
///
/// Runs against the real region view with one populated scoreboard entry.
pub fn with_world<T>(evaluate: impl FnOnce(&dyn LevelView) -> T) -> T {
    let mut region = Region::new(2, 20, false);
    let mut board = Scoreboard::default();
    assert!(board.add_objective("oracle", "dummy", false, false, Component::text("Oracle")));
    board.set_score(
        &Holder {
            name: "LootOracle".to_owned(),
            display: None,
        },
        "oracle",
        6,
        &mut region,
    );
    region.global.scoreboard = std::sync::Arc::new(board);
    region.global.command_storage.set(
        "minecraft:oracle",
        Tag::Compound(vec![("Counter".to_owned(), Tag::Long(4_294_967_301))]),
    );
    evaluate(&ChunkLevel::new(
        &region.chunks,
        &region.global,
        region.facts,
    ))
}

/// 用已选择指定包的游戏世界运行同一组掉落条件和修饰器。第二个参数是这一代机器读燃料
/// 数值用的配方源。
///
/// Evaluate loot conditions and modifiers with the packs selected in a game world. The
/// second argument is the recipe source machines of this generation read fuel numbers
/// through.
pub fn with_packs<T>(
    folder: &std::path::Path,
    config: &mc_bamboo_datapack::PackConfig,
    evaluate: impl FnOnce(&dyn LevelView, &mc_bamboo_recipes::RecipeSource) -> T,
) -> std::io::Result<T> {
    let mut global = crate::global::Global::default();
    global.packs = crate::datapack::PackState::open(Some(folder.to_owned()), config, 2)?;
    let mut region = Region::new(2, 20, false);
    global.publish(&mut region);
    let recipes = region.global.data.recipe_source();
    Ok(evaluate(
        &ChunkLevel::new(&region.chunks, &region.global, region.facts),
        &recipes,
    ))
}

/// 返回本代测试命名空间内的服务端标签，创建失败时交回加载错误。
/// Return the fixture namespace's server tags or the actual candidate loading error.
pub fn server_tags(
    folder: &std::path::Path,
    config: &mc_bamboo_datapack::PackConfig,
) -> std::io::Result<std::collections::BTreeMap<String, Vec<String>>> {
    let state = crate::datapack::PackState::open(Some(folder.to_owned()), config, 2)?;
    Ok(state
        .data
        .server_tags
        .groups()
        .iter()
        .flat_map(|(registry, groups)| {
            groups
                .iter()
                .filter(|(key, _)| key.starts_with("test:"))
                .map(move |(key, values)| (format!("{registry}/{key}"), values.clone()))
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use super::{Tag, with_world};

    #[test]
    fn loot_world_storage_reads_a_snapshot_without_losing_long_tags() {
        with_world(|level| {
            assert_eq!(
                level.command_storage("minecraft:oracle"),
                Some(Tag::Compound(vec![(
                    "Counter".to_owned(),
                    Tag::Long(4_294_967_301)
                )]))
            );
            assert_eq!(
                level.command_storage("minecraft:missing"),
                Some(Tag::Compound(Vec::new()))
            );
        });
    }

    #[test]
    fn loot_world_scores_preserve_missing_entries() {
        with_world(|level| {
            assert_eq!(level.score("LootOracle", "oracle"), Some(Some(6)));
            assert_eq!(level.score("Unscored", "oracle"), Some(None));
            assert_eq!(level.score("LootOracle", "unknown"), Some(None));
        });
    }
}
