# 原生插件 API

把插件放在服务器目录的 `plugins/<id>/`，重启后生效。目录名和清单 `plugin.toml` 的 `id` 相同。动态库放在 `lib/<目标三元组>/`，例如 macOS 的 `lib/aarch64-apple-darwin/libguard.dylib`。必需依赖先装载，同一层按标识符字节序装载。目录为空时使用原有命令树。
从模板开始编写、测试、打包和安装插件，请参见[插件作者入门教程](plugin-guide.md)。

## 变更说明

1.2 中，事件 100 `PlayerFish` 仅在 `FISH_CAUGHT_FISH` 状态提供物品列表，其他状态调用 `event_items` 或 `set_event_items` 均返回 `UNAVAILABLE`，包括写入空列表。

## 契约与生命周期

当前 ABI 为 1.2。清单填 `abi = 1`，描述符声明插件需要的最低小版本。主版本相同且宿主小版本足够时可以装载，旧插件可直接用在更新的 1.x 宿主。1.x 保留已有字段的名称、类型、偏移、语义，保留事件编号、枚举值和回调签名。带尺寸的表与事件只在尾部追加，内嵌或按值传递的类型保持大小和对齐。新增能力可通过新编号、记录或表尾入口提供。每个发布过的小版本都冻结一份快照：[1.0](../crates/mc-bamboo-plugin-abi/tests/snapshots/bamboo_plugin_1_0.h)、[1.1](../crates/mc-bamboo-plugin-abi/tests/snapshots/bamboo_plugin_1_1.h)。更新当前头文件时逐份核对快照前缀，以后的小版本只能接在 1.1 的表尾之后。插件导出 `bamboo_plugin_v1`，返回含尺寸和版本的静态 `PluginDescriptor`。C 声明见 [bamboo_plugin.h](../crates/mc-bamboo-plugin-abi/include/bamboo_plugin.h)。函数表在尾部扩展。文本视图是指针和 UTF-8 字节数，只在调用期间借用。输出字符串写入调用方的 `TextBuffer`，容量不足时返回 `TOO_OLD` 并写回所需字节数。玩家、维度和方块状态句柄只在当前服务器实例有效，方块建议以注册名保存。

| 回调 | 可用操作 |
| --- | --- |
| `on_load(host, info)` | 读取配置和登记事件、命令。第二个参数 `LoadInfo` 携带插件根目录的绝对 UTF-8 路径。SDK 的 `Registrar::plugin_dir()` 持有其副本。 |
| `on_enable()` | 世界已打开，主控尚未开始第一刻。可以解析方块名、排任务、发消息。 |
| `on_disable()` | 正常关服时，各岛已交回，最终保存玩家之前逆装载序执行。返回 `Status`，关闭失败会记录插件名，其余插件继续停用。 |

1.1 在 1.0 函数表 `world_stats` 之后先追加聊天、计分板、Tab、Boss 栏和权限的 13 个入口（`chat_replace` 至 `permission_tree`），再追加异步与插件消息通道的 4 个入口（`run_async`、`register_channel`、`send_payload`、`player_channel`）。新增事件编号为 47 `ConsoleCommand`、48 `PreLogin`、49 `ServerListPing`、50 `PluginMessage`；聊天格式沿用 `PlayerChat`，计分板、显示与权限没有新事件。

1.2 尚未冻结。见[冻结前核对表](plugin-api-1.2-checklist.md)，列出 6 个新入口、事件 51–180 的编号、结构布局及取消规则。函数表在 1.1 的 `player_channel` 之后追加三对入口。

| 读写入口 | 作用 |
| --- | --- |
| `event_blocks`、`set_event_blocks` | 缩小爆炸、骨粉、海绵或树的受影响格列表。 |
| `event_amount`、`set_event_amount` | 调整燃料、烧制时间、经验、堆肥层数、瞬间挖掘、能否放置、入睡、耐久扣减或经验修补。 |
| `event_items`、`set_event_items` | 修改方块掉落物、剪毛、合成器、宝库和试炼刷怪笼奖励、收获或钓鱼的物品列表。 |

事件编号仍为 `u16`。宿主保留 0–127 的原监听位，128–255 用两个内联 64 位字。装载结束后生成位表，建岛和拆岛直接复制。常量编号只读取命中的字并测一位，无监听不分配、不加锁。动态编号按范围选字，越界返回假。位表不跨 ABI，1.0 和 1.1 前缀不变。精确驱动用两个 128 位常量标记，第二个从编号 128 起算。高区只读取有精确事件的字。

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
| 106 · `PlayerSwapHands` | 玩家按交换主副手键、两只手的物品不一样时，交换之前报告两只手的物品和数量（Paper 的 `PlayerSwapHandItemsEvent`，这里不能改物品）。旁观者和两手相同时不触发。取消后两只手不动，并把两格发回去。 |
| 38 · `HeldSlotChange` | 直接切槽或选取方块、实体物品时报告旧、新快捷格（0–8）。取消后回传原手持格，保留背包和正在进行的使用动作。 |
| 39 · `ItemConsume` | 吃喝即将结算时报告手、物品 ID 和使用前数量。零时长物品在入站期间触发，定时使用在玩家岛刻结束倒计时后触发。取消后同步背包，保留食物值、效果和原物品。 |
| 40 · `InventoryDrag` | 合法 quickcraft 结束时分发一次，提供菜单、分配方式、光标物品和数量。SDK 第二个参数按选格顺序存放去重的槽号，每两字节为一个小端 u16。取消会结束拖拽并重新同步菜单。 |
| 41 · `CraftResult` | 在玩家 2×2、工作台、切石机、锻造台、织布机、砂轮、铁砧和制图台取出产物时报告菜单编号、菜单类型、槽号、物品和数量。一次 shift 点击可取多份，拒绝任一份都保留点击前的材料、光标、产物和经验，并回传纠正包。 |
| 116 · `InventoryCreative` | 玩家岛校验创造模式、数量和槽位后，写槽（1–45）或拖出（负数，通过限流）前分发。取消写槽会重发原格，取消拖出不会增加丢弃计数或触发 25。 |
| 118 · `EnchantItem` | 玩家岛校验附魔台按钮、抽到非空附魔列表后，消耗等级、换种子和修改物品前分发。`button` 为 0–2，`required_level` 是显示的门槛，`enchantments` 是本次抽中的附魔数。取消时重发菜单，保留物品、青金石、等级和玩家种子，不再问 21。 |
| 119 · `TradeSelect` | 玩家岛校验当前商人和报价下标后，写选择提示、退回旧付款和自动填充前分发。取消保留原状态并重发菜单和报价。售罄但下标有效的报价仍可选中。 |
| 120 · `PlayerTrade` | 玩家岛按点击实际成交的笔数逐笔分发，`uses` 是每笔之前的使用次数，`count_a` 为折扣后的价格，`count_b` 为第二种付款物品的数量（没有时为 0）。监听时在菜单和背包副本上试算，拒绝任一笔会取消整次点击并重发菜单和报价，付款、光标、库存、商人使用次数、统计和经验保持不变。 |
| 121 · `StonecutterSelect` | 玩家岛有效切石选项改变时，更新预览前报告维度、坐标、从零开始的序号、输入物品和配方键（仅回调期有效）。取消后重发原选项和物品栏。 |
| 122 · `LoomSelect` | 玩家岛有效织布选项（含重复选择）生成预览前报告维度、坐标、从零开始的序号、图案编号、旗帜和染料。取消后重发原选项和物品栏。自动选中的唯一图案不触发。 |
| 123 · `PrepareResult` | 玩家岛在 2×2、工作台、锻造台、砂轮、铁砧、制图台生成非空预览后、发包前报告菜单、结果格、物品、数量，以及合成或锻造配方键（仅回调期有效）、铁砧等级费用、制图材料和输入地图编号。一次操作只看最终预览。取消清空结果格及铁砧费用，重发菜单，保留输入。限制实际批量取出请同时监听 41。 |
| 124 · `RecipeDiscover` | 玩家岛学习尚未知晓的非特殊配方前报告配方键（仅回调期有效）。取消跳过该配方的解锁、高亮、显示条目和进度触发，批内其他配方照常处理。 |
| 125 · `RecipeBookClick` | 玩家岛校验当前菜单、显示编号、配方已知且可摆料后，移动物品前报告菜单、显示编号、配方键（仅回调期有效）和是否尽量摆满。取消时重发原菜单。 |
| 126 · `PrepareEnchant` | 玩家岛在附魔台点击后产生至少一个有效选项时，发包前报告输入物品、维度、坐标和三个选项（0–2）的等级要求、提示附魔和提示等级。取消清空全部选项，保留物品、经验和种子。 |
| 127 · `LecternTake` | 玩家岛校验菜单和建造权限后、取书前报告维度、讲台坐标、物品和当前页。取消后原书留在讲台，重发菜单内容，不改变比较器输出。 |
| 128 · `BookEdit` | 玩家岛在编辑书或签名前校验快捷栏（0–8）、副手（40）和可写书组件。书名、最多 100 页的字符串视图数组和页内字节仅在回调期有效，按 `signing` 区分空书名和不签名。取消时原格不变并回发。 |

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
| 109 | `EntityPickupItem` | 生物在自己的实体刻里看中脚边一个掉落物、要捡起来之前（Paper 的 `EntityPickupItemEvent` 的生物那一半）：通用的装备拾取（僵尸、骷髅、劫掠兽一类，海豚、硫磺方块怪）、熊猫、狐狸、村民、猪灵和悦灵。`item` 是地上的掉落物，`item_id`、`count` 是地上那一堆。通用拾取在「想要」判断之后、比较能不能换上装备之前问，所以有些放行的拾取最后不会真的换上 | 这一堆这一刻不捡，接着看下一堆 |
| 110 | `EntityTeleport` | 非玩家实体在自己的实体刻里找好落点、要传送过去之前（Paper 的 `EntityTeleportEvent`）：末影人、潜影贝、吃紫颂果的生物（狐狸）、跟丢主人的宠物（狼、猫、鹦鹉一类）、猫。`subject` 的位置是出发点，`to` 是落点。命令传送实体和传送门不经过本事件（传送门是 104） | 当成这次没找到落点：末影人和潜影贝这次传送失败，吃紫颂果的接着试下一个随机点，宠物接着试下一格 |
| 111 | `EntityCombust` | 玩家或实体受阳光、火、熔岩、着火的箭、小火球、火焰附加、雷击或着火僵尸的空手攻击点燃时触发。`ticks` 为施加的基础刻数，`combuster` 为弹射物、闪电或攻击者，没有来源实体时为零。雷击先加一刻，结果小于零不问，等于零问 160 刻，否则问增加的 1 刻。拒绝时不改变原火刻 | 跳过此次点火，直接伤害照常结算 |
| 112 | `ItemDespawn` | 地上物品在自己的刻里年龄达到 6000，因到期移除前。无限寿命和因伤害等已移除的物品不触发 | 年龄归零，再过 6000 刻才到期 |
| 113 | `ItemMerge` | 两堆物品通过归属、堆叠等检查之后，数量、拾取延迟和年龄改变之前。`subject` 是并入另一堆的来源，`target` 是接收方。小堆并入大堆，等量时发起检查的并入对方。爆炸生成实体之前合并的掉落列表不经过这里 | 跳过这一对，继续检查其余候选。另一堆在自己的刻里仍可尝试合并 |
| 114 | `EntityResurrect` | 玩家或生物受到致命伤害后，先查主手再查副手的死亡保护，消耗前问一次。绕过无敌的伤害不问。没有保护时手为 `RESURRECT_NO_HAND`，事件初始取消，解除取消可让实体回复 1 点生命并应用默认图腾效果，不耗物品、不记使用 | 保留物品，继续死亡流程 |

111 的来源按 26.3 的点火入口划分。取消点火不拦截本次碰撞、直接伤害或弹射物生成。

| `cause` | 来源和基础刻数 | `combuster` |
| --- | --- | --- |
| `COMBUST_SUN` | 亡灵日晒 160 | 0 |
| `COMBUST_FIRE`、`COMBUST_LAVA` | 火或灵魂火 160，熔岩 300（含矿车和坐垫），盔甲架首次被引燃伤害命中 100 | 0 |
| `COMBUST_ARROW`、`COMBUST_FIREBALL` | 着火的箭或小火球命中 100，含烈焰人和发射器射出的火焰弹 | 弹射物 |
| `COMBUST_ENCHANTMENT` | 火焰附加每级 80，火矢附魔生成箭时 2000 | 攻击者或射手 |
| `COMBUST_ZOMBIE` | 着火僵尸空手命中并抽中点火，局部难度取整后乘 40 | 僵尸 |
| `COMBUST_LIGHTNING` | 雷击加 1 刻，过零时按上表处理 | 闪电 |
| `COMBUST_PROJECTILE` | 大小火球飞行时补到 20，可以每刻触发。龙息弹、凋灵之首和风弹没有这项自燃 | 0 |
| `COMBUST_WITHER_SKELETON` | 凋灵骷髅生成箭时 2000，与火矢附魔分别判定 | 凋灵骷髅 |
| `COMBUST_DRAGON` | 停栖的末影龙点燃箭、三叉戟或玩家风弹 20 | 末影龙 |

共享载具上一名玩家离服时只摘下这一名乘客。随车跨维度的玩家在源岛解绑、到达后重新挂接，两步都用 `RIDE_DIMENSION`。矛击落骑手和拴绳转换引起的强制下车用 `RIDE_OTHER`。恢复存档及同维度整树迁岛保留原有关系。在途实体行记录到达时要恢复的关系，清理未交付的记录不会触发骑乘回调。`set_cancelled` 对只读事件返回 `INVALID`。原生监听器改写强制事件的取消位时，宿主忽略它并记 debug 日志。

