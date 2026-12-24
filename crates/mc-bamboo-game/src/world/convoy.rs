//! 插件的 `teleport`：一个人（或实体）连同坐骑、牵着的东西一起走。请求记在岛上，主控刻尾收走；
//! 目的地没加载、两边哪座岛还没停放时整件等着，谁都不动。条件齐了、插件也都同意了，才在这一步里
//! 把全部成员搬过去。死了、下线、被拒绝、找不到能站的地方、等太久，整件取消。
//!
//! A plugin's `teleport`: somebody together with their mount and whatever they lead. The
//! island records the request and the master takes it at the tick tail. While the destination
//! is unloaded or either island is away the whole thing waits and nobody moves. Once
//! everything is ready and every plugin agrees, all of them move in one step. Death, leaving,
//! a refusal, no place to stand or too long a wait cancels it as a whole.

use std::collections::BTreeSet;

use super::{
    World,
    transits::{Departure, Landing},
};
use crate::{
    command::{self, select::Target},
    dimension_change::{self, DimensionTransition, TransitTarget},
    inbound::PlayerId,
    island::dim_of,
    region::Region,
    riding,
};
use mc_bamboo_blocks::{
    BlockState,
    entity::{EntityUid, FIRST_ENTITY_ID, hooks::RideReason, mob::leash},
};
use mc_bamboo_core::{Aabb, BlockPos, ChunkPos, DimId, Vec3};
use mc_bamboo_data::tags::block_tags;
use mc_bamboo_plugin::{RetireReason, Scheduled, abi};
use mc_bamboo_world::{
    director::{RegionId, TicketOp},
    ticket::TicketType,
};

/// 牵着的东西离这么近才一起走。 / Leashed ones come along within this distance.
const LEAD_REACH: f64 = 10.0;
/// 目的地票的半径，和传送门的一样。 / Destination ticket radius, as for portals.
const TICKET_RADIUS: i32 = 3;
/// `TELEPORT_SAFE` 往每个方向找几格。 / How far `TELEPORT_SAFE` looks in each direction.
const SAFE_REACH: i32 = 8;

/// 一棵骑乘树最多几个实体，和换维度时取树的上限一样。
/// Entities in one riding tree, the limit a dimension change takes out too.
const TREE_LIMIT: usize = 64;

/// 还没走成的一件。 / One that has not left yet.
#[derive(Clone, Debug)]
pub(crate) struct Convoy {
    pub(crate) who: Target,
    pub(crate) to: DimId,
    pub(crate) pos: Vec3,
    /// 落地后 `who` 的偏航和俯仰。 / Yaw and pitch of `who` on arrival.
    pub(crate) rotation: (f32, f32),
    pub(crate) flags: u32,
    pub(crate) receipt: Scheduled,
    pub(crate) since: u64,
}

/// 一起走的：每棵骑乘树的根（没有坐骑的玩家自己是一棵），和树里的玩家。
/// Everyone going: the root of each riding tree (a player on foot is one) and the players in
/// them.
#[derive(PartialEq)]
struct Party {
    roots: Vec<Target>,
    players: Vec<PlayerId>,
    entities: Vec<EntityUid>,
}

impl Party {
    fn of(r: &Region, convoy: &Convoy) -> Option<Self> {
        let mount = match convoy.who {
            Target::Player(id) => {
                r.players
                    .get(&id)
                    .filter(|p| !p.dead && p.health.health > 0.0)?
                    .riding
                    .vehicle
            }
            Target::World(uid) => r.entities.public_at(uid).filter(|e| !e.removed)?.vehicle,
        };
        let root = match mount {
            Some(mount) if convoy.flags & abi::TELEPORT_VEHICLE != 0 => {
                Target::World(riding::root_vehicle(r, mount))
            }
            _ => convoy.who,
        };
        let mut party = Self {
            roots: Vec::new(),
            players: Vec::new(),
            entities: Vec::new(),
        };
        party.add(r, root)?;
        if convoy.flags & abi::TELEPORT_LEASHED != 0 {
            let (Target::Player(PlayerId(holder)) | Target::World(holder)) = convoy.who;
            let at = position(r, convoy.who)?;
            for row in r.entities.iter_public() {
                if !row.removed
                    && leash::public_leash_holder(row) == Some(holder)
                    && row.position.distance_to_sqr(at) <= LEAD_REACH * LEAD_REACH
                {
                    party.add(r, Target::World(row.uid))?;
                }
            }
        }
        Some(party)
    }

