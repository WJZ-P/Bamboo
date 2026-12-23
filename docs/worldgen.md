# 世界生成：terrain 状态

目标版本 Minecraft Java 26.3（协议 777）。这一篇讲 **从种子到 `terrain` 状态跑完那一刻** 的纯
函数和它的区块级对拍：群系（`BIOMES`）、噪声填充（`NOISE`）、地表规则（`SURFACE`）、雕刻器
（`CARVERS`），以及后续 `features` / 结构 / 生成期光照接进 Director 的 `Staged` 流水线。
地物、结构、生成期光照（含 `LIGHT` 阶段的 FEATURES 后输入）、`PostProcessing` 位置表和
`pale_moss` / 苍白橡树都已逐方块 / 逐格对拍；生成期刷怪已读取交付盒子的方块和光照。
其他剩余缺口见文末「还没做」和
[`docs/worldgen-remaining.md`](worldgen-remaining.md)。非 `full` 区块续跑由
`worldgen-resume` 分支单独负责，这一篇不覆盖。

## 官方 26.3 的阶段

`ChunkStatus` 的列表是 `empty`、`structure_starts`、`structure_references`、`biomes`、`terrain`、
`features`、`initialize_light`、`light`、`spawn`、`full`。**26.3 没有独立的 `NOISE` / `SURFACE` /
`CARVERS` 状态**：`terrain` 一步（`ChunkStatusTasks.buildTerrain`）在**同一个** `NoiseChunk` 上依次
跑三件事：

1. `NoiseBasedChunkGenerator.doFill`：最终密度整块成批求值，含水层把每个方块换成石头、水、
   岩浆或空气；
2. `MaterialSystem.buildSurface`：地表规则（矿脉 `OreVeinRule` 在这里，不在噪声填充里）；
3. `generateCarvers`：雕刻器。

所以对拍里说的 NOISE / SURFACE / CARVERS 阶段，准确说是这三步各自跑完那一刻的
`ProtoChunk`，不是 `ChunkStatus`。Java 侧用反射调私有的 `doFill`、`buildSurface`、
`generateCarvers`，不启动服务端、不读存档、不接受 EULA；一个 `ProtoChunk` 和一个 `NoiseChunk`
贯穿三步（地表和雕刻器要复用 `doFill` 留下的 `cachingSamplers` 和 `Aquifer`）。`NoiseChunk`
走公开构造器，参数和 `buildTerrain` 一致：

* `Beardifier.EMPTY`：新区块没有结构，`forStructuresInChunk` 的 affectedBox 为 null，整块填 0；
* `Blender.empty()`：新世界周围没有老区块，`BlendingData` 为 null；`decorateBiomeResolver` 里
  `blendBiome` 的空表返回 null，`BelowZeroRetrogen` 只对升级中的区块起作用，所以两步都等价于
  原样；
* `globalFluidPicker`：从 generator 的私有字段取，和 `createNoiseChunk` 用的是同一个；
* `DensityVolume(16, height, 16, minBlockX, minY, minBlockZ)`，步长都是 1；
* `BiomeManager(createUncachedResolver(state), obfuscateSeed(seed))`，和 `WorldGenRegion`
  构造里一样；`WorldGenRegion` 传 null，让 `generateCarvers` 走
  `getBiomeGenerationSettingsForCarver` 分支，不需要伪造 `ServerLevel`；
* `possibleBiomes` 传注册表里的全部群系。正式接进游戏时要换成周围 3×3 区块群系调色板的
  并集（`ChunkStatusTasks.collectPossibleBiomes`），逐格判定仍走 `BiomeManager`，但那一层
  静态优化会影响 `BiomeCondition.compile`，到时要再对拍一次。

主世界用官方默认的 `minecraft:overworld` 设置和 `minecraft:overworld` 群系预设。
下界 / 末地照 `WorldPresets$Bootstrap` 用 `Generator::for_dimension`（`mc_bamboo_worldgen::dimension`）
建：下界是 `minecraft:nether` 噪声设置 + 下界多噪声预设，末地是 `minecraft:end` 噪声设置 +
`TheEndBiomeSource`。区块高度取 `DimensionType`（两者都是 `0..256`），噪声只到 128 格，
`doFill` 只填下半截；地物用各自 `LevelStem` 群系源排出的 `featuresPerStep`。这条纯函数路径
跑到 FEATURES 和生成期光照，`chunkgen` / `gen-world` / `gen-light` / `light-pipeline` /
`feature-merge` 的 `--dimension nether|end` 逐方块、逐群系、逐高度图、逐光照对拍 0 不一致；
结构见下面「下界和末地的结构」；分支 `dim-d4` 接进了运行时（下界、末地的 Director 宿主跑
`NoiseGenerator`，配置带维度），见 README「下界和末地接进运行时（生成）」。旧的
`chunkgen --settings nether|end` 保留（区块和噪声一样高），新对拍请用 `--dimension`。

## 纯函数与求值路径

`mc-bamboo-worldgen` 暴露 `chunk::Generator`（每个「种子 + 设置」建一次）：

```rust
let worldgen = mc_bamboo_worldgen::Worldgen::load()?;
let generator = mc_bamboo_worldgen::chunk::Generator::new(&worldgen, seed)?;
let biomes: Vec<Vec<u32>> = generator.biomes(chunk_x, chunk_z)?; // 24 段 × 64 个 quart 格
let blocks: Vec<Vec<u32>> = generator.noise(chunk_x, chunk_z)?;  // NOISE 阶段：384 层 × 256 个状态
let surface = generator.terrain(chunk_x, chunk_z, Stage::Surface)?;
let carvers = generator.terrain(chunk_x, chunk_z, Stage::Carvers)?;
```

入口都是纯函数，不碰世界状态。`Generator` 内部用一个 `Compiler` 编译八个路由采样器
（`NoiseRouter`）、含水层的六条密度函数、矿脉的六条密度函数和规则树引用的噪声，和官方一个
`RandomState` 共用一个 `DensityFunctionCompiler` 一样；噪声实例和 `cache` 编号因此也共用。
`terrain` 一次跑完 `doFill → buildSurface → generateCarvers`，只在指定阶段返回方块快照；
三个步骤共用同一个 `Context` 和 `Aquifer`，和官方一个 `NoiseChunk` 一样，不能重算。

### 两条求值路径

官方每个 `DensitySampler` 都有 `sampleValue`（单点）和 `sampleVolume`（成批），两条的浮点运算
顺序不同，最后一位会差。`sampler.rs` 两条都实现：

* `sample_value`：`sampleBlockValueUncached` 用的那条，对拍单点题和 `worldgen` 子命令走它；
* `sample_volume`：真正的一块 `Volume`（`densityfunction/DensityVolume` 的移植），按官方的
  `z → x → y` 顺序填缓冲。

`finalDensity` 里 `beardifier` 标记节点（`SimpleDensityFunction.BEARDIFIER`）现在也编译成
`Sampler::Beardifier`，像官方 `ContextBoundSampler` 一样在两条路径里从 `Context` 取本区块
Beardifier；`beard` 子命令对拍它的单点和成批两条路径（见 `docs/worldgen-structures-plan.md`
第 5 节）。编译仍是一份、不按区块重编译，噪声实例和取数顺序不变，`EMPTY` 时逐位等于
原来的常量 0。

**`BIOMES`**：`doCreateBiomes` 用开了缓存的 `SamplerContext` 建 `Climate.Sampler`；
`MultiNoiseBiomeSource.createResolverForChunk` 对六个气候函数在 quart 体积
`(4, height/4, 4)`、步长 `(4,4,4)` 上各做一次 `sampleVolume`，再 `Climate.target` 量化成定点数查
R 树。填进区块时 `section` 从下到上、段内 `x → y → z`，和
`LevelChunkSection.fillBiomesFromNoise` 一样。R 树的 `lastResult` 是每线程一格、按
`ParameterList` 编号索引的线程本地状态（官方是 `ThreadLocal`）：平局时选哪条依赖查询顺序，
所以顺序也照搬。

**`NOISE`**：`doFill` 先对整块 `16 × height × 16` 体积做**一次** `finalDensity.sampleVolume`，
然后 `z → x → y`（y 从顶到底）逐点问 `Aquifer.computeSubstance`。含水层的六条密度函数走
`sampleValue`（单点），唯一一次成批是构造器里 `maxSurfaceLevel` 对 `surfaceLevel` 的 quart 网格
扫描；那次扫描会留在 `cache` 记忆里，顺序不能省。

`SamplerContext` 的缓存语义是逐位一致的关键：`CacheCell` 记一个单点键/值和**最后一块成批体积**
的缓冲；单点求值没命中键时，若坐标落在那块体积的格点上就直接读缓冲。所以「上一次成批算过哪
块体积」会影响之后的单点求值。`Context::uncached()` 对应官方 `EMPTY_UNCACHED`（`worldgen`
对拍），`Context::new(n)` 对应 `enableCaches()`（区块生成，每步一个新上下文，不跨步）。

编译前官方跑 `DfRewriteRule.SLICE_UNIFORM_AXES`：把用不到某个轴的子树包进 `slice`。这一步不改
单点的值，但会改变成批求值时体积的形状，进而改变 `cache` 记住的体积，所以区块生成必须照做。
`interpolated` 的 `sampleVolume` 在格角体积上成批求输入，`fillCell` 的 xz 方向用 `Mth.lerp`、
y 方向是起点加逐格累加的 `delta`（`fadd` 顺序），和单点 `lerp3` 不是同一串运算。

### 地表规则与雕刻器

数据导出扩了四个顶层键：`material_rule`、`material_condition`、`carver`、`biome_carvers`
（每个群系的 carver ID 列表）。`noise_settings` 里的 `material_rule` 只是名字引用；
`Noises.*` 九条内置噪声的参数本来就在 `worldgen/noise` 里，用 `ResourceKey.identifier()`
（`minecraft:surface` 等）从 `RandomState.random` 实例化。

`material.rs` 按官方 `compile` 顺序展开规则树：两条矿脉的 density/richness 在
`expectedVolume` 上成批求值，fillerGap 逐点求值；`preliminarySurfaceFunction` 是
`NoiseRouter.chunkSurfaceLevel`，在 `(16,1,16)` y=0 的体积上成批求值，按
`floor(f) + surfaceDepth - 8` 给 `above_preliminary_surface` 条件用。`BiomeManager` 的
`getBiome` 是 8 角 fiddled distance（SHA-256 混淆种子 + 线性同余），`coldEnoughToSnow`
复用 `biome_temperature.rs`。`getSurfaceDepth` 用 `surface` 噪声、`clay_bands` 色带和两个
特殊扩展（恶地石柱、冻洋冰山）都在 `MaterialSystem` 里，逐列从 `WORLD_SURFACE_WG + 1`
向 minY 扫。

`carver.rs` 按 `generateCarvers` 的硬编码 17×17 邻域循环（`(-8..=8)^2`，不是 `getRange()`
的 4），每 (邻域区块, carver 序号) 调 `setLargeFeatureSeed(worldSeed + index, nx, nz)`，
`isStartChunk` 命中后生成洞穴/峡谷隧道；隧道内部用 `SingleThreadedRandomSource`，和
`LegacyRandomSource` 取数序列一致。`CarvingMask` 的位序是
`(y - minY) + (z + x*16) * height`，`carveEllipsoid` 的 y 循环下界是**开的**
（`y > y0`）。`applyCarvingMask` 从高到低用同一个 `Aquifer.computeSubstance(x,y,z,0.0)`
换方块，草/菌丝下方的泥土用 `MaterialSystem.topMaterial` 在 1×1×1 体积上重跑规则树补回。

### 含水层与随机数

`Aquifer.NoiseBasedAquifer` 的移植在 `aquifer.rs`。随机数用
`RandomState.getOrCreateRandomFactory("minecraft:aquifer")`：世界种子的 `forkPositional()` 再
`fromHashOf(Identifier)`（即 `minecraft:aquifer` 的 MD5 种子）再 `forkPositional()`，
`at(gridX, gridY, gridZ)` 之后按 `nextInt(10)`、`nextInt(9)`、`nextInt(10)` 决定 12 个候选格子的
随机位置。这个顺序、以及等距时的插入顺序，都会改变选出的四个最近格子。

几个容易搞错、已按 26.3 字节码核对的点：

* 候选格子是 `x: 0..1`、`y: -1..1`、`z: 0..1` 共 **12** 个，不是 3×3×3；
* `calculatePressure` 里 `scaled` 超出 `[-2, 2]` 时官方只是把 barrier 噪声当 0，压力仍是
  `2 * scaled`，**不是**把压力归零；
* `Mth.map` / `Mth.clampedMap` 的参数方向、`similarity(a, b) = 1 - (b-a)/25`、
  `Mth.quantize(…, 3)`、`ChunkPos.pack(x, z) = x | z << 32`；
* `FluidStatus.at(y)` 在 `y >= level` 时给空气，`FluidStatus.equals` 比较液面和流体类型。

`shouldScheduleFluidUpdate` 只影响官方的后期处理位置表，对拍不比它，但计算照搬，以后接游戏时
要用。`mayFlow23` 用的是 `similarity(d2, d3)`、`mayFlow13` 用的是 `similarity(d1, d3)`，两个
门槛不要对调。

**岩浆层上边界的短路（已修）**。官方 `computeSubstance` 在 `similarity12 > 0` 分支里还有一段
早期返回：当最近格子在 `blockY` 给的是水、且 `globalFluidPicker.computeFluid(x, blockY-1, z)`
在 `blockY-1` 给的是岩浆时，直接返回水、跳过后面三条压力判据，并把
`shouldScheduleFluidUpdate` 设为 true。因为 `blockY <= -55` 会被前面的「全局流体是岩浆」判据
提前返回岩浆、`blockY >= -53` 时下方不再是岩浆，这段短路实际上**只在 y = -54 这一层**生效，
而且要 `density <= 0`（洞穴/空腔）、最近含水层格子给的是水、`similarity12 > 0`、压力判据本会
返回 `None` 同时成立才看得出差别，所以非常稀有。之前漏掉这段，seed -1、chunk (52,-26)、
y=-54、x=14、z=1..3 三格官方是水、Bamboo 是深板岩；地物对拍在 features 的 9 宫格里才撞见。
补齐后，以该区块为中心的连续网格、多 salt 的随机扫描、以及标准 `chunkgen` 对拍都是 0 不一致。
`chunk.rs` 里有一条单区块回归测试盯着这三格。

## 数据的导出与重跑

`mc-bamboo-data/src/generated/worldgen.json` 是整份从官方 26.3 导出的，不要手工改。顶端有九个
键：`noise`、`density_function`、`noise_settings` 三个注册表用官方 codec 编回 JSON；
`material_rule`、`material_condition`、`carver` 同理；`biome_carvers` 是每个群系的雕刻器列表，
按注册表名字排序；`multi_noise_presets` 不走 codec，直接导出内存里量化好的定点数（codec 里是
浮点，来回换算会差最低位）；`end_biomes` 是末地源固定引用的五个群系。

`Extractor.java` 把 codec 的结果放进 Gson 的 `JsonElement`，用
`new GsonBuilder().create().toJson(root)` 一次写进 `target/vanilla/extracted.json`。
`JsonPrimitive(double)` 保留 IEEE 754 的 double，Gson 写文本时用 `Double.toString`，也就是
保证能往返的最短十进制表示，中间没有经过 float。Rust 侧的 `extract.rs` 把报告解析成
`serde_json::Value`，`generate.rs::write_worldgen` 再缩进排版写进生成文件，
`mc-bamboo-worldgen` 用同一套 codec 的语义读它。

**两次 JSON 解析都必须按 IEEE 754 正确舍入。** 工作区的 `serde_json` 开了
`float_roundtrip`（在根 `Cargo.toml` 里，Cargo 对整个依赖图合并特性，所以导出工具和运行时
用的是同一个解析器）。默认的快路径用 `significand as f64 * 10^exp`，少数 17 位有效数字的
十进制串会差 1 ulp。26.3 的 `worldgen/noise` 里正好有六个这样的 `base_amplitude`：

| 条目 | 官方运行时 | 位模式 | 快路径读出的错误值 |
|---|---|---|---|
| `minecraft:jagged` | `1.0383104856073737` | `0x3ff09ceb74ac70d7` | `1.0383104856073735` |
| `minecraft:nether/temperature` | `0.9494731054427981` | `0x3fee62156c09de3a` | `0.949473105442798` |
| `minecraft:nether/vegetation` | `0.9494731054427981` | `0x3fee62156c09de3a` | `0.949473105442798` |
| `minecraft:offset` | `0.9381732587751005` | `0x3fee0583ed0d7735` | `0.9381732587751004` |
| `minecraft:pillar` | `0.9494731054427981` | `0x3fee62156c09de3a` | `0.949473105442798` |
| `minecraft:ridge` | `0.9147152149950137` | `0x3fed4558d7b1d486` | `0.9147152149950136` |

位模式来自官方注册表里 `NormalNoise.Parameters.baseAmplitude` 的
`Double.doubleToRawLongBits`，也和官方 jar 的 `data/minecraft/worldgen/noise/*.json` 原文一致。
最早那版生成文件是在打开 `float_roundtrip` 之前导出的，所以留下的是右边那列「差 1 ulp」的值；
后来新增地表和雕刻器四块时是手工并进旧文件的。现在整份重导过，六项都是官方运行时的值，
`worldgen` / `chunkgen` 对拍在新值上仍是 0 不一致（见下面）。

`write_worldgen` 在写文件前把排版后的文本再解析一遍，逐个浮点比较位模式；两边各有单元测试
盯着这六条的位模式（`generate.rs` 的测试和 `mc-bamboo-worldgen/src/lib.rs` 的
`noise_amplitudes_match_the_official_bits`）。以后升级 `serde_json` 或换导出方式，解析器一旦
丢精度，导出和测试会直接失败，不会写出一份看着一样、实际差最低位的数据。

和手工合并的旧文件逐值比较，改动只有上面表格里的六个 double：旧值全都是快路径舍错、
比官方运行时低 1 ulp 的那个版本，新值等于官方内存里的位模式，也等于官方数据包 JSON 的
原文，所以新的才对。另外有 18 处纯排版差异：样条里 `2.9802322e-08` / `5.9604645e-08` 变成
`2.9802322e-8` / `5.9604645e-8`，指数少一个前导零，数值和位模式都没变。其余键、数组顺序、
结构一律不变。

