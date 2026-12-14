//! 玩家的盾牌：`Item.use` 的 `BLOCKS_ATTACKS` 一支（举盾），`LivingEntity.applyItemBlocking`
//! / `hurtBlockingItem` / `blockUsingItem`、`Player.blockUsingItem` 和
//! `BlocksAttacks.disable` / `onBlocked`（格挡、盾牌耐久、破盾冷却、两种音效）。
//!
//! 纯计算在 [`mc_bamboo_blocks::shield`]；受伤链路 [`crate::player_hurt`] 只在
//! 结算伤害之前调 [`apply_item_blocking`]，在 `tookFull` 那一支调 [`on_blocked`]。
//! 举盾复用弓和弩的 [`crate::player_weapon::WeaponUse`]：同一个「正在使用物品」状态、
//! 同一个倒计时、同一份 `DATA_LIVING_ENTITY_FLAGS` 同步。
//!
//! A player's shield: raising it (`Item.use` for `BLOCKS_ATTACKS`), blocking
//! (`applyItemBlocking`, `hurtBlockingItem`, `blockUsingItem`, `Player.blockUsingItem`),
//! shield wear, the disable cooldown and both sounds. The math lives in
//! [`mc_bamboo_blocks::shield`]; the hurt path only calls [`apply_item_blocking`] before
//! damage and [`on_blocked`] on a full hit. Raising reuses the bow's
//! [`crate::player_weapon::WeaponUse`] state, countdown and living-flags sync.

use mc_bamboo_blocks::{
    ItemBlocked,
    entity::mob::DamageSource,
    shield::{self, BlocksAttacks},
};
use mc_bamboo_core::{Hand, Vec3};
use mc_bamboo_data::sounds;
use mc_bamboo_protocol::{
    item::ItemStack,
    packet::play::{EntityEvent, GameMode, Sound},
};

use crate::{
    inbound::PlayerId,
    player::Player,
    player_hurt::HurtParts,
    region::Region,
    stats::{Stat, StatKind},
};

/// `LivingEntity.entityEventForEquipmentBreak`：主手 47，副手 48。
const BREAK_MAIN_HAND: u8 = 47;
const BREAK_OFF_HAND: u8 = 48;

/// `Item.use` 的 `BLOCKS_ATTACKS` 一支：`startUsingItem(hand)` 后返回 `CONSUME`。
/// `ServerPlayerGameMode.useItem` 在这之前先问冷却：盾牌被斧头打掉、还在冷却时
/// 返回 `PASS`，什么也不做。返回真表示这一下归盾牌，不再往下走别的物品。
///
/// `Item.use` for `BLOCKS_ATTACKS`: `startUsingItem(hand)`, then `CONSUME`. Before
/// that `ServerPlayerGameMode.useItem` checks the cooldown: a shield still disabled by
/// an axe gives `PASS` and nothing happens. True means the shield took the action.
pub(crate) fn start(region: &mut Region, id: PlayerId, hand: Hand) -> bool {
    let Some(player) = region.players.get_mut(&id) else {
        return false;
    };
    let stack = player.inventory.held(hand).clone();
    if BlocksAttacks::of(&stack).is_none() {
        return false;
    }
    if crate::ender_pearl::on_cooldown(player, &stack) {
        return true;
    }
    // `LivingEntity.startUsingItem`：已经在用别的物品就什么也不改。
    // `LivingEntity.startUsingItem` leaves an item already in use alone.
    if player.weapon_use.is_none() && player.use_item.is_none() {
        player.weapon_use = Some(crate::player_weapon::WeaponUse::new(hand, stack.item));
        player.sync.metadata_dirty = true;
        crate::player_consume::use_vibration(
            region,
            id,
            &stack,
            mc_bamboo_blocks::game_event::GameEvent::ItemInteractStart,
        );
    }
    true
}

/// `LivingEntity.getItemBlockingWith`：正在用的物品带 `blocks_attacks`，而且已经举了
/// `blockDelayTicks` 刻以上。返回那只手和组件。
///
/// `LivingEntity.getItemBlockingWith`: the item in use has `blocks_attacks` and has
/// been raised for at least `blockDelayTicks`. Returns the hand and the component.
pub(crate) fn blocking_item(player: &Player) -> Option<(Hand, BlocksAttacks)> {
    let using = player.weapon_use.as_ref()?;
    let stack = player.inventory.held(using.hand);
    if stack.item != using.item {
        return None;
    }
    let component = BlocksAttacks::of(stack)?;
    (using.time_held() >= component.block_delay_ticks()).then_some((using.hand, component))
}

