# 配置文件

Bamboo 从**服务器目录**里读两份文件：

| 文件 | 谁定义的 | 内容 |
|---|---|---|
| `server.properties` | 官方 26.3 专用服务端 | 官方已有的键。键名、写法（`Java Properties` 格式、UTF-8）和默认值都照官方，从官方服务端迁过来的人可以直接沿用原来的文件 |
| `bamboo.toml` | Bamboo | 官方没有的项：实体并行线程数、推挤上限、生物降频 / 休眠距离、区块生成线程数、连接护栏、代理转发、日志级别。缺省是性能优先 |

命令行版和桌面版读写的是**同一套文件**（代码在 `mc-bamboo-server/src/config_files.rs`）。
文件不存在时按默认值启动并写出带默认值和注释的文件；官方第一次启动也会写
`server.properties`，Bamboo 每次启动都把两份文件写回一遍，这样单个坏掉的值会被换成
默认值（日志里一条警告说是哪个键）、后来新增的键也会补齐。`bamboo.toml` 只写开服的人看得懂的
那几项，加上文件里手写过的高级项（见下面）。

**文件整份读不懂时拒绝启动，两份文件都原样不动**：`bamboo.toml` 有语法错、`server.properties`
里 `\u` 后面不是四位十六进制、存成了 UTF-16、没有读取权限等等。报错写明哪个文件、第几行第几列、
那一行的内容（密钥不显示）和怎么办；命令行版在最后一行，桌面版在启动失败的提示里。改好再启动即可；
也可以把坏文件改名留底，启动时会写出一份默认的，再把设置抄回去。

写回时先写同目录的临时文件再改名盖上去，中途断电不会留下半份；内容没变就不写。原文件的权限和
属主保留（`600` 不会变成 `644`），符号链接留着、换的是它指向的文件。目录里不能建文件、或者文件是
单独挂进容器的，只能原地覆盖。设成只读的文件不会被改，需要写回时报错、不启动。

## 命令行版

```bash
bamboo                                  # 用当前目录作为服务器目录
bamboo --server-dir /srv/bamboo         # 指定服务器目录
bamboo --server-dir=/srv/bamboo         # 等价写法
bamboo 127.0.0.1:25566                  # 临时覆盖这一次的监听地址，不写回文件
```

`--server-dir` 省略时，便携包使用带 `bamboo.portable` 的解压目录，单独安装的程序使用当前工作目录。位置参数 `host:port` 只覆盖这一次的监听地址，
不写回 `server-ip` / `server-port`，日志会说明覆盖了；不带它时监听地址来自
`server-ip`（空 = `0.0.0.0`）和 `server-port`。别的参数会报错退出。端口被占用、没有权限、
`server-ip` 不是本机地址时不启动，最后一行说明是哪个端口或地址、多半为什么、改哪个文件的哪个键。

启动日志里打出两个文件的绝对路径、哪些项不是默认值（密钥类只写「已设置」、
不打值）、以及官方有而 Bamboo 还没实现的键清单（见下面）。

Windows 桌面版的服务器目录为 `Bamboo.exe` 所在目录，设置页顶部显示这个路径。
把命令行版的 `--server-dir` 指到同一个目录，两边读到的就是完全相同的内容。

## `server.properties`：官方已有的项

### Bamboo 已经实现的键

| 键 | 类型 | 官方 26.3 默认值 | 作用 |
|---|---|---|---|
| `online-mode` | bool | `true` | 正版验证。打开后登录加密、每名玩家都要经过 Mojang 的 session server 确认；**关掉才能用离线账号直连** |
| `prevent-proxy-connections` | bool | `false` | 问 session server 时带上客户端 IP，Mojang 会比对玩家报备的那个 |
| `server-ip` | 字符串 | ``（空） | 监听地址，空表示监听所有网卡 |
| `motd` | 字符串 | `A Minecraft Server` | 服务器列表里显示的介绍文字 |
| `level-name` | 字符串 | `world` | 世界名字；**服务器目录 + `level-name` = 世界目录** |
| `server-port` | 整数 | `25565` | 监听端口 |
| `view-distance` | 整数 | `10` | 客户端渲染半径；Bamboo 把它夹在 2..32 |
| `max-players` | 整数 | `20` | 同时在线的玩家上限 |
| `network-compression-threshold` | 整数 | `256` | 包负载达到这么多字节就压缩；负数关闭，0 压缩每个包 |
| `enforce-secure-profile` | bool | `true` | 正版玩家的聊天必须带 Mojang 签过的公钥；没开正版验证或没取到公钥时不生效 |
| `broadcast-console-to-ops` | bool | `true` | 控制台命令的反馈要不要广播给在线 OP |
| `resource-pack` / `resource-pack-id` / `resource-pack-sha1` / `resource-pack-prompt` | 文本 | 空 | 配置阶段推送该地址的资源包。未指定 UUID 时按地址生成，提示使用 JSON 文本组件 |
| `require-resource-pack` | bool | `false` | 玩家拒绝必需资源包时断开。26.3 服务端收到下载失败回应会结束资源包配置任务 |
| `bug-report-link` | URI | 空 | 配置阶段发送暂停菜单里的问题报告链接 |
| `hide-online-players` | bool | `false` | 隐藏服务器列表悬停样本；仍显示在线人数。公开样本最多 12 人，关闭列名的玩家显示为匿名 |
| `accepts-transfers` | bool | `false` | 接受转移握手时仍经过正常登录验证，进入游戏时跳过 `server_data` |
| `log-ips` | bool | `true` | 关闭时连接日志把对端地址显示为 `IP hidden`（见「日志和崩溃报告」里的「谁没进来」） |
| `max-tick-time` | 长整数 | `60000` | 主控超过下一刻的计划时间达此毫秒数后写崩溃报告并以状态 1 结束进程。非正值关闭；主控仍在推进时，单个岛的卡死由岛检测单独处理 |
| `rate-limit` | 整数 | `0` | 每条连接在第一刻及之后每 20 刻统计入站包；平滑速率严格大于上限时断开，非正值关闭 |
| `enable-query` / `query.port` | bool / 整数 | `false` / `25565` | 提供 GameSpy4 UDP 查询。完整状态缓存 5 秒，玩家段按进服顺序列出玩家，和官方一样独立于 `hide-online-players` |
| `enable-rcon` / `rcon.port` / `rcon.password` | bool / 整数 / 字符串 | `false` / `25575` / 空 | 远程控制台使用 TCP；密码为空或端口无效时关闭。命令在主控刻边界以等级 4 执行 |
| `broadcast-rcon-to-ops` | bool | `true` | 将应广播的远程控制台命令反馈发给在线 OP，另受游戏规则 `send_command_feedback` 控制 |
| `enable-code-of-conduct` | bool | `false` | 开着时启动读服务器目录下的 `codeofconduct/`（官方 `DedicatedServer.readCodeOfConducts`）：每个 `<语言>.txt` 一份，名字转小写当语言，按行读再用换行连起来、去掉 `§` 颜色代码；文件夹不在、文件链接到文件夹外、读不了或两个文件名小写后重复时**拒绝启动**。配置阶段在标签之后、资源包之前按客户端语言发准则（找不到用 `en_us`，再没有用第一份），玩家同意后才继续；等待期间照常发心跳、不计进服时限。准则超过 32767 个字符时 Bamboo 启动就报错（官方要到发包时才编码失败）。文件夹里没有 `.txt` 时不发 |
| `enable-status` | bool | `true` | 关掉后不回应服务器列表请求（握手是 status 时直接关连接，官方 `IGNORE_STATUS_REASON`） |

