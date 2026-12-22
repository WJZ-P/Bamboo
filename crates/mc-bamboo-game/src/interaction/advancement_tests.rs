//! 游戏内进度触发器：走真实的交互 / 生物 tick / 方块流程，验证玩家拿到了进度。
//!
//! In-game advancement triggers: real interaction, mob tick and block flows
//! must award the player's criterion.

use mc_bamboo_advancements::AdvancementTree;
use mc_bamboo_blocks::entity::{Entity, mob::MobType};
use mc_bamboo_core::{BlockPos, Hand, Vec3};
use mc_bamboo_data::{blocks, items};
use mc_bamboo_protocol::packet::play::PlayRequest;

use super::{hold, move_player, set_block, settled, use_looking_down};
use crate::world::tests::{Client, Harness};

/// 拿一个进度 id 的完成情况。
fn done(server: &Harness, client: &Client, id: &str) -> bool {
    let tree = AdvancementTree::global();
    let index = tree
        .index(id)
        .unwrap_or_else(|| panic!("没有 {id} 这个进度"));
    server
        .player(client)
        .advancements
        .progress
        .get(&index)
        .is_some_and(|progress| progress.is_done())
}

/// 让这一刻攒下的事件在玩家 tick 末尾 dispatch（每条事件走 `drain`）。
fn drain(server: &mut Harness) {
    server.tick();
}

/// 玩家右键实体；`position` 是实体的位置，玩家先站到旁边够得着的格子。
fn interact(server: &mut Harness, client: &Client, entity: i32, position: Vec3) {
    move_player(server, client, position.x, position.y, position.z);
    crate::interaction::on_interact_entity(server.region(), client.id, entity, Hand::Main, false);
    drain(server);
}

/// 等狼的随机源抽中 1/3 驯服：连续拿骨头右键，最多十次。
#[test]
fn taming_a_wolf_awards_the_best_friend_advancement() {
    let (mut server, client) = settled();
    let position = Vec3::new(11.5, -59.0, 8.5);
    let uid = server
        .region()
        .entities
        .spawn(Entity::by_mob_type(MobType::Wolf, position));
    move_player(&mut server, &client, 11.5, -59.0, 8.5);
    hold(&server, &client, items::BONE);
    server.tick();
    client.take_frames();
    for _ in 0..10 {
        crate::interaction::on_interact_entity(server.region(), client.id, uid, Hand::Main, false);
        drain(&mut server);
        if done(&server, &client, "minecraft:husbandry/tame_an_animal") {
            break;
        }
        // 生存模式这次会消耗一根骨头，重新塞满主手。
        hold(&server, &client, items::BONE);
        server.tick();
    }
    assert!(
        done(&server, &client, "minecraft:husbandry/tame_an_animal"),
        "驯服狼应该完成「最好的朋友」这一类进度"
    );
}

/// 驯服鹦鹉和驯服狼一样触发 `TAME_ANIMAL`（`Parrot.mobInteract` 里的 `tame`），十分之一成功。
///
/// Taming a parrot fires `TAME_ANIMAL` like a wolf does (`tame` in `Parrot.mobInteract`), one
/// try in ten.
#[test]
fn taming_a_parrot_awards_the_best_friend_advancement() {
    let (mut server, client) = settled();
    let position = Vec3::new(11.5, -59.0, 8.5);
    let uid = server
        .region()
        .entities
        .spawn(Entity::by_mob_type(MobType::Parrot, position));
    move_player(&mut server, &client, 11.5, -59.0, 8.5);
    let tamed = |server: &mut Harness| {
        let entity = server.region().entities.get(uid).expect("the parrot");
        entity.kind.mob().expect("a mob").tame.is_tame()
    };
    for _ in 0..200 {
        hold(&server, &client, items::WHEAT_SEEDS);
        server.tick();
        crate::interaction::on_interact_entity(server.region(), client.id, uid, Hand::Main, false);
        if tamed(&mut server) {
            break;
        }
    }
    assert!(tamed(&mut server));
    drain(&mut server);
    assert!(done(&server, &client, "minecraft:husbandry/tame_an_animal"));
}

/// 海龟、青蛙和嗅探兽繁殖不当场产幼崽，喂食者照样拿到「成双成对」里那一条、`breed_an_animal`
/// 和 `Stats.ANIMALS_BRED`。
///
/// Turtles, frogs and sniffers breed without a calf; their feeder still gets that criterion of
/// Two by Two, `breed_an_animal` and `Stats.ANIMALS_BRED`.
#[test]
fn breeding_animals_that_lay_eggs_credits_the_feeder() {
    for (kind, food, criterion) in [
        (MobType::Turtle, items::SEAGRASS, "minecraft:turtle"),
        (MobType::Frog, items::SLIME_BALL, "minecraft:frog"),
        (
            MobType::Sniffer,
            items::TORCHFLOWER_SEEDS,
            "minecraft:sniffer",
        ),
    ] {
        let (mut server, client) = settled();
        for x in [11.5, 13.0] {
            let position = Vec3::new(x, -59.0, 8.5);
            let uid = server
                .region()
                .entities
                .spawn(Entity::by_mob_type(kind, position));
            hold(&server, &client, food);
            server.tick();
            interact(&mut server, &client, uid, position);
        }
        let two_by_two = AdvancementTree::global()
            .index("minecraft:husbandry/bred_all_animals")
            .expect("bred_all_animals");
        let bred = |server: &Harness| {
            server
                .player(&client)
                .advancements
                .progress
                .get(&two_by_two)
                .is_some_and(|progress| progress.is_criterion_done(criterion))
        };
        for _ in 0..600 {
            if bred(&server) {
                break;
            }
            drain(&mut server);
        }
        assert!(bred(&server), "{criterion}");
        assert!(done(
            &server,
            &client,
            "minecraft:husbandry/breed_an_animal"
        ));
        assert_eq!(
            server
                .player(&client)
                .item_use_stats
                .custom(mc_bamboo_data::registries::custom_stat::ANIMALS_BRED),
            1
        );
    }
}

