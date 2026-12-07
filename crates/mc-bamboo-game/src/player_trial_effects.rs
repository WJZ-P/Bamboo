//! 玩家身上的四个试炼效果：受伤时寄生生蠹虫（`InfestedMobEffect.onMobHurt`），被杀死移除时
//! 编织 / 盘旋 / 渗浆（`LivingEntity.triggerOnDeathMobEffects(KILLED)`）。取数和查方块的那一半
//! 和生物共用 [`mc_bamboo_blocks::entity::mob::trial_effects`]。
//!
//! The trial effects on a player: infested silverfish when hurt
//! (`InfestedMobEffect.onMobHurt`) and weaving / wind charged / oozing when removed as
//! killed (`LivingEntity.triggerOnDeathMobEffects(KILLED)`). The drawing and block-reading half
//! is shared with mobs in [`mc_bamboo_blocks::entity::mob::trial_effects`].

use mc_bamboo_blocks::{
    World,
    entity::{
        JavaRandom,
        mob::{effects::EffectMap, trial_effects},
    },
    shape::Aabb,
};
use mc_bamboo_core::{BlockPos, Vec3};
use mc_bamboo_data::registries::{entity_type, mob_effect};

use crate::{inbound::PlayerId, player_hurt::HurtParts, region::Region};

/// 死后第几刻 `remove(KILLED)`：官方 `LivingEntity.tickDeath` 在 `deathTime >= 20` 时移除。
///
/// The tick after death of `remove(KILLED)`: vanilla `LivingEntity.tickDeath` removes at
/// `deathTime >= 20`.
pub(crate) const DEATH_REMOVAL_TICKS: i32 = 20;

/// `Avatar.POSES` 里 `DYING` 的 `EntityDimensions.fixed(0.2F, 0.2F)`：`die` 先 `setPose(DYING)`，
/// 之后的回调读到的包围盒都是它。
///
/// `EntityDimensions.fixed(0.2F, 0.2F)` of `DYING` in `Avatar.POSES`: `die` sets the pose
/// first, so every later callback reads this box.
const DYING_SIZE: f32 = 0.2;

/// `LivingEntity.hurtServer` 末尾的 `onMobHurt`（真受了伤才跑）：寄生从这名玩家的实体随机源
/// （受伤链路里的副本，没有副本时用玩家自己的）取数，生出来的蠹虫记进 `parts.infested`，
/// 由调用方在死亡掉落之后落地。`dying` 时 `die` 已经把姿势设成 `DYING`。
///
/// `onMobHurt` at the end of `LivingEntity.hurtServer` (only after a landed hit): infested
/// draws from the player's entity random (the hurt path's copy, or the player's own without
/// one) and queues silverfish in `parts.infested` for the caller to land after the death
/// drops. When `dying`, `die` has already set the `DYING` pose.
pub(crate) fn on_hurt(
    parts: &mut HurtParts<'_>,
    id: PlayerId,
    dying: bool,
    random: &mut Option<JavaRandom>,
) {
    let Some(player) = parts.players.get_mut(&id) else {
        return;
    };
    if !player.effects.has(mob_effect::INFESTED) {
        return;
    }
    let height = if dying {
        DYING_SIZE
    } else {
        let bounds = player.bounding_box();
        (bounds.max_y - bounds.min_y) as f32
    };
    let look = Vec3::view_vector(player.yaw, player.pitch);
    let position = player.position();
    let random = match random.as_mut() {
        Some(random) => random,
        None => &mut player.random,
    };
    let spawns = trial_effects::infested_spawns(random, position, height, look);
    parts.infested.extend(spawns);
}

/// 把受伤链路排好的蠹虫生进这个岛。
///
/// Lands the silverfish the hurt path queued on this island.
pub(crate) fn spawn_silverfish(region: &mut Region, spawns: &[trial_effects::SilverfishSpawn]) {
    if spawns.is_empty() {
        return;
    }
    let (mut level, _) = region.block_level();
    for spawn in spawns {
        trial_effects::spawn_silverfish(&mut level, spawn);
    }
}

