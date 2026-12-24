//! 实体选择器的执行。玩家和非玩家实体都进候选，过滤和排序按官方 `EntitySelector`。
//!
//! Entity-selector execution. Players and non-player entities are all candidates;
//! filtering and ordering follow official `EntitySelector`.

#[cfg(not(test))]
use std::sync::{Mutex, OnceLock};

use mc_bamboo_blocks::entity::{EntityPublic, JavaRandom};
use mc_bamboo_command::{
    EntitySelector, GameMode as CommandGameMode, NumberBounds, SortOrder, permission, wrap_degrees,
};
use mc_bamboo_core::{Aabb, Vec3};
use mc_bamboo_data::registries::entity_type;
use mc_bamboo_protocol::packet::play::GameMode;

use crate::{
    command::{
        command_world::Dims,
        feedback::{CommandFail, fail},
        source,
    },
    inbound::PlayerId,
    island::{BorrowBreak, broken},
    player::Player,
    region::Region,
};

pub(crate) use source::Entity as Target;

pub(crate) mod loot;
pub(crate) mod picked;

/// 官方 `EntityArgument.getPlayers`：空结果是 `argument.entity.notfound.player`。
///
/// Official `EntityArgument.getPlayers`: an empty result is `argument.entity.notfound.player`.
pub(crate) fn players(
    region: &impl Dims,
    source: PlayerId,
    level: u8,
    selector: &EntitySelector,
) -> Result<Vec<PlayerId>, CommandFail> {
    let found = find(region, None, source, level, selector)?;
    let mut out = Vec::with_capacity(found.len());
    for target in found {
        // `players_only` 参数在解析时已经排除 `@e`；UUID 形式仍可能命中非玩家实体，
        // 官方 `getPlayers` 也会把不是玩家的实体过滤掉。
        //
        // The `players_only` argument rules out `@e` at parse time; a UUID may still
        // name a non-player entity, and official `getPlayers` filters that out too.
        if let Target::Player(id) = target {
            out.push(id);
        }
    }
    if out.is_empty() {
        Err(fail("argument.entity.notfound.player"))
    } else {
        Ok(out)
    }
}

/// 官方 `EntityArgument.getOptionalPlayers`：空结果不报错，但 `scores=`/`team=` 照常过滤。
///
/// Official `EntityArgument.getOptionalPlayers`: an empty result is not an error,
/// while `scores=` / `team=` still filter.
pub(crate) fn optional_players(
    region: &impl Dims,
    board: &crate::scoreboard::Scoreboard,
    source: PlayerId,
    level: u8,
    selector: &EntitySelector,
) -> Result<Vec<PlayerId>, CommandFail> {
    Ok(find(region, Some(board), source, level, selector)?
        .into_iter()
        .filter_map(|target| match target {
            Target::Player(id) => Some(id),
            Target::World(_) => None,
        })
        .collect())
}

/// 官方 `EntityArgument.getEntities`：玩家和非玩家实体都要。
///
/// Official `EntityArgument.getEntities`: players and non-player entities alike.
pub(crate) fn targets(
    region: &impl Dims,
    source: PlayerId,
    level: u8,
    selector: &EntitySelector,
) -> Result<Vec<Target>, CommandFail> {
    let found = find(region, None, source, level, selector)?;
    if found.is_empty() {
        Err(fail("argument.entity.notfound.entity"))
    } else {
        Ok(found)
    }
}

/// 官方 `EntityArgument.getEntity`（单一实体）。空结果和多个结果各有自己的报错。
///
/// Official `EntityArgument.getEntity` (single). Empty and multiple results have
/// their own errors.
pub(crate) fn one_target(
    region: &impl Dims,
    source: PlayerId,
    level: u8,
    selector: &EntitySelector,
) -> Result<Target, CommandFail> {
    let found = find(region, None, source, level, selector)?;
    match found.as_slice() {
        [only] => Ok(*only),
        [] => Err(fail("argument.entity.notfound.entity")),
        _ => Err(fail("argument.entity.toomany")),
    }
}

/// 消息和文本里的选择器：玩家和非玩家实体都要，空结果不报错（官方 `findEntities`）。
///
/// A selector inside a message or a text: players and non-player entities alike, and an empty
/// result is not an error (official `findEntities`).
pub(crate) fn mention(
    region: &impl Dims,
    source: PlayerId,
    level: u8,
    selector: &EntitySelector,
) -> Result<Vec<Target>, CommandFail> {
    find(region, None, source, level, selector)
}

/// 官方 `ScoreHolderArgument` 的选择器：玩家和非玩家实体都选，`scores=`、`team=` 照常
/// 过滤，空结果报 `argument.entity.notfound.entity`。
///
/// The selector of official `ScoreHolderArgument`: players and non-player entities
/// alike, with `scores=` / `team=` filtering; an empty result is
/// `argument.entity.notfound.entity`.
pub(crate) fn score_holders(
    region: &impl Dims,
    board: &crate::scoreboard::Scoreboard,
    source: PlayerId,
    level: u8,
    selector: &EntitySelector,
) -> Result<Vec<Target>, CommandFail> {
    let found = find(region, Some(board), source, level, selector)?;
    if found.is_empty() {
        Err(fail("argument.entity.notfound.entity"))
    } else {
        Ok(found)
    }
}

/// 和 [`score_holders`] 一样，但从 `/execute` 改过的上下文出发选。
///
/// Like [`score_holders`], but selecting from a context `/execute` has modified.
pub(crate) fn score_holders_with(
    region: &impl Dims,
    board: &crate::scoreboard::Scoreboard,
    source: source::Source,
    reach: Reach,
    selector: &EntitySelector,
) -> Result<Vec<Target>, CommandFail> {
    let found = find_with_source(region, Some(board), source, reach, selector)?;
    if found.is_empty() {
        Err(fail("argument.entity.notfound.entity"))
    } else {
        Ok(found)
    }
}

/// 这个选择器有没有可能选到非玩家实体（计划 4.5.1：只选玩家时一个岛都不用借）。
///
/// Whether this selector may select non-player entities (plan 4.5.1: a
/// players-only selector never needs another island).
pub(crate) fn may_include_non_players(selector: &EntitySelector) -> bool {
    selector.includes_entities || selector.uuid.is_some()
}

/// 敲命令的人能选到什么。 / What whoever typed the command may select.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Reach {
    /// 能不能写选择器。 / Whether selectors may be used at all.
    pub selectors: bool,
    pub sight: Sight,
}

