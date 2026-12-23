//! 玩家身上的声音和自动效果：吃喝、打嗝、升级、肩上的鹦鹉、海龟壳。每条都看清楚谁收得到：
//! 客户端自己会放的，服务端不发给本人；`playSound(null, …)` 的，本人也要收到。
//!
//! Sounds and effects around a player: eating, burping, levelling up, shoulder parrots, the
//! turtle shell. Each case checks who hears it: what the client plays by itself is not sent to
//! that player, while `playSound(null, …)` reaches everyone.

use mc_bamboo_blocks::entity::{Entity, JavaRandom, mob::MobType};
use mc_bamboo_core::{BlockPos, Hand, Vec3};
use mc_bamboo_data::{
    blocks, items, packets::play::clientbound, registries::mob_effect, sounds, sounds::SoundSource,
};
use mc_bamboo_nbt::Tag;
use mc_bamboo_protocol::{codec::Reader, item::ItemStack, packet::play::GameMode};

use crate::{
    experience::Change,
    player::Player,
    world::tests::{Client, Harness, frames_with_id},
};

/// 一个 `sound` 包：注册表 ID、来源、音量、音高。
///
/// One `sound` packet: registry id, source, volume and pitch.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Heard {
    sound: i32,
    source: i32,
    volume: f32,
    pitch: f32,
}

fn heard(client: &Client) -> Vec<Heard> {
    frames_with_id(&client.take_frames(), clientbound::SOUND)
        .into_iter()
        .map(|frame| {
            let mut reader = Reader::new(&frame.body);
            let sound = reader.varint().unwrap() - 1;
            let source = reader.varint().unwrap();
            for _ in 0..3 {
                reader.i32().unwrap();
            }
            Heard {
                sound,
                source,
                volume: reader.f32().unwrap(),
                pitch: reader.f32().unwrap(),
            }
        })
        .collect()
}

fn id(name: &str) -> i32 {
    i32::from(sounds::sound_event(name))
}

fn source(source: SoundSource) -> i32 {
    i32::from(source.id())
}

/// 两名挨着站的生存玩家：`eater` 做事，`witness` 在旁边听。
///
/// Two survival players standing together: `eater` acts, `witness` listens.
struct Stage {
    server: Harness,
    eater: Client,
    witness: Client,
}

impl Stage {
    fn new() -> Self {
        let mut server = Harness::new(2);
        let eater = server.join_and_settle("Eater");
        let witness = server.join_and_settle("Witness");
        let mut stage = Self {
            server,
            eater,
            witness,
        };
        stage.player().game_mode = GameMode::Survival;
        stage.forget();
        stage
    }

    fn player(&mut self) -> &mut Player {
        self.server
            .region()
            .players
            .get_mut(&self.eater.id)
            .expect("the player is on the island")
    }

    fn forget(&self) {
        self.eater.take_frames();
        self.witness.take_frames();
    }

    fn consume(&mut self, item: i32) -> (Vec<Heard>, Vec<Heard>) {
        let slot = self.player().inventory.hand_slot(Hand::Main);
        let player = self.player();
        player.inventory.slots[slot] = ItemStack::new(item, 1);
        player.health.food.food_level = 10;
        self.server.tick();
        self.forget();
        let id = self.eater.id;
        assert!(crate::player_consume::start(
            self.server.region(),
            id,
            Hand::Main
        ));
        for _ in 0..33 {
            self.server.tick();
        }
        assert!(self.player().use_item.is_none(), "still using the item");
        (heard(&self.eater), heard(&self.witness))
    }
}

