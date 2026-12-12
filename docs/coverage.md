# 协议覆盖表

目标版本：Minecraft: Java Edition 26.3，协议 777。这份表从官方协议报告（`target/vanilla/generated/reports/packets.json`）取全部 260 个包，逐个写 Bamboo 现在怎么处理：服务端收到的包在哪处理、和官方有什么差别；发给客户端的包在哪发，从来不发的写清官方在原版玩法里什么时候发。

官方行为按 26.3 服务端 jar 的字节码核对（`ServerGamePacketListenerImpl`、`ServerCommonPacketListenerImpl`、`ServerConfigurationPacketListenerImpl` 和各个发包点）。M2 时期的完整性审查（规格之间的矛盾、当时的缺口和实现清单）已经全部落地，原文留在 git 历史里。

---

## 0. 总览

| 阶段 | 方向 | 包数 | Bamboo |
|---|---|---|---|
| handshake | serverbound | 1 | 全部处理 |
| status | 两个方向 | 2 + 2 | 全部处理；另外认 1.6 以前的旧版状态请求 |
| login | serverbound | 5 | 4 个处理；`cookie_response` 按未知包断开，官方没请求过时也断开 |
| login | clientbound | 6 | 5 个会发；`cookie_request` 官方也不发 |
| configuration | serverbound | 10 | 7 个处理；`cookie_response`、`custom_payload`、`pong` 丢弃，`custom_payload` 和 `pong` 官方也什么都不做 |
| configuration | clientbound | 21 | 11 个会发；不发的 10 个官方专用服在原版玩法里也不发（第 3 节） |
| play | serverbound | 69 | 65 个处理；丢弃的 4 个见 1.3，其中 `pong` 官方也什么都不做 |
| play | clientbound | 144 | 124 个会发；不发的 20 个里 18 个见第 3 节，另外 2 个（`resource_pack_push`、`server_links`）官方也只在配置阶段发 |

---

## 1. Serverbound

### 1.0 不解码的包不能断开连接

这条约定对下面所有「丢弃」都成立：

- `PlayRequest::decode` 的 `other => Ok(Self::Other(other))` 分支必须保留，未知 ID 也走这里。这个分支不调用 `reader.finish()`。
- `Other` 在连接任务里就地丢弃，不转发给世界线程，也不记日志。例外是 `client_tick_end` 和 `player_loaded`：它们也是 `Other`，但连接任务把它们转给世界线程（1.3）。
- 官方对其中两个包会断开：没请求过的 `cookie_response` 发 `multiplayer.disconnect.unexpected_query_response`，不在重新配置时收到的 `configuration_acknowledged` 抛异常。Bamboo 不照做：只有服务端先发了 `cookie_request` / `start_configuration`，客户端才会发这两个包，而 Bamboo 从来不发。
- 只有 Bamboo 解码的包才可能因为内容畸形断开。帧层错误（`FrameError`）仍然断开。
- `set_creative_mode_slot` 不能调用 `finish()`（`blocks-inventory.md` 2.5）。

### 1.1 handshake、status、login

| 阶段 | ID | 包 | Bamboo 处理 | 和官方的差别 |
|---|---|---|---|---|
| handshake | 0 | `intention` | `connection/mod.rs` 读意图和地址，分到状态、登录或转服 | 没有。另外认 1.6 以前的旧版状态请求（`server.rs`） |
| status | 0 | `status_request` | `connection/status.rs` 回 `status_response`：MOTD、人数、玩家样本、图标 | 没有 |
| status | 1 | `ping_request` | `connection/status.rs` 回 `pong_response` 后关连接 | 没有 |
| login | 0 | `hello` | `connection/login.rs`：名字校验，在线模式走加密 | 没有 |
| login | 1 | `key` | `connection/login.rs`：解密共享密钥、会话服务器认证 | 没有 |
| login | 2 | `custom_query_answer` | `connection/forwarding.rs`：Velocity 转发的签名数据 | 官方专用服不发 `custom_query`，这个包只在开了 Velocity 转发时出现 |
| login | 3 | `login_acknowledged` | `connection/login.rs` 切到配置阶段 | 没有 |
| login | 4 | `cookie_response` | 不解码，按未知包断开 | 没有。官方没请求过时也断开 |

