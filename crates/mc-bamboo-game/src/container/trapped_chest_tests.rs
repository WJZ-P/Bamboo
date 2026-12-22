//! 陷阱箱的红石信号：跟着开着它的人数走，人用什么方式离开都要归零。
//!
//! A trapped chest's redstone signal follows its opener count and returns to zero however the
//! openers go away.

use mc_bamboo_blocks::{
    BlockState, World,
    entity::mob::{DamageKind, DamageSource},
    state::{CHEST_TYPE, ChestType, HORIZONTAL_FACING, LIT, OPEN, POWER},
};
use mc_bamboo_core::{BlockPos, Direction, Hand, Vec3};
use mc_bamboo_data::{blocks, items};
use mc_bamboo_protocol::{
    item::ItemStack,
    packet::play::{GameMode, PlayRequest},
};

use super::{ContainerKind, entry_at};
use crate::{
    inbound::Inbound,
    menu,
    region::Region,
    world::tests::{Client, Harness},
};

/// 一格陷阱箱和看得到它信号的东西：侧面一根线，上面一扇铁活板门，下面的石头侧面一根线。
///
/// One trapped chest and what sees its signal: a wire beside it, an iron trapdoor on top and a
/// wire beside the stone below.
#[derive(Debug, Clone, Copy)]
struct Site {
    chest: BlockPos,
    /// 线放在哪一侧。 / Which side the wires are on.
    side: Direction,
}

impl Site {
    fn build(region: &mut Region, chest: BlockPos, side: Direction, state: BlockState) -> Self {
        let site = Self { chest, side };
        let mut set = |pos: BlockPos, state: u32| {
            assert!(region.chunks.set_block(pos, state));
        };
        set(chest.below(), blocks::STONE);
        set(chest, state.0);
        set(chest.above(), blocks::IRON_TRAPDOOR);
        set(site.beside().below(), blocks::STONE);
        set(site.beside(), blocks::REDSTONE_WIRE);
        set(site.under(), blocks::REDSTONE_WIRE);
        site
    }

    fn beside(self) -> BlockPos {
        self.chest.relative(self.side)
    }

    /// 贴着箱子下面那块石头，只有石头被强充能时才有信号。
    fn under(self) -> BlockPos {
        self.chest.below().relative(self.side.clockwise())
    }

    /// 侧面的线、上面的活板门、下面的线各读到什么。
    fn readings(self, region: &Region) -> (i32, bool, i32) {
        let state = |pos: BlockPos| BlockState(region.chunks.block(pos).expect("已加载"));
        (
            state(self.beside()).get(POWER),
            state(self.chest.above()).get(OPEN),
            state(self.under()).get(POWER),
        )
    }
}

const OFF: (i32, bool, i32) = (0, false, 0);

/// 两名玩家和一格离他们两格远的陷阱箱。
struct Scene {
    server: Harness,
    client: Client,
    site: Site,
}

impl Scene {
    fn new() -> Self {
        let mut server = Harness::new(8);
        let client = server.join_and_settle("Kitten");
        let feet = BlockPos::containing(server.player(&client).position());
        let site = Site::build(
            server.region(),
            feet.offset(2, 1, 0),
            Direction::South,
            BlockState(blocks::TRAPPED_CHEST),
        );
        Self {
            server,
            client,
            site,
        }
    }

    fn readings(&mut self) -> (i32, bool, i32) {
        self.site.readings(self.server.region())
    }

    fn opened(&mut self) {
        click(&mut self.server, &self.client, self.site.chest);
        assert_eq!(self.readings(), (1, true, 1), "打开就亮");
    }

    fn ticks(&mut self, ticks: usize) {
        for _ in 0..ticks {
            self.server.tick();
        }
    }
}

fn click(server: &mut Harness, client: &Client, pos: BlockPos) {
    server.request(
        client,
        PlayRequest::UseItemOn {
            hand: Hand::Main,
            pos,
            face: Direction::Up,
            cursor: (0.5, 0.8, 0.5),
            inside: false,
            world_border_hit: false,
            sequence: 1,
        },
    );
    server.tick();
}

/// 走方块层的写入，改方块带来的通知和效果都照做。
fn with_world(region: &mut Region, run: impl FnOnce(&mut World)) {
    let effects = {
        let (mut level, ticks) = region.block_level();
        let mut world = World::new(&mut level, ticks);
        run(&mut world);
        world.into_effects()
    };
    crate::interaction::send_effects(region, None, &effects);
}