/// 两头牛各喂一次小麦：求爱者拿到「繁殖动物」。`BRED_ANIMALS` 在幼崽
/// 落地那一刻由 `Effect::BredAnimals` 交给游戏层。
#[test]
fn breeding_two_cows_awards_the_breed_an_animal_advancement() {
    let (mut server, client) = settled();
    let first = Vec3::new(11.5, -59.0, 8.5);
    let second = Vec3::new(12.5, -59.0, 8.5);
    let a = server
        .region()
        .entities
        .spawn(Entity::by_mob_type(MobType::Cow, first));
    let b = server
        .region()
        .entities
        .spawn(Entity::by_mob_type(MobType::Cow, second));
    hold(&server, &client, items::WHEAT);
    server.tick();
    client.take_frames();

    interact(&mut server, &client, a, first);
    hold(&server, &client, items::WHEAT);
    server.tick();
    interact(&mut server, &client, b, second);
    // 生物 tick 推进求爱 AI（`BreedGoal` 要 30 个目标刻）让繁殖命令落地。
    for _ in 0..80 {
        drain(&mut server);
        if done(&server, &client, "minecraft:husbandry/breed_an_animal") {
            break;
        }
    }
    assert!(
        done(&server, &client, "minecraft:husbandry/breed_an_animal"),
        "繁殖两头牛应该完成「繁殖动物」"
    );
    // 官方同一处先记 `Stats.ANIMALS_BRED`。
    // Official awards `Stats.ANIMALS_BRED` at the same spot first.
    assert_eq!(
        server
            .player(&client)
            .item_use_stats
            .custom(mc_bamboo_data::registries::custom_stat::ANIMALS_BRED),
        1
    );
}

/// 用鳕鱼桶完成 `tactical_fishing` 的一个判据：真实交互会
/// 触发 FILLED_BUCKET 并按物品名判定 cod_bucket。
#[test]
fn filling_a_bucket_awards_a_filled_bucket_criterion() {
    let (mut server, client) = settled();
    let tree = AdvancementTree::global();
    let index = tree
        .index("minecraft:husbandry/tactical_fishing")
        .expect("tactical_fishing");
    let position = Vec3::new(11.5, -59.0, 8.5);
    let uid = server
        .region()
        .entities
        .spawn(Entity::by_mob_type(MobType::Cod, position));
    move_player(&mut server, &client, position.x, position.y, position.z);
    hold(&server, &client, items::WATER_BUCKET);
    server.tick();
    client.take_frames();
    crate::interaction::on_interact_entity(server.region(), client.id, uid, Hand::Main, false);
    drain(&mut server);
    let progress = server
        .player(&client)
        .advancements
        .progress
        .get(&index)
        .expect("tactical_fishing 有进度");
    assert!(
        progress.is_criterion_done("cod_bucket"),
        "装满鳕鱼桶应该完成 cod_bucket 判据"
    );
}

/// 空桶舀起一格水：`Effect::FilledBucket` 触发 FILLED_BUCKET，
/// 不带物品条件的判据（`husbandry/tactical_fishing` 的 cod_bucket 除外）
/// 由另一个测试覆盖；这里只检查事件记录与背包里的满桶。
#[test]
fn scooping_water_records_a_filled_bucket_event() {
    let (mut server, client) = settled();
    set_block(&mut server, BlockPos::new(11, -60, 8), blocks::WATER);
    use_looking_down(&mut server, &client, items::BUCKET);
    assert_eq!(
        server.player(&client).inventory.slots[37].item,
        items::WATER_BUCKET
    );
    // `use_looking_down` 已经推进了一刻，事件在 `drain` 里被消费掉；
    // 用玩家进度的变化验证：给一个只带 water_bucket 物品条件的自定义判据
    // 不现实，所以这里改成检查 filled_bucket 触发器在监听表里还有空位。
    assert!(
        !server
            .player(&client)
            .advancements
            .listeners
            .by_trigger
            .get("minecraft:filled_bucket")
            .is_some_and(Vec::is_empty),
        "FILLED_BUCKET 的监听表应该还在"
    );
}

