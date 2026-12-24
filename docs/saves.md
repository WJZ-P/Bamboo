# 存档说明

存档格式、能恢复的字段和兼容边界。本文原是 README 的「存档」一节，内容照原文保留。

## 搬旧存档

Bamboo 只打开 Minecraft Java **26.3** 的存档。更旧的存档（世界文件夹里直接有 `region/`、`DIM-1/`、`DIM1/`，或者
`level.dat` 是旧版本写的）会拒绝启动，存档不动。搬过来的办法：

1. 停掉原来的服务端，**备份**整个世界文件夹。
2. 把一份**副本**放进官方 26.3 服务端的目录，文件夹名和那边 `server.properties` 的 `level-name` 一致，然后运行
   `java -jar server.jar --forceUpgrade nogui`。等升级进度走完、开服完成，输入 `stop`。
3. 把升级好的世界文件夹搬到 Bamboo 的服务器目录，文件夹名写进 `level-name`。`server.properties`、`ops.json`、
   `whitelist.json`、`banned-players.json`、`banned-ips.json` 可以直接沿用。

`--forceUpgrade` 不能省：不加的话官方只升级有人去过的区块，剩下的仍是旧格式。Bamboo 第一次打开一个存档时，会查
每个区块（方块、实体、兴趣点三份）是哪个版本存的，有一份不是 26.3 的就拒绝启动，报出有几个、在哪个维度、其中几个的
区块坐标，存档不动。在官方 26.3 里打开过却没加 `--forceUpgrade` 的老存档，照上面三步再做一遍就行。

加了 `--forceUpgrade` 还报有旧区块，多半是官方转换那几个区块时出错跳过了（官方日志里有 `Error upgrading chunk`）。
这几个区块官方自己也读不了，只能用 MCA Selector 之类的工具照报错里的区块坐标删掉它们，Bamboo 会按种子重新生成。

26.3 自己存的世界不用升级，直接搬。用比 26.3 更新的版本打开过的存档退不回来，请用打开之前的备份。官方服务端开过
`region-file-compression=lz4` 的存档 Bamboo 读不了，也会拒绝启动：在官方服务端那边改回 `deflate`，加
`--forceUpgrade --recreateRegionFiles` 启动一次再搬。

这项检查每个存档只做一次，14 万个区块约 0.6 秒（14 核；核少会慢些，机械硬盘还要等它读完整个存档）。查过的记在
`level.dat` 根部的 `BambooChunksChecked` 里；存档拿去官方服务端开过，这个记号就没了，下次再查一遍。

## 存档

`level.dat` 读不出来时用 `level.dat_old` 顶上，坏的那份改名成 `level.dat_corrupted_<日期>` 留着；两份都读不出来就不启动，
存档一个字节都不动，和官方一样。从备份里放回一份好的就能开。

打开已有世界时，如果 `level.dat`（或回退使用的 `level.dat_old`）列出的启用包已经找不到，服务器会说出缺了哪些包并停止打开。把包放回世界文件夹的 `datapacks/` 后可以重试。

要回到以前的备份，用面板的「恢复」或 `--restore-backup`，现在的世界会改名留着，见 `docs/running.md`「恢复备份」。

已有世界按需读取区块。遇到区块调色板中合法但缺少定义的群系或方块键时，服务器记录区域文件、区块坐标和缺失键，保护该区块，然后按正常流程关服（退出码 74，见 `docs/running.md`「退出码」）。其他区块照常保存。被保护区块的区块数据、实体、兴趣点和结构引用保持原样。恢复相应定义后可以重新打开世界。

检查过的存档里又混进别的版本存的区块（比如用工具从旧存档粘了一片过来）时，走到那里也是同样处理：保护、报错、正常
关服。下次启动会重新检查整个存档，把这样的区块一次说全。真的坏掉的区块（解不了压、NBT 残缺）和官方一样按种子重新生成；
`entities/` 里读得出来的实体（宠物、村民、展示框、箱船等）照旧留着，兴趣点按新的方块重建。重新生成的内容盖掉旧数据
之前，整个区域文件先在旁边原样留一份 `r.<x>.<z>_corrupted_<日期>.mca`，能拿工具从里面抢救；`debug/chunk-*.txt` 里有
一份出错的说明，不含原始数据。

