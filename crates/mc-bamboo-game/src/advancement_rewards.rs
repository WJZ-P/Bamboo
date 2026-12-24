//! 进度完成时的奖励，官方 `AdvancementRewards.grant`。
//!
//! 经验、战利品表和配方解锁按官方顺序处理。
//! Experience, loot and recipe unlocks follow the reward order.

use std::{
    cell::{Cell, RefCell},
    sync::Arc,
};

use crate::{
    command::{
        CommandWorld,
        command_world::Dims,
        source::{self, Entity},
    },
    datapack::{
        self, DataGeneration,
        exec::{self, Bound, Callback},
        library::{Entry, FunctionLibrary},
    },
    global::Global,
    global_port::GlobalPort,
    inbound::PlayerId,
    region::Region,
};

/// 发一个进度的全部奖励。只在进度从「未完成」变「完成」的那一刻调用。
pub(crate) fn grant(region: &mut Region, player: PlayerId, index: usize) {
    if let Some(reward) =
        grant_items(region, player, index).and_then(|name| Reward::capture(region, player, &name))
    {
        let local = reward.local();
        if exec::active()
            && (local
                || (exec::direct() && (!region.global.functions_on_islands || FULL_WORLD.get())))
        {
            reward.queue();
        } else if let Some(global) = AUTHORITY.take() {
            let mut loan = ActiveGlobal(Some(global));
            let global = loan.0.as_deref_mut().unwrap();
            if LIVE_MAPS.get() {
                global.adopt_region_maps(region);
            }
            reward.run(
                &mut GlobalPort::Direct(global),
                &mut CommandWorld::single(region),
            );
            if LIVE_MAPS.get() {
                global.publish_maps(region);
            }
        } else if local {
            reward.run(
                &mut GlobalPort::Queued(&mut Vec::new()),
                &mut CommandWorld::single(region),
            );
        } else {
            region
                .remote_advancements
                .push(Remote::Reward(Box::new(reward)));
        }
    }
    crate::advancements::announce(region, player, index);
}

fn grant_items(region: &mut Region, player: PlayerId, index: usize) -> Option<String> {
    let tree = region.global.data.advancements.tree();
    if region
        .extended_hooks
        .contains(mc_bamboo_plugin::abi::ADVANCEMENT_DONE)
        && let Some(p) = region.players.get(&player)
    {
        crate::plugin::advancement_done(
            &mut region.plugins,
            region.global.time.0,
            p,
            &tree.nodes[index].id,
        );
    }
    let rewards = tree.nodes[index].advancement.rewards.clone();
    // 官方 `AdvancementRewards.grant` 的顺序：经验 → 战利品表 → 配方 → 函数。
    if rewards.experience != 0 {
        // 官方 `AdvancementRewards.grant`：直接 `giveExperiencePoints`，不发包广播反馈。
        crate::experience::Change::AddPoints(rewards.experience).on_player(region, player);
    }
    // 官方 `AdvancementRewards.grant` 的战利品表奖励：按世界当前那一代的表
    // + `get_random_items_with_seed` 求值，产物走
    // `inventory::give_or_drop`。内置 26.3 定义里没有 loot 奖励，这条路径
    // 由命令 / 自定义数据包触发。
    if !rewards.loot.is_empty() {
        if crate::advancement_triggers::on_own_ground(region, player) {
            hand_out(region, player, &rewards.loot);
        } else if let Some(player) = region.players.get_mut(&player) {
            player.advancements.owed_loot.extend(rewards.loot);
        }
    }
    // `AdvancementRewards.grant` → `ServerPlayer.awardRecipesByKey`：进配方书。
    // `AdvancementRewards.grant` → `ServerPlayer.awardRecipesByKey`: into the recipe book.
    if !rewards.recipes.is_empty() {
        crate::recipe_book::award_by_key(region, player, &rewards.recipes);
    }
    rewards.function
}

/// 抽这些奖励战利品表，东西给玩家。 / Roll these reward loot tables for the player.
fn hand_out(region: &mut Region, player: PlayerId, tables: &[String]) {
    for name in tables {
        let Ok(table) = region.global.data.loot.table(name) else {
            continue;
        };
        let Some(origin) = region.players.get(&player).map(|player| player.position()) else {
            return;
        };
        let mut params = mc_bamboo_loot::LootParams::new(0.0)
            .with_origin(mc_bamboo_loot::Position::new(origin.x, origin.y, origin.z));
        params.this_entity =
            crate::command::predicate_view::advancement_player_view(region, player, true);
        let level = crate::command::predicate_view::CommandLevel::new(region);
        params.level = Some(&level);
        let stacks = table.get_random_items_with_seed(
            &params,
            0,
            Some(&region.loot_sequences),
            region.random.source(),
        );
        if let Ok(stacks) = stacks {
            for stack in &stacks {
                crate::inventory::give_or_drop(
                    region,
                    player,
                    crate::loot_stacks::loot_stack(stack),
                );
            }
        }
    }
}

