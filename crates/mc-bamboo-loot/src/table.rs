//! 战利品表本体，对应官方的 `LootTable`。
//!
//! 表的求值就是按顺序跑每个池；最后按官方 `createStackSplitter` 把超过最大
//! 堆叠数的栈拆开。箱子填充还要再按 `fill` 的规则洗牌和拆分，随机数的取数
//! 次数和官方一致。
//!
//! 数据包里的表以 JSON 原样放在 `mc-bamboo-data`，第一次用到时解析并缓存。
//! 箱子的覆盖表随世界快照求值，内置表按标签代数共享缓存。
//! Container overrides follow the world snapshot. Built-in tables share a cache per tag generation.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;

use serde_json::Value;

use mc_bamboo_blocks::random::{LegacyRandom, RandomSource, XoroshiroRandom, shuffle};

use crate::context::{LootContext, LootParams};
use crate::entry::ItemSink;
use crate::function::{LootFunction, parse_modifier};
use crate::json::{object, opt_array, opt_string};
use crate::name_cache::NameCache;
use crate::pool::LootPool;
use crate::random_sequence::RandomSequences;
use crate::stack::LootStack;
use crate::{LootError, Result};

/// 一张战利品表。
#[derive(Debug)]
pub struct LootTable {
    /// 参数集名字，比如 `minecraft:block`。求值本身不检查它，留作诊断。
    param_set: Option<String>,
    /// 随机序列名。有这个字段时，没有显式种子就用按名字缓存的随机流。
    random_sequence: Option<String>,
    pools: Vec<LootPool>,
    modifier: Option<LootFunction>,
}

/// 一次求值期间共享的世界战利品表。内置数据跨世界复用解析结果。
/// World tables shared for a roll. Built-in data shares its parse cache across worlds.
pub struct WorldTableLookup<'a> {
    registry: &'a crate::overlay::Overlay,
    parsed: RefCell<Option<HashMap<String, Arc<LootTable>>>>,
}

impl<'a> WorldTableLookup<'a> {
    /// 绑定一次求值使用的注册表快照。
    /// Bind the lookup to the registry snapshot for this roll.
    pub fn new(registry: &'a crate::overlay::Overlay) -> Self {
        Self {
            registry,
            parsed: Default::default(),
        }
    }

    /// 从给定快照解析顶层或嵌套表，保证循环引用取回同一实例。
    /// Resolve a top-level or nested table in the snapshot, retaining identity for cycles.
    pub fn get(&self, name: &str) -> Result<Arc<LootTable>> {
        let registry = self.registry;
        if registry.tables.is_empty() {
            return scoped_table(name, registry);
        }
        if let Some(table) = self
            .parsed
            .borrow()
            .as_ref()
            .and_then(|tables| tables.get(name))
        {
            return Ok(Arc::clone(table));
        }
        let table = scoped_table(name, registry)?;
        self.parsed
            .borrow_mut()
            .get_or_insert_with(HashMap::new)
            .insert(name.to_owned(), Arc::clone(&table));
        Ok(table)
    }
}

struct ScopedTable {
    raw: Option<Box<str>>,
    required_tables: Vec<String>,
    table: Arc<LootTable>,
}

// 同名表可来自两个世界。复用解析结果前检查原文和解析时读到的非内置引用。
// Worlds can define the same name. Reuse requires the same source and resolvable custom references.
fn scoped_table(name: &str, registry: &crate::overlay::Overlay) -> Result<Arc<LootTable>> {
    let built_in = mc_bamboo_data::loot::loot_table;
    let raw = registry.tables.get(name).map(String::as_str);
    if let Some(cached) = SCOPED_TABLES.get(name)
        && cached.raw.as_deref() == raw
    {
        for reference in &cached.required_tables {
            if !registry.tables.contains_key(reference) {
                return Err(LootError::UnknownTable(reference.clone()));
            }
        }
        return Ok(Arc::clone(&cached.table));
    }
    let generation = mc_bamboo_data::active_generation();
    let source = raw
        .or_else(|| built_in(name))
        .ok_or_else(|| LootError::UnknownTable(name.to_owned()))?;
    let required = RefCell::new(Vec::new());
    let table = LootTable::decode(name, source, &|key| {
        if built_in(key).is_some() {
            return true;
        }
        if registry.tables.contains_key(key) {
            required.borrow_mut().push(key.to_owned());
            return true;
        }
        false
    })?;
    SCOPED_TABLES.insert(
        generation,
        name,
        Arc::new(ScopedTable {
            raw: raw.map(Box::from),
            required_tables: required.into_inner(),
            table: Arc::clone(&table),
        }),
    );
    Ok(table)
}

