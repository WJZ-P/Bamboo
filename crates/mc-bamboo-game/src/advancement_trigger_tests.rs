//! 新接上的进度触发器的端到端检查：在区里走真实的事件来源（菜单取药水、开箱、效果、
//! 方块实体听振动、方块层交回来的效果），再跑一次进度 tick，看官方进度达成、
//! `update_advancements` 里带着它。
//!
//! End-to-end checks for the newly connected advancement triggers: drive the real event
//! source inside a region (taking a potion from a menu, opening a chest, effects, a block
//! entity hearing a vibration, effects handed back by block logic), run one advancement
//! tick, and check that the official advancement is done and `update_advancements`
//! carries it.

use std::sync::{Arc, Mutex};

use mc_bamboo_advancements::AdvancementTree;
use mc_bamboo_blocks::{
    AdvancementEvent, Effect, World,
    behaviour::{machines::BrewingStandEntity, misc::sculk_entity::SculkSensorEntity},
    entity::mob::effects::EffectInstance,
    game_event::{GameEvent, dispatch::EventContext},
};
use mc_bamboo_core::{BlockPos, Vec3};
use mc_bamboo_data::{
    blocks, items, packets::play::clientbound, registries::entity_type, registries::mob_effect,
};
use mc_bamboo_protocol::{
    codec::Reader,
    frame::{MAX_FRAME_LEN, find_frame},
    item::ItemStack,
    packet::play::{ClientInformation, ContainerInput, GameMode, HashedStack},
};
use mc_bamboo_world::flat;
use uuid::Uuid;

use crate::{
    Outgoing, PlayerSink, container::ContainerKind, inbound::PlayerId, player::Player,
    region::Region,
};

#[derive(Clone, Default)]
struct Sink(Arc<Mutex<Vec<u8>>>);

impl PlayerSink for Sink {
    fn send(&mut self, frames: Outgoing) -> bool {
        self.0.lock().unwrap().extend(frames.to_raw_bytes());
        true
    }

    fn close(&mut self) {}
}

struct Fixture {
    region: Region,
    id: PlayerId,
    sink: Sink,
}

impl Fixture {
    /// 一名生存模式玩家站在超平坦地面上，首包已经发过。
    ///
    /// One survival player on flat ground, with the first packet already sent.
    fn new() -> Self {
        let mut fixture = Self::before_first_tick();
        crate::advancements::tick(&mut fixture.region);
        fixture.packets();
        fixture
    }

    /// 同 [`Self::new`]，但还没跑过第一次进度 tick（第 0 刻的 LOCATION 还没触发）。
    ///
    /// As [`Self::new`] before the first advancement tick (tick 0's LOCATION has not fired).
    fn before_first_tick() -> Self {
        let mut region = Region::new(2, 20, false);
        let id = PlayerId(1);
        let sink = Sink::default();
        region.links.add(id, Box::new(sink.clone()));
        let mut player = Player::new(
            id,
            Uuid::from_u128(1),
            "player1".to_owned(),
            GameMode::Survival,
            ClientInformation::default(),
            Vec3::new(0.5, f64::from(flat::surface_y()), 0.5),
        );
        player
            .advancements
            .rebuild_listeners(AdvancementTree::global());
        region.insert_player(player);
        Self { region, id, sink }
    }

    fn ground() -> i32 {
        flat::surface_y()
    }

    fn place(&mut self, pos: BlockPos, state: u32) {
        assert!(self.region.chunks.set_block(pos, state), "位置要能写进区块");
    }

    fn move_to(&mut self, position: Vec3) {
        crate::player_move::place_player(&mut self.region, self.id, position);
    }

    fn player(&mut self) -> &mut Player {
        self.region.players.get_mut(&self.id).expect("玩家在区里")
    }

    /// 刷出这名玩家攒下的包，拆成 (包 ID, 内容)。
    fn packets(&mut self) -> Vec<(i32, Vec<u8>)> {
        self.region.links.flush();
        let bytes = std::mem::take(&mut *self.sink.0.lock().unwrap());
        let mut rest = bytes.as_slice();
        let mut out = Vec::new();
        while !rest.is_empty() {
            let bounds = find_frame(rest, MAX_FRAME_LEN)
                .expect("合法的帧")
                .expect("完整的帧");
            let end = bounds.header_len + bounds.payload_len;
            let mut reader = Reader::new(&rest[bounds.header_len..end]);
            let packet = reader.varint().unwrap();
            out.push((packet, reader.rest().to_vec()));
            rest = &rest[end..];
        }
        out
    }

