//! 画、展示框、拴绳结和坐垫：挨打、挨炸、被推之前都问 29，拒绝了就原样留着。
//! Paintings, frames, knots and cushions: a hit, a blast or a push asks event 29 first, and a
//! refusal leaves them as they were.

use super::super::tests::{Client, Harness};
use super::*;
use bamboo_plugin::{Api, Event, EventData, Plugin, Registrar, Status, abi};
use mc_bamboo_blocks::entity::{
    Entity, EntityKind, KindPublic,
    arrow::{ArrowShot, Pickup},
};
use mc_bamboo_core::{BlockPos, Direction, Vec3};
use mc_bamboo_data::{blocks, items, registries::entity_type};
use mc_bamboo_protocol::{
    item::ItemStack,
    packet::play::{GameMode, PlayerActionKind},
};
use std::sync::{Mutex, MutexGuard, PoisonError};

/// 哪些不让过。 / What is refused.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Rule {
    Open,
    /// 只拒绝伤害，推动放行。 / Damage is refused, pushes pass.
    NoDamage,
    Closed,
}

#[derive(Clone, Copy, Debug)]
enum Seen {
    /// 最后是打它用的物品。 / Last comes the item it was hit with.
    Hurt(abi::EntityHurt, abi::DamageInfo, Result<i32, Status>),
    Frame,
}

static RULE: Mutex<Rule> = Mutex::new(Rule::Open);
static SEEN: Mutex<Vec<Seen>> = Mutex::new(Vec::new());
static TURN: Mutex<()> = Mutex::new(());

const ATTACHED: [i32; 4] = [
    entity_type::PAINTING,
    entity_type::ITEM_FRAME,
    entity_type::LEASH_KNOT,
    entity_type::CUSHION,
];

struct Curator(Api);

impl Plugin for Curator {
    fn on_load(reg: &Registrar) -> Result<Self, Status> {
        for kind in [abi::ENTITY_HURT, abi::PLAYER_ITEM_FRAME_CHANGE] {
            reg.event(kind, abi::NORMAL, false, 0)?;
        }
        Ok(Self(reg.api()))
    }
    fn on_enable(&self) -> Status {
        Status::OK
    }
    fn on_disable(&self) -> Status {
        Status::OK
    }
    fn on_event(&self, event: &mut Event<'_>, _: u64) -> Result<(), Status> {
        let seen = match event.data {
            EventData::EntityHurt(e) if ATTACHED.contains(&e.subject.entity_type) => {
                event.set_cancelled(match *RULE.lock().unwrap() {
                    Rule::Open => false,
                    Rule::NoDamage => e.damage_type >= 0,
                    Rule::Closed => true,
                });
                let weapon = self.0.event_weapon().and_then(|item| item.info(self.0));
                Seen::Hurt(e, self.0.damage_source()?, weapon.map(|item| item.id))
            }
            EventData::PlayerItemFrameChange(_) => Seen::Frame,
            _ => return Ok(()),
        };
        SEEN.lock().unwrap().push(seen);
        Ok(())
    }
}
bamboo_plugin::export_plugin!(Curator, static_when = test);

#[derive(Clone, Copy, Debug, PartialEq)]
enum Piece {
    Painting,
    /// 空的展示框。 / An empty frame.
    Frame,
    /// 框里有东西。 / A frame holding something.
    Framed,
    Knot,
    Cushion,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Way {
    Punch,
    Stab,
    Arrow,
    /// 爱丽丝点的 TNT。 / A TNT lit by Alice.
    Blast,
}

struct Gallery {
    h: Harness,
    alice: Client,
    /// 爱丽丝脚下。 / Alice's feet.
    at: Vec3,
    _turn: MutexGuard<'static, ()>,
}

impl Gallery {
    fn new(threads: usize) -> Self {
        let turn = TURN.lock().unwrap_or_else(PoisonError::into_inner);
        let mut h = Harness::new_islands(2, threads);
        super::install_fixture(&mut h, bamboo_plugin_v1);
        let alice = h.join_and_settle("Alice");
        for _ in 0..21 {
            h.tick();
        }
        let at = h.player(&alice).position();
        let cell = BlockPos::containing(at);
        // 东边三格外一堵黑曜石墙，脚下铺一层。 / An obsidian wall three blocks east, and a floor.
        for z in -2..=2 {
            for y in 0..=3 {
                h.set_block(cell.offset(3, y, z), blocks::OBSIDIAN);
            }
            for x in -1..=3 {
                h.set_block(cell.offset(x, -1, z), blocks::OBSIDIAN);
            }
        }
        Self {
            h,
            alice,
            at,
            _turn: turn,
        }
    }