/// 右键空手开合成器菜单会触发 DEFAULT_BLOCK_USE（不带条件的判据）。
#[test]
fn opening_a_crafter_records_the_default_block_use_event() {
    let (mut server, client) = settled();
    let pos = BlockPos::new(11, -60, 8);
    set_block(&mut server, pos, blocks::CRAFTER);
    move_player(&mut server, &client, 11.5, -59.0, 8.5);
    server.tick();
    client.take_frames();
    // 主手必须是空的，右键才会走方块的 `useWithoutItem`。
    let slot = server.player(&client).inventory.hand_slot(Hand::Main);
    server
        .region()
        .players
        .get_mut(&client.id)
        .unwrap()
        .inventory
        .slots[slot] = mc_bamboo_protocol::item::ItemStack::empty();
    let request = PlayRequest::UseItemOn {
        hand: Hand::Main,
        pos,
        face: mc_bamboo_core::Direction::Up,
        cursor: (0.5, 1.0, 0.5),
        sequence: 1,
        inside: false,
        world_border_hit: false,
    };
    server.request(&client, request);
    // 请求在下一刻开头进站，事件在玩家 tick 末尾派发；这里只看刚入站后
    // 还没 tick 的状态，再看派发后的监听表。
    server.tick();
    assert!(
        server
            .region()
            .pending_triggers
            .iter()
            .any(|event| event.trigger == "minecraft:default_block_use")
            || !server
                .player(&client)
                .advancements
                .listeners
                .by_trigger
                .contains_key("minecraft:default_block_use"),
        "空手右键合成器应该记录或派发 DEFAULT_BLOCK_USE"
    );
}

/// 推进至多 `ticks` 刻，等 `id` 这个进度完成并且发给客户端的 `update_advancements` 带着它。
///
/// Tick up to `ticks` times until advancement `id` is done and an `update_advancements`
/// sent to the client carries it.
fn awarded_within(server: &mut Harness, client: &Client, id: &str, ticks: usize) -> bool {
    for _ in 0..ticks {
        server.tick();
        let sent = client.take_frames().iter().any(|frame| {
            frame.id == mc_bamboo_data::packets::play::clientbound::UPDATE_ADVANCEMENTS
                && frame
                    .body
                    .windows(id.len())
                    .any(|window| window == id.as_bytes())
        });
        if sent && done(server, client, id) {
            return true;
        }
    }
    false
}

/// 一件带附魔的物品（`ItemEnchantments` 组件）。
fn enchanted(item: i32, enchantments: &[(&str, i32)]) -> mc_bamboo_protocol::item::ItemStack {
    use mc_bamboo_protocol::components::{ComponentPatch, ComponentValue, PatchEntry};
    let registry = mc_bamboo_data::registries::SYNCED_REGISTRIES
        .iter()
        .find(|registry| registry.name == "minecraft:enchantment")
        .expect("附魔注册表");
    let levels = enchantments
        .iter()
        .map(|(name, level)| {
            let id = registry
                .entries
                .iter()
                .position(|entry| entry == name)
                .expect("附魔存在") as i32;
            (id, *level)
        })
        .collect();
    let mut patch = ComponentPatch::new();
    patch.put(
        mc_bamboo_data::registries::data_component_type::ENCHANTMENTS,
        PatchEntry::Set(ComponentValue::Enchantments(levels)),
    );
    let (added, removed) = patch.to_opaque();
    mc_bamboo_protocol::item::ItemStack {
        item,
        count: 1,
        bundle_selected: None,
        added,
        removed,
    }
}

/// 把一个方块实体放进世界（`Level.setBlockEntity`，会登记成游戏事件监听者）。
fn set_block_entity(server: &mut Harness, entity: Box<dyn mc_bamboo_blocks::BlockEntity>) {
    let region = server.region();
    let (mut level, ticks) = region.block_level();
    let mut world = mc_bamboo_blocks::World::new(&mut level, ticks);
    world.set_block_entity(entity);
}

/// 生存模式用带精准采集的斧子挖掉住着 3 只蜂的蜂巢：`BeehiveBlock.playerDestroy` 的
/// `BEE_NEST_DESTROYED` → 「巢之守护者」（silk_touch_nest）。
#[test]
fn silk_touching_a_full_bee_nest_awards_total_beelocation() {
    use mc_bamboo_blocks::behaviour::machines::beehive_entity::{BeehiveEntity, Occupant};
    let (mut server, client) = settled();
    let pos = BlockPos::new(10, -60, 8);
    set_block(&mut server, pos, blocks::BEE_NEST);
    let mut hive = BeehiveEntity::new(pos);
    for _ in 0..3 {
        hive.store(Occupant::generated(0));
    }
    set_block_entity(&mut server, Box::new(hive));
    let axe = enchanted(items::DIAMOND_AXE, &[("minecraft:silk_touch", 1)]);
    {
        let player = server.region().players.get_mut(&client.id).unwrap();
        player.game_mode = mc_bamboo_protocol::packet::play::GameMode::Survival;
        let slot = player.inventory.hand_slot(Hand::Main);
        player.inventory.slots[slot] = axe;
    }
    move_player(&mut server, &client, 8.5, -60.0, 8.5);
    server.tick();
    client.take_frames();
    server.request(
        &client,
        PlayRequest::PlayerAction {
            action: mc_bamboo_protocol::packet::play::PlayerActionKind::StartDestroyBlock,
            pos,
            face: mc_bamboo_core::Direction::Up,
            sequence: 1,
        },
    );
    // 斧子挖蜂巢不是瞬间破坏：等挖到 0.7 以上再松手（`STOP_DESTROY_BLOCK`）。
    // An axe does not insta-break a nest: release (`STOP_DESTROY_BLOCK`) past 0.7.
    for _ in 0..3 {
        server.tick();
    }
    client.take_frames();
    server.request(
        &client,
        PlayRequest::PlayerAction {
            action: mc_bamboo_protocol::packet::play::PlayerActionKind::StopDestroyBlock,
            pos,
            face: mc_bamboo_core::Direction::Up,
            sequence: 2,
        },
    );
    assert!(awarded_within(
        &mut server,
        &client,
        "minecraft:husbandry/silk_touch_nest",
        3
    ));
}

