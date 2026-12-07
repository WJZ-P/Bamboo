//! 方块实体自己的存档键和按 `id` 造回具体类型的工厂。
//!
//! 官方 `BlockEntity.saveAdditional` 由 [`BlockEntity::write_additional`] 实现；容器、战利品表、
//! 名字、锁、合成器、讲台、命令方块这些在 `mc-bamboo-game` 的表里，由那一层补进同一个条目。
//! 这里只写六种会动的方块实体真正持有的键，以及 `Items`（`ItemStackWithSlot.CODEC`）。
//! 只保留存档态、没有行为的四种类型在 [`super::passive`]。

use mc_bamboo_core::{BlockPos, Direction};
use mc_bamboo_data::{BlockAncestor, blocks, registries, registries::block_entity_type as kinds};
use mc_bamboo_nbt::Tag;
use mc_bamboo_protocol::{
    components::archive::slots::{self, DecodedItems, SlottedItem},
    item::ItemStack,
};

use super::{
    passive::{PassiveBlockEntity, PassiveKind},
    tag::{self, Error, Result},
};
use crate::{
    BlockEntity, BlockState,
    behaviour::misc::{beacon::BeaconBlockEntity, creaking_heart_entity::CreakingHeartEntity},
    behaviour::{
        machines::{
            BrewingStandEntity, CampfireEntity, FurnaceEntity, PistonMoving, ShulkerBoxEntity,
            beehive_entity::BeehiveEntity, spawner::SpawnerBlockEntity,
        },
        trial_spawner::{TrialSpawner, TrialSpawnerBlockEntity},
        vault::{Vault, VaultBlockEntity},
    },
    hopper::HopperEntity,
    state::{OMINOUS, TRIAL_SPAWNER_STATE, VAULT_STATE, VaultState},
};

/// Bamboo 会实例化的会动的方块实体类型。读盘还认 [`PassiveKind`] 那四种只保留
/// 存档态的类型；其余 `id` 由调用方整条原样保留。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BlockEntityKind {
    Furnace,
    BlastFurnace,
    Smoker,
    BrewingStand,
    Hopper,
    ShulkerBox,
    Campfire,
    Piston,
    Beehive,
    CreakingHeart,
    Spawner,
    Beacon,
    Conduit,
    /// 末地折跃门。
    EndGateway,
}

impl BlockEntityKind {
    /// 按 NBT 里的 `id` 找类型。`minecraft:block_entity_type` 的注册名。
    pub fn from_name(name: &str) -> Option<Self> {
        Some(match name {
            "minecraft:furnace" => Self::Furnace,
            "minecraft:blast_furnace" => Self::BlastFurnace,
            "minecraft:smoker" => Self::Smoker,
            "minecraft:brewing_stand" => Self::BrewingStand,
            "minecraft:hopper" => Self::Hopper,
            "minecraft:shulker_box" => Self::ShulkerBox,
            "minecraft:campfire" => Self::Campfire,
            "minecraft:soul_campfire" => Self::Campfire,
            "minecraft:piston" => Self::Piston,
            "minecraft:beehive" => Self::Beehive,
            "minecraft:creaking_heart" => Self::CreakingHeart,
            "minecraft:mob_spawner" => Self::Spawner,
            "minecraft:beacon" => Self::Beacon,
            "minecraft:conduit" => Self::Conduit,
            "minecraft:end_gateway" => Self::EndGateway,
            _ => return None,
        })
    }

    pub fn from_id(id: i32) -> Option<Self> {
        registries::block_entity_type::name_of(id).and_then(Self::from_name)
    }

