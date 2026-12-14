//! 从本代有效的配方文件和标签构建配方表。
//! Build recipes from the effective files and tag bindings of a generation.

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use bumpalo_herd::{Herd, Member};
use mc_bamboo_data::recipe::{PotionContentsFilter, PotionEffectFilter, PotionFilter};
use mc_bamboo_data::{
    BookCategory, CookingKind, FireworkShape, Ingredient, PotionIngredient, Recipe, RecipeKind,
    Stack, tag_set::registry_entry_ids, tag_snapshot::TagSnapshot,
};
use mc_bamboo_protocol::components::{archive::stack::decode_patch, cursor::parse_identifier};
use serde_json::Value;

use crate::{RecipeDisplays, RecipeManager};

self_cell::self_cell!(
    struct RecipeStorage {
        owner: Herd,
        #[covariant]
        dependent: RecipeManager,
    }
);

/// 被选包栈选中的单个配方文件。
/// A single winning recipe file from the selected pack stack.
#[derive(Debug, PartialEq, Eq)]
pub struct RecipeFile {
    /// 注册表键。
    /// The registry key.
    pub id: String,
    /// 来源包。
    /// The source pack.
    pub pack: String,
    /// 保留 JSON 对象的键序。烟花之星按形状的声明顺序选择原料。
    /// Preserve JSON member order, including firework star shape priority.
    pub contents: Vec<u8>,
}

/// 后台建成的配方和网络显示，所有借用都受本代约束。
/// Recipe definitions and displays built in the background and owned by this generation.
pub struct RecipeRegistry {
    storage: RecipeStorage,
    displays: RecipeDisplays,
    dependencies: BTreeSet<(String, String)>,
}

impl RecipeRegistry {
    /// 输入顺序是注册表的顺序。任一无效条目使整次候选加载失败。
    /// Input order is registry order. Any invalid entry fails the candidate.
    pub fn load(files: &[RecipeFile], tags: &TagSnapshot) -> Result<Self, String> {
        let dependencies = RefCell::new(BTreeSet::new());
        let storage = RecipeStorage::try_new(Herd::new(), |herd| {
            let loader = Decoder {
                arena: herd.get(),
                dependencies: &dependencies,
                tags,
                items: registry_entry_ids("minecraft:item").expect("built-in items"),
                potions: registry_entry_ids("minecraft:potion").expect("built-in potions"),
            };
            let recipes = files
                .iter()
                .map(|file| {
                    serde_json::from_slice(&file.contents)
                        .map_err(|err| err.to_string())
                        .and_then(|json| loader.recipe(&file.id, &json))
                        .map_err(|err| format!("recipe {} in {}: {err}", file.id, file.pack))
                })
                .collect::<Result<Vec<_>, _>>()?;
            Ok::<_, String>(RecipeManager::from_recipes(
                loader.arena.alloc_slice_copy(&recipes),
            ))
        })?;
        let displays = RecipeDisplays::build(storage.borrow_dependent());
        Ok(Self {
            storage,
            displays,
            dependencies: dependencies.into_inner(),
        })
    }

    /// 此表引用的标签在两份快照中的绑定是否相同。
    /// Whether the tags this registry references agree in two snapshots.
    pub fn same_bindings(&self, a: &TagSnapshot, b: &TagSnapshot) -> bool {
        self.dependencies
            .iter()
            .all(|(registry, name)| a.find(registry, name) == b.find(registry, name))
    }

    /// 代内的名字及匹配索引。
    /// The name and match indices in this generation.
    pub fn manager(&self) -> &RecipeManager<'_> {
        self.storage.borrow_dependent()
    }

    /// 这一代编号的配方书显示。
    /// The recipe book displays numbered in this generation.
    pub fn displays(&self) -> &RecipeDisplays {
        &self.displays
    }
}

struct Decoder<'a, 't> {
    arena: Member<'a>,
    tags: &'t TagSnapshot,
    dependencies: &'t RefCell<BTreeSet<(String, String)>>,
    items: HashMap<String, i32>,
    potions: HashMap<String, i32>,
}

type Decoded<T> = Result<T, String>;

fn text(v: &Value) -> Decoded<&str> {
    v.as_str()
        .ok_or_else(|| format!("expected a string, got {v}"))
}

