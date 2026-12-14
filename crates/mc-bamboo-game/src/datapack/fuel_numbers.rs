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

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use mc_bamboo_blocks::{BlockState, random::LegacyRandom};
use mc_bamboo_data::blocks;
use mc_bamboo_loot::{LootContext, LootData, LootParams, Position, data::Kind};
use mc_bamboo_protocol::components::{
    ComponentValue,
    value::{ResolvableFloat, ResolvableInt},
};
use mc_bamboo_recipes::{FuelNumbers, FuelStation};
use serde_json::Value;

/// 加载时解析一次。实际工作站用世界的上下文，脱离世界的配方查询才用单独的随机流。
///
/// Compile once on load. Live machines use their world context. Only recipe queries
/// outside a world use the separate random stream.
pub(crate) struct LootFuelNumbers {
    loot: Arc<LootData>,
    ints: BTreeMap<String, mc_bamboo_loot::IntProvider>,
    floats: BTreeMap<String, mc_bamboo_loot::FloatProvider>,
    random: Mutex<LegacyRandom>,
}

impl LootFuelNumbers {
    pub(super) fn of(loot: &Arc<LootData>) -> Option<Arc<Self>> {
        if Arc::ptr_eq(loot, LootData::built_in()) {
            return None;
        }
        let (ints, floats) = loot.scope(|| {
            let ints = loot
                .names(Kind::IntProvider)
                .into_iter()
                .filter_map(|name| {
                    let provider =
                        mc_bamboo_loot::parse_int_provider(&Value::String(name.clone()), "fuel")
                            .ok()?;
                    Some((name, provider))
                })
                .collect();
            let floats = loot
                .names(Kind::FloatProvider)
                .into_iter()
                .filter_map(|name| {
                    let provider =
                        mc_bamboo_loot::parse_float_provider(&Value::String(name.clone()), "fuel")
                            .ok()?;
                    Some((name, provider))
                })
                .collect();
            (ints, floats)
        });
        Some(Arc::new(Self {
            loot: Arc::clone(loot),
            ints,
            floats,
            random: Mutex::new(LegacyRandom::new(0)),
        }))
    }

    fn lookup<'a, T>(entries: &'a BTreeMap<String, T>, key: &str) -> Option<&'a T> {
        if key.contains(':') {
            entries.get(key)
        } else {
            entries.get(&format!("minecraft:{key}"))
        }
    }

    pub(crate) fn integer(&self, value: &ResolvableInt, context: &LootContext<'_, '_, '_>) -> i32 {
        match value {
            ResolvableInt::Constant(value) => *value,
            ResolvableInt::Reference(key) => Self::lookup(&self.ints, key)
                .and_then(|number| number.get(context).ok())
                .unwrap_or(0),
        }
    }

    pub(crate) fn fuel(
        &self,
        component: &ComponentValue,
        context: &LootContext<'_, '_, '_>,
    ) -> Option<(i32, f32)> {
        let (duration, speed) = match component {
            ComponentValue::CookingFuel {
                burn_time,
                speed_multiplier,
            } => (burn_time, speed_multiplier),
            ComponentValue::BrewingFuel {
                uses,
                speed_multiplier,
            } => (uses, speed_multiplier),
            _ => return None,
        };
        let duration = self.integer(duration, context);
        let speed = match speed {
            ResolvableFloat::Constant(value) => *value,
            ResolvableFloat::Reference(key) => Self::lookup(&self.floats, key)
                .and_then(|number| number.get(context).ok())
                .unwrap_or(1.0),
        };
        Some((duration, speed))
    }

    fn preview<T>(
        &self,
        station: FuelStation,
        get: impl FnOnce(&LootContext<'_, '_, '_>) -> Option<T>,
    ) -> Option<T> {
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
        get(&context)
    }
}

impl FuelNumbers for LootFuelNumbers {
    fn int(&self, key: &str, station: FuelStation) -> Option<i32> {
        let provider = Self::lookup(&self.ints, key)?;
        self.preview(station, |context| provider.get(context).ok())
    }

    fn float(&self, key: &str, station: FuelStation) -> Option<f32> {
        let provider = Self::lookup(&self.floats, key)?;
        self.preview(station, |context| provider.get(context).ok())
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
