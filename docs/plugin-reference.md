# 插件接口速查

面向 C ABI 1.4 开发版，组件契约是 WIT 1.4.0。标题带「1.4」的几节是这一版新加的，还没接到组件的几个只有原生插件能看到，展开的卡片上标着「仅原生」。按任务查找宿主函数，按游戏行为查找[事件和字段](https://wjz-p.github.io/Bamboo/plugins.html)。第一次写插件可先看[开发包和安装教程](plugin-guide.md)或[完整示例](#从进服到延迟问候)。

这里列的是底层接口。写新的 Rust 插件先看[高层写法](plugin-kit.md)，那边没包到的再用 `server.api()` 调这里的函数。

用底层写法时，原生 Rust 在 `on_load` 中用 `let api = registrar.api();` 取得 `Api`，可把它存在插件里。下文的 `player` 和 `entity` 是当前回调的句柄，`dim` 是维度句柄，`pos` 是整数方块坐标。示例是独立的调用片段，`?` 代表向上传递错误：从回调里返回的错误只算这一次没做成，宿主记日志，插件照常工作。玩家离线、区块卸载这类可预期的情况，想接着做后面的事就在回调内处理。

WASM Rust 在 `load` 中登记，运行时用 `bamboo_wasm::api` 模块。组件示例中的 `api::` 指 `bamboo_wasm::api`，`item` 是物品副本，`key` 是已声明的持久键。下表以 `BambooHostTable` 的字段名索引，另见 [C 头文件](../crates/mc-bamboo-plugin-abi/include/bamboo_plugin.h)、[组件 WIT](../plugins/wasm-host/wit/1.4.0/plugin.wit)和[回调权限表](plugin-api.md#回调中的同步能力)。

## 日志与注册

`registrar` 只在加载时用于注册。`user` 是插件自选的 64 位标记，宿主调用对应回调时原样传回。命令名不写玩家敲的第一个斜杠，要 `//set` 就登记 `/set`，见[命令叫什么](plugin-api.md#参数命令和补全)。日志可用 `let logger = registrar.logger();` 取得的对象输出。

| 接口 | 作用 | 原生 Rust 调用 | 参数、返回与注意事项 |
|---|---|---|---|
| `log` | 写一行插件日志 | `logger.log(abi::LOG_INFO, "ready")` | 传日志级别和文本，原生直接返回 `Status`。组件使用 `api::log`，单行上限 4,096 字节。 |
| `listen` | 订阅事件 | `registrar.event(abi::PLAYER_JOIN, abi::NORMAL, false, 1)?` | 依次为事件编号、优先级、是否跳过已取消事件、回调标记。普通监听进入 `on_event`，只读观察用 `registrar.monitor`。 |
| `command` | 注册简单命令 | `registrar.command("home", 0, 2)?` | 名称、最低 OP 等级、回调标记。`on_command` 收到发送者和未解析的参数文本。名称 1–64 个字符，不能有空白、控制字符和 `§`。重名时短名字归先来的，`/插件ID:home` 永远能用。 |
| `command_tree` | 注册带类型参数的命令树 | `registrar.command_tree(scope, nodes)?` | `scope` 决定执行位置。节点指定父节点、参数类型、执行和补全标记。命令和子命令的名字规则同 `command`，参数名不限。解析后进入 `on_parsed_command`。 |
| `permission_node` | 声明权限节点 | `registrar.permission_node("home.use", 0)?` | 节点名与默认最低 OP 等级 0–4。名字 1–255 字节，不能有空白和控制字符。无外部提供者时按此等级判断。 |
| `permission_provider` | 接管玩家权限查询 | `registrar.permission_provider(3)?` | 标记交给 `on_permission`。全服只能有一个提供者，重复登记返回 `REFUSED`。需要支持并发查询。 |
| `permission_tree` | 给命令树逐节点指定权限 | `registrar.command_tree_with_permissions(scope, nodes, permissions)?` | 权限数组和节点等长。`None` 沿用等级，指定节点名时等级填 0。执行时检查从根到当前节点的权限。 |
| `has_permission` | 查询玩家是否有权限 | `api.has_permission(player, "home.use")?` | 返回布尔值。查询在线玩家，跨岛时可读取名单快照。无提供者时未知节点返回假。 |

Rust 高层写法读配置用 `app.config`，旧写法用 `settings::load::<T>(&path, include_str!("../default.toml"))?`：没有就写出默认的，升级时补上新选项，服主写的不动。返回值的 `notes()` 是该写进日志的几句。自己解析的用 `settings::add_new_options`。见[配置文件](plugin-guide.md#配置文件)。

## 回调范围与调度

`delay` 和 `period` 的单位是游戏刻。延迟任务通过 `on_task` 执行，目标失效时由 `on_retired` 收尾。需要跨刻保存目标时优先取 UUID，避免长期缓存本次回调借到的对象。详见[上下文与调度](plugin-api.md#上下文与调度)。

| 接口 | 作用 | 原生 Rust 调用 | 参数、返回与注意事项 |
|---|---|---|---|
| `context_kind` | 查询当前回调能访问的范围 | `api.context_kind()?` | 返回主控、本岛、世界、单玩家、单实体、方块事件或放置上下文编号。进入嵌套回调后重新查询。 |
| `owns_chunk` | 检查已加载区块的归属 | `api.owns_chunk(dim, pos.x >> 4, pos.z >> 4)?` | 本岛或世界回调使用。传区块坐标，返回布尔值，不触发加载。 |
| `game_tick` | 读取全局游戏刻 | `api.game_tick()?` | 返回有符号 64 位刻数，可作时间标记。各岛的实际推进进度可能不同。 |
| `run_global` | 在主控安排一次任务 | `api.run_global(20, 1)?` | 延迟刻数和标记。主控回调不持有各岛的方块和完整玩家状态。 |
| `run_at` | 在目标区块所属岛执行 | `api.run_at(dim, chunk_x, chunk_z, 1, 2)?` | 传维度、区块 X/Z、延迟和标记，到期重新定位归属。不会代替加载票。 |
| `run_on_player` | 跟随玩家执行 | `api.run_on_player(api.player(player)?.uuid, 20, 3)?` | 按 UUID 调度，适合把受限回调中的玩家操作延后。任务收到届时的玩家句柄。 |
| `run_on_entity` | 跟随非玩家实体执行 | `api.run_on_entity(uuid, 1, 4)?` | 按 UUID 跨岛和维度定位。目标确认消失后转入退役回调。 |
| `run_exclusive` | 安排独占世界任务 | `api.run_exclusive(1, 5)?` | 主控等齐各岛后进入世界上下文。全服等待该回调完成，只适合短操作。 |
| `run_async` | 提交后台任务 | `api.run_async(6)?` | 通过标记关联后台工作。避免直接访问游戏世界，将结果调度回主控或目标岛。 |
| `schedule` | 安排可取消的单次或重复任务 | `api.schedule(plan, 42)?` | `TaskPlan` 指定主控、区块、玩家或实体。首次至少延迟一刻，周期为 0 时只执行一次。返回任务 ID。 |
| `cancel_task` | 取消自己提交的任务 | `api.cancel_task(task_id)?` | 返回是否取消成功。可以在任务内部调用，已开始的本次执行会继续。 |
| `acquire_chunk_ticket` | 申请临时区块加载票 | `api.acquire_chunk_ticket(dim, chunk_x, chunk_z)?` | 返回票句柄。区块异步加载，拿到票后仍要检查交付和归属。加载票不保证区块参与模拟。 |
| `release_chunk_ticket` | 释放自己的加载票 | `api.release_chunk_ticket(ticket)?` | 同一位置可能有多张票。可重复释放自己的票，其他插件的票返回 `NOT_OWNED`。 |
| `world_stats` | 读取全服统计 | `api.world_stats()?` | 在世界命令或独占任务中读取玩家、非玩家实体和已交付区块的计数。 |
| `island_random` | 取得岛内伪随机数 | `api.island_random()?` | 返回 `u64`。不同插件和岛各用独立游标，不推进游戏的随机源。 |
| `island_value` | 读取岛内临时值 | `api.island_value(7)?` | 按插件和槽号区分。Rust 可用 `IslandLocal<T>` 封装。数据仅在当前实例运行期间有效。 |
| `set_island_value` | 写入岛内临时值 | `api.set_island_value(7, "ready")?` | 写入槽号和文本。两套 SDK 均接受完整 `u64` 槽号。需要跨重启保留时使用持久键。 |

## 玩家状态与背包

`player_info` 和 `player_name` 读取玩家视图。生命、食物、经验、效果和背包操作需要完整玩家访问权。受限事件中可先取得 UUID，再调用 `run_on_player`。详见[玩家状态](plugin-api.md#玩家状态与显示)。

| 接口 | 作用 | 原生 Rust 调用 | 参数、返回与注意事项 |
|---|---|---|---|
| `player_info` | 读取玩家资料 | `api.player(player)?` | 返回 UUID、维度、坐标和游戏模式。需要显示名称时另用 `player_name`。 |
| `player_name` | 读取玩家名称 | `api.player_name(player)?` | 返回玩家名字符串。跨会话关联同一玩家时用 UUID。 |
| `health` | 读取玩家当前生命值 | `api.health(player)?` | 返回 `f32`。玩家句柄来自回调，非玩家实体用 `entity_health`。 |
| `set_health` | 修改玩家生命值 | `api.set_health(player, 10.0)?` | 范围为 0 到最大生命，写 0 会触发死亡结算。已死亡或变更被否决时可返回 `REFUSED`。 |
| `food` | 读取饥饿和饱和度 | `api.food(player)?` | 返回食物等级与饱和度，修改前可先保存当前值。 |
| `set_food` | 修改饥饿和饱和度 | `api.set_food(player, food)?` | 传入完整 `Food`，同时提供等级和饱和度。变更可能被事件监听器否决。 |
| `experience` | 查询经验 | `api.experience(player)?` | 返回等级、累计点数和当前等级内的进度。 |
| `set_experience` | 设置经验 | `api.set_experience(player, xp)?` | `Experience` 包含等级、累计点数和进度。进度大于等于 0 且小于 1。 |
| `set_game_mode` | 切换游戏模式 | `api.set_game_mode(player, 1)?` | 生存 0、创造 1、冒险 2、旁观 3。成功后同步玩家能力和名单。 |
| `effect` | 查询一个状态效果 | `api.effect(player, effect_id)?` | 传效果注册编号。返回剩余刻数、等级和标志，无此效果时返回 `NOT_FOUND`。 |
| `add_effect` | 施加状态效果 | `api.add_effect(player, effect)?` | 玩家和生物句柄都行。`MobEffect` 中等级从 0 开始，持续时间用刻，−1 表示无限。生物免疫、已有更强的同种效果或被监听器拒绝时返回 `REFUSED`。 |
| `remove_effect` | 移除状态效果 | `api.remove_effect(player, effect_id)?` | 传效果注册编号，-1 清掉全部（1.4）。未生效时返回 `NOT_FOUND`，编号不对 `INVALID`。 |
| `inventory_slot` | 读取背包格摘要 | `api.inventory_slot(player, 0)?` | 快捷栏 0–8，主背包 9–35，护甲 36–39，副手 40。返回种类和数量，空格数量为 0。 |
| `set_inventory_slot` | 写入背包格摘要 | `api.set_inventory_slot(player, 0, value)?` | `Item` 只含种类和数量。同种保留组件，换种使用默认组件。多格同时改变用 `commit_slots`。 |
| `request_teleport` | 申请玩家传送 | `api.request_teleport(player, destination, yaw, pitch, 7)?` | 传位置、朝向和标记。成功表示请求已登记。到达后进入 `on_task`，被替换、取消或离线时进入 `on_retired`。骑着东西的先下坐骑，坐骑留在原地。 |
| `kick` | 提交断开连接请求 | `api.kick(player, "服务器维护")?` | 可从全局或其他岛提交，不在线返回 `NOT_OWNED`。由连接所属线程向该玩家发送文本原因。 |

## 消息、聊天与显示

消息、标题、动作栏、声音和粒子在哪种回调里都能发给任何在线玩家，对方在别的岛上也送得到，不在线返回 `NOT_OWNED`。修改聊天内容只在 `PlayerChat` 普通监听器中生效。观察者用于读取最终结果。详见[聊天格式](plugin-api.md#聊天格式)。

| 接口 | 作用 | 原生 Rust 调用 | 参数、返回与注意事项 |
|---|---|---|---|
| `message` | 发送系统消息 | `api.message(player, "欢迎加入")?` | 玩家句柄为 0 时广播。人在别的岛上也送得到，不在线或编造的编号返回 `NOT_OWNED`。纯文本用 `message`，JSON 文本组件用 `message_json`。 |
| `show_dialog` | 打开原版对话框 | `api.show_dialog(player, &dialog.to_string())?` | 仅本岛或世界上下文的单个玩家，禁止广播。传入原版内联对话框 JSON（最多 65535 字节），例如 type 为 minecraft:multi_action，带 title 和非空 actions。命令以玩家身份执行。 |
| `open_chest` | 打开只读虚拟箱 | `api.open_chest(player, "菜单", &slots, page)?` | slots 为 9–54 格的整行 Option<ItemCopy>，None 留空，显示副本不会写入背包。标题是纯文本，page 是插件自定义 u64 标记。返回 i32 窗口号，不替换其他插件或真实容器。要能放取东西、收 Shift 和数字键，用 1.4 的 `open_window`。 |
| `chest_user` | 识别自己打开的窗口 | `api.chest_user(player, click.container)?` | 返回 open_chest 时的标记。非本插件窗口、旧窗口及其他容器返回 NOT_FOUND；监听 InventoryClick 时应跳过而不是传播该错误。 |
| `finish_chest` | 完成一次虚拟箱点击 | `api.finish_chest(player, click.container, "/help")?` | 仅限自己窗口的有效 InventoryClick，每次最多接受一次。空串只关闭，否则须为带斜杠的玩家命令，最长 256 字节。事件未取消且插件仍启用才关窗并进入正常玩家命令流程。 |
| `title` | 在屏幕中央显示标题 | `api.title(player, "准备", "倒计时 3 秒")?` | 依次传玩家、主标题和副标题。 |
| `action_bar` | 在快捷栏上方显示提示 | `api.action_bar(player, "已进入保护区")?` | 传玩家和短文本，适合临时状态提示。 |
| `sound` | 在玩家位置播放声音 | `api.sound(player, sound_id, 1.0, 1.0)?` | 使用声音注册编号（`registry_id(abi::REGISTRY_SOUND, "entity.player.levelup")`）、音量和音高。后两项须为有限非负数。 |
| `particles` | 在玩家位置显示粒子 | `api.particles(player, "minecraft:flame", 12)?` | 选项字符串使用游戏粒子命令语法，最后一个参数是数量。 |
| `chat_replace` | 用系统消息替换本条聊天 | `api.replace_chat("消息已处理")?` | 原消息进入取消状态。JSON 版本用 `replace_chat_json`。后续监听器可以清除取消位。 |
| `chat_decorate` | 套用已有聊天类型 | `api.decorate_chat("minecraft:emote_command", None, None)?` | 传已同步的类型注册名、可选发送者和目标 JSON 组件。要求目标的类型须提供目标。 |
| `chat_decorate_inline` | 自定义本条消息的装饰 | `api.decorate_chat_inline(definition, None, None)?` | 定义 JSON 要含 `chat` 与 `narration`，二者的参数列表都要包含 `content`。保留签名正文。 |
| `tab_header_footer` | 设置 Tab 列表页眉页脚 | `api.set_tab_header_footer(player, Some(header_json), None)?` | 前后两个参数是可选 JSON 组件。主控按提交顺序应用。 |
| `tab_display_name` | 设置列表显示名 | `api.set_tab_display_name(player, Some(name_json))?` | 使用 JSON 组件。传 `None` 恢复默认显示名。 |

## 实体查询与操作

这组接口针对非玩家实体。优先在持有完整岛的任务中调用。只借到事件主体时可读取事件中的身份与位置快照，进一步操作可用 `run_on_entity`。详见[实体服务](plugin-api.md#实体服务)。

| 接口 | 作用 | 原生 Rust 调用 | 参数、返回与注意事项 |
|---|---|---|---|
| `entity_by_uuid` | 按持久身份定位实体 | `api.entity_by_uuid(uuid)?` | 按 UUID 查找本岛可见的实体，返回当前句柄。 |
| `entity_by_id` | 按运行时编号定位实体 | `api.entity_by_id(runtime_id)?` | 传本次运行的实体编号，返回本岛句柄。跨重启应保存 UUID。 |
| `entity_subject` | 读取身份与位置 | `api.entity_subject(entity)?` | 返回句柄、UUID、类型和位置。WASM 的名称是 `entity_subject_of`。 |
| `entity_velocity` | 读取三轴速度 | `api.entity_velocity(entity)?` | 玩家和实体句柄都行。返回 `Velocity`，各轴以格每刻为单位。 |
| `set_entity_velocity` | 设置三轴速度 | `api.set_entity_velocity(entity, velocity)?` | 玩家和实体句柄都行，冲刺、击飞、跳跃板用它。每轴须为 −10 到 10 之间的有限值。推玩家会先问 `PlayerVelocity`，被拒绝返回 `REFUSED`。 |
| `set_entity_position` | 在当前岛移动实体 | `api.set_entity_position(entity, destination)?` | 目标位置须已加载且属于本岛。玩家传送使用 `request_teleport`。 |
| `set_entity_type` | 转换实体类型 | `api.set_entity_type(entity, type_id)?` | 传实体类型注册编号，保留运行时编号和 UUID。存在骑乘关系或涉及末影龙分体时可能被拒绝。 |
| `entity_health` | 读取活体生命值 | `api.entity_health(entity)?` | 只适用于活体，返回 `f32`。玩家用 `health`。 |
| `set_entity_health` | 设置活体生命值 | `api.set_entity_health(entity, 8.0)?` | 传入目标生命值，写 0 走致死伤害流程。 |
| `entity_ai` | 查询单个生物是否启用 AI | `api.entity_ai(entity)?` | 返回 NoAI 的反值。需要持有该实体所在岛，非生物返回 REFUSED。 |
| `set_entity_ai` | 开关单个生物的原版 AI | `api.set_entity_ai(entity, false)?` | true 恢复原版 AI，false 设置 NoAI。不是自定义寻路，也不会冻结物理。实体事件只有快照时，先按 UUID 用 run_on_entity 调度。拒绝死亡生物、盔甲架和假人。 |
| `entities_in` | 按范围和类型查非玩家实体 | `api.entities_in(area, Some(type_id))?` | `None` 匹配全部非玩家类型。按位置筛选，返回按句柄升序的 `EntitySubject` 快照。选区需完全持有，最多 16 个区块列、4,096 个候选、256 条结果，超限返回 `REFUSED`。 |
| `raycast_entity` | 检测未被方块遮挡的首个实体 | `api.raycast_entity(from, to, entity)?` | 同维度线段，最长 64 格。末参数排除一个句柄，0 表示不排除。返回 `Option<abi::EntityHit>`，含主体、交点、距离。越过未持有区块返回 `NOT_OWNED`。[规则与示例](plugin-api-1.3.md#范围查询与射线) |
| `entity_target` | 读取生物的攻击目标 | `api.entity_target(zombie)?` | 返回 `Option<abi::AttackTarget>`。检查 `kind` 区分 `ATTACK_TARGET_PLAYER` 和 `ATTACK_TARGET_MOB`，`entity` 是当前句柄，`uuid` 可跨刻保存。无有效目标返回 `None`。仅持岛时可用。 |
| `set_entity_target` | 按 UUID 指定攻击目标 | `api.set_entity_target(zombie, target_uuid)?` | 用目标选择器的生物都行：僵尸类、骷髅类、蜘蛛、苦力怕、末影人、灾厄村民、恶魂、狼、铁傀儡等。由大脑驱动的（村民、猪灵、监守者、旋风人等）、末影龙和不打人的动物返回 UNAVAILABLE。目标玩家或生物必须与它同维度且归当前回调持有。跨岛 NOT_OWNED，目标不存在或死亡 NOT_FOUND，无效目标 INVALID，不支持的主体或受限回调 UNAVAILABLE，TargetChange 否决 REFUSED。重复指定不重发。 |
| `clear_entity_target` | 清除生物当前目标 | `api.clear_entity_target(zombie)?` | 可由 TargetChange 否决。已空则成功，不阻止 AI 以后重新选敌。[行为和示例](plugin-api-1.3.md#生物的攻击目标) |
| `entity_name` | 读取自定义名称 | `api.entity_name(entity)?` | 返回文本组件的 JSON 表示。 |
| `set_entity_name` | 设置或清除名称 | `api.set_entity_name(entity, name_json)?` | 传 JSON 文本组件。空字符串用于清除。 |
| `entity_tags` | 列出实体标签 | `api.entity_tags(entity)?` | 返回 JSON 字符串数组的文本。这里查询实体自身的标签。 |
| `set_entity_tag` | 增删一个实体标签 | `api.set_entity_tag(entity, "arena", 1)?` | 最后传 1 添加、0 删除。 |
| `spawn_entity` | 在本岛生成实体 | `api.spawn_entity(type_id, location)?` | 传支持的类型注册编号和本岛已加载的位置。成功返回新实体句柄。 |
| `remove_entity` | 永久移除实体 | `api.remove_entity(entity)?` | 删除后停止使用这个句柄。若需要死亡结算，先核对活体伤害接口的语义。 |
| `ride_entity` | 上下坐骑 | `api.ride_entity(entity, vehicle)?` | 第一个句柄为乘客，第二个为坐骑，传 0 表示下坐骑。两个都要是实体，传玩家返回 `NOT_OWNED`。 |

## 属性、装备与战斗

以下入口同时支持原生和 WASM。`target` 使用 `abi::DataTarget::player(player)` 或 `abi::DataTarget::entity(entity)`。`id` 是 `REGISTRY_ATTRIBUTE` 的注册编号。事件专用入口只在受伤回调可用，其余要求持有目标所在岛。见[数值、权限和完整示例](plugin-api-1.3.md#属性与战斗)。

| 接口 | 作用 | 原生 Rust 示例 | 约束 |
|---|---|---|---|
| `attribute` | 读取基础值和生效值 | `api.attribute(target, id)?` | 返回 base、value、default_base、min、max 和 modifiers。类型不具备该属性时返回 NOT_FOUND。 |
| `set_attribute_base` | 设置基础值 | `api.set_attribute_base(target, id, 32.0)?` | 只收属性范围内的有限数。更新同步标记，保留现有修饰符。 |
| `reset_attribute_base` | 还原基础值 | `api.reset_attribute_base(target, id)?` | 按玩家或当前生物种类的默认值还原。 |
| `attribute_modifier` | 读取自己的临时修饰符 | `api.attribute_modifier(target, id, "elite")?` | 不存在返回 NOT_FOUND。 |
| `set_attribute_modifier` | 添加或替换自己的临时修饰符 | `api.set_attribute_modifier(target, id, "elite", bonus)?` | 同名覆盖，跨刻生效，不写入存档。每个插件每项属性最多 32 条。 |
| `remove_attribute_modifier` | 移除自己的临时修饰符 | `api.remove_attribute_modifier(target, id, "elite")?` | 只影响本插件命名空间。不存在返回 NOT_FOUND。 |
| `clear_attribute_modifiers` | 清除自己在一项属性上的加成 | `api.clear_attribute_modifiers(target, id)?` | 返回移除条数，保留其他插件、装备和原版加成。 |
| `equipment_drop_chance` | 查询生物装备槽掉率 | `api.equipment_drop_chance(entity, abi::EQUIP_HEAD)?` | 返回未经附魔和死亡条件调整的槽位基础值。 |
| `set_equipment_drop_chance` | 设置生物装备槽掉率 | `api.set_equipment_drop_chance(entity, abi::EQUIP_HEAD, 0.25)?` | 0 至 1 为基础概率，2 为原版保证掉落标记，实际掉落仍受死亡条件等规则影响。 |
| `reset_equipment_drop_chance` | 重置生物装备槽掉率 | `api.reset_equipment_drop_chance(entity, abi::EQUIP_HEAD)?` | 恢复原版默认 0.085。 |
| `mob_flags` | 读取生物行为标志 | `api.mob_flags(entity)?` | 按位检查持久化、捡取、静音、无重力、无敌和发光标志。 |
| `set_mob_flag` | 切换一项生物行为 | `api.set_mob_flag(entity, abi::MOB_GLOWING, true)?` | 一次只允许一个 MOB_* 位。 |
| `air_supply` | 读取氧气值 | `api.air_supply(target)?` | 允许 -20 到 32,767。 |
| `set_air_supply` | 设置氧气值 | `api.set_air_supply(target, 200)?` | 允许 -20 到 32,767。 |
| `freeze_ticks` | 读取冻结刻数 | `api.freeze_ticks(target)?` | 允许 0 到 140。原版环境仍会继续更新。 |
| `set_freeze_ticks` | 设置冻结刻数 | `api.set_freeze_ticks(target, 80)?` | 允许 0 到 140。原版环境仍会继续更新。 |
| `fire_ticks` | 读取剩余燃烧刻数 | `api.fire_ticks(target)?` | 写入 0 到 32,767，0 熄火。读取保留原版负数免火计时。 |
| `set_fire_ticks` | 设置剩余燃烧刻数 | `api.set_fire_ticks(target, 60)?` | 写入 0 到 32,767，0 熄火。读取保留原版负数免火计时。 |
| `damage_cooldown` | 读取伤害冷却 | `api.damage_cooldown(target)?` | 允许 0 到 1,200 刻。 |
| `set_damage_cooldown` | 设置伤害冷却 | `api.set_damage_cooldown(target, 10)?` | 允许 0 到 1,200 刻。 |
| `absorption` | 读取吸收生命值 | `api.absorption(target)?` | 写入范围由当前 max_absorption 限制。 |
| `set_absorption` | 设置吸收生命值 | `api.set_absorption(target, 2.0)?` | 写入范围由当前 max_absorption 限制。 |
| `fall_distance` | 读取累计摔落距离 | `api.fall_distance(target)?` | 写入 0 到 20,000,000 的有限距离。 |
| `set_fall_distance` | 设置累计摔落距离 | `api.set_fall_distance(target, 0.0)?` | 写入 0 到 20,000,000 的有限距离。 |
| `is_grounded` | 查询是否着地 | `api.is_grounded(target)?` | 读取当前物理状态。 |
| `hurt_ticks` | 读取受伤动画剩余刻数 | `api.hurt_ticks(target)?` | 和伤害冷却分开计算。 |
| `last_damage` | 读取上次伤害比较值 | `api.last_damage(target)?` | 用于伤害冷却比较，可能和实际扣血不同。 |
| `eye_location` | 读取眼睛位置 | `api.eye_location(target)?` | 返回带维度的坐标，可作为射线起点。 |
| `entity_bounds` | 读取世界坐标碰撞箱 | `api.entity_bounds(target)?` | 返回各轴最小和最大坐标。 |
| `player_exhaustion` | 查询饥饿消耗度 | `api.player_exhaustion(player)?` | 读取食物系统累积的消耗度。 |
| `set_player_exhaustion` | 设置饥饿消耗度 | `api.set_player_exhaustion(player, 3.0)?` | 范围 0 到 40，后续由食物系统结算。 |
| `event_damage` | 读取当前伤害 | `api.event_damage()?` | 只在支持的受伤回调有效，包含前序监听器提交的改动。 |
| `set_event_damage` | 修改当前伤害 | `api.set_event_damage(3.5)?` | 仅采纳成功的普通监听器修改。0 到 1,000,000，拒绝非有限数。 |
| `damage_source` | 查询此次伤害的来源 | `api.damage_source()?` | 区分直接命中者和造成者，可查询原始伤害与可编辑标志。 |

## 生物寻路与自定义 AI

[导航策略、执行时机与示例](plugin-api-1.3.md#导航与行为)

| 接口 | 作用 | 原生 Rust 示例 | 约束 |
|---|---|---|---|
| `can_navigate_to` | 测试可达性 | `api.can_navigate_to(entity, point, 0)?` | 在当前岛执行有预算的路径搜索，不改变已有路线。 |
| `navigate_to` | 开始寻路 | `api.navigate_to(entity, point, 1.0, 0, 200)?` | 返回节点数。失败保留旧路线，速度为移动速度倍率。 |
| `navigation` | 查看导航进度 | `api.navigation(entity)?` | 包含状态、终点、节点数、下一个节点、剩余刻数和速度。 |
| `navigation_node` | 读取路径节点 | `api.navigation_node(entity, 0)?` | 零起始下标，越界返回 NOT_FOUND。 |
| `stop_navigation` | 停止插件导航 | `api.stop_navigation(entity)?` | 放弃自己的路线，恢复原版决策。 |
| `pause_navigation` | 暂停插件导航 | `api.pause_navigation(entity)?` | 保留节点，暂停计时和移动指令。 |
| `resume_navigation` | 恢复插件导航 | `api.resume_navigation(entity)?` | 从自己的暂停位置继续。 |
| `set_navigation_speed` | 调整行进速度 | `api.set_navigation_speed(entity, 1.25)?` | 无需重新规划。范围 0.05 到 4。 |
| `set_home` | 设置返航点 | `api.set_home(entity, point)?` | 按插件隔离，仅接受所属岛已加载的位置。 |
| `home` | 读取返航点 | `api.home(entity)?` | 未设置返回 NOT_FOUND。 |
| `clear_home` | 删除返航点 | `api.clear_home(entity)?` | 不会取消已经出发的路线。 |
| `return_home` | 发起返航 | `api.return_home(entity, 1.0, 1, 200)?` | 和 navigate_to 共用规划预算，返回节点数。 |
| `look_at` | 朝向坐标 | `api.look_at(entity, point)?` | 交给原版视线控制器，按转头速度旋转。 |
| `mob_jump` | 请求跳跃 | `api.mob_jump(entity)?` | 交给跳跃控制器，受地面、液体及物理状态影响。 |
| `add_goal` | 注册自定义 AI 目标 | `api.add_goal(entity, 2, 5, 42)?` | 最后一项是插件的 user 编号。获选时在 on_task 收到实体句柄和编号。 |
| `goal` | 读取自定义目标 | `api.goal(entity, 42)?` | running 表示此刻在所有已启用目标中胜出。 |
| `set_goal_enabled` | 启停自定义目标 | `api.set_goal_enabled(entity, 42, false)?` | 停用会让出优先权，保留登记。 |
| `set_goal_priority` | 调整目标优先级 | `api.set_goal_priority(entity, 42, 1)?` | 数字越小越优先，同级按插件装载序和编号决定。 |
| `remove_goal` | 移除自定义目标 | `api.remove_goal(entity, 42)?` | 只移除本插件的目标，旧调度不会唤醒同号的新目标。 |
| `goal_count` | 统计本插件目标 | `api.goal_count(entity)?` | 包括已暂停的目标。 |
| `clear_goals` | 清除本插件的目标 | `api.clear_goals(entity)?` | 返回移除数，不影响其他插件的目标。 |

## 世界时钟、天气与边界

[世界写入与快照时序](plugin-api-1.3.md#世界与观察者)适用于两套 SDK 的以下接口。

| 接口 | 作用 | 原生 Rust 示例 | 约束 |
|---|---|---|---|
| `world_clock` | 读取世界时钟 | `api.world_clock(dim)?` | 读取该维度默认时钟，时间和服务器游戏刻独立。 |
| `set_world_time` | 设置绝对时间 | `api.set_world_time(dim, 6000)?` | 由主控按提交顺序应用，发生跳变时发送 TimeJump。 |
| `add_world_time` | 增减世界时间 | `api.add_world_time(dim, 1200)?` | 在主控当前时间上累加，最低为 0。 |
| `set_clock_rate` | 设置时间流速 | `api.set_clock_rate(dim, 0.5)?` | 每游戏刻推进 0 到 100 个时间刻。 |
| `set_clock_paused` | 暂停或恢复时钟 | `api.set_clock_paused(dim, true)?` | 仅影响对应时钟，生物和玩家继续更新。 |
| `world_weather` | 读取主世界天气 | `api.world_weather(dim)?` | 包含天气类型、剩余刻数和雨雷强度。 |
| `set_weather` | 修改天气 | `api.set_weather(dim, abi::WEATHER_RAIN, 1200)?` | 主世界有效，使用 WEATHER_CLEAR、WEATHER_RAIN 或 WEATHER_THUNDER。 |
| `world_border` | 读取世界边界 | `api.world_border(dim)?` | 读取中心、大小、过渡、伤害和警告参数。 |
| `set_border_center` | 移动边界中心 | `api.set_border_center(dim, 0.0, 0.0)?` | 两轴绝对值最大 29999984。 |
| `set_border_size` | 调整边界直径 | `api.set_border_size(dim, 128.0, 200)?` | 过渡时间以刻计，0 立即完成。 |
| `set_border_damage` | 设置越界伤害 | `api.set_border_damage(dim, 0.2, 5.0)?` | 分别为每格伤害与安全缓冲距离。 |
| `set_border_warning` | 设置边界警告 | `api.set_border_warning(dim, 5, 15)?` | 分别为距离和预警时间。 |

## 逐玩家可见性

[观察者规则](plugin-api-1.3.md#世界与观察者)只控制追踪和生成包。目标使用 `abi::DataTarget::player(player)` 或 `abi::DataTarget::entity(entity)`。

| 接口 | 作用 | 原生 Rust 示例 | 约束 |
|---|---|---|---|
| `hide_from` | 对单名玩家隐藏目标 | `api.hide_from(viewer, target)?` | 目标为玩家或非玩家实体，下一次追踪同步时移除。也可以只给 UUID（`abi::DataTarget::uuid(uuid)`），玩家和实体都行，人不在线、离得远也先记着。藏自己是 `INVALID`。 |
| `show_to` | 撤销本插件的隐藏 | `api.show_to(viewer, target)?` | 仅撤销自己的标记，保持其他插件的隐藏规则。 |
| `is_hidden_from` | 查询合并的隐藏状态 | `api.is_hidden_from(viewer, target)?` | 只查插件规则，距离、旁观和区块条件仍由游戏决定。 |
| `is_hidden_by_me` | 查询自身隐藏标记 | `api.is_hidden_by_me(viewer, target)?` | 只查询本插件对该观察者的规则。 |
| `hidden_count` | 统计本插件隐藏目标 | `api.hidden_count(viewer)?` | 包含暂时离开观察范围的 UUID。 |
| `clear_hidden` | 还原本插件隐藏的目标 | `api.clear_hidden(viewer)?` | 返回清除的规则数。 |

## 跨插件服务

[服务协议与容量](plugin-api-1.3.md#跨插件服务协议)

| 接口 | 作用 | 原生 Rust 示例 | 约束 |
|---|---|---|---|
| `plugin_count` | 查询启用插件数 | `api.plugin_count()?` | 按当前宿主实例计数。 |
| `plugin_id` | 按序读取插件标识 | `api.plugin_id(0)?` | 从 0 开始，只列出启用的插件。 |
| `plugin_enabled` | 检查插件在线状态 | `api.plugin_enabled("guard")?` | 不含已停用的插件。 |
| `register_service` | 发布版本化服务 | `api.register_service("guard.check", 1)?` | 服务名全局唯一，版本必须大于 0。 |
| `unregister_service` | 注销服务 | `api.unregister_service("guard.check")?` | 仅提供者可操作，清理未完成请求，用 `provide_call` 发布的也撤掉。 |
| `service_provider` | 发现服务提供者 | `api.service_provider("guard.check")?` | 返回启用中的插件 ID。用 `provide_call` 发布的也查得到。 |
| `service_version` | 读取服务版本 | `api.service_version("guard.check")?` | 可用于发送请求前的能力协商。 |
| `service_request` | 发送异步请求 | `api.service_request("guard.check", 1, "gate", 100)?` | 版本必须匹配，返回请求号。ttl 单位为游戏刻。 |
| `service_next` | 读取下一条待处理编号 | `api.service_next("guard.check")?` | 提供者按序领取，空队列返回 NOT_FOUND。 |
| `service_sender` | 查询调用方 | `api.service_sender(request)?` | 仅提供者可读，身份由宿主确定。 |
| `service_payload` | 读取请求内容 | `api.service_payload(request)?` | 仅提供者可读，消息为 UTF-8。 |
| `service_reply` | 提交答复 | `api.service_reply(request, "allow")?` | 同一请求仅可答复一次。 |
| `service_response` | 读取答复 | `api.service_response(request)?` | 仅调用方可读，未完成返回 UNAVAILABLE，读完后用 service_cancel 释放。 |
| `service_cancel` | 取消或释放请求 | `api.service_cancel(request)?` | 只有调用方可以删除，超时后自动清理。 |
| `service_pending` | 查询排队数 | `api.service_pending("guard.check")?` | 提供者可查未领取请求数。 |

## 经济账户与交易

[持久化与交易规则](plugin-api-1.3.md#经济账本)

| 接口 | 作用 | 原生 Rust 示例 | 约束 |
|---|---|---|---|
| `open_currency` | 打开或创建货币 | `api.open_currency("coins", 2)?` | 在 `on_enable` 里开，会读文件。只有提供者和它准许的插件能记账。精度为 0 到 9，定了不能改。文件坏了 `UNAVAILABLE`，日志里写明第几行。 |
| `currency_provider` | 查询货币提供者 | `api.currency_provider("coins")?` | 返回管理该货币的插件 ID。 |
| `currency_decimals` | 读取货币精度 | `api.currency_decimals("coins")?` | 所有金额均以最小整数单位表示。 |
| `account` | 查询账户 | `api.account("coins", uuid)?` | 只读，未开户返回零余额和版本 0。 |
| `balance` | 查询余额 | `api.balance("coins", uuid)?` | 离线玩家也可按 UUID 查询。 |
| `can_afford` | 检查余额 | `api.can_afford("coins", uuid, 250)?` | 只作提示，扣款仍在提交时检查。 |
| `deposit` | 入账 | `api.deposit("coins", uuid, 500, 1)?` | 返回交易序号，重复使用相同请求号和参数不会重复入账。请求号记 30 天，限最近一百来万笔。磁盘写不进去时 `UNAVAILABLE`，转账、扣款也一样。 |
| `withdraw` | 扣款 | `api.withdraw("coins", uuid, 200, 2)?` | 余额不足拒绝，失败不占用请求号。 |
| `transfer` | 转账 | `api.transfer("coins", alice, bob, 100, 3)?` | 单笔同时修改双方，拒绝自转、负余额和溢出。 |
| `transaction_id` | 按请求号核对交易 | `api.transaction_id("coins", 3)?` | 限提供者和它准许的插件，各查各的请求号。返回已提交的交易序号。 |
| `currency_accounts` | 统计账户数 | `api.currency_accounts("coins")?` | 统计该货币发生过交易的 UUID 数。 |
| `currency_supply` | 读取流通总额 | `api.currency_supply("coins")?` | 返回所有账户余额之和，转账不会改变总额。 |

## 方块、区域与注册表

`BlockPos` 使用方块坐标。`Area` 只覆盖一个维度，下界包含、上界不包含，最多横跨 16 个区块列。区块没有交付或不归当前回调持有时，优先处理 `NOT_OWNED`，不要在回调里等待加载。详见[区域接口](plugin-api-1.3.md#回调与空间)。

| 接口 | 作用 | 原生 Rust 调用 | 参数、返回与注意事项 |
|---|---|---|---|
| `read_block` | 读取一个方块状态 | `api.read_block(dim, pos)?` | 返回状态句柄。可用 `format_state` 查看具体属性。 |
| `write_block` | 写入方块状态 | `api.write_block(dim, pos, state)?` | 传维度、坐标和状态句柄。和玩家放方块走同一条路：通知邻居、触发放置和移除、容器掉东西，返回前可能触发别的监听器，每格约 0.6 微秒，见[写方块会发生什么](plugin-api.md#写方块会发生什么)。世界方块事件中的只读借用不能直接写。 |
| `find_block` | 按名称查默认状态 | `api.find_block("stone")?` | 返回可传给 `write_block` 的状态句柄。指定属性时改用 `parse_state`。`on_load` 里和任何线程上都能用。 |
| `block_name` | 查询方块注册名 | `api.block_name(state)?` | 返回该状态所属方块的名称。完整属性另用 `format_state`。`on_load` 里和任何线程上都能用。 |
| `parse_state` | 解析带属性的状态 | `api.parse_state("oak_log[axis=x]")?` | 省略的属性取默认值。未知属性、重复键或非法值会被拒绝，不修改世界。`on_load` 里和任何线程上都能用。 |
| `format_state` | 规范化状态字符串 | `api.format_state(state)?` | 返回命名空间、方块名和全部属性。可与 `parse_state` 配合使用。`on_load` 里和任何线程上都能用。 |
| `snapshot_blocks` | 批量读取区域方块 | `api.snapshot_blocks(area)?` | 一次最多 32,768 格、16 个区块，按 y、z、x 顺序返回，x 最快。不可读格为 `None`，与空气区分。经常读就用 `api.read_blocks(area, &mut blocks)?`，`Blocks` 反复用不再分配，`blocks.get(pos)` 按坐标取。写回前重新检查现场。 |
| `players_in` | 列出区域内玩家 | `api.players_in(area)?` | 返回按编号排列的句柄。必须持有全部区块列。候选上限 4,096，结果上限 256，超出返回 `REFUSED`。 |
| `read_block_entity` | 读取方块实体数据 | `api.read_block_entity(dim, pos)?` | 返回未压缩的网络 NBT 字节，根为无名复合标签，包含位置和类型。 |
| `write_block_entity` | 写回方块实体数据 | `api.write_block_entity(dim, pos, nbt_bytes)?` | 使用同一网络 NBT 格式。坐标和类型取目标实际值，通过校验后标记存档和客户端更新。 |
| `container_slot` | 读取容器格摘要 | `api.container_slot(dim, pos, 0)?` | 格号从 0 开始，双箱按单侧访问。首次访问有战利品表的容器可能触发解包。 |
| `set_container_slot` | 写入容器格摘要 | `api.set_container_slot(dim, pos, 0, value)?` | 使用 `Item`。越界或超过堆叠上限返回 `INVALID`，某些特殊容器会拒绝写入。 |
| `biome` | 查询位置所在群系 | `api.biome(dim, pos)?` | 返回插值后的群系注册编号。如果选中邻列，也需要持有该列。 |
| `heightmap` | 查询一列的高度 | `api.heightmap(dim, x, z, abi::HEIGHT_WORLD_SURFACE)?` | 参数为方块 X/Z 和高度图种类。返回最高匹配方块上方一格的 Y，空列返回世界底部。 |
| `registry_id` | 把注册名转为编号 | `api.registry_id(abi::REGISTRY_ITEM, "apple")?` | 传注册表种类和名字，不写命名空间就是 `minecraft:`。支持物品、方块、实体类型、效果、声音、群系、属性和伤害类型。`on_load` 里和任何线程上都能用；群系和伤害类型随数据包，`on_load` 里返回 `UNAVAILABLE`，留到 `on_enable`。方块编号不能当作状态句柄使用。 |
| `registry_key` | 把注册编号转为键 | `api.registry_key(abi::REGISTRY_ITEM, item_id)?` | 返回带命名空间的注册名。能用的地方同 `registry_id`。跨版本保存时优先存键，重载后重新查询。 |
| `in_tag` | 检查注册项所属标签 | `api.in_tag(abi::REGISTRY_BLOCK, block_id, "logs")?` | 标签名不加井号。返回布尔值。标签随数据包，`on_load`、后台任务这些没有世界的地方返回 `UNAVAILABLE`。 |

## 物品副本与原子写入

`target` 可用 `DataTarget::player(player)`、`DataTarget::block_entity(dim, pos)` 或 `DataTarget::entity(entity)` 构造。`ItemCopy` 是宿主维护的临时副本，必须在创建它的同一次回调中使用。只修改副本不会更新实际背包。详见[完整物品和组件](plugin-api.md#完整物品和组件)。

| 接口 | 作用 | 原生 Rust 调用 | 参数、返回与注意事项 |
|---|---|---|---|
| `item_from_slot` | 复制一个格子的完整物品 | `api.copy_slot(target, 0)?` | 保留物品组件。玩家：0–8 快捷栏、9–35 背包、36–39 靴裤甲盔、40 副手，**手里那件用 98**（99–103 同生物装备），末影箱 200–226，光标 499。实体用 DataTarget::entity(entity)，槽号按原版命令：主手 98、副手 99、脚 100、腿 101、胸 102、头 103、身体 105、鞍 106；掉落物、展示框和物品展示是 0，箱船和容器矿车从 0 数。 |
| `item_to_slot` | 将副本写入目标格 | `api.write_slot(target, 1, item)?` | 覆盖指定格，不清空来源。槽号同 item_from_slot，例 api.write_slot(DataTarget::entity(entity), 103, helmet)?。按原版命令规则验证、触发装备更新。commit_slots 不支持生物装备。 |
| `item_new` | 创建新物品副本 | `api.new_item(item_id, 1)?` | 传物品注册编号和数量。返回临时副本，尚未放入背包。 |
| `item_info` | 读取副本的种类和数量 | `item.info(api)?` | 返回 `Item`。要读取附魔或名称等组件，继续用副本接口。 |
| `item_count` | 修改副本数量 | `item.set_count(api, 3)?` | 传新数量，写回格子前再检查堆叠限制。 |
| `item_encode` | 将副本编码为 NBT | `item.encode(api)?` | 返回存档格式的无名根 NBT 字节。空堆无法用该格式编码。 |
| `item_decode` | 从 NBT 还原副本 | `api.decode_item(bytes)?` | 输入 `item_encode` 输出的字节，返回本次回调的新副本。 |
| `item_component` | 读取一个物品组件 | `item.component(api, "minecraft:damage")?` | 按注册名读取合并默认值后的组件，缺失返回 `NOT_FOUND`。名称和描述可使用 `custom_name`、`lore`。 |
| `set_item_component` | 写入或清除组件 | `item.set_component(api, name, tag)?` | 原生 SDK 传 NBT 标签引用，清除用 `item.remove_component(api, name)?`。底层空字节表示清除，非法编码返回 `INVALID`。 |
| `item_matches` | 比较两个完整副本 | `api.item_matches(a, b, false)?` | 返回布尔值。最后一个参数为真时忽略数量，仍比较组件、移除标记与收纳袋选择。 |
| `commit_slots` | 有条件地一次提交多个格子 | `api.commit_slots(target, edits)?` | 传同一目标的 `SlotEdit` 切片，含格号、预期值和替换值。原生导入 `bamboo_plugin::SlotEdit`，WASM 导入 `bamboo_wasm::api::SlotEdit`。`None` 表示成功，`Some(slot)` 表示冲突且零写入。仅支持玩家 0–35 和普通箱子、木桶单侧 0–26。 |

## 持久数据

先用 `let key = PersistentKey::<i32>::new("kills");` 声明键。宿主按插件 ID 隔离键名。持久值可以随对象保存，岛内临时数据用 `island_value`。详见[持久数据类型和目标](plugin-api.md#持久数据)。

| 接口 | 作用 | 原生 Rust 调用 | 参数、返回与注意事项 |
|---|---|---|---|
| `persistent_get` | 按类型读取键 | `key.get(api, target)?` | 返回 `Option<T>`，缺失时为 `None`。处理错误时区分键缺失和目标不可访问。 |
| `persistent_set` | 写入本插件的键 | `key.set(api, target, &42)?` | 传目标和同类型的值引用。键名可省略自己的命名空间，不得使用其他插件前缀。存满时返回 `REFUSED`，见[容量](plugin-api.md#持久数据)。 |
| `persistent_remove` | 删除指定键 | `key.remove(api, target)?` | 只删除当前插件在此目标上的该项，不清空其他数据。 |
| `persistent_has` | 检查键是否存在 | `key.has(api, target)?` | 返回布尔值，无需取回和反序列化完整数据。 |
| `persistent_keys` | 列出自己的键 | `api.persistent_keys(target)?` | 返回键名列表。原生 C 接口输出 JSON 字符串数组。 |

## 计分板与 Boss 栏

查询读取当前回调的快照，变更按提交顺序由主控应用。提交后立即再查可能仍是旧值。详见[计分板、显示与权限](plugin-api.md#计分板显示与权限-api)。

| 接口 | 作用 | 原生 Rust 调用 | 参数、返回与注意事项 |
|---|---|---|---|
| `scoreboard_read` | 查询目标、分数、显示位或队伍 | `api.score("kills", holder)?` | 得分对象用玩家名或实体 UUID 字符串。其他查询用 `objective`、`score_display`、`team`、`team_of`。 |
| `scoreboard_write` | 提交一条计分板变更 | `api.edit_scoreboard(ScoreboardEdit::SetScore("kills", holder, 3))?` | `ScoreboardEdit` 可增删目标、设置得分和队伍。`Collision` 用 `abi::NAME_TAG_*` 的编号，`SeeInvisible` 是看不看得见隐身的队友。提交成功不保证只读准则或已删除的目标能写入。 |
| `boss_bar_read` | 读取本插件的 Boss 栏 | `api.boss_bar("raid")?` | 按栏 ID 返回标题、进度、样式和观看者快照。 |
| `boss_bar_write` | 创建、修改或移除 Boss 栏 | `api.edit_boss_bar("raid", BossBarEdit::Progress(0.5))?` | 进度范围为 0 到 1，C 接口传浮点位模式。创建用 `Create`，增删观看者用 `Viewer`。 |

## 插件消息

以下接口供原生和 WASM 插件调用，配合 `PluginMessage` 事件收发 Play 阶段的自定义载荷。详见[插件消息协议](plugin-api.md#play-插件消息)。

| 接口 | 作用 | 原生 Rust 调用 | 参数、返回与注意事项 |
|---|---|---|---|
| `register_channel` | 声明消息通道 | `registrar.channel("demo:sync")?` | 在 `on_load` 中登记命名空间和路径。使用自己的通道名，避开保留通道。 |
| `player_channel` | 查询客户端通道公告 | `api.player_channel(player, "demo:sync")?` | 返回布尔值，反映客户端最近的登记或撤销状态。 |
| `send_payload` | 发送自定义消息 | `api.send_payload(player, "demo:sync", bytes)?` | 目标玩家必须归当前上下文所有，通道须已声明。传原始字节，出站上限 1,048,576 字节。 |

## 事件内容编辑

只在支持对应能力的当前事件内使用。普通监听器可以写，观察回调只读。先确认[事件字段和注册方式](https://wjz-p.github.io/Bamboo/plugins.html)，再选适用的编辑方法。

| 接口 | 作用 | 原生 Rust 调用 | 参数、返回与注意事项 |
|---|---|---|---|
| `event_blocks` | 读取受影响的方块 | `api.event_blocks()?` | 返回坐标列表，适用于爆炸、骨粉、海绵或树木生长等事件。 |
| `set_event_blocks` | 缩小受影响范围 | `api.set_event_blocks(keep)?` | 传原列表的子集，不能凭空增加位置。也可使用 `retain_event_blocks` 按条件保留。 |
| `event_amount` | 读取可编辑的数值 | `api.event_amount()?` | 返回 `i32`，含义由事件决定，例如经验值、燃烧时间或耐久消耗。 |
| `set_event_amount` | 修改事件数值 | `api.set_event_amount(amount)?` | 传事件允许范围内的值。布尔型数值按对应事件规则传 0 或 1。 |
| `event_items` | 读取事件物品列表 | `api.event_items()?` | 返回物品摘要列表，用于掉落、收获、钓鱼等。钓鱼只在 `FISH_CAUGHT_FISH` 阶段开放。 |
| `set_event_items` | 替换事件物品列表 | `api.set_event_items(items)?` | 传 `Item` 切片。先核对事件阶段，在不支持的阶段即使传空列表也会返回 `UNAVAILABLE`。 |

## 玩家与名单（1.4）

> 组件插件没有 `open_player`、`close_player`，`set_hidden`、`set_sees_hidden`、`set_name_tag`、`set_tab_order` 也还没有。

标着「任何线程」的函数在补全、后台任务和网络回调里也能调，不用持有玩家。别的只能对自己这个岛上的人用，不在手里是 `NOT_OWNED`；只借到事件主体的回调里除了 `player_view` 都是 `UNAVAILABLE`，用 `run_on_player` 等一刻再做。`HIDE_*`、`PART_*`、`PLAYER_TEXT_*` 都在 `abi` 里。传错参数一律是 `INVALID`，下表不再重复。

| 接口 | 作用 | 原生 Rust 调用 | 参数、返回与注意事项 |
|---|---|---|---|
| `player_view` | 读朝向、姿态、速度和延迟 | `api.player_view(player)?.flags & abi::VIEW_SNEAKING != 0` | 返回 `PlayerView`，`flags` 是 `VIEW_*`，`velocity` 是客户端上一刻走过的位移。能用 `player_info` 的回调都能用，放置事件里只能读放置的那个人，别人是 `UNAVAILABLE`。不在手里 `NOT_OWNED`。 |
| `player_text` | 读语言、地址、域名或客户端品牌 | `api.player_text(player, abi::PLAYER_TEXT_LANGUAGE)?` | 任何线程。语言例如 `zh_cn`，改了马上看得到；地址是不带端口的 IP；域名是他在客户端里填的；没报品牌是空串。不在线 `NOT_FOUND`。 |
| `online_players` | 列出全部在线玩家 | `api.online_players()?` | 任何线程。返回 `PlayerRef` 列表，按进服先后，隐身的人也在，`hidden` 是他的 `HIDE_*`。`PlayerJoin` 里已经有他，`PlayerQuit` 里还有他。 |
| `find_player` | 按名字找人 | `api.find_player("Alex")?.uuid` | 任何线程，不联网。先找在线的，不分大小写，再找来过的（`usercache.json` 里的也算），后者 `player` 为 0。没来过 `NOT_FOUND`。 |
| `player_by_uuid` | 按 UUID 找人 | `api.player_by_uuid(uuid)?` | 任何线程。不在线时 `player` 为 0，没来过 `NOT_FOUND`。 |
| `known_name` | 查一个人最近用的名字 | `api.known_name(uuid)?` | 任何线程。没来过 `NOT_FOUND`。 |
| `set_held_slot` | 切换快捷栏 | `api.set_held_slot(player, 0)?` | 0–8，照发 `HeldSlotChange`，被拦下 `REFUSED`。已经是那一格时不发事件，返回 `OK`。不在手里 `NOT_OWNED`。 |
| `set_flight` | 允许或禁止飞行 | `api.set_flight(player, true, false, Some(0.1))?` | 依次是允许、正在飞、速度。速度 0–1，官方是 0.05，`None` 不改。切换模式、死亡、换维度都不清，下线就没了，不进存档。允许期间不摔伤，双击起飞照发 `PlayerToggle`。传不允许只收回自己给的，创造和旁观照样能飞；几个插件都给时全收回才落地。插件停用时宿主替你收回。不允许却在飞、速度越界是 `INVALID`，不在手里 `NOT_OWNED`。 |
| `respawn` | 让正死着的人重生 | `api.respawn(player, None)?` | `None` 按官方规则找地方，给了位置就在那里，朝向不变。区块不在这个岛上时返回 `OK`，加载好才活过来。照发 `PlayerRespawn`，极限模式会变成旁观。人没死 `REFUSED`，位置出界 `INVALID`，不在手里 `NOT_OWNED`。`PlayerDeath` 里人还没死透，用 `run_on_player` 等一刻再调。 |
| `effects` | 列出全部状态效果 | `api.effects(abi::DataTarget::player(player))?` | 玩家和生物（`DataTarget::entity`）都行，返回 `MobEffect` 列表，没有就是空的。不在手里 `NOT_OWNED`。 |
| `capture_player` | 把玩家的几部分存成一份数据 | `api.capture_player(player, abi::PART_INVENTORY)?` | `PART_*` 可以相加，返回带数据版本的字节，键名和 `playerdata` 里的一样。存背包前先关窗，光标和合成格里的退回背包，放不下的掉在脚边。持久键最多放 2 MiB，带着大量写满的书时会超，那就写文件；超过 100 MiB、有物品编不出来、人死着都是 `REFUSED`。不在手里 `NOT_OWNED`。 |
| `restore_player` | 把存下的写回去 | `api.restore_player(player, &data, abi::PART_INVENTORY, 1)?` | 先整份查完再动手，返回错误时一样都没写：缺了要写的部分、有读不出来的物品 `INVALID`，数据比服务端新 `TOO_OLD`，死着的人、换模式被 `ChangeGameMode` 拦下 `REFUSED`，不在手里 `NOT_OWNED`。返回 `OK` 时除了位置都写好了，换下来的那份背包不留，要留先存。之后在 `on_task` 收到 `1`；含位置时要等落地，传送被拦下、人下线进 `on_retired`，已经写好的不撤。经验、饥饿、效果不发各自的事件。 |
| `player_spawn` | 读床或重生锚记的点 | `api.player_spawn(player)?` | 返回 `SpawnPoint`，坐标是那一格的整数。没设过 `NOT_FOUND`，不在手里 `NOT_OWNED`。 |
| `set_player_spawn` | 设置或清除个人重生点 | `api.set_player_spawn(player, Some(spawn), true)?` | 坐标取所在的那一格，`None` 是清掉。最后一项是「没有床也算数」。照发 `PlayerSetSpawn`（原因 `SET_SPAWN_COMMAND`），被拦下 `REFUSED`；清掉不发。出界 `INVALID`，不在手里 `NOT_OWNED`。 |
| `set_hidden` | 让一个人隐身 | `api.set_hidden(player, abi::HIDE_BODY)?` | `HIDE_*` 相加：身体、名单、碰撞和选敌、进出广播，0 是现身，范围见[隐身](plugin-api.md#隐身)。下一刻生效，按 UUID 记到插件停用或关服，重进还在。几个插件各记各的，合起来算。不在线 `GONE`。 |
| `set_sees_hidden` | 设置能否看见隐身的人 | `api.set_sees_hidden(player, true)?` | 给管理员用，也按 UUID 记。不在线 `GONE`。 |
| `set_name_tag` | 设置名牌前后缀、颜色和可见性 | `api.set_name_tag(player, None)?` | 传 `Some(NameTag {..})` 设置，`None` 撤掉自己这一层，人走了也撤。和计分板队伍合成一份，不动存档，规则见[名牌](plugin-api.md#名牌)。不在线 `GONE`。 |
| `set_tab_order` | 设置列表里的次序 | `api.set_tab_order(player, 10)?` | 大的在前，缺省 0，几个插件都设过时后装载的算数，人走了就还原。不在线 `GONE`。 |
| `open_player` | 打开离线玩家的存档 | `api.open_player(uuid, 1)?` | 读好以后在 `on_task` 里拿到存档句柄，用 `abi::DataTarget::player_file` 包起来用。人在线时改到他的岛上回调。没来过走 `on_retired`（`GONE`）。同一个人已经有插件开着 `BUSY`，自己同时开着的到了 256 份 `REFUSED`。能做什么、他中途进服怎样见[离线玩家的存档](plugin-api.md#离线玩家的存档14)。 |
| `close_player` | 关掉离线存档 | `api.close_player(data, true)?` | 第二项是要不要存盘，`false` 丢掉这次改的；他已经进服的话改动已经交给他了，丢不掉。关掉以后句柄作废，再关 `NOT_FOUND`。 |

## 标题、侧栏和假画面（1.4）

这些函数只给客户端发东西，不改世界。带 `player` 的不用持有这个人：他在别的岛时由宿主转交，返回 `OK`；已经不在线返回 `GONE`。文字是 JSON 组件，坏的 JSON 是 `INVALID`。

| 接口 | 作用 | 原生 Rust 调用 | 参数、返回与注意事项 |
|---|---|---|---|
| `title_json` | 发标题、副标题和停留时间 | `api.title_json(player, Some(r#"{"text":"Go","color":"gold"}"#), None, TitleTimes::KEEP)?` | `None` 是没有这一行，两行都空只改时间，正显示着的不动。时间按刻，-1 不改。 |
| `clear_title` | 清掉标题 | `api.clear_title(player, false)?` | 第二项连停留时间一起还原。 |
| `action_bar_json` | 发动作栏组件 | `api.action_bar_json(player, r#"{"text":"+1"}"#)?` | 显示在快捷栏上方。 |
| `kick_json` | 用组件写原因踢人 | `api.kick_json(player, r#"{"text":"Bye"}"#)?` | 回调结束后断开，和 `kick` 一样。之后照发 `PlayerKick`，那时已经拦不住。 |
| `set_sidebar` | 给一个人看的侧栏 | `api.set_sidebar(player, Some(r#""一号场""#), &[r#""剩余 4 人""#])?` | 最多 15 行，不显示数字，不进计分板。每次传整份，宿主只发变了的行，每刻都调也行。真计分板的侧栏被它盖住，撤掉就露出来。几个插件都写时显示最后写的，它撤掉露出前一个。标题传 `None` 撤掉自己这一份，下线、插件停用时宿主替你撤。 |
| `show_experience` | 只改经验条的显示 | `api.show_experience(player, Some(30), Some(0.5))?` | 做倒计时用，真的经验不动。进度 0–1，`None` 恢复真的。真的经验一变、重生、换维度，客户端就收到真的，要接着显示就再调一次。插件停用时不收回，用完传两个 `None`。 |
| `show_blocks` | 给一个人看假方块 | `api.show_blocks(player, dim, &cells)?` | 最多 1,024 个 `BlockWrite`，`BLOCK_UNCHANGED` 恢复真的，只能撤自己放的。重发区块、真方块变了都会补上，他点一下或者挖它就变回真的；换维度全部忘掉。每人最多 65,536 格，超了 `REFUSED`。 |
| `particles_at` | 在一组点上显示粒子 | `api.particles_at(dim, "minecraft:flame", &points, None, false)?` | 一次发一整圈，比逐个调省。`None` 发给 32 格内的人，列出观众就不看远近，只要在同一维度。最后一项强制显示，附近改成 512 格。粒子写错 `INVALID`。 |
| `sound_at` | 在一个位置播放声音 | `api.sound_at(at, "minecraft:block.bell.use", abi::SOURCE_BLOCKS, 1.0, 1.0, None)?` | 声音可以是资源包里的名字。音高 0–2，实体回调里也能放。`None` 发给听得到的人：16 格，音量大于 1 时乘上音量。 |
| `send_resource_pack` | 推送资源包 | `api.send_resource_pack(player, ResourcePack { id, url: "https://example.com/pack.zip", ..Default::default() })?` | `ResourcePack` 填编号、地址、SHA-1、是否必须和提示。结果看 `ResourcePackStatus` 事件。必须的被拒绝时由客户端断开；服务器自己配了必须的包时，拒绝哪一个都会被断开，和官方一样。地址不是 http(s)、SHA-1 不是 40 位小写十六进制是 `INVALID`。 |
| `remove_resource_pack` | 撤掉资源包 | `api.remove_resource_pack(player, None)?` | 传编号撤一个，`None` 撤掉全部。 |

## 实体与伤害（1.4）

`DataTarget` 用 `abi::DataTarget::player(player)` 或 `abi::DataTarget::entity(entity)` 得到。目标不在当前岛、或者已经没了，都是 `NOT_OWNED`。在命令、任务和借着整座岛的事件里能用；只借到一个玩家或一个实体的事件（伤害、死亡这些）里是 `UNAVAILABLE`，用 `run_on_player` 或 `run_on_entity` 晚一刻再做。

```rust
// 骑着马、牵着羊一起回家；有一个去不了就谁都不动。
let me = abi::DataTarget::player(player);
let all = abi::TELEPORT_VEHICLE | abi::TELEPORT_LEASHED | abi::TELEPORT_SAFE;
api.teleport(me, home, 0.0, 0.0, all, GO_HOME)?;

// 雷法术：从施法者那边打过来，不看无敌帧。
let spec = abi::DamageSpec {
    damage_type: api.registry_id(abi::REGISTRY_DAMAGE_TYPE, "minecraft:magic")?,
    attacker: player,
    flags: abi::DAMAGE_IGNORE_COOLDOWN,
    ..Default::default()
};
let lost = api.damage(abi::DataTarget::entity(target), 6.0, spec)?;
```

| 接口 | 作用 | 原生 Rust 调用 | 参数、返回与注意事项 |
|---|---|---|---|
| `spawn_entity_data` | 按 NBT 生成实体 | `api.spawn_entity_data(kind, at, 0.0, 0.0, &data)?` | 和 `/summon` 同一条路，乘客也行，返回句柄。朝向以参数为准。照发 `EntitySpawn`，被拦下、不能召唤的种类、UUID 已经有主都是 `REFUSED`；数据里有 NaN 或无穷大 `INVALID`。 |
| `entity_data` | 读实体的完整 NBT | `api.entity_data(entity)?` | 返回 `Tag`，最大 100 MiB。玩家是 `INVALID`。 |
| `merge_entity_data` | 合并实体 NBT | `api.merge_entity_data(entity, &data)?` | 和 `/data merge` 同一条路。不许改 UUID、位置和乘客，改了是 `INVALID`，整份不生效；NaN 和无穷大也是。 |
| `set_entity_rotation` | 设置朝向 | `api.set_entity_rotation(entity, Some(90.0), None, None)?` | 依次是偏航、俯仰、头部，`None` 不改。玩家是 `INVALID`，用 `teleport`。 |
| `damage` | 造成伤害 | `api.damage(target, 4.0, spec)?` | `DamageSpec` 填伤害类型、攻击者和 `DAMAGE_*`，攻击者要在同一座岛上。返回扣掉的血，只打掉吸收时是 0。和 `/damage` 同一条路，照发 19、29、145、206、205 和死亡事件；被拦下、还在无敌帧里或同一插件嵌套超过 4 层 `REFUSED`。`DAMAGE_FROM` 用 `x`、`y`、`z` 定方向，`DAMAGE_NO_KNOCKBACK` 不击退，`DAMAGE_IGNORE_COOLDOWN` 不看无敌帧。 |
| `push` | 在现有速度上加 | `api.push(target, velocity)?` | `set_entity_velocity` 是设成多少，这个是加多少，每轴不超过 ±10。推玩家照发 `PlayerVelocity`，被拦下 `REFUSED`。 |
| `raycast_block` | 找线段上第一个方块 | `api.raycast_block(from, to, abi::RAY_OUTLINE)?` | 返回 `Option<BlockHit>`：位置、面、命中点、状态和距离。加上 `RAY_FLUIDS` 连液体也算。两头要在同一维度，超过 64 格 `REFUSED`，线上有一格不在本岛就是 `NOT_OWNED`。 |
| `is_free` | 问这个身位站不站得下 | `api.is_free(target, at)?` | 返回布尔值，不看脚下有没有地。 |
| `teleport` | 传送玩家或实体 | `api.teleport(target, to, 0.0, 0.0, abi::TELEPORT_SAFE, 1)?` | 跨岛跨维度都行，落地后在 `on_task` 收到 `1`，没办成进 `on_retired`，两者恰好来一个。不带 `TELEPORT_VEHICLE` 时先从坐骑上下来，带上就整棵骑乘树一起；`TELEPORT_LEASHED` 连 10 格内他牵着的。`TELEPORT_SAFE` 在目标周围 8 格里找最近能站的地方，规则同 `/spreadplayers`。照给每个玩家发 `PlayerTeleport`（`cause` 是 `TELEPORT_BY_PLUGIN`），有一个被拦下、找不到地方、死了或者 10 秒还没等到区块，就整件取消，谁都不动。同一个目标再传一次，前一件算没办成。 |
| `mount` | 骑上去或下来 | `api.mount(target, Some(entity))?` | `None` 是下来。被 `EntityRide` 拦下、已经骑着别的、本来就没骑，都是 `REFUSED`。 |
| `vehicle_of` | 问骑着什么 | `api.vehicle_of(target)?` | 返回句柄，没骑 `NOT_FOUND`。 |
| `passengers_of` | 列出乘客 | `api.passengers_of(entity)?` | 返回 `DataTarget` 列表，玩家和实体都在里面。 |
| `leashed_by` | 列出牵着的生物 | `api.leashed_by(target)?` | 返回实体句柄列表。 |

## 物品往来（1.4）

物品参数是 `ItemCopy`，按种类和组件比较，数量另给。目标可以是玩家，也可以是方块容器，双箱算一个。目标不在手里是 `NOT_OWNED`。玩家只收在快捷栏和背包里，副手有同样的一堆时往上叠，不碰护甲。容器照各自的规矩：熔炉的燃料格只收燃料，合成器关掉的格子不放，潜影盒装不下潜影盒。

| 接口 | 作用 | 原生 Rust 调用 | 参数、返回与注意事项 |
|---|---|---|---|
| `give_item` | 往里放东西 | `api.give_item(target, item, 16, abi::GIVE_DROP_REST)?` | 返回放不下的个数。`GIVE_ALL_OR_NOTHING` 放不全就一件不放，`GIVE_DROP_REST` 掉在脚边，容器的掉在上方；两个一起用是放不全就全掉。人死着 `REFUSED`。 |
| `take_items` | 按样品拿走 | `api.take_items(target, sample, 8, abi::TAKE_ALL_OR_NOTHING)?` | 返回拿到的个数。加上 `TAKE_ALL_OR_NOTHING` 不够就一件不拿。 |
| `count_items` | 数有多少、还放得下多少 | `api.count_items(target, sample)?` | 返回 `(有, 还放得下)`。 |
| `drop_item` | 掉一件物品 | `api.drop_item(at, item, None, Some(uuid))?` | 依次是位置、物品、速度、只许谁捡，返回掉落物句柄。速度每轴不超过 10，超了 `INVALID`。 |
| `set_cooldown` | 设置冷却 | `api.set_cooldown(player, "minecraft:ender_pearl", 100)?` | 冷却组和刻数，0 清掉。 |
| `cooldown` | 读剩余冷却 | `api.cooldown(player, "minecraft:ender_pearl")?` | 返回刻数，没有冷却是 0。 |
| `give_experience` | 给经验点 | `api.give_experience(player, 50)?` | 走官方公式，负数是扣。照发 `ExperienceChange`，被拦下 `REFUSED`。 |
| `damage_item` | 磨损一格里的物品 | `api.damage_item(player, 0, 1)?` | 走耐久附魔，照发 `PlayerItemDamage`、`PlayerItemBreak`，进度和统计也算；不在手上也没穿着时事件的 `hand` 是 255。空格 `NOT_FOUND`，磨不坏的 `INVALID`。 |
| `roll_loot` | 抽一次战利品表 | `api.roll_loot("minecraft:chests/simple_dungeon", at, 0, None, 7)?` | 依次是表、位置、击杀者、工具、种子（0 随机），返回物品列表。没有这张表 `NOT_FOUND`。箱子和钓鱼表的「本人」是击杀者那一格填的人，幸运也算他的。 |

## 事件里的物品、聊天和死亡（1.4）

> 组件插件还没有 `chat_recipients`、`chat_content`、`set_event_text`、`set_event_sign_lines`、`deny_login_json`。

只在对应的事件回调里能用，别的事件里是 `UNAVAILABLE`，不在回调里是 `NO_CONTEXT`。普通监听器能改，`on_monitor` 只能读。

| 接口 | 作用 | 原生 Rust 调用 | 参数、返回与注意事项 |
|---|---|---|---|
| `event_weapon` | 复制攻击用的物品 | `api.event_weapon()?` | `PlayerHurt`、`EntityHurt`、`EntityDeath`、`ProjectileHit`、`EntityDamaged`。弹射物给发射时那件，三叉戟给它自己；空手、环境伤害 `NOT_FOUND`。攻击者下线或不在本岛时也是。 |
| `event_item_copy` | 复制事件里的一件物品 | `api.event_item_copy(0)?` | 下标和 `event_items` 一样，带完整组件。`PrepareResult`、`CraftResult` 的 0 是成品，`ContainerChange` 的 0、1 是变之前和之后。越界和空格 `NOT_FOUND`。 |
| `set_event_item_copies` | 换掉事件的物品 | `api.set_event_item_copies(&items)?` | 可以比原来多，最多 64 件，空列表清空。 |
| `event_grid` | 复制合成材料格 | `api.event_grid(0)?` | `PrepareResult`、`CraftResult`，从 0 起按格子排。空格 `NOT_FOUND`。 |
| `set_event_result` | 换掉成品 | `api.set_event_result(None)?` | `PrepareResult`、`CraftResult`。材料照扣，Shift 连着做每一份都换。`None` 在预览里是没有成品，在 `CraftResult` 里等于取消。 |
| `set_event_sign_lines` | 换掉告示牌的四行 | `api.set_event_sign_lines(["\"a\"", "\"\"", "\"\"", "\"\""])?` | `SignEdit`，四行都是 JSON，颜色、点击都行。 |
| `set_event_vector` | 换掉击退或速度 | `api.set_event_vector(velocity)?` | `EntityKnockback`、`PlayerVelocity`，每轴 ±10。两者换掉的都是整个速度，和事件里的 `x`、`y`、`z` 同一个意思（击退那条里已经算进减半的原速度）。 |
| `set_death_outcome` | 决定死亡以后怎么办 | `api.set_death_outcome(abi::DEATH_KEEP_ITEMS)?` | `PlayerDeath`。保留物品、保留经验、物品直接消失、立刻重生可以相加，前者和第三者不能一起用。只管这一次死亡，玩家没重生就下线也记得。 |
| `chat_recipients` | 这句话只发给这些人 | `api.chat_recipients(&players)?` | `PlayerChat`。发送者总收得到，签名照走。几个监听器都挑过就取交集，空列表是只有自己看得到。 |
| `chat_content` | 只换显示的正文 | `api.chat_content(r#"{"text":"hi"}"#)?` | `PlayerChat`。签名照走，客户端会标成改过。后面的监听器读到的仍是原话。 |
| `set_event_text` | 把广播换成别的话 | `api.set_event_text(r#"{"text":"Welcome"}"#)?` | `Announcement`。后面的监听器读到的仍是原来那句，最后写的算数。 |
| `deny_login_json` | 用组件写拒绝登录的原因 | `event.deny_login_json(api, r#"{"text":"Closed"}"#)?` | `PreLogin`、`LoginVerdict`，顺手把事件取消。别的事件 `INVALID`。 |

## 窗口与商人（1.4）

`Slot { item, rule }` 说明一格放什么、能不能动：`SLOT_LOCKED`、`SLOT_TAKE`、`SLOT_PLACE` 或 `SLOT_FREE`。点击来 `WindowClick`，关掉来 `WindowClose`，两者都带着打开时的 `user`。每件东西只有一个主人：`SLOT_LOCKED`、`SLOT_TAKE` 格里的归插件，关窗时丢掉；`SLOT_PLACE`、`SLOT_FREE` 格里的归玩家，关窗时宿主还给他，只有 `WindowClose` 回调用 `window_item` 读过、并且正常返回的才归插件。

开着窗口时服务器崩了，玩家放进格子、付款格和光标上的东西按最近一次自动存盘还给他。插件自己放进格子的、开着时用 `window_item` 读过的那种不还：插件那边可能已经记下了，再还就成了两份。边放边记账的窗口照常读就行；开着时只想看一眼、关窗才收的，开窗时带上 `WINDOW_SETTLE_ON_CLOSE`：平时读过的照样还给玩家，只有 `WindowClose` 回调里读走的归插件，记账也放在那里。

```rust
let mut slots = [Slot::EMPTY; 27];
slots[13] = Slot { item: None, rule: abi::SLOT_FREE };
let window = Window { title: r#""回收箱""#, kind: abi::WINDOW_CHEST, flags: 0, slots: &slots, user: 7 };
api.open_window(player, window)?;

// on_event：要登记 WINDOW_CLOSE
EventData::WindowClose(e) if e.user == 7 => match api.window_item(e.player, e.window, 13) {
    Ok(item) => self.sell(e.player, item.info(api)?)?, // 读了就归插件，玩家拿不回去
    Err(Status::NOT_FOUND) => {}                       // 这格是空的
    Err(other) => return Err(other),
}
```

| 接口 | 作用 | 原生 Rust 调用 | 参数、返回与注意事项 |
|---|---|---|---|
| `open_window` | 打开自定义窗口 | `api.open_window(player, window)?` | `Window` 填标题、种类、各格和 `user`，返回窗口编号。`WINDOW_LOCK_INVENTORY` 让玩家动不了自己的背包（拿到手里的还能放回去），`WINDOW_REPORT_INVENTORY` 连点自己背包也报，`WINDOW_SETTLE_ON_CLOSE` 让关窗前读过的格子崩服后仍还给玩家。三个可以相加。点击回调里也能开，那一下点完再换。被拦下、人死着、正在这个人的 `WindowClose` 里 `REFUSED`。 |
| `window_item` | 复制窗口里的一格 | `api.window_item(player, window, 0)?` | 平时读不拿走东西，但窗口没带 `WINDOW_SETTLE_ON_CLOSE` 时，读过的那种崩服后不再还给玩家。`WindowClose` 回调里读了就是收走。空格、别的插件的窗口 `NOT_FOUND`。 |
| `set_window_slots` | 改窗口里的几格 | `api.set_window_slots(player, window, &[(0, Slot::EMPTY)])?` | 只发变了的格，点击回调里也能用。直接覆盖原来的东西，能放东西的格子先读再改。一格写错整批不改。 |
| `window_text` | 读铁砧窗口里改名框的字 | `api.window_text(player, window)?` | 只对 `WINDOW_ANVIL` 开的窗口有用。 |
| `close_window` | 关窗口 | `api.close_window(player, None)?` | `None` 是不管开着什么。返回之前光标和合成格的东西已经退回背包，满了就掉在脚边。别人开的窗口也关得掉。 |
| `open_merchant` | 打开商人窗口 | `api.open_merchant(player, title, &trades, 1)?` | 成交照发 `PlayerTrade`，这时 `merchant` 为 0，`user` 是这里给的值；别的插件开的窗口 `user` 是 0，所以自己用非 0 的。第一种付款不能超过一组，`INVALID`。返回窗口编号。 |

## 方块、结构和地图（1.4）

> 组件插件没有 `read_chunk`、`regenerate_chunk`、`watch_blocks`。组件的 `write_area` 用 `None` 表示不动的格。

`edit` 是 `EDIT_*` 相加：通知邻居、重算形状、放置和移除回调。`EDIT_QUIET` 只写方块，大片改动用它最快；`EDIT_ALL` 等于 `write_block`。方块状态编号 0 是空气，「这一格不动」用 `BLOCK_UNCHANGED`。范围里有一列不在手里就整个 `NOT_OWNED`、一格不写。这些写法都不发事件，和 `write_block` 一样。先后顺序、出错和各种场合的结果见[批量写方块和结构](plugin-api.md#批量写方块和结构14)。

| 接口 | 作用 | 原生 Rust 调用 | 参数、返回与注意事项 |
|---|---|---|---|
| `block_info` | 读方块状态的固定资料 | `api.block_info(state)?` | 任何线程。返回硬度、发光、地图颜色、`BLOCK_*` 和这种方块的全部状态范围。没有这个状态 `INVALID`。 |
| `turn_state` | 旋转或镜像方块状态 | `api.turn_state(state, 1, 0)?` | 任何线程。先镜像（0 不、1 左右、2 前后），再顺时针转几个 90°，和 `place_structure` 一样。 |
| `block_entities_in` | 列出一片里的方块实体 | `api.block_entities_in(area)?` | 返回位置列表，按 y、z、x 排，内容用 `read_block_entity`。不限大小，整片都要在手里。 |
| `fill_blocks` | 用一种状态填满 | `api.fill_blocks(area, state, &[], abi::EDIT_QUIET)?` | 第三项只换这几种状态，空切片不过滤。返回改了几格。超过 65,536 格 `REFUSED`。 |
| `write_area` | 按快照的顺序写一片 | `api.write_area(area, &states, abi::EDIT_QUIET)?` | 顺序和 `snapshot_blocks` 一样，长度要等于格数。返回改了几格。超过 65,536 格 `REFUSED`。 |
| `write_blocks` | 写零散的格 | `api.write_blocks(dim, &cells, abi::EDIT_ALL)?` | 最多 4,096 个 `BlockWrite`。不在手里的跳过，返回写到了几格，本来就一样的也算。 |
| `capture_structure` | 把一片抓成模板 | `api.capture_structure(area, false)?` | 第二项带上实体。返回的模板跨回调、跨线程都能用，每个插件最多 256 份、共 64 MB，超了 `REFUSED`。一百万格约几毫秒，竞技场开服抓一次就够。 |
| `decode_structure` | 解码结构文件 | `api.decode_structure(&file)?` | 任何线程。认官方结构方块存的 NBT，压没压都行。数据版本比服务端新 `TOO_OLD`。 |
| `encode_structure` | 编码成结构文件 | `api.encode_structure(structure)?` | 任何线程。返回字节，`/place template` 和结构方块都能用。只有它要展开成官方格式，大模板在 `run_async` 里编。 |
| `structure_info` | 读模板概要 | `api.structure_info(structure)?` | 任何线程。返回尺寸、方块数、方块实体数、实体数和数据版本。 |
| `free_structure` | 释放模板 | `api.free_structure(structure)?` | 任何线程。用完就放，占着名额。已经排上的放置不受影响。 |
| `place_structure` | 放置模板 | `api.place_structure(structure, spec, 1)?` | 缺省分给各岛、每刻写一点，区块自己加载，写完在 `at` 那座岛上 `on_task` 收到 `1`，没办成进 `on_retired`。每个插件同时最多 64 次，超了 `REFUSED`。`PLACE_NOW` 就地写完再返回，不回调，要整片都在手里。 |
| `set_biome` | 设置群系 | `api.set_biome(area, biome)?` | 按 4×4×4 对齐，返回改了几份。看得见的人下一刻收到，已经在客户端的天空颜色会变，方块不变。没有这个编号 `INVALID`。 |
| `create_map` | 新建一张地图 | `api.create_map()?` | 返回地图编号，写进物品的 `minecraft:map_id` 组件。建出来就是锁着的，拿在手里不会画上地形。 |
| `paint_map` | 画地图 | `api.paint_map(map, MapRect::ALL, &colors)?` | 颜色是官方 0–247 调色板，一个像素一字节。所有拿着这张图的人都看得到，也存盘。同一刻画几次合成一次发。没有这张图 `NOT_FOUND`。 |
| `send_map` | 只给一个人看的地图画面 | `api.send_map(player, map, MapRect::ALL, &colors)?` | 不存盘，别人看不到。不用持有这个人，已经不在线 `GONE`。真的地图以后变了，变的那块会盖回去。 |
| `read_chunk` | 在后台线程读一块区块 | `api.read_chunk(dim, 0, 0, abi::READ_FROM_DISK, 1)?` | 副本交给 `Plugin::on_chunk`，不占岛的时间。没加载时要加 `READ_FROM_DISK`，盘上也没有要再加 `READ_GENERATE`，否则收到 `None`。每个插件同时最多等 256 块，超了 `REFUSED`。副本是哪一刻的、坏区块怎样见[读一块、重新生成一块](plugin-api.md#读一块重新生成一块14)。 |
| `regenerate_chunk` | 丢掉一块，下次重新生成 | `api.regenerate_chunk(dim, 0, 0, 1)?` | 丢掉以后 `on_task`，箱子和实体一起没了。有人看着、有票持着、在出生点保护里进 `on_retired`（`REFUSED`），世界原样不动。 |
| `watch_blocks` | 要哪些原因的方块变化 | `registrar.watch_blocks(1 << abi::CAUSE_EXPLOSION)?` | 只在 `on_load`，说几次就加在一起。另外照常用 `monitor` 或 `listen_in` 登记 `BLOCK_CHANGES`。没人要的原因不记。 |

## 维度、区域和区块票（1.4）

坐标带 `x, z` 的是区块坐标。`watch_region` 圈一片地方，玩家进出时来 `RegionCross`；配合 `registrar.listen_in`，别的事件也只在圈里才来，保护插件不用自己过滤。

- `RegionCross` 进一次报一次、出一次报一次，走路、坐骑带着走、传送、重生、换维度、进服、离服都算，两座岛合并或拆开不会多报。`cause` 说是哪一种。人站着不动、区域圈到他身上或者撤掉了，原因是 `CROSS_REGION`。
- 用了 `WATCH_ASK` 的区域能拦走路、坐骑和同一维度里的传送，这时 `can_cancel` 为 1。重生、换维度、进服和离服拦不了。几片都要问、后面那片不许时，前面问过的会再收到一次反方向的，`can_cancel` 为 0，按收到的记就不会错。
- `RegionCross` 里只读得到这名玩家的身份和位置，要动他就 `run_on_player`。
- `listen_in` 登记的事件，没有这片区域的岛上和没登记一样，红石缓存这类快路照走。
- 一个插件最多圈 65,536 片、持 1,024 张票，票一共最多盖 16,384 个区块，再多 `REFUSED`。
- 存进存档的票，插件没装的时候也留着，只是那段时间不加载区块；装回来就接着算。

| 接口 | 作用 | 原生 Rust 调用 | 参数、返回与注意事项 |
|---|---|---|---|
| `dimension_key` | 读维度名 | `api.dimension_key(dim)?` | 任何线程。返回 `minecraft:overworld` 这样的名字。没有 `NOT_FOUND`。 |
| `find_dimension` | 按名字找维度 | `api.find_dimension("minecraft:the_nether")?` | 任何线程。没有 `NOT_FOUND`。 |
| `dimensions` | 列出维度 | `api.dimensions()?` | 任何线程。返回句柄列表。 |
| `dimension_info` | 读维度资料 | `api.dimension_info(dim)?` | 任何线程。最低高度、高度、海平面、坐标比例、难度和种子。 |
| `game_rule` | 读游戏规则 | `api.game_rule(dim, "keep_inventory")?` | 返回文本。没有这条规则 `NOT_FOUND`。 |
| `set_game_rule` | 改游戏规则 | `api.set_game_rule(dim, "keep_inventory", "true")?` | 排到主控，下一刻生效。现在各维度共用一份。没有这条规则 `NOT_FOUND`，值不对 `INVALID`，属于没开的试验内容 `REFUSED`。 |
| `world_spawn` | 读世界出生点 | `api.world_spawn()?` | 返回 `SpawnPoint`，坐标是方块的角。 |
| `set_world_spawn` | 设置世界出生点 | `api.set_world_spawn(at)?` | 排到主控，下一刻生效。 |
| `when_loaded` | 等一片区块到齐 | `api.when_loaded(dim, 0, 0, 2, 200, 1)?` | 半径 0–32，等 1–72,000 刻。到齐后在拥有它的岛上 `on_task`，超时进 `on_retired`。想接着占住用 `when_loaded_and_hold`，它返回票，等超时了票也还在，要自己放。 |
| `acquire_chunk_ticket_at` | 申请带半径和档位的区块票 | `api.acquire_chunk_ticket_at(dim, 0, 0, 1, abi::TICKET_BLOCKS, false)?` | 只加载、方块照走、实体也走三档。最后一项写进存档，重启后用 `chunk_tickets` 找回；开服时先看它再决定要不要申请，不然每次重启多一张。用 `release_chunk_ticket` 放，`on_disable` 里放掉的重启后就没了。 |
| `chunk_tickets` | 列出自己的区块票 | `api.chunk_tickets()?` | 返回 `ChunkTicket` 列表，重启前存下的也在。 |
| `world_directory` | 取跟着世界走的数据目录 | `api.world_directory()?` | 任何线程，`on_load` 里也行。返回 `<世界>/data/bamboo_plugins/<插件 id>` 的绝对路径，备份、恢复、换世界都带着它。`on_load` 里只能读，目录可能还没有，`on_enable` 起能写。里面的文件不管叫什么都进备份；链接、管道和名字带冒号这类写不进 ZIP 的进不去，日志里会点名。开着服也会备份，那时你可能正在写：先写临时文件再改名换上去，备份里就总是完整的一份；一直追加的文件收到备份那一刻为止。世界不存盘 `UNAVAILABLE`。 |
| `watch_region` | 圈一片区域 | `api.watch_region(area, abi::WATCH_CROSSING, 1)?` | 多大都行，下一刻生效，返回句柄。`WATCH_ASK` 是进出之前先问，可以拦；`WATCH_LISTEN_ONLY` 只给 `listen_in` 用，不能和别的一起。 |
| `unwatch_region` | 撤掉区域 | `api.unwatch_region(region)?` | 插件停用时宿主会替你撤。 |
| `listen_in` | 只听自己区域里的事件 | `registrar.listen_in(abi::BLOCK_BREAK, abi::NORMAL, false, 1)?` | 只在 `on_load`，参数和 `registrar.event` 一样，进 `on_event`。没有坐标的事件 `INVALID`。 |
| `island_time_left` | 问这一刻还剩多少时间 | `api.island_time_left()?` | 返回微秒，用完是 0，只在有世界的回调里。分多刻做的活照着它停手。 |
| `server_metrics` | 读服务器运行状况 | `api.server_metrics()?` | 任何线程。TPS、平均和最慢的刻耗时、人数、岛数、运行刻数。每秒更新一次，`stale` 为 1 是超过 2.5 秒没更新，服务器卡住了。 |

## 命令、权限和控制台（1.4）

> 组件插件还没有本节的函数。

| 接口 | 作用 | 原生 Rust 调用 | 参数、返回与注意事项 |
|---|---|---|---|
| `reply` | 回给执行命令的人 | `api.reply("Saved")?` | 只在命令回调里，别处 `NO_CONTEXT`。玩家进聊天，控制台进日志，RCON 进回包，命令方块进它的输出；函数和告示牌是静默的，谁都收不到。组件用 `api.reply_json`。 |
| `sender_info` | 读执行命令的来源 | `api.sender_info()?` | 只在命令回调里，别处 `NO_CONTEXT`。`kind` 是 `SENDER_*`，`player` 是真正敲命令的人，`entity` 是以谁的身份执行，另有等级和位置，详见[谁在执行命令](plugin-api.md#谁在执行命令)。 |
| `run_command` | 替控制台或玩家执行命令 | `api.run_command(None, 4, "save-all", Some(1))?` | `None` 是控制台。等级 0–4，命令最长 32,767 字节，不带斜杠。排到下一刻，做完进 `on_task`，第一个参数是结果值，没做成是 0，还没轮到就关服也是 0；不关心结果就传 `None`。 |
| `permission_node_at` | 列出权限节点 | `api.permission_node_at(0)?` | 任何线程。返回名字和缺省等级，从 0 数到 `NOT_FOUND` 为止。原版命令和选择器也在里面。 |
| `refresh_commands` | 重发命令树 | `api.refresh_commands(None)?` | 改了权限以后调。`None` 是所有人，一刻合并一次。已经不在线 `GONE`。 |
| `override_command` | 让短名归插件 | `registrar.override_command("tpa")?` | 只在 `on_load`，先登记这条命令。原版那条仍能用 `minecraft:<名字>`，`/plugins` 会写明谁占了哪个名字。没登记过 `INVALID`，别的插件先占了 `REFUSED`。 |

## 共享账本和同步调用（1.4）

都能在后台任务和网络回调里用。Rust 插件用 `Currency` 更省事：自动发请求号、说得出为什么没付成、按精度读写金额。详见[账本](plugin-api-1.3.md#经济账本)和[直接调用](plugin-api-1.3.md#直接调用另一个插件)。

| 接口 | 作用 | 原生 Rust 调用 | 参数、返回与注意事项 |
|---|---|---|---|
| `share_currency` | 授权别的插件记账 | `api.share_currency("coins", "my_shop")?` | 只有货币的提供者能授权，别的插件 `REFUSED`。`*` 是所有插件。只管这一次运行，每次 `on_enable` 都要给。 |
| `currency_top` | 按余额排名 | `api.currency_top("coins", 0, 10)?` | 从第几名开始、要几名，一次最多 1,024，返回 `AccountRow` 列表，不够就短一些。没有这种货币 `NOT_FOUND`。 |
| `sync_currency` | 等账本落盘 | `api.sync_currency("coins")?` | 只在后台任务里，别处 `NO_CONTEXT`。返回时此前的交易都已写到盘上。写不进去、或者磁盘 30 秒没反应，`UNAVAILABLE`。 |
| `provide_call` | 发布能同步调用的服务 | `api.provide_call("shop.price", 1, 1)?` | `on_load` 里和以后都行。别人一调就进 `Plugin::on_service_call`，返回答复文本。名字被别的插件占着、满 32 个 `REFUSED`。 |
| `call_service` | 同步调用别的插件 | `api.call_service("shop.price", 1, "{}")?` | 在当前线程上、借着当前回调执行，返回答复。没人提供或对方停用了 `NOT_FOUND`，版本不对 `TOO_OLD`，还没启用完或对方 panic `UNAVAILABLE`，正忙 `BUSY`，套了八层 `REFUSED`，对方自己返回的错误原样给你。调的时候不要拿着自己的锁。 |

## 自己的线程、合岛和出错原因（1.4）

> 组件插件还没有 `last_error`；`remote` 那几个是给插件自己的线程用的，组件没有线程，不会有。

插件自己起的线程不能直接用 `Api`。先在任意回调里取一个 `Remote`，它能跨线程传，插件停用以后失效。

| 接口 | 作用 | 原生 Rust 调用 | 参数、返回与注意事项 |
|---|---|---|---|
| `remote` | 取能给自己线程用的句柄 | `api.remote()?` | 任何回调。返回 `Remote`，可以克隆。 |
| `remote_schedule` | 从自己的线程回到世界 | `remote.schedule(plan, 1)?` | `TaskPlan` 和 `api.schedule` 一样，到期进 `on_task`；另有 `remote.run_global(0, 1)`。最多 65,536 件在等，多了 `REFUSED`；停用以后 `NO_CONTEXT`。 |
| `remote_log` | 从自己的线程写日志 | `remote.log(abi::LOG_INFO, "connected")?` | 停用以后 `NO_CONTEXT`。 |
| `run_together` | 把几名玩家的岛合在一起借一次 | `api.run_together(&[a, b], 1, 1)?` | 1–8 人。只等这几座岛，到期进 `on_task`，里面能同时动这几个人，适合面对面交易。有人不在线进 `on_retired`；有人正在换维度或看片尾就等他，超过 200 刻也进 `on_retired`。 |
| `retire_reason` | 问为什么没办成 | `api.retire_reason()?` | 只在 `on_retired` 里，别处 `NO_CONTEXT`。`RETIRED_*`：没加载、不在线、被拒绝、被替换、超时、目标没了、关服。关服时还在等的都会收到最后这一种，早于 `on_disable`。 |
| `last_error` | 读最近一次失败的原因 | `api.last_error()?` | 这条线程上最近一次失败的宿主调用叫什么、错在哪，写日志调试用。没有失败过是 `NOT_FOUND`。 |
| `on_islands_merged` | 合岛时怎么并一个槽 | `registrar.on_islands_merged(7, 1)?` | 只在 `on_load`。两座岛都写过这个槽时进 `Plugin::on_islands_merged`，返回留下的值；只有一边写过就留那一边的。回调里只能算，不能调别的函数读写世界。 |

## 从进服到延迟问候

下面三步可以放入[原生模板](../tools/plugin-template/src/lib.rs)的相应回调。`on_load` 中把 `registrar.api()` 保存在插件的 `api` 字段。玩家进入时按 UUID 排任务，任务执行时使用回调传回的当前句柄。

```rust
// on_load
registrar.event(abi::PLAYER_JOIN, abi::NORMAL, false, 1)?;
```

```rust
// on_event
if user == 1 {
    let uuid = self.api.player(event.player)?.uuid;
    self.api.run_on_player(uuid, 20, 2)?;
}
```

```rust
// on_task
if user == 2 {
    self.api.message(player, "欢迎来到竹林！")?;
}
```

WASM Rust 使用 `bamboo_wasm::api` 模块。下面的函数可以在能读取玩家资料的组件回调里调用。

```rust
fn greet_later(player: u64) -> Result<(), bamboo_wasm::Status> {
    use bamboo_wasm::api;
    let uuid = api::player(player)?.uuid;
    api::run_on_player(uuid, 20, 2)
}
```

组件没有文件，自己的数据存在宿主的键值表里，所有实例共用：`Shared<T>` 存一个值，`Counter` 存一个计数，`kv` 直接读写。原生插件用 `world_directory` 得到目录，自己写文件。见[组件自己的数据](plugin-api.md#组件自己的数据)。

```rust
use bamboo_wasm::{Counter, Status, api};

const VISITS: Counter = Counter::saved("visits");

fn count(player: u64) -> Result<(), Status> {
    api::message(player, &format!("第 {} 次访问", VISITS.add(1)?))
}
```

## 生命周期与回调

| 场景 | 原生 Rust | WASM Rust | 处理方式 |
|---|---|---|---|
| 加载 | `on_load` | `load` | 登记监听器和命令，返回插件实例。配置里的方块名、物品名可以当场[换成编号](plugin-api.md#查名字和编号)。组件须提供 `MANIFEST`。 |
| 启动与关闭 | `on_enable`、`on_disable` | `enable`、`disable` | 初始化运行状态、清理资源。不要保留回调里的借用对象。 |
| 事件 | `on_event`、`on_monitor` | `on_event` | 用 `user` 分流。用 `event.cancelled()` 查询，允许取消时调用 `event.set_cancelled(true)`。 |
| 命令 | `on_command`、`on_parsed_command` | 同名 | 前者接收参数文本，后者使用 `Arguments` 读取类型化参数。 |
| 补全 | `on_suggestion` | `on_suggestion` | 在当前补全请求中调用 `suggestions.add("home")?`。WASM 另有专用导入 `add-suggestion`。 |
| 任务 | `on_task`、`on_retired` | 同名 | 任务到期或目标退役。用调度时的 `user` 找到对应状态。 |
| 权限 | `on_permission`、`on_permission_query` | 同名 | 已登记的权限提供者返回是否允许。后者还能返回 `None`，表示没有意见、按缺省等级算，也能看到玩家在哪个维度（进服途中按主世界算）。原版命令（`minecraft.command.<名字>`）和选择器（`minecraft.command.selector`）也问它，组件的提供者除外。返回错误也按缺省等级算，要拒绝就明确答不允许。 |
| 区块副本 | `on_chunk` | 暂无 | `read_chunk` 读好了，在后台线程上收到 `ChunkCopy`，没有这一块时是 `None`。 |
| 合岛 | `on_islands_merged` | 同名 | 两座岛并成一座时，返回这个岛内临时值该留下什么。 |
| 同步调用 | `on_service_call` | 同名 | 别的插件调了你用 `provide_call` 发布的服务，返回答复。 |
| 开发重启 | `save_dev_state`、`restore_dev_state` | 同名 | 开发重启时可选保存和恢复状态，组件最多 1 MiB。详见[开发重启](plugin-guide.md#开发时少重启)。 |

## 返回值与错误处理

原生 Rust 通常返回 `Result<T, Status>`。C 从 `BambooHostTable` 调用函数指针，先检查表大小、ABI 小版本和指针是否可用，读取成功后再访问输出参数。标有容量的缓冲区不足时，按返回的所需长度重新分配。WASM 导入把成功值放在 `result` 中，错误号与原生契约一致。

| 状态 | 编号 | 如何处理 |
|---|---:|---|
| `OK` | 0 | 读取结果或继续执行。调度类调用成功表示已提交。 |
| `PANICKED` | 1 | 插件停用。查看宿主记录的失败回调，修复插件再重启。 |
| `NO_CONTEXT` | 2 | 检查是否在有效回调中，避免复用过期的临时句柄。 |
| `NOT_OWNED` | 3 | 检查区块是否加载、当前岛是否持有目标，或改为跟随目标调度。 |
| `NOT_FOUND` | 4 | 检查对象、注册名或键是否存在。 |
| `INVALID` | 5 | 核对值域、槽位、标识符、文本与二进制格式。 |
| `TOO_OLD` | 6 | 核对宿主版本和表长度。1.3 及更早的批量读取还要检查缓冲区容量。 |
| `UNAVAILABLE` | 7 | 当前上下文或事件阶段没有该能力，改用允许的回调。 |
| `REFUSED` | 8 | 操作被规则、资源上限或监听器拒绝，检查原因后再决定是否重试。 |
| `TOO_SMALL` | 9 | 只有 1.4 的函数会返回。缓冲区不够长，需要的长度已经写回，按它重新分配再调。Rust 包装会自己重试。 |
| `BUSY` | 10 | 只有 1.4 的函数会返回。过一会儿再试。 |
| `GONE` | 11 | 只有 1.4 的函数会返回。这个人已经离线，或者实体没了，不用重试。 |

例如，C 插件在回调里检查玩家生命值时，先确认表和输出指针有效。下例假设宿主已经通过 ABI 版本与表大小检查。

```c
BambooStatus read_health(const BambooHostTable *host, BambooHandle player, float *out) {
    if (!host || !out) return BAMBOO_INVALID;
    if (!host->health) return BAMBOO_TOO_OLD;
    return host->health(player, out);
}
```

### 每个函数会返回哪些错误码

下面几种哪个函数都可能返回，表里不再重复：

- `INVALID`：参数不合规矩，例如空指针、不是 UTF-8、数值越界、编号不存在。
- `NO_CONTEXT`：不在宿主的回调里（例如自己开的线程），关服开始以后再排任务也是它。
- `TOO_OLD`：宿主没有这个函数。1.3 以前的函数在 C 插件给的缓冲不够大时也是它，需要的长度写在长度参数里。
- `TOO_SMALL`：只有 1.4 的函数会返回，缓冲不够大，需要的长度同样写回。这两种 Rust SDK 都会自己加大缓冲再读。

表里的 `UNAVAILABLE` 除非另有说明，都是「当前这种回调碰不到它」，见[在哪条线程上](plugin-guide.md#你的代码会在哪条线程上跑)。做完才回头叫你的函数（返回以后进 `on_task` 或 `on_retired`）还会因为等着的太多返回 `REFUSED`，和 `run_global` 一样。失败的函数名和原因写在日志的 `last_failed_call` 里。目标是 `open_player` 的存档时，还可能是 `NOT_FOUND`（已经关了）、`GONE`（他进服以后又走了）、`BUSY`（他这一刻正在进服）。这几张表由测试 `statuses` 拿随机参数在各种回调里核对。

#### 登记与日志

| 函数 | 会返回 | 什么时候 |
|---|---|---|
| `log` `game_tick` `context_kind` `plugin_count` `plugin_enabled` | — | — |
| `listen` `command` `command_tree` `permission_node` `permission_tree` `register_channel` | — | 登记类的只能在 `on_load` 里调，别处返回 `NO_CONTEXT` |
| `permission_provider` | `REFUSED` | 只能在 `on_load` 里调。`REFUSED`：别的插件已经是权限提供者 |
| `plugin_id` | `NOT_FOUND` | `NOT_FOUND`：没有这个序号 |

#### 任务

| 函数 | 会返回 | 什么时候 |
|---|---|---|
| `run_global` `run_at` `run_on_player` `run_on_entity` `run_exclusive` | `REFUSED` | `REFUSED`：这个插件已经有 65,536 件在等 |
| `run_async` | `REFUSED` | `REFUSED`：排队的后台活太多 |
| `schedule` | `REFUSED` | `REFUSED`：这个插件已经有 4,096 个定时器 |
| `cancel_task` | — | 编号不对时 `out` 是 0，不算错误 |

#### 查表

| 函数 | 会返回 | 什么时候 |
|---|---|---|
| `find_block` `block_name` | `NOT_FOUND` | `NOT_FOUND`：没有这个名字或编号 |
| `registry_id` `registry_key` `in_tag` | `NOT_FOUND` `UNAVAILABLE` | `NOT_FOUND`：没有这个名字、编号或标签。`UNAVAILABLE`：群系、伤害类型和标签来自数据包，`on_load` 和没有世界的线程上查不到 |
| `parse_state` `format_state` | `NOT_FOUND` | `NOT_FOUND`：没有这种方块或状态，属性写错是 `INVALID` |

#### 玩家

| 函数 | 会返回 | 什么时候 |
|---|---|---|
| `player_info` `player_name` `inventory_slot` `set_inventory_slot` `health` `food` `experience` | `NOT_OWNED` `UNAVAILABLE` | `NOT_OWNED`：不在线，或在别的岛 |
| `set_health` `set_food` `set_experience` `set_game_mode` | `NOT_OWNED` `UNAVAILABLE` `REFUSED` | `REFUSED`：玩家已经死了，或被监听器拒绝 |
| `player_exhaustion` `set_player_exhaustion` | `NOT_OWNED` `UNAVAILABLE` `REFUSED` | `REFUSED`：玩家已经死了 |
| `request_teleport` | `NOT_OWNED` `UNAVAILABLE` `REFUSED` | `REFUSED`：玩家已经死了。目标维度或坐标不对是 `INVALID` |
| `message` `kick` | `NOT_OWNED` | `NOT_OWNED`：这个编号此刻没有人在线，在别的岛上不算。`message` 的 0 是广播，`kick` 的 0 没有人 |
| `title` `action_bar` `sound` `particles` `show_dialog` | `NOT_OWNED` `UNAVAILABLE` | `NOT_OWNED`：不在线，或在别的岛 |
| `send_payload` `player_channel` | `NOT_OWNED` `UNAVAILABLE` | `NOT_OWNED`：不在线、在别的岛，或通道没在 `on_load` 声明 |
| `has_permission` | `NOT_FOUND` `UNAVAILABLE` | `NOT_FOUND`：不在线。没装权限提供者时按默认规则答，不算错误 |
| `tab_header_footer` `tab_display_name` | `UNAVAILABLE` | `UNAVAILABLE`：这种回调改不了显示 |
| `scoreboard_read` `boss_bar_read` | `NOT_FOUND` `UNAVAILABLE` | `NOT_FOUND`：没有这个目标、队伍或 Boss 栏 |
| `scoreboard_write` `boss_bar_write` | `UNAVAILABLE` | `UNAVAILABLE`：这种回调改不了显示 |
| `open_chest` | `NOT_OWNED` `UNAVAILABLE` `REFUSED` | `REFUSED`：玩家死了、手上拿着东西、正开着别的窗口，或被监听器拒绝 |
| `chest_user` | `NOT_FOUND` `NOT_OWNED` `UNAVAILABLE` | `NOT_FOUND`：开着的不是本插件的这个窗口 |
| `finish_chest` | `NOT_FOUND` `NOT_OWNED` `UNAVAILABLE` `REFUSED` | `NOT_FOUND` 同上。`REFUSED`：不在这次点击的回调里，或已经答复过 |

#### 实体

| 函数 | 会返回 | 什么时候 |
|---|---|---|
| `entity_by_uuid` `entity_by_id` `entity_subject` `entity_velocity` `entity_name` `set_entity_name` `entity_tags` `set_entity_position` `remove_entity` | `NOT_OWNED` `UNAVAILABLE` | `NOT_OWNED`：实体不在了，或在别的岛 |
| `set_entity_velocity` `set_entity_tag` | `NOT_OWNED` `UNAVAILABLE` `REFUSED` | `REFUSED`：速度事件被取消、玩家死了，或标签已经满 1,024 个 |
| `set_entity_type` | `NOT_OWNED` `UNAVAILABLE` `REFUSED` | `REFUSED`：正骑着或被骑着，或这种实体不能换 |
| `entity_health` `set_entity_health` `entity_ai` `set_entity_ai` | `NOT_OWNED` `UNAVAILABLE` `REFUSED` | `REFUSED`：不是生物，或已经死了 |
| `spawn_entity` | `NOT_OWNED` `UNAVAILABLE` `REFUSED` | `REFUSED`：这种实体不能这样生成，或被监听器拒绝 |
| `ride_entity` | `NOT_OWNED` `UNAVAILABLE` `REFUSED` | `REFUSED`：已经骑着别的、会绕成一圈，或被监听器拒绝 |
| `entities_in` `players_in` | `NOT_OWNED` `UNAVAILABLE` `REFUSED` | `NOT_OWNED`：选区里有没加载或别的岛的区块。`REFUSED`：超过 16 个区块、候选或结果太多 |
| `raycast_entity` | `NOT_OWNED` `UNAVAILABLE` `REFUSED` | `NOT_OWNED`：路上有没加载或别的岛的区块。`REFUSED`：超过 64 格或候选太多 |
| `entity_target` | `NOT_FOUND` `NOT_OWNED` `UNAVAILABLE` | `NOT_FOUND`：没有目标 |
| `set_entity_target` `clear_entity_target` | `NOT_FOUND` `NOT_OWNED` `UNAVAILABLE` `REFUSED` | `NOT_FOUND`：生物已经死了，或目标不在。`REFUSED`：不能以它为目标 |

#### 效果、属性与战斗

| 函数 | 会返回 | 什么时候 |
|---|---|---|
| `effect` `remove_effect` | `NOT_FOUND` `NOT_OWNED` `UNAVAILABLE` `REFUSED` | `NOT_FOUND`：没有这个效果。`REFUSED`：生物已经死了，或被监听器拒绝 |
| `add_effect` | `NOT_OWNED` `UNAVAILABLE` `REFUSED` | `REFUSED`：免疫、已有更强的同种效果、已经死了，或被监听器拒绝 |
| `attribute` `set_attribute_base` `reset_attribute_base` `clear_attribute_modifiers` | `NOT_FOUND` `NOT_OWNED` `UNAVAILABLE` `REFUSED` | `NOT_FOUND`：这种生物没有这个属性。`REFUSED`：已经死了 |
| `attribute_modifier` `set_attribute_modifier` `remove_attribute_modifier` | `NOT_FOUND` `NOT_OWNED` `UNAVAILABLE` `REFUSED` | `NOT_FOUND`：没有这个属性或加成。`REFUSED`：已经死了，或本插件在这个属性上已有 32 个加成 |
| `equipment_drop_chance` `set_equipment_drop_chance` `reset_equipment_drop_chance` `mob_flags` `set_mob_flag` | `NOT_OWNED` `UNAVAILABLE` `REFUSED` | `REFUSED`：已经死了，或这种生物没有 |
| `air_supply` `set_air_supply` `freeze_ticks` `set_freeze_ticks` `fire_ticks` `set_fire_ticks` `damage_cooldown` `set_damage_cooldown` `absorption` `set_absorption` `fall_distance` `set_fall_distance` `is_grounded` `hurt_ticks` `last_damage` `eye_location` `entity_bounds` | `NOT_OWNED` `UNAVAILABLE` `REFUSED` | `REFUSED`：已经死了；设置时也可能是值超出这个生物的上限 |
| `event_damage` `damage_source` | `UNAVAILABLE` | `UNAVAILABLE`：不在受伤或死亡事件里 |
| `set_event_damage` | `UNAVAILABLE` `REFUSED` | `UNAVAILABLE` 同上。`REFUSED`：这个事件的伤害改不了 |

#### 导航与自定义 AI

| 函数 | 会返回 | 什么时候 |
|---|---|---|
| `can_navigate_to` `navigate_to` | `NOT_OWNED` `UNAVAILABLE` `REFUSED` | `NOT_OWNED`：目标或路线经过没加载、别的岛的区块。`REFUSED`：不会寻路的生物、别的插件正在控制、超过 64 格，或本刻规划次数用完 |
| `navigation` `navigation_node` `stop_navigation` `pause_navigation` `resume_navigation` `set_navigation_speed` | `NOT_FOUND` `NOT_OWNED` `UNAVAILABLE` `REFUSED` | `NOT_FOUND`：没有导航，或没有这个序号的节点。`REFUSED`：别的插件正在控制，或已经死了 |
| `home` `clear_home` `return_home` | `NOT_FOUND` `NOT_OWNED` `UNAVAILABLE` `REFUSED` | `NOT_FOUND`：没设过家。`REFUSED`：不会寻路的生物、别的插件正在控制，或已经死了 |
| `set_home` `look_at` `mob_jump` | `NOT_OWNED` `UNAVAILABLE` `REFUSED` | `REFUSED`：不会寻路的生物、别的插件正在控制，或已经死了 |
| `goal` `set_goal_enabled` `set_goal_priority` `remove_goal` | `NOT_FOUND` `NOT_OWNED` `UNAVAILABLE` `REFUSED` | `NOT_FOUND`：没有这个 `user` 的目标。`REFUSED`：已经死了，或不支持的生物 |
| `add_goal` | `NOT_OWNED` `UNAVAILABLE` `REFUSED` | `REFUSED`：已经有 16 个目标、`user` 重复、定时器满了、已经死了，或不支持的生物 |
| `goal_count` `clear_goals` | `NOT_OWNED` `UNAVAILABLE` `REFUSED` | `REFUSED`：已经死了，或不支持的生物 |

#### 方块与区域

| 函数 | 会返回 | 什么时候 |
|---|---|---|
| `read_block` `write_block` `biome` `heightmap` | `NOT_OWNED` `UNAVAILABLE` | `NOT_OWNED`：没加载、在别的岛，或超出世界高度 |
| `read_block_entity` `write_block_entity` `container_slot` | `NOT_FOUND` `NOT_OWNED` `UNAVAILABLE` | `NOT_FOUND`：这一格没有方块实体或容器 |
| `set_container_slot` | `NOT_FOUND` `NOT_OWNED` `UNAVAILABLE` `REFUSED` | `NOT_FOUND`：这一格没有容器。`REFUSED`：这一格放不下这种物品 |
| `owns_chunk` | `UNAVAILABLE` | `UNAVAILABLE`：这种回调不归任何岛。没加载不是错误，答案是「否」 |
| `snapshot_blocks` | `UNAVAILABLE` `REFUSED` | `REFUSED`：超过 32,768 格或 16 个区块。读不到的格子不算错误，是 `None` |
| `acquire_chunk_ticket` | `NOT_OWNED` `UNAVAILABLE` `REFUSED` | `NOT_OWNED`：世界之外的区块。`REFUSED`：编号用完了 |
| `release_chunk_ticket` | `NOT_OWNED` `UNAVAILABLE` | `NOT_OWNED`：不是本插件的票 |
| `world_stats` | `NOT_OWNED` | `NOT_OWNED`：不在独占任务或世界命令里 |
| `island_random` `set_island_value` | `NOT_OWNED` | `NOT_OWNED`：这种回调不归任何岛 |
| `island_value` | `NOT_FOUND` `NOT_OWNED` | `NOT_FOUND`：这座岛上没存过 |
| `world_clock` `set_world_time` `add_world_time` `set_clock_rate` `set_clock_paused` `world_weather` `set_weather` `world_border` `set_border_center` `set_border_size` `set_border_damage` `set_border_warning` | `NOT_OWNED` `UNAVAILABLE` | `NOT_OWNED`：没有这个维度，或这种回调碰不到它 |

#### 可见性

| 函数 | 会返回 | 什么时候 |
|---|---|---|
| `hide_from` `show_to` | `NOT_OWNED` `UNAVAILABLE` `REFUSED` | `NOT_OWNED`：观察者或目标不在本岛。`REFUSED`：对这名观察者已经藏了 1,024 个 |
| `is_hidden_from` `is_hidden_by_me` `hidden_count` `clear_hidden` | `NOT_OWNED` `UNAVAILABLE` | `NOT_OWNED`：观察者或目标不在本岛 |

#### 物品与数据

| 函数 | 会返回 | 什么时候 |
|---|---|---|
| `item_new` `item_decode` | `UNAVAILABLE` | `UNAVAILABLE`：世界还没打开 |
| `item_info` `item_count` `item_encode` `item_matches` | — | 句柄只在这次回调里有效，过期是 `NO_CONTEXT` |
| `item_component` `set_item_component` | `NOT_FOUND` `UNAVAILABLE` | `NOT_FOUND`：没有这个组件 |
| `item_from_slot` | `NOT_FOUND` `NOT_OWNED` `UNAVAILABLE` | `NOT_FOUND`：这一格没有容器。`NOT_OWNED`：对象不在本岛 |
| `item_to_slot` | `NOT_FOUND` `NOT_OWNED` `UNAVAILABLE` `REFUSED` | 同上。`REFUSED`：这一格放不下这种物品 |
| `commit_slots` | `NOT_FOUND` `NOT_OWNED` `UNAVAILABLE` `REFUSED` | `NOT_FOUND`：那里没有容器。`REFUSED`：不支持的容器、战利品还没生成，或放不下。被别人改过不是错误，返回那一格的编号 |
| `persistent_get` `persistent_remove` `persistent_has` `persistent_keys` | `NOT_FOUND` `NOT_OWNED` `UNAVAILABLE` | `NOT_FOUND`：没有这个键，或对象没有数据。`NOT_OWNED`：对象不在本岛 |
| `persistent_set` | `NOT_FOUND` `NOT_OWNED` `UNAVAILABLE` `REFUSED` | 同上。`REFUSED`：这个对象上插件存的数据满了 |

#### 事件里能改的内容

| 函数 | 会返回 | 什么时候 |
|---|---|---|
| `chat_replace` `chat_decorate` `chat_decorate_inline` `event_blocks` `set_event_blocks` `event_amount` `set_event_amount` `event_items` `set_event_items` | `UNAVAILABLE` | `UNAVAILABLE`：这个事件没有这项内容，或当前是观察者 |

#### 跨插件服务与账本

| 函数 | 会返回 | 什么时候 |
|---|---|---|
| `register_service` | `REFUSED` `UNAVAILABLE` | `REFUSED`：名字被占，或已经发布 32 个服务 |
| `service_provider` `service_version` | `NOT_FOUND` `UNAVAILABLE` | `NOT_FOUND`：没有这个服务 |
| `unregister_service` | `NOT_FOUND` `REFUSED` `UNAVAILABLE` | `NOT_FOUND` 同上。`REFUSED`：是别的插件发布的 |
| `service_request` | `NOT_FOUND` `REFUSED` `UNAVAILABLE` | `NOT_FOUND`：没有这个服务，版本不对是 `TOO_OLD`。`REFUSED`：没答完的请求太多 |
| `service_next` `service_sender` `service_payload` | `NOT_FOUND` `REFUSED` `UNAVAILABLE` | `NOT_FOUND`：没有请求，或已经过期。`REFUSED`：不是发给你的。`UNAVAILABLE`：还没用 `service_next` 取 |
| `service_reply` `service_response` `service_cancel` `service_pending` | `NOT_FOUND` `REFUSED` `UNAVAILABLE` | `NOT_FOUND`：没有这个请求，或已经过期。`REFUSED`：不是你的请求，或已经答复过。`UNAVAILABLE`：还没答复 |
| `open_currency` | `REFUSED` `UNAVAILABLE` | `REFUSED`：精度和原来不同、别的插件开着，或文件被占用。`UNAVAILABLE`：账本文件坏了或写不进去 |
| `currency_provider` `currency_decimals` `account` `balance` `can_afford` `transaction_id` `currency_accounts` `currency_supply` | `NOT_FOUND` `UNAVAILABLE` | `NOT_FOUND`：没有这种货币、账户或交易。`UNAVAILABLE`：账本坏了 |
| `deposit` `withdraw` `transfer` | `NOT_FOUND` `REFUSED` `UNAVAILABLE` | `NOT_FOUND` 同上。`REFUSED`：余额不够、超过上限，或同一个交易号已经用在别的交易上。`UNAVAILABLE`：账本写不进去，这笔没有生效 |

#### 玩家、名单和显示（1.4）

| 函数 | 会返回 | 什么时候 |
|---|---|---|
| `player_view` | `NOT_OWNED` `UNAVAILABLE` | `NOT_OWNED`：不在线，或在别的岛 |
| `online_players` | — | 任何线程 |
| `player_text` `find_player` `player_by_uuid` `known_name` | `NOT_FOUND` | 任何线程。`NOT_FOUND`：`player_text` 是不在线，别的是没来过 |
| `set_flight` | `NOT_OWNED` `UNAVAILABLE` | `NOT_OWNED`：不在线，或在别的岛 |
| `effects` | `NOT_OWNED` `UNAVAILABLE` `REFUSED` | `REFUSED`：不是生物，或已经死了 |
| `set_held_slot` `set_player_spawn` | `NOT_OWNED` `UNAVAILABLE` `REFUSED` | `REFUSED`：被监听器拒绝 |
| `respawn` | `NOT_OWNED` `UNAVAILABLE` `REFUSED` | `REFUSED`：人没死 |
| `capture_player` | `NOT_FOUND` `NOT_OWNED` `UNAVAILABLE` `REFUSED` | `NOT_FOUND`：传的存档句柄已经关了。`REFUSED`：死着的人、有物品编不出来，或超过 100 MiB |
| `restore_player` | `NOT_FOUND` `NOT_OWNED` `UNAVAILABLE` `REFUSED` `TOO_OLD` | `NOT_FOUND` 同上。`REFUSED`：死着的人，或换模式被监听器拒绝。`TOO_OLD`：数据比服务端新 |
| `player_spawn` | `NOT_FOUND` `NOT_OWNED` `UNAVAILABLE` | `NOT_FOUND`：没设过 |
| `set_hidden` `set_sees_hidden` `set_name_tag` `set_tab_order` | `GONE` | `GONE`：已经不在线 |
| `open_player` | `BUSY` `REFUSED` | `BUSY`：这个人已经有插件开着。`REFUSED`：自己开着的太多。没来过走 `on_retired` |
| `close_player` | `NOT_FOUND` | `NOT_FOUND`：不是自己打开的，或已经关了 |
| `title_json` `clear_title` `action_bar_json` `kick_json` `set_sidebar` `show_experience` `send_resource_pack` `remove_resource_pack` | `GONE` | `GONE`：已经不在线。在别的岛由宿主转交，不算错误 |
| `show_blocks` | `GONE` `NOT_OWNED` `REFUSED` | `GONE` 同上。`NOT_OWNED`：没有这个维度。`REFUSED`：他看到的假方块太多了 |
| `particles_at` `sound_at` | `NOT_OWNED` | `NOT_OWNED`：没有这个维度 |

#### 实体、伤害和物品（1.4）

| 函数 | 会返回 | 什么时候 |
|---|---|---|
| `spawn_entity_data` | `NOT_OWNED` `UNAVAILABLE` `REFUSED` | `REFUSED`：这种实体不能这样生成、UUID 已经有主，或被监听器拒绝 |
| `entity_data` | `NOT_OWNED` `UNAVAILABLE` | `NOT_OWNED`：在别的岛，或已经没了 |
| `merge_entity_data` `set_entity_rotation` `push` | `NOT_OWNED` `UNAVAILABLE` `REFUSED` | 同上。`REFUSED`：已经死了、实体不接受这份数据，或被监听器拒绝 |
| `damage` | `NOT_OWNED` `UNAVAILABLE` `REFUSED` | 同上。`REFUSED`：被拦下、无敌，或同一插件嵌套超过 4 层 |
| `raycast_block` `is_free` | `NOT_OWNED` `UNAVAILABLE` `REFUSED` | `NOT_OWNED`：路上有没加载或别的岛的区块。`REFUSED`：射线超过 64 格，或者人已经死了 |
| `teleport` `mount` | `NOT_OWNED` `UNAVAILABLE` `REFUSED` | `REFUSED`：已经死了；`mount` 还有已经骑着、本来就没骑、会绕成一圈，或被监听器拒绝 |
| `vehicle_of` | `NOT_FOUND` `NOT_OWNED` `UNAVAILABLE` `REFUSED` | `NOT_FOUND`：没骑着东西。`REFUSED`：人已经死了 |
| `passengers_of` `leashed_by` | `NOT_OWNED` `UNAVAILABLE` `REFUSED` | 同 `vehicle_of` |
| `give_item` `take_items` `count_items` | `NOT_FOUND` `NOT_OWNED` `UNAVAILABLE` `REFUSED` | `NOT_FOUND`：那里没有容器。`REFUSED`：死着的人，或战利品还没生成 |
| `drop_item` | `NOT_OWNED` `UNAVAILABLE` `REFUSED` | `REFUSED`：被监听器拒绝 |
| `set_cooldown` `cooldown` | `NOT_FOUND` `NOT_OWNED` `UNAVAILABLE` | `NOT_FOUND`：没有这种物品 |
| `give_experience` `damage_item` | `NOT_FOUND` `NOT_OWNED` `UNAVAILABLE` `REFUSED` | `NOT_FOUND`：那一格是空的。`REFUSED`：死着的人，或被监听器拒绝 |
| `roll_loot` | `NOT_FOUND` `NOT_OWNED` `UNAVAILABLE` | `NOT_FOUND`：没有这张表 |

#### 事件里能改的内容和窗口（1.4）

| 函数 | 会返回 | 什么时候 |
|---|---|---|
| `event_weapon` `event_item_copy` `event_grid` | `NOT_FOUND` `UNAVAILABLE` | `NOT_FOUND`：空手、空格或越界。`UNAVAILABLE`：这个事件没有这项内容 |
| `set_event_item_copies` `set_event_result` `set_event_sign_lines` `set_event_vector` `set_death_outcome` `chat_recipients` `chat_content` `set_event_text` | `UNAVAILABLE` `REFUSED` | `UNAVAILABLE` 同上，或当前是观察者。`REFUSED`：这一次改不了 |
| `deny_login_json` | `REFUSED` `UNAVAILABLE` | 不在登录事件里是 `NO_CONTEXT`。`REFUSED`：当前是观察者 |
| `open_window` `open_merchant` | `NOT_OWNED` `UNAVAILABLE` `REFUSED` | `REFUSED`：死着的人，或被监听器拒绝 |
| `window_item` `set_window_slots` `window_text` `close_window` | `NOT_FOUND` `NOT_OWNED` `UNAVAILABLE` `REFUSED` | `NOT_FOUND`：空格，或开着的不是本插件的这个窗口 |

#### 方块、结构和地图（1.4）

| 函数 | 会返回 | 什么时候 |
|---|---|---|
| `block_info` `turn_state` | — | 任何线程。没有这个状态是 `INVALID` |
| `block_entities_in` | `NOT_OWNED` `UNAVAILABLE` `REFUSED` | `NOT_OWNED`：有一列没加载或在别的岛。`REFUSED`：区块太多 |
| `fill_blocks` `write_area` `set_biome` | `NOT_OWNED` `UNAVAILABLE` `REFUSED` | 同上。`REFUSED`：超过 65,536 格，或区块太多 |
| `write_blocks` | `NOT_OWNED` `UNAVAILABLE` | 不在手里的格子跳过，不算错误 |
| `capture_structure` | `NOT_OWNED` `UNAVAILABLE` `REFUSED` | `REFUSED`：模板太多或太大 |
| `decode_structure` | `REFUSED` `TOO_OLD` | 任何线程。`REFUSED` 同上。`TOO_OLD`：数据版本比服务端新 |
| `encode_structure` `structure_info` `free_structure` | `NOT_FOUND` | 任何线程。`NOT_FOUND`：不是自己的模板，或已经放掉 |
| `place_structure` | `NOT_FOUND` `NOT_OWNED` `UNAVAILABLE` `REFUSED` | `NOT_FOUND` 同上。`NOT_OWNED`：`PLACE_NOW` 时有一列不在手里 |
| `create_map` | `UNAVAILABLE` `REFUSED` | `REFUSED`：编号用完了 |
| `paint_map` `send_map` | `NOT_FOUND` `UNAVAILABLE` `GONE` | `NOT_FOUND`：没有这张图。`GONE`：`send_map` 的人已经不在线 |
| `read_chunk` `regenerate_chunk` | `NOT_FOUND` `UNAVAILABLE` `REFUSED` | `NOT_FOUND`：没有这个维度。`REFUSED`：`read_chunk` 等着的太多 |
| `watch_blocks` | — | 只能在 `on_load` 里调，别处是 `NO_CONTEXT` |

#### 维度、区域和区块票（1.4）

| 函数 | 会返回 | 什么时候 |
|---|---|---|
| `dimensions` `server_metrics` | — | 任何线程 |
| `dimension_key` `find_dimension` `dimension_info` | `NOT_FOUND` | 任何线程。`NOT_FOUND`：没有这个维度 |
| `world_directory` | `UNAVAILABLE` | 任何线程。`UNAVAILABLE`：世界不存盘 |
| `game_rule` | `NOT_FOUND` `UNAVAILABLE` | `NOT_FOUND`：没有这个维度或规则 |
| `set_game_rule` | `NOT_FOUND` `UNAVAILABLE` `REFUSED` | 同上。`REFUSED`：规则属于没开的试验内容，值不对是 `INVALID` |
| `world_spawn` | `UNAVAILABLE` | `UNAVAILABLE`：这种回调碰不到它 |
| `set_world_spawn` | `NOT_FOUND` `UNAVAILABLE` | `NOT_FOUND`：没有这个维度。`UNAVAILABLE`：这种回调碰不到它 |
| `when_loaded` `acquire_chunk_ticket_at` | `NOT_FOUND` `NOT_OWNED` `UNAVAILABLE` `REFUSED` | `NOT_FOUND`：没有这个维度。`REFUSED`：票太多 |
| `chunk_tickets` | `UNAVAILABLE` | `UNAVAILABLE`：这种回调碰不到它 |
| `watch_region` | `NOT_FOUND` `UNAVAILABLE` `REFUSED` | `NOT_FOUND`：没有这个维度。`REFUSED`：圈得太多 |
| `unwatch_region` | `NOT_OWNED` `NOT_FOUND` `UNAVAILABLE` | `NOT_OWNED`：是别的插件的区域。`NOT_FOUND`：已经撤掉了 |
| `listen_in` | — | 只能在 `on_load` 里调，别处是 `NO_CONTEXT` |
| `island_time_left` | `NOT_OWNED` `UNAVAILABLE` | `NOT_OWNED`：这种回调不归任何岛 |

#### 命令、共享账本和自己的线程（1.4）

| 函数 | 会返回 | 什么时候 |
|---|---|---|
| `reply` `sender_info` | — | 只在命令回调里，别处是 `NO_CONTEXT` |
| `run_command` `refresh_commands` | `GONE` `REFUSED` `UNAVAILABLE` | `GONE`：那个玩家已经不在线 |
| `permission_node_at` | `NOT_FOUND` | 任何线程。`NOT_FOUND`：数完了 |
| `override_command` | `REFUSED` | 只能在 `on_load` 里调。`REFUSED`：别的插件先占了 |
| `share_currency` `currency_top` | `NOT_FOUND` `REFUSED` `UNAVAILABLE` | `NOT_FOUND`：没有这种货币。`REFUSED`：不是它的提供者。`UNAVAILABLE`：账本坏了 |
| `sync_currency` | `NOT_FOUND` `UNAVAILABLE` | 只在后台任务里，别处是 `NO_CONTEXT`。`UNAVAILABLE`：账本写不进去 |
| `provide_call` | `REFUSED` `UNAVAILABLE` | `REFUSED`：名字被占，或发布得太多 |
| `call_service` | `NOT_FOUND` `REFUSED` `BUSY` `TOO_OLD` `UNAVAILABLE` | `NOT_FOUND`：没人提供。`REFUSED`：对方出错，或套得太深。`BUSY`：对方正忙。`TOO_OLD`：版本不对 |
| `remote` | — | 任何回调 |
| `last_error` | `NOT_FOUND` | `NOT_FOUND`：这次回调里还没有失败过 |
| `remote_schedule` `remote_log` | `REFUSED` | 插件停用或关服以后是 `NO_CONTEXT`。`REFUSED`：等着的太多 |
| `run_together` | `REFUSED` `UNAVAILABLE` | 有人不在线走 `on_retired` |
| `retire_reason` | — | 只在 `on_retired` 里，别处是 `NO_CONTEXT` |
| `on_islands_merged` | — | 只能在 `on_load` 里调，别处是 `NO_CONTEXT` |

完整约定见[插件 API](plugin-api.md)、[1.3 的接口约定](plugin-api-1.3.md)和[组件资源限制](plugin-api.md#资源上限)。