/// 能装战利品的容器，对应官方的 `Container`。
///
/// `fill` 只碰空槽位，槽位顺序和官方一样由容器提供。
pub trait LootContainer {
    fn slot_count(&self) -> usize;
    fn is_slot_empty(&self, slot: usize) -> bool;
    fn set_slot(&mut self, slot: usize, stack: LootStack);
}

impl LootTable {
    /// 解析一张表。`pools` 缺省时是空表。
    pub fn parse(value: &Value) -> Result<Self> {
        Self::parse_with(value, &crate::overlay::has_table)
    }

    pub(crate) fn parse_with(value: &Value, has_table: &dyn Fn(&str) -> bool) -> Result<Self> {
        let map = object(value, "loot table")?;
        let param_set = opt_string(map, "type", "loot table type")?.map(str::to_owned);
        let random_sequence =
            opt_string(map, "random_sequence", "random_sequence")?.map(str::to_owned);
        let pools = match opt_array(map, "pools", "pools")? {
            Some(pools) => pools
                .iter()
                .map(|pool| LootPool::parse_with(pool, has_table))
                .collect::<Result<Vec<_>>>()?,
            None => Vec::new(),
        };
        let modifier = parse_modifier(crate::json::field(map, "modifier"), has_table)?;
        Ok(Self {
            param_set,
            random_sequence,
            pools,
            modifier,
        })
    }

    /// 按注册表名字取表，解析结果按名字缓存。
    pub fn from_name(name: &str) -> Result<Arc<Self>> {
        if let Some(table) = TABLES.get(name) {
            return Ok(table);
        }
        let generation = mc_bamboo_data::active_generation();
        // 数据包的覆盖层优先，没有才是内置的表。
        // The data pack overlay first, the built-in table otherwise.
        let raw =
            crate::overlay::table(name).ok_or_else(|| LootError::UnknownTable(name.to_owned()))?;
        let table = Self::decode(name, &raw, &crate::overlay::has_table)?;
        TABLES.insert(generation, name, Arc::clone(&table));
        Ok(table)
    }

    fn decode(name: &str, raw: &str, has_table: &dyn Fn(&str) -> bool) -> Result<Arc<Self>> {
        let value: Value = serde_json::from_str(raw)
            .map_err(|error| LootError::Invalid(format!("{name}: {error}")))?;
        Ok(Arc::new(Self::parse_with(&value, has_table).map_err(
            |error| match error {
                LootError::Invalid(message) => LootError::Invalid(format!("{name}: {message}")),
                error => error,
            },
        )?))
    }

    pub fn param_set(&self) -> Option<&str> {
        self.param_set.as_deref()
    }

    pub fn random_sequence(&self) -> Option<&str> {
        self.random_sequence.as_deref()
    }

    /// `LootTable.getRandomItems(params, randomSource)`：调用方给随机源。
    pub fn get_random_items(
        &self,
        params: &LootParams<'_>,
        random: &dyn RandomSource,
    ) -> Result<Vec<LootStack>> {
        let context = LootContext::new(params, random);
        let mut stacks = Vec::new();
        self.get_random_items_raw(&context, 0, &mut |stack| {
            stacks.push(stack);
            Ok(())
        })?;
        Ok(create_stack_splitter(stacks))
    }

    /// `LootTable.getRandomItems(params, seed)`：非零种子用旧版随机源，
    /// 否则按 `random_sequence` 取缓存序列，再不行用调用方给的默认源。
    pub fn get_random_items_with_seed(
        &self,
        params: &LootParams<'_>,
        seed: i64,
        sequences: Option<&RandomSequences>,
        fallback: &dyn RandomSource,
    ) -> Result<Vec<LootStack>> {
        let mut legacy = None;
        let mut cached = None;
        let source = self.resolve_source(seed, sequences, fallback, &mut legacy, &mut cached)?;
        self.get_random_items(params, source)
    }

