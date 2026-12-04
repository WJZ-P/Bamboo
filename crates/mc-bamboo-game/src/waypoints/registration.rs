//! 跨维度登记与命令列表。 / Cross-level registrations and command listings.

use super::*;
use crate::command::{CommandWorld, source::Entity};
use mc_bamboo_blocks::entity::{
    EntityStore, KindState,
    mob::{Mob, MobType},
};
use mc_bamboo_protocol::text::Component;

#[derive(Clone, Debug)]
pub(super) enum Name {
    Player(String),
    Mob(MobType, Option<Tag>),
}

impl Name {
    pub(super) fn of(region: &Region, target: Entity) -> Option<Self> {
        match target {
            Entity::Player(id) => Some(Self::Player(region.players.get(&id)?.name.clone())),
            Entity::World(uid) => {
                let (_, mob) = mob_state(&region.entities, uid)?;
                Some(Self::Mob(mob.mob_type, mob.custom_name.clone()))
            }
        }
    }

    fn render(&self, scoreboard: &Scoreboard, uuid: Uuid) -> Component {
        match self {
            Self::Player(name) => {
                crate::player_death::player_display_name(scoreboard, name, *uuid.as_bytes())
            }
            Self::Mob(kind, custom) => {
                let name = custom.clone().map_or_else(
                    || Component::translate(kind.translation_key(), []),
                    Component::trusted,
                );
                let holder = uuid.to_string();
                scoreboard
                    .format_holder_name(&holder, name)
                    .with_entry("insertion", Tag::String(holder))
            }
        }
    }
}

/// 生物的持久 UUID 和私有状态。 / A mob's persistent UUID and private state.
fn mob_state(entities: &EntityStore, id: i32) -> Option<([u8; 16], &Mob)> {
    let row = entities.row_at(entities.row_of(id)?)?;
    match &row.state.kind {
        KindState::Mob(mob) => Some((row.public.uuid, mob)),
        _ => None,
    }
}

#[derive(Clone, Debug)]
pub(super) struct Label {
    uuid: Uuid,
    name: Name,
    color: Option<i32>,
}

#[derive(Clone, Debug)]
pub(super) struct Foreign {
    pub(super) snapshot: Beacon,
    name: Name,
    color: Option<i32>,
    pub(super) order: u64,
    attached: bool,
}

impl Foreign {
    pub(super) fn matches_live_icon(&self, beacon: &Beacon) -> bool {
        self.attached && self.snapshot.uuid == beacon.uuid && self.snapshot.icon == beacon.icon
    }

    pub(super) fn beacon<'a>(&'a self, current: Option<&'a Beacon>) -> &'a Beacon {
        current
            .filter(|b| self.attached && b.uuid == self.snapshot.uuid)
            .unwrap_or(&self.snapshot)
    }
}

impl WaypointBoard {
    pub(super) fn foreign(&self, dim: DimId, id: i32) -> Option<&Foreign> {
        self.foreign.as_deref()?.get(&(id, dim))
    }

    fn native(&self, id: i32) -> Option<&Beacon> {
        self.entries.get(self.find(id).ok()?)?.beacon.as_ref()
    }

    pub(super) fn take_foreign(&mut self, dim: DimId, id: i32) -> Option<Foreign> {
        self.foreign(dim, id)?;
        let rows = Arc::make_mut(self.foreign.as_mut()?);
        let previous = rows.remove(&(id, dim));
        if rows.is_empty() {
            self.foreign = None;
        }
        self.sizes[dim.index()] -= 1;
        previous
    }

    pub(super) fn register_foreign(
        &mut self,
        dim: DimId,
        uid: i32,
        beacon: &Beacon,
        name: Name,
        color: Option<i32>,
    ) {
        self.take_foreign(dim, uid);
        let order = self.next_registration(dim);
        Arc::make_mut(self.foreign.get_or_insert_with(Arc::default)).insert(
            (uid, dim),
            Foreign {
                snapshot: beacon.clone(),
                name,
                color,
                order,
                attached: true,
            },
        );
    }

