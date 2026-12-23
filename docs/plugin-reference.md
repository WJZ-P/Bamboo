# 插件接口速查

面向 Bamboo 1.3 开发版。按任务查找宿主函数，按游戏行为查找[事件和字段](https://wjz-p.github.io/Bamboo/plugins.html)。第一次写插件可先看[开发包和安装教程](plugin-guide.md)或[完整示例](#从进服到延迟问候)。

原生 Rust 在 `on_load` 中用 `let api = registrar.api();` 取得 `Api`，可把它存在插件里。下文的 `player` 和 `entity` 是当前回调的句柄，`dim` 是维度句柄，`pos` 是整数方块坐标。示例是独立的调用片段，`?` 代表向上传递错误：从回调里返回的错误只算这一次没做成，宿主记日志，插件照常工作。玩家离线、区块卸载这类可预期的情况，想接着做后面的事就在回调内处理。

WASM Rust 在 `load` 中登记，运行时用 `bamboo_wasm::api` 模块。组件示例中的 `api::` 指 `bamboo_wasm::api`，`item` 是物品副本，`key` 是已声明的持久键。下表以 `BambooHostTable` 的字段名索引，另见 [C 头文件](../crates/mc-bamboo-plugin-abi/include/bamboo_plugin.h)、[组件 WIT](../plugins/wasm-host/wit/1.3.0/plugin.wit)和[回调权限表](plugin-api.md#回调中的同步能力)。

## 日志与注册

`registrar` 只在加载时用于注册。`user` 是插件自选的 64 位标记，宿主调用对应回调时原样传回。命令不要带斜杠。日志可用 `let logger = registrar.logger();` 取得的对象输出。

| 接口 | 作用 | 原生 Rust 调用 | 参数、返回与注意事项 |
|---|---|---|---|
| `log` | 写一行插件日志 | `logger.log(abi::LOG_INFO, "ready")` | 传日志级别和文本，原生直接返回 `Status`。组件使用 `api::log`，单行上限 4,096 字节。 |
| `listen` | 订阅事件 | `registrar.event(abi::PLAYER_JOIN, abi::NORMAL, false, 1)?` | 依次为事件编号、优先级、是否跳过已取消事件、回调标记。普通监听进入 `on_event`，只读观察用 `registrar.monitor`。 |
| `command` | 注册简单命令 | `registrar.command("home", 0, 2)?` | 名称、最低 OP 等级、回调标记。`on_command` 收到发送者和未解析的参数文本。建议用插件限定名避免重名。 |
| `command_tree` | 注册带类型参数的命令树 | `registrar.command_tree(scope, nodes)?` | `scope` 决定执行位置。节点指定父节点、参数类型、执行和补全标记。解析后进入 `on_parsed_command`。 |
| `permission_node` | 声明权限节点 | `registrar.permission_node("home.use", 0)?` | 节点名与默认最低 OP 等级 0–4。无外部提供者时按此等级判断。 |
| `permission_provider` | 接管玩家权限查询 | `registrar.permission_provider(3)?` | 标记交给 `on_permission`。全服只能有一个提供者，重复登记返回 `REFUSED`。需要支持并发查询。 |
| `permission_tree` | 给命令树逐节点指定权限 | `registrar.command_tree_with_permissions(scope, nodes, permissions)?` | 权限数组和节点等长。`None` 沿用等级，指定节点名时等级填 0。执行时检查从根到当前节点的权限。 |
| `has_permission` | 查询玩家是否有权限 | `api.has_permission(player, "home.use")?` | 返回布尔值。查询在线玩家，跨岛时可读取名单快照。无提供者时未知节点返回假。 |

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
| `remove_effect` | 移除状态效果 | `api.remove_effect(player, effect_id)?` | 传效果注册编号。未生效时返回 `NOT_FOUND`。 |
| `inventory_slot` | 读取背包格摘要 | `api.inventory_slot(player, 0)?` | 快捷栏 0–8，主背包 9–35，护甲 36–39，副手 40。返回种类和数量，空格数量为 0。 |
| `set_inventory_slot` | 写入背包格摘要 | `api.set_inventory_slot(player, 0, value)?` | `Item` 只含种类和数量。同种保留组件，换种使用默认组件。多格同时改变用 `commit_slots`。 |
| `request_teleport` | 申请玩家传送 | `api.request_teleport(player, destination, yaw, pitch, 7)?` | 传位置、朝向和标记。成功表示请求已登记。到达后进入 `on_task`，被替换、取消或离线时进入 `on_retired`。 |
| `kick` | 提交断开连接请求 | `api.kick(player, "服务器维护")?` | 可从全局或其他岛提交，不在线返回 `NOT_OWNED`。由连接所属线程向该玩家发送文本原因。 |

## 消息、聊天与显示

标题、动作栏、声音和粒子需要完整的玩家上下文。修改聊天内容只在 `PlayerChat` 普通监听器中生效。观察者用于读取最终结果。详见[聊天格式](plugin-api.md#聊天格式)。

| 接口 | 作用 | 原生 Rust 调用 | 参数、返回与注意事项 |
|---|---|---|---|
| `message` | 发送系统消息 | `api.message(player, "欢迎加入")?` | 玩家句柄为 0 时广播。人在别的岛上也送得到，不在线或编造的编号返回 `NOT_OWNED`。纯文本用 `message`，JSON 文本组件用 `message_json`。 |
| `show_dialog` | 打开原版对话框 | `api.show_dialog(player, &dialog.to_string())?` | 仅本岛或世界上下文的单个玩家，禁止广播。传入原版内联对话框 JSON（最多 65535 字节），例如 type 为 minecraft:multi_action，带 title 和非空 actions。命令以玩家身份执行。 |
| `open_chest` | 打开只读虚拟箱 | `api.open_chest(player, "菜单", &slots, page)?` | slots 为 9–54 格的整行 Option<ItemCopy>，None 留空，显示副本不会写入背包。标题是纯文本，page 是插件自定义 u64 标记。返回 i32 窗口号，不替换其他插件或真实容器。 |
| `chest_user` | 识别自己打开的窗口 | `api.chest_user(player, click.container)?` | 返回 open_chest 时的标记。非本插件窗口、旧窗口及其他容器返回 NOT_FOUND；监听 InventoryClick 时应跳过而不是传播该错误。 |
| `finish_chest` | 完成一次虚拟箱点击 | `api.finish_chest(player, click.container, "/help")?` | 仅限自己窗口的有效 InventoryClick，每次最多接受一次。空串只关闭，否则须为带斜杠的玩家命令，最长 256 字节。事件未取消且插件仍启用才关窗并进入正常玩家命令流程。 |
| `title` | 在屏幕中央显示标题 | `api.title(player, "准备", "倒计时 3 秒")?` | 依次传玩家、主标题和副标题。 |
| `action_bar` | 在快捷栏上方显示提示 | `api.action_bar(player, "已进入保护区")?` | 传玩家和短文本，适合临时状态提示。 |
| `sound` | 在玩家位置播放声音 | `api.sound(player, sound_id, 1.0, 1.0)?` | 使用声音注册编号、音量和音高。后两项须为有限非负数。 |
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
| `ride_entity` | 上下坐骑 | `api.ride_entity(entity, vehicle)?` | 第一个句柄为乘客，第二个为坐骑。传 0 表示下坐骑。 |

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
| `hide_from` | 对单名玩家隐藏目标 | `api.hide_from(viewer, target)?` | 目标为玩家或非玩家实体，下一次追踪同步时移除。 |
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
| `unregister_service` | 注销服务 | `api.unregister_service("guard.check")?` | 仅提供者可操作，清理未完成请求。 |
| `service_provider` | 发现服务提供者 | `api.service_provider("guard.check")?` | 返回启用中的插件 ID。 |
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
| `open_currency` | 打开或创建货币 | `api.open_currency("coins", 2)?` | 提供者独占写权限，恢复已提交交易。精度为 0 到 9。 |
| `currency_provider` | 查询货币提供者 | `api.currency_provider("coins")?` | 返回管理该货币的插件 ID。 |
| `currency_decimals` | 读取货币精度 | `api.currency_decimals("coins")?` | 所有金额均以最小整数单位表示。 |
| `account` | 查询账户 | `api.account("coins", uuid)?` | 只读，未开户返回零余额和版本 0。 |
| `balance` | 查询余额 | `api.balance("coins", uuid)?` | 离线玩家也可按 UUID 查询。 |
| `can_afford` | 检查余额 | `api.can_afford("coins", uuid, 250)?` | 只作提示，扣款仍在提交时检查。 |
| `deposit` | 入账 | `api.deposit("coins", uuid, 500, 1)?` | 返回交易序号，重复使用相同请求号和参数不会重复入账。 |
| `withdraw` | 扣款 | `api.withdraw("coins", uuid, 200, 2)?` | 余额不足拒绝，失败不占用请求号。 |
| `transfer` | 转账 | `api.transfer("coins", alice, bob, 100, 3)?` | 单笔同时修改双方，拒绝自转、负余额和溢出。 |
| `transaction_id` | 按请求号核对交易 | `api.transaction_id("coins", 3)?` | 仅提供者可读，返回已提交的交易序号。 |
| `currency_accounts` | 统计账户数 | `api.currency_accounts("coins")?` | 统计该货币发生过交易的 UUID 数。 |
| `currency_supply` | 读取流通总额 | `api.currency_supply("coins")?` | 返回所有账户余额之和，转账不会改变总额。 |

## 方块、区域与注册表

`BlockPos` 使用方块坐标。`Area` 只覆盖一个维度，下界包含、上界不包含，最多横跨 16 个区块列。区块没有交付或不归当前回调持有时，优先处理 `NOT_OWNED`，不要在回调里等待加载。详见[区域接口](plugin-api-1.3.md#回调与空间)。

| 接口 | 作用 | 原生 Rust 调用 | 参数、返回与注意事项 |
|---|---|---|---|
| `read_block` | 读取一个方块状态 | `api.read_block(dim, pos)?` | 返回状态句柄。可用 `format_state` 查看具体属性。 |
| `write_block` | 写入方块状态 | `api.write_block(dim, pos, state)?` | 传维度、坐标和状态句柄。要求可写上下文，世界方块事件中的只读借用不能直接写。 |
| `find_block` | 按名称查默认状态 | `api.find_block("minecraft:stone")?` | 返回可传给 `write_block` 的状态句柄。指定属性时改用 `parse_state`。 |
| `block_name` | 查询方块注册名 | `api.block_name(state)?` | 返回该状态所属方块的名称。完整属性另用 `format_state`。 |
| `parse_state` | 解析带属性的状态 | `api.parse_state("minecraft:oak_log[axis=x]")?` | 省略的属性取默认值。未知属性、重复键或非法值会被拒绝，不修改世界。 |
| `format_state` | 规范化状态字符串 | `api.format_state(state)?` | 返回命名空间、方块名和全部属性。可与 `parse_state` 配合使用。 |
| `snapshot_blocks` | 批量读取区域方块 | `api.snapshot_blocks(area)?` | 一次最多 32,768 格、16 个区块，按 y、z、x 顺序返回，x 最快。不可读格为 `None`，与空气区分。经常读就用 `api.read_blocks(area, &mut blocks)?`，`Blocks` 反复用不再分配，`blocks.get(pos)` 按坐标取。写回前重新检查现场。 |
| `players_in` | 列出区域内玩家 | `api.players_in(area)?` | 返回按编号排列的句柄。必须持有全部区块列。候选上限 4,096，结果上限 256，超出返回 `REFUSED`。 |
| `read_block_entity` | 读取方块实体数据 | `api.read_block_entity(dim, pos)?` | 返回未压缩的网络 NBT 字节，根为无名复合标签，包含位置和类型。 |
| `write_block_entity` | 写回方块实体数据 | `api.write_block_entity(dim, pos, nbt_bytes)?` | 使用同一网络 NBT 格式。坐标和类型取目标实际值，通过校验后标记存档和客户端更新。 |
| `container_slot` | 读取容器格摘要 | `api.container_slot(dim, pos, 0)?` | 格号从 0 开始，双箱按单侧访问。首次访问有战利品表的容器可能触发解包。 |
| `set_container_slot` | 写入容器格摘要 | `api.set_container_slot(dim, pos, 0, value)?` | 使用 `Item`。越界或超过堆叠上限返回 `INVALID`，某些特殊容器会拒绝写入。 |
| `biome` | 查询位置所在群系 | `api.biome(dim, pos)?` | 返回插值后的群系注册编号。如果选中邻列，也需要持有该列。 |
| `heightmap` | 查询一列的高度 | `api.heightmap(dim, x, z, abi::HEIGHT_WORLD_SURFACE)?` | 参数为方块 X/Z 和高度图种类。返回最高匹配方块上方一格的 Y，空列返回世界底部。 |
| `registry_id` | 把注册名转为编号 | `api.registry_id(abi::REGISTRY_ITEM, "minecraft:apple")?` | 传注册表种类和完整键。支持物品、方块、实体类型、效果、声音、群系、属性和伤害类型。方块编号不能当作状态句柄使用。 |
| `registry_key` | 把注册编号转为键 | `api.registry_key(abi::REGISTRY_ITEM, item_id)?` | 返回带命名空间的注册名。跨版本保存时优先存键，重载后重新查询。 |
| `in_tag` | 检查注册项所属标签 | `api.in_tag(abi::REGISTRY_BLOCK, block_id, "minecraft:logs")?` | 标签名不加井号。返回布尔值。没有可用的世界标签表时返回 `UNAVAILABLE`。 |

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
| `scoreboard_write` | 提交一条计分板变更 | `api.edit_scoreboard(ScoreboardEdit::SetScore("kills", holder, 3))?` | `ScoreboardEdit` 可增删目标、设置得分和队伍。提交成功不保证只读准则或已删除的目标能写入。 |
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

## 生命周期与回调

| 场景 | 原生 Rust | WASM Rust | 处理方式 |
|---|---|---|---|
| 加载 | `on_load` | `load` | 登记监听器和命令，返回插件实例。组件须提供 `MANIFEST`。 |
| 启动与关闭 | `on_enable`、`on_disable` | `enable`、`disable` | 初始化运行状态、清理资源。不要保留回调里的借用对象。 |
| 事件 | `on_event`、`on_monitor` | `on_event` | 用 `user` 分流。用 `event.cancelled()` 查询，允许取消时调用 `event.set_cancelled(true)`。 |
| 命令 | `on_command`、`on_parsed_command` | 同名 | 前者接收参数文本，后者使用 `Arguments` 读取类型化参数。 |
| 补全 | `on_suggestion` | `on_suggestion` | 在当前补全请求中调用 `suggestions.add("home")?`。WASM 另有专用导入 `add-suggestion`。 |
| 任务 | `on_task`、`on_retired` | 同名 | 任务到期或目标退役。用调度时的 `user` 找到对应状态。 |
| 权限 | `on_permission` | `on_permission` | 已登记的权限提供者返回是否允许。 |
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
| `TOO_OLD` | 6 | 核对宿主版本和表长度。批量读取还要检查缓冲区容量。 |
| `UNAVAILABLE` | 7 | 当前上下文或事件阶段没有该能力，改用允许的回调。 |
| `REFUSED` | 8 | 操作被规则、资源上限或监听器拒绝，检查原因后再决定是否重试。 |

例如，C 插件在回调里检查玩家生命值时，先确认表和输出指针有效。下例假设宿主已经通过 ABI 版本与表大小检查。

```c
BambooStatus read_health(const BambooHostTable *host, BambooHandle player, float *out) {
    if (!host || !out) return BAMBOO_INVALID;
    if (!host->health) return BAMBOO_TOO_OLD;
    return host->health(player, out);
}
```

### 每个函数会返回哪些错误码

下面三种哪个函数都可能返回，表里不再重复：

- `INVALID`：参数不合规矩，例如空指针、不是 UTF-8、数值越界、编号不存在。
- `NO_CONTEXT`：不在宿主的回调里（例如自己开的线程），关服开始以后再排任务也是它。
- `TOO_OLD`：宿主没有这个函数。C 插件给的缓冲不够大时也是它，需要的长度写在长度参数里。Rust SDK 会自己加大缓冲再读。

表里的 `UNAVAILABLE` 除非另有说明，都是「当前这种回调碰不到它」，见[在哪条线程上](plugin-guide.md#你的代码会在哪条线程上跑)。失败的函数名和原因写在日志的 `last_failed_call` 里。这几张表由测试 `statuses` 拿随机参数在各种回调里核对。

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
| `find_block` `block_name` `registry_key` | `NOT_FOUND` | `NOT_FOUND`：没有这个名字或编号 |
| `registry_id` `in_tag` | `NOT_FOUND` `UNAVAILABLE` | `NOT_FOUND`：没有这个名字或标签。`UNAVAILABLE`：这种注册表来自数据包，世界还没打开 |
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
| `send_payload` `player_channel` | `NOT_OWNED` `UNAVAILABLE` | `NOT_OWNED`：不在线，或在别的岛。通道没在 `on_load` 声明是 `INVALID` |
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
| `item_info` `item_count` `item_encode` `item_matches` | — | 句柄只在这次回调里有效，过期是 `INVALID` |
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

完整约定见[插件 API](plugin-api.md)、[1.3 新接口](plugin-api-1.3.md)和[组件资源限制](plugin-api.md#资源上限)。