### 怎么重跑

在同一个 jar 上，`extract` 用上次 `generate` 留下的报告重跑 `Extractor.java`（重写
`extracted.json`），再导出全部生成文件；`generate` 会连官方的数据生成器报告一起重跑：

```bash
# 完整重跑；第一次或换了官方 jar 时用这条。
# 报告装在 target/vanilla，换工作树时可以从旧工作树 cp -R 过来。
cargo run -p mc-bamboo-vanilla -- generate /path/to/server-26.3.jar

# 只改了 Rust 侧排版、jar 没换：重跑 Extractor.java 就够，快得多。
cargo run -p mc-bamboo-vanilla -- extract

# 生成文件坏了、工具带默认特性编译不过时，用这个跑 generate / extract。
cargo run -p mc-bamboo-vanilla --no-default-features -- generate /path/to/server-26.3.jar
```

重跑后 `git diff -- crates/mc-bamboo-data/src/generated/` 应当为空：`worldgen.json` 之外，
`saved_world.rs` 也是生成流程写出的（官方 `WorldGenSettings.CODEC` 编出的超平坦
`world_gen_settings.dat` 内容），`mod.rs` 的模块列表也由生成流程重写。`worldgen.json`
写出前会递归按键名排序：默认特性的依赖图统一开了 serde_json 的 `preserve_order`，
不排序就会让两种特性配置写出键序不同的文件。`worldgen.json` 不为空时先查是不是有
新版本的官方数据，再看 `docs/worldgen.md` 里这六个位模式有没有变。
确认数据没问题后跑对拍：

```bash
cargo run --release -p mc-bamboo-vanilla -- worldgen java
cargo run --release -p mc-bamboo-vanilla -- chunkgen java --seeds 6 --chunks 36 --through carvers
cargo run --release -p mc-bamboo-vanilla -- chunkgen java --seeds 6 --chunks 36 --through carvers --salt 1
```

除了 `worldgen.json`，`generate` 还会写 `generated/` 下的其它文件（含 `saved_world.rs`
和 `mod.rs`）；只关心世界生成数据时，别把那些无关的改动混进同一个提交。`extract` 需要
`target/vanilla/generated/reports`，`generate` 会用官方 jar 重建它。两条命令还会跑
`JungleTempleOpsExtractor.java`，从官方 `JungleTemplePiece.postProcess` 的 helper 调用序列
重写 `crates/mc-bamboo-worldgen/src/structure/post_process/jungle_temple_ops.rs`，
所以重跑后这个文件也应当无 diff（`docs/worldgen-structures-plan.md` 的丛林神殿段有细节）。

## 区块级对拍

`tools/mc-bamboo-vanilla` 的 `chunkgen` 子命令：

```bash
cargo run --release -p mc-bamboo-vanilla -- chunkgen java \
    [--seeds N] [--chunks N] [--salt S] [--through biomes|noise|surface|carvers] \
    [--biomes-only] [--show N] [--chunk X Z] [--scan N] [--break-self-test]
```

地形阶段的扩大搜索额外有三个开关，都只改 Java 侧出题的坐标来源：

* `--chunk X Z`：只出题这一个区块，用来精确复现某个坐标（例如 `--chunk 52 -26`）；
* `--scan N`：每个种子出 N 个覆盖近处/中距/远距/负坐标的随机区块，用来批量扫地形阶段；
* `--chunk X Z` 与 `--scan N` 合用：出以 (X,Z) 为中心的 `(2r+1)²` 个**相邻区块**网格。
  含水层岩浆层边界这类稀有分支只在连续洞穴区域里出现，稀疏的随机区块扫不到，必须用相邻
  网格；`--break-self-test` 故意改坏一个方块，确认逐方块比较器会报不一致。

`ChunkgenOracle.java` 按官方 `WorldLoader` 的前半段读数据包注册表，对每个（种子，区块）造一个
`ProtoChunk`（`LevelHeightAccessor.create(minY, height)`、`PalettedContainerFactory.create(...)`、
`BlendingData` 为 null），调 `ChunkGenerator.createBiomes(...).join()`，再按 `--through` 依次
反射调 `doFill`、`buildSurface`、`generateCarvers`。输出一行一个 JSON：`header`、每个区块一条
`biomes`（24 段 × 64 个群系 ID）和最多三条方块快照 `noise` / `surface` / `carvers`
（调色板 + 16×height×16 个下标，顺序 y、x、z）、最后 `end`。三步都只放默认状态，Rust 侧按
注册名查回默认状态 ID 逐个比较；群系按注册表 ID 逐个比较。

坐标覆盖原点、八个固定区块（含远处海洋/山地）和按 salt 随机的区块（三档范围，最远 ±100 万），
种子含 0、±1、很大的正负数。两边的版本、协议、设置 ID、`minY`/`height`/`seaLevel` 也会核对。

`worldgen` 子命令（数学层对拍）仍然独立存在，逐值比较噪声、密度函数、路由、群系和温度：

```bash
cargo run --release -p mc-bamboo-vanilla -- worldgen java
```

当前结果（release，本机）：

| 对拍 | 规模 | 不一致 |
|---|---|---|
| `chunkgen --through carvers` | 6 种子 × 36 区块 × 2 个 salt = 432 区块，663552 个 quart 格、每阶段 42,467,328 个方块（三阶段共 127,401,984 次比较） | 0 |
| `chunkgen --through surface` | 同上规模，只比到 SURFACE | 0 |
| `chunkgen --through noise` | 同上规模，只比到 NOISE | 0 |
| `chunkgen --biomes-only` | 8 种子 × 36 区块 = 442368 个 quart 格 | 0 |
| `chunkgen --scan 300 --through noise` | 6 种子 × 300 区块 × 6 个 salt = 10800 区块，每轮 176,947,200 个 NOISE 方块 | 0 |
| `chunkgen --chunk X Z --scan 169 --through noise` | 9 个锚点（原点、负坐标、远坐标、报告区块多 salt）× 6 种子 × 169 相邻区块 = 9126 区块 | 0 |
| `chunkgen --chunk 52 -26 --scan 81 --through carvers` | 3 种子 × 81 相邻区块，三阶段各 23,887,872 个方块 | 0 |
| `worldgen` | 3 种子、21 个维度状态、4608 个噪声值、5364 个密度函数值、288 个群系、536 个温度 | 0 |

含 `interpolated` 的函数在 `worldgen` 的单点成批比较里跳过 612 项（成批路径在 1×1×1 上不是纯
函数），但它们的输入成批路径已被单点求值和 `chunkgen` 覆盖。

## 耗时

`cargo run --release -p mc-bamboo-worldgen --example chunk_timing`：每个种子先预热一次，再对
7 个区块、三个阶段各计时取中位数；5 个种子共 35 个区块 × 3 阶段。三个时间都是从头跑到该
阶段的累计耗时，不含群系、不含 JVM、不含对拍 IO、不含建 `Generator`（每个种子只建一次）。

优化前后各连续跑三轮，取中间一轮（同一台 Apple M4 Pro，release）：

| 阶段 | 优化前中位数 | 优化后中位数 | 倍数 |
|---|---|---|---|
| NOISE | 3.39 ms | 3.53 ms | 1.0×（没改这一段） |
| SURFACE | 121.36 ms | 15.99 ms | 7.6× |
| CARVERS | 121.85 ms | 17.47 ms | 7.0× |

```
Noise:   all 35 chunks median   3.53 ms, min  3.25 ms, max   3.87 ms
Surface: all 35 chunks median  15.99 ms, min 11.76 ms, max  20.37 ms
Carvers: all 35 chunks median  17.47 ms, min 12.18 ms, max  21.78 ms
```

CARVERS 只比 SURFACE 多约 1.5 ms：17×17 邻域的大部分 carver 在 `isStartChunk` 就被概率
过滤掉了。三项优化里的两项有可测收益，逐项前后都量过 `chunk_timing` 并跑
`chunkgen --through carvers` 多种子对拍；没有收益的一项（条件结果的惰性缓存，见下）撤掉了。
详见 `performance-optimizations.md` 第 10 节。

### 密度求值的列特化（2026-11-16，本机 release，同轮交替量）

上面几组数字都是**这一项之前**的。这一项只改 `finalDensity.sampleVolume` 里噪声的成批
求值，把 `Noise::add_to_volume` 照官方 `PerlinNoise.addToVolume` 的结构重写：`sample`
（18 秒、1 ms 间隔、15 016 个主线程样本，只循环整列密度求值）测到
`Noise::add_to_point` 占 72.1%、`Sampler::sample_volume` 占 18.1%、
`sample_interpolated_blocks` 占 7.8%，缓冲和样条约 1.3%；编译期消融（4 个 release
二进制同轮交替，12 区块整列 × 5 遍取最小）显示噪声数学 2.23 ms / 2.83 ms = 79%，
而**节点分派连同全部非噪声工作上限 0.6 ms**。官方的 `addToVolume` 把 x/z 坐标、
插值系数和八个角的梯度放在 z、x 循环里、`floorY` 没变时还复用梯度；原来 Rust 侧
用逐点的 `add_to_point` 每个点重算一遍。按字节码把同样的表达式提到 (z,x) 列外、
`NoiseStack` 的层常量每块算一次，每个点仍按原顺序逐层累加，逐位不变。

| 口径 | 改之前 | 改之后 | 倍数 |
|---|---|---|---|
| `wg-perf noise_density`（1 种子 × 10 群系 × 4 区块 × 3 遍，中位数，两轮） | 2.895 / 2.878 ms | 1.653 / 1.570 ms | 1.9× |
| `chunk_timing` NOISE（35 区块中位数，两轮） | 3.63 / 3.64 ms | 2.30 / 2.30 ms | 1.6× |
| `wg-perf` 整块记录合计（两轮） | 27.24 / 26.91 ms | 27.50 / 24.92 ms | — |

`wg-perf surface` 基本不动（2.38 / 2.36 → 2.41 / 2.23 ms）：地表阶段走的是单点
`sampleValue` 和 15 条条件噪声，不在这一项的范围内。量之前要确认
`mc-bamboo-vanilla` 的二进制**确实重新链接过**：改了 `mc-bamboo-worldgen` 但依赖
指纹没变时 cargo 只重链 example，vanilla 仍是旧产物，第一次量出来「没有收益」就是这个坑。

逐位一致靠三层验证：`noise.rs` 的单元测试把列路径和逐点路径在起始值非零的体积上
逐位比较；`worldgen java`（3 种子、两个 salt）逐位比较密度函数和路由；
`chunkgen --through carvers` / `--through features` 和 `gen-world --through features`
（各 3 种子 × 12 区块 × 2 salt）全部 0 不一致。**改坏确认**：把提到循环外的
`smooth_x` 差一个 ulp，`worldgen` 两个 salt 各报 156 处不一致；但 1 ulp 的密度差
不足以改变任何方块，`chunkgen` / `gen-world` 都报 0 不一致——这是「逐方块」对拍
的固有粒度，不是对拍失灵，所以又用 `+0.05` 的粗改坏确认区块级对拍确实会报
（chunkgen 各 160 处、gen-world 各约 270 万处），改坏后已全部还原并复跑干净。

详见 `performance-optimizations.md` 第 11 节。

### 本机复测（Windows 16 核，2026-11-14，release）

上面 M4 Pro 那组是另一台机器；这组是**接进游戏这一轮**在同一台 16 核 Windows 上现跑的，
机器当时内存已用到 97%、还有别的队员在并行构建，所以绝对值明显偏大、长尾明显，
只用来量本机相对开销，不和 M4 Pro 那组直接比。`chunk_timing`（35 区块 × 5 种子，
累计到各阶段）中位数：

```
Noise:   median   7.09 ms, min  6.44 ms, max  28.57 ms
Surface: median  38.82 ms, min 25.05 ms, max 494.05 ms
Carvers: median  40.57 ms, min 26.90 ms, max 972.95 ms
```

`cargo run --release -p mc-bamboo-game --example generate_chunk_timing` 量的是**游戏里
那份** `worldgen::generate_chunk`（同样 35 区块 × 5 种子，每种子先预热一次），
分解为 BIOMES、到 CARVERS 的整段、以及 `build_region_column` 组装：

```
 biomes-only: 35 chunks median  0.40 ms, min 0.20 ms, max  1.09 ms
  to-carvers: 35 chunks median 30.82 ms, min 22.47 ms, max 48.71 ms
    assembly: 35 chunks median  2.86 ms, min 1.75 ms, max  3.36 ms
to-carvers + assembly: 33.68 ms/chunk (medians added)
```

`to-carvers` 内含 quart 群系（~0.4 ms，和 `biomes-only` 一致）和
`doFill → buildSurface → generateCarvers`；`assembly` 是 `PalettedContainer` 重打包
加 `Chunk::from_sections` 重算 4 张高度图。两次 `chunk_timing` / `generate_chunk_timing`
在不同时刻跑、受并发负载影响不同，所以 `to-carvers`（30.82 ms）比同次 `Carvers`
累计（40.57 ms）小，不能相减；以 `generate_chunk_timing` 的 ~34 ms/区块作为本机
「游戏里生成一个可交付区块」的量级。

### 拆分表：慢在哪

基准是临时插桩（嵌在 `Generator::terrain` 和地表/雕刻器里，量完已还原，没进仓库）：
21 区块 × 3 种子，嵌套计时器报**自身耗时**（扣掉子段），所以带插桩的墙钟 58.7 ms/区块
高于无插桩的 40 ms/区块，各行的绝对数只能横向比，不能和上面的 `chunk_timing` 直接相减。
另用 `sample`（12 秒、1 ms 间隔）采样交叉验证：8 714 个主线程样本里 6 576 个在
`MaterialRules::build_surface`，其中约 5 800 个在 Perlin 噪声、468 个在 R 树查找、
雕刻器隧道只有 6 个。下表是**第一项（气候缓存）之后、第二项之前**的状态。

| 段 | 细项 | 自身 ms/区块 | 调用次数/区块 |
|---|---|---|---|
| `doFill` | `finalDensity.sampleVolume` | 2.88 | 1 |
| `doFill` | 含水层构造 + `computeSubstance` | 0.73 | 1 + 98 304 |
| 地表 | 两条矿脉成批求值 | 0.62 | 3 |
| 地表 | `WORLD_SURFACE_WG` 高度图 | 0.34 | 1 547 |
| 地表 | `updateXZ`（surfaceDepth + 2d 条件噪声） | 0.24 | 258 |
| 地表 | **`updateY`（15 条 3d 条件噪声，全部 eager 求值）** | **21.63** | 29 093 |
| 地表 | 规则树 `apply` 自身 | 15.68 | 292 450 |
| 地表 | 群系查询（气候缓存未命中 + R 树） | 8.89 | 28 572 |
| 地表 | 条件 `test` 自身 | 3.37 | 152 828 |
| 地表 | `preliminarySurface` 成批 + 列循环自身 + 扩展 | 1.63 | — |
| 雕刻器 | 17×17 邻域群系 | 0.82 | 289 |
| 雕刻器 | 隧道 | 0.11 | 67 |
| 雕刻器 | `applyCarvingMask` 自身 + 含水层 + `topMaterial` | 0.17 | 1 + 1 280 + 2 |

优化前的额外热点由官方侧交叉验证：给 `ChunkgenOracle.java` 的
`BiomeResolver` 包一层计时器（临时副本放在 `target/vanilla/`，不进仓库），
1 种子 × 120 区块下官方是 `doFill` 4.84 ms、`buildSurface` 101.1 ms、
`generateCarvers` 1.70 ms、整个 `terrain` 108 ms 每区块；共 31 046 次群系查询/区块、
109 ms/区块（计时器本身有开销），把 resolver 换成固定群系后 `buildSurface` 降到 8.99 ms。
也就是说**官方在这条对拍路径上同样慢在 uncached 群系查询**，不是几毫秒量级；
`-Xcomp` 更慢，GC 日志排除了 GC。Bamboo 优化后的 17 ms 已明显快于它的 108 ms。

### 改了什么、为什么不改结果

1. **按 quart 坐标缓存气候参数**（`biome_manager::ClimateCache`）。地表逐列扫描和
   雕刻器 17×17 邻域会反复问同一批 quart 格，每次都要在一个空的 `SamplerContext`
   上重算六条气候密度函数。这六条是纯函数：不记忆上下文、不取随机数，所以按
   `(quartX, quartY, quartZ)` 记下 `TargetPoint` 即可。**只缓存气候参数，不缓存群系 ID**：
   R 树的 `lastResult` 是平局时的初始候选，跳过一次查表会改变后续查询的结果；
   每次仍照原顺序查表。范围外的坐标走原路径不缓存。
2. **条件噪声 supplier 惰性求值**（`material::Scan::noise_get`）。`javap -c -p` 核对
   `MaterialRuleContext$1`（2d）和 `$2`（3d）的 `getAsDouble`：两者各按
   `lastUpdateXZ` / `lastUpdateY` 代数记住结果，只在代数变了时调 `Noise.get`。
   原实现却在每格把 15 条 3d 噪声全部 eager 求一遍（29 093 次/区块）。改成
   「每条噪声这一代第一次被问到才算」；`updateXZ` 照 bytecode 把两个代数都加一，
   `updateY` 只加 Y。各噪声互不依赖、`Noise.get` 不取随机数，所以求值顺序、浮点
   结果和随机序列都不变。
3. **试过并撤销**：`LazyYCondition` / `LazyXZCondition` 的结果缓存。字节码确认了
   `BiomeCondition` 等编译成 `LazyYCondition`、`HoleCondition`/`SteepCondition` 编译成
   `LazyXZCondition`，按编号 + 代数记忆实现后对拍仍是 0 不一致，但 21 区块基准
   改前 36.9 / 37.5 / 45.8 ms、改后 37.6 / 37.6 / 37.5 ms，`chunk_timing` 也都在
   40 ms 附近，**没有可测收益**，按「没有可测收益的撤掉」撤销。

剩余的大头是规则树 `apply` 自身（15.68 ms/区块）和气候缓存未命中时的 R 树查找，
以及 `finalDensity` 的 2.9 ms；并行化和 SIMD 留到有逐位一致的基线之后再谈。

