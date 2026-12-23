//! 玩家死亡：掉落、经验球、死亡消息和死亡界面。
//!
//! 官方 `ServerPlayer.die` → `LivingEntity.dropAllDeathLoot` → `Player.dropEquipment`
//! → `Inventory.dropAll` → `ExperienceOrb.award`。Bamboo 不重建玩家对象，
//! 状态重置集中在 [`crate::player_respawn`]，这里只做「死的那一刻」。
//!
//! Player death: drops, experience orbs, the death message and the death screen.
//! Vanilla `ServerPlayer.die` → `LivingEntity.dropAllDeathLoot` →
//! `Player.dropEquipment` → `Inventory.dropAll` → `ExperienceOrb.award`.
//! Bamboo does not rebuild the player; the state reset lives in
//! [`crate::player_respawn`].

use mc_bamboo_blocks::entity::mob::{DamageKind, DamageSource, DeathMessageType};
use mc_bamboo_core::{BlockPos, Hand, Vec3};
use mc_bamboo_data::gamerules;
use mc_bamboo_protocol::{
    components::{ComponentPatch, ComponentValue, defaults},
    item::ItemStack,
    packet::play::{EntityEvent, GameMode, PlayerCombatEnd, PlayerCombatKill},
    text::{Component, TranslateArg},
};

use mc_bamboo_blocks::{
    PlayerDeathDrops,
    entity::{Entities, hooks},
};

use crate::{inbound::PlayerId, links, player::Player, player_hurt::HurtParts, region::Region};

/// `minecraft:vanishing_curse` 在核心附魔表里的 ID（测试和对拍造物品用）。
#[cfg(any(test, feature = "oracle-samples"))]
const VANISHING_CURSE: i32 = 41;
/// 官方 `setLastHurtByPlayer(..., 100)` 与 `lastHurtByMobTimestamp` 的 100 刻过期。
pub(crate) const KILL_CREDIT_TICKS: i32 = 100;
/// 对拍改坏用：只影响 `replay_player_life` 这一次重放。
#[cfg(feature = "oracle-samples")]
static KILL_CREDIT_OVERRIDE: std::sync::atomic::AtomicI32 =
    std::sync::atomic::AtomicI32::new(KILL_CREDIT_TICKS);

#[cfg(feature = "oracle-samples")]
pub(crate) fn set_kill_credit_ticks_for_oracle(value: i32) {
    KILL_CREDIT_OVERRIDE.store(value, std::sync::atomic::Ordering::Relaxed);
}

/// 本次重放用的归属过期时间。
pub(crate) fn kill_credit_ticks() -> i32 {
    #[cfg(feature = "oracle-samples")]
    {
        let value = KILL_CREDIT_OVERRIDE.load(std::sync::atomic::Ordering::Relaxed);
        if value != KILL_CREDIT_TICKS {
            return value;
        }
    }
    KILL_CREDIT_TICKS
}
/// 官方 `CombatTracker.recheckStatus` 的空闲阈值（战斗中是 300 刻）。
pub(crate) const COMBAT_IDLE_IN: i32 = 300;
pub(crate) const COMBAT_IDLE_OUT: i32 = 100;

/// 官方 `CombatEntry` 里死亡消息用得到的部分。
/// 官方存 `DamageSource` 和绝对 `tickCount`；这里只存种类、显示组件、
/// 摔落距离与摔落位置 ID，全部不是绝对时刻，岛拆合时整行跟着 `Players` 搬。
///
/// The part of an official `CombatEntry` needed by the death message. Vanilla
/// stores the source and an absolute tick; this holds the kind, display
/// components, fall distance and fall-location id, with no absolute instants.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct CombatEntry {
    pub kind: DamageKind,
    pub attacker_id: Option<i32>,
    pub attacker: Option<Component>,
    pub weapon: Option<Component>,
    /// `CombatEntry.damage()`，用于 `getMostSignificantFall` 的第二判据。
    pub damage: f32,
    /// `LivingEntity.fallDistance` 在 `recordDamage` 那一刻的值。
    pub fall_distance: f32,
    /// `FallLocation.id()`，没有攀爬物 / 不在水里时是 `None`。
    pub fall_location: Option<&'static str>,
}

/// 官方 `LivingEntity.getKillCredit()` 返回的那名实体的显示组件。
/// `memory` / `age` 是相对倒计时，不存绝对时刻。
///
/// The display component of the entity `LivingEntity.getKillCredit()` returns.
/// `memory` / `age` are relative countdowns, not absolute instants.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum KillCredit {
    /// `lastHurtByPlayer`，`memory` 每刻减 1，到 0 清空。`id` 是那名玩家，
    /// 死亡时给他记击杀分。
    ///
    /// `lastHurtByPlayer`; `memory` drops by 1 per tick and clears at 0. `id` is that
    /// player, who gets the kill scores on death.
    Player {
        display: Component,
        memory: i32,
        id: PlayerId,
    },
    /// `lastHurtByMob`，`age` 每刻加 1，超过 100 清空。`entity_type` 是它的实体类型，
    /// `Stats.ENTITY_KILLED_BY` 用。
    ///
    /// `lastHurtByMob`; `age` grows by 1 per tick and clears past 100. `entity_type`
    /// is its entity type, for `Stats.ENTITY_KILLED_BY`.
    Mob {
        id: i32,
        display: Component,
        age: i32,
        entity_type: i32,
    },
}

impl KillCredit {
    fn display(&self, parts: &HurtParts<'_>) -> Component {
        let (uid, recorded) = match self {
            Self::Player { display, id, .. } => (id.0, display),
            Self::Mob { display, id, .. } => (*id, display),
        };
        current_attacker_name(parts, uid, None).unwrap_or_else(|| recorded.clone())
    }

    /// 官方 `LivingEntity.baseTick`：
    /// `lastHurtByPlayerMemoryTime > 0` 时减一，否则清空引用；
    /// `lastHurtByMob` 在 `tickCount - timestamp > 100` 时清空。
    pub(crate) fn tick(&mut self) -> bool {
        match self {
            Self::Player { memory, .. } => {
                if *memory > 0 {
                    *memory -= 1;
                    true
                } else {
                    false
                }
            }
            // `age` 是 `tickCount - lastHurtByMobTimestamp` 的相对计数；
            // 边界（101/102 刻）由对拍场景逐字节核对。
            Self::Mob { age, .. } => {
                *age += 1;
                *age <= kill_credit_ticks()
            }
        }
    }
}

/// `CombatTracker.getDeathMessage` 的完整分支：
/// `FALL_VARIANTS` 走 `getMostSignificantFall` / `getFallMessage`，
/// `INTENTIONAL_GAME_DESIGN` 走带链接的那条，其余 `getLocalizedDeathMessage`。
pub(crate) fn death_message(
    entries: &[CombatEntry],
    name: &Component,
    kill_credit: Option<&Component>,
    parts: Option<&HurtParts<'_>>,
) -> Component {
    let name = || name.clone();
    // 官方 `entries.isEmpty()` → `death.attack.generic` 单参数。
    let Some(last) = entries.last() else {
        return translation("death.attack.generic", vec![name().into()]);
    };
    let msg = last.kind.world_message_id();
    let msg = &*msg;
    match last.kind.world_death_message_type() {
        DeathMessageType::FallVariants => {
            if let Some(fall) = most_significant_fall(entries) {
                return fall_message(fall, last, &name(), parts);
            }
        }
        DeathMessageType::IntentionalGameDesign => {
            return intentional_game_design(msg, name());
        }
        DeathMessageType::Default => {}
    }
    localized_death_message(last, msg, &name(), kill_credit)
}

