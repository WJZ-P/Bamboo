//! 武器附魔的命中加成和命中后效果。 / Weapon enchantment damage and post-hit effects.
use super::{EntityKind, JavaRandom, KindPublic, mob::effects::EffectInstance};
use crate::World;
use crate::enchantment::attack::{Hit, PostAttackSite, Struck};
use crate::enchantment::eval::WorldFacts;
use mc_bamboo_core::{BlockPos, Vec3, mth};
use mc_bamboo_data::enchantment::{HolderSet, Target};
use mc_bamboo_data::registries::entity_type;
use mc_bamboo_data::sounds;
use mc_bamboo_data::variant::SoundRef;
use mc_bamboo_protocol::item::ItemStack;

/// `EnchantmentHelper.modifyDamage`：附魔给近战加的伤害，按武器上附魔定义里的 `damage` 效果
/// （原版是锋利、亡灵杀手、节肢杀手、穿刺）在伤害上下文里求值。返回加在 `baseDamage` 上的总和，
/// 即 `getEnchantedDamage − baseDamage`。目标不是 `LivingEntity` 时（例如船）依然按目标实体类型
/// 过一遍条件，官方 `Player.attack` 不会因为目标不是生物而跳过 `magicBoost`。
///
/// `EnchantmentHelper.modifyDamage`: the damage enchantments add to a melee hit, from the `damage`
/// effects in the weapon's enchantment definitions (vanilla sharpness, smite, bane of arthropods
/// and impaling) evaluated in damage context. Returns the sum added to `baseDamage`. A non-living
/// target such as a boat still goes through the same target-type conditions: vanilla
/// `Player.attack` does not skip `magicBoost` for entities that are not `LivingEntity`.
pub fn damage_bonus(
    held: &ItemStack,
    entity_type: i32,
    level_random: &mut dyn FnMut() -> f32,
) -> f32 {
    crate::enchantment::attack::damage_bonus(
        held,
        &Struck::of_type(entity_type),
        crate::entity::mob::DamageKind::PlayerAttack,
        level_random,
    )
}

/// `EnchantmentHelper.doPostAttackEffectsWithItemSource` 的攻击者一半：武器上附魔定义里
/// `enchanted: attacker` 的 `post_attack`（原版是火焰附加点燃目标、节肢杀手给节肢目标挂缓慢 IV）。
///
/// The attacker half of `EnchantmentHelper.doPostAttackEffectsWithItemSource`: the
/// `enchanted: attacker` `post_attack` effects in the weapon's definitions (vanilla fire aspect
/// ignites the target and bane of arthropods slows arthropods).
pub fn post_attack_effects(
    world: &mut World<'_>,
    entity_id: i32,
    held: &ItemStack,
    entity_type: i32,
    is_player: bool,
    attacker: Option<super::EntityUid>,
) {
    let mut site = WorldSite {
        world,
        victim: entity_id,
        victim_is_player: is_player,
        victim_position: None,
        cause: None,
        attacker,
    };
    crate::enchantment::attack::attacker_post_attack(
        held,
        &Hit::melee(
            Some(Struck::of_type(entity_type)),
            crate::entity::mob::DamageKind::PlayerAttack,
        ),
        &mut site,
    );
}

/// 投射物命中后，攻击者武器（三叉戟、弓、弩）上的 `post_attack`：`hit` 里直接实体是投射物、
/// 源头实体是射手。`cause` 是射手为玩家时的实体 ID，召唤的闪电记它（`LightningBolt.setCause`）。
///
/// The `post_attack` effects of the attacker's weapon (a trident, bow or crossbow) after a
/// projectile hit: in `hit` the direct entity is the projectile and the source entity the shooter.
/// `cause` is the shooter's entity id when it is a player; a summoned bolt records it
/// (`LightningBolt.setCause`).
pub fn projectile_post_attack(
    world: &mut World<'_>,
    weapon: &ItemStack,
    hit: &Hit,
    victim: i32,
    victim_is_player: bool,
    victim_position: Vec3,
    cause: Option<i32>,
) {
    let mut site = WorldSite {
        world,
        victim,
        victim_is_player,
        victim_position: Some(victim_position),
        cause,
        attacker: cause,
    };
    crate::enchantment::attack::attacker_post_attack(weapon, hit, &mut site);
}