    /// 树太大、一次搬不完时是 `None`。 / `None` for a tree too big to move at once.
    fn add(&mut self, r: &Region, root: Target) -> Option<()> {
        let uid = match root {
            Target::Player(id) => {
                self.players.push(id);
                self.roots.push(root);
                return Some(());
            }
            Target::World(uid) if self.entities.contains(&uid) => return Some(()),
            Target::World(uid) => uid,
        };
        self.roots.push(root);
        let tree = riding::riding_subtree(r, uid);
        if tree.len() > TREE_LIMIT {
            return None;
        }
        for uid in tree {
            self.entities.push(uid);
            self.players.extend(
                riding::passengers(r, uid)
                    .into_iter()
                    .filter(|&rider| rider < FIRST_ENTITY_ID)
                    .map(PlayerId),
            );
        }
        Some(())
    }

    /// 一个被牵着的骑在另一个被牵着的上面时，只留外面那棵。
    /// Keep only the outer tree when one leashed mob rides another.
    fn settle(mut self) -> Self {
        let mut seen = BTreeSet::new();
        self.players.retain(|id| seen.insert(id.0));
        self.entities.retain(|uid| seen.insert(*uid));
        self
    }
}

fn position(r: &Region, target: Target) -> Option<Vec3> {
    match target {
        Target::Player(id) => r.players.get(&id).map(|p| p.position()),
        Target::World(uid) => r.entities.public_at(uid).map(|e| e.position),
    }
}

/// 从近到远找第一个能站的格子，规则照 `/spreadplayers`：脚下是 `#entities_can_teleport_to`、
/// 不是液体，脚和头那两格是空气，外加身体放得下。
///
/// The nearest standable cell by the `/spreadplayers` rules: `#entities_can_teleport_to` and
/// no liquid below, air at the feet and head, and in addition room for the body.
fn safe_spot(r: &mut Region, near: Vec3, body: Aabb) -> Option<Vec3> {
    let origin = BlockPos::containing(near);
    let reach = -SAFE_REACH..=SAFE_REACH;
    let mut offsets: Vec<_> = reach
        .clone()
        .flat_map(|y| {
            let z = reach.clone();
            z.flat_map(move |z| (-SAFE_REACH..=SAFE_REACH).map(move |x| (x, y, z)))
        })
        .collect();
    offsets.sort_by_key(|&(x, y, z)| (x * x + y * y + z * z, y < 0, y, z, x));
    let (mut level, ticks) = r.block_level();
    let world = mc_bamboo_blocks::World::new(&mut level, ticks);
    offsets.into_iter().find_map(|(x, y, z)| {
        let feet = origin.offset(x, y, z);
        let floor: BlockState = world.block_state(feet.below());
        if floor.is_liquid()
            || !floor.is_tagged(block_tags::ENTITIES_CAN_TELEPORT_TO)
            || !world.block_state(feet).is_air()
            || !world.block_state(feet.above()).is_air()
        {
            return None;
        }
        let spot = if (x, z) == (0, 0) {
            Vec3::new(near.x, f64::from(feet.y), near.z)
        } else {
            Vec3::new(
                f64::from(feet.x) + 0.5,
                f64::from(feet.y),
                f64::from(feet.z) + 0.5,
            )
        };
        world
            .is_free_of_blocks(body.moved(spot.x, spot.y, spot.z))
            .then_some(spot)
    })
}

impl World {
    /// 收走停放着的岛上记下的 `teleport`；同一个对象再传一次时，前一件作废。
    /// Collect the `teleport` requests of parked islands; a newer one for the same body voids
    /// the older.
    pub(in crate::world) fn collect_convoys(&mut self) {
        let since = self.master.director_tick;
        let mut fresh = Vec::new();
        for island in self.islands.parked_mut() {
            if let Some(local) = &mut island.region.plugins {
                fresh.append(&mut local.convoys);
            }
        }
        for convoy in fresh {
            let waiting = &mut self.master.dim_transits.convoys;
            if let Some(index) = waiting.iter().position(|old| old.who == convoy.who) {
                let old = waiting.remove(index);
                self.master
                    .finish_teleport(Some(old.receipt), Some(RetireReason::Replaced));
            }
            self.master
                .dim_transits
                .convoys
                .push(Convoy { since, ..convoy });
        }
    }

