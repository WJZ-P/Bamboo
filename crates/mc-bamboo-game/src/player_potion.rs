//! 玩家右键扔喷溅药水、滞留药水和附魔之瓶：官方 `SplashPotionItem.use` /
//! `LingeringPotionItem.use`（→ `ThrowablePotionItem.use`）和 `ExperienceBottleItem.use`。
//!
//! 先用世界随机源取投掷声的音高（喷溅药水是 PLAYERS 音源，滞留药水和附魔之瓶是 NEUTRAL），
//! 再 `spawnProjectileFromRotation`：在眼睛下方 0.1 处生成，俯仰角先加 -20 度，药水力度 0.5、
//! 附魔之瓶 0.7，散布 1；然后记使用统计，非创造模式扣一个。物品本身没有冷却，但
//! `ServerPlayerGameMode.useItem` 照样看 `use_cooldown` 组件。
//!
//! A player throwing a splash potion, lingering potion or bottle o' enchanting: vanilla
//! `SplashPotionItem.use` / `LingeringPotionItem.use` (→ `ThrowablePotionItem.use`) and
//! `ExperienceBottleItem.use`. The throw sound's pitch comes from the level random (PLAYERS for
//! splash, NEUTRAL for lingering and bottles), then `spawnProjectileFromRotation` spawns 0.1
//! below the eyes with the pitch raised by 20 degrees, power 0.5 for potions and 0.7 for
//! bottles, uncertainty 1. Award the use stat and consume one unless creative. The items have
//! no built-in cooldown, but `ServerPlayerGameMode.useItem` still honours `use_cooldown`.

use mc_bamboo_blocks::{
    World,
    entity::{
        splash_potion::SplashShot,
        thrown_egg::{EggShot, ThrowableKind},
    },
};
use mc_bamboo_core::Hand;
use mc_bamboo_data::{items, sounds};

use crate::player_weapon::{
    level_random_float, player_eye, player_movement, player_position, player_rotation,
    shoot_from_rotation,
};
use crate::{inbound::PlayerId, region::Region};

/// `ThrowablePotionItem.PROJECTILE_SHOOT_POWER`。
const POTION_POWER: f32 = 0.5;
/// `ExperienceBottleItem.use` 的力度。
///
/// The power of `ExperienceBottleItem.use`.
const BOTTLE_POWER: f32 = 0.7;

/// 手里是喷溅 / 滞留药水或附魔之瓶就扔出去，返回真；否则什么都不做。
///
/// Throws when the hand holds a splash / lingering potion or a bottle o' enchanting and
/// returns true; otherwise does nothing.
pub(crate) fn throw(region: &mut Region, id: PlayerId, hand: Hand) -> bool {
    let Some(player) = region.players.get(&id) else {
        return false;
    };
    let stack = player.inventory.held(hand).clone();
    let (sound, source, power) = match stack.item {
        items::SPLASH_POTION => (
            "minecraft:entity.splash_potion.throw",
            sounds::PLAYERS,
            POTION_POWER,
        ),
        items::LINGERING_POTION => (
            "minecraft:entity.lingering_potion.throw",
            sounds::NEUTRAL,
            POTION_POWER,
        ),
        items::EXPERIENCE_BOTTLE => (
            "minecraft:entity.experience_bottle.throw",
            sounds::NEUTRAL,
            BOTTLE_POWER,
        ),
        _ => return false,
    };
    // `ServerPlayerGameMode.useItem`：冷却中直接 `PASS`，连投掷声都不发。
    // `ServerPlayerGameMode.useItem`: on cooldown it passes before any sound.
    if crate::ender_pearl::on_cooldown(player, &stack) {
        return false;
    }
    let (owner, owner_uuid) = (player.id.0, *player.uuid.as_bytes());
    let pitch = 0.4 / (level_random_float(region) * 0.4 + 0.8);
    let position = player_position(region, id);
    let effects = {
        let (mut level, ticks) = region.block_level();
        let mut world = World::new(&mut level, ticks);
        if let Some(position) = position {
            world.play_sound(
                position,
                sounds::sound_event(sound),
                source,
                0.5,
                pitch,
                false,
            );
        }
        world.drain_effects()
    };
    crate::interaction::send_effects(region, None, &effects);
    let Some(position) = player_eye(region, id) else {
        return false;
    };
    let (yaw, x_rot) = player_rotation(region, id);
    let direction = shoot_from_rotation(yaw, x_rot, -20.0);
    let movement = player_movement(region, id);
    {
        let (mut level, ticks) = region.block_level();
        let mut world = World::new(&mut level, ticks);
        if stack.item == items::EXPERIENCE_BOTTLE {
            world.spawn_egg_shot(&EggShot {
                position,
                direction,
                power,
                uncertainty: 1.0,
                projectile: ThrowableKind::ExperienceBottle,
                source_movement: movement,
                owner: Some(owner),
                owner_uuid: Some(owner_uuid),
                item: stack.clone(),
            });
        } else {
            world.spawn_splash_shot(&SplashShot {
                position,
                direction,
                power,
                uncertainty: 1.0,
                source_movement: movement,
                owner: Some(owner),
                owner_uuid: Some(owner_uuid),
                item: stack.clone(),
            });
        }
    }
    crate::item_use_stats::award(region, id, stack.item);
    crate::player_egg::consume_one(region, id, hand);
    if let Some(player) = region.players.get_mut(&id) {
        crate::ender_pearl::apply_cooldown(player, &stack);
    }
    true
}