fn integer(v: &Value) -> Decoded<i32> {
    v.as_i64()
        .and_then(|n| i32::try_from(n).ok())
        .ok_or_else(|| format!("expected an integer, got {v}"))
}

fn field<'a>(v: &'a Value, key: &str) -> Decoded<&'a Value> {
    v.get(key).ok_or_else(|| format!("missing field {key}"))
}

fn ident(v: &str) -> Decoded<String> {
    parse_identifier(v).map_err(|_| format!("invalid identifier {v}"))
}

fn bounded(v: Option<&Value>, default: (i32, i32), lo: i32, hi: i32) -> Decoded<(i32, i32)> {
    let Some(v) = v else { return Ok(default) };
    let range = if let Some(obj) = v.as_object() {
        (
            obj.get("min").map(integer).transpose()?.unwrap_or(lo),
            obj.get("max").map(integer).transpose()?.unwrap_or(hi),
        )
    } else {
        let n = integer(v)?;
        (n, n)
    };
    if range.0 < lo || range.1 > hi || range.0 > range.1 {
        return Err(format!("invalid bounds {v}"));
    }
    Ok(range)
}

fn effect_bounds(v: Option<&Value>) -> Decoded<(i32, i32)> {
    bounded(v, (i32::MIN, i32::MAX), i32::MIN, i32::MAX)
}