    /// `LootTable.getRandomItemsRaw`：跑所有池，嵌套表也会走到这里。
    ///
    /// 正在求值的表记在上下文里。再走进同一张表时官方只打警告并跳过，这里也跳过，
    /// 不再取随机数。深度上限是数据包坏掉时的保险。
    ///
    /// `LootTable.getRandomItemsRaw`. A table already on the visited stack is skipped,
    /// and no further random numbers are drawn. The depth cap only stops corrupt data.
    pub(crate) fn get_random_items_raw(
        &self,
        context: &LootContext<'_, '_, '_>,
        depth: u32,
        output: &mut dyn ItemSink,
    ) -> Result<()> {
        if depth > crate::entry::MAX_DEPTH {
            return Err(LootError::Invalid(
                "loot table nests deeper than the depth limit".to_owned(),
            ));
        }
        let id = std::ptr::from_ref(self).cast::<()>();
        if !context.enter_element(id) {
            return Ok(());
        }
        let result = self.run_pools(context, output);
        context.leave_element(id);
        result
    }

    fn run_pools(
        &self,
        context: &LootContext<'_, '_, '_>,
        output: &mut dyn ItemSink,
    ) -> Result<()> {
        for pool in &self.pools {
            let modifier = self.modifier.as_ref();
            pool.add_random_items(context, &mut |stack| {
                let stack = match modifier {
                    Some(modifier) => modifier.apply(stack, context)?,
                    None => stack,
                };
                output.accept(stack)
            })?;
        }
        Ok(())
    }

    /// `LootTable.fill`：把战利品装进容器。
    pub fn fill(
        &self,
        container: &mut dyn LootContainer,
        params: &LootParams<'_>,
        seed: i64,
        sequences: Option<&RandomSequences>,
        fallback: &dyn RandomSource,
    ) -> Result<()> {
        let mut legacy = None;
        let mut cached = None;
        let source = self.resolve_source(seed, sequences, fallback, &mut legacy, &mut cached)?;
        self.fill_with_source(container, params, source)
    }

    /// `LootTable.fill` 在随机源已经选好之后的部分。
    ///
    /// 调用方拿着同一个随机源，填完还能再取 `nextLong`，和官方 `context.getRandom()` 是同一条流。
    ///
    /// The part of `LootTable.fill` after the random source is chosen. The caller keeps
    /// that source, so a later `nextLong` continues the same stream as `context.getRandom()`.
    pub fn fill_with_source(
        &self,
        container: &mut dyn LootContainer,
        params: &LootParams<'_>,
        source: &dyn RandomSource,
    ) -> Result<()> {
        let context = LootContext::new(params, source);
        let mut stacks = Vec::new();
        self.get_random_items_raw(&context, 0, &mut |stack| {
            stacks.push(stack);
            Ok(())
        })?;
        let mut stacks = create_stack_splitter(stacks);

        let random = context.random();
        let mut available_slots = get_available_slots(container, random);
        shuffle_and_split_items(&mut stacks, available_slots.len(), random);
        for stack in stacks {
            let Some(slot) = available_slots.pop() else {
                // 官方这里打一条警告就把剩下的物品丢掉。
                // Official logs a warning and drops the rest.
                return Ok(());
            };
            let stack = if stack.is_empty() {
                LootStack::empty()
            } else {
                stack
            };
            container.set_slot(slot, stack);
        }
        Ok(())
    }

    /// 按官方 `new LootContext.Builder(params).withOptionalRandomSeed(seed)`
    /// 的优先级选随机源：非零种子最优先，其次是 `random_sequence`，最后是默认源。
    fn resolve_source<'a>(
        &self,
        seed: i64,
        sequences: Option<&RandomSequences>,
        fallback: &'a dyn RandomSource,
        legacy: &'a mut Option<LegacyRandom>,
        cached: &'a mut Option<Rc<XoroshiroRandom>>,
    ) -> Result<&'a dyn RandomSource> {
        if seed != 0 {
            *legacy = Some(LegacyRandom::new(seed));
            return Ok(legacy.as_ref().unwrap());
        }
        if let Some(key) = &self.random_sequence {
            let sequences = sequences.ok_or_else(|| {
                LootError::Unsupported(format!(
                    "loot table wants random sequence `{key}` but no sequence cache was given"
                ))
            })?;
            *cached = Some(sequences.get(key));
            return Ok(cached.as_ref().unwrap().as_ref());
        }
        Ok(fallback)
    }
}

