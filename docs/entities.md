# M2 规格：玩家互相可见（实体同步）

非玩家实体（下落方块、点燃的 TNT）不在这份规格里。它们归世界线程所有，用 ID 引用，同步走 `add_entity`、位置增量和 `remove_entities`。玩家配对、元数据和移动包仍以本文为准。

Non-player entities (falling blocks and primed TNT) are outside this spec. The world thread owns them and refers to them by id. Sync uses `add_entity`, position deltas and `remove_entities`. Player pairing, metadata and movement packets still follow this document.

目标：Minecraft Java 26.3，协议 777。本文覆盖 Tab 列表、实体追踪、移动同步、元数据、挥手、潜行冲刺和手持装备。移动包解析、区块发送、方块交互和聊天在别的规格里，这里只写它们和本领域相接的部分。

证据标记：

- `[跑]`：用官方 `server-26.3.jar` 的类实际执行过，字节或行为是真实输出。harness 是开发时的临时程序，没有收进仓库。它们只调用编解码器和 `ServerEntity.sendChanges`，没有启动服务端或客户端。复核时另写了一个临时程序：把本文每种包的例子字节喂给官方解码器，全部解码成功且没有剩余字节（第 7.3 节的 trace 字节来自官方编码器，没有重复解码）；用各 200 万组随机值比对本文的 `pack_degrees`、`java_round` 和 LpVec3 算法，0 差异。
- `[读]`：读 26.3 反编译源码得到。所有客户端行为都属于这一类。
- `UNVERIFIED`：第 15 节逐条列出。

包 ID 全部来自 `target/vanilla/generated/reports/packets.json`，`mc_bamboo_data::packets::play` 里已有同名常量。

## 0. 和旧资料不同的地方

| # | 26.3 的事实 | 后果 |
|---|---|---|
| 1 | **没有 serverbound `swing`**。左键发 `punch`（46，空包体，没有 hand）。右键放方块时客户端只在本地挥手，除 `use_item_on` 外没有挥手相关的包 | 放方块成功后，服务端要自己给观察者发 `swing_animation`（第 9 节） |
| 2 | 挥手不走 `animate`。`animate` 的 action 0 是 `WAKE_UP` | 挥手用 `swing_animation`（123） |
| 3 | `move_entity_pos` / `move_entity_pos_rot` 在 ID 后多一个 VarInt `properties`，`onGround` 折叠进它的 bit0 | 第 7 节 |
| 4 | `move_entity_rot` 的 `onGround` 在两个角度**之前** | 第 7 节 |
| 5 | `entity_position_sync` 没有速度字段，位置是 `PositionPath`（带类型前缀） | 第 7 节 |
| 6 | `add_entity` 和 `set_entity_motion` 的速度是 LpVec3，不是 3 个 Short | 第 1.3 节 |
| 7 | 玩家元数据：15 = 主手（`HUMANOID_ARM`，序列化器 42），16 = 皮肤部件，17 = 吸收值，18 = 分数，19/20 = 肩上鹦鹉（`OPTIONAL_UNSIGNED_INT`） | 第 8 节 |
| 8 | `player_command` 没有潜行 action，枚举只有 0..6。潜行走 `player_input` 的 0x20 位。`interact` 的 `usingSecondaryAction` 也写同一个标志（`handleInteract`），M2 不处理 `interact` | 第 10 节 |
| 9 | `player_info_update` 的 bit6 是 `UPDATE_LIST_ORDER`，bit7 是 `UPDATE_HAT`，线上按 bit 从低到高写 | 第 3 节 |
| 10 | `teleport_entity` **不更新**客户端的 delta 基准（只有 `add_entity`、`move_entity_*`、`entity_position_sync` 更新） | 玩家永远不用它，大位移用 `entity_position_sync` |
| 11 | `set_equipment` 的槽位是枚举 ordinal，不是 `EquipmentSlot.id`。副手是 1 不是 5 | 第 11 节 |
| 12 | 客户端从不在本地设置皮肤部件和主手，只靠服务端回发 index 15、16 | 元数据必须也发给玩家自己 |
| 13 | 不要发给自己 `add_entity`：`ClientLevel.addEntity` 会先按 ID 移除旧实体，也就是把 LocalPlayer 删掉 | 配对时跳过自己 |
| 14 | `player_command` 的 `START_FALL_FLYING` 不能只忽略：客户端先在本地进入滑翔，这个状态只有服务端能清 | 下一个元数据周期广播 `set_entity_data`，第 10 节 |

## 1. 公共编码

| 名称 | 线上格式 |
|---|---|
| VarInt / VarLong | 7 位一组，低位在前 |
| Byte / UByte | 1 字节 |
| Short / Int / Long | 大端补码，2 / 4 / 8 字节 |
| Float / Double | IEEE 754 大端，4 / 8 字节 |
| Bool | 1 字节，0 或 1 |
| UUID | 16 字节：高 64 位 Long，再低 64 位 Long（`FriendlyByteBuf.writeUUID`） |
| String(n) | VarInt 字节长度 + UTF-8，n 是字符数上限（`Utf8String`） |
| List | VarInt 个数 + 元素（`ByteBufCodecs.list`） |
| Component | NBT：1 字节 tag 类型 + 内容，没有根名字（`ComponentSerialization.TRUSTED_STREAM_CODEC`）。已有的 `write_text_component` 就是这个格式 |

帧格式和 M1 相同：`VarInt 长度 + VarInt 包ID + 包体`。ID 大于 127 时占两字节：`teleport_entity` 128 = `80 01`，`update_attributes` 134 = `86 01`。

### 1.1 Angle（Byte）

`Mth.packDegrees`：`(byte)floor(angle * 256.0f / 360.0f)`，全程 f32。解码 `byte * 360 / 256`，按有符号字节算。

```rust
fn pack_degrees(angle: f32) -> u8 {
    (angle * 256.0 / 360.0).floor() as i32 as u8
}
```

`[跑]` 0 → `00`，45 → `20`，90 → `40`，-90 → `c0`，180 → `80`，-180 → `80`，179.9 → `7f`，359.9 → `ff`，-0.1 → `ff`，1.4 → `00`，1.41 → `01`。向下取整，不是四舍五入。

### 1.2 定点 delta

`VecDeltaCodec`：`E(v) = Math.round(v * 4096.0)`，每轴 `delta = E(new) - E(base)`。注意是两个绝对坐标分别取整后相减，不是 `E(new - base)`。这样连续 delta 不会累积误差：客户端算 `(E(base) + delta) / 4096`。

- 精度 1/4096 格。
- 范围：每轴 i16，也就是 `[-32768, 32767]`，约 ±8 格。任一轴越界就不能用 delta，要发 `entity_position_sync`。

Java 的 `Math.round` 是 `.5` 向正无穷取整，Rust 的 `f64::round` 是 `.5` 远离零，负数结果不同（-2.5 → Java -2，Rust -3）。客户端用 `Math.round` 重算基准，所以这里要对齐：

```rust
fn java_round(v: f64) -> i64 {
    let floor = v.floor();
    (if v - floor >= 0.5 { floor + 1.0 } else { floor }) as i64
}
fn fixed(v: f64) -> i64 { java_round(v * 4096.0) }
```

例子 `[跑]`：基准 (8.5, 65.0, -3.25) 移到 (8.75, 65.0, -3.375)：x 34816 → 35840，delta +1024 = `04 00`；y 不变 `00 00`；z -13312 → -13824，delta -512 = `fe 00`。

### 1.3 LpVec3（低精度向量）

来源 `net.minecraft.network.LpVec3.write`，`Vec3.LP_STREAM_CODEC`。用在 `add_entity.movement` 和 `set_entity_motion`。

48 位缓冲区 `buffer`：

| 位 | 含义 |
|---|---|
| 0–1 | scale 的低 2 位 |
| 2 | 续位标记：scale 放不进 2 位时为 1，此时后面跟一个 VarInt |
| 3–17 | x，15 位 |
| 18–32 | y，15 位 |
| 33–47 | z，15 位 |

线上顺序是混合字节序：`buffer` 的第 0 字节、第 1 字节，然后 `(buffer >> 16)` 按 **Int 大端**写 4 字节，最后可选 VarInt `scale >> 2`。

编码步骤：

1. 每轴 `sanitize`：NaN 变 0，再钳到 ±1.7179869183e10。
2. `m = max(|x|, |y|, |z|)`。`m < 3.051944088384301e-5` 时只写一个字节 `00`，结束。
3. `scale = ceil(m)`（i64）。`partial = (scale & 3) != scale`。`markers = partial ? (scale & 3) | 4 : scale`。
4. `pack(v) = Math.round((v * 0.5 + 0.5) * 32766.0)`，v 是 `轴值 / scale`。这里的值非负，`f64::round` 结果相同。
5. `buffer = markers | pack(x/scale) << 3 | pack(y/scale) << 18 | pack(z/scale) << 33`。
6. 写 `buffer as u8`、`(buffer >> 8) as u8`、`((buffer >> 16) as i32).to_be_bytes()`。`partial` 时再写 VarInt `(scale >> 2) as i32`。

解码第一字节为 0 表示零向量。`markers` 不可能为 0，因为 `scale >= 1`，`scale & 3 == 0` 时必有续位。

手算 (0.5, 0, -0.25)：`scale = 1`，`markers = 1`；x = round(24574.5) = 24575 = `0x5FFF`；y = 16383 = `0x3FFF`；z = round(12287.25) = 12287 = `0x2FFF`。`buffer = 0x5FFE_FFFE_FFF9`，写出 `f9 ff` 和 `5f fe ff fe`。

`[跑]` 官方编码结果：

| 向量 | 字节 |
|---|---|
| (0, 0, 0) | `00` |
| (1e-5, 0, 0) | `00` |
| (0.5, 0, -0.25) | `f9 ff 5f fe ff fe` |
| (1.5, -2.25, 3.0) | `fb ff ff fc 40 02` |
| (4, 0, 0) | `f4 ff 7f fe ff ff 01` |
| (5, 0, 0) | `f5 ff 7f fe ff ff 01` |

### 1.4 ItemStack（`ItemStack.OPTIONAL_STREAM_CODEC`）

| 字段 | 编码 | 说明 |
|---|---|---|
| count | VarInt | 0 表示空，后面什么都没有 |
| item | VarInt | `minecraft:item` 的注册表 ID，不加 1（`ByteBufCodecs.holderRegistry`） |
| added | VarInt | 增加的组件数，M2 可以写 0 |
| removed | VarInt | 移除的组件数，M2 可以写 0 |
| 组件 | added 个 `VarInt 类型 + 值`，再 removed 个 `VarInt 类型` | |

服务端收到的 `set_creative_mode_slot` 用的是 `OPTIONAL_UNTRUSTED_STREAM_CODEC`：`added` 部分每个值前面多一个 VarInt 字节长度，`removed` 部分不变，其他相同（`DataComponentPatch.DELIMITED_STREAM_CODEC`）。

`[跑]` 组件补丁（`max_stack_size` 类型 ID 1，设为 5；`max_damage` 类型 ID 2，移除）：

| 形式 | 字节 | 含义 |
|---|---|---|
| 普通 | `01 01 01 05 02` | 增 1、减 1、类型 1、值 5、移除类型 2 |
| untrusted | `01 01 01 01 05 02` | 增 1、减 1、类型 1、**长度 1**、值 5、移除类型 2 |

### 1.5 Bundle

`ClientboundBundlePacket` 不是一个包，线上是：`bundle_delimiter`、内部的包、`bundle_delimiter`（`BundlerInfo.unbundlePacket`）。

- `bundle_delimiter`：ID 0，clientbound，空包体。帧是 `01 00`。
- 客户端收到第一个分隔符后缓存之后的包，收到第二个时把它们放进同一个主线程任务依次处理（`PacketBundlePacker`、`ClientPacketListener.handleBundlePacket`）。
- 内部最多 4096 个包，不能有 terminal 包。
- 漏掉第二个分隔符，后面的包全被吞掉。两个分隔符和内容要一次写入同一条出站队列。

Bundle 只保证这些包在客户端主线程的同一个任务里连续处理，不影响每个包的解码。

## 2. 玩家实体常量

| 项 | 值 | 来源 |
|---|---|---|
| `minecraft:entity_type` 里的 `minecraft:player` | **159**（VarInt `9f 01`） | `registries.json` |
| clientTrackingRange | 32 区块，即 512 格 | `EntityTypes.PLAYER` `[跑]` |
| updateInterval | 2 tick | 同上 `[跑]` |
| trackDeltas | false | 同上 `[跑]` |
| 站立尺寸 | 0.6 × 1.8，眼高 1.62 | `Avatar` |
| 潜行尺寸 | 0.6 × 1.5，眼高 1.27 | `Avatar.POSES` |