命令行版和桌面版默认把世界存在 `服务器目录/<level-name>/`（`level-name` 默认 `world`），
用官方 26.3 的 Anvil 布局：`level.dat` / `level.dat_old` / `session.lock`、
`data/minecraft/*.dat`（游戏规则、世界时钟、流浪商人的 `wandering_trader.dat`、世界生成设置、命令存储等）、`players/data/<uuid>.dat`（含 `.dat_old`）、
三个维度各自的 `dimensions/minecraft/<维度>/{region,entities,poi}/` 和同维度的 `data/minecraft/`。
`ServerConfig.world_dir` 为 `None` 时不落盘（单元测试、oracle、压测都走这条路）。

方块状态照 26.3 的 `BlockState.CODEC` 写：默认状态写裸注册名，其它状态写
`{ id, properties: { 全部属性 } }`（DataVersion 5006 起的小写键，`DataVersion` 写 5023，
官方读时不会再跑 `BlockStateFieldNamesFix`）。区块调色板和实体、方块实体里的方块状态
（下落方块、末影人手上的方块、矿车显示方块、移动中的活塞等）共用
`mc_bamboo_protocol::block_state_nbt` 这一份编解码。读的时候照官方的宽松规则：属性缺了、
值不认识或不是字符串都取默认状态的值，整数属性按 `Integer.parseInt` 读（`"07"` 是 7），
没有命名空间补 `minecraft:`；以前 Bamboo 写的 `{ Name, Properties }` 也认。读到旧写法的
区块交付进世界时标脏，下一次存盘换成新写法。结构模板 `.nbt` 的调色板（官方
`NbtUtils.writeBlockState`，总是 `{ id, properties }`）新旧两种都读，Bamboo 不写模板。
`mc-bamboo-vanilla storage` 用官方 `SerializableChunkData` 和容器 codec 逐段严格解码、逐格比对：
35723 个状态各一格的区块、带树和各种朝向 / 含水 / 红石线方块的真实地形区块、13 种手改过的
调色板项，Bamboo 写官方读、官方写 Bamboo 读都 0 差异；`structure-templates` 用官方
`NbtUtils.readBlockState` 比对 1511 个内置模板的调色板状态。

一条 IO 线程负责区域文件的压缩和读写；世界线程绝不等待 IO：启动时扫一遍区域文件头，
得到「盘上有哪些区块」的内存集合（写盘时更新）。**带世界目录时所有区块都走同一条异步读
流水线**：盘上有数据就发异步读、盘上没有时 IO 线程回 `chunk: None`，两种来源的结果都在
下一刻开头经信箱收回、按距离排序交付；没接世界目录（测试、对拍、压测）仍是当刻同步走
超平坦模板，停放表命中的写盘途中盒子也是同步快路径。配置文件里的 `chunk_worker_threads=0` 是自动选择：噪声地形使用计算池，超平坦可以内联。计算池负责解码、生成、完工组装、生成期刷怪和序列化，
`Read` 仍在 IO 线程、世界线程只做记账。改过的区块不等卸载就会保存：照官方 `ChunkMap.saveChunksEagerly` 每刻给 20 个改过的
区块拍快照交给 IO 线程，单区块 10 秒（200 刻）冷却，按坐标轮转着挑，靠后的不会一直排不上。
官方 `MinecraftServer` 每 6000 刻另有一次全量，Bamboo 不在一刻里做它：积压超过 12 万个区块时
每刻多拍几个，保证 6000 刻之内每个都轮到；6000 刻那一刻只存玩家、`level.dat`、`data/`，把攒下的
自然生长（见下）并进待存的，并开始一轮实体存盘。卸载的快照另走一条有上限的匀速队列，只有盘上还没有的才写（见下）。
「改过没有」用改动标记：方块和光照用 `ChunkStore` 的版本号，上层内容（容器、物品
组件、命令方块、讲台、方块实体、计划刻、实体、红石记忆）在写路径把区块放进脏集合，
每刻只碰这个集合，开销不随已加载区块数增长。没改过的区块不写盘，下次按超平坦模板
重建。快照是只读的（`BorrowedParts` 从 `&Region` 克隆），复用卸载存盘同一条编码路径，
不改运行态表的顺序、不换版本号，写出的 NBT 与卸载逐字节一致、区块保持加载。关服按官方 `stopServer` 顺序：不再接受连接，存所有在线玩家、把他们踢出，
再收回所有区块、存下改过的，写 `level.dat` / `data/` / `chunk_tickets.dat`，等 IO 落盘、
`sync_all`，最后释放 `session.lock`。`/save-all [flush]`、`/save-on`、`/save-off`
按官方消息和权限等级 4 实现；`/save-all` 立刻给所有已加载脏区块拍快照交给 IO 线程、
再存玩家 / `level.dat` / `data/`，每次请求排一道自己的不阻塞 IO 栅栏，成功/失败消息
等这道栅栏的回执再发（世界线程从不等待 IO）；`/save-off` 照官方 `noSave` 停掉匀速保存、
每 6000 刻的自动保存和区块卸载，`/save-on` 恢复。写盘失败时区块重新标脏、按连续失败
次数做有上限的退避后由正常保存重试，绝不永久暂停；盒子留到写成功才释放，关服时
还没写成功的区块和玩家存档会再写一遍；仍然失败就 `error!` 列出没存下的区块和玩家，
进程以退出码 74 结束。每次写盘或刷盘失败都在世界线程 `error!` 记日志（带路径和原因）并计数，
`flush` 失败作为错误报出，不当成功。关服的 `flush` 和计算池排空只要还有进展就一直等，
30 秒（计算池 20 秒）没有任何进展才记错误、放弃剩下的，绝不无限等。IO 线程 panic 或通道断开按设计稿 §14 / R12 当成
致命错误：记日志、走关服流程把还能同步写的 `level.dat` / `data/` 存下来，不挂死。