/// [`apply_item_blocking`] 的结果。
///
/// The result of [`apply_item_blocking`].
#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct Blocking {
    /// `applyItemBlocking` 的返回值：盾牌挡下的量。
    ///
    /// `applyItemBlocking`'s return value: the amount the shield took.
    pub blocked: f32,
    /// 挡下时那面盾的组件（`hurtServer` 开头抓住的 `useItem`），`tookFull` 时放格挡音。
    ///
    /// The shield's component when something was blocked (the `useItem` captured at the
    /// start of `hurtServer`), used for the block sound on a full hit.
    pub shield: Option<BlocksAttacks>,
    /// 攻击者覆写了 `blockedByItem`（劫掠兽）时交给它的事实。
    ///
    /// What an attacker overriding `blockedByItem` (a ravager) needs.
    pub attacker: Option<ItemBlocked>,
}

/// `LivingEntity.applyItemBlocking(level, source, amount)`：`amount` 是调用方给的量
/// （受伤链路里是难度缩放之后的）。照官方顺序：没举盾 / `bypassedBy` / 穿透箭直接 0；
/// 按来源方向和视线的夹角算挡下的量；`hurtBlockingItem`（`ITEM_USED`、扣耐久）；
/// 挡下了、不是弹射物、直接实体是活体时 `blockUsingItem`（攻击者的 `blockedByItem`、
/// `Player.blockUsingItem` 的破盾）。
///
/// `LivingEntity.applyItemBlocking(level, source, amount)` with the caller's amount
/// (difficulty-scaled on the hurt path), in the vanilla order: no shield, `bypassedBy`
/// or a piercing arrow give 0; the angle between source and view decides the share;
/// `hurtBlockingItem` (`ITEM_USED`, durability); then, for a non-projectile blow from a
/// living direct entity, `blockUsingItem` (the attacker's `blockedByItem` and
/// `Player.blockUsingItem`'s disable).
pub(crate) fn apply_item_blocking(
    parts: &mut HurtParts<'_>,
    id: PlayerId,
    source: &DamageSource,
    amount: f32,
) -> Blocking {
    if amount <= 0.0 {
        return Blocking::default();
    }
    let Some(player) = parts.players.get(&id) else {
        return Blocking::default();
    };
    let Some((hand, component)) = blocking_item(player) else {
        return Blocking::default();
    };
    if component.bypassed_by(source.kind) || source.direct_piercing {
        return Blocking::default();
    }
    let position = player.position();
    let angle = shield::blocking_angle(source.position, position, player.head_yaw);
    let blocked = component.resolve_blocked_damage(source.kind, amount, angle);
    hurt_blocking_item(parts, id, hand, &component, blocked);
    let mut attacker = None;
    if blocked > 0.0 && !source.kind.is_projectile() && direct_is_living(source) {
        attacker = block_using_item(parts, id, source, position, amount, blocked >= amount);
    }
    Blocking {
        blocked,
        shield: (blocked > 0.0).then_some(component),
        attacker,
    }
}

/// `source.getDirectEntity() instanceof LivingEntity`：直接实体就是造成者而且是活体
/// （近战）。弹射物、下落方块、TNT 都不算。
///
/// `source.getDirectEntity() instanceof LivingEntity`: the direct entity is the living
/// cause itself (melee); projectiles, falling blocks and TNT are not.
fn direct_is_living(source: &DamageSource) -> bool {
    source.direct.is_some() && source.direct == source.living_attacker()
}

