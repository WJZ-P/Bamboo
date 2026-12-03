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

/// 用已选择指定包的游戏世界运行同一组掉落条件和修饰器。
/// Evaluate loot conditions and modifiers with the packs selected in a game world.
pub fn with_packs<T>(
    folder: &std::path::Path,
    config: &mc_bamboo_datapack::PackConfig,
    evaluate: impl FnOnce(&dyn LevelView) -> T,
) -> std::io::Result<T> {
    let mut global = crate::global::Global::default();
    global.packs = crate::datapack::PackState::open(Some(folder.to_owned()), config, 2)?;
    let mut region = Region::new(2, 20, false);
    global.publish(&mut region);
    Ok(evaluate(&ChunkLevel::new(
        &region.chunks,
        &region.global,
        region.facts,
    )))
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