`mc-bamboo-data` 现在只生成同步注册表，没有 `entity_type`、`item`、`attribute` 的 ID，需要补。

实体 ID：官方从 1 递增，跳过 0（`ServerLevel.getNextEntityId`）。Bamboo 的 `NEXT_ENTITY_ID` 从 1 开始，符合要求。`add_entity` 里的 ID 必须和该玩家自己 `login` 包里的 `entity_id` 相同（官方两处都是 `Entity.getId()`，见 `PlayerList.placeNewPlayer`、`ClientboundAddEntityPacket`）。

## 3. Tab 列表

Tab 列表和实体追踪是两件事：**所有在线玩家**都在每个客户端的 PlayerInfo 表里，和距离无关。

### player_info_update

`minecraft:player_info_update`，ID 71，clientbound。来源 `ClientboundPlayerInfoUpdatePacket.write`、`entryCodec`、`Action`。

| # | 字段 | 编码 | 说明 |
|---|---|---|---|
| 1 | actions | 1 字节位集 | `writeEnumSet`，8 个枚举值刚好 1 字节，bit i = ordinal i |
| 2 | entries | List | 一个包里所有 entry 共用同一组 action |

每个 entry：`UUID`，然后**从低位到高位**写每个置位 action 的内容：

| bit | 掩码 | Action | 内容 |
|---|---|---|---|
| 0 | `0x01` | ADD_PLAYER | String(16) 名字；properties：VarInt 个数（≤16），每个是 String(64) name、String(32767) value、Bool 有签名、[String(1024) signature] |
| 1 | `0x02` | INITIALIZE_CHAT | Bool 有会话；有时：UUID sessionId、Long 过期时间（毫秒）、VarInt 长度 + 公钥字节（≤512）、VarInt 长度 + 签名字节（≤4096） |
| 2 | `0x04` | UPDATE_GAME_MODE | VarInt：0 生存、1 创造、2 冒险、3 旁观 |
| 3 | `0x08` | UPDATE_LISTED | Bool，是否显示在 Tab |
| 4 | `0x10` | UPDATE_LATENCY | VarInt 毫秒 |
| 5 | `0x20` | UPDATE_DISPLAY_NAME | Bool 有值；有时 Component |
| 6 | `0x40` | UPDATE_LIST_ORDER | VarInt |
| 7 | `0x80` | UPDATE_HAT | Bool |

官方在 `createPlayerInitializing` 里置全部 8 位（`0xFF`）。服务端填的值：

| 字段 | 值 |
|---|---|
| 名字 | 游戏名 |
| properties | 离线模式写 0 个 |
| chat session | 不存在，写 `00` |
| game mode | 当前模式 |
| listed | 恒为 true |
| latency | 见下 |
| display name | 不存在，写 `00`（`ServerPlayer.getTabListDisplayName` 返回 null） |
| list order | 0（`getTabListOrder`） |
| hat | `skin_parts & 0x40 != 0` |

例子 `[跑]`，手写字节交给官方解码器，再编码结果完全相同：

```
ff                                                 actions = 全部
01                                                 1 个 entry
06 9a 79 f4 44 e9 47 26 a5 be fc a9 0e 38 aa f5    UUID
05 53 74 65 76 65                                  "Steve"
00                                                 0 个 property
00                                                 没有 chat session
01                                                 创造
01                                                 listed
2a                                                 延迟 42
00                                                 没有 display name
00                                                 list order 0
01                                                 显示帽子
```

服务端要做的事：

| 时机 | 收件人 | 掩码 | 来源 |
|---|---|---|---|
| 玩家加入：先把**已有的所有玩家**发给新玩家 | 新玩家 | `0xFF` | `PlayerList.placeNewPlayer` |
| 紧接着把**新玩家**发给所有人，包括新玩家自己 | 全部 | `0xFF` | 同上 |
| 游戏模式变化 | 全部 | `0x04` | `ServerPlayerGameMode.changeGameModeForPlayer` |
| `client_information` 让帽子位变化 | 全部 | `0x80` | `ServerGamePacketListenerImpl.handleClientInformation` |
| 每 601 tick（`++counter > 600`）广播所有玩家延迟 | 全部 | `0x10` | `PlayerList.tick` |

单 action 的例子 `[跑]`：`80 01 <uuid> 01`（帽子开）、`10 01 <uuid> 2a`（延迟 42）。

延迟：收到 keep-alive 回应时 `latency = (latency * 3 + rtt_ms) / 4`，整数运算，初值 0（`ServerCommonPacketListenerImpl.handleKeepAlive`）。M1 的心跳循环要记录发送时间。

客户端（`ClientPacketListener.handlePlayerInfoUpdate`）：只有带 ADD_PLAYER 的包才新建 `PlayerInfo`。其他 action 碰到未知 UUID 时只打警告并跳过。

皮肤：离线模式没有 `textures` 属性，客户端按 `DefaultPlayerSkin.get(uuid)` 用 UUID 哈希选默认皮肤。其他玩家的皮肤要求签名有效（`PlayerInfo.createSkinLookup`，`requireSecure`），所以别伪造 `textures`。

### player_info_remove

`minecraft:player_info_remove`，ID 70，clientbound。来源 `ClientboundPlayerInfoRemovePacket`。

| # | 字段 | 编码 |
|---|---|---|
| 1 | profileIds | List of UUID |

玩家退出时广播给所有人，在 `remove_entities` **之后**（`PlayerList.remove`）。`[跑]` `01 <uuid>`。

## 4. 谁能看到谁

来源 `ChunkMap.TrackedEntity.updatePlayer`、`ChunkMap.isChunkTracked`、`ServerPlayer.broadcastToPlayer`。

```
visible(viewer, target) =
    viewer != target
    && dx*dx + dz*dz <= range*range        // 当前坐标差，f64，不看 Y
    && broadcast_to(viewer, target)
    && chunk_tracked(viewer, target 所在区块)

range = min(effective, view(viewer) * 16)
effective = entity_broadcast_range_percentage * 512 / 100     // 默认 100，即 512
view(viewer) = clamp(viewer 请求的视距, 2, 服务端视距)
```

- 范围取决于**观察者**的视距，所以不对称：A 看得到 B 时 B 不一定看得到 A。例：服务端视距 10、客户端 12 → 160 格；客户端 2 → 32 格。
- `broadcast_to`：观察者是旁观者时，`target.camera == target` 才可见；否则 target 是旁观者就不可见，其余都可见。M2 全员创造模式，恒为 true。
- `chunk_tracked`：target 的区块在观察者的 `ChunkTrackingView` 里，并且**已经发给客户端**（不在 `PlayerChunkSender.pendingChunks`）。这保证 `add_entity` 到达时区块已加载。target 的区块 = `(floor(x) >> 4, floor(z) >> 4)`。
- 没有滞后区间：条件一旦不成立立刻移除。

官方的重新判定时机 `[读]`：

| 时机 | 判定内容 |
|---|---|
| `ChunkMap.move(A)`，每个有效的移动包都调用 | A 对所有实体，所有玩家对 A |
| `ChunkMap.tick`，实体的 section 变化时 | 该实体对所有玩家；移动过 section 的玩家再对所有实体 |
| `ChunkMap.addEntity` / `removeEntity` | 新玩家的双向 |

客户端静止时也至少每 20 tick 发一次位置包（`LocalPlayer.sendPosition` 的 `positionReminder`），所以 pending 区块发完后最迟约 1 秒内配对。

Bamboo 建议：每 tick 对所有有序玩家对跑一次 `visible`，人少时 O(n²) 够用，协议上看不出差别。状态转换：

- `false → true`：`target.seen_by` 加入 viewer，发配对包（第 5 节）。
- `true → false`：移除，给 viewer 发 `remove_entities`（第 6 节）。

## 5. 把一名玩家介绍给客户端

来源 `ServerEntity.addPairing`、`sendPairingData`。

### 5.1 顺序要求

`player_info_update`（带 ADD_PLAYER）**必须先于** `add_entity`。

`ClientPacketListener.handleAddEntity` → `createEntityFromPacket`：类型是 `EntityTypes.PLAYER` 时，用 `add_entity` 的 UUID 查 `getPlayerInfo`，查不到就打 `Server attempted to add player prior to sending player info`，返回 null，再打 `Skipping Entity with id`，**实体不创建**。查到时用 `playerInfo.getProfile()` 构造 `RemotePlayer`，名字和皮肤都来自这份 profile。

实体没创建时，之后所有针对这个 ID 的包都因 `level.getEntity(id) == null` 被静默丢弃，玩家一直隐形，直到下一次重新配对。

官方靠 `placeNewPlayer` 的顺序保证：先发 info，再 `level.addNewPlayer`。Bamboo 要让 info 和实体包走**同一条每客户端 FIFO 队列**，连接任务和世界线程不能各写各的。

### 5.2 配对包

一个 bundle，顺序固定：

1. `add_entity`
2. `set_entity_data`：全部非默认值，没有就不发
3. `update_attributes`：官方总是发，M2 可省（第 12 节）
4. `set_equipment`：全部非空槽，都空就不发
5. `set_passengers` 等：M2 没有

### add_entity

`minecraft:add_entity`，ID 1，clientbound。来源 `ClientboundAddEntityPacket.write`、构造函数 `(Entity, ServerEntity)`。

| # | 字段 | 编码 | 玩家的取值 |
|---|---|---|---|
| 1 | id | VarInt | 实体 ID |
| 2 | uuid | UUID | 必须等于 ADD_PLAYER 的 profile ID |
| 3 | type | VarInt | 159 |
| 4 | x | Double | `base.x` |
| 5 | y | Double | `base.y` |
| 6 | z | Double | `base.z` |
| 7 | movement | LpVec3 | `last_sent_movement`，M2 恒为零，写 `00` |
| 8 | xRot | Byte Angle | `last_pitch` |
| 9 | yRot | Byte Angle | `last_yaw` |
| 10 | yHeadRot | Byte Angle | `last_head` |
| 11 | data | VarInt | 0 |

**位置和角度取“上次发出去的状态”，不是当前值。** `ServerEntity` 的 delta 基准每个实体只有一份，所有观察者共用。新观察者从 `base` 开始，下一个 delta 才接得上。Bamboo 也应该这样做，这样同一个移动包可以编码一次发给所有人。

`[跑]` 实体 7，(8.5, 65, -3.25)，yaw 和头 90°：

```
07                                                 id
06 9a 79 f4 44 e9 47 26 a5 be fc a9 0e 38 aa f5    uuid
9f 01                                              type = 159
40 21 00 00 00 00 00 00                            x
40 50 40 00 00 00 00 00                            y
c0 0a 00 00 00 00 00 00                            z
00                                                 movement
00 40 40                                           xRot、yRot、yHeadRot
00                                                 data
```

客户端（`LivingEntity.recreateFromPacket`）：把 delta 基准设成包里的坐标，`yBodyRot = yHeadRot = packet.yHeadRot`。

## 6. 移除

### remove_entities

`minecraft:remove_entities`，ID 78，clientbound。来源 `ClientboundRemoveEntitiesPacket`。

| # | 字段 | 编码 |
|---|---|---|
| 1 | entityIds | VarInt 个数 + VarInt ID |

`[跑]` ID 7 和 300：`02 07 ac 02`。官方每次只放一个 ID，格式允许多个。

| 时机 | 动作 |
|---|---|
| `visible` 变 false | 给该 viewer 发 |
| `discard` 导致 `onTrackingEnd` | 对每个已有观察者发一个 ID。拾取先发 `take_item_entity`，剪哞菇先发挂在原实体上的声音，移除后不再发常规同步 |
| 玩家退出 | 给所有 `seen_by` 发，然后广播 `player_info_remove`（`ChunkMap.removeEntity`、`PlayerList.remove`） |
| 退出玩家是观察者 | 从所有 `seen_by` 里删掉它 |

## 7. 持续同步（`ServerEntity.sendChanges`）

### 7.1 每个玩家的同步状态

这些状态每个实体一份，不是每个观察者一份。

| 字段 | 初值 | 官方字段 |
|---|---|---|
| `base` | 开始追踪时的位置 | `positionCodec.base` |
| `last_yaw`、`last_pitch`、`last_head` | 开始追踪时的 Angle | `lastSentYRot`、`lastSentXRot`、`lastSentYHeadRot` |
| `was_on_ground` | 开始追踪时的值 | `wasOnGround` |
| `tick_count` | 0 | `tickCount` |
| `teleport_delay` | 0 | `teleportDelay` |
| `ticks_since_cycle` | -1 | `SteppedInterpolationTracker.ticksSinceLastStep` |
| `seen_by` | 空 | `TrackedEntity.seenBy` |

### 7.2 算法