    /// 跑一次进度 tick（派发攒下的事件、flush 增量包），返回 `advancement` 是不是完成了，
    /// 并且这次发出去的 `update_advancements` 里带着它。
    ///
    /// Run one advancement tick (dispatch pending events, flush the delta), and return
    /// whether `advancement` is done and this round's `update_advancements` carries it.
    fn awarded(&mut self, advancement: &str) -> bool {
        crate::advancements::tick(&mut self.region);
        let tree = AdvancementTree::global();
        let index = tree.index(advancement).expect("内置进度");
        let done = self
            .player()
            .advancements
            .progress
            .get(&index)
            .is_some_and(|progress| progress.is_done());
        let sent = self.packets().iter().any(|(packet, body)| {
            *packet == clientbound::UPDATE_ADVANCEMENTS
                && body
                    .windows(advancement.len())
                    .any(|window| window == advancement.as_bytes())
        });
        done && sent
    }

    fn send(&mut self, effects: &[Effect]) {
        crate::interaction::send_effects(&mut self.region, None, effects);
    }
}

/// `BrewingStandMenu$PotionSlot.onTake`：从药水格拿走一瓶药水 → 「本地酿造厂」。
#[test]
fn taking_a_potion_from_a_brewing_stand_awards_local_brewery() {
    let mut fixture = Fixture::new();
    let pos = BlockPos::new(1, Fixture::ground(), 0);
    fixture.place(pos, blocks::BREWING_STAND);
    let mut stand = BrewingStandEntity::new(pos);
    stand.set_item(0, ItemStack::new(items::POTION, 1));
    fixture.region.block_entities.insert(Box::new(stand));
    assert!(crate::menu::open_block(
        &mut fixture.region,
        fixture.id,
        pos
    ));
    let menu = fixture.region.menus.get(&fixture.id).expect("菜单开着");
    let packet = crate::menu::ClickPacket {
        container_id: menu.container_id,
        state_id: menu.state_id,
        slot: 0,
        button: 0,
        input: ContainerInput::Pickup,
        changed_slots: Default::default(),
        carried: HashedStack::Empty,
    };
    crate::menu::on_click(&mut fixture.region, fixture.id, packet);
    assert!(fixture.awarded("minecraft:nether/brew_potion"));
}

/// 打开带堡垒战利品表的箱子：解包前记一次 → 「探索废墟」（四张表任一）。
#[test]
fn opening_a_bastion_chest_awards_loot_bastion() {
    let mut fixture = Fixture::new();
    let pos = BlockPos::new(1, Fixture::ground(), 0);
    fixture.place(pos, blocks::CHEST);
    crate::container_loot::set(
        &mut fixture.region.containers,
        pos,
        ContainerKind::Chest,
        Some(crate::container_loot::ContainerLoot {
            table: "minecraft:chests/bastion_bridge".to_owned(),
            seed: 7,
        }),
    );
    assert!(crate::menu::open_block(
        &mut fixture.region,
        fixture.id,
        pos
    ));
    assert!(fixture.awarded("minecraft:nether/loot_bastion"));
}

/// 漂浮效果新加上记下起点，飘高 50 格 → 「天上的风景」（end/levitate）。
#[test]
fn rising_fifty_blocks_while_levitating_awards_levitate() {
    let mut fixture = Fixture::new();
    let start = Vec3::new(0.5, f64::from(Fixture::ground()), 0.5);
    crate::player_effects::give(
        &mut fixture.region,
        fixture.id,
        EffectInstance::with_amplifier(mob_effect::LEVITATION, 200, 0),
    );
    fixture.move_to(Vec3::new(start.x, start.y + 49.5, start.z));
    assert!(!fixture.awarded("minecraft:end/levitate"), "还差半格");
    fixture.move_to(Vec3::new(start.x, start.y + 50.0, start.z));
    assert!(fixture.awarded("minecraft:end/levitate"));
}

/// 去掉漂浮就清起点：之后再怎么升高都不算。
#[test]
fn removing_levitation_forgets_the_start() {
    let mut fixture = Fixture::new();
    crate::player_effects::give(
        &mut fixture.region,
        fixture.id,
        EffectInstance::with_amplifier(mob_effect::LEVITATION, 200, 0),
    );
    crate::player_effects::clear(
        &mut fixture.region,
        fixture.id,
        Some(mob_effect::LEVITATION),
    );
    fixture.move_to(Vec3::new(0.5, f64::from(Fixture::ground()) + 80.0, 0.5));
    assert!(!fixture.awarded("minecraft:end/levitate"));
}

