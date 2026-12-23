//! 方块的行为：放置、形状更新、破坏、右键和计划刻，是官方服务端逻辑的 Rust 移植。
//! 全部官方方块类都在 [`behaviour`] 里，斧子、打火石这些非方块物品对方块的右键在 `item_use` 里，
//! 水和岩浆的流动、桶在 [`fluid`] 里，
//! `mc-bamboo-vanilla` 的 `oracle` 命令用官方代码检查它们。
//!
//! 这是纯逻辑：给一个能读写方块的 [`Level`]，算出世界的变化。`mc-bamboo-game` 给它做适配，
//! 够距检查、序列号和发包都在调用方。入口在 [`use_item_on`]、[`use_item`]、[`destroy_block`]、
//! [`run_scheduled_ticks`] 和随机刻的 [`tick_chunk`]。随机数和官方逐位相同，见 [`random`]。
//!
//! 红石信号是真的，见 [`World::signal`] 和 [`World::has_neighbor_signal`]；
//! 流体流动和光照引擎在别处算好，这里只读，见 [`World::schedule_fluid_tick`] 和
//! [`World::raw_brightness`]。

pub mod archive;
pub mod behaviour;
mod block_container;
pub mod block_entity;
pub mod block_experience;
pub mod block_hooks;
pub mod brush;
pub mod cache;
pub mod cache_run;
mod composter;
pub mod container;
pub mod context;
pub mod crafter;
pub mod dispense;
pub mod dispenser;
pub mod durability;
pub mod enchantment;
pub mod end_platform;
pub mod entity;
pub mod features;
pub mod fluid;
pub mod game_event;
pub mod gamerules;
pub mod hopper;
pub mod interact;
mod item_exchange;
mod item_use;
pub mod level;
pub mod lightning_rod;
mod machine_container;
pub mod mining;
pub mod placement;
pub mod portal_travel;
pub mod predicate;
pub mod random;
pub mod random_tick;
pub mod recording;
pub mod respawn;
pub mod shape;
pub mod shield;
pub mod sky;
pub(crate) mod sleep_clock;
pub mod state;
pub mod ticks;
pub mod timeline;
pub mod touched;
pub mod weather;
pub(crate) mod wire_memo;
pub mod world;
pub mod world_border;

#[cfg(test)]
mod alloc_count;
#[cfg(test)]
pub(crate) mod block_entity_sleep;

#[cfg(test)]
mod testing;

pub use behaviour::Behaviour;
pub use behaviour::machines::{
    CampfireEntity, PistonMoving, ShulkerBoxEntity, ShulkerStatus, open_lid_box, other_chest_half,
    play_lid_sound, reset_lectern, signal_lectern_page, signal_open_count,
};
/// 命令方块里不碰命令的那一半，游戏层跑 `CommandBlock.tick` 时用。
///
/// The command-free half of command blocks, used by the game layer's `CommandBlock.tick`.
pub mod command_block {
    pub use crate::behaviour::machines::{
        CommandMode, command_mode, is_command_block, is_conditional, mark_condition_met,
        schedule_command_tick, set_powered_and_update,
    };
}
pub use behaviour::misc::turtle_egg::player_destroy;
pub use block_entity::{BlockEntities, BlockEntity, BlockEvent, BlockEvents, ChunkBlockEntities};
pub use container::{Combined, Container, ShulkerSlots, Slots, redstone_signal};
pub use context::{Actor, BlockHit, PlaceContext, UseContext};
pub use dispenser::{click_if_empty, dispense_from};
pub use entity::{
    ChunkEntities, EntityIds, EntityPublic, EntityRow, EntityState, EntityStore, EntityUid,
    KindPublic, KindState,
};
pub use gamerules::{BlockGameRules, apply_text, block_drops_allowed};
pub use hopper::HopperEntity;
pub use interact::{
    CommandBlockTick, InteractionResult, Outcome, attack, destroy_block, resume_due_ticks,
    run_action_block_ticks, run_block_entity_tick, run_block_entity_tick_with_cache,
    run_block_event_phase, run_block_event_phase_with_cache, run_due_ticks,
    run_due_ticks_until_command, run_due_ticks_with_cache, run_entity_tick,
    run_player_vehicle_ticks, run_scheduled_ticks, run_scheduled_ticks_with_cache,
    use_bucket_with_check, use_item, use_item_on, use_item_on_checked,
    use_item_on_checked_with_stack, use_item_on_with_placement_check, use_item_on_with_stack,
    use_item_with_placement_check, use_item_with_stack,
};
pub use item_exchange::{ItemExchange, wash_dyed_color};
pub use item_use::{StickSelect, debug_stick_select};
pub use level::{
    AdvancementEvent, ArchiveRedstone, BedProblem, ChunkRedstone, CommandBlockFlags, Effect,
    EntityTables, ExplosionStyle, HurtFacts, ItemBlocked, KillingBlow, LecternFacts, Level,
    LevelEntities, LevelSideState, LevelTables, Observation, PlayerDeathDrops, PlayerHurtNow,
    RedstoneEntry, RedstoneMemory, Trigger, custom_sound_name, intern_custom_sound,
    monster_prevents_rest_in,
};
pub use machine_container::entity_container_items;
pub use random::{LegacyRandom, LevelRandom, RandomSource, Seed128, XoroshiroRandom, shuffle};
pub use random_tick::{
    DEFAULT_RANDOM_TICK_SPEED, lightning_target_around, random_tick, tick_chunk, tick_chunks,
    tick_thunder, tick_thunder_chunks,
};
pub use shape::{Aabb, Boxes, CollisionContext, EntityContext};
pub use state::{BlockState, FluidState, Property, PropertyValue, SupportType};
pub use ticks::{
    AreaTicks, BlockTicks, Busy, ChunkTicks, ScheduledFluidTick, ScheduledTick, TickPriority,
};
pub use weather::{BlockWeather, Precipitation, PrecipitationFacts};
pub use world::World;
pub use world_border::{
    ABSOLUTE_MAX_SIZE, BlockBox, BorderEvent, BorderSettings, BorderStatus, MAX_CENTER_COORDINATE,
    MAX_SIZE, WorldBorder,
};