/// `Consumable.emitParticlesAndSounds` 走 `Player.playSound`：每 4 刻一口加上吃完的一口，本人
/// 不收（客户端自己放）。`FoodProperties.onConsume` 的最后一口和打嗝是 `playSound(null, …)`，
/// 本人和旁人各一次。
///
/// `Consumable.emitParticlesAndSounds` uses `Player.playSound`: a bite every four ticks plus one
/// on finishing, never sent to the eater, whose client plays them. The final bite and the burp of
/// `FoodProperties.onConsume` are `playSound(null, …)`: once for the eater and once for others.
#[test]
fn eating_is_heard_by_others_and_ends_with_a_burp_for_everyone() {
    let mut stage = Stage::new();
    let (eater, witness) = stage.consume(items::BREAD);

    let eat = id("minecraft:entity.generic.eat");
    let burp = id("minecraft:entity.player.burp");
    let names: Vec<_> = eater.iter().map(|h| (h.sound, h.source)).collect();
    assert_eq!(
        names,
        [
            (eat, source(sounds::NEUTRAL)),
            (burp, source(sounds::PLAYERS))
        ],
        "{eater:?}"
    );
    assert_eq!(eater[0].volume, 1.0);
    assert!((0.6..=1.4).contains(&eater[0].pitch), "{eater:?}");
    assert_eq!(eater[1].volume, 0.5);
    assert!((0.9..1.0).contains(&eater[1].pitch), "{eater:?}");

    let bites: Vec<_> = witness
        .iter()
        .filter(|h| h.sound == eat && h.source == source(sounds::PLAYERS))
        .collect();
    assert_eq!(bites.len(), 7, "{witness:?}");
    for bite in bites {
        assert!(bite.volume == 0.5 || bite.volume == 1.0, "{bite:?}");
        assert!((0.8..=1.2).contains(&bite.pitch), "{bite:?}");
    }
    assert_eq!(witness[witness.len() - 2..], eater[..]);
}

/// 喝的音量恒为 0.5；牛奶不是食物，喝完没有打嗝。
///
/// Drinking always has volume 0.5; milk is not food, so there is no burp.
#[test]
fn drinking_is_heard_by_others_only() {
    let mut stage = Stage::new();
    let (eater, witness) = stage.consume(items::MILK_BUCKET);
    assert_eq!(eater, []);
    assert_eq!(witness.len(), 7, "{witness:?}");
    for sip in witness {
        assert_eq!(sip.sound, id("minecraft:entity.generic.drink"));
        assert_eq!(sip.source, source(sounds::PLAYERS));
        assert_eq!(sip.volume, 0.5);
        assert!((0.9..1.0).contains(&sip.pitch), "{sip:?}");
    }
}

/// `Player.giveExperienceLevels`：升到 5 的倍数级，离上一声超过 100 刻才响，本人和旁人都收；
/// 音量按等级，30 级以上不再变大。加点数一路升上去也一样。
///
/// `Player.giveExperienceLevels`: reaching a multiple of five plays the level-up sound for
/// everyone unless one played within 100 ticks; the volume grows up to level 30. Points that
/// carry the player over such a level count too.
#[test]
fn every_fifth_level_plays_the_level_up_sound() {
    let mut stage = Stage::new();
    let player = stage.eater.id;
    let level_up = id("minecraft:entity.player.levelup");
    let give = |stage: &mut Stage, wait: usize, change: Change| {
        for _ in 0..wait {
            stage.server.tick();
        }
        stage.forget();
        change.on_player(stage.server.region(), player);
        stage.server.tick();
        let eater: Vec<_> = heard(&stage.eater)
            .into_iter()
            .filter(|h| h.sound == level_up)
            .collect();
        let witness: Vec<_> = heard(&stage.witness)
            .into_iter()
            .filter(|h| h.sound == level_up)
            .collect();
        assert_eq!(eater, witness);
        assert!(
            eater
                .iter()
                .all(|h| h.source == source(sounds::PLAYERS) && h.pitch == 1.0)
        );
        eater.iter().map(|h| h.volume).collect::<Vec<_>>()
    };

    assert_eq!(give(&mut stage, 120, Change::AddLevels(4)), [0.0; 0]);
    assert_eq!(
        give(&mut stage, 0, Change::AddLevels(1)),
        [5.0 / 30.0 * 0.75]
    );
    assert_eq!(
        give(&mut stage, 0, Change::AddLevels(5)),
        [0.0; 0],
        "too soon"
    );
    // 10 级再要 27 + 29 + … 点；1000 点越过 15、20，只响第一声。
    // 1000 points pass levels 15 and 20; only the first one sounds.
    assert_eq!(
        give(&mut stage, 101, Change::AddPoints(1000)),
        [15.0 / 30.0 * 0.75]
    );
    assert_eq!(give(&mut stage, 101, Change::SetLevel(34)), [0.0; 0]);
    assert_eq!(give(&mut stage, 0, Change::AddLevels(1)), [0.75]);
    assert_eq!(give(&mut stage, 101, Change::AddLevels(-5)), [0.0; 0]);
}

