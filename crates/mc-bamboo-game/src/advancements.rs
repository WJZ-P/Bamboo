//! 每名玩家的进度运行时状态、监听表、可见性和发包，官方 `PlayerAdvancements`。
//!
//! 树是全服共享的只读数据（`mc-bamboo-advancements`）；这里的状态挂在 `Player` 上，
//! 随玩家在岛之间搬动。触发器判定在 [`crate::advancement_triggers`]，奖励与公告在
//! [`crate::advancement_rewards`]，命令在 [`crate::command::advancement`]。
//!
//! Per-player advancement state, listener registration, visibility and packets.
//! The shared tree is read-only; all mutable state moves with the player.

use std::{
    collections::{BTreeMap, BTreeSet},
    ops::Range,
    sync::Arc,
};

#[cfg(test)]
use chrono::TimeZone;

use mc_bamboo_advancements::{
    AdvancementTree, Criterion, Frame,
    progress_file::{AdvancementProgress, ProgressFile},
};
use mc_bamboo_protocol::packet::play::{
    ProgressEntry, SeenAdvancements, SelectAdvancementsTab, UpdateAdvancements,
};
use mc_bamboo_protocol::text::{Color, Component};

use crate::{chat, inbound::PlayerId, links::Links, player::Player, region::Region};

/// 命令和自然触发共用一次判据判定，拒绝时保留监听器。
/// Commands and triggers share the grant decision. A veto keeps listeners registered.
#[inline]
pub(crate) fn award_criterion(
    hooks: &mc_bamboo_plugin::ExtendedHooks,
    local: &mut Option<Box<crate::plugin::IslandPlugins>>,
    now: i64,
    player: &mut Player,
    tree: &AdvancementTree,
    index: usize,
    name: &str,
) -> bool {
    if hooks.contains(mc_bamboo_plugin::abi::ADVANCEMENT_CRITERION)
        && !player
            .advancements
            .progress
            .get(&index)
            .is_some_and(|p| p.is_criterion_done(name))
        && crate::plugin::refuses_criterion(local, now, player, &tree.nodes[index].id, name)
    {
        return false;
    }
    player.advancements.award(tree, index, name)
}

/// 触发器类型 → 还没完成的判据，和官方 `activeTriggers` 一样。每名新玩家要听全部四千多条
/// 判据，所以只记下标，名字和条件到进度树里取。
///
/// Trigger type → criteria not done yet, as vanilla `activeTriggers`. A new player
/// listens to all four thousand odd criteria, so only indices are kept; names and
/// conditions are read from the tree.
#[derive(Debug, Clone, Default)]
pub(crate) struct Listeners {
    /// 键是 `minecraft:trigger_type` 注册表里的完整名字。
    pub by_trigger: BTreeMap<String, Vec<Listener>>,
}

impl Listeners {
    /// 一条判据都没完成的玩家的监听表，官方对每个进度各跑一次 `registerListeners` 的结果。
    /// 每棵进度树只建一次，见 [`AdvancementSource::listeners`]。
    ///
    /// What a player with nothing done listens to: vanilla's `registerListeners` over every
    /// advancement. Built once per tree, see [`AdvancementSource::listeners`].
    ///
    /// [`AdvancementSource::listeners`]: crate::datapack::advancements::AdvancementSource::listeners
    pub(crate) fn of(tree: &AdvancementTree) -> Self {
        let mut by_trigger: BTreeMap<String, Vec<Listener>> = BTreeMap::new();
        // 对所有节点都要跑，不只显示的。
        // Every node counts, not only those with a display.
        for (index, node) in tree.nodes.iter().enumerate() {
            for (position, (_, criterion)) in node.advancement.criteria.iter().enumerate() {
                let listener = Listener::new(index, position);
                match by_trigger.get_mut(&criterion.trigger) {
                    Some(listeners) => listeners.push(listener),
                    None => {
                        by_trigger.insert(criterion.trigger.clone(), vec![listener]);
                    }
                }
            }
        }
        for listeners in by_trigger.values_mut() {
            listeners.shrink_to_fit();
        }
        Self { by_trigger }
    }

    /// 去掉 `progress` 里已经完成的，其余的先后不变。
    ///
    /// Without what `progress` has already done; the rest keeps its order.
    fn without_done(
        &self,
        tree: &AdvancementTree,
        progress: &BTreeMap<usize, AdvancementProgress>,
    ) -> Self {
        if progress.is_empty() {
            return self.clone();
        }
        // 有条目的进度：整个完成了没有。没有条目的（多数）只查这张表。
        // Advancements with an entry: whether the whole of it is done. Those without one,
        // which are most, cost only this lookup.
        let mut started: Vec<Option<bool>> = vec![None; tree.nodes.len()];
        for (&index, progress) in progress {
            started[index] = Some(progress.is_done());
        }
        let open = |listener: Listener| match started[listener.advancement()] {
            None => true,
            Some(true) => false,
            Some(false) => {
                !progress[&listener.advancement()].is_criterion_done(&listener.criterion(tree).0)
            }
        };
        let by_trigger = self
            .by_trigger
            .iter()
            .filter_map(|(trigger, listeners)| {
                let mut left: Vec<Listener> =
                    listeners.iter().copied().filter(|&l| open(l)).collect();
                left.shrink_to_fit();
                (!left.is_empty()).then(|| (trigger.clone(), left))
            })
            .collect();
        Self { by_trigger }
    }
}

