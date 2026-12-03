//! 跨维度登记与命令列表。 / Cross-level registrations and command listings.

use super::*;
use crate::command::{
    CommandWorld,
    source::{self, Entity},
};
use mc_bamboo_protocol::text::Component;

#[derive(Clone, Debug)]
pub(super) enum Name {
    Player(String),
    Mob(Component),
}

impl Name {
    pub(super) fn of(region: &Region, target: Entity) -> Option<Self> {
        match target {
            Entity::Player(id) => Some(Self::Player(region.players.get(&id)?.name.clone())),
            Entity::World(_) => source::display_name(region, target).map(Self::Mob),
        }
    }

    fn render(&self, scoreboard: &Scoreboard, uuid: Uuid) -> Component {
        match self {
            Self::Player(name) => {
                crate::player_death::player_display_name(scoreboard, name, *uuid.as_bytes())
            }
            Self::Mob(name) => {
                let holder = uuid.to_string();
                scoreboard
                    .format_holder_name(&holder, name.clone())
                    .with_entry("insertion", Tag::String(holder))
            }
        }
    }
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
                color: world
                    .entities
                    .row_of(id)
                    .and_then(|idx| world.entities.row_at(idx))
                    .and_then(|r| match &r.state.kind {
                        mc_bamboo_blocks::entity::KindState::Mob(mob) => mob_icon(mob).color,
                        _ => None,
                    }),
                name: name.render(scoreboard, registered.beacon.uuid),
            });
        }
    }
    if let Some(rows) = &board.foreign {
        for (&(id, _), row) in rows.iter().filter(|((_, level), _)| *level == dim) {
            let beacon = row.beacon(board.native(id));
            let target = match &row.name {
                Name::Player(_) => Entity::Player(PlayerId(id)),
                Name::Mob(_) => Entity::World(id),
            };
            let owner = world.region_of(target);
            let live = if row.attached {
                Name::of(owner, target)
            } else {
                None
            };
            let position = match (live.as_ref(), target) {
                (Some(_), Entity::Player(p)) => owner.players[&p].position(),
                (Some(_), Entity::World(id)) => owner
                    .entities
                    .public_at(id)
                    .map_or(beacon.position, |p| p.position),
                _ => beacon.position,
            };
            if !list.iter().any(|e| e.id == id) {
                list.push(Listing {
                    id,
                    position,
                    color: row.color,
                    name: live
                        .as_ref()
                        .unwrap_or(&row.name)
                        .render(scoreboard, beacon.uuid),
                });
            }
        }
    }
    let count = list.len();
    list.sort_by_key(|entry| board.list_key(dim, entry.id, count));
    list
}
