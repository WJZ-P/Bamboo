//! 回调内可用的服务。 / Services available inside callbacks.
use super::{Status, abi};
use abi::Handle;

/// 按装载入口绑定的回调。 / Trampolines bound to one exported instance.
#[doc(hidden)]
#[derive(Clone, Copy)]
pub struct Entries {
    pub event: abi::ListenerFn,
    pub monitor: abi::ListenerFn,
    pub command: abi::CommandFn,
    pub task: abi::TaskFn,
    pub parsed_command: abi::ParsedCommandFn,
    pub suggestion: abi::SuggestionFn,
    pub retired: abi::TaskFn,
    pub permission: abi::PermissionProviderFn,
    pub chunk: abi::ChunkViewFn,
    pub merge: abi::MergeFn,
    pub service: abi::ServiceCallFn,
}

/// 可保存的宿主函数表，访问权限由调用时的线程决定。只有两个指针，随便拷。
/// The host's functions; the calling thread determines access at use time. Two pointers
/// wide, so copies are free.
#[derive(Clone, Copy)]
pub struct Api(
    pub(crate) &'static abi::HostTable,
    pub(crate) &'static Entries,
);
pub(crate) fn result(s: Status) -> Result<(), Status> {
    if s == Status::OK { Ok(()) } else { Err(s) }
}
pub(crate) fn read<T: Default>(f: impl FnOnce(&mut T) -> Status) -> Result<T, Status> {
    let mut value = T::default();
    result(f(&mut value))?;
    Ok(value)
}
pub(crate) fn name(f: impl Fn(&mut abi::TextBuffer) -> Status) -> Result<String, Status> {
    with_bytes(f, |bytes| match std::str::from_utf8(bytes) {
        Ok(text) => Ok(text.to_owned()),
        Err(_) => Err(Status::INVALID),
    })
}
pub(crate) fn bytes(f: impl Fn(&mut abi::TextBuffer) -> Status) -> Result<Vec<u8>, Status> {
    with_bytes(f, |bytes| Ok(bytes.to_vec()))
}
/// 把宿主写回的一段字节交给 `read`。多数值几百字节以内，放在栈上，一次就取完；更大的才分配。
///
/// Hand `read` the bytes the host writes back. Most values are at most a few hundred bytes and fit
/// on the stack in one call; only larger ones allocate.
pub(crate) fn with_bytes<T>(
    f: impl Fn(&mut abi::TextBuffer) -> Status,
    read: impl FnOnce(&[u8]) -> Result<T, Status>,
) -> Result<T, Status> {
    let fill = |bytes: &mut [u8]| {
        let mut out = abi::TextBuffer {
            ptr: bytes.as_mut_ptr(),
            capacity: bytes.len(),
            len: 0,
        };
        let status = f(&mut out);
        (status, out.len)
    };
    let mut small = [0; 512];
    let (mut status, mut len) = fill(&mut small);
    let mut large = Vec::new();
    // 1.4 以前的函数用 TOO_OLD 说缓冲不够长。 / Functions before 1.4 say TOO_OLD for a short buffer.
    while matches!(status, Status::TOO_OLD | Status::TOO_SMALL)
        && len > small.len().max(large.len())
    {
        large = vec![0; len];
        (status, len) = fill(&mut large);
    }
    result(status)?;
    let filled = if large.is_empty() { &small[..] } else { &large };
    read(filled.get(..len).ok_or(Status::INVALID)?)
}
/// 1.4 的一列记录。多数查询几十项以内，先用栈上的；不够再按宿主说的个数要。
/// Rows of a 1.4 call. Most queries have a few dozen, so try the stack first and then ask again
/// for the count the host reports.
pub(crate) fn rows<T: Default + Copy>(
    f: impl Fn(*mut T, u32, *mut u32) -> Status,
) -> Result<Vec<T>, Status> {
    let fill = |out: &mut [T]| {
        let mut count = 0;
        let status = f(out.as_mut_ptr(), out.len() as u32, &mut count);
        (status, count as usize)
    };
    let mut few = [T::default(); 32];
    let (mut status, mut count) = fill(&mut few);
    if status == Status::OK {
        return few.get(..count).map(<[T]>::to_vec).ok_or(Status::INVALID);
    }
    let mut many = Vec::new();
    while status == Status::TOO_SMALL && count > few.len().max(many.len()) {
        many = vec![T::default(); count];
        (status, count) = fill(&mut many);
    }
    result(status)?;
    if count > many.len() {
        return Err(Status::INVALID);
    }
    many.truncate(count);
    Ok(many)
}
/// 宿主只写自己有的那部分，后加的字段留零。 / The host writes what it has; later fields stay zero.
pub(crate) fn sized<T: Default>(f: impl FnOnce(&mut T, u32) -> Status) -> Result<T, Status> {
    read(|out| f(out, size_of::<T>() as u32))
}
/// 数组变成指针和个数。 / An array as pointer and count.
pub(crate) fn list<T>(values: &[T]) -> Result<(*const T, u32), Status> {
    let count = u32::try_from(values.len()).map_err(|_| Status::INVALID)?;
    Ok((values.as_ptr(), count))
}
/// `None` 是空指针。 / `None` as a null pointer.
pub(crate) fn optional<T>(value: &Option<T>) -> *const T {
    value.as_ref().map_or(std::ptr::null(), std::ptr::from_ref)
}
impl Api {
    /// 宿主有没有 1.`minor` 为止的全部函数和事件。插件用 `export_plugin!(P, min_abi = …)`
    /// 声明了更低的版本时，先问这个再用新函数；直接调也行，没有的返回 [`Status::TOO_OLD`]。
    ///
    /// Whether the host has every function and event up to 1.`minor`. A plugin that declares a
    /// lower version with `export_plugin!(P, min_abi = …)` asks this before using newer ones.
    /// Calling anyway is safe: a missing function returns [`Status::TOO_OLD`].
    pub fn supports(self, minor: u16) -> bool {
        abi::supports_minor(self.0.abi_minor, minor)
    }
    /// 查询在线玩家的命名权限。 / Check an online player's named permission.
    pub fn has_permission(self, player: Handle, node: &str) -> Result<bool, Status> {
        let f = self.0.has_permission.ok_or(Status::TOO_OLD)?;
        read(|out| unsafe { f(player, abi::Str::borrowed(node), out) })
            .map(|allowed: u8| allowed == 1)
    }

    /// 以 JSON 定义内联聊天与朗读装饰，保留签名正文。 / Define inline chat and narration decorations while retaining the signed body.
    pub fn decorate_chat_inline(
        self,
        definition_json: &str,
        sender_json: Option<&str>,
        target_json: Option<&str>,
    ) -> Result<(), Status> {
        let f = self.0.chat_decorate_inline.ok_or(Status::TOO_OLD)?;
        result(unsafe {
            f(
                abi::Str::borrowed(definition_json),
                abi::Str::borrowed(sender_json.unwrap_or("")),
                abi::Str::borrowed(target_json.unwrap_or("")),
            )
        })
    }

    /// 给一名玩家设置列表页眉页脚。组件使用 JSON，None 清除对应位置。
    /// Set one player's tab header and footer as JSON components. None clears a component.
    pub fn set_tab_header_footer(
        self,
        player: Handle,
        header: Option<&str>,
        footer: Option<&str>,
    ) -> Result<(), Status> {
        let f = self.0.tab_header_footer.ok_or(Status::TOO_OLD)?;
        result(unsafe {
            f(
                player,
                abi::Str::borrowed(header.unwrap_or("")),
                abi::Str::borrowed(footer.unwrap_or("")),
            )
        })
    }

    /// 向在线玩家更新一名玩家的列表显示名。 / Update a player's tab display name for all viewers.
    pub fn set_tab_display_name(self, player: Handle, name: Option<&str>) -> Result<(), Status> {
        let f = self.0.tab_display_name.ok_or(Status::TOO_OLD)?;
        result(unsafe { f(player, abi::Str::borrowed(name.unwrap_or(""))) })
    }

    /// 取消当前聊天并向其受众重发一条系统消息。 / Cancel this chat and resend a system message to its audience.
    pub fn replace_chat(self, content: &str) -> Result<(), Status> {
        let f = self.0.chat_replace.ok_or(Status::TOO_OLD)?;
        result(unsafe { f(abi::Str::borrowed(content), 0) })
    }

    /// 用 JSON 文本组件替换当前聊天。 / Replace this chat with a JSON component.
    pub fn replace_chat_json(self, content: &str) -> Result<(), Status> {
        let f = self.0.chat_replace.ok_or(Status::TOO_OLD)?;
        result(unsafe { f(abi::Str::borrowed(content), 1) })
    }

    /// 保留正文和签名，使用已同步的聊天类型与可选显示组件。 / Decorate this chat without changing its body or signature.
    pub fn decorate_chat(
        self,
        chat_type: &str,
        sender_json: Option<&str>,
        target_json: Option<&str>,
    ) -> Result<(), Status> {
        let f = self.0.chat_decorate.ok_or(Status::TOO_OLD)?;
        result(unsafe {
            f(
                abi::Str::borrowed(chat_type),
                abi::Str::borrowed(sender_json.unwrap_or_default()),
                abi::Str::borrowed(target_json.unwrap_or_default()),
            )
        })
    }

    /// 给本岛的玩家发送插件消息。 / Send a plugin message to a local player.
    pub fn send_payload(self, player: Handle, channel: &str, data: &[u8]) -> Result<(), Status> {
        let f = self.0.send_payload.ok_or(Status::TOO_OLD)?;
        result(unsafe {
            f(
                player,
                abi::Str::borrowed(channel),
                abi::Bytes::borrowed(data),
            )
        })
    }
    /// 对端是否公告过此通道。 / Whether the peer advertised this channel.
    pub fn player_channel(self, player: Handle, channel: &str) -> Result<bool, Status> {
        let f = self.0.player_channel.ok_or(Status::TOO_OLD)?;
        read(|out| unsafe { f(player, abi::Str::borrowed(channel), out) }).map(|v| v != 0)
    }
    /// 主控借到整个世界时执行。 / Run on the master with the whole world borrowed.
    pub fn run_exclusive(self, delay: u32, user: u64) -> Result<(), Status> {
        let f = self.0.run_exclusive.ok_or(Status::TOO_OLD)?;
        result(unsafe { f(delay, self.task(user)) })
    }

    /// 申请插件专用的异步加载票。 / Request a plugin-owned asynchronous load ticket.
    pub fn acquire_chunk_ticket(self, dim: Handle, x: i32, z: i32) -> Result<Handle, Status> {
        let f = self.0.acquire_chunk_ticket.ok_or(Status::TOO_OLD)?;
        read(|out| unsafe { f(dim, x, z, out) })
    }
    /// 释放本插件的票。 / Release a ticket owned by this plugin.
    pub fn release_chunk_ticket(self, ticket: Handle) -> Result<(), Status> {
        let f = self.0.release_chunk_ticket.ok_or(Status::TOO_OLD)?;
        result(unsafe { f(ticket) })
    }
    /// 独占回调中的全服统计。 / Counts available in exclusive world access.
    pub fn world_stats(self) -> Result<abi::WorldStats, Status> {
        let f = self.0.world_stats.ok_or(Status::TOO_OLD)?;
        read(|out| unsafe { f(out) })
    }
    /// 读取方块实体的无名 NBT 复合标签 / Read a block entity as an unnamed NBT compound.
    pub fn read_block_entity(self, dim: Handle, pos: abi::BlockPos) -> Result<Vec<u8>, Status> {
        let f = self.0.read_block_entity.ok_or(Status::TOO_OLD)?;
        let mut bytes = vec![0; 256];
        loop {
            let mut out = abi::ByteBuffer {
                ptr: bytes.as_mut_ptr(),
                capacity: bytes.len(),
                len: 0,
            };
            let status = unsafe { f(dim, pos, &mut out) };
            if status == Status::TOO_OLD && out.len > bytes.len() {
                bytes.resize(out.len, 0);
                continue;
            }
            result(status)?;
            if out.len > bytes.len() {
                return Err(Status::INVALID);
            }
            bytes.truncate(out.len);
            return Ok(bytes);
        }
    }
    /// 写入方块实体的无名 NBT 复合标签 / Write an unnamed NBT compound to a block entity.
    pub fn write_block_entity(
        self,
        dim: Handle,
        pos: abi::BlockPos,
        value: &[u8],
    ) -> Result<(), Status> {
        let f = self.0.write_block_entity.ok_or(Status::TOO_OLD)?;
        result(unsafe { f(dim, pos, abi::Bytes::borrowed(value)) })
    }
    /// 读单个方块容器的物品编号和数量 / Read the item ID and count in a block container slot.
    pub fn container_slot(
        self,
        dim: Handle,
        pos: abi::BlockPos,
        slot: i32,
    ) -> Result<abi::Item, Status> {
        let f = self.0.container_slot.ok_or(Status::TOO_OLD)?;
        read(|out| unsafe { f(dim, pos, slot, out) })
    }
    /// 写单个方块容器的槽位 / Write a block container slot.
    pub fn set_container_slot(
        self,
        dim: Handle,
        pos: abi::BlockPos,
        slot: i32,
        value: abi::Item,
    ) -> Result<(), Status> {
        let f = self.0.set_container_slot.ok_or(Status::TOO_OLD)?;
        result(unsafe { f(dim, pos, slot, value) })
    }
    /// 查询群系注册编号 / Get a biome registry ID.
    pub fn biome(self, dim: Handle, pos: abi::BlockPos) -> Result<u32, Status> {
        let f = self.0.biome.ok_or(Status::TOO_OLD)?;
        read(|out| unsafe { f(dim, pos, out) })
    }
    /// 查询指定高度图的首个空闲 Y / Get the first free Y for the given heightmap.
    pub fn heightmap(self, dim: Handle, x: i32, z: i32, kind: u8) -> Result<i32, Status> {
        let f = self.0.heightmap.ok_or(Status::TOO_OLD)?;
        read(|out| unsafe { f(dim, x, z, kind, out) })
    }

