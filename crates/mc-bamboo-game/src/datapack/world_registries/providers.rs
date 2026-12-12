//! 装备与末影人掉落使用的附魔提供器。定义在开服时冻结，标签跟随数据包重载。
//! Equipment and enderman loot providers freeze at startup. Their tags follow reloads.

use super::{
    int,
    variants::{identifier, object},
};
use crate::{datapack::DataGeneration, interaction::level::game_stack_to_loot};
use mc_bamboo_blocks::{RandomSource, enchantment::EnchantmentProviders};
use mc_bamboo_data::{enchantment::HolderSet, registries::data_component_type::ENCHANTMENTS};
use mc_bamboo_protocol::{
    components::{ComponentValue, PatchEntry, defaults},
    item::ItemStack,
};
use mc_bamboo_worldgen::feature::provider::IntProvider;
use serde_json::Value;

#[derive(Debug)]
pub(super) enum Provider {
    Single(i32, IntProvider),
    ByCost(HolderSet, IntProvider),
    ByDifficulty(HolderSet, i32, i32),
}

fn number(value: &Value) -> Result<IntProvider, String> {
    fn validate(provider: &IntProvider) -> bool {
        use IntProvider::*;
        let range = |min: i32, max: i32| {
            min <= max && i64::from(max) - i64::from(min) < i64::from(i32::MAX)
        };
        match provider {
            Constant(_) => true,
            Uniform { min, max }
            | BiasedToBottom { min, max }
            | VeryBiasedToBottom { min, max } => range(*min, *max),
            Trapezoid { min, max, plateau } => {
                range(*min, *max) && (0..=max - min).contains(plateau)
            }
            Clamped { source, min, max } => min <= max && validate(source),
            ClampedNormal { min, max, .. } => min <= max,
            WeightedList { entries, total } => {
                *total > 0
                    && entries
                        .iter()
                        .all(|(weight, item)| *weight >= 0 && validate(item))
            }
        }
    }
    let provider = IntProvider::parse(value)?;
    if !validate(&provider) {
        return Err("Invalid integer provider bounds".into());
    }
    Ok(provider)
}

pub(super) fn decode(value: &Value, keys: &[String]) -> Result<Provider, String> {
    let fields = object(value, "enchantment_provider")?;
    let get = |key: &str| fields.get(key).ok_or_else(|| format!("No key {key}"));
    let id = |entry: &Value| -> Result<i32, String> {
        let name = identifier(Some(entry), "enchantment")?;
        keys.iter()
            .position(|key| key == &name)
            .map(|i| i as i32)
            .ok_or_else(|| format!("Unknown enchantment {name}"))
    };
    let options = || -> Result<HolderSet, String> {
        let value = get("enchantments")?;
        if let Some(name) = value.as_str().and_then(|v| v.strip_prefix('#')) {
            return mc_bamboo_datapack::ident::parse(name)
                .map(HolderSet::Tag)
                .ok_or_else(|| format!("Invalid tag {name}"));
        }
        let entries = value
            .as_array()
            .map_or(std::slice::from_ref(value), Vec::as_slice);
        entries
            .iter()
            .map(id)
            .collect::<Result<_, _>>()
            .map(HolderSet::Ids)
    };
    let kind = identifier(fields.get("type"), "type")?;
    Ok(match kind.as_str() {
        "minecraft:single" => Provider::Single(id(get("enchantment")?)?, number(get("level")?)?),
        "minecraft:by_cost" => Provider::ByCost(options()?, number(get("cost")?)?),
        "minecraft:by_cost_with_difficulty" => {
            let min = int(fields.get("min_cost"), "min_cost")?;
            let span = int(fields.get("max_cost_span"), "max_cost_span")?;
            if !(1..=10000).contains(&min) || !(0..=10000).contains(&span) {
                return Err("Invalid min_cost or max_cost_span".into());
            }
            Provider::ByDifficulty(options()?, min, span)
        }
        _ => return Err(format!("Unknown enchantment provider {kind}")),
    })
}

impl DataGeneration {
    pub(crate) fn enchantment_providers(&self) -> Option<&dyn EnchantmentProviders> {
        self.world.as_ref()?.providers.as_ref()?;
        Some(self)
    }
}

impl EnchantmentProviders for DataGeneration {
    fn apply(&self, key: &str, stack: &mut ItemStack, special: f32, random: &dyn RandomSource) {
        let Some(provider) = self
            .world
            .as_ref()
            .and_then(|w| w.providers.as_ref())
            .and_then(|table| table.get(key))
        else {
            return;
        };
        let single;
        let selected;
        let upgrades = match provider {
            Provider::Single(id, level) => {
                let Some(def) = self.loot.enchantment_def(*id) else {
                    return;
                };
                single = (
                    *id,
                    level.sample(random).clamp(def.min_level, def.max_level),
                );
                std::slice::from_ref(&single)
            }
            Provider::ByCost(set, _) | Provider::ByDifficulty(set, _, _) => {
                let cost = match provider {
                    Provider::ByCost(_, cost) => cost.sample(random),
                    Provider::ByDifficulty(_, min, span) => {
                        min + random.next_int((special * *span as f32) as i32 + 1)
                    }
                    Provider::Single(..) => return,
                };
                let options = match set {
                    HolderSet::Ids(ids) => ids.as_slice(),
                    HolderSet::Tag(tag) => self
                        .loot
                        .tags()
                        .find("minecraft:enchantment", tag)
                        .unwrap_or_default(),
                };
                selected = mc_bamboo_loot::enchantments_by_cost(
                    &self.loot,
                    &game_stack_to_loot(stack),
                    cost,
                    options,
                    random,
                );
                selected.as_slice()
            }
        };
        if upgrades.is_empty() {
            return;
        }
        let mut patch = stack.patch();
        let mut levels = match defaults::resolve(stack.item, &patch, ENCHANTMENTS) {
            Some(ComponentValue::Enchantments(levels)) => levels.clone(),
            _ => Vec::new(),
        };
        for &(id, level) in upgrades {
            match levels.iter_mut().find(|(other, _)| *other == id) {
                Some((_, current)) => *current = (*current).max(level),
                None => levels.push((id, level)),
            }
        }
        patch.put(
            ENCHANTMENTS,
            PatchEntry::Set(ComponentValue::Enchantments(levels)),
        );
        (stack.added, stack.removed) = patch.to_opaque();
    }
}