### 1.2 configuration

| ID | 包 | Bamboo 处理 | 和官方的差别 |
|---|---|---|---|
| 0 | `client_information` | `connection/configuration.rs` 记下，进服时交给世界线程 | 没有 |
| 1 | `cookie_response` | 丢弃 | 同 1.0 |
| 2 | `custom_payload` | 丢弃 | 没有。官方 `handleCustomPayload` 也什么都不做 |
| 3 | `finish_configuration` | `connection/configuration.rs` 进 Play | 没有 |
| 4 | `keep_alive` | `connection/configuration.rs`，只在等玩家（行为准则、资源包）时发心跳 | 没有 |
| 5 | `pong` | 丢弃 | 没有。官方 `handlePong` 也什么都不做 |
| 6 | `resource_pack` | `connection/configuration.rs`：拒绝必需的资源包就断开，最终回应结束资源包这一步 | 没有 |
| 7 | `select_known_packs` | `connection/configuration.rs`：确认官方核心包后发注册表和标签 | 没有 |
| 8 | `custom_click_action` | `connection/mod.rs` 记一行 debug 日志 | 没有。官方专用服 `handleCustomClickAction` 也只记日志 |
| 9 | `accept_code_of_conduct` | `connection/configuration.rs`：在等行为准则时结束这一步，接着推资源包或结束配置；别的时候收到就断开（官方 `finishCurrentTask` 抛异常） | 没有 |

### 1.3 play

「岛上」是玩家所在的岛在自己的线程上处理；「主控」是要碰全局状态或别的岛，交给主控（`world/island_inbound.rs` 的 `needs_master`）。