    /// 跟随实体跨岛和跨维度 / Follow an entity across islands and dimensions.
    pub fn run_on_entity(self, uuid: abi::Uuid, delay: u32, user: u64) -> Result<(), Status> {
        let f = self.0.run_on_entity.ok_or(Status::TOO_OLD)?;
        result(unsafe { f(uuid, delay, self.task(user)) })
    }
    /// 按持久身份查本岛实体 / Look up a local entity by UUID.
    pub fn entity_by_uuid(self, uuid: abi::Uuid) -> Result<Handle, Status> {
        let f = self.0.entity_by_uuid.ok_or(Status::TOO_OLD)?;
        read(|out| unsafe { f(uuid, out) })
    }
    /// 按运行时编号查本岛实体 / Look up a local entity by runtime ID.
    pub fn entity_by_id(self, id: i32) -> Result<Handle, Status> {
        let f = self.0.entity_by_id.ok_or(Status::TOO_OLD)?;
        read(|out| unsafe { f(id, out) })
    }
    /// 读取实体身份、类型和位置 / Read entity identity, type and position.
    pub fn entity_subject(self, entity: Handle) -> Result<abi::EntitySubject, Status> {
        let f = self.0.entity_subject.ok_or(Status::TOO_OLD)?;
        read(|out| unsafe { f(entity, out) })
    }
    /// 读取实体速度 / Read entity velocity.
    pub fn entity_velocity(self, entity: Handle) -> Result<abi::Velocity, Status> {
        let f = self.0.entity_velocity.ok_or(Status::TOO_OLD)?;
        read(|out| unsafe { f(entity, out) })
    }
    /// 设置实体速度 / Set entity velocity.
    pub fn set_entity_velocity(self, entity: Handle, value: abi::Velocity) -> Result<(), Status> {
        let f = self.0.set_entity_velocity.ok_or(Status::TOO_OLD)?;
        result(unsafe { f(entity, value) })
    }
    /// 移动本岛实体 / Move an entity within its island.
    pub fn set_entity_position(
        self,
        entity: Handle,
        location: abi::Location,
    ) -> Result<(), Status> {
        let f = self.0.set_entity_position.ok_or(Status::TOO_OLD)?;
        result(unsafe { f(entity, location) })
    }
    /// 转换本岛实体类型 / Convert the type of a local entity.
    pub fn set_entity_type(self, entity: Handle, kind: i32) -> Result<(), Status> {
        let f = self.0.set_entity_type.ok_or(Status::TOO_OLD)?;
        result(unsafe { f(entity, kind) })
    }
    /// 读取活体生命值 / Read a living entity's health.
    pub fn entity_health(self, entity: Handle) -> Result<f32, Status> {
        let f = self.0.entity_health.ok_or(Status::TOO_OLD)?;
        read(|out| unsafe { f(entity, out) })
    }
    /// 查询单个生物是否启用原版 AI。 / Read the inverse of NoAI.
    pub fn entity_ai(self, entity: Handle) -> Result<bool, Status> {
        let f = self.0.entity_ai.ok_or(Status::TOO_OLD)?;
        read(|out| unsafe { f(entity, out) }).map(|enabled| enabled == 1)
    }
    /// 只切换该生物的原版 AI，不冻结物理。 / Toggle AI, not physics.
    pub fn set_entity_ai(self, entity: Handle, enabled: bool) -> Result<(), Status> {
        let f = self.0.set_entity_ai.ok_or(Status::TOO_OLD)?;
        result(unsafe { f(entity, enabled.into()) })
    }
    /// 普通僵尸当前可攻击的玩家或生物，无有效目标时返回 None。
    /// Read the live target. Check `kind` against `abi::ATTACK_TARGET_PLAYER` or `abi::ATTACK_TARGET_MOB`.
    pub fn entity_target(self, entity: Handle) -> Result<Option<abi::AttackTarget>, Status> {
        let f = self.0.entity_target.ok_or(Status::TOO_OLD)?;
        let target: abi::AttackTarget = read(|out| unsafe { f(entity, out) })?;
        match target.kind {
            abi::ATTACK_TARGET_NONE => Ok(None),
            abi::ATTACK_TARGET_PLAYER | abi::ATTACK_TARGET_MOB => Ok(Some(target)),
            _ => Err(Status::INVALID),
        }
    }
    /// 请求普通僵尸改换目标，目标 UUID 在执行时重新解析。其他插件可以否决。
    /// Request a live target by UUID. This does not pin it against subsequent AI decisions.
    pub fn set_entity_target(self, entity: Handle, target: abi::Uuid) -> Result<(), Status> {
        let f = self.0.set_entity_target.ok_or(Status::TOO_OLD)?;
        result(unsafe { f(entity, target) })
    }
    /// 请求清除普通僵尸当前目标，之后仍可重新选敌。
    /// Clear the target through TargetChange. An already empty target is a no-op.
    pub fn clear_entity_target(self, entity: Handle) -> Result<(), Status> {
        let f = self.0.clear_entity_target.ok_or(Status::TOO_OLD)?;
        result(unsafe { f(entity) })
    }
    /// 设置活体生命值 / Set a living entity's health.
    pub fn set_entity_health(self, entity: Handle, value: f32) -> Result<(), Status> {
        let f = self.0.set_entity_health.ok_or(Status::TOO_OLD)?;
        result(unsafe { f(entity, value) })
    }
    /// 读取自定义名的文本组件 / Read the custom name as a JSON text component.
    pub fn entity_name(self, entity: Handle) -> Result<String, Status> {
        let f = self.0.entity_name.ok_or(Status::TOO_OLD)?;
        name(|out| unsafe { f(entity, out) })
    }
    /// 写入自定义名，空串清除 / Set a JSON text component or clear it with an empty string.
    pub fn set_entity_name(self, entity: Handle, value: &str) -> Result<(), Status> {
        let f = self.0.set_entity_name.ok_or(Status::TOO_OLD)?;
        result(unsafe { f(entity, abi::Str::borrowed(value)) })
    }
    /// 读取标签字符串数组 / Read the tags as a JSON array of strings.
    pub fn entity_tags(self, entity: Handle) -> Result<String, Status> {
        let f = self.0.entity_tags.ok_or(Status::TOO_OLD)?;
        name(|out| unsafe { f(entity, out) })
    }
    /// 添加或删除标签 / Add or remove a tag.
    pub fn set_entity_tag(self, entity: Handle, name: &str, present: u8) -> Result<(), Status> {
        let f = self.0.set_entity_tag.ok_or(Status::TOO_OLD)?;
        result(unsafe { f(entity, abi::Str::borrowed(name), present) })
    }
    /// 在本岛生成实体 / Spawn an entity on this island.
    pub fn spawn_entity(self, kind: i32, location: abi::Location) -> Result<Handle, Status> {
        let f = self.0.spawn_entity.ok_or(Status::TOO_OLD)?;
        read(|out| unsafe { f(kind, location, out) })
    }
    /// 永久移除本岛实体 / Permanently remove a local entity.
    pub fn remove_entity(self, entity: Handle) -> Result<(), Status> {
        let f = self.0.remove_entity.ok_or(Status::TOO_OLD)?;
        result(unsafe { f(entity) })
    }
    /// 上坐骑，零载具表示下坐骑 / Mount a vehicle or dismount with a zero vehicle.
    pub fn ride_entity(self, entity: Handle, vehicle: Handle) -> Result<(), Status> {
        let f = self.0.ride_entity.ok_or(Status::TOO_OLD)?;
        result(unsafe { f(entity, vehicle) })
    }
    /// 读取本插件本岛的独立随机源 / Draw from this plugin's island random stream.
    pub fn island_random(self) -> Result<u64, Status> {
        let f = self.0.island_random.ok_or(Status::TOO_OLD)?;
        read(|out| unsafe { f(out) })
    }
    /// 读取本岛插件槽 / Read a slot from this plugin's island storage.
    pub fn island_value(self, slot: u64) -> Result<String, Status> {
        let f = self.0.island_value.ok_or(Status::TOO_OLD)?;
        name(|out| unsafe { f(slot, out) })
    }
    /// 写入本岛插件槽 / Write a slot in this plugin's island storage.
    pub fn set_island_value(self, slot: u64, value: &str) -> Result<(), Status> {
        let f = self.0.set_island_value.ok_or(Status::TOO_OLD)?;
        result(unsafe { f(slot, abi::Str::borrowed(value)) })
    }

    /// 生命值 / health points.
    pub fn health(self, player: abi::Handle) -> Result<f32, Status> {
        let f = self.0.health.ok_or(Status::TOO_OLD)?;
        read(|out| unsafe { f(player, out) })
    }
    /// 设置生命值 / Set health points.
    pub fn set_health(self, player: abi::Handle, value: f32) -> Result<(), Status> {
        let f = self.0.set_health.ok_or(Status::TOO_OLD)?;
        result(unsafe { f(player, value) })
    }
    /// 饥饿及饱和度 / Food and saturation.
    pub fn food(self, player: abi::Handle) -> Result<abi::Food, Status> {
        let f = self.0.food.ok_or(Status::TOO_OLD)?;
        read(|out| unsafe { f(player, out) })
    }
    /// 设置饥饿及饱和度 / Set food and saturation.
    pub fn set_food(self, player: abi::Handle, value: abi::Food) -> Result<(), Status> {
        let f = self.0.set_food.ok_or(Status::TOO_OLD)?;
        result(unsafe { f(player, value) })
    }
    /// 等级、经验值及进度 / Level, total experience and progress.
    pub fn experience(self, player: abi::Handle) -> Result<abi::Experience, Status> {
        let f = self.0.experience.ok_or(Status::TOO_OLD)?;
        read(|out| unsafe { f(player, out) })
    }
    /// 设置经验 / Set experience.
    pub fn set_experience(self, player: abi::Handle, value: abi::Experience) -> Result<(), Status> {
        let f = self.0.set_experience.ok_or(Status::TOO_OLD)?;
        result(unsafe { f(player, value) })
    }
    /// 设置游戏模式 / Set game mode.
    pub fn set_game_mode(self, player: abi::Handle, mode: u8) -> Result<(), Status> {
        let f = self.0.set_game_mode.ok_or(Status::TOO_OLD)?;
        result(unsafe { f(player, mode) })
    }
    /// 查当前效果 / Read an active effect.
    pub fn effect(self, player: abi::Handle, effect: i32) -> Result<abi::MobEffect, Status> {
        let f = self.0.effect.ok_or(Status::TOO_OLD)?;
        read(|out| unsafe { f(player, effect, out) })
    }
    /// 施加效果 / Apply a status effect.
    pub fn add_effect(self, player: abi::Handle, value: abi::MobEffect) -> Result<(), Status> {
        let f = self.0.add_effect.ok_or(Status::TOO_OLD)?;
        result(unsafe { f(player, value) })
    }
    /// 移除效果，1.4 的宿主上 -1 是全部 / Remove a status effect; -1 removes all on a 1.4 host.
    pub fn remove_effect(self, player: abi::Handle, effect: i32) -> Result<(), Status> {
        let f = self.0.remove_effect.ok_or(Status::TOO_OLD)?;
        result(unsafe { f(player, effect) })
    }
    /// 踢出玩家 / Disconnect a player.
    pub fn kick(self, player: abi::Handle, reason: &str) -> Result<(), Status> {
        let f = self.0.kick.ok_or(Status::TOO_OLD)?;
        result(unsafe { f(player, abi::Str::borrowed(reason)) })
    }
    /// 发送标题与副标题。这个和下面三个一样，在线的玩家在哪座岛都送得到，不在线返回
    /// `NOT_OWNED`。 / Send title and subtitle. Like the next three it reaches an online player on
    /// any island and returns `NOT_OWNED` for anyone offline.
    pub fn title(self, player: abi::Handle, title: &str, subtitle: &str) -> Result<(), Status> {
        let f = self.0.title.ok_or(Status::TOO_OLD)?;
        result(unsafe {
            f(
                player,
                abi::Str::borrowed(title),
                abi::Str::borrowed(subtitle),
            )
        })
    }
    /// 发送动作栏 / Show action bar text.
    pub fn action_bar(self, player: abi::Handle, message: &str) -> Result<(), Status> {
        let f = self.0.action_bar.ok_or(Status::TOO_OLD)?;
        result(unsafe { f(player, abi::Str::borrowed(message)) })
    }
    /// 在玩家位置播放声音 / Play a sound at the player.
    pub fn sound(
        self,
        player: abi::Handle,
        sound: i32,
        volume: f32,
        pitch: f32,
    ) -> Result<(), Status> {
        let f = self.0.sound.ok_or(Status::TOO_OLD)?;
        result(unsafe { f(player, sound, volume, pitch) })
    }
    /// 在玩家位置显示粒子 / Show particles at the player.
    pub fn particles(self, player: abi::Handle, options: &str, count: i32) -> Result<(), Status> {
        let f = self.0.particles.ok_or(Status::TOO_OLD)?;
        result(unsafe { f(player, abi::Str::borrowed(options), count) })
    }
    /// 玩家背包格 0–40。部分岛状态返回 UNAVAILABLE，可改用 run_on_player。
    /// Read inventory slots 0–40. Use run_on_player when this callback returns UNAVAILABLE.
    pub fn inventory_slot(self, player: abi::Handle, slot: i32) -> Result<abi::Item, Status> {
        let f = self.0.inventory_slot.ok_or(Status::TOO_OLD)?;
        read(|out| unsafe { f(player, slot, out) })
    }
    /// 设置格子的编号和数量。同种物品保留组件。部分岛状态下改用 run_on_player。
    /// Set item and count, preserving components for the same item. Use run_on_player on UNAVAILABLE.
    pub fn set_inventory_slot(
        self,
        player: abi::Handle,
        slot: i32,
        value: abi::Item,
    ) -> Result<(), Status> {
        let f = self.0.set_inventory_slot.ok_or(Status::TOO_OLD)?;
        result(unsafe { f(player, slot, value) })
    }

    /// 玩家资料 / Owned player information.
    pub fn player(self, p: Handle) -> Result<abi::PlayerInfo, Status> {
        let f = self.0.player_info.ok_or(Status::TOO_OLD)?;
        read(|out| unsafe { f(p, out) })
    }
    /// 玩家名字 / Owned player name.
    pub fn player_name(self, p: Handle) -> Result<String, Status> {
        let f = self.0.player_name.ok_or(Status::TOO_OLD)?;
        name(|out| unsafe { f(p, out) })
    }
    /// 给本岛玩家打开原版内联对话框。 / Open a vanilla inline dialog for one local player.
    pub fn show_dialog(self, player: Handle, json: &str) -> Result<(), Status> {
        let f = self.0.show_dialog.ok_or(Status::TOO_OLD)?;
        result(unsafe { f(player, abi::Str::borrowed(json)) })
    }
    /// 发纯文本。零句柄广播。 / Send plain text; zero broadcasts.
    pub fn message(self, p: Handle, s: &str) -> Result<(), Status> {
        self.send(p, s, false)
    }
    /// 发文本组件。零句柄广播。 / Send a JSON component; zero broadcasts.
    pub fn message_json(self, p: Handle, s: &str) -> Result<(), Status> {
        self.send(p, s, true)
    }
    fn send(self, p: Handle, s: &str, json: bool) -> Result<(), Status> {
        let f = self.0.message.ok_or(Status::TOO_OLD)?;
        result(unsafe { f(p, abi::Str::borrowed(s), u8::from(json)) })
    }
    /// 本岛方块 / Read an owned block.
    pub fn read_block(self, dim: Handle, pos: abi::BlockPos) -> Result<Handle, Status> {
        let f = self.0.read_block.ok_or(Status::TOO_OLD)?;
        read(|out| unsafe { f(dim, pos, out) })
    }
    /// 经邻居更新路径写本岛方块 / Set an owned block with neighbour updates.
    pub fn write_block(self, dim: Handle, pos: abi::BlockPos, state: Handle) -> Result<(), Status> {
        let f = self.0.write_block.ok_or(Status::TOO_OLD)?;
        result(unsafe { f(dim, pos, state) })
    }
    /// 按注册名查默认状态，`stone` 就是 `minecraft:stone`。`find_block`、`block_name`、
    /// `parse_state`、`format_state`、`registry_id`、`registry_key` 查的是编在程序里的表，
    /// `on_load` 里、任何线程上都能用。
    ///
    /// Resolve a default block state; `stone` means `minecraft:stone`. `find_block`,
    /// `block_name`, `parse_state`, `format_state`, `registry_id` and `registry_key` look into
    /// compiled-in tables, so they also work in `on_load` and on any thread.
    pub fn find_block(self, s: &str) -> Result<Handle, Status> {
        let f = self.0.find_block.ok_or(Status::TOO_OLD)?;
        read(|out| unsafe { f(abi::Str::borrowed(s), out) })
    }
    /// 方块状态的注册名 / Registry name of a state.
    pub fn block_name(self, state: Handle) -> Result<String, Status> {
        let f = self.0.block_name.ok_or(Status::TOO_OLD)?;
        name(|out| unsafe { f(state, out) })
    }
    /// 当前全局刻 / Global game tick.
    pub fn game_tick(self) -> Result<i64, Status> {
        let f = self.0.game_tick.ok_or(Status::TOO_OLD)?;
        read(|out| unsafe { f(out) })
    }
    /// 在线程池执行任务。 / Execute a task on a background worker.
    pub fn run_async(self, user: u64) -> Result<(), Status> {
        let run = self.0.run_async.ok_or(Status::TOO_OLD)?;
        result(unsafe { run(self.task(user)) })
    }