### 真实服务端路径与简化路径

`chunkgen`（数学层纯函数对拍）走简化路径：单个 `ProtoChunk`，`possibleBiomes` 传注册表
全部群系，`generateCarvers` 传 `null` region（走 `getBiomeGenerationSettingsForCarver`），
`biomeManager` 用 `createUncachedResolver` 逐点重算气候。`gen-world`（游戏路径对拍）的
Java 端已改成真实服务端路径，用 `ChunkgenOracle.java --real-path`：

* 造 17×17 个 `ProtoChunk`（`generateCarvers` 的邻域是 `(-8..=8)²`），其中 3×3 跑
  `createBiomes` 填好 quart 格；用 `Unsafe.allocateInstance` 造一个不跑构造器的
  `WorldGenRegion`，只填 `getChunk` / `getBiomeManager` 用到的 `cache` / `center` /
  `generatingStep` / `biomeManager` / `uncachedBiomeResolver`（`directDependencies` 照
  `ChunkPyramid` 的 terrain 步 `[BIOMES, BIOMES, STRUCTURE_STARTS×7]`）。不启动服务端、
  不接受 EULA。
* `possibleBiomes` 照 `ChunkStatusTasks.collectPossibleBiomes(region, 1)`：周围 3×3
  区块 `collectBiomesInPalette` 的并集。
* `buildSurface` 用这个集合和 `region.getBiomeManager()`；`generateCarvers` 传非空的
  `carverBiomeRegion`，走 `region.getChunk(x,z).carverBiome(supplier)` 分支。
  `WorldGenRegion` 的 `biomeManager` 是 `new BiomeManager(this, obfuscateSeed(seed))`，
  其 `getBiome` 走 `LevelReader.getNoiseBiome` 默认实现：先读已加载区块的 quart 格，
  读不到才回退 `getUncachedNoiseBiome()`（`ServerLevel.uncachedBiomeResolver()`）。
* terrain 跑完后照 `buildTerrain` 的 `thenApply` 升到 `TERRAIN` 并
  `Heightmap.primeHeightmaps(proto, FINAL_HEIGHTMAPS)`。

`gen-world` 用这份真实路径出题，Bamboo 侧调游戏里同一份 `generate_chunk`，后者现在也走真实路径：

* `Generator::biome_region(chunk_x, chunk_z)` 按 `ChunkgenOracle.buildRealTerrain` 的顺序
  （中心先、邻居 `dx` 外层 `dz` 内层）造 3×3 个区块的 quart 群系格，得到
  `biome_region::RegionBiomes`。每个区块的群系都用 `Generator::biomes` 的成批路径。
* `Generator::terrain_with_region` 把这个视图交给 `build_surface`：群系来源变成
  `BiomeGetter::Region`（`WorldGenRegion.getBiomeManager()`），先按八角插值定位 quart 角
  再读格子，3×3 之外才回退单点重算；`possibleBiomes` 传 3×3 调色板并集，
  `BiomeCondition` 因此按官方的静态折叠规则短路。
* `generateCarvers` 的 carver 选择和 `applyCarvingMask` 的 `topMaterial` 两条路径都用
  `withDifferentSource(createUncachedResolver)`，所以两者都保持 `BiomeGetter::Uncached`。
* `Generator::terrain` / `terrain_with_beardifier`（简化路径）保持原样：`chunkgen`、`beard`
  对拍和 `first_occupied_height` 等基线路径仍走单点气候采样。

#### 曾经漏掉的不一致（已修）

种子 0 的区块 (644792,109695) 是恶地和沙漠交界。修复前 `gen-world --seeds 1 --chunk 644792 109695`
报 33 处不一致：官方 y 66–79、x 12–15、z 8–12 是 `minecraft:sandstone`(677) 或
`minecraft:sand`(121)，游戏侧是各色陶瓦（13211/13212/13215/13219/13223/14759）。

原因是地表阶段的群系来源不同：官方 `buildSurface` 用 `region.getBiomeManager()`，它读
`ChunkStatus.BIOMES` 阶段成批 `sampleVolume` 填进 quart 格的群系；Rust 侧用单点
`Climate.Sampler.sample`。成批和单点算的是同一个数学函数，但浮点运算顺序不同，气候值
落在 `ParameterList` R 树最近邻的临界点上时会选到不同群系。这个区块的那一列正好落在
恶地和沙漠的边界上，于是 `BiomeCondition(minecraft:eroded_badlands)` 两边结论不同，
陶瓦条带和砂岩就换了位置。

以前随机抽样的区块两条路径结果相同，所以没发现。修复后：

* `gen-world --seeds 1 --chunk 644792 109695` 0 不一致；
* `gen-world`（默认 3 seeds × 12 chunks）、`--level-type amplified`、`--through features`、
  `chunkgen --through carvers --seeds 2 --chunks 8`、`spawn`、`beard` 仍全部 0 不一致；
* 6 个不同 `--salt` 各 `--seeds 2 --chunks 12`（共 144 区块）、10 个恶地/沙漠/丛林/沼泽
  交界区块逐个 `--chunk` 也都 0 不一致；
* 回归测试 `mc_bamboo_game::worldgen::tests::badlands_desert_boundary_uses_stored_quart_biomes`
  固定这个区块：故意改回单点路径后测试立刻报 `(12,66,12) ... got state 13212`。

成本：每个区块的 `terrain` 多算 8 个邻居区块的群系。邻居只用成批气候采样
（本机约 2–5 ms/区块），`real_path_timing` 实测 `terrain` 从约 11 ms/区块涨到约 16 ms/区块
（release，含 `biome_region`）。

#### 两条路径什么时候会不同

* **`possibleBiomes` 的静态折叠**：`BiomeCondition.compile` 在 `possibleBiomes != null`
  时会把「集合里没有任何该群系」的条件折叠成常量 `false`、「集合里全是该群系」折叠成
  常量 `true`，跳过逐格 `getBiome`。全部群系是最大集，几乎不折叠；3×3 并集较小，可能
  折叠。只要 3×3 并集覆盖当前区块 `getBiome` 能返回的所有群系（8 角 fiddled distance
  只会选到相邻区块的 quart 格），折叠就安全、两条路径相同。**当邻居的 `BIOMES` 阶段
  没先生成、调色板不全，或人为缩小 `collectPossibleBiomes` 半径，使某个实际会出现的
  群系不在集合里**，真实路径会把本该逐点判定的条件错误短路，地表方块可能不同。
  `MaterialSystem.topMaterial` 传 `possibleBiomes=null`，永远不折叠。
* **`getBiome` 的群系来源**（**这曾经是一个真实的 bug，已修**）：真实路径的
  `region.getBiomeManager()` 优先读 `BIOMES` 阶段成批 `sampleVolume` 填进 quart 格的群系，
  简化路径用 uncached `sampleValue` 单点重算。两条浮点路径在气候参数落在 R 树最近邻的
  临界点时**会**选到不同群系，见上面「曾经漏掉的不一致」。现在游戏侧走真实路径，
  简化路径只剩 `chunkgen` / `beard` 对拍和基线高度查询在用。`applyCarvingMask` 的
  `topMaterial` 用 `withDifferentSource(createUncachedResolver)`，两条路径在这一步都
  回到单点 uncached。
* **雕刻器群系**：26.3 的 `carverBiome(supplier)` 的 supplier 仍是
  `getBiomeGenerationSettingsForCarver(createUncachedResolver, sourcePos)`（单点、
  `quartY=0`），只是把结果缓存在 `ChunkAccess.carverBiomeSettings` 上跨中心区块复用，
  所以当前两条路径 carver 列表相同。若 supplier 改成从已存 quart 格（成批量化）读，
  单点与成批的边界差会改变 carver 列表。
* **非空附加状态**：两条路径都是新世界（`Blender.empty`、无 `BlendingData`、
  `Beardifier.EMPTY`、无结构）。老存档升级、结构 Beardifier、`BelowZeroRetrogen`
  这些非空路径会改 `doFill` 密度和地表，简化路径不覆盖。

### 高度图

官方 26.3 的六张 `Heightmap.Types`（`Heightmap.java`）：

| 类型 | `Usage` | 谓词 `isOpaque` |
|---|---|---|
| `WORLD_SURFACE_WG` | `WORLDGEN` | `NOT_AIR` |
| `WORLD_SURFACE` | `CLIENT` | `NOT_AIR` |
| `OCEAN_FLOOR_WG` | `WORLDGEN` | `BLOCKS_MOTION_IN_HEIGHTMAP` |
| `OCEAN_FLOOR` | `LIVE_WORLD` | `BLOCKS_MOTION_IN_HEIGHTMAP` |
| `MOTION_BLOCKING` | `CLIENT` | `BLOCKS_MOTION_IN_HEIGHTMAP` 或非空流体 |
| `MOTION_BLOCKING_NO_LEAVES` | `CLIENT` | `BLOCKS_MOTION_IN_HEIGHTMAP_NO_LEAVES` 或非空流体 |

* `ChunkStatus.WORLDGEN_HEIGHTMAPS = {OCEAN_FLOOR_WG, WORLD_SURFACE_WG}` 是
  `empty..biomes` 阶段后的两张；`FINAL_HEIGHTMAPS = {OCEAN_FLOOR, WORLD_SURFACE,
  MOTION_BLOCKING, MOTION_BLOCKING_NO_LEAVES}` 是 `terrain` 及之后阶段的四张。
* `doFill` 用 `getOrCreateHeightmapUnprimed` 拿两张 WG 图，从高到低放非空气方块时
  `Heightmap.update(x, y, z, state)`（只记录最高的 opaque 方块 `y+1`）；
  `buildSurface` 的 `getSurfaceDepth` 读 `WORLD_SURFACE_WG + 1` 从顶往下扫。
  `applyCarvingMask` 的 `chunk.setBlockState` 在 `getPersistedStatus()=BIOMES` 时继续
  update 这两张 WG 图。
* `ChunkStatusTasks.buildTerrain` 的 `thenApply` 在 terrain 之后
  `Heightmap.primeHeightmaps(generatedChunk, FINAL_HEIGHTMAPS)`：每列从顶往下找第一个
  非空气方块，对每张 remaining 图测谓词，命中记 `y+1`。
* `LevelChunk` 构造只保留 `FINAL_HEIGHTMAPS` 四张（丢掉 WG），
  `SerializableChunkData.write` 把 `chunk.getHeightmaps()` 写进 `Heightmaps` 的
  `LongArrayTag`。所以存档里是四张 FINAL。

Bamboo 侧 `GeneratedChunk.heightmaps` 对六张图都从最终 CARVERS 方块按官方谓词
`primeHeightmaps` 算出（doFill 的两张 WG 经 `setBlockState` 增量维护到 CARVERS，
最终值等于从最终方块 prime，本轮逐列对拍证实）。`build_region_column` 仍让
`Chunk::from_sections` 重算四张 FINAL，`gen-world` 逐列比六张、再比
`build_region_column` 组装出的四张 FINAL 打包位流和官方 `getRawData()`，全 0 不一致。

## 接进游戏（流水线分支）

terrain 的纯函数已经接进游戏（`mc-bamboo-game/src/worldgen.rs` +
`chunk_generator.rs` 的 `OverworldGenerator`）：

* `server.properties` 的 `level-seed` / `level-type` / `generator-settings` /
  `generate-structures` 解析成 `WorldGenConfig`（`world_options.rs`，种子按官方
  `WorldOptions.parseSeed`），新世界默认 `normal`；`World::build` 用
  `PipelineKind::Staged`、把 `WorldState.seed` 设成配置种子、并默认起一个小计算池
  （`chunk_worker_threads` 未配时取核数一半、夹在 2..=8；2026-11-28 之前是 1..=4），让几十毫秒的地形生成
  不占住 20 TPS 的世界线程。自定义或启用结构的 flat 也走 `Staged`。只有关闭结构的默认 flat 保留一步模板。
* 十个 `ChunkStatus` 阶段是纯函数 `(阶段, 位置, 配置) → RegionColumn`：
  `structure_starts` / `structure_references` 现在按纯函数重算起点和引用（见文末
  「结构阶段」）；`biomes` 透传；`terrain` 一步同时算 quart 群系和
  `doFill → buildSurface → generateCarvers` 的方块，并把六张高度图直接打包进
  `ChunkColumnParts`（只有手拼 / 缺图的 chunk 才由 `Chunk::from_sections` 从方块重算）。
  把 BIOMES 折进 terrain 是为了避免两次组装 `RegionColumn`；现在游戏侧地表走的是
  3×3 quart 群系视图和 `possibleBiomes` 并集，不再是早期记录里的 uncached 单点群系。
  `initialize_light` / `spawn` / `full` 原样透传，`light` 已算生成期光照（见下），
  `features` 见下。
* 数据交接：解析好的只读 `Worldgen`（噪声、密度函数、群系表、地物 / 结构定义）经
  `Worldgen::shared()` 的 `OnceLock` 全进程只解析一次，所有生成线程引用同一份
  `&'static` 数据（2026-11-21，`op-wgmem`）；`chunk::Generator` 每条计算线程仍各缓存
  一份，保留随机源、临时缓冲等按线程可变的工作状态。群系 R 树的 `lastResult`
  （官方 `Climate.RTree` 是实例上的 `ThreadLocal`）从 `ParameterList` 里的 `Cell`
  改成按「线程 + 表」隔离的线程本地状态，共享数据因此是 `Sync` 的只读数据，结果
  逐字节不变（见 `docs/performance-optimizations.md` 第 24 节）。`op-memprof` 的堆实测又把
  结构模板从「每条线程常驻全量解析」改成全进程外形表 + 有界按需解析（在线约 318 → 4 MB，
  见 `docs/research/memory-profile-op-memprof.md`），生成结果逐字节不变。只读地物注册表
  `feature::registry::Registry` 原本也每条 `Generator` 各 `parse` 一份（约 25 MB 常驻），
  `op-memprof` 续把它解析进 `Worldgen` 一并全进程共享、`Generator` 改为借用，
  `gen-world --through features` 逐字节 0 不一致（见 `docs/profiling.md` §20.1）。同一续篇
  （§20.3）又把 `Worldgen::raw` 收紧到启服后还会读的 10 张顶层表，其余解析完就丢，
  `shared Worldgen` 24.93 → 11.50 MB，生成结果不变。生成的方块/群系按
  官方 `PalettedContainer` 下标写进 24 个 `SectionParts`，组装成
  `ChunkColumn` / `RegionColumn`。
* 存档：`data/minecraft/world_gen_settings.dat` 按官方 `WorldGenSettings.CODEC` 写出
  种子与维度生成器（`flat` 写 `minecraft:flat` + 地层，噪声世界写 `minecraft:noise` +
  settings 注册名），读档时以它为准，空 `level-seed` 的随机种子重启后固定。
* 对拍：`mc-bamboo-vanilla gen-world <java>` 用 `ChunkgenOracle.java --through carvers
  --real-path` 按真实服务端路径出题（见「真实服务端路径与简化路径」），Bamboo 侧调
  **游戏里用的同一份** `generate_chunk` 逐 quart 格、逐方块、逐高度图列比较，还比存档
  写出的四张 FINAL 高度图位流。`--break-self-test` 故意改坏方块、高度图列和高层方块，
  确认三个比较器都会失败。两边都停在 CARVERS，地物/结构/光照按 `--steps` 的思路一起
  排除。`gen-world --seeds 3 --chunks 12`（两个 salt 各 36 区块）每轮比 55296 个 quart
  格、3538944 个方块、55296 个高度图列、5328 个高度图 long，全部 `0 mismatches`。

### 第二轮：`features` 接进游戏（设计稿 5.3.1 / features-plan 3.2）

`features` 阶段不再透传。`mc-bamboo-game/src/worldgen_features.rs` 是游戏侧的接线：

* **邻居只读快照**：`pyramid::neighbor_view` 给 `features`（和 `light`）声明半径 1 的
  邻居和所需阶段，`advance_stage` 把 `(位置, 阶段)` 列进 `Task::Generate.neighbors`。
  世界线程（`director_host.rs` 的 `partials`）把每个区块的 CARVERS 半成品存成不可变
  `Arc<GeneratedChunk>`，发任务时按位置挂到 `ChunkWork::Generate` 上——全是 `Arc` 克隆，
  不复制方块、不改快照。空缺的邻居由计算线程用 `cached_generate_chunk` 纯函数现算；
  这份 CARVERS 缓存是**全进程共用一份**（16 个分片），载荷预算默认 80 MiB（`bamboo.toml` 的 `worldgen_terrain_cache_mb`）。
  热层的值是不可变 `Arc`，命中不复制方块；按预算淘汰的条目压缩进冷层，冷命中在锁外解码。
  生成、解码和热层淘汰后的压缩都在分片锁外（压缩完再短暂拿锁放进冷层）。地形是纯函数，命中、淘汰和分片顺序
  都不改变结果。`terrain` 阶段交回世界线程的也是同一个 `Arc`，`merge_generated`
  直接 `Arc::clone` 进 `partials`。发出后世界线程不再改这份 `Arc`（只在
  `Forgot` / 完工时移除）。
* **`features` 纯函数**：`build_view` 拼 3×3（只读的 `[Arc<GeneratedChunk>; 9]`），
  `run_features_filtered` 调 `chunk::Generator::features_with_structures()`
  （官方 `applyBiomeDecoration`：每个 step 先放结构件再跑地物）。28 个 Feature 类型已逐类型
  对拍 PASS，整步 `--all-features` 0 不一致 / 0 skipped；没移植的分支仍照
  `feature/run.rs` 标 `unsupported`，对拍会报错或计入 skipped，不会当成通过。主世界的
  `pale_moss` 树装饰器与 `pale_moss_patch` 递归放置也已移植，见「`pale_moss` 装饰器」。
* **写邻居的增量**：中心自己的地物、溢出到 8 个邻居的写、以及 8 个邻居中心溢进来的写
  都表示成世界坐标增量，每条都带来源中心的 3×3 下标。世界线程按 `TaskId` 顺序
  （`collect_compute` 已排好序）追加到目标区块的增量表，`Task::Assemble` 时
  `assemble_feature_column` 按来源中心的固定先后（C 自己最先、邻居按 `(dz,dx)` 升序）
  合、同格先写的赢——与线程调度、回执到达顺序无关（`merge_feature_writes`，
  `performance-optimizations.md` 18.10）。
