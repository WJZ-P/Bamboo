//! 从网络 NBT（官方 `Enchantment.DIRECT_CODEC` 写出的形状）读出附魔模型。
//!
//! 输入已经过 codec 校验：原版定义来自官方核心帧，包里的定义来自开世界时的编码器。所以这里只把
//! 形状翻成模型；遇到没有建模的写法记进 `unsupported`，不报错。
//!
//! Read the enchantment model from network NBT (the shape official `Enchantment.DIRECT_CODEC`
//! writes). The input is already codec-checked: vanilla definitions come from the official core
//! frame and pack definitions from the encoder when the world opens. So this only maps shapes to
//! the model; shapes that are not modelled go to `unsupported` instead of failing.

use mc_bamboo_data::{
    enchantment::{
        AttributeEffect, AttributeOperation, BlockCheck, BlockInteraction, BlockMatch, Bounds,
        Chance, ChargingSounds, Condition, Conditional, Cost, DamageSourcePredicate, Effects,
        Enchantment, EntityEffect, EntityFlags, EntityPredicate, EntityTarget, Explode,
        ExplosionParticle, FloatProvider, FluidMatch, HolderSet, IntBounds, ItemPredicate, KeySet,
        LevelValue, LocationPredicate, Movement, Particle, PlayerPredicate, PositionSource,
        SlotGroup, StateSource, StateValue, Target, Targeted, ValueEffect, VelocitySource,
    },
    registries,
    variant::SoundRef,
};
use mc_bamboo_nbt::Tag;

/// 解析时要用到的外部信息。
///
/// Outside information parsing needs.
pub struct ParseEnv<'a> {
    /// 本世界附魔的键，下标是数字 ID。
    /// This world's enchantment keys, indexed by numeric id.
    pub enchantment_keys: &'a [String],
    /// 把 `ParticleTypes.CODEC` 的形状编成粒子类型和选项字节；认不出时是 `None`。
    /// Encode a `ParticleTypes.CODEC` shape into the particle type and option bytes; `None` when
    /// it is not understood.
    pub particle: &'a dyn Fn(&Tag) -> Option<Particle>,
}

/// 只认没有选项的简单粒子。
/// Understands only simple particles without options.
pub fn simple_particle(tag: &Tag) -> Option<Particle> {
    let Tag::Compound(entries) = tag else {
        return None;
    };
    if entries.len() != 1 {
        return None;
    }
    let name = match &entries[0] {
        (key, Tag::String(name)) if key == "type" => name,
        _ => return None,
    };
    let kind = registries::particle_type::NAMES
        .iter()
        .position(|candidate| *candidate == name)?;
    Some(Particle {
        kind: kind as i32,
        options: Vec::new(),
    })
}

/// 读一条附魔定义。
///
/// Read one enchantment definition.
pub fn enchantment(key: &str, tag: &Tag, env: &ParseEnv) -> Enchantment {
    let mut reader = Reader {
        env,
        unsupported: Vec::new(),
    };
    let fields = compound(tag);
    let supported_items = field(fields, "supported_items")
        .map(|tag| reader.holder_set(tag, Ids::Item))
        .unwrap_or_else(HolderSet::empty);
    let primary_items = field(fields, "primary_items").map(|tag| reader.holder_set(tag, Ids::Item));
    let exclusive_set = field(fields, "exclusive_set")
        .map(|tag| reader.holder_set(tag, Ids::Enchantment))
        .unwrap_or_else(HolderSet::empty);
    let slots = list(field(fields, "slots"))
        .iter()
        .filter_map(|tag| string(Some(tag)).and_then(SlotGroup::by_name))
        .collect();
    let effects = field(fields, "effects")
        .map(|tag| reader.effects(tag))
        .unwrap_or_default();
    Enchantment {
        key: key.to_owned(),
        supported_items,
        primary_items,
        weight: int(field(fields, "weight")).unwrap_or(1),
        max_level: int(field(fields, "max_level")).unwrap_or(1),
        min_cost: cost(field(fields, "min_cost")),
        max_cost: cost(field(fields, "max_cost")),
        anvil_cost: int(field(fields, "anvil_cost")).unwrap_or(0),
        slots,
        exclusive_set,
        effects,
        unsupported: reader.unsupported,
    }
}

// ---- NBT 读取 / NBT access ----

fn compound(tag: &Tag) -> &[(String, Tag)] {
    match tag {
        Tag::Compound(entries) => entries,
        _ => &[],
    }
}

fn field<'a>(fields: &'a [(String, Tag)], name: &str) -> Option<&'a Tag> {
    fields
        .iter()
        .find_map(|(key, value)| (key == name).then_some(value))
}

fn number(tag: Option<&Tag>) -> Option<f64> {
    Some(match tag? {
        Tag::Byte(value) => f64::from(*value),
        Tag::Short(value) => f64::from(*value),
        Tag::Int(value) => f64::from(*value),
        Tag::Long(value) => *value as f64,
        Tag::Float(value) => f64::from(*value),
        Tag::Double(value) => *value,
        _ => return None,
    })
}

fn float(tag: Option<&Tag>) -> Option<f32> {
    match tag? {
        Tag::Float(value) => Some(*value),
        other => number(Some(other)).map(|value| value as f32),
    }
}

fn int(tag: Option<&Tag>) -> Option<i32> {
    match tag? {
        Tag::Int(value) => Some(*value),
        other => number(Some(other)).map(|value| value as i64 as i32),
    }
}

fn boolean(tag: Option<&Tag>) -> Option<bool> {
    number(tag).map(|value| value != 0.0)
}

fn string(tag: Option<&Tag>) -> Option<&str> {
    match tag? {
        Tag::String(text) => Some(text),
        _ => None,
    }
}

