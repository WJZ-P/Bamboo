# 协议覆盖表

26.3 协议 777 的四个阶段共 259 项，其中向服务端 86 项，向客户端 173 项。另列握手意图 1 项。包名省略 `minecraft:`，ID 为阶段及方向内的十进制编号。同名包在不同阶段分别计数。

## 0. 总览

| 阶段 | serverbound 收到后处理 | serverbound 忽略 | clientbound 会发 | clientbound 从不发 |
|---|---:|---:|---:|---:|
| status | 2 | 0 | 2 | 0 |
| login | 5 | 0 | 5 | 1 |
| configuration | 8 | 2 | 11 | 10 |
| play | 68 | 1 | 133 | 11 |
| 四阶段合计 | 83 | 3 | 151 | 22 |
| handshake | 1 | 0 | 0 | 0 |

以官方 `reports/packets.json` 和各阶段双向注册表为准。服务端方向查登录、配置、游戏、状态及公共监听器。客户端方向查包的构造、工厂、单例和最终发送方法，区分注册编解码器和实际发送。表中「不适用」指发行版独立服在该阶段没有发送点或收到后直接返回。扩展功能单列，计入能处理或能发送的包。

## 1. Serverbound

所有注册 ID 都能进入连接任务。「忽略」表示不处理业务内容，未知 ID 也由 `Other` 分支跳过。未请求的 Cookie 回应等属于已知协议错误，校验后向客户端返回断开原因。已知包的帧错误及解码失败另算，创造栏物品的兼容处理见 `blocks-inventory.md` 2.5。

「岛上」指玩家所在的区域线程。「主控」指 `world/island_inbound.rs` 中需要全局状态或跨岛的处理。

### 1.1 handshake、status、login

| 阶段 | 方向 | ID | 包 | Bamboo 状态 | 官方独立服时机或处理 | Bamboo 处理结果或发送位置 |
|---|---|---:|---|---|---|---|
| handshake | serverbound | 0 | `intention` | 处理 | 按意图区分查询、登录和转服，检查协议版本 | `connection/mod.rs` 读意图和地址，分到状态、登录或转服 |
| status | serverbound | 0 | `status_request` | 处理 | 首次请求回服务器状态，重复请求断开 | `connection/status.rs` 回 `status_response`，MOTD、人数、玩家样本、图标 |
| status | serverbound | 1 | `ping_request` | 处理 | 原样回显时间戳并结束连接 | `connection/status.rs` 回 `pong_response` 后关连接 |
| login | serverbound | 0 | `hello` | 处理 | 校验名字，在线模式发加密挑战，否则验证离线档案 | `connection/login.rs`，名字校验，在线模式走加密 |
| login | serverbound | 1 | `key` | 处理 | 校验挑战并启用加密，向会话服务验证玩家身份 | `connection/login.rs`，解密共享密钥、会话服务器认证 |
| login | serverbound | 2 | `custom_query_answer` | 扩展处理 | 独立服没有主动询问，收到回应就断开 | `connection/forwarding.rs` 处理已请求的代理转发结果，其余用意外回应原因断开 |
| login | serverbound | 3 | `login_acknowledged` | 处理 | 确认登录成功，切换到配置协议 | `connection/login.rs` 切到配置阶段 |
| login | serverbound | 4 | `cookie_response` | 拒绝 | 没有待答请求，按意外回应断开 | 校验后回 `multiplayer.disconnect.unexpected_query_response` 并断开 |

### 1.2 configuration

| 阶段 | 方向 | ID | 包 | Bamboo 状态 | 官方独立服时机或处理 | Bamboo 处理结果或发送位置 |
|---|---|---:|---|---|---|---|
| configuration | serverbound | 0 | `client_information` | 处理 | 保存语言、视距等选项供进服使用 | `connection/configuration.rs` 记下，进服时交给世界线程 |
| configuration | serverbound | 1 | `cookie_response` | 拒绝 | 没有待答请求，按意外回应断开 | 校验后回 `multiplayer.disconnect.unexpected_query_response` 并断开 |
| configuration | serverbound | 2 | `custom_payload` | 忽略 | 不适用，公共监听器直接返回 | 不转交世界线程。归插件事件分支 |
| configuration | serverbound | 3 | `finish_configuration` | 处理 | 核对结束任务，切换协议并安排玩家进服 | `connection/configuration.rs` 进 Play |
| configuration | serverbound | 4 | `keep_alive` | 处理 | 校验待答的心跳 ID，错答或抢答按超时断开 | `connection/configuration.rs` 核对心跳，失败回 `disconnect.timeout` |
| configuration | serverbound | 5 | `pong` | 忽略 | 不适用，公共监听器直接返回 | 公共包按 ID 跳过 |
| configuration | serverbound | 6 | `resource_pack` | 处理 | 拒绝必需包就断开，终态结束资源包任务 | `connection/configuration.rs`，拒绝必需的资源包就断开，最终回应结束资源包这一步 |
| configuration | serverbound | 7 | `select_known_packs` | 处理 | 核对已知包，发送注册表与标签并推进配置 | `connection/configuration.rs`，确认官方核心包后发注册表和标签。归数据包注册表分支 |
| configuration | serverbound | 8 | `custom_click_action` | 处理 | 记录自定义点击事件及附加数据 | `connection/mod.rs` 记一行 debug 日志 |
| configuration | serverbound | 9 | `accept_code_of_conduct` | 处理 | 结束当前行为准则任务，阶段不符时报错 | `connection/configuration.rs`，在等行为准则时结束这一步，接着推资源包或结束配置，别的时候收到就断开（官方 `finishCurrentTask` 抛异常） |

### 1.3 play