    fn region(&mut self) -> &mut crate::region::Region {
        self.h.player_region(&self.alice)
    }

    fn hang(&mut self, piece: Piece) -> i32 {
        let pos = BlockPos::containing(self.at).offset(2, 1, 0);
        // 拴绳结要有栅栏才留得住，这种炸不坏。 / A knot needs its fence; this one stands the blast.
        let post = if piece == Piece::Knot {
            blocks::NETHER_BRICK_FENCE
        } else {
            blocks::AIR
        };
        self.h.set_block(pos, post);
        let entity = match piece {
            Piece::Painting => Entity::painting(
                pos,
                Direction::West,
                mc_bamboo_data::painting::DEFAULT_VARIANT,
            ),
            Piece::Frame | Piece::Framed => {
                let mut frame = Entity::item_frame(pos, Direction::West, false);
                if piece == Piece::Framed
                    && let EntityKind::ItemFrame(f) = &mut frame.kind
                {
                    f.item = ItemStack::new(items::DIAMOND, 1);
                }
                frame
            }
            Piece::Knot => Entity::leash_knot(pos),
            Piece::Cushion => Entity::cushion(
                Vec3::new(f64::from(pos.x) + 0.5, self.at.y, f64::from(pos.z) + 0.5),
                4,
            ),
        };
        self.region().entities.spawn(entity)
    }

    /// 爱丽丝满血、满充能、拿着 `held`，眼睛离 `target` 的中心两格（长矛的最近距离；拴绳结要让
    /// 栅栏也在两格外），看着它。
    /// Alice at full health and charge, holding `held`, her eyes two blocks from the centre of
    /// `target` (the nearest a spear reaches; a knot's fence has to be past that too) and
    /// looking at it.
    fn aim(&mut self, held: i32, target: i32) -> (Vec3, Vec3) {
        let id = self.alice.id;
        let at = self.at;
        let region = self.region();
        let public = region.entities.public_at(target).unwrap();
        let bounds = public.bounding_box();
        let knot = matches!(public.kind, KindPublic::LeashKnot { .. });
        let apart: f64 = if knot { 2.15 } else { 2.0 };
        let centre = Vec3::new(
            f64::midpoint(bounds.min_x, bounds.max_x),
            f64::midpoint(bounds.min_y, bounds.max_y),
            f64::midpoint(bounds.min_z, bounds.max_z),
        );
        let drop = at.y + 1.62 - centre.y;
        let feet = Vec3::new(
            centre.x - (apart * apart - drop * drop).sqrt(),
            at.y,
            centre.z,
        );
        let player = region.players.get_mut(&id).unwrap();
        player.set_position(&mut region.player_grid, feet);
        player.game_mode = GameMode::Survival;
        player.on_ground = true;
        player.health.health = 20.0;
        let slot = player.inventory.hand_slot(mc_bamboo_core::Hand::Main);
        player.inventory.slots[slot] = if held == items::AIR {
            ItemStack::empty()
        } else {
            ItemStack::new(held, 1)
        };
        player.last_main_hand_item = player.inventory.slots[slot].clone();
        crate::player_attributes::rebuild_player(player, false);
        player.attack_strength_ticker = 100;
        let eye = feet.add(Vec3::new(0.0, 1.62, 0.0));
        let look = centre.subtract(eye);
        player.yaw = (-look.x).atan2(look.z).to_degrees() as f32;
        player.pitch = (-look.y).atan2(look.x.hypot(look.z)).to_degrees() as f32;
        SEEN.lock().unwrap().clear();
        (eye, look)
    }

