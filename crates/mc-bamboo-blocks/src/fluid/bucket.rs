//! `BucketItem` 和 `MobBucketItem` 的 `use`：用空桶舀，用装满的桶倒。
//!
//! 桶不覆盖 `useOn`，点方块时方块不接，官方的客户端接着发 `use_item`，服务端从眼睛看出去找目标，
//! 所以这里只有 [`use_item`](crate::use_item) 一个入口。细雪桶是方块物品，放置在 `placement` 里。
//! 倒和舀都只记下 `Effect`，游戏层按 `ItemUtils.createFilledResult` 交还物品。
//!
//! Pouring and scooping only record an `Effect`. The game layer hands the item back with
//! `ItemUtils.createFilledResult`.

use mc_bamboo_core::{BlockPos, Vec3};
use mc_bamboo_data::{BlockAncestor, BlockClass, items, sounds};

use super::Fluid;
use crate::{
    context::{Actor, BlockHit},
    interact::InteractionResult,
    level::Effect,
    state::{BlockState, LEVEL, LIT, WATERLOGGED},
    world::{ClipFluid, UPDATE_ALL_IMMEDIATE, UPDATE_LIMIT, World},
};

/// 一种桶。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Bucket {
    /// `content`：桶里的流体，空桶和装着硫磺立方的桶是 `None`。
    /// The fluid inside. `None` for an empty bucket and for the sulfur-cube bucket.
    pub content: Option<Fluid>,
    /// `MobBucketItem`：桶里还有一只生物。这个世界没有实体，倒出来的只有水。
    /// `MobBucketItem`: the bucket also holds a mob. This world has no entities, so only the water comes out.
    pub mob: bool,
    /// `playEmptySound` 的音效，生成器从官方导出。
    /// The `playEmptySound` event, exported from official by the generator.
    pub empty_sound: u16,
    /// `SoundSource` 的序号。生物桶是 `NEUTRAL`，其余是 `BLOCKS`。
    /// `SoundSource` ordinal. `NEUTRAL` for a mob bucket, `BLOCKS` otherwise.
    pub empty_source: u8,
}

impl Bucket {
    /// 这个物品是哪种桶，不是 `BucketItem` 时是 `None`。
    pub const fn of(item: i32) -> Option<Self> {
        let (content, mob) = match item {
            items::BUCKET => (None, false),
            items::WATER_BUCKET => (Some(Fluid::Water), false),
            items::LAVA_BUCKET => (Some(Fluid::Lava), false),
            items::PUFFERFISH_BUCKET
            | items::SALMON_BUCKET
            | items::COD_BUCKET
            | items::TROPICAL_FISH_BUCKET
            | items::AXOLOTL_BUCKET
            | items::TADPOLE_BUCKET => (Some(Fluid::Water), true),
            items::SULFUR_CUBE_BUCKET => (None, true),
            _ => return None,
        };
        let facts = items::ITEMS[item as usize];
        // 注册表 ID 和来源序号都落在 u16 / u8 里，生成器写出来的就是这两个数。
        // The registry id and the source ordinal fit in u16 / u8. The generator writes those numbers.
        let Some(empty_sound) = facts.empty_sound else {
            return None;
        };
        let Some(empty_source) = facts.empty_source else {
            return None;
        };
        let empty_sound = empty_sound as u16;
        let empty_source = empty_source as u8;
        Some(Self {
            content,
            mob,
            empty_sound,
            empty_source,
        })
    }

    /// `getFluidContext`：空桶的视线停在源头上，别的桶穿过流体。
    const fn clip_fluid(self) -> ClipFluid {
        if self.content.is_none() && !self.mob {
            ClipFluid::SourceOnly
        } else {
            ClipFluid::None
        }
    }
}

/// 桶实际作用格的原状态和拟写状态。蒸发或只放出生物时两者相同。
/// Resolved bucket target before side effects. Evaporation and fluidless releases keep its state.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BucketChange {
    /// 作用格 / Affected cell.
    pub pos: BlockPos,
    /// 原状态 / Current state.
    pub previous: BlockState,
    /// 拟写状态 / Proposed state.
    pub proposed: BlockState,
}

pub(crate) type BucketCheck = fn(&mut World, BucketChange) -> bool;