方块实体跑自己的 `tick` 时，改没改过按官方 `setChanged` 的口径算：只有计时器走了一格不算（刷怪笼的 `Delay`、熔炉的
进度、蜂在巢里待的刻数），这些数等区块因为别的原因重存时一起写下。只有一处比官方少标：没人在附近的宝库每秒往后推
下一次探测的时刻，官方每次都标脏，试炼密室的区块于是每 10 秒重写一遍，Bamboo 不标。`/save-all`、备份、没人在线时的暂停
和关服另把睡着计时的炉子、酿造台、营火、漏斗所在的区块都算上，所以正常重启不丢进度；崩溃以后这些机器的进度回到上次存盘的
时候，物品不受影响。

**卸载和关服只写盘上还没有的**，照官方 `ChunkMap.save` 先问 `isUnsaved`。Bamboo 给区块的每一份内容一个全进程唯一的编号
（`region/content_id.rs`）：整柱快照带着编号走，写成功的回执把它记成「盘上的是这一份」；之后方块、光照的版本号变了，或者上层
内容有任何标记，编号就作废。卸载时盒子带着编号回到主控，和盘上那一份相同、又没有还没落下或写失败的写，才不写；其余情况，
包括说不准的，一律整柱写。读盘装入、没再改过的也算盘上已经有。几条细则：

- 容器、物品组件、命令方块、讲台的书和红石记忆由表自己另记「写过没有」（`mc_bamboo_blocks::touched`），借出过可变引用就算。
  它只管卸载，给忘了标脏的代码兜底。
- 睡着计时的炉子、酿造台、营火、漏斗，正在放的唱片机，正在合成的合成器所在的区块卸载时一律写，进度不丢。
- 方块没改、有实体的只写 `entities/` 那一份，和官方一样每次都写；没有实体的只在上次存下的不是空的时候写一次。
- 只累加了 `InhabitedTime`，或者只是刷怪笼的 `Delay` 和挑好的下一只、折跃门的 `Age`、蜂在巢里待的刻数、潮涌核心正在打的
  目标、宝库下一次探测的时刻变了的，不写，官方也不为它们标脏。计划刻执行过、什么都没改的也不算改动，
  盘上会留着那一条，下次加载再空跑一遍（官方的 `LevelChunkTicks` 同样不标脏）。
- 岛合并时，已加载的区块只认它所在那一边的版本号；以前卸载留下的旧号盖过来，可能正好等于上次存盘记下的那个。
- 读盘时主控还排着更新的快照没交出去（拿着它的岛被判死了），读出来的不算「盘上就是这一份」。
- `/save-all`、备份、没人在线时的暂停不变：存的一直只有改过的。`/save-off` 期间不卸载，攒下的改动在 `/save-on` 以后照存，
  关服时照写。

测试和调试构建里每次决定「不写」都另外编一份，和盘上的逐字段比，不同就 panic 并写明区块和字段（`region/disk_check.rs`）。
关服时日志有一行 `loaded chunks saved at shutdown`，写着整柱写、只写实体、没写的各多少个。

随机刻带来的自然生长（海带、藤蔓、作物、草、树叶，连同它们引起的光照变化和排下的计划刻）不占每刻的名额：这些区块另记
一个集合，等 6000 刻自动保存那一刻才并进待存的，之后照样匀速写；同一个区块有别的改动时一起写掉，长过的区块卸载、`/save-all`、备份、
没人在线时的暂停和关服照写。官方同样把它们标成待存，约每 10 秒重写一次；Bamboo 崩溃时最多多丢约五分钟的生长。计划刻、方块
事件、玩家和实体做的改动照旧。