    /// 官方写进 `id` 的注册名。
    pub fn name(self) -> &'static str {
        match self {
            Self::Furnace => "minecraft:furnace",
            Self::BlastFurnace => "minecraft:blast_furnace",
            Self::Smoker => "minecraft:smoker",
            Self::BrewingStand => "minecraft:brewing_stand",
            Self::Hopper => "minecraft:hopper",
            Self::ShulkerBox => "minecraft:shulker_box",
            Self::Campfire => "minecraft:campfire",
            Self::Piston => "minecraft:piston",
            Self::Beehive => "minecraft:beehive",
            Self::CreakingHeart => "minecraft:creaking_heart",
            Self::Spawner => "minecraft:mob_spawner",
            Self::Beacon => "minecraft:beacon",
            Self::Conduit => "minecraft:conduit",
            Self::EndGateway => "minecraft:end_gateway",
        }
    }

    /// 每种会动的机器各造一次，测试用它盯住工厂分支不要漏。
    /// 只保留存档态的四种由 [`PassiveKind::ALL`] 单独覆盖。
    pub const ALL: [Self; 14] = [
        Self::Furnace,
        Self::BlastFurnace,
        Self::Smoker,
        Self::BrewingStand,
        Self::Hopper,
        Self::ShulkerBox,
        Self::Campfire,
        Self::Piston,
        Self::Beehive,
        Self::CreakingHeart,
        Self::Spawner,
        Self::Beacon,
        Self::Conduit,
        Self::EndGateway,
    ];
}

