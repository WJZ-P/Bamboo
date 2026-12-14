//! 组合类地物与递归放置 `PlacedFeature` 的框架。
//!
//! 官方 `Feature` 是 interface，组合类（`RandomSelectorFeature` 等）的 `place` 会再调
//! 一个子 `PlacedFeature.place(level, generator, random, origin)`，走 `FeaturePlacer.place`
//! （`placeWithBiomeCheck=false`，`topFeature` 为空）。子项可以是注册表引用，也可以是内联
//! 的 `{"feature":..,"placement":[..]}`；子 `Feature.place` 又可能是叶子或另一个组合类。
//! 这里把「叶子」和「组合类」统一成一个递归入口 [`place_placed`]，随机数全程共用同一个
//! `WorldgenRandom`，顺序照官方字节码。
//!
//! Composition features and recursive `PlacedFeature` placement. A composition's `place`
//! calls a child `PlacedFeature.place`, which re-runs the placement stack DFS from the same
//! origin with `placeWithBiomeCheck=false`. Children may be registry references or inline
//! configs; [`place_placed`] unifies leaves and compositions into one recursive entry point
//! sharing a single `WorldgenRandom` in official order.

use serde_json::Value;

use crate::random::WorldgenRandom;

use super::{
    dispatch::{Leaf, parse_leaf, parse_live_leaf, place_leaf},
    freeze_top_layer,
    placement::{Modifier, PlaceOutcome, PlacementEnv, place_candidates},
    registry::{PlacedFeatureDef, Registry},
    run::resolve_feature,
    tree::decorator::Recursion,
    world::FeatureWorld,
};

type Pos = (i32, i32, i32);

/// `Holder<PlacedFeature>`：注册表引用名，或内联的 `{"feature":..,"placement":[..]}`。
///
/// `Holder<PlacedFeature>`: a registry name or an inline placed-feature object.
pub(crate) enum Child<'a> {
    Registry(&'a str),
    Inline {
        feature: &'a Value,
        placement: &'a [Value],
    },
}

impl<'a> Child<'a> {
    pub(crate) fn parse(value: &'a Value) -> Option<Self> {
        match value {
            Value::String(name) => Some(Self::Registry(name.as_str())),
            Value::Object(object) => Some(Self::Inline {
                feature: object.get("feature")?,
                placement: object.get("placement")?.as_array()?.as_slice(),
            }),
            _ => None,
        }
    }

    /// 注册表引用给出条目本身（带它已解析的部分），内联的给出原始 JSON。
    /// A registry reference yields the entry (with what it has parsed), an inline
    /// child its raw JSON.
    fn resolve(&self, registry: &'a Registry) -> Option<Resolved<'a>> {
        match self {
            Self::Registry(name) => {
                let id = registry.placed_id(name)?;
                Some(Resolved::Entry(registry.placed(id)?))
            }
            Self::Inline { feature, placement } => Some(Resolved::Inline(feature, placement)),
        }
    }
}

enum Resolved<'a> {
    Entry(&'a PlacedFeatureDef),
    Inline(&'a Value, &'a [Value]),
}

/// 一次放置用的叶子配置放在哪：注册表条目上（各次放置共用），或者这一次放置
/// 自己的格子里（内联地物，各候选位置共用；格子放在调用方的栈上）。
///
/// Where a placement keeps its leaf config: on the registry entry (shared by all
/// placements of it) or in a cell of this placement (inline features, shared by
/// its candidates; the cell lives on the caller's stack).
enum LeafSlot<'a> {
    Entry(&'a [std::sync::OnceLock<Option<Leaf>>; 2]),
    Local(&'a std::cell::OnceCell<Option<Leaf>>),
}

impl LeafSlot<'_> {
    fn get_or_init(&self, live: bool, parse: impl FnOnce() -> Option<Leaf>) -> Option<&Leaf> {
        match self {
            Self::Entry(leaves) => leaves[usize::from(live)].get_or_init(parse),
            Self::Local(leaf) => leaf.get_or_init(parse),
        }
        .as_ref()
    }
}

/// `HolderSet<PlacedFeature>`：数组、单个条目，或（暂不支持的）`#tag`。
///
/// `HolderSet<PlacedFeature>`: an array, a single entry, or an (unsupported) `#tag`.
fn parse_holder_set(value: &Value) -> Option<Vec<Child<'_>>> {
    match value {
        Value::Array(items) => items.iter().map(Child::parse).collect(),
        _ => Child::parse(value).map(|child| vec![child]),
    }
}