fn list(tag: Option<&Tag>) -> &[Tag] {
    match tag {
        Some(Tag::List(items)) => items,
        _ => &[],
    }
}

fn type_name(fields: &[(String, Tag)]) -> &str {
    string(field(fields, "type")).unwrap_or("")
}

fn cost(tag: Option<&Tag>) -> Cost {
    let fields = tag.map(compound).unwrap_or(&[]);
    Cost {
        base: int(field(fields, "base")).unwrap_or(0),
        per_level_above_first: int(field(fields, "per_level_above_first")).unwrap_or(0),
    }
}

/// `Vec3i`：整数数组或者数的列表。
/// `Vec3i`: an int array or a list of numbers.
fn vec3i(tag: Option<&Tag>) -> [i32; 3] {
    match tag {
        Some(Tag::IntArray(values)) if values.len() == 3 => [values[0], values[1], values[2]],
        Some(Tag::List(items)) if items.len() == 3 => [
            int(Some(&items[0])).unwrap_or(0),
            int(Some(&items[1])).unwrap_or(0),
            int(Some(&items[2])).unwrap_or(0),
        ],
        _ => [0; 3],
    }
}

fn vec3(tag: Option<&Tag>) -> [f64; 3] {
    match tag {
        Some(Tag::List(items)) if items.len() == 3 => [
            number(Some(&items[0])).unwrap_or(0.0),
            number(Some(&items[1])).unwrap_or(0.0),
            number(Some(&items[2])).unwrap_or(0.0),
        ],
        Some(Tag::IntArray(values)) if values.len() == 3 => [
            f64::from(values[0]),
            f64::from(values[1]),
            f64::from(values[2]),
        ],
        _ => [0.0; 3],
    }
}

fn strip_tag(text: &str) -> Option<&str> {
    text.strip_prefix('#')
}

/// 数字 ID 的来源。
/// Where numeric ids come from.
#[derive(Clone, Copy)]
enum Ids {
    Item,
    Block,
    Fluid,
    EntityType,
    MobEffect,
    Enchantment,
}

struct Reader<'a> {
    env: &'a ParseEnv<'a>,
    unsupported: Vec<String>,
}

