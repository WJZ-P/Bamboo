# 第三期配置包的逐字节验收

## 同一输入的两次官方编码

26.3、协议 777。每次启动独立进程，固定包选择，沿 `WorldLoader.load` 加载正常世界预设并 bake。配置回执走 `SynchronizeRegistriesTask.handleResponse`。按 `ConfigurationProtocols.CLIENTBOUND` 编码，保存 VarInt 帧长、包号、包体，并从这些字节用网络注册表加载入口重建全部 32 表，核对每张表的条目顺序。每条流有 32 个 `registry_data` 和最后一个 `update_tags`。

| 启用顺序 | 配方 | 进度 | 同步条目 | 有 NBT（确认全部 / 空回执） |
|---|---:|---:|---:|---:|
| vanilla | 2042 | 1866 | 432 | 0 / 432 |
| vanilla, file/paint | 2043 | 1867 | 433 | 2 / 433 |
| vanilla, file/paint.zip | 2043 | 1867 | 433 | 2 / 433 |

目录与 zip 内文件逐一相同。fixture 加入一个泥土合成钻石的配方、一个以 tick 为条件的进度和 `probe:aaa` 这幅 3×1 的画，将 `minecraft:kebab` 改为 2×1。原版 kebab 的数字 ID 为 24、尺寸为 1×1。加入包后 aaa 为 0、kebab 为 25。三种选择均发 15 个标签组、773 个标签、19662 个成员 ID。

对每一对输出，先逐字节比原帧。为定位失败，另解码比较全部字段，其中复合标签和两层标签映射按键取值，列表逐项保留顺序，数值保留类型和位模式。下表是官方与官方之间的一轮测量，具体哪些复合标签恰好同序会随进程变动。

| 对照 | 精确回执有差异的帧 | 空回执有差异的帧 | 解码后字段有差异的帧（精确 / 空） |
|---|---:|---:|---:|
| 无包，两次独立启动 | 1 / 33 | 4 / 33 | 0 / 0 |
| 同一目录包，两次独立启动 | 1 / 33 | 4 / 33 | 0 / 0 |
| 目录包和同内容 zip | 1 / 33 | 4 / 33 | 0 / 0 |

无包空回执中，差异来自 `worldgen/biome`、`dimension_type`、`timeline` 的 NBT 复合字段顺序以及 `update_tags` 的映射遍历顺序。四个包的负载长度两端分别为 20881、3673、4155、58755 字节。精确回执的 32 个注册表帧完全相同。另开进程对已记录的无包精确回执运行严格检查，同为 68781 字节，首个差异位于偏移 10566，退出码 1。

字节码中，`RegistrySynchronization.packRegistries` 遍历同步清单与每个注册表的条目；每条独立检查注册来源，再决定是否写网络 codec 的 NBT。`CompoundTag.write` 遍历内部 map 的键。`TagNetworkSerialization.serializeTagsToNetwork` 用 `Collectors.toMap` 收集组。后两者没有按资源键排序的步骤。这些遍历的物理顺序与表顺序、成员 ID 顺序和 NBT 列表顺序需要分别核对。

## 验收方法

两端各自从选中的包生成原始帧。对拍先报告有原始字节差异的帧数及表名，再在两个独立副本里按键的编码字节排序。允许排序的位置只有 NBT 复合字段，以及 `update_tags` 的注册表名和各组的标签名。重复键报错。

其余字节原样比较，包括帧长、包号、表序、条目序、键、内容有无、NBT 的数值类型和位模式、空列表的元素类型、所有列表和标签成员的顺序。任一规范化帧有差异，对拍即失败。生产编码沿原有顺序写入；排序和副本分配都在对拍程序内。

## 生成器导出的核心帧