探针和每个测试都从空世界开始：单元测试 / oracle 用 `world_dir = None` 或临时目录，
不碰世界目录；`tools/probe.sh <目录> <端口> [--loaded]` 在临时目录里写好离线的
`server.properties` 再起 `bamboo`，`--loaded` 模式先建档再重启跑两遍完整 probe。
探针收尾让管理员执行 `/stop` 正常关服，脚本等服务端自己退出（最多 60 秒）当作一项
检查，再查 `level.dat` / 玩家数据 / 区域文件都在、并用 `mc-bamboo-vanilla world-dir`
让官方 codec 读一遍世界目录（区块调色板逐段严格解码，官方 `parse` 自己对调色板错误只记日志，
这里有错就判失败）；没自己退出才 `kill -9` 并判失败。缺省配置下新世界和
`--loaded` 两遍都报 779/779。仓库里不留世界目录。

（2026-11-14 按实现更新：`docs/m3-storage.md` 第 14 节、`docs/world-model-design.md` 5.3.1、
`docs/profiling.md` 第 11 节、`crates/mc-bamboo-game/src/chunk_jobs.rs`、`tools/probe.sh`；
合并提交 `05d8fa1`、`082a7c9`、`54f5fd2`）

（2026-11-14 修 main 上两个回归：① 实体 tick 中被丢弃的实体曾在
`EntityStore::taken` 里永久留一行，让 `ready_to_move_chunks()` 永远为假，玩家全离开后
区块收回卡在 "not ready"、关服（等存完盘）因此挂死；现在 `end_tick` 回收这些借用槽位，
`drain_compute` 和 `ChunkIo::flush` 的关服等待都有墙钟上限，绝不无限等。② `05d8fa1`
（经 `1a0dee9` 合并）让所有区块走异步读流水线后，全新世界进服第一刻 `submit_reads`
取 `region.players` 得到空表，读请求按坐标排序、远处区块抢先到达；现在改从 Director
票表取玩家中心，全新世界和带存档世界第一批都按距离交付。详见 `docs/m3-storage.md`
第 14 节「2026-11-14 修 main 上两个回归」。）

### 存档已知限制

- 只做 Anvil。Linear、lz4（压缩 ID 4）、自定义压缩（ID 127）、老布局转换都不做；
  第一次打开时查到 lz4 或自定义压缩的区块会拒绝开服。检测到老布局（世界根有 `region/`、`DIM-1/` 或 `DIM1/` 目录）会拒绝开服，避免把旧档当成新世界覆盖。
  转换办法见开头的「搬旧存档」。不要删除或改名这些目录来跳过检查。
- 2026-11-30 之前的 Bamboo 把区块调色板里的非默认状态写成 `{ Name, Properties }`，和
  `DataVersion` 5023 写在一起，官方 26.3 读不出来：它不报错也不拒绝打开，只记日志、用部分
  结果继续，于是这些区块里每个非默认状态的方块（树叶、楼梯、横放的原木、台阶、含水方块、红石线……）
  都会读错（`storage` 对拍里旧写法的 34437 / 2038 个非默认格子全错）。新版 Bamboo 能读这种
  旧区块，并在区块加载时标脏、下一次存盘换成新写法；**从没被新版 Bamboo 加载过的区块盘上还是
  旧写法**，没有批量升级工具。要把旧 Bamboo 世界交给官方服务端，先用新版 Bamboo 把要保留的
  区域都加载一遍并正常存盘。实体和方块实体里的方块状态（下落方块、末影人手上的方块、矿车
  显示方块等）更早就改成了新写法、读时新旧都认；再早存下、之后没再存过的实体文件里可能还有
  旧写法，读到它们不会触发标脏，只在所在区块因为别的原因重存时一起换掉。
- 不逐次强制刷盘：写盘在 IO 线程异步做，存档栅栏和正常关服时集中刷盘（Q4）。`kill -9` 崩溃最多丢
  最近还没匀速轮到的脏改动和没落完的快照；`/save-off` 期间不写盘也不卸载。
  方块实体里不存档的运行态（容器开合人数、告示牌编辑中的玩家）改了不标脏。
- 只持久化改动过的（脏）区块。关结构的默认 flat 未改过的区块按模板重建；走多阶段的世界生成的区块
  一律算「改过」而写盘（官方可以丢弃原样生成区块，见世界生成已知限制）。
  `data/minecraft/world_gen_settings.dat` 用官方 `WorldGenSettings.CODEC` 写出这一局的
  种子和维度生成器：flat 写 `minecraft:flat` + 地层（层和超平坦模板一致），噪声世界写
  `minecraft:noise` + `biome_source` / `settings` 注册名；读档时以它为准，空 `level-seed`
  的随机种子重启后固定。`saved-data` 用官方 codec 检查超平坦和三种噪声设置，以及三个维度的生成器条目。