/// 死了的玩家每刻数一下：到 [`DEATH_REMOVAL_TICKS`] 就跑死亡回调（官方 `tickDeath` 的
/// `remove(KILLED)`）。在玩家阶段调用。
///
/// Counts down each dead player: at [`DEATH_REMOVAL_TICKS`] the death callbacks run
/// (vanilla `tickDeath`'s `remove(KILLED)`). Called in the player phase.
pub(crate) fn tick_dead(region: &mut Region) {
    let mut due = Vec::new();
    for (id, player) in &mut region.players {
        if !player.dead {
            continue;
        }
        if let Some(left) = player.death_effects_in.as_mut() {
            *left -= 1;
            if *left <= 0 {
                due.push(*id);
            }
        }
    }
    for id in due {
        on_removed(region, id);
    }
}

/// 死掉的玩家实体被移除（`remove(KILLED)`）：死后第 20 刻，或者更早重生时
/// （`PlayerList.respawn` 的 `remove(KILLED)`），只跑一次。顺序照官方：
/// `LivingEntity.remove` 的 `triggerOnDeathMobEffects(KILLED)`，`Entity.setRemoved` 的
/// `stopRiding`，`Player.remove` 的关菜单。
///
/// `triggerOnDeathMobEffects(KILLED)` 落到玩家身上：按效果 ID 顺序（官方是 `HashMap`
/// 顺序）跑编织（玩家不看 `mob_griefing`）、盘旋、渗浆，取数用玩家的实体随机源，位置是死的地方，
/// 包围盒按 `DYING` 姿势；最后清空效果表（`activeEffects.clear()`，不发包）。
///
/// The dead player entity is removed (`remove(KILLED)`): 20 ticks after death, or at an
/// earlier respawn (`PlayerList.respawn`'s `remove(KILLED)`), once. In vanilla's order:
/// `triggerOnDeathMobEffects(KILLED)` from `LivingEntity.remove`, `stopRiding` from
/// `Entity.setRemoved`, and closing the menus from `Player.remove`.
///
/// `triggerOnDeathMobEffects(KILLED)` on a player: in effect-id order (vanilla uses `HashMap`
/// order) it runs weaving (players ignore `mob_griefing`), wind charged and oozing, drawing
/// from the player's entity random at the death spot with the `DYING` box; then the effect
/// map is cleared (`activeEffects.clear()`, no packets).
pub(crate) fn on_removed(region: &mut Region, id: PlayerId) {
    death_effects(region, id);
    // `Entity.setRemoved` 的 `stopRiding`：死在载具上的玩家这时才下来。已经移除的实体
    // `dismountVehicle` 留在原地，所以只摘两边的关系（`ENTITY_DISMOUNT` 照发），位置同步发原地。
    // `stopRiding` in `Entity.setRemoved`: a player who died on a vehicle leaves it only now.
    // `dismountVehicle` keeps a removed entity where it is, so only the link is cleared
    // (`ENTITY_DISMOUNT` is still emitted) and the position sync names the current spot.
    crate::riding::stop_riding_in_place(region, id);
    // `Player.remove`：`inventoryMenu.removed`，开着别的菜单再 `doCloseContainer`
    // （箱子这时才 `stopOpen`，发 `CONTAINER_CLOSE`）。
    // `Player.remove`: `inventoryMenu.removed`, then `doCloseContainer` for another open menu
    // (a chest runs `stopOpen` and emits `CONTAINER_CLOSE` only now).
    crate::menu::on_removed(region, id);
}

