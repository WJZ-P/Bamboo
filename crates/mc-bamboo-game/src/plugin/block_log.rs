//! 事件 215 `BlockChanges`：一刻里改过的方块，记下来，方块阶段之后一次交给要的插件。
//!
//! 每座岛一本，没有插件要时没有这本账，写方块的那条路只多看一眼有没有。所有的写都从
//! `RegionLevel::write_block` 过，插件成片写的另走 `Sections::commit`，两处各记一笔，红石缓存
//! 重放的也在里面。
//!
//! 原因有两个来处。玩家的包、命令、插件、实体、随机刻、火、流体、爆炸开始时说一声「从现在起是
//! 我」（[`Blame`]）；计划刻、方块事件、方块实体里的由新旧状态认，因为红石缓存命中时逻辑根本没
//! 跑，只剩下要写的方块。
//!
//! Event 215 `BlockChanges`: the blocks changed during a tick, recorded and handed once, after the
//! block phase, to the plugins that asked.
//!
//! Each island keeps one log, which does not exist while no plugin wants it, so the write path only
//! looks whether it is there. Every write passes `RegionLevel::write_block`, except bulk writes by
//! plugins, which pass `Sections::commit`; both record here, replays of the redstone cache included.
//!
//! The cause comes from one of two places. Player packets, commands, plugins, entities, random
//! ticks, fire, fluids and explosions say "it is me from now on" ([`Blame`]). Within scheduled
//! ticks, block events and block entities it is told from the two states, because on a redstone
//! cache hit no logic runs at all and the blocks to write are all there is.
use super::{abi, handle, header, scoped};
use crate::{inbound::PlayerId, interaction::BlockChanges, region::Region};
use mc_bamboo_blocks::{
    BlockState,
    block_hooks::{Blame, Cause, Who},
    entity::hooks::Subject,
    state::{CRAFTING, ENABLED, EXTENDED, LIT, LOCKED, POWER, POWERED, TRIGGERED},
    world::UPDATE_MOVE_BY_PISTON,
};
use mc_bamboo_core::BlockPos;
use mc_bamboo_data::{BlockAncestor, blocks, registries::entity_type};
use mc_bamboo_plugin::HookTable;

/// 一批最多这么多条，契约定的。 / Entries per batch, set by the contract.
const BATCH: usize = 4096;
/// 一座岛一刻最多记这么多格，约 15 MB；再多的不记，服务端日志里说少了多少。
/// Cells one island records per tick, about 15 MB. Beyond that they are left out and the server log
/// tells how many.
pub(crate) const CELLS: usize = 1 << 19;

/// 插件写的，是谁不沿用。 / Written by a plugin, whoever acted before.
pub(crate) const PLUGIN: Blame = Blame {
    cause: Cause::Plugin,
    actor: Who::Nobody,
};

/// 命令写的，谁发的沿用外面的。 / Written by a command, whoever sent it stays.
pub(crate) const COMMAND: Blame = Blame {
    cause: Cause::Command,
    actor: Who::Same,
};

struct Row {
    pos: BlockPos,
    before: u32,
    after: u32,
    /// [`Log::actors`] 的下标加一，0 是没有。 / Index into [`Log::actors`] plus one; 0 is nobody.
    actor: u32,
    cause: u8,
}

#[derive(Default)]
pub(crate) struct Log {
    /// 有插件要的那些 `1 << CAUSE_*`。 / The `1 << CAUSE_*` some plugin wants.
    wanted: u32,
    cause: Cause,
    actor: Option<Subject>,
    /// 现在这个人已经记进 [`Self::actors`] 了。 / Where the current actor is in [`Self::actors`].
    known: Option<u32>,
    rows: Vec<Row>,
    actors: Vec<Subject>,
    lost: u64,
}

impl std::fmt::Debug for Log {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Log")
            .field("rows", &self.rows.len())
            .finish()
    }
}

fn is_a(state: BlockState, kinds: &[BlockAncestor]) -> bool {
    kinds.iter().any(|&kind| state.is_a(kind))
}