/// 投射物打中方块后，武器（三叉戟、弓、弩）上的 `hit_block` 效果（原版引雷：雷暴里打中露天的
/// 避雷针时召唤闪电）。`location` 是命中点，按 `BlockPos.clampLocationWithin` 夹进 `pos` 那一格；
/// 声音的随机数取自投射物自己的随机源。
///
/// The `hit_block` effects of the weapon (a trident, bow or crossbow) after its projectile hits a
/// block (vanilla channeling: a bolt on an open-sky lightning rod in a thunderstorm). `location` is
/// the hit point, clamped into the `pos` cell as `BlockPos.clampLocationWithin` does; sound draws
/// come from the projectile's own random.
pub fn projectile_hit_block(
    world: &mut World<'_>,
    weapon: &ItemStack,
    projectile: &mut super::Entity,
    pos: BlockPos,
    location: Vec3,
    cause: Option<i32>,
) {
    let projectile_type = projectile.kind.entity_type();
    let silent = matches!(&projectile.kind, EntityKind::Arrow(arrow) if arrow.silent);
    let clamp = |value: f64, cell: i32| {
        mth::clamp(
            value,
            f64::from(cell as f32 + 1.0e-5_f32),
            f64::from(cell) + 1.0 - 9.999_999_747_378_752e-6,
        )
    };
    let origin = Vec3::new(
        clamp(location.x, pos.x),
        clamp(location.y, pos.y),
        clamp(location.z, pos.z),
    );
    let mut site = ProjectileSite {
        world,
        random: &mut projectile.random,
        uuid: projectile.uuid,
        silent,
        origin,
        cause,
    };
    crate::enchantment::attack::hit_block_effects(
        weapon,
        &Struck::at(projectile_type, origin),
        [origin.x, origin.y, origin.z],
        &mut site,
    );
}

/// 方块命中效果的落地点：效果作用在投射物上、落在命中点。
/// The landing site of block hit effects: they act on the projectile at the hit point.
struct ProjectileSite<'w, 'a, 'r> {
    world: &'w mut World<'a>,
    random: &'r mut JavaRandom,
    uuid: [u8; 16],
    silent: bool,
    origin: Vec3,
    cause: Option<i32>,
}

impl PostAttackSite for ProjectileSite<'_, '_, '_> {
    fn level_random_float(&mut self) -> f32 {
        self.world.random().next_float()
    }
    fn affected_next_int(&mut self, _affected: Target, bound: i32) -> Option<i32> {
        (bound > 0).then(|| self.random.next_int_bounded(bound))
    }
    fn affected_next_float(&mut self, _affected: Target) -> Option<f32> {
        Some(self.random.next_float())
    }
    fn affected_next_gaussian(&mut self, _affected: Target) -> Option<f64> {
        Some(self.random.next_gaussian())
    }
    // 点燃和药水效果作用在投射物上，投射物不受这两种效果，什么也不做。
    // Ignition and mob effects on the projectile itself change nothing here.
    fn ignite(&mut self, _affected: Target, _ticks: i32) {}
    fn add_effect(&mut self, _affected: Target, _effect: i32, _duration: i32, _amplifier: i32) {}
    fn world_facts(&self) -> Option<&dyn WorldFacts> {
        Some(&*self.world)
    }
    fn affected_silent(&self, _affected: Target) -> bool {
        self.silent
    }
    fn summon(&mut self, _affected: Target, entities: &HolderSet, join_team: bool) {
        let team_of = join_team.then_some(self.uuid);
        summon_at(self.world, self.origin, entities, self.cause, team_of);
    }
    fn play_sound(&mut self, _affected: Target, sound: &SoundRef, volume: f32, pitch: f32) {
        play_effect_sound(
            self.world,
            self.origin,
            sound,
            sounds::NEUTRAL,
            volume,
            pitch,
        );
    }
}

