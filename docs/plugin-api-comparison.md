# 插件 API 对照：Bamboo、Spigot 与 Paper 26.3

这里的 Bukkit 基线是 **Spigot 26.3 发布包提供的 Bukkit API**，不是另一个独立版本的 Bukkit。
只统计插件作者能访问的声明。生物导航使用服务端已有的寻路实现，插件通过公开的目的地、速度和路线状态接口控制移动。

## 同一游戏版本的静态盘点

| 项目 | 公开方法签名 | 按声明类型合并同名重载 | 事件 |
|---|---:|---:|---:|
| Bamboo 1.3 原生 Rust SDK | 288 | 288 | 205 条 ABI 事件记录 |
| Spigot API 26.3-R0.1-20261208.093510-12 | 5,998 | 5,441 | 259 个具体事件类 |
| Paper API 26.3.build.277-stable | 9,207 | 8,216 | 418 个具体事件类 |

三个数字不能相加。Paper 已包含 Bukkit。在 Spigot、Paper 两列统计中，仅看 `org.bukkit` 包分别为 5,433 和 5,964 个类型内方法名。
Java 的子类事件可以共用父事件，一条 Bamboo 事件也可能用原因字段涵盖多个场景。事件类数量不保证每条运行路径都触发。

Bamboo 的 **224** 是 `HostTable` 中的函数指针数。原生 Rust SDK 的 288 项则包括 `Api` 的 214 项、`ItemCopy` 的 17 项、`Registrar` 的 12 项、其他类型的 29 项，以及 16 个 trait 方法（含插件回调）。WASM 覆盖同一批 224 个宿主入口和 205 个事件。1.4 又给原生插件加了 125 个入口和 12 个事件，正在分批接上，其中 101 个入口和 8 个事件组件也能用，这份盘点没有重数。两套 SDK 的封装方式不同，WIT 的补全和网络回复辅助导入不重复计数。

例如 Spigot 的 `EntityEquipment` 有 30 个类型内方法名，Bamboo 用物品副本加槽号读写多种装备。两者都能给僵尸戴头盔。Bamboo 的 `set_equipment_drop_chance` 通过槽号设置每件装备的基础掉率。**不能用方法数相除得到覆盖率。**

## 从一个守卫生物看缺口

目标：一只僵尸穿指定装备，守在领地附近；只攻击入侵者，离开范围后返回，死亡时按规则掉落。