/// `BlocksAttacks.hurtBlockingItem`：玩家先记一次 `ITEM_USED`，再按
/// `ItemDamageFunction` 扣耐久（`hurtAndBreak`，创造模式不扣；耐久附魔从世界随机源取数）。
/// 用坏了广播 47 / 48 号实体事件、记 `ITEM_BROKEN`。
///
/// `BlocksAttacks.hurtBlockingItem`: award `ITEM_USED`, then spend durability through
/// `hurtAndBreak` (none in creative; durability enchantments draw from the level
/// random). A break broadcasts entity event 47 / 48 and awards `ITEM_BROKEN`.
fn hurt_blocking_item(
    parts: &mut HurtParts<'_>,
    id: PlayerId,
    hand: Hand,
    component: &BlocksAttacks,
    blocked: f32,
) {
    let damage = component.item_damage(blocked);
    let Some(player) = parts.players.get_mut(&id) else {
        return;
    };
    let slot = player.inventory.hand_slot(hand);
    let item = player.inventory.slots[slot].item;
    player
        .item_use_stats
        .award(Stat::new(StatKind::Used, item), 1);
    if damage <= 0 || player.game_mode == GameMode::Creative {
        return;
    }
    let equipment = match hand {
        Hand::Main => mc_bamboo_protocol::packet::play::EquipmentSlot::MainHand,
        Hand::Off => mc_bamboo_protocol::packet::play::EquipmentSlot::OffHand,
    };
    let spent = crate::durability::hurt_equipped(
        player,
        equipment,
        damage,
        None,
        parts.level_random,
        *parts.hook_mask,
        parts.plugins,
    );
    if player.inventory.slots[slot].count <= 0 {
        player.inventory.slots[slot] = ItemStack::empty();
    }
    // `ItemStack.applyDamage` 每次耐久变化都触发 ITEM_DURABILITY_CHANGED。
    // `ItemStack.applyDamage` fires ITEM_DURABILITY_CHANGED on every change.
    if let Some(mc_bamboo_blocks::durability::EquipmentDamage { before, after, .. }) = spent
        && after != before
        && let Some(events) = parts.pending_triggers.as_deref_mut()
    {
        events.push(crate::advancement_triggers::PendingEvent {
            player: id,
            trigger: "minecraft:item_durability_changed",
            payload: serde_json::json!({
                "item": mc_bamboo_data::items::ITEMS
                    .get(item as usize)
                    .map(|item| item.name)
                    .unwrap_or("minecraft:air"),
                "durability": after,
                "delta": after - before,
            }),
        });
    }
    if spent.is_some_and(|s| s.broke) {
        let event = match hand {
            Hand::Main => BREAK_MAIN_HAND,
            Hand::Off => BREAK_OFF_HAND,
        };
        let frames = crate::links::encode_frames(&EntityEvent {
            entity_id: id.0,
            event,
        });
        crate::player_hurt::send_to_tracking_and_self(parts, id, &frames);
        if let Some(player) = parts.players.get_mut(&id) {
            player
                .item_use_stats
                .award(Stat::new(StatKind::Broken, item), 1);
        }
    }
    if let Some(player) = parts.players.get_mut(&id) {
        crate::inventory::send_slot(player, parts.links, slot);
    }
}

/// `LivingEntity.blockUsingItem` → 攻击者 `blockedByItem`，再接 `Player.blockUsingItem`
/// 的破盾：攻击者 `getSecondsToDisableBlocking() > 0` 且还举着盾时 `BlocksAttacks.disable`。
/// 基类 `blockedByItem` 只在没整下挡住时把举盾者往攻击者那边拉 0.5；劫掠兽的覆写
/// 交回生物侧。
///
/// `LivingEntity.blockUsingItem` → the attacker's `blockedByItem`, then the disable of
/// `Player.blockUsingItem` when the attacker's `getSecondsToDisableBlocking()` is
/// positive and the shield is still raised. The base `blockedByItem` only pulls the
/// blocker 0.5 towards the attacker on a partial block; the ravager and hoglin overrides go back
/// to the mob side.
fn block_using_item(
    parts: &mut HurtParts<'_>,
    id: PlayerId,
    source: &DamageSource,
    position: Vec3,
    amount: f32,
    full: bool,
) -> Option<ItemBlocked> {
    let mut attacker = None;
    use mc_bamboo_data::registries::entity_type::{HOGLIN, RAVAGER, ZOGLIN};
    if matches!(source.attacker_type, Some(HOGLIN | RAVAGER | ZOGLIN)) {
        attacker = Some(ItemBlocked {
            blocker: id.0,
            blocker_position: position,
            amount,
            full,
        });
    } else if !full && let Some(from) = source.position {
        crate::player_hurt::knock_back_player(
            parts,
            id,
            0.5,
            (position.x - from.x, position.z - from.z),
        );
    }
    let seconds = source.disable_blocking_seconds;
    if seconds > 0.0
        && let Some((hand, component)) = parts.players.get(&id).and_then(blocking_item)
    {
        disable(parts, id, hand, &component, seconds);
    }
    attacker
}

