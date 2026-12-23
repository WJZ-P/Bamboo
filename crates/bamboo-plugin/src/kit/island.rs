//! 当前回调持有的岛：方块、实体、周围的玩家。 / The island a callback holds: blocks, entities and
//! nearby players.
use super::{
    block::Block,
    core::Core,
    error::{Result, blame},
    id::{Dimension, PlayerId},
    item::{Holder, Stack},
    math::{LocationExt, Vec3},
    near::Nearby,
    player::Player,
    server::Server,
};
use crate::{Status, abi};
use std::ops::Deref;

/// 只读地看方块。 / Reads blocks.
#[derive(Clone, Copy)]
pub struct Sight<'a>(Server<'a>);
impl<'a> Sight<'a> {
    pub(super) fn new(server: Server<'a>) -> Self {
        Self(server)
    }
    /// 读一格；区块没加载或归别的岛时返回错误。
    /// Reads a block; an error where the chunk is unloaded or on another island.
    #[track_caller]
    pub fn block(self, dim: Dimension, pos: abi::BlockPos) -> Result<Block> {
        blame!(self.0.block_of(self.state(dim, pos)?))
    }
    /// 同上，只要状态编号，比拆出名字和属性便宜得多。
    /// As above but only the state id, far cheaper than its name and properties.
    #[track_caller]
    pub fn state(self, dim: Dimension, pos: abi::BlockPos) -> Result<abi::Handle> {
        blame!(Ok(self.0.core.api.read_block(dim.handle(), pos)?))
    }
}
impl<'a> Deref for Sight<'a> {
    type Target = Server<'a>;
    fn deref(&self) -> &Server<'a> {
        &self.0
    }
}