/// `BucketItem.use`。
pub(crate) fn use_bucket(
    world: &mut World,
    actor: &Actor,
    hand: mc_bamboo_core::Hand,
    bucket: Bucket,
    stack: Option<&mc_bamboo_protocol::item::ItemStack>,
    check: Option<impl FnOnce(&mut World, BucketChange) -> bool>,
) -> InteractionResult {
    let (from, to) = actor.view_segment();
    let Some(hit) = world.clip(from, to, bucket.clip_fluid(), actor.main_hand) else {
        return InteractionResult::Pass;
    };
    let pos = hit.pos;
    // `level.mayInteract(player, pos)`：出生点保护和世界边界。创造模式的 `mayUseItemAt`
    // 总是真。
    // `level.mayInteract(player, pos)`: spawn protection and the world border. Creative
    // `mayUseItemAt` is always true.
    if !world.player_may_interact(actor.uid, pos) {
        return InteractionResult::Fail;
    }
    if bucket.content.is_none() && !bucket.mob {
        return pick_up(world, actor, pos, hand, check);
    }
    let clicked = world.block_state(pos);
    let into_clicked =
        clicked.is_a(BlockAncestor::LiquidBlockContainer) && bucket.content == Some(Fluid::Water);
    let place_pos = if into_clicked {
        pos
    } else {
        pos.relative(hit.face)
    };
    if empty_contents(
        world,
        actor.secondary_use,
        Some(actor.uid),
        bucket,
        place_pos,
        Some(hit),
        check,
    ) {
        // `checkExtraContent`：水倒成功后把桶里的生物放出来，位置是外层的 `placePos`
        // （官方即使在水落进旁边那格时也用外层坐标）。
        // `checkExtraContent`: the mob comes out after a successful pour, at the outer
        // `placePos` even when the water itself landed beside it.
        if bucket.mob {
            crate::entity::mob::bucketable::check_extra_content(
                world,
                actor.item_in(hand),
                stack,
                place_pos,
                Some(actor.uid),
            );
        }
        world.push_effect(Effect::EmptiedBucket { hand });
        return InteractionResult::Success;
    }
    InteractionResult::Fail
}

/// 空桶舀起 `pos` 的东西。
fn pick_up(
    world: &mut World,
    actor: &Actor,
    pos: BlockPos,
    hand: mc_bamboo_core::Hand,
    check: Option<impl FnOnce(&mut World, BucketChange) -> bool>,
) -> InteractionResult {
    let state = world.block_state(pos);
    if !state.is_a(BlockAncestor::BucketPickup) {
        return InteractionResult::Fail;
    }
    // `BucketPickup.getPickupSound`，生成器写在方块上。`ifPresent`：没有声音就不放。
    // `BucketPickup.getPickupSound`, stored on the block by the generator. No sound means silence.
    if let Some(check) = check {
        let proposed = match state.try_get(WATERLOGGED) {
            Some(true) => state.with(WATERLOGGED, false),
            Some(false) => return InteractionResult::Fail,
            None if state.is_a(BlockAncestor::LiquidBlock) && state.get(LEVEL) != 0 => {
                return InteractionResult::Fail;
            }
            None => BlockState::AIR,
        };
        if !check(
            world,
            BucketChange {
                pos,
                previous: state,
                proposed,
            },
        ) {
            return InteractionResult::Fail;
        }
    }
    let pickup_sound = state.block().pickup_sound;
    let taken = state.pickup_block(world, pos, true);
    if taken == items::AIR {
        return InteractionResult::Fail;
    }
    world.push_effect(Effect::FilledBucket { item: taken, hand });
    if let Some(sound) = pickup_sound {
        // 官方的 `player.playSound`：`PLAYERS` 来源，在玩家脚下，跳过这名玩家。
        // `Player.playSound`: source `PLAYERS`, at the player's feet, skipping that player.
        world.play_sound(
            actor.position,
            u16::try_from(sound).expect("音效事件的注册表 ID 在 u16 范围内"),
            sounds::PLAYERS,
            1.0,
            1.0,
            true,
        );
    }
    // `level.gameEvent(player, FLUID_PICKUP, pos)`：放完舀起的声音之后，位置是视线点到的那格。
    // After the pickup sound, at the block the view ray hit.
    world.game_event_at_block(
        crate::game_event::GameEvent::FluidPickup,
        pos,
        Some(actor.uid),
        None,
    );
    InteractionResult::Success
}

