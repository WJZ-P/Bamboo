# 升级游戏版本和对拍工具

怎样从官方服务端重新生成版本数据，以及各个对拍命令的用法。本文原是 README 的「升级游戏版本」一节，内容照原文保留。

## 升级游戏版本

版本相关的数字都在 `mc-bamboo-data` 里。升级时从官方下载 `server.jar`，再运行：

```bash
cargo run -p mc-bamboo-vanilla -- generate <server.jar>
```

`generated/` 下的注册表由生成器按官方注册顺序（报告里的 `protocol_id`）导出，不要手写或按名字排序：
`game_event` 等表在 26.3 的官方顺序里 `entity_action` 在 `entity_place` 之后、`resonate_1..15` 在末尾，
和字典序不同。存档里的振动事件只按名字查注册过的条目，不依赖数字 ID，顺序只影响常量取值。

`generated/` 下的文件（以及 `crates/mc-bamboo-worldgen/src/structure/post_process/jungle_temple_ops.rs`）全部由
`tools/mc-bamboo-vanilla` 的生成器产出，不要直接编辑。要改生成数据——新增常量、修正数值、调整顺序——
一律改生成器（`java/Extractor.java`、`src/extract.rs`、`src/generate.rs`）再重跑导出；只改生成文件不改生成器，
下次全量重跑就会被冲掉。官方有些集合（例如 POI 的 `matchingStates()`）是 `HashSet`，迭代顺序每次 JVM 运行
都不同，生成器必须显式排序，保证全量重跑逐字节可重复。`tools/check-generated.sh` 用现有的报告全量重跑两遍
导出，并断言生成文件没变；改完生成器就跑它，确保提交里的生成文件和生成器一致（前提是先跑过一次 `generate`
让 `target/vanilla` 里有报告）。

然后启动 Bamboo，用官方网络代码让三个客户端走一遍进服、移动、建造、聊天和开关箱子，检查收到的每个包。
区块包里的方块和流体计数、高度图都由官方代码从解出来的方块重算，再和收到的值逐段比较：

**探针是按超平坦校准的**：新世界默认已经是 `normal`，所以运行探针的服务器目录里的
`server.properties` 必须设 `level-type=minecraft:flat`（建议同时设 `level-seed=0` 固定种子），
否则客户端收到的是噪声地形、探针里按超平坦写死的方块断言会失败。这个文件不进仓库。

```bash
cargo run -p mc-bamboo-vanilla -- probe 127.0.0.1 25565
```

`probe` 连的是你启动的那个 Bamboo，它跑的是离线模式。正版验证那一段要换一个服务端（`online_mode`
在启动时就定下来了），所以 `probe` 会在自己的进程里再起一个开了正版验证的 Bamboo，外加一个假的
session server 顶替 Mojang，让官方客户端代码走完加密登录，全程只走 `127.0.0.1`，不访问外网。
`tools/probe.sh` 会设 `BAMBOO_PROBE_STOP=1`，让探针收尾用 `/stop` 正常关服再验证存档；
直接跑上面的命令不会停服务端，要自己关。

探针的等待按服务端 tick 计：除了墙钟时限，还要等服务端跑过同样多的 tick。tick 栅栏是一个
补全请求（编号从 `1 << 30` 起，回执不算进补全检查），回执到了说明它前面的包都处理过了，
下一个栅栏一定落在后面的收包阶段。机器很忙、服务端一刻跑很久时，走路的每一步仍各占一刻，
不会因为一刻里攒了 6 个 4 格的移动包被「移动太快」拉回（这一点和官方
`handleMovePlayer` 一样：一刻超过 5 包就按 1 包算）。

最后让官方代码给方块行为出题和给答案，用 `mc-bamboo-blocks` 重放，比较两边的结果：

```bash
cargo run --release -p mc-bamboo-vanilla -- oracle <java 路径> [--cases N] [--only <方块或类名>] [--weather clear|rain|thunder] [--clock-ticks N] [--biome <群系>]
```

默认全量（或 `--only grass_block`）跑完五批天气 / 时钟题后，再在九种骨粉花表各不相同的群系里各跑一批草方块题
（`--biome` 换假世界处处的群系，缺省平原；没给 `--cases` 时每批 1000 道随机题，长花的固定题每批都跑）。

