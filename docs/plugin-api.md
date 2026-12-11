# 原生插件 API

把插件放在服务器目录的 `plugins/<id>/`，重启后生效。目录名和清单 `plugin.toml` 的 `id` 相同。动态库放在 `lib/<目标三元组>/`，例如 macOS 的 `lib/aarch64-apple-darwin/libguard.dylib`。必需依赖先装载，同一层按标识符字节序装载。目录为空时使用原有命令树。
从模板开始编写、测试、打包和安装插件，请参见[插件作者入门教程](plugin-guide.md)。

## 契约与生命周期

当前 ABI 为 1.1。清单填 `abi = 1`，描述符声明插件需要的最低小版本。主版本相同且宿主小版本足够时可以装载，旧插件可直接用在更新的 1.x 宿主。1.x 保留已有字段的名称、类型、偏移、语义，保留事件编号、枚举值和回调签名。带尺寸的表与事件只在尾部追加，内嵌或按值传递的类型保持大小和对齐。新增能力可通过新编号、记录或表尾入口提供。每个发布过的小版本都冻结一份快照：[1.0](../crates/mc-bamboo-plugin-abi/tests/snapshots/bamboo_plugin_1_0.h)、[1.1](../crates/mc-bamboo-plugin-abi/tests/snapshots/bamboo_plugin_1_1.h)。更新当前头文件时逐份核对快照前缀，以后的小版本只能接在 1.1 的表尾之后。插件导出 `bamboo_plugin_v1`，返回含尺寸和版本的静态 `PluginDescriptor`。C 声明见 [bamboo_plugin.h](../crates/mc-bamboo-plugin-abi/include/bamboo_plugin.h)。函数表在尾部扩展。文本视图是指针和 UTF-8 字节数，只在调用期间借用。输出字符串写入调用方的 `TextBuffer`，容量不足时返回 `TOO_OLD` 并写回所需字节数。玩家、维度和方块状态句柄只在当前服务器实例有效，方块建议以注册名保存。

| 回调 | 可用操作 |
| --- | --- |
| `on_load(host, info)` | 读取配置和登记事件、命令。第二个参数 `LoadInfo` 携带插件根目录的绝对 UTF-8 路径。SDK 的 `Registrar::plugin_dir()` 持有其副本。 |
| `on_enable()` | 世界已打开，主控尚未开始第一刻。可以解析方块名、排任务、发消息。 |
| `on_disable()` | 正常关服时，各岛已交回，最终保存玩家之前逆装载序执行。返回 `Status`，关闭失败会记录插件名，其余插件继续停用。 |

1.1 在 1.0 函数表 `world_stats` 之后先追加聊天、计分板、Tab、Boss 栏和权限的 13 个入口（`chat_replace` 至 `permission_tree`），再追加异步与插件消息通道的 4 个入口（`run_async`、`register_channel`、`send_payload`、`player_channel`）。新增事件编号为 47 `ConsoleCommand`、48 `PreLogin`、49 `ServerListPing`、50 `PluginMessage`；聊天格式沿用 `PlayerChat`，计分板、显示与权限没有新事件。

每个经过 SDK 导出的回调都捕获 Rust panic，插件使用 `panic = "unwind"`。宿主保留原生库直到进程退出，不卸载、不热重载，更新插件后重启；开发时可以用开发重启少走几步，见下一节。C 回调需要自行处理其语言的异常。

### 开发重启的状态搬运（可选）

开发重启（服务器控制台的 `plugins dev-restart`，或桌面 APP 插件页的按钮）照普通关服的流程走，再重新发现、装载插件。插件可以把内存里的状态带过去，SDK 的 `Plugin` 有两个带默认实现的可选方法：

```rust
fn save_dev_state(&self) -> Vec<u8> {
    self.count.load(Ordering::Relaxed).to_le_bytes().to_vec()
}
fn restore_dev_state(&mut self, state: &[u8]) {
    if let Ok(bytes) = state.try_into() {
        self.count = AtomicU64::new(u64::from_le_bytes(bytes));
    }
}
```