/// 从名单里隐掉的人，敲命令的看不看得见。
/// Whether the command's source sees players hidden from lists.
#[derive(Clone, Copy, Debug)]
pub(crate) enum Sight {
    /// 控制台、RCON、让他看得见的玩家；或者根本没人隐身。
    /// The console, RCON and players allowed to; or nobody is hidden at all.
    Everyone,
    /// 只看得见没隐的人和自己。 / Only those not hidden, and himself.
    Unhidden(Option<PlayerId>),
}

impl Sight {
    pub(crate) fn of(world: &impl Dims, id: PlayerId) -> Self {
        if world.here().global.hiding.is_none() {
            return Self::Everyone;
        }
        let typist = world.holder(Target::Player(id)).players.get(&id);
        let trusted = match typist {
            Some(player) => player.sees_hidden(),
            None => super::console::is_console(id) && !crate::datapack::exec::in_function(),
        };
        if trusted {
            Self::Everyone
        } else {
            Self::Unhidden(typist.map(|_| id))
        }
    }

    pub(crate) fn sees(self, player: &crate::player::Player) -> bool {
        match self {
            Self::Everyone => true,
            Self::Unhidden(own) => !player.unlisted() || own == Some(player.id),
        }
    }

    /// 名单里的这个人找不找得到。 / Whether someone in the player list can be found.
    pub(crate) fn finds(self, world: &impl Dims, id: PlayerId, uuid: &uuid::Uuid) -> bool {
        let Self::Unhidden(own) = self else {
            return true;
        };
        let hiding = world.here().global.hiding.as_ref();
        own == Some(id)
            || hiding
                .is_none_or(|hiding| hiding.what(uuid) & mc_bamboo_plugin::abi::HIDE_LISTED == 0)
    }

    fn admits(self, region: &Region, id: PlayerId) -> bool {
        matches!(self, Self::Everyone) || region.players.get(&id).is_none_or(|p| self.sees(p))
    }
}

impl Reach {
    /// 没有人在敲命令，结果谁都看得到。 / Nobody typed it and everyone sees the outcome.
    pub(crate) fn public(world: &impl Dims) -> Self {
        let blind = world.here().global.hiding.is_some();
        Self {
            selectors: true,
            sight: if blind {
                Sight::Unhidden(None)
            } else {
                Sight::Everyone
            },
        }
    }

    pub(crate) fn of(world: &impl Dims, id: PlayerId, level: u8) -> Self {
        Self {
            selectors: super::rights::may_select(world, id, level),
            sight: Sight::of(world, id),
        }
    }

    /// 语法已经查过权限的地方用。 / For places where the permission was settled while parsing.
    pub(crate) fn granted(world: &impl Dims, id: PlayerId) -> Self {
        Self::of(world, id, permission::OWNERS)
    }
}

/// 官方 `EntitySelector.findEntities`：先按名字/UUID 短路，再收集候选、排序、截断。
///
/// Official `EntitySelector.findEntities`: short-circuit on a name/UUID, then
/// collect candidates, sort and truncate.
fn find(
    region: &impl Dims,
    board: Option<&crate::scoreboard::Scoreboard>,
    id: PlayerId,
    level: u8,
    selector: &EntitySelector,
) -> Result<Vec<Target>, CommandFail> {
    let source = source::of(region.here(), id);
    find_with_source(
        region,
        board,
        source,
        Reach::of(region, id, level),
        selector,
    )
}

/// 给 `/execute` 用：从已经改过的执行上下文（位置/朝向/执行者）出发选实体。
///
/// `scores=` / `team=` 读岛上的计分板快照（直接实现下每次写完都重新发布，读到的是最新的）。
///
/// For `/execute`: select entities from an already modified context. `scores=` /
/// `team=` read the island's scoreboard snapshot, which the direct implementation
/// republishes after every write.
pub(crate) fn targets_with(
    region: &impl Dims,
    source: source::Source,
    reach: Reach,
    selector: &EntitySelector,
) -> Result<Vec<Target>, CommandFail> {
    find_with_source(
        region,
        Some(&region.here().global.scoreboard),
        source,
        reach,
        selector,
    )
}

fn find_with_source(
    world: &impl Dims,
    board: Option<&crate::scoreboard::Scoreboard>,
    source: source::Source,
    reach: Reach,
    selector: &EntitySelector,
) -> Result<Vec<Target>, CommandFail> {
    picked::resolve(world, selector, source.entity, || {
        look_up(world, board, source, reach, selector)
    })
}

