# 原生插件 API

把插件放在服务器目录的 `plugins/<id>/`，重启后生效。目录名和清单 `plugin.toml` 的 `id` 相同。动态库放在 `lib/<目标三元组>/`，例如 macOS 的 `lib/aarch64-apple-darwin/libguard.dylib`。必需依赖先装载，同一层按标识符字节序装载。目录为空时使用原有命令树。

## 契约与生命周期

当前 ABI 为 0.2，实验期要求主、小版本都匹配。插件导出 `bamboo_plugin_v1`，返回含尺寸和版本的静态 `PluginDescriptor`。C 声明见 [bamboo_plugin.h](../crates/mc-bamboo-plugin-abi/include/bamboo_plugin.h)。函数表在尾部扩展。文本视图是指针和 UTF-8 字节数，只在调用期间借用。输出字符串写入调用方的 `TextBuffer`，容量不足时返回 `TOO_OLD` 并写回所需字节数。玩家、维度和方块状态句柄只在当前服务器实例有效，方块建议以注册名保存。

| 回调 | 可用操作 |
| --- | --- |
| `on_load(host, info)` | 读取配置和登记事件、命令。第二个参数 `LoadInfo` 携带插件根目录的绝对 UTF-8 路径。SDK 的 `Registrar::plugin_dir()` 持有其副本。 |
| `on_enable()` | 世界已打开，主控尚未开始第一刻。可以解析方块名、排任务、发消息。 |
| `on_disable()` | 正常关服时，各岛已交回，最终保存玩家之前逆装载序执行。返回 `Status`，关闭失败会记录插件名，其余插件继续停用。 |

每个经过 SDK 导出的回调都捕获 Rust panic，插件使用 `panic = "unwind"`。宿主保留原生库直到进程退出，更新插件后重启。C 回调需要自行处理其语言的异常。

## 事件与命令

进服和离开在主控通知。聊天和命令预处理也在主控执行，可取消。签名聊天已通过合法性和签名检查，取消只抑制广播，发件人的链继续推进。命令文本不带开头的斜杠。破坏和放置在拥有方块的岛上执行，齐步模式由主控在该岛上执行。取消后客户端沿用现有的方块纠正和预测确认。

睡莲等水面物品通过对空气使用触发同一个放置事件。监听器看到射线确定后的实际放置位置。取消时保留原方块和物品，使用序号照常确认。

下表的玩家交互由持有玩家岛的线程同步分发。齐步由主控执行，混合模式的普通入站包由岛线程执行，需要主控地图数据的入站包可在主控借岛期间执行。

| 事件 | 载荷与取消结果 |
| --- | --- |
| `UseBlock` | 已通过距离和建造边界检查的命中格、面、手和物品 ID。取消后跳过方块使用及物品使用，回传两格现状并确认序号。 |
| `UseAir` | 玩家脚所在格、手和物品 ID。取消后跳过本次物品行为，保留确认序号。 |
| `UseEntity` | 可交互距离内的目标实体编号、目标所在格、手和物品 ID。取消后跳过互动和消耗。 |
| `SignEdit` | 登记的编辑者提交的四行原文和面（背面 0，正面 1）。取消后保留原文字，结束本次编辑并同步告示牌。 |
| `BucketFill`、`BucketEmpty` | 对流体源、可含水方块、细雪、炼药锅换桶和生物装入或放出进行检查，提供桶、使用的手、最终作用格的原状态及拟写状态。相邻格重试后才分发。取消后保留方块和桶，跳过桶的音效和生物放出。细雪桶放置先检查倒桶，再检查放置。炼药锅报告自身的两种状态。装入生物时目标方块不变，两个状态相同，拒绝保留生物与手中桶。拴绳交互优先于装入。 |

| 物品栏事件 | 触发点和取消结果 |
| --- | --- |
| `InventoryClick` | 玩家岛通过菜单编号和槽位校验后，处理点击前分发。取消后重发菜单内容及光标，保留各槽位。 |
| `ContainerOpen` | 玩家岛实际打开菜单之前分发，载荷为菜单类型，坐骑物品栏为 -1。取消后保留原菜单。 |
| `ContainerClose` | 玩家岛关闭菜单时只读通知，包括关闭自己的物品栏。官方 `handleContainerClose` 无条件关闭，关闭继续归还光标和输入格。 |
| `ItemDrop` | 玩家岛收到手持丢弃、创造拖出、菜单丢出或收纳袋倒出的实际物品和数量。取消保留物品；同一次点击产生多堆时，任何一次拒绝都阻止整次点击。 |
| `ItemPickup` | 玩家岛拾取地面物品或可回收的箭之前通知，提供实体编号、物品和尝试拾取的数量。取消保留地上实体和背包。 |