| 方法 | 什么时候调用 |
| --- | --- |
| `save_dev_state(&self) -> Vec<u8>` | 只在开发重启时调用：逆装载序的 `on_disable` 之后、最终存盘之前。返回空表示不带。默认返回空。普通关服不调用。 |
| `restore_dev_state(&mut self, &[u8])` | 重启后 `on_load` 返回 `Ok` 之后、`on_enable` 之前，交回上一次保存的字节。默认忽略。 |

字节的格式由插件自己定，宿主不解析。重启时代码已经换了，读不懂旧格式就忽略，照常从头开始。需要长期保存的数据仍然写持久数据或插件自己的文件，开发重启只搬运内存里的状态。

这一组接口没有改 ABI，通道是 `plugins/` 下的文件：

- 宿主在开发重启的 `on_disable` 之前建 `plugins/.dev-state/restarting` 标记文件；普通关服没有这个文件。
- 标记存在时，SDK 在 `on_disable` 之后把 `save_dev_state` 的结果写到 `plugins/.dev-state/<id>.bin`（先写临时文件再改名）。
- 下次装载时 SDK 在 `on_load` 成功后读这个文件交给 `restore_dev_state`。宿主在插件装上之后删掉它的文件，全部装完删标记，目录空了就删目录；没装上的插件的文件留到下次。

C 等其它语言的插件可以照这个文件约定自己实现：`on_disable` 里看到标记就写 `<id>.bin`，`on_load` 里读它。

装载了插件时，认证后的登录等待所有启用回调返回，再进入插件登录检查。等待启用计入连接原有的总时限，默认 30 秒。启动期间的服务器列表查询直接使用状态缓存。

## 事件与命令

进服和离开在主控通知。聊天和命令预处理也在主控执行，可取消。签名聊天已通过合法性和签名检查，取消只抑制广播，发件人的链继续推进。命令文本不带开头的斜杠。破坏和放置在拥有方块的岛上执行，齐步模式由主控在该岛上执行。取消后客户端沿用现有的方块纠正和预测确认。

睡莲等水面物品通过对空气使用触发同一个放置事件。监听器看到射线确定后的实际放置位置。取消时保留原方块和物品，使用序号照常确认。

本地控制台输入在主控规划借岛和解析命令之前触发 `ConsoleCommand`。载荷是去掉一个可选前导斜杠的原文，玩家句柄为 0。取消后跳过整条命令。远程控制台沿用独立的 RCON 来源。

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
| 38 · `HeldSlotChange` | 直接切槽或选取方块、实体物品时报告旧、新快捷格（0–8）。取消后回传原手持格，保留背包和正在进行的使用动作。 |
| 39 · `ItemConsume` | 吃喝即将结算时报告手、物品 ID 和使用前数量。零时长物品在入站期间触发，定时使用在玩家岛刻结束倒计时后触发。取消后同步背包，保留食物值、效果和原物品。 |
| 40 · `InventoryDrag` | 合法 quickcraft 结束时分发一次，提供菜单、分配方式、光标物品和数量。SDK 第二个参数按选格顺序存放去重的槽号，每两字节为一个小端 u16。取消会结束拖拽并重新同步菜单。 |
| 41 · `CraftResult` | 在玩家 2×2、工作台、切石机、锻造台、织布机、砂轮、铁砧和制图台取出产物时报告菜单编号、菜单类型、槽号、物品和数量。一次 shift 点击可取多份，拒绝任一份都保留点击前的材料、光标、产物和经验，并回传纠正包。 |

上述回调都跟随玩家所属的岛。常规混合入站由岛线程处理，制图或合成需要权威地图数据时由主控借岛处理，强制关闭跟随负责迁移、重生或离线的线程。拾取由玩家岛的刻线程处理。铁砧和附魔的经验被拒时，整个操作保留原物品、等级和菜单状态。

### 聊天格式