/// 被风弹炸到（`onExplosionHit`），升高 7 格后开始下落 → 「谁需要火箭？」。
#[test]
fn falling_after_a_wind_charge_lift_awards_who_needs_rockets() {
    let mut fixture = Fixture::new();
    let ground = f64::from(Fixture::ground());
    fixture.send(&[Effect::Explode {
        center: Vec3::new(0.5, ground, 0.5),
        radius: 1.2,
        block_count: 0,
        hit_players: vec![(fixture.id.0, Vec3::new(0.0, 1.5, 0.0))],
        is_small: true,
        play_sound: true,
        source_type: Some(entity_type::WIND_CHARGE),
        style: mc_bamboo_blocks::ExplosionStyle::WindCharge,
    }]);
    fixture.move_to(Vec3::new(0.5, ground + 7.5, 0.5));
    assert!(
        !fixture.awarded("minecraft:adventure/who_needs_rockets"),
        "还在往上"
    );
    fixture.player().motion.fall_distance = 0.25;
    assert!(fixture.awarded("minecraft:adventure/who_needs_rockets"));
}

/// TNT 炸起来的不算：判据要的是风弹。
#[test]
fn falling_after_a_tnt_blast_does_not_count() {
    let mut fixture = Fixture::new();
    let ground = f64::from(Fixture::ground());
    fixture.send(&[Effect::Explode {
        center: Vec3::new(0.5, ground, 0.5),
        radius: 4.0,
        block_count: 0,
        hit_players: vec![(fixture.id.0, Vec3::new(0.0, 1.5, 0.0))],
        is_small: false,
        play_sound: true,
        source_type: Some(entity_type::TNT),
        style: mc_bamboo_blocks::ExplosionStyle::Default,
    }]);
    fixture.move_to(Vec3::new(0.5, ground + 9.0, 0.5));
    fixture.player().motion.fall_distance = 0.25;
    assert!(!fixture.awarded("minecraft:adventure/who_needs_rockets"));
}

/// 潜行踩出的脚步振动传到幽匿感测体（被挡住也算）→ 「潜行 100 级」。
#[test]
fn sneaking_near_a_sculk_sensor_awards_avoid_vibration() {
    let mut fixture = Fixture::new();
    let sensor = BlockPos::new(3, Fixture::ground(), 0);
    fixture.place(sensor, blocks::SCULK_SENSOR);
    let source = Vec3::new(0.5, f64::from(Fixture::ground()), 0.5);
    let effects = {
        let (mut level, ticks) = fixture.region.block_level();
        let mut world = World::new(&mut level, ticks);
        world.set_block_entity(Box::new(SculkSensorEntity::new(sensor, false)));
        world.game_event(
            GameEvent::Step,
            source,
            EventContext {
                sneaking: true,
                source_player: Some(fixture.id.0),
                source_entity: Some(fixture.id.0),
                ..Default::default()
            },
        );
        world.into_effects()
    };
    fixture.send(&effects);
    assert!(fixture.awarded("minecraft:adventure/avoid_vibration"));
}

/// 不潜行时脚步正常传过去，不触发。
#[test]
fn walking_near_a_sculk_sensor_does_not_count() {
    let mut fixture = Fixture::new();
    let sensor = BlockPos::new(3, Fixture::ground(), 0);
    fixture.place(sensor, blocks::SCULK_SENSOR);
    let source = Vec3::new(0.5, f64::from(Fixture::ground()), 0.5);
    let effects = {
        let (mut level, ticks) = fixture.region.block_level();
        let mut world = World::new(&mut level, ticks);
        world.set_block_entity(Box::new(SculkSensorEntity::new(sensor, false)));
        world.game_event(
            GameEvent::Step,
            source,
            EventContext {
                source_player: Some(fixture.id.0),
                source_entity: Some(fixture.id.0),
                ..Default::default()
            },
        );
        world.into_effects()
    };
    fixture.send(&effects);
    assert!(!fixture.awarded("minecraft:adventure/avoid_vibration"));
}

/// 悦灵把蛋糕丢到音符盒上（方块层交回 `ALLAY_DROP_ITEM_ON_BLOCK`）→ 「给我一个蛋糕」。
#[test]
fn an_allay_dropping_cake_on_a_note_block_awards_its_advancement() {
    let mut fixture = Fixture::new();
    let below = BlockPos::new(2, Fixture::ground() - 1, 0);
    fixture.place(below, blocks::NOTE_BLOCK);
    let player = fixture.id.0;
    fixture.send(&[Effect::Advancement {
        player,
        event: AdvancementEvent::AllayDropItemOnBlock {
            pos: below,
            stack: ItemStack::new(items::BREAD, 1),
        },
    }]);
    assert!(!fixture.awarded("minecraft:husbandry/allay_deliver_cake_to_note_block"));
    fixture.send(&[Effect::Advancement {
        player,
        event: AdvancementEvent::AllayDropItemOnBlock {
            pos: below,
            stack: ItemStack::new(items::CAKE, 1),
        },
    }]);
    assert!(fixture.awarded("minecraft:husbandry/allay_deliver_cake_to_note_block"));
}