    pub(super) fn land_convoys(&mut self) {
        let now = self.master.director_tick;
        for convoy in std::mem::take(&mut self.master.dim_transits.convoys) {
            let missed = match self.land_convoy(&convoy) {
                Landing::Wait
                    if now.saturating_sub(convoy.since) <= super::transits::TRANSIT_TIMEOUT =>
                {
                    self.master.dim_transits.convoys.push(convoy);
                    continue;
                }
                Landing::Wait => Some(RetireReason::TimedOut),
                Landing::Refused => Some(self.why_refused(convoy.who)),
                Landing::Done => None,
            };
            self.master.finish_teleport(Some(convoy.receipt), missed);
        }
    }

    /// 人或实体已经不在，还是在却去不了。 / Whether `who` is gone, or here but turned away.
    fn why_refused(&self, who: Target) -> RetireReason {
        match who {
            Target::Player(id) if self.islands.island_of_player(id).is_none() => {
                RetireReason::Offline
            }
            Target::World(uid)
                if !self.islands.parked().any(|island| {
                    let row = island.region.entities.public_at(uid);
                    row.is_some_and(|row| !row.removed)
                }) =>
            {
                RetireReason::Gone
            }
            _ => RetireReason::Refused,
        }
    }

    fn land_convoy(&mut self, convoy: &Convoy) -> Landing {
        let (to, chunk) = (convoy.to, ChunkPos::containing(convoy.pos.x, convoy.pos.z));
        if !self.ensure_host(to) {
            return Landing::Refused;
        }
        self.apply_ticket_ops_in(
            to,
            [TicketOp::WithRadius {
                ty: TicketType::Portal,
                pos: chunk,
                radius: TICKET_RADIUS,
                add: true,
            }],
        );
        // 挂票会照做拆合，出发的岛等这以后再找。
        // Ticketing settles splits and merges, so the source is looked up after it.
        let found = match convoy.who {
            Target::Player(id) => self.islands.island_of_player(id),
            Target::World(uid) => self
                .islands
                .parked()
                .find(|island| island.region.entities.public_at(uid).is_some())
                .map(|island| island.id),
        };
        let Some(from) = found else {
            // 实体可能在还没交回的岛上，或者正在换维度。
            // An entity may be on an island that is away, or between dimensions.
            return match convoy.who {
                Target::World(_) if !self.islands.all_parked() => Landing::Wait,
                _ => Landing::Refused,
            };
        };
        let Some(target) = self.islands.island_of_chunk_in(to, chunk) else {
            return Landing::Wait;
        };
        let ready = |world: &Self, id: RegionId| {
            world.islands.is_parked(id) && world.islands.acks_handed_back(id)
        };
        if !ready(self, from) || !ready(self, target) {
            return Landing::Wait;
        }
        let source = &mut self.islands.get_mut(from).expect("停放着").region;
        let Some(party) = Party::of(source, convoy).map(Party::settle) else {
            return Landing::Refused;
        };
        let lead = party.roots[0];
        let Some(body) = body_at_origin(source, lead) else {
            return Landing::Refused;
        };
        let mut spot = convoy.pos;
        if convoy.flags & abi::TELEPORT_SAFE != 0 {
            let r = &mut self.islands.get_mut(target).expect("停放着").region;
            for x in chunk.x - 1..=chunk.x + 1 {
                for z in chunk.z - 1..=chunk.z + 1 {
                    if !r.chunks.is_loaded(ChunkPos::new(x, z)) {
                        return Landing::Wait;
                    }
                }
            }
            match safe_spot(r, convoy.pos, body) {
                Some(found) => spot = found,
                None => return Landing::Refused,
            }
        }
        if !self.convoy_allowed(from, convoy, &party, spot) {
            return Landing::Refused;
        }
        if dim_of(from) == to {
            self.drop_older_transits(&party);
            self.move_convoy(from, target, convoy, &party, spot);
            return Landing::Done;
        }
        // 身份先在那边全占好，占不下就一个都不动。
        // Claim every identity over there first; if one is taken nobody moves.
        let source = &self.islands.get(from).expect("停放着").region;
        let taken = party.entities.iter().any(|&uid| {
            source.entities.public_at(uid).is_none_or(|row| {
                self.master
                    .entity_ids
                    .registered_uid(to, &row.uuid)
                    .is_some()
            })
        });
        if taken {
            return Landing::Refused;
        }
        if !party
            .players
            .iter()
            .all(|&id| self.reserve_transit_uuid(from, id, to))
        {
            return Landing::Wait;
        }
        self.drop_older_transits(&party);
        self.ferry_convoy(from, convoy, &party, spot)
    }

