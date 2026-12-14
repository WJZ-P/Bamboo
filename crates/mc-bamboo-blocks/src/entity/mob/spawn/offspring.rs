//! 用刷怪蛋和同种亲本生成幼崽。
//! Offspring from a spawn egg used on a matching parent.

use mc_bamboo_core::sign::DyeColor;
use mc_bamboo_data::{
    component_registries::registry_names, registries::data_component_type as kinds,
};
use mc_bamboo_protocol::components::{ComponentValue, defaults};

use super::super::{
    self as mob, CowSoundVariant, CowVariant, Mob, MobType,
    interact::{MobInteractRequest, MobInteraction},
    living,
};
use crate::{
    InteractionResult,
    entity::{Entity, ctx::BlockView},
    world::World,
};

/// `SpawnEggItem.spawnOffspringFromSpawnEgg` 和亲本的后续回调。
/// `SpawnEggItem.spawnOffspringFromSpawnEgg` and the parent's callback.
pub(crate) fn spawn_from_egg(
    world: &mut World,
    entity: &mut Entity,
    parent: &Mob,
    request: &MobInteractRequest,
) -> Option<MobInteraction> {
    let kind = parent.mob_type;
    let held = &request.held;
    let patch = held.patch();
    let resolve = |component| defaults::resolve(held.item, &patch, component);
    if !matches!(
        resolve(kinds::ENTITY_DATA),
        Some(ComponentValue::EntityData(data)) if data.kind == kind.entity_type()
    ) {
        return None;
    }
    let mut child = match kind {
        MobType::Horse | MobType::Donkey | MobType::Llama | MobType::TraderLlama => {
            mob::equine::offspring_of_kind(
                &mut entity.random,
                parent,
                parent,
                entity.position,
                kind,
            )?
        }
        MobType::Armadillo
        | MobType::Axolotl
        | MobType::Bee
        | MobType::Camel
        | MobType::Cat
        | MobType::Chicken
        | MobType::Cow
        | MobType::Dolphin
        | MobType::Fox
        | MobType::GlowSquid
        | MobType::Goat
        | MobType::HappyGhast
        | MobType::Hoglin
        | MobType::Mooshroom
        | MobType::Mule
        | MobType::Nautilus
        | MobType::Ocelot
        | MobType::Panda
        | MobType::Pig
        | MobType::PolarBear
        | MobType::Rabbit
        | MobType::Sheep
        | MobType::SkeletonHorse
        | MobType::Sniffer
        | MobType::Squid
        | MobType::Strider
        | MobType::SulfurCube
        | MobType::Turtle
        | MobType::Villager
        | MobType::Wolf
        | MobType::ZombieHorse
        | MobType::Piglin
        | MobType::Zoglin => Entity::by_mob_type(kind, entity.position),
        kind if kind.is_zombie() => Entity::by_mob_type(kind, entity.position),
        _ => return None,
    };
    child = world.prepare_entity(child);
    match kind {
        MobType::Goat => {
            mob::goat::breed_offspring(
                &mut child,
                parent.goat.screaming,
                parent.goat.screaming,
                world,
            );
        }
        MobType::Panda => {
            mob::panda::inherit_from_one_parent(&mut child, &mut entity.random, &parent.panda);
        }
        _ => {}
    }
    child.with_mob(|baby, mob| {
        inherit(world, entity, parent, baby, mob);
        if kind == MobType::Piglin {
            mob::piglin::set_baby(baby, mob, true);
        } else if kind.is_zombie() || kind == MobType::Zoglin {
            mob.set_zombie_baby(true);
            baby.dimensions = mob.dimensions();
        } else {
            living::set_age(baby, mob, mob.baby_start_age());
        }
        if kind == MobType::Villager {
            mob::villager_ai::refresh_brain_offline(baby, mob);
        }
    });
    if !child.kind.mob().is_some_and(Mob::is_baby) {
        return None;
    }
    super::snap_to(&mut child, entity.position, 0.0, 0.0);
    child.with_mob(|_, mob| {
        apply_components(mob, &resolve);
        if kind == MobType::Villager {
            mob::villager_ai::register_brain_goals(mob, world, world.game_time());
        } else if kind == MobType::Fox {
            // 入表时会复制出生快照，先写入幼狐的信任名单。
            // Insertion copies the spawn snapshot, so write the cub's trust list first.
            mob.fox.add_trusted(request.player_uuid);
        }
    });
    let child_at = child.block_position();
    let uid =
        world.add_prepared_entity_with_reason(child, crate::entity::hooks::SpawnReason::SpawnEgg);
    if uid < 0 {
        return Some(MobInteraction::pass());
    }
    // `Mob.onOffspringSpawnedFromEgg` 在幼崽入世界后调用。
    // `Mob.onOffspringSpawnedFromEgg` runs after adding the child.
    if kind.is_zombie() {
        let difficulty =
            mob::zombie_spawn::special_multiplier(world.effective_difficulty(child_at));
        let can_pick_up_loot = entity.random.next_float() < 0.55 * difficulty;
        world.with_entity_mut(uid, &mut |child| {
            child.with_mob(|_, mob| mob.can_pick_up_loot = can_pick_up_loot);
        });
    }
    Some(MobInteraction {
        result: InteractionResult::SuccessServer,
        shrink_held: !request.creative,
        ..MobInteraction::pass()
    })
}

