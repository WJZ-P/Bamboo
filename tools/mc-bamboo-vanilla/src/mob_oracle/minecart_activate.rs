//! 矿车压过通电激活铁轨的对拍：TNT 矿车 `primeFuse(null)`（`TNT_EXPLODES` 门控、引信 80、
//! 实体事件 70、`TNT_PRIMED`），已点燃的不再点；普通矿车甩下乘客，乘客从自己发
//! `ENTITY_DISMOUNT`。官方侧场景见 `MobOracle.playMinecartActivate`；两侧只滤掉矿车移动的 STEP。
//!
//! Oracle replays for carts crossing a powered activator rail: a TNT cart runs
//! `primeFuse(null)` (gated by `TNT_EXPLODES`, fuse 80, entity event 70, `TNT_PRIMED`) unless
//! already lit; a rideable cart ejects its passenger, who posts `ENTITY_DISMOUNT`. The
//! reference scene is `MobOracle.playMinecartActivate`; both sides drop only cart STEP events.

use super::*;

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct MinecartActivateCase {
    name: String,
    /// `刻:事件:来源@x,y,z`。 / `tick:event:source@x,y,z`.
    events: Vec<String>,
    /// `刻:声音:音源@x,y,z:音量:音高`。 / `tick:sound:source@x,y,z:volume:pitch`.
    sounds: Vec<String>,
    /// `刻:实体:事件`。 / `tick:entity:event`.
    entity_events: Vec<String>,
    /// 每刻之后的引信，非 TNT 矿车是 -1。 / The fuse after each tick; -1 for other carts.
    fuses: Vec<i32>,
    riding: bool,
}