/// `playEmptySound`：音效和来源都在物品上，生物桶是 `NEUTRAL`，其余是 `BLOCKS`。
/// 坐标是方块中心。玩家倒的时候跳过这名玩家，发射器的 `user` 是 null，谁都不跳过。
/// `BucketItem.playEmptySound` 放完声音从 `user` 发 `FLUID_PLACE`；`MobBucketItem` 覆写的
/// 版本只放声音。
///
/// The event and the source come from the item. A mob bucket uses `NEUTRAL`, the rest `BLOCKS`.
/// The position is the block centre. A player pour skips that player. A dispenser's `user` is
/// null, so nobody is skipped. `BucketItem.playEmptySound` then emits `FLUID_PLACE` from
/// `user`; the `MobBucketItem` override only plays the sound.
fn play_empty_sound(
    world: &mut World,
    pos: BlockPos,
    bucket: Bucket,
    user: Option<crate::entity::EntityUid>,
) {
    let source = sounds::SoundSource::from_id(bucket.empty_source);
    if user.is_some() {
        world.play_sound_except(pos, bucket.empty_sound, source, 1.0, 1.0);
    } else {
        world.play_sound(
            Vec3::new(
                f64::from(pos.x) + 0.5,
                f64::from(pos.y) + 0.5,
                f64::from(pos.z) + 0.5,
            ),
            bucket.empty_sound,
            source,
            1.0,
            1.0,
            false,
        );
    }
    if !bucket.mob {
        world.game_event_at_block(crate::game_event::GameEvent::FluidPlace, pos, user, None);
    }
}

/// `DispenserBlock` 里满桶的 `emptyContents(null, level, target, null)`。
///
/// `emptyContents(null, level, target, null)` from a dispenser's filled-bucket behaviour.
pub(crate) fn empty_from_dispenser(
    world: &mut World,
    item_id: i32,
    stack: &mc_bamboo_protocol::item::ItemStack,
    pos: BlockPos,
) -> bool {
    let Some(bucket) = Bucket::of(item_id) else {
        return false;
    };
    let placed = empty_contents(world, false, None, bucket, pos, None, None::<BucketCheck>);
    // `DispenseItemBehavior` 在倒成功之后调 `checkExtraContent`。
    // The dispense behaviour calls `checkExtraContent` after a successful pour.
    if placed && bucket.mob {
        crate::entity::mob::bucketable::check_extra_content(world, item_id, Some(stack), pos, None);
    }
    placed
}