| 步骤 | Spigot / Paper 参照 | Bamboo 当前边界 |
|---|---|---|
| 生成、识别、跨刻跟随 | Entity、PersistentDataContainer | 可生成、读 UUID、加标签、写持久键、按 UUID 调度。跨岛后需重新确认归属。 |
| 装备和战利品 | EntityEquipment、EntityDeathEvent | 可读写装备、设置逐槽掉率、观察槽位物品种类和数量的变化。可逐堆拦截掉落，尚不能整体编辑死亡掉落列表。 |
| 选敌 | [Mob](https://jd.papermc.io/paper/26.3/org/bukkit/entity/Mob.html) | 原生和 WASM 插件均可[读、指定、清除生物的攻击目标](plugin-api-1.3.md#生物的攻击目标)。原生和 WASM 都能用 `TargetChange` 否决。脑记忆生物暂不支持主动改换目标。 |
| 感知 | [World](https://jd.papermc.io/paper/26.3/org/bukkit/World.html) | `players_in` 查玩家。两套 SDK 还可用 [`entities_in` 和 `raycast_entity`](plugin-api-1.3.md#范围查询与射线) 读取本岛非玩家快照或未被方块遮挡的首个命中。暂不支持跨岛查询。 |
| 巡逻和返航 | Paper [Pathfinder](https://jd.papermc.io/paper/26.3/com/destroystokyo/paper/entity/Pathfinder.html)、[MobGoals](https://jd.papermc.io/paper/26.3/com/destroystokyo/paper/entity/ai/MobGoals.html) | 原生和 WASM 支持[路径预检、指定目的地、暂停、停止与返航](plugin-api-1.3.md#导航与行为)，按实体挂载带优先级的插件目标。未开放 Brain 记忆树替换。 |
| 属性和伤害 | AttributeInstance、[EntityDamageEvent](https://jd.papermc.io/paper/26.3/org/bukkit/event/entity/EntityDamageEvent.html) | 可读写基础属性、管理本插件的临时修饰符、取消受伤、查询伤害来源并在结算前[调整伤害](plugin-api-1.3.md#属性与战斗)。不提供逐个减伤步骤的覆盖。 |
| 僵尸专有行为 | [Zombie](https://jd.papermc.io/paper/26.3/org/bukkit/entity/Zombie.html) | 暂无破门开关、转化计时与白天燃烧策略的专用读写。 |

已有[两只僵尸的实测](../crates/bamboo-plugin-test/tests/mob_hooks.rs)覆盖开关 AI、头盔读写、错误槽位和选敌取消。
[选敌测试](../crates/bamboo-plugin-test/tests/mob_hooks/targets.rs)还验证了指定的目标实际受到伤害、对照僵尸仍攻击玩家、另一插件的否决、目标失效、跨岛拒绝和任务退役。避障返航仍待实现。

## 按插件交付顺序补能力

以下为建议，不是已发布的接口。具体玩法、价格、配方内容、权限组规则和怪物行为由插件定义。

| 批次 | 服务端应提供的通用能力 | 作为验收的插件与失败场景 |
|---|---|---|
| 1. 感知与目标 | 有范围和数量上限的实体快照、射线检测、读取和请求变更目标、清空目标；区分普通目标与脑记忆 | 守卫选择最近入侵者。友军、目标离线、跨维度、其他插件否决都要有确定结果。 |
| 2. 属性与战斗 | 基础属性、带插件命名空间的临时修饰器、伤害来源与数值编辑、装备变化、掉率 | 精英怪加血加速，卸载后只移除自己的加成；死亡、装备变更和并行伤害不重复结算。 |
| 3. 行为与导航 | 已接入限额寻路、路径状态与优先级调度 | [巡逻测试](../crates/bamboo-plugin-test/tests/navigation.rs)验证绕墙、暂停、返航和目标抢占。 |
| 4. 插件互操作 | 已接入服务注册、版本协商、限时请求与答复、提供者管理的持久化账本 | [商店与银行测试](../crates/bamboo-plugin-test/tests/services.rs)验证越权、重复转账、余额不足和重启恢复。 |
| 5. 玩家与世界 | 已接入逐观察者的实体隐藏、时钟、天气与世界边界 | [追踪包测试](../crates/mc-bamboo-game/src/world/plugin/visibility_tests.rs)验证静止玩家和生物的移除与显示。方块幻象和配方编辑仍待补充。 |

建议跟踪三项指标：可端到端运行的参考插件、插件所需操作中有测试的比例、零订阅与高负载下的每刻耗时。
例如只读菜单已能联动服规，但它不是可交易容器；跨背包与外部经济账本仍需要去重与补偿。
已有的岛归属检查、跟随实体调度、条件式多槽提交和进程内测试工具值得保留。详见[接口速查](plugin-reference.md)和[1.3 原始提案](plugin-api-1.3-proposal.md)。

## 复查方法

下载 [Spigot 26.3 API 发布包](https://hub.spigotmc.org/nexus/content/repositories/snapshots/org/spigotmc/spigot-api/26.3-R0.1-SNAPSHOT/spigot-api-26.3-R0.1-20261208.093510-12.jar) 和 [Paper 26.3 API 发布包](https://repo.papermc.io/repository/maven-public/io/papermc/paper/paper-api/26.3.build.277-stable/paper-api-26.3.build.277-stable.jar)，分别保存为 `target/api-audit/spigot.jar` 和 `target/api-audit/paper.jar`。不要使用服务端启动器或 shaded 包。

在仓库根目录使用 JDK 25 和工作区 Rust 工具链：

```sh
cargo doc --locked --no-deps -p bamboo-plugin
java tools/audit-plugin-api.java target/api-audit/spigot.jar target/api-audit/paper.jar
```

本次样本 SHA-256：

- Spigot：`41f378819cdcac9cdb773d5573e6cac5f2ad4db93bdd14a4ba9f4575ac0cd4d5`
- Paper：`22b7a285faddef87baf2c26f5b309973181a1e7823553c1c2dbcd2711e300cce`

[统计工具](../tools/audit-plugin-api.java)读取 class 声明，不加载外部类。Java 范围为 `org.bukkit`、`org.spigotmc`、`io.papermc.paper`、`com.destroystokyo.paper`。只计 public 类型直接声明的 public 方法，过滤已废弃类型和方法、构造器、注解类型、synthetic、bridge、枚举 values/valueOf 和事件处理器列表样板方法。同一类型内按名称合并重载，子类重新声明仍单独计。未排除所有内部、实验性、实现类或纯工具方法。

Rust 从 rustdoc 公开类型页读取本 crate 声明的固有方法和 trait 方法，不计外部重导出、trait 实现、字段、常量、宏及 ABI 函数指针。两边均不展开继承或依赖库。这是 API 表面积抽样，不是兼容或性能测试。
