//! `TreeFeature` 的配置（26.3 的 `TreeFeature` 是 record，字段直接展开在 feature
//! 对象上）。任何一处用到还没移植的东西，[`TreeConfig::parse`] 就返回 `None`，让分发
//! 把整个 placed feature 标成 unsupported。
//!
//! The `TreeFeature` config (26.3 `TreeFeature` is a record whose fields are inlined on
//! the feature object). [`TreeConfig::parse`] returns `None` as soon as anything unported
//! is used, so the placed feature stays unsupported.

use serde_json::Value;

use crate::feature::state_provider::StateProvider;

use super::{decorator::Decorator, foliage::FoliagePlacer, root::RootPlacer, trunk::TrunkPlacer};

/// 一棵树的全部已解析配置。
///
/// The full parsed config of one tree.
pub struct TreeConfig {
    pub trunk: TrunkPlacer,
    pub foliage: FoliagePlacer,
    pub root: Option<RootPlacer>,
    pub trunk_provider: StateProvider,
    pub foliage_provider: StateProvider,
    pub below_trunk: StateProvider,
    pub size: FeatureSize,
    pub decorators: Vec<Decorator>,
    pub ignore_vines: bool,
}

impl TreeConfig {
    /// 用共享注册表解析树木配置。
    ///
    /// Parse the tree configuration with the shared registry.
    pub fn parse(config: &Value) -> Option<Self> {
        Self::parse_with(config, &super::shared_provider)
    }

    /// 按当前世界的注册表解析方块状态提供器。
    ///
    /// Resolve block state providers against the current world's registry.
    pub(super) fn parse_with<'a>(
        config: &Value,
        lookup: &dyn Fn(&str) -> Option<&'a Value>,
    ) -> Option<Self> {
        let object = config.as_object()?;
        if object.get("type").and_then(Value::as_str) != Some("minecraft:tree") {
            return None;
        }
        let root = match object.get("root_placer") {
            Some(root) => Some(RootPlacer::parse_with(root, lookup)?),
            None => None,
        };
        let decorators = object
            .get("decorators")?
            .as_array()?
            .iter()
            .map(|entry| Decorator::parse_with(entry, lookup))
            .collect::<Option<Vec<_>>>()?;
        Some(Self {
            trunk: TrunkPlacer::parse(object.get("trunk_placer")?)?,
            foliage: FoliagePlacer::parse(object.get("foliage_placer")?)?,
            root,
            trunk_provider: StateProvider::parse_with(object.get("trunk_provider")?, lookup)?,
            foliage_provider: StateProvider::parse_with(object.get("foliage_provider")?, lookup)?,
            below_trunk: StateProvider::parse_with(object.get("below_trunk_provider")?, lookup)?,
            size: FeatureSize::parse(object.get("minimum_size")?)?,
            decorators,
            ignore_vines: object
                .get("ignore_vines")
                .and_then(Value::as_bool)
                .unwrap_or(false),
        })
    }
}

/// `FeatureSize`：`two_layers_feature_size` 和 `three_layers_feature_size`。
///
/// `FeatureSize`: `two_layers_feature_size` and `three_layers_feature_size`.
pub struct FeatureSize {
    pub min_clipped_height: Option<i32>,
    limit: i32,
    lower_size: i32,
    upper_size: i32,
    /// 只有三层的有：`(upper_limit, middle_size)`。
    ///
    /// Three-layer sizes only: `(upper_limit, middle_size)`.
    middle: Option<(i32, i32)>,
}

impl FeatureSize {
    fn parse(value: &Value) -> Option<Self> {
        let size = value.as_object()?;
        let field = |name: &str, default: i32| -> i32 {
            size.get(name)
                .and_then(Value::as_i64)
                .map_or(default, |n| n as i32)
        };
        let middle = match size.get("type")?.as_str()? {
            "minecraft:two_layers_feature_size" => None,
            "minecraft:three_layers_feature_size" => {
                Some((field("upper_limit", 1), field("middle_size", 1)))
            }
            _ => return None,
        };
        Some(Self {
            min_clipped_height: size
                .get("min_clipped_height")
                .and_then(Value::as_i64)
                .map(|n| n as i32),
            limit: field("limit", 1),
            lower_size: field("lower_size", 0),
            upper_size: field("upper_size", 1),
            middle,
        })
    }