/// 覆盖层换代时清掉按名字缓存的解析结果（见 [`crate::overlay::install`]）。
///
/// Clear the tables cached by name when the overlay changes (see
/// [`crate::overlay::install`]).
pub(crate) fn clear_cache() {
    TABLES.clear();
    SCOPED_TABLES.clear();
}

/// 按名字缓存的表；标签换代时自己作废（见 [`NameCache`]）。
///
/// Tables cached by name; void once the tags change (see [`NameCache`]).
static TABLES: NameCache<Arc<LootTable>> = NameCache::new();
static SCOPED_TABLES: NameCache<Arc<ScopedTable>> = NameCache::new();

/// `LootTable.createStackSplitter`：数量小于最大堆叠数就原样输出，
/// 否则按最大堆叠数切开，直到数量为 0。
///
/// 注意空栈（数量 0）也小于上限，所以会原样留在结果里，官方一样。
pub fn create_stack_splitter(stacks: Vec<LootStack>) -> Vec<LootStack> {
    let mut output = Vec::new();
    for stack in stacks {
        let max = stack.max_stack_size();
        if stack.count < max || max <= 0 {
            output.push(stack);
            continue;
        }
        let mut left = stack.count;
        while left > 0 {
            let part = stack.copy_with_count(max.min(left));
            left -= part.count;
            output.push(part);
        }
    }
    output
}

/// `LootTable.getAvailableSlots`：空槽位列表洗一遍。
fn get_available_slots(container: &dyn LootContainer, random: &dyn RandomSource) -> Vec<usize> {
    let mut slots: Vec<usize> = (0..container.slot_count())
        .filter(|slot| container.is_slot_empty(*slot))
        .collect();
    shuffle(random, &mut slots);
    slots
}