    /// 用 `way` 打 `target`，返回插件看到的。 / Hit `target`; returns what the plugin saw.
    fn hit(&mut self, way: Way, target: i32) -> Vec<Seen> {
        let held = if way == Way::Stab {
            items::IRON_SPEAR
        } else {
            items::AIR
        };
        let (eye, look) = self.aim(held, target);
        let (alice, uuid) = (self.alice.id, *self.alice.uuid.as_bytes());
        match way {
            Way::Punch => self
                .h
                .request(&self.alice, PlayRequest::Attack { entity_id: target }),
            Way::Stab => self.h.request(
                &self.alice,
                PlayRequest::PlayerAction {
                    action: PlayerActionKind::Stab,
                    pos: BlockPos::new(0, 0, 0),
                    face: Direction::Down,
                    sequence: 0,
                },
            ),
            Way::Arrow => {
                let (mut level, ticks) = self.region().block_level();
                mc_bamboo_blocks::World::new(&mut level, ticks).spawn_arrow_shot(ArrowShot {
                    position: eye,
                    direction: look,
                    power: 3.0,
                    uncertainty: 0.0,
                    source_movement: None,
                    owner: Some(alice.0),
                    owner_uuid: Some(uuid),
                    ammo: ItemStack::new(items::ARROW, 1),
                    weapon: None,
                    critical: false,
                    pickup: Pickup::Disallowed,
                });
            }
            Way::Blast => {
                let centre = eye.add(look.scale(0.6));
                let (mut level, ticks) = self.region().block_level();
                let mut world = mc_bamboo_blocks::World::new(&mut level, ticks);
                let tnt = world.spawn_entity(Entity::primed_tnt(centre, 0.0));
                let source = Box::new(world.entity(tnt).unwrap().split().public);
                world.explode_tnt(centre, 1.5, source, Some(alice.0));
                world.remove_entity(tnt);
            }
        }
        for _ in 0..10 {
            self.h.tick();
            if !SEEN.lock().unwrap().is_empty() {
                break;
            }
        }
        std::mem::take(&mut *SEEN.lock().unwrap())
    }

    /// 还在的话是真；展示框另给里面还有没有东西。
    /// Whether it is still there, and for a frame whether it still holds its item.
    fn left(&mut self, uid: i32) -> (bool, bool) {
        let Some(public) = self.region().entities.public_at(uid) else {
            return (false, false);
        };
        let holds = matches!(&public.kind, KindPublic::ItemFrame(f) if !f.item.is_empty());
        (!public.removed, holds)
    }