`registry_full.bin` 和 `registry_confirmed.bin` 由 `RegistryConfigurationOracle export-core` 从官方 `SynchronizeRegistriesTask` 取得。空回执那一份里，以环境属性为键的映射每次运行顺序不同：生物群系和维度类型的 `attributes`、时间线的 `tracks`。两者的网络 codec 都先用 `Map.copyOf` 复制映射（`EnvironmentAttributeMap.filterSyncable`、`Timeline.filterSyncableTracks`）。复制出的表遍历顺序取决于每个 JVM 的随机 SALT 和 `EnvironmentAttribute` 的身份哈希。`DispatchedMapCodec` 按这个顺序把条目放进新的 `CompoundTag`，写出时走 `HashMap` 桶序，所以只有落在同一个桶里的键会换位，帧长不变。

导出时，键全是环境属性 ID 的复合标签按键排序，再依次放进新的 `CompoundTag`。写出仍按桶序，同桶的键按键的顺序排列。其余复合标签都是记录 codec 按字段声明顺序放入的，本身确定，导出保持官方原样。客户端把复合标签读进 `HashMap` 再按键解码，条目顺序不影响结果；官方服务端每次启动本来也会发出不同的顺序。本端以后编码这三张表时，把这些映射的键排好序再用 `java_hash::iteration_order`，就和核心帧逐字节相同。`core_attribute_maps_follow_sorted_put_order` 核对核心帧符合这个顺序。

### 环境属性与时间线

`EnvironmentAttributeSystem` 从属性默认值出发，依次叠加维度类型、生物群系、维度标签中的时间线和天气。位置无关的属性跳过群系层。按位置读取时，`natural_mob_spawns` 查方块所在群系，其他属性通常查噪声群系。带空间插值器的采样只对标记为可插值的属性混合邻近群系。时间线按绑定的世界时钟采样，雨和雷只在允许天气的维度生效。

核心包的三个维度都使用村民日程。主世界还使用 `day`、`moon`、`early_game`。服务端用这些轨道计算天光、日光探测器的太阳角、月相与区域难度、地表史莱姆、巡逻队、村民日程、怪物日晒、蜜蜂归巢、猫的礼物、嘎枝、眼眸花和海龟蛋孵化。快乐恶魂检查云色的透明度和云层高度。核心维度中只有主世界有可见的云，云底高 192.33、厚 4 格。

配置阶段的 `registry_data` 通过 `EnvironmentAttributeMap.filterSyncable` 和 `Timeline.filterSyncableTracks` 保留全部 24 个 `visual`、4 个 `audio` 属性，以及 `gameplay` 下的 `sky_light_level`、`water_evaporates`、`fast_lava`、`piglins_zombify` 和 `creaking_active`。客户端确认了核心包时复用本地定义，否则读网络数据。游戏中客户端按同步的区块群系、时钟和天气计算天空、雾、云、光照颜色、粒子、背景音乐和环境音。

GameTest 的 `timeline_attributes` 只替换测试所在维度的服务端属性系统。每个定义从默认层重新构造，在天气之后按列表追加时间线。重复的 `day` 会再次将天光等级乘以昼夜系数。结束和中止时按相反顺序还原，客户端不会收到临时注册表或额外的天空包。这里支持核心的四条时间线，自定义注册表的加载和同步仍按本页的接入表范围处理。

## 通过实际连接核对核心包

在只启用 vanilla 的存档上，分别发送完整回执和空回执。捕获实际连接收到的帧，在独立进程中以相同的包选择重新编码并回读。下列原始差异是同一轮实测。

| 回执 | 帧数 | 表数 | 条目数 | 有 NBT | 标签组 | 原始字节有差异的帧 | 规范化后有差异的帧 |
|---|---:|---:|---:|---:|---:|---|---:|
| 完整 | 33 | 32 | 432 | 0 | 15 | 1（`update_tags`） | 0 |
| 空 | 33 | 32 | 432 | 432 | 15 | 4（`worldgen/biome`、`dimension_type`、`timeline`、`update_tags`） | 0 |

三次独立改坏均使对拍失败。修改画的条目键在第 40 字节检出，将画的整型字段改为浮点型在第 80 字节检出，对调聊天参数列表中两项在第 67 字节检出。偏移从该帧的首字节算起，起点为 0。

## 启动表的加载和冻结

