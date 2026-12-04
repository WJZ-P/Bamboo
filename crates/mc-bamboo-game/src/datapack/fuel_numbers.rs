//! 熔炉和酿造台的燃料数值按世界当前那一代的 `context_int_provider` /
//! `context_float_provider` 求值。
//!
//! 官方 `AbstractFurnaceBlockEntity.getBurnDuration` / `getSpeedMultiplier` 和酿造台的
//! 对应方法用 `BaseContainerBlockEntity.getLootContext` 建掉落上下文（`BLOCK_STATE`、
//! `BLOCK_ENTITY`、`ORIGIN`、`CONTAINER`），再让 `ResolvableInt` / `ResolvableFloat` 按
//! 名字查可重载注册表。没有包动过战利品族和标签的那些代不带这个求值，机器走
//! `mc-bamboo-recipes` 里写死的内置数值。
//!
//! Fuel numbers of furnaces and brewing stands evaluated in the world's current
//! generation of `context_int_provider` / `context_float_provider`.
//!
//! Official `AbstractFurnaceBlockEntity.getBurnDuration` / `getSpeedMultiplier` and the
//! brewing stand's counterparts build a loot context with
//! `BaseContainerBlockEntity.getLootContext` (`BLOCK_STATE`, `BLOCK_ENTITY`, `ORIGIN`,
//! `CONTAINER`) and let `ResolvableInt` / `ResolvableFloat` look the name up in the
//! reloadable registries. Generations whose packs touch neither the loot family nor the
//! tags carry no such evaluation, and machines use the built-in numbers hard-coded in
//! `mc-bamboo-recipes`.

use std::sync::{Arc, Mutex};

use mc_bamboo_blocks::{BlockState, random::LegacyRandom};
use mc_bamboo_data::blocks;
use mc_bamboo_loot::{LootContext, LootData, LootParams, Position, data::Kind};
use mc_bamboo_recipes::{FuelNumbers, FuelStation};
use serde_json::Value;

/// 一代战利品族上的燃料数值求值。
///
/// 上下文里只有方块状态（这种工作站的缺省状态）和原点，没有世界视图：用到位置、天气
/// 这类世界数据的提供器求不出来，按官方「查不到」的缺省值处理。随机数是这一代自己的
/// 一条流，不是官方的世界随机源。
///
/// Fuel number evaluation over one generation of the loot family.
///
/// The context has the block state (the default state of the workstation) and an origin
/// but no level view: a provider that needs world data such as a location or the weather
/// cannot be evaluated and falls back to the caller's default, as a missing name does in
/// vanilla. Random numbers come from a stream of this generation, not the official world
/// random.
pub(super) struct LootFuelNumbers {
    loot: Arc<LootData>,
    random: Mutex<LegacyRandom>,
}

impl LootFuelNumbers {
    /// 这一代要不要自己求值：内置的那一份不用，直接走写死的数值。
    ///
    /// The evaluation a generation needs: none for the built-in data, which keeps the
    /// hard-coded numbers.
    pub(super) fn of(loot: &Arc<LootData>) -> Option<Arc<dyn FuelNumbers>> {
        if Arc::ptr_eq(loot, LootData::built_in()) {
            return None;
        }
        Some(Arc::new(Self {
            loot: Arc::clone(loot),
            random: Mutex::new(LegacyRandom::new(0)),
        }))
    }

    fn evaluate<T>(
        &self,
        kind: Kind,
        key: &str,
        station: FuelStation,
        get: impl FnOnce(&Value, &LootContext<'_, '_, '_>) -> Option<T>,
    ) -> Option<T> {
        let name = if key.contains(':') {
            key.to_owned()
        } else {
            format!("minecraft:{key}")
        };
        if !self.loot.contains(kind, &name) {
            return None;
        }
        let state = match station {
            FuelStation::Furnace => blocks::FURNACE,
            FuelStation::BlastFurnace => blocks::BLAST_FURNACE,
            FuelStation::Smoker => blocks::SMOKER,
            FuelStation::BrewingStand => blocks::BREWING_STAND,
        };
        let mut params = LootParams::new(0.0).with_origin(Position::new(0.5, 0.5, 0.5));
        params.block_state = Some(BlockState(state));
        params.data = Some(&self.loot);
        let random = self
            .random
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let context = LootContext::new(&params, &*random);
        get(&Value::String(name), &context)
    }
}

impl FuelNumbers for LootFuelNumbers {
    fn int(&self, key: &str, station: FuelStation) -> Option<i32> {
        self.evaluate(Kind::IntProvider, key, station, |name, context| {
            self.loot
                .scope(|| mc_bamboo_loot::parse_int_provider(name, "fuel"))
                .ok()?
                .get(context)
                .ok()
        })
    }