/// `emptyContents`：把桶里的东西倒在 `pos`。`hit` 是视线的结果，倒不进去时改倒在它的面外面一格，
/// 那次调用 `hit` 是空的。
///
/// 有玩家来源时向 `canPlaceLiquid` 传真。`shift` 是玩家的潜行。发射器两样都是假，`hit` 是空的。
///
/// A player source sets the player flag for `canPlaceLiquid`. `shift` is the player's sneak. A dispenser passes
/// false for both and a null `hit`.
fn empty_contents(
    world: &mut World,
    shift: bool,
    user: Option<crate::entity::EntityUid>,
    bucket: Bucket,
    pos: BlockPos,
    hit: Option<BlockHit>,
    check: Option<impl FnOnce(&mut World, BucketChange) -> bool>,
) -> bool {
    // 空桶不是 `FlowingFluid`，倒不出东西。硫磺立方桶的 `content` 是 `Fluids.EMPTY`，
    // `MobBucketItem.emptyContents` 只放 `emptySound` 然后返回真，不放方块。
    // An empty bucket is not a `FlowingFluid`. The sulfur-cube bucket's content is `Fluids.EMPTY`:
    // `MobBucketItem.emptyContents` plays `emptySound` and returns true, without placing a block.
    let Some(fluid) = bucket.content else {
        if bucket.mob {
            if let Some(check) = check {
                let state = world.block_state(pos);
                if !check(
                    world,
                    BucketChange {
                        pos,
                        previous: state,
                        proposed: state,
                    },
                ) {
                    return false;
                }
            }
            play_empty_sound(world, pos, bucket, user);
            return true;
        }
        return false;
    };
    let state = world.block_state(pos);
    let may_replace = can_be_replaced_by_fluid(state);
    let into_container = state.is_a(BlockAncestor::LiquidBlockContainer)
        && state.can_place_liquid(world, pos, fluid.source(), user.is_some());
    let place_liquid = may_replace || into_container;
    let place_inside = state.is_air() || place_liquid && (!shift || hit.is_none());
    if !place_inside {
        return hit.is_some_and(|hit| {
            let beside = hit.pos.relative(hit.face);
            empty_contents(world, shift, user, bucket, beside, None, check)
        });
    }
    // `WATER_EVAPORATES`（下界）：水倒不出来，只有熄火声和烟。
    // Where water evaporates (the Nether) the bucket only hisses and smokes.
    let evaporates = fluid == Fluid::Water && world.water_evaporates(pos);
    if let Some(check) = check {
        let proposed = if evaporates {
            state
        } else if fluid == Fluid::Water && state.is_a(BlockAncestor::LiquidBlockContainer) {
            if into_container && state.try_get(WATERLOGGED) == Some(false) {
                let wet = state.with(WATERLOGGED, true);
                if matches!(
                    state.class(),
                    BlockClass::CampfireBlock | BlockClass::CandleBlock
                ) {
                    wet.with(LIT, false)
                } else {
                    wet
                }
            } else {
                state
            }
        } else {
            fluid.source_state().legacy_block()
        };
        if !check(
            world,
            BucketChange {
                pos,
                previous: state,
                proposed,
            },
        ) {
            return false;
        }
    }
    if evaporates {
        evaporate(world, pos, user.is_some());
        return true;
    }
    if state.is_a(BlockAncestor::LiquidBlockContainer) && fluid == Fluid::Water {
        state.place_liquid(world, pos, fluid.source_state());
        play_empty_sound(world, pos, bucket, user);
        return true;
    }
    if may_replace && !state.is_liquid() {
        world.destroy_block(pos, true, UPDATE_LIMIT);
    }
    let placed = fluid.source_state().legacy_block();
    let placed_now =
        world.set_block(pos, placed, UPDATE_ALL_IMMEDIATE) || state.fluid().is_source();
    if placed_now {
        play_empty_sound(world, pos, bucket, user);
    }
    placed_now
}

/// `BucketItem.emptyContents` 在水会蒸发的维度里的那一支：`FIRE_EXTINGUISH`，音量 0.5，
/// 音调 `2.6 + (nextFloat() - nextFloat()) * 0.8`（世界随机源），再在方块角上发 8 个大烟。
/// 发射器倒的时候没有玩家，声音谁都听得见。
///
/// The evaporation branch of `BucketItem.emptyContents`: `FIRE_EXTINGUISH` at volume 0.5,
/// pitch `2.6 + (nextFloat() - nextFloat()) * 0.8` from the level random, then 8 large
/// smoke particles at the block corner. A dispenser has no player to skip.
fn evaporate(world: &mut World, pos: BlockPos, except_player: bool) {
    let first = world.random().next_float();
    let second = world.random().next_float();
    let pitch = 2.6 + (first - second) * 0.8;
    let sound = sounds::sound_event("minecraft:block.fire.extinguish");
    if except_player {
        world.play_sound_except(pos, sound, sounds::BLOCKS, 0.5, pitch);
    } else {
        world.play_block_sound(pos, sound, 0.5, pitch);
    }
    // `sendParticles(LARGE_SMOKE, x, y, z, 8, 1, 1, 1, 0, ALTERNATIVE)`：坐标是方块的整数角。
    // 协议里的 `ALTERNATIVE` 随机方式这里按缺省发，只影响客户端烟怎么散开。
    // The corner of the block; sent with the default randomization rather than
    // `ALTERNATIVE`, which only changes how the client scatters the smoke.
    world.push_effect(Effect::Particles {
        particle: mc_bamboo_data::registries::particle_type::LARGE_SMOKE,
        position: Vec3::new(f64::from(pos.x), f64::from(pos.y), f64::from(pos.z)),
        offset: Vec3::new(1.0, 1.0, 1.0),
        speed: 0.0,
        count: 8,
    });
}