- 玩家的三份文件（存档、统计、进度）：离开、自动存盘和 `/save-all` 时世界线程只拍快照，IO 线程的压缩帮手编码，IO 线程写。
  官方是在世界线程上写完才放玩家走，这里自己保证马上重进读到的是最新那份（`player_files.rs`）：内容留在内存里直到
  写成功，离开时写的再多留约一分钟；进服时由连接任务读出并解析，还没写完的直接从内存读；世界线程放人进来时再核对
  一次，连接任务读过之后又有新的就换成新的。同一账号上一次的离开还排着队时，新的进服等它做完。写失败的一直留着，
  重进还读得到，关服时再写一遍。
  插件用 `open_player` 改离线的人走同一条路：读的时候先看内存里没写完的，关掉、插件停用、关服时照常交给写盘线程；
  人进服时当场把改过的那份换给他，也写盘（`plugin/player_files.rs`）。
- 插件的 `regenerate_chunk` 在 IO 线程上把一块从 `region/`、`entities/`、`poi/` 三份文件里删掉，区块要先卸载干净、没有写在路上。连同「盘上就是这一份」的编号一起忘掉，之后生成的那块按新的算。
  三份里有一份删不掉就把前面删的放回去（`storage/chunk_io/plugin.rs`）。在它之前要的 `read_chunk` 抄到的一定是丢之前的。
- 玩家数据按官方 `PlayerData` 的键恢复：首次定位使用存档中的双精度坐标（非有限值退回方块中心）、
  朝向、游戏模式、物品栏、末影箱、选中槽，以及血量、受伤 / 死亡计时、经验三项、
  饥饿与食物、属性、状态效果、能力、肩上鹦鹉、`RootVehicle` 和末影珍珠。
  能力标志随游戏模式调整，创造模式保留飞行状态，飞行和行走速度按存档恢复。其余字段由
  `runtime_player_data` / `restore_inventory` 写读往返，`player-data` 子命令与官方 codec 对拍。
  预加载区块时才按所在方块向下取整。盔甲和副手照官方写在 `equipment`
  复合标签里（`Inventory` 只有 0..35；旧版 Bamboo 写在 `Inventory` 36..40 的装备读档时接回）。
  `respawn`、`recipeBook` 和 `seenCredits` 分别用于重生、配方书和末地片尾；未建模的字段随档保留。
- `level.dat` 写回运行时的出生点、默认游戏模式、难度（和 `time` / `last_played`），
  没有运行时状态的字段（`LevelName`、`allowCommands`、特性列表、
  服务器品牌、版本历史）照官方保留读进来的值；`world_gen_settings.dat` 读得懂时原样写回，
  `game_rules.dat` 里默认特性没开的规则也原样写回。启动时读回：游戏时间从 `Time` 接着上次存盘的值走，岛的计划刻时钟也从这个值起算，
  所以漏斗、计划刻等和绝对游戏时间比较的逻辑在重启后不用退回 0；
  `data/minecraft/game_rules.dat` 用官方 `GameRuleMap.CODEC` 的键
  （带命名空间、布尔 Byte / 整数 Int）写 `/gamerule` 的真实值，启动时读回；
  世界边界用 `WorldBorder::export_settings` / `restore`（`restore` 传存档里的游戏时间）
  写到官方按维度存放的 `dimensions/minecraft/overworld/data/minecraft/world_border.dat`，
  启动时读回；`data/minecraft/world_clocks.dat` 用官方 `PackedClockStates.CODEC`
  按注册表键写主世界、末地和数据包新增的世界时钟（`total_ticks` / `partial_tick` / `rate` / `paused`），
  启动时按官方 `ServerClockManager.init` 读回，昼夜时间也接着走。新世界的各个时钟都用官方
  初值（0 刻、流速 1、不暂停），每刻按官方 `ServerClockManager.tick` 推进，`advance_time`
  规则为假时冻结（游戏时间仍照常加一）；`/time set`/`add`/`pause`/`resume`/`rate`/时间标记、
  时间线和 `query` 都挂在正确的时钟上。
  `data/minecraft/world_gen_settings.dat` 写官方 `WorldGenSettings.CODEC`
  形状的种子与维度生成器（见上一条），读档时再读回。游戏规则 / 世界边界 /
  世界时钟 / 天气 / 导出的超平坦默认值常量用官方 codec 对拍（`saved-data` 子命令）。
  数据包启用列表随 `level.dat` 保存，计划事件写入 `scheduled_events.dat`，末地龙战写在末地目录。天气照 `WeatherData.CODEC` 写 `data/minecraft/weather.dat`（五个计时和开关），开服读回后照 `prepareWeather` 把在下的雨、雷强度直接设成 1，重启前在下雨重启后接着下。命令建的 Boss 栏写进 `data/minecraft/custom_boss_events.dat`，插件建的不存。
  流浪商人的 `data/minecraft/wandering_trader.dat`、袭击的 `dimensions/minecraft/overworld/data/minecraft/raids.dat`（官方按维度存；旧版误写在全局 `data/` 的文件仍能读回）、
  地图的 `data/minecraft/maps/*.dat` 和 `/data` 的 `command_storage.dat` 都已按官方 codec
  写读（见 `save_data.rs` 与「流浪商人」「袭击」「地图」几节）。
  三个维度分别保存边界、袭击和 `chunk_tickets.dat`；`/forceload` 的强加载区块随所在维度恢复。
