# 第三期配置包的逐字节验收（待定）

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

## 拟采用的验收方法

1. 建议保留原始帧。对有序部分逐字节比，遇到上述无序映射时验证键集合、成员数字 ID 的原顺序、NBT 字段类型和数值位模式、列表类型和顺序。仅为逐字节验证编码，将**两端各自生成**的这些映射按同一确定顺序列出，再以官方线上编码对照。原始帧另行报告物理字节差异数。注册表、holder、回执顺序以及单条 NBT 有无均直接比较。
2. 若要求连这些遍历顺序也逐字节一致，可为每个固定输入保存一份原始官方编码，验收固定输入时全帧逐字节比，并让新进程的官方解码器读取待测输出。增加输入时需另录基准；再次独立启动的官方编码器也可能与该固定基准不同。

待确定采用哪一项。现有 `check` 保持整串字节全比。后续正反例须能区别同长但键或注册号不同、NBT 类型或列表顺序有误、漏发或多发条目内容。

## 复现

在包含 26.3 内层归档与所需依赖的类路径中运行 `tools/mc-bamboo-vanilla/java/RegistryConfigurationOracle.java`。工作目录用本工作树的临时目录。参数依次是 `record|check`、世界的 datapacks 目录、帧目录、从低到高的选中包 ID。例如第一次传 `record datapacks plain-a vanilla`，另开进程传 `check datapacks plain-a vanilla`；也可另录 `plain-b` 保留两次的原始字节。目录包选择 `vanilla file/paint`，zip 选择 `vanilla file/paint.zip`。`confirmed.frames` 和 `unconfirmed.frames` 分别保存两种回执的原始未压缩帧。