在 `PlayerChat` 的普通监听器中，`Api::replace_chat` 接受纯文本，`Api::replace_chat_json` 接受 JSON 文本组件。调用成功后，事件带取消位进入下一位监听器，宿主按聊天可见性向原消息的受众发一条系统消息。后续监听器清除取消位可恢复原消息。监听器返回错误或以观察者身份运行时，宿主丢弃它请求的修改。

`Api::decorate_chat` 选择已同步的 `minecraft:chat_type` 注册名，例如 `minecraft:emote_command` 或世界数据包注册的类型。可传发送者和目标的显示组件，默认使用玩家的队伍显示名。聊天装饰须含 `content`，需要 `target` 时须提供目标组件。装饰与系统重发均只适用于当前聊天回调。

`Api::decorate_chat_inline` 在单条聊天包内携带聊天类型，定义包含 `chat` 和 `narration` 两个对象。每个对象提供 `translation_key`、按顺序排列的 `parameters`，以及可选的 `style`。参数名为 `sender`、`target`、`content`。两个对象都需要正文参数。使用目标参数时须提供目标组件。

26.3 客户端先验签，再应用聊天类型装饰。签名输入含正文、时间、盐、已读签名以及发件人的链身份。发件人、会话相同且链序号递增即可通过链检查，允许跳号。系统重发在发件人验签之后发生，所以发件人的链继续推进，接收连接的发包序号、缓存和待确认状态继续只随实际发出的玩家聊天变化。保留正文的类型装饰不改签名，也适用于仅显示安全聊天的客户端。客户端仍以渲染结果是否包含签名正文判断是否标记消息已修改。

### 参数命令和补全

`Registrar::command_tree(scope, nodes)` 登记一棵父节点在前的树。根必须是字面量，`parent = None`，每个子节点写它的父下标和权限等级。节点有 `execute` 时可执行，参数节点有 `suggest` 时客户端向服务器请求补全。命令同时登记 `<id>:<根>` 形式，未加前缀的根由装载顺序决定。旧式 `Registrar::command` 仍支持一个根加可选的贪婪原文。

`on_parsed_command` 得到 `Arguments`。整数、浮点、布尔、引用字符串、资源标识符和坐标由现有命令解析器校验。坐标已按发起者的位置和朝向解算，`block_pos` 取方块格。选择器返回句柄、维度和玩家标志，`players` 专用于在线玩家选择器。选择结果可含其它岛的在线玩家，后续同步访问仍检查命令的借用范围。

`CommandScope::Sender` 借发起人的岛，控制台使用家岛。`CommandScope::World` 等全部岛停放，在主控按维度临时合并各岛，执行期间全服等待。控制台来源句柄为 0。原生插件类型实现 `Send + Sync`，它的全局状态可以同时被多个岛、主控和补全线程访问。

主控用玩家名字、UUID、权限、完整输入、UTF-16 光标和已解析参数生成快照。登记补全的插件第一次被请求时启动一条线程，一次跑一件活。同一玩家新请求会替换尚未开始的旧请求，旧结果也会被丢弃。主控继续处理本刻，在后续处理点按原事务号投递结果。250 ms 后的结果丢弃并记告警，超时包含排队时间。原生线程可自行继续返回。关服不会等待仍在运行的补全，对应插件的停用回调跳过。`on_suggestion` 只使用快照和插件自有线程安全状态，全部宿主上下文函数返回 `NO_CONTEXT`。最多回传 1000 项。

### 实体事件和岛线程

