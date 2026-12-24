//! `/kill`：官方 `KillCommand`。无参时杀 `@s`，带选择器时杀选中的全部实体。
//!
//! `/kill`, vanilla `KillCommand`. Without arguments it kills `@s`; with a
//! selector it kills every selected entity.

use mc_bamboo_blocks::{
    EntityPublic, World,
    entity::{
        KindPublic,
        mob::{DamageKind, DamageSource, MobType},
    },
};
use mc_bamboo_command::{ParsedCommand, Value};
use mc_bamboo_protocol::text::{Component, TranslateArg};

use mc_bamboo_core::DimId;

use crate::{
    command::{
        CommandWorld,
        command_world::Dims,
        feedback::{self, CommandFail},
        select::{self, Target},
        source,
    },
    global_port::GlobalPort,
    inbound::PlayerId,
    interaction,
    region::Region,
};

/// 官方 `CommandResponseTracker`：所有实体都杀完才发一条成功反馈。
///
/// Official `CommandResponseTracker`: one success message after every entity is killed.
pub(crate) fn kill(
    port: &mut GlobalPort<'_>,
    region: &mut CommandWorld<'_>,
    id: PlayerId,
    parsed: &ParsedCommand,
) -> Result<(), CommandFail> {
    let level = source::level(region, id);
    let command_source = source::of(region, id);
    let targets = match parsed.get("targets").and_then(Value::as_entity) {
        Some(selector) => select::targets(region, id, level, selector)?,
        None => vec![source::entity_or_exception(command_source)?],
    };
    // 官方 `KillCommand`：玩家也走 `LivingEntity.kill`，也就是
    // `genericKill` 的 `Float.MAX_VALUE` 伤害 → 完整死亡流程。
    // 玩家不在实体表里，单独按同一条 `hurt_player` 链路打。
    //
    // Vanilla `KillCommand` kills players through `LivingEntity.kill`:
    // a `genericKill` hit with `Float.MAX_VALUE` and the full death flow.
    for target in &targets {
        let Target::Player(player) = target else {
            continue;
        };
        // 玩家死在他自己所在的维度、脚下的地上（掉落物、经验球、死亡消息都在那里）。
        // A player dies in their own dimension on the ground under them (drops, experience
        // and the death message happen there).
        let region = region.region_around(*target);
        let random = region
            .players
            .get(player)
            .map(|value| value.random)
            .unwrap_or_default();
        let source = DamageSource::environment(DamageKind::GenericKill);
        // 官方不看这一击有没有打中：已经死了或免伤的玩家不影响其余目标和反馈。
        // Vanilla ignores whether the hit landed: a dead or immune player affects neither
        // the other targets nor the feedback.
        let _ =
            crate::player_hurt::hurt_player(region, *player, source, f32::MAX, &mut Some(random));
        if let Some(player) = region.players.get_mut(player) {
            player.random = random;
        }
    }
    // 名称和种类要在借用方块世界之前读出来。
    // Names and kinds are read before borrowing the block world.
    let single = targets.len() == 1;
    let only = targets
        .first()
        .and_then(|target| source::display_name(region, *target))
        .map(TranslateArg::from);
    let actions: Vec<(Option<DimId>, Option<bool>)> = targets
        .iter()
        .map(|target| match *target {
            Target::Player(_) => (None, None),
            Target::World(uid) => (
                region.dim_of(*target),
                region
                    .holder(*target)
                    .entities
                    .public_at(uid)
                    .map(|public| matches!(public.kind, KindPublic::Mob(_))),
            ),
        })
        .collect();
    // 实体在各自的维度里死（官方 `Entity.kill` 用实体自己的 `level()`）。
    // Entities die in their own dimension (official `Entity.kill` uses the entity's own
    // `level()`).
    for dim in mc_bamboo_core::DimId::ALL {
        let doomed: Vec<(Target, Option<bool>)> = targets
            .iter()
            .zip(&actions)
            .filter(|(_, (at, _))| *at == Some(dim))
            .map(|(target, (_, action))| (*target, *action))
            .collect();
        if !doomed.is_empty() {
            kill_entities(port, region, id, dim, &doomed);
        }
    }
    // 生物在死亡动画结束前不能从实体表里消失：`tick_death` 每刻推进 `death_time`，
    // 20 刻后才 `discard()`，届时实体同步层发移除包和冒烟事件。
    // A dying mob stays in the entity table until `tick_death` reaches 20 ticks;
    // the entity sync layer then sends the removal and poof events.
    let message = match (single, only) {
        (true, Some(name)) => Component::translate("commands.kill.success.single", [name]),
        _ => Component::translate(
            "commands.kill.success.multiple",
            [TranslateArg::from(targets.len() as i32)],
        ),
    };
    feedback::success(region, id, message, true);
    // 官方 `KillCommand.kill` 对每个目标 `track` 一次，返回目标数。
    // Official `KillCommand.kill` tracks each target once and returns the count.
    feedback::set_count(targets.len());
    Ok(())
}

