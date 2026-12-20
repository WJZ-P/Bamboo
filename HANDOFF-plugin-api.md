# Bamboo 插件 API 接手文档

**下一步：先让插件能为一只僵尸读取、指定和清除攻击目标，并用两只僵尸验证隔离。** 菜单、网站和 API 盘点已经完成，不需要从头重写。先读第 2–4 节，按第 5 节验证。

## 1. 换机后从 main 直接接手

本文与所需源码、配置和测试一起纳入 Git。**不用解压旧交接包，也不要重复应用补丁。** 在已克隆的 Bamboo 仓库里先查看 `git status -sb`。如果当前在干净的 `main` 上：

```sh
git pull --ff-only origin main
git switch -c codex/plugin-entity-targets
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
| ABI 与 SDK | Minecraft Java 26.3，C ABI 1.3 开发版。119 个宿主函数，64 位表长 960 字节，181 个原生事件。WASM 对应 66 个宿主入口、178 个事件 | [接口速查](docs/plugin-reference.md) · [版本说明](docs/plugin-api-1.3.md) |
| 生物 | 能开关单个生物的 NoAI、读写装备副本、拒绝选敌。不能直接指定攻击目标，尚无插件导航或自定义行为树 | [双僵尸测试](crates/bamboo-plugin-test/tests/mob_hooks.rs) · [能力边界](docs/plugin-ecosystem.md) |
| 菜单 | Menus 0.2.0：1–6 行只读虚拟箱、图标、左右键、权限、跳页和原版对话框。不是交易容器。旧配置只含 columns 时仍显示对话框 | [默认配置](plugins/bamboo-menus/default.toml) · [插件实现](plugins/bamboo-menus/src/lib.rs) · [窗口实现](crates/mc-bamboo-game/src/menu/virtual_chest.rs) |
| 成品插件 | Lands、Essentials、Welcome、Menus。已在 Windows 用合并后的 ZIP 跑通菜单跳页调用 Welcome 服规 | [插件目录](plugins/catalog.json) · [联合装载测试](crates/bamboo-plugin-test/tests/bundled.rs) |
| API 对照 | 26.3 版本静态统计：Bamboo Rust SDK 183 项；Spigot 5,441、Paper 8,216 个类型内方法名。与宿主函数是不同口径，不是覆盖率 | [对照报告及复查步骤](docs/plugin-api-comparison.md) · [统计工具](tools/audit-plugin-api.java) |
| Pages 与桌面 | 事件和接口分类已区分原生可用、WASM 可用和原生独有。AI 文档由源码生成。网站主题、图片、压测交互、桌面材质也是本批未提交成果 | [站点构建](tools/pages/build.mjs) · [AI 文档生成](tools/pages/ai.mjs) |

新 SDK 依赖扩展后的表长。**旧服务端即使也写着 1.3，仍可能装不下新插件**。服务端、SDK 和插件要取自同一份源码。不要把旧的 [1.3 提案](docs/plugin-api-1.3-proposal.md) 当成当前实现，也不要把本地构建当作已上线。

## 4. 第一批推荐任务：选敌与感知

以下是交接建议，不是已存在的接口或已经冻结的签名。先做第一项闭环，再扩大范围。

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

后续顺序建议：属性修饰器与伤害编辑 → 装备变化和逐槽掉率 → 寻路、停止、返航、行为优先级 → 跨插件服务发现与异步交互。先把通用接口和测试打通，再做守卫、权限组、变量、经济与商店插件。

## 5. 复现和验收

在新工作区根目录执行。使用仓库指定的 Rust 工具链（工作区要求至少 1.96）、Python 3.11+、Node.js 24。首次依赖不齐时先联网获取，避免一开始就加 `--offline`。Windows 如遇 Python 返回 9009，先确认 `python --version` 是有效解释器。

```powershell
$env:PYTHONUTF8 = '1'
cargo test --locked -p bamboo-plugin-test --test mob_hooks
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

**交接时的验证记录**：87 项插件与接口测试通过，135 项菜单及物品栏回归通过，另有 3 项手动计时测试跳过；独立 ZIP 联合装载通过；Pages 23 项测试及图表 14 项测试通过。双平台插件包已构建，联合装载是在 Windows 的进程内测试世界完成的。没有真人客户端验收、Linux 真服验收或线上部署记录。换机后请重新验证，勿直接沿用旧结论。

## 6. 给接手 Codex 的任务

> 先读仓库根目录 HANDOFF-plugin-api.md 和 docs/plugin-api-comparison.md，核对工作区是否已有 119 个宿主入口、Menus 0.2.0 和双僵尸测试。如果缺失先报告，别在旧基线上重做。保留现有未提交工作。接下来专注第一批的第一项：针对普通僵尸实现插件读取、指定、清除攻击目标，沿用 TargetChange 否决和多岛归属机制。先读真实选敌路径，再写代码并运行双僵尸与跨岛测试。宿主只提供可复用接口，守卫策略放测试插件。同步更新契约、布局、C 头文件、SDK、文档、Pages 和 AI 参考，明确原生与 WASM 支持边界。最后报告改动、实测结果和未验证项；不要自行推送、发布或删除玩家数据。