/// 已解析的组合类地物。
///
/// A parsed composition feature.
enum Composition<'a> {
    RandomSelector {
        features: Vec<(f32, Child<'a>)>,
        default: Child<'a>,
    },
    WeightedRandomSelector {
        features: Vec<(i32, Child<'a>)>,
    },
    SimpleRandomSelector {
        features: Vec<Child<'a>>,
    },
    RandomBooleanSelector {
        feature_true: Child<'a>,
        feature_false: Child<'a>,
    },
    Sequence {
        features: Vec<Child<'a>>,
    },
    /// `OverlayFeature`：对每个子 `PlacedFeature` 依次 `place`，
    /// `placedAny |= placer.place(...)`（不短路，全部都要跑）。
    ///
    /// `OverlayFeature`: place every child `PlacedFeature` in turn,
    /// `placedAny |= placer.place(...)` (no short-circuit; all of them run).
    Overlay {
        features: Vec<Child<'a>>,
    },
}

impl<'a> Composition<'a> {
    fn parse(kind: &str, config: &'a Value) -> Option<Self> {
        let object = config.as_object()?;
        match kind {
            "minecraft:random_selector" => {
                let features = object
                    .get("features")?
                    .as_array()?
                    .iter()
                    .map(|entry| {
                        let chance = entry.get("chance")?.as_f64()? as f32;
                        Some((chance, Child::parse(entry.get("feature")?)?))
                    })
                    .collect::<Option<Vec<_>>>()?;
                Some(Self::RandomSelector {
                    features,
                    default: Child::parse(object.get("default")?)?,
                })
            }
            "minecraft:weighted_random_selector" => {
                let features = object
                    .get("features")?
                    .as_array()?
                    .iter()
                    .map(|entry| {
                        let weight = entry.get("weight")?.as_i64()? as i32;
                        Some((weight, Child::parse(entry.get("data")?)?))
                    })
                    .collect::<Option<Vec<_>>>()?;
                Some(Self::WeightedRandomSelector { features })
            }
            "minecraft:simple_random_selector" => Some(Self::SimpleRandomSelector {
                features: parse_holder_set(object.get("features")?)?,
            }),
            "minecraft:sequence" => Some(Self::Sequence {
                features: parse_holder_set(object.get("features")?)?,
            }),
            "minecraft:overlay" => Some(Self::Overlay {
                features: parse_holder_set(object.get("features")?)?,
            }),
            "minecraft:random_boolean_selector" => Some(Self::RandomBooleanSelector {
                feature_true: Child::parse(object.get("feature_true")?)?,
                feature_false: Child::parse(object.get("feature_false")?)?,
            }),
            _ => None,
        }
    }
}

/// 放置一个 `PlacedFeature`（顶层或组合类的子项）。`env.top_feature` 是 `Some(id)` 时
/// 对应官方 `placeWithBiomeCheck`（顶层）；组合类子项由 [`place_child`] 用 `None` 递归。
///
/// Place one `PlacedFeature` (top-level or a composition child). `env.top_feature=Some(id)`
/// is the official `placeWithBiomeCheck` (top level); composition children recurse with
/// `None` via [`place_child`].
pub fn place_placed<'a>(
    registry: &'a Registry,
    feature_value: &'a Value,
    placement: &'a [Value],
    world: &mut FeatureWorld<'_>,
    env: &mut PlacementEnv<'_>,
    random: &WorldgenRandom,
    origin: Pos,
) -> PlaceOutcome {
    let _scope = mc_bamboo_core::scope_profile::scope("placement.modifiers");
    let parse_scope = mc_bamboo_core::scope_profile::scope("placement.parse");
    let modifiers: Vec<Modifier> = match placement
        .iter()
        .map(Modifier::parse)
        .collect::<Result<Vec<_>, _>>()
    {
        Ok(modifiers) => modifiers,
        Err(_) => return PlaceOutcome::unsupported(),
    };
    if modifiers.iter().any(|m| !m.is_supported()) {
        return PlaceOutcome::unsupported();
    }
    drop(parse_scope);
    // 叶子地物的配置只由 `(kind, config, 注册表, 是不是实时模式)` 决定，这一次放置里
    // 每个候选位置用的都是同一份：第一次用到时解析，后面的候选位置直接复用。
    // A leaf's parsed config depends only on `(kind, config, registry, live mode)`
    // and every candidate of this placement uses the same one: parse it on first
    // use and reuse it for the remaining candidates.
    let cell = std::cell::OnceCell::new();
    let leaf = LeafSlot::Local(&cell);
    place_parsed(
        registry,
        feature_value,
        &modifiers,
        &leaf,
        world,
        env,
        random,
        origin,
    )
}