    pub(super) fn detach(&mut self, id: i32, beacon: &Beacon) {
        let Some(rows) = &mut self.foreign else {
            return;
        };
        let range = (id, DimId::Overworld)..=(id, DimId::End);
        if rows.range(range.clone()).any(|(_, r)| r.attached) {
            for (_, row) in Arc::make_mut(rows).range_mut(range) {
                if row.attached && row.snapshot.uuid == beacon.uuid {
                    row.snapshot = beacon.clone();
                    row.attached = false;
                }
            }
        }
    }

    pub(super) fn refresh_labels(
        &mut self,
        id: i32,
        region: &Region,
        target: Entity,
        beacon: &Beacon,
        color: Option<i32>,
    ) {
        let Some(rows) = &mut self.foreign else {
            return;
        };
        let range = (id, DimId::Overworld)..=(id, DimId::End);
        if rows
            .range(range.clone())
            .any(|(_, r)| r.attached && r.snapshot.uuid == beacon.uuid)
        {
            for (_, row) in Arc::make_mut(rows).range_mut(range) {
                if row.attached && row.snapshot.uuid == beacon.uuid {
                    row.snapshot.icon = beacon.icon.clone();
                    row.color = color;
                    if let Some(name) = Name::of(region, target) {
                        row.name = name;
                    }
                }
            }
        }
    }

    pub(super) fn changed_mob_label(&self, entities: &EntityStore, id: i32) -> Option<Box<Label>> {
        let rows = self.foreign.as_deref()?;
        let (uuid, mob) = mob_state(entities, id)?;
        let uuid = Uuid::from_bytes(uuid);
        let row = rows
            .range((id, DimId::Overworld)..=(id, DimId::End))
            .map(|(_, r)| r)
            .find(|r| r.attached && r.snapshot.uuid == uuid)?;
        let color = mob_icon(mob).color;
        if matches!(&row.name, Name::Mob(kind, name) if *kind == mob.mob_type && *name == mob.custom_name)
            && row.color == color
        {
            return None;
        }
        Some(Box::new(Label {
            uuid,
            color,
            name: Name::Mob(mob.mob_type, mob.custom_name.clone()),
        }))
    }

    pub(super) fn apply_label(&mut self, id: i32, label: Label) {
        if let Some(rows) = self.foreign.as_mut() {
            for (_, row) in Arc::make_mut(rows).range_mut((id, DimId::Overworld)..=(id, DimId::End))
            {
                if row.attached && row.snapshot.uuid == label.uuid {
                    row.name.clone_from(&label.name);
                    row.color = label.color;
                }
            }
        }
    }

    /// 仅列出时借用还在其他维度的已登记实体。 / Borrow live foreign entities for a listing.
    pub(crate) fn has_listed_mob(&self, dim: DimId, region: &Region) -> bool {
        self.foreign.as_deref().is_some_and(|rows| {
            rows.iter().any(|(&(id, level), row)| {
                level == dim && row.attached && region.entities.public_at(id).is_some()
            })
        })
    }
}

/// 命令反馈中的发射方。 / A transmitter displayed in command feedback.
pub(crate) struct Listing {
    id: i32,
    /// 命令反馈中的实体名。 / Entity name in command feedback.
    pub(crate) name: Component,
    /// 发射方的原始坐标。 / Unscaled transmitter position.
    pub(crate) position: Vec3,
    /// 玩家指定的颜色。 / Explicit icon colour.
    pub(crate) color: Option<i32>,
}