| 阶段 | 方向 | ID | 包 | Bamboo 状态 | 官方独立服时机或处理 | Bamboo 处理结果或发送位置 |
|---|---|---:|---|---|---|---|
| play | serverbound | 0 | `accept_teleportation` | 处理 | 匹配待确认传送，更新位置并允许继续移动 | 岛上，`movement.rs`，对上等着的传送 ID 才放开移动 |
| play | serverbound | 1 | `attack` | 处理 | 检查攻击对象、范围和交互权限，执行攻击 | 岛上，`player_hurt.rs` / `player_attack.rs`，近战伤害、击退、横扫、暴击、耐久。归战斗物品分支 |
| play | serverbound | 2 | `block_entity_tag_query` | 处理 | 有权限且存在方块实体时回存档数据 | 岛上，`entity_pick.rs`，等级至少 2 时回 `tag_query` |
| play | serverbound | 3 | `bundle_item_selected` | 处理 | 选择指定槽位收纳袋内的物品 | 岛上，`menu`。归战斗物品分支 |
| play | serverbound | 4 | `change_difficulty` | 处理 | 校验权限后请求修改难度，受难度锁和极限模式限制 | 主控，`command/world_settings.rs`，等级至少 2，锁定后不生效，极限模式一律困难，再广播 |
| play | serverbound | 5 | `change_game_mode` | 处理 | 校验权限后切换游戏模式 | 主控，`world.rs`（F3+N、F3+F4） |
| play | serverbound | 6 | `chat_ack` | 处理 | 从已见消息窗口移除已确认的偏移量 | 岛上，`secure_chat.rs` |
| play | serverbound | 7 | `chat_command` | 处理 | 解析并执行不带签名的命令 | 主控，`command`。归进度命令分支 |
| play | serverbound | 8 | `chat_command_signed` | 处理 | 校验时间、已读记录及参数签名，再执行命令 | 主控，`command`，签名校验在 `secure_chat.rs`。归进度命令分支 |
| play | serverbound | 9 | `chat` | 处理 | 校验消息和已读记录，按聊天设置广播 | 主控，`chat.rs` |
| play | serverbound | 10 | `chat_session_update` | 处理 | 验证聊天公钥，发布新会话 | 主控，`secure_chat.rs` |
| play | serverbound | 11 | `chunk_batch_received` | 处理 | 按客户端回报调整区块批次速率 | 岛上，`chunk_tracking.rs`，按客户端报的速度调下一批的大小 |
| play | serverbound | 12 | `client_command` | 处理 | 处理重生请求，或返回统计及游戏规则 | 重生交主控（可能换维度、极限模式转旁观），统计（`award_stats`）和游戏规则值在岛上 |
| play | serverbound | 13 | `client_tick_end` | 处理 | 结束客户端本刻移动，更新输入和移动检查 | 连接任务转给世界线程，`movement.rs` 结束这一刻的移动检查 |
| play | serverbound | 14 | `client_information` | 处理 | 刷新玩家选项并更新名单可见性 | 连接任务记下名单可见性，主控改视距、主手、皮肤层、聊天可见性（帽子层要扇出给别的岛） |
| play | serverbound | 15 | `command_suggestion` | 处理 | 解析光标前的命令并回补全结果 | 主控，`command` 的补全。归进度命令分支 |
| play | serverbound | 16 | `configuration_acknowledged` | 拒绝 | 仅切回配置时接受，否则抛出协议状态异常 | `connection/play.rs` 未请求重新配置，回 `disconnect.genericReason` 后断开 |
| play | serverbound | 17 | `container_button_click` | 处理 | 核对菜单后触发按钮并同步结果 | 岛上，`menu`，附魔台、切石机、织布机、讲台翻页 |
| play | serverbound | 18 | `container_click` | 处理 | 校验菜单与状态号，执行点击并同步差异或全量 | 岛上，`menu`，制图台界面交主控（写全局地图表）。归战斗物品分支 |
| play | serverbound | 19 | `container_close` | 处理 | 关闭容器并归还临时物品 | 岛上，`menu` |
| play | serverbound | 20 | `container_slot_state_changed` | 处理 | 核对合成器菜单并修改格子启用状态 | 岛上，`menu`（合成器的禁用格） |
| play | serverbound | 21 | `cookie_response` | 拒绝 | 没有待答请求，按意外回应断开 | 校验后回 `multiplayer.disconnect.unexpected_query_response` 并断开 |
| play | serverbound | 22 | `custom_payload` | 扩展处理 | 不适用，游戏监听器直接返回 | 仅将已订阅的通道交给插件，其余忽略。归插件事件分支 |
| play | serverbound | 23 | `debug_subscription_request` | 处理 | 替换调试订阅集合，每刻核验权限 | 主控登记，岛上发送，见第 3 节 |
| play | serverbound | 24 | `edit_book` | 处理 | 过滤文字后更新书页，签名时生成成书 | 岛上，`book.rs` |
| play | serverbound | 25 | `entity_tag_query` | 处理 | 有权限时查询实体并回存档数据 | 岛上，`entity_pick.rs` |
| play | serverbound | 26 | `interact` | 处理 | 检查距离和目标，执行常规或指定位置交互 | 岛上，`interaction.rs`。归实体村庄分支 |
| play | serverbound | 27 | `jigsaw_generate` | 处理 | 校验管理员编辑权限并从拼图方块生成 | 主控（借整个世界），`structure_editor` |
| play | serverbound | 28 | `keep_alive` | 处理 | 用待答 ID 校验连接，成功更新延迟，失败断开 | 连接任务 |
| play | serverbound | 29 | `lock_difficulty` | 处理 | 校验权限，设置难度锁并广播 | 主控，`command/world_settings.rs`，等级至少 2 时写锁定标志并广播 |
| play | serverbound | 30 | `move_player_pos` | 处理 | 校验坐标、速度、碰撞和落地 | 岛上，`movement.rs`，服务端物理、移动校验、摔落 |
| play | serverbound | 31 | `move_player_pos_rot` | 处理 | 校验坐标与转角并处理移动 | 岛上，`movement.rs`，服务端物理、移动校验、摔落 |
| play | serverbound | 32 | `move_player_rot` | 处理 | 校验转角，保留位置 | 岛上，`movement.rs`，服务端物理、移动校验、摔落 |
| play | serverbound | 33 | `move_player_status_only` | 处理 | 只更新着地和水平碰撞状态 | 岛上，`movement.rs`，服务端物理、移动校验、摔落 |
| play | serverbound | 34 | `move_vehicle` | 处理 | 校验控制权和载具移动，非法位移时纠正 | 岛上，`riding.rs` |
| play | serverbound | 35 | `paddle_boat` | 处理 | 更新所乘船的左右桨状态 | 岛上，`riding.rs`，船桨动画 |
| play | serverbound | 36 | `pick_item_from_block` | 处理 | 校验方块交互范围后选取对应物品 | 岛上，`inventory.rs` |
| play | serverbound | 37 | `pick_item_from_entity` | 处理 | 校验实体交互范围后选取对应物品 | 岛上，`entity_pick.rs` |
| play | serverbound | 38 | `ping_request` | 处理 | 回显客户端时间戳 | 连接任务回 `pong_response` |
| play | serverbound | 39 | `place_recipe` | 处理 | 核对菜单和已解锁配方，放入材料或提示缺料 | 岛上，`menu` |
| play | serverbound | 40 | `player_abilities` | 处理 | 允许飞行时更新飞行标志 | 岛上，`entity_sync.rs`，开关飞行 |
| play | serverbound | 41 | `player_action` | 处理 | 处理挖掘阶段、丢弃、换手和停止使用 | 岛上，`interaction.rs`，挖掘、丢物品、换手、松开使用。归战斗物品分支 |
| play | serverbound | 42 | `player_command` | 处理 | 处理疾跑、滑翔、离床、坐骑跳跃及物品栏 | 岛上，疾跑、鞘翅、马跳、打开坐骑物品栏、离床 |
| play | serverbound | 43 | `player_input` | 处理 | 保存本刻按键和潜行状态 | 岛上，潜行、跳跃、方向键 |
| play | serverbound | 44 | `player_loaded` | 处理 | 结束等待客户端加载的保护阶段 | 连接任务转给世界线程，`movement.rs` 结束进服保护 |
| play | serverbound | 45 | `pong` | 忽略 | 不适用，公共监听器直接返回 | 公共包按 ID 跳过 |
| play | serverbound | 46 | `punch` | 处理 | 执行空挥并重置攻击计时 | 岛上，`entity_sync.rs`，给观察者发 `swing_animation`，重置攻击冷却。归战斗物品分支 |
| play | serverbound | 47 | `recipe_book_change_settings` | 处理 | 保存指定配方书的展开及筛选状态 | 岛上，`recipe_book.rs` |
| play | serverbound | 48 | `recipe_book_seen_recipe` | 处理 | 清除已查看配方的高亮标志 | 岛上，`recipe_book.rs` |
| play | serverbound | 49 | `rename_item` | 处理 | 在有效的铁砧菜单中修改名称 | 岛上，`menu`（铁砧） |
| play | serverbound | 50 | `resource_pack` | 处理 | 拒绝必需资源包时断开 | 连接任务，拒绝必需的资源包就断开 |
| play | serverbound | 51 | `seen_advancements` | 处理 | 打开进度页时记录选中标签 | 岛上，`advancements.rs`。归进度命令分支 |
| play | serverbound | 52 | `select_trade` | 处理 | 选择交易并尝试将材料移入输入槽 | 岛上，`menu`。归实体村庄分支 |
| play | serverbound | 53 | `set_beacon` | 处理 | 校验信标菜单并应用效果选择 | 岛上，`menu` |
| play | serverbound | 54 | `set_carried_item` | 处理 | 校验快捷栏范围，切换手持槽 | 岛上，`inventory.rs` |
| play | serverbound | 55 | `set_command_block` | 处理 | 检查编辑权限后更新命令方块 | 岛上，`command_block.rs` |
| play | serverbound | 56 | `set_command_minecart` | 处理 | 检查编辑权限后更新命令方块矿车 | 岛上，`minecart_command.rs` |
| play | serverbound | 57 | `set_creative_mode_slot` | 处理 | 创造模式校验槽和物品，更新背包或丢出物品 | 岛上，`inventory.rs`。物品组件解不开时丢弃这个包（`blocks-inventory.md` 2.5），官方断开。归战斗物品分支 |
| play | serverbound | 58 | `set_game_rule` | 处理 | 校验权限后应用规则，刷新规则界面 | 主控，`gamerules.rs` |
| play | serverbound | 59 | `set_jigsaw_block` | 处理 | 检查权限后更新拼图方块 | 岛上，`structure_editor` |
| play | serverbound | 60 | `set_structure_block` | 处理 | 校验权限，更新结构或执行保存、加载和探测 | 主控（借整个世界），`structure_editor` |
| play | serverbound | 61 | `set_test_block` | 处理 | 检查权限后更新测试方块模式和消息 | 岛上，`test_block_editor.rs` |
| play | serverbound | 62 | `sign_update` | 处理 | 过滤文本并核对编辑者与正反面后写入 | 岛上，`sign.rs` |
| play | serverbound | 63 | `spectator_action` | 处理 | 检查旁观状态、边界、距离及可选目标后切换镜头 | 岛上，`camera.rs`，客户端加载完、自己是旁观者时，目标在世界边界内、离眼睛不超过实体交互距离加 3、`isPickable` 就附身（`setCamera`），并重置闲置计时。末影龙的分体不附身，官方会附身到分体上。归实体村庄分支 |
| play | serverbound | 64 | `teleport_to_entity` | 处理 | 旁观者按 UUID 跨维寻找目标并传送 | 主控，`world.rs`，旁观者在全部维度里按 UUID 找实体，传过去 |
| play | serverbound | 65 | `test_instance_block_action` | 处理 | 处理测试实例初始化、查询、保存及运行等动作 | `init` / `query` 在岛上，其余交主控，`test_block_editor.rs` 接 GameTest |
| play | serverbound | 66 | `use_item_on` | 处理 | 校验命中点及交互范围，执行方块交互并确认预测 | 岛上，`interaction.rs`，手里是地图时交主控。归战斗物品分支 |
| play | serverbound | 67 | `use_item` | 处理 | 更新朝向并执行手中物品的使用动作 | 岛上，`interaction.rs`，手里是空地图时交主控。归战斗物品分支 |
| play | serverbound | 68 | `custom_click_action` | 处理 | 记录自定义点击及附加数据 | 连接任务记一行 debug 日志 |