impl<'a> Decoder<'a, '_> {
    fn lookup(&self, value: &Value, registry: &str, ids: &HashMap<String, i32>) -> Decoded<i32> {
        let name = ident(text(value)?)?;
        ids.get(&name)
            .copied()
            .ok_or_else(|| format!("unknown {registry} {name}"))
    }

    fn holders(
        &self,
        value: &Value,
        registry: &str,
        ids: &HashMap<String, i32>,
    ) -> Decoded<(Option<&'a str>, &'a [i32])> {
        if let Some(tag) = value.as_str().and_then(|s| s.strip_prefix('#')) {
            let tag = ident(tag)?;
            self.dependencies
                .borrow_mut()
                .insert((registry.to_owned(), tag.clone()));
            let members = self
                .tags
                .find(registry, &tag)
                .ok_or_else(|| format!("unbound {registry} tag {tag}"))?;
            return Ok((
                Some(self.arena.alloc_str(&tag)),
                self.arena.alloc_slice_copy(members),
            ));
        }
        let members = value
            .as_array()
            .map(Vec::as_slice)
            .unwrap_or_else(|| std::slice::from_ref(value));
        let values = members
            .iter()
            .map(|v| self.lookup(v, registry, ids))
            .collect::<Decoded<Vec<_>>>()?;
        Ok((None, self.arena.alloc_slice_copy(&values)))
    }

    fn ingredient(&self, v: &Value) -> Decoded<Ingredient<'a>> {
        let (tag, order) = self.holders(v, "minecraft:item", &self.items)?;
        if tag.is_none() && (order.is_empty() || order.contains(&0)) {
            return Err(format!("invalid ingredient {v}"));
        }
        let mut sorted = order.to_vec();
        sorted.sort_unstable();
        sorted.dedup();
        Ok(Ingredient {
            tag,
            items: self.arena.alloc_slice_copy(&sorted),
            order,
        })
    }

    fn patch(&self, v: Option<&Value>) -> Decoded<&'a [u8]> {
        let Some(v) = v else {
            return Ok(&[0, 0]);
        };
        let tag = mc_bamboo_nbt::json::json_to_tag(v);
        let patch = decode_patch(&tag, 0).map_err(|e| e.to_string())?;
        let mut bytes = Vec::new();
        patch.write(&mut bytes);
        Ok(self.arena.alloc_slice_copy(&bytes))
    }

    fn template(&self, v: &Value) -> Decoded<(Option<i32>, i32, &'a [u8])> {
        if !v.is_object() {
            return Err(format!("invalid result {v}"));
        }
        let id = v
            .get("id")
            .map(|id| self.lookup(id, "item", &self.items))
            .transpose()?;
        let count = v.get("count").map(integer).transpose()?.unwrap_or(1);
        if !(1..=99).contains(&count) || id == Some(0) {
            return Err(format!("invalid result {v}"));
        }
        Ok((id, count, self.patch(v.get("components"))?))
    }

    fn stack(&self, v: &Value) -> Decoded<Stack<'a>> {
        let (id, count, components) = self.template(v)?;
        Ok(Stack {
            item: id.ok_or("missing result item")?,
            count,
            components,
        })
    }

    fn potion(&self, v: &Value) -> Decoded<PotionIngredient<'a>> {
        let item = self.ingredient(field(v, "item")?)?;
        let potions = match v.get("potion_contents") {
            None => PotionFilter::Any,
            Some(v) => self.potion_filter(v)?,
        };
        Ok(PotionIngredient { item, potions })
    }

    fn potion_filter(&self, v: &Value) -> Decoded<PotionFilter<'a>> {
        let obj = v.as_object().ok_or("invalid potion predicate")?;
        let potions = obj
            .get("potions")
            .map(|v| {
                let mut ids = self
                    .holders(v, "minecraft:potion", &self.potions)?
                    .1
                    .to_vec();
                ids.sort_unstable();
                ids.dedup();
                Ok::<&[i32], String>(self.arena.alloc_slice_copy(&ids))
            })
            .transpose()?;
        if let Some(ids) = potions
            && obj.get("effects").is_none()
        {
            return Ok(PotionFilter::Potions(ids));
        }
        let effects = obj
            .get("effects")
            .map(|v| v.as_object().ok_or("invalid effects predicate"))
            .transpose()?;
        let array = |name| match effects.and_then(|o| o.get(name)) {
            None => Ok(&[][..]),
            Some(v) => v
                .as_array()
                .map(Vec::as_slice)
                .ok_or("expected an array of effect predicates"),
        };
        let contains = array("contains")?
            .iter()
            .map(|v| self.effect_filter(v))
            .collect::<Decoded<Vec<_>>>()?;
        let counts = array("count")?
            .iter()
            .map(|v| {
                Ok((
                    self.effect_filter(field(v, "test")?)?,
                    effect_bounds(Some(field(v, "count")?))?,
                ))
            })
            .collect::<Decoded<Vec<_>>>()?;
        Ok(PotionFilter::Contents(self.arena.alloc(
            PotionContentsFilter {
                potions,
                contains: self.arena.alloc_slice_copy(&contains),
                counts: self.arena.alloc_slice_copy(&counts),
                size: effect_bounds(effects.and_then(|o| o.get("size")))?,
            },
        )))
    }

    fn effect_filter(&self, v: &Value) -> Decoded<&'a [PotionEffectFilter]> {
        let mut filters = Vec::new();
        for (name, fields) in v.as_object().ok_or("invalid effect predicate")? {
            let name = ident(name)?;
            let effect = mc_bamboo_data::registries::mob_effect::NAMES
                .iter()
                .position(|id| *id == name)
                .ok_or_else(|| format!("unknown effect {name}"))? as i32;
            let fields = fields
                .as_object()
                .ok_or("invalid effect instance predicate")?;
            let flag = |name| {
                fields
                    .get(name)
                    .map(|v| v.as_bool().ok_or("invalid effect flag"))
                    .transpose()
            };
            filters.push(PotionEffectFilter {
                effect,
                amplifier: effect_bounds(fields.get("amplifier"))?,
                duration: effect_bounds(fields.get("duration"))?,
                ambient: flag("ambient")?,
                visible: flag("visible")?,
            });
        }
        Ok(self.arena.alloc_slice_copy(&filters))
    }

    fn shaped(&self, v: &Value) -> Decoded<RecipeKind<'a>> {
        let mut keys = BTreeMap::new();
        for (name, value) in field(v, "key")?.as_object().ok_or("invalid key")? {
            let mut chars = name.encode_utf16();
            let symbol = chars.next().ok_or("empty symbol")?;
            if symbol == 32 || chars.next().is_some() {
                return Err(format!("invalid symbol {name}"));
            }
            keys.insert(symbol, self.ingredient(value)?);
        }
        let rows = field(v, "pattern")?
            .as_array()
            .ok_or("expected pattern rows")?
            .iter()
            .map(|row| Ok(text(row)?.encode_utf16().collect::<Vec<_>>()))
            .collect::<Decoded<Vec<_>>>()?;
        let w = rows.first().map_or(0, Vec::len);
        if !(1..=3).contains(&rows.len())
            || !(1..=3).contains(&w)
            || rows.iter().any(|r| r.len() != w)
        {
            return Err("invalid shaped recipe dimensions".into());
        }
        let mut used = HashSet::new();
        let mut left = w;
        let mut right = 0;
        let mut top = rows.len();
        let mut bottom = 0;
        for (y, row) in rows.iter().enumerate() {
            for (x, &symbol) in row.iter().enumerate().filter(|(_, s)| **s != 32) {
                if !keys.contains_key(&symbol) {
                    return Err(format!("unbound pattern symbol {symbol}"));
                }
                used.insert(symbol);
                top = top.min(y);
                bottom = bottom.max(y + 1);
                left = left.min(x);
                right = right.max(x + 1);
            }
        }
        if used.is_empty() || used.len() != keys.len() {
            return Err("empty pattern or unused pattern key".into());
        }
        let cells = rows[top..bottom]
            .iter()
            .flat_map(|row| row[left..right].iter().map(|s| keys.get(s).copied()))
            .collect::<Vec<_>>();
        Ok(RecipeKind::Shaped {
            width: (right - left) as u8,
            height: (bottom - top) as u8,
            pattern: self.arena.alloc_slice_copy(&cells),
            result: self.stack(field(v, "result")?)?,
        })
    }

    fn recipe(&self, id: &str, v: &Value) -> Decoded<Recipe<'a>> {
        let serializer = ident(text(field(v, "type")?)?)?;
        let key = serializer
            .strip_prefix("minecraft:")
            .ok_or_else(|| format!("unknown recipe serializer {serializer}"))?;
        let i = |key| self.ingredient(field(v, key)?);
        let optional = |key| v.get(key).map(|v| self.ingredient(v)).transpose();
        let result = || self.stack(field(v, "result")?);
        let kind = match key {
            "crafting_shaped" => self.shaped(v)?,
            "crafting_shapeless" => {
                let inputs = field(v, "ingredients")?
                    .as_array()
                    .ok_or("invalid ingredients")?;
                if !(1..=9).contains(&inputs.len()) {
                    return Err("shapeless recipe requires 1 to 9 ingredients".into());
                }
                let ingredients = inputs
                    .iter()
                    .map(|v| self.ingredient(v))
                    .collect::<Decoded<Vec<_>>>()?;
                RecipeKind::Shapeless {
                    ingredients: self.arena.alloc_slice_copy(&ingredients),
                    result: result()?,
                }
            }
            "crafting_transmute" => {
                let (result_item, result_count, result_components) =
                    self.template(field(v, "result")?)?;
                let (min_material, max_material) = bounded(v.get("material_count"), (1, 1), 1, 8)?;
                let add_material_count = v
                    .get("add_material_count_to_result")
                    .map(|v| v.as_bool().ok_or("invalid add_material_count_to_result"))
                    .transpose()?
                    .unwrap_or(false);
                RecipeKind::Transmute {
                    input: i("input")?,
                    material: i("material")?,
                    min_material,
                    max_material,
                    result_item,
                    result_count,
                    result_components,
                    add_material_count,
                }
            }
            "crafting_dye" => RecipeKind::Dye {
                target: i("target")?,
                dye: i("dye")?,
                result: result()?,
            },
            "crafting_imbue" => RecipeKind::Imbue {
                source: i("source")?,
                material: i("material")?,
                result: result()?,
            },
            "smelting" | "blasting" | "smoking" | "campfire_cooking" => {
                let kind = match key {
                    "smelting" => CookingKind::Smelting,
                    "blasting" => CookingKind::Blasting,
                    "smoking" => CookingKind::Smoking,
                    _ => CookingKind::Campfire,
                };
                let time = integer(field(v, "cookingtime")?)?;
                let experience = v
                    .get("experience")
                    .map(|v| v.as_f64().ok_or("invalid experience"))
                    .transpose()?
                    .unwrap_or(0.) as f32;
                RecipeKind::Cooking {
                    kind,
                    ingredient: i("ingredient")?,
                    result: result()?,
                    experience,
                    time,
                }
            }
            "stonecutting" => RecipeKind::Stonecutting {
                ingredient: i("ingredient")?,
                result: result()?,
            },
            "smithing_transform" => RecipeKind::SmithingTransform {
                template: optional("template")?,
                base: i("base")?,
                addition: optional("addition")?,
                result: result()?,
            },
            "smithing_trim" => {
                let pattern = ident(text(field(v, "pattern")?)?)?;
                // 按当前世界的盔甲纹饰表校验：包加的图案也能用。
                // Checked against the bound world's trim patterns, so pack patterns work too.
                if mc_bamboo_data::keyed::id(mc_bamboo_data::keyed::TRIM_PATTERN, &pattern)
                    .is_none()
                {
                    return Err(format!("unknown trim pattern {pattern}"));
                }
                RecipeKind::SmithingTrim {
                    template: i("template")?,
                    base: i("base")?,
                    addition: i("addition")?,
                    pattern: self.arena.alloc_str(&pattern),
                }
            }
            "brewing" => RecipeKind::Brewing {
                input: self.potion(field(v, "input")?)?,
                reagent: self.potion(field(v, "reagent")?)?,
                result: self.stack(field(v, "output")?)?,
            },
            "crafting_special_firework_rocket" => RecipeKind::FireworkRocket {
                shell: i("shell")?,
                fuel: i("fuel")?,
                star: i("star")?,
                result: result()?,
            },
            "crafting_special_firework_star" => {
                let map = field(v, "shapes")?
                    .as_object()
                    .ok_or("invalid firework shapes")?;
                let mut shapes = Vec::new();
                for (name, value) in map {
                    let shape = match name.as_str() {
                        "small_ball" => FireworkShape::SmallBall,
                        "large_ball" => FireworkShape::LargeBall,
                        "star" => FireworkShape::Star,
                        "creeper" => FireworkShape::Creeper,
                        "burst" => FireworkShape::Burst,
                        _ => return Err(format!("unknown firework shape {name}")),
                    };
                    shapes.push((shape, self.ingredient(value)?));
                }
                RecipeKind::FireworkStar {
                    shapes: self.arena.alloc_slice_copy(&shapes),
                    trail: i("trail")?,
                    twinkle: i("twinkle")?,
                    fuel: i("fuel")?,
                    dye: i("dye")?,
                    result: result()?,
                }
            }
            "crafting_special_firework_star_fade" => RecipeKind::FireworkStarFade {
                target: i("target")?,
                dye: i("dye")?,
                result: result()?,
            },
            "crafting_special_mapextending" => {
                let (result_item, result_count, result_components) =
                    self.template(field(v, "result")?)?;
                RecipeKind::MapExtending {
                    map: i("map")?,
                    material: i("material")?,
                    result_item,
                    result_count,
                    result_components,
                }
            }
            "crafting_special_bannerduplicate" => RecipeKind::BannerDuplicate {
                banner: i("banner")?,
                result: result()?,
            },
            "crafting_special_bookcloning" => {
                let (min_generation, max_generation) =
                    bounded(v.get("allowed_generations"), (0, 1), 0, 2)?;
                RecipeKind::BookCloning {
                    source: i("source")?,
                    material: i("material")?,
                    min_generation,
                    max_generation,
                    result: result()?,
                }
            }
            "crafting_special_shielddecoration" => RecipeKind::ShieldDecoration {
                banner: i("banner")?,
                target: i("target")?,
                result: result()?,
            },
            "crafting_special_repairitem" => RecipeKind::RepairItem,
            "crafting_decorated_pot" => RecipeKind::DecoratedPot {
                back: i("back")?,
                left: i("left")?,
                right: i("right")?,
                front: i("front")?,
                result: result()?,
            },
            _ => return Err(format!("unknown recipe serializer {serializer}")),
        };
        let category_name = v.get("category").map(text).transpose()?.unwrap_or("misc");
        use BookCategory as C;
        let category = match kind {
            RecipeKind::Cooking { kind, .. } => match (kind, category_name) {
                (CookingKind::Smelting, "food") => C::FurnaceFood,
                (CookingKind::Smelting, "blocks") => C::FurnaceBlocks,
                (CookingKind::Smelting, "misc") => C::FurnaceMisc,
                (CookingKind::Blasting, "blocks") => C::BlastFurnaceBlocks,
                (CookingKind::Blasting, "misc" | "food") => C::BlastFurnaceMisc,
                (CookingKind::Smoking, "blocks" | "misc" | "food") => C::SmokerFood,
                (CookingKind::Campfire, "blocks" | "misc" | "food") => C::Campfire,
                _ => return Err(format!("unknown cooking category {category_name}")),
            },
            RecipeKind::Stonecutting { .. } => C::Stonecutter,
            RecipeKind::SmithingTransform { .. } | RecipeKind::SmithingTrim { .. } => C::Smithing,
            _ if !kind.is_learnable() => C::CraftingMisc,
            _ => match category_name {
                "misc" => C::CraftingMisc,
                "building" => C::CraftingBuildingBlocks,
                "redstone" => C::CraftingRedstone,
                "equipment" => C::CraftingEquipment,
                _ => return Err(format!("unknown crafting category {category_name}")),
            },
        };
        let group = if kind.is_learnable() {
            self.arena
                .alloc_str(v.get("group").map(text).transpose()?.unwrap_or("")) as &str
        } else {
            ""
        };
        let notification = kind.is_learnable()
            && v.get("show_notification")
                .map(|v| v.as_bool().ok_or("invalid show_notification"))
                .transpose()?
                .unwrap_or(true);
        Ok(Recipe {
            id: self.arena.alloc_str(id),
            group,
            category,
            notification,
            kind,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn brewing_contents_can_match_base_and_custom_effects_together() {
        use crate::{BrewingInput, RecipeInput, potion_id};
        use mc_bamboo_data::items;
        use mc_bamboo_protocol::item::ItemStack;
        use serde_json::json;
        let files: Vec<_> = [
            ("empty", json!({})),
            ("both", json!({"effects":{
                "contains":[{"minecraft:speed":{"duration":3600,"ambient":false}}],
                "count":[{"test":{"minecraft:poison":{"amplifier":{"min":2},"visible":false}},"count":1}],
                "size":2
            }})),
        ].into_iter().map(|(name, predicate)| RecipeFile {
            id:format!("probe:{name}"), pack:"probe".into(), contents:json!({"type":"minecraft:brewing",
                "input":{"item":"minecraft:stick","potion_contents":predicate},
                "reagent":{"item":"minecraft:redstone"}, "output":{"id":"minecraft:diamond"}
            }).to_string().into_bytes(),
        }).collect();
        let loaded = RecipeRegistry::load(&files, &TagSnapshot::default()).unwrap();
        let matches = |components: Value, key| {
            let mut stack = ItemStack::new(items::STICK, 1);
            (stack.added, stack.removed) =
                decode_patch(&mc_bamboo_nbt::json::json_to_tag(&components), 0)
                    .unwrap()
                    .to_opaque();
            let potion = potion_id(&stack);
            BrewingInput::new(stack, potion, ItemStack::new(items::REDSTONE, 1), None)
                .matches(loaded.manager().recipe(key).unwrap())
        };
        assert!(!matches(json!({}), "probe:empty"));
        assert!(matches(
            json!({"minecraft:potion_contents":{}}),
            "probe:empty"
        ));
        assert!(!matches(
            json!({"minecraft:potion_contents":{"potion":"minecraft:swiftness"}}),
            "probe:both"
        ));
        assert!(matches(
            json!({"minecraft:potion_contents":{"potion":"minecraft:swiftness","custom_effects":[
                {"id":"minecraft:poison","amplifier":2,"duration":80,"show_particles":false}
            ]}}),
            "probe:both"
        ));
    }

    #[test]
    fn core_files_decode_to_the_exported_recipes_and_displays() {
        let files: Vec<_> = mc_bamboo_data::PACK_FILES
            .iter()
            .filter_map(|(name, text)| {
                let (ns, path) = name.split_once("/recipe/")?;
                Some(RecipeFile {
                    id: format!("{ns}:{}", path.strip_suffix(".json")?),
                    pack: "vanilla".into(),
                    contents: text.as_bytes().to_vec(),
                })
            })
            .collect();
        let loaded = RecipeRegistry::load(&files, &TagSnapshot::default()).unwrap();
        let expected = RecipeManager::global();
        assert_eq!(loaded.manager().all().len(), expected.all().len());
        for (a, b) in loaded.manager().all().iter().zip(expected.all()) {
            assert_eq!(a, b, "{}", a.id);
        }
        let displays = RecipeDisplays::global();
        assert_eq!(loaded.displays.len(), displays.len());
        for id in 0..displays.len() as i32 {
            let entry = loaded.displays.entry(id).unwrap();
            let core = displays.entry(id).unwrap();
            assert_eq!(entry.recipe, core.recipe);
            assert_eq!(entry.entry_bytes(), core.entry_bytes(), "display {id}");
        }
        assert_eq!(
            loaded.displays.update_recipes_body(),
            displays.update_recipes_body()
        );
    }
}
