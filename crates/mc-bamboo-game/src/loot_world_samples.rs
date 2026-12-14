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

/// 从分借的岛数据捕获的掉落输入。 / Loot inputs captured from split region data.
#[derive(Debug, Default)]
pub struct PackViews {
    /// 面向骑乘中实体的玩家。 / Player looking at a mounted entity.
    pub player: Option<mc_bamboo_loot::EntityView>,
    /// 讲台上的书。 / Book on a lectern.
    pub lectern: Option<mc_bamboo_loot::BlockEntityView>,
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
    weather: Option<(f32, f32)>,
    evaluate: impl FnOnce(&dyn LevelView, &mc_bamboo_recipes::RecipeSource, PackViews) -> T,
) -> std::io::Result<T> {
    let mut global = crate::global::Global::default();
    if let Some((rain, thunder)) = weather {
        let state = &mut global.state_mut().weather;
        (state.o_rain_level, state.rain_level) = (rain, rain);
        (state.o_thunder_level, state.thunder_level) = (thunder, thunder);
    }
    global.packs = crate::datapack::PackState::open(Some(folder.to_owned()), config, 2)?;
    // 不经 `World` 直接开的包：像世界线程那样把这一代的标签和启动表绑到当前线程。
    // Packs opened without a `World`: bind this generation's tags and startup registries to
    // the current thread the way the world thread does.
    let _bound = global.packs.data.bind();
    let mut region = Region::new(2, 20, false);
    global.command_storage.set(
        "minecraft:oracle",
        Tag::Compound(vec![("Counter".to_owned(), Tag::Long(4_294_967_301))]),
    );
    global.publish(&mut region);
    let mut player = crate::player::Player::new(
        crate::inbound::PlayerId(1 << 24),
        uuid::Uuid::from_u128(42),
        "LootOracle".to_owned(),
        mc_bamboo_protocol::packet::play::GameMode::Survival,
        Default::default(),
        mc_bamboo_core::Vec3::new(0.0, 0.0, 0.0),
    );
    player.item_use_stats.counter = crate::stats::StatsCounter::parse(
        r#"{"stats":{"minecraft:mined":{"minecraft:stone":7},"minecraft:killed":{"minecraft:pig":3}}}"#,
    );
    region.insert_player(player);
    let pos = mc_bamboo_core::BlockPos::new(0, 0, 0);
    let state = mc_bamboo_blocks::BlockState(mc_bamboo_data::blocks::LECTERN)
        .with(mc_bamboo_blocks::state::HAS_BOOK, true);
    region.chunks = mc_bamboo_world::store::ChunkStore::flat();
    region.chunks.set_block(pos, state.0);
    region.lecterns.books.insert(
        pos,
        crate::lectern::Book::from_archive(
            mc_bamboo_protocol::item::ItemStack::new(mc_bamboo_data::items::WRITABLE_BOOK, 1),
            0,
            mc_bamboo_core::Direction::North,
        ),
    );
    use mc_bamboo_blocks::entity::{Entity, mob::MobType};
    use mc_bamboo_core::Vec3;
    let pig = region
        .entities
        .spawn(Entity::by_mob_type(MobType::Pig, Vec3::new(0.0, 0.0, 3.0)));
    let mut cow = Entity::cow(Vec3::new(0.0, 1.0, 3.0));
    cow.set_uuid(100u128.to_be_bytes());
    cow.vehicle = Some(pig);
    cow.with_mob(|_, mob| mob.target = Some(pig));
    let cow = region.entities.spawn(cow);
    region
        .entities
        .with_mut(pig, |entity| entity.passengers.push(cow));
    let views = PackViews {
        player: region
            .players
            .values()
            .next()
            .map(|player| crate::interaction::level::player_loot_view(&region, player)),
        lectern: crate::block_drops::collect_from_level(&region.block_level().0, state, pos),
    };
    let recipes = region.global.data.recipe_source();
    Ok(evaluate(
        &ChunkLevel::new(&region.chunks, &region.global, region.facts)
            .with_entities(&region.players, &region.entities),
        &recipes,
        views,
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

/// 一个候选的结果：六张战利品族注册表和函数库里 `test` 命名空间的名字。
///
/// What a candidate holds: the names of the `test` namespace in the six loot family
/// registries and in the function library.
#[derive(Debug, PartialEq, Eq)]
pub struct CandidateNames {
    /// 注册表目录名 → 排好序的名字。
    ///
    /// Registry directory name → sorted names.
    pub elements: std::collections::BTreeMap<&'static str, Vec<String>>,
    /// 编译成功的函数，排好序。
    ///
    /// The functions that compiled, sorted.
    pub functions: Vec<String>,
}

/// 按选中的包建一个候选；作废时交回加载错误。
///
/// Build a candidate from the selected packs, or return the loading error that voided it.
pub fn candidate_names(
    folder: &std::path::Path,
    config: &mc_bamboo_datapack::PackConfig,
) -> std::io::Result<CandidateNames> {
    use mc_bamboo_loot::data::Kind;
    let state = crate::datapack::PackState::open(Some(folder.to_owned()), config, 2)?;
    let test = |name: &String| name.starts_with("test:");
    let elements = Kind::ALL
        .into_iter()
        .map(|kind| {
            let names = state.data.loot.names(kind).into_iter().filter(test);
            (kind.directory(), names.collect())
        })
        .collect();
    let mut functions: Vec<String> = state
        .data
        .functions
        .function_names()
        .map(str::to_owned)
        .filter(test)
        .collect();
    functions.sort();
    Ok(CandidateNames {
        elements,
        functions,
    })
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