/// 狼等可驯服动物和玩家共用死亡消息选择器。显示实体和武器用死亡时的值。
/// Tame animals share player death message selection. Resolve names and weapons at death.
pub(crate) fn owned_death_message(
    region: &Region,
    death: &mc_bamboo_blocks::entity::mob::tame::combat::Death,
) -> Component {
    use mc_bamboo_blocks::entity::KindPublic;
    use mc_bamboo_protocol::packet::play::EquipmentSlot;

    let board = &region.global.scoreboard;
    let name = crate::vehicle_display_name::mob(
        board,
        death.uuid,
        death.kind.name(),
        death.custom_name.as_ref(),
    );
    let display = |id| {
        if let Some(player) = region.players.get(&PlayerId(id)) {
            return Some(player_display_name(
                board,
                &player.name,
                *player.uuid.as_bytes(),
            ));
        }
        let entity = region.entities.public_at(id)?;
        if let KindPublic::Mob(mob) = &entity.kind {
            return Some(crate::vehicle_display_name::mob(
                board,
                entity.uuid,
                mob.mob_type.name(),
                mob.custom_name.as_ref(),
            ));
        }
        crate::vehicle_display_name::of(board, entity)
    };
    let entries: Vec<_> = death
        .entries
        .iter()
        .map(|hit| {
            let attacker = hit.attacker.or(hit.direct).and_then(display).or_else(|| {
                let kind = mc_bamboo_data::registries::entity_type::name_of(hit.attacker_type?)?;
                Some(crate::vehicle_display_name::mob(
                    board,
                    hit.attacker_uuid?,
                    kind,
                    None,
                ))
            });
            let weapon = hit
                .attacker
                .and_then(|id| {
                    if let Some(player) = region.players.get(&PlayerId(id)) {
                        return Some(player.inventory.held(Hand::Main));
                    }
                    let public = region.entities.public_at(id)?;
                    let KindPublic::Mob(mob) = &public.kind else {
                        return None;
                    };
                    mob.equipment.iter().find_map(|(slot, stack)| {
                        (*slot == EquipmentSlot::MainHand).then_some(stack)
                    })
                })
                .filter(|stack| mc_bamboo_blocks::entity::mob::equipment::has_custom_name(stack))
                .map(crate::command::stack_display_name);
            CombatEntry {
                kind: hit.kind,
                attacker_id: hit.attacker.or(hit.direct),
                attacker,
                weapon,
                damage: hit.damage,
                fall_distance: hit.fall_distance,
                fall_location: hit.fall_location,
            }
        })
        .collect();
    let credit = death
        .player_credit
        .and_then(|uuid| {
            region
                .players
                .values()
                .find(|p| p.uuid.as_bytes() == &uuid)
                .map(|p| player_display_name(board, &p.name, uuid))
        })
        .or_else(|| death.kill_credit.and_then(display));
    let message = death_message(&entries, &name, credit.as_ref(), None);
    mc_bamboo_protocol::components::text::checked_component(message.tag()).unwrap_or(message)
}

/// 官方 `DamageSource.getLocalizedDeathMessage`。
/// 有攻击者实体时用 `death.attack.<msgId>`（命名武器是 `.item`）；
/// 没有攻击者实体时看 `getKillCredit()`：有归属用
/// `death.attack.<msgId>.player`，没有就用单参数。
fn localized_death_message(
    last: &CombatEntry,
    msg: &str,
    name: &Component,
    kill_credit: Option<&Component>,
) -> Component {
    let name = || name.clone();
    let (key, args): (String, Vec<TranslateArg>) = match (&last.attacker, &last.weapon) {
        (Some(attacker), Some(weapon)) => (
            format!("death.attack.{msg}.item"),
            vec![
                name().into(),
                TranslateArg::from(attacker.clone()),
                TranslateArg::from(weapon.clone()),
            ],
        ),
        (Some(attacker), None) => (
            format!("death.attack.{msg}"),
            vec![name().into(), TranslateArg::from(attacker.clone())],
        ),
        (None, _) => match kill_credit {
            Some(credit) => (
                format!("death.attack.{msg}.player"),
                vec![name().into(), TranslateArg::from(credit.clone())],
            ),
            None => (format!("death.attack.{msg}"), vec![name().into()]),
        },
    };
    translation(&key, args)
}

/// 官方 `CombatTracker.getMostSignificantFall`：按摔落距离（>5）选最显著的一次，
/// 否则按 `fallLocation` 非空且 damage 最大的那次（damage 也要 >5）。
/// `ALWAYS_MOST_SIGNIFICANT_FALL` 是 `Float.MAX`，26.3 的建模种类里没有。
fn most_significant_fall(entries: &[CombatEntry]) -> Option<&CombatEntry> {
    let mut by_fall: Option<(&CombatEntry, f32)> = None;
    let mut by_damage: Option<(&CombatEntry, f32)> = None;
    for (index, entry) in entries.iter().enumerate() {
        if entry.kind.is_fall() {
            let distance = entry.fall_distance;
            if distance > 0.0 && by_fall.is_none_or(|(_, best)| distance > best) {
                // 官方用「上一条」；第一条用自己。
                by_fall = Some((
                    if index > 0 {
                        &entries[index - 1]
                    } else {
                        entry
                    },
                    distance,
                ));
            }
        }
        if entry.fall_location.is_some() && by_damage.is_none_or(|(_, best)| entry.damage > best) {
            by_damage = Some((entry, entry.damage));
        }
    }
    if let Some((entry, distance)) = by_fall
        && distance > 5.0
    {
        return Some(entry);
    }
    if let Some((entry, damage)) = by_damage
        && damage > 5.0
    {
        return Some(entry);
    }
    None
}

/// 官方 `CombatTracker.getFallMessage`。
/// `IS_FALL` 的条目走 `FallLocation.languageKey()`（`death.fell.accident.<id>`）；
/// 否则按 `getDeathMessage` 传入的致死来源实体和条目的攻击者实体拼
/// `death.fell.assist` / `finish` / `killer`。
fn fall_message(
    entry: &CombatEntry,
    last: &CombatEntry,
    name: &Component,
    parts: Option<&HurtParts<'_>>,
) -> Component {
    let name = || name.clone();
    if entry.kind.is_fall() {
        let id = entry.fall_location.unwrap_or("generic");
        return translation(&format!("death.fell.accident.{id}"), vec![name().into()]);
    }
    // `getDeathMessage` 传的是最后一条 `DamageSource.getEntity()`。
    let death_display = last.attacker.clone();
    // 助攻可能发生在换队前。攻击者已离开当前世界时才使用受击时保存的名字。
    // An assist may predate a team change. Fall back to the recorded name if the attacker left.
    let entry_display = parts
        .zip(entry.attacker_id)
        .and_then(|(parts, uid)| current_attacker_name(parts, uid, None))
        .or_else(|| entry.attacker.clone());
    let differs = entry_display
        .as_ref()
        .is_some_and(|entry| death_display.as_ref() != Some(entry));
    if differs {
        // `getMessageForAssistedFall(entry 的攻击者, ...)`。
        return assisted_fall(
            entry_display.as_ref().expect("上面判过非空"),
            entry.weapon.as_ref(),
            "death.fell.assist.item",
            "death.fell.assist",
            &name(),
        );
    }
    if let Some(display) = death_display {
        return assisted_fall(
            &display,
            last.weapon.as_ref(),
            "death.fell.finish.item",
            "death.fell.finish",
            &name(),
        );
    }
    translation("death.fell.killer", vec![name().into()])
}