上述回调都跟随玩家所属的岛。常规混合入站由岛线程处理，制图或合成需要权威地图数据时由主控借岛处理，强制关闭跟随负责迁移、重生或离线的线程。拾取由玩家岛的刻线程处理。铁砧和附魔的经验被拒时，整个操作保留原物品、等级和菜单状态。

### 实体事件和岛线程

| ABI 编号 | SDK 载荷 | 回调线程和时点 | 取消效果 |
| --- | --- | --- | --- |
| 27 | `EntitySpawn` | 世界所有者在新实体入表之前调用。自然生成发生在区块刻，实体刻内的生成在精确驱动中当场调用 | 拒绝加入。自然生成跳过计数、骑手和生成收尾，命令召唤检查整棵乘客树 |
| 28 | `EntityRemove` | 世界所有者销毁实体行时调用 | 只读 |
| 29 | `EntityHurt` | 持岛线程在伤害结算前调用，包括实体自己一刻内的伤害 | 返回原伤害拒绝结果，后续按未命中处理 |
| 30 | `EntityDeath` | 持岛线程确认活体死亡时调用 | 只读 |
| 31 | `PlayerAttackEntity` | 玩家的岛在接收入站攻击或处理武器刻时调用 | 中止对该目标的攻击 |

齐步模式由主控持岛，混合模式由本岛执行线程持岛。受伤、死亡、移除或生成的监听使本岛整个实体阶段等价于内部实体线程数 0。岛内依精确驱动的实体 UID 遍历顺序结算，一次攻击的连带事件在发生时同步分发。即使监听器什么都不做，世界随机源、后续方块随机刻和存档也随精确配置。岛间仍可并行。只需观察玩家攻击时登记 31 即可保留配置的实体并行度。

所有载荷中 `subject` 提供带维度的位置、类型注册号、句柄和 UUID。伤害和死亡还提供伤害类型、攻击者句柄、攻击者 UUID。来源是玩家时 `player` 为该玩家的句柄，插件可以用 `attacker_uuid` 排入 `run_on_player`。生成原因由 `SPAWN_*` 常量表示，区分自然、刷怪笼、繁殖、刷怪蛋、转换、召唤、命令、掉落或经验、投射物和其它。移除原因由 `REMOVE_*` 常量表示，区分死亡、自然消失、收进桶、合并、转换、命令和其它。读档、卸载、临时借出行、岛和维度间的移交属于既有实体的转移。

### 玩家状态事件

移动、伤害、死亡、食物、经验和模式事件都在主体玩家的岛上同步执行。混合驱动中，由玩家刻、普通入站或岛任务触发时在岛线程执行。命令和跨维度落地由主控借岛执行。单线程驱动统一在主控执行。

`MoveBlock`、`MoveChunk` 在玩家岛处理移动包时触发。只有位置通过碰撞校验且跨了方块，才检查监听位。跨区块时先通知跨方块监听器，放行后再通知跨区块监听器。两者均可取消，客户端会收到与移动校验拒绝相同的位置校正。同格移动和传送确认不触发这两个事件。

`ChangeGameMode` 在处理模式切换的线程上、模式和能力写入之前触发。取消会保留原模式，客户端不会收到模式更新。移动和模式回调可读主体身份和位置，需要完整玩家上下文的操作请提交给 `run_on_player`。

`PlayerRespawn` 是只读通知，在负责落地的线程上借用落点所在的岛。出生点搜索延迟时，回调也等到实际定位、发送位置包后才发生。

`PlayerTeleport` 和 `ChangeDimension` 分别携带出发及目的维度和坐标。在实际处理传送的线程上借主体玩家触发。跨维度先发传送事件，放行后再发换维度事件。两者都可取消，玩家保留原位置。位置校正包和重生定位有各自的流程。

`PlayerHurt` 在玩家岛受伤判定时提供伤害类型和原始量，取消走现有拒绝路径。`PlayerDeath` 在确认死亡、发出死亡消息前只读通知。两个回调都只借到受伤链路中的玩家资料，可通过 `run_on_player` 安排需要完整玩家岛的操作。并行实体近战已经排出的附带效果（如中毒、额外击退）目前可能在伤害被取消后仍然生效。并行近战拒绝路径的修复正在进行。

