# 插件能做什么，还缺什么

这里区分三件事：已有的成品插件、可以直接用 SDK 写的功能，以及必须先扩展服务端的功能。
Spigot 项目仅作为功能参考，不能把 Bukkit 插件 JAR 直接放入 Bamboo。

## 服主常用能力

| 用途与参考 | 目前能用 | 下一步 |
|---|---|---|
| 菜单：[DeluxeMenus](https://www.spigotmc.org/resources/deluxemenus.11734/) | [Menus](../plugins/bamboo-menus/README.md) 支持只读箱子、物品按钮、左右键、原版对话框、跳页和权限 | 交易与可存取物品的窗口是不同能力，不应让展示物品直接进入背包 |
| 玩家命令：[EssentialsX](https://www.spigotmc.org/resources/essentialsx.9089/) | [Essentials](../plugins/bamboo-essentials/README.md) 支持家、返回、玩家传送；[Welcome](../plugins/bamboo-welcome/README.md) 支持入服提示和服规 | 出生点、公共传送点、冷却与跨服主配置 |
| 权限：[LuckPerms](https://www.spigotmc.org/resources/luckperms.28140/) | 可以声明权限节点、查询权限并注册一个全服权限提供者 | 优先写权限组插件：UUID 成员、继承环检查、显式拒绝、持久化，查询时只读快照 |
| 变量：[PlaceholderAPI](https://www.spigotmc.org/resources/placeholderapi.6245/) | Menus 和 Welcome 可在各自文本中替换玩家名 | 先共享展示变量，再开放有命名空间、长度限制和只读上下文的跨插件变量；变量不拼接进可执行命令 |
| 经济服务：[Vault](https://www.spigotmc.org/resources/vault.34315/) | 原生和 WASM 支持[持久化货币、余额、转账、请求号去重](plugin-api-1.3.md#经济账本)。原生插件还能准许别的插件直接收付款、看富豪榜，用 `Currency` 自动发请求号；组件插件可通过服务信箱请求支付 | 还需由商店记录订单、补发和退款。账本提交与背包写入分别执行。 |
| 自定义怪物：[MythicMobs](https://www.spigotmc.org/resources/⚔-mythicmobs-free-version-►the-1-custom-mob-creator◄.5702/) | 原生和 WASM 均可调属性、装备掉率、选敌、[导航和目标优先级](plugin-api-1.3.md#导航与行为)，原生与 WASM 均能否决选敌和监听受伤 | 插件管理巡逻与技能逻辑，暂不替换 Brain 记忆树。 |

## 其他插件怎样复用虚拟窗口

宿主负责窗口归属、物品副本、版本校验、客户端同步和关闭。菜单文件、图标、页面、权限与动作均由插件决定。
在加载时订阅 `InventoryClick`。在玩家命令或本岛任务中创建窗口，例如：

```rust
let mut slots = vec![None; 27];
let book = api.new_item(api.registry_id(abi::REGISTRY_ITEM, "minecraft:book")?, 1)?;
book.set_custom_name(api, r#"{"text":"帮助","italic":false}"#)?;
slots[13] = Some(book);
api.open_chest(player, "指南", &slots, 42)?;
```

在 `on_event` 中匹配本插件窗口。普通容器和其他插件的窗口必须跳过：

```rust
if let EventData::InventoryClick(c) = event.data
    && api.chest_user(event.player, c.container) == Ok(42)
    && c.slot == 13 && c.button == 0
{
    api.finish_chest(event.player, c.container, "/help")?;
}
```

只有点击非空展示格的普通左右键会触发事件。没有调用 `finish_chest` 时窗口保持打开，客户端的光标与槽位预测会被纠正。
事件取消只会阻止待处理的关闭和命令，不能撤销监听器已经执行的其他副作用。不要在点击监听中直接扣款或发放奖励。
参考[完整实现](../plugins/bamboo-menus/src/lib.rs)。

## 让一只僵尸和同类表现不同

1. 监听 `EntitySpawn`，按注册名解析出的种类和生成原因挑出要管理的实体。在只有事件快照的回调中保存 UUID，调用 `run_on_entity` 延迟一刻，在持有实体的岛上操作。不要保存事件的借用数据。
2. 在实体任务中操作装备、开关原版 AI。装备复制句柄只在该次回调内有效。要让它继续寻路但不攻击某个玩家，保留 AI，仅在 `TargetChange` 中比较主体和拟定目标，按需取消；目标为零表示清空。
3. 用 `EntityHurt`、`EntityDeath`、`EntityDropItem` 处理伤害、死亡与掉落，按每个事件的取消规则操作。移除或任务退役时清理插件状态。跨重启识别个体应使用 UUID 或持久键。

原生 Rust 操作片段，`entity` 是实体任务给出的当前句柄：

```rust
let head = abi::DataTarget::entity(entity);
let helmet = api.new_item(api.registry_id(abi::REGISTRY_ITEM, "minecraft:iron_helmet")?, 1)?;
api.write_slot(head, 103, helmet)?;
api.set_entity_ai(entity, false)?;
// 需要恢复原版 AI 时，在该生物所属岛调用 api.set_entity_ai(entity, true)?。
```

[可运行的双僵尸测试](../crates/bamboo-plugin-test/tests/mob_hooks.rs)使用生存模式玩家。它验证一只僵尸的开关不影响另一只，头盔在后续回调仍能读回，恢复 AI 后选敌事件既有被拒绝也有通过的情况。运行 `cargo test --locked -p bamboo-plugin-test --test mob_hooks`。

原生插件也可以在持岛时主动指定玩家或其他生物。下面假设 `entity` 是一只僵尸，`player` 是当前岛上的生存玩家。按 UUID 解析目标时，插件可区分暂时不归本岛、目标消失和其他插件否决。

```rust
let target_uuid = api.player(player)?.uuid;
api.set_entity_target(entity, target_uuid)?;
if let Some(target) = api.entity_target(entity)? {
    if target.kind == abi::ATTACK_TARGET_PLAYER && target.entity == player {
        api.clear_entity_target(entity)?;
    }
}
```

[两个插件的选敌测试](../crates/bamboo-plugin-test/tests/mob_hooks/targets.rs)让一只僵尸攻击牛，对照僵尸仍然攻击玩家。各自的受害者都要实际掉血。清空只影响当前选择，保持目标的策略由测试插件在事件中实现。脑记忆和导航的边界见[接口约定](plugin-api-1.3.md#生物的攻击目标)。

不要默认每刻回调所有实体。优先用现有事件，少量需要持续行为的个体可用跟随 UUID 的定时任务；扩展目标选择或导航时，应验证零订阅开销、实体跨岛、目标退役和多人可见结果。