fn inherit(
    world: &mut World,
    entity: &mut Entity,
    parent: &Mob,
    baby: &mut Entity,
    child: &mut Mob,
) {
    match parent.mob_type {
        MobType::Cow | MobType::Chicken | MobType::Pig => {
            entity.random.next_boolean();
            child.variant = parent.variant;
        }
        MobType::Sheep => {
            let color = DyeColor::from_id(i32::from(parent.wool & 15));
            let mixed =
                mob::sheep::offspring_color(color, color, world.random(), world.level().recipes());
            mob::sheep::set_color(child, mixed);
        }
        MobType::Mooshroom => {
            let brown = parent.mooshroom.brown;
            child.mooshroom.brown =
                mob::mooshroom::offspring_brown(brown, brown, &mut entity.random);
        }
        MobType::Rabbit => {
            let variant = parent.rabbit.variant;
            let variant = mob::rabbit::offspring_variant(entity, variant, variant, world);
            mob::rabbit::set_variant(child, variant);
        }
        MobType::Axolotl => {
            let variant = parent.axolotl.variant;
            child.axolotl.variant =
                mob::axolotl::offspring_variant(&mut entity.random, variant, variant);
            child.persistence_required = true;
        }
        MobType::Cat => {
            let (cat, tame) = mob::cat::offspring(entity, (&parent.cat, &parent.tame), None, world);
            child.cat = cat;
            child.tame = tame;
            if tame.is_tame() {
                mob::tame::set_tame(child, true, true);
            }
        }
        MobType::Wolf => {
            let (wolf, tame) =
                mob::wolf::offspring(entity, (&parent.wolf, &parent.tame), None, world);
            child.wolf = wolf;
            child.tame = tame;
            if tame.is_tame() {
                mob::tame::set_tame(child, true, true);
            }
        }
        MobType::Nautilus => mob::nautilus_ai::inherit_tame(parent, child),
        MobType::Fox => {
            child.fox =
                mob::fox::offspring(entity, parent.fox.variant, parent.fox.variant, [None, None]);
        }
        MobType::SulfurCube => mob::sulfur_cube::set_size(baby, child, 1, true),
        MobType::Hoglin | MobType::TraderLlama => child.persistence_required = true,
        MobType::Villager => {
            child.villager.kind = if entity.random.next_double() < 0.5 {
                mc_bamboo_data::villager::type_for_biome(world.biome_id(entity.block_position()))
            } else {
                parent.villager.kind
            };
            child.villager.finalized = true;
        }
        _ => {}
    }
}