| 已登记的监听 | 本岛的实体阶段 |
| --- | --- |
| 生成 27、移除 28、受伤 29、死亡 30、驯服 42、繁殖 43、弹射物命中 44、目标变化 45、骑乘 46、钓鱼 100、爆炸开始 103、生物捡物品 109、实体传送 110、点火 111、掉落物到期 112、合并 113、复生 114、自然断绳 143、状态效果 144、击退和掉物 145–146、姿态 147–148、药水和烟花等 157–161、生物状态与交易 163–173、施法 176，其中任一项 | 使用精确驱动，相当于实体线程数 0 |
| 仅登记其余事件，含玩家攻击 31、手持格 38、消耗 39、拖拽 40、合成 41 | 保留配置的实体并行度 |

齐步模式由主控持岛，混合模式由本岛执行线程持岛。回退时依精确驱动的实体 UID 遍历顺序结算，一次攻击的连带事件在发生时同步分发。即使监听器什么都不做，世界随机源、后续方块随机刻和存档也随精确配置。岛间仍可并行。

带有 `subject` 的载荷提供带维度的位置、类型注册号、句柄和 UUID。伤害和死亡还提供伤害类型、攻击者句柄、攻击者 UUID。来源是玩家时 `player` 为该玩家的句柄，插件可以用 `attacker_uuid` 排入 `run_on_player`。生成原因由 `SPAWN_*` 常量表示，区分自然、刷怪笼、繁殖、刷怪蛋、转换、召唤、命令、掉落或经验、投射物和其它。移除原因由 `REMOVE_*` 常量表示，区分死亡、自然消失、收进桶、合并、转换、命令和其它。读档、卸载、临时借出行、岛和维度间的移交属于既有实体的转移。

#### 精确驱动回退（已测、暂不实施）

默认自动计算 7 岛线程、7 实体线程，4 个活动岛相隔 512 格，每岛 1 玩家和 16×16 头牛，实体随机种子为 1234 加岛序号。完成就绪后预热 80 刻，计 300 刻，断言每种模式每轮 307200 次实体更新。无插件与排除回退事件的 noop 走并行，单独注册 29 的插件走精确驱动，采样期 29 的调用增量为零。整刻单独计墙钟，实体阶段取四个岛起止区间的并集。每刻在整刻前后取进程退休指令之差。9 次各列分别取中位数。

| 模式 | 整刻 p50 / p99 ms | 实体阶段 p50 / p99 ms | 300 刻指令 | 指令/刻 |
| --- | ---: | ---: | ---: | ---: |
| 无插件 | 1.8373 / 3.4569 | 1.5574 / 3.0388 | 18952957158 | 63176523 |
| noop | 2.5245 / 8.4973 | 2.1140 / 5.5676 | 18924627724 | 63082092 |
| 仅 29 | 2.4940 / 6.1733 | 2.2594 / 4.0558 | 21071751419 | 70239171 |

仅 29 比无插件每刻多 7062648 条，约 11.18%。仅 29 整刻 p50 和实体并集 p50 分别比无插件多 0.6567 和 0.7020 ms。共享机器的墙钟波动大，无插件前三轮整刻 p50 为 3.6715、0.8127、1.0946 ms。不能据此断言 29 组尾延迟优于 noop，不能把本场景外推为战斗负载。30 共用回退条件，没有单独计量。建议后续隔离负载，加入密集伤害、致死、掉落和多个监听的样本。

#### 单岛实测

1 个活动岛，1 名玩家，1024 头牛（32×32，间距 1 格），实体随机种子 1234。默认 7 岛线程、7 实体线程。预热 80 刻，采样 300 刻，9 次各列取中位数。每种模式每轮 307200 次实体更新，仅登记 29 时采样期回调 0 次。

| 模式 | 整刻 p50 / p99 ms | 实体阶段 p50 / p99 ms | 300 刻指令 | 指令/刻 |
| --- | ---: | ---: | ---: | ---: |
| 无插件 | 2.4362 / 4.0993 | 1.9506 / 3.0956 | 25779329129 | 85931097 |
| noop | 2.4712 / 3.2104 | 1.9812 / 2.6103 | 25745783642 | 85819278 |
| 仅 29 | 7.6011 / 17.9871 | 7.1013 / 15.4138 | 33180922179 | 110603073 |

#### 降低回退代价的方案（已测、暂不实施）

1. 通用 29、30 优先保留当前精确驱动的提交顺序。只并行计算只读且能验证输入的工作，如局部寻路、感知候选收集。由岛线程按原 UID 顺序校验区块、实体行及相关邻居的版本，失效时原地重算。世界随机数、命中、掉血、取消、死亡和后续掉落都留在原时点。无需改变 ABI。可覆盖全类型监听，收益受可并行耗时占比和失效率限制。版本没覆盖方块或相邻实体变更会使用过时结果，缓存和回放也会增加指令。先实测只读耗时占比和失效率。仅在已有回退的路径上启用。
2. 可选的装载期过滤只对愿意声明范围的插件有帮助。可在 1.2 HostTable 尾部追加按受害实体类型、伤害来源或事件子类过滤的登记入口，旧登记等于全匹配。所有普通监听和观察者取并集，未知类型、通配、跨岛输入、同刻转化、召唤、乘客或无法证明不会触发时用精确驱动。只用现有岛索引做保守排除，保留没有监听时单次测位。明确保障同刻新增匹配者以及换驱动后的世界随机数语义。过滤能减少回调，但如果不能保证整岛跳过，调度收益仍为零。理想情况下可省去不匹配岛的回退差额，本样本上限量级约每刻 706 万条指令，通用 29、30 没有这个收益。变更 ABI，须先审。
3. 将可能触发事件的实体放入串行尾段仅适用于能证明与其余实体相互独立的组。通过空间邻接、投射物射程、载具和效果关系保守包含发起者、目标及连带来源。无 ABI 变化的前提是保持既有顺序与随机数语义。环境伤、燃烧、药水、范围爆炸、伤害反射、死亡掉落及回调取消都会改变本刻后续读取，简单按类型切分会漏事件或乱序。稀疏场景可能受益，密集场景会退化为整岛加分类开销。暂不建议实施，尤其不能把已经生效的伤害改成事后通知。

### 世界发起的方块事件