/// 当前回调持有的岛，能同步读写它的一切。`server` 上能做的这里也能做。
/// The island this callback holds, fully readable and writable. It can do all a `Server` can.
#[derive(Clone, Copy)]
pub struct Island<'a>(Sight<'a>);
impl<'a> Deref for Island<'a> {
    type Target = Sight<'a>;
    fn deref(&self) -> &Sight<'a> {
        &self.0
    }
}
impl<'a> Island<'a> {
    pub(super) fn new(server: Server<'a>) -> Self {
        Self(Sight(server))
    }
    fn core(self) -> &'static Core {
        self.0.0.core
    }
    /// 这名玩家，只有他就在这座岛上时才有，跨岛的一律是 `None`。
    /// This player if they are on this very island, `None` anywhere else.
    pub fn player_here(self, id: PlayerId) -> Option<Player<'a>> {
        let handle = self.core().handle(id);
        let here = handle != 0 && self.core().api.player(handle).is_ok();
        here.then(|| Player::known(*self.0, handle, id))
    }
    /// 这只实体，只有它就在这座岛上时才有。 / This entity if it is on this very island.
    pub fn entity_here(self, uuid: abi::Uuid) -> Option<Entity<'a>> {
        let handle = self.core().api.entity_by_uuid(uuid).ok()?;
        Some(Entity::new(self, handle))
    }
    /// 这个区块在不在手里。 / Whether this chunk is at hand.
    pub fn owns(self, dim: Dimension, chunk: [i32; 2]) -> bool {
        let owned = self.core().api.owns_chunk(dim.handle(), chunk[0], chunk[1]);
        owned.unwrap_or(false)
    }
    /// 写一格，和玩家放的一样通知邻居、触发回调。
    /// Writes a block, notifying neighbours and running callbacks as a player's would.
    #[track_caller]
    pub fn set_block(self, dim: Dimension, pos: abi::BlockPos, block: &Block) -> Result {
        blame!({
            let state = self.state_of(block)?;
            Ok(self.core().api.write_block(dim.handle(), pos, state)?)
        })
    }
    /// 用一种方块填满一片，两头的角都算在内，返回改了几格。最多 65,536 格，一次写完；
    /// `quietly` 只写方块，不通知邻居、不掉东西，快得多。
    ///
    /// Fills a box with one block, both corners included, and returns how many changed. At most
    /// 65,536 blocks at once. `quietly` writes only the blocks without neighbour updates or drops,
    /// and is much faster.
    #[track_caller]
    pub fn fill(
        self,
        dim: Dimension,
        corners: [abi::BlockPos; 2],
        block: &Block,
        quietly: bool,
    ) -> Result<u32> {
        blame!({
            let edit = if quietly {
                abi::EDIT_QUIET
            } else {
                abi::EDIT_ALL
            };
            let state = self.state_of(block)?;
            let area = area(dim, corners);
            Ok(self.core().api.fill_blocks(area, state, &[], edit)?)
        })
    }
    /// 一个箱子之类的容器，双箱算一个。 / A container such as a chest; a double chest is one.
    pub fn container(self, dim: Dimension, pos: abi::BlockPos) -> Holder<'a> {
        let target = abi::DataTarget::block_entity(dim.handle(), pos);
        Holder::new(*self.0, target)
    }
    /// 掉一件东西在这里。 / Drops an item here.
    #[track_caller]
    pub fn drop_item(self, at: abi::Location, item: Stack<'_>) -> Result<Entity<'a>> {
        blame!({
            let handle = self.core().api.drop_item(at, item.raw(), None, None)?;
            Ok(Entity::new(self, handle))
        })
    }
    /// 生成一只，`kind` 是注册名，例如 `minecraft:zombie`。
    /// Spawns an entity by registry key, such as `minecraft:zombie`.
    #[track_caller]
    pub fn spawn(self, kind: &str, at: abi::Location) -> Result<Entity<'a>> {
        blame!({
            let api = self.core().api;
            let kind = api.registry_id(abi::REGISTRY_ENTITY_TYPE, kind)?;
            Ok(Entity::new(self, api.spawn_entity(kind, at)?))
        })
    }
    /// 这个半径里的玩家，由近到远。碰到没加载或别的岛上的区块就跳过，跳过了几个写在结果里。
    /// Players within this radius, nearest first. Chunks that are unloaded or on another island are
    /// skipped and counted in the result.
    #[track_caller]
    pub fn players_near(self, at: abi::Location, radius: f64) -> Result<Nearby<Player<'a>>> {
        blame!(super::near::players(self, at, radius))
    }
    /// 这个半径里玩家以外的实体，由近到远；`kind` 是注册名，`None` 不挑。区块的规矩同上。
    /// Other entities within this radius, nearest first, of one kind or any. Chunks as above.
    #[track_caller]
    pub fn entities_near(
        self,
        at: abi::Location,
        radius: f64,
        kind: Option<&str>,
    ) -> Result<Nearby<Entity<'a>>> {
        blame!(super::near::entities(self, at, radius, kind))
    }
    /// 在这里播放一个声音，附近的人都听得到。声音可以是资源包里的。
    /// Plays a sound here for everyone nearby. It may come from a resource pack.
    #[track_caller]
    pub fn sound(self, at: abi::Location, sound: &str, volume: f32, pitch: f32) -> Result {
        blame!({
            let source = abi::SOURCE_MASTER;
            let api = self.core().api;
            Ok(api.sound_at(at, sound, source, volume, pitch, None)?)
        })
    }
    /// 在这里撒粒子，写法同 `/particle`，`spread` 是各轴散开多远。
    /// Spawns particles here, named as in `/particle`; `spread` is how far they scatter.
    #[track_caller]
    pub fn particles(
        self,
        at: abi::Location,
        particle: &str,
        count: i32,
        spread: impl Into<Vec3>,
    ) -> Result {
        blame!({
            let spread = spread.into();
            let point = abi::ParticlePoint {
                x: at.x,
                y: at.y,
                z: at.z,
                dx: spread.x as f32,
                dy: spread.y as f32,
                dz: spread.z as f32,
                count,
                ..Default::default()
            };
            let api = self.core().api;
            Ok(api.particles_at(at.dimension, particle, &[point], None, false)?)
        })
    }
    /// 视线碰到的第一格方块，`fluids` 连液体也算。
    /// The first block a ray meets, counting fluids if asked.
    #[track_caller]
    pub fn ray(
        self,
        from: abi::Location,
        toward: Vec3,
        range: f64,
        fluids: bool,
    ) -> Result<Option<abi::BlockHit>> {
        blame!({
            let to = from.plus(toward.unit() * range);
            let flags = if fluids {
                abi::RAY_OUTLINE | abi::RAY_FLUIDS
            } else {
                abi::RAY_OUTLINE
            };
            Ok(self.core().api.raycast_block(from, to, flags)?)
        })
    }
    /// 这座岛这一刻还剩多少微秒，分多刻做的活照着它停手。
    /// Microseconds this island has left in the tick, for work spread over ticks.
    #[track_caller]
    pub fn time_left(self) -> Result<u32> {
        blame!(Ok(self.core().api.island_time_left()?))
    }
}