/// 一条还没完成的判据：进度下标和它在这个进度的 `criteria` 里的下标。
///
/// One criterion not done yet: the advancement's index and the criterion's index in
/// that advancement's `criteria`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Listener {
    advancement: u32,
    criterion: u32,
}

impl Listener {
    pub(crate) fn new(advancement: usize, criterion: usize) -> Self {
        Self {
            advancement: advancement as u32,
            criterion: criterion as u32,
        }
    }

    /// 进度下标。 / The advancement's index.
    pub(crate) fn advancement(self) -> usize {
        self.advancement as usize
    }

    /// 判据的名字和定义。
    ///
    /// The criterion's name and definition.
    pub(crate) fn criterion(self, tree: &AdvancementTree) -> &(String, Criterion) {
        &tree.nodes[self.advancement()].advancement.criteria[self.criterion as usize]
    }
}

/// 一名玩家的进度状态。官方 `PlayerAdvancements` 的可变部分。
#[derive(Debug, Clone)]
pub(crate) struct PlayerAdvancements {
    /// 进度下标 → 进度状态。官方是 LinkedHashMap，这里按 id 排序保证三种岛模式一致。
    ///
    /// 官方进服时给每个进度都建一份空的；这里没有条目就是一条判据都没完成（同一回事），
    /// 不然每名玩家光空进度就有一 MB 多。
    ///
    /// Vanilla creates an empty entry per advancement at join; here a missing entry
    /// means that no criterion is done, which is the same thing. The empty entries
    /// alone would take over a MB per player.
    ///
    /// 存盘的快照和它共用一份（[`file_later`]），编完之前有改动才复制。
    /// Shared with the snapshot of a save ([`file_later`]) and copied only when it changes
    /// before that is encoded.
    pub progress: Arc<BTreeMap<usize, AdvancementProgress>>,
    source: crate::datapack::advancements::AdvancementSource,
    /// 当前客户端能看见的进度下标。
    pub visible: BTreeSet<usize>,
    /// 进度发生变化、下次 flush 要发给客户端的进度。
    pub progress_changed: BTreeSet<usize>,
    /// 要整棵重新算可见性的根。
    pub roots_to_update: BTreeSet<usize>,
    /// 上次 flush 以来做完的进度，只影响它附近几个节点能不能看见（[`Self::show_around`]）。
    ///
    /// Advancements done since the last flush; each affects only the visibility of a few nodes
    /// around it ([`Self::show_around`]).
    completed: Vec<usize>,
    pub listeners: Listeners,
    /// 官方 `isFirstPacket`：进服时第一包带 `reset=true`。
    pub first_packet: bool,
    /// 官方 `lastSelectedTab`。
    pub selected_tab: Option<usize>,
    /// 首个玩家 tick 的无条件进度是否已经处理过。
    pub automatic_done: bool,
    /// 命令在别的岛上给他触发的、只差 `player` 谓词没判的判据：回到自己脚下的地再判
    /// （[`crate::advancement_triggers::judge_at_home`]）。
    ///
    /// Criteria a command triggered from another island with only the `player` predicate left to
    /// judge, which waits for the ground the player is on
    /// ([`crate::advancement_triggers::judge_at_home`]).
    pub(crate) unjudged: Vec<Listener>,
    /// 在别的岛上做完的进度奖励的战利品表：表里的条件看他脚下的地，也等回去再抽
    /// （[`crate::advancement_rewards::pay_loot`]）。
    ///
    /// Loot tables of advancements completed on another island: their conditions look at the
    /// ground the player is on too, so they are rolled back there
    /// ([`crate::advancement_rewards::pay_loot`]).
    pub(crate) owed_loot: Vec<String>,
}

/// 判据完成时刻。官方用 `Instant.now()`（墙上时钟）；Bamboo 用同一个钟表，
/// 但在 `cfg(test)` 下固定成一个常量，让「同种子字节一致」和三种岛模式的对拍可复现。
fn now() -> chrono::DateTime<chrono::Local> {
    #[cfg(test)]
    {
        chrono::Local
            .timestamp_opt(1_700_000_000, 0)
            .single()
            .unwrap_or_else(chrono::Local::now)
    }
    #[cfg(not(test))]
    {
        chrono::Local::now()
    }
}

impl Default for PlayerAdvancements {
    fn default() -> Self {
        Self {
            progress: Default::default(),
            source: Default::default(),
            visible: BTreeSet::new(),
            progress_changed: BTreeSet::new(),
            roots_to_update: BTreeSet::new(),
            completed: Vec::new(),
            listeners: Listeners::default(),
            first_packet: true,
            selected_tab: None,
            automatic_done: false,
            unjudged: Vec::new(),
            owed_loot: Vec::new(),
        }
    }
}