/// 补发在别的岛上欠下的战利品（[`crate::advancements::PlayerAdvancements::owed_loot`]）：他脚下的
/// 地在这里才发，死着的等重生；`leaving` 时不等了。
///
/// Hand out the loot owed from another island
/// ([`crate::advancements::PlayerAdvancements::owed_loot`]) once the ground under the player is
/// here and they are alive; `leaving` waits for neither.
pub(crate) fn pay_loot(region: &mut Region, id: PlayerId, leaving: bool) {
    let waits = region
        .players
        .get(&id)
        .is_none_or(|player| player.advancements.owed_loot.is_empty() || player.dead && !leaving);
    if waits || !(leaving || crate::advancement_triggers::on_own_ground(region, id)) {
        return;
    }
    let Some(player) = region.players.get_mut(&id) else {
        return;
    };
    let owed = std::mem::take(&mut player.advancements.owed_loot);
    let data = region.global.data.clone();
    data.loot.scope(|| hand_out(region, id, &owed));
}

/// 命令奖励沿用外层执行队列；独立调用把队列跑完再返回。
/// Reuse the outer command queue for a reward, draining a standalone call before it returns.
///
/// 跨岛操作需要全部目标；全岛可借的边界前，同刻的其他操作可能读到旧值。
/// Cross-island effects need all targets. Other work in the tick can observe old values
/// until every island can be borrowed.
pub(crate) fn grant_in(
    port: &mut crate::global_port::GlobalPort<'_>,
    world: &mut crate::command::CommandWorld<'_>,
    player: PlayerId,
    index: usize,
) {
    if let Some(reward) =
        grant_items(world, player, index).and_then(|name| Reward::capture(world, player, &name))
    {
        if world.global.functions_on_islands && !FULL_WORLD.get() && !reward.local() {
            world
                .remote_advancements
                .push(Remote::Reward(Box::new(reward)));
        } else {
            reward.run(port, world);
        }
    }
    crate::advancements::announce(world, player, index);
}

/// 来自岛的进度交付，共用已有的拾取事件交回点。
/// Advancement deliveries share the island's existing pickup hand-back.
pub(crate) enum Remote {
    Pickup(uuid::Uuid, serde_json::Value),
    Reward(Box<Reward>),
}

/// 函数体与嵌套调用绑定触发时的数据代，来源位置、维度和朝向也在此刻固定。
/// Pin function definitions and the source's dimension, position and rotation at the award.
pub(crate) struct Reward {
    generation: Arc<DataGeneration>,
    owner: uuid::Uuid,
    sender: Bound,
    /// 规范的函数名，追踪时用。 / The canonical function id, for tracing.
    function: Box<str>,
    body: Arc<[Entry]>,
}

impl Reward {
    fn capture(world: &impl Dims, id: PlayerId, key: &str) -> Option<Self> {
        let generation = &world.here().global.data;
        let function = generation.functions.function(key)?;
        let body = function.instantiate(None).ok()?;
        let function = function.id.clone();
        let owner = world.holder(Entity::Player(id)).players.get(&id)?.uuid;
        let source = source::Source {
            dim: Some(world.player_dim(id)),
            ..source::original(world, id)
        };
        Some(Self {
            generation: Arc::clone(generation),
            owner,
            function,
            body,
            sender: Bound {
                id,
                source,
                silent: true,
                traced: false,
                permission: Some(datapack::DEFAULT_FUNCTION_PERMISSION),
                function: false,
            },
        })
    }

    fn local(&self) -> bool {
        use crate::datapack::library::Body;
        let mut bodies = vec![&*self.body];
        let mut seen = std::collections::HashSet::new();
        while let Some(body) = bodies.pop() {
            for entry in body {
                let mut words = entry.parsed.input.split_ascii_whitespace();
                match (words.next(), words.next(), words.next()) {
                    (Some("title"), Some("@s"), Some("times" | "clear" | "reset"))
                    | (Some("experience" | "xp"), Some("add" | "set" | "query"), Some("@s")) => {}
                    (Some("function"), Some(_), None) => {
                        let Some(name) = entry
                            .parsed
                            .get("name")
                            .and_then(mc_bamboo_command::Value::as_str)
                        else {
                            return false;
                        };
                        let Some(function) = self.generation.functions.function(name) else {
                            return false;
                        };
                        let Body::Plain(nested) = &function.body else {
                            return false;
                        };
                        if seen.insert(name) {
                            bodies.push(nested);
                        }
                    }
                    _ => return false,
                }
            }
        }
        true
    }