| ABI 编号 | SDK 载荷 | 时点 | 取消效果 |
| --- | --- | --- | --- |
| 51 | `BlockExplode` | `ServerExplosion` 算完射线、伤完实体之后，`interactWithBlocks` 打乱列表之前。TNT、TNT 矿车、苦力怕、凋灵和凋灵之首、恶魂火球、硫磺方块怪、末影水晶、重生锚、床和龙重生柱的毁方块爆炸都经过这里；风弹不毁方块，不触发。末影龙撞碎方块也走这个事件（和 Paper 一样），这时强度为 0、来源是龙，列表是这一刻要撞碎的格。载荷给出带维度的中心、强度和直接来源，没有来源时句柄为零、类型为 -1 | 不破坏任何方块，带火的爆炸也不放火。实体伤害和爆炸包已经发生；末影龙这一刻不碎方块、不发撞碎的世界事件 |
| 52 | `PistonMove` | `PistonStructureResolver` 解析成功之后、任何方块移动之前。给出活塞座、朝向（官方 `Direction` 的编号：0 下、1 上、2 北、3 南、4 西、5 东）、伸出标志，以及被推动和被打掉的格（`Positions`，都是移动前的位置；伸出时顺着朝向走一格，回拉时逆着走一格） | 和推不动一样：伸出的活塞不动，粘性活塞回拉时不带方块 |
| 53 | `FluidFlow` | `FlowingFluid.spreadTo` 写入目标格之前，向下和水平分别分发。给出来源格、目标格、方向、目标原状态和流入后的流体方块 | 这一格这次不流；向下被拒绝时这一刻也不再往旁边流 |
| 54 | `BlockBurn` | `FireBlock.checkBurnOut` 取完本次随机数、改方块之前。拟写状态是火或空气 | 方块留着 |
| 55 | `FireSpread` | `FireBlock.tick` 往周围空格点火之前，以及 `LavaFluid.randomTick` 点燃上面或旁边的空气之前（`fire` 是岩浆格） | 不点火 |
| 56 | `BlockGrow` | 随机刻生长：作物、茎和结瓜、甘蔗、仙人掌和仙人掌花、竹笋和竹子、可可、地狱疣、甜浆果、树苗和红树胎生苗、紫颂花向上、海带和各种藤蔓的顶端、藤蔓在本格长面；海龟蛋和嗅探兽蛋裂一道（Paper 同样用 `BlockGrowEvent`） | 不长。甘蔗、仙人掌的年龄停在 15，下次随机刻再问。树苗长成树时拟写状态就是树苗自己。海龟蛋这一下不出声；嗅探兽蛋按放下时的算法重新排计划刻 |
| 57 | `BlockSpread` | 蔓延到别的格：草方块和菌丝、蘑菇、藤蔓长到邻格、紫颂花分叉、紫水晶母岩长芽、滴水石锥往下长或在下面长石笋（`source` 是长出这一节的尖端） | 目标格不变 |
| 58 | `LeavesDecay` | `LeavesBlock.randomTick` 掉落和移除之前 | 树叶留着，不掉落 |
| 59 | `BlockForm` | 降雨降雪结冰和积雪、混凝土粉末遇水（落地和邻格变化）、岩浆遇水变石头或黑曜石、遇蓝冰变玄武岩、铜的氧化、滴水石锥上方的泥巴滴干成黏土；雪傀儡留下雪层、冰霜行者结霜冰（Paper 的 `EntityBlockFormEvent`，`entity` 是雪傀儡或穿靴子的实体，其余情况为零） | 原方块留着；岩浆这一次也不流；泥巴这次不滴；雪傀儡、冰霜行者这一格不放 |
| 60 | `BlockFade` | 雪层和冰在亮处融化、霜冰逐级融化、干透的耕地变回泥土、离水的珊瑚死亡、被盖住的草方块和菌丝变回泥土、被盖住的菌岩变回下界岩、火在火刻里自己熄灭（站不住、被雨浇灭、烧尽）；海龟蛋、嗅探兽蛋和蛙卵孵化（拟写状态是空气；蛙卵站不住碎掉不算孵化，不经过本事件） | 原方块留着；霜冰照常排下一次融化，火这一刻的其余流程和熄灭了一样。不孵化时没有幼体；嗅探兽蛋和蛙卵按放下时的算法重新排计划刻，免得停在这一阶段 |
| 61 | `EntityChangeBlock` | 生物或玩家改一格（Paper 的 `EntityChangeBlockEvent`）：末影人拿起和放下方块、玩家和生物踩坏耕地、踩碎海龟蛋、蠹虫钻进方块和从方块里钻出、唤醒同伴时拆掉被虫蚀的方块、羊吃草、劫掠兽踩坏庄稼和撞开树叶、凋灵挨打后破坏周围方块、村民收割（这几种是官方的 `destroyBlock(pos, drop, 生物)`）、蜜蜂催熟作物、村民种地、兔子啃胡萝卜、僵尸等破门（Paper 另有 `EntityBreakDoorEvent`，这里并在本事件里）、着火的实体和玩家融化细雪、下落的方块落地放回方块、方块开始下落（沙子、沙砾、混凝土粉末、铁砧、龙蛋、脚手架、滴水石锥，`entity` 是刚构造还没进世界的下落方块实体）、下落的方块压碎蛙卵、船压碎睡莲（这条官方行为本分支一起补上了）、箭和三叉戟打碎紫颂花、饰纹陶罐和滴水石锥、水瓶药水浇灭火、蜡烛和营火（`entity` 是药水）、青蛙产卵、海龟下蛋。凋灵骷髅头和别的实体爆炸走 `BlockExplode`。狐狸摘甜浆果和发光浆果不经过本事件（照主线的决定维持不接）。给出实体、格、原状态和拟写状态 | 方块不变。末影人手里的方块留着；羊照常做吃草动作；蠹虫留在外面；兔子这一口不吃、不出声；破门的生物这次停手，门留着。下落的方块照 Paper：实体消失，走 `onBrokenAfterFall`（铁砧落地声这类），不放方块也不掉物品。方块开始下落被拒绝时方块留在原处，不生成实体。船这一刻跑两次方块效果，被拒绝的睡莲会被问两次。弹射物照样停下、落地。青蛙和海龟照样当作产过卵、下过蛋，海龟的下蛋声照放 |
| 62 | `BlockFertilize` | 骨粉催熟改完方块之后（玩家用骨粉、发射器、村民农夫）：宿主记下这次改动的所有格，按第一次写入的顺序放进格列表。`player` 是用骨粉的玩家，发射器和村民为零 | 列表里所有格写回原状态。监听器可以用 `set_event_blocks` 只保留一部分，删掉的格写回原状态。写回不再触发邻格更新。整次取消或列表删空时和「这里不能施肥」一样：玩家的骨粉不扣、不出粒子、这一下不算成功（接着试水下长海草那一步）；发射器走官方失败的路，骨粉留在格子里，发失败音效；村民农夫拿回那个骨粉。只删掉一部分格时照常扣骨粉、发粒子 |
| 63 | `MoistureChange` | `FarmBlock.randomTick` 改湿度之前（变湿和逐级变干；干透变泥土是 `BlockFade`） | 湿度不变 |
| 64 | `SpongeAbsorb` | 海绵吸水之前。宿主按官方的搜索先只读地算出要吸干的格放进格列表，监听器可以收窄 | 一格都不吸，海绵不变湿。收窄后只吸留下的格；吸掉一格会通知还干着的海绵，它会再搜一次、再发一次事件 |
| 65 | `CauldronLevelChange` | 炼药锅变化之前（Paper 的 `CauldronLevelChangeEvent`）：桶舀和倒、水瓶装和倒、洗染色物品、旗帜和潜影盒、着火的实体进锅、雨雪和滴水石锥灌锅。`reason` 是 `CAULDRON_*` 之一，`entity` 是玩家或着火的实体，自然灌锅为零 | 炼药锅不变；玩家的交互算成功但物品不变 |
| 66 | `BlockTeleport` | 龙蛋被点或被打、找到落点之后传送之前 | 这次不传送，也不再找别的落点 |
| 67 | `BlockIgnite` | 蔓延以外的点火（Paper 的 `BlockIgniteEvent`）：闪电放火、爆炸放火 `createFire`、小火球落地、末影水晶脚下的火、玩家用打火石或火焰弹生火或点着营火和蜡烛、发射器里的打火石生火或点着营火蜡烛、着火的弹射物点着营火和蜡烛。`cause` 是 `IGNITE_*`，`entity` 是闪电、爆炸的直接来源、火球、末影水晶、玩家或弹射物的主人，发射器和无来源的方块爆炸为零 | 这一格不点。玩家的打火石、火焰弹返回失败，不出声、不扣物品；发射器走官方失败的路，不扣耐久，发失败音效；随机数照取 |
| 68 | `TntPrime` | TNT 方块变成点燃的 TNT 之前（Paper 的 `TNTPrimeEvent`），只在 `tnt_explodes` 规则打开时分发。`cause` 是 `PRIME_*`：火烧到、红石信号、玩家用打火石或火焰弹、爆炸、着火的弹射物、发射器 | TNT 方块留着，不生成实体；玩家这一下返回失败、不扣物品；发射器走失败的路。例外是爆炸：TNT 已经被炸掉，拒绝时只是不生成点燃的 TNT。火烧到 TNT 时先问 `BlockBurn` 再问本事件 |
| 69 | `StructureGrow` | 树苗长成树、蘑菇长成大型蘑菇、菌长成大型菌之后（Paper 的 `StructureGrowEvent`）：随机刻和骨粉（玩家、发射器、村民）都经过这里。宿主记下地物这次写过的格（含被换成空气的树苗），按第一次写入的顺序放进格列表；`previous` 是长之前的树苗、蘑菇或菌，`bonemeal` 为 1 表示骨粉催的，`player` 是用骨粉的玩家。地物放不下、什么都没长成时不分发 | 列表里所有格写回原状态，树苗、蘑菇或菌回到原处。监听器可以用 `set_event_blocks` 只保留一部分，删掉的格写回原状态。写回不再触发邻格更新。骨粉催的树被拒绝时，骨粉照常扣（这一下骨粉成功了，只是树没长）；`BlockFertilize` 也在监听时，它看到的是树事件之后剩下的格 |
| 70 | `FluidLevelChange` | `FlowingFluid.tick` 里非源头的流体按邻格重算高度、结果和现在不同时，写入之前（Paper 的 `FluidLevelChangeEvent`）：变高、变低、变成下落的流体，或者干涸成空气。往别的格流仍是 `FluidFlow` | 这一格不变，不排下一次流体刻，这一刻也不再往外流（和 Paper 一样）；之后要等邻格变化重新排刻。`proposed` 只读，不能改成别的高度 |
| 71 | `BlockDispense` | 发射器按物品行为发出、投掷器往前面扔出一件物品之前（Paper 的 `BlockDispenseEvent`）。给出发射器的格、选中的格子、物品和数量、朝向；投掷器往容器里塞走 `InventoryMoveItem` | 什么都不发生：物品留在格子里，不出声、不冒烟、不发游戏事件，随机格子照样已经抽过 |
| 72 | `FurnaceBurn` | 熔炉、高炉、烟熏炉点火要消耗一个燃料之前（Paper 的 `FurnaceBurnEvent`）。`burn_time` 是官方算出的燃烧刻数，普通监听器可以用 `Api::set_event_amount` 改成 0 到 `i32::MAX` 之间的值 | 这个燃料不烧，炉子这一刻不亮。改成 0 和取消一样 |
| 73 | `BlockCook` | 熔炉类方块把原料烧成产物、营火烤好一件之前（Paper 的 `FurnaceSmeltEvent`、`BlockCookEvent`）。`station` 是 `COOK_*`，营火给出格子 | 熔炉：原料留着，进度照官方归零，燃料已经烧了（和 Paper 一样）。营火：这一格留着，下一刻再问 |
| 74 | `Brew` | 酿造台倒计时到零、把三格换成产物之前（Paper 的 `BrewEvent`） | 三格和材料都不变；倒计时已到零，下一刻照官方重新开始酿造并再消耗一次燃料 |
| 75 | `InventoryMoveItem` | 漏斗往前面的容器送一件、从上面的容器吸一件，漏斗矿车从上面吸一件，投掷器往前面的容器塞一件之前（Paper 的 `InventoryMoveItemEvent`）。实体容器给出实体句柄，`source_initiated` 区分送出和吸取。吸地上的物品实体不经过这里 | 这次不搬。漏斗冷却 8 刻后再试（Paper 同样），这期间不进入闲置睡眠；漏斗矿车下一刻再试；投掷器什么都不发生 |
| 76 | `NotePlay` | 音符盒被敲、被右键或收到红石信号、排下奏响的方块事件之前（Paper 的 `NotePlayEvent`）。`instrument` 按官方 `NoteBlockInstrument` 的顺序从零编号，`note` 是 0–24；`player` 是敲或右键的玩家，红石为零 | 不排方块事件、不出声，也不发 `NOTE_BLOCK_PLAY` 游戏事件；右键照样把音调高一格 |
| 77 | `BellRing` | 钟被玩家、弹射物、村民、红石或爆炸敲响之前（Paper 的 `BellRingEvent`）。`direction` 是敲击方向，没给方向时是钟的朝向 | 钟不响：不排方块事件、不出声、不让村民听到、不发游戏事件。玩家右键照官方仍算成功 |
| 78 | `BlockReceiveGameEvent` | 幽匿感测体、校频幽匿感测体、幽匿尖啸体在羊毛遮挡等官方判定都过了、记下一次振动之前；幽匿催发体收下一次死亡、吸走经验之前（Paper 的 `BlockReceiveGameEvent` 的子集，催发体在 Paper 是 `SculkBloomEvent`）。`game_event` 是游戏事件注册表编号，`x`、`y`、`z` 是事件源 | 这次不记候选，不触发；催发体不吸经验、不开花，死者照常掉经验 |
| 79 | `BlockExp` | 矿石、幽匿方块或刷怪笼被破坏、官方算出要掉的经验（含精准采集归零）且大于零之后，生成经验球之前（Paper 的 `BlockExpEvent`）。不可取消；普通监听器用 `Api::set_event_amount` 改成 0 到 `i32::MAX` 之间的值 | 不可取消，取消位被忽略。改成 0 时不掉经验 |
| 80 | `PortalCreate` | 火点着黑曜石框架生成下界传送门、实体穿过下界传送门时在对面建门、玩家进末地时补黑曜石平台之前（Paper 的 `PortalCreateEvent`）。`reason` 是 `PORTAL_*`；`min`、`max` 是要写的格的包围盒（含边框和平台下的黑曜石）。点火在持岛线程上分发；对面建门和末地平台是例外：它们在主循环把目标岛停下、交回之后，由主线程对那个岛的世界同步分发（回调仍只看到那个岛，同一时刻没有别的线程在改它），而且这两条路径拿不到穿门的实体，`entity` 恒为零 | 点火：不生成传送门，这团火当普通的火处理。对面建门：这次传送失败，和 Paper 一样。末地平台：不补平台，玩家照样传过去 |
| 81 | `BlockDropItem` | 方块被破坏、算出掉落物之后、生成物品实体之前（Paper 的 `BlockDropItemEvent`，Paper 只覆盖玩家挖掘，这里覆盖所有掉落路径）。`cause` 是 `DROP_*`：玩家挖掘（`player` 是挖的玩家）、爆炸（按格分发，在合并进爆炸总掉落之前；`entity` 是爆炸的直接来源，`player` 是间接来源的玩家）、实体破坏（`destroyBlock` 带实体，`entity` 是它）、方块逻辑（活塞、水流、失去支撑、树叶腐烂等 `dropResources`）。玩家放在容器里的东西、方块实体额外吐出的物品（熔炉的经验、唱片机的唱片等）不经过这个事件 | 不可取消；监听器改写或清空列表。改过后掉落按新列表逐个生成，每个物品照官方取三个位置随机数 |
| 82 | `CookStart` | 熔炉、高炉、烟熏炉在进度为零、开始烧下一件的那一刻（每件一次，含连续烧的第二件起），营火放上食物时，酿造台开始一轮酿造时，定下总刻数之前（Paper 的 `FurnaceStartSmeltEvent`、`CampfireStartEvent`、`BrewingStartEvent`）。`station` 是 `COOK_*`，酿造台是 `COOK_BREWING_STAND`；`item` 是原料、食物或材料；`total` 是官方算出的总刻数 | 不可取消；`set_event_amount` 改总刻数，范围 1 到 32767（容器数据包是短整数）。熔炉有人监听时进度为零的那一刻不睡眠，多真跑一刻 |
| 83 | `FurnaceExtract` | 玩家从熔炉、高炉或烟熏炉的菜单取出成品、按统计的配方生成经验球之前（Paper 的 `FurnaceExtractEvent`）。`experience` 是官方算出的经验：照 Paper，有人监听时把每条配方的经验（含小数那次随机数）先加总，交给监听方，再按改后的总量一次生成经验球；没人听时照官方逐条生成。方块被挖掉时吐出的经验不经过这个事件 | 不可取消；`set_event_amount` 改经验，0 表示不给 |
| 84 | `BrewingFuel` | 酿造台燃料用完、从燃料格吃一个烈焰粉之前（Paper 的 `BrewingStandFuelEvent`）。`uses` 是补上的次数（官方 20） | 烈焰粉不吃，燃料仍是零，下一刻再问；`set_event_amount` 可改补上的次数，范围 1 到 32767 |
| 85 | `InventoryPickupItem` | 漏斗方块（自己的吸取刻和物品落进漏斗两条路径）或漏斗矿车把一个地上的物品实体吸进自己之前（Paper 的 `InventoryPickupItemEvent`）。`cart` 是漏斗矿车，方块漏斗为零；`count` 是地上那一堆的数量，能吸进多少由容器决定。热路径：没人监听时每次只多一次位测试 | 这一件不吸、留在地上，接着看下一件；不设冷却，下次吸取时再问 |
| 86 | `BlockDispenseArmor` | 发射器把可装备物品（盔甲、头颅、鞍、狼铠、挽具等，按 `minecraft:equippable` 组件）穿到前面格子里的实体身上之前（Paper 的 `BlockDispenseArmorEvent`）。先过 71 `BlockDispense`；`slot` 是装备栏位编号 | 照 Paper 当成穿不上：不再试别的实体，走官方穿不上的路（盔甲类把物品扔出去，鞍和地毯失败） |
| 87 | `BlockShearEntity` | 发射器里的剪刀剪羊、哞菇、沼骸、雪傀儡或硫磺立方之前（Paper 的 `BlockShearEntityEvent`）。剪蜂巢走方块逻辑，剪拴绳不经过这里。要掉的东西先算好（剪毛战利品表各走自己的随机序列，提前算不改变世界随机源；硫磺立方是身上那块方块），普通监听器用 `Api::event_items` 读、`Api::set_event_items` 改写或清空，规则和 `BlockDropItem` 一样 | 这只当成剪不了，接着看下一只；都剪不了时发射器失败，剪刀不掉耐久 |
| 88 | `CrafterCraft` | 合成器收到红石信号、找到配方算出成品之后，发合成判据、亮起、吐出成品和消耗材料之前（Paper 的 `CrafterCraftEvent`）。成品用 `event_items` 读写，列表最多一堆 | 照 Paper 什么都不做：不亮、不吐、不扣材料，也不发失败音效。成品改成空列表时照常扣材料、吐剩余物，只是没有成品 |
| 89 | `CompostItem` | 玩家右键或漏斗往堆肥桶里放一件可堆肥物品，抽完要加几层之后、写入之前（Paper 的 `CompostItemEvent` / `EntityCompostItemEvent`）。`layers` 是官方抽出的层数（0 表示这次不加层），`set_event_amount` 改成 0 到 7。村民农夫在工作站堆肥不经过这个事件（村民的整批堆肥在实体阶段算好、落地时一次写入） | 玩家：物品不扣、不加层、不发 1500，右键返回失败（手上的东西不会被接着放下）。漏斗：物品已经进了堆肥桶，拒绝只是不加层；要挡住漏斗请拒绝 75 `InventoryMoveItem` |
| 90 | `SpawnerSpawn` | 刷怪笼（含刷怪笼矿车）或试炼刷怪笼构造好一只生物、通过全部生成检查之后，放进世界之前（Paper 的 `SpawnerSpawnEvent`、`TrialSpawnerSpawnEvent`）。`entity` 是还没进世界的生物，回调里查不到它；`trial` 区分两种刷怪笼 | 这一只不刷。普通刷怪笼接着试这一轮的下一只，这一轮一只都没刷成时倒计时不重置，和官方没刷成时一样；试炼刷怪笼这次不刷，不发火焰粒子，下一次照常再试 |
| 91 | `BeaconEffect` | 信标每 80 刻给范围内的玩家加效果之前，每个玩家的主效果、副效果各问一次（Paper 的 `BeaconEffectEvent`）。`effect` 是效果注册表编号 | 这个玩家这次不加这个效果。不能改效果、等级或时长 |
| 92 | `BlockDispenseLoot` | 宝库收下钥匙、算出奖励之后解锁之前，或试炼刷怪笼算出一轮奖励之后弹出之前（Paper 的 `BlockDispenseLootEvent`）。普通监听器用 `Api::event_items` 读奖励，用 `Api::set_event_items` 改写或清空，规则和 `BlockDropItem` 一样 | 宝库：拒绝或清空时和官方奖励为空一样，钥匙不扣、不记成领过奖、不解锁。试炼刷怪笼：这次不弹，也不发弹出事件，这名玩家照样从待发名单里去掉 |
| 93 | `VaultChangeState` | 宝库在不活动、活动、解锁、弹出四种状态之间切换、写方块之前（Paper 的 `VaultChangeStateEvent`）。`from`、`to` 是 `VAULT_*`；插钥匙解锁时 `player` 是那个玩家，别的切换为零 | 留在原状态，过了这一轮 20 刻的暂停再试。拒绝解锁时和奖励被拒绝一样，钥匙不扣 |
| 94 | `EntityReceiveGameEvent` | 监守者、悦灵这类实体监听者通过事件过滤（悦灵只听音符盒）和羊毛遮挡、要把一次游戏事件记成振动候选之前；`BlockReceiveGameEvent` 的实体侧，Paper 没有对应事件。`entity` 是听的生物，`source_entity` 是发出事件的实体或玩家，`event` 是游戏事件注册表编号。振动候选记下时就问，到达时不再问 | 这次不记候选：监守者不会因此生气或挖洞、悦灵不会因此记住音符盒。别的监听者照常 |
| 95 | `BlockDamage` | 生存或冒险模式的玩家开始挖一格（`START_DESTROY_BLOCK`），过了出生点保护、世界边界和冒险模式限制，敲过方块（`attack`）、算出第一下的进度之后，决定当场挖掉之前（Paper 的 `BlockDamageEvent`）。创造模式一下挖穿，不经过本事件；点的是空气也不经过。`face` 是点到的面，`item` 是主手物品，`insta_break` 是官方的判定（第一下进度到 1）。普通监听器用 `Api::set_event_amount` 写 1 让它当场挖掉、写 0 让它照常慢慢挖，只收 0 或 1 | 不开始挖：不记挖掘状态、不发裂纹，把这一格现在的状态发回客户端，和 Paper 一样 |
| 96 | `BlockDamageAbort` | 玩家挖到一半放弃（`ABORT_DESTROY_BLOCK`），清掉裂纹之后（Paper 的 `BlockDamageAbortEvent`）。太远时官方只在正在挖的情况下处理放弃，这时也发本事件；`item` 是主手物品 | 不可取消，只通知 |
| 97 | `BlockCanBuild` | 玩家或发射器用方块物品放方块，算出要放的状态和官方的能否放置判断之后（Paper 的 `BlockCanBuildEvent`）。普通方块是 `BlockItem.canPlace`（站得住、不被实体挡住；脚手架不要求站得住）；火把、告示牌、旗帜、头颅这类分立式和挂墙式的物品找到放得住的朝向之后再看是否被挡住，找不到朝向时不发本事件。`player` 在发射器放时为零，`state` 是要放的状态，`buildable` 是官方的判定。普通监听器用 `Api::set_event_amount` 写 0 或 1 改判定：写 1 时实体挡着、放不住也照样放 | 不可取消，只能改判定；判为不能放时这次放置失败，物品不扣 |
| 98 | `PlayerHarvestBlock` | 玩家右键收获，算出收获物之后、掉出来之前（Paper 的 `PlayerHarvestBlockEvent`）：空手摘熟透或半熟的甜浆果（`harvest/sweet_berry_bush`）、摘洞穴藤蔓的发光浆果（`harvest/cave_vine`）、用剪刀从满蜜的蜂巢或蜂箱剪下蜜脾。`hand` 是用的手，`state` 是收获前的状态。普通监听器用 `Api::event_items` 读收获物、`Api::set_event_items` 改写或清空，规则和 `BlockDropItem` 一样。玻璃瓶装蜂蜜换的是手里的物品，不经过本事件 | 什么都不发生：不掉东西、不出声、方块不变、剪刀不掉耐久，这次右键仍算成功，和 Paper 一样 |
| 99 | `PlayerShearEntity` | 玩家拿剪刀右键能剪的羊、哞菇、沼骸、雪傀儡或硫磺立方（拴着的先剪拴绳，不经过本事件），算好要掉的东西之后、剪之前（Paper 的 `PlayerShearEntityEvent`）。`hand` 是用的手，`tool` 是剪刀物品编号。掉落的读写和 87 一样。犰狳用刷子刷鳞甲不经过本事件 | 什么都不发生：不出声、不掉东西、剪刀不掉耐久，这次右键算 `PASS`，和 Paper 一样 |
| 100 | `PlayerFish` | 玩家拿钓鱼竿抛出浮漂之前（`state` 为 `FISH_CAST`，`hook` 为零），或收竿结算之前按 Paper 的先后只问一次：钩住实体 `FISH_CAUGHT_ENTITY`（`caught` 是那只实体）、咬钩时钓到东西 `FISH_CAUGHT_FISH`、浮漂在地上 `FISH_IN_GROUND`、空收 `FISH_REEL_IN`（Paper 的 `PlayerFishEvent`）。钓到东西时战利品已经算好，普通监听器用 `Api::event_items` 读、`Api::set_event_items` 改写或清空，规则和 `BlockDropItem` 一样；清空时不生成物品也不生成经验球。浮漂刻里还有三种状态，见下表 | 抛竿：不出声、不生成浮漂、不记统计。收竿：浮漂放回、仍挂在玩家身上，不拉实体、不掉东西、钓竿不掉耐久，收竿声照放，和 Paper 一样 |
| 101 | `PlayerBedEnter` | 玩家右键床、官方算完能不能睡（`result` 是 `BED_*`：能睡、不是时候、不安全、太远、被挡住、已经睡着或不在人世）之后，躺下、占床和设重生点之前（Paper 的 `PlayerBedEnterEvent`）。普通监听器用 `Api::event_amount` 读能不能睡（0 或 1），用 `Api::set_event_amount` 改：「不是时候」「不安全」改成 1 就照样睡下（Paper 的 `ALLOW`），能睡改成 0 就不睡也不提示（`DENY`），其余结果改了不起作用。床被别人占着、床在下界和末地爆炸都在问之前就结束，不触发 | 什么都不发生：不躺下、不占床、不设重生点、没有提示 |
| 102 | `PlayerBedLeave` | 睡着的玩家离开床、床的占用解除之前（Paper 的 `PlayerBedLeaveEvent`）。`forced` 是官方的 `wakeImmediately`：受伤、传送、换维度、退出为 1，自己起床和天亮为 0 | 只通知，不能取消 |
| 103 | `ExplosionPrime` | 实体引发的爆炸开始之前（Paper 的 `ExplosionPrimeEvent`），在发爆炸游戏事件、算射线、伤实体和毁方块之前，所以拒绝时这次爆炸什么都不发生。在实体自己的刻里决定爆炸的来源（TNT、TNT 矿车引信烧完或撞墙、苦力怕、硫磺方块怪、凋灵出生）在那一刻问，这需要精确驱动：登记本事件的岛，实体阶段退回精确驱动（见[实体事件和岛线程](#实体事件和岛线程)），回调拿到实体事件的访问权。在串行世界里决定的来源（恶魂火球和凋灵之首命中、末影水晶和 TNT 矿车受伤）在那里问，回调可以读本岛方块。`source_type` 是实体类型编号，`power` 是爆炸强度，`fire` 是会不会放火，都只读。风弹、重生锚、床和龙重生柱的爆炸不经过本事件（没有爆炸实体，或者不毁方块） | 爆炸不发生，爆炸源照 Paper：TNT、火球、凋灵之首照样消失；苦力怕留下，膨胀清零、熄掉点燃，重新计时；TNT 矿车留下，引信熄掉（-1），受伤触发的接着按普通伤害结算；末影水晶留下，这一下伤害返回假；硫磺方块怪不死、不松拴绳，引信熄掉；凋灵照常出生 |
| 104 | `EntityPortal` | 非玩家实体在下界传送门、末地传送门或末地折跃门里等够了、游戏层要把它（连同整棵骑乘树）送去目标维度或折跃之前（Paper 的 `EntityPortalEvent`）。`portal` 是 `PORTAL_*`，`to` 是目标维度句柄（折跃门是本维度）。末地返回主世界时带着没看过片尾玩家的实体和跨维度回主人身边的末影珍珠在问之前就按官方规则处理，不触发。玩家自己穿门走 `PlayerTeleport` 和 `ChangeDimension` | 实体留在原地；传送门冷却已经按官方设好，冷却过后再碰到传送门会再问一次 |
| 107 | `PlayerItemDamage` | 玩家物品按耐久附魔取完数、有正的扣减量且尚未写回时触发。`original` 是附魔前的扣减量，`Api::event_amount` 读附魔后的扣减量，`Api::set_event_amount` 可改为非负整数。创造模式、完全抵消和发射器内的物品不触发 | 本次不扣耐久，攻击、格挡和工具效果照常 |
| 108 | `PlayerItemBreak` | 耐久耗尽，物品数量减一后触发 | 只通知 |

107、108 的 `hand` 使用装备槽编号，主手、副手、脚、腿、胸、头依次为 `WEAR_MAIN_HAND`（0）到 `WEAR_HEAD`（5）。手持物品包括挖掘、近战、打火石、剪刀、刷子、钓竿、弓弩和三叉戟等。三叉戟投出前至少保留 1 点耐久，即使调高扣减量也不会用坏。装备损耗包括头盔单独受击、护甲受击、盾牌格挡、鞘翅滑翔、荆棘反伤和灵魂疾行。一次伤害可以触发多次，每个槽、每种损耗分别结算。装备在游戏层串行结算，回调能读主体玩家资料，不能读方块。单独登记这两个事件不改变实体并行度。

只要登记 100，整岛的实体阶段就退回精确驱动，与 103、109–114 相同，岛内失去实体并行，岛之间仍能并行。浮漂刻中的回调运行在浮漂所属岛，使用实体事件的访问权限。`hook` 是浮漂句柄，`caught` 为零，`hand` 取主人当前拿竿的手，双手都拿竿时取主手。

| 100 的浮漂状态 | 时点 | 取消效果 |
| --- | --- | --- |
| `FISH_LURED`（7） | 等待结束，已经抽出鱼游来的角度和 20–80 刻的接近时间 | 接近时间归零，下一次重新等待 |
| `FISH_BITE`（5） | 鱼到达浮漂，溅水声、粒子和 20–40 刻咬钩计时之前 | 跳过这次咬钩，浮漂不下沉，下一次重新等待 |
| `FISH_FAILED_ATTEMPT`（6） | 咬钩期结束，计时和咬钩标志已经清除 | 只通知，不能取消 |

除 `PortalCreate` 的对面建门和末地平台两条路径（见上表）外，这些事件全部在持岛线程上、方块真正写入的串行位置同步分发，事件所属岛由变化所在的格（爆炸取中心格）决定。按岛并行的实体刻只读方块，爆炸、生物改方块等写方块的效果在串行落地阶段执行，其中 100、103 的实体刻入口要求精确驱动，其余方块写入无需回退。玩家放置和破坏方块走玩家事件，不再触发这里的事件；玩家开始挖、放弃挖（95、96）、收获（98）、剪实体（99）、抛竿与收竿（100）、上床下床（101、102）以及后面的玩家事件由游戏层在持岛线程上经同一个边界分发，属于玩家动作，不涉及实体阶段；实体穿传送门（104）在实体阶段之后由游戏层的换维度流程串行分发。

没有监听时每个事件点只测一次本岛的监听位，不构造载荷，也不改变随机数的取法和次数。拒绝发生在本次随机数取完之后，被拒绝的变化不写方块、不发声音和粒子，其余逻辑照常。岛上有人登记方块逻辑里分发的方块事件时，该岛的计划刻、方块事件和方块实体阶段不用红石缓存：缓存命中会直接重放写入，绕过事件点。只由玩家动作、实体或游戏层换维度流程分发的事件（95、96、98–104、107、108）碰不到缓存重放，只登记它们时缓存照常可用。

方块事件回调可用 `read_block` 读本岛已加载的方块。写方块、需要完整玩家或岛的函数返回 `UNAVAILABLE`，可排 `run_at` 任务在下一刻处理。各类回调的权限见[同步能力表](#回调中的同步能力)。

#### 可编辑的事件数据

下面三组入口读取当前值，包含本监听器暂存的修改。对应事件和状态之外返回 `UNAVAILABLE`。只有成功返回的普通监听器才提交修改，后续监听器能读到已提交的值。观察监听器和失败返回的修改都会被丢弃。直接改事件记录里的数值或列表长度不会改写这些数据。

| 入口 | 适用事件 | 写入规则 |
| --- | --- | --- |
| `event_blocks`、`set_event_blocks` | 51 爆炸、62 骨粉、64 海绵、69 结构生长 | 只能保留当前列表里的格，不能重复。清空后不改任何格。爆炸射线可能选中空气格。开发包另有 `retain_event_blocks` |
| `event_amount`、`set_event_amount` | 72 燃烧刻数、79 方块经验、83 熔炉经验、107 耐久扣减量 | 0 至 `i32::MAX` |
| 同上 | 82 烧炼、营火或酿造总刻数，84 燃料补充次数 | 1 至 32767 |
| 同上 | 89 堆肥层数 | 0 至 7 |
| 同上 | 95 瞬间挖掘、97 允许放置、101 允许入睡 | 0 或 1 |
| 同上 | 115 实际修补量 | 0 至本次原定修补量 |
| `event_items`、`set_event_items` | 81 方块掉落、87 发射器剪取、88 合成器成品、92 奖励、98 采收、99 玩家剪取、100 钓获（仅 `FISH_CAUGHT_FISH`） | 每次写入的堆数不得超过当前堆数，空列表清空。每堆必须是有效的非空气物品，数量 1–99。与本监听器开始时同一位置编号相同的物品保留其组件，其他物品使用默认组件 |

值越界、列表扩长、格重复或不在列表内均返回 `INVALID`。格列表和物品列表的读取缓冲区容量不足时返回 `TOO_OLD`，同时写回所需元素数。

#### 事件编号总表

| 编号 | 事件 |
| --- | --- |
| 0–5 | `PlayerJoin`、`PlayerQuit`、`PlayerChat`、`PlayerCommand`、`BlockBreak`、`BlockPlace` |
| 6–11 | `BucketFill`、`BucketEmpty`、`UseBlock`、`UseAir`、`UseEntity`、`SignEdit` |
| 12–21 | `MoveBlock`、`MoveChunk`、`PlayerTeleport`、`ChangeDimension`、`PlayerRespawn`、`ChangeGameMode`、`PlayerDeath`、`PlayerHurt`、`FoodChange`、`ExperienceChange` |
| 22–26 | `InventoryClick`、`ContainerOpen`、`ContainerClose`、`ItemDrop`、`ItemPickup` |
| 27–31 | `EntitySpawn`、`EntityRemove`、`EntityHurt`、`EntityDeath`、`PlayerAttackEntity` |
| 32–37 | `ChunkDelivered`、`ChunkReclaimed`、`WeatherChange`、`TimeJump`、`WorldSave`、`DatapackReload` |
| 38–46 | `HeldSlotChange`、`ItemConsume`、`InventoryDrag`、`CraftResult`、`EntityTame`、`EntityBreed`、`ProjectileHit`、`TargetChange`、`EntityRide` |
| 47–50 | `ConsoleCommand`、`PreLogin`、`ServerListPing`、`PluginMessage` |
| 51–60 | `BlockExplode`、`PistonMove`、`FluidFlow`、`BlockBurn`、`FireSpread`、`BlockGrow`、`BlockSpread`、`LeavesDecay`、`BlockForm`、`BlockFade` |
| 61–70 | `EntityChangeBlock`、`BlockFertilize`、`MoistureChange`、`SpongeAbsorb`、`CauldronLevelChange`、`BlockTeleport`、`BlockIgnite`、`TntPrime`、`StructureGrow`、`FluidLevelChange` |
| 71–80 | `BlockDispense`、`FurnaceBurn`、`BlockCook`、`Brew`、`InventoryMoveItem`、`NotePlay`、`BellRing`、`BlockReceiveGameEvent`、`BlockExp`、`PortalCreate` |
| 81–90 | `BlockDropItem`、`CookStart`、`FurnaceExtract`、`BrewingFuel`、`InventoryPickupItem`、`BlockDispenseArmor`、`BlockShearEntity`、`CrafterCraft`、`CompostItem`、`SpawnerSpawn` |
| 91–104 | `BeaconEffect`、`BlockDispenseLoot`、`VaultChangeState`、`EntityReceiveGameEvent`、`BlockDamage`、`BlockDamageAbort`、`BlockCanBuild`、`PlayerHarvestBlock`、`PlayerShearEntity`、`PlayerFish`、`PlayerBedEnter`、`PlayerBedLeave`、`ExplosionPrime`、`EntityPortal` |
| 105–114 | `PlayerToggle`、`PlayerSwapHands`、`PlayerItemDamage`、`PlayerItemBreak`、`EntityPickupItem`、`EntityTeleport`、`EntityCombust`、`ItemDespawn`、`ItemMerge`、`EntityResurrect` |
| 115–118 | `PlayerItemMend`、`InventoryCreative`、`PlayerAnimation`、`EnchantItem` |
| 119–128 | `TradeSelect`、`PlayerTrade`、`StonecutterSelect`、`LoomSelect`、`PrepareResult`、`RecipeDiscover`、`RecipeBookClick`、`PrepareEnchant`、`LecternTake`、`BookEdit` |
| 129–130 | `PlayerMove`、`InventorySearch` |
| 131–136 | `ClientOptions`、`LocaleChange`、`ResourcePackStatus`、`PlayerInput`、`PlayerJump`、`PlayerKick` |
| 137–138 | `AdvancementCriterion`、`AdvancementDone` |
| 139 | `PlayerOpenSign` |
| 140 | `PlayerItemCooldown` |
| 141–142 | `PlayerLeashEntity`、`PlayerUnleashEntity` |
| 143 | `EntityUnleash` |
| 144 | `EntityPotionEffect` |
| 145–148 | `EntityKnockback`、`EntityDropItem`、`EntityToggleGlide`、`EntityToggleSwim` |
| 149–151 | `EntityInteract`、`PlayerItemFrameChange`、`PlayerNameEntity` |
| 152–156 | `PlayerRiptide`、`PlayerElytraBoost`、`PlayerArmorChange`、`PlayerSetSpawn`、`PlayerStopUsingItem` |
| 157–162 | `PotionSplash`、`LingeringPotionSplash`、`AreaEffectCloudApply`、`ExpBottle`、`FireworkExplode`、`EntityPlace` |
| 163–169 | `SheepDyeWool`、`SheepRegrowWool`、`SlimeSplit`、`CreeperPower`、`PigZap`、`StriderTemperatureChange`、`BatToggleSleep` |
| 170–176 | `PiglinBarter`、`VillagerCareerChange`、`VillagerAcquireTrade`、`VillagerReplenishTrade`、`HorseJump`、`EntityEnterLoveMode`、`EntitySpellCast` |
| 177–180 | `PlayerChangedMainHand`、`PlayerReadyArrow`、`PlayerVelocity`、`PlayerFlowerPotManipulate` |

不可取消、只能改数值或列表的是 79 `BlockExp`、81 `BlockDropItem`、82 `CookStart`、83 `FurnaceExtract`、97 `BlockCanBuild`；只通知的是 96 `BlockDamageAbort`、102 `PlayerBedLeave`、108 `PlayerItemBreak`。100 `PlayerFish` 的 `FISH_FAILED_ATTEMPT` 只读。其余 1.2 事件和钓鱼状态均可取消。

#### Paper 方块类事件覆盖对照

按 Paper 的方块包（`org.bukkit.event.block`、`io.papermc.paper.event.block`、`com.destroystokyo.paper.event.block`）以及其他包里和方块世界相关的事件逐个对照。

| Paper 事件 | 这里 |
| --- | --- |
| `BlockExplodeEvent`、`EntityExplodeEvent` | 51 `BlockExplode`（方块爆炸和实体爆炸合在一起，来源字段区分） |
| `BlockPistonExtendEvent`、`BlockPistonRetractEvent` | 52 `PistonMove`（`extending` 区分） |
| `BlockFromToEvent` | 53 `FluidFlow`（往别的格流）、70 `FluidLevelChange`（原地变高变低或干涸） |
| `FluidLevelChangeEvent` | 70 `FluidLevelChange` |
| `BlockBurnEvent` | 54 `BlockBurn` |
| `BlockIgniteEvent` | 55 `FireSpread`（火蔓延、岩浆点火）、67 `BlockIgnite`（其余点火原因） |
| `BlockGrowEvent` | 56 `BlockGrow`（含海龟蛋、嗅探兽蛋裂开） |
| `BlockSpreadEvent` | 57 `BlockSpread`（含幽匿蔓延） |
| `LeavesDecayEvent` | 58 `LeavesDecay` |
| `BlockFormEvent`、`EntityBlockFormEvent` | 59 `BlockForm`（`entity` 字段区分雪傀儡、冰霜行者） |
| `BlockFadeEvent` | 60 `BlockFade`（含海龟蛋、嗅探兽蛋、蛙卵孵化后消失） |
| `EntityChangeBlockEvent`、`EntityBreakDoorEvent` | 61 `EntityChangeBlock` |
| `BlockFertilizeEvent` | 62 `BlockFertilize` |
| `MoistureChangeEvent` | 63 `MoistureChange` |
| `SpongeAbsorbEvent` | 64 `SpongeAbsorb` |
| `CauldronLevelChangeEvent` | 65 `CauldronLevelChange` |
| `BlockTeleportEvent`（龙蛋） | 66 `BlockTeleport` |
| `TNTPrimeEvent` | 68 `TntPrime` |
| `StructureGrowEvent` | 69 `StructureGrow` |
| `BlockDispenseEvent`、`BlockPreDispenseEvent` | 71 `BlockDispense`（发出之前问一次，两者合一） |
| `FurnaceBurnEvent` | 72 `FurnaceBurn` |
| `BlockCookEvent`、`FurnaceSmeltEvent` | 73 `BlockCook`（熔炉三种和营火） |
| `BrewEvent` | 74 `Brew` |
| `InventoryMoveItemEvent` | 75 `InventoryMoveItem` |
| `NotePlayEvent` | 76 `NotePlay` |
| `BellRingEvent` | 77 `BellRing` |
| `BlockReceiveGameEvent`、`SculkBloomEvent` | 78 `BlockReceiveGameEvent`（感测体、尖啸体收振动；催发体收死亡、拒绝即不开花）；实体侧另有 94 `EntityReceiveGameEvent` |
| `BlockExpEvent` | 79 `BlockExp` |
| `PortalCreateEvent` | 80 `PortalCreate` |
| `BlockDropItemEvent`、`BlockBreakBlockEvent` | 81 `BlockDropItem`（所有掉落路径，`DROP_BLOCK` 对应方块被别的方块逻辑打掉） |
| `FurnaceStartSmeltEvent`、`CampfireStartEvent`、`BrewingStartEvent` | 82 `CookStart` |
| `FurnaceExtractEvent` | 83 `FurnaceExtract` |
| `BrewingStandFuelEvent` | 84 `BrewingFuel` |
| `InventoryPickupItemEvent` | 85 `InventoryPickupItem` |
| `BlockDispenseArmorEvent` | 86 `BlockDispenseArmor` |
| `BlockShearEntityEvent` | 87 `BlockShearEntity`（掉落可改） |
| `CrafterCraftEvent` | 88 `CrafterCraft` |
| `CompostItemEvent`、`EntityCompostItemEvent` | 89 `CompostItem`（玩家和漏斗放料）；村民把料倒进堆肥桶走 61 `EntityChangeBlock` |
| `SpawnerSpawnEvent`、`TrialSpawnerSpawnEvent` | 90 `SpawnerSpawn`（`trial` 区分） |
| `BeaconEffectEvent` | 91 `BeaconEffect` |
| `BlockDispenseLootEvent` | 92 `BlockDispenseLoot`（宝库、试炼刷怪笼奖励） |
| `VaultChangeStateEvent` | 93 `VaultChangeState` |
| `BlockBreakEvent`、`BlockPlaceEvent`、`BlockMultiPlaceEvent`、`SignChangeEvent`、`BlockDamageEvent`、`BlockDamageAbortEvent`、`BlockCanBuildEvent`、`PlayerHarvestBlockEvent` | 玩家发起，属于玩家事件的范围，不在本组世界事件里做。已有的是 4 `BlockBreak`、5 `BlockPlace`（含多格放置）、11 `SignEdit`、6/7 桶事件；挖掘进度对应 95 `BlockDamage`、96 `BlockDamageAbort`，能否放置对应 97 `BlockCanBuild`，右键收获对应 98 `PlayerHarvestBlock` |
| `BlockPhysicsEvent` | 不做，理由见下 |
| `BlockRedstoneEvent` | 不做，理由见下 |
| `BlockDestroyEvent` | 不做：它是所有非玩家 `destroyBlock` 的总入口，这里已按原因拆成 51、52、53、61 等事件，掉落统一走 81，再加一个总入口会让同一次破坏问两遍 |
| `BellResonateEvent`、`BellRevealRaiderEvent` | 不做：钟响之后 60 刻的袭击者高亮。钟响本身可以用 77 拒绝，拒绝后不会共振 |
| `TargetHitEvent` | 不做：标靶方块的红石输出属于红石电流一类 |
| `BeaconActivatedEvent`、`BeaconDeactivatedEvent`、`PlayerChangeBeaconEffectEvent` | 不做：信标激活只是状态通知，换效果走菜单；给效果可以用 91 拒绝 |
| `DragonEggFormEvent` | 不做：末影龙第一次死亡时放龙蛋，属于龙战流程，不是方块逻辑 |
| `VaultDisplayItemEvent` | 不做：宝库里转动的展示物品只是外观，不影响奖励 |
| `BlockFailedDispenseEvent` | 不做：发射器空了只发失败音效，没有可拦的变化 |
| `BlockLockCheckEvent`、`AnvilDamagedEvent` | 不做，容器上锁判定和铁砧耗损属于容器和物品栏事件 |
| `HopperInventorySearchEvent` | 130 `InventorySearch`，详见物品栏对照 |
| `EntityInteractEvent` | 149 `EntityInteract`，压力板和绊线。海龟蛋走 61 |
| 狐狸摘浆果（Paper 走 `EntityChangeBlockEvent`） | 不做，见 61 那一行 |

#### Paper 玩家、实体和物品栏事件对照

按 Paper 的 `org.bukkit.event.player`、`org.bukkit.event.entity`、`org.bukkit.event.vehicle`、`org.bukkit.event.inventory`、`org.bukkit.event.enchantment` 以及 `io.papermc.paper.event` / `com.destroystokyo.paper.event` 里的同类事件对照。方块类事件见上一张表。每刻每个实体或每个移动包都会经过的热路径优先复用已有判定。已接入的事件在无人监听时只测本地监听位。并行实体刻中需要同步裁定的事件一旦有人监听，该岛实体阶段就切到精确驱动，代价见[实体事件和岛线程](#实体事件和岛线程)。

**玩家**

| Paper 事件 | 这里 |
| --- | --- |
| `PlayerJoinEvent`、`PlayerQuitEvent` | 0 `PlayerJoin`、1 `PlayerQuit` |
| `AsyncPlayerPreLoginEvent`、`PlayerLoginEvent` | 48 `PreLogin` |
| `AsyncChatEvent`、`AsyncPlayerChatEvent` | 2 `PlayerChat`（另见[聊天格式](#聊天格式)） |
| `PlayerCommandPreprocessEvent`、`ServerCommandEvent` | 3 `PlayerCommand`、47 `ConsoleCommand` |
| `PaperServerListPingEvent`、`ServerListPingEvent` | 49 `ServerListPing` |
| `PlayerChannelEvent`、`PlayerRegisterChannelEvent` | 50 `PluginMessage` |
| `PlayerInteractEvent` | 8 `UseBlock`、9 `UseAir` |
| `PlayerInteractEntityEvent`、`PlayerInteractAtEntityEvent`、`PlayerArmorStandManipulateEvent` | 10 `UseEntity` |
| `PrePlayerAttackEntityEvent` | 31 `PlayerAttackEntity` |
| `PlayerBucketFillEvent`、`PlayerBucketEmptyEvent`、`PlayerBucketEntityEvent` | 6 `BucketFill`、7 `BucketEmpty`（含生物装桶） |
| `PlayerMoveEvent` | 129 `PlayerMove`，只关心跨格可用 12 `MoveBlock` 或 13 `MoveChunk` |
| `PlayerTeleportEvent`、`PlayerPortalEvent`、`PlayerChangedWorldEvent` | 14 `PlayerTeleport`、15 `ChangeDimension`（在换维度之前问，载荷里没有传送原因） |
| `PlayerRespawnEvent`、`PlayerPostRespawnEvent` | 16 `PlayerRespawn`（只通知，落点不能改） |
| `PlayerGameModeChangeEvent` | 17 `ChangeGameMode` |
| `PlayerDeathEvent` | 18 `PlayerDeath` |
| `EntityDamageEvent`（玩家受伤） | 19 `PlayerHurt` |
| `FoodLevelChangeEvent` | 20 `FoodChange` |
| `PlayerExpChangeEvent`、`PlayerLevelChangeEvent` | 21 `ExperienceChange`（变更前后的等级、点数和进度都在里面） |
| `PlayerDropItemEvent` | 25 `ItemDrop` |
| `EntityPickupItemEvent`（玩家）、`PlayerAttemptPickupItemEvent`、`PlayerPickupArrowEvent` | 26 `ItemPickup`（含可回收的箭） |
| `PlayerItemHeldEvent` | 38 `HeldSlotChange` |
| `PlayerItemConsumeEvent` | 39 `ItemConsume` |
| `PlayerLaunchProjectileEvent`、`ProjectileLaunchEvent`、`PlayerEggThrowEvent` | 27 `EntitySpawn` 的 `SPAWN_PROJECTILE`（拒绝就不发射）；鸡蛋孵小鸡是 43 `EntityBreed`（双亲为零） |
| `SignChangeEvent` | 11 `SignEdit` |
| `PlayerHarvestBlockEvent` | 98 `PlayerHarvestBlock` |
| `PlayerShearEntityEvent` | 99 `PlayerShearEntity` |
| `PlayerFishEvent` | 100 `PlayerFish`，包括抛竿、收竿、引诱、咬钩和鱼跑掉 |
| `PlayerBedEnterEvent`、`PlayerBedLeaveEvent` | 101 `PlayerBedEnter`、102 `PlayerBedLeave` |
| `PlayerToggleSneakEvent`、`PlayerToggleSprintEvent`、`PlayerToggleFlightEvent` | 105 `PlayerToggle`（见[玩家状态事件](#玩家状态事件)） |
| `PlayerItemDamageEvent`、`PlayerItemBreakEvent` | 107 `PlayerItemDamage`、108 `PlayerItemBreak`，覆盖手持物品和装备 |
| `PlayerItemMendEvent` | 115 `PlayerItemMend`，可取消或减少修补量 |
| `PlayerSwapHandItemsEvent` | 106 `PlayerSwapHands`（只能取消，不能改物品） |
| `PlayerAnimationEvent` | 117 `PlayerAnimation`，入站挥空包 |
| `PlayerJumpEvent` | 135 `PlayerJump`，可取消 |
| `PlayerInputEvent` | 134 `PlayerInput` |
| `PlayerKickEvent` | 136 `PlayerKick`，世界主动踢出后的只读通知 |
| `PlayerResourcePackStatusEvent`、`PlayerLocaleChangeEvent`、`PlayerClientOptionsChangeEvent` | 133 `ResourcePackStatus`、132 `LocaleChange`、131 `ClientOptions` |
| `PlayerAdvancementDoneEvent`、`PlayerAdvancementCriterionGrantEvent` | 138 `AdvancementDone`、137 `AdvancementCriterion` |
| `PlayerRecipeBookClickEvent` | 125 `RecipeBookClick` |
| `PlayerRecipeDiscoverEvent` | 124 `RecipeDiscover` |
| `PlayerTakeLecternBookEvent` | 127 `LecternTake` |
| `PlayerEditBookEvent` | 128 `BookEdit` |
| `PlayerOpenSignEvent` | 139 `PlayerOpenSign` |
| `PlayerItemFrameChangeEvent`、`PlayerNameEntityEvent` | 150、151 |
| `PlayerFlowerPotManipulateEvent` | 180 |
| `PlayerLeashEntityEvent`、`PlayerUnleashEntityEvent` | 141 `PlayerLeashEntity`、142 `PlayerUnleashEntity` |
| `EntityUnleashEvent` | 143 `EntityUnleash` |
| `PlayerItemCooldownEvent` | 140 `PlayerItemCooldown` |
| `PlayerRiptideEvent`、`PlayerElytraBoostEvent`、`PlayerArmorChangeEvent`、`PlayerSetSpawnEvent`、`PlayerStopUsingItemEvent` | 152–156 |
| `PlayerReadyArrowEvent`、`PlayerChangedMainHandEvent`、`PlayerVelocityEvent` | 178、177、179 |
| `PlayerStatisticIncrementEvent` | 不接：走路、游泳这类统计每刻都在加，是热路径 |


**实体**

| Paper 事件 | 这里 |
| --- | --- |
| `EntitySpawnEvent`、`CreatureSpawnEvent`、`ItemSpawnEvent`、`SpawnerSpawnEvent` | 27 `EntitySpawn`（`SPAWN_*` 原因）；刷怪笼另有 90 `SpawnerSpawn` |
| `EntityRemoveFromWorldEvent` | 28 `EntityRemove`，只通知 |
| `ItemDespawnEvent`、`ItemMergeEvent` | 112 `ItemDespawn`、113 `ItemMerge`，可取消。只有实际移除才会收到 28 |
| `EntityTransformEvent` | 新实体走 27 的 `SPAWN_CONVERSION`，旧实体走 28 的 `REMOVE_CONVERSION` |
| `EntityDamageEvent`、`EntityDamageByEntityEvent`、`EntityDamageByBlockEvent` | 29 `EntityHurt`（生物），玩家是 19 `PlayerHurt` |
| `EntityDeathEvent` | 30 `EntityDeath`（只通知） |
| `EntityExplodeEvent` | 51 `BlockExplode` |
| `ExplosionPrimeEvent` | 103 `ExplosionPrime` |
| `EntityTargetEvent`、`EntityTargetLivingEntityEvent` | 45 `TargetChange` |
| `EntityTameEvent` | 42 `EntityTame` |
| `EntityBreedEvent` | 43 `EntityBreed` |
| `ProjectileHitEvent` | 44 `ProjectileHit` |
| `EntityMountEvent`、`EntityDismountEvent`、`VehicleEnterEvent`、`VehicleExitEvent` | 46 `EntityRide` |
| `EntityChangeBlockEvent`、`EntityBreakDoorEvent` | 61 `EntityChangeBlock` |
| `EntityPortalEvent` | 104 `EntityPortal` |
| `EntityShootBowEvent` | 27 `EntitySpawn`（`SPAWN_PROJECTILE`）可以挡住射出的箭，不能改弓和箭的消耗 |
| `EntityPickupItemEvent`（生物） | 109 `EntityPickupItem`，登记它的岛实体阶段退回精确驱动；玩家拾取是 26 |
| `EntityTeleportEvent` | 110 `EntityTeleport`，实体自己的传送；命令传送实体没接 |
| `EntityCombustEvent`、`EntityCombustByBlockEvent`、`EntityCombustByEntityEvent` | 111 `EntityCombust`，覆盖来源见实体事件表 |
| `EntityResurrectEvent` | 114 `EntityResurrect`，含无物品时解除取消 |
| `EntityPotionEffectEvent` | 144 `EntityPotionEffect` |
| `EntityKnockbackEvent`、`EntityDropItemEvent`、`EntityToggleGlideEvent`、`EntityToggleSwimEvent` | 145–148 |
| `EntityRegainHealthEvent`、`EntityAirChangeEvent`、`EntityExhaustionEvent`、`EntityPortalEnterEvent`、`EntityInsideBlockEvent` | 不接：每刻每个实体都要过，是热路径 |
| `EntityInteractEvent` | 149 `EntityInteract`，压力板和绊线。海龟蛋走 61 |
| `SheepDyeWoolEvent`、`SheepRegrowWoolEvent`、`SlimeSplitEvent`、`CreeperPowerEvent`、`PigZapEvent`、`StriderTemperatureChangeEvent`、`BatToggleSleepEvent` | 163–169 |
| `PiglinBarterEvent`、`VillagerCareerChangeEvent`、`VillagerAcquireTradeEvent`、`VillagerReplenishTradeEvent`、`HorseJumpEvent`、`EntityEnterLoveModeEvent`、`EntitySpellCastEvent` | 170–176 |
| `ArrowBodyCountChangeEvent` | 还没有，待体表箭数的原版路径合并后再接入 |
| `PotionSplashEvent`、`LingeringPotionSplashEvent`、`AreaEffectCloudApplyEvent`、`ExpBottleEvent`、`FireworkExplodeEvent` | 157–161 |
| `EntityPlaceEvent` | 162 `EntityPlace` |

**物品栏**

| Paper 事件 | 这里 |
| --- | --- |
| `InventoryCreativeEvent` | 116 `InventoryCreative`，可取消 |
| `InventoryClickEvent` | 22 `InventoryClick`；创造模式物品栏直接设槽不触发，拖出丢弃走 25 `ItemDrop` |
| `InventoryDragEvent` | 40 `InventoryDrag` |
| `InventoryOpenEvent`、`InventoryCloseEvent` | 23 `ContainerOpen`、24 `ContainerClose` |
| `CraftItemEvent`、`SmithItemEvent` | 41 `CraftResult`（工作台、2×2、切石机、锻造台、织布机、砂轮、铁砧、制图台） |
| `EnchantItemEvent` | 118 `EnchantItem`，放行后再问 21 `ExperienceChange` |
| `InventoryMoveItemEvent`、`InventoryPickupItemEvent` | 75 `InventoryMoveItem`、85 `InventoryPickupItem` |
| `FurnaceBurnEvent`、`FurnaceSmeltEvent`、`FurnaceStartSmeltEvent`、`FurnaceExtractEvent` | 72、73、82、83 |
| `BrewEvent`、`BrewingStandFuelEvent` | 74、84 |
| `CrafterCraftEvent` | 88 |
| `PrepareItemCraftEvent`、`PrepareAnvilEvent`、`PrepareSmithingEvent`、`PrepareGrindstoneEvent`、`PrepareResultEvent` | 123 `PrepareResult`，含制图台，仅最终非空预览，可取消 |
| `PrepareItemEnchantEvent` | 126 `PrepareEnchant` |
| `TradeSelectEvent` | 119 `TradeSelect` |
| `PlayerTradeEvent` | 120 `PlayerTrade` |
| `PlayerStonecutterRecipeSelectEvent` | 121 `StonecutterSelect` |
| `PlayerLoomPatternSelectEvent` | 122 `LoomSelect` |
| `HopperInventorySearchEvent` | 130 `InventorySearch`，含漏斗矿车和投掷器 |

#### 邻格更新和红石电流为什么不做

Paper 的 `BlockPhysicsEvent`（每次邻格更新）和 `BlockRedstoneEvent`（红石电流强度变化）这里不提供。两者都在最热的串行路径上：一次活塞推动或红石线变化会触发成百上千次邻格更新，红石线还有自己的快速路径和红石缓存。即使没人监听时只多一次位测试，有人监听时也要对每次更新构造载荷、进出插件，而且该岛必须关掉红石缓存和红石线的批量传播，玩家建的红石机器会明显变慢。需要这类控制的插件可以在 52 `PistonMove`、61 `EntityChangeBlock`、76 `NotePlay` 等结果事件上拦，或者在 `run_at` 任务里按格检查。

### 玩家状态事件

移动、伤害、死亡、食物、经验和模式事件都在主体玩家的岛上同步执行。混合驱动中，由玩家刻、普通入站或岛任务触发时在岛线程执行。命令和跨维度落地由主控借岛执行。单线程驱动统一在主控执行。

137 `AdvancementCriterion` 在自然触发和命令授予尚未取得的判据前触发。取消只阻止这一条，保留后续触发机会，不计入命令成功数。138 `AdvancementDone` 是完成后、发奖励和公告前的只读通知，撤销后重新完成会再通知。没有判据的自动奖励只经过 138。进度键和判据名仅在回调中借用，玩家视图只读，无需切换实体驱动。

139 `PlayerOpenSign` 在放置或右键打开编辑器、登记编辑者前触发。`side` 和 11 相同。取消保留原有方块和编辑权记录，不发送打开界面包。提交文字仍走 11。监听使用方块回调，停用红石求值缓存，无需切换实体驱动。

140 `PlayerItemCooldown` 覆盖使用组件、吹角、破盾启动或替换的计时，含物品编号、刻数和最终生效的组键。取消只保留旧计时，原本发送冷却包的入口改发剩余时间，没有旧计时则为零。消耗、投掷、停止格挡等照常。每刻倒数和到期不触发。玩家视图只读，无需切换实体驱动。

141 `PlayerLeashEntity` 在玩家用绳、转拴到其他实体、栅栏或取回绳子前触发，`holder` 为新牵引者。替换旧绳只问 141。142 `PlayerUnleashEntity` 在玩家直接解开或剪断前触发，`holder` 为旧牵引者。两者按每根绳子独立决定，取消保留旧关系，不消耗也不掉落该绳。全部拒绝时不反向转移或继续空手解绳。监听使用方块回调，停用红石求值缓存，无需切换实体驱动。

143 `EntityUnleash` 只读，限实体刻中距离过远（`UNLEASH_DISTANCE`）、任一端不可交互（`UNLEASH_INVALID`）、加载后找不到原实体超过 100 刻（`UNLEASH_TIMEOUT`，牵引者为零）。不包括玩家操作、烟花或发射器剪绳。登记后整岛实体阶段使用精确驱动，岛内失去实体并行。

144 `EntityPotionEffect` 在玩家或生物状态变化前提供只读 `subject`、`previous` 和 `proposed`。缺失的效果用编号 -1 表示。首次施加 `POTION_ADD`、同种合并尝试 `POTION_UPDATE` 在免疫检查后，后者提供传入值，允许后仍按原规则决定是否覆盖或隐藏。`POTION_REMOVE` 是单项移除，`POTION_CLEAR` 按每个清除目标独立裁定。`POTION_EXPIRE` 和 `POTION_RESTORE` 在倒数后、移除或恢复隐藏层之前触发。取消保留原效果，已归零的当前层回到 1 刻，下刻再问，已发生的本刻效果不回滚。瞬时结算、加载存档和周期同步不触发。使用实体事件访问范围。登记后整岛实体阶段退回精确驱动，岛内失去实体并行。

136 `PlayerKick` 在已入服玩家收到世界侧踢出决定后、清理链路前，只读通知一次，先于 `PlayerQuit`。注册在进服时生效。只有监听者需要保留断开包的文本组件，`reason` 是原始网络 NBT 字节，不含帧长或包号，回调结束即失效。重复踢出、普通断线、登录拒绝、连接层自行断开和不经离服处理的停服不触发。该通知不能撤销踢出。

135 `PlayerJump` 在非乘客移动通过速度检查、开始模拟碰撞前触发。玩家原来落地、移动包未落地、目标高于上次有效位置三项同时成立才问一次，忽略传送确认。取消时校正到原位置，不提交跳跃冲量、统计和消耗，也不再询问 129。放行后即使后续碰撞或 129 拒绝位移，已发生的起跳仍然计入统计。

131–134 只读，仅在游戏阶段通知。设置包和当前设置不同时先发 131，语言字符串变化再发 132，之后提交设置。视距保留请求的有符号值，语言按原文借用。133 在连接进入游戏时缓存监听位，仅有监听时按玩家入站配额把回应送到岛，拒绝必需资源包仍由连接层断开。回应序号 0–7 依次是加载完成、拒绝、下载失败、接受、已下载、地址无效、重载失败、丢弃。134 比较输入低七位，从低到高为前、后、左、右、跳跃、潜行、疾跑，忽略保留位和重复输入。以上回调只借用当前玩家，无需切换驱动。

130 `InventorySearch` 在漏斗推送、漏斗或漏斗矿车上吸、投掷器送出时报告原查询结果，含未命中和已满的容器。先查方块，再按原逻辑抽取实体一次。`found` 表示命中，`container` 仅命中实体时非零。取消只阻止该方向的操作，包括未命中时的上吸掉落物或投掷器抛出。方块漏斗冷却 8 刻，仍可在本轮尝试另一方向。矿车车身拾取独立走 85。通过搜索后，实际搬运仍可用 75 单独取消。监听会增加每次搜索的同步回调，和其他方块监听一样停用红石求值缓存。搬运在串行写入阶段处理，无需整岛切换实体驱动。

129 `PlayerMove` 在玩家岛校验通过后、提交位置前触发，先于 12 和 13。每个非乘客普通移动包最多一次，含同格位移和单独转向。规范化后位置与朝向都不变的包合并忽略，单改落地标志、等待传送期间和传送确认不触发 129。取消后不再询问跨格事件，发原位置和原朝向的校正包，等待客户端确认。移动和传送目标均只读，避免绕过碰撞、区块归属及目的地加载校验。需要改道时取消，再在玩家任务里请求传送。监听会为每次实际变化同步进入插件，使用借用的玩家视图和栈上事件，无需切换实体驱动。

`MoveBlock`、`MoveChunk` 在玩家岛处理移动包时触发。只有位置通过碰撞校验且跨了方块，才检查监听位。跨区块时先通知跨方块监听器，放行后再通知跨区块监听器。两者均可取消，客户端会收到与移动校验拒绝相同的位置校正。同格移动和传送确认不触发这两个事件。

`ChangeGameMode` 在处理模式切换的线程上、模式和能力写入之前触发。取消会保留原模式，客户端不会收到模式更新。移动和模式回调可读主体身份和位置，需要完整玩家上下文的操作请提交给 `run_on_player`。

`PlayerToggle`（105）在玩家岛处理入站包时、状态写进服务端之前分发（Paper 的 `PlayerToggleSneakEvent`、`PlayerToggleSprintEvent`、`PlayerToggleFlightEvent` 合成一个）。`toggle` 是 `TOGGLE_SNEAK`（输入包里的潜行键）、`TOGGLE_SPRINT`（开始、停止疾跑）或 `TOGGLE_FLIGHT`（能飞的模式下开始、停止飞行），`state` 是新状态。只有状态真的要变时才问，重复的包不触发；服务端自己停掉疾跑（饿了、撞墙）不触发。取消时服务端状态不变：别人看到的潜行、疾跑标志不变；飞行被拒绝时把服务端的能力包发回去，客户端落回原来的状态。客户端自己的潜行和疾跑显示由客户端决定，和 Paper 一样不纠正。

`PlayerAnimation`（117）只在玩家岛收到 `punch` 包时触发。26.3 的挥空只有主手，取消会阻止这次挥手广播和攻击计时重置。使用物品、攻击实体和服务端主动播放的动画不重复触发。

`PlayerItemMend`（115）在玩家岛拾取经验球、随机选中一件损坏的修补装备后触发，无需切换实体驱动。`slot` 沿用 107 的槽号，`experience` 是这次可用经验，`original` 是不超过当前损坏值的修补量。可用 `set_event_amount` 将修补量设为 0 到 `original`。取消或改为零时，剩余经验全给玩家。调低时按实际修补量结算，余数给玩家，避免整数取整后再次挑中同一件。保持原量时按原版用剩余经验继续抽取。给玩家的部分照常经过 21，取消修补不会退回经验球。

`PlayerRespawn` 是只读通知，在负责落地的线程上借用落点所在的岛。出生点搜索延迟时，回调也等到实际定位、发送位置包后才发生。

`PlayerTeleport` 和 `ChangeDimension` 分别携带出发及目的维度和坐标。在实际处理传送的线程上借主体玩家触发。跨维度先发传送事件，放行后再发换维度事件。两者都可取消，玩家保留原位置。位置校正包和重生定位有各自的流程。

`PlayerHurt` 在玩家岛受伤判定时提供伤害类型和原始量，取消走现有拒绝路径。`PlayerDeath` 在确认死亡、发出死亡消息前只读通知。两个回调都只借到受伤链路中的玩家资料，可通过 `run_on_player` 安排需要完整玩家岛的操作。并行实体近战已经排出的附带效果（如中毒、额外击退）目前可能在伤害被取消后仍然生效。并行近战拒绝路径的修复正在进行。

监听器按优先级、插件装载序、插件内登记序执行。普通登记使用 `Registrar::event`。参数 `ignore_cancelled = true` 时跳过已经取消的事件。最后的 `Registrar::monitor` 在 SDK 层只收到只读事件。宿主给每个监听器一份独立的事件记录。只有可取消事件才采纳成功返回的普通监听器写回的取消位。另有三组[可编辑数据](#可编辑的事件数据)通过宿主入口提交。嵌套最多八层。

`Registrar::command("hello", 0, cookie)` 登记根字面量和可选的贪婪字符串参数。权限等级为 0 到 4。插件 `guard` 登记的命令也可写成 `/guard:hello`。遇到官方重名时使用带前缀的形式，插件间相同的短名由最先登记者取得。插件命令都在主控线程执行。玩家命令借用发起人的岛，控制台命令借用家岛，控制台的玩家句柄为零。`/plugins` 列出装载的插件。

### 实体击退、掉落与姿态

145–148 允许取消，字段只读。监听任一项，整岛实体阶段使用精确驱动。回调只访问事件快照。

145 在玩家或生物结算抗性、确定击退方向后提供有效力度和目标速度。取消保留旧速度，独立的伤害、受伤动画和已用随机数照常结算。力度不足、潜影贝不接受速度、直接推挤都不发。

146 在实体刻掉物、死亡战利品、剪毛和交互掉物等有明确来源的路径上逐堆询问。取消只跳过该堆生成，剪毛、死亡等原动作仍生效。展示框本体和展示品分开询问。画、坐垫、载具本体、下落方块落地失败、被弹回的箭、解绳、嗅探兽下蛋、治疗僵尸村民和铜傀儡变雕像时的装备、袭击者更换头盔也在内。闪电苦力怕击杀掉头颅时以受害者为来源，拒绝后仍消耗这次机会。玩家主动丢弃沿用原事件。方块掉物和容器倾倒不在此列。

147 在玩家开始或结束滑翔前、148 在玩家和溺尸切换游泳状态前各问一次。取消保留原状态，条件持续时下次更新重新判定。浸水和溅水独立更新。

### 触发方块与实体交互

149–151 均可取消，只读本岛已加载方块。触发和交互由持岛线程执行，不额外改变实体驱动。

149 在压力板统计时逐个询问符合触发条件的实体或玩家，取消只从本次计数排除它。普通板仅在初次按下时询问，测重板复查时重新统计。绊线仅在未通电且没有计划刻时询问接触者，取消不通电、不排复查。

150 的 `FRAME_INSERT`、`FRAME_ROTATE`、`FRAME_REMOVE` 对应玩家放入、旋转、击落展示品。取消保留框、物品和比较器输出。拆框、爆炸不算取物。151 在使用带自定义名的命名牌前提供目标和新名字（SNBT 文本组件，回调期借用），取消不设名、不标持久、不扣物品。

### 玩家装备、重生点与停止使用

152–156 在持岛线程读取玩家快照。152 在蓄力、环境和耐久检查通过后，扣耐久前提供手与激流力度，取消跳过本次自旋、扣损、声音和统计。153 在滑翔中使用烟花时提供手和数量，取消不解绳、不发射、不扣物品。

154 只读，装备同步时比较上次快照，护甲槽 2–5（脚、腿、胸、头）每槽至多一次。旧新物品编号相同也可能有组件差别。155 在床、锚和命令设置个人重生点前询问，取消保留原点，睡眠独立进行。命令只统计通过的目标。无效重生点清理、读档和全局出生点不触发。

156 只读，主动松手、中止、消耗完毕时报告开始使用的物品、手和已用刻数。释放武器时先结束使用再判断是否发射。切换物品导致中止也只报告一次。

### 药水、经验瓶、烟花和放置

157–162 可取消，字段只读。157–161 登记后整岛实体阶段走精确驱动。157、158 在命中判定和偏转之后，每瓶询问一次，提供投掷者和基础药水。取消跳过灭火、范围效果或云生成，仍落地、破碎、移除。159 每五刻按原判定逐个询问符合条件的目标，取消跳过该目标的效果、冷却登记、半径与时长消耗。

160 在破瓶和经验抽取之后，撒经验球之前询问。取消只跳过经验球。161 在烟花将爆炸时询问，取消仍移除火箭，跳过爆炸动画、游戏事件和伤害。162 由持岛线程在玩家放下船、矿车、盔甲架、末影水晶前询问，提供类型和位置，取消跳过生成与物品消耗。

### 生物状态变化

163–169 的字段只读，均可取消。为覆盖实体刻中的施法、死亡、雷击和 AI，登记任一项会让整岛实体阶段使用精确驱动。内部实体监听位从 32 位增至 64 位，独立于 ABI 编号，仍只读一个字。

163 玩家染色和施法染色前提供原色与新色，施法时玩家句柄为零。164 仅在剪过毛的羊进食时询问，取消保留剪毛状态，进食与幼羊成长照常。165 史莱姆等分裂时提供原尺寸和抽出的子代数，取消不生成子代，父代正常移除。166 取消雷击充能保留雷伤。167 非和平难度取消猪的雷击转化时保留原猪。168 炽足兽冷热变化和 169 蝙蝠休息状态变化均在真正切换时询问，取消保留原状态，不阻止其他伤害。

### 交易、骑乘、求爱和施法

170–176 均可取消，回调只读事件快照。170–173 和 176 会让整岛实体阶段使用精确驱动，174、175 由持岛线程在玩家输入时检查。

170 在抽取回报后、抛出前询问，取消不返回已经接受的金锭。171 拦截取得或失去职业，拒绝认领时保留候选工作点。172 对新生成的每笔交易询问一次，包括首次开窗、升级、地图回填和 AI 读取交易。173 仅对已有使用次数的交易询问，取消保留该笔使用次数，需求和当日补货时钟仍然推进。

174 仅对上鞍、正蓄力的马类起跳询问，取消不扬蹄、不发跳跃声，骆驼等冲刺不在内。175 取消时不进入 600 刻求爱状态，独立的喂食治疗仍可发生。176 在法术预热结束时询问，取消阻止施法效果与施法音，原冷却照常。法术 1–5 依次为召唤恼鬼、尖牙、染羊、隐身和致盲。

### 惯用手、弹药、速度和花盆

177 只读。收到客户端设置后，只有惯用手确实改变时通知，左 0、右 1。178–180 只提供事件快照，可取消，均不要求整岛切换精确驱动。

- 178 弓有效松手、弩装填选定弹药后各问一次，包含烟花和创造模式补出的箭。取消时不取弹、不装填、不射击。弩保持满蓄力且未装填时，下刻或松手前最后一次更新重试时会再询问。已装填的弩发射时不再问。
- 179 玩家击退在 145 放行后询问。音波、箭附加推力、重锤下砸和矛突进按各自的新速度询问。取消只拦这一笔速度和相应的运动包，伤害、消耗和下砸清零摔落距离照常。常规移动、追踪同步和爆炸包的击退不在内。
- 180 仅对有效种入、取出询问，给出坐标和前后方块状态。取消保留原盆，返回交互失败。

### 岛内方块监听位

岛内方块监听掩码内联存放两个 64 位字。第 0–63 位保持原意，第 64 位用于花盆交互（180），还剩 63 位。插件订阅编号、实体快照和取消规则都不变。绑定时汇总两个字，预先算出红石缓存是否可用。只订阅花盆交互仍允许缓存。

在 64 位 ARM 上，优化后的第 0、63、64 位检查和同字的移动与搜索联合检查各只加载一次。固定工作量 `block_subscription_cost` 在无插件时每轮查询五次，共 100 万轮。扩位前后交替运行九对，每次均为 0 命中、0 次分配。整进程退休指令中位数分别为 23009995 和 23012457，差 2462 条。另以 512 轮实测三组游戏路径，扩位前后交替两对，21 项分配计数逐项相同，扩位后两种空插件也一致。

### 145–180 的固定工作量核对

`action_path_allocations` 在同一线程上每条路径执行 512 轮。用加入事件前后的优化构建交替执行两次，断言姿态确实切换、压力板被压下、药水云记录命中、生物速度改变。下表是整条游戏路径的分配次数。改后分别加载两种空插件，计数也逐列一致。玩家效果和告示牌在三组中分别为 7690 和 513 次，首次取得插件租约不再分配锁存储。

| 路径 | 基线 | 改后 | 基线 | 改后 |
| --- | ---: | ---: | ---: | ---: |
| 惯用手交替 | 0 | 0 | 0 | 0 |
| 装备更换和重复同步 | 1278 | 1278 | 1278 | 1278 |
| 退出游泳并开始滑翔 | 1536 | 1536 | 1536 | 1536 |
| 玩家推力和运动包 | 1034 | 1034 | 1034 | 1034 |
| 压力板接触和药水云实体刻 | 9929 | 9929 | 9929 | 9929 |
| 生物击退 | 513 | 513 | 513 | 513 |

`hot_dispatch_bench` 给 145–180 各登记一个空回调，每项每轮 1000000 次，十一轮各自分配 0 次。下表按编号列出单次分发的中位数，不含事件构造、访问世界、整岛切换驱动的耗时。

| 编号 | 按编号顺序的单次耗时（ns） |
| --- | --- |
| 145–148 | 13.36、13.11、13.24、13.25 |
| 149–151 | 12.85、12.77、12.90 |
| 152–156 | 12.67、12.86、12.91、12.64、12.44 |
| 157–162 | 13.00、13.51、14.57、13.64、12.90、12.71 |
| 163–169 | 21.57、12.94、13.43、13.61、13.22、13.68、13.66 |
| 170–176 | 24.95、12.93、12.98、16.66、13.59、14.12、13.20 |
| 177–180 | 12.78、12.78、13.03、14.39 |

### 137–144 的固定工作量核对

`status_path_allocations` 在同一线程上给每条路径执行 512 轮。先用相同的实体标识预热掉落物索引，再重放实体随机种子，最后确认 512 份断绳掉落物都已登记。无监听时，增量按基线与改后版本交替两次比较。以下为一次 64 位优化构建实测，计数包含游戏路径自身的分配。

| 路径 | 基线 | 改后 | 基线 | 改后 |
| --- | ---: | ---: | ---: | ---: |
| 物品栏触发进度并撤销 | 1963540 | 1963540 | 1963540 | 1963540 |
| 山羊角冷却 | 2584 | 2584 | 2584 | 2584 |
| 玩家效果施加与到期 | 7690 | 7690 | 7690 | 7690 |
| 告示牌编辑器 | 513 | 513 | 513 | 513 |
| 生物效果施加与清除 | 5637 | 5637 | 5637 | 5637 |
| 创造玩家系绳与解绳 | 2058 | 2058 | 2058 | 2058 |
| 牵引者消失后断绳 | 292 | 292 | 292 | 292 |

`hot_dispatch_bench` 给 137–144 各登记一个空回调，分别执行 1000000 次，单次分发耗时按编号为 12.92、13.13、12.78、12.35、13.18、12.57、13.13、13.63 ns，各自分配 0 次。这里仅计分发，构造事件、访问世界和整岛切换驱动的代价另计。

### 回调耗时和慢回调日志

每种回调每 32 次抽 1 次计时，计的是自身耗时，嵌进来的别的插件回调扣掉。插件快照里的累计耗时是抽中的乘 32 的估算，次数是精确值。

岛每开 32 刻结一次窗。窗里该插件抽中的回调自身耗时之和 S，就是这 32 刻里它每刻耗时的估算平均：每次抽中代表 32 次回调，再除以 32 刻，两个 32 抵消。S 进剖析器报告的 `plugin callbacks` 段，一窗一条样本。S 超过 2 ms 记 debug，超过 10 ms 记 warn，日志带插件、岛名和被压下的窗数。岛名是维度路径加维度里的编号，维度的家岛写成 `home`，例如 `overworld/home`、`the_nether/3`；还没分到编号的岛按所在维度的家岛记。每个插件每分钟最多一条，这一分钟里被压下的窗并进下一条，级别取其中最慢的一窗。debug 级别没打开时，debug 的窗不占配额。

这样定的后果：

- 每刻只回调几次的插件不会因为某一刻恰好抽中而被放大 32 倍。每刻一次、每次 0.3 ms 的插件，S 约为 0.3 ms。
- S 不小于窗里任何一次抽中回调的实测值。抽中的单次回调自己超过门槛时一定会记。
- 没抽中的单次尖峰（31/32 的机会）不会被记；持续偏慢的插件在一两个窗内就会被记到。
- 回调算在发生时上下文所属的岛上，主控借岛执行的命令和事件也算进那个岛；世界命令和独占任务算进主控为它临时合并的那个岛。全局任务、启停回调和异步任务没有所属的岛，不进窗，仍然计入插件快照的累计耗时。岛拆分时新岛从空窗开始，未满的窗丢弃。

没抽中的回调不多做任何事。抽中时多一次把耗时记给所属岛的原子加法，每次结窗遍历一遍插件。

## 上下文与调度

### 回调中的同步能力

| 回调 | 玩家资料 | 方块读写 | 需要完整玩家的同步函数 | 容器格完整物品复制和写回 |
| --- | --- | --- | --- | --- |
| `PlayerJoin`、`PlayerKick`、`PlayerQuit`、`PlayerChat`、`PlayerCommand`、`BlockBreak`、`UseAir`、`UseBlock`、`UseEntity`、`SignEdit`、`PlayerRespawn`、`InventoryClick`、`ContainerOpen`、借发起人岛的插件命令、本岛任务 | 本岛玩家 | 本岛已加载区块 | 本岛玩家可用 | 本岛已加载的容器 |
| 世界命令、独占任务 | 全服玩家 | 全服已加载区块 | 全服玩家可用 | 全服已加载的容器 |
| `BlockPlace`、`BucketFill`、`BucketEmpty` | 方块世界中的玩家视图 | 本岛已加载区块 | 本岛玩家返回 `UNAVAILABLE` | `UNAVAILABLE` |
| 152–156、177、`AdvancementCriterion`、`AdvancementDone`、`PlayerItemCooldown`、`ClientOptions`、`LocaleChange`、`ResourcePackStatus`、`PlayerInput`、`PlayerJump`、`PlayerMove`、`MoveBlock`、`MoveChunk`、`PlayerTeleport`、`ChangeDimension`、`ChangeGameMode`、`PlayerToggle`、`PlayerHurt`、`PlayerDeath`、`FoodChange`、`ExperienceChange`、`ContainerClose`、`ItemDrop`、`ItemPickup`、`HeldSlotChange`、`PlayerSwapHands`、`ItemConsume`、`InventoryDrag`、`CraftResult`、`TradeSelect`、`PlayerTrade`、`StonecutterSelect`、`LoomSelect`、`PrepareResult`、`RecipeDiscover`、`RecipeBookClick`、`PrepareEnchant`、`LecternTake`、`BookEdit`、`EnchantItem`、`PlayerAnimation`、`InventoryCreative`、`PlayerItemMend`、107 和 108 的装备路径 | 主体玩家 | `UNAVAILABLE` | 主体玩家返回 `UNAVAILABLE` | `UNAVAILABLE` |
| `EntityTame`、`EntityBreed`、`ProjectileHit`、`TargetChange`、`EntityRide`、109–114、143–148、157–161、163–176、178–180 以及实体刻内的 100、103 | `UNAVAILABLE` | `UNAVAILABLE` | `UNAVAILABLE` | `UNAVAILABLE` |
| 世界方块事件 51–99、130、139、141–142、149–151、162 和同一边界的 100 抛竿与收竿、101–104 的串行入口、107 和 108 的手持工具路径 | `UNAVAILABLE` | 只读本岛已加载区块，写入 `UNAVAILABLE` | `UNAVAILABLE` | `UNAVAILABLE` |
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

`claims` 示例是领地保护：用 `BlockExplode` 把领地里的格从爆炸列表里去掉，用 `FireSpread`、`BlockBurn` 挡住往领地里烧的火和岩浆点的火，用 `PistonMove` 挡住领地外的活塞把方块推进、拉出领地或打掉领地里的方块，领地里的活塞照常工作。领地从插件目录的 `config.toml` 读，每个 `[[claim]]` 给维度和闭区间的 `min`、`max`；没有配置文件时保护主世界 X/Z 0 到 15 的整列。用 `cargo build --release -p mc-bamboo-plugin-example --example claims` 编译，清单和示例配置在 `examples/claims/`。

`presentation` 示例显示侧栏击杀数、Tab 页眉和 Boss 栏倒计时，`permissions` 示例是从配置读取节点的权限提供者，`network` 示例演示通道收发、登录名单、MOTD、异步任务和随插件数据包。三者的构建与安装见[插件作者入门教程](plugin-guide.md)。

## 行为对照

`BAMBOO_TEST_PLUGIN=noop` 登记保留实体并行度的空监听器（排除上表中要求精确驱动的事件），按相同配置与无插件比较。`noop-precise` 登记全部事件，与精确驱动无插件比较。两组分别用 `noop-cancel-attack` 和 `noop-cancel-spawn` 验证门槛会捕获拒绝。两种空监听都通过静态描述符装载，并在每次全局任务中安排下一刻的空任务。测试插件不发布命令根。`BAMBOO_TEST_PLUGIN=noop-cancel-chat` 是同一门槛的负对照，它会取消聊天。用后者运行 `chat_reaches_everyone_in_the_world_including_the_sender` 时，应当观察到缺少聊天帧，测试失败。`noop-cancel-air` 取消对空气使用，`a_lily_pad_lands_on_the_water_in_view` 应报告睡莲未放置。

## 与初稿的偏离

- `on_disable` 返回 `Status`。装载时另传带尺寸前缀的 `LoadInfo`，目录无法表示为 UTF-8 时跳过该插件。
- 单岛关服超时而岛未归还时，跳过插件停用并保留现有存盘时限。混合模式按派工票据撤销新回调和上下文权限，已进入的原生回调自行返回。关服时还有回调未归还的插件保留资源，日志记下插件和回调，其余插件照常逆序停用。
- 方块放置使用一处通用放置检查，在实际位置和拟放状态确定之后、首次方块写入之前。它覆盖脚手架延伸与双格植物的上格清理，方块层只接收调用方的检查函数。
- 桶在最终作用格加独立的中性写入前检查，缺省走原有逻辑。
- 容器事件约定为打开可取消、关闭只读。26.3 的 `handleContainerClose` 无条件执行 `doCloseContainer`，清理菜单并切回玩家背包。
- 全局写的下一刻上限适用于按时交回的岛。慢岛与判死岛沿用现有的全局效果交回规则。