impl PlayerAdvancements {
    /// 按 id 把进度搬到另一棵进度树上，新树里没有的丢掉。
    ///
    /// Carry the progress over to another advancement tree by id, dropping what it lacks.
    fn move_to(&mut self, source: &crate::datapack::advancements::AdvancementSource) {
        let file = progress_file(self.source.tree(), &self.progress);
        let owed_loot = std::mem::take(&mut self.owed_loot);
        *self = Self::from_progress(source, file);
        self.owed_loot = owed_loot;
    }

    /// 从解析好的进度档案构造。未知进度、未知判据照官方忽略 / 按定义补齐。
    ///
    /// Build from a parsed progress file. Unknown advancements and criteria are ignored and
    /// missing ones filled in from the definitions, as in vanilla.
    fn from_progress(
        source: &crate::datapack::advancements::AdvancementSource,
        file: ProgressFile,
    ) -> Self {
        let tree = source.tree();
        let mut state = Self {
            source: source.clone(),
            ..Self::default()
        };
        let mut progresses = BTreeMap::new();
        for (id, mut progress) in file.progress {
            let Some(index) = tree.index(id.as_str()) else {
                // 官方打一条 warn 后跳过，这里同样略过。
                continue;
            };
            progress.update(&tree.nodes[index].advancement.requirements);
            progresses.insert(index, progress);
            state.progress_changed.insert(index);
            state.roots_to_update.insert(tree.root_of(index));
        }
        state.progress = Arc::new(progresses);
        state.listeners = source.listeners().without_done(tree, &state.progress);
        // 首次包的可见性由 flush 里的 evaluateVisibility 从每个根算起。
        for &root in &tree.roots {
            state.roots_to_update.insert(root);
        }
        state
    }

    /// 取（或新建）一个进度的状态，照官方 `getOrStartProgress`。
    fn get_or_start(&mut self, tree: &AdvancementTree, index: usize) -> &mut AdvancementProgress {
        Arc::make_mut(&mut self.progress)
            .entry(index)
            .or_insert_with(|| AdvancementProgress::start(&tree.nodes[index].advancement))
    }

    /// 这条判据还在不在听：它和它的进度都没完成，和 [`Self::listeners`] 里有没有它是一回事。
    ///
    /// Whether this criterion is still listened to: neither it nor its advancement is done, the
    /// same as being in [`Self::listeners`].
    pub(crate) fn listens_to(&self, tree: &AdvancementTree, listener: Listener) -> bool {
        self.progress
            .get(&listener.advancement())
            .is_none_or(|progress| {
                !progress.is_done() && !progress.is_criterion_done(&listener.criterion(tree).0)
            })
    }

    /// 官方 `award`。返回是否发生变化；完成时由调用方发奖励和公告。
    pub(crate) fn award(&mut self, tree: &AdvancementTree, index: usize, criterion: &str) -> bool {
        let was_done = self.get_or_start(tree, index).is_done();
        let now = now();
        let changed = self.get_or_start(tree, index).grant(criterion, now);
        if changed {
            let done = self.progress[&index].is_done();
            self.unregister_listeners(tree, index);
            self.progress_changed.insert(index);
            if !was_done && done {
                self.completed.push(index);
            }
        }
        changed
    }

    /// 官方 `revoke`。返回是否发生变化。
    pub(crate) fn revoke(&mut self, tree: &AdvancementTree, index: usize, criterion: &str) -> bool {
        // 等着补判的算已经做完了，这时一起撤掉。
        // One still waiting to be judged counts as done, and is revoked with the rest.
        self.unjudged.retain(|listener| {
            listener.advancement() != index || listener.criterion(tree).0 != criterion
        });
        // 没有条目就没有完成的判据可撤。
        // Without an entry there is no done criterion to revoke.
        if !self.progress.contains_key(&index) {
            return false;
        }
        let progress = Arc::make_mut(&mut self.progress)
            .get_mut(&index)
            .expect("刚看过有");
        let was_done = progress.is_done();
        let changed = progress.revoke(criterion);
        if changed {
            let done = self.progress[&index].is_done();
            self.register_listeners(tree, index);
            self.progress_changed.insert(index);
            if was_done && !done {
                self.roots_to_update.insert(tree.root_of(index));
            }
        }
        changed
    }

    /// 官方 `registerListeners`：已完成的进度不再监听，只留没完成的判据。
    fn register_listeners(&mut self, tree: &AdvancementTree, index: usize) {
        let progress = self.progress.get(&index);
        if progress.is_some_and(AdvancementProgress::is_done) {
            return;
        }
        let by_trigger = &mut self.listeners.by_trigger;
        for (position, (name, criterion)) in
            tree.nodes[index].advancement.criteria.iter().enumerate()
        {
            if progress.is_some_and(|progress| progress.is_criterion_done(name)) {
                continue;
            }
            let listener = Listener::new(index, position);
            match by_trigger.get_mut(&criterion.trigger) {
                Some(listeners) => listeners.push(listener),
                None => {
                    by_trigger.insert(criterion.trigger.clone(), vec![listener]);
                }
            }
        }
    }