/// 箱子朝四面和上下发出的信号就是人数，强充能只给下面那一格；人数归零立刻熄灭。
#[test]
fn the_signal_is_the_number_of_players_looking_in() {
    let mut scene = Scene::new();
    let second = scene.server.join_and_settle("Puppy");
    assert_eq!(scene.readings(), OFF);
    scene.opened();
    click(&mut scene.server, &second, scene.site.chest);
    assert_eq!(scene.readings(), (2, true, 2));

    let first = scene.client.id;
    menu::close_menu(scene.server.region(), first);
    assert_eq!(scene.readings(), (1, true, 1));
    menu::close_menu(scene.server.region(), second.id);
    assert_eq!(scene.readings(), OFF);

    // 官方从不把人数夹住，只在换算信号时夹到 15。
    let chest = scene.site.chest;
    entry_at(scene.server.region(), chest, ContainerKind::Chest).open_count = 20;
    with_world(scene.server.region(), |world| {
        assert_eq!(world.signal(chest, Direction::North), 15);
        assert_eq!(world.direct_signal(chest, Direction::Up), 15);
        assert_eq!(world.direct_signal(chest, Direction::Down), 0);
        assert_eq!(world.direct_signal(chest, Direction::North), 0);
    });
}

/// 旁观者能看箱子，但不算开着。
#[test]
fn a_spectator_does_not_trip_it() {
    let mut scene = Scene::new();
    let id = scene.client.id;
    let player = scene.server.region().players.get_mut(&id).unwrap();
    player.game_mode = GameMode::Spectator;
    click(&mut scene.server, &scene.client, scene.site.chest);
    assert!(scene.server.region().menus.contains_key(&id));
    scene.ticks(6);
    assert_eq!(scene.readings(), OFF);
}

/// 掉线、走远、死后重生、换维度，都和自己关上一样立刻熄灭。
#[test]
fn every_way_of_leaving_turns_it_off() {
    type Leave = fn(&mut Scene);
    let ways: [(&str, Leave); 4] = [
        ("掉线", |scene| scene.server.leave(&scene.client)),
        ("走远", |scene| {
            let far = scene.server.player(&scene.client).position();
            let far = far.add(Vec3::new(-9.0, 0.0, 0.0));
            scene.server.region().move_player(scene.client.id, far);
        }),
        ("死后重生", |scene| {
            let (region, id) = (scene.server.region(), scene.client.id);
            region.players.get_mut(&id).unwrap().game_mode = GameMode::Survival;
            let source = DamageSource::environment(DamageKind::GenericKill);
            crate::player_hurt::hurt_player(region, id, source, f32::MAX, &mut None);
            assert!(region.menus.contains_key(&id), "官方死了不关界面");
            crate::player_respawn::respawn(region, id);
        }),
        ("换维度", |scene| {
            menu::on_leave(scene.server.region(), scene.client.id);
        }),
    ];
    for (way, leave) in ways {
        let mut scene = Scene::new();
        scene.opened();
        leave(&mut scene);
        scene.server.tick();
        assert_eq!(scene.readings(), OFF, "{way}");
        scene.server.tick();
        let chest = scene.site.chest;
        let left = scene.server.region().containers.get(&chest);
        assert!(left.is_none(), "{way}：空箱子不留条目");
    }
}

/// 没走关界面那条路、人就不在了（比如跟着岛分开）：五刻一次的复核把信号收回来。
///
/// Players who vanish without closing (an island split, say) are noticed by the recheck.
#[test]
fn the_recheck_notices_openers_that_vanished() {
    let mut scene = Scene::new();
    scene.opened();
    scene.ticks(12);
    assert_eq!(scene.readings(), (1, true, 1), "人还在就一直亮着");
    let id = scene.client.id;
    scene.server.region().menus.remove(&id);
    scene.ticks(5);
    assert_eq!(scene.readings(), OFF);
}

/// 双箱两半各数各的人，两半都发信号。
#[test]
fn both_halves_of_a_double_chest_give_a_signal() {
    let mut server = Harness::new(8);
    let client = server.join_and_settle("Kitten");
    let feet = BlockPos::containing(server.player(&client).position());
    let half = |half| {
        BlockState(blocks::TRAPPED_CHEST)
            .with(HORIZONTAL_FACING, Direction::North)
            .with(CHEST_TYPE, half)
    };
    let right = feet.offset(3, 1, 0);
    let region = server.region();
    let halves = [
        Site::build(region, right, Direction::East, half(ChestType::Right)),
        Site::build(region, right.west(), Direction::West, half(ChestType::Left)),
    ];
    click(&mut server, &client, right.west());
    for site in halves {
        assert_eq!(site.readings(server.region()), (1, true, 1), "{site:?}");
    }
    menu::close_menu(server.region(), client.id);
    for site in halves {
        assert_eq!(site.readings(server.region()), OFF, "{site:?}");
    }
}