/// 放置一个注册表里的 `PlacedFeature`，和对它的 `feature` / `placement` 调
/// [`place_placed`] 结果相同；修饰器链和叶子配置用条目上解析好的那份，不逐次重新解析。
///
/// Place a registry `PlacedFeature`, with the same result as [`place_placed`] on its
/// `feature` / `placement`; the modifier chain and the leaf config come from what
/// the entry has parsed instead of being parsed again for every placement.
pub fn place_entry<'a>(
    registry: &'a Registry,
    entry: &'a PlacedFeatureDef,
    world: &mut FeatureWorld<'_>,
    env: &mut PlacementEnv<'_>,
    random: &WorldgenRandom,
    origin: Pos,
) -> PlaceOutcome {
    let _scope = mc_bamboo_core::scope_profile::scope("placement.modifiers");
    let Some(modifiers) = entry.prepared.modifiers(&entry.placement) else {
        return PlaceOutcome::unsupported();
    };
    let leaf = LeafSlot::Entry(&entry.prepared.leaves);
    place_parsed(
        registry,
        &entry.feature,
        modifiers,
        &leaf,
        world,
        env,
        random,
        origin,
    )
}

#[allow(clippy::too_many_arguments)]
fn place_parsed<'a>(
    registry: &'a Registry,
    feature_value: &'a Value,
    modifiers: &[Modifier],
    leaf: &LeafSlot<'_>,
    world: &mut FeatureWorld<'_>,
    env: &mut PlacementEnv<'_>,
    random: &WorldgenRandom,
    origin: Pos,
) -> PlaceOutcome {
    let Some((kind, config)) = resolve_feature(registry, feature_value) else {
        return PlaceOutcome::unsupported();
    };
    let kind = kind.as_str();
    let mut place = |world: &mut FeatureWorld<'_>, env: &mut PlacementEnv<'_>, pos: Pos| {
        let _scope = mc_bamboo_core::scope_profile::scope_with_prefix("feature:", kind);
        place_feature(kind, config, registry, world, env, random, pos, leaf)
    };
    place_candidates(modifiers, world, env, random, origin, &mut place)
}