/// `canBeReplaced(Fluid)`：能替换的方块和不算实心的方块。只有末地传送门和末地折跃门覆盖了它，永远不行。
fn can_be_replaced_by_fluid(state: BlockState) -> bool {
    if matches!(
        state.class(),
        BlockClass::EndPortalBlock | BlockClass::EndGatewayBlock
    ) {
        return false;
    }
    state.is_replaceable() || !state.is_solid()
}

#[cfg(test)]
mod tests {
    use mc_bamboo_core::{Hand, Vec3};
    use mc_bamboo_data::{blocks, items, sounds::sound_event};

    use super::*;
    use crate::{
        BlockTicks, Outcome,
        state::{LEVEL, SLAB_TYPE, SlabType, WATERLOGGED},
        testing::{TestLevel, actor_holding},
    };

    const FLOOR: BlockPos = BlockPos::new(0, 63, 3);

    /// 站在原点上空往下看着 `FLOOR` 的玩家。
    fn looking_down(item: i32) -> Actor {
        let mut actor = actor_holding(item);
        actor.position = Vec3::new(0.5, 65.0, 3.5);
        actor.pitch = 90.0;
        actor
    }

    fn use_in_air(level: &mut TestLevel, actor: &Actor) -> Outcome {
        crate::use_item(level, &mut BlockTicks::new(), actor, Hand::Main)
    }

    fn veto_bucket(item: i32, clicked: BlockState, pos: BlockPos, proposed: BlockState) {
        let mut level = TestLevel::new();
        level.set(FLOOR, clicked);
        let previous = level.get(pos);
        let actor = looking_down(item);
        let mut seen = None;
        let outcome = crate::use_bucket_with_check(
            World::new(&mut level, &mut BlockTicks::new()),
            &actor,
            Hand::Main,
            Bucket::of(item).unwrap(),
            None,
            |world, change| {
                assert_eq!(world.block_state(pos), previous);
                seen = Some(change);
                change.pos.y < pos.y
            },
        );
        assert_eq!(
            seen,
            Some(BucketChange {
                pos,
                previous,
                proposed
            })
        );
        assert_eq!(outcome.result, InteractionResult::Fail);
        assert_eq!(level.get(pos), previous);
        assert_eq!(level.get(FLOOR), clicked);
        assert!(outcome.effects.is_empty());
        assert!(outcome.item_exchange.is_none());
    }

    #[test]
    fn veto_water_pickup() {
        veto_bucket(items::BUCKET, BlockState::WATER, FLOOR, BlockState::AIR);
    }

    #[test]
    fn veto_water_pour_across_the_protected_boundary_on_retry() {
        let double = BlockState(blocks::OAK_SLAB).with(SLAB_TYPE, SlabType::Double);
        veto_bucket(
            items::WATER_BUCKET,
            double,
            FLOOR.above(),
            BlockState::WATER,
        );
    }

    #[test]
    fn veto_lava_pickup() {
        veto_bucket(
            items::BUCKET,
            BlockState(blocks::LAVA),
            FLOOR,
            BlockState::AIR,
        );
    }

    #[test]
    fn veto_lava_pour() {
        veto_bucket(
            items::LAVA_BUCKET,
            BlockState(blocks::STONE),
            FLOOR.above(),
            BlockState(blocks::LAVA),
        );
    }

    #[test]
    fn veto_powder_snow_pickup() {
        veto_bucket(
            items::BUCKET,
            BlockState(blocks::POWDER_SNOW),
            FLOOR,
            BlockState::AIR,
        );
    }

    #[test]
    fn veto_mob_bucket_release() {
        veto_bucket(
            items::SALMON_BUCKET,
            BlockState(blocks::STONE),
            FLOOR.above(),
            BlockState::WATER,
        );
        veto_bucket(
            items::SULFUR_CUBE_BUCKET,
            BlockState(blocks::STONE),
            FLOOR.above(),
            BlockState::AIR,
        );
    }