/// 实体在命令反馈里的显示名（官方 `Entity.getDisplayName()`）：玩家是名字，起了名的生物是
/// 自定义名，其余是 `entity.minecraft.<类型>` 翻译键；查不到实体时用 `name`。
///
/// An entity's display name in command feedback (official `Entity.getDisplayName()`):
/// the player name, a mob's custom name, otherwise the `entity.minecraft.<type>`
/// translation key; `name` when the entity cannot be found.
pub(crate) fn display(
    region: &Region,
    target: Target,
    name: Option<String>,
) -> Option<TranslateArg> {
    let fallback = || name.map(|text| Component::text(text).into());
    match target {
        Target::Player(id) => region
            .players
            .get(&id)
            .map(|player| Component::text(player.name.clone()).into())
            .or_else(fallback),
        Target::World(uid) => {
            let Some(public) = region.entities.public_at(uid) else {
                return fallback();
            };
            if let KindPublic::Mob(mob) = &public.kind
                && let Some(tag) = &mob.custom_name
            {
                return Some(Component::trusted(tag.clone()).into());
            }
            let key = mc_bamboo_data::registries::entity_type::NAMES
                .get(public.kind.entity_type() as usize)
                .map(|name| name.replace("minecraft:", "entity.minecraft."))
                .unwrap_or_else(|| "entity.minecraft.cow".to_owned());
            Some(Component::translate(key, []).into())
        }
    }
}

/// 按先后杀掉一个维度里的这些实体，连着在同一块地上的借一次方块世界；全部杀完才依次发结果、
/// 清分数，和它们都在一块地上时一样。
///
/// Kill these entities of one dimension in order, borrowing the block world once for each run
/// on the same ground. The results go out and the scores are cleared only once all are dead,
/// as when they share one ground.
fn kill_entities(
    port: &mut GlobalPort<'_>,
    world: &mut CommandWorld<'_>,
    id: PlayerId,
    dim: DimId,
    doomed: &[(Target, Option<bool>)],
) {
    if doomed
        .iter()
        .any(|(target, _)| fight_is_elsewhere(world, *target))
    {
        world.join_everything();
    }
    let mut results = Vec::new();
    let mut destroyed = Vec::new();
    let mut rest = doomed;
    while let Some(&(first, _)) = rest.first() {
        let ground = world.ground_of(first);
        let run = rest
            .iter()
            .take_while(|(target, _)| world.ground_of(*target) == ground)
            .count();
        let (now, later) = rest.split_at(run);
        rest = later;
        let Some(region) = world.stand_ground(dim, ground) else {
            continue;
        };
        let effects = {
            let (mut level, ticks) = region.block_level();
            let mut world = World::new(&mut level, ticks);
            for (target, action) in now {
                kill_one(&mut world, *target, *action);
            }
            world.into_effects()
        };
        destroyed.append(&mut region.entities.take_destroyed_holders());
        results.push((ground, effects));
    }
    for (ground, effects) in results {
        if let Some(region) = world.stand_ground(dim, ground) {
            interaction::send_effects(region, Some(id), &effects);
            destroyed.append(&mut region.entities.take_destroyed_holders());
        }
    }
    world.with_dim(dim, |world| {
        crate::scoreboard::flush_scores_of(port, world, destroyed);
    });
}