| ID | 包 | Bamboo 处理 | 和官方的差别 |
|---|---|---|---|
| 0 | `accept_teleportation` | 岛上，`movement.rs`：对上等着的传送 ID 才放开移动 | 没有 |
| 1 | `attack` | 岛上，`player_hurt.rs` / `player_attack.rs`：近战伤害、击退、横扫、暴击、耐久 | 没有 |
| 2 | `block_entity_tag_query` | 岛上，`entity_pick.rs`：等级至少 2 时回 `tag_query` | 没有 |
| 3 | `bundle_item_selected` | 岛上，`menu` | 没有 |
| 4 | `change_difficulty` | 主控，`command/world_settings.rs`：等级至少 2；锁定后不生效，极限模式一律困难，再广播 | 没有 |
| 5 | `change_game_mode` | 主控，`world.rs`（F3+N、F3+F4） | 没有 |
| 6 | `chat_ack` | 岛上，`secure_chat.rs` | 没有 |
| 7 | `chat_command` | 主控，`command` | 没有 |
| 8 | `chat_command_signed` | 主控，`command`；签名校验在 `secure_chat.rs` | 没有 |
| 9 | `chat` | 主控，`chat.rs` | 没有 |
| 10 | `chat_session_update` | 主控，`secure_chat.rs` | 没有 |
| 11 | `chunk_batch_received` | 岛上，`chunk_tracking.rs`：按客户端报的速度调下一批的大小 | 没有 |
| 12 | `client_command` | 重生交主控（可能换维度、极限模式转旁观），统计（`award_stats`）和游戏规则值在岛上 | 没有 |
| 13 | `client_tick_end` | 连接任务转给世界线程，`movement.rs` 结束这一刻的移动检查 | 没有 |
| 14 | `client_information` | 连接任务记下名单可见性；主控改视距、主手、皮肤层、聊天可见性（帽子层要扇出给别的岛） | 没有 |
| 15 | `command_suggestion` | 主控，`command` 的补全 | 没有 |
| 16 | `configuration_acknowledged` | 丢弃 | 同 1.0。Bamboo 不发 `start_configuration` |
| 17 | `container_button_click` | 岛上，`menu`：附魔台、切石机、织布机、讲台翻页 | 没有 |
| 18 | `container_click` | 岛上，`menu`；制图台界面交主控（写全局地图表） | 没有 |
| 19 | `container_close` | 岛上，`menu` | 没有 |
| 20 | `container_slot_state_changed` | 岛上，`menu`（合成器的禁用格） | 没有 |
| 21 | `cookie_response` | 丢弃 | 同 1.0 |
| 22 | `custom_payload` | 插件订阅了的通道交给插件（`plugin`），其余丢弃 | 官方 `handleCustomPayload` 什么都不做；插件通道是 Bamboo 的扩展 |
| 23 | `debug_subscription_request` | 丢弃 | 官方记下 OP 的调试订阅，之后发 `debug/*` 和 `debug_sample`。只影响 F3 调试界面，见 3.2 |
| 24 | `edit_book` | 岛上，`book.rs` | 没有 |
| 25 | `entity_tag_query` | 岛上，`entity_pick.rs` | 没有 |
| 26 | `interact` | 岛上，`interaction.rs` | 没有 |
| 27 | `jigsaw_generate` | 主控（借整个世界），`structure_editor` | 没有 |
| 28 | `keep_alive` | 连接任务 | 没有 |
| 29 | `lock_difficulty` | 主控，`command/world_settings.rs`：等级至少 2 时写锁定标志并广播 | 没有 |
| 30–33 | `move_player_pos`、`move_player_pos_rot`、`move_player_rot`、`move_player_status_only` | 岛上，`movement.rs`：服务端物理、移动校验、摔落 | 没有 |
| 34 | `move_vehicle` | 岛上，`riding.rs` | 没有 |
| 35 | `paddle_boat` | 岛上，`riding.rs`：船桨动画 | 没有 |
| 36 | `pick_item_from_block` | 岛上，`inventory.rs` | 没有 |
| 37 | `pick_item_from_entity` | 岛上，`entity_pick.rs` | 没有 |
| 38 | `ping_request` | 连接任务回 `pong_response` | 没有 |
| 39 | `place_recipe` | 岛上，`menu` | 没有 |
| 40 | `player_abilities` | 岛上，`entity_sync.rs`：开关飞行 | 没有 |
| 41 | `player_action` | 岛上，`interaction.rs`：挖掘、丢物品、换手、松开使用 | 没有 |
| 42 | `player_command` | 岛上：疾跑、鞘翅、马跳、打开坐骑物品栏、离床 | 没有 |
| 43 | `player_input` | 岛上：潜行、跳跃、方向键 | 没有 |
| 44 | `player_loaded` | 连接任务转给世界线程，`movement.rs` 结束进服保护 | 没有 |
| 45 | `pong` | 丢弃 | 没有。官方 `handlePong` 也什么都不做 |
| 46 | `punch` | 岛上，`entity_sync.rs`：给观察者发 `swing_animation`，重置攻击冷却 | 没有 |
| 47 | `recipe_book_change_settings` | 岛上，`recipe_book.rs` | 没有 |
| 48 | `recipe_book_seen_recipe` | 岛上，`recipe_book.rs` | 没有 |
| 49 | `rename_item` | 岛上，`menu`（铁砧） | 没有 |
| 50 | `resource_pack` | 连接任务：拒绝必需的资源包就断开 | 没有 |
| 51 | `seen_advancements` | 岛上，`advancements.rs` | 没有 |
| 52 | `select_trade` | 岛上，`menu` | 没有 |
| 53 | `set_beacon` | 岛上，`menu` | 没有 |
| 54 | `set_carried_item` | 岛上，`inventory.rs` | 没有 |
| 55 | `set_command_block` | 岛上，`command_block.rs` | 没有 |
| 56 | `set_command_minecart` | 岛上，`minecart_command.rs` | 没有 |
| 57 | `set_creative_mode_slot` | 岛上，`inventory.rs` | 物品组件解不开时丢弃这个包（`blocks-inventory.md` 2.5），官方断开 |
| 58 | `set_game_rule` | 主控，`gamerules.rs` | 没有 |
| 59 | `set_jigsaw_block` | 岛上，`structure_editor` | 没有 |
| 60 | `set_structure_block` | 主控（借整个世界），`structure_editor` | 没有 |
| 61 | `set_test_block` | 岛上，`test_block_editor.rs` | 没有 |
| 62 | `sign_update` | 岛上，`sign.rs` | 没有 |
| 63 | `spectator_action` | 岛上，`camera.rs`：客户端加载完、自己是旁观者时，目标在世界边界内、离眼睛不超过实体交互距离加 3、`isPickable` 就附身（`setCamera`），并重置闲置计时 | 末影龙的分体不附身，官方会附身到分体上 |
| 64 | `teleport_to_entity` | 主控，`world.rs`：旁观者在全部维度里按 UUID 找实体，传过去 | 没有 |
| 65 | `test_instance_block_action` | `init` / `query` 在岛上；其余交主控，`test_block_editor.rs` 接 GameTest | 没有 |
| 66 | `use_item_on` | 岛上，`interaction.rs`；手里是地图时交主控 | 没有 |
| 67 | `use_item` | 岛上，`interaction.rs`；手里是空地图时交主控 | 没有 |
| 68 | `custom_click_action` | 连接任务记一行 debug 日志 | 没有。官方专用服也只记日志 |