每个玩家每 tick 调用一次。下面已去掉乘骑（`isPassenger`、`wasRiding`）、矿车、箭、物品展示框的分支，也去掉了 `needsSync`。官方的周期条件是 `needsSync || interval.test(tickCount) || isDirty`，玩家起跳时 `needsSync` 为真（第 12 节）。Bamboo 没有服务端物理，不设这个标记：

```
ticks_since_cycle += 1
if tick_count % 2 == 0 || metadata_dirty {            // updateInterval = 2
    yaw   = pack_degrees(player.yaw)
    pitch = pack_degrees(player.pitch)
    send_rot = yaw != last_yaw || pitch != last_pitch
    teleport_delay += 1

    path = if ticks_since_cycle > 0 { Stepped[(pos, ticks_since_cycle)] } else { Linear(pos) }
    ticks_since_cycle = 0

    send_pos = (pos - base).length_squared() >= 2^-17 || tick_count % 60 == 0

    packet =
        if teleport_delay > 400 || was_on_ground != on_ground {
            was_on_ground = on_ground
            teleport_delay = 0
            Sync
        } else if send_pos {
            match delta(base, pos) {                  // 任一轴越界返回 None
                None    => Sync                       // 这里不重置 teleport_delay
                Some(d) => if send_rot { PosRot(d) } else { Pos(d) }
            }
        } else if send_rot { Rot } else { None }

    if packet 不是 None { 发给 seen_by }
    if metadata_dirty { set_entity_data 发给 seen_by 和玩家自己 }
    if packet 带位置 { base = pos }                   // Sync、Pos、PosRot
    if packet 带角度 { last_yaw = yaw; last_pitch = pitch }   // Sync、PosRot、Rot

    head = pack_degrees(player.head_yaw)
    if head != last_head { rotate_head 发给 seen_by; last_head = head }
}
tick_count += 1
```

一个周期内的包序固定：移动包、`set_entity_data`、`update_attributes`、`rotate_head`。官方在 `needsSync` 周期里还有一个 `set_entity_motion`，排在移动包之前。

常量（`ServerEntity`）：`TOLERANCE_LEVEL_POSITION` = 2⁻¹⁷（字节码里是 double `7.62939453125E-6`）。它和距离的**平方**比较，所以实际阈值约 0.00276 格。`FORCED_POS_UPDATE_PERIOD` = 60。`FORCED_TELEPORT_PERIOD` = 400。

### 7.3 什么时候发哪个包

`[跑]` 下表来自用官方 `ServerEntity.sendChanges` 跑脚本化移动的真实输出（实体 ID 7，interval 2）：

| tick | 情况 | 发出的包 |
|---|---|---|
| 0 | 首个周期，强制位置 | `move_entity_pos 07 00 0000 0000 0000`（Linear） |
| 60、120、… | 静止，每 60 tick 强制 | `move_entity_pos 07 02 02 0000 0000 0000`（1 步，delta 为 0） |
| 126 | 走路，每周期 0.2 格 | `move_entity_pos 07 02 02 0333 0000 0000` |
| 132 | 只改 yaw，不移动 | `move_entity_rot 07 00 40 00` |
| 134 | 边走边转 | `move_entity_pos_rot 07 02 02 0333 0000 0000 4e 00` |
| 136 | 只移动 0.002 格，低于阈值 | 不发，`base` 不变 |
| 138、140 | `onGround` 翻转 | `entity_position_sync` |
| 142 | x 跳 10 格，超过 delta 范围 | `entity_position_sync` |
| 143 | 元数据变脏，触发额外周期 | `move_entity_pos 07 02 01 019a 0000 0000`（ticks = 1），然后 `set_entity_data`（含自己） |
| 940 | 距上次重置满 401 个周期 | `entity_position_sync` |

`ReviewCheck.java` 补了 `needsSync`（手动置位，模拟 `jumpFromGround`；另一次独立运行，tick 从 0 重新计）：

| tick | 情况 | 发出的包 |
|---|---|---|
| 5（奇数） | 起跳：`needsSync`，速度 (0, 0.42, 0)，`onGround` 变 false | `set_entity_motion`，然后 `entity_position_sync`（Stepped，ticks = 1），都只发观察者 |

结论：

- 全量同步的触发条件：`onGround` 变化（每次起跳和落地都发）、delta 越界、每 401 个周期。玩家每周期 2 tick，也就是约 802 tick（约 40 秒）一次，额外周期会让它提前。
- 静止玩家每 60 tick 还有一个 delta 为 0 的 `move_entity_pos`。
- 官方 `trackDeltas = false`，走路时不发 `set_entity_motion`，但每次起跳会发一个（第 12 节）。Bamboo 都不发。

### 7.4 Linear 和 Stepped

`ServerPlayer` 没有覆盖 `LivingEntity.createInterpolationHandler`，服务端用的是 `SteppedInterpolationTracker`（`[读]`）。所以除首周期外官方都发 **1 步的 Stepped**，ticks 是距上个周期的 tick 数，1 或 2（`[跑]`）。

例外 `[读]`：实体在方块上弹起时 `Entity.restituteMovementAfterCollisions` 置 `syncPosition`，`updateTracking` 会在周期之外先记一步，这时官方可能发 2 步的 Stepped。Bamboo 不模拟物理，不用管。

客户端两种都接受。`RemotePlayer` 用 `SteppedInterpolationHandler`，`interpolationSteps = updateInterval = 2`：Linear 按一步 2 tick 处理，Stepped 按包里的 ticks 处理。ticks = 2 时两者结果相同。积压时 `advance` 会加速追上。`[读]`

**Bamboo 跟官方一样：`ticks_since_cycle > 0` 用 1 步 Stepped，否则 Linear。** 多一个字节，换来和官方完全相同的客户端路径。

周期间隔保持 2 tick。每 tick 发 Linear 也能工作，但客户端按 2 tick 一步排队，会持续走追赶逻辑。

### move_entity_pos

`minecraft:move_entity_pos`，ID 54，clientbound。来源 `ClientboundMoveEntityPacket.Pos.write`、`VecDelta.write`。

| # | 字段 | 编码 | 说明 |
|---|---|---|---|
| 1 | entityId | VarInt | |
| 2 | properties | VarInt | `(onGround ? 1 : 0) \| stepCount << 1` |
| 3a | stepCount = 0 时 | Short xa、Short ya、Short za | Linear，第 1.2 节的 delta |
| 3b | stepCount = n 时 | n 组 `VarInt ticks, Short xa, Short ya, Short za` | Stepped，每步相对上一步。Bamboo 只用 n = 1，此时相对 `base` |

`[跑]` delta (1024, 0, -512)，onGround = true：

```
07 01 04 00 00 00 fe 00        Linear：properties = 1
07 03 02 04 00 00 00 fe 00     1 步：properties = 3，ticks = 2
```

客户端解码时要求 `stepCount <= 剩余字节 / 7`。

### move_entity_pos_rot

`minecraft:move_entity_pos_rot`，ID 55，clientbound。来源 `ClientboundMoveEntityPacket.PosRot.write`。

| # | 字段 | 编码 |
|---|---|---|
| 1–3 | 同 `move_entity_pos` | |
| 4 | yRot | Byte Angle |
| 5 | xRot | Byte Angle |

`[跑]` onGround = false，yRot `40`，xRot `e0`：`07 02 02 04 00 00 00 fe 00 40 e0`。

### move_entity_rot

`minecraft:move_entity_rot`，ID 57，clientbound。来源 `ClientboundMoveEntityPacket.Rot.write`。ID 不连续：56 是 `move_minecart_along_track`。

| # | 字段 | 编码 |
|---|---|---|
| 1 | entityId | VarInt |
| 2 | onGround | Bool |
| 3 | yRot | Byte Angle |
| 4 | xRot | Byte Angle |

`[跑]` `07 01 40 e0`。

### entity_position_sync

`minecraft:entity_position_sync`，ID 35，clientbound。来源 `ClientboundEntityPositionSyncPacket.STREAM_CODEC`、`PositionPath.STREAM_CODEC`。

| # | 字段 | 编码 | 说明 |
|---|---|---|---|
| 1 | id | VarInt | |
| 2 | pathType | VarInt | 0 = LINEAR，1 = STEPPED |
| 3a | LINEAR | Double x、y、z | |
| 3b | STEPPED | VarInt n，n 组 `Double x, Double y, Double z, VarInt tickOffset` | n ≥ 1，空列表解码会抛异常。注意 ticks 在坐标**后面**，和 `VecDelta` 相反 |
| 4 | yRot | Float | 真实角度，不是 Byte |
| 5 | xRot | Float | |
| 6 | onGround | Bool | |

`[跑]` (8.5, 65, -3.25)，yaw 90，pitch 0，onGround = true：

```
07 00 <24 字节坐标> 42 b4 00 00 00 00 00 00 01       LINEAR
07 01 01 <24 字节坐标> 02 42 b4 00 00 00 00 00 00 01  STEPPED，1 步，ticks = 2
```

客户端（`handleEntityPositionSync`）：先把 delta 基准设成终点。实体在 ticking 且距离平方不超过 4096（64 格）时走插值，否则直接 `snapTo`。

### rotate_head

`minecraft:rotate_head`，ID 85，clientbound。来源 `ClientboundRotateHeadPacket.write`。

| # | 字段 | 编码 |
|---|---|---|
| 1 | entityId | VarInt |
| 2 | yHeadRot | Byte Angle |

玩家的 `head_yaw` 就是 `yaw`：`Player.aiStep` 每 tick 执行 `yHeadRot = getYRot()`。yaw 变了必须发这个包，否则别人看到身体转了头没转。身体朝向由客户端算，线上没有。客户端用 3 步插值（`lerpHeadTo(yaw, 3)`）。

官方的头比身体晚一个周期发，因为 `aiStep` 跑在 `sendChanges` 之后。Bamboo 让两者同周期发即可。

### teleport_entity

`minecraft:teleport_entity`，ID 128，clientbound。来源 `ClientboundTeleportEntityPacket`、`PositionMoveRotation.STREAM_CODEC`、`Relative`。**M2 不发。**

| # | 字段 | 编码 |
|---|---|---|
| 1 | id | VarInt |
| 2–4 | x、y、z | Double |
| 5–7 | dx、dy、dz | Double |
| 8 | yRot | Float |
| 9 | xRot | Float |
| 10 | relatives | Int 位掩码：X 1、Y 2、Z 4、Y_ROT 8、X_ROT 0x10、DELTA_X 0x20、DELTA_Y 0x40、DELTA_Z 0x80、ROTATE_DELTA 0x100 |
| 11 | onGround | Bool |

`[跑]` 总长 62 字节。

官方只在实体没有 updateInterval 或 `SERVER_AND_CLIENT` 移动模式时发给观察者（`Entity.sendTeleportTransitionToPlayers`），玩家两者都不是。服务器传送玩家时，给玩家本人发 `player_position`，观察者靠下一周期的普通同步，超过 delta 范围时自然走 `entity_position_sync`。

`handleTeleportEntity` 不更新 delta 基准，之后的 `move_entity_*` 会按旧基准算，玩家会跳回去。

## 8. 元数据

### set_entity_data

`minecraft:set_entity_data`，ID 101，clientbound。来源 `ClientboundSetEntityDataPacket`、`SynchedEntityData.DataValue.write`。

| # | 字段 | 编码 |
|---|---|---|
| 1 | id | VarInt |
| 2 | items | 重复：`UByte index, VarInt serializerId, 值` |
| 3 | 结束符 | UByte `0xFF` |

没有个数前缀，靠 `0xFF` 结束，所以 index 上限是 254。

`[跑]` 潜行 + 冲刺 + 蹲姿 + 20 血 + 左手 + 全部皮肤部件：

```
07
00 00 0a          index 0，BYTE，0x02 | 0x08
06 14 05          index 6，POSE (20)，CROUCHING
09 03 41 a0 00 00 index 9，FLOAT，20.0
0f 2a 00          index 15，HUMANOID_ARM (42)，LEFT
10 00 7f          index 16，BYTE，0x7f
ff
```

类型写错后果很重：`SynchedEntityData.assignValue` 发现序列化器和该 index 不符时抛 `IllegalStateException`，index 超范围时数组越界，都会走 `onPacketError`，客户端断开连接（`disconnect.packetError`）。

### 序列化器 ID

注册顺序不等于字段声明顺序，以 `EntityDataSerializers` 的 static 块为准。`[跑]`