    pub(crate) fn task(self, user: u64) -> abi::Task {
        abi::Task {
            call: Some(self.1.task),
            retired: Some(self.1.retired),
            user,
        }
    }
    /// 请求传送；落地后的 on_task 在玩家岛上执行，作废后的 on_retired 在主控执行。
    /// Request a teleport. Arrival calls on_task on the player's island, retirement calls on_retired on the master.
    pub fn request_teleport(
        self,
        player: Handle,
        location: abi::Location,
        yaw: f32,
        pitch: f32,
        user: u64,
    ) -> Result<(), Status> {
        let f = self.0.request_teleport.ok_or(Status::TOO_OLD)?;
        result(unsafe { f(player, location, yaw, pitch, self.task(user)) })
    }
    /// 主控延时任务 / Delayed master callback.
    pub fn run_global(self, delay: u32, user: u64) -> Result<(), Status> {
        let f = self.0.run_global.ok_or(Status::TOO_OLD)?;
        result(unsafe { f(delay, self.task(user)) })
    }
    /// 在到期时拥有区块的岛上执行 / Run on the chunk owner at the due tick.
    pub fn run_at(self, dim: Handle, x: i32, z: i32, delay: u32, user: u64) -> Result<(), Status> {
        let f = self.0.run_at.ok_or(Status::TOO_OLD)?;
        result(unsafe { f(dim, x, z, delay, self.task(user)) })
    }
    /// 跟随玩家跨岛或跨维度 / Follow a player across islands and dimensions.
    pub fn run_on_player(self, p: abi::Uuid, delay: u32, user: u64) -> Result<(), Status> {
        let f = self.0.run_on_player.ok_or(Status::TOO_OLD)?;
        result(unsafe { f(p, delay, self.task(user)) })
    }
}
/// 列表里展示的玩家。 / A displayed player sample.
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct StatusPlayer {
    /// 显示名 / Display name.
    pub name: String,
    /// 标准 UUID 字符串 / UUID string.
    pub id: String,
}
/// 服务器列表里的一行。写回时，值是 `None` 的字段保持原样。
///
/// The server's entry in the multiplayer list. A field that is `None` when written back stays
/// as it was.
///
/// ```no_run
/// # use bamboo_plugin::{Event, Status};
/// # fn listed(event: &mut Event<'_>) -> Result<(), Status> {
/// let mut listing = event.server_list()?;
/// listing.description = Some(r#"{"text":"维护中","color":"gold"}"#.into());
/// listing.version = Some("晚上八点再来".into());
/// listing.protocol = Some(-1); // 和客户端不同时，人数那一栏换成红色的 version
/// event.set_server_list(&listing)
/// # }
/// ```
///
/// 以前写 `ServerList { motd, online, sample }` 的插件，换成 [`ServerList::new`]，意思不变。
/// 没有 `Default`：空介绍和 0 人也算改了，只想改一项时从 `server_list()` 读出来的改起。
///
/// Plugins that wrote `ServerList { motd, online, sample }` call [`ServerList::new`] instead,
/// with the same meaning. There is no `Default`: an empty description and zero players count as
/// changes. To change one field, start from what `server_list()` returned.
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct ServerList {
    /// 介绍文字，可以用 `§` 颜色。当前的介绍是组件时，这里是它压平以后的文字。
    /// The description as text; `§` colours work. For a component, its plain text.
    pub motd: String,
    /// 显示人数 / Displayed online count.
    pub online: i32,
    /// 鼠标停在人数上时显示的玩家 / Players shown when hovering over the count.
    pub sample: Vec<StatusPlayer>,
    /// 写成 JSON 文本组件的介绍。它和 `motd` 是同一行字，改了哪个就用哪个，都改了用它。
    /// The description as a JSON text component. It is the same line as `motd`: the one you
    /// change is used, or this one when you change both.
    #[serde(default, with = "component", skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// 显示的人数上限，不影响真正能进几个人。 / Displayed player limit; joining is unaffected.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max: Option<i32>,
    /// 版本名。`protocol` 和客户端的不同时，用红字显示在人数的位置。
    /// Version name, shown in red in place of the count when `protocol` differs from the client's.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    /// 协议号 / Protocol number.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub protocol: Option<i32>,
    /// 图标：`data:image/png;base64,` 开头的 64×64 PNG，空串是不显示图标。
    /// The icon as a 64x64 PNG behind `data:image/png;base64,`. An empty string removes it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub favicon: Option<String>,
    /// 只读：客户端的协议号。 / Read-only: the client's protocol number.
    #[serde(skip_serializing)]
    pub client_protocol: Option<i32>,
    /// 只读：玩家填的域名或地址，不带端口。 / Read-only: the host the player typed, without port.
    #[serde(skip_serializing)]
    pub host: Option<String>,
    /// 只读：客户端的 IP。 / Read-only: the client's IP.
    #[serde(skip_serializing)]
    pub address: Option<String>,
}

impl ServerList {
    /// 换掉介绍、人数和名单，别的保持原样。
    /// Replaces the description, the count and the sample, and leaves the rest as it was.
    ///
    /// ```no_run
    /// # use bamboo_plugin::{Event, ServerList, Status};
    /// # fn listed(event: &mut Event<'_>) -> Result<(), Status> {
    /// event.set_server_list(&ServerList::new("§6维护中", 0, Vec::new()))
    /// # }
    /// ```
    pub fn new(motd: impl Into<String>, online: i32, sample: Vec<StatusPlayer>) -> Self {
        Self {
            motd: motd.into(),
            online,
            sample,
            description: None,
            max: None,
            version: None,
            protocol: None,
            favicon: None,
            client_protocol: None,
            host: None,
            address: None,
        }
    }
}

/// 介绍在列表里是一段组件，给插件的是它的 JSON 文字。
/// The description is a component inside the listing and JSON text for plugins.
mod component {
    use serde::{Deserialize, Deserializer, Serialize, Serializer, de, ser};
    use serde_json::Value;

    pub(super) fn serialize<S: Serializer>(
        text: &Option<String>,
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        let value: Option<Value> = text
            .as_deref()
            .map(serde_json::from_str)
            .transpose()
            .map_err(ser::Error::custom)?;
        value.serialize(serializer)
    }

    pub(super) fn deserialize<'de, D: Deserializer<'de>>(
        deserializer: D,
    ) -> Result<Option<String>, D::Error> {
        let value = Option::<Value>::deserialize(deserializer)?;
        value
            .map(|value| serde_json::to_string(&value))
            .transpose()
            .map_err(de::Error::custom)
    }
}

/// 仅在本次回调内有效的书页。 / Book pages borrowed for the current callback.
#[derive(Clone, Copy, Debug)]
pub struct BookPages<'a>(&'a [abi::Str]);

impl<'a> BookPages<'a> {
    /// 书页数。 / Page count.
    pub fn len(self) -> usize {
        self.0.len()
    }

    /// 是否没有书页。 / Whether the book has no pages.
    pub fn is_empty(self) -> bool {
        self.0.is_empty()
    }

    /// 从零开始读取一页。 / Read a page by zero-based index.
    pub fn get(self, index: usize) -> Option<&'a str> {
        // 只有回调解码能构造本视图，页面与数组的借用期相同。
        // Only callback decoding constructs this view. Text and array share a lifetime.
        unsafe { self.0.get(index)?.as_str() }
    }
}