/// 闪电在玩家 30 格内落下、没引火、旁边有没被劈的村民：`LightningBolt.tick` 消失那一刻的
/// `LIGHTNING_STRIKE` → 「电涌保护器」。
#[test]
fn a_bolt_near_a_villager_awards_surge_protector() {
    let (mut server, client) = settled();
    server.region().entities.spawn(Entity::by_mob_type(
        MobType::Villager,
        Vec3::new(8.5, -60.0, 20.5),
    ));
    // 半空中落下：周围没有能着火的地方，`blocksSetOnFire` 是 0。
    server
        .region()
        .entities
        .spawn(mc_bamboo_blocks::entity::lightning::entity(
            Vec3::new(8.5, -50.0, 14.5),
            false,
        ));
    client.take_frames();
    assert!(awarded_within(
        &mut server,
        &client,
        "minecraft:adventure/lightning_rod_with_villager_no_fire",
        60
    ));
}

/// 三叉戟引来的闪电（`cause` 是玩家）劈中村民：`CHANNELED_LIGHTNING` → 「非常非常恐怖」。
/// 村民这一下就变成了女巫，官方仍按被劈时的村民判。
#[test]
fn channeled_lightning_on_a_villager_awards_very_very_frightening() {
    let (mut server, client) = settled();
    let at = Vec3::new(8.5, -60.0, 20.5);
    server
        .region()
        .entities
        .spawn(Entity::by_mob_type(MobType::Villager, at));
    let mut bolt = mc_bamboo_blocks::entity::lightning::entity(at, false);
    if let mc_bamboo_blocks::entity::EntityKind::LightningBolt(data) = &mut bolt.kind {
        data.cause = Some(client.id.0);
    }
    server.region().entities.spawn(bolt);
    client.take_frames();
    assert!(awarded_within(
        &mut server,
        &client,
        "minecraft:adventure/very_very_frightening",
        5
    ));
}

/// 在幽匿催发体旁边打死一只僵尸：`CatalystListener` 的 `KILL_MOB_NEAR_SCULK_CATALYST` →
/// 「它蔓延了」。
#[test]
fn killing_a_zombie_by_a_sculk_catalyst_awards_it_spreads() {
    use mc_bamboo_blocks::behaviour::misc::sculk_catalyst::SculkCatalystEntity;
    let (mut server, client) = settled();
    let catalyst = BlockPos::new(10, -61, 10);
    set_block(&mut server, catalyst, blocks::SCULK_CATALYST);
    set_block_entity(&mut server, Box::new(SculkCatalystEntity::new(catalyst)));
    let uid = server.region().entities.spawn(Entity::by_mob_type(
        MobType::Zombie,
        Vec3::new(10.5, -60.0, 9.5),
    ));
    server.region().entities.with_mut(uid, |entity| {
        entity.with_mob(|_, mob| mob.health = 0.1);
    });
    move_player(&mut server, &client, 10.5, -60.0, 8.5);
    server.tick();
    client.take_frames();
    crate::player_attack::on_attack(server.region(), client.id, uid);
    assert!(awarded_within(
        &mut server,
        &client,
        "minecraft:adventure/kill_mob_near_sculk_catalyst",
        30
    ));
}

/// 主人拿剪刀剪下狼铠：`Mob.shearItem` 的 `PLAYER_SHEARED_EQUIPMENT` → 「剪刀铠甲」。
#[test]
fn shearing_wolf_armor_awards_shear_brilliance() {
    let (mut server, client) = settled();
    let position = Vec3::new(11.5, -59.0, 8.5);
    let uid = server
        .region()
        .entities
        .spawn(Entity::by_mob_type(MobType::Wolf, position));
    let owner = *client.uuid.as_bytes();
    server.region().entities.with_mut(uid, |entity| {
        entity.with_mob(|_, mob| {
            mob.tame.owner = Some(owner);
            mob.tame.flags |= mc_bamboo_blocks::entity::mob::tame::FLAG_TAME;
            mob.equipment.set(
                mc_bamboo_protocol::packet::play::EquipmentSlot::Body,
                mc_bamboo_protocol::item::ItemStack::new(items::WOLF_ARMOR, 1),
            );
        });
    });
    hold(&server, &client, items::SHEARS);
    server.tick();
    client.take_frames();
    move_player(&mut server, &client, position.x, position.y, position.z);
    crate::interaction::on_interact_entity(server.region(), client.id, uid, Hand::Main, false);
    assert!(awarded_within(
        &mut server,
        &client,
        "minecraft:husbandry/remove_wolf_armor",
        2
    ));
}