/// 通电、断电引起的状态变化。 / A state change that comes from power going on or off.
fn is_redstone(old: BlockState, new: BlockState) -> bool {
    use BlockAncestor::{CopperBulbBlock, RedStoneOreBlock, RedstoneLampBlock, RedstoneTorchBlock};
    let flipped = |property| old.try_get(property) != new.try_get(property);
    [POWERED, EXTENDED, TRIGGERED, ENABLED, LOCKED, CRAFTING]
        .into_iter()
        .any(flipped)
        || old.try_get(POWER) != new.try_get(POWER)
        // 熔炉、营火、蜡烛也有「亮着」，那不是红石。 / Furnaces, campfires and candles are lit too, not
        // by redstone.
        || flipped(LIT)
            && is_a(old, &[RedstoneTorchBlock, RedstoneLampBlock, RedStoneOreBlock, CopperBulbBlock])
}

/// 方块自己变的，从新旧状态看是因为什么。 / Why a block changed by its own workings, told from the states.
fn from_states(old: BlockState, new: BlockState) -> u8 {
    use BlockAncestor::{BaseFireBlock, LiquidBlock, PistonBaseBlock, PistonHeadBlock, TntBlock};
    if old.is_same_block(new) {
        return if is_redstone(old, new) || is_a(old, &[BlockAncestor::RedstoneWireBlock]) {
            abi::CAUSE_REDSTONE
        } else {
            abi::CAUSE_GROWTH
        };
    }
    if is_a(old, &[PistonHeadBlock, PistonBaseBlock]) || is_a(new, &[PistonHeadBlock]) {
        abi::CAUSE_PISTON
    } else if is_a(old, &[BaseFireBlock]) || is_a(new, &[BaseFireBlock]) {
        abi::CAUSE_FIRE
    } else if is_a(old, &[TntBlock]) && new.is_air() {
        abi::CAUSE_REDSTONE
    } else if new.is_air() {
        // 流体干了也是空气，别的就是掉了。 / A dried fluid leaves air too; anything else dropped.
        if is_a(old, &[LiquidBlock]) {
            abi::CAUSE_FLUID
        } else {
            abi::CAUSE_DROP
        }
    } else if is_a(old, &[LiquidBlock]) || is_a(new, &[LiquidBlock]) {
        // 含水的方块掉了会留下水。 / A waterlogged block that drops leaves its water.
        if old.fluid().fluid() == new.fluid().fluid() {
            abi::CAUSE_DROP
        } else {
            abi::CAUSE_FLUID
        }
    } else {
        abi::CAUSE_GROWTH
    }
}

fn cause_of(blame: Cause, old: BlockState, new: BlockState, flags: u32) -> u8 {
    if flags & UPDATE_MOVE_BY_PISTON != 0
        || old.is(blocks::MOVING_PISTON)
        || new.is(blocks::MOVING_PISTON)
    {
        return abi::CAUSE_PISTON;
    }
    let named = match blame {
        Cause::Blocks | Cause::Undo => return from_states(old, new),
        Cause::Player => abi::CAUSE_PLAYER,
        Cause::Drop => abi::CAUSE_DROP,
        Cause::Fluid => abi::CAUSE_FLUID,
        Cause::Fire => abi::CAUSE_FIRE,
        Cause::Explosion => abi::CAUSE_EXPLOSION,
        Cause::Entity => abi::CAUSE_MOB,
        // 随机刻里着起来的，岩浆点的、雷劈的。 / Fire that starts in random ticks, by lava or lightning.
        Cause::Growth if is_a(new, &[BlockAncestor::BaseFireBlock]) => abi::CAUSE_FIRE,
        Cause::Growth => abi::CAUSE_GROWTH,
        Cause::Plugin => return abi::CAUSE_PLUGIN,
        Cause::Command => return abi::CAUSE_COMMAND,
    };
    // 谁拉的拉杆、按的按钮算他的，跟着亮的灯算红石的。
    // A lever or button is the doing of whoever used it; the lamp it lights is redstone's.
    let used = [BlockAncestor::LeverBlock, BlockAncestor::ButtonBlock];
    if old.is_same_block(new) && is_redstone(old, new) && !is_a(old, &used) {
        abi::CAUSE_REDSTONE
    } else {
        named
    }
}

impl Log {
    /// 只记有人要的。 / Record only what someone wants.
    #[cold]
    #[inline(never)]
    pub(crate) fn note(&mut self, pos: BlockPos, old: u32, new: u32, flags: u32) {
        if self.cause == Cause::Undo {
            return self.undo(pos, new);
        }
        let cause = cause_of(self.cause, BlockState(old), BlockState(new), flags);
        if self.wanted >> cause & 1 == 0 {
            return;
        }
        if self.rows.len() >= CELLS {
            self.lost += 1;
            return;
        }
        let actor = self.actor.map_or(0, |actor| {
            *self.known.get_or_insert_with(|| {
                self.actors.push(actor);
                self.actors.len() as u32
            })
        });
        self.rows.push(Row {
            pos,
            before: old,
            after: new,
            actor,
            cause,
        });
    }