/// 事件的只读载荷。以后的版本会加新的事件，`match` 时留一条 `_ =>`。
/// Read-only event payload. Later versions add events, so keep a `_ =>` arm when matching.
#[derive(Clone, Copy, Debug)]
#[non_exhaustive]
pub enum EventData<'a> {
    /// 通道名和原始字节 / Channel and raw payload.
    PluginMessage(&'a str, &'a [u8]),
    /// 准入检查的身份和上一个监听器给的原因。 / Login identity and current refusal reason.
    PreLogin {
        uuid: abi::Uuid,
        name: &'a str,
        address: &'a str,
        reason: &'a str,
    },
    /// 当前列表响应。 / Current listing.
    ServerListPing(&'a str),
    /// 进服 / Join.
    Join,
    /// 退出 / Quit.
    Quit,
    /// 聊天正文 / Chat body.
    Chat(&'a str),
    /// 命令原文 / Command input.
    Command(&'a str),
    /// 本地控制台的命令原文 / Local console command input.
    ConsoleCommand(&'a str),
    /// 修改前状态 / State before breaking.
    Break(Handle, abi::BlockPos, Handle),
    /// 维度、实际位置、原状态、拟放状态 / Dimension, target, previous and proposed states.
    Place(Handle, abi::BlockPos, Handle, Handle),
    /// 装桶 / BucketFill.
    BucketFill(abi::BucketFill),
    /// 倒桶 / BucketEmpty.
    BucketEmpty(abi::BucketEmpty),
    /// 对方块交互 / UseBlock.
    UseBlock(abi::UseBlock),
    /// 对空气交互 / UseAir.
    UseAir(abi::UseAir),
    /// 对实体交互 / UseEntity.
    UseEntity(abi::UseEntity),
    /// 修改告示牌 / SignEdit.
    SignEdit(Handle, abi::BlockPos, u8, [&'a str; 4]),
    /// 跨方块移动 / MoveBlock.
    MoveBlock(abi::MoveBlock),
    /// 跨区块移动 / MoveChunk.
    MoveChunk(abi::MoveChunk),
    /// 玩家传送 / PlayerTeleport.
    PlayerTeleport(abi::PlayerTeleport),
    /// 换维度 / ChangeDimension.
    ChangeDimension(abi::ChangeDimension),
    /// 玩家重生 / PlayerRespawn.
    PlayerRespawn(abi::PlayerRespawn),
    /// 切换游戏模式 / ChangeGameMode.
    ChangeGameMode(abi::ChangeGameMode),
    /// 玩家死亡 / PlayerDeath.
    PlayerDeath(abi::PlayerDeath),
    /// 玩家受伤 / PlayerHurt.
    PlayerHurt(abi::PlayerHurt),
    /// 饥饿变化 / FoodChange.
    FoodChange(abi::FoodChange),
    /// 经验变化 / ExperienceChange.
    ExperienceChange(abi::ExperienceChange),
    /// 切换手持格 / HeldSlotChange.
    HeldSlotChange(abi::HeldSlotChange),
    /// 完成消耗 / ItemConsume.
    ItemConsume(abi::ItemConsume),
    /// 拖拽物品 / InventoryDrag.
    InventoryDrag(abi::InventoryDrag, &'a [u8]),
    /// 取合成结果 / CraftResult.
    CraftResult(abi::CraftResult),
    /// 驯服成功前 / EntityTame.
    EntityTame(abi::EntityTame),
    /// 幼体出生前 / EntityBreed.
    EntityBreed(abi::EntityBreed),
    /// 弹射物命中 / ProjectileHit.
    ProjectileHit(abi::ProjectileHit),
    /// 攻击目标变化 / TargetChange.
    TargetChange(abi::TargetChange),
    /// 骑乘关系变化 / EntityRide.
    EntityRide(abi::EntityRide),
    /// 点击物品栏 / InventoryClick.
    InventoryClick(abi::InventoryClick),
    /// 打开容器 / ContainerOpen.
    ContainerOpen(abi::ContainerOpen),
    /// 关闭容器 / ContainerClose.
    ContainerClose(abi::ContainerClose),
    /// 丢物品 / ItemDrop.
    ItemDrop(abi::ItemDrop),
    /// 捡物品 / ItemPickup.
    ItemPickup(abi::ItemPickup),
    /// 实体生成 / EntitySpawn.
    EntitySpawn(abi::EntitySpawn),
    /// 实体移除 / EntityRemove.
    EntityRemove(abi::EntityRemove),
    /// 实体受伤 / EntityHurt.
    EntityHurt(abi::EntityHurt),
    /// 实体死亡 / EntityDeath.
    EntityDeath(abi::EntityDeath),
    /// 玩家攻击实体 / PlayerAttackEntity.
    PlayerAttackEntity(abi::PlayerAttackEntity),
    /// ChunkDelivered / ChunkDelivered.
    ChunkDelivered(abi::ChunkDelivered),
    /// ChunkReclaimed / ChunkReclaimed.
    ChunkReclaimed(abi::ChunkReclaimed),
    /// WeatherChange / WeatherChange.
    WeatherChange(abi::WeatherChange),
    /// TimeJump / TimeJump.
    TimeJump(abi::TimeJump),
    /// WorldSave / WorldSave.
    WorldSave(abi::WorldSave),
    /// DatapackReload / DatapackReload.
    DatapackReload(abi::DatapackReload),
    /// 爆炸毁方块前，格列表用 [`Api::event_blocks`] 读写 / Explosion; cells via [`Api::event_blocks`].
    BlockExplode(abi::BlockExplode),
    /// 活塞推拉前：事件、被推动的格、被打掉的格 / Piston move with its moved and destroyed cells.
    PistonMove(
        abi::PistonMove,
        crate::world_events::Positions<'a>,
        crate::world_events::Positions<'a>,
    ),
    /// 流体流入前 / FluidFlow.
    FluidFlow(abi::FluidFlow),
    /// 火烧毁方块前 / BlockBurn.
    BlockBurn(abi::BlockBurn),
    /// 火蔓延前 / FireSpread.
    FireSpread(abi::FireSpread),
    /// 随机刻生长前 / BlockGrow.
    BlockGrow(abi::BlockGrow),
    /// 蔓延到别的格前 / BlockSpread.
    BlockSpread(abi::BlockSpread),
    /// 树叶消失前 / LeavesDecay.
    LeavesDecay(abi::LeavesDecay),
    /// 方块形成前 / BlockForm.
    BlockForm(abi::BlockForm),
    /// 方块消退前 / BlockFade.
    BlockFade(abi::BlockFade),
    /// 实体改方块前 / EntityChangeBlock.
    EntityChangeBlock(abi::EntityChangeBlock),
    /// 骨粉催熟后；格列表用 [`crate::Api::event_blocks`] 读写 / BlockFertilize.
    BlockFertilize(abi::BlockFertilize),
    /// 耕地湿度变化前 / MoistureChange.
    MoistureChange(abi::MoistureChange),
    /// 海绵吸水前；格列表用 [`crate::Api::event_blocks`] 读写 / SpongeAbsorb.
    SpongeAbsorb(abi::SpongeAbsorb),
    /// 炼药锅变化前 / CauldronLevelChange.
    CauldronLevelChange(abi::CauldronLevelChange),
    /// 龙蛋传送前 / BlockTeleport.
    BlockTeleport(abi::BlockTeleport),
    /// 方块被点着前 / BlockIgnite.
    BlockIgnite(abi::BlockIgnite),
    /// TNT 被点燃前 / TntPrime.
    TntPrime(abi::TntPrime),
    /// 树或大型蘑菇长成后；格列表用 [`crate::Api::event_blocks`] 读写 / StructureGrow.
    StructureGrow(abi::StructureGrow),
    /// 流体原地变高变低或干涸前 / FluidLevelChange.
    FluidLevelChange(abi::FluidLevelChange),
    /// 发射器或投掷器发出物品前 / BlockDispense.
    BlockDispense(abi::BlockDispense),
    /// 熔炉烧掉一个燃料前；燃烧刻数用 [`crate::Api::event_amount`] 读写 / FurnaceBurn.
    FurnaceBurn(abi::FurnaceBurn),
    /// 熔炉或营火烧好一件前 / BlockCook.
    BlockCook(abi::BlockCook),
    /// 酿造台酿好前 / Brew.
    Brew(abi::Brew),
    /// 漏斗或投掷器在容器间搬一件物品前 / InventoryMoveItem.
    InventoryMoveItem(abi::InventoryMoveItem),
    /// 音符盒奏响前 / NotePlay.
    NotePlay(abi::NotePlay),
    /// 钟被敲响前 / BellRing.
    BellRing(abi::BellRing),
    /// 方块收到游戏事件前 / BlockReceiveGameEvent.
    BlockReceiveGameEvent(abi::BlockReceiveGameEvent),
    /// 方块掉经验前；经验值用 [`crate::Api::event_amount`] 读写 / BlockExp.
    BlockExp(abi::BlockExp),
    /// 传送门或末地平台生成前 / PortalCreate.
    PortalCreate(abi::PortalCreate),
    /// 方块掉落物生成前；列表用 [`crate::Api::event_items`] 读写 / BlockDropItem.
    BlockDropItem(abi::BlockDropItem),
    /// 开始烧一件前；总刻数用 [`crate::Api::event_amount`] 读写 / CookStart.
    CookStart(abi::CookStart),
    /// 取出熔炉成品、拿经验前；经验用 [`crate::Api::event_amount`] 读写 / FurnaceExtract.
    FurnaceExtract(abi::FurnaceExtract),
    /// 酿造台吃燃料前；补上的次数用 [`crate::Api::event_amount`] 读写 / BrewingFuel.
    BrewingFuel(abi::BrewingFuel),
    /// 漏斗或漏斗矿车吸地上物品前 / InventoryPickupItem.
    InventoryPickupItem(abi::InventoryPickupItem),
    /// 发射器给实体穿装备前 / BlockDispenseArmor.
    BlockDispenseArmor(abi::BlockDispenseArmor),
    /// 发射器剪实体前 / BlockShearEntity.
    BlockShearEntity(abi::BlockShearEntity),
    /// 合成器合成前；成品用 [`crate::Api::event_items`] 读写 / CrafterCraft.
    CrafterCraft(abi::CrafterCraft),
    /// 堆肥桶收下一件物品前；层数用 [`crate::Api::event_amount`] 读写 / CompostItem.
    CompostItem(abi::CompostItem),
    /// 刷怪笼或试炼刷怪笼刷出一只前 / SpawnerSpawn.
    SpawnerSpawn(abi::SpawnerSpawn),
    /// 信标给一个玩家加效果前 / BeaconEffect.
    BeaconEffect(abi::BeaconEffect),
    /// 宝库或试炼刷怪笼弹出奖励前；奖励用 [`crate::Api::event_items`] 读写 / BlockDispenseLoot.
    BlockDispenseLoot(abi::BlockDispenseLoot),
    /// 宝库换状态前 / VaultChangeState.
    VaultChangeState(abi::VaultChangeState),
    /// 监守者或悦灵收下一次振动前 / EntityReceiveGameEvent.
    EntityReceiveGameEvent(abi::EntityReceiveGameEvent),
    /// 玩家开始挖一格前 / BlockDamage.
    BlockDamage(abi::BlockDamage),
    /// 玩家中途放弃挖一格 / BlockDamageAbort.
    BlockDamageAbort(abi::BlockDamageAbort),
    /// 放方块前的能否放置判断 / BlockCanBuild.
    BlockCanBuild(abi::BlockCanBuild),
    /// 玩家右键收获方块前 / PlayerHarvestBlock.
    PlayerHarvestBlock(abi::PlayerHarvestBlock),
    /// 玩家剪实体前 / PlayerShearEntity.
    PlayerShearEntity(abi::PlayerShearEntity),
    /// 抛竿、浮漂刻和收竿 / PlayerFish.
    PlayerFish(abi::PlayerFish),
    /// 玩家上床前 / PlayerBedEnter.
    PlayerBedEnter(abi::PlayerBedEnter),
    /// 玩家下床时 / PlayerBedLeave.
    PlayerBedLeave(abi::PlayerBedLeave),
    /// 实体引发的爆炸开始前 / ExplosionPrime.
    ExplosionPrime(abi::ExplosionPrime),
    /// 非玩家实体穿过传送门前 / EntityPortal.
    EntityPortal(abi::EntityPortal),
    /// 玩家切换潜行、疾跑或飞行前 / PlayerToggle.
    PlayerToggle(abi::PlayerToggle),
    /// 玩家交换主副手物品前 / PlayerSwapHands.
    PlayerSwapHands(abi::PlayerSwapHands),
    /// 玩家物品掉耐久前 / PlayerItemDamage.
    PlayerItemDamage(abi::PlayerItemDamage),
    /// 玩家物品用坏了 / PlayerItemBreak.
    PlayerItemBreak(abi::PlayerItemBreak),
    /// 生物捡起地上的物品前 / EntityPickupItem.
    EntityPickupItem(abi::EntityPickupItem),
    /// 非玩家实体自己传送前 / EntityTeleport.
    EntityTeleport(abi::EntityTeleport),
    /// 玩家或实体着火前 / EntityCombust.
    EntityCombust(abi::EntityCombust),
    /// 掉落物到期前 / Before a ground item expires.
    ItemDespawn(abi::ItemDespawn),
    /// 掉落物合并前 / Before two ground items merge.
    ItemMerge(abi::ItemMerge),
    /// 玩家或生物复生前 / Before a player or mob is saved from death.
    EntityResurrect(abi::EntityResurrect),
    /// 经验修补前，修补量用 [`crate::Api::event_amount`] 读写 / Before mending, with editable repair amount.
    PlayerItemMend(abi::PlayerItemMend),
    /// 创造模式设槽或拖出 / Creative slot write or drop.
    InventoryCreative(abi::InventoryCreative),
    /// 玩家挥空 / Player punches the air.
    PlayerAnimation(abi::PlayerAnimation),
    /// 附魔台确认附魔 / Before applying a table enchantment.
    EnchantItem(abi::EnchantItem),
    /// 选择商人报价 / Merchant offer selection.
    TradeSelect(abi::TradeSelect),
    /// 玩家与商人成交 / Player trade.
    PlayerTrade(abi::PlayerTrade),
    /// 选择切石配方 / Select a stonecutting recipe.
    StonecutterSelect(abi::StonecutterSelect),
    /// 选择织布图案 / Select a loom pattern.
    LoomSelect(abi::LoomSelect),
    /// 工作站结果预览 / Workstation result preview.
    PrepareResult(abi::PrepareResult),
    /// 学习配方 / Learn a recipe.
    RecipeDiscover(abi::RecipeDiscover),
    /// 配方书摆料 / Recipe book placement.
    RecipeBookClick(abi::RecipeBookClick),
    /// 附魔选项预览 / Enchantment offers.
    PrepareEnchant(abi::PrepareEnchant),
    /// 取讲台书 / Take a lectern book.
    LecternTake(abi::LecternTake),
    /// 编辑书页或签名 / Edit or sign a book.
    BookEdit {
        /// 快捷栏 0–8 或副手 40。 / Hotbar 0–8 or offhand 40.
        slot: i32,
        /// 仅签名时有书名。 / Title only when signing.
        title: Option<&'a str>,
        /// 书页。 / Pages.
        pages: BookPages<'a>,
    },
    /// 有效移动或转向，可取消 / Cancellable validated movement or rotation.
    PlayerMove(abi::PlayerMove),
    /// 查询容器后、尝试搬运前可取消 / Cancellable after a container lookup before transfer.
    InventorySearch(abi::InventorySearch),
    /// 游戏中客户端设置变化，只读 / Changed client settings in play, read only.
    ClientOptions(abi::ClientOptions, &'a str),
    /// 游戏中语言变化，只读 / Language changed in play, read only.
    LocaleChange(&'a str, &'a str),
    /// 游戏中资源包回应，只读 / Resource pack reply in play, read only.
    ResourcePackStatus(abi::ResourcePackStatus),
    /// 客户端输入变化，只读 / Changed client input, read only.
    PlayerInput(abi::PlayerInput),
    /// 地面起跳前可取消 / Cancellable before a ground jump.
    PlayerJump(abi::PlayerJump),
    /// 已提交踢出，退出前只读 / Committed kick before quit, read only.
    PlayerKick(&'a [u8]),
    /// 授予新判据前可取消 / Cancellable before granting a new criterion.
    AdvancementCriterion(&'a str, &'a str),
    /// 完成进度后发奖励前只读 / Read only after completion before rewards.
    AdvancementDone(&'a str),
    /// 登记告示牌编辑者之前 / Before authorizing a sign editor.
    PlayerOpenSign(abi::PlayerOpenSign),
    /// 写入冷却前可取消 / Cancellable before setting a cooldown.
    PlayerItemCooldown(i32, i32, &'a str),
    /// 玩家系绳或转移牵引者前 / Before attaching or transferring a lead.
    PlayerLeashEntity(abi::PlayerLeashEntity),
    /// 玩家解开或剪断绳子前 / Before a player unties or cuts a lead.
    PlayerUnleashEntity(abi::PlayerUnleashEntity),
    /// 实体刻中牵引关系即将失效，只读 / Read only before a leash breaks during a tick.
    EntityUnleash(abi::EntityUnleash),
    /// 玩家或生物状态效果变化前 / Before a player or mob effect changes.
    EntityPotionEffect(abi::EntityPotionEffect),
    /// 击退前，可取消 / Before knockback, cancellable.
    EntityKnockback(abi::EntityKnockback),
    /// 实体掉落一堆物品前，可取消 / Before an entity drops a stack, cancellable.
    EntityDropItem(abi::EntityDropItem),
    /// 切换滑翔前，可取消 / Before gliding changes, cancellable.
    EntityToggleGlide(abi::EntityToggleGlide),
    /// 切换游泳前，可取消 / Before swimming changes, cancellable.
    EntityToggleSwim(abi::EntityToggleSwim),
    /// 触发压力板或绊线前，可取消 / Before triggering a plate or wire, cancellable.
    EntityInteract(abi::EntityInteract),
    /// 更改展示框内容前，可取消 / Before editing a frame, cancellable.
    PlayerItemFrameChange(abi::PlayerItemFrameChange),
    /// 使用命名牌前，可取消 / Before applying a name tag, cancellable.
    PlayerNameEntity(abi::Handle, &'a str),
    /// 激流释放前，可取消 / Before riptide, cancellable.
    PlayerRiptide(abi::PlayerRiptide),
    /// 烟花助推前，可取消 / Before boosting, cancellable.
    PlayerElytraBoost(abi::PlayerElytraBoost),
    /// 护甲同步时，只读 / Armor change at sync, read only.
    PlayerArmorChange(abi::PlayerArmorChange),
    /// 设置个人重生点前，可取消 / Before setting a personal spawn, cancellable.
    PlayerSetSpawn(abi::PlayerSetSpawn),
    /// 停止使用物品，只读 / Stopped using an item, read only.
    PlayerStopUsingItem(abi::PlayerStopUsingItem),
    /// 喷溅前，可取消 / Before splashing, cancellable.
    PotionSplash(abi::PotionSplash),
    /// 滞留药水破碎前，可取消 / Before a lingering splash, cancellable.
    LingeringPotionSplash(abi::LingeringPotionSplash),
    /// 云施加效果前逐个询问，可取消 / Before cloud application per target, cancellable.
    AreaEffectCloudApply(abi::AreaEffectCloudApply),
    /// 经验瓶撒经验前，可取消 / Before experience is awarded, cancellable.
    ExpBottle(abi::ExpBottle),
    /// 烟花爆炸前，可取消 / Before firework explosion, cancellable.
    FireworkExplode(abi::FireworkExplode),
    /// 玩家放下实体前，可取消 / Before entity placement, cancellable.
    EntityPlace(abi::EntityPlace),
    /// 给羊染色前，可取消 / Before dyeing wool, cancellable.
    SheepDyeWool(abi::SheepDyeWool),
    /// 长毛前，可取消 / Before wool regrowth, cancellable.
    SheepRegrowWool(abi::SheepRegrowWool),
    /// 分裂前，可取消 / Before splitting, cancellable.
    SlimeSplit(abi::SlimeSplit),
    /// 雷击充能前，可取消 / Before lightning charges a creeper, cancellable.
    CreeperPower(abi::CreeperPower),
    /// 雷击转化猪前，可取消 / Before lightning converts a pig, cancellable.
    PigZap(abi::PigZap),
    /// 炽足兽冷热变化前，可取消 / Before strider temperature changes, cancellable.
    StriderTemperatureChange(abi::StriderTemperatureChange),
    /// 蝙蝠切换休息前，可取消 / Before a bat toggles rest, cancellable.
    BatToggleSleep(abi::BatToggleSleep),
    /// 猪灵抛出交易物前，可取消 / Before barter rewards, cancellable.
    PiglinBarter(abi::PiglinBarter),
    /// 村民转职前，可取消 / Before changing profession, cancellable.
    VillagerCareerChange(abi::VillagerCareerChange),
    /// 商人获得交易前，可取消 / Before acquiring an offer, cancellable.
    VillagerAcquireTrade(abi::VillagerAcquireTrade),
    /// 补货前，可取消 / Before replenishing an offer, cancellable.
    VillagerReplenishTrade(abi::VillagerReplenishTrade),
    /// 骑马起跳前，可取消 / Before a mounted jump, cancellable.
    HorseJump(abi::HorseJump),
    /// 动物进入求爱前，可取消 / Before entering love mode, cancellable.
    EntityEnterLoveMode(abi::EntityEnterLoveMode),
    /// 释放法术前，可取消 / Before casting, cancellable.
    EntitySpellCast(abi::EntitySpellCast),
    /// 惯用手变更，只读 / Preferred hand changed, read only.
    PlayerChangedMainHand(abi::PlayerChangedMainHand),
    /// 取用弹药前，可取消 / Before drawing ammunition, cancellable.
    PlayerReadyArrow(abi::PlayerReadyArrow),
    /// 施加速度前，可取消 / Before applying velocity, cancellable.
    PlayerVelocity(abi::PlayerVelocity),
    /// 放入或取出盆栽前，可取消 / Before planting or emptying a flower pot, cancellable.
    PlayerFlowerPotManipulate(abi::PlayerFlowerPotManipulate),
    /// 玩家生命值变化，只读 / Health changed on a player, read only.
    PlayerHealthChange(abi::PlayerHealthChange),
    /// 玩家吸收生命值变化，只读 / Absorption changed on a player, read only.
    PlayerAbsorptionChange(abi::PlayerAbsorptionChange),
    /// 玩家氧气值变化，只读 / Air supply changed on a player, read only.
    PlayerAirChange(abi::PlayerAirChange),
    /// 玩家冻结刻数变化，只读 / Frozen ticks changed on a player, read only.
    PlayerFreezeChange(abi::PlayerFreezeChange),
    /// 玩家着火状态变化，只读 / Burning state changed on a player, read only.
    PlayerBurningChange(abi::PlayerBurningChange),
    /// 玩家经验等级变化，只读 / Experience level changed on a player, read only.
    PlayerLevelChange(abi::PlayerLevelChange),
    /// 玩家饱和度变化，只读 / Saturation changed on a player, read only.
    PlayerSaturationChange(abi::PlayerSaturationChange),
    /// 玩家消耗度变化，只读 / Exhaustion changed on a player, read only.
    PlayerExhaustionChange(abi::PlayerExhaustionChange),
    /// 玩家着地状态变化，只读 / Grounded state changed on a player, read only.
    PlayerGroundChange(abi::PlayerGroundChange),
    /// 玩家持物变化，只读 / Held stack changed, read only.
    PlayerHandChange(abi::PlayerHandChange),
    /// 玩家属性变化，只读 / Player attribute changed, read only.
    PlayerAttributeChange(abi::PlayerAttributeChange),
    /// 生物生命值变化，只读 / Health changed on a mob, read only.
    EntityHealthChange(abi::EntityHealthChange),
    /// 生物氧气值变化，只读 / Air supply changed on a mob, read only.
    EntityAirChange(abi::EntityAirChange),
    /// 生物冻结刻数变化，只读 / Frozen ticks changed on a mob, read only.
    EntityFreezeChange(abi::EntityFreezeChange),
    /// 生物着火状态变化，只读 / Burning state changed on a mob, read only.
    EntityBurningChange(abi::EntityBurningChange),
    /// 生物着地状态变化，只读 / Grounded state changed on a mob, read only.
    EntityGroundChange(abi::EntityGroundChange),
    /// 生物攻击姿态变化，只读 / Aggressive stance changed on a mob, read only.
    EntityAggressionChange(abi::EntityAggressionChange),
    /// 生物幼年状态变化，只读 / Baby state changed on a mob, read only.
    EntityBabyChange(abi::EntityBabyChange),
    /// 生物入水状态变化，只读 / Water contact changed on a mob, read only.
    EntityWaterChange(abi::EntityWaterChange),
    /// 生物身上箭矢数量变化，只读 / Embedded arrows changed on a mob, read only.
    EntityArrowCountChange(abi::EntityArrowCountChange),
    /// 生物身上蜂针数量变化，只读 / Embedded stingers changed on a mob, read only.
    EntityStingerCountChange(abi::EntityStingerCountChange),
    /// 生物行为标志变化，只读 / Mob flags changed on a mob, read only.
    EntityFlagsChange(abi::EntityFlagsChange),
    /// 生物装备变化，只读 / Mob equipment changed, read only.
    EntityEquipmentChange(abi::EntityEquipmentChange),
    /// 生物属性变化，只读 / Mob attribute changed, read only.
    EntityAttributeChange(abi::EntityAttributeChange),
    /// 战利品和装备算好、掉出来之前，玩家也问；物品用 [`Api::event_item_copy`] 和
    /// [`Api::set_event_item_copies`]，经验用 [`Api::event_amount`] / Loot is rolled but not yet
    /// dropped, players included; items through the item copies, experience through the amount.
    EntityDrops(abi::EntityDrops),
    /// 扣完血之后，玩家和生物都有，只读 / After health was lost, for players and mobs, read only.
    EntityDamaged(abi::EntityDamaged),
    /// 带着本插件持久键的实体随区块载入，只读 / An entity carrying your persistent keys was loaded, read only.
    EntityLoaded(abi::EntityLoaded),
    /// 点了对话框或聊天里 `你的插件ID:…` 的自定义点击：编号和 NBT，只读 / A custom click under
    /// your plugin's namespace with its ID and NBT payload, read only.
    CustomClick(&'a str, &'a [u8]),
    /// 点了自己开的窗口，可取消 / A click in your window, cancellable.
    WindowClick(abi::WindowClick),
    /// 自己开的窗口关了，还能 [`Api::window_item`]，只读 / Your window closed, slots still readable.
    WindowClose(abi::WindowClose),
    /// 血量归零、图腾没救下来、还没进死亡流程；取消就停在 1 点血 / Health reached zero before the
    /// death sequence; cancel to stay at one health.
    PlayerDying(abi::PlayerDying),
    /// 进出、死亡、进度的广播发出之前，可取消；换字用 [`Api::set_event_text`] / Before a join,
    /// quit, death or advancement message, cancellable; replace it with [`Api::set_event_text`].
    Announcement {
        /// `ANNOUNCE_*`。 / `ANNOUNCE_*`.
        kind: u32,
        /// 玩家 UUID。 / Player UUID.
        uuid: abi::Uuid,
        /// 凶手或零。 / Killer or zero.
        killer: Handle,
        /// JSON 组件。 / JSON component.
        text: &'a str,
    },
    /// 原版检查做完；[`Event::cancelled`] 一开始就是原版结论，清掉就放行 / After the vanilla
    /// checks; [`Event::cancelled`] starts as their verdict, clear it to let the player in.
    LoginVerdict {
        /// 认证身份。 / Authenticated identity.
        uuid: abi::Uuid,
        /// 名字。 / Name.
        name: &'a str,
        /// 地址。 / Address.
        address: &'a str,
        /// `VERDICT_*`。 / `VERDICT_*`.
        verdict: u32,
        /// 拒绝原因，JSON 组件。 / Refusal reason as a JSON component.
        reason: &'a str,
    },
    /// 容器里真正变了的一格，完整物品是 [`Api::event_item_copy`] 的 0（原来）和 1（现在），只读 /
    /// A container slot that really changed; full stacks are item copies 0 (before) and 1 (after).
    ContainerChange(abi::ContainerChange),
    /// 一个维度这一刻的方块变化，要先 [`crate::Registrar::watch_blocks`]，只读 / A tick's block
    /// changes in one dimension, after [`crate::Registrar::watch_blocks`], read only.
    BlockChanges(Handle, &'a [abi::BlockChange]),
    /// 进出 [`Api::watch_region`] 圈的区域；登记成要问的，走、骑、传送可取消 / Crossing a region
    /// from [`Api::watch_region`]; cancellable for walks, rides and teleports when asked for.
    RegionCross(abi::RegionCross),
}
/// 普通监听器可修改取消位，观察监听器只有共享引用。 / Only mutable listeners can change cancellation.
pub struct Event<'a> {
    /// 发起玩家。没有、或者触发者不一定是玩家时为零（钟、方块收到的游戏事件、传送门），
    /// 后者看记录里的 `entity`。
    /// The acting player. Zero when there is none or the cause may be something else (bells,
    /// received game events, portals); see `entity` in those records.
    pub player: Handle,
    /// 只读事件内容 / Event payload.
    pub data: EventData<'a>,
    network_reply: Option<abi::NetworkReplyFn>,
    can_cancel: bool,
    cancelled: bool,
}
impl Event<'_> {
    /// 拒绝登录并复制断开原因。 / Refuse login and copy the reason.
    pub fn deny_login(&mut self, reason: &str) -> Result<(), Status> {
        // 早先的登录检查收纯文字，1.4 的收 JSON，字符串本身就是合法的组件。
        // The early login check takes plain text, the 1.4 one JSON; a JSON string is a component.
        let encoded;
        let reason = match self.data {
            EventData::PreLogin { .. } => reason,
            EventData::LoginVerdict { .. } => {
                encoded = serde_json::Value::from(reason).to_string();
                &encoded
            }
            _ => return Err(Status::INVALID),
        };
        let write = self.network_reply.ok_or(Status::REFUSED)?;
        result(unsafe { write(abi::Str::borrowed(reason)) })?;
        self.cancelled = true;
        Ok(())
    }
    /// 读取列表的展示字段。只看这次请求，改了要用 [`set_server_list`](Self::set_server_list) 写回。
    /// Read the listing of this request. Write changes back with
    /// [`set_server_list`](Self::set_server_list).
    pub fn server_list(&self) -> Result<ServerList, Status> {
        let EventData::ServerListPing(json) = self.data else {
            return Err(Status::INVALID);
        };
        serde_json::from_str(json).map_err(|_| Status::INVALID)
    }
    /// 设置本次查询的展示内容。有一项不合格就返回 `INVALID`，整份都不改：人数是负的、组件官方不认、
    /// 图标不是 64×64 的 PNG，或者整份超过客户端收得下的 32767 个字符。
    /// Set the listing for this request. `INVALID` changes nothing: a negative count, a component
    /// vanilla rejects, an icon that is not a 64x64 PNG, or more than the 32767 characters a
    /// client accepts.
    pub fn set_server_list(&mut self, value: &ServerList) -> Result<(), Status> {
        if !matches!(self.data, EventData::ServerListPing(_)) {
            return Err(Status::INVALID);
        }
        let write = self.network_reply.ok_or(Status::REFUSED)?;
        let text = serde_json::to_string(value).map_err(|_| Status::INVALID)?;
        result(unsafe { write(abi::Str::borrowed(&text)) })
    }
    /// 当前取消位 / Current cancellation flag.
    pub fn cancelled(&self) -> bool {
        self.cancelled
    }
    /// 设置可取消事件的取消位 / Change a cancellable event's flag.
    pub fn set_cancelled(&mut self, cancel: bool) -> Status {
        if !self.can_cancel {
            return Status::INVALID;
        }
        self.cancelled = cancel;
        Status::OK
    }
}
/// 旧宿主给的记录短一截：有多少读多少，后来加的字段是缺省值。
/// An older host hands over a shorter record: read what is there and default what came later.
#[cold]
pub(super) unsafe fn prefix<T: Copy + Default>(ptr: *const T, size: usize) -> T {
    let mut value = T::default();
    unsafe {
        std::ptr::copy_nonoverlapping(
            ptr.cast::<u8>(),
            (&raw mut value).cast(),
            size.min(size_of::<T>()),
        );
    }
    value
}
pub(super) unsafe fn event<'a>(ptr: *mut abi::EventHeader) -> Result<Event<'a>, Status> {
    let header = unsafe { ptr.as_ref() }.ok_or(Status::INVALID)?;
    macro_rules! record {
        ($ty:ty) => {{
            if (header.size as usize) < size_of::<$ty>() {
                unsafe { prefix::<$ty>(ptr.cast(), header.size as usize) }
            } else {
                unsafe { ptr.cast::<$ty>().read() }
            }
        }};
    }
    let mut network_reply = None;
    let (player, data) = match header.kind {
        abi::PLUGIN_MESSAGE => {
            let e = record!(abi::PluginMessage);
            (
                e.player,
                EventData::PluginMessage(
                    unsafe { e.channel.as_str() }.ok_or(Status::INVALID)?,
                    unsafe { e.data.as_slice() }.ok_or(Status::INVALID)?,
                ),
            )
        }
        abi::PRE_LOGIN => {
            let e = record!(abi::PreLogin);
            network_reply = e.reply;
            (
                0,
                EventData::PreLogin {
                    uuid: e.uuid,
                    name: unsafe { e.name.as_str() }.ok_or(Status::INVALID)?,
                    address: unsafe { e.address.as_str() }.ok_or(Status::INVALID)?,
                    reason: unsafe { e.reason.as_str() }.ok_or(Status::INVALID)?,
                },
            )
        }
        abi::SERVER_LIST_PING => {
            let e = record!(abi::ServerListPing);
            network_reply = e.reply;
            (
                0,
                EventData::ServerListPing(unsafe { e.listing.as_str() }.ok_or(Status::INVALID)?),
            )
        }
        abi::PLAYER_JOIN => (record!(abi::PlayerJoin).player, EventData::Join),
        abi::PLAYER_QUIT => (record!(abi::PlayerQuit).player, EventData::Quit),
        abi::PLAYER_CHAT => {
            let e = record!(abi::PlayerChat);
            (
                e.player,
                EventData::Chat(unsafe { e.text.as_str() }.ok_or(Status::INVALID)?),
            )
        }
        abi::CONSOLE_COMMAND => {
            let e = record!(abi::ConsoleCommand);
            (
                0,
                EventData::ConsoleCommand(unsafe { e.text.as_str() }.ok_or(Status::INVALID)?),
            )
        }
        abi::PLAYER_COMMAND => {
            let e = record!(abi::PlayerCommand);
            (
                e.player,
                EventData::Command(unsafe { e.text.as_str() }.ok_or(Status::INVALID)?),
            )
        }
        abi::BLOCK_BREAK => {
            let e = record!(abi::BlockBreak);
            (e.player, EventData::Break(e.dimension, e.pos, e.previous))
        }
        abi::BLOCK_PLACE => {
            let e = record!(abi::BlockPlace);
            (
                e.player,
                EventData::Place(e.dimension, e.pos, e.previous, e.placed),
            )
        }
        abi::BUCKET_FILL => {
            let e = record!(abi::BucketFill);
            (e.player, EventData::BucketFill(e))
        }
        abi::BUCKET_EMPTY => {
            let e = record!(abi::BucketEmpty);
            (e.player, EventData::BucketEmpty(e))
        }
        abi::USE_BLOCK => {
            let e = record!(abi::UseBlock);
            (e.player, EventData::UseBlock(e))
        }
        abi::USE_AIR => {
            let e = record!(abi::UseAir);
            (e.player, EventData::UseAir(e))
        }
        abi::USE_ENTITY => {
            let e = record!(abi::UseEntity);
            (e.player, EventData::UseEntity(e))
        }
        abi::SIGN_EDIT => {
            let e = record!(abi::SignEdit);
            (
                e.player,
                EventData::SignEdit(
                    e.dimension,
                    e.pos,
                    e.side,
                    [
                        unsafe { e.first.as_str() }.ok_or(Status::INVALID)?,
                        unsafe { e.second.as_str() }.ok_or(Status::INVALID)?,
                        unsafe { e.third.as_str() }.ok_or(Status::INVALID)?,
                        unsafe { e.fourth.as_str() }.ok_or(Status::INVALID)?,
                    ],
                ),
            )
        }
        abi::MOVE_BLOCK => {
            let e = record!(abi::MoveBlock);
            (e.player, EventData::MoveBlock(e))
        }
        abi::MOVE_CHUNK => {
            let e = record!(abi::MoveChunk);
            (e.player, EventData::MoveChunk(e))
        }
        abi::PLAYER_TELEPORT => {
            let e = record!(abi::PlayerTeleport);
            (e.player, EventData::PlayerTeleport(e))
        }
        abi::CHANGE_DIMENSION => {
            let e = record!(abi::ChangeDimension);
            (e.player, EventData::ChangeDimension(e))
        }
        abi::PLAYER_RESPAWN => {
            let e = record!(abi::PlayerRespawn);
            (e.player, EventData::PlayerRespawn(e))
        }
        abi::CHANGE_GAME_MODE => {
            let e = record!(abi::ChangeGameMode);
            (e.player, EventData::ChangeGameMode(e))
        }
        abi::PLAYER_DEATH => {
            let e = record!(abi::PlayerDeath);
            (e.player, EventData::PlayerDeath(e))
        }
        abi::PLAYER_HURT => {
            let e = record!(abi::PlayerHurt);
            (e.player, EventData::PlayerHurt(e))
        }
        abi::FOOD_CHANGE => {
            let e = record!(abi::FoodChange);
            (e.player, EventData::FoodChange(e))
        }
        abi::EXPERIENCE_CHANGE => {
            let e = record!(abi::ExperienceChange);
            (e.player, EventData::ExperienceChange(e))
        }
        abi::HELD_SLOT_CHANGE => {
            let e = record!(abi::HeldSlotChange);
            (e.player, EventData::HeldSlotChange(e))
        }
        abi::ITEM_CONSUME => {
            let e = record!(abi::ItemConsume);
            (e.player, EventData::ItemConsume(e))
        }
        abi::INVENTORY_DRAG => {
            let e = record!(abi::InventoryDrag);
            (
                e.player,
                EventData::InventoryDrag(e, unsafe { e.slots.as_slice() }.ok_or(Status::INVALID)?),
            )
        }
        abi::CRAFT_RESULT => {
            let e = record!(abi::CraftResult);
            (e.player, EventData::CraftResult(e))
        }
        abi::ENTITY_TAME => {
            let e = record!(abi::EntityTame);
            (e.player, EventData::EntityTame(e))
        }
        abi::ENTITY_BREED => {
            let e = record!(abi::EntityBreed);
            (e.player, EventData::EntityBreed(e))
        }
        abi::PROJECTILE_HIT => {
            let e = record!(abi::ProjectileHit);
            (e.player, EventData::ProjectileHit(e))
        }
        abi::TARGET_CHANGE => {
            let e = record!(abi::TargetChange);
            (e.player, EventData::TargetChange(e))
        }
        abi::ENTITY_RIDE => {
            let e = record!(abi::EntityRide);
            (e.player, EventData::EntityRide(e))
        }
        abi::INVENTORY_CLICK => {
            let e = record!(abi::InventoryClick);
            (e.player, EventData::InventoryClick(e))
        }
        abi::CONTAINER_OPEN => {
            let e = record!(abi::ContainerOpen);
            (e.player, EventData::ContainerOpen(e))
        }
        abi::CONTAINER_CLOSE => {
            let e = record!(abi::ContainerClose);
            (e.player, EventData::ContainerClose(e))
        }
        abi::ITEM_DROP => {
            let e = record!(abi::ItemDrop);
            (e.player, EventData::ItemDrop(e))
        }
        abi::ENTITY_SPAWN => {
            let e = record!(abi::EntitySpawn);
            (e.player, EventData::EntitySpawn(e))
        }
        abi::ENTITY_REMOVE => {
            let e = record!(abi::EntityRemove);
            (e.player, EventData::EntityRemove(e))
        }
        abi::ENTITY_HURT => {
            let e = record!(abi::EntityHurt);
            (e.player, EventData::EntityHurt(e))
        }
        abi::ENTITY_DEATH => {
            let e = record!(abi::EntityDeath);
            (e.player, EventData::EntityDeath(e))
        }
        abi::CHUNK_DELIVERED => (0, EventData::ChunkDelivered(record!(abi::ChunkDelivered))),
        abi::CHUNK_RECLAIMED => (0, EventData::ChunkReclaimed(record!(abi::ChunkReclaimed))),
        abi::WEATHER_CHANGE => (0, EventData::WeatherChange(record!(abi::WeatherChange))),
        abi::TIME_JUMP => (0, EventData::TimeJump(record!(abi::TimeJump))),
        abi::WORLD_SAVE => (0, EventData::WorldSave(record!(abi::WorldSave))),
        abi::DATAPACK_RELOAD => (0, EventData::DatapackReload(record!(abi::DatapackReload))),
        abi::BLOCK_EXPLODE => (0, EventData::BlockExplode(record!(abi::BlockExplode))),
        abi::PISTON_MOVE => {
            let e = record!(abi::PistonMove);
            let cells = |bytes: abi::Bytes| {
                unsafe { bytes.as_slice() }
                    .ok_or(Status::INVALID)
                    .and_then(crate::world_events::Positions::new)
            };
            (
                0,
                EventData::PistonMove(e, cells(e.moved)?, cells(e.destroyed)?),
            )
        }
        abi::FLUID_FLOW => (0, EventData::FluidFlow(record!(abi::FluidFlow))),
        abi::BLOCK_BURN => (0, EventData::BlockBurn(record!(abi::BlockBurn))),
        abi::FIRE_SPREAD => (0, EventData::FireSpread(record!(abi::FireSpread))),
        abi::BLOCK_GROW => (0, EventData::BlockGrow(record!(abi::BlockGrow))),
        abi::BLOCK_SPREAD => (0, EventData::BlockSpread(record!(abi::BlockSpread))),
        abi::LEAVES_DECAY => (0, EventData::LeavesDecay(record!(abi::LeavesDecay))),
        abi::BLOCK_FORM => (0, EventData::BlockForm(record!(abi::BlockForm))),
        abi::BLOCK_FADE => (0, EventData::BlockFade(record!(abi::BlockFade))),
        abi::ENTITY_CHANGE_BLOCK => (
            0,
            EventData::EntityChangeBlock(record!(abi::EntityChangeBlock)),
        ),
        abi::BLOCK_FERTILIZE => {
            let e = record!(abi::BlockFertilize);
            (e.player, EventData::BlockFertilize(e))
        }
        abi::MOISTURE_CHANGE => (0, EventData::MoistureChange(record!(abi::MoistureChange))),
        abi::SPONGE_ABSORB => (0, EventData::SpongeAbsorb(record!(abi::SpongeAbsorb))),
        abi::CAULDRON_LEVEL_CHANGE => (
            0,
            EventData::CauldronLevelChange(record!(abi::CauldronLevelChange)),
        ),
        abi::BLOCK_TELEPORT => (0, EventData::BlockTeleport(record!(abi::BlockTeleport))),
        abi::BLOCK_IGNITE => (0, EventData::BlockIgnite(record!(abi::BlockIgnite))),
        abi::TNT_PRIME => (0, EventData::TntPrime(record!(abi::TntPrime))),
        abi::STRUCTURE_GROW => {
            let e = record!(abi::StructureGrow);
            (e.player, EventData::StructureGrow(e))
        }
        abi::FLUID_LEVEL_CHANGE => (
            0,
            EventData::FluidLevelChange(record!(abi::FluidLevelChange)),
        ),
        abi::BLOCK_DISPENSE => (0, EventData::BlockDispense(record!(abi::BlockDispense))),
        abi::FURNACE_BURN => (0, EventData::FurnaceBurn(record!(abi::FurnaceBurn))),
        abi::BLOCK_COOK => (0, EventData::BlockCook(record!(abi::BlockCook))),
        abi::BREW => (0, EventData::Brew(record!(abi::Brew))),
        abi::INVENTORY_MOVE_ITEM => (
            0,
            EventData::InventoryMoveItem(record!(abi::InventoryMoveItem)),
        ),
        abi::NOTE_PLAY => {
            let e = record!(abi::NotePlay);
            (e.player, EventData::NotePlay(e))
        }
        abi::BELL_RING => (0, EventData::BellRing(record!(abi::BellRing))),
        abi::BLOCK_RECEIVE_GAME_EVENT => (
            0,
            EventData::BlockReceiveGameEvent(record!(abi::BlockReceiveGameEvent)),
        ),
        abi::BLOCK_EXP => (0, EventData::BlockExp(record!(abi::BlockExp))),
        abi::PORTAL_CREATE => (0, EventData::PortalCreate(record!(abi::PortalCreate))),
        abi::BLOCK_DROP_ITEM => {
            let e = record!(abi::BlockDropItem);
            (e.player, EventData::BlockDropItem(e))
        }
        abi::COOK_START => (0, EventData::CookStart(record!(abi::CookStart))),
        abi::FURNACE_EXTRACT => {
            let e = record!(abi::FurnaceExtract);
            (e.player, EventData::FurnaceExtract(e))
        }
        abi::BREWING_FUEL => (0, EventData::BrewingFuel(record!(abi::BrewingFuel))),
        abi::INVENTORY_PICKUP_ITEM => (
            0,
            EventData::InventoryPickupItem(record!(abi::InventoryPickupItem)),
        ),
        abi::BLOCK_DISPENSE_ARMOR => (
            0,
            EventData::BlockDispenseArmor(record!(abi::BlockDispenseArmor)),
        ),
        abi::BLOCK_SHEAR_ENTITY => (
            0,
            EventData::BlockShearEntity(record!(abi::BlockShearEntity)),
        ),
        abi::CRAFTER_CRAFT => (0, EventData::CrafterCraft(record!(abi::CrafterCraft))),
        abi::COMPOST_ITEM => {
            let e = record!(abi::CompostItem);
            (e.player, EventData::CompostItem(e))
        }
        abi::SPAWNER_SPAWN => (0, EventData::SpawnerSpawn(record!(abi::SpawnerSpawn))),
        abi::BEACON_EFFECT => {
            let e = record!(abi::BeaconEffect);
            (e.player, EventData::BeaconEffect(e))
        }
        abi::BLOCK_DISPENSE_LOOT => {
            let e = record!(abi::BlockDispenseLoot);
            (e.player, EventData::BlockDispenseLoot(e))
        }
        abi::VAULT_CHANGE_STATE => {
            let e = record!(abi::VaultChangeState);
            (e.player, EventData::VaultChangeState(e))
        }
        abi::ENTITY_RECEIVE_GAME_EVENT => (
            0,
            EventData::EntityReceiveGameEvent(record!(abi::EntityReceiveGameEvent)),
        ),
        abi::BLOCK_DAMAGE => {
            let e = record!(abi::BlockDamage);
            (e.player, EventData::BlockDamage(e))
        }
        abi::BLOCK_DAMAGE_ABORT => {
            let e = record!(abi::BlockDamageAbort);
            (e.player, EventData::BlockDamageAbort(e))
        }
        abi::BLOCK_CAN_BUILD => {
            let e = record!(abi::BlockCanBuild);
            (e.player, EventData::BlockCanBuild(e))
        }
        abi::PLAYER_HARVEST_BLOCK => {
            let e = record!(abi::PlayerHarvestBlock);
            (e.player, EventData::PlayerHarvestBlock(e))
        }
        abi::PLAYER_SHEAR_ENTITY => {
            let e = record!(abi::PlayerShearEntity);
            (e.player, EventData::PlayerShearEntity(e))
        }
        abi::PLAYER_FISH => {
            let e = record!(abi::PlayerFish);
            (e.player, EventData::PlayerFish(e))
        }
        abi::PLAYER_BED_ENTER => {
            let e = record!(abi::PlayerBedEnter);
            (e.player, EventData::PlayerBedEnter(e))
        }
        abi::PLAYER_BED_LEAVE => {
            let e = record!(abi::PlayerBedLeave);
            (e.player, EventData::PlayerBedLeave(e))
        }
        abi::EXPLOSION_PRIME => (0, EventData::ExplosionPrime(record!(abi::ExplosionPrime))),
        abi::ENTITY_PORTAL => (0, EventData::EntityPortal(record!(abi::EntityPortal))),
        abi::PLAYER_TOGGLE => {
            let e = record!(abi::PlayerToggle);
            (e.player, EventData::PlayerToggle(e))
        }
        abi::PLAYER_SWAP_HANDS => {
            let e = record!(abi::PlayerSwapHands);
            (e.player, EventData::PlayerSwapHands(e))
        }
        abi::PLAYER_ITEM_DAMAGE => {
            let e = record!(abi::PlayerItemDamage);
            (e.player, EventData::PlayerItemDamage(e))
        }
        abi::PLAYER_ITEM_BREAK => {
            let e = record!(abi::PlayerItemBreak);
            (e.player, EventData::PlayerItemBreak(e))
        }
        abi::ENTITY_PICKUP_ITEM => (
            0,
            EventData::EntityPickupItem(record!(abi::EntityPickupItem)),
        ),
        abi::ENTITY_TELEPORT => (0, EventData::EntityTeleport(record!(abi::EntityTeleport))),
        abi::ENTITY_COMBUST => (0, EventData::EntityCombust(record!(abi::EntityCombust))),
        abi::ITEM_DESPAWN => (0, EventData::ItemDespawn(record!(abi::ItemDespawn))),
        abi::ITEM_MERGE => (0, EventData::ItemMerge(record!(abi::ItemMerge))),
        abi::ENTITY_RESURRECT => {
            let e = record!(abi::EntityResurrect);
            (e.player, EventData::EntityResurrect(e))
        }
        abi::PLAYER_ITEM_MEND => {
            let e = record!(abi::PlayerItemMend);
            (e.player, EventData::PlayerItemMend(e))
        }
        abi::INVENTORY_CREATIVE => {
            let e = record!(abi::InventoryCreative);
            (e.player, EventData::InventoryCreative(e))
        }
        abi::PLAYER_ANIMATION => {
            let e = record!(abi::PlayerAnimation);
            (e.player, EventData::PlayerAnimation(e))
        }
        abi::ENCHANT_ITEM => {
            let e = record!(abi::EnchantItem);
            (e.player, EventData::EnchantItem(e))
        }
        abi::TRADE_SELECT => {
            let e = record!(abi::TradeSelect);
            (e.player, EventData::TradeSelect(e))
        }
        abi::PLAYER_TRADE => {
            let e = record!(abi::PlayerTrade);
            (e.player, EventData::PlayerTrade(e))
        }
        abi::STONECUTTER_SELECT => {
            let e = record!(abi::StonecutterSelect);
            (e.player, EventData::StonecutterSelect(e))
        }
        abi::LOOM_SELECT => {
            let e = record!(abi::LoomSelect);
            (e.player, EventData::LoomSelect(e))
        }
        abi::PREPARE_RESULT => {
            let e = record!(abi::PrepareResult);
            (e.player, EventData::PrepareResult(e))
        }
        abi::RECIPE_DISCOVER => {
            let e = record!(abi::RecipeDiscover);
            (e.player, EventData::RecipeDiscover(e))
        }
        abi::RECIPE_BOOK_CLICK => {
            let e = record!(abi::RecipeBookClick);
            (e.player, EventData::RecipeBookClick(e))
        }
        abi::PREPARE_ENCHANT => {
            let e = record!(abi::PrepareEnchant);
            (e.player, EventData::PrepareEnchant(e))
        }
        abi::LECTERN_TAKE => {
            let e = record!(abi::LecternTake);
            (e.player, EventData::LecternTake(e))
        }
        abi::BOOK_EDIT => {
            let e = record!(abi::BookEdit);
            let pages = if e.count == 0 {
                &[]
            } else if e.count > 100 || e.pages.is_null() {
                return Err(Status::INVALID);
            } else {
                unsafe { core::slice::from_raw_parts(e.pages, e.count) }
            };
            let title = if e.signing != 0 {
                Some(unsafe { e.title.as_str() }.ok_or(Status::INVALID)?)
            } else {
                None
            };
            (
                e.player,
                EventData::BookEdit {
                    slot: e.slot,
                    title,
                    pages: BookPages(pages),
                },
            )
        }
        abi::PLAYER_MOVE => {
            let e = record!(abi::PlayerMove);
            (e.player, EventData::PlayerMove(e))
        }
        abi::INVENTORY_SEARCH => (0, EventData::InventorySearch(record!(abi::InventorySearch))),
        abi::CLIENT_OPTIONS => {
            let e = record!(abi::ClientOptions);
            (
                e.player,
                EventData::ClientOptions(e, unsafe { e.language.as_str() }.ok_or(Status::INVALID)?),
            )
        }
        abi::LOCALE_CHANGE => {
            let e = record!(abi::LocaleChange);
            (
                e.player,
                EventData::LocaleChange(
                    unsafe { e.previous.as_str() }.ok_or(Status::INVALID)?,
                    unsafe { e.language.as_str() }.ok_or(Status::INVALID)?,
                ),
            )
        }
        abi::RESOURCE_PACK_STATUS => {
            let e = record!(abi::ResourcePackStatus);
            (e.player, EventData::ResourcePackStatus(e))
        }
        abi::PLAYER_INPUT => {
            let e = record!(abi::PlayerInput);
            (e.player, EventData::PlayerInput(e))
        }
        abi::PLAYER_JUMP => {
            let e = record!(abi::PlayerJump);
            (e.player, EventData::PlayerJump(e))
        }
        abi::PLAYER_KICK => {
            let e = record!(abi::PlayerKick);
            (
                e.player,
                EventData::PlayerKick(unsafe { e.reason.as_slice() }.ok_or(Status::INVALID)?),
            )
        }
        abi::ADVANCEMENT_CRITERION => {
            let e = record!(abi::AdvancementCriterion);
            (
                e.player,
                EventData::AdvancementCriterion(
                    unsafe { e.advancement.as_str() }.ok_or(Status::INVALID)?,
                    unsafe { e.criterion.as_str() }.ok_or(Status::INVALID)?,
                ),
            )
        }
        abi::ADVANCEMENT_DONE => {
            let e = record!(abi::AdvancementDone);
            (
                e.player,
                EventData::AdvancementDone(
                    unsafe { e.advancement.as_str() }.ok_or(Status::INVALID)?,
                ),
            )
        }
        abi::PLAYER_OPEN_SIGN => {
            let e = record!(abi::PlayerOpenSign);
            (e.player, EventData::PlayerOpenSign(e))
        }
        abi::PLAYER_ITEM_COOLDOWN => {
            let e = record!(abi::PlayerItemCooldown);
            (
                e.player,
                EventData::PlayerItemCooldown(
                    e.item,
                    e.ticks,
                    unsafe { e.group.as_str() }.ok_or(Status::INVALID)?,
                ),
            )
        }
        abi::PLAYER_LEASH_ENTITY => {
            let e = record!(abi::PlayerLeashEntity);
            (e.player, EventData::PlayerLeashEntity(e))
        }
        abi::PLAYER_UNLEASH_ENTITY => {
            let e = record!(abi::PlayerUnleashEntity);
            (e.player, EventData::PlayerUnleashEntity(e))
        }
        abi::ENTITY_UNLEASH => (0, EventData::EntityUnleash(record!(abi::EntityUnleash))),
        abi::ENTITY_POTION_EFFECT => (
            0,
            EventData::EntityPotionEffect(record!(abi::EntityPotionEffect)),
        ),
        abi::ENTITY_KNOCKBACK => (0, EventData::EntityKnockback(record!(abi::EntityKnockback))),
        abi::ENTITY_DROP_ITEM => (0, EventData::EntityDropItem(record!(abi::EntityDropItem))),
        abi::ENTITY_TOGGLE_GLIDE => (
            0,
            EventData::EntityToggleGlide(record!(abi::EntityToggleGlide)),
        ),
        abi::ENTITY_TOGGLE_SWIM => (
            0,
            EventData::EntityToggleSwim(record!(abi::EntityToggleSwim)),
        ),
        abi::ENTITY_INTERACT => (0, EventData::EntityInteract(record!(abi::EntityInteract))),
        abi::PLAYER_ITEM_FRAME_CHANGE => {
            let e = record!(abi::PlayerItemFrameChange);
            (e.player, EventData::PlayerItemFrameChange(e))
        }
        abi::PLAYER_NAME_ENTITY => {
            let e = record!(abi::PlayerNameEntity);
            (
                e.player,
                EventData::PlayerNameEntity(
                    e.entity,
                    unsafe { e.name.as_str() }.ok_or(Status::INVALID)?,
                ),
            )
        }
        abi::PLAYER_RIPTIDE => {
            let e = record!(abi::PlayerRiptide);
            (e.player, EventData::PlayerRiptide(e))
        }
        abi::PLAYER_ELYTRA_BOOST => {
            let e = record!(abi::PlayerElytraBoost);
            (e.player, EventData::PlayerElytraBoost(e))
        }
        abi::PLAYER_ARMOR_CHANGE => {
            let e = record!(abi::PlayerArmorChange);
            (e.player, EventData::PlayerArmorChange(e))
        }
        abi::PLAYER_SET_SPAWN => {
            let e = record!(abi::PlayerSetSpawn);
            (e.player, EventData::PlayerSetSpawn(e))
        }
        abi::PLAYER_STOP_USING_ITEM => {
            let e = record!(abi::PlayerStopUsingItem);
            (e.player, EventData::PlayerStopUsingItem(e))
        }
        abi::POTION_SPLASH => (0, EventData::PotionSplash(record!(abi::PotionSplash))),
        abi::LINGERING_POTION_SPLASH => (
            0,
            EventData::LingeringPotionSplash(record!(abi::LingeringPotionSplash)),
        ),
        abi::AREA_EFFECT_CLOUD_APPLY => (
            0,
            EventData::AreaEffectCloudApply(record!(abi::AreaEffectCloudApply)),
        ),
        abi::EXP_BOTTLE => (0, EventData::ExpBottle(record!(abi::ExpBottle))),
        abi::FIREWORK_EXPLODE => (0, EventData::FireworkExplode(record!(abi::FireworkExplode))),
        abi::ENTITY_PLACE => {
            let e = record!(abi::EntityPlace);
            (e.player, EventData::EntityPlace(e))
        }
        abi::SHEEP_DYE_WOOL => {
            let e = record!(abi::SheepDyeWool);
            (e.player, EventData::SheepDyeWool(e))
        }
        abi::SHEEP_REGROW_WOOL => (0, EventData::SheepRegrowWool(record!(abi::SheepRegrowWool))),
        abi::SLIME_SPLIT => (0, EventData::SlimeSplit(record!(abi::SlimeSplit))),
        abi::CREEPER_POWER => (0, EventData::CreeperPower(record!(abi::CreeperPower))),
        abi::PIG_ZAP => (0, EventData::PigZap(record!(abi::PigZap))),
        abi::STRIDER_TEMPERATURE_CHANGE => (
            0,
            EventData::StriderTemperatureChange(record!(abi::StriderTemperatureChange)),
        ),
        abi::BAT_TOGGLE_SLEEP => (0, EventData::BatToggleSleep(record!(abi::BatToggleSleep))),
        abi::PIGLIN_BARTER => (0, EventData::PiglinBarter(record!(abi::PiglinBarter))),
        abi::VILLAGER_CAREER_CHANGE => (
            0,
            EventData::VillagerCareerChange(record!(abi::VillagerCareerChange)),
        ),
        abi::VILLAGER_ACQUIRE_TRADE => (
            0,
            EventData::VillagerAcquireTrade(record!(abi::VillagerAcquireTrade)),
        ),
        abi::VILLAGER_REPLENISH_TRADE => (
            0,
            EventData::VillagerReplenishTrade(record!(abi::VillagerReplenishTrade)),
        ),
        abi::HORSE_JUMP => (0, EventData::HorseJump(record!(abi::HorseJump))),
        abi::ENTITY_ENTER_LOVE_MODE => {
            let e = record!(abi::EntityEnterLoveMode);
            (e.player, EventData::EntityEnterLoveMode(e))
        }
        abi::ENTITY_SPELL_CAST => (0, EventData::EntitySpellCast(record!(abi::EntitySpellCast))),
        abi::PLAYER_CHANGED_MAIN_HAND => {
            let e = record!(abi::PlayerChangedMainHand);
            (e.player, EventData::PlayerChangedMainHand(e))
        }
        abi::PLAYER_READY_ARROW => {
            let e = record!(abi::PlayerReadyArrow);
            (e.player, EventData::PlayerReadyArrow(e))
        }
        abi::PLAYER_VELOCITY => {
            let e = record!(abi::PlayerVelocity);
            (e.player, EventData::PlayerVelocity(e))
        }
        abi::PLAYER_HEALTH_CHANGE => {
            let e = record!(abi::PlayerHealthChange);
            (e.player, EventData::PlayerHealthChange(e))
        }
        abi::PLAYER_ABSORPTION_CHANGE => {
            let e = record!(abi::PlayerAbsorptionChange);
            (e.player, EventData::PlayerAbsorptionChange(e))
        }
        abi::PLAYER_AIR_CHANGE => {
            let e = record!(abi::PlayerAirChange);
            (e.player, EventData::PlayerAirChange(e))
        }
        abi::PLAYER_FREEZE_CHANGE => {
            let e = record!(abi::PlayerFreezeChange);
            (e.player, EventData::PlayerFreezeChange(e))
        }
        abi::PLAYER_BURNING_CHANGE => {
            let e = record!(abi::PlayerBurningChange);
            (e.player, EventData::PlayerBurningChange(e))
        }
        abi::PLAYER_LEVEL_CHANGE => {
            let e = record!(abi::PlayerLevelChange);
            (e.player, EventData::PlayerLevelChange(e))
        }
        abi::PLAYER_SATURATION_CHANGE => {
            let e = record!(abi::PlayerSaturationChange);
            (e.player, EventData::PlayerSaturationChange(e))
        }
        abi::PLAYER_EXHAUSTION_CHANGE => {
            let e = record!(abi::PlayerExhaustionChange);
            (e.player, EventData::PlayerExhaustionChange(e))
        }
        abi::PLAYER_GROUND_CHANGE => {
            let e = record!(abi::PlayerGroundChange);
            (e.player, EventData::PlayerGroundChange(e))
        }
        abi::PLAYER_HAND_CHANGE => {
            let e = record!(abi::PlayerHandChange);
            (e.player, EventData::PlayerHandChange(e))
        }
        abi::PLAYER_ATTRIBUTE_CHANGE => {
            let e = record!(abi::PlayerAttributeChange);
            (e.player, EventData::PlayerAttributeChange(e))
        }
        abi::ENTITY_HEALTH_CHANGE => {
            let e = record!(abi::EntityHealthChange);
            (0, EventData::EntityHealthChange(e))
        }
        abi::ENTITY_AIR_CHANGE => {
            let e = record!(abi::EntityAirChange);
            (0, EventData::EntityAirChange(e))
        }
        abi::ENTITY_FREEZE_CHANGE => {
            let e = record!(abi::EntityFreezeChange);
            (0, EventData::EntityFreezeChange(e))
        }
        abi::ENTITY_BURNING_CHANGE => {
            let e = record!(abi::EntityBurningChange);
            (0, EventData::EntityBurningChange(e))
        }
        abi::ENTITY_GROUND_CHANGE => {
            let e = record!(abi::EntityGroundChange);
            (0, EventData::EntityGroundChange(e))
        }
        abi::ENTITY_AGGRESSION_CHANGE => {
            let e = record!(abi::EntityAggressionChange);
            (0, EventData::EntityAggressionChange(e))
        }
        abi::ENTITY_BABY_CHANGE => {
            let e = record!(abi::EntityBabyChange);
            (0, EventData::EntityBabyChange(e))
        }
        abi::ENTITY_WATER_CHANGE => {
            let e = record!(abi::EntityWaterChange);
            (0, EventData::EntityWaterChange(e))
        }
        abi::ENTITY_ARROW_COUNT_CHANGE => {
            let e = record!(abi::EntityArrowCountChange);
            (0, EventData::EntityArrowCountChange(e))
        }
        abi::ENTITY_STINGER_COUNT_CHANGE => {
            let e = record!(abi::EntityStingerCountChange);
            (0, EventData::EntityStingerCountChange(e))
        }
        abi::ENTITY_FLAGS_CHANGE => {
            let e = record!(abi::EntityFlagsChange);
            (0, EventData::EntityFlagsChange(e))
        }
        abi::ENTITY_EQUIPMENT_CHANGE => {
            let e = record!(abi::EntityEquipmentChange);
            (0, EventData::EntityEquipmentChange(e))
        }
        abi::ENTITY_ATTRIBUTE_CHANGE => {
            let e = record!(abi::EntityAttributeChange);
            (0, EventData::EntityAttributeChange(e))
        }
        abi::PLAYER_FLOWER_POT_MANIPULATE => {
            let e = record!(abi::PlayerFlowerPotManipulate);
            (e.player, EventData::PlayerFlowerPotManipulate(e))
        }
        abi::PLAYER_ATTACK_ENTITY => {
            let e = record!(abi::PlayerAttackEntity);
            (e.player, EventData::PlayerAttackEntity(e))
        }
        abi::ITEM_PICKUP => {
            let e = record!(abi::ItemPickup);
            (e.player, EventData::ItemPickup(e))
        }
        abi::ENTITY_DROPS => (0, EventData::EntityDrops(record!(abi::EntityDrops))),
        abi::ENTITY_DAMAGED => (0, EventData::EntityDamaged(record!(abi::EntityDamaged))),
        abi::ENTITY_LOADED => (0, EventData::EntityLoaded(record!(abi::EntityLoaded))),
        abi::WINDOW_CLICK => {
            let e = record!(abi::WindowClick);
            (e.player, EventData::WindowClick(e))
        }
        abi::WINDOW_CLOSE => {
            let e = record!(abi::WindowClose);
            (e.player, EventData::WindowClose(e))
        }
        abi::PLAYER_DYING => {
            let e = record!(abi::PlayerDying);
            (e.player, EventData::PlayerDying(e))
        }
        abi::CONTAINER_CHANGE => {
            let e = record!(abi::ContainerChange);
            (e.player, EventData::ContainerChange(e))
        }
        abi::REGION_CROSS => {
            let e = record!(abi::RegionCross);
            (e.player, EventData::RegionCross(e))
        }
        abi::CUSTOM_CLICK => {
            let e = record!(abi::CustomClick);
            let id = unsafe { e.id.as_str() }.ok_or(Status::INVALID)?;
            let payload = unsafe { e.payload.as_slice() }.ok_or(Status::INVALID)?;
            (e.player, EventData::CustomClick(id, payload))
        }
        abi::ANNOUNCEMENT => {
            let e = record!(abi::Announcement);
            (
                e.player,
                EventData::Announcement {
                    kind: e.kind,
                    uuid: e.uuid,
                    killer: e.killer,
                    text: unsafe { e.text.as_str() }.ok_or(Status::INVALID)?,
                },
            )
        }
        abi::LOGIN_VERDICT => {
            let e = record!(abi::LoginVerdict);
            network_reply = e.reply;
            (
                0,
                EventData::LoginVerdict {
                    uuid: e.uuid,
                    name: unsafe { e.name.as_str() }.ok_or(Status::INVALID)?,
                    address: unsafe { e.address.as_str() }.ok_or(Status::INVALID)?,
                    verdict: e.verdict,
                    reason: unsafe { e.reason.as_str() }.ok_or(Status::INVALID)?,
                },
            )
        }
        abi::BLOCK_CHANGES => {
            let e = record!(abi::BlockChanges);
            let changes = unsafe { crate::blocks::lent(e.changes, e.count as usize) }?;
            (0, EventData::BlockChanges(e.dimension, changes))
        }
        _ => return Err(Status::INVALID),
    };
    Ok(Event {
        network_reply,
        can_cancel: abi::cancellable(header.kind)
            && !matches!(&data, EventData::EntityRide(v) if v.can_cancel == 0)
            && !matches!(&data, EventData::RegionCross(v) if v.can_cancel == 0)
            && !matches!(&data, EventData::PlayerFish(v) if v.state == abi::FISH_FAILED_ATTEMPT),
        player,
        data,
        cancelled: header.flags & abi::CANCELLED != 0,
    })
}

impl Api {
    /// The current CONTEXT_* resource scope. Query again in each callback.
    pub fn context_kind(self) -> Result<u8, Status> {
        let f = self.0.context_kind.ok_or(Status::TOO_OLD)?;
        read(|out| unsafe { f(out) })
    }
    /// Check loaded chunk ownership without loading it.
    pub fn owns_chunk(self, dim: Handle, x: i32, z: i32) -> Result<bool, Status> {
        let f = self.0.owns_chunk.ok_or(Status::TOO_OLD)?;
        read(|out| unsafe { f(dim, x, z, out) }).map(|v| v != 0)
    }
    /// 名字在 `REGISTRY_*` 表里的编号，`diamond` 就是 `minecraft:diamond`。群系和伤害类型
    /// 随数据包，`on_load` 里还没有（`UNAVAILABLE`），留到 `on_enable` 查。
    ///
    /// The id of a key in a `REGISTRY_*` table; `diamond` means `minecraft:diamond`. Biomes and
    /// damage types come from data packs, which `on_load` does not have yet (`UNAVAILABLE`):
    /// look those up in `on_enable`.
    pub fn registry_id(self, kind: u8, key: &str) -> Result<i32, Status> {
        let f = self.0.registry_id.ok_or(Status::TOO_OLD)?;
        read(|out| unsafe { f(kind, abi::Str::borrowed(key), out) })
    }
    /// 反过来由编号查名字，带命名空间。能用的地方同 [`Api::registry_id`]。
    ///
    /// The reverse: the key of an id, with its namespace. Works where [`Api::registry_id`] does.
    pub fn registry_key(self, kind: u8, id: i32) -> Result<String, Status> {
        let f = self.0.registry_key.ok_or(Status::TOO_OLD)?;
        name(|out| unsafe { f(kind, id, out) })
    }
    /// 编号在不在标签里，标签名不带 `#`，`planks` 就是 `minecraft:planks`。标签随数据包，
    /// `on_load`、后台任务这些没有世界的地方返回 `UNAVAILABLE`。
    ///
    /// Whether an id is in a tag, named without `#`; `planks` means `minecraft:planks`. Tags come
    /// from data packs: `UNAVAILABLE` where there is no world, as in `on_load` or a background task.
    pub fn in_tag(self, kind: u8, id: i32, tag: &str) -> Result<bool, Status> {
        let f = self.0.in_tag.ok_or(Status::TOO_OLD)?;
        read(|out| unsafe { f(kind, id, abi::Str::borrowed(tag), out) }).map(|v| v != 0)
    }
    /// 读方块状态，如 `oak_log[axis=x]`，没写的属性是默认值。
    /// Parse a block state such as `oak_log[axis=x]`; properties left out keep their default.
    pub fn parse_state(self, input: &str) -> Result<Handle, Status> {
        let f = self.0.parse_state.ok_or(Status::TOO_OLD)?;
        read(|out| unsafe { f(abi::Str::borrowed(input), out) })
    }
    /// 方块名和全部属性，[`Api::parse_state`] 读得回来。
    /// The block with all of its properties, readable by [`Api::parse_state`].
    pub fn format_state(self, state: Handle) -> Result<String, Status> {
        let f = self.0.format_state.ok_or(Status::TOO_OLD)?;
        name(|out| unsafe { f(state, out) })
    }
    /// Up to 256 players in a fully owned half-open box, sorted by handle.
    pub fn players_in(self, area: abi::Area) -> Result<Vec<Handle>, Status> {
        let f = self.0.players_in.ok_or(Status::TOO_OLD)?;
        query_rows(256, |out, n, count| unsafe { f(area, out, n, count) })
    }
    /// 按实体位置查询半开选区，None 代表全部非玩家类型。按句柄升序返回快照。
    /// Up to 256 owned non-player snapshots, sorted by handle. The entire box
    /// must be loaded and owned. An over-budget query never returns partial data.
    pub fn entities_in(
        self,
        area: abi::Area,
        entity_type: Option<i32>,
    ) -> Result<Vec<abi::EntitySubject>, Status> {
        let f = self.0.entities_in.ok_or(Status::TOO_OLD)?;
        if entity_type.is_some_and(|id| id < 0) {
            return Err(Status::INVALID);
        }
        query_rows(256, |out, n, count| unsafe {
            f(
                area,
                entity_type.unwrap_or(abi::ENTITY_TYPE_ANY),
                out,
                n,
                count,
            )
        })
    }
    /// 返回线段上未被方块挡住的第一个实体。exclude 为零时不排除任何实体。
    /// First visible player or non-player hit within 64 blocks. Zero excludes nobody.
    pub fn raycast_entity(
        self,
        from: abi::Location,
        to: abi::Location,
        exclude: Handle,
    ) -> Result<Option<abi::EntityHit>, Status> {
        let f = self.0.raycast_entity.ok_or(Status::TOO_OLD)?;
        let hit: abi::EntityHit = read(|out| unsafe { f(from, to, exclude, out) })?;
        Ok((hit.subject.entity != 0).then_some(hit))
    }
    /// 读一整块方块，排法是 y、z、x，x 变化最快；读不到的格子是 `None`，空气照样是有效状态。
    /// 一次最多 32768 格、16 个区块。经常读就用 [`Self::read_blocks`]，不用每次分配。
    ///
    /// The blocks of a box in y, z, x order with x fastest. `None` could not be read; air is a
    /// state like any other. At most 32768 cells and 16 chunks. Use [`Self::read_blocks`] for
    /// frequent reads to avoid allocating every time.
    pub fn snapshot_blocks(self, area: abi::Area) -> Result<Vec<Option<Handle>>, Status> {
        let mut blocks = Blocks::default();
        self.read_blocks(area, &mut blocks)?;
        Ok(blocks.iter().map(|(_, state)| state).collect())
    }
    /// 读一整块方块放进 `blocks`，原来的内容被换掉，内存接着用。读不成时 `blocks` 变成空的。
    ///
    /// Reads the blocks of a box into `blocks`, replacing its contents and reusing its memory.
    /// `blocks` ends up empty when the read fails.
    ///
    /// ```
    /// # use bamboo_plugin::{Api, Blocks, Status, abi};
    /// fn count_ore(api: Api, area: abi::Area, ore: u64, blocks: &mut Blocks) -> Result<usize, Status> {
    ///     api.read_blocks(area, blocks)?;
    ///     Ok(blocks.iter().filter(|(_, state)| *state == Some(ore)).count())
    /// }
    /// ```
    pub fn read_blocks(self, area: abi::Area, blocks: &mut Blocks) -> Result<(), Status> {
        let f = self.0.snapshot_blocks.ok_or(Status::TOO_OLD)?;
        blocks.cells.clear();
        // 选区不像样时不分配，交给宿主说哪里不对。
        // Allocates nothing for an odd box and lets the host say what is wrong with it.
        let cells = Blocks::volume(area).filter(|cells| *cells <= 1 << 20);
        let cells = cells.unwrap_or_default();
        blocks.cells.reserve(cells);
        let mut count = 0;
        result(unsafe { f(area, blocks.cells.as_mut_ptr(), cells as u32, &mut count) })?;
        if count as usize != cells {
            return Err(Status::INVALID);
        }
        // 宿主返回成功时把每一格都写过了。 / On success the host has written every cell.
        unsafe { blocks.cells.set_len(cells) };
        blocks.area = area;
        Ok(())
    }
}
/// [`Api::read_blocks`] 读出来的一块方块，可以反复用。
/// A box of blocks from [`Api::read_blocks`], reusable for the next read.
#[derive(Clone, Debug, Default)]
pub struct Blocks {
    area: abi::Area,
    cells: Vec<Handle>,
}
impl Blocks {
    fn volume(area: abi::Area) -> Option<usize> {
        let side = |lo: i32, hi: i32| usize::try_from(i64::from(hi) - i64::from(lo)).ok();
        side(area.min.x, area.max.x)?
            .checked_mul(side(area.min.y, area.max.y)?)?
            .checked_mul(side(area.min.z, area.max.z)?)
    }
    /// 这一格的方块状态；读不到或不在选区里是 `None`。
    /// The state of a cell; `None` when it could not be read or lies outside the box.
    pub fn get(&self, pos: abi::BlockPos) -> Option<Handle> {
        let (lo, hi) = (self.area.min, self.area.max);
        let inside = (lo.x..hi.x).contains(&pos.x)
            && (lo.y..hi.y).contains(&pos.y)
            && (lo.z..hi.z).contains(&pos.z);
        if !inside {
            return None;
        }
        let step = |at: i32, lo: i32| (at - lo) as usize;
        let row = step(hi.x, lo.x);
        let layer = row * step(hi.z, lo.z);
        let at = step(pos.y, lo.y) * layer + step(pos.z, lo.z) * row + step(pos.x, lo.x);
        self.cells
            .get(at)
            .copied()
            .filter(|state| *state != Handle::MAX)
    }
    /// 每一格的坐标和状态，x 变化最快，再 z，再 y。
    /// Every cell with its position, x fastest, then z, then y.
    pub fn iter(&self) -> impl Iterator<Item = (abi::BlockPos, Option<Handle>)> + '_ {
        let (lo, hi) = (self.area.min, self.area.max);
        let mut pos = lo;
        self.cells.iter().map(move |state| {
            let here = pos;
            pos.x += 1;
            if pos.x == hi.x {
                pos.x = lo.x;
                pos.z += 1;
                if pos.z == hi.z {
                    pos.z = lo.z;
                    pos.y += 1;
                }
            }
            (here, (*state != Handle::MAX).then_some(*state))
        })
    }
    /// 格子数，还没读过是 0。 / Number of cells, 0 before the first read.
    pub fn len(&self) -> usize {
        self.cells.len()
    }
    /// 还没读过。 / Nothing has been read yet.
    pub fn is_empty(&self) -> bool {
        self.cells.is_empty()
    }
}
fn query_rows<T: Default + Copy>(
    limit: u32,
    f: impl FnOnce(*mut T, u32, *mut u32) -> Status,
) -> Result<Vec<T>, Status> {
    let mut out = vec![T::default(); limit as usize];
    let mut n = 0;
    result(f(out.as_mut_ptr(), limit, &mut n))?;
    if n > limit {
        return Err(Status::INVALID);
    }
    out.truncate(n as usize);
    Ok(out)
}

impl Api {
    /// Run once (period 0) or repeat after the last invocation, resolving the
    /// target at every delivery. A retired callback terminates the sequence; an error
    /// returned from one run does not.
    pub fn schedule(self, plan: abi::TaskPlan, user: u64) -> Result<Handle, Status> {
        let f = self.0.schedule.ok_or(Status::TOO_OLD)?;
        read(|out| unsafe { f(plan, self.task(user), out) })
    }
    /// Prevent future calls. A running callback is allowed to finish.
    pub fn cancel_task(self, id: Handle) -> Result<bool, Status> {
        let f = self.0.cancel_task.ok_or(Status::TOO_OLD)?;
        read(|out| unsafe { f(id, out) }).map(|v| v != 0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    thread_local! { static WRITTEN: RefCell<String> = const { RefCell::new(String::new()) }; }

    unsafe extern "C" fn write(text: abi::Str) -> Status {
        WRITTEN.set(unsafe { text.as_str() }.unwrap().to_owned());
        Status::OK
    }

    /// 读一份列表，改过再写回去，返回写给宿主的 JSON。
    /// Read a listing, change it and return the JSON written back to the host.
    fn edited(
        listing: &str,
        change: impl FnOnce(&mut ServerList),
    ) -> Result<serde_json::Value, Status> {
        let mut record = abi::ServerListPing {
            header: abi::EventHeader {
                kind: abi::SERVER_LIST_PING,
                flags: 0,
                size: size_of::<abi::ServerListPing>() as u32,
            },
            listing: abi::Str::borrowed(listing),
            reply: Some(write),
        };
        let mut event = unsafe { event(&raw mut record.header) }?;
        let mut list = event.server_list()?;
        change(&mut list);
        event.set_server_list(&list)?;
        Ok(serde_json::from_str(&WRITTEN.take()).unwrap())
    }

    #[test]
    fn a_listing_from_an_older_host_still_reads_and_writes() {
        let three = r#"{"motd":"Hi","online":3,"sample":[]}"#;
        let written = edited(three, |list| {
            assert_eq!((list.motd.as_str(), list.online), ("Hi", 3));
            assert_eq!(
                (&list.description, list.max, &list.host),
                (&None, None, &None)
            );
            list.online = 4;
        });
        let expected = serde_json::json!({ "motd": "Hi", "online": 4, "sample": [] });
        assert_eq!(written, Ok(expected));
    }

    /// `new` 只换旧的那三项。 / `new` replaces the three original fields only.
    #[test]
    fn a_new_listing_replaces_three_fields_and_keeps_the_rest() {
        let full = r#"{"motd":"Hi","online":3,"max":20,"sample":[],"version":"26.3"}"#;
        let written = edited(full, |list| *list = ServerList::new("Bye", 1, Vec::new()));
        let expected = serde_json::json!({ "motd": "Bye", "online": 1, "sample": [] });
        assert_eq!(written, Ok(expected));
    }

    #[test]
    fn a_full_listing_goes_back_with_the_component_and_without_the_read_only_fields() {
        let full = serde_json::json!({
            "motd": "Hi", "description": { "text": "Hi", "bold": true }, "online": 3,
            "max": 20, "sample": [], "version": "26.3", "protocol": 777, "favicon": "data:",
            "client_protocol": 770, "host": "play.example.net", "address": "192.0.2.7",
        });
        let written = edited(&full.to_string(), |list| {
            assert_eq!(list.client_protocol, Some(770));
            assert_eq!(list.host.as_deref(), Some("play.example.net"));
            assert_eq!(list.address.as_deref(), Some("192.0.2.7"));
        })
        .unwrap();
        for (key, value) in full.as_object().unwrap() {
            let read_only = matches!(key.as_str(), "client_protocol" | "host" | "address");
            assert_eq!(written.get(key), (!read_only).then_some(value), "{key}");
        }
        let gold = serde_json::json!({ "text": "Gold", "color": "gold" });
        let written = edited(&full.to_string(), |list| {
            list.description = Some(gold.to_string());
            list.favicon = None;
        })
        .unwrap();
        assert_eq!(written["description"], gold);
        assert_eq!(written.get("favicon"), None);
        let broken = edited(&full.to_string(), |list| {
            list.description = Some("{text:".into());
        });
        assert_eq!(broken, Err(Status::INVALID));
    }
}