树苗、杜鹃、蘑菇、草方块、苔藓块和菌岩当场放地物另有一组固定题（题号从 9,000,000 起）：每种树苗的骨粉和
随机刻、四种 2×2 大树的四个角、旁边有花、长出蜂巢、长不下、泡水的胎生苗、两种杜鹃、两种蘑菇、草方块、两种
苔藓块和两种菌岩。要「真的长出来」的题由 `BlockOracle.java` 按题号跑官方代码挑出（相邻种子头几个随机数几乎
一样，题号按 7919 跳），这些题和随机题里这几类方块的骨粉 / 随机刻都逐位比较 `level.random` 最后的种子。

时钟和天色单独用官方 26.3 的类逐刻对拍：`clock-oracle` 覆盖一整个昼夜循环、
雨、雷暴、渐变中的雨、`/time set` 跳变、`advance_time` 关闭、非整数流速和暂停，
逐刻比两份世界时钟的状态与 `getSkyDarken()`；`--break-self-test` 确认天气贡献、
更新时机和时钟初值改坏都能被抓到。`--clock-ticks 18000` 让方块 / 随机刻 oracle
在夜晚场景里检查依赖亮度的方块行为。

```bash
cargo run -p mc-bamboo-vanilla -- clock-oracle <java 路径> [--break-self-test] [--show N]
```

睡眠判定和跳早数学另用官方 `BedRule.canSleep(Level)` / `Level.isDarkOutside` /
`SleepStatus` / `ClockTimeMarker` / `GameRules` 逐项对拍（`sleep-oracle`）：构造官方
`Level`，用官方时钟、时间线和天气层算出 `updateSkyBrightness()`，再真的调
`BedRule.canSleep`，覆盖多个时刻 × 晴 / 雨 / 雷、`players_sleeping_percentage` 多档和
正负时间刻；三种改坏确认覆盖天气对变暗的贡献、熟睡人数公式和跳早目标。
方块 oracle 的 `--clock-ticks 18000` 夜晚批让假世界的方块光为 0、天空光为 15，
于是 `getRawBrightness(pos, skyDarken) = max(block, sky - darken)` 真的随天色变暗，
作物 / 树苗 / 草和菌丝蔓延 / 霜冰 / 阳光探测器 / 床都在夜里重新对拍。

```bash
cargo run -p mc-bamboo-vanilla -- sleep-oracle <java 路径> [--break-self-test] [--show N]
```

下落方块和点燃的 TNT 的物理也一样：官方 `FallingBlockEntity.tick` 和 `PrimedTnt.tick` 在假世界里跑，
`mc-bamboo-blocks` 重放，每刻的位置、速度、落地后的方块和引信按 `Double.doubleToRawLongBits` 逐位比较：

```bash
cargo run -p mc-bamboo-vanilla -- entity-oracle <java 路径>
```

玩家移动也一样：官方 `handleMovePlayer` 在假世界里处理给定的方块和一串移动包，
Bamboo 重放，比较接受、拉回还是断开，以及最终位置和摔落距离的原始位：

```bash
cargo run -p mc-bamboo-vanilla -- move-oracle <java 路径> [--cases N] [--seed S]
```

光照也一样：官方光照引擎在随机场景里改方块、算光照，`mc-bamboo-world` 重放，逐段比较每个光照值：

```bash
cargo run --release -p mc-bamboo-vanilla -- light <java 路径> [--scenes N] [--seed S]
```

菜单也一样：官方菜单代码跑随机点击序列，`mc-bamboo-game` 重放，逐槽、逐个 `stateId` 比较：

```bash
cargo run --release -p mc-bamboo-vanilla -- menu <java 路径> [--cases N] [--seed S]
```

物品组件也一样：官方代码把全部物品的默认组件（还要和生成的 `item_components.rs` 对一遍）、
创造模式物品栏的全部物品、一批手写的组件，再加上按 ID 查表的枚举的越界输入
按官方的 `StreamCodec` 编码，`mc-bamboo-protocol` 解码再编码，逐字节比较，
最后把 Bamboo 写出来的字节交回官方解码，确认解出来的还是同一份组件。
同一批物品堆再用 `ItemStack.CODEC` 和 `DataComponentPatch.CODEC` 编成 NBT，
Bamboo 解码再编码后逐项相等，官方也能解回同一份物品堆；每份的 `HashedStack` 哈希也要一致。
另外比对一批 SNBT 的打印和解析：

```bash
cargo run -p mc-bamboo-vanilla -- components <java 路径> [--show N]
```