    /// 写回 `state`：从它变走的那一条起都不算。没有那一条就是没人要，早先记的照旧。
    /// `state` is written back, which voids the entries since it was left. Without such an entry
    /// nobody wanted it, and earlier ones stay.
    fn undo(&mut self, pos: BlockPos, state: u32) {
        let left = |row: &Row| row.pos == pos && row.before == state;
        if let Some(first) = self.rows.iter().rposition(left) {
            let since = self.rows.split_off(first);
            self.rows
                .extend(since.into_iter().filter(|row| row.pos != pos));
        }
    }

    pub(crate) fn blame(&mut self, blame: Blame) -> Blame {
        let outer = Blame {
            cause: self.cause,
            actor: self.actor.map_or(Who::Nobody, Who::Is),
        };
        // 方块自己那一套里掉下来的靠状态认，不然缓存重放时记得不一样。
        // Within the blocks' own workings a drop is told from the states, or a cache replay would
        // record something else.
        if (self.cause, blame.cause) != (Cause::Blocks, Cause::Drop) {
            self.cause = blame.cause;
        }
        let actor = match blame.actor {
            Who::Same => return outer,
            Who::Nobody => None,
            Who::Is(actor) => Some(actor),
        };
        if self.actor.map(|actor| actor.uid) != actor.map(|actor| actor.uid) {
            self.known = None;
        }
        self.actor = actor;
        outer
    }

    fn row(&self, row: &Row) -> abi::BlockChange {
        let actor = row.actor.checked_sub(1).map(|at| self.actors[at as usize]);
        let uuid = actor.map(|actor| uuid::Uuid::from_bytes(actor.uuid));
        let (high, low) = uuid.unwrap_or_default().as_u64_pair();
        abi::BlockChange {
            pos: super::position(row.pos),
            cause: row.cause,
            before: row.before.into(),
            after: row.after.into(),
            actor: actor.map_or(0, |actor| handle(PlayerId(actor.uid))),
            actor_uuid: abi::Uuid { high, low },
            actor_type: actor.map_or(-1, |actor| actor.kind),
            ..Default::default()
        }
    }

    #[cfg(test)]
    pub(crate) fn len(&self) -> usize {
        self.rows.len()
    }

    #[cfg(test)]
    pub(crate) fn wanted(&self) -> u32 {
        self.wanted
    }

    fn is_empty(&self) -> bool {
        self.rows.is_empty() && self.lost == 0
    }

    /// 拆岛：把 `moves` 那些格的带走。 / An island splits: take along the cells that `moves`.
    pub(crate) fn split_off(&mut self, moves: impl Fn(&BlockPos) -> bool) -> Box<Self> {
        let rows = std::mem::take(&mut self.rows).into_iter();
        let (moved, kept) = rows.partition(|row| moves(&row.pos));
        self.rows = kept;
        Box::new(Self {
            wanted: self.wanted,
            rows: moved,
            actors: self.actors.clone(),
            ..Self::default()
        })
    }

    /// 合岛：接在后面。命令做到一半拼起来时，这边可能刚有账，现在是谁在改随那边的。
    /// Islands join: append the other's. When a command joins them halfway this side may have only
    /// just got its record, so who is changing blocks now comes from the other.
    pub(crate) fn absorb(&mut self, other: Self) {
        if self.actor.is_none() && self.cause == Cause::default() {
            (self.cause, self.actor) = (other.cause, other.actor);
        }
        let base = self.actors.len() as u32;
        self.actors.extend(other.actors);
        self.rows.extend(other.rows.into_iter().map(|mut row| {
            if row.actor != 0 {
                row.actor += base;
            }
            row
        }));
        self.lost += other.lost;
    }
}

/// 现在有人要哪些。 / What is wanted right now.
fn wanted(hooks: &HookTable) -> u32 {
    (0..hooks.plugins().len()).fold(0, |all, plugin| all | hooks.watched_causes(plugin))
}