/// 一个候选位置上的 `Feature.place`：先试叶子，再试组合类，都没有则不支持。
/// `leaf` 是调用方为这个 `(kind, config)` 留的解析结果，同一次放置的各个候选位置共用
/// （注册表条目的那份各次放置也共用）。
///
/// `Feature.place` at one candidate: try a leaf, then a composition, else unsupported.
/// `leaf` is the caller's parsed result for this `(kind, config)`, shared by the
/// candidates of one placement (and, for a registry entry, by all its placements).
#[allow(clippy::too_many_arguments)]
fn place_feature<'a>(
    kind: &str,
    config: &'a Value,
    registry: &'a Registry,
    world: &mut FeatureWorld<'_>,
    env: &mut PlacementEnv<'_>,
    random: &WorldgenRandom,
    pos: Pos,
    leaf: &LeafSlot<'_>,
) -> PlaceOutcome {
    // `freeze_top_layer` 要逐点群系解析，只有主循环能提供 `BiomeManager` 回调，
    // 所以它不走 [`place_leaf`]，在这里直接接。
    // `freeze_top_layer` needs per-point biome resolution, which only the main loop can
    // supply via a `BiomeManager` callback, so it bypasses [`place_leaf`] here.
    if kind == "minecraft:freeze_top_layer" {
        let placed = freeze_top_layer::place_with_biomes(
            world,
            random,
            pos,
            &mut *env.biome_at,
            registry.biomes.as_deref(),
        );
        return PlaceOutcome {
            supported: true,
            placed,
        };
    }
    let live = world.is_live();
    let leaf = leaf.get_or_init(live, || {
        let _scope = mc_bamboo_core::scope_profile::scope("feature.parse_leaf");
        let lookup = |name: &str| registry.state_provider(name);
        if live {
            parse_live_leaf(kind, config, &lookup)
        } else {
            parse_leaf(kind, config, &lookup)
        }
    });
    if let Some(leaf) = leaf {
        let recursion = Recursion {
            registry,
            region_random: env.region_random,
            generation: world.generation(),
        };
        return place_leaf(
            leaf,
            world,
            random,
            env.region_random,
            pos,
            &mut *env.biome_at,
            Some(&recursion),
        );
    }
    // `vegetation_patch` / `waterlogged_vegetation_patch` 需要注册表和 `PlacementEnv`
    // 才能递归放子地物，不能当叶子。
    //
    // `moss_patch`（floor）、`moss_patch_ceiling`（ceiling，还有 10 处未解决的
    // `cave_vines` 错位）、`pale_moss_patch` 都跑过逐方块对拍；ceiling 的差异根因是
    // `JavaPosSet` 没实现 `HashMap` 树化，属已知限制。
    // `waterlogged_vegetation_patch`（`clay_pool_with_dripleaves`）的 `waterlogged` 分支
    // 由 `VegetationPatch::parse` 按 kind 打开，这里一起放行。
    //
    // `vegetation_patch` / `waterlogged_vegetation_patch` need the registry and a
    // `PlacementEnv` to recurse into the child feature, so they cannot be leaves.
    // `VegetationPatch::parse` turns on the waterlogged branch by kind, so both kinds
    // are dispatched here.
    if kind == "minecraft:vegetation_patch" || kind == "minecraft:waterlogged_vegetation_patch" {
        let Some(patch) =
            super::vegetation_patch::VegetationPatch::parse_with(kind, config, &|id| {
                registry.state_provider(id)
            })
        else {
            return PlaceOutcome::unsupported();
        };
        return patch.place(registry, world, env, random, pos);
    }
    // `root_system` 要先递归放一株树，同样需要注册表和 `PlacementEnv`。
    //
    // `root_system` recurses into a tree feature, so it also needs the registry and a
    // `PlacementEnv` and cannot be a leaf.
    if kind == "minecraft:root_system" {
        let lookup = |name: &str| registry.state_provider(name);
        let Some(feature) = super::root_system::RootSystemFeature::parse(config, &lookup) else {
            return PlaceOutcome::unsupported();
        };
        return feature.place(registry, world, env, random, pos);
    }
    // 珊瑚链：`overlay` / `coral_tree` / `coral_claw` 都要递归放子 `PlacedFeature`。
    //
    // The coral chain: `overlay` / `coral_tree` / `coral_claw` all recurse into child
    // `PlacedFeature`s.
    if kind == "minecraft:overlay" {
        let Some(overlay) = super::coral::OverlayFeature::parse(config) else {
            return PlaceOutcome::unsupported();
        };
        return overlay.place(registry, world, env, random, pos);
    }
    if kind == "minecraft:coral_tree" {
        let Some(tree) = super::coral::CoralTree::parse(config) else {
            return PlaceOutcome::unsupported();
        };
        return tree.place(registry, world, env, random, pos);
    }
    if kind == "minecraft:coral_claw" {
        let Some(claw) = super::coral::CoralClaw::parse(config) else {
            return PlaceOutcome::unsupported();
        };
        return claw.place(registry, world, env, random, pos);
    }
    // `SingleBlockPillarFeature`：柱子放完，在回退一格的位置递归放 `cap_feature`
    // （`PlacedFeature.place`，不查群系）。
    //
    // `SingleBlockPillarFeature`: after the pillar, place `cap_feature` one step back
    // (`PlacedFeature.place`, no biome check).
    if kind == "minecraft:single_block_pillar" {
        let Some(pillar) =
            super::single_block_pillar::SingleBlockPillarFeature::parse_with(config, &|id| {
                registry.state_provider(id)
            })
        else {
            return PlaceOutcome::unsupported();
        };
        let end = pillar.place(world, random, pos);
        let Some(cap) = config.get("cap_feature") else {
            return PlaceOutcome {
                supported: true,
                placed: true,
            };
        };
        let Some(child) = Child::parse(cap) else {
            return PlaceOutcome::unsupported();
        };
        let outcome = place_child(&child, registry, world, env, random, end);
        return PlaceOutcome {
            supported: outcome.supported,
            placed: true,
        };
    }
    // `NoOpFeature`：`MapCodec.unit`，`place` 恒返回 true、不取随机数、不写方块。
    //
    // `NoOpFeature`: a unit codec whose `place` returns true without drawing random or
    // writing blocks.
    if kind == "minecraft:no_op" {
        return PlaceOutcome {
            supported: true,
            placed: true,
        };
    }
    let parse_scope = mc_bamboo_core::scope_profile::scope("feature.parse_composition");
    let Some(comp) = Composition::parse(kind, config) else {
        return PlaceOutcome::unsupported();
    };
    drop(parse_scope);
    place_composition(&comp, registry, world, env, random, pos)
}

