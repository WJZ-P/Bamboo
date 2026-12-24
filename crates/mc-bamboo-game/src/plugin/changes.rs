//! Per-island end-of-tick observations. No second entity pass without a subscription.
//! Same-tick writes coalesce. First sight, UUID reuse and arrival on a new island establish a baseline.
use super::*;
use mc_bamboo_blocks::entity::{KindPublic, hooks::Subject, mob::attributes::Attributes};
use mc_bamboo_core::Hand;
use mc_bamboo_protocol::item::ItemStack;
use std::collections::HashMap;

#[derive(Default, Clone, Copy)]
struct PlayerValues {
    health: f32,
    absorption: f32,
    air: i32,
    freeze: i32,
    burning: u8,
    level: i32,
    saturation: f32,
    exhaustion: f32,
    ground: u8,
}
#[derive(Default, Clone, Copy)]
struct MobValues {
    health: f32,
    air: i32,
    freeze: i32,
    burning: u8,
    ground: u8,
    aggression: u8,
    baby: u8,
    water: u8,
    arrows: i32,
    stingers: i32,
    flags: u32,
}
#[derive(Default)]
struct Sample<T> {
    seen: bool,
    initialized: bool,
    uuid: [u8; 16],
    values: T,
    slots: Vec<abi::Item>,
    attrs: Vec<(i32, f64, f64)>,
}
impl<T: Default> Sample<T> {
    fn update(&mut self, uuid: [u8; 16], now: T) -> Option<T> {
        let existing = self.initialized && self.uuid == uuid;
        self.initialized = true;
        self.seen = true;
        self.uuid = uuid;
        let old = std::mem::replace(&mut self.values, now);
        existing.then_some(old)
    }
    fn items(
        &mut self,
        now: &[abi::Item],
        emit: bool,
        mut changed: impl FnMut(i32, abi::Item, abi::Item),
    ) {
        const SLOTS: [i32; 8] = [
            abi::EQUIP_MAIN_HAND,
            abi::EQUIP_OFF_HAND,
            abi::EQUIP_FEET,
            abi::EQUIP_LEGS,
            abi::EQUIP_CHEST,
            abi::EQUIP_HEAD,
            abi::EQUIP_BODY,
            abi::EQUIP_SADDLE,
        ];
        if emit {
            for (idx, (&a, &b)) in self.slots.iter().zip(now).enumerate() {
                if (a.id, a.count) != (b.id, b.count) {
                    changed(SLOTS[idx], a, b)
                }
            }
        }
        self.slots.clear();
        self.slots.extend_from_slice(now);
    }
    fn attributes(
        &mut self,
        attrs: &Attributes,
        emit: bool,
        mut changed: impl FnMut(i32, f64, f64, f64, f64),
    ) {
        // Reuse the table in place on the normal path. If a supplier changes, match by
        // registry ID rather than reporting a value from an unrelated attribute.
        let same_layout = emit
            && self.attrs.len() == attrs.entries.len()
            && self
                .attrs
                .iter()
                .zip(&attrs.entries)
                .all(|(prev, a)| prev.0 == a.id);
        if same_layout {
            for (prev, a) in self.attrs.iter_mut().zip(&attrs.entries) {
                let now = a.value();
                if prev.1 != a.base || prev.2 != now {
                    changed(a.id, prev.1, a.base, prev.2, now);
                    *prev = (a.id, a.base, now);
                }
            }
            return;
        }
        let previous = if emit {
            std::mem::take(&mut self.attrs)
        } else {
            Vec::new()
        };
        self.attrs.clear();
        self.attrs.reserve(attrs.entries.len());
        for a in &attrs.entries {
            let now = a.value();
            if let Some(&(_, base, value)) = previous.iter().find(|v| v.0 == a.id)
                && (base != a.base || value != now)
            {
                changed(a.id, base, a.base, value, now);
            }
            self.attrs.push((a.id, a.base, now));
        }
    }
}
fn item(stack: &ItemStack) -> abi::Item {
    if stack.is_empty() {
        abi::Item::default()
    } else {
        abi::Item {
            id: stack.item,
            count: stack.count,
        }
    }
}
pub(super) struct Changes {
    players: Option<HashMap<i32, Sample<PlayerValues>>>,
    mobs: Option<HashMap<i32, Sample<MobValues>>>,
}
impl Changes {
    pub(super) fn new(hooks: &HookTable) -> Option<Box<Self>> {
        let players =
            (abi::PLAYER_HEALTH_CHANGE..=abi::PLAYER_ATTRIBUTE_CHANGE).any(|k| hooks.listens(k));
        let mobs =
            (abi::ENTITY_HEALTH_CHANGE..=abi::ENTITY_ATTRIBUTE_CHANGE).any(|k| hooks.listens(k));
        (players || mobs).then(|| {
            Box::new(Self {
                players: players.then(HashMap::new),
                mobs: mobs.then(HashMap::new),
            })
        })
    }
}