监听器按优先级、插件装载序、插件内登记序执行。普通登记使用 `Registrar::event`。参数 `ignore_cancelled = true` 时跳过已经取消的事件。最后的 `Registrar::monitor` 在 SDK 层只收到只读事件。宿主只采纳普通监听器写回的取消位。嵌套最多八层。

`Registrar::command("hello", 0, cookie)` 登记根字面量和可选的贪婪字符串参数。权限等级为 0 到 4。插件 `guard` 登记的命令也可写成 `/guard:hello`。遇到官方重名时使用带前缀的形式，插件间相同的短名由最先登记者取得。插件命令都在主控线程执行。玩家命令借用发起人的岛，控制台命令借用家岛，控制台的玩家句柄为零。`/plugins` 列出装载的插件。

## 上下文与调度

### 回调中的同步能力

| 回调 | 玩家资料 | 方块读写 | 需要完整玩家的同步函数 |
| --- | --- | --- | --- |
| `PlayerJoin`、`PlayerQuit`、`PlayerChat`、`PlayerCommand`、`BlockBreak`、`UseAir`、`UseBlock`、`UseEntity`、`SignEdit`、`PlayerRespawn`、`InventoryClick`、`ContainerOpen`、插件命令、本岛任务 | 本岛玩家 | 本岛已加载区块 | 本岛玩家可用 |
| `BlockPlace`、`BucketFill`、`BucketEmpty` | 方块世界中的玩家视图 | 本岛已加载区块 | 本岛玩家返回 `UNAVAILABLE` |
| `MoveBlock`、`MoveChunk`、`PlayerTeleport`、`ChangeDimension`、`ChangeGameMode`、`PlayerHurt`、`PlayerDeath`、`FoodChange`、`ExperienceChange`、`ContainerClose`、`ItemDrop`、`ItemPickup` | 主体玩家 | `UNAVAILABLE` | 主体玩家返回 `UNAVAILABLE` |
| 全局任务、启停、退役回调 | `NOT_OWNED` | `NOT_OWNED` | `NOT_OWNED` |

玩家资料指 `player` 和 `player_name`。需要完整玩家的函数包括背包、生命、饥饿、经验、游戏模式、状态效果的读写，以及标题、动作栏、声音、粒子和传送请求。各类有效回调都能发消息、提交踢出、安排任务、查注册名和游戏刻。

`inventory_slot(player, slot)` 和 `set_inventory_slot(player, slot, Item { id, count })` 使用玩家背包下标。0–8 是快捷栏，9–35 是主背包，36–39 从靴子到头盔，40 是副手。读取空格返回空气和数量 0。写入同种物品保留其组件并按实际堆叠上限检查数量。更换物品使用新物品的默认组件，合法写入同步到客户端。受限回调中可先读 `player(handle)?.uuid`，再用 `run_on_player` 排到完整玩家岛上下文。

### 完整物品和组件

`api.copy_slot(DataTarget::player(player), slot)` 返回由宿主持有的完整 `ItemCopy`，包含组件补丁、移除标记和收纳袋当前选中格。也可用 `new_item(id, count)` 新建。组件编辑和数量修改作用于副本；`write_slot(target, slot, item)` 在写入时重新校验岛归属、格号、物品、组件组合和最大堆叠数，校验通过才整格覆盖并一次同步客户端。即使原格在取出之后已被替换，写回仍覆盖此刻的格子。复制到另一个本岛玩家的格子使用同一入口。后续容器格共用目标与格号接口，采用相同的副本和写回语义。

句柄有效期为创建它的那一次监听器、命令或任务回调。嵌套回调、下一位监听器、其它线程、已经撤销的岛、回调返回后使用旧句柄，均返回 `NO_CONTEXT`。宿主在回调结束时释放副本。跨回调可用 `item.encode(api)` 和 `api.decode_item(bytes)`，字节为官方 `ItemStack.CODEC` 对应的无名根 NBT，可存入字节数组持久键。空堆没有该 codec 的编码。`creative_slot_lock`、`additional_trade_cost`、`map_post_processing` 只有网络 codec，存档编码会丢弃这些临时组件；收纳袋选中格也是运行时状态。