| ID | 名称 | 线上值 |
|---|---|---|
| 0 | BYTE | 1 字节 |
| 1 | INT | **VarInt**，不是 Int |
| 2 | LONG | VarLong |
| 3 | FLOAT | Float |
| 4 | STRING | String(32767) |
| 5 | COMPONENT | Component |
| 6 | OPTIONAL_COMPONENT | Bool + [Component] |
| 7 | ITEM_STACK | 第 1.4 节 |
| 8 | BOOLEAN | Bool |
| 11 | OPTIONAL_BLOCK_POS | Bool + [BlockPos，`FriendlyByteBuf.writeBlockPos`]，玩家默认为空 |
| 17 | PARTICLES | List of 粒子 |
| 19 | OPTIONAL_UNSIGNED_INT | VarInt，值加 1，0 表示空 |
| 20 | POSE | VarInt |
| 42 | HUMANOID_ARM | VarInt：0 左、1 右 |

其余：9 ROTATIONS、10 BLOCK_POS、12 DIRECTION、13 OPTIONAL_LIVING_ENTITY_REFERENCE、14 BLOCK_STATE、15 OPTIONAL_BLOCK_STATE、16 PARTICLE、18 VILLAGER_DATA、21 CAT_VARIANT、22 CAT_SOUND_VARIANT、23 COW_VARIANT、24 COW_SOUND_VARIANT、25 WOLF_VARIANT、26 WOLF_SOUND_VARIANT、27 FROG_VARIANT、28 PIG_VARIANT、29 PIG_SOUND_VARIANT、30 CHICKEN_VARIANT、31 CHICKEN_SOUND_VARIANT、32 ZOMBIE_NAUTILUS_VARIANT、33 OPTIONAL_GLOBAL_POS、34 PAINTING_VARIANT、35 SNIFFER_STATE、36 ARMADILLO_STATE、37 COPPER_GOLEM_STATE、38 WEATHERING_COPPER_STATE、39 VECTOR3、40 QUATERNION、41 RESOLVABLE_PROFILE、43 DYE_COLOR。

### 玩家的元数据序号

继承链 `Entity → LivingEntity → Avatar → Player`，每层接着上一层编号（`ClassTreeIdRegistry`）。`ServerPlayer` 没有新增。`[跑]` 反射读取了每个 accessor 的 ID 和序列化器。

| index | 官方字段 | 序列化器 | 默认值 | 所属类 |
|---|---|---|---|---|
| 0 | DATA_SHARED_FLAGS_ID | 0 BYTE | 0 | Entity |
| 1 | DATA_AIR_SUPPLY_ID | 1 INT | 300 | Entity |
| 2 | DATA_CUSTOM_NAME | 6 OPTIONAL_COMPONENT | 空 | Entity |
| 3 | DATA_CUSTOM_NAME_VISIBLE | 8 BOOLEAN | false | Entity |
| 4 | DATA_SILENT | 8 BOOLEAN | false | Entity |
| 5 | DATA_NO_GRAVITY | 8 BOOLEAN | false | Entity |
| 6 | DATA_POSE | 20 POSE | STANDING | Entity |
| 7 | DATA_TICKS_FROZEN | 1 INT | 0 | Entity |
| 8 | DATA_LIVING_ENTITY_FLAGS | 0 BYTE | 0 | LivingEntity |
| 9 | DATA_HEALTH_ID | 3 FLOAT | 1.0（构造函数立刻设成 20.0） | LivingEntity |
| 10 | DATA_EFFECT_PARTICLES | 17 PARTICLES | 空 | LivingEntity |
| 11 | DATA_EFFECT_AMBIENCE_ID | 8 BOOLEAN | false | LivingEntity |
| 12 | DATA_ARROW_COUNT_ID | 1 INT | 0 | LivingEntity |
| 13 | DATA_STINGER_COUNT_ID | 1 INT | 0 | LivingEntity |
| 14 | SLEEPING_POS_ID | 11 OPTIONAL_BLOCK_POS | 空 | LivingEntity |
| 15 | DATA_PLAYER_MAIN_HAND | 42 HUMANOID_ARM | RIGHT (1) | Avatar |
| 16 | DATA_PLAYER_MODE_CUSTOMISATION | 0 BYTE | 0 | Avatar |
| 17 | DATA_PLAYER_ABSORPTION_ID | 3 FLOAT | 0 | Player |
| 18 | DATA_SCORE_ID | 1 INT | 0 | Player |
| 19 | DATA_SHOULDER_PARROT_LEFT | 19 OPTIONAL_UNSIGNED_INT | 空 | Player |
| 20 | DATA_SHOULDER_PARROT_RIGHT | 19 OPTIONAL_UNSIGNED_INT | 空 | Player |

index 0 的位（`Entity.FLAG_*`）：

| 位 | 掩码 | 含义 |
|---|---|---|
| 0 | `0x01` | 着火 |
| 1 | `0x02` | **按住潜行键**（`isShiftKeyDown`，名牌变暗） |
| 2 | `0x04` | 未使用 |
| 3 | `0x08` | **冲刺** |
| 4 | `0x10` | 游泳 |
| 5 | `0x20` | 隐身 |
| 6 | `0x40` | 发光 |
| 7 | `0x80` | 滑翔 |

index 6 的 Pose（`Pose`，VarInt）：STANDING 0、FALL_FLYING 1、SLEEPING 2、SWIMMING 3、SPIN_ATTACK 4、CROUCHING 5、DYING 7。

index 8 的位（`LivingEntity`）：`0x01` 正在使用物品，`0x02` 用副手，`0x04` 旋转攻击。M2 不用。

index 16 的位（`PlayerModelPart`）：`0x01` 披风、`0x02` 夹克、`0x04` 左袖、`0x08` 右袖、`0x10` 左裤腿、`0x20` 右裤腿、`0x40` 帽子。**服务端默认 0，也就是全部隐藏。** 客户端默认全开（`Options.modelParts`），上报 `0x7f`。

### 何时发什么

| 场景 | 内容 | 收件人 |
|---|---|---|
| 配对 | 全部非默认值，index 升序（`getNonDefaultValues`）。一般是 9 = 20.0、16 = 客户端上报值，再加上此刻非默认的 0、6、15 | 新观察者 |
| 玩家进服后第一个周期 | 官方靠 `isDirty` 发出 9 和 16（以及非默认的 15） | 观察者和**玩家自己** |
| 值变化 | 只发变化的 index | 观察者和**玩家自己**（`sendToTrackingPlayersAndSelf`） |

`metadata_dirty` 会让当 tick 进入周期（第 7.2 节）。没有移动包时也照发。

发给自己不能省：`DATA_PLAYER_MODE_CUSTOMISATION` 和 `DATA_PLAYER_MAIN_HAND` 在客户端只由这个包写入。M1 没发，所以现在玩家的 F5 和背包模型应该看不到外层皮肤（读代码推断，UNVERIFIED-1）。

`RemotePlayer.updatePlayerPose` 是空方法：其他玩家的姿势完全由 index 6 决定，客户端不会根据潜行位自己推算。所以潜行要同时改 index 0 和 index 6。

### 回到默认值

Bamboo 的实体（`entity_tracking.rs`）配对时只发非默认的项；某一项从非默认回到默认时，`dirty_items` 发 `default_entity_data` 给的值。这个值有三条要求：

- 序列化器和官方这种实体这个 index 的一致，否则原版客户端按上面说的断线。2026-12 玩家飞着跑新地形断线就是这个：沙砾、沙子掉下来变成的物品被合并、变空，index 8 旧代码按牛兜底发 `LivingFlags(0)`（BYTE），官方是 ITEM_STACK。现在即使小编号物品已经 tick 过，被并空也会当场离表、解除配对，不再发空堆的 index 8。回默认的字节由 `non_mob_metadata_resets_use_matching_serializers` 和下表的槽位对拍检查。
- 和官方 `defineSynchedData` 的初始值逐字节一样（客户端新建实体时就是这个值，配对时省掉的项客户端看到的也是它）。比如 index 1 氧气是 `getMaxAirSupply()`：海豚 4800、美西螈 6000。
- 官方初始值每个实例随机的项（僵尸村民的 `DATA_VILLAGER_DATA`，`initializeZombieVillagerData`）没有「默认」，必须一直发。投掷物、烟花、末影之眼、火球的 index 8 官方存的是新的 `ItemStack`，不会和初始值相同，也一直发、不回默认。

检查工具：

| 工具 | 查什么 |
|---|---|
| `cargo run -p mc-bamboo-vanilla -- entity-data java` | 官方每种实体的槽位表（`EntityDataOracle.java`）对 Bamboo 每种实体的配对项和每个 index 的回默认值：槽位存在、序列化器相同、字节等于官方初始值、随机初始值的槽不许回默认。`--break-self-test` 把物品 index 8 换回 `LivingFlags(0)`，必须报错。 |
| `entity-oracle java` | 掉落物和经验球合并，按实体阶段及其后的跟踪同步分别逐包比字节，两种驱动都比。官方 `ServerLevel.tick` 先跑 `ChunkMap.tick`，再跑实体；`discard` 通过 `onTrackingEnd` 当场给已有观察者发一个 ID 的移除包，幸存者的变化在下一次同步发。 |
| 协议探针（`Probe.java`） | 收到的每个 `SetEntityData` 按官方槽位表核对序列化器（表建不出来也算失败）；两堆沙砾物品合并的确定性场景：先冻结，ID 小的 1 个静止，ID 大的 2 个第 2 刻跨格。只走两刻，确认先移除小堆，再收到大堆 3 个，小堆没有空堆更新。 |
| `tools/mc-bamboo-vanilla/explore.sh <端口> <种子> [秒数] [格每秒] [路线] [飞法]` | 按玩家的配置起新世界，`ExploreVerifier.java`（无头原版客户端）创造飞行或鞘翅加烟花跑图，用官方代码读每个区块、光照、实体包，并记服务端每 10 秒的刻耗时。用法写在脚本开头。 |

## 9. 挥手

没有 `swing` 包。M2 处理两条路径：

| 触发 | 客户端发什么 | 服务端广播 |
|---|---|---|
| 左键（打空气、挖方块、打实体，按住挖掘时持续发。`Minecraft.startAttack`、`continueAttack`） | `punch` | `swing_animation`，MAIN_HAND，物品的 attack 动画，**只发观察者** |
| 右键放方块成功 | `use_item_on`，没有挥手包。客户端本地挥手（`Minecraft.startUseItem`） | `swing_animation`，`use_item_on` 里的 hand，**只发观察者** |

放方块的来源：`BlockItem.useOn` 返回 `InteractionResult.SUCCESS`，它的 `swingSource` 是 `PREDICTED`，`handleUseItemOn` 传 `sendToSwingingEntity = false`。结果是 `SERVER_ONLY` 时才发给自己，M2 碰不到。

官方的 `handleUseItemOn` 有两个 `swingAndResetAttackStrength` 调用点，字节码确认都在。`SwingState.startIfAble` 在 `ticks == 0` 时不拦截（`[跑]`：同一 tick 第二次调用返回 true），所以会发两次。Bamboo 发一次就够，客户端的 `swing` 重新开始同一段动画。

`SwingState` 还会丢弃动画前半段里的重复挥手（`[跑]`：duration 6 时，开始后第 1 到 3 tick 返回 false，第 4 tick 返回 true）。Bamboo 不用实现：客户端自己也跑 `startIfAble`，多发的包会被忽略。

动画值：默认 `SwingAnimation.DEFAULT` = (WHACK, 6)。物品没有自定义 `attack_animation` / `interact_animation` 组件时都是它。官方里只有长矛这类设了 STAB（`Item.Properties.spear`）。处理 `punch` 时读主手物品的 `attack_animation`，先看物品补丁，再查默认组件表。显式移除该组件时用 (WHACK, 6)。

其他 `swing_animation` 来源 M2 都不做：`use_item`（`handleUseItem`）、`interact`（`handleInteract`）、丢物品（`LivingEntity.drop`，`player_action` 4、5）。手持带 `piercing_weapon` 组件的物品（长矛）时客户端不发 `punch`，改发 `player_action` 8 `STAB`（`MultiPlayerGameMode.piercingAttack`），官方在 `PiercingWeapon.attack` 里挥手。服务端处理 `STAB` 和 `punch` 时共用同一套攻击动画读取逻辑。

### punch

`minecraft:punch`，ID 46，serverbound。来源 `ServerboundPunchPacket`、`ServerGamePacketListenerImpl.handlePunch`。

包体为空。服务端：给 `seen_by` 发 `swing_animation`。

### swing_animation

`minecraft:swing_animation`，ID 123，clientbound。来源 `ClientboundSwingAnimationPacket`、`SwingAnimation.STREAM_CODEC`、`LivingEntity.swing`。

| # | 字段 | 编码 | 值 |
|---|---|---|---|
| 1 | entityId | VarInt | |
| 2 | hand | VarInt | 0 主手、1 副手 |
| 3 | type | VarInt | 0 NONE、1 WHACK、2 STAB |
| 4 | duration | VarInt | tick |