    /// 官方 `unregisterListeners`：删掉这个进度下已完成判据（或整个进度已完成）的监听。
    fn unregister_listeners(&mut self, tree: &AdvancementTree, index: usize) {
        let Some(progress) = self.progress.get(&index) else {
            return;
        };
        let done = progress.is_done();
        for (position, (name, criterion)) in
            tree.nodes[index].advancement.criteria.iter().enumerate()
        {
            if !done && !progress.is_criterion_done(name) {
                continue;
            }
            if let Some(list) = self.listeners.by_trigger.get_mut(&criterion.trigger) {
                let finished = Listener::new(index, position);
                list.retain(|&listener| listener != finished);
            }
        }
        self.listeners.by_trigger.retain(|_, list| !list.is_empty());
    }

    /// 照这棵树和现在的进度重建整张监听表（测试直接改了进度或者没走进服时用）。
    ///
    /// Rebuild the listeners from this tree and the current progress, for tests that change
    /// progress directly or skip the join.
    #[cfg(any(test, feature = "oracle-samples"))]
    pub(crate) fn rebuild_listeners(&mut self, tree: &AdvancementTree) {
        self.listeners = Listeners::of(tree).without_done(tree, &self.progress);
    }

    /// 官方 `checkForAutomaticTriggers`：没有判据的进度自动完成并给奖励。
    pub(crate) fn check_automatic(&mut self, tree: &AdvancementTree) -> Vec<usize> {
        let mut completed = Vec::new();
        if self.automatic_done {
            return completed;
        }
        self.automatic_done = true;
        for index in 0..tree.nodes.len() {
            if tree.nodes[index].advancement.criteria.is_empty() {
                self.get_or_start(tree, index);
                self.progress_changed.insert(index);
                self.roots_to_update.insert(tree.root_of(index));
                completed.push(index);
            }
        }
        completed
    }

    /// 官方 `AdvancementVisibilityEvaluator.evaluateVisibility`。
    /// 从根开始的栈里最多向上看两级：完成 → SHOW，无显示 → HIDE，hidden → HIDE，
    /// 否则 NO_CHANGE；本节点或子树有完成的就可见。
    fn evaluate_visibility(
        &mut self,
        tree: &AdvancementTree,
        index: usize,
        stack: &mut Vec<VisibilityRule>,
        added: &mut BTreeSet<usize>,
        removed: &mut BTreeSet<usize>,
    ) {
        enum Step {
            Visit(usize),
            Finish(usize),
        }
        let mut steps = vec![Step::Visit(index)];
        let mut subtree = Vec::new();
        while let Some(step) = steps.pop() {
            match step {
                Step::Visit(node) => {
                    let done = self.is_done(node);
                    let rule = self.visibility_rule(tree, node);
                    stack.push(rule);
                    subtree.push(done);
                    steps.push(Step::Finish(node));
                    steps.extend(
                        tree.nodes[node]
                            .children
                            .iter()
                            .rev()
                            .map(|&child| Step::Visit(child)),
                    );
                }
                Step::Finish(node) => {
                    let done = subtree.pop().expect("对应一次 Visit");
                    let visible = done || unfinished_visible(stack);
                    stack.pop();
                    if visible {
                        if self.visible.insert(node) {
                            added.insert(node);
                            self.progress_changed.insert(node);
                        }
                    } else if self.visible.remove(&node) {
                        removed.insert(node);
                    }
                    if let Some(parent) = subtree.last_mut() {
                        *parent |= done;
                    }
                }
            }
        }
    }

    /// 这个节点自己给可见性定的规则。 / The rule this node itself sets for visibility.
    fn visibility_rule(&self, tree: &AdvancementTree, node: usize) -> VisibilityRule {
        match tree.nodes[node].advancement.display.as_ref() {
            None => VisibilityRule::Hide,
            Some(_) if self.is_done(node) => VisibilityRule::Show,
            Some(display) if display.hidden => VisibilityRule::Hide,
            Some(_) => VisibilityRule::NoChange,
        }
    }

    fn is_done(&self, node: usize) -> bool {
        self.progress
            .get(&node)
            .is_some_and(AdvancementProgress::is_done)
    }

    /// 刚做完一个进度以后重算可见性，结果和 [`Self::evaluate_visibility`] 从根走一遍一样：
    /// 做完只会让东西出现，能受影响的只有它自己、它的祖先，和它下面两层（没做完的节点往上
    /// 最多看两级）。全部配方的进度挂在同一个根下，有一千四百多个，解锁一个就走一遍太慢。
    ///
    /// Re-evaluate visibility right after `node` was done, with the result of walking from the
    /// root in [`Self::evaluate_visibility`]: being done only reveals, and only the node, its
    /// ancestors and the two levels below it can be affected (an unfinished node looks at most
    /// two levels up). All recipe advancements hang under one root, over fourteen hundred of them,
    /// too many to walk per recipe unlocked.
    fn show_around(&mut self, tree: &AdvancementTree, node: usize, added: &mut BTreeSet<usize>) {
        let mut shown = vec![node];
        while let Some(parent) = tree.nodes[shown[shown.len() - 1]].parent {
            shown.push(parent);
        }
        if self.visibility_rule(tree, node) == VisibilityRule::Show {
            let open =
                |&&child: &&usize| self.visibility_rule(tree, child) == VisibilityRule::NoChange;
            for &child in tree.nodes[node].children.iter().filter(open) {
                shown.push(child);
                shown.extend(tree.nodes[child].children.iter().filter(open));
            }
        }
        for node in shown {
            if self.visible.insert(node) {
                added.insert(node);
                self.progress_changed.insert(node);
            }
        }
    }