GameSpy4 查询每 30 秒清扫上一周期签发的挑战。26.3 用 `Date.getTime()` 记录签发时间，却用基于 `System.nanoTime()` 的 `Util.getMillis()` 清扫，两个时间基准不同，令牌在常规运行中不会过期。Bamboo 两端都用单调时钟，让旧令牌和对应来源记录能及时释放。

### 管理服务器

管理接口在独立端口的 `/` 上提供 JSON-RPC，使用 WebSocket 文本帧。关闭时不监听端口，也不启动管理任务。
启用时，密钥不合格、TLS 初始化失败或地址绑定失败都会阻止服务器启动。
认证失败返回 HTTP 401。名单、玩家、设置和游戏规则的操作由主控在刻边界执行。
连接层接收设置变更后更新服务器列表、查询响应和登录限制。正版模式按玩家名查找时可以查询档案服务，按 UUID 查找时使用在线玩家和本地缓存。
通知包括玩家进出、名单增删、存档、规则变化、开服、关服和正版登录活动。登录活动通知至少间隔 30 秒。

| 键 | 缺省值 | 作用 |
|---|---|---|
| `management-server-enabled` | `false` | 启用管理接口 |
| `management-server-host` | `localhost` | 监听主机 |
| `management-server-port` | `0` | 监听端口，0 由系统分配，实际地址见启动日志 |
| `management-server-secret` | 随机生成 | 40 位 ASCII 字母和数字组成的密钥。缺键时生成，已有空值或非法值需在启用前更换 |
| `management-server-allowed-origins` | 空 | 允许浏览器通过子协议认证的来源，按逗号分隔并精确匹配，不要在逗号后加空格 |
| `management-server-tls-enabled` | `true` | 启用 TLS。证书加载失败会中止启动 |
| `management-server-tls-keystore` | 空 | 含私钥和证书的 PKCS#12 文件路径，相对路径从服务器目录解析 |
| `management-server-tls-keystore-password` | 空 | 密钥库口令，环境变量 `MINECRAFT_MANAGEMENT_TLS_KEYSTORE_PASSWORD` 优先 |
| `status-heartbeat-interval` | `0` | 状态心跳间隔，单位为秒，非正值关闭 |

客户端在握手中发送 `Authorization: Bearer <密钥>`。浏览器可改用
`Sec-WebSocket-Protocol: minecraft-v1, <密钥>`，同时发送允许的 `Origin`。
连接后发送 `{"jsonrpc":"2.0","id":1,"method":"rpc.discover"}` 可查询方法和通知。
密钥能管理整个服务器，请限制配置文件的读取权限。明文连接会暴露密钥，只适合受信的本地链路。

### 开着服也能改的键

桌面版、网页面板和管理接口改下面这些键时，运行中的服务器马上用上，再写回 `server.properties`，不用重启：
`motd`、`max-players`、`view-distance`、`simulation-distance`、`gamemode`、`force-gamemode`、`difficulty`、
`white-list`、`spawn-protection`、`allow-flight`、`player-idle-timeout`。界面在进程里直接递给世界，没启用管理接口
也一样，不多开端口。其余的键和 `bamboo.toml` 里的设置（`public_address` 除外）要重启才生效；直接编辑文件的，
哪一项都要重启。

### 玩法相关的键

解析在 `mc-bamboo-game/src/server_properties.rs`，照官方 `DedicatedServerProperties`；
启动时怎么套到世界上照 `DedicatedServer.initServer` 和 `MinecraftServer.loadLevel`。
常改的几项（难度、默认游戏模式、白名单、出生点保护、挂机踢出、允许飞行、模拟距离、极限模式）在界面设置页的
「玩法」一组；其余的界面上没有，要改就编辑文件。桌面版和命令行版起服前读同一份 `server.properties`、同一套规则
（`OfficialConfig::apply_to`）。

| 键 | 类型 | 官方 26.3 默认值 | 作用 |
|---|---|---|---|
| `difficulty` | 名字或编号 | `easy` | `peaceful` / `easy` / `normal` / `hard`，或编号 0–3（越界按 4 取模，官方 `ByIdMap` 的 WRAP）；名字区分大小写，认不出用 `easy`。**每次启动都盖过存档里的难度**（官方 `forceDifficulty`，无视难度锁）；`/difficulty` 只改运行值和 `level.dat`，不写回这个文件。界面和管理接口改难度时一并写回 |
| `gamemode` | 名字或编号 | `survival` | `survival` / `creative` / `adventure` / `spectator`，或编号 0–3；越界的编号和认不出的名字都是 `survival`（官方 `GameType.byId` 的 ZERO 和 `byName`）。**每次启动都盖过存档里的默认游戏模式**；`/defaultgamemode` 不写回这个文件，界面和管理接口改时写回 |
| `force-gamemode` | bool | `false` | 进服的玩家一律用默认游戏模式，不看自己存档里的；`/defaultgamemode` 同时切换所有在线玩家 |
| `hardcore` | bool | `false` | **只对全新世界生效**，之后以 `level.dat` 的 `hardcore` 为准。极限模式下难度固定 HARD，`login` 包带极限标志，死亡后重生成旁观模式 |
| `spawn-protection` | 整数 | `16` | 世界出生点周围的保护半径（X、Z 上的方形，不看 Y）。OP 名单为空、玩家是 OP、半径不大于 0 时不保护。挡开始挖方块、对着方块右键（发 `build.spawn_protection` 提示）、玩家踩农田和海龟蛋 |
| `allow-flight` | bool | `false` | 为 `true` 时不踢悬空超过 80 刻的生存 / 冒险玩家 |
| `pause-when-empty-seconds` | 整数（秒） | `60` | 空服持续指定秒数 × 20 刻后存盘并暂停，有人加入或开始冲刺时恢复。非正数关闭。 |
| `player-idle-timeout` | 整数（分钟） | `0` | 挂机多久踢出，0 不踢。`/setidletimeout` 改完**写回这个文件**（官方 `Settings.update`） |
| `white-list` | bool | `false`（官方 `true`） | 开服时白名单开不开；`/whitelist on\|off` 会写回这一项，重启后不变。OP 不受限制。0.1.0-beta.1 及更早的版本会写出 `white-list=true` 却从不生效，所以从这些版本升级、而且 `whitelist.json` 是空的目录，第一次启动会改成 `false` 并在日志里说明；名单里有人的照文件执行 |
| `enforce-whitelist` | bool | `false` | 白名单打开时，`/whitelist on` / `remove` / `reload` 之后踢掉不在名单上的在线玩家 |
| `op-permission-level` | 整数 | `4` | `/op` 新建条目的权限等级，夹在 0..=4（官方 `PermissionLevel.byId` 的 CLAMP）；不是整数用 4 |
| `chat-spam-threshold-seconds` | 整数（秒） | `10` | 聊天刷屏阈值：每条消息加 20、每刻减 1，累计到 `20 × 秒数` 就踢；不大于 0 表示不踢。OP 不踢 |
| `command-spam-threshold-seconds` | 整数（秒） | `10` | 命令刷屏阈值，算法同上 |
| `entity-broadcast-range-percentage` | 整数 | `100` | 将实体及其乘客的最大跟踪距离乘以该百分比，再取观察者视距上限；范围 10–1000 |
| `function-permission-level` | 整数 | `2` | 启动和重载时用该权限编译函数。整数夹到 0–4，解析失败用 2 |
| `simulation-distance` | 整数 | `10` | 各维度中玩家周围的模拟半径，影响实体活动、随机刻和自然刷怪；进服包独立发送这个值 |
| `initial-enabled-packs` / `initial-disabled-packs` | 逗号分隔的包名 | `vanilla` / 空 | **只对全新世界生效**（没有 `level.dat`，官方 `Main.loadOrCreateConfig`）：先选启用表里的包，找不到的只记 `Missing data pack`；再自动加上其余新包，禁用表里的除外。之后以 `level.dat` 的 `DataPacks` 为准。按 `Splitter.on(',').trimResults()` 切开。官方新世界允许包打开实验特性，Bamboo 不支持实验特性，要求实验特性的包照旧不加载 |
| `region-file-compression` | 名字 | `deflate` | 区块、实体、POI 区域文件新写的区块用哪种压缩：`deflate`（zlib）或 `none`（不压缩），区分大小写；已有的区块按各自的压缩 ID 读。官方还认 `lz4`，Bamboo 写不了 LZ4，记一条警告后用 `deflate`；别的名字照官方记一条错误、用 `deflate`。原文照写回 |
| `max-chained-neighbor-updates` | 整数 | `1000000` | 一串邻居更新（官方 `CollectingNeighborUpdater`）最多排多少条，超过的跳过并记一条错误日志；负数不限，坏值用默认 |
| `max-world-size` | 整数 | `29999984` | 世界边界的绝对最大值（`absoluteMaxSize`），读进来夹到 1..=29999984、写回夹过的值，坏值用默认。开服时在读回 `world_border.dat` 之后设上（官方 `MinecraftServer.createLevels` 的 `setAbsoluteMaxSize`），会跟着 `initialize_border` 发给客户端 |