## 2. Clientbound

方块层的效果由 `interaction::send_effects` 编成包。会发表示存在实际发送路径，未启用特性、无订阅或收件人不在跟踪范围内时不会无条件发送。

### 2.1 status、login

| 阶段 | 方向 | ID | 包 | Bamboo 状态 | 官方独立服时机或处理 | Bamboo 处理结果或发送位置 |
|---|---|---:|---|---|---|---|
| status | clientbound | 0 | `status_response` | 会发 | 首次服务器列表查询 | `connection/status.rs` |
| status | clientbound | 1 | `pong_response` | 会发 | 收到状态阶段的延迟测量请求 | `connection/status.rs` |
| login | clientbound | 0 | `login_disconnect` | 会发 | 版本、身份或准入检查失败，或登录超时 | `connection/mod.rs`，白名单、封禁、名字不合法、服务端已满等 |
| login | clientbound | 1 | `hello` | 会发 | 在线认证开始，发送公钥和挑战 | `connection/login.rs`（在线模式） |
| login | clientbound | 2 | `login_finished` | 会发 | 准入通过，通知客户端确认登录 | `connection/login.rs` |
| login | clientbound | 3 | `login_compression` | 会发 | 启用压缩时，在登录完成前告知阈值 | `connection/login.rs`（开了压缩时） |
| login | clientbound | 4 | `custom_query` | 扩展发送 | 不适用，独立服没有查询发起点 | `connection/forwarding.rs` 仅代理转发时查询 |
| login | clientbound | 5 | `cookie_request` | 从不发 | 不适用，没有请求点 | 没有发送点 |

### 2.2 configuration

| 阶段 | 方向 | ID | 包 | Bamboo 状态 | 官方独立服时机或处理 | Bamboo 处理结果或发送位置 |
|---|---|---:|---|---|---|---|
| configuration | clientbound | 0 | `cookie_request` | 从不发 | 不适用，没有请求点 | 没有发送点 |
| configuration | clientbound | 1 | `custom_payload` | 会发 | 配置开始时告知服务端品牌 | `server.rs` 发送品牌，支持插件通道。归插件事件分支 |
| configuration | clientbound | 2 | `disconnect` | 会发 | 配置失败、拒绝必需包或连接超时 | `connection/configuration.rs` |
| configuration | clientbound | 3 | `finish_configuration` | 会发 | 配置任务完成后要求切换到游戏 | `connection/configuration.rs` |
| configuration | clientbound | 4 | `keep_alive` | 会发 | 配置开始后每 15 秒探测，发出终止包后停止 | `connection/configuration.rs` 从等待已知包到发出配置结束包前 |
| configuration | clientbound | 5 | `ping` | 从不发 | 不适用，没有发送点 | 没有发送点 |
| configuration | clientbound | 6 | `reset_chat` | 从不发 | 不适用，没有发送点 | 没有发送点 |
| configuration | clientbound | 7 | `registry_data` | 会发 | 客户端确认已知包后下发注册表及缺少的条目内容 | `datapack/world_registries.rs` 打开世界时编好，`connection/configuration.rs` 发。归数据包注册表分支 |
| configuration | clientbound | 8 | `resource_pack_pop` | 从不发 | 不适用，仅开发命令可在游戏阶段撤包 | 未启用开发命令 |
| configuration | clientbound | 9 | `resource_pack_push` | 会发 | 配置了服务器资源包时，在结束配置前推送 | `server.rs`（配了 `resource-pack` 时） |
| configuration | clientbound | 10 | `post_effects` | 从不发 | 不适用，仅游戏阶段按玩家状态发送 | 仅在游戏阶段发送 |
| configuration | clientbound | 11 | `store_cookie` | 从不发 | 不适用，没有写入点 | 没有发送点 |
| configuration | clientbound | 12 | `transfer` | 从不发 | 不适用，转服命令只发给游戏阶段的玩家 | 仅在游戏阶段发送 |
| configuration | clientbound | 13 | `update_enabled_features` | 会发 | 配置开始时声明启用的特性 | `server.rs`。归数据包注册表分支 |
| configuration | clientbound | 14 | `update_tags` | 会发 | 注册表之后同步标签内容 | `datapack/network.rs`。归数据包注册表分支 |
| configuration | clientbound | 15 | `select_known_packs` | 会发 | 注册表同步任务开始时询问已知包 | `server.rs`。归数据包注册表分支 |
| configuration | clientbound | 16 | `custom_report_details` | 从不发 | 不适用，没有发送点 | 没有发送点 |
| configuration | clientbound | 17 | `server_links` | 会发 | 配置开始时发送非空服务器链接表 | `server.rs`（配了服务器链接时） |
| configuration | clientbound | 18 | `clear_dialog` | 从不发 | 不适用，清除对话框命令仅面向游戏阶段 | 仅在游戏阶段发送 |
| configuration | clientbound | 19 | `show_dialog` | 从不发 | 不适用，仅开发命令可在配置阶段显示对话框 | 仅在游戏阶段发送 |
| configuration | clientbound | 20 | `code_of_conduct` | 会发 | 启用准则且找到适用文本时，在资源包之前要求接受 | `connection/configuration.rs`，打开 `enable-code-of-conduct` 时，标签之后、资源包之前按玩家语言发一份（`code_of_conduct.rs` 开服时读 `codeofconduct/`） |

### 2.3 play

