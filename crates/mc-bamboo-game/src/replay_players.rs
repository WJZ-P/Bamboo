//! 对拍用：生物对拍的假世界借一个真的 [`Region`] 来放玩家，生物打玩家时走
//! 和精确驱动同一个正式入口（[`crate::player_hurt::hurt_player_by_mob`]）。
//!
//! Oracle helper: the mob oracle's fake world keeps its players in a real
//! [`Region`], so mob hits run the same production entry as the precise driver.

use std::sync::{Arc, Mutex};

use mc_bamboo_blocks::entity::{EntityUid, ctx::PlayerView, mob::DamageSource};
use mc_bamboo_core::{Hand, Vec3};
use mc_bamboo_protocol::{
    item::ItemStack,
    packet::play::{ClientInformation, GameMode},
};

use crate::{inbound::PlayerId, player::Player, region::Region};

/// 一名对拍玩家的起点。
#[derive(Debug, Clone)]
pub struct ReplayPlayerSetup {
    pub id: i32,
    pub uuid: u128,
    pub name: String,
    pub position: Vec3,
    pub health: f32,
    /// 玩家实体随机源的初始种子（`JavaRandom::new`）。
    pub seed: i64,
    /// 创造模式（否则生存）。
    pub creative: bool,
}

#[derive(Clone, Default)]
pub(crate) struct Capture(Arc<Mutex<Vec<u8>>>);

impl crate::inbound::PlayerSink for Capture {
    fn send(&mut self, frames: crate::outgoing::Outgoing) -> bool {
        self.0
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .extend(frames.to_raw_bytes());
        true
    }

    fn close(&mut self) {}
}

/// 放对拍玩家的区域和每名玩家收到的包。
pub struct ReplayPlayers {
    region: Region,
    captures: Vec<(PlayerId, Capture)>,
    /// 这一「击退事件」里发给玩家的速度包（额外击退 / 音波冲量）。
    /// 对拍逐刻读走后清空，只看击退那一刻有没有值。
    motion_packet: Option<Vec3>,
}

impl ReplayPlayers {
    /// 建一个只放玩家的区域。`difficulty` 是难度 ID。
    pub fn new(difficulty: i32, players: &[ReplayPlayerSetup]) -> Self {
        let mut region = Region::new(2, 20, false);
        region.global.difficulty = match difficulty {
            0 => crate::world_state::Difficulty::Peaceful,
            1 => crate::world_state::Difficulty::Easy,
            3 => crate::world_state::Difficulty::Hard,
            _ => crate::world_state::Difficulty::Normal,
        };
        let mut captures = Vec::new();
        for setup in players {
            let id = PlayerId(setup.id);
            let mut player = Player::new(
                id,
                uuid::Uuid::from_u128(setup.uuid),
                setup.name.clone(),
                if setup.creative {
                    GameMode::Creative
                } else {
                    GameMode::Survival
                },
                ClientInformation::default(),
                setup.position,
            );
            player.health.health = setup.health;
            player.health_sync = crate::player_hurt::HealthSync::of(&player);
            player.random = mc_bamboo_blocks::entity::JavaRandom::new(setup.seed);
            // 官方一侧的假连接一律算客户端已加载（`hasClientLoaded` 恒真），这边也一开始就加载完。
            // The official side's fake connections always count as loaded (`hasClientLoaded` is
            // always true); these players start loaded as well.
            player.motion.mark_loaded();
            let capture = Capture::default();
            region.links.add(id, Box::new(capture.clone()));
            region.insert_player(player);
            captures.push((id, capture));
        }
        Self {
            region,
            captures,
            motion_packet: None,
        }
    }

    /// 生物读到的玩家视图，和正式驱动的 `for_each_player` 同一个构造。
    pub fn views(&self) -> Vec<PlayerView> {
        self.region
            .players
            .iter()
            .map(|(id, player)| player.view(*id))
            .collect()
    }

    /// 观察者读取的玩家装备，按槽位枚举顺序。
    ///
    /// The player's equipment as seen by the observer, in slot ordinal order.
    pub fn visibility_equipment(&self, target: EntityUid) -> [Option<&ItemStack>; 8] {
        self.region
            .players
            .get(&PlayerId(target))
            .map_or([None; 8], |player| player.inventory.visibility_equipment())
    }

