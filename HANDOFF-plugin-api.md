# Bamboo 插件 API 接手文档

**原生与 WASM 已覆盖同一套 224 个宿主接口、205 个事件。** 组件有独立的服务端身份 `wasm.<id>`。启动时更新服务端、`wasm_host` 和全部组件，无旧 WIT 导出兼容层。[组件权限及生命周期](docs/plugin-api.md#wasm-组件插件) · [端到端测试](plugins/wasm-host/tests/tests/parity.rs)。

## 1. 换机后从 main 直接接手

本文与所需源码、配置和测试一起纳入 Git。**不用解压旧交接包，也不要重复应用补丁。** 在已克隆的 Bamboo 仓库里先查看 `git status -sb`。如果当前在干净的 `main` 上：

```sh
git pull --ff-only origin main
git switch -c codex/plugin-combat
```

若已有本地修改、分支分叉或正在处理其他任务，保留原工作区，先核实当前进度。需要独立接手时，可执行 `git fetch origin`，再用 `git worktree add -b codex/plugin-entity-targets ../Bamboo-plugin-targets origin/main` 创建新工作区；选择未占用的分支名和目录。不要强制重置或清理已有文件。若新版本已实现某项，先跑对应测试，再接着做剩下的部分。

**识别点**：应能找到 `plugins/bamboo-menus/default.toml`、`crates/mc-bamboo-game/src/menu/virtual_chest.rs`、`crates/bamboo-plugin-test/tests/mob_hooks.rs`、`tools/pages/ai.mjs` 和 `docs/plugin-api-comparison.md`。新机器没有旧的 `target/` 是正常的。

## 2. 已确定的设计边界

- **宿主只提供通用能力，玩法交给插件。** 宿主管理实体归属、事件顺序、参数校验、窗口同步和资源生命周期；不要在核心写死守卫、仇恨表、商店、价格或菜单跳转。
- **单实体可控，保留多岛并行。** 事件中拿到主体快照不代表能修改整座岛。跨刻保存 UUID，使用 `run_on_entity` / `run_on_player`，在执行时重查归属和存活。不要跨线程持有世界引用或等待另一岛的锁。
- **看实际效果，不凑方法数。** 优先补能支撑完整插件的能力。避免默认对每个实体每刻回调；需要验证未订阅时的成本、订阅后的吞吐和玩家实际可见的行为。
- **原生和 WASM 逐项核实。** 不能仅凭 Rust SDK 有某个方法就标成 WASM 可用。公开接口、文档、AI 参考、测试与示例要同步更新。

## 3. 已完成的基线

| 部分 | 当前事实 | 从哪里开始看 |
|---|---|---|
| ABI 与 SDK | Minecraft Java 26.3，C ABI 1.3 开发版。224 个宿主函数，64 位表长 1,800 字节，205 个原生事件。WASM 对应 224 个宿主入口、205 个事件 | [接口速查](docs/plugin-reference.md) · [版本说明](docs/plugin-api-1.3.md) |
| 生物 | 能开关单个生物的 NoAI、读写装备副本、拒绝选敌。普通僵尸可指定目标。支持查找附近实体和射线命中，支持按生物设置巡逻、返航和插件目标优先级，未开放 Brain 记忆树替换 | [双僵尸测试](crates/bamboo-plugin-test/tests/mob_hooks.rs) · [能力边界](docs/plugin-ecosystem.md) |
| 菜单 | Menus 0.2.0：1–6 行只读虚拟箱、图标、左右键、权限、跳页和原版对话框。不是交易容器。旧配置只含 columns 时仍显示对话框 | [默认配置](plugins/bamboo-menus/default.toml) · [插件实现](plugins/bamboo-menus/src/lib.rs) · [窗口实现](crates/mc-bamboo-game/src/menu/virtual_chest.rs) |
| 成品插件 | Lands、Essentials、Welcome、Menus。已在 Windows 用合并后的 ZIP 跑通菜单跳页调用 Welcome 服规 | [插件目录](plugins/catalog.json) · [联合装载测试](crates/bamboo-plugin-test/tests/bundled.rs) |
| API 对照 | 26.3 版本静态统计：Bamboo Rust SDK 288 项；Spigot 5,441、Paper 8,216 个类型内方法名。与宿主函数是不同口径，不是覆盖率 | [对照报告及复查步骤](docs/plugin-api-comparison.md) · [统计工具](tools/audit-plugin-api.java) |
| Pages 与桌面 | 事件和接口支持切换原生、WASM 和双 SDK 示例。AI 文档由源码生成。接口卡片和 AI 参考由源码、契约与接口表相互校验 | [站点构建](tools/pages/build.mjs) · [AI 文档生成](tools/pages/ai.mjs) |

新 SDK 依赖扩展后的表长。**旧服务端即使也写着 1.3，仍可能装不下新插件**。服务端、SDK 和插件要取自同一份源码。不要把旧的 [1.3 提案](docs/plugin-api-1.3-proposal.md) 当成当前实现，也不要把本地构建当作已上线。

## 4. 第一批验收范围：选敌与感知

当前签名与限制见[原生接口](docs/plugin-api-1.3.md#范围查询与射线)。[双僵尸测试](crates/bamboo-plugin-test/tests/mob_hooks/targets.rs)用两个独立插件验证取消和实际战斗，[游戏侧测试](crates/mc-bamboo-game/src/world/plugin/entity_tests.rs)覆盖目标失效、选区上限、遮挡和归属。

1. **读、设、清除当前目标。** 从普通僵尸开始，明确目标是玩家、生物或无目标。区分“不存在”“不归当前岛”“不支持”“被插件否决”。确认是否适用于使用脑记忆的生物；不支持时明确返回，不要假成功。
2. **复用原有 `TargetChange` 路径。** 查清普通行为选择器、脑记忆和并行提交的差异。变更前提供旧目标和拟定目标，允许其他插件取消。不要裸写目标字段，也不要绕过事件。定义重复设置、回调重入和目标失效时的行为。
3. **补感知查询。** 参考 `players_in` 做有界的非玩家实体查询，支持类型筛选、稳定顺序、候选与返回上限。不要隐式加载区块。射线命中作为独立一步验证遮挡、距离和跨岛边界。
4. **用测试插件证明能力。** 两只僵尸、一名生存模式玩家和另一个有效目标；只控制其中一只。验证读取、主动改换、撤销、清空、目标离线或死亡、跨岛及任务退役。既检查回调，也检查后续实际追击或攻击行为。控制组不要只看事件总数。

**实现路线**（从仓库根目录定位）：

| 环节 | 文件或符号 |
|---|---|
| 原版目标写入与拦截 | `crates/mc-bamboo-blocks/src/entity/mob/mod.rs` 的 `set_attack_target`，`entity/hooks.rs` 的 `rejects_target`，`entity/mob/brain/memory.rs`，`entity/parallel/ordered.rs` |
| 游戏侧归属和事件 | `crates/mc-bamboo-game/src/plugin/{entity_api,entity_events,context}.rs`，先看 `entity_owner`、`mutate_entity`、`EntityEvent::Target`、`players_in` |
| C 契约与原生宿主 | `crates/mc-bamboo-plugin-abi/src/{contract,layout}.rs`、`crates/mc-bamboo-plugin/src/{lib,runtime}.rs`。遵守表尾追加与冻结版本规则，先明确版本策略 |
| SDK 和 WASM | `crates/bamboo-plugin/src/context.rs`；组件另查 `plugins/wasm-host/{wit,host/src,sdk/src}`。独立 Cargo 工作区和锁文件 |
| 测试 | `crates/bamboo-plugin-test/tests/mob_hooks.rs`、`crates/mc-bamboo-game/src/world/plugin/{entity_tests,entity_action_tests,ordered_events}.rs` |
| 文档与发布 | `docs/plugin-reference.md`、`docs/plugin-api.md`、`tools/pages/{api,events,ai}.mjs`。站点构建会检查接口、SDK、WIT 是否一致 |

### 第二批验收范围

[双插件集成测试](crates/bamboo-plugin-test/tests/combat.rs)覆盖同名修饰符、装备、生命值、伤害监听顺序、跨岛隔离和失败清理。串行和四线程伤害结算见[游戏测试](crates/mc-bamboo-game/src/world/plugin/ordered_damage.rs)。[接口说明](docs/plugin-api-1.3.md#属性与战斗)与[通知时序](docs/plugin-api.md#状态变化通知)列出读写范围。

### 第三批验收范围

- [导航](crates/bamboo-plugin-test/tests/navigation.rs)在齐步与双岛并行下验证真实绕墙、优先级、暂停、停止、返航、跨岛拒绝和每刻预算。
- [商店与银行](crates/bamboo-plugin-test/tests/services.rs)用两个插件验证授权、请求过期、余额和日志重放，并检查世界修改和隐藏规则叠加。
- [可见性](crates/mc-bamboo-game/src/world/plugin/visibility_tests.rs)核对静止观察者收到的实体生成和移除包。经济账本只保证单笔日志内的双方余额，物品发货另做补偿。

## 5. 复现和验收

在新工作区根目录执行。使用仓库指定的 Rust 工具链（工作区要求至少 1.96）、Python 3.11+、Node.js 24。首次依赖不齐时先联网获取，避免一开始就加 `--offline`。Windows 如遇 Python 返回 9009，先确认 `python --version` 是有效解释器。

```powershell
$env:PYTHONUTF8 = '1'
cargo test --locked -p bamboo-plugin-test --test mob_hooks --test combat --test navigation --test services
cargo test --locked -p mc-bamboo-game --lib -- world::plugin::change_tests:: world::plugin::ordered_damage::
cargo test --locked -p mc-bamboo-plugin-abi -p bamboo-plugin -p mc-bamboo-plugin -p bamboo-plugin-test -p bamboo-menus -p bamboo-essentials -p bamboo-lands -p bamboo-welcome
cargo test --locked -p mc-bamboo-game --lib -- world::plugin::entity
cargo test --locked -p mc-bamboo-game --lib -- menu:: world::plugin::inventory_tests
python -B tools/package-plugins.py --check
npm --prefix tools/pages ci --ignore-scripts
npm --prefix tools/pages test
npm --prefix tools/pages run build
python -B tools/readme-charts/test_charts.py
git diff --check
```

改了 ABI 声明后，更新布局并用仓库测试生成 C 头文件，随后清掉环境变量再做独立校验：

```powershell
$env:BAMBOO_GENERATE_PLUGIN_HEADER = '1'
try { cargo test --locked -p mc-bamboo-plugin-abi --test header generated_header_matches_contract }
finally { Remove-Item Env:BAMBOO_GENERATE_PLUGIN_HEADER -ErrorAction SilentlyContinue }
cargo test --locked -p mc-bamboo-plugin-abi --test header
```

需要验证真实插件包时，用本机平台重新构建，且只对本次自己构建的 ZIP 执行装载测试：

```powershell
$env:BAMBOO_BUILT_PLUGINS = Join-Path $PWD 'target/handoff-plugins'
python -B tools/package-plugins.py --output-dir $env:BAMBOO_BUILT_PLUGINS
if ($LASTEXITCODE) { throw '插件打包失败' }
cargo test --locked -p bamboo-plugin-test --test bundled -- --ignored
```

网站输出在 `target/pages/`，复查 `llms.txt`、`llms-full.txt`、`ai/api.txt` 和 `ai/events.txt`。生成物不作为维护源。改了页面中文时可用 `python -B tools/readme-charts/site_font.py` 更新字体子集。API 数量复查另需 JDK 25 和指定版本的两个 API JAR，详见对照报告，不影响普通开发。

**初次交接时的历史验证记录**：87 项插件与接口测试通过，135 项菜单及物品栏回归通过，另有 3 项手动计时测试跳过；独立 ZIP 联合装载通过；Pages 23 项测试及图表 14 项测试通过。双平台插件包已构建，联合装载是在 Windows 的进程内测试世界完成的。没有真人客户端验收、Linux 真服验收或线上部署记录。换机后请重新验证，勿直接沿用旧结论。

## 6. 当前验证记录

选敌与感知、属性与战斗已通过进程内世界测试。24 个刻末事件均验证了变化触发一次、下一次采样无重复、同刻还原不触发。原生 SDK、C 头文件、WASM 独立工作区、四个本机构建的插件 ZIP 联合装载和重启、Pages 构建均通过。没有用真人客户端验收。生成 SDK 前，记得确认新增的源码也在 `git ls-files` 的清单内，打包程序按这个清单收集文件。

### 状态采样开销

运行 `cargo test --locked --release -p mc-bamboo-game --lib measure_state_notifications -- --ignored --nocapture`。测试只计一个岛上 5,000 只牛的状态采样，排除生成、AI、物理和用户回调执行。每组预热 10 次，随后在状态不变时采样 101 次，最后修改一只牛的生命并检查通知次数。

本机 7 轮中，各轮 p50 的中位数为仅订阅生命变化 0.101 ms、订阅全部 13 种生物变化 0.623 ms。各轮 p95 的中位数分别为 0.109 ms、0.995 ms。无订阅直接返回，p50 小于计时器分辨率。这组耗时不能用来推算整服 TPS 或每刻大量回调的耗时。