/// `Entity.applyComponentsFromItemStack` → 各类的 `applyImplicitComponents`：名字、
/// `custom_data`，再按种类套品种 / 颜色 / 大小这些组件。刷怪蛋生成幼崽和放下刷怪蛋共用。
///
/// `Entity.applyComponentsFromItemStack` → each class's `applyImplicitComponents`: the name,
/// `custom_data`, then the variant / colour / size components of this kind. Shared by spawn
/// egg offspring and placing a spawn egg.
pub(crate) fn apply_components<'a>(
    mob: &mut Mob,
    resolve: &impl Fn(i32) -> Option<&'a ComponentValue>,
) {
    if let Some(ComponentValue::CustomName(name)) = resolve(kinds::CUSTOM_NAME) {
        mob.custom_name = Some(name.tag().clone());
    }
    if let Some(ComponentValue::CustomData(data)) = resolve(kinds::CUSTOM_DATA) {
        mob.passthrough
            .push(("data".into(), mc_bamboo_nbt::Tag::Compound(data.clone())));
    }
    match mob.mob_type {
        MobType::Cow | MobType::Chicken | MobType::Pig => apply_farm_variants(mob, resolve),
        MobType::Axolotl => {
            if let Some(ComponentValue::AxolotlVariant(variant)) = resolve(kinds::AXOLOTL_VARIANT) {
                mob.axolotl.variant = *variant;
            }
        }
        MobType::Cat => {
            if let Some(ComponentValue::CatVariant(variant)) = resolve(kinds::CAT_VARIANT) {
                mob.cat.variant = *variant;
            }
            if let Some(ComponentValue::CatSoundVariant(variant)) =
                resolve(kinds::CAT_SOUND_VARIANT)
            {
                mob.cat.sound_variant = *variant;
            }
            if let Some(ComponentValue::CatCollar(color)) = resolve(kinds::CAT_COLLAR) {
                mob.cat.collar = *color;
            }
        }
        MobType::Fox => {
            if let Some(ComponentValue::FoxVariant(variant)) = resolve(kinds::FOX_VARIANT) {
                mob.fox.variant = mob::fox::Variant::from_id(*variant);
            }
        }
        MobType::Horse => {
            if let Some(ComponentValue::HorseVariant(variant)) = resolve(kinds::HORSE_VARIANT)
                && let Some(equine) = mob.equine.as_mut()
            {
                equine.variant = (equine.variant & !255) | (variant & 255);
            }
        }
        MobType::Llama | MobType::TraderLlama => {
            if let Some(ComponentValue::LlamaVariant(variant)) = resolve(kinds::LLAMA_VARIANT)
                && let Some(equine) = mob.equine.as_mut()
            {
                equine.variant = *variant;
            }
        }
        MobType::Mooshroom => {
            if let Some(ComponentValue::MooshroomVariant(variant)) =
                resolve(kinds::MOOSHROOM_VARIANT)
            {
                mob.mooshroom.brown = *variant == 1;
            }
        }
        MobType::Rabbit => {
            if let Some(ComponentValue::RabbitVariant(variant)) = resolve(kinds::RABBIT_VARIANT) {
                mob::rabbit::set_variant(mob, mob::rabbit::Variant::from_id(*variant));
            }
        }
        MobType::Sheep => {
            if let Some(ComponentValue::SheepColor(color)) = resolve(kinds::SHEEP_COLOR) {
                mob::sheep::set_color(mob, DyeColor::from_id(*color));
            }
        }
        MobType::SulfurCube => {
            if let Some(ComponentValue::SulfurCubeContent(content)) =
                resolve(kinds::SULFUR_CUBE_CONTENT)
            {
                mob::sulfur_cube::set_content(mob, content);
            }
        }
        // `Villager` / `ZombieVillager.applyImplicitComponent`：换类型后
        // `setVillagerDataFinalized(true)`。
        // `Villager` / `ZombieVillager.applyImplicitComponent`: set the type, then
        // `setVillagerDataFinalized(true)`.
        MobType::Villager | MobType::ZombieVillager => {
            if let Some(ComponentValue::VillagerVariant(variant)) = resolve(kinds::VILLAGER_VARIANT)
            {
                mob.villager.kind = *variant;
                mob.villager.finalized = true;
            }
        }
        MobType::Frog => {
            if let Some(ComponentValue::FrogVariant(id)) = resolve(kinds::FROG_VARIANT)
                && let Some(variant) = registry_names::FROG_VARIANT
                    .get(*id as usize)
                    .and_then(|name| mob::frog::Variant::from_name(name))
            {
                mob.frog.variant = variant;
            }
        }
        MobType::Parrot => {
            if let Some(ComponentValue::ParrotVariant(variant)) = resolve(kinds::PARROT_VARIANT) {
                mob.parrot.variant = *variant;
            }
        }
        MobType::Shulker => {
            if let Some(ComponentValue::ShulkerColor(color)) = resolve(kinds::SHULKER_COLOR) {
                mob.shulker.color = *color as i8;
            }
        }
        MobType::ZombieNautilus => {
            if let Some(ComponentValue::ZombieNautilusVariant(variant)) =
                resolve(kinds::ZOMBIE_NAUTILUS_VARIANT)
            {
                mob.nautilus.variant = *variant;
            }
        }
        MobType::Salmon => {
            if let Some(ComponentValue::SalmonSize(size)) = resolve(kinds::SALMON_SIZE) {
                // `ByIdMap.continuous(..., CLAMP)`。
                mob.fish.variant = (*size).clamp(0, 2);
            }
        }
        MobType::TropicalFish => {
            let mut variant = mob.fish.variant;
            if let Some(ComponentValue::TropicalFishPattern(pattern)) =
                resolve(kinds::TROPICAL_FISH_PATTERN)
            {
                variant = (variant & !65535) | (pattern & 65535);
            }
            if let Some(ComponentValue::TropicalFishBaseColor(color)) =
                resolve(kinds::TROPICAL_FISH_BASE_COLOR)
            {
                variant = (variant & !(0xFF << 16)) | (color & 0xFF) << 16;
            }
            if let Some(ComponentValue::TropicalFishPatternColor(color)) =
                resolve(kinds::TROPICAL_FISH_PATTERN_COLOR)
            {
                variant = (variant & !(0xFF << 24)) | (color & 0xFF) << 24;
            }
            mob.fish.variant = variant;
        }
        MobType::Wolf => {
            if let Some(ComponentValue::WolfVariant(variant)) = resolve(kinds::WOLF_VARIANT) {
                mob.wolf.variant = *variant;
            }
            if let Some(ComponentValue::WolfSoundVariant(variant)) =
                resolve(kinds::WOLF_SOUND_VARIANT)
            {
                mob.wolf.sound_variant = *variant;
            }
            if let Some(ComponentValue::WolfCollar(color)) = resolve(kinds::WOLF_COLLAR) {
                mob.wolf.collar = *color;
            }
        }
        _ => {}
    }
}