/// 一次投掷重放的结果：弹射物的位置 / 速度 / 朝向原始位、它的随机源和实体类型，手里剩下的
/// 数量、世界随机源和使用统计。
///
/// One throw replay: the projectile's raw position / velocity / angle bits, its random and
/// entity type, the count left in hand, the level random and the use stat.
#[cfg(feature = "oracle-samples")]
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReplayPotionThrow {
    pub motion: [i64; 8],
    pub seed: i64,
    pub entity_type: i32,
    pub left: i32,
    pub level_seed: i64,
    pub item_used: Vec<(i32, i32)>,
}

/// 用游戏里同一个 [`throw`] 入口重放一次扔药水 / 附魔之瓶；`item` 是手里那一堆。
///
/// Replays one potion / bottle throw through the same [`throw`] entry; `item` is the held
/// stack.
#[cfg(feature = "oracle-samples")]
pub fn replay_throw(
    item: mc_bamboo_protocol::item::ItemStack,
    yaw: f32,
    pitch: f32,
    movement: Option<mc_bamboo_core::Vec3>,
    creative: bool,
) -> Option<ReplayPotionThrow> {
    use mc_bamboo_blocks::entity::EntityKind;
    use mc_bamboo_protocol::packet::play::{ClientInformation, GameMode};

    let mut region = Region::new(2, 20, false);
    region.random = mc_bamboo_blocks::LevelRandom::new(1);
    let id = PlayerId(1 << 24);
    let mode = if creative {
        GameMode::Creative
    } else {
        GameMode::Survival
    };
    let mut player = crate::player::Player::new(
        id,
        uuid::Uuid::from_u128(1),
        "PotionOracle0".to_owned(),
        mode,
        ClientInformation::default(),
        mc_bamboo_core::Vec3::new(0.5, 64.0, 0.5),
    );
    player.yaw = yaw;
    player.head_yaw = yaw;
    player.pitch = pitch;
    player.motion.known_movement = movement.unwrap_or_default();
    let main = player.inventory.hand_slot(Hand::Main);
    player.inventory.slots[main] = item;
    region.insert_player(player);
    if !throw(&mut region, id, Hand::Main) {
        return None;
    }
    let uid = region.entities.ids().into_iter().next()?;
    let entity = region.entities.get(uid)?;
    let x_rot = match &entity.kind {
        EntityKind::Egg(egg) => egg.x_rot,
        EntityKind::SplashPotion(potion) => potion.x_rot,
        _ => return None,
    };
    let (p, v) = (entity.position, entity.delta);
    let held = region.players.get(&id)?.inventory.slots[main].count;
    let entity_type = entity.kind.entity_type();
    let seed = entity.random.state();
    let player = region.players.get_mut(&id)?;
    Some(ReplayPotionThrow {
        motion: [
            p.x.to_bits() as i64,
            p.y.to_bits() as i64,
            p.z.to_bits() as i64,
            v.x.to_bits() as i64,
            v.y.to_bits() as i64,
            v.z.to_bits() as i64,
            i64::from(entity.y_rot.to_bits() as i32),
            i64::from(x_rot.to_bits() as i32),
        ],
        seed,
        entity_type,
        left: held,
        level_seed: region.random.source().seed(),
        item_used: player.item_use_stats.take_dirty(),
    })
}