/// `getMessageForAssistedFall`：主手物品有 `custom_name` 时用 `.item` 键并多带一个参数。
fn assisted_fall(
    display: &Component,
    weapon: Option<&Component>,
    item_key: &str,
    plain_key: &str,
    name: &Component,
) -> Component {
    let mut args = vec![name.clone().into(), TranslateArg::from(display.clone())];
    if let Some(weapon) = weapon {
        args.push(TranslateArg::from(weapon.clone()));
        translation(item_key, args)
    } else {
        translation(plain_key, args)
    }
}

/// 官方 `INTENTIONAL_GAME_DESIGN` 分支：`[<death.attack.<msg>.link>]`
/// 带 MCPE-28723 链接样式，外层是 `death.attack.<msg>.message`。
/// 26.3 建模的伤害种类里触发不到，分支按字节码留着。
fn intentional_game_design(msg: &str, name: Component) -> Component {
    use mc_bamboo_nbt::Tag;
    let link = format!("death.attack.{msg}.link");
    let bracketed = Component::translate(
        "chat.square_brackets",
        [TranslateArg::from(
            Component::translate(&link, [])
                .with_entry(
                    "click_event",
                    Tag::Compound(vec![
                        ("action".to_owned(), Tag::String("open_url".to_owned())),
                        (
                            "value".to_owned(),
                            Tag::String("https://bugs.mojang.com/browse/MCPE-28723".to_owned()),
                        ),
                    ]),
                )
                .with_entry("hover_event", hover_show_text("MCPE-28723"))
                .with_entry("italic", Tag::Byte(1)),
        )],
    );
    translation(
        &format!("death.attack.{msg}.message"),
        vec![name.into(), TranslateArg::from(bracketed)],
    )
}

fn hover_show_text(text: &str) -> mc_bamboo_nbt::Tag {
    use mc_bamboo_nbt::Tag;
    Tag::Compound(vec![
        ("action".to_owned(), Tag::String("show_text".to_owned())),
        ("value".to_owned(), Tag::String(text.to_owned())),
    ])
}

/// `Component.translatable(key, args)` 的线上键序：`with` 在 `translate` 前。
fn translation(key: &str, args: Vec<TranslateArg>) -> Component {
    use mc_bamboo_nbt::Tag;
    Component::trusted(Tag::Compound(vec![
        (
            "with".to_owned(),
            Tag::List(args.into_iter().map(TranslateArg::into_tag).collect()),
        ),
        ("translate".to_owned(), Tag::String(key.to_owned())),
    ]))
}

/// 官方 `Entity.getDisplayName()` 对玩家的结果：`Component.translatable`
/// 之外的富文本部分（点击建议 `/tell <name> `、悬停 show_entity、insertion）。
///
/// Vanilla `Entity.getDisplayName()` for a player: the rich-text fields the
/// death message and `player_combat_kill` carry.
pub(crate) fn victim_component(name: &str, uuid: [u8; 16]) -> Component {
    use mc_bamboo_nbt::Tag;
    let ints: Vec<i32> = (0..4)
        .map(|index| {
            i32::from_be_bytes(uuid[index * 4..index * 4 + 4].try_into().unwrap_or([0; 4]))
        })
        .collect();
    let hover = Tag::Compound(vec![
        ("name".to_owned(), Tag::String(name.to_owned())),
        ("action".to_owned(), Tag::String("show_entity".to_owned())),
        ("id".to_owned(), Tag::String("minecraft:player".to_owned())),
        ("uuid".to_owned(), Tag::IntArray(ints)),
    ]);
    let click = Tag::Compound(vec![
        (
            "action".to_owned(),
            Tag::String("suggest_command".to_owned()),
        ),
        ("command".to_owned(), Tag::String(format!("/tell {name} "))),
    ]);
    // 官方 `Component` 的键序：click_event、insertion、text、hover_event。
    Component::trusted(Tag::Compound(vec![
        ("click_event".to_owned(), click),
        ("insertion".to_owned(), Tag::String(name.to_owned())),
        ("text".to_owned(), Tag::String(name.to_owned())),
        ("hover_event".to_owned(), hover),
    ]))
}

/// 官方 `Player.getDisplayName()`：`PlayerTeam.formatNameForTeam` 先把名字套进
/// `""` + 前缀 + 名字 + 后缀（再上队伍颜色），`decorateDisplayNameComponent` 再在外层加
/// 点击、悬停和 insertion。没有队伍时就是 [`victim_component`]。键序照官方
/// `CompoundTag` 的 `HashMap`：click_event、color、extra、insertion、text、hover_event。
///
/// Vanilla `Player.getDisplayName()`: `PlayerTeam.formatNameForTeam` wraps the name as
/// `""` + prefix + name + suffix (coloured with the team colour), then
/// `decorateDisplayNameComponent` adds the click, hover and insertion on the outside.
/// Without a team this is [`victim_component`]. Keys follow the `HashMap` order of
/// vanilla's `CompoundTag`: click_event, color, extra, insertion, text, hover_event.
pub(crate) fn player_display_name(
    board: &crate::scoreboard::Scoreboard,
    name: &str,
    uuid: [u8; 16],
) -> Component {
    use mc_bamboo_nbt::Tag;
    let plain = victim_component(name, uuid);
    if board.team_of(name).is_none() {
        return plain;
    }
    let formatted = board.format_player_name(name);
    let (Tag::Compound(formatted), Tag::Compound(decorated)) = (formatted.tag(), plain.tag())
    else {
        return plain;
    };
    let pick = |entries: &[(String, Tag)], key: &str| {
        entries
            .iter()
            .find(|(existing, _)| existing == key)
            .map(|(_, value)| (key.to_owned(), value.clone()))
    };
    let entries = [
        pick(decorated, "click_event"),
        pick(formatted, "color"),
        pick(formatted, "extra"),
        pick(decorated, "insertion"),
        pick(formatted, "text"),
        pick(decorated, "hover_event"),
    ];
    Component::trusted(Tag::Compound(entries.into_iter().flatten().collect()))
}