fn look_up(
    world: &impl Dims,
    board: Option<&crate::scoreboard::Scoreboard>,
    source: source::Source,
    reach: Reach,
    selector: &EntitySelector,
) -> Result<Vec<Target>, CommandFail> {
    if selector.uses_selectors && !reach.selectors {
        return Err(fail("argument.entity.selector.not_allowed"));
    }
    let sight = reach.sight;
    let seen = |target: &Target| match target {
        Target::Player(id) => sight.admits(world.holder(*target), *id),
        Target::World(_) => true,
    };
    let origin = selector.position(source.position);
    let volume = volume_box(origin, selector);
    // 没戴帽子的岛上的快照可能旧了：`scores=` / `team=` 一律读当前这份。
    // The snapshot on an island without the hat may be stale: `scores=` / `team=` always read
    // the current one.
    let board = Some(board.unwrap_or(&world.here().global.scoreboard));
    // 官方 `findEntities` / `findPlayers`：名字走 `PlayerList.getPlayerByName`，UUID 遍历
    // `getAllLevels()`，都是全服找。
    // Official `findEntities` / `findPlayers`: a name goes through
    // `PlayerList.getPlayerByName` and a UUID walks `getAllLevels()`, both server-wide.
    if let Some(name) = &selector.player_name {
        return Ok(player_by_name(world, name)
            .filter(seen)
            .into_iter()
            .collect());
    }
    if let Some(uuid) = selector.uuid {
        return Ok(entity_by_uuid(world, uuid)
            .filter(seen)
            .into_iter()
            .collect());
    }
    if selector.current_entity {
        let Some(entity) = source.entity else {
            // 官方 `@s` 在来源没有实体时返回空列表，随后 `getEntities` 报 notfound。
            //
            // Official `@s` with no source entity returns an empty list; `getEntities`
            // then reports notfound.
            return Ok(Vec::new());
        };
        return Ok(matches(
            world,
            world.holder(entity),
            entity,
            selector,
            origin,
            volume,
            board,
        )
        .then_some(entity)
        .into_iter()
        .collect());
    }
    // 官方 `limitToType`：`@a` / `@p` / `@r` / `type=player` / `level=` 把候选缩到玩家；
    // 别的 `type=` 只是把候选缩到那一种实体，仍然要遍历非玩家实体。
    // Official `limitToType`: `@a` / `@p` / `@r` / `type=player` / `level=` narrow
    // candidates to players; another `type=` narrows to that entity type and still
    // needs the non-player entities.
    let here = source
        .dim
        .and_then(|dim| world.shares().find(|region| region.dim == dim))
        .unwrap_or(world.here());
    let players_only = !selector.includes_entities;
    let limit = result_limit(selector);
    let mut found = Vec::new();
    let limited_type = positive_type(selector);
    let skip_players =
        selector.level.is_some() || limited_type.is_some_and(|id| id != entity_type::PLAYER);
    let skip_entities = players_only || limited_type.is_some_and(|id| id == entity_type::PLAYER);
    if players_only {
        // 官方 `findPlayers`：限定世界时只看来源那个维度的玩家，否则按 `PlayerList` 的
        // 顺序看全服的玩家（Bamboo 的玩家编号按进服先后分配，按编号合并各维度）。够了
        // `limit`（只在 `arbitrary` 时）就直接返回。
        // Official `findPlayers`: only the source dimension's players when world-limited,
        // otherwise every player in `PlayerList` order (Bamboo allocates player ids in
        // join order, so the dimensions merge by id). Reaching `limit` (only with
        // `arbitrary`) returns at once.
        if !skip_players {
            let mut players: Vec<(PlayerId, &Region)> = if selector.world_limited {
                let dim = here.dim;
                here.players
                    .keys()
                    .filter(|&&id| world.player_dim(id) == dim)
                    .map(|&id| (id, here))
                    .collect()
            } else if super::command_world::broken(super::command_world::DimBreak::SelectorHereOnly)
            {
                let here = world.here();
                here.players.keys().map(|&id| (id, here)).collect()
            } else {
                world
                    .shares()
                    .flat_map(|region| region.players.keys().map(move |&id| (id, region)))
                    .collect()
            };
            if !selector.world_limited {
                players.sort_by_key(|(id, _)| *id);
            }
            for (player, region) in players {
                let target = Target::Player(player);
                if sight.admits(region, player)
                    && matches(world, region, target, selector, origin, volume, board)
                {
                    found.push(target);
                    if found.len() >= limit {
                        return Ok(found);
                    }
                }
            }
        }
        return Ok(sort_and_limit(world, found, selector, origin));
    }
    // 官方 `findEntities`：限定世界时只在来源的维度里 `addEntities`，否则按
    // `getAllLevels()` 的顺序每个维度一次；`addEntities` 开头 `size >= limit` 就不再加。
    // 一个维度里官方按实体 ID 升序；Bamboo 的玩家 ID 从 1 起、非玩家实体从
    // `FIRST_ENTITY_ID` 起，玩家在前。
    // Official `findEntities`: `addEntities` on the source's dimension when
    // world-limited, otherwise once per dimension in `getAllLevels()` order;
    // `addEntities` stops adding once `size >= limit`. Within a dimension vanilla walks
    // ascending entity ids; Bamboo's player ids start at 1 and non-player ids at
    // `FIRST_ENTITY_ID`, so players come first.
    let here_only = selector.world_limited
        || super::command_world::broken(super::command_world::DimBreak::SelectorHereOnly);
    let shares: Vec<&Region> = if here_only {
        vec![here]
    } else {
        world.shares().collect()
    };
    'dims: for region in shares {
        if found.len() >= limit {
            break;
        }
        if !skip_players {
            for player in region.players.keys() {
                // 限定世界时借进来的别的维度的玩家不算（见 `Dims::player_dim`）。
                // When world-limited, players lent in from another dimension do not count
                // (see `Dims::player_dim`).
                if selector.world_limited && world.player_dim(*player) != here.dim {
                    continue;
                }
                let target = Target::Player(*player);
                if sight.admits(region, *player)
                    && matches(world, region, target, selector, origin, volume, board)
                {
                    found.push(target);
                    if found.len() >= limit {
                        continue 'dims;
                    }
                }
            }
        }
        if !skip_entities && found.len() < limit {
            // 平常只有一块地；主控让全部岛坐着时逐块筛，再按 uid 归并：和同一张表里从头走到尾
            // 先后相同，每块地最多也只要剩下的那几个。谓词可能取随机数，取的先后也要一样，
            // 所以带谓词的先归并，再一个个问。
            // Normally one ground. With every island seated, filter each and merge by uid: the
            // same order as walking one table, and no ground needs more than what is left. A
            // predicate may draw random numbers, whose order has to match too, so with one the
            // candidates are merged first and then asked one by one.
            let start = found.len();
            let dim = region.dim;
            let ask_in_order =
                selector.filters.iter().any(|filter| {
                    matches!(filter, mc_bamboo_command::SelectorFilter::Predicate(..))
                }) && world.grounds(dim).nth(1).is_some();
            let mut waiting: Vec<(i32, usize, &Region)> = Vec::new();
            let mut grounds = 0;
            for (ground, region) in world.grounds(dim) {
                let first = found.len();
                let enough = limit.saturating_add(first - start);
                for_each_candidate_entity(
                    region,
                    volume,
                    selector,
                    origin,
                    limited_type,
                    &mut |public| {
                        if ask_in_order {
                            waiting.push((public.uid, ground, region));
                            return true;
                        }
                        let target = Target::World(public.uid);
                        if matches(world, region, target, selector, origin, volume, board) {
                            found.push(target);
                            world.note(public.uid, ground);
                            return found.len() < enough;
                        }
                        true
                    },
                );
                grounds += usize::from(found.len() > first);
            }
            if grounds > 1 && !broken(BorrowBreak::MissMerge) {
                found[start..].sort_by_key(|target| match *target {
                    Target::Player(PlayerId(id)) | Target::World(id) => id,
                });
            }
            waiting.sort_unstable_by_key(|&(uid, ..)| uid);
            for (uid, ground, region) in waiting {
                let target = Target::World(uid);
                if matches(world, region, target, selector, origin, volume, board) {
                    found.push(target);
                    world.note(uid, ground);
                    if found.len() >= limit {
                        break;
                    }
                }
            }
        }
    }
    Ok(sort_and_limit(world, found, selector, origin))
}

