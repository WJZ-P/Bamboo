//! 数据包里的战利品族（战利品表、谓词、物品修饰器、上下文整数 / 浮点提供器、槽位来源）：
//! 后台加载线程读出各张表在数据包这一层的原文，交给这一代自己的 `mc_bamboo_loot::LootData`。
//!
//! The loot family in data packs (loot tables, predicates, item modifiers, context int /
//! float providers and slot sources): the background loader reads the data pack layer of
//! each registry and hands it to the generation's own `mc_bamboo_loot::LootData`.

use std::{collections::HashSet, sync::Arc};

use mc_bamboo_data::tag_snapshot::TagSnapshot;
use mc_bamboo_datapack::ResourceManager;
use mc_bamboo_loot::{
    LootData,
    data::{Kind, Layers},
};

/// 一张表在数据包这一层的内容：每个名字最上面那个包的文件（官方 `listResources`），
/// 以及被过滤器屏蔽、又没有包重新提供的内置条目。没有包碰这张表时不读任何文件。
///
/// The data pack layer of one registry: the topmost pack's file for every name (official
/// `listResources`) plus the built-in elements a filter hides and no pack provides again.
/// Nothing is read when no pack touches the registry.
fn read(resources: &ResourceManager, kind: Kind, layers: &mut Layers) -> std::io::Result<()> {
    let directory = kind.directory();
    if resources.unchanged(directory, ".json", false) {
        return Ok(());
    }
    let layer = layers.layer_mut(kind);
    let mut present = HashSet::new();
    for resource in resources.list(directory, ".json") {
        let id = resource.id(directory, ".json");
        if !resource.is_builtin() {
            // 不是 UTF-8 的文件照样放进去：解析时报错，整个候选作废（官方同样）。
            // A file that is not UTF-8 goes in all the same: parsing fails and voids the
            // whole candidate, as on the official server.
            layer.insert(id.clone(), String::from_utf8_lossy(&resource.read()?));
        }
        present.insert(id);
    }
    for name in LootData::built_in().names(kind) {
        if !present.contains(&name) {
            layer.remove(name);
        }
    }
    Ok(())
}

/// 这一代的战利品族。六张表和标签都没变时沿用上一代的那一份（连同它解析好的缓存）；
/// 都是内置的就用进程里共用的那一份。数据包的条目照官方校验，不过关时整个候选作废。
///
/// The loot family of this generation. When neither the six registries nor the tags
/// changed, the previous generation's value is kept along with its parse cache; all
/// built-in means the value the process shares. Pack elements are validated as the
/// official loader does, and a failure voids the whole candidate.
pub(crate) fn build(
    resources: &ResourceManager,
    tags: &Arc<TagSnapshot>,
    server_tags: &super::reloadable_tags::ReloadableTags,
    previous: Option<&Arc<LootData>>,
) -> std::io::Result<Arc<LootData>> {
    let mut layers = Layers::default();
    for kind in Kind::ALL {
        read(resources, kind, &mut layers)?;
        // 这张表自己的标签（`tags/<表>`）：条目里的 `#标签` 在解析时按它展开。
        // The registry's own tags (`tags/<registry>`): a `#tag` inside an element expands
        // through them while parsing.
        if let Some(group) = server_tags.group(kind.directory()) {
            layers.set_tags(kind, group.clone());
        }
    }
    if let Some(previous) = previous.filter(|data| data.same_inputs(tags, &layers)) {
        return Ok(Arc::clone(previous));
    }
    if LootData::built_in().same_inputs(tags, &layers) {
        return Ok(Arc::clone(LootData::built_in()));
    }
    let data = LootData::new(Arc::clone(tags), layers);
    data.validate()
        .map_err(|error| std::io::Error::new(std::io::ErrorKind::InvalidData, error))?;
    Ok(Arc::new(data))
}