| 阶段 | 方向 | ID | 包 | Bamboo 状态 | 官方独立服时机或处理 | Bamboo 处理结果或发送位置 |
|---|---|---:|---|---|---|---|
| play | clientbound | 0 | `bundle_delimiter` | 会发 | 实体配对或联动变化时标记一组包的起止 | `entity_tracking`（配对时把实体的全部包包成一组） |
| play | clientbound | 1 | `add_entity` | 会发 | 开始跟踪实体时发送生成信息 | `entity_sync`、`entity_tracking` |
| play | clientbound | 2 | `animate` | 会发 | 暴击、魔法暴击和玩家起床 | `player_attack`、`sleep` |
| play | clientbound | 3 | `award_stats` | 会发 | 玩家请求统计时发送待同步条目 | `chat` |
| play | clientbound | 4 | `block_changed_ack` | 会发 | 处理完方块预测请求后确认最大序号 | `interaction`、`interaction/mining` |
| play | clientbound | 5 | `block_destruction` | 会发 | 附近玩家可见的挖掘裂纹进度变化 | `interaction/mining` |
| play | clientbound | 6 | `block_entity_data` | 会发 | 方块实体更新或打开需要数据的编辑界面 | `block_items`、`chunk_broadcast`、`command_block`、`sign` |
| play | clientbound | 7 | `block_event` | 会发 | 方块事件执行成功后通知附近玩家 | 方块层效果经 `interaction::send_effects` |
| play | clientbound | 8 | `block_update` | 会发 | 单个方块改变、交互纠正或下落方块落地 | `chunk_broadcast`、`interaction`、`interaction/mining`、`player_move`、`sign` |
| play | clientbound | 9 | `boss_event` | 会发 | 首领条新增、移除或属性改变 | `dragon_fight`、`wither_boss`、`raid`、`scoreboard/boss` |
| play | clientbound | 10 | `change_difficulty` | 会发 | 进服、重生、换维或难度与锁定状态改变 | `command/world_settings`、`global`、`player_respawn`、`world`、`world/island_inbound` |
| play | clientbound | 11 | `chunk_batch_finished` | 会发 | 批次末尾报告实际区块数 | `chunk_tracking`、`links`、`outgoing` |
| play | clientbound | 12 | `chunk_batch_start` | 会发 | 开始发送本批区块 | `chunk_tracking` |
| play | clientbound | 13 | `chunks_biomes` | 会发 | 修改生物群系后重发受影响区块的群系数据 | `command/fillbiome` |
| play | clientbound | 14 | `clear_titles` | 会发 | 清除或重置标题 | `command/title` |
| play | clientbound | 15 | `command_suggestions` | 会发 | 有命令补全结果时按事务 ID 返回 | `command/mod`。归进度命令分支 |
| play | clientbound | 16 | `commands` | 会发 | 进服、权限变化或重载时同步可见命令树 | `command`（进服、权限变化、数据包重载）。归进度命令分支 |
| play | clientbound | 17 | `container_close` | 会发 | 服务端关闭玩家容器 | `container`、`menu`、`lectern` 等（服务端关界面） |
| play | clientbound | 18 | `container_set_content` | 会发 | 初始化菜单或全量纠正槽位及光标 | `lectern`、`menu`、`menu/station`、`player_respawn` |
| play | clientbound | 19 | `container_set_data` | 会发 | 菜单同步数值变化 | `lectern`、`menu/station` |
| play | clientbound | 20 | `container_set_slot` | 会发 | 单个容器槽位或合成结果发生变化 | `book`、`interaction/mining`、`inventory`、`lectern`、`menu` 等 |
| play | clientbound | 21 | `cookie_request` | 从不发 | 不适用，没有请求点 | 没有发送点 |
| play | clientbound | 22 | `cooldown` | 会发 | 物品冷却开始或结束 | `cooldowns`（物品冷却）。归战斗物品分支 |
| play | clientbound | 23 | `custom_chat_completions` | 从不发 | 不适用，没有发送点 | 没有发送点 |
| play | clientbound | 24 | `custom_payload` | 扩展发送 | 不适用，品牌仅在配置阶段发送 | `plugin`（插件通道）。归插件事件分支 |
| play | clientbound | 25 | `damage_event` | 会发 | 广播实体所受伤害的来源 | `entity_tracking`（实体层受伤）、`player_hurt`。归战斗物品分支 |
| play | clientbound | 26 | `debug/block_value` | 会发 | 订阅方块调试值的 OP 收到更新或清除 | `debug_subscriptions`，见第 3 节 |
| play | clientbound | 27 | `debug/chunk_value` | 会发 | 订阅追踪区块调试值的 OP 收到更新 | `debug_subscriptions`，见第 3 节 |
| play | clientbound | 28 | `debug/entity_value` | 会发 | 订阅实体调试值的 OP 收到更新或清除 | `debug_subscriptions`，见第 3 节 |
| play | clientbound | 29 | `debug/event` | 会发 | 向订阅并跟踪目标的 OP 广播调试事件 | `debug_subscriptions`，见第 3 节 |
| play | clientbound | 30 | `debug_sample` | 会发 | 向订阅独立服刻耗时的 OP 发送采样 | `debug_subscriptions`，见第 3 节 |
| play | clientbound | 31 | `delete_chat` | 从不发 | 不适用，没有发送点 | 有编码器，没有发送点 |
| play | clientbound | 32 | `disconnect` | 会发 | 被踢出、停服、协议错误或超时 | `links`（踢出、关服、超时）、`movement`、`chunk_tracking` |
| play | clientbound | 33 | `disguised_chat` | 会发 | 发送无需玩家签名的伪装聊天 | `command/players` |
| play | clientbound | 34 | `entity_event` | 会发 | 实体状态事件、玩家权限或规则相关状态变化 | 方块层效果经 `interaction::send_effects`，以及实体层和玩家模块 |
| play | clientbound | 35 | `entity_position_sync` | 会发 | 相对移动无法表达、强制同步或实体停止特殊移动 | `entity_sync`、`entity_tracking`、`entity_tracking/reference` |
| play | clientbound | 36 | `explode` | 会发 | 爆炸后通知附近玩家效果及个人冲量 | 方块层效果经 `interaction::send_effects`（`entity/explosion`） |
| play | clientbound | 37 | `add_transient_block` | 会发 | 成功放置下落方块后，紧随单方块更新，早于移除实体 | `interaction::send_effects` 按实体跟踪者发送落点和实际状态，保留刻末区块广播 |
| play | clientbound | 38 | `forget_level_chunk` | 会发 | 玩家停止跟踪已发送的区块 | `chunk_tracking` |
| play | clientbound | 39 | `game_event` | 会发 | 开始等待区块、天气、游戏模式等客户端事件 | `region`（进服）、`player_respawn`、`world`（天气、开始等待区块）、方块层效果 |
| play | clientbound | 40 | `game_rule_values` | 会发 | 玩家查询或修改游戏规则 | `gamerules` |
| play | clientbound | 41 | `game_test_highlight_pos` | 会发 | 测试命令标记目标位置 | `command/test` |
| play | clientbound | 42 | `mount_screen_open` | 会发 | 打开马科或鹦鹉螺坐骑物品栏 | `menu/station/mount` |
| play | clientbound | 43 | `hurt_animation` | 会发 | 播放受击方向动画 | `player_hurt` |
| play | clientbound | 44 | `initialize_border` | 会发 | 进入维度时发送边界全量参数 | `player_respawn`、`region` |
| play | clientbound | 45 | `keep_alive` | 会发 | 公共监听器定期发心跳，等待回显 | 连接任务（`connection/play`） |
| play | clientbound | 46 | `level_chunk_with_light` | 会发 | 批量发送玩家新跟踪的区块和光照 | `chunk_encoding`、`chunk_tracking`、`links` |
| play | clientbound | 47 | `level_event` | 会发 | 触发局部或全局世界事件 | 方块层效果经 `interaction::send_effects` |
| play | clientbound | 48 | `level_particles` | 会发 | 向可见范围内的玩家发送粒子效果 | `command/particle`、`entity_tracking`、`interaction` 等 |
| play | clientbound | 49 | `light_update` | 会发 | 已跟踪区块中有光照分段变更 | `light_updates` |
| play | clientbound | 50 | `login` | 会发 | 玩家加入世界，初始化游戏状态 | `region`（进服） |
| play | clientbound | 51 | `low_disk_space_warning` | 会发 | 保存世界或区块读写失败时，可用空间低于 64 MiB，通知权限至少 3 的玩家 | `chunk_io` 异步查世界卷，`world` 记警告并按权限发空包。查询失败时跳过 |
| play | clientbound | 52 | `map_item_data` | 会发 | 玩家持有或观察的地图有待同步标记或像素 | `map` |
| play | clientbound | 53 | `merchant_offers` | 会发 | 打开交易或刷新商人报价 | `merchant`。归实体村庄分支 |
| play | clientbound | 54 | `move_entity_pos` | 会发 | 实体仅有可用相对位移表示的位置改变 | `entity_sync`、`entity_tracking`、`entity_tracking/reference` |
| play | clientbound | 55 | `move_entity_pos_rot` | 会发 | 实体相对位置及朝向一起改变 | `entity_sync`、`entity_tracking`、`entity_tracking/reference` |
| play | clientbound | 56 | `move_minecart_along_track` | 从不发 | 仅启用新矿车实验时同步沿轨插值步骤 | 未实现新矿车实验，默认矿车沿用实体移动包。归实体村庄分支 |
| play | clientbound | 57 | `move_entity_rot` | 会发 | 实体朝向改变或乘客转向 | `entity_sync`、`entity_tracking`、`entity_tracking/reference` |
| play | clientbound | 58 | `move_vehicle` | 会发 | 服务端纠正玩家控制的载具位置 | `riding`（服务端拉回坐骑） |
| play | clientbound | 59 | `open_book` | 会发 | 打开手持成书 | `book` |
| play | clientbound | 60 | `open_screen` | 会发 | 打开普通菜单，给出类型和标题 | `boat_facts`、`lectern`、`menu`、`menu/station`、`merchant` |
| play | clientbound | 61 | `open_sign_editor` | 会发 | 开始编辑告示牌指定面 | 方块层效果经 `interaction::send_effects`（告示牌） |
| play | clientbound | 62 | `ping` | 从不发 | 不适用，没有发送点 | 没有发送点 |
| play | clientbound | 63 | `pong_response` | 会发 | 游戏阶段收到延迟测量请求 | 连接任务 |
| play | clientbound | 64 | `place_ghost_recipe` | 会发 | 配方放置请求缺材料时展示空缺槽 | `menu/station/place` |
| play | clientbound | 65 | `player_abilities` | 会发 | 进服、传送或飞行等能力变化 | `command/players`、`region`、`world/island_inbound` |
| play | clientbound | 66 | `player_chat` | 会发 | 发送带玩家身份及签名上下文的聊天 | `chat`（签名聊天）、`plugin/chat_format` |
| play | clientbound | 67 | `player_combat_end` | 会发 | 玩家离开战斗 | `player_death`。归战斗物品分支 |
| play | clientbound | 68 | `player_combat_enter` | 会发 | 玩家进入战斗 | `player_hurt`。归战斗物品分支 |
| play | clientbound | 69 | `player_combat_kill` | 会发 | 玩家死亡，发送死亡消息 | `player_death`。归战斗物品分支 |
| play | clientbound | 70 | `player_info_remove` | 会发 | 玩家离服，移除名单条目 | `global` |
| play | clientbound | 71 | `player_info_update` | 会发 | 玩家加入、延迟刷新、会话或名单属性更新 | `global` |
| play | clientbound | 72 | `player_look_at` | 会发 | 要求玩家看向指定点或实体 | `command/rotate` |
| play | clientbound | 73 | `player_position` | 会发 | 初始定位、玩家传送或移动纠正 | `movement`、`player_move` |
| play | clientbound | 74 | `player_rotation` | 会发 | 强制旋转玩家视角 | `command/rotate` |
| play | clientbound | 75 | `recipe_book_add` | 会发 | 初始化配方书或新解锁配方 | `recipe_book` |
| play | clientbound | 76 | `recipe_book_remove` | 会发 | 撤销已解锁配方 | `recipe_book` |
| play | clientbound | 77 | `recipe_book_settings` | 会发 | 初始化配方书时同步展开和筛选状态 | `recipe_book` |
| play | clientbound | 78 | `remove_entities` | 会发 | 停止与实体配对 | `entity_sync`、`entity_tracking`、`entity_tracking/reference` |
| play | clientbound | 79 | `remove_mob_effect` | 会发 | 玩家或其坐骑失去效果 | `player_effects`、`riding` |
| play | clientbound | 80 | `reset_score` | 会发 | 清除指定分数或移除计分对象 | `scoreboard`（含插件计分板接口） |
| play | clientbound | 81 | `resource_pack_pop` | 从不发 | 不适用，仅开发命令撤包 | 未启用开发命令 |
| play | clientbound | 82 | `resource_pack_push` | 从不发 | 不适用，游戏内推包仅有开发命令 | 只在配置阶段推送服务器资源包 |
| play | clientbound | 83 | `post_effects` | 会发 | 玩家后处理效果列表变化 | `command/posteffect`、`player_effects` |
| play | clientbound | 84 | `respawn` | 会发 | 死亡重生或切换维度 | `player_respawn`、`dimension_change`、`world/transits` |
| play | clientbound | 85 | `rotate_head` | 会发 | 实体头部角度改变 | `entity_sync`、`entity_tracking`、`entity_tracking/reference` |
| play | clientbound | 86 | `section_blocks_update` | 会发 | 同一区块段内多个方块变化 | `chunk_broadcast` |
| play | clientbound | 87 | `select_advancements_tab` | 会发 | 选中的进度标签改变 | `advancements`。归进度命令分支 |
| play | clientbound | 88 | `server_data` | 会发 | 向玩家同步服务器简介和图标 | `world`（进服时、`/motd` 变化时） |
| play | clientbound | 89 | `set_action_bar_text` | 会发 | 标题命令写入动作栏 | `command/title`、`plugin/context` |
| play | clientbound | 90 | `set_border_center` | 会发 | 世界边界中心改变 | `command/world_border` |
| play | clientbound | 91 | `set_border_lerp_size` | 会发 | 开始渐变边界大小 | `command/world_border` |
| play | clientbound | 92 | `set_border_size` | 会发 | 世界边界大小立即改变 | `command/world_border` |
| play | clientbound | 93 | `set_border_warning_delay` | 会发 | 边界警告提前时间改变 | `command/world_border` |
| play | clientbound | 94 | `set_border_warning_distance` | 会发 | 边界警告距离改变 | `command/world_border` |
| play | clientbound | 95 | `set_camera` | 会发 | 旁观者切换观察目标或返回自己 | `camera` |
| play | clientbound | 96 | `set_chunk_cache_center` | 会发 | 区块跟踪视图的中心改变 | `chunk_tracking` |
| play | clientbound | 97 | `set_chunk_cache_radius` | 会发 | 运行中更改服务端视距 | `management`（管理协议改视距时广播原值，`PlayerList.setViewDistance`，各维度夹到 2..=32 后改票、重算玩家视野） |
| play | clientbound | 98 | `set_cursor_item` | 会发 | 玩家光标携带物品变化 | `menu`、`menu/station` |
| play | clientbound | 99 | `set_default_spawn_position` | 会发 | 进入维度、重生或默认重生位置改变 | `command/world_settings`、`global`、`player_respawn`、`region` |
| play | clientbound | 100 | `set_display_objective` | 会发 | 计分板显示槽开始或停止显示目标 | `scoreboard/mod` |
| play | clientbound | 101 | `set_entity_data` | 会发 | 实体配对时发非默认值，后续发脏数据 | `entity_tracking`（配对和脏数据）、`region`（进服）、`player_respawn` |
| play | clientbound | 102 | `set_entity_link` | 会发 | 拴绳连接、解除或开始配对 | `entity_tracking` |
| play | clientbound | 103 | `set_entity_motion` | 会发 | 实体速度变化或玩家受到冲量 | `entity_sync`、`entity_tracking`、`entity_tracking/reference`、`player_attack`、`player_hurt` |
| play | clientbound | 104 | `set_equipment` | 会发 | 实体配对或穿戴装备变化 | `entity_tracking`、`interaction/mining`、`player_respawn`。归战斗物品分支 |
| play | clientbound | 105 | `set_experience` | 会发 | 经验值变化或玩家重生 | `experience`、`player_respawn` |
| play | clientbound | 106 | `set_health` | 会发 | 玩家生命值、饥饿或饱和状态变化 | `player_hurt`、玩家刻 |
| play | clientbound | 107 | `set_held_slot` | 会发 | 进服、重生或服务端纠正选中槽 | `inventory`、`region`（进服）、`player_respawn` |
| play | clientbound | 108 | `set_objective` | 会发 | 计分目标开始跟踪、修改或移除 | `scoreboard/mod` |
| play | clientbound | 109 | `set_passengers` | 会发 | 实体配对或乘客关系改变 | `entity_tracking`、`entity_tracking/reference`、`riding` |
| play | clientbound | 110 | `set_player_inventory` | 会发 | 直接更新玩家背包内指定格 | `command/enchant`、`menu` |
| play | clientbound | 111 | `set_player_team` | 会发 | 队伍创建、资料或成员变化，以及全量初始化 | `scoreboard/mod` |
| play | clientbound | 112 | `set_score` | 会发 | 开始跟踪计分目标或分数改变 | `scoreboard`（含插件计分板接口） |
| play | clientbound | 113 | `set_simulation_distance` | 会发 | 运行中更改模拟距离 | `management`（管理协议改模拟距离时广播，`PlayerList.setSimulationDistance`） |
| play | clientbound | 114 | `set_subtitle_text` | 会发 | 标题命令设置副标题 | `command/title`、`plugin/context` |
| play | clientbound | 115 | `set_time` | 会发 | 强制同步时间或世界时钟管理器发全量与增量 | `player_respawn`、`region`、`world` |
| play | clientbound | 116 | `set_title_text` | 会发 | 标题命令设置主标题 | `command/title`、`plugin/context` |
| play | clientbound | 117 | `set_titles_animation` | 会发 | 标题命令更改淡入、停留和淡出时间 | `command/title` |
| play | clientbound | 118 | `sound_entity` | 会发 | 播放跟随实体的声音 | `entity_tracking`、`interaction`、`player_horn` |
| play | clientbound | 119 | `sound` | 会发 | 播放指定位置的声音 | 方块层效果经 `interaction::send_effects`，以及实体层和玩家模块 |
| play | clientbound | 120 | `start_configuration` | 从不发 | 不适用，仅开发命令请求重新进入配置 | 未启用开发命令 |
| play | clientbound | 121 | `stop_sound` | 会发 | 停止符合声源或声音标识符条件的播放 | `command/stopsound` |
| play | clientbound | 122 | `store_cookie` | 从不发 | 不适用，没有写入点 | 没有发送点 |
| play | clientbound | 123 | `swing_animation` | 会发 | 生物挥手或执行挥手命令 | `entity_sync`、`command/swing` |
| play | clientbound | 124 | `system_chat` | 会发 | 服务端通知、命令反馈或系统消息 | `chat`、`command/*`、`advancements` 等 |
| play | clientbound | 125 | `tab_list` | 扩展发送 | 不适用，独立服没有名单页眉页脚发送点 | `global_port` 按插件请求更新页眉页脚。归插件事件分支 |
| play | clientbound | 126 | `tag_query` | 会发 | 回应有权限的实体或方块实体数据查询 | `entity_pick` |
| play | clientbound | 127 | `take_item_entity` | 会发 | 实体拾取掉落物或经验 | 实体层（拾取）经 `entity_tracking` |
| play | clientbound | 128 | `teleport_entity` | 会发 | 同维传送时通知玩家乘客和符合条件的跟踪者 | `command/teleport` 的 `send_teleport_entity`，官方只在 `Entity.teleportSameDimension` 里发（`sendTeleportTransitionToPlayers`），收件人是玩家乘客（控制者收传送本身，其余收绝对状态），以及没有同步间隔或两边都模拟移动的实体的观察者。Bamboo 的同维度非玩家传送都走这里，`/tp`、`/spreadplayers`、末地折跃门（实体、玩家骑着的载具、珍珠）和珍珠命中后传送非玩家主人。`randomTeleport`（紫颂果、末影人）走 `teleportTo(x, y, z)`，不发。珍珠传送玩家主人时给本人发 `player_position` |
| play | clientbound | 129 | `test_instance_block_status` | 会发 | 回应测试实例方块查询和操作结果 | `test_block_editor` |
| play | clientbound | 130 | `ticking_state` | 会发 | 进服或刻速、冻结状态变化 | `command/tick`、`tick_rate` |
| play | clientbound | 131 | `ticking_step` | 会发 | 进服时有剩余步数，或步进状态变化 | `command/tick`、`tick_rate` |
| play | clientbound | 132 | `transfer` | 会发 | 转服命令指定目标地址和端口 | `command/admin`（`/transfer`）、`links` |
| play | clientbound | 133 | `update_advancements` | 会发 | 初始化或刷新进度、完成状态及提示 | `advancements`。归进度命令分支 |
| play | clientbound | 134 | `update_attributes` | 会发 | 实体配对或可同步属性改变 | `entity_tracking`、`player_attributes`、`region`（进服） |
| play | clientbound | 135 | `update_mob_effect` | 会发 | 玩家进服、获得或刷新效果，以及向乘客同步坐骑效果 | `player_effects`、`riding` |
| play | clientbound | 136 | `update_recipes` | 会发 | 进服或资源重载后同步配方属性和切石选项 | `recipe_book`。归数据包注册表分支 |
| play | clientbound | 137 | `update_tags` | 会发 | 资源重载后重新同步标签 | `datapack/network`。归数据包注册表分支 |
| play | clientbound | 138 | `projectile_power` | 会发 | 火球类射弹速度更新时与速度包成组发送，配对不单发 | `entity_tracking` 在火球类射弹的速度变化时与 `set_entity_motion` 同组发送 |
| play | clientbound | 139 | `custom_report_details` | 从不发 | 不适用，没有发送点 | 没有发送点 |
| play | clientbound | 140 | `server_links` | 从不发 | 不适用，链接表只在配置时发送 | 只在配置阶段发送链接 |
| play | clientbound | 141 | `waypoint` | 会发 | 新增、更新或移除玩家定位栏的目标 | `command/waypoint`、`waypoints` |
| play | clientbound | 142 | `clear_dialog` | 会发 | 命令清除对话框 | `command/dialog` |
| play | clientbound | 143 | `show_dialog` | 会发 | 打开玩家对话框 | `command/dialog` |