    /// 他们还在等的换维度作废，不然刚到这里又被拉走。
    /// Void dimension changes they still wait for, which would pull them away again.
    fn drop_older_transits(&mut self, party: &Party) {
        for &id in &party.players {
            self.master
                .cancel_player_transit(id, RetireReason::Replaced);
        }
    }

    /// 每个玩家都问一次，一个不肯就都不走。监听器在问的时候动了队伍也算不肯。
    /// Ask for every player; one refusal keeps them all. A listener changing the party while
    /// being asked refuses too.
    fn convoy_allowed(
        &mut self,
        from: RegionId,
        convoy: &Convoy,
        party: &Party,
        spot: Vec3,
    ) -> bool {
        let source = &mut self.islands.get_mut(from).expect("停放着").region;
        if !crate::plugin::hears_teleports(source) {
            return true;
        }
        let Some(root) = position(source, party.roots[0]) else {
            return false;
        };
        for &id in &party.players {
            let Some(at) = position(source, Target::Player(id)) else {
                return false;
            };
            let landing = spot.add(at.subtract(root));
            if crate::plugin::refuses_teleport(
                source,
                id,
                convoy.to,
                landing,
                abi::TELEPORT_BY_PLUGIN,
            ) {
                return false;
            }
        }
        Party::of(source, convoy).map(Party::settle).as_ref() == Some(party)
    }

    /// 同一个维度：骑乘关系不拆，整棵树平移，落在别的岛上就当场交过去。
    /// Within a dimension the riding links stay: each tree is shifted, and handed over at once
    /// when it lands on another island.
    fn move_convoy(
        &mut self,
        from: RegionId,
        target: RegionId,
        convoy: &Convoy,
        party: &Party,
        spot: Vec3,
    ) {
        let source = &mut self.islands.get_mut(from).expect("停放着").region;
        let turn = turn(source, convoy);
        for (index, &root) in party.roots.iter().enumerate() {
            let turn = if index == 0 { turn } else { (0.0, 0.0) };
            command::place_accepted(source, root, spot, turn);
        }
        if from == target {
            return;
        }
        let chunk = ChunkPos::containing(spot.x, spot.z);
        for &id in &party.players {
            let source = &mut self.islands.get_mut(from).expect("停放着").region;
            source.clear_for_crossing(id);
        }
        for &id in &party.players {
            // 同乘的人搬走时把他一起带走了。 / A fellow rider's move already took them along.
            let source = &self.islands.get(from).expect("停放着").region;
            if !source.players.contains_key(&id) {
                continue;
            }
            let riders = crate::riding::riders_with(source, id);
            self.move_player(from, target, id, &riders, chunk);
            for rider in &riders {
                self.master.transit.remove(rider);
            }
        }
        // 没有玩家骑的树留在原来的岛上，按落点区块交过去；绳子等牵的人在那边再接上。
        // Trees without a player are still on the old island and go by landing chunk; leads
        // reconnect to their holder over there.
        let source = &mut self.islands.get_mut(from).expect("停放着").region;
        let chunks: BTreeSet<_> = party
            .entities
            .iter()
            .filter_map(|&uid| source.entities.public_at(uid))
            .map(|row| row.chunk_position())
            .filter(|&pos| !source.chunks.is_loaded(pos))
            .collect();
        if !chunks.is_empty() && !self.handoff_stray_chunks(from, target, &chunks) {
            self.master.stray_sources.insert(from);
        }
    }