/// 龙和末影水晶受伤或者死掉要告诉龙战：它们那块地上没有，而这个维度别的岛上有。末地现在只有一个
/// 岛，别的维度没有龙战，所以平常都不是。
///
/// A dragon or end crystal being hurt or dying is reported to the dragon fight: whether their
/// ground lacks it while another island of the dimension has it. The end is a single island today
/// and other dimensions have no fight, so normally not.
pub(super) fn fight_is_elsewhere(world: &CommandWorld<'_>, target: Target) -> bool {
    let Target::World(uid) = target else {
        return false;
    };
    let ground = world.holder(target);
    let reports = |public: &EntityPublic| match &public.kind {
        KindPublic::EndCrystal(_) => true,
        KindPublic::Mob(mob) => mob.mob_type == MobType::EnderDragon,
        _ => false,
    };
    ground.dragon_fight.is_none()
        && ground.entities.public_at(uid).is_some_and(reports)
        && world
            .grounds(ground.dim)
            .any(|(_, other)| other.dragon_fight.is_some())
}

fn kill_one(world: &mut World<'_>, target: Target, action: Option<bool>) {
    let Target::World(uid) = target else {
        return;
    };
    match action {
        // `EnderDragon.kill` 覆写：直接移除、通知龙战，不走伤害和死亡动画。
        // `EnderDragon.kill` overrides it: removal and the fight, no damage.
        Some(true)
            if world.entity(uid).is_some_and(|entity| {
                mc_bamboo_blocks::entity::mob::ender_dragon::is_dragon(&entity)
            }) =>
        {
            mc_bamboo_blocks::entity::mob::ender_dragon::kill(world, uid);
        }
        // `LivingEntity.kill`: genericKill 伤害 `Float.MAX_VALUE`，正常死亡流程。
        // `LivingEntity.kill`: `Float.MAX_VALUE` genericKill damage, the normal death path.
        Some(true) => {
            world.hurt_mob(
                uid,
                DamageSource::environment(DamageKind::GenericKill),
                f32::MAX,
            );
        }
        // `Entity.kill` 对非生物是 `remove(KILLED)` 再 `gameEvent(ENTITY_DIE)`（来源为自己）；
        // `EndCrystal.kill` 先通知龙战再调 `super.kill`。
        // `Entity.kill` on a non-living entity is `remove(KILLED)` then
        // `gameEvent(ENTITY_DIE)` sourced by itself; `EndCrystal.kill` notifies
        // the dragon fight before calling `super.kill`.
        Some(false) => {
            let info = world
                .level()
                .entity_public(uid)
                .filter(|public| !public.removed)
                .map(|public| {
                    (
                        public.position,
                        matches!(public.kind, KindPublic::EndCrystal(_)),
                    )
                });
            let Some((position, is_crystal)) = info else {
                return;
            };
            if is_crystal {
                mc_bamboo_blocks::entity::end_crystal::kill(world, uid);
            } else {
                world.remove_entity_with_reason(
                    uid,
                    mc_bamboo_blocks::entity::hooks::RemoveReason::Command,
                );
            }
            world.game_event(
                mc_bamboo_blocks::game_event::GameEvent::EntityDie,
                position,
                mc_bamboo_blocks::game_event::dispatch::EventContext {
                    source_entity: Some(uid),
                    ..Default::default()
                },
            );
        }
        // 选择器刚解析完实体就被移除：官方 `Entity.kill` 对已移除的实体没有副作用。
        // The entity disappeared after selection: official `Entity.kill` does nothing.
        None => {}
    }
}

#[cfg(test)]
mod tests {
    use mc_bamboo_blocks::entity::Entity;
    use mc_bamboo_core::Vec3;
    use mc_bamboo_protocol::item::ItemStack;
    use mc_bamboo_protocol::packet::play::{ClientInformation, GameMode};
    use uuid::Uuid;