/// `LootTable.shuffleAndSplitItems`：把数量大于 1 的栈拆开，直到每个物品
/// 都占一个槽位，最后整体洗牌。
pub fn shuffle_and_split_items(
    stacks: &mut Vec<LootStack>,
    available_slots: usize,
    random: &dyn RandomSource,
) {
    let mut splittable = Vec::new();
    let mut result = Vec::new();
    for stack in stacks.drain(..) {
        if stack.is_empty() {
            continue;
        }
        if stack.count > 1 {
            splittable.push(stack);
        } else {
            result.push(stack);
        }
    }
    while available_slots as i64 - result.len() as i64 - splittable.len() as i64 > 0
        && !splittable.is_empty()
    {
        let index = random.mth_next_int(0, splittable.len() as i32 - 1) as usize;
        let mut stack = splittable.remove(index);
        let remove = random.mth_next_int(1, stack.count / 2);
        let copy = stack.split(remove);
        if stack.count > 1 && random.next_boolean() {
            splittable.push(stack);
        } else {
            result.push(stack);
        }
        if copy.count > 1 && random.next_boolean() {
            splittable.push(copy);
        } else {
            result.push(copy);
        }
    }
    result.append(&mut splittable);
    shuffle(random, &mut result);
    *stacks = result;
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use mc_bamboo_data::{items, loot};

    #[test]
    fn all_packaged_tables_parse() {
        for &(name, _) in loot::LOOT_TABLES {
            LootTable::from_name(name).unwrap_or_else(|error| panic!("{name}: {error}"));
        }
    }

    #[test]
    fn unknown_tables_are_reported() {
        assert!(matches!(
            LootTable::from_name("minecraft:blocks/not_a_table"),
            Err(LootError::UnknownTable(_))
        ));
    }

    #[test]
    fn cached_tables_still_validate_nested_references_in_each_snapshot() {
        let mut registry = crate::overlay::Overlay::default();
        let root = "fixture:scoped_root";
        let child = "fixture:scoped_child";
        registry.tables.insert(
            root.to_owned(),
            json!({
                "pools":[{"rolls":1,"entries":[{"type":"minecraft:loot_table","value":child}]}]
            })
            .to_string(),
        );
        registry.tables.insert(child.to_owned(), "{}".to_owned());
        let view = WorldTableLookup::new(&registry);
        let first = view.get(root).unwrap();
        assert!(Arc::ptr_eq(&first, &view.get(root).unwrap()));

        let mut missing = registry.clone();
        missing.tables.remove(child);
        assert!(
            matches!(WorldTableLookup::new(&missing).get(root), Err(LootError::UnknownTable(name)) if name == child)
        );
        assert!(WorldTableLookup::new(&registry).get(root).is_ok());
    }

    #[test]
    fn a_missing_pool_list_is_an_empty_table() {
        let table = LootTable::parse(&json!({})).unwrap();
        let params = LootParams::default();
        let random = LegacyRandom::new(0);
        assert!(table.get_random_items(&params, &random).unwrap().is_empty());
    }

    #[test]
    fn stacks_are_split_at_the_max_stack_size() {
        let stacks = vec![
            LootStack::new(items::STONE, 130),
            LootStack::new(items::DIAMOND, 1),
        ];
        let split = create_stack_splitter(stacks);
        assert_eq!(split.len(), 4);
        assert_eq!(split[0].count, 64);
        assert_eq!(split[1].count, 64);
        assert_eq!(split[2].count, 2);
        assert_eq!(split[3].item, items::DIAMOND);
    }

    #[test]
    fn empty_stacks_survive_the_splitter() {
        let stacks = vec![LootStack::empty()];
        let split = create_stack_splitter(stacks);
        assert_eq!(split.len(), 1);
        assert!(split[0].is_empty());
    }

    #[test]
    fn shuffling_preserves_the_total_count() {
        let mut stacks = vec![LootStack::new(items::STONE, 5)];
        let random = LegacyRandom::new(3);
        shuffle_and_split_items(&mut stacks, 5, &random);
        // 官方在「结果栈数 + 可拆栈数」够填满槽位时就停，不保证一格一个。
        assert!(stacks.len() >= 2 && stacks.len() <= 5);
        assert_eq!(stacks.iter().map(|stack| stack.count).sum::<i32>(), 5);
        assert!(stacks.iter().all(|stack| stack.item == items::STONE));
    }

    #[test]
    fn shuffling_stops_when_slots_run_out() {
        let mut stacks = vec![LootStack::new(items::STONE, 10)];
        let random = LegacyRandom::new(3);
        shuffle_and_split_items(&mut stacks, 2, &random);
        assert_eq!(stacks.len(), 2);
        assert_eq!(stacks.iter().map(|stack| stack.count).sum::<i32>(), 10);
    }

    struct FixedContainer {
        slots: Vec<Option<LootStack>>,
        taken: Vec<bool>,
    }

    impl FixedContainer {
        fn new(size: usize) -> Self {
            Self {
                slots: vec![None; size],
                taken: vec![false; size],
            }
        }
    }

    impl LootContainer for FixedContainer {
        fn slot_count(&self) -> usize {
            self.slots.len()
        }

        fn is_slot_empty(&self, slot: usize) -> bool {
            self.slots[slot].is_none()
        }

        fn set_slot(&mut self, slot: usize, stack: LootStack) {
            assert!(!self.taken[slot], "槽位只该被填一次");
            self.taken[slot] = true;
            self.slots[slot] = Some(stack);
        }
    }

    #[test]
    fn filling_uses_every_empty_slot_once() {
        let table = LootTable::from_name("minecraft:chests/simple_dungeon").unwrap();
        let params = LootParams::default();
        let mut container = FixedContainer::new(27);
        let fallback = LegacyRandom::new(9);
        table
            .fill(&mut container, &params, 424_242, None, &fallback)
            .unwrap();
        let filled = container.slots.iter().filter(|slot| slot.is_some()).count();
        assert!(filled > 0);
        assert!(filled <= 27);
    }
}