/// 岛上有人听就有这本账，没人听就没有。 / The island has a log while someone there listens.
pub(super) fn bind(r: &mut Region) {
    let hears = r.extended_hooks.contains(abi::BLOCK_CHANGES);
    let wanted = match &r.plugins {
        Some(local) if hears => wanted(&local.session.hooks),
        _ => 0,
    };
    let log = &mut r.block_changes.log;
    if wanted == 0 {
        *log = None;
    } else {
        log.get_or_insert_default().wanted = wanted;
    }
}

impl BlockChanges {
    /// 从现在起写的方块算在 `cause` 头上。返回原来的，用完经这里换回去。
    /// Blocks written from now on are put down to `cause`. Returns the previous one, to be put back
    /// the same way.
    #[inline]
    pub(crate) fn blame(&mut self, blame: Blame) -> Blame {
        match &mut self.log {
            Some(log) => log.blame(blame),
            None => Blame::default(),
        }
    }
}

impl Region {
    pub(crate) fn player_blame(&self, cause: Cause, id: PlayerId) -> Blame {
        let actor = self.players.get(&id).map_or(Who::Nobody, |player| {
            Who::Is(Subject {
                uid: id.0,
                uuid: *player.uuid.as_bytes(),
                kind: entity_type::PLAYER,
                position: player.position(),
            })
        });
        Blame { cause, actor }
    }

    /// `work` 里写的方块算在 `cause` 头上，`player` 干的；没有就是没有人。
    /// Blocks written within `work` are put down to `cause` and done by `player`, if any.
    #[inline]
    pub(crate) fn blamed<R>(
        &mut self,
        cause: Cause,
        player: Option<PlayerId>,
        work: impl FnOnce(&mut Self) -> R,
    ) -> R {
        if self.block_changes.log.is_none() {
            return work(self);
        }
        let blame = match player {
            Some(player) => self.player_blame(cause, player),
            None => Blame {
                cause,
                actor: Who::Nobody,
            },
        };
        let outer = self.block_changes.blame(blame);
        let result = work(self);
        self.block_changes.blame(outer);
        result
    }
}

/// 方块阶段之后：攒下的分批交出去。回调里再改的归下一刻。
/// After the block phase: hand over what was recorded, in batches. Changes made by the callbacks
/// belong to the next tick.
#[inline]
pub(crate) fn deliver(r: &mut Region) {
    if r.block_changes
        .log
        .as_ref()
        .is_some_and(|log| !log.is_empty())
    {
        hand_over(r);
    }
}