/// 官方各种组合类的 `place`：选子项（或依次全部）并递归。
///
/// Official composition `place`: pick (or iterate) children and recurse.
fn place_composition<'a>(
    comp: &Composition<'a>,
    registry: &'a Registry,
    world: &mut FeatureWorld<'_>,
    env: &mut PlacementEnv<'_>,
    random: &WorldgenRandom,
    pos: Pos,
) -> PlaceOutcome {
    match comp {
        Composition::RandomSelector { features, default } => {
            let mut selected = default;
            for (chance, child) in features {
                if random.next_float() < *chance {
                    selected = child;
                    break;
                }
            }
            place_child(selected, registry, world, env, random, pos)
        }
        Composition::WeightedRandomSelector { features } => {
            let total: i32 = features.iter().map(|(weight, _)| *weight).sum();
            if total == 0 {
                // `WeightedList.getRandom` 在 selector 为空时返回 empty，不消费随机数。
                // `WeightedList.getRandom` returns empty and consumes no random when total==0.
                return PlaceOutcome {
                    supported: true,
                    placed: false,
                };
            }
            let mut selection = random.next_int(total);
            for (weight, child) in features {
                selection -= *weight;
                if selection < 0 {
                    return place_child(child, registry, world, env, random, pos);
                }
            }
            PlaceOutcome {
                supported: true,
                placed: false,
            }
        }
        Composition::SimpleRandomSelector { features } => {
            if features.is_empty() {
                return PlaceOutcome::unsupported();
            }
            let index = random.next_int(features.len() as i32) as usize;
            place_child(&features[index], registry, world, env, random, pos)
        }
        Composition::RandomBooleanSelector {
            feature_true,
            feature_false,
        } => {
            let child = if random.next_boolean() {
                feature_true
            } else {
                feature_false
            };
            place_child(child, registry, world, env, random, pos)
        }
        Composition::Sequence { features } => {
            let mut total = PlaceOutcome {
                supported: true,
                placed: true,
            };
            for child in features {
                let outcome = place_child(child, registry, world, env, random, pos);
                total.supported &= outcome.supported;
                // 官方 `SequenceFeature` 在某个 `placer.place` 返回 false 时立即停止。
                // Official `SequenceFeature` stops when a `placer.place` returns false.
                if !outcome.placed {
                    total.placed = false;
                    break;
                }
            }
            total
        }
        // `OverlayFeature.place`：`placedAny |= placer.place(...)`，不短路。
        // `OverlayFeature.place`: `placedAny |= placer.place(...)`, no short-circuit.
        Composition::Overlay { features } => {
            let mut total = PlaceOutcome {
                supported: true,
                placed: false,
            };
            for child in features {
                let outcome = place_child(child, registry, world, env, random, pos);
                total.supported &= outcome.supported;
                total.placed |= outcome.placed;
            }
            total
        }
    }
}