| ABI 编号 | SDK 载荷 | 回调线程和时点 | 取消效果 |
| --- | --- | --- | --- |
| 27 | `EntitySpawn` | 世界所有者在新实体入表之前调用。自然生成发生在区块刻，实体刻内的生成在精确驱动中当场调用 | 拒绝加入。自然生成跳过计数、骑手和生成收尾，命令召唤检查整棵乘客树 |
| 28 | `EntityRemove` | 世界所有者销毁实体行时调用 | 只读 |
| 29 | `EntityHurt` | 持岛线程在伤害结算前调用，包括实体自己一刻内的伤害 | 返回原伤害拒绝结果，后续按未命中处理 |
| 30 | `EntityDeath` | 持岛线程确认活体死亡时调用 | 只读 |
| 31 | `PlayerAttackEntity` | 玩家的岛在接收入站攻击或处理武器刻时调用 | 中止对该目标的攻击 |
| 42 | `EntityTame` | 玩家岛的喂食互动、实体岛的马科 AI 刻。驯服抽签成功、写入主人前分发 | 沿用抽签失败的行为 |
| 43 | `EntityBreed` | 幼体即将入表时在所属岛分发，给出幼体和双亲句柄。龟蛋、蛙卵、嗅探兽蛋及投掷鸡蛋孵化时双亲为零 | 拒绝幼体加入，保留已经结算的亲本冷却和蛋的孵化状态 |
| 44 | `ProjectileHit` | 弹射物所在岛在确定碰撞目标后、处理命中前分发。实体命中时给出目标句柄、面为 -1，方块命中时给出格和面 | 跳过本次伤害、方块反应、附着、偏转和命中引发的爆炸或消失。箭继续检查同批剩余候选，独立的移动碰撞和寿命逻辑照常执行 |
| 45 | `TargetChange` | 拥有生物的岛在普通目标选择器、脑的攻击目标记忆和末影龙扫射目标写入前分发。给出主体、原目标、拟定目标，零表示无目标 | 保留原目标 |
| 46 | `EntityRide` | 玩家请求在玩家岛，生物 AI、载具接客和离场在实体岛。给出乘客、载具、上车标志、`RIDE_*` 原因及 `can_cancel` | 主动上、下车可拒绝，两端关系保留。乘客或载具移除（含死亡）、维度移交及其它强制操作只读 |

共享载具上一名玩家离服时只摘下这一名乘客。随车跨维度的玩家在源岛解绑、到达后重新挂接，两步都用 `RIDE_DIMENSION`。矛击落骑手和拴绳转换引起的强制下车用 `RIDE_OTHER`。恢复存档及同维度整树迁岛保留原有关系。在途实体行记录到达时要恢复的关系，清理未交付的记录不会触发骑乘回调。`set_cancelled` 对只读事件返回 `INVALID`。原生监听器改写强制事件的取消位时，宿主忽略它并记 debug 日志。

| 已登记的监听 | 本岛的实体阶段 |
| --- | --- |
| 生成 27、移除 28、受伤 29、死亡 30、驯服 42、繁殖 43、弹射物命中 44、目标变化 45、骑乘 46，其中任一项 | 使用精确驱动，相当于实体线程数 0 |
| 仅登记其余事件，含玩家攻击 31、手持格 38、消耗 39、拖拽 40、合成 41 | 保留配置的实体并行度 |

齐步模式由主控持岛，混合模式由本岛执行线程持岛。回退时依精确驱动的实体 UID 遍历顺序结算，一次攻击的连带事件在发生时同步分发。即使监听器什么都不做，世界随机源、后续方块随机刻和存档也随精确配置。岛间仍可并行。

带有 `subject` 的载荷提供带维度的位置、类型注册号、句柄和 UUID。伤害和死亡还提供伤害类型、攻击者句柄、攻击者 UUID。来源是玩家时 `player` 为该玩家的句柄，插件可以用 `attacker_uuid` 排入 `run_on_player`。生成原因由 `SPAWN_*` 常量表示，区分自然、刷怪笼、繁殖、刷怪蛋、转换、召唤、命令、掉落或经验、投射物和其它。移除原因由 `REMOVE_*` 常量表示，区分死亡、自然消失、收进桶、合并、转换、命令和其它。读档、卸载、临时借出行、岛和维度间的移交属于既有实体的转移。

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