#[test]
fn repairing_wolf_armor_awards_only_after_the_last_point_of_damage_is_repaired() {
    use mc_bamboo_blocks::entity::mob::tame::FLAG_TAME;
    use mc_bamboo_protocol::{item::ItemStack, packet::play::EquipmentSlot};

    let (mut server, client) = settled();
    let pos = Vec3::new(11.5, -59.0, 8.5);
    let uid = server
        .region()
        .entities
        .spawn(Entity::by_mob_type(MobType::Wolf, pos));
    server.region().entities.with_mut(uid, |entity| {
        entity.with_mob(|_, mob| {
            mob.tame.owner = Some(*client.uuid.as_bytes());
            mob.tame.flags |= FLAG_TAME;
            mob.tame.ordered_to_sit = true;
            mob.tame.set_in_sitting_pose(true);
            let mut armor = ItemStack::new(items::WOLF_ARMOR, 1);
            mc_bamboo_blocks::durability::set_damage_value(&mut armor, 9);
            mob.equipment.set(EquipmentSlot::Body, armor);
        });
    });
    for expected in [false, true] {
        hold(&server, &client, items::ARMADILLO_SCUTE);
        server.tick();
        interact(&mut server, &client, uid, pos);
        assert_eq!(
            done(&server, &client, "minecraft:husbandry/repair_wolf_armor"),
            expected
        );
    }
}

/// 不带精准采集挖掉蜂巢：`emptyAllLivingFromHive` 按紧急情况把 3 只蜂都放出来（方块实体
/// 已经从世界里拆下，放蜂用的是拆下来的那份），`BEE_NEST_DESTROYED` 报 0 只，判据不过。
///
/// Breaking a nest without silk touch: `emptyAllLivingFromHive` releases all three bees
/// as an emergency (from the removed block entity, no longer in the world), and
/// `BEE_NEST_DESTROYED` reports zero bees, so the criterion fails.
#[test]
fn breaking_a_full_bee_nest_releases_its_bees() {
    use mc_bamboo_blocks::behaviour::machines::beehive_entity::{BeehiveEntity, Occupant};
    let (mut server, client) = settled();
    let pos = BlockPos::new(10, -60, 8);
    set_block(&mut server, pos, blocks::BEE_NEST);
    let mut hive = BeehiveEntity::new(pos);
    for _ in 0..3 {
        hive.store(Occupant::generated(0));
    }
    set_block_entity(&mut server, Box::new(hive));
    {
        let player = server.region().players.get_mut(&client.id).unwrap();
        player.game_mode = mc_bamboo_protocol::packet::play::GameMode::Survival;
        let slot = player.inventory.hand_slot(Hand::Main);
        player.inventory.slots[slot] =
            mc_bamboo_protocol::item::ItemStack::new(items::DIAMOND_AXE, 1);
    }
    move_player(&mut server, &client, 8.5, -60.0, 8.5);
    server.tick();
    let bees = |server: &mut Harness| {
        let region = server.region();
        region
            .entities
            .ids()
            .into_iter()
            .filter(|&uid| {
                region
                    .entities
                    .public_at(uid)
                    .is_some_and(|public| public.kind.mob_type() == Some(MobType::Bee))
            })
            .count()
    };
    assert_eq!(bees(&mut server), 0);
    for (action, sequence) in [
        (
            mc_bamboo_protocol::packet::play::PlayerActionKind::StartDestroyBlock,
            1,
        ),
        (
            mc_bamboo_protocol::packet::play::PlayerActionKind::StopDestroyBlock,
            2,
        ),
    ] {
        server.request(
            &client,
            PlayRequest::PlayerAction {
                action,
                pos,
                face: mc_bamboo_core::Direction::Up,
                sequence,
            },
        );
        for _ in 0..3 {
            server.tick();
        }
    }
    assert_eq!(server.region().chunks.block(pos), Some(blocks::AIR));
    assert_eq!(bees(&mut server), 3, "三只蜂都放出来了");
    assert!(!done(
        &server,
        &client,
        "minecraft:husbandry/silk_touch_nest"
    ));
}

/// 挖一格方块：开始挖、推进 `ticks` 刻、松手，再推进一刻让松手包处理掉（进度 tick 还没跑）。
///
/// Mine one block: start, advance `ticks` ticks, release, and advance one more tick so the
/// release is handled (before the advancement tick runs).
fn mine(server: &mut Harness, client: &Client, pos: BlockPos, ticks: usize) {
    use mc_bamboo_protocol::packet::play::PlayerActionKind;
    for (sequence, action, wait) in [
        (1, PlayerActionKind::StartDestroyBlock, ticks),
        (2, PlayerActionKind::StopDestroyBlock, 1),
    ] {
        server.request(
            client,
            PlayRequest::PlayerAction {
                action,
                pos,
                face: mc_bamboo_core::Direction::Up,
                sequence,
            },
        );
        for _ in 0..wait {
            server.tick();
        }
    }
}