    use super::*;
    use crate::{
        command::{on_command, tests::world_with},
        global::Global,
        player::Player,
        region::Region,
    };

    fn world_with_entities() -> (Global, Region, PlayerId, Vec<i32>) {
        let (global, mut region, id) = world_with("Kitten", 2);
        let cow = region
            .entities
            .spawn(Entity::cow(Vec3::new(9.5, -59.0, 9.5)));
        let item = region.entities.spawn(Entity::ground_item(
            Vec3::new(10.5, -59.0, 9.5),
            ItemStack::new(mc_bamboo_data::items::STONE, 1),
        ));
        (global, region, id, vec![cow, item])
    }

    #[test]
    fn all_entities_are_candidates_and_type_filters_them() {
        let (_, region, id, ids) = world_with_entities();
        let selected = select::targets(&region, id, 2, &parse("@e[type=minecraft:cow]"))
            .unwrap_or_else(|_| panic!("一头牛"));
        assert_eq!(selected, vec![Target::World(ids[0])]);
        let all =
            select::targets(&region, id, 2, &parse("@e")).unwrap_or_else(|_| panic!("全部实体"));
        assert_eq!(all.len(), 3);
        assert_eq!(all[0], Target::Player(id));
        assert!(all.contains(&Target::World(ids[1])));
    }

    #[test]
    fn killing_a_cow_starts_the_normal_death_animation() {
        let (mut global, mut region, id, ids) = world_with_entities();
        on_command(&mut global, &mut region, id, "kill @e[type=cow]", None);
        let cow = region.entities.get(ids[0]).expect("牛还活着但正在死");
        let mob = cow.kind.mob().expect("牛");
        assert!(mob.dead, "走了 `LivingEntity.die`");
        assert_eq!(mob.health, 0.0);
        assert_eq!(mob.death_time, 0);
        assert!(
            mob.events
                .iter()
                .any(|event| matches!(event, mc_bamboo_blocks::entity::mob::MobEvent::Death))
        );
    }

    /// 区域里末影龙的（编号，UUID），按编号升序。
    fn dragons(region: &Region) -> Vec<(i32, [u8; 16])> {
        let mut found: Vec<(i32, [u8; 16])> = region
            .entities
            .iter_public()
            .filter_map(|public| match &public.kind {
                KindPublic::Mob(mob)
                    if !public.removed
                        && mob.mob_type == mc_bamboo_blocks::entity::mob::MobType::EnderDragon =>
                {
                    Some((public.uid, public.uuid))
                }
                _ => None,
            })
            .collect();
        found.sort_unstable();
        found
    }

    /// `/summon minecraft:ender_dragon` 召出占位（官方不报错）；`/kill` 这一场的龙：直接移除，
    /// 龙战记成已杀、放出口门、取走一个折跃门；别的龙只移除，龙战不动。
    #[test]
    fn killing_the_fights_dragon_ends_the_fight() {
        let (mut global, mut region, id) = world_with("Kitten", 2);
        on_command(
            &mut global,
            &mut region,
            id,
            "summon minecraft:ender_dragon 0 -40 0",
            None,
        );
        on_command(
            &mut global,
            &mut region,
            id,
            "summon minecraft:ender_dragon 24 -40 0",
            None,
        );
        let summoned = dragons(&region);
        assert_eq!(summoned.len(), 2, "两条占位龙都召出来了");
        let (fights, others) = (summoned[0], summoned[1]);
        let mut fight = crate::dragon_fight::DragonFight::create(0, [1; 16]);
        fight.dragon_uuid = Some(fights.1);
        fight.needs_state_scanning = false;
        let gateways = fight.gateways.len();
        region.dragon_fight = Some(Box::new(fight));

        on_command(
            &mut global,
            &mut region,
            id,
            "kill @e[type=minecraft:ender_dragon,x=24,y=-40,z=0,distance=..1]",
            None,
        );
        assert_eq!(dragons(&region), vec![fights], "别的龙直接没了");
        let fight = region.dragon_fight.as_ref().expect("龙战还在");
        assert!(!fight.dragon_killed, "别的龙不算这一场");
        assert_eq!(fight.gateways.len(), gateways);

        on_command(
            &mut global,
            &mut region,
            id,
            "kill @e[type=minecraft:ender_dragon]",
            None,
        );
        assert!(dragons(&region).is_empty(), "这一场的龙也没了，不留尸体");
        assert!(region.entities.get(others.0).is_none());
        let fight = region.dragon_fight.as_ref().expect("龙战还在");
        assert!(
            fight.dragon_killed && fight.previously_killed,
            "龙战记成已杀"
        );
        assert_eq!(fight.gateways.len(), gateways - 1, "放了一个折跃门");
        assert!(fight.exit_portal_location.is_some(), "放了出口门");
    }