`custom_name` 使用单个 JSON 文本组件，`lore` 使用 JSON 文本组件数组。SDK 提供读写名称、描述、自定义数据复合、按注册名索引的附魔等级和整数损耗的方法。其它组件用 `component` / `set_component` 按注册名读写原始存档 NBT。读取使用合并默认组件后的值，缺少组件返回 `NOT_FOUND`。写入按该组件的 codec 校验，非法值返回 `INVALID`。`remove_component` 可移除默认组件。跨组件约束在整格写回时统一校验，失败时原格保持原值。

### 持久数据

`PersistentKey::<i32>::new("kills")` 由宿主限定到当前插件，写盘键为 `<插件 id>:<键名>`。可传键名或带本插件前缀的全名；键名允许小写 ASCII 字母、数字、点、下划线、连字符和斜杠。用其它插件前缀返回 `INVALID`。SDK 支持 `i8`、`i32`、`i64`、`f64`、`String`、`Vec<u8>` 和 `Compound`；复合可以嵌套，子值同样检查类型。读现有键要求 NBT 类型完全一致，类型错误返回 `INVALID`，缺键返回 `Ok(None)`。`has` 单独查存在性，`remove` 对缺键也成功，`api.persistent_keys(target)` 按名字排序列出本插件的全名键。

| 目标 | 存档位置 |
| --- | --- |
| 物品副本 `item.target()` | `components."minecraft:custom_data".PublicBukkitValues` |
| 非玩家实体 `DataTarget::entity(handle)` | 实体根 `BukkitValues` |
| 玩家 `DataTarget::player(handle)` | 玩家存档根 `BukkitValues` |
| 区块 `DataTarget::chunk(dimension, x, z)` | 区块根 `ChunkBukkitValues`，坐标单位为区块 |
| 方块实体 `DataTarget::block_entity(dimension, pos)` | 方块实体根 `PublicBukkitValues`，坐标单位为方块 |

位置和实体读写要求当前回调持有对应的已加载岛，越界或越岛返回 `NOT_OWNED`，受限回调按第二期规则返回 `UNAVAILABLE`。物品 PDC 随副本写回，玩家数据由玩家存档持有，其他三类世界内改动标记所属实体文件或区块待存。以上键采用 Paper 存档布局。官方服务端忽略额外的存档根键；物品上的数据则作为其原生 `custom_data` 不透明内容随堆保存。官方重存实体或区块时可以省略它忽略的键。

C 接口的 PDC 类型号就是 NBT 标签号，值与物品存档字节都以类型字节起始，根节点无名。名称和描述的组件入口直接传 UTF-8 JSON。输出缓冲区用 `TextBuffer` 的字节长度，不含终止符。容量不足返回 `TOO_OLD` 并带回所需长度。


从 `Registrar::api()` 取得可保存的函数表。每次调用都使用当前线程正在执行的插件回调。可以读取本岛玩家的名字、UUID、坐标、维度和游戏模式，用 `read_block` 读方块，用 `write_block` 走标准方块更新路径。全局回调没有同步借到任何岛。`find_block` 以注册名解析默认状态，`block_name` 反查注册名，`game_tick` 读取主控刻或本岛收到的快照。

`message` 发送纯文本，`message_json` 发送经过组件解析的 JSON，玩家句柄零表示广播。给别的岛上的玩家发消息时，效果交给主控，经目标岛投递。全局写的时限取决于岛交回的时间：

- 按时交回的岛，最晚下一刻生效。
- 慢岛在实际交回时落地。
- 岛被判死后，其未交回的效果丢弃。

`run_global(delay, cookie)` 在主控执行。`run_at(dim, chunk_x, chunk_z, delay, cookie)` 在到期时拥有区块的岛执行。`run_on_player(uuid, delay, cookie)` 在到期时重新解析玩家的位置，传送和换维度后仍跟随。延时以全局游戏刻计，最短一刻。主控在数据包函数阶段后按到期刻和提交序取出本刻的任务，先运行全局任务。收包后、派出岛之前，主控解析岛任务的目标；每个岛在自己的数据包函数后按序运行任务。慢岛交回后继续派发，跨岛回调的实际先后可能变化。区块未加载或玩家离线时，宿主在主控调用 `on_retired(cookie)`。任务不会主动加载区块。齐步驱动中，相同入站序列和确定性的插件会产生相同的事件及任务序列。混合驱动中，插件自己的跨岛共享状态仍需同步；需要固定顺序的全局改动可以放进全局任务。

