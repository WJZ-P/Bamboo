# 插件 API 1.3 开发版

[按用途查接口和调用示例](plugin-reference.md) · [在线搜索接口](https://wjz-p.github.io/Bamboo/docs/plugin-reference.html)

本版新增 22 个原生入口，其中 13 个有 WASM 对应方法。另将 8 个已有入口开放给组件。
64 位 `BambooHostTable` 共 122 个函数指针，大小 984 字节。旧的 1.0–1.2 表前缀和事件编号保持不变。
开发版表尾的 `show_dialog`、`entity_ai`、`set_entity_ai`、`open_chest`、`chest_user`、`finish_chest`、`entity_target`、`set_entity_target` 和 `clear_entity_target` 仅原生可用。
用这份 SDK 构建的插件需要同步更新服务端，旧的 1.3 开发构建表长不足。见[菜单与生物示例](plugin-ecosystem.md)。
使用新 SDK 编译的插件需要 1.3 宿主。原生清单仍填 `abi = 1`，组件清单填 `abi = "1.3"`。

- [C 头文件](../crates/mc-bamboo-plugin-abi/include/bamboo_plugin.h) · [Rust API](../crates/bamboo-plugin/src/context.rs) · [物品操作](../crates/bamboo-plugin/src/persistent.rs)
- [WIT 1.3.0](../plugins/wasm-host/wit/1.3.0/plugin.wit) · [组件 SDK](../plugins/wasm-host/sdk/src/api.rs) · [可运行的组件示例](../plugins/wasm-host/examples/fixtures/inspect.rs)

### 回调与空间

| 接口 | 结果和边界 |
|---|---|
| `context_kind()` | 当前回调借用的资源类型。主控 1，本岛 2，世界 3，单玩家 4，单实体 5，方块事件 6，放置 7。可以用原生 `abi::CONTEXT_*`、组件 `scope::*`。每个回调重新查询。 |
| `owns_chunk(dim, x, z)` | 本岛或世界回调可用。以**区块坐标**检查区块是否已加载且归当前回调持有，不会新增加载票。实际操作仍会检查归属。 |
| `players_in(area)` | 返回选区内玩家句柄，按编号升序。临时借入的其他岛玩家按原始归属过滤。整片区域必须持有，缺列返回 `NOT_OWNED`。利用玩家网格找候选，检查上限 4096，结果上限 256，超出时返回 `REFUSED`。 |
| `snapshot_blocks(area)` | 本岛或世界回调一次复制至多 4096 格。依次遍历 y、z、x，x 变化最快。无法读取的格子是 `None`，C 端是 `UINT64_MAX`，空气仍是有效状态。 |

`Area` 指单维度的整数方块坐标盒，下界包含，上界不包含，最多覆盖 16 个区块列。水平坐标限 ±30,000,000，y 为 −2048 到 2047。
例如 `min=(-1, 64, 0)`、`max=(1, 65, 1)` 包含两格，跨过两个区块。
C 端批量读取时传入输出数组、元素容量和非空的计数指针。容量不足会写回所需总数并返回 `TOO_OLD`，不写半份结果。
复制的状态可带出回调，后续执行修改前需要重查，快照不含区块交付代、岛代或原生指针。

### 普通僵尸的攻击目标

仅原生插件可调用以下三个入口。第一个参数是本次回调中普通僵尸的运行时句柄。跨刻请保存僵尸的 UUID，用 `run_on_entity` 跟随它，任务退役时清理插件状态。读取和变更都要求持有主体所在的岛。目标必须在主体所在维度且同属当前回调。宿主不会为此加载区块、借用远端实体或等待另一个岛。

| 原生 Rust 调用 | 结果 |
|---|---|
| `api.entity_target(zombie)?` | 返回 `Option<abi::AttackTarget>`。有目标时，`kind` 为 `ATTACK_TARGET_PLAYER` 或 `ATTACK_TARGET_MOB`，`entity` 是对应句柄，`uuid` 是持久身份。C 调用方检查 `BAMBOO_ATTACK_TARGET_NONE` 和零句柄。 |
| `api.set_entity_target(zombie, target_uuid)?` | 在执行时重新解析目标 UUID。玩家用 `api.player(player)?.uuid`，非玩家生物用 `api.entity_subject(mob)?.uuid`。不传网络 ID。 |
| `api.clear_entity_target(zombie)?` | 请求清除当前目标。无需传入特殊 UUID。原版 AI 下次仍可选敌。 |

目标变更前同步分发事件 45 `TargetChange`。监听器从 `subject.entity` 识别僵尸，`previous` 和 `proposed` 是句柄，零表示空。取消后原目标不变。重复指定同一个有效目标、重复清空已空字段均成功且不再触发事件。事件回调只有主体快照，不能嵌套读写攻击目标。WASM 1.3.0 可监听和否决同一事件，WIT 没有这三个宿主导入。

读操作不改变 AI。目标已死、离线、不再可见或失去可攻击资格时返回 `None`。如果原版 AI 仍保留失效的原句柄，显式清空仍会对这个旧值发出一次可取消的变更。指定目标不修改 NoAI，不保证有路可走，也不锁定后续选择。需要持续保护某个目标时，由插件在事件中实施规则。

| 状态 | 处理方式 |
|---|---|
| `NOT_OWNED` | 回调没有主体的归属权或无法定位其句柄，或目标 UUID 仍在其他岛、维度或移交中。等下次持有时再查。 |
| `NOT_FOUND` | 主体已死亡，或请求的目标 UUID 已失效、离线或死亡。停止使用该目标。 |
| `UNAVAILABLE` | 主体不是普通僵尸（包括使用脑记忆的生物），或回调只有受限视图。 |
| `INVALID` | 不能攻击自己、队友、非活体、无敌生物、盔甲架、假人、创造或旁观玩家。和平难度也不能指定玩家。 |
| `REFUSED` | 监听器否决了此次变更。读取现有目标再决定下一步。 |

[可运行的双僵尸示例](../crates/bamboo-plugin-test/tests/mob_hooks/targets.rs) · [事件与回调权限](plugin-api.md#并行实体事件回调中的宿主权限)

### 注册表与方块属性

`registry_id(kind, key)` 接受带命名空间的注册名，`registry_key(kind, id)` 反向查询。
原生常量前缀为 `abi::REGISTRY_`，组件使用 `bamboo_wasm::registry`。
物品、方块、实体类型、效果、声音、群系依次为 1–6。方块注册编号与具体方块状态句柄不同。
`in_tag(kind, id, tag)` 在当前世界的标签表查询，例如 `minecraft:logs`，不带井号。
缺少世界绑定或对应的标签表返回 `UNAVAILABLE`，未知编号或键返回 `NOT_FOUND`。重载数据后按名字重新查询。

`parse_state("minecraft:oak_log[axis=x]")` 解析完整方块状态。省略的属性取默认值，重复键、未知属性和非法值会被拒绝。
`format_state(handle)` 输出含命名空间和所有属性的规范字符串。两个函数均不读取或改写世界里的方块。

### 可取消的任务

`schedule(plan, user)` 返回本插件持有的任务编号。C 调用时传 `BambooTask`，Rust SDK 转用插件的
`on_task` 和 `on_retired`。任务类型为 `GLOBAL`（1，主控）、`CHUNK`（2，维度和区块坐标）、
`PLAYER`（3，玩家 UUID）、`ENTITY`（4，实体 UUID）。原生用 `abi::TASK_*` 和 `TaskPlan.uuid`，
组件用 `task::*` 和 `TaskPlan.id`。以下示例每隔 20 刻跟随玩家执行一次。

```rust
use bamboo_plugin::{Api, Status, abi};

fn follow(api: Api, player: u64) -> Result<u64, Status> {
    let plan = abi::TaskPlan {
        kind: abi::TASK_PLAYER,
        uuid: api.player(player)?.uuid,
        delay: 1,
        period: 20,
        ..Default::default()
    };
    api.schedule(plan, 42)
}
```

首次至少延迟一刻。`period = 0` 只执行一次，其他值从本次回调所在的刻开始排下一次。
每次按目标重新找归属，目标退役后停止重复。`cancel_task(id)` 允许从任务内部调用，只阻止后续执行；
过期、已取消或其他插件的编号不会取消任何任务。取消不触发退役通知。
新式任务每个原生插件上限 4096 项。为防止反复提交和取消撑大延迟队列，已取消的排队项到期出队时才归还原生名额。
组件还受每 guest 4096 个等待任务和共享原生宿主总额度限制。

### 原子改动多格物品

`item_matches(a, b, ignore_count)` 比较同次回调内的完整副本，检查组件、移除标记和收纳袋当前选择，最后一个参数只决定是否比较数量。
`commit_slots(target, edits)` 只支持**一名玩家的普通背包 0–35**或**一个普通箱子、木桶方块的 0–26**。
双箱按单侧处理。不解包战利品，不改特殊机器。每项给出槽位、预期原值和替换值，空格用 `None`（C 端句柄 0）。
重复槽、越界、失效副本和非法堆叠被拒绝。所有前值必须精确匹配，成功返回 `None`（C 端 −1），冲突返回首个冲突槽且零写入。

```rust
use bamboo_plugin::{Api, DataTarget, SlotEdit, Status};

fn move_to_empty_slot(api: Api, player: u64) -> Result<Option<i32>, Status> {
    let bag = DataTarget::player(player);
    let source = api.copy_slot(bag, 0)?;
    api.commit_slots(bag, &[
        SlotEdit { slot: 0, expected: Some(source), replacement: None },
        SlotEdit { slot: 1, expected: None, replacement: Some(source) },
    ])
}
```

读取后需要编辑数量时，另取副本作为新值，保留原副本做比较。以上保证只覆盖一个目标。跨背包、余额或数据库的结算仍要由插件处理幂等和补偿。

### WASM 组件额外入口

`food`、`experience`、`entity_by_uuid`、`entity_subject_of`、`biome`、`heightmap`、`persistent_keys` 和
`has_permission` 复用原生宿主的归属和权限检查。只列出当前 guest 自己的相对持久键。
每个组件回调的空间批量查询和权限查询共用 64 次额度。组件任务只接受自己的令牌。
物品归档字节的直接导入导出仍限原生插件。

[完整提案](plugin-api-1.3-proposal.md)中的全服分页、非玩家范围检索、岛拆合事件、带代际的快照和虚拟菜单仍在设计中。