/// [`on_removed`] 里 `LivingEntity.remove` 开头的 `triggerOnDeathMobEffects(KILLED)`。
///
/// The `triggerOnDeathMobEffects(KILLED)` that opens `LivingEntity.remove`, part of
/// [`on_removed`].
fn death_effects(region: &mut Region, id: PlayerId) {
    let Some(player) = region.players.get_mut(&id) else {
        return;
    };
    player.death_effects_in = None;
    let effects: Vec<i32> = player
        .effects
        .iter()
        .map(|effect| effect.effect)
        .filter(|effect| {
            matches!(
                *effect,
                mob_effect::WEAVING | mob_effect::WIND_CHARGED | mob_effect::OOZING
            )
        })
        .collect();
    if effects.is_empty() {
        return;
    }
    let position = player.position();
    let mut random = player.random;
    let half = f64::from(DYING_SIZE / 2.0);
    let bounds = Aabb::new(
        position.x - half,
        position.y,
        position.z - half,
        position.x + half,
        position.y + f64::from(DYING_SIZE),
        position.z + half,
    );
    let landed = {
        let (mut level, ticks) = region.block_level();
        let mut world = World::new(&mut level, ticks);
        for effect in effects {
            match effect {
                mob_effect::WEAVING => {
                    let origin = BlockPos::containing(position);
                    let cells = trial_effects::weaving_positions(&world, origin, &mut random);
                    trial_effects::place_cobwebs(&mut world, &cells);
                }
                mob_effect::WIND_CHARGED => {
                    let (center, radius) =
                        trial_effects::wind_charged_burst(position, DYING_SIZE, &mut random);
                    let in_water =
                        world.is_water_at(mc_bamboo_core::BlockPos::containing(position));
                    trial_effects::wind_burst(
                        &mut world,
                        id.0,
                        mc_bamboo_data::registries::entity_type::PLAYER,
                        center,
                        radius,
                        // 玩家没有可设的 `Silent`。Players carry no settable `Silent`.
                        true,
                        in_water,
                    );
                }
                _ => {
                    let cramming = world.block_game_rules().max_entity_cramming;
                    let count = trial_effects::oozing_count(cramming, |limit| {
                        let mut found = 0;
                        world.level().for_each_entity_of_types_in(
                            bounds.inflated(2.0),
                            &[entity_type::SLIME],
                            &mut |other| {
                                if !other.removed && found < limit {
                                    found += 1;
                                }
                            },
                        );
                        found
                    });
                    let at = Vec3::new(position.x, position.y + 0.5, position.z);
                    for _ in 0..count {
                        trial_effects::spawn_slime(&mut world, at);
                    }
                }
            }
        }
        world.drain_effects()
    };
    if let Some(player) = region.players.get_mut(&id) {
        player.random = random;
        player.effects = EffectMap::new();
    }
    crate::interaction::send_effects(region, None, &landed);
}

#[cfg(test)]
mod tests {
    use mc_bamboo_blocks::entity::{
        KindPublic,
        mob::{DamageKind, DamageSource, MobType, effects::EffectInstance},
    };
    use mc_bamboo_data::{blocks, gamerules};
    use mc_bamboo_protocol::packet::play::{ClientInformation, GameMode};
    use uuid::Uuid;

    use super::*;
    use crate::player::Player;

    fn region_with_player() -> (Region, PlayerId) {
        let mut region = Region::new(2, 20, false);
        region.global.difficulty = crate::world_state::Difficulty::Normal;
        region.use_infinite_flat_chunks();
        for x in -6..=6 {
            for z in -6..=6 {
                region
                    .chunks
                    .set_block(BlockPos::new(x, 63, z), blocks::STONE);
            }
        }
        let id = PlayerId(1);
        let mut player = Player::new(
            id,
            Uuid::nil(),
            "Test".to_owned(),
            GameMode::Survival,
            ClientInformation::default(),
            Vec3::new(0.5, 64.0, 0.5),
        );
        // 夹具当客户端已经加载完（`player_loaded`），否则 `isInvulnerableTo` 挡掉所有伤害。
        // The fixture's client has loaded (`player_loaded`); otherwise every hit is blocked.
        player.motion.mark_loaded();
        region.insert_player(player);
        (region, id)
    }

    fn give(region: &mut Region, id: PlayerId, effect: i32) {
        crate::player_effects::give(region, id, EffectInstance::with_amplifier(effect, 600, 0));
    }

    fn mobs_of(region: &Region, mob_type: MobType) -> usize {
        region
            .entities
            .iter_public()
            .filter(
                |public| matches!(&public.kind, KindPublic::Mob(mob) if mob.mob_type == mob_type),
            )
            .count()
    }