    fn float(&self, key: &str, station: FuelStation) -> Option<f32> {
        self.evaluate(Kind::FloatProvider, key, station, |name, context| {
            self.loot
                .scope(|| mc_bamboo_loot::parse_float_provider(name, "fuel"))
                .ok()?
                .get(context)
                .ok()
        })
    }
}

#[cfg(test)]
mod tests {
    use mc_bamboo_data::tag_snapshot::TagSnapshot;
    use mc_bamboo_loot::data::Layers;
    use mc_bamboo_recipes::{built_in_fuel_float, built_in_fuel_int};

    use super::*;

    const STATIONS: [FuelStation; 4] = [
        FuelStation::Furnace,
        FuelStation::BlastFurnace,
        FuelStation::Smoker,
        FuelStation::BrewingStand,
    ];

    fn numbers(layers: Layers) -> Arc<dyn FuelNumbers> {
        let loot = Arc::new(LootData::new(Arc::new(TagSnapshot::default()), layers));
        LootFuelNumbers::of(&loot).expect("不是内置的那一份")
    }

    /// 无包时机器走写死的数值；这里确认按注册表求内置提供器得到的是同一组数，所以一个
    /// 只改了标签的包不会让燃料数值变样。
    ///
    /// Without packs machines use the hard-coded numbers. Evaluating the built-in
    /// providers through the registry gives the same numbers, so a pack that only changes
    /// tags leaves fuel numbers alone.
    #[test]
    fn registry_evaluation_matches_the_hard_coded_built_in_numbers() {
        let numbers = numbers(Layers::default());
        let built_in = LootData::built_in();
        // 两张表里还有堆肥桶的概率等别的数值，这里只看熔炉和酿造台读的那些。
        // The registries also hold other numbers such as composter chances; only those
        // furnaces and brewing stands read matter here.
        let fuel = |names: Vec<String>| -> Vec<String> {
            names
                .into_iter()
                .filter(|name| {
                    name.starts_with("minecraft:cooking/") || name.starts_with("minecraft:brewing/")
                })
                .collect()
        };
        let ints = fuel(built_in.names(Kind::IntProvider));
        let floats = fuel(built_in.names(Kind::FloatProvider));
        assert!(ints.len() >= 20, "{ints:?}");
        assert!(floats.len() >= 4, "{floats:?}");
        for station in STATIONS {
            for name in &ints {
                // 写死的表只按「是不是快速炉」分，酿造台当普通炉子。
                // The hard-coded table only knows fast furnaces; a brewing stand counts as
                // a normal one.
                let expected = built_in_fuel_int(name, station);
                assert!(expected.is_some(), "{name} is missing from the fast path");
                assert_eq!(numbers.int(name, station), expected, "{name} {station:?}");
            }
            for name in &floats {
                let expected = built_in_fuel_float(name, station);
                assert!(expected.is_some(), "{name} is missing from the fast path");
                assert_eq!(numbers.float(name, station), expected, "{name} {station:?}");
            }
        }
    }

    /// 数据包改掉一个内置提供器、加一个新的，求值跟着变；谓词里的方块上下文决定走哪边。
    ///
    /// A pack replacing a built-in provider and adding a new one changes the evaluation,
    /// and the block in the context picks the branch of a predicate.
    #[test]
    fn pack_providers_change_the_numbers_and_see_the_block_context() {
        let mut layers = Layers::default();
        layers
            .layer_mut(Kind::IntProvider)
            .insert("minecraft:cooking/time_coal".to_owned(), "321");
        layers.layer_mut(Kind::IntProvider).insert(
            "test:by_block".to_owned(),
            r#"{"type": "minecraft:conditional",
                "condition": "minecraft:block/fast_cooking",
                "on_true": 7, "on_false": 11}"#,
        );
        layers
            .layer_mut(Kind::FloatProvider)
            .insert("minecraft:brewing/speed_default".to_owned(), "2.5");
        let numbers = numbers(layers);
        assert_eq!(
            numbers.int("minecraft:cooking/time_coal", FuelStation::Furnace),
            Some(321)
        );
        assert_eq!(numbers.int("test:by_block", FuelStation::Furnace), Some(11));
        assert_eq!(numbers.int("test:by_block", FuelStation::Smoker), Some(7));
        assert_eq!(
            numbers.float("brewing/speed_default", FuelStation::BrewingStand),
            Some(2.5)
        );
        assert_eq!(numbers.int("test:missing", FuelStation::Furnace), None);
    }
}