| 结果 | 插件的处理 |
| --- | --- |
| `NO_CONTEXT` | 当前回调已结束、派工已撤销或调用来自插件自己的线程。结束这次操作。可以在有效回调中提前安排需要的后续任务。 |
| `UNAVAILABLE` | 这次回调只借到了部分岛状态。用 `run_on_player` 或 `run_on_entity` 在目标岛执行。 |
| `NOT_OWNED` | 当前岛没有目标实体、玩家或区块。按持久身份或位置排任务，在目标岛执行。 |
| `REFUSED` | 玩家状态或监听器拒绝本次请求。读取当前值后决定下一步。 |
| `PANICKED` | 宿主记录失败的插件和回调，禁用其监听器和任务。查看日志，修复后重启。 |

## 玩家 API

### 玩家状态与显示

`health` 和 `set_health` 读写当前生命，范围为零到玩家的最大生命。写零会执行死亡结算。死亡后写生命、或被监听器否决的状态写入返回 `REFUSED`。游戏模式编号为生存 0、创造 1、冒险 2、旁观 3，`set_game_mode` 同步能力和全局玩家列表。

`food` 和 `set_food` 使用饥饿值与饱和度。`experience` 和 `set_experience` 使用等级、累计点数和等级内进度（含 0，不含 1）。`FoodChange`、`ExperienceChange` 提供变更前后的值。取消会阻止这次写入。食物可被吃掉，饥饿消耗计数照常推进。回调借用主体玩家，需要读写完整状态时使用 `run_on_player`。

`effect`、`add_effect`、`remove_effect` 使用效果注册编号。效果包括剩余刻数（-1 为无限）、零起算等级和环境、粒子、图标三个标志。查找或移除未生效的效果返回 `NOT_FOUND`。

`title` 发送标题和副标题，`action_bar` 发送动作栏文字。`sound` 在玩家位置播放注册声音，音量和音高取非负有限值，种子固定为零。`particles` 在玩家位置发送指定数量的粒子，选项沿用游戏粒子命令语法。`kick` 接受玩家句柄和文本原因，可从全局或其它岛提交，写出口由拥有连接的一方处理。

### 传送回执

`request_teleport(player, location, yaw, pitch, user)` 在完整玩家岛回调中提交请求。`OK` 表示已经登记。服务器沿正常流程跨岛、换维度，等目的区块和玩家交给同一座岛后，在玩家的岛线程调用 `on_task(player, user)`。取消、被后来的请求替换、离线和在途超时经主控的 `on_retired(user)` 报告。回执绑定提交时的连接。

### 实体服务

| 回调资源 | 身份与位置 | 速度、生命、名称、标签、类型转换、生成、移除、乘骑 | 岛槽与插件随机 | 调度 |
| --- | --- | --- | --- | --- |
| 完整岛，包括玩家主攻击与到期岛任务 | 本岛 | 本岛 | 可用 | 可用 |
| 实体生命周期回调、横扫的次要目标，实体行或世界已拆借 | 事件主体快照 | `UNAVAILABLE` | 可用 | 可用 |
| 玩家单体或方块放置受限回调 | `UNAVAILABLE` | `UNAVAILABLE` | 可用 | 可用 |
| 主控全局回调 | `NOT_OWNED` | `NOT_OWNED` | `NOT_OWNED` | 可用 |

`entity_by_uuid` 和 `entity_by_id` 查当前岛可见的非玩家实体。`entity_subject` 读取类型和位置，`set_entity_position` 只接受已加载的本岛坐标。`entity_velocity` 和 `set_entity_velocity` 的单位为格每刻，每轴接受有限的 −10 至 10。`entity_health` 和 `set_entity_health` 作用于活体，写 0 走致死伤害。`set_entity_type` 使用已建模的注册类型、保留运行时编号和 UUID，涉及末影龙的连续分体编号或已有骑乘关系时返回 `REFUSED`。`entity_name` 和 `set_entity_name` 使用 JSON 文本组件，空串表示清除。标签由 `entity_tags` 读成 JSON 字符串数组，用 `set_entity_tag` 逐个增删。`spawn_entity` 返回加入成功的句柄。`remove_entity` 永久移除目标。`ride_entity` 把第一个实体挂到第二个实体，传入零载具表示下坐骑。访问别岛实体时返回 `NOT_OWNED`。