打开世界时，选中的包叠在内置的核心定义上，对 51 张世界表和 `dimension` 逐表列出 `<命名空间>/<表目录>/<路径>.json`。有效文件按键排序（先比路径，再比命名空间），序号即数字 ID。没有过滤器、选中的包里也没有这些目录下的文件时，加载直接返回，世界使用生成器导出的核心表和预编码的两份配置帧。

加载结果随数据代保存，`/reload` 沿用上一代的同一份。运行中启用的包里若有启动表文件，要到下次打开世界才生效；这时可选标签成员引用的新键查不到，按可选成员跳过。

已接入 52 张启动表，其中 32 张同步给客户端，20 张仅供服务端使用。各表支持的字段和用途见下表。

| 表 | 服务端读者 |
|---|---|
| `painting_variant` | 画的尺寸和面积、放置时的候选、存档里的 `variant` 键、实体元数据和物品组件里的 ID、`#painting_variant/*` 的成员 ID |
| `chat_type` | 玩家聊天、`/say`、`/me`、`/msg`、`/teammsg` 包里的类型 ID；服务端日志和 RCON 文本所用的装饰 |
| `cat_variant`、`wolf_variant`、`frog_variant`、`pig_variant`、`cow_variant`、`chicken_variant`、`zombie_nautilus_variant` | 生成时按 `spawn_conditions`（群系、结构件、月相，取最高优先级里的随机一个）选花色，缺省花色（`getDefaultOrAny`），繁殖、刷怪蛋和桶里的花色，存档和组件里的键，实体元数据里的 ID，进度和战利品谓词里的 `*/variant` |
| `cat_sound_variant`、`wolf_sound_variant`、`pig_sound_variant`、`cow_sound_variant`、`chicken_sound_variant` | 生成时在表里随机抽叫声；叫声、受伤、死亡、脚步等音效按条目的声音集播放。内联音效（`{sound_id, range}`）服务端不能当注册表音效发，退回原版经典叫声的同一槽 |
| `banner_pattern`、`decorated_pot_pattern`、`trim_pattern`、`trim_material`、`dialog` | 只按键使用：织布机的可选图案（按标签）、不祥旗帜写死的图案、锻造配方的纹饰和配方展示、纹饰材料物品的默认组件、`/dialog show` 和文本点击事件里的对话框；对话框能引用同一批里的新对话框和包里的对话框标签 |
| `enchantment` | 物品组件、存档和标签里的 ID，附魔台、铁砧、砂轮、`/enchant` 和战利品函数用的定义。效果组件控制保护、免疫、攻击、击退、耐久、弹射物、三叉戟、钓鱼、属性、经验、掉落和位置变化等行为 |
| `enchantment_provider`（服务端） | 刷怪装备、掠夺者的弩、袭击各波次的武器、末影人搬运方块掉落时的工具。支持 `single`、`by_cost` 和 `by_cost_with_difficulty`，附魔候选标签随重载更新 |
| `world_clock` | 按键保存和恢复总刻数、小数刻、流速、暂停状态。`/time of`、时间谓词和状态同步使用本世界的时钟 |
| `timeline` | 维度标签选择时间线，每条时间线按自己的时钟采样。主控和岛按同一份刻首快照读取光照、太阳角度、月相、村民日程、床与草垫规则、重生锚、水蒸发和火焰烧尽等属性。时间标记用于 `/time`、睡醒和村庄围城 |
| `sulfur_cube_archetype` | 吞下物品和读档时按注册顺序匹配原型。叠加临时属性和接触伤害，任一原型提供浮力就漂浮，最后一个带爆炸参数的原型决定爆炸。碰撞和命中读取推力、击退、音效、听距与冷却 |
| `block_transformer` | 手中物品的默认组件和组件补丁决定使用哪组转换。按点击面和谓词选择首条可用规则，先用旧状态和工具结算交互掉落再扣耐久、改方块、发声音和粒子 |
| `worldgen/block_state_provider` | 方块转换器和地物按键取状态，加载时检查悬空和循环引用 |
| `worldgen/biome` | 客户端气候、颜色和环境属性。服务端按本世界编号解析群系源、标签、结构适用群系、地物顺序、雕刻器、自然及生成期刷怪、天气、火焰、动物条件、命令和存档调色板 |
| `dimension_type` | 配置帧、登录与重生的类型编号。可改环境光、天空、方向光以及不参与服务端规则的声画属性 |
| `dimension`、`worldgen/world_preset`（服务端） | 新世界按所选预设保存三个维度，打开时应用包内同名维度覆盖。主世界支持普通、巨型生物群系、放大化和超平坦 |
| `worldgen/flat_level_generator_preset`、`worldgen/multi_noise_biome_source_parameter_list`（服务端） | 校验平坦预设的展示物品和生成设置。多重噪声参数列表按 `preset` 选择主世界或下界气候和对应地物顺序 |
| `worldgen/structure`（服务端） | 现有结构的 `spawn_overrides`，按整座结构或结构件的包围盒查找，保留显式空表 |
| `worldgen/feature`、`worldgen/placed_feature`（服务端） | 简单方块、矿石、散布矿石、冻结表层、蓝冰、紫颂植物、末地岛和平台等独立地物。放置规则包括数量、稀有度、偏移、高度、群系和方块谓词 |
| `worldgen/noise`、`worldgen/density_function`、`worldgen/noise_settings`（服务端） | 在本世界编译路由、海平面、流体和生成期生物开关，出生点、地形和地物共用同一份设置 |
| `worldgen/material_rule`、`worldgen/material_condition`、`worldgen/carver`（服务端） | 各维度地表规则、命名条件和洞穴雕刻 |
| `worldgen/structure_set`、`worldgen/template_pool`、`worldgen/processor_list`（服务端） | 结构起点和引用、拼图选件及放置时的方块处理。平坦存档的结构集覆盖按世界表解析 |
| `damage_type` | 伤害事件和谓词里的 ID；难度缩放（`scaling`）、饥饿消耗、玩家受伤声（`effects`）、死亡消息的 `message_id` 和分支。新增类型可用于 `/damage`、附魔和硫磺立方体的接触伤害 |
| `jukebox_song`、`instrument` | 唱片机的比较器输出和 1010 事件里的歌曲 ID、山羊角的吹奏时长、听距、耐久消耗和音效、`set_instrument` 战利品函数 |
| `villager_trade`、`trade_set`（服务端） | 村民和流浪商人按交易集抽交易；交易集的 `trades` 按这一代的 `tags/villager_trade` 展开，标签随 `/reload` 换，交易和交易集不换 |
| `trial_spawner`（服务端） | 试炼刷怪笼 `normal_config` / `ominous_config` 里的注册表引用，加载时按本世界的表解析，引用找不到时只有对应字段回退到默认值；绑着内置数据的线程（世界生成、放置地物）读到的引用留到方块实体第一次运行时再定 |
| `test_environment`、`test_instance` | 游戏测试环境和实例在启动时绑定，供 `/test`、测试运行器和测试实例方块使用。环境里的 `clock_time.clock`、`timeline_attributes.timelines` 按本世界生效的 `world_clock`、`timeline` 表核对，引用没定义的键整批失败；包里加的时钟和时间线可以直接引用 |