/// 贴着蜂蜜块侧面往下滑（`HoneyBlock.entityInside` 的 `isSlidingDown`）→ 「胶着状态」。
#[test]
fn sliding_down_a_honey_block_awards_sticky_situation() {
    let mut fixture = Fixture::new();
    let honey = BlockPos::new(0, Fixture::ground() + 3, 0);
    fixture.place(honey, blocks::HONEY_BLOCK);
    // 贴着 +x 面：玩家半宽 0.3，蜂蜜块碰撞箱内缩 1/16。
    fixture.move_to(Vec3::new(1.2375, f64::from(honey.y) + 0.4, 0.5));
    let player = fixture.player();
    player.on_ground = false;
    player.motion.known_movement = Vec3::new(0.0, -0.13, 0.0);
    assert_eq!(fixture.region.tick.game_time() % 20, 0);
    crate::player_move::finish_tick(&mut fixture.region);
    assert!(fixture.awarded("minecraft:adventure/honey_block_slide"));
}

/// 滑落同时照 `doSlideMovement` 清摔落距离：滑到底不按整段高度摔伤。
/// Sliding also resets the fall distance as `doSlideMovement` does, so the bottom does not hurt
/// as a fall from the whole height.
#[test]
fn sliding_down_a_honey_block_resets_the_fall_distance() {
    let mut fixture = Fixture::new();
    let honey = BlockPos::new(0, Fixture::ground() + 3, 0);
    fixture.place(honey, blocks::HONEY_BLOCK);
    fixture.move_to(Vec3::new(1.2375, f64::from(honey.y) + 0.4, 0.5));
    let player = fixture.player();
    player.on_ground = false;
    player.motion.known_movement = Vec3::new(0.0, -0.13, 0.0);
    player.motion.fall_distance = 5.0;
    crate::player_move::finish_tick(&mut fixture.region);
    assert_eq!(fixture.player().motion.fall_distance, 0.0);
}

/// 飞着降下来时每刻清摔落距离，落地前切回生存不会按整段高度摔死；没在飞的照旧累计。
/// Flying down resets the fall distance every tick, so turning to survival just above the ground
/// is not a fall from the whole height. Someone who is not flying keeps falling.
#[test]
fn flying_down_does_not_add_up_to_a_fall() {
    for flying in [true, false] {
        let mut fixture = Fixture::new();
        fixture.move_to(Vec3::new(0.5, f64::from(Fixture::ground() + 3), 0.5));
        let player = fixture.player();
        player.on_ground = false;
        player.sync.flying = flying;
        player.motion.fall_distance = 40.0;
        crate::player_move::finish_tick(&mut fixture.region);
        let left = fixture.player().motion.fall_distance;
        assert_eq!(left == 0.0, flying, "flying: {flying}, left: {left}");
    }
}

/// 站在蜂蜜块旁边不动不算滑落。
#[test]
fn standing_next_to_a_honey_block_does_not_count() {
    let mut fixture = Fixture::new();
    let honey = BlockPos::new(0, Fixture::ground() + 3, 0);
    fixture.place(honey, blocks::HONEY_BLOCK);
    fixture.move_to(Vec3::new(1.2375, f64::from(honey.y) + 0.4, 0.5));
    let player = fixture.player();
    player.on_ground = false;
    player.motion.known_movement = Vec3::new(0.0, 0.0, 0.0);
    crate::player_move::finish_tick(&mut fixture.region);
    assert!(!fixture.awarded("minecraft:adventure/honey_block_slide"));
}

fn criterion_done(fixture: &mut Fixture, advancement: &str, criterion: &str) -> bool {
    let index = AdvancementTree::global()
        .index(advancement)
        .expect("内置进度");
    fixture
        .player()
        .advancements
        .progress
        .get(&index)
        .is_some_and(|progress| progress.is_criterion_done(criterion))
}

/// `LOCATION` 判据的条件都在 `player` 谓词里（`minecraft:location` 的群系）：在真实世界上判，
/// 超平坦的平原记进「探索的时光」，沙漠不记。
///
/// The `LOCATION` criteria keep their conditions in the `player` predicate (the biome
/// under `minecraft:location`), judged on the real world: flat plains counts towards
/// Adventuring Time, desert does not.
#[test]
fn location_criteria_read_the_biome_from_the_world() {
    let mut fixture = Fixture::before_first_tick();
    // 官方 `ServerPlayer.doTick` 看玩家自己的 `tickCount`，和世界时间无关。
    // Vanilla `ServerPlayer.doTick` goes by the player's own `tickCount`, not the world's time.
    let id = fixture.id;
    assert_eq!(fixture.region.tick.game_time() % 20, 0);
    fixture.region.players.get_mut(&id).unwrap().entity_ticks = 19;
    crate::advancements::tick(&mut fixture.region);
    assert!(!criterion_done(
        &mut fixture,
        "minecraft:adventure/adventuring_time",
        "minecraft:plains"
    ));
    fixture.region.players.get_mut(&id).unwrap().entity_ticks = 20;
    crate::advancements::tick(&mut fixture.region);
    assert!(criterion_done(
        &mut fixture,
        "minecraft:adventure/adventuring_time",
        "minecraft:plains"
    ));
    assert!(!criterion_done(
        &mut fixture,
        "minecraft:adventure/adventuring_time",
        "minecraft:desert"
    ));
}