读配置文件启动时这些键一律生效，所以**命令行版和桌面版新开的服务器默认是生存模式**
（官方默认），不再是创造模式；想要创造模式就写 `gamemode=creative`。
`tools/probe.sh` 和 `tools/mc-bamboo-memprof/run.sh` 写的 `server.properties` 已经带上这一行。
出生点保护同理默认半径 16、对不在 OP 名单里的玩家生效；探针里的旁观者不是 OP，要在出生点
右键工作台，所以 `tools/probe.sh` 另外写了 `spawn-protection=0`（原版用同样的配置也会挡住它）。
`ServerConfig::default()`（嵌入用法）不读这些键：难度 EASY、默认创造模式、没有出生点保护、
`allow-flight` 关、不写回文件。

水桶、玻璃瓶和刷怪蛋检查射线落点是否受保护。玩家发射弹射物改变营火、紫颂花、饰纹陶罐、
滴水石锥和 TNT 时也检查保护；左键攻击盔甲架、画、物品展示框和坐垫同样受保护。
着火的玩家融化细雪、让炼药锅降一层前同样查出生点保护（`Player.mayInteract`），弹射物按主人查。

### 世界生成相关的键

世界生成接进游戏后，这四个键生效（解析在 `mc-bamboo-game/src/world_options.rs`，
接进流水线见 `docs/worldgen.md`）。界面设置页的「世界生成」一组直接编辑这四项：
种子输入框（留空 = 随机）、世界类型下拉、生成结构开关，世界类型是超平坦时还能编辑
`generator-settings` 的 JSON 文本；保存时按官方 `Properties.store` 的写法写回
`server.properties`（值里的 `:` 等字符转义成 `\:`），往返和命令行版读写同一份文件。
`level-type` 保存时归一成注册名，旧名 `default` / `largebiomes` 会写成
`minecraft:normal` / `minecraft:large_biomes`（语义不变）。

| 键 | 类型 | 官方 26.3 默认值 | 作用 |
|---|---|---|---|
| `level-seed` | 字符串 | ``（空） | 空 = 随机种子（首次存档时写进 `world_gen_settings.dat` 后固定）；数字按 `Long.parseLong`；其它字符串按 `String.hashCode()` |
| `level-type` | 字符串 | `minecraft:normal` | 世界预设。认 `normal` / `flat` / `large_biomes` / `amplified`（含旧名 `default` / `largebiomes`）；查不到回退 `normal` 并记日志；**新世界默认 normal，不再是超平坦** |
| `generator-settings` | JSON | `{}` | 只在 `flat` 预设生效，`FlatLevelGeneratorSettings.CODEC` 的 `layers` / `biome` / `features` / `lakes` / `structure_overrides`；坏 JSON 回退默认超平坦预设 |
| `generate-structures` | bool | `true` | 控制新区块的结构起点与放置（噪声世界和超平坦都生效），也写进 `world_gen_settings.dat`；关掉不影响地物和湖 |

**只对全新世界生效**：世界存在 `data/minecraft/world_gen_settings.dat` 时，种子、
世界类型和 flat 预设一律以存档为准，`level-type` / `level-seed` 改了也不影响老存档
（官方行为）。四种 `level-type` 的差别：三种噪声世界共用 `minecraft:overworld`
群系预设，只是 `NoiseGeneratorSettings` 不同（`normal`=`overworld`、
`large_biomes`=`large_biomes`、`amplified`=`amplified`）；`flat` 对应 `FlatLevelSource`。默认超平坦预设选要塞和村庄；
自定义预设省略 `structure_overrides` 时选固定群系适用的全部内置结构集，显式 `[]` 不选任何集。
`generate-structures=false` 时地物阶段不放结构件（村庄、要塞等），地形、`features` 和 `lakes` 照常生成。

**和 `ServerConfig::default()` 的关系**：写出来的文件和这份表格一律用官方默认值；
`ServerConfig::default()` 是「不读配置文件」的嵌入用法（单元测试、oracle、probe、
压测工具的内置 `serve`）的默认值，保持 Bamboo 原来的取值（`motd=A Bamboo Server`、
`view-distance=8`、`online-mode=false`）。对拍和 probe 不读配置文件，所以不受官方默认值
影响；命令行版和桌面版读文件，默认就是官方值。

### 官方有、Bamboo 还没实现的键

读进来原样保留、写回时原样写出去，不报错。启动时用一条日志列出这些键
「现在不起作用」。官方 26.3 默认文件一共 69 个键，Bamboo 实现了 64 个（代码里的
`IMPLEMENTED`），还没实现的共 **5 个**。另有 2 个旧版遗留键
（`announce-player-achievements`、`resource-pack-hash`）官方 26.3 默认文件里已经没有，
读到时按未知键原样保留，不算进这 5 个。限制合成是世界游戏规则：`/gamerule limited_crafting true` 会让合成格只给出允许的配方，规则随世界存档。

按原因分组：

- **对应的功能 Bamboo 有，但这个键还没接**：
  - `sync-chunk-writes`：**已知差异，有意不做**。官方默认 `true` 时区域文件带 `DSYNC` 打开
    （`RegionFile` 的 `StandardOpenOption.DSYNC`），每写一个区块都等落盘。Bamboo 为了性能不这么做：
    区块在后台成组写入，每次 `/save-all [flush]` 的栅栏和正常关服会同步刷盘，平时不逐次同步。
    这个键读进来原样保留，不起作用；断电时最近一轮自动保存之后的区块可能没落盘。
- **对应的功能 Bamboo 还没有**：
  `text-filtering-config` / `text-filtering-version`（没有文本过滤）、
  `enable-jmx-monitoring`、`use-native-transport`（Netty 专属）。