## 3. 未收发的范围和扩展

- **正常游戏**中，四阶段没有进不了连接任务的注册包。配置阶段的 `custom_payload`、配置和游戏的 `pong` 共三项，官方监听器也直接返回。
- **独立服调试界面**有实际发送路径。`ServerDebugSubscribers.hasRequiredPermissions` 在独立服调用 `PlayerList.isOp`。按订阅及跟踪范围同步方块、区块、实体值和事件，`RemoteSampleLogger` 为订阅 `dedicated_server_tick_time` 的玩家提供刻耗时。`debug_subscriptions` 用已发区块和实体跟踪表过滤，取消订阅、撤销 OP 时停止发送。刻耗时来自主控相邻两刻，刻间处理请求的时间没有单独计，任务耗时恒为 0。实验红石朝向只由实验算法生成，默认规则下没有该值。
- **开发环境**的 `/debugconfig` 可以切回配置或向配置中的玩家显示对话框，`/serverpack` 可以推送、撤回资源包。两个命令的注册都受开发环境条件限制。发行版独立服不适用。
- **实验矿车**的 `move_minecart_along_track` 只在 `ServerEntity.handleMinecartPosRot` 处理 `NewMinecartBehavior` 时发送，依赖 `minecart_improvements`。默认世界不走这条路径。
- **扩展**包括登录代理查询、游戏插件通道和名单页眉页脚。官方没有对应的主动发送点。品牌、服务器链接和常规资源包推送在配置阶段发送。
- **环境显示**使用 `registry_data`、`update_tags`、区块群系、时钟和天气。测试时间线只覆盖所在维度的服务端属性，没有临时改写客户端注册表的包。详见 [注册表同步](datapack-registry-sync.md)。