fn apply_farm_variants<'a>(mob: &mut Mob, resolve: &impl Fn(i32) -> Option<&'a ComponentValue>) {
    let (coat, voices) = match mob.mob_type {
        MobType::Cow => (kinds::COW_VARIANT, kinds::COW_SOUND_VARIANT),
        MobType::Chicken => (kinds::CHICKEN_VARIANT, kinds::CHICKEN_SOUND_VARIANT),
        MobType::Pig => (kinds::PIG_VARIANT, kinds::PIG_SOUND_VARIANT),
        _ => return,
    };
    let coat = match resolve(coat) {
        Some(ComponentValue::CowVariant(id)) => registry_names::COW_VARIANT.get(*id as usize),
        Some(ComponentValue::ChickenVariant(id)) => {
            registry_names::CHICKEN_VARIANT.get(*id as usize)
        }
        Some(ComponentValue::PigVariant(id)) => registry_names::PIG_VARIANT.get(*id as usize),
        _ => None,
    };
    if let Some(variant) = coat.and_then(|name| CowVariant::from_name(name)) {
        mob.variant = variant;
    }
    let voice = match resolve(voices) {
        Some(ComponentValue::CowSoundVariant(id)) => {
            registry_names::COW_SOUND_VARIANT.get(*id as usize)
        }
        Some(ComponentValue::ChickenSoundVariant(id)) => {
            registry_names::CHICKEN_SOUND_VARIANT.get(*id as usize)
        }
        Some(ComponentValue::PigSoundVariant(id)) => {
            registry_names::PIG_SOUND_VARIANT.get(*id as usize)
        }
        _ => None,
    };
    if let Some(variant) = voice.and_then(|name| CowSoundVariant::from_name(name)) {
        mob.sound_variant = variant;
    }
}