`[跑]` 主手默认：`07 00 01 06`。完整帧：`05 7b 07 00 01 06`。副手 STAB 10：`07 01 02 0a`。

### animate

`minecraft:animate`，ID 2，clientbound。来源 `ClientboundAnimatePacket`、`ClientPacketListener.handleAnimate`。**M2 不发。**

| # | 字段 | 编码 | 值 |
|---|---|---|---|
| 1 | id | VarInt | |
| 2 | action | UByte | 0 WAKE_UP、1 CRITICAL_HIT、2 MAGIC_CRITICAL_HIT |

把旧协议的“0 = 挥主手”发过来，客户端会执行 `stopSleepInBed`。

## 10. 潜行和冲刺

客户端每 tick（`LocalPlayer.sendChanges`）依次发：`player_input`（仅变化时）、`player_command`（冲刺状态变化时）、`move_player_*`。

### player_input：潜行

`minecraft:player_input`，ID 43，serverbound。来源 `ServerboundPlayerInputPacket`、`Input.STREAM_CODEC`、`handlePlayerInput`。

| # | 字段 | 编码 |
|---|---|---|
| 1 | flags | Byte |

| 掩码 | 按键 |
|---|---|
| `0x01` | forward |
| `0x02` | backward |
| `0x04` | left |
| `0x08` | right |
| `0x10` | jump |
| `0x20` | **shift** |
| `0x40` | sprint |

`[跑]` 前进 + 潜行 + 冲刺键：`61`。

服务端：

1. `shift = flags & 0x20 != 0`，写进 index 0 的 `0x02` 位。
2. 更新姿势（`Player.getDesiredPose`）：`shift && !flying` 时 CROUCHING，否则 STANDING。创造飞行时按 shift 是下降，姿势不变，但 `0x02` 位照样置 1。

`0x40` 只是按键状态，不代表正在冲刺。服务端只把它存进 `lastClientInput`，用于进度条件（`PlayerPredicate`）。

简化：官方的 `updatePlayerPose` 还要检查碰撞（低矮空间强制蹲下或爬行）和睡觉、游泳、滑翔。M2 只做上面这条规则。

### player_command：冲刺

`minecraft:player_command`，ID 42，serverbound。来源 `ServerboundPlayerCommandPacket`、`handlePlayerCommand`、`LocalPlayer.sendIsSprintingIfNeeded`。

| # | 字段 | 编码 | 说明 |
|---|---|---|---|
| 1 | id | VarInt | 玩家自己的实体 ID，官方服务端不读 |
| 2 | action | VarInt | 枚举 ordinal |
| 3 | data | VarInt | 只有 START_RIDING_JUMP 用，其余 0 |

| action | 名称 | M2 处理 |
|---|---|---|
| 0 | STOP_SLEEPING | 忽略 |
| 1 | START_SPRINTING | 置 index 0 的 `0x08` |
| 2 | STOP_SPRINTING | 清 index 0 的 `0x08` |
| 3 | START_RIDING_JUMP | 忽略 |
| 4 | STOP_RIDING_JUMP | 忽略 |
| 5 | OPEN_INVENTORY | 忽略 |
| 6 | START_FALL_FLYING | 检查滑翔条件，同步共享标志，见下 |

`[跑]` 实体 7 开始冲刺：`07 01 00`。开始滑翔：`07 06 00`。

#### START_FALL_FLYING

这个 action 不能只忽略。来源：`LocalPlayer.aiStep`，`Player.tryToStartFallFlying`、`startFallFlying`，`LivingEntity.travel`、`travelFallFlying`、`updateFallFlying`、`stopFallFlying`，`ServerGamePacketListenerImpl.handlePlayerCommand`。`[读]`

1. 穿着鞘翅在空中按跳跃时，客户端**先在本地**置 index 0 的 `0x80`，再发这个包。
2. 之后 `LivingEntity.travel` 走 `travelFallFlying`。这条路径不读 WASD，落地后也不会退出。
3. 客户端清不掉这一位：`updateFallFlying` 的清除分支要求 `!level().isClientSide()`。本地唯一的清除点是 `travelFallFlying` 里的 `onClimbable()`。

所以服务端不回应时，玩家落地后仍在滑翔，走不了路，只有爬上梯子或重连才能恢复。创造模式物品栏里拿件鞘翅就能走到这一步。

服务端接受请求时设置 index 0 的 `0x80`。实体同步阶段将标志和滑翔姿势发给本人及观察者，
并在滑翔速度变化时向观察者发送 `set_entity_motion`。持续滑翔每 10 刻发出一次游戏事件，
每 20 刻检查装备耐久。落地、进水、失去可用装备或其它条件结束滑翔后，同步清除标志。

拒绝请求时 `stopFallFlying()` 先 `setSharedFlag(7, true)` 再 `setSharedFlag(7, false)`：同一刻值没变，
但 `SynchedEntityData` 的 0 号被标脏。下一个 `ServerEntity.sendChanges` → `sendDirtyEntityData()`
把这一项按 `packDirty` 的 index 升序写进 `set_entity_data`，用 `sendToTrackingPlayersAndSelf` 发给
本人和所有观察者，不是请求到达时立刻私发。所以即使观察者此前没收到过滑翔状态，也会收到当前
（不含 `0x80`）的标志字节。Bamboo 的同步状态里用「强制脏的 0 号」记这一项，和同周期真正变了的项
合并成一个包；0 号排在其它项前面，值取周期开始时的当前字节。

`[跑]` 实体 7 的下一个周期，没有潜行和冲刺：`07 00 00 00 ff`，完整帧 `06 65 07 00 00 00 ff`。
正在冲刺（还没进过周期）：`07 00 00 08 ff`。

官方的冲刺还会加 `movement_speed` 修饰符（`LivingEntity.setSprinting`），再用 `update_attributes` 同步。`RemotePlayer` 的位置来自插值，不跑移动物理（`noPhysics = true`，`aiStep` 不调 `travel`），所以对别人的画面没有影响。

`hasClientLoaded()` 门槛：`handlePlayerInput`（`setLastClientInput` 不受限，`setShiftKeyDown` 受限）和 `handlePlayerCommand` 都检查它。**进服时它是 false**：`ServerGamePacketListenerImpl` 的构造函数调 `restartClientLoadTimerAfterRespawn`，把 `clientLoadedTimeoutTimer` 设成 60。收到 `player_loaded`（serverbound，ID 44，`handleAcceptPlayerLoad`）时清零，否则 60 个玩家 tick 后放行。死亡等待重生时和重生后也是这样。

M2 不用实现这个门槛：客户端的 `LocalPlayer.sendChanges` 也要等自己的 `hasClientLoaded()`，它在发 `player_loaded` 时才置真（`ClientPacketListener.notifyPlayerLoaded`），所以 `player_input`、`player_command` 总在 `player_loaded` 之后到达。

### player_abilities：飞行状态

`minecraft:player_abilities`，ID 40，serverbound。来源 `ServerboundPlayerAbilitiesPacket`、`handlePlayerAbilities`。

| # | 字段 | 编码 |
|---|---|---|
| 1 | flags | Byte，`0x02` = 正在飞行 |

`flying = (flags & 0x02 != 0) && may_fly`。只用于上面的姿势判断。

### client_information：视距、皮肤部件、主手

`minecraft:client_information`，Configuration 状态 ID 0，Play 状态 ID 14，serverbound。来源 `ClientInformation.write`、`ServerConfigurationPacketListenerImpl.handleClientInformation`、`ServerGamePacketListenerImpl.handleClientInformation`、`ServerPlayer.updateOptions`。

| # | 字段 | 编码 | 用途 |
|---|---|---|---|
| 1 | language | String(16) | |
| 2 | viewDistance | Byte | 第 4 节的 `view(viewer)` |
| 3 | chatVisibility | VarInt | 聊天规格 |
| 4 | chatColors | Bool | |
| 5 | modelCustomisation | UByte | 写入 index 16 |
| 6 | mainHand | VarInt | 写入 index 15 |
| 7 | textFilteringEnabled | Bool | |
| 8 | allowsListing | Bool | |
| 9 | particleStatus | VarInt | |

`[跑]` `05 7a 68 5f 63 6e 0c 00 01 7f 01 00 01 00`（zh_cn，视距 12，全部皮肤部件，右手）。

客户端在登录确认后立刻发一次（`ClientHandshakePacketListenerImpl`，Configuration 状态），之后只在选项变化时于 Play 状态发（`broadcastClientInformation`）。**M1 把 Configuration 里的这个包当 `Other` 丢了，M2 必须解码并保存。**

Play 状态收到时：更新视距和元数据。帽子位（`0x40`）变化时再广播 `UPDATE_HAT`。

## 11. 装备

### set_equipment

`minecraft:set_equipment`，ID 104，clientbound。来源 `ClientboundSetEquipmentPacket.write`。

| # | 字段 | 编码 | 说明 |
|---|---|---|---|
| 1 | entity | VarInt | |
| 2 | slots | 重复：`Byte slot, ItemStack` | 不是最后一项时 slot 或上 `0x80`。没有个数前缀，至少一项 |

槽位是 `EquipmentSlot` 的 **ordinal**，低 7 位：

| ordinal | 槽 | `EquipmentSlot.id`（不要用） |
|---|---|---|
| 0 | MAINHAND | 0 |
| 1 | OFFHAND | 5 |
| 2 | FEET | 1 |
| 3 | LEGS | 2 |
| 4 | CHEST | 3 |
| 5 | HEAD | 4 |
| 6 | BODY | 6 |
| 7 | SADDLE | 7 |

`[跑]` 主手 64 个石头（物品 ID 1）、清空副手、头戴钻石头盔（物品 ID 1084）：

```
07                 entity
80 40 01 00 00     MAINHAND | 0x80，count 64，item 1，0 增 0 减
81 00              OFFHAND | 0x80，count 0 = 空
05 01 bc 08 00 00  HEAD，无续位，count 1，item 1084，0 增 0 减
```

服务端（`LivingEntity.detectEquipmentUpdates`，每 tick）：比较各槽和上次发出的值，有变化就只发变化的槽，按 ordinal 排序，**只发 `seen_by`，不发自己**。变成空也要发，count 写 0。配对时发全部非空槽。

主手是快捷栏当前选中格（`PlayerEquipment.get`），所以切换 `set_carried_item` 也会触发。比较用 `ItemStack.matches`：物品、数量、组件都相同才算没变。

### set_carried_item

`minecraft:set_carried_item`，ID 54，serverbound。来源 `ServerboundSetCarriedItemPacket`、`handleSetCarriedItem`。

| # | 字段 | 编码 | 说明 |
|---|---|---|---|
| 1 | slot | Short | 快捷栏下标 0..8。越界时官方只打警告，不断开 |

服务端：保存选中格。主手随之变化，下一次装备比较会发 `set_equipment`。`[跑]` 第 3 格：`00 03`。

### set_creative_mode_slot

`minecraft:set_creative_mode_slot`，ID 57，serverbound。来源 `ServerboundSetCreativeModeSlotPacket`、`handleSetCreativeModeSlot`。

| # | 字段 | 编码 | 说明 |
|---|---|---|---|
| 1 | slotNum | Short | `InventoryMenu` 的编号，1..45 有效。小于 0 表示丢出物品，M2 忽略 |
| 2 | itemStack | ItemStack，第 1.4 节的 untrusted 形式 | count 0 表示清空槽位 |

`[跑]` 快捷栏第 0 格放 1 个石头：`00 24 01 01 00 00`（slot 36、count 1、item 1、0 增 0 减）。

`InventoryMenu` 编号：1–4 合成格、5 HEAD、6 CHEST、7 LEGS、8 FEET、9–35 背包、36–44 快捷栏（格 = slot - 36）、45 OFFHAND。

服务端：`has_infinite_materials`（`abilities.instabuild`，M2 恒为 true）时写入槽位。官方还要求 `count <= maxStackSize`，否则忽略。这个上限在物品组件里，M2 没有物品数据，不做这个检查。

M2 简化：组件按 `blocks-inventory.md` 2.5、8.3 当不透明字节保留，只用于发回本人（F 换手、中键）。发给观察者的 `set_equipment` 一律写空组件，带组件的物品别人看到的是基础外观，比如没有附魔光效。不要把这些字节转发给其他玩家：服务端没有校验过内容，非法字节会让对方解码失败并断线。比较装备变化时看 `(item, count)` 就够了。

### 主副手交换

按 F 交换主副手发 `player_action`（ID 41）action 7 `SWAP_ITEM_WITH_OFFHAND`（`Minecraft.handleKeybinds`）。客户端不做预测，要等服务端交换后回发槽位（`handlePlayerAction`）。处理按 `blocks-inventory.md` 8.3：服务端交换两个槽，给本人发 `container_set_slot`，下一次装备比较给观察者发 `set_equipment`。