/// 按选择器的范围盒、正值 `type=`、`tag=` 和距离上界缩窄非玩家实体候选集合，保持 uid 升序。
/// `visit` 返回 `false` 时提前停止（用于 `arbitrary` 达到 `limit` 时截断）。
///
/// Narrow non-player candidates using the selector's volume box, positive `type=` filter,
/// `tag=` or finite distance upper bound while keeping ascending uid order.
/// Stops early when `visit` returns `false`.
fn for_each_candidate_entity(
    region: &Region,
    volume: Option<Aabb>,
    selector: &EntitySelector,
    origin: Vec3,
    limited_type: Option<i32>,
    visit: &mut dyn FnMut(&EntityPublic) -> bool,
) {
    if let Some(area) = volume {
        if let Some(ty) = limited_type {
            let types = [ty];
            let mut stop = false;
            region
                .entities
                .for_each_of_types_in(area, &types, &mut |public| {
                    if !stop && !public.removed && !visit(public) {
                        stop = true;
                    }
                });
        } else {
            region.entities.for_each_in_limited(area, 1, &mut |public| {
                if public.removed {
                    return false;
                }
                !visit(public)
            });
        }
        return;
    }
    let reach = selector
        .distance
        .and_then(|bounds| bounds.max)
        .filter(|max| max.is_finite() && (0.0..=1024.0).contains(max));
    // 带标签的通常只有几个：比这个类型的少，或者本来得走全表时，从它们里面挑。
    // Few entities carry a tag: pick from those when they are fewer than the type's, or when
    // the whole table would be walked.
    let tagged_is_narrower = match limited_type {
        Some(ty) => region.entities.tagged_count() < region.entities.count_of_type(ty),
        None => reach.is_none(),
    };
    if tagged_is_narrower && only_tagged(selector) {
        region
            .entities
            .for_each_tagged(limited_type, &mut |public| public.removed || visit(public));
        return;
    }
    if let Some(ty) = limited_type {
        for uid in region.entities.uids_of_type(ty) {
            if let Some(public) = region.entities.public_at(uid)
                && !public.removed
                && !visit(public)
            {
                return;
            }
        }
        return;
    }
    if let Some(max) = reach {
        // `distance` 按脚底距离算；加 1 格余量确保挂画/展示框等碰撞盒偏移不漏。
        let r = max + 1.0;
        let area = Aabb::new(
            origin.x - r,
            origin.y - r,
            origin.z - r,
            origin.x + r,
            origin.y + r,
            origin.z + r,
        );
        region.entities.for_each_in_limited(area, 1, &mut |public| {
            if public.removed {
                return false;
            }
            !visit(public)
        });
        return;
    }
    for public in region.entities.iter_public() {
        if !public.removed && !visit(public) {
            return;
        }
    }
}

/// 这个选择器是不是只选得中带标签的实体：`tag=名字` 或者 `tag=!`。`predicate=` 可能取随机数，
/// 写在标签前面时每个实体都要先问它，不能跳过没有标签的。
///
/// Whether the selector can only pick entities with a tag: `tag=name` or `tag=!`. A
/// `predicate=` may draw random numbers, and one written before the tag is asked of every
/// entity first, so untagged ones cannot be skipped.
fn only_tagged(selector: &EntitySelector) -> bool {
    use mc_bamboo_command::SelectorFilter;
    selector
        .filters
        .iter()
        .take_while(|filter| !matches!(filter, SelectorFilter::Predicate(..)))
        .any(|filter| match filter {
            SelectorFilter::Tag(tag, inverted) => tag.is_empty() == *inverted,
            _ => false,
        })
}

/// 官方 `EntitySelectorParser.limitToType`：正值的 `type=` 已经把候选缩到一个类型；
/// 这里用它跳过肯定不匹配的另一类实体（过滤仍会逐项复核）。
///
/// Official `EntitySelectorParser.limitToType`: a positive `type=` already
/// narrows the candidate set; skip the other class here (filtering still checks
/// each candidate).
fn positive_type(selector: &EntitySelector) -> Option<i32> {
    let name = selector.type_name.as_deref()?;
    mc_bamboo_data::registries::entity_type::NAMES
        .iter()
        .position(|entry| *entry == name || entry.strip_prefix("minecraft:") == Some(name))
        .and_then(|id| i32::try_from(id).ok())
}

/// 官方 `getResultLimit`：`arbitrary` 时才按 `limit` 提前收手。
fn result_limit(selector: &EntitySelector) -> usize {
    let limit = if matches!(selector.order, SortOrder::Arbitrary) {
        selector.max_results
    } else {
        i32::MAX
    };
    usize::try_from(limit.max(0)).unwrap_or(usize::MAX)
}

/// 官方 `PlayerList.getPlayerByName`：全服找，不分维度。
///
/// Official `PlayerList.getPlayerByName`: server-wide, any dimension.
fn player_by_name(world: &impl Dims, name: &str) -> Option<Target> {
    world
        .shares()
        .find_map(|region| player_by_name_in(region, name))
}

fn player_by_name_in(region: &Region, name: &str) -> Option<Target> {
    region
        .players
        .iter()
        .find(|(_, player)| player.name.eq_ignore_ascii_case(name))
        .map(|(id, _)| Target::Player(*id))
}

/// 官方 `findEntities` 的 UUID 分支：按 `getAllLevels()` 的顺序在每个维度里找（玩家先看
/// `PlayerList`）。
///
/// The UUID branch of official `findEntities`: each dimension in `getAllLevels()` order
/// (players through `PlayerList` first).
pub(super) fn entity_by_uuid(world: &impl Dims, uuid: uuid::Uuid) -> Option<Target> {
    world
        .shares()
        .find_map(|region| player_by_uuid_in(region, uuid))
        .or_else(|| {
            mc_bamboo_core::DimId::ALL
                .into_iter()
                .flat_map(|dim| world.grounds(dim))
                .find_map(|(_, region)| entity_by_uuid_in(region, uuid))
        })
}

fn player_by_uuid_in(region: &Region, uuid: uuid::Uuid) -> Option<Target> {
    let bytes = uuid.as_bytes();
    region
        .players
        .iter()
        .find(|(_, player)| player.uuid.as_bytes() == bytes)
        .map(|(id, _)| Target::Player(*id))
}

pub(super) fn entity_by_uuid_in(region: &Region, uuid: uuid::Uuid) -> Option<Target> {
    let uid = region.entities.registered_uid(uuid.as_bytes())?;
    region
        .entities
        .public_at(uid)
        .map(|public| Target::World(public.uid))
}