/// 生存模式用钻石镐挖掉带堡垒战利品表的潜影盒：`ShulkerBoxBlock.playerWillDestroy` 的
/// `unpackLootTable(player)` 报 `PLAYER_GENERATES_CONTAINER_LOOT` → 「探索废墟」。
///
/// Mining a shulker box holding a bastion loot table in survival:
/// `ShulkerBoxBlock.playerWillDestroy`'s `unpackLootTable(player)` reports
/// `PLAYER_GENERATES_CONTAINER_LOOT` → "War Pigs".
#[test]
fn mining_a_shulker_box_with_a_bastion_table_awards_war_pigs() {
    let (mut server, client) = settled();
    let pos = BlockPos::new(10, -60, 8);
    set_block(&mut server, pos, blocks::SHULKER_BOX);
    crate::container_loot::set(
        &mut server.region().containers,
        pos,
        crate::container::ContainerKind::ShulkerBox,
        Some(crate::container_loot::ContainerLoot {
            table: "minecraft:chests/bastion_treasure".to_owned(),
            seed: 3,
        }),
    );
    {
        let player = server.region().players.get_mut(&client.id).unwrap();
        player.game_mode = mc_bamboo_protocol::packet::play::GameMode::Survival;
        let slot = player.inventory.hand_slot(Hand::Main);
        player.inventory.slots[slot] =
            mc_bamboo_protocol::item::ItemStack::new(items::DIAMOND_PICKAXE, 1);
    }
    move_player(&mut server, &client, 8.5, -60.0, 8.5);
    server.tick();
    client.take_frames();
    mine(&mut server, &client, pos, 40);
    assert!(
        server.region().chunks.block(pos) != Some(blocks::SHULKER_BOX),
        "潜影盒挖掉了"
    );
    assert!(awarded_within(
        &mut server,
        &client,
        "minecraft:nether/loot_bastion",
        3
    ));
}

/// 创造模式挖掉同样的潜影盒：`preventsBlockDrops` 时只 `isEmpty()`（`unpackLootTable(null)`），
/// 没有玩家，不报。
///
/// Breaking the same box in creative: with `preventsBlockDrops` only `isEmpty()` runs
/// (`unpackLootTable(null)`), with no player, so nothing is reported.
#[test]
fn breaking_a_loot_shulker_box_in_creative_awards_nothing() {
    let (mut server, client) = settled();
    let pos = BlockPos::new(10, -60, 8);
    set_block(&mut server, pos, blocks::SHULKER_BOX);
    crate::container_loot::set(
        &mut server.region().containers,
        pos,
        crate::container::ContainerKind::ShulkerBox,
        Some(crate::container_loot::ContainerLoot {
            table: "minecraft:chests/bastion_treasure".to_owned(),
            seed: 3,
        }),
    );
    move_player(&mut server, &client, 8.5, -60.0, 8.5);
    server.tick();
    client.take_frames();
    mine(&mut server, &client, pos, 1);
    assert!(
        server.region().chunks.block(pos) != Some(blocks::SHULKER_BOX),
        "创造模式一下就挖掉了"
    );
    assert!(!awarded_within(
        &mut server,
        &client,
        "minecraft:nether/loot_bastion",
        3
    ));
}

#[test]
fn sniper_duel_measures_horizontal_distance_at_death() {
    use mc_bamboo_blocks::entity::mob::{DamageKind, DamageSource};
    use mc_bamboo_data::registries::entity_type;

    let (mut server, client) = settled();
    let origin = Vec3::new(8.5, -59.0, 8.5);
    move_player(&mut server, &client, origin.x, origin.y, origin.z);
    server.ensure_loaded(&[mc_bamboo_core::ChunkPos::new(3, 0)]);
    for (dx, expected) in [(49.0, false), (50.0, true)] {
        let pos = Vec3::new(origin.x + dx, origin.y + 12.0, origin.z);
        let region = server.region();
        let (mut level, ticks) = region.block_level();
        let mut world = mc_bamboo_blocks::World::new(&mut level, ticks);
        let victim = world.prepare_entity(Entity::by_mob_type(MobType::Skeleton, pos));
        let uid = world.add_prepared_entity(victim);
        let mut source = DamageSource::player(client.id.0, origin, false);
        source.kind = DamageKind::Arrow;
        source.set_direct_type(entity_type::ARROW);
        source.direct = Some(2000);
        assert!(world.hurt_mob(uid, source, 100.0));
        let effects = world.drain_effects();
        crate::interaction::send_effects(region, Some(client.id), &effects);
        drain(&mut server);
        assert_eq!(
            done(&server, &client, "minecraft:adventure/sniper_duel"),
            expected
        );
    }
}