- 盘上 `Status` 不是 `minecraft:full` 的区块当成 ProtoChunk 读回：方块层、quart 群系、
  高度图、两层光照、`isLightOn`、结构起点 / 引用、PostProcessing、方块实体、计划刻和
  实体按盘上的内容恢复；Director 把盘上阶段记进记录，只跑它之后的阶段到 `Full`。
  下次写盘写真实阶段（官方 `getPersistedStatus()`），只有完工才写 `minecraft:full`。
  `.mcc` 外置大区块可与官方双向读写，兼容旧 Bamboo 写出的带桩文件；
  外置载荷缺失时按官方记录错误并视作区块缺失。区块、玩家和 `data/` 的大小和官方一样不设上限
  （只在解压超过 512 MiB 时当成坏数据）。普通区块读错会重新生成，读写异常由后台写入
  `debug/chunk-<关卡>-<本地时间>-server.txt`。重新生成的内容写回去之前，整个区域文件先原样抄一份在
  旁边：`r.0.0_corrupted_<yyyy-MM-dd_HH-mm-ss>.mca`，每个文件每次运行最多一份，已有一模一样的副本就不再抄，日志里写明路径。
  实体那一份（`entities/`）读不出来，或者区域文件的表头指到文件外面（多半是断电后文件变短）时也这样留一份。
  官方只保存诊断信息，不留副本。确认不需要以后可以删掉。
  官方 codec 的多阶段往返对拍见 `mc-bamboo-vanilla resume-world`：
  每个能存盘的阶段 × 四种邻居状态组合，逐格比方块、群系、高度图、方块实体、光照和结构，
  带结构 / 不带结构各一组，含三种改坏确认，全部 0 不一致。
- 玩家文件名照官方 `getStringUUID()` 用带连字符 UUID；坏玩家文件另存
  `<uuid>_corrupted_<yyyy-MM-dd_HH-mm-ss>.dat`（按保存时的服务器本地时间），日志写明原因、备份位置，
  以及用的是上一份存档还是从头开始。`data/` 下的世界数据（计分板、地图、天气、边界等）读坏时也这样留
  一份再从头开始；存着种子的 `world_gen_settings.dat` 例外：读不出来就不开服，也不动任何文件，
  不然会换成新种子再盖掉它。
  `/save-all` 无论是否带 `flush`，都要等本次请求的 IO
  栅栏回执才报告成功或失败（比官方同步保存晚，
  但世界线程不等待 IO）；`/save-all` 和匀速保存都用 `BorrowedParts` 从 `&Region` 只读拍快照，
  **不取出/放回盒子、不算完待算光照、不动区块包缓存、不改运行态表的顺序和版本号**。
- 玩家文件里用 `get*Or` 读的数值字段（`Fire`、`Air`、`HurtTime`、`DeathTime`、`SleepTimer`、
  `OnGround`、`FallFlying`、`XpP`、`Health`、饥饿等）照官方 `TagValueInput` 走 `NumericTag` 的取值：
  浮点数先 `Mth.floor`，short / byte 取低位（不饱和），长整数直接转 float；不是数值标签按缺省，
  不会让整份文件读失败。`Air` 照 `Entity.load` 按 int 读，写的时候才截成 short。
  `mc-bamboo-vanilla player-data` 有 19 个换掉单个键的坏数值用例，和官方读出的字段逐个比。