    /// 用场景的实体表走正式玩家死亡入口，核对中立生物的消气。
    /// Exercise the production death path with the scene's entities.
    pub fn kill_with_entities(
        &mut self,
        id: EntityUid,
        entities: &mut mc_bamboo_blocks::entity::Entities,
        forgive: bool,
    ) {
        std::sync::Arc::make_mut(&mut self.region.global.rules).assign(
            mc_bamboo_data::gamerules::FORGIVE_DEAD_PLAYERS,
            if forgive { "true" } else { "false" },
        );
        std::mem::swap(&mut self.region.entities, entities);
        crate::player_hurt::hurt_player(
            &mut self.region,
            PlayerId(id),
            DamageSource::environment(mc_bamboo_blocks::entity::mob::DamageKind::GenericKill),
            f32::MAX,
            &mut None,
        );
        std::mem::swap(&mut self.region.entities, entities);
    }

    /// 借用场景的实体表，跑玩家这一刻的推挤。
    /// Run the player push phase against the replay's entities.
    pub fn push_nearby_mobs(
        &mut self,
        entities: &mut mc_bamboo_blocks::entity::Entities,
        runs_normally: bool,
    ) {
        self.region.global.ticking.runs_normally = runs_normally;
        std::mem::swap(&mut self.region.entities, entities);
        let positions = self
            .region
            .players
            .iter()
            .map(|(id, p)| (*id, p.position()))
            .collect::<Vec<_>>();
        for (id, end) in positions {
            crate::player_move::push_entities(&mut self.region, id, end, true);
        }
        std::mem::swap(&mut self.region.entities, entities);
    }