对话框按官方 `Dialog.DIRECT_CODEC`（加载和网络同步用的都是它）校验和整理，服务端只记键。同一张表的条目可以互相引用；`#` 标签引用要是内置标签或选中的包里定义了的标签，否则这条定义报错（官方在冻结时报 `Unbound tags`）。用 `RegistryConfigurationOracle check` 核对过加了三个对话框（`notice`、引用同表条目的 `dialog_list`、`confirmation`）的包：确认回执 435 条、3 条带 NBT，对话框表的原始帧和官方逐字节相同。


物品默认组件（唱片的 `jukebox_playable`、纹饰材料的 `provides_trim_material`、山羊角的 `instrument`、斧锄锹的 `block_transformer`、长矛的 `damage_type`）是按核心编号生成的。官方在开世界时按键把它们绑到这个世界的注册表；这里在读这些组件的地方按键把核心 ID 换成本世界的 ID，核心条目被过滤器藏掉时当作没有这个组件。

接入表的定义按官方直接 codec 的形状校验，核心定义经本端编码后和官方的核心帧逐字节相同（`core_definitions_encode_to_the_official_frames`）。画的宽高在 1 到 16 之间，`asset_id` 是合法标识符，`title` 和 `author` 是文本组件。聊天类型的 `chat` 和 `narration` 各有翻译键、参数列表和可选样式。任何一份文件解不开，或包把一张不可为空的表清空，都按官方的写法汇总成 `Failed to load registries due to N error(s)`，世界不打开。服务端代码按键使用的七个聊天类型必须都在；过滤器隐藏其中一个时，在打开世界时报错。