- 玩家文件里用 codec 读的字段（`UUID`、`Pos`、`Motion`、`Rotation`、`Dimension`、`playerGameType`、
  `previousPlayerGameType`、`abilities` 各项、`LastDeathLocation`、`sleeping_pos`、`entered_nether_pos`、
  `respawn` 等）照官方 `TagValueInput.read` 取部分结果：列表长了取前几个，读不出来只让那一项缺省，
  整份文件照样读进来，不会当成新玩家。进服时位置读不出来从世界出生点找落点，朝向和维度读不出来用
  世界出生点的，游戏模式读不出来用服务端默认值（官方 `PrepareSpawnTask` 的 `SavedPosition` 和
  `ServerPlayer.readPlayerMode`）。`player-data` 另有 55 个换掉（48）或删掉（7）单个键的坏 codec 用例，
  比整份字段和进服用的三项读没读出来。根标签名照官方 `NbtIo.readUnnamedTag` 跳过、不检查，
  `player-data` 有一个根名为 `Player` 的用例。
- 火把抖动表、容器开合状态与计数、方块实体的 `dead` / `recheck_at` 等瞬时状态不存；
  `/random` 和 `/loot` 命令用的按名随机序列照官方 `RandomSequences` 写进 `data/minecraft/random_sequences.dat`（`salt`、两个开关和每条序列的 Xoroshiro 状态；开服新建的第一次存盘就写，读回后要等有序列被取数才再写），重启后接着取数，`saved-data` 双向对拍并比较读档后的取数；世界随机源，以及方块掉落、容器战利品、钓鱼等用的岛上序列（每座岛一份，和官方全服一份不同）不存档；计分板和队伍写进 `data/minecraft/scoreboard.dat`，Boss 栏写进 `custom_boss_events.dat`。

（2026-11-14 按实现更新：`docs/m3-storage.md` 第 14 节 `外置区块和非 full 的 ProtoChunk`、
`crates/mc-bamboo-game/src/region/content_snapshot.rs`、`crates/mc-bamboo-game/src/region/column.rs`
的 `encode_loaded_column`；合并提交 `7e23929`、`be36ac3`、`1828b8c`）