---

## 4. 合并后的顺序

### 4.1 进服

连接任务收到 `finish_configuration` 后切到 Play，把 `Join` 发给世界线程，然后只转发入站包。心跳从这一刻开始计时。

世界线程处理 `Join`，这一刻按官方 `PlayerList.placeNewPlayer` 的顺序写进这名玩家的出站队列（`world/tests.rs` 的 `join_writes_the_ten_steps_in_order_in_one_tick` 逐包核对）：

1. `login`、`change_difficulty`、`player_abilities`、`set_held_slot`；
2. `update_recipes`、`entity_event`（权限等级）、`commands`、`recipe_book_settings`、`recipe_book_add`；
3. `player_position`，然后 `player_info_update`：先是已在线的人，再是自己；
4. `set_entity_data`、`update_attributes`、`initialize_border`、`set_time`、`set_default_spawn_position`、`game_event` 13（开始等区块）、`ticking_state`、`ticking_step`、`post_effects`；
5. `container_set_content`（物品栏）、`set_chunk_cache_center`；
6. 玩家的第一刻：`set_health`、`set_experience`，新玩家的配方进度奖励（`recipe_book_add`）、首包 `update_advancements`；
7. 第一批区块：`chunk_batch_start`、`level_chunk_with_light`（官方 9 个，Bamboo 最多 25 个）、`chunk_batch_finished`。