    /// 向对拍世界借出正式的受伤入口，盔甲和盾牌使用外层世界的随机源。
    /// Lend the production damage hooks to the replay world, sharing its random source for armour and shields.
    pub fn damage_level<'a>(
        &'a mut self,
        level_random: &'a mc_bamboo_blocks::LevelRandom,
    ) -> impl mc_bamboo_blocks::Level + 'a {
        let (mut level, _) = self.region.entity_level();
        level.random = level_random;
        level
    }

    /// 这名玩家装备上被打者一侧的命中后附魔效果（荆棘），和正式路径的
    /// `player_victim_effects_now` 同一份读法。
    ///
    /// The victim-side post-attack effects (Thorns) on this player's equipment, read like
    /// the production `player_victim_effects_now`.
    pub fn victim_effects(
        &self,
        target: EntityUid,
    ) -> Option<Vec<mc_bamboo_blocks::entity::post_attack::VictimEffect>> {
        let player = self.region.players.get(&PlayerId(target))?;
        Some(mc_bamboo_blocks::entity::post_attack::victim_effects(
            mc_bamboo_blocks::entity::mob::equipment::SLOTS
                .into_iter()
                .filter_map(|slot| Some((slot, player.inventory.equipment(slot)?))),
        ))
    }

    /// 山羊冲撞单独问一次盾牌（`LivingEntity.applyItemBlocking`），返回挡下的量和
    /// 这期间攒下的游戏事件。
    ///
    /// A goat ram asking the shield on its own; returns the blocked amount and the game
    /// events queued meanwhile.
    pub fn apply_item_blocking(
        &mut self,
        target: EntityUid,
        source: DamageSource,
        amount: f32,
        level_random: &mc_bamboo_blocks::LevelRandom,
    ) -> (f32, Vec<mc_bamboo_blocks::level::PendingGameEvent>) {
        let mut parts = self.region.hurt_parts();
        parts.level_random = level_random;
        let blocked = crate::player_shield::apply_item_blocking(
            &mut parts,
            PlayerId(target),
            &source,
            amount,
        )
        .blocked;
        (blocked, std::mem::take(&mut parts.game_events))
    }

    /// 让玩家朝 `yaw`（身体和头一起），举盾的格挡角度读头的朝向。
    ///
    /// Face the player towards `yaw` (body and head); the shield angle reads the head yaw.
    pub fn face(&mut self, target: EntityUid, yaw: f32) {
        if let Some(player) = self.region.players.get_mut(&PlayerId(target)) {
            player.yaw = yaw;
            player.head_yaw = yaw;
        }
    }

    /// 盾牌 / 图腾场景：给玩家副手放一件物品。
    ///
    /// Shield / totem scenes: put an item in the player's off hand.
    pub fn set_off_hand(&mut self, target: EntityUid, item: i32) {
        if let Some(player) = self.region.players.get_mut(&PlayerId(target)) {
            player.inventory.slots[crate::inventory::OFF_HAND] = if item == 0 {
                ItemStack::empty()
            } else {
                ItemStack::new(item, 1)
            };
        }
    }

    /// 走正式入口举起副手的盾（`Item.use` 的 `BLOCKS_ATTACKS` 一支），再把已举刻数
    /// 拨到 `held`（`useItemRemaining = 72000 - held`）。
    ///
    /// Raise the off-hand shield through the production entry, then set the ticks held
    /// to `held` (`useItemRemaining = 72000 - held`).
    pub fn raise_off_hand(&mut self, target: EntityUid, held: i32) {
        let id = PlayerId(target);
        crate::player_shield::start(&mut self.region, id, Hand::Off);
        if let Some(player) = self.region.players.get_mut(&id)
            && let Some(using) = player.weapon_use.as_mut()
        {
            using.remaining = 72_000 - held;
        }
    }

    /// 盾牌场景的玩家阶段：使用物品的倒计时（`updateUsingItem`，盾牌没有 `onUseTick`）
    /// 和 `ItemCooldowns.tick()`（到点的冷却发 0 刻冷却包），和正式驱动同一个入口。
    ///
    /// The shield scenes' player phase: the use countdown (`updateUsingItem`; a shield
    /// has no `onUseTick`) and `ItemCooldowns.tick()` through the production entries.
    pub fn shield_tick(&mut self) {
        crate::player_weapon::tick(&mut self.region);
        crate::ender_pearl::tick(&mut self.region);
    }

    /// 盾牌 / 图腾场景逐刻比的玩家状态：血量位、吸收位、随机源、在用物品、哪只手、
    /// 剩余刻数、主手（物品、数量、耐久损耗）、副手、盾牌冷却剩余、Y、X、Z 速度位，
    /// 后面接效果（ID、时长、等级）。
    ///
    /// The per-tick player state of the shield / totem scenes: health and absorption
    /// bits, random, item in use, hand, remaining ticks, main and off hand (item, count,
    /// damage), shield cooldown left, Y, X, Z velocity bits, then effects (id, duration,
    /// level).
    pub fn shield_state(&self, target: EntityUid) -> Vec<i64> {
        let Some(player) = self.region.players.get(&PlayerId(target)) else {
            return Vec::new();
        };
        let stack = |hand: Hand| {
            let held = player.inventory.held(hand);
            if held.is_empty() {
                [0, 0, 0]
            } else {
                [
                    i64::from(held.item),
                    i64::from(held.count),
                    i64::from(mc_bamboo_blocks::durability::damage_of(held).unwrap_or(0)),
                ]
            }
        };
        let using = player.weapon_use.as_ref();
        let mut out = vec![
            i64::from(player.health.health.to_bits() as i32),
            i64::from(player.health.absorption.to_bits() as i32),
            player.random.state(),
            i64::from(using.is_some()),
            i64::from(using.is_some_and(|using| using.hand == Hand::Off)),
            i64::from(using.map_or(0, |using| using.remaining)),
        ];
        out.extend(stack(Hand::Main));
        out.extend(stack(Hand::Off));
        out.push(i64::from(
            player
                .cooldowns
                .remaining(mc_bamboo_data::items::SHIELD, None),
        ));
        out.push(player.motion.delta.y.to_bits() as i64);
        out.push(player.motion.delta.x.to_bits() as i64);
        out.push(player.motion.delta.z.to_bits() as i64);
        for effect in player.effects.entries() {
            out.extend([
                i64::from(effect.effect),
                i64::from(effect.duration),
                i64::from(effect.amplifier),
            ]);
        }
        out
    }

    /// 音波命中给玩家的速度冲量：`Entity.push(dx, dy, dz)`。
    pub fn push(&mut self, target: EntityUid, push: Vec3) {
        let sent = {
            let mut parts = self.region.hurt_parts();
            crate::player_hurt::push_player(&mut parts, PlayerId(target), push)
        };
        if sent.is_some() {
            self.motion_packet = sent;
        }
    }

    /// 读走这一击退事件发给玩家的速度包；没有就 `None`。
    pub fn take_motion_packet(&mut self) -> Option<Vec3> {
        self.motion_packet.take()
    }

    /// 玩家的 `KNOCKBACK_RESISTANCE` 属性值（疣猪兽顶飞读它），没这个人时是 `None`。
    ///
    /// The player's `KNOCKBACK_RESISTANCE` (read by the hoglin's throw); `None` if absent.
    pub fn knockback_resistance(&self, target: EntityUid) -> Option<f64> {
        self.region
            .players
            .get(&PlayerId(target))
            .map(|p| crate::player_hurt::knockback_resistance(p))
    }

    /// 生物给玩家的额外击退：`LivingEntity.knockback(strength, dx, dz)`。
    pub fn knock_back(&mut self, target: EntityUid, strength: f64, dx: f64, dz: f64) {
        let sent = {
            let mut parts = self.region.hurt_parts();
            crate::player_hurt::knock_back_player(&mut parts, PlayerId(target), strength, (dx, dz))
        };
        if sent.is_some() {
            self.motion_packet = sent;
        }
    }

    /// 生物给玩家点火。
    pub fn ignite(&mut self, target: EntityUid, ticks: i32) {
        if let Some(player) = self.region.players.get_mut(&PlayerId(target)) {
            crate::player_environment::ignite_player(player, ticks);
        }
    }

    /// 生物 / 喷溅药水给玩家挂一个非瞬时状态效果。
    ///
    /// Applies a non-instant status effect to a replay player.
    pub fn give_effect(
        &mut self,
        target: EntityUid,
        instance: mc_bamboo_blocks::entity::mob::effects::EffectInstance,
    ) {
        crate::player_effects::give(&mut self.region, PlayerId(target), instance);
    }

    /// 喷溅药水按距离缩放给玩家回血。
    ///
    /// Heals a replay player by a distance-scaled amount.
    pub fn heal(&mut self, target: EntityUid, amount: f32) {
        if let Some(player) = self.region.players.get_mut(&PlayerId(target))
            && player.health.health > 0.0
        {
            let max = crate::player_effects::max_health(player);
            player.health.health = (player.health.health + amount).min(max);
        }
    }

    /// 末影珍珠的传送：`ServerPlayer.teleport` 成功后的位置、速度清零和下落距离清零。
    ///
    /// An ender pearl teleport: the position plus the zeroed velocity and fall distance
    /// of a successful `ServerPlayer.teleport`.
    pub fn teleport(&mut self, target: EntityUid, position: Vec3) {
        let Region {
            players,
            player_grid,
            ..
        } = &mut self.region;
        let Some(player) = players.get_mut(&PlayerId(target)) else {
            return;
        };
        player.motion.delta = Vec3::default();
        player.motion.fall_distance = 0.0;
        player.on_ground = false;
        player.set_position(player_grid, position);
    }

    /// 对拍里玩家此刻的位置。
    ///
    /// The replay player's current position.
    pub fn position(&self, target: EntityUid) -> Vec3 {
        self.region
            .players
            .get(&PlayerId(target))
            .map_or(Vec3::default(), |player| player.position())
    }

    /// 玩家剩下的着火刻数（`getRemainingFireTicks`），被小火球点着后对拍读它。
    ///
    /// The player's remaining fire ticks (`getRemainingFireTicks`), read after a small
    /// fireball sets it alight.
    pub fn fire_ticks(&self, target: EntityUid) -> i32 {
        self.region
            .players
            .get(&PlayerId(target))
            .map_or(0, |player| player.environment.remaining_fire_ticks)
    }

    /// 设玩家的朝向（`yaw`/`pitch`），末影螨 `snapTo` 主人时读它。
    ///
    /// Set the player's facing, read when an endermite snaps to its owner.
    pub fn set_rotation(&mut self, target: EntityUid, yaw: f32, pitch: f32) {
        if let Some(player) = self.region.players.get_mut(&PlayerId(target)) {
            player.yaw = yaw;
            player.pitch = pitch;
        }
    }

    /// 把主人设成「已死亡」：血量归零（`LivingEntity.isAlive()` 为假、忠诚三叉戟
    /// 判定主人不可接受），并置 `ServerPlayer.dead`（`state()` 的死亡位、`sync_health`
    /// 跳过死人）。对拍里对应官方 `player.setHealth(0)`。
    ///
    /// Mark the owner dead: zero health (so `LivingEntity.isAlive()` is false and
    /// a loyal trident drops) plus `ServerPlayer.dead` (the `state()` dead bit and
    /// `sync_health` skipping dead players). Mirrors official `player.setHealth(0)`.
    pub fn set_dead(&mut self, target: EntityUid) {
        if let Some(player) = self.region.players.get_mut(&PlayerId(target)) {
            player.health.health = 0.0;
            player.health_sync = crate::player_hurt::HealthSync::of(player);
            player.dead = true;
        }
    }

    /// 把主人设成旁观者（`ServerPlayerGameMode.gameModeForPlayer`），忠诚三叉戟
    /// 判定主人不可接受；直接改字段以避开 `setGameMode` 发包。
    ///
    /// Make the owner a spectator so a loyal trident rejects them; set the field
    /// directly to avoid the packets `setGameMode` would send.
    pub fn set_spectator(&mut self, target: EntityUid) {
        if let Some(player) = self.region.players.get_mut(&PlayerId(target)) {
            player.game_mode = GameMode::Spectator;
        }
    }

    /// 玩家当前生效的效果列表：`[效果 ID, 剩余时长, 等级]`（按 ID 升序）。
    ///
    /// Active effects on a replay player as `[effect_id, duration, amplifier]` sorted by id.
    pub fn effects(&self, target: EntityUid) -> Vec<[i32; 3]> {
        self.region
            .players
            .get(&PlayerId(target))
            .map_or_else(Vec::new, |player| {
                player
                    .effects
                    .entries()
                    .iter()
                    .map(|effect| [effect.effect, effect.duration, effect.amplifier])
                    .collect()
            })
    }

    /// 玩家阶段的 `set_health`（官方 `ServerPlayer.doTick`）：血量快照变了就补一包。
    /// 活着的玩家被生物打中时不当场发，等这里。
    pub fn sync_health(&mut self) {
        let mut pending = Vec::new();
        for (id, player) in &mut self.region.players {
            let now = crate::player_hurt::HealthSync::of(player);
            if now != player.health_sync {
                player.health_sync = now;
                pending.push((
                    *id,
                    mc_bamboo_protocol::packet::play::SetHealth {
                        health: now.health,
                        food: now.food,
                        saturation: player.health.food.saturation,
                    },
                ));
            }
        }
        for (id, packet) in pending {
            self.region.links.send(id, &packet);
        }
    }

    /// 每刻推进受伤冷却和受伤动画（`ServerPlayer.tick` / `LivingEntity.baseTick` 的那两项）。
    pub fn tick_cooldowns(&mut self) {
        for player in self.region.players.values_mut() {
            player.health.tick_cooldowns();
        }
    }

    /// 注入下雨（激流 `releaseUsing` 的 `isInWaterOrRain()` 门槛）。
    ///
    /// Inject rain for riptide's `isInWaterOrRain()` release gate.
    pub fn set_raining(&mut self, raining: bool) {
        let level = if raining { 1.0 } else { 0.0 };
        self.region.global.weather.rain_level = level;
        self.region.global.weather.o_rain_level = level;
        self.region.global.weather.raining = raining;
        self.region.global.block_weather.rain_level = level;
    }

    /// 给主手装上物品并开始使用（`TridentItem.use` 的注册部分）。
    ///
    /// Equip the main hand and start using it (the registration half of
    /// `TridentItem.use`).
    pub fn start_use(&mut self, target: EntityUid, held: ItemStack) -> bool {
        let id = PlayerId(target);
        {
            let Some(player) = self.region.players.get_mut(&id) else {
                return false;
            };
            let slot = player.inventory.hand_slot(Hand::Main);
            player.inventory.slots[slot] = held;
        }
        crate::player_weapon::start(&mut self.region, id, Hand::Main)
    }

    /// 蓄力 `held` 刻后松手（`LivingEntity.useItemRemaining` 直接置成
    /// `72000 - held`），走正式的 `release` 入口。
    ///
    /// Release after `held` ticks (set `LivingEntity.useItemRemaining` to
    /// `72000 - held`) through the production `release` entry.
    pub fn release(&mut self, target: EntityUid, held: i32) {
        let id = PlayerId(target);
        if let Some(player) = self.region.players.get_mut(&id)
            && let Some(using) = player.weapon_use.as_mut()
        {
            using.remaining = 72_000 - held;
        }
        // 和正式服务端一样，先按装备重建属性表（手里三叉戟的攻击速度修饰符）。
        // Rebuild the attribute table from equipment first, like the server tick.
        crate::player_attributes::rebuild(&mut self.region);
        crate::player_weapon::release(&mut self.region, id);
    }

    /// 只跑一轮玩家间元数据同步（`startUsingItem` / 松手当刻的发包）。
    ///
    /// Run just one round of player metadata sync (the `startUsingItem` /
    /// release tick sends its packet on that same tick).
    pub fn sync_once(&mut self) {
        crate::entity_sync::update_derived_state(&mut self.region);
        crate::entity_sync::sync_entities(&mut self.region);
    }

    /// 用物品逐刻状态、自旋攻击和玩家间同步包的一轮官方 tick 顺序。
    ///
    /// One vanilla-tick slice for using an item, the auto-spin attack and
    /// player-to-player sync packets, in the official order.
    pub fn spin_tick(&mut self) {
        // 官方对拍一侧不跑 `ServerPlayer.doTick` 的 `Player.aiStep`，
        // `attackStrengthTicker` 恒为 0；这里也不推进它。
        // The official oracle side does not run `Player.aiStep`, so
        // `attackStrengthTicker` stays 0; do not advance it here either.
        // 正式服务端每刻先重建属性表再攻击（`world.rs` 的 `player_attributes::rebuild`），
        // 攻击冷却要读手里三叉戟的攻击速度修饰符。
        // The server rebuilds the attribute table before attacking each tick; the
        // attack cooldown reads the held trident's attack-speed modifier.
        crate::player_attributes::rebuild(&mut self.region);
        crate::player_auto_spin::tick(&mut self.region);
        crate::player_weapon::tick(&mut self.region);
        crate::entity_sync::update_derived_state(&mut self.region);
        crate::entity_sync::sync_entities(&mut self.region);
    }

    /// 客户端 `RequestStats` 之后 `ServerStatsCounter.sendStats` 发的累计值。
    ///
    /// The cumulative stats `ServerStatsCounter.sendStats` sends after a
    /// client `RequestStats`.
    pub fn request_stats(&mut self, target: EntityUid) {
        crate::chat::on_client_command(
            &mut self.region,
            PlayerId(target),
            mc_bamboo_protocol::packet::play::ClientCommandKind::RequestStats,
        );
    }

    /// 逐刻的 `ITEM_USED` 统计累计值（物品 ID 升序）。
    ///
    /// Per-tick cumulative `ITEM_USED` stat values, sorted by item id.
    pub fn item_used_stats(&self, target: EntityUid) -> Vec<(i32, i32)> {
        self.region
            .players
            .get(&PlayerId(target))
            .map_or_else(Vec::new, |player| player.item_use_stats.values())
    }

    /// 自旋攻击状态和生物标志位：`[剩余刻数, 生物标志位字节]`。
    ///
    /// Auto-spin state and living flags: `[ticks left, living flags byte]`.
    pub fn spin_state(&self, target: EntityUid) -> [i64; 2] {
        self.region
            .players
            .get(&PlayerId(target))
            .map_or([0; 2], |player| {
                // `EntitySync::Metadata::of`：使用物品位 0/1 加自旋攻击位 4。
                // `EntitySync::Metadata::of`: the using-item bits (0/1) plus
                // the auto-spin-attack bit (4).
                let using = player
                    .weapon_use
                    .as_ref()
                    .map_or(0, |active| 1 | (u8::from(active.hand == Hand::Off) << 1));
                [
                    i64::from(player.auto_spin_attack.ticks),
                    i64::from(using | crate::player_auto_spin::living_flag(player)),
                ]
            })
    }

    /// 把生物放到区域实体表里，让 `Player.attack` 能解析出自旋攻击的目标。
    ///
    /// Put a mob into the region's entity table so `Player.attack` can resolve
    /// it as the spin-attack target.
    pub fn add_spin_target(&mut self, entity: mc_bamboo_blocks::entity::Entity) -> i32 {
        self.region.entities.spawn(entity)
    }

    /// 区域实体表里第一只生物的 ID（对拍里就是自旋攻击的牛）。
    ///
    /// The first mob's id in the region entity table (the spin target here).
    pub fn first_mob_uid(&self) -> Option<EntityUid> {
        self.region.entities.ids().into_iter().next()
    }

    /// 自旋攻击目标此刻的血量位。
    ///
    /// The spin-attack target's health bits this tick.
    pub fn spin_target_health(&self, uid: EntityUid) -> Option<i64> {
        self.region
            .entities
            .public_at(uid)
            .map(|public| match &public.kind {
                mc_bamboo_blocks::entity::KindPublic::Mob(mob) => {
                    i64::from(mob.health.to_bits() as i32)
                }
                _ => 0,
            })
    }

    /// `ElderGuardian.customServerAiStep`：给挂上挖掘疲劳的玩家发
    /// `GUARDIAN_ELDER_EFFECT` 游戏事件包（静音时参数 0、否则 1）。
    ///
    /// `ElderGuardian.customServerAiStep`: send the `GUARDIAN_ELDER_EFFECT`
    /// game-event packet (param 0 when silent, else 1).
    pub fn guardian_elder_effect(&mut self, target: EntityUid, silent: bool) {
        use mc_bamboo_protocol::packet::play::GameEvent;
        let packet = GameEvent {
            event: GameEvent::GUARDIAN_ELDER_EFFECT,
            param: if silent { 0.0 } else { 1.0 },
        };
        self.region
            .links
            .send(crate::inbound::PlayerId(target), &packet);
    }

    /// 对拍场景设玩家游戏模式（0 生存 / 1 创造 / 2 冒险 / 3 旁观）。
    /// `ReplayPlayerSetup` 只带 creative 布尔，其余模式用这个补上。
    ///
    /// Set the game mode for a replay player (0 survival / 1 creative /
    /// 2 adventure / 3 spectator); `ReplayPlayerSetup` only carries a bool.
    pub fn set_game_mode(&mut self, target: EntityUid, game_mode: i32) {
        let mode = match game_mode {
            1 => GameMode::Creative,
            2 => GameMode::Adventure,
            3 => GameMode::Spectator,
            _ => GameMode::Survival,
        };
        if let Some(player) = self.region.players.get_mut(&PlayerId(target)) {
            player.game_mode = mode;
        }
    }

    /// 给弹射物定点场景设无敌、火焰和冰冻初值。
    ///
    /// Set invulnerability, fire and freezing in a projectile fixture.
    pub fn set_arrow_target(
        &mut self,
        target: EntityUid,
        invulnerable: bool,
        thermal: Option<[i32; 2]>,
    ) {
        let player = self.region.players.get_mut(&PlayerId(target)).unwrap();
        if invulnerable {
            player.game_mode = GameMode::Creative;
        }
        if let Some([fire, frozen]) = thermal {
            player.environment.remaining_fire_ticks = fire;
            player.environment.ticks_frozen = frozen;
        }
    }

    /// 火焰和冰冻计时独立于血量快照。
    ///
    /// Returns the fire timer and freeze timer separately from the health snapshot.
    pub fn arrow_target_thermal(&self, target: EntityUid) -> [i32; 2] {
        let env = &self.region.players[&PlayerId(target)].environment;
        [env.remaining_fire_ticks, env.ticks_frozen]
    }

    /// 比较箭命中的附魔推力单独使用的玩家速度。
    ///
    /// Player velocity for comparison of the arrow's enchanted push.
    pub fn arrow_target_motion(&self, target: EntityUid) -> Vec3 {
        self.region.players[&PlayerId(target)].motion.delta
    }

    /// 给玩家穿上一件装备，再像官方 `detectEquipmentUpdates` 那样把它的修饰符刷进属性表。
    ///
    /// Put one piece of equipment on the player, then refresh the attribute table from it
    /// like vanilla `detectEquipmentUpdates`.
    pub fn equip(
        &mut self,
        target: EntityUid,
        slot: mc_bamboo_protocol::packet::play::EquipmentSlot,
        stack: ItemStack,
    ) {
        let Some(player) = self.region.players.get_mut(&PlayerId(target)) else {
            return;
        };
        if let Some(cell) = player.inventory.equipment_mut(slot) {
            *cell = stack;
        }
        crate::player_attributes::rebuild_player(player, false);
    }

    /// 逐刻比对的盔甲状态：脚、腿、胸、头四格各 [物品 ID, 耐久损耗, 数量]（空槽全 0），
    /// 最后是护甲属性值的位。
    ///
    /// The per-tick armour state: feet, legs, chest and head as [item id, damage, count]
    /// (all zero when empty), then the bits of the armour attribute.
    pub fn armor_state(&self, target: EntityUid) -> [i64; 13] {
        use mc_bamboo_protocol::packet::play::EquipmentSlot;
        let mut state = [0_i64; 13];
        let Some(player) = self.region.players.get(&PlayerId(target)) else {
            return state;
        };
        for (index, slot) in [
            EquipmentSlot::Feet,
            EquipmentSlot::Legs,
            EquipmentSlot::Chest,
            EquipmentSlot::Head,
        ]
        .into_iter()
        .enumerate()
        {
            if let Some(stack) = player.inventory.equipment(slot)
                && !stack.is_empty()
            {
                state[index * 3] = i64::from(stack.item);
                state[index * 3 + 1] =
                    i64::from(mc_bamboo_blocks::durability::damage_of(stack).unwrap_or(0));
                state[index * 3 + 2] = i64::from(stack.count);
            }
        }
        state[12] = player
            .attributes
            .value(mc_bamboo_data::registries::attribute::ARMOR)
            .to_bits() as i64;
        state
    }

    /// 逐刻比对的玩家状态：血量位、受伤冷却、受伤动画、是否死亡、着火刻数。
    pub fn state(&self, target: EntityUid) -> [i64; 5] {
        self.region
            .players
            .get(&PlayerId(target))
            .map_or([0; 5], |player| {
                [
                    i64::from(player.health.health.to_bits()),
                    i64::from(player.health.damage_cooldown),
                    i64::from(player.health.hurt_time),
                    i64::from(player.dead),
                    i64::from(player.environment.remaining_fire_ticks),
                ]
            })
    }

    /// 这一刻区域里产生的音效效果（自旋攻击命中 / 激流松手）。
    ///
    /// Sound effects produced in the region this tick (spin hit / riptide
    /// release).
    pub fn take_sound_effects(&mut self) -> Vec<mc_bamboo_blocks::Effect> {
        std::mem::take(&mut self.region.sound_effects)
            .into_iter()
            .collect()
    }

    /// 把爆炸包发给区域里 64 格内的玩家，和正式路径 `Effect::Explode` 同一个入口。
    ///
    /// Sends the blast packet to players within 64 blocks, the same entry the
    /// production `Effect::Explode` path uses.
    #[allow(clippy::too_many_arguments)]
    pub fn send_explode(
        &mut self,
        center: Vec3,
        radius: f32,
        block_count: i32,
        hit_players: &[(EntityUid, Vec3)],
        is_small: bool,
        play_sound: bool,
        style: mc_bamboo_blocks::ExplosionStyle,
    ) {
        crate::interaction::send_explode(
            &mut self.region,
            center,
            radius,
            block_count,
            hit_players,
            is_small,
            play_sound,
            style,
        );
    }

    /// 主人聊天包对拍的规则和攻击者主手装备。
    /// Install the death-message rule and the attacker's held weapon for packet replay.
    pub fn setup_pet_death(&mut self, attacker: EntityUid, held: ItemStack, show: bool) {
        std::sync::Arc::make_mut(&mut self.region.global.rules).assign(
            mc_bamboo_data::gamerules::SHOW_DEATH_MESSAGES,
            if show { "true" } else { "false" },
        );
        if let Some(player) = self.region.players.get_mut(&PlayerId(attacker)) {
            let slot = player.inventory.hand_slot(Hand::Main);
            player.inventory.slots[slot] = held;
        }
    }

    /// 通过正式的生物事件分发路径给玩家发包。
    /// Dispatch through the production mob event and owner messaging paths.
    pub fn send_mob_events(
        &mut self,
        entities: &mut mc_bamboo_blocks::entity::Entities,
        events: &[(i32, Vec<mc_bamboo_blocks::entity::mob::MobEvent>)],
    ) {
        let mut global = crate::global::Global::default();
        let mut port = crate::global_port::GlobalPort::Direct(&mut global);
        std::mem::swap(&mut self.region.entities, entities);
        crate::entity_tracking::send_mob_events(&mut port, &mut self.region, events);
        std::mem::swap(&mut self.region.entities, entities);
    }

    /// 取走这名玩家这一刻收到的全部包，每项是「包 ID + 包体」。
    pub fn take_packets(&mut self, target: EntityUid) -> Vec<Vec<u8>> {
        self.region.links.flush();
        let Some((_, capture)) = self.captures.iter().find(|(id, _)| id.0 == target) else {
            return Vec::new();
        };
        capture.take_packets()
    }
}

impl Capture {
    pub(crate) fn take_packets(&self) -> Vec<Vec<u8>> {
        let bytes = std::mem::take(
            &mut *self
                .0
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner()),
        );
        let mut rest = bytes.as_slice();
        let mut out = Vec::new();
        while let Ok(Some(bounds)) =
            mc_bamboo_protocol::frame::find_frame(rest, mc_bamboo_protocol::frame::MAX_FRAME_LEN)
        {
            let end = bounds.header_len + bounds.payload_len;
            out.push(rest[bounds.header_len..end].to_vec());
            rest = &rest[end..];
        }
        out
    }
}