    fn exported(item: i32, name: &str, source: sounds::SoundSource) {
        let bucket = Bucket::of(item).expect(name);
        assert_eq!(bucket.empty_sound, sound_event(name));
        assert_eq!(sounds::SoundSource::from_id(bucket.empty_source), source);
    }

    #[test]
    fn every_bucket_item_is_known() {
        let water = Bucket::of(items::WATER_BUCKET).expect("水桶是桶");
        assert_eq!(water.content, Some(Fluid::Water));
        assert!(!water.mob);
        exported(
            items::WATER_BUCKET,
            "minecraft:item.bucket.empty",
            sounds::BLOCKS,
        );
        exported(
            items::LAVA_BUCKET,
            "minecraft:item.bucket.empty_lava",
            sounds::BLOCKS,
        );
        for item in [
            items::PUFFERFISH_BUCKET,
            items::SALMON_BUCKET,
            items::COD_BUCKET,
            items::TROPICAL_FISH_BUCKET,
        ] {
            let bucket = Bucket::of(item).expect("鱼桶");
            assert!(bucket.mob);
            assert_eq!(bucket.content, Some(Fluid::Water));
            exported(item, "minecraft:item.bucket.empty_fish", sounds::NEUTRAL);
        }
        exported(
            items::AXOLOTL_BUCKET,
            "minecraft:item.bucket.empty_axolotl",
            sounds::NEUTRAL,
        );
        exported(
            items::TADPOLE_BUCKET,
            "minecraft:item.bucket.empty_tadpole",
            sounds::NEUTRAL,
        );
        let sulfur = Bucket::of(items::SULFUR_CUBE_BUCKET).expect("硫磺立方桶");
        assert!(sulfur.mob);
        assert_eq!(sulfur.content, None);
        exported(
            items::SULFUR_CUBE_BUCKET,
            "minecraft:item.bucket.empty_sulfur_cube",
            sounds::NEUTRAL,
        );
        assert_eq!(Bucket::of(items::POWDER_SNOW_BUCKET), None);
        assert_eq!(Bucket::of(items::MILK_BUCKET), None);
    }

    /// 下界的 `water_evaporates`：水桶倒不出水，只有熄火声（音量 0.5、跳过倒水的玩家）和烟，
    /// 然后照样交还空桶。岩浆桶不受影响。
    ///
    /// Where water evaporates the bucket only hisses and smokes, then still empties.
    #[test]
    fn water_evaporates_in_the_nether() {
        let mut level = TestLevel::new();
        level.dimension = &mc_bamboo_data::dimension::NETHER;
        level.set(FLOOR, BlockState(blocks::STONE));
        let outcome = use_in_air(&mut level, &looking_down(items::WATER_BUCKET));
        assert_eq!(outcome.result, InteractionResult::Success);
        assert!(level.get(FLOOR.above()).is_air());
        assert!(matches!(
            outcome.effects.as_slice(),
            [
                Effect::Sound {
                    sound,
                    volume,
                    pitch,
                    except_initiator: true,
                    ..
                },
                Effect::Particles { count: 8, .. },
                Effect::EmptiedBucket { hand: Hand::Main }
            ] if *sound == i32::from(sound_event("minecraft:block.fire.extinguish"))
                && *volume == 0.5
                && (1.8..=3.4).contains(pitch)
        ));

        let mut lava = TestLevel::new();
        lava.dimension = &mc_bamboo_data::dimension::NETHER;
        lava.set(FLOOR, BlockState(blocks::STONE));
        use_in_air(&mut lava, &looking_down(items::LAVA_BUCKET));
        assert_eq!(lava.get(FLOOR.above()), BlockState(blocks::LAVA));
    }

    #[test]
    fn a_water_bucket_pours_a_source_on_the_floor() {
        let mut level = TestLevel::new();
        level.set(FLOOR, BlockState(blocks::STONE));
        let outcome = use_in_air(&mut level, &looking_down(items::WATER_BUCKET));
        assert_eq!(outcome.result, InteractionResult::Success);
        assert_eq!(level.get(FLOOR.above()), BlockState::WATER);
        // 倒水的声音在方块中心，跳过倒水的玩家，然后才记下交还空桶。
        assert!(matches!(
            outcome.effects.as_slice(),
            [
                Effect::Sound {
                    sound,
                    source,
                    volume,
                    pitch,
                    except_initiator: true,
                    ..
                },
                Effect::EmptiedBucket { hand: Hand::Main }
            ] if *sound == i32::from(sound_event("minecraft:item.bucket.empty"))
                && *source == sounds::BLOCKS
                && *volume == 1.0
                && *pitch == 1.0
        ));
    }