/// 官方 `BlockEntity.loadStatic` 的 Bamboo 版：按 `id` 造具体方块实体，再读自己的键。
///
/// `state` 用来选熔炉的配方种类；坏数据一律返回 [`Error`]，不 panic。
pub fn create_block_entity(
    id: &str,
    pos: BlockPos,
    state: BlockState,
    tag: &Tag,
) -> Result<Option<Box<dyn BlockEntity>>> {
    if id == "minecraft:brushable_block" {
        return Ok(state
            .is_a(mc_bamboo_data::BlockAncestor::BrushableBlock)
            .then(|| {
                Box::new(crate::brush::BrushableBlockEntity::read(pos, tag)) as Box<dyn BlockEntity>
            }));
    }
    if id == "minecraft:daylight_detector" {
        // 没有自己的键，只要 ticker。
        // No keys of its own; only the ticker.
        return Ok(Some(Box::new(
            crate::behaviour::machines::DaylightDetectorEntity::new(pos),
        )));
    }
    if id == "minecraft:sculk_catalyst" {
        return Ok(Some(Box::new(
            crate::behaviour::misc::sculk_catalyst::SculkCatalystEntity::read(pos, tag),
        )));
    }
    if id == "minecraft:vault" {
        // 官方 `loadAdditional`：`state` 来自方块状态，三份 codec 读同一条目。
        // The state comes from the block state; the three codecs read one entry.
        let vault = Vault::read(
            tag,
            state.try_get(VAULT_STATE).unwrap_or(VaultState::Inactive),
        );
        return Ok(Some(Box::new(VaultBlockEntity::new(pos, vault))));
    }
    if let Some(passive) = PassiveKind::from_name(id) {
        return Ok(Some(match passive {
            PassiveKind::SculkSensor | PassiveKind::CalibratedSculkSensor => Box::new(
                crate::behaviour::misc::sculk_entity::SculkSensorEntity::read(
                    pos,
                    passive == PassiveKind::CalibratedSculkSensor,
                    tag,
                )?,
            ),
            PassiveKind::SculkShrieker => Box::new(
                crate::behaviour::misc::sculk_shrieker::SculkShriekerEntity::read(pos, tag)?,
            ),
            _ => Box::new(PassiveBlockEntity::read(passive, pos, state, tag)?),
        }));
    }
    if id == "minecraft:trial_spawner" {
        // 官方 `loadAdditional`：`state` 和 `ominous` 来自方块状态，其余两组
        // codec 读同一条目。
        let spawner = TrialSpawner::read(tag, state.get(TRIAL_SPAWNER_STATE), state.get(OMINOUS));
        return Ok(Some(Box::new(TrialSpawnerBlockEntity::new(pos, spawner))));
    }
    let Some(kind) = BlockEntityKind::from_name(id) else {
        return Ok(None);
    };
    Ok(Some(match kind {
        BlockEntityKind::Furnace | BlockEntityKind::BlastFurnace | BlockEntityKind::Smoker => {
            let cooking = match kind {
                BlockEntityKind::Furnace => mc_bamboo_data::CookingKind::Smelting,
                BlockEntityKind::BlastFurnace => mc_bamboo_data::CookingKind::Blasting,
                _ => mc_bamboo_data::CookingKind::Smoking,
            };
            let mut entity = FurnaceEntity::new(pos, cooking);
            entity.set_data(0, tag::int_or(tag, "lit_time_remaining", 0));
            entity.set_data(1, tag::int_or(tag, "lit_total_time", 0));
            entity.set_data(2, tag::int_or(tag, "cooking_time_spent", 0));
            entity.set_data(3, tag::int_or(tag, "cooking_total_time", 0));
            let speed = tag::float_or(tag, "speed_multiplier", 1.0);
            let recipes = read_recipes_used(tag)?;
            entity.set_archive_values(speed, recipes);
            read_items_into(tag, entity.items().len(), |slot, stack| {
                entity.write_item(slot, stack);
            })?;
            Box::new(entity)
        }
        BlockEntityKind::BrewingStand => {
            let mut entity = BrewingStandEntity::new(pos);
            entity.set_data(0, tag::int_or(tag, "BrewTime", 0));
            entity.set_data(2, tag::int_or(tag, "total_brew_time", 400));
            entity.set_data(1, tag::int_or(tag, "Fuel", 0));
            entity.set_data(3, tag::int_or(tag, "total_fuel", 20));
            entity.set_speed_multiplier(tag::float_or(tag, "speed_multiplier", 1.0));
            read_items_into(tag, entity.items().len(), |slot, stack| {
                entity.set_item(slot, stack);
            })?;
            Box::new(entity)
        }
        BlockEntityKind::Hopper => {
            let mut entity = HopperEntity::new(pos);
            entity.set_cooldown_from_archive(tag::int_or(tag, "TransferCooldown", -1));
            Box::new(entity)
        }
        BlockEntityKind::ShulkerBox | BlockEntityKind::Campfire => {
            if kind == BlockEntityKind::ShulkerBox {
                Box::new(ShulkerBoxEntity::new(pos)) as Box<dyn BlockEntity>
            } else {
                let mut entity = CampfireEntity::new(pos);
                read_items_into(tag, 4, |slot, stack| entity.set_item(slot, stack))?;
                let times = tag::int_array(tag, "CookingTimes");
                let totals = tag::int_array(tag, "CookingTotalTimes");
                for slot in 0..8 {
                    let value = if slot < 4 {
                        times.get(slot).copied().unwrap_or(0)
                    } else {
                        totals.get(slot - 4).copied().unwrap_or(0)
                    };
                    entity.set_data(slot, value);
                }
                Box::new(entity)
            }
        }
        BlockEntityKind::Beehive => Box::new(BeehiveEntity::read(pos, tag)) as Box<dyn BlockEntity>,
        BlockEntityKind::CreakingHeart => Box::new(CreakingHeartEntity::read(pos, tag)),
        BlockEntityKind::Spawner => {
            Box::new(SpawnerBlockEntity::read(pos, tag)) as Box<dyn BlockEntity>
        }
        BlockEntityKind::Beacon => Box::new(BeaconBlockEntity::read(pos, tag)),
        BlockEntityKind::Conduit => {
            Box::new(crate::behaviour::misc::conduit_entity::ConduitBlockEntity::read(pos, tag))
        }
        BlockEntityKind::EndGateway => {
            Box::new(crate::behaviour::misc::end_gateway::EndGatewayBlockEntity::read(pos, tag))
        }
        BlockEntityKind::Piston => {
            let moved = match tag::field(tag, "blockState") {
                Some(value) => tag::decode_block_state(value)?,
                None => BlockState::AIR,
            };
            let direction = Direction::from_id(i32::from(tag::byte_or(tag, "facing", 0)));
            let extending = tag::bool_or(tag, "extending", false);
            let source = tag::bool_or(tag, "source", false);
            let mut entity = PistonMoving::new(pos, moved, direction, extending, source);
            entity.set_archive_progress(tag::float_or(tag, "progress", 0.0));
            Box::new(entity)
        }
    }))
}

/// 一个会动的方块实体写入自己的键。容器、名字、锁等由游戏层补。
pub fn write_block_entity_additional(entity: &dyn BlockEntity) -> Result<Vec<(String, Tag)>> {
    entity.write_additional()
}