| 回调 | 玩家资料 | 方块读写 | 需要完整玩家的同步函数 | 容器格完整物品复制和写回 |
| --- | --- | --- | --- | --- |
| `PlayerJoin`、`PlayerQuit`、`PlayerChat`、`PlayerCommand`、`BlockBreak`、`UseAir`、`UseBlock`、`UseEntity`、`SignEdit`、`PlayerRespawn`、`InventoryClick`、`ContainerOpen`、借发起人岛的插件命令、本岛任务 | 本岛玩家 | 本岛已加载区块 | 本岛玩家可用 | 本岛已加载的容器 |
| 世界命令、独占任务 | 全服玩家 | 全服已加载区块 | 全服玩家可用 | 全服已加载的容器 |
| `BlockPlace`、`BucketFill`、`BucketEmpty` | 方块世界中的玩家视图 | 本岛已加载区块 | 本岛玩家返回 `UNAVAILABLE` | `UNAVAILABLE` |
| `MoveBlock`、`MoveChunk`、`PlayerTeleport`、`ChangeDimension`、`ChangeGameMode`、`PlayerHurt`、`PlayerDeath`、`FoodChange`、`ExperienceChange`、`ContainerClose`、`ItemDrop`、`ItemPickup`、`HeldSlotChange`、`ItemConsume`、`InventoryDrag`、`CraftResult` | 主体玩家 | `UNAVAILABLE` | 主体玩家返回 `UNAVAILABLE` | `UNAVAILABLE` |
| `EntityTame`、`EntityBreed`、`ProjectileHit`、`TargetChange`、`EntityRide` | `UNAVAILABLE` | `UNAVAILABLE` | `UNAVAILABLE` | `UNAVAILABLE` |
| 全局任务、启停、退役回调 | `NOT_OWNED` | `NOT_OWNED` | `NOT_OWNED` | `NOT_OWNED` |

玩家资料指 `player` 和 `player_name`。需要完整玩家的函数包括背包、生命、饥饿、经验、游戏模式、状态效果的读写，以及标题、动作栏、声音、粒子和传送请求。各类有效回调都能发消息、提交踢出、安排任务、查注册名和游戏刻。

`inventory_slot(player, slot)` 和 `set_inventory_slot(player, slot, Item { id, count })` 使用玩家背包下标。0–8 是快捷栏，9–35 是主背包，36–39 从靴子到头盔，40 是副手。读取空格返回空气和数量 0。写入同种物品保留其组件并按实际堆叠上限检查数量。更换物品使用新物品的默认组件，合法写入同步到客户端。受限回调中可先读 `player(handle)?.uuid`，再用 `run_on_player` 排到完整玩家岛上下文。

### 完整物品和组件

`api.copy_slot(target, slot)` 返回由宿主持有的完整 `ItemCopy`，包含组件补丁、移除标记和收纳袋当前选中格。目标可用 `DataTarget::player(player)` 指向背包，或用 `DataTarget::block_entity(dimension, pos)` 指向方块容器。容器使用该方块实体的零起算格号。也可用 `new_item(id, count)` 新建副本。组件编辑和数量修改只作用于副本。`write_slot(target, slot, item)` 在写入时重新校验岛归属、格号、物品、组件组合和堆叠数上限，校验通过才整格覆盖。容器格由现有菜单同步把变化发送给观看者，每个变化的格子发一次。即使原格在取出之后已被替换，写回仍覆盖此刻的格子。背包和容器可以互为来源和目标。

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

`run_async(cookie)` 首次使用时启动两条插件工作线程，队列最多等待 256 项，满时返回 `REFUSED`。异步任务没有世界上下文，计分板、Boss 栏、Tab、聊天和权限入口同样返回 `NO_CONTEXT`。异步任务可继续提交异步工作，或用 `run_global`、`run_at`、`run_on_player` 回到世界，延时自主控接收该任务起算。关服先停止接新工作并丢弃等待项，已开始的工作共享 100 毫秒宽限。到期记录警告，仍在运行的原生回调保留自身资源。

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

## 方块与世界 API

以下函数用于持有完整岛的回调。维度不符、区块未加载或由其它岛拥有时返回 `NOT_OWNED`。只借到事件主体的回调需要安排岛任务后再访问。