/// `SummonEntityEffect.apply` 落在 `position`：出界不生成；`level.random` 挑类型，再按
/// `EntityType.spawn(level, pos, TRIGGERED)` 生成（`create` 摆到格子中心、用 `level.random` 定朝向，
/// 生物跑 `finalizeSpawn`），最后 `snapTo` 到 `position`。闪电记下 `cause`（物品主人是玩家时）。
/// `team_of` 是 `join_team` 时受影响实体的 UUID：它在队伍里，新实体就加进同一队。
///
/// `SummonEntityEffect.apply` landing at `position`: nothing outside the spawnable bounds; the type
/// is picked with `level.random`, then spawned as `EntityType.spawn(level, pos, TRIGGERED)` does
/// (`create` centres it in the cell with a `level.random` yaw, mobs run `finalizeSpawn`), and
/// finally snapped to `position`. A bolt records `cause` (when the item's owner is a player).
/// `team_of` is the affected entity's UUID under `join_team`: when it is on a team the new entity
/// joins that team.
pub fn summon_at(
    world: &mut World<'_>,
    position: Vec3,
    entities: &HolderSet,
    cause: Option<i32>,
    team_of: Option<[u8; 16]>,
) {
    let pos = BlockPos::containing(position);
    if !in_spawnable_bounds(pos) {
        return;
    }
    let random = world.random();
    let Some(picked) =
        crate::enchantment::attack::pick_summoned(entities, |bound| random.next_int(bound))
    else {
        return;
    };
    let uid = if picked == entity_type::LIGHTNING_BOLT {
        let yaw = mth::wrap_degrees(world.random().next_float() * 360.0);
        let mut bolt = super::lightning::entity(position, false);
        bolt.y_rot = yaw;
        if let EntityKind::LightningBolt(data) = &mut bolt.kind {
            data.cause = cause;
        }
        world.spawn_entity(bolt)
    } else if let Some(kind) = super::mob::MobType::by_entity_type(picked) {
        let uid = super::mob::spawn::spawn_type_at(
            world,
            kind,
            pos,
            super::mob::spawn::SpawnReason::Triggered,
        );
        world.with_entity_mut(uid, &mut |entity| {
            let (yaw, pitch) = (entity.y_rot, entity.kind.mob().map_or(0.0, |mob| mob.x_rot));
            super::mob::spawn::snap_to(entity, position, yaw, pitch);
        });
        uid
    } else {
        // 别的实体按存档读法造一个只有 `id` 的实体，朝向照 `EntityType.create`。
        // Other entities are built from an `id`-only save, with the `EntityType.create` yaw.
        let Some(name) = mc_bamboo_data::registries::entity_type::name_of(picked) else {
            return;
        };
        let tag = mc_bamboo_nbt::Tag::Compound(vec![(
            "id".to_owned(),
            mc_bamboo_nbt::Tag::String(name.to_owned()),
        )]);
        let centre = Vec3::new(
            f64::from(pos.x) + 0.5,
            f64::from(pos.y),
            f64::from(pos.z) + 0.5,
        );
        let Ok(Some(mut entity)) = crate::archive::entity::prepare_nonmob(world, &tag, centre)
        else {
            return;
        };
        if entity.removed {
            return;
        }
        let yaw = mth::wrap_degrees(world.random().next_float() * 360.0);
        entity.y_rot = yaw;
        entity.position = position;
        entity.old_position = position;
        world.add_prepared_entity_with_reason(entity, crate::entity::hooks::SpawnReason::Other)
    };
    if let Some(source) = team_of
        && let Some(target) = world.entity(uid).map(|entity| entity.uuid)
    {
        world
            .entities_mut()
            .entities_table_mut()
            .record_team_join(source, target);
    }
}

/// `Level.isInSpawnableBounds`：高度在 ±2000 万格内、水平在 ±3000 万格内。
/// `Level.isInSpawnableBounds`: within ±20 million blocks vertically and ±30 million horizontally.
fn in_spawnable_bounds(pos: BlockPos) -> bool {
    (-20_000_000..20_000_000).contains(&pos.y)
        && (-30_000_000..30_000_000).contains(&pos.x)
        && (-30_000_000..30_000_000).contains(&pos.z)
}

/// `PlaySoundEffect` 的发声：注册过的和内联的音效都发。 / The sound of `PlaySoundEffect`,
/// registered or inline.
pub fn play_effect_sound(
    world: &mut World<'_>,
    position: Vec3,
    sound: &SoundRef,
    source: sounds::SoundSource,
    volume: f32,
    pitch: f32,
) {
    world.play_sound_ref(position, sound, source, volume, pitch);
}

/// 近战命中后效果的落地点：被打的是实体表里的生物或玩家。攻击者自己受影响的效果（包里才有）
/// 还不落地。
///
/// The landing site of melee post-attack effects: the victim is a mob in the entity table or a
/// player. Effects that affect the attacker itself (only packs have them) do not land yet.
struct WorldSite<'w, 'a> {
    world: &'w mut World<'a>,
    victim: i32,
    victim_is_player: bool,
    /// 调用方已知的被打者位置（依附实体挨打后已经不在实体表里）。
    /// The victim position the caller knows (a hit block-attached entity has left the table).
    victim_position: Option<Vec3>,
    cause: Option<i32>,
    /// 点燃事件报给监听方的攻击者。 / The attacker reported with a combust event.
    attacker: Option<super::EntityUid>,
}