impl Reader<'_> {
    fn unsupported(&mut self, what: impl Into<String>) {
        let what = what.into();
        if !self.unsupported.contains(&what) {
            self.unsupported.push(what);
        }
    }

    fn id(&mut self, key: &str, ids: Ids) -> Option<i32> {
        let found = match ids {
            Ids::Item => mc_bamboo_data::item_id_by_name(key),
            Ids::Block => mc_bamboo_data::block_id_by_name(key),
            Ids::Fluid => position(registries::fluid::NAMES, key),
            Ids::EntityType => position(registries::entity_type::NAMES, key),
            Ids::MobEffect => position(registries::mob_effect::NAMES, key),
            Ids::Enchantment => self
                .env
                .enchantment_keys
                .iter()
                .position(|candidate| candidate == key)
                .map(|id| id as i32),
        };
        if found.is_none() {
            self.unsupported(format!("unknown element {key}"));
        }
        found
    }

    /// `HolderSet`：`#标签`、一个键或者键的列表。
    /// `HolderSet`: `#tag`, one key or a list of keys.
    fn holder_set(&mut self, tag: &Tag, ids: Ids) -> HolderSet {
        match tag {
            Tag::String(text) => match strip_tag(text) {
                Some(name) => HolderSet::Tag(name.to_owned()),
                None => HolderSet::Ids(self.id(text, ids).into_iter().collect()),
            },
            Tag::List(items) => HolderSet::Ids(
                items
                    .iter()
                    .filter_map(|item| string(Some(item)))
                    .filter_map(|key| self.id(key, ids))
                    .collect(),
            ),
            _ => HolderSet::empty(),
        }
    }

    fn key_set(&mut self, tag: &Tag) -> KeySet {
        match tag {
            Tag::String(text) => match strip_tag(text) {
                Some(name) => KeySet::Tag(name.to_owned()),
                None => KeySet::Keys(vec![text.clone()]),
            },
            Tag::List(items) => KeySet::Keys(
                items
                    .iter()
                    .filter_map(|item| string(Some(item)).map(str::to_owned))
                    .collect(),
            ),
            _ => KeySet::Keys(Vec::new()),
        }
    }

    // ---- 组件 / components ----

    fn effects(&mut self, tag: &Tag) -> Effects {
        let mut effects = Effects::default();
        for (name, value) in compound(tag) {
            let short = name.strip_prefix("minecraft:").unwrap_or("");
            let values = || list(Some(value));
            match short {
                "damage_protection" => effects.damage_protection = self.values(values()),
                "damage_immunity" => {
                    effects.damage_immunity = values()
                        .iter()
                        .map(|entry| Conditional {
                            effect: (),
                            requirements: self.requirements(entry),
                        })
                        .collect();
                }
                "damage" => effects.damage = self.values(values()),
                "smash_damage_per_fallen_block" => {
                    effects.smash_damage_per_fallen_block = self.values(values());
                }
                "knockback" => effects.knockback = self.values(values()),
                "armor_effectiveness" => effects.armor_effectiveness = self.values(values()),
                "post_attack" => {
                    effects.post_attack = values()
                        .iter()
                        .map(|entry| self.targeted(entry, |reader, tag| reader.entity_effect(tag)))
                        .collect();
                }
                "post_piercing_attack" => effects.post_piercing_attack = self.entities(values()),
                "hit_block" => effects.hit_block = self.entities(values()),
                "item_damage" => effects.item_damage = self.values(values()),
                "equipment_drops" => {
                    // 官方 `TargetedConditionalEffect.equipmentDropsCodec` 不读 `affected`，固定是
                    // `victim`。
                    // Official `equipmentDropsCodec` reads no `affected`; it is always `victim`.
                    effects.equipment_drops = values()
                        .iter()
                        .map(|entry| Targeted {
                            affected: Target::Victim,
                            ..self.targeted(entry, |reader, tag| reader.value_effect(tag))
                        })
                        .collect();
                }
                "location_changed" => effects.location_changed = self.entities(values()),
                "tick" => effects.tick = self.entities(values()),
                "ammo_use" => effects.ammo_use = self.values(values()),
                "projectile_piercing" => effects.projectile_piercing = self.values(values()),
                "projectile_spawned" => effects.projectile_spawned = self.entities(values()),
                "projectile_spread" => effects.projectile_spread = self.values(values()),
                "projectile_count" => effects.projectile_count = self.values(values()),
                "trident_return_acceleration" => {
                    effects.trident_return_acceleration = self.values(values());
                }
                "fishing_time_reduction" => effects.fishing_time_reduction = self.values(values()),
                "fishing_luck_bonus" => effects.fishing_luck_bonus = self.values(values()),
                "block_experience" => effects.block_experience = self.values(values()),
                "mob_experience" => effects.mob_experience = self.values(values()),
                "repair_with_xp" => effects.repair_with_xp = self.values(values()),
                "attributes" => {
                    effects.attributes = values()
                        .iter()
                        .filter_map(|entry| self.attribute(compound(entry)))
                        .collect();
                }
                "crossbow_charge_time" => {
                    effects.crossbow_charge_time = Some(self.value_effect(value));
                }
                "crossbow_charging_sounds" => {
                    effects.crossbow_charging_sounds = values()
                        .iter()
                        .map(|entry| {
                            let fields = compound(entry);
                            ChargingSounds {
                                start: field(fields, "start").and_then(|tag| self.sound(tag)),
                                mid: field(fields, "mid").and_then(|tag| self.sound(tag)),
                                end: field(fields, "end").and_then(|tag| self.sound(tag)),
                            }
                        })
                        .collect();
                }
                "trident_sound" => {
                    effects.trident_sound =
                        values().iter().filter_map(|tag| self.sound(tag)).collect();
                }
                "prevent_equipment_drop" => effects.prevent_equipment_drop = true,
                "prevent_armor_change" => effects.prevent_armor_change = true,
                "trident_spin_attack_strength" => {
                    effects.trident_spin_attack_strength = Some(self.value_effect(value));
                }
                _ => self.unsupported(format!("effect component {name}")),
            }
        }
        effects
    }

    fn requirements(&mut self, entry: &Tag) -> Option<Condition> {
        field(compound(entry), "requirements").map(|tag| self.condition(tag))
    }

    fn values(&mut self, entries: &[Tag]) -> Vec<Conditional<ValueEffect>> {
        entries
            .iter()
            .map(|entry| Conditional {
                effect: field(compound(entry), "effect")
                    .map(|tag| self.value_effect(tag))
                    .unwrap_or(ValueEffect::AllOf(Vec::new())),
                requirements: self.requirements(entry),
            })
            .collect()
    }

    fn entities(&mut self, entries: &[Tag]) -> Vec<Conditional<EntityEffect>> {
        entries
            .iter()
            .map(|entry| Conditional {
                effect: field(compound(entry), "effect")
                    .map(|tag| self.entity_effect(tag))
                    .unwrap_or(EntityEffect::AllOf(Vec::new())),
                requirements: self.requirements(entry),
            })
            .collect()
    }

    fn targeted<T>(&mut self, entry: &Tag, effect: impl FnOnce(&mut Self, &Tag) -> T) -> Targeted<T>
    where
        T: Default,
    {
        let fields = compound(entry);
        let enchanted = target(string(field(fields, "enchanted")));
        let affected = field(fields, "affected").map_or(enchanted, |tag| target(string(Some(tag))));
        let effect = match field(fields, "effect") {
            Some(tag) => effect(self, tag),
            None => T::default(),
        };
        Targeted {
            enchanted,
            affected,
            effect,
            requirements: self.requirements(entry),
        }
    }

    // ---- 等级值和值效果 / level values and value effects ----

    fn level_value(&mut self, tag: Option<&Tag>) -> LevelValue {
        let Some(tag) = tag else {
            return LevelValue::Constant(0.0);
        };
        if let Tag::Compound(fields) = tag {
            let boxed =
                |reader: &mut Self, name: &str| Box::new(reader.level_value(field(fields, name)));
            return match type_name(fields) {
                "minecraft:clamped" => LevelValue::Clamped {
                    value: boxed(self, "value"),
                    min: float(field(fields, "min")).unwrap_or(0.0),
                    max: float(field(fields, "max")).unwrap_or(0.0),
                },
                "minecraft:exponent" => LevelValue::Exponent {
                    base: boxed(self, "base"),
                    power: boxed(self, "power"),
                },
                "minecraft:fraction" => LevelValue::Fraction {
                    numerator: boxed(self, "numerator"),
                    denominator: boxed(self, "denominator"),
                },
                "minecraft:levels_squared" => LevelValue::LevelsSquared {
                    added: float(field(fields, "added")).unwrap_or(0.0),
                },
                "minecraft:linear" => LevelValue::Linear {
                    base: float(field(fields, "base")).unwrap_or(0.0),
                    per_level_above_first: float(field(fields, "per_level_above_first"))
                        .unwrap_or(0.0),
                },
                "minecraft:lookup" => LevelValue::Lookup {
                    values: list(field(fields, "values"))
                        .iter()
                        .map(|tag| float(Some(tag)).unwrap_or(0.0))
                        .collect(),
                    fallback: boxed(self, "fallback"),
                },
                other => {
                    self.unsupported(format!("level based value {other}"));
                    LevelValue::Constant(0.0)
                }
            };
        }
        LevelValue::Constant(float(Some(tag)).unwrap_or(0.0))
    }

    fn value_effect(&mut self, tag: &Tag) -> ValueEffect {
        let fields = compound(tag);
        match type_name(fields) {
            "minecraft:add" => ValueEffect::Add(self.level_value(field(fields, "value"))),
            "minecraft:set" => ValueEffect::Set(self.level_value(field(fields, "value"))),
            "minecraft:multiply" => {
                ValueEffect::Multiply(self.level_value(field(fields, "factor")))
            }
            "minecraft:remove_binomial" => {
                ValueEffect::RemoveBinomial(self.level_value(field(fields, "chance")))
            }
            "minecraft:exponential" => ValueEffect::Exponential {
                base: self.level_value(field(fields, "base")),
                exponent: self.level_value(field(fields, "exponent")),
            },
            "minecraft:all_of" => ValueEffect::AllOf(
                list(field(fields, "effects"))
                    .iter()
                    .map(|tag| self.value_effect(tag))
                    .collect(),
            ),
            other => {
                self.unsupported(format!("value effect {other}"));
                ValueEffect::AllOf(Vec::new())
            }
        }
    }

    // ---- 实体效果 / entity effects ----

    fn entity_effect(&mut self, tag: &Tag) -> EntityEffect {
        let fields = compound(tag);
        let offset = || vec3i(field(fields, "offset"));
        let game_event = || string(field(fields, "trigger_game_event")).map(str::to_owned);
        match type_name(fields) {
            "minecraft:all_of" => EntityEffect::AllOf(
                list(field(fields, "effects"))
                    .iter()
                    .map(|tag| self.entity_effect(tag))
                    .collect(),
            ),
            "minecraft:apply_mob_effect" => EntityEffect::ApplyMobEffect {
                effects: field(fields, "to_apply")
                    .map(|tag| self.holder_set(tag, Ids::MobEffect))
                    .unwrap_or_else(HolderSet::empty),
                min_duration: self.level_value(field(fields, "min_duration")),
                max_duration: self.level_value(field(fields, "max_duration")),
                min_amplifier: self.level_value(field(fields, "min_amplifier")),
                max_amplifier: self.level_value(field(fields, "max_amplifier")),
            },
            "minecraft:apply_exhaustion" => {
                EntityEffect::ApplyExhaustion(self.level_value(field(fields, "amount")))
            }
            "minecraft:apply_impulse" => EntityEffect::ApplyImpulse {
                direction: vec3(field(fields, "direction")),
                coordinate_scale: vec3(field(fields, "coordinate_scale")),
                magnitude: self.level_value(field(fields, "magnitude")),
            },
            "minecraft:attribute" => match self.attribute(fields) {
                Some(attribute) => EntityEffect::Attribute(attribute),
                None => EntityEffect::AllOf(Vec::new()),
            },
            "minecraft:change_item_damage" => {
                EntityEffect::ChangeItemDamage(self.level_value(field(fields, "amount")))
            }
            "minecraft:damage_entity" => EntityEffect::DamageEntity {
                min_damage: self.level_value(field(fields, "min_damage")),
                max_damage: self.level_value(field(fields, "max_damage")),
                damage_type: string(field(fields, "damage_type"))
                    .unwrap_or("minecraft:generic")
                    .to_owned(),
            },
            "minecraft:explode" => {
                let particle = |reader: &mut Self, name: &str| {
                    field(fields, name)
                        .and_then(|tag| reader.particle(tag))
                        .unwrap_or(Particle {
                            kind: 0,
                            options: Vec::new(),
                        })
                };
                // `WeightedList.codec(ExplosionParticleInfo.CODEC)`：每项把粒子信息和 `weight` 摊在
                // 同一个复合里。 / Each entry flattens the particle info and `weight` together.
                let block_particles = list(field(fields, "block_particles"))
                    .iter()
                    .filter_map(|entry| {
                        let entry_fields = compound(entry);
                        let particle = self.particle(field(entry_fields, "particle")?)?;
                        Some(ExplosionParticle {
                            particle,
                            scaling: float(field(entry_fields, "scaling")).unwrap_or(1.0),
                            speed: float(field(entry_fields, "speed")).unwrap_or(1.0),
                            weight: int(field(entry_fields, "weight")).unwrap_or(0),
                        })
                    })
                    .collect();
                EntityEffect::Explode(Box::new(Explode {
                    attribute_to_user: boolean(field(fields, "attribute_to_user")).unwrap_or(false),
                    damage_type: string(field(fields, "damage_type")).map(str::to_owned),
                    knockback_multiplier: field(fields, "knockback_multiplier")
                        .map(|tag| self.level_value(Some(tag))),
                    immune_blocks: field(fields, "immune_blocks")
                        .map(|tag| self.holder_set(tag, Ids::Block).into()),
                    offset: vec3(field(fields, "offset")),
                    radius: self.level_value(field(fields, "radius")),
                    create_fire: boolean(field(fields, "create_fire")).unwrap_or(false),
                    block_interaction: match string(field(fields, "block_interaction")) {
                        Some("block") => BlockInteraction::Block,
                        Some("mob") => BlockInteraction::Mob,
                        Some("tnt") => BlockInteraction::Tnt,
                        Some("trigger") => BlockInteraction::Trigger,
                        _ => BlockInteraction::None,
                    },
                    small_particle: particle(self, "small_particle"),
                    large_particle: particle(self, "large_particle"),
                    block_particles,
                    sound: field(fields, "sound")
                        .and_then(|tag| self.sound(tag))
                        .unwrap_or(SoundRef::Inline {
                            id: String::new(),
                            range: None,
                        }),
                }))
            }
            "minecraft:ignite" => EntityEffect::Ignite(self.level_value(field(fields, "duration"))),
            "minecraft:play_sound" => {
                let sounds = match field(fields, "sound") {
                    Some(Tag::List(items)) => {
                        items.iter().filter_map(|tag| self.sound(tag)).collect()
                    }
                    Some(tag) => self.sound(tag).into_iter().collect(),
                    None => Vec::new(),
                };
                EntityEffect::PlaySound {
                    sounds,
                    volume: self.float_provider(field(fields, "volume")),
                    pitch: self.float_provider(field(fields, "pitch")),
                }
            }
            "minecraft:replace_block" => EntityEffect::ReplaceBlock {
                offset: offset(),
                predicate: field(fields, "predicate").map(|tag| self.block_check(tag)),
                block_state: self.state_source(field(fields, "block_state")),
                trigger_game_event: game_event(),
            },
            "minecraft:replace_disk" => EntityEffect::ReplaceDisk {
                radius: self.level_value(field(fields, "radius")),
                height: self.level_value(field(fields, "height")),
                offset: offset(),
                predicate: field(fields, "predicate").map(|tag| self.block_check(tag)),
                block_state: self.state_source(field(fields, "block_state")),
                trigger_game_event: game_event(),
            },
            "minecraft:run_function" => EntityEffect::RunFunction(
                string(field(fields, "function")).unwrap_or("").to_owned(),
            ),
            "minecraft:set_block_properties" => EntityEffect::SetBlockProperties {
                properties: compound(
                    field(fields, "properties").unwrap_or(&Tag::Compound(Vec::new())),
                )
                .iter()
                .filter_map(|(name, value)| match value {
                    Tag::String(value) => Some((name.clone(), value.clone())),
                    _ => None,
                })
                .collect(),
                offset: offset(),
                trigger_game_event: game_event(),
            },
            "minecraft:spawn_particles" => EntityEffect::SpawnParticles {
                particle: field(fields, "particle")
                    .and_then(|tag| self.particle(tag))
                    .unwrap_or(Particle {
                        kind: 0,
                        options: Vec::new(),
                    }),
                horizontal_position: position_source(field(fields, "horizontal_position")),
                vertical_position: position_source(field(fields, "vertical_position")),
                horizontal_velocity: self.velocity_source(field(fields, "horizontal_velocity")),
                vertical_velocity: self.velocity_source(field(fields, "vertical_velocity")),
                speed: self.float_provider(field(fields, "speed")),
            },
            "minecraft:summon_entity" => EntityEffect::SummonEntity {
                entities: field(fields, "entity")
                    .map(|tag| self.holder_set(tag, Ids::EntityType))
                    .unwrap_or_else(HolderSet::empty),
                join_team: boolean(field(fields, "join_team")).unwrap_or(false),
            },
            other => {
                self.unsupported(format!("entity effect {other}"));
                EntityEffect::AllOf(Vec::new())
            }
        }
    }

    fn attribute(&mut self, fields: &[(String, Tag)]) -> Option<AttributeEffect> {
        let name = string(field(fields, "attribute"))?;
        let Some(attribute) = position(registries::attribute::NAMES, name) else {
            self.unsupported(format!("unknown attribute {name}"));
            return None;
        };
        Some(AttributeEffect {
            id: string(field(fields, "id")).unwrap_or("").to_owned(),
            attribute,
            amount: self.level_value(field(fields, "amount")),
            operation: match string(field(fields, "operation")) {
                Some("add_multiplied_base") => AttributeOperation::AddMultipliedBase,
                Some("add_multiplied_total") => AttributeOperation::AddMultipliedTotal,
                _ => AttributeOperation::AddValue,
            },
        })
    }

    fn sound(&mut self, tag: &Tag) -> Option<SoundRef> {
        match tag {
            Tag::String(name) => match mc_bamboo_data::variant::registered_sound(name) {
                Some(name) => Some(SoundRef::Registered(name)),
                None => {
                    self.unsupported(format!("unknown sound {name}"));
                    None
                }
            },
            Tag::Compound(fields) => Some(SoundRef::Inline {
                id: string(field(fields, "sound_id")).unwrap_or("").to_owned(),
                range: float(field(fields, "range")),
            }),
            _ => None,
        }
    }

    fn particle(&mut self, tag: &Tag) -> Option<Particle> {
        let particle = (self.env.particle)(tag);
        if particle.is_none() {
            self.unsupported("particle options");
        }
        particle
    }

    fn float_provider(&mut self, tag: Option<&Tag>) -> FloatProvider {
        let Some(tag) = tag else {
            return FloatProvider::Constant(0.0);
        };
        let Tag::Compound(fields) = tag else {
            return FloatProvider::Constant(float(Some(tag)).unwrap_or(0.0));
        };
        let value = |name: &str| float(field(fields, name)).unwrap_or(0.0);
        match type_name(fields) {
            "minecraft:constant" => FloatProvider::Constant(value("value")),
            "minecraft:uniform" => FloatProvider::Uniform {
                min_inclusive: value("min_inclusive"),
                max_exclusive: value("max_exclusive"),
            },
            "minecraft:clamped_normal" => FloatProvider::ClampedNormal {
                mean: value("mean"),
                deviation: value("deviation"),
                min: value("min"),
                max: value("max"),
            },
            "minecraft:trapezoid" => FloatProvider::Trapezoid {
                min: value("min"),
                max: value("max"),
                plateau: value("plateau"),
            },
            other => {
                self.unsupported(format!("float provider {other}"));
                FloatProvider::Constant(0.0)
            }
        }
    }

    fn velocity_source(&mut self, tag: Option<&Tag>) -> VelocitySource {
        let fields = tag.map(compound).unwrap_or(&[]);
        VelocitySource {
            movement_scale: float(field(fields, "movement_scale")).unwrap_or(0.0),
            base: self.float_provider(field(fields, "base")),
        }
    }

    fn state_source(&mut self, tag: Option<&Tag>) -> StateSource {
        let mut fields = tag.map(compound).unwrap_or(&[]);
        if type_name(fields) == "minecraft:simple_state_provider" {
            fields = field(fields, "state").map(compound).unwrap_or(&[]);
        } else if field(fields, "type").is_some() {
            self.unsupported(format!("block state provider {}", type_name(fields)));
            return StateSource::Simple(0);
        }
        let Some(name) = string(field(fields, "Name")).or_else(|| string(field(fields, "id")))
        else {
            self.unsupported("block state without a name");
            return StateSource::Simple(0);
        };
        let Some(block) = mc_bamboo_data::block_by_name(name) else {
            self.unsupported(format!("unknown block {name}"));
            return StateSource::Simple(0);
        };
        let mut state = crate::BlockState(block.default_state);
        let properties = field(fields, "Properties").or_else(|| field(fields, "properties"));
        for (property, value) in properties.map(compound).unwrap_or(&[]) {
            if let Some(value) = string(Some(value))
                && let Some(changed) = state.try_with_text(property, value)
            {
                state = changed;
            }
        }
        StateSource::Simple(state.0)
    }

    fn block_check(&mut self, tag: &Tag) -> BlockCheck {
        let fields = compound(tag);
        let offset = vec3i(field(fields, "offset"));
        match type_name(fields) {
            "minecraft:matching_block_tag" => BlockCheck::MatchingBlockTag {
                offset,
                tag: string(field(fields, "tag")).unwrap_or("").to_owned(),
            },
            "minecraft:matching_blocks" => BlockCheck::MatchingBlocks {
                offset,
                blocks: field(fields, "blocks")
                    .map(|tag| self.holder_set(tag, Ids::Block))
                    .unwrap_or_else(HolderSet::empty),
            },
            "minecraft:matching_fluids" => BlockCheck::MatchingFluids {
                offset,
                fluids: field(fields, "fluids")
                    .map(|tag| self.holder_set(tag, Ids::Fluid))
                    .unwrap_or_else(HolderSet::empty),
            },
            "minecraft:unobstructed" => BlockCheck::Unobstructed { offset },
            "minecraft:solid" => BlockCheck::Solid { offset },
            "minecraft:replaceable" => BlockCheck::Replaceable { offset },
            "minecraft:inside_world_bounds" => BlockCheck::InsideWorldBounds { offset },
            "minecraft:all_of" => BlockCheck::AllOf(
                list(field(fields, "predicates"))
                    .iter()
                    .map(|tag| self.block_check(tag))
                    .collect(),
            ),
            "minecraft:any_of" => BlockCheck::AnyOf(
                list(field(fields, "predicates"))
                    .iter()
                    .map(|tag| self.block_check(tag))
                    .collect(),
            ),
            "minecraft:not" => BlockCheck::Not(Box::new(
                field(fields, "predicate")
                    .map(|tag| self.block_check(tag))
                    .unwrap_or(BlockCheck::True),
            )),
            "minecraft:true" => BlockCheck::True,
            other => {
                self.unsupported(format!("block predicate {other}"));
                BlockCheck::Unsupported(other.to_owned())
            }
        }
    }

    // ---- 条件 / conditions ----

    fn condition(&mut self, tag: &Tag) -> Condition {
        if let Tag::String(name) = tag {
            self.unsupported(format!("predicate reference {name}"));
            return Condition::Unsupported(format!("reference {name}"));
        }
        let fields = compound(tag);
        let terms = |reader: &mut Self| {
            list(field(fields, "terms"))
                .iter()
                .map(|tag| reader.condition(tag))
                .collect()
        };
        match type_name(fields) {
            "minecraft:all_of" => Condition::AllOf(terms(self)),
            "minecraft:any_of" => Condition::AnyOf(terms(self)),
            "minecraft:inverted" => Condition::Inverted(Box::new(
                field(fields, "term")
                    .map(|tag| self.condition(tag))
                    .unwrap_or(Condition::AllOf(Vec::new())),
            )),
            "minecraft:random_chance" => {
                Condition::RandomChance(self.chance(field(fields, "chance")))
            }
            "minecraft:random_chance_with_enchanted_bonus" => {
                let key = string(field(fields, "enchantment")).unwrap_or("");
                match self.id(key, Ids::Enchantment) {
                    Some(enchantment) => Condition::RandomChanceWithEnchantedBonus {
                        unenchanted_chance: float(field(fields, "unenchanted_chance"))
                            .unwrap_or(0.0),
                        enchanted_chance: self.level_value(field(fields, "enchanted_chance")),
                        enchantment,
                    },
                    None => Condition::Unsupported(format!("unknown enchantment {key}")),
                }
            }
            "minecraft:entity_properties" => Condition::EntityProperties {
                entity: entity_target(string(field(fields, "entity"))),
                predicate: field(fields, "predicate")
                    .map(|tag| Box::new(self.entity_predicate(tag))),
            },
            "minecraft:damage_source_properties" => Condition::DamageSourceProperties(
                field(fields, "predicate").map(|tag| Box::new(self.damage_source(tag))),
            ),
            "minecraft:match_tool" => Condition::MatchTool(
                field(fields, "predicate").map(|tag| Box::new(self.item_predicate(tag))),
            ),
            "minecraft:location_check" => Condition::LocationCheck {
                predicate: field(fields, "predicate").map(|tag| Box::new(self.location(tag))),
                offset: [
                    int(field(fields, "offsetX")).unwrap_or(0),
                    int(field(fields, "offsetY")).unwrap_or(0),
                    int(field(fields, "offsetZ")).unwrap_or(0),
                ],
            },
            "minecraft:weather_check" => Condition::WeatherCheck {
                raining: boolean(field(fields, "raining")),
                thundering: boolean(field(fields, "thundering")),
            },
            "minecraft:enchantment_active_check" => {
                Condition::EnchantmentActiveCheck(boolean(field(fields, "active")).unwrap_or(false))
            }
            "minecraft:killed_by_player" => Condition::KilledByPlayer,
            "minecraft:survives_explosion" => Condition::SurvivesExplosion,
            "minecraft:table_bonus" => {
                let key = string(field(fields, "enchantment")).unwrap_or("");
                match self.id(key, Ids::Enchantment) {
                    Some(enchantment) => Condition::TableBonus {
                        enchantment,
                        chances: list(field(fields, "chances"))
                            .iter()
                            .map(|tag| float(Some(tag)).unwrap_or(0.0))
                            .collect(),
                    },
                    None => Condition::Unsupported(format!("unknown enchantment {key}")),
                }
            }
            other => {
                self.unsupported(format!("loot condition {other}"));
                Condition::Unsupported(other.to_owned())
            }
        }
    }

    fn chance(&mut self, tag: Option<&Tag>) -> Chance {
        match tag {
            Some(Tag::Compound(fields)) => match type_name(fields) {
                "minecraft:enchantment_level" => {
                    Chance::EnchantmentLevel(self.level_value(field(fields, "amount")))
                }
                "minecraft:constant" => {
                    Chance::Constant(float(field(fields, "value")).unwrap_or(0.0))
                }
                other => {
                    self.unsupported(format!("chance provider {other}"));
                    Chance::Unsupported(other.to_owned())
                }
            },
            Some(tag) => Chance::Constant(float(Some(tag)).unwrap_or(0.0)),
            None => Chance::Constant(0.0),
        }
    }

    fn entity_predicate(&mut self, tag: &Tag) -> EntityPredicate {
        let mut predicate = EntityPredicate::default();
        for (name, value) in compound(tag) {
            match name.as_str() {
                "minecraft:entity_type" => {
                    predicate.entity_type = Some(self.holder_set(value, Ids::EntityType));
                }
                "minecraft:flags" => predicate.flags = Some(flags(value)),
                "minecraft:location" => predicate.location = Some(self.location(value)),
                "minecraft:stepping_on" => predicate.stepping_on = Some(self.location(value)),
                "minecraft:movement_affected_by" => {
                    predicate.movement_affected_by = Some(self.location(value));
                }
                "minecraft:movement" => predicate.movement = Some(movement(value)),
                "minecraft:vehicle" => {
                    predicate.vehicle = Some(Box::new(self.entity_predicate(value)));
                }
                "minecraft:passenger" => {
                    predicate.passenger = Some(Box::new(self.entity_predicate(value)));
                }
                "minecraft:targeted_entity" => {
                    predicate.targeted_entity = Some(Box::new(self.entity_predicate(value)));
                }
                "minecraft:periodic_tick" => predicate.periodic_tick = int(Some(value)),
                "minecraft:type_specific/player" => predicate.player = Some(self.player(value)),
                other => {
                    self.unsupported(format!("entity predicate {other}"));
                    predicate.unsupported.push(other.to_owned());
                }
            }
        }
        predicate
    }

    fn player(&mut self, tag: &Tag) -> PlayerPredicate {
        let mut player = PlayerPredicate::default();
        for (name, value) in compound(tag) {
            match name.as_str() {
                "gamemode" => {
                    player.gamemode = Some(match value {
                        Tag::List(items) => items
                            .iter()
                            .filter_map(|tag| string(Some(tag)).map(str::to_owned))
                            .collect(),
                        Tag::String(mode) => vec![mode.clone()],
                        _ => Vec::new(),
                    });
                }
                "food" => {
                    let fields = compound(value);
                    player.food_level = field(fields, "level").map(int_bounds);
                    player.saturation = field(fields, "saturation").map(bounds);
                }
                other => {
                    self.unsupported(format!("player predicate {other}"));
                    player.unsupported.push(other.to_owned());
                }
            }
        }
        player
    }

    fn location(&mut self, tag: &Tag) -> LocationPredicate {
        let mut location = LocationPredicate::default();
        for (name, value) in compound(tag) {
            match name.as_str() {
                "position" => {
                    let fields = compound(value);
                    location.x = field(fields, "x").map(bounds).unwrap_or_default();
                    location.y = field(fields, "y").map(bounds).unwrap_or_default();
                    location.z = field(fields, "z").map(bounds).unwrap_or_default();
                }
                "biomes" => location.biomes = Some(self.key_set(value)),
                "structures" => location.structures = Some(self.key_set(value)),
                "dimension" => location.dimension = string(Some(value)).map(str::to_owned),
                "smokey" => location.smokey = boolean(Some(value)),
                "light" => location.light = field(compound(value), "light").map(int_bounds),
                "block" => location.block = Some(self.block_match(value)),
                "fluid" => {
                    let fields = compound(value);
                    location.fluid = Some(FluidMatch {
                        fluids: field(fields, "fluids").map(|tag| self.holder_set(tag, Ids::Fluid)),
                        state: field(fields, "state").map(state_values).unwrap_or_default(),
                    });
                }
                "can_see_sky" => location.can_see_sky = boolean(Some(value)),
                other => {
                    self.unsupported(format!("location predicate {other}"));
                    location.unsupported.push(other.to_owned());
                }
            }
        }
        location
    }

    fn block_match(&mut self, tag: &Tag) -> BlockMatch {
        let mut block = BlockMatch::default();
        for (name, value) in compound(tag) {
            match name.as_str() {
                "blocks" => block.blocks = Some(self.holder_set(value, Ids::Block)),
                "state" => block.state = state_values(value),
                other => {
                    self.unsupported(format!("block predicate {other}"));
                    block.unsupported.push(other.to_owned());
                }
            }
        }
        block
    }

    fn damage_source(&mut self, tag: &Tag) -> DamageSourcePredicate {
        let fields = compound(tag);
        DamageSourcePredicate {
            tags: list(field(fields, "tags"))
                .iter()
                .filter_map(|entry| {
                    let fields = compound(entry);
                    let id = string(field(fields, "id"))?;
                    let id = id.strip_prefix('#').unwrap_or(id).to_owned();
                    Some((id, boolean(field(fields, "expected")).unwrap_or(false)))
                })
                .collect(),
            direct_entity: field(fields, "direct_entity").map(|tag| self.entity_predicate(tag)),
            source_entity: field(fields, "source_entity").map(|tag| self.entity_predicate(tag)),
            is_direct: boolean(field(fields, "is_direct")),
        }
    }

    fn item_predicate(&mut self, tag: &Tag) -> ItemPredicate {
        let mut item = ItemPredicate::default();
        for (name, value) in compound(tag) {
            match name.as_str() {
                "items" => item.items = Some(self.holder_set(value, Ids::Item)),
                "count" => item.count = int_bounds(value),
                other => {
                    self.unsupported(format!("item predicate {other}"));
                    item.unsupported.push(other.to_owned());
                }
            }
        }
        item
    }
}