---

## 2. Clientbound

### 2.1 status、login

| 阶段 | ID | 包 | Bamboo 在哪发 |
|---|---|---|---|
| status | 0 | `status_response` | `connection/status.rs` |
| status | 1 | `pong_response` | `connection/status.rs` |
| login | 0 | `login_disconnect` | `connection/mod.rs`：白名单、封禁、名字不合法、服务端已满等 |
| login | 1 | `hello` | `connection/login.rs`（在线模式） |
| login | 2 | `login_finished` | `connection/login.rs` |
| login | 3 | `login_compression` | `connection/login.rs`（开了压缩时） |
| login | 4 | `custom_query` | `connection/forwarding.rs`（开了 Velocity 转发时） |
| login | 5 | `cookie_request` | 不发。官方服务端没有调用点 |

### 2.2 configuration

| ID | 包 | Bamboo 在哪发 |
|---|---|---|
| 0 | `cookie_request` | 不发。官方服务端没有调用点 |
| 1 | `custom_payload` | `server.rs`（品牌 `Bamboo`）、插件通道 |
| 2 | `disconnect` | `connection/configuration.rs` |
| 3 | `finish_configuration` | `connection/configuration.rs` |
| 4 | `keep_alive` | `connection/configuration.rs`（等行为准则或资源包时） |
| 5 | `ping` | 不发。官方服务端没有调用点 |
| 6 | `reset_chat` | 不发。官方服务端没有调用点 |
| 7 | `registry_data` | `datapack/world_registries.rs` 打开世界时编好，`connection/configuration.rs` 发 |
| 8 | `resource_pack_pop` | 不发。官方只有开发环境的 `/serverpack` 会发 |
| 9 | `resource_pack_push` | `server.rs`（配了 `resource-pack` 时） |
| 10 | `post_effects` | 配置阶段不发。官方也只在 Play 里发（`ServerPlayer.sendPostEffects`） |
| 11 | `store_cookie` | 不发。官方服务端没有调用点 |
| 12 | `transfer` | 配置阶段不发。官方也只在 Play 里由 `/transfer` 发 |
| 13 | `update_enabled_features` | `server.rs` |
| 14 | `update_tags` | `datapack/network.rs` |
| 15 | `select_known_packs` | `server.rs` |
| 16 | `custom_report_details` | 不发。官方服务端没有调用点 |
| 17 | `server_links` | `server.rs`（配了服务器链接时） |
| 18 | `clear_dialog` | 配置阶段不发。官方也只在 Play 里由 `/dialog clear` 发 |
| 19 | `show_dialog` | 配置阶段不发。官方配置阶段只有开发环境的 `/debugconfig` 会发 |
| 20 | `code_of_conduct` | `connection/configuration.rs`：打开 `enable-code-of-conduct` 时，标签之后、资源包之前按玩家语言发一份（`code_of_conduct.rs` 开服时读 `codeofconduct/`） |

