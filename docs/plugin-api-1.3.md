# 插件 API 1.3

1.3 随 0.1.0-beta.2 发布，契约已经冻结。之后加的见[速查表](plugin-reference.md)里标着「1.4」的几节。

[按用途查接口和调用示例](plugin-reference.md) · [在线搜索接口](https://wjz-p.github.io/Bamboo/docs/plugin-reference.html)

1.3 里原生和 WASM 共用 224 个宿主入口和 205 个事件。所有操作都受调用阶段、目标归属和对应资源的权限检查。
64 位 `BambooHostTable` 共 224 个函数指针，大小 1,800 字节。旧的 1.0–1.2 表前缀和事件编号保持不变。
[导航](#导航与行为)、[世界控制](#世界与观察者)、[服务](#跨插件服务协议)和[经济系统](#经济账本)同时支持两套 SDK。可直接切换到[组件调用示例](https://wjz-p.github.io/Bamboo/docs/plugin-reference.html?sdk=wasm)。
用这份 SDK 构建的插件需要同步更新服务端，旧的 1.3 开发构建表长不足。见[菜单与生物示例](plugin-ecosystem.md)。
用 1.3 SDK 编译的插件需要 1.3 或更新的宿主。原生清单仍填 `abi = 1`，组件清单填 `abi = "1.3"`。

- [C 头文件](../crates/mc-bamboo-plugin-abi/include/bamboo_plugin.h) · [Rust API](../crates/bamboo-plugin/src/context.rs) · [物品操作](../crates/bamboo-plugin/src/persistent.rs)
- [WIT 1.3.0](../plugins/wasm-host/wit/1.3.0/plugin.wit)（已发布，不再改；现在的是 [1.4.0](../plugins/wasm-host/wit/1.4.0/plugin.wit)） · [组件 SDK](../plugins/wasm-host/sdk/src/api.rs) · [可运行的组件示例](../plugins/wasm-host/examples/fixtures/inspect.rs)

### 回调与空间

| 接口 | 结果和边界 |
|---|---|
| `context_kind()` | 当前回调借用的资源类型。主控 1，本岛 2，世界 3，单玩家 4，单实体 5，方块事件 6，放置 7。可以用原生 `abi::CONTEXT_*`、组件 `scope::*`。每个回调重新查询。 |
| `owns_chunk(dim, x, z)` | 本岛或世界回调可用。以**区块坐标**检查区块是否已加载且归当前回调持有，不会新增加载票。实际操作仍会检查归属。 |
| `players_in(area)` | 返回选区内玩家句柄，按编号升序。临时借入的其他岛玩家按原始归属过滤。整片区域必须持有，缺列返回 `NOT_OWNED`。利用玩家网格找候选，检查上限 4096，结果上限 256，超出时返回 `REFUSED`。 |
| `snapshot_blocks(area)` | 本岛或世界回调一次复制至多 32768 格（八个区块段）、16 个区块。依次遍历 y、z、x，x 变化最快。无法读取的格子是 `None`，C 端是 `UINT64_MAX`，空气仍是有效状态。 |

`Area` 指单维度的整数方块坐标盒，下界包含，上界不包含，最多覆盖 16 个区块列。水平坐标限 ±30,000,000，y 为 −2048 到 2047。
例如 `min=(-1, 64, 0)`、`max=(1, 65, 1)` 包含两格，跨过两个区块。
C 端批量读取时传入输出数组、元素容量和非空的计数指针。容量不足会写回所需总数并返回 `TOO_OLD`，不写半份结果。
复制的状态可带出回调，后续执行修改前需要重查，快照不含区块交付代、岛代或原生指针。

### 范围查询与射线

这两个接口只在调用时读取数据，不加载区块，也不向其他岛请求数据。请在持有目标区域的岛回调或独占世界任务中使用。只有事件快照时可先用 `run_on_entity` 或 `run_at` 调度。需要跨刻跟随的实体请保存 UUID。

| 调用 | 结果 |
|---|---|
| `api.entities_in(area, None)?` | 复制非玩家实体的 `EntitySubject`，包含运行时句柄、UUID、实体类型和位置。按句柄升序。同一实体只返回一次。玩家另用 `players_in`。 |
| `api.entities_in(area, Some(type_id))?` | 只匹配指定注册编号。用 `registry_id(abi::REGISTRY_ENTITY_TYPE, "minecraft:zombie")` 解析。负数、无效编号或玩家编号返回 `INVALID`。 |
| `api.raycast_entity(from, to, exclude)?` | 返回第一个没有被方块挡住的玩家或非玩家实体。命中时读取 `hit.subject`、交点 `hit.point` 和以格为单位的 `hit.distance`。未命中时返回 `None`。传入发起者句柄可跳过自己，0 表示不排除。 |

范围按实体位置判断，三个轴都包含最小值、排除最大值。所有覆盖的区块列都必须已加载且归当前回调持有，最多 16 列。先按区块索引检查至多 4,096 个候选，再按位置和类型筛选，最多返回 256 条。任一上限被超过都返回 `REFUSED`，调用方可以拆小选区，不会拿到截断结果。C 端用 `BAMBOO_ENTITY_TYPE_ANY` 表示全部类型，`capacity` 按记录条数算。缓冲区不足时返回 `TOO_OLD` 并写回需要的条数。

射线沿同一维度内的有限线段检测，最长 64 格。异维度、零长度或非法坐标返回 `INVALID`。沿途经过的区块即使在墙后也必须已加载且归当前回调持有，否则返回 `NOT_OWNED`。超过长度限制或 4,096 个候选预算返回 `REFUSED`。预算包括经过的空间索引段中的行和附近玩家，跨段实体可能占用多个候选。起点已在碰撞箱内的实体和仅触及终点的实体不计入射命中。方块使用实际碰撞形状，忽略流体，等距时优先方块，实体间优先较小句柄。C 端未命中时 `subject.entity` 为零。命中是几何判断，能否攻击仍由选敌接口另行检查。

```rust
// area、from、to 和 entity 由本次回调提供。
let zombie = api.registry_id(abi::REGISTRY_ENTITY_TYPE, "minecraft:zombie")?;
let nearby = api.entities_in(area, Some(zombie))?;
if let Some(hit) = api.raycast_entity(from, to, entity)?
    && nearby.iter().any(|s| s.entity == hit.subject.entity)
{
    let target = api.entity_target(hit.subject.entity)?;
    // 由插件决定是否需要更换目标。
}
```

### 生物的攻击目标

原生和 WASM 插件均可调用以下三个入口，用目标选择器的生物都行：僵尸类、骷髅类、蜘蛛、苦力怕、末影人、灾厄村民、恶魂、狼、铁傀儡等。由大脑驱动的（村民、猪灵、疣猪兽、监守者、旋风人、悦灵一类）目标记在脑记忆里，和末影龙、不打人的动物一样返回 `UNAVAILABLE`。下面以僵尸为例。第一个参数是本次回调中僵尸的运行时句柄。跨刻请保存僵尸的 UUID，用 `run_on_entity` 跟随它，任务退役时清理插件状态。读取和变更都要求持有主体所在的岛。目标必须在主体所在维度且同属当前回调。宿主不会为此加载区块、借用远端实体或等待另一个岛。

| 原生 Rust 调用 | 结果 |
|---|---|
| `api.entity_target(zombie)?` | 返回 `Option<abi::AttackTarget>`。有目标时，`kind` 为 `ATTACK_TARGET_PLAYER` 或 `ATTACK_TARGET_MOB`，`entity` 是对应句柄，`uuid` 是持久身份。C 调用方检查 `BAMBOO_ATTACK_TARGET_NONE` 和零句柄。 |
| `api.set_entity_target(zombie, target_uuid)?` | 在执行时重新解析目标 UUID。玩家用 `api.player(player)?.uuid`，非玩家生物用 `api.entity_subject(mob)?.uuid`。不传网络 ID。 |
| `api.clear_entity_target(zombie)?` | 请求清除当前目标。无需传入特殊 UUID。原版 AI 下次仍可选敌。 |

目标变更前同步分发事件 45 `TargetChange`。监听器从 `subject.entity` 识别僵尸，`previous` 和 `proposed` 是句柄，零表示空。取消后原目标不变。重复指定同一个有效目标、重复清空已空字段均成功且不再触发事件。事件回调只有主体快照，不能嵌套读写攻击目标。WASM 也可监听和否决同一事件，并使用 `api::entity_target`、`api::set_entity_target`、`api::clear_entity_target`。

读操作不改变 AI。目标已死、离线、不再可见或失去可攻击资格时返回 `None`。如果原版 AI 仍保留失效的原句柄，显式清空仍会对这个旧值发出一次可取消的变更。指定目标不修改 NoAI，不保证有路可走，也不锁定后续选择。需要持续保护某个目标时，由插件在事件中实施规则。

| 状态 | 处理方式 |
|---|---|
| `NOT_OWNED` | 回调没有主体的归属权或无法定位其句柄，或目标 UUID 仍在其他岛、维度或移交中。等下次持有时再查。 |
| `NOT_FOUND` | 主体已死亡，或请求的目标 UUID 已失效、离线或死亡。停止使用该目标。 |
| `UNAVAILABLE` | 主体用脑记忆存目标，或者是末影龙、不打人的生物，或回调只有受限视图。 |
| `INVALID` | 不能攻击自己、队友、非活体、无敌生物、盔甲架、假人、创造或旁观玩家。和平难度也不能指定玩家。 |
| `REFUSED` | 监听器否决了此次变更。读取现有目标再决定下一步。 |

[可运行的双僵尸示例](../crates/bamboo-plugin-test/tests/mob_hooks/targets.rs) · [事件与回调权限](plugin-api.md#并行实体事件回调中的宿主权限)

### 属性与战斗

原生和 WASM 插件都可以使用。[34 个接口逐项速查](plugin-reference.md#属性装备与战斗)包含参数、返回值和数值边界。[可运行示例](../crates/bamboo-plugin-test/tests/combat.rs)在两个独立插件中演示装备、加成叠加和伤害结算。

#### 给精英怪增加 12 点生命上限

在持有目标的岛回调中调用。重复执行会更新同一条加成。提升上限不会自动恢复当前生命。

```rust
use bamboo_plugin::{abi, Api, Status};

fn equip_elite(api: Api, mob: u64) -> Result<(), Status> {
    let target = abi::DataTarget::entity(mob);
    let hp = api.registry_id(abi::REGISTRY_ATTRIBUTE, "minecraft:max_health")?;
    let bonus = abi::AttributeModifier { operation: abi::MODIFIER_ADD, amount: 12.0 };
    api.set_attribute_modifier(target, hp, "elite", bonus)?;
    let helmet = api.registry_id(abi::REGISTRY_ITEM, "minecraft:iron_helmet")?;
    api.write_slot(target, abi::EQUIP_HEAD, api.new_item(helmet, 1)?)?;
    api.set_equipment_drop_chance(mob, abi::EQUIP_HEAD, 0.25)?;
    api.set_mob_flag(mob, abi::MOB_GLOWING, true)
}
```

- 玩家使用 `abi::DataTarget::player(player)`。基础值会存盘，`reset_attribute_base` 采用目标类型的默认值。临时修饰符跨刻生效，在离线或区块卸载后需要重新应用。插件 panic 停用时，岛在刻末清理其加成。
- 键为 1–64 字节，只允许小写英文字母、数字和 `._-/`。每个插件在每个目标的单项属性上最多 32 条。保留 `bamboo_plugin:` 命名空间给宿主生成标识。移除单条可用 `api.remove_attribute_modifier(target, hp, "elite")?`。
- 金额为绝对值不超过 1,000,000 的有限数。先累加 `MODIFIER_ADD`，再按加法后的基数计算 `MODIFIER_MULTIPLY_BASE`，最后逐条乘以 `1 + amount`（`MODIFIER_MULTIPLY_TOTAL`），结果限制在属性范围内。
- 装备槽为主手 98、副手 99、脚 100、腿 101、胸 102、头 103、身体 105、鞍 106。掉率和行为开关只支持活着的普通生物，盔甲架和假人除外。行为位为 `MOB_PERSISTENT`、`MOB_CAN_PICK_UP_LOOT`、`MOB_SILENT`、`MOB_NO_GRAVITY`、`MOB_INVULNERABLE`、`MOB_GLOWING`。
- 已死亡目标返回 `REFUSED`，目标不归当前岛返回 `NOT_OWNED`，错误种类或越界参数返回 `INVALID`。只读快照回调中无法借用活体，需按 UUID 调度到所属岛。多次调用分别提交。

#### 在结算前减半火焰伤害

在 `on_load` 中为 `PLAYER_HURT` 和 `ENTITY_HURT` 注册普通监听器。在这两个事件的 `on_event` 分支中调用下面的函数。

```rust
use bamboo_plugin::{abi, Api, Status};

fn reduce_burning(api: Api) -> Result<(), Status> {
    let source = api.damage_source()?;
    let fire = api.registry_id(abi::REGISTRY_DAMAGE_TYPE, "minecraft:on_fire")?;
    if source.editable != 0 && source.damage_type == fire {
        api.set_event_damage(api.event_damage()? * 0.5)?;
    }
    Ok(())
}
```

事件的 `amount` 和 `damage_source()?.original` 始终保留原始量。攻击者为 `attacker`，直接命中者为 `direct`，例如射手和箭。缺失时句柄为 0。`attacker_is_player` 区分玩家与其他实体，为 1 时 `attacker_uuid` 一定有；没有攻击者时它是零。点了 TNT 就下线的玩家，炸的时候 `attacker` 句柄已经失效，UUID 还是他的。

`event_damage` 返回本监听器暂存的值或前序监听器最后提交的值。只有普通监听器成功返回时提交，失败和 `MONITOR` 写入会丢弃。最终取消或将非零伤害改到 0 会拒绝这次命中。对可编辑的命中，修改在难度、格挡、护甲和吸收结算前生效。绕过无敌的来源和非生物受伤路径只能查询，尝试修改返回 `REFUSED`。在受伤事件之外调用这三个入口返回 `UNAVAILABLE`。观察最终血量请订阅[状态变化通知](plugin-api.md#状态变化通知)。

### 导航与行为

两套 SDK 都可以给一只生物指定目的地，也可以按固定间隔让自己的 Rust 代码选择目标。下面的巡逻插件把当前位置记为家，每五刻查看一次状态。第一次先走向岗哨，到达后返航。完整的绕墙测试见 [navigation.rs](../crates/bamboo-plugin-test/tests/navigation.rs)。

```rust
use bamboo_plugin::{abi, Api, Status};

fn patrol(api: Api, mob: u64, outpost: abi::Location) -> Result<(), Status> {
    let here = api.entity_subject(mob)?.location;
    api.set_home(mob, here)?;
    api.add_goal(mob, 2, 5, 42)?;
    api.navigate_to(mob, outpost, 1.1, 0, 220)?;
    Ok(())
}
```

在插件的 `on_task` 中按 `user` 分流。目标回调收到的第一个参数是生物句柄。下面在返航前移除巡逻目标，避免到家后再次规划。

```rust
fn on_task(&self, mob: u64, user: u64) -> Result<(), Status> {
    if user != 42 { return Ok(()); }
    let route = self.api.navigation(mob)?;
    match route.state {
        abi::NAV_ARRIVED => {
            self.api.remove_goal(mob, user)?;
            self.api.return_home(mob, 1.0, 1, 220)?;
        }
        abi::NAV_STUCK | abi::NAV_TIMEOUT | abi::NAV_STOPPED => {
            self.api.remove_goal(mob, user)?;
        }
        _ => {}
    }
    Ok(())
}
```

**目标调度**

- 同一生物最多 16 个插件目标。一个插件在该生物上的 `user` 值必须唯一。间隔为 1–1,200 刻，首次调用最早在下一刻发生。目标与可取消任务共用每个插件 4,096 个定时器的预算。移除后旧定时器到期时回收，不会误触发同号的新目标。
- 所有启用的插件目标先按优先级数字升序，再按插件装载顺序、`user` 升序选出一个。胜出者按自己的间隔进入 `on_task`，落选者不执行。调整优先级、停用或删除目标会重新选举。失去控制权时，绑定该目标的路线停止。原版 NoAI 关闭决策时，目标回调也会跳过。
- 调度按实体 UUID 重新查找所在岛。返航点、目标、路线都是临时状态，生物卸载或服务器重启后需重建。宿主会在插件失败停用后清理它的控制状态。目标回调没有单独的 `on_retired` 通知。
- 登记目标本身不会停掉原版 AI。插件路线运行或暂停时，移动控制器接收插件指令，原版目标选择和导航暂让。停止或完成后原版行为恢复，生物可能自行移动。插件可以在回调中组合选敌、朝向、跳跃、寻路和世界查询。这里提供的是定时决策与移动控制，未开放原版 Brain 记忆树替换。

**路线与预算**

使用持有生物的岛回调或独占世界任务。只读主体快照不能发起规划。目标为脚下位置，按方块规划，地面生物沿用原版地表修正。适用于启用 AI 的普通目标型生物。骑乘者、使用 Brain 的生物、凋灵和末影龙不接受插件路径，盔甲架和假人也不支持。可在路径开始前检查 `can_navigate_to`，若只执行一次移动，直接调用 `navigate_to` 可省一次搜索。

| 项目 | 行为 |
|---|---|
| 预算 | 每岛每游戏刻最多 16 次规划，预检和返航共享预算。每次最多访问 1,024 个节点，目的地直线距离至多 64 格。实际可达距离还受生物跟随范围、尺寸、地面和避障能力限制。 |
| 参数 | `speed` 为 0.05–4 的倍率。允许抵达距离 `reach` 为 0–8 格。超时 `timeout` 为 1–12,000 个生物 AI 更新刻。暂停不消耗剩余刻数。 |
| 查询 | `navigation` 返回自己的状态及节点进度。无路线为 `NAV_IDLE`。运行和暂停为 `NAV_MOVING`、`NAV_PAUSED`。终态为到达、受阻、停止或超时。用 `navigation_node` 查询零起始的节点，当前位置以 `entity_subject` 为准。 |
| 失败 | 找不到完整路径时，预检返回 false，移动返回 `NOT_FOUND`。越过已交付区块或目标不归当前岛时可能返回 `NOT_OWNED`。预算用完或另一插件持有移动控制权时返回 `REFUSED`。原来的路线保留。不要在同一刻内循环重试。 |

### 世界与观察者

[世界控制接口](plugin-reference.md#世界时钟天气与边界)读当前岛发布的维度快照。可在该维度的岛回调或独占世界任务中使用。写操作进入主控队列，通过既有时钟、天气、边界同步路径通知玩家。提交成功表示主控已排队，读取结果请安排在后续刻。

```rust
api.set_clock_paused(dim, true)?;
api.set_world_time(dim, 6000)?;
api.set_weather(dim, abi::WEATHER_CLEAR, 12000)?;
api.set_border_center(dim, 0.0, 0.0)?;
api.set_border_size(dim, 256.0, 200)?;
```

时间使用维度默认时钟。没有默认时钟时返回 `UNAVAILABLE`。时钟范围为 0 到 `i64::MAX / 2`，加减操作在此范围内截断。暂停时钟不会暂停调度。天气只在主世界可用，持续时间为正整数刻。边界直径 1–59,999,968 格，过渡刻数非负。越界伤害为 0–1,000,000，安全缓冲为 0–29,999,984 格，警告距离和秒数均非负。禁止非有限数。

[可见性接口](plugin-reference.md#逐玩家可见性)需要持有观察者和目标，不能隐藏自己。下例让一名观察者看不到另一名玩家，其他玩家的追踪列表不受影响。

```rust
let target = abi::DataTarget::player(other);
api.hide_from(viewer, target)?;
assert!(api.is_hidden_by_me(viewer, target)?);
api.show_to(viewer, target)?;
```

用 `abi::DataTarget::entity(mob)` 处理非玩家实体。每个插件对每名观察者最多保留 1,024 个目标 UUID，观察者离线后规则清除。任一插件仍要求隐藏时目标保持隐藏。最终显示还受距离、区块和旁观限制。变化会在下一次追踪同步发出移除或生成包，双方都不需要移动。仅控制世界里的实体显示，Tab、聊天、碰撞、交互权限和服务端选敌另行处理。

### 跨插件服务协议

服务在当前宿主实例中共享。插件可在 `on_enable` 登记，在命令、事件或定时任务中提交和处理请求。信箱不会在调用方栈上执行另一个插件；想当场拿到答复，用后面的[直接调用](#直接调用另一个插件)。请求号由宿主生成，服务提供者通过 `service_sender` 确认调用方插件 ID，仍需自行做业务授权。

```rust
// 提供者启动时注册。
api.register_service("bank.payment", 2)?;

// 调用方提交请求，记下编号，稍后再读取。
let request = api.service_request("bank.payment", 2, "order-914", 100)?;

// 提供者在周期任务中领取。空队列是正常情况。
if let Ok(id) = api.service_next("bank.payment") {
    let sender = api.service_sender(id)?;
    let order = api.service_payload(id)?;
    let reply = if sender == "shop" && order == "order-914" { "accepted" } else { "denied" };
    api.service_reply(id, reply)?;
}

// 调用方在后续刻查询。成功读取后释放。
match api.service_response(request) {
    Ok(reply) => { api.service_cancel(request)?; /* 使用 reply */ }
    Err(abi::Status::UNAVAILABLE) => {} // 下次再查
    Err(abi::Status::NOT_FOUND) => {}   // 到期、注销或插件已停用
    Err(other) => return Err(other),
}
```

- 服务和货币名由 1–64 个 ASCII 字节组成，以小写字母开头，后续可含小写字母、数字、点、下划线和短横线。每插件最多发布 32 个服务，版本必须大于零，调用版本不匹配返回 `TOO_OLD`。
- 单条请求和答复各限 4,096 个 UTF-8 字节。每个调用方最多保留 256 条，全服最多 4,096 条。等待、处理中、已答复但未释放的请求都占用名额。有效期 1–12,000 游戏刻，到期后下次访问时清理。
- 同一服务按请求号领取，每条只能领取一次、答复一次。仅提供者可读请求与调用者身份。仅调用方可读答复、撤销和释放。撤销不能回滚对方已经执行的交易。服务注销、停用或宿主重启后不保留信箱。

#### 直接调用另一个插件

1.4 起，提供者用 `provide_call` 发布服务，别的插件用 `call_service` 调一次就当场拿到答复。

```rust
// 提供者：on_load 里或以后发布。每次被调进这里，caller 是对方的插件 ID，由宿主确定。
registrar.api().provide_call("shop.price", 1, 0)?;

fn on_service_call(&self, caller: &str, request: &str, _user: u64) -> Result<String, Status> {
    let price = self.price_of(request).ok_or(Status::NOT_FOUND)?;
    Ok(price.to_string())
}

// 调用方：
match api.call_service("shop.price", 1, "minecraft:diamond") {
    Ok(price) => { /* 使用 price */ }
    Err(abi::Status::NOT_FOUND) => {} // 没人提供，或者对方已停用；也可能是对方自己答的
    Err(other) => return Err(other),
}
```

- 对方在你的线程上、借着你手里的岛执行，动的是同一座岛。对方自己的东西在别的岛上时，它得到 `NOT_OWNED`，和平常一样。后台任务和网络回调里也能调，这时两边都碰不到世界。
- 好几座岛会同时进同一个服务，宿主不加锁。**调用期间不要拿着自己的锁**：对方可能再调回来，或者另一座岛正拿着对方的锁等你的，那样谁都走不下去。先把要用的数据取出来、放开锁，再调。
- 调用计入八层回调上限，互相调个没完时，最里面那次得到 `REFUSED`，外面各层照常返回。
- 对方返回错误，你得到同一个错误码，只算这一次没做成。对方 panic 时你得到 `UNAVAILABLE`，对方停用，你不受影响。对方正忙返回 `BUSY`，过一会儿再试。「不卖」「权限不够」这类正常的否定写进答复，不要用错误码，错误会记进日志和错误计数。
- 对方还没启用完是 `UNAVAILABLE`，版本对不上是 `TOO_OLD`。清单里写了依赖，对方就一定先装、先启用、后停用，自己的 `on_enable` 和 `on_disable` 里也调得到。
- 请求和答复各限 262,144 个 UTF-8 字节。每插件最多发布 32 个，名字规则和信箱一样。一个名字同时只归一个插件，两种服务合着算；对方停用后可以接过来。自己再发布一次就换成新的，`unregister_service` 撤掉。
- C 插件缓冲不够长时得到 `TOO_SMALL` 和需要的长度，换大的用同样的参数再调一次就取走，不会把对方再跑一遍。没取走的留到这次回调结束，最多 64 份。

### 经济账本

两套 SDK 均可通过 `open_currency` 管理一份持久化账本。首个打开名称的插件是本次运行的提供者。所有插件可读；写入和按请求号查交易限提供者和它用 `share_currency` 准许的插件。部署时给每种货币固定一个提供者，避免换成另一个插件目录而打开新账本。每个宿主同时最多打开 64 种货币。

Rust 插件用 `Currency` 最省事，它自己发请求号，付不成时说得出为什么：

```rust
use bamboo_plugin::{Currency, PayError};

// 提供者在 on_enable 里开，存进插件。准许别的插件记账也在这里，每次启动都要给。
let coins = Currency::open(api, "coins", 2)?;
coins.share_with("shop")?; // "*" 是全部插件

// 别的插件在 on_enable 里找到它。清单里写上依赖，保证提供者先启用。
let coins = Currency::find(api, "coins")?;
match coins.parse("12.5") {
    Ok(price) => match coins.transfer(buyer, seller, price) {
        Ok(_) => { /* 发货 */ }
        Err(PayError::Insufficient { balance }) => { /* 只有 coins.format(balance) */ }
        Err(PayError::Down) => { /* 账本停了，看服务端日志 */ }
        Err(other) => return Err(other.into()),
    },
    Err(why) => { /* 告诉玩家 why：不是数字、小数太多、太大 */ }
}
for row in coins.top(0, 10)? { /* 富豪榜 */ }
```

直接用 `Api` 时自己给请求号：

```rust
api.open_currency("coins", 2)?;
let first = api.deposit("coins", alice, 500, 101)?;
let paid = api.transfer("coins", alice, bob, 120, 102)?;
assert_eq!(api.transfer("coins", alice, bob, 120, 102)?, paid);
assert_eq!(api.transaction_id("coins", 101)?, first);
```

- 玩家按非零 UUID 记账，离线也可操作。精度为 0–9。金额用正整数 `i64` 表示，精度 2 时 500 表示 5.00。余额和总额不能溢出，转账不可转给自己。未开户余额为零。账户版本为最近一次交易序号。
- 每笔写操作都需要非零的业务请求号。重试同一操作、金额与双方 UUID 时返回原交易序号，不再动钱。重复编号但参数不同会被拒绝。余额不足不记账，也不占用请求号。各插件的请求号互不相干。
- **请求号记 30 天，而且只保证最近 1,048,576 笔**，两条满足一条就可能忘掉。忘掉以后同一个号会当成新的一笔。要隔更久还可能重来的订单，自己记下已经付过。从旧版本升级来的请求号从升级那天算起。
- 记账、读余额、看排行只动内存，岛和主控不等磁盘，任何回调和后台任务里都能用，也不会因为别的岛在用而失败。
- 账由后台线程成批写进磁盘，大约 50 毫秒一批，关服前写完。断电最多丢最后那一小段，丢的总是最后几笔，不会只扣不加。必须先落盘再做别的事（比如充值回执），在 `run_async` 任务里调 `sync_currency`，或 `Currency::sync`；别处得到 `NO_CONTEXT`。
- 磁盘写不进去时停止记账，写操作返回 `UNAVAILABLE`，读还照常，日志里有一条错误。服务端每 5 秒重试，腾出空间后自动接着记，之前的一笔不少。到关服还写不进去，日志会写明少了从第几笔到第几笔。
- 扣款和背包发货是两个操作，世界存档也比账本晚，商店仍需保存订单并处理补发或退款。

账本文件在插件数据目录下的 `ledger/<插件 ID>/<货币名>.jsonl`。余额和请求号在同一个文件里，恢复它就一起回到那时候。

- **世界备份不含账本**（插件数据都不含）。只恢复世界，背包回到从前而余额还是现在的，买过的东西和花掉的钱就对不上；要一起备份、一起恢复。
- 复制和恢复都先正常停服。恢复时放回 `<货币名>.jsonl` 就够了，旁边的 `.old`、`.torn` 留着不碍事，也不会被覆盖。
- 恢复以后，那之后付过的请求号也不认得了，同一单再来会再付一次，和余额是一致的。

旁边可能还有：

| 文件 | 是什么 |
|---|---|
| `<货币名>.jsonl.<序号>.old` | 换下来的旧账本。旧流水超过十万笔、也超过还要记的那些时，会换成余额快照加最近的流水；从旧格式升级时也留一份。同一序号有过不同的账时，后来的加 `-2`、`-3`。不会自动删，确认没问题后可以删掉或挪走 |
| `<货币名>.jsonl.<时间>.torn` | 断电时没写完的尾巴，打开时从账本里截下来的 |
| `<货币名>.jsonl.new` | 换文件换到一半留下的，可以不管 |
| `<货币名>.jsonl.lock` | 防止两个服务端同时用。正开着旧版服务端时也拒绝打开，返回 `REFUSED` |

换出来的文件沿用原账本的读写权限。

旧格式的账本第一次打开就自动升级，旧文件原样留成 `.old`；升级后不能直接换回旧服务端，要先把 `.old` 改回原名，那之后的账就没有了。断电留下的残缺尾巴自动截掉，日志里有提醒。中间坏了、整行丢了、名字或精度对不上都拒绝打开，文件一个字节不动，日志写明是哪个文件的第几行。账本不见了而旁边还有 `.old` 时也拒绝，免得所有人从零开始。

完整双插件例子见 [economy.rs](../crates/bamboo-plugin-test/tests/economy.rs) 和 [services.rs](../crates/bamboo-plugin-test/tests/services.rs)。在仓库或 SDK 根目录运行 `cargo test --locked -p bamboo-plugin-test --test economy --test services`。

### 注册表与方块属性

`registry_id(kind, key)` 接受注册名，不写命名空间就是 `minecraft:`，`registry_key(kind, id)` 反向查询。
原生常量前缀为 `abi::REGISTRY_`，组件使用 `bamboo_wasm::registry`。
物品、方块、实体类型、效果、声音、群系依次为 1–6。属性为 `ATTRIBUTE`（7），伤害类型为 `DAMAGE_TYPE`（8）。方块注册编号与具体方块状态句柄不同。
`in_tag(kind, id, tag)` 在当前世界的标签表查询，例如 `minecraft:logs`，不带井号。
方块、物品这些编在程序里的，`on_load` 里和任何线程上都能查；群系、伤害类型和标签随数据包，没有世界时返回 `UNAVAILABLE`，[哪儿能查什么](plugin-api.md#查名字和编号)另有一张表。
未知编号或键返回 `NOT_FOUND`。重载数据后按名字重新查询。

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
每个组件有独立的定时器名额和最多 4,096 个待派发的组件任务。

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

### WASM 调用约定

`food`、`experience`、`entity_by_uuid`、`entity_subject_of`、`biome`、`heightmap`、`persistent_keys` 和
`has_permission` 复用原生宿主的归属和权限检查。只列出当前 guest 自己的相对持久键。
每个组件回调最多 64 次空间批量查询，权限查询另算，最多 256 次。组件任务只接受自己的令牌。
物品副本用 `item.encode()?` 导出存档 NBT，使用 `api::decode_item(&bytes)?` 在当前回调内重新创建副本。

[完整提案](plugin-api-1.3-proposal.md)中的全服分页、岛拆合事件、带代际的快照仍在设计中。两套 SDK 现均可用 `open_chest` 打开只读虚拟菜单。