fn position(names: &[&str], key: &str) -> Option<i32> {
    names
        .iter()
        .position(|candidate| *candidate == key)
        .map(|id| id as i32)
}

fn target(name: Option<&str>) -> Target {
    match name {
        Some("attacker") => Target::Attacker,
        Some("damaging_entity") => Target::DamagingEntity,
        _ => Target::Victim,
    }
}

fn entity_target(name: Option<&str>) -> EntityTarget {
    match name {
        Some("attacker") => EntityTarget::Attacker,
        Some("direct_attacker") => EntityTarget::DirectAttacker,
        Some("attacking_player") => EntityTarget::AttackingPlayer,
        Some("target_entity") => EntityTarget::TargetEntity,
        Some("interacting_entity") => EntityTarget::InteractingEntity,
        _ => EntityTarget::This,
    }
}

fn position_source(tag: Option<&Tag>) -> PositionSource {
    let fields = tag.map(compound).unwrap_or(&[]);
    PositionSource {
        in_bounding_box: string(field(fields, "type")) == Some("in_bounding_box"),
        offset: float(field(fields, "offset")).unwrap_or(0.0),
        scale: float(field(fields, "scale")).unwrap_or(1.0),
    }
}

fn flags(tag: &Tag) -> EntityFlags {
    let fields = compound(tag);
    let flag = |name: &str| boolean(field(fields, name));
    EntityFlags {
        is_on_ground: flag("is_on_ground"),
        is_on_fire: flag("is_on_fire"),
        is_sneaking: flag("is_sneaking"),
        is_sprinting: flag("is_sprinting"),
        is_swimming: flag("is_swimming"),
        is_flying: flag("is_flying"),
        is_baby: flag("is_baby"),
        is_in_water: flag("is_in_water"),
        is_fall_flying: flag("is_fall_flying"),
    }
}