/// 血量归零：走一次完整的官方死亡流程。
/// 只有 `!dead` 且血量不大于 0 时才有作用；由 `player_hurt::hurt_player_in` 在造成伤害后调用。
/// 返回要在世界里生成的掉落（物品和经验）：生成不发包，交给调用方在这之后做
/// （`World::spawn_player_death_drops`）。
///
/// Runs the official death flow once after health reached zero and returns the
/// drops for the caller to spawn.
pub(crate) fn die_in(
    parts: &mut HurtParts<'_>,
    id: PlayerId,
    source: DamageSource,
    random: &mut Option<mc_bamboo_blocks::entity::JavaRandom>,
) -> Option<PlayerDeathDrops> {
    let player = parts.players.get(&id)?;
    if player.dead || player.health.health > 0.0 {
        return None;
    }
    player.publish_anger_target(parts.entities);
    let asked = if *parts.hook_mask & (1 << mc_bamboo_plugin::abi::PLAYER_DEATH) != 0 {
        crate::plugin::entities::death(parts.plugins, *parts.now, player, &source)
    } else {
        Default::default()
    };
    // `Entity.awardKillScore`：死亡时给死者触发 ENTITY_KILLED_PLAYER，
    // 比较的是击杀者实体（这里用攻击者的实体类型）。
    let killer = source
        .attacker
        .and_then(|uid| parts.entities.public_at(uid))
        .and_then(|public| match &public.kind {
            mc_bamboo_blocks::entity::KindPublic::Mob(mob) => Some(mob.mob_type.name()),
            _ => None,
        })
        .or_else(|| {
            parts.attacker.and_then(|public| match &public.kind {
                mc_bamboo_blocks::entity::KindPublic::Mob(mob) => Some(mob.mob_type.name()),
                _ => None,
            })
        })
        .unwrap_or("minecraft:player");
    if let Some(events) = parts.pending_triggers.as_deref_mut() {
        events.push(crate::advancement_triggers::PendingEvent {
            player: id,
            trigger: "minecraft:entity_killed_player",
            payload: serde_json::json!({"entity": {"type": killer}}),
        });
    }
    let position = player.position();
    // Entity.getEyeY 把当前姿势的 float 眼高提升到 double 后再加到坐标上。
    // Entity.getEyeY widens the current pose's float eye height before adding it to Y.
    let eye_height = f64::from(player.eye_height() as f32);
    let name = player.name.clone();
    let uuid = *player.uuid.as_bytes();
    let in_combat = player.in_combat;
    let keep_inventory = parts.rules.bool(gamerules::KEEP_INVENTORY);
    let keep_experience = keep_inventory || asked.keeps_experience();
    let show_messages = parts.rules.bool(gamerules::SHOW_DEATH_MESSAGES);
    let spectator = player.game_mode == GameMode::Spectator;
    let level = player.experience.level;
    let skip_drop_experience = player.skip_drop_experience;
    // `ServerPlayer.die` 开头 `this.gameEvent(GameEvent.ENTITY_DIE)`：带上催发体所需的
    // 基础经验和最后攻击者（与生物死亡 `EventContext::dying` 对齐）。
    // `ServerPlayer.die` starts with `this.gameEvent(GameEvent.ENTITY_DIE)`, carrying the
    // base experience and last attacker for sculk catalysts (matching mob `EventContext::dying`).
    if parts.has_game_event_observers {
        let base_experience = if keep_experience || spectator {
            0
        } else {
            level.saturating_mul(7).min(100)
        };
        let dying = (!skip_drop_experience).then_some(
            mc_bamboo_blocks::game_event::dispatch::DyingEntity {
                entity_type: mc_bamboo_data::registries::entity_type::PLAYER,
                experience: base_experience,
                // `Player.getBaseExperienceReward` 不抽随机数；玩家不是幼年，
                // `LivingEntity.shouldDropExperience` 恒真。
                // `Player.getBaseExperienceReward` draws no random numbers; a player is
                // never a baby, so `LivingEntity.shouldDropExperience` is always true.
                roll: mc_bamboo_blocks::game_event::dispatch::ExperienceRoll::Fixed,
                should_drop: true,
                last_hurt_by_mob: player
                    .combat_memory
                    .view(player.entity_ticks)
                    .last_hurt_by_mob,
            },
        );
        let context = mc_bamboo_blocks::game_event::dispatch::EventContext {
            sneaking: player.sync.is_crouching(),
            spectator: player.absent(),
            source_player: Some(id.0),
            source_entity: Some(id.0),
            dying,
            ..Default::default()
        };
        parts
            .game_events
            .push(mc_bamboo_blocks::level::PendingGameEvent {
                event: mc_bamboo_blocks::game_event::GameEvent::EntityDie,
                position,
                context,
            });
    }
    // `getKillCredit()`：优先 `lastHurtByPlayer`，否则 `lastHurtByMob`。
    let killer = player
        .hurt_by_player
        .as_ref()
        .or(player.hurt_by_mob.as_ref())
        .cloned();

    // 死亡消息先用完整的 `CombatTracker.entries` 拼（官方在 `recheckStatus`
    // 清空之前调 `getDeathMessage`）。
    let death_message = if show_messages {
        let display = player_display_name(parts.scoreboard, &name, uuid);
        let kill_credit = killer.as_ref().map(|credit| credit.display(parts));
        death_message(
            &player.combat_entries,
            &display,
            kill_credit.as_ref(),
            Some(parts),
        )
    } else {
        Component::text(String::new())
    };

    // 官方在广播死亡消息之前先给死者发 player_combat_kill。
    parts.links.send(
        id,
        &PlayerCombatKill {
            player_id: id.0,
            message: &death_message,
        },
    );
    let player = &parts.players[&id];
    if show_messages && crate::plugin::screens_notices(parts.plugins.as_deref(), player) {
        let killer = killer.as_ref().map_or(0, |credit| match credit {
            KillCredit::Player { id, .. } => crate::plugin::handle(*id),
            KillCredit::Mob { id, .. } => crate::plugin::handle(PlayerId(*id)),
        });
        let notice = crate::plugin::Notice {
            kind: mc_bamboo_plugin::abi::ANNOUNCE_DEATH,
            player: id,
            uuid: uuid::Uuid::from_bytes(uuid),
            name: name.clone(),
            killer,
            text: death_message.clone(),
        };
        crate::plugin::submit(parts.plugins.as_deref(), notice.into_effect());
    } else if show_messages {
        let frames = crate::chat::system_frames(&death_message);
        // 死者所在队伍的 `deathMessageVisibility` 决定发给谁。
        //
        // The `deathMessageVisibility` of the victim's team decides who receives it.
        crate::scoreboard::broadcast_death_message(
            parts.players,
            parts.links,
            parts.scoreboard,
            &frames,
            id,
            &name,
        );
    }

    // `Player.dropEquipment`：!keepInventory 时先清消失诅咒，再 dropAll。
    // `LivingEntity.dropAllDeathLoot` 里 `dropExperience` 紧跟在 dropEquipment 后面。
    let mut drops = Vec::new();
    if asked.vanishes() || !(keep_inventory || asked.keeps_items()) {
        let player = parts.players.get_mut(&id).expect("玩家刚才还在");
        // 背包先掉，装备按枚举顺序掉。Drop inventory items before equipment in ordinal order.
        let inv = &mut player.inventory;
        let (armor, rest) = inv.slots[crate::inventory::ARMOR_START..].split_at_mut(4);
        let (storage, hands) = rest.split_at_mut(27);
        let (hotbar, offhand) = hands.split_at_mut(9);
        for slot in hotbar
            .iter_mut()
            .chain(storage)
            .chain(offhand)
            .chain(armor.iter_mut().rev())
            .chain([&mut inv.body, &mut inv.saddle])
        {
            if slot.is_empty() {
                continue;
            }
            if asked.vanishes() || has_vanishing_curse(slot) {
                *slot = ItemStack::empty();
                continue;
            }
            drops.push(std::mem::take(slot));
        }
    }
    // `Inventory.dropAll` 对每一堆 `createItemStackToDrop(stack, true, false)`：从玩家实体
    // 随机源（受伤链路里的副本，没有副本时用玩家自己的）取 `nextFloat() * 0.5` 当水平速度、
    // `nextFloat() * 2π` 当方向，往上固定 0.2。
    //
    // `Inventory.dropAll` runs `createItemStackToDrop(stack, true, false)` per stack: from the
    // player's entity random (the hurt path's copy, or the player's own without one) it draws
    // `nextFloat() * 0.5` as the horizontal speed and `nextFloat() * 2π` as the direction,
    // with a fixed 0.2 upwards.
    let drops: Vec<(ItemStack, Vec3)> = {
        let player = parts.players.get_mut(&id).expect("玩家刚才还在");
        let random = match random.as_mut() {
            Some(random) => random,
            None => &mut player.random,
        };
        drops
            .into_iter()
            .map(|stack| {
                let speed = random.next_float() * 0.5;
                let angle = random.next_float() * std::f32::consts::TAU;
                let delta = Vec3::new(
                    f64::from(-mc_bamboo_core::mth::sin(f64::from(angle)) * speed),
                    f64::from(0.2_f32),
                    f64::from(mc_bamboo_core::mth::cos(f64::from(angle)) * speed),
                );
                (stack, delta)
            })
            .collect()
    };
    let reward = if keep_experience || spectator || skip_drop_experience {
        0
    } else {
        (level.saturating_mul(7)).min(100)
    };
    // 生成掉落交给调用方：`LivingEntity.createItemStackToDrop` 的眼高 -0.3、
    // 拾取延迟 40 和经验球拆分都在 `World::spawn_player_death_drops` 里。
    let drops = PlayerDeathDrops {
        position,
        eye_height,
        items: drops,
        experience: reward,
        heard: (parts.entities.hooks.mask & hooks::DROPS != 0)
            .then(|| Box::new((parts.players[&id].entity_subject(), source))),
    };
    // 官方 `ServerPlayer.die` 不清经验；等级经验在下一刻 `PlayerList.respawn`
    // 的 `restoreFrom` 里丢掉（keepInventory 时原样留下）。Bamboo 原地重置，
    // 所以到重生那一刻才按 `reset_after_respawn` 清。
    if parts.rules.bool(gamerules::FORGIVE_DEAD_PLAYERS) {
        let death = mc_bamboo_blocks::entity::mob::neutral::PlayerDeath {
            pos: BlockPos::containing(position),
            uuid,
        };
        death.notify(parts.entities);
        if let Some(attacker) = parts.attacker
            && death.area().intersects(attacker.bounding_box())
        {
            parts.entities.notify_active_attacker(attacker.uid, death);
        }
        parts.neutral_deaths.push(death);
    }
    award_death_scores(parts.players, id, killer.as_ref());
    let player = parts.players.get_mut(&id).expect("玩家刚才还在");
    player.dead = true;
    player.death_effects_in = Some(crate::player_trial_effects::DEATH_REMOVAL_TICKS);

    player.health.death_time = 0;
    player.last_death_location = Some((parts.dim, BlockPos::containing(position)));
    player.in_combat = false;
    // `ServerPlayer.die` 末尾 `combatTracker.recheckStatus` 清空 entries。
    player.combat_entries.clear();
    player.combat_idle_ticks = 0;
    player.sync.metadata_dirty = true;

    // `LivingEntity.die` 的 `broadcastEntityEvent(entity, 3)`：死亡动画给跟踪者。
    broadcast_death_event(parts.links, id);

    // `combatTracker.recheckStatus` 在死亡时若还在战斗里就 `onLeaveCombat`。
    if in_combat {
        parts.links.send(id, &PlayerCombatEnd { duration: 0 });
    }

    // 官方 `ServerPlayer` 不读 `IMMEDIATE_RESPAWN`：规则只由 `PlayerList`（进服）
    // 和 `MinecraftServer`（规则变化）发给客户端，客户端收到死亡界面包后决定
    // 要不要立刻发 `PERFORM_RESPAWN`。服务端一律等这个包，血量 > 0 时忽略它。
    // 客户端不发，玩家就一直是死的。
    //
    // Vanilla `ServerPlayer` never reads `IMMEDIATE_RESPAWN`: the rule reaches
    // the client only through `PlayerList` (on join) and `MinecraftServer`
    // (on rule changes). The client decides whether to send
    // `PERFORM_RESPAWN` right after the death-screen packet; the server always
    // waits for it and ignores it while health > 0. Without a client packet
    // the player stays dead.
    let player = parts.players.get_mut(&id).expect("玩家刚才还在");
    player.awaiting_respawn = true;
    asked.settle(player);
    Some(drops)
}