三个维度实际用到尚未支持的生成定义时，按[存档保护](datapack-save-validation.md)拒绝打开世界。

配置阶段的帧在加载时编码一次，两种回执各一份，压缩阈值打开时另存压缩后的字节。来源是核心包且内容未被覆盖的条目，在客户端确认核心包时只发键。新增和覆盖的条目始终带内容。连接在世界就绪后再取帧，因此收到 `select_known_packs` 回执时若世界还在打开，会等到打开完成。

标签的成员 ID 按世界表的编号计算。包只改了画的定义、没有改标签文件时，`#painting_variant/placeable` 的成员也会跟着新编号重算并发给客户端。

## 实现上的取舍

- 时间线没有包改动时，核心维度保留原有快速计算。通用采样器的回归测试从第 -1000 刻逐刻比较到第 216000 刻，覆盖一个完整月相周期。环境粒子、滴水粒子、音乐和环境声音按网络定义同步。自然刷怪轨道可替换整个刷怪表或用 `overlay` 分类别、代价键覆盖，显式空列表清空对应类别。生成期刷怪只看维度和群系。数量分布目前支持常量和均匀分布，其他分布的轨道会告警并跳过，保留其余轨道和标记。
- 方块转换器支持内联和命名提供器，可使用固定状态、属性复制、条件规则、加权状态、随机方块集合、旋转、随机整数属性和噪声采样。随机整数属性支持常量与均匀分布。
- 玩家近战攻击后作用于自身的首个匹配爆炸按定义处理来源、伤害、免疫集合、方块交互、点火、粒子和音效。
- 没有生成表改动时沿用静态生成器和缓存。包改动生成表时，每次打开世界单独持有生成器、地形、结构和地物缓存。同种子、同维度的两个世界也不会互用。噪声空间尺寸、其他结构集新增的同心环、化石专用处理链和部分树木专用提供器仍受[存档保护](datapack-save-validation.md)。

- 没有上下文的编解码读者（实体元数据、物品组件、存档里的画）经线程绑定读本世界的编号：给这个世界干活的线程在入口绑上它这一代的启动表视图和标签（`mc_bamboo_data::world_data`，见[数据包设计](datapack-design.md) 10.5），连接任务每解码一帧绑一次。视图归世界所有，随世界释放；同一个进程里几个世界各读各的，第二个表不同的世界照常打开。没绑定的线程读到的是核心表（调试构建里工作线程没绑定就读会 panic）。
- 过滤器把服务端按键使用的七个聊天类型之一藏掉时，打开世界就报错。官方到第一次使用时才抛异常。
- 包里的 JSON 先转成 NBT，再过文本组件和样式的校验。个别写法两边不同，例如 `"italic": 1` 官方拒绝而这里接受；超出 32 位的数字按截断处理。
- 注册表帧在世界就绪后才发。握手总等待不变，无包时的耗时见下文。
- 存档的生成设置里键存在、但生成器没有建模的设置（例如主世界用 `minecraft:caves`），仍按普通世界生成。这是原有行为。
- 运行中加进包里的画，在 `/reload` 时被可选标签成员引用会被跳过，重开世界后生效。

## 通过实际连接核对带包的世界

世界目录分别启用目录包 `file/paint` 和同内容的 `file/paint.zip`。测试用实际连接各发一次完整回执和空回执，把收到的帧原样写盘，再由独立进程里的官方编码器按相同的包选择重新编码并回读。