/// 穿着皮革靴站在细雪上：`player` 谓词的 `equipment` 和 `stepping_on` → 「轻功雪上飘」。
#[test]
fn standing_on_powder_snow_in_leather_boots_awards_light_as_a_rabbit() {
    let mut fixture = Fixture::before_first_tick();
    let below = BlockPos::new(0, Fixture::ground() - 1, 0);
    fixture.place(below, blocks::POWDER_SNOW);
    let player = fixture.player();
    player.on_ground = true;
    player.inventory.slots[8] = ItemStack::new(items::LEATHER_BOOTS, 1);
    assert!(fixture.awarded("minecraft:adventure/walk_on_powder_snow_with_leather_boots"));
}

/// 没穿皮革靴就不算。
#[test]
fn standing_on_powder_snow_barefoot_does_not_count() {
    let mut fixture = Fixture::before_first_tick();
    let below = BlockPos::new(0, Fixture::ground() - 1, 0);
    fixture.place(below, blocks::POWDER_SNOW);
    fixture.player().on_ground = true;
    assert!(!fixture.awarded("minecraft:adventure/walk_on_powder_snow_with_leather_boots"));
}

/// `EffectsChangedTrigger` 带玩家此刻的全部效果（官方 `MobEffectsPredicate` 判
/// `getActiveEffectsMap()`）：挂齐「为什么会变成这样呢？」的十七种效果才完成，少一种不算。
///
/// `EffectsChangedTrigger` carries all the player's effects now (vanilla
/// `MobEffectsPredicate` reads `getActiveEffectsMap()`): A Furious Cocktail completes only
/// with all seventeen effects on, not with one missing.
#[test]
fn every_effect_at_once_awards_a_furious_cocktail() {
    let names = [
        "minecraft:fire_resistance",
        "minecraft:infested",
        "minecraft:invisibility",
        "minecraft:jump_boost",
        "minecraft:night_vision",
        "minecraft:oozing",
        "minecraft:poison",
        "minecraft:regeneration",
        "minecraft:resistance",
        "minecraft:slow_falling",
        "minecraft:slowness",
        "minecraft:speed",
        "minecraft:strength",
        "minecraft:water_breathing",
        "minecraft:weakness",
        "minecraft:weaving",
        "minecraft:wind_charged",
    ];
    let mut fixture = Fixture::new();
    for name in &names[..names.len() - 1] {
        let effect = mob_effect::by_name(name).expect("效果名");
        crate::player_effects::give(
            &mut fixture.region,
            fixture.id,
            EffectInstance::with_amplifier(effect, 600, 0),
        );
    }
    assert!(!fixture.awarded("minecraft:nether/all_potions"), "还差一种");
    let last = mob_effect::by_name(names[names.len() - 1]).expect("效果名");
    crate::player_effects::give(
        &mut fixture.region,
        fixture.id,
        EffectInstance::with_amplifier(last, 600, 0),
    );
    assert!(fixture.awarded("minecraft:nether/all_potions"));
}

/// 官方 `ServerPlayer.updateUsingItem` 在使用中的每一刻都 `USING_ITEM.trigger(player, 物品)`：
/// 举着望远镜每刻一条事件，物品是手里的那一堆；放下就不再有。
///
/// Vanilla `ServerPlayer.updateUsingItem` fires `USING_ITEM.trigger(player, item)` on every
/// tick of use: one event per tick while the spyglass is raised, carrying the held stack, and
/// none once it is lowered.
#[test]
fn a_raised_spyglass_fires_using_item_every_tick() {
    let mut fixture = Fixture::new();
    let slot = crate::inventory::HOTBAR_START;
    fixture.player().inventory.slots[slot] = ItemStack::new(items::SPYGLASS, 1);
    assert!(crate::player_spyglass::start(
        &mut fixture.region,
        fixture.id,
        mc_bamboo_core::Hand::Main
    ));
    let using_item = |region: &Region| {
        region
            .pending_triggers
            .iter()
            .filter(|event| event.trigger == "minecraft:using_item")
            .map(|event| event.payload["item"]["id"].clone())
            .collect::<Vec<_>>()
    };
    crate::player_consume::tick(&mut fixture.region);
    crate::player_consume::tick(&mut fixture.region);
    assert_eq!(
        using_item(&fixture.region),
        [
            serde_json::json!("minecraft:spyglass"),
            serde_json::json!("minecraft:spyglass")
        ]
    );
    fixture.region.pending_triggers.clear();
    fixture.player().use_item = None;
    crate::player_consume::tick(&mut fixture.region);
    assert!(using_item(&fixture.region).is_empty());
}