macro_rules! changes {
    ($hooks:expr, $old:expr, $now:expr, $dispatch:ident, $($field:ident => $kind:ident $event:ident),+ $(,)?) => {
        if let Some(old) = $old {
            $(if $hooks.contains(abi::$kind) && old.$field != $now.$field {
                $dispatch!($event, previous: old.$field, current: $now.$field);
            })+
        }
    }
}
pub(crate) fn observe(r: &mut Region) {
    let Some(local) = r.plugins.as_mut() else {
        return;
    };
    let Some(mut state) = local.changes.take() else {
        return;
    };
    let mask = r.extended_hooks;
    // 只在区域里听、这座岛又没碰到区域时，不用白看一遍；以后碰到了从头记起。
    // Skip the pass when listeners are bounded by regions this island does not touch; samples
    // start over once it does.
    let wanted = |kinds: std::ops::RangeInclusive<u16>| kinds.into_iter().any(|k| mask.contains(k));
    if !wanted(abi::PLAYER_HEALTH_CHANGE..=abi::PLAYER_ATTRIBUTE_CHANGE)
        && !wanted(abi::ENTITY_HEALTH_CHANGE..=abi::ENTITY_ATTRIBUTE_CHANGE)
    {
        state.players.iter_mut().for_each(HashMap::clear);
        state.mobs.iter_mut().for_each(HashMap::clear);
        local.changes = Some(state);
        return;
    }
    if let Some(players) = state.players.as_mut() {
        for p in r.players.values() {
            let sample = players.entry(p.id.0).or_default();
            let now = PlayerValues {
                health: p.health.health,
                absorption: p.health.absorption,
                air: p.environment.air_supply,
                freeze: p.environment.ticks_frozen,
                burning: crate::player_environment::is_on_fire(p).into(),
                level: p.experience.level,
                saturation: p.health.food.saturation,
                exhaustion: p.health.food.exhaustion,
                ground: p.on_ground.into(),
            };
            let old = sample.update(*p.uuid.as_bytes(), now);
            macro_rules! send {
                ($event:ident, $($field:ident: $value:expr),+) => {
                    player_events::dispatch_subject(local, local.bridge.now(), p, abi::$event {
                        header: header::<abi::$event>(),
                        player: handle(p.id),
                        $($field: $value),+
                    }, None)
                }
            }
            changes!(mask, old, now, send,
                health => PLAYER_HEALTH_CHANGE PlayerHealthChange,
                absorption => PLAYER_ABSORPTION_CHANGE PlayerAbsorptionChange,
                air => PLAYER_AIR_CHANGE PlayerAirChange,
                freeze => PLAYER_FREEZE_CHANGE PlayerFreezeChange,
                burning => PLAYER_BURNING_CHANGE PlayerBurningChange,
                level => PLAYER_LEVEL_CHANGE PlayerLevelChange,
                saturation => PLAYER_SATURATION_CHANGE PlayerSaturationChange,
                exhaustion => PLAYER_EXHAUSTION_CHANGE PlayerExhaustionChange,
                ground => PLAYER_GROUND_CHANGE PlayerGroundChange,
            );
            if mask.contains(abi::PLAYER_HAND_CHANGE) {
                let slots = [Hand::Main, Hand::Off].map(|h| item(p.inventory.held(h)));
                sample.items(&slots, old.is_some(), |slot, previous, current| {
                    send!(PlayerHandChange, slot: slot, previous: previous, current: current);
                });
            }
            if mask.contains(abi::PLAYER_ATTRIBUTE_CHANGE) {
                sample.attributes(
                    &p.attributes,
                    old.is_some(),
                    |id, old_base, base, previous, current| {
                        send!(PlayerAttributeChange, attribute: id, old_base: old_base,
                          base: base, previous: previous, current: current);
                    },
                );
            }
        }
        players.retain(|_, s| std::mem::take(&mut s.seen));
    }
    if let Some(mobs) = state.mobs.as_mut() {
        for row in r.entities.iter_public() {
            let KindPublic::Mob(m) = &row.kind else {
                continue;
            };
            if row.removed {
                continue;
            }
            let sample = mobs.entry(row.uid).or_default();
            let now = MobValues {
                health: m.health,
                air: m.air_supply,
                freeze: m.ticks_frozen,
                burning: m.on_fire.into(),
                ground: row.on_ground.into(),
                aggression: m.aggressive.into(),
                baby: m.baby.into(),
                water: m.in_water.into(),
                arrows: m.arrow_count,
                stingers: m.stinger_count,
                flags: combat::flags(m),
            };
            let old = sample.update(row.uuid, now);
            macro_rules! send {
                ($event:ident, $($field:ident: $value:expr),+) => {{
                    let subject = entity_events::subject(r.dim, Subject::published(row));
                    local.bridge.dispatch(&local.bridge, subject, abi::$event {
                        header: header::<abi::$event>(),
                        subject,
                        $($field: $value),+
                    })
                }}
            }
            changes!(mask, old, now, send,
                health => ENTITY_HEALTH_CHANGE EntityHealthChange,
                air => ENTITY_AIR_CHANGE EntityAirChange,
                freeze => ENTITY_FREEZE_CHANGE EntityFreezeChange,
                burning => ENTITY_BURNING_CHANGE EntityBurningChange,
                ground => ENTITY_GROUND_CHANGE EntityGroundChange,
                aggression => ENTITY_AGGRESSION_CHANGE EntityAggressionChange,
                baby => ENTITY_BABY_CHANGE EntityBabyChange,
                water => ENTITY_WATER_CHANGE EntityWaterChange,
                arrows => ENTITY_ARROW_COUNT_CHANGE EntityArrowCountChange,
                stingers => ENTITY_STINGER_COUNT_CHANGE EntityStingerCountChange,
                flags => ENTITY_FLAGS_CHANGE EntityFlagsChange,
            );
            if mask.contains(abi::ENTITY_EQUIPMENT_CHANGE) {
                let mut slots = [abi::Item::default(); 8];
                for (slot, stack) in &m.equipment {
                    slots[*slot as usize] = item(stack)
                }
                sample.items(&slots, old.is_some(), |slot, previous, current| {
                    send!(EntityEquipmentChange, slot: slot, previous: previous, current: current);
                });
            }
            if mask.contains(abi::ENTITY_ATTRIBUTE_CHANGE) {
                sample.attributes(
                    &m.attributes,
                    old.is_some(),
                    |id, old_base, base, previous, current| {
                        send!(EntityAttributeChange, attribute: id, old_base: old_base,
                          base: base, previous: previous, current: current);
                    },
                );
            }
        }
        mobs.retain(|_, s| std::mem::take(&mut s.seen));
    }
    local.changes = Some(state);
}