/// 一个候选过不过全部选项。
fn matches(
    world: &impl Dims,
    region: &Region,
    target: Target,
    selector: &EntitySelector,
    origin: Vec3,
    volume: Option<Aabb>,
    board: Option<&crate::scoreboard::Scoreboard>,
) -> bool {
    let (player, public, row) = match target {
        Target::Player(id) => (region.players.get(&id).map(Box::as_ref), None, None),
        Target::World(uid) => (
            None,
            region.entities.public_at(uid),
            region
                .entities
                .row_of(uid)
                .and_then(|row| region.entities.row_at(row)),
        ),
    };
    let Some(facts) = Facts::of(player, public, row) else {
        return false;
    };
    let board = board.unwrap_or(&region.global.scoreboard);
    matches_facts(facts, selector, origin, volume, board, |filter| {
        use mc_bamboo_command::SelectorFilter;
        match filter {
            SelectorFilter::Nbt(tag, inverted) => {
                let found = match target {
                    Target::Player(_) => player.map(crate::player_save::entity_tag),
                    Target::World(_) => {
                        row.and_then(|row| super::data_source::selector_entity_tag(region, row))
                    }
                };
                found.is_some_and(|found| mc_bamboo_loot::compare_nbt(tag, &found)) != *inverted
            }
            SelectorFilter::Predicate(name, inverted) => {
                let position = player
                    .map(Player::position)
                    .or_else(|| public.map(|p| p.position))
                    .unwrap_or(origin);
                let sight = world.sight(region.dim);
                super::predicate_view::named(sight, position, name, || {
                    super::predicate_view::entity_view(sight, target, 0)
                })
                .is_some_and(|pass| pass != *inverted)
            }
            SelectorFilter::Advancements(tests) => player.is_some_and(|player| {
                use mc_bamboo_loot::LevelView;
                let level = super::predicate_view::CommandLevel::new(region);
                tests.iter().all(|(name, test)| {
                    level
                        .player_advancement(&player.name, name)
                        .flatten()
                        .is_some_and(|progress| match test {
                            mc_bamboo_command::AdvancementTest::Done(done) => {
                                progress.done == *done
                            }
                            mc_bamboo_command::AdvancementTest::Criteria(required) => required
                                .iter()
                                .all(|(name, done)| progress.criteria.get(name) == Some(done)),
                        })
                })
            }),
            _ => false,
        }
    })
}

/// 实体尚未入表时，从这行直接读 NBT 或构造谓词视角。
/// Read NBT and predicate data from the detached source before it enters the entity table.
pub(super) fn matches_self(
    world: &impl Dims,
    dim: mc_bamboo_core::DimId,
    row: &mc_bamboo_blocks::entity::EntityRow,
    selector: &EntitySelector,
) -> bool {
    use mc_bamboo_command::SelectorFilter;
    let origin = selector.position(row.public.position);
    let region = world.ground(
        dim,
        mc_bamboo_core::BlockPos::containing(row.public.position),
    );
    Facts::of(None, Some(&row.public), Some(row)).is_some_and(|facts| {
        matches_facts(
            facts,
            selector,
            origin,
            volume_box(origin, selector),
            &world.here().global.scoreboard,
            |filter| match filter {
                SelectorFilter::Nbt(tag, inverted) => {
                    super::data_source::selector_entity_tag(region, row)
                        .is_some_and(|found| mc_bamboo_loot::compare_nbt(tag, &found))
                        != *inverted
                }
                SelectorFilter::Predicate(name, inverted) => {
                    let sight = world.sight(dim);
                    super::predicate_view::named(sight, row.public.position, name, || {
                        Some(super::predicate_view::row_view(sight, region, row, 0))
                    })
                    .is_some_and(|pass| pass != *inverted)
                }
                _ => false,
            },
        )
    })
}

fn matches_facts(
    facts: Facts<'_>,
    selector: &EntitySelector,
    origin: Vec3,
    volume: Option<Aabb>,
    board: &crate::scoreboard::Scoreboard,
    dynamic: impl Fn(&mc_bamboo_command::SelectorFilter) -> bool,
) -> bool {
    use mc_bamboo_command::SelectorFilter;
    for filter in &selector.filters {
        let passed = match filter {
            SelectorFilter::Name(name, inverted) => (facts.plain_name_matches(name)) != *inverted,
            SelectorFilter::Type(name, inverted) => {
                is_same_type(name, facts.entity_type) != *inverted
            }
            SelectorFilter::TypeTag(tag, inverted) => {
                entity_tag_has(tag, facts.entity_type) != *inverted
            }
            SelectorFilter::GameMode(mode, inverted) => facts
                .game_mode
                .is_some_and(|value| same_mode(value, *mode) != *inverted),
            SelectorFilter::Tag(tag, inverted) => {
                (if tag.is_empty() {
                    facts.tags.is_empty()
                } else {
                    facts.tags.contains(tag)
                }) != *inverted
            }
            SelectorFilter::Team(team, inverted) => {
                let holder = facts.entity.map(crate::scoreboard::entity_holder);
                (board
                    .team_of(holder.as_deref().unwrap_or(facts.score_name))
                    .unwrap_or("")
                    == team)
                    != *inverted
            }
            SelectorFilter::Scores(scores) => {
                let holder = facts.entity.map(crate::scoreboard::entity_holder);
                scores.iter().all(|(objective, bounds)| {
                    board.score_in(
                        holder.as_deref().unwrap_or(facts.score_name),
                        objective,
                        |value| bounds.contains(value),
                    )
                })
            }
            other => dynamic(other),
        };
        if !passed {
            return false;
        }
    }
    // `level=` 只对 `ServerPlayer.experienceLevel` 生效：非玩家实体永远不匹配，
    // Bamboo 的玩家等级恒为 0。
    // `level=` tests `ServerPlayer.experienceLevel` only: non-player entities
    // never match; Bamboo players are always level 0.
    if selector
        .level
        .as_ref()
        .is_some_and(|bounds| facts.entity.is_some() || !bounds.contains(0))
    {
        return false;
    }
    if selector
        .rotation_x
        .as_ref()
        .is_some_and(|bounds| !matches_rotation(*bounds, facts.pitch))
    {
        return false;
    }
    if selector
        .rotation_y
        .as_ref()
        .is_some_and(|bounds| !matches_rotation(*bounds, facts.yaw))
    {
        return false;
    }
    if volume.is_some_and(|box_| !box_.intersects(facts.bounding_box)) {
        return false;
    }
    if selector
        .distance
        .as_ref()
        .is_some_and(|bounds| !matches_sqr(*bounds, facts.position.distance_to_sqr(origin)))
    {
        return false;
    }
    true
}

/// 一个候选在过滤时要读的字段。
struct Facts<'a> {
    player_name: Option<&'a str>,
    row: Option<&'a mc_bamboo_blocks::entity::EntityRow>,
    entity_type: i32,
    game_mode: Option<GameMode>,
    tags: &'a [String],
    pitch: f32,
    yaw: f32,
    bounding_box: Aabb,
    position: Vec3,
    /// 玩家的记分板名字；非玩家实体见 `entity`。
    ///
    /// A player's scoreboard name; for other entities see `entity`.
    score_name: &'a str,
    /// 非玩家实体，`scores=` 要按它的 UUID 查分。
    ///
    /// A non-player entity, whose UUID `scores=` looks up.
    entity: Option<&'a EntityPublic>,
}