- `read_block_entity`、`write_block_entity` 使用未压缩的网络 NBT，包含复合标签类型字节，根标签无名。读出数据与 `/data get block` 使用的完整标签相同，包含位置、类型和组件。写入走同一方块实体编解码、脏记号和客户端更新路径。坐标和类型取目标方块的实际值。没有方块实体时返回 `NOT_FOUND`，无效数据返回 `INVALID`。
- `container_slot`、`set_container_slot` 按单个方块实体的零起算格号访问容器。双箱每半单独访问。熔炉类和酿造台使用各自的运行时物品栏。首次访问有战利品表的格子会解包。空格用空气和数量 0 表示，同种物品改数量保留组件。更换物品使用新物品默认组件。超出槽位或物品堆叠上限返回 `INVALID`。特殊容器可返回 `REFUSED`。
- `biome` 返回经过官方八角插值的群系注册编号。若插值选中邻列，该列也必须已加载且属于当前岛。
- `heightmap` 返回对应高度图中最高匹配方块上面一格的 Y，空列返回世界底部。种类为 `HEIGHT_WORLD_SURFACE`、`HEIGHT_OCEAN_FLOOR`、`HEIGHT_MOTION_BLOCKING`、`HEIGHT_MOTION_BLOCKING_NO_LEAVES`。

### 加载票与独占任务

`acquire_chunk_ticket(dim, x, z)` 返回一张本插件持有的临时票，可跨岛或维度申请。通过已有的加载等级表让该列达到 Full，游戏模拟仍由模拟票控制。齐步和混合驱动都在主控收到操作后生效，区块实际交付要等加载流水线。同区块的票独立计数，最后一张释放后才撤掉插件的加载需求。其它插件的句柄返回 `NOT_OWNED`，释放本插件已释放的票可重复。插件停用时清除全部自有票。

`run_exclusive(delay, cookie)` 到期后在主控等齐所有岛，借用安排与 `CommandScope::World` 相同，全服等待这次任务结束。独占任务可通过 `world_stats` 统计全服在线玩家、非玩家实体和已交付区块。

### 世界通知

| 通知 | 回调位置和时点 |
| --- | --- |
| `ChunkDelivered` | 交付该柱的岛在下次开刻通知。齐步由主控持岛，混合驱动由岛线程持岛。 |
| `ChunkReclaimed` | 收回该柱的岛在下次开刻通知，载荷保留收回时的岛编号、维度和区块代数。永久拆分把交付通知随其柱转移，已收回柱的通知留在处理回执的一方。合并后由接收岛按原批次顺序分发。 |
| `WeatherChange` | 主控的主世界天气切换，涵盖自然倒计时、睡眠清雨和天气命令。 |
| `TimeJump` | 主控的时钟设定、快进、标记跳转或睡眠跳时，载荷记录受影响时钟的维度与前后总刻数。 |
| `WorldSave` | 主控开始自动、手动或停服存盘时通知。一轮存盘有一条通知，IO 完成仍经现有保存回执。 |
| `DatapackReload` | 主控成功安装数据包之后通知，载荷带前后代数。 |

通知载荷只读，可记日志或排后续任务。若需要访问区块内容，可用 `run_at` 取得届时拥有该区块的岛。两种驱动均从现有交付及收回回执形成通知，不改变收信、安装区块和处理入站的次序。

## 计分板、显示与权限 API

### 计分板和队伍

`Api::objective`、`score`、`score_display`、`team` 和 `team_of` 读取回调所在岛的快照。主控回调读取当时的全局快照。`Api::edit_scoreboard` 接受 `ScoreboardEdit`，提交后最晚下一刻生效，回调内读到的仍是该次回调的快照。写入按提交顺序处理。重复创建、修改已不存在的目标及写入只读准则在落地时跳过。