fn movement(tag: &Tag) -> Movement {
    let fields = compound(tag);
    let get = |name: &str| field(fields, name).map(bounds).unwrap_or_default();
    Movement {
        x: get("x"),
        y: get("y"),
        z: get("z"),
        speed: get("speed"),
        horizontal_speed: get("horizontal_speed"),
        vertical_speed: get("vertical_speed"),
        fall_distance: get("fall_distance"),
    }
}

/// `MinMaxBounds.Doubles`：裸数是两端相同。
/// `MinMaxBounds.Doubles`: a bare number means both ends.
fn bounds(tag: &Tag) -> Bounds {
    match tag {
        Tag::Compound(fields) => Bounds {
            min: number(field(fields, "min")),
            max: number(field(fields, "max")),
        },
        other => {
            let value = number(Some(other));
            Bounds {
                min: value,
                max: value,
            }
        }
    }
}

fn int_bounds(tag: &Tag) -> IntBounds {
    match tag {
        Tag::Compound(fields) => IntBounds {
            min: int(field(fields, "min")),
            max: int(field(fields, "max")),
        },
        other => {
            let value = int(Some(other));
            IntBounds {
                min: value,
                max: value,
            }
        }
    }
}

fn state_values(tag: &Tag) -> Vec<(String, StateValue)> {
    compound(tag)
        .iter()
        .map(|(name, value)| {
            let value = match value {
                Tag::Compound(fields) => StateValue::Range {
                    min: string(field(fields, "min")).map(str::to_owned),
                    max: string(field(fields, "max")).map(str::to_owned),
                },
                Tag::String(text) => StateValue::Exact(text.clone()),
                other => StateValue::Exact(match number(Some(other)) {
                    Some(value) if value.fract() == 0.0 => (value as i64).to_string(),
                    Some(value) => value.to_string(),
                    None => String::new(),
                }),
            };
            (name.clone(), value)
        })
        .collect()
}