    #[test]
    fn an_empty_bucket_scoops_up_a_source() {
        let mut level = TestLevel::new();
        let lava = BlockState(blocks::LAVA);
        let expected = lava.block().pickup_sound.expect("岩浆能被舀起");
        level.set(FLOOR, lava);
        let outcome = use_in_air(&mut level, &looking_down(items::BUCKET));
        assert_eq!(outcome.result, InteractionResult::Success);
        assert!(level.get(FLOOR).is_air());
        assert_eq!(
            outcome.effects[0],
            Effect::FilledBucket {
                item: items::LAVA_BUCKET,
                hand: Hand::Main,
            }
        );
        // 舀岩浆的声音在玩家脚下，跳过这名玩家。
        assert!(matches!(
            outcome.effects.get(1),
            Some(Effect::Sound {
                sound,
                source,
                except_initiator: true,
                ..
            }) if *sound == expected
                && *sound == i32::from(sound_event("minecraft:item.bucket.fill_lava"))
                && *source == sounds::PLAYERS
        ));
    }

    #[test]
    fn an_empty_bucket_scoops_powder_snow() {
        let mut level = TestLevel::new();
        let snow = BlockState(blocks::POWDER_SNOW);
        let expected = snow.block().pickup_sound.expect("细雪能被舀起");
        level.set(FLOOR, snow);
        let outcome = use_in_air(&mut level, &looking_down(items::BUCKET));
        assert_eq!(outcome.result, InteractionResult::Success);
        assert!(level.get(FLOOR).is_air());
        // 舀走细雪官方还发一个破坏事件，声音在它后面。
        // Scooping powder snow also sends a destroy event; the sound follows it.
        assert!(outcome.effects.iter().any(|effect| matches!(
            effect,
            Effect::Sound {
                sound,
                source,
                except_initiator: true,
                ..
            } if *sound == expected
                && *sound == i32::from(sound_event("minecraft:item.bucket.fill_powder_snow"))
                && *source == sounds::PLAYERS
        )));
    }

    #[test]
    fn an_empty_bucket_ignores_flowing_water() {
        let mut level = TestLevel::new();
        level.set(FLOOR, BlockState::WATER.with(LEVEL, 3));
        level.set(FLOOR.below(), BlockState(blocks::STONE));
        let outcome = use_in_air(&mut level, &looking_down(items::BUCKET));
        assert_eq!(outcome.result, InteractionResult::Fail);
        assert_eq!(level.get(FLOOR), BlockState::WATER.with(LEVEL, 3));
    }

    #[test]
    fn water_goes_into_a_waterloggable_block() {
        let mut level = TestLevel::new();
        let slab = BlockState(blocks::OAK_SLAB);
        level.set(FLOOR, slab);
        let outcome = use_in_air(&mut level, &looking_down(items::WATER_BUCKET));
        assert_eq!(outcome.result, InteractionResult::Success);
        assert_eq!(level.get(FLOOR), slab.with(WATERLOGGED, true));

        // 双层台阶装不了水，倒在上面一格。
        let double = slab.with(SLAB_TYPE, SlabType::Double);
        level.set(FLOOR, double);
        use_in_air(&mut level, &looking_down(items::WATER_BUCKET));
        assert_eq!(level.get(FLOOR), double);
        assert_eq!(level.get(FLOOR.above()), BlockState::WATER);
    }

    #[test]
    fn a_waterlogged_block_can_be_drained() {
        let mut level = TestLevel::new();
        let wet = BlockState(blocks::OAK_SLAB).with(WATERLOGGED, true);
        let expected = wet.block().pickup_sound.expect("含水台阶能被舀起");
        level.set(FLOOR, wet);
        let outcome = use_in_air(&mut level, &looking_down(items::BUCKET));
        assert_eq!(outcome.result, InteractionResult::Success);
        assert_eq!(level.get(FLOOR), wet.with(WATERLOGGED, false));
        assert!(matches!(
            outcome.effects.get(1),
            Some(Effect::Sound {
                sound,
                source,
                except_initiator: true,
                ..
            }) if *sound == expected
                && *sound == i32::from(sound_event("minecraft:item.bucket.fill"))
                && *source == sounds::PLAYERS
        ));
    }