/// 官方 `ServerPlayer.die` 里对计分板和统计的改动，顺序照原样：死者的 `deathCount`；
/// 有击杀者时死者的 `ENTITY_KILLED_BY`，再是 `killer.awardKillScore`；最后死者的
/// `DEATHS`，并把 `TIME_SINCE_DEATH`、`TIME_SINCE_REST` 清零。
///
/// The scoreboard and stat changes of official `ServerPlayer.die`, in its order: the
/// victim's `deathCount`; with a killer, the victim's `ENTITY_KILLED_BY` and then
/// `killer.awardKillScore`; finally the victim's `DEATHS` and the reset of
/// `TIME_SINCE_DEATH` and `TIME_SINCE_REST`.
fn award_death_scores(
    players: &mut crate::player::PlayerMap,
    id: PlayerId,
    killer: Option<&KillCredit>,
) {
    use mc_bamboo_data::registries::{custom_stat, entity_type};

    use crate::{
        item_use_stats::{ScoreChange, ScoreKey},
        stats::{Stat, StatKind},
    };

    let one = ScoreChange::Add(1);
    // `getKillCredit()` 解析不到（那名玩家已经不在）就当没有击杀者。
    //
    // A `getKillCredit()` that no longer resolves (the player is gone) means no killer.
    let killer = killer.and_then(|credit| match credit {
        KillCredit::Player { id: killer, .. } => players
            .get(killer)
            .map(|player| (entity_type::PLAYER, Some((*killer, player.name.clone())))),
        KillCredit::Mob { entity_type, .. } => Some((*entity_type, None)),
    });
    let Some(victim) = players.get_mut(&id) else {
        return;
    };
    let victim_name = victim.name.clone();
    victim
        .item_use_stats
        .score(ScoreKey::Named("deathCount"), one);
    if let Some((killer_type, killer_player)) = killer {
        victim
            .item_use_stats
            .award(Stat::new(StatKind::KilledBy, killer_type), 1);
        // `ServerPlayer.awardKillScore`：`victim != this` 才记。
        //
        // `ServerPlayer.awardKillScore` only counts when `victim != this`.
        if let Some((killer_id, killer_name)) = killer_player.filter(|(killer, _)| *killer != id) {
            if let Some(killer) = players.get_mut(&killer_id) {
                award_player_kill(killer, &victim_name);
            }
            // `handleTeamKill(victim, this, KILLED_BY_TEAM)`：分数记在死者名下，
            // 颜色取击杀者的队伍。
            //
            // `handleTeamKill(victim, this, KILLED_BY_TEAM)`: the victim holds the score
            // and the colour comes from the killer's team.
            if let Some(victim) = players.get_mut(&id) {
                victim.item_use_stats.score(
                    ScoreKey::Team {
                        prefix: "killedByTeam.",
                        of: killer_name,
                    },
                    one,
                );
            }
        }
    }
    let Some(victim) = players.get_mut(&id) else {
        return;
    };
    victim.item_use_stats.award_custom(custom_stat::DEATHS, 1);
    victim
        .item_use_stats
        .reset_custom(custom_stat::TIME_SINCE_DEATH);
    victim
        .item_use_stats
        .reset_custom(custom_stat::TIME_SINCE_REST);
}