| 包 | 回执 | 帧数 | 表数 | 条目数 | 有 NBT | 标签组 | 原始字节有差异的帧 | 规范化后有差异的帧 |
|---|---|---:|---:|---:|---:|---:|---|---:|
| 目录 | 完整 | 33 | 32 | 433 | 2 | 15 | 1（`update_tags`） | 0 |
| 目录 | 空 | 33 | 32 | 433 | 433 | 15 | 4（`worldgen/biome`、`dimension_type`、`timeline`、`update_tags`） | 0 |
| zip | 完整 | 33 | 32 | 433 | 2 | 15 | 1（`update_tags`） | 0 |
| zip | 空 | 33 | 32 | 433 | 433 | 15 | 3（`dimension_type`、`timeline`、`update_tags`） | 0 |

画和聊天两张表的帧，原始字节与官方相同。

## 画和聊天的端到端检查

`crates/mc-bamboo-server/tests/registry_packs.rs` 在同一个进程里串行跑四项。

1. 加入 `probe:aaa` 并把 `minecraft:kebab` 改成 2×1 的包。两种回执的 32 张表共 433 条，画表里 `probe:aaa` 为 0，`minecraft:kebab` 为 25。完整回执里只有这两条带内容，空回执 433 条都带。`#painting_variant/placeable` 的每个成员比核心编号大 1。两条连接都进入游戏阶段。
2. 运行中往包里再加一幅画 `probe:zzz`、把它作为可选成员写进 `#painting_variant/placeable`，并加一个物品标签，然后 `/reload`。新连接收到的注册表帧与重载前逐字节相同，物品标签当场生效，画的标签成员不变。关服重开后画表是 53 条，`probe:zzz` 为 52 并进入该标签。
3. 包同时改聊天表和画表。玩家聊天包里的类型值是新编号加 1，`/say` 也是；日志按包里的装饰写成 `[pack] Alice: hello`。读入存档里 `variant` 为 `minecraft:kebab` 的画，元数据里的 ID 是新编号加 1，尺寸是 2×1。物品上的 `painting_variant` 组件按键往返（测试线程先绑上这个世界再读）。世界开着的时候没绑它的线程读到的是核心表，关服后也一样。再加一幅排在前面的画并重新打开，同一个存档里的画跟着键换成新编号。

四处生产代码的改坏各自单独编译运行，然后还原。

| 改坏 | 端到端测试 | 官方对拍（目录包） |
|---|---|---|
| 文件键改成先比命名空间 | 完整回执带内容的键顺序变成 `minecraft:kebab`、`probe:aaa`，断言失败 | 退出码 1，`painting_variant` 帧第 31 字节和 `update_tags` 帧有差异 |
| 包里的条目标成核心来源 | 重开后 `probe:zzz` 不带内容，断言失败 | 退出码 1，`painting_variant` 帧第 0 字节起有差异 |
| 标签不按世界编号重绑 | `#painting_variant/placeable` 仍是核心编号，断言失败 | 退出码 1，`update_tags` 帧有差异 |
| 玩家聊天用核心聊天类型编号 | 聊天包里的类型值是 1，应为 2 | 通过，配置帧不受影响 |

第四项 `two_worlds_with_different_startup_tables_open_side_by_side` 在同一个进程里同时开两个启动表不同的世界（第二个多一幅画、多一个聊天类型）：两个都打得开，聊天类型和画的编号各按各的表发给各自的客户端，测试线程轮流绑两个世界读到各自的编号和存档键，不绑读到核心表。

## 无包世界的耗时

基线是本分支最后合入的那个主线提交，另一边是本分支。两边都用发行构建，交替运行。

| 项目 | 取样 | 主线 | 本分支 | 按对变化的中位数 |
|---|---|---:|---:|---:|
| 配置阶段，从登录确认到配置结束 | 12 对，每进程 64 次取中位 | 1932666.5 ns | 1604771.0 ns | −13.79% |
| 打开已有存档到首个连接配置结束，每进程最小值 | 8 对，每进程 12 次 | 17028021.0 ns | 15907500.0 ns | −6.84% |
| 同上，每进程中位数 | 8 对，每进程 12 次 | 31805937.5 ns | 21970979.5 ns | −29.41% |

