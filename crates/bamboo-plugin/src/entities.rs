//! 1.4 的实体数据、伤害、射线、传送、骑乘，和战斗事件里能改的。
//! 1.4 entity data, damage, rays, teleports and riding, and what combat events let you change.
use crate::{
    Api, ItemCopy, Status, Tag,
    abi::{self, DataTarget, Handle},
    context::{bytes, read, result, rows},
    persistent::{pack, unpack},
};

impl Api {
    /// 和 `/summon` 一样按 NBT 生成，`Passengers` 也行；照发 `EntitySpawn`。
    /// Spawn from NBT the way `/summon` does, `Passengers` included, asking `EntitySpawn`.
    pub fn spawn_entity_data(
        self,
        kind: i32,
        at: abi::Location,
        yaw: f32,
        pitch: f32,
        data: &Tag,
    ) -> Result<Handle, Status> {
        let f = self.0.spawn_entity_data.ok_or(Status::TOO_OLD)?;
        let data = pack(self, "the entity data", data)?;
        read(|out| unsafe { f(kind, at, yaw, pitch, abi::Bytes::borrowed(&data), out) })
    }
    /// 实体的完整 NBT，和 `/data get entity` 一样；玩家是 `INVALID`。
    /// An entity's full NBT as in `/data get entity`; `INVALID` for players.
    pub fn entity_data(self, entity: Handle) -> Result<Tag, Status> {
        let f = self.0.entity_data.ok_or(Status::TOO_OLD)?;
        unpack(&bytes(|out| unsafe { f(entity, out) })?)
    }
    /// 把这几个字段合并进去，和 `/data merge entity` 一样；UUID、位置和乘客改不了。
    /// Merge fields as `/data merge entity` does; UUID, position and passengers stay.
    pub fn merge_entity_data(self, entity: Handle, data: &Tag) -> Result<(), Status> {
        let f = self.0.merge_entity_data.ok_or(Status::TOO_OLD)?;
        let data = pack(self, "the entity data", data)?;
        result(unsafe { f(entity, abi::Bytes::borrowed(&data)) })
    }
    /// 非玩家实体的朝向，`None` 不改。 / Rotation of a non-player entity; `None` keeps a value.
    pub fn set_entity_rotation(
        self,
        entity: Handle,
        yaw: Option<f32>,
        pitch: Option<f32>,
        head_yaw: Option<f32>,
    ) -> Result<(), Status> {
        let f = self.0.set_entity_rotation.ok_or(Status::TOO_OLD)?;
        let [yaw, pitch, head_yaw] = [yaw, pitch, head_yaw].map(|v| v.unwrap_or(f32::NAN));
        result(unsafe { f(entity, yaw, pitch, head_yaw) })
    }
    /// 造成伤害，和 `/damage` 同一条路：护甲、附魔、击退、伤害事件都照走。返回真正扣掉的血。
    /// `size` 不用填。
    ///
    /// Deal damage the way `/damage` does, through armor, enchantments, knockback and the damage
    /// events. Returns the health actually lost. `size` is filled in for you.
    ///
    /// ```no_run
    /// # use bamboo_plugin::{Api, DataTarget, Status, abi};
    /// # fn hit(api: Api, victim: u64, attacker: u64) -> Result<f32, Status> {
    /// let magic = api.registry_id(abi::REGISTRY_DAMAGE_TYPE, "minecraft:magic")?;
    /// let spec = abi::DamageSpec { damage_type: magic, attacker, ..Default::default() };
    /// api.damage(DataTarget::player(victim), 6.0, spec)
    /// # }
    /// ```
    pub fn damage(
        self,
        target: DataTarget,
        amount: f32,
        spec: abi::DamageSpec,
    ) -> Result<f32, Status> {
        let f = self.0.damage.ok_or(Status::TOO_OLD)?;
        let spec = abi::DamageSpec {
            size: size_of::<abi::DamageSpec>() as u32,
            ..spec
        };
        read(|out| unsafe { f(target, amount, &spec, out) })
    }
    /// 在现有速度上再加一份，玩家和生物都行。 / Add to the current motion of a player or mob.
    pub fn push(self, target: DataTarget, by: abi::Velocity) -> Result<(), Status> {
        let f = self.0.push.ok_or(Status::TOO_OLD)?;
        result(unsafe { f(target, by) })
    }
    /// 线段上第一个方块，没打中是 `None`；`flags` 是 `RAY_*`。
    /// The first block on a segment, `None` on a miss; `flags` holds `RAY_*`.
    pub fn raycast_block(
        self,
        from: abi::Location,
        to: abi::Location,
        flags: u32,
    ) -> Result<Option<abi::BlockHit>, Status> {
        let f = self.0.raycast_block.ok_or(Status::TOO_OLD)?;
        let hit: abi::BlockHit = read(|out| unsafe { f(from, to, flags, out) })?;
        Ok((hit.face >= 0).then_some(hit))
    }
    /// 它的身体放在那里会不会卡进方块。 / Whether its body fits there without touching blocks.
    pub fn is_free(self, body: DataTarget, at: abi::Location) -> Result<bool, Status> {
        let f = self.0.is_free.ok_or(Status::TOO_OLD)?;
        read(|out| unsafe { f(body, at, out) }).map(|free: u8| free == 1)
    }
    /// 传送玩家或实体，跨岛跨维度都行；`TELEPORT_*` 可以连坐骑、牵着的一起带走。落地后在那座岛上
    /// `on_task`，搬不了时整件取消并 `on_retired`。
    ///
    /// Teleport a player or entity across islands and dimensions; `TELEPORT_*` can bring mounts
    /// and leashed mobs. `on_task` runs on the arrival island; when it cannot be done nothing
    /// moves and `on_retired` runs.
    pub fn teleport(
        self,
        who: DataTarget,
        to: abi::Location,
        yaw: f32,
        pitch: f32,
        flags: u32,
        user: u64,
    ) -> Result<(), Status> {
        let f = self.0.teleport.ok_or(Status::TOO_OLD)?;
        let task = self.task(user);
        result(unsafe { f(who, to, yaw, pitch, flags, user, task.call, task.retired) })
    }
    /// 骑上去，`None` 下来；玩家和实体都行。 / Mount a vehicle, `None` to dismount; players too.
    pub fn mount(self, rider: DataTarget, vehicle: Option<Handle>) -> Result<(), Status> {
        let f = self.0.mount.ok_or(Status::TOO_OLD)?;
        result(unsafe { f(rider, vehicle.unwrap_or(0)) })
    }
    /// 正骑着什么，没骑是 `NOT_FOUND`。 / What it is riding; `NOT_FOUND` when nothing.
    pub fn vehicle_of(self, rider: DataTarget) -> Result<Handle, Status> {
        let f = self.0.vehicle_of.ok_or(Status::TOO_OLD)?;
        read(|out| unsafe { f(rider, out) })
    }
    /// 直接骑在上面的，看 `kind` 分玩家和实体。 / Direct passengers; `kind` tells players from entities.
    pub fn passengers_of(self, vehicle: Handle) -> Result<Vec<DataTarget>, Status> {
        let f = self.0.passengers_of.ok_or(Status::TOO_OLD)?;
        rows(|out, n, count| unsafe { f(vehicle, out, n, count) })
    }
    /// 他牵着的生物。 / Mobs it holds on leads.
    pub fn leashed_by(self, holder: DataTarget) -> Result<Vec<Handle>, Status> {
        let f = self.0.leashed_by.ok_or(Status::TOO_OLD)?;
        rows(|out, n, count| unsafe { f(holder, out, n, count) })
    }
}