    /// 自上次以来新出现的和不再可见的进度。
    ///
    /// The advancements that appeared and disappeared since the last call.
    fn update_visibility(&mut self, tree: &AdvancementTree) -> (BTreeSet<usize>, BTreeSet<usize>) {
        let mut added = BTreeSet::new();
        let mut removed = BTreeSet::new();
        let roots: BTreeSet<usize> = std::mem::take(&mut self.roots_to_update)
            .into_iter()
            .filter(|&root| tree.nodes[root].mounted)
            .map(|root| tree.root_of(root))
            .collect();
        for node in std::mem::take(&mut self.completed) {
            let root = tree.root_of(node);
            // 做完以后又撤掉的，撤的时候已经要求整棵重算。
            // One revoked again after being done has asked for the whole tree.
            if tree.nodes[root].mounted && !roots.contains(&root) {
                self.show_around(tree, node, &mut added);
            }
        }
        for root in roots {
            let mut stack = vec![
                VisibilityRule::NoChange,
                VisibilityRule::NoChange,
                VisibilityRule::NoChange,
            ];
            self.evaluate_visibility(tree, root, &mut stack, &mut added, &mut removed);
        }
        (added, removed)
    }

    /// 官方 `flushDirty`：把这一刻的变化编成一个 `UpdateAdvancements` 包。
    /// 返回要发给这名玩家的包内容；没有变化时不发包。
    pub(crate) fn flush(&mut self, tree: &AdvancementTree, links: &mut Links, id: PlayerId) {
        if !self.first_packet
            && self.roots_to_update.is_empty()
            && self.completed.is_empty()
            && self.progress_changed.is_empty()
        {
            self.first_packet = false;
            return;
        }
        let (added, removed) = self.update_visibility(tree);
        let changed = std::mem::take(&mut self.progress_changed);
        // 全部定义和进度各写进一块缓冲再切开，不逐条分配：老玩家的首包有上千条。
        // Definitions and progress each go into one buffer that is then cut up, instead of one
        // allocation per entry: a returning player's first packet has over a thousand.
        let mut definitions = Vec::new();
        let positioned: Vec<(usize, Range<usize>)> = added
            .iter()
            .map(|&index| {
                let start = definitions.len();
                tree.nodes[index]
                    .advancement
                    .write_network(&mut definitions);
                (index, start..definitions.len())
            })
            .collect();
        let positioned: Vec<_> = positioned
            .into_iter()
            .map(
                |(index, bytes)| mc_bamboo_protocol::packet::play::PositionedAdvancement {
                    id: &tree.nodes[index].id,
                    definition: &definitions[bytes],
                    x: tree.nodes[index].x,
                    y: tree.nodes[index].y,
                },
            )
            .collect();
        let removed_ids: Vec<&str> = removed
            .iter()
            .map(|&index| tree.nodes[index].id.as_ref())
            .collect();
        let mut progress_bytes = Vec::new();
        let progress_entries: Vec<(usize, Range<usize>)> = changed
            .iter()
            .filter(|&&index| self.visible.contains(&index))
            .map(|&index| {
                let start = progress_bytes.len();
                match self.progress.get(&index) {
                    Some(progress) => progress.write_network(&mut progress_bytes),
                    None => AdvancementProgress::start(&tree.nodes[index].advancement)
                        .write_network(&mut progress_bytes),
                }
                (index, start..progress_bytes.len())
            })
            .collect();
        let progress_entries: Vec<_> = progress_entries
            .into_iter()
            .map(|(index, bytes)| ProgressEntry {
                id: &tree.nodes[index].id,
                progress: &progress_bytes[bytes],
            })
            .collect();
        if positioned.is_empty() && removed_ids.is_empty() && progress_entries.is_empty() {
            self.first_packet = false;
            return;
        }
        links.send(
            id,
            &UpdateAdvancements {
                reset: self.first_packet,
                added: &positioned,
                removed: &removed_ids,
                progress: &progress_entries,
                show_advancements: true,
            },
        );
        self.first_packet = false;
    }

