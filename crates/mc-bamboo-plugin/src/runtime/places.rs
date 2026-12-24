//! 事件记录里写着位置的那几个字段，给 `listen_in` 判断在不在自己的区域里。
//! The fields of event records that hold positions, for `listen_in` to compare with regions.
use super::abi::{self, BlockPos, Handle};
use std::mem::offset_of;

/// 一处位置在记录里的偏移。 / Offset of one position within a record.
#[derive(Clone, Copy)]
enum Spot {
    /// 维度、方块坐标 / Dimension and block.
    Block(usize, usize),
    /// `Location`。 / A `Location`.
    At(usize),
    /// 维度、两个角（含） / Dimension and both corners, inclusive.
    Box(usize, usize, usize),
    /// 维度、区块 x、z / Dimension, chunk x and z.
    Chunk(usize, usize, usize),
    /// 维度、`BlockChange` 指针、条数 / Dimension, `BlockChange` pointer and count.
    Changes(usize, usize, usize),
}

macro_rules! places {
    ($($event:ident: $kind:ident [$($pos:ident)*] [$($at:ident)*] [$($entity:ident)*],)*) => {
        const fn spots(kind: u16) -> &'static [Spot] {
            match kind {
                $(abi::$kind => &[
                    $(Spot::Block(offset_of!(abi::$event, dimension), offset_of!(abi::$event, $pos)),)*
                    $(Spot::At(offset_of!(abi::$event, $at)),)*
                    $(Spot::At(offset_of!(abi::$event, $entity) + offset_of!(abi::EntitySubject, location)),)*
                ],)*
                abi::PORTAL_CREATE => &[Spot::Box(
                    offset_of!(abi::PortalCreate, dimension),
                    offset_of!(abi::PortalCreate, min),
                    offset_of!(abi::PortalCreate, max),
                )],
                abi::CHUNK_DELIVERED => &[Spot::Chunk(
                    offset_of!(abi::ChunkDelivered, dimension),
                    offset_of!(abi::ChunkDelivered, x),
                    offset_of!(abi::ChunkDelivered, z),
                )],
                abi::CHUNK_RECLAIMED => &[Spot::Chunk(
                    offset_of!(abi::ChunkReclaimed, dimension),
                    offset_of!(abi::ChunkReclaimed, x),
                    offset_of!(abi::ChunkReclaimed, z),
                )],
                abi::BLOCK_CHANGES => &[Spot::Changes(
                    offset_of!(abi::BlockChanges, dimension),
                    offset_of!(abi::BlockChanges, changes),
                    offset_of!(abi::BlockChanges, count),
                )],
                _ => &[],
            }
        }
    };
}
places! {
    BlockBreak: BLOCK_BREAK [pos] [] [],
    BlockPlace: BLOCK_PLACE [pos] [] [],
    BucketFill: BUCKET_FILL [pos] [] [],
    BucketEmpty: BUCKET_EMPTY [pos] [] [],
    UseBlock: USE_BLOCK [pos] [] [],
    UseAir: USE_AIR [pos] [] [],
    UseEntity: USE_ENTITY [pos] [] [],
    SignEdit: SIGN_EDIT [pos] [] [],
    MoveBlock: MOVE_BLOCK [] [from to] [],
    MoveChunk: MOVE_CHUNK [] [from to] [],
    PlayerTeleport: PLAYER_TELEPORT [] [from to] [],
    ChangeDimension: CHANGE_DIMENSION [] [from to] [],
    PlayerRespawn: PLAYER_RESPAWN [] [location] [],
    ContainerOpen: CONTAINER_OPEN [pos] [] [],
    ContainerClose: CONTAINER_CLOSE [pos] [] [],
    EntitySpawn: ENTITY_SPAWN [] [] [subject],
    EntityRemove: ENTITY_REMOVE [] [] [subject],
    EntityHurt: ENTITY_HURT [] [] [subject],
    EntityDeath: ENTITY_DEATH [] [] [subject],
    PlayerAttackEntity: PLAYER_ATTACK_ENTITY [] [] [subject],
    EntityTame: ENTITY_TAME [] [] [subject],
    EntityBreed: ENTITY_BREED [] [] [subject],
    ProjectileHit: PROJECTILE_HIT [] [] [subject],
    TargetChange: TARGET_CHANGE [] [] [subject],
    BlockExplode: BLOCK_EXPLODE [] [location] [],
    PistonMove: PISTON_MOVE [pos] [] [],
    FluidFlow: FLUID_FLOW [from to] [] [],
    BlockBurn: BLOCK_BURN [fire pos] [] [],
    FireSpread: FIRE_SPREAD [fire pos] [] [],
    BlockGrow: BLOCK_GROW [pos] [] [],
    BlockSpread: BLOCK_SPREAD [source pos] [] [],
    LeavesDecay: LEAVES_DECAY [pos] [] [],
    BlockForm: BLOCK_FORM [pos] [] [],
    BlockFade: BLOCK_FADE [pos] [] [],
    EntityChangeBlock: ENTITY_CHANGE_BLOCK [pos] [] [],
    BlockFertilize: BLOCK_FERTILIZE [pos] [] [],
    MoistureChange: MOISTURE_CHANGE [pos] [] [],
    SpongeAbsorb: SPONGE_ABSORB [pos] [] [],
    CauldronLevelChange: CAULDRON_LEVEL_CHANGE [pos] [] [],
    BlockTeleport: BLOCK_TELEPORT [from to] [] [],
    BlockIgnite: BLOCK_IGNITE [pos] [] [],
    TntPrime: TNT_PRIME [pos] [] [],
    StructureGrow: STRUCTURE_GROW [pos] [] [],
    FluidLevelChange: FLUID_LEVEL_CHANGE [pos] [] [],
    BlockDispense: BLOCK_DISPENSE [pos] [] [],
    FurnaceBurn: FURNACE_BURN [pos] [] [],
    BlockCook: BLOCK_COOK [pos] [] [],
    Brew: BREW [pos] [] [],
    InventoryMoveItem: INVENTORY_MOVE_ITEM [from to] [] [],
    NotePlay: NOTE_PLAY [pos] [] [],
    BellRing: BELL_RING [pos] [] [],
    BlockReceiveGameEvent: BLOCK_RECEIVE_GAME_EVENT [pos] [] [],
    BlockExp: BLOCK_EXP [pos] [] [],
    BlockDropItem: BLOCK_DROP_ITEM [pos] [] [],
    CookStart: COOK_START [pos] [] [],
    FurnaceExtract: FURNACE_EXTRACT [pos] [] [],
    BrewingFuel: BREWING_FUEL [pos] [] [],
    InventoryPickupItem: INVENTORY_PICKUP_ITEM [pos] [] [],
    BlockDispenseArmor: BLOCK_DISPENSE_ARMOR [pos] [] [],
    BlockShearEntity: BLOCK_SHEAR_ENTITY [pos] [] [],
    CrafterCraft: CRAFTER_CRAFT [pos] [] [],
    CompostItem: COMPOST_ITEM [pos] [] [],
    SpawnerSpawn: SPAWNER_SPAWN [pos] [location] [],
    BeaconEffect: BEACON_EFFECT [pos] [] [],
    BlockDispenseLoot: BLOCK_DISPENSE_LOOT [pos] [] [],
    VaultChangeState: VAULT_CHANGE_STATE [pos] [] [],
    EntityReceiveGameEvent: ENTITY_RECEIVE_GAME_EVENT [] [location] [],
    BlockDamage: BLOCK_DAMAGE [pos] [] [],
    BlockDamageAbort: BLOCK_DAMAGE_ABORT [pos] [] [],
    BlockCanBuild: BLOCK_CAN_BUILD [pos] [] [],
    PlayerHarvestBlock: PLAYER_HARVEST_BLOCK [pos] [] [],
    PlayerBedEnter: PLAYER_BED_ENTER [pos] [] [],
    PlayerBedLeave: PLAYER_BED_LEAVE [pos] [] [],
    ExplosionPrime: EXPLOSION_PRIME [] [location] [],
    EntityPortal: ENTITY_PORTAL [] [location] [],
    EntityPickupItem: ENTITY_PICKUP_ITEM [] [] [subject],
    EntityTeleport: ENTITY_TELEPORT [] [to] [subject],
    EntityCombust: ENTITY_COMBUST [] [] [subject],
    ItemDespawn: ITEM_DESPAWN [] [] [subject],
    ItemMerge: ITEM_MERGE [] [] [subject],
    EntityResurrect: ENTITY_RESURRECT [] [] [subject],
    EnchantItem: ENCHANT_ITEM [pos] [] [],
    StonecutterSelect: STONECUTTER_SELECT [pos] [] [],
    LoomSelect: LOOM_SELECT [pos] [] [],
    PrepareEnchant: PREPARE_ENCHANT [pos] [] [],
    LecternTake: LECTERN_TAKE [pos] [] [],
    PlayerMove: PLAYER_MOVE [] [from to] [],
    InventorySearch: INVENTORY_SEARCH [origin target] [] [],
    PlayerJump: PLAYER_JUMP [] [from to] [],
    PlayerOpenSign: PLAYER_OPEN_SIGN [pos] [] [],
    EntityUnleash: ENTITY_UNLEASH [] [] [subject],
    EntityPotionEffect: ENTITY_POTION_EFFECT [] [] [subject],
    EntityKnockback: ENTITY_KNOCKBACK [] [] [subject],
    EntityDropItem: ENTITY_DROP_ITEM [] [] [subject],
    EntityToggleGlide: ENTITY_TOGGLE_GLIDE [] [] [subject],
    EntityToggleSwim: ENTITY_TOGGLE_SWIM [] [] [subject],
    EntityInteract: ENTITY_INTERACT [pos] [] [],
    PlayerSetSpawn: PLAYER_SET_SPAWN [pos] [] [],
    PotionSplash: POTION_SPLASH [] [] [subject],
    LingeringPotionSplash: LINGERING_POTION_SPLASH [] [] [subject],
    AreaEffectCloudApply: AREA_EFFECT_CLOUD_APPLY [] [] [subject],
    ExpBottle: EXP_BOTTLE [] [] [subject],
    FireworkExplode: FIREWORK_EXPLODE [] [] [subject],
    EntityPlace: ENTITY_PLACE [] [location] [],
    SheepDyeWool: SHEEP_DYE_WOOL [] [] [subject],
    SheepRegrowWool: SHEEP_REGROW_WOOL [] [] [subject],
    SlimeSplit: SLIME_SPLIT [] [] [subject],
    CreeperPower: CREEPER_POWER [] [] [subject],
    PigZap: PIG_ZAP [] [] [subject],
    StriderTemperatureChange: STRIDER_TEMPERATURE_CHANGE [] [] [subject],
    BatToggleSleep: BAT_TOGGLE_SLEEP [] [] [subject],
    PiglinBarter: PIGLIN_BARTER [] [] [subject],
    VillagerCareerChange: VILLAGER_CAREER_CHANGE [] [] [subject],
    VillagerAcquireTrade: VILLAGER_ACQUIRE_TRADE [] [] [subject],
    VillagerReplenishTrade: VILLAGER_REPLENISH_TRADE [] [] [subject],
    HorseJump: HORSE_JUMP [] [] [subject],
    EntityEnterLoveMode: ENTITY_ENTER_LOVE_MODE [] [] [subject],
    EntitySpellCast: ENTITY_SPELL_CAST [] [] [subject],
    PlayerFlowerPotManipulate: PLAYER_FLOWER_POT_MANIPULATE [pos] [] [],
    EntityHealthChange: ENTITY_HEALTH_CHANGE [] [] [subject],
    EntityAirChange: ENTITY_AIR_CHANGE [] [] [subject],
    EntityFreezeChange: ENTITY_FREEZE_CHANGE [] [] [subject],
    EntityBurningChange: ENTITY_BURNING_CHANGE [] [] [subject],
    EntityGroundChange: ENTITY_GROUND_CHANGE [] [] [subject],
    EntityAggressionChange: ENTITY_AGGRESSION_CHANGE [] [] [subject],
    EntityBabyChange: ENTITY_BABY_CHANGE [] [] [subject],
    EntityWaterChange: ENTITY_WATER_CHANGE [] [] [subject],
    EntityArrowCountChange: ENTITY_ARROW_COUNT_CHANGE [] [] [subject],
    EntityStingerCountChange: ENTITY_STINGER_COUNT_CHANGE [] [] [subject],
    EntityFlagsChange: ENTITY_FLAGS_CHANGE [] [] [subject],
    EntityEquipmentChange: ENTITY_EQUIPMENT_CHANGE [] [] [subject],
    EntityAttributeChange: ENTITY_ATTRIBUTE_CHANGE [] [] [subject],
    EntityDrops: ENTITY_DROPS [] [] [subject],
    EntityLoaded: ENTITY_LOADED [] [] [subject],
    ContainerChange: CONTAINER_CHANGE [pos] [] [],
    RegionCross: REGION_CROSS [] [from to] [],
}