    fn clear(&mut self) {
        let region = self.region();
        for uid in region.entities.ids() {
            region.entities.remove(uid);
        }
    }
}

/// 左键、长矛、箭和爆炸，打画、空框、有东西的框、拴绳结和坐垫：放行时照旧打掉，拒绝了一样都不
/// 少。爆炸和长矛没打动还会推一把，那是 `damage_type` 为 -1 的另一次，造成者照样填。
///
/// Punch, spear, arrow and blast against a painting, an empty and a filled frame, a knot and a
/// cushion: allowed hits break them as before, refused ones change nothing. A blast or a spear
/// that does no damage still pushes, asked a second time with `damage_type` -1 and the same
/// attacker.
#[test]
fn attached_entities_can_be_protected_from_hits_blasts_and_pushes() {
    for threads in [0, 2] {
        let mut gallery = Gallery::new(threads);
        let (high, low) = gallery.alice.uuid.as_u64_pair();
        let alice = crate::plugin::handle(gallery.alice.id);
        for piece in [
            Piece::Painting,
            Piece::Frame,
            Piece::Framed,
            Piece::Knot,
            Piece::Cushion,
        ] {
            for way in [Way::Punch, Way::Stab, Way::Arrow, Way::Blast] {
                for rule in [Rule::Closed, Rule::NoDamage, Rule::Open] {
                    let case = format!("threads {threads}, {piece:?}, {way:?}, {rule:?}");
                    *RULE.lock().unwrap() = rule;
                    let uid = gallery.hang(piece);
                    let public = gallery.region().entities.public_at(uid).unwrap();
                    let (kind, there) = (public.kind.entity_type(), public.position);
                    let seen = gallery.hit(way, uid);
                    let hurts: Vec<_> = seen
                        .iter()
                        .filter_map(|seen| match seen {
                            Seen::Hurt(e, info, weapon) => Some((*e, *info, *weapon)),
                            Seen::Frame => None,
                        })
                        .collect();
                    let pushes = matches!(way, Way::Stab | Way::Blast);
                    let expected = if rule != Rule::Open && pushes { 2 } else { 1 };
                    assert_eq!(hurts.len(), expected, "{case}: {seen:?}");
                    for (index, (e, info, weapon)) in hurts.iter().enumerate() {
                        let held = match way {
                            Way::Stab => Ok(items::IRON_SPEAR),
                            _ => Err(Status::NOT_FOUND),
                        };
                        assert_eq!(*weapon, held, "{case}");
                        assert_eq!(e.subject.entity, crate::plugin::handle(PlayerId(uid)));
                        assert_eq!(e.subject.entity_type, kind, "{case}");
                        let location = e.subject.location;
                        assert_eq!(
                            (location.x, location.y, location.z),
                            (there.x, there.y, there.z),
                            "{case}"
                        );
                        assert_eq!((e.player, e.attacker), (alice, alice), "{case}: {e:?}");
                        assert_eq!(e.attacker_uuid, abi::Uuid { high, low }, "{case}: {e:?}");
                        let name = match (index, way) {
                            (1, _) => None,
                            (_, Way::Punch | Way::Stab) => Some("minecraft:player_attack"),
                            (_, Way::Arrow) => Some("minecraft:arrow"),
                            (_, Way::Blast) => Some("minecraft:player_explosion"),
                        };
                        let damage =
                            name.map_or(-1, |n| mc_bamboo_data::damage_type_id(n).unwrap());
                        assert_eq!(
                            (e.damage_type, info.damage_type),
                            (damage, damage),
                            "{case}"
                        );
                        assert_eq!(
                            e.amount > 0.0,
                            damage >= 0 && !matches!(way, Way::Punch | Way::Stab),
                            "{case}: {e:?}"
                        );
                        assert_eq!((info.attacker, info.attacker_is_player), (alice, 1));
                        assert_eq!(info.editable, 0, "{case}");
                        let thrown = matches!(way, Way::Arrow | Way::Blast);
                        assert_eq!(info.direct != alice, thrown, "{case}: {info:?}");
                    }
                    let left = gallery.left(uid);
                    let framed = piece == Piece::Framed;
                    let expected = match rule {
                        Rule::Closed => (true, framed),
                        // 推得动的都掉了。 / A push takes them down.
                        Rule::NoDamage => (!pushes, framed && !pushes),
                        // 除了爆炸，第一下只打掉框里的东西。 / All but a blast pop the item first.
                        Rule::Open => (framed && way != Way::Blast, false),
                    };
                    assert_eq!(left, expected, "{case}: {seen:?}");
                    // 框里的东西被打掉另有 150，排在 29 后面，29 拒绝了就不再问。
                    // Popping the item also asks event 150, after 29 and only when 29 allows it.
                    let popped = framed && rule == Rule::Open && way != Way::Blast;
                    assert_eq!(
                        matches!(seen.last(), Some(Seen::Frame)),
                        popped,
                        "{case}: {seen:?}"
                    );
                    gallery.clear();
                }
            }
        }
        gallery.h.shut_down();
    }
}