    /// 官方 `setSelectedTab`：只接受有显示的根；变化时发一包。
    pub(crate) fn select_tab(
        &mut self,
        tree: &AdvancementTree,
        links: &mut Links,
        id: PlayerId,
        tab: Option<usize>,
    ) {
        let accepted = tab.filter(|&index| tree.nodes[index].advancement.is_root());
        if accepted == self.selected_tab {
            return;
        }
        self.selected_tab = accepted;
        links.send(
            id,
            &SelectAdvancementsTab {
                tab: accepted.map(|index| tree.nodes[index].id.as_ref()),
            },
        );
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum VisibilityRule {
    Hide,
    Show,
    NoChange,
}

/// 官方 `evaluateVisiblityForUnfinishedNode`：从栈顶（当前节点）往上最多看两级。
fn unfinished_visible(stack: &[VisibilityRule]) -> bool {
    for &rule in stack.iter().rev().take(3) {
        match rule {
            VisibilityRule::Show => return true,
            VisibilityRule::Hide => return false,
            VisibilityRule::NoChange => {}
        }
    }
    false
}

/// 客户端打开 / 关闭进度界面。
pub(crate) fn on_seen_advancements(region: &mut Region, id: PlayerId, seen: &SeenAdvancements) {
    catch_up(region, id);
    let source = region.global.data.advancements.clone();
    let tree = source.tree();
    let tab = match seen {
        SeenAdvancements::OpenedTab(id) => tree.index(id.as_str()),
        SeenAdvancements::ClosedScreen => None,
    };
    if let Some(player) = region.players.get_mut(&id) {
        let mut state = std::mem::take(&mut player.advancements);
        state.select_tab(tree, &mut region.links, id, tab);
        player.advancements = state;
    }
}

/// 玩家 tick 里跑一次：无条件进度、触发器 flush。官方 `ServerPlayer.doTick`
/// 每刻调 TICK 触发器，LOCATION 在玩家自己的 `tickCount` 逢 20 时一次，所以先后进来的玩家
/// 落在不同的刻上，不会所有人挤在同一刻判定。
///
/// Runs once in the player tick: unconditional advancements and the trigger flush. Vanilla
/// `ServerPlayer.doTick` fires TICK every tick and LOCATION when the player's own `tickCount`
/// is a multiple of 20, so players who joined at different times fall on different ticks
/// instead of all being judged in the same one.
pub(crate) fn tick(region: &mut Region) {
    let source = region.global.data.advancements.clone();
    let tree = source.tree();
    let ids: Vec<PlayerId> = region.players.keys().copied().collect();
    for id in ids {
        catch_up(region, id);
        // 无条件进度与触发器各自只短时间借用玩家表。
        let automatic = region
            .players
            .get_mut(&id)
            .map(|player| player.advancements.check_automatic(tree))
            .unwrap_or_default();
        for index in automatic {
            crate::advancement_rewards::grant(region, id, index);
        }
        // 官方 `ServerPlayer.tick` 开头的 `containerMenu.broadcastChanges()`。
        // `containerMenu.broadcastChanges()` at the start of vanilla `ServerPlayer.tick`.
        crate::inventory_triggers::broadcast(region, id);
        // 官方 `ServerPlayer.tick`：TICK、LEVITATION、`trackStartFallingPosition`、
        // `trackEnteredOrExitedLavaOnVehicle`，按这个顺序。
        // Vanilla `ServerPlayer.tick`: TICK, LEVITATION, `trackStartFallingPosition`,
        // `trackEnteredOrExitedLavaOnVehicle`, in this order.
        crate::advancement_triggers::trigger_tick(region, id);
        crate::advancement_triggers::trigger_levitation(region, id);
        crate::advancement_triggers::track_start_falling(region, id);
        crate::advancement_triggers::track_lava_vehicle(region, id);
        crate::advancement_triggers::judge_at_home(region, id);
        // 方块侧 / 实体侧这一刻攒下的事件，统一在玩家 tick 末尾 dispatch。
        crate::advancement_triggers::drain(region);
        if region
            .players
            .get(&id)
            .is_some_and(|player| player.entity_ticks % 20 == 0)
        {
            crate::advancement_triggers::trigger_location(region, id);
        }
        let Some(player) = region.players.get_mut(&id) else {
            continue;
        };
        let mut state = std::mem::take(&mut player.advancements);
        state.flush(tree, &mut region.links, id);
        player.advancements = state;
    }
}

/// 开服时在后台线程上解析内嵌的进度树（官方在开服加载数据包时就建好
/// `ServerAdvancementManager`）。不预先解析的话，第一个进服的玩家要在世界线程上等它
/// （[`join_state`]），调试构建里是好几秒。没解析完时进服照旧等同一个 `OnceLock`。
///
/// Parse the embedded advancement tree on a background thread at server start
/// (vanilla builds `ServerAdvancementManager` while loading data packs at
/// start). Otherwise the first player to join waits for it on the world thread
/// ([`join_state`]), several seconds in a debug build. A join before it is done
/// waits on the same `OnceLock` as before.
pub fn warm_up_in_background() {
    let spawned = std::thread::Builder::new()
        .name("bamboo-advancements-warm-up".to_owned())
        .spawn(|| {
            // 内嵌的进度树是进程里各个世界共用的，照内置标签解析。
            // The embedded tree is shared by every world of the process and parsed against
            // the built-in tags.
            let _bound = mc_bamboo_data::world_data::bind_built_in();
            let source = crate::datapack::advancements::AdvancementSource::default();
            source.listeners();
            source.conditions();
        });
    if let Err(error) = spawned {
        tracing::warn!(%error, "could not start the advancement warm-up thread");
    }
}

/// 进服时的进度状态。`file` 是连接层读档时解析好的，带在 JoinRequest 里；没有存档是空的。
///
/// The advancement state on join. The connection layer parsed `file` when reading the save and
/// sent it in the JoinRequest; without a save it is empty.
pub(crate) fn join_state(
    source: crate::datapack::advancements::AdvancementSource,
    file: ProgressFile,
) -> PlayerAdvancements {
    PlayerAdvancements::from_progress(&source, file)
}

/// 数据包重载后把岛上每名玩家的进度搬到新的进度树上，下一包重发整份。
///
/// After a data pack reload, move every player on the island onto the new advancement tree; the
/// next packet resends everything.
pub(crate) fn reload(region: &mut Region) {
    let source = &region.global.data.advancements;
    for player in region.players.values_mut() {
        player.advancements.move_to(source);
    }
}

/// 玩家的进度还记在旧的进度树上时搬到世界当前这一棵。进度和监听都按下标记，两棵树混用会认错
/// 进度甚至越界。重载时在看片尾字幕的玩家不在任何岛上，回来以后要靠这里。
///
/// Move a player whose progress still refers to an older advancement tree onto the world's
/// current one. Progress and listeners are kept by index, so mixing trees would pick the wrong
/// advancement or run out of bounds. A player watching the credits during a reload is on no
/// island and depends on this when coming back.
pub(crate) fn catch_up(region: &mut Region, id: PlayerId) {
    let source = &region.global.data.advancements;
    if let Some(player) = region.players.get_mut(&id)
        && !player.advancements.source.same_load(source)
    {
        player.advancements.move_to(source);
    }
}

/// 存盘和离开时的进度档案。这里只拍快照，返回的那段在别的线程上编码。
///
/// The progress file of a save or a leave. Only the snapshot is taken here; what is returned
/// encodes it on another thread.
pub(crate) fn file_later(player: &Player) -> impl FnOnce() -> String + Send + 'static {
    let progress = Arc::clone(&player.advancements.progress);
    let source = player.advancements.source.clone();
    move || progress_file(source.tree(), &progress).encode()
}

/// 官方格式的进度档案，只含有过进度的条目。
/// The progress file in vanilla's format, holding only advancements with progress.
fn progress_file(
    tree: &AdvancementTree,
    progresses: &BTreeMap<usize, AdvancementProgress>,
) -> ProgressFile {
    let mut file = ProgressFile::new();
    for (&index, progress) in progresses {
        if progress.has_progress() {
            file.progress
                .insert(tree.nodes[index].id.to_string(), progress.clone());
        }
    }
    file
}

/// 官方 `Advancement.name(holder)`：聊天和命令反馈里指这个进度用的组件。有显示信息的是
/// 方括号包着的标题，颜色照边框类型（挑战是深紫，其余是绿），悬停显示「标题、换行、描述」；
/// 没有显示信息的是标识符的纯文本。
///
/// Official `Advancement.name(holder)`: the component that refers to this advancement in
/// chat and command feedback. With display info it is the title in square brackets,
/// coloured by frame type (dark purple for challenges, green otherwise), whose hover shows
/// "title, line break, description"; without display info it is the identifier as plain
/// text.
pub(crate) fn name_component(tree: &AdvancementTree, index: usize) -> Component {
    let node = &tree.nodes[index];
    let Some(display) = &node.advancement.display else {
        return Component::text(node.id.to_string());
    };
    let color = match display.frame {
        Frame::Challenge => Color::DarkPurple,
        Frame::Task | Frame::Goal => Color::Green,
    };
    // 官方 `ComponentUtils.mergeStyles`：标题自己已经有颜色时不盖掉它。
    // Official `ComponentUtils.mergeStyles`: a colour the title already has is kept.
    let has_color = matches!(
        display.title.tag(),
        mc_bamboo_nbt::Tag::Compound(entries) if entries.iter().any(|(key, _)| key == "color")
    );
    let mut hover = display.title.clone();
    if !has_color {
        hover = hover.color(color);
    }
    let hover = hover
        .extra(Component::text("\n"))
        .extra(display.description.clone());
    let decorated = display.title.clone().hover_show_text(hover);
    Component::translate("chat.square_brackets", [decorated.into()]).color(color)
}

/// 公告：官方 `AdvancementType.createAnnouncement` + `PlayerList.broadcastSystemMessage`。
/// 规则 `minecraft:show_advancement_messages` 关掉时不发。
pub(crate) fn announce(region: &mut Region, player_id: PlayerId, index: usize) {
    let source = region.global.data.advancements.clone();
    let tree = source.tree();
    let Some(display) = &tree.nodes[index].advancement.display else {
        return;
    };
    if !display.announce_to_chat
        || !region
            .global
            .rules
            .bool(mc_bamboo_data::gamerules::SHOW_ADVANCEMENT_MESSAGES)
    {
        return;
    }
    let Some(player) = region.players.get(&player_id) else {
        return;
    };
    let name = crate::player_death::player_display_name(
        &region.global.scoreboard,
        &player.name,
        *player.uuid.as_bytes(),
    );
    // 官方公告的第二个参数是 `Advancement.name(holder)`：带方括号、颜色和悬停的标题。
    // The second argument of the official announcement is `Advancement.name(holder)`:
    // the title with its square brackets, colour and hover.
    let content = Component::translate(
        display.frame.announcement_key(),
        [name.into(), name_component(tree, index).into()],
    );
    if crate::plugin::screens_notices(region.plugins.as_deref(), &region.players[&player_id]) {
        let notice = crate::plugin::Notice {
            kind: mc_bamboo_plugin::abi::ANNOUNCE_ADVANCEMENT,
            player: player_id,
            uuid: region.players[&player_id].uuid,
            name: region.players[&player_id].name.clone(),
            killer: 0,
            text: content,
        };
        crate::plugin::submit(region.plugins.as_deref(), notice.into_effect());
        return;
    }
    chat::tell_everyone(region, &content, None);
    let _ = Frame::Task;
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::datapack::advancements::AdvancementSource;

    /// 按随机的先后做完全部进度（中间撤掉一些），每一步只看附近几个节点得到的可见进度，
    /// 和从根整棵算一遍的一样。
    ///
    /// Completing every advancement in random order, revoking some on the way: at each step
    /// looking only around the completed ones shows the same advancements as evaluating the whole
    /// tree.
    #[test]
    fn completing_shows_what_evaluating_the_whole_tree_shows() {
        let source = AdvancementSource::default();
        let tree = source.tree();
        let mut state = PlayerAdvancements::from_progress(&source, ProgressFile::new());
        state.update_visibility(tree);
        let mut seed = 1_u64;
        let mut random = |bound: usize| {
            seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
            (seed >> 33) as usize % bound
        };
        let (mut appeared, mut vanished) = (0, 0);
        for step in 0..tree.nodes.len() * 2 {
            for _ in 0..=random(3) {
                let node = random(tree.nodes.len());
                let undo = random(8) == 0;
                for (name, _) in &tree.nodes[node].advancement.criteria {
                    if undo {
                        state.revoke(tree, node, name);
                    } else {
                        state.award(tree, node, name);
                    }
                }
            }
            let mut whole = state.clone();
            whole.roots_to_update = (0..tree.nodes.len())
                .map(|node| tree.root_of(node))
                .collect();
            // 整棵算很慢，隔几步比一次。 / Evaluating everything is slow; compare now and then.
            let (added, removed) = state.update_visibility(tree);
            appeared += added.len();
            vanished += removed.len();
            if step % 16 == 0 {
                assert_eq!(whole.update_visibility(tree), (added, removed));
                assert_eq!(whole.visible, state.visible);
            }
        }
        assert!(appeared > tree.nodes.len() && vanished > 100);
    }

    /// 从共用的监听表抄出来的，和官方那样逐个进度登记的逐条相同：没有进度的新玩家、
    /// 有的进度整个完成有的只完成几条的老玩家、存档里没见过的进度，都一样。
    ///
    /// Copying the shared listeners gives, entry for entry, what registering advancement by
    /// advancement gives: for a new player, for one with advancements done and half done, and
    /// for a save naming unknown advancements.
    #[test]
    fn joining_copies_the_listeners_that_registering_would_build() {
        let source = AdvancementSource::default();
        let tree = source.tree();
        let mut file = ProgressFile::new();
        for (position, node) in tree.nodes.iter().enumerate() {
            let mut progress = AdvancementProgress::start(&node.advancement);
            let criteria = &node.advancement.criteria;
            // 三个里一个全做完、一个只做第一条、一个没动。
            // Of every three: one all done, one with its first criterion, one untouched.
            let done = match position % 3 {
                0 => criteria.len(),
                1 => 1,
                _ => continue,
            };
            for (name, _) in criteria.iter().take(done) {
                assert!(progress.grant(name, now()));
            }
            file.progress.insert(node.id.to_string(), progress);
        }
        file.progress.insert(
            "example:gone".to_owned(),
            AdvancementProgress::start(&tree.nodes[0].advancement),
        );
        let saved = ProgressFile::decode(&file.encode()).expect("reads back");
        for file in [ProgressFile::default(), saved] {
            let new_player = file.progress.is_empty();
            let state = join_state(source.clone(), file);
            assert_eq!(state.progress.is_empty(), new_player);
            let mut registered = PlayerAdvancements {
                progress: state.progress.clone(),
                ..PlayerAdvancements::default()
            };
            for index in 0..tree.nodes.len() {
                registered.register_listeners(tree, index);
            }
            assert!(!registered.listeners.by_trigger.is_empty());
            assert_eq!(state.listeners.by_trigger, registered.listeners.by_trigger);
        }
    }
}
