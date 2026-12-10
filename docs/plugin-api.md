# 原生插件 API

把插件放在服务器目录的 `plugins/<id>/`，重启后生效。目录名和清单 `plugin.toml` 的 `id` 相同。动态库放在 `lib/<目标三元组>/`，例如 macOS 的 `lib/aarch64-apple-darwin/libguard.dylib`。必需依赖先装载，同一层按标识符字节序装载。目录为空时使用原有命令树。

## 契约与生命周期

当前 ABI 为 0.2，实验期要求主、小版本都匹配。插件导出 `bamboo_plugin_v1`，返回含尺寸和版本的静态 `PluginDescriptor`。C 声明见 [bamboo_plugin.h](../crates/mc-bamboo-plugin-abi/include/bamboo_plugin.h)。函数表在尾部扩展。文本视图是指针和 UTF-8 字节数，只在调用期间借用。输出字符串写入调用方的 `TextBuffer`，容量不足时返回 `TOO_OLD` 并写回所需字节数。玩家、维度和方块状态句柄只在当前服务器实例有效，方块建议以注册名保存。

| 回调 | 玩家资料 | 方块读写 | 需要完整玩家的同步函数 |
| --- | --- | --- | --- |
| `PlayerJoin`、`PlayerQuit`、`PlayerChat`、`PlayerCommand`、`BlockBreak`、`UseAir`、`UseBlock`、`UseEntity`、`SignEdit`、`PlayerRespawn`、`InventoryClick`、`ContainerOpen`、插件命令、本岛任务 | 本岛玩家 | 本岛已加载区块 | 本岛玩家可用 |
| `BlockPlace`、`BucketFill`、`BucketEmpty` | 方块世界中的玩家视图 | 本岛已加载区块 | 本岛玩家返回 `UNAVAILABLE` |
| `MoveBlock`、`MoveChunk`、`PlayerTeleport`、`ChangeDimension`、`ChangeGameMode`、`PlayerHurt`、`PlayerDeath`、`FoodChange`、`ExperienceChange`、`ContainerClose`、`ItemDrop`、`ItemPickup` | 主体玩家 | `UNAVAILABLE` | 主体玩家返回 `UNAVAILABLE` |
| 全局任务、启停、退役回调 | `NOT_OWNED` | `NOT_OWNED` | `NOT_OWNED` |

玩家资料指 `player` 和 `player_name`。需要完整玩家的函数包括背包、生命、饥饿、经验、游戏模式、状态效果的读写，以及标题、动作栏、声音、粒子和传送请求。各类有效回调都能发消息、提交踢出、安排任务、查注册名和游戏刻。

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

`PlayerHurt` 在玩家岛受伤判定时提供伤害类型和原始量，取消走现有拒绝路径。`PlayerDeath` 在确认死亡、发出死亡消息前只读通知。两个回调都只借到受伤链路中的玩家资料，可通过 `run_on_player` 安排需要完整玩家岛的操作。并行实体近战已经排出的附带效果（如中毒、额外击退）目前可能在伤害被取消后仍然生效。并行近战拒绝路径的修复正在进行。

监听器按优先级、插件装载序、插件内登记序执行。普通登记使用 `Registrar::event`。参数 `ignore_cancelled = true` 时跳过已经取消的事件。最后的 `Registrar::monitor` 在 SDK 层只收到只读事件。宿主只采纳普通监听器写回的取消位。嵌套最多八层。

`Registrar::command("hello", 0, cookie)` 登记根字面量和可选的贪婪字符串参数。权限等级为 0 到 4。插件 `guard` 登记的命令也可写成 `/guard:hello`。遇到官方重名时使用带前缀的形式，插件间相同的短名由最先登记者取得。插件命令都在主控线程执行。玩家命令借用发起人的岛，控制台命令借用家岛，控制台的玩家句柄为零。`/plugins` 列出装载的插件。

## 上下文与调度

### 回调中的同步能力