fn shoulder_parrot(silent: bool) -> Tag {
    let mut tag = vec![
        ("id".to_owned(), Tag::String("minecraft:parrot".to_owned())),
        ("Variant".to_owned(), Tag::Int(1)),
    ];
    if silent {
        tag.push(("Silent".to_owned(), Tag::Byte(1)));
    }
    Tag::Compound(tag)
}

/// `ServerPlayer.playShoulderEntityAmbientSound`：每刻 1/200 叫一声，附近有怪物就可能学它；
/// 本人和旁人都收。静音的鹦鹉不叫。
///
/// `ServerPlayer.playShoulderEntityAmbientSound`: one call in 200 ticks, possibly imitating a
/// nearby monster, heard by everyone. A silent parrot stays quiet.
#[test]
fn a_shoulder_parrot_calls_and_imitates_nearby_monsters() {
    let mut stage = Stage::new();
    let at = stage.player().position();
    let zombie = Entity::by_mob_type(MobType::Zombie, Vec3::new(at.x + 6.0, at.y, at.z));
    stage.server.region().entities.spawn(zombie);
    stage.player().random = JavaRandom::new(7);

    crate::player_shoulder::set_entity_on_shoulder(stage.player(), shoulder_parrot(true));
    for _ in 0..2000 {
        crate::player_shoulder::tick(stage.server.region());
    }
    stage.server.tick();
    assert_eq!(heard(&stage.eater), []);

    stage.player().shoulder.left = Some(shoulder_parrot(false));
    stage.forget();
    for _ in 0..6000 {
        crate::player_shoulder::tick(stage.server.region());
    }
    stage.server.tick();
    let parrot: Vec<_> = heard(&stage.eater)
        .into_iter()
        .filter(|h| h.source == source(sounds::PLAYERS))
        .collect();
    let witness: Vec<_> = heard(&stage.witness)
        .into_iter()
        .filter(|h| h.source == source(sounds::PLAYERS))
        .collect();
    assert_eq!(parrot, witness);
    // 期望 30 声，一半学僵尸。
    // Thirty expected, half of them imitating the zombie.
    let calls = parrot
        .iter()
        .filter(|h| h.sound == id("minecraft:entity.parrot.ambient") && h.volume == 1.0)
        .count();
    let imitations = parrot
        .iter()
        .filter(|h| h.sound == id("minecraft:entity.parrot.imitate.zombie") && h.volume == 0.7)
        .count();
    assert!((5..=30).contains(&calls), "{parrot:?}");
    assert!((5..=30).contains(&imitations), "{parrot:?}");
}

/// `Player.turtleHelmetTick`：头戴海龟壳、眼睛不在水里时每刻补满 200 刻水下呼吸（只有图标，
/// 没有粒子）；下水之后开始倒数，10 秒后没了。拿在手里不算。
///
/// `Player.turtleHelmetTick`: a worn turtle shell tops water breathing up to 200 ticks every tick
/// with the eyes above water (icon, no particles); under water it counts down and ends after ten
/// seconds. Holding the shell does nothing.
#[test]
fn a_turtle_shell_gives_ten_seconds_of_water_breathing() {
    let mut stage = Stage::new();
    let hand = stage.player().inventory.hand_slot(Hand::Main);
    stage.player().inventory.slots[hand] = ItemStack::new(items::TURTLE_HELMET, 1);
    stage.server.tick();
    assert!(!stage.player().effects.has(mob_effect::WATER_BREATHING));

    let shell = std::mem::replace(
        &mut stage.player().inventory.slots[hand],
        ItemStack::empty(),
    );
    stage.player().inventory.slots[5] = shell;
    for _ in 0..3 {
        stage.server.tick();
    }
    let effect = stage
        .player()
        .effects
        .get(mob_effect::WATER_BREATHING)
        .expect("water breathing");
    assert_eq!(effect.duration, 200);
    assert_eq!(effect.amplifier, 0);
    assert!(!effect.ambient && !effect.visible && effect.show_icon);

    let feet = BlockPos::containing(stage.player().position());
    for dx in -1..=1 {
        for dz in -1..=1 {
            for dy in 0..=2 {
                stage
                    .server
                    .set_block(feet.offset(dx, dy, dz), blocks::WATER);
            }
        }
    }
    for _ in 0..199 {
        stage.server.tick();
    }
    assert!(stage.player().effects.has(mob_effect::WATER_BREATHING));
    stage.server.tick();
    assert!(!stage.player().effects.has(mob_effect::WATER_BREATHING));
}