#[cold]
fn hand_over(r: &mut Region) {
    let dim = r.dim;
    let Some(local) = &r.plugins else { return };
    let now = wanted(&local.session.hooks);
    let Some(log) = &mut r.block_changes.log else {
        return;
    };
    let log = std::mem::replace(
        log,
        Box::new(Log {
            wanted: now,
            ..Log::default()
        }),
    );
    if log.lost != 0 {
        tracing::warn!(
            %dim,
            recorded = CELLS,
            lost = log.lost,
            "too many blocks changed in one tick; plugins listening to BlockChanges are not told about the rest"
        );
    }
    scoped(r, |session, ctx, lease| {
        let hooks = &session.hooks;
        let mut batch = Vec::with_capacity(log.rows.len().min(BATCH));
        let mut own = std::cell::RefCell::new(Vec::new());
        for rows in log.rows.chunks(BATCH) {
            batch.clear();
            batch.extend(rows.iter().map(|row| log.row(row)));
            let causes = rows.iter().fold(0, |all, row| all | 1 << row.cause);
            let mut event = abi::BlockChanges {
                header: header::<abi::BlockChanges>(),
                dimension: dim.index() as u64,
                changes: batch.as_ptr(),
                count: batch.len() as u32,
                reserved: 0,
            };
            own.get_mut().clear();
            let to = |plugin: usize, copy: &mut abi::BlockChanges| {
                let watched = hooks.watched_causes(plugin);
                if causes & watched == 0 {
                    return false;
                }
                // 里面有别人要、他没要的，给他单独挑一份。
                // Some entries are only wanted by others, so this plugin gets its own selection.
                if causes & !watched != 0 {
                    let mut own = own.borrow_mut();
                    own.clear();
                    own.extend(batch.iter().filter(|row| watched >> row.cause & 1 != 0));
                    copy.changes = own.as_ptr();
                    copy.count = own.len() as u32;
                }
                true
            };
            unsafe { hooks.dispatch_to(to, &mut event, ctx, lease) };
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn state(text: &str) -> BlockState {
        let blocks = mc_bamboo_command::argument::block::parse_block_state;
        let mut reader = mc_bamboo_command::StringReader::new(text);
        match blocks(&mut reader).unwrap() {
            mc_bamboo_command::Value::BlockState(input) => input.state,
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn causes_told_from_the_states() {
        let air = "air";
        for (before, after, cause) in [
            (
                "redstone_wire[power=0]",
                "redstone_wire[power=15]",
                abi::CAUSE_REDSTONE,
            ),
            (
                "redstone_lamp[lit=false]",
                "redstone_lamp[lit=true]",
                abi::CAUSE_REDSTONE,
            ),
            (
                "stone_button[powered=true]",
                "stone_button[powered=false]",
                abi::CAUSE_REDSTONE,
            ),
            ("tnt", air, abi::CAUSE_REDSTONE),
            (
                "piston[extended=false]",
                "piston[extended=true]",
                abi::CAUSE_REDSTONE,
            ),
            (air, "piston_head", abi::CAUSE_PISTON),
            ("stone", "moving_piston", abi::CAUSE_PISTON),
            ("moving_piston", "stone", abi::CAUSE_PISTON),
            ("torch", air, abi::CAUSE_DROP),
            ("rail[waterlogged=true]", "water", abi::CAUSE_DROP),
            ("torch", "water[level=3]", abi::CAUSE_FLUID),
            ("water[level=3]", air, abi::CAUSE_FLUID),
            ("lava", "obsidian", abi::CAUSE_FLUID),
            (air, "fire", abi::CAUSE_FIRE),
            ("fire[age=1]", air, abi::CAUSE_FIRE),
            ("furnace[lit=false]", "furnace[lit=true]", abi::CAUSE_GROWTH),
            ("dirt", "grass_block", abi::CAUSE_GROWTH),
        ] {
            let told = cause_of(Cause::Blocks, state(before), state(after), 0);
            assert_eq!(told, cause, "{before} -> {after}");
        }
        let by_player = |before, after| cause_of(Cause::Player, state(before), state(after), 0);
        let [off, on] = ["lever[powered=false]", "lever[powered=true]"];
        assert_eq!(by_player(off, on), abi::CAUSE_PLAYER);
        let [off, on] = ["redstone_lamp[lit=false]", "redstone_lamp[lit=true]"];
        assert_eq!(by_player(off, on), abi::CAUSE_REDSTONE);
        let [off, on] = ["candle[lit=false]", "candle[lit=true]"];
        assert_eq!(by_player(off, on), abi::CAUSE_PLAYER);
        assert_eq!(by_player("fire", "air"), abi::CAUSE_PLAYER);
    }

    #[test]
    fn a_refused_change_leaves_no_record_and_a_full_log_counts_the_rest() {
        let mut log = Log {
            wanted: 1 << abi::CAUSE_PLAYER,
            ..Log::default()
        };
        let by = |cause| Blame {
            cause,
            actor: Who::Nobody,
        };
        log.blame(by(Cause::Player));
        let at = BlockPos::new(1, 2, 3);
        log.note(at, blocks::DIRT, blocks::STONE, 0);
        log.note(at, blocks::STONE, blocks::GLASS, 0);
        let outer = log.blame(by(Cause::Undo));
        log.note(at, blocks::GLASS, blocks::STONE, 0);
        log.blame(outer);
        assert_eq!(log.rows.len(), 1);
        assert_eq!(log.rows[0].after, blocks::STONE);
        log.blame(by(Cause::Growth));
        log.note(at, blocks::STONE, blocks::DIRT, 0);
        assert_eq!(log.rows.len(), 1, "没人要生长的");
        // 没记的撤回来，玩家早先那一条还在。 / Undoing what was not recorded keeps the earlier entry.
        let outer = log.blame(by(Cause::Undo));
        log.note(at, blocks::DIRT, blocks::STONE, 0);
        log.blame(outer);
        assert_eq!(log.rows.len(), 1);
        log.blame(by(Cause::Player));
        for _ in 0..CELLS + 5 {
            log.note(at, blocks::STONE, blocks::DIRT, 0);
        }
        assert_eq!((log.rows.len(), log.lost), (CELLS, 6));
    }
}