    fn hurt(region: &mut Region, id: PlayerId, kind: DamageKind, amount: f32) -> bool {
        crate::player_hurt::hurt_player(
            region,
            id,
            DamageSource::environment(kind),
            amount,
            &mut None,
        )
    }

    /// `Player.isInvulnerableTo`：`drowning_damage` / `fire_damage` / `freeze_damage` 关掉时
    /// 对应标签的伤害打不进来，开着照常扣血；别的伤害不受影响。
    /// `Player.isInvulnerableTo`: with `drowning_damage` / `fire_damage` / `freeze_damage` off
    /// the tagged damage is refused, on it lands; other damage is unaffected.
    #[test]
    fn damage_rules_gate_their_tags() {
        for (rule, kind) in [
            (gamerules::DROWNING_DAMAGE, DamageKind::Drown),
            (gamerules::FIRE_DAMAGE, DamageKind::OnFire),
            (gamerules::FREEZE_DAMAGE, DamageKind::Freeze),
        ] {
            let (mut region, id) = region_with_player();
            let _ = std::sync::Arc::make_mut(&mut region.global.rules).assign(rule, "false");
            assert!(!hurt(&mut region, id, kind, 2.0), "{kind:?}");
            assert_eq!(region.players[&id].health.health, 20.0);
            assert!(hurt(&mut region, id, DamageKind::Generic, 2.0));
            let (mut region, id) = region_with_player();
            assert!(hurt(&mut region, id, kind, 2.0), "{kind:?}");
            assert!(region.players[&id].health.health < 20.0);
        }
    }

    /// 冰霜行者靴子（`damage_immunity` + `#burn_from_stepping`）：踩岩浆块的 `hot_floor` 打不进来，
    /// 岩浆照常扣血；脱下靴子就又会被烫。
    /// Frost walker boots (`damage_immunity` + `#burn_from_stepping`): `hot_floor` from a magma
    /// block is refused while lava still hurts; without the boots it burns again.
    #[test]
    fn frost_walker_boots_ignore_magma_blocks() {
        use mc_bamboo_protocol::components::{ComponentPatch, ComponentValue, PatchEntry};
        let frost_walker = mc_bamboo_data::registries::SYNCED_REGISTRIES
            .iter()
            .find(|registry| registry.name == "minecraft:enchantment")
            .and_then(|registry| {
                registry
                    .entries
                    .iter()
                    .position(|entry| *entry == "minecraft:frost_walker")
            })
            .unwrap() as i32;
        let mut boots =
            mc_bamboo_protocol::item::ItemStack::new(mc_bamboo_data::items::DIAMOND_BOOTS, 1);
        let mut patch = ComponentPatch::default();
        patch.put(
            mc_bamboo_data::registries::data_component_type::ENCHANTMENTS,
            PatchEntry::Set(ComponentValue::Enchantments(vec![(frost_walker, 1)])),
        );
        (boots.added, boots.removed) = patch.to_opaque();
        let (mut region, id) = region_with_player();
        region.players.get_mut(&id).unwrap().inventory.slots[8] = boots;
        assert!(!hurt(&mut region, id, DamageKind::HotFloor, 1.0));
        assert_eq!(region.players[&id].health.health, 20.0);
        assert!(hurt(&mut region, id, DamageKind::Lava, 1.0));
        let (mut bare, bare_id) = region_with_player();
        assert!(hurt(&mut bare, bare_id, DamageKind::HotFloor, 1.0));
    }