/// 一只生物死了（`LivingEntity.die`）。`credit` 是 `getKillCredit()` 解析到的玩家，
/// 走 `ServerPlayer.awardKillScore`：`totalKillCount`、`MOB_KILLS`、按死者队伍颜色的
/// `teamkill.<颜色>`。`blow` 是致命一击的 `DamageSource.getEntity()`，是玩家时走
/// `Player.killedEntity`：`ENTITY_KILLED`。
///
/// A mob died (`LivingEntity.die`). `credit` is the player `getKillCredit()` resolves
/// to and runs `ServerPlayer.awardKillScore`: `totalKillCount`, `MOB_KILLS` and
/// `teamkill.<colour>` by the victim's team colour. `blow` is the killing blow's
/// `DamageSource.getEntity()`; a player there runs `Player.killedEntity`:
/// `ENTITY_KILLED`.
pub(crate) fn award_mob_kill(
    region: &mut Region,
    credit: Option<[u8; 16]>,
    blow: Option<i32>,
    victim: i32,
    victim_uuid: [u8; 16],
    killing_blow: Option<(mc_bamboo_blocks::KillingBlow, mc_bamboo_core::Vec3)>,
    victim_head: Option<mc_bamboo_protocol::item::ItemStack>,
) {
    use crate::item_use_stats::{ScoreChange, ScoreKey};

    let one = ScoreChange::Add(1);
    // `ServerPlayer.awardKillScore` 的最后一步：`PLAYER_KILLED_ENTITY.trigger(this, killed,
    // source)`，给击杀归属的那名玩家。
    // The last step of `ServerPlayer.awardKillScore`: `PLAYER_KILLED_ENTITY.trigger(this,
    // killed, source)` for the credited player.
    if let Some((blow, victim_position)) = killing_blow
        && let Some(id) = credit.and_then(|uuid| {
            region
                .players
                .iter()
                .find(|(_, player)| *player.uuid.as_bytes() == uuid)
                .map(|(id, _)| *id)
        })
    {
        let mut payload = crate::advancement_triggers::killed_entity_payload(
            victim,
            region.facts.key,
            &blow,
            victim_head.as_ref(),
        );
        payload["entity"]["distance"] = crate::advancement_triggers::entity_distance(
            region.players[&id].position(),
            victim_position,
        );
        payload["player"] = crate::advancement_triggers::player_descriptor(region, id);
        crate::advancement_triggers::record(region, id, "minecraft:player_killed_entity", payload);
    }
    let killer = credit.and_then(|uuid| {
        region
            .players
            .values_mut()
            .find(|player| *player.uuid.as_bytes() == uuid)
    });
    if let Some(killer) = killer {
        let stats = &mut killer.item_use_stats;
        stats.score(ScoreKey::Named("totalKillCount"), one);
        stats.award_custom(mc_bamboo_data::registries::custom_stat::MOB_KILLS, 1);
        // 生物的计分板名字是 UUID 字符串（`Entity.getScoreboardName`）。
        //
        // A mob's scoreboard name is its UUID string (`Entity.getScoreboardName`).
        let board = &region.global.scoreboard;
        if board.has_team_criterion("teamkill.") {
            stats.score(
                ScoreKey::Team {
                    prefix: "teamkill.",
                    of: uuid::Uuid::from_bytes(victim_uuid).to_string(),
                },
                one,
            );
        }
        if let Some(criterion) = board.killed_by_team(&killer.name) {
            region.team_kill_victims.push((victim_uuid, criterion));
        }
    }
    if let Some(player) = blow.and_then(|uid| region.players.get_mut(&PlayerId(uid))) {
        // `Player.killedEntity`：`awardStat(Stats.ENTITY_KILLED.get(entity.getType()))`。
        player.item_use_stats.award(
            crate::stats::Stat::new(crate::stats::StatKind::Killed, victim),
            1,
        );
    }
}

/// 官方 `ServerPlayer.awardKillScore` 在死者是玩家时给击杀者记的分：`totalKillCount`、
/// `PLAYER_KILLS`、`playerKillCount`，再是按死者队伍颜色的 `teamkill.<颜色>`。
///
/// What official `ServerPlayer.awardKillScore` gives the killer of a player:
/// `totalKillCount`, `PLAYER_KILLS`, `playerKillCount`, then `teamkill.<colour>` by the
/// victim's team colour.
fn award_player_kill(killer: &mut Player, victim_name: &str) {
    use crate::item_use_stats::{ScoreChange, ScoreKey};

    let one = ScoreChange::Add(1);
    let stats = &mut killer.item_use_stats;
    stats.score(ScoreKey::Named("totalKillCount"), one);
    stats.award_custom(mc_bamboo_data::registries::custom_stat::PLAYER_KILLS, 1);
    stats.score(ScoreKey::Named("playerKillCount"), one);
    stats.score(
        ScoreKey::Team {
            prefix: "teamkill.",
            of: victim_name.to_owned(),
        },
        one,
    );
}

/// `CombatTracker.recordDamage`：一次 `amount != 0` 的完整受击写一条记录。
/// `fallDistance` 取玩家当时的 `Motion.fall_distance`（官方 `LivingEntity.fallDistance`），
/// `fallLocation` 由 `FallLocation.getCurrentFallLocation` 给，Bamboo 这一期
/// 还没有攀爬物 / 水中判定，恒 `None`。
pub(crate) fn record_combat(
    parts: &mut HurtParts<'_>,
    id: PlayerId,
    source: &DamageSource,
    damage: f32,
) {
    // 先只读地把显示组件查出来，再借 `players` 写状态。
    let uid = source.attacker.or(source.direct);
    // 正在 tick 的攻击者在快照里可能只剩占位，类型从伤害来源取。
    // A ticking attacker may be a placeholder in the snapshot; its type comes from the source.
    let borrowed = source.attacker_type.filter(|_| source.attacker == uid);
    let attacker = uid.and_then(|uid| current_attacker_name(parts, uid, borrowed));
    let weapon = named_weapon(parts.players, source);
    let fall_distance = parts
        .players
        .get(&id)
        .map(|player| player.motion.fall_distance as f32)
        .unwrap_or(0.0);
    let player_credit = uid
        .and_then(|uid| parts.players.get(&PlayerId(uid)))
        .map(|other| {
            (
                player_display_name(parts.scoreboard, &other.name, *other.uuid.as_bytes()),
                other.id,
            )
        });
    let mob_credit = uid
        .and_then(|uid| {
            parts
                .attacker
                .filter(|public| public.uid == uid)
                .or_else(|| parts.entities.public_at(uid))
        })
        .and_then(|public| {
            matches!(public.kind, mc_bamboo_blocks::entity::KindPublic::Mob(_))
                .then(|| attacker.clone())
                .flatten()
                .map(|display| (public.uid, display, public.kind.entity_type()))
        });
    let Some(player) = parts.players.get_mut(&id) else {
        return;
    };
    player.combat_entries.push(CombatEntry {
        kind: source.kind,
        attacker_id: uid,
        attacker,
        weapon,
        damage,
        fall_distance,
        fall_location: None,
    });
    // 相对倒计时，官方 `CombatTracker.lastDamageTime` 的对应量；
    // 边界（101/102 刻）由 `player_death_credit_boundary_*` 场景逐字节核对。
    player.combat_idle_ticks = 0;
    // `LivingEntity.hurtServer` 的 `resolveMobResponsibleForDamage` /
    // `resolvePlayerResponsibleForDamage`：只在 `getEntity()` 非空时设置归属。
    if let Some((display, id)) = player_credit {
        player.hurt_by_player = Some(KillCredit::Player {
            display,
            memory: KILL_CREDIT_TICKS,
            id,
        });
    } else if let Some((id, display, entity_type)) = mob_credit {
        player.hurt_by_mob = Some(KillCredit::Mob {
            id,
            display,
            age: 0,
            entity_type,
        });
    }
}