/// 返回本维度成员，按官方集合遍历顺序排序。 / List level members in set iteration order.
pub(crate) fn transmitters(
    world: &mut CommandWorld<'_>,
    board: &WaypointBoard,
    scoreboard: &Scoreboard,
) -> Vec<Listing> {
    let dim = world.dim;
    let mut list = Vec::new();
    for p in world.players.values().filter(|p| p.dim == dim) {
        if p.waypoints.ranges.map_or_else(
            || {
                let (tx, rx) = player_ranges(p);
                tx.value > 0.0 && rx.value > 0.0
            },
            |_| p.waypoints.registered,
        ) {
            list.push(Listing {
                id: p.id.0,
                position: p.position(),
                color: p.waypoints.icon.color,
                name: crate::player_death::player_display_name(
                    scoreboard,
                    &p.name,
                    *p.uuid.as_bytes(),
                ),
            });
        }
    }
    for (&id, registered) in &world.mob_waypoints {
        if registered.beacon.transmitting
            && let Some(row) = world.entities.public_at(id)
            && !row.removed
            && let Some(name) = Name::of(world, Entity::World(id))
        {
            list.push(Listing {
                id,
                position: row.position,
                color: mob_state(&world.entities, id).and_then(|(_, m)| mob_icon(m).color),
                name: name.render(scoreboard, registered.beacon.uuid),
            });
        }
    }
    if let Some(rows) = &board.foreign {
        let native: std::collections::BTreeSet<_> = list.iter().map(|e| e.id).collect();
        for (&(id, level), row) in rows.iter() {
            if level != dim || native.contains(&id) {
                continue;
            }
            let beacon = row.beacon(board.native(id));
            let live = row
                .attached
                .then(|| match &row.name {
                    Name::Player(_) => {
                        let target = PlayerId(id);
                        let p = world
                            .region_of(Entity::Player(target))
                            .players
                            .get(&target)?;
                        (p.uuid == beacon.uuid).then(|| {
                            (
                                Name::Player(p.name.clone()),
                                p.position(),
                                p.waypoints.icon.color,
                            )
                        })
                    }
                    Name::Mob(..) => {
                        let owner = world.region_of(Entity::World(id));
                        let (uuid, mob) = mob_state(&owner.entities, id)?;
                        let public = owner.entities.public_at(id)?;
                        (uuid == *beacon.uuid.as_bytes() && !public.removed).then(|| {
                            (
                                Name::Mob(mob.mob_type, mob.custom_name.clone()),
                                public.position,
                                mob_icon(mob).color,
                            )
                        })
                    }
                })
                .flatten();
            let (name, position, color) =
                live.unwrap_or_else(|| (row.name.clone(), beacon.position, row.color));
            list.push(Listing {
                id,
                position,
                color,
                name: name.render(scoreboard, beacon.uuid),
            });
        }
    }
    let count = list.len();
    list.sort_by_cached_key(|entry| board.list_key(dim, entry.id, count));
    list
}

#[cfg(test)]
mod tests {
    use super::*;
    use mc_bamboo_blocks::entity::Entity as WorldEntity;

    #[test]
    fn detached_mob_keeps_its_last_name_colour_and_position() {
        let mut region = Region::new(2, 20, false);
        let id = region.entities.spawn(WorldEntity::cow(Vec3::default()));
        let target = Entity::World(id);
        let mut source =
            mob_beacon(&region.entities, id, region.dim, &region.global.scoreboard).unwrap();
        source.foreign = true;
        let mut board = WaypointBoard::default();
        let dim = DimId::Nether;
        board.register_foreign(
            dim,
            id,
            &source.beacon,
            Name::of(&region, target).unwrap(),
            None,
        );
        region.mob_waypoints.insert(id, source);
        region.global.waypoints = Arc::new(board.clone());
        let end = Vec3::new(12.0, 3.0, -4.0);
        region.entities.with_mut(id, |entity| {
            entity.position = end;
            let mob = entity.kind.mob_mut().unwrap();
            mob.custom_name = Some(Tag::String("Birch".into()));
            let icon = Icon {
                style: None,
                color: Some(0x8090a0),
            };
            mob.passthrough
                .push(("locator_bar_icon".into(), icon.save().unwrap()));
        });
        let mut reports = Vec::new();
        tick(&mut region, &mut reports);
        board.apply(reports, 1);
        region.global.waypoints = Arc::new(board.clone());
        region.entities.remove(id);
        let mut reports = Vec::new();
        tick(&mut region, &mut reports);
        board.apply(reports, 2);
        board.purge(2 + TOMBSTONE_TICKS);
        let row = board.foreign(dim, id).unwrap();
        assert!(!row.attached);
        assert_eq!(row.snapshot.position, end);
        assert_eq!(row.color, Some(0x8090a0));
        assert!(
            matches!(&row.name, Name::Mob(MobType::Cow, Some(Tag::String(name))) if name == "Birch")
        );
    }
}
