# `/data` 方块实体支持范围

`/data get|merge|modify|remove block`、`execute store ... block`、`execute if data block`
和文本组件 `nbt` 的 `block` 来源都走区块存档的单格编解码
（`crates/mc-bamboo-game/src/region/block_entity_cell.rs`）：

- **读**：和整柱存盘同一个 `chunk_content::encode_block_entity`，再和这一格原样保留的
  读盘条目合并，结果就是存盘会写的那一条去掉 `keepPacked`，对应官方
  `BlockDataAccessor.getData` = `saveWithFullMetadata`（`saveAdditional` + `components` + `id`/`x`/`y`/`z`）。
- **写**：官方 `setData` 是 `loadWithComponents` → `setChanged` → `sendBlockUpdated`。
  Bamboo 把整条标签（`id`/`x`/`y`/`z` 按这一格的真实值重写）交给读盘同一个
  `chunk_content::decode_block_entity`，用解码结果换掉这一格的活方块实体、游戏层四张表
  （容器、组件补丁、命令方块、讲台）、红石记忆和告示牌文字；再刷新发给客户端的 update tag、
  记方块变化（广播 `block_update` + `block_entity_data`）、给区块记存档脏标记。
- **未知键**：写回后整条新标签（去掉 `keepPacked`）成为这一格原样保留的条目，存盘和下一次读
  按 D9 合并：建模的键由运行时状态覆盖，其余键原样带着。不能按「编解码认不认识」筛键：
  不少官方键只靠原样保留落盘（潜影盒 `Items`、唱片机 `RecordItem`、陶罐 `item`、可疑沙子 `item`、
  熔炉 / 旗帜的 `CustomName`、头颅 `custom_name` 等），筛掉就是丢数据。

因此每种 Bamboo 存档建模的方块实体类型（容器、熔炉类、酿造台、营火、活塞、蜂巢、刷怪笼、
试炼刷怪笼、宝库、幽匿、信标、潮涌核心、告示牌、讲台、命令方块、旗帜、头颅、陶罐、
结构方块、拼图方块、末地折跃门、唱片机、潜影盒、书架、合成器等）都能读写，键集合和存盘一致。

## 已知差异

| 情形 | Bamboo | 官方 |
|---|---|---|
| `loadAdditional` 里用 `ifPresent` 的键被 `/data remove`（`potent_sulfur` 的 `countdown`、`test_instance_block` 的 `data`、唱片机 `ticks_since_song_started`） | 按读盘从新实体解码，回到构造器默认值 | 保留当前值 |
| `components` 键 | 原样保留，不按 `DataComponentMap.CODEC` 校验 | 解不开时整份变空 |
| 官方 `loadAdditional` 不读的键（`{bamboo_unknown:1b}`） | 按 D9 留在 `/data get` 和存档里 | 丢掉，命令照样成功 |
| 读盘时不建容器条目的潜影盒 / 唱片机 / 陶罐 | 运行中已有容器条目时，按它们自己的存档键（`Items` / `RecordItem` / `item`）写回那一份 | — |
| 命令方块写回 | 只发方块更新（Bamboo 命令方块没有 update tag） | 另发 `saveCustomOnly` 的 `block_entity_data` |
| 写回的比较器更新 | 没有调 `updateNeighbourForOutputSignal` | `setChanged` 会通知比较器 |
| 值的类型不对、Bamboo 读盘工厂整条报错（`RecipesUsed` 的值不是数字、活塞 `blockState` 解不开等） | 命令报 `command.failed`，这一格不动（否则活方块实体连物品一起消失） | 多数只丢那一项，命令成功 |

## 测试覆盖

`crates/mc-bamboo-game/src/command/data/block_codec_tests.rs`：`get` 的形状（有 `components`、
没有 `keepPacked`）、`lock` / `components` 写回、未知键按 D9 保留且命令成功、只在有值时才写的键（潜影盒 `Items`、折跃门 `exit_portal`）和只靠原样保留落盘的官方键（可疑沙子 `item`、熔炉 `CustomName`、唱片机 `RecordItem`）写进去不丢、`remove Items` 按读盘清空、
只保留存档态的拼图方块往返、旗帜图案进 update tag 并广播、写回记存档脏标记。
`data.rs` 的 `block_entity_tests` 覆盖箱子 / 木桶 / 漏斗 / 发射器 / 投掷器的 `Items`、告示牌文字、
讲台的书与页、熔炉类的存档工厂回写。