### entity_event（交换主副手）

`minecraft:entity_event`，ID 34，clientbound。来源 `ClientboundEntityEventPacket`、`LivingEntity.handleHandSwap`。

| # | 字段 | 编码 |
|---|---|---|
| 1 | entityId | **Int**，不是 VarInt |
| 2 | eventId | Byte |

主手和副手正好互换时，官方发事件 55 代替 `set_equipment`，客户端在本地交换两只手。M2 不用：直接发两个槽的 `set_equipment`，结果相同。

## 12. M2 不发的包

| 包 | 为什么可以不发 |
|---|---|
| `update_attributes`（134） | 见下 |
| `set_entity_motion`（103） | 玩家 `trackDeltas = false`，官方只在 `needsSync`、`syncVelocity`（击退等）或滑翔时发。普通走路不发，但**每次起跳都发**：`handlePlayerPositionChange` 调 `jumpFromGround`，后者置 `needsSync`，下一次 `sendChanges` 把速度发给观察者（第 7.3 节 `[跑]`）。客户端里已确认的用途是滑翔时的身体朝向（`AvatarRenderer.extractFlightData`）和 bob（`AbstractClientPlayer`）。bob 只在 `onGround` 时读速度，所以省掉起跳这一个包没有已知影响 |
| `teleport_entity`（128） | 第 7 节 |
| `animate`（2） | 只有起床和暴击粒子 |
| `entity_event`（34） | 第 11 节 |
| `set_passengers`、`set_entity_link` | `set_passengers` 有了：按 `Entity.passengers` 的名单变化发（`ServerEntity.sendChanges`）。`set_entity_link` 已接上拴绳：配对时按 `Mob.leash_holder` 发，玩家牵引者、栅栏结都发 |
| `waypoint`（141） | 定位栏。不发时 `ClientWaypointManager.hasWaypoints()` 为 false |

滑翔状态、姿势和速度的同步见第 10 节。

### set_entity_motion

`minecraft:set_entity_motion`，ID 103，clientbound。来源 `ClientboundSetEntityMotionPacket`。

| # | 字段 | 编码 |
|---|---|---|
| 1 | id | VarInt |
| 2 | movement | LpVec3 |

`[跑]` (0.5, 0, -0.25)：`07 f9 ff 5f fe ff fe`。

### update_attributes

`minecraft:update_attributes`，ID 134，clientbound。来源 `ClientboundUpdateAttributesPacket.STREAM_CODEC`。

| # | 字段 | 编码 |
|---|---|---|
| 1 | entityId | VarInt |
| 2 | attributes | VarInt 个数（≤128），每个：VarInt `minecraft:attribute` ID、Double base、List of 修饰符 |

修饰符：String 标识符、Double amount、VarInt operation（0 add_value、1 add_multiplied_base、2 add_multiplied_total）。

对其他玩家可省：不发时 `RemotePlayer` 用 `Player.createAttributes` 的默认值，M2 没有改属性的东西。

对玩家**自己**有一个可见差异：创造模式的触及距离加成完全由服务端下发。`ServerPlayer.updatePlayerAttributes` 给 `block_interaction_range` 加 `minecraft:creative_mode_block_range` +0.5（add_value），给 `entity_interaction_range` 加 `minecraft:creative_mode_entity_range` +2.0，客户端代码里没有这两个常量。不发时创造模式的方块触及是 4.5 格而不是 5 格。要对齐官方，进服后给自己发一次：

`[跑]` 属性 ID 8（`block_interaction_range`，base 4.5，1 个修饰符）：

```
07 01
08
40 12 00 00 00 00 00 00
01
23 "minecraft:creative_mode_block_range"（35 字节）
3f e0 00 00 00 00 00 00
00
```

`entity_interaction_range` 的属性 ID 是 13，base 3.0。这件事属于方块交互，这里只提示。

## 13. Bamboo 要改的地方

现有代码和本规格的差距：

1. `configuration.rs` 解码 `client_information`，保存视距、皮肤部件、主手。Play 状态同样处理 ID 14。
2. `AddPlayerInfo` 改成多 entry、掩码 `0xFF`。现在只支持自己，掩码 `0x0D`（官方解码器确认可解，`[跑]`）。
3. `PlayRequest` 增加 `punch`、`player_input`、`player_command`、`player_abilities`、`client_information`、`set_carried_item`、`set_creative_mode_slot`。
4. 心跳循环记录 RTT，算 `latency`。
5. `mc-bamboo-data` 增加 `entity_type`、`item`、`attribute` 的 ID。
6. 世界线程持有第 7.1 节的状态。所有发给客户端的包走每客户端一条 FIFO 队列。

队列不能丢包：delta 基准是所有观察者共用的，漏掉一个 `move_entity_*` 的客户端会一直偏移，直到下一次全量同步。写不进去时断开连接，不要丢弃。上限要按字节算，并容得下区块批次的峰值，心跳不能依赖写 socket 完成，这两条见 `coverage.md` 第 5 节。

世界线程每 tick 的建议顺序（官方顺序不同，但协议上没有依赖）。这里只列实体相关的步骤，合并了区块和方块之后的完整顺序在 `coverage.md` 4.3：

1. 处理入站包：移动、输入、命令、设置、物品。
2. 更新派生状态：`head_yaw = yaw`，姿势，装备差异发 `set_equipment`。
3. 对所有有序玩家对跑 `visible`，配对或解除。
4. 对每个玩家跑 `send_changes`。
5. 每 601 tick 广播延迟。

官方的顺序供参考（`MinecraftServer.tickChildren`）：`level.tick`（其中 `ChunkMap.tick` 调 `sendChanges`）、`tickConnection`（`ServerPlayer.doTick`：姿势、头、装备）、`playerList.tick`。

## 14. 时序例子

A 在线，B 在 A 附近加入，都是创造模式：

```
B 登录、Configuration（client_information 已保存）
→ B  login、abilities、player_position 等（M1 已有）
→ B  player_info_update(0xFF, [A])                 已有玩家发给新玩家
→ A  player_info_update(0xFF, [B])                 新玩家发给所有人
→ B  player_info_update(0xFF, [B])
→ B  区块
世界线程：visible(A, B) 成立，A 已有 B 的区块
→ A  bundle{ add_entity(B), set_entity_data(B: 9, 16) }
第一个周期：
→ A,B  set_entity_data(B: 9, 16)                   观察者和自己
B 的区块发完后：visible(B, A) 成立
→ B  bundle{ add_entity(A), set_entity_data(A), set_equipment(A) }

B 走路：
→ A  每 2 tick move_entity_pos / move_entity_pos_rot，转头时再加 rotate_head
B 起跳：
→ A  entity_position_sync                          官方在它之前还有 set_entity_motion，Bamboo 不发
B 按住潜行：
← B  player_input(0x20)
→ A,B  set_entity_data(B: 0 = 0x02, 6 = CROUCHING)
B 左键：
← B  punch
→ A  swing_animation(B, 主手, WHACK, 6)
B 放方块：
← B  use_item_on
→ A  swing_animation(B, hand, WHACK, 6)，另加方块更新（方块规格）
B 退出：
→ A  remove_entities([B])
→ A  player_info_remove([B])
```

玩家退出和加入时官方还会广播系统消息，在聊天规格里。

“第一个周期”那一行是官方的行为。如果已经按 `chat-join.md` 8.5 第 6 步在进服时把 index 15、16 发给了自己，新观察者又从配对包拿到全部非默认值，这一行可以省掉。多发一次也没有影响。

## 15. UNVERIFIED

本任务不运行客户端，下列内容没有实机确认：

1. **所有客户端可见效果**：画面表现（插值平滑度、名牌变暗、F5 外层皮肤）都来自读 `net.minecraft.client.*` 反编译源码。线上格式已用官方 codec 验证，客户端解码用的是同一批类。M1 里“F5 看不到外层皮肤”是由 `isModelPartShown` 和默认值 0 推断的，没有截图确认。
2. **`Trace.java` 和 `ReviewCheck.java` 用的是 `Marker` 实体，不是 `ServerPlayer`**：造一个真实的 `ServerPlayer` 需要 Level。`rotate_head`（`Marker` 的头部朝向恒为 0）、`update_attributes`、滑翔时的速度这些分支没有执行到，只读了代码。`needsSync` 是手动置位的，`jumpFromGround` 触发它这一段也是读的。除 `needsSync` 外，移动包选择的路径是相同的。
3. **官方放方块时线上是否真的有两个 `swing_animation`**：字节码有两个调用点，`SwingState` 同一 tick 不拦截已经跑过，但没有抓真实流量。Bamboo 发一次，不依赖这一点。
4. **`set_equipment`、`set_creative_mode_slot` 例子里的物品**：harness 绑定的是空组件表（完整组件要加载数据包），不影响字节，因为线上只写 patch。
5. **Linear 和 1 步 Stepped 在 ticks = 2 时等价**：由 `SteppedInterpolationHandler.addSteps` 推断。Bamboo 用和官方相同的形式，所以不依赖这个结论。

## 16. 展示实体、交互实体、标记和坐垫

照 26.3 的 `Display` 三个子类、`Interaction`、`Marker`、`Cushion` / `CushionItem` 做（`decor-entities` 分支）。

- **数据放法**：前五种是一个 `EntityKind::Decor`，存档和同步要的全部字段在一份 `Arc<Decor>` 里，实体表拆合两半只复制引用；
  只有命令（`/data`、`/tp`）和交互改得动它们，改的时候写时复制。追踪器拿着上一次算元数据时的那份 `Arc`，
  指针没变就不重算非缺省值。坐垫是 `EntityKind::Cushion`，走 `BlockAttachedEntity` 那一套（100 刻查一次站不站得住）。
- **每刻成本**：官方这几种的服务端 `tick` 是空的（展示实体只在骑乘时查载具），不跑 `baseTick`。没骑东西、没有待发位置同步的
  装饰实体不进 tick 名单（`EntityPublic::is_idle_decor`），两种驱动都只把它们的区块记成「实体变了」。
  手工基准 `decor::tests::idle_text_displays_cost_per_tick`：视野里 5000 个静止文字展示实体，release 下整刻多花约 0.25 ms，
  其中实体刻约 0.06 ms、追踪同步约 0.17 ms（展示实体更新周期是 1，官方每刻同样要跑一遍 `sendChanges`）。
- **同步**：元数据 8–27 照 `defineSynchedData`，非缺省按 `Object.equals` 判（浮点按位）。展示实体每次读档都用 `set(…, true)`
  写插值开始（index 8），所以第一次 `sendChanges` 和每次 `/data merge` 之后都强制带上它。标记的追踪范围是 0、
  `getAddEntityPacket` 直接抛异常，从不配对。
- **交互实体**：左键记 `attack`、触发 `player_hurt_entity`，`response` 为假时攻击到此为止；右键记 `interaction`、返回 `CONSUME`
  并触发 `player_interacted_with_entity`；`execute on attacker|target` 按记下的 UUID 找玩家。距离按碰撞箱算。
- **坐垫**：`CushionItem.useOn` 只认顶面，`#cushion_uses_collision_shape` 先按碰撞形状重算点击；右键坐上、潜行下来落在
  `(x, 碰撞箱顶, z)`；手打（冒险模式打不掉）、箭、爆炸、着火、雷击都会掉成带名字的坐垫。玩家下车后官方 `Player.removeVehicle`
  把冷却清零，所以马上能再坐（这条对所有载具都改了）。
- **对拍**：`entity-oracle` 的 `decor` 行（同一份 `/summon` NBT 比配对包、第一刻包、存档往返和 `/data merge` 后的包）和
  `cushionScene` 行（放置、支撑被挖、被打掉、坐上去）；探针里 `/summon minecraft:text_display` 等由官方解码器解开。

矩阵形式的 `transformation` 按行读入 16 个浮点并分解，重读物品展示实体会重发物品元数据。
坐垫放置先应用类型匹配的 `entity_data`，随后对准点击位置。雪球和鸡蛋命中时检查投掷者的交互权限。
进水时熄火，岩浆受伤时播放烧毁声音，雷击产生的掉落物有 20 刻伤害保护。
爆炸会改变展示实体、标记和交互实体的 `Motion`，实体的静止刻仍保留位置，追踪器在推动后检查速度包。

文字展示实体读档时官方会用实体自己作命令来源展开 `selector`、`score` 和 `nbt`。
目前服务器只按组件编解码规整，动态内容原样发送。
玩家坐着时服务端位置少减去载具挂点 0.6，客户端按载具摆放乘客。

## 17. 跟随实体的声音