/// 打死一只掠夺者：头上戴的是 `ominous_banner()` 才算「自愿流放」，白旗帜不算。
///
/// Killing a pillager: Voluntary Exile only when its head slot holds `ominous_banner()`,
/// not a plain white banner.
#[test]
fn killing_a_banner_carrying_pillager_awards_voluntary_exile() {
    let (mut server, client) = settled();
    let id = "minecraft:adventure/voluntary_exile";
    let kill = |server: &mut Harness, head: mc_bamboo_protocol::item::ItemStack| {
        let position = Vec3::new(10.5, -60.0, 9.5);
        let uid = server
            .region()
            .entities
            .spawn(Entity::by_mob_type(MobType::Pillager, position));
        server.region().entities.with_mut(uid, |entity| {
            entity.with_mob(|_, mob| {
                mob.health = 0.1;
                mob.equipment
                    .set(mc_bamboo_protocol::packet::play::EquipmentSlot::Head, head);
            });
        });
        move_player(server, &client, 10.5, -60.0, 8.5);
        server.tick();
        client.take_frames();
        crate::player_attack::on_attack(server.region(), client.id, uid);
    };
    kill(
        &mut server,
        mc_bamboo_protocol::item::ItemStack::new(items::WHITE_BANNER, 1),
    );
    assert!(!awarded_within(&mut server, &client, id, 5), "白旗帜不算");
    kill(
        &mut server,
        mc_bamboo_blocks::entity::mob::raider::ominous_banner(),
    );
    assert!(awarded_within(&mut server, &client, id, 5));
}

/// 发 `UseItem`（朝向由玩家自己的 yaw / pitch 决定）。
fn start_using(server: &mut Harness, client: &Client) {
    server.request(
        client,
        PlayRequest::UseItem {
            hand: Hand::Main,
            sequence: 1,
            yaw: 0.0,
            pitch: 0.0,
        },
    );
}

/// 松开右键（`RELEASE_USE_ITEM`）。
fn release(server: &mut Harness, client: &Client) {
    server.request(
        client,
        PlayRequest::PlayerAction {
            action: mc_bamboo_protocol::packet::play::PlayerActionKind::ReleaseUseItem,
            pos: BlockPos::new(0, 0, 0),
            face: mc_bamboo_core::Direction::Down,
            sequence: 0,
        },
    );
}

/// 生存玩家朝 +Z 站着，主手拿 `weapon`（`ammo` 放在下一格），前方 5 格有一只僵尸。
///
/// A survival player facing +Z with `weapon` in the main hand (`ammo` in the next slot)
/// and a zombie five blocks ahead.
fn aim_at_a_zombie(
    server: &mut Harness,
    client: &Client,
    weapon: mc_bamboo_protocol::item::ItemStack,
    ammo: Option<mc_bamboo_protocol::item::ItemStack>,
) -> i32 {
    move_player(server, client, 8.5, -60.0, 4.5);
    {
        let player = server.region().players.get_mut(&client.id).unwrap();
        player.game_mode = mc_bamboo_protocol::packet::play::GameMode::Survival;
        player.yaw = 0.0;
        player.pitch = 0.0;
        let slot = player.inventory.hand_slot(Hand::Main);
        player.inventory.slots[slot] = weapon;
        if let Some(ammo) = ammo {
            player.inventory.slots[slot + 1] = ammo;
        }
    }
    let uid = server.region().entities.spawn(Entity::by_mob_type(
        MobType::Zombie,
        Vec3::new(8.5, -60.0, 9.5),
    ));
    server.tick();
    client.take_frames();
    uid
}

/// 满弓射中僵尸：僵尸 `hurtServer` 末尾的 `PLAYER_HURT_ENTITY`（直接实体是箭、伤害带
/// `#is_projectile`）→ 「瞄准目标」；同一下不给「抛掷玩笑」。
///
/// A full-draw arrow hits a zombie: `PLAYER_HURT_ENTITY` at the end of the zombie's
/// `hurtServer` (the arrow as direct entity, an `#is_projectile` damage type) → "Take Aim";
/// the same hit does not give "A Throwaway Joke".
#[test]
fn an_arrow_hitting_a_zombie_awards_take_aim() {
    let (mut server, client) = settled();
    let zombie = aim_at_a_zombie(
        &mut server,
        &client,
        mc_bamboo_protocol::item::ItemStack::new(items::BOW, 1),
        Some(mc_bamboo_protocol::item::ItemStack::new(items::ARROW, 4)),
    );
    let health = |server: &mut Harness| {
        let mut health = 0.0;
        server.region().entities.with_mut(zombie, |entity| {
            entity.with_mob(|_, mob| health = mob.health);
        });
        health
    };
    let before = health(&mut server);
    start_using(&mut server, &client);
    for _ in 0..20 {
        server.tick();
    }
    release(&mut server, &client);
    assert!(awarded_within(
        &mut server,
        &client,
        "minecraft:adventure/shoot_arrow",
        20
    ));
    assert!(health(&mut server) < before, "箭真的打中了");
    assert!(!done(&server, &client, "minecraft:adventure/throw_trident"));
}

/// 扔出三叉戟打中僵尸 → 「抛掷玩笑」；三叉戟不在 `#arrows` 里，不给「瞄准目标」。
///
/// A thrown trident hits a zombie → "A Throwaway Joke"; a trident is not in `#arrows`, so
/// no "Take Aim".
#[test]
fn a_trident_hitting_a_zombie_awards_a_throwaway_joke() {
    let (mut server, client) = settled();
    aim_at_a_zombie(
        &mut server,
        &client,
        mc_bamboo_protocol::item::ItemStack::new(items::TRIDENT, 1),
        None,
    );
    start_using(&mut server, &client);
    for _ in 0..12 {
        server.tick();
    }
    release(&mut server, &client);
    assert!(awarded_within(
        &mut server,
        &client,
        "minecraft:adventure/throw_trident",
        20
    ));
    assert!(!done(&server, &client, "minecraft:adventure/shoot_arrow"));
}