| 回调 | 玩家资料、方块读写 | 物品栏格读写 | 消息、调度、注册名和游戏刻 |
| --- | --- | --- | --- |
| `PlayerJoin`、`PlayerQuit`、`PlayerChat`、`PlayerCommand`、`BlockBreak`、`UseAir`、`UseBlock`、`UseEntity`、`SignEdit`、插件命令、本岛任务 | 借到的岛 | 借到的岛 | 可用 |
| `BlockPlace`、`BucketFill`、`BucketEmpty` | 借到的方块世界及其玩家视图 | 本岛玩家返回 `UNAVAILABLE` | 可用 |
| `PlayerHurt`、`PlayerDeath` | 仅主体玩家资料；方块操作返回 `UNAVAILABLE` | 主体玩家返回 `UNAVAILABLE` | 可用 |
| 全局任务、启停、退役回调 | `NOT_OWNED` | `NOT_OWNED` | 可用 |

`inventory_slot(player, slot)` 和 `set_inventory_slot(player, slot, Item { id, count })` 使用玩家背包下标。0–8 是快捷栏，9–35 是主背包，36–39 从靴子到头盔，40 是副手。读取空格返回空气和数量 0。写入同种物品保留其组件并按实际堆叠上限检查数量。更换物品使用新物品的默认组件，合法写入同步到客户端。受限回调中可先读 `player(handle)?.uuid`，再用 `run_on_player` 排到完整玩家岛上下文。

从 `Registrar::api()` 取得可保存的函数表。每次调用都使用当前线程正在执行的插件回调。可以读取本岛玩家的名字、UUID、坐标、维度和游戏模式，用 `read_block` 读方块，用 `write_block` 走标准方块更新路径。全局回调没有同步借到任何岛。`find_block` 以注册名解析默认状态，`block_name` 反查注册名，`game_tick` 读取主控刻或本岛收到的快照。

`message` 发送纯文本，`message_json` 发送经过组件解析的 JSON，玩家句柄零表示广播。给别的岛上的玩家发消息时，效果交给主控，经目标岛投递。全局写的时限取决于岛交回的时间：

- 按时交回的岛，最晚下一刻生效。
- 慢岛在实际交回时落地。
- 岛被判死后，其未交回的效果丢弃。

`run_global(delay, cookie)` 在主控执行。`run_at(dim, chunk_x, chunk_z, delay, cookie)` 在到期时拥有区块的岛执行。`run_on_player(uuid, delay, cookie)` 在到期时重新解析玩家的位置，传送和换维度后仍跟随。延时以全局游戏刻计，最短一刻。主控在数据包函数阶段后按到期刻和提交序取出本刻的任务，先运行全局任务。收包后、派出岛之前，主控解析岛任务的目标；每个岛在自己的数据包函数后按序运行任务。慢岛交回后继续派发，跨岛回调的实际先后可能变化。区块未加载或玩家离线时，宿主在主控调用 `on_retired(cookie)`。任务不会主动加载区块。齐步驱动中，相同入站序列和确定性的插件会产生相同的事件及任务序列。混合驱动中，插件自己的跨岛共享状态仍需同步；需要固定顺序的全局改动可以放进全局任务。

| 结果 | 插件的处理 |
| --- | --- |
| `NO_CONTEXT` | 当前回调已结束、派工已撤销或调用来自插件自己的线程。结束这次操作。可以在有效回调中提前安排需要的后续任务。 |
| `UNAVAILABLE` | 这次回调只借到了部分岛状态。用 `run_on_player` 在玩家岛上执行。 |
| `NOT_OWNED` | 当前岛没有目标玩家或区块。按位置或玩家排任务，在目标岛执行。 |
| `PANICKED` | 宿主记录失败的插件和回调，禁用其监听器和任务。查看日志，修复后重启。 |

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

## 行为对照

`BAMBOO_TEST_PLUGIN=noop` 通过静态描述符登记全部已接入事件的空监听器，并在每次全局任务中安排下一刻的空任务。测试插件不发布命令根。`BAMBOO_TEST_PLUGIN=noop-cancel-chat` 是同一门槛的负对照，它会取消聊天。用后者运行 `chat_reaches_everyone_in_the_world_including_the_sender` 时，应当观察到缺少聊天帧，测试失败。`noop-cancel-air` 取消对空气使用，`a_lily_pad_lands_on_the_water_in_view` 应报告睡莲未放置。

## 与初稿的偏离