`run_on_entity(uuid, delay, user)` 到期时逐岛查 UUID，执行时向 `on_task` 传目标的当前句柄。在途实体和暂未交回的岛留待下一批解析，确认消失后在主控调用 `on_retired`。受限回调可用此入口延后读写。

`IslandLocal<T>::new(slot)` 用插件内稳定的槽号标识数据，`get`、`set` 在当前岛保存支持序列化的值。新岛从 `T::default()` 开始，永久合并保留接收岛的值。命令临时借岛时，实体回调按实体位置使用原岛的槽和随机游标。拆回后各岛继续处理自己的到期任务，永久合并则由接收岛接手到期任务。插件卸载或关服结束这批内存状态。

`island_random()` 每次返回一个 64 位值。派生输入是世界种子、含维度的岛编号，以及插件清单 ID 的 UTF-8 字节。ID 使用 64 位 FNV-1a，世界种子和岛号分别经 SplitMix64 的终结函数混合，与 ID 散列异或后再混合作为初态；每次按 SplitMix64 步进。各插件和各岛各有游标，调用不会推进世界或实体的随机源。示例 `entity_rules` 禁止幻翼生成、按岛累计玩家击杀数，并在击杀者所在岛给一颗带描述及自定义数据的绿宝石。玩家的 `entity_rules:kills` 随存档保留，`/islandkills` 同时显示玩家和岛内计数。

## 示例

`tools/mc-bamboo-plugin-example` 下的 `guard` 是可装载、也可在测试里静态登记的插件。示例配置保护主世界中的一个闭区间，`/guard mark` 在 20 刻后把指定方块放在发起人当时的脚下。

```toml
mark_block = "minecraft:gold_block"

[box]
dimension = "minecraft:overworld"
min = [0, 60, 0]
max = [15, 80, 15]
```

```rust
fn on_command(&self, player: u64, _: &str, _: u64) -> Result<(), Status> {
    let uuid = self.api.player(player)?.uuid;
    self.api.run_on_player(uuid, 20, 0)
}
```

`tools/mc-bamboo-plugin-example/examples/spawn_guard` 包含第二个示例和清单。用 `cargo build --release -p mc-bamboo-plugin-example --example spawn_guard` 编译，将示例库和清单按本页开头的目录结构安装。示例保护主世界 X/Z 从 0 到 15、Y 从 -64 到 128 的闭区间。拒绝交互时提示玩家，玩家死亡时广播。`/spawn` 在传送实际到达 (8.5, 64, 8.5) 后提示玩家。

## 行为对照

`BAMBOO_TEST_PLUGIN=noop` 登记保留实体并行度的空监听器，按相同配置与无插件比较。`noop-precise` 登记全部事件，与精确驱动无插件比较。两组分别用 `noop-cancel-attack` 和 `noop-cancel-spawn` 验证门槛会捕获拒绝。两种空监听都通过静态描述符装载，并在每次全局任务中安排下一刻的空任务。测试插件不发布命令根。`BAMBOO_TEST_PLUGIN=noop-cancel-chat` 是同一门槛的负对照，它会取消聊天。用后者运行 `chat_reaches_everyone_in_the_world_including_the_sender` 时，应当观察到缺少聊天帧，测试失败。`noop-cancel-air` 取消对空气使用，`a_lily_pad_lands_on_the_water_in_view` 应报告睡莲未放置。

## 与初稿的偏离

- `on_disable` 返回 `Status`。装载时另传带尺寸前缀的 `LoadInfo`，目录无法表示为 UTF-8 时跳过该插件。
- 单岛关服超时而岛未归还时，跳过插件停用并保留现有存盘时限。混合模式按派工票据撤销新回调和上下文权限，已进入的原生回调自行返回。关服时还有回调未归还的插件保留资源，日志记下插件和回调，其余插件照常逆序停用。
- 方块放置使用一处通用放置检查，在实际位置和拟放状态确定之后、首次方块写入之前。它覆盖脚手架延伸与双格植物的上格清理，方块层只接收调用方的检查函数。
- 桶在最终作用格加独立的中性写入前检查，缺省走原有逻辑。
- 容器事件约定为打开可取消、关闭只读。26.3 的 `handleContainerClose` 无条件执行 `doCloseContainer`，清理菜单并切回玩家背包。
- 全局写的下一刻上限适用于按时交回的岛。慢岛与判死岛沿用现有的全局效果交回规则。