impl<'a> Facts<'a> {
    fn plain_name_matches(&self, target: &str) -> bool {
        if let Some(name) = self.player_name {
            return name == target;
        }
        self.entity
            .is_some_and(|public| plain_name_of(public, self.row) == target)
    }

    fn of(
        player: Option<&'a Player>,
        public: Option<&'a EntityPublic>,
        row: Option<&'a mc_bamboo_blocks::entity::EntityRow>,
    ) -> Option<Self> {
        match (player, public, row) {
            (Some(player), _, _) => Some(Self {
                player_name: Some(player.name.as_str()),
                row: None,
                entity_type: entity_type::PLAYER,
                game_mode: Some(player.game_mode),
                tags: &player.tags,
                pitch: player.pitch,
                yaw: player.yaw,
                bounding_box: player.bounding_box(),
                position: player.position(),
                score_name: player.name.as_str(),
                entity: None,
            }),
            (None, Some(public), row) => {
                let (pitch, yaw) = match &public.kind {
                    mc_bamboo_blocks::entity::KindPublic::Mob(mob) => (mob.x_rot, public.yaw),
                    mc_bamboo_blocks::entity::KindPublic::Decor(data) => (data.x_rot, public.yaw),
                    _ => (0.0, public.yaw),
                };
                // `Entity.entityTags()` 存在存档那一半；公开那一半没有带出来。
                // `Entity.entityTags()` lives in the archive half, not the public half.
                let tags = row.map_or(&[][..], mc_bamboo_blocks::entity::EntityRow::tags);
                Some(Self {
                    player_name: None,
                    row,
                    entity_type: public.kind.entity_type(),
                    game_mode: None,
                    tags,
                    pitch,
                    yaw,
                    bounding_box: public.bounding_box(),
                    position: public.position,
                    score_name: "",
                    entity: Some(public),
                })
            }
            (None, None, _) => None,
        }
    }
}

/// 官方 `Entity.getPlainTextName()`：`getName().getString()`。有自定义名字时是它，否则是类型名
/// （`getTypeName()`：掉落物是物品名，下落的方块是「Falling 方块名」，村民按职业）；
/// 翻译键按专用服务端自带的英语语言表展开。
///
/// Vanilla `Entity.getPlainTextName()`: `getName().getString()`. The custom name when there
/// is one, else the type name (`getTypeName()`: an item entity's item name, "Falling <block>"
/// for a falling block, a villager's profession), with translation keys resolved through
/// the dedicated server's bundled English language table.
fn plain_name_of(
    public: &EntityPublic,
    row: Option<&mc_bamboo_blocks::entity::EntityRow>,
) -> String {
    use mc_bamboo_blocks::entity::{KindPublic, KindState};
    use mc_bamboo_protocol::text::Component;
    let custom = match &public.kind {
        KindPublic::Mob(mob) => mob.custom_name.as_ref(),
        KindPublic::Decor(data) => data.base.custom_name.as_ref(),
        KindPublic::Cushion(cushion) => cushion.base.custom_name.as_ref(),
        _ => None,
    }
    .or_else(|| {
        row.and_then(|row| match &row.state.kind {
            KindState::Mob(mob) => mob.custom_name.as_ref(),
            _ => None,
        })
    });
    let name = match (custom, &public.kind) {
        (Some(tag), _) => tag.clone(),
        (None, KindPublic::Item { stack, .. }) => tag_of(crate::item_names::item_name(stack)),
        (None, KindPublic::FallingBlock { state, .. }) => {
            let block = state.block().name.replacen(':', ".", 1);
            tag_of(Component::translate(
                "entity.minecraft.falling_block_type",
                [Component::translate(format!("block.{block}"), []).into()],
            ))
        }
        (None, KindPublic::Mob(mob)) if mob.villager.is_some() => {
            let profession = mob
                .villager
                .as_ref()
                .and_then(|villager| mc_bamboo_data::villager::profession(villager.profession))
                .map_or("minecraft:none", |profession| profession.name);
            let (namespace, path) = profession
                .split_once(':')
                .unwrap_or(("minecraft", profession));
            tag_of(Component::translate(
                format!("entity.{namespace}.villager.{path}"),
                [],
            ))
        }
        (None, kind) => {
            let name = entity_type::NAMES
                .get(kind.entity_type() as usize)
                .copied()
                .unwrap_or("minecraft:pig");
            let (namespace, path) = name.split_once(':').unwrap_or(("minecraft", name));
            tag_of(Component::translate(
                format!("entity.{namespace}.{path}"),
                [],
            ))
        }
    };
    let mut text = String::new();
    super::rcon_text::append(&name, &mut text);
    text
}

/// 组件的线上标签（翻译参数的标签就是组件本身）。
///
/// A component's wire tag (a translation argument's tag is the component itself).
fn tag_of(component: mc_bamboo_protocol::text::Component) -> mc_bamboo_nbt::Tag {
    mc_bamboo_protocol::text::TranslateArg::from(component).into_tag()
}

/// 选择器的角度区间可以跨过 ±180°。Selector angle ranges can cross ±180°.
fn matches_rotation(bounds: NumberBounds<f32>, angle: f32) -> bool {
    let min = wrap_degrees(bounds.min.unwrap_or(0.0));
    let max = wrap_degrees(bounds.max.unwrap_or(359.0));
    let angle = wrap_degrees(angle);
    if min > max {
        angle >= min || angle <= max
    } else {
        (min..=max).contains(&angle)
    }
}

fn is_same_type(name: &str, id: i32) -> bool {
    if is_player_type(name) {
        return id == entity_type::PLAYER;
    }
    let full = name.strip_prefix("minecraft:").unwrap_or(name);
    mc_bamboo_data::registries::entity_type::NAMES
        .get(id as usize)
        .is_some_and(|entry| entry.strip_prefix("minecraft:") == Some(full))
}

fn is_player_type(name: &str) -> bool {
    name == "minecraft:player" || name == "player"
}

fn same_mode(player: GameMode, filter: CommandGameMode) -> bool {
    player as i32 == filter.id()
}

fn entity_tag_has(tag: &str, id: i32) -> bool {
    mc_bamboo_data::active_tags()
        .groups
        .iter()
        .find(|group| group.registry == "minecraft:entity_type")
        .and_then(|group| group.tags.iter().find(|entry| entry.name == tag))
        .is_some_and(|entry| entry.ids.contains(&id))
}

fn matches_sqr(bounds: NumberBounds<f64>, distance_sqr: f64) -> bool {
    if let Some(min) = bounds.min
        && distance_sqr < min * min
    {
        return false;
    }
    if let Some(max) = bounds.max
        && distance_sqr > max * max
    {
        return false;
    }
    true
}