/// `BlocksAttacks.disable`：`disableBlockingForTicks(seconds) > 0` 时给盾牌挂冷却
/// （`ServerItemCooldowns` 当场发冷却包）、`stopUsingItem`，再放破盾音（音量 0.8、
/// 音高 `0.8 + level.random.nextFloat() * 0.4`，发给所有人）。
///
/// `BlocksAttacks.disable`: with a positive `disableBlockingForTicks(seconds)`, put the
/// shield on cooldown (`ServerItemCooldowns` sends the cooldown packet at once), stop
/// using it and play the disable sound (volume 0.8, pitch
/// `0.8 + level.random.nextFloat() * 0.4`, heard by everyone).
fn disable(
    parts: &mut HurtParts<'_>,
    id: PlayerId,
    hand: Hand,
    component: &BlocksAttacks,
    seconds: f32,
) {
    let ticks = component.disable_ticks(seconds);
    if ticks <= 0 {
        return;
    }
    let Some(player) = parts.players.get_mut(&id) else {
        return;
    };
    let stack = player.inventory.held(hand).clone();
    let (_, group) = crate::ender_pearl::use_cooldown(&stack);
    let packet = crate::ender_pearl::start_cooldown(
        parts.extended_hooks,
        parts.plugins,
        *parts.now,
        player,
        stack.item,
        group,
        ticks,
    );
    // `LivingEntity.stopUsingItem`。
    let using = player.weapon_use.take();
    if parts
        .extended_hooks
        .contains(mc_bamboo_plugin::abi::PLAYER_STOP_USING_ITEM)
        && let Some(using) = &using
    {
        crate::plugin::stopped_using(
            parts.plugins,
            *parts.now,
            player,
            using.hand,
            using.item,
            using.time_held(),
        );
    }
    let was_using = using.is_some();
    player.sync.metadata_dirty = true;
    let position = player.position();
    if was_using
        && parts.has_game_event_observers
        && mc_bamboo_blocks::world::use_vibrations(&stack)
    {
        let context = parts.player_event_context(id);
        parts.emit_game_event(
            mc_bamboo_blocks::game_event::GameEvent::ItemInteractFinish,
            position,
            context,
        );
    }
    parts.links.send(id, &packet);
    if let Some(sound) = &component.disabled_sound {
        let pitch = 0.8 + parts.level_random.source().next_float() * 0.4;
        play_sound(parts, sound, position, 0.8, pitch);
    }
}

/// `BlocksAttacks.onBlocked`：`tookFull` 且挡下了时代替 `broadcastDamageEvent` 放格挡音
/// （音量 1、音高 `0.8 + level.random.nextFloat() * 0.4`，发给所有人）。
///
/// `BlocksAttacks.onBlocked`: on a full hit that was blocked, the block sound replaces
/// `broadcastDamageEvent` (volume 1, pitch `0.8 + level.random.nextFloat() * 0.4`, heard
/// by everyone).
pub(crate) fn on_blocked(parts: &mut HurtParts<'_>, id: PlayerId, component: &BlocksAttacks) {
    let Some(sound) = &component.block_sound else {
        return;
    };
    let Some(position) = parts.players.get(&id).map(Player::position) else {
        return;
    };
    let pitch = 0.8 + parts.level_random.source().next_float() * 0.4;
    play_sound(parts, sound, position, 1.0, pitch);
}