键和值的转义照 Java `Properties.store`（`=`、`:`、
`#`、`!`、反斜杠、开头的空格），读回来时按 `Properties.load` 还原，反复写回不会
把反斜杠越堆越多。

官方键之外的键（未来版本新增的、或者用户自己加的）也原样保留，另用一条日志说明
「未知键已保留」，不算进上面那份清单。注释行不保留——官方 `Properties.store`
也不保留。

### 值非法时怎么办

照官方 `Settings.get` 的行为：

- `difficulty` / `gamemode` / `op-permission-level` 的规则见上面「玩法相关的键」的表格；
  写回时一律换成规范写法（难度和游戏模式写名字，权限等级写夹过的整数）。
- 整数用 `Integer.parseInt`；解析不了就用默认值，并把这个默认值写回文件
  （例如 `view-distance=abc` 会变成 `view-distance=10`）。Bamboo 另外把
  `view-distance` 夹在 2..32，`server-port` 由 `TcpListener::bind` 检查。
- 布尔用 `Boolean.valueOf`：只有忽略大小写等于 `true` 才是真，**其它任何值都是 false**
  （例如 `online-mode=YES` 等于关闭，`true` 后面多一个空格也是关闭）。既不是 `true` 也不是
  `false` 时 Bamboo 另外记一条警告。
- 字符串不解析，原样使用。
- 同一个键写了几次用最后一次（官方是一张表，后写的盖掉先写的），值不同时记一条警告。
- 编码照官方 `Settings.loadFromFile`：先按 UTF-8 严格解码，解不开就整份按 ISO-8859-1 重读。
  GBK 存的中文这样读出来是乱码，日志会列出受影响的键；把文件另存为 UTF-8 再改回来。
- 官方读不了文件（权限等）时用全默认值、随后盖掉原文件，Bamboo 有意不同：拒绝启动，见开头。

## `bamboo.toml`：Bamboo 自己的项

**缺省是性能优先**（用户 2026-12-01 定的准则）：远处的生物降频、休眠，推挤有上限，
实体并行算，寻路晚一刻、被困 / 睡觉的村民少想几次。玩家体感差距不大的不一致可以接受；
和官方的差别见下面「缺省和官方的差别」和 README。

文件里只有开服的人看得懂、可能要改的几项，每一项上面有中文说明。第一次启动只写这几项；
其余是「排查用的高级项」（见下面），文件里不写、界面上也没有，缺省直接取性能值——
手写进文件照样生效，写回时原样保留（值等于缺省也留着）。全部是启动时读一次，改完要
重启服务端才生效。