/// 整个世界：所有岛都停下来等这一次，哪里的玩家、方块、实体都能同时动。能用任务就别用它。
/// The whole world. Every island waits for this one call, which reaches players, blocks and
/// entities anywhere. Prefer tasks wherever they do.
#[derive(Clone, Copy)]
pub struct World<'a>(Island<'a>);
impl<'a> Deref for World<'a> {
    type Target = Island<'a>;
    fn deref(&self) -> &Island<'a> {
        &self.0
    }
}
impl<'a> World<'a> {
    pub(super) fn new(server: Server<'a>) -> Self {
        Self(Island::new(server))
    }
}

/// 两个角之间的一片，两头都算在内。 / The box between two corners, both included.
pub(super) fn area(dim: Dimension, [a, b]: [abi::BlockPos; 2]) -> abi::Area {
    abi::Area {
        dimension: dim.handle(),
        min: abi::BlockPos {
            x: a.x.min(b.x),
            y: a.y.min(b.y),
            z: a.z.min(b.z),
        },
        max: abi::BlockPos {
            x: a.x.max(b.x) + 1,
            y: a.y.max(b.y) + 1,
            z: a.z.max(b.z) + 1,
        },
    }
}

/// 岛上的一只实体，只在这次回调里有效。要存起来就存它的 UUID，以后用 `server.with_entity(uuid)` 找回来。
/// An entity on this island, valid for this callback only. Store its UUID and come back with
/// `server.with_entity(uuid)`.
#[derive(Clone, Copy)]
pub struct Entity<'a> {
    island: Island<'a>,
    handle: abi::Handle,
}
impl<'a> Deref for Entity<'a> {
    type Target = Island<'a>;
    fn deref(&self) -> &Island<'a> {
        &self.island
    }
}
impl<'a> Entity<'a> {
    pub(super) fn new(island: Island<'a>, handle: abi::Handle) -> Self {
        Self { island, handle }
    }
    /// 旧接口要的句柄。 / The handle the lower-level API takes.
    pub fn handle(self) -> abi::Handle {
        self.handle
    }
    /// 所在的岛。 / Its island.
    pub fn island(self) -> Island<'a> {
        self.island
    }
    /// 种类、UUID 和位置。 / Kind, UUID and position.
    #[track_caller]
    pub fn info(self) -> Result<abi::EntitySubject> {
        blame!(Ok(self.island.core().api.entity_subject(self.handle)?))
    }
    /// 数据目标，给持久键、属性和旧接口用。
    /// The data target for persistent keys, attributes and the lower-level API.
    pub fn data(self) -> abi::DataTarget {
        abi::DataTarget::entity(self.handle)
    }
    /// 起个名字，`None` 去掉。 / Names it, or removes the name.
    #[track_caller]
    pub fn set_name(self, name: Option<super::Text>) -> Result {
        blame!({
            let api = self.island.core().api;
            let json = name.map(|name| name.json()).unwrap_or_default();
            Ok(api.set_entity_name(self.handle, &json)?)
        })
    }
    /// 移除，不算死亡。 / Removes it without a death.
    #[track_caller]
    pub fn remove(self) -> Result {
        blame!(Ok(self.island.core().api.remove_entity(self.handle)?))
    }
    /// 在现有速度上推一把。 / Pushes it, adding to its velocity.
    #[track_caller]
    pub fn push(self, by: impl Into<Vec3>) -> Result {
        blame!({
            let by = by.into().into();
            Ok(self.island.core().api.push(self.data(), by)?)
        })
    }
    /// 造成伤害，和 `/damage` 同一条路，返回打掉多少。`by` 是攻击的玩家。
    /// Damages it the way `/damage` does and returns how much it lost. `by` is the attacker.
    #[track_caller]
    pub fn hurt(self, amount: f32, kind: &str, by: Option<Player<'_>>) -> Result<f32> {
        blame!(hurt(self.island.core(), self.data(), amount, kind, by))
    }
}
pub(super) fn hurt(
    core: &Core,
    target: abi::DataTarget,
    amount: f32,
    kind: &str,
    by: Option<Player<'_>>,
) -> Result<f32> {
    let attacker = by.map_or(0, Player::handle);
    let spec = abi::DamageSpec {
        damage_type: core.api.registry_id(abi::REGISTRY_DAMAGE_TYPE, kind)?,
        attacker,
        direct: attacker,
        ..Default::default()
    };
    Ok(core.api.damage(target, amount, spec)?)
}