/// `ServerLevel.playSound(null, x, y, z, holder, PLAYERS, volume, pitch)`：种子取一次
/// 音效种子源，范围内所有玩家（含自己）都收到。
///
/// `ServerLevel.playSound(null, x, y, z, holder, PLAYERS, volume, pitch)`: one draw
/// from the sound seed source; every player in range, the source included, hears it.
fn play_sound(
    parts: &mut HurtParts<'_>,
    holder: &mc_bamboo_protocol::components::cursor::Holder<
        mc_bamboo_protocol::components::value::SoundEvent,
    >,
    position: Vec3,
    volume: f32,
    pitch: f32,
) {
    let (sound, inline) = shield::sound_of(holder);
    let packet = Sound {
        sound,
        inline,
        source: sounds::PLAYERS,
        x: position.x,
        y: position.y,
        z: position.z,
        volume,
        pitch,
        seed: parts.sound_seeds.source().next_long(),
    };
    crate::interaction::send_sound_to(parts.players, parts.links, None, &packet);
}

#[cfg(test)]
mod tests {
    use mc_bamboo_blocks::entity::mob::{DamageKind, DamageSource};
    use mc_bamboo_core::{Hand, Vec3};
    use mc_bamboo_data::items;
    use mc_bamboo_protocol::{
        item::ItemStack,
        packet::play::{ClientInformation, GameMode},
    };
    use uuid::Uuid;

    use crate::{inbound::PlayerId, player::Player, region::Region};

    /// 副手拿盾、朝南（yaw 0，视线 +Z）站着的玩家。
    ///
    /// A player facing south (yaw 0, looking along +Z) with a shield in the off hand.
    fn region_with_shield() -> (Region, PlayerId) {
        let mut region = Region::new(2, 20, false);
        region.global.difficulty = crate::world_state::Difficulty::Normal;
        let id = PlayerId(1);
        let mut player = Player::new(
            id,
            Uuid::nil(),
            "Test".to_owned(),
            GameMode::Survival,
            ClientInformation::default(),
            Vec3::new(0.5, 64.0, 0.5),
        );
        player.inventory.slots[crate::inventory::OFF_HAND] = ItemStack::new(items::SHIELD, 1);
        // 夹具当客户端已经加载完（`player_loaded`），否则 `isInvulnerableTo` 挡掉所有伤害。
        // The fixture's client has loaded (`player_loaded`); otherwise every hit is blocked.
        player.motion.mark_loaded();
        region.insert_player(player);
        (region, id)
    }

    fn melee_from(position: Vec3, weapon_seconds: f32) -> DamageSource {
        let mut source =
            DamageSource::environment(DamageKind::MobAttack).with_non_player_cause(true);
        source.attacker = Some(1 << 20);
        source.direct = Some(1 << 20);
        source.position = Some(position);
        source.disable_blocking_seconds = weapon_seconds;
        source
    }

    /// 举起盾，再把「已经举了多少刻」拨到 `held`。
    fn raise(region: &mut Region, id: PlayerId, held: i32) {
        assert!(super::start(region, id, Hand::Off));
        let using = region.players.get_mut(&id).unwrap().weapon_use.as_mut();
        using.unwrap().remaining = 72_000 - held;
    }

    fn hit(region: &mut Region, id: PlayerId, source: DamageSource, amount: f32) -> bool {
        let (mut level, ticks) = region.entity_level();
        let mut world = mc_bamboo_blocks::World::new(&mut level, ticks);
        world.hurt_player_from_mob(id.0, source, amount, None)
    }

    fn shield_damage(region: &Region, id: PlayerId) -> Option<i32> {
        mc_bamboo_blocks::durability::damage_of(
            &region.players[&id].inventory.slots[crate::inventory::OFF_HAND],
        )
    }

    #[test]
    fn the_shield_blocks_only_after_its_delay() {
        let (mut region, id) = region_with_shield();
        raise(&mut region, id, 4);
        assert!(super::blocking_item(&region.players[&id]).is_none());
        assert!(hit(
            &mut region,
            id,
            melee_from(Vec3::new(0.5, 64.0, 2.5), 0.0),
            3.0
        ));
        assert_eq!(region.players[&id].health.health, 17.0);
        assert_eq!(shield_damage(&region, id), Some(0));
    }