/// 美西螈和一只最后挨了玩家一下、已经死了的鳕鱼：下一刻大脑的 `StopAttackingIfTargetInvalid`
/// 回调 `Axolotl.onStopAttacking`，给 20 格内的玩家 `applySupportingEffects`：再生
/// `min(2400, 100 + 0)` 刻、去掉挖掘疲劳；`EffectsChangedTrigger` 带着来源美西螈，
/// 「美西螈的援助」（`source` 是美西螈）完成。玩家走远了就没有援助。
///
/// An axolotl and a dead cod whose last hit came from the player: next tick the brain's
/// `StopAttackingIfTargetInvalid` calls `Axolotl.onStopAttacking`, which runs
/// `applySupportingEffects` on the player within 20 blocks: regeneration for
/// `min(2400, 100 + 0)` ticks and no more mining fatigue; the `EffectsChangedTrigger` carries
/// the axolotl as its source, completing The Healing Power of Friendship! (`source` is an
/// axolotl). A player who walked away gets nothing.
#[test]
fn an_axolotl_dropping_a_player_killed_target_supports_the_player() {
    use mc_bamboo_blocks::entity::{
        Entity,
        mob::{
            DamageKind, DamageSource, MobType,
            brain::{
                Activity,
                memory::{MemoryType, MemoryValue},
            },
        },
    };
    fn scene(fixture: &mut Fixture) -> i32 {
        let y = f64::from(Fixture::ground());
        let now = {
            let (mut level, ticks) = fixture.region.entity_level();
            World::new(&mut level, ticks).game_time()
        };
        let mut cod = Entity::by_mob_type(MobType::Cod, Vec3::new(3.5, y, 0.5));
        cod.with_mob(|_, mob| {
            mob.health = 0.0;
            let mut source = DamageSource::environment(DamageKind::PlayerAttack);
            source.attacker = Some(1);
            source.attacker_is_player = true;
            mob.last_damage_source = Some(source);
            mob.last_damage_stamp = now;
        });
        let cod = fixture.region.entities.spawn(cod);
        let mut axolotl = Entity::by_mob_type(MobType::Axolotl, Vec3::new(2.5, y, 0.5));
        axolotl.with_mob(|_, mob| {
            let brain = mob.brain.as_mut().expect("an axolotl has a brain");
            brain
                .memories
                .set(MemoryType::AttackTarget, MemoryValue::Entity(cod));
            brain.set_active_activity_if_possible(Activity::Fight);
        });
        fixture.region.entities.spawn(axolotl)
    }
    fn tick(fixture: &mut Fixture) {
        let effects = {
            let (mut level, ticks) = fixture.region.entity_level();
            let mut world = World::new(&mut level, ticks);
            world.tick_entities();
            world.drain_effects()
        };
        fixture.send(&effects);
    }

    let mut fixture = Fixture::new();
    crate::player_effects::give(
        &mut fixture.region,
        fixture.id,
        EffectInstance::new(mob_effect::MINING_FATIGUE, 600),
    );
    let axolotl = scene(&mut fixture);
    tick(&mut fixture);
    let player = fixture.player();
    assert_eq!(
        player
            .effects
            .get(mob_effect::REGENERATION)
            .map(|effect| effect.duration),
        Some(100)
    );
    assert!(!player.effects.has(mob_effect::MINING_FATIGUE));
    assert!(fixture.awarded("minecraft:husbandry/kill_axolotl_target"));
    let target = fixture.region.entities.get(axolotl).and_then(|entity| {
        entity
            .kind
            .mob()
            .and_then(|mob| mob.brain.as_ref())
            .and_then(|brain| brain.memories.entity(MemoryType::AttackTarget))
    });
    assert_eq!(target, None, "the target is erased after the callback");

    let mut far = Fixture::new();
    far.move_to(Vec3::new(0.5, f64::from(Fixture::ground()), 40.5));
    scene(&mut far);
    tick(&mut far);
    assert!(!far.player().effects.has(mob_effect::REGENERATION));
}