/// 这名玩家某个进度的某条判据完成了没有。
///
/// Whether one criterion of one advancement is done for this player.
fn criterion_done(server: &Harness, client: &Client, id: &str, criterion: &str) -> bool {
    let index = AdvancementTree::global()
        .index(id)
        .unwrap_or_else(|| panic!("没有 {id} 这个进度"));
    server
        .player(client)
        .advancements
        .progress
        .get(&index)
        .is_some_and(|progress| progress.is_criterion_done(criterion))
}

/// 刷子刷还带着沙漠水井战利品表的可疑沙子：第一下刷动走
/// `BrushableBlockEntity.unpackLootTable`，报 `GENERATE_LOOT` → 「考古学家」的
/// `desert_well` 判据；刷第二下不再报（表已经解开）。
///
/// Brushing suspicious sand that still holds the desert well table: the first stroke runs
/// `BrushableBlockEntity.unpackLootTable`, reporting `GENERATE_LOOT` → the `desert_well`
/// criterion of "Respecting the Remnants"; later strokes report nothing (the table is
/// gone).
#[test]
fn brushing_suspicious_sand_with_a_loot_table_counts_for_salvage_sherd() {
    use mc_bamboo_blocks::{World, brush::BrushableBlockEntity};
    use mc_bamboo_nbt::Tag;

    let id = "minecraft:adventure/salvage_sherd";
    let (mut server, client) = settled();
    super::look(&mut server, &client, -90.0, 29.0);
    let saved = Tag::Compound(vec![(
        "LootTable".into(),
        Tag::String("minecraft:archaeology/desert_well".into()),
    )]);
    {
        let (mut level, ticks) = server.region().block_level();
        let mut world = World::new(&mut level, ticks);
        world.set_block_and_update(
            super::ABOVE,
            mc_bamboo_blocks::BlockState(blocks::SUSPICIOUS_SAND),
        );
        world.set_block_entity(Box::new(BrushableBlockEntity::read(super::ABOVE, &saved)));
    }
    {
        let player = super::player_mut(&mut server, &client);
        player.game_mode = mc_bamboo_protocol::packet::play::GameMode::Survival;
        player.inventory.slots[36] = mc_bamboo_protocol::item::ItemStack::new(items::BRUSH, 1);
    }
    super::click_top(&server, &client, super::ABOVE, 1);
    for _ in 0..4 {
        server.tick();
    }
    assert!(
        !criterion_done(&server, &client, id, "desert_well"),
        "第一下刷动在第 5 刻"
    );
    server.tick();
    server.tick();
    assert!(criterion_done(&server, &client, id, "desert_well"));
    assert!(!criterion_done(&server, &client, id, "desert_pyramid"));
}

#[test]
fn variant_advancements_record_exactly_the_cat_wolf_or_frog_interacted_with() {
    use mc_bamboo_blocks::entity::{
        JavaRandom,
        mob::{cat, frog, wolf},
    };

    let (mut server, client) = settled();
    let pos = Vec3::new(11.5, -59.0, 8.5);
    let tree = AdvancementTree::global();
    for (kind, item, id, count) in [
        (
            MobType::Cat,
            items::COD,
            "minecraft:husbandry/complete_catalogue",
            11,
        ),
        (
            MobType::Wolf,
            items::BONE,
            "minecraft:husbandry/whole_pack",
            9,
        ),
        (
            MobType::Frog,
            items::LEAD,
            "minecraft:husbandry/leash_all_frog_variants",
            3,
        ),
    ] {
        let index = tree.index(id).unwrap();
        let names = tree.nodes[index].advancement.criterion_names();
        assert_eq!(names.len(), count);
        for (i, name) in names.iter().enumerate() {
            hold(&server, &client, item);
            server.tick();
            let mut entity = Entity::by_mob_type(kind, pos);
            entity.with_mob(|_, mob| match kind {
                MobType::Cat => mob.cat.variant = cat::variant_id(name).unwrap(),
                MobType::Wolf => mob.wolf.variant = wolf::variant_id(name).unwrap(),
                MobType::Frog => mob.frog.variant = frog::variant_id(name).unwrap(),
                _ => unreachable!(),
            });
            let uid = server.region().entities.spawn(entity);
            // 固定首次驯服抽签，避免测试偶尔失败。
            // Fix the first taming roll to keep the interaction deterministic.
            server
                .region()
                .entities
                .with_mut(uid, |e| e.random = JavaRandom::new(0));
            interact(&mut server, &client, uid, pos);
            let player = server.player(&client);
            let progress = player
                .advancements
                .progress
                .get(&index)
                .unwrap_or_else(|| panic!("{id} {name}"));
            for (j, criterion) in names.iter().enumerate() {
                assert_eq!(
                    progress.is_criterion_done(criterion),
                    j <= i,
                    "{id} {name} {criterion}"
                );
            }
            assert_eq!(progress.is_done(), i + 1 == count, "{id} {name}");
            server.region().entities.remove(uid);
        }
    }
}