`Level.playSound(except, entity, ...)` 两个重载都用 `soundSeedGenerator.nextLong()` 取种子。
`ServerLevel.playSeededSound` 给同维度、到实体距离严格小于 `sound.getRange(volume)` 的玩家发
`sound_entity`（118）。收件人按播放时的坐标选，包里带实体 ID，客户端跟着实体播放。
首参是玩家时，只跳过该玩家的服务端回包。声音和实体配对的范围各算各的。
新投射物和刚孵出的幼年快乐恶魂需要先给能看见它们的玩家发配对包。

26.3 的 32 个双实体重载调用点如下。表中省略的音量、音高都是 1，未注明排除者的调用首参为 null。

| 调用方 | 触发条件和声音 | 挂载对象和音源 |
|---|---|---|
| `LongJumpToRandomPos.tick`、`LongJumpMidJump.stop` | 起跳用 `LONG_JUMP`，着地用 `STEP`（音量 2） | 山羊或青蛙，NEUTRAL |
| `PrepareRamNearestTarget.tick`、`RamTarget.tick` | 准备完成用 `PREPARE_RAM`（嗓音音高），撞实体或方块用 `RAM_IMPACT`，掉角再用 `HORN_BREAK` | 山羊，NEUTRAL |
| `TryLaySpawnOnFluidNearLand`、`ShootTongue.tick` 和 `eatEntity` | 产卵用 `FROG_LAY_SPAWN`，吐舌和吃猎物用 `FROG_TONGUE` 和 `FROG_EAT`（音量 2） | 青蛙，产卵 BLOCKS，其余 NEUTRAL |
| `Frog`、`Goat`、`Sniffer` 的 `playEatingSound` | 喂食用各自的 `EAT`，青蛙音量 2，后两者音高 0.8 到 1.2 | 吃东西的生物，NEUTRAL |
| `Allay.mobInteract` | 复制、交物、取回分别用 `AMETHYST_BLOCK_CHIME`、`ALLAY_ITEM_GIVEN`、`ALLAY_ITEM_TAKEN`（音量 2） | 悦灵，NEUTRAL，排除交互玩家 |
| `AllayAi.throwItem` | 扔出物品且游戏时间是 7 的倍数、随机数小于 0.9，用 `ALLAY_THROW`，音高随机 | 悦灵，NEUTRAL |
| `MushroomCow`、`Sheep`、`Bogged`、`SnowGolem`、`CopperGolem` 的 `shear` | 成功剪取用各自的 `SHEAR` | 被剪的原实体，调用方传 PLAYERS 或 BLOCKS |
| `CopperGolem.mobInteract` | 斧子去蜡和刮锈都用 `AXE_SCRAPE` | 铜傀儡，NEUTRAL |
| `Breeze` 的反弹回调、`LongJump.start` | 反弹投射物用 `BREEZE_DEFLECT`，起跳前吸气用 `BREEZE_CHARGE` | 旋风人，HOSTILE |
| `DyeItem.interactLivingEntity` | 存活、未剪且颜色不同的羊染色用 `DYE_USE` | 羊，PLAYERS，排除染色玩家 |
| `EmptyMapItem.use` | 使用空地图用 `UI_CARTOGRAPHY_TABLE_TAKE_RESULT` | 玩家，PLAYERS |
| `FireworkRocketItem.use` | 滑翔助推时确实解开了拴绳，用 `LEAD_BREAK` | 玩家，NEUTRAL |
| `InstrumentItem.play` | 乐器指定的声音，音量为范围除以 16 | 玩家，RECORDS，排除吹奏者 |
| `TridentItem.releaseUsing` | 普通投掷或激流，用最高等级附魔的 `TRIDENT_SOUND`，缺省为 `TRIDENT_THROW` | 投掷挂三叉戟，激流挂玩家，PLAYERS |
| `DriedGhastBlock.spawnGhastling` | 吸满水孵化后用 `GHASTLING_SPAWN` | 幼年快乐恶魂，BLOCKS |

`Entity.playSound` 走坐标重载。普通脚步、制图台取出成品、告示牌染色等即使用了表里同名的声音，仍发位置包。

## 18. 实体逐刻对拍的浮点差异

### 收纳袋长按

26.3 在本机 ARM64、运行时 25.0.5+8 下，`bundle_use_duration_200` 的 178 条差异来自同一个值。第 23 刻倒出的第 7 件物品是橡木原木，初速度 X 分量官方为 `0.005259332616930147`，Bamboo 为 `0.005259332616930148`，相差 1 ULP（`8.673617379884035e-19`）。假世界只推进玩家使用物品的过程，每刻记录累计掉落物，掉落物本身不动。第 23 至 200 刻各记录一次这个差异。16 件物品的实体 ID、物品类型、数量、位置、其余速度分量、拾取延迟、年龄，以及使用倒计时、所选项、收纳袋内容和双方收包都一致。

`BundleItem.onUseTick` 在剩余 200 刻或不足 190 刻的偶数刻调用 `dropContent`。有物品时通过 `Player.drop` 走到 `LivingEntity.createItemStackToDrop`。水平散射的角度和幅度分别用玩家随机源的两个单精度数算出，提升为双精度后用角度的余弦乘幅度得到 X 方向的扰动。此处玩家朝向为零，X 初速只有这项扰动。

用场景种子 `0x0DDB1A5E5BAD5EED` 每件取四个单精度数，前两个分别乘 `6.2831855f` 和 `0.02f`，后两个用于 Y 分量。第 7 件的角度是 `0.7306366562843323`，幅度是 `0.007061879616230726`。本机 `Math.cos` 得到 `0x1.7d4fd4a632d5ap-1`，Bamboo 的双倍双精度计算和独立高精度级数舍入都得到 `0x1.7d4fd4a632d5bp-1`。乘幅度后两边的速度包 X 量化值同为 `16469`。对拍继续比较原始位，其他架构上这组差异可能不存在。

### 青蛙和旋风人长跳

同一环境下，`LongJumpToRandomPos` 和旋风人的 `LongJump` 都调用 `LongJumpUtil.calculateJumpVectorForAngle`。角度先按单精度乘 π、除 180，再提升到双精度求正弦。两个青蛙场景在 65° 起跳，`sin(θ)` 的原始位在官方为 `3fed007932d57dec`，Bamboo 为 `3fed007932d57deb`，只影响竖直初速。旋风人在 40° 起跳，求初速平方的分母用到 `sin(2θ)`，原始位分别是 `3fef838b93d4c392` 和 `3fef838b93d4c393`，三个分量都受影响。仅在本地实验中将这两次正弦换成本机官方结果，三个场景的 47 条差异全部消失。

下表按“官方减 Bamboo”列出每刻速度差，连续且数值相同的刻合写，首尾都计入。空白表示原始位一致。位置、朝向和其他比较项都没有差异。

| 场景 | 刻 | X | Y | Z |
|---|---|---:|---:|---:|
| `frog_long_jump` | 535–551 | | +1.1102230246251565e-16 | |
| `frog_lily_31` | 293–309 | | +1.1102230246251565e-16 | |
| `breeze_jump` | 148–155 | −5.551115123125783e-17 | +5.551115123125783e-17 | +3.469446951953614e-18 |
| `breeze_jump` | 156 | −5.551115123125783e-17 | | +3.469446951953614e-18 |
| `breeze_jump` | 157 | −2.7755575615628914e-17 | | +1.734723475976807e-18 |
| `breeze_jump` | 158 | −1.3877787807814457e-17 | | +1.734723475976807e-18 |
| `breeze_jump` | 159 | −6.938893903907228e-18 | | +8.673617379884035e-19 |
| `breeze_jump` | 160 | −3.469446951953614e-18 | | +4.336808689942018e-19 |

重力逐刻减去相同的量，竖直速度过零时绝对误差不变，按当刻速度计算的 ULP 数会增大。按刻递增顺序，青蛙两组 Y 分量分别相差 `2 2 2 4 4 16 32 8 4 2 2 2 1 1 1 1 1` 和 `1 2 2 2 2 4 8 32 8 4 4 2 2 2 1 1 1` ULP。旋风人 X、Z 每刻均差 1 ULP，Y 前八刻相差 `2 2 8 16 4 2 1 1` ULP，之后相同。报告按刻计数，旋风人 13 条涉及 34 个速度分量。

## 19. 以整刻为界的跟踪和拾取

**已决定不改。** 保留当前岛内阶段顺序。周期移动包可能采样领先一刻，玩家拾取可能晚一刻（正常速度约 50 毫秒）。项目接受这两项已知差异，避免为此调整岛间交接和同步开销。以下保留测量和备选方案。

`entity-oracle java --include-tick-boundaries` 单独启用四个诊断场景。两侧已经完成配对和首次同步，第 1 刻从下一次入站开始。官方在假世界按下述顺序调用真实的距离检查、跟踪、实体更新和物品接触方法。Bamboo 跑完整的岛世界段与玩家段。每刻比较同一旁观者连接上目标实体的包体、顺序和空刻，同时记录入站时脚底 Y 的原始位和盔甲架的攻击距离判定。比较包含移除，不平移刻号。这里测的是交给连接的包，未测传输耗时或客户端渲染。诊断预期会报差异，详单只保留前 12 条，统计看每组的 `differing ticks`。

### 26.3 的阶段

- `MinecraftServer.tickChildren` 先逐世界调用 `ServerLevel.tick`，再 `tickConnection`，之后恢复连接刷新。世界内 `ServerChunkCache.tick` 经 `ChunkMap.tick` 调 `ServerEntity.sendChanges`，随后才是方块事件、实体列表、方块实体。解除跟踪仍在移除调用里直接发送。
- `ServerPlayer.tick` 没有跑一遍普通玩家的生活更新。连接阶段 `ServerGamePacketListenerImpl.tickPlayer` 调 `ServerPlayer.doTick`，经 `Player.tick` 到 `aiStep`，在横向扩 1、竖向扩 0.5 的区域查找可接触实体。因此能拾起这一刻刚落入范围或延迟刚归零的物品。
- Bamboo 的 `run_island_world` 在实体更新前做 `pickup_before_entities`。`run_island_players` 在实体和方块实体之后才同步跟踪。两边攻击请求都读处理当时的包围盒，跟踪基准不参与服务器的攻击距离计算。

### 测量

精确驱动与两线程驱动逐字节相同。观察者固定，生存玩家站在 (2.5, −60, 0.5)，自由落体从正上方 Y = −28 静止开始。表中只数包流不同的刻，同一刻可以有多个包不同。

| 场景 | 不同刻 / 总刻 | 观察 |
| --- | --- | --- |
| `range` 盔甲架 | 9 / 29 | 双方每 3 刻发速度和相对移动。第 27 刻分别采样 Y = −49.83350882234921 和 −51.43523910201621，相差 1.602 格。 |
| `sand` 沙 | 2 / 45 | 均在第 20、40 刻发速度和位置，先相对后绝对。 |
| `pickup` 沙砾物品 | 4 / 45 | 同沙。第 44 刻从 −57.10999295487603 落到 −58.28779365100756，官方当刻拾取，Bamboo 第 45 刻拾取。 |
| `delay` 脚边、延迟 2 | 2 / 4 | 官方第 2 刻拾取，Bamboo 第 3 刻拾取。 |

沙和沙砾的第 20 刻采样分别为 −34.760797910696375、−35.425582081434435，第 40 刻为 −52.570045662989955、−53.67864521836658。Bamboo 在同一个发包刻已经用了多走一步的位置，分别领先 0.665 和 1.109 格。周期发送的时点相同，若变化恰在同步刻内出现，先同步的一方可能到下个周期才发送。不能给所有移动包统一加减一刻。

盔甲架 29 次入站 Y 和空手距离检查全部相同，含 3 格服务端余量，第 28 刻仍够不到，第 29 刻均够到。这只控制了请求入站时点，没有假定两端画面会诱导玩家在同一刻点击。物品共同存活时两边入站位置也逐位相同，只有官方已拾取、Bamboo 尚未拾取的下一次入站各差一行。两种拾取都先发 `take_item_entity` 再发 `remove_entities`，包体分别是 `7f808080080201`、`4e0180808008`，整对晚一刻。按每秒 20 刻计算是 50 毫秒，还会留出一刻让其他实体先接触物品。

对照时只在临时副本中把官方调用改成先接触、再实体、最后跟踪。两种拾取的刻号和所有速度、位移数值都随之对齐。首次测量时，采包过滤器漏收了 Bamboo 的属性包。补齐后盔甲架第 3 刻两端都发送一次移动速度 0.7，包体相同。第 20 节的路径编码修正后，同阶段对照四组均无差异。

### 调整方案（未实施）