impl WorldSite<'_, '_> {
    /// 被打者现在的位置、声音类别和是否静音。
    /// The victim's current position, sound source and silence.
    fn victim_facts(&self) -> Option<(Vec3, sounds::SoundSource, bool)> {
        if self.victim_is_player {
            let mut found = self.victim_position;
            if found.is_none() {
                self.world.level().for_each_player(&mut |player| {
                    if player.uid == self.victim {
                        found = Some(player.position);
                    }
                });
            }
            return found.map(|position| (position, sounds::PLAYERS, false));
        }
        let Some(entity) = self.world.level().entity_public(self.victim) else {
            return self
                .victim_position
                .map(|position| (position, sounds::NEUTRAL, false));
        };
        let (source, silent) = match &entity.kind {
            KindPublic::Mob(mob) => (
                if mob.mob_type.sound_is_hostile() {
                    sounds::HOSTILE
                } else {
                    sounds::NEUTRAL
                },
                mob.silent,
            ),
            _ => (sounds::NEUTRAL, false),
        };
        Some((
            self.victim_position.unwrap_or(entity.position),
            source,
            silent,
        ))
    }
}

impl WorldSite<'_, '_> {
    /// 被打者的 UUID（`join_team` 用）。 / The victim's UUID (for `join_team`).
    fn victim_uuid(&self) -> Option<[u8; 16]> {
        if self.victim_is_player {
            let mut found = None;
            self.world.level().for_each_player(&mut |player| {
                if player.uid == self.victim {
                    found = player.uuid;
                }
            });
            return found;
        }
        self.world
            .level()
            .entity_public(self.victim)
            .map(|entity| entity.uuid)
    }
}

impl PostAttackSite for WorldSite<'_, '_> {
    fn level_random_float(&mut self) -> f32 {
        self.world.random().next_float()
    }

    fn affected_next_int(&mut self, affected: Target, bound: i32) -> Option<i32> {
        if affected != Target::Victim || bound <= 0 {
            return None;
        }
        if self.victim_is_player {
            // 玩家的随机源只能取 `nextFloat`；二的幂上界和它推进种子的步数相同，结果按同一个
            // 高位算。
            // A player's random only offers `nextFloat`; a power-of-two bound advances the seed
            // by the same single step and takes its result from the same high bits.
            let draw = self.world.player_random_float_now(self.victim)?;
            return Some(((draw * bound as f32) as i32).clamp(0, bound - 1));
        }
        self.world
            .with_mob_random(self.victim, |random| random.next_int_bounded(bound))
    }

    fn affected_next_float(&mut self, affected: Target) -> Option<f32> {
        if affected != Target::Victim {
            return None;
        }
        if self.victim_is_player {
            return self.world.player_random_float_now(self.victim);
        }
        self.world
            .with_mob_random(self.victim, |random| random.next_float())
    }

    fn ignite(&mut self, affected: Target, ticks: i32) {
        if affected != Target::Victim {
            return;
        }
        // 监听方可以单独否决这次点燃，伤害照常结算。
        // A listener may veto the ignition on its own; the damage still lands.
        self.world.ignite_after_hit(
            self.victim,
            self.victim_is_player,
            ticks,
            super::hooks::CombustCause::Enchantment,
            self.attacker,
        );
    }

    fn add_effect(&mut self, affected: Target, effect: i32, duration: i32, amplifier: i32) {
        if affected != Target::Victim {
            return;
        }
        let instance = EffectInstance::with_amplifier(effect, duration, amplifier);
        if self.victim_is_player {
            self.world.give_player_effect(self.victim, instance);
        } else {
            self.world.add_mob_effect(self.victim, instance);
        }
    }

    fn world_facts(&self) -> Option<&dyn WorldFacts> {
        Some(&*self.world)
    }

    fn affected_silent(&self, affected: Target) -> bool {
        affected == Target::Victim && self.victim_facts().is_some_and(|(_, _, silent)| silent)
    }

    fn summon(&mut self, affected: Target, entities: &HolderSet, join_team: bool) {
        if affected != Target::Victim {
            return;
        }
        let Some((position, _, _)) = self.victim_facts() else {
            return;
        };
        let team_of = if join_team { self.victim_uuid() } else { None };
        summon_at(self.world, position, entities, self.cause, team_of);
    }

    fn play_sound(&mut self, affected: Target, sound: &SoundRef, volume: f32, pitch: f32) {
        if affected != Target::Victim {
            return;
        }
        let Some((position, source, _)) = self.victim_facts() else {
            return;
        };
        play_effect_sound(self.world, position, sound, source, volume, pitch);
    }
}