    #[test]
    fn lava_washes_away_a_plant() {
        let mut level = TestLevel::new();
        let wall = BlockPos::new(0, 64, 3);
        let plant = wall.north();
        level.set(wall, BlockState(blocks::STONE));
        level.set(plant.below(), BlockState(blocks::GRASS_BLOCK));
        level.set(plant, BlockState(blocks::SHORT_GRASS));
        // 视线从草的顶上擦过去，碰到后面的墙，倒在墙前面，也就是草那一格。
        let mut actor = actor_holding(items::LAVA_BUCKET);
        actor.position = Vec3::new(0.5, 63.3, 0.5);
        let outcome = use_in_air(&mut level, &actor);
        assert_eq!(outcome.result, InteractionResult::Success);
        assert_eq!(level.get(plant), BlockState(blocks::LAVA));
        assert!(matches!(
            outcome.effects.as_slice(),
            [
                Effect::Destroyed {
                    except_initiator: false,
                    ..
                },
                Effect::Sound { .. },
                Effect::EmptiedBucket { hand: Hand::Main }
            ]
        ));
    }

    #[test]
    fn crouching_pours_next_to_a_container_instead_of_into_it() {
        let mut level = TestLevel::new();
        let slab = BlockState(blocks::OAK_SLAB);
        level.set(FLOOR, slab);
        let mut actor = looking_down(items::WATER_BUCKET);
        actor.secondary_use = true;
        // 视线点中的就是台阶本身，官方照样先试台阶，蹲着时改倒在上面一格。
        use_in_air(&mut level, &actor);
        assert_eq!(level.get(FLOOR), slab);
        assert_eq!(level.get(FLOOR.above()), BlockState::WATER);
    }

    #[test]
    fn nothing_in_sight_passes() {
        let mut level = TestLevel::new();
        let outcome = use_in_air(&mut level, &looking_down(items::WATER_BUCKET));
        assert_eq!(outcome.result, InteractionResult::Pass);
    }

    fn poured(outcome: &Outcome, bucket: Bucket, name: &str) {
        // 有流体的桶倒成功之后还要交还空桶；硫磺立方桶没有流体，只有那一声。
        let sound = &outcome.effects[0];
        assert!(matches!(
            sound,
            Effect::Sound {
                sound,
                source,
                volume,
                pitch,
                except_initiator: true,
                ..
            } if *sound == i32::from(bucket.empty_sound)
                && *sound == i32::from(sound_event(name))
                && *source == sounds::SoundSource::from_id(bucket.empty_source)
                && *volume == 1.0
                && *pitch == 1.0
        ));
        assert_eq!(outcome.effects.len(), 2);
        assert_eq!(
            outcome.effects[1],
            Effect::EmptiedBucket { hand: Hand::Main }
        );
    }

    #[test]
    fn a_fish_bucket_pours_water_and_a_sulfur_cube_bucket_does_not() {
        let mut level = TestLevel::new();
        level.set(FLOOR, BlockState(blocks::STONE));
        let sulfur = Bucket::of(items::SULFUR_CUBE_BUCKET).expect("硫磺立方桶");
        let outcome = use_in_air(&mut level, &looking_down(items::SULFUR_CUBE_BUCKET));
        assert_eq!(outcome.result, InteractionResult::Success);
        assert!(level.get(FLOOR.above()).is_air());
        poured(&outcome, sulfur, "minecraft:item.bucket.empty_sulfur_cube");
        let salmon = Bucket::of(items::SALMON_BUCKET).expect("鲑鱼桶");
        let outcome = use_in_air(&mut level, &looking_down(items::SALMON_BUCKET));
        assert_eq!(outcome.result, InteractionResult::Success);
        assert_eq!(level.get(FLOOR.above()), BlockState::WATER);
        poured(&outcome, salmon, "minecraft:item.bucket.empty_fish");
    }
}