    /// 换维度：先把每棵树取出来，玩家逐个过去，再放树、坐回去。前面都查过了，这里不会半途停下。
    /// Across dimensions: take each tree out, bring the players over, put the trees down and
    /// seat everyone. All was checked beforehand, so it does not stop half-way.
    fn ferry_convoy(
        &mut self,
        from: RegionId,
        convoy: &Convoy,
        party: &Party,
        spot: Vec3,
    ) -> Landing {
        let (home, to) = (dim_of(from), convoy.to);
        let source = &mut self.islands.get_mut(from).expect("停放着").region;
        let turn = turn(source, convoy);
        let mut trees = Vec::new();
        for &root in &party.roots {
            let Target::World(uid) = root else {
                continue;
            };
            let facing = command::rotation_of(source, root).unwrap_or_default();
            let exact = TransitTarget::Exact(DimensionTransition::absolute(spot, 0.0, 0.0));
            if dimension_change::send_entity(source, uid, to, exact) {
                trees.extend(source.dimension_departures.pop().map(|tree| (tree, facing)));
            }
        }
        for &id in &party.players {
            let island = self.islands.island_of_player(id).unwrap_or(from);
            let source = &mut self.islands.get_mut(island).expect("停放着").region;
            crate::camera::set_camera(source, id, None);
            riding::remove_vehicle_with_reason(source, id, RideReason::Dimension);
            let Some((yaw, pitch)) = command::rotation_of(source, Target::Player(id)) else {
                continue;
            };
            let mut landing = DimensionTransition::absolute(
                spot,
                mc_bamboo_command::wrap_degrees(yaw + turn.0),
                (pitch + turn.1).clamp(-90.0, 90.0),
            )
            .caused_by(abi::TELEPORT_BY_PLUGIN);
            landing.checked_teleport = true;
            if !matches!(self.move_player_to(island, id, to, landing), Landing::Done) {
                // 前一个人过去时目标岛刚好开始并岛：下一刻单独补上。
                // The target island began merging as the previous one crossed: follow next tick.
                self.master
                    .request_player_transit(id, to, TransitTarget::Exact(landing), false);
            }
        }
        let chunk = ChunkPos::containing(spot.x, spot.z);
        for (index, (tree, (yaw, pitch))) in trees.into_iter().enumerate() {
            // 第一棵是 `who` 那棵；他没坐骑时这里没有他的树。
            // The first is `who`'s tree; on foot he has none here.
            let turn = if index == 0 && matches!(party.roots[0], Target::World(_)) {
                turn
            } else {
                (0.0, 0.0)
            };
            let landing = DimensionTransition::absolute(
                spot,
                mc_bamboo_command::wrap_degrees(yaw + turn.0),
                (pitch + turn.1).clamp(-90.0, 90.0),
            );
            let Some(target) = self.islands.island_of_chunk_in(to, chunk) else {
                // 玩家过去的那一下把目的岛派走了：照普通的离境，等它停下就放。
                // Moving the players sent the target island away: leave as usual and land once
                // it parks.
                self.master.accept_departures([Departure {
                    from,
                    rows: tree.rows,
                    persistent_data: tree.persistent_data,
                    players: tree.players,
                    to,
                    target: TransitTarget::Exact(landing),
                    since: self.master.director_tick,
                }]);
                continue;
            };
            let region = &mut self.islands.get_mut(target).expect("停放着").region;
            dimension_change::arrive_entities(
                region,
                tree.rows,
                tree.persistent_data,
                spot,
                landing.yaw,
                landing.pitch,
                true,
            );
            for (id, seat) in tree.players {
                let reason = riding::transit_reason(home, to);
                riding::reattach_after_transit(region, id, seat, Some(reason));
            }
        }
        Landing::Done
    }
}

/// `who` 转到要的朝向，整棵树跟着转多少。
/// How far the whole tree turns for `who` to end up facing as asked.
fn turn(r: &Region, convoy: &Convoy) -> (f32, f32) {
    command::rotation_of(r, convoy.who).map_or((0.0, 0.0), |(yaw, pitch)| {
        (convoy.rotation.0 - yaw, convoy.rotation.1 - pitch)
    })
}

/// 脚在原点时的身体。 / The body with its feet at the origin.
fn body_at_origin(r: &Region, target: Target) -> Option<Aabb> {
    let bounds = match target {
        Target::Player(id) => r.players.get(&id)?.bounding_box(),
        Target::World(uid) => r.entities.public_at(uid)?.bounding_box(),
    };
    let at = position(r, target)?;
    Some(bounds.moved(-at.x, -at.y, -at.z))
}
