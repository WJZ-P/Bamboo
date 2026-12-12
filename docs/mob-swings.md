# 生物挥手与动画包

26.3 的 `LivingEntity.swing` 通过 `SwingState.startIfAble` 才构造 `ClientboundSwingAnimationPacket`（123）。生物发给跟踪者，手、动作和时长都取原值。急迫、潮涌能量和挖掘疲劳只改服务端的动作时长。`baseTick` 推进计数，开始当刻允许重启，随后计数大于原动作修正时长的一半才允许重启。破门还要求上一次动作完全结束。时长为 6 时，普通近战最快隔 4 刻再挥，破门最快隔 8 刻。

## 逐调用点核对

检查服务端所有类对 `swing`、`swingForAttack`、`swingAndResetAttackStrength` 和两种动画包构造器的调用。下表列出能让生物挥手的入口和逐刻校验场景。用例按触发方式选取，近战的物种名单按目标注册和覆盖的方法核对。

| 调用点 | 判定和动作 | 逐刻覆盖 |
| --- | --- | --- |
| `MeleeAttackGoal.checkAndPerformAttack` | 重置冷却后，伤害结算前调用 `Mob.swingForAttack(MAIN_HAND)`，用主手 `attack_animation`，缺省是 `whack` 6 刻。即使伤害被拒也已经尝试挥手 | `zombie_flat_chase_*`、`bee_full_anger_swarm`、`spider_*`、`wolf_*` |
| 狐狸和北极熊覆盖 `checkAndPerformAttack` | 两者都跳过挥手，保留各自的咬击和姿态 | `fox_*`、`polar_bear_fight_*` |
| `MeleeAttack.create` | 设定注视目标后用主手攻击动画，再调用目标伤害方法。美西螈、嘎枝、猪灵、猪灵蛮兵、疣猪兽、僵尸疣猪兽和监守者都走这里 | `creaking_chase`、`piglin_attack`、`piglin_brute_attack`、`nether_hoglin_*`、`nether_zoglin_*`、`warden_melee`。美西螈的整套大脑仍缺单独的逐刻场景 |
| `BreakDoorGoal.tick` | 敲门的同一次 1/20 抽取，事件 1019 后检查 `!isSwinging()`。按 `getUsedItemHand` 选手，取该手攻击动画 | `zombie_door_oak`，另有副手与完整时长边界单测 |
| `Allay.mobInteract` | 玩家空主手取回物品时，悦灵挥主手，用取出前物品的 `interact_animation`。递给悦灵物品和复制时跳过 | `allay_take` 第 5 刻、`allay_give_player`、`allay_duplicate` |
| `PiglinAi.throwItemsTowardPos` | 列表非空就挥一次副手，用默认动作。以物易物先抽掉落表，背包余物按单元素列表处理 | `piglin_barter_drop` 第 144 刻、`piglin_barter_interact` 第 124 刻 |
| `SwingCommand.swing` | 命令指定手、动作和时长，与 AI 共用同一只生物的重启窗口 | 命令执行题和活体挥手计时题 |

普通近战目标覆盖僵尸系（含溺尸、尸壳、僵尸村民和僵尸猪灵）、近战骷髅系、蜘蛛系、蜜蜂、海豚、铁傀儡、熊猫、杀手兔、狼、苦力怕、末影人、末影螨、劫掠兽、蠹虫和卫道士。子类改变追击条件或姿态时，只要沿用 `checkAndPerformAttack`，挥手位置就相同。

`Mob.doHurtTarget` 自身没有挥手调用。烈焰人的贴身攻击、恼鬼和幻翼的冲撞、猫与豹猫的扑击、守卫者的射线、狐狸的扑击和弓弩射击也没有额外的挥手调用。铁傀儡、嘎枝和疣猪兽等物种的攻击实体事件独立保留。丢出物品或射出投射物本身不触发挥手。

`LivingEntity.drop` 在有物品时尝试挥主手，`PiercingWeapon.attack` 走 `swingAndResetAttackStrength`。服务端这两条路径的调用者是玩家操作。`ServerGamePacketListenerImpl` 的出拳、使用物品、对方块使用物品和实体交互同样是玩家路径。`ClientboundAnimatePacket` 的三个构造点是 `ServerPlayer.stopSleepInBed`、`crit` 和 `magicCrit`。