有计算池时，`tick` 和 `thread` 两种模式都将末尾生成阶段、完工组装和包体预编码合成一次派发。
无池时内联组装。8 线程纯 `paced` 下，`tick` 模式吞吐从 48.537、45.794 提到 55.715、53.554 柱/秒，
见[组装复测](profiling.md#43-末尾生成阶段与组装共用一次派发)。
区块内容与线程数和回执到达顺序无关，交付落在哪一刻仍取决于调度。
生成期刷怪规则在合并任务派发时读取，途中切换规则不会改变已派出的任务。
取消时原盒子随回执带回，其余输入要么能从盘上重读、要么能纯函数
重算；`disk_upper_bytes` 经停放表（而非盘上）重读的路径在 `cb-d-thread` 里**已修**
（`Task::Read` 命中 `parking` 且 `status != Full` 时用 `encode_column` 把停放盒子重新打包
传给 `restore_decoded_stage`，方块实体 / 计划刻 / 实体在完工组装时装回），并有「取消的
组装 / 生成的盒子续跑后仍带方块实体」测试；详见 `docs/performance-optimizations.md`
§35 / §36。

`director_mode = thread` 在有计算池时起一条 Director 线程，世界线程在自己
用不到宿主的窗口里把 `Box<DirectorHost>` 与占位宿主交换指针借出，Director 线程收 IO /
计算池回执、续派流水线，面向岛 / 分区器的产出记进外发簿，世界线程的 `poll_io` /
`tickets` / `tick` / `accept_replies` / `shutdown` / `lose_chunks` 入口按序重放。**已知限制**：① 开关关着时不起线程、不建外发簿、池 / IO 不装
唤醒句柄，行为与盘上字节都不变；开着时种子 2026 的 {关,开} × {1,8 线程} × {reply,paced}
方块 / 光照 / 实体导出逐字节相同（SHA256 与 §34.5 一致），交付落在哪一刻仍取决于调度。
② 刻间、分离和混合驱动等岛时都可借出宿主。混合驱动追赶欠刻时仅在等岛期间借出，落地前收回。
③ 20 人飞行加 14 个忙进程，改后两轮各窗口收回 p99 最高 22、18 µs。另行注入慢岛时，
追赶窗口收回 p99 为 26、36 µs。历史重负载轮仍出现过毫秒级等待，见 §36.6 和
[追赶复测](profiling.md#422-混合驱动追赶时借出宿主)。④ 评审后
补了「多岛 + 分离 / 混合驱动 + Director 线程开 / 关」的收尾逐字节对照与不变量测试、乱序
压力（`BAMBOO_POOL_DELAY_SEED` 按 `TaskId` 注入 0–3 ms，3 个种子导出逐字节相同）和背压
上限触达测试，并修了「panic 后再借出卡死世界线程」与「多岛线程窗口跑分区器」两处必修；
续作二又修了「W2 借出窗口里判死跑在占位宿主上」（`bury` 开头先 `recall_director()`
收回真宿主，附复现测试），把占位检查从 `debug_assert!` 改成正式构建也生效的 `assert!`
并扩到全部 `pub(crate)` 入口；但 W2 混合驱动与岛判死 / 拆合的专门逐刻交错对照仍缺。
  生产配置已接入 `director_mode`，有计算池时缺省为 `thread`。历史测量见 `docs/performance-optimizations.md` §36。）

### 岛与世界生成运行时的已知限制（分支 `cb-crash`）

- **天空光的数据层（「岛被判死」的根因，已修）**：邻居计数回到 0 的段不丢数据层（区块柱被
  收走、换岛时保留从邻居照过来的光，见 `light/storage.rs` 的 `rebind_area`），这是 Bamboo
  和官方不同的地方。官方 `SkyLightSectionStorage.createDataLayer` :93-112 在
  `y < topSection` 时一直往上找有数据的段，靠的是上面一定有一段；Bamboo 里一段自己留下的那
  一层可以正好是这一列最高的一层，照官方的写法永远找不完，岛的那一刻卡死在光照里
  （debug、release 都一样），30 秒后被判死。现在只在这一列存着数据的范围里找，上面没有时
  按「这一列最高的段」新建（开了光照全亮，否则全暗），和官方在不变量成立时走的分支相同。
- 结构刷怪覆盖（官方 `ChunkGenerator.getMobsAt` :473-498 → `StructureManager.getAllStructuresAt`
  :180-184 / `fillStartsForStructure` :71-79）读区块自带的 `structures` 标签里的引用和起点，
  不再从种子重算 17×17 个区块，也不在岛的 tick 线程上首次构建全进程的结构状态。开服时
  同步装好世界生成数据，结构状态由后台线程预热；要塞往群系靠最贵，官方放在后台一次算完
  （`ChunkGeneratorStructureState.ensureStructuresGenerated`），这里用到哪个才算哪个。和官方有三处
  故意差异：① 位置所在区块没加载时官方同步加载它，Bamboo 回退群系刷怪表（不记进索引）；
  ② 被引用区块没加载时官方同步加载到 `STRUCTURE_STARTS`，Bamboo 按种子重算那一个区块的
  起点（和写标签用的是同一个纯函数）；③ ②需要的结构状态还在预热时，这一次查询回退群系表
  且不记索引，预热好了再建。③只在「位置区块引用了带刷怪覆盖的结构、该起点区块此刻没加载、
  而且开服后预热还没做完」同时成立时发生，这时选中的生物和世界随机源的取数可能和预热完成
  后不同；种子地图、存档格式、网络协议不受影响。读盘解码一个引用了这类结构的区块时，
  计算线程会先把②要用的外部起点算进全进程共享的起点表，岛线程不再为它重算几十毫秒；
  那一次还没算完时岛同样不等，按③回退。下界要塞的结构件覆盖和
  `isInNetherFortressBounds` 共用区块结构索引。
- 判死检查按墙上时间。主控两次判定相隔超过 1 秒时，这段间隔最多按 1 秒算进运行中岛的已跑
  时长（进程被挂起、机器睡眠、主控和岛卡在同一把写日志的锁上时，恢复的瞬间不判死；主控只是
  慢的时候真卡死的岛每次判定仍然记 1 秒，照样会被判死，只是晚一些）。官方 `ServerWatchdog`
  直接比 `Util.getNanos()` 和下一刻时刻，不做这层扣除。
- 判死时邮筒里「交付信还没取走就又要收回」的位置不算死岛丢掉的区块：盒子从未进过这个岛，
  两封信都留着，同编号的新岛收信时把盒子原样退回；算成丢了会让新岛加载一个 Director 不知道
  的区块。
- 无池模式下，**已决定不做**解码、生成和光照共用的每刻耗时上限。标准超平坦关结构、视距 10，
  带存档和无存档各测两轮，6 人飞行整刻 p99 为 5.45–6.09 ms，最长 12.68 ms；
  20 人 p99 为 12.68–13.58 ms，最长 28.63 ms，均无超时刻。
  交付、收回仍各有每刻预算（缺省各 64 个区块），详见[无池飞行复测](profiling.md#44-无池飞行复测)。