/// 官方 `EntitySelectorParser.getSelector` / `createAabb`：
/// `dx/dy/dz` 是从原点出发的相对盒，负轴 `[d, 0]`、非负轴 `[0, d+1]`；
/// 没写 delta 但 `distance` 有上限时，用 `[-max, max+1]` 的立方盒先筛一遍。
///
/// Official `EntitySelectorParser.getSelector` / `createAabb`: deltas describe
/// `[d, 0]` on a negative axis and `[0, d+1]` otherwise; without deltas a
/// bounded `distance` prefilters with a `[-max, max+1]` cube.
fn volume_box(origin: Vec3, selector: &EntitySelector) -> Option<Aabb> {
    let box_ =
        if selector.delta_x.is_none() && selector.delta_y.is_none() && selector.delta_z.is_none() {
            let max = selector.distance?.max?;
            Aabb::new(
                origin.x - max,
                origin.y - max,
                origin.z - max,
                origin.x + max + 1.0,
                origin.y + max + 1.0,
                origin.z + max + 1.0,
            )
        } else {
            let axis = |value: Option<f64>| {
                let value = value.unwrap_or(0.0);
                if value < 0.0 {
                    (value, 0.0)
                } else {
                    (0.0, value + 1.0)
                }
            };
            let (x0, x1) = axis(selector.delta_x);
            let (y0, y1) = axis(selector.delta_y);
            let (z0, z1) = axis(selector.delta_z);
            Aabb::new(
                origin.x + x0,
                origin.y + y0,
                origin.z + z0,
                origin.x + x1,
                origin.y + y1,
                origin.z + z1,
            )
        };
    Some(box_)
}

/// 官方 `sortAndLimit`：多于一个候选才排序，最后截断到 `maxResults`。
fn sort_and_limit(
    region: &impl Dims,
    mut found: Vec<Target>,
    selector: &EntitySelector,
    origin: Vec3,
) -> Vec<Target> {
    if found.len() > 1 {
        match selector.order {
            SortOrder::Arbitrary => {}
            SortOrder::Nearest => found.sort_by_key(|target| distance_key(region, target, origin)),
            SortOrder::Furthest => {
                found.sort_by_key(|target| std::cmp::Reverse(distance_key(region, target, origin)))
            }
            // 官方 `Collections.shuffle` 用的是 `java.util.Random`，不是 `level.random`。
            //
            // Official `Collections.shuffle` uses `java.util.Random`, not `level.random`.
            SortOrder::Random => shuffle(&mut found),
        }
    }
    let limit = selector.max_results.max(0);
    if (found.len() as i64) > i64::from(limit) {
        found.truncate(limit as usize);
    }
    found
}

/// `Doubles.compare` 的保序位模式；距离都是有限数，NaN 也按官方的位序排。
fn distance_key(region: &impl Dims, target: &Target, origin: Vec3) -> u64 {
    let squared = distance_sqr(region, target, origin);
    if squared.is_nan() {
        u64::MAX
    } else if squared == 0.0 {
        // `Doubles.compare` 让 -0.0 排在 +0.0 之前。
        1u64 << 63
    } else if squared.is_sign_negative() {
        !squared.to_bits()
    } else {
        squared.to_bits() | (1u64 << 63)
    }
}

fn distance_sqr(world: &impl Dims, target: &Target, origin: Vec3) -> f64 {
    let region = world.holder(*target);
    match *target {
        Target::Player(id) => region
            .players
            .get(&id)
            .map(|player| player.position().distance_to_sqr(origin))
            .unwrap_or(f64::MAX),
        Target::World(uid) => region
            .entities
            .public_at(uid)
            .map(|public| public.position.distance_to_sqr(origin))
            .unwrap_or(f64::MAX),
    }
}

/// 官方 `EntitySelectorParser.ORDER_RANDOM` 是 `Collections.shuffle(list)`：
/// 它用 `java.util.Collections` 里进程共用的那个不带种子的 `java.util.Random`，
/// 和 `level.random` / 实体自己的随机源都无关，所以它不推进世界的随机源。
/// Bamboo 同样用一份进程级的 `JavaRandom`（等价于 `java.util.Random`），
/// `nextInt(bound)` 的次数、顺序和 `Collections.shuffle` 一致。
///
/// Official `EntitySelectorParser.ORDER_RANDOM` is `Collections.shuffle(list)`,
/// which uses the process-wide unseeded `java.util.Random` held inside
/// `java.util.Collections`, not `level.random` or any entity random. Bamboo
/// keeps one process-wide `JavaRandom` with the same `nextInt(bound)` draws.
/// `Collections.shuffle` 的进程级随机源（官方 `java.util.Collections` 里那一份）。
/// The process-wide source behind `Collections.shuffle` (the one in official
/// `java.util.Collections`).
#[cfg(not(test))]
static SHUFFLE_RANDOM: OnceLock<Mutex<JavaRandom>> = OnceLock::new();

#[cfg(not(test))]
fn shuffle(ids: &mut [Target]) {
    let mut random = SHUFFLE_RANDOM
        .get_or_init(|| Mutex::new(JavaRandom::new(SHUFFLE_SEED)))
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    random.shuffle(ids);
}

/// 进程级随机源的初始种子。
const SHUFFLE_SEED: i64 = 0x6a09_e667_f3bc_c909;

// 单元测试在同一个进程里并行跑，各自重置、各自取数；进程级的一份会被别的测试插队，
// 双跑对照的两份世界就取到不同的序列。测试构建里每条测试线程各用一份（命令都在
// 跑世界的那条线程上执行），正式构建仍是进程级的一份。
// Unit tests run in parallel in one process, each resetting and drawing; a
// single process-wide source would let another test cut in between the two
// halves of a comparison. Test builds keep one per test thread (commands run
// on the world's thread); release builds keep the process-wide one.
#[cfg(test)]
thread_local! {
    static SHUFFLE_RANDOM: std::cell::RefCell<JavaRandom> =
        std::cell::RefCell::new(JavaRandom::new(SHUFFLE_SEED));
}

#[cfg(test)]
fn shuffle(ids: &mut [Target]) {
    SHUFFLE_RANDOM.with(|random| random.borrow_mut().shuffle(ids));
}

/// 测试专用：把 `sort=random` 的进程级随机源重置回初始值，让两份对照世界
/// 从同一个状态各跑一遍（计划 4.5.1 第 7 节）。正式路径不调用。
///
/// Test-only: reset the process-wide `sort=random` source so two comparison
/// worlds start from the same state (plan 4.5.1, section 7).
#[cfg(test)]
pub(crate) fn reset_shuffle_random() {
    SHUFFLE_RANDOM.with(|random| *random.borrow_mut() = JavaRandom::new(SHUFFLE_SEED));
}