- `on_disable` 返回 `Status`。装载时另传带尺寸前缀的 `LoadInfo`，目录无法表示为 UTF-8 时跳过该插件。
- 单岛关服超时而岛未归还时，跳过插件停用并保留现有存盘时限。混合模式按派工票据撤销新回调和上下文权限，已进入的原生回调自行返回。关服时还有回调未归还的插件保留资源，日志记下插件和回调，其余插件照常逆序停用。
- 方块放置使用一处通用放置检查，在实际位置和拟放状态确定之后、首次方块写入之前。它覆盖脚手架延伸与双格植物的上格清理，方块层只接收调用方的检查函数。
- 桶在最终作用格加独立的中性写入前检查，缺省走原有逻辑。
- 容器事件约定为打开可取消、关闭只读。26.3 的 `handleContainerClose` 无条件执行 `doCloseContainer`，清理菜单并切回玩家背包。
- 全局写的下一刻上限适用于按时交回的岛。慢岛与判死岛沿用现有的全局效果交回规则。

`MoveBlock`、`MoveChunk` 在玩家岛处理移动包时触发。只有位置通过碰撞校验且跨了方块，才检查监听位。跨区块时先通知跨方块监听器，放行后再通知跨区块监听器。两者均可取消，客户端会收到与移动校验拒绝相同的位置校正。同格移动和传送确认不触发这两个事件。

`ChangeGameMode` 在处理模式切换的线程上、模式和能力写入之前触发。取消会保留原模式，客户端不会收到模式更新。移动和模式回调可读主体身份和位置，需要完整玩家上下文的操作请提交给 `run_on_player`。

`PlayerRespawn` 是只读通知，在负责落地的线程上借用落点所在的岛。出生点搜索延迟时，回调也等到实际定位、发送位置包后才发生。

### 玩家状态与显示

`health` 和 `set_health` 读写当前生命，范围为零到玩家的最大生命。写零会执行死亡结算。死亡后写生命、或被监听器否决的状态写入返回 `REFUSED`。游戏模式编号为生存 0、创造 1、冒险 2、旁观 3，`set_game_mode` 同步能力和全局玩家列表。

`food` 和 `set_food` 使用饥饿值与饱和度。`experience` 和 `set_experience` 使用等级、累计点数和等级内进度（含 0，不含 1）。`FoodChange`、`ExperienceChange` 提供变更前后的值。取消会阻止这次写入。食物可被吃掉，饥饿消耗计数照常推进。回调借用主体玩家，需要读写完整状态时使用 `run_on_player`。

`effect`、`add_effect`、`remove_effect` 使用效果注册编号。效果包括剩余刻数（-1 为无限）、零起算等级和环境、粒子、图标三个标志。查找或移除未生效的效果返回 `NOT_FOUND`。

`title` 发送标题和副标题，`action_bar` 发送动作栏文字。`sound` 在玩家位置播放注册声音，音量和音高取非负有限值，种子固定为零。`particles` 在玩家位置发送指定数量的粒子，选项沿用游戏粒子命令语法。`kick` 接受玩家句柄和文本原因，可从全局或其它岛提交，写出口由拥有连接的一方处理。

### 传送回执

`request_teleport(player, location, yaw, pitch, user)` 在完整玩家岛回调中提交请求。`OK` 表示已经登记。服务器沿正常流程跨岛、换维度，等目的区块和玩家交给同一座岛后，在玩家的岛线程调用 `on_task(player, user)`。取消、被后来的请求替换、离线和在途超时经主控的 `on_retired(user)` 报告。回执绑定提交时的连接。

`PlayerTeleport` 和 `ChangeDimension` 分别携带出发及目的维度和坐标。在实际处理传送的线程上借主体玩家触发。跨维度先发传送事件，放行后再发换维度事件。两者都可取消，玩家保留原位置。位置校正包和重生定位有各自的流程。

`tools/mc-bamboo-plugin-example/examples/spawn_guard` 包含第二个示例和清单。用 `cargo build --release -p mc-bamboo-plugin-example --example spawn_guard` 编译，将示例库和清单按本页开头的目录结构安装。示例保护主世界 X/Z 从 0 到 15、Y 从 -64 到 128 的闭区间；交互会收到提示，死亡会广播，`/spawn` 在传送实际到达 (8.5, 64, 8.5) 后提示玩家。