其他已在线的玩家收到 `player_info_update` 和黄色的加入消息（`system_chat`）。实体配对由实体跟踪完成，要等目标区块发出（`entities.md` 第 4 节）。

### 4.2 离开

连接任务结束时先把 `Leave` 发给世界线程，然后才让 `PlayerSession` 销毁。世界线程按这个顺序处理（`ServerGamePacketListenerImpl.removePlayerFromWorld`，`PlayerList.remove`）：

1. 只有进入过 Play 的玩家才继续。在 Configuration 里断开的玩家世界线程不知道。
2. `system_chat` 离开消息，发给其他玩家。
3. 先保存玩家，移除随他离开的载具树和珍珠（`entities.md` 第 22 节），再给这名玩家的 `seen_by` 发玩家的 `remove_entities`。
4. 把这名玩家从所有人的 `seen_by` 里删掉。
5. 从“已进入 Play”名单删掉。
6. `player_info_remove`，发给所有人。

`Leave` 必须先于同一 UUID 的下一次 `Join` 到达世界线程。所以 `Join` 和 `Leave` 走同一条全局队列，`PlayerSession` 必须在 `Leave` 发出之后才销毁，否则同名玩家重连时世界线程里还有旧实体。

### 4.3 每 tick

| 阶段 | 内容 | 约束 | 来源 |
|---|---|---|---|
| 0 | 处理 `Leave`，再处理 `Join` | 4.2 | |
| 1 | 按到达顺序处理入站包。同一连接不能乱序。方块改动写入世界，直发包进队列（`use_item_on` 的两个 `block_update`、`level_event`、`set_held_slot`、`container_set_slot`、聊天广播、`award_stats`、滑翔回应） | | `chunks-movement.md` 第 4 节，`blocks-inventory.md` 第 11 章 |
| 2 | 派生状态：`head_yaw = yaw`，姿势，元数据脏标记 | | `entities.md` 第 13 节 |
| 3 | 区块跟踪：比较 `(center, vd)`，发 `set_chunk_cache_center`，发 `forget_level_chunk`，更新 `pending` | center 先于 forget 和区块 | `chunks-movement.md` 6.3 |
| 4 | 广播方块变化给 `isChunkTracked` 的玩家 | 先于第 7 阶段 | `blocks-inventory.md` 4.3 |
| 5 | `visible` 配对和解除，然后每名玩家 `send_changes` | 配对用 `pending` 的当前状态 | `entities.md` 第 4、7 节 |
| 6 | 比较装备，发 `set_equipment` | | `entities.md` 第 11 节 |
| 7 | 每名玩家 `block_changed_ack`，取最大 sequence | 晚于第 4 阶段 | `blocks-inventory.md` 4.3 |
| 8 | 每 601 tick 广播 `UPDATE_LATENCY` | | `entities.md` 第 3 节 |
| 9 | 每名玩家发一批区块 | 最后一步，内容取当前世界 | `chunks-movement.md` 7.2 |

官方的等价顺序：`processQueuedPackets`（含 `ChunkMap.move`）、`broadcastChangedChunks`、`ChunkMap.tick`、`tickConnection`（ack、`doTick`）、`playerList.tick`、`sendNextChunks`（`MinecraftServer.tickChildren`，`ServerChunkCache.tick`）。第 3 阶段排在第 4 阶段前面和官方相同，因为官方在处理移动包时就更新了跟踪。

tick 循环：20 tick 每秒，按绝对时间排下一次，不要在工作完成后再 sleep 50 ms。官方落后不多时连续跑 tick 追上，落后超过约 2 秒时打 `Can't keep up!`，把 `nextTickTimeNanos` 往后推，跳过这段时间（`MinecraftServer.runServer`）。Bamboo 照做就行，协议上只有 `Stepped` 的 `ticks` 字段和 tick 有关，它数的是实际跑过的 tick。

---
## 5. 长时间在线和超时

### 5.1 两侧的超时

| 谁 | 机制 | 值 | 触发后 | 来源 | 对 Bamboo 的要求 |
|---|---|---|---|---|---|
| 客户端 | `ReadTimeoutHandler` | 30 秒没收到任何字节 | `disconnect.timeout` | `Connection.connect`、`exceptionCaught` | 没有其他玩家时，客户端每秒至少发 20 个 `client_tick_end`；服务端每 20 刻还会发一次空的 `set_time`。心跳间隔必须小于 30 秒，余量是 15 秒 |
| 客户端 | 对端关闭 | | `disconnect.endOfStream` | `Connection.channelInactive` | 断开前先发 `disconnect`，否则玩家只看到这个原因 |
| 客户端 | 心跳回应延后 | 主线程卡在事件轮询超过 200 ms 时不回，留到恢复，最多 1 分钟 | 恢复后补发，过期丢弃 | `handleKeepAlive`、`sendDeferredPackets`，`RenderSystem.isFrozenAtPollEvents` | 超过服务端期限时会被踢，这和官方相同 |
| 客户端 | 加载画面 | 30 秒 | 放行玩家 | `LevelLoadTracker` | 2.1 第 5 项 |
| 官方服务端 | `ReadTimeoutHandler` | 30 秒没收到字节 | 断开 | `ServerConnectionListener` | 不需要单独实现，心跳已覆盖 |
| 官方服务端 | 心跳 | 每 15 秒，上一次没回就断开 | `disconnect.timeout` | `ServerCommonPacketListenerImpl.keepConnectionAlive` | 已做，`keep_alive_interval` 15 秒 |
| 官方服务端 | 登录 | 600 tick | `multiplayer.disconnect.slow_login` | `ServerLoginPacketListenerImpl.tick` 的 `MAX_TICKS_BEFORE_LOGIN` | `pre_play_timeout` 30 秒覆盖 Login 和 Configuration，时长相同。在 Login 阶段到点时也发同一个翻译键，别的阶段官方没有时限，直接断开 |