    /// 官方 `getSizeAtHeight(treeHeight, yo)`。
    ///
    /// Official `getSizeAtHeight(treeHeight, yo)`.
    pub fn size_at_height(&self, tree_height: i32, yo: i32) -> i32 {
        if yo < self.limit {
            return self.lower_size;
        }
        match self.middle {
            Some((upper_limit, middle_size)) if yo < tree_height - upper_limit => middle_size,
            _ => self.upper_size,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_plain_trees_and_the_pale_moss_decorator() {
        let root: Value = serde_json::from_str(mc_bamboo_data::worldgen::WORLDGEN).unwrap();
        let features = root["feature"].as_object().unwrap();
        // 没有树根的树都能解析。
        // Trees without roots parse.
        for name in ["minecraft:oak", "minecraft:fancy_oak", "minecraft:acacia"] {
            assert!(TreeConfig::parse(&features[name]).is_some(), "{name}");
        }
        // 带装饰器、带树根的也能解析。
        // Decorated and rooted trees parse too.
        assert!(TreeConfig::parse(&features["minecraft:swamp_oak"]).is_some());
        assert!(TreeConfig::parse(&features["minecraft:mangrove"]).is_some());
        // pale_oak 带 pale_moss 装饰器，递归放 pale_moss_patch 的路径已移植。
        // pale_oak has the pale_moss decorator, whose recursive patch is ported.
        assert!(TreeConfig::parse(&features["minecraft:pale_oak"]).is_some());
    }

    #[test]
    fn tree_providers_use_the_supplied_registry_including_vanilla_keys() {
        use crate::feature::dispatch::parse_leaf;
        use mc_bamboo_data::blocks::CLAY;
        use serde_json::json;

        let registry = crate::Worldgen::shared().unwrap().features();
        let feature = |name| {
            &registry
                .feature(registry.feature_id(name).unwrap())
                .unwrap()
                .config
        };
        let clay = json!({"id":"minecraft:clay"});
        let lookup = |name: &str| match name {
            "test:provider"
            | "minecraft:soil_beneath_tree"
            | "minecraft:podzol_beneath_tree"
            | "minecraft:mangrove_propagule" => Some(&clay),
            _ => None,
        };
        let spruce = TreeConfig::parse_with(feature("minecraft:mega_spruce"), &lookup).unwrap();
        assert_eq!(spruce.below_trunk.possible_states(), [CLAY]);
        let Decorator::AlterGround { provider } = &spruce.decorators[0] else {
            panic!()
        };
        assert_eq!(provider.possible_states(), [CLAY]);
        let mut tree = feature("minecraft:mangrove").clone();
        for path in [
            "/trunk_provider",
            "/foliage_provider",
            "/root_placer/root_provider",
            "/root_placer/above_root_placement/above_root_provider",
            "/root_placer/mangrove_root_placement/muddy_roots_provider",
        ] {
            *tree.pointer_mut(path).unwrap() = json!("test:provider");
        }
        let parsed = TreeConfig::parse_with(&tree, &lookup).unwrap();
        assert_eq!(parsed.trunk_provider.possible_states(), [CLAY]);
        assert_eq!(parsed.foliage_provider.possible_states(), [CLAY]);
        let Decorator::AttachedToLeaves { provider, .. } = &parsed.decorators[1] else {
            panic!()
        };
        assert_eq!(provider.possible_states(), [CLAY]);
        assert!(parse_leaf("minecraft:tree", &tree, &lookup).is_some());
        let mut tree = tree.clone();
        tree["root_placer"]["root_provider"] = json!("test:missing");
        assert!(parse_leaf("minecraft:tree", &tree, &lookup).is_none());

        let mut fallen = feature("minecraft:fallen_birch_tree").clone();
        fallen["trunk_provider"] = json!("test:provider");
        fallen["log_decorators"][0]["block_provider"] = json!("test:provider");
        assert!(parse_leaf("minecraft:fallen_tree", &fallen, &lookup).is_some());
        let mut fallen = fallen.clone();
        fallen["log_decorators"][0]["block_provider"] = json!("test:missing");
        assert!(parse_leaf("minecraft:fallen_tree", &fallen, &lookup).is_none());
    }

    #[test]
    fn three_layer_size_uses_the_middle_band() {
        let size = FeatureSize {
            min_clipped_height: None,
            limit: 1,
            lower_size: 0,
            upper_size: 2,
            middle: Some((1, 1)),
        };
        assert_eq!(size.size_at_height(6, 0), 0);
        assert_eq!(size.size_at_height(6, 3), 1);
        assert_eq!(size.size_at_height(6, 5), 2);
    }
}