/// 来源实体跟着效果走到 `EffectsChangedTrigger`：洞穴蜘蛛自己施加的中毒带洞穴蜘蛛；
/// 有主人的药水云和投射物按 `getEffectSource()` 带主人，主人不在了带它自己；信标没有来源。
///
/// The source entity follows the effect into the `EffectsChangedTrigger`: a cave spider's own
/// poison carries the cave spider; an owned cloud or projectile carries its owner through
/// `getEffectSource()`, or itself once the owner is gone; a beacon has no source.
#[test]
fn effects_changed_carries_the_effect_source() {
    use mc_bamboo_blocks::entity::{Entity, mob::MobType, mob::effects::EffectSource};
    let mut fixture = Fixture::new();
    let y = f64::from(Fixture::ground());
    let spider = fixture.region.entities.spawn(Entity::by_mob_type(
        MobType::CaveSpider,
        Vec3::new(3.5, y, 0.5),
    ));
    // 每次时长更长，官方 `MobEffectInstance.update` 才算改了。
    // Each duration is longer, so vanilla `MobEffectInstance.update` counts it as a change.
    let mut duration = 200;
    let mut source = |fixture: &mut Fixture, source: Option<EffectSource>| {
        duration += 100;
        fixture.region.pending_triggers.clear();
        fixture.send(&[Effect::PlayerEffect {
            target: fixture.id.0,
            effect: mob_effect::POISON,
            duration,
            amplifier: 0,
            ambient: false,
            visible: true,
            show_icon: true,
            source,
        }]);
        let event = fixture
            .region
            .pending_triggers
            .iter()
            .find(|event| event.trigger == "minecraft:effects_changed")
            .expect("an effects_changed event");
        event
            .payload
            .get("source")
            .and_then(|source| source.get("type"))
            .and_then(serde_json::Value::as_str)
            .map(str::to_owned)
    };
    let own = EffectSource {
        uid: spider,
        kind: entity_type::CAVE_SPIDER,
        owner: None,
    };
    assert_eq!(
        source(&mut fixture, Some(own)).as_deref(),
        Some("minecraft:cave_spider")
    );
    // 药水云（不在表里，只剩类型）的主人是洞穴蜘蛛：报主人。
    // A cloud (out of the table, type only) owned by the cave spider: the owner is reported.
    let cloud = EffectSource {
        uid: 9999,
        kind: entity_type::AREA_EFFECT_CLOUD,
        owner: Some(spider),
    };
    assert_eq!(
        source(&mut fixture, Some(cloud)).as_deref(),
        Some("minecraft:cave_spider")
    );
    // 主人不在了：报它自己。
    // The owner is gone: it reports itself.
    let orphan = EffectSource {
        owner: Some(8888),
        ..cloud
    };
    assert_eq!(
        source(&mut fixture, Some(orphan)).as_deref(),
        Some("minecraft:area_effect_cloud")
    );
    assert_eq!(source(&mut fixture, None), None);
}

/// `WitherSkull.onHitEntity`：命中成功、目标是 `LivingEntity`（玩家也是）时，普通难度挂
/// 10 秒凋零 II，来源是 `getEffectSource()`（没有主人时是凋灵之首自己）。
///
/// `WitherSkull.onHitEntity`: after a landed hit on a `LivingEntity` (players included),
/// normal difficulty adds ten seconds of wither II, sourced from `getEffectSource()` (the skull
/// itself without an owner).
#[test]
fn a_wither_skull_withers_the_player_it_hits() {
    use mc_bamboo_blocks::entity::{Entity, wither_skull::WitherSkullShot};
    let mut fixture = Fixture::new();
    fixture.region.global.difficulty = crate::world_state::Difficulty::Normal;
    // 客户端加载完之前玩家不受伤（`ServerPlayer.isInvulnerableTo`）。
    // A player is not hurt before the client finishes loading (`ServerPlayer.isInvulnerableTo`).
    fixture.player().motion.mark_loaded();
    let y = f64::from(Fixture::ground()) + 1.0;
    let shot = WitherSkullShot {
        position: Vec3::new(2.5, y, 0.5),
        direction: Vec3::new(-1.0, 0.0, 0.0),
        dangerous: false,
        owner: None,
        owner_uuid: None,
        owner_y_rot: 0.0,
        owner_x_rot: 0.0,
    };
    let mut skull = Entity::wither_skull(&shot);
    skull.shoot_wither_skull(&shot);
    fixture.region.entities.spawn(skull);
    let mut source = None;
    for _ in 0..40 {
        let effects = {
            let (mut level, ticks) = fixture.region.entity_level();
            let mut world = World::new(&mut level, ticks);
            world.tick_entities();
            world.drain_effects()
        };
        fixture.send(&effects);
        if let Some(event) = fixture
            .region
            .pending_triggers
            .iter()
            .find(|event| event.trigger == "minecraft:effects_changed")
        {
            source = event.payload["source"]["type"].as_str().map(str::to_owned);
            break;
        }
    }
    let wither = fixture
        .player()
        .effects
        .get(mob_effect::WITHER)
        .map(|effect| (effect.duration, effect.amplifier));
    assert_eq!(wither, Some((200, 1)));
    assert_eq!(source.as_deref(), Some("minecraft:wither_skull"));
}