冒险模式的方块谓词用官方的 `StatePropertiesPredicate` 和 `BlockPredicate` 出题：随机挑方块状态和谓词，
覆盖方块列表、方块标签、精确值、区间、缺一端、错值、不存在的属性名、Unicode 十进制数字和 NBT，按官方 `StreamCodec`
编码后交给 `mc-bamboo-blocks` 解码重放，逐条比较匹配结果：

```bash
cargo run -p mc-bamboo-vanilla -- predicate-oracle <java 路径> [--cases N] [--seed S]
```

配方用官方的 `RecipeManager` 出题：每条有序和无序配方按自己的原料摆出来，加上平移、镜像、
换物品、缺一格、多一格和数量不同，再把每种烧炼、切石机、锻造和酿造的输入过一遍，加上随机网格；
`mc-bamboo-recipes` 重放后比较全部匹配的配方、第一条和产物的物品数量：

```bash
cargo run --release -p mc-bamboo-vanilla -- recipe-oracle <java 路径> [--cases N] [--seed S]
```

战利品表也一样：官方对随机方块状态、工具、爆炸半径和世界种子跑 `LootTable.getRandomItems`，
箱子题再按 `fill` 放进容器，实体题按 `LivingEntity.dropFromLootTable` 的参数（不放 `LAST_DAMAGE_PLAYER`）跑死亡表。
`mc-bamboo-loot` 重放，比较物品、数量、两边都能表示的组件，以及跑完后随机源的下一个 `nextLong`。
造不出的实体、袭击查询和探险地图的结构搜索会记成排除：

```bash
cargo run -p mc-bamboo-vanilla -- loot-oracle <java 路径> [--cases N] [--seed S] [--show N]
cargo run -p mc-bamboo-vanilla -- loot-oracle <java 路径> --functions --cases 8 --seed 42
```

战利品函数专项对拍同样不启动服务器。它比较物品、数量、官方 codec 组件补丁和求值后的 `nextLong`；
`loot-functions.json` 的 36 个场景覆盖本期全部新函数、`score` / `storage` / `environment_attribute`
数值提供器、`environment_attribute_check` 条件和 `slots` 条目，另外补了多修饰器属性（两次取数与
`withModifierAdded` 去重）、`set_fireworks` 的爆炸按官方 `FireworkExplosion.CODEC` 归一化、
列表操作 `replace_section`、提示框 `show` 分支和 `custom_model_data` 的 `colors` / `flags` 分支；
`--cases 8 --seed 42` 共 288 题 0 不一致。`--break-function-rng` 故意在随机染色比较前多取一次，
检查尾值比较能否抓到差异（稳定报 8 题不一致）。

探险地图专项对拍（不启动服务器）：`loot-oracle --explorer --seed 42` 比沉船、海底废墟和废弃营地箱的 27 个槽位、地图组件、物品翻译键及 RNG 尾值；
`trade-oracle --only cartographer` 覆盖有目标和无目标的报价；`map-oracle --explorer` 用人造海岸比重载后的预览像素和首个持图更新包。
这三项均不验证真实种子上的结构坐标。

世界生成的数学也一样：官方代码按一批种子和一批坐标算出每条噪声的两条求值路径、
每条注册表密度函数和七套维度设置的噪声路由的两条路径，还有三个维度的群系，
`mc-bamboo-worldgen` 重算，浮点按 `Float.floatToRawIntBits` 逐位比较：

```bash
cargo run --release -p mc-bamboo-vanilla -- worldgen <java 路径> \
    [--seeds N] [--salt S] [--points N] [--biome-points N] [--show N]
```

区块级对拍另有一道：官方在 JVM 里用 `ChunkGenerator`、`RandomState` 和 `ProtoChunk` 生成同一个
主世界区块到 `biomes`、`doFill`、地表规则和雕刻器（`--through carvers`），逐方块、逐群系比较；
不启动服务端、不接受 EULA。细节和耗时见 `docs/worldgen.md`：

```bash
cargo run --release -p mc-bamboo-vanilla -- chunkgen <java 路径> \
    [--seeds N] [--chunks N] [--salt S] [--through carvers] [--show N]
```

`gen-world` 是接进游戏后的对拍：同一套官方出题，Bamboo 侧调的是**游戏里用的那份**
`game::worldgen::generate_chunk`（`OverworldGenerator` 走 `Staged` 流水线时的纯函数）
而不是直接调 `mc-bamboo-worldgen`。默认逐 quart 格、逐方块比较 CARVERS 快照；
`--through features --all-features` 跑完 11 个 decoration step，逐格比 3×3 方块、
方块实体和 `PostProcessing` 位置表。`--break-self-test` 故意改坏一个方块，确认
对拍会报不一致：