分数和队伍成员使用计分对象的名称。在线玩家使用玩家名，其它实体使用 UUID 字符串。`Display` 的 0、1、2 分别为列表、侧栏、名牌下，3–18 为按颜色区分的侧栏。目标和队伍标题、前缀以及后缀使用 JSON 文本组件。队伍颜色用 0–15，缺省颜色用 `None`。名牌可见性用 0–3，顺序为始终、从不、对其它队伍隐藏、对本队伍隐藏。

C 入口 `scoreboard_read` 输出 JSON。查询目标和队伍时，字段与 SDK 的 `Objective` 和 `Team` 相同。分数查询返回整数。显示位置和所属队伍查询返回字符串或 `null`。写入入口按操作取用相应的 `id`、`argument`、`number` 和 `component`。三种名称写入和前后缀用 `component`，新增目标另用 `argument` 指定准则，加入队伍及分数操作用 `argument` 指定计分对象。显示位置及队伍数值选项用 `number`。清除显示位置传空 `id`，缺省颜色传 -1。

### Tab 列表

`Api::set_tab_header_footer` 给指定玩家发送页眉和页脚，`None` 清除对应位置。`Api::set_tab_display_name` 修改名单中的显示名，在线及随后加入的客户端都能看到，`None` 恢复通常的显示。组件接受 JSON，写入由主控按提交顺序应用。

### Boss 栏

`Api::boss_bar` 读取本插件的栏快照。`Api::edit_boss_bar` 接受 `BossBarEdit`，可创建、删除、设置标题、进度、颜色、样式和观看者。标题用 JSON 组件，进度为 0–1。颜色编号按粉、蓝、红、绿、黄、紫、白排列，样式按连续、6、10、12、20 格排列。观看者使用在线玩家句柄，宿主记住 UUID，重连仍能看见对应的栏。插件停用时宿主移除它拥有的所有栏。

C 入口 `boss_bar_write` 的进度 `value` 是浮点位模式，颜色和样式用整数编号，观看者用 `player`。读取输出与 SDK 的 `BossBar` 字段对应，选中的玩家是 UUID 高低位数组。

### 权限节点

`Registrar::permission_node` 登记节点及缺省最低 OP 等级（0–4），例如 `guard.bypass`。`Api::has_permission` 查询在线玩家。没有提供者时，已登记节点比较玩家等级，未知节点返回 false。跨岛查询读取在线名单快照。

`Registrar::permission_provider` 登记唯一提供者。后到的登记返回 `REFUSED` 并记录告警。提供者接收玩家姓名、UUID、句柄与 OP 等级，回答每次玩家节点查询，包括未登记的节点。回调可以并发执行，宿主提供本次查询的资料。提供者返回错误会停用，并关闭已由它接管的查询。

参数树用 `Registrar::command_tree_with_permissions` 随节点提供同样长度的权限名单。`None` 沿用该节点的 OP 等级。指定节点名时填写等级 0。宿主用同一权限策略过滤客户端命令树和补全，并在执行时检查从根到执行节点的权限。控制台及其它无在线玩家的来源按已登记的最低等级检查。

## 网络与数据包 API

### 登录前和服务器列表

登录前事件 `PreLogin` 携带认证后的名字、UUID 和实际玩家地址。可调用 `event.deny_login(reason)` 返回文本原因。启用后从提交到工作池开始计时，2 秒内未完成或队列已满则告警、放行，原有封禁和白名单照常检查。

服务器列表事件 `ServerListPing` 只影响本次请求。在 `event.server_list()?` 返回的副本上修改 `motd`、`online` 和 `sample`，用 `event.set_server_list(&value)?` 写回。连接等待监听器顺序执行，150 毫秒超时返回原缓存，取消会关闭状态连接。两个事件都不持有世界；观察优先级只能读取前面监听器的结果。

### Play 插件消息

在 `on_load` 里用 `Registrar::channel("namespace:path")` 声明收发通道，订阅 `PLUGIN_MESSAGE` 接收入站数据。加入世界时服务端通过 `minecraft:register` 公告通道。客户端的 register / unregister 以 NUL 分隔通道名，`player_channel` 查询该玩家最近一次公告的状态。服务端只跟踪已装插件声明的通道。