    #[test]
    fn killing_a_ground_item_removes_it_at_once() {
        let (mut global, mut region, id, ids) = world_with_entities();
        on_command(&mut global, &mut region, id, "kill @e[type=item]", None);
        assert!(region.entities.get(ids[1]).is_none());
        assert!(region.entities.get(ids[0]).is_some());
    }

    #[test]
    fn console_kill_uses_the_world_spawn_as_its_position() {
        let (mut global, mut region, _, ids) = world_with_entities();
        let spawn = region.global.spawn.pos;
        // 出生点旁边放一头牛，`@e[distance=..3]` 从控制台的出生点算起。
        let local = region.entities.spawn(Entity::cow(Vec3::new(
            f64::from(spawn.x) + 0.5,
            f64::from(spawn.y),
            f64::from(spawn.z) + 0.5,
        )));
        crate::command::console::on_console_command(
            &mut global,
            &mut region,
            "kill @e[type=cow,distance=..3]",
        );
        assert!(
            region
                .entities
                .get(local)
                .is_some_and(|cow| cow.kind.mob().is_some_and(|mob| mob.dead)),
            "控制台按出生点算距离"
        );
        assert!(
            region
                .entities
                .get(ids[0])
                .is_some_and(|cow| cow.kind.mob().is_some_and(|mob| !mob.dead)),
            "远处的牛没被选中"
        );
    }

    #[test]
    fn killing_a_player_runs_the_death_flow() {
        let (mut global, mut region, id, ids) = world_with_entities();
        let before = region.entities.ids();
        on_command(&mut global, &mut region, id, "kill @s", None);
        assert_eq!(region.entities.ids(), before, "杀玩家不碰实体表");
        assert!(region.entities.get(ids[0]).is_some());
        let player = &region.players[&id];
        assert!(player.dead, "走了 `ServerPlayer.die`");
        assert_eq!(player.health.health, 0.0);
        assert!(player.last_death_location.is_some());
    }

    #[test]
    fn bare_kill_from_the_console_requires_an_entity() {
        let (mut global, mut region, _, _) = world_with_entities();
        let before = region.entities.ids();
        crate::command::console::on_console_command(&mut global, &mut region, "kill");
        assert_eq!(region.entities.ids(), before, "没有实体可杀");
    }

    fn parse(text: &str) -> mc_bamboo_command::EntitySelector {
        let mut reader = mc_bamboo_command::StringReader::new(text);
        let mc_bamboo_command::Value::Entity(selector) =
            mc_bamboo_command::argument::entity::parse_entity(&mut reader, false, false)
                .expect("合法选择器")
        else {
            panic!("不是选择器");
        };
        assert!(!reader.can_read());
        *selector
    }

    #[test]
    fn a_second_player_is_a_candidate_too() {
        let (_, mut region, id, _) = world_with_entities();
        let other = Player::new(
            crate::inbound::PlayerId(2),
            Uuid::from_u128(2),
            "Mochi".to_owned(),
            GameMode::Creative,
            ClientInformation::default(),
            Vec3::new(10.0, -59.0, 10.0),
        );
        region.insert_player(other);
        let found = select::targets(&region, id, 2, &parse("@e[type=player]"))
            .unwrap_or_else(|_| panic!("玩家"));
        assert_eq!(found.len(), 2);
    }
}
