<div align="center">

<img src="assets/icon.png" width="128" alt="Bamboo" />

# Bamboo

用 Rust 从零编写的 Minecraft 服务端

A Minecraft server written from scratch in Rust

</div>

> 多名玩家可以在主世界、下界和末地之间旅行，在生存模式建造、采集、合成、交易和完成进度。玩家可以互相看见和聊天，打开箱子、用活塞推动方块、在告示牌上写字、给书署名并在讲台上翻页。生存和冒险模式放置方块会消耗物品，使用合适的工具采掘可获得战利品；地上的物品可以捡取，也可以按 Q 丢出。新世界默认使用 `normal` 噪声地形，`level-type=flat` 可改用超平坦主世界。自然刷怪按维度、群系和结构选表，只会生成已建模且满足生成条件的生物。`server.properties` 和 `bamboo.toml` 控制世界生成、视距和线程等设置。区块、实体和玩家数据按 26.3 的 Anvil 布局保存在服务器目录的 `<level-name>/` 下；可恢复的字段和兼容边界见「存档」。

## 运行

命令行版在仓库根目录运行，日常开发用 `cargo run --release --bin bamboo`。只构建正式发行版用
`cargo dist-server`，等价于 `cargo build --profile dist -p mc-bamboo --bin bamboo`。
产物为 `target/dist/bamboo`，Windows 上为 `target/dist/bamboo.exe`。

日常使用 `release` 可以缩短编译时间。正式发行统一用 `dist`，启用薄链接优化，每个包只生成一个
代码单元。实测命令行程序小约 34%，两组生存负载少执行约 3.5%–4.7% 的指令，冷构建约需两倍时间。
[测量数据](docs/performance-optimizations.md#6425-发行配置的取舍)

服务器目录缺省是当前目录，里面放 `server.properties`（官方 26.3 的键和默认值）和
`bamboo.toml`（Bamboo 自己的项）；两个文件不存在时会按默认值写出来。
`bamboo --server-dir /srv/bamboo` 可以指定服务器目录，`bamboo 127.0.0.1:25566`
可以临时覆盖这一次的监听地址而不写回文件。完整说明见 `docs/configuration.md`。

### 缺省是性能优先

`bamboo.toml` 的缺省值按「性能优先、玩家基本感觉不到的不一致可以接受」定，开箱就是
性能模式，不需要另外打开什么。文件里只有开服的人看得懂的几项：实体并行线程数（缺省自动，
按 CPU 核数算）、推挤上限（8）、生物降频距离（32 格）、生物休眠距离（64 格）、区块生成线程数
（自动）、按玩家算刷怪上限、连接护栏、代理转发和日志级别。

和官方相比，玩家可能注意到的差别：

- **离玩家 32 格以外的生物反应慢一点**：每 2–4 刻才想一次下一步做什么，转身、追人晚 0.1–0.2 秒；
  走路、掉落这些物理照常。
- **64 格以外的生物基本不动**：每秒才完整活动一次，久了轮流醒一会儿。靠生物自己走进陷阱的
  远处刷怪塔会变慢；站在刷怪塔旁边挂机的不受影响（生物离你近）。
- **挤成一团的生物散开得慢**：每只生物每刻最多被推 8 次（和 Paper 一样），挤压伤害照旧。
  刷怪塔里挤着几百只生物时不会再把服务器拖垮。
- **生物寻路晚一刻**：转向最多慢 0.05 秒；一直找不到路的怪隔 2 秒才再试。
- **被关在隔间里、已经交易过的村民每 5 秒才想一次**，睡着的村民每 5 刻想一次；被打、看到怪物、
  恐慌、有人来交易或者敲钟时立刻恢复正常。
- **实体并行算**：同一刻里实体看到的是这一刻开始时的样子，地上的物品合并最多晚一刻，
  TNT 的击退晚一刻生效。
- **相距很远的玩家各自一个「岛」并行跑**：跨岛传送、命令反馈、聊天晚一到几刻；区块比官方晚一刻到。

想要哪一项回到官方的做法，在 `bamboo.toml` 里把它设成 0（推挤上限、两个距离）或 1（实体线程）；
其余排查用的高级项见 `docs/configuration.md` 的「排查用的高级项」。老版本写出的 `bamboo.toml`
（每一项都写着当时的缺省值）第一次读到时，和老缺省一样的值会换成新的缺省值，自己改过的值照留。

桌面控制台（需要 Node.js 和 pnpm）：

```bash
cd apps/desktop
pnpm install
pnpm start
```

`pnpm start` 仍用 `release`，`pnpm start:debug` 用未优化的开发配置，适合调试。
桌面端在 `apps/desktop` 下打包，以下产物路径相对仓库根目录。

| 命令 | 配置 | 产物 |
| --- | --- | --- |
| `pnpm run package` | `dist` | `target/dist/bundle/` 下的安装包，Windows 上生成 MSI 和 NSIS |
| `pnpm portable` | `dist` | 免安装程序 `target/dist/bamboo-desktop`，Windows 上带 `.exe` 后缀 |

只想看界面、不想编译 Rust 端时，用 `pnpm dev` 起开发服务器，再用浏览器打开它给出的地址
（默认 `http://localhost:1420`）。页面发现自己不在 Tauri 里，就会装上一个假后端：
状态、玩家进出、性能采样和日志都是仿出来的，启动、停止、发命令和保存设置都能点。
地址后面可以带参数摆场景：`?state=running` 一打开就在运行，`players=12` 开场人数，
`flood=300` 每秒灌 300 行日志，`loglevel=trace` 带上调试日志，`fail=1` 让启动失败，
`quiet=1` 不自动进出玩家和刷日志，`plugins=0` 让插件目录是空的（默认有每种状态各一个演示插件）。假后端只在开发模式加载，不进生产包。

桌面端的界面是像素风的：窗口背景是一片用 WebGL2 现算的方块世界，服务器停着是夜晚，
启动时日出，运行中是白天；前面是总览、控制台、玩家、插件和设置五个页面，左边一条竖着的快捷栏
切页，数字键 1–5 也能切。贴图、图标、字标和玩家头像都是代码里画的，没有用游戏的素材。
背景世界在窗口失焦时降到每秒 12 帧，最小化时停下，标题栏上的暂停按钮可以让它停在一帧；
系统设了「减少动态效果」时也只画静止的一帧，显卡不支持 WebGL2 时换成一张静态的像素天空。
前端除了 React 和 styled-components 没有别的运行时依赖。

设置页左边按「官方设置」和「Bamboo 优化设置」两个分区列出八个分组，右边一次显示一组，
也可以直接搜设置项；读写 APP 数据目录 `server/` 下的 `server.properties` 和 `bamboo.toml`，
和命令行版完全是同一套文件。每一项都写了用途和默认值，越界的值和互斥的组合
（比如正版验证加代理转发）会当场提示，改过还没保存的项有金色标记，可以单项撤销。
「世界生成」一组能改新世界的种子、世界类型、
生成结构开关和超平坦预设；种子和世界类型只对新建的世界生效，已有存档不会变。
「Bamboo 优化设置」只列 `bamboo.toml` 里写出来的那几项（实体线程、推挤上限、降频和休眠距离、
区块生成线程、按玩家算刷怪上限、连接护栏、代理转发、日志级别），缺省已经是性能优先，
没有「一键性能模式」按钮；排查用的高级项不在界面上，起服时照文件里的值，保存设置不会改它们。
老版本的 `server-settings.json` 第一次启动时
导入一次，之后不再读它。服务端只在启动时读一次，所以改完要重启服务器才生效。

控制台顶部有 CPU 和内存监控，每秒更新一次，曲线显示最近 60 秒，参照任务管理器；
CPU 的量程跟着最近 60 秒的峰值在 10%、25%、50%、100% 之间换档。
服务端跑在应用进程里，所以显示的是这个进程占整机的 CPU 和它的工作集，旁边附整机的 CPU 和内存；
WebView2 的渲染进程不算在内。下面是日志：界面最多留 10000 行，可以按级别筛、按文字搜，
往上翻时自动停止跟随。最底下是命令输入栏，回车把一行命令交给服务器控制台执行，
权限和命令行版的终端一样（4 级），输出出现在日志里；上下键翻历史，Tab 补全常用命令。
玩家页上每名玩家有一个「踢出」按钮（点两下确认），发的就是 `kick` 命令。
插件页左边列出 `plugins/` 里的每个插件，右边是详情：ID、版本、名称、ABI 版本、来源（散装目录，
或 zip 包和选中的目标三元组）、状态、随附的数据包 `plugin/<id>`、登记的命令、权限节点和消息通道、
回调和 `run_async` 任务各自的次数与累计耗时（耗时是抽样估算：每个插件每种回调每 32 次计一次时，
按抽到的乘 32；次数是精确的）。被跳过（清单错、ID 重复、
ABI 不符、缺当前平台的库、缺依赖、依赖成环、装载失败）和因回调出错被禁用的插件用金色、红色标出，
详情最上面写原因原文。服务器没在运行时列表是只读扫描：只解析清单、检查依赖和库，不装载、不解压。
「打开插件目录」用系统的文件管理器打开 `plugins/`。插件不卸载，所以页面上没有启用 / 停用开关；
改了插件要重启服务器，开发时可以按「开发重启」（点两下确认，见 `docs/plugin-guide.md`「开发时少重启」）。

App 图标的源图由 `node scripts/make-icon.mjs` 生成（把界面里那张 16×16 的竹子标志放大），
再用 `pnpm tauri icon src-tauri/icons/icon-source.png` 生成各个尺寸。

## 日志和崩溃报告

服务端启动（命令行版和桌面 APP 都在内）时在**服务器目录**里建 `logs/` 和 `crash-reports/`：

- `logs/latest.log`：本次运行的日志，每行开头是本地时间（`2026-11-28 16:04:12.345`）。
  启动时若上一份 `latest.log` 不是空的，照官方 Log4j 配置（`RollingRandomAccessFile` +
  `OnStartupTriggeringPolicy` + `TimeBasedTriggeringPolicy`）归档成
  `logs/YYYY-MM-DD-N.log.gz`：日期是旧文件最后修改的那一天，N 从 1 起取那天没用过的最小号；
  服务端开着跨过零点时也滚动一次，把到昨天为止的内容归档成昨天的文件。归档流式压缩，不把
  整份日志读进内存；压缩失败就改名成不压缩的 `YYYY-MM-DD-N.log`，连改名也失败就接着旧文件
  往后写，任何情况下都不截掉旧日志。
- `crash-reports/crash-YYYY-MM-DD_HH.MM.SS-server.txt`（官方 `CrashReport` 的命名）：任何
  线程 panic 时由 panic 钩子当场同步写出，含时间、Bamboo 版本、提交号和对应的 Minecraft 版本、
  线程名、位置、消息、`Backtrace::force_capture()`、每条 tick 线程正在跑哪个岛 / 哪个派出号 /
  最后跑完哪一段，以及在线玩家的位置。钩子随后往日志里记一条带报告文件名的 ERROR 并把日志
  刷到磁盘；panic 消息经非阻塞的控制台那一路输出，装了文件日志时不再调 Rust 缺省钩子往
  stderr 同步打印（理由见下面的已知限制）。
- `crash-reports/island-dead-YYYY-MM-DD_HH.MM.SS-server.txt`：岛被判死时写一份，内容是判死
  日志的全部字段（岛号、原因、跑了多久、卡在哪一段、欠的刻数、玩家、区块）加上所有 tick 线程
  的信标和在线玩家位置；APP 关掉后仍能查到当时各岛卡在哪一段。

**不阻塞世界线程**：写文件在专用线程 `bamboo-log-writer` 上做，写控制台（stdout）在另一条
专用线程 `bamboo-log-console` 上做；发出日志的线程只把格式化好的一行拷进一块内存、往通道
投一次，不取锁、不碰磁盘和控制台（Windows 上在控制台窗口里选中文字会暂停输出，以前这会把
世界线程和岛的 tick 线程一起卡住，岛会被判死）。写线程把排着队的行攒成批，队列空了才刷
出去。排队有上限：文件 64 MiB、控制台 8 MiB、桌面 APP 界面 10000 行；哪一路卡住，那一路
超出的行就丢掉并计数，恢复后记一行「丢了几行」，别的路不受影响（控制台卡住时文件照样完整），
世界线程永远不等。命令行版 `main` 返回时、桌面 APP 的退出事件里、第二次
Ctrl+C 强制退出之前、以及 panic 钩子里都会把排队的行刷出去（每一路最多等 3 秒）。判死报告在
世界线程上只拼文本，落盘交给写线程。panic 钩子不再调 Rust 缺省钩子往 stderr 同步打印
（stderr 同样会被卡住的控制台卡住），panic 消息经上面的非阻塞控制台那一路输出。

发日志的线程仍可能等待的地方只剩这些，都不涉及磁盘或控制台 IO：分配内存（系统分配器的
内部锁）；桌面 APP 送界面那一层的一把短锁（只做入队，转发任务取走一批或界面要历史时也
只拿一下）；panic 的那条线程本身（同步写崩溃报告，再等日志刷出去最多 2 × 3 秒）。

级别在 `bamboo.toml` 里配，桌面端「设置 → 日志」也能改，改完要重启才生效：

| 键 | 默认值 | 作用 |
|---|---|---|
| `log_level` | `info` | 控制台（终端和 APP 界面）的级别，认 `error` / `warn` / `info` / `debug` / `trace`；别的值回落 `info` 并记警告 |
| `log_file_level` | 空 | `logs/latest.log` 的级别；留空表示和 `log_level` 一样 |
| `log_filter` | 空 | 追加的 `EnvFilter` 指令，按模块细调，例如 `mc_bamboo_game::director_host=trace`；对控制台和文件都生效 |

`RUST_LOG` 环境变量设了就完全盖过这三项。**文件和控制台可以分别设级别，缺省相同（都是
info）**：判死、慢岛、panic 的线索本来就在 WARN / ERROR 级并且另有报告文件，缺省就够用；
`debug` 要在世界线程上多格式化一批行，按「性能优先」不默认打开。排查问题时把
`log_file_level` 设成 `debug`，控制台和 APP 界面仍然清爽，文件里多出：岛的拆分 / 合并、
每批区块交付和收回、提交给 IO 线程的读写批次、存档栅栏落盘。`trace` 再多出每个岛每刻每个
阶段、每次派出和交回、每个区块的交付 / 回执 / 读写完成，量很大，只在短时间排查时用。这些
`debug!` / `trace!` 都用 tracing 的惰性字段，级别关着时只是一次级别判断，不做格式化。

桌面 APP 控制台的筛选栏：服务端实际输出过 DEBUG / TRACE 行时才多出「仅 TRACE」「仅 DEBUG」
「信息及以上」三档；缺省 info 下和原来一样只有「全部 / 警告及以上 / 仅错误」。

### 日志和崩溃报告已知限制

- **崩溃报告里的玩家位置**随移动更新，即使岛正在执行也能读最后一次完整的三维坐标。
  岛编号每 20 刻按已交回的岛刷新，跨岛时编号可能暂时滞后。报告读取成员表只试拿一次锁，
  拿不到会标明不可用。
- **崩溃报告的正文不是官方 `CrashReport` 的分类排版**：文件名照官方，正文是 Bamboo 自己的
  纯文本；`island-dead-*` 是 Bamboo 独有的。同一秒里的第二份报告在时间后面加 `-2` 之类的
  序号（官方会写同一个文件名）。
- **被接住的 panic 也写报告**：岛 tick 线程、区块计算线程的 panic 被 `catch_unwind` 接住，
  钩子照样写一份 `crash-*.txt`；之后在世界线程上 `resume_unwind` 重新抛出不再触发钩子，所以
  一次 panic 只有一份报告。
- **日志行的格式不是官方的 `[HH:mm:ss] [线程/级别]: 消息`**：用 tracing 的缺省格式（本地
  日期时间、级别、模块、消息、字段），桌面 APP 的控制台另有自己的排版。
- **归档序号没有上限**：官方 `DefaultRolloverStrategy` 每天最多留 7 份、再多就删最旧的；
  Bamboo 不删日志。归档日期用旧文件的最后修改时间，官方用文件的创建时间，极少数情况下
  （文件系统保留了旧的创建时间）两者差一天。
- **输出跟不上时丢日志行**：文件排队超过 64 MiB、控制台超过 8 MiB、APP 界面超过 10000 行
  时丢行，丢了几行会在那一路记下；进程被强杀（任务管理器、断电）时还排着队的行来不及写。
- **panic 时 stderr 上没有 Rust 缺省的那段 `thread '...' panicked at ...`**：为了不被卡住的
  控制台卡住，装了文件日志时钩子不调缺省钩子；同样的线程名、位置和消息在控制台和
  `latest.log` 的那条 ERROR 里，backtrace 在崩溃报告里。
- 崩溃报告写在本地。`bug-report-link` 配置的是客户端可见的问题反馈链接，配置阶段作为「报告错误」服务器链接发给客户端，和崩溃报告无关。
- **崩溃报告里的提交号**取自构建时的 HEAD。即使只提交了其他包的改动，下次构建也会刷新。
  源码包等取不到提交信息的环境显示 `unknown`。
- 桌面版默认在创建应用前按服务器目录配置日志，界面和文件分别过滤启动消息。
  如果宿主覆盖了应用目录或系统无法提前定位数据目录，等应用提供路径后再装日志。
  嵌入式使用由宿主决定是否安装订阅者，库不会接管进程的日志设置。

## 存档

打开已有世界时，如果 `level.dat`（或回退使用的 `level.dat_old`）列出的启用包已经找不到，服务器会报告关卡文件和缺失包名并停止打开。恢复该包后可以重试。

已有世界按需读取区块。遇到区块调色板中合法但缺少定义的群系或方块键时，服务器记录区域文件、区块坐标和缺失键，保护该区块，然后按正常流程关服。其他区块照常保存。被保护区块的区块数据、实体、兴趣点和结构引用保持原样。恢复相应定义后可以重新打开世界。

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
`Read` 仍在 IO 线程、世界线程只做记账。改过的区块无论卸载与否都照官方字节码的节奏保存：`MinecraftServer` 每 6000 刻
一次全量（只写改过的），`ChunkMap.saveChunksEagerly` 每刻最多给 20 个改过的区块
拍快照交给 IO 线程，单区块 10 秒（200 刻）冷却；卸载的快照另走一条有上限的匀速队列。
「改过没有」用改动标记：方块和光照用 `ChunkStore` 的版本号，上层内容（容器、物品
组件、命令方块、讲台、方块实体、计划刻、实体、红石记忆）在写路径把区块放进脏集合，
每刻只碰这个集合，开销不随已加载区块数增长。没改过的区块不写盘，下次按超平坦模板
重建。快照是只读的（`BorrowedParts` 从 `&Region` 克隆），复用卸载存盘同一条编码路径，
不改运行态表的顺序、不换版本号，写出的 NBT 与卸载逐字节一致、区块保持加载。关服按官方 `stopServer` 顺序：先存所有在线玩家，
再收回并存所有区块，写 `level.dat` / `data/` / `chunk_tickets.dat`，等 IO 落盘、
`sync_all`，最后释放 `session.lock`。`/save-all [flush]`、`/save-on`、`/save-off`
按官方消息和权限等级 4 实现；`/save-all` 立刻给所有已加载脏区块拍快照交给 IO 线程、
再存玩家 / `level.dat` / `data/`，每次请求排一道自己的不阻塞 IO 栅栏，成功/失败消息
等这道栅栏的回执再发（世界线程从不等待 IO）；`/save-off` 照官方 `noSave` 停掉匀速保存、
每 6000 刻的自动保存和区块卸载，`/save-on` 恢复。写盘失败时区块重新标脏、按连续失败
次数做有上限的退避后由正常保存重试，绝不永久暂停；盒子留到写成功才释放，关服时
把还没写成功的停放盒子全部重新编码提交；到关服磁盘还在失败就 `error!` 列出没存下的
区块，照常退出。每次写盘或刷盘失败都在世界线程 `error!` 记日志（带路径和原因）并计数，
`flush` 失败作为错误报出，不当成功。关服的 `flush` 和计算池排空都有墙钟上限，
超时记错误并继续退出，绝不无限等。IO 线程 panic 或通道断开按设计稿 §14 / R12 当成
致命错误：记日志、走关服流程把还能同步写的 `level.dat` / `data/` 存下来，不挂死。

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
  读到老布局（世界根有 `region/`）当空世界并写日志（Q1/Q2/Q8）。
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
  外置载荷缺失时按官方记录错误并视作区块缺失。普通区块读错会重新生成，读写异常由后台写入
  `debug/chunk-<关卡>-<本地时间>-server.txt`。官方也只保存诊断信息，不复制损坏的区域文件。
  官方 codec 的多阶段往返对拍见 `mc-bamboo-vanilla resume-world`：
  每个能存盘的阶段 × 四种邻居状态组合，逐格比方块、群系、高度图、方块实体、光照和结构，
  带结构 / 不带结构各一组，含三种改坏确认，全部 0 不一致。
- 玩家文件名照官方 `getStringUUID()` 用带连字符 UUID；坏玩家文件另存
  `<uuid>_corrupted_<yyyy-MM-dd_HH-mm-ss>.dat`（按保存时的服务器本地时间）。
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
见[组装复测](docs/profiling.md#43-末尾生成阶段与组装共用一次派发)。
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
[追赶复测](docs/profiling.md#422-混合驱动追赶时借出宿主)。④ 评审后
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
  不再从种子重算 17×17 个区块，也不在岛的 tick 线程上首次构建全进程的结构状态（要塞环等，
  debug 构建十几秒到一分钟）。开服时同步装好世界生成数据，结构状态由后台线程预热
  （官方 `ChunkGeneratorStructureState.ensureStructuresGenerated` 也是交给后台）。和官方有三处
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
  交付、收回仍各有每刻预算（缺省各 64 个区块），详见[无池飞行复测](docs/profiling.md#44-无池飞行复测)。

## 现在能玩什么

各小节提到的限制、已修项目和保留的差异见[逐项核对表](docs/known-limitations.md)。

- 同一维度的玩家可在定位栏看到符合距离和可见条件的其他玩家。发射方的变化随下一次全局快照传给接收方。
- 方块、物品、文本展示实体和交互实体可以用命令生成。坐垫可以放在合适的支撑面上，右键坐下、潜行离开。
- **地图（第一、二期）**：照 26.3 字节码实现 `EmptyMapItem.use`、`MapItem`（`create` / `update` / `inventoryTick` / `useOn` / `onCraftedPostProcess`）、`MapItemSavedData`、`MapIndex` 与 `ClientboundMapItemDataPacket`（Play 客户端包 ID 52）。每个方块状态的 6 位 `MapColor.id`（0..=61）从官方 jar 导出并压缩进 `STATE_FACTS`。空地图右键按玩家所在方块坐标和比例网格对齐中心、经 `MapIndex` 分配递增 `map_id`（首个为 0）、非创造扣 1 个、记 `ITEM_USED` 统计、播 `ui.cartography_table.take_result`（音源 `PLAYERS`）并替换空手或放进背包 / 丢出。存档严格按 26.3 路径与 codec 写入全局 `data/minecraft/maps/last_id.dat` 与 `data/minecraft/maps/<id>.dat`（不是旧版 `idcounts.dat` / `map_<id>.dat`），含 `DataVersion`、GZIP 压缩 NBT、16384 字节 `colors`、`banners` 与 `frames`，接入启动读档与全量 / 自动 / 关服存盘。玩家每刻持有未锁定已填充地图时，主 / 副手槽逐列按 `HoldingPlayer.step` 采样地形坡度亮度、水深亮度、含水非完整支撑顶面方块替换（`getCorrectStateForFluidBlock`）、`MapColor.NONE` 向下跳过、`y <= minY` 兜底基岩与 `scale × scale` 众数（平票取首次出现）；`HoldingPlayer` 合并脏矩形并按 `tick % 5 == 0` 节流发送标记（含越界 `PLAYER_OFF_MAP` / `PLAYER_OFF_LIMITS`）。物品展示框放图前检查 `isTrackedCountOverLimit(256)` 超限返 `FAIL`，并在 `entity_tracking::sync` 中按实体自身 `ServerEntity.tickCount % 10 == 0`（从 0 起算）登记展示框绿标并向维度内玩家发包，移出或破坏展示框时核销标记。制图台接入真实 `MapStore` 预览并执行放大（`SCALE`）、锁定（`LOCK`，保留像素与旗帜并清空展示框标记）与复制（共享同一 `map_id`），在左键 / Shift / 快捷键 / 丢弃 / 创造中键克隆时剥离 `MAP_POST_PROCESSING` 并分配新 `map_id`，且按 `lastSoundTime` 同刻只播一次 `ui.cartography_table.take_result`。**对拍**：`mc-bamboo-vanilla map-oracle java` 用固定种子 `42` 的 8×9 真实生成区块（CARVERS）逐字节比对 `scale=0` 纯地形 16384 像素（含 2260 水像素）、`special0`（含水下置石半砖 / 玻璃 / 虚空基岩 / 水深）16384 像素、`scale=1` 16384 像素、`maps/0.dat` 与 `maps/last_id.dat` 双向官方 codec 往返，以及玩家持图行走（`scale=0` 20 刻、`scale=1` 10 刻增量脏矩形、锁定图 6 刻）每刻发出的 `ClientboundMapItemDataPacket` 精确线字节，全部 0 不一致；7 处对拍层改坏确认（`--break color|save|packet|fluid|banner-toggle|banner-check|map-extend`）均稳定报差异。第二期接上右键旗帜标记：手持已填充地图右键 `#minecraft:banners` 时按官方 `MapItem.useOn` → `MapItemSavedData.toggleBanner` 添加 / 取消标记（`MapBanner` 用 `banner-x,y,z` 作 id，颜色取旗帜底色、名字取方块实体 `CustomName`，锁定图也能切换，越界或追踪超 256 返回 `FAIL`），`MapItem.update` 在每根扫到的列上跑 `checkBanners`，旗帜被破坏 / 换方块 / 改色 / 改名时按官方时机移除标记并置脏；标记读写沿用第一期存档里的 `banners`，同步走 `getUpdatePacket` 与第一期多岛修好的 `Global` / `GlobalPort` 路径。工作台 3×3 `map_extending` 配方按官方 `MapExtendingRecipe.matches` 读地图存档查缩放等级（配方 crate 通过调用方传入的 `MapScaleLookup` 拿到 `scale`，不依赖 `Global`，只判 `scale < 4`，不检查 `locked`），`assemble` 用 `TransmuteRecipe.createWithOriginalComponents` 保留 `CustomName` 等原组件并写入 `MAP_POST_PROCESSING = SCALE`，取出时走 `MapItem.onCraftedPostProcess` 剥离该组件、分配新 `map_id` 并生成 `scaled()` 数据。`map-oracle java` 新增 3 组第二期对拍：带名红色旗帜连续两次右键（11 刻逐包字节、添加 / 取消后的官方 codec 存档 `banners`）、打掉蓝色墙旗帜后 `checkBanners` 的消失刻与 20 刻逐包字节、5 个 `map_extending` 配方用例（匹配 / 预览物品 / 后处理物品 / 新地图 `scale` / 中心 / `locked`）逐字节比对，全部 0 不一致；3 处第二期改坏确认（`--break banner-toggle` 漏名字、`--break banner-check` 漏消失、`--break map-extend` 误拒锁定图）均稳定报差异。**探险地图**：沉船藏宝图箱、两种海底废墟箱和两种废弃营地箱在第一次打开时等待后台查找目标，再按原顺序用战利品随机源填槽；制图师第一次打开交易界面时等待报价，升级后的报价在界面中补发。搜索复用结构定位的顺序和世界生成，已加载起点由主控转到对应岛标脏，未加载起点通过区块 IO 更新存档里的 `starts.<结构>.references`。找到目标时建立群系预览并写 `map_id`、`map_decorations`，玩家持图或展示框同步时从物品组件恢复目标标记。**对拍**：五种容器各比命中与未命中（含槽位和 RNG 尾值）；制图师比命中与未命中的报价、地图组件与翻译键；地图先经存档编解码，再逐字节比 16384 个预览像素与目标标记包。专项对拍向官方世界提供固定结构目标，真实种子上的查找另由游戏测试覆盖。
- **矿车**：按 26.3 缺省的 `OldMinecartBehavior` 实现 10 种铁轨形状、斜坡、过弯、出轨、动力铁轨的加速和制动、实体碰撞推挤，以及普通矿车高速时自动搭载符合条件的非玩家实体。普通矿车可右键上车、潜行下车，方向按键轻推低速矿车并解除未通电动力铁轨的制动。玩家和发射器都能用矿车物品放置实体。运输矿车和漏斗矿车分别有 27 格和 5 格，共用实体容器菜单、战利品表解包和破坏掉落。方块漏斗能向运输船和容器矿车送出物品，也能从中抽取。漏斗矿车可以隔完整方块吸取上方的物品实体。动力矿车投煤加 3600 刻燃料，上限 32000 刻。TNT 矿车可由激活铁轨点燃，也会因高速撞击爆炸。受伤累计超过 40 时破坏，创造模式可直接移除。
  - 激活铁轨会逐出普通矿车乘客、切换漏斗矿车的吸取状态、点燃 TNT 矿车的 80 刻引信，并以 4 刻冷却触发命令方块矿车执行命令。探测铁轨输出 15，每 20 刻重检，比较器优先读取命令方块矿车的 `SuccessCount`，其次读取容器矿车的满度。命令、输出和成功次数可存档，命令和输出会同步。输出捕获和成功计数和方块形态的命令方块共用（`base_command_block.rs`），`Searge` 彩蛋按 Java `equalsIgnoreCase` 比较。刷怪笼矿车复用方块刷怪笼的刷怪逻辑，按矿车的位置刷怪。
  - 船与矿车从放置物品继承自定义名字，存档并同步名字与可见性。运输船、运输矿车和漏斗矿车的菜单使用实体显示名，破坏后掉落的载具物品保留名字。
  - 实体对拍覆盖 12 个矿车逐刻运动、铁轨、容器、TNT 和燃料场景，并比较推牛、载猪、方块漏斗向运输矿车送货、激活铁轨触发命令、刷怪笼矿车刷怪，以及命名运输船和运输矿车的标题、存档、同步与掉落。实验特性 `minecart_improvements` 的 `NewMinecartBehavior` 尚未移植。
  - **命令方块矿车的执行时机**。矿车移动后在激活点执行，排在后面的实体当刻能看到改动。含命令方块矿车的岛在实体阶段使用精确驱动，排给主控的全局命令有与命令方块相同的反馈时差。见[执行顺序和逐刻验证](docs/world-model-design.md#88-命令方块矿车在激活铁轨上执行)。
- **投掷末影之眼与框架装眼推实体**：`EnderEyeItem.use`、`EyeOfEnder` 与 `EndPortalFrameBlock` 装眼的 `Block.pushEntitiesUp` 照 26.3 字节码实现。右键末影之眼先做 `OUTLINE` 轮廓射线（`Fluid.NONE`），瞄着末地传送门框架时直接返回 `PASS` 交给 `useOn`；否则按 `ChunkGenerator.findNearestMapStructure` 在同心环候选区块里定位最近的 `#minecraft:eye_of_ender_located`（`minecraft:stronghold`），关闭结构或找不到要塞时返回 `CONSUME`（不生成、不扣物品、不播音、不记统计、不触发进度）；找到后在 `(player.x, player.getY(0.5), player.z)` 生成 `EyeOfEnder`，调用 `setItem`（空堆回退默认末影之眼、非空取数量 1）与 `signalTo(Vec3.atLowerCornerOf(target))`（水平距离超 12 格时截断至 12 格并抬升 +8 格，否则直飞目标点，并由实体随机源掷 `nextInt(5) > 0` 定 `surviveAfterDeath`），投递 `PROJECTILE_SHOOT` 游戏事件、触发 `minecraft:used_ender_eye` 进度判据（按水平距离平方比 `distance`）、播放 `entity.ender_eye.launch` 音效（音高 `Mth.lerp(level.random.nextFloat(), 0.33F, 0.5F)`；26.3 字节码无 1003 世界事件）、非创造扣 1 个、记 `ITEM_USED` 统计并返回 `SUCCESS_SERVER`。`EyeOfEnder` 每刻按 `updateDeltaMovement` 逐指令更新速度并移动，第 81 刻（`++life > 80`）播放 `entity.ender_eye.death`、移除自身，按 `surviveAfterDeath` 生成 `ItemEntity` 或发 2003 碎裂世界事件；同步 `DATA_ITEM_STACK`（index 8），按官方未设 `noSave()` 正常写入区块实体存档（`"Item"` 键）。装眼 `EnderEyeItem.useOn` 在写入 `HAS_EYE=true` 前执行 `Block.pushEntitiesUp`，把站在空框架新增眼柱碰撞盒上的非旁观者实体与玩家沿 Y 轴推到顶面（`+3/16` 格）并在非创造模式扣 1 个末影之眼。**对拍**：`mob-oracle --only ender_eye --show 2000` 4 个场景（`ender_eye_drop` 86 刻远距离飞行与第 81 刻掉落物品轨迹、`ender_eye_shatter` 86 刻近距离直飞与第 81 刻 2003 碎裂、`ender_eye_frame_push` 11 刻装眼只推起站中央的牛而旁侧对照牛不动、`ender_eye_save` 11 个 NBT 键双向往返），除 12 处已知三角函数表末位差外 0 不一致；3 处改坏确认（`ender_eye_life`、`ender_eye_target`、`ender_eye_push`）均稳定触发对拍失败。第 12 只眼装好后，九格传送门全部写完才从中心格发出 1038 开门声。开启 `global_sound_events` 时各岛玩家都能听到，其他维度的声源在玩家脚下；关闭时按普通世界事件的 64 格范围播放。客户端粒子轨迹由客户端本地渲染，服务端不发粒子包。
- **考古刷子**：`BrushItem.useOn` / `onUseTick` 和 `BrushableBlockEntity` 照 26.3 字节码实现。对着方块右键开始使用（最长 200 刻），每刻用视线射线找方块，射线被实体挡住或没有方块就停；第 5、15、25…刻刷一下：给可见方块取灰尘粒子的世界随机数（`getRenderShape` 是 `INVISIBLE` 的九个类不取）、放刷沙 / 刷沙砾 / 通用刷动声。可疑的沙子和沙砾每下先续 40 刻回退时限、10 刻冷却内不计数；第一下解包考古战利品表（给刷的玩家触发 `player_generates_container_loot`，「考古」进度能拿到），刷数 1 / 3 / 6 时 `dusted` 变 1 / 2 / 3 并把露出的物品和朝向发给客户端，第 10 下在露出的那一面掉出物品（最多 `10 + nextInt(21)` 个、速度清零）、发 3008 世界事件、换回沙子 / 沙砾、扣刷子 1 点耐久。停刷 40 刻后计划刻每 4 刻退 2 下；可疑方块下面空了照样往下掉（不掉落物品）。存档只写 `LootTable` / `LootTableSeed` 或 `item`，`hit_direction` 只读不写，和官方一样。发射器拿刷子只刷犰狳。**对拍**：`machine java` 的刷子场景逐刻比方块状态、3008 事件和掉落物。
- **知识之书**：`KnowledgeBookItem.use`。右键先扣一本（创造模式不扣，不论成败），`recipes` 组件为空、或其中有一个配方找不到就返回失败、一个都不教；全部找到才照 `ServerRecipeBook.addRecipes` 学会（触发 `recipe_unlocked`、发 `recipe_book_add`）、记使用统计并挥手。
- **信标（`minecraft:beacon`）**：照 26.3 字节码实现 `BeaconBlockEntity`、`BeaconBlock`、`BeaconBeamBlock`、`BeaconMenu` 与 `ServerboundSetBeaconPacket`。每刻向上最多扫 10 格更新 `checkingBeamSections`：信标本身起白色段，第一块染色玻璃 / 染色玻璃板按 `DyeColor.getTextureDiffuseColor()` 开启纯色段（不与白色混合），后续不同色按 `ARGB.average` 逐通道求均值，基岩透光、`lightDampening >= 15` 的不透明方块清空光柱段。每 80 刻（`gameTime % 80 == 0`）在光柱非空时用 `updateBase` 检查下方 1–4 层 `#minecraft:beacon_base_blocks`，有层数且光柱非空时向 `AABB(pos).inflate(levels*10+10).expandTowards(0, height, 0)` 内非旁观者玩家施加持续 `(9 + levels*2) * 20` 刻的环境效果（4 层副效果等于主效果时主效果升 II 级；否则 4 层不同副效果另施 I 级）并播 `block.beacon.ambient`；扫达 `WORLD_SURFACE` 切换 `beamSections`，层数由 0 变正播 `block.beacon.activate` 并向 `AABB(x,y,z,x,y-4,z).inflate(10,5,10)` 内非旁观者玩家触发 `minecraft:construct_beacon` 进度，由正变 0 播 `block.beacon.deactivate`（拆除同样播失效音）。右键打开 `BeaconMenu`（37 格含单个 `#minecraft:beacon_payment_items` 付款槽与 3 个数据槽 `levels` / 编码主效果 / 编码副效果），支持 `CustomName` 与 `lock` 锁定检查、记 `INTERACT_WITH_BEACON` 统计；关菜单时未消耗的付款物照官方 `player.drop(item, false)` 扔出；收 `SET_BEACON` 包走 `validateEffects`（生命恢复仅作 4 层副效果、1–3 层副效果须与主效果一致、层数不足拒绝），校验失败或无付款物照官方 `multiplayer.disconnect.generic` 断开连接，合法则扣 1 个付款物、写效果并播 `block.beacon.power_select`。客户端自己跑 `BeaconBlockEntity.tick` 计算光柱，服务端 tick 中不主动发方块实体更新包，仅在 `getUpdateTag`（`saveCustomOnly`）与区块/方块更新时同步。存档读写 `primary_effect` / `secondary_effect`（按 6 种合法效果过滤）/ `Levels`（写入但不读盘）/ `CustomName` / `lock`（空锁不写），接入隐式物品组件、`block_entity_data` 与 `/data`。**对拍**：`machine java` 新增 6 个信标场景（1–4 层建塔、染色玻璃/玻璃板混色与基岩透光与石块挡光恢复、4 层生命恢复副效果与付款校验、4 层 II 级效果与拆塔失效音、2 层范围与时长边界、存档过滤与往返，共 1150 刻逐刻比数据槽/光柱段/音效/玩家效果，0 不一致）；`chunk-content java` 新增 `beacon-full` 双向往返（666 项全过）；3 处生产代码改坏确认（首块玻璃误与白光混合 41 处不一致、效果时长公式偏移 3 处不一致、`validate_effects` 放行生命恢复作主效果 5 处不一致）均稳定触发对拍失败。

- **潮涌核心（`minecraft:conduit`）**：照 26.3 字节码实现 `ConduitBlockEntity.serverTick` 与 `ConduitBlock` 的含水放置 / 建实体：`gameTime % 40 == 0` 先查核心周围 3×3×3（含自身）共 27 格是否全是 `#minecraft:water`（`isWaterAt`），再按官方 42 格坐标表扫 5×5×5 外壳上三个坐标平面的外环，统计 `#minecraft:conduit_effect_block`（海晶石 / 海晶石砖 / 海灯笼 / 暗海晶石）；至少 16 块激活，42 块进入捕猎。形状变化时播 `block.conduit.activate` / `block.conduit.deactivate`，活跃时每 80 刻播 `block.conduit.ambient`，每刻 `gameTime > nextAmbientSoundActivation` 时取世界随机源 `nextInt(40)` 排下一次并播 `block.conduit.ambient.short`；`applyEffects` 半径是整数除法 `blocks / 7 * 16`（16 块 32 格、42 块 96 格），给 `AABB(pos).inflate(radius).expandTowards(0, height, 0)` 内、整格距离平方 `< radius²` 且 `isInWaterOrRain()` 的玩家施加 260 刻 `conduit_power`（I 级、ambient / visible / showIcon 均真）。满框架时 `selectNewTarget` 在 `AABB(pos).inflate(8)` 内用 `Util.getRandom(list, level.random)` 抽一只水里 / 淋雨的 `Enemy`，播 `block.conduit.attack.target` 并用 `damageSources().magic()` 造成 4 点伤害；目标引用按 UUID 检查存活和 8 格距离，变化时 `sendBlockUpdated(pos, state, state, 2)` 让客户端重读 `getUpdateTag`。存档只写 `Target`（`UUIDUtil.CODEC` 的 `int[4]`）；眼睛开合、`activeRotation += 1`、鹦鹉螺粒子和 `getActiveRotation` 的 `-0.0375f` 旋转都是官方 `clientTick` 客户端自算，服务端不逐刻发这些数据。**对拍**：`machine java` 新增 6 个潮涌场景（16 / 42 块框架、水中 / 缺水失效与补回、范围内外玩家效果、满框架每 40 刻攻击一只溺尸、魔法伤害 / 血量 / 音效 / 世界随机源 / `Target` 引用 / 方块更新，`Target` 存档往返，共 455 刻逐刻比对，0 不一致）；4 处改坏确认 `conduit_min_active`（47）、`conduit_duration`（3）、`conduit_attack`（3）、`conduit_target`（1）均稳定报不一致。**已知限制**：客户端的鹦鹉螺粒子不建模；服务端只在本岛按 UUID 解析潮涌核心的已有目标，并在本岛结算伤害。已有目标必须距核心严格小于 8 格。同维度拆岛时已加载区块至少相距 33 格，双方都清除目标，下一次脉冲才重新选取。若目标转到另一维度的同坐标附近，官方还能按 UUID 找到并攻击，Bamboo 不跨维度同步结算，因而会失去目标。
- **钓鱼**：`FishingRodItem.use` 与 `FishingHook` 实体照 26.3 字节码实现。无浮漂时抛出（按眼高偏移、3× `triangle(0.5, 0.0103365)` 初速度与朝向，播放 `entity.fishing_bobber.throw`、记 `ITEM_USED` 统计，读取 `lure` 附魔每级减 100 刻与 `luck_of_the_sea` 每级加 1 幸运）；有浮漂时收竿（`retrieve` 扣耐久：咬钩 1、钩住实体 5、触地覆盖为 2，播放 `entity.fishing_bobber.retrieve`）。玩家保存 `fishing` 引用，换手不再持有钓竿、距离超 32 格、死亡 / 旁观或离服时按 `shouldStopFishing` 自动移除浮漂。`FishingHook` 具备三态状态机（`FLYING` / `HOOKED_IN_ENTITY` / `BOBBING`）、重力（`0.03F`）、浮力与阻尼、实体 / 方块 / 世界边界反弹碰撞、落地 1200 刻消失、钩住实体跟随与拉拽（`pullEntity`：生物与掉落物在服务端叠加速度，玩家广播 31 号实体事件），同步 `DATA_HOOKED_ENTITY`（index 8）与 `DATA_BITING`（index 9，触发 `onSyncedDataUpdated` 下沉初速），`AddEntity` 的 `data` 传主人实体 ID；照 `noSave()` 不写入 Anvil 区块存档。咬钩计时（`catchingFish`）每刻用 `uuid.lsb ^ gameTime` 重设 `synchronizedRandom`，涵盖 `timeUntilLured` / `timeUntilHooked` / `nibble`、下雨（25% 加速）与遮天（50% 减速）、服务端 `BUBBLE` / `FISHING` / `SPLASH` 粒子包与溅水音效，以及 5×4×5（`dy = -1..=2`）`calculateOpenWater` 露天判定。收竿按 `minecraft:gameplay/fishing` 战利品表求值（照 26.3 字节码传 `ORIGIN`、`TOOL`、`THIS_ENTITY` 与幸运值，不传钓者参数），露天钓鱼可出宝藏、非露天不出宝藏；渔获按官方速度公式朝玩家飞出，经验球生成于 `(owner.x, owner.y + 0.5, owner.z + 0.5)` 且经验值为 `hook.random.nextInt(6) + 1`；属 `#minecraft:fishes` 的渔获记 `FISH_CAUGHT` 统计，并触发 `minecraft:fishing_rod_hooked` 进度判据。**对拍**：`mob-oracle --only fishing --show 2000` 5 个逐刻场景（抛竿飞行落水 41 刻、完整咬钩收竿 146 刻、钩牛拉拽 9 刻含实体事件 31 与 5 点耐久、露天出宝藏 125 刻 + 30 次抽样、非露天 0 宝藏 125 刻 + 30 次抽样，共 446 刻逐刻比坐标/速度/朝向/状态/同步数据/计时器/粒子包/随机源与结算，除 12 处已知三角函数表末位差外 0 不一致）；3 处生产代码改坏确认（`fishing_gravity`、`fishing_open_water`、`fishing_pull`）均稳定触发对拍失败。结算的幸运值是 `luck_of_the_sea` 加上玩家的 `luck` 属性（幸运 / 霉运效果会改它）；抛竿 / 收竿照 `ItemStack.causeUseVibration` 发 `ITEM_INTERACT_START` / `ITEM_INTERACT_FINISH`，受 `use_effects.interact_vibrations` 控制，幽匿感测体能收到。浮漂按官方 `noSave()` 不持久化到存档。
- **盔甲架（`minecraft:armor_stand`）**：官方 `ArmorStand` 是 `LivingEntity` 一支、没有 AI，Bamboo 复用 `Mob` 结构并用 `noAi` 关掉 AI。普通 / 小型 / 标记三种尺寸由 `DATA_CLIENT_FLAGS`（index 15，BYTE）和 6 个姿势（index 16..21，ROTATIONS）同步；存档写 `Invisible` / `Small` / `ShowArms` / `NoBasePlate` / `Marker` / `Pose` / `DisabledSlots` 和装备。`ArmorStandItem.useOn` 按玩家朝向取整到 45°、查方块与实体碰撞、应用物品的 `entity_data` 组件、发放置音效与 `ENTITY_PLACE`；落点 y 由 `EntityType.create(..., SPAWN_ITEM_USE, true, true)` 的 `getYOffset` 决定（碰撞检查 AABB 用 `Vec3.atBottomCenterOf(clickedPos)`，`shouldOffsetYMore` 恒真）：点顶面、放置格下方有支撑时 `yOffset = 0`，盔甲架站在方块顶；点侧面或悬空时 `yOffset = -1`，低一格。`level.getEntities(null, aabb)` 把玩家也算进去，玩家占着放置格时放置失败。右键 `interactAt` 按点击高度或物品的 `equippable` 槽位穿戴 / 取下 / 交换装备，遵守 `DisabledSlots` 的取 / 放 / 总锁定位和标记 / 无手臂限制，创造模式只复制一个。`hurtServer` 走两段式：5 刻内第二下才破坏，创造一下移除，火 / 爆炸 / 箭各有特殊分支，破坏掉带 `CustomName` 组件的盔甲架物品和全部装备，播放破坏音效与带橡木木板状态参数的 `BLOCK` 粒子；标记或 `NoGravity` 的盔甲架没有物理、不掉落，`isPushable` 恒假。命令 `/summon armor_stand` 带 NBT 走通用读档路径。`hurtServer` 还照字节码接了 `Player.mayBuild`、`mobGriefing` 关闭且来源是 `Mob`、旁观者与命名牌的交互门控；存档照父类链只写到 `LivingEntity`（`Brain` 由 `LivingEntity` 无条件写，保留），不写 `Mob` / `AgeableMob` 层的 `CanPickUpLoot` / `NoAI` / `Age` / `InLove` 等键，战利品表用空的 `minecraft:entities/armor_stand`。发射器按 `EquipmentDispenseItemBehavior` 给前方盔甲架穿戴装备（`ArmorStand.canUseSlot` 排除 BODY / SADDLE 与 `DisabledSlots` 锁定的槽）；按 `DispenseItemBehavior$1` 在正前方一格生成盔甲架（`EntityType.create` 取一次 `level.random`，链上依次 `setYRot(Direction.toYRot())`、`applyComponentsFromItemStack` 的 `CUSTOM_NAME`、`TypedEntityData.loadInto` 的 `ENTITY_DATA`——后者是 `saveWithoutId` → `merge` → `load`，保留前两步的状态；扣一个，外层发 1000 / 2000），`oracle java` 有 3 个固定发射器题真比较余量、事件与世界随机源（0 差异），方块对拍里盔甲架的发射器排除已去掉。命名牌按 `NameTagItem.interactLivingEntity` 给盔甲架命名（有 `CUSTOM_NAME` 组件时写 `CustomName`、生存模式消耗一个；盔甲架是 `LivingEntity` 非 `Mob`，官方不设 `PersistenceRequired`）。**对拍**：`mob-oracle --only armor_stand --show 2000` 共 5 个场景（4 个逐刻：放置后掉落到石头地面、带点击高度穿戴 / 取下装备、两下打碎比掉落物与装备、被箭射；1 个存档往返：整棵 NBT 逐键比 `Pose` / `DisabledSlots` / `Invisible` / 标志 / 装备），逐刻比位置 / 速度 / 着地、八个装备槽与玩家手持、`lastHit` / 血量 / 掉落物，0 场景差异；5 处改坏确认 `armor_stand_no_physics` / `all_pose` / `no_break` / `arrow_damage` / `wrong_slot` 分别在对应场景报不一致（基线只有 12 处三角函数表末位差）。对拍还查出并修了两处生产 bug：全缺省的 `Pose` 应写成空复合标签（`ArmorStandPose.CODEC` 省略等于缺省值的字段），以及 `MobType::ArmorStand` 缺属性分支、曾落到马科缺省的 53 点血（官方 `createLivingAttributes()` 是 20 点血、台阶高度 0）。盔甲架自身不受普通推挤，`pushEntities` 单独推与自身碰撞盒相交且三维距离平方不超过 0.2 的可骑乘矿车。近车、远车、运输矿车均有逐刻对拍。方块用例比较发射器打出的刷怪蛋，玩家手持刷怪蛋和盔甲架的放置另外用真实玩家场景核对。

- **画、物品展示框和荧光物品展示框**：`Painting`、`ItemFrame` 与 `GlowItemFrame` 照 26.3 字节码接上 `BlockAttachedEntity` / `HangingEntity` 公共逻辑：精确碰撞箱计算（`calculateBoundingBox`、偶数宽高偏移与贴附角点）、`survives()` 存活与共存判定（每 100 刻后即第 101 刻检查背后支撑方块与同格冲突，画不支持任意朝向重叠，展示框允许不同朝向共存且支持 6 向及水平二极管支撑）、受击 / 箭矢 / TNT 与生物爆炸破坏（水中爆炸与 `mobGriefing=false` 免疫，掉落物按 `facing * 0.15F` 偏移并继承 `CustomName`）以及全套同步（`AddEntity` 发贴附方块角点与 3D 朝向 `data`、`HangingDirection`(8) / `PaintingVariant`(9，写 `id + 1`) / `ItemFrameItem`(9) / `ItemFrameRotation`(10) / 隐身标志 `0x20`，展示框每 10 刻先冲脏元数据、全默认元数据跳过配对 `SetEntityData`）。画右键放置走 `HangingEntityItem.useOn` → `Painting.create`，按墙面空间从 `#minecraft:painting_variant/placeable`（47 种）筛出存活的最大面积候选并用实体随机源随机抽取一张，也支持物品组件 `painting_variant` 指定变体。展示框支持空框放入物品（生存扣 1 个）、8 档旋转、隔实心红石导体向比较器输出模拟信号（`0` 或 `rotation % 8 + 1`，多框同向返空，比较器读数接入红石缓存 `ReadMethod::ItemFrameSignal` 守卫）、左键两步破坏（第一下打掉框内物品并刷新比较器、第二下打掉框本体）、`Fixed` / `Invisible` 与 `ItemDropChance`，以及带 `map_id` 组件物品的 1×1 包围盒扩展；荧光物品展示框照字节码覆写 5 种 `entity.glow_item_frame.*` 音效与掉落物品（发光为纯客户端全亮渲染，服务端不发光源与描边标志）。存档 NBT 按官方大小写区分：画写 `block_pos`、`facing`（2D 字节）与 `variant`；展示框写 `block_pos`、`Facing`（大写 F，3D 字节）、`Item`、`ItemRotation`、`ItemDropChance`、`Invisible` 与 `Fixed`。**对拍**：`mob-oracle --only hanging` 4 个逐刻场景（375 刻：4×4 墙与 2×1 窄墙放画并拆墙第 101 刻掉落、展示框放物品/旋转三下驱动真实隔墙比较器 1→2→3→4→0 及两步破坏、顶面荧光展示框五种音效与 `Fixed`/`Invisible` 免疫，逐刻比状态/变体/精确坐标与包围盒/比较器/掉落物/音效/网络包字节，除 12 处已知三角函数表末位差外 0 不一致）；`chunk-content java` 5 例存档双向往返全过（661 项全过）；3 处生产代码改坏确认（`CHECK_INTERVAL` 改为 99、展示框 `analog_output` 去掉 `+ 1`、展示框 NBT `Facing` 改小写 `facing`）均稳定触发对拍失败。展示框内的地图已接入 `MapItemSavedData`（支持放图 256 追踪上限检查、展示框绿标登记与移除，以及按 `ServerEntity.tickCount % 10 == 0` 发 `ClientboundMapItemDataPacket`）；画和两种展示框都可用 `/summon` 创建。三个 `hanging_summon_` 场景各比 113 刻，含配对包、贴附位置和包围盒；缺少支撑的普通展示框在第 101 刻掉落。
- **试炼刷怪笼**：试炼密室的 `minecraft:trial_spawner` 方块实体逐刻跑六态状态机（非激活 → 等玩家 → 激活 → 等弹奖励 → 弹奖励 → 冷却），按附近玩家人数决定刷怪总数和同时存在数，找玩家（整块坐标距离 + `getVisualShape` 视线）、带 `trial_spawner` 装备表刷怪、弹出战利品表奖励、不祥（`BAD_OMEN` → `TRIAL_OMEN`）切换、丢弃已记录生物和 `spawner_blocks_work` 门控都已接上；存档键（`normal_config` / `ominous_config` / `registered_players` / `current_mobs` / `cooldown_ends_at` / `next_mob_spawns_at` / `total_mobs_spawned` / `spawn_data` / `ejecting_loot_table`）经 `chunk-content java` 逐键逐值对拍，内联配置和普通、不祥配置的注册表引用都有覆盖。读取试炼密室模板和存档时解析 28 个内置条目，保存时保留引用，缺失引用只让对应配置回到默认值。刷怪做了 `noCollision`、视线和 `Mob.checkSpawnObstruction`；`checkSpawnRules` 对 `TRIAL_SPAWNER` 恒真（`isSpawner` 短路）、`custom_spawn_rules` 试炼密室不带，都跳过。普通刷怪笼合进主线后，`SpawnData` / `SpawnReason::Spawner` / 阻挡检查统一成一份，普通刷怪笼 `mob-oracle --only spawner` 的 0 差异保持不变。**对拍**：`mob-oracle --only trial_spawner --show 2000` 的逐刻场景（含同刻双笼共享不祥之兆、试炼密室旋风人引用、缺失引用、从非激活状态起步、空候选、玩家和鱼钩展示、创造与旁观、不祥、多人、带乘客的生物和船）。逐刻比展示用的下一份生成数据、状态机、试炼之兆转换次数和时长、`registered_players` / `current_mobs`、冷却计时、刷出的怪、弹出的奖励、3011/3012/3013/3014 世界事件和世界随机源，0 场景差异。6 处改坏确认 `trial_spawner_far_player` / `wrong_entity` / `long_cooldown` / `no_kill` / `missing_registry` / `double_omen` 都报差异。**不祥物品生成器与风弹**：不祥试炼刷怪笼在 ACTIVE 里按 `ticks_between_item_spawners`（缺省 160 刻）调 `TrialSpawnerStateData.getDispensingItems`（`lowResolutionPosition(level, pos)` 做种子的战利品表求值 + `level.random` 加权抽一件），从 `detectedPlayers` 与 `currentMobs` 里按 `nextBoolean()` 二选一、随机挑一个实体，按 `bbHeight + 2 + nextInt(4)` 抬到上方、VISUAL 视线回退一格且那一格碰撞形状为空，生成 `OminousItemSpawner` 并放 `TRIAL_SPAWNER_SPAWN_ITEM_BEGIN` 音（音高取两次 `level.random.nextFloat()`）。生成器自己用 `level.random.nextIntBetweenInclusive(60, 120)` 定到点刻数，`DATA_ITEM`（ITEM_STACK，index 8）同步，存档写 `item` / `spawn_item_after_ticks`；到点前 36 刻放预警音，到点掉一件 `ItemEntity` 或朝 DOWN 按各自 `DispenseConfig` 射出投射物（风弹 1051、火焰弹 1018 覆盖事件），发 3021 号世界事件和 `ENTITY_PLACE` 游戏事件后消失。`WindCharge` / `BreezeWindCharge` 共用一个投射物结构，飞行照 `AbstractHurtingProjectile.tick`（惯性 1、加速度 0、`rotateTowardsMovement(0.2)`），命中走统一的 `explosion.rs`：`ExplosionInteraction.TRIGGER` 的 `SimpleExplosionDamageCalculator` 不伤实体、不掉落不破坏方块，但按标签 `blocks_wind_charge_explosions` 给基岩 / 屏障 3600000.0 抗性、开门 / 按钮 / 拉杆 / 活板门，并按曝光度 × `1.22f`（旋风人风弹 1.0）击退生物和玩家（发 `ClientboundExplodePacket`）。玩家右键风弹按 `WindChargeItem.use` 在眼睛高度生成、力度 1.5 / 散布 1 射出，放 `WIND_CHARGE_THROW` 音、记统计、非创造扣一个并挂 `use_cooldown`；`minecraft:wind_charge` 伤害类型、存档 `Owner` / `LeftOwner` / `HasBeenShot` / `acceleration_power` 和跟踪同步都接上。**对拍**：`mob-oracle --only ominous_item_spawner --show 2000` 2 个逐刻场景（普通物品 / 空堆，81 刻，逐刻比 `tickCount`、`DATA_ITEM`、3021 事件、掉出物品的位置和世界随机源，0 场景差异；`--break-self-test ominous_item_spawner` 把到点刻数 +1 会报差异）；`mob-oracle --only wind_charge --show 2000` 2 个逐刻场景（打方块 / 打牛，13 刻，逐刻比位置、速度、朝向、消失、牛的血量、世界随机源和最终方块，0 场景差异；`--break-self-test wind_charge` 改位置一位会报差异）；存档往返单测覆盖两种风弹的 `Rotation` / `Owner` / `acceleration_power`。`wind_charge_mob` 逐刻比较风弹命中牛时的三轴速度，包括直接命中产生的击退和爆炸冲量。不祥生成器射火焰弹 / 风弹前照 `asProjectile` 用世界随机源取三个 `triangle`，火焰弹射出小火球、附魔之瓶射出附魔之瓶（见「投掷药水、附魔之瓶和区域效果云」）；试炼怪使用装备表时会比较候选装备，并掉出需要替换的旧装备；同刻多个试炼笼共享玩家待结算的不祥效果转换。`getOrCreateDisplayEntity` 在服务端按实体类型判断能否生成展示实体，非激活状态首次运行时按生成数据选择并缓存，客户端自行绘制旋转动画。
- **宝库（`minecraft:vault`）**：活的方块实体逐刻跑四态状态机（INACTIVE → ACTIVE → UNLOCKING → EJECTING，由 `VaultBlockEntity.Server.tick` 的 `stateUpdatingResumesAt` 门控），用试炼钥匙右键开启、按 `chests/trial_chambers/reward` 战利品表弹奖励、每个玩家只能领一次（`rewarded_players` 存档）、`VaultSharedData` 显示物品每 20 刻轮换、状态转移发 3015/3016/3017 世界事件和开合 / 插入 / 弹出 / 拒绝声音。游戏层负责玩家探测、奖励和展示表抽取。插钥匙按本次交互的手和配置数量扣除，创造模式保留物品。存档 `config` / `shared_data` / `server_data` 与官方 codec 逐值一致（`chunk-content java` 覆盖）。**对拍**：`mob-oracle --only vault --show 2000` 的 3 个场景共 723 刻，覆盖默认主手开锁、生存与创造副手开锁（3 把钥匙、消耗量 2、独立的 `reward_common` 展示表）。两侧各自算战利品表，逐刻比双手、方块状态、`ServerData` / `SharedData`、世界事件、声音（含来源和坐标）、弹出的物品和世界随机源，0 场景差异。`vault_far_player` / `vault_no_unlock` / `vault_wrong_key` / `vault_clock_skew` / `vault_display` / `vault_consume_creative` 六处改坏均能检出。
- **攻击目标（本期接入）**：僵尸 / 溺尸 / 掠夺者 / 卫道士 / 劫掠兽 / 唤魔者 / 幻术师的村民目标（`AbstractVillager`）、僵尸 / 溺尸 / 蜘蛛 / 史莱姆 / 掠夺者的铁傀儡目标、溺尸的美西螈目标、僵尸 / 溺尸 / 狐狸 / 豹猫 / 猫的陆地幼年海龟目标（`Turtle.BABY_ON_LAND_SELECTOR`）和狐狸的成群鱼目标（`AbstractSchoolingFish`：鳕鱼 / 鲑鱼 / 热带鱼，不含河豚）都接上了 `nearest_mob_target` 搜索；`mustSee` 按每条官方目标单独给值（卫道士和劫掠兽追村民时为真，其余村民目标和狐狸猎物为假），命中后的近战、弩、箭伤害 / 击退 / 死亡复用已有链路。`mob-oracle --only attack_target` 15 个逐刻场景比目标选择、位移、受害者血量和死亡，0 不一致：野狼找陆地幼年海龟（`NonTameRandomTargetGoal`）、野狼对泡水幼年海龟不设目标、蜘蛛遇 `IDLE` 犰狳会躲 / 遇缩成球（`SCARED`）犰狳不躲、北极熊找狐狸（含隔着壕沟够不着、两边照样设目标且寻路卡住）、羊驼找狼。`--break-self-test villager_target_none` / `must_see_inverted` / `avoid_inverted`（躲避条件取反）/ `reject_unreachable`（强制拒绝够不着的目标）/ `wolf_turtle_no_land_gate`（去掉 `!isInWater`）五处改坏确认都会报不一致。村民目标照官方 `AbstractVillager` 同时匹配村民和流浪商人，劫掠兽排除幼年村民。`attack_target_trader_` 逐刻核对七种攻击者选中商人后能否持续追踪；僵尸杀死村民的转化已经接上（困难必定、普通 50% 先掷攻击者的 `nextBoolean`，简单不转也不抽，见「僵尸村民」一节）；溺尸的三叉戟远程命中同样走这条路径（`DrownedTridentAttackGoal` 已能真的投掷，见「溺尸」一节）；村民大脑 / 职业 / 交易和袭击系统已建模，袭击者会穿过村庄、拾取队长旗帜、庆祝和寻路到袭击；野狼的幼年海龟目标（`NonTameRandomTargetGoal`，复用 `Turtle.BABY_ON_LAND_SELECTOR`）和蜘蛛躲犰狳（`AvoidEntityGoal(Armadillo, 6.0F, 1.0D, 1.2D, !isScared())`，按字节码只躲 `IDLE` 状态的犰狳）也接上了。照 26.3 字节码，北极熊的狐狸目标、羊驼的狼目标构造里带的 `mustReach=true` 是不参与 `NearestAttackableTargetGoal` 选目标的**死字段**：`findTarget` 走 `TargetingConditions.test` → `LivingEntity.canAttack(LivingEntity)`（1 参），`canContinueToUse` 同样用 1 参 `Mob.canAttack(LivingEntity)`，都不经过唯一读 `mustReach`、进而调 `canReach` 的 2 参 `TargetGoal.canAttack(LivingEntity, TargetingConditions)`（后者只被 `HurtByTargetGoal` / `OwnerHurtBy` / `OwnerHurtTarget` / `Fox.DefendTrusted` / `TraderLlama.Defend` / `Vex.CopyOwnerTarget` 调用，且这些目标构造时全是 `mustReach=false`）。所以 `canReach` 从不被调用、不产生寻路调用，够不着的狐狸 / 狼照样被设为目标、寻路卡住；Bamboo 不实现 `canReach`（写成死代码没有意义），`docs/mob-entity-design.md` §4.1.1 的寻路调用点表里也不补对应行。
- **进度系统（第一期）**：全服共享只读进度树（1866 个官方 26.3 定义、4045 个判据、126 个显示节点），按官方 `TreeNodePosition` 排显示坐标。玩家的判据完成情况、完成时间、监听表和可见性跟着玩家走，存到官方路径 `<世界>/players/advancements/<uuid>.json`（`DataVersion 5023`、本地时区时间串），登录读、存盘 / 退出写。进服发首包 `update_advancements`，之后发增量；`select_advancements_tab` 和客户端的 `seen_advancements` 已接。`/advancement grant|revoke <目标> only|from|through|until|everything [进度] [判据]`，经验与配方奖励、受 `minecraft:show_advancement_messages` 控制的 `chat.type.advancement.task/goal/challenge` 公告都照官方。`tick` 每刻触发、`location` 每 20 刻触发（以 26.3 字节码为准），58 种都可解析，56 种列入 `CONNECTED_TRIGGERS`（另两种 `voluntary_exile` 没有官方判据用、`impossible` 永不触发），容器战利品含考古刷子第一下刷开可疑方块（58 种全表见文档）。`mc-bamboo-vanilla advancement-oracle java` 用三个独立 JVM 的默认身份哈希顺序逐项对拍定义、坐标和单条包字节（126 个显示节点全部逐位一致），四处改坏确认；另有 `advancement-command-oracle`（官方假世界跑整条命令）、`advancement-trigger-oracle`（真实触发器实例判定）。设计和完整已知差异见 `docs/advancements.md`；配方书的服务器端状态和存档见「小命令」一段，配方书的网络包见「配方书」一段。

- `/summon minecraft:skeleton` 和骷髅刷怪蛋生成会射箭的骷髅；带 NBT 召唤时和官方一样不执行默认装备生成，无弓时走近战。骷髅复用敌对生物的难度、日晒、装备和战利品流程。普通箭可命中实体或插地，支撑方块失去碰撞后掉落；可拾取的箭按库存、模式和震颤时间判定，普通骷髅的箭不可拾取。箭的运动和插地状态会同步，已建模实体字段写入 Anvil 实体存档。火矢扫过水面会按 `WaterFluid.entityInside` 熄火并播放一次 `entity.generic.extinguish_fire`；穿透箭命中后会在同一刻沿剩余线段重新取候选和方块效果。
- **流浪者和沼骸**：`/summon minecraft:stray` / `minecraft:bogged` 和各自的刷怪蛋；复用骷髅的目标、装备生成、日晒、战利品（`entities/stray` / `entities/bogged`，含玩家击杀才掉的药水箭）和存档。流浪者的箭带 600 刻缓慢，沼骸生命 16、射击间隔 70 刻（困难 50 刻）、箭带 100 刻中毒；效果写在箭的 `potion_contents` 自定义效果里，箭的颜色随之同步。沼骸可用剪刀剪下蘑菇（`shearing/bogged`，每堆在身高处掉落，`sheared` 存盘并同步）。骷髅在细雪中的受冻计数达到 140 时开始发抖，倒计时从 300 减到 -1 时变成流浪者，中途离开细雪会中断转化。`FreezingTime` 和 `StrayConversionTime` 随实体存盘。转化按 `ConversionType.SINGLE` 保留装备和掉落几率、效果、名字、标签、队伍、睡觉位置和已连接的拴绳，尝试重新挂接首名乘客和原载具。新实体继承着火显示标志，剩余燃烧时间仍为新实体的初始值。非静音时播放 1048 号世界事件。骷髅和流浪者不会被冻（`canFreeze`），穿 `#freeze_immune_wearables` 的生物也不会。两者都接进了自然刷怪（流浪者要求看得见天、可在细雪里生成）。敌对生物找目标时照官方跳过无敌（创造模式）玩家。流浪者 / 沼骸的自然刷怪规则已用 `mob-oracle --only stray_spawn`（找天正例 90 只、无天 / 和平 0 只）和 `--only bogged_spawn`（正例 48 只、和平 0 只）端到端对拍 0 不一致，其中 `stray_powder_` 按高度判断能否看见天，连续三格细雪、雪列中断和顶部遮挡分别生成 50、0、0 只；沼骸被玩家或发射器剪蘑菇时发 `SHEAR` 游戏事件；骷髅一支会躲狼，副手弹药见「箭和骷髅」。骷髅一支「看不见目标 60 刻后放弃」的计数以前每刻多加一次（约 30 刻就放弃），已照官方改回只在 `canContinueToUse` 里计数。拾取地上物品见「怪物捡装备」。
- **史莱姆**：`/summon minecraft:slime`（`Size` 是大小减一）和刷怪蛋。大小决定尺寸（0.52 × 大小）、生命上限（大小的平方）、移速（0.2 + 0.1 × 大小）、攻击力和经验（都等于大小）。用自己的移动控制一跳一跳地走：每跳之间等 `10 + nextInt(20)` 刻（追击时除以 3），没有目标时每 40–100 刻随机换个方向，在液体里上浮；不寻路。目标是 16 格内看得见、高度差不超过 4 格的玩家，以及铁傀儡（两者现在都能被打）。大小大于 1 的史莱姆碰到玩家就按近战范围和视线打一下（`AbstractCubeMob.playerTouch`），被铁傀儡推到时同样打铁傀儡（`AbstractCubeMob.push(IronGolem)` → `dealDamage`，单元测试覆盖），打中才放攻击音效。死后被移除时分裂成 `2 + nextInt(3)` 只小一号的（照 `ConversionType.SPLIT_ON_DEATH` 搬效果、名字、标签等），玩家击杀时最小的一号掉 0–2 个粘液球（`entities/slime` 的 `type_specific/cube_mob` 谓词读大小）。`slime_loot` 逐刻比三种数量和大小 2、4 不掉粘液球的对照。自然生成照 `Slime.checkSlimeSpawnRules`：史莱姆区块（`WorldgenRandom.seedSlimeChunk`，读世界种子）里 y < 40 的 1/10，和 `#allows_surface_slime_spawns` 群系 y 在 (50, 70) 之间、按月相（满月 0.5 到新月 0）和亮度的地表生成；生成盒按 `spawnDimensionsScale` 放大 4 倍，生成时的大小 1 / 2 / 4 按 `setSpawnSize` 抽。存盘 `Size`、`wasOnGround` 和 `AgeableMob` 的三个键。同步大小（实体数据 index 18）。`setSize` 照官方 `getAttribute(...).setBaseValue` 懒创建血量上限、移速、攻击力三个属性实例：存档的 `attributes` 写这三条，可同步的血量上限和移速随配对发出（`entity-oracle` 的 `slime_size` / `slime_size_default` 比配对包、第一次 `sendChanges` 和存档）。已知限制：落地 / 跳跃的挤压动画只在客户端，服务端只保住随机取数和音效；脚步声照 `Entity.playStepSound` 使用传入的方块状态；分裂只跑官方的 `convertCommon`：不搬乘客 / 载具 / 拴绳 / 队伍；`/data` 改水里史莱姆的大小时照 `onSyncedDataUpdated` 用原实体的随机源掷 1/20，命中时放溅水声并以该实体为来源发 `SPLASH` 游戏事件，粒子由客户端生成。岩浆怪和史莱姆共用这一套，见下一条。
- **岩浆怪**：`/summon minecraft:magma_cube` 和刷怪蛋。官方 `MagmaCube` 直接继承 `AbstractCubeMob`，Bamboo 和史莱姆共用 `slime.rs`（`MobType::is_cube_mob` / `is_slime_like`），只换它自己的那几处：`setSize` 之后攻击力 = 大小、护甲 = 3 × 传进 `setSize` 的大小（夹到 1–127 之前，负数的大小护甲基础值为负、取值夹成 0；读档的 `Size + 1` 按 Java `int` 溢出），护甲实例和史莱姆那三个一样写进存档、随配对发出（`entity-oracle` 的 `magma_cube_size` / `_negative_size` / `_oversized` / `_wrapped_size`），`getAttackDamage` 再加 2；跳跃间隔是史莱姆的 4 倍（`getJumpDelay * 4`），起跳竖直速度加 `大小 × 0.1`；岩浆里 `jumpInLiquid` 直接把竖直速度设成 `0.22 + 0.05 × 大小`，能从岩浆池底跳上来；最小一号也碰人就打（`canDealDamage` 是 `isEffectiveAi`）；`isOnFire` 恒假、`getLightLevelDependentMagicValue` 恒 1。防火（`EntityType.fireImmune`）做成了通用的 `MobType::fire_immune`：着火当场熄灭、不被岩浆 / 火 / 岩浆块伤，`isInvulnerableTo` 挡 `#is_fire`；岩浆块的 `isValidSpawn` 按官方 15 种防火实体类型放行（顺手修了恼鬼和凋灵原先会着火的问题）。分裂、`entities/magma_cube` 掉落（岩浆膏；被青蛙吃掉时按青蛙品种掉蛙明灯，品种随伤害来源带过去）、大 / 小两套音效、粒子取数都照官方。史莱姆和岩浆怪的 `canBeABaby` 为假，存档不再写 `AgeableMob` 的三个 `Age` 键（原来史莱姆多写了）。在 `#non_controlling_rider` 里。刷怪规则 `checkMagmaCubeSpawnRules`（只看非和平）和 `SpawnPlacements` 登记写成纯函数（`nether_spawn.rs`）。对拍：`mob-oracle --only magma_cube` 十二个逐刻场景（三种大小各自乱跳 / 追玩家，分裂 2 / 4，岩浆池底起跳，着火，踩岩浆块，被玩家连杀的掉落）加 `frog_tongue_magma_*` 两题，0 不一致；`entity-oracle` 两题存档往返（小号、大号带 `wasOnGround`）0 不一致；`loot-oracle --entity-table magma_cube` 4000 例 0 不一致。改坏确认（直接改生产代码）：跳跃间隔 ×4 改成 ×3，十二个岩浆怪场景全报不一致（1928 条）；岩浆里起跳 0.22 改成 0.21，`magma_cube_lava` 200 刻全报不一致。
- **凋灵骷髅**：`/summon minecraft:wither_skeleton` 和刷怪蛋，骷髅一支（`MobType::is_skeleton`）。0.7 × 2.4、眼高 2.1，岩浆寻路代价 8；`finalizeSpawn` 主手石剑、不给盔甲和附魔、攻击力 4；近战打中给目标挂 200 刻凋零（来源是自己），自己免疫凋零、防火、`#wither_skeleton_immune_to`；目标表在骷髅那张前面多一条 `(3, NearestAttackableTargetGoal<AbstractPiglin>)`（匹配猪灵和猪灵蛮兵）；拿弓时射出的箭点燃 100 秒，不拿 `#wither_skeleton_disliked_weapons`。掉落 `entities/wither_skeleton`（玩家击杀 2.5% 头颅，抢夺加成）。凋灵骷髅头的两条来路都有了：表里的那 2.5%，以及**闪电苦力怕**炸死生物时按 `charged_creeper/root` 掉头（`Creeper.killedEntity`，每只苦力怕只掉一个，僵尸 / 骷髅 / 苦力怕 / 凋灵骷髅都适用），拿到三个头就能接上已有的凋灵召唤。顺手修了几处骷髅通用问题：死亡掉下装备后当场 `reassessWeaponGoal`（停掉还在跑的近战 / 弓目标）、狼按 `AbstractSkeleton` 打所有骷髅、箭的着火同步位从第一次 `baseTick` 才写（配对那一刻不再提前着火）。刷怪规则是 `Monster.checkMonsterSpawnRules`，光照按维度的 `MonsterSettings`（`nether_spawn::MonsterSpawnLight` 有主世界 / 下界 / 末地三份常数）。对拍：`mob-oracle --only wither_skeleton` 七题（普通 / 困难追玩家并比凋零效果包、闲逛、晒太阳不着火、40 只连杀的掉落、闪电苦力怕炸出一个头）和 `wither_skeleton_bow_normal` 弓箭题，0 不一致；`entity-oracle` 一题存档往返、`loot-oracle --entity-table wither_skeleton` 4000 例，0 不一致。改坏确认：凋零 200 刻改成 199，两题追击在打中那一刻的效果包报不一致。
- **僵尸猪灵**：`/summon minecraft:zombified_piglin` 和刷怪蛋；僵尸一支（`is_zombie`）、怪物（`is_monster`），同时是中立生物。属性照 `ZombifiedPiglin.createAttributes`（增援概率 0、移速 0.23、攻击 5），成年 0.6 × 1.95、幼年 0.49 × 0.98，防火，岩浆寻路代价 8，不会溺水变溺尸。`populateDefaultEquipmentSlots` 是 1/20 金矛、否则金剑，不给盔甲。平时不打人：目标表是 `HurtByTargetGoal`（叫同类）、只对 `isAngryAt` 的玩家生效的 `NearestAttackableTargetGoal`，再加会提醒范围内同类的 `ResetUniversalAngerTargetGoal`。被打以后 `setTarget` 先抽第一声生气叫声的延迟（0–20 刻）和叫同伴的间隔（80–120 刻），`customServerAiStep` 给成年的加临时的 `attacking` 移速 +0.05、到点播 `entity.zombified_piglin.angry`（生气时环境音也换成它）、`updatePersistentAnger` 维持 400–780 刻的持久愤怒、间隔到了且看得见目标就 `alertOthers`：跟随距离（35 格）、竖直 ±10 格里没有目标、不和敌人同队的僵尸猪灵全部 `setTarget`。`HurtByTargetGoal.alertOthers` 也补到了整个僵尸一支：僵尸登记了不叫僵尸猪灵（会叫尸壳、溺尸、僵尸村民），其余种类只叫自己。存档 `anger_end_time` / `angry_at`（旧档的 `AngerTime` 只读），幼年和僵尸那一层的键照旧。掉落 `entities/zombified_piglin` 加装备：僵尸一支死亡现在照 `Mob.dropCustomDeathLoot` 按槽位掉装备（金剑 8.5%，带耐久损耗），`Mob.getBaseExperienceReward` 再给剩下的每件装备加 `1 + nextInt(3)` 经验（以前僵尸一支两样都没有）。床边的怪物检查照 `isPreventingPlayerRest`：只有恨着这个玩家的僵尸猪灵才挡着睡觉。**猪被闪电劈**照 `Pig.thunderHit` 变成持久的僵尸猪灵（猪自己的随机源抽金矛 / 金剑，小猪变幼年僵尸猪灵），和平难度仍按父类着火受伤。刷怪规则 `checkZombifiedPiglinSpawnRules`（非和平、脚下不是下界疣块）写成纯函数。对拍：`mob-oracle --only zombified_piglin` 七题——闲逛（成年 + 幼年，玩家在旁边也不打）、简单 / 普通被打后追打、群体愤怒（被打的一只叫来 35 格内的同类，最远那只要等别人 4–6 秒后转述，竖直 10 格以外平台上的那只始终不知道）、打僵尸不惊动僵尸猪灵、40 只连杀的掉落（含幼年）——逐刻比位置、目标、持久愤怒结束时刻和对象、两个计时、生气加速和实体随机源，0 不一致；`entity-oracle` 两题存档往返（生气的成年、平静的幼年）0 不一致；`loot-oracle --entity-table zombified_piglin` 4000 例 0 不一致。改坏确认：叫同伴间隔 80–120 改成 80–119，被打和群体愤怒三题报不一致（856 条）；僵尸叫同类时不再跳过僵尸猪灵，`zombified_piglin_zombie_hit` 报 150 条不一致。
- **持矛战斗**：僵尸和僵尸猪灵的主手有动能武器时，会先接近目标，在 10 格内举矛冲锋，再拉开距离。矛按双方速度和举矛时长判定伤害、击退和挑落骑手。
- **猪灵**：`/summon minecraft:piglin` 和刷怪蛋。属性照 `Piglin.createAttributes`（血 16、移速 0.35、攻击 5），成年 0.6 × 1.95、幼年 0.49 × 0.98（幼年移速 `minecraft:baby` +20%），能开门，火旁寻路代价 16、火里不走。`finalizeSpawn` 照字节码：非结构生成时世界随机源 20% 是幼年，成年的用自己的随机源抽武器（50% 弩，否则 1/10 金矛、其余金剑），`HUNTED_RECENTLY` 记 600–2400 刻，成年四件金甲各 10%，再走装备附魔和 `Mob.finalizeSpawn`。大脑照 `PiglinAi`：`PiglinSpecificSensor`（宿敌、僵尸化生物、疣猪兽、没穿金甲的玩家、拿着喜欢东西的玩家、成年同伴、曼哈顿 8 / 竖直 4 以内的驱赶方块），核心 / 闲逛 / 看金子 / 打架 / 庆祝 / 躲避 / 骑乘七个活动和 `piglin` 包的六个行为类（`StartAdmiringItemIfSeen`、`StopAdmiringIfItemTooFarAway`、`StopAdmiringIfTiredOfTryingToReachItem`、`StopHoldingItemIfNoLongerAdmiring`、`RememberIfHoglinWasKilled`、`StartHuntingHoglin`）都按字节码做了，用到的通用行为（`StartAttacking`、`StopAttackingIfTargetInvalid`、`MeleeAttack`、`CrossbowAttack`、`BackUpIfTooClose`、`CopyMemoryWithExpiry`、`EraseMemoryIf`、`StartCelebratingIfTargetDead`、`StopBeingAngryIfTargetDead`、`GoToTargetLocation`、`GoToWantedItem`、`SetWalkTargetAwayFrom`、`SetLookAndInteract`、`SetEntityLookTarget`）写在 `piglin_ai.rs`。**看金子和以物易物**：`#piglin_loved` 的掉落物看见就走过去（9 格内），金粒整堆捡、别的捡一个；喜欢的东西拿到副手看 119 刻（`ADMIRING_ITEM`），看完金锭按 `gameplay/piglin_bartering` 抽战利品、朝看得见的最近玩家（没有就附近随机一格）扔出去；吃的记 `ATE_RECENTLY`，能装备的装备（`Piglin.canReplaceCurrentItem` 偏爱喜欢的东西和 `#piglin_preferred_weapons`），其余进 8 格背包，满了往外扔；玩家拿金锭右键也一样收下一个。**金甲**：`isWearingSafeArmor`（四个盔甲槽任一 `#piglin_safe_armor`）的玩家不当默认目标（`PlayerView.piglin_safe_armor` 由游戏层按身上盔甲算）。**被激怒**：游戏层两个钩子调 `PiglinAi.angerNearbyPiglins`——开箱子（含陷阱箱、铜箱）/ 木桶 / 末影箱 / 潜影盒 / 运输船 / 运输矿车（要求视线），挖 `#guarded_by_piglins` 方块（不要求视线）；附近闲逛的猪灵记仇 600 刻。被打照 `wasHurtBy`：放下副手、玩家打的 400 刻不再看金子、幼年逃跑、记仇并通过 `NEARBY_ADULT_PIGLINS` 叫上同伴（`universalAnger` / `forgiveDeadPlayers` 两条规则也接进了方块层规则表）；打死目标后庆祝（打死疣猪兽按刻种子 10% 跳舞）。**僵尸化**：`isConverting` 读维度事实表的 `piglins_zombify`（主世界、末地为真），待满 300 刻播转化音、放下副手和背包、`convertTo` 成僵尸猪灵（幼年仍是幼年，带 200 刻反胃）。存档 `IsImmuneToZombification` / `TimeInOverworld` / `IsBaby` / `CannotHunt` / `Inventory`，读档 `CanPickUpLoot` 缺省真；大脑里带编解码器的五个记忆（`angry_at`、`universal_anger`、`admiring_item`、`admiring_disabled`、`hunted_recently`）进存档。同步四个布尔元数据（16 免疫、17 幼年、18 装弩、19 跳舞）。死亡掉 `entities/piglin`、装备和背包，经验固定 5（`Piglin.getBaseExperienceReward`）。刷怪规则 `checkPiglinSpawnRules`（脚下不是下界疣块）写成纯函数。凋灵骷髅那条 `NearestAttackableTargetGoal<AbstractPiglin>` 也接上了。拿金矛时走长矛三件套（`SpearApproach` / `SpearAttack` / `SpearRetreat`）：10 格外靠近，进了 10 格举矛冲锋（矛的伤害判定和僵尸持矛共用），冲完按 `SPEAR_STATUS` 退开再来。猪灵能猎杀可狩猎的疣猪兽，幼年也能骑乘幼年疣猪兽；弩的射击由 `piglin_crossbow_shoot` 逐刻对拍：官方一侧的猪灵换成箭从岛种子源取种子的 `OraclePiglin`（官方实体的随机源不带种子），两边射出的两支箭、装填和发射时刻、箭的生成位置、命中后玩家的血量和受伤计时都一致；扔东西时副手挥手（`swing(OFF_HAND, DEFAULT)`）、近战时 `swingForAttack` 都发 `swing_animation`（见[生物挥手](docs/mob-swings.md)）；捡东西和别的生物一样走 `take_item_entity` 包，捡到玩家扔的东西给那名玩家记 `thrown_item_picked_up_by_entity`；`ANGRY_AT` 按维度的 UUID 登记表解析本岛可见的活物和玩家，没有 128 格上限。跨岛目标仍受本岛快照限制。
- **猪灵蛮兵**：`/summon minecraft:piglin_brute` 和刷怪蛋。血 50、移速 0.35、攻击 7、跟随 12，经验 20；`finalizeSpawn` 把出生那一格记成 `HOME`、主手金斧。大脑照 `PiglinBruteAi`：`PiglinBruteSpecificSensor`（最近的凋灵骷髅 / 凋灵、附近成年猪灵），闲逛时看人 / 看猪灵、找同伴、`StrollToPoi` / `StrollAroundPoi` 守在家附近，见了玩家不管穿没穿金甲都砍（`findNearestValidAttackTarget`：仇人 → 看得见的可攻击玩家 → 宿敌），只捡金斧，打架时 1.25% 的概率生气地叫一声，被非猪灵打了按 `PiglinAi.maybeRetaliate` 报复。存档、僵尸化和猪灵共用 `AbstractPiglin` 那一层。对拍：`mob-oracle --only piglin_` 十三题——闲逛（成年 + 幼年）、穿金头盔的玩家在旁边不挨打、没穿金甲挨砍、拿弩的往后退并装填、拿弩的装填后连射两箭、地上金锭走过去捡起来看完扔出换来的东西、玩家拿金锭右键、开箱子激怒附近闲逛的猪灵、被打后叫上同伴、蛮兵见人就砍、蛮兵守家、主世界待满 300 刻变僵尸猪灵（成年 + 幼年）、30 只连杀的掉落——逐刻比位置、朝向、大脑（活动、行为、记忆和过期时刻）、实体和世界随机源、装备与背包、元数据包和掉落物，0 不一致（只剩 `Mth` 正弦表末位的 12 条已知平台差异）；`entity-oracle` 三题存档往返（全套状态的成年、幼年、蛮兵）0 不一致；`loot-oracle --entity-table` 的 `entities/piglin`、`entities/piglin_brute`、`gameplay/piglin_bartering` 各 4000 例 0 不一致。场景夹具和官方一侧一致：场景里新生成的掉落物和生物（扔出的东西、玩家死亡掉落、僵尸化变成的僵尸猪灵）不进实体表。改坏确认（都去掉了那 12 条平台差异）：看金子 119 刻改成 118，两道以物易物题报 456 条不一致；蛮兵攻击 7 改成 6，蛮兵两题报 22 条；僵尸化 300 刻改成 299，报 2 条（官方那一刻还在、Bamboo 已经变了）；金甲不算护身，金甲题报 526 条；记仇 600 刻改成 599，开箱子题报 82 条。
- **下界和末地自然刷怪**：按当前维度、岛上的玩家和实体计算上限，从群系表选生物并应用刷怪花费。刷怪起点的高度从维度底部抽到世界表面高度图的首个空位。要塞先查脚下是下界砖且位于总包围盒内的位置，再查结构件覆盖。主世界的下界传送门随机刻可能刷出僵尸猪灵，其自身和骑乘的鸡获得传送门冷却。
- **已知限制**：玩家死亡时，`forgive_dead_players` 让死亡方块向外扩 32 格水平、10 格竖直范围内记着该玩家的中立生物消气；猪灵通过独立的大脑行为处理目标死亡；读档时先在本维度、再到其余已加载维度按 `angry_at` 查找活物（非玩家实体走维度 UUID 登记表），当场设目标；未找到时保留仇恨 UUID。`/summon`、刷怪蛋和刷怪笼带的 `angry_at` 也在入表前按本维度优先解析，跨岛、跨维度时从 UUID 登记表取活物类型和可攻击状态。后续 AI 仅能看到本岛目标，远端目标进入本岛后可重新获得；困难难度下僵尸一系受伤后按增援属性抽取概率，在最多 50 个候选位置尝试生成同种增援，成功后扣减双方增援属性。

- **硫磺方块怪**：`/summon minecraft:sulfur_cube` 和硫磺方块怪刷怪蛋；`MONSTER` 类别，`sized(0.49, 0.49)` 按大小 1 / 2 缩放，生命 `4 × 大小`，`sulfur_caves` 群系刷怪表首项（权重 100，一组 2–4 只）。照 26.3 字节码把 `SulfurCubeArchetypes.bootstrap` 的 12 个原型接进来了：吞下 `#sulfur_cube_swallowable` 的方块后按物品标签重算击退抗性 / 弹性 / 摩擦 / 空气阻力修饰、浮力、爆炸数据、接触伤害、击退力度和声音；装了方块就不再跳也不再自由转头，竖直空气阻力改走 0.91。内置表里只有 explosive（TNT）会爆炸（威力 3、引信 120、不引火），只有 hot（岩浆块）会造成 1 点 `sulfur_cube_hot` 接触伤害。点燃走火焰 / 着火箭、爆炸伤害和脚下红石信号三条路径，是否爆炸受 `tnt_explodes` 控制，是否破坏方块看 `mob_griefing`；掉落按 TNT 的衰减规则（默认不衰减）。右键可喂食幼崽、点燃、剪下方块（100 刻捡物冷却）、吞下物品；发射器前方一格的第一只会吞下可吞物品；`SulfurCubeContent` 组件与 BODY 装备槽互转。`MAX_FUSE`(19) / `FROM_BUCKET`(20) 两项元数据从官方 jar 导出并同步，`pickup_timer` / `from_bucket` / `fuse` / `Size` / `wasOnGround` 存档。对拍：`mob-oracle --only sulfur_cube_` 5 个逐刻场景（跳跃、吞物品、HOT、爆炸原型、120 刻引信，共 370 刻）+ 8 个 `saveWithoutId` 往返，除 12 处已知三角函数表末位差外 0 不一致；`--break-self-test sulfur_cube_fuse` / `sulfur_cube_size` / `sulfur_cube_body` 三处都报不一致；`mob-oracle --only sulfur_cube`（`natural_spawn` 的四个硫磺洞穴夹具：暗处 / 白天 / 强光 / 和平，24 例 96 刻 176 只）0 不一致；`chunk-content java` 三个新存档用例全过。开世界时按包冻结并同步 `sulfur_cube_archetype`，吞入方块和读档时按本世界的表匹配原型。吞方块时照 `SulfurCube.hurtServer` 对 `#sulfur_cube_with_block_immune_to` 免疫、只挨默认击退，`SulfurCube.knockback` 按攻击者视线和挨打高度转方向、分配水平 / 竖直力度（三个变换函数、`sqrt(伤害)`、附加击退倍率、原型受击声），玩家近战、横扫、刺击和投射物都会走到；玩家挤到吞了方块的方块怪时照 `playerPush` 按玩家已知速度推开它（骑着时 0.16、走着 0.3、在地上带竖直分量），冲量过原型阈值、冷却到了才放推声。**已知限制**：吞方块时 `maxUpStep = 0`、`travelInFluid` 的正弦上浮、`getFluidJumpThreshold = 0.2 × 高`、`canFreeze`、`requiresCustomPersistence` 的装桶 / 装方块分支和桶装时 `SulfurCubeContent` 的来回复制都已接上（单测覆盖）。`TemptGoal` 的成年跟随可吞物品、幼年跟随粘液球、靠近停步和收起后换副手重新跟随都逐刻对拍。**已知限制**：原型和声音可由世界数据包覆盖；`SulfurCubeContent` 的 tooltip 和 `CubeMobPredicate` 都未做；`SearchForItemsGoal` / `TemptGoal` 会按附近掉落物 / 玩家手里的物品设方向，未逐刻对拍；死亡分裂固定 2 只幼年，未对拍；爆炸的 level random 取数在官方假世界里会因方块列表洗牌而多取数，引信场景最后 6 刻不比 level random。
- **焦骸和尸壳骆驼**：`/summon minecraft:parched` / `minecraft:camel_husk`、两种刷怪蛋、沙漠刷怪表（`parched` 权重 50、一组 4 只）都能生成焦骸；尸壳骆驼由尸壳自然生成时按官方 `Husk.finalizeSpawn` 带出。焦骸是第四种 `AbstractSkeleton`：16 血、射击间隔 70 刻（困难 50 刻）、箭带 600 刻虚弱（`potion_contents` 自定义效果，箭的颜色随之同步）、四种 `entity.parched.*` 音效、对虚弱免疫（`canBeAffected`），目标 / 装备 / 日晒 / `entities/parched`（含玩家击杀才掉的虚弱药水箭）/ 存档都复用骷髅一支。自然生成照 `SpawnPlacements` 的 `ON_GROUND` + `Monster.checkSurfaceMonstersSpawnRules`（黑暗且看得见天）。尸壳骆驼共享 `Camel` 的属性、姿势状态机、冲刺、大脑、坐骑交互和存档（`LastPoseTick`）：`MONSTER` 类别、按距离消失、`#camel_husk_food`（兔脚）、不能繁殖 / 求爱 / 当幼崽、环境 / 受伤 / 死亡 / 脚步四种 `entity.camel_husk.*` 音效，`entities/camel_husk` 掉 2–3 块腐肉。玩家能按骆驼那一套骑上去（`CamelHusk.interact` 先 `setPersistenceRequired()` 再走 `Camel.interact`），但第一位乘客是生物时 `isMobControlled()` 为真，控制权归骑手。尸壳的三人组按字节码逐位对齐：僵尸链之后第二次捡物判定 → `HuskGroupData`（每个非空组都重新包一层，所以同组第二只还会再试）→ 生成盒 `noCollision` → `nextFloat() < 0.1` 拿铁矛 → `CamelHusk(NATURAL)` 与 `Parched(NATURAL)` 依次构造并跑 `finalizeSpawn` → 尸壳 `startRiding(force=true)`、焦骸 `startRiding` 同骑一头，随机数抽取顺序与官方一致。对拍：`mob-oracle --only parched_bow_`（2 例 201 刻逐刻比箭、包和玩家虚弱）、`--only parched_burn_`（白天着火掉血 / 夜里安全，带覆盖断言）、`--only camel_husk_ride`（80 刻静止三人骑乘）、`--only husk_jockey`（21 例命中 / 玻璃顶挡住 / 同组复用，逐位比世界随机源和实体表）、`--only natural_spawn` 的四个沙漠夹具（26 只焦骸）、`chunk-content java` 的四题存档重存 + 三人组 `Passengers` 树（565 项全过）；三处改坏确认 `--break-self-test parched_arrow` / `camel_husk_ride` / `husk_jockey` 都会报不一致。骆驼和尸壳骆驼两座的乘客位置都随坐下和起立的分段动画变化，玩家与生物共用附着点计算。单测覆盖前后座、年龄及过渡姿态。**已知限制**：静止骑乘夹具用 `noAi` 和固定的 `gameTime`，没有逐刻比较过渡段；尸壳骆驼构造时的朝向来自官方不带种子的实体随机源，`husk_jockey` 夹具对这一列两边都记 0；骆驼的 `DASH` / `LAST_POSE_CHANGE_TICK` 同步沿用普通骆驼的既有实现；`camel_husk_sound_` 和 `camel_sound_` 逐刻比沙地和石地脚步声、冲刺和冷却结束、吃食、装鞍和起坐声；`CamelHusk.chargeSpeedModifier = 4.0`、拴绳 `canBeLeashed()` 以及「第一名乘客是玩家还是生物」的交互差异都没有单独对拍。
- **溺尸**：`/summon minecraft:drowned` 和溺尸刷怪蛋；属性是僵尸那一套加 `STEP_HEIGHT = 1.0`。两栖寻路照 `AmphibiousPathNavigation` / `AmphibiousNodeEvaluator`：寻路恒可重算，水里贴着阻挡方块算水边、水里多出上下两个竖直水邻格，求值器在水里的起点换成碰撞盒最小角；在液体中，导航可用忽略流体的碰撞形状射线提前推进到下一节点；代价覆盖照官方只在一次搜索期间生效（水 0、走地 6、水边 4，搜索开始临时改、结束还原，生物身上常驻的只有水 0，否则 `GoalUtils.hasMalus` 会把随机漫游的落点全拒掉）；`canFloat` 对溺尸不生效，入水跳跃仍是 0.3。身体碰水且想游时，`DrownedMoveControl` 直接朝目标加速；上一刻的眼部流体检测也在水里时，`travelInWater` 才走 0.01 的相对移动并每刻乘 0.9。游泳的共享标志（index 0 第 4 位）随 `updateSwimming` 同步。白天的目标只算暗处或水里的玩家。目标列表按官方顺序（玩家、村民、铁傀儡、美西螈、陆地幼年海龟）。自然生成照 `Drowned.checkDrownedSpawnRules`：脚下是水、海平面 5 格以下 1/40（`#more_frequent_drowned_spawns` 群系 1/15），放置类型是 `IN_WATER`。白天在岸上会找水（`DrownedGoToWaterGoal`），夜里在水下会朝海平面游（`DrownedSwimUpGoal`），夜里泡在近海面水里会找岸边（`DrownedGoToBeachGoal`，倒计时取 `nextInt(200)`）。生成时 3% 副手鹦鹉螺壳，`nextFloat() > 0.9` 时 `nextInt(16)` 小于 10 拿三叉戟、否则钓鱼竿（不拿盔甲）。僵尸眼睛在水里连续 600 刻后开始溺水转化（同步 index 18），再过 300 刻变成溺尸并跑 `handleAttributes`、播 1040 号世界事件；`DrownedConversionTime` / `InWaterTime` 存盘。溺尸在 `#can_breathe_under_water` 里，泡水不掉空气。战利品走 `entities/drowned`；战利品表对拍 64 题、0 排除、0 不一致（不含装备掉落）。`mob-oracle --only drowned_spawn` 覆盖固定两区块的深海、浅海、浅河、强光浅河、河海交界浅水及两侧完整怪物表，66 例 264 刻、22 次实际生成、0 不一致；溺尸的生成盒允许液体，但仍检查实体遮挡。`mob-oracle --only drowned_`（夜间平地追击、水中追击、向海平面上浮）3 例 200 刻 0 不一致，逐刻比较位置、速度、路径、游泳标志和随机源。已知限制：`DrownedTridentAttackGoal` 已接上真的怪物三叉戟投掷（`RangedAttackGoal(this, 1.0, 40, 10.0f)`：视线 / 10 格射程 / 40 刻间隔、按 `spawnProjectileUsingShoot` 的 `dy + 水平距离 * 0.2` 瞄准、怪物拾取 `DISALLOWED`、`mob-oracle --only trident_drowned` 逐刻对拍 0 不一致），拿三叉戟的溺尸在 10 格内走远程、否则走近战；僵尸鹦鹉螺坐骑已经建模并会真的生成（见「鹦鹉螺」一节），逐刻对拍覆盖了静止骑乘；`drowned_reload_` 对拍三叉戟或钓鱼竿、保证掉落的副手鹦鹉螺壳及持久化标志读档后的装备和掉落率；`drowned_reload_death_trident` / `_rod` 让十二只读档后的溺尸每刻一只被玩家打死（单号的主手掉落率改成 0.5，双号保持 0.085），逐刻比掉落物（含主手掉落的随机耐久）和经验球；`drowned_day_` 覆盖从岸上找静水、流水和十次尝试均失败；海平面由 `Level::sea_level()` 给（噪声世界 63、超平坦 -63）。白天每次按 X、Y、Z 顺序抽偏移，命中第一个水方块即返回底面中心。
- **女巫**：`/summon minecraft:witch` 和刷怪蛋；生命 26、移速 0.25。`Witch.aiStep` 的四支选药（水下呼吸、抗火、治疗、速度）按官方顺序各抽一次 `nextFloat`，喝药时主手换成药水、`usingTime = 32`、移速 -0.25；喝完后清空主手、按物品组件挂上效果，瞬时治疗在效果刻生效；喝药标志是 index 17 的布尔元数据。每 60 刻朝目标扔一瓶喷溅药水：选药照 `Witch.performRangedAttack` 的短路顺序（袭击者按血量给治疗 / 再生并清目标；8 格外且无缓慢给缓慢；血量 ≥ 8 且无中毒给剧毒；3 格内、无虚弱且 25% 概率给虚弱；否则瞬间伤害，只有虚弱一支取 `nextFloat`），提前量按目标速度算。喷溅药水是新的投掷物实体，飞行物理和鸡蛋同一条 `ThrowableProjectile`（重力 0.05），命中后按 `ThrownSplashPotion.onHitAsPotion` 的 4 格水平 / 2 格竖直范围、`computeMargin` 与距离衰减分效果：瞬时治疗 / 伤害按 `(int)(scale * base + 0.5)` 取整并对亡灵反转，其余按 `scale * duration * durationScale + 0.5` 挂上（20 刻以内不挂），跳过有免疫标签的效果；命中实体不再打额外的 0 点 `thrown` 伤害，改用 `indirectMagic` 伤害源击退；广播 2002 / 2007 和 1053 / 1054 号世界事件。魔法、间接魔法和荆棘伤害只吃 15%，自己打自己为 0。战利品走 `entities/witch`。四种自饮药水有 `mob-oracle --only witch_drink`（3 例 268 刻 0 不一致）；投掷有 `mob-oracle --only witch_throw`（远距离缓慢 / 剧毒 / 瞬间伤害、近距离虚弱与自身溅射免疫、对牛（受伤）和僵尸（亡灵被治疗）的范围效果，3 例 553 刻逐刻比位置、血量、效果时长、等级事件和随机源，0 不一致）；普通自然生成按原版群系表和怪物登场规则（`mob-oracle --only witch_spawn`：18 例 72 刻 0 不一致）。袭击期间，`Raider` 的四个通用目标已按官方实现（穿过村庄、捡队长旗帜、庆祝、寻路到袭击），治疗袭击者的 `NearestHealableRaiderTargetGoal` 也是真目标（冷却、`nextBoolean`、袭击进行中才找非女巫的袭击者）；喷溅水瓶、滞留药水和区域效果云见「投掷药水、附魔之瓶和区域效果云」一节；女巫小屋可生成女巫；音爆、魔法、间接魔法和荆棘伤害均乘 0.15。

- **掠夺者**：可用 `/summon minecraft:pillager` 或掠夺者刷怪蛋生成；属性照 `Pillager.createAttributes()`（0.35 移速、24 血、5 攻击、32 跟随）。目标顺序按 `PatrollingMonster` → `Raider` → `AbstractIllager` → `Pillager` 的注册链：巡逻、四个袭击目标（见「袭击」一节）、`FloatGoal`、躲嘎枝（`AvoidEntityGoal(Creaking, 8, 1.0, 1.2)`）、原地对峙、`RangedCrossbowAttackGoal`（1.0 移速、8 格射程）、随机漫游、看玩家 / 看生物。弩复用玩家弩的装填状态机（25 刻装填、20–39 刻后射击、`CHARGED_PROJECTILES` 的箭数、多重射击三发），箭复用箭实体；副手或主手拿烟花火箭时按 `ARROW_OR_FIREWORK` 装填烟花，射出时从 `getEyeY() - 0.15` 斜射（`shotAtAngle`），每发扣 3 点弩耐久（单元测试覆盖）。生成时主手弩，`nextFloat() < 0.25 * special` 走一次随机附魔，再 `nextInt(300) == 0` 给穿透 I；非 PATROL 原因下 6% 概率当队长，队长戴必掉的灾厄旗帜。音效、`Inventory` / `PatrolLeader` / `Patrolling` / `patrol_target` 存档、读档 `setCanPickUpLoot(true)` 都按官方。死亡按 `entities/pillager` 掉落，只有队长（`type_specific/raider` 的 `is_captain`）掉不祥之瓶。对拍：`mob-oracle --only pillager` 8 例 1653 刻 0 不一致（装填 / 射击 / 多重射击、巡逻、原地对峙），`loot-oracle --entity-table minecraft:entities/pillager` 4000 例 0 不一致（一半队长）。袭击框架与 `raids.dat` 已接上（见「袭击」一节），不祥之瓶现在能触发袭击；`Wave` / `RaidId` / `CanJoinRaid` 存档和袭击里的 `Raider` 四个通用目标（穿过村庄、捡队长旗帜、庆祝、寻路到袭击）都已接上，队长捡起灾厄旗帜时戴上并登记为当波队长、死亡掉旗；掠夺者的战利品表会读取队长身份，满足掉落条件时会掉不祥之瓶；每波生成时照 `Raid.spawnGroup` 给第一只能当队长的袭击者（劫掠兽、女巫除外）`setPatrolLeader` 并 `setLeader` 戴上灾厄旗帜，其余用 `EVENT` 原因生成、不抽 6% 的队长（`raid_flow_` 逐波核对队长登记、头槽旗帜及掉率和骑手）；村民 / 铁傀儡目标已按官方目标顺序真正可打。
- **怪物捡装备**：`canPickUpLoot` 的生物（僵尸一支和骷髅一支按 `finalizeSpawn` 的 `nextFloat() < 0.55 * 区域难度倍率`，以及存档里 `CanPickUpLoot` 为真的任何生物）照 `Mob.aiStep` 的 looting：活着、`mobGriefing` 开着时，碰撞盒外扩 (1, 0, 1) 内没有拾取延迟的掉落物逐个过 `wantsToPickUp`（僵尸不要发光墨囊、溺尸和骷髅一支不要 `#spears`、骑着东西的幼年僵尸不要 `#eggs`、凋灵骷髅不要弓弩），再走 `equipItemIfPossible`：空槽直接穿，护甲比护甲值和韧性、主手比偏爱武器和攻击力，一样时比附魔数、耐久和自定义名，护甲换不上退到空主手；换下的旧物品按掉落几率掉出（捡过的槽变成必掉），新物品按槽上限收（护甲 1 件、主手整堆），`persistenceRequired` 置真。穿上时照 `onEquipItem` 放装备声（种子取生物自己的随机数）并发 `EQUIP` 游戏事件，跟踪掉落物的玩家收到 `take_item_entity`。狐狸、熊猫和村民按各自的拾取条件收取物品，跟踪者也收到拾取动画。猪灵和悦灵各有自己的处理；海豚、硫磺方块怪、掠夺者覆写了 `pickUpItem`，不走这条；袭击者碰到灾厄旗帜交给 `ObtainRaidLeaderBannerGoal`。对拍：`mob-oracle --only zombie_pickup_`（换剑、拿到更差的不要、整堆泥土、铁盔换钻石盔并穿靴子、溺尸 / 僵尸 / 骷髅各自不要的东西、`mobGriefing` 关掉）逐刻比装备列和掉落，0 不一致，`--break-self-test zombie_pickup_off` 报不一致。海豚把东西叼进主手抓着玩、硫磺方块怪把方块（`#sulfur_cube_swallowable`）吞进身体槽、掠夺者从地上捡灾厄旗帜当队长和捡背包物品，各走自己的 `pickUpItem`，都在同一条捡拾链上；所有捡法拿到玩家扔的东西都照 `LivingEntity.onItemPickup` 给扔的玩家记 `thrown_item_picked_up_by_entity`（扔出者在别的岛上时转发过去），熊猫、狐狸、村民、悦灵、灾厄村民在内的捡法都给跟踪掉落物的玩家发 `take_item_entity`（`pickup.rs` 单元测试覆盖）。`raid_mob_banner` 覆盖捡旗和递补队长。
- **僵尸围城**（`VillageSiege`，主世界自定义刷怪器，排在刷猫之后、流浪商人之前）：白天或 `spawnEnemies`（`spawnMobs && spawnMonsters`）关着时复位；主世界时钟到 `roll_village_siege`（每天 18000 刻）时 `nextInt(10) == 0` 才定下今晚围城；第一名站在村里、不在 `#without_zombie_sieges` 群系的非旁观玩家周围 32 格的圆上最多试 10 个点（每点再在 ±8 格里按 `WORLD_SURFACE` 试 10 次，要在村里并过 `Monster.checkMonsterSpawnRules(EVENT)`），找到就每 3 刻刷一只僵尸，共 20 次；僵尸在原点 `finalizeSpawn(EVENT)`（区域难度按原点算，照官方），再 `snapTo(落点, nextFloat() * 360, 0)`。对拍：`mob-oracle --only village_siege`（白天、半夜没掷中、两次真围城各 18 / 20 只），逐只比位置、朝向、幼年、左右手、装备和世界随机源，0 不一致；`--break-self-test village_siege_clock` 报不一致。已知限制：围城不存档（官方也不存）。多岛在主控统一抽签，按派出前的位置选一名玩家，归属岛在原刷怪阶段复核，围城随落点区块迁移。主世界有慢岛尚未交回时会推迟选村。
- **巡逻队（`PatrolSpawner`）**：每 `12000 + nextInt(1200)` 刻、白天、五分之一概率、离随机玩家 24–47 格处按区域难度刷一支掠夺者巡逻队：0 号是带巡逻目标的队长，其余是跟随者；落点要过 `isValidEmptySpawnBlock`、方块光 ≤ 8 和脚下可生成。位置门槛是主世界时钟 ≥ 120000 刻且群系不是蘑菇岛，周围 10 格区块都要加载。对拍：`mob-oracle --only patrol` 7 例 1378000 刻、18 名成员 0 不一致，连结束时的世界随机源种子和计时器都比。按玩家加入顺序抽签，抽中旁观者或离村庄不超过两段的玩家时跳过。已知限制：候选名单限本岛；巡逻队生成时身体朝向固定为 0（官方保留构造器的无种子随机朝向），队长的 `findPatrolTarget` 也用无种子实体随机源，这两项只要求「有目标」不逐位比。
- **袭击（第一、二期）**：喝下不祥之瓶（`ominous_bottle_amplifier` 组件给 120000 刻 `BAD_OMEN`，等级等于组件值）后带着不祥之兆走进村庄（`ServerLevel.isVillage`，按真实 POI 的 `#village` 占用判定），`BadOmenMobEffect` 每刻检查并转成 600 刻的 `RAID_OMEN`、记下村庄坐标、移除 `BAD_OMEN`；`RaidOmenMobEffect` 在倒计时最后一刻按 `Raids.createOrExtendRaid` 求所有已占用村庄 POI 的平均中心，在 `VALID_RAID_RADIUS_SQR = 9216` 内复用或新建一场袭击并吸收等级（夹到 5）。`Raid` / `Raids` 的存档字段、波次表（简单 3 / 普通 5 / 困难 7 波）、奖励波、按难度与波次刷怪（`RaiderType.VALUES` 五种按官方顺序取随机数）、`findRandomSpawnPos` 的螺旋候选与高度图 / 区块 / 村庄门槛、Boss 血条（`boss_event` 的 RED / NOTCHED_10、进度、剩余数 / 胜利 / 失败名、观众按 `getRaidAt` 判定）、首波号角（`event.raid.horn`，volume 64）、48000 刻超时、村庄丢失判负、40 刻后判胜并给英雄 `HERO_OF_THE_VILLAGE`（48000 刻、等级 `raid_omen_level - 1`）都在 `blocks/entity/raid.rs`（纯数据与判定）+ `game/raid.rs`（世界交互）。每岛一份 `Raids`，拆岛时整场跟着袭击中心搬、合岛时重新分配不冲突的 id；存盘把各岛汇总进维度级的 `data/minecraft/raids.dat`（全局 `next_id` / `tick`），启动时家岛读回；`saved-data java` 用官方 `Raids.CODEC` 逐字段复核两场袭击的样本并确认坏状态名被拒绝。对拍：`mob-oracle --only raid_` 五个逐刻场景（普通 / 简单难度、奖励波等级、胜利、`doRaids` 关）用官方 `Raids.tick` 和 Bamboo 的正式 `raid::tick` 比每一刻的存档字段、袭击者名册、全局计数和刷出的实体，除已知 12 处三角函数表平台差异外 0 不一致；`--break-self-test raid_no_cooldown` / `raid_no_spawn` / `raid_no_victory` / `raid_fake_hero` 四处改坏都会报不一致。**已知限制**：官方 `/raid` 是 `DEBUG_DEV_COMMANDS || IS_RUNNING_IN_IDE` 下才注册的调试命令，正式命令树里没有，Bamboo 不实现；唤魔者已按官方波次表刷出（第 5、6、7 波和奖励波），困难第 7 波起劫掠兽的骑手也接上（第一只唤魔者、其余卫道士），恼鬼只由唤魔者召唤、幻术师不在波次表里只能 `/summon`；`findRandomSpawnPos` 照官方要求落点 `isPositionEntityTicking`、劫掠兽 `ON_GROUND` 可落脚（或雪层上方空气），存着的 `waveSpawnPos` 不再实体 tick 时在冷却里重找（`raid_flow_easy_refind` 逐刻核对缓存和实际落点）；袭击者死亡时 `Raider.die` 的记英雄 / 离开名册 / 去队长登记已接上，袭击里队长捡起灾厄旗帜戴上、登记为当波队长、死亡掉旗也已打通（`ObtainRaidLeaderBannerGoal` → `Raider.pickUpItem` 整条链，逐刻对拍见 `raid_mob_banner`）；`RAID_OMEN` / `BAD_OMEN` / `TRIAL_OMEN` 的施加音效（`event.mob_effect.*`）已按 `withSoundOnAdded` 发，`raid_omen` / `trial_omen` 粒子不在服务端发；袭击者四个通用目标（穿过村庄、捡队长旗帜、庆祝、寻路到袭击）和村民一侧的敲钟（`RingBell`，1/20 之外再抽 `nextFloat()>0.95` 才敲）、躲藏（`RaidLocateHidingPlace`，袭击进行中才找屋子）、胜利游行（`CelebrateVillagersSurvivedRaid` 600 刻庆祝声 + 烟花）都已按官方字节码接上；村民这一侧的「敲钟躲屋」「胜利游行」两个逐刻场景（`villager_p4_raid_bell` / `villager_p4_raid_victory`）也已逐刻对上，烟花按官方取数构造 BURST 爆炸组件、发 `SpawnFirework` 事件逐刻对拍生成位置与组件，并照官方生成烟花火箭实体（`World::spawn_firework`）；袭击者跨岛时不会把中心附近区块绑成不可分组。
- **卫道士**：可用 `/summon minecraft:vindicator` 或卫道士刷怪蛋生成，也会按官方波次表出现在袭击第 3、5、6、7 波和奖励波。属性照 `Vindicator.createAttributes()`（24 血、0.35 移速、12 跟随、5 攻击），尺寸 0.6×1.95、眼高按官方缺省的 0.85 倍身高，四种 `entity.vindicator.*` 音效、`entities/vindicator` 战利品表（玩家击杀掉 0–1 绿宝石）。生成时主手一把铁斧，`PatrollingMonster` / `Mob` 的初始化取数按官方顺序；`Johnny` 存档键与 `VindicatorJohnnyAttackGoal` 注册位、`Wave` / `CanJoinRaid` / `RaidId` 的 `Raider` 存档都按官方。目标顺序是受伤反击、玩家、村民、铁傀儡、Johnny 彩蛋；行为目标按 `Float`、躲嘎枝、`VindicatorBreakDoorGoal`、`RaiderOpenDoorGoal`、`HoldGroundAttackGoal`、`MeleeAttackGoal`、闲逛、看玩家 / 看生物的官方优先级注册。破门（`VindicatorBreakDoorGoal` 的 240 刻进度与 `hasActiveRaid` 闸门）、Johnny 彩蛋的实际攻击范围、`customServerAiStep` 的袭击中开门标志和袭击中的斧头附魔（`applyRaidBuffs`）都已按官方字节码接上（`applyRaidBuffs` 按 `enchantOdds` 概率给新铁斧套锋利，波次 > 5 用 II；破门只在 NORMAL / HARD 有活跃袭击时启动）；逐刻对拍见 `raid_mob_vindicator_door`。
- **劫掠兽**：可用 `/summon minecraft:ravager` 或劫掠兽刷怪蛋生成，也会按官方波次表出现在袭击第 3、5、7 波和奖励波。属性照 `Ravager.createAttributes()`（100 血、0.3 移速（双精度的 0.3）、0.75 击退抗性、12 攻击、1.5 攻击击退、32 跟随、1 格台阶），尺寸 1.95×2.2，八种 `entity.ravager.*` 音效、`entities/ravager`（掉鞍）战利品表。三个同步计时字段 `AttackTick` / `StunTick` / `RoarTick` 按官方键存档并往返，`Raider` 层存档与目标顺序（受伤反击、玩家、村民、铁傀儡）也按官方；构造函数里的 `setPathfindingMalus(LEAVES, 0.0F)` 和 `getMaxHeadYRot()` 的 45 度也照官方。`aiStep` 每刻 `getAttribute(MOVEMENT_SPEED).setBaseValue`（眩晕 / 撞击 / 咆哮时 0，否则往 0.3 或有目标时的 0.35 按 0.1 插值）：第一刻起就有移速实例，存档写它，基础值变了随 `update_attributes` 同步；`raid_mob_ravager_` / `shield_ravager_stun` / `activity_raid_ravager_` 等场景逐刻比这个实例在不在和基础值的位。**已知限制**：咆哮击退（`roarTick` 到 10 时对 4 格内非劫掠兽 / 非灾厄村民的活体造成 6 点近战伤害并强击退）、撞击（`doHurtTarget` 记 `attackTick=10`、4 号事件和攻击声）、踩坏 `#leaves`（水平碰撞且 `mobGriefing` 开着时逐格破坏，一片没破且在地上时跳一下，受 `mobGriefing` 约束）和三个计时器的推进都已接上；第 5 波掠夺者骑手已接上（`Raid.spawnGroup` 给每只劫掠兽 `startRiding` 一只掠夺者，`updateControlFlags` 看 `#raiders` 骑手关掉 MOVE / JUMP / LOOK），困难第 7 波起的卫道士 / 唤魔者骑手也已接上（第一只劫掠兽带唤魔者、其余带卫道士，见 `Raid.spawnGroup` 的计数器）；劫掠兽不能当队长，庆祝时会播放自己的庆祝音；`getAttackBoundingBox` 照字节码在 `super` 之后水平各收 0.05（`deflate`，不是加宽）；被举起的盾挡下时 `blockedByItem` 只在 `roarTick == 0` 时动作：`nextDouble() < 0.5` 眩晕 40 刻（`entity.ravager.stunned`、39 号事件、举盾者 `push(劫掠兽)` 两边各推开），否则把举盾者强击退，眩晕期间每刻照 `stunEffect` 取 `nextInt(6)`（抽中 0 再取两次 `nextDouble`，粒子在服务端不发）；并行模式在近战落地时取真实格挡结果，同样处理眩晕和击退；逐刻对拍见 `raid_mob_ravager_roar`。
- **唤魔者**：可用 `/summon minecraft:evoker` 或唤魔者刷怪蛋生成，也会按官方波次表出现在袭击第 5、6、7 波和奖励波，困难第 7 波起当第一只劫掠兽的骑手。属性照 `Evoker.createAttributes()`（0.5 移速、12 跟随、24 血），尺寸 0.6×1.95、眼高按官方缺省的 0.85 倍身高，五种 `entity.evoker.*` 音效、`entities/evoker` 战利品表（玩家击杀掉不死图腾和 0–1 绿宝石）。施法状态走 `SpellcasterIllager` 的 `DATA_SPELL_CASTING_ID` 同步字节与 `SpellTicks` 存档，`isCastingSpell` 只看 `spellCastingTickCount > 0`；目标顺序按 `PatrollingMonster` → `Raider` → `AbstractIllager` → `SpellcasterIllager` → `Evoker` 的注册链：巡逻、四个袭击目标、`Float`、`EvokerCastingSpellGoal`、躲玩家 / 嘎枝、召唤恼鬼、放尖牙、wololo、随机漫游、看玩家 / 看生物。三个法术按官方字节码：尖牙（FANGS，暖机 20 折半、施法 40 刻、间隔 100，近距离 5 颗半径 1.5 的圆加 8 颗半径 2.5 的环、远距离 16 颗直线，`EvokerFangs` 按 `Warmup` / `Owner` 存档，从目标 Y 往下找 sturdy 面落地，到 `-8` 时对 `inflate(0.2, 0, 0.2)` 盒里非主人 / 非盟友的活体打 6 点魔法伤害，`lifeTicks` 到 0 移除）、召唤恼鬼（SUMMON_VEX，16 格内恼鬼数不超过 `nextInt(8)+1` 才放，施法 100、间隔 340，三只恼鬼位置 / 寿命按官方随机顺序）、wololo（WOLOLO，无目标、`mobGriefing` 开着时找 16×4×16 内的蓝羊，暖机 40、施法 60、间隔 140，施法时把目标羊染红）。`applyRaidBuffs` 为空（不取随机数）。对拍：`mob-oracle --only evoker_` 开 AI 逐刻比位置、速度、目标、施法状态、随机源、出站包和新生成的实体（近距离圆形尖牙、远距离直线尖牙、召唤三只恼鬼、wololo 把蓝羊染红），`spellcaster_save` 比三种生物的存档往返；`--break-self-test evoker_fangs_damage` / `evoker_wololo_color` / `evoker_summon_count` 三处改坏都会报不一致。尖牙场景比较牛的血量和击退，`player_event_pve_defend_spell_evoker` 另逐刻比较穿甲玩家受到的尖牙伤害。
- **恼鬼**：只由唤魔者 `EvokerSummonSpellGoal` 召唤，也可 `/summon minecraft:vex` 或恼鬼刷怪蛋生成。属性照 `Vex.createAttributes()`（14 血、4 攻击），尺寸 0.4×0.8、眼高 0.51875，四种 `entity.vex.*` 音效、`entities/vex` 战利品表。穿墙飞行（`noPhysics` + `VexMoveControl`：MOVE_TO 时按 `speed * 0.05 / len` 逼近、太近减速，无重力），有限生命 `limitedLife`（`life_ticks` 存档，到时每刻 1 点饥饿伤害）；目标顺序是 `Float`、`VexChargeAttackGoal`（7 刻抽一次、4 格外才冲，撞到就打）、`VexRandomMoveGoal`（锚点 `bound_pos` 附近随机飞）、看玩家 / 看生物；目标选择器是受伤反击、`VexCopyOwnerTargetGoal`（复制主人的目标）、最近玩家。主手铁剑、掉落率 0；`bound_pos` / `life_ticks` / `owner` 按官方键存档。对拍：`mob-oracle --only vex_` 开 AI 逐刻比冲锋（充能状态、`VexMoveControl` 的速度）和有限生命到时每刻扣血直至死亡，`evoker_summon` 场景里三只恼鬼的生成和随后的冲锋也逐刻比；`--break-self-test vex_life_damage` 改坏会报不一致。
- **幻术师**：只能 `/summon minecraft:illusioner`（不在袭击波次表里，没有刷怪蛋）。属性照 `Illusioner.createAttributes()`（0.5 移速、18 跟随、32 血），尺寸 0.6×1.95、眼高按官方缺省的 0.85 倍身高，五种 `entity.illusioner.*` 音效、`entities/illusioner` 战利品表。施法状态与唤魔者共用 `SpellcasterIllager`；目标顺序是巡逻、四个袭击目标、`Float`、`SpellcasterCastingSpellGoal`（基类）、躲嘎枝、分身（DISAPPEAR，隐身 1200 刻，暖机 20 折半、施法 20、间隔 340，只在没隐身时放；分身位置只在客户端渲染，服务端只加隐身）、致盲（BLINDNESS，中等级以上难度、目标换了才放，施法 20、间隔 180，给目标 400 刻致盲）、`RangedBowAttackGoal`（速度 0.5、固定 20 刻间隔、15 格射程，主手弓，`performRangedAttack` 复用骷髅的 `getMobArrow` 并播 `SKELETON_SHOOT`）、随机漫游、看玩家 / 看生物；目标选择器是受伤反击、玩家、村民、铁傀儡。`applyRaidBuffs` 为空。对拍：`mob-oracle --only illusioner_blind_arrow`（困难难度）逐刻比隐身加致盲玩家、弓箭的出手时机与新生成的箭的随机源；`--break-self-test illusioner_blindness` 改坏会报不一致。分身的位置和粒子只在客户端渲染，服务端不建模。
- **结构刷怪覆盖**：`natural.rs` 的自然刷怪先查位置所在结构的刷怪覆盖表，命中就用结构表替换群系表，否则回退群系表。数据在 `mc-bamboo-data::spawning::STRUCTURE_SPAWN_OVERRIDES`（由 `worldgen/structure/*.json` 的 `spawn_overrides` 生成，含空表）：前哨站 `STRUCTURE` 盒的 `MONSTER` 换成掠夺者，女巫小屋 `PIECE` 盒的 `MONSTER` / `CREATURE` 换成女巫 / 猫，海底神殿 `STRUCTURE` 盒的 `MONSTER` 换成 2–4 只守卫者并用空表挡住美西螈和发光鱿鱼；`natural-spawn java` 对官方每张覆盖表逐位比抽选、组大小和随机源指纹，`mob-oracle --only guardian_spawn` 的 18 例 72 刻逐位比神殿 `MONSTER` 表的 2–4 只一组、`checkGuardianSpawnRules`（1/20 或水下看不见天、非和平、上下两层水）、`IN_WATER` 放置和 `finalizeSpawn`。查询照 `ChunkGenerator.getMobsAt`：区块的 `STRUCTURE_REFERENCES` → 引用区块的 `STRUCTURE_STARTS` → 按起点盒（含 `terrainAdaptation` 12 格外扩）或结构件盒判定。对拍：`mob-oracle --only structure_spawn` 6 个查询 0 不一致（前哨站空档命中、盒外回退、类别不覆盖、女巫小屋件内 / 件外）。逐刻对拍还在单个结构件内和两件间隙各跑 256 刻，比较逐只落点、种类、冷却、上限计数和随机源。前哨站另比队长标志、灾厄旗帜判定和主手。下界要塞在下界砖上按总盒判定，其他地面按结构件判定。堡垒遗迹沿用群系表，结果与相同地形的绯红森林一致。优先读已加载区块的引用和起点；缺区块或预热尚未完成时的回退见「岛与世界生成运行时的已知限制」。神殿生成时按 `OceanMonumentPieces.spawnElder` 在两翼与阁楼各放一只远古守卫者，随 `FEATURES` 的写增量收进交付盒子的实体表（`PersistenceRequired`、满血 80）；`structure-place java` 的 `E` 行逐项比类型、位置、持久、满血，`finalizeSpawn(STRUCTURE)` 的随机取数全在 `WorldGenRegion.getRandom()` 上、不动结构件的随机源，所以 `gen-world` / `structure-e2e` / `chunk-content` 的方块仍 0 差异。实体 UUID 来自独立的无种子随机源。跟随距离加成和左撇子从区域随机源抽取，整块对拍逐只比对这两项以及位置、朝向、装备和持久化标记，见[结构生物](docs/worldgen-structures-e2e.md#结构生物)。
- **苦力怕**：可用 `/summon minecraft:creeper`（含 `powered` / `Fuse` / `ExplosionRadius` / `ignited` NBT）或苦力怕刷怪蛋生成，也会在黑暗处自然生成。属性、目标优先级和注册顺序照官方 `Creeper.registerGoals`：离目标不到 3 格开始膨胀（`SwellGoal`），超过 7 格或看不见就收缩，膨胀满 30 刻爆炸；摔落会提前膨胀（最多到引信前 5 刻），有目标时肯从高处跳下（`getMaxFallDistance`）；打火石和火焰弹右键点燃（打火石扣 1 点耐久，火焰弹消耗一个）。爆炸走 `ExplosionInteraction.MOB`：按官方射线算被炸的方块，按距离和曝光度伤害生物和玩家（伤害类型 `player_explosion`，死亡消息是「被苦力怕炸死」），生物按爆炸击退抗性被推开；`mobGriefing` 关着时不破坏方块，`mobExplosionDropDecay`（默认开）下方块掉落带爆炸半径衰减；带电时威力翻倍。死亡按 `entities/creeper` 战利品表掉火药，被骷髅射死时掉一张 `#creeper_drop_music_discs` 唱片，经验 5。膨胀方向、带电、点燃三项元数据同步给客户端，四个存档键和官方逐键一致。对拍：`mob-oracle --only creeper`（9 个场景 920 刻，逐刻比位置、速度、膨胀计数、目标、随机源、旁边的牛受的伤害和击退、真实玩家的血量、死亡消息和爆炸包字节，0 不一致；`--break-self-test explode_particle` / `explode_block_count` / `explode_knockback` 三处都报不一致）、`loot-oracle --entity-table minecraft:entities/creeper`（4000 例 0 不一致）、`chunk-content` 的新建苦力怕存档。苦力怕照官方 `registerGoals` 优先级 3 先躲豹猫、再躲猫（两个 `AvoidEntityGoal`，6 格、走 1.0、7 格内跑 1.2；`mob-oracle --only creeper_avoid_` 比较近处的猫、豹猫和远处豹猫三题，`--break-self-test creeper_avoid_cat` 报不一致）。雷击会把苦力怕变成带电的，仍可用 `powered` NBT；开启 `mob_drops` 时，带电苦力怕炸死符合条件的生物会按专用战利品表掉头颅，每只带电苦力怕至多掉一次；身上有药水效果时爆炸后照 `spawnLingeringCloud` 留一朵区域效果云（半径 2.5、300 刻、等 10 刻、时长倍率 0.25，`mob-oracle --only thrown_creeper_cloud`）；爆炸照 `ServerExplosion.hurtEntities` 处理范围内所有不 `ignoreExplosion` 的实体（掉落物、经验球、生物、玩家、箭和各种弹射物、下落方块、点燃的 TNT、船和矿车、悬挂物都算），受害者按实体分区顺序，同段的玩家与其他实体按最近一次入段的先后排列；爆炸照官方先发 `GameEvent.EXPLODE`；生物近战（`MeleeAttackGoal`、大脑的 `MeleeAttack`、破门）按 `LivingEntity.SwingState` 发 `swing_animation`（动画读主手的 `attack_animation`，播到一半前不重挥），狐狸、北极熊的覆写不挥手，见[生物挥手](docs/mob-swings.md)。
- **蜘蛛和洞穴蜘蛛**：可用 `/summon minecraft:spider` / `minecraft:cave_spider` 或对应刷怪蛋生成，也会在黑暗处自然生成。属性、尺寸（含眼高）和 `Spider.registerGoals` 的注册顺序照官方：躲犰狳的目标（`AvoidEntityGoal(Armadillo, 6, 1.0, 1.2, !isScared())`，只躲 `IDLE` 状态的犰狳）；`LeapAtTargetGoal` 在离目标 2–4 格且站在地上时按 1/3 跳扑；`SpiderAttackGoal` 是 `MeleeAttackGoal(mob, 1.0, true)` 加「亮处每刻 1/100 放弃目标」；目标只有 `SpiderTargetGoal`，亮处不启动，白天因此中立。导航是 `WallClimberNavigation`：`Spider.tick` 把这一刻的 `horizontalCollision` 写进 `DATA_FLAGS_ID` 第 0 位，`onClimbable()` 读这个标志，贴墙时每刻上升 0.2；路径走完后朝目标方块的三维坐标推。蛛网不减速蜘蛛，中毒效果对蜘蛛无效。困难模式自然生成时按 `getSpecialMultiplier` 的概率带一个随机效果（速度 / 力量 / 回复 / 隐身，同一组共享），无限时长。洞穴蜘蛛生命 12、碰撞箱 0.7×0.5，命中时普通难度给 7 秒、困难给 15 秒中毒（中毒由目标自己 tick，和官方一样 25 >> 等级 刻一跳）。死亡按 `entities/spider` / `entities/cave_spider` 战利品表掉落，经验 5；攀爬位同步给客户端。对拍：`mob-oracle --only spider_` / `--only cave_spider_`（夜里追玩家、被打后翻过一整面石墙、白天中立、洞穴蜘蛛追击五个场景 840 刻逐刻比位置、攀爬位、状态、目标和随机源，0 不一致；`MeleeAttackGoal.tick` 的三参数 `moveTo` 在爬墙时算不出路径会返回假、重算间隔加 15，和官方一样不走 `WallClimberNavigation` 两参数版本的「没路也成功」；移速和官方一样按 float `0.3F` 存，白天 0.8 倍速散步时才看得出这一位）。骷髅骑士按 1% 生成并骑在蜘蛛上（见「生物骑乘」）；已知限制：洞穴蜘蛛打玩家后的中毒没有进对拍（`mob-oracle` 的假玩家不吃效果），只有单测覆盖；不吃蛛网（`makeStuckInBlock` 的蜘蛛分支）由 `spider_cobweb` 逐刻对拍（蜘蛛和洞穴蜘蛛穿过两格高的蛛网追玩家，同排的牛被减速）；生物踩进蛛网、甜浆果丛的减速和扎伤由 `cobweb`、`berry_bush` 两个牛场景逐刻对拍，玩家自己的减速在客户端算。
- **末影人**：可用 `/summon minecraft:enderman`（含 `carriedBlockState` / `anger_end_time` / `angry_at` NBT）或末影人刷怪蛋生成，也会在黑暗处自然生成。属性（40 生命、7 攻击、0.3 移速、64 跟随、1.0 格阶高）、尺寸（0.6×2.9，眼高 2.55）和 `Enderman.registerGoals` 的注册顺序照官方：`FloatGoal`、`EndermanFreezeWhenLookedAt`、`MeleeAttackGoal(1.0, false)`、`WaterAvoidingRandomStrollGoal(1.0, 0.0)`、`LookAtPlayerGoal(8)`、`RandomLookAroundGoal`、`EndermanLeaveBlockGoal(10)`、`EndermanTakeBlockGoal(11)`；目标选择器是 `EndermanLookForPlayerGoal(1)`、`HurtByTargetGoal(2)`、`NearestAttackableTargetGoal<Endermite>(3)`（末影螨已建模且这个目标能真的找到它，`nextInt(5)` 那一笔照取）、`ResetUniversalAngerTargetGoal(4)`（全局怒气规则默认关）。注视判定照 `LivingEntity.isLookingAtMe(player, 0.025, true, false, getEyeY())`：视线夹角、128 格上限、方块遮挡（`COLLIDER`），戴 `#gaze_disguise_equipment`（雕刻南瓜）不算；被盯 3 刻（`adjustedTickDelay(5)`）后锁定，锁定时每刻抬头看玩家并冻结移动，距离 4 格内随机传送；目标跑出 16 格后每 15 刻朝玩家方向传送一次（8×16 的偏移）并重试。怒气：有目标时每刻重抽 400–780 刻的计时（`PERSISTENT_ANGER_TIME`），目标变创造 / 旁观 / 和平、目标死掉（生物）或计时到期且没目标时消气；`angry_at` / `anger_end_time` 存盘。传送照 `LivingEntity.randomTeleport`：世界边界夹取、从落点向下找 `#entities_can_teleport_to`、`noCollision` + 不含液体 + 盒子内没有 `#enderman_does_not_teleport_to`、下方一格不是水；成功时发实体事件 46 和一声 `entity.enderman.teleport`。白天（`isBrightOutside`、亮度 > 0.5、看得见天、距上一次目标变化 600 刻以上）按 `nextFloat() * 30 < (亮度 - 0.4) * 2` 随机传送并清目标；怕水：每刻在水里或雨里受 1 点溺水伤害，之后 9/10 概率传送躲开；所有 `#is_projectile` 的伤害（箭、羊驼口水）不掉血，改成连续 64 次尝试传送。搬方块：`mobGriefing` 开着时，空手每 10 刻判定一次 `EndermanTakeBlockGoal`（半径 2、高 3，`#enderman_holdable` 且射线能到就捡起默认状态）；搬着方块时每 2000 刻判定一次 `EndermanLeaveBlockGoal`（半径 1、高 2，目标格是空气、下方不是基岩且是完整碰撞方块、`canSurvive`、格子里没有别的实体），放下后清空；搬着方块的末影人不自然消失（`requiresCustomPersistence`）。死亡按 `entities/enderman` 战利品表掉末影珍珠（0–1），再按 `dropCustomDeathLoot` 用一把带精准采集的假钻石斧把搬着的方块按方块表掉出来，经验 5。搬着的方块（可选方块状态序列化器）、`creepy`、`stared_at` 三项元数据同步给客户端，`carriedBlockState` / `anger_end_time` / `angry_at` 存档和官方逐键一致。对拍：`mob-oracle --only enderman_`（注视、注视锥边缘、不注视、白天露天传送、夜里淋雨、箭射、捡方块、带方块放置 9 个场景 61416 刻（白天场景跑 1200 刻，跨过 `targetChangeTime + 600` 的门槛，白天传送的判定和取数真的被比到；改坏 `nextFloat() * 30` 为 20 时第 685 刻起报不一致），逐刻比位置、速度、血量、目标、搬着的方块、`creepy` / `stared_at` 和随机源，0 不一致）、`chunk-content` 的新建末影人存档、`natural-spawn`。读档时按 `angry_at` 查找已加载的活物，当场更新愤怒外观和移速；读档后的 AI 只能追踪本岛的目标。已知限制：传送在旧位置和落点分别播放声音，成功时在原位置发出 `TELEPORT` 游戏事件，乘客不传送；死亡时用精确死亡位置、末影人本身和精准采集钻石斧求搬运方块的掉落（`enderman_carried_death`）；走路沿用 `Entity.playStepSound`，白天传送按水平区块的加载状态筛落点，所在区块未加载时按零亮度处理（`enderman_day_unloaded` 逐刻比较头身朝向和计时）；`EndermanLookForPlayerGoal` 在目标玩家下线 / 跨岛时读作目标消失，官方手里的实体引用会继续跟；刷怪笼已做（见「刷怪笼」一节）。
- **铁傀儡和雪傀儡**：可用 `/summon minecraft:iron_golem` / `minecraft:snow_golem`、各自刷怪蛋和雕刻南瓜图案生成（铁块 T 形或两格雪块加南瓜；方块图案、清方块、2001 破坏事件、邻居更新和 `setPlayerCreated(true)` 都照官方，方块对拍有专门场景）。两种傀儡都不在群系刷怪表里，不自然生成。铁傀儡 100 血 / 0.25 移速 / 击退抗性 1.0 / 攻击 15 / 阶高 1.0、1.4×2.7，目标链照 `IronGolem.registerGoals`（村庄守卫、被打记仇、愤怒玩家、`Enemy` 且非苦力怕、`ResetUniversalAngerTargetGoal`）；近战把目标抛起 `0.4 * (1 - 击退抗性)`，伤害 `floor(15)/2 + nextInt(15)`；血量四档裂纹（`Crackiness.GOLEM` 的 0.75/0.5/0.25，跨档多播 `iron_golem.damage`），铁锭回 25 血，没有自然回血；`PlayerCreated` 和持久愤怒存盘。雪傀儡 4 血 / 0.2 移速、0.7×1.9，每 20 刻朝 `Enemy` 目标扔雪球（力度 1.6、散布 12），`mobGriefing` 开着时脚下四角铺一层雪；热群系（`SNOW_GOLEM_MELTS` 环境属性）、水里和雨里每刻受 1 点溺水伤害；剪刀剪下南瓜（`shearing/snow_golem` 掉一个雕刻南瓜），`Pumpkin` 存盘。雪球走通用 `ThrowableItemProjectile` 实体管道（和鸡蛋共用飞行 / 同步 / 存档，只换命中效果）：命中烈焰人一类打 3 点、其余 0 点，广播事件 3 后消失；玩家右键雪球也按 `SnowballItem.use` 生成。死亡掉落走 `entities/iron_golem` / `entities/snow_golem` 表。对拍：`mob-oracle --only golem` 12 个逐刻场景（闲逛、追击、修复、玩家造的、死亡掉落、铺雪 / 关 `mobGriefing`、剪南瓜、雨 / 水、热群系、扔雪球）、8 题近战伤害抽样和 4 题存档读回，另有 `golem_pattern_` 四题逐刻比对完整雪傀儡 / 铁傀儡图案、缺雪块和铁臂下有障碍时的方块、实体坐标与标志，以及 `golem_flags` / `golem_snow` / `golem_repair` / `golem_shear` 四种改坏确认；`oracle java --weather clear` 的雕刻南瓜图案题 0 失败。村民可以召唤铁傀儡，村庄防卫目标会查村民对玩家的声望。玩家扔雪球照 `SnowballItem.use` 没有冷却（26.3 的雪球不带 `use_cooldown`）；雪傀儡铺雪按下方方块的实时碰撞形状判断支撑面，包括移动活塞和潜影盒。
- **铜傀儡**：可用 `/summon minecraft:copper_golem`、刷怪蛋（`CopperGolem.finalizeSpawn` 先在实体位置播 `entity.copper_golem.spawn`，再走 `Mob.finalizeSpawn`），或在铜块（四种氧化等级、打蜡与否）上放雕刻南瓜生成；图案按官方换成铜箱子，傀儡的初始氧化等级取铜块（打蜡铜块按去蜡对应块取），播 `entity.copper_golem.spawn`。属性 12 血 / 0.2 移速 / 1.0 阶高，尺寸 0.49×0.98、眼高 0.735，持久化、能开门、要求路径长度 48。大脑走 `CopperGolemAi` 的核心 / 闲逛活动表（恐慌、看目标、走向目标、`InteractWithDoor` 声明式一次性行为、两种倒计时刻、搬运、偶尔看玩家、`RandomStroll.stroll(1.0, 2, 2)` / 发呆）。`DATA_WEATHER_STATE`(index 16，序列化器 38) 与 `COPPER_GOLEM_STATE`(index 17，序列化器 37) 两项元数据按 VarInt 同步，存档写 `next_weather_age`(Long，缺省 -1) 和 `weather_state`(字符串)。受伤 / 死亡 / 脚步 / 转头音按四档氧化换（`unaffected` 与 `exposed` 同组，`weathered` / `oxidized` 各一组，脚步声音量 1.0）。氧化计时照 `updateWeathering`：`-1` 时排 `504000–552000` 刻，到点升一级，到 `oxidized` 把 `next_weather_age` 置 0，此后每刻在脚下是空气且 `nextFloat() <= 0.0058` 时变成氧化雕像（随机姿态、按朝向、掉携带物、播 `entity.copper_golem_become_statue`、移除实体）。右键：空手扔回携带物、剪刀剪天线（天线在头上 1.5 格掉出；发射器的剪刀也能剪）、蜜脾打蜡（`next_weather_age=-2`，不再氧化）、斧头去蜡或把非未氧化的刮退一级（3003/3004/3005 粒子事件都发）、雷击也退一级，受伤把交互动画状态设回 `IDLE`。**搬运行为**照 `TransportItemsBetweenContainers` 全量移植：空手找最近的铜箱子（源）、拿着物品找最近的普通 / 陷阱箱子（目标），只接受在 32×8×32 搜索盒内、没被访问 / 标记为不可达、上方没有红石导体也没有坐下姿势的猫（`ChestBlock.isChestBlockedAt`）的 `ChestBlockEntity`；行走 / 3 格内按箱子打开者集合（`ContainerOpenersCounter.openCount`）排队 / 抵达后 60 刻交互（第 1 刻开箱设状态、第 9 刻播对应音效、第 60 刻关箱并取放物品），一次最多取 16 个、依官方 `addItemsToContainer` 逐槽合并或填空（空箱子也接受，不匹配同种物品的箱子走 `PLACE_NO_ITEM` 空动画并记进 visited），成功后清 `VISITED_BLOCK_POSITIONS` / `UNREACHABLE_TRANSPORT_BLOCK_POSITIONS`（`GlobalPos` 集合、6000 刻过期、进存档），找不到目标 / 集合超 10 / 50 时进 140 刻 `transport_items_cooldown_ticks` 冷却。箱子打开者人数由 `Command::CopperGolemChestOpen` 在落地阶段增减（精确驱动读当前计数、并行驱动读本刻开始快照），真正改箱子内容的是 `Command::CopperGolemPickUp` / `CopperGolemPutDown`，在落地阶段串行读当前世界（两只傀儡同刻碰同一个箱子时按 uid 顺序先到先得，单测覆盖）；主手装备由行为本体直接写在 `Cx.mob` 上（精确驱动 tick 期间 `Entity.kind` 被借走换成占位，命令落地阶段才拿回完整实体，所以那条路径只改箱子）；只读查询照蜜蜂找巢的先例：精确驱动读当前状态，并行驱动读本刻开始快照，**同一刻两只铜傀儡碰同一个箱子时两种驱动可能不同**。铜傀儡雕像方块右键循环四种姿势（standing→sitting→running→star），随机刻继续氧化；未氧化雕像被斧头点中变回铜傀儡（在方块中心生成、朝向取 `FACING`、播生成声、移除方块），雕像方块实体的自定义名按 `components:"minecraft:custom_name"` 存档往返。对拍：`mob-oracle --only copper_golem` 6 个逐刻场景（搭建生成、取物送物、找不到目标箱子、氧化一级、打蜡不氧化、变成雕像），逐刻比方块 / 容器 27 格槽位 / 两个箱子的打开者计数、氧化等级与计时、交互动画状态、主手物品、大脑摘要、世界随机源结束状态和新生成实体；`--break-self-test cg_transport` / `cg_brain` / `cg_weather` / `cg_build` 四处改坏都会报不一致。`chunk-content java` 覆盖雕像方块实体的裸 / 带自定义名两题，存档往返单测覆盖 `next_weather_age` / `weather_state` 和两处搬运位置集合（含 `ttl`）。`InteractWithDoor` 和村民共用开门及关门行为，`villager_life_copper_golem_door` 逐刻比较铜傀儡操作路径上的门；铜傀儡的转头闲置动画和 5 个 `AnimationState` 只在客户端算，服务端只保留状态元数据；铜傀儡 loot table `minecraft:entities/copper_golem` 沿用路径表，未单独对拍掉落；对拍夹具逐刻把官方 `level.random` 起点注入 Bamboo 的世界随机源，再逐位比本刻结束状态（与 `bee_ai` 夹具同构），`no_target` / `transport` 场景跑到第 62 刻（取物完成、进入放下交互），140 刻冷却由单测覆盖；雕像场景里假世界的 `setBlockAndUpdate` 不会自动建 `CopperGolemStatueBlockEntity`，夹具预置方块实体后用反射直接调官方私有 `turnToStatue`，**跳过了 `nextFloat() <= 0.0058` 的掷签**（比较的仍是官方真实转换产物：pose STAR / facing SOUTH / 实体消失）；Bamboo 侧掷签的位置和取数次数另有两个单测（`statue_roll_uses_one_level_random_float` / `statue_roll_miss_leaves_the_golem`）覆盖。搭建场景跑到生成出铜傀儡的第一刻，这一刻新生成的实体按官方 `EntityTickList` 要到下一刻才 tick，两侧同序。
- **旋风人**：`MobType::ALL` 扩到 70 种（含本分支的旋风人和主线合进来的流浪商人 / 行商羊驼），试炼刷怪笼的 `spawn_potentials` 里本来就有 `minecraft:breeze`，接上后能刷出来，也能用 `/summon`、刷怪蛋和 `SpawnData` 生成。属性照 26.3 字节码：30 血 / 0.63 移速 / 24 跟随距离 / 3 攻击，尺寸 0.6×1.77（眼高 1.385）、10 点经验、`entities/breeze` 掉落；`BREEZE_IDLE_GROUND` / `BREEZE_IDLE_AIR` 环境声按 `onGround()` 分派，受伤 / 死亡声各一种；构造时把 `ON_TOP_OF_TRAPDOOR` / `FIRE` 寻路代价设成 -1。`BreezeAi` 的大脑表照官方：`NEAREST_LIVING_ENTITIES` / `HURT_BY` / `NEAREST_PLAYERS` / `BREEZE_ATTACK_ENTITY_SENSOR` 四个传感器，CORE 的 `Swim(0.8)` + `LookAtTargetSink(45,90)`，IDLE 的两个 `StartAttacking`、`SlideToTargetSink(20,40)` 和 `RunOne(DoNothing(20,100) 权重 1 / RandomStroll(0.6) 权重 2)`，FIGHT 五个行为（`StopAttackingIfTargetInvalid` / `Shoot` / `LongJump` / `ShootWhenStuck` / `Slide`，条件 `ATTACK_TARGET` 有值 / `WALK_TARGET` 空），默认活动 FIGHT、`updateActivity(FIGHT, IDLE)`。`BreezeAttackEntitySensor` 从附近活体里挑非创造 / 非旁观、可攻击的玩家或铁傀儡；`Shoot` 充能 15 刻后朝目标（脚底 + `getBbHeight() * 0.3`，`lookAt(EYES, ...)` 立刻转向）在 `getFiringYPosition()` 射一枚 `BreezeWindCharge`（力度 0.7、散布 `5 - 4*难度`），放 `BREEZE_SHOOT` 音，恢复 4 刻、冷却 10 刻；`ShootWhenStuck` 在水里 / 载具上 / 有漂浮时申请射击；`LongJump` 照 `canRun`（`randomPointBehindTarget` 在目标背后 4–8 格取点 → `snapToSurface` 解落点 → 危险方块 / 视线检查）吸气 10 刻后按 `LongJumpUtil.calculateJumpVectorForAngle` 洗牌 40/55/60/75/80 五个角度、`jumpPower = 0.058333334 * FOLLOW_RANGE`、`allowUnsafe=false` 解初速度起跳，落地回站立、`discardFriction` 收放、冷却 2（被打）/10 刻、补 `BREEZE_SHOOT` 100 刻；`Slide` 着地时按 `nextBoolean` 在 `randomPointBehindTarget` / `randomPointInMiddleCircle` 里二选一设 `WalkTarget`，`SlideToTargetSink`（`MoveToTargetSink(20,40)` 子类）进滑行姿态、放 `BREEZE_SLIDE` 音，收尾回站立并给 `BREEZE_SHOOT` 60 刻；`Slide` 内圈命中时先试 `DefaultRandomPos.getPosAway(5,5)`，内圈外才按 `nextBoolean` 在背后点 / 中圈点二选一。箭 / 三叉戟 / 雪球 / 鸡蛋 / 末影珍珠 / 喷溅药水射中旋风人被弹反（`Breeze.deflection` 按 `REVERSE` + `BREEZE_DEFLECT` 音弹开，音效位置在目标实体上），`mob-oracle --only arrow_deflect_breeze` 的逐刻场景 0 差异。**对拍**：`mob-oracle --only breeze` 三个逐刻场景（`breeze_shoot` / `breeze_jump` / `breeze_slide`，逐刻比姿态、大脑记忆、位置 / 速度 / 朝向、mob 随机源和世界随机源），除这台 ARM Mac 的 `Mth.COS_TAB` / `ASIN_TAB` 平台末位差（全局 12 处）和 `lookAt` 的 `Mth.atan2` 末位差（`breeze_shoot` 第 39 刻起 yRot 差 1–2 ULP，射击方向用目标位置、不级联）外 0 不一致；`--break-self-test breeze_pose` / `breeze_brain` / `breeze_motion` / `breeze_margin` 四处改坏都报不一致。**已知限制**：客户端动画状态和旋风粒子是客户端的、不在服务端。- **蠹虫和末影螨**（分支 `silverfish`）：两者都可用 `/summon minecraft:silverfish` / `minecraft:endermite` 或对应刷怪蛋生成，都**不在群系刷怪表里**。属性 8 血 / 0.25 速，攻击力 1（蠹虫）/ 2（末影螨）；尺寸 0.4×0.3、眼高由生成器导出。`Silverfish.registerGoals` 的注册顺序和 `WakeUpFriendsGoal` / `MergeWithStoneGoal` 照官方字节码：受伤（有来源实体或 `#always_triggers_silverfish` 伤害）后倒数 10 刻，扫 11×21×21 格，`mobGriefing` 开着就破坏虫蚀方块并再唤醒一只蠹虫，关着则换成宿主方块；`MergeWithStoneGoal` 是 `RandomStrollGoal(1.0, 10)` 的子类，偶尔把相邻宿主方块变成虫蚀方块并消失；脚下是宿主方块时寻路权重 10。末影螨的 `Lifetime` 存盘，2400 刻后消失，`PersistenceRequired` 为真时不老化，末影人的 `NearestAttackableTargetGoal<Endermite>` 现在能真的找到末影螨。末影螨的经验是 3（覆盖 `Monster` 的 5），两种生物的战利品表都是空的。虫蚀方块（7 种，含 `infested_deepslate`）被生存挖掘且工具不带精准采集，或被爆炸炸掉时，按 `InfestedBlock.spawnAfterBreak` → `spawnInfestation` 生成一只蠹虫（`TRIGGERED` 原因、实体事件 20）；方块对拍的空手 / 精准采集挖掘题和固定爆炸题都覆盖了这两条路径。`mob-oracle` 的 7 个逐刻场景（唤醒、钻石头、近战、寿命、持久化、末影人目标）加存档往返和死亡掉落场景 0 不一致，`--break-self-test small_mob_life` / `small_mob_hurt` 两处改坏都能抓到。蠹虫和末影螨会运行细雪攀爬目标（`ClimbOnTopOfPowderSnowGoal`）；末影螨客户端的 `PORTAL` 粒子不在服务端，Bamboo 不发粒子包；要塞的蠹虫刷怪笼已建模（见「刷怪笼」一节）；`mobGriefing` 关掉时蠹虫只把虫蚀方块换回宿主方块，不额外生成同伴。
- **刷怪笼（`SpawnerBlockEntity` / `BaseSpawner`）**：`minecraft:spawner` 现在是活的方块实体，地牢（骷髅 / 僵尸 / 蜘蛛）、废弃矿井的洞穴蜘蛛和要塞传送门房间的蠹虫都会真的刷怪。`serverTick` 照官方字节码：`isNearPlayer`（`RequiredPlayerRange`，旁观者不算）、`Delay` 倒数（`MinSpawnDelay` / `MaxSpawnDelay` 重抽）、`SpawnCount` 次取点（`SpawnRange`、y 取 `nextInt(3) - 1`）、`noCollision`、`SpawnPlacements.checkSpawnRules`（SPAWNER 原因跳过脚下方块检查、怪物仍要黑暗）或 `CustomSpawnRules` 的方块光 / 天空光闭区间、`MaxNearbyEntities` 的范围精确类计数、实体标签只有 `id` 时跑 `finalizeSpawn`、`spawnAnim`（实体事件 20）、2004 号世界事件；随机数来源和抽取顺序与官方一致。`delay()` 从 `SpawnPotentials` 加权抽下一个 `SpawnData`，方块事件 1 照官方发出。刷怪蛋右键改实体类型，管理员还会把 `entity_data` 递归合入下一次生成数据。关闭 `spawner_blocks_work` 时不刷也不改，点击的玩家收到停用提示。存档 `Delay` / 六个计时字段、storeNullable 的 `SpawnData` 和 `SpawnPotentials` 与官方逐键一致，`resave` 走同一条 `read → saveAdditional` 路径。不是生物的实体类型（掉落物、TNT、矿车等）也能刷：尺寸取类型表、`SpawnPlacements` 对它们恒真、按精确类计数（不同木材的船共用额度，运输船和竹筏单独算），没有生物那几步（`checkSpawnRules` / `finalizeSpawn` / `spawnAnim`）。盔甲架和假人不是 `Mob`，刷出来时不跑生物那几步、不 `finalizeSpawn`、不放生成动画。对拍：`mob-oracle --only spawner` 18 个逐刻场景（僵尸 / 骷髅 / 蜘蛛 / 洞穴蜘蛛 / 蠹虫 / TNT / 盔甲架、玩家在范围外、`MaxNearbyEntities` 封顶、光照规则挡住、刷怪蛋改实体、不同木船与竹筏、嵌套乘客）逐刻比倒计时、当前 `SpawnData`、刷出的实体类型、位置、朝向和载具关系、世界随机源，0 不一致；`--break-self-test spawner_delay` / `spawner_entity` / `spawner_lit` 三处改坏都能抓到；`chunk-content java` 覆盖刷怪笼存档。刷出实体时照官方发 `ENTITY_PLACE` 游戏事件，附近的幽匿感测体能收到。普通和试炼刷怪笼都会加载 `Passengers`，乘客 UUID 已在世界里时整组放弃。`spin` / `oSpin` 是客户端动画，服务端不保留。
- **刷怪蛋的 `entity_data`**：玩家手里、对着水面和发射器三条路径都照 `SpawnEggItem.getType` 读物品堆上的 `entity_data` 组件定类型（没有补丁时取物品缺省值，不再按物品白名单），`useOn` / `use` 在组件被删掉或 `EntityType.canSpawn`（和平难度的敌对生物）不过时 `FAIL`；生成后照 `appendComponentsConfig` 套物品名字，再照 `TypedEntityData.loadInto` 把组件里除 `id` 以外的条目合进去（缺省刷怪蛋没有条目，不做这次存读）。盔甲架和假人不是 `Mob`：`EntityType.create` 不设头身朝向、不跑 `finalizeSpawn`（只取朝向那一次世界随机数），生成后也不叫；`/summon` 同样不再给它们跑 `finalizeSpawn`。成功后照 `spawnMob` 在落点发 `ENTITY_PLACE`，点刷怪笼 / 试炼刷怪笼时发 `BLOCK_CHANGE`。海豚等不在旧白名单里的刷怪蛋随之可用。**对拍**：`mob-oracle --only spawn_egg_` 新增 5 例（猪刷怪蛋改成盔甲架并带名字、猪蛋带 `Health` / `NoAI`、牛蛋带名字、`entity_data` 被删掉的反例、发射器打出盔甲架），比交互结果、实体类型、位置、朝向、血量、整棵存档、余量、世界随机源和游戏事件，0 不一致。非生物通过实体存档路径构造，落点用初始碰撞箱计算。另有地面和水面放船、发射器生成矿车、隐形展示框和自定义引信的 TNT 五题。只支持存档层能构造的类型。物品上的名字、`custom_data` 和品种组件（`pig/variant`、`sheep/color`、`frog/variant` 等）照 `applyComponentsFromItemStack` 在 `finalizeSpawn` 之后套用（发射器同样）。管理员用带 `entity_data` 的蛋时，普通笼在现有 `SpawnData` 上递归合入数据，试炼笼重建普通和不祥两张表。普通玩家只改类型。`player_event_use_on_spawner` 和 `player_event_use_on_trial` 各三题逐刻检查。
- **末影珍珠**（分支 `ender-pearl`）：`ThrownEnderpearl` 接在通用投掷物上（`ThrowableKind::EnderPearl`）：飞行每刻先重力后阻力，命中时先给打中的实体 0 点 `thrown` 伤害，再按珍珠自己的随机源取 32 组 `PORTAL` 粒子数（服务端 `addParticle` 不发包，取数照发生）；主人缺失、已死或正在睡觉时珍珠直接消失；否则用命中前的 `oldPosition()` 作为落点把主人传过去、清下落距离和冲击记录并播 `entity.player.teleport`。非玩家主人保留朝向、速度清零，同维度时乘客和符合条件的观察者收到 `teleport_entity`，跨维度时还要通过 `canUsePortal(true)` 检查。只有玩家主人受到 5 点 `minecraft:ender_pearl` 伤害（`#is_fall` / `#bypasses_armor` / `#no_knockback`，死亡消息走 `fall` 变体）。玩家的珍珠落地时 `nextFloat() < 0.05`、`doMobSpawning` 与刷怪规则都开且难度不是和平时，按主人的位置和朝向刷一只末影螨。`EnderpearlItem.use` 用 NEUTRAL 音源播投掷声、以 1.5 力度生成珍珠、记 `ITEM_USED`、扣一个并挂 1 秒（20 刻）的 `use_cooldown`；冷却中再右键直接 `PASS`，不发声也不扣物品。玩家身上的飞行珍珠存在 `ender_pearls`（每项整份实体 NBT 加 `ender_pearl_dimension`，`player-data` 双向对拍），上线时放回世界，下线时先存后按 `UNLOADED_WITH_PLAYER` 移除，`ender_pearls_vanish_on_death` 为真时主人一死就丢弃。每枚飞行中的珍珠按 `ticketTimer` 的节奏给自己所在区块续半径 2、超时 40 刻的 `ENDER_PEARL` 票，远处的珍珠区块因此保持加载、继续 tick（已加载模式的集成测试覆盖「珍珠飞进玩家视距外仍落地传送」）。对拍：`mob-oracle --only pearl` 7 个场景（落地用 `oldPosition`、命中牛、强制刷螨种子、和平难度、玩家扔出 / 移动中扔 / 创造模式扔）逐刻比珍珠位置和随机源、主人位置 / 血量 / 受伤动画、末影螨、传送声和物品栏，只剩 ARM Mac 的 `Mth` 表差异；改坏落点和刷螨都能抓到。本岛和异岛落地均先检查主人的连接，停止收包后即使玩家仍在表内也不传送。服务端不发粒子包。珍珠消失后停止续票，原票等 40 刻超时。带传送门冷却的珍珠命中时给玩家设置玩家的传送门冷却。自动保存和离线保存前先收齐珍珠事件，再取主人名下的珍珠快照。

- **猪**：可用 `/summon` 或猪刷怪蛋生成；支持食物、寻路、繁殖（幼崽随机继承一方花纹）、掉落、花纹和声音变种、上鞍（鞍走 `SetEquipment` 同步，死亡必掉，发射器可上鞍、剪刀可剪鞍）及存档。上了鞍的成年猪被空手（非食物）右键时官方让玩家骑上去并返回 SUCCESS，Bamboo 一样：潜行下车落点照 `Animal.getDismountLocationForPassenger`（先试朝向的八个相邻格，全不行落在猪的包围盒顶）、猪死乘客下车都走通用骑乘。只有第一位乘客且任一只手拿着胡萝卜钓竿的玩家是控制者（`getControllingPassenger`）；`tickRidden` 服务端照骑手视线转向（`setRot`，俯仰乘 0.5 并把 `yRotO` / `yBodyRot` / `yHeadRot` 对齐）、`getRiddenSpeed` 照官方 `MOVEMENT_SPEED * 0.225 * boostFactor`，位置由客户端 `move_vehicle` 给、服务端只维护朝向和加速状态。右键胡萝卜钓竿走 `ItemBasedSteering.boost`（`DATA_BOOST_TIME` 同步 `nextInt(841) + 140`）、每次扣 7 点耐久、用坏按 `transmuteCopyIgnoreEmpty` 变回普通钓竿（`DAMAGE` 清 0），失败只记 `ITEM_USED`。对拍：`mob-oracle --only pig_ride` 覆盖右键上猪（上鞍 / 未上鞍 / 幼年 × 空手 / 钓竿 / 食物 / 鞍 / 木棍 / 剪刀 × 潜行与否）、加速（耐久、同步时长、逐刻速度与朝向）、下车落点，`player-data` 覆盖骑猪下线再上线的 `RootVehicle` 往返，均 0 不一致；`pig_saddle` / `pig_rod_tempt` 回归 0 差异。带自定义组件的上鞍已接入（物品堆整份存进鞍槽）；刷怪蛋按物品上的 `entity_data` 定类型并载入其中的数据（见「刷怪蛋的 `entity_data`」一条）；雷击照 `Pig.thunderHit` 变成僵尸猪灵（见「僵尸猪灵」一条）；最后一件食物喂完后空堆按空气判断，诱惑目标在下一次检查时结束并进入冷却（`tempt_last_` 逐刻覆盖猪、牛、羊、鸡）。
- **哞菇**：可用 `/summon` 或哞菇刷怪蛋生成，蘑菇岛（`mooshrooms_spawnable_on` + 亮度）自然刷出；属性、目标、叫声同牛（叫声固定 `classic`），脚下是菌丝时游荡权重 10。碗接蘑菇煲，棕色哞菇喂花（`SuspiciousEffectHolder` 表由生成器导出）后接迷之炖菜（带 `suspicious_stew_effects` 组件），桶挤奶，小麦繁殖 / 催熟；繁殖时父母同色先抽 1/1024 变异再二选一。剪刀把它换成一头牛（公共模块 `conversion.rs`，官方 `Mob.convertTo` 的 `SINGLE`：抄位置、朝向、速度、年龄、效果、名字、标签等，血量不抄），按 `shearing/mooshroom` 表掉 5 个对应颜色的蘑菇并扣剪刀耐久。`Type` / `stew_effects` 存盘，`DATA_TYPE` 同步。对拍：`mob-oracle --only mooshroom` 7 例 0 不一致，`chunk-content` 含新生和棕色带效果两例。喂花照官方发 `SMOKE`（已存效果时 2 个）/ `EFFECT`（`SpellParticleOption(-1, 1.0)`，4 个）粒子，`ALTERNATIVE_WITH_SPEED`、速度 (0, 0.2, 0)（`mob-oracle --only mooshroom_flower` 逐包比）；剪毛声跟随原实体。雷击换色（`thunder_hit`）已接上闪电实体；玩家剪哞菇在哞菇的位置发以玩家为来源的 `SHEAR` 游戏事件；发射器剪哞菇会转换成牛、掉蘑菇并发剪毛事件；转换出的牛照官方 `convertCommon` 抄着火显示标志（`setSharedFlagOnFire`）。
- **熊猫**：可用 `/summon` 或熊猫刷怪蛋生成，丛林按 `checkAnimalSpawnRules` 自然刷出。两份基因按官方显性 / 隐性规则决定七种外观之一（`Brown` / `Weak` 要两份相同才显现），`MainGene` / `HiddenGene` 存盘，`UNHAPPY_COUNTER` / `SNEEZE_COUNTER` / `EAT_COUNTER` / `MAIN_GENE_ID` / `HIDDEN_GENE_ID` / `DATA_ID_FLAGS` 同步。属性 20 血 / 跟随 16 / 速度 0.15 / 攻击 6，虚弱基因 10 血、懒惰基因速度 0.07（只在 `finalizeSpawn` / 繁殖后重设，和官方一样读档不重设；两条都走 `getAttribute(...).setBaseValue`，属性实例建出来并存盘，读档后仍是 10 血上限）。右键竹子：成年求爱、幼年加速长大、求爱冷却中或成年时坐下吃（吃掉后手里那份消失，中途换竹子会丢下旧的）；脚下有 `panda_eats_from_ground` 的物品会捡进主手。六种移动 / 闲逛目标：panic（坐下就停）、繁殖（附近 8 格找不到竹子就不乐意 32 刻并在 30 秒内不再试）、攻击（做不了动作时不启动）、诱惑、躲避玩家 / 怪物（只有担心基因）、坐下、仰躺（懒惰）、打喷嚏（幼年；虚弱先抽 1/500）、看玩家、打滚（幼年或顽皮）、跟随父母、避水闲逛。打喷嚏按 `gameplay/panda_sneeze` 掉礼物并让 10 格内成年熊猫跳一下；好斗熊猫被同伴叫来（`HurtByTargetGoal.setAlertOthers`，只叫好斗的）；吃到竹子或咬过一口就停手。繁殖在 `getBreedOffspring` 里按官方顺序抽父母各一次 `nextBoolean` 和幼崽两次 1/32 变异。对拍：`mob-oracle --only panda` 逐刻覆盖闲逛、基因、吃竹子、喷嚏、繁殖、死亡掉落、注视和雷雨坐姿，另有 512 题基因遗传；`--only natural_spawn_panda` 对拍丛林亮度 15 / 8 的产率、双基因与世界随机源，`--only gen_spawn_panda` 对拍竹林完整动物表的生成位置、双基因与随机源指纹。已知限制：吃东西的 `ITEM` 粒子和喷嚏的 `SNEEZE` 粒子按官方服务端 `addParticle` 不发包（取数照官方），带物品参数的 `ItemParticleOption` 编码能力已具备（狼铠开裂粒子在用）；`panda_watch_` 逐刻比较注视玩家的剩余时间和担心型熊猫在雷雨开始、结束时的坐姿；`panda_sneeze_target_` 逐刻比较落地同伴在水里和岸上的反应，`panda_dandelion_` 比较幼崽和成年熊猫拿金蒲公英时的年龄和物品消耗；熊猫的 `canBeLeashed` 为假（不能拴）。
- **北极熊**：可用 `/summon` 或北极熊刷怪蛋生成，冰冻海洋和冰冻深海这两个「替代方块」群系按 `checkPolarBearSpawnRules`（亮度 + 脚下 `polar_bears_spawnable_on_alternate`）刷，其它群系走 `checkAnimalSpawnRules`；属性 30 血 / 跟随 20 / 速度 0.25 / 攻击 6，`getWaterSlowDown` 0.98。`PolarBearMeleeAttackGoal`（不要求看得见目标）在够不着但在「目标宽度 + 3」格内时站起来吼（40 刻冷却）再扑咬；幼崽挨打时叫来成年北极熊后自己停手（`alertOther` 只认成年），成年熊带崽时主动打 10 格内的玩家（搜索距离减半）；持久愤怒（`neutral.rs`，`anger_end_time` / `angry_at` 存盘）让被打的熊记住 20–39 秒。成年熊只在环境伤害下恐慌，幼崽和别的动物一样；幼年用 `BABY_DIMENSIONS`，组生成按 `AgeableMobGroupData(1.0)` 从第二只起都是幼崽；幼崽叫声是 `ambient_baby`；`DATA_STANDING_ID` 同步。对拍：`mob-oracle --only polar_bear` 11 例 1121 刻 0 不一致（闲逛带崽、柱子上的玩家、死亡掉落含着火、环境恐慌、挨打反击、带崽打玩家、打幼崽叫帮手、和平难度、成年 / 幼崽选狐）。成年熊可选狐狸为目标，幼崽不会。开启全局愤怒时，玩家攻击北极熊会清除指定目标并刷新愤怒计时；北极熊记着的玩家在通知范围内死亡时，按 `forgive_dead_players` 消气。
- **豹猫**：可用 `/summon minecraft:ocelot` 或豹猫刷怪蛋生成，在丛林与竹林群系按官方 `MONSTER` 刷怪表自然刷出（`checkOcelotSpawnRules` 2/3 概率，`checkSpawnObstruction` 要求海平面以上、脚下为草方块或 `#leaves` 且无液体）。属性 10 血 / 0.3 移速 / 3 攻击，成年 0.6×0.7、幼崽 0.3×0.35（眼高 0.34375）；`DATA_TRUSTING`（index 18）同步、`Trusting` 存盘。每刻按移动速度修饰符切换潜行姿势（0.6 速 `Pose::Crouching`）和疾跑（1.33 速 `setSprinting` 挂瞬态 `+0.3F` 移速加成、`Attribute.sync_version` 逐刻触发同步与 `spawnSprintParticle` 两次 `nextDouble` 取数）。未信任时远离 16 格内玩家；手持 `#ocelot_food` 诱惑（`OcelotTemptGoal` 会受惊），3 格内喂食按 1/3 概率信任（事件 41/40 与 7 组高斯粒子取数）；繁殖与 100% 组幼年（`AgeableMobGroupData(1.0F)`）；捕杀鸡与陆地幼年海龟；未信任且存活超 2400 刻可远离消失。苦力怕会躲开 6 格内的豹猫，见「苦力怕」一节。已知限制：信任成功 / 失败只发实体事件 41/40（客户端自播粒子），服务端不另发粒子包但保留官方随机取数；拴绳已建模（`canBeLeashed` 按官方覆盖）。
- **猫**：可用 `/summon minecraft:cat` 或猫刷怪蛋生成。复用 `tame.rs` 可驯服框架（驯服、跟随、坐下、传送主人、`TamableAnimalPanicGoal`），支持 11 种花色（`minecraft:cat_variant`）、2 种叫声变体（`minecraft:cat_sound_variant`：成年 `classic` / `royal` 与幼猫 `entity.baby_cat.*` 共 9 组音效）与项圈颜色（`CollarColor`，默认红 14）。`finalizeSpawn` 跑 5% 幼猫、按月相亮度（满月 `>= 0.9` 允许 `all_black`）选花色并随机挑叫声变体。未驯服喂 `#cat_food` 1/3 概率驯服并立刻坐下、标持久化并播吃食声；已驯服主人可染项圈（`#cat_collar_dyes`）、喂鱼回血（1×营养或 1）、求爱繁殖（父母花色二选一、项圈混色，和官方一样不重抽 `sound_variant`）或切换坐站。实现 `CatTemptGoal`（300/250 刻切换目标玩家、未驯服每 100 刻乞食声）、`CatLieOnBlockGoal`（床，同步 `IS_LYING`、每 5 刻呼噜声）、`CatSitOnBlockGoal`（箱子、点燃的熔炉、床尾）以及未驯服远离玩家、捕杀兔子与陆地幼年海龟、存活超 2400 刻可远离消失。5 项元数据（`CAT_VARIANT` / `CAT_IS_LYING` / `CAT_RELAX_STATE_ONE` / `CAT_COLLAR` / `CAT_SOUND_VARIANT`）走官方注册表序列化器同步，`variant` / `sound_variant` / `CollarColor` / `Owner` / `Sitting` 与官方逐键存档一致。`CatRelaxOnOwnerGoal`：驯服、没命令坐下的猫在主人睡着、10 格以内、主人脚下是床时走到床尾（`FACING` 反方向那一格）趴下（先过渡姿势 `RELAX_STATE_ONE`，在主人 1.58 格内待满 8 次目标刻后 `IS_LYING`），床尾 2 格内已有别的猫趴着就不去；主人醒来时若 `sleepCounter >= 100`（跳夜叫醒和点离床都是 100，`Player` 的醒后计数照官方涨到 110 归零）就抽一次世界随机数和 `CAT_WAKING_UP_GIFT_CHANCE`（`day` 时间线 23667–362 刻是 0.7，其余 0）比，中了先在（拴绳持有者或自己）周围 ±5 / ±2 / ±5 `randomTeleport`（避开 `#cat_does_not_teleport_to`），再按 `gameplay/cat_morning_gift` 在身前一格放礼物。幻翼俯冲时每 20 刻搜 16 格内的猫，搜到就让每只猫 `hiss()`（音高取猫自己的随机数）并放弃俯冲；苦力怕躲猫见「苦力怕」。**村庄刷猫**（`CatSpawner`，主世界自定义刷怪器，排在巡逻队之后、围城之前）：每 1200 刻在随机活着的玩家周围 8–31 格取点，`ON_GROUND` 能站、离村庄 2 段以内时 48 格内有人住的床超过 4 张且附近（48, 8, 48）猫不到 5 只才刷一只；不在村里而在女巫小屋（`#cats_spawn_in`）里时附近（16, 8, 16）一只猫都没有才刷一只不会消失的。官方 `spawnCat` 在 `snapTo` 之前跑 `finalizeSpawn`，所以花色按原点的结构挑，女巫小屋里刷的猫不一定是黑猫，Bamboo 照做。对拍：`mob-oracle --only cat_relax_`（六题：清晨中礼物 / 没抽中、半夜醒来、先跟过去再趴下，逐刻比猫的状态、世界随机源和礼物掉落，夹具断言每题走到自己的分支）、`--only cat_spawner`（四题：两个村庄、床太少、野外，逐次比刷出的猫、花色叫声和结束时的随机源）、`--only phantom_cat`，都 0 不一致；`--break-self-test cat_gift_timer` / `cat_spawner_timer` / `phantom_cat` 都报不一致。`cat_spawner_hut` 逐刻对照结构件边界、已有猫时不再刷、持久化和原点结构对花色的影响。多岛刷猫由主控统一倒数，每次从当刻已交回的主世界岛中选一名存活玩家，慢岛尚未交回的玩家不参加这次抽取；`CatSitOnBlockGoal` 只选当前无人打开的箱子；拴绳已建模（`canBeLeashed` 按官方覆盖）。
- **村民（期 2 骨架）**：可用 `/summon minecraft:villager` 或村民刷怪蛋生成，**不在任何群系刷怪表里**。属性照 `Villager.createAttributes`（20 血 / 0.5 移速 / 16 跟随），成年 0.6×1.95 眼高 1.62、幼年 0.49×0.98 眼高 0.63；能开门、能浮水、寻路要求 48 格并能捡东西。`finalizeSpawn` 在未 finalized 时按群系选品种（`VillagerType.byBiome`，没有随机数），繁殖原因会把职业清成 `none`。三项元数据（`DATA_UNHAPPY_COUNTER` 18 / `DATA_VILLAGER_DATA` 19 / `DATA_VILLAGER_DATA_FINALIZED` 20）按官方序列化器同步，`removeWhenFarAway` 恒假，死亡走空的 `entities/villager` 战利品表且不掉经验。存档写官方 8 个键（`VillagerData` / `VillagerDataFinalized` / `FoodLevel` / `Gossips` / `Xp` / `LastRestock` / `LastGossipDecay` / `RestocksToday`），`Offers` / `Inventory` 原样保留、`Brain` 复用通用存档。`mc-bamboo-data` 由生成器导出 68 个 `trade_set`、391 个 `villager_trade`、73 个交易标签、15 个职业、7 个品种、29 条群系映射、5 个八卦类型和日程关键帧。对拍：`mob-oracle --only villager` 13 例（10 个群系生成、1 题存档往返、2 题死亡），只剩这台 ARM Mac 的 `Mth.COS_TAB` / `ASIN_TAB` 平台差异；`--break-self-test villager_spawn` / `villager_save` 两处改坏都能抓到。大脑、日程、职业、交易和八卦都已接入；构造期按官方九个传感器的扫描间隔消费随机数，`finalizeSpawn` 的跟随距离加成 / 左撇子已经和官方一致（期 3 接真传感器时替换这段临时取数）；僵尸村民已经建模（见下一节），流浪商人和行商羊驼见下面各自一节。

- **村民大脑、日程与职业（期 3–4）**：村民按官方 `VillagerGoalPackages` 挂 11 个行为包、9 个传感器和日程（`villager_schedule` 关键帧，幼年村民用自己的日程），`customServerAiStep` 跑 `Brain.tick`。期 4 接上真实 POI：`AcquirePoi` 取最近 5 个候选、一次多目标 A\*（`createPath(Set, int)`），失败的候选建 `JitteredLinearRetry`；`GoToPotentialJobSite` / `AssignProfessionFromJobSite` 认领工作站、换职业清 `Offers` 并重建大脑，`ValidateNearbyPoi` / `ResetProfession` / `YieldJobSite` / `PoiCompetitorScan` 处理工作站被拆或被抢。工作有 `WorkAtPoi`（300 刻冷却、1.73 格判定、工作音效）、`WorkAtComposter`、农民的 `HarvestFarmland` / `UseBonemeal` 和三种 POI 闲逛。睡觉照 `LivingEntity.startSleeping` / `stopSleeping`：床 `OCCUPIED`、`sleeping_pos` 元数据和存档、站起点按 `findStandUpPosition`；敲钟写 `HEARD_BELL_TIME`，`ReactToBell` 切到躲藏、`LocateHidingPlace` 找屋子。8 格 `Inventory` 往返，`GoToWantedItem` 按官方 `EntityTracker` 持有物品实体、捡起想要的物品；死亡、记忆过期、转化成僵尸村民时归还 POI。交易接进大脑后，交易玩家身份存在村民实体上，CORE 的 `LookAndFollowTradingPlayerSink` 让交易中的村民停下看着玩家；`WorkAtPoi` 现在真的调 `shouldRestock` / `restock`（补货逻辑搬到 blocks 的 `Villager`），升级后的 200 刻再生效果也走村民实体的状态转移（见下一条）。对拍：`mob-oracle --only villager` 的大脑场景（日程、幼年日程、恐慌、闲逛、农民行为表）和 7 个期 4 真实 POI 逐刻场景（认领、重试、两只抢一个工作站、拆工作站失业、睡觉起床、敲钟躲藏、农民收割播种捡种子）全部 0 帧差异，只剩已知的三角函数表平台差异；`--break-self-test villager_p4_no_take` / `no_unemploy` / `no_sleep` / `no_bell` / `no_harvest` 五处改坏都会报不一致。缺省配置下，符合被困判定且已锁定交易的村民每 100 刻跑一次大脑；睡着的村民通常每 5 刻跑一次，数字见 `docs/performance-optimizations.md` 第 29 节。村民能补货、升级、交流八卦、分享食物并使用空床繁殖。袭击框架已接上（见「袭击」一节），`SetRaidStatus` 现在按 1/20 取数与 `getRaidAt` 切 `PRE_RAID` / `RAID` 活动，`ReactToBell` 在有袭击时抑制 `HIDE`；`HIDE` 活动表照挂，敲钟（`RingBell`）/ 躲屋（`RaidLocateHidingPlace`）/ 胜利游行（`CelebrateVillagersSurvivedRaid`）等袭击触发行为已按官方字节码接上；流浪商人走自己的刷新器和交易集，不进村民大脑（见下面两节）。
- **村民交易（期 5）**：把 26.3 数据包里的交易接进真实玩法。`ItemCost` / `MerchantOffer` / `MerchantOffers` 照官方 `CODEC` / `STREAM_CODEC` 逐键逐位实现存档和网络编码，村民的 `Offers` 从原样保存改成真解析、存档往返逐字节一致。交易生成照 `VillagerTrade.getOffer` / `AbstractVillager.addOffersFromTradeSet`：`TradeCost` 按 `ContextIntProvider` 求值、`merchant_predicate`（`villager/variant` 品种子谓词）、`given_item_modifier`（附魔等）、`double_trade_price_enchantments` 附加价格翻倍都接上，`random_sequence` 走 `Region.loot_sequences`，`allow_duplicates=false` 时按条目去重。空手右键有职业的成年村民打开交易界面：发 `OpenScreen(menu::MERCHANT)` + `ClientboundMerchantOffersPacket`（`canRestock` 恒真）、三格（付款两格 + 结果格）、`ServerboundSelectTradePacket` 的 `setSelectionHint`、`slotsChanged` 重算结果、`quickMoveStack` 结果格搬进背包并完成交易；取结果格按 `notifyTrade`（`increaseUses` + 经验 + 升级追加交易 + 给 200 刻再生 + 经验球）走完一次真实交易，`shouldIncreaseLevel` 按 `NEXT_LEVEL_XP_THRESHOLDS`（10/70/150/250）升级，`demand` 按 `2*uses - maxUses` 折算、`getModifiedCostCount` 按 `count + floor(count*demand*priceMultiplier) + specialPriceDiff` 夹到堆叠上限算价格，`stillValid` 要求村民活着且 4 格交互距离内。进度 `minecraft:villager_trade`（`TradeTrigger` 的物品 / 村民谓词）接上，`TALKED_TO_VILLAGER` / `TRADED_WITH_VILLAGER` 两项自定义统计也接进 `item_use_stats`。交易状态（`tradingPlayer`）现在存在村民实体上，菜单只负责调用：`startTrading` 记玩家、关菜单 / 走远 / 死亡 / 交易表空时按 `stopTrading`，`stillValid` 还校验 `getTradingPlayer() == player`；CORE 的 `LookAndFollowTradingPlayerSink` 让交易中的村民停下看着玩家，关闭后擦掉 `WALK_TARGET` / `LOOK_TARGET` 恢复。补货 `shouldRestock` / `restock` / `catchUpDemand` / `updateDemand` 搬到 blocks 的 `Villager`，`WorkAtPoi.useWorkstation` 按官方调用、game 层不再留第二份；升级的状态转移（`rewardTradeXp` / `increaseMerchantCareer` 追加新等级交易、200 刻 0 级再生、经验球 `+5`、`ambientSoundTime` 压制）也收在 blocks，撒经验球和生成新等级交易表仍由 game 层负责。对拍：`trade-oracle java` 1824 例（13 职业 × 5 级 × 7 品种 × 4 种子，加流浪商人 4 个世界种子）逐项比 `buy/buyB/sell/uses/maxUses/rewardExp/specialPrice/demand/priceMultiplier/xp`，0 不一致；`menu java` 覆盖商人菜单的选交易（`tryMoveItems` 自动填付款格）、放物品、取结果和结果格 Shift 点击（`doClick` 的 `QUICK_MOVE` 循环连做多笔，付款够 1 次 / 3 次 / 背包快满三种题），`Replay`/`do_click` 跑的是和真实游戏同一套结果格逻辑；单测覆盖 `cost_count` / `update_demand` / 补货重置 / 自动填付款 / 结果格完成交易 / Shift 批量交易 / 幼年村民摇头 / 睡觉村民不交易，e2e 单测从空手右键到拿到交易结果走完一整条链路；`mob-oracle --only villager_trade` 3 个逐刻场景（打开交易村民停下看着玩家 / 关闭恢复、工作站补货与需求变化、交易后升级的倒数 / 再生 / 新交易）逐刻比大脑、位移、随机源、经验 / 等级、再生时长、血量和交易表摘要，0 帧差异，`--break-self-test vt_no_follow` / `vt_no_close` / `vt_no_restock` / `vt_no_levelup` / `vt_no_orb_rng` 五处改坏都会报不一致。报价读取交易玩家的声望和村庄英雄等级，补货和升级时也按这两项重新定价；补货与升级已接进大脑（见上），交易经验球用村民自己的随机源（官方 `getRandom()`），`NONE` 职业村民的 `CONSUME`、幼年摇头、睡觉不交易都已做。
- **盾牌和不死图腾**（分支 `shield-totem`）：带 `blocks_attacks` 组件的物品右键照 `Item.use` 的那一支 `startUsingItem`（冷却中 `ServerPlayerGameMode.useItem` 返回 `PASS`），复用弓的「正在使用」状态，`DATA_LIVING_ENTITY_FLAGS` 照常同步给别的客户端；`getItemBlockingWith` 要举满 `blockDelayTicks`（盾牌 5 刻）。玩家受伤链路在 `Player.hurtServer` 的难度缩放之后跑 `LivingEntity.applyItemBlocking`：`bypassed_by`（盾牌 `#bypasses_shield`）和穿透箭直接不挡；角度是来源位置相对自己的水平方向和 `calculateViewVector(0, yHeadRot)` 的夹角（`Math.acos` 移植自 fdlibm，和 JVM 逐位一致），每条 `damage_reductions` 的门槛是 `0.017453292F * 角度` 在 `float` 上乘完再转 `double`；`hurtBlockingItem` 记 `ITEM_USED`、按 `item_damage` 扣耐久（创造不扣，用坏广播 47 / 48 并记 `broken`，触发 `item_durability_changed`）；挡下了、不是弹射物、直接实体是活体时 `blockUsingItem`：基类 `blockedByItem` 只在**没整下挡住**时把**举盾者**往攻击者那边拉 0.5（原版盾牌 `base 0 / factor 1` 永远整下挡住，所以实际不推人；任务书写的「攻击者被击退」和字节码不符），劫掠兽的覆写见「劫掠兽」，`Player.blockUsingItem` 再按攻击者 `getSecondsToDisableBlocking()`（主手 `weapon` 组件、主手就是正在用的物品时；斧头 5 秒）`disable`：`disableBlockingForTicks` 刻的物品冷却（新加的 `ClientboundCooldownPacket`，ID 22；冷却到点 `ServerItemCooldowns` 再发一个 0 刻的，末影珍珠的冷却也照发）、`stopUsingItem`、破盾音（音量 0.8、音高 `0.8 + level.random.nextFloat() * 0.4`）。挡下的量从伤害里减掉，之后头盔、冷却、护甲照旧；`tookFull` 时格挡音（音量 1、音高同样取世界随机源）代替 `damage_event`，整下挡住不击退、不发受伤动画但照放受伤音（玩家的 `getVoicePitch()` 恒为 1，不取随机数），`hurtServer` 返回 `!blocked || amount > 0`（完全挡下的箭因此弹开，生物近战的后续效果不触发）；`ENTITY_HURT_PLAYER` 照官方对每一下过了前面判据的伤害都触发（`blocked` 是盾牌挡了东西，`dealt` 是缩放后的量，`taken` 是盾牌和头盔之后、护甲之前的量），`damage_blocked_by_shield` 按十分之一累计。**不死图腾**：玩家和生物都照 `checkTotemDeathProtection`：`#bypasses_invulnerability`（虚空、`/kill`）救不了，先主手后副手找 `death_protection`，扣一个，玩家记 `ITEM_USED` 并触发新接的 `used_totem`，血量设成 1，跑死亡效果（清空全部效果，再按 `ApplyStatusEffectsConsumeEffect` 取一次实体随机数后挂再生 II 900 刻、伤害吸收 II 100 刻、抗火 800 刻），广播 35 号实体事件，救下来的那一下不放死亡音也不死。`ApplyStatusEffectsConsumeEffect` 照字节码在概率为 1 时也取一次随机数（吃喝也改了），牛奶的 `ClearAllStatusEffectsConsumeEffect` 照字节码清**全部**效果；蜂蜜瓶的 `RemoveStatusEffectsConsumeEffect` 只解中毒（玩家喝、狐狸吃都算），不祥之瓶的 `PlaySoundConsumeEffect` 在喝的人所在方块中心放破瓶声（玩家类别，喝的人自己也听得到）；自定义物品里的内联音效（`consumable` 的吃喝声、`play_sound`）玩家和生物都按标识符和固定范围原样发，生物吃东西时 `FoodProperties.onConsume` 那一声固定中立类别、不看静音；自定义 `death_protection` 也认 `remove_effects`、`play_sound` 和 `teleport_randomly`（随机传送在受伤结算收尾时落地，见已知差异）；生物挂伤害吸收效果时照 `onEffectStarted` 设吸收量。对拍：`mob-oracle --only shield` / `--only totem` 九个逐刻场景（僵尸从正面 / 背后打举盾的玩家、举盾中途才生效、卫道士铁斧破盾、劫掠兽撞盾眩晕和强击退、山羊空手 / 拿铁剑撞盾、玩家副手图腾、僵尸主手图腾），加 `--only skeleton_bow_shield`（骷髅从 5 格外射举盾的玩家，箭被挡下弹开；11 格外的箭从头顶落进包围盒、落点在玩家中心后面，两边都不挡），逐刻比血量、吸收、玩家随机源、用物品状态、两只手和耐久、盾牌冷却、三轴速度、效果、每只生物的吸收 / 主手 / 效果、冷却包和玩家自己的实体事件，除 12 处已知三角函数表末位差外 0 不一致。玩家 `HurtAnimation` 的偏角改成在 `double` 上减朝向再转 `float`（`ServerPlayer.indicateDamage`），朝向不是 0 时以前差一个末位。玩家受推的速度另由 `player_event_mob_push_player` 逐刻核对；`startUsingItem` 立即向观察者同步所用手上的物品，不更新刻末装备比较的基准。`ITEM_INTERACT_START` / `ITEM_INTERACT_FINISH` 游戏事件已接（换手键 F 照官方最后 `stopUsingItem`，吃喝、举盾都会停）；并行模式的近战由提交阶段借用玩家表，按受伤结果处理格挡反应；山羊撞盾由 `shield_goat_ram` / `shield_goat_ram_sword` 逐刻对拍（困难难度，空手和拿铁剑各一题：第二次 `applyItemBlocking` 拿没放大的攻击力，够上门槛才多扣一次耐久，盾牌分别少 4 和 19 点），包含格挡后减半的水平击退。`player_event_hurt_pvp_shield` 两题和暴击、横扫、疾跑攻击四题逐刻核对声音的种类、来源、坐标、音量和音高，音效种子不比。自定义 `death_protection` 按效果顺序处理 `teleport_randomly`、后续效果和 35 号事件，后续效果使用传送后的玩家随机源。**已知差异**　官方在受伤时当场传送；这里受伤借用拿不到区块，传送及后续效果在受伤结算收尾或当前实体 / 方块阶段交回区块时执行。同一阶段内的其他命中可能先看到原位置和传送前的效果，原版图腾不受影响。
- **流浪商人**：`/summon minecraft:wandering_trader`、刷怪蛋和 `WanderingTraderSpawner` 三种来源都接上了，`MobType::ALL` 扩到 65 种。实体沿用 `AbstractVillager` 的属性（20 血 / 0.5 移速 / 16 跟随）、成年 0.6×1.95、`DATA_UNHAPPY_COUNTER` 元数据、`Offers` / `Inventory` 存档、四项环境 / 受伤 / 死亡音效（交易中的叫声换成 `entity.wandering_trader.trade`）；`removeWhenFarAway` 恒假、`canBeLeashed` 恒假、`mobInteract` 在手持村民刷怪蛋 / 幼年 / 交易中落到通用交互，成年空手右键主手记 `TALKED_TO_VILLAGER`、按 buying → uncommon → common 三张交易集懒生成 9 笔交易后打开**和村民共用的** `MerchantMenu`（不是第二份实现）：标题 `entity.minecraft.wandering_trader`、等级 1 / 经验 0、`showProgressBar` / `canRestock` 均为假、不跑声望折扣；取结果格 `increaseUses`、压环境音、按 `rewardTradeXp` 撒 `3 + nextInt(4)` 经验球但不升级、不加村民经验，进度 `villager_trade` 的 `type` 是 `minecraft:wandering_trader`。夜里按 `isDarkOutside() && !isInvisible()` 开始喝隐身药水、白天按 `isBrightOutside() && isInvisible()` 喝牛奶；`updatingUsingItem` 的 32 刻里每 4 刻按 `Consumable.shouldEmitParticlesAndSounds` 用实体随机源取 4 个数发 `OverrideConsumeSound` 音效，喝完走 `PotionContents.forEachEffect` 挂真正的 `INVISIBILITY`（3600 刻）/ 牛奶 `ClearAllStatusEffectsConsumeEffect` 清全部效果，`isInvisible()` 共享标志位由 `updateInvisibilityStatus` 按 `effectsDirty` 刷新；`despawnDelay` 每刻 -1、交易中暂停，到 0 `discard()`；`DespawnDelay` / `wander_target`（可空 `BlockPos.CODEC`）按官方存档，读档时 `Age = max(0, Age)`。刷新器照 `WanderingTraderSpawner.tick`：每 1200 刻把 `spawnDelay` 减 1200，减到 0 重置 24000、把 `spawnChance` 从 25 按 +25 夹到 75，再按**加之前**的概率判 `nextInt(100)`；命中后 `nextInt(10)` 门、玩家附近 48 格内优先 `meeting` POI（村庄钟），10 次 `nextInt(2R)` 取落点、`ON_GROUND` + `MOTION_BLOCKING_NO_LEAVES`、2×3×2 空碰撞、`#without_wandering_trader_spawns` 群系、`SPAWN_WANDERING_TRADERS` 规则；生成时设 `despawnDelay=48000` / `wanderTarget` / `home=(target,16)`，两只行商羊驼在 4 格内落点并拴到商人。存档 `data/minecraft/wandering_trader.dat` 只有 `spawn_delay` / `spawn_chance` 两个 `optionalFieldOf` 字段，全服一份经 `GlobalPort` 提交、`SaveSession` 写盘；`tickDelay` 和 `LegacyRandomSource`（官方 `RandomSource.create()`）的内部种子是岛上的内存状态。对拍：`trade-oracle java` 加 4 题流浪商人交易生成（四个世界种子，三张集逐项比 `MerchantOffers.CODEC`），共 **1824 例 0 不一致**；`mob-oracle --only wandering_trader` 的 8 题刷新器逐刻场景（四个种子 × 规则开 / 关、24000 刻每 1200 刻比一次存档两字段）加商人与行商羊驼各一题官方 `saveWithoutId` 往返，除 12 处已知三角函数表末位差外 0 不一致，`--break-self-test wt_spawner_delay` / `wt_spawner_chance` / `wt_save` / `wt_save_target` 四处改坏都报不一致；`saved-data java` 用官方 `WanderingTraderData.CODEC` 复核 `wandering_trader.dat`；`cargo test -p mc-bamboo-game` 有从空手右键到取走结果的端到端单测。**逐刻对拍（第二轮）**：流浪商人现在带齐官方 `registerGoals` 的整张目标表（`FloatGoal`、两条 `UseItemGoal`、`TradeWithPlayerGoal`、对僵尸 / 唤魔者 / 卫道士 / 恼鬼 / 掠夺者 / 幻术师 / 僵尸疣猪兽的七条 `AvoidEntityGoal`、`PanicGoal`、`LookAtTradingPlayerGoal`、`WanderToPositionGoal`、`MoveTowardsRestrictionGoal`、`WaterAvoidingRandomStrollGoal`、`InteractGoal`、`LookAtPlayerGoal`）和 `Mob.createMobAttributes()` 的基础属性，目标选择器走和其它生物相同的 `serverAiStep` 隔刻相位（`(tickCount + id) % 2 == 0` 才整张表 tick，其余刻只跑 `tickRunningGoals`），不再每刻自己判喝水；`updateInvisibilityStatus` 挪到 `Entity.updateDataBeforeSync` 的同步阶段。`mob-oracle --only wt_` 覆盖八个开着 AI 的逐刻场景（夜里喝隐身药水、白天喝牛奶、`WanderToPositionGoal` 走向目标点且两只行商羊驼被拴着跟走、僵尸靠近时躲开、`despawnDelay` 到时商人和羊驼一起消失、玩家打开交易界面并完成一笔交易、羊驼保护商人、羊驼改拴给玩家），逐刻比位置 / 目标 / 状态效果 / 实体随机源 / 实体是否存在，除 12 处已知三角函数表末位差外 0 不一致；`--break-self-test wt_despawn`（倒计时多扣一次）/ `wt_invisibility`（不刷新隐身标志）/ `wt_trade`（交易不累加 `uses`）三处在生产代码路径里改坏，都报不一致。七个躲避目标都有对应生物；逐刻场景只覆盖躲僵尸；交易界面的标题、进度条、补货开关与 `menu java` 的村民菜单共用同一套包体但对流浪商人没有专属对拍题；`getRandomPlayer()` 已照官方用 `level.random.nextInt(players.size())` 抽一名玩家（单人 `nextInt(1)` 也照取），`PoiManager.find` 按段内桶序取首个钟，已逐步核对同距和拆放后顺序；`hasEnoughSpace` 查移动活塞实际形状，潜影盒开盖和闭合均占空间。已对照移动石块、缺失方块实体的活塞和潜影盒三种落点；`wandering_trader_spawner_` 已覆盖玩家、单钟、双钟和找不到落脚点的生成序列。
- **行商羊驼**：`/summon minecraft:trader_llama`、刷怪蛋和刷新器都能生成，`MobType::TraderLlama` 进 `is_equine()` 分组，继承羊驼的属性 / 尺寸 / 花色 / 力量 / 箱子 / 地毯 / 存档键、脚步声、`followLeashSpeed=2` 的拴绳跟随和 `entities/trader_llama` 战利品表；刷新器生成的两只强制成年（`Age=0`）并拴在流浪商人身上，`TraderLlama.doPlayerRide` 的「牵引者是流浪商人就不让骑」按通用交互里的 `can_be_leashed` / 乘客路径覆盖。`despawnDelay` 缺省 47999、存 `DespawnDelay`；每刻 `maybeDespawn` 在没被驯服、没拴到商人之外的东西、没被玩家骑、没锁龄、没要求持久时递减，到 0 解绳并 `discard()`；交易中的商人暂停自己的倒计时，羊驼照官方仍按自己的时钟走。目标表照 `TraderLlama.registerGoals`：先走完整羊驼表再追加 `PanicGoal(2.0)`（优先 1）；目标选择器追加 `TraderLlamaDefendWanderingTraderGoal`（优先 1）和针对僵尸 / 灾厄村民的两条 `NearestAttackableTargetGoal`（优先 2）。`MobType::is_llama()` 把行商羊驼和羊驼同样处理，所以和官方一样不进马的吃草取数分支（此前行商羊驼每刻的实体随机数取数次数和官方对不上，就是这个判定漏了它）。对拍：`mob-oracle --only wandering_trader` 的 `wanderingTraderSave` 一题用官方 `TRADER_LLAMA.saveWithoutId` → `load` → 再存一次，逐键比 `DespawnDelay` 和马科 / 通用存档键，0 不一致；刷新器的 Rust 单测确认两只羊驼成年、拴绳指向商人、商人 `despawnDelay=48000` / `home` 正确；`--break-self-test wt_save` 同时抓到商人 / 羊驼的 `DespawnDelay` 偏差。逐刻对拍覆盖跟随商人、随商人倒计时消失、改拴给玩家后保留，以及保护商人时的活动范围、视线和目标丢失。**已知限制**：针对僵尸 / 灾厄村民的两条目标和 `doPlayerRide` 的不可骑分支没有专属逐刻场景；`canDespawn` 里「已驯服」「间接乘客里正好一名玩家」两条照官方读驯服和乘客（单元测试覆盖）；`activity_breed_trader_llama` 和 `activity_mount_trader_llama_tame` 另测繁殖和驯服；羊驼的 `despawnDelay` 已照官方 `holder.getDespawnDelay()-1`：通过 `MobPublic.trader_despawn_delay` 按拴绳 uid 读商人的倒计时；实体基础刻先处理断绳，断绳后用自己的剩余倒计时。

- **僵尸村民**：`/summon minecraft:zombie_villager`、刷怪蛋和群系刷怪表（5 权重，夜里 / 暗处）都能生成。它继承 `Zombie` 的属性、目标、装备生成、幼年 / 鸡骑士、日晒和 `entities/zombie_villager` 掉落，另加 `VillagerData`（构造时随机职业、生成时按群系选品种）、`DATA_CONVERTING_ID` 19 / `DATA_VILLAGER_DATA` 20 / `DATA_VILLAGER_DATA_FINALIZED` 21 三项元数据，以及 `VillagerData` / `VillagerDataFinalized` / `Offers` / `Gossips` / `ConversionTime` / `ConversionPlayer` / `Xp` 存档键（可选键按官方 `storeNullable` 只在非空时写）。村民被僵尸一系（含溺尸的三叉戟）打死时按官方 `Zombie.killedEntity` 转化：困难必转、普通先在攻击者自己的随机源抽一次 `nextBoolean()`、简单不抽也不转；转化按 `ConversionParams.single(true, true)` 搬数据、跑 `Zombie.finalizeSpawn`、发 1026 号世界事件。主手金苹果且身上有虚弱时右键开始治疗：时长 `3600 + nextInt(2401)`，移除虚弱、按难度加力量、发实体事件 16；每刻先取一次 `nextFloat()`，`< 0.01` 时在坐标向零截断后各轴偏移 −4 到 +3 的 8×8×8 格里扫最多 14 个 `#speeds_up_zombie_villager_curing`（铁栏杆 / 床）方块，每个再取一次 `nextFloat() < 0.3` 决定多减一刻；到点变回村民、搬回全部数据、挂 200 刻反胃、发 1027 号世界事件和 `minecraft:cured_zombie_villager` 进度。转化中或有交易经验时不按距离消失。对拍：`mob-oracle --only zombie_villager` 14 个逐刻场景（普通 / 困难 / 简单感染、攻击者与村民分别静音、铁栏杆 / 床 / 无加速 / 无虚弱的治疗、装备保留与掉落、治愈折扣、日晒）和 1 题存档往返，0 新增不一致；`--break-self-test zv_no_roll` / `zv_no_weakness` / `zv_cure_radius` / `zombie_villager_save` 四处改坏都会报不一致；`mob-oracle --only zombie_villager_night` / `_day` 覆盖自然生成；`chunk-content java` 两题存档、`natural-spawn java` 的刷怪表、`advancement-trigger-oracle java` 的触发器判据都已接上。治疗成功时，村民会给施救玩家记下声望。治疗完成调离线版 `villager_ai::refresh_brain_offline` 重建大脑，照 `dropPreservedEquipment` 把带绑定诅咒的装备放进村民 8 格 `Inventory`（下标按 `EquipmentSlot.getIndex()`）、其余必掉的装备在原地掉出；感染按僵尸的位置和静音标志发等级事件 1026，治愈按患者的位置和静音标志发 1027（官方 26.3 这里不发游戏事件，音高由客户端算）。**已知限制**：日晒 oracle 的 Java 假世界没有天空亮度，只比实体类型和随机源，不真的点燃。致命转化抽签在攻击者的 `doHurtTarget` 里按 `public.health <= amount` 预判致死：若实际伤害被无敌帧 / 伤害冷却 / 抗性 / 吸收 / 抗火挡下（或并发驱动下血量在命中前被别人改动），Bamboo 会比官方多抽或少抽一次 `nextBoolean()`，攻击者后续随机序列可能错位；正常一路打死的情形（含逐刻对拍）逐位一致。

- **鹦鹉**（2026-11-22，分支 `op-misc`）：可用 `/summon minecraft:parrot` 或鹦鹉刷怪蛋生成，丛林按 `checkParrotSpawnRules`（脚下 `#parrots_spawnable_on` + 亮度 > 8）自然刷出。属性 6 血 / 0.2 移速 / 0.4 飞行速度 / 3 攻击，尺寸 0.5×0.9（眼高 0.54）；五种颜色（`DATA_VARIANT_ID` index 20，`Variant` 按官方旧版整数编码存盘），`canBeABaby` 为假、不繁殖。新增**飞行导航**：`FlyNodeEvaluator` 逐位移植（六向 + 十二个斜向邻居、`WALKABLE` 加一、飞行的路径类型规则），`FlyingPathNavigation` 的起点、临时位置、`getGroundY` 跳过和地表检查跳过，`FlyingMoveControl(10, false)`（空中用 `FLYING_SPEED`、每刻设 `noGravity`、`yya` 推竖直速度），`LivingEntity.travelInAir` 的 `omnidirectionalAirMover` 竖直空气阻力 0.91，`Parrot.aiStep` 的 `calculateFlapping`（含下落时 `delta.y *= 0.6`）和翅膀声。复用 `tame.rs`：`#parrot_food` 种子按 1/10 概率驯服（事件 7 / 6，吃食声音高取两次 `nextFloat`），主人按右键在站在地上时切换坐下；曲奇（`#parrot_poisonous_food`）中毒 900 刻并按玩家攻击结算 `Float.MAX_VALUE` 伤害（交互后由游戏层用 `MobInteraction::self_hurt` 落地）。每 400 刻按世界随机源抽一次模仿附近生物（20 格内、类型在 `MOB_SOUND_MAP` 里、非静音，取一只后按它的类型放模仿音），叫声每 1000 次抽一次从 42 条模仿音里挑；`ParrotWanderGoal` 的树桩落点（±3/±6/±3、树叶或原木上方两格空）和 `HoverRandomPos` / `AirAndWaterRandomPos` 的悬停落点都已接。对拍：`mob-oracle --only parrot` 4 例 860 刻 0 不一致（树桩闲逛、驯服与坐站、曲奇死亡含掉落和包、模仿僵尸叫声）；`--only natural_spawn` 734 例（`parrot_jungle=31`、`parrot_jungle_dim=0`）、`--only gen_spawn` 7000 例 0 不一致。**上肩已接上**：`LandOnOwnersShoulderGoal` 在冷却 100 刻、主人不是旁观者、没坐下且左右肩有空位、两只碰撞箱相交时，走官方 `setEntityOnShoulder` 把整只鹦鹉（`saveWithoutId` NBT）存进玩家的 `ShoulderEntityLeft` / `Right` 并 `discard()`；`DATA_SHOULDER_PARROT_LEFT/RIGHT`（OPTIONAL_UNSIGNED_INT，index 19/20）逐刻同步给客户端，玩家档 `ShoulderEntityLeft` / `Right` 存读往返（`player-data java` 2 用例）。`handleShoulderEntities` 每刻按 fallDistance>0.5 / 水 / 飞行 / 睡觉 / 细雪，上肩 20 刻后把鹦鹉从 NBT 造回世界；`mob-oracle --only parrot_shoulder` 的 9 个逐刻场景（跳起 / 落水 / 受伤 / 睡觉 / 细雪 / 飞行，以及接触水、细雪或飞行时不上肩，恢复后再上肩）在假世界里真跑 Bamboo 自己的 `LandOnOwnersShoulderGoal` → `Command::SetEntityOnShoulder` → 共享肩膀状态 → `respawnEntityOnShoulder` 生产链路，逐刻比左右肩品种、鹦鹉还在不在世界里和造回来的位置（跳起场景 0 场景差异，只有 12 处全局三角函数表差）；`--break-self-test shoulder_keep_entity` / `shoulder_no_fall` / `shoulder_swap` 三处改的是生产代码（上肩不移除 / 少一种离肩判据 / 左右肩反序）都能报不一致；`FollowMobGoal` 在 7 格搜索范围内选第一只可见异类生物，进入 3 格后停止追赶；`MOB_SOUND_MAP` 在官方是 `HashMap`，迭代顺序和按名字排序的表不同，每 1000 次叫声里选到的具体模仿音可能不一致；悬停落点按 `getViewVector(0)` 读取上一刻的头部朝向和俯仰角。`parrot_hover` 覆盖种子 906、没有树桩的 400 刻，逐刻比较注视、寻路、位移、随机源和包；飞行寻路在起点不可用且包围盒 `getSize() < 1.0` 时，从实体随机源逐个抽最多十个候选。对拍含起点堵塞、单面留空、完全封死，逐位比较路径和寻路后的随机数；上肩检查主人的旁观、飞行、接触水和细雪状态；`Parrot.getAmbientSound` 的世界随机源取数顺序和模仿判定的随机源都在，但没有和真实客户端核对过模仿音的听感；拴绳已建模（`canBeLeashed` 按官方覆盖）。
- **悦灵**（分支 `allay`）：`/summon minecraft:allay` 和悦灵刷怪蛋生成，`PathfinderMob` + `InventoryCarrier` + `VibrationSystem`。属性 20 血 / 0.1 飞行速度 / 0.1 移速 / 2 攻击，尺寸 0.35×0.6（眼高 0.35），`FlyingMoveControl(20, true)`（原地悬停）+ 复用鹦鹉的 `FlyingPathNavigation`。元数据 `DATA_DANCING` / `DATA_CAN_DUPLICATE` 两个连续布尔；每 10 刻回 1 血，跳舞时每 20 刻检查 `shouldStopDancing`，复制冷却每刻减一。大脑 `AllayAi`：三个常驻记忆（`LIKED_PLAYER` / `LIKED_NOTEBLOCK_POSITION` / `LIKED_NOTEBLOCK_COOLDOWN_TICKS`）、四个传感器（`NEAREST_LIVING_ENTITIES` / `NEAREST_PLAYERS` / `HURT_BY` / `NEAREST_ITEMS`）、`core` / `idle` 两个活动；`RandomStroll.fly(1)` 走 `AirAndWaterRandomPos.getPos(mob, 10, 7, -2, dir.x, dir.z, PI/2)` 的飞行随机落点（视角向量用 `LivingEntity.getViewYRot` 覆写后的头部 `y_head_rot_o`），`GoToWantedItem`（要能捡东西、`WALK_TARGET` 缺席、世界边界内）、`GoAndGiveItemsToTarget`（送给喜欢的玩家 / 音符盒、扔完设 60 刻捡物冷却）、`StayCloseToTarget`（`closerThan` 用 `tooFar=16`、`WalkTarget` 用 `close_enough=4`）、`SetEntityLookTargetSometimes(6, UniformInt(30,60))` 按官方优先级顺排。交互：手持物品右键成为喜欢的玩家并放 `ALLAY_ITEM_GIVEN`，空手右键收回物品（`ALLAY_ITEM_TAKEN`、把背包全扔出、擦掉喜欢的玩家）；跳舞 + `#duplicates_allays` + 能复制时用紫水晶碎片复制一只悦灵（两者 6000 刻冷却、实体事件 18、扣一片、播紫水晶钟声）。振动：`Allay$VibrationUser` 半径 16、眼睛位置，只认 `#allay_can_listen`（`NOTE_BLOCK_PLAY`），收到音符盒振动 → `hearNoteblock` 记 `GlobalPos` + 600 刻冷却；`Allay$JukeboxListener` 半径 10，`JUKEBOX_PLAY` / `STOP_PLAY` 控制跳舞（`setJukeboxPlaying(false)` 只在位置相同时停）。喜欢的音符盒在 1024 格内、同维度、仍是音符盒且冷却没过期时优先送物品（送到音符盒上方一格），否则擦记忆改送 64 格内生存 / 创造的喜欢玩家。存档：`Inventory` 列表、`listener`（`VibrationSystem.Data` CODEC）、`DuplicationCooldown`（写 `putLong`、读 `getIntOr 0`）。`mob-oracle --only allay` 四个逐刻场景（给玩家送物、音符盒改送点、唱片机跳舞、紫水晶复制）逐刻比大脑 / 位置 / 速度 / 朝向 / 跳舞与能复制标志 / 复制冷却 / 手持与背包物品数 / 玩家手持 / 生物与掉落物计数和两侧随机源，另比 `allay` 存档往返。飞行起点与鹦鹉、蜜蜂共用小体型候选逻辑，已对照随机源和逐节点路径；悦灵不在群系刷怪表里，可随前哨站和林地府邸生成。上述四个场景的逐刻对拍已经完成。
- **蜜蜂与蜂巢 / 蜂箱**（2026-11-23，分支 `bees`）：`MobType::ALL` 扩到 51 种（含 main 合入的蠹虫 / 末影螨 / 铁傀儡 / 雪傀儡），蜜蜂可用 `/summon minecraft:bee` 或刷怪蛋生成，**不在任何群系刷怪表里**，主要由树上的蜂巢放出。属性 10 血 / 0.6 飞行速度 / 0.3 移速 / 2 攻击、尺寸 0.55×0.5，复用鹦鹉的 `FlyingPathNavigation` 和 `FlyingMoveControl`（蜜蜂用 `FlyingMoveControl(20, true)`，寻路代价 FIRE / WATER / COCOA / FENCE = -1、WATER_BORDER = 16）；`DATA_FLAGS_ID`(18) 的翻滚 / 已蜇 / 有花蜜三位与 `DATA_ANGER_END_TIME`(19) 同步，`HasNectar` / `HasStung` / `TicksSincePollination` / `CannotEnterHiveTicks` / `CropsGrownSincePollination` / `hive_pos` / `flower_pos` 按官方存档。蜂巢 / 蜂箱有活的 `BeehiveBlockEntity`：`bees` 列表按 `Occupant.LIST_CODEC` 存读、逐刻加 `ticks_in_hive`，到点按「有花蜜 / 时间线 / 天气」放出蜜蜂、按 `nextInt(100)` 给 `honey_level` 加一（或加二）、出口碰撞 / 营火安抚 / 剪刀取蜜脾 / 玻璃瓶取蜂蜜 / 无精准采集挖掉放蜂都已接。`BEES_STAY_IN_HIVE` 按官方 `timeline/day.json` 的两条关键帧（由生成器导出 12542 / 23460 / 24000）加 RAIN / THUNDER 天气层求值，跨关键帧和下雨都进了逐刻对拍。世界生成的 `BeehiveDecorator` 放巢时把 2–3 只 `Occupant.create(nextInt(599))` 写进方块实体 NBT，走 main 已有的生成期方块实体交付路径；首次读盘由 `archive::block_entity` 造回活实例。对拍：`mob-oracle --only bee` 6 例（白天出巢、夜晚 / 下雨留巢、带蜜回巢加蜜、满蜜、营火安抚取蜜）逐刻比巢里每只蜂的计数、蜜等级、放出数、世界随机源，0 不一致；`--break-self-test bee_clock` / `bee_honey` 两处改坏都能抓到；`block_entity_resave` / `chunk-content` 覆盖蜂巢 NBT，`oracle java --weather clear` 0 失败。蜜蜂的目标集已按官方字节码实现（`bee_goals.rs`）：`BeeAttackGoal`、`BeeEnterHiveGoal`、`ValidateHive/FlowerGoal`、`BeePollinateGoal`（找花、悬停、400 刻采粉）、`BeeLocateHiveGoal`、`BeeGoToHiveGoal`、`BeeGoToKnownFlowerGoal`、`BeeGrowCropGoal`（作物 / 甜浆果 / 洞穴藤蔓）、`BeeWanderGoal`（复用鹦鹉的飞行随机落点）、`BeeHurtByOtherGoal`、`BeeBecomeAngryTargetGoal`，加繁殖 / 诱惑 / 跟随父母 / 漂浮。`Bee.doHurtTarget` 用 `sting` 伤害类型、按难度给 POISON（普通 10 秒 / 困难 18 秒）、置 `HasStung`、停怒并按 `nextInt(clamp(1200 - timeSinceSting, 1, 1200))` 抽签死亡；放出巢里的蜂时给 4 格内无目标的蜂设成玩家目标。精准采集改读官方 `PREVENTS_BEE_SPAWNS_WHEN_MINING` 附魔标签。`mob-oracle --only bee_ai` 8 例（采蜜、回巢、授粉、蜇人、跟随拿花的玩家、愤怒、带蜜、诱惑）逐刻比花蜜 / 已蜇 / 计时 / 愤怒 / 血量 / 随机源，0 不一致；`--break-self-test bee_ai` / `bee_ai_anger` / `bee_clock` / `bee_honey` 都能抓到。放出蜜蜂的两段独立逻辑照官方拆开：`emptyAllLivingFromHive` 用本次取蜜 / 挖巢的玩家本身、按玩家到每只蜂的 4 格距离设目标或（营火安抚时）400 刻不准进巢；`BeehiveBlock.angerNearbyBees` 另取 8/6/8 盒内无目标的蜂，每只按世界随机源 `nextInt(玩家数)` 抽一个玩家设目标（只有一个玩家也照取）。`mob-oracle --only bee_release` 4 例（一 / 两名玩家取蜜、营火取蜜、挖掉蜂巢）逐刻比每只蜂的目标、倒计时和世界随机源，0 不一致；`--break-self-test bee_release` 少取一次随机数能抓到。`BeeLocateHiveGoal` 现在走 `PoiManager.getInRange(#bee_home, 20, ANY)`（精确 / 并行驱动分别读本岛 `PoiStore` 当前状态和本刻开始快照，按 `blockPosition().distSqr(pos)` 稳定排序、用 `BeehiveBlockEntity.isFull()` 过滤满巢），不再是按区块段调色板逐格扫。`mob-oracle --only bee_locate` 4 个逐刻场景（复用 NoAI 夹具，不跑真目标链 / 寻路）逐刻比整张有序候选表：POI 遍历序、满巢过滤换巢、等距并列、整数距离排序，0 新增不一致；`--break-self-test bee_locate_float_sort` / `bee_locate_no_filter` / `bee_locate_radius19` 三处改坏（排序改回浮点、漏满巢过滤、半径 20 改 19）都能抓到。官方 `PoiSection.byType` 的键是 `Holder.Reference`（identity hash），多类型段内键序每次 JVM 都不同、不可复现，所以 `bee_locate` 的并列场景只用单一 POI 类型（见 `docs/villager-plan.md` 偏差 1）。`bee_full_` 六个场景开着 AI 逐刻比较进出巢、授粉和催熟、换巢、整群激怒以及夜晚和下雨时回巢。`bee_decor_` 在区块边缘放置高桦树和大型橡树，核对蜂巢位置、方块状态、住户类型、停留时间、存档读回和随机源末态，包含没有空间挂巢的情况。
- **羊**：可用 `/summon` 或羊刷怪蛋生成；自然生成颜色按群系权重（含 1/500 粉色），剪刀剪毛按 `shearing/sheep` 战利品表掉 1–3 团羊毛并扣剪刀耐久，染料染色，`EatBlockGoal` 吃草让草方块变泥土并长回羊毛（幼年加速长大），繁殖按合成配方混色、混不出时按世界随机源选一方；死亡按颜色和剪毛状态选子战利品表；`Sheared` / `Color` 存盘，羊毛字节同步。脚下有矮草（`edible_for_sheep`）时先吃矮草（`mob-oracle` 的 `sheep_eat_plant`）；`mobGriefing` 关掉时方块不变，但羊照样长回羊毛、幼年加速（`sheep_eat_no_grief`）。`EatBlockGoal` 吃完照 `Mob.ate` 发 `EAT` 游戏事件（这里不发 `SHEAR`），玩家剪毛时羊发以玩家为来源的 `SHEAR`。发射器可剪前方成年且有毛的羊，成功时扣剪刀耐久并发 `SHEAR`。
- **鸡**：可用 `/summon` 或鸡刷怪蛋生成；花纹和叫声变种、构造时的下蛋计时（`6000 + nextInt(6000)`）、按 `gameplay/chicken_lay` 礼物表按花纹下（蓝 / 棕）蛋、缓慢下落、种子繁殖和 `EggLayTime` / `IsChickenJockey` 存盘。玩家右键和发射器都能扔出鸡蛋（含蓝 / 棕蛋）；玩家每次扔蛋按物品种类计一次 `ITEM_USED`，创造模式照计，当前只在会话内累计。命中时对生物打 0 点 `thrown` 伤害（有击退），按蛋自己的随机源 1/8 孵小鸡、其中 1/32 孵四只，小鸡按蛋的花纹组件定花纹、从零尺寸找空位放下；发射器扔蛋那一刻的位置、速度、散布和剩余物品与官方逐位一致（`mob-oracle` 的 `egg_dispense` / `egg_dispense_up`）；玩家扔的蛋打中动物时记下 `lastHurtByPlayer`、动物恐慌逃跑，和官方逐刻一致（`egg_hit_cow_owned`）。鸡骑士按 5% 生成并骑在鸡上（见「生物骑乘」），`IsChickenJockey` 按实际状态存盘；扇翅膀照 `processFlappingMovement` 按 `flyDist` 越过 `nextFlap` 时发 `FLAP` 游戏事件。下蛋礼物表有产物时才取音高、播放声音和发出放置事件。空表也重排计时（`chicken_lay_empty` 逐刻核对）。扔出的鸡蛋：首刻照 `handleFirstTickBubbleColumn` 先吃一次碰撞箱里的气泡柱；撞到方块走 `onProjectileHit`（标靶、钟、紫颂花等），命中后发 `PROJECTILE_LAND`，首刻按主人发 `PROJECTILE_SHOOT`；打中下落方块照 `FallingBlockEntity.hurtServer` `markHurt`；水体熄火和所有实体共用 `checkInsideBlocks` 的扫掠流体判定（按这一格流体高度建盒，进出水在同一刻也算），`applyEffectsFromBlocks` 末尾淋雨也灭火；孵化找空位按 1e-7 容差合并坐标，从低到高逐层扫描，先取连续的 Z 段，再沿 X 和 Y 扩展成盒子，同距时保留第一个盒子的最近点。雪球、末影珍珠和附魔之瓶走同一条通用投掷物实体管道（玩家右键也能扔，见「铁傀儡和雪傀儡」一节和「投掷药水、附魔之瓶和区域效果云」一节）；喷溅 / 滞留药水另有自己的实体。


- **生物骑乘**：生物骑生物按官方 `Entity.startRiding` / `stopRiding` / `rideTick` / `positionRider`：乘客每一刻由载具驱动（`commonTick + rideTick`，位置取载具位置加载具的 `PASSENGER` 附着点、减去乘客自己的 `VEHICLE` 附着点，附着点数值按 `EntityTypes` 注册表里的位模式），载具的乘客名单和乘客的 `vehicle` 双向维护，下车给 60 刻冷却；载具死亡、被移除或关系断开时乘客当场摘下，生物乘客停在原地，玩家按 `getDismountLocationForPassenger` 落位（都走同一套 `stopRiding` / `removePassenger`）。`ServerLevel.tickPassenger` 的 uid 顺序也照做：乘客的 `checkDespawn` 排在它的 `rideTick` 之后；载具由生物乘客控制时（不在 `#non_controlling_rider` 里）`Mob.updateControlFlags` 关掉 MOVE/JUMP/LOOK；同载具的实体不互相推。乘客不单独成行：存档按 `Passengers` 嵌在载具 NBT 里、乘客 `Pos` 用载具的 x/z 加自己的 y，读档递归 `startRiding(force)`；网络的 `set_passengers` 在配对时按「自己有乘客发自己、自己在骑发载具」两个方向发。拆岛时整组载具和乘客一起搬，加调试不变量检查。蜘蛛骑士（1%）、鸡骑士（5%）和尸壳的骆驼尸壳骑士（10%，载两名乘客）按 `finalizeSpawn` 的取数顺序生成并骑上，骷髅陷阱马的 1+3 名骑士也接上了 `startRiding`；骆驼覆写 `canAddPassenger` 后能带两名乘客。控制载具的骑手（生物乘客且不在 `#non_controlling_rider` 里）按官方 `Mob.getNavigation()` / `getMoveControl()` 借**载具**的导航和移动控制：两个 getter 经 `getControlledVehicle()` 一路转到载具链顶端，骑手的目标和寻路写进载具的导航从而驱动载具，移速、步高和寻路代价都用载具自己的；`getJumpControl()` / `getLookControl()` 不转交、仍用骑手自己的字段。`Mob.serverAiStep` 里 `navigation.tick()` / `moveControl.tick()` 用的是字段而不是 getter，借导航时临时换回骑手自己闲置的那两份各 tick 一次，大脑与控制段仍看载具的导航。载具被生物乘客控制时 `Mob.updateControlFlags` 关掉自己的 MOVE/JUMP/LOOK 目标，靠借来的路径经 `travel` 走动；弓骷髅的 `RangedBowAttackGoal` strafe 分支额外让 `getControlledVehicle()` 的载具 `lookAt` 目标，`AbstractSkeleton.rideTick` 把载具的 `yBodyRot` 抄给骑手。骷髅马 / 僵尸马没上鞍被生物骑时 `AbstractHorse.getControllingPassenger()` 回落到 `Mob` 版（骑手就是控制乘客），载具朝向不跟骑手、`tickRidden` 那支不走，乘客的 PASSENGER 附着点是注册的 `1.31875f` 而不是马的身高 1.6。精确驱动和并行驱动都在乘客 tick 前后借入 / 写回共享导航、移动控制与载具朝向，读写顺序照现有骑乘，逐位一致（有单测）。对拍：`mob-oracle` 的 `spider_ride_chase`（弓骷髅骑蜘蛛追玩家并射箭）、`zombie_ride_melee`（幼年僵尸骑鸡追玩家近战）、`skeleton_horse_ride_chase`（持弓骷髅骑没上鞍的骷髅马追玩家并射箭，覆盖马科和蜘蛛 / 鸡不同的 `travel` / `tickRidden` 路径）、`spider_ride_dismount`（第 20 刻下马后各自用回自己的导航）逐刻比骑手和载具的位置、速度、朝向、寻路目标和随机源，0 不一致（Java 侧还断言马真的位移、借到路径、锁定玩家并射出箭）；`ride_bow` / `ride_baby` / `camel_husk_ride` / `ride_nav`（丢掉马借来的路径）四处改坏都报不一致。玩家控制的载具（马 / 猪 / 骆驼）走 `travelRidden`，位置由客户端 `move_vehicle` 给，不在这条借导航链里；`#non_controlling_rider` 里的史莱姆、岩浆怪和硫磺方块怪都已建模。玩家骑手和生物乘客已共用这一份 `passengers` 名单：玩家侧的 `Riding.vehicle` 与名单双向一致，`getFirstPassenger` / `getControllingPassenger` 都从名单算；载具死亡、被移除、`/ride <目标> dismount` 或下车时走同一套 `stopRiding`（玩家按 `getDismountLocationForPassenger` 落位、生物停原地，`set_passengers` 按名单变化发一次）；`/ride <目标> mount <载具>` 按官方 `RideCommand` 的 `startRiding(force)` 建立同一份名单；骑着东西下线时根载具连整棵乘客树写进玩家档的 `RootVehicle`（含 `Attach`），上线读回重新骑上，只有一名玩家乘客时载具从世界移除；拆岛把「载具 + 玩家骑手」当成不可分的一组；`/data get entity` 按 `Entity.saveWithoutId` 带嵌套 `Passengers`。乘客（玩家或生物）眼睛进水（不是气泡柱）、载具在 `#dismounts_underwater`（马、驴、骡、僵尸马、骆驼、羊驼、行商羊驼、猪、鸡、蜘蛛、劫掠兽、炽足兽、快乐恶魂）里时，照 `LivingEntity.baseTick` 自己 `stopRiding`，能在水下呼吸也一样（单元测试覆盖）。
- **鱿鱼 / 发光鱿鱼**：可用 `/summon` 或刷怪蛋生成，也会自然生成（鱿鱼 `WATER_CREATURE`：`IN_WATER` 落点 + 海平面下 13 格以内、下面是水、上面是水方块；发光鱿鱼 `UNDERGROUND_WATER_CREATURE`：海平面下 33 格以下、原始亮度 0、这一格是水方块；组里第二只起 5% 幼年）。10 点血；按触手节拍游动（两个不占标志位的目标只写移动向量，`travel` 只是 `move`），不吃水流；离水每刻掉 1 点氧气，到 -20 受 2 点溺水伤害；被生物（含玩家）打到时喷墨（喷墨声 + 30 个 `squid_ink` / `glow_squid_ink` 粒子包，发给 32 格内的玩家）并逃离攻击者，发光鱿鱼再变暗 100 刻（`DarkTicksRemaining` 存盘并同步）；死亡按 `entities/squid` / `entities/glow_squid` 掉墨囊 / 荧光墨囊，被玩家打死给 1–3 点经验。逐刻对拍见 `mob-oracle --only squid` / `--only glow`。刷怪蛋对着鱿鱼 / 发光鱿鱼用照 `Mob.interact` → `checkAndHandleImportantInteractions` → `SpawnEggItem.spawnOffspringFromSpawnEgg`：物品 `entity_data` 的类型等于这只的类型才在父母位置生一只同类型幼崽（`getBreedOffspring` 的 `create(BREEDING)`，不跑 `finalizeSpawn`、朝向清零、年龄 -24000、套上物品的 `custom_name` / `custom_data`），生存模式扣一枚，并在父母位置发 `ENTITY_INTERACT` 游戏事件；这一支在拴绳分支之前，所以拴在玩家身上的鱿鱼不会被解开；别的刷怪蛋返回 `PASS` 往下走。`mob-oracle --only squid_egg` / `glow_squid_egg` 七个场景（同种、发光、牛蛋 / 发光蛋反例、带名字和自定义数据、创造模式、拴着）逐项比结果、剩余数量、拴绳、游戏事件、世界随机源和幼崽存档。已知限制：拴绳的 `canBeLeashed` 已按官方覆盖（鱿鱼可拴）；对着水面用（`SpawnEggItem.use` 的流体射线）已接，在水里那一格直接生成；鱿鱼的 `MovementEmission.EVENTS` 照官方只发 `SWIM` / `STEP` 游戏事件、不放声音；`laser_prey_` 在没有玩家的水渠里逐刻核对守卫者选中鱿鱼、发光鱿鱼和美西螈，直到光束命中、猎物掉血；美西螈的 `AxolotlAttackablesSensor` 会把水里的鱿鱼 / 发光鱿鱼当捕猎目标（`#axolotl_hunt_targets`），`axolotl_ai_hunt_squid` 已逐刻覆盖捕猎直至鱿鱼死亡；非生物来源的伤害照官方 `Squid.hurtServer` 返回假（不喷墨）。
- **蝙蝠**（分支 `cl-ambient`，2026-11-22）：`AmbientCreature` 一支，可用 `/summon` 或刷怪蛋生成，也会自然生成（`AMBIENT`：`ON_GROUND` 落点，在 `WORLD_SURFACE` 高度图之下、世界随机源 `nextBoolean` 为假、亮度不超过 `nextInt(4)`、脚下在 `#bats_spawnable_on` 里；26.3 已经没有万圣节窗口和海平面条件）。6 点血；没有目标也不寻路：倒挂时头上不是导体或 4 格内有看得见的玩家就起飞（世界事件 1025），飞行时朝随机方块加速、竖直速度每刻乘 0.6，1/100 且头上是导体时重新倒挂并钉在方块下面；倒挂时四次里三次不叫，音量 0.1、音高 ×0.95；不推人也不被推、没有摔落伤害、没有脚步声；受伤先醒过来；`BatFlags` 存盘、标志字节同步。`mob-oracle --only bat`（4 例 2424 刻）和 `--only bat_spawn`（24 例 96 刻）0 不一致。开始倒挂时坐标先贴顶，碰撞箱保留到下次移动；自身刻后到达的击退标记在紧随的跟踪同步中消费。
- **幻翼**（分支 `cl-ambient`，2026-11-22）：官方 `Phantom`（`Mob implements Enemy`，不是 `Monster` 也不寻路），可用 `/summon minecraft:phantom` 或幻翼刷怪蛋生成；白天在露天会像亡灵一样着火（`#burn_in_daylight`），被玩家打死给 5 点经验、按 `entities/phantom` 掉幻翼膜。20 点血、跟随 16；`size` 0–64 存档并同步，尺寸按 `1 + 0.15 * size` 缩放（眼高一起缩放），攻击力基础值 `6 + size`（`setPhantomSize(0)` 不触发更新，所以大小 0 的幻翼仍是 2 点攻击；大小变了时 `getAttribute(ATTACK_DAMAGE)` 建实例，存档写这一条，`entity-oracle` 的 `phantom_size` / `phantom_size_default`）。AI 照官方四个目标：目标选择器每 60 刻扫描一次 64 格内、碰撞箱外扩 (16, 64, 16) 的玩家（按 Y 从高到低，`forCombat`），`PhantomAttackStrategyGoal` 把锚点放到目标头上 20–39 格（低于海平面时改到海平面上一格）、倒数 5 刻后转入俯冲并按 `(8 + nextInt(4)) * 20` 折半排下一次，放 `entity.phantom.swoop` 音效；`PhantomSweepAttackGoal` 朝目标身体中间飞，0.2 格接触就咬一口（攻击力、世界事件 1039），撞墙或刚受伤也回到盘旋；`PhantomCircleAroundAnchorGoal` 每刻以 15° 绕锚点转，距离 5–15、高度 -4..5，350 / 250 / 450 折半的随机重抽，到点或上下被方块挡住时重选。`PhantomMoveControl` 每刻最多转 4°、速度在 0.1 / 1.8 / 0.2 之间逼近，速度往新方向混合 20%，`travel` 是 `travelFlying(0.2)`：水 0.8、岩浆 0.5、空气 0.91，没有重力。**幻翼刷怪器**（`PhantomSpawner`，主世界每刻）：`spawnMobs` / `spawnMonsters` / `spawnPhantoms` 都开、`nextTick` 倒数到 0（`(60 + nextInt(60)) * 20`）后，夜里 / 雷暴或没有天空光、非旁观者、海平面以上且看得见天、区域难度大于 `nextFloat() * 3`、`clamp(TIME_SINCE_REST, 1, MAX)` 的 `nextInt` 至少 72000，才在玩家头顶 20–34 格、水平 ±10 格找一个空位，按 `1 + nextInt(difficulty + 1)` 只数逐只生成并 `finalizeSpawn`（锚点头上 5 格、大小 0）。`TIME_SINCE_REST` 补了最小实现：不睡觉每刻 +1（int 环绕）、入睡清零、死亡清零；现在按官方写进 `stats/<uuid>.json`、重进读回（见计分板一节的统计存档）。`mob-oracle --only phantom`（4 个刷怪器场景 + `phantom_hunt` 盘旋 / 俯冲 / 咬中 + `phantom_burn` 白天着火，6 例 534 刻）0 不一致；两个改坏确认（刷怪器整段不跑、出生点高一格）都能抓到。全量 `mob-oracle` 1841 例 190745 刻、`--only natural_spawn` 746 例 2984 刻，0 不一致。对拍还暴露并修了一个公共同步问题：`Entity.push` 推开自己那一半时官方置 `needsSync`，Bamboo 之前只改速度；现在生物互推的两半都会置位（不改变推开的位移）。幻翼怕猫见「猫」一节。已知限制：多岛模式由主控统一推进主世界倒数和抽取间隔，各岛在原刷怪阶段处理本地玩家；慢岛错过的到期刻不补刷，多岛的抽签随机源独立于岛内随机刻；客户端专用的扇翅音效、`MYCELIUM` 粒子和 `isFlapping` 不在服务端；`moveTargetPoint` / `attackPhase` / `PhantomMoveControl.speed` 不存档（官方也不存）。
- **鳕鱼 / 鲑鱼 / 热带鱼 / 河豚**：`WaterAnimal` → `AbstractFish` 一支，可用 `/summon` 和刷怪蛋生成，并会自然生成（`WATER_AMBIENT`：`IN_WATER` 落点 + 海平面下 13 格内、下面是水、上面是水方块；热带鱼在繁茂洞穴仍要求上下水，但不限海平面高度）。3 点血；水下用 `WaterBoundPathNavigation`（`SwimNodeEvaluator`，不允许跃出水面），`FishMoveControl` 每刻上浮 0.005、速度按 0.125 插值；`travelInWater` 推进 0.01、乘 0.9、没有目标时每刻下沉 0.005；离水落在方块上会扑腾（`cod.flop` 等，取两次 `nextFloat` 定音高）并重设 `needsSync`；氧气按 `WaterAnimal.handleAirSupply` 掉，到 -20 受 2 点溺水伤害。目标：0 惊慌、4 `RandomSwimmingGoal`（`BehaviorUtils.getRandomSwimmablePos`，最多 11 次抽点）、5 `FollowFlockLeaderGoal`（成群）；河豚多一个 1 `PufferfishPuffGoal`。鲑鱼的花纹（small / medium / large，权重 30/50/15）按尺寸缩放并同步、存 `type`；热带鱼的花纹打包值（低 16 位花纹、16–23 底色、24–31 花纹色，22 个常见组合由官方导出）按组共享、存 `Variant`；河豚 `PuffState` 0/1/2 决定尺寸、膨胀时蜇附近生物（1+状态点伤害 + 60×状态刻中毒）并存 `PuffState`；河豚没有叫声（`makeSound(null)` 不取音高随机数）。鱼群按 `FollowFlockLeaderGoal` 跟随同种的领头鱼（8 格内、最多到各自的 `getMaxSchoolSize`）。自然生成按官方 `getMaxSpawnClusterSize`（鳕鱼 / 热带鱼 8、鲑鱼 5、河豚 8）和 `TropicalFish.isMaxGroupSizeReached`（单条不成群时一组只出这一条）收尾；`WATER_AMBIENT` 的 `canSpawnFarFromPlayer` 为假（离玩家超过 64 格不刷），鱼不是 `Animal` 所以 `getWalkTargetValue` 取 0。桶装（`Bucketable`）：拿水桶右键活鱼会放 `item.bucket.fill_fish`、把鱼从世界拿掉并换给玩家对应的鱼桶，`bucket_entity_data` 存 `NoAI` / `Silent` / `NoGravity` / `Glowing` / `Invulnerable` / `PersistenceRequired` / `Health`，鲑鱼的 `salmon/size`、热带鱼的三个花纹组件另存；倒鱼桶先放水源再按 `MobBucketItem.spawn` 放出 `FromBucket = true` 的鱼（朝向取 `level.random`，`finalizeSpawn` 用 `BUCKET` 原因，再套组件和 `loadFromBucketTag`），发射器倒鱼桶同样会生成鱼。逐刻对拍见 `mob-oracle --only cod` / `salmon` / `tropical` / `puffer` / `natural_fish`。鱼会在 8 格内躲避玩家（优先级 2）。鳕鱼、鲑鱼和热带鱼的首次跟群倒计时在构造时抽取，和后续搜索都用 `reducedTickDelay(200 + nextInt(200) % 20)`，对拍逐刻比较倒计时；膨胀的河豚会蜇伤接触的玩家并施加中毒；水花声（`entity.fish.swim`）现在和其他生物一样按体积发 `ClientboundSoundPacket`。
- **海豚 / 美西螈**（分支 `op-water`，2026-11-21）：海豚是 `AgeableWaterCreature`（`AgeableMob` 但不是 `Animal`），美西螈是 `Animal` + `Bucketable`，都可用 `/summon` 和刷怪蛋生成，也会自然生成（海豚 `WATER_CREATURE`：和鱿鱼同源的 `checkSurfaceAgeableWaterCreatureSpawnRules`，`IN_WATER` 落点、海平面下 13 格以内、下面是水、上面是水方块；美西螈 `AXOLOTLS` 类别：`IN_WATER` 落点、脚下是 `axolotls_spawnable_on` 黏土，`checkSpawnObstruction` 只剩 `isUnobstructed`、不查液体）。海豚 10 血 / 1.2 移速 / 3 攻击，满氧气 4800、`handleAirSupply` 覆写成空（氧气走 `LivingEntity.baseTick`）、`increaseAirSupply` 直接回满；`SmoothSwimmingMoveControl` + `SmoothSwimmingLookControl` + `WaterBoundPathNavigation`（`allowBreaching = true`，唯一能跃出水面的水生生物）；`travelInWater` 是 `moveRelative` + `move(SELF)` + ×0.9，没有攻击目标时每刻下沉 0.005；`Dolphin.tick` 在 `super.tick()` 后管湿度 `Moistness`（2400，在水里 / 雨里回满，否则每刻减一、到 0 受 1 点 `dry_out`）、`isNoAi()` 把氧气回满、离水着地扑腾（两个 `nextFloat` 定水平速度、一个定 `yRot`、置 `needsSync`）。美西螈 14 血 / 1.0 移速 / 2 攻击 / 台阶高 1，满氧气 6000，`handleAirSupply` 在水里 / 雨里回满、否则 `preTick - 1`、到 -20 归零并受 2 点 `dry_out`，两栖寻路（`AmphibiousPathNavigation`）、`travelInWater` 没有重力项；五花色（0 lucy / 1 wild / 2 gold / 3 cyan / 4 blue 稀有），`finalizeSpawn` 从世界随机源抽两个常见花色作组数据、再抽一个给这一只，一组第三只起是幼年、`BUCKET` 原因直接返回；`hurtServer` 按官方短路判定置 `PLAY_DEAD_TICKS = 200`，`customServerAiStep` 映射成 `playingDead` 元数据，叫声水里 `idle_water` / 水外 `idle_air`、装死时不叫；装桶走 `Bucketable`（`item.bucket.fill_axolotl`，`bucket_entity_data` 存 `Variant` / `Age` / `AgeLocked`，有捕猎冷却时再存剩余刻 `HuntingCooldown`），倒桶 / 发射器放出 `FromBucket = true` 的美西螈；喂热带鱼桶按 `Axolotl.usePlayerItem` 交回一个水桶（生存模式扣掉桶里的鱼，创造模式手里不变）。海豚 `GotFish` / `Moistness`、美西螈 `Variant` / `FromBucket` 存盘并同步（`GOT_FISH`(18) / `MOISTNESS_LEVEL`(19)、`DATA_VARIANT`(18) / `DATA_PLAYING_DEAD`(19) / `FROM_BUCKET`(20)）；拿鱼右键海豚：幼年加速长大、成年置 `gotFish`，消费一条鱼。死亡按 `entities/dolphin` / `entities/axolotl` 掉战利品表，经验按 `Animal` / `AgeableWaterCreature.getBaseExperienceReward`（`1 + nextInt(3)`）。逐刻对拍：`mob-oracle --only dolphin` / `--only axolotl`（海豚 4 场景 804 刻、美西螈 4 场景 804 刻，两边设 `NoAI`、同一实体随机源种子，逐位比位置 / 速度 / 朝向 / 随机源 / 氧气 / 年龄 / 着地 / 在水里 / 各自元数据 / 尺寸 / 世界随机源，0 不一致；海豚场景还逐字比官方 `goalSelector` 注册表：每个目标的优先级、类名、标志位掩码，14 个目标与 `targetSelector` 的次序一致），`--break-self-test water_mob` 故意改坏 `gotFish` / `playingDead`、`--break-self-test dolphin_goals` 清空海豚目标注册表都能被抓到；自然生成夹具 `dolphin_ocean` / `axolotl_lush` 在 `mob-oracle --only natural_spawn` 里比类型、坐标、朝向、幼年、花色和随机源，0 不一致。官方 `Dolphin.registerGoals` 的十四个目标（`BreathAirGoal`、`TryFindLiquidGoal`、引路去宝藏的 `DolphinSwimToTreasureGoal`、给玩家海豚恩惠 `DOLPHINS_GRACE` 的 `DolphinSwimWithPlayerGoal`、`RandomSwimmingGoal`、`RandomLookAroundGoal`、`LookAtPlayerGoal`、`DolphinJumpGoal`、`MeleeAttackGoal`、`MoveToItemGoal`、`PlayWithItemsGoal`、跟船 / 鹦鹉螺的 `FollowPlayerRiddenEntityGoal`、躲守卫者的 `AvoidEntityGoal`）和 `targetSelector` 的 `HurtByTargetGoal` 已建成真目标（`dolphin.rs` / `dolphin_goals.rs`，优先级、类名、标志位、注册次序照官方；`DolphinJumpGoal` 继承 `JumpGoal` 锁 MOVE|JUMP），不再是 `Unavailable` 占位。`canUse` / `canContinueToUse` / `start` / `tick` 按官方翻译。两条 `FollowPlayerRiddenEntityGoal`（船、鹦鹉螺）读 5 格内载具的控制者和玩家的 `lastKnownSpeed`：先游到玩家身后一格下方，近于 4 格后改朝玩家朝向前方 10 格游，远于 12 格再追回来；`TryFindLiquidGoal` 按 `blockPosition()` 那格的流体判水。引路去宝藏照 `DolphinSwimToTreasureGoal`：吃过鱼后 `start` 排一个 `findNearestMapStructure(#dolphin_located, blockPosition(), 50, false)` 请求，游戏层拍下这座岛已加载区块存的结构，在后台线程（`dolphin-treasure`，第一次有海豚找时才起）算完填回海豚自己的结果格；收到位置时广播实体事件 38，再按 `DefaultRandomPos.getPosTowards`（16×1、π/8，再 8×4、π/2，不是可游的水再 8×5）一段段游过去，到 4 格内或找不到落点就停下、清掉 `gotFish`。和官方的差别：官方在 `start` 里同步算，这里结果晚一刻以上才到，等的时候目标照常占着；没加载、只在磁盘上的区块按生成器重算起点（和 `/locate` 一样）。`dolphin_treasure_` 逐刻覆盖游向宝藏、目标已在近处和查找失败；躲守卫者已换成真 `AvoidEntityGoal(Guardian, 8.0, 1.0, 1.0)`（`mob-oracle --only attack_target_dolphin_guardian` 逐刻比目标表中的 `avoiding` 状态）。`mob-oracle --only attack_target_dolphin_guardian` 用两刻真跑目标链，逐刻比 `AvoidEntityGoal` 是否在跑（两侧读各自的 `running` 标志）、位置 / 速度 / 血量 / 目标，并断言守卫者不把海豚设为目标（`GuardianAttackSelector` 只认玩家 / 鱿鱼 / 美西螈）；`water_mob` 的 NoAI 夹具只核对注册表与 NoAI 分支。跃水（`DolphinJumpGoal`）与呼吸换气（`BreathAirGoal` / `TryFindLiquidGoal`）虽是真实逻辑，也未和官方逐刻比较。海豚在水里自由游动超过两刻后的竖直速度有 Java / Rust `Math` 末位差（浮力项），所以场景只取前两刻并记入已知限制。美西螈官方用 Brain（`AxolotlAi`）驱动、没有 `goalSelector`，Bamboo 现在按官方挂了大脑（`axolotl/ai.rs`）：五个传感器（`NearestLivingEntitySensor`、`AdultSensor`、`HurtBySensor`、`AxolotlAttackablesSensor`、`TemptingSensor`，顺序照 `BRAIN_PROVIDER`）和四个活动（`core` / `idle` / `fight` / `play_dead`，优先级、行为表、进入条件、退出时清的记忆照 `AxolotlAi`）；捕猎走 `AxolotlAttackablesSensor`（8 格内、在水里、`#axolotl_always_hostiles` 或没有 `HAS_HUNTING_COOLDOWN` 时的 `#axolotl_hunt_targets`）→ `StartAttacking` → `FIGHT`（`StopAttackingIfTargetInvalid`、`SetWalkTargetFromAttackTargetIfTargetOutOfReach`、`MeleeAttack(20)`、繁殖时清目标）→ 打中走 `Mob.doHurtTarget`；退出战斗时 `updateActivity` 记 2400 刻捕猎冷却；游泳走 `TryFindLiquid(6, 0.15, #axolotl_tries_to_find)` 和 `RandomStroll.swim(0.5)`，水陆速度按 `getSpeedModifier` 0.5 / 0.15、追击 0.6 / 0.15；装死按 `PlayDead`（200 刻，开始时清目标、给 200 刻等级 0 的 `REGENERATION`）和 `ValidatePlayDead.create`（每刻递减 `PLAY_DEAD_TICKS`，到 0 清记忆）在 Brain 里跑，`customServerAiStep` 尾部只把记忆映射成 `playingDead` 元数据。`mob-oracle --only axolotl` 的四个场景除 NoAI 逐刻外还逐字比大脑的结构表（传感器类名 / 扫描间隔 / 必需记忆、行为表的优先级 / 活动 / 类名与官方遍历顺序、活动进入条件、退出时清的记忆），`--break-self-test axolotl_brain` 加一个假传感器能抓到；大脑开着跑的 `mob-oracle --only axolotl_ai_` 5 个逐刻场景（水池游荡两例、捕猎鱿鱼到咬死、挨打装死、岸上找水，每刻比位置 / 速度 / 朝向 / 血量 / 随机源 / 大脑活动、在跑的行为和全部记忆），0 不一致；这组对拍修了四处：美西螈和海豚的 `getMaxHeadXRot` / `getMaxHeadYRot` 是 1（`LookAtTargetSink` 改按生物取 `getMaxHeadXRot`），`ATTACK_COOLING_DOWN` 存 `true`，`playingDead` 在 `customServerAiStep` 尾部、移动 / 视线控制之前同步，鱿鱼被正在出手的生物咬中也喷墨；繁殖（含 1/1200 蓝色）的产品花色抽取 `getBreedOffspring` 已按官方实现（稀有蓝时 `getRareSpawnVariant` 从单元素名单再抽一次，两条分支都恰好两次取数；`mob-oracle --only axolotl_breed` 43 例逐题比花色与取数后父亲随机源，0 不一致）；`Axolotl.onStopAttacking` 照官方接上：放下已死的目标、40 刻内最后一下是玩家打的、玩家在美西螈碰撞箱外扩 20 格内（不算旁观者）时 `applySupportingEffects`（再生不到 2400 刻就续成 `min(2400, 100 + 剩余)` 刻、来源是这只美西螈，再去掉挖掘疲劳），「美西螈的援助」能拿到；近战时 `swingForAttack` 照常发挥手包；`TemptingSensor` 之外的捡物细节还没建模；`DolphinSwimWithPlayerGoal` 读取玩家的游泳状态，启动时给玩家 100 刻 `DOLPHINS_GRACE`，持续游泳时有机会刷新；效果走通用玩家效果管理。`mob-oracle --only dolphin_grace` 两个开着 AI 的逐刻场景（40 刻）：4 格外泡在水里的玩家游泳时，第 1 刻目标启动给 100 刻恩惠，之后按世界随机源 1/6 续上；不游泳的反例一次都不给。逐刻比给了哪几次、目标是否在跑、海豚和世界随机源、海豚位置速度，以及海豚游动发出的 `SWIM` 游戏事件（位置逐位一致）。海豚刷怪蛋对着水面用（`SpawnEggItem.use` 的 `SOURCE_ONLY` 射线）由 `mob-oracle --only spawn_egg_water` 两题覆盖（打到水源生成海豚；先打到石头返回 `PASS`），逐项比结果、剩余、生成位置、游戏事件和存档。死亡掉落的专项对拍仍待补齐。海豚会游向水里能捡的掉落物，空手抓住整堆后再抛出，40 刻后可以重新拾取。
- **海龟**（分支 `op-water`，2026-11-21）：`Animal` 一支，可用 `/summon` 生成，也会在运行时和区块生成期自然生成（`CREATURE`：`ON_GROUND` 落点，脚下是沙子、亮度 > 8、海平面 +4 以下）。30 点血、0.25 速度、台阶高度 1；两栖寻路（`AmphibiousPathNavigation` + `AmphibiousNodeEvaluator`：水里也能走，接受上下两个水邻居，贴着 `BLOCKED` 的水算 `WATER_BORDER`）；`travelInWater` 推进 0.1、乘 0.9，没目标且不在回家附近时每刻下沉 0.005；`nextStep` 是 `moveDist + 0.15`。能在水下呼吸（`#can_breathe_under_water`），游泳声是 `entity.turtle.swim`（音量 ×1.5）。`TurtleMoveControl`：水里每刻上浮 0.005、离家 16 格外速度减半（不低于 0.08）、幼年再除以 3（不低于 0.06），地上速度减半（不低于 0.06），走向目标时速度按 0.125 插值并按高度差补竖直速度，不跳。目标按官方优先级：0 惊慌（先找 7 格内的水）、1 繁殖、1 产卵、2 诱惑、3 找水（`TurtleGoToWaterGoal`，24 格内、脚下两格那一层的水，陆地上的幼年总会找）、4 回家、7 远行（`TurtleTravelGoal`：在水里朝 ±512 格的随机远点一段段游，有远行目标时 `TurtlePathNavigation` 只把水格当落点）、8 看玩家、9 随机漫步（水里、回家途中、身上有蛋时不逛）。两栖寻路在水里按 `AmphibiousNodeEvaluator.getStart` 从包围盒最小角起步。家方块在 `finalizeSpawn` 和读档时记下（`home_pos`）；求爱成功不生成幼崽，母亲挂上 `has_egg`（同步 `HAS_EGG`，存 `has_egg`），6000 刻后不冷却；回家 9 格内、站在沙子上时按 `TurtleLayEggGoal` 放下 1–4 只海龟蛋（`HATCH` 从 0 起、音效音高取世界随机源）；蛋的随机刻按 `TURTLE_EGG_HATCH_CHANCE` 推进 `HATCH`，第三阶段孵出 `EGGS` 只带家方块的幼年海龟；长大成人时按 `entities/turtle_grow` 掉鳞甲。受伤 / 死亡音分幼年，叫声只在成年、水外、站在地上时发（其余不取音高随机数）。远行检查落点周围 34 格的所有区块，串行和并行视图都读区块加载状态（`zombie_turtle_ai_unloaded` 逐刻核对）；`TurtleEggBlock` 的 `stepOn` / `fallOn` 踩碎已实现（`stepOn` 100 分之一、`fallOn` 3 分之一，只有僵尸一系落地豁免、海龟不踩，`mob_griefing` 关掉时不踩，`--only zombie_turtle_egg` 8 例 3220 刻 0 不一致）；玩家挖蛋会在战利品结算后放回少一枚的蛋。逐刻对拍：`mob-oracle --only zombie_turtle_ai`（沙滩找水两个种子、幼年、水下远行，共 1500 刻 0 不一致）；`--only zombie_turtle_egg`（带蛋产卵三个种子、离家 12 格回家，外加既有的僵尸踩蛋场景，共 8 例 3220 刻 0 不一致，逐刻比带蛋 / 正在产卵 / 产卵计数 / 回家标志 / 家方块和整张方块表散列，Java 侧有「确实产下蛋」的覆盖断言，`--break-self-test turtle_egg` 故意改坏抓到 12 处不一致）。`oracle --only turtle_egg` 另比沙地和石头上各蛋数、各阶段的随机刻、声音、裂纹阶段、破碎事件和幼龟的坐标、年龄与家方块。启用 `day` 时间线时，每个周期第 21062 至 21904 刻的孵化概率为 1，其余时段或未启用这条时间线时为 0.002。
- 玩家手持弓右键拉弓，松手按 `getPowerForTime` 射出，满弓暴击；创造模式或无限附魔按官方 `useAmmo` 决定是否消耗箭，无限附魔只对普通箭生效，省下的箭标记为只能创造模式拾取。力量 / 冲击 / 火矢 / 穿透附魔和耐久损耗已接入。弩要先装填（`charged_projectiles` 组件，快速装填 II 缩短到 15 刻），装好后再次右键射出；多重射击一次三发、只消耗一支箭；副手 / 主手拿烟花火箭时也能装填并斜射出去（`shotAtAngle`，力度 1.6，每发扣 3 点耐久）。发射器对准箭、药水箭和光灵箭时生成真的箭实体并播放 1002。药水箭命中后按 `PotionContents.forEachEffect` 施加效果（`potion_duration_scale` 生效），光灵箭给 200 刻发光。弓和弩成功开火各计一次 `Stats.ITEM_USED`，客户端请求时回同步；一组多重射击仍只计一次。
- **箭和骷髅的已知限制**：骷髅和流浪者 / 沼骸 / 焦骸变体都已建模并接进自然刷怪（见各节）；骷髅一支会躲狼，射击时优先使用副手的箭，保留药水组件或光灵箭类型，也保留手中的弹药数量。骷髅拉弓、掠夺者和猪灵装填弩、溺尸举三叉戟照 `startUsingItem` / `stopUsingItem` 发 `ITEM_INTERACT_START` / `ITEM_INTERACT_FINISH`（幽匿感测体听得到松手），用着东西死去时 `LivingEntity.die` 里的 `stopUsingItem` 也发。弩射烟花火箭已接入（见「烟花火箭」一节），玩家开弩时触发 `shot_crossbow`。开火统计按官方写进 `stats/<UUID>.json`、重进读回（用它当准则的计分板目标会跟着加分）；玩家开始使用时立即向观察者同步所用手的装备，使用标志走元数据同步。弓继承已接受的客户端位移（在地面时去掉竖直分量）；弩不继承。驾驶员和后排乘客射箭都继承驾驶员刚上报的位移，没有控制者时继承载具速度。`player_event_archery_boat_driver` 和 `passenger` 比较弹道，`player_event_archery_end_portal` 验证进入末地中断拉弓、确认后重新射箭。快速装填音效标志按玩家使用状态存放，不复现官方 `CrossbowItem` 共享实例的多玩家交错。药水箭连续插地 600 刻后按 `Arrow.tick` 褪色：广播实体事件 0，拾取物变回普通箭，颜色回到 -1；`inGroundTime` 不进存档，读档后重新计数，和官方一样。药水箭的瞬间效果（治疗 / 伤害）对生物当场结算，对玩家走延后的 `Effect::PlayerEffect`；`Effect` 落地比官方 `addEffect` 晚一个实体阶段（同一刻内）。箭会激活标靶和木按钮，命中时会发出 `PROJECTILE_LAND` 游戏事件；船、竹筏和各种矿车按 `VehicleEntity.hurtServer` 挨箭；举起的盾整下挡住箭时 `hurtServer` 返回假，箭按拒伤那一支 `REVERSE` 弹开（26.3 的玩家没有覆写 `deflection`，盾牌没有单独的弹反），穿透等级大于 0 的箭不被盾挡；射手和目标都是玩家时按 `ServerPlayer.canHarmPlayer` 判 `pvp` 与同队友军伤害。`player_event_hurt_pvp_shot_rule_` 逐刻比较关 PVP 时箭穿过两人撞墙、关友伤时穿过队友击中后排、开友伤时击中前排队友。`NoGravity` 只关闭重力，仍保留碰撞。忠诚三叉戟返回时进入 `noPhysics` 分支，跳过碰撞和重力，保留位移和阻力。水体熄火照 `entityInside` 用这一格的流体高度建盒、按这一段位移扫，所有走 `checkInsideBlocks` 的实体共用。不穿透的箭打中活体（玩家、生物、盔甲架）且受伤成立时照 `AbstractArrow.onHitEntity` 多插一支，`LivingEntity.tick` 每 `20 × (30 − 支数)` 刻掉一支，箭数走 12 号元数据同步（配对数据按 ID 排序）。不穿透的箭射中活体（含玩家）照 `AbstractArrow.onHitEntity` 给 `DATA_ARROW_COUNT_ID`（index 12）加一，`LivingEntity.tick` 按 `20 × (30 − 数量)` 刻掉一支，和蜂针同一套计时。骷髅生成按现实本地日期判断万圣节；任一装备槽重新写入时会当场重置武器目标，即使新旧装备相同；原地改变耐久不打断拉弓。骷髅装备掉率的抢夺取致因玩家命中时的主手（包括玩家拥有的箭）；尚不支持无法在本岛解析的致因玩家及自定义掉落附魔效果。并行模式下，穿透箭的首段和重查都用命令落地时的实体表。各行已发布，所以轮到箭之后才该移动的目标也可能提前离开射线；精确模式按实体顺序命中。跨岛射手的即时持物、这种同刻先后差异受岛边界和并行阶段限制。拾取地上物品见「怪物捡装备」。
- **烟花火箭**：`FireworkRocketEntity` 实体已建模。对着方块右键在点击位置生成并扣一个物品；竖直发射的烟花每刻 x/z 乘 1.15、y 加 0.04 上升，斜射（弩 / 发射器）的烟花匀速直线飞，寿命 `lifetime = 10 * flight + nextInt(6) + nextInt(7)`（`flight` 是 `fireworks` 组件的飞行时长加一，无星为 1），第一刻放 `entity.firework_rocket.launch`，飞满寿命、命中实体或带星的撞到方块时 `explode`：广播实体事件 17（客户端粒子），带星（有 `firework_explosion`）时按 `5 + 星数 * 2` 点 `fireworks` 伤害类型伤 5 格内看得见的活体（`f * sqrt((5 - 距离) / 5)`，距离按 `Entity.distanceTo` 的 `f32` 计算，视线按 `COLLIDER` 射线检查，击退方向照 `calculateHorizontalHurtKnockbackDirection` 沿烟花指向目标的水平径向），附着的滑翔玩家先吃满额伤害。同步 `DATA_ID_FIREWORKS_ITEM` / `DATA_ATTACHED_TO_TARGET` / `DATA_SHOT_AT_ANGLE`，存档写 `Owner` / `LeftOwner` / `HasBeenShot` / `Life` / `LifeTime` / `FireworksItem` / `ShotAtAngle`。发射器照 `createDispenseConfig` 生成（`blockSource.center()` 外移 `0.5000099999997474`、力度 0.5、散布 1、事件 1004）。**滑翔加速**：对着空气右键（`FireworkRocketItem.use`）时若 `isFallFlying()` 就生成一枚附着在玩家身上的烟花（主人与 `DATA_ATTACHED_TO_TARGET` 都指向玩家、位置取玩家位置），扣一个物品（创造模式不扣）、记一次 `Stats.ITEM_USED`、返回 `SUCCESS`，不滑翔返回 `PASS`；滑翔时对着方块右键的 `useOn` 也按官方返回 `PASS`。附着烟花每刻按 `getHandHoldingItemAngle`（`calculateViewVector(0, yRot + (arm == RIGHT ? 80 : -80)) * 0.5`，索引 9 的 `OPTIONAL_UNSIGNED_INT` 同步给其它客户端）跟随玩家：`getMainArm()` 取 `client.main_hand`（左右手），`offhand = 副手是烟花 && 主手不是` 时取 `getOpposite()`，即右手主手 `+80°`、左手主手或只有副手拿烟花的右手玩家 `-80°`。按官方逐轴公式 `delta + look*0.1 + (look*1.5 - delta)*0.5` 给玩家加速度并把自己的速度同步成玩家的新速度，寿命到了照常爆炸。加速前先照官方顺序 `dropAllLeashConnections`（复用 `leash_knot::drop_all_leashed_to`，解开拴在玩家身上的生物），有解开的就播 `LEAD_BREAK`。服务端把这份速度写进玩家 `getDeltaMovement()`；玩家位移由客户端决定，但移动校验把它当 `expected` 读（官方判据 `moved - expected > 300 * packets`），客户端则靠同步的附着 id 在本地对同一个玩家施加同样的加速，两边才对得上。`mob-oracle --only firework` 覆盖竖直无星、带星炸牛、弩斜射撞墙、`firework_elytra` / `firework_elytra_left`（右手 / 左手玩家，逐刻比烟花位置 / 速度 / 朝向 / `life` / `lifetime` / 事件 17 / 玩家速度 / 随机源）五个场景与默认 / 带星两题存档往返（0 帧不一致；寿命、竖直加速、爆炸伤害、滑翔加速、附着偏移、主手判断六处 `--break-self-test` 都能抓到）。探针加一项：滑翔中右键烟花，其它客户端收到带附着 id 的实体元数据；单测覆盖滑翔生成、不滑翔不生成、创造不扣、使用统计、主手 / 副手 ±80° 四组合、解拴绳 + `LEAD_BREAK`，以及剪结 / 剪被拴生物 / 滑翔烟花三种路径各掉几根 `LEAD`。**官方 `dropLeash()` 已对齐**：每头被解开的生物按 `spawnAtLocation(ServerLevel, Items.LEAD)` 在自身位置、零偏移、默认拾取延迟掉一根 `LEAD`，清牵引数据、广播 `set_entity_link` 断链包并 `notifyLeasheeRemoved`；`removeLeash()` 与创造模式单绳解开不掉物品。`dropAllLeashConnections` 的三条路径（剪刀剪结、剪刀剪生物、滑翔烟花 `use`）都接上了 `GameEvent.SHEAR`：剪刀带玩家上下文，烟花按字节码发一条空源事件（任务书说 `null` 就不发，字节码没有 `player != null` 判断，按字节码实现）。单测分别数出剪结 2 根、剪被拴生物 2 根、滑翔烟花 1 根；`mob-oracle --only leash` 仍 0。`explode` 照官方以主人为源发 `EXPLODE` 游戏事件；撞方块时先照 `onHitBlock` 对那一格跑 `entityInside(NOOP)`，移动后照 `applyEffectsFromBlocks` 跑所在方块的 `entityInside`（营火、炼药锅等）。仙人掌会标记受伤，蜂蜜块可使烟花下滑，着地接触大型垂滴叶先排 10 刻的计划刻，再由 `onProjectileHit` 将叶子完全压下。旋风人在碰撞结算前使烟花反向半速飞行，重复接触同一只不会再次偏转。盾牌挡烟花爆炸走普通的 `applyItemBlocking`（见「盾牌和不死图腾」），粒子由客户端按事件 17 播放。
- `/summon minecraft:rabbit` 和兔子刷怪蛋生成兔子：按群系选品种（雪地白兔/白斑兔、沙漠金兔，其余棕/盐/黑），用自己的移动和跳跃控制一跳一跳地走，躲玩家（8 格）、狼（10 格）和敌对生物（4 格），会爬出细雪、啃成熟胡萝卜（`mobGriefing`），吃胡萝卜/金胡萝卜/蒲公英繁殖，幼崽按 1/20 取群系品种、否则随机继承父母一方。存档写 `RabbitType`、`MoreCarrotTicks`，网络同步品种和跳跃事件。`mob-oracle --only rabbit_` 11 个场景逐刻 0 不一致，`loot-oracle --entity-table minecraft:entities/rabbit` 0 不一致。
- **兔子的已知限制**：杀手兔（品种 99）有 8 点基础护甲（`getAttribute(ARMOR).setBaseValue`，护甲实例写进存档、随配对发出，`entity-oracle` 的 `rabbit_killer`）、5 点额外攻击力，未命名时显示杀手兔译名；会近战追击玩家和狼，受击会呼唤同类。普通兔躲玩家、狼和继承 `Monster` 的生物；躲避取点用平台的 `sin`/`cos`，和 Java `Math.sin` 理论上可能差一位。
- `/summon minecraft:fox` 和狐狸刷怪蛋生成狐狸：`finalizeSpawn` 按群系定红狐/雪狐，20% 叼一件东西，并按品种加捕猎目标（和官方一样，直接构造或繁殖出来的狐狸要读盘后才会捕猎）。白天有遮挡、周围没人时睡觉，夜里会尖叫；躲玩家（16 格，潜行和信任的玩家除外）；盯梢兔子、蹲下、扑跳，扑进雪层会脸朝下栽进去；吃浆果丛和发光浆果、捡地上的东西（多的放回、旧的吐出去）、叼满 600 刻后吃掉吃的；坐着四处张望；喂甜浆果/发光浆果繁殖，幼崽信任两边的喂食者。存档写 `Trusted`、`Sleeping`、`Type`、`Sitting`、`Crouching`，网络同步品种、标志和两个信任格。`mob-oracle --only fox_` 11 个场景逐刻 0 不一致，`loot-oracle --entity-table minecraft:entities/fox` 0 不一致。
- **狐狸的已知限制**：夜间穿村按节流查询已占用 POI 的区段距离，村内跳过常规白天避光，雷暴优先；保护目标节流读取首位在线信任玩家的受伤记忆，追击能看见且不受信任的攻击者；狐狸会捕猎群游鱼和陆上的幼年海龟，也会躲北极熊；鸡已接上：狐狸会盯梢、扑跳和捕猎鸡，鸡也会让狐狸警觉，`fox_hunt_chicken` 场景逐刻对拍过）；吃完最后一份食物会留下 `use_remainder` 指定的物品；狐狸拾取会发 `take_item_entity` 包，吐出的物品记录狐狸为 `thrower`；对狐狸使用匹配的刷怪蛋会生下只信任使用者的幼狐；狐狸按实体类判断警觉，鸡、兔和怪物会惊动它，驯服动物不会；其余目标还检查信任、睡眠和潜行状态；`fox_prey_` 逐刻比较狐狸捕猎兔子和鸡、掉落物的生成、延迟拾取包、嘴里物品及掉落概率。僵尸和骷髅的 `CanPickUpLoot` 见「怪物捡装备」。
- 兔子和狐狸新增的公共机制：`entity/mob/avoid.rs`（`AvoidEntityGoal`，带狐狸的过滤条件）、`LeapAtTargetGoal`、`MeleeAttackGoal` 的 `followingTargetEvenIfNotSeen`、目标的 `isInterruptable`、能在细雪上走的生物（`powder_snow_walkable_mobs` 或皮革靴）的碰撞和攀爬、所有生物 `jumpFromGround` 的 `needsSync`。近战范围按官方 `getAttackBoundingBox` 只水平膨胀（以前竖直也膨胀了）。
- `/summon minecraft:wolf` 和狼刷怪蛋生成狼：`finalizeSpawn` 按 `wolf_variant` 的群系条件选品种（森林、草原、丛林、恶地等八种，其余苍白狼），七种叫声随机一种。野狼闲逛、讨食（盯着拿骨头或肉的玩家歪头）、追兔子和狐狸、打骷髅；被打后记仇 20–39 秒并呼叫附近同主人的狼一起上，仇恨按 `anger_end_time` / `angry_at` 存盘和同步。骨头驯服（狼自己的随机源 1/3，事件 7/6），驯服后最大生命 40、回满并坐下；主人空手右键切换坐下/起身；喂肉按营养值的两倍回血；染料换项圈色；离主人 10 格以上跟随、12 格以上瞬移到主人身边（恐慌时也会瞬移）；主人被打或主人打了谁，没坐着的狼去咬（玩家的 `lastHurtByMob` / `lastHurtMob` 由游戏层记录）；驯服的狼咬死的东西算主人的。两只驯服、发情、没坐着的狼繁殖，幼崽继承主人，项圈色按合成配方混色。淋雨或下水变湿，上岸后抖水（事件 8/56）。存档写 `Owner`、`Sitting`、`CollarColor`、`variant`、`sound_variant`、`anger_end_time`、`angry_at`，网络同步驯服标志、主人、讨食、项圈、仇恨结束时刻、品种和叫声（尾巴高度由客户端按同步的血量算）。`mob-oracle --only wolf_` 12 个场景逐刻 0 不一致，`loot-oracle --entity-table minecraft:entities/wolf` 0 不一致。
- **狼的已知限制**：狼铠已接上：主人右键给成年驯服的狼穿上（BODY 槽 + 必掉 + 装备声）、剪刀脱下、犰狳鳞甲修（`maxDamage * 0.125` = 8 点，创造模式也扣），染色走物品的 `dyed_color` 组件；`Wolf.actuallyHurt` 吸收伤害（扣 `ceil(amount)` 点耐久、不掉血、`Crackiness.WOLF_ARMOR` 四阶段开裂声 + 20 个带物品参数的 ITEM 粒子、破损事件 65），`hurtArmor` 只处理 BODY 槽。发射器照官方 `Mob.canDispenserEquipIntoSlot`（狼没有覆写，只看 `canPickUpLoot`）只给能捡东西的狼穿铠，普通的狼前面打出的狼铠会掉在地上（`mob-oracle --only dispenser_mob_wolf` 三题）。狼铠随通用 `equipment` / `drop_chances` 存盘、走 `set_equipment` 同步；`mob-oracle --only wolf_armor_` 3 个逐刻场景（穿铠 / 挨打开裂 / 鳞甲修）+ 2 处改坏 0 不一致。狼铠破损时客户端收到事件 65 后播放物品的 `break_sound`。普通护甲减伤路径按伤害的四分之一（至少 1 点）磨损 BODY 槽。开启 `universal_anger` 时，玩家攻击会让狼及附近同类对所有玩家生气；玩家死亡时按 `forgive_dead_players` 和死亡范围原谅；读盘时按 `angry_at` 恢复目标，旧版 `AngerTime` 按当前游戏时刻换算。区块读回时，旧版字符串 `Owner` 支持标准 UUID 和玩家名。先按名字查借到的各维度中的玩家，离线模式未找到时按原名算离线 UUID。等待区块交付期间存盘会保留原字符串。已知限制：没有持久化名字缓存，在线模式不向外部服务补查未找到的名字；开启 `showDeathMessages` 时，驯服的狼死亡会私发系统聊天给主人，摔落助攻和命名武器取自战斗记录；成功驯服时触发 `tame_animal`；野狼会追羊（`wolf_hunt_sheep` 场景逐刻对拍过）；狼躲羊驼（`WolfAvoidEntityGoal` 按羊驼力量）、羊驼打野狼（`LlamaAttackWolfGoal` 四分之一跟随距离）和「保护主人时排除驯服马科」（`Wolf.wantsToAttack`）都已接入，但这三条没有专属逐刻对拍场景，只过回归场景；`unableToMoveToOwner` 同时检查拴绳和骑乘状态；主人只按玩家找；主人射中活体也会更新攻击记忆，狼的护主目标可读到它；生物被玩家推开时只算生物那一半，推挤顺序按「先玩家后生物」，和官方实体分区的顺序可能不同；`CollarColor` 只认字节标签；两只狼繁殖有逐刻对拍 `mob-oracle --only wolf_breed`（父母和新生幼崽到第 300 刻每刻比位置 / 速度 / 朝向 / 随机源 / 状态，加上幼崽和经验球的生成），0 不一致；山羊同样有 `goat_breed`（幼崽的大脑每刻也比），0 不一致。
- 狼带来的公共机制：`entity/mob/tame.rs`（可驯服动物：驯服 / 坐下 / 跟随主人 / 保护主人 / 瞬移，猫和鹦鹉可以直接用）、游戏层 `player_combat_memory.rs`（玩家的 `lastHurtByMob` / `lastHurtMob`）、生物被重叠的玩家推开、兔子 / 狐狸 / 骷髅躲狼、动物同步攻击性位。
- **兔子、狐狸、狼的自然生成**：三种都接进了运行时自然刷怪和生成期刷怪。刷怪规则是各自的方块标签（`#rabbits_spawnable_on` / `#foxes_spawnable_on` / `#wolves_spawnable_on`）加原始亮度 > 8；狐狸的放置方式是 `NO_RESTRICTIONS`，狼一簇最多 8 只。`finalizeSpawn` 的组数据在 `entity/mob/wild_spawn.rs`：兔子一组共用第一只的品种、第二只起都是幼崽（`RabbitGroupData`，幼年概率 1.0，那一次 `nextFloat` 照取）；狐狸一组共用品种、第三只起是幼崽（`FoxGroupData`）；狼群共用品种、叫声各抽各的、不生幼崽（`WolfPackData`）。`MobType::by_entity_type` 现在认所有建模了的动物，所以猪、羊、鸡也真的会自然刷出来（之前只有牛）。`mob-oracle --only gen_spawn` 加了针叶林和雪地针叶林场景（7000 例：类型、坐标、朝向、幼年、左撇子、品种、狼的叫声、狐狸叼的物品，0 不一致；另要求牛、猪、羊、鸡都实际比到生成品种），`--only natural_spawn` 加了猪、羊、鸡和三种野生动物的场景（整组 252 例 1008 刻 0 不一致）。兔子的白色、金色条件和狐狸的雪地条件读当前世界的群系标签，狼按本世界的 `wolf_variant` 生成条件挑选。**对拍范围**：使用公式地形和固定群系，没有拿官方真实世界逐区块比过。
- 马、驴、骡、羊驼（`entity/mob/equine*`）：`/summon` 和刷怪蛋按官方 `finalizeSpawn` 随机血量、速度、跳跃、花色和羊驼力量；繁殖按 `createOffspringAttribute` 遗传三项属性，马和驴生骡；吃草、甩尾、自然回血、扬蹄（`RandomStandGoal`、受伤 1/3 概率）、不爬梯子和藤蔓（`AbstractHorse.onClimbable` 恒假）、官方目标表；喂食加脾气、驯服后的发情，没驯服时拿东西右键发脾气，驴骡羊驼装箱子（发射器也能给前方一格里驯服、没箱子的驴骡羊驼装上，不出声；没有就照默认抛出），鞍、马铠和羊驼地毯，幼马走 `interactOn` 的兜底也能套鞍；剪刀右键卸下穿戴的装备（`Mob.attemptToShearEquipment`，按 `EquipmentSlot.VALUES` 顺序先身体后鞍、在 `PASSENGER` 附着点均值处掉落、播组件里的 `shearing_sound`、生存扣 1 耐久并受绑定诅咒限制，潜行或被骑时跳过）；潜行右键驯服的个体打开坐骑物品栏（`mount_screen_open` + `HorseInventoryMenu` 的鞍、身体、箱子格和 Shift 点击路由，穿装备时照官方两次 `onEquipItem`）；马、驴、骡摔落超过 1 格播落地声；脚步按官方 `playStepSound` 取脚下方块的声音类型（上面盖着雪层算雪，木头是 `horse.step_wood`），被骑着的马按 `gallopSoundCounter` 在前五步后每三步播奔跑步声（每次用马自己的随机源判定 1/10 的喷气声），羊驼恒为 `llama.step`；羊驼被打后回击（`LlamaHurtByTargetGoal` + `RangedAttackGoal`），吐出 `llama_spit` 实体（飞行、命中扣 1 点、存档 NBT 和同步包按官方），吐一口就停；繁殖出生标记 `Bred` 的幼崽按 `followMommy` 给最近的同类算路径；死亡掉落战利品表、鞍、马铠、地毯、箱子和箱子里的东西；实体元数据、存档 NBT 都按官方。对拍：`mob-oracle --only equine`（生成、繁殖、含剪刀的 504 题交互、40 题死亡、12 题存档往返，共 684 题，含 `set_entity_data` 字节）、`--only zombie_equine`（22 个逐刻场景，含 4 个甩人、4 个当场驯服、以及羊驼近距锁定野狼 / 远距不锁定而野狼躲羊驼 2 个场景）和 `--only llama_spit`（2 个 160 刻的吐口水场景，逐刻比羊驼、口水和玩家血量，以及口水的同步包）；口水的存档在 `chunk-content` 里和官方逐键比。
- **马科的已知限制**：**骑乘只做了一部分**——右键成年个体上马、未驯服的马科会乱跑并按脾气判定驯服（失败则甩下骑手并加 5 点脾气）、潜行下马、下马时按官方 `getDismountLocationForPassenger`（含 `DismountHelper.canDismountTo` 世界边界检查）在载具两侧找落脚点、下车后 60 刻内不能再上（`boardingCooldown`）、`set_passengers` 同步、骑手位置跟随载具（含扬蹄 `standAnimO` 偏移）、载具位置由客户端的 `move_vehicle` 决定、`start_riding_jump` 的扬蹄和跳跃声、骑乘时按物品栏键打开坐骑物品栏（`OPEN_INVENTORY`）都在。载具位置按官方 `handleMoveVehicle` 校验：夹取、`wrapDegrees`、100 平方格的「移动太快」、`move(MoverType.PLAYER)` 的方块扫掠、和包里位置 0.25 格的 `moved wrongly` 容差，以及 `noCollision(oldAABB)` 的放行分支。没上鞍的载具能骑，但控制权不在客户端（`tickPlayer` 只在 `getControllingPassenger()` 是自己时才记 `lastVehicle`），位置由它自己的 AI 决定，`move_vehicle` 报的位置按「超过一格或离上次重置 20 刻」发回去。新撞上方块或有碰撞的实体时拉回载具。服务端按移动距离播放脚步声、发出振动，着地时结算摔落，持续悬空时按重力阈值踢出骑手。发射器可给驯服马科装备适用的鞍、马铠或地毯（骆驼的 `isTamed` 恒真，不看驯服标志）；不是第一刻的坐骑穿上时照 `onEquipItem` 放装备声并发 `EQUIP`。其余生物照 `Mob.canDispenserEquipIntoSlot` 只在 `canPickUpLoot` 时接受发射器的装备（会捡东西的僵尸能戴上打出来的头盔，狐狸、海豚、熊猫只认主手，悦灵一律不接），`mob-oracle --only dispenser_mob_` 覆盖狼、僵尸、驴装箱子和铜傀儡剪天线。跳跃本身由客户端模拟，服务端只播声音和扬蹄（和官方服务端一致：官方 `START_RIDING_JUMP` 只调 `AbstractHorse.handleStartJump`，真正的冲量 `tickRidden`→`executeRidersJump` 因 `Player.isClientAuthoritative()` 恒真、`isLocalInstanceAuthoritative()` 在服务端为假而只在客户端算；`playerJumpPendingScale` / `allowStandSliding` / `getRiddenInput` 是客户端权威的内部量，Bamboo 服务端不建模，位置由 `move_vehicle` 提供，无玩家可感知差异）。坐骑物品栏的点击逻辑和官方 `HorseInventoryMenu` 逐题对拍（`menu` 里 30 道马 / 驴 / 骡 / 羊驼 / 骷髅马题，含带箱子、未驯服、幼年，开头固定把鞍和身体装备快速移动、手放进两格；另 21 道已驯服成年坐骑题覆盖马、驴、骡、羊驼、行商羊驼、骷髅马和僵尸马的鞍位、身体位、驮箱与背包之间快移、交换和普通点击，含按强度定驮箱列数和创造模式；0 不一致）；鞍位、身体位和玩家盔甲格照 `ArmorSlot.mayPickup` 在非创造模式下拿不走带绑定诅咒的东西（单元测试覆盖；剪刀卸装已按官方看绑定诅咒），交互距离按属性默认值加创造模式修饰算，不读玩家被命令改过的属性。马摔落时先发自身落地声，造成摔落伤害时依次结算坐骑与乘客，再发脚下方块的落地声。羊驼按自身的高度阈值结算。羊驼和行商羊驼可跟随拴住的同类组成商队，链接不存档。精确模式下后处理的羊驼当刻可接上新队尾；并行模式里两只羊驼同刻选择同一队尾时，先落地者占位，另一只在下次目标调度重选；`wt_defend` 和 `wt_releash` 已逐刻覆盖行商羊驼护主与改拴后保留，见「行商羊驼」；`LlamaAttackWolfGoal` 和 `WolfAvoidEntityGoal` 已有专属逐刻对拍场景（`zombie_equine_llama_wolf_near` / `_far`），驯服狼保护主人时排除驯服马科（`Wolf.wantsToAttack`）只有单元测试；口水打到方块时和箭一样走方块的 `onProjectileHit`（标靶、钟、紫水晶、垂滴叶、蜡烛、营火、紫颂花、饰纹陶罐、滴水石锥、TNT，见 `behaviour/misc/projectile_hit.rs`）；着火口水每 20 刻的 `onFire` 受伤没建模（口水一碰非空气方块就消失，实际烧不起来）。幼崽拿金蒲公英只看交互那只手。装备音效的种子取自生物随机源的 `nextLong`，但发出的包用的是区域的种子源。存档里 `attributes` 列表的顺序和官方的哈希表顺序不同（读档不看顺序）。
- **鹦鹉螺 / 僵尸鹦鹉螺**：`/summon minecraft:nautilus` / `minecraft:zombie_nautilus`、两种刷怪蛋、海洋群系的 `nautilus` 刷怪条目（`IN_WATER` 放置、海平面下 5–25 格、下方是水、上方是水方块）、`entities/nautilus` / `entities/zombie_nautilus` 战利品表、`/summon` 和存档往返都接上了。属性照 `AbstractNautilus.createAttributes`（15 血、1.0 移速、3 攻击、0.3 击退抗性；僵尸版 1.1 移速），0.875×0.95、眼高 0.2751、乘客附着点 1.1375；水中用 `WaterBoundPathNavigation` + `SmoothSwimmingMoveControl(85, 10, 0.011F, 0, true)`，`travelInWater` 是 `moveRelative(getSpeed())` + `move(SELF)` + ×0.9，`handleAirSupply` 水里回满、离水每刻掉一、到 -20 受 2 点干死伤害。大脑 `NautilusAi` / `ZombieNautilusAi` 有五个传感器、`core` / `idle` / `fight` 三个活动；鹦鹉螺有 `AnimalPanic(1.6)` 和 `AnimalMakeLove`，僵尸版没有；两者共用 `FollowTemptation`（1.3 / 0.9）、`RandomStroll.swim(1)`、`SetWalkTargetFromLookTarget(1,3)` 和四条进入条件组成的 `FIGHT`。驯服用 `#nautilus_taming_items`（河豚 / 河豚桶，1/3 概率，事件 7/6），繁殖 / 幼年用 `#nautilus_food`（含桶装鱼，喂完交回水桶），驯服或幼年才能吃；驯服成年、活着时鞍位和 `BODY` 位才可用，鞍 / 五级鹦鹉螺铠甲可由交互、菜单或发射器穿上，潜行右键开 `NautilusInventoryMenu`（两格、没有箱子格），上鞍后玩家能骑，骑手照 `applyEffects` 拿到鹦鹉螺之息（60 刻、环境效果；身上没有就当刻给，有就每 40 游戏刻续一次，单元测试覆盖），冲刺有 40 刻冷却和 `DASH` 元数据。僵尸鹦鹉螺按 `#spawns_coral_variant_zombie_nautilus`（暖水海洋）选 warm / temperate 变种，存 `variant` 键、同步 `ZOMBIE_NAUTILUS_VARIANT`；不能生幼崽。`Drowned.finalizeSpawn` 的自然 / 结构生成分支现在真的排出一只 `ZombieNautilus(JOCKEY)`，照官方把父原因传进 `finalizeSpawn`、按群系标签定变种、结构生成标持久，再由通用乘客名单让溺尸骑上去。对拍：`mob-oracle --only nautilus_` 6 个逐刻场景共 825 刻（游动、大脑结构表、驯服、上鞍、静止骑乘、繁殖），六处改坏确认（`nautilus_brain` / `tame` / `saddle` / `variant` / `species` / `jockey`）；`chunk-content java` 两题存档往返含主人 / 装备 / `Brain` / 变种；`menu java` 十二题 `NautilusInventoryMenu` 点击；`natural-spawn java` 覆盖 329 条海洋刷怪表里的 `nautilus` 条目。选目标照 `findNearestValidAttackTarget`：被活物打了记 400 刻 `ANGRY_AT`（拴绳的 `isAggravated` 也认它），水里打得到就追；否则攻击冷却过后用世界随机源重抽 2400–3600 刻冷却、一半概率挑水里最近的 `#nautilus_hostiles`。战斗活动的 `ChargeAttack` 朝目标冲刺（鹦鹉螺 0.6、僵尸版 0.5，离起点 12 格 / 目标 11 格内、看得见），碰撞箱里第一个打得到的活体挨一下 `mobAttack`、按 `causeExtraKnockback` 击退，然后记 80 刻冲撞冷却、清掉攻击目标（`activity_pool_nautilus_charge` 和僵尸变种逐刻对拍）。`nautilus_breed` 在水中喂两只驯服的亲本鳕鱼，逐刻比对亲本和幼崽的游动、大脑、年龄、驯服位和主人 UUID。**已知限制**：冲刺（`onPlayerJump` / `executeRidersJump`）、气泡粒子、`BREATH_OF_THE_NAUTILUS` 给骑手补氧气、`getRiddenSpeed` 与 `getRiddenInput` 的客户端权威移动、发射器装鞍 / 铠甲、僵尸鹦鹉螺的日晒保护槽、以及真实海洋群系的混合刷怪产率都没有逐刻对拍（骑乘场景显式对齐生成之后的随机源，也不比生成期那一长串世界随机源取数）。
- **嘎枝 / 嘎枝之心**：`/summon minecraft:creaking` 和嘎枝刷怪蛋；属性照 `Creaking.createAttributes`（1 血、0.4 移速、3 攻击、32 跟随、1.0625 阶高），0.9×2.7、眼高 2.3、经验 0。嘎枝之心是新的方块实体：夜里（`CREAKING_ACTIVE` 环境属性，12600–23401 刻）变 `awake`、白天变 `dormant`，两头缺苍白橡木且没绑嘎枝时 `uprooted`；夜里 32 格内有玩家、非和平、`spawnMobs` / `spawnMonsters` 规则开着时按 `SpawnUtil.trySpawnMob` 的 5 次 16×8×8 取点在附近落点刷一只嘎枝并记下它的 UUID，白天或离心情超过 34 格时拆掉。嘎枝照官方 `CreakingAi` 跑完整大脑：`NEAREST_LIVING_ENTITIES` / `NEAREST_PLAYERS` 两个传感器（照官方给扫描间隔与起始延迟）、`CORE`（`Swim` / `LookAtTargetSink` / `MoveToTargetSink`）、`IDLE`（`StartAttacking` / `SetEntityLookTargetSometimes` / `RunOne[RandomStroll, SetWalkTargetFromLookTarget, DoNothing]`）、`FIGHT`（`SetWalkTargetFromAttackTargetIfTargetOutOfReach` / `MeleeAttack(canMove, 40)` / `StopAttackingIfTargetInvalid`），`customServerAiStep` 里 `updateActivity` 按 `canMove` 切活动。被玩家看着（`isLookingAtMe` 三个取样点、12 格）时 `checkCanMove` 读大脑 `NEAREST_PLAYERS` 记忆冻结不能动、发出 `entity.creaking.freeze` / `activate` 声，没人看时切 `FIGHT` 追着玩家走过去打 3 点近战（`attackAnimationRemainingTicks = 15`、事件 4、40 刻攻击冷却），转头看它就停住。受伤不掉血：`invulnerabilityAnimationRemainingTicks = 8`、事件 66、`entity.creaking.sway`，改由心 `creakingHurt` 沿苍白橡木 BFS 两层放 2–3 团树脂（空气 / 水源 / 缺面的树脂团补 `opposite` 面）并起 100 刻的连线 / 心跳效果。受击时发出 20 条拖尾，前 50 刻双向连线，强制粒子的发送半径是 512 格。每 10 刻跟随嘎枝位置更新心跳声源。`creaking_hurt` 逐刻比 108 刻的粒子起终点、颜色、时长、标志和心跳声，`creaking_night` 还核对夜间生成时的头身朝向。`removeProtector` 两条路径分开：心被非玩家移除（活塞 / 爆炸 / `setblock`，`preRemoveSideEffects → removeProtector(null) → tearDown()`）当场移除嘎枝，玩家破坏（`playerWillDestroy → removeProtector(damageSource)`）走 45 刻拆解（`setTearingDown` + `setHealth(0)` → 死亡声 + 碎裂粒子）；心被破坏掉 `NATURAL` 的 20–24 经验。比较器信号 `15 - floor(d/32*15)`。`CAN_MOVE`(16) / `IS_ACTIVE`(17) / `IS_TEARING_DOWN`(18) / `HOME_POS`(19) 元数据同步，`home_pos`（方块坐标）和心的 `creaking`（int-array UUID）存档。对拍：`mob-oracle --only creaking` 里 12 个嘎枝逐刻场景（夜里刷出、被看着冻结、不看解冻、受伤放树脂、心被玩家破坏拆解、没人看时追击攻击 / 转头看时停住、心被活塞 / 爆炸非玩家移除当场消失、命令和刷怪蛋来源的未绑定个体、心的 UUID 失配、读档恢复绑定、无玩家归责的受击），逐刻比状态 / 家坐标 / 寻路代价 / 生命值 / 绑定 / 冻结 / 激活 / 拆解 / 树脂 / 玩家生命（20→17 证明走进近战范围并攻击）/ 挥击动画（证明 40 刻冷却），逐刻按原始位严格比位置（x/z）、生命、动画和所有离散字段，除 12 处已知三角函数表末位差外 0 不一致，没有任何放宽窗口：`IDLE` / `FIGHT` 的优先级照官方 `ActivityData.create` 从 10 起（早先错写成 0 会让 `MoveToTargetSink` 比官方早一刻起步），修好后两条寻路链同一刻起步。`--break-self-test creaking_freeze` / `creaking_bound` / `creaking_resin` / `creaking_attack` / `creaking_cooldown` / `creaking_active` / `creaking_position` 七处改坏确认都报不一致；临时把攻击冷却改 1、把 `checkCanMove` 改成逐刻读玩家两处引擎改坏也都会报不一致。`chunk-content java` 的心裸 / 带绑定 UUID 两题存档往返全过。**已知限制**：Java 与 Bamboo 两边的大脑传感器起始延迟都定成 1、嘎枝随机源定成 `0x5EED_5EEDL`、闸门洗牌按同一 SplitMix64 种子重设（夹具重放官方 `Brain.Provider.makeBrain` 的两个 `nextInt(20)` 构造取数）以消除对拍里的随机漂移，真实世界里传感器扫描间隔 / 起始延迟 / 随机源各不相同。

- **大脑 AI**（`entity/mob/brain/`）：官方 `Brain` 的 Rust 版，给不用 `GoalSelector` 的新生物用。记忆带可选过期时间（`ExpirableValue`），没登记的记忆读作没有；传感器按 `scanRate` 扫描、起始延迟随机；活动带进入条件和退出时要清的记忆，`setActiveActivityToFirstValid` 换活动；行为有 `Behavior`（时长取世界随机源）、`BehaviorBuilder` 拼的一次性触发、`DoNothing`、`GateBehavior` / `RunOne` 四种。一刻顺序照 `Brain.tick`（记忆过期 → 传感器 → 按优先级启动 → 推进正在跑的），行为排列复刻官方 `TreeMap<优先级, HashMap<活动, LinkedHashSet>>` 的遍历顺序；大脑在 `customServerAiStep` 里跑，走目标选择器的生物不受影响。记忆按 `Brain.Packed` 的格式存盘（只存有编解码器的）。`mob-oracle` 逐刻比活动、正在跑的行为和全部记忆。
- **犰狳**：`/summon`、刷怪蛋、自然刷怪和生成期刷怪（`#armadillo_spawnable_on`）；恐慌、被疾跑或骑乘的玩家、亡灵或上次打它的生物吓到缩成球（`DANGER_DETECTED_RECENTLY`，偶尔窥视）、缩着挨打伤害按 `(伤害 − 1) / 2` 算、跟随蜘蛛眼诱惑、繁殖、幼崽跟大人、闲逛和环顾；定时掉鳞甲，刷子刷下鳞甲（扣刷子耐久）；状态同步、`state` / `scute_time` 存盘。`mob-oracle --only armadillo_` 9 个场景逐刻比大脑、缩球状态、状态计时和掉鳞甲倒计时，含骑乘和站立对照。
- **山羊**：`/summon`、刷怪蛋、自然刷怪和生成期刷怪（`#goats_spawnable_on`）；`finalizeSpawn` 用世界随机源（生成期用区域随机源）定长跳和冲撞冷却、2% 尖叫山羊、成年 10% 少一只角；核心、闲逛、长跳、冲撞四个活动：长跳在周围 11×11×11 里按距离平方加权抽落点（走得到的不跳）、四个角度洗牌、逐段检查碰撞、起跳 40 刻后跳出、落地减速；冲撞找最近的可冲撞目标（不是山羊、在世界边界内、能当敌人、看得见），在目标东南西北 4–7 格找走得到的起跑点、低头 20 刻后以 3 倍速冲过去，撞到活体打 `mob_attack_no_aggro` 伤害再按速度和药水击退（玩家也会被撞开），撞到 `#snaps_goat_horn` 方块掉一只角（角的乐器按 UUID 的 `hashCode` 选）；空桶挤奶，小麦繁殖（幼崽 2% 或随父母一方尖叫），摔落伤害少 10 点，长跳姿势同步并缩小碰撞箱；三个同步布尔值和 `IsScreamingGoat` / `HasLeftHorn` / `HasRightHorn` 存盘（`chunk-content` 重存对拍过，含大脑记忆）。传送（`/tp`、`/teleport`）照 `Entity.teleportSetPosition` 每次都 `setYHeadRot(yRot)`，经过 `Goat.setYHeadRot` 相对身体朝向 ±15 度的夹角；长跳每段弧线的 `noCollision` 照 `Level.noCollision` 也看船、潜影贝这类硬碰撞实体。`mob-oracle --only goat_` 12 个逐刻场景（两个闲逛、东西两侧石台长跳、潜影贝挡路的长跳、撞牛及荆棘反伤、正面和背对玩家冲撞、诱惑和挤奶、撞墙掉角、繁殖），另有 `goat_teleport_head` 直接比官方 `Goat.setYHeadRot` 对 12 组身体 / 头部朝向（含跨 ±180 度）夹出来的原始位。
- **青蛙**：`/summon`、刷怪蛋、自然刷怪和生成期放置（`#frogs_spawnable_on`，亮度够）；品种按群系标签选（`#spawns_warm_variant_frogs` 暖、`#spawns_cold_variant_frogs` 冷，其余温带），`finalizeSpawn` 用世界随机源抽长跳冷却。`FrogAi` 的六个活动：闲逛（漫步、蹲叫 60 刻）、游泳（`SmoothSwimmingMoveControl`，`TryFindLand` 按曼哈顿距离找岸）、长跳（`LongJumpToPreferredBlock`：5×9×9 里加权抽落点，一半的概率优先睡莲和大型垂滴叶，活板门和流体按 `FrogAi.isAcceptableLandingSpot` 判）、伸舌头（只吃大小 1 的史莱姆类；走近到 1.75 格内把猎物拉过来，6 刻后 `doHurtTarget`，打死当场移除；走不到的记进 `unreachable_tongue_targets` 100 刻）、产卵（两只喂粘液球后其中一只怀孕，走到水边在水面放蛙卵）和惊慌。寻路是 `Frog.FrogPathNavigation`（两栖、睡莲上面算 `OPEN`、深水加代价、水边不抄近路）；水里用 `Frog.travelInWater`，摔落伤害少 5 点，不吃水流，能在水下呼吸。青蛙 `canBeABaby` 为假：组里后来的成员照样可能被 `setAge(-24000)`，但不算幼年、年龄不涨（存档也不写 `Age`），这一只在重新载入前喂不出求爱——官方就是这样。品种、姿势（蹲叫 / 长跳 / 伸舌头）和舌头目标同步给客户端，`variant` 存盘（`chunk-content` 重存对拍过，含 `is_pregnant` / `is_in_water` 记忆）。`mob-oracle --only frog_` 逐刻比对（平地、睡莲池塘、石台长跳、水池上岸、开阔水域、吃史莱姆、玻璃罩里够不到的史莱姆、繁殖产卵、挨打和摔落、负年龄）；自然刷怪 `frog_day` / `frog_warm` / `frog_dim` 连品种和冷却一起比。
- **蝌蚪**：`/summon`、刷怪蛋、蛙卵孵化（计划刻到点方块碎掉，孵出 2–5 只不会消失的蝌蚪）和蝌蚪桶。它是 `AbstractFish`：鱼的惊慌、躲玩家（`AvoidEntityGoal`）、随机游泳三个目标和 `TadpoleAi` 的大脑（跟随粘液球、游泳漫步）一起跑，离水扑腾、掉氧气；移动和看的控制是 `SmoothSwimmingMoveControl` / `SmoothSwimmingLookControl`。喂粘液球把剩余时间缩掉一成，金蒲公英锁住 / 解开年龄；年龄到 24000 刻变成青蛙（`convertTo`，按所在群系定品种，新青蛙不会消失）。`Age` / `AgeLocked` 存盘，`FromBucket` 恒写真，桶里带年龄。`mob-oracle --only tadpole_` 8 个场景逐刻 0 不一致（游泳、引诱加喂食和锁年龄、挨打、岸上扑腾、水里和岸上长成青蛙、装桶）。
- **青蛙和蝌蚪的已知限制**：青蛙吃小岩浆怪按自己的品种掉蛙明灯（品种随伤害来源带过去，`frog_tongue_magma_*` 逐刻比掉落物）；青蛙吃小史莱姆的三个场景逐刻比掉落物，并检查正好掉一个粘液球；两处水岸的繁殖场景逐刻比怀孕记忆、产卵时刻和坐标。长跳向量里的 `Math.sin` / `Math.cos` 用正确舍入的值：JVM 的英特尔桩代码大约每 800 次有一次差一个末位（`mc-bamboo-core` 的 `jmath`，`Math.atan2` 是 fdlibm 的逐位移植）。下落方块碰到蛙卵会将其砸碎，不掉物品；`oracle --only frogspawn` 比较水面和失去支撑时的计划刻、孵化声、世界随机源以及每只蝌蚪的坐标、朝向和持久性；`frogspawn_` 场景直接触发计划刻，比方块消失、孵化声、世界随机源、2–5 只蝌蚪的坐标、朝向和持久标记，另有失去支撑的对照。长成青蛙之后的那只青蛙不在对拍夹具里（只比变的那一刻的移除、世界随机源和大脑）。青蛙 `age` 是负数时客户端同步的 `DATA_BABY_ID` 官方为真、Bamboo 为假（客户端对青蛙不看这一位）。产卵声以青蛙为发声实体，音源为 `BLOCKS`。两个繁殖场景逐刻比较音源、位置、音量和音高。
- **大脑生物的已知限制**：`RunOne` 和山羊长跳角度的洗牌在官方用不带种子的随机源（`ShufflingList` 的 `generateUniqueSeed`、`Collections` 的静态 `Random`），Bamboo 按出生时生物随机源的状态和序号算种子，对拍两边按同一公式重设；传感器起始延迟官方取 `Sensor` 的静态随机源，Bamboo 取不到同一串数，对拍按官方报的值设。官方几个静态 `TargetingConditions` 的距离跟着「最后一个扫描的传感器」的跟随距离变，Bamboo 每个生物用自己的跟随距离。并行（性能）模式下世界随机源读作 0：行为时长取最短、长跳按列表顺序抽落点。山羊冲撞的目标检测把玩家排在生物后面（官方按实体分区的顺序）；撞玩家时照 `RamTarget` 在伤害之外再用 `mobAttack(山羊)` 单独问一次 `applyItemBlocking`，挡下了击退减半（攻击力够上盾牌 3 点门槛时多扣一次耐久，`mob-oracle --only shield_goat` 逐刻对拍）；被撞者的 `doPostAttackEffects`（荆棘）已接（见「命中后附魔效果」）；盔甲架已建模，山羊长跳目标按官方排除它。山羊繁殖的亲本和幼崽都逐刻比对（`goat_breed`）。
- **拴绳**：`Leashable` 已接入——手持拴绳右键可拴的生物拴到玩家（创造模式不扣拴绳）、右键已拴在自己身上的生物解开并掉一根拴绳、剪刀剪断牵着的和牵着这个生物的所有绳子（扣剪刀 1 耐久）、拴绳结实体（`leash_knot`）挂到栅栏上（手持拴绳或空手右键栅栏走 `LeadItem.bindPlayerMobs`）、空手右键结把结上的生物转回玩家（`LeashFenceKnotEntity.interact` 的 knot→player 方向，已接到游戏层 `on_interact_entity`）、每刻 `whenLeashedTo` 把家设到牵引者附近（半径 5）、近距离按 `PathfinderMob.closeRangeLeashBehaviour` 打开 `MOVE` 控制位并导航到离牵引者 2 格处（玩家牵动物走时动物自己跟着走，弹性拉扯只是兜底；`Llama.followLeashSpeed=2`、`shouldStayCloseToLeashHolder` 除悦灵 / 快乐恶魂恒真，马科 / 骆驼 `onElasticLeashPull` 停下吃草 / 从坐姿站起）、以及按距离弹性拉扯 / 断裂（断裂距离 12、弹性距离 6，角动量和按轴弹性照官方字节码逐位对齐）、牵引者下线 / 死亡时解绳、`notifyLeasheeRemoved`（绳子全断结消失）、栅栏被拆时结消失并放 `item.lead.untied`、`leash` 键存档（实体 UUID 或结的位置）并读档重连、`set_entity_link` 拴上 / 解开 / 进视野时照官方发。`canBeLeashed` 照各生物的官方覆盖（敌对生物大多不能拴，狼看愤怒、鹦鹉螺看 `isAggravated`、硫磺方块怪看有没有身体物品、海龟 / 鱼 / 蝙蝠 / 熊猫 / 村民不能拴）。对拍：`mob-oracle --only leash` 八个逐刻场景共 648 刻，逐刻比牛的位置 / 速度 / 四个朝向 / 随机源 / 绳状态（牵引者种类、角动量）/ 掉落 / 结的存活。五个 `NoAI` 场景（拴玩家走远的弹性段 + 超距断绳、拴到栅栏、从栅栏解回、剪刀剪绳、拆栅栏结被打掉）只比拴绳物理；三个开着 AI 的场景 `leash_ai_follow` / `leash_ai_stop` / `leash_ai_snap`（玩家牵牛走、牛跟着走、玩家停下牛停在附近、超距断绳）另外逐刻比导航路径和正在跑的目标类名——`leash_ai_follow` 里官方牛自己从 x=0.5 走到 x=6.4，78 刻有路径、35 刻有运行目标，Bamboo 全对上，0 不一致（只剩这台 ARM Mac 的 `Mth.COS_TAB` / `ASIN_TAB` 平台末位差，与所有场景共有）。逐刻对拍发现并修正了弹簧力方向、服务端玩家 `getKnownMovement` 恒零、dampening 用被拴生物自己的 movement、`setLeashedTo` 保留角动量、断绳帧仍应用 `yRot -= angularMomentum` 五处物理偏差，并据此补齐了 `closeRangeLeashBehaviour` 让牛自己跟着走。`--break-self-test leash_attach` / `leash_motion` / `leash_holder` / `leash_nav` 四处改坏都能抓到不一致（第四处让 `closeRangeLeashBehaviour` 不调导航，三个 AI 场景各报 78 刻差异）；`chunk-content` 加了实体 / 结两种 `leash` 存档形态和 Bamboo 生成写出的往返题目（官方 `load -> save` 与 Bamboo `read -> write` 逐键比），`player-data` 回归无破坏。船牵船用单点弹簧，快乐恶魂牵船才用四点，牵牛仍用单点。两种驱动都逐刻检查转动牵引者对船的影响。`CamelHusk`、`ZombieHorse`、`ZombieNautilus` 按第一名乘客是否继承 `Mob` 判断控制权，已驯服的僵尸马不受骑手限制。**已知限制**：鹦鹉螺 `isAggravated()` 官方看 `ANGRY_AT` 或 `ATTACK_TARGET` 大脑记忆，Bamboo 没建模 `ANGRY_AT`，只认 `ATTACK_TARGET`；拴绳结被打掉的 `dropItem` 在 26.3 只放音效、不掉拴绳，与官方一致。
- **嗅探兽**：`/summon minecraft:sniffer` 和刷怪蛋；14 血、0.1 速，成年 1.9×1.75（眼高 1.05）、幼年减半，挖掘时换成 1.35 高的矮尺寸。照 26.3 `SnifferAi` 接四个活动（core / idle / sniff / dig）和六个专属行为（`Sniffing` / `Searching` / `Digging` / `FinishedDigging` / `Scenting` / `FeelingHappy`）：闲逛、被诱惑、恐慌，成年且没诱惑 / 恐慌 / 求爱 / 在水里时嗅闻，用 `LandRandomPos` 五档落点找 `#sniffer_diggable_block` 且走得到的位置，走过去（SEARCHING）→ 挖（DIGGING，160–180 刻）→ 起身（RISING）→ 按 `gameplay/sniffer_digging` 礼物表掉火把花种子或瓶子草荚，把位置写进 `SNIFFER_EXPLORED_POSITIONS`（最多 20 个）并进入 9600 刻 `SNIFF_COOLDOWN`，挖过的位置不再挖。喂 `#sniffer_food`（火把花种子）让两只求爱，繁殖不生幼崽而是下一颗嗅探兽蛋（掉落物）加经验球。`DATA_STATE`（index 18、35 号 `SNIFFER_STATE` 序列化器）和 `DATA_DROP_SEED_AT_TICK`（index 19、INT）同步给客户端，动画靠它们驱动；`SNIFFER_EXPLORED_POSITIONS` / `SNIFF_COOLDOWN` 存档。`SnifferEggBlock` 计划刻分三阶段孵化，普通方块 24000 刻、底下是苔藓块（`#sniffer_egg_hatch_boost`）12000 刻，第三阶段拿掉方块孵出一只幼年嗅探兽。对拍：`mob-oracle --only sniffer_` 的 `sniffer_dig_23/37/53/101`（完整挖掘闭环加掉种子，逐刻比位置 / state / 记忆 / 世界战利品随机序列 / 掉落物）、`sniffer_interrupted`（挖掘中受击，恢复体型并逃跑）、`sniffer_wander_11`（闲逛对照）、`sniffer_breed`（产蛋加经验球），除 12 处已知三角函数表外 0 不一致；`chunk-content java` 的带 `Brain` 记忆重存和 fresh sniffer 用例（583 checks 全过）；三处 `--break-self-test sniffer_state` / `sniffer_brain` / `sniffer_drop` 都报不一致；另有蛋孵化三阶段 / 苔藓加速、记忆往返、挖过不再挖的 Rust 单测。拴住的嗅探兽会停止嗅探。**已知限制**：嗅探兽蛋另可靠刷子刷温暖海洋遗迹的可疑沙子获得（见「考古刷子」）；`oracle --only sniffer_egg` 比较泥土和苔藓上的三个孵化阶段、计划刻延迟、破碎事件以及幼体的坐标、朝向和年龄；挖掘粒子和搜寻音是客户端效果，服务端只对齐状态、取数和声音事件。

- **快乐恶魂和干恶魂方块**：`/summon minecraft:happy_ghast`、刷怪蛋，以及泡水的 `dried_ghast` 方块孵化。干恶魂方块照 `DriedGhastBlock` 走含水（`WATERLOGGED`）、四级 `hydration`、`FACING` 和 5000 刻计划刻：含水时每次计划刻放 `block.dried_ghast.transition` 并升一级、发 `BLOCK_CHANGE` 游戏事件，吸满（3）时拿掉方块、在底心孵出一只朝 `FACING` 的幼年快乐恶魂（年龄 -24000）并放 `entity.ghastling.spawn`；脱水的方块退一级（无声音）。`randomTick` 在含水或水合等级大于 0 时补排计划刻。`oracle --only dried_ghast` 的 64 道固定题覆盖四个朝向、含水与否和全部水合等级的随机刻与计划刻，孵化时还比幼体位置、年龄、朝向与声音。快乐恶魂 20 血、`FLYING_SPEED=0.05`、跟随 / 诱惑距离 16、相机距离 8，成年 4×4（眼高 2.6）、幼年 `scale(0.2375)` → 0.95×0.95（眼高 0.46875），幼年两套 `entity.ghastling.*` 声音 / 成年 `entity.happy_ghast.*`，音高恒 1、音量幼年 1 / 成年 4，没有脚步声也没有摔落伤害，不能求爱 / 繁殖。幼年大脑照 `HappyGhastAi` 接五传感器（`AdultSensorAnyType` 只认 `#followable_friendly_mobs` 的成年个体）和三张活动表（CORE 的 Swim / AnimalPanic / LookAtTargetSink / MoveToTargetSink / CountDownCooldownTicks，IDLE 的 FollowTemptation（`lookInTheEyes=true`，走路目标取玩家眼睛那一格）/ 两种 BabyFollowAdult / RunOne{RandomStroll.fly, SetWalkTargetFromLookTarget}，PANIC 空表且以 `IS_PANICKING` 为入口条件）；喂 `#happy_ghast_food`（雪球）按 `AgeableMob.ageUp` 加速长大。幼年用 `FlyingMoveControl(this, 180, true)` 和 `BabyFlyingPathNavigation`（不开门、可浮水、路径长 48），成年 `adultGhastSetup` 换成 `GhastMoveControl(this, true, isOnStillTimeout)`、`HappyGhastLookControl`（折角 / 直接写朝向 / 对着水平速度）、普通寻路器和三个目标（优先级 3 悬停、4 `TemptGoal.ForNonPathfinders`、5 `Ghast.RandomFloatAroundGoal`，其 `isGoodTarget` 要求目标格空气且六方向 16 格内有方块），并停大脑清记忆；`travel` 走 `travelFlying(FLYING_SPEED × 5/3)`（无重力、速度整体 ×0.91），长大跨尺寸时按 `fudgePositionAfterSizeChange` 把脚底对齐。成年 BODY 槽可穿十六色挽具（`equippable`：穿上 / 剪刀脱下各带装备音、脱下掉回原物品并扣剪刀耐久），十六种挽具染色配方（任意非目标色挽具 + 对应染料）和发射器给成年快乐恶魂穿挽具都已接好（幼年 `canUseSlot(BODY)` 为假）；空手右键穿了挽具的成年恶魂上车；`HappyGhast.canAddPassenger` 放宽到四名，四个 `PASSENGER` 附着点 `(0,4,1.7)/(-1.7,4,0)/(0,4,-1.7)/(1.7,4,0)` 按乘客下标 clamp，第一名玩家乘客是控制者（穿了挽具且不在悬停超时），`tickRidden` 把朝向按 0.08 插值并抄到头 / 身，`getRiddenInput` 用 `FLYING_SPEED × 3.9` 和玩家俯仰 / 跳跃算飞行向量，下车点固定 `(x, bb.maxY, z)`。服务端对玩家骑着的载具只维护朝向 / 悬停和乘客座位，**位置由客户端权威**：`Entity.getMoveSimulationType()` 对玩家是 `AUTHORITATIVE_SIDE_AND_SERVER`，载具 `isClientAuthoritative()` 因控制者是玩家而为真，`canSimulateMovement()` 在服务端为假，`travelRidden` 只跑 `tickRidden` 再把速度清零；玩家报上来的位置走 `ServerboundMoveVehiclePacket` / `on_move_vehicle`。头顶有玩家时 `serverStillTimeout` 设 10 刻、同步 `STAYS_STILL`（index 19 BOOLEAN），`IS_LEASH_HOLDER`（index 18 BOOLEAN）随 `leashHolderTime`；`still_timeout` 无条件存档；不满血时在云层（`isInClouds`：云色 alpha 非零且实体跨过 `[192.33,196.33]`）或降水群系每 20 刻、否则每 600 刻回 1 血，`checkRestriction` 按「成年且 BODY 槽空着」把家半径设 64，其余 32。拴绳覆盖 `leashElasticDistance=10` / `leashSnapDistance=16`、`shouldStayCloseToLeashHolder=false`、`supportQuadLeashAsHolder=true`（`getQuadLeashHolderOffsets` 的四角按宽 / 高公式）、`getLeashOffset=ZERO`、`onElasticLeashPull` 停移动控制；`Leashable.createQuadLeashOffsets` 和共享四角附着点、四点弹簧合力 ×0.25 也接进了拴绳物理。对拍：`mob-oracle --only happy_ghast` 六个 `NoAI` 逐刻场景（孵化 7 刻、喂雪球 61 刻、穿 / 脱挽具 41 刻、四座骑乘与朝向 61 刻、四点拴绳拉扯 41 刻、存档往返）逐刻比位置 / 朝向 / 血量 / 年龄 / 尺寸 / BODY 槽 / 乘客数 / 悬停超时 / 两项布尔元数据 / 大脑快照 / 随机源 / 干恶魂方块是否移除 / 被拴牛的位置与绳状态，并逐字比大脑结构表；另有五个**开着 AI** 的逐刻场景 `happy_ghast_ai_adult`（成年自由飘浮 121 刻）、`happy_ghast_ai_baby`（拿雪球的玩家 + 大脑 + 飞行寻路 121 刻）、`happy_ghast_ai_grow`（长大那一刻换控制 / 目标 81 刻）、`happy_ghast_ai_still`（静止超时 31 刻）、`happy_ghast_ai_ride`（玩家骑乘的服务端维护部分 31 刻），逐刻比位置 / 速度 / 朝向 / 年龄 / 尺寸 / 移动控制目标 / 正在跑的目标 / 导航路径 / 大脑快照 / 家 / 悬停状态 / 随机源。除 12 处已知三角函数表末位差外 0 不一致；`--break-self-test happy_ghast_hatch` / `happy_ghast_harness` / `happy_ghast_quad` / `happy_ghast_age` / `happy_ghast_brain` / `happy_ghast_still` 六处旧改坏，加 `happy_ghast_ai_speed`（飞行速度乘错，319 处不一致）/ `happy_ghast_ai_grow`（长大不换目标表，91 处不一致）两处新改坏都能抓到；`chunk-content java` 加了三题 `still_timeout` / BODY 挽具 / 幼年年龄的重存和一题 fresh happy ghast（629 checks 全过）；另有方块计划刻、飞行控制 / 目标表 / 长大切换 / 云层回血周期 / 发射器装备 / 挽具染色的 Rust 单测。成年个体穿与不穿挽具时对手持挽具和雪球的反应、7 格内停飞和冷静期有逐刻对拍。**已知限制**：`canBeCollidedWith`、`getWalkTargetValue` 的逐刻运行分支没有单独场景；`RunOne` 的飞行闲逛在幼年 AI 场景里靠两边都从同一个已存在的 `WALK_TARGET` 起步避开官方无种子洗牌的分叉（洗牌种子公式两边一致，仍按官方夹具重设）；`Leashable.supportQuadLeash()` 官方只有船覆盖，Bamboo 已建模船并接了船作为被拴方的四点弹簧。快乐恶魂牵船时可以用四点弹簧，牵牛时用单点；逐刻场景只核了牵牛。四点拴绳已经接入更新。拴着船时 `tickLeash` 每刻经 `whenLeashedTo` → `notifyLeashHolder` 把 `leashHolderTime` 设成 5，`IS_LEASH_HOLDER` 照官方跟着亮（单元测试覆盖）；干恶魂方块的 `animateTick` 粒子（`WHITE_SMOKE` / `HAPPY_VILLAGER`）和环境音走 `playLocalSound` / `addParticle`，是纯客户端效果，服务端不发。
- **烈焰人**（分支 `nether-mobs-b`）：`/summon minecraft:blaze`、烈焰人刷怪蛋和刷怪笼（`SpawnData` 换成烈焰人）都能生成。属性、尺寸和目标照 26.3 `Blaze`：20 血 / 6 攻击 / 0.23 移速 / 48 跟随，0.6×1.8（眼高 1.53），10 点经验，防火（`fireImmune`：不着火、不吃岩浆和火的伤害），`#fall_damage_immune` 不摔伤；构造时 `WATER` 寻路代价 -1、`LAVA` 8、`FIRE` / `FIRE_IN_NEIGHBOR` 0。目标表 `BlazeAttackGoal(4)`、`MoveTowardsRestrictionGoal(5)`、`WaterAvoidingRandomStrollGoal(7, 1.0, 0.0)`、`LookAtPlayerGoal(8)`、`RandomLookAroundGoal(8)`，目标选择器 `HurtByTargetGoal(1).setAlertOthers()`、`NearestAttackableTargetGoal<Player>(2, mustSee)`。悬浮：`aiStep` 没着地又在下落时竖直速度乘 0.6；`customServerAiStep` 每 100 刻用 `triangle(0.5, 6.891)` 重抽 `allowedHeightOffset`，目标眼睛比自己高出这个量就往上加速。`BlazeAttackGoal` 照字节码：贴脸（距离² < 4）每 20 刻近战一次；跟随距离内看得见时先蓄力 60 刻（`DATA_FLAGS_ID` 第 0 位，客户端显示着火、服务端 `isOnFire()` 也读它），然后每 6 刻一发、共三发小火球（`sqrt(sqrt(d²)) * 0.5` 的三角散布，从 `getY(0.5) + 0.5` 射出，事件 1018），歇 100 刻再来；看不见目标 5 刻以上就不再靠近。小火球复用投掷药水那组的 `SmallFireball`（点火 5 秒、5 点 `fireball`）。怕水：`isSensitiveToWater` 为真，在水里（和末影人同一条路径，下雨时也一样）每刻 1 点 `drown`；喷溅水瓶按投掷药水那组的实体类型判断打它。死亡按 `entities/blaze` 掉落（`killed_by_player` 才掉 0–1 根烈焰棒，抢夺加 0–1）。环境 / 受伤 / 死亡音效、标志位元数据同步给客户端；烈焰人没有自己的存档键。刷怪规则：`blaze::SPAWN_PLACEMENT`（`ON_GROUND` + `MOTION_BLOCKING_NO_LEAVES`）和 `blaze::check_spawn_rules`（`Monster.checkAnyLightMonsterSpawnRules`：非和平、刷怪笼或脚下方块合法，不看亮度）是带单测的纯函数，岩浆块对防火生物算合法落脚（`MAGMA_BLOCK.isValidSpawn`）。
- **恶魂和大火球**（分支 `nether-mobs-b`）：`/summon minecraft:ghast`（含 `ExplosionPower`）、恶魂刷怪蛋、刷怪笼都能生成；`/summon minecraft:fireball`（含 `ExplosionPower` / `acceleration_power`）和 `minecraft:small_fireball` 也能直接造火球。恶魂照 26.3 `Ghast` 和四个内部类：10 血 / 100 跟随 / 0.06 飞行速度，4×4（眼高 2.6），5 点经验，防火、不摔伤；`travelFlying`（无重力，空中每刻乘 0.91、水里 0.8、岩浆 0.5）。`GhastMoveControl` 每 2–6 刻朝目标点加一次 `FLYING_SPEED * 5/3` 的速度，`canReach` 沿路逐格查碰撞，撞墙就停下；`RandomFloatAroundGoal` 在没有目标点、到了（距离² < 1）或太远（> 3600）时挑 16 格内的新点；`GhastLookGoal` 没目标时朝速度方向、有目标时朝目标；`GhastShootFireballGoal` 看见 64 格内的目标就蓄力，第 10 刻尖叫（事件 1015），第 20 刻在面前 4 格处射一枚大火球（事件 1016），然后 `chargeTime = -40`；`isCharging`（`DATA_IS_CHARGING`）同步给客户端。目标选择器只有 `NearestAttackableTargetGoal<Player>`（每 10 刻、高度差不超过 4 格）。音效走 `HOSTILE`、音量 5.0。死亡按 `entities/ghast` 掉恶魂之泪和火药（被打回去的火球打死时按 `direct_entity` 条件掉唱片），经验固定 5。存档只有 `ExplosionPower`（字节，读档缺省 1）。大火球是 `LargeFireball`：飞行和小火球同一套 `AbstractHurtingProjectile.tick`；打中实体打 6 点 `fireball`（没主人是 `unattributed_fireball`）、不点火；不管打中什么都在自己的位置按威力爆炸（`ExplosionInteraction.MOB`），`mob_griefing` 关着时不破坏方块也不放火；伤害类型有主人时是 `player_explosion`（官方按主人是否活体，不只玩家）。玩家左键打火球照 `Player.attack` → `deflectProjectile`：`#redirectable_projectile` 按玩家视线改向（`AIM_DEFLECT`），主人换成玩家，加速度回到 0.1，播 `PLAYER_ATTACK_NODAMAGE`；这种火球打中恶魂，恶魂吃 1000 点（`Ghast.hurtServer`）。玩家用打回去的火球打死恶魂，击杀记录带上致命一击的摘要（伤害类型、直接实体和造成者的类型、`isDirect`），`player_killed_entity` 的 `killing_blow`（`tags` / `direct_entity` / `source_entity` / `is_direct`）照它判断，`nether/return_to_sender` 能拿到。发射器射火焰弹在 26.3 是小火球，没改。刷怪规则：`ghast::SPAWN_PLACEMENT` 和 `ghast::check_spawn_rules`（`checkGhastSpawnRules`：非和平、`nextInt(20) == 0`，再 `checkMobSpawnRules`）是带单测的纯函数。
- **烈焰人和恶魂的对拍**：`mob-oracle --only nether_` 有 14 个逐刻场景共 1874 刻（烈焰人闲逛悬浮、追玩家三连火球、目标在高处往上飘、打牛、贴脸近战、站水里受伤、被玩家打死掉落；恶魂闲逛漂浮、射玩家（开 / 关 `mob_griefing`）、玩家转头左键把火球打回去打死恶魂、被玩家打死掉落；没主人的大火球撞牛（开 / 关 `mob_griefing`）），逐刻比每个实体的位置 / 速度 / 朝向 / 血量 / 着火刻数 / 随机源 / 自己的字段（攻击步、蓄力、标志、浮动刻数、加速度、威力）、玩家血量和着火刻数、改过的方块、世界事件和世界随机源，0 不一致（只剩 12 处已知三角函数表末位差）。`entity-oracle` 的 `blaze` / `ghast` / `fireball` 三例存档往返逐键 0 不一致；`loot-oracle --entity-table minecraft:entities/blaze` 和 `.../ghast` 各 4000 例 0 不一致；`advancement-trigger-oracle` 加了三题 `player_killed_entity`（打回去的火球打死恶魂、近战打死恶魂、火球打死别的生物），共 4524 个判定 0 不一致。改坏确认（改生产代码，看到差异后改回）：三连间隔 6→7（`nether_blaze_player` 第 67 刻起不一致）、下落减速 0.6→0.5（`nether_blaze_high` 第 9 刻；`nether_blaze_idle` 里烈焰人一直站在地上，抓不到）、烈焰人不走水里受伤（`nether_blaze_water` 第 1 刻）、恶魂第 20 刻开火改第 21 刻（`nether_ghast_player` 第 25 刻）、大火球命中伤害 6→5（`nether_ghast_player` 第 41 刻；`nether_fireball_cow` 里牛被爆炸一起炸死，抓不到）、打回去的加速度 0.1→0.05（`nether_ghast_deflect` 第 37 刻）、`ExplosionPower` 存档键写错（`entity-oracle` 2 处）、`killing_blow` 判断取反（`advancement-trigger-oracle` 2 处）。
- **烈焰人和恶魂的已知限制**：箭、雪球等投射物会撞上大火球。有射手的箭先按射手视线改变火球方向，再弹开；无主箭同样弹开，火球保持原速度。`nether_environment_` 在下界荒地的流动岩浆和灵魂沙峡谷的灵魂火中，逐刻比较烈焰人和恶魂的移动、火球、爆炸点火、方块变化和随机源。爆炸在灵魂土上点燃灵魂火。
- **疣猪兽和僵尸疣猪兽**（分支 `nether-mobs-d`）：`/summon minecraft:hoglin` / `minecraft:zoglin`（含 `IsImmuneToZombification`、`TimeInOverworld`、`CannotBeHunted`、`IsBaby`）和两种刷怪蛋都能生成。属性、尺寸照 26.3：40 血 / 0.3 移速 / 0.6 击退抗性 / 攻击击退 1 / 攻击 6，1.3964844×1.4（幼年 0.75×0.85、眼高 0.625），僵尸疣猪兽防火；疣猪兽是 `Animal` 加 `Enemy`（叫声间隔 120、能繁殖、能拴），僵尸疣猪兽是 `Monster`（也能拴）。两种都由大脑驱动：疣猪兽照 `HoglinAi` 的 IDLE / FIGHT / AVOID 三个活动和 `HoglinSpecificSensor`（以自己为中心 8×4×8 按曼哈顿顺序找 `#hoglin_repellents` 里最近的驱避物，数看得见的成年猪灵和成年疣猪兽），记得驱避物就被安抚（`PACIFIED` 200 刻，不打人、不求爱）并以 1.0 速离开 8 格；只打看得见的可攻击玩家；挨打的成年个体还手并叫看得见的成年同伴一起打，幼年挨打就退避（`AVOID_TARGET` 100–400 刻），打猪灵时猪灵多就整群撤退。僵尸疣猪兽照 `Zoglin` 的大脑打最近的、不是僵尸疣猪兽和苦力怕的可攻击活体，挨打就换成打它的那个。顶飞攻击照 `HoglinBase.hurtAndThrowTarget`：伤害 `攻击/2 + level.random.nextInt(攻击)`（幼年就是 0.5），成年打中（或被盾挡下时的 `blockedByItem`）再按「攻击击退 − 目标击退抗性」往外顶（`nextInt(21) - 10` 直接当弧度转，玩家的击退抗性从游戏层读）。走路落点：离驱避物 8 格内 -1，绯红菌岩 10。在 `piglins_zombify` 为真的维度（读 D0 的维度事实表，主世界、末地为真）不免疫的疣猪兽每刻数 `TimeInOverworld`，超过 300 刻播转化音效、变成带 200 刻反胃的僵尸疣猪兽（`ConversionParams.single(this, true, false)`，没有世界事件）。生成时两种都有 20% 幼年；疣猪兽经验成年 5 / 幼年 3（幼年不掉战利品），僵尸疣猪兽按 `Monster` 的规则幼年也掉腐肉和 5 点经验；战利品表 `entities/hoglin`（生猪排 2–4，着火或火焰附加时熟猪排，皮革 0–1）、`entities/zoglin`（腐肉 1–3）。音效：疣猪兽叫声按活动换（AVOID 或正在转化 → 退缩，FIGHT → 生气，记得驱避物 → 退缩），活动一变就叫一声；僵尸疣猪兽进 FIGHT 时生气地叫。疣猪兽的 `DATA_IMMUNE_TO_ZOMBIFICATION`（18 号）和僵尸疣猪兽的幼年位同步给客户端。刷怪规则：`hoglin::check_spawn_rules`（脚下不是下界疣块）是带单测的纯函数，僵尸疣猪兽走 `checkAnyLightMonsterSpawnRules`。猪灵那组要用的接口：`MobPublic::hoglin_can_be_hunted`（`Hoglin.canBeHunted`）、`nearest_repellent` / `pacified` / `avoid_target` / `nearest_visible_adult_piglin` / `nearest_visible_adult_hoglins` / `visible_adult_piglin_count` / `visible_adult_hoglin_count` 七种记忆和 `Activity::Avoid`。
- **疣猪兽的对拍**：`mob-oracle --only nether_` 加了 12 个逐刻场景共 2352 刻（疣猪兽在半边绯红菌岩上闲逛两种种子、顶飞玩家、幼年和成年一起打玩家、诡异菌安抚后走开、主世界第 301 刻变成僵尸疣猪兽、被僵尸疣猪兽打了还手并叫同伴、幼年挨打退避、成年 / 着火 / 幼年被玩家打死掉落；僵尸疣猪兽打牛、打玩家、成年和幼年被打死掉落），复用烈焰人那组的逐刻比对（全部实体的位置 / 速度 / 朝向 / 血量 / 着火 / 随机源 / 自己的字段、方块、世界事件、世界随机源），另加每只大脑生物的大脑快照（活动、正在跑的行为、全部记忆）和玩家速度。`entity-oracle` 的 `hoglin` / `hoglin_baby` / `zoglin` / `zoglin_baby` 四例存档往返；`loot-oracle --entity-table minecraft:entities/hoglin` 和 `.../zoglin` 各 4000 例 0 不一致。
- **疣猪兽的对拍范围**：绯红森林的自然刷怪与堡垒遗迹模板都可生成疣猪兽。行为对拍都在主世界假世界里跑，「在下界不僵尸化」只有事实表和单测覆盖。已知差异：攻击者武器附魔的 `doPostAttackEffects` 已接在生物近战的公共路径上，疣猪兽自己拿不到武器、恒为空；成年疣猪兽反击前检查视线和跟随距离（`nether_hoglin_hit_`）。近战攻击者正在推进、暂时不在表中时，位置和类型来自伤害源，视线终点取该物种成年默认眼高，不能还原幼体姿态和隐身。
- **炽足兽**（分支 `nether-mobs-c`）：`/summon minecraft:strider`（带 / 不带 NBT）和炽足兽刷怪蛋（对着岩浆源用也行）都能生成。属性、尺寸和目标照 26.3 `Strider`：`Animal` 的属性加移速 `0.175F`、生命 20，成年 0.9×1.7、幼年 `BABY_DIMENSIONS` 0.45×0.85（眼高 0.4375、乘客挂点 0.65625），防火（不着火、不吃岩浆和火的伤害），怕水（`isSensitiveToWater`，水里 / 雨里 / 水瓶都掉血）。寻路代价：水 -1，岩浆 / 火 / 邻近火 0。目标表：惊慌 1.65、繁殖、诱惑 1.4（`#strider_tempt_items`，不怕惊吓）、`StriderGoToLavaGoal`（8 格内找「岩浆格、上一格陆地可通行」的目标，不在岩浆里才用，每 20 次尝试重算路径，目标就是岩浆格本身）、跟随父母、随机漫步（间隔 60）、看玩家、环顾、看别的炽足兽。`getWalkTargetValue` 岩浆格给 10，自己在岩浆里时别的格子给负无穷；`StriderPathNavigation` 把岩浆也算稳定落点。
  - **岩浆上行走**：岩浆源（`LEVEL == 0`）对炽足兽有 `column(16, 0, 8)` 的碰撞形状（`LiquidBlock.getCollisionShape` 加 `canStandOnFluid`：实体底面在半格之上、上一格不是岩浆），在实体碰撞收集里按实体另算，别的实体不受影响。脚下格是岩浆时 `travel` 按空中走；`floatStrider` 在岩浆里时，站在岩浆面上就算着地，否则减速往上浮；寻路起点照 `WalkNodeEvaluator.getStart` 越过岩浆取最上面那格。在岩浆里摔落距离直接清零，步长 `moveDist + 0.6`，脚步声分 `strider.step` / `strider.step_lava`（音量 1）。
  - **发抖**：有 AI 时每刻看脚下格和 `getBlockStateOnLegacy` 在不在 `#strider_warm_blocks`、身上有没有岩浆，骑在不发抖的炽足兽上也算暖和。冷了就设 `DATA_SUFFOCATING`，并挂 `minecraft:suffocating`（-0.34，`ADD_MULTIPLIED_BASE`）移速修饰符，同步位和属性包都照官方发。被诱惑时 `nextInt(140)` 叫一声 `strider.happy`，惊慌时 `nextInt(60)` 叫 `strider.retreat`，这两种状态下没有环境音。
  - **繁殖**：喂诡异菌（`#strider_food`）求爱 / 长大，吃的声音 `strider.eat`（音高取自己的随机源），后代不选花纹。
  - **骑乘**：装鞍（右键、发射器都行，幼年不能装，装鞍声 `strider.saddle`，剪刀能剪下来）。上了鞍、没人骑、不潜行、手里不是食物时右键骑上去，`canAddPassenger` 还要求它的眼睛不在岩浆里。第一位乘客、任一只手拿诡异菌钓竿的玩家是控制者（`execute on controller` 一样）。`tickRidden` 照骑手转向；`getRiddenSpeed` = 移速 ×（发抖 0.35 / 不发抖 0.55）× 加速系数。右键诡异菌钓竿走 `ItemBasedSteering.boost`：`DATA_BOOST_TIME` 同步，每次 1 点耐久，用坏变回钓竿，没加速成只记 `ITEM_USED`。载具移动校验的碰撞也站在岩浆上。下车照 `Strider.getDismountLocationForPassenger`：骑手朝向及 ±22.5° / ±45° 五个方向，从包围盒顶往下逐格，跳过岩浆格，三种姿势依次试。骑乘统计记 `strider_one_cm`。
  - **生成和存档**：`finalizeSpawn` 成年时先 `nextInt(30)`，命中且开着刷怪物时造一个僵尸猪灵骑手（构造后抽 `Zombie.getSpawnAsBabyOdds`，按 `ZombieGroupData(是否幼年, false)` 跑 `finalizeSpawn(JOCKEY)`，主手换成诡异菌钓竿），自己上鞍并设成必掉；没命中再抽 `nextInt(10)`，命中就让一只小炽足兽（`setAge(-24000)`）骑上来。有骑手时组数据换成 `AgeableMobGroupData(0)`，否则换成 `AgeableMobGroupData(0.5)`。骑手和官方 `spawnJockey` 一样在父实体的 `finalizeSpawn` 里当场构造、跑完它自己的 `finalizeSpawn`，父实体进表后再进表骑上去，世界随机源的取数顺序和官方一致。骑在炽足兽上的僵尸猪灵按炽足兽的寻路代价挑落点（`shouldPassengersInheritMalus`）。刷怪放置 `IN_LAVA`（边界内、这一格是岩浆）和 `checkStriderSpawnRules`（往上越过岩浆，第一格非岩浆要是空气）是带单测的纯函数，`checkSpawnObstruction` 只看实体遮挡，都已接进 `natural.rs` 的分派。死亡按 `entities/strider` 掉线，上了鞍的再必掉鞍。炽足兽没有自己的存档键（鞍走 `equipment`，幼年走 `Age`）。
- **炽足兽的对拍**：
  - `mob-oracle --only strider`：9 个逐刻场景（岩浆湖上闲逛两个种子、岸上发抖走回岩浆两个种子、挨打惊慌、拿诡异菌诱惑、小炽足兽骑在大的身上（岩浆上 / 岸上）、着火当场熄灭），逐刻比位置 / 速度 / 朝向 / 血量 / 着地 / 路径 / 正在跑的目标 / 随机源 / 状态列（发抖、加速时长、鞍、移速原始位）/ 出站包；
  - 同一组里还有 80 题骑乘：上鞍 / 没上鞍 / 幼年 × 七种手持 × 潜行与否的右键结果，发抖和不发抖各四种磨损的加速（逐刻速度和朝向），六种地形 × 五个骑手朝向的下车落点；
  - 同一组里还有 `strider_spawn`：在挑好的一排世界种子上直接调官方 `Strider.finalizeSpawn(NATURAL)` 再 `addFreshEntityWithPassengers`（落在僵尸猪灵骑手、小炽足兽骑手、都没中三种分支上，另有一题关掉 `spawnMonsters`），逐位比世界随机源末态和实体表（种类、位置、朝向、血量、主手、幼年、鞍、带随机加成的跟随距离、左撇子、载具）；
  - `mob-oracle --only lava_strider`：走动物驱动的两个场景（喂诡异菌繁殖出小炽足兽、上鞍后被打死的掉落）；
  - 以上全部 0 不一致（只剩 12 条已知三角函数表末位差）。`entity-oracle` 加了上鞍 / 幼年两例存档往返（全量 97 例 1861 步 0 不一致），`loot-oracle --entity-table minecraft:entities/strider` 4000 例 0 不一致。
  - 逐刻对拍顺带修了两处通用行为：骑手只有骷髅一支 / 溺尸（各自的 `rideTick`）和骑鸡（`Chicken.positionRider`）才抄载具的身体朝向，炽足兽背上的小炽足兽保留自己的；繁殖时只有有花纹的动物才抽父母的 `nextBoolean`。
  - 改坏确认（改生产代码，看到差异后改回）：下车不跳过岩浆格（下车第 2 种地形的 5 题全报）、骑乘速度 0.55 改 0.5（加速 4 题从第 0 刻起报）、岩浆地面高度 0.5 改 0.4375（两个闲逛场景从第 2 刻起各 399 刻）、发抖修饰符 -0.34 改 -0.3（两个发抖场景从第 1 刻起状态列不一致）、回岩浆目标每 20 次重算改每 40 次（两个发抖场景从第 20 刻起位置和路径不一致）、僵尸猪灵骑手的幼年概率 0.05 改 0.5（`strider_spawn_119` 实体表不一致），6 处都抓到。
- **炽足兽和猪的骑乘控制**：上鞍后，第一位玩家骑手任一手拿着对应的诡异菌钓竿或胡萝卜钓竿时控制坐骑。换走钓竿时坐骑恢复自主移动，暂停加速计时，重新拿出后继续。
- **炽足兽的已知限制**：`getLeashOffset` 只影响客户端绳子的画法，服务端拴绳物理用通用附着点，没接。
- **潜影贝**（分支 `end-mobs-shulker`）：`/summon minecraft:shulker`（含 `AttachFace` / `Peek` / `Color`）、潜影贝刷怪蛋都能生成。刷怪蛋上的 `shulker/color` 组件设置壳色，末地城 `Sentry` 标记交出的潜影贝也会落成游戏实体。照 26.3 `Shulker` 和六个内部类：30 血、1×1（眼高 0.5）、5 点经验、防火、环境音间隔 120（`AbstractGolem`），`MONSTER` 类别但不是 `Monster`（`AbstractGolem` + `Enemy`），和平难度不消失（目标里自己看难度），离玩家远也不消失。位置永远钉在方块中心（`Shulker.setPos`：召唤、刷怪蛋、读档、瞬移都过这一步），速度恒为 0，别的生物推不动它。它贴在一个方块面上（`AttachFace`，按 `Direction.values()` 顺序找第一个「格子空着、贴着的那面是整面、整格张开不撞东西」的面），贴不住就换面，找不到就在 ±8 格里随机试 5 个点瞬移（看 `#shulker_does_not_teleport_to`、世界边界（`isWithinBounds` 和 `noCollision` 的 `noBorderCollision`）和别的硬碰撞实体；放 `entity.shulker.teleport`、`TELEPORT` 游戏事件、2016 号世界事件，清目标、合上壳）。壳的开合（`Peek` 0–100，插值每刻 0.05，物理开合量 `0.5 - sin((0.5+p)·π)/2`）决定碰撞箱沿贴面反方向伸出多少；贴在下面时 `getDefaultDimensions` 的高度和眼高还乘 `1 + currentPeek`，别的生物的 `LookControl` 看向它时取这个实时眼高（传感器视图对所有生物都读当前姿势的眼高，不再按种类取静态值）；张开时把这一刻多伸出来那一段里的玩家、生物、掉落物、经验球、下落方块和 TNT 等带碰撞推开，跳过同一载具上的实体（`MoverType.SHULKER`）。潜影贝是硬碰撞实体：生物和掉落物、经验球这类实体移动时会撞上、能站在它上面（只在世界里有潜影贝时才查，没有时零开销）。关壳时加 20 点护甲（`minecraft:covered` 修饰，随属性存档）、箭和三叉戟打不动；开着才叫，关着的受伤声是 `hurt_closed`。目标照 `registerGoals`：看玩家（只转水平；`ShulkerLookControl` 在贴面的平面里求偏航角、俯仰恒 0、头不夹到身体）、`ShulkerAttackGoal`（有目标时开到 100，20 格内每 20–110 刻射一发潜影弹，放 `entity.shulker.shoot`）、`ShulkerPeekGoal`（没目标时偶尔开到 30 一会儿）、随机环顾；目标选择器是受伤反击（不报复别的潜影贝，叫附近的潜影贝一起）、找玩家（和平难度在取数前就停）、有队伍时打 `Enemy`（搜索区沿贴面的轴只放宽 4 格）。受伤后血量低于一半时 1/4 概率瞬移；被潜影弹打中、壳开着且瞬移成功时，按原位置 8 格内活着的潜影贝数 `n` 抽 `level.random < (n-1)/5`，没中就在原位置复制一只同色的。死亡按 `entities/shulker` 掉潜影壳（抢夺加成）。贴面 / 开合 / 颜色是元数据 16 / 17 / 18，同步给客户端；玩家打开着的潜影贝按它真实的碰撞箱判定够不够得着。
- **潜影弹**：`ShulkerBullet` 实体。从潜影贝碰撞箱中心出发，按目标所在的方块格沿三条轴选前进方向（不和贴面同轴，前面空着、朝着目标；没有就乱选，最多重抽 5 次找空格），目标速度是 0.15 长的向量，飞行中每刻乘 1.025（夹到 ±1），实际速度往它靠 20%；每 10–50 刻、前面挡住或和目标在这条轴上对齐时重选方向；目标死了或找不到就吃 0.04 重力。`noPhysics`，不做方块碰撞，沿速度找命中：打中生物或玩家给 4 点 `mob_projectile`（新加的伤害种类）和 200 刻漂浮，打中方块放爆炸粒子和 `shulker_bullet.hit`，命中后消失（`PROJECTILE_LAND`、`ENTITY_DAMAGE` 游戏事件）。箭和爆炸能打掉潜影弹；旋风人能弹开它。潜影弹会沿自身速度方向改变大火球的方向，撞船、矿车或展示框时结算实体伤害，撞标靶时触发方块。玩家左键按正常攻击流程打它，命中后经 `ShulkerBullet.hurtServer` 播放 `shulker_bullet.hurt`、发出 15 个暴击粒子并消失。和平难度在 `checkDespawn` 里丢弃（两种实体驱动都对名单实体跑这一步）。存档 `Target` / `Dir` / `Steps` / `TXD` / `TYD` / `TZD` 加 `Projectile` 的三个键，读档后按 UUID 找回目标和主人；`add_entity` 带主人 ID 和初速。
- **潜影贝的对拍**：`mob-oracle --only shulker_` 有 8 个逐刻场景共 1568 刻（闲着开合 400 刻、打玩家（潜影弹追踪、命中漂浮）、贴在墙上打玩家、受伤（关着挡箭、开着吃伤害、半血瞬移、打死掉落）、拆掉脚下方块后瞬移、被另一只射来的潜影弹打中复制、和平难度丢弃潜影弹、开壳推开头上的牛），逐刻比每个实体的位置 / 速度 / 朝向 / 血量 / 随机源和各自的字段（潜影贝：贴面、开合原始值和插值、颜色、目标、护甲、身体朝向、正在跑的目标；潜影弹：主人、目标、方向、剩余步数、目标速度、是否离开主人；掉落物和经验球）、玩家的血量和效果、世界事件和世界随机源，0 不一致（只剩 12 处已知三角函数表末位差）。`entity-oracle` 的 `shulker`（贴东墙、开到 30、染色、带 `covered` 护甲修饰）/ `shulker_plain` / `shulker_bullet` 三例存档往返逐键 0 不一致；`loot-oracle --entity-table minecraft:entities/shulker` 4000 例 0 不一致；游戏层单测确认末地城 `Sentry` 描述符落成潜影贝。
- **潜影贝骑船**：上船 / 矿车（含 `/ride`）照 `Shulker.startRiding` 先把贴面换成下面；骑着时不判贴不住、`setPos` 不钉方块中心；瞬移照 `unRide()` 两边一起断开（船的乘客名单、载具位置的 `ENTITY_DISMOUNT`），之后照不骑时钉回方块中心。骑手在自己这一刻里下车（潜影贝瞬移、狐狸吃紫颂果）时不再被载具拉回去；uid 排在根载具后面的，照 `entityTickList.forEach` 再作为根跑一刻，精确和并行驱动一致（单元测试覆盖）。
- **潜影贝的已知限制**：`refreshDimensions` 的 `fudgePositionAfterSizeChange`（之后的 `setPos` 本来就把位置钉回方块中心）。
- **玩家左键近战攻击**按官方 26.3 `ServerGamePacketListenerImpl.handleAttack` → `Player.attack` →
  `ServerPlayer.crit` / `magicCrit` / `getEnchantedDamage` 完整实现：攻击冷却（基础伤害
  `×(0.2 + s² × 0.8)`、附魔加成 `× s`）、`ATTACK_SPEED` 属性与 `getCurrentItemAttackStrengthDelay`、
  挥空 / 攻击 / 换主手物品重置冷却（换物品按官方 `isSameItem` 只比物品 ID，耐久 / 附魔 /
  数量这类组件变化只刷新缓存、不清冷却）；`s > 0.9` 且下落中的暴击 `× 1.5`（发 `CRITICAL_HIT` /
  `MAGIC_CRITICAL_HIT` 动画）；拿剑、在地上、满充能、非暴击非疾跑时的横扫（打主目标
  `inflate(1, 0.25, 1)` 里 3 格内的生物，`sweeping_edge` 按 `L/(L+1)` 加成，发 `SWEEP_ATTACK`
  粒子，横扫命中的生物也照 `doPostAttackEffects` 吃火焰附加 / 节肢杀手效果）；疾跑 /
  `knockback` 附魔 / `attack_knockback` 的额外击退并取消疾跑；锋利 / 亡灵杀手 /
  节肢杀手（及节肢杀手的缓慢）、火焰附加、武器耐久、伤害指示粒子和
  `player.attack.strong / weak / crit / sweep / knockback / nodamage` 音效都真的发到客户端。
  PVP 按 `server.properties` 的 `pvp` 开关和官方 `canHarmPlayer` 处理（同队且队伍关掉 `friendlyFire` 时也打不到：照官方仍然出手、重置充能，只播 `nodamage`）；
  玩家目标的额外击退、火焰附加点燃、横扫波及都按官方对 `LivingEntity` 一视同仁，
  额外击退还照 `Player.causeExtraKnockback` 末尾的 `ServerPlayer.syncVelocity` 分支，
  速度包发出去之后恢复受击前的服务端速度。横扫伤害源沿用主攻击的
  `damageSource`（含 `isCreativePlayer` 标记），创造模式攻击者也能绕过被横扫目标的
  受伤无敌帧。`Player.damageStatsAndHearts` 的
  `awardStat(Stats.DAMAGE_DEALT, Math.round(实际伤害 × 10))` 在会话内累计，
  `RequestStats` 时作为 `minecraft:custom` 统计发到客户端（`custom_stat` 的注册表 ID
  由生成器从 `registries.json` 导出）。
  对拍：`mob-oracle --only player_attack`（13 场景 91 刻，逐刻比每头牛的血量 / 击退速度 /
  着火 / 受伤时间 / 是否移除、**每头牛自己的随机源状态**，以及出站效果包
  `damage_event` / `sound` / `level_particles` / `animate` / `entity_event`，0 不一致；
  音效包末尾 8 字节的随机种子不比，见下面已知限制；`--break-self-test attack_charge` 能抓到
  故意改坏的充能值，`--break-self-test sweep_effects` 能抓到漏掉的横扫后附魔效果）；
  `a_critical_attack_emits_its_packets`、`a_sweep_ignites_swept_targets_with_fire_aspect`、
  `a_sweep_attack_emits_its_sound_and_particle`、
  `an_enchanted_attack_emits_the_magic_critical_animation`、`a_weak_attack_emits_its_sound`、
  `a_full_strength_attack_emits_the_strong_sound` 和
  `damage_indicator_particles_follow_the_damage_threshold`
  单测按音效 / 粒子注册表 ID 和动画动作字节，确认暴击 / 附魔暴击动画、横扫 / 伤害
  指示粒子（含 `damageStatsAndHearts` 的 `actualDamage > 2` 门槛）、strong / weak /
  sweep 音效真的发到客户端、横扫目标也着火且掉血；`melee_attack_hits_another_player`
  覆盖玩家互打的伤害、火焰附加、速度恢复和横扫波及第三名玩家。
  `melee_hit_awards_damage_dealt_on_request_stats` 走完整 `on_attack` → `RequestStats`，
  配合协议层 `award_stats_encodes_the_damage_dealt_custom_stat` 逐字节比 `award_stats` 包，
  确认近战命中真的把 `DAMAGE_DEALT` 发到客户端（故意把累计值改成 0，前者立刻失败）。
  `can_critical_requires_every_modelled_precondition` /
  `is_sweep_attack_requires_full_charge_ground_and_a_sword` 逐条锁住暴击 / 横扫的
  官方前置判定（去掉 `onGround` 门控两条都失败，横扫阈值按官方的 double 精度比较）。
  `a_zero_damage_attack_skips_the_hit_and_its_sound` /
  `a_rejected_attack_emits_only_the_nodamage_sound` 分别锁住「基础伤害与附魔加成
  都是 0 时整段跳过」和「`hurtOrSimulate` 被无敌帧拒绝时只发 `nodamage` 音」，
  `a_weapon_attack_range_component_overrides_the_default` 逐字段比武器
  `attack_range` 组件，`a_crouching_player_target_keeps_its_real_collision_box`
  锁住蹲下玩家目标的 1.5 高碰撞盒。每一条都做过改坏自检。
  `nodamage` 音效由 `mob-oracle --only player_attack_nodamage`（满充能剑连打牛两下，第二下落在无敌帧里）
  和 `vehicle_melee_tnt` 等非生物目标场景逐包对拍。
- **重锤下砸**按官方 `MaceItem`：`canSmashAttack`（摔落 > 1.5 格且没有滑翔）、分段加伤 `fall≤3 → 4·fall`、`3<fall≤8 → 12 + 2·(fall−3)`、`fall>8 → 22 + fall − 8`
  在暴击前加（不乘充能），致密 `smash_damage_per_fallen_block`（每级 0.5）乘摔落距离叠加；
  下砸时伤害源换成 `minecraft:mace_smash`，范围击退取主目标碰撞盒 `inflate(3.5)` 里的其它
  `LivingEntity`（玩家也算，攻击者 / 主目标 / 旁观者 / 同盟除外），沿「候选 − 主目标」方向
  按 `(3.5 − dist) · 0.7 · (fall>5 ? 2 : 1) · (1 − 击退抗性)` 推开（竖直恒 0.7）；命中后
  攻击者竖直速度设成下砸冲量 `0.009999999776482582`、摔落距离归零、发 `set_entity_motion`
  给自己，落地音分三档（`mace.smash_air` / `smash_ground` / `smash_ground_heavy`），`levelEvent
  2013` 地面撞击事件；破甲 `armor_effectiveness`（每级 -0.15）加进护甲减伤比例再夹 [0,1]，
  对生物和玩家受击路径都生效。**对拍**：`mob-oracle --only player_attack_mace` 覆盖 2 / 5 / 10
  格下砸（比伤害、目标血量、目标速度和攻击者速度 / 摔落距离）、范围击退（旁边两头牛）、
  致密 III（低充能压低基础伤害，让致密决定牛死不死），`--break-self-test mace_smash` /
  `mace_density` / `mace_aoe` 三处改坏都报不一致；破甲对拍 `player_attack_mace_breach0/4`
  给目标牛穿铁胸甲、带 / 不带破甲各砸一次比伤害（`--break-self-test mace_breach` 能抓到
  剥掉破甲的改坏）。风爆 `wind_burst` 按官方 `post_attack` 的 `explode`：下砸且
  `fall_distance ≥ 1.5` 时以攻击者为圆心半径 3.5 的爆炸，只按 `knockback_multiplier`
  （lookup `[1.2, 1.75, 2.2]`、fallback `1.5 + 0.35×(L−1)`）推开范围内的实体、不伤不破坏
  方块，所有命中玩家的 `pushFromExplosion` 写进服务端速度，每人收到带各自击退量的爆炸包
  （gust 粒子和 `wind_burst` 音效）；对拍 `player_attack_mace_wind_burst`
  比攻击者被弹起的速度（`--break-self-test mace_wind_burst` 能抓到剥掉风爆的改坏）。
- **长矛**按官方 `PiercingWeapon` / `KineticWeapon`：左键穿刺走 `PlayerActionKind::Stab` →
  `PiercingWeapon.attack`，射线（`getHitEntitiesAlong` + 擦边 margin + 方块遮挡）逐个
  `stabAttack`（伤害、两下击退、可下马），命中后 `postPiercingAttack` 接 `lunge` 的
  `post_piercing_attack`（前冲、扣耐久、饥饿、音效），`MINIMUM_ATTACK_CHARGE` 门槛、
  破甲伤害源都接；挥手的动画读 `attack_animation` 组件（长矛是刺击 `stab` 时长 19）。
  右键蓄力走 `KineticWeapon.damageEntities`：`Item.use` 开始使用并播蓄力音，逐刻
  射线接触伤害（`contactCooldownTicks` 跳过刚刺中的实体、三组 `Condition` 按时长 /
  绝对速度 / 相对速度判定），`baseDamage` 用属性**基础值**加 `floor(rel × damage_multiplier)`、
  正在使用时伤害不乘充能，命中后实体事件 2（客户端播命中音）、`SPEAR_MOBS_TRIGGER`、
  耐久 / 统计 / 饥饿。对拍：`player_attack_spear_stab`（穿刺）和
  `player_attack_spear_charge`（蓄力逐刻接触伤害，`--break-self-test spear_charge` 能抓到
  取消蓄力的改坏）。
- **宠物继承主人的队伍**：`TamableAnimal.getTeam()` 覆写——驯服动物自己没队时返回
  `getRootOwner().getTeam()`，Bamboo 的 `goals.rs` 同盟判定和重锤范围击退的候选过滤都补上
  这一层回退（`mob_team_index` 单测钉住，全量 mob-oracle 仍是 46）。
- **玩家近战攻击的已知限制**：暴击前置判定的
  `onClimbable`（脚下的可攀爬方块）、`isInWater`（碰到水）、失明（`isMobilityRestricted()`）、
  骑乘（`isPassenger()`）都照官方判断；
  节肢杀手的缓慢时长按 `ApplyMobEffect` 从**受害者自己的随机源**取三次
  （`nextInt(1)`、时长、等级），落在 `[30, 30 + 10×(L−1)]` 刻、等级恒为 3；`Stats.DAMAGE_DEALT`
  按官方 `awardStat` 在会话内累计、在 `RequestStats` 时作为 `minecraft:custom` 统计发给客户端，
  按官方写进 `stats/<UUID>.json`、重进读回（用这些统计当准则的计分板目标会跟着加分）；`Player.tick` 在激流碰撞和用物结束后
  递增 `attackStrengthTicker`，再检查主手物品类型变化并重置充能；攻击音效 / 粒子 / 动画
  包已经在 `mob-oracle` 里逐字节比，但**音效包末尾 8 字节的随机种子不比**：官方每发一个
  音效就当场从世界随机源取种子，Bamboo 把一拍的效果攒到末尾统一发，取数顺序因此不同，
  客户端只用这个种子给音高加一点扰动；横扫候选里的玩家排在生物之后（官方按实体分区
  顺序），不影响伤害和取数，只影响多目标时的发包顺序；攻击场景的对拍夹具跳过
  `cow.tick()`，否则官方一侧的重力 / AI 会污染击退速度，逐位比较不可行。玩家互攻的
  `player_event_hurt_pvp` 系列共 48 个场景、1825 刻，逐刻比较游戏事件、血量、受伤和冷却计时、
  格挡状态、五项伤害统计、速度以及本人和旁观者收到的速度包。血量、上次受伤量和战斗记录中的
  减伤后伤害都比原始浮点位。覆盖跑跳、疾跑、下落暴击、横扫、斧子破盾和冷却、弓弩、三叉戟、
  末影珍珠、风弹、重锤及其附魔、台阶和雪层、梯子、水中、乘船、力量、虚弱、抗性提升、击退、
  火焰附加、荆棘、保护类附魔及盔甲韧性。主目标的默认和额外击退合并发给本人后恢复旧速度。
  追踪器在实体刻前采样，跳跃和击退触发旁观者速度检查，`syncVelocity` 另向本人和旁观者同步。
  `player_event_pearl_order_` 的 8 个场景共 188 刻，检查普通、骑乘、传送门冷却和远处落地时
  珍珠与箭同刻命中的两种次序。同岛时，珍珠先命中会让后续的箭射空。
  **已知差异**　远处落点与投掷者分属两座岛时，主控要等本岛处理完投射物和玩家移动才转交落点。
  即使珍珠先命中，箭也可能击中原位置的玩家并消失，受伤事件发生在原处。相距 2048 格的
  两个场景里，落点和剩余生命值（15）一致，传送当刻的竖直速度为零，官方已应用重力。
  玩家打生物的 `player_event_pve_attack_` 共 18 个场景、663 刻，逐刻比较横扫、暴击、
  疾跑击退、亡灵杀手、节肢杀手、穿刺、火焰附加、击退抗性和抢夺掉落。
  生物打玩家的 `player_event_pve_defend_` 共 32 个场景、1108 刻，直接触发攻击，跳过选敌
  和寻路。覆盖近战、箭、苦力怕爆炸、尖牙、守卫者激光和监守者音波。每条战斗记录的伤害
  都按原始浮点位比较，另比受伤动画、效果、速度和爆炸等包。
  够距按官方 `handleAttack` 的
  `isWithinAttackRange`：实体交互距离（生存 3.0 / 创造 5.0，武器带 `attack_range`
  组件时读组件）配 3.0 缓冲，量眼睛到目标整个碰撞盒的闭区间距离，并查世界边界。
  26.3 默认特性下，主手物品（含空手）全部允许攻击。对拍逐个检查 1658 个物品和空堆。玩家目标的
  `player_event_hurt_pvp_reach_` 场景检验上界命中和再往外一个浮点值打空，牛的距离由
  `attack_reach_uses_the_entity_interaction_range` 等单测守住；
  横扫候选按主目标的整个碰撞盒 `inflate(1, 0.25, 1)` 与候选碰撞盒相交判定（不是位置
  点），玩家也算候选（额外击退 / 火焰附加同样对玩家生效），照 `doSweepAttack` 跳过盟友（同队，或攻击者驯服的宠物）和标记盔甲架；
  `ATTACK_SPEED` / `ATTACK_KNOCKBACK` 和横扫阈值的 `getSpeed()` 都读完整的属性值（三种运算的
  修饰符、速度药水都算，`getSpeed()` 先转 f32 再乘 2.5、求平方照官方用 double）；受害者装备附魔
  （荆棘）已接（见「命中后附魔效果」）；自旋中（撞上或左键）照 `getWeaponItem` 用松手的那把三叉戟当武器
  （附魔、`ITEM_USED`、盾牌打掉判定、耐久都落在它身上，副手激流时也是），基础伤害照 `autoSpinAttackDmg`，
  横扫照 `isSweepAttack` 仍看主手；撞上不经过攻击包的长矛、蓄力和够距门槛。
- **命中后附魔效果**（`EnchantmentHelper.doPostAttackEffects`）：伤害成立后官方先按
  `EquipmentSlot.VALUES` 的顺序遍历**被打者**每件装备的附魔跑 `doPostAttack(VICTIM)`，再对
  攻击者武器跑 `doPostAttack(ATTACKER)`。被打者一侧按生成表
  （`mc_bamboo_data::post_attack::POST_ATTACK`）通用解释，26.3 只有荆棘：
  `random_chance 0.15×等级`（从**世界**随机源取数，取不到攻击者时也照样取）命中后
  `damage_entity thorns 1..5`（量从**攻击者自己**的随机源取）加 `change_item_damage 2`
  （扣被打者那一件），再在受伤音 / 死亡音之后放一声 `enchant.thorns.hit`；攻击者一侧的
  火焰附加 / 节肢杀手 / 风爆 / 引雷仍是各自的专门实现。生物近战、铁傀儡、山羊冲撞、疣猪兽、
  史莱姆、末影龙（不看 `hurtServer` 结果）、尖牙、生物长矛、玩家攻击 / 横扫 / 刺击 / 动能刺击、
  箭、三叉戟、潜影弹、凋灵之首、羊驼口水、风弹、大小火球的命中都接了这一步；官方不跑的路径
  （环境 / 命令 / 爆炸伤害、苦力怕、`SulfurCube`、没主人的尖牙和凋灵之首、打到非活体的投射物）
  Bamboo 也不跑。`LivingEntity.hurtArmor` 在 26.3 是空方法，所以生物身上的盔甲只有荆棘会扣耐久。
  跨岛：投射物的主人不在本岛时 Bamboo 原本就按无主处理，荆棘只扣盔甲耐久、不隔岛打主人；荆棘打
  玩家攻击者时取得到这名玩家的随机源就当场结算，取不到（并行驱动的算阶段、玩家不在本岛）就延后到
  同一刻的效果阶段落地（官方当场），同一刻内的包顺序和官方不同。
  四个双端逐刻场景 `mob-oracle --only zombie_armor_thorns / player_attack_thorns /
  goat_ram_cow_thorns / skeleton_bow_thorns` 0 差异，细节见 `docs/mob-entity-design.md`。

- 多名玩家进入同一个世界；新世界默认 `normal`（噪声地形，见上面世界生成一节），
  `level-type=flat` 用超平坦；登录模式由服务器目录里的 `online-mode` 决定（官方默认正版验证）。
- 默认按官方 `server.properties` 的 `online-mode=true` 走正版验证；官方未实现的键原样保留、
  写回并在启动日志里列出「现在不起作用」。要离线直连就要在 `server.properties` 里写
  `online-mode=false`（`probe` / 单元测试 / 压测工具的内置 `serve` 用 `ServerConfig::default()`，本来就是离线）。
  `bamboo.toml` 的缺省是性能优先（见上面「缺省是性能优先」）：`entity_threads` 默认 0（自动，
  按核数）、`chunk_worker_threads` 默认 0（自动）、`redstone_cache` 默认关，完整清单见
  `docs/configuration.md`。
- 玩家位置不再照单全收。一个 tick 里离本 tick 起点太远会拉回（`moved too quickly`），
  位移和方块碰撞对不上、或者新位置穿进实心方块也会拉回。生存和冒险模式悬空超过 80 tick
  会按 `multiplayer.disconnect.flying` 断开。创造和旁观可以飞。`server.properties` 的
  `allow-flight=true` 关掉这条踢出，也适用于玩家控制载具时的悬空检查。
- `server.properties` 里和玩法有关的官方键已经接上（`docs/configuration.md` 有完整表格）：
  `difficulty` 和 `gamemode` 每次启动都盖过存档里的难度和默认游戏模式（官方 `forceDifficulty` /
  `initServer`）；`force-gamemode` 让进服的玩家一律用默认游戏模式，`/defaultgamemode` 同时切换在线玩家；
  `hardcore` 只对全新世界生效，写进 `level.dat`，极限模式下难度固定 HARD、`login` 包带极限标志、
  死亡重生后变成旁观模式；`spawn-protection` 是世界出生点周围的方形保护半径（OP 名单为空、
  玩家是 OP 或半径不大于 0 时不保护），挡开始挖方块、对着方块右键、踩农田和踩海龟蛋；
  `player-idle-timeout`、`enforce-whitelist`、`op-permission-level`、`enable-status`、
  `chat-spam-threshold-seconds`、`command-spam-threshold-seconds` 也按官方生效。
  **注意**：读配置文件启动（命令行版、桌面版）时默认游戏模式因此是官方的生存模式，不再是创造；
  `ServerConfig::default()`（测试、对拍、压测的内置 `serve`）不读这些键，仍是创造模式、不设出生点保护。
  方块层经 `Level::spawn_protected` / `World::player_may_interact`（官方 `ServerLevel.mayInteract`：出生点保护加世界边界）
  也接上了：水桶、玻璃瓶（对着水装水）、刷怪蛋（对着水面用）的射线落点，玩家射出的箭 / 光灵箭 / 三叉戟打中营火、紫颂花、
  饰纹陶罐、滴水石锥和 TNT（`Projectile.mayInteract`），左键攻击盔甲架、画、物品展示框和坐垫（`skipAttackInteraction`）。
  雪球、蛋、末影珍珠、喷溅 / 滞留药水、附魔之瓶、风弹、小火球、烟花火箭和凋灵之首打中方块也走 `onProjectileHit`，同样先看 `Projectile.mayInteract`。
  着火的实体进水炼药锅、细雪照 `entityInside` 的 `runBefore(EXTINGUISH, ...)` 灭火（水炼药锅降一级、细雪被烧掉）；弹射物做这两件事前同样先看 `mayInteract`。
  出生点保护会阻止玩家降低水位或融化细雪，仍能灭火。
  已知限制：
  `white-list` 键仍然不读（官方 26.3 的默认值是 `true`，接上会让现有服务器目录里所有非 OP 玩家进不来，
  等用户决定），白名单开关还是只由 `/whitelist on|off` 在运行时改。
- 世界边界按官方 26.3 做全了：中心、大小、渐变（lerp）、伤害量、安全区、警告时间、警告距离和
  绝对最大值都可调，`/worldborder` 的全部子命令、等级 2 权限、成功和失败消息照官方
  `WorldBorderCommand`。进服序列在官方 `PlayerList.sendLevelInfo` 的位置发 `initialize_border`，
  改动按 `BorderChangeListener` 广播五个包（伤害两项官方就不发包）。数学（距离、`isWithinBounds`
  的几种重载、`clampToBounds`、碰撞形状、`isInsideCloseToBorder`）和逐刻渐变、六个包的编码都用官方
  `WorldBorder` 类在 JVM 里对拍。方块交互、放置、破坏、活塞、下落方块、桶、床的
  `getWorldBorder().isWithinBounds` 调用点、三种实体和玩家移动的边界碰撞都读真正的状态。
  状态按维度归 `Global`（设计稿 6.6 的全局状态），region 每刻取一份只读快照；渐变在
  `ServerLevel.tick` 的 "world border" 阶段、天气和时间之前推进。边界外照官方
  `LevelChunk.isTicking` 只停方块实体：按方块自己的坐标判断，跨边界的区块里界内的照跑、
  界外的暂停，边界回来后从原进度接着走；计划刻、流体刻、方块事件、随机刻和实体官方都不看
  边界，Bamboo 也照常跑。缩小、扩大、移动和渐变每刻只换一个整数方块盒，睡着的方块实体
  只查新旧盒子之间那一圈区块，`border-oracle` 逐刻比较这个方块盒和官方 `isWithinBounds(BlockPos)`。
- 区块跟着玩家走，Tab 列表、玩家互相可见、潜行、冲刺、挥手、手持物同步。
  Tab 列表的延迟每 601 tick 广播一次，数值是心跳往返时间的加权平均，公式和官方一样。
  心跳 id 和正在等的那次对不上，或者当前没在等心跳，都按官方 `disconnect.timeout` 断开。
- 创造模式的破坏和放置，生存模式的挖掘：按方块硬度和手里的工具攒进度，带对了工具快 30 倍，水里和空中更慢，
  松开太早只是留下裂纹，旁边的玩家能看到裂纹和挖掘声音。冒险模式按主手物品的 `can_break` 组件判定能不能挖，
  放置时按 `can_place_on` 组件判定点到的方块能不能放。旁观模式右键按官方分支：能打开的容器打开，
  旁观者右键传送门只在无法传送时提示 `spectator.cannot_teleport`，其余不处理，对着空气使用也直接放过。
  挖掘速度和进度用官方代码逐状态对照，方块的 `attack`（红石矿点亮、龙蛋传送、音符盒发声）和其中的随机数也按官方逻辑执行。
  不在注册表里的状态 ID 不当成空气：挖掘进度是 0，也不算带对了工具。官方传入的总是注册表里的方块状态，这是本地防御。
  全部官方方块类都移植了：朝向、连接、支撑和右键走官方逻辑，用官方代码做 oracle 对比验证。
- 告示牌能写字：放下后给放置者打开编辑界面，右键重新编辑，按玩家面向哪一面决定编辑正面还是背面。
  染料、发光墨囊、墨囊和蜜脾按官方的条件处理。两面文字、颜色、发光和上蜡跟方块实体数据一起发给
  附近的玩家，晚到的玩家从区块包里读到同样的内容。
  每一行是文本组件，照官方 `SignText.CODEC` 读写：从官方世界读进来的颜色、粗体、点击事件、`filtered_messages`
  都留着；玩家编辑后的行是纯文本组件，样式沿用原来那一行。右键时照 `executeClickCommandsIfPresent` 处理点击事件：
  `allow_op_features` 为真时以告示牌中心为位置、玩家为执行者、游戏管理员权限、静默输出跑 `run_command`，
  `show_dialog` 打开对话框；为假时提示红字的 `sign.click_actions_disabled`。有点击事件时不再打开编辑界面。
- 书与笔：保存时把页面写进 `writable_book_content`，署名时换成成书，写下标题、玩家名、代数 0
  和已解析的页面。同步走当前打开的菜单：没开容器时是背包（容器 ID 0，槽位是背包菜单的下标）；
  开着箱子时是箱子菜单的容器 ID 和箱子里的那一格。副手不在箱子菜单里，这时不会另发一格。
  没有聊天过滤，所以不写 `filtered`。右键成书照官方 `WrittenBookContent.resolveForItem` 以读书的玩家为来源
  展开选择器、计分板和 NBT，标成 `resolved` 并同步这一格，然后发 `open_book`；已经解析过的只发 `open_book`。
  右键成书和书与笔都记一次 `minecraft:used`。
  书与笔右键也是成功，但不发 `open_book`。讲台只接受 `lectern_books` 里的书，放上去的是带组件的那一本，
  生存模式扣 1，创造模式不扣。有书时右键打开讲台菜单：上一页、下一页、跳页和取书都走
  `container_button_click`，页码用 `container_set_data` 同步，取书放回物品栏。翻页把 `powered` 拉高两刻，
  比较器按当前页和总页数读。客户端的讲台书模型只看 `has_book` 和朝向，不看方块实体。
- 工具对方块的右键：斧子去皮、刮铜、去蜡，锄头耕地，锹压土径，打火石和火焰弹点火、点燃 TNT、点亮营火和蜡烛、点亮下界传送门，
  蜜脾给铜涂蜡，剪刀让藤蔓停止生长，末影之眼装进末地传送门框架并打开传送门。
- 水和岩浆会流动：往下落、往四周流、断了源头会干，两格水源中间会生成新的水源，冲掉花草这些方块，
  岩浆碰到水变成黑曜石、圆石或者石头，灵魂土上碰到蓝冰变成玄武岩。水底的灵魂沙和岩浆块会长出气泡柱。
- 桶：空桶舀起水、岩浆、细雪和含水方块里的水，满桶倒进空地或者含水方块，鱼桶倒出水。交还物品走
  `ItemUtils.createFilledResult`：创造模式倒完手里还是原来的满桶，舀起来的满桶在物品栏里还没有时才放进去；
  生存模式消耗一个，手里空了就换成结果，放不下的按 `Player.drop` 掉在地上。硫磺立方桶只放出生物，同样按游戏模式交还桶。
  舀起的声音用方块上导出的 `BucketPickup.getPickupSound`（`PLAYERS`，在玩家脚下，跳过这名玩家）。倒出的声音用生成器从官方导出的
  `playEmptySound`：水桶和岩浆桶是 `BLOCKS`，生物桶是各自的 `emptySound` 和 `NEUTRAL`，都在方块中心、跳过玩家。
  鱼桶倒出水之后按 `MobBucketItem.checkExtraContent` 在落点生成 `FromBucket = true` 的鱼并叫一声；发射器倒鱼桶同样生成。
  美西螈现已建模，倒美西螈桶（含发射器）按 `MobBucketItem.spawn` 放出 `FromBucket = true` 的美西螈，`bucket_entity_data` 存花色 / 年龄 / 锁定标志；`BUCKET` 原因下 `finalizeSpawn` 直接返回，世界随机源只取朝向那一次 `nextFloat`。
  蝌蚪桶、硫磺立方桶和鱼桶、美西螈桶一样走 `MobBucketItem.spawn`，倒出 `FromBucket` 的蝌蚪 / 硫磺方块怪。硫磺立方桶不放流体，只放自己的倒出声。
- 玻璃瓶对着水（`BottleItem.use`）：视线只停在流体源头上，水就装成一瓶水（`ItemUtils.createFilledResult`），在玩家位置播
  `item.bottle.fill`（跳过这名玩家）、发 `FLUID_PICKUP`、记 `ITEM_USED`；附近有末影龙的龙息云时，玻璃瓶可收集龙息。
- 弹射物打中方块（`BlockState.onProjectileHit`）：箭、光灵箭、三叉戟、鸡蛋、雪球、末影珍珠、喷溅 / 滞留药水、附魔之瓶、风弹和小火球
  打中方块时，着火的点亮营火、点亮蜡烛 / 蜡烛蛋糕、点燃 TNT（主人是活体时记为点燃者），紫水晶块和紫水晶簇发出声响，侧面打中钟时敲钟
  （方块事件 1、`BLOCK_CHANGE`，玩家主人记 `bell_ring`），大型垂滴叶直接倒下，标靶按命中点离面心的距离出 1–15 级信号
  （箭留 20 刻、别的 8 刻，玩家主人记 `target_hit` 并触发 `target_hit` 进度，`adventure/bullseye` 的 `minecraft:distance` 谓词按玩家位置量），
  `#impact_projectiles` 打碎紫颂花和饰纹陶罐（先换成裂开的样子），速度大于 0.6 的三叉戟打碎滴水石锥 / 硫磺尖刺；
  木按钮被插在里面的箭按下（`ButtonBlock.entityInside` / `checkPressed`），箭还在就一直按着，弹起时发 `BLOCK_DEACTIVATE`。
  命中之后照 `Projectile.onHit` 发 `PROJECTILE_LAND`：方块分支在命中格中心、带那一格的状态，实体分支在接触点；两边的源都是弹射物、带主人。
  对拍：`mob-oracle --only thrown_snowball_target`（雪球打标靶出 15 级信号、8 刻后复位）、`--only thrown_arrow_button`（箭插墙按下木按钮）。
- **投掷药水、附魔之瓶和区域效果云**：玩家右键扔喷溅药水、滞留药水和附魔之瓶（`SplashPotionItem.use` / `LingeringPotionItem.use` /
  `ExperienceBottleItem.use`）：先用世界随机源取投掷声的音高（喷溅是 PLAYERS 音源，滞留和附魔之瓶是 NEUTRAL），在眼睛下方 0.1 处生成，
  俯仰角加 -20 度，药水力度 0.5、附魔之瓶 0.7、散布 1，叠加玩家已知位移；记 `ITEM_USED`，非创造模式扣一个，物品带 `use_cooldown` 时照样挂冷却。
  投掷药水落地照 `AbstractThrownPotion.onHit`：方块命中先走 `onProjectileHit`，水瓶（`#douses_fire`）再浇灭命中面外侧那一格、它背后那格和四个
  水平邻格里的火（药水当破坏者）、点着的蜡烛 / 蜡烛蛋糕（`extinguish`，发 `BLOCK_CHANGE`）和点着的营火（1009、以主人为源的 `BLOCK_CHANGE`、熄灭）；
  然后 `affectEntitiesAround`：水瓶对外扩 (4, 2, 4) 盒子里、距离平方小于 16 的水敏感生物（末影人、雪傀儡、烈焰人、炽足兽）
  打 1 点 `indirectMagic`，给着火的活体灭火（用生物自己的随机源取灭火声的音高，玩家由游戏层灭火），给美西螈补 1800 空气。末影人被投掷药水
  直接打中时走 `hurtWithCleanWater`：只有水瓶真打，然后照样连试 64 次传送，所以伤害药水砸末影人不掉血。有效果的药水喷溅照旧按距离分效果；
  滞留药水改成留一朵区域效果云（`ThrownLingeringPotion.onHitAsPotion`：打中实体放在它脚下，否则在药水位置；半径 3、每用一次 -0.5、600 刻、等 10 刻，
  半径在寿命里均匀缩到 0，药水组件和 `potion_duration_scale` 抄自瓶子，主人是活体才记）。
  区域效果云 `AreaEffectCloud` 是新实体：寿命到了、半径小于 0.5 就消失，等待期只同步 `DATA_WAITING`；之后每刻按 `RadiusPerTick` 改半径，
  每 5 刻清掉过了 `ReapplicationDelay` 的受害者，给碰撞盒里水平距离在半径内、`isAffectedByPotions`（不是盔甲架、没死）、至少一个效果能挂上的
  活体挂效果：瞬时治疗 / 伤害按 0.5 的系数结算（伤害源是 `indirectMagic(云, 主人)`），其余效果按时长倍率缩放后照抄；每挂一个受害者半径加
  `RadiusOnUse`、时长加 `DurationOnUse`。碰撞盒宽是半径的两倍、高 0.5。存档键 `Age`（就是 `tickCount`）/ `Duration` / `WaitTime` /
  `ReapplicationDelay` / `DurationOnUse` / `RadiusOnUse` / `RadiusPerTick` / `Radius` / `custom_particle` / `Owner` / `potion_contents` /
  `potion_duration_scale` 照官方读写，能 `/summon minecraft:area_effect_cloud`；同步 index 8 半径、9 等待、10 粒子（自定义粒子，否则是
  药水颜色的 `entity_effect`），`execute on owner` 认它的主人。苦力怕身上有效果时爆炸后也留一朵（见「苦力怕」）。
  附魔之瓶是 `ThrowableItemProjectile` 的一种（重力 0.07）：命中后在瓶子所在格发 2002（颜色 -13083194）和 1053，用瓶子自己的随机源取
  `3 + nextInt(5) + nextInt(5)` 点经验，从命中点朝方块面法线（打中实体时朝速度反方向）按 `ExperienceOrb.awardWithDirection` 撒球：
  每颗先 `tryMergeToExisting`（世界随机源 `nextInt(40)`，并进 1×1×1 盒子里 ID 余数对得上的同值旧球，`count + 1`、`age` 归零），并不进去才生成，
  新球的速度和方向反着时翻过来、沿方向推出 0.25，卡在方块里时 `unstuckIfPossible`；方块掉落、熔炉、交易等别的 `award` 也走这条。
  经验球的重力改成官方的 0.03（原来误用了实体默认的 0.04）。
  小火球 `SmallFireball`（发射器的火焰弹，烈焰人也射它）：`AbstractHurtingProjectile` 的飞行（`accelerationPower` 0.1、惯性 0.95 / 水里 0.8、
  每刻 `igniteForSeconds(1)` 保持着火），打中实体先点燃 5 秒再打 5 点 `fireball`（没主人是 `unattributed_fireball`），没打进去就把火恢复；
  打中方块走 `onProjectileHit`，主人不是生物或允许 `mob_griefing` 时在命中面外侧的空气格放火；存档键和同步元数据照官方。
  对拍：`mob-oracle --only thrown`（伤害药水砸牛和僵尸、滞留毒药水的云逐刻罩着牛、附魔之瓶撒球、喷溅水瓶灭火及伤害烈焰人和炽足兽（牛和四格外目标作对照）、带效果的苦力怕留云、雪球打标靶、
  箭按木按钮、气泡柱上推和下拉共 10 个逐刻场景，加 6 例玩家扔药水 / 附魔之瓶和 7 例发射器射弹射物，逐刻比实体种类 / 位置 / 血量 / 着火 / 云的半径和时长 / 经验球、
  效果、方块、世界事件和世界随机源，0 不一致）；`entity-oracle` 的 `area_effect_cloud_full` / `area_effect_cloud_plain` / `small_fireball`
  存档往返逐键 0 不一致。云按分区和入段顺序处理玩家和生物，`RadiusOnUse` 把半径缩到 0.5 以下时立即停止。
  云继承瓶子的 `custom_name` 和 `custom_data`，读档时按粒子类型校验自定义选项，解码失败就用药水颜色。
  新经验球即时入表，同刻后续的 `tryMergeToExisting` 能看到它；
  经验球没跟着玩家、开头就卡在方块里、照速度走还会撞上时照 `ExperienceOrb.tick` 用 `moveTowardsClosestSpace` 朝最近的空面推（取一个 `nextFloat`）；投掷物、箭、火球、口水、烟花、鱼钩首刻按主人发 `PROJECTILE_SHOOT`；
  小火球打中玩家没打进去时，着火刻数的恢复用「打进去了才点火」代替（受伤不读着火刻数，结果一样）。
  先看 `Projectile.mayInteract`（主人是玩家走出生点保护和世界边界，别的主人看 `mob_griefing`，没主人放行），打碎的再看
  `Projectile.mayBreak`（`projectiles_can_break_blocks` 规则、冒险模式）。箭、光灵箭和三叉戟从弹药继承 `can_break`，投射物在存档里单独保存这条谓词。冒险玩家、生物和默认冒险时的无主投射物必须匹配目标，饰纹陶罐可按内容匹配。着火的箭点燃 TNT 时另查原物品。
- 方块音效：放下方块、开门和活板门、按钮和拉杆、栅栏门、音符盒（含头颅的自定义音效）、钟、唱片机（放入 1010、取出和拆掉 1011）、
  活塞伸出和收回、箱子、铜箱子、木桶、末影箱和潜影盒的开合、投掷器的 1000/1001/2000、空发射器的 1001、
  TNT 点燃（红石、打火石，以及火烧掉 TNT 时的 `prime`）、未氧化的铜傀儡雕像被斧头唤醒时的生成音效、炼药锅、桶、流体、营火和蜡烛、
  中继器和比较器、讲台、重生锚、堆肥桶、蜂巢、錾制书架、告示牌染色和上蜡、铜去锈和涂蜡，
  以及斧、锄、锹、剪刀、打火石和蜜脾这些右键改方块的音效，都按官方 `playSound` / `levelEvent` 发
  `ClientboundSoundPacket` 或等级事件包：音量和音高来自方块的 `SoundType`，随机音高的抽取顺序和官方一样；
  广播范围按 `SoundEvent.getRange`，等级事件和方块事件是 64 格。官方把玩家传进 `except` 的（放置、开门），动手的玩家不在广播里；
  官方传 `null` 的（活塞、容器开合、音符盒）附近的人都能听到。
- 随机刻：模拟距离内的区块每 tick 按官方 `ServerLevel.tickChunk` 的顺序挑方块。每个区块段挑几格由游戏规则 `random_tick_speed` 决定，默认 3。单个区块内的取数顺序和官方逐位相同；
  多个区块之间官方按哈希顺序遍历，Bamboo 按坐标顺序，每个区块拿到的数不同，机会相同。
  作物和瓜茎长大、甘蔗和仙人掌长高、竹子长节、海带和下界藤蔓生长、洞穴藤蔓结浆果、甜浆果和可可成熟、下界疣、
  树苗长成树（`SaplingBlock.advanceTree` 第二步当场放树）、草方块和菌丝长草、菌岩蔓延、树叶枯萎、耕地变干变湿、铜氧化、紫水晶芽长大、钟乳石生长、冰和雪融化、
  红石矿熄灭、珊瑚死亡、火蔓延和熄灭、岩浆点燃附近能烧的方块都按官方逻辑。火能不能蔓延读 `fire_spread_radius_around_player`（默认 128，`-1` 表示不看玩家距离）。藤蔓蔓延读 `spread_vines`，关掉时不取那次 `nextInt(4)`。
  天气也接进了随机刻：下雨时 `tickChunk` 掷中的那一格按官方 `tickPrecipitation` 结冰、积雪（读 `max_snow_accumulation_height`）、让炼药锅接雨接雪；
  打雷时先对所有区块跑官方 `tickThunder` 的 `nextInt(100000)`，命中后按高度图 / 避雷针 POI /
  附近活物选落点，生成闪电实体（按 `SPAWN_MOBS` 和区域难度还可能生成骷髅陷阱马），
  闪电第一刻引火、激活避雷针、除铜锈，之后逐刻对附近实体 `thunderHit`（苦力怕带电），再跑全部区块的 `tickChunk`。
  晴天路径仍与官方逐位相同；方块 oracle 默认跑晴天、下雨、打雷三批题。`isRainingAt` 按真实天空光、MOTION_BLOCKING 高度图和 `Level.getBiome`（见下面「游戏里的群系查询」）算，`tickPrecipitation` 和官方一样只在高度图那一格问一次群系、拿它算下面一格结冰和炼药锅；群系温度和降水类型由 `mc-bamboo-worldgen` 用官方 `Biome.getTemperature` 的算法和这一维度的海平面算出（含固定种子的噪声），不写死平原。
- 下落方块和点燃的 TNT：沙子、砂砾、铁砧、混凝土粉末、滴水石这类方块到了计划刻会变成实体往下掉，
  落地再放回方块，铁砧按摔落距离可能裂开。铁砧和尖端滴水石落地时照官方 `FallingBlockEntity.causeFallDamage`
  砸盒子相交的活体（生物，以及不是创造 / 旁观的玩家）：伤害 `min(floor(ceil(摔落 - 1) * 每格伤害), 上限)`，
  种类是 `falling_anvil` / `falling_stalactite` / `falling_block`，下落方块自己是直接实体和造成者，被砸的
  朝远离它的方向击退、不记仇也不进战斗，头上戴着任何东西伤害乘 0.75；铁砧裂开的骰子在砸完之后掷。
  `/summon minecraft:falling_block` 读 `BlockState`、`Time`、`TileEntityData` 这些键（`BlockState` 是 26.3 的
  `{id, properties}` 写法），带 `TileEntityData` 的落地放好方块之后，把它按顶层键覆盖到新方块实体的
  `saveWithoutMetadata` 上，再按读盘规则整条读回。打火石、火焰弹、火和红石信号会把 TNT 点成引信 80 刻的实体。
  爆炸按官方射线和抗爆性破坏方块，会掉东西的方块按战利品表生成物品，并连锁点燃别的 TNT。位置、速度和落地结果用官方
  `FallingBlockEntity.tick` 和 `PrimedTnt.tick` 逐刻逐位对比；铁砧 / 滴水石 / 沙子砸到不动的牛逐刻比血量、
  受伤和死亡计时、击退和铁砧的裂开 / 摔碎，带 `TileEntityData` 的箱子、木桶、熔炉、告示牌落地后的方块实体
  按排好键序的 NBT 字节整棵比较。
- 骨粉：作物、瓜茎、甜浆果、可可和海带按官方成功率和生长量催熟，创造模式不消耗。
  树苗（九种，含 26.3 的杨树）、红树胎生苗和杜鹃长成树，蘑菇长成巨型蘑菇，草方块在附近长草和这个群系的花，
  苔藓块 / 苍白苔藓块长植被斑块，菌岩长菌索、菌和下界苗：这些都是当场放世界生成的地物，见下面「当场放地物」。
- **当场放地物**：官方在随机刻和骨粉里直接拿 `ServerLevel` 当 `WorldGenLevel` 调
  `TreeGrower.growTree` / `Feature.place`，随机源就是 `level.random`。Bamboo 照做：方块层
  （`mc-bamboo-blocks::features`）只定义 `FeaturePlacer`，世界生成层的 `feature::live::LivePlacer`
  实现它，游戏层和对拍工具启动时装上。`FeatureWorld` 的实时模式把读写转给正在跑的世界，写方块带官方
  调用点的标志（树 19、`updateShapeAtEdge` 写回 2、`simple_block` / 双高植物 / 苔藓地毯 / 植被斑块地面 /
  方块柱 2、巨型蘑菇 3），`onPlace`、邻居更新和树叶 `updateShape` 排的计划刻都当场跑；地物取数接着
  `level.random`，同一刻后面的随机刻接着用。`TreeGrower` 照 26.3 的三张加权表（普通树、2×2 大树、旁边有花
  时的树）：2×2 的找法和四格顺序、`canGrow` 的两次取数、长不下时 `resetSaplings` 放回、泡水的胎生苗拿走时
  留下水、生成的蜂巢装 2–3 只蜂都照字节码。草方块的花来自群系的 `getBoneMealFeatures`（地物标签
  `#can_spawn_from_bone_meal` 按 `PlacedFeature.getFeatures` 展开）。地物表第一次用到时才从嵌着的数据里
  解析（只解析地物几张表，开服预热时顺带解析），没有树长的时候随机刻没有任何额外开销。
  已知限制：① 地物写到没加载的区块时官方会同步加载它，Bamboo 读到 `void_air`、写不进去（随机刻只在
  周围已加载的区块里跑、骨粉在玩家身边，树又最多伸出十几格，实际很难碰到；岛和岛之间隔着没加载的区块，
  也不会写进别的岛）；② 实时世界不记 `markPosForPostProcessing`（官方记进 `LevelChunk`、重新加载才处理），
  能到这里的地物都不走它。草方块骨粉的花按 `Level.getBiome` 取的真群系挑：方块 oracle 在平原批之外，再对花表各不相同的九种群系
  （普通森林、温暖、桦木林、樱花林、繁花森林、草甸、苍白之园、沼泽和一朵花也没有的恶地）各跑一批草方块题
  （`--biome`，含长花固定题，0 不一致）。菌用骨粉成功时照 `FungusBlock.performBonemeal` 当场放
  `crimson_fungus_planted` / `warped_fungus_planted`（`huge_fungus`，菌岩上才长）。
- 运行时光照引擎和官方一样：屋顶下面的天空光从四边漏进来，玻璃透光，树叶和水减弱光，半砖、楼梯这些方块按形状挡光，
  火把、萤石、岩浆这些方块发光。区块包带着真实的天空光和方块光，光照变化按官方的规则发给玩家。
  作物、蘑菇和阳光传感器看的是真实亮度，阳光传感器只看天空光。光照引擎和官方逐格对比验证。
  一次改很多方块时，光照和官方一样比方块晚出来：每 tick 只做固定的工作量（release 构建约 10 ms），
  剩下的留到后面几个 tick，tick 不会被拖住。
- 区块包带着官方要发给客户端的高度图：世界表面、挡运动、挡运动不计树叶三种。放上方块、挖掉方块时会跟着改，
  树叶、水和玻璃这些方块三种高度图的算法不同，都和官方一样。区块段头里的方块数和流体数也按官方的方式算，
  客户端靠它们跳过空段。
- 创造模式物品栏、中键选取、F 换手、Q 丢弃。中键按官方 `getCloneItemStack`：没有物品的方块
  （传送门、末地传送门、末地折跃门、霜冰、移动中的活塞）选不中；作物给种子，洞穴藤蔓给发光浆果，
  花盆给里面的植物，高海草给海草，活塞头给对应的活塞，瓜茎给种子，藤蔓的茎给头部的物品，
  竹笋给竹子，蜡烛蛋糕给蛋糕。`light` 带上亮度，测试方块带上模式，蜂箱和蜂巢在 Ctrl+中键时带上
  蜂蜜等级，铜傀儡雕像带上姿势。旗帜和饰纹陶罐照旧带上自己的组件。Ctrl+中键另外带上方块实体的数据。
- 容器：箱子、陷阱箱、铜箱子、木桶、潜影盒和末影箱都能打开、存取，陷阱箱和铜箱子算箱子的一种。
  漏斗、发射器、投掷器和合成器也有内容，右键能打开菜单。箱子拼成大箱子时是 6 行菜单，末影箱的内容每个玩家一份。
  漏斗每刻先往朝向那一格的容器送一件，再从上面一格的容器吸一件，送出去或吸进来之后冷却 8 刻，
  被红石充能（`enabled` 为假）时不搬东西；双箱按合并后的 54 格算，潜影盒按 `WorldlyContainer` 的面收发货。
  堆肥桶也是容器：等级不到 7 时只从上面收一个能堆肥的物品，放进去就按堆肥概率决定升不升级
  （升不升级都消耗这一个），等级 7 不收也不给，等级 8 时从下面给出一个骨粉，取走后清空。
  比较器读堆肥桶仍按方块状态里的等级，不看这张临时容器。
  投掷器被红石触发时从 9 格里按官方 `getRandomSlot` 挑一格，往朝向的容器里塞一件；
  朝空气时按官方 `DefaultDispenseItemBehavior.spawnItem` 取速度随机数、生成物品实体，再发 1000 和 2000；九格都空时发 1001。
  发射器被红石触发时按官方 `DispenseItemBehavior` 发射
  （桶、骨粉、打火石、潜影盒、雕刻南瓜、凋灵骷髅头、玻璃瓶、水瓶、蜜脾、荧石、剪刀、装备，
  以及 `tnt_explodes` 为真时的 TNT），
  成功发 1000，失败发 1001，两种都再发朝向的 2000。空的发射器只发 1001。
  默认抛出和塞不回发射器的余料都会在 `getDispensePosition` 生成真的物品实体：位置是方块中心沿朝向外 0.7 格，
  速度取官方 `spawnItem` 的一个 `nextDouble` 和三个 `triangle`，这套随机数只取一次。
  TNT 生成点燃的实体并播放 `entity.tnt.primed`。箭、药水箭和光灵箭按 `ProjectileDispenseBehavior` 生成真的箭实体：
  位置是 `getDispensePosition` 再加 0.1 的 y，速度 1.1、散布 6，拾取方式是允许，声音换成 1002（仍发朝向上方的 2000）。
  发射器也能放船 / 竹筏 / 运输船（按 `BoatDispenseItemBehavior` 算落点、朝向并继承名字与 `entity_data`）、
  用刷怪蛋生成对应生物（按 `SpawnEggItemBehavior` 应用 `entity_data`、投递 `ENTITY_PLACE` 并扣一个）；
  放不下或没有实体数据时分别走官方的内层默认抛出与默认抛出分支。
  目标正好是空漏斗时按官方规则给它排 8 刻冷却。
  合成器被信号触发后隔 4 刻走官方 `CrafterBlock.dispenseFrom`：查 3×3 配方，没有配方或产物为空只发 1050；
  成功时把 `crafting` 亮起六刻（方块实体滴答器到时关掉），产物和剩余物按 `HopperBlockEntity.addItem` 放进
  朝向的容器，放不下的走 `DefaultDispenseItemBehavior.spawnItem` 并发 1049、2010，九格各减一个。
  朝空气吐出的东西照 `spawnItem` 取完 7 个随机数后生成物品实体；
  合成器会检查 `crafter_recipe_crafted` 进度。地图放大或锁定在出货前取全服新编号，漏斗和本岛后续合成器当刻即可使用。多岛同刻制作新图时，岛间取号先后由运行顺序决定；地图数据在各岛交回时写入全服地图表。
  合成器右键打开 `CrafterMenu`：九格加玩家物品栏，结果格只显示不能取出，`ContainerData` 的
  九个禁用位和 `triggered` 同步给客户端；`container_slot_state_changed` 按官方规则只切换空格。
  比较器读容器时按官方 `getRedstoneSignalFromContainer` 算：箱子（含双箱）、陷阱箱、铜箱子、木桶、潜影盒、
  漏斗、发射器、投掷器和饰纹陶罐都有信号，内容变化时会重新读。
  雕纹书架、唱片机和合成器也接进了漏斗和投掷器，比较器不走满度：书架读最近动过的那一格加一，
  唱片机读唱片的 `comparator_output`，合成器读非空或禁用的格子数。
  熔炉、高炉和烟熏炉是 `WorldlyContainer`：上面进原料，侧面进燃料（燃料格里已经是空桶时不再收空桶），
  下面取产物，燃料格只能取出空桶和水桶。酿造台上面进原料，侧面进烈焰粉和空瓶，下面取瓶子，
  材料格只能取出玻璃瓶。比较器按 3 格或 5 格的满度读。架子是普通 `Container`，三格都能进出；
  比较器只从背面读，三格占用分别是 1、2、4，不是满度。
  唱片机的那一张唱片和陶罐的那一格存在方块实体的物品栏里，玩家右键和漏斗读写同一份。
  多人同时打开同一个容器时看到的是同一份内容，箱子的开合人数通过方块事件发给附近的玩家（盖子的动画）。
  菜单支持拾取放下、Shift 快速移动、数字键交换、F 和副手交换、中键克隆、Q 丢弃、拖动分配和双击收集。
  菜单的槽位、`stateId` 和官方菜单代码逐槽、逐个状态对比验证。容器和活塞共用一套方块事件队列，
  先后顺序和官方 `ServerLevel.blockEvents` 一样；开合人数在随机刻之后的方块事件阶段执行。
  木桶开合走完整的写方块路径（改 `open` 状态并更新邻居和形状），潜影盒的盖子由方块实体 ticker
  每刻推进，碰撞形状和支撑面跟着开盖进度走。
- 代理转发：Velocity 的现代转发在登录时用 `velocity:player_info` 频道询问，用配置里的密钥验证
  HMAC-SHA256 签名；BungeeCord 的旧式转发从握手地址里读 NUL 分隔的 IP、UUID 和属性。
  UUID、名字和皮肤都由代理决定，皮肤跟着登录成功包和 Tab 列表发给其他玩家。默认关闭，
  关闭时和离线模式完全一样，握手地址里的 NUL 只是普通文本。
  配置是 `ServerConfig` 里的 `forwarding`（`Off`、`Legacy`、`Modern`）和 `forwarding_secret`；
  `Modern` 没有密钥时启动会退回 `Off`，桌面端的设置页里也能改。
- 聊天，加入和离开消息。刷屏的玩家和官方一样会被踢。阈值是 `server.properties` 的 `chat-spam-threshold-seconds` / `command-spam-threshold-seconds`（默认都是 10 秒，官方 `TickThrottler(20, 20 * 秒数)`，不大于 0 表示不踢），不是游戏规则。
  发送者不是全零 UUID 的聊天发 `player_chat`。没签名时签名位是空的，正文按 `PlayerChatMessage.unsigned`
  （时间是现在、盐是 0、已读列表是空的）。全零 UUID 的系统消息（不带签名的 `chat_command`）仍是 `disguised_chat`。
  不可信的广播日志带 `[Not Secure]`，格式和官方 `PlayerList.logChatMessage` 一样。
  `enforce-secure-profile` 默认 true，但只在 `online_mode` 打开、并且服务公钥已经能验玩家钥匙时才生效
  （登录、服务公钥、管理命令查名字共用生产环境发现文档，分别取 `verify`、`getPublicKeys`、`getByName`）。
  生效时 `login` 和状态 JSON 的 `enforcesSecureChat` 为 true，钥匙后来才到也会立刻按这个判断。
  `chat_session_update` 用 `SHA1withRSA` 验玩家公钥（过期时间、公钥 DER、Mojang 的签名必须属于这名玩家），
  失败按官方翻译键断开。验过之后广播只有 `INITIALIZE_CHAT` 的 `player_info_update`。
  签名聊天和带 `message` 参数的签名命令（`/say`、`/me`、`/msg`）走消息链和 `LastSeenMessages`：
  链断了、签名错了、时间倒退只给发送者发红色系统消息；已读窗口不合法则断开。
  合法的签名消息按接收者打包成 `player_chat`，对方客户端能验过。
  发现文档和公钥在连接任务中独立刷新。首次成功前分别从 1 分钟和 5 分钟开始，失败时等待时间逐次翻倍，
  分别封顶 64 和 320 分钟。成功后每 24 小时刷新，刷新失败保留上一份结果。
  公钥首次请求结束就放行登录，安全聊天等公钥到达才启用。会话地址不可用时按认证服务不可用处理。
  离线模式不访问这些服务。发现地址的选择见[配置说明](docs/configuration.md)。
  外部文本过滤两个版本均已决定不做。`text-filtering-config` 和 `text-filtering-version` 只保留原值，不生效，不向外部服务发送玩家文本。没有独立举报处理。`delete_chat` 的编码在，原版专用服务器不会发，这里也不发。
  所有非 overlay 的系统消息（命令成功/失败与错误位置、给其他 OP 的 `chat.type.admin`、加入/离开提示、
  `/gamerule`、`/random`、签名命令被拒等）都照官方 `ServerPlayer.sendSystemMessage` 看可见性：
  聊天设成 `HIDDEN` 时不发，`overlay=true` 的动作栏消息照常发；「聊天已关闭」的提示照官方
  `tryHandleChat` 直接发、不看可见性。被踢但还没 `Leave` 的玩家不再进聊天广播名单。
- 网络压缩：登录末尾告诉客户端阈值（默认 256，负值关闭），之后两个方向都按官方格式收发压缩帧，
  小于阈值的包原样发。压缩只在连接任务里做，世界线程交出的帧本身不变。
- 正版验证和加密（`server.properties` 的 `online-mode`，默认 true；`ServerConfig::default()` / oracle / probe 是 false）：启动时生成 RSA 1024 密钥对，收到 `hello` 后把公钥和 4 字节挑战码发给客户端，
  客户端回来的共享密钥和挑战码按官方解密校验，密钥包之后两个方向都走 AES/CFB8，加密在最外层，连长度前缀一起加密。
  serverId 哈希用官方那套带符号的十六进制 SHA-1，再按官方格式问 session server 的 `hasJoined`，
  打开 `prevent-proxy-connections` 时带上客户端 IP。失败的分类照 authlib 来：连不上、超时和 5xx 是
  「验证服务器不可用」，其余（4xx、304、读不出档案、回复点名了几种已知错误）都算没验过，
  两种情况各用官方的翻译键。连接和读取各 5 秒，也和 authlib 的两个常量一样。
  问 session server 在连接任务里做，世界线程不等这段 IO。session server 给的 UUID、皮肤和签名原样进 Tab 列表。
  和代理转发互斥，两个都开时转发赢。
- **收纳袋（`minecraft:bundle_contents`）**：照 26.3 字节码把 `BundleItem`、`BundleContents` / `Mutable`、
  `ServerboundSelectBundleItemPacket` 和 `AbstractContainerMenu.tryItemClickBehaviourOverride` 接进菜单点击、
  选中格、右键使用和物品被毁四条路径。容量按官方的化简分数算：普通物品每件占 `1 / max_stack_size`，
  嵌套收纳袋占「内层重量 + 1/16」，有 `bees` 的蜂箱占满一袋，潜影盒装不进去；`tryInsert` 把同种物品
  合并并移到列表最前，`tryTransfer` 只从槽里拿装得下的数量，满袋再装保持两边不变并播
  `item.bundle.insert_fail`。左键 / 右键的光标方向、空格取出、`Slot.safeInsert` 的剩余物回装，
  以及 `insert` / `remove_one` / `drop_contents` 的音效音量与随机音高都按字节码实现。
  客户端报上来的 `SERVERBOUND_BUNDLE_ITEM_SELECTED` 切换服务端本地的选中下标：`Mutable.removeOne`
  会取选中的那一整堆并清掉选中，物品堆从格子挪到光标再放回别的格时下标跟着走；
  网络 / 存档的 `bundle_contents` 和 `ItemStack.equals` 都不含这个下标，切选中格不会补发槽位包。
  右键使用照 `BundleItem.use` 只进入 200 刻的「正在使用」状态，`onUseTick` 在第一刻和剩余小于
  190 的偶数刻逐件倒出：每次以 `Player.drop(stack, true, PREDICTED)` 的位置和速度生成掉落物，
  向旁观者播 `item.bundle.remove_one`，再向附近玩家（含使用者）播 `item.bundle.drop_contents`，
  同步收纳袋槽位并记一次 `ITEM_USED`。火烧 / 岩浆等把收纳袋物品实体打到血量
  归零时，`ItemEntity.hurtServer` → `ItemStack.onDestroyed` → `ItemUtils.onContainerDestroyed`
  把内容物在原地逐件掉出；摔进虚空只 `discard()`，不掉内容物。
  **对拍**：`menu java` 六道固定题（左 / 右键装取、62/64 装到满、选中第 2 件后拿到光标再放到别的格取出、
  嵌套收纳袋、满袋再装）在 245 题 2629 次点击里逐步比全部 63 个槽位、光标、组件补丁十六进制、
  `state_id` 与补发槽位，0 不一致；`entity-oracle java` 的 `bundle_destroyed` 用官方 `onDestroyed`
  生成的两件掉落物逐刻比位置 / 速度 / 数量 / 年龄 / 拾取延迟，67 题 1212 刻 0 不一致。
  四处改坏确认（`--break-self-test bundle_first|bundle_slots|bundle_selected` 与
  `entity-oracle java --break-self-test bundle-drops`）分别报 5 / 15 / 12 / 2 处差异。
  长按倒出用 `mob-oracle <java> --only bundle_use` 验证：3 个场景（长按满 200 刻、
  选中一整堆、空袋），263 个逐刻快照（含初始状态），0 不一致。比较使用倒计时、袋内物品和选中下标、
  掉落物生成状态，以及使用者与旁观者各自收到的音效 / 槽位包字节。该对拍隔离物品使用阶段，
  不覆盖完整服务器刻中的容器广播时点、实体跟踪包或挥手动画。
  提示格数和使用动画由客户端按物品数据决定。服务端的 `BundlePredicate` 对袋内物品逐项求值。
  长按倒出的掉落物照 `Player.drop(stack, true, PREDICTED)`
  记 `Thrower`，也记 `ITEM_DROPPED` / `DROP`。选中下标挂在物品堆上、
  复制时两份带同一个下标、不进存档和网络这几条**和官方一致**，不是限制：官方
  `BundleContents.selectedItem` 是组件字段，`CODEC` / `STREAM_CODEC` 只编解码 `items`、
  `equals` / `hashCode` 也只比 `items`，`asMutable` / `Mutable.toImmutable` 把下标带进带出，
  `ItemStack.copy` 的 `components.copy()` 共享这份不可变组件，复制品因此带同一个下标。
- 物品的数据组件能完整解码和编码：122 种组件每种一个类型，格式照官方每一种的 `StreamCodec`，
  包括文本组件（线上是 NBT）、`Holder` 和 `HolderSet`、方块谓词、嵌套的物品堆（容器、收纳袋、
  弩的弹药）和带 NBT 的组件。NBT 也补齐了解码，带官方的配额和深度上限。
  每个物品的默认组件由生成器从官方导出，按组件类型 ID 排好序存成一串字节，第一次用到时解开缓存；
  物品堆的合法性校验和官方 `ItemStack.validateStrict` 一样，看的是默认组件被补丁覆盖之后的结果。
  用官方代码出题比对：全部物品的默认组件、创造模式物品栏的全部物品，加一批手写的组件，
  解码再编码逐字节相同，官方也能把 Bamboo 写出来的字节解回同样的内容；
  按 ID 查表的那 19 个枚举还逐个试越界的 ID，折回的结果和官方一致。
  存档用的 `Codec`（DFU，写成 NBT）也按官方补齐了：`DataComponents` 里注册的每一种，
  包括没有网络编解码的 `lock`、`container_loot`、`map_decorations`、`debug_stick_state`、`recipes`。
  `ItemStack.CODEC`、`DataComponentPatch.CODEC`（键前面加 `!` 表示移除）和 `ItemStackTemplate` 都有。
  `container_click` 的 `HashedStack` 用 `HashOps`（CRC32C）对每项组件跑这份存档 `Codec`，
  得到的整数和官方 `HashedPatchMap` 一样比较。SNBT 的解析和打印照 `TagParser`、`StringTagVisitor`
  和 `SnbtPrinterTagVisitor`；`/data` 等命令也会使用 SNBT。同一批物品堆的存档 NBT 和哈希，以及一批 SNBT，
  也交给官方比对过。
- 组件接进了玩法：客户端放进创造模式槽位的组件照官方 `ItemStack.validatedStreamCodec` 逐项解析，
  解不开就断开连接（官方抛 `DecoderException`）；数量超过上限的那一格和官方一样静默忽略。
  校验过的组件发给所有人：`set_equipment`、容器槽位和物品栏都带着组件，所以别人看得到附魔的光
  和改过的名字。堆叠上限、能不能叠（`isStackable`）和「是不是同一种东西」
  （`isSameItemSameComponents`）都按解析好的组件算，改过 `max_stack_size` 的物品、
  改过名的物品不会错叠在一起。
- 方块实体带上物品里的数据，照官方 `BlockEntity.applyComponents` 和 `collectComponents`：
  旗帜的图案和名字、头颅的档案和音符音效、饰纹陶罐的纹样、容器的自定义名（就是菜单标题）和内容
  （放下潜影盒时 `container` 组件里的东西进方块实体）。旗帜、头颅和陶罐要渲染，所以把官方
  `getUpdateTag` 编成 NBT，区块包和 `block_entity_data` 都带上它，和告示牌一样。
  创造模式 Ctrl+中键（官方的 `includeData`）把方块实体的组件还给物品。告示牌分别写正反两面和蜡封，
  从 `saveCustomOnly` 去掉组件对应字段后，剩余数据才写进 `block_entity_data`。
  探针里官方客户端拿着这些组件和 NBT，用官方的 `Codec` 解回来逐项比过。
- 红石信号、邻居更新和计划刻按官方逻辑计算（计划刻带优先级）：导线、火把（含烧坏）、中继器、比较器、侦测器、按钮、拉杆、红石灯、铜灯、门、活板门、栅栏门、音符盒、唱片机、动力铁轨、发射器、投掷器和合成器的计划刻都能用。
  漏斗由方块实体滴答器每刻驱动（冷却 8 刻），投掷器被信号触发后隔 4 刻执行一次 `dispenseFrom`。
  压力板和绊线照官方 `entityInside` 被实体踩下：玩家（旁观者除外）、生物、物品、箭、矿车、船、经验球、
  下落方块和点燃的 TNT 走到格子里都会触发。木质压力板数全部实体，石质（含磨制黑石）只数活体，
  轻质 / 重质测重压力板按 `maxWeight`（15 / 150）把实体个数折成 1–15；蝙蝠、标记盔甲架和不祥物品生成器
  `isIgnoringBlockTriggers`，不算数。按下时只发给客户端（`UPDATE_CLIENTS`），再通知自己和脚下那一格的邻居，
  放方块组的咔哒声和 `BLOCK_ACTIVATE` / `BLOCK_DEACTIVATE` 游戏事件，按下期间每 20 刻（测重 10 刻）重数一次。
  绊线被不忽略方块触发的实体碰到时按下并通知两头的钩子，每 10 刻按线的形状重数，弹起时再排一个 1 刻的计划刻；
  钩子的四种声音都带官方的游戏事件，剪刀剪线先置 `disarmed` 再发 `SHEAR`。
  对拍：`mob-oracle --only pressure_plate` 6 个逐刻场景（猪站石质压力板、物品先后落到轻质 / 重质测重压力板上
  信号按个数换档、箭插在木质压力板上、矿车停在木质 / 石质压力板上）逐刻比压力板状态、计划刻、脚下的信号、
  实体位置和方块音效，0 不一致；`oracle java` 也不再排除压力板和绊线的计划刻（没有实体时到期复查弹起）。
  音符盒上面是头颅时按官方 `NoteBlock.getCustomSoundId` 读头颅的 `note_block_sound`：有音效才发声，
  并消耗一个随机数，声音按 `SoundEvent.createVariableRangeEvent` 内联进音效包（`Effect` 仍是 `Copy`，名字记在下标表里）；
  没有音效就什么都不做，也不碰随机源。音符粒子仍靠方块事件，官方客户端在自己的 `triggerEvent` 里放。
- 活塞和粘性活塞：信号变化时排方块事件，下一刻开始推；最多推 12 格，粘液块和蜂蜜块会带上一串方块，
  黑曜石、基岩这些推不动的挡住整排，花、火把这类会被弹掉。要移动的方块换成 `moving_piston` 和方块实体，
  每刻推进半格，到一格时把方块放回去并更新邻居，动画期间被破坏也有官方的处理。官方客户端会收到方块事件，
  播放伸出和收回的动画。`PushReaction` 和推不动的方块来自官方导出的数据。

世界生成的数学已经移植好了；**主世界 `terrain`（`doFill` + 地表规则 + 雕刻器）的纯函数
已接进 Director 的多阶段生成流水线**，新世界默认 `normal`（噪声世界），不再是超平坦：

- `mc-bamboo-worldgen` 是「种子 + 坐标 → 数值」的纯函数：官方的随机源（`XoroshiroRandomSource`、
  `RandomSupport` 的种子混合、两种 `PositionalRandomFactory`、`WorldgenRandom` 的种子设置）、
  `synth` 下的全部噪声、全部密度函数类型和三次样条、气候参数的 R 树查找，
  还有主世界、下界、末地的群系源。给一个种子和一个坐标，能算出噪声路由的八个输出和那一格的群系。
- 官方的密度函数有两条求值路径（单点的 `sampleValue` 和成批的 `sampleVolume`），
  浮点运算的顺序不同，最后一位会差，两条都移植了。
- 数据（`worldgen/noise`、`worldgen/density_function`、`worldgen/noise_settings` 和两个
  多噪声群系预设）由生成器从官方导出，存在 `mc-bamboo-data/src/generated/worldgen.json` 里。
- 用官方代码出题比对：几十万个点上每条噪声的两条路径、每条注册表密度函数和七套维度设置的
  噪声路由的两条路径、三个维度的群系，以及 67 个群系在几处坐标上的 `Biome.getTemperature`
  （含固定种子的三份噪声和 `frozen` 修饰），浮点按 `Float.floatToRawIntBits` 逐位相同。
- 区块级的 `chunkgen` 对拍：官方在 JVM 里用 `ChunkGenerator` / `RandomState` / `ProtoChunk`
  生成同一个主世界区块到 `BIOMES` / `NOISE` / `SURFACE` / `CARVERS`，逐格比较群系和方块，
  0 不一致（命令和耗时见 `docs/worldgen.md`）。含水层、成批密度求值和官方 sampler 缓存也已移植。
- **下界和末地的生成（纯函数，分支 `nether-end-gen`）**：`mc_bamboo_worldgen::dimension` 照
  `WorldPresets$Bootstrap` / `DimensionTypes.bootstrap` 描述三个维度，`Generator::for_dimension`
  建对应 `LevelStem` 的生成器：下界是 `minecraft:nether` 噪声设置 + 下界多噪声预设（下界荒地、
  灵魂沙峡谷、绯红森林、诡异森林、玄武岩三角洲），末地是 `minecraft:end` 噪声设置（含末地岛密度
  函数）+ `TheEndBiomeSource`（中心 64 区块内恒为末地，外圈按 `erosion` 单点分带）。区块高度取
  `DimensionType`（两者都是 `0..256`），噪声只到 128 格，`doFill` 只填下半截；地表规则（基岩顶底、
  岩浆海）、`nether_cave` 雕刻器照旧数据驱动。地物按各自 `LevelStem` 群系源排出的
  `featuresPerStep`（导出成 `features_per_step_nether` / `_end`）跑，新移植的类型：
  `random_neighbor_spread`（荧石、垂泪藤的疣块）、`netherrack_replace_blobs`、`delta_feature`、
  `stepped_column_cluster`（玄武岩柱群）、`huge_fungus`、`projected_random_patchy_square` 和
  玄武岩柱的 `cap_feature`、`end_spike`（`getSpikesForLevel` 的种子洗牌、铁栏杆笼、水晶的朝向取数、
  基岩和火）、`end_island`、`chorus_plant`（`ChorusFlowerBlock.generatePlant`）、`end_gateway`
  （含出口方块实体）、`end_platform` 和 `fixed_placement`，以及 `height_range` 方块谓词、
  `relative_to_sea_level` 锚点、火 / 灵魂火 / 下界根菌芽的存活判定；FEATURES 阶段下界没有天空光
  引擎，亮度为 0，蘑菇改看下面是不是 `isSolidRender`。生成期光照：26.3 的下界没有天空光，**末地有**
  天空光（`DimensionType.hasSkyLight = true`）。主世界的结果和性能不变：生成入口按维度参数化后，`wg-perf --seeds 3 --chunks 8`（5 个群系、
  每块 3 遍、`--skip-aux`）改前 / 改后交替两轮，整块墙钟中位数改前 17.744 / 17.065 ms、改后
  16.730 / 16.590 ms，`biomes` 阶段 2.197 / 2.144 → 2.117 / 2.129 ms，在噪声范围内。
  **对拍**（`--dimension nether|end`，缺省 overworld，主世界旧题不变；Java 侧照官方 `LevelStem` 建
  生成器、`ProtoChunk` 按 `DimensionType` 高度）：`chunkgen --through carvers --seeds 6 --chunks 36 --salt 987654321`
  下界 / 末地各 216 区块（每块 256 格高：群系 221184 格，NOISE / SURFACE / CARVERS 各 14155776 格）；
  `chunkgen --through features --seeds 6 --chunks 24 --salt 7` 各 144 个中心（9 宫格 84934656 格，
  五个下界群系、五个末地群系都覆盖到，诡异森林最少，15 个区块）；`gen-world --seeds 6 --chunks 24 --salt 7`
  各 144 区块（群系、方块、六张高度图 221184 列、四张 FINAL 高度图打包位流 21312 个 long）和
  `--through features --all-features` 各 144 个中心（方块实体、按区块高度分段的 `PostProcessing`，
  下界 779 条）；末地另用 `--chunks-file` 定点比 44 个黑曜石柱 / 出生平台中心和 12 个返回折跃门中心
  （11 个折跃门方块实体）；`gen-light --scenes 12` 各 1572864 格；`light-pipeline` 各 4 个场景
  （官方 FEATURES 后的 3×3 方块 2359296 格，中心柱天空光 / 方块光各 262144 格，分别用官方方块和
  Bamboo 自己合出的 3×3 算一遍）；`feature-merge` 各 4 个目标（逐来源写集、新标记、方块实体，再合成
  整块 262144 格）。全部 0 不一致。
  改坏确认在生产代码里做了 6 处（末地群系分带阈值、下界 FEATURES 亮度、黑曜石柱半径、巨型菌粗柄
  概率、三角洲岩浆边概率、荧石邻居计数），对应对拍都报不一致。
  下界和末地均可通过传送门到达。结构和生成期刷怪见下一条，出生平台、返回传送门和龙战由运行时处理。光照按维度
  高度直接算，下界不建天空光引擎，`gen-light` / `light-pipeline --dimension` 仍是 0 不一致。**已知限制**：FEATURES 阶段的亮度按「邻居都还没点光」算（和主世界现有假设一致），官方
  的 `WorldGenRegion` 使用世界的光照引擎，邻居先点亮时蘑菇存活可能不同。要对齐，需随地物任务
  传入当时邻区块已完成的光照快照，并将光照依赖纳入缓存键。`gen-world` /
  `light-pipeline` 的下界 / 末地题现在也调游戏里同一份代码（分支 `dim-d4`）；`feature-merge` 的逐来源写集
  仍直接调 `mc-bamboo-worldgen` 的真实服务端路径（`dimension_gen.rs`）。
- **下界和末地的结构、生成期实体与刷怪（纯函数，分支 `nether-end-structures`）**：照 26.3 字节码移植
  下界要塞（`NetherFortressStructure` / `NetherFortressPieces`：朝向随机的起点桥十字、桥 / 城堡两张加权表、
  `generatePiece` 的五次加权尝试和尽头填充兜底、112 格距离门、`moveInsideHeights(48, 70)`，十五种结构件的
  `postProcess`、`chests/nether_bridge` 箱子和烈焰人刷怪笼）、堡垒遗迹（现有 jigsaw；修正了 `referencePos`：
  官方取第一件盒的中心 + `minY`，`high_rampart` 的 `AxisAlignedLinearPosTest` 按它量距离）、下界化石
  （`getBaseColumn` 往下找落脚点、14 个模板、`chunkBB.encapsulate` 整块放置、干涸恶魂）、下界的废弃传送门
  （`in_nether` 放置，模板箱子被岩浆淹掉时不留方块实体）和末地城（`EndCityPieces` 四个 `SectionGenerator`
  的递归、每批 `nextInt()` 的 genDepth 和「只查调用方那张表」的碰撞规则、全城一艘船、`Chest` /
  `Sentry` / `Elytra` 数据标记）。`structure::world::StructureWorld` 按维度把起点 / 引用 / Beardifier /
  放置分组串起来，`WorldStructureState::for_dimension` 按维度群系源的 `possibleBiomes()` 过滤结构集。
  生成期实体：黑曜石柱顶的末影水晶（朝向、光束目标、无敌）、末地城的潜影贝和船上装鞘翅的物品展示框、
  堡垒遗迹模板里的猪灵 / 疣猪兽都交给区块的实体输出（`FeatureResult.entities` / `object_entities` /
  `template_entities`）。生成期刷怪：末地 `disable_mob_generation = true` 不刷；下界五个群系的
  `CREATURE` 表只有炽足兽，`mc_bamboo_worldgen::gen_spawn` 照 `spawnMobsForChunkGeneration`（有天花板的
  `getTopNonCollidingPos`、`IN_LAVA`、方块碰撞、`checkStriderSpawnRules`）算出落点和朝向。刷怪覆盖：
  `StructureWorld::spawn_override_at` / `is_in_fortress_bounds` / `fortress_enemies` 给运行时查要塞等结构的
  `spawn_overrides`。**对拍**（主世界旧题不变）：`structure-pieces --dimension nether` 192 题 23195 件、
  `--dimension end` 144 题 8073 件；`structure-place --dimension nether` 48 题 7058923 格（十四种件 ×
  四个朝向都写过）；`structure-pipeline --dimension nether` 42 行 1314 件、`end` 20 行 716 件（起点、引用、
  包围盒和每件完整的 `createTag`）；`gen-world --through features --all-features --structures`：下界定点
  169 区块（要塞 163 件 / 堡垒遗迹 661 件 / 化石 41 件 / 传送门 19 件放置，38 个方块实体、118 个实体、14 只
  生成期炽足兽）、下界随机 `--seeds 6 --chunks 36 --salt 7` 216 区块，末地定点 111 区块（末地城 392 件、
  62 个方块实体、158 个实体）。全部 0 不一致。改坏确认 5 处（要塞加权表、干涸恶魂概率、末地城船的概率、
  水晶朝向、刷怪不看天花板）都报不一致。主世界结构阶段的性能不变：`wg-perf --structure-timing --seeds 2
  --chunks 3 --repeat 3`（60 区块）改前 / 改后交替两轮，冷启动 `structure_starts` 平均 40.5 / 51.0 →
  38.2 / 41.1 ms，`structure_references` 平均 18.1 / 20.6 → 17.6 / 19.0 ms（中位数 8.49 / 9.60 →
  8.33 / 9.11 ms），缓存命中都是 0.000 ms，在噪声范围内。炽足兽和模板生物的
  `finalizeSpawn`（骑手 / 幼年 / 装备）已经接上，见下一条「生成期生物的 `finalizeSpawn`」；
  **已知限制**：官方 `getMobsAt` 按 `getAllStructuresAt` 的哈希表遍历顺序选第一个适用的刷怪覆盖。
  这里按结构名查，差异限于同一格有多个同类覆盖。对齐需要保留引用插入次序并复现结构键的哈希桶顺序。
  要塞入口的岩浆等结构件排入的计划刻尚未交付。需要把方块和流体计划刻随结构写入一并收集，
  合并到区块队列时保留到期时间、优先级、先后顺序和去重规则。
- **生成期生物的 `finalizeSpawn`（分支 `gen-finalize`）**：结构和生成期刷怪放下的生物照官方在生成区域里跑
  `finalizeSpawn`（`crates/mc-bamboo-game/src/worldgen_finalize.rs`）。模板实体照 `StructureTemplate.placeEntities`
  在放下它的那个区块的 FEATURES 里依次跑 `finalizeSpawn(STRUCTURE)`（只有 jigsaw 结构件的 `SinglePoolElement`
  开着 `finalizeEntities`）；结构件代码建的生物（远古守卫者、女巫小屋的女巫和猫、林地府邸的唤魔者 / 卫道士 /
  悦灵、海底废墟的溺尸）同样跑 `finalizeSpawn(STRUCTURE)`；末地城的潜影贝官方不跑（颜色保持缺省）。下界生成期
  刷出的炽足兽在 `SPAWN` 阶段跑 `finalizeSpawn(CHUNK_GENERATION)`。随机源是 `WorldGenRegion` 的区域随机源
  （`worldgen_region_random` 在区块原点取的源，`SPAWN` 阶段新取一份）：下界、末地的噪声设置用
  `LegacyRandomSource`，直接当世界随机源，取数和官方逐位相同；生物自己的随机源（构造时的 UUID、猪灵的
  `createSpawnWeapon`）官方不带种子，按世界种子和区块派生。结果：堡垒遗迹的猪灵拿着模板里的弩 / 金剑、每件
  金甲 10%，猪灵蛮兵拿金斧、`HOME` 记在下界；炽足兽 1/30 带拿诡异菌钓竿的僵尸猪灵骑手（自己上鞍，
  `SPAWN_MONSTERS` 关着时没有；这条规则和 `SPAWN_MOBS` 一样每刻随组装任务带走），否则 1/10 带小炽足兽骑手；
  主世界的村庄有了村民、猫、铁傀儡和圈里的动物，前哨站笼子里有铁傀儡和悦灵，林地府邸有唤魔者、卫道士和悦灵，
  海底废墟有溺尸，女巫小屋有女巫和黑猫（`cat_variant/all_black` 的 `#cats_spawn_as_black` 条件优先级最高），
  都是持久的。顺手修了 `PatrollingMonster.finalizeSpawn`：`PATROL` / `EVENT` / `STRUCTURE` 三种原因不抽巡逻队长、
  不取随机数（以前唤魔者等一律抽，府邸的唤魔者会戴灾厄旗帜）。**对拍**：`gen-world --dimension nether|end
  --structures` 的实体行加比各装备槽、幼年、左撇子、持久和骑手（Java 侧炽足兽改成真实构造、`SPAWN` 前新取区域
  随机源；Rust 侧调游戏里同一份 finalize 代码）：下界 4 个种子各一座堡垒遗迹 68 区块 128 个实体、下界随机
  `--seeds 6 --chunks 100 --salt 11` 600 区块、`--seeds 12 --chunks 150 --salt 23` 1800 区块（67 只炽足兽，
  12 只带骑手、其中 2 只是僵尸猪灵骑手）、末地两座末地城 32 区块，全部 0 不一致；改坏确认（模板生物按
  `NATURAL` 跑、炽足兽不落骑手）分别报 26 / 9 处不一致。生成期按派发任务时的难度和主世界时钟、当地月光亮度、零居住时间算区域难度。
  地物缓存只保存结构生物的放置结果，村庄猫花色、堡垒猪灵和炽足兽骑手的装备按当次任务初始化。
  主世界结构生物直接在区域的 Xoroshiro 随机源上取数，下界和末地使用 `LegacyRandom`。生成期装备附魔使用内置附魔表。
  模板实体和结构件直接生成的生物按放置顺序交错初始化，共用该区块的区域随机源。
  **已知限制**：① 任务排队期间若改变难度或月相，已派发的任务仍用派发时的值；② 主世界的结构生物只有游戏内单测，没有逐只和官方对拍（官方侧假世界里这些实体是惰性的）。
  雪屋地下室的村民和僵尸村民随模板按旋转支点、校正高度和区块边界放置，不跑 `finalizeSpawn`，保留模板里的牧师职业。
- **接进游戏**（`docs/worldgen.md`「接进游戏」）：`server.properties` 的 `level-seed` /
  `level-type` / `generator-settings` / `generate-structures` 生效，认 `normal` / `flat` /
  `large_biomes` / `amplified`；`World::build` 对非 flat 世界用 `PipelineKind::Staged` 按
  `ChunkPyramid` 分阶段生成区块，地表使用邻区块在 BIOMES 阶段填好的群系，CARVERS 的方块和高度图作为后续地物与光照的输入。噪声地形默认使用计算池。
  `world_gen_settings.dat` 按官方 `WorldGenSettings.CODEC` 持久化种子与维度生成器，读档时以它为准。
  `gen-world <java>` 用官方出题、调**游戏里同一份** `generate_chunk` 逐格对拍，多种子 0 不一致。
  `gen-world --level-type large_biomes|amplified` 还把这两种世界换上对应的官方
  `NoiseGeneratorSettings` 逐方块对拍 0 不一致（三种共用 `minecraft:overworld` 群系预设）。
- **出生点**照官方 `MinecraftServer.setInitialSpawn` 整条链移植：`NoiseBasedChunkGenerator.getOrigin`
  → `NoiseSpawnFinder` 的气候螺旋 + `SpawnTargetPoint.sampleFitness`（`mc-bamboo-worldgen::spawn`），
  暂定点 `(spawnChunk*16+8, 64, +8)`，`PlayerSpawnFinder` 的 11×11 区块螺旋 + 三种高度图 +
  流体/碰撞判定和 `fixupSpawnHeight` 兜底；奖励箱按专用服务端默认关闭。`spawn <java>`
  对拍在 `normal` / `large_biomes` / `amplified` 上多个种子把出生区块和最终出生点与官方
  逐个比，0 不一致。`saved-data` 让官方 `WorldGenSettings.CODEC` 复核了噪声生成器的形状
  （三种 settings id 都过）。
- **flat `generator-settings`**：五个字段保存到 `world_gen_settings.dat`。
  `structure_overrides` 缺省选所有符合固定群系的结构集，显式 `[]` 选空集；
  `generate-structures=false` 关结构而不关地物和湖。`features`、`lakes` 和非阻挡地层
  的末步填充均经过 Director 流水线。`flat-world <java>` 比 11 格 terrain 和 54 格
  FEATURES（含村庄、关结构、空覆盖、虚空平台/雪层、平原草、熔岩湖），共 6,389,760 方块 0 不一致。
- release 实测 `generate_chunk` 各阶段耗时、在 `normal` 世界上跑了 6 个飞行假玩家的压测
  （默认配置下仍有积压），见[六人飞行复测](docs/worldgen.md#六人飞行与默认计算池复测)。

玩家穿戴可用的滑翔装备后，可以在空中开始滑翔。服务端同步滑翔标志、姿势和速度，计算撞墙与落地伤害。
滑翔每 10 刻发一次 `ELYTRA_GLIDE` 游戏事件，每 20 刻随机挑一件可用的滑翔装备扣耐久，创造模式免耐久消耗。
移动校验的平方位移阈值在滑翔时为 300，通常为 100，按同一服务端刻处理的包数缩放。
`player_movement_check` 控制全体玩家的速度校验，`elytra_movement_check` 控制滑翔玩家的速度校验。
滑翔中右键烟花会生成附着在玩家身上的加速烟花（见「烟花火箭」一节）：服务端把官方公式算出的速度写进玩家
`getDeltaMovement()`，移动校验的 `expected`（官方判据 `moved - expected > 300 * packets` 里减掉的那一顶）因此变大，
客户端那份加速则靠同步过来的 `DATA_ATTACHED_TO_TARGET` 在本地对同一玩家施加；`elytra_movement_check` 关掉时这段校验整体跳过。

烟花加速按官方 `isFallFlying()` 门控：玩家中途落地后烟花不再加速、但仍跟随到寿命。左右手（`getMainArm()`）
与副手判断、解拴绳（`LEAD_BREAK`）、`dropLeash()` 掉 `LEAD` 物品和 `dropAllLeashConnections` 的 SHEAR 事件
都已接入；烟花 `use` 的 SHEAR 源实体为空（字节码与任务书「null 不发」不同，按字节码），细节见「烟花火箭」一节。

已知限制：

- 睡眠时移动超过一格才拉回。切换维度期间跳过速度和位移误差检查，确认传送后恢复。突进给予 10 刻位移误差宽限，新碰撞仍会拦截。激流自旋时不判悬空。
  非滑翔时的预期位移主要来自跳跃和卡在方块里的减速。碰撞检查包括方块、船和潜影贝等实体及世界边界，
  边界按官方 `Entity.collectCollidersIgnoringWorldBorder` 的条件（离边界够近）才把碰撞形状加进来；
  玩家互相穿身，±3.0E7 的坐标夹取仍在（`Level.isInWorldBoundsHorizontal`，和世界边界是两件事）。
  未加载的区块不参与移动碰撞。玩家的移动包落地时按支撑方块分发 `fallOn`，
  结算伤害、音效、游戏事件和踩踏。床按方块属性折减下落距离，耕地变成泥土时会发相对传送以抬高玩家。
  世界边界外的伤害见下一条。
  服务端 tick 结束时按官方 `checkInsideBlocks` 的访问顺序逐格分发 `entityInside`：蜘蛛网、细雪和甜浆果丛
  套上卡住的速度并清掉摔落距离（飞行中的玩家不卡，`Player.makeStuckInBlock`）；长过第 0 级的甜浆果丛在
  客户端报的位移有一个轴不小于 0.003 时扎 1 点；压力板和绊线照官方被踩下。旁观者整段跳过。
  这一刻没有移动包时照官方补原地那一段，站着不动也检查脚下。
  对拍：`move-oracle` 的 `inside_` 场景（站在压力板上不动、木 / 石 / 轻质 / 重质压力板走上走下、旁观者、
  穿过绊线、踩中剪过的 `disarmed` 线、甜浆果丛两种年龄）逐步比方块状态、计划刻、信号、玩家和观察者收到的包。
  玩家移动累计超过下一步距离时，附近其他玩家能听到脚步、游泳和紫水晶音效，感测体能接收对应的脚步或游泳振动。
  `move-oracle` 的 `footstep_` 场景逐步核对本人和观察者收到的包，以及感测体记录的振动类型和源坐标。
  客户端报着地而上一次移动没有向下碰撞时，服务端最多每 200 个连接刻给本人重发脚下四角去重后的方块和方块实体更新。终末之诗和玩家控制载具的移动另走各自的处理路径。
- 世界边界的伤害照官方 `LivingEntity.baseTick` 结算：只有玩家（字节码判 `instanceof Player`，生物不受边界
  伤害），碰撞盒不在边界里、`getDistanceToBorder + safeZone` 为负、每格伤害大于 0 时扣
  `max(1, floor(-距离 * 每格伤害))` 的 `outside_border`；卡在墙里那一刻只扣 `in_wall`。`mob-oracle --only env_border`
  逐刻比血量、受伤计时和包。`server.properties` 的 `max-world-size` 读进来夹到 1..=29999984，开服时在读回
  `world_border.dat` 之后设成绝对最大值。世界出生点在边界外时照 `getWorldBorderAdjustedRespawnData` 换到边界
  中心那一列的 `MOTION_BLOCKING` 高度（那一列没加载时是 `getMinY()`）：进服 / 重生发的出生点包、重生找落点、
  出生点保护和自然刷怪离出生点的距离都读调整过的那份，进服找落点照 `PrepareSpawnTask` 读存档里的原值；
  官方每刻缓存调整后的出生点，Bamboo 在使用时计算。下界传送门的缩放落点和随机传送均检查世界边界。
  各维度的边界分别保存在 `dimensions/minecraft/<维度>/data/minecraft/world_border.dat`
  （`export_settings` / `restore`，`restore` 传存档里的游戏时间），启动时读回，编码和官方
  `WorldBorder.Settings.CODEC` 对拍。边界伤害的警告遮罩、`BorderStatus.getColor` 由客户端自己算。
- **世界生成的地表和群系边界回归**：`biomes` / `terrain` 阶段接了真生成，`possibleBiomes`、雕刻器的
  `carverBiome` 分支和 `WorldGenRegion` 的 `uncachedBiomeResolver` 已按真实服务端路径逐方块对拍 0 不一致，
  六张高度图逐列、存档里四张 FINAL 高度图位流逐字对拍 0 不一致（见 `docs/worldgen.md`）。
  `terrain` 的地表阶段现在读**相邻区块里 `BIOMES` 阶段成批填好的 quart 群系格**，和官方
  `WorldGenRegion.getBiomeManager()` 一样，而不是重算单点气候：成批 `sampleVolume` 和单点 `sampleValue`
  的浮点顺序不同，气候值落在 `ParameterList` R 树最近邻的临界点上时会选到不同群系。**这条以前漏过**：
  种子 0 的区块 (644792,109695)（恶地和沙漠交界）地表 33 格被放成各色陶瓦，官方是砂岩/沙子；修复后
  该区块 0 不一致，并加了回归测试 `worldgen::tests::badlands_desert_boundary_uses_stored_quart_biomes`。
  代价是每个区块的 `terrain` 多算 8 个邻居区块的群系（气候成批采样，本机约 +4 ms/区块）。
  `features` 阶段已接进游戏：`Task::Generate` 按 `ChunkStep` 依赖半径带邻居引用，世界线程把每个区块的
  CARVERS 半成品存成不可变 `Arc` 快照，计算池上跑 `Generator::features()`，只交回本区块的增量（含从全进程缓存重算的邻居溢进写），世界线程每个区块只留最近一次交回的那份、
  完工时按来源中心的固定先后（先写的赢）落到交付盒子；1 线程与 4 线程计算池生成同一片区块逐字节相同。26.3 原版群系用到的
  地物类型都已移植并在游戏里放置（奖励箱只在开了 `bonus_chest` 时放，末地返回传送门由龙战自己放），
  `gen-world --through features --all-features` 比较方块、方块实体和后处理位置；数据里出现不认识的地物类型时标为 `unsupported` 跳过。
  `initialize_light` / `light` 两个阶段在流水线里用邻居快照算出生成期光照，交付的区块带 `isLightOn=true`，
  默认只折光照目标 3×3 内来源中心的地物写，不设开关。两区块外的地物中心若写进邻居，且写入的是
  光源或改变了透光 / 遮挡、距目标边缘 15 格以内，目标边缘少数格的天空光或方块光可能与官方不同。
  交付方块与结构不变；生成期刷怪读取这次算出的光，理论上也可能受边缘光值影响。不会整块自动补光，
  玩家放置或拆除方块触发的运行时光更新会局部重算。见 `docs/performance-optimizations.md` §33。
  `structure_starts` / `structure_references` 已接成纯函数重算
  （半径 8 邻域 + 线程本地缓存），terrain 注入真实 `Beardifier`，features 每个 decoration step 先放结构件
  再放地物，区块 NBT 写 `structures` 键并能读盘恢复；`structure-pipeline` 对拍把官方 17×17 的
  `createStructures` / `createReferences` 与游戏里的同一条路径逐项比（28 行 / 2482 结构件 0 不一致，
  改坏确认会失败）。26.3 的 16 种结构类型（jigsaw、矿井、要塞、海底神殿、林地府邸、雪屋、沉船、海底遗迹、
  沙漠神殿、丛林神庙、沼泽小屋、埋藏的宝藏、废弃传送门、下界要塞、下界化石、末地城）都会在游戏里写方块；`spawn` 阶段的生成期刷怪见下面「生成期刷怪」一条。
  `features` 与官方的**语义差异**：官方邻居溢出的写来自各邻居区块跑到 `FEATURES` 时的 `WorldGenRegion`，
  结果取决于实际的生成先后；Bamboo 在中心这次 `features` 里用纯函数重算 8 个邻居中心写进来的增量，按
  来源中心的固定先后（C 自己最先、邻居按 `(dz,dx)`）合、同格先写的赢，邻居快照是干净的 CARVERS 地形。结果与线程
  调度无关、可重现，但边界上重叠的写入可能和某一次官方生成不同；地物越来越多后要重新核对。
  `PostProcessing` 位置表已按官方 `markPosForPostProcessing` 逐段对拍并写进存档
  （`gen-world --through features` 比 packed short，两种 salt 的 6×36 扩大样本各 0 不一致；
  完工表按「地形标记 + 9 个中心的标记」组装，`feature-merge` 比交付盒子和存档往返）。
  区块加载等级跨入 `BLOCK_TICKING` 时，拥有它的岛按这张表做 `postProcessGeneration`
  （形状更新、流体 tick），清表后才发包（`mc-bamboo-vanilla post-process` 对拍）；
  地物和结构写下的方块实体随九中心组装进交付盒子；
  从盘上读回的非 `full` 区块会从已保存的生成状态续跑。`ChunkColumn::from_parts`
  产出的盒子 `untouched=false`，生成的区块一律算「改过」而写盘，官方可以丢弃原样生成区块。
  出生点的 `setInitialSpawn` 链已按官方逐段移植并对拍（`getOrigin` 气候螺旋、
  `PlayerSpawnFinder` 的 11×11 螺旋 + 高度图/流体/碰撞、`fixupSpawnHeight` 兜底），
  但**只比较到 CARVERS 地形**：出生点仍在 CARVERS 快照上算，官方真实世界里树、雪层、
  结构会改变 `MOTION_BLOCKING` 高度图和落点，Bamboo 目前算的是没有这些内容的地表，
  因此个别种子的实际出生点仍可能和满配官方世界不同；等 `full` 阶段补齐后要重跑
  `spawn` 对拍。`getCollisionShape` 在 Java 对拍里用 `EmptyBlockGetter`、在 Rust 里用
  `COLLISION_FULL_BLOCK` 事实近似，对 CARVERS 的完整方块/流体/空气等价。`setInitialSpawn`
  本身不调 `fixupSpawnHeight`（那是 `PlayerSpawnFinder.findSpawn` 进服兜底），Bamboo 只在
  11×11 整片找不到落点这一罕见情形用它，且在实测种子上是恒等变换。flat 世界仍保留旧的
  超平坦出生点（`(8, 0, 8)`），`initial_spawn` 只对三种噪声世界生效。超平坦结构只用内置注册表：
  `structure_overrides` 里的 `#tag` 或任何查不到的名字都按 `lenientOptionalFieldOf` 当作
  缺省（生成该固定群系适用的全部结构集），不展开标签；缺 `layers` 的 JSON 官方会整份解析失败、
  回退默认预设，Bamboo 只对 `structure_overrides` 做同样的回退，同一 JSON 里的 `biome` /
  `features` / `lakes` 仍会生效。
  未对拍所有结构、群系组合或超平坦光照与续生成。
  世界生成缓存（[配置](docs/configuration.md#世界生成缓存)）只影响速度和内存，不影响结果：官方在
  `ChunkMap.releaseGeneration` 等真实持有引用处释放，Bamboo 用「邻域使用者完成位 + 空闲定时」近似，
  已生成区域最外几圈可能提前释放、下次再要时现算（约 10–20 ms/区块）；空闲清理是进程级策略，
  官方没有对应行为。默认地形 128 MiB、地物 64 MiB、空闲 30 s。
  奖励箱按官方专用服务端默认关闭。
  随机种子（`level-seed` 为空）用 `nanoTime ^ uniquifier` 近似官方 `RandomSupport`，进程内固定，
  只和官方「空种子 = 随机」的语义一致、不逐位比较。`normal` 世界有 6 名玩家分散飞行时仍会积压区块任务。
  14 个逻辑核、默认视距 10、自动配置 13 条区块线程，两轮积压峰值 573、578 项，
  最后一个窗口的区块发送延迟 p50 为 1.835、2.097 秒。整刻 p99 为 12.20、11.53 ms。
  另两轮[按阶段测量](docs/worldgen.md#六人飞行的每区块开销)中，地物和光照合计占
  生成至预编码线程 CPU 的 95.51%、95.29%。详见[六人飞行复测](docs/worldgen.md#六人飞行与默认计算池复测)。
  13 线程的整刻 p99 高于 4 线程，是因为交付的区块多、岛每刻要模拟和存盘的也多，
  没有阶段在抢主线程（见 [13 条区块线程下的整刻 p99](docs/worldgen.md#13-条区块线程下的整刻-p99)）。
  在已生成的地图里飞行只读盘，拆账和六处优化见[已有世界的读盘飞行](docs/worldgen.md#已有世界的读盘飞行)。
  新旧地形交界还没有混合。官方 `Blender.of` 要检查邻近旧区块并取得或更新 `BlendingData`。
  对齐需要读写旧区块的混合数据，把邻区块的高度、密度和群系快照交给地形任务。
  `Beardifier` 的非空密度路径已移植并逐位对拍（见下面 Beardifier 一条），
  `structure_starts` / `structure_references` 由 `terrain` 和 `feature` 阶段按纯函数重算，
  `generate_terrain_stage` 把真实 Beardifier 注进 `finalDensity`（见上面「结构生成」一条）。
  按区块分格插值（官方 `interpolated` 的成批求值）
  在区块网格上已由 `chunkgen` 覆盖，单点 `worldgen` 对拍里跳过这批函数。

  （2026-11-14 按实现更新：`docs/worldgen.md`「还没做」、`docs/performance-optimizations.md` 第 9 节、
  README「区块级对拍」；合并提交 `ae76868`、`9a96b5e`、`9d6e94c`。第二轮 features 接入见
  `docs/worldgen.md`、`docs/worldgen-features-plan.md`、`docs/world-model-design.md` 5.3.1 / 第 16 节）
- **内置世界生成数据全进程共用一份**（`op-wgmem`，2026-11-21）：只读的解析结果（噪声、密度函数、
  群系表、地物 / 结构定义）由 `Worldgen::shared()` 的 `OnceLock` 只解析一次，所有生成线程引用
  同一份 `&'static`，每条线程只留自己的 `Generator` 和随机 / 临时缓冲。群系 R 树 `lastResult`
  （官方 `ThreadLocal`）从 `Cell` 改成「线程 + 表」的线程本地状态，共享数据是 `Sync` 的只读数据；
  `gen-world` / `--through features` / `structure-e2e` 0 不一致、`staged_tests` 1/2/4/8 线程
  逐字节相同。4 / 8 线程闲置 RSS 实测 889 → 700 / 1476 → 1094 MiB（各 3 轮中位数，见
  `docs/performance-optimizations.md` 第 24 节）。包修改生成定义时，每次打开世界各自持有只读表、生成器和缓存。
  同种子也不会串用地形。更换生成定义需要重新打开世界，支持范围见[存档保护](docs/datapack-save-validation.md)。
- **区块流水线 S0**：`director_pipeline_bench` 的可选 `pipeline-bench` feature 现可拆开世界线程
  的组装、交付、调度与等待，并对比计算池在回执驱动与 50 ms 节拍下的占用。量法、共享机器的
  三轮数据和优化优先级见 [S0 世界线程实测](docs/performance-optimizations.md#32-s0-世界线程实测区分做事空队列与-50-ms-派活节奏2026-11-27)。
  只量单岛齐步、无网络/存档负载；默认构建不含插桩，也没改游戏行为。
  **D3（2026-11-28）**：`features` 阶段多余的写范围互斥已去掉——官方
  `blockStateWriteRadius` 只由 `WorldGenRegion` 当作写入边界，不参与调度，Bamboo 的
  `features` 也只产出本区块纯增量、按固定顺序合并，Director 不再按它推迟相邻区块的派单。
  8 / 12 线程池空等下降约 20–35 个百分点，`features` 同时在途峰值从 5–7 升到 32–48；
  量法、逐字节对照与吞吐矩阵见 `docs/performance-optimizations.md` 第 40 节。改动只换
  「同时在途的任务集合」，交付内容与改之前逐字节相同，新增计数仍在 `pipeline-bench` 下、默认关闭。
- **区块流水线 S4 调度粒度（原型，已删除，2026-11-28）**：改法 A 的原型（整刻之间的空闲窗口里
  收计算回执并续派下一波依赖任务）量完之后**已经从代码里删掉**（用户 2026-11-28 决定），
  数字留在 [§34](docs/performance-optimizations.md#34-s4-调度粒度设计2026-11-28分支-cx-s4)
  和 [§37](docs/performance-optimizations.md#37-d0-真实刻负载下的区块生成基准2026-11-28分支-cb-d-loadbench)
  里，只作为和 Director 线程的对照：合成负载下空载吞吐 2.3–2.6×，但开刻晚到 p95 12–14 ms，
  35 ms 负载下超期刻比基线还多。S0 的测量脚手架（`--s0 reply|paced`、`--paced-load-us`、
  `--dump-entities`）和真实负载基准（`genload-*` 场景、`run-genload.sh`）都还在。
- **Director 的推进方式 `director_mode = thread | tick`（服务端缺省 `thread`，2026-11-29 起）**：
  `WorldConfig::director_mode` 是 D 方案唯一的开关，`bamboo.toml` 的 `director_mode`、
  `bamboo-loadtest serve --director-mode`（这个基准参数缺省仍是 `tick`）和
  `director_pipeline_bench --director-thread` 都能设。用户决定「开计算池时缺省 `thread`」；
  §38.4 那次「岛的一刻 1–2 秒」随 cb-crash 的修复消失，重测见
  [§39](docs/performance-optimizations.md#39-缺省改成-thread重测与对照2026-11-29分支-cb-d-integrate)。
  `tick` 留作排查（怀疑区块加载 / 卸载的问题和 Director 线程有关时改成它对比），由世界线程推进。
  `thread` 在世界线程借出宿主时收回执、续派，收回时按序重放外发簿。没有计算池时当作 `tick`。
  逐字节对照、合成负载和真实负载（`genload`）
  下 `thread` 对 `tick` 的两张表见
  [§38](docs/performance-optimizations.md#38-d-方案集成director_mode--tick--thread2026-11-28分支-cb-d-integrate)。
  **已知限制**：① `thread` 下区块内容与线程数、回执到达时刻无关（导出逐字节相同），但区块
  交付落在哪一刻取决于调度，和 `tick` 不逐刻相同。② 世界线程收回宿主要等 Director 线程放下
  手里那一小批（最多 8 条回执），机器过载时这段等待会到毫秒级，数字见 §38、§39。③ 混合驱动的
  `catch_up` 等岛时也借出宿主，收回后再落地，见[收回等待复测](docs/profiling.md#422-混合驱动追赶时借出宿主)。
  ④ `SPAWN_MOBS` 规则在组装任务**派发**那一刻读取并随
  任务带走，规则切换的瞬间可能比 `tick` 早一次池往返，刷怪概率不变。⑤ 派岛前仍在世界线程处理本刻的票。
  20 人飞行加 14 个忙进程复测，四轮日志里 `ticket_update` 最高 7.57 ms，没复现此前的 70.11 ms。
  D4 需要把票表和投信移交给 Director，并明确派岛时哪些等级变更已经可见，见
  [票处理复测](docs/profiling.md#42-派岛前的票处理)。D3 见上一条。⑥ 真实地形的计算池在
  `chunk_worker_threads = 0` 时按逻辑核数减一配置，至少 2 条，区块内容与线程数无关。
  ⑦ 真实负载下
  `thread` 每秒交付的区块更多，同一段时间里加载着的区块和实体也更多，所以在区块跟不上玩家的
  场景里每刻的耗时比 `tick` 高（§39 的数字和站立对照）；这是多模拟了玩家附近本该加载的区块，
  不是 Director 线程本身的开销。
- **内存构成实测与结构模板压缩**（`op-memprof`，2026-11-21）：新增堆分析器
  `tools/mc-bamboo-memprof` —— 记账全局分配器按调用栈统计还活着的字节，再按归属汇总，
  另读 Windows 进程工作集、私有提交、堆与地址空间、线程栈；`run.sh` 固定种子 20261121、
  视距 8，在「起服后空载 / 一名假玩家在线 / 玩家离开后」三个时刻各取一份读数。实测最大头是
  **解析后的结构模板 NBT**：在线约 318 MB、玩家离开后仍约 318 MB 不释放（官方
  `StructureTemplateManager` 的 `structureRepository` 也是全量常驻，Bamboo 原先还按线程各留一份）。
  两项原型已落地：① 拼装阶段只留「尺寸 + 拼图方块」的全进程共用外形表，整份模板按需解析进
  **有上限**的线程本地缓存（`crates/mc-bamboo-worldgen/src/structure/template.rs` 的
  `TemplateShape`）；② 缓存的压缩区块帧 `shrink_to_fit` 掉按未压缩长度预留的多余容量
  （`crates/mc-bamboo-game/src/outgoing.rs`）。同一固定种子、不带分析器的 release 服务端实测
  在线工作集 588 → 260 MB、玩家离开后 505 → 201 MB；`jigsaw templates` / `jigsaws` / `pieces`
  与 `gen-world` 结构位置 0 不一致。**已知限制**：有界模板缓存是**故意和官方不同**的——官方
  `getOrCreate` 的 `structureRepository` 从不清空，Bamboo 攒到 `CACHE_BLOCK_BUDGET` 个方块项
  就整表清空、下次重新解析（模板不可变、可重解析，结果逐字节不变，只多花一点 CPU）；全进程
  外形表用一把 `Mutex`，多生成线程同时查外形会短暂争用，没测吞吐影响。堆分析器自身每块多一个
  ≥8 字节的头、另占 76 MB 站点表，进程级读数偏大，真实读数一律以不带分析器的 `bamboo` 为准；
  归属规则是按函数名匹配的启发式，改函数命名或内联会串类；只在 Windows 上有 PDB / `HeapCompact`
  实现。`HeapCompact` 压实实验显示空闲堆块不会退还给系统，故没有改分配器。
- **地物注册表全进程共享**（`op-memprof` 续，2026-11-22）：堆实测里优化后最大的常驻项是
  每条生成线程各 `parse` 一份的只读 `feature::registry::Registry`（在线 / 离开后约 25 MB 常驻）。
  现把它解析进 `Worldgen`（已由 `Worldgen::shared()` 全进程共用一份），`chunk::Generator` 改为
  借用 `&'a Registry`，去掉每线程副本。结果逐字节不变：`gen-world --through features`
  （3538944 方块）、`chunkgen`、`structures`、`structure-rings`、`jigsaw templates` 全 0 不一致。
  同口径重测该归属 25.14 → 0 MB、共享 `Worldgen` 22.02 → 24.93 MB（吸收唯一一份），净常驻约
  −22 MB；不带分析器的 release 服务端玩家离开后工作集 181 → 157 MB，见
  `W:/data/bamboo-agents/reports/op-memprof.md` 与 `docs/profiling.md` §20.1。
- **结构状态与群系表全进程共享**（`op-memprof` 续，2026-11-22）：每条计算线程原先各自解析
  一份 `WorldStructureState`（结构集、结构 / jigsaw 注册表、模板池、要塞环位置）和一份群系
  `ParameterList`。两者构造后只读，现按 `(seed, settings, flat)` 全进程缓存一份 `Arc`，R 树
  `lastResult` 仍是线程本地。结果逐字节不变：`structures`、`structure-rings`、
  `chunkgen --through features` 全 0 不一致；同口径重测气候树 6.85 → 1.71 MB、结构状态类
  15.74 → 10.56 MB，约 −10.9 MB 常驻，`plain` 离开后工作集 157 → 145 MB，见
  `docs/profiling.md` §20.2。开世界时按存档最终配置登记三个维度，最后一个匹配的世界及其后台预热、
  探险地图查询结束后，释放对应结构状态与群系表。换种子、换平坦参数和同进程重开均可回收。
- **`Worldgen` 只留启服后还会读的注册表**（`op-memprof` 续，2026-11-22）：`Worldgen::raw` 原先
  克隆整份 `worldgen.json`。启服后只有 10 张顶层表会被读（噪声设置、密度函数、地表规则 / 条件、
  雕刻器、结构集 / 结构、模板池、处理阀），多噪声预设、地物三张表、`features_per_step`、
  `block_state_provider`、`end_biomes`、`noise` 解析完就没人再读；现在只复制那 10 张
  （`crates/mc-bamboo-worldgen/src/lib.rs` 的 `RUNTIME_TABLES`）。结果逐字节不变——只是不再
  保留没人读的键：`chunkgen --through features`、`structures` 全 0 不一致。同一快照
  `shared Worldgen` 24.93 → 11.50 MB（−13.43 MB 常驻）；不带分析器的 release 服务端
  54.6 / 212.4 / 145.0 → 38.9 / 192.5 / 128.3 MB（空载 / 在线 / 离开后，忙机器 ±10–20 MB），
  见 `docs/profiling.md` §20.3。模板池后来进一步改成进程级常驻，`RUNTIME_TABLES` 收到 9 张，
  见下一条。
- **不再重复全量解析世界生成数据 + 模板池进程级常驻**（`op-memprof` 续，2026-11-22）：
  `chunk::Generator::with_settings` 原先通过 `parse_settings` **重新解析整份 `worldgen.json`**
  （4.4 MB）只为取一个几 KB 的 `noise_settings` 条目，每条生成线程各付一次；
  `feature::fossil::chain` 每次放化石也要解析两遍。现在都直接取 `Worldgen::raw()` 里已有的
  `noise_settings` / `processor_list`，无调用者的 `feature::noise_state::holder_registry()`
  一并删掉。拼图模板池 `template_pool` 只随数据版本变，解析一次存进 `Worldgen::template_pools()`，
  `WorldStructureState` 克隆 `Arc`，`raw` 从 10 张收到 9 张。结果逐字节不变：`chunkgen
  --through features`（886272 项）、`jigsaw pools`（2205 池 / 19994 件）全 0 不一致。同一快照
  `startup` 的 tracked live 13.5 → 11.9 MB、`shared Worldgen` 11.50 → 8.41 MB（−3.09 MB）。
  **已知限制**：`TemplatePools::parse` 在启服时就预计算 `max_size`，因而会提前加载模板外形；
  空服比改动前多约 1.5 MB（有玩家时本来就会加载），见 `docs/profiling.md` §20.4。另实测
  「玩家离开后」：离开 20 s 时工作集 296.7 MB，3 s 后 104.2 MB（默认 30 s 空闲释放清掉
  128 MB 地形 + 64 MB 地物两份缓存），再强制 `EmptyWorkingSet` 只降到 2.2 MB 而私有提交仍是
  90.1 MB（纯换出页面，不是真正归还）。所以用户看到的「离开后掉不下来」有一部分是读数早于
  空闲释放；两份缓存的 MB 上限就是在线峰值的硬上限，可在 `bamboo.toml` 调小。
- **sin 表与结构群系 R 树去重**（`op-memprof` 续，2026-11-22）：`Mth.sin` 的 65536 项表
  原在 `mc-bamboo-core`、`carver`、`feature::ores`、`feature::dripstone_utils` 和
  `mc-bamboo-loot` 各建一份（各 256 KB），现在只留 `mc-bamboo-core::mth` 那一张。
  `ParameterList` 的 R 树 / 参数点 / 值改为 `Arc` 共享，新增 `fork()`：结构线程不再从条目
  重建一棵群系 R 树，而是 fork `Worldgen` 里的预置，只换 `lastResult` 槽的编号（官方每份
  `ParameterList` 的 `ThreadLocal lastResult` 本来就独立）。同一在线快照「template pools and
  structure state」9.43 → 7.90–8.52 MB，结果逐字节不变（`chunkgen --through features` 3545088 项、
  `structure-rings` / `structures` / `structure-validity` 全 0 不一致）。见
  `docs/profiling.md` §20.5。剩下这 7.9 MB 里约 6 MB 是**每条计算线程各编译一份**的密度函数
  采样器（`SeededRouter`），见下一条。
- **一份编译好的生成器 + 丢掉路由的重写记忆**（`op-memprof` 续，2026-11-22）：用计数分配器
  实测，一个 `SeededRouter` 建成后留下 ≈1.43 MB，其中 ≈1.28 MB 是 `Compiler` 的
  `SLICE_UNIFORM_AXES` 重写记忆（用地址钉住整份密度函数图），编译完就没用了；
  一个 `chunk::Generator` ≈237 KB，而每条计算线程原本一个、结构线程再一个。现在
  `SeededRouter::new` 编译完立刻 `Compiler::release_rewrites()`，`Worldgen::shared_generator`
  按 `(设置, 种子)` 全进程缓存一份 `Arc<chunk::Generator>`，地形线程和结构线程共用（平坦世界
  要先覆盖常数列，仍按线程各建一份）。为了让生成器能跨线程共享，`material::System` 的
  陶土色带随机源改成 `prepare` 的局部变量（只在那里用一次，取数顺序不变）。实测同一
  `left` 快照「template pools and structure state」7.84 → 1.54 MB、「generators」
  1.16 → 0 MB，合计约 **−7 MB 常驻**；进程级读数在忙机器噪声里看不出来。结果逐字节不变：
  `chunkgen --through features` 3545088 项、`structures`、`structure-rings` 全 0 不一致，
  见 `docs/profiling.md` §20.6。共享生成器随最后一个使用相同种子和设置的世界及其后台任务释放。
  只在世界开关时登记、回收，逐柱生成不查引用表。独立调用生成接口的程序没有世界关闭事件。
  结构线程的 `SeededRouter` 共用预热时编译的噪声和缓存子树，各自保留求值上下文与其余分支。
  同一主世界八线程连同共享状态，实测存活申请从 2040126 降到 1114980 字节，见
  [第六轮测量](docs/worldgen-instructions.md#第六轮世界关闭时回收共享缓存)。
- **游戏里的群系查询**：方块层的 `Level::biome_id` 就是官方 `Level.getBiome(pos)`，没有缺省实现
  （测试夹具显式返回自己的固定群系）。游戏层 `biome_lookup::LevelBiomes` 照字节码走
  `BiomeManager.getBiome`：种子是 `BiomeManager.obfuscateSeed(世界种子)`，八角插值选 quart，再走
  `LevelReader.getNoiseBiome`：区块在就读区块的群系调色板（quart y 夹进世界），区块没加载就像
  `ServerLevel.getUncachedNoiseBiome` 一样直接问群系源（不夹高度）。精确驱动的 `RegionLevel`、并行驱动
  的只读视图、生成期刷怪、`/execute if biome`、钓鱼战利品和「位置」进度都走这一份，所以自然刷怪的
  群系表、按群系挑的变种（村民、兔子、青蛙、鱼、溺尸、史莱姆……）、流浪商人、降水和草方块骨粉都用
  真群系。不是全分辨率群系的环境属性（`SNOW_GOLEM_MELTS`、`CAN_PILLAGER_PATROL_SPAWN`）照官方走
  `getNoiseBiomeAtPosition`，取这一格所在的 quart、不插值；快乐恶魂按 `Level.precipitationAt`
  （要下雨、看得见天、不低于高度图）决定回血快慢。性能：自然刷怪一刻要问 570–1740 次群系；
  按起点 quart 缓存八个角的扰动和每个格内位置选中的角（答案逐位不变），一次查询约 32–37 ns，
  不带缓存约 38–42 ns（release，真实刷怪查询序列重放）。**对拍**：`mc-bamboo-vanilla biome-lookup
  java` 在官方生成的区块上用 Unsafe 造的 `ServerLevel` 问 `getBiome`，每个种子 3 个落在群系交界的
  窗口（第 3 个在世界边界附近），5×5 区块挖掉两个洞、再往外 3 格，高度跨世界上下界和海平面；
  normal / large_biomes / amplified 各 6 种子 7,854,552 格 0 不一致（其中约 160 万格走「区块没加载」，
  约 19 万格插值选到的群系和这一格自己的 quart 不同）。**已知差异**：区块没加载时官方查群系参数表的
  R 树，平局选哪条取决于这条线程之前的查询（`lastResult`）。Bamboo 给这条路单独一份按线程保留的
  状态（不和生成共用、不每次清零），和官方主线程的行为一样，但两边之前问过的东西不同时平局结果可能
  不同；对拍两边都从空状态按同样的顺序查。官方 `getChunk(..., BIOMES, false)` 对票等级够、还没生成
  到 BIOMES 的区块会当场生成再读，Bamboo 把所有没加载的区块都当成没有，直接问群系源（新区块的
  调色板通常就是群系源的答案，`/fillbiome` 改过又卸载的区块可能不同）。
  对齐需要按加载票交付 BIOMES 阶段的群系格，并让同一线程的查询历史与官方一致。
- **自然刷怪（本轮接入）**：`NaturalSpawner` 已照官方移植并接进岛的一刻，位置在随机刻之前
  （`ServerChunkCache.tickChunks` 先刷怪再跑随机刻）。群系刷怪表、`MobCategory` 上限和
  `spawn_cost` 由生成器从官方 `Biome` 的 `NATURAL_MOB_SPAWNS` 环境属性导出
  （`crates/mc-bamboo-data/src/generated/mob_spawns.rs`），不手写。已做：每刻重算计数
  （`createState`）、全局上限 `maxInstancesPerChunk * spawnableChunkCount / 289`、
  `spawn_mobs` / `spawn_monsters` 规则、`gameTime % 400 == 0` 才刷的持久类别、按玩家的上限
  （`bamboo.toml` 的 `spawn_per_player_cap`，默认开）、`getRandomPosWithin` 与
  `WORLD_SURFACE` 高度图、离玩家和出生点 24 格、`ON_GROUND` 的方块/光照/碰撞条件、
  `Monster.isDarkEnoughToSpawn`、`PathfinderMob.checkSpawnRules`（`getWalkTargetValue >= 0`）、
  `finalizeSpawn` 与按组生成（牛按 `AgeableMobGroupData` 抽幼年；马按 `HorseGroupData`、羊驼按 `LlamaGroupData` 同组共享毛色，驴和骡的幼年概率是 0.2；马科的 `getMaxSpawnClusterSize` 是 6）。刷怪区块列表用岛自己的
  世界随机源打乱（即使这一刻没有可刷的类别也照官方打乱）。**已知差异与未做**：
  - 26.3 所有 `Mob` 实体类型都已建模（群系和结构刷怪表里出现的 57 种都在 `MobType` 里），刷怪表的每一项都会真的生成；数据包往表里加非 `Mob` 的实体类型时，官方 `getMobForSpawn` 拿不到生物、这一组结束，Bamboo 同样结束这一组。内置群系刷怪表的 811 个条目涉及 52 种生物，`natural-spawn` 逐表核对顺序、类型、权重、组大小范围、抽样和后续随机状态，包含空表和低权重条目。`ON_GROUND` 按实体类型检查落脚块，冰和霜冰只允许北极熊通过此层，北极熊自己的群系与亮度规则仍须通过。已对拍的刷怪路径（`mob-oracle --only natural_spawn`，含僵尸马的平原白天场景）覆盖单条目刷怪表、固定区块顺序、四档难度、日 / 夜 / 雷暴 / 火把、24/32/128 格、全局与局部上限、史莱姆区块和沼泽月相、流浪者找天和沼骸的雪地 / 沼泽群系表、焦骸的沙漠夜里 / 白天 / 遮天 / 和平四个场景、硫磺方块怪的 sulfur_caves 暗处 / 白天 / 强光 / 和平四个场景、犰狳与山羊、鱿鱼 / 发光鱿鱼 / 鱼类的水体夹具，鹦鹉的丛林白天与暗处，以及海豚 / 美西螈、青蛙 / 蝌蚪和野生动物的夹具；猪和鸡各有温带 / 暖 / 冷三种花色的白天场景（`pig_temperate`、`pig_day`、`pig_cold`、`chicken_day`、`chicken_warm`、`chicken_cold`），另比每只的花色 / 羊毛颜色和叫声，鸡的 `eggTime` 取自实体自己没播种的随机源不比，另有马、驴、羊驼各一个白天场景。水生生物的海平面由游戏层按世界类型给（超平坦 -63，噪声世界读设置，进程内只解析一次）。群系和结构刷怪表里的生物都已建模。幻翼不在群系刷怪表里，只由主世界的 `PhantomSpawner` 刷出。蠹虫、末影螨、铁傀儡和雪傀儡另有来源，包括虫蚀方块、末影珍珠、村民召唤和方块图案。
  - 生成位置的实体阻挡照 `Mob.checkSpawnObstruction` 看所有 `blocksBuilding` 实体（生物、
    TNT、下落方块和玩家）；`noCollision(AABB)` 只看方块和硬碰撞实体，船与矿车都已建模，
    当前 `is_hard_colliding` 包括船和活着的潜影贝（矿车不算这里的硬碰撞实体）。
  - 僵尸和尸壳的 `finalizeSpawn` 已按 `Zombie` / `Husk.finalizeSpawn` 完整移植（跟随距离、左撇子、
    捡物、组内共享的幼年、鸡骑士判定、破门、盔甲与武器、附魔、万圣节头饰、`handleAttributes`、
    尸壳的二次捡物判定）。鸡骑士已生成并骑乘（见「生物骑乘」）；尸壳自然生成时照官方
    `Husk.finalizeSpawn` 在骆驼尸壳生成盒无碰撞后取 10% 概率，命中时给铁矛并用通用骑乘
    接上「尸壳 + 焦骸骑尸壳骆驼」三人组（见「焦骸和尸壳骆驼」）。
  - `customSpawners` 在村庄和女巫小屋尝试刷猫；困难难度下僵尸受伤后的增援已接入（见猪灵一节后的已知限制）；
    流浪商人和行商羊驼由商人刷新器生成，巡逻队由巡逻刷新器生成。
    （刷怪笼已做成活的方块实体，见上面「刷怪笼」一条。）
    结构刷怪覆盖（前哨站 / 女巫小屋 / 海底神殿）和 `PatrolSpawner` 已接入，见上面的
    「掠夺者」「巡逻队」「结构刷怪覆盖」三条。
  - `spawnableChunkCount` 取本岛玩家周围 17×17 方形的并集，不依赖区块加载状态；旁观者由
    `spectators_generate_chunks` 决定是否计入。官方使用维度级票据追踪器，跨岛与票据尚在
    交付时可能不同。
  - 刷怪列表只收已达方块 tick 等级、水平离非旁观玩家不到 128 格的区块，打乱后再检查
    实体 tick 等级。岛内按玩家距离表的桶序收集再打乱，保留移动、离开和重叠造成的探测顺序。
    对拍的 18 帧逐项核对候选数、打乱前后列表和下一次取数。各岛在刷怪阶段按玩家编号更新
    位置，拆合岛、同刻多次迁移或关闭刷怪期间的移动可能留下不同的桶序。无限超平坦用模拟距离近似票据等级。
    官方在遍历刷怪区块时穿插雷击；Bamboo 保留既有的雷击/随机刻阶段，雷暴下取数顺序不同。
  - `doMobSpawning` 为假时整段不跑、一个随机数都不取；官方这时仍会收集刷怪区块并用世界随机源打乱（只差随机序列，不刷怪）。保留这条差异：多岛测试依赖关掉刷怪的岛在一刻里不取数。
- **生成期刷怪（`spawnMobsForChunkGeneration`，本轮接入）**：噪声世界新生成的区块（以及盘上
  还没到 `SPAWN` 就续跑的区块）在 Director 完工组装时按查询点群系的 `CREATURE` 刷怪表和
  `CREATURE_WORLD_GEN_SPAWN_PROBABILITY`（生成器导出，0.1 / 0.07 / 0.04 / 0.03）刷动物，生物放进
  区块的实体盒，随区块交付和存盘；超平坦和 `doMobSpawning` 为假时不刷，和官方一样。装饰随机源
  （循环、选表、组大小、起点、漂移、朝向）与区域随机源（`finalizeSpawn`）分开建，查询点
  `(minX, 319, minZ)` 的全分辨率群系和 quart 群系分别决定刷怪表和概率。`mob-oracle --only gen_spawn`
  用官方平原表和公式地形（台阶、水、沙、树叶、草丛，四种光照）比对装饰随机源指纹、
  区域随机源指纹、每只动物的类型、坐标、朝向、幼年、左撇子、农场动物的花色 / 羊毛颜色和叫声、
  马科的属性、变种、花色与力量；`mob-oracle --only gen_spawn_misc` 另对拍蘑菇岛与冰冻海洋的动物表，
  `--only gen_spawn_panda` 对拍竹林，都比随机源指纹与每只动物的类型、坐标、朝向、幼年和左撇子；
  `--only gen_spawn_turtle` 对拍沙滩（平地、台阶地形、暗光，以及 `y < seaLevel + 4` 边界两侧），
  另比海龟 `finalizeSpawn` 记下的家方块（3300 例、553 只海龟 0 不一致）。`checkTurtleSpawnRules`
  读的海平面是生成器的海平面（`WorldGenRegion.getSeaLevel()`），和运行时自然刷怪同一个值。
  主世界 39 个非空 `CREATURE` 表的 19 个物种都创建实体并取区域随机源。狐狸和熊猫用
  `NO_RESTRICTIONS`，鹦鹉按包含树叶的高度图落地。下界炽足兽及其骑手走下界生成期路径。
  `--only gen_spawn_parrot` 在竹林核对五种鹦鹉花色、后续动物的初始化和两条随机源（2300 例、51 只鹦鹉）。
  `--only gen_spawn_camel` 在沙漠核对骆驼的属性和站姿起点（2700 例、14 只骆驼），站姿按派发时的游戏刻计算。
  **进世界前的一趟存读**：官方 `WorldGenRegion.addFreshEntity` 把生物交给 `ProtoChunk.addEntity`
  当场存成 NBT，区块升到 FULL 时 `ChunkStatusTasks.postLoadProtoChunk` 再按 `EntitySpawnReason.LOAD`
  读回。主世界和下界生成期刷出的行在放进实体盒前照做一遍（`archive::reload_generated_rows`）：
  马科构造时的 53 血夹到 `finalizeSpawn` 随机出的上限（官方新建的马要到第一刻
  `refreshDirtyAttributes` 或读档才夹），野狼走 `setTame(false, true)` 建出 `max_health = 8` 的实例。
  之前这些行直接进盒子，未跑过刻就存盘的区块里马的 `Health` 是 53、狼没有 `max_health`，
  读一遍再存就变了。四组 `gen_spawn*` 对拍逐只比较存进原型区块的 NBT 和读回再存的 NBT
  （除 `UUID`、`Brain`、鸡的 `EggLayTime` 外的全部键，`attributes` 按 `id` 排序），
  `--break-self-test gen_reload` 跳过这趟存读，`gen_spawn` 检出 342 处、`gen_spawn_panda` 2 处。
  **已知差异**：
  - 刷怪在拿到最终方块和光照的完工组装时执行，具体在世界线程还是计算池上取决于 `director_mode` 和计算池设置。
  - 中心区块外的格子按空气、无光照数据读（官方 `spawn` 只要求邻居到 `biomes`）；群系按纯函数
    重算，没有读区块里存的群系，R 树 `lastResult` 的平局可能和官方批量结果不同。刷怪夹具用固定群系。
    `biome-lookup` 在官方生成的区块边界记录八角插值后实际读取的 quart，覆盖上下界外的高度；
    同时以相同的 R 树查询历史比对该点重算的群系。
  - 生成的实体 UUID 由世界种子和区块坐标派生（官方实体随机源不带种子）。
- 地物（`ChunkStatus.FEATURES`）阶段：纯函数已按 `docs/worldgen-features-plan.md` 的分类
  逐类移植，游戏的 FEATURES 阶段会执行这些地物。按 5.2 的分类，非植被里已按官方 26.3
  移植并对拍 0 不一致的有 `ore`（流水线里程碑）、`disk`、`underwater_magma`、
  `spring_feature`，以及洞穴和冰雪类的 `large_dripstone`、`speleothem_cluster`
  （`dripstone_cluster` / `sulfur_spike_cluster`）、`speleothem`
  （`pointed_dripstone` / `sulfur_spike`）、`spike`（`ice_spike`）、
  `blue_ice`、`disk` 的 `ice_patch` 和 `freeze_top_layer`；它们共用 `dripstone_utils`
  （`SpeleothemUtils`、`Column.scan`、`FloatProvider`、`Mth` 助手、带属性的
  `pointed_dripstone` 状态），`WorldgenRandom` 补了 `nextGaussian`，`FeatureWorld` 带
  `seaLevel`，`placement.rs` 补了 `environment_scan`，`provider.rs` 补了
  `clamped_normal`，Java 对拍代理补了 `isWaterAt` / `isInsideBuildHeight` /
  `getBrightness`。`chunkgen` 的 `--ore-only` 已泛化成 `--types ID,ID`（也认
  `--feature-types`）诊断白名单，过滤不动 `features_per_step` 的全局 index。
  联合对拍时同时选择 `blue_ice` 和 `iceberg`，让冰山先提供蓝冰所需的相邻浮冰（`packed_ice`）。
  `--types minecraft:blue_ice,minecraft:iceberg --chunk -200 117 --scan 3 --seeds 1 --salt 13`
  （种子 0 的 `frozen_ocean`）是 **0 不一致 / 0 skipped**，把 `place` 开头改成写一格 `STONE`
  会报 **54 处**，确认不是空跑。种子 -1 的 `(53,78)` 附近也是 0 不一致。
  注意默认坐标（`FIXED_CHUNKS` + 随机）里没有冻洋，单跑 `blue_ice` 会空跑。
  step 7 地下装饰里的 `sculk_vein` 由 `multiface_growth` 覆盖（代码来自 `cb-wg-aquatic`），
  在 `deep_dark` 定点对拍 0 不一致；**注意默认坐标（`FIXED_CHUNKS` + 随机）下它一次都不放方块，
  必须用 `--chunk -42 111 --scan N`（种子 0 的 `deep_dark`）才比得到**。
  `sculk_patch`（`SculkPatchFeature` + `SculkSpreader`）也已移植到
  `feature/sculk_patch.rs` 并**对拍 0 不一致**：`--steps 7 --types
  minecraft:sculk_patch_deep_dark --chunk -42 111 --scan 3` 在三种子 / 三种扫描尺寸下
  均 0 不一致 / 0 skipped（最多 27 中心 / 23887872 方块），把 `attemptPlaceSculk`
  写死的方块换成石头会报 160 处，确认不是空跑。step 7 全 7 个 placed feature
  一起放开也是 0 不一致。踩过的坑：`BlockPos.betweenClosed` 的遍历顺序是
  **x 内层、y 中层、z 外层**，按 x 外层写会让 `ChargeCursor` 的邻格洗牌从不同的
  格子起步，导致所有游标走错路径（写入总量反而更多，但位置全偏）。
  `sculk_patch_deep_dark` 和古城专用的 `sculk_patch_ancient_city` 共用放置实现。湖、晶洞、冰山、地牢、化石、沙漠井和植被均已进入地物阶段；各类型的触发区块与对拍范围见[地物端到端覆盖](docs/worldgen-e2e-coverage.md)。
  `freeze_top_layer` 已移植并逐方块 0 不一致：它复用 `biome_temperature` 里的
  `getHeightAdjustedTemperature`，逐点群系由主循环的 `BiomeManager` 未缓存解算器给出，
  没有改 `Feature::place` 签名（在 `composition.rs` 的 `place_feature` 里单开一个分支）。
  `FeatureResult` 现在带
  方块实体和 `PostProcessing` 位置表，后者已逐段对拍并随 `build_region_column` 写进存档。
- 结构生成（`docs/worldgen-structures-plan.md`）已接进 Director（本轮）：**所有**结构的起点、引用、
  Beardifier 和 `structures` 存档键都照官方生成并存盘；`cb-wg-structures` 合入 main 后
  四个代码生成单件结构与废弃传送门的 `postProcess` 也已逐方块对拍 0 不一致，允许清单里
  所有已验证类型全部打开写方块。以下为历史对拍明细：
  `worldgen.json` 从官方导出了 `structure_set` / `structure` / `template_pool` / `processor_list`
  四个注册表。`mc-bamboo-worldgen::structure` 移植并逐格对拍了 `random_spread` 的潜在起点、
  四种频率削减（9280 个比较 0 不一致）、`createStructures` 的加权选择 / `existingStart` 短路
  （9744 个序列 0 不一致）、`createReferences` 的数据结构，以及要塞 `concentric_rings` 的
  `findBiomeHorizontal` 群系吸附和环位置（6 种子 768 个环位置、96 个 `findBiomeHorizontal`、
  864 个 `isStructureChunk` 检查全 0 不一致）。每个新对拍都先故意改坏一处确认会失败。
  `structure-validity` 又把 `Structure.generate` 的 `findValidGenerationPoint` 三件通用判定
  （整列 quart 群系成批扫描 `couldValidBiomeExistOnTopOfChunkCenter`、
  `iterateNoiseColumn` 的四角 `getFirstOccupiedHeight` / `getLowestY` /
  `getMeanFirstOccupiedHeight`、单点 `createResolver` 的 `isValidBiome`）用官方
  `Structure.GenerationContext` 逐字段对拍。6 种子 × 20 区块，比 52 个结构的合法群系名、
  600 个高度字段（56 个不同值）、11280 个整列 / 起点群系判定字段、2040 个加权序列、
  2040 个放置判定和 960 个组合字段，共 16972 个比较，0 不一致。
  除了原来六个结构集的组合，还对主世界全部 17 个 `random_spread` 结构集用
  `isStructureChunk` 过滤，15 次命中，10 个区块通过后续中心判定。反转放置判定能抓到差异。
  中心判定使用 `onTopOfChunkCenter` 的通用群系和高度条件。实际结构起点另由生成流水线核对。
  这批对拍当时是纯函数；后来 `structure_starts` / `structure_references` 已按纯函数重算接进
  Director 流水线（`structure-pipeline` 用官方 `createStructures` / `createReferences` 对拍
  游戏里同一条路径），起点也经 `pipeline::WorldStructureStart` 带上完整结构件列表供放置阶段使用。
  本轮新增并完成对拍的里程碑：四个代码生成单件结构（沙漠神殿、丛林神殿、女巫小屋、
  埋藏的宝藏）的结构件布局（`structure-single`，8 种子 × 12 区块 × 4 类 = 384 查询、
  384 结构件、384 行比较 0 不一致）；雪屋 / 沉船 / 海底遗迹三种需要 `.nbt` 模板的单件结构
  布局（`structure-templated`，8 种子 × 12 区块 × 5 类 = 480 查询、1685 结构件、1685 行
  比较 0 不一致——雪屋覆盖 3 个模板 / 4 种 rotation / 1–12 件的深度分支，沉船覆盖 23 个
  模板（沙滩表 11 + 海洋表 20，两表重叠 8 个）、海底遗迹覆盖暖 / 冷两种群系、48 个模板、
  大遗迹 cluster 分支 3–27 件；三处故意改坏——雪屋梯子 pivot 262 处、沉船 pivot 142 处、
  海底遗迹 cluster 位置下界 68 处与冷水完好度 263 处——确认失败后还原回 0）；废弃传送门的
  结构件布局（`structure-ruined-portal`，6 个结构变体 × 6 种子 × 18 区块 = 648 查询、
  110 个结构件、110 行比较 0 不一致——覆盖五种 `VerticalPlacement`（`in_nether` 不做）、
  `Mirror.FRONT_BACK` 与 `NONE`、`can_be_cold` 真假，`findSuitableY` 走新增的
  `Generator::base_column` 整列原语；两处故意改坏——`findSuitableY` 的三格门槛改两格 23 处、
  `MIRROR_FRONT_BACK` 常量 2 改 1 68 处——确认失败后还原回 0）；存档
  `structures` 键
  （`structure-save`，8 case 的规范 NBT 0 不一致，官方 `PiecesContainer.load` / `save` 往返、
  `world-dir` 的 `SerializableChunkData.parse` 都能读带该键的区块）。`structure::post_process` 里
  四个代码生成单件结构（埋藏的宝藏、女巫小屋、沙漠神殿、丛林神殿）的 `postProcess` 方块部分
  已由 `structure-post-process` 按**写入日志**逐格对拍（比「写前写后的状态差异」严格：结构写在
  地形上的方块不算状态变化，但官方确实写了），4 种子 × 4 区块 × 4 类共 64 查询 0 不一致；
  这四类和废弃传送门的 `postProcess` 都在 `feature` 阶段的结构分支里真的写方块，
  `structure-e2e` 用官方 `ChunkgenOracle --structures` 和游戏里同一条 FEATURES 路径逐方块比
  3×3 九宫格（含沙漠神殿起点、前哨站、村庄、要塞、矿井、沉船、海底遗迹、古城、古迹废墟等）。
  另有把结构起点真正接进 Director（`Beardifier` 见下面单独一条）；
  `.nbt` 结构模板已由 `cb-wg-jigsaw` 分支从官方 jar 原样导出成
  `mc-bamboo-data::structures`（1511 个、4236847 gzip 字节，重跑无 diff），并用官方
  `NbtIo` 逐节点对拍 0 不一致；Rust 侧 `structure::template` 能读出方块、方块实体和拼图方块。
  jigsaw 结构件生成（`JigsawPlacement.addPieces`、五种 pool element、村庄 5 种 / 前哨站 /
  古城 / 试炼密室 / 古迹废墟的结构件列表与官方对拍）和 `pillager_outposts` 的排除区
  都已接进游戏里的结构路径（`structure-e2e` 有前哨站、古城和古迹废墟的定点区块）。
  整列判定与起点单点判定在这批数据上从未不一致（主世界群系沿 Y
  基本恒定），两条路径各自用故意改坏单独验过。结构刷怪覆盖已照 `ChunkGenerator.getMobsAt`
  接好（前哨站 / 女巫小屋 / 海底神殿，见生物一节的「结构刷怪覆盖」），前哨站的结构件已在正式
  世界里放置并刷出掠夺者。
- 多件式结构的结构件布局与前置判定（分支 `cb-wg-multipiece`）：
  `mc-bamboo-worldgen::structure::pieces` 把四个「用代码生成结构件列表」的结构布局**全部**
  移植成纯函数——废弃矿井（普通 / 恶地）、要塞、海底神殿、林地府邸
  （`MansionGrid` + `MansionPiecePlacer.createMansion`，模板包围盒由 `cb-wg-jigsaw` 导出的
  1511 个 `.nbt` 经 `mc-bamboo-data::structures` / `structure::template` 算出）：结构件的类型、
  包围盒、朝向、genDepth、各子类参数，以及世界随机源的取数次数和顺序逐步照官方 26.3 翻译；
  不含把方块写进世界的 `postProcess`（属放置那一步）。`structure-pieces` 对拍
  （`StructurePiecesOracle.java` 直接调官方结构件类、不启服务端 / 读存档 / 接受 EULA，
  海底神殿的 `childPieces` 走反射、林地府邸的 Java oracle 构造真实
  `StructureTemplateManager`）6 种子 × 8 区块、336 个查询、77960 个结构件逐项比
  0 不一致；四个结构各自先故意改坏一处确认失败（矿井丢弃首个 `nextDouble`、要塞丢弃
  `randomSmallDoor` 的 `nextInt(5)`、海底神殿扫描循环 5 改 4、林地府邸用错房间名 /
  多取一次随机）再还原。
  `mc-bamboo-worldgen::structure::start_point` 又移植四个结构各自的 `findGenerationPoint`
  前置判定（`findValidGenerationPoint` = stub 存在且 `isValidBiome(stub)`）：恶地矿井
  `getBaseHeight(WORLD_SURFACE_WG)`、海底神殿 `getBiomesWithin` 周边海洋 +
  `OCEAN_FLOOR_WG`、要塞 `getWorldPosition()` 起点、林地府邸四角最低高度 +
  `startPos.getY() < 60`；`chunk.rs` 加 `first_occupied_height_ocean_floor` 原语。新对拍
  `cargo run -p mc-bamboo-vanilla -- structure-generation <java>` 用官方
  `Structure.findValidGenerationPoint` 造 96 个查询、480 行、5286 个字段逐项比，
  0 不一致；故意丢掉 `isValidBiome` 过滤立刻 192 处不一致，还原回 0。
  海底神殿「只存一个 `MonumentBuilding`、读回 `regeneratePiecesAfterLoad` 重建房间图」的
  存档口径写在 `docs/worldgen-structures-plan.md` 4.1。
  存档这一块（第 7 步里属于这四个结构的部分）也已落地：`structure::pieces::Piece` 的
  子类字段带 NBT 类型（`Extra::Byte/Int/Float/Str`），`structure::save::SavePiece::from_layout`
  逐键写出官方类型（布尔 Byte、`Num`/`Type`/`Steps` Int、矿井 `D` 走
  `Direction.LEGACY_ID_CODEC_2D` 的 Byte、模板名 String，`Entrances` 是
  `BoundingBox.CODEC.listOf()` 的 IntArray 列表）；读回侧移植了
  `PiecesContainer.load`（jigsaw 的 `RENAMES`、未知 id 与坏标签跳过）、
  `StructureStart.loadStaticStart` 的字段集（`id = "INVALID"` 返回空）以及
  `OceanMonumentStructure.regeneratePiecesAfterLoad`（先取一次 `getRandomDirection` 对齐
  取数位置，再用存档 `BB` 的 `minX/minZ` 与存档朝向重建 `MonumentBuilding`，与生成共用
  同一个 `monument_building` 构造器）。新对拍
  `cargo run -p mc-bamboo-vanilla -- structure-load <java>`：80 个查询、8218 个读回结构件、
  656 行海底神殿重建逐项比 0 不一致；把重建里的方向取数换成常量会报 610 处不一致。
  **改坏验证发现的真 bug**：`structure-pieces` 原来把子类存档值压平成十进制，字节与整型
  写错也发现不了；现在类型进 token（`B:` / `I:`），矿井 `D` 按官方写成 Byte 之前会报
  3312 处不一致。
  矿井和要塞的结构件放置（`postProcess`）已移植，`structure-place` 对拍 0 不一致，并已随
  `PLACEABLE_TYPES` 允许清单接进 `feature` 阶段的结构分支：
  * `structure::piece_place`：官方 `StructurePiece` 的放置辅助（`getWorldPos` /
    `placeBlock` / `generateBox` 含 `BlockSelector` 重载 / `generateMaybeBox` /
    `maybeGenerateBlock` / `generateUpperHalfSphere` / `fillColumnDown` / `isInterior` /
    `isReplaceableByStructures`），用 `PieceLevel` trait 抽象世界读写。
  * `structure::state_transform`：`placeBlock` 里的 `BlockState.mirror` / `rotate`，
    覆盖栅栏（`CrossCollisionBlock` 四面）、墙上火把与按钮（`HorizontalDirectionalBlock` 的
    `facing`）、门（`DoorBlock`，镜像时还要 `cycle(HINGE)`）、铁轨（十种 `RailShape`）。
  * `structure::pieces::mineshaft_place`：矿井四种结构件（走廊 / 交叉口 / 楼梯 / 房间）的
    `postProcess`。`structure-place` 对拍（`StructurePlaceOracle.java` 在假
    `WorldGenLevel` 上跑官方 `postProcess`）**0 不一致**（普通 / 恶地各 32 条查询）。
  * `structure::pieces::stronghold_place`：要塞十二种结构件（`ChestCorridor` /
    `FillerCorridor` / `Straight` / `PrisonHall` / `LeftTurn` / `RightTurn` /
    `RoomCrossing` 三种 layout / `StairsDown` / `StraightStairsDown` / `FiveCrossing` /
    `Library` / `PortalRoom`）的 `postProcess`，含 `SmoothStoneSelector` 与四种
    `SmallDoorType`。`structure-place` 对拍 **0 不一致**（32 条查询，十二种结构件都放到）。
  * 四个代码生成单件结构的 `postProcess`（埋藏的宝藏 / 女巫小屋 / 沙漠神殿 / 丛林神殿）
    走另一个对拍子命令 `structure-post-process`（`StructurePlaceOracle.java`，按写入日志逐格比）：
    4 种子 × 4 区块 × 4 类共 64 查询 0 不一致（女巫小屋生成实体那一支按官方 abort，方块部分两边都写完）。
  * 对拍口径说明：`structure-place` 对整个结构碰到的每个区块调一次 `postProcess`，比
    结构件清单、每次调用的写入次数（`STRUCTURE_PLACE_TRACE=1` 时比按顺序的每一次写入）
    和每个写过的位置的最终状态，挖空也比。最终状态里空气家族合并成 `AIR`：
    `ProtoChunk.getBlockState` 对全空气的 section 直接返回 `air`，读不出 `cave_air`。
  独立布局用例传入固定高度。另在 `structure-pipeline` 中从种子 42 算起，核对恶地矿井
  （-197, -175）的 141 个结构件和林地府邸（-6380, -6052）的 578 个结构件，包括包围盒高度。
  jigsaw 与其余旧式结构的结构件
  布局和放置后来都已接进 Director：`structure_starts` 从盘上 `structures` 标签恢复或按
  `createStructures` 纯函数重算，`feature` 阶段按引用反查起点、逐个 decoration step 先放
  结构件再放地物，读盘续生成也把 `structures` 标签装回交付盒子（`resume_replay`）。
  Beardifier 见下面单独一条。
- jigsaw 结构件生成（分支 `cb-wg-jigsaw`）：`mc-bamboo-worldgen::structure::jigsaw` 把
  `JigsawStructure.findGenerationPoint` + `JigsawPlacement.addPieces` 整条递归移植成纯函数，
  照官方 26.3 的取数顺序翻译：`HeightProvider.sample`（`constant` / `uniform`）、
  `Rotation.getRandom` / `getShuffled`、`StructureTemplateManager.getOrCreate`（模板按 id
  缓存）、`StructurePlaceSettings.getRandomPalette`（多 palette 模板按**世界位置**的
  `Mth.getSeed` 选，不消耗世界随机源）、`Palette.jigsaws()` 的 `(y, x, z)` 顺序 +
  `Util.shuffle` + 稳定按 `selectionPriority` 降序、`PoolAliasLookup.create`（`direct` /
  `random` / `random_group` 共用一条 `RandomSource.create(seed).forkPositional().at(pos)`）、
  `StructureTemplatePool.getRandomTemplate` / `getShuffledTemplates` / `getMaxSize`、
  `Rotation.getShuffled`、`canAttach`、`Shapes` 的 `join` / `joinIsNotEmpty` /
  `joinUnoptimized`（`AABB.deflate(0.25)`，用乘 4 整数精确表示）、
  `SequencedPriorityIterator`、`project_start_to_heightmap` / `getFirstFreeHeight`、
  `isStartTooCloseToWorldHeightLimits` 与 `doExpansionHack`。五种 pool element
  （`single` / `legacy_single` / `list` / `feature` / `empty`）都支持。
  对拍 `cargo run -p mc-bamboo-vanilla -- jigsaw <java> [templates|jigsaws|pieces|pools|save|shapes]`
  用官方 `StructureTemplateManager`（真实数据包）与 `Structure.GenerationContext`：
  `pieces` 覆盖村庄 5 种、掠夺者前哨站、古城、试炼密室、古迹废墟和 26.3 新增的全部
  18 种 `abandoned_camp`，3 种子 × 4 区块 × 27 结构 = 324 个查询、4033 个结构件的
  类型 / 模板名 / 位置 / 旋转 / 包围盒 / `groundLevelDelta` / `getGenDepth` /
  `liquidSettings` / **每个 junction 的全部字段**，以及 Q 行的 `isValidBiome(stub)`
  （`findValidGenerationPoint` 的最后一道门，14/324 为 true，真假两支都比到）逐项
  0 不一致；`pools` 把 245 个 `template_pool` 每一个都当起始 pool 直接调官方
  `addPieces`（2 种子 × 2 区块 = 980 查询、8976 结构件 0 不一致），把
  `feature_pool_element`（639 件）和 `list_pool_element`（15 件）当父件的递归路径真的比到；
  `save` 用真实结构件跑官方 `PoolElementStructurePiece.createTag`，逐 Children 条目比完整
  规范 NBT（`PosX`/`PosY`/`PosZ`、`ground_level_delta`、`pool_element`、`rotation`、
  `junctions`、非默认才写的 `liquid_settings`），108 查询、1216 个件标签 0 不一致；
  `load` 把每个结构件 `createTag` 后用官方 `StructurePieceType.load` 读回，与 Rust 的
  `Piece::from_save_tag` 逐项比位置 / 旋转 / **重算的包围盒** / `groundLevelDelta` /
  junction 数 / 液体设置，108 查询、1216 个结构件往返 0 不一致；
  `processors` 用官方 `StructureProcessorType.DIRECT_CODEC` 整表编码 40 个 `processor_list`
  （52 个 processor），逐键 0 不一致——这一条覆盖 26.3 的四种 processor（`block_rot` /
  `rule` / `protected_blocks` / `capped`）、五种 `RuleTest`、`axis_aligned_linear_pos` 和
  `append_loot`；
  `apply` 在假世界上用官方 `StructureTemplate.processBlockInfos` 跑 40 个列表
  （200 查询 / 941 个存活方块，其中 80 条带 `chunkBB`）与 `structure::processor_apply`
  逐块 0 不一致，覆盖了 `processOnlyInCurrentChunk` 的两支；
  `capped` 复刻 `CappedProcessor.finalizeProcessing` 的随机源派生
  （`createThreadLocalInstance(seed).forkPositional().at(piece)`）、`Util.toShuffledList`
  的洗牌序列与 `limit.sample`，75 查询 0 不一致；
  `cappedfull` 用 `Unsafe.allocateInstance` 造出 `getSeed()` 返回真实种子的
  `ServerLevel`（链路 `server.worldGenSettings.options.seed`，三层 final 字段反射写入），
  于是**完整的 `finalizeProcessing`** 会真的执行限额替换：24 查询 / 192 方块 0 不一致
  （砾石被 `capped` 规则换成可疑的沙砾，实际替换 72 次，说明限额真的生效）；
  `placepiece` 把**整条模板放置链路**（按世界位置选 palette → 位置变换含 mirror 与
  rotation → processor 链 → 带 nbt 的方块先写 `BARRIER` → `chunkBB` 过滤 → 状态
  mirror/rotate）与官方 `StructureTemplate.placeInWorld` 逐写入比：900 查询
  （8 个单 palette 模板 × 全部 12 种 mirror/rotation 组合）、610992 次写入 0 不一致；
  `jigsaws` 对 1511 个模板 × 4 种旋转 × 4 个位置 = 24176 个查询、
  68352 个拼图方块的位置 / front / top / name / target / pool / joint / 两个优先级逐项
  0 不一致；`templates` 1511 个模板的尺寸 / 方块数 / 拼图方块数 0 不一致；`shapes`
  120 个场景 + 4 个 deflate case 0 不一致。故意改坏各自被抓到并失败，还原回 0：
  别名随机源位置 +1、拼图方块 orientation 写死 `north_up`、junction 的 `sourceGroundY` +1、
  palette 选择、`isValidBiome` 取反（26/324）、expansion hack 的 `expandTo + 1` 改 `+2`
  （82/980）、`rotation` 写成 `CODEC` 的 `none`（对拍立刻报差异）、`BlockState` 的
  `id` 写成 `Name`（5/40）、把内联 `processors` 的 `{processors: [...]}` 外壳去掉
  （`save` 模式报 789/108）。
  这批对拍当时是纯函数 + oracle；现在 `structure_starts` 已由 Director 流水线里的纯函数
  重算驱动（`structure-pipeline` 逐项比官方 `createStructures` / `createReferences`），
  jigsaw 结构件随 `feature` 阶段的结构分支写进游戏。`Piece` 带结构件列表
  （元素、位置、旋转、包围盒、`groundLevelDelta`、junctions、
  `liquid_settings`），方块写入（`placeInChunk` / `postProcess` / processors / 拼图替换 /
  方块实体）属放置那一步，`Piece::to_full_save_piece` 给出 `pool_element` / `rotation` /
  `junctions` / `liquid_settings` 全部子类字段的存档标签，`processor_list` 的 40 个条目也已
  按官方 codec 解析成类型化的 `structure::processor::Processor` 并逐键对拍过编码；
  除了 `processor_list` 里的四种（`block_rot` / `rule` / `protected_blocks` / `capped`），
  放置阶段硬编码的三种（`block_ignore` / `jigsaw_replacement` / `gravity`）也已移植。
  `TemplatePools` 在解析时就把每个 pool 的 `maxSize` 一次算好（官方懒算，结果相同），
  因此它是 `Sync + Send`，可以放进 `Arc` 供多线程区块生成共享。
  `start_height` 只支持 `constant`（absolute）与 `uniform`——26.3 主世界全部 28 个 jigsaw
  结构只用这两种，其余 provider 标 unsupported；下界堡垒遗迹的生成见「下界和末地的结构、生成期实体与刷怪」。
  `liquid_settings` 已随 `Piece` 带到放置阶段（`SinglePoolElement` 用
  `overrideLiquidSettings.orElse(liquidSettings)`），结构件生成本身不读它。
  `Shapes` 按 0.25 的倍数用整数精确复刻，若将来有非 0.25 倍的 AABB 进来（目前没有）
  会失去精度。
  对拍 `cargo run -p mc-bamboo-vanilla -- jigsaw <java> [templates|jigsaws|pieces|shapes]`
  用官方 `StructureTemplateManager`（真实数据包）与 `Structure.GenerationContext`：
  `pieces` 覆盖村庄 5 种、掠夺者前哨站、古城、试炼密室、古迹废墟和 26.3 新增的全部
  18 种 `abandoned_camp`，6 种子 × 6 区块 × 27 结构 = 972 个查询、12467 个结构件的
  类型 / 模板名 / 位置 / 旋转 / 包围盒 / `groundLevelDelta` / **每个 junction 的全部字段**
  逐项 0 不一致；`jigsaws` 对 1511 个模板 × 4 种旋转 × 4 个位置 = 24176 个查询、
  68352 个拼图方块的位置 / front / top / name / target / pool / joint / 两个优先级逐项
  0 不一致；`templates` 1511 个模板的尺寸 / 方块数 / 拼图方块数 0 不一致；`shapes`
  120 个场景 + 4 个 deflate case 0 不一致。四处故意改坏（别名随机源位置 +1、拼图方块
  orientation 写死 `north_up`、junction 的 `sourceGroundY` +1、`pieces` 的 palette 选择）
  各自被抓到并失败，还原回 0。
  这一条是早期记录：上面那批 324 查询的对拍已经补上 `save` / `load` / `processors` /
  `apply` / `placepiece` 等子命令，`Piece::to_full_save_piece` 也给出 `pool_element` /
  `rotation` / `junctions` / `liquid_settings` 全部子类字段；结构件生成和放置都已接进
  Director 流水线（见上面「结构生成」一条）。`Piece` 只带结构件列表（元素、位置、旋转、
  包围盒、`groundLevelDelta`、junctions），方块写入（`placeInChunk` / `postProcess` /
  processors / 拼图替换 / 方块实体）属放置那一步。
  `start_height` 只支持 `constant`（absolute）与 `uniform`——26.3 主世界全部 28 个 jigsaw
  结构只用这两种，其余 provider 标 unsupported；下界堡垒遗迹的生成见「下界和末地的结构、生成期实体与刷怪」。
  `liquid_settings` 只解析不参与结构件生成（官方也要到放置阶段才用）。`Shapes` 按 0.25
  的倍数用整数精确复刻，若将来有非 0.25 倍的 AABB 进来（目前没有）会失去精度。
- 地物阶段按 `ChunkGenerator.applyBiomeDecoration` 使用邻居快照放置地物。早期逐方块对拍
  0 不一致的有 step 6 的矿石、step 9 的植被子集，以及水下植被与 `vegetation_patch`
  （详见 `docs/worldgen-features-plan.md` 5.1）。各类型后续的对拍记录见[地物端到端覆盖](docs/worldgen-e2e-coverage.md)。
  已移植并接入：`simple_block` 的内联 bare-state 与 `weighted` /
  `randomized_int` / `random_block` typed provider、holder 字符串引用（本轮补导出
  `block_state_provider` 注册表）、一批继承 `VegetationBlock` 的存活判定（含
  `LeafLitterBlock` 的 `isFaceSturdy(UP)`）、双高植物 `DoublePlantBlock.placeAt`、
  `would_survive` / `has_sturdy_face` / `matching_fluids` 谓词、组合类
  （`random_selector` / `weighted_random_selector` / `simple_random_selector` /
  `random_boolean_selector` / `sequence`，递归 `PlacedFeature.place`）、`block_column`
  （仙人掌 / 甘蔗 / 海带 / 洞穴藤蔓）、
  `vines`、`bamboo`、`multiface_growth`（发光地衣 / 幽匿脉络）、`vegetation_patch`
  （苔藓 / 苍白苔藓），以及 `environment_scan` / `surface_relative_threshold_filter` /
  `noise_based_count` / `random_chance` 修饰器和 `clamped` / `clamped_normal` /
  `weighted_list` IntProvider。蘑菇的亮度判据（`FEATURES` 阶段 `getRawBrightness` 恒为 15，
  只剩 `overrides_mushroom_light_requirement` 标签生效）、睡莲、孢子花、海泡菜、海草、
  地毯的 `canSurvive` 也都已移植。
  非植被那一批（`block_blob` / `geode` / `iceberg` / `lake` / `monster_room` /
  `spring_feature` / `disk` / `underwater_magma` / `large_dripstone` / `speleothem` /
  `speleothem_cluster` / `spike` / `blue_ice` / `freeze_top_layer`）由
  `cb-wg-feat-a` 与 `cb-wg-caves` 移植，逐方块对拍 0 不一致。
  藓类 patch 用 `JavaPosSet` 遍历地表位置；桶扩容和树化后的顺序都会影响各格分到的植被随机数，二者都已实现。
  `waterlogged_vegetation_patch`（`clay_pool_with_dripleaves`）已接到
  `lush_caves_clay` 上并逐方块对拍，改坏 `is_exposed` 会报 160 处；
  `noise_threshold_count`、`count_on_every_layer` 和 `cuboid` 放置修饰器也已实现。
  树（`tree` 全部变种、`fallen_tree`、巨型蘑菇）已由 `cb-wg-trees` 合入 main；
  `projected_random_patchy_square` 在 26.3 导出数据里没有条目。
  组合地物的 `sequence`、`overlay` 和几种随机选择器已有逐方块对拍。
  此前 terrain 含水层在个别邻居区块（seed -1、chunk (52,-26)、
  y=-54）与官方 3 格不一致，现已修复：补上官方 `Aquifer.NoiseBasedAquifer.computeSubstance`
  在「最近格子给的是水、正下方全局流体是岩浆」时跳过压力计算直接返回水的短路，并
  对齐 `shouldScheduleFluidUpdate` 的 similarity 门槛。该短路只影响岩浆层上边界 y=-54，
  只在连续的洞穴含水层区域里出现，稀疏的随机区块扫描碰不到，所以加了以指定区块为中心的
  连续网格扫描模式（`chunkgen --chunk X Z --scan N`）和单区块回归测试验证；
  多种子、多 salt、含负坐标与远坐标的地形阶段扫描已逐方块对拍 0 不一致。
- 树（`mc-bamboo-worldgen::feature::tree`）：`tree`、`fallen_tree`、`huge_brown_mushroom`、
  `huge_red_mushroom` 已照官方移植并在游戏里放置。十种树干放置器、十二种树叶放置器、
  红树根放置器、十种装饰器（树干藤蔓、树叶藤蔓、可可、蜂巢、灰化土、树叶附着物、原木
  附着物、地面落叶、层架蘑菇、嘎枝之心）都有。官方用 `HashSet<BlockPos>` 记树干和树叶，
  `updateLeaves` 和装饰器的结果取决于它的迭代顺序，所以 `tree/java_set.rs` 照
  `java.util.HashMap` 的规则重放这个顺序。放完之后的 `updateShapeAtEdge` 通过
  `feature/shape_update.rs` 直接调用 `mc-bamboo-blocks` 里方块自己的 `updateShape`。
  对拍：`chunkgen --through features` 放开全部 26 组含树的 placed feature，随机 156 个
  中心区块 0 不一致；红树林沼泽、斑驳森林、黑森林、蘑菇岛各取 3×3 的定点区块
  （共 72 个中心）0 不一致；把树叶 `distance`、红树根、白杨横向原木各故意改坏一处都会
  报不一致。苍白橡树的 `pale_moss`（含递归 `pale_moss_patch`）也已移植；种子 0
  的苍郁花园定点 9 个中心、7,962,624 方块 0 不一致。树上蜂巢会写入生成的蜜蜂和各自的入巢时间。上述树木对拍比较方块，
  不比较蜂巢住客；树木另用一份集合实现，`HashSet` 的一个桶超过 8 个元素时 Java 会把它变成
  红黑树，这种情况没有复现，只置标记并继续按链表顺序遍历（树的坐标聚在一起，哈希几乎不冲突）。
- Beardifier / 结构对地形密度的影响（分支 `cb-wg-beard`）：`mc-bamboo-worldgen::beardifier`
  逐行移植官方 `net.minecraft.world.level.levelgen.Beardifier`：五种 `TerrainAdjustment`
  （`none` / `bury` / `beard_thin` / `beard_box` / `encapsulate`）、`BEARD_KERNEL`（24³
  个 `e^(-dist²/16)`，构造期算好）、`getBeardContribution` / `getBuryContribution`
  （含 `Mth.fastInvSqrt`）、`sampleValueUnchecked`（`compute`）和 `sampleVolume`（`fillArray`
  的 z→x→y 成批求值），以及 `forStructuresInChunk` 的结构件 / jigsaw 连接点收集。
  `finalDensity` 里的 `beardifier` 标记节点现在像官方 `ContextBoundSampler` 一样在求值时
  从 `SamplerContext` 取本区块 Beardifier；`Generator::terrain_with_beardifier` 把它注进去，
  `first_occupied_height` / `iterateNoiseColumn` 始终固定走 `EMPTY` 那支，结构为空时
  `finalDensity` 逐位不变（`chunkgen --through carvers` 仍 0 不一致）。输入类型
  `StructureStartInput` / `PieceInput` / `Rigid` / `Junction` 设计成能直接接收
  `structure_starts` 产出的结构件，留给合并时接上。对拍
  `cargo run -p mc-bamboo-vanilla -- beard <java>`：Java 侧用官方 Beardifier 的
  `@VisibleForTesting` 构造器从导出的盒 + 调整类型 + 连接点造真实 Beardifier，连进
  `NoiseChunk` 跑 `doFill` / `buildSurface` / `generateCarvers`；Rust 侧从同一份输入重建
  Beardifier，逐位比较 `BEARD_KERNEL` 原始位模式、整块 `sampleValue` / `sampleVolume`、
  `affectedBox`，以及 NOISE / SURFACE / CARVERS 三个阶段的方块。12 用例（含空、五种
  adjustment、junction、跨区块 / 贴顶贴底边界）共 5,912,076 个比较 0 不一致；
  `--break-self-test` 故意改坏一个 `groundLevelDelta` 报 32 处不一致并失败。
  独立密度用例用代表性包围盒覆盖全部 `TerrainAdjustment`。另在 `structure-pipeline` 中用真实起点和引用，
  让官方 `Beardifier.forStructuresInChunk` 从 `StructureManager` 收集结构件和连接点，再逐格比较
  `sampleValue` 的原始位模式及 CARVERS 方块。32 个区块中共比 3145728 个样本，114904 个非零，
  0 不一致，包含村庄起点和相邻区块。把采样位置上移一格会报错。
  `structure-pipeline --only beardifier` 用官方 `StructureManager` 生成真实引用，直接比较
  `forStructuresInChunk` 收集的有序结构件、连接点和影响范围。16 个区块共 333 个刚性结构件、
  713 个连接点、3 个空结果，96 项比较 0 差异，故意改动一个地面偏移量检出 1 处。
  重叠结构的类型遍历顺序受官方哈希表影响，对拍按官方记录的类型顺序重放，保留组内顺序和重复项。
- 地物（非植被，分支 `cb-wg-feat-a`）：`block_blob`（森林岩石）、`disk`、
  `spring_feature`、`underwater_magma`、`iceberg`（含 `blue_ice` 变体）、`geode`
  （紫水晶晶洞）、`lake`（岩浆湖）、`large_dripstone`（大型滴水石柱）、`blue_ice`
  （冻洋蓝冰）、`spike`（冰刺）、`monster_room`（地牢）、`speleothem_cluster`
  （滴水石簇 / 硫磺尖簇）、`freeze_top_layer`（顶层结冰与积雪）已按官方 26.3 移植并
  逐方块对拍 0 不一致；`chunkgen` 的 `--ore-only` 已泛化成 `--feature-types ID,ID`
  诊断白名单（条目可以是 Feature 类型 ID 或 placed feature 注册名），过滤不动
  `features_per_step` 的全局 index。化石和沙漠井也已接入。`geode` 的
  `rarity_filter` 是 1/24、`large_dripstone` 只在稀疏的 `dripstone_caves` 群系里出现、
  `blue_ice` 只在冻洋且要求相邻浮冰、`spike` 只在 `ice_spikes` 类群系、
  `speleothem_cluster` 只在滴水石洞穴里且要原点位于空腔、`freeze_top_layer` 只在
  冷群系（温度 < 0.15）真的结冰下雪，这些都要先扫出真实生成点再 `--chunk X Z --scan N`
  复核（仓库里有三个 `#[ignore]` 探针）；`lake` 的主世界两个变体都是岩浆湖，官方
  「水做的湖表面结冰」分支（`Biome.shouldFreeze`）因此不会进入，Rust 侧对非水流体
  同样跳过。
  这些类型的实际生成路径都已逐方块对拍到（`large_dripstone` 在滴水石洞穴里找到
  4 个真的长柱的区块，`--chunk -53 -206` / `-50 -200` / `-52 -204` / `-49 -199`；
  `freeze_top_layer` 在 `--chunk 255 -109` / `260 -106` / `268 -300` / `242 -104`
  四个冷群系区块上各 0 不一致）。
  沙漠井用 `overlay` 组合模板地物，化石也要读取结构模板。官方夹具会提供模板管理器；沙漠井、化石和地牢的定点用例同时核对方块与方块实体，覆盖位置和种子见[地物端到端覆盖](docs/worldgen-e2e-coverage.md)。
  **`freeze_top_layer` 的已知前提**：features 阶段没有生成期光照，官方
  `Biome.shouldFreeze` / `shouldSnow` 里的 `getBrightness(BLOCK) < 10` 恒成立；
  Rust 侧不查亮度，`ChunkgenOracle` 的代理把方块光返回 0、天空光返回 15。
- 红石的已知差异：发射器射箭、药水箭和光灵箭时生成真的箭实体，事件是 1002；烟花火箭也生成真的烟花实体，事件是 1004；雪球、蛋（含蓝蛋、棕蛋）、喷溅药水、滞留药水和附魔之瓶照 `ProjectileDispenseBehavior` 生成真的投掷物（药水和附魔之瓶的散布 ×0.5、力度 ×1.25），事件 1002；火焰弹先用世界随机源取三个 `triangle` 定构造方向，在发射器外一格生成小火球，力度 1、散布 6.6666665，事件 1018；风弹同样取那三个数、生成真的风弹，事件 1051（`mob-oracle --only thrown_dispense`：七例逐位比弹射物、剩余物品和世界随机源）。方块 oracle 不再因为这些弹射物事件排除整题。默认抛出和余料都生成真的物品实体。发射器会按铁轨位置生成矿车。船可放置时生成船实体，无法放置时走默认抛出。刷怪蛋按 `entity_data` 指定的类型生成（盔甲架这类不是 `Mob` 的实体不跑 `finalizeSpawn`、不叫），类型没建模时物品留着；盔甲架物品同样真的生成实体并逐项比较。TNT 物品在 `tnt_explodes` 为真时生成点燃的 TNT 并播放 `entity.tnt.primed`，数量减一；规则为假时物品留着、发 1001，不取朝向。打火石点着 TNT 方块时走 `TntBlock.prime` 再 `removeBlock` 再扣耐久。这些题比较方块、声音、容器和 `level.random`。点燃的 TNT 实体本身不进比较，方块 oracle 也不 tick 它。发射器打出刷怪蛋或弹射物仍比较方块结果。鱼桶倒水后会生成鱼，但方块 oracle 的假世界不 tick 实体，生物自己的环境音不进比较。倒成功后仍取官方 `EntityType.create` 的一次 `nextFloat`，以及 `Mob.finalizeSpawn` 的 `triangle` 和一次 `nextFloat`。美西螈在 `BUCKET` 原因下 `finalizeSpawn` 直接返回，只取朝向那一次。热带鱼再按 `nextFloat() < 0.9` 取常见变种或随机花纹。硫磺立方桶生成硫磺方块怪，不放流体。剪刀收满蜜的蜂巢按 `minecraft:harvest/beehive` 掉 3 个蜜脾，战利品表走自己的 `random_sequence`，不碰 `level.random`；`Block.popResource` 为这一组取 3 次位置偏移，生成物品实体。桶倒进可替换方块时，官方 `destroyBlock` 会先在方块还在时按 `getDrops` 一组一组 `popResource`，再换成流体方块；方块 oracle 把那些表换成空表，两边都不取数，也不生成物品。树苗、杜鹃、蘑菇、菌（长成种下型巨型菌）、草方块、苔藓块和菌岩当场放地物，照常比较，还逐位比较 `level.random` 最后的种子。默认抛出和塞不回发射器的余料都生成物品实体。速度按官方 `spawnItem`：先取一个 `nextDouble` 算 `pow`，X、Z 的均值是朝向步长乘 `pow`，Y 是 0.2，再取三个 `triangle` 的六个 double；这套随机数只取一次。打火石和剪刀的耐久走通用 `hurtAndBreak`，耐久附魔用 `level.random`。玩家没有身体和鞍这两格。骷髅头、僵尸头、苦力怕头、龙首和猪灵头不放方块，只试着穿到前方的人身上。合成器按官方逻辑合成并吐出产物，朝空气吐出的东西按 `DefaultDispenseItemBehavior.spawnItem` 生成真的物品实体（精度 6），合成成功会检查附近玩家的 `crafter_recipe_crafted` 进度；产物照 `onCraftedBySystem` 跑地图后处理（扩图配方吐出的是放大一级的新地图）。方块 oracle 给合成器加了固定场景的题，合成成功的题逐项比较方块状态、容器内容、等级事件和世界随机源最后的种子；合成器到期时如果官方没有合成成功，只发失败事件 1050，这一声照常比较。漏斗把同一件物品搬进搬出不算合成。投掷器朝空气抛出的物品生成物品实体；方块夹具只比压力板等方块没有实体时到期的复查。实体触发另有 `pressure_plate_` 六题、`minecart_detector`、`inside_tripwire`、`inside_tripwire_disarmed`、`sculk_sensor_step_on_` 和雷击场景。有天空光的维度里，阳光探测器每逢游戏时间整 20 刻重算，右键切换时立即重算。`daylightMachine` 四题逐刻检查探测器、红石线和灯，跑到第 25 刻。默认正午，另有 `--clock-ticks 18000` 的夜晚批。唱片机放进唱片后立刻算在放（`ownSignal` 为 15）；游戏里照 `JukeboxSongPlayer.tick` 计时：每 20 刻发 `JUKEBOX_PLAY` 和一枚音符粒子（世界随机源 `nextInt(4)`），放够 `lengthInTicks + 20` 刻就 `stop`（`JUKEBOX_STOP_PLAY`、1011、信号回 0，唱片留在里面），存盘只在放时写 `ticks_since_song_started`，读盘照 `setSongWithoutPlaying` 接着放；方块夹具不登记唱片机的 ticker，`player_event_use_on_jukebox_finish` 用玩家放入唱片 11，逐刻比较播放计时、音乐事件、世界随机源和红石灯直到播完熄灯。方块夹具遇到宝库声音或状态事件 3015–3017 时跳过该题，`vault_full`、`vault_offhand` 和 `vault_creative` 分别跟踪 241 刻。
- 活塞在动画推进前按移动面的扫过范围推动掉落物、生物、下落方块和点燃的 TNT。同刻同轴的净推动量最多 0.51 格。
  粘液块沿推动方向设置速度，水平移动的蜂蜜块带动站在上面的实体，源活塞缩回时把陷入底座的实体向外移。
  潜影盒只在开盖时推动。玩家当场移动并更新空间索引，活塞沿途的压力板和绊线立即响应；被推玩家自行预测，旁观玩家收到插值位置包。
  船和牛乘客、牛被推向仙人掌、潜影贝被盒盖推动后瞬移都有逐刻对拍。玩家侧由 `mob-oracle --only player_event_piston` 逐刻对拍（位置原始位、所在维度和游戏事件）：
  官方的玩家假世界可以让方块活起来（`liveBlocks`：照真区块写方块、登记方块实体 ticker，每刻按 `ServerLevel.tick`
  的次序跑计划刻、方块事件和方块实体），也可以再挂一个下界假世界（自己的 `PortalForcer` 和真 POI 管理器，玩家经
  传送门换过去）；Bamboo 一侧用带下界模板的世界。场景有活塞推开站在前面的玩家、推坐着人的船、把玩家推进下界传送门
  一直比到换到下界之后 17 刻、朝上的活塞把站在顶上的玩家顶起来、粘性活塞推拉蜂蜜块带着上面的玩家来回、右键音符盒 / 敲钟 / 开关末影箱（方块事件
  队列放音、摇铃、开盖人数，逐刻比游戏事件和带随机音高的声音）、走进或被推进末地传送门落到
  现建的末地平台（官方再挂一个空的末地假世界，没有龙战，Bamboo 一侧也拿掉龙战；走进去的场景共 16 刻，
  包括落地后停止发移动包时的脚步。玩家以朝西的绝对偏航落地，保留俯仰，把刚上报的位移按朝向转过去，落地当刻结算第一步）。蜂蜜那题发现
  被推的玩家不攒步距：官方 `Entity.move` 在服务端对任何移动方式都走 `applyMovementEmissionAndPlaySound`，被拉回
  时出一次 `STEP`，已补上（脚步声发给别的玩家，事件在 `applyEffectsFromBlocks` 之前）。对拍发现玩家的 `handlePortal` 原先放在实体阶段，比官方（`ServerPlayer.doTick` →
  `Entity.baseTick`，连接阶段、方块实体之后）早一段，被活塞推进门的玩家晚一刻换维度，已挪到玩家段开头。
  同一段内按最近一次入段的顺序推动，先到的目标离段再返回后排到另一个目标之后。
  `entity-oracle java --include-piston-reentry` 检查这个顺序，同时比较查询次序和两个展示框的移除包。
  移动中的活塞按方块实体算出的形状挡住实体；
  实体在方块内的形状默认整格，潜影盒盖、细雪（皮革靴 / 潜行）和脚手架按实体状态取形状，
  精确和并行两条驱动都读同一份（官方 `entity-oracle` / `move-oracle` 有对应场景）。
  伸出和收回的音效按官方 `PistonBaseBlock.triggerEvent` 发出。
  `moveBlocks` 里的破坏事件 2001 官方包在 `level.isClientSide()` 里，服务端不发，客户端处理方块事件时自己放。
  移动中的方块不发方块实体数据，客户端靠方块事件播放动画。
- 下落方块放不回去、掉出世界、或者下落超过 600 刻时，`dropItem` 且游戏规则 `entity_drops` 为真才按官方
  `spawnAtLocation(ServerLevel, ItemLike)` 生成方块对应的物品；规则关掉时方块直接消失，不放回也不掉落。
  落地失败的两条路径先 `discard` 再 `callOnBrokenAfterFall`，超时和掉出世界那一条不调用它。
  物品实体按自己的随机源取朝向和初速度，拾取延迟 10；`entity-oracle` 逐刻比较它的位置、速度、物品和随机数。
  `time > 100 && 出界 || time > 600` 是官方的超时条件，`/gamerule entity_drops false` 能挡住这三个分支。
  砸到实体的伤害和落地恢复 `TileEntityData` 见上面「下落方块和点燃的 TNT」。下落方块和经验球能经末地折跃门传送，也能经下界或末地传送门换维度。下落方块在移动后、落地前检查传送。
  成功换维度时，目标维度收到传送瞬间的副本。只要起点或终点是末地，已解除跟踪的原身仍在当刻处理原处的落地或掉落。主世界和下界之间往返时原身不再落地。
  砸到戴着东西的头：先用乘 0.75 之前的量扣头盔耐久（`Player.hurtHelmet`，冷却挡下的一击也扣），再乘 0.75，
  盔甲那一份和别的受伤一样按 `hurtArmor` 扣；
  普通落地放置成功时，原跟踪者依次收到 `block_update`、`add_transient_block` 和 `remove_entities`。
  前两个包取放置后、落地回调前的方块状态。铁砧落地或摔碎的事件在移除之后，刻末照常广播方块变化。
  合并方块实体数据在实体阶段之后的效果里做，同一刻排在后面的实体看到的还是合并前的方块实体。
  铁砧落地发 1031，摔碎发 1029；滴水石摔碎发 1045，硫磺尖刺发 1052；刷子方块摔碎在碰撞盒中心发 2001。
  点燃的 TNT 播放 `entity.tnt.primed` 并生成实体。它会受水流推动，能通过末地折跃门、下界和末地传送门。传送过的 TNT 爆炸时忽略下界传送门，这一标志不存盘。爆炸会打到地上的物品，
  也按官方 `hurtEntities` 伤害生物和玩家（伤害类型 `explosion`，生物按爆炸击退抗性被推开，玩家那份击退
  向量放进 `ClientboundExplodePacket`），并照 `ServerLevel.explode` 把爆炸包发给 64 格内的玩家；
  包里的爆炸声和粒子走这个包，不在 `playSound`。爆炸中心是 `PrimedTnt` 的 `getY(0.0625)`
  （实体高 0.98，抬升 0.06125），强度 4。伤害来源没有 owner 时是 `explosion`（`direct` 指 TNT、
  `causing` 为空），玩家用打火石 / 火焰弹点着时是 `player_explosion`（`direct` 指 TNT、`causing`
  指点它的玩家）。对拍：`mob-oracle --only tnt_blast` 三个难度逐刻比 TNT 从 y=70 落到基岩地面的
  位置、引信（80→0）、爆炸那刻牛的血量和击退速度、玩家包里的击退向量和方块数，0 不一致；
  `--break-self-test explode_tnt_hurt`（不调 `hurtEntities`）和 `explode_tnt_center`（丢 0.0625 抬升）
  两处都报不一致。被 TNT 直接炸死的玩家，死亡消息照官方带上第二个来源实体
  （`entity.minecraft.tnt` + `show_entity`）；点着它的玩家按 `player_explosion` 出现在消息里。
  `show_entity` 使用 TNT 实体的 UUID。死亡消息有单测，爆炸对拍里不比较这项，
  场景里玩家站得够远不会死。
  TNT 爆炸在换成空气之前按 `getDrops` 收集掉落，整圈方块处理完再 `popResource`；`tntExplosionDropDecay` 默认是假，
  所以不传爆炸半径，`explosion_decay` 不取数。TNT 自己的 `dropFromExplosion` 是假，不掉 TNT 物品。
  容器被炸开时，`dropContents` 仍在这一圈里、在后面 TNT 的引信之前取 `level.random`。掉落之前照官方
  `onExplosionHit` 调 `spawnAfterBreak(level, pos, 空手, 间接来源是玩家)`：玩家点的 TNT 才给矿石、幽匿方块和刷怪笼的经验，
  虫蚀方块不论来源都生成蠹虫。掉落物上的战利品组件按统一的
  `JSON → NBT → 组件补丁` 转换写回，解不开的那一项记一条警告后丢掉。方块掉落求值时把方块实体
  的 `collectComponents` 结果作为 `BLOCK_ENTITY` 参数传给 `copy_components`，所以装了东西、改过名的潜影盒
  （以及带图案的旗帜、带纹样的陶罐）炸开后掉出来的物品仍带着那些组件；创造模式挖非空潜影盒按官方
  `playerWillDestroy` 直接掉出带内容的盒子，空盒子不掉。
  游戏规则 `tnt_explodes` 为假时不点燃、不爆炸，也不取朝向和短引信的随机数。默认是真。非玩家实体的 ID 从 16777216 起，不和玩家共用计数器。
  未氧化的铜傀儡雕像被斧头点中时方块消失、播放 `entity.copper_golem.spawn` 并在方块中心生成一只铜傀儡（朝向取雕像 `FACING`）。
- 岩浆的流速、扩散距离和每格高度差按所在维度的 `fast_lava` 决定。源头转换读 `water_source_conversion`（默认真）和 `lava_source_conversion`（默认假）。岩浆会点燃旁边的方块，岩浆变高时官方随机地慢四倍，
  Bamboo 用同一个随机源。鱼桶现在会生成鱼，但方块 oracle 的假世界不 tick 实体，鱼的 `playAmbientSound` 不进比较；倒出声仍按这种桶自己的 `emptySound` 播放。
  比较时从官方声音列表里去掉这只桶生成的生物自己的声音：`MobBucketItem.spawn` 只调用一次
  `playAmbientSound`，经 `Entity.playSound` 发出，不跳过玩家，注册表名以 `minecraft:entity.<这种生物>.` 开头
  （生物是生成器导出的 `MobBucketItem.type`）。桶自己的那一声会跳过玩家，留下来照比。
  方块发出的 `entity.generic.extinguish_fire`、`entity.tnt.primed` 和 `entity.copper_golem.spawn` 路径对不上，也留下来。
  方块变化、计划刻和这些声音照常比较。
- 生物桶生成时的环境音不在方块对拍范围内；桶的倾倒声仍参与比较。箭等已接入方块命中回调的投射物击中紫水晶会播放音效。漏斗本身没有音效。
  `sound_entity` 按播放时的坐标和听距选收件人，声音跟随实体。剪毛、跳跃、进食、旋风人弹回投射物等调用见[实体声音清单](docs/entity-sounds.md)。
  音效包里没显式给出的种子，官方来自 `Level.soundSeedGenerator`（由世界种子初始化）。Bamboo 用单独的 `LevelRandom`，
  种子是启动时的纳秒数，和官方的 `threadSafeRandom` 不是同一个序列。这是有记录的随机差异，只影响客户端挑同一音效的哪个变体。
- 用桶和炼药锅互动时，创造模式按 `ItemUtils.createFilledResult` 补一个空桶或满桶（物品栏里还没有同样的那一个时），
  并播放对应的桶声音。炼药锅上方是水时，岩浆桶和细雪桶照 `CauldronInteraction` 吃掉这次点击（`CONSUME`），不倒出、桶还在手里，也不补桶。
  炼药锅其余要看物品组件的条目已经接上：没有自定义效果的水瓶给空锅或没满的水锅加一层水，玩家拿回玻璃瓶；
  玻璃瓶从水锅里舀走一层，拿到 `potion_contents` 是水的药水；`cauldron_can_remove_dye` 里带 `dyed_color`
  的物品整堆洗掉颜色；带 `banner_patterns` 的旗帜去掉最后一层，一摞只洗一个；染色潜影盒换成不染色的，
  其余组件按 `ItemStack.transmuteCopy` 留在新物品上。创造模式按 `ItemUtils.createFilledResult`：
  不消耗手里那一个，水瓶和玻璃瓶在物品栏里已经有同样的结果时不再加一份，旗帜和潜影盒总是再给一份。
  洗染料不走这条，创造和生存都是整堆去掉颜色。倒水和舀水会放 `bottle_empty`、`bottle_fill` 和桶的声音。
  倒满桶记 `fill_cauldron`，舀桶、倒水瓶和舀水瓶记 `use_cauldron`，同时记物品使用次数。洗染料、旗帜、潜影盒分别记
  `clean_armor`、`clean_banner`、`clean_shulker_box`。对应操作会发 `fluid_place`、`fluid_pickup` 或 `block_change`。
  生存模式放不下时按 `Player.drop` 把剩下的掉在地上。创造模式放不进去的那一份按官方清掉，不掉在地上。
  `PREDICTED` 和 `SERVER_ONLY` 这里都只在服务端生成一个实体，客户端预测的那一份对不上。
- 容器在方块之间存取。漏斗会吸上方和身体碰到的物品实体。投掷器朝空气生成物品实体，
  发射器按红石一节的范围发射，容器内容随区块保存和恢复。破坏容器时槽里的物品会按 `dropContents` 掉在地上。
  漏斗和投掷器认箱子、木桶、潜影盒、漏斗、发射器、投掷器、堆肥桶、雕纹书架、唱片机、饰纹陶罐、合成器、
  熔炉、高炉、烟熏炉、酿造台和架子（`shelf`）。
  玩家从雕纹书架取出的书按 `Inventory.add` 进背包并同步槽位，同时播放取出的声音；生存模式放不下的按 `Player.drop` 丢掉，
  创造模式放不下的按官方清掉。官方掉落用物品实体自己的随机源，不碰 `level.random`。从唱片机弹出和破坏时都会生成唱片实体。
  工作台、合成器、切石机、锻造台、熔炉、高炉、烟熏炉、酿造台、织布机、砂轮、
  附魔台、铁砧和制图台会打开菜单。合成器的结果格只显示产物，菜单 oracle 会随机出
  禁用位和配方材料，把九格、结果格和 10 个数据槽一起比过。营火右键能烧的食物会放上去，不打开菜单。
  箱子、陷阱箱、铜箱子、木桶、末影箱和潜影盒的开合音效按官方 `ContainerOpenersCounter` 发出：
  左半个箱子不响也不取随机数，右半个偏到两箱中间，木桶先响再改 `open`，潜影盒在方块事件之后、人数跨过 0 或 1 时才响。
- 挖掘和放置读取物品组件：`tool` 组件决定挖掘速度和有没有掉落物；冒险模式靠主手的
  `can_break` 谓词决定能不能挖，靠 `can_place_on` 谓词决定点到的方块能不能放。谓词里的方块列表、
  方块标签和方块状态属性都按官方匹配，属性类型（整数、布尔、枚举）和枚举的声明顺序来自生成的数据。
  整数按 `Integer.parseInt` 解析，包括全角和阿拉伯-印度数字这些 `Character.digit` 认的十进制数字。
  带 NBT 的谓词在方块和属性匹配后读取这格方块实体的完整存档数据（含类型、坐标和实时物品），按子集比较。没有方块实体时，空复合标签也不匹配。
  书与笔保存和署名会解析并写回 `writable_book_content` 和 `written_book_content`。
  炼药锅读 `potion_contents`（没有自定义效果的水）、`dyed_color`（物品在 `cauldron_can_remove_dye` 里）
  和 `banner_patterns`（去掉最后一层）。染色潜影盒换成不染色的，补丁按 `transmuteCopy` 套到新物品上。
- 组件按官方原样发给所有人（`set_equipment`、容器槽位、区块包、`block_entity_data`、中键选取）。
  `lock`、`container_loot`、`map_decorations`、`debug_stick_state`、`recipes` 和文本组件都先按
  官方 `Codec` 解码再按它写回去：解不开的创造模式槽位断开连接，收下的重新编码和官方写出的字节一致。
  放置时，只有创造模式且有游戏管理员权限的玩家才能写入受限方块实体的自定义 NBT。锁的谓词按官方 `DataComponentPredicates`
  注册表的全部 15 种子谓词求值（附魔、药水、容器、烟花、书页、属性修饰、纹饰、唱片、村民种类等）：
  战利品表的物品条件、嵌套容器模板和 `LockCode` 共用一份求值器，用它们当锁的容器现在能正常判开。
  NBT 谓词的嵌套深度上限是 32，比官方的 512 严。`custom_data` 和 `intangible_projectile` 的官方 `Codec`
  接受任何复合标签，和我们的编解码一致。
- 只含瞬态组件（`creative_slot_lock`、`map_post_processing`、`additional_trade_cost`）的物品堆，
  官方 `ItemStack.CODEC` 会写出空的 `components`，再解一次瞬态就没了、这个字段也会被省掉，
  官方自己也往返不了。算哈希时瞬态组件没有存档 `Codec`，`HashedStack` 对不上，多发一次槽位同步。
  存档编解码不做 DataFixer 的版本升级，读到别的 `DataVersion` 直接失败，也不写 JSON 形式。
  SNBT 能解析和打印，`/tellraw`、`/title` 的文本组件和 `/particle` 的选项已经用上了它。
- 创造模式 Ctrl+中键保留物品组件和方块实体的运行数据。唱片机播放时带计时和唱片，停播后只带唱片。
  营火食物、熔炉和酿造台的物品用 `container` 组件，进度留在 `block_entity_data`。蜂箱的蜜蜂写在
  `bees` 组件里，花的位置留在方块实体数据里。放下时先合并类型匹配的自定义数据，再应用组件。
  命令方块、讲台、告示牌、悬挂告示牌、刷怪笼和试炼刷怪笼的自定义数据要求创造模式和游戏管理员权限。
  物品里没被隐式字段读走的组件（例如旗帜上的 `lore`）保留在方块实体的 `components` 表里。
  读盘时仅原样保留的未知字段也可能被复制，官方加载时丢弃的无效键可能多留一份。
- 容器的锁按 `LockCode.canUnlock` 拦人：旁观者直接开，其他人要主手物品通过 `ItemPredicate`。
  打不开时照官方 `sendChestLockedNotifications` 发 `container.isLocked` 的覆盖层消息，再在容器中心（双箱是两半的中点）
  播 `block.chest.locked`，附近的玩家都听得到。
  双箱两边都要能开，提示用先有自定义名的那一侧，否则是 `container.chestDouble`。
  潜影盒先看头顶空间，被挡住时不提示上锁。末影箱没有这把锁。
  谓词支持物品集合、数量区间、`components` 精确匹配，以及 `DataComponentPredicates` 注册表里全部
  15 种子谓词（`damage`、`enchantments`、`stored_enchantments`、`potion_contents`、`custom_data`、
  `container`、`bundle_contents`、`firework_explosion`、`fireworks`、`writable_book_content`、
  `written_book_content`、`attribute_modifiers`、`trim`、`jukebox_playable`、`villager/variant`）
  和「组件在不在」。
- 饰纹陶罐的 `getUpdateTag` 在没有战利品表时把那一格写成 `item`（物品堆的存档 NBT）。纹样照旧。
  放好之后漏斗和玩家右键读写的是同一格，比较器按这一格算。
- 方块实体的 `getUpdateTag` 只写我们认识的字段，NBT 的键序和官方的 `CompoundTag`（哈希表）不同，客户端照样解得开。
- 附魔效果里只有 `item_damage` 会改工具损耗。官方数据包里带这个效果的只有耐久（`unbreaking`）。
  战斗时会按伤害类型计算保护类附魔，冰霜行者的免疫也已接入；消耗食物和药水时按组件应用效果。
- 方块实体的内容有告示牌的文字、容器的物品、熔炉和高炉烟熏炉的燃料与进度、酿造台的药水与燃料、营火上的食物、
  从物品带来的那几项组件和潜影盒的盖子动画，
  活塞的移动方块实体只有动画进度。中键带回铜傀儡雕像的名字和姿势，蜂箱的蜂蜜等级在 Ctrl+中键时带回。
  告示牌的双面文字、样式、点击事件和蜡封都能带回。告示牌编辑时 `§` 格式码和官方一样会被去掉。编辑走离线模式：没有聊天过滤。`allow_op_features` 的告示牌
  在世界里被改写（`/data`、放结构、`/clone`）时，照官方 `resolveLines` 以告示牌为来源（方块中心、没有实体、游戏管理员
  权限）展开每行的选择器、计分板和 NBT，展开时抛异常的那一行留原文；区块读盘时官方方块实体还没挂到世界上，不展开，
  只丢掉过滤后的文字。选择器选中多个实体时用灰色的 `", "` 隔开（官方 `ComponentUtils.DEFAULT_SEPARATOR`）。
- 工具右键会扣耐久：斧子去皮、刮铜、去蜡，锄头耕地，锹压土径和熄灭营火，打火石点火，剪刀剪藤、刻南瓜、收蜂巢，
  火焰弹点 TNT 会消耗一个（创造模式数量改回去）。损坏时按槽位发实体事件 47 或 48，并同步那一格。
  这些操作里官方有的方块音效已经接上，`BlockTransformer` 的粒子也在。锄头翻生根泥土会按面掉一根垂根，剪刀刻南瓜掉 4 个种子，剪刀剪满蜜的蜂巢掉 3 个蜜脾。
  玻璃瓶对着满蜜的蜂巢即使创造模式也消耗一个，手里空了就换成蜜瓶，否则放进背包，放不下就按 `Player.drop` 丢掉；采蜜时检查营火的烟，冒烟只清蜜，未冒烟时激怒附近的蜜蜂并释放巢内蜜蜂。用玻璃瓶或剪刀成功采蜜时，按采蜜前手持的物品记一次使用统计。
  刷怪蛋可生成已建模的生物，拴绳可系在生物或栅栏上。嗅探兽蛋、蛙卵靠计划刻孵化，海龟蛋靠随机刻孵化。玩家手持水瓶还不能把泥土变成泥巴；刷子只吃掉点击。
- 生存模式的挖掘有进度、裂纹和工具耐久。硬度不是 0 时按 `tool` 的 `damage_per_block` 扣，剪刀不看硬度、剪火不扣。
  创造模式不扣。冒险模式挖得动的时候照样扣，旁观模式挖不动。耐久用完物品减一，并发实体事件。
  生存和冒险模式使用正确工具挖掉方块时，服务端记挖掘统计、消耗 0.005 饥饿并用实际工具结算掉落；创造和旁观不掉落。急迫和挖掘疲劳影响挖掘速度。
  方块实体按 `BlockEntity.collectComponents` 传给 `BLOCK_ENTITY` 参数，
  `copy_components` 的 `block_entity` 来源把容器内容、自定义名、锁、战利品表、旗帜图案和陶罐纹样带回掉落物。
  掉落上由战利品函数写出的组件
  经统一的 `JSON → NBT → 组件补丁` 转换写进物品堆，解不开的单项丢掉并记警告；`/loot` 和开箱填充也用这一份转换。
  近战命中和收回钓线按各自的武器、命中或钓取结果扣耐久；玩家受伤时头盔和盔甲照官方扣（见下），盾牌只在格挡时按 `blocks_attacks` 扣（见「盾牌和不死图腾」），弓和弩每射出一支箭扣一点，弩每发烟花火箭扣三点，滑翔装备每 20 刻扣一点，创造模式免耐久消耗。实体死亡已按战利品表掉落，开箱也已经接上（见下一段）。
  挖掉矿石、红石矿、幽匿块 / 催化剂 / 感测体 / 尖啸体和刷怪笼时，掉落之后走 `spawnAfterBreak(level, pos, 工具, true)`：
  矿石和幽匿方块按经验范围从世界随机源取值，再过工具附魔的 `processBlockExperience`（精准采集清零）；刷怪笼取
  `15 + nextInt(15) + nextInt(15)`、不过附魔，精准采集照样给。`blockDrops` 开着时按 `ExperienceOrb.award` 在方块中心
  拆成经验球，每颗先试着并进附近同值的旧球。工具不对、创造和旁观模式不调 `playerDestroy`，没有经验；
  `/setblock … destroy`、`/fill … destroy` 这类空手的 `Level.destroyBlock` 也给经验。繁殖、钓鱼和村民 / 流浪商人交易
  照官方直接构造一颗球，不拆分也不合并。
  冒险模式按官方 `Player.blockActionRestricted` 判定：主手的 `can_break` 能匹配这一格才挖得动；放置按官方
  `ItemStack.useOn` 的检查，`can_place_on` 能匹配点到的方块才放得下。旁观模式挖不动。旁观者右键传送门时，
  按点中的传送门查找出口，无法传送时提示 `spectator.cannot_teleport`。
  工作台、合成器、切石机、锻造台、熔炉、高炉、烟熏炉、酿造台、织布机、砂轮、
  附魔台、铁砧和制图台旁观者也能打开，有书的讲台也能打开，没有书的讲台和架子放过。
  旁观者的菜单按钮全部忽略，包括织布机选图案和附魔台选选项。旁观者不计入箱子的开合人数。探针里管理员用 `/gamemode` 把 `Spectator` 切成旁观模式，再让它右键工作台打开菜单。
  还有战利品表的容器（箱子、木桶、潜影盒、发射器、投掷器、漏斗、运输船和运输矿车）旁观者打不开，
  照官方 `ServerPlayer.openMenu` 回红字的 `container.spectatorCantOpen`。旁观者右键运输船、运输矿车和漏斗矿车
  （`Player.interactOn` 的 `MenuProvider` 分支）能打开它们的菜单，不解包、不发 `container_open` 游戏事件。
  矿石点亮、龙蛋传送和音符盒发声这些方块 `attack` 已经按官方逻辑执行。音符盒的声音在方块事件里算好后发成音效包，
  音符粒子由方块事件交给客户端。头颅的自定义音效按 `createVariableRangeEvent` 内联发送。
- 命令方块、结构方块、拼图方块和测试方块只有 `canUseGameMasterBlocks`（创造模式的瞬间破坏，并且权限等级至少 2）才能放。调试棒同样要这个权限：左键切换属性，右键改值。权限来自 `ops.json`，`/op` 和 `/deop` 能在运行中改名单。
- 测试方块和测试实例方块的界面照 `handleSetTestBlock` / `handleTestInstanceBlockAction`：有 `canUseGameMasterBlocks`
  的玩家能改测试方块的模式和消息（方块状态跟着变）；测试实例方块的 `init` / `query` 回官方的说明文字和已注册测试的结构尺寸。
  重置、保存、运行照 `resetTest` / `saveTest` / `runTest`：重放结构、按测试的结构名存下结构框、就地跑这一个测试；
  导出照专用服先保存，再回「Test structure exporting is disabled」。测试方块的红石照 `TestBlock`：
  接受、失败、日志三种在信号上升沿触发，开始方块触发后输出 15。
- **GameTest**：`test_instance` / `test_environment` 两张启动表从数据包读（官方编解码规则，网络 NBT 和官方导出逐字节一致），
  `/test` 照官方 `TestCommand` 注册专用服上的全部子命令（`export*` 只在开发环境注册，不做）。
  选择器照 `ResourceSelectorArgument.parse` 在解析期按本世界的 `test_instance` 表核对：一个都不匹配时报
  `argument.resource_selector.not_found` 并带 `command.context.here` 那一行，函数里这样的行让函数加载失败。
  `execute-oracle` 里 13 道 `/test` 题和官方逐条比反馈（找不到测试的各种写法、`stop`、`runfailed`）；要放结构或查测试方块的子命令
  官方假世界跑不了，靠单元测试和探针。
  测试照 `GameTestRunner` 分批（同一环境最多 50 个），按网格摆放（`StructureGridSpawner`）、清场放结构、加屏障外壳，
  每刻在主控上推进；`block_based` 测试照 `BlockBasedTestInstance` 读开始 / 日志 / 接受 / 失败方块，`function` 测试只有官方内置的
  `always_pass`。重试、`untilFailed`、可选测试、`runfailed`、结果广播（`ReportGameListener`）和汇总照官方。
  七种测试环境均支持生效和收尾。`clock_time` 和 `timeline_attributes` 引用的时钟、时间线在加载时按本世界生效的 `world_clock`、`timeline` 表核对
  （官方 `RegistryFixedCodec`，没定义的键报 `Unbound values in registry` 整批失败），包里加的时钟和时间线都能用。
  `timeline_attributes` 在测试维度的默认层和天气之后追加时间线，结束或中止时还原：没有包改时间线的世界按内置关键帧算，
  包改了时间线的世界按本世界的时间线表采样（每条时间线读自己的时钟）。追加层只有天光严格排在天气之后，别的属性和维度自己的时间线一起叠；
  床规则、村民日程和水蒸发这类不经 `Timelines` 读的属性不受追加层影响。新放的测试按 `dimension` 在主世界、下界或末地独立排布，
  等该维度的区块就绪后放结构。原地运行沿用测试方块所在的维度，未知维度报找不到维度。
- **命令方块（分支 `command-blocks`）**：照 26.3 字节码（`CommandBlock`、`CommandBlockEntity`、`BaseCommandBlock`、`handleSetCommandBlock`）实现编辑和执行。
  - 脉冲型在红石信号的上升沿排 1 刻，到期执行一次；循环型通电或自动时每刻执行；连锁型沿朝向一格格传下去，最多 `max_command_sequence_length` 格（缺省 65536），通电或自动的才跑，同一刻已经跑过的那一格（`LastExecution` 等于这一刻）让整条停下，`UpdateLastExecution` 关掉时绕回来的连锁一直跑到上限。条件型看身后那一格命令方块的 `SuccessCount > 0`，不满足时自己的 `SuccessCount` 清零、不跑。自动（`auto`）由编辑界面和 `/data merge block` 设置（从假变真、没通电、不是连锁型时排第一刻）；连锁型的新方块实体本来就是自动的（`newBlockEntity` 里 `setAutomatic(true)`），`/setblock` 放下的也一样。
  - `SuccessCount` 是命令结果回调里成功的次数，比较器读它；`LastOutput` 是最后一条发给来源的消息，前面加本地时间 `[HH:mm:ss] `；`TrackOutput` 关掉时来源是 `CommandSource.NULL`，不记输出也不广播。游戏规则 `command_block_output` 为真、跟踪输出、`send_command_feedback` 也为真时，成功反馈以灰色斜体 `chat.type.admin` 发给其他 OP。`Searge` 彩蛋照官方（Java `equalsIgnoreCase`，`ſearge` 也算）。输出捕获和成功计数和命令方块矿车共用一份（`base_command_block.rs`）。
  - 开关只看游戏规则 `command_blocks_work`（缺省开）：26.3 的 `server.properties` 没有 `enable-command-block` 这个键，jar 里也搜不到，`ServerLevel.isCommandBlockEnabled` 只读这条规则，Bamboo 也不认这个键。规则关掉时命令不跑、`SuccessCount` 清零、`LastExecution` 照记，编辑界面回 `advMode.setCommand.disabled`。
  - 存档：`Command`、`SuccessCount`、`TrackOutput`、`LastOutput`（跟踪输出时）、`UpdateLastExecution`、`LastExecution`（不是 -1 时）、`powered`、`conditionMet`、`auto` 随区块存盘，卸载重载后状态还在。编辑界面改命令（`setCommand` 里的 `setChanged`）标脏区块并让比较器重读。`/setblock` 把一种命令方块换成另一种时是新的空方块实体（官方 `LevelChunk.setBlockState`），编辑界面换种类时留着旧的。
  - **执行时机**：和官方一样在计划刻阶段当场执行（`ServerLevel.tickBlock` → `CommandBlock.tick`）。方块层碰不到游戏层的命令框架，计划刻由游戏层分段驱动：方块层跑到到期的命令方块那一条就停下交回，游戏层当场执行，再接着跑剩下的，同一刻排在后面的计划刻看得到命令的改动。到期列表里没有命令方块时方块层一次跑完，和以前一样，实测改前改后在噪声以内（数字见 `docs/world-model-design.md` 8.8.1）。命令方块矿车在实体阶段的激活点执行，见上面矿车一节。
  - `/clone` 复制自动的命令方块：照官方 `loadCustomOnly` 里的 `setAutomatic`，自动、没通电的非连锁方块先 `markConditionMet` 再排第一刻；非 strict 的邻居更新在方块实体表放回之后做，命令方块的 `neighborChanged` 能改到 `powered`。
  - `/clone … move` 清空源区（先屏障、再空气带邻居更新）时方块实体表留在世界里，旁边的命令方块断电、比较器重读身后的容器都和官方一样。
  - 对拍：`execute-oracle` 里 24 道命令方块题逐刻比方块、`#total` 分数、每个命令方块的 `SuccessCount` / `LastOutput`（时间戳抹掉）/ `powered` / `conditionMet` / `auto` / `LastExecution` 和比较器读数（脉冲、条件连锁成功和失败、循环、自动、条件型循环、超长连锁、连锁绕回、不记 `LastExecution` 的绕回、`/setblock` 的连锁型自带自动、连锁要通电、失败命令和比较器、分叉命令读自己的成功次数和输出、同一刻拆掉后一个、同一刻排在后面的仙人掌计划刻看得到命令拆掉的石头、`Searge`、不跟踪输出、规则关掉、`/say`），`--command-blocks-only` 只跑这一段。改坏确认：条件型不看身后的 `SuccessCount`、去掉「同一刻只跑一次」、命令方块改成等这一刻的计划刻跑完再执行、`tick` 末尾不更新比较器、连锁多跑一格，五处都在对拍里报出差异。探针缺省配置里有一项：`/setblock` 放脉冲命令方块、`/data merge` 写 `say`、放红石块通电，两名玩家都收到 `[@]` 署名的聊天。
  - **已知差异**：
    - 多岛排队时，命令方块和命令矿车用本岛快照计算计分板、命令存储、难度、时钟、游戏规则、种子和天气命令的同刻反馈。其他全局命令可能暂计成功。例如 `bossbar remove missing` 在官方会失败，在岛上却可能让后一格条件命令方块执行。两个岛同刻改同一项设置也可能使本岛判断失效。主控按实际执行结果修正成功次数、比较器和最后输出，按规则通知管理员。已经执行的连锁不会回滚，编辑、更换或再次执行后也不接收旧结果。见 `docs/world-model-design.md` 8.8.1。
    - `LastExecution` 用岛的时钟，精确模式下等于世界的 `GameTime`；多岛合并后可能差一个平移。
- 书与笔可以写字和署名，成书写回物品栏，并经当前打开的菜单同步。右键成书会发 `open_book`。
  没有聊天过滤，成书不带 `filtered` 文本。选择器、计分板和 NBT 按读书的玩家展开；展开时抛异常（权限不够的选择器、
  选中多个实体的分数）的那一页留原文；展开后 JSON 超过 32767 时整本解析失败，只标 `resolved`、页面不变、不广播格子，和官方一样。
  手持书与笔或成书右键各记一次物品使用统计，直接放上讲台不额外计数。放书会放 `item.book.put`，没有 `gameEvent`。物品栏放不下的书按 `Player.drop` 丢出，拆掉讲台时按朝向生成物品实体
  （官方用物品实体自己的随机源，不碰 `level.random`）。创造模式物品栏满了时取回的书按官方清掉，不掉在地上。
  活塞推动不带走台上的书。讲台菜单不能用光标把书从槽里拿出来，
  取书只走按钮。旁观者可以打开讲台，按钮全部忽略。冒险模式能翻页，不能取书。
- 存档已经接进区块的加载和卸载，但只做 Anvil、只支持 26.3 新布局，且有一批内容不存，
  见上面「存档已知限制」和 `docs/m3-storage.md`。方块实体内容、计划刻、红石记忆、机器状态、
  方块实体带来的物品组件、命令方块、讲台上的书和已建模实体的官方 NBT 都能整块组装并与官方
  对拍，也会随改过的区块一起写进世界目录。熔炉 / 合成器 / 营火 / 酿造台 / 漏斗会睡到下一个
  事件（闲置漏斗按关注格子和吸取盒休眠），区块不能 tick 或方块在世界边界外时按官方暂停；
  世界边界按方块坐标判断，跨边界的区块里界内的照跑、界外的暂停，边界回来后从原进度接着走。
  红石缓存默认关，打开后按确定性工作量门槛只在划算的触发点生效。
- 命令已经接上：`/gamemode`、`/gamerule`、`/tp`（`/teleport`）、`/time`、`/give`、`/clear`、`/setblock`、`/fill`、`/say`、`/msg`（`/tell`、`/w`）、`/me`、`/list`、`/kick`、`/help`、`/trigger`、`/scoreboard`、`/team`、`/bossbar`、`/tellraw`、`/title`、`/playsound`、`/particle`（这七个要等级 2）；世界设置类还接上了 `/difficulty`、`/defaultgamemode`、`/seed`、`/setworldspawn`、`/spawnpoint`、`/clone`、`/stopsound`、`/stopwatch`、`/random`、`/enchant`、`/loot`、`/weather`；服务器管理类还接上了 `/op`、`/deop`、`/ban`、`/ban-ip`、`/banlist`、`/pardon`、`/pardon-ip`、`/whitelist`、`/stop`、`/setidletimeout`、`/transfer`、`/version`（权限见下一段）。另有一批小命令 `/tag`、`/attribute`、`/recipe`、`/spreadplayers`、`/spectate`、`/rotate`、`/swing`、`/teammsg`（`/tm`）、`/forceload`，见下面「小命令」一段。
  世界生成命令需要等级 2。`/locate structure|biome|poi` 支持注册名和标签，返回到目标的距离，点击坐标可把传送命令填入聊天框。`/place feature|jigsaw|structure|template` 在实时世界中放置地物、拼图、结构或模板，模板可指定旋转、镜像、完整度、种子和 `strict`。`/fillbiome <from> <to> <biome> [replace <filter>]` 以 4×4×4 的格为单位替换群系，返回改变的格数，并把变更发给追踪区块的玩家、写入存档。`max_block_modifications` 限制两端向下对齐后的方块包围盒体积。
  进程内官方对拍覆盖 463 题。结构和噪声群系定位使用三个种子和起点，另有平坦世界的群系与兴趣点定位场景。各场景比较返回值、坐标、失败反馈及坐标组件的点击与悬停动作。放置覆盖四个分支，比较受影响的方块和方块实体，包含跨区块沉船、带地物的村庄拼图和固定种子的模板变换。群系填充逐格比较群系与返回值，覆盖跨区块替换、过滤未命中和超上限。
  兴趣点定位先查本岛已加载的列，其余的列按 256 格球形范围只读存档里的兴趣点区域文件，不生成地形，也不把读到的列装进岛；其他岛尚未落盘的改动看不到。结构定位对尚未加载且无存档缓存的起点按种子重算。结构标签读取本世界数据代。模板按世界 `generated` 目录、数据包（含过滤规则）和内置数据的顺序查找，测试目录未接。内联地物支持 `simple_block`、`ore`、`scattered_ore`、`bamboo`、`block_pile`、`block_blob`、`disk`、`delta_feature`、`netherrack_replace_blobs`、`lake`、`spring_feature`、`iceberg`、`spike`、`underwater_magma`、`end_gateway`、两种巨型蘑菇、九种无配置类型（`no_op`、`freeze_top_layer`、`monster_room`、`vines`、`blue_ice`、`chorus_plant`、`end_island`、`end_platform`、`void_start_platform`）和六种组合类型（`sequence`、`overlay` 与四种选择器），数值范围按官方 codec 检查，状态提供器可用常量、命名、加权、旋转、按规则和随机方块列表。组合类型里的内联子地物不能带放置修饰符，嵌套有深度上限，`volume_match` 谓词不接受；树、晶洞、化石、方块柱、植被斑块等其余类型只接受和本维度已注册配置完全相同的定义。具名地物和结构的放置范围取决于生成器已移植的类型。运行时放置对快照外区块的写入要求该区块已经加载，部分邻居更新和计划刻仍沿用生成期路径。
  语法、权限和提示按官方 Brigadier。启动时从服务器目录读 `ops.json`（命令行版的工作目录或 `--server-dir` 指定的目录，桌面版是 APP 数据目录的 `server/`），名单里的人用上面的等级，其他人是 0；等级 0 但在名单里仍算管理员（免刷屏、能看到管理员广播）。`/op`、`/deop` 可以在运行中改这份名单。
  26.3 的游戏规则由生成器导出，权威副本在世界线程的全局状态里，全世界共用。`/gamerule` 要等级 2。改完立刻给方块逻辑用的那份快照，并按官方 `GameRuleMap.CODEC` 写进 `data/minecraft/game_rules.dat`，启动时读回。默认特性集下 `max_minecart_speed` 不启用，命令和客户端界面里都没有它。`send_command_feedback` 和 `log_admin_commands` 管命令成功消息和管理员日志。`/fill` 的上限读 `max_block_modifications`（默认 32768）。`block_drops` 会挡住 `Block.popResource` / `popResourceFromFace` 生成物品实体（位置和速度的随机数照取），`entity_drops` 会挡住下落方块 `spawnAtLocation`，`tnt_explodes` 会挡住 TNT 点燃，掉落按战利品表生成物品实体。`respawn_radius`（缺省 10）按官方 `PlayerSpawnFinder.findSpawn` 用：新玩家进服和无床 / 锚重生都在世界出生点周围散布、找能站的列；冒险模式直接走 `fixupSpawnHeight`，超平坦世界也散布。`/spawnpoint` 设的强制个人点在两格都能重生时直接落在 `pos + (0.5, 0.1, 0.5)`，否则回退到世界出生点并发 `NO_RESPAWN_BLOCK_AVAILABLE`。世界出生点由 `/setworldspawn` 改；老玩家进服照官方 `SavedPosition` 用存档里的位置。主世界里对充能的重生锚空手右键会照 `RespawnAnchorBlock.explode` 真的爆炸：强度 5、带火、伤害类型 `bad_respawn_point`、`BLOCK` 交互（`block_explosion_drop_decay`），近水时按 `RespawnAnchorBlock$1` 把被移除那格的爆炸抗性换成水的抗性，放火逐格按 1/3 概率取 `level.random`。`player_event_use_on_anchor_dry` 和 `player_event_use_on_anchor_water` 各观察 351 格，每刻比方块状态、世界随机源、冲量和玩家着火计时。干地炸掉 31 格玻璃并点燃 36 格，近水时 33 格玻璃全部保留，没有点火。在下界可以设置锚重生点；死亡后会寻找安全落点并扣一格充能，跨维度重生也走此路径。`/weather` 只写天气状态和回成功提示。世界每 tick 按官方 `ServerLevel.advanceWeatherCycle` 倒计时、自然开始/结束下雨和打雷（`advance_weather` 规则为假时冻结）、每刻把雨和雷暴强度渐变 0.01，并在强度变化、`isRaining()` 翻转时广播 `RAIN_LEVEL_CHANGE` / `THUNDER_LEVEL_CHANGE` / `START_RAINING` / `STOP_RAINING`；进服时按 `PlayerList.sendLevelInfo` 补发当前的渐变强度。战利品表的 `weather_check` 条件也读这份天气。夜里或雷暴天右键完整的床会按官方 `ServerPlayer.startSleepInBed` 检查天色、距离、遮挡和
  附近怪物，成功后置 `occupied`、设重生点、换成睡姿并发位置 / 元数据包；失败发对应的快捷栏提示。
  `ServerLevel` 的 `SleepStatus` 按 `players_sleeping_percentage` 统计熟睡人数；主控在每刻开头、
  天气之后、岛开跑之前用上一刻全部岛交回的计数决定跳到 `minecraft:wake_up_from_sleep` 时间标记、
  清掉雨和雷、叫醒所有人，和官方 `ServerLevel.tick` 同一刻。躺下和醒来都走和 `/tp` / 进服
  同一条传送路径（递增的 teleport id 和等待客户端确认），`StopSleeping` 也会起床。
  天色按官方 `Level.updateSkyBrightness` 算：主世界时钟的 `minecraft:day` 时间线、
  `SKY_LIGHT_LEVEL` 关键帧和雨 / 雷暴的 `WeatherAttributes` 层合成 `getSkyDarken()`，
  在 `ServerLevel.tick` 的天气阶段之后、方块刻之前的同一刻发布给每个岛；精确模式的
  `World`、并行的实体只读视图、随机刻里读亮度的作物 / 草和菌丝蔓延 / 冰雪融化 /
  阳光探测器都读这一份值。雷暴时 `tick_thunder` 已经按官方顺序生成闪电实体和陷阱马，
  `LightningBolt.tick` 会引火、激活避雷针、除铜锈并逐刻对附近实体 `thunderHit`（含苦力怕带电）；
  还没接的差异是天空、雾和云的颜色变化（客户端自己算颜色）。`spawn_mobs` / `spawn_monsters` 等
  刷怪规则、难度对伤害的缩放、`pvp` / `natural_health_regeneration` / `keep_inventory` 等规则都已接到
  对应系统，`limited_crafting` 写进登录包、改了就广播给客户端，开着时合成格只认玩家学过的配方；`reduced_debug_info` 写进登录包，改了以后照 `MinecraftServer.onGameRuleChanged` 给每名玩家发关于他自己的实体事件 22 / 23。
  生存和冒险会改模式和能力。挖掘和工具右键会扣耐久；弓和弩每射出一支箭扣一点，弩每发烟花火箭扣三点；滑翔装备每 20 刻扣一点；近战命中、钓竿收线和盾牌格挡按各自结果扣耐久。玩家受伤扣盔甲耐久：`#damages_helmet` 的伤害（下落方块、铁砧、滴水石锥）头上有东西时先用盾牌格挡之后、乘 0.75 之前的量扣头盔，不绕过护甲的伤害通过冷却判定后再按脚、腿、胸、头扣全套（`Player.hurtArmor` → `doHurtEquipment`），每件扣 `(int) max(1, 伤害 / 4)`，要 `equippable.damage_on_hurt`、能损耗、`damage_resistant` 不挡；耐久附魔从世界随机源取数，创造模式不扣。坏掉的那件广播 49–52 号实体事件、当场撤掉属性修饰符（同一击后面的护甲值和保护附魔就不算它）、靴子停掉 location 效果、记 `broken` 统计；变了的盔甲槽在玩家 tick 随物品栏菜单的同步发出去，开着别的菜单时等关了再发。别的生物盔甲受击不扣（官方只有玩家、狼铠和马铠覆盖了 `hurtArmor`）。`mob-oracle --only zombie_armor` 逐刻比僵尸打穿铁甲 / 快坏的皮甲 / 带耐久和保护附魔的钻石甲 / 鞘翅南瓜混搭 / 海龟壳，以及铁砧砸头盔（含砸碎）的盔甲槽、护甲值、血量和世界随机源，0 不一致。挖掉方块耗 0.005 饥饿（见上）。`/give` 照官方 `GiveCommand.giveItem` 一堆一堆放：放不下的那份丢在玩家眼前、只有他能马上捡起；整份放进去时丢一个捡不起来、下一刻就消失的假物品，再从玩家随机源取音高放捡起音效（创造模式放不下的那份照官方清掉，也走这一支）；主控合池执行时，别的维度的玩家的掉落等他回到自己的岛再生成。`execute-oracle --give-clear-only` 25 题比背包、合成格、光标、掉落物和声音，0 不一致。`/clear` 照官方清背包、2×2 合成格和光标（开着容器时是容器菜单的光标，容器里的东西不清），清完重算 2×2 合成结果。`/time` 能改主世界和末地的钟；进服 / 重生按官方 `sendLevelInfo` 发两份时钟的整表同步，`/time` 和 `/gamerule advance_time` 各发单独 / 整表更新，每 20 刻再发一次只带 `gameTime` 的空表同步；这个周期按官方 `MinecraftServer.tickCount`
  （每次开服从 0 数起、不存档）计，不用存档里接着走的 `gameTime`，读档开服时相位才对。
  包里带的 `gameTime` 仍是这一刻 `tickTime` 加一之前的值。发给客户端的流速在时钟暂停或
  `advance_time` 为假时是 0，客户端不会自己把时间往前推。
  按 Q、在菜单里丢出、以及背包放不下时，会生成物品实体。创造模式把物品拖出界面有官方的丢弃限流。旁观模式不丢也不捡。玩家有血量，血量不大于 0（正在死亡或等重生）时不捡（`drops.rs` 按 `is_dead_or_dying` 判定），其余非旁观玩家都捡。捡起会发 `take_item_entity`。攻击其他玩家按 `pvp` 设置结算伤害（见「玩家左键近战攻击」）。物品在地上 5 分钟（6000 刻）后消失，能合并、能被火、岩浆、仙人掌和爆炸毁掉，能被漏斗吸走。玩家不在实体名单里，捡起发生在这一拍所有非玩家实体 tick 之前，看到的是物品移动前的位置。
  `/tellraw` 和 `/title` 的文本组件按官方 26.3 的 SNBT 语法读（`{text:"hi",color:"red"}`、`["a","b"]`），
  不是 JSON 文本组件。组件过一遍官方 `Codec`；执行时按 `ComponentUtils.resolve` 展开：
  `selector` 变成玩家名列表，`score` 查 `/scoreboard` 的分数并套用数字格式（`*` 指接收者，名字当选择器编译），
  `keybind` 和合法的 `object`（图集精灵、玩家头像）原样保留并解析 `fallback`。
  `nbt` 组件按官方 `NbtContents` / `DataSources` 接上：`block`（坐标，含 `~` / `^` 按命令来源解析）、
  `entity`（选择器）和 `storage`（命名空间 id）三种数据源都用同一份方块实体 / 实体 / 命令存储存档编码
  得到根复合标签，再走 `NbtPath` 求值；`interpret` 把匹配到的标签当文本组件展开，`plain` 去掉语法高亮，
  `separator` 连接多个匹配（缺省是官方无样式的 `", "`）。非 `interpret` 分支按官方
  `TextComponentTagVisitor` 渲染字面文本和 `RichStyling` 的颜色；`entity` 来源指向玩家时读玩家存档的根标签
  （官方 `NbtPredicate.getEntityTagToCompare`，骑乘时的 `RootVehicle` 不写）。
  复合标签按哈希桶顺序显示，包括冲突桶树化与扩容分桶后的顺序。`ComponentArgument` 校验失败时会列出类型、字段和嵌套组件的解码错误。
  `/title` 六种动作都有，成功消息按目标数用 `.single` / `.multiple`；`times` 的 `t`/`s`/`d` 照官方换算成刻。
  `/playsound` 的 `sound` 带 `minecraft:available_sounds` 补全（官方命令树的快照里没有写 suggestion_id，
  这里让客户端来问服务端），11 种来源、位置、音量、音高和 `minVolume` 都在；
  声音按官方走内联定义（网络 ID 0 + 资源名），种子取一次 `Level.random`，距离超过 16 或 16×音量时，
  `minVolume` > 0 会把音源挪到玩家附近两格。
  `/particle` 能解析注册表里全部 128 种粒子名；带选项的 19 种按官方 `ParticleTypes.STREAM_CODEC` 编码
  （`dust` 的颜色和缩放、`block` 的方块状态、`item` 的物品堆、颜色类、geyser、trail、vibration 等）。
  `item` 选项按 `ItemStackTemplate.CODEC` 解析 `id`、`count` 和 `components`（`DataComponentPatch.CODEC`：
  键带 `!` 前缀表示移除，值按每个组件自己的存档 codec 解）；`vibration` 只支持 `block` 位置来源（官方也拒绝 entity 来源）。
  两个命令不写坐标时取命令来源的位置（玩家脚底、控制台出生点、命令方块中心，`/execute positioned` 等换过的也算）。
  难度默认 `easy`（和官方专用服务器一致），`/difficulty` 改完广播给所有人，进服时同步，运行值写进 `level.dat` 的 `difficulty_settings`；读配置文件启动时，`server.properties` 的 `difficulty` 每次启动都盖过存档里的值（官方 `forceDifficulty`，`/difficulty` 不写回这个文件，所以重启后回到文件里的难度），极限模式下一律是 HARD。默认游戏模式同理：`server.properties` 的 `gamemode`（官方默认生存）每次启动盖过存档，`/defaultgamemode` 只改运行值；不读配置文件的嵌入用法（测试、对拍、压测）默认仍是创造模式。`force-gamemode` 打开时 `/defaultgamemode` 同时切换所有在线玩家，进服的玩家也不看自己存档里的模式。`level-seed` 已实现：按官方 `WorldOptions.parseSeed` 解析，空串取进程内固定的随机种子，写进 `world_gen_settings.dat` 供重启沿用，`/seed` 报的是这一局的世界种子，`login` 里的哈希种子按官方 `BiomeManager.obfuscateSeed` 算。
  `/clone` 复制方块和方块实体数据，上限读 `max_block_modifications`；`/random` 按官方的种子规则共用 `mc-bamboo-loot` 的随机序列；`/enchant` 给主手物品写附魔组件；`/stopsound` 只给选中的玩家发包。`/loot` 的目标 `give`、`insert`、`replace`、`spawn` 和来源 `loot`、`mine`、`kill`、`fish` 都可用（`command-oracle` 有对应题）；`insert` 照官方 `distributeToContainer` 从第 0 格往后找能放的空格或同种物品的格，补满再往后放；`spawn` 按官方 `dropInWorld` 生成带默认拾取延迟的物品实体。
  `/execute` 按官方 `ExecuteCommand` 注册：`as`、`at`、`positioned`、`rotated`、`facing`、
  `align`、`anchored`、`in`、`on`、`summon`、
  `if/unless block|blocks|entity|score|data|biome|dimension|loaded|predicate|function|stopwatch|items|slots`、
  `store result|success`、`run`，整棵树（节点、解析器、`executable`、重定向）和官方 `commands.json`
  逐节点一致（`tests/command_tree.rs`）；链上每层用 `CommandGraph` 的重定向上下文保存参数，执行来源按 `source::with_override`
  临时替换，`as` 分叉出的每个分支当场顺序执行，每个分支结束时回调它挂着的 `store score`。
  设计见 `docs/command-execution-context.md`；`execute-oracle` 用补全了实体 getter 的官方假世界
  跑 599 条整命令（含 `as @e[type=cow]` 分叉，以及 `if items|slots`、`on`、`summon`、
  `positioned over`、`location_check.structures` 和实体子谓词 `slots` 的新场景），逐条比较方块、计分板、是否跑到 `run` 和
  翻译键/参数递归展开后的反馈。保存命令还核对刷新标志和成功或失败回执，数据包命令核对新包元数据和重载后的选中顺序。
  `--break-self-test` 和按类别的 `--break-group` 确认能抓到改坏。
  `if/unless biome|dimension|loaded|predicate` 已接上：`biome` 按 `getLoadedBlockPos` 查位置再比
  单个群系或 `#标签`；`dimension` 比较命令来源与指定维度（认三个内置维度，未知名称报 `argument.dimension.invalid`）；
  `loaded` 要求区块已加载并且在实体 tick 档位；`predicate` 接受内联 SNBT 条件，按
  `LootContextParamSets.COMMAND`（来源位置 + 来源实体）交给 `mc-bamboo-loot` 求值。条件写在链尾
  （后面没有 `run`）时照官方发 `commands.execute.conditional.pass|pass_count` 或报
  `conditional.fail|fail_count`。链上出现过分叉节点（`as`、`at`、`if`/`unless`、`on`、`positioned as`、`rotated as`、
  `facing entity`）以后，照官方 `ChainModifiers.isForked` 不再把后面的错误报给来源，出错的那个来源只是被丢掉；
  `if blocks ... masked` 现在真的跳过空气并按官方数格数，`positioned as` / `rotated as` 不再顺带换掉执行实体。
  `if|unless items|slots` 照官方 `SlotRanges` / `SlotSource` 接上：槽位范围表由生成器从官方导出进
  `mc-bamboo-data`（`generated/slot_ranges.rs`，不手写），支持字面量和内联容器范围、空来源、分组。
  实体访问器按 `SlotProvider.getSlot` 逐格读，方块访问器只读指定方块实体（双箱不合并），
  链尾的数值条件发 `pass_count` / `fail_count`；实体子谓词 `minecraft:slots`（`SlotsPredicate`）也接上。
  `on` 从已有实体状态查询八种关系；`summon` 复用 `/summon` 的实体构造与初始化，
  `positioned over` 读取指定的四种运行时高度图。`anchored eyes` 在解析局部坐标时应用实体眼高。
  `if biome` 走游戏里那份 `Level.getBiome`（八角插值，插值落到没加载的区块时问群系源，见「游戏里的群系查询」），
  `if loaded` 对齐 `FullChunkStatus.ENTITY_TICKING`，`getLoadedBlockPos` 补上水平 ±3000 万边界，
  非生物实体的 `scoreboard_name` 由实体 UUID 派生，`entity_scores` 可以读取它的分数，
  `CommandLevel` 接上天空可见、亮度、世界时钟和 `structures`（`StructureManager.getStructureWithPieceAt`，
  读已交付区块的引用和结构起点，逐个检查结构件包围盒，不重新生成）。
  已知差异：`in` 按本世界的维度类型换算坐标。岛与命令上下文只有主世界、下界和末地三个槽，
  数据包另加的维度没有可切换的世界实例，返回 `argument.dimension.invalid`。关系只读当前岛上能看到的实体（官方 `EntityReference` 按整个维度找）；
  玩家的 `attacker` 照 `LivingEntity.getLastHurtByMob` 是 100 刻内打它的生物或玩家。`/summon` 与 `/execute summon` 共用已建模实体的构造和 NBT 回读入口。所有允许载客的实体共用有序乘客表，包括掉落物、经验球、点燃的 TNT 和下落方块。命令按 NBT 次序加载、定位各层乘客，再整树检查已有持久 UUID 冲突。同一份新树内重复 UUID 时，命令仍成功，只登记首次出现的成员；当前乘客表只能引用已登记的实体。区块和玩家存档保留各层关系，重连时以直接载具的 UUID 复位。所有已建模实体都从实体随机源生成 UUID，命令或存档中的 `UUID` 会保留，跨岛移交和重连沿用同一身份。每个维度分别查重。精确模式按加入顺序保留首个实体；并行模式中，两个岛同时加入相同 UUID 时由调度决定谁先登记。玩家登录或跨维度时优先取得自己的 UUID。若已有同 UUID 的非玩家实体，服务端记录警告，解除骑乘、原地留下乘客并丢弃旧实体及其物品。官方 26.3 在此处会因类型转换失败而异常。
  槽位来源的 `contents`、`limit_slots`、`source:this` 见下面 `/item`；熔炉一类和酿造台也按官方 `Container`
  读写（`setblock … strict` 没建方块实体时写入时补建）；运输船和容器矿车的格被命令读写前先解开战利品表（`if slots` 只数格不解开）。位置谓词会展开本世界结构标签（含嵌套标签），
  引用的起点区块未交付时不会同步加载；群系模糊取样落到未交付的邻列时回退到群系源。
  营火烟雾和已知配方已接。玩家谓词按注册表查询九类统计，合法但未获得的项目计为零。实际授予的统计见计分板一节。
  `/stopwatch create|query|restart|remove` 照官方 `StopwatchCommand` 接上（等级 2，`query` 返回
  `(int)(秒数 * scale)` 给 `execute store result`）：秒表量进程内单调钟的真实毫秒（官方 `Util.getMillis()`），
  全服一份放在 `Global`，按官方 `Stopwatches` 写进 `data/minecraft/stopwatches.dat`
  （`{stopwatches:{<id>:已过毫秒}}`），读回时从开服那一刻接着计；`if|unless stopwatch` 按
  `MinMaxBounds.Doubles` 比此刻秒数，范围参数照官方 `RangeArgument.floatRange()` 解析。
  `if|unless function` 对每个来源把函数就地跑完，按返回值留下或丢掉这个来源（见下面「数据包和函数」）；
  函数不存在或标签为空时这条链到此为止（官方对不存在的函数抛 `arguments.function.unknown`，分叉节点上的错误不报给来源）。
  `if|unless predicate` 问到还没建模的谓词部分时也按出错处理（链中间分支被丢掉，`unless` 同样不会通过；链尾报 `command.failed`）；`if predicate` 按名字引用时查执行时世界那一代数据包里的
  `predicate` 注册表，找不到报 `argument.resource_or_id.no_such_element`，内联条件在解析阶段校验，失败报
  `argument.resource_or_id.failed_to_parse` 并附上解码原因；内联 SNBT 先转成 JSON 再解析，
  数值字段保留 `0b` 和 `1b` 的数值，布尔标志按真假读取。`if blocks` 照官方 `checkRegions` 在源格有方块实体时比类型、组件和 `saveCustomOnly`；
  `anchored eyes` / `facing` 用的眼高：生物按自己的 `eyeHeight`，其余实体按生成器从官方
  `EntityType.Builder.eyeHeight` 导出的 `EntityDimensions.eyeHeight`（尺寸被改过时按 `height * 0.85`）。`if/unless data` 和 `store ... block|entity|storage` 已接上；`store` 照官方每个分支跑完各回调一次
  （分叉前的 `store` 最后一个分支赢、失败分支写 0，分叉后的 `store` 按每个分支的 `@s` 解目标），
  数据目标按类型和倍数写。已注册的每条命令都按 26.3 字节码给出自己的 `Command.run` 返回值（`feedback::set_result`）：
  `CommandResponseTracker` 那一套按 `track` 累加（`/kill`、`/effect`、`/give`、`/clear`、`/tp`、`/title`、`/team join`、
  `/scoreboard players set|add|remove|operation` 是写后分数之和……），查询给值本身（`/time query` 的 `wrapTime`、`/gamerule`、
  `/bossbar get`、`/worldborder get`、`/difficulty`、`/seed`、`/experience query`、`/random value`），官方写死的 0 照给
  （`/bossbar set name|color|style|visible`、`/team modify` 除前后缀以外、`/scoreboard objectives modify|setdisplay`、
  `/difficulty <难度>`、`/reload`、`/worldborder center`），`/weather` 给写下的时长（没写是 -1）；逐条对照表见
  `docs/command-execution-context.md`。`execute store result` 和函数的 `return run` 都使用命令返回值。`store success` 读取执行成败，
  命令方块及矿车的 `SuccessCount` 统计成功的分支数；多岛时岛上排给主控的全局类链尾（`time`、`weather`、`gamerule`、`bossbar` 等）由主控跑完再按真实结果写 `store`。
  `execute-oracle` 有 65 道 `store result|success` 题覆盖 22 条命令和它们的失败分支，和官方逐题一致。
  `/data` 的 `storage` 是世界数据：按官方 `SavedDataStorage.getDataFile` 写成
  `data/<命名空间>/command_storage.dat`，NBT 信封是 `{DataVersion, data:{contents:{<路径>:<复合标签>}}}`，
  开服读回、存盘写出，官方写的文件也能读（往返测试 + `storage` 对拍）。权威副本在主控的 `Global`，
  多岛下不放在岛里。`block` 数据源走区块存档的单格编解码：读到的就是存盘写的那一条（去掉 `keepPacked`），
  写回按读盘规则整条解码，整条标签按 D9 原样保留（官方不读的垃圾键也留着，官方会丢）、命令照样成功，并刷新客户端的 `block_entity_data`；
  细节和已知差异见 `docs/data-block-entities.md`。
  `/data` 的完整命令树（官方 751 个子节点）逐节点一致；`get` / `merge` / `remove` 和
  `modify set|merge|append|prepend|insert` 配 `value` / `from` 可执行，三种数据源是
  `block`（游戏层方块实体表）、`entity`（`archive::write_entity` / `read_entity`）和 `storage`
  （`Global` 里全服一份的 `CommandStorage`）。`/data merge entity` 对玩家按官方报
  `commands.data.entity.invalid`。`modify ... string` 按官方截取字符串（起止下标可为负），
  `modify ... compute` 在 `default` / `block` / `entity` 上下文里对 int / float 提供器（内联值或数据包里的名字）求一次值；`/execute store ... block|entity|storage`、
  `if/unless data` 和 `if score` 都有整条命令对拍（共 42 条）。见 `docs/command-execution-context.md`。
  `/kill` 按官方 `KillCommand`：权限 2、无参杀 `@s`、带选择器杀选中的玩家和非玩家实体；生物走
  `LivingEntity.kill` 的通用击杀伤害和死亡流程，末影龙走专用逻辑，非生物实体走 `remove(KILLED)`。玩家目标走
  `hurt_player` 的 `genericKill` 伤害 → `player_death` 的完整死亡流程（死亡界面包、掉落物、经验球、
  死亡消息、`last_death_location`），再等客户端 `PERFORM_RESPAWN` 由 `player_respawn` 重生。
  `/clear` 和 `/execute if items` 可按物品、标签、组件值或组件子谓词匹配，逗号表示同时满足，竖线表示任一满足，感叹号取反。
  `/item`、`/execute if items|slots` 的槽位来源支持容器范围、`empty`、分组、`filtered`、`limit_slots` 和注册表里的具名来源（按这一代的定义展开，里层也能按名字引用），保留原顺序和重复项。`limit_slots` 照官方两侧不同：来源一侧取里面那串物品的前几件（空格也算）；目标一侧和整条命令已经选中的格数比（多个实体共用一个计数，`modify` 的空格不算）。`contents` 把物品里的 `container` / `bundle_contents` / `charged_projectiles` 当槽位（官方 `ContentsSlotSource`）：读时展开里面的格（潜影盒的空格也算），写时先换已有的格、不够再往后加格（收纳袋按重量收，装不下或不能进袋的不放；弹药和收纳袋跳过空物品），`modify` 改里面的非空格，`execute if items|slots` 数里面的件数和格数；外面套的 `filtered` / `limit_slots` 管的是里面的格。已知差异：往空格的 `contents` 里写时官方会把组件写到共享的空物品上，Bamboo 只照样计数、不写；`slot_range` 的 `source` 照官方 `COMMAND_SLOT_SOURCE`：缺省和 `container` 是命令的目标，`this` 是执行者（`execute as` 换过的实体也算，控制台没有执行者就一格都没有），不管目标是方块还是实体都读写执行者自己的槽；`attacker` 一类在命令里没有，一格都没有。槽位来源解码失败时，`argument.resource_or_id.failed_to_parse` 会带上出错的字段、类型或注册名。
  食物组件的多个字段同时出错时按字段顺序列出原因。整数超出范围或复合标签未闭合时，按各个解析分支到达的最远位置选择错误提示。

  实体选择器 `@e` / `@n` / `@s` 现在同时
  遍历玩家和非玩家实体，按官方 `EntitySelector` 的 `type`（含 `!` 与 `#` 标签）、`distance`、
  `x/y/z/dx/dy/dz`、`sort`、`limit`、`name`、`tag`、`gamemode`、`team`、`scores` 过滤和排序；
  `nbt=` 按完整存档标签部分匹配，玩家含当前选中的非空物品。`advancements=` 可查整条进度或指定判据，
  `predicate=` 在候选实体所在世界查命名战利品谓词。选项依书写顺序短路，未知谓词即使取反也无法命中。`tools/mc-bamboo-vanilla command-oracle` 把
  24 个选择器交给官方 26.3 的 `EntitySelectorParser` 逐项对拍，`--break-self-test` 故意改坏一处。
  `name=` 照官方 `getPlainTextName()`：自定义名字，否则是类型名（掉落物取物品名、下落的方块是「Falling 方块名」、村民按职业），翻译键按专用服务端自带的英语语言表展开。
  同维度传送载具时，玩家乘客立即收到 `teleport_entity`。控制者收到传送的相对分量，其他乘客收到载具的绝对状态。
  `sort=random` 按官方字节码用 `Collections.shuffle` 那份进程级、不带种子的 `java.util.Random`，
  Bamboo 用独立的进程级 `JavaRandom`，不会推进 `level.random` 或任何实体随机源。
- 小命令（分支 `commands-small`）：`/tag`、`/attribute`、`/recipe`、`/spreadplayers`、`/spectate`、`/rotate`、
  `/swing`、`/teammsg`（`/tm` 是它的重定向）、`/forceload`，命令树和官方 `commands.json` 逐节点一致（新增参数类型
  `minecraft:swing_animation`、`minecraft:column_pos`、`minecraft:resource_key`），反馈、返回值和失败消息照 26.3
  字节码；`teammsg` / `tm` 不要权限，其余要等级 2。多目标命令共用官方 26.3 新的 `CommandResponseTracker` 规则
  （只数有变化的目标，一个都没变就报 `failed`，返回各目标数值之和）。
  `/tag` 让玩家和所有实体都有标签：玩家存进玩家文件的 `Tags`，非生物实体存进实体存档的 `Tags`，生物沿用原来的
  字段；顺序照官方 `HashSet` 的遍历顺序，读档时去重。选择器 `tag=` 在没有标签时成立、`tag=!` 反过来（原来写反了）。
  `/recipe` 给玩家加了服务器端配方书（官方 `ServerRecipeBook` 的已知和待高亮两个集合），存进玩家文件的
  `recipeBook`，读档时丢掉配方表里没有的 ID；`give` / `take` 返回配方显示条目数（`*` 给全部 1739 个可学配方，
  共 1746 条），新学会的配方触发 `recipe_unlocked`，进度奖励的配方也进这本配方书，实体谓词的 `recipes` 读它。
  `/forceload` 的强制区块权威副本在 `Global`，票操作交给世界线程的 Director，存进对应维度的 `data/minecraft/chunk_tickets.dat`
  （官方 `TicketStorage.CODEC`，空表写 `{}`），启动时读回。`/spectate` 照官方 `ServerPlayer.setCamera` 发
  `set_camera`，每刻跟着镜头实体走、潜行或实体死亡时退出；顺带照 `ServerPlayer.broadcastToPlayer` 改了玩家配对：
  旁观者只对旁观者可见，附身别人的旁观者看不到别的玩家。
  对拍：`execute-oracle` 加了 81 条整命令题（标签增删列和 `tag=`、属性取值 / 基础值 / 修饰符、朝向后用选择器和
  `^ ^ ^` 验证、挥手、旁观、队伍消息的收件人数、配方书和 `recipes` 谓词、`/spreadplayers` 在平地 / 高台 / 水面 /
  队伍 / 失败时的落点和平均距离），新增改坏组 `tag`、`attribute`、`rotate`、`recipe`、`spreadplayers`、
  `spread_landing`；`player-data` 加了标签和配方书的双向题；`saved-data` 加了 `chunk_tickets.dat` 的双向题。
  已知限制：`/forceload` 按命令来源的维度加票。官方加票时同步加载区块，Bamboo 下一刻由世界线程应用票，
  `chunk_tickets.dat` 按维度保存强制票和传送门票，保留等级和剩余刻数，按官方活动表或关服停用表的槽序写出。
  `/spreadplayers` 等候选落点所在区块加载后再判断能否站立，保留选定的实体、随机状态和迭代次数。对拍时两边固定同一个种子。
  官方同步加载区块。这里需要等区块交付时，传送、反馈和直接挂在分支上的 `execute store` 会延后，后续函数语句和命令方块连锁不随之暂停。
  `/swing` 和玩家主动挥手共用活体的动画间隔。同刻可以重启，之后到上一次动画时长的一半（含）不重发包，
  仍计入命令成功的活体数。急迫、潮涌能量和挖掘疲劳影响间隔，包里保留原时长。
  `/rotate` 和 `/tp` 一样，对非生物实体只改偏航；实体标签删除或用 `/data` 重载时保留扩容后的桶数，
  重新读档时从空集合开始。碰撞桶树化后，增删标签也按树化桶的遍历顺序显示。
- `/item replace|fill|override` 可以把指定物品或来源槽的内容写入方块、玩家及生物的槽位，`/item modify` 对已有物品应用修饰器。支持盔甲架装备、玩家的 2×2 合成格和身体与鞍槽、掠夺者的五格背包、物品展示实体与大小火球的内容槽。`/item` 和 `/loot replace block` 写入雕纹书架、唱片机、饰纹陶罐和架子时走方块实体自己的写入逻辑。命令换装备会按穿戴者、槽位和物品组件播放装备声并发游戏事件。
- `/data modify … string` 支持从实体、方块或命令存储取文本，按 UTF-16 下标切片，负下标从末尾算起。`compute` 来源支持整数和浮点数提供器。
- 战利品表（`mc-bamboo-loot`）按官方 `LootTable` 算出方块掉落、实体死亡和箱子填充，随机源的取数次数和顺序跟官方对齐。生存和冒险挖方块、TNT 爆炸、`/loot` 和实体死亡（生物 `die` 走 `Command::DropMobLoot` → `Level::mob_loot_drops`）都已经调用。容器上的 `LootTable` / `LootTableSeed`（或物品上的 `container_loot` 组件放下后的方块实体）在官方 `unpackLootTable` 的调用点解包：玩家打开菜单、漏斗和投掷器读写、发射器取槽、饰纹陶罐读写、比较器读信号、破坏掉内容之前。填完就清表，旁观者打开不解包。随机源按 `LootContext.Builder.create` 选：种子非 0 用 `LegacyRandomSource(seed)`，种子为 0 且表有 `random_sequence` 用对应的按名序列，都没有才用 `level.random`；结构模板放置带表容器时用结构随机源生成 `LootTableSeed`。未解包的表会原样写回中键物品的 `container_loot`。`/give @s chest[container_loot={loot_table:"minecraft:chests/simple_dungeon"}]` 可以给玩家带战利品表的箱子，放下时会带入方块实体。`/clone` 会复制已有箱子的 `LootTable` / `LootTableSeed`。也可以用 `/setblock ~ ~ ~ chest{LootTable:"minecraft:chests/simple_dungeon"}` 直接放置。首次读取容器时，战利品表及其引用的表从当前世界的数据包快照解析。再次对同一方块指定后缀会从整条数据重新加载方块实体。当前后缀继承区块存档保留未知字段的行为。例如把同格的 `chest{}` 改为 `chest{bamboo_unknown:1b}`，Bamboo 报方块已修改，后续方块谓词也能匹配这个键；官方丢弃该键，二次放置和匹配都失败。`/fill … replace`、`/clone … filtered` 和 `/execute if block` 可用 NBT 部分匹配筛选。玩家开箱会带入 `THIS_ENTITY` 和幸运属性；漏斗等非玩家读取以空开箱者和幸运值 0 解包。`loot-oracle` 的箱子题逐项比较 `fill`，另加了一道带 `BLOCK_ENTITY` 的潜影盒掉落题逐项比组件；`menu` oracle 加了一道「打开带战利品表的箱子」。
  官方全服共用一份按名序列。这里 `/random` 和 `/loot` 共用主控上的序列，存进 `random_sequences.dat`。方块和实体掉落、容器战利品、钓鱼用各岛自己的序列，不存档，`/random reset` 不会重置这些序列。
- 计分板、队伍和 Boss 栏按官方 26.3 的命令树和权限等级 2 实现，全服一份，放在世界线程的全局状态里。计分板和队伍照官方 `ScoreboardSaveData` 每次存盘写进 `data/minecraft/scoreboard.dat`、开服读回（`saved-data` 对拍双向比对官方 codec）；命令建的 Boss 栏照 `CustomBossEvents.CODEC` 写进 `data/minecraft/custom_boss_events.dat`、开服读回（每根栏换新的 UUID，选中的玩家 UUID 留着、进服时补发，同样双向对拍）；插件建的 Boss 栏不存档。
  `/scoreboard objectives` 支持 `list|add|remove|setdisplay|modify`（`displayname`、`rendertype`、`displayautoupdate`、`numberformat` 的 `blank`/`styled`/`fixed`）；
  `players` 支持 `list|get|set|add|remove|reset|enable|operation|display`（`name` 和 `numberformat`）。
  准则：`dummy`、`trigger`；六个只读准则 `health`（生命加伤害吸收，向上取整）、`food`、`air`、`armor`（盔甲属性向下取整）、`xp`、`level` 照官方 `ServerPlayer.doTick` 跟着玩家的真实状态走，值变了才写（进服第一刻各写一次）；`deathCount`、`playerKillCount`、`totalKillCount`、`teamkill.<颜色>`、`killedByTeam.<颜色>` 在玩家死亡和击杀时照 `ServerPlayer.die` / `awardKillScore` 加分。
  统计类准则照 `ServerPlayer.awardStat` / `resetStat` 跟着 Bamboo 已经在记的统计走：`minecraft.mined:<方块>`、`minecraft.crafted|used|broken|picked_up|dropped:<物品>`、`minecraft.killed:<实体>`（致命一击来自玩家）、`minecraft.killed_by:<实体>`，以及 `minecraft.custom:` 里已接的条目：全部 `_one_cm` 移动距离、`jump`、`drop`、`damage_dealt`、`deaths`、`mob_kills`、`player_kills`、`fish_caught`、`talked_to_villager`、`traded_with_villager`、`leave_game`、`play_time`、`total_world_time`、`time_since_death`、`time_since_rest`、`sneak_time`、`sleep_in_bed`、`sleep_in_straw_bed`、`tune_noteblock`、`play_noteblock`、`damage_taken` / `damage_absorbed` / `damage_resisted`（受伤玩家自己的三项，抗性照官方 `getDamageAfterMagicAbsorb` 先于保护附魔、按 `damage * absorb / 25` 算）、`animals_bred`、`raid_trigger` / `raid_win`、`enchant_item`、`bell_ring`（玩家右键敲响）、`play_record`、`pot_flower`、`eat_cake_slice`、炼药锅一族（`fill_cauldron` / `use_cauldron` / `clean_armor` / `clean_banner` / `clean_shulker_box`）、`interact_with_lectern` / `interact_with_campfire`，工作方块交互一族（`interact_with_crafting_table` / `furnace` / `blast_furnace` / `smoker` / `brewingstand` / `stonecutter` / `smithing_table` / `loom` / `grindstone` / `anvil` / `cartography_table` / `beacon`），以及容器交互一族（`open_chest` / `trigger_trapped_chest` / `open_barrel` / `open_enderchest` / `open_shulker_box` / `inspect_hopper` / `inspect_dispenser` / `inspect_dropper`）。容器统计照官方各 `useWithoutItem` 里紧跟 `openMenu` 的 `awardStat`：空手右键、`menu_shape` 的守卫（上方没有红石导体压着、箱子上没有坐着的猫、潜影盒盖子打得开、方块实体存在）通过就记，陷阱箱记 `trigger_trapped_chest`、铜箱仍记 `open_chest`、投掷器记 `inspect_dropper`；锁是在 `createMenu` → `canOpen` 里查的，锁住打不开菜单但官方 `awardStat` 已执行，所以锁住也记；旁观者走 `getMenuProvider` 分支，不记。每项统计用定长表按注册表 ID 存，`present` / `dirty` 位图标脏，进服 `markAllDirty`，`REQUEST_STATS` 时按官方 `ServerStatsCounter.sendStats` 批量发累计值；`players/stats/<uuid>.json` 按官方 `toJson` 格式与 `DataVersion` 写盘、进服读回。
  **统计的已知限制**：官方 `ServerStatsCounter.parse` 会跑 DataFixer（默认版本 1343），Bamboo 没有 DataFixer，旧 `DataVersion` 文件直接照收。玩家伤害生物时，抗性挡掉的伤害计入 `damage_dealt_resisted`，吸收血量挡掉的伤害计入 `damage_dealt_absorbed`，两项均按十分之一点四舍五入，同时更新对应的计分板目标。骑炽足兽移动已计入 `strider_one_cm`。`damage_blocked_by_shield` 和不死图腾的 `used` 已接（见「盾牌和不死图腾」）。容器开合的守卫照 `isChestBlockedAt`：双箱任一半上面压着红石导体或坐着猫（`isInSittingPose`）就开不了，坐着的猫挡住玩家开箱，比较器读到 0。玩家离线时分数保留，别人侧边栏上仍能看到。
  目标只有被 `setdisplay` 显示出来时才给客户端发 `set_objective` / `set_display_objective` / `set_score`，进服时会补发正在显示的目标、全部分数和全部队伍。
  `/team` 支持 `list|add|remove|empty|join|leave|modify`（`displayName`、`color`、`friendlyFire`、`seeFriendlyInvisibles`、`nametagVisibility`、`deathMessageVisibility`、`collisionRule`、`prefix`、`suffix`），
  队伍颜色、前后缀会用在聊天显示名和命令反馈里；Tab 列表的 `display_name` 和官方一样是空的（`ServerPlayer.getTabListDisplayName` 返回 null），客户端按队伍自己画名字。
  `/bossbar` 支持 `add|remove|list|set (name|color|style|value|max|visible|players)|get (value|max|visible|players)`，
  玩家加入、离开和重连按官方 `ServerBossEvent` 发 add/remove 包。命令反馈用官方翻译键，`send_command_feedback` 照旧管自己的系统消息。
  `/trigger <目标> [add|set <值>]` 照官方 `TriggerCommand`：不要权限等级，只有玩家能用；目标要是 `trigger` 准则，并且这名玩家的分数先被 `/scoreboard players enable` 解锁，用一次就重新上锁；补全只列出自己已解锁的目标。
  选择器的 `scores=` 和 `team=` 能查计分板；`/scoreboard players` 和 `/team join|leave` 里的选择器也能选非玩家实体，记分板名字是它的 UUID，选不到实体报 `argument.entity.notfound.entity`。
  队伍规则接进了游戏逻辑：`friendlyFire` 关掉时同队玩家互相伤害不到（`ServerPlayer.hurtServer`；近战照官方仍出手、只播 `nodamage`；箭和长矛的刺击 / 冲锋直接穿过队友（`AbstractArrow` / `PiercingWeapon.canHitEntity`），这几处同时也按 `pvp` 规则判；驯服的狼不打主人伤害不到的玩家）；`Entity.doTeamsAllowDamage` 也管爆炸对实体的伤害（来源是 TNT / 苦力怕本体，击退照给）、史莱姆和河豚的接触伤害；死亡消息和 `player_combat_kill` 里的玩家名、生物名照 `Player` / `Entity.getDisplayName` 套上队伍的前后缀和颜色；船的推挤和拉生物上船照 `EntitySelector.pushableBy` 判 `collisionRule`；`deathMessageVisibility` 照 `ServerPlayer.die` 决定玩家死亡消息发给谁（`always` 全服、`hideForOtherTeams` 只发给同队的其他人、`hideForOwnTeam` 只发给不在这一队的人、`never` 不发；死者自己的死亡界面不受影响，全局 `show_death_messages` 规则照旧先判）；`collisionRule` 照 `EntitySelector.pushableBy` 管生物推生物、推玩家和推矿车（矿车推实体原来就按它判）。`seeFriendlyInvisibles` 和 `nametagVisibility` 只有客户端用，随队伍包同步。
  `mc-bamboo-vanilla scoreboard-oracle java` 在官方假世界里跑整条命令和 `ServerPlayer.awardStat` / `resetStat` / `awardKillScore` / `Player.killedEntity`、`Entity.doTeamsAllowDamage`、`EntitySelector.pushableBy`，逐题比反馈和整张计分板。
  已知限制：统计和击杀的加分通常在玩家阶段末尾交给主控，同一刻里 `set_score` 包的先后可能和官方不同。创建计分目标前先按原有目标结算，新增目标不会收到更早的加分。被玩家杀死的生物以 UUID 取得凶手队伍颜色对应的 `killedByTeam.<颜色>` 分数。非玩家实体被销毁时，`Scoreboard.entityRemoved` 清除它的全部分数和队伍成员资格；卸载和换维度保留这些记录。玩家、船和生物会互相推挤。船按外扩碰撞箱和脚底高度筛选玩家，玩家移动后再按临时落点检查接触。`player_event_boat_push_` 的四题逐刻核对船位和玩家速度，另有 `player_event_mob_push_player`。死亡消息里的具名生物显示队伍格式和实体悬停信息。攻击者和摔落助攻者仍在场时按死亡时的队伍显示名字，已离场时沿用受击时记下的名字。被击杀生物的队色分数、销毁与卸载后的分数及成员资格均有官方对拍。`/trigger` 的真实返回值（`add` / 无参是加分后的新分数，`set` 是写入值）经
  `feedback::set_result` 交给 `execute store result`（官方 `CommandResultCallback`），`execute-oracle` 加了 3 道整命令对拍；
  分叉链上「每个分支各回调一次、最后一次写入赢」、失败分支的 `onFailure()` 写 0 都按官方。
- 服务器管理命令：`/op`、`/deop`、`/ban`、`/ban-ip`、`/banlist`、`/pardon`、`/pardon-ip`、`/whitelist`、`/stop`、`/setidletimeout`、`/transfer`、`/version`。
  命令树（节点名、参数解析器和属性、`executable`、权限）和官方数据生成器的 `commands.json` 逐节点一致，`/version` 要等级 2、`/stop` 要等级 4，其余要等级 3。
  四份名单文件在服务器目录（命令行版是当前目录或 `--server-dir` 指定的目录，桌面版是 APP 数据目录的 `server/`）：`ops.json`、`banned-players.json`、`banned-ips.json`、`whitelist.json`，档案缓存 `usercache.json` 也在这里（嵌入用法 `ServerConfig::default()` 没有服务器目录，档案缓存只留在内存里）。启动时读一次，命令改完按官方 `StoredUserList.save` 写回：pretty-printed JSON 数组、字段顺序和官方 `serialize` 一致、没有原因的封禁不写 `reason`、字符串照 Gson 的 HTML 安全转义、末尾不换行；条目先后照官方 `HashMap` 的遍历顺序（桶数组随条目增长、删了不缩，`/banlist` 和 `/whitelist list` 也按这个顺序）。`mc-bamboo-vanilla admin-lists` 用同一份加删脚本和官方 `UserBanList` / `IpBanList` / `ServerOpList` / `UserWhiteList` 逐字节对拍四份文件，再互相读对方的文件存一遍。Bamboo 先写临时文件再改名，比官方直接覆盖安全。世界线程只持有内存里的权威副本，写盘和 `/whitelist reload` 的读盘在连接层的专门线程上，世界线程不做 IO。
  `/op`、`/deop` 改完立刻给在线的当事人重发权限等级（`entity_event` 24–28）和他用得了的整棵命令树；`/op` 新加的等级按 `server.properties` 的 `op-permission-level`（默认 4，夹在 0..=4）。`/ban` 和 `/ban-ip` 当场踢人，登录时按官方 `PlayerList.canPlayerLogin` 的顺序（玩家封禁 → 白名单 → IP 封禁）拒绝并给出带原因和到期时间的翻译文本；连接层检查完、世界线程处理 `Join` 时再按权威副本复查一次。封禁项里的 `created` 和有期限的 `expires` 按各自时刻的服务器本地偏移写成 `yyyy-MM-dd HH:mm:ss Z`，到期判断使用时间戳。
  `/whitelist` 有 `on`、`off`、`add`、`remove`、`list`、`reload`。`reload` 的读盘在连接层线程上，结果下一 tick 才被世界线程采用（官方同步读盘后立刻生效，这是世界线程不做 IO 的代价）；成功消息在发出读盘请求时立刻回给命令来源。`white-list` 运行时由 `on|off` 改、重启恢复 false（官方会写回 `server.properties`；Bamboo 会原样保留这个文件里的 `white-list`，但不读它也不存档：官方 26.3 的默认值是 `true`，接上会把现有服务器目录里的非 OP 玩家全挡在外面，等用户决定）；`enforce-whitelist` 读 `server.properties`（官方默认 false），打开后 `on` / `remove` / `reload` 会踢掉不在名单上的在线玩家。OP 不受白名单限制。
  `/stop` 发 `commands.stop.stopping` 之后走现有关服流程，世界线程给所有玩家发 `multiplayer.disconnect.server_shutdown` 再退出，服务端随世界线程结束。`/setidletimeout` 的单位是分钟，0 关闭，初值来自 `server.properties` 的 `player-idle-timeout`，命令改完写回这个文件（官方 `DedicatedServer.setPlayerIdleTimeout`；不读配置文件的嵌入用法不写）；空闲判断照官方 `ServerGamePacketListenerImpl.tick`，调用 `resetLastActionTime` 的处理器都接上了：聊天、命令、按键输入、玩家指令、挥手、换快捷栏、破坏、右键方块和物品、容器点击和按钮、配方书摆料、告示牌、客户端指令、位移，攻击实体（客户端加载完、不是旁观者）、右键实体（客户端加载完）和旁观者附身。
  `/transfer` 发 `ClientboundTransferPacket`（主机名、端口，默认 25565），`/version` 按官方 `VersionCommand.dumpVersion` 的行序打印；版本信息用 `mc-bamboo-data` 的常量，`series`、`build_time`、两个 `pack_version` 按 26.3 官方 `version.json` 固定，测试会读官方 jar 逐个对照。
  名字参数用官方 `GameProfileArgument`：`@` 开头按玩家选择器解析，在线玩家按名字解析；离线模式不在线的名字用官方 `UUIDUtil.createOfflinePlayerUUID`（`OfflinePlayer:<name>` 的 MD5）。正版模式按官方 `CachedUserNameToIdResolver` 维护一份名字到 UUID 的缓存。加入服务器或查到档案时记下，一个月后过期，照官方格式（紧凑 JSON，`uuid` / `name` / `expiresOn`，最近用过的 1000 条在前）存进服务器目录的 `usercache.json`，开服读回，写盘同样在连接层的名单线程上；在线玩家查不到时先查这份缓存（过期的删掉当查不到），未命中时由连接层查询档案服务，查询失败报 `argument.player.unknown`。首次查询需要发现服务地址。查询期间管理命令会等待结果，等待上限为连接和读取超时之和的两倍。`ban-ip` / `pardon-ip` 的 target 是 IP 或在线玩家名（用连接层报来的对端 IP）。
  `/save-all [flush]`、`/save-on`、`/save-off` 按官方消息和权限等级 4 实现，见「存档」一节
  （成功消息在本次保存的 IO 栅栏回执后才发，差异记在已知限制里）。`/ban-ip` 的 `commands.banip.info` 照官方 `EntitySelector.joinNames` 用灰色 `", "` 连接各人的显示名；`/version` 的 `build_time` 照 `Date.toString()` 按服务器本地时区显示，使用构建日期当天的时区缩写。
  控制台命令（照官方 `DedicatedServer` 的 "Server console handler" 线程）：命令行版起一条
  单独的线程读 stdin，每行当作服务器控制台的命令，经 `Inbound::ConsoleCommand` 交给世界线程
  执行，世界线程从不读 stdin。来源是官方 `CommandSourceStack` 的服务器来源：名字 `Server`、
  权限 4、不是世界里的实体；`broadcast-console-to-ops` 按 `server.properties`（默认 true）
  决定反馈要不要广播给在线 OP，反馈打进日志（官方 `MinecraftServer.sendSystemMessage`）。
  `/stop` 走同一条关服流程，所以控制台 `stop` 和客户端 `/stop` 都能正常关服并存盘。
  控制台反馈和 `log_admin_commands` 那一行照官方 `MinecraftServer.sendSystemMessage` 记成
  `System chat: <纯文本>`，翻译键按专用服务端自带的英语语言表展开（如 `System chat: [Kitten: Set the time to 1000]`）。
  已知限制：控制台来源不是世界里的实体，无参 `/kill` 这类要实体的命令按官方报
  `permissions.requires.entity`，只收玩家的 `@s` 等报 `permissions.requires.player`；坐标类命令以世界出生点方块的左下角为执行位置（官方
  `MinecraftServer.createCommandSourceStack`），绝对坐标照用、`~` / `^` 也从这个位置算；
  桌面端是 GUI，不起读 stdin 的线程；
  Windows 后台起的原生进程没有可用 stdin，控制台线程读到 EOF 就退出，`tools/probe.sh`
  因此用客户端 `/stop`，有真实控制台/管道时往 stdin 写 `stop` 一样能关服。
- 管理服务器（`server.properties` 的 `management-server-*` 和 `status-heartbeat-interval`，官方
  `net.minecraft.server.jsonrpc`）：WebSocket 上的 JSON-RPC 2.0，认证、错误码、参数规则和通知照官方字节码，
  官方 OpenRPC 文档（`json-rpc-api-schema.json`）里的方法全部注册，`rpc.discover` 回这份文档原文。
  名单和世界相关的调用在主控刻边界执行，人数上限、MOTD 等连接层设置就地改并写回 `server.properties`。
  按 UUID 查在线玩家和本地档案缓存。正版模式按名查找时可向档案服务查询。细节见 `docs/configuration.md`。
- `/fetchprofile name|id|entity` 照官方 `FetchProfileCommand`：结果带复制档案、给头颅、召唤人偶、复制文本四个按钮。
  `entity` 读玩家和人偶自己的档案；`name` / `id` 官方问 Mojang 档案服务，Bamboo 只查在线玩家和本地档案缓存，
  找不到时照官方回 `commands.fetchprofile.name.failure` / `id.failure`。
- `/debug start|stop`、`/perf start|stop`、`/jfr start|stop` 的命令树和权限照官方 `commands.json`。
  `/debug` 照 `MinecraftServer.TimeProfiler` 量墙上时间和刻数；`/perf` 录最多 10 秒，停下后在服务器目录的
  `debug/profiling` 下写 zip 报告，文件名照官方，内容是 Bamboo 自己的每刻间隔，不是官方采样器的格式。
  Bamboo 不在 JVM 上，`/jfr` 照官方「记录器没在录」的路径失败。`/debug function` 照官方
  `DebugCommand.Tracer` 追踪函数里的命令、调用、返回值、消息和错误，追踪文件在后台线程写进服务器目录的
  `debug/debug-trace-<时间>.txt`；不存档的世界没有服务器目录，照官方建文件失败的分支回 `traceFailed`。
  会改组件的函数只记下「要设置什么」的 JSON，不写真正的组件字节。
  做完的函数：`exploration_map`（由调用方提供定位及建图服务；未提供时保留输入物品）、`set_count`、`set_item`、`set_components`、`apply_bonus`（三种公式）、`copy_state`、`discard`、`explosion_decay`、`filtered`、`limit_count`、`set_damage`、`set_enchantments`、`set_instrument`、`set_ominous_bottle_amplifier`、`set_potion`（只写药水 id）、`set_stew_effect`、`enchant_randomly`、`enchant_with_levels`、`enchanted_count_increase`、`furnace_smelt`、`set_name`。
  本期补齐自定义数据、属性、名称与组件复制、容器内容、容器战利品表、描述、玩家头、旗帜、随机染色和随机药水、烟花、书本、提示框及自定义模型数据的求值。包括 `set_custom_data`、`set_attributes`、`copy_name`、`set_contents`、`modify_contents`、`set_loot_table`、`set_lore`、`fill_player_head`、`copy_custom_data`、`set_banner_pattern`、`set_random_dyes`、`set_random_potion`、`set_fireworks`、`set_firework_explosion`、`set_book_cover`、`set_written_book_pages`、`set_writable_book_pages`、`toggle_tooltips` 和 `set_custom_model_data`。`copy_components` 可读调用方提供的方块实体、实体和工具组件。
  `score`、`storage`、`environment_attribute` 和 `environment_attribute_check` 接受世界视图的数据；`storage` 按 NBT 路径只取唯一的数值标签。`slots` 支持实体装备槽和分组，其余可由世界视图提供；战利品表标签和命名物品修饰器也由世界视图提供。官方导出的 1447 张表不使用这些数据源，71 处 `copy_components` 都读方块实体。
  世界侧 `LevelView` 从当前数据代取战利品表标签、命名修饰器、槽位来源、计分板和命令存储。
  命令、掉落、钓鱼共用天气、昼夜、月相、群系和村民作息等属性，位置属性缺少坐标时用缺省值。
  槽位来源可按范围、标签、筛选和上限读取已捕获的实体槽位、方块实体内容和嵌套容器。省略来源的范围读调用方传入的独立容器，命令的槽位来源参数会传；上限和筛选按从内到外的顺序作用，空槽也占上限。`/loot` 的箱子目标和官方一样不传，范围为空。
  `set_name` 和 `set_lore` 在玩家命令上下文中使用命令文本解析。分借掉落和离表实体可用选择器读本岛的
  其他实体，也可读分数、来源 NBT 和命令存储，NBT 指向的动态文本按官方的解析次数上限继续解析。其他岛的实体看不到，
  选择器里的 `predicate` 和 `advancements` 条件在这条路径上未接。
  收纳袋的 `set_contents` / `modify_contents` 按插入顺序合并同类物品并截断超出容量的部分。
  `copy_custom_data` 可写入带下标、通配及复合筛选的列表路径，方块实体来源按需捕获破坏前的类型、坐标和存档数据。
  `fill_player_head` 按需读取玩家 UUID、名字和皮肤属性。`copy_components` 的工具来源、追加属性和容器等
  读改写函数会读取输入物品的补丁和原型组件。`copy_name` 从没有名字的可命名对象复制时会清除旧名字，缺少来源时保留。
  环境属性包含床规则（含提示文本和两个缺省为假的标志）和刷怪表（官方按对象身份比较，独立解码的值总不相等），
  视听属性按维度、群系、时间线和天气逐层叠加，缺坐标时取缺省值。`pack-loot` 另有一遍雷雨场景，比较天空光照等级、光照系数、星星亮度和蜜蜂归巢。颜色属性是未量化的浮点向量，经过时间线或天气混合后和十六进制写法的期望值两边都不会相等。游戏测试环境用 `timeline_attributes` 追加的时间线层只作用于玩法属性，不作用于条件里查的视听属性。
  分借掉落时讲台的方块实体数据带书和页码。自定义数据另存带类型的复合标签，连续合并、存储复制和直接写入都保留
  SNBT 的数值宽度和三种数组类型；其余组件仍按 JSON 表示。药水标签可用性取决于已导出的注册表标签。
  条件 `entity_scores` 照官方 `EntityHasScoreCondition`：没有实体、目标不存在或实体在目标下没有分数都判假。
  实体谓词补上了 `effects`（`MobEffectsPredicate`，非生物判假）、`nbt`（`NbtUtils.compareNbt` 的部分匹配）、
  `team`、`type_specific/lightning`（不是闪电判假）和 `type_specific/player`（不是玩家判假；等级、饥饿、
  游戏模式、进度、统计、配方、`looking_at`、`input`），求值顺序按官方 `PREDICATE_TYPE_ORDER`
  （载具 / 乘客 / 目标 / 闪电 / 玩家靠后，NBT 最后）；位置谓词补上了 `fluid`（`FluidPredicate`：流体集合 +
  `falling` / `level` 属性）和 `structures`（游戏侧 `LevelView::structure_with_piece_at` 按
  `StructureManager.getStructureWithPieceAt` 复用世界生成的结构起点/结构件数据）。
  实体子谓词 `minecraft:slots`（`SlotsPredicate`）也接上：范围名查官方导出的 `SlotRanges` 表，
  按 `SlotProvider.getSlot` 逐格比 `ItemPredicate`。这些谓词要的数据由调用方给：`/execute if predicate`
  给了效果、NBT（非玩家实体）、队伍、积分板、玩家的等级 / 饥饿 / 游戏模式 / 进度、流体、
  槽位、天空可见 / 亮度（区块光照表）、世界时钟、营火烟雾、九类玩家统计和已知配方；
  `/execute if predicate` 的玩家视图还给了 `is_flying`（含创造飞行）、`is_swimming`、
  `getKnownMovement` / `fallDistance`、四格盔甲槽、最近一次 `Input` 按键位和玩家 NBT
  （官方 `NbtPredicate.getEntityTagToCompare`：玩家存档的根标签去掉 `DataVersion`、补上 `SelectedItem`，
  骑乘时的 `RootVehicle` 不写）；`/data get entity` 和文本组件 `nbt` 对玩家也读这一份。
  生物死亡（攻击者、最近伤害的玩家）、开箱解包和宝库这些掉落路径的玩家视角和命令谓词共用同一份，
  包内条件引用队伍、玩家背包或视线时，按当前计分板、槽位和 100 格视线查询。已拆借的方块操作读取玩家自己的光标，无法读取其他打开菜单的光标。
  `NbtPredicate` 按官方 `TagParser.LENIENT_CODEC` 也接受 JSON 对象形式（不只是 SNBT 字符串）。
  `/execute if predicate` 的玩家 `looking_at` 照官方打 100 格实体射线（`AABB.clip` 取最近、排除旁观者）再查
  `hasLineOfSight`（128 格内 `COLLIDER` 方块射线），谓词里写了 `looking_at` 时给视角树里每名玩家（来源、载具、乘客、
  `targeted_entity`）各打一次；`targeted_entity` 读生物的 `Mob.target`。`stepping_on` / `movement_affected_by` /
  `flags.is_in_water`：世界实体读自己记的 `mainSupportingBlockPos` 和 `wasTouchingWater`；玩家不存支撑方块，
  按 `checkSupportingBlock` 的规则现算（掉落路径的玩家视角同样有这三项）。
  掉落表有玩家来源时也能读取该玩家的实时统计。
  掉落和钓鱼读取本维度的天空光、局部亮度、世界时钟和已交付的结构件。`location_check.structures` 可用直接键和结构标签。
  死亡生物和钓鱼浮漂按实体自身的 UUID 查队伍和分数，支持通用 NBT、脚下方块、移动和入水条件。
  视线目标可以继续嵌套载具、乘客、攻击目标和视线，按谓词引用的方向捕获，最多四层。
  尚缺实体已离开查询范围时的攻击者详细数据。
  求值顺序按官方 `PREDICATE_TYPE_ORDER`（实体类型最先，载具 / 乘客 / 目标 / 闪电 / 玩家靠后，NBT 最后），
  同档内按解码顺序求值。数据包使用 JSON 键序，内联 SNBT 使用 `CompoundTag` 的哈希桶顺序。
  `execute-oracle` 里 66 条 `if predicate` 整命令（实体类型、效果、NBT、队伍、闪电、玩家、`entity_scores`、
  流体、群系、结构、`slots`）和官方逐条一致，另加了一道乘客谓词整命令。
  命令用的按名随机序列存进 `random_sequences.dat`，`salt`、`includeWorldSeed`、`includeSequenceId` 由 `/random reset` 改；方块掉落、容器战利品等用的是每座岛一份的序列，不存档。默认特性集下，官方拆堆前的 `isItemEnabled` 对全表都为真，掉落对拍会检查这一前提。乘客谓词现在遍历 `Entity.getPassengers()` 的全部乘客（`EntityView::passengers` 由骑乘树填满），`execute-oracle` 加了一道乘客谓词整命令。
- 工作台（含玩家物品栏里的 2×2）、合成器、切石机、锻造台、熔炉、高炉、烟熏炉、酿造台、织布机、
  砂轮、附魔台、铁砧和制图台已经接上菜单。
  合成、烧炼、切石、锻造、酿造、织布和砂轮会查配方或组件。纹饰、染色、药水、烟花、书复制、修复、盾牌装饰、
  旗帜复制、地图放大和装饰罐会写上组件。配方书点配方（`place_recipe`）见「配方书」一段。
  铁砧按 `AnvilMenu.createResult` 算修复、合并附魔、改名和 `cost`，按 `rename_item` 改名字（过滤非法字符、
  最多 50 个 UTF-16 码元、空名字去掉自定义名）；生存模式取出结果会从玩家随机源取一次、按 12% 概率损坏铁砧（anvil → chipped → damaged → 消失；创造模式照 `hasInfiniteMaterials` 不取数也不损坏）、
  发 1029 或 1030 事件，并保留朝向。经验等级按官方判定：生存模式要 `level >= cost` 才取得出结果、
  取出后扣 `cost` 级，创造模式不扣等级也不受 40 级上限限制。铁砧改名按官方规则只校验字符和长度，不调用外部文本过滤服务。打开铁砧时记录 `interact_with_anvil`，取出结果不另记专用统计。
  制图台按 `CartographyTableMenu` 收带 `map_id` 的地图和纸 / 空地图 / 玻璃板，真实世界直接查 `MapStore`（找不到对应地图数据时照官方 `setupResultSlot` 直接返回不碰结果格）：
  复制（`map` → 两份，共享 `map_id`）、放大（`paper` → `MAP_POST_PROCESSING=SCALE`，取出时剥离组件并分配新 `map_id` 与 `scaled()` 数据）
  和锁定（`glass_pane` → `LOCK`，取出时分配新 `map_id` 与 `locked()` 数据），同时保留菜单 oracle 假世界的逐槽对拍。取结果按 `lastSoundTime` 同刻只发一次 `ui.cartography_table.take_result`。
  附魔台按 `EnchantingTableBlock.BOOKSHELF_OFFSETS` 数书架，用 `enchantmentSeed` 和生成的附魔表算三个
  `costs`、`enchantClue`、`levelClue`（共 10 个数据槽）。每名玩家进服时有一个附魔种子，附魔成功后按
  `onEnchantmentPerformed` 换新种子；选第 0/1/2 项会扣青金石、扣等级、写附魔、播
  `block.enchantment_table.use`（音调从 `level.random` 取一次）。生存模式按真实经验等级判定并扣级，
  创造模式不扣等级；成功附魔会增加 `enchant_item` 统计。
  织布机按 `LoomMenu` 列图案：空的图案槽用 `minecraft:no_item_required`，图案物品用 `provides_banner_patterns`。
  结果在 `banner_patterns` 上加一层。`slotsChanged` 把层数卡在 6；按钮包本身不检查这个上限，
  已经有 6 层时再发一次按钮可以写出第 7 层，下一回格子变化才会把结果清掉。取出结果只消耗旗帜和染料，不消耗图案物品。
  取出结果时照 `LoomMenu$6.onTake` 在方块中心放 `ui.loom.take_result`（同一刻只放一次）；切石机同样放 `ui.stonecutter.take_result`，锻造台发 `levelEvent(1044)`。
  砂轮去掉非诅咒附魔，两件同种物品按官方公式合并耐久，并写上 `repair_cost`。
  附魔组件按网络和输入顺序保存，不是官方 `Object2IntOpenHashMap` 的哈希顺序。
  在世界上取出结果时，经验先从 `level.random` 取 `nextInt`，再按 `ExperienceOrb.award` 每次拆分取一次 `nextInt(40)`，
  在砂轮中心生成经验球，最后发 `levelEvent(1042)`。经验球自己的随机源不碰 `level.random`。
  菜单重放用的是 `ContainerLevelAccess.NULL`，不取这些数，也不发这个事件。
  熔炉和酿造台自己 tick：燃料、进度、`lit` 或 `has_bottle_*`、比较器输出都在。
  tick 期间方块实体不在表里。比较器要读熔炉或酿造台时先排进队列，实体放回去之后按请求顺序再读，所以熔炉点着的那一刻比较器读到的是点燃之后的物品。
  熔炉 tick 里的 `setChanged` 在消耗燃料、烧完一格、`lit` 变化时发出；酿造台在补燃料、每个酿造刻、开始酿造时发出。
  熔炉格子的 `setItem` 只有原料格换成另一种物品才通知比较器，`removeItem` 拿走东西才通知，漏斗把吸不走的燃料或产物放回去不再次通知。
  方块 oracle 不跑熔炉和酿造台的 ticker，和官方假世界一样。
  燃料时间来自物品的 `cooking_fuel` 组件（26.3 没有 `FuelValues` 这张表）。
  每烧成一件记一次配方（存档 `RecipesUsed`，配方 ID → 次数）。取出烧炼产物时按官方 `awardUsedRecipesAndPopExperience`：
  每条配方 `次数 × 经验` 取整、小数部分按世界随机源的 `nextFloat` 进位，在玩家脚下按 `ExperienceOrb.award` 拆成经验球；
  再把这些配方记进玩家的服务端配方书（新配方触发 `recipe_unlocked` 并发 `recipe_book_add`），逐条触发 `recipe_crafted`（带熔炉的三格），最后清空。
  熔炉被挖掉时在方块中心给经验，不解锁配方；漏斗抽走产物不给。多条配方时官方按身份哈希表的顺序取数，
  Bamboo 按烧成的先后，经验球的取数顺序可能不同。菜单里放不回物品栏的余物按 `Player.drop` 生成掉落物。
  `machine` 对拍比烧完之后存盘里的 `RecipesUsed`、取出时的经验球和世界随机源。
  菜单把格子写回熔炉或酿造台之后通知一次比较器（官方是每个格子的 `setChanged`，这里合并到写完）。
  架子的玩家交换照 `ShelfBlock.useItemOn`：没通红石时手里那一堆和点中的一格对换（创造模式往空格放时手里留一份），
  通了红石时这一排架子和快捷栏末尾几格整排对换；每次写入都按 `setChanged(event)` 发游戏事件、放 `block.shelf.*` 音效，
  并 `sendBlockUpdated` 重发方块实体数据（漏斗、投掷器改架子时也发），架子上的东西客户端画得出来。
  营火按 `campfire_cooking` 烧四格食物。点着时进度每刻加一，到时间按 `Containers.dropItemStack` 的取数顺序生成物品实体。熄灭时进度每刻减 2，不低于 0。被水或能扑灭营火的物品熄灭时食物留在格子里，26.3 的 `douse` 不往外掉。
  营火没有比较器输出；格子里有东西的烧炼刻仍会 `setChanged`，通知旁边的比较器。
  营火存档保留 `Items`、`CookingTimes` 和 `CookingTotalTimes`，客户端的 `getUpdateTag` 只有 `Items`。
  同刻多格烧完时每格各发一次方块变化游戏事件，区块按坐标去重，只广播一次最终标签。不查 `isItemEnabled`。
  物品上的 `container` 组件不会在放下时灌进营火。漏斗不能存取营火。
  铲子扑灭先发 `levelEvent(1009)`，再照 `douse` 以玩家为源发 `BLOCK_CHANGE`，再灭掉，再按 `hurtAndBreak(1)` 扣耐久（创造模式不取耐久附魔的随机数）。
  被水浇灭时先放 `entity.generic.extinguish_fire`，再无源发 `BLOCK_CHANGE`。放上食物以放的人为源、每烤好一格无源，
  各发一次带营火状态的 `BLOCK_CHANGE`；放上食物记 `INTERACT_WITH_CAMPFIRE`。烟雾粒子在客户端（`particleTick`），服务端不发。
  `oracle --only campfire` 10000 例只剩 1 例猪灵刷怪蛋的环境音随机（改动前 99 例，98 例是这几个 `BLOCK_CHANGE`）。
- 幽匿与监守者（本轮接入）：游戏事件注册表、按岛登记的监听者表和振动系统（选择器、飞行延迟、
  频率表、羊毛遮挡）已接进世界；幽匿感测体和校频幽匿感测体是真的振动监听者，能激活、给红石强度和比较器
  频率、冷却、共鸣，逐刻对拍覆盖激活 / 羊毛遮挡 / 冷却 / 校频过滤，加了两只感测体到发声点距离不同的
  投递顺序场景。幽匿尖啸体听感测体激活发出的 `sculk_sensor_tendrils_clicking`（源是玩家才响应），能警告
  玩家、置 `shrieking` 状态并给附近玩家黑暗。站在尖啸体上也会触发（`SculkShriekerBlock.stepOn`，潜行和
  游戏模式都不看，旁观者没有物理不触发）：玩家自己，生物看控制它的玩家，船看第一位乘客，射弹看主人，
  掉落物看扔出者；尖叫发出的 `shriek` 游戏事件以这名玩家为源。黑暗照
  `MobEffectUtil.addEffectToPlayersAround`：只给生存 / 冒险、和源不同队、离中心严格小于半径的玩家，
  不显示粒子和图标，已有黑暗剩不到 200 刻才续；复位那一刻 `tryRespond` 会再看一次 `canRespond`
  （尖叫途中改成和平就不召唤也不给黑暗）。`mob-oracle --only sculk_shrieker_step_on` 11 个 230 刻
  逐刻场景（普通 / 潜行 / 创造 / 旁观 / 腾空 / 玩家放置 / 和平 / 冷却中 / 已警告两次 / 已在尖叫 /
  尖叫途中改和平），比尖叫状态、两边的警告等级、冷却、黑暗、3007 世界事件和事件源；`WardenSpawnTracker` 的警告等级累积、200 刻冷却和 12000 刻
  衰减已实现。玩家文件的 `warden_spawn_tracker` 能双向编解码（坏值照官方 `TagValueInput.read` 取部分结果），运行中的警告等级随玩家存档、重生保留；追踪器在世界的实体阶段推进，早于方块实体阶段的尖啸警告，和官方 `ServerPlayer.tick` 同位，警告那一刻结束时存下的是 0 刻 / 200 刻冷却。警告到 4 级时按 `SpawnUtil.trySpawnMob` 的 20 次取点（±5 水平、+6 抬升、
  `ON_TOP_OF_COLLIDER` 找脚下完整顶面）召唤监守者；`checkSpawnRules` / `checkSpawnObstruction`
  （含 `noCollision` 生成盒）也照官方；`Warden.finalizeSpawn(TRIGGERED)` 在监守者脚下格心放一声 `entity.warden.agitated`（音量 5、音高 1），之后 `SpawnUtil` 的 `playAmbientSound` 在 EMERGING 姿态下什么都不放、也不取音高随机数（之前误放成一声 `entity.warden.ambient`）；没召唤成才播按等级的回复音。
  幽匿催发体是活的方块实体：`ENTITY_DIE` 游戏事件把死者的基础经验转成电荷，`bloom`
  动画（`PULSE` 8 刻复位、两枚 `sculk_soul` 粒子、一声 bloom），`SculkSpreader` 逐刻
  推进电荷游标、把幽匿块 / 幽匿脉络铺开，`cursors` 用同一份 codec 存档往返。对拍
  `mob-oracle --only sculk_catalyst`：`sculk_catalyst_save` 存档往返，`sculk_catalyst_spread`
  一只僵尸死在旁边、逐刻比游标 / 方块变化 / 世界随机源，只差已知的三角函数表末位差。
- **监守者**：`MobType::Warden`（生命 500、移速 0.3、击退抗性 1、攻击 30、跟随 24、防火、
  不因距离消失）；`WardenAi` 的 8 个活动（CORE / EMERGE / DIG / IDLE / ROAR / FIGHT / INVESTIGATE / SNIFF）、
  两个传感器、15 个记忆和全部行为，含咆哮 / 嗅探 / 近战 / 音波 / 钻出钻入、愤怒管理
  （`AngerManagement` 按愤怒排序选目标、衰减、存档 `anger` 键）、黑暗光环、`CLIENT_ANGER_LEVEL`
  元数据；监守者自己是半径 16 的振动监听者（眼睛位置、`#warden_can_listen`），收到振动加愤怒并去调查；
  `/summon`、刷怪蛋、掉落 `sculk_catalyst` 都接上了；尖啸体 4 级警告按 `SpawnUtil.trySpawnMob`
  取点召唤，`finalizeSpawn(TRIGGERED)` 的记忆 / 姿态 / 随机取数照字节码。近战伤害、
  `sonic_boom` 伤害来源与 10 点穿墙伤害、音波沿射线从胸口附着点打到目标眼睛的一串
  `sonic_boom` 粒子、音波命中后按目标击退抗性缩放的额外 `push`、击退
  （`causeExtraKnockback` 把攻击者水平速度压到 0.6，再给受害者竖直 0.5 / 水平按攻击
  击退属性的第二下击退）、黑暗光环、心跳与按姿态变化的环境音、射弹拥有者分支
  （10 / 35 点愤怒与 `RECENT_PROJECTILE`）都已落地。`canTargetEntity` 的过滤
  （创造 / 旁观、无敌、世界边界、不是另一个监守者）也已接上。`mob-oracle --only warden` 覆盖召唤后钻出、听振动去调查、嗅探、发怒咆哮、近战、
  音波、无目标钻回地下、射弹与重复射弹、音波把一只僵尸击飞、以及 `anger` / `listener`
  的存档往返，共 16 个逐刻场景和 2 个存档场景。逐刻比姿态、愤怒、大脑、坐标 / 速度 / 朝向、
  两种随机源、玩家血量与效果、近战打中那一刻发给玩家的速度包、被音波击飞的生物速度。
  读档、召唤后钻出、钻回地下和对玩家发射音波的场景还比较声音参数。读档后每 20 刻先推进解析倒数，
  到期把可见的 UUID 转成嫌疑，再筛选目标、衰减愤怒。未解析的记录也衰减，2 降为 1 时仍保留一轮。
  `warden_resolve` 改坏读档解析可检出差异。
  **已知限制**：官方 `AngerManagement.conversionDelay` 的初值来自线程本地随机源，
  实际读档时解析起始相位可能不同，对拍分别固定为 0、1、2。尖啸体召唤时的激怒音只有单元测试（尖啸体对拍场景到不了 4 级警告，不走 `SpawnUtil`）；
  部分目标过滤以及碰撞推挤产生的速度变化没有专门的逐刻对照。
- **凋灵（本轮接入）**：`MobType::Wither` 注册进类型表（`ALL` 74 种），属性照 `WitherBoss.createAttributes`
  （300 血 / 0.6 移速与飞行速度 / 40 跟随 / 4 护甲）、尺寸 0.9×3.5、50 经验、`Invul` 存档键往返。
  **召唤**照 `WitherSkullBlock.checkSpawn`：玩家放下凋灵骷髅头时用 `CarvedPumpkinBlock.clearPatternBlocks`
  那套 `BlockPattern` 检测灵魂沙 / 灵魂土 T 形加三个头的图案（`^^^` / `###` / `~#~`），清 9 格发 2001 事件、
  更新邻居，按 `forwards` 轴摆位置和身体朝向、调 `makeInvulnerable`（220 刻无敌、血量 100、血条清零），
  给 50 格内玩家触发 `SUMMONED_ENTITY`；和平难度或高度不够不召唤。**实体行为**：`customServerAiStep`
  里无敌期每刻递减 `Invul`、每 10 刻回 10 血、进度按 `1 - invul/220` 推进，归零时以眼高为心发 7 格 `MOB` 爆炸
  并以 `globalLevelEvent` 全服广播 1023 号事件（协议包 `global=true`，不看距离）；之后按 `destroyBlocksTick`
  扫包围盒内非 `#wither_immune` 方块逐格 `destroyBlock` 发 1022 事件、
  每 20 刻回 1 血、血条进度按血量比更新。`aiStep` 接上追主目标的飞行速度和两个侧头朝 `DATA_TARGET_B/C`
  的折角插值（`rotlerp`）。`hurtServer` 挡下无敌期、溺水（`#wither_immune_to`）、另一个凋灵、
  `#wither_friends`（`#undead`）的伤害，半血（`isPowered`）时箭 / 风弹被弹开，放行前设 `destroyBlocksTick=20`、
  `idleHeadUpdates` 各加 3。`goalSelector` / `targetSelector` 照 `WitherBoss.registerGoals` 注册：无敌期
  `WitherDoNothingGoal` 占住 MOVE/JUMP/LOOK，之后是 40 刻一次的 `RangedAttackGoal`（追目标、盯住、每 40 刻射主头）、
  `WaterAvoidingRandomFlyingGoal`（`HoverRandomPos` / `AirAndWaterRandomPos` 挑空中落点）、看玩家、环顾；
  `HurtByTargetGoal` 和 `NearestAttackableTargetGoal<LivingEntity>` 用 `LIVING_ENTITY_SELECTOR` 排除 `#wither_friends`
  （亡灵），`randomInterval=0` 每刻索敌，凋灵会飞起来追目标。`aiStep` 的烟雾 / 实体效果粒子照字节码消耗实体随机源（每刻 9 次高斯、半血时每头一次
  `level.random.nextInt(4)`、无敌期再加 6 次高斯 + 3 次浮点）。死亡掉下界之星，`LivingEntity.createWitherRose`
  照字节码排在所有掉落命令之后：`mobGriefing` 且脚下方块是空气、且 `WitherRoseBlock.canSurvive`（走行为表
  `mayPlaceOn` 的 `#supports_wither_rose`）时种下玫瑰，否则按 `getX/getY/getZ` 的实体坐标掉玫瑰物品。
  **凋灵之首**：`WitherSkull` 是新的投射物实体，飞行照 `AbstractHurtingProjectile.tick`：
  `applyInertia` 每刻沿速度方向加 `accelerationPower=0.1` 再按惯性缩放（普通 0.95、蓝色危险 0.73、
  水中 `getLiquidInertia()=0.8` 并发 4 个气泡粒子），初速是归一化方向乘 0.1；构造用 owner 的朝向，
  `rotateTowardsMovement` 先把上一刻角度平移到目标角度的 `[-180,180)` 邻域再按 0.2 插值。命中路径复用风弹的
  `ProjectileUtil.getHitResultOnMoveVector` 加 `computeMargin`。命中实体造成 8 点 `wither_skull` 伤害
  （无 owner 时 5 点 `magic()`），目标被打死时 `owner.heal(5)`、存活时跑 `EnchantmentHelper.doPostAttackEffects`
  （遍历目标装备的 `POST_ATTACK` 附魔，已走通用框架，见「命中后附魔效果」）；命中即发 1 格 `MOB` 爆炸；
  蓝色头把非 `#wither_immune` 方块的爆炸抗性压到 0.8，能真的炸掉方块；普通难度挂 200 刻、困难挂 800 刻的
  2 级凋零（简单 / 和平不挂）。`DATA_DANGEROUS` 是同步元数据 index 8 的 BOOLEAN，蓝色头客户端可见。
  `RangedAttackGoal` 每 40 刻射主头（head 0，0.1% 概率蓝色），`customServerAiStep`
  里两个侧头按 `nextHeadUpdate` 索敌、空闲累计到 16 次朝随机点射蓝色头；每次发射先发 1024 号世界事件。
  存档写 `dangerous` 键。
  **验证**：`cargo test -p mc-bamboo-blocks -p mc-bamboo-game`、`cargo clippy --workspace --all-targets`、
  `cargo fmt --all --check` 全过；`mob-oracle java --show 2000` 267 处已知末位差（`frog_lily_41` 偶尔多约 206 行、
  复跑 `--only frog` 回到 46；无凋灵相关差异），
  `entity-oracle` / `player-data` / `chunk-content` 三个 Java 对拍全过。
  **Boss 血条**：`ServerBossEvent` 每只凋灵一根栏，栏 UUID 用 `Mth.createInsecureUUID(random)`（构造时消耗
  实体随机源两次 `nextLong`，不存档、每只凋灵独立），game 层每刻跟着 `EntityTracking.seen_by` 给新进入
  跟踪范围的玩家发 `BossEvent` add（PURPLE / PROGRESS / `setDarkenScreen(true)`，名字跟 `getDisplayName()`，
  有自定义名就用它、否则 `entity.minecraft.wither`）、离开的发 remove、进度或名字变化的发 update，
  凋灵消失时给所有观众发 remove；拆岛 / 合岛时血条跟着实体搬。
  **逐刻对拍**：`mob-oracle --only wither` 的存档往返场景把官方 `WitherBoss` 的 NBT
  （`Invul` 取 0 / 137 / 220）逐键对拍 0 差异；`--only wither_invul` 还从头颅放置回调验证两个方向的 T 形图案，
  比较九格状态和 2001 事件顺序，缺头、底角被挡和和平难度均不召唤。两例成功召唤加原有无敌期场景（共 4 例 96 帧）逐刻比
  `Invul` / 血量 / 位置 / 速度 / 朝向 / 两侧头旋转和两种随机源；`--only wither_explode` 的无敌期结束爆炸场景
  逐刻比 16 个状态字段 + 爆炸 / 1023 全服事件（2 例）；`--only wither_skull` 的射凋灵之首命中牛场景（21 刻）
  逐刻比射弹轨迹 / 朝向、牛血量 / 击退、2 级凋零效果、世界随机源；`--only wither_arrow` 的半血弹箭场景（9 刻）
  逐刻比箭的轨迹、凋灵血量（不减）、两种随机源；`--only wither_destroy` 的破坏方块场景（23 刻）逐刻比
  包围盒扫描区 36 格方块状态与两种随机源（第 20 刻 32 格石头全被破坏）。以上场景都 0 差异。
  改坏确认 `wither_save_invul` / `wither_save_health` / `wither_save_pos` / `wither_save_rotation` /
  `wither_invul` / `wither_explode` / `wither_skull` / `wither_arrow` / `wither_destroy` 都报不一致。
  `wither_pattern_` 覆盖两轴的灵魂沙 / 灵魂土混合图案、缺头、底角被堵和和平难度，
  比较放置后的 9 格、清除事件顺序、生成数量和前 24 刻的无敌期；`wither_invul_pattern_` 从放下最后一个头颅的
  方块回调开始走同样的检查，z 轴图案中间用墙上头颅，改坏检查为 `wither_invul`。
  `wither_heads_player` 比较三头的玩家目标、追踪时的飞行和两侧头部角度。
  `wither_skull_water` 覆盖穿水后命中，气泡粒子只在客户端显示。
  对应的改坏检查为 `wither_pattern`、`wither_player` 和 `wither_water`。
  凋灵之首命中已走通用的 `POST_ATTACK` 附魔效果框架（见「命中后附魔效果」），
  命中无装备的目标时效果表为空。
- 正版验证的限制：`server.properties` 的 `online-mode` 官方默认 true，命令行版和桌面端都读同一份文件、
  设置页里可以改；`ServerConfig::default()`（不读配置文件的嵌入用法）是 false。
  和代理转发互斥：打开转发时正版验证会被关掉，因为代理已经替服务端验过了。
  正版验证打开且公钥取到了之后，聊天按上面一节签名。取钥失败会按 authlib 的间隔在后台重试，钥匙到达后安全聊天立刻生效。
  RSA 解密用的 `rsa` crate 有 RUSTSEC-2023-0071（Marvin 计时侧信道），上游还没有修好的版本，
  Bamboo 用 `decrypt_blinded` 做盲化缓解，详见 `crates/mc-bamboo-auth/src/keypair.rs` 的注释。
- 系统消息编码或装帧失败时，仍能接收非快捷栏消息的玩家会收到红色的 `multiplayer.message_not_delivered`，
  附带黄色的原文预览（最多 256 个 UTF-16 单元）。未加密的写操作在首字节前失败也会尝试补发一次。
  已经写出部分内容、加密流已推进或连接已断开时，无法安全地插入补发包。
- 方块漏斗的 `getEntityContainer` 在没有方块容器时搜索中心 1×1×1 盒里活着的运输船、运输矿车和漏斗矿车，
  同一范围有多个实体容器时用 `level.random` 选择。抽取与输出都走这条查找路径，投掷器朝前塞物品、合成器吐产物也走它。
- 桌面端设置页保存这四个世界生成键时和官方的写法有两处差别（语义不变）：`level-type` 的旧名
  `default` / `largebiomes` 会归一成 `minecraft:normal` / `minecraft:large_biomes`，种子和
  `generator-settings` 的前后空白会去掉；官方保留文件里的原字符串。另外，世界类型是超平坦时，
  界面里解析不了的 `generator-settings`（坏 JSON、未知方块或群系）会**拒绝保存并提示**，
  而官方只是记一条 error、静默用默认超平坦预设。命令行版和直接改文件都不受影响。

（2026-11-14 按实现更新：`docs/performance-optimizations.md` 7g.1–7g.6 / 7i / 第 9 节、
`docs/configuration.md`、`README.md`「现在能玩什么」的世界边界条目、`crates/mc-bamboo-server/src/config_files.rs`；
合并提交 `54f5fd2`、`69cd662`、`4864a49`、`b02ad69`、`e6f8d6e`、`edce3ab`、`fa91b84`）

### 数据包和函数（分支 `cb-datapack`）

设计和要拍板的点在 `docs/datapack-design.md`。现在做到的：

- **进度函数奖励**。单岛齐步时，玩家合成或通过命令完成进度，函数都以获奖者为来源当场执行。并行多岛时，能确定只影响本岛的函数也当场执行。跨岛奖励在首次能借齐所有岛时执行一次；若慢岛整刻未交回，可能跨过多刻，没有固定刻数上限。此前其他岛可能读到旧分数。排队时固定函数库和命令来源的位置、朝向、维度；换维度后 `@s` 仍指同一在线玩家，下线后 `@s` 为空，其他命令照常执行。
- **发现和启用**：开服时读世界目录下的 `datapacks/`（目录包和 `.zip` 包，根目录要有 `pack.mcmeta`），按官方
  `PackFormat` 的规则校验 `min_format` / `max_format` / `pack_format` / `supported_formats`（26.3 是
  `121.0`），不兼容的包照官方的做法仍然加载、只在日志里标 `(incompatible)`。`overlays`（后列出的优先）和
  `filter`（屏蔽排在下面的包里命中的资源）都生效。启用顺序按 `MinecraftServer.configurePackRepository`：
  `level.dat` 的 `DataPacks.Enabled` 在前，新出现且不在 `Disabled` 里的包按 id 顺序接在后面；启用列表在存档时
  写回 `level.dat`（等于缺省值时不写这个键）。
- **`/datapack list|enable|disable`、`/reload`**：命令树和官方 `commands.json` 逐节点一致。列包时重新扫描目录和归档，
  保留仍存在的已选包，不修改存档配置。随插件提供的包按当前数据代的来源扫描，插件来源在重载成功时切换。
  重载和启停命令只定「选哪些包」
  并立刻发成功反馈；发现包、读文件、编译函数在后台线程 `bamboo-datapack` 上做，结果在之后某一刻的刻首一次换进来
  （世界线程不等 IO）。换代后的第一刻跑 `#minecraft:load`。
- **函数**：`data/<命名空间>/function/**.mcfunction` 在加载时一次编译成指令序列——每一行解析成参数值加动作指针，
  `execute ... run <尾>` 的链尾也在这时解析好，执行时不再解析字符串（玩家手敲的 `/execute` 也一样，原来「每个来源
  解析一次链尾」的开销去掉了）。续行（行尾 `\`）、注释、`/` 开头报错、单行 200 万字符上限都照
  `CommandFunction.fromLines`；一行解析不了整个函数作废并记日志。宏行（`$` 开头、`$(名字)`）按参数值缓存 8 份实例，
  数值按 `DecimalFormat("#")` 转成文本。函数标签在 `tags/function/`，支持 `replace`、可选条目和嵌套。
- **执行器**：官方 `ExecutionContext` 的移植——显式队列加帧，不用 Rust 递归（函数自己调自己一万层不占线程栈）；
  `max_command_sequence_length` 的配额和 `max_command_forks` 的分叉上限都生效；队列和回调表跨刻复用。函数里的
  命令来源是静默的（不发成功 / 失败反馈）。
- **命令**：`/function <名字|#标签> [<参数> | with block|entity|storage <源> [<路径>]]`、`/return <值>|fail|run <命令>`、
  `/schedule function <名字|#标签> <时间> [append|replace]`、`/schedule clear <id>`、`execute if|unless function`、
  `execute store ... run function`（没有 `/return` 的函数不写 `store`）。`#minecraft:tick` 在每刻最前面跑
  （官方 `tickChildren` 的第一件事），计划事件在游戏时间加一之后触发，存在 `data/minecraft/scheduled_events.dat`。
- **只有一个岛时**：函数阶段在主控上跑（刻首，官方 `tickChildren` 的第一件事），全局类命令当场落在权威副本上，
  和官方逐条相同。没有 `#tick` / `#load` 函数、没有计划事件时这个阶段只是几次判空。
- **多岛时 `#tick` 在各岛自己的线程上并行跑**（用户 2026-11-28 的决定，性能第一）：函数库随全局快照发到每个岛
  （`GlobalView.data`，一次引用计数），岛在自己一刻的开头以官方那个静默的服务器来源跑 `#minecraft:tick`，再跑主控
  发来的到期计划事件；主控不再为 `#tick` 每刻借整个世界。执行器不再拿权威的 `Global`，全局状态一律经
  `GlobalPort`：
  - 只动本岛的命令（`setblock`、`summon`、`kill`、`tp`、`effect`、`execute` 的条件和选择器……）当场在岛上做。
  - 只碰计分板 / 命令存储的命令（`scoreboard`、`team`、`trigger`、目标是存储的 `data`、`execute store` 到分数或
    存储）先在岛自己的快照上做一遍（不出包），**同一个岛同一刻里后面的命令读得到**，计数循环、`store` 后马上
    `if score` 都照常；同时进队列，岛交回（刻末）时主控按提交顺序在权威副本上重做一遍，包在这时发。
  - 目标是方块 / 实体的 `data` 和 `execute store` 只动这个岛，当场做。
  - 其余全局类命令（`time`、`gamerule`、`weather`、`difficulty`、`bossbar`、`schedule`、`loot`、`random`……）只进
    队列，刻末落地。
  - `#minecraft:load` 和换代仍在主控上（一次重载只跑一次，看得见整个世界）。
- **战利品族**（`loot_table/`、`predicate/`、`item_modifier/`、`context_int_provider/`、
  `context_float_provider/`、`slot_source/`）：后台加载线程把六张表整体建成这一代的 `mc_bamboo_loot::LootData`，
  和官方 `ReloadableServerRegistries.reload` 一样在加载时全部解码并核对引用：任何一个条目解不出来、按名字或
  `#标签` 的引用绑不上、或者绕回自己，整个候选作废，世界留在原来那一代。没有包动这六张表和标签时直接用进程里
  内置的那一份。方块 / 实体掉落、箱子、钓鱼、`/loot`、进度奖励、`execute if|unless predicate <名字或内联值>`、
  `/item modify <名字或内联值>` 都读执行时世界的那一代；命令参数里的名字和内联值在解析期检查（函数在编译时），
  补全列这一代的名字。熔炉、高炉、烟熏炉和酿造台的燃烧时间、速度、燃料次数按这一代的提供器求值。旧的一代
  没人拿着就释放。设计和已知差异见 [数据包设计](docs/datapack-design.md) 10.4。
- **标签**（用户 2026-11-28 的决定：全部可改，`/reload` 时预编译成位集）：数据包可以覆盖发给客户端的 15 个
  注册表的任何标签（方块、物品、流体、实体类型、伤害类型、附魔、群系、旗帜图案、对话框、游戏事件、乐器、
  画、兴趣点类型、药水、时间线），也可以加新标签。生成器除了展开好的 ID 表（`tags::TAG_GROUPS`）还导出内置标签
  的原文（`generated/tag_sources.rs`，条目里留着 `#` 引用）；有包动了标签时，后台加载线程把包里的文件叠在原文
  上、照官方 `TagLoader`（`replace`、非必需条目、依赖排序、按首次出现去重）重新展开全部标签，由这一代用
  `mc_bamboo_data::TagSet::from_table` 预编译成位集，换代时再给所有在线玩家重发 `update_tags`（官方
  `PlayerList.reloadResources`）；进服的人在配置阶段拿到的也是这一份。所以往 `#oak_logs` 里加方块，
  `#logs`、`#logs_that_burn` 也跟着变。标签集归每一代数据所有，给这个世界干活的线程在入口把它绑到自己身上
  （`mc_bamboo_data::world_data`，[数据包设计](docs/datapack-design.md) 10.5）：读是一次线程局部读、两次下标、
  一次位测试，不加锁（进程里没有包动过标签时连线程局部都不读，直接读内置的那一份）；内置标签的下标不变（它们编译在各处的常量里），新标签接在后面；没有包动标签时就是进程
  共用的内置那一份，什么都不解析。`the_raw_built_in_tags_resolve_to_the_generated_tables`
  守着整条路：内置原文照这套规则展开，和生成器从官方进程导出的结果逐个标签、逐个 ID、连顺序都相同。

测试：`cargo test -p mc-bamboo-datapack`（格式校验、过滤器、覆盖层、续行、宏模板、标签展开）、
`cargo test -p mc-bamboo-game --lib datapack`（编译、宏缓存、返回值、`if function`、一万层递归、配额、
计划事件、从盘上加载和重载、启用 / 停用、世界循环上的函数阶段和重启后的启用列表）、`tests/command_tree.rs`
（新加 `function` / `return` / `schedule` / `datapack` / `reload` 五个根）。

**函数与存档对拍**

- **函数执行和官方进程内对拍**：`mc-bamboo-vanilla pack-commands` 在目录包和归档包里各跑 41 条命令
  （按名字和内联的谓词、战利品表，函数编译时绑定名字、引用不到的函数加载不上，进度的函数奖励）；
  `mc-bamboo-vanilla function-oracle` 用同一套做法跑 177 步函数题：宏（`$` 行，参数来自内联复合标签、命令存储、
  实体和方块，各种标签类型的文本化，缺参数和替换后解析失败的报错）、`return`（值、`fail`、`run`）、函数标签、
  `execute if|unless function`、`execute … run function` 的返回值和 `store`、递归碰到 `max_command_sequence_length`
  截断、`/schedule`（替换、追加、标签、清除）和 `#minecraft:load` / `#minecraft:tick`（`@tick` 让两边各过一刻：
  函数阶段、游戏时间加一、到期的计划事件），逐步比较反馈（含发给玩家的系统消息）和写回的分数。`level.dat` 的 `DataPacks` 用的是已有的编解码。`scheduled_events.dat` 已经和官方双向对拍：`mc-bamboo-vanilla saved-data`
  让官方 `TimerQueue.CODEC` 解码 Bamboo 写出的文件（事件顺序和 `callback.type` 的 `minecraft:function` /
  `minecraft:function_tag` 逐项一致），再让 Bamboo `from_tag` 读回官方写出的文件并原样写回，0 不一致。官方
  `CompoundTag` 的键物理顺序由内部 map 决定，和 Bamboo `to_tag` 不同，但 NBT 复合标签无序、内容一致，对拍按键名比较。
- **配方书**：进服时照官方 `PlayerList.placeNewPlayer` 在能力包之后发 `update_recipes`（九个属性集和切石机表，
  熔炉类、锻造台、酿造台的槽位过滤和切石机按钮列表靠它），命令树之后发 `recipe_book_settings` 和整本配方书的
  `recipe_book_add`（`RecipeDisplayEntry`：显示 ID、配方显示、分组、分类、放置原料，带提示 / 高亮位）；`/reload`
  之后照 `PlayerList.reloadResources` 给每名玩家重发这两样。学会配方（`/recipe give`、进度奖励、合成和熔炉取出）
  发 `recipe_book_add`，`/recipe take` 发 `recipe_book_remove`。客户端的 `recipe_book_change_settings` 改四种配方书的
  开关、`recipe_book_seen_recipe` 取消高亮，都照 `ServerRecipeBook.Packed.CODEC` 存进玩家文件的 `recipeBook`。
  点配方（`place_recipe`）照 `ServerPlaceRecipe` 在玩家 2×2、工作台和三种熔炉上从背包摆料（Shift 摆最多份、
  格子里已是这个配方时加一份、材料不够清空格子并回 `place_ghost_recipe`），只认学过的配方；`limited_crafting`
  开着时合成格只给学过的配方出结果。显示条目和同步表在 `mc-bamboo-recipes` 里只编码一次。
  对拍：`recipe-sync` 让官方 `RecipeManager` / `ServerRecipeBook` 产出 `update_recipes`、全部 1746 个显示条目和
  40 道配方书题（初始配方书、`addRecipes`、`removeRecipes`）的包逐字节比；`menu` 加了 90 道摆料题（2×2、工作台、
  三种熔炉，比菜单、每个包和丢在地上的东西）；`player-data` 的配方书题覆盖八个开关和高亮；探针检查进服收到的
  `update_recipes` 能被官方 codec 解开、有切石机配方。
  已知差异：官方的属性集、初始配方书条目和配料选择里试物品的先后都是身份哈希顺序（每次启动都不一样），
  Bamboo 分别按物品 ID、显示 ID 和背包记账的先后；背包里有几种都能用的物品（比如橡木板和白桦木板）时摆哪一种
  可能和官方不同。`/reload` 后照 `PlayerList.reloadResources` 依次重算每名玩家的进度、广播 `update_tags`，再发配方同步表和初始配方书。
- **配方和进度跟着数据包换代**：`recipe/`、`advancement/` 和 `tags/recipe` 按选中的包叠在核心定义上，判据绑定到
  这一代的配方和标签（`datapack/advancements.rs`），换代后重发 `update_recipes`、重算配方书、按判据键保留玩家已完成的
  进度并重发。
- **启动注册表**：打开世界时把选中的包叠在核心定义上读一次并冻结，`/reload` 不重读（和官方一样）。这些表按包
  的内容生效：画（`painting_variant`）、聊天类型（`chat_type`）、十二张动物变种表（猫、狼、青蛙、猪、牛、鸡的
  花色，猫、狼、猪、牛、鸡的叫声，僵尸鹦鹉螺的花色）、旗帜图案、陶罐图案、盔甲纹饰的图案和材料、唱片、乐器、
  对话框、游戏测试环境和实例、伤害类型、附魔、时间线、世界时钟、硫磺立方体原型、方块转换规则和命名方块状态提供器。
  文件键排序得到本世界的数字 ID，配置阶段按客户端的已知包回执发键或完整定义，标签成员、实体元数据、
  物品组件和聊天包里的 ID 都跟着本世界的编号，存档按键保存，所以插入新条目后旧存档里的画和动物不串。包加的
  动物花色按自己的生成条件（群系、结构、月相、优先级）参加生成，叫声按自己的音效播放（内联音效退回原版经典
  叫声的同一槽）；包加的唱片的比较器输出、乐器的吹奏时长和音效、锻造配方里的新纹饰都按包的定义走；写死在
  服务端和物品默认组件里的原版条目（不祥旗帜、唱片、纹饰材料、山羊角）换成本世界的编号。
  新增和覆盖的伤害类型按包的难度缩放、饥饿消耗、受伤音效和死亡消息结算。
  `/damage`、附魔、接触伤害、谓词和客户端伤害事件使用同一个世界编号。
  村民交易（`villager_trade`）和交易集（`trade_set`）也在开世界时按包冻结（不发给客户端），交易标签
  （`tags/villager_trade`）随 `/reload` 按官方 `TagLoader` 的顺序重新展开：包加的交易、改过的交易集和交易标签
  决定村民和流浪商人的新交易。试炼刷怪笼配置（`trial_spawner`）同样只在服务端冻结：刷怪笼里的注册表引用
  （原版试炼室里的刷怪笼全是这种）在加载时按本世界的表解析，存档仍写引用。引用找不到时只有对应配置使用默认值。世界生成和放置地物的线程绑的是内置数据，
  这时读到的引用先按内置表取值，到方块实体第一次运行时再按本世界的表定下来。附魔（`enchantment`）按官方 `Enchantment.DIRECT_CODEC` 校验并重新编码发给客户端；服务端的
  附魔数据（权重、等级、花费、`supported_items` / `exclusive_set`、附魔台、铁砧、砂轮、`/enchant`、战利品的
  附魔函数）读本世界的表。伤害、击退、弹射物、三叉戟、钓鱼、经验、掉落和位置变化等效果按定义执行。
  服务端的附魔提供器（`enchantment_provider`）决定刷怪装备、袭击武器和末影人搬运方块掉落时使用的附魔。
  时间线按维度标签和绑定的时钟计算环境属性，`/time` 读取本世界的时间标记并可操作包新增的时钟。
  硫磺立方体按匹配的原型计算接触伤害、击退和碰撞音效。斧、锄、锹和带方块转换组件的物品按规则修改方块并结算掉落。
  支持的属性和提供器范围见[启动注册表](docs/datapack-registry-sync.md#启动表的加载和冻结)。
  世界预设、维度、维度类型、超平坦预设和多重噪声参数列表支持三维布局下的部分改动。
  包里的群系可用于生成、刷怪、天气、命令和动物变种。群系在区块中按键保存，重开时按本世界的注册表重新编号。
  生成还可用包里的噪声、密度函数、噪声设置、地表规则和条件、雕刻器、方块状态提供器、部分地物及放置规则、
  结构刷怪覆盖、结构集、模板池和处理器列表。
  生成表与缓存按世界隔离，重开生效。定义解不开或不可为空的表被清空时汇总报错。三个维度实际用到的生成定义中，
  尚未支持的覆盖和过滤仍在写盘前拒开，报出包、注册表、键和维度。没有用到的未支持定义只告警。
  标签引用和结构模板
  （`structure/*.nbt`）的覆盖不在这项检查里。旧存档启用的包不在、或 `world_gen_settings.dat` 引用的键找
  不到时，报出文件和键并停止打开，存档不动；区块里才出现的未知键在读到时保护该区块并正常关服。和官方编码器的
  逐字节核对见 `docs/datapack-registry-sync.md`，旧档的检查见 `docs/datapack-save-validation.md`。
- **战利品族的已知限制**：
  - 熔炉和酿造台用实际方块状态、方块实体组件（含消耗前的槽位）、格中心和世界随机数求燃料数值；
    方块谓词可按类型、坐标和消耗前的完整方块实体 NBT 匹配。离开世界单独查询配方时用缺省状态、原点和独立随机流。
  - 玩家、漏斗和农民堆肥都按物品堆的 `compostable` 组件和本代整数提供器求值。农民的交互实体只带类型、位置和
    生物标记，并行计算时用实体自己的随机源。
- 符号链接一律不跟随（官方有 `allowed_symlinks.txt` 白名单）；
  `filter` 支持前后环视、编号和命名反向引用。占有量词按原子重复求值，带占有量词的组每一轮单独定下来。字符类、转义和内嵌标志先按官方 `Pattern` 的语法读一遍再改写：嵌套并集和交集、连字符在集合转义或方括号旁边的字面含义、`\Q…\E`、八进制 / 控制符 / `\e` 转义、`\Z` `\G` `\R` `\X` `\b{g}`、`\<` 这类非字母转义的字面含义，POSIX、`java*`、`In…` / `blk=` 命名属性，以及 `d` `u` `U` `c` 标志（资源键只有 ASCII，这四个标志不起作用）。官方拒绝的写法（`a*?+`、`(?P<n>…)`、`\u{…}` 等）这里也拒绝。复杂表达式有回溯上限，超限会记警告并按不匹配处理。
  仍有差异：官方接受、这里当成坏表达式的有 `[&&a]` / `[a&&]` 这类缺操作数的交集、交集右边方括号后接其他元素再接 `&&`、指向不存在的组的反向引用、`\N{…}`、叠写的次数量词（`a{2}{3}`）和基本拉丁以外的区块名；`(?m)^` 在空串上、少数「组内有占有量词、组外是普通次数量词」的回溯细节和官方不同。
- 26.3 在主线程调用重载时等待完成，同一刻的后续命令可使用新数据。这里 `/reload` 和 `/datapack enable|disable`
  先提交加载请求。连续启停按上一次请求的选中顺序处理，但函数、标签和配方仍读旧数据，直到后续刻首能借齐各岛，
  主控一次发布新数据、迁移进度并重发同步包。加载失败时保留原数据。
  `/datapack create <名字> <描述>` 在世界目录下创建带元数据的目录包。列包后可以按名启用，重载会自动发现新包。
- `execute if|unless function` 和 `execute store ... run function` 是就地嵌套跑完的（嵌套上限 64 层）；官方把它们
  排进队列。`store ... run function` 照官方先对所有来源发反馈、读参数、实例化，再依次跑函数体、写 `store`
  （`function-oracle` 有多来源、函数体改参数来源的题），所以顺序和官方相同。
- `return run <普通命令>` 和 `execute store result` 用的是那条命令自己的返回值（见上面「`execute`」一节）。多岛时岛上的
  `return run <只交给主控的全局类命令>`（`time`、`weather`、`gamerule` 等）帧的返回值当场就要，仍按 1；`execute store` 不受影响。
- 函数照 `function-permission-level` 编译（启动和每次 `/reload` 都带上）；`#tick`、`#load` 和计划事件执行时的来源照官方
  `getGameLoopSender` 是 2 级的服务器来源。函数名、函数标签、计划事件和数据包名称的命令补全已接入，使用主控提供的快照。
- 没有内置 feature 包；要求 `minecraft:vanilla` 以外 feature flag 的包不能启用。
- 每刻零分配只做到了执行器这一层。各命令的动作是原有代码（选择器返回 `Vec`、反馈先建文本组件）。全局快照按
  用户 2026-11-28 的决定改成写时复制：命令存储和计分板都是共享引用，函数里只动这两份的命令（`scoreboard`、
  `team`、`trigger`、`data`）之后只换引用、不重建快照；**一刻的全部函数（`#load`、`#tick`、到期的计划事件）是
  一批，整份快照在这一批跑完时只发布一次**，不是每个函数一次，岛交回的那批排队命令同样只发布一次；没有函数写
  全局状态的一刻不发布。别的全局类命令（`time`、`gamerule`、`weather`……）仍然当场整份发布。这份「只碰计分板 /
  命令存储」的名单是手写的，由 `shared_commands_touch_nothing_else` 按源码核对：`scoreboard.rs`、`team.rs`、
  `trigger.rs`、`data.rs`、`data_source.rs` 里对权威 `Global` 的每一处访问都只落在这两份上。
- **分配计数**（单元测试程序里装了一个按线程计数的分配器，`alloc_count.rs`）：
  `a_steady_tick_of_functions_does_not_allocate` 守着执行器自己这一层——函数阶段的入口、任务队列和帧、
  `function`（单个函数和标签、嵌套调用）、`return <值>` / `fail` / `run function`——热身三刻以后一百刻
  **一次都不分配**（为此 `/function` 不再为单个函数建 `Arc<[_]>`、不复制名字、来源静默时不建反馈组件）。
  `the_commands_that_still_allocate_are_pinned` 还检查两条常用命令。
  单来源 `execute if score … run return 1` 热身后不分配，静默 `scoreboard players add` 跳过反馈构造，只有当前岛读这张表、目标未显示且名字已有分数时也不分配。
- **多岛时 `#tick` / 计划事件和官方的差异**（用户 2026-11-28 接受，换各岛并行；只有一个岛时没有这些差异）：
  1. 每个岛各跑一遍 `#tick`，选择器和方块条件只看得见这个岛：`@a` / `@e` 是这个岛上的实体，`if entity` /
     `unless entity` / `if block` 只按这个岛判断，别的岛的区块算没加载。所有岛合起来每个实体正好被处理一次。
  2. 来源是从本岛选出的实体来的——它自己是实体，或者链按本岛选出的实体分过叉（`as`、`at`、`positioned as`、
     `rotated as`、`facing entity`、`on`、`summon`，也包括经函数调用传下去的这种来源）——时，它的全局类命令由这个
     岛留下，各岛合起来和只有一个岛时一样（`execute at @a run scoreboard players add #near x 1` 每刻加玩家数）。
     链上没有按实体分叉的来源（`#tick` 本身、`execute if entity …` 这种只是条件的）在每个岛上都一样，它的全局类
     命令**只留主岛（家岛）那一份**，别的岛只在自己的快照上做、不落到权威副本：`scoreboard players add #timer x 1`
     每刻加一，不是加「岛的个数」；但 `execute if entity @e[type=cow] run scoreboard players add #cows x 1`、
     `execute store result score #n x if entity @a` 只按主岛上的实体算。`say` 这类广播由每个岛发给自己的玩家。
     混合驱动下家岛这一刻没回来时，它回来追赶欠下的刻时每一刻照样是主岛、在自己的世界上跑 `#tick`，所以上面这种
     条件的结果和家岛准时时一样，只是这一份写晚到（落在家岛追上的那一刻）。家岛欠得超过 `MAX_DEBT`（40 刻）、
     整段丢掉的刻，它自己不再跑：主控在下一个函数阶段替它在一个空的 `Region` 上补上这几刻的上下文无关的一份
     （那里选择器选不到实体、方块都算没加载，这几刻上面这种条件按「没有」算），计数类的写仍然每刻一次。两个岛
     合并时只有一边还拿着的计划事件批次（另一边已经跑过）先在那一边跑掉，合起来的岛不再跑一遍。
  3. 计分板 / 命令存储的写在同一个岛的同一刻里读得到，但**别的岛这一刻的写要到下一刻才看得见**；岛这一刻的函数
     跑完以后，岛上剩下的逻辑（命令方块、准则）读的仍是刻首的权威快照。相对写（`add`、`operation`）在权威副本
     上重做，结果是各岛写的叠加。**重做的先后是确定的**：按（主控的刻号，岛编号——家岛在最前，岛内提交顺序）。
     混合驱动下这些函数写交回时先排在岛的槽位里，只有全部岛都交回过的那一刻的写才按这个先后落地，所以
     不可交换的写（`set`、`operation =`、`*=` 和 `+=` 交错、存储的 `set` / `append`）的结果和哪个岛先跑完无关；
     代价是有岛落后时别的岛的这些写也跟着晚到（岛自己在下一刻开头把自己还排着的写重做到自己的快照上，读自己
     的写不受影响）。玩家直接敲的 `/scoreboard` 这类全局命令、准则和统计的写不排，交回时当场落地，所以落后时它们
     和函数写的相对先后会变。拆岛时排着的写留在原岛，搬走的非玩家实体做来源的写在原岛上找不到来源。
  4. 其余全局类命令（`time`、`gamerule`、`weather`、`bossbar`、`schedule`、`loot`……）刻末才落地，同一刻里后面的
     命令读不到；函数内需要即时返回值时暂计成功。`execute store success` 等主控执行后按实际成败写回。
  5. `#tick` 在岛的一刻里跑，排在这一刻的玩家入站包之后（官方在之前），这时主控已经把游戏时间加过一：`#tick` 里读到的 `time query gametime` 比官方大 1，
     `#tick` 里 `schedule function f 1t` 比官方晚一刻触发。计划事件到期后由主控发给各岛，齐步和分离驱动下就是
     这一刻，混合驱动下不在主控手里的岛落地后才收到（晚到）。
  6. `#load` 在主控上跑；混合驱动下它要等全部岛停放，个别岛可能先用新一代的函数库跑了一刻 `#tick`。
  7. 只有一个岛、岛已经派出去时（分离驱动）刻首的函数阶段借不到世界，到期的计划事件留到下一刻刻首补跑，比官方
     `ServerLevel.tickTime` 的触发点晚一刻；齐步驱动没有这个差异。
- 计分板快照按持有者名字有序分页。另有读者时，写一个分数复制页目录、命中的一页（至多 64 个名字引用）
  和该持有者的分数。目标、显示槽、队伍和成员关系单独共享。一个持有者有很多目标时仍要复制这一行。
- **标签覆盖的已知限制**：
  - 开服时按世界加载包里的群系与生成定义。运行时方块和生物能读新标签，但生成任务仍绑定内置标签，
    部分生成条件在解析时就展开了内置方块标签。只重载标签不会让后续生成跟着改变。
    对齐需要让预热和已派发任务持有同一代标签，按标签代重建展开结果、区分缓存并拦住旧任务的迟到结果。
  - 按标签算好的缓存归标签集所有（`TagSet::derived`：每份标签集第一次用到时算一次，随它释放）：附魔台 /
    铁砧的附魔定义表（`menu/enchantments.rs`）；按名字缓存的战利品表、交易、物品修饰器在标签换代后整份重新解析（解析时 `#标签` 当场展开）。
    即使配方文件不变，原料的物品或药水标签绑定发生改变也会重建配方，工作台、熔炉、切石机、锻造台随换代更新。
  - 函数在加载线程上按**新一代**标签编译（同官方先装好标签再编译函数），所以函数里可以用包自己加的标签：
    命令解析读这一代按名字的标签快照（`TagSnapshot::with_parser`），加载线程建新一代期间绑的也是它自己的
    标签集。
  - 还可给其他同步注册表添加标签。战利品族六张表、进度、配方和村民交易标签在服务端按代展开，函数标签由函数库处理。
    结构标签按当前数据代展开，供结构定位、探险家地图、动物变种和命令补全使用。可引用本服支持的内置结构键。
  - 可选标签相互引用时，依赖排序按 `TagLoader` 和 `DependencySorter` 两次建表的顺序决定保留哪条边。
    同桶碰撞时也处理扩容、红黑树及拆桶后的遍历顺序。目录包和归档包都用十二个同哈希标签验证。
  - 包的 `filter` 可以屏蔽内置标签。按 26.3 的规则，已冻结的注册表过滤后没有任何命名结果时，重载保留上一代的绑定。用 `replace: true` 和空的 `values` 可以显式清空一个标签。
  - 方块 / 物品 / 实体类型等按数字 ID 查标签的读者（方块行为、生物 AI、附魔菜单）和启动表的读者（画、聊天
    类型的编号）读当前线程绑定的那个世界的那一代：同一个进程里开几个世界各读各的，换下来的一代连同它的标签集
    一起释放。给世界干活的线程都要在入口绑定（清单见[数据包设计](docs/datapack-design.md) 10.5）；调试构建
    里工作线程没绑定就读会直接 panic，发布构建回落到内置表。自己起线程调用 Bamboo 的编解码时，先
    `ServerHandle::bind_world_data()`（或者从当前线程 `world_data::carry()` 带过去）。
  - 换代的那一刻已经派出去的岛接着读它带走的那一代，下一次派出时才换；主控线程当场换。
  - Play 阶段的 `update_tags` 由 `RegistryConfigurationOracle` 核对：抓取测试在控制台 `/reload` 后录下这一帧，
    官方程序用 `GameProtocols` 的客户端编码器编出 `PlayerList.reloadResources` 的同一个包，两层标签映射按键排序后
    逐字节相同（只有原版包、以及另加一个物品标签和改 `mineable/pickaxe` 的包两种情形都核对过）。映射本身的先后
    和官方 `HashMap` 的遍历顺序不同，客户端按键读，看不出差别。

## 项目结构

| 路径 | 职责 |
|---|---|
| `crates/mc-bamboo` | 命令行入口，可执行文件 `bamboo` |
| `crates/mc-bamboo-server` | 网络层：监听、连接状态机、读写队列、登录准入 |
| `crates/mc-bamboo-game` | 世界线程：tick、玩家、区块跟踪、实体同步、方块交互、方块实体的物品数据、聊天，不依赖 tokio |
| `crates/mc-bamboo-protocol` | 网络协议：VarInt、帧、数据包、物品数据组件，只处理字节 |
| `crates/mc-bamboo-world` | 游戏世界：区块、调色板、光照、超平坦，不知道网络 |
| `crates/mc-bamboo-worldgen` | 世界生成的数学和区块级生成：随机源、噪声、密度函数、气候、群系源、官方群系温度、含水层、主世界 `BIOMES` / `terrain`（`doFill`+地表+雕刻器）、features 和结构件的纯函数；`terrain`、features 各 decoration step、结构件放置和生成期光照都已接进 Director 流水线（在 `mc-bamboo-game::worldgen` 里组装成 `RegionColumn`） |
| `crates/mc-bamboo-blocks` | 方块行为：放置、形状更新、破坏、右键（含工具对方块的右键）、计划刻、方块事件、会 tick 的方块实体（按事件休眠）和触发级红石缓存，纯逻辑，不知道网络和存储 |
| `crates/mc-bamboo-datapack` | 数据包的纯逻辑和读盘：`pack.mcmeta`、仓库和启用顺序、按过滤器和覆盖层查资源、`.mcfunction` 的行处理和宏模板、标签文件的展开，不认识命令树和世界 |
| `crates/mc-bamboo-command` | 命令分发和参数解析：Brigadier 风格的树、坐标、方块状态、选择器，纯逻辑，不知道网络 |
| `crates/mc-bamboo-recipes` | 配方查找和匹配：有序、无序、烧炼、切石机、锻造、酿造和特殊配方，纯逻辑，不知道网络和世界线程 |
| `crates/mc-bamboo-advancements` | 进度系统的纯数据层：共享只读树、官方显示排版、玩家进度和进度档案 JSON 编解码，不认识世界线程 |
| `crates/mc-bamboo-loot` | 战利品表：方块掉落已经接进生存和冒险挖掘、爆炸、可替换方块的破坏和 `/loot`，箱子填充接进开箱和容器读写，实体死亡掉落也已接进生物死亡流程 |
| `crates/mc-bamboo-core` | 共用的基础类型：方块坐标、区块坐标、方向、玩家档案 |
| `crates/mc-bamboo-auth` | 正版验证和协议加密：RSA 密钥对、AES/CFB8、serverId 哈希、问 session server |
| `crates/mc-bamboo-nbt` | NBT 编解码，解码带官方的配额和深度上限 |
| `crates/mc-bamboo-data` | 版本数据：由官方服务端生成的协议号、包 ID、方块、物品、配方、战利品表、注册表和标签 |
| `apps/desktop` | 桌面控制台：Tauri + React + styled-components |
| `tools/mc-bamboo-vanilla` | 开发工具：生成版本数据、用官方代码验证 Bamboo 的协议、方块行为、光照、菜单、熔炉、酿造台和营火的逐刻状态、物品组件、方块谓词、配方、进度树与包字节、战利品表、世界边界和世界生成 |
| `tools/mc-bamboo-memprof` | 堆内存分析器：用记账全局分配器按调用栈统计还活着的字节、按归属汇总，实测空载 / 一人在线 / 玩家离开后的进程内存构成（`run.sh` 起服取样，Windows + PDB 符号解析） |

依赖方向是单向的：

```text
mc-bamboo   apps/desktop
       \     /
  mc-bamboo-server ─── mc-bamboo-auth
         |
   mc-bamboo-game
    /    |     \
protocol blocks world
```

`world` 和 `recipes` 只依赖 `core` 和 `data`；`protocol` 也依赖它们，另外依赖 `nbt`；
`blocks` 也依赖 `protocol`，容器里的物品直接用 `protocol` 的 `ItemStack`。
`command` 依赖 `core`、`data`、`blocks` 和 `uuid`；只有 `game` 依赖它。它不认识网络，也不认识世界线程。
`recipes` 依赖 `data` 和 `protocol`：组装产物要写组件。它不认识数据包的帧，也不认识世界线程。
`datapack` 不依赖别的 crate（只用 `serde_json`、`regex`、`tracing`）；只有 `game` 依赖它，把它读出来的函数源文件
用命令树编译成指令序列。
`auth` 只有 `server` 依赖它，它自己只依赖 `core`：它不认识数据包，也不认识世界线程。
`worldgen` 是纯函数；`game` 现在既用它算 `Biome.getTemperature`（天气的结冰、积雪和降水
类型），也在 `game::worldgen` 里调它的 `BIOMES` / `terrain` 生成区块接进 Director 流水线
（`worldgen` 本身不认识世界线程，`RegionColumn` 的组装在 `game`）。工具里的
`chunkgen` / `worldgen` / `gen-world` oracle 用其余的数学并逐格对拍。它依赖 `data`
（官方导出的世界生成数据和群系气候表）和 `blocks`（里面有官方的 `LegacyRandomSource`）。
`loot` 算方块掉落、实体死亡和箱子填充，由 `game` 在挖掘、爆炸、`destroyBlock`、`/loot` 和容器第一次读写时调用；
它依赖 `data`（嵌入的战利品表 JSON）、`blocks`（随机源、方块状态）和 `core`（`Mth.sin` 的查找表）。

## 线程模型

连接任务处理网络 I/O 和心跳，主控推进全局状态并路由请求。主世界、下界和末地分别管理区块票和加载流水线；同一维度内相距较远的玩家群可以分到不同的岛。岛持有本地玩家、实体和区块，执行一刻后把跨岛工作交回主控。

默认配置允许岛并行推进。`island_threads=0` 切换为齐步执行，`islands=false` 关闭同维度内的拆岛。线程归属、交付顺序和刻间差异见 [世界模型设计](docs/world-model-design.md) 和 [多区域 tick 设计](docs/multi-region-tick-design.md)。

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

## License

代码使用 [AGPL-3.0-only](LICENSE) 许可。以下内容不在 AGPL 许可范围内：

- `assets/icon.png`、`apps/desktop/src/assets/icon.png` 和 `apps/desktop/src-tauri/icons/` 是 Minecraft 的竹子贴图，版权归 Mojang 所有。
- `crates/mc-bamboo-data/src/generated/` 里的数据来自官方服务端，相关权利归 Mojang 所有。
- `apps/desktop/src/assets/fonts/` 是 [Fusion Pixel Font](https://github.com/TakWolf/fusion-pixel-font)，许可证见同目录的 `licenses/`。

Not an official Minecraft product. Not approved by or associated with Mojang or Microsoft.

### 闪电、避雷针、骷髅陷阱马、骷髅马和僵尸马（分支 `lightning`）

- **闪电（`LightningBolt`）**：雷暴里 `ServerLevel.tickThunder` 的 1/100000 命中按官方顺序取
  `getBlockRandomPos` → 高度图 → 避雷针 → 附近能看见天的活物 → `nextDouble()` 的陷阱判定，
  落点生成闪电实体；`/summon minecraft:lightning_bolt` 也能生成。第一刻按难度引火
  （`spawnFire(4)`，先看 `FIRE_SPREAD_RADIUS_AROUND_PLAYER`）、激活避雷针（8 刻后收回）、
  给脚下和附近的铜除锈（用 `level.random` 随机游走），之后逐刻对 3 格盒内的实体调
  `thunderHit`：苦力怕带电、哞菇换色、海龟掉碗、其它生物着火并受 5 点雷击伤害、玩家着火受伤。
  存活刻数、闪光次数和雷击种子都由实体自己的随机源决定，和官方逐位一致。
  `mob-oracle --only lightning` / `--only trap` 6 个场景逐刻对拍，
  `--break-self-test lightning` / `trap` 均能抓到不一致。后续补了
  `thunder_target`（多活物按官方实体分区顺序选落点）、`thunder_hit`
  （苦力怕带电、海龟掉碗、牛着火受伤）、`trap_gear`（四名骑士的
  `finalizeSpawn` 装备和 `MOB_SPAWN_EQUIPMENT` 附魔逐位比）、
  `undead_horse`（水下 / 驯服 / 交互拒绝逐刻、SNBT 往返、死亡掉落）三类场景，
  每类都有改坏确认；精确与并行两种驱动最后一刻的命令落地另有一道单测。
- **避雷针 POI**：官方 `findLightningRod` 查 `PoiManager` 里 `PoiTypes.LIGHTNING_ROD`
  的记录；Bamboo 走 `Level::lightning_rod_near` 薄封装 → `poi_find_closest`
  （`LIGHTNING_ROD`、`WORLD_SURFACE - 1` 高度过滤、128 格、`ANY`，返回上方一格），
  精确驱动读本岛 `PoiStore` 当前状态、并行驱动读本刻开始快照，两种驱动不分叉。
  `lightning_rod.rs` 单测用真 POI 表覆盖多根、等距、被挡、超半径；`mob-oracle --only
  lightning` 对拍官方假世界空 POI 时的兜底路径。
- **骷髅陷阱马**：雷暴生成带 `SkeletonTrap` 的骷髅马，玩家进 10 格时再劈一道视觉闪电，
  变成 4 名骷髅骑士；`SkeletonTrap` / `SkeletonTrapTime` 存盘，18000 刻后没触发就消失。
- **骷髅马 / 僵尸马**：属性、幼年尺寸与眼高由生成器导出，马科行为复用 `equine`，
  骷髅马能在水下走（`getWaterSlowDown = 0.96`、`#can_breathe_under_water`）、不溺水；
  驯服与交互、战利品表、刷怪蛋和存档都接好。

**骑士已经真的骑在马上**：「生物骑生物」的载具模型已接入（见「生物骑乘」一节；
蜘蛛骑士、鸡骑士、骆驼尸壳骑士也都在）。`SkeletonTrapGoal.tick` 照官方生成四名骷髅骑士，
`spawn_trap` 给原陷阱马 `add_passenger`、给三匹新马各 `start_riding`，
乘客名单、`set_passengers` 同步包和逐刻骑手位置都走通用骑乘链；
`trap_gear` 逐位对拍四名骑士的 `finalizeSpawn` 装备与 `MOB_SPAWN_EQUIPMENT` 附魔，
`trap_near` / `trap_far` 比 `isTrap` / `isTame`、生成实体数和随机源。
三匹新马的跳跃力随机化走 `randomize_skeleton`，同样写进属性表。

非和平难度下，猪被闪电劈会变成持久的僵尸猪灵，村民会变成持久的女巫并归还占用的 POI 票。
和平难度下，两者照常着火、受雷击伤害。

**已知限制**：

- 官方 POI 记录在区块未加载时也存在，`getHeight` 还会强制加载区块；Bamboo 只看已加载的区块。
  同段等距避雷针按桶序和同桶插入序挑选，扩容后拆除再放也保留桶数。极端哈希碰撞引起树化时，桶内顺序可能不同。
- 猪被雷击转化时，首位乘客按 `ConversionType.SINGLE` 尝试换乘僵尸猪灵。不潜行的玩家可以留在新坐骑上。
- 雷声和撞击声由客户端播放。服务端在闪电第一刻以闪电实体为源发出一次 `LIGHTNING_STRIKE` 振动，视觉闪电也会触发；`lightning_strike` 进度在闪电消失时检查，引雷三叉戟命中后的 `channeled_lightning` 会检查被击中的实体。
- 僵尸马的自然刷怪照官方 `SpawnPlacements` 走 `Monster::checkMonsterSpawnRules`（要够黑），
  类别是 `MobCategory.MONSTER`（算怪物上限）；`mob-oracle --only natural_spawn` 的
  `zombie_horse_day` 场景确认平原白天不刷。夜里照 `ZombieHorse.finalizeSpawn(NATURAL)`
  先造一个 `JOCKEY` 僵尸、`snapTo` 到马、按 `NATURAL` 跑它的 `finalizeSpawn`、主手给铁矛再骑上去；
  骑手自己掷中的鸡骑士照官方留下一只空鸡。上马时照 `AbstractHorse.addPassenger` 把乘客转成
  马的 `getViewYRot(0)` / `getViewXRot(0)`（所有马科都是）。`zombie_horse_night` 场景
  14 只、0 不一致。
- 骷髅马 / 僵尸马已有逐刻、存档往返和死亡掉落对拍（`undead_horse` 系列），僵尸马的自然刷怪
  在 `mob-oracle --only natural_spawn` 的 `zombie_horse_day` / `zombie_horse_night` 里；
  `natural-spawn java` 3173 例 0 不一致。方块 oracle 的雷暴夜晚批
  （`--clock-ticks 18000 --weather thunder`）0 失败，雷击引火 / 铜除锈由
  `mob-oracle --only lightning` 的 `finalBlocks` 逐格比对。

### 船、竹筏和运输船（分支 `boats`）

- **实体**：11 种木船 / 竹筏及各自的运输船版本（`AbstractBoat` / `Boat` / `Raft` /
  `AbstractChestBoat` / `ChestBoat` / `ChestRaft`）按注册表实体类型建模，尺寸
  1.375×0.5625、眼高 0.5625（官方 `eyeHeight(0.5625f)`，不是 `height*0.85`）。
  船不是生物，伤害走 `VehicleEntity` 的同步数据（受伤时间、方向、伤害值），另有左右桨
  和气泡时间；`isEyeInFluid(WATER)` 与 `in_water`（`isInFluid`）分开记，前者给
  `canAddPassenger` 用。运输船带 27 格物品栏和战利品表。存档按 `id` 名认船，运输船的
  `Items` / `LootTable` / `LootTableSeed` 和 `Passengers` 往返都有单测。
- **能玩起来**：`BoatItem.use` 用 `ClipContext.Fluid.ANY` 射线放置（含 `noCollision`
  校验、消耗物品、5 格内 `CAN_BE_PICKED` 检查按官方 `Entity.isPickable()` 覆写分类）；
  右键上船（普通船两名 / 运输船一名）、潜行下船、`clampRotation` 乘客朝向限制；
  `AbstractBoat.tick` 第 9 步既推实体，也把附近没骑东西、比船窄、且船眼睛不在水里的
  动物 `startRiding(boat)`。`Boat.passengers` 接到骑乘层，玩家控制时 `move_vehicle`
  照马校验；`ServerboundPaddleBoatPacket` 写进船的左右桨并同步。船的 6 项 EntityData
  （受伤时间 / 方向 / 伤害 / 左右桨 / 气泡时间）按 index 8–13 逐刻 diff 同步。
- **运输船容器**：加 `Target::Boat`（参考 `Target::Villager` 实体菜单先例），满员或潜行
  右键打开 27 格 `GENERIC_9x3` 菜单，点击写回船的 `chest.items`，玩家走远或船被移除就
  关菜单；`ChestParams` 带打开菜单的玩家和幸运值。漏斗上方 1×1×1 格里没有方块容器时，
  走 `getEntityContainer` / `CONTAINER_ENTITY_SELECTOR` 的实体容器路径，从运输船抽走
  一件并写回船的 27 格。战利品表在破坏、菜单打开、漏斗读取三处都按
  `unpackChestVehicleLootTable` 解包（后两者分别带玩家 / `null`）。
- **服务端物理**：`AbstractBoat.tick` 的服务端路径，`getStatus` / `checkInWater` /
  `isUnderwater` / `getWaterLevelAbove` / `getGroundFriction`（逐格 ±1 扫描、跳外圈
  角落、碰撞形状相交）/ `floatBoat` / `tickBubbleColumn` 照官方字节码实现，含气泡柱
  冲量、水流推动（`Entity.updateFluidInteraction`，在 `floatBoat` 之前）、冰面摩擦和
  桨动画。控制者是玩家时服务端清速度、位置由 `move_vehicle` 决定。`floatBoat` 四个
  状态分支有单测；`Entity.push` 两边都推（船没乘客时也反推，并按 `AbstractBoat.push`
  的 AABB 高度门控）；气泡柱 71/72 事件只发给跟踪者，甩下来的 mob 乘客走完整
  `stopRiding` 落位。
- **受伤破坏**：玩家打船累计伤害（`damage > 40` 或创造模式破坏）、掉船物品与运输船
  箱内物品；岩浆每刻两次 4.0 伤害（`applyEffectsFromBlocks()` 调两次）、火每 20 刻
  1.0；官方船 `checkFallDamage` 只记 `lastYd` / `fallDistance`（不受摔落伤害）。
- **逐刻 Java 对拍**：`EntityOracle.java` 在假世界里跑官方船，`entity_oracle.rs` 用
  Bamboo 方块层逐刻重放，6 个场景（静水漂浮下沉、冰面滑、水位梯度水流推动、岩浆
  破坏掉物、运输船存档往返、动物上船）共 46 题 811 刻，逐位比位置 / 速度 / 状态 /
  伤害 / 朝向 / 流体字段 / 乘客 / 27 格物品 / 掉出的物品 / 方块，`entity-oracle java`
  报 `46 cases, 811 steps, 0 mismatches`。Java 假世界补了记分板、
  `isPositionEntityTicking`、实体名单在实体 tick 前可见、破坏掉物留快照，流体直接由
  方块状态给出；船的随机源按 `entitySeed`（`entitySeeds`）取。对拍过程中修正了五处
  真实物理偏差：构造时 `status` 为 null（第一刻不进「空中→水」分支）、
  `checkFallDamage` 记 `move` 前速度、水流推动早于 `floatBoat`、岩浆伤害两次、
  `canAddPassenger` 的眼睛在水里检查。**对拍层面的改坏确认** 5 处（重力 0.04、
  水下阻力 0.45、水流推力 0.014、岩浆伤害次数、首刻状态标志）故意改坏生产代码，
  `entity-oracle java` 每次都报 12 处不一致，恢复后回到 0 不一致。

- **玩家驾驶**：`mob-oracle --only player_event_ride_boat_drive` 从右键上船开始收
  `move_vehicle`，逐刻比船和乘客的位置原始位及游戏事件。双人换向与后座试图控船、
  延迟确认与撞墙退回、水面行驶共 3 例 48 刻，0 场景差异。

**已知限制**：

- 漏斗从运输船或容器矿车抽取失败时，会记住这次读取。下一次仍按区段顺序选车船、抽随机数并解包战利品。
  只有实体编号和两边的普通槽位全部相同才重放失败结果。带组件的物品、成功搬运和整个漏斗刻都不重放。
  有插件监听物品搬运时不重放，每次试放照常先问监听方。