1. 在共用的 `run_island_world` 区块更新后、方块事件前设置周期跟踪点。把视野变更、已加载区块的方块广播、玩家与非玩家的观察者集合和周期同步按依赖一起前移。确保玩家派生状态、属性脏位、装备与配对快照取自正确阶段。保留入站顺序、区块发送、确认和最终连接刷新。检查定位条使用的观察者集合。
2. 区分周期发送和当场配对。已经跟踪的实体每刻只推进一次同步计数。跟踪点之后新增、离开、换维度和乘客变化走各自的进入或离开回调，复用现有观察者和离表通知，避免晚出生、重复配对、重发离表，或提前清掉实体阶段新写的脏位。不要在末尾再扫一遍全表。
3. 将拾取移到方块实体之后的玩家更新，保留物品、经验球接触次序和物品栏、统计、即时离表通知。同步岛在各维度世界段结束后处理各自玩家，独立岛在本岛玩家段处理。跨岛交接按实体所有权提交一次，迁出清旧观察者，迁入按到达阶段配对，不能在两岛各推进一次跟踪或拾取。保留实体并行任务的现有汇合点，周期同步只读上一刻已提交的行。
4. 目标成本是每岛每刻仍各一次视野、跟踪和拾取遍历，不加跨岛屏障。额外工作集中在跟踪点后的新增和迁移，按变动实体及其实际观察者计。需要核对同刻区块进出、死亡、拾取竞争、骑乘换维度、冻结与单步，复跑上述诊断、两种驱动和岛间交接，再测分配和忙岛耗时。此处没有改调度或测算尚未实施的耗时。

## 20. 固定同步点的逐包对拍

默认的 `entity-oracle java` 还单独改变跟踪输入，排除第 19 节的阶段差异。

- 下落的沙子、掉落物和点燃的 TNT 都沿用 `Entity.createInterpolationHandler` 的 `NO_OP`。配对并首次同步后，第 20 步向下 1 格，第 40 步再向下 10 格。每组只发两包，先是零步的相对位移，再是线性的绝对位置。它们不应带第 7.4 节中玩家使用的插值步数。第 19 节测到的沙子和物品路径编码已按此修正。
- 两个乘客按实体编号倒序登船。每次变动发一次完整名单。第三步给新观察者配对，船、低编号乘客、高编号乘客依次各带一次相同的双人名单。船上所有元数据均为默认值时，`ServerEntity.sendPairingData` 跳过空的元数据包，三组共 8 包。随后两名乘客依次离船，名单先剩一人，再变空，下一次同步无包。全场 6 步共 12 包，按包体和顺序逐一比较。

## 21. 跟踪边界的乘客名单

**已知现象**。官方客户端也会收到引用尚未配对实体的 `set_passengers` 包。跑图客户端记录的 `set_passengers_unknown_passenger` 和 `set_passengers_unknown_vehicle` 都有官方包流可以复现。这里确认的是包中出现未知编号的条件，未采集官方客户端日志。仅凭这两类警告无法判定实体丢失。

`ChunkMap.TrackedEntity.updatePlayer` 逐个实体检查水平距离、是否向该玩家广播，以及区块是否在视野中且不再待发送。载具的有效范围取自身和间接乘客跟踪距离的最大值，再应用比例和玩家视距上限。这不保证座位与载具中心同时在界内。通过检查的实体首次配对时，`ServerEntity.sendPairingData` 对有乘客的载具发送自身名单，对乘客发送其载具的名单。`ClientboundSetPassengersPacket` 按上车次序写全部直接乘客，不按观察者裁剪。名单变化时，`sendChanges` 只向跟踪载具的观察者广播，初始比较值为空。

默认逐包对拍把视距设为 2 区块，船和乘客同处已发送区块，水平距离分别为 32 和 32.25 格，再交换两者。两组都先以已骑乘状态加入，第 2 步下船，第 3 步重新上船。

| 观察者 | 首次配对内 | 配对后 | 步数 / 包数 |
| --- | --- | --- | --- |
| 只见船 | 船和含未知乘客的名单 | 首次同步再发一次名单，随后依次发空名单和单人名单 | 4 / 8 |
| 只见乘客 | 乘客和引用未知船的名单 | 上下船均无名单广播 | 41 / 9 |

第二组还检查移动。第 21 步同时改变乘客的位置、速度和朝向，常规同步只发转向，并把位置基准跟到座位上。第 22 步下船，第 41 步再次轮到常规同步，先发速度再发绝对位置。骑乘期间的独立受伤速度通知仍走原来的分支。

## 22. 实体移除和存盘

`Entity.setRemoved` 第一次记录的原因决定是否销毁。只有销毁才主动脱离自己骑的载具。所有原因都会让直接乘客下车，然后调用层回调。仍在跟踪时，`onTrackingEnd` 从跟踪表删除实体，给每名已有观察者单发一个只含该编号的 `remove_entities`。没有观察者就没有这个包。若载具仍在，乘客列表的变化由载具下一次 `sendChanges` 发出。

表中布尔值来自 `Entity.RemovalReason`。后两列是按同一观察者逐包比较的场景名，精确驱动取 0 线程，岛驱动取 2 线程。默认对拍核对枚举名、两个标志和两列实际运行的场景名。

| 原因 | shouldDestroy | shouldSave | 移除包时机和存盘 | 乘客和拴绳 | 精确驱动 | 岛驱动 |
| --- | --- | --- | --- | --- | --- | --- |
| `KILLED` | true | false | 普通生物死亡动画第 20 刻先发事件 60 再移除。`/kill` 对普通生物施加致死伤害，对物品和船当场移除。不存盘 | 杀乘客后载具下次同步发空名单，杀载具留下乘客。牵引者死亡后被拴者处理断链 | `death` `kill_item` `kill_mount` `kill_rider` `leash` `leash_no_drop` | `death` `kill_item` `kill_mount` `kill_rider` `leash` `leash_no_drop` |
| `DISCARDED` | true | false | 远离玩家或和平模式消失、合并耗尽均当场移除。拾取物品和最后一份经验时各先发拾取包再移除。不存盘 | 销毁时双向解乘骑。移除回调本身不发断链包 | `despawn_far` `peaceful` `item_merge_tracking` `orb_merge_tracking` `pickup` | `despawn_far` `peaceful` `item_merge_tracking` `orb_merge_tracking` `pickup` |
| `UNLOADED_TO_CHUNK` | false | true | 区块变隐藏时按段键、入段先后解除跟踪。写盘和卸载时不再发 | 只保存根，乘客嵌在根下。卸载从乘客到根。绳子存持有者 UUID 或结位置 | `chunk` `chunk_reentry` | `chunk` `chunk_reentry` |
| `UNLOADED_WITH_PLAYER` | false | false | 先存玩家，再移除随玩家离开的载具树、已登记珍珠和玩家。不会作为普通区块实体再存 | 整树只有一名玩家时写入其 `RootVehicle`，玩家下车后各乘客子树按上车顺序先于根移除。其他被该玩家牵的实体自行处理断链 | `logout` `pearls_wrap` `pearls_resize` `pearls_tree` | `logout` `pearls_wrap` `pearls_resize` `pearls_tree` |
| `CHANGED_DIMENSION` | false | false | 旧维度不保存原身。乘客子树先于载具离开，目标维度接收副本，正常参与后续存盘 | 目标重新骑乘。原身离表后解绳，副本先按保存的身份等候重连，配对不附旧链接 | `transfer_cow` `transfer_boat` `nether_sand_enter` | `transfer_cow` `transfer_boat` `nether_sand_enter` |

- `death` 从死亡计时 19 开始，检查最后一刻。远距场景先配对再把最近玩家移到 129 格处，和平场景在近处切换难度。对拍分开收集移除动作和下一次同步，避免把迟发的移除包算成相同。命令、卸载和玩家拾取共用两种驱动的外层路径。两次合并对拍另检查剩余数量。
- `chunk` 和 `chunk_reentry` 使用同一艘船和物品乘客，只有后一组让船先出段再返回，两个移除包的次序正好相反。对拍还检查区块存盘重新读入后只有一棵树，后一组还检查船的拴绳身份。区块在岛间直接交接时不走卸载。
- `Leashable.tickLeash` 在任一端不能再交互时按实体掉落规则处理。`leash` 和 `leash_no_drop` 都发断链，只有允许掉落时才掉一根拴绳。两组比较牵引者的移除和被拴者的断链，另检查掉落数量。`transfer_cow` 和 `transfer_boat` 比较旧观察者的移除、目标配对以及牵引者晚一刻抵达后的重连包。原身已活动 200 刻，副本的 100 刻等候期从抵达算起。
- 已接受的编号差异仍保留。换维度时官方为新对象分配网络编号，Bamboo 沿用进程内唯一编号。旧观察者先解除配对，目的地重新配对。比较目标配对字节的场景让两边从同一编号开始分配。跨维乘客树另见第 20 节，整刻阶段顺序见第 19 节。
- 多枚末影珍珠共用玩家的登记集合。官方 `ServerPlayer.saveEnderPearls` 跳过已经移除的珍珠，`PlayerList.remove` 在卸载载具树之后遍历同一集合。实体的哈希值是网络编号，按打散后的桶号遍历。初始 16 桶，扩容后删除不缩表，同一链表内保留登记顺序，树桶的根可能移到首位。`pearls_wrap`、`pearls_resize`、`pearls_tree` 分别覆盖高位打散与重复登记、扩容后删除、树桶插入与删除，逐项比较存盘 UUID 标记和观察者的移除包。跨岛的命令读取和存盘都按玩家的集合找各枚珍珠，维度不改变顺序。尚未交付的读档记录没有运行时编号，继续按原存档先后附在末尾。

## 23. 反复移除后的表大小和驻留内存

用同一对主世界、末地区域和同一编号池跑 2048 批，每批两刻，共 4096 刻。工作量固定为 114688 个新实体。每批有 8 头牛在原维度死亡，另 8 头牛换维后死亡，8 件物品被拾取，16 件沙砾并成 8 堆，最后 8 艘拴住的船、8 名物品乘客和 8 堆沙砾随同一个区块卸载。停放表始终保留最后一列。每个维度各有一个观察者。每批核对两端的配对、拾取包数、合并数量、乘客双向关系、跨维及区块持久数据和清空后的索引。观察者和停放列里的存档行不属于活动实体表。

| 每批采样点（两维合计） | 活动行 | UID → 槽 | UUID → UID | 跟踪表 | 观察者关系 | 乘客关系 | 拴绳关系 | 总槽 | 空闲槽 |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| 换维到达并配对 | 56 | 56 | 56 | 56 | 56 | 8 | 8 | 64 | 8 |
| 卸载后同步完 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 64 | 64 |

四轮每一批都得到上表。乘客和拴绳在实体行上统计，乘客另核对跟踪缓存。借出的行、借出快照、生成快照、离表事件、离境队列、离开载具和等待交接的身份记录在采样点都为空。去掉卸载时的身份释放，第一批交接表非空就会失败。

复测使用游戏库的 `oracle-samples` 特性和未优化测试构建，单独运行忽略的 `sustained_entity_removal_exact`（A，0 线程）和 `sustained_entity_removal_parallel`（B，2 线程），显示标准输出。每轮独立进程，计数覆盖整个进程。下表为各刻卸载后进程 RSS，单位 KiB。

| 轮次 | 2 | 512 | 1024 | 1536 | 2048 | 2560 | 3072 | 3584 | 4096 |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| A1 | 58528 | 59104 | 59104 | 59104 | 59120 | 59120 | 59136 | 59136 | 59136 |
| B1 | 58928 | 59424 | 59424 | 59424 | 59424 | 59424 | 59424 | 59456 | 59456 |
| A2 | 58384 | 58896 | 58912 | 58912 | 58912 | 58912 | 58912 | 58912 | 58912 |
| B2 | 59056 | 59584 | 59584 | 59584 | 59616 | 59616 | 59616 | 59632 | 59664 |

| 轮次 | 退休指令 | 周期 | 墙钟秒 | 结束时 1 / 5 / 15 分钟负载 |
|---|---:|---:|---:|---|
| A1 | 76153073429 | 26851054139 | 9.76 | 48.20 / 42.61 / 52.72 |
| B1 | 75574845374 | 39575356822 | 15.95 | 51.56 / 43.63 / 52.91 |
| A2 | 76114330621 | 26434941813 | 9.64 | 55.88 / 44.84 / 53.23 |
| B2 | 75495601644 | 38712699470 | 14.78 | 68.64 / 48.21 / 54.28 |

最初的独立夹具少跑了正式岛刻的 `tick_criteria`。拾取统计的待处理得分变化每批多 8 条、384 字节，第 512 刻为 2048 条、98304 字节，第 4096 刻为 16384 条、786432 字节。补上正式收尾后，第 512 到 4096 刻的 RSS 增量为 32、32、16、80 KiB。未发现上述实体结构按累计生成数增长。此测量只覆盖实体路径、内存停放和对应的刻末处理，未测联网、磁盘写队列或全服常驻内存。
