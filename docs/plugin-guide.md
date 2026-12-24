# 编写、测试和分发第一个插件

插件放在你自己的仓库里写，从[在自己的仓库里开始](#在自己的仓库里开始)走一遍：生成项目、测试、打包、装进服务器。
想改 Bamboo 本身，或者手上只有插件开发包时，用[工作区里的模板](#复制模板)。
准备 Rust 1.96 或更新版本、对应平台的链接器和 Python 3（建议 3.11 或更新版本）。

[在线接口速查](https://wjz-p.github.io/Bamboo/docs/plugin-reference.html) · [离线调用表](plugin-reference.md) · [事件速查](https://wjz-p.github.io/Bamboo/plugins.html)

## 选择插件开发包

两类插件可以装在同一台服务器。开发包随源码提供，建议用与服务端相同的版本。
原生插件直接加载。WASM 组件通过可选的原生插件 [`wasm_host`](#装上宿主) 加载，
服务端与桌面端无需内置 WebAssembly 运行时。

| 用途 | 原生插件 | WASM 组件 |
|---|---|---|
| Rust 开发 | [bamboo-plugin](../crates/bamboo-plugin) · [起步模板](../tools/plugin-template) | [bamboo-wasm](../plugins/wasm-host/sdk) · [Rust 示例](../plugins/wasm-host/examples/guests) |
| 其他语言 | [C ABI 头文件](../crates/mc-bamboo-plugin-abi/include/bamboo_plugin.h) · [用 C 写](#用-c-写原生插件) | [C 示例](../plugins/wasm-host/examples/c) · [WIT 1.4.0](../plugins/wasm-host/wit/1.4.0/plugin.wit) |
| 测试 | [bamboo-plugin-test](../crates/bamboo-plugin-test) | [组件端到端测试](../plugins/wasm-host/tests) |
| 交付 | 每个平台构建对应的动态库 | 各目标机器先安装对应平台的宿主，同一份组件可跨平台使用 |
| 宿主接口 | 349 个，含生物寻路、自定义 AI、世界控制、可见性、服务与经济账本，1.4 加了 125 个 | 346 个，另有补全、网络回复和自己的数据八个辅助导入 |
| 事件 | 217 种，1.4 加了 12 种 | 217 种，含登录、服务器列表、插件消息、窗口、区域和状态变化 |

第一次开发建议从 Rust 入手。两套 SDK 都能处理计分板和游戏网络事件。对高频实体回调，可先按实际负载测量 CPU 和延迟。
聊天过滤、入服提示和常规命令适合 WASM。用其他语言时按 `bamboo:plugin@1.4.0` 的 `base`
世界加上自己要的导出生成组件，并确认运行时依赖符合[宿主的资源与能力限制](plugin-api.md#资源上限)。
普通核心 Wasm 模块不能直接作为 Bamboo 组件使用。

### 导出源码开发包

可在 [Plugin SDK 工作流](https://github.com/WJZ-P/Bamboo/actions/workflows/plugin-sdk.yml) 的成功运行中下载
`bamboo-plugin-sdk` 构件。先解开 Actions 的外层压缩包，再解开里面的 `bamboo-plugin-sdk-<版本>.zip`。
同目录的 `.zip.sha256` 用于核对内层压缩包。

也可以从 Git 检出的仓库根目录执行 `python3 tools/package-plugin-sdk.py`，生成
`target/plugin-packages/bamboo-plugin-sdk-<版本>.zip`。有完整的本地依赖缓存时可加 `--offline`。
解压后按包内的 `README.md` 构建。包中有两套 SDK、WIT 与 C 头文件、原生模板、WASM 宿主及示例源码，
也包含进程内测试所需的游戏模块。构建工具和 Cargo 外部依赖需另行准备。
这个源码包用于开发。服务器的插件目录只接收构建出的原生插件包或宿主下的组件文件。

首次使用时先在解压目录根部执行 `cargo fetch --locked` 预取依赖，再运行
`cargo test --locked --offline -p bamboo-plugin-template`。模板打包默认离线；遇到缺包提示，请先联网预取。
生成新插件后，第一次测试新项目时不要加 `--locked`，让 Cargo 将新的本地成员写进锁文件。

维护者可在 Git 仓库根目录运行 `python3 tools/check-plugin-sdk.py`（需 Python 3.11+）。
它会导出并解压开发包，测试 SDK 和模板，再用下面的命令生成项目、构建 `my_greeter.zip`，通过进程内装载器运行
`/my_greeter:hello Bamboo`。验证通过的源码包和校验文件在 `target/plugin-sdk/`。
要按 CI 的方式一并检查 WASM，先安装 `rustfmt` 和 `wasm32-wasip2` 目标，再运行
`python3 tools/check-plugin-sdk.py --with-wasm`。它会从解压目录核对 WIT 契约，用独立锁文件构建宿主，
并在测试世界里装载五个 Rust 组件示例。离线复查时须同时备好两个工作区的依赖缓存。

## 在自己的仓库里开始

拿一份 Bamboo 的源码，只用它来生成项目，之后用不着留着。要 Python 3.11 以上：

```bash
git clone --depth 1 https://github.com/WJZ-P/Bamboo
python3 Bamboo/tools/new-plugin.py my_greeter --dir my-greeter --name "My Greeter" --author "Alex"
cd my-greeter
cargo test
python3 package.py
```

`target/plugin-packages/my_greeter.zip` 就是装进服务器的那个文件，原样放进 `plugins/`，启动后输入
`/my_greeter:hello Bamboo`，应收到 `Hello, Bamboo!`。[ID 规则](#复制模板)和下面一样，`--dir` 要是还没有的或空的目录。

| 文件 | 用处 |
|---|---|
| `src/lib.rs` | 插件的代码和测试 |
| `plugin.toml` | [清单](#写清单) |
| `Cargo.toml` | 依赖写成 Bamboo 仓库的地址加一个标签或提交，换机器、换目录都编得出来 |
| `package.py` | 编译并打成 zip |
| `pack.py` | 把[几个平台的 zip 并成一个](#一个包装多个平台)，并检查每个库 |
| `.github/workflows/plugin.yml` | [GitHub 替你编好所有平台并发布](#让-github-编好并发布) |

- **源码要和你的服务器一个版本。** 服务器用发布版时，`git clone` 加上 `--branch v<服务器的版本>`；照默认分支生成的项目用的是还没发布的接口，装进旧一点的服务器会被拒绝，日志会说清楚。`--dir` 从 0.1.0-beta.2 的下一版起才有。
- 第一次编译要联网下载 Bamboo 仓库和依赖。测试工具带着整个服务端，第一次 `cargo test` 要几分钟，之后只编你的代码。
- 把生成的 `Cargo.lock` 一起提交，`package.py` 和自动编译都靠它固定依赖。
- 升级 SDK：把 `Cargo.toml` 里两处 `tag`（或 `rev`）改成同一个新值，再跑一遍 `cargo test`。两处不一样会编出两份 SDK，类型对不上。
- 用不是官方的仓库或指定版本时，生成时加 `--git <地址>`、`--tag <标签>` 或 `--rev <提交>`。
- 插件自己的许可随你选：`bamboo-plugin` 是 MIT OR Apache-2.0。`bamboo-plugin-test` 是 AGPL-3.0-only，只在测试里用，不会进你发出去的包。

下文里写着 `tools/my-greeter/` 和 `-p my-greeter` 的命令是给工作区里的项目的。在自己的仓库里去掉它们就行，例如 `cargo test`、`python3 package.py`。

## 复制模板

在仓库或解压后的 SDK 根目录，用 Python 3.11+ 运行一条命令：

```bash
python3 tools/new-plugin.py my_greeter --name "My Greeter" --author "Alex"
```

脚手架从 `tools/plugin-template` 生成 `tools/my-greeter/`，只复制源码、清单和打包脚本。
已有的同名目录或文件不会被覆盖，根目录的 Cargo 文件也不会被改写。项目通过相对路径使用当前工作区的 SDK，请不要单独移走它。

ID 须以小写英文字母开头，最长 64 个字符，可用小写英文字母、数字和分隔单词的单个下划线。
避开 Rust 关键字、系统保留名以及工作区中已有的包名和插件名。`--name`、`--author` 都可省略，
默认根据 ID 生成显示名。不填作者时请在提交社区目录前补全 `plugin.toml` 的 `authors` 字段。

`Cargo.toml` 里的包名是 `my-greeter`，用于选择要构建的包。`[lib].name` 和 `plugin.toml` 的 `id` 都是 `my_greeter`，决定库名、zip 名和命令前缀。`plugin.toml` 的 `abi` 沿用模板值，对应这份源码的 SDK。升级 SDK 时用模板测试核对清单版本。

## 写清单

`plugin.toml` 放在插件目录或 zip 的根上，服务端启动时只看这一份就决定装不装、按什么顺序装。

```toml
id = "my_shop"              # 必填。和目录名、zip 名、[lib].name 相同
name = "My Shop"            # 必填。显示用的名字
version = "1.2.0"           # 必填。三段的语义化版本，别的插件拿它判断合不合用
abi = 1                     # 必填。契约的主版本
authors = ["Alex"]          # 可选
description = "卖东西"       # 可选

[dependencies]              # 没有就不能用的插件
bamboo_lands = ">=0.3"

[optional-dependencies]     # 有就用、没有也行的插件
bamboo_menus = "^0.2"
```

- 键是对方的 `id`，值是[版本要求](https://doc.rust-lang.org/cargo/reference/specifying-dependencies.html)，写法和 Cargo 一样：`"*"` 不限，`"1.2"` 等于 `"^1.2"`（1.2 以上、2.0 以下），`">=1.2, <1.5"` 是范围。
- 依赖先装、先启用，关服时后停用。对方在 `on_load` 或 `on_enable` 里发布的服务，本插件的 `on_enable` 里就找得到。
- 必需的依赖没装、版本不合、自己没装成功，或者互相依赖绕成一圈时，本插件跳过，依赖它的插件也跟着跳过。日志和「插件」页写明缺哪一个。
- 可选的依赖版本不合时当作没装。运行时用 `api.plugin_enabled("bamboo_menus")?` 问它在不在。
- 不认识的键不影响装载，但会在日志里提醒，写错的 `[dependancies]` 不会悄悄变成「没有依赖」：

```text
WARN plugin.toml has an unknown key "dependancies", did you mean "dependencies"; the known keys are id, name, version, abi, authors, description, dependencies, optional-dependencies path=…/plugins/my_shop
```

## 写监听器和命令

打开 `tools/my-greeter/src/lib.rs`。`load` 里用 `app.on` 登记聊天事件，用 `app.command` 登记命令。没写权限的命令所有玩家都能执行。

```rust
app.on(Self::hide_quiet);
app.command(
    cmd("hello")
        .about("Say hello")
        .arg(arg::rest("name").optional())
        .run(Self::hello),
);
```

订阅哪种事件由处理函数的参数决定。这一个收到内容恰好为 `quiet` 的聊天时取消它，并给发送者回一条系统消息。可以从这里开始改。

```rust
fn hide_quiet(&self, e: On<PlayerChat>) -> Result {
    if e.text() == "quiet" {
        e.cancel();
        e.player().send("Quiet message hidden.")?;
    }
    Ok(())
}
```

`hello` 用命令参数组装问候语，回给执行的人，玩家还会看到标题和副标题。模板的测试会发送 `/my_greeter:hello Bamboo`。`plugin!` 提供动态装载入口，也让测试直接登记同一个描述符。

任务、流程、菜单、物品、配置和存储怎么写见[高层写法](plugin-kit.md)。
照编号登记、在 `on_event` 里分支的底层写法（`export_plugin!`）继续能用，[接口速查](plugin-reference.md)里的示例都是那一种。下一节里的 `on_command`、`run_on_player` 这些名字也是底层的；高层写法对应的是命令处理函数、`server.with(id).run(..)`，线程和规矩一样。

## 配置文件

把写好注释的默认配置放在项目里，例如 `default.toml`，照[高层写法](plugin-kit.md#配置和数据)用 `app.config` 读，照这一页的写法用 `settings::load`，规矩是同一套。第一次启动写出这份默认的；以后升级插件，新加的选项连同注释会自动补进服主的文件，他改过的值、注释和顺序都不动。

`Cargo.toml` 的 `[dependencies]` 里要有 `serde = { version = "1", features = ["derive"] }`，模板已经写好。下面是旧写法的例子：

```rust,ignore
use bamboo_plugin::{Registrar, Status, abi, settings};

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Config {
    reward: i64,
    // 后来加的选项要有缺省值，服主删掉它也读得了
    #[serde(default)]
    streak_bonus: i64,
}

fn load(reg: &Registrar) -> Result<Config, Status> {
    let path = reg.plugin_dir().join("config.toml");
    let loaded = settings::load::<Config>(&path, include_str!("../default.toml")).map_err(|e| {
        reg.logger().log(abi::LOG_ERROR, &e.to_string()); // config.toml:3: …
        Status::INVALID
    })?;
    for note in loaded.notes() {
        reg.logger().log(abi::LOG_WARN, &note); // 补了什么、第几行不认识、像是想写哪一个
    }
    Ok(loaded.value)
}
```

- 加上 `deny_unknown_fields`，写错的名字才会被指出来。这里它不让整份配置作废：不认识的选项略过，别的照常生效。所以服主装回旧版也读得了新版的文件。
- 服主删掉的选项不会补回来。靠的是旁边的 `.config.toml.options`，里面记着给过哪些选项；第一次用上这个函数的版本只记，下一版起才补。
- `default.toml` 里写的值要和代码里的缺省值一样，不然升级会悄悄改掉服主那边的效果。
- 成组的例子（`[[表]]`）和服主写成一行的表不补。拿不准该放在哪、文件是只读的，原文件都一个字不动，`notes()` 里会说。`app.config` 已经替你把这些写进日志。
- 自己解析的，用 `settings::add_new_options` 只做补选项这一步。

## 你的代码会在哪条线程上跑

世界按玩家聚集的地方切成一座座**岛**，各岛在自己的线程上同时往前走。所以：

- **回调会同时进来。** 两座岛上的玩家可以同时触发同一个监听器。`self` 里要改的东西放进 `Mutex` 或原子变量，编译器会拦住忘了的（插件类型要实现 `Send + Sync`）。
- **同一个玩家的回调一次只跑一个，而且按他发送的顺序来。** 他说一句话再敲一条命令，一定先收到聊天、再收到命令，换岛也一样。只按玩家分开存的数据不会自己和自己抢。例外是 `on_suggestion`、`PreLogin`、`LoginVerdict`、`run_async`：它们在别的线程上，可能和这个玩家的其他回调同时跑，和它们共用的数据要上锁。
- **一次回调只碰得到它那座岛。** 别的岛上的玩家和方块返回 `NOT_OWNED`：对人用 `run_on_player`，对地方用 `run_at`，对实体用 `run_on_entity`，把活送过去做。`message`、`kick` 不受这个限制。
- **自己开的线程碰不到世界**，宿主函数返回 `NO_CONTEXT`，只有 `remote` 给的句柄能用：先在任意回调里 `api.remote()?` 取一个交给线程，线程用它排任务、写日志，插件停用或关服以后它只返回 `NO_CONTEXT`。慢活（查数据库、发请求）交给 `run_async`：先在命令里把玩家的 UUID 记进 `self`，后台做完把结果放进 `self`，再从后台直接排一个 `run_on_player`，在那里取出来用。

### 每种回调在哪条线程

| 回调 | 能碰到什么 | 线程 |
| --- | --- | --- |
| `on_enable` `on_disable` `on_retired` `run_global` `WorldSave` `Announcement` | 全局 | `bamboo-world` |
| `ChunkDelivered` `ChunkReclaimed` | 全局 | `bamboo-world` 或 `bamboo-island-*` |
| `on_command` `Join` `Quit` `Chat` `Command` | 本岛 | `bamboo-world` |
| `Break` `UseBlock` `ContainerOpen` `WindowClose` `PlayerRespawn` | 本岛 | `bamboo-world` 或 `bamboo-island-*` |
| `run_on_player` `run_at` `run_on_entity` `schedule` `request_teleport` `teleport` `place_structure` `when_loaded` `restore_player` | 本岛 | `bamboo-world` 或 `bamboo-island-*` |
| `run_exclusive` `run_together` | 全世界 | `bamboo-world` |
| `regenerate_chunk` | 全局 | `bamboo-world` |
| `open_player` | 本岛或全局 | `bamboo-world` 或 `bamboo-island-*` |
| `BlockChanges` | 本岛 | `bamboo-world` 或 `bamboo-island-*` |
| `on_chunk` | 都碰不到 | `bamboo-plugin-chunk-*` |
| `PlayerMove` `PlayerTeleport` `MoveBlock` `MoveChunk` `PlayerGroundChange` `PlayerHandChange` `PlayerHealthChange` `PlayerLevelChange` `PlayerSaturationChange` `PlayerDeath` `ItemPickup` `ContainerClose` `ChangeGameMode` `FoodChange` `ExperienceChange` `HeldSlotChange` `PlayerSetSpawn` `AdvancementCriterion` `AdvancementDone` `RecipeDiscover` `PlayerHurt` `PlayerDying` `PlayerExhaustionChange` `PlayerItemDamage` `PlayerItemBreak` `RegionCross` | 这个玩家 | `bamboo-world` 或 `bamboo-island-*` |
| `EntitySpawn` `EntityRemove` `EntityHurt` `EntityDeath` `EntityRide` `EntityCombust` `EntityDropItem` `EntityResurrect` `EntityPotionEffect` `EntityBurningChange` `EntityGroundChange` `EntityHealthChange` `EntityWaterChange` `EntityKnockback` `ItemMerge` `TargetChange` `PlayerVelocity` | 这个实体 | `bamboo-world` 或 `bamboo-island-*` |
| `EntityDamaged` | 这个玩家或这个实体 | `bamboo-world` 或 `bamboo-island-*` |
| `EntityDrops` `BlockDamage` `BlockDropItem` `BlockExplode` `BlockForm` `BlockIgnite` `BlockReceiveGameEvent` `EntityReceiveGameEvent` `FluidFlow` | 本岛方块，只读 | `bamboo-world` 或 `bamboo-island-*` |
| `on_permission` | 都碰不到 | `bamboo-world` 或 `bamboo-island-*` |
| `on_islands_merged` | 都碰不到 | `bamboo-world` |
| `on_service_call` | 和调用方一样 | 和调用方一样 |
| `run_async` | 都碰不到 | `bamboo-plugin-async-*` |
| `PreLogin` `LoginVerdict` | 都碰不到 | `bamboo-plugin-login-*`，观察者是 `bamboo-plugin-login-seen-*` |
| `ServerListPing` | 都碰不到 | `bamboo-plugin-list-*` |
| `on_suggestion` | 都碰不到 | 每个插件自己一条 |

- `run_…`、`schedule`、`request_teleport`、`teleport`、`place_structure`、`when_loaded`、`restore_player`、`regenerate_chunk`、`open_player` 指它们排的 `on_task`。
- 「全局」能发消息、排任务、查登记表，没有方块和玩家可读写。「这个玩家」「这个实体」只有触发事件的那一个；要动别的，排一个 `run_on_player` 或 `run_at`。
- 「全世界」要让所有岛停下来等，人越多越贵，只给偶尔一次的活用。`run_together` 只合那几个人的岛，便宜得多，也只碰得到那几座。
- 表里没有的事件看 [API 参考](plugin-api.md)里各事件的说明；运行时 `api.context_kind()` 也会告诉你。
- `bamboo-world` 是主控线程。线程名在系统的调试器和采样工具里看得到；插件里的 `thread::current().name()` 是空的，因为动态库带着自己的一份标准库。

### 别拿着自己的锁调宿主

有些函数在返回**之前**就会触发事件，而事件可能又进到你自己的插件里：

```rust,ignore
// 会死锁：spawn_entity 返回之前先触发 EntitySpawn，
// 而 on_event 也在等 self.pets 这把锁。
let mut pets = self.pets.lock().unwrap();
let pet = self.api.spawn_entity(PIG, at)?;
pets.insert(pet, player);

// 先调宿主，拿到结果再上锁。
let pet = self.api.spawn_entity(PIG, at)?;
self.pets.lock().unwrap().insert(pet, player);
```

死锁的岛停着不动，30 秒后被判死，岛上的人全部断线，上次存盘以来的改动丢失。

| 函数 | 返回之前可能进来的回调 |
| --- | --- |
| `add_effect` `remove_effect` | `EntityPotionEffect` |
| `capture_player` | `ContainerClose` |
| `clear_entity_target` `set_entity_target` | `TargetChange` |
| `close_window` | `ContainerClose` `WindowClose` |
| `damage` | `BlockReceiveGameEvent` `EntityDamaged` `EntityDeath` `EntityDropItem` `EntityDrops` `EntityHurt` `EntityKnockback` `EntityReceiveGameEvent` `EntityResurrect` `EntitySpawn` `PlayerHurt` `PlayerVelocity` |
| `damage_item` | `PlayerItemBreak` `PlayerItemDamage` |
| `give_experience` `set_experience` | `ExperienceChange` |
| `call_service` | `on_service_call` |
| `has_permission` | `on_permission` |
| `mount` | `EntityRide` |
| `open_chest` | `ContainerClose` `ContainerOpen` |
| `open_merchant` `open_window` | `ContainerClose` `ContainerOpen` `WindowClose` |
| `place_structure` | `EntityRemove` `EntitySpawn` |
| `push` `set_entity_velocity` | `PlayerVelocity` |
| `remove_entity` | `BlockReceiveGameEvent` `EntityReceiveGameEvent` `EntityRemove` `EntityRide` |
| `respawn` | `PlayerRespawn` |
| `restore_player` | `ChangeGameMode` `ContainerClose` |
| `ride_entity` | `BlockReceiveGameEvent` `EntityReceiveGameEvent` `EntityRide` |
| `set_entity_health` | `BlockReceiveGameEvent` `EntityDamaged` `EntityDeath` `EntityDropItem` `EntityDrops` `EntityHurt` `EntityReceiveGameEvent` `EntitySpawn` |
| `set_food` | `FoodChange` |
| `set_game_mode` | `ChangeGameMode` |
| `set_health` | `BlockReceiveGameEvent` `EntityDrops` `EntityReceiveGameEvent` `EntitySpawn` `PlayerDeath` `PlayerDying` |
| `set_held_slot` | `HeldSlotChange` |
| `set_player_spawn` | `PlayerSetSpawn` |
| `drop_item` `spawn_entity` `spawn_entity_data` | `EntitySpawn` |
| `fill_blocks` `write_area` `write_block` `write_blocks` | `BlockDropItem` `BlockForm` `BlockReceiveGameEvent` `EntityReceiveGameEvent` `EntitySpawn` |

表里是测出来的。没列到的函数，凡是会改方块、实体或玩家的，也按「会触发」来写：以后的版本可能多出新的事件。只读的函数除了 `has_permission` 都不会。`call_service` 会进到对方的插件里，对方再回头调你也算。回调会一层套一层：在 `BlockForm` 里再 `write_block` 又会进 `BlockForm`，要有停下来的条件。

### 合岛、拆岛和区块卸载

- **`IslandLocal` 是缓存，不是账本。** 两座岛碰到一起时只留接收方的那份，另一份直接丢掉；拆开以后新岛从缺省值开始。想两边都算进去，就用 `registrar.on_islands_merged` 登记这个槽，自己把两个值并成一个。丢不起的数据用 `PersistentKey` 存在玩家、实体或区块上，或者放进 `self`。
- 跟着玩家的周期任务（`TASK_PLAYER`）随他换岛接着跑，下线才结束。
- 留在一块地方的周期任务（`TASK_CHUNK`、`run_at`）等那个区块卸载就**永久结束**，收到一次 `on_retired`，区块再载入也不会恢复。要一直跑，就在 `ChunkDelivered` 里重新排。
- 实体的句柄只在这次运行里有效，要记住一个实体就记 UUID，用 `entity_by_uuid` 换回来。

这一节的两张表和各条保证由 `crates/bamboo-plugin-test/tests/threads.rs` 在单岛和多岛下跑一遍核对。

## 写测试

`bamboo-plugin-test` 在测试进程里开一个超平坦世界，用真的装载器装上插件，再让假玩家进来。不开端口，也不用先构建动态库。测试写在插件自己的 crate 里，模板已经带好了：

```rust
#[test]
fn hides_quiet_chat_and_greets_on_command() {
    World::both_modes(ID, bamboo_plugin_v1, |world| {
        let author = world.join("Author").unwrap();
        world.tick(1);
        world.take_events();
        world.received(author);
        world.lines(author);

        world.chat(author, "quiet");
        world.tick(1);
        let hidden = EventOutcome {
            kind: abi::PLAYER_CHAT,
            cancelled: true,
        };
        assert_eq!(world.take_events(), [hidden]);
        assert_eq!(world.lines(author), ["Quiet message hidden."]);

        assert_eq!(world.run(author, "/hello Bamboo"), ["Hello, Bamboo!"]);
        let titles: Vec<_> = world
            .received(author)
            .into_iter()
            .filter_map(|packet| match packet {
                Received::Title(text) | Received::Subtitle(text) => Some(text.plain()),
                _ => None,
            })
            .collect();
        assert!(titles.iter().any(|text| text == "Hello, Bamboo!"));
        assert!(titles.iter().any(|text| text == "Welcome"));
    });
}
```

```bash
cargo test --offline -p my-greeter
```

- `World::both_modes("插件 id", bamboo_plugin_v1, |world| ..)` 把同一段测试在单岛和多岛下各跑一遍。`bamboo_plugin_v1` 是 `plugin!` 生成的入口，插件里写成 `plugin!(Greeter, static_when = test)`（底层写法是 `export_plugin!`，同样加 `static_when`）。
- `ID` 是插件 id，模板里写成 `const ID: &str = env!("CARGO_CRATE_NAME")`，因为库名和 id 相同。直接写字符串也行。
- 只要一个世界时用 `World::open("插件 id", bamboo_plugin_v1)`。要放配置文件、换模式、种子或视距时用 `World::builder()`。
- `chat`、`click_menu`、`attack` 这类动作排在下一刻，`world.tick(1)` 以后才有结果。`run`、`console`、`walk`、`break_block`、`expect_line`、`wait_until` 自己会推进。
- 假玩家默认是生存模式，手里没有东西。

### 看玩家看到的

```rust
#[test]
fn buying_from_the_menu() {
    World::both_modes("shop", bamboo_plugin_v1, |world| {
        let alice = world.join("Alice").unwrap();
        world.run(alice, "/shop");
        assert_eq!(world.menu(alice).unwrap().title.plain(), "Shop");

        world.click_menu(alice, 13);
        world.expect_line(alice, "Bought a compass");
        assert_eq!(world.sidebar(alice).unwrap().lines[0].0, "Coins: 90");
        assert!(world.received(alice).iter().any(|packet| matches!(
            packet,
            Received::Sound { name, .. } if name == "minecraft:entity.villager.yes"
        )));

        world.run(alice, "/order");
        world.click_dialog(alice, "Send", &[("name", "Alice")]);
        world.expect_line(alice, "Ordered by Alice");
    });
}
```

| 想看什么 | 用什么 |
|---|---|
| 聊天栏里的字 | `lines` 取走全部，`heard` 查有没有，`expect_line` 等它出现 |
| 打开的菜单、对话框 | `menu`、`dialog` |
| 侧边栏、Boss 栏、Tab 名单 | `sidebar`、`boss_bars`、`listed` |
| 标题、动作栏、声音、粒子、冷却、药水、推力、传送、受伤 | `received`，每样一个 `Received` 变体 |
| 还没有变体的包 | `Received::Raw`，编号在 `packets` 里 |
| 玩家现在的样子 | `state`、`position`、`inventory`、`slot` |
| 看不看得见某个玩家或实体 | `sees` |

### 摆场景，再像玩家那样动手

```rust
#[test]
fn blocks_past_twenty_are_protected() {
    World::both_modes("shop", bamboo_plugin_v1, |world| {
        let guest = world
            .join_with("Guest", |join| join.at([19.5, -60.0, 8.5]))
            .unwrap();
        world.set_block([18, -60, 8], "oak_log[axis=x]");
        world.set_block([20, -60, 8], "chest[facing=west]");
        world.put([20, -60, 8], 0, "diamond", 3);
        world.give(guest, "diamond_axe[enchantments={efficiency:5}]", 1);

        assert!(world.break_block(guest, [18, -60, 8]));
        assert!(!world.break_block(guest, [20, -60, 8]));
        assert_eq!(world.lines(guest).last().unwrap(), "Protected");
        assert_eq!(world.container([20, -60, 8])[&0].count, 3);
    });
}
```

方块和物品的写法与 `/setblock`、`/give` 相同，`minecraft:` 可以省略。名字写错会当场失败并说明哪里不对。

| 想做什么 | 用什么 |
|---|---|
| 摆方块、往箱子里放东西 | `set_block`、`put`，读回来用 `block`、`container`、`block_entity` |
| 生成和查找实体 | `spawn`、`spawn_with`（带 NBT）、`entities_of`、`entity` |
| 改玩家 | `give`、`set_slot`、`set_health`、`set_mode`、`add_effect`、`teleport`、`op` |
| 跑控制台命令 | `console` 返回输出，不知道的命令会让测试失败 |
| 让玩家动手 | `walk`、`look_at`、`sneak`、`jump`、`use_item`、`interact`、`attack`、`drop_item`、`ride`、`break_block` |
| 去下界、末地 | `world.dimension(Dimension::Nether)`，进服时用 `join.inside(..)` |
| 引起世界事件 | `random_tick`、`explode`、`power`（放上或拿掉红石块） |
| 等后台任务 | `settle_background`，不要用 `sleep` |

`set_block` 只写方块，不通知邻格，也不给在线的玩家发更新包，适合摆场景。要和游戏里放方块一样，用 `world.console("setblock ..")`。刚进服的玩家有几秒不会受伤，测挨打时用 `join_with("Bob", |join| join.beside(alice).vulnerable())`。一刻里只能走一步，连着走用 `walk`。

告示牌要先右键取得编辑权，再提交四行字。每行最多 384 个 UTF-16 码元：

```rust
#[test]
fn writing_on_a_sign() {
    let mut world = World::open("shop", bamboo_plugin_v1);
    let alice = world.join("Alice").unwrap();
    let sign = [9, -60, 8];
    world.set_block(sign, "oak_sign");
    world.click_block(alice, sign, Face::Up, Click::Right);
    world.tick(1);
    assert!(world.submit_sign(alice, sign, SignSide::Front, ["竹林", "欢迎光临", "", ""]));
    world.tick(1);
    let text = world.block_entity(sign).unwrap();
    assert!(text.to_string().contains("欢迎光临"), "{text}");
}
```

### 重进和重启

```rust
#[test]
fn visits_survive_a_restart() {
    let mut world = World::builder()
        .plugin("shop", bamboo_plugin_v1)
        .file("welcome.txt", "Hi there")
        .build()
        .unwrap();
    let alice = world.join("Alice").unwrap();
    world.expect_line(alice, "Hi there");
    world.leave(alice);
    world.tick(2);

    world.restart();
    let alice = world.join("Alice").unwrap();
    assert_eq!(world.run(alice, "/visits").last().unwrap(), "Visit 2");
}
```

同一个名字重进就是同一个人，UUID 不变，也可以用 `join.uuid(..)` 指定。离开以后旧的 `Player` 不能再用，要用重新 `join` 返回的那个。`restart` 先存盘再重新装载插件，在线的人都要重新进服。插件的目录是临时的，测试结束就删，路径用 `world.directory("插件 id")` 取。

### 多个岛

```rust
#[test]
fn far_apart_players_run_at_the_same_time() {
    let mut world = World::builder()
        .mode(Mode::ParallelIslands(2))
        .plugin("shop", bamboo_plugin_v1)
        .build()
        .unwrap();
    let alice = world.join("Alice").unwrap();
    let bob = world.join("Bob").unwrap();
    assert_ne!(world.island(alice), world.island(bob));
    let carol = world.join_with("Carol", |join| join.beside(alice)).unwrap();
    assert_eq!(world.island(alice), world.island(carol));
}
```

多岛模式下玩家依次在相隔 400 格的地方进服，各在各的岛上。要站在一起用 `join.beside`。插件碰另一个岛上的方块会得到 `NOT_OWNED`，在这种测试里就能发现。

### 插件出错时

插件返回错误或 panic，测试在结束时失败，写明哪个插件、哪个回调、哪次宿主调用。要测的就是出错时，用 `expect_failures` 收下：

```rust
#[test]
fn a_refused_command_is_reported() {
    let mut world = World::open("shop", bamboo_plugin_v1);
    let alice = world.join("Alice").unwrap();
    world.run(alice, "/fail");
    let failures = world.expect_failures();
    assert_eq!(failures[0].errors, 1);
}
```

- 插件的日志印在测试输出里，也可以用 `world.logs()` 读。
- 回调 30 秒不回来就判定卡死，测试失败并说出插件和回调。时限用 `hang_limit` 改。
- 玩家被踢以后，再让他做事会说出被踢的原因，也可以用 `world.kicked(player)` 读。
- 测试进不进得来用 `try_login`，被拒时返回插件给的理由。

### 并行

`cargo test` 默认并行，不用自己加锁。链接进测试的插件在一个进程里只有一份实例，同时只能属于一个世界，所以用同一个插件的测试会自动排队，用不同插件的同时跑。要让同一个插件的测试也同时跑，换成每个测试一个进程的运行器，例如 `cargo nextest`。在同一个测试里先后开两个世界，要先丢掉前一个。

测试 WASM 组件或已经构建好的动态库时，用 `WorldBuilder::plugin_directory` 装一个真实的 `plugins/` 目录，见 [`plugins/wasm-host/tests`](../plugins/wasm-host/tests)。

本节的代码由 [`tests/guide.rs`](../crates/bamboo-plugin-test/tests/guide.rs) 和模板的测试运行，例子里的 `shop` 插件也在那里。

`bamboo-plugin-test` 是开发依赖，只在测试中链接。它复用了 AGPL 游戏实现，采用 AGPL-3.0-only。运行时使用的 `bamboo-plugin` SDK 采用 MIT OR Apache-2.0。

## 构建和打包

```bash
python3 tools/my-greeter/package.py --output-dir target/agent-tmp/guide-packages
unzip -t target/agent-tmp/guide-packages/my_greeter.zip
```

脚本默认构建本机目标的 release 动态库。用可重复的 `--target` 参数可以在一个 zip 中放入多个目标的库。目标须与服务端构建所用三元组一致，例如 macOS 的 `aarch64-apple-darwin`、Linux 的 `x86_64-unknown-linux-gnu`、Windows 的 `x86_64-pc-windows-msvc`。脚本使用本机已有的工具链和依赖。

zip 根目录为 `plugin.toml`，每份动态库放在 `lib/<目标三元组>/`。macOS 使用 `libmy_greeter.dylib`，Linux 使用 `libmy_greeter.so`，Windows 使用 `my_greeter.dll`。

### 一个包装多个平台

一个 zip 里可以有好几个平台的库，服主不用挑。但一台机器通常只编得出自己的平台，所以在每个平台上各跑一次 `package.py`，再合起来：

```bash
python3 pack.py from-linux/my_greeter.zip from-windows/my_greeter.zip --output-dir release
```

`pack.py` 不加载库，只看文件头，在哪台机器上都能跑。它检查每个库的系统和 CPU 对不对、有没有导出入口、Linux 的库要的 glibc 是不是太新，几份清单是不是同一版；有问题就说出是哪个文件、怎么改。单独给它一个 zip 就是只检查。工作区里的项目用 `tools/plugin-template/pack.py`。

| 平台 | 在哪编 | 官方有没有这个平台的服务端 |
|---|---|---|
| `x86_64-unknown-linux-gnu` | Ubuntu 22.04 | 有，大多数服主用它 |
| `x86_64-pc-windows-msvc` | Windows，MSVC 工具链 | 有 |
| `aarch64-unknown-linux-gnu` | Ubuntu 22.04 arm64 | 没有，给自己编服务端的人 |
| `aarch64-apple-darwin`、`x86_64-apple-darwin` | macOS，两种都编得出 | 没有，给自己编服务端的人 |

**Linux 的库要在 Ubuntu 22.04（glibc 2.35）或更老的系统上编。** 在更新的系统上编，你自己测都正常，服主那边会打不开：官方服务端支持到 glibc 2.35。

### 让 GitHub 编好并发布

独立项目自带 `.github/workflows/plugin.yml`（工作区里的在 [`tools/plugin-template/ci`](../tools/plugin-template/ci/plugin.yml)）。推到 GitHub 后，每次推送都在上表的平台上编一遍并合成一个包。要发布一版：把 `Cargo.toml` 和 `plugin.toml` 的 `version` 改成一样的新版本，提交，再推同名的标签：

```bash
git tag v1.2.0
git push origin v1.2.0
```

发布页会出现一个装着全部平台的 zip 和 `SHA256SUMS`。三处版本不一致时停下来说明。不需要的平台从文件里删掉那一行。

## 安装到服务端

想先装一个现成的试试？[领地](../plugins/bamboo-lands/README.md)、[回家与返回](../plugins/bamboo-essentials/README.md)、[欢迎语与服规](../plugins/bamboo-welcome/README.md)、[菜单](../plugins/bamboo-menus/README.md) 都可以单独装。Windows 和 Linux 发行包的 `optional-plugins/` 里有对应 ZIP；自行构建可以在仓库根目录用 Python 3.11+ 执行 `python3 tools/package-plugins.py`，从 `target/plugin-packages/` 里选。社区插件的提交方式见[收录说明](../plugins/README.md)。

开服后日志里有一行汇总，说几个在跑、几个没装上、各是为什么。在控制台或游戏里输入 `plugins` 看每一个的状态、原因和怎么办，看得到原因的要是 3 级以上的管理员。插件在运行中因出错停用时，在线的管理员会收到一句。放错的文件，例如 Paper 的 `.jar` 或没打包的动态库，也会在这里指出来。唯一的插件没装上时，这条命令也在。

桌面版先打开「插件」页，点「打开插件目录」，把 zip 放进去。默认目录是 Bamboo 程序旁边的 `plugins/`；停服后可以点「选择目录」换个位置。便携版只允许选择解压目录内的子目录，三个入口共用这份相对路径。

[Web 面板](running.md#web-panel)默认用服务器目录里的 `plugins/`。例如用 `bamboo-panel --server-dir /srv/bamboo` 启动，插件就放在 `/srv/bamboo/plugins/`；没传 `--server-dir` 时，便携包使用解压目录，单独安装的程序使用工作目录。便携包的 `desktop-plugins.json` 保存相对路径，非便携服务器仍使用原有绝对路径。以「插件」页显示的目录为准，操作文件要在服务器上进行。换目录前先停服；开发重启仍用本次启动时的目录。

命令行版把 zip 放在服务端目录的 `plugins/`。下面在本机开一个只监听环回地址的超平坦服，列出插件后执行 `stop`，确认插件能正常加载。

```bash
mkdir -p target/agent-tmp/guide-server/plugins
cp target/agent-tmp/guide-packages/my_greeter.zip target/agent-tmp/guide-server/plugins/
printf 'online-mode=false\nlevel-type=minecraft:flat\nlevel-seed=0\n' > target/agent-tmp/guide-server/server.properties
printf 'plugins\nstop\n' | cargo run --locked --offline -p mc-bamboo --bin bamboo -- 127.0.0.1:38901 --server-dir target/agent-tmp/guide-server
rg -F 'plugin::my_greeter: greeter enabled' target/agent-tmp/guide-server/logs/latest.log
```

服务端启动时读取 zip 的根清单，插件的身份以清单里的 `id` 为准，zip 叫什么名字都行（例如 `shop-1.4.0.zip`）。清单大小上限为 1 MiB。服务端解出当前目标的库和随附的 `datapack/` 目录，目标缺失时会在日志中写出所需的三元组。库缓存位于服务端目录的 `.plugin-cache/`，以 zip 内容的 SHA-256 和目标三元组区分。重复启动时会核对缓存库的长度与 CRC，校验通过便直接复用。散装目录里的库也先按内容拷进缓存，再从缓存打开：库装进内存就不再卸载，同一个路径再打开还是旧的那份，换个路径，停服再开才会用上新代码。和它放在同一个文件夹里的其他动态库会一起拷过去，仍然在它旁边，macOS 用 `@loader_path`、Linux 用 `$ORIGIN` 照样找得到；Windows 查找依赖时本来就不看库所在的文件夹，需要的请静态链接进来。其他动态库放在更深一层文件夹里的，插件的库改在原处打开，日志里会写一行警告，换了新版要把整个程序重开才生效。库旁边的数据文件不会拷进缓存，请放在插件自己的目录里。zip 只解出插件自己的库，不带别的动态库。一天以上没用到的旧库会在启动时清掉；服务端停止后也可以自己清理缓存，下一次启动会重新生成。

zip 插件的配置和数据放在 `plugins/<id>/`，替换 zip 时继续使用同一目录。该目录可以只放配置和数据。几个包声明同一个 `id` 时，用版本最高的那个，其余的报重复并跳过；最高的版本有两份时分不出用哪份，都跳过。修改清单或替换动态库后重启服务端。

### 停用、删除和找回

这些都是 `plugins/` 里的文件，自己动手和让程序来做是一回事，下次启动时生效，正在跑的插件不受影响：

| 文件 | 作用 |
| --- | --- |
| `<id>.off` | 有这个文件就不装，配置和数据都留着。删掉它就重新启用 |
| `<id>.remove` | 下次启动前删掉插件。空文件或写一行 `code` 删程序，写一行 `data` 删 `plugins/<id>/` 里的配置和数据，两行都写就都删。写一行 `folder` 只删散装的程序，已经放进来顶替它的 zip 留着。没删成的话标记还在，这个插件那次不装，日志里写着原因 |
| `.trash/<id>-<版本>-<毫秒>/` | 换下来的旧包和删掉的东西，留 30 天。想找回，停服后把 zip 拷回 `plugins/`，把里面的 `data` 改名成 `<id>` 放回去 |
| `.incoming/` | 收到了、还没确认要装的包，半小时后清掉，不用管 |

插件写进世界存档、玩家和实体里的数据不在 `plugins/<id>/` 里，删插件时不会一起删。

原生插件等于让别人的程序在这台机器上运行：它能读写这台机器上的文件、连网络，权限和服务端一样。只装信得过的人做的。

## 开发时少重启

插件不卸载、不热重载：动态库一旦装上就留到进程退出，改了插件要重启服务器。开发时可以用**开发重启**把「存世界 → 停插件 → 关服 → 重新装插件」一步做完，插件内存里的状态还能带过去。它只限开发用，没有配置项，不触发时没有任何开销；普通的启动、重启和关服流程不变。

只想看自己插件的日志，在 `bamboo.toml` 里写 `log_level = "warn"` 和 `log_filter = "plugin::my_greeter=debug"`，别的就只剩警告和错误。控制台命令的回话也算信息，要留着就再加上 `,mc_bamboo_game::command::feedback=info`。

触发有两种，走同一条路：

- 服务器控制台输入 `plugins dev-restart`。只认服务器控制台：玩家、命令方块和 RCON 都不能触发。插件都没装上时也能用，改好了直接再来一次；`plugins/` 是空的时候没有这条命令。
- 桌面 APP 插件页的「开发重启」按钮（点两下确认）。

开发重启照普通关服走：插件逆装载序收到 `on_disable`，实现了 `save_dev_state` 的插件把状态写进 `plugins/.dev-state/<id>.bin`，世界照常存盘；然后重新发现、装载插件，`on_load` 成功后 `restore_dev_state` 拿回状态，状态文件随即删掉。接口见[原生插件 API](plugin-api.md#开发重启的状态搬运可选)。

开发时用散装目录装插件，改完代码重新构建，把新库装进去，然后触发开发重启。下面接着上一节的服务端目录，先拿掉 zip，免得和散装目录的 `id` 重复：

```bash
cargo build --offline -p my-greeter
plugin=target/agent-tmp/guide-server/plugins/my_greeter
rm -f "$plugin.zip"
mkdir -p "$plugin/lib/aarch64-apple-darwin"
cp tools/my-greeter/plugin.toml "$plugin/"
cp target/debug/libmy_greeter.dylib "$plugin/lib/aarch64-apple-darwin/.incoming"
mv "$plugin/lib/aarch64-apple-darwin/.incoming" "$plugin/lib/aarch64-apple-darwin/libmy_greeter.dylib"
```

装库时先拷到临时文件再改名，免得开发重启正好读到拷了一半的库。服务端打开的是缓存里的副本，换原文件不影响正在跑的。用 zip 时直接换掉 zip 即可，缓存按内容区分。

两种运行方式的区别：

- **命令行版**在 Linux 和 macOS 上重新执行自身（进程号不变），新的映像从头读配置、装插件，新编译的 `bamboo` 可执行文件也随之生效。监听套接字交给新映像继续用，端口在重启期间一直开着。Windows 上没有套接字继承，改为起一个同样参数的新进程接着跑，端口在重启期间关闭，在线玩家只能被踢出。
- **桌面 APP** 在进程内重起：监听套接字照用，每个库先拷到 `.plugin-cache/dev-restart/` 下的新路径再装，改过的代码才会生效。旧的库映像留在内存里，每开发重启一次就泄漏一份库的内存；退出 APP 才回收。

在线玩家的去向：`server.properties` 里 `accepts-transfers=true` 且没开代理转发时，服务端给每名玩家发 26.3 的转服包，目标是本服的监听地址（监听在 `0.0.0.0` / `::` 时是 `127.0.0.1` / `::1`），客户端马上自动连回，连接在监听队列里等新的服务端接手。新的服务端按官方规则只在 `accepts-transfers=true` 时接受转服来的登录，所以这一项关着（官方默认）时改为踢出，附一句「服务器正在重启重新装插件，稍后重连」的提示。客户端在别的机器上、而服务端监听在通配地址时，转服目标是回环地址，客户端会连不上，这时把 `server-ip` 设成具体地址。

和网络、异步接口的配合：

- 开发重启和普通关服一样，先关 `run_async` 的入口、最多等正在跑的任务 5 秒，在线玩家各发一次离服，再逆装载序停用插件，顺序不变。
- 新的服务端在插件全部启用完之前不放行登录（仍受连接的 30 秒时限约束），转服连回来的玩家要等新插件启用完才进服。
- 随插件的数据包 `plugin/<id>` 按新装上的版本重新读：散装目录直接读新的 `datapack/`，zip 每次装载都解压成新的一份。

限制：

- 不卸载、不在进程内换库，`dlclose` 一次也不调用。
- 桌面 APP 的旧库映像泄漏，只限开发用，不要拿开发重启代替正式的重启。
- 静态变量、插件自己起的线程不会随开发重启复位：命令行版是新进程，没有这个问题；桌面 APP 里旧库的线程还在跑，插件要在 `on_disable` 里自己停掉。
- 状态格式由插件自己定。代码改了以后读不懂旧状态就忽略它。

## 全局接口示例

`presentation` 用 `totalKillCount` 显示侧栏击杀数，根据在线人数更新 Tab 页眉，并给执行 `/countdown` 的玩家显示五秒 Boss 栏。构建 `presentation` 示例并把清单和动态库放入同名插件目录。[示例目录](../tools/mc-bamboo-plugin-example/examples/presentation)

`permissions` 从插件目录的 `config.toml` 读取玩家到节点的映射。在 `[players]` 下为每位玩家列出允许的节点。运行时所有在线玩家的命名权限查询由该提供者回答。[示例配置](../tools/mc-bamboo-plugin-example/examples/permissions/config.toml)

## 网络回调示例

编译 `cargo build --release -p mc-bamboo-plugin-example --example network`，按上面的目录结构安装库和 `examples/network/plugin.toml`。这个插件拒绝名单里的 `Denied`，把 MOTD 改成 `Network example`，在玩家已公告 `network:echo` 时原样返回收到的数据。它将 UUID 和待处理字节交给异步任务，求和后通过 `run_on_player` 回到该玩家所在岛发送结果。玩家已离线时，调度器丢弃该玩家任务。

随示例清单一起安装 `examples/network/datapack/` 后，`/datapack list enabled` 会显示 `plugin/network`，`/function network:hello` 会发出问候。散装插件把包放在 `plugins/<id>/datapack/`；模板打包脚本会把同名目录收入 zip。服务端为每次装载的 zip 单独解出数据包，替换版本后已删除的资源随旧版本一起消失。

## 用 C 写原生插件

不用 Rust 也能写原生插件，只要能产出动态库、能调函数指针。照着 [`examples/c`](../crates/mc-bamboo-plugin-abi/examples/c) 写：[`ping.c`](../crates/mc-bamboo-plugin-abi/examples/c/ping.c) 有一条命令和一个聊天监听器。头文件 [bamboo_plugin.h](../crates/mc-bamboo-plugin-abi/include/bamboo_plugin.h) 是单独一个文件，拷进你的项目就行，C11 和 C++ 都能用，函数表里每一项写着做什么、从哪个小版本起有。它和 SDK 一样是 MIT OR Apache-2.0。

```bash
# Linux
cc -std=c11 -O2 -shared -fPIC -fvisibility=hidden -I include ping.c -o libc_ping.so
# macOS
cc -std=c11 -O2 -shared -fvisibility=hidden -I include ping.c -o libc_ping.dylib
```

Windows 上打开「x64 Native Tools Command Prompt for VS」，用 `cl`；装了 LLVM 或 MinGW-w64 的用后两条之一：

```bat
cl /nologo /utf-8 /std:c11 /O2 /LD /I include ping.c /Fe:c_ping.dll
clang-cl /nologo /utf-8 /O2 /LD /I include ping.c /Fe:c_ping.dll
gcc -std=c11 -O2 -shared -static-libgcc -I include ping.c -o c_ping.dll
```

- **入口函数前面要有 `BAMBOO_EXPORT`。** Windows 的 DLL 缺省什么都不导出，少了它服务端会说找不到入口。用 `dumpbin /exports c_ping.dll` 能看到 `bamboo_plugin_v1` 就对了。
- 用 C++ 写时，头文件已经带了 `extern "C"`。别让异常跑出回调。
- 三种编译器编的 DLL 都放在 `lib/x86_64-pc-windows-msvc/`，目录名说的是服务端的平台。
- 描述符里的小版本填你用到的函数里最新的那个，填低了能装到更老的服务端。
- C 里踩空指针会带走整个服务器，拦不住。崩溃时留下的 `crash-reports/` 会写明是哪个插件的哪个回调。

打包：建好下面的目录，在这一层打成 `c_ping.zip`，再用 [`pack.py`](../tools/plugin-template/pack.py) 检查。Windows 10 以上自带的 `tar` 能打 zip。

```text
plugin.toml
lib/x86_64-pc-windows-msvc/c_ping.dll
lib/x86_64-unknown-linux-gnu/libc_ping.so
```

```bat
tar -a -c -f c_ping.zip plugin.toml lib
python pack.py c_ping.zip --output-dir release
```

## 写一个 WASM 组件插件

WASM 支持 346 个宿主接口和 217 个事件，原生的只差 3 个给插件线程用的 `remote*`，组件起不了线程，用不上。WASM 通过 [wasm_host](../plugins/wasm-host) 运行，同一份组件可以跨平台部署。组件通过宿主操作世界，不能直接读取进程内存、打开文件或创建网络连接。详见[资源限制](plugin-api.md#资源上限)。

**服务器和 wasm_host 要一起更新，组件不用重编**：用已发布的 1.3 SDK 编的组件照样能装能跑，要用新接口时再换 SDK。1.3 SDK 的 `Manifest` 换到这一版后要补一个 `.pooled()` 或 `.single()`。

### 装上宿主

停服后把发行包 `optional-plugins/` 里的 `wasm_host.zip` 原样放进 `plugins/`，再建一个放组件的文件夹 `plugins/wasm_host/plugins/`：

```text
plugins/
  wasm_host.zip
  wasm_host/
    plugins/            # 组件放这里，重启后加载
```

官方没有的平台自己编，在仓库根目录用 Python 3.11+ 运行 `python3 tools/package-plugins.py`，从 `target/plugin-packages/` 里拿 `wasm_host.zip`。

### 用 Rust 写 guest

准备一次目标平台：`rustup target add wasm32-wasip2`。在仓库外新建名为 `greeter` 的 Rust 库。把下面的 SDK 路径换成实际路径，加入 `Cargo.toml`。

```toml
[lib]
crate-type = ["cdylib"]

[dependencies]
bamboo-wasm = { path = "<Bamboo 仓库>/plugins/wasm-host/sdk" }
```

`src/lib.rs`：

```rust
use bamboo_wasm::{Event, EventData, Manifest, Plugin, Registrar, Status, api, kind, priority};

struct Greeter;

impl Plugin for Greeter {
    // id 必须等于安装后的文件名 greeter.wasm。
    const MANIFEST: Manifest = Manifest::new("greeter", "1.0.0").pooled();

    fn load(_config: &str, registrar: &Registrar) -> Result<Self, Status> {
        registrar.event(kind::PLAYER_CHAT, priority::NORMAL, false, 0)?;
        registrar.command("greet", 0, 0)?;
        Ok(Self)
    }

    fn on_event(&mut self, event: &mut Event, _user: u64) -> Result<(), Status> {
        if let EventData::PlayerChat(chat) = &event.data {
            if chat.text.contains("spam") {
                event.set_cancelled(true);
                api::message(event.player, "That message was not sent.")?;
            }
        }
        Ok(())
    }

    fn on_command(&mut self, sender: u64, _arguments: &str, _user: u64) -> Result<(), Status> {
        api::message(sender, "Hello!")
    }
}

bamboo_wasm::export!(Greeter);
```

构建并安装：

```sh
cargo build --release --target wasm32-wasip2
cp target/wasm32-wasip2/release/greeter.wasm <服务端>/plugins/wasm_host/plugins/
```

示例注册 `/greet`，可以与原生模板的 `/hello` 同时使用。
同目录下的 `greeter.toml`（可选）会原文传给 `load` 的第一个参数。重启服务端后日志里每个 guest 有一行 `loaded guest greeter 1.0.0` 或装载失败的原因。管理员的 `/plugins` 把装上的 guest 也列出来，名字是 `wasm.greeter`；每个 guest 的状态和计数在插件快照的 `stats` 字段里，没装上的也在，写着原因。

写 guest 时记住这几件事：

- 清单要写 `.pooled()` 或 `.single()`。`pooled` 的每个线程用自己的实例，各岛并行，但 `self`、`static`、`Mutex` 里的数据**不互通**；`single` 只有一份内存，同一时间只跑一个回调，忙的时候别的岛会跳过这一次。拿不准就用 `pooled`，把数据放到下面这几处。
- 全服一份的数据（封禁名单、传送点、计数）用 `Shared`、`Counter`，能存盘，见[组件自己的数据](plugin-api.md#组件自己的数据)；跟着玩家、物品、方块的用 `PersistentKey`；跟着岛的用 `IslandLocal`。
- `PersistentKey` 能存的种类和原生 SDK 一样，列表是 `Vec<Tag>`，复合是 `Compound`；嵌套最多 128 层，因为组件的调用栈小。
- 事件、任务和命令回调的预算是 5 ms，后台的 `on_chunk` 是 20 ms，超出就被打断。被打断或者 panic 只丢掉那个实例，下一次调用换新的；一分钟里超过 5 次才停用。内存里记着的句柄怎么办见[故障](plugin-api.md#时间预算和故障)。日志写着停在哪个函数，不要用 `strip = true` 编。
- 没有文件、网络、环境变量和线程，标准库里碰到它们得到普通的错误。`println!` 会写进日志，要选级别用 `api::log`。

[`examples`](../plugins/wasm-host/examples) 里有 `guard`、`spawn_guard`、`entity_rules`、`warp` 和 `claims` 五个原生示例的组件版。拒绝登录、隐身、名牌、改聊天、运行命令和权限提供者的写法看 [`fixtures/warden.rs`](../plugins/wasm-host/examples/fixtures/warden.rs)，离线存档、方块变化和读区块看 [`fixtures/archive.rs`](../plugins/wasm-host/examples/fixtures/archive.rs)。端到端测试用 `bamboo-plugin-test` 的 `WorldBuilder::plugin_directory` 装一个真实的 `plugins/` 目录，写法见 [`tests`](../plugins/wasm-host/tests)。改完跑 `plugins/wasm-host/check.sh`。

### 用 C 写 guest

[`examples/c`](../plugins/wasm-host/examples/c) 是一个最小的 C 示例：装载时订阅聊天，拦下带 `spam` 的消息并提示发送者。`build.sh` 用 `wit-bindgen c` 从 WIT 生成绑定，再用 wasi-sdk 的 clang 编成组件。`chat_filter.wit` 里 `include` 契约的 `base` 世界，再写上自己要的导出 `on-player-chat`，别的不用管；装法和 Rust 的一样，把 `chat_filter.wasm` 放进 `plugins/wasm_host/plugins/`。别的语言照同一份 WIT 生成绑定即可。


### 使用组件版接口

在[接口速查](https://wjz-p.github.io/Bamboo/docs/plugin-reference.html?sdk=wasm)和[事件速查](https://wjz-p.github.io/Bamboo/plugins.html?sdk=wasm)选择 **WASM Rust / WIT**。组件通过 `bamboo_wasm::api` 调用宿主，常量和结构体可从 `bamboo_wasm::abi` 取得。事件编号使用 `kind`，监听优先级使用 `priority`。

以下代码在持有生物的回调中记录返航点，登记每五刻执行一次的自定义目标。

```rust
use bamboo_wasm::{api, Status};

fn start_patrol(entity: u64) -> Result<(), Status> {
    let here = api::entity_subject_of(entity)?.location;
    api::set_home(entity, here)?;
    api::add_goal(entity, 2, 5, 42)
}
```

在 `on_task(&mut self, entity, user)` 里按 `user == 42` 分流，用 `api::navigation(entity)?` 查询路线，按需要调用 `api::navigate_to` 或 `api::return_home`。任务和目标使用同一个回调，请给不同用途分配不同编号。不要在每次执行时重新规划已在行进的路径。

| 示例源码 | 可以验证的行为 |
|---|---|
| [parity.rs](../plugins/wasm-host/examples/fixtures/parity.rs) | 绕墙导航、装备 NBT、战斗、状态通知、世界控制、计分板与 Boss 栏 |
| [modern.rs](../plugins/wasm-host/examples/fixtures/modern.rs) | 1.4 的窗口、给拿物品、批量写方块、结构、区域、等区块、同步服务、合岛和共用数据 |
| [peer.rs](../plugins/wasm-host/examples/fixtures/peer.rs) | 跨组件服务和账本权限、同名属性隔离、异步回到主控、虚拟箱子 |
| [gateway.rs](../plugins/wasm-host/examples/fixtures/gateway.rs) | 预登录、服务器列表、消息通道、权限提供者和开发重启状态 |

在仓库或 SDK 根目录执行以下测试。测试会构建真实的动态库和组件，并在临时目录中装载。示例包含刻意返回错误以验证隔离的命令，仅用于测试。

```sh
cd plugins/wasm-host
cargo test --locked -p bamboo-wasm-host-tests --test parity
```

### 评估 WASM 调用成本

事件、任务、命令和补全回调的 5 ms 是单次执行预算。实际成本取决于参数、业务逻辑、
宿主调用和并发竞争。优先用事件现有字段，确实需要查世界时再调宿主，并尽量合并读写。
默认实例池允许多个岛并行处理。`single` 会共享一个实例，适合调用不频繁、确实要共享内存状态的插件。
实例等待超时和执行超时的处理不同，详见[实例池](plugin-api.md#实例池)与[回调预算](plugin-api.md#时间预算和故障)。

在 Apple M4 Pro 上运行[组件微基准](../plugins/wasm-host/bench)，使用与宿主相同的 Wasmtime epoch 中断模式。
下表是 9 轮的单次调用耗时中位数。测试用独立的 [probe.wit](../plugins/wasm-host/bench/wit/probe.wit)
和[示例计算](../plugins/wasm-host/bench/guest/src/lib.rs)。每项每轮调用 524,288 次。

| 调用 | 单次中位数 |
|---|---:|
| 空调用 | 30.2 ns |
| 传入短聊天文本并处理长度 | 75.1 ns |
| 传入完整受伤事件并做条件判断 | 165.9 ns |
| 传入精简受伤参数并做同样判断 | 42.9 ns |

这些数字只反映微基准中的组件边界和示例操作。真实插件还要支付事件分发、取实例、查询世界及自身逻辑的开销。
要评估对 TPS 的影响，建议用同一世界和玩家负载对照测量启用与停用插件的每刻耗时。

```sh
cd plugins/wasm-host/bench
cargo build --release --locked --target wasm32-wasip2 -p bamboo-bench-guest
cargo build --release --locked -p bamboo-component-bench
python3 measure.py
```

## 插件编一次，能用多久

- **插件接口（C ABI）是「主.小」。** 主版本一样、服务端的小版本不低于插件要的，就能装。1.x 里只加不改：给 1.0 编的插件，以后每个 1.x 服务端都能用，不用重编。
- **反过来，要 1.4 的插件装不进 1.3 的服务端**，日志会说清楚要哪个版本。没用到新功能的话，用 [`min_abi`](plugin-api.md#装到更老的服务端) 声明低一点就能装。
- **Rust SDK `bamboo-plugin` 的「主.小」和它带的接口一样，末位只修 SDK 自己。** 升末位、升小版本都不会让你的代码编不过。要换掉的写法先标 `#[deprecated]`，至少留两个小版本。
- **事件会越来越多。** `match event.data` 里要留一条 `_ =>`。
- **WASM 组件看 WIT 包的版本。** `bamboo:plugin@1.4.0` 随正式版发布以后不再改，新功能放进新的版本号，宿主同时认旧的。1.3.0 在测试版期间改过导出，用它编的组件要重编。
- **测试工具 `bamboo-plugin-test` 跟着服务端走，不作承诺。** 用和 SDK 一样的标签。
- **Minecraft 换版本不影响接口版本。** 方块和物品的编号会变，存名字，别存编号。

| SDK | 接口 | 服务端 | 组件 WIT |
|---|---|---|---|
| 1.3.x | 1.3 | 0.1.0-beta.2 起 | `bamboo:plugin@1.3.0` |
| 1.4.x | 1.4，`min_abi` 可以更低 | 0.1.0-beta.2 之后的下一版起 | `bamboo:plugin@1.4.0` |