回调在玩家所在岛分发。通过 `event.player` 和 `send_payload` 发回原始字节。通道必须由调用插件声明，目标玩家必须归当前上下文所有。代理的 Play 消息可以走同一接口，例如 `bungeecord:main`。公告状态供插件自行决定是否发送。品牌和两条登记通道由连接和服务端保留。

26.3 自定义载荷在通道标识符后直接跟数据。入站上限 32767 字节，出站上限 1048576 字节，计入连接的既有收包速率限制。

### 随插件安装的数据包

每个成功装载的插件可提供一个 `datapack/pack.mcmeta`。仓库以 `plugin/<id>` 发现它，首次自动选择时排在世界包之后，同批插件包按 ID 排序。管理员可以使用现有的列表、禁用、启用和排序命令。启动和重载共用世界包的元数据校验、资源叠放和候选代加载流程。

如果插件运行中停用，当前成功安装的数据代继续提供服务。下次重新发现时仓库移除该包，成功换代后函数等可重载资源随新选择生效。重启时先前启用而已消失的插件包记为缺失并从选中表移除。启动注册表沿用世界已有的冻结规则。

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

示例 `warp` 演示 `/warp set <名字>`、`/warp go <名字>` 和插件自定义名字补全。它为主世界区块 (32, 0) 挂加载票，记录存盘通知，并在独占任务里统计一次全服。可用 `cargo build --release -p mc-bamboo-plugin-example --example warp` 编译，再按本页开头的布局安装。

`activity` 示例在 MONITOR 优先级观察 38–46 号事件，记录物品、实体句柄、骑乘原因和最终取消状态。用 `cargo build --release -p mc-bamboo-plugin-example --example activity` 编译，清单在 `examples/activity/plugin.toml`。

`presentation` 示例显示侧栏击杀数、Tab 页眉和 Boss 栏倒计时，`permissions` 示例是从配置读取节点的权限提供者，`network` 示例演示通道收发、登录名单、MOTD、异步任务和随插件数据包。三者的构建与安装见[插件作者入门教程](plugin-guide.md)。

## 行为对照

`BAMBOO_TEST_PLUGIN=noop` 登记保留实体并行度的空监听器，按相同配置与无插件比较。`noop-precise` 登记全部事件，与精确驱动无插件比较。两组分别用 `noop-cancel-attack` 和 `noop-cancel-spawn` 验证门槛会捕获拒绝。两种空监听都通过静态描述符装载，并在每次全局任务中安排下一刻的空任务。测试插件不发布命令根。`BAMBOO_TEST_PLUGIN=noop-cancel-chat` 是同一门槛的负对照，它会取消聊天。用后者运行 `chat_reaches_everyone_in_the_world_including_the_sender` 时，应当观察到缺少聊天帧，测试失败。`noop-cancel-air` 取消对空气使用，`a_lily_pad_lands_on_the_water_in_view` 应报告睡莲未放置。

## 与初稿的偏离

- `on_disable` 返回 `Status`。装载时另传带尺寸前缀的 `LoadInfo`，目录无法表示为 UTF-8 时跳过该插件。
- 单岛关服超时而岛未归还时，跳过插件停用并保留现有存盘时限。混合模式按派工票据撤销新回调和上下文权限，已进入的原生回调自行返回。关服时还有回调未归还的插件保留资源，日志记下插件和回调，其余插件照常逆序停用。
- 方块放置使用一处通用放置检查，在实际位置和拟放状态确定之后、首次方块写入之前。它覆盖脚手架延伸与双格植物的上格清理，方块层只接收调用方的检查函数。
- 桶在最终作用格加独立的中性写入前检查，缺省走原有逻辑。
- 容器事件约定为打开可取消、关闭只读。26.3 的 `handleContainerClose` 无条件执行 `doCloseContainer`，清理菜单并切回玩家背包。
- 全局写的下一刻上限适用于按时交回的岛。慢岛与判死岛沿用现有的全局效果交回规则。