    #[test]
    fn a_raised_shield_takes_a_hit_from_the_front() {
        let (mut region, id) = region_with_shield();
        raise(&mut region, id, 5);
        assert!(!hit(
            &mut region,
            id,
            melee_from(Vec3::new(0.5, 64.0, 2.5), 0.0),
            3.0
        ));
        let player = &region.players[&id];
        assert_eq!(player.health.health, 20.0);
        // 完全挡下照样记无敌帧和受伤动画。
        assert_eq!(player.health.damage_cooldown, 20);
        assert_eq!(player.health.hurt_time, 10);
        // `ItemDamageFunction(3, 1, 1)`：挡下 3 点扣 `floor(1 + 3)` = 4。
        assert_eq!(shield_damage(&region, id), Some(4));
        assert_eq!(
            player
                .item_use_stats
                .custom(mc_bamboo_data::registries::custom_stat::DAMAGE_BLOCKED_BY_SHIELD),
            30
        );
        assert_eq!(player.item_use_stats.item_used(items::SHIELD), 1);
    }

    #[test]
    fn a_shield_does_not_cover_the_back_or_lava() {
        let (mut region, id) = region_with_shield();
        raise(&mut region, id, 5);
        assert!(hit(
            &mut region,
            id,
            melee_from(Vec3::new(0.5, 64.0, -1.5), 0.0),
            3.0
        ));
        assert_eq!(region.players[&id].health.health, 17.0);
        assert_eq!(shield_damage(&region, id), Some(0));
        let (mut region, id) = region_with_shield();
        raise(&mut region, id, 5);
        assert!(hit(
            &mut region,
            id,
            DamageSource::environment(DamageKind::Lava),
            4.0
        ));
        assert_eq!(region.players[&id].health.health, 16.0);
    }

    #[test]
    fn an_axe_puts_the_shield_on_cooldown() {
        let (mut region, id) = region_with_shield();
        raise(&mut region, id, 5);
        assert!(!hit(
            &mut region,
            id,
            melee_from(Vec3::new(0.5, 64.0, 2.5), 5.0),
            6.0
        ));
        let player = &region.players[&id];
        assert!(player.weapon_use.is_none());
        assert!(player.cooldowns.is_on_cooldown(items::SHIELD, None));
        assert_eq!(player.health.health, 20.0);
        // 冷却中右键什么也不做，但这一下仍归盾牌。
        assert!(super::start(&mut region, id, Hand::Off));
        assert!(region.players[&id].weapon_use.is_none());
        for _ in 0..100 {
            region.players.get_mut(&id).unwrap().cooldowns.tick();
        }
        assert!(super::start(&mut region, id, Hand::Off));
        assert!(region.players[&id].weapon_use.is_some());
    }

    #[test]
    fn a_piercing_arrow_goes_through() {
        let (mut region, id) = region_with_shield();
        raise(&mut region, id, 5);
        let mut source = DamageSource::environment(DamageKind::Arrow);
        source.position = Some(Vec3::new(0.5, 65.0, 2.5));
        source.direct_piercing = true;
        assert!(hit(&mut region, id, source, 3.0));
        assert_eq!(region.players[&id].health.health, 17.0);
        source.direct_piercing = false;
        region.players.get_mut(&id).unwrap().health.damage_cooldown = 0;
        assert!(!hit(&mut region, id, source, 3.0));
        assert_eq!(region.players[&id].health.health, 17.0);
    }