### 2.3 play

「方块层效果」是 `mc-bamboo-blocks` 产生的 `Effect`，游戏层在 `interaction::send_effects` 里编成包。不发的包的说明见第 3 节。

| ID | 包 | Bamboo 在哪发 |
|---|---|---|
| 0 | `bundle_delimiter` | `entity_tracking`（配对时把实体的全部包包成一组） |
| 1 | `add_entity` | `entity_sync`、`entity_tracking` |
| 2 | `animate` | `player_attack`、`sleep` |
| 3 | `award_stats` | `chat` |
| 4 | `block_changed_ack` | `interaction`、`interaction/mining` |
| 5 | `block_destruction` | `interaction/mining` |
| 6 | `block_entity_data` | `block_items`、`chunk_broadcast`、`command_block`、`sign` |
| 7 | `block_event` | 方块层效果经 `interaction::send_effects` |
| 8 | `block_update` | `chunk_broadcast`、`interaction`、`interaction/mining`、`player_move`、`sign` |
| 9 | `boss_event` | `dragon_fight`、`wither_boss`、`raid`、`scoreboard/boss` |
| 10 | `change_difficulty` | `command/world_settings`、`global`、`player_respawn`、`world`、`world/island_inbound` |
| 11 | `chunk_batch_finished` | `chunk_tracking`、`links`、`outgoing` |
| 12 | `chunk_batch_start` | `chunk_tracking` |
| 13 | `chunks_biomes` | `command/fillbiome` |
| 14 | `clear_titles` | `command/title` |
| 15 | `command_suggestions` | `command/mod` |
| 16 | `commands` | `command`（进服、权限变化、数据包重载） |
| 17 | `container_close` | `container`、`menu`、`lectern` 等（服务端关界面） |
| 18 | `container_set_content` | `lectern`、`menu`、`menu/station`、`player_respawn` |
| 19 | `container_set_data` | `lectern`、`menu/station` |
| 20 | `container_set_slot` | `book`、`interaction/mining`、`inventory`、`lectern`、`menu` 等 |
| 21 | `cookie_request` | 不发，见 3.3 |
| 22 | `cooldown` | `cooldowns`（物品冷却） |
| 23 | `custom_chat_completions` | 不发，见 3.3 |
| 24 | `custom_payload` | `plugin`（插件通道） |
| 25 | `damage_event` | `entity_tracking`（实体层受伤）、`player_hurt` |
| 26 | `debug/block_value` | 不发，见 3.2 |
| 27 | `debug/chunk_value` | 不发，见 3.2 |
| 28 | `debug/entity_value` | 不发，见 3.2 |
| 29 | `debug/event` | 不发，见 3.2 |
| 30 | `debug_sample` | 不发，见 3.2 |
| 31 | `delete_chat` | 不发，见 3.3 |
| 32 | `disconnect` | `links`（踢出、关服、超时）、`movement`、`chunk_tracking` |
| 33 | `disguised_chat` | `command/players` |
| 34 | `entity_event` | 方块层效果经 `interaction::send_effects`，以及实体层和玩家模块 |
| 35 | `entity_position_sync` | `entity_sync`、`entity_tracking`、`entity_tracking/reference` |
| 36 | `explode` | 方块层效果经 `interaction::send_effects`（`entity/explosion`） |
| 37 | `add_transient_block` | 不发，见 3.1 |
| 38 | `forget_level_chunk` | `chunk_tracking` |
| 39 | `game_event` | `region`（进服）、`player_respawn`、`world`（天气、开始等待区块）、方块层效果 |
| 40 | `game_rule_values` | `gamerules` |
| 41 | `game_test_highlight_pos` | `command/test` |
| 42 | `mount_screen_open` | `menu/station/mount` |
| 43 | `hurt_animation` | `player_hurt` |
| 44 | `initialize_border` | `player_respawn`、`region` |
| 45 | `keep_alive` | 连接任务（`connection/play`） |
| 46 | `level_chunk_with_light` | `chunk_encoding`、`chunk_tracking`、`links` |
| 47 | `level_event` | 方块层效果经 `interaction::send_effects` |
| 48 | `level_particles` | `command/particle`、`entity_tracking`、`interaction` 等 |
| 49 | `light_update` | `light_updates` |
| 50 | `login` | `region`（进服） |
| 51 | `low_disk_space_warning` | 不发，见 3.1 |
| 52 | `map_item_data` | `map` |
| 53 | `merchant_offers` | `merchant` |
| 54 | `move_entity_pos` | `entity_sync`、`entity_tracking`、`entity_tracking/reference` |
| 55 | `move_entity_pos_rot` | `entity_sync`、`entity_tracking`、`entity_tracking/reference` |
| 56 | `move_minecart_along_track` | 不发，见 3.2 |
| 57 | `move_entity_rot` | `entity_sync`、`entity_tracking`、`entity_tracking/reference` |
| 58 | `move_vehicle` | `riding`（服务端拉回坐骑） |
| 59 | `open_book` | `book` |
| 60 | `open_screen` | `boat_facts`、`lectern`、`menu`、`menu/station`、`merchant` |
| 61 | `open_sign_editor` | 方块层效果经 `interaction::send_effects`（告示牌） |
| 62 | `ping` | 不发，见 3.3 |
| 63 | `pong_response` | 连接任务 |
| 64 | `place_ghost_recipe` | `menu/station/place` |
| 65 | `player_abilities` | `command/players`、`region`、`world/island_inbound` |
| 66 | `player_chat` | `chat`（签名聊天）、`plugin/chat_format` |
| 67 | `player_combat_end` | `player_death` |
| 68 | `player_combat_enter` | `player_hurt` |
| 69 | `player_combat_kill` | `player_death` |
| 70 | `player_info_remove` | `global` |
| 71 | `player_info_update` | `global` |
| 72 | `player_look_at` | `command/rotate` |
| 73 | `player_position` | `movement`、`player_move` |
| 74 | `player_rotation` | `command/rotate` |
| 75 | `recipe_book_add` | `recipe_book` |
| 76 | `recipe_book_remove` | `recipe_book` |
| 77 | `recipe_book_settings` | `recipe_book` |
| 78 | `remove_entities` | `entity_sync`、`entity_tracking`、`entity_tracking/reference` |
| 79 | `remove_mob_effect` | `player_effects`、`riding` |
| 80 | `reset_score` | `scoreboard`（含插件计分板接口） |
| 81 | `resource_pack_pop` | 不发，见 3.2 |
| 82 | `resource_pack_push` | Play 里不发。官方 Play 里只有开发环境的 `/serverpack` 会发；`server.properties` 的资源包在配置阶段推送（2.2） |
| 83 | `post_effects` | `command/posteffect`、`player_effects` |
| 84 | `respawn` | `player_respawn`、`dimension_change`、`world/transits` |
| 85 | `rotate_head` | `entity_sync`、`entity_tracking`、`entity_tracking/reference` |
| 86 | `section_blocks_update` | `chunk_broadcast` |
| 87 | `select_advancements_tab` | `advancements` |
| 88 | `server_data` | `world`（进服时、`/motd` 变化时） |
| 89 | `set_action_bar_text` | `command/title`、`plugin/context` |
| 90 | `set_border_center` | `command/world_border` |
| 91 | `set_border_lerp_size` | `command/world_border` |
| 92 | `set_border_size` | `command/world_border` |
| 93 | `set_border_warning_delay` | `command/world_border` |
| 94 | `set_border_warning_distance` | `command/world_border` |
| 95 | `set_camera` | `camera` |
| 96 | `set_chunk_cache_center` | `chunk_tracking` |
| 97 | `set_chunk_cache_radius` | 不发，见 3.1 |
| 98 | `set_cursor_item` | `menu`、`menu/station` |
| 99 | `set_default_spawn_position` | `command/world_settings`、`global`、`player_respawn`、`region` |
| 100 | `set_display_objective` | `scoreboard/mod` |
| 101 | `set_entity_data` | `entity_tracking`（配对和脏数据）、`region`（进服）、`player_respawn` |
| 102 | `set_entity_link` | `entity_tracking` |
| 103 | `set_entity_motion` | `entity_sync`、`entity_tracking`、`entity_tracking/reference`、`player_attack`、`player_hurt` |
| 104 | `set_equipment` | `entity_tracking`、`interaction/mining`、`player_respawn` |
| 105 | `set_experience` | `experience`、`player_respawn` |
| 106 | `set_health` | `player_hurt`、玩家刻 |
| 107 | `set_held_slot` | `inventory`、`region`（进服）、`player_respawn` |
| 108 | `set_objective` | `scoreboard/mod` |
| 109 | `set_passengers` | `entity_tracking`、`entity_tracking/reference`、`riding` |
| 110 | `set_player_inventory` | `command/enchant`、`menu` |
| 111 | `set_player_team` | `scoreboard/mod` |
| 112 | `set_score` | `scoreboard`（含插件计分板接口） |
| 113 | `set_simulation_distance` | `management`（管理协议改模拟距离时广播，`PlayerList.setSimulationDistance`） |
| 114 | `set_subtitle_text` | `command/title`、`plugin/context` |
| 115 | `set_time` | `player_respawn`、`region`、`world` |
| 116 | `set_title_text` | `command/title`、`plugin/context` |
| 117 | `set_titles_animation` | `command/title` |
| 118 | `sound_entity` | `entity_tracking`、`interaction`、`player_horn` |
| 119 | `sound` | 方块层效果经 `interaction::send_effects`，以及实体层和玩家模块 |
| 120 | `start_configuration` | 不发，见 3.2 |
| 121 | `stop_sound` | `command/stopsound` |
| 122 | `store_cookie` | 不发，见 3.3 |
| 123 | `swing_animation` | `entity_sync`、`command/swing` |
| 124 | `system_chat` | `chat`、`command/*`、`advancements` 等 |
| 125 | `tab_list` | `global_port` |
| 126 | `tag_query` | `entity_pick` |
| 127 | `take_item_entity` | 实体层（拾取）经 `entity_tracking` |
| 128 | `teleport_entity` | `command/teleport` 的 `send_teleport_entity`：官方只在 `Entity.teleportSameDimension` 里发（`sendTeleportTransitionToPlayers`），收件人是玩家乘客（控制者收传送本身，其余收绝对状态），以及没有同步间隔或两边都模拟移动的实体的观察者。Bamboo 的同维度非玩家传送都走这里：`/tp`、`/spreadplayers`、末地折跃门（实体、玩家骑着的载具、珍珠）。`randomTeleport`（紫颂果、末影人）和珍珠落地传送主人官方走 `teleportTo(x, y, z)`，不发 |
| 129 | `test_instance_block_status` | `test_block_editor` |
| 130 | `ticking_state` | `command/tick`、`tick_rate` |
| 131 | `ticking_step` | `command/tick`、`tick_rate` |
| 132 | `transfer` | `command/admin`（`/transfer`）、`links` |
| 133 | `update_advancements` | `advancements` |
| 134 | `update_attributes` | `entity_tracking`、`player_attributes`、`region`（进服） |
| 135 | `update_mob_effect` | `player_effects`、`riding` |
| 136 | `update_recipes` | `recipe_book` |
| 137 | `update_tags` | `datapack/network` |
| 138 | `projectile_power` | 不发，见 3.1 |
| 139 | `custom_report_details` | 不发，见 3.3 |
| 140 | `server_links` | Play 里不发。官方也只在配置阶段发（`ServerConfigurationPacketListenerImpl.startConfiguration`，2.2） |
| 141 | `waypoint` | `command/waypoint`、`waypoints` |
| 142 | `clear_dialog` | `command/dialog` |
| 143 | `show_dialog` | `command/dialog` |