| 键 | 类型 | 默认值 | 作用 |
|---|---|---|---|
| `entity_threads` | 整数 | `0`（自动） | 实体（生物、掉落物等）用几条线程一起算。`0` = 自动：逻辑核数的一半，封顶 8，不到 2 条时不并行；和区块计算池分开算，实体工作池提了调度优先级，和生成线程抢 CPU 时先排上（`mc_bamboo_game::recommended_entity_threads`；14 核是 7 条、8 核 4 条、4 核 2 条、2 核不并行）。`1` = 不并行，一个一个算，和官方逐位一致。`≥ 2` = 用这么多条线程。合法范围 0..=256 |
| `max_entity_collisions` | 整数 | `8` | 每只生物每刻最多被推挤几次（Paper 的 `collisions.maxEntityCollisions`，缺省同 Paper）。挤成一团的生物散开得慢，`maxEntityCramming` 的伤害规则不变。`0` = 不限，和官方一样。合法范围 0..=4096 |
| `mob_throttle_distance` | 整数（格） | `32` | 生物降频距离：到最近非旁观玩家的水平距离超过它，目标选择器 / `GoalSelector` / 大脑每 2–4 刻才跑一次（越远越稀），移动物理、导航、计时器仍每刻照跑。`0` = 不降频。合法范围 0..=4096 |
| `mob_sleep_distance` | 整数（格） | `64` | 生物休眠距离：超过它每刻只推进计时器，每 20 刻做一次完整 tick 但不主动走动；休眠太久的按类别令牌桶轮流唤醒（Paper `wake-up-inactive` 的数）。`0` = 不休眠。合法范围 0..=4096 |
| `chunk_worker_threads` | 整数 | `0`（自动） | 区块计算池的线程数：区块的解析、生成和存盘序列化放到多少条常驻后台线程上做。`0` = 自动：真实地形（多阶段生成）的世界起「逻辑核数减一」条线程，至少 2 条（和官方 `Util.getMaxThreads` 一样，留一个核给每刻都要等的线程）；超平坦世界在世界线程上内联做 |
| `spawn_per_player_cap` | 布尔 | `true` | 自然刷怪按玩家算上限：每名玩家附近的同类生物不超过官方 `maxInstancesPerChunk`。`false` 只剩官方的全局上限 `maxInstancesPerChunk * 刷怪区块数 / 289` |
| `public_address` | 字符串 | 空 | 朋友连接用的地址：域名或公网 IP，可以带端口。设置页「基本 → 给朋友的地址」。只给桌面版和网页面板的总览页显示、复制，不影响监听，改了不用重启；空着时界面显示局域网地址 |
| `pre_play_timeout_seconds` | 整数（秒） | `30` | 一个连接从握手到进入游戏的总时限，超时断开 |
| `max_pre_play_connections` | 整数 | `1024` | 同时处于握手、登录、配置阶段的连接上限，超出的连接直接丢弃 |
| `keep_alive_seconds` | 整数（秒） | `15` | 心跳间隔；必须小于客户端的 30 秒读取时限 |
| `forwarding` | `off` / `legacy` / `modern` | `off` | 代理转发模式：BungeeCord 旧式或 Velocity 现代。和 `online-mode` 互斥 |
| `forwarding_secret` | 字符串 | `""` | Velocity 现代转发的签名密钥，和代理的 `forwarding.secret` 内容相同 |
| `backup_interval_hours` | 整数（小时） | `24` | 开服时每隔几小时自动备份一次世界，见 [running.md](running.md#自动备份)。`0` = 不自动备份。合法范围 0..=720 |
| `backup_keep` | 整数 | `3` | 最多留几份自动备份，多的从最旧的删起；手动备份不会被删。合法范围 1..=50 |
| `log_level` | 字符串 | `info` | 控制台（终端和桌面 APP 界面）和 `logs/latest.log` 的日志级别，认 `error` / `warn` / `info` / `debug` / `trace`；别的值回落 `info` 并记警告。见下面「日志和崩溃报告」 |

### 排查用的高级项

不写进文件、界面上没有，缺省就是表里的值。排查问题时手写进 `bamboo.toml` 照样生效，
写回时原样保留；删掉那一行就回到缺省。启动日志会列出文件里手写了哪几项。

| 键 | 缺省 | 说明 |
|---|---|---|
| `mob_wakeups_scale` | `1` | 休眠生物限量唤醒名额的倍率（1 = Paper 缺省：动物 4 / 怪物 8 / 飞行怪物 8 / 其它 4 只每刻），0..=16 |
| `mob_pathfinding_phase` | `true` | 独立寻路阶段：请求挂起一刻，阶段末尾统一去重、排优先级、按节点预算算，结果下一刻开头交给生物；转向最多晚 1 刻。`docs/mob-entity-design.md` 4.8 |
| `mob_pathfinding_budget` | `0` | 每个岛每刻最多展开的 A* 节点数，0 = 65536，0..=1048576 |
| `mob_pathfinding_fail_cooldown` | `true` | 同一只生物连续寻路失败超过 10 次后 40 刻内不再算它的请求（Paper 的数） |
| `villager_lobotomize` | `true` | 被困村民降频（Purpur 的 lobotomize）：四个水平邻格都走不通的村民按间隔跑大脑；被打、遇敌、恐慌、袭击、交易、钟声时立刻回到每刻 |
| `villager_lobotomize_interval` | `100` | 被困村民的大脑间隔（刻），1..=6000 |
| `villager_lobotomize_wait_trade_lock` | `true` | 只对已锁定交易（`xp > 0`）的被困村民降频，不挡新村民认领工作站 |
| `villager_sleep_brain_interval` | `5` | 睡着的村民每 N 刻跑一次大脑（钟声、敌对生物、恐慌时豁免），0 = 每刻，0..=6000 |
| `redstone_cache` | `false` | 红石缓存（实验）：结果逐位一致，只对大型红石线阵列有收益，见 `docs/redstone-cache-design.md` |
| `island_threads` | 逻辑核数一半，夹在 2 到 8 | 岛的 tick 线程数，见下面「岛的 tick 线程」。没写时每次启动按这台机器算 |
| `islands` | `true` | 多岛，见下面「多岛」 |
| `island_dead_seconds` | `30` | 多岛时一个岛卡死多久判为死岛，5..=3600 |
| `director_mode` | `"thread"` | Director 的推进方式；`"tick"` 只在世界线程上按整刻推进，排查区块加载问题时对比用（`docs/performance-optimizations.md` §38、§39） |
| `deliveries_per_tick` / `reclaims_per_tick` | `64` / `64` | Director 信箱每刻最多交付 / 收回多少个区块，0 = 不限 |
| `worldgen_terrain_cache_mb` / `worldgen_feature_cache_mb` / `worldgen_cache_idle_seconds` | `80` / `64` / `30` | 世界生成缓存，见下面「世界生成缓存」 |
| `auth_connect_timeout_seconds` / `auth_read_timeout_seconds` | `5` / `5` | 连接 Mojang session server、等它回下一段字节的时限 |
| `log_file_level` | `""` | `logs/latest.log` 单独的级别，留空 = 和 `log_level` 一样 |
| `log_filter` | `""` | 追加的 `EnvFilter` 指令，按模块细调级别（例如 `mc_bamboo_game::director_host=trace`） |

**老版本写出的文件**：以前每次启动都把全部键连同当时的缺省值（精确模式：0 / false）写回
文件，分不出哪些是开服的人自己选的。第一行还是老注释
（`# Bamboo 服务端自己的配置。官方 server.properties 里的项不在这里。`）的文件读进来时，
值等于老版本缺省值的键当成没写、取现在的缺省，和老缺省不同的值照留；写回一次之后就是
新格式，之后不再动它。启动日志会列出这次换掉了哪些键。

### 缺省和官方的差别

缺省配置下和官方逐位一致的模式相比，玩家可能注意到的差别（每一项都可以在上面的表里
调回官方的做法）：

1. **远处的生物反应慢一点**（`mob_throttle_distance = 32`）：32 格外的生物每 2–4 刻才决策一次，
   反应晚 0.1–0.2 秒。
2. **更远的生物休眠**（`mob_sleep_distance = 64`）：64 格外的生物基本不动，每 20 刻才完整 tick
   一次；靠生物自己走进陷阱的远处刷怪塔会变慢。
3. **挤成一团的生物散开得慢**（`max_entity_collisions = 8`）：每只每刻只处理前 8 次推挤，
   挤压伤害照旧：挤满 `max_entity_cramming`（缺省 24）只时，生物和玩家都会掉血。
4. **生物寻路晚一刻**（高级项 `mob_pathfinding_phase`）：转向最多比原来慢 0.05 秒；连续寻路失败
   的生物歇 2 秒再算，够不着的怪重试变稀。
5. **被困在隔间、已锁定交易的村民每 100 刻才想一次**，睡着的村民每 5 刻想一次（高级项
   `villager_*`）；遇敌、受伤、恐慌、交易、钟声时立刻恢复每刻。
6. **实体并行**（`entity_threads` 自动）：实体看到的是这一刻开始时的样子，物品合并最多晚一刻，
   TNT 的击退晚一刻体现在物理上，漏斗吸走物品后物品自己这一刻的 `age` 和位置仍按未被吸走算。
7. **多岛和分离驱动**（高级项 `islands` / `island_threads`）：区块交付晚一刻，跨岛的传送、命令反馈、
   聊天晚一到几刻（见下面「岛的 tick 线程」「多岛」）。

不属于差别的：方块状态、`Effect` 顺序、实体 ID 分配、新实体的随机源播种、`level.random`
的消费序列。同一个岛内部结果仍然是确定的：同样输入、不同线程数，结果相同。

**对拍、探针和单元测试仍跑官方逐位一致的精确配置，不靠缺省值**：进程内的对拍和测试用
`ServerConfig::default()` / `WorldConfig::default()`（嵌入用法的缺省，生物和实体各项都是官方的
值，不读 `bamboo.toml`）；`tools/probe.sh` 精确那一遍在临时服务器目录的 `bamboo.toml` 里把
`entity_threads = 1`、`max_entity_collisions = 0`、两个距离 0、寻路阶段 / 失败冷却 / 两种村民降频
关掉显式写上，`PROBE_ISLANDS=default PROBE_ISLAND_THREADS=default`（或 `PROBE_CONFIG=default`）
那一遍不写，跑新的缺省值。`bamboo-loadtest serve` 缺省也是嵌入用法的精确配置，加
`--server-defaults` 换成 `bamboo.toml` 的缺省。

**实体并行驱动**在齐步时可用主控的实体池。分离时，执行岛的线程按需创建并复用
自己的实体池。同一条线程先后执行不同的岛时可以复用这个池。
剖析器把这段记成 `entity_compute` 和 `entity_commit` 两段，串行驱动仍是 `entities` 一段。
3000 个掉落物加 300 个下落方块的场景里 8 线程整刻快 4.0 倍；2000 头牛的牧场 2.3 倍，
350 只牛挤一格的刷怪塔没有收益（落地阶段串行，靠推挤上限）。

### 区块计算池

`chunk_worker_threads`（`world-model-design.md` 5.3、第 12 节）：

- **0（默认）= 自动**：真实地形（多阶段生成）的世界起「逻辑核数减一」条线程，至少 2 条
  （用户 2026-12-09 决定，和官方 `Util.getMaxThreads` 一样；之前是核数一半、夹在 2 到 8）；超平坦世界用内联执行器，区块的解析、生成、
  存盘序列化在世界线程上当场做完，精确模式、oracle、probe、单元测试都用它。
- **≥ 1**：起这么多条常驻线程（线程名 `bamboo-chunk-worker-N`），Director 派出的
  解析、每个生成阶段、卸载存盘的序列化交给它们，结果在下一刻开头收回。
  读写文件仍在单独的 IO 线程上。
  任务要等别的线程正在算的同一份地形或地物时让出名额，由备用线程（另起一半数量，平时睡着）接着跑
  排队的任务，所以同时在算的仍是这么多条。
- **区块内容和线程数无关**：同一场景用 0 和 4 跑，盘上的字节逐个相同（有测试）。
  不同的只是区块**到达的时刻**：池子算完的结果最早下一刻才交付，所以开着池子时
  区块可能比内联晚一两刻出现。
- 调试用的环境变量 `BAMBOO_FAKE_GEN_DELAY_US=<微秒>` 让超平坦生成器每个区块多睡
  这么久，模拟慢的生成器，只用于测量，不进配置文件。

### 世界生成缓存

以下三项是 `bamboo.toml` 的高级项（文件里不写、界面上没有，手写进文件照样生效），重启服务端后生效。
它们只影响重新计算的频率和内存，不会改动世界生成结果或卸载已交付的区块。

| 键 | 默认值 | 范围 | 作用 |
| --- | ---: | ---: | --- |
| `worldgen_terrain_cache_mb` | 80 | 0–4096 | 进程级 CARVERS 地形缓存载荷预算（MiB）；2/5 留给调色板压缩冷层。0 不保留条目。 |
| `worldgen_feature_cache_mb` | 64 | 0–1024 | 进程级地物写增量缓存载荷预算（MiB）。0 不保留条目；跑图时设得太小会反复计算邻居地物。 |
| `worldgen_cache_idle_seconds` | 30 | 0–3600 | 区块计算池无在途任务，且距上一次缓存查询达到该秒数，就清空两份缓存。0 只禁用空闲清理，不禁用按依赖释放和上限淘汰。 |

在线玩家超过 5 名时，前两项按人数等比放大，最多 8 倍，两份合计不超过机器内存的十分之一（不会低于上面的值），
让分头跑图的玩家不必反复重算同一片地形。地形缓存里没压缩的热层最多只放大 2 倍，多出来的都给冷层。
在热层里待了 10 秒的地形也会压进冷层。
预算不包含在途任务、仍被引用的快照、生成器、表和队列自身的开销，不能当作进程内存上限。
测量见 [世界生成缓存压测](performance-optimizations.md#23-世界生成缓存按依赖与空闲释放)。

### 岛的 tick 线程

世界线程运行主控，负责全局状态和每维度的 Director 宿主。每座岛持有一个维度内的
区块、方块实体、玩家及其他实体。关闭 `islands` 会停止同一维度内的拆岛。具体阶段见
[服务端设计](design.md)。

- **`island_threads = 0` 齐步执行**。主控直接推进岛。跨维度时先跑完各岛世界段，
  再跑各岛玩家段。需要固定顺序的对拍和测试显式选用这个模式。
- **`island_threads ≥ 1` 分离执行**。主控先让停放的岛收信，收入站、推进天气和时钟。
  岛在工作线程上处理本地请求、光照、方块、实体和玩家同步。主控同时推进 Director，
  给运行中的岛投信。关闭多岛时主控等全部岛交回，默认开启多岛时按下文的混合驱动推进。
- **出站和时序**。岛线程跑完一刻就刷出玩家缓冲，再编存盘快照。主控在交回后处理排队的
  全局改动，计分板和延迟广播等后续数据可以另一次刷出。交付给运行中岛的区块要等它
  下次收信。`/save-all` 需要等涉及的岛停放以及写入回执，成功消息可能晚到。
- **栅栏**：`/save-all`、`/stop` 和关服都在岛停放之后做，存下的是这一刻结束时的世界
  （有测试：最后一刻里掉下去的沙子在盘上已经是空气）。关服请求到达时岛还在跑，主控
  再等它 10 秒；还不回来就当它卡死了，不再等：`level.dat` 和 `data/` 照常写、主控手里
  已有的区块快照写完、世界目录的锁放掉，日志里列出岛上存不下来的区块，然后退出。
  关闭多岛且没有关服请求时，主控会继续等，每 10 秒记一条「岛的一刻还在跑」。
- **崩溃**：岛在 tick 线程上 panic 时，线程把 panic 连同岛一起交回，主控在世界线程上
  原样重新抛出，走原来的「世界线程 panic → 关服、告诉玩家原因」那条路，不会静默挂起；
  tick 线程整个没了（交回的通道断开）同样当成崩溃。
- **线程数**：一个岛一刻只用得上一条 tick 线程；多岛时按岛派发，尽量回到上次那条线程，
  岛比线程多时多出来的进公共队列，谁先空出来谁接。**默认是逻辑核数的一半，夹在 2 到 8
  之间**（`mc_bamboo_game::recommended_island_threads`，`bamboo.toml` 里没写时每次启动按这台
  机器算；拿不到核数时按 2）。理由（第 10 步 d 段的测量，`docs/profiling.md`
  第 16 节）：① 至少 2 条：只有 1 条时一个过载的岛占着它，别的岛都排在后面，
  `islands-heavy-4` 里四个岛一起掉到 7–15 TPS；2 条起只有重岛掉、其余三个稳在 20 TPS。
  ② 一半：另一半留给主控线程、连接层、区块计算池、IO 线程和机器上的别的进程；
  `islands-16` 在 14 核的机器上 4 条和 8 条的每刻均值都降到多岛关着时的约 0.2 倍（0.23
  对 0.21），8 条的交接 p95 在机器忙时到几毫秒（线程被唤醒得慢）。③ 最多 8：岛再多也只按 8 条并行，空着的线程不占 CPU。
  同一维度只有一座岛时，多给的线程可接其他维度的岛。
- **剖析器**（`BAMBOO_PROFILE`）分离时多记三项：`master_busy`（主控线程这一刻自己干活
  的时间）、`island_busy`（岛在 tick 线程上的时间）、`island_handoff`（派出到线程开跑，
  加上岛跑完到主控接着干活）；`delivery` 阶段记的是并行那段里主控推进 Director 的耗时。
- **环境变量 `BAMBOO_ISLAND_THREADS=<n>`**：设了就盖过 `bamboo.toml` 和代码里的缺省，
  但不写回文件（启动日志会说明值来自环境变量）。对拍、探针（`tools/probe.sh` 缺省设成 0，
  `PROBE_ISLAND_THREADS=default` 时不设）和测试整进程切精确模式用它。代码里显式给的
  `WorldConfig.island_threads` / `ServerConfig.island_threads` 不受它影响。
  第 6 步的 `BAMBOO_ISLAND_DRIVE` 已经删掉，由它取代：`lockstep` 对应 `0`，`detached`
  对应 `≥ 1`。

### 多岛

`islands`（`island-implementation-plan.md` 第 5 节、第 6 节第 10 步）。**默认开**。分区器
把相距很远（已加载的区块之间隔着至少几个空区块）的玩家群拆成各自的岛，靠近了再合并。

有岛线程时各岛并行推进，各有自己的时钟。主控按目标刻率（默认每秒 20 刻）推进，
到截止时间仍未交回的岛单独记欠刻，采用混合驱动。

- **只有一个岛时**（玩家都在一处）和多岛关着几乎一样：每刻多花约 10 µs 的记账
  （分区器、截止时间、落地检查）。
- **一个岛过载只拖慢它自己**：落后的岛自己追赶，落后超过 2 秒就丢掉欠的刻（日志
  「an island can't keep up」），别的岛和主控照常 20 TPS。前提是 tick 线程不止一条。
- **判死**（计划 5.6）：一个岛的同一刻在 tick 线程上连续跑超过 `island_dead_seconds`
  （默认 30 秒）就判为死岛：它的玩家被断开（提示这一片世界停止响应、上次存盘之后的改动
  丢了、请重连）、它的区块从上次存盘
  重新加载、日志记一条 `ERROR`；服务端和别的岛不受影响。正常的慢（重的命令、区块洪峰）
  到不了 30 秒。环境变量 `BAMBOO_ISLAND_DEAD_SECONDS` 在运行时盖过它；桌面端界面上没有
  这一项。
- **命令**：玩家命令和控制台命令都等全部岛停放再执行（计划 5.5.2）。选择器和 `if block`
  这类条件逐个岛看，要动哪个岛就只在那个岛上动，花的时间和世界加载了多大基本无关
  （计划 4.5.1）。一件事同时要几个岛的地时（`/clone` 从一个岛到另一个、把生物传送到别的
  岛），才把这几个岛临时拼成一个，做完按原样拆回去。拼和拆的耗时和这几个岛已加载的区块数
  成正比，**每 1000 个已加载区块合计约 6.5 ms**，那一刻的整刻耗时相应变长。还会拼上全部岛的
  只有 `/place`、`/locate`、`/spreadplayers`、`/spectate`、`/waypoint`、`/test` 和
  `/fetchprofile`，别放进每刻都跑的循环。权限不够用这条命令的人发它不拼。数据包的 `#tick`
  函数、计划事件和命令方块不走这条路：它们在各自的岛上跑，从来不拼。
- **玩家来回跑的服务器**：很多人在相距很远的几处之间频繁往返时，路上的人和身后还没卸载
  的区块会把几处一直连成一个岛（`profiling.md` 第 17 节），这时和多岛关着差不多；玩家
  各自长时间待在远处时并行的收益最大。
- **和精确模式的差异**（全部列在 `world-model-design.md` 第 13 节）：跨岛的传送、命令
  反馈、聊天投递晚一到几刻；各岛的时钟可以短暂不同步（落后的岛在追）；天气的随机序列
  和官方不同（主控用自己的随机源）；岛内的一切和一个岛时相同。
- **精确模式**：`islands = false` 并且 `island_threads = 0`。对拍、探针和要求逐位一致的
  测试都显式选它，不靠缺省值。
- **环境变量 `BAMBOO_ISLANDS=0|1`**：在运行时盖过文件里的值，不写回文件。

### 世界时间、昼夜时钟与天色（全局状态）

新世界主世界和末地的 `Clock` 都用官方初值（0 刻、流速 1、不暂停），`advance_time`
规则为真时每刻推进，`advance_weather` 规则为真时天气倒计时推进。主控在天气阶段之后、
方块刻之前按官方 `Level.updateSkyBrightness` 从主世界时钟 +
`SKY_LIGHT_LEVEL`（`minecraft:day` 时间线关键帧）+ 雨 / 雷暴的渐变强度算出
`sky_darken`，随全局快照一起发布给每个岛；精确模式的 `World` 与并行
`SourceView` 读同一份值，多岛时每个岛看到的都是同一份全局时间算出的天色。
出站时间同步照官方：进服 / 重生发两份时钟整表，`/time` 只发被改的时钟，
`/gamerule advance_time` 发整表，每 20 刻发一次只带 `gameTime` 的空表；
客户端收到的流速在时钟暂停或规则关闭时为 0。

### 不在文件里的项

- 在线模式默认从 `https://discovery.minecraftservices.com/minecraft/client` 发现三个服务地址。
  在 `discovery` 下分别读 `authentication.endpoints.getPublicKeys.uri`、
  `session.endpoints.verify.uri` 和 `profiles.endpoints.getByName.uri`。生产环境只接受 HTTPS。
  官方先读虚拟机系统属性 `minecraft.api.env`（忽略大小写的 `prod` 或 `staging`），
  无法识别才读 `minecraft.api.discovery.host` 指定的完整地址，二者都没有就用生产环境。
  这些属性不属于环境变量或 `server.properties`。Bamboo 沿用生产环境，不模拟虚拟机属性。
  本地测试可由代码指定 `ServerConfig.session_server_url`，此时直接访问该会话地址，
  只从同源的 `/publickeys` 取公钥，按需从同源的 `/minecraft/client` 发现名字查询地址。
- 四份管理名单（`ops.json`、`banned-players.json`、`banned-ips.json`、
  `whitelist.json`）和档案缓存 `usercache.json` 固定在服务器目录里，不单独配置。
  名单写坏了照官方当成空名单（只坏一条就跳过那一条），启动时的警告说明是哪个文件、坏在哪里。
  之后用命令改这份名单会重写整个文件，重写之前先把坏的那份复制成 `<文件名>.broken`（已经有了就
  `.broken-2`……），日志写明位置，把缺的人从里面抄回来。文件读不出来（例如没有权限）时不重写，
  这次改动只在本次运行有效，日志记一条 ERROR。写坏的 `whitelist.json` 不会让白名单自动关掉。
- `BAMBOO_PROFILE=<秒>`（剖析器）和 `BAMBOO_TEST_LOADED=1`（测试走已加载模式）
  是调试用的环境变量，保持环境变量，不进配置文件。`log_level` / `log_file_level` /
  `log_filter` 是 `bamboo.toml` 里的项（见上面表格和「日志和崩溃报告」）；`RUST_LOG`
  环境变量设了就完全盖过这三项，优先级最高，不写回文件。
- `BAMBOO_ISLAND_THREADS=<n>`：盖过 `island_threads`，见上面「岛的 tick 线程」。
- `BAMBOO_ISLANDS=0|1`、`BAMBOO_ISLAND_DEAD_SECONDS=<秒>`：盖过 `islands` /
  `island_dead_seconds`，见上面「多岛」。
- `BAMBOO_PROFILE_ISLANDS=1|2`：分区器的统计进剖析报告；`2` 另外每刻全量重算对照，并在每次
  照做拆合之后断言多岛的全部不变量（release 构建也查，长时间压测用，主控每刻多花几到十几
  毫秒）。
- `BAMBOO_ISLAND_MERGE_DISTANCE` / `BAMBOO_ISLAND_SPLIT_DISTANCE` / `BAMBOO_ISLAND_SPLIT_DELAY`：
  只给调参对比用，盖过分区器的合并距离（缺省 2 个 section）、拆分距离（4）和拆分迟滞
  （200 刻）；组合不合法（合并距离 < 1、拆分距离不大于合并距离）就整组用缺省并警告，设了
  就在启动日志里警告一次。正式运行不要设。
- 精确节拍（`BAMBOO_TICK_SLEEP` / `BAMBOO_TICK_SPIN_MAX_US` / `BAMBOO_TICK_QOS`）
  已于 2026-11-12 废弃并删除，见 `performance-optimizations.md` 第 6 节。

### 值非法时怎么办

- 整份 TOML 语法错、不是 UTF-8、读不了：拒绝启动，文件不动，见开头。文字要加英文双引号，
  开关写 `true` 或 `false`（不加引号）。
- 语法对但某个键类型不对、或者超范围：只把**这一项**换成默认值，警告里写文件名、
  键、原值和用的默认值；其它项照读。和官方 `server.properties` 逐键回落一致。
- 代理转发写错：拒绝启动，文件不动，报错指出是哪一行、怎么改。`forwarding` 只认
  `off` / `legacy` / `modern`，`modern` 必须填 `forwarding_secret`。这一项不会退回 `off`：代理后面的
  服务器开的是离线模式，关掉转发后，谁都能绕过代理直接连进来，冒用任何人的名字。
- 未知键（多半是写错了名字）不起作用，记一条警告列出它们；写回时原样留在文件末尾的
  「不认识的项」里，不会丢。
- 所有来自文件的数值都不会触发 panic：实体线程数夹在 0..256、区块计算线程数和岛的 tick 线程数夹在 0..64、信箱预算夹在 0..65536、
  心跳夹在 1..29 秒。
- `log_level` 不在五个级别里、或者不是字符串：回落 `info` 并记警告；`log_file_level` 同理回落成空（跟随
  `log_level`）；`log_filter` 不是字符串时回落空串。拼成的 EnvFilter 指令里若还有非法的模块指令，
  `EnvFilter::new` 会按 lossy 规则忽略那一条，不会让服务端启动失败。

## 日志和崩溃报告

命令行版和桌面 APP 都在**服务器目录**里建两个目录，和 `server.properties` / `bamboo.toml` 同级：

| 路径 | 内容 |
|---|---|
| `logs/latest.log` | 本次运行的日志，行首是本地时间。专用写线程 `bamboo-log-writer` 落盘（控制台另有一条 `bamboo-log-console`），发出日志的线程只把一行拷进内存、往通道投一次，不等磁盘也不等控制台；排队有上限（文件 64 MiB、控制台 8 MiB、APP 界面 10000 行），哪一路卡住只丢那一路超出的行并记下丢了几行，控制台卡住时文件照样完整 |
| `logs/YYYY-MM-DD-N.log.gz` | 照官方 Log4j 配置归档：启动时归档上一份（非空的）`latest.log`，开着跨过零点时再滚动一次。日期是被归档内容的那一天（启动时取旧文件的最后修改日期），N 从 1 起取那天没用过的最小号。压缩失败时是不压缩的 `YYYY-MM-DD-N.log` |
| `crash-reports/crash-YYYY-MM-DD_HH.MM.SS-server.txt` | 任何线程 panic 时的崩溃报告：时间、Bamboo 版本 / 提交号 / Minecraft 版本、线程名、位置、消息、`Backtrace::force_capture()`、每条 tick 线程正在跑的岛和最后跑完的阶段、在线玩家位置（随移动更新，岛编号按成员快照） |
| `debug/chunk-<关卡>-YYYY-MM-DD_HH.mm.ss-server.txt` | 区块读取、解码或写入失败时的诊断，包含关卡、维度、存储类型、位置和原因。外置文件缺失时只记录错误并按缺失处理 |
| `crash-reports/island-dead-YYYY-MM-DD_HH.MM.SS-server.txt` | 岛判死时写一份：判死日志的全部字段，加上所有 tick 线程的信标和在线玩家位置 |

服务器目录里另有几个 Bamboo 自己记事用的文件，不用管，停服时删掉也不影响世界：`bamboo-timeline.jsonl`
（[大事记](running.md#大事记)）、`bamboo-history.bin`（[性能历史](running.md#性能历史)）、`bamboo-running.json`
（正在跑的标记，停服就没了）和 `bamboo.lock`（占住目录用的空文件，同一个目录只能开一个
Bamboo）。

三个键拼成两条 EnvFilter 指令：

- 控制台（终端，以及桌面 APP 的控制台页）：`log_level`，后面拼上 `log_filter`；
- `logs/latest.log`：`log_file_level`（留空就用 `log_level`），后面拼上 `log_filter`。

`RUST_LOG` 环境变量设了就完全盖过这三项，两边都用它。

**文件和控制台可以分别设级别，缺省相同（都是 `info`）。** 理由：判死、慢岛、panic 的线索
本来就在 WARN / ERROR 级，并且另有 `crash-reports/` 里的报告，缺省就够用；`debug` 要在
世界线程上多格式化一批行，不默认打开。排查问题时把 `log_file_level` 设成 `debug`：控制台
保持清爽，文件里多出岛的拆分 / 合并、每批区块交付和收回、提交给 IO 线程的读写批次、存档
栅栏落盘。`trace` 再多出每个岛每刻每个阶段、每次派出和交回、每个区块的交付 / Director
回执 / 读写完成，量很大，只在短时间排查时用。

**谁没进来、谁掉了线、为什么**，每次一行 INFO，写法照官方；原因是玩家看到的那句话的英文：

```text
Disconnecting /203.0.113.7:51234: Incompatible client! Please use 26.3 (client protocol 775, server 26.3 protocol 777)
Disconnecting Alex (/203.0.113.7:51234): You are not white-listed on this server!
Alex (/203.0.113.7:51234) lost connection: Disconnected
Steve[/203.0.113.8:50112] logged in with entity id 12 at (8.5, 65.0, 8.5)
System chat: Steve joined the game
Steve lost connection: Timed out
System chat: Steve left the game
```

服务器列表的 ping 和连上就走的端口探测不记。公网端口天天有扫描器来敲门，所以进游戏之前的这些行
有限额：每个来源（IPv6 按 /64）五分钟 20 行，全部来源加起来五分钟 100 行，用完的那一行会注明后面
不记了；要看全部就把日志级别开到 `debug`。经代理或内网穿透进来的连接都算同一个来源，直到代理转发
告诉了玩家的地址。进了游戏之后的行不限。`log-ips=false` 时地址写成 `IP hidden`。

什么时候把排队的日志刷到磁盘：命令行版 `main` 返回时、桌面 APP 的退出事件里、第二次
Ctrl+C（或第二次停止）强制退出之前、panic 钩子里。每次最多等 3 秒，磁盘卡死不会把退出也
卡死。

参见[日志和崩溃报告说明](running.md#日志和崩溃报告已知限制)。

## APP 和命令行怎么共用

- Windows 桌面版使用程序目录。其他未启用便携模式的桌面版使用 `app_data_dir()/server`。设置页左下角显示这个
  路径，点一下打开（网页面板是复制）；命令行版用 `bamboo --server-dir <这个路径>` 就读写同一份。
- APP 的设置页分成「官方设置」和「Bamboo 优化设置」两个分区：前者写
  `server.properties`，后者写 `bamboo.toml`。每一项下面标了对应的文件里的键名和默认值。
  Bamboo 这一组只有 `bamboo.toml` 里写出来的那几项（代理转发、连接护栏、性能、自动备份、日志级别）；
  缺省已经是性能优先，界面上没有「一键性能模式」或「原版模式」按钮。高级项不在界面上，
  起服时照文件里的值（没写就是缺省），保存设置不会改它们。
  「世界生成」一组（种子、世界类型、生成结构、超平坦设置）和上面四个键一一对应，
  只对新建的世界生效，已有存档按存档里的世界生成参数继续。
- 便携版不会导入系统用户目录下的旧设置。非便携的老版本 APP 把设置存在应用配置目录的 `server-settings.json` 里。第一次启动时如果
  服务器目录里两个新文件都不存在且老文件存在，就导入一次、写成新文件，之后不再读它。
  老文件**保留不删**（用户数据），只是不再读取。旧文件里「正版验证 + 代理转发」这种
  互斥组合按服务端的行为修正（关掉正版验证）。
- 两个入口都只在启动时读一次文件，直接改文件要重启服务端才生效。在界面里改的，有几项马上生效，见
  [开着服也能改的键](#开着服也能改的键)。

## 存档目录

`level-name` 默认 `world`，`config_files::world_dir(服务器目录, 配置)` 给出
`服务器目录.join(level_name)`。`ConfigFiles::to_server_config` 已经把这个值放进
`ServerConfig.world_dir`，命令行版和桌面版都会据此存档；`None` = 不落盘
（`ServerConfig::default()` 就是这个值，单元测试 / oracle / 压测用它，不会碰世界目录）。
世界线程启动时建 26.3 目录布局、拿 `session.lock` 独占锁、读 `level.dat`，
关服按官方顺序写回并释放锁。格式和兼容范围见[存档说明](saves.md)和[存储设计](m3-storage.md)。