/// `ApplyMobEffect` 给节肢杀手挂的缓慢 IV：三次取数都用受害者自己的随机源，
/// 顺序是 `getRandomElement`、时长、等级。单元素 `HolderSet` 也消费一次
/// `nextInt(1)`，已由 `HolderSet.Direct.getRandomElement` → `Util.getRandomSafe`
/// → `Util.getRandom`（`list.get(random.nextInt(list.size()))`）确认，不是推断；
/// 时长、等级各取一次 `Mth.randomBetween` 的 `nextFloat`。时长
/// `[1.5, 1.5 + 0.5×(L−1)]` 秒 ×20 取整，等级 `[3, 3]`。
///
/// The Slowness IV `ApplyMobEffect` applies for Bane of Arthropods: three draws
/// from the victim's own random, in vanilla order — `getRandomElement`, duration,
/// amplifier. A single-element `HolderSet` still consumes `nextInt(1)`, confirmed
/// by `HolderSet.Direct.getRandomElement` → `Util.getRandomSafe` →
/// `Util.getRandom` (`list.get(random.nextInt(list.size()))`), not inferred; the
/// duration and amplifier each take one `Mth.randomBetween` `nextFloat`. Duration
/// is `[1.5, 1.5 + 0.5×(L−1)]` seconds ×20, rounded; amplifier is 3.
pub fn bane_slowness(random: &mut JavaRandom, level: i32) -> (i32, i32) {
    let min_seconds = 1.5_f32;
    let max_seconds = 1.5 + 0.5 * (level - 1) as f32;
    let min_amplifier = 3.0_f32;
    let max_amplifier = 3.0_f32;
    let _ = random.next_int_bounded(1);
    let duration = random.next_float() * (max_seconds - min_seconds) + min_seconds;
    let amplifier = random.next_float() * (max_amplifier - min_amplifier) + min_amplifier;
    (
        (duration * 20.0).round() as i32,
        amplifier.round().max(0.0) as i32,
    )
}

#[cfg(test)]
mod tests {
    use mc_bamboo_core::Vec3;
    use mc_bamboo_data::{enchantment::HolderSet, registries::entity_type};

    use super::summon_at;
    use crate::{World, entity::mob::MobType};

    /// `SummonEntityEffect` 生成任意类型：生物走 `EntityType.spawn(TRIGGERED)` 后 `snapTo` 到效果的
    /// 位置；非生物按只有 `id` 的存档造出来。界外什么也不生成、也不取数。
    ///
    /// `SummonEntityEffect` spawns any type: a mob goes through `EntityType.spawn(TRIGGERED)` and is
    /// snapped to the effect position; a non-mob is built from an `id`-only save. Outside the
    /// spawnable bounds nothing spawns and nothing is drawn.
    #[test]
    fn summon_spawns_any_entity_type_at_the_effect_position() {
        let mut level = crate::testing::TestLevel::new();
        let mut ticks = crate::BlockTicks::default();
        let mut world = World::new(&mut level, &mut ticks);
        let at = Vec3::new(3.25, 64.0, -1.75);

        summon_at(
            &mut world,
            at,
            &HolderSet::Ids(vec![entity_type::COW]),
            None,
            None,
        );
        summon_at(
            &mut world,
            at,
            &HolderSet::Ids(vec![entity_type::ARMOR_STAND]),
            None,
            None,
        );
        summon_at(
            &mut world,
            at,
            &HolderSet::Ids(vec![entity_type::SNOWBALL]),
            None,
            None,
        );
        let mut summoned: Vec<_> = level
            .entities()
            .iter()
            .map(|entity| (entity.kind.entity_type(), entity.position))
            .collect();
        summoned.sort_by_key(|(kind, _)| *kind);
        let mut expected = vec![
            (entity_type::COW, at),
            (entity_type::ARMOR_STAND, at),
            (entity_type::SNOWBALL, at),
        ];
        expected.sort_by_key(|(kind, _)| *kind);
        assert_eq!(summoned, expected);
        assert!(level.entities().iter().any(|entity| {
            entity
                .kind
                .mob()
                .is_some_and(|mob| mob.mob_type == MobType::Cow)
        }));

        // 界外：不生成、不取数。 / Out of bounds: nothing spawns and nothing is drawn.
        let mut level = crate::testing::TestLevel::new();
        let mut ticks = crate::BlockTicks::default();
        let world = World::new(&mut level, &mut ticks);
        let first = world.random().next_int_unbounded();
        let mut level = crate::testing::TestLevel::new();
        let mut ticks = crate::BlockTicks::default();
        let mut world = World::new(&mut level, &mut ticks);
        summon_at(
            &mut world,
            Vec3::new(0.0, 3.0e7, 0.0),
            &HolderSet::Ids(vec![entity_type::COW]),
            None,
            None,
        );
        assert_eq!(world.random().next_int_unbounded(), first);
        assert_eq!(level.entities().iter().count(), 0);
    }
}