    /// 寄生：受伤后按 10% 生蠹虫；找一个第一次 `nextFloat` 不大于 0.1 的种子，生出的数和
    /// 纯函数一致。没有寄生效果时什么都不生。
    /// Infested: one in ten hurts spawns silverfish; with a seed whose first `nextFloat` is at
    /// most 0.1 the count matches the pure function. Without the effect nothing spawns.
    #[test]
    fn infested_players_spawn_silverfish_when_hurt() {
        // 相邻的小种子第一个 `nextFloat` 几乎一样，按大步长找。
        // Small neighbouring seeds share nearly the same first `nextFloat`; stride widely.
        let seed = (0..10_000_i64)
            .map(|step| step.wrapping_mul(0x9E37_79B9_7F4A_7C15_u64 as i64))
            .find(|&seed| JavaRandom::new(seed).next_float() <= 0.1)
            .expect("a seed below the chance");
        let (mut region, id) = region_with_player();
        give(&mut region, id, mob_effect::INFESTED);
        region.players.get_mut(&id).unwrap().random = JavaRandom::new(seed);
        let player = &region.players[&id];
        let expected = trial_effects::infested_spawns(
            &mut JavaRandom::new(seed),
            player.position(),
            1.8,
            Vec3::view_vector(player.yaw, player.pitch),
        );
        assert!(hurt(&mut region, id, DamageKind::Generic, 1.0));
        assert_eq!(mobs_of(&region, MobType::Silverfish), expected.len());
        assert!(!expected.is_empty());

        // 改坏确认：没有寄生效果，同一个种子不生蠹虫。
        // Break check: without the effect the same seed spawns nothing.
        let (mut plain, plain_id) = region_with_player();
        plain.players.get_mut(&plain_id).unwrap().random = JavaRandom::new(seed);
        assert!(hurt(&mut plain, plain_id, DamageKind::Generic, 1.0));
        assert_eq!(mobs_of(&plain, MobType::Silverfish), 0);
    }

    /// 编织 + 渗浆：玩家死后第 20 刻（`tickDeath` 的 `remove(KILLED)`）在死的地方放网、生两只
    /// 史莱姆，效果表清空；不到 20 刻什么都没有。
    /// Weaving + oozing: 20 ticks after death (`tickDeath`'s `remove(KILLED)`) cobwebs appear
    /// at the death spot and two slimes spawn, and the effects are cleared; nothing earlier.
    #[test]
    fn death_effects_land_twenty_ticks_after_death() {
        let (mut region, id) = region_with_player();
        give(&mut region, id, mob_effect::WEAVING);
        give(&mut region, id, mob_effect::OOZING);
        assert!(hurt(&mut region, id, DamageKind::Generic, 100.0));
        assert!(region.players[&id].dead);
        for _ in 0..DEATH_REMOVAL_TICKS - 1 {
            tick_dead(&mut region);
        }
        assert_eq!(mobs_of(&region, MobType::Slime), 0);
        tick_dead(&mut region);
        assert_eq!(mobs_of(&region, MobType::Slime), 2);
        let webs = (-1..=1)
            .flat_map(|dx| (-1..=1).flat_map(move |dy| (-1..=1).map(move |dz| (dx, dy, dz))))
            .filter(|&(dx, dy, dz)| {
                region.chunks.block(BlockPos::new(dx, 64 + dy, dz)) == Some(blocks::COBWEB)
            })
            .count();
        assert!((2..=3).contains(&webs), "{webs}");
        assert!(region.players[&id].effects.is_empty());
        assert_eq!(region.players[&id].death_effects_in, None);
        // 再数也不会重复。 / Counting on does not repeat it.
        for _ in 0..DEATH_REMOVAL_TICKS {
            tick_dead(&mut region);
        }
        assert_eq!(mobs_of(&region, MobType::Slime), 2);
    }

    /// 不到 20 刻就重生：死亡回调在重生时跑（`PlayerList.respawn` 的 `remove(KILLED)`）。
    /// A respawn within 20 ticks runs the death callbacks then (`PlayerList.respawn`'s
    /// `remove(KILLED)`).
    #[test]
    fn an_early_respawn_runs_the_death_effects() {
        let (mut region, id) = region_with_player();
        give(&mut region, id, mob_effect::OOZING);
        assert!(hurt(&mut region, id, DamageKind::Generic, 100.0));
        tick_dead(&mut region);
        assert_eq!(mobs_of(&region, MobType::Slime), 0);
        crate::player_respawn::respawn(&mut region, id);
        assert_eq!(mobs_of(&region, MobType::Slime), 2);
    }
}