* **确定性重算**：Bamboo 的调度不保证 8 个邻居的 `features` 都在中心组装前落地，所以中心
  这次 `features` 用 `cached_feature_run`（全进程分片缓存）纯函数重算 8 个邻居中心写进来的
  增量，保证本区块需要的集合从自己的 features 结果就齐。`features` 是纯函数、随机数只从
  种子和坐标派生，命中缓存不改结果。两份缓存记录邻域消费者的完成位图，已知消费者全完成
  时释放；未请求的外圈仍可复用，最终由预算淘汰或空闲释放回收。Director 的阶段依赖与
  `partials` 的所有权保持不变。见 [缓存配置](configuration.md#世界生成缓存)。
* **验收**：`gen-world <java> --through features`（Bamboo 调**游戏里这份**
  `game_features_with_mask_skipping`）逐方块比 3×3 九宫格；不带白名单时仍保留旧的
  `--ore-only` 语义，`--all-features` 跑全部 11 step / 全部地物，`--feature-types` /
  `--steps` 做逐类型隔离，`--break-type` / `--break-self-test` 确认比较器会响。
  `tools/mc-bamboo-vanilla/feature-e2e.sh` 的 28 个类型全部 PASS；本轮把
  `--all-features --seeds 6 --chunks 36 --salt 7` 扩到 216 中心 / 191102976 格 0 不一致，
  三种噪声预设的 `chunkgen --through features` 也各 216 中心 / 0 skipped / 0 不一致。
  `world::staged_tests::worker_counts_generate_identical_feature_blocks`
  用 1、2、4、8 线程计算池生成同一片 3×3 normal 区块，逐格方块及两层光照相同。

和官方的**语义差异**（写进本轮汇报的疑点清单）：官方邻居溢出的写来自各邻居区块跑到
`FEATURES` 时的 `WorldGenRegion`，Bamboo 改为中心纯函数重算；增量按中心的固定先后
（先写的赢）而非官方由调度决定的生成顺序生效，同一中心对同一格以它最终写下的为准；
邻居快照是干净 CARVERS 地形，`WorldGenRegion` 读的可能是邻居更靠后阶段的内容、后跑的
中心也看得到先跑中心的写。`feature-merge` 在官方共享 ProtoChunk 的两种调度顺序和
`isolated` 固定先后合并下都是 0 differing，但这是**有意的差别**；地物 / 结构 / 生成期
光照越来越多后仍要定期核对。`light` 阶段默认用局部 FEATURES 后视图；
对拍区分输入裁剪、引擎结果与实际交付光值（见下节）。

### 生成期光照的输入（第 0 期第 2 项）

官方 `ChunkPyramid.GENERATION_PYRAMID` 里 `LIGHT` 的直接依赖是半径 1 的
`INITIALIZE_LIGHT`，每格的 `INITIALIZE_LIGHT` 又排在 `FEATURES` 之后；光引擎经
`LightChunkGetter` 读到的是中心 3×3 跑完 FEATURES 后的方块，包括邻居中心溢进来的写。
`mc_bamboo_game::worldgen_light::generate_light_stage` 把流水线存的不可变 CARVERS
快照拼成 3×3，仅折来源中心也在该 3×3 内的地物写。光照只读方块，因此每个作业只查询
9 个地物中心，并直接借用写增量，按完工组装的优先级逆序覆盖。邻接 LIGHT 作业的生成参数、
坐标、地形快照和非空来源掩码都相同就共享已物化的层，再交给原来的 `generate_light_from_layers`。
交付 9×9 时所需地物中心／地形从 13×13／15×15 缩为 11×11／13×13。目标区块本身仍
折进全部来源；两格外来源溢进邻居的写只在这次光照输入中省略，可能改变目标边缘的光值。
交付方块和结构不变，`isLightOn=true`；玩家放拆方块可触发局部重算。此路径为唯一默认，
完整视图仅用于审计；见 `performance-optimizations.md` §33。

`light-pipeline` 是新增的整块对拍：`ChunkgenOracle.java --light-pipeline` 在 JVM 里让
5×5 个来源中心各自在干净 3×3 上跑官方 FEATURES，按游戏固定先后反向合并成中心 3×3，
再用官方 `LevelLightEngine` 跑 `initializeLight` + `light`，输出方块状态 ID 和中心柱逐格
天空光 / 方块光；Bamboo 侧逐格比较完整 3×3 方块、同输入的光引擎、游戏 LIGHT 阶段，
并单列实际 LIGHT 输入裁剪改变的方块数。如果交付光值不同，报告逐格坐标、官方值、
局部值和旧完整输入值。`--break-carvers` 可把游戏输入退回 CARVERS 作负对照。

### 超平坦的结构、地物与湖

`FlatLevelSource.createState` 的固定群系过滤、`structure_overrides` 的可选集合与
`generate-structures` 共用现有结构起点、引用、放置和存档链路。区别是 flat 用常数
基础高度，不加 Beardifier；要塞环用种子 0。地物按固定群系调整后的序号播种，
熔岩湖可单独开关，非阻挡地层到末步才填。`flat-world` 用官方
`buildTerrain` / `createStructures` / `createReferences` / `applyBiomeDecoration`
逐格对拍，见 `docs/worldgen-remaining.md` §1.3。超平坦仍不生成期刷怪；
光照和续生成走已有路径，本轮没有逐格对拍这两个 flat 阶段。

### `PostProcessing` 位置表和 `pale_moss` 装饰器（第 0 期第 3、4 项）

`PostProcessing` 是 `ProtoChunk` 上一段一个 packed short 的位置表：
`(x&15) | ((y&15)<<4) | ((z&15)<<8)`，段下标 `(y-MIN_Y)/16`，按标记顺序保留重复。
Bamboo 在 `GeneratedChunk` / `FeatureChunks` / `FeatureWorld` / `FeatureResult` 里把它带着走，
并在 `build_region_column` 打包进 `ChunkArchiveMeta.post_processing`，写盘时不再恒写 24 个
空列表。标记点按官方字节码补齐：`NoiseBasedChunkGenerator.doFill` 与
`applyCarvingMask` 的含水层流体更新、`MaterialSystem$1.BlockColumn.setBlock` 写出的每个流体
状态、地表 `topMaterial` 写下方泥土、`Feature.markAboveForPostProcessing`、
`MultifaceGrowthFeature` 与 `MultifaceSpreader.SpreadConfig.placeBlock`、以及
`WorldGenRegion.setBlock` 里四个方块的 `getPostProcessPos`（棕 / 红蘑菇记自己，灵魂沙 /
岩浆块记上面一格；`TreeFeature` 的 `flags=19` 跳过这一步，所以单独走 `set_tree_block`）。
`gen-world --through features` 的 `compare_post_processing` 逐段比 packed short，
`--all-features --seeds 6 --chunks 36 --salt 1|7` 各 216 中心 / 11 万条标记 0 不一致；
比较器单测覆盖漏一条、给错一条、顺序不同三种改坏。

结构件按字节码分三条写路径：`StructurePiece.placeBlock` / `generateBox`（`flags=2`：
写后按 `SHAPE_CHECK_BLOCKS`——各种栅栏、火把、梯子、铁栏杆——记标记，并照常跑
`getPostProcessPos`）；`StructureTemplate.placeInWorld`（`flags=820`，含 bit 16，两样都
不记；jigsaw 模板和林地府邸走这条）；结构件里直接 `level.setBlock(pos, s, 2)` 的写
（矿井 `fillPillarDownOrChainUp` 的栅栏：不记 `SHAPE_CHECK_BLOCKS`，但跑
`getPostProcessPos`）。带结构模式的比较已打开：`structure-e2e` 60 个查询 33836 条
0 不一致，`gen-world ... --structures --break-shape-check` 关掉结构件标记时
`(42,-17,22)` 沼泽小屋报出缺条目。

**完工表的组装。** 官方 `WorldGenRegion.markPosForPostProcessing` 把标记记进坐标所属的
区块，所以区块 C 的完工表 = C 的地形标记（doFill / 地表）+ 9 个中心各自 `features` 时
记进 C 的标记。`FeatureRun` 按目标格保存本次运行**新记**的标记，`FeatureWrites.marks`
和方块增量一起带到组装；`merge_feature_writes` 把它们追加在快照表（地形标记，或读盘
恢复的表）之后。来源顺序和方块合并一样固定：中心先，然后 slot 升序。组内保持调用
顺序和重复。Director 正常完工、`disk_after_features` 续跑和 `resume_replay` 都走这一个
函数。官方跨中心的先后取决于调度，本身不确定；Bamboo 取这个约定顺序，每段的多重
集合与官方相同。之前交付盒子只合方块，完工表只剩地形标记。

对拍：`feature-merge --orders isolated [--structures]` 让官方每个中心在干净 3×3 上跑完后
交回它新记进目标的标记，按约定顺序拼成基准，逐段逐项比 Director 交付盒子里的表、
写盘再读回的表和每个来源的标记。无结构 3 目标 960 条、带结构 7 目标（含沼泽小屋和
`(42,-155,96)`）3766 条，0 不一致；`--break-drop-neighbor-marks DX DZ` 只丢一个邻居的
标记时报出差异。`resume-world` 的官方 FULL 表取同一份 9 中心基准，读盘恢复、续跑追加，
两组 0 不一致；`--break-post-processing` 两处改坏（读回丢表、续跑替换代替追加）都能
报出。

**完工后处理（`LevelChunk.postProcessGeneration`）。** 官方在 `ChunkMap.prepareTickingChunk`
里等区块的加载等级跨入 `BLOCK_TICKING`、半径 1 的区块都到 `FULL`，然后在主线程上依次做
`LevelChunk.postProcessGeneration`、`ServerLevel.startTickingChunk`，最后才
`onChunkReadyToSend`。触发只看加载等级，不看模拟等级。`postProcessGeneration` 按段、
段内按表的顺序逐条处理。每条先读原状态：流体非空就 `FluidState.tick`；然后仍按原状态
分派，`LiquidBlock` 走 `BlockState.tick`，其余走 `Block.updateFromNeighbourShapes`，结果
变了就 `ServerLevel.setBlock(pos, s, 276)`。各段处理完就清空。之后把
`pendingBlockEntities` 逐个转正，最后跑 `UpgradeData.upgrade`。276 = 4 + 16 + 256：
4 是不通知客户端，16 是不再递归做形状更新，256 是不触发旧方块实体移除的副作用；
没有 1 和 2，但高度图、光照和 `onPlace` 照常。流体 tick 可以写到相邻区块、排流体刻；
`LiquidBlock.tick` 可以往上更新气泡柱。

Bamboo 的对应设计如下。

- **时机。** `TickLevels` 另外维护一组只看加载等级的状态：加载等级 ≤ 32、周围 8 个区块
  都已交付时进「待处理」。拥有这个区块的岛线程在交付之后、光照和计划刻之前调
  `generation_post_process::prepare_ticking_chunks`，做完才进「可发送」。跌出这一条件时
  两边都清掉。`send_chunks` 只发可发送的区块，所以先处理、后发包，客户端看不到没连好的
  栅栏。玩家视距内、模拟距离外的区块也会走到这一步，所以没有复用要求模拟等级的方块
  逻辑集合。新生成的区块和读盘的区块走同一条路。
- **处理本身。** 逐条走方块运行时的 `post_process_generation_at`，派发和 276 的语义照上面
  一一对应，流体和液体方块 tick 排的计划刻进岛的计划刻队列。`pendingBlockEntities` 在
  Bamboo 里没有单独的一步：方块实体在读盘或完工组装时就建好了。`UpgradeData` 只出现在
  旧版本存档里，Bamboo 只读同版本存档，所以也没有这一步。
- **岛和线程。** 半径 1 的邻居都已交付，读写的格子就都在同一个岛上：岛拆分要求两部分的
  已交付区块至少隔开 3 个区块。待处理集合按坐标升序，所以齐步、精确和并行模式下处理
  顺序相同。热路径上没有锁，也没有全局等待；改坏开关只是一个原子读。
- **存档。** 处理完清表并标脏，存档里的表随之变空。如果老存档的 full 区块还留着表，
  它下次变成可运行时会从存档元数据里读出这张表补做。不到可运行的 full 区块（视距边缘）
  照常带着表存盘。
- **方块实体。** 地物和结构写下的方块实体 NBT 按目标区块分开，跟方块增量一起带到组装：
  每格取赢得该格方块的那个来源的方块实体。`build_region_column` 补上 `id` 和坐标后，
  走和读盘相同的 `install_block_entities`。之前组装只传方块，结构里的箱子、发射器、宝库、
  刷怪笼等方块实体在游戏里已能按结构模板装配并读回（见 README「刷怪笼」「宝库」两节）。
  `StructureTemplate.placeInWorld` 对每个 `RandomizableContainer` 都取一次 `nextLong`，
  不管有没有 `LootTable`；之前漏了没有战利品表的容器，后面的种子都错了一位。

对拍：`post-process` 把 Director 交付的 `FULL` 3×3（还没做后处理）原样交给
`BlockOracle.java --post-process`，在假世界里对中心区块调真实的 `postProcessGeneration`。
游戏侧把同一个中心升进 `BLOCK_TICKING`，然后两边逐格比整个 3×3、全高度的改动和新排的
计划刻（坐标、类型、ID、延迟、优先级）。同时检查三件事：处理前不可发送；处理后交付盒子
和写盘读回的表都是空的；官方处理期间没取世界随机数。默认 10 个目标：沼泽小屋
`(42,-17,22)`、`(42,-155,96)`、试炼密室 `(42,17,7)` 和 `(42,16,6)`、平原村庄
`(42,-383,-289)`、要塞 `(42,-121,96)`、沙漠神殿 `(42,-375,-22)`，以及无结构的含水层
区块 `(2026,±2,±2)`、`(2026,0,0)`。共 2426 条，其中 568 条带流体；官方 14 处改动、72 个
计划刻，0 不一致。三处改坏都能报出：`--break-skip-fluid`（漏处理带流体的一类）、
`--break-keep-table`（处理后不清表）、`--break-send-early`（发包早于处理）。
`feature-merge --orders isolated --structures` 另外比交付存档里的 `block_entities` 和官方
9 个隔离中心的结果，36 条 0 不一致；`--break-drop-block-entities` 报 32 处。
`mc-bamboo-server` 的 `tests/worldgen.rs` 让玩家进种子 42 的普通世界、传送到沼泽小屋：
收到的区块包里栅栏已经连好。之后用 `setblock ... strict` 把栅栏改回不连，退出重进、
重启服务端都不会再连回去；`KeepTable` 改坏时这条测试失败。

### 生成期的计划刻（`ProtoChunkTicks`）

官方在 FEATURES 阶段把计划刻记进目标 `ProtoChunk`，区块变成 `LevelChunk` 时用
`unpackTicks` 接走，能 tick 之后泉水、岩浆才开始流。`ProtoChunkTicks.schedule` 存的
`SavedTick` 延迟恒为 0，同一格同一种只留先到的一条；生成期排的优先级都是 `NORMAL`。
Bamboo 照着做：`FeatureWorld` 把计划刻记在 `feature::ticks::GeneratedTick` 里，`FeatureRun`
按目标区块分给 9 个来源，`merge_feature_writes` 和方块增量用同一个来源先后追加，
`build_region_column` 装进 `RegionColumn.ticks`，进岛后和读盘的计划刻走同一条路。没流完就
卸载的区块照常把剩下的刻写进 `fluid_ticks` / `block_ticks`。未完成的区块不把这些刻写盘：
续跑时重算 `features`，重新得到同一批；盘上原有的刻在前，新得到的接在后面。

levelgen 里会排计划刻的地方全部查过一遍：

| 官方代码 | 排什么 | Bamboo |
|---|---|---|
| `SpringFeature.place` | 泉眼的流体刻 | 照排 |
| `StructurePiece.placeBlock` | 写完后这一格有流体就排（海底神殿、沉船等的水，要塞的岩浆） | 照排 |
| `NetherFortressPieces$CastleEntrance` | 入口岩浆再排一次 | 与上一条重复，去重后只有一条 |
| `GeodeFeature.place` | 裂缝格六邻的流体 | 照排 |
| `StructureTemplate.placeInWorld` | 含水格的排水刻；`knownShape` 为假时整块模板的形状更新（化石、模板地物、沉船等） | 照排 |
| `TreeFeature` → `updateShapeAtEdge` | 树边上的沙、水等邻格，含水树叶的水 | 照排 |
| 同上，树叶的 `distance` 重算 | 一棵树几十条 | 不排，见下 |
| `SimpleBlockFeature`（`schedule_tick`） | 苍白花园的闭眼花 | 照排 |
| `LakeFeature.place` | 给挖空的洞穴空气排方块刻 | 不排，空气没有 tick |
| `WorldGenRegion.setBlock` | 不跑 `onPlace`，所以没有 `onPlace` 里排的刻 | 同官方 |
| `Blender`、`UpgradeData` | 旧版本存档的升级 | 不做，只读同版本存档 |

两处故意和官方不同，玩家看不出区别：

- **执行起来一定什么也不改的刻不交付**（`feature::ticks::is_idle`）。水源的下面和四邻都是
  同种水源或挡得住水的方块、沙下面有支撑、方块或流体已经被后面的写入换掉，这几种在中心跑完时
  就能判定。海底神殿一个区块要写几千格水，留下的只有边缘几格。邻格在别的区块里又是实心的，
  可能还会被别的中心改掉，所以照留。
- **普通树叶不排**。官方给每棵树的外层叶子各排一刻重算 `distance`，主世界平均每个区块近百条，森林里
  更多。`TreeFeature.updateLeaves` 刚算过同一个值，只有挨着另一棵树的叶子会变小一点，而只有 7 会让树叶
  腐烂。数过 400 个实际生成的主世界区块、10.5 万片自然树叶：存着 7 而近处其实有树干、会误腐烂的一片也没有；
  反过来，按现在的方块重算应当腐烂、这里却留着的有 3 片。旁边的方块一变动，叶子也会自己重算。

对拍：`gen-world --through features` 除了方块，还把每个中心排下的计划刻按先后和官方
`ProtoChunk` 的 `block_ticks` / `fluid_ticks` 逐条比；判定没有动作的刻逐条真的执行一遍，
确认既不改方块也不再排刻。`--break-ticks` 丢掉一条作改坏确认，能报出来。下面这些都是 0 不一致：

| 样本 | 官方排的（流体 / 方块 / 树叶） | 交付的（流体 / 方块） |
|---|---:|---:|
| 主世界 216 个区块（6 个种子，salt 7） | 38 / 2 / 19,112 | 32 / 0 |
| 同上，带结构 | 220 / 176 / 19,112 | 32 / 11 |
| 大型生物群系，216 个 | 91 / 3 / 20,606 | 35 / 0 |
| 放大化，216 个 | 33 / 2 / 13,489 | 28 / 0 |
| `structure-e2e`，62 个有结构的区块 | 2,467 / 306 / 5,596 | 353 / 17 |
| 只放晶洞，1,800 个区块 | 387 / 0 / 0 | 88 / 0 |
| 下界 36 个区块 | 248 / 0 / 0 | 60 / 0 |
| 只放结构，下界要塞周围 225 个区块 | 2,144 / 0 / 0 | 535 / 0 |
| 末地 36 个区块，带和不带结构 | 0 | 0 |

已经生成过的区块不会补：它们存盘时就没有这些刻，泉眼仍要等旁边的方块变动才会流。

`pale_moss`：`Decorator::parse` 接 `minecraft:pale_moss`，`TreeFeature::place` 经
`place_leaf` 接一个 `Recursion` 上下文，用 `place_placed` 直接放 configured
`minecraft:pale_moss_patch`（官方 `lambda$place$1` 是 `Feature.place`，没有修饰器链），
再按 `addMossHanger` 挂苍白悬挂苔藓。`TreeConfig::parse` 里 `pale_oak is_none()` 的
单测已撤掉，改断言 `is_some()`；`feature-e2e.sh` 加了 salt 1 苍郁花园坐标的
`minecraft:vegetation_patch` case（69 候选 / 18 改坏格 / 18 不一致，PASS）。

### 各阶段耗时与生成能否跟上飞行

`cargo run --release -p mc-bamboo-worldgen --example chunk_timing` 量的是纯函数
（见「耗时」表）：NOISE 3.53 ms、SURFACE 15.99 ms、CARVERS 17.47 ms，一个区块到
CARVERS 约 37 ms（release，不含建 `Generator`、不含 `ChunkColumn` 组装）。
`gen-world` 的 release 实跑：每区块额外要做 `PalettedContainer` 重打包和
`Chunk::from_sections` 重算 4 张高度图，量到约 40 ms/区块量级。

飞行的压测本轮**实跑了一次**：release 构建 `bamboo` + `bamboo-loadtest`，临时目录里
`server.properties` 写 `level-type=minecraft:normal`、`level-seed=0`、视距 8、离线，
`BAMBOO_PROFILE=10`，6 个假玩家 `--pattern fly --layout spread --duration 30 --ramp 5`。
16 核机器上 `default_staged_worker_threads() = min(4, 核数/2) = 4`，每线程一个
`Generator`；客户端 6/6 连上、0 登录失败、0 掉线，平均收到 ~64 区块/秒。剖析器三份
10 秒报告（各 201 tick）的关键数字：

| 指标 | 第 1 份 | 第 2 份（稳态飞行） | 第 3 份 |
|---|---|---|---|
| `tick_total` p50 / p95 / max (ms) | 0.123 / 1.311 / 2.183 | 1.180 / 1.704 / 2.204 | 0.983 / 2.097 / 8.350 |
| `tick_start_lateness` p95 (ms) | 134.218 | 0.492 | 8.389 |
| `compute_in_flight` 平均 / max | 7.7 / 16 | 16 / 16 | 1.4 / 16 |
| `compute_backlog` 平均 / max | 190 / 436 | 155 / 328 | 1.7 / 29 |
| `chunks_delivered` 平均/刻 | 0.54 | 1.51 | 0.46 |
| `chunk_latency_us` p50 | 0.85 s | 5.77 s | 12.6 s |
| `skipped_catch_ups` | 0 | 0 | 0 |

**结论：生成没有把世界线程的 tick 拖慢。** `tick_total` 全程 p50 0.12–1.18 ms、
p95 1.3–2.1 ms、最坏一份 max 8.35 ms，远低于 20 TPS 的 50 ms 预算；生成在计算池里，
世界线程只收 `TaskId` 排好序的回执，和 `docs/design.md`「世界线程从不等待 IO」一致。
第 1 份 `tick_start_lateness` p95 134 ms 是整机高负载下的调度抖动，不是世界线程自己的
耗时（同期 `tick_total` 只有 0.12 ms）。

**但吞吐跟不上**：`compute_in_flight` 在稳态钉在 16（= 4 线程 × 每线程队列 4，
见 `docs/profiling.md` 第 2 节），`compute_backlog` 峰值 436、稳态 144–328，
`chunk_latency` p50 从 0.85 s 涨到 5.8 s 再到 12.6 s。也就是说 6 个飞行玩家 + 视距 8
下，4 线程来不及交付区块，玩家会明显感到区块迟到；瓶颈是计算池吞吐，不是世界线程。

**旧版计算池默认线程数建议**：保留 `min(4, 核数/2) = 4` 作为默认。实测它把世界线程
稳稳压在 ~1 ms/tick，已经达成「不拖慢 tick」这个首要目标；本机 ~34 ms/区块、4 线程
理论约 120 区块/秒，但已被 6 名飞行玩家打满，再加线程会线性增加常驻内存
（当时每线程一份 `Generator`；解析好的 `Worldgen` 和编译好的 `Generator` 现在都全进程
共用一份，见 `docs/profiling.md` §20.6），而这台 31 GB 机器当时已用到 97%。期望更多
玩家同时在噪声世界飞行、且内存宽裕的部署，再显式把 `chunk_worker_threads` 提到 8，
以 `compute_backlog` 不再持续增长、`chunk_latency` 回落到亚秒为准；**不要**因为这次
测到 backlog 就调高默认值。等地物/结构/光照接进来（每区块更贵）后必须重跑本压测
再评估线程数。（这是当时那版按线程各存一份 CARVERS 缓存的旧数字；缓存后来改成
全进程共用一份、256 MiB 封顶，8 线程跑 3364 个中心的 RSS 峰值从 4882 MB 降到
2042 MB，见 `performance-optimizations.md` 第 12 节，现行版本的飞行压测见下节。）

### 六人飞行与默认计算池复测

2026-12-13 在 14 个逻辑核的机器上，每轮从新的 `normal` 世界开始。种子 0，本地离线登录，
飞行假玩家需要 `allow-flight=true`。6 人分散飞行 30 秒，5 秒内依次登录，均为 6/6 成功、0 掉线。
没有另加干扰进程。视距和模拟距离均取默认的 10，A 显式设 4 条区块线程，B 保留默认值 0。
线程列表确认自动配置起了 13 条，基础优先级为 31，主控和岛线程为 46。

每 10 秒报告一次，三列数字依次对应三个报告窗口。`compute_backlog` 统计等着派到计算池的任务，
一个区块可能有多项任务。`chunk_latency_us` 从区块进入玩家待发送集合计到写入出站缓冲。
整刻从逐刻日志取分位数，剔除最后的停服存盘刻。

| 轮次 | 开跑负载 | 积压峰值 | 区块发送延迟 p50 µs | 六人合计区块/秒 | 整刻 p99 / 最长 ms |
|---|---:|---:|---:|---:|---:|
| A | 33.78 | 609 / 129 / 135 | 1703936 / 3670016 / 3670016 | 147.57 | 6.35 / 7.78 |
| B | 27.50 | 573 / 99 / 95 | 49152 / 640 / 1835008 | 257.65 | 12.20 / 22.04 |
| A | 24.72 | 620 / 141 / 138 | 1310720 / 3932160 / 3932160 | 135.90 | 5.54 / 8.42 |
| B | 33.37 | 578 / 93 / 95 | 49152 / 1310720 / 2097152 | 243.20 | 11.53 / 22.75 |

四轮都没有超过 50 ms 的正常刻。自动配置的两轮在最后一个窗口仍平均积压 75.490、68.955 项，
区块发送延迟 p50 为 1.835、2.097 秒。区块吞吐更高，整刻 p99 也随之升高。

另把视距改为旧测量的 8，各跑一轮。4 条线程与自动配置的开跑负载分别为 43.84、64.18，
峰值积压 426、395 项，最后一个窗口的发送延迟 p50 为 4194304、1835008 µs。
地物、结构和光照等工作量已变化，不能用历史的 436 项峰值单独推算线程数的影响。

### 六人飞行的每区块开销

在合并池内组装尾段、调整刷怪候选顺序后，沿用上面的种子、路线和默认视距，
重新交替测量 A（4 线程）和 B（自动 13 线程）。四轮均 6 人全部登录，无掉线，无超过 50 ms 的正常刻。
下表每格中的三个窗口各 10 秒。吞吐取六个连接每秒收到的区块数之和的均值。

| 轮次 | 开跑负载 | 积压峰值（任务） | 发送延迟 p50 µs | 收到区块/秒 | 整刻 p99 / 最长 ms |
|---|---:|---:|---:|---:|---:|
| A1 | 92.81 | 609 / 131 / 130 | 1048576 / 3932160 / 4194304 | 130.74 | 5.45 / 16.01 |
| B1 | 70.65 | 573 / 92 / 93 | 49152 / 524288 / 2883584 | 229.90 | 10.50 / 17.08 |
| A2 | 84.02 | 609 / 136 / 131 | 1703936 / 3932160 / 3932160 | 130.57 | 6.59 / 15.65 |
| B2 | 61.53 | 576 / 68 / 68 | 147456 / 1310720 / 2621440 | 203.97 | 9.81 / 20.56 |

**积压主要发生在生成和光照。** B1、B2 的第二个窗口平均有 52.000、51.610 项任务在计算池中，
上限为 52。两轮从生成到预编码共消耗 170.068、156.495 线程 CPU 秒，其中 `Features`
占 71.874%、70.319%，光照（含装光）占 23.633%、24.972%。压缩每份约 0.22 ms，
岛内选批、成帧和入队合计不到 0.007 ms。应先分析 `Features` 和 `Light` 任务内部。
本次只测任务边界，无法将阶段内等待、被抢占和缓存开销分开。

每格为平均线程 CPU / 墙钟，单位 µs。临时在计算任务、岛线程和连接线程的对应调用前后
读取线程 CPU 时钟和单调时钟，累计到关服存盘前。每个阶段按实际执行次数除，含已经跑完但
稍后失效的工作。累计墙钟包含调度等待，各线程可重叠，不能相加当作一次请求的延迟。

| 阶段 | A1 | B1 | A2 | B2 |
|---|---:|---:|---:|---:|
| 结构起点、引用和群系摊销 | 5.90 / 7.68 | 5.11 / 12.43 | 5.20 / 8.81 | 5.65 / 13.06 |
| Terrain | 281.53 / 1441.71 | 396.14 / 3355.38 | 283.02 / 1738.71 | 407.57 / 3623.87 |
| Features | 16456.04 / 28788.10 | 22711.95 / 51851.41 | 16699.05 / 27099.02 | 21856.32 / 58331.95 |
| Light | 5610.87 / 6401.04 | 7549.60 / 11209.30 | 5710.39 / 6176.90 | 7916.35 / 12999.27 |
| 装光 | 0.90 / 1.24 | 0.96 / 1.51 | 0.86 / 1.28 | 1.04 / 1.97 |
| 组装（扣装光） | 923.10 / 1053.21 | 1016.75 / 1367.09 | 924.26 / 973.19 | 1061.48 / 1611.55 |
| 其中生成期刷怪 | 20.49 / 23.68 | 20.25 / 29.63 | 19.09 / 19.56 | 22.18 / 27.36 |
| 预编码 | 13.16 / 13.91 | 14.32 / 23.65 | 12.36 / 13.21 | 14.87 / 25.52 |
| 存盘编码 | 92.88 / 139.83 | 115.56 / 150.38 | 86.77 / 88.27 | 73.43 / 73.59 |
| 成帧 | 3.63 / 3.74 | 2.84 / 2.95 | 3.53 / 3.63 | 3.73 / 3.83 |
| 入队 | 0.12 / 0.22 | 0.13 / 0.24 | 0.12 / 0.22 | 0.13 / 0.24 |
| 岛内发送合计 | 7.57 / 7.68 | 6.28 / 6.57 | 7.60 / 7.72 | 6.89 / 7.23 |
| 压缩 | 175.66 / 207.75 | 215.72 / 233.11 | 192.62 / 233.65 | 219.66 / 236.12 |
| 含区块批次写出（仅墙钟） | 8.54 | 6.65 | 9.06 | 6.28 |
| 生成到预编码摊销 | 23757.77 / 38540.59 | 32021.92 / 68593.60 | 24299.50 / 37116.21 | 31898.77 / 78330.54 |

- 地形、地物、光照按各阶段完成数计。四轮地形各 3202 / 5397 / 3348 / 5055，
  地物 3174 / 5382 / 3323 / 5035，光照 3107 / 5323 / 3238 / 4936。
  `Light` 计入初始化。组装含 `Spawn`、`Full` 和生成期刷怪，装光另计。
  首行与末行按完成组装的 3093 / 5311 / 3208 / 4906 块摊销，末行不含存盘或网络发送。
  存盘编码各 1096 / 1619 / 988 / 24 次，新地图没有读盘解码样本。
- 岛内发送合计包含选批、补包体、成帧和入队。连接线程另计共享帧压缩或命中缓存后复制，
  异步写出仅记含区块批次的墙钟，批内也可能有其他包。发送各项按 4053 / 6897 / 3917 / 6119
  份计，与六个连接实际收到的总数逐轮一致。一块可发给多名玩家。
- 开跑负载高于上次，飞行过程会受交付进度影响。这组数据用于定位积压，
  跨轮吞吐不能单独归因于某一项改动。

### 已有世界的读盘飞行

2026-12-14，同一台机器。先用种子 0 的 `normal` 世界生成出生区块 (-2, 0) 周围半径 52 的
11025 个区块并存盘，区块 NBT 原始字节合计 809500276（单块 61363–98630，中位 72140；
盘上 Zlib 后 3334–12189，中位 5813），另有 496 格实体和 210 格 POI。每轮复制一份开服，
6 人或 20 人分散飞行 16 秒，速度 33 格/秒，视距和模拟距离 10。飞过的全是已生成区块：
四轮的生成、组装和补光任务都是 0 次，光照只装回盘上的层并重算天空光源。

下表是优化前的拆账，每格为平均线程 CPU / 墙钟 µs，按该行自己的执行次数除。测法同上一节：
临时在各阶段前后读线程 CPU 时钟和单调时钟，插桩已移除。四轮开跑负载 34.79 / 34.44 / 39.91 /
45.22，读盘 4129 / 4017 / 5321 / 5448 块，整刻 p99 20.67 / 15.00 / 19.18 / 21.67 ms。

| 阶段 | 6 人 4 线程 | 6 人 13 线程 | 20 人 4 线程 | 20 人 13 线程 |
|---|---:|---:|---:|---:|
| 读一块的三份文件（IO 线程，含下两行） | 81.03 / 228.04 | 79.52 / 142.81 | 85.99 / 187.11 | 92.03 / 196.60 |
| 其中区域文件读取（每份） | 21.37 / 39.55 | 21.23 / 40.98 | 22.12 / 47.18 | 23.58 / 47.83 |
| 其中解压（每份） | 48.01 / 53.46 | 47.26 / 51.95 | 48.69 / 70.28 | 51.89 / 71.53 |
| 解码任务合计（计算池，含下面到 POI 各行） | 169.23 / 186.49 | 161.56 / 189.41 | 183.26 / 212.24 | 188.40 / 244.83 |
| NBT 解码 | 52.23 / 57.62 | 49.42 / 55.84 | 57.57 / 66.32 | 60.26 / 78.76 |
| 段标签转调色板 | 23.18 / 25.39 | 22.19 / 24.75 | 25.18 / 32.69 | 25.78 / 33.55 |
| 区块段构建 | 23.14 / 25.60 | 22.87 / 24.84 | 23.82 / 26.30 | 24.46 / 30.11 |
| 光照层装回 | 0.65 / 0.79 | 0.61 / 0.80 | 0.73 / 0.97 | 0.70 / 0.95 |
| 天空光源重算 | 9.81 / 10.71 | 10.14 / 11.30 | 9.86 / 11.12 | 10.45 / 13.48 |
| 高度图（取标签 + 装入） | 3.58 / 4.31 | 3.44 / 3.85 | 4.07 / 4.81 | 4.18 / 5.63 |
| 方块实体（定位 + 装入） | 3.59 / 4.21 | 3.09 / 3.55 | 3.91 / 4.62 | 4.13 / 5.34 |
| 实体 | 3.08 / 3.36 | 3.02 / 3.32 | 3.18 / 4.43 | 3.34 / 5.21 |
| 计划刻 | 0.24 / 0.39 | 0.23 / 0.37 | 0.29 / 0.45 | 0.29 / 0.52 |
| POI | 0.24 / 0.41 | 0.23 / 0.43 | 0.24 / 0.43 | 0.25 / 0.43 |
| 包体预编码（计算池） | 12.82 / 14.37 | 12.08 / 16.57 | 14.01 / 16.92 | 14.25 / 17.14 |
| 岛内交付 | 9.06 / 9.17 | 9.20 / 9.31 | 9.51 / 9.62 | 10.54 / 10.73 |
| 岛内补编包体（每次） | 16.25 / 16.61 | 15.96 / 16.20 | 15.38 / 16.48 | 16.50 / 16.81 |
| 连接压缩（每份新压缩） | 226.25 / 236.66 | 240.67 / 245.77 | 243.43 / 276.15 | 258.02 / 280.00 |
| 连接压缩（每次发送，含缓存命中） | 136.06 / 149.38 | 149.85 / 153.20 | 65.71 / 77.52 | 68.75 / 77.39 |

20 人 13 线程那一轮按线程 CPU 合计：连接压缩 1265.1 ms（4903 份新压缩、18494 次发送），
解码任务 1026.4 ms（NBT 328.3、段标签和段构建 273.8、天空光源 56.9），读文件 501.4 ms
（解压 301.9），预编码 77.7 ms，岛内交付 57.4 ms。压缩已经是同一份帧只压一次、6 级 Zlib，
剩下的是压缩本身。

池内预编码的包体大多没用上：四轮岛上又补编了 2941 / 2854 / 4572 / 4560 次，占读盘块数的
71%–86%。区块先在视距外圈交付，那时还没有观察者，预编码的包体按「缓存里只留有人看的区块」
的规则被丢掉，玩家飞近后岛这一侧再编一遍，每次约 16 µs。20 人 13 线程那一轮补编合计
75.3 ms，岛线程合计 2498.7 ms。

现在这份包体留到第一次发送（`chunk_encoding/cache.rs`）：交付时有没有观察者都放进岛的
包体缓存；帧做好就丢掉包体（帧里已经是同一份字节），所以缓存里留下的基本都是还没发过的
区块；包体合计仍以 64 MiB 封顶，满了按放入先后淘汰最早的。区块改过就按版本号作废、当场
重编；卸载、重新交付、拆岛、合岛时跟着丢掉，不搬。本刻并行补编的包体只用来做这一刻的帧，
不再进缓存。在飞过的地图上（下面「玩过的地图」那张）20 人飞 20 秒、带计数的构建：交付时
带预编码包体 7862 块，其中 7514 块当时没人看；做帧 6738 次，6274 次直接用留着的包体，
另有 151 次因为区块改过而重编；岛上现编 419 块、并行补编 45 块（改前同样负载是
300 + 5617 块）；缓存峰值 1426 条、47.9 MB，没有发生淘汰。每次命中都另外现编一份逐字节
比较，6274 次全部相同。

同一张图、13 线程、20 人飞 20 秒，改前 / 改后 / 改前 / 改后：

| 指标 | 飞过的地图 | 新地图（30 秒） |
|---|---|---|
| 开跑负载 | 47.27 / 39.29 / 32.15 / 27.62 | 22.03 / 38.47 / 56.41 / 47.59 |
| 收到区块/秒 | 1099 / 1122 / 1180 / 1034 | 598 / 544 / 632 / 592 |
| 岛上发送合计 ms | 78.2 / 48.7 / 74.3 / 50.1 | 98.7 / 88.0 / 104.9 / 91.9 |
| 其中补编包体 ms | 33.3 / 4.8 / 32.3 / 5.2 | 26.1 / 13.9 / 28.5 / 18.8 |
| 其中组帧 ms | 13.8 / 18.4 / 12.4 / 17.8 | 7.4 / 8.2 / 9.0 / 10.4 |
| 岛线程 CPU ms | 3199.4 / 2885.8 / 3090.6 / 2984.4 | 4089.5 / 2964.9 / 4367.2 / 4196.4 |
| 整刻 p99 ms | 20.02 / 18.53 / 20.55 / 17.93 | 14.26 / 11.63 / 15.56 / 14.74 |
| 进程峰值内存 MB | 987.4 / 958.3 / 1004.5 / 913.0 | 1334.1 / 1128.5 / 1402.9 / 1288.4 |

岛上发送在飞过的地图上少了约 35%，新地图上约 11%（新地图交付时多半要补光照，包体作废的多）。
组帧多出的几毫秒是做完帧顺手释放包体。岛线程 CPU 和 p99 的差别里还混着随机刻和实体的
波动，发送本身只占岛上 1%–2%。峰值内存没有涨：改前包体做成帧以后仍留在缓存里，64 MiB
常常是满的。

按这个顺序做了六处，都不改盘上和线上的字节。固定负载是从这张地图按坐标每隔 13 块取的
849 块，单进程顺序跑 3 遍，量进程退休指令数和分配；每轮把存盘容器、区块包体、压缩帧重新
编码，三个 SHA-256 始终等于改动前的 `4d3965d3…`、`151c16e7…`、`8a077e75…`。数字按
旧 / 新 / 旧 / 新排列，墙钟在高负载下波动大，没有据此下结论。

| 改动 | 量的范围 | 指令数 | 分配次数 |
|---|---|---|---|
| 区域格子从切片直接解压，输出按压缩长度预留（上限 96 KiB） | 解压 | 1085713990 / 960771732 / 1062242099 / 960424847 | 40176 / 5217 / 40176 / 5217 |
| 复合标签里连续的叶字段不挂起父帧 | NBT 解码 | 1375067698 / 1313480328 / 1371745040 / 1308836903 | 1878090 / 1812738 / 1878090 / 1812738 |
| 读盘容器借用三段、回执交还原缓冲 | 拆包到回执 | 4410099453 / 4295060422 / 4416502552 / 4295402644 | 2709705 / 2699364 / 2709705 / 2699364 |
| 压缩结果直接追加进帧批 | 共享帧压缩 | 5923693656 / 5919549288 / 5924153414 / 5917832717 | 15282 / 10188 / 15282 / 10188 |
| 存盘调色板首见映射跳过重复字、集齐即停 | 整柱存盘 | 2923309618 / 2487977414 / 2909318486 / 2469639843 | 2588094 / 2588094 / 2588094 / 2588094 |
| 存盘直接读原柱的段和光照，不再拍第二份快照 | 整柱存盘 | 2461441993 / 2187630201 / 2478804089 / 2193737622 | 2588094 / 2213343 / 2588094 / 2213343 |

容器借用那一项的请求字节是 2416846983 / 1671190482 / 2416846983 / 1671190482。

**最长的刻不在读盘，而在自然刷怪重算结构起点。** 四轮最长刻 50.13 / 50.12 / 49.74 /
49.66 ms，其中自然刷怪占 37–49 ms：位置所在区块引用了试炼密室，起点区块不在岛上，
岛线程按种子重算那个拼图起点。现在读盘解码引用它的区块时，计算线程先把带刷怪覆盖的结构的
外部起点算进全进程共享的起点表（每块最多 4 个，只看半径 8 内）；同一个起点只由一个任务算，
别的解码任务不排队；岛问到正在算的起点时不等，这一次回退群系表、不记索引。13 线程、
旧 / 新 / 旧 / 新：

| 指标 | 6 人 | 20 人 |
|---|---|---|
| 开跑负载 | 17.76 / 12.34 / 29.62 / 28.73 | 28.42 / 52.68 / 83.16 / 63.72 |
| 最长刻 ms | 50.13 / 16.97 / 49.18 / 21.37 | 50.00 / 36.02 / 46.57 / 34.66 |
| 随机刻阶段（含自然刷怪）最长 ms | 47.12 / 7.81 / 49.83 / 7.67 | 40.17 / 8.67 / 38.78 / 8.66 |
| 该阶段超过 15 ms 的刻数 | 3 / 0 / 2 / 0 | 1 / 0 / 1 / 0 |
| 整刻 p99 ms | 14.70 / 13.28 / 16.34 / 12.94 | 25.14 / 21.25 / 18.79 / 18.96 |
| 收到区块/秒 | 321.25 / 352.19 / 355.12 / 320.31 | 1136.31 / 1130.12 / 1209.06 / 1158.06 |

改后最长的是收尾时假玩家一起下线的那一刻（20 人两轮主控收包 22.70、19.73 ms）。剩下的
7–9 ms 是岛线程第一次用到世界生成状态时建线程本地采样器，每条岛线程只付一次。

**这张图生成后没跑过 tick，上面的飞行还带着一次性的存盘。** 区块第一次进入方块刻范围时
照官方 `postProcessGeneration` 消费 `PostProcessing` 表并标脏，所以每个新进范围的区块要
整柱存一次：20 人 13 线程一轮交付 5385 块、整柱存盘 4681 次，岛线程存盘编码每刻均值
1.0–1.4 ms。1 人站着不动的对照里，头 79 刻每刻存 6.01 块；同一份存档再开一次服是 0.48 块。

在飞过一遍并存盘的副本上按同样路线重飞两轮（20 人 13 线程，开跑负载 59.61 / 70.75，
机器上同时有别的构建）：收到 799.31 / 1017.87 块/秒，整刻 p50 23.02 / 24.07 ms、p99
29.30 / 31.41 ms，首次飞行是 7.64 / 18.36 ms。副本里存着上一遍留下的生物，末段实体数
4100–4500，首次飞行结束时是 2814。岛每刻均值 14.75 / 18.64 ms，其中随机刻（含自然刷怪）
4.94 / 6.34、实体计算和提交 4.28 / 5.31、实体同步 1.11 / 1.56、存盘编码 1.84 / 2.27；
判脏候选 2400–2600 块，每刻 20 块的存盘上限一直占满。这两轮只有一份副本、路线相同，
是量级参考，不是对照测量：玩过的地图上岛的开销主要在实体和随机刻，读盘解码不是瓶颈。
两轮最长的一刻（49.98、50.39 ms）都是收尾时 20 个假玩家同一刻下线，主控收包 31.11、36.65 ms。

**飞过的地图上岛的前十热点。** 上面那份副本，20 人 13 线程飞 20 秒，第 6 秒起对进程采栈
10 秒（1 ms 一次，采栈用的构建只多了几处不内联）。岛线程有活的采样共 1392 次，按子树分：

| # | 热点 | 采样 | 占比 | 主要构成 |
|---|---|---|---|---|
| 1 | 实体刻 | 415 | 29.8% | 归 `perf-arch-leftovers` |
| 2 | 自然刷怪 | 382 | 27.4% | 逐区块找刷怪点 264（按位置挑点 164：抽刷怪表 42、能否生成 35、读方块 13；本地上限 21；附近玩家 14）；建刷怪状态 54（查群系 26、附近玩家 15）；刷怪顺序同步 20；区块能否 tick 实体 18 |
| 3 | 随机刻 | 237 | 17.0% | 选中的格子 115（读方块 48、草和菌丝蔓延 21）；区块循环本身 47；降水 19；随机刻段掩码 16 |
| 4 | 实体追踪同步 | 117 | 8.4% | 归 `perf-arch-leftovers` |
| 5 | 方块实体 | 60 | 4.3% | |
| 6 | 存盘编码 | 53 | 3.8% | 拍快照 20、编码 31 |
| 7 | 玩家状态（进度等） | 22 | 1.6% | |
| 8 | 方块计划刻 | 20 | 1.4% | |
| 9 | 区块发送 | 13 | 0.9% | 上面那项改完以后只剩组帧 |
| 10 | 区域请求、玩家移动 | 各 12 | 各 0.9% | |

随机刻读方块是对随机格子的一次调色板读取，主要是访存；剩下的
循环、段掩码和降水加起来不到岛的 6%，这轮不动。降水那 19 次里有 10 次是同一格的群系查了
两遍（结冰和积雪各要一份），合成一次要改方块世界的接口，收益不到 1%，记成候选。

自然刷怪里改了两处，结果逐位不变：
- 建刷怪状态时每刻给岛上每只生物查一次所在群系，只为取刷怪代价；官方数据里只有几个下界
  群系给恶魂、末影人、骷髅、炽足兽记了代价。现在哪个群系都没给它记代价的生物不查群系
  （`spawning::any_spawn_cost`），骷髅和末影人照旧查。
- 刷怪顺序的两张辅助表只按坐标单点查、从不遍历，换成区块哈希。

同一份副本、同样负载，改前 / 改后各采栈一次：建刷怪状态 72 → 34 次采样，其中查群系
33 → 4（剩下的是骷髅和末影人）；刷怪顺序同步 21 → 17。四对 A/B（改前 / 改后，第三、四对
先跑改后），机器上同时有别的构建，开跑负载 46–90：

| 指标 | 第 1 对 | 第 2 对 | 第 3 对 | 第 4 对 |
|---|---|---|---|---|
| 随机刻阶段（含自然刷怪）合计 ms | 1169.7 / 1264.8 | 1126.3 / 1117.2 | 1106.9 / 1044.0 | 1175.2 / 1127.5 |
| 岛线程 CPU ms | 3103.7 / 3245.4 | 3043.9 / 2997.9 | 2915.9 / 2854.8 | 3204.0 / 3001.3 |
| 整刻 p99 ms | 20.87 / 19.93 | 18.84 / 18.12 | 18.21 / 19.65 | 20.05 / 19.07 |

省下的约是岛的 1%–2%，在这样的负载下 A/B 分不出来，看采栈。

**逐区块找刷怪点、随机刻选中的格子。** 接着上面那张表的第 2、3 项。随机数的取数顺序和次数
都不变，缓存只存纯函数的结果；下面每个基准的 `signature`（跑完之后的世界随机种子加全部区块段
哈希）改前改后逐位相同。机器上一直有别的构建，开跑负载 15–120，时间只作参考，看被测进程退休的
指令数。

自然刷怪：
- 每个类别开头的 `canSpawnForCategoryLocal` 合成一张位掩码。每名玩家一个「哪些类别已满」的
  字节，加生物时置位；一个区块算一次「附近有人还没满」，这个区块刷出了生物才重算。没有上限的
  杂项类别一开始就算满。类别循环拆成 `for_each_open_category`，测试里用怪物那一轮把动物上限
  填满（数据包把动物放进怪物表就会这样），动物那一轮必须跳过。
- 附近玩家名单无分支地写。
- 刷怪路径上三处群系标签（减少水生环境生物、热带鱼任意高度、史莱姆地表）按标签集的 id 记住
  标签的下标，之后是一次位测试。内置标签在每份标签集里下标都不变，id 只对数据包自己加的标签
  有用，测试覆盖了这一种。
- 遮挡检查的形状求交先比外包盒，两边不相交时 `And` 直接为空。
- 刷怪顺序同步本来就按上一刻的名单增量改，不是每刻重建。试过刷怪前先把不能 tick 实体的区块
  筛掉，刷怪阶段计时基准多了 0.8% 指令，没有留。每刻重建的只剩刷怪状态（数一遍生物），官方
  也是每刻重建，这轮不动。

随机刻：
- 一个区块段里一格都没跑随机刻时，世界没变，不再重查随机刻段掩码。
- 段循环和单格那一步强制内联进区块循环，每格少两次调用。
- 草和菌丝蔓延对目标泥土上方那格只读一次；官方给 `canStayAlive`、水的判定和
  `isSnowySetting` 各读一遍，中间没有写。
- 降水的两份天气事实共用一次群系查找（`Level::precipitation_facts_pair`，缺省是两次查找）。
- 试过一段先挑四格再一起读（挑格的 `randValue` 只有区块循环取，可以提前挑），噪声地形上指令
  反而多了 16%：挑中的格子大多不随机刻，批量读的簿记比省下的等待多，没有留。

| 基准（指令数，两次） | 改前 | 改后 |
|---|---|---|
| 刷怪对 20 名玩家（500 只生物、1849 区块、300 刻） | 4.031e9 / 4.031e9 | 3.896e9 / 3.898e9（−3.4%） |
| 刷怪阶段计时（第 0 轮 320 刻） | 403.0M / 399.7M | 382.1M / 382.5M（−4.5%） |
| 噪声地形随机刻（半径 12、300 刻），其中段掩码和内联 | 242.6M / 240.1M | 231.6M / 230.5M（−4.3%） |
| 同上，降水成对 | 231.0M / 231.5M | 226.7M / 232.6M（第二次负载 66→81，同进程别的线程也计进去了） |
| 同上，合计 | 244.3M / 240.6M | 224.3M / 224.1M（−7.5%） |

飞行 A/B/A/B（20 人 13 线程，飞 25 秒；改前 / 改后 / 改前 / 改后；新地图每轮收到的区块
数差到两倍，随机刻的开销跟着走，只看飞过的地图）：

| 飞过的地图 | 岛线程 CPU ms | 整刻 p99 ms | 随机刻阶段（含自然刷怪）每刻均值 ms |
|---|---|---|---|
| 自然刷怪 | 4694.9 / 4641.0 / 4524.9 / 4452.3 | 25.29 / 25.93 / 24.65 / 25.09 | 3.524 / 3.515 / 3.604 / 3.434 |
| 随机刻 | 4747.3 / 4856.3 / 4863.8 / 5189.0 | 24.73 / 24.36 / 24.17 / 28.01 | 3.676 / 3.580 / 3.864 / 4.052 |
| 降水 | 4715.2 / 5100.1 / 4999.6 / 4709.8 | 24.45 / 26.18 / 25.06 / 24.63 | 3.533 / 3.802 / 3.896 / 3.533 |

改前和最终各采栈一次（飞过的地图，20 人飞 20 秒，第 6 秒起采 10 秒）：岛线程有活的采样
1395 / 1438 次，自然刷怪 24.8% / 25.2%，随机刻 15.8% / 15.6%。按基准折算，两项一起省的约是
岛的 1%–2%，在这样的负载下飞行和采栈都分不出来。

**共享起点表的淘汰不改。** 表分 16 片、每片 2048 条，满了按插入先后淘汰最早的。带计数的
构建、13 线程、20 人各飞 150 秒：

| 指标 | 新地图 | 飞过的地图（后半程飞出已探索的范围） |
|---|---|---|
| 算出的起点 | 145978 | 130367 |
| 插入时挤掉旧条目 | 113210（78%） | 97599（75%） |
| 其中带结构的 | 893 | 768 |
| 挤掉后又被要回来重算 | 6328（4.3%），带结构的 53 | 1895（1.5%），带结构的 7 |
| 重算耗时（计算线程合计） | 0.96 s | 0.21 s |
| 读盘时预热的起点 | 1 | 15 |
| 岛线程自己算起点 | 0 | 0 |

淘汰的条数多，但几乎都是没有结构的空起点；重算全在计算线程上，新地图那轮计算线程合计
1079 s，重算不到 0.1%。这两轮和飞过的地图上 20 秒那轮，岛线程一次都没有自己算起点：
预热到岛第一次问之间只有几秒，而这样的生成速度下一条起点要过约 30 秒才会被挤掉，岛问到
以后按区域记进自己的索引，不再回共享表。改成按最近使用或给预热的起点留位都换不来什么，
就不改了。

### 13 条区块线程下的整刻 p99

[六人飞行的每区块开销](#六人飞行的每区块开销)里 B（13 线程）的整刻 p99 约为 A（4 线程）的两倍。
查下来没有哪个阶段在抢主线程：
主控自己的线程 CPU 两种配置持平（每刻 p99 2.2–3.1 ms），岛线程墙钟减线程 CPU 的 p99 是
0.42–1.35 ms，13 线程并不更大。多出来的是岛每刻真的多做了事，13 线程交付的区块是 4 线程的
两到三倍，玩家周围装满得更快，要模拟的区块、实体和要存的新区块都跟着多。

新地图、种子 0、6 人飞 30 秒，按收到区块的速度排。「起点」是本轮开始时的构建，其余是
最终构建；两种线程数、两个构建交替跑，开跑负载 72–171（机器上还有别的任务）。

| 线程 | 构建 | 开跑负载 | 收到区块/秒 | 整刻 p50 / p99 ms | 岛每刻均值 ms | 随机刻 | 主控收交付 | 实体计算 | 存盘编码 |
|---:|---|---:|---:|---:|---:|---:|---:|---:|---:|
| 4 | 最终 | 72.53 | 69.23 | 1.74 / 6.84 | 1.28 | 0.35 | 0.30 | 0.20 | 0.15 |
| 4 | 最终 | 84.97 | 93.83 | 3.01 / 5.30 | 2.26 | 0.64 | 0.46 | 0.41 | 0.30 |
| 13 | 最终 | 76.48 | 112.10 | 2.83 / 5.34 | 2.10 | 0.59 | 0.46 | 0.34 | 0.32 |
| 13 | 起点 | 135.90 | 125.67 | 3.28 / 6.99 | 2.44 | 0.69 | 0.57 | 0.37 | 0.42 |
| 13 | 最终 | 170.71 | 152.17 | 4.01 / 8.80 | 3.23 | 0.87 | 0.77 | 0.56 | 0.55 |
| 13 | 最终 | 89.63 | 188.28 | 5.36 / 8.62 | 4.16 | 1.17 | 0.79 | 0.73 | 0.67 |
| 13 | 最终 | 115.00 | 212.27 | 6.44 / 11.67 | 5.08 | 1.42 | 0.96 | 0.88 | 0.86 |
| 13 | 起点 | 156.61 | 228.57 | 7.38 / 10.75 | 5.70 | 1.62 | 0.97 | 0.89 | 1.04 |

- 机器忙到 13 条线程只交付 112 块/秒的那一轮，整刻 p99 是 5.34 ms，和 4 线程的 5.30 ms
  一样。分位数跟着交付速度走，不跟着线程数走。
- 后四列是各阶段每刻均值 ms。随机刻含自然刷怪。存盘编码是岛在刻尾给新区块拍整柱快照，
  照官方 `saveChunksEagerly` 每刻最多 20 块；交付最快的三轮里它的每刻 p99 是 2.23、2.90、
  2.74 ms，是单项里最大的。最后两行交付速度相近，存盘编码均值最终构建 0.86 ms、起点构建
  1.04 ms。
- 20 人同样：4 线程两轮 178.17、256.29 块/秒，整刻 p99 5.09、5.72 ms；13 线程两轮
  610.63、554.77 块/秒，p99 14.56、14.45 ms。全部 12 轮没有超过 50 ms 的刻。

存盘编码还能再降的办法是把编码挪出岛线程：岛只拍一份拥有所有权的快照，编码交给计算池。
这要改快照的所有权和写出顺序（卸载存盘不能被更早的快照盖掉），本轮没做。能换回来的
上限可以从上面的日志直接算：把每一刻的整刻耗时减去同一刻的存盘编码再取分位数，交付
最快的四轮 6 人整刻 p99 是 8.62 → 7.34、8.80 → 7.38、11.67 → 9.93、10.75 → 9.69 ms，
20 人两轮是 14.56 → 13.51、14.45 → 13.44 ms。存盘编码占整刻耗时合计的 10%–16%，
而且拍快照本身还要留在岛上，实际只会更少；4 线程的 5 ms 靠它回不去。

### 真实 Director 流水线：每交付区块的计算池 CPU（2026-11-16）

`examples/director_pipeline_bench`（`World::new` + 强加载 5×5、交付 81 个区块，先在远处
暖池，计算池 CPU = 进程 CPU 减世界线程 CPU；详见 `performance-optimizations.md` 第 18 节）。
开结构，三轮中位数：

| 线程 | main：计算池 CPU / 交付区块 | 现状 | main：交付/秒 | 现状 |
|---:|---:|---:|---:|---:|
| 1 | 49.0 ms | 43.5 ms | 19.3 | 21.0 |
| 2 | 64.9 ms | 46.6 ms | 24.3 | 40.2 |
| 4 | 72.2 ms | 52.0 ms | 47.4 | 62.5 |
| 8 | 97.4 ms | 62.4 ms | 41.4 | 70.6 |

main 上 CPU 随线程数涨，是地物结果缓存按线程各存一份、同一个中心被不同线程各跑一遍；
现在全进程共享（每个中心一次）。地形缓存现算数等于 13×13 下界，`build_view` 的耗时
几乎全是替别人算地形。仍剩的一份重复是每个交付区块自己的 features 任务又跑一遍本中心
地物（约 6 ms），去掉它的设计在 `performance-optimizations.md` 18.6，等确认。另外每条计算线程第一次用时要建自己的
`SeededRouter`（`Worldgen`、结构状态、群系表和编译好的 `Generator` 已全进程共享），
约 1 s CPU，长跑服务器只付一次；`SeededRouter` 编译完会丢掉重写记忆，只留约 146 KB 采样器
（`docs/profiling.md` §20.6）。

### 分阶段、分高度带的耗时（`wg-perf`）

上面两节量的是「到某个阶段为止」的累计和纯函数，`wg-perf` 量的是**一个区块从头到尾**的
每一段，以及噪声填充按 8 格一层的分布和每个 placed feature 的候选高度。

```bash
# 完整一轮：3 种子 × 5 群系（平原/森林/山地/海洋/丛林）× 8 区块，每个 3 遍取中位数
cargo build --release -p mc-bamboo-vanilla
./target/release/mc-bamboo-vanilla.exe wg-perf --seeds 3 --chunks 8 --repeat 3

# 只量主流程，辅助测量（高度分布、切割线对照、多线程）跳过
./target/release/mc-bamboo-vanilla.exe wg-perf --seeds 1 --chunks 20 \
    --skip-cut --skip-sky --skip-threads

# 换群系、减重复次数
./target/release/mc-bamboo-vanilla.exe wg-perf --biomes minecraft:desert,minecraft:taiga --repeat 2
```

`wg-perf` 不需要 Java，不读存档：它只调本 crate 的纯函数和 `mc-bamboo-game::worldgen` 的
组装。计量钩子在 `mc-bamboo-worldgen` 的 `perf` 特性下（`src/perf.rs`），**默认构建里全是
空操作**，生成结果和求值顺序都不变；`mc-bamboo-vanilla` 的 `oracle` 特性会打开它。
`--repeat` 控制每组重复次数（中位数），辅助测量在区块列表里等间隔抽最多 20 个。

它同时会用 `perf::Floors` 做两组**只用于计时**的对照实验，**这两组会改变生成结果**
（线下留空气、跳过线下地物候选），所以只在 `perf` 特性下存在：

- 噪声填充逐 8 格高度带的耗时（从每个带边界整列差分得到）；
- 只生成切割线（`OCEAN_FLOOR_WG` 最小值减 24、对齐到 16）以上，相对完整生成的比例。

一轮 600 区块（3 种子 × 10 群系 × 20）× 3 遍的实测量级（Windows 16 核、release、机器本身
有别的负载）：`biomes` 5.9 ms、`doFill` 6.6 ms、`surface` 3.6 ms、`carvers` 2.2 ms、
`features` 14.0 ms、`light`（含把 3×3 装成光引擎 `Chunk`）32.4 ms、`assembly` 2.9 ms，
记录合计 70.5 ms/区块。其中 **27.2 ms 是「3×3 重打包」而不是光照算法本身**——这是当前
流水线里最大的一块，值得单独优化。详见 `reports/cb-wg-perf.md`。

这一块已经改掉：`light` 阶段改用 `generate_light_from_layers`，直接从快照的逐层方块建只给
光引擎用的段（`Chunk::for_light`：一次扫描建调色板、全空气段直接用空段、不算高度图和方块实体、
快照只共享 `Arc` 不复制），光照结果逐位不变。`wg-perf --light-compare` 在同一批区块上交替跑
新旧两条路径并逐段比较：96 个区块里旧路径 `light_view` + `light` 中位数 35.1 ms，新路径
11.3 ms；整块墙钟中位数约 40 ms/区块。详见 `reports/cb-wg-lightperf.md`。

The 3×3 repack is gone: the `light` stage now calls `generate_light_from_layers`,
which builds light-only sections straight from the snapshot layers. Light is
bit-identical; `wg-perf --light-compare` measured 35.1 → 11.3 ms (median, 96 chunks).

**整块生成再降一轮（2026-11-16，Apple M4 Pro、release、本机口径；Windows 那组 40 ms
不能直接和下面比）。** 这一节的基线是 `9495ddbb`（密度函数列特化、结构接入、feat-c、
e2e 合进 main 之后），所以 `noise_density` 已经比上一轮的数字低；本节的数字是
**把 9495ddbb 的二进制和合入本轮优化后的二进制在同一轮交替跑两轮**得到的
（`--skip-aux` 只跑主阶段表，3 种子 × 5 群系 × 8 区块 = 120 块、每块 3 遍取中位数）。

| 阶段（中位数 ms/区块） | 9495ddbb 1 | 本轮 1 | 9495ddbb 2 | 本轮 2 |
|---|---|---|---|---|
| biomes | 2.114 | 2.181 | 2.171 | 2.145 |
| noise_density | 1.523 | 1.585 | 1.549 | 1.557 |
| substance | 0.803 | 0.845 | 0.801 | 0.830 |
| surface | 2.151 | 2.274 | 2.187 | 2.191 |
| carver_mask | 0.992 | 1.058 | 1.015 | 1.027 |
| features | 3.481 | 3.831 | 3.667 | 3.705 |
| light | 5.993 | 4.454 | 6.431 | 4.263 |
| assembly | 1.637 | 0.823 | 1.641 | 0.806 |
| **墙钟合计** | **20.303** | **18.561** | **21.659** | **18.259** |

两边都用 `--aux 1` 跳过繁重的辅助测量，主表打印完即结束。**整块墙钟中位数降到
20 ms 以内**：这是上一节密度函数列特化（约 −1.4 ms）与本轮光照/组装优化
（`light` 约 −1.8 ms、`assembly` 约 −0.8 ms）叠加的结果，单靠本轮改不到 20 ms。
口径和每项的前后数字见 `docs/performance-optimizations.md` 第 13 节。

改动是：段调色板一次扫描批量打包（不再逐格 `set`）、生成期光照的段省掉重扫与
红石缓存哈希、四张 FINAL 高度图直接从已算好的 `GeneratedChunk.heightmaps` 打包、
群系名字按状态索引缓存。剩下的 `features` 约 3.7 ms、`light` 传播约 4.3 ms、
`biomes` 约 2.2 ms 还有空间。每一项都由 `chunkgen`（carvers / features）、
`gen-world --through features`、`structure-pipeline`、`gen-light` 多种子多 salt
证明 0 不一致，并故意改坏一次确认对拍能报出来。

**注意 `wg-perf` 不是玩家等的那个数**：工具由调用方给 3×3 视图，省掉了
`build_view`（9 个 CARVERS 地形）、结构起点/引用反查、`structure_starts` /
`structure_references` 两阶段、以及世界线程按来源固定先后合并写增量。真实 Director 路径
单线程分阶段实测约 44.6 ms/区块（terrain 8.0、`game_features` 30.6、light 5.5、
assembly 0.7），其中一度有 24 ms 是 `features` 每区块重新解析整份
`worldgen.json`。这一块已改成进程一份，并顺带省掉地物主循环里每个 placed feature
的 SHA-256 与线性查表、`prime_heightmaps` 的逐格四次谓词调用。三个口径
（`wg-perf` 18.5 ms、`game_features` 29.8 ms、并发压测 4/8 线程 52.5/70.2 ms）
的关系、多线程为什么单块变慢、以及撤销的尝试见
`docs/performance-optimizations.md` 第 15 节。带结构时另外发现两处「同一块地形
算了不止一遍」：`Beardifier` 非 `None` 的格子绕过了地形缓存、以及多线程同时
miss 同一键会各算一遍；两者都已修好，8 线程吞吐达到 4 线程的 2.27 倍（关结构）
/ 1.30 倍（开结构），见同文档第 17 节。`features` 的 3×3 视图在真实 Director
流水线里约 42–46% 来自 `terrain` 阶段快照，其余由 `neighbor_spills_into` 重算
（第 15.5 节），改这一处要动 Director 的任务结构，另行评估。

## 端到端逐类型对拍

地物分批合进 main 时，每一批各自用 `chunkgen --through features` 对拍过；那是
`mc-bamboo-worldgen::chunk::Generator::features` 的纯函数路径。这里补的是
**端到端**那一条：`gen-world --through features` 用 `ChunkgenOracle.java` 在 JVM 里
按官方 `applyBiomeDecoration` 生成 3×3 九宫格，Bamboo 侧调
`mc-bamboo-game::worldgen_features::game_features_with_mask`（Director 的 `features`
阶段用的同一份 `run_features`），逐格比九宫格。两个对拍不能互相替代。

### 命令

```bash
cargo build --release -p mc-bamboo-vanilla

# 全部 26 个可触发类型：每个类型干净跑 + 改坏确认
tools/mc-bamboo-vanilla/feature-e2e.sh

# 只跑一个类型
tools/mc-bamboo-vanilla/feature-e2e.sh minecraft:monster_room

# 手动复现某一行（以 monster_room 为例）
cargo run --release -q -p mc-bamboo-vanilla -- gen-world java \
    --through features --steps 3 --feature-types minecraft:monster_room \
    --seeds 1 --chunk 3 -1 --scan 5 --coverage
cargo run --release -q -p mc-bamboo-vanilla -- gen-world java \
    --through features --steps 3 --feature-types minecraft:monster_room \
    --seeds 1 --chunk 3 -1 --scan 5 --break-type minecraft:monster_room
```

`gen-world --through features` 新增的开关：

| 开关 | 作用 |
|---|---|
| `--feature-types IDS` / `--types IDS` | 逗号分隔的白名单，条目是 Feature 类型 ID 或 placed feature 注册名；Java 侧把不在白名单里的 `HolderSet` 换空，Bamboo 侧用同一规则收集 `(step, index)`，全局 index 与 `setFeatureSeed` 不变。不传时仍是旧的「只跑矿石」语义。 |
| `--all-features` | 不放白名单，跑全部 step 的全部地物。 |
| `--steps MASK` | 逗号分隔的 step 号；两边用同一掩码。 |
| `--scan N` | `--chunk X Z` 周围连续网格，稀有类型靠它找触发点。 |
| `--coverage` | 打印每个 Feature 类型交给 `Feature.place` 的候选次数（触发次数）。 |
| `--break-type KIND` | 改坏确认：只改该类型真正写过的方块，要求对拍报错。 |

逐类型的种子、区块、触发次数和改坏结果见
[`docs/worldgen-e2e-coverage.md`](worldgen-e2e-coverage.md)：28 个类型全部
「干净跑 0 不一致 + 改坏确认报不一致」，包含 `fossil` 和 `overlay`（沙漠水井）；
`root_system` 是官方 26.3 自身的死代码，不记作通过。单次扫描不超过 10 分钟。

### 修好的三处假绿

1. **`gen-world --through features` 硬编码 `--ore-only`。** 之前无论对拍哪种地物，
   Java 和 Bamboo 两边都只跑矿石，所以 `monster_room` 的「0 不一致」是假绿：改坏
   `MonsterRoomFeature` 不可能被看到。现在命令转发白名单，改坏确认在
   `--feature-types minecraft:monster_room --break-type minecraft:monster_room` 下
   报 1 处不一致（见覆盖报告）。
2. **调色板只解析默认状态。** CARVERS 阶段只有默认状态，但地物会放
   `water[level=1]`、`log[axis=y]`、楼梯、藤蔓等带属性的状态；`gen_world.rs` 原来
   把 `BlockState.toString()` 的属性全丢掉，和「只看方块名」等价，属性写错抓不到。
   地物路径现在走 `mc_bamboo_worldgen::feature::state::state_from_official_name`
   精确还原状态 ID。另外 `result.unsupported` 为真时直接报错，不再把「未移植分支」
   当成 0 不一致。
3. **`BiomeFilter` 用错了群系数据。** 字节码（`BiomeFilter.shouldPlace`、
   `LevelReader.getBiome` / `getNoiseBiome`、`WorldGenRegion` 构造 149–165）显示：
   `shouldPlace` 问的是 `PlacementContext.topFeature()` 和
   `WorldGenLevel.getBiome(BlockPos)`；后者是 `WorldGenRegion.biomeManager.getBiome(pos)`，
   而这个 `BiomeManager` 构造时传的 `BiomeResolver` 是 **region 自己**。
   `BiomeManager.getBiome` 先按 `obfuscateSeed(worldSeed)` 做八角 fiddled distance
   选中一个 quart 角，再走 `LevelReader.getNoiseBiome` 读 3×3 区块里 `BIOMES`
   阶段成批填好的 quart 格；只有落在 3×3 之外才回退 `getUncachedNoiseBiome()`
   单点重算气候。地表规则早就因为这个浮点顺序差异改成读格子（`biome_region.rs`），
   但 `feature/run.rs` 里的 `BiomeFilter` 回调仍用 `createUncachedResolver` 重算，
   Java oracle 的 `FeatureLevelHandler` 也把 `biomeManager` 建在 uncached resolver 上
   —— **两边一起错，所以对拍一直是 0 不一致**。

   现在 Java 侧让代理实现 `BiomeResolver`，`BiomeManager` 用它构造；Bamboo 侧
   `feature::run::features` 的 `biome_at` 先算 `fiddled_corner`，再用
   `feature::world::noise_biome_in` 读 `FeatureChunks.biomes` 的 3×3 格子，越界才回退
   `BiomeManager::noise_biome`。暴露场景是 seed 0、chunk `(255,-109)`：那里 quart 格
   与 uncached 气候在 y=-60 层有 200 个格点群系不同。故意把 Bamboo 改回 uncached
   路径后

   ```bash
   gen-world java --through features --seeds 5 --chunks 1 --salt 0 \
       --chunk 255 -109 --scan 5 \
       --feature-types minecraft:ore_dirt,minecraft:patch_grass_jungle,minecraft:freeze_top_layer
   ```

   报 2 处不一致（`(256,-109)` y=62 x=2 z=3/4），改回后 0。step 9
   （`VEGETAL_DECORATION`）的 `patch_grass_jungle` 一类地物正是靠这个修饰器在群系
   边界上被放行 / 杀掉，所以这一处影响所有带 `biome` 修饰器的 step 9 地物。

### 新加地物怎么照着用

1. 在 `tools/mc-bamboo-vanilla/feature-e2e.sh` 的 `CASES` 表加一行：
   `类型 ID|step 掩码|能触发它的种子与区块`。先用
   `gen-world ... --feature-types <ID> --coverage` 找触发次数不为 0 的坐标；
   触发次数为 0 就按 `docs/worldgen-features-plan.md` 里记录的定点或群系预设换坐标。
2. 跑 `tools/mc-bamboo-vanilla/feature-e2e.sh <ID>`，确认 `RESULT=PASS`
   （干净跑 0 不一致、改坏确认报不一致、改坏格数 > 0）。
3. 把类型、种子、区块、触发次数和改坏格数补进
   `docs/worldgen-e2e-coverage.md`；如果扫不出触发点，用 `javap -c -p` 查清
   触发条件，作为已知限制写进那一节，别把 0 不一致写成通过。
4. 最后跑一次 `tools/mc-bamboo-vanilla/feature-e2e.sh` 全量回归，以及
   `gen-world --through features --all-features --seeds 2 --chunks 8 --salt 7`
   的整步对拍（全部类型一起跑，仍应 0 不一致）。

### 带结构的整块端到端对拍

`gen-world --through features --structures`（或封装好的 `structure-e2e` 子命令）把
**开着结构**的整块生成也纳入对拍：Java 侧按官方 `createStructures` /
`createReferences` 造半径 9 的起点网格、用真实 `Beardifier` 跑 3×3 的 CARVERS、
再让 `shouldGenerateStructures()==true` 的 `StructureManager` 跑
`applyBiomeDecoration`；游戏侧 `game_features_with_mask` 打开
`generate_structures`，走 Director 的同一份 `build_view` + `run_features_filtered`。
默认无结构模式（`WorldOptions(seed,false,false)` + `Beardifier.EMPTY`）完全不变。

默认查询集从 50 个扩到 60 个结构区块，本轮实跑 53084160 格 / 133 方块实体 /
4743 官方结构件 0 不一致；`--break-structure` 跳过某类结构件、
`long-set` 单独对拍 fastutil `LongOpenHashSet` 引用迭代序（3000 组 / 287248 次比较）、
均做了改坏确认；后续补上了 `DesertPyramidStructure.afterPlace`、要塞 `EntryDoor` 的
随机流、`sulfur_pool` 的 `sequence` 短路、四种稀有结构
（`woodland_mansion` / `ocean_monument` / `jungle_temple` / `ocean_ruin`）的起点与
海底神殿房间图放置，以及沙漠水井 / 化石 / 地牢方块实体。`--known-gaps` 当前为空。
命令、每种结构的覆盖区块 / 结构件数 / 方块数、修掉的 bug 清单见
[`docs/worldgen-structures-e2e.md`](worldgen-structures-e2e.md)。

## 还没做

这一节按当前代码重写过；每条的代码位置、证据、可见影响、人日和依赖见
[`docs/worldgen-remaining.md`](worldgen-remaining.md)。第 0 期已把 `gen-world` 写死
`level_type`、`PaleMossDecorator` 的 JVM `chunkSource` 桩、生成期光照输入、
`pale_moss` / 苍白橡树和 `PostProcessing` 位置表逐项修完；扩大样本（多种子、三种噪声
预设、带/不带结构、两种 salt）实跑 0 不一致。非 `full` 区块续跑留给 `worldgen-resume`
分支，这里不再列为本分支缺口。

* 地物**类型**：`features` 阶段已接进游戏，`docs/worldgen-e2e-coverage.md` 的 28 个 Feature
  类型全部「干净跑 0 不一致 + 改坏确认」PASS（含 `fossil` / `overlay` 沙漠水井）；
  `feature-e2e.sh` 的 `--all-features` 整步对拍和三种预设的 `chunkgen --through features`
  扩大样本都是 0 不一致 / 0 skipped。`minecraft:root_system` 是官方 26.3 自身的死代码。
  `pale_moss` 树装饰器（`minecraft:pale_oak` / `pale_oak_creaking`）和
  `pale_moss_patch` 递归放置已移植，salt 1 多种子全地物 0 不一致；生成期实体只保证
  官方随机序列 / 方块写入一致，不真的进世界。
* 结构：`structure_starts` / `structure_references` 两阶段已接入（见下），
  `PLACEABLE_TYPES` 的 13 类主世界结构逐方块对拍；`structure-e2e` 默认 60 个查询
  53084160 格 / 4743 结构件 0 不一致，`--known-gaps` 为空。下界 / 末地结构（`fortress` /
  `bastion_remnant` / `nether_fossil` / `ruined_portal_nether` / `end_city`）的纯函数已做完并对拍
  （见下面「下界和末地的结构」），已随下界、末地的宿主接进运行时（分支 `dim-d4`）。
* 生成期光照：`initialize_light` / `light` 的真实计算**已做完并接进游戏**：
  `mc_bamboo_world::light::generate::generate_light_from_layers` 在 `light` 阶段算好
  天空光 / 方块光，完工装进交付盒子并标 `isLightOn=true`，不再等运行时光照引擎补算；
  `gen-light` 对拍验证引擎。正式路径只用 3×3 内来源中心的 FEATURES 写，同输入共享方块
  层，无配置开关；极少数外圈越界写可以影响区块边缘亮度。`light-pipeline` 整块对拍
  区分已知输入裁剪与实际光值差异（见上及 `performance-optimizations.md` §33）。
* 生成期刷怪已接入：官方 `ChunkStatusTasks.generateSpawn` →
  `ChunkGenerator.spawnOriginalMobs` → `NaturalSpawner.spawnMobsForChunkGeneration`
  用群系 `CREATURE` 加权表、环境属性和 `SpawnPlacements` 放动物。组装好最终方块和光照后跑同一判定，
  主世界内置表里的 19 种动物都随区块交付。骆驼的站姿时刻取派发时的游戏刻，
  调整昼夜时钟不改变它。对拍和边界限制见 README「生成期刷怪」。
* 下界和末地：三套 `noise_settings`、下界多噪声预设、五群系末地源、无 `aquifers` 的
  `Aquifer.createDisabled` 已导出 / 对拍；`chunkgen --settings nether|end --through carvers`
  0 不一致，但 Java 侧末地 `preset` 仍是 `minecraft:overworld`，不是真正的
  `TheEndBiomeSource`。`features_per_step` 只按主世界群系导出全局 index，下界 / 末地
  placed feature 会标 `unsupported`；末地岛 / 黑曜石柱 / 折跃门 / 紫颂 / 下界菌 /
  下界要塞 / 堡垒遗迹 / 末地城 / 末影龙都没做。游戏侧仍只有主世界一个维度。
  （更新：地形、地物、光照见分支 `nether-end-gen`；结构、末影水晶等生成期实体、下界生成期刷怪见
  下面「下界和末地的结构」。末影龙和游戏侧多维度仍没做。）
* `BlendingData` / `Blender` / `BelowZeroRetrogen` 的非空路径（老存档升级、旧区块混合）
  没做：Rust 只有 `Blender.empty()` 分支，存档认识这些键但不写，`DataVersion != 5023`
  明确报错，老布局当空世界；所以当前读老存档**走不到**非空 Blender。
* `Beardifier` 的非空密度路径**已移植、对拍并接进游戏**（见
  `docs/worldgen-structures-plan.md` 第 5、12 节）：`generate_terrain_stage` 与
  `build_view` 共用按 `(seed,x,z)` 全局缓存的真实 `Beardifier`，依赖表保证半径 8
  起点定稿，0/2/8 计算线程结果逐字节相同；`structure-pipeline` 逐格比官方带
  Beardifier 的 CARVERS 方块 28 区块 / 2752512 格 0 不一致。
* `possibleBiomes` / `carverBiome` / `region.getBiomeManager()` 已**在游戏侧落地**（见
  「真实服务端路径与简化路径」）：`generate_chunk` 调 `Generator::biome_region` 造 3×3
  群系视图、`terrain_with_region` 读 quart 格并传 3×3 `possibleBiomes` 并集，
  `BiomeCondition` 按官方规则静态折叠。`chunkgen` / `beard` 对拍仍是简化路径，
  基线高度查询（`first_occupied_height`）也保持单点 uncached。剩下没做的只有
  非空 `Blender` / `BlendingData` / `BelowZeroRetrogen` 分支。
* 高度图：六张已从最终 CARVERS 方块按官方谓词算出并逐列对拍 0 不一致，存档写出的
  四张 FINAL 打包位流也和官方逐字对拍 0 不一致（见「高度图」）。`build_region_column`
  优先直接打包 `GeneratedChunk.heightmaps`，FEATURES 阶段按 `Heightmap.update` 增量维护
  四张 FINAL，只有手拼 / 缺图的 chunk 才从方块重算；没搬的只是 doFill 阶段两张 WG 图的
  增量维护过程，最终值等价，是纯性能差异。`PostProcessing` 位置表已逐段对拍并写进
  存档（见「`PostProcessing` 位置表」），`ProtoChunk` 其余字段仍按
  `docs/worldgen-remaining.md` 记录逐项推进。
* 非 `full` 的 ProtoChunk 从盘上读回后从它的状态继续生成：**已做完**。
  `chunk_nbt::decode` 用 `ChunkStatus.CODEC` 的规则解析盘上 `Status`，原样恢复
  已写出的方块 / 群系 / 高度图 / 光照 / 结构；`region::chunk_content::decode`、
  `ChunkCodec::DecodedColumn`、`TaskResult::Decoded { column, status }` 把阶段交给
  Director，只跑它之后的 `ChunkStatus` 阶段；`partials` 按阶段恢复 CARVERS 快照、
  `feature_deltas` / `generated_light` / `generated_structures` 分别恢复地物写、
  生成期光照和结构标签；写盘写真实阶段。
  对拍 `mc-bamboo-vanilla resume-world` 用官方 `SerializableChunkData` codec 写
  各阶段存档，Bamboo 读回续跑，和官方一口气生成到 `full` 的方块、群系、高度图、
  方块实体、光照、结构和 `PostProcessing` 逐格 / 逐段比；带结构 / 不带结构各一组，含
  四种邻居状态组合和改坏确认（把状态当 full、丢掉邻居写增量、抹掉生成期光照，以及
  `--break-post-processing` 的读回丢表、续跑替换代替追加）。全部 0 不一致。
  `PostProcessing` 读盘时随快照恢复，续跑阶段的新标记在完工组装时追加。
  常用命令：`mc-bamboo-vanilla resume-world java --seeds 1 --chunks 1 --salt 7`、
  带结构加 `--seed 42 --chunk 17 7 --structures`、改坏确认加
  `--break-self-test --break-neighbor --break-light`。
* 完工后处理 `LevelChunk.postProcessGeneration` 已做（见「`PostProcessing` 位置表」）：
  区块加载等级跨入 `BLOCK_TICKING` 时在岛线程上按表处理、清表，处理完才发包；
  `post-process` 对拍 0 不一致。
* 出生点 `setInitialSpawn` 仍只比较到 CARVERS 地形；树 / 雪层 / 结构改变
  `MOTION_BLOCKING` 时，个别种子的落点可能和满配官方世界不同。
* 并行化和 SIMD：逐位一致的基线已经把生成期光照输入修对，仍建议先不优化。

### 结构阶段（本轮接入）

`structure_starts` / `structure_references` 不再是透传：
`mc-bamboo-game::worldgen_structures` 按种子缓存 `WorldStructureState`（含要塞环位置），
纯函数重算半径 8 的邻域起点，把 `structures` 标签（`starts` + `References`）随
`GenerateOutput` 交回世界线程，`Task::Assemble` 装进 `ChunkArchiveMeta.structures`。
`features` 每个 decoration step 先跑 `StructureStart.placeInChunk` 再跑地物。
对拍见 `cargo run -p mc-bamboo-vanilla -- structure-pipeline <java>`：官方 17×17 的
`createStructures` / `createReferences` 与游戏同一条路径逐项比，28 行 / 2482 结构件 / 2752512 格 Beardifier 地形 0 不一致，`--break-self-test` 会失败。

`wg-perf --structure-timing`（release，1 种子 × 10 群系 × 3 区块 × 2 遍）实测：

| 阶段 | 平均 ms | 中位数 ms | p95 ms |
|---|---:|---:|---:|
| `structure_starts`（冷） | 49.416 | 0.001 | 0.029 |
| `structure_references`（冷） | 23.085 | 6.813 | 76.198 |
| `structure_starts`（缓存） | 0.000 | 0.000 | 0.001 |
| `structure_references`（缓存） | 0.034 | 0.032 | 0.049 |

冷启动的平均被首个区块建全局状态（环位置、注册表解析）拉高；稳态看缓存列。
四个代码生成单件结构与废弃传送门的 `postProcess` 后来已移植并逐方块对拍，
`PLACEABLE_TYPES` 的允许清单已经打开；`structure-e2e` 默认 60 个查询
53084160 格 / 4743 结构件 0 不一致，`--known-gaps` 为空，见
`docs/worldgen-structures-e2e.md` 和 `docs/worldgen-e2e-coverage.md`。

### 下界和末地的结构（纯函数，分支 `nether-end-structures`）

`StructureWorld`（`structure/world.rs`）按维度串起 `structure_starts`（半径 8 的起点）、
`structure_references`（17×17 引用）、`Beardifier` 和 `applyBiomeDecoration` 的放置分组，不依赖游戏层；
`WorldStructureState::for_dimension` 按维度群系源的 `possibleBiomes()` 过滤结构集：下界剩
`nether_complexes`（要塞 2 / 堡垒遗迹 3）、`nether_fossils`、`ruined_portals`（下界只有
`ruined_portal_nether` 的群系在里面），末地只剩 `end_cities`。`BiomeResolver.source` 改成
`&dyn NoiseBiomeLookup`，多噪声预设和 `TheEndBiomeSource` 都能单点问群系（游戏层原来的写法照样编译）。

| 结构 | 起点（`findGenerationPoint`） | 结构件 / 放置 |
|---|---|---|
| `fortress` | 区块西北角 y=64，不看地形 | `pieces/nether_fortress.rs`、`nether_fortress_place.rs` |
| `bastion_remnant` | jigsaw，`start_height` 绝对 33 | 现有 jigsaw；`referencePos` = 第一件盒中心 + `minY` |
| `nether_fossil` | 区块内随机一列、`uniform(32, below_top 2)`，`getBaseColumn` 往下找落脚点 | `templated/nether_fossil.rs`、`post_process/nether_fossil.rs` |
| `ruined_portal_nether` | 现有 `ruined_portal`（`in_nether`） | 现有；模板箱子被岩浆替掉时不留方块实体 |
| `end_city` | `(7,7)` 列群系 → `Rotation.getRandom` → 旋转后 5×5 四角最低高度 ≥ 60 | `templated/end_city.rs`、`post_process/end_city.rs` |

字节码里几处要注意的：要塞起点件用 `BridgeCrossing(x, z, dir)` 构造器，类型是 `NeBCr` 不是 `NeStart`；
距离超过 112 时 `BridgeEndFiller.createPiece` 只构造（取一次 `nextInt()`）不进表；尽头填充自己用
`SingleThreadedRandomSource(selfSeed)` 放方块。下界化石的 `postProcess` 会把传进来的 `chunkBB` 就地扩到整块
模板。末地城 `recursiveChildren` 只和**调用方那张表**做碰撞检查，碰到的件 genDepth 等于父件就不算碰撞，
每批的 genDepth 是一次无界 `nextInt()`。废弃传送门的 `Properties` 存档改成
`RuinedPortalPiece.Properties.CODEC` 的复合标签（原来写的是对拍用的字符串）。

生成期实体：黑曜石柱的末影水晶、末地城的潜影贝和物品展示框、堡垒遗迹模板里的猪灵 / 疣猪兽都随
`FeatureResult` 交出（`entities` / 新的 `object_entities` / `template_entities`），实体实例化和
`finalizeSpawn` 在游戏层（`mc-bamboo-game` 的 `worldgen_finalize.rs`，见 README「生成期生物的 `finalizeSpawn`」）。
生成期刷怪（`gen_spawn.rs`）：末地关掉；下界只有炽足兽，这里算落点和朝向，`finalizeSpawn(CHUNK_GENERATION)`
（骑手、鞍、幼年）同样在游戏层。

对拍命令（主世界旧题不变，缺省 `--dimension overworld`）：

```bash
mc-bamboo-vanilla structure-pieces java --dimension nether|end
mc-bamboo-vanilla structure-place java --dimension nether
mc-bamboo-vanilla structure-pipeline java --dimension nether|end
mc-bamboo-vanilla dimension-starts --dimension nether --seeds 0,42 --radius 24 --out $PWD/chunks.txt
mc-bamboo-vanilla gen-world java --dimension nether --through features --all-features --structures \
    --chunks-file $PWD/chunks.txt
```

`gen-world --dimension` 开结构时 Java 侧给 `createStructures` 传对应维度键，在非主世界记录
`addFreshEntity`（惰性水晶 / 潜影贝 / 炽足兽、真实构造的物品展示框和模板生物），下界还在中心区块上跑官方
`spawnMobsForChunkGeneration`；Rust 侧逐区块比方块、方块实体、`PostProcessing`、实体、生成期刷怪落点和随机源指纹。
题量和改坏确认见 README「下界和末地的结构、生成期实体与刷怪」。