/// 官方 `ContainerHelper.saveAllItems`：`Items` 是带 `Slot` 的列表。
/// `keep_empty` 为真时空列表也写 `[]`（潜影盒之外都是），否则不写这个键。
pub fn items_tag(items: &[ItemStack]) -> Result<Tag> {
    let slotted: Vec<SlottedItem> = items
        .iter()
        .enumerate()
        .filter(|(_, stack)| !stack.is_empty())
        .map(|(slot, stack)| SlottedItem {
            slot: slot as i32,
            stack: stack.clone(),
        })
        .collect();
    slots::encode_list(&slotted).map_err(|error| Error::new(error.to_string()))
}

/// 官方 `ContainerHelper.loadAllItems`：越界槽位和坏条目跳过，重复的槽位后一条覆盖前一条。
/// 空容器不写 `Items` 时 `tag::field` 返回 `None`，按空列表处理。
pub fn read_items(tag: &Tag, size: usize) -> Result<Vec<ItemStack>> {
    let mut out = vec![ItemStack::empty(); size];
    read_items_into(tag, size, |slot, stack| out[slot] = stack)?;
    Ok(out)
}

fn read_items_into(tag: &Tag, size: usize, mut emit: impl FnMut(usize, ItemStack)) -> Result<()> {
    let empty = Tag::List(Vec::new());
    let list = tag::field(tag, "Items").unwrap_or(&empty);
    let DecodedItems { items, problems: _ } = slots::decode_list(list, size);
    for item in items {
        emit(item.slot as usize, item.stack);
    }
    Ok(())
}

/// `RecipesUsed` 是 `unboundedMap(Recipe.KEY_CODEC, Codec.INT)`，键是配方标识符。
fn read_recipes_used(tag: &Tag) -> Result<Vec<(String, i32)>> {
    let Some(Tag::Compound(values)) = tag::field(tag, "RecipesUsed") else {
        return Ok(Vec::new());
    };
    let mut out = Vec::new();
    for (name, value) in values {
        let Ok(key) = mc_bamboo_protocol::components::cursor::parse_identifier(name) else {
            continue;
        };
        out.push((key, tag::java_i32(value)?));
    }
    Ok(out)
}

/// 官方 `CrafterBlockEntity` 的禁用槽掩码、倒计时和 `triggered`（第二段由游戏层调用）。
pub fn crafter_disabled_slots(mask: u16) -> Tag {
    Tag::IntArray((0..9).filter(|slot| mask & (1 << slot) != 0).collect())
}

/// 官方 `Direction.LEGACY_ID_CODEC`，0..5 与 `Direction` 的判别值一致。
pub fn legacy_direction(tag: &Tag) -> Direction {
    Direction::from_id(i32::from(tag::byte_or(tag, "facing", 0)))
}

/// `id` 必须是 `minecraft:block_entity_type` 里的合法名字。
pub fn valid_block_entity_id(name: &str) -> bool {
    registries::block_entity_type::by_name(name).is_some()
}

/// `state` 是否属于 `kind` 允许的方块，读盘时用来决定要不要丢掉原样保留的条目。
pub fn state_matches(state: BlockState, id: &str) -> bool {
    let Some(kind) = registries::block_entity_type::by_name(id) else {
        return false;
    };
    match kind {
        kinds::FURNACE | kinds::BLAST_FURNACE | kinds::SMOKER => {
            state.is(blocks::FURNACE) || state.is(blocks::BLAST_FURNACE) || state.is(blocks::SMOKER)
        }
        kinds::BREWING_STAND => state.is(blocks::BREWING_STAND),
        kinds::HOPPER => state.is(blocks::HOPPER),
        kinds::SHULKER_BOX => state
            .class()
            .ancestors()
            .contains(&BlockAncestor::ShulkerBoxBlock),
        kinds::CAMPFIRE => state.is(blocks::CAMPFIRE) || state.is(blocks::SOUL_CAMPFIRE),
        kinds::PISTON => state.is(blocks::MOVING_PISTON),
        kinds::BEEHIVE => state.is(blocks::BEEHIVE) || state.is(blocks::BEE_NEST),
        kinds::CREAKING_HEART => state.is(blocks::CREAKING_HEART),
        kinds::MOB_SPAWNER => state.is(blocks::SPAWNER),
        kinds::BEACON => state.is(blocks::BEACON),
        kinds::CONDUIT => state.is(blocks::CONDUIT),
        _ => true,
    }
}