客户端正常时每秒至少发 20 个 `client_tick_end`，所以读超时只在客户端真的挂了时才有意义。

没有其他客户端看门狗：收不到 `move_entity_*` 时远程玩家只是停在原地，收不到区块时玩家掉下去，都不会断开。

### 5.2 要守住的规则

1. **心跳留在连接任务里。** 官方的 `handleKeepAlive` 和 `handlePingRequest` 都没有 `ensureRunningOnSameThread`，在网络线程执行。放进世界线程的话，一次卡顿就会让所有人超时。
2. **心跳计时不能依赖 socket 写完成。** 帧放进出站队列就算发出，等待计时从这一刻开始。客户端不读数据时写 socket 会一直挂起，计时跟着停的话玩家永远不会被踢；照这样做，不读数据的客户端最多 30 秒被发现。
3. **所有写 socket 的路径都要有时限。** 包括断开流程本身：对方不读时，发 `disconnect` 不能挂住。
4. **出站队列的上限按字节算，并容得下区块批次的峰值。** 平坦区块约 54.4 KB（由 `encode_chunk` 的结构算出：25 层天空光各 2050 字节，加约 3.2 KB）。`T(8)` 共约 18 MB，未确认的上限 10 批 × 64 个约 35 MB。按帧数设一个小上限会误踢刚进服的玩家。按第 2 条，队列就算不设上限，也只会增长到心跳超时为止。
5. **`keep_alive_interval` 要校验。** 配置值大于等于 30 秒时客户端会先超时。
6. **断开要带原因。** 心跳超时、`id` 不匹配时官方发 `disconnect.timeout`，不带原因时客户端只看到 `disconnect.endOfStream`。
7. **世界线程退出时连接任务要跟着结束。** 连接任务独立回心跳，世界线程 panic 后客户端会一直留在一个不动的世界里。世界线程结束时要取消全部连接。`Chunk::locate` 的 `assert!` 就是一个现成的 panic 来源（`blocks-inventory.md` 第 11 章）。
8. **关闭服务端的 `disconnect` 走同一条出站队列。** 这样已经排队的 bundle 不会被切开。`PacketBundlePacker.verifyNonTerminalPacket` 遇到 bundle 里的 `disconnect` 会抛异常。

### 5.3 长时间运行不会出问题的部分

已经看过，不需要处理：`sequence` 和 `state_id` 增长很慢。`chat` 不累积任何窗口（`lastSeen` 恒为空）。`pending` 受 `T` 限制。`T` 的坐标在 clamp 后都在 `i32` 内。客户端自己累加 `gameTime`；服务端每 20 刻发一次只带 `gameTime` 的 `set_time`，时钟表为空，不会覆盖进服时收到的两份时钟状态。

---
## 6. 客户端在等什么

逐一查了 `LevelLoadTracker`、`ClientPacketListener`、`ClientCommonPacketListenerImpl`、所有 `client/gui/screens` 里的等待界面（`LoadingDotsWidget`、`LoadingDotsText`、`GenericWaitingScreen`、`ProgressScreen`、`WaitingForResponseScreen`）和带 `pending`、`waiting`、`isLoading` 状态的字段。

### 6.1 会挡住进度的等待

| # | 位置 | 等什么 | 等不到时 | 客户端超时 | Bamboo |
|---|---|---|---|---|---|
| 1 | `ConnectScreen`，`ClientHandshakePacketListenerImpl` | `login_finished` | 停在连接界面 | 30 秒读超时 | 已做 |
| 2 | `ClientConfigurationPacketListenerImpl` | `select_known_packs`、`finish_configuration` | 同上 | 同上 | 已做 |
| 3 | Configuration 结束到 `login` 之间 | `login` | 停在连接界面，还没有 `level` 和 `gameMode` | 同上 | 已做。`login` 由世界线程发，晚一刻没有问题 |
| 4 | `LevelLoadTracker.WaitingForServer` | `game_event` 13 | 永远停在加载画面 | **没有**。这个状态没有 `tick`，`timeoutAfter` 不生效。只有心跳也断了才会读超时 | 已做，必须保留 |
| 5 | `LevelLoadTracker.WaitingForPlayerChunk` | 摄像机 section 编译完，也就是 `player_position`、出生点 3×3 区块和光照 | 加载画面 | 从 `handleLogin` 起 30 秒，之后放行 | `chunks-movement.md` 7.4、8.3 |
| 6 | `clientLoaded = false`，`LocalPlayer.tick`、`sendChanges` | 第 5 步结束 | 没有物理，不发移动包 | 同第 5 步 | 不需要处理 |
| 7 | `StatsScreen.isLoading` | `award_stats` | 一直显示等待文字，Done 能退出 | 没有 | 已做 |
| 8 | `BlockStatePredictionHandler` | `block_changed_ack` | 预测不结束，这些位置后面的 `block_update` 不生效 | 没有 | `blocks-inventory.md` 第 4 章 |
| 9 | 滑翔的本地状态 | `set_entity_data` 清 `0x80` | 走不了路 | 没有 | 已做 |

### 6.2 看起来在等，其实不挡

| 位置 | 等什么 | 结论 |
|---|---|---|
| `InWorldGameRulesScreen` | `game_rule_values` | 等级至少 2 时回包，界面能停下。没有权限时入口按钮禁用，服务端收到请求也只记日志 |
| `ClientSuggestionProvider` | `command_suggestions` | 只是没有补全 |
| `DebugQueryHandler` | `tag_query` | 等级至少 2 时回包；没有权限时客户端根本不发 |
| `DialogScreen` 的 `WAIT_FOR_RESPONSE` | 服务端动作 | 只有服务端发对话框才有 |
| `ServerReconfigScreen` | Configuration 流程 | 只有 `start_configuration` 才进 |
| `ProgressScreen` | 断开时的本地清理 | 多人游戏不等服务端（`Minecraft.disconnectWithProgressScreen`） |
| `AdvancementsScreen` | `update_advancements` | 没有等待。Bamboo 进服第一刻就发首包 |
| `chunk_batch_start`、`chunk_batch_finished` | | 客户端不要求批次，`chunks-movement.md` 7.5 |
| `SectionOcclusionGraph.sectionsWaitingForChunkLoads` | 区块 | 渲染层面等，区块到了继续，`chunks-movement.md` 8.4 |
| 吃东西等使用物品 | `entity_event` 9 | `updateUsingItem` 的完成分支要求服务端。Bamboo 吃完时照官方发（`player_consume.rs`） |

---

## 7. 两个客户端的验收

先跑 `blocks-inventory.md` 第 13 章。下面是跨规格的部分，用两个不同名字的客户端 A、B：

1. A 进服，B 进服：A 收到黄色加入消息，B 收不到自己的。Tab 列表各有两人。出生点互相看得到。
2. A 走到 300 格外再回来：区块跟随，没有空洞，回来时 B 重新出现。
3. A 潜行、冲刺、跳、飞：B 看到的动作和名牌正确。
4. A 手持物品切换，换到副手：B 看到的手持物正确。
5. A 放箱子和旗帜，B 从视距外走来：都看得到。
6. 同一格同时破坏和放置：两边最后一致，没有幽灵方块。
7. 穿上鞘翅，空中按跳跃：玩家不卡住，落地能走。
8. 打开统计界面：不转圈。打开进度界面：显示空状态。打开调试网络图表：有数据。
9. 聊天含 emoji 和中文，输入 `/foo`：聊天显示正确，`/foo` 有红色错误。
10. 让两个客户端静止 10 分钟：都不断开。Tab 里的延迟有变化。
11. 强杀 A 的进程：B 马上看到离开消息，实体消失，A 能立刻重连。
12. 暂停 A 的进程（调试器）超过 30 秒：服务端踢掉 A，B 不受影响，世界线程不卡。恢复后 A 重连的结果按 G10 的决定。
13. 关闭服务端：两个客户端都看到关闭原因。