/// `LivingEntity.baseTick` 的归属过期与 `CombatTracker.recheckStatus`。
/// 全部用相对倒计时，不存绝对时刻。
pub(crate) fn tick_combat(region: &mut Region) {
    for player in region.players.values_mut() {
        if let Some(credit) = player.hurt_by_player.as_mut()
            && !credit.tick()
        {
            player.hurt_by_player = None;
        }
        if let Some(credit) = player.hurt_by_mob.as_mut()
            && !credit.tick()
        {
            player.hurt_by_mob = None;
        }
        if !player.combat_entries.is_empty() {
            player.combat_idle_ticks += 1;
            let threshold = if player.in_combat {
                COMBAT_IDLE_IN
            } else {
                COMBAT_IDLE_OUT
            };
            if player.combat_idle_ticks > threshold {
                player.combat_entries.clear();
                player.combat_idle_ticks = 0;
            }
        }
    }
}

/// `EnchantmentHelper.has(stack, PREVENT_EQUIPMENT_DROP)`：原版只有消失诅咒带这个效果。
/// `EnchantmentHelper.has(stack, PREVENT_EQUIPMENT_DROP)`: only Curse of Vanishing in vanilla.
fn has_vanishing_curse(stack: &ItemStack) -> bool {
    mc_bamboo_blocks::enchantment::item::prevents_equipment_drop(stack)
}

fn current_attacker_name(
    parts: &HurtParts<'_>,
    uid: i32,
    borrowed: Option<i32>,
) -> Option<Component> {
    attacker_name(
        parts.scoreboard,
        parts.players,
        parts.entities,
        parts.attacker,
        uid,
        borrowed,
    )
}

/// `DamageSource.getEntity().getDisplayName()`：玩家用套了队伍格式的名字，实体用自定义名或
/// `entity.minecraft.<type>` 翻译组件。
fn attacker_name(
    board: &crate::scoreboard::Scoreboard,
    players: &crate::player::PlayerMap,
    entities: &Entities,
    ticking: Option<&mc_bamboo_blocks::entity::EntityPublic>,
    uid: i32,
    borrowed: Option<i32>,
) -> Option<Component> {
    use mc_bamboo_nbt::Tag;
    if let Some(player) = players.get(&PlayerId(uid)) {
        return Some(player_display_name(
            board,
            &player.name,
            *player.uuid.as_bytes(),
        ));
    }
    let public = ticking
        .filter(|public| public.uid == uid)
        .or_else(|| entities.public_at(uid))?;
    if let mc_bamboo_blocks::entity::KindPublic::Mob(mob) = &public.kind
        && let Some(tag) = &mob.custom_name
    {
        return Some(crate::vehicle_display_name::mob(
            board,
            public.uuid,
            mob.mob_type.name(),
            Some(tag),
        ));
    }
    // 下落方块砸死人：第二个参数是它的 `getDisplayName()`。
    // Killed by a falling block: the second argument is its `getDisplayName()`.
    if matches!(
        public.kind,
        mc_bamboo_blocks::entity::KindPublic::FallingBlock { .. }
    ) {
        return crate::vehicle_display_name::of(board, public);
    }
    // 官方 `Entity.getDisplayName()` 给的富文本组件：
    // insertion 是 UUID 文本，hover 里 name 又是同一段翻译组件。
    // 生物执行自身逻辑时，with_mob 暂借出本体，快照里可能只剩 TNT 占位。
    // During with_mob the ticking snapshot can contain a TNT placeholder for the borrowed mob.
    let kind = match (&public.kind, borrowed) {
        (mc_bamboo_blocks::entity::KindPublic::Tnt { .. }, Some(kind)) => kind,
        _ => public.kind.entity_type(),
    };
    let entity_id =
        mc_bamboo_data::registries::entity_type::name_of(kind).unwrap_or("minecraft:cow");
    let key = entity_id.replace("minecraft:", "entity.minecraft.");
    let uuid = public.uuid;
    let ints: Vec<i32> = (0..4)
        .map(|index| {
            i32::from_be_bytes(uuid[index * 4..index * 4 + 4].try_into().unwrap_or([0; 4]))
        })
        .collect();
    let text = uuid_text(&uuid);
    let inner = Tag::Compound(vec![("translate".to_owned(), Tag::String(key.clone()))]);
    let hover = Tag::Compound(vec![
        ("name".to_owned(), inner.clone()),
        ("action".to_owned(), Tag::String("show_entity".to_owned())),
        ("id".to_owned(), Tag::String(entity_id.to_owned())),
        ("uuid".to_owned(), Tag::IntArray(ints)),
    ]);
    if board.team_of(&text).is_some()
        && let Tag::Compound(formatted) = board
            .format_holder_name(&text, Component::trusted(inner))
            .tag()
    {
        // 生物在队伍里：`formatNameForTeam` 先套前后缀和颜色，外层再加悬停和 insertion，
        // 键序照官方 `HashMap`：color、extra、insertion、text、hover_event。
        // A mob in a team: `formatNameForTeam` adds prefix, suffix and colour first,
        // then hover and insertion go outside, keys in vanilla `HashMap` order.
        let mut entries: Vec<(String, Tag)> = ["color", "extra"]
            .iter()
            .filter_map(|key| formatted.iter().find(|(existing, _)| existing == key))
            .cloned()
            .collect();
        entries.push(("insertion".to_owned(), Tag::String(text)));
        entries.extend(
            formatted
                .iter()
                .find(|(existing, _)| existing == "text")
                .cloned(),
        );
        entries.push(("hover_event".to_owned(), hover));
        return Some(Component::trusted(Tag::Compound(entries)));
    }
    Some(Component::trusted(Tag::Compound(vec![
        ("insertion".to_owned(), Tag::String(text)),
        ("hover_event".to_owned(), hover),
        ("translate".to_owned(), Tag::String(key)),
    ])))
}

/// `UUID.toString()`，官方死亡消息里生物的 `insertion`。
fn uuid_text(bytes: &[u8; 16]) -> String {
    let hex: String = bytes.iter().map(|byte| format!("{byte:02x}")).collect();
    format!(
        "{}-{}-{}-{}-{}",
        &hex[0..8],
        &hex[8..12],
        &hex[12..16],
        &hex[16..20],
        &hex[20..32]
    )
}