pub(crate) fn place_child<'a>(
    child: &Child<'a>,
    registry: &'a Registry,
    world: &mut FeatureWorld<'_>,
    env: &mut PlacementEnv<'_>,
    random: &WorldgenRandom,
    pos: Pos,
) -> PlaceOutcome {
    let Some(resolved) = child.resolve(registry) else {
        return PlaceOutcome::unsupported();
    };
    // 官方 `PlacedFeature.place` 是 `placeWithBiomeCheck=false`，topFeature 为空。
    // Official `PlacedFeature.place` uses `placeWithBiomeCheck=false` (empty topFeature).
    let mut child_env = PlacementEnv {
        flat: env.flat,
        generation: env.generation,
        biome_at: &mut *env.biome_at,
        registry: env.registry,
        top_feature: None,
        region_random: env.region_random,
    };
    match resolved {
        Resolved::Entry(entry) => place_entry(registry, entry, world, &mut child_env, random, pos),
        Resolved::Inline(feature_value, placement) => place_placed(
            registry,
            feature_value,
            placement,
            world,
            &mut child_env,
            random,
            pos,
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 条目上的叶子配置每种模式只解析一次，世界生成和实时模式各放各的。
    /// An entry's leaf config is parsed once per mode, and world generation and
    /// live placement each keep their own.
    #[test]
    fn entry_leaves_are_parsed_once_per_mode() {
        let root: Value = serde_json::from_str(mc_bamboo_data::worldgen::WORLDGEN).unwrap();
        let registry = Registry::parse(root.as_object().unwrap()).unwrap();
        let entry = registry
            .placed(registry.placed_id("minecraft:ore_coal_upper").unwrap())
            .unwrap();
        let (kind, config) = resolve_feature(&registry, &entry.feature).unwrap();
        let lookup = |name: &str| registry.state_provider(name);
        let slot = LeafSlot::Entry(&entry.prepared.leaves);
        let parses = std::cell::Cell::new(0);
        let ore = |live: bool| {
            let leaf = slot.get_or_init(live, || {
                parses.set(parses.get() + 1);
                parse_leaf(&kind, config, &lookup)
            });
            assert!(matches!(leaf, Some(Leaf::Ore(_))));
        };
        ore(false);
        ore(false);
        assert_eq!(parses.get(), 1);
        // 实时模式那一格还是空的：它自己解析一次，不拿世界生成的那份。
        // The live slot is still empty: it parses once itself instead of taking
        // the world generation one.
        ore(true);
        ore(true);
        ore(false);
        assert_eq!(parses.get(), 2);
        let cell = std::cell::OnceCell::new();
        let local = LeafSlot::Local(&cell);
        assert!(local.get_or_init(false, || None).is_none());
        assert!(
            local
                .get_or_init(true, || parse_leaf(&kind, config, &lookup))
                .is_none()
        );
    }

    #[test]
    fn parses_every_step_nine_composition_feature() {
        let root: Value = serde_json::from_str(mc_bamboo_data::worldgen::WORLDGEN).unwrap();
        let registry = Registry::parse(root.as_object().unwrap()).unwrap();
        let mut count = 0;
        for &id in &registry.steps()[9] {
            let placed = registry.placed(id).unwrap();
            let Some((kind, config)) = resolve_feature(&registry, &placed.feature) else {
                continue;
            };
            let is_composition = matches!(
                kind.as_str(),
                "minecraft:random_selector"
                    | "minecraft:weighted_random_selector"
                    | "minecraft:simple_random_selector"
                    | "minecraft:random_boolean_selector"
                    | "minecraft:sequence"
            );
            if is_composition {
                assert!(
                    Composition::parse(&kind, config).is_some(),
                    "{}",
                    placed.name
                );
                count += 1;
            }
        }
        assert!(count > 0);
    }
}