/// 开着时把箱子拆掉：旁边的线立刻灭，人数跟着方块实体没了，同一格新放的箱子从零开始，
/// 原来那个人的界面关掉时也不会从它身上减。
///
/// 官方拆箱子只通知箱子四周，下面方块旁边的线要等到新箱子开合才更新。
///
/// Breaking an open chest darkens the wire beside it and takes the count with it; a chest
/// placed in the same cell starts at zero, and closing the old menu does not count against it.
/// Vanilla only tells the cells around the chest, so the wire beside the block below waits
/// for the new chest to open and close.
#[test]
fn breaking_an_open_chest_leaves_nothing_behind() {
    for (what, replacement) in [("镐子", blocks::AIR), ("命令", blocks::CHEST)] {
        let mut scene = Scene::new();
        scene.opened();
        let chest = scene.site.chest;
        with_world(scene.server.region(), |world| {
            if replacement == blocks::AIR {
                world.destroy_block(chest, false, 512);
            } else {
                world.set_block_and_update(chest, BlockState(replacement));
            }
        });
        assert_eq!(scene.readings().0, 0, "{what}");

        with_world(scene.server.region(), |world| {
            world.set_block_and_update(chest, BlockState(blocks::TRAPPED_CHEST));
            assert_eq!(world.signal(chest, Direction::South), 0, "{what}");
        });
        let id = scene.client.id;
        menu::close_menu(scene.server.region(), id);
        scene.ticks(6);
        assert_eq!(scene.readings(), (0, false, 1), "{what}");
        scene.opened();
        menu::close_menu(scene.server.region(), id);
        assert_eq!(scene.readings(), OFF, "{what}");
    }
}

/// 开着的箱子随区块搬到另一个岛，人没有跟来：到了那边复核一次就灭。
#[test]
fn a_count_that_moved_to_another_island_does_not_stick() {
    let mut scene = Scene::new();
    scene.opened();
    let chunk = scene.site.chest.chunk();
    scene.server.region().chunks.finish_light_updates();
    let mut boxes = scene
        .server
        .region()
        .take_columns(&[chunk].into_iter().collect())
        .expect("光照算完就能搬");
    let mut target = Harness::new(8);
    target.ensure_loaded(&[chunk]);
    let region = target.region();
    region.chunks.finish_light_updates();
    region
        .insert_column(chunk, boxes.remove(&chunk).unwrap())
        .unwrap_or_else(|_| panic!("光照算完就能放"));
    assert_eq!(scene.site.readings(target.region()), (1, true, 1));
    for _ in 0..6 {
        target.tick();
    }
    assert_eq!(scene.site.readings(target.region()), OFF);
}

/// `/clone` 出来的箱子有东西，没有人。
#[test]
fn a_cloned_chest_is_not_open() {
    let mut scene = Scene::new();
    let chest = scene.site.chest;
    entry_at(scene.server.region(), chest, ContainerKind::Chest).slots[0] =
        ItemStack::new(items::STONE, 5);
    scene.opened();
    let copy = chest.offset(0, 0, -3);
    let command = format!(
        "clone {} {} {} {} {} {} {} {} {}",
        chest.x, chest.y, chest.z, chest.x, chest.y, chest.z, copy.x, copy.y, copy.z
    );
    let inbox = scene.server.inbox_sender();
    inbox.send(Inbound::ConsoleCommand(command)).unwrap();
    scene.server.tick();
    let entry = &scene.server.region().containers[&copy];
    assert_eq!(entry.slots[0], ItemStack::new(items::STONE, 5));
    assert_eq!((entry.open_count, entry.recheck_at), (0, None));
}

/// 红石缓存开着时，中继器每次都读到当时的人数。
///
/// With the redstone cache on, a repeater always reads the count of that moment.
#[test]
fn the_redstone_cache_never_replays_an_old_count() {
    let mut scene = Scene::new();
    let region = scene.server.region();
    let mut config = *region.redstone_cache.config();
    (config.enabled, config.min_work, config.observer_min_work) = (true, 0, 0);
    region.redstone_cache = mc_bamboo_blocks::cache::RedstoneCache::new(config);
    // 输入在箱子那边的中继器，输出接一盏灯。
    let repeater = scene.site.chest.relative(Direction::East);
    let lamp = repeater.relative(Direction::East);
    let region = scene.server.region();
    region.chunks.set_block(repeater.below(), blocks::STONE);
    region.chunks.set_block(
        repeater,
        BlockState(blocks::REPEATER)
            .with(HORIZONTAL_FACING, Direction::West)
            .0,
    );
    region.chunks.set_block(lamp, blocks::REDSTONE_LAMP);
    let lit = |scene: &mut Scene| {
        let state = scene.server.region().chunks.block(lamp).unwrap();
        BlockState(state).get(LIT)
    };
    for round in 0..6 {
        scene.opened();
        scene.ticks(4);
        assert!(lit(&mut scene), "第 {round} 次打开");
        let id = scene.client.id;
        menu::close_menu(scene.server.region(), id);
        scene.ticks(8);
        assert!(!lit(&mut scene), "第 {round} 次关上");
    }
}
