# 第三期配置包的逐字节验收

## 同一输入的两次官方编码

26.3、协议 777。每次启动独立进程，固定包选择，沿 `WorldLoader.load` 加载正常世界预设并 bake。配置回执走 `SynchronizeRegistriesTask.handleResponse`。按 `ConfigurationProtocols.CLIENTBOUND` 编码，保存 VarInt 帧长、包号、包体，并从这些字节用网络注册表加载入口重建全部 32 表，核对每张表的条目顺序。每条流有 32 个 `registry_data` 和最后一个 `update_tags`。

| 启用顺序 | 配方 | 进度 | 同步条目 | 有 NBT（确认全部 / 空回执） |
|---|---:|---:|---:|---:|
| vanilla | 2042 | 1866 | 432 | 0 / 432 |
| vanilla, file/paint | 2043 | 1867 | 433 | 2 / 433 |
| vanilla, file/paint.zip | 2043 | 1867 | 433 | 2 / 433 |

目录与 zip 内文件逐一相同。fixture 加入一个泥土合成钻石的配方、一个以 tick 为条件的进度和 `probe:aaa` 这幅 3×1 的画，将 `minecraft:kebab` 改为 2×1。原版 kebab 的数字 ID 为 24、尺寸为 1×1。加入包后 aaa 为 0、kebab 为 25。三种选择均发 15 个标签组、773 个标签、19662 个成员 ID。

对每一对输出，先逐字节比原帧。为定位失败，另解码比较全部字段，其中复合标签和两层标签映射按键取值，列表逐项保留顺序，数值保留类型和位模式。下表是官方与官方之间的一轮测量，具体哪些复合标签恰好同序会随进程变动。

| 对照 | 精确回执有差异的帧 | 空回执有差异的帧 | 解码后字段有差异的帧（精确 / 空） |
|---|---:|---:|---:|
| 无包，两次独立启动 | 1 / 33 | 4 / 33 | 0 / 0 |
| 同一目录包，两次独立启动 | 1 / 33 | 4 / 33 | 0 / 0 |
| 目录包和同内容 zip | 1 / 33 | 4 / 33 | 0 / 0 |

无包空回执中，差异来自 `worldgen/biome`、`dimension_type`、`timeline` 的 NBT 复合字段顺序以及 `update_tags` 的映射遍历顺序。四个包的负载长度两端分别为 20881、3673、4155、58755 字节。精确回执的 32 个注册表帧完全相同。另开进程对已记录的无包精确回执运行严格检查，同为 68781 字节，首个差异位于偏移 10566，退出码 1。

字节码中，`RegistrySynchronization.packRegistries` 遍历同步清单与每个注册表的条目；每条独立检查注册来源，再决定是否写网络 codec 的 NBT。`CompoundTag.write` 遍历内部 map 的键。`TagNetworkSerialization.serializeTagsToNetwork` 用 `Collectors.toMap` 收集组。后两者没有按资源键排序的步骤。这些遍历的物理顺序与表顺序、成员 ID 顺序和 NBT 列表顺序需要分别核对。

## 验收方法

两端各自从选中的包生成原始帧。对拍先报告有原始字节差异的帧数及表名，再在两个独立副本里按键的编码字节排序。允许排序的位置只有 NBT 复合字段，以及 `update_tags` 的注册表名和各组的标签名。重复键报错。

其余字节原样比较，包括帧长、包号、表序、条目序、键、内容有无、NBT 的数值类型和位模式、空列表的元素类型、所有列表和标签成员的顺序。任一规范化帧有差异，对拍即失败。生产编码沿原有顺序写入；排序和副本分配都在对拍程序内。

## 复现

在包含 26.3 内层归档与所需依赖的类路径中运行 `tools/mc-bamboo-vanilla/java/RegistryConfigurationOracle.java`。工作目录用本工作树的临时目录。参数依次是 `record|check`、世界的 datapacks 目录、帧目录、从低到高的选中包 ID。例如第一次传 `record datapacks plain-a vanilla`，另开进程传 `check datapacks plain-a vanilla`；也可另录 `plain-b` 保留两次的原始字节。目录包选择 `vanilla file/paint`，zip 选择 `vanilla file/paint.zip`。`confirmed.frames` 和 `unconfirmed.frames` 分别保存两种回执的原始未压缩帧。