/// `getLocalizedDeathMessage` 里攻击者主手物品的 `custom_name`。
fn named_weapon(players: &crate::player::PlayerMap, source: &DamageSource) -> Option<Component> {
    let uid = source.attacker.or(source.direct)?;
    let player = players.get(&PlayerId(uid))?;
    let stack = player.inventory.held(Hand::Main);
    if stack.is_empty() {
        return None;
    }
    let Ok(patch) = ComponentPatch::from_opaque(stack) else {
        return None;
    };
    let Some(ComponentValue::CustomName(name)) = defaults::resolve(
        stack.item,
        &patch,
        mc_bamboo_data::registries::data_component_type::CUSTOM_NAME,
    ) else {
        return None;
    };
    Some(name.clone())
}

/// `ServerLevel.broadcastEntityEvent` 的死亡动画：发给所有观察者（含自己）。
/// 官方经 `ChunkMap.sendToTrackingPlayersAndSelf` 广播，Bamboo 的 `Links::broadcast`
/// 走同一条全服广播路径。
///
/// Official `broadcastEntityEvent`: the death animation goes to every tracker
/// including the player.
pub(crate) fn broadcast_death_event(links: &mut links::Links, id: PlayerId) {
    let frames = links::encode_frames(&EntityEvent {
        entity_id: id.0,
        event: 3,
    });
    links.broadcast(&frames);
}

/// 装备槽里带消失诅咒的一件物品（对拍和单测注入用）。
#[allow(dead_code)]
#[cfg(any(test, feature = "oracle-samples"))]
pub(crate) fn vanishing_stack(item: i32) -> ItemStack {
    let mut stack = ItemStack::new(item, 1);
    let mut bytes = Vec::new();
    mc_bamboo_protocol::codec::write_varint(&mut bytes, 1);
    mc_bamboo_protocol::codec::write_varint(&mut bytes, VANISHING_CURSE);
    mc_bamboo_protocol::codec::write_varint(&mut bytes, 1);
    stack.added.push((
        mc_bamboo_data::registries::data_component_type::ENCHANTMENTS,
        bytes,
    ));
    stack
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kill_credit_is_kept_for_one_hundred_ticks() {
        let display = Component::text("Cow");
        let mut player = KillCredit::Player {
            display: display.clone(),
            memory: 100,
            id: PlayerId(1),
        };
        for _ in 0..100 {
            assert!(player.tick());
        }
        assert!(!player.tick(), "第 101 刻清空");
        let mut mob = KillCredit::Mob {
            id: 2,
            display,
            age: 0,
            entity_type: mc_bamboo_data::registries::entity_type::COW,
        };
        for _ in 0..100 {
            assert!(mob.tick());
        }
        assert!(!mob.tick(), "tickCount - timestamp > 100 时清空");
    }

    #[test]
    fn intentional_game_design_branch_stays_encoded() {
        let component = intentional_game_design(
            "badRespawnPoint",
            victim_component("Kitten", [0, 0, 0, 1, 0, 0, 0, 2, 0, 0, 0, 0, 0, 0, 0, 0]),
        );
        let text = format!("{:?}", component.tag());
        assert!(text.contains("death.attack.badRespawnPoint.message"));
        assert!(text.contains("death.attack.badRespawnPoint.link"));
        assert!(text.contains("MCPE-28723"));
    }

    #[test]
    fn a_team_change_after_damage_updates_kill_credit_and_fall_assists() {
        use crate::command::test_support::{Scene, describe};
        let mut scene = Scene::new(&[("Kitten", 2), ("Mochi", 0)]);
        let victim = scene.id(1);
        let mut hit = DamageSource::environment(DamageKind::PlayerAttack);
        hit.attacker = Some(scene.id(0).0);
        record_combat(&mut scene.region.hurt_parts(), victim, &hit, 2.0);
        scene.run("team add red");
        scene.run("team modify red prefix 'New'");
        scene.run("team join red Kitten");
        scene
            .region
            .players
            .get_mut(&victim)
            .unwrap()
            .motion
            .fall_distance = 8.0;
        let mut parts = scene.region.hurt_parts();
        record_combat(
            &mut parts,
            victim,
            &DamageSource::environment(DamageKind::Fall),
            20.0,
        );
        let player = &parts.players[&victim];
        let credit = player.hurt_by_player.as_ref().unwrap().display(&parts);
        assert_eq!(describe(credit.tag()), "NewKitten");
        let message = death_message(
            &player.combat_entries,
            &Component::text("Mochi"),
            Some(&credit),
            Some(&parts),
        );
        assert_eq!(
            describe(message.tag()),
            "death.fell.assist(Mochi, NewKitten)"
        );
    }

    #[test]
    fn named_mob_attacker_has_team_hover_and_insertion() {
        use mc_bamboo_blocks::entity::{Entity, EntityKind};
        use mc_bamboo_nbt::Tag;
        let mut scene = crate::command::test_support::Scene::new(&[("Kitten", 2)]);
        let mut cow = Entity::cow(scene.region.players[&scene.id(0)].position());
        let EntityKind::Mob(mob) = &mut cow.kind else {
            unreachable!()
        };
        mob.custom_name = Some(Tag::String("Birch".into()));
        let uid = scene.region.entities.spawn(cow);
        scene.run("team add red");
        scene.run("team modify red prefix 'Herd'");
        scene.run("team join red @e[type=cow]");
        let name = attacker_name(
            &scene.region.global.scoreboard,
            &scene.region.players,
            &scene.region.entities,
            None,
            uid,
            None,
        )
        .unwrap();
        let tag = name.tag().to_snbt();
        let uuid = uuid::Uuid::from_bytes(scene.region.entities.public_at(uid).unwrap().uuid);
        for expected in [
            "Herd",
            "Birch",
            "show_entity",
            "minecraft:cow",
            "insertion",
            &uuid.to_string(),
        ] {
            assert!(tag.contains(expected), "{expected}: {tag}");
        }
    }

    /// TNT 直接炸死玩家时，`direct` 指向 TNT 实体，`attacker_name` 要给出
    /// `entity.minecraft.tnt` 显示名和 `show_entity` 悬停，而不是空。
    #[test]
    fn tnt_direct_entity_names_the_death_message() {
        use mc_bamboo_blocks::entity::{EntityPublic, KindPublic};
        let tnt = EntityPublic {
            base_name: None,
            passengers: Default::default(),
            uuid: [0; 16],
            uid: 7,
            kind: KindPublic::Tnt { fuse: 0 },
            position: mc_bamboo_core::Vec3::default(),
            known_speed: Default::default(),
            delta: mc_bamboo_core::Vec3::default(),
            on_ground: false,
            yaw: 0.0,
            removed: false,
            precise: false,
            sync_position: false,
            outside_sync: Default::default(),
            shared_burning: false,
            ticks_frozen: 0,
            vehicle: None,
            boarding_cooldown: 0,
        };
        let mut source = DamageSource::environment(DamageKind::Explosion);
        source.direct = Some(tnt.uid);
        let mut scene = crate::command::test_support::Scene::new(&[("Kitten", 2)]);
        let id = scene.id(0);
        let mut parts = scene.region.hurt_parts();
        parts.attacker = Some(&tnt);
        record_combat(&mut parts, id, &source, 20.0);
        let name = parts.players[&id].combat_entries[0]
            .attacker
            .as_ref()
            .expect("TNT has a name");
        let text = format!("{name:?}");
        assert!(text.contains("entity.minecraft.tnt"), "{text}");
        assert!(text.contains("show_entity"), "{text}");
    }
}