#[cfg(test)]
mod predicate_tests {
    use super::*;

    #[test]
    fn selector_options_short_circuit_before_consuming_the_world_random() {
        use mc_bamboo_command::{StringReader, argument::entity::parse_entity};
        let (_, mut region, id) = crate::command::tests::world_with("Kitten", 2);
        let mut layers = mc_bamboo_loot::data::Layers::default();
        layers
            .layer_mut(mc_bamboo_loot::data::Kind::Predicate)
            .insert(
                "test:roll".into(),
                r#"{"type":"random_chance","chance":1.0}"#,
            );
        let loot = mc_bamboo_loot::LootData::new(
            std::sync::Arc::clone(&region.global.data.tag_snapshot),
            layers,
        );
        region.global.data = std::sync::Arc::new(crate::datapack::DataGeneration {
            loot: std::sync::Arc::new(loot),
            ..Default::default()
        });
        let source = source::of(&region, id);
        let parse = |text| parse_entity(&mut StringReader::new(text), false, false).unwrap();
        let before = region.random.source().seed();
        for text in [
            "@s[nbt={missing:1},predicate=test:roll]",
            "@s[tag=absent,predicate=test:roll]",
        ] {
            assert!(
                targets_with(
                    &region,
                    source,
                    Reach::public(&region),
                    parse(text).as_entity().unwrap()
                )
                .is_ok_and(|found| found.is_empty())
            );
            assert_eq!(region.random.source().seed(), before);
        }
        let after_roll = parse("@s[predicate=test:roll,nbt={missing:1}]");
        let selector = after_roll.as_entity().unwrap();
        assert!(
            targets_with(&region, source, Reach::public(&region), selector)
                .is_ok_and(|found| found.is_empty())
        );
        assert_ne!(region.random.source().seed(), before);
        region.global.data = Default::default();
        assert!(
            targets_with(
                &region,
                source,
                Reach::public(&region),
                parse("@s[predicate=!test:roll]").as_entity().unwrap()
            )
            .is_ok_and(|found| found.is_empty())
        );
    }
}

#[cfg(test)]
mod tagged_tests {
    use super::*;

    /// `tag=` 只看带标签的那几行：选出来的是谁、先后、取过几次随机数，都和从头到尾逐个看一遍
    /// 相同。
    ///
    /// A `tag=` selector looks only at the tagged rows: whom it picks, in which order, and how
    /// many random numbers it draws equal walking the whole table.
    #[test]
    fn a_tag_filter_picks_what_walking_the_whole_table_would() {
        use mc_bamboo_blocks::{LevelRandom, entity::Entity};
        use mc_bamboo_command::{StringReader, argument::entity::parse_entity};

        let (_, mut region, id) = crate::command::tests::world_with("Kitten", 2);
        let mut layers = mc_bamboo_loot::data::Layers::default();
        layers
            .layer_mut(mc_bamboo_loot::data::Kind::Predicate)
            .insert(
                "test:coin".into(),
                r#"{"type":"random_chance","chance":0.5}"#,
            );
        let loot = mc_bamboo_loot::LootData::new(
            std::sync::Arc::clone(&region.global.data.tag_snapshot),
            layers,
        );
        region.global.data = std::sync::Arc::new(crate::datapack::DataGeneration {
            loot: std::sync::Arc::new(loot),
            ..Default::default()
        });
        for i in 0..40 {
            let at = Vec3::new(f64::from(i), 70.0, 0.5);
            let mut entity = match i % 3 {
                0 => Entity::cow(at),
                1 => Entity::experience_orb(at, 1),
                _ => Entity::zombie(at),
            };
            for (name, every) in [("a", 4), ("b", 6)] {
                if i % every == 0 {
                    entity.tags_mut().push(name.to_owned());
                }
            }
            region.entities.spawn(entity);
        }
        let source = source::of(&region, id);
        let check = |region: &mut Region| {
            let everyone = region.entities.ids();
            for (text, narrowed) in [
                ("@e[tag=a]", true),
                ("@e[tag=!]", true),
                ("@e[tag=a,tag=b]", true),
                ("@e[tag=!b,tag=a]", true),
                ("@e[tag=nobody]", true),
                ("@e[type=cow,tag=a]", true),
                ("@e[type=!cow,tag=a]", true),
                ("@e[tag=a,limit=3]", true),
                ("@e[tag=a,sort=furthest,limit=4]", true),
                ("@e[tag=a,distance=9..]", true),
                ("@e[tag=a,predicate=test:coin]", true),
                ("@e[tag=a,predicate=test:coin,limit=2]", true),
                ("@e[tag=a,distance=..14]", false),
                ("@e[tag=]", false),
                ("@e[tag=!a]", false),
                ("@e[predicate=test:coin,tag=a]", false),
                ("@e[type=cow,predicate=test:coin,tag=a]", false),
            ] {
                let parsed = parse_entity(&mut StringReader::new(text), false, false).unwrap();
                let selector = parsed.as_entity().unwrap();
                region.random = LevelRandom::new(3);
                let Ok(found) = targets_with(region, source, Reach::public(region), selector)
                else {
                    panic!("{text} 选不出来");
                };
                let drawn = region.random.source().seed();
                region.random = LevelRandom::new(3);
                let origin = selector.position(source.position);
                let volume = volume_box(origin, selector);
                let players = region.players.keys().map(|&id| Target::Player(id));
                let all = players.chain(everyone.iter().map(|&uid| Target::World(uid)));
                let each: Vec<Target> = all
                    .filter(|&target| {
                        matches(region, region, target, selector, origin, volume, None)
                    })
                    .take(result_limit(selector))
                    .collect();
                let each = sort_and_limit(region, each, selector, origin);
                assert_eq!(found, each, "{text}");
                assert_eq!(drawn, region.random.source().seed(), "{text}");
                let mut looked_at = 0;
                for_each_candidate_entity(
                    region,
                    volume,
                    selector,
                    origin,
                    positive_type(selector),
                    &mut |_| {
                        looked_at += 1;
                        true
                    },
                );
                assert!(
                    !narrowed || looked_at <= region.entities.tagged_count(),
                    "{text} 看了 {looked_at} 个"
                );
            }
        };
        check(&mut region);
        for (index, uid) in region.entities.ids().into_iter().enumerate() {
            region.entities.with_mut(uid, |entity| match index % 5 {
                0 => entity.tags_mut().clear(),
                1 => entity.tags_mut().push("a".to_owned()),
                2 => entity.removed = true,
                _ => {}
            });
        }
        check(&mut region);
    }
}