/// 占着一片区块不卸载。丢掉就释放，放在流程里提前返回也不会漏。
/// Keeps chunks loaded and releases them when dropped, so an early return in a flow never leaks it.
#[must_use = "丢掉就释放了，把它留着 / dropping it releases the chunks, so keep it"]
pub struct Ticket {
    core: &'static Core,
    id: abi::Handle,
}
impl Ticket {
    pub(super) fn new(core: &'static Core, id: abi::Handle) -> Self {
        Self { core, id }
    }
}
impl Drop for Ticket {
    fn drop(&mut self) {
        // 插件停用时宿主会收走全部的票。 / The host takes every ticket back on disable.
        if self.id != 0 {
            give_back(self.core, self.id, crate::Api::release_chunk_ticket);
        }
    }
}

/// 圈的一片地要拿来做什么。 / What an area is marked for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Watch {
    /// 玩家进出时来 `RegionCross`，拦不住。 / `RegionCross` tells who enters and leaves.
    Cross,
    /// 同上，进出之前先问，`e.cancel()` 就进不去、出不来。
    /// As above but asked beforehand, so `e.cancel()` keeps them out or in.
    Ask,
    /// 不报进出，只给 [`Listen::in_regions`](super::Listen::in_regions) 圈范围。
    /// No crossings, only bounds for [`Listen::in_regions`](super::Listen::in_regions).
    Listen,
}
/// 圈着的一片地，[`Server::region`] 给的。丢掉就撤了，所以要存在插件里。
/// A marked area from [`Server::region`]. Dropping it removes it, so keep it in the plugin.
#[must_use = "丢掉就撤了，把它留着 / dropping it removes the region, so keep it"]
pub struct Region {
    core: &'static Core,
    id: abi::Handle,
}
impl Region {
    /// 编号，和 `RegionCross` 的 `e.region` 对得上。每次开服都重新发，别存盘。
    /// Its number, as `e.region` of `RegionCross` has it. New every run, so do not store it.
    pub fn id(&self) -> abi::Handle {
        self.id
    }
}
impl Drop for Region {
    fn drop(&mut self) {
        give_back(self.core, self.id, crate::Api::unwatch_region);
    }
}
impl Server<'_> {
    /// 圈一片地，两头的角都算在内，多大都行，下一刻生效。保护、进出提示用它，不用自己听移动。
    /// 只管这一次运行，开服时在 `enable` 里重新圈。
    ///
    /// Marks an area of any size, both corners included, from the next tick on. For protection and
    /// greetings, instead of listening to movement. It lasts for this run; mark it again in
    /// `enable`.
    #[track_caller]
    pub fn region(
        self,
        dim: Dimension,
        corners: [abi::BlockPos; 2],
        watch: Watch,
    ) -> Result<Region> {
        blame!({
            let flags = match watch {
                Watch::Cross => abi::WATCH_CROSSING,
                Watch::Ask => abi::WATCH_CROSSING | abi::WATCH_ASK,
                Watch::Listen => abi::WATCH_LISTEN_ONLY,
            };
            let id = self.core.api.watch_region(area(dim, corners), flags, 0)?;
            Ok(Region {
                core: self.core,
                id,
            })
        })
    }
}
/// 还给宿主。后台线程和自己的线程上还不了，投到主控上去还；插件停用以后宿主自己收。
/// Gives something back to the host. Off the world's threads that is not possible, so a task on the
/// master does it; once the plugin is disabled the host takes it itself.
fn give_back(
    core: &'static Core,
    id: abi::Handle,
    release: fn(crate::Api, abi::Handle) -> Result<(), Status>,
) {
    if release(core.api, id) == Err(Status::NO_CONTEXT) {
        let later = Box::new(move |core: &'static Core, _| {
            let _ = release(core.api, id);
            Ok(())
        });
        let _ = Server::new(core).global().submit("give back", later);
    }
}
