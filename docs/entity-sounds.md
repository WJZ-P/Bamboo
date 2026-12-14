# 26.3 的实体声音

`ServerLevel.playSeededSound` 接收两个实体时，首参若为玩家就排除该玩家，第二个实体提供播放时的坐标和 `sound_entity` 的网络编号。`PlayerList.broadcast` 按同维度、距离严格小于 `SoundEvent.getRange(volume)` 筛听众，不查跟踪名单。普通音效的听距为 16 格，音量大于 1 时乘音量，固定听距优先。客户端取得实体后，声音随它移动。

以下按 `Level.playSound` 两种实体重载的 32 处调用分组。表内没有写排除玩家的项会广播给范围内所有人。世界直接播放的声音不受生物静音标志影响。

| 调用 | 处数 | 绑定对象和音源 |
|---|---:|---|
| `shear` | 5 | 羊、哞菇、沼骸、雪傀儡、铜傀儡。玩家剪用 `PLAYERS`，发射器剪用 `BLOCKS`。哞菇使用转换前的编号 |
| `DyeItem.interactLivingEntity` | 1 | 羊，`PLAYERS`，排除染色者 |
| `Allay.mobInteract` 和 `AllayAi.throwItem` | 4 | 悦灵，`NEUTRAL`。复制、给物、取物排除交互者，抛物时不排除 |
| `CopperGolem.mobInteract` | 2 | 给铜傀儡除蜡、刮锈，使用铜傀儡自身的音源 |
| `playEatingSound` | 3 | 山羊、青蛙、嗅探兽，`NEUTRAL` |
| `LongJumpToRandomPos` 和 `LongJumpMidJump` | 2 | 山羊或青蛙，起跳和落地，`NEUTRAL` |
| `PrepareRamNearestTarget` 和 `RamTarget` | 4 | 山羊准备冲撞、两处撞击和断角，`NEUTRAL` |
| `ShootTongue` 和 `TryLaySpawnOnFluidNearLand` | 3 | 青蛙伸舌和吞食用 `NEUTRAL`，产卵用 `BLOCKS` |
| `Breeze` 的弹回逻辑和 `LongJump.start` | 2 | 旋风人弹回投射物、跳前蓄力，`HOSTILE`。起跳和落地自身的声音仍按坐标播放 |
| `DriedGhastBlock.spawnGhastling` | 1 | 新生成的恶魂幼体，`BLOCKS` |
| `EmptyMapItem.use` 和 `FireworkRocketItem.use` | 2 | 使用者。开图用 `PLAYERS`，滑翔烟花断绳用 `NEUTRAL` |
| `TridentItem.releaseUsing` | 2 | 普通投掷绑定飞出的三叉戟，激流绑定玩家，`PLAYERS` |
| `InstrumentItem.play` | 1 | 吹奏者，`RECORDS`，排除吹奏者。保留原有跨岛听距处理 |

`Entity.playSound` 和按坐标调用的 `Level.playSound` 仍发 `sound`。相同音效可能两种包都用，例如青蛙长跳落地与平常脚步。按调用处决定包类型，不能只看音效名字。