impl Report {
    /// 矿车从激活铁轨前一格半出发，跑 8 刻。
    ///
    /// The cart starts a block and a half before the activator rail and runs for 8 ticks.
    pub(super) fn replay_minecart_activate(&mut self, case: &MinecartActivateCase) {
        use mc_bamboo_blocks::{
            BlockTicks, Effect, World,
            entity::{Entity, EntityKind, minecart::MinecartKind, mob::MobType},
            state::{POWERED, RAIL_SHAPE, RAIL_SHAPE_STRAIGHT, RailShape},
        };
        use mc_bamboo_data::blocks;

        self.cases += 1;
        let name = case.name.as_str();
        let tnt = name.contains("_tnt");
        let mut level = super::arrow_deflect::projectile_level(1 << 24);
        level.rules.tnt_explodes = !name.ends_with("_rule_off");
        for z in -4..=6 {
            let rail = if z == 0 {
                BlockState(blocks::ACTIVATOR_RAIL)
                    .with(RAIL_SHAPE_STRAIGHT, RailShape::NorthSouth)
                    .with(POWERED, true)
            } else {
                BlockState(blocks::RAIL).with(RAIL_SHAPE, RailShape::NorthSouth)
            };
            level.blocks.insert(BlockPos::new(0, 64, z), rail);
            for x in -2..=2 {
                level
                    .blocks
                    .insert(BlockPos::new(x, 63, z), BlockState(blocks::STONE));
            }
        }
        let mut ticks = BlockTicks::default();
        ticks.set_time(1000);
        let start = Vec3::new(0.5, 64.0625, -1.5);
        let (cart, pig) = {
            let mut world = World::new(&mut level, &mut ticks);
            let kind = if tnt {
                MinecartKind::Tnt
            } else {
                MinecartKind::Rideable
            };
            let mut entity = Entity::minecart(kind, start);
            entity.delta = Vec3::new(0.0, 0.0, 0.3);
            if name.ends_with("_lit")
                && let EntityKind::Minecart(data) = &mut entity.kind
            {
                data.fuse = 80;
            }
            let cart = world.spawn_entity(entity);
            let pig = name.ends_with("_pig").then(|| {
                let pig = world.spawn_entity(Entity::by_mob_type(MobType::Pig, start));
                world.with_entity_mut(pig, &mut |e| {
                    if let Some(state) = e.kind.mob_mut() {
                        state.no_ai = true;
                        state.silent = true;
                    }
                });
                world.start_riding(pig, cart);
                pig
            });
            let _ = world.drain_effects();
            (cart, pig)
        };

        level.game_event_listeners.observed = Some(Vec::new());
        let label = |uid: Option<i32>| match uid {
            None => "none",
            Some(uid) if uid == cart => "cart",
            Some(uid) if Some(uid) == pig => "pig",
            Some(_) => "other",
        };
        let mut events = Vec::new();
        let mut sounds = Vec::new();
        let mut entity_events = Vec::new();
        let mut fuses = Vec::new();
        for tick in 1..=8 {
            ticks.set_time(1000 + tick);
            let effects = {
                let mut world = World::new(&mut level, &mut ticks);
                world.tick_entities();
                world.drain_effects()
            };
            for effect in effects {
                match effect {
                    Effect::EntityEvent { entity, event } => {
                        entity_events.push(format!("{tick}:{}:{event}", label(Some(entity))));
                    }
                    Effect::Sound {
                        sound,
                        source,
                        x,
                        y,
                        z,
                        volume,
                        pitch,
                        ..
                    } => sounds.push(format!(
                        "{tick}:{sound}:{}@{},{},{}:{}:{}",
                        source.id(),
                        egg::SpawnEggDataCase::java_double(x),
                        egg::SpawnEggDataCase::java_double(y),
                        egg::SpawnEggDataCase::java_double(z),
                        egg::SpawnEggDataCase::java_double(f64::from(volume)),
                        egg::SpawnEggDataCase::java_double(f64::from(pitch)),
                    )),
                    _ => {}
                }
            }
            for (event, at, context) in level
                .game_event_listeners
                .observed
                .as_mut()
                .map(std::mem::take)
                .unwrap_or_default()
            {
                // 矿车 `getMovementEmission()` 是 EVENTS，官方在 `Entity.move` 里发 STEP；Bamboo 的
                // 矿车没有这一段（范围外），两侧都滤掉 STEP。
                // Carts emit STEP from `Entity.move` in vanilla (movement emission EVENTS); Bamboo
                // carts do not (out of scope), so both sides drop STEP.
                if event == mc_bamboo_blocks::game_event::GameEvent::Step {
                    continue;
                }
                events.push(format!(
                    "{tick}:{}:{}@{},{},{}",
                    event.full_name(),
                    label(context.source_entity),
                    egg::SpawnEggDataCase::java_double(at.x),
                    egg::SpawnEggDataCase::java_double(at.y),
                    egg::SpawnEggDataCase::java_double(at.z),
                ));
            }
            fuses.push(
                level
                    .entities
                    .get(cart)
                    .and_then(|e| match &e.kind {
                        EntityKind::Minecart(data) if tnt => Some(data.fuse),
                        _ => None,
                    })
                    .unwrap_or(-1),
            );
        }
        let riding = pig.is_some_and(|pig| {
            level
                .entities
                .get(pig)
                .is_some_and(|e| e.vehicle == Some(cart))
        });
        for (field, official, bamboo) in [
            ("events", &case.events, &events),
            ("sounds", &case.sounds, &sounds),
            ("entityEvents", &case.entity_events, &entity_events),
        ] {
            self.steps += 1;
            if official != bamboo {
                self.mismatch(format!(
                    "{name} {field}: official {official:?}, bamboo {bamboo:?}"
                ));
            }
        }
        self.steps += 1;
        if fuses != case.fuses {
            self.mismatch(format!(
                "{name} fuses: official {:?}, bamboo {fuses:?}",
                case.fuses
            ));
        }
        self.steps += 1;
        if riding != case.riding {
            self.mismatch(format!(
                "{name} riding: official {}, bamboo {riding}",
                case.riding
            ));
        }
    }
}