    /// 斧头破盾、切快捷栏槽位、以及死亡丢掉盾牌后的下一刻都发 `ITEM_INTERACT_FINISH`。
    ///
    /// Disabling a shield with an axe, switching the carried hotbar slot, and the tick
    /// after death drops the held shield all emit `ITEM_INTERACT_FINISH`.
    #[test]
    fn shield_disable_slot_switch_and_death_emit_item_interact_finish() {
        use mc_bamboo_blocks::{
            behaviour::misc::sculk_entity::{SculkSensorEntity, create_block_entity},
            game_event::GameEvent,
        };
        use mc_bamboo_core::BlockPos;
        use mc_bamboo_data::blocks;

        let setup_sensor = |region: &mut Region| {
            let sensor = BlockPos::new(2, 64, 0);
            region.chunks.set_block(sensor, blocks::SCULK_SENSOR);
            let (mut level, ticks) = region.block_level();
            let mut world = mc_bamboo_blocks::World::new(&mut level, ticks);
            world.set_block_entity(create_block_entity(sensor, false));
            sensor
        };

        // 1) 斧头破盾：`BlocksAttacks.disable` → `stopUsingItem` → `ITEM_INTERACT_FINISH`。
        let (mut region, id) = region_with_shield();
        raise(&mut region, id, 5);
        let sensor = setup_sensor(&mut region);
        assert!(!hit(
            &mut region,
            id,
            melee_from(Vec3::new(0.5, 64.0, 2.5), 5.0),
            6.0
        ));
        let candidate = region
            .block_entities
            .get::<SculkSensorEntity>(sensor)
            .and_then(SculkSensorEntity::candidate);
        assert_eq!(
            candidate.map(|(ev, _, _)| ev),
            Some(GameEvent::ItemInteractFinish)
        );

        // 2) 主手举盾时切换快捷栏槽位：`handleSetCarriedItem` → `stopUsingItem` → `ITEM_INTERACT_FINISH`。
        let (mut region, id) = region_with_shield();
        {
            let player = region.players.get_mut(&id).unwrap();
            player.inventory.slots[36] = ItemStack::new(items::SHIELD, 1);
            player.inventory.slots[45] = ItemStack::empty();
        }
        assert!(super::start(&mut region, id, Hand::Main));
        let sensor = setup_sensor(&mut region);
        crate::inventory::on_set_carried_item(&mut region, id, 1);
        assert!(region.players[&id].weapon_use.is_none());
        let candidate = region
            .block_entities
            .get::<SculkSensorEntity>(sensor)
            .and_then(SculkSensorEntity::candidate);
        assert_eq!(
            candidate.map(|(ev, _, _)| ev),
            Some(GameEvent::ItemInteractFinish)
        );

        // 3) 死亡丢掉盾牌后下一刻 `updatingUsingItem` 停用并发 `ITEM_INTERACT_FINISH`。
        let (mut region, id) = region_with_shield();
        raise(&mut region, id, 5);
        assert!(hit(
            &mut region,
            id,
            DamageSource::environment(DamageKind::GenericKill),
            f32::MAX,
        ));
        let sensor = setup_sensor(&mut region);
        crate::player_weapon::tick(&mut region);
        assert!(region.players[&id].weapon_use.is_none());
        let candidate = region
            .block_entities
            .get::<SculkSensorEntity>(sensor)
            .and_then(SculkSensorEntity::candidate);
        assert_eq!(
            candidate.map(|(ev, _, _)| ev),
            Some(GameEvent::ItemInteractFinish)
        );
    }

    /// 山羊冲撞那样在伤害之外单独问一次盾牌（`apply_item_blocking_player`）时，
    /// 破盾 `stopUsingItem` 的 `ITEM_INTERACT_FINISH` 也要投递出去。
    ///
    /// Asking the shield on its own, as a goat ram does (`apply_item_blocking_player`),
    /// still delivers the `ITEM_INTERACT_FINISH` of the disabling `stopUsingItem`.
    #[test]
    fn a_separate_shield_check_delivers_its_game_events() {
        use mc_bamboo_blocks::{
            behaviour::misc::sculk_entity::{SculkSensorEntity, create_block_entity},
            game_event::GameEvent,
        };
        use mc_bamboo_core::BlockPos;

        let sensor = BlockPos::new(2, 64, 0);
        let (mut region, id) = region_with_shield();
        raise(&mut region, id, 5);
        region
            .chunks
            .set_block(sensor, mc_bamboo_data::blocks::SCULK_SENSOR);
        {
            let (mut level, ticks) = region.block_level();
            let mut world = mc_bamboo_blocks::World::new(&mut level, ticks);
            world.set_block_entity(create_block_entity(sensor, false));
        }
        let blocked = {
            let (mut level, ticks) = region.entity_level();
            let mut world = mc_bamboo_blocks::World::new(&mut level, ticks);
            world.apply_item_blocking_player(id.0, melee_from(Vec3::new(0.5, 64.0, 2.5), 5.0), 6.0)
        };
        assert_eq!(blocked, 6.0);
        assert!(region.players[&id].weapon_use.is_none());
        let candidate = region
            .block_entities
            .get::<SculkSensorEntity>(sensor)
            .and_then(SculkSensorEntity::candidate);
        assert_eq!(
            candidate.map(|(event, _, _)| event),
            Some(GameEvent::ItemInteractFinish)
        );
    }
}