测量时机器上另有多组编译和测试，负载在 50 到 140 之间。每进程只打开一次存档的取样在 28 到 360 毫秒之间摆动，没有采用。

## 复现

在包含 26.3 内层归档与所需依赖的类路径中运行 `tools/mc-bamboo-vanilla/java/RegistryConfigurationOracle.java`。工作目录用本工作树的临时目录。参数依次是 `record|check`、世界的 datapacks 目录、帧目录、从低到高的选中包 ID。例如第一次传 `record datapacks plain-a vanilla`，另开进程传 `check datapacks plain-a vanilla`；也可另录 `plain-b` 保留两次的原始字节。目录包选择 `vanilla file/paint`，zip 选择 `vanilla file/paint.zip`。`confirmed.frames` 和 `unconfirmed.frames` 分别保存两种回执的原始未压缩帧，`play_tags.frame` 是 Play 阶段 `/reload` 之后的 `update_tags`（官方用 `GameProtocols` 的客户端编码器编 `PlayerList.reloadResources` 发的那个包）。

本端的帧由一个默认不跑的测试抓取。`REGISTRY_CAPTURE_WORLD` 指向已经放好 `datapacks/` 的世界目录，`REGISTRY_CAPTURE_OUT` 是输出目录，`REGISTRY_CAPTURE_PORT` 缺省 34782。

```
REGISTRY_CAPTURE_WORLD=<世界目录> REGISTRY_CAPTURE_OUT=<帧目录> \
  cargo test -p mc-bamboo-server --test registry_packs capture_configuration_frames -- --ignored
```

抓取测试在两次配置之后让一名玩家进服，再从控制台 `/reload`，把这名玩家收到的 Play 阶段 `update_tags` 写进 `play_tags.frame`。随后对同一个帧目录运行 `check`，包选择与世界启用的一致；`check` 对 `play_tags.frame` 也只把两层标签映射按键排序后逐字节比较。

### 变种、按键表和伤害类型的验收

`tools/mc-bamboo-vanilla/fixtures/registry-probe` 是一个覆盖其余 21 张接入表的包：十八张表各加一条 `probe:aaa`（对话框另加 `probe:bbb` 引用包里的 `#probe:mine`、`probe:ccc` 带一个内联对话框），覆盖 `minecraft:pale` 狼、`minecraft:drown` 伤害和 `minecraft:sharpness` 附魔（最高 7 级），并往 `#minecraft:quick_actions`、`#minecraft:goat_horns`、`#minecraft:no_item_required`、`#minecraft:in_enchanting_table`、`#minecraft:tradeable`、`#minecraft:non_treasure` 里加新条目。新附魔带 `primary_items`、`exclusive_set`、命中给缓慢的 `post_attack`（`random_chance` + `enchantment_level` 几率）和按实体类型标签加伤的 `damage`（`clamped` 套 `levels_squared`）。花色带结构、月相和群系三种生成条件，猫的叫声里有带和不带 `range` 的内联音效，唱片的音效是内联的，纹饰材料带 `override_armor_assets`，伤害类型带非缺省的 `effects` 和 `death_message_type`。

把这个目录拷成世界的 `datapacks/probe`，按上面的步骤抓帧，再以 `check <datapacks> <帧目录> vanilla file/probe` 运行官方程序。2026-12-11 的一轮结果：两种回执都是 33 帧、32 张表、451 条（比核心多 19 条），确认回执里 21 条带 NBT。2026-12-12 加上附魔后：452 条，确认回执里 23 条带 NBT，原始差异和规范化结果不变。精确回执只有 `update_tags` 有原始字节差异，空回执只有 `worldgen/biome`、`dimension_type`、`timeline`、`update_tags`，和无包时相同；规范化后 0 差异。改坏一次：把内联音效的 `range` 多写 1，在 `cat_sound_variant` 帧的第 84 字节检出，退出码 1。单元测试 `the_registry_probe_fixture_loads_every_wired_table` 守着这个包能加载、条目按官方键序排列。