```bash
cargo run --release -p mc-bamboo-vanilla -- gen-world <java 路径> \
    [--seeds N] [--chunks N] [--salt S] [--level-type normal|large_biomes|amplified] [--show N]
```

`spawn` 让官方 `MinecraftServer.setInitialSpawn` 出题（出生区块 + 最终出生点），Bamboo 侧
调游戏里那份 `initial_spawn`，三种噪声世界、多个种子逐个比；`flat-world` 让官方
`FlatLevelGeneratorSettings.CODEC` + `FlatLevelSource.buildTerrain` 出题，Bamboo 侧调
`FlatSettings::parse` + `generate_chunk`，逐字段、逐方块比较。两者都支持
`--break-self-test`：

```bash
cargo run --release -p mc-bamboo-vanilla -- spawn <java 路径> \
    [--seeds N] [--salt S] [--level-type normal|large_biomes|amplified] [--show N]
cargo run --release -p mc-bamboo-vanilla -- flat-world <java 路径> [--show N]
```

存档的编解码层也一样：官方 `SerializableChunkData.parse` 读 Bamboo 写出的区块 NBT 再
`write()` 回来，官方写出的 NBT Bamboo 读成 `ChunkColumn` 再写出来，两边都按 NBT 的键
比较（`CompoundTag` 用 `HashMap`，键序是哈希序）；官方 `RegionFile` 和 Bamboo 的区域文件
三个压缩 ID 双向对读，外加官方 `NbtIo.writeCompressed` 的 gzip 文件。
`StorageOracle.java` 只在 JVM 里调官方类，不启动服务端、不接受 EULA：

```bash
cargo run -p mc-bamboo-vanilla -- storage <java 路径> [--show N]
```

带槽位物品、玩家数据和 `level.dat` 的编解码也一样：官方 `ItemStack.CODEC` /
`ItemStackWithSlot.CODEC`、`TagValueInput` 和 `PrimaryLevelData.parse` / `createTag`
双向按键比较，不认识的键原样保留；只在 JVM 里调官方类：

```bash
cargo run -p mc-bamboo-vanilla -- player-data <java 路径> [--show N]
```

区块上层内容的存档 NBT（方块实体、计划刻、三种实体）另有一道对拍：
`ChunkContentOracle.java` 在 JVM 里逐类型调官方 `BlockEntity.loadStatic` /
`saveWithFullMetadata`、`SavedTick.codec` / `LevelChunkTicks.pack` 和
`EntityType.loadEntityRecursive` / `Entity.save`，Bamboo 用 `mc-bamboo-blocks::archive`
与 `mc-bamboo-storage::chunk_content` 重放，按键比较规范 JSON；另外用官方区块解析器
生成一份完整区块，Bamboo 读成 `RegionColumn` 再写出，按键比较。实体读取用进程内的假
世界，不启动服务端、不接受 EULA：

```bash
cargo run -p mc-bamboo-vanilla -- chunk-content <java 路径> [--show N]
```

编解码的耗时和压缩前后字节数（超平坦和内容丰富的合成区块各一份，解码拆成解压、
NBT 解析、组装三段）：

```bash
cargo test --release -p mc-bamboo-storage chunk_nbt_cost -- --ignored --nocapture
```

区块的加载/模拟等级也一样：官方 `DistanceManager` 在 JVM 里直接跑（不用 `ServerLevel`），
随机加票、撤票、玩家移动、改视距和模拟距离、推进若干刻，`TicketTable` 重放，逐步比较
49×49 窗口里全部区块的两套等级。事实、用法和结果见 `docs/chunk-tickets.md`：

```bash
cargo run -p mc-bamboo-vanilla -- ticket-oracle <java 路径> \
    [--scenes N] [--seed S] [--scene I] [--detail] [--show N]
```

世界边界也一样：官方 `WorldBorder` 在 JVM 里对随机的中心、大小、绝对最大值和渐变出题，
比对距离、`isWithinBounds` 的几种重载、`clampToBounds`、`isInsideCloseToBorder` 与
`Shapes.collide` 的碰撞结果、逐刻渐变后的尺寸和状态，以及六个 clientbound 包的官方编码；
不启动服务端，用官方类直接算：

```bash
cargo run -p mc-bamboo-vanilla -- border-oracle <java 路径> [--cases N] [--seed S] [--show N]
```

这些命令需要 Java 25 或更新版本。