    fn queue(self) {
        exec::queue_call(
            &self.function,
            self.body,
            self.sender,
            Callback::EMPTY,
            false,
        );
    }

    fn run(self, port: &mut GlobalPort<'_>, world: &mut CommandWorld<'_>) {
        exec::in_context(port, world, |_, _| self.queue());
    }

    /// 最迟在首次实际借齐各岛时执行。慢岛整刻未回时没有固定刻数上限；主控不等待。
    /// Run once at the first full borrow. An absent island imposes no fixed tick deadline or wait.
    pub(crate) fn deliver(mut self, global: &mut Global, world: &mut CommandWorld<'_>) {
        let id = world
            .shares()
            .flat_map(|region| region.players.values())
            .find(|p| p.uuid == self.owner)
            .map(|p| p.id);
        self.sender.source.entity = id.map(Entity::Player);
        if let Some(id) = id {
            self.sender.id = id;
        }
        let dim = self.sender.source.dim.unwrap_or(world.current());
        let generation = Arc::clone(&self.generation);
        world.with_dim(dim, |world| {
            struct Restore(Option<Arc<DataGeneration>>);
            impl Drop for Restore {
                fn drop(&mut self) {
                    PINNED.set(self.0.take());
                }
            }
            let _restore = Restore(PINNED.replace(Some(Arc::clone(&generation))));
            generation.with_parser(|| {
                with_full_world(true, || self.run(&mut GlobalPort::Direct(global), world));
            });
        });
    }
}

thread_local! {
    static FULL_WORLD: Cell<bool> = const { Cell::new(false) };
    static PINNED: RefCell<Option<Arc<DataGeneration>>> = const { RefCell::new(None) };
    static AUTHORITY: std::cell::Cell<Option<Box<Global>>> = const { std::cell::Cell::new(None) };
    static LIVE_MAPS: Cell<bool> = const { Cell::new(false) };
    static SPARE: std::cell::Cell<Option<Box<Global>>> = const { std::cell::Cell::new(None) };
}

/// 只在独立运行延迟奖励的命令队列内替换函数库。
/// Resolve nested calls through the pinned library while running a deferred reward.
pub(crate) fn with_library<T>(region: &Region, read: impl FnOnce(&FunctionLibrary) -> T) -> T {
    PINNED.with_borrow(|pinned| read(&pinned.as_ref().unwrap_or(&region.global.data).functions))
}

/// 只在带函数奖励的世界借出权威状态，普通触发器可在发奖励的位置直接执行命令。
/// Lend authority to ordinary event handlers in worlds with function rewards.
pub(crate) fn with_authority<T>(
    global: &mut Global,
    region: &mut Region,
    work: impl FnOnce(&mut Region) -> T,
) -> T {
    if !region.global.data.advancements.has_reward_functions() {
        return work(region);
    }
    let mut slot = SPARE.take().unwrap_or_default();
    std::mem::swap(global, &mut slot);
    let outer = AUTHORITY.replace(Some(slot));
    let _loan = Loan { global, outer };
    work(region)
}

struct Loan<'a> {
    global: &'a mut Global,
    outer: Option<Box<Global>>,
}

impl Drop for Loan<'_> {
    fn drop(&mut self) {
        let mut slot = AUTHORITY
            .replace(self.outer.take())
            .expect("借出的权威状态");
        std::mem::swap(self.global, &mut slot);
        SPARE.set(Some(slot));
    }
}

struct ActiveGlobal(Option<Box<Global>>);

impl Drop for ActiveGlobal {
    fn drop(&mut self) {
        AUTHORITY.set(self.0.take());
    }
}

/// 地图界面在快照里改图。奖励进入和离开命令队列时同步地图，分配的地图 ID 连续。
/// A map interaction edits the region's maps. Synchronize across reward calls to preserve map IDs.
pub(crate) fn with_maps<T>(
    global: &mut Global,
    region: &mut Region,
    several: bool,
    work: impl FnOnce(&mut Region, Option<&mut crate::map::MapStore>) -> T,
) -> T {
    if several || !region.global.data.advancements.has_reward_functions() {
        return work(region, Some(global.maps_mut()));
    }
    global.publish_maps(region);
    let before = LIVE_MAPS.replace(true);
    let result = with_authority(global, region, |region| work(region, None));
    LIVE_MAPS.set(before);
    global.adopt_region_maps(region);
    result
}

/// 只有借齐所有维度的区块和玩家时，嵌套的跨岛奖励才能沿用当前队列。
/// Nested cross-island rewards can use this queue when it owns every dimension and player.
pub(crate) fn with_full_world<T>(full: bool, run: impl FnOnce() -> T) -> T {
    let previous = FULL_WORLD.replace(full);
    let value = run();
    FULL_WORLD.set(previous);
    value
}