/// 右键方块的进度事件带着那一格和手里的物品，`location` 在真实世界上判（官方
/// `ItemUsedOnLocationTrigger`，上下文 `ORIGIN` / `BLOCK_STATE` / `TOOL`）：蜜脾涂铜块完成
/// 「涂蜡」（`HoneycombItem` 在改方块之前触发，这时还是没涂蜡的铜块），往耕地上种小麦种子
/// 完成「开荒垦地」（`BlockItem.place` 的 `PLACED_BLOCK`，放下的是小麦）。拿错东西不算。
///
/// Block-use events carry the block and the held item, and `location` is judged on the real
/// world (vanilla `ItemUsedOnLocationTrigger`, context `ORIGIN` / `BLOCK_STATE` / `TOOL`):
/// waxing a copper block awards Wax On (`HoneycombItem` fires before changing the block,
/// while it is still unwaxed copper), and planting wheat seeds on farmland awards A Seedy
/// Place (the `PLACED_BLOCK` of `BlockItem.place`, the placed block being wheat). The wrong
/// item does not count.
#[test]
fn using_items_on_blocks_judges_the_location_on_the_world() {
    use mc_bamboo_core::{Direction, Hand};

    use crate::interaction::UseItemOn;

    let click = |pos: BlockPos| UseItemOn {
        hand: Hand::Main,
        pos,
        face: Direction::Up,
        cursor: (0.5, 1.0, 0.5),
        inside: false,
        sequence: 1,
    };
    let mut fixture = Fixture::new();
    let copper = BlockPos::new(1, Fixture::ground(), 1);
    fixture.place(copper, mc_bamboo_data::blocks::COPPER_BLOCK);
    let hand = |fixture: &mut Fixture, item: i32| {
        let player = fixture.player();
        let slot = player.inventory.hand_slot(Hand::Main);
        player.inventory.slots[slot] = ItemStack::new(item, 4);
    };
    hand(&mut fixture, items::STICK);
    crate::interaction::on_use_item_on(&mut fixture.region, fixture.id, click(copper));
    assert!(!fixture.awarded("minecraft:husbandry/wax_on"));
    hand(&mut fixture, items::HONEYCOMB);
    crate::interaction::on_use_item_on(&mut fixture.region, fixture.id, click(copper));
    assert_eq!(
        fixture.region.chunks.block(copper),
        Some(mc_bamboo_data::blocks::WAXED_COPPER_BLOCK)
    );
    assert!(fixture.awarded("minecraft:husbandry/wax_on"));

    let farmland = BlockPos::new(-1, Fixture::ground() - 1, 1);
    fixture.place(farmland, mc_bamboo_data::blocks::FARMLAND);
    hand(&mut fixture, items::WHEAT_SEEDS);
    crate::interaction::on_use_item_on(&mut fixture.region, fixture.id, click(farmland));
    assert!(
        fixture
            .region
            .chunks
            .block(farmland.above())
            .is_some_and(|state| state != mc_bamboo_data::blocks::AIR)
    );
    assert!(fixture.awarded("minecraft:husbandry/plant_seed"));
}

/// `ServerPlayer.onInsideBlock`：走进水里就解锁船的配方（`recipes/transportation/oak_boat` 的
/// `in_water`），站在草里、站在方块旁边都不算；进末地折跃门得到「远程折跃」。做完以后继续泡在
/// 水里不再拼事件。
///
/// `ServerPlayer.onInsideBlock`: walking into water unlocks the boat recipes (`in_water` of
/// `recipes/transportation/oak_boat`), standing in grass or next to a block does not, and
/// entering an end gateway grants "Remote Getaway". Once done, soaking in water builds no more
/// events.
#[test]
fn entering_water_or_an_end_gateway_awards_their_advancements() {
    const BOAT: &str = "minecraft:recipes/transportation/oak_boat";
    const GATEWAY: &str = "minecraft:end/enter_end_gateway";
    let mut fixture = Fixture::new();
    let feet = BlockPos::new(0, Fixture::ground(), 0);
    fixture.player().motion.mark_loaded();
    fixture.place(feet, blocks::SHORT_GRASS);
    crate::player_move::finish_tick(&mut fixture.region);
    assert!(fixture.region.pending_triggers.is_empty());
    assert!(!fixture.awarded(BOAT));

    fixture.place(feet, blocks::WATER);
    crate::player_move::finish_tick(&mut fixture.region);
    assert!(fixture.awarded(BOAT));
    crate::player_move::finish_tick(&mut fixture.region);
    assert!(fixture.region.pending_triggers.is_empty());
    assert!(!fixture.awarded(GATEWAY));

    fixture.place(feet, blocks::END_GATEWAY);
    crate::player_move::finish_tick(&mut fixture.region);
    assert!(fixture.awarded(GATEWAY));
}