---

## 3. Bamboo 不发的包

### 3.1 官方专用服在原版玩法里会发的

| 包 | 官方什么时候发 | Bamboo |
|---|---|---|
| `add_transient_block` | 下落方块落地放成方块时（`FallingBlockEntity.tick`），先给跟踪这个实体的玩家发 `block_update`，再发这个包，然后实体才消失 | 不发。方块变化在这一刻末尾随区块广播发出（`block_update`），先于实体消失 |
| `projectile_power` | 火球类（`AbstractHurtingProjectile`）的速度变了时，`ServerEntity.sendChanges` 把它和 `set_entity_motion` 打成一个 bundle | 不发 |
| `set_chunk_cache_radius` | 运行中改视距时（`PlayerList.setViewDistance`，管理协议的 `serversettings/view_distance/set`）广播 | 不发。Bamboo 的视距在开服时定下，管理协议改视距只写回配置，重启后生效 |
| `low_disk_space_warning` | 存档时发现磁盘空间不足（`DedicatedServer.sendLowDiskSpaceWarning`），只发给 OP | 不发。Bamboo 不查磁盘剩余空间 |

### 3.2 只影响调试界面或开发环境

| 包 | 官方什么时候发 |
|---|---|
| `debug/block_value`、`debug/chunk_value`、`debug/entity_value`、`debug/event` | 只发给发了 `debug_subscription_request` 的 OP（`ServerDebugSubscribers.hasRequiredPermissions`），给 F3 的调试渲染器用 |
| `debug_sample` | 发给订阅了 `dedicated_server_tick_time` 的 OP，画 F3 里的服务端刻耗时图（`RemoteSampleLogger`） |
| `start_configuration` | 只有开发环境的 `/debugconfig` 会让玩家回到配置阶段 |
| `resource_pack_pop` | 只有开发环境的 `/serverpack` 会发 |
| `move_minecart_along_track` | 只在实验性的新矿车行为（`minecart_improvements`）下由 `ServerEntity` 发，Bamboo 不支持这个实验 |

### 3.3 官方服务端也不发

`cookie_request`（login、configuration、play）、`store_cookie`、`custom_chat_completions`、`delete_chat`、`ping`（configuration、play）、`reset_chat`、`custom_report_details`。官方服务端 jar 里这些包没有构造点，只给模组和代理用。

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
7. 第一批区块：`chunk_batch_start`、9 个 `level_chunk_with_light`、`chunk_batch_finished`。

其他已在线的玩家收到 `player_info_update` 和黄色的加入消息（`system_chat`）。实体配对由实体跟踪完成，要等目标区块发出（`entities.md` 第 4 节）。

### 4.2 离开

连接任务结束时先把 `Leave` 发给世界线程，然后才让 `PlayerSession` 销毁。世界线程按这个顺序处理（`ServerGamePacketListenerImpl.removePlayerFromWorld`，`PlayerList.remove`）：

1. 只有进入过 Play 的玩家才继续。在 Configuration 里断开的玩家世界线程不知道。
2. `system_chat` 离开消息，发给其他玩家。
3. `remove_entities`，发给这名玩家的 `seen_by`。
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