/// 记录里有坐标，能按区域听。 / The record has coordinates, so regions can bound it.
pub(super) const fn located(kind: u16) -> bool {
    !spots(kind).is_empty()
}

/// 记录里有一处位置让 `inside(维度, 最小角, 最大角)` 说是就算在里面，两个角都含。
/// True when `inside(dimension, low, high)`, corners inclusive, holds for any position of the
/// record.
///
/// # Safety
/// `event` 指向一份完整的 `kind` 记录，里面的视图有效。
/// `event` points to a whole record of `kind` whose views are valid.
pub(super) unsafe fn any(
    kind: u16,
    event: *const u8,
    mut inside: impl FnMut(Handle, BlockPos, BlockPos) -> bool,
) -> bool {
    // 偏移来自 `offset_of!`，对齐和类型都对得上。 / Offsets come from `offset_of!`, so types match.
    unsafe fn field<T: Copy>(event: *const u8, offset: usize) -> T {
        unsafe { event.add(offset).cast::<T>().read() }
    }
    spots(kind).iter().any(|&spot| unsafe {
        match spot {
            Spot::Block(dim, pos) => {
                let pos = field(event, pos);
                inside(field(event, dim), pos, pos)
            }
            Spot::At(at) => {
                let at: abi::Location = field(event, at);
                let pos = BlockPos {
                    x: at.x.floor() as i32,
                    y: at.y.floor() as i32,
                    z: at.z.floor() as i32,
                };
                inside(at.dimension, pos, pos)
            }
            Spot::Box(dim, low, high) => {
                inside(field(event, dim), field(event, low), field(event, high))
            }
            Spot::Chunk(dim, x, z) => {
                let (x, z): (i32, i32) = (field(event, x), field(event, z));
                let low = BlockPos {
                    x: x * 16,
                    y: i32::MIN,
                    z: z * 16,
                };
                let high = BlockPos {
                    x: low.x + 15,
                    y: i32::MAX,
                    z: low.z + 15,
                };
                inside(field(event, dim), low, high)
            }
            Spot::Changes(dim, changes, count) => {
                let (dim, count): (Handle, u32) = (field(event, dim), field(event, count));
                let changes: *const abi::BlockChange = field(event, changes);
                count != 0
                    && std::slice::from_raw_parts(changes, count as usize)
                        .iter()
                        .any(|change| inside(dim, change.pos, change.pos))
            }
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_position_of_a_record_counts() {
        let pos = |x| BlockPos { x, y: 1, z: 2 };
        let flow = abi::FluidFlow {
            dimension: 1,
            from: pos(3),
            to: pos(4),
            ..Default::default()
        };
        let mut seen = Vec::new();
        let record = (&raw const flow).cast();
        let found = unsafe {
            any(abi::FLUID_FLOW, record, |dim, low, high| {
                assert_eq!((dim, low), (1, high));
                seen.push(low.x);
                low.x == 4
            })
        };
        assert!(found);
        assert_eq!(seen, [3, 4]);
        let hurt = abi::EntityHurt {
            subject: abi::EntitySubject {
                location: abi::Location {
                    dimension: 2,
                    x: -0.5,
                    y: 64.9,
                    z: 7.,
                },
                ..Default::default()
            },
            ..Default::default()
        };
        let wanted = BlockPos { x: -1, y: 64, z: 7 };
        assert!(unsafe {
            any(abi::ENTITY_HURT, (&raw const hurt).cast(), |dim, low, _| {
                (dim, low) == (2, wanted)
            })
        });
        let chunk = abi::ChunkDelivered {
            x: -1,
            z: 2,
            ..Default::default()
        };
        assert!(unsafe {
            let record = (&raw const chunk).cast();
            any(abi::CHUNK_DELIVERED, record, |_, low, high| {
                (low.x, high.x, low.z, high.z) == (-16, -1, 32, 47)
            })
        });
    }

    #[test]
    fn records_without_coordinates_cannot_be_bounded() {
        for kind in [
            abi::PLAYER_JOIN,
            abi::PLAYER_CHAT,
            abi::WEATHER_CHANGE,
            abi::PLAYER_HURT,
            abi::PLAYER_LEASH_ENTITY,
            abi::EVENT_COUNT as u16,
        ] {
            assert!(!located(kind), "{kind}");
        }
        for kind in [abi::BLOCK_BREAK, abi::MOVE_BLOCK, abi::BLOCK_CHANGES] {
            assert!(located(kind), "{kind}");
        }
    }
}