/// 战斗和死亡事件里用的。修改在监听器正常返回后生效，观察监听器的不算。
/// For combat and death events. Edits take effect when the listener returns; monitors have none.
impl Api {
    /// 19、29、30、44、206 里攻击用的那件物品；弹射物是发射时那件。没有是 `NOT_FOUND`。
    /// The weapon in events 19, 29, 30, 44 and 206, as fired for projectiles; `NOT_FOUND` if none.
    pub fn event_weapon(self) -> Result<ItemCopy, Status> {
        let f = self.0.event_weapon.ok_or(Status::TOO_OLD)?;
        read(|out| unsafe { f(out) }).map(ItemCopy)
    }
    /// 换掉 `EntityKnockback` 的击退或 `PlayerVelocity` 的速度，每轴不超过 ±10。
    /// Replace the vector of `EntityKnockback` or `PlayerVelocity`, within 10 on each axis.
    pub fn set_event_vector(self, by: abi::Velocity) -> Result<(), Status> {
        let f = self.0.set_event_vector.ok_or(Status::TOO_OLD)?;
        result(unsafe { f(by.x, by.y, by.z) })
    }
    /// `PlayerDeath` 里决定留不留物品和经验、要不要立刻重生，`flags` 是 `DEATH_*`。
    /// In `PlayerDeath`, keep items or experience or respawn at once, by `DEATH_*` bits.
    pub fn set_death_outcome(self, flags: u32) -> Result<(), Status> {
        let f = self.0.set_death_outcome.ok_or(Status::TOO_OLD)?;
        result(unsafe { f(flags) })
    }
}
