# 26.3 战斗和物品逐刻对拍覆盖

附魔和状态效果分别按注册表列出 43 项和 40 项，行名省略命名空间。物品用法列出 36 项，物品对方块使用另列 43 项。表中使用完整场景名，多场景以顿号分隔。移动和实体夹具在观察列另注。

有场景名表示逐刻比较了观察列所写的分支。**单** 表示目前有单元测试或单次调用对照，**缺** 表示还要补逐刻样本，**—** 表示该行为不适用。覆盖一条分支不等于测过全部等级和条件。客户端画面和选敌、寻路不计入本表。

## 附魔

| 注册名 | 场景 | 观察 |
| --- | --- | --- |
| `aqua_affinity` | `player_event_gear_aqua_affinity`、`player_event_gear_wet`、`player_event_gear_dry` | 水下速掘的浸水挖掘速度 |
| `bane_of_arthropods` | `player_event_pve_attack_bonus_bane_of_arthropods_spider` | 节肢杀手对蜘蛛的加伤和缓慢 |
| `binding_curse` | `player_event_items_binding_curse`、`player_event_items_binding_creative`、`player_event_items_swap` | 绑定诅咒阻止生存换装，创造和无诅咒对照可换 |
| `blast_protection` | `player_event_pve_defend_creeper_protected` | 爆炸保护的伤害和冲量 |
| `breach` | `player_event_hurt_pvp_mace_breach` | 破甲下砸对钻石护甲的伤害 |
| `channeling` | `trident_channeling_mob` | 雷雨中引雷 |
| `density` | `player_event_hurt_pvp_mace_density` | 致密的下落加伤 |
| `depth_strider` | `player_event_gear_depth_strider` | 深海探索者的水下移动效率 |
| `efficiency` | `player_event_gear_efficiency` | 效率对正确工具的采掘速度 |
| `feather_falling` | `combat_zombie_feather_falling` | 摔落保护对摔伤和石笋的减伤 |
| `fire_aspect` | `player_event_pve_attack_burn_husk` | 火焰附加点燃尸壳 |
| `fire_protection` | `player_event_hurt_pvp_modifier_fire_protection` | 火焰保护的燃烧和伤害 |
| `flame` | `player_event_archery_flame` | 火矢的燃烧、弹道和目标着火 |
| `fortune` | `player_event_mine_fortune`、`player_event_mine_plain` | 时运 III 连挖两块钻石矿，对照普通镐的产量、经验球和工具损伤 |
| `frost_walker` | `frost_walker_2` | 牛穿冰霜行者 II 靴子，水面结冰 |
| `impaling` | `player_event_pve_attack_bonus_impaling_turtle` | 穿刺对海龟加伤 |
| `infinity` | `player_event_archery_infinity` | 无限弓的普通箭消耗和拾取模式 |
| `knockback` | `player_event_pve_attack_resistance_armored_husk` | 击退与盔甲击退抗性叠加 |
| `looting` | `player_event_pve_attack_looting_cow_3` | 抢夺 III 的物品与经验球 |
| `loyalty` | `trident_loyalty` | 忠诚三叉戟返航 |
| `luck_of_the_sea` | `fishing_open_water_treasure` | 海之眷顾 III 在开阔水域钓宝藏 |
| `lunge` | `player_attack_spear_stab_lunge` | 突进的冲量、耐久和饥饿消耗 |
| `lure` | `fishing_bite_catch` | 饵钓 III 咬钩和收竿 |
| `mending` | `orb_pickup_3` | 实体夹具，经验球修补受损的剑 |
| `multishot` | `player_event_archery_multishot` | 多重射击的弹道与弹药 |
| `piercing` | `player_event_archery_piercing`、`player_event_archery_piercing_bounce` | 穿透 I 连续命中两名玩家，第二名玩家贴墙，弹性分别为 0 和 0.75 |
| `power` | `arrow_power_punch_hit` | 力量加伤 |
| `projectile_protection` | `player_event_hurt_pvp_modifier_projectile_protection` | 弹射物保护的减伤 |
| `protection` | `player_event_hurt_pvp_modifier_protection` | 保护的减伤 |
| `punch` | `arrow_power_punch_hit` | 冲击的额外击退 |
| `quick_charge` | `player_event_archery_quick_charge`、`player_event_archery_crossbow` | 快速装填 III 与普通弩的装填刻 |
| `respiration` | `player_event_gear_respiration` | 水下呼吸的耗氧概率 |
| `riptide` | `trident_riptide` | 激流自旋命中 |
| `sharpness` | `player_attack_enchant_sharpness` | 锋利 III 的近战伤害 |
| `silk_touch` | `player_event_mine_silk_touch` | 精准采集掉落矿石，不生成经验球 |
| `smite` | `player_event_pve_attack_bonus_smite_husk` | 亡灵杀手对尸壳的加伤 |
| `soul_speed` | `player_event_gear_soul_speed` | 灵魂疾行进出灵魂土时的速度和移动效率 |
| `sweeping_edge` | `player_attack_sweeping_edge` | 横扫之刃的副目标伤害 |
| `swift_sneak` | `player_event_gear_swift_sneak` | 迅捷潜行的潜行速度 |
| `thorns` | `player_event_hurt_pvp_modifier_thorns_return` | 荆棘反伤 |
| `unbreaking` | `zombie_armor_unbreaking` | 耐久附魔的护甲损耗和破损 |
| `vanishing_curse` | `player_death_vanishing_only` | 消失诅咒物品死亡不掉落 |
| `wind_burst` | `player_event_hurt_pvp_mace_wind_burst` | 风爆下砸和周围玩家的冲量 |

## 状态效果

| 注册名 | 场景 | 观察 |
| --- | --- | --- |
| `speed` | `effect_give_stack` | 速度叠加与隐藏效果恢复 |
| `slowness` | `player_event_pve_defend_arrow_stray` | 流浪者箭命中后的缓慢 |
| `haste` | `player_event_gear_haste` | 急迫的挖掘速度 |
| `mining_fatigue` | `player_event_gear_mining_fatigue` | 挖掘疲劳的采掘惩罚 |
| `strength` | `player_event_hurt_pvp_modifier_strength` | 力量的近战加伤 |
| `instant_health` | `effect_instant_health` | 瞬间治疗 |
| `instant_damage` | `thrown_splash_harming` | 喷溅瞬间伤害 |
| `jump_boost` | `effect_jump_boost` | 移动夹具，跳跃提升和移动校验 |
| `nausea` | `effect_catalog_nausea` | 反胃的持续时间和同步 |
| `regeneration` | `effect_regen_heal` | 生命恢复的周期治疗 |
| `resistance` | `player_event_hurt_pvp_modifier_resistance` | 抗性提升减伤和统计 |
| `fire_resistance` | `witch_drink_fire` | 女巫饮药后抗火 |
| `water_breathing` | `witch_drink_water`、`player_event_gear_water_breathing` | 女巫在水下饮药和玩家水肺到期后的耗氧 |
| `invisibility` | `effect_catalog_invisibility` | 隐身效果增删和同步 |
| `blindness` | `effect_catalog_blindness` | 失明效果增删和同步 |
| `night_vision` | `effect_catalog_night_vision` | 夜视持续时间和同步 |
| `hunger` | `player_event_pve_defend_husk_2` | 尸壳打中后的饥饿 |
| `weakness` | `player_event_hurt_pvp_modifier_weakness` | 虚弱降低近战伤害 |
| `poison` | `effect_poison_hurt` | 中毒的周期伤害 |
| `wither` | `player_event_pve_defend_wither_skeleton` | 凋零的周期伤害和受伤计时 |
| `health_boost` | `effect_catalog_health_boost` | 生命提升和效果到期 |
| `absorption` | `effect_absorption` | 伤害吸收的额外生命 |
| `saturation` | `effect_catalog_saturation` | 饱和的食物和饱和度 |
| `glowing` | `arrow_spectral_hit` | 光灵箭的发光时长 |
| `levitation` | `effect_levitation_no_kick` | 移动夹具，漂浮免悬空踢出 |
| `luck` | `effect_catalog_luck` | 幸运的属性和持续时间 |
| `unluck` | `effect_catalog_unluck` | 霉运的属性和持续时间 |
| `slow_falling` | `effect_slow_falling_fall` | 移动夹具，缓降清零摔落距离 |
| `conduit_power` | `player_event_gear_conduit_power` | 潮涌能量的水下挖掘速度、氧气和到期 |
| `dolphins_grace` | `dolphin_grace_swimming` | 游泳时海豚的恩惠 |
| `bad_omen` | `trial_spawner_shared_omen` | 双笼共享玩家的不祥之兆 |
| `hero_of_the_village` | `effect_catalog_hero_of_the_village` | 村庄英雄的到期与清除包，折扣另测 |
| `darkness` | `sculk_shrieker_warn` | 幽匿尖啸体施加黑暗 |
| `trial_omen` | `trial_spawner_ominous` | 试炼之兆和不祥试炼刷怪笼 |
| `raid_omen` | `effect_catalog_raid_omen`、`player_event_raid_omen_position`、`player_event_raid_omen_spectator` | 倒计时、移除、袭击坐标清理、中心、等级及旁观者例外 |
| `wind_charged` | `combat_wind_charged` | 蓄风死亡爆炸和包 |
| `weaving` | `combat_weaving` | 盘丝死亡生成蜘蛛网 |
| `oozing` | `combat_oozing` | 渗浆死亡生成史莱姆 |
| `infested` | `combat_infested` | 寄生在受伤时生成蠹虫 |
| `breath_of_the_nautilus` | `player_event_gear_breath_of_the_nautilus`、`effect_catalog_breath_of_the_nautilus` | 鹦鹉螺之息在水下停止耗氧，到期恢复耗氧 |

## 物品用法

| 用法 | 场景 | 观察 |
| --- | --- | --- |
| `bread` | `player_event_eat_bread` | 饥饿时进食 |
| `golden_apple` | `player_event_eat_golden_apple_full` | 饱食时使用 |
| `mushroom_stew` | `player_event_eat_mushroom_stew` | 食用后返回碗 |
| `suspicious_stew` | `player_event_items_suspicious_stew` | 迷之炖菜的效果组件和碗 |
| `chorus_fruit` | `player_event_items_chorus_fruit` | 玩家吃紫颂果后传送和冷却 |
| `potion` | `player_event_drink_potion` | 口服药水和玻璃瓶 |
| `splash_potion` | `thrown_splash_harming` | 喷溅药水命中 |
| `lingering_potion` | `thrown_lingering_poison` | 滞留药水生成药水云 |
| `milk_bucket` | `player_event_drink_milk` | 喝奶和空桶 |
| `honey_bottle` | `player_event_drink_honey_bottle` | 蜂蜜瓶连续饮用 |
| `ominous_bottle` | `player_event_items_ominous_bottle` | 不祥之瓶的等级和时长 |
| `bow` | `player_event_hurt_pvp_shot_bow`、`player_event_archery_boat_driver`、`player_event_archery_boat_passenger`、`player_event_archery_end_portal` | 拉弓、松手和命中，驾驶员和乘客射箭，换维度中断使用并重新拉弓 |
| `crossbow` | `player_event_crossbow_load_and_fire` | 装填和再次使用发射 |
| `trident` | `player_event_trident` | 投掷 |
| `trident_return` | `trident_loyalty` | 返航和回收 |
| `shield` | `player_event_hurt_pvp_shield` | 举盾格挡 |
| `shield_disable` | `player_event_hurt_pvp_shield_axe` | 斧头破盾和冷却 |
| `totem_of_undying` | `totem_player` | 致死伤害触发图腾 |
| `elytra` | `firework_elytra` | 烟花助推 |
| `bundle` | `bundle_use_selected` | 按选中槽释放物品 |
| `goat_horn` | `player_event_goat_horn` | 使用和再次吹响 |
| `spyglass` | `player_event_spyglass_used_twice` | 重复使用 |
| `brush` | `player_event_brush` | 对准方块使用 |
| `fishing_rod` | `fishing_hook_cow` | 钩住并拉动实体 |
| `ender_eye` | `ender_eye_drop` | 飞行和掉落 |
| `ender_pearl` | `player_event_pearl_order_pearl_first`、`player_event_pearl_order_arrow_first` | 珍珠与箭同刻命中 |
| `pearl_remote` | `player_event_pearl_order_remote_pearl_first`、`player_event_pearl_order_remote_arrow_first` | 远处珍珠与箭同刻命中，另核对分岛落地的已知差异 |
| `pearl_riding` | `player_event_pearl_order_riding_pearl_first`、`player_event_pearl_order_riding_arrow_first` | 骑乘者珍珠和箭同刻命中 |
| `pearl_portal_cooldown` | `player_event_pearl_order_portal_pearl_first`、`player_event_pearl_order_portal_arrow_first` | 传送门冷却中的珍珠和箭同刻命中 |
| `rider_pickup` | `player_event_rider_pickup_edge`、`player_event_rider_pickup_above`、`player_event_rider_pickup_orb`、`player_event_rider_pickup_return`、`player_event_rider_pickup_dismount`、`player_event_rider_pickup_destroyed` | 移船后、主动下船和船被摧毁当刻的物品与经验拾取 |
| `vertical_bounce` | `player_event_vertical_bounce_stone`、`player_event_vertical_bounce_slime`、`player_event_vertical_bounce_honey`、`player_event_vertical_bounce_sneak` | 箭击后碰顶、落地反弹、蜂蜜块和潜行抑制 |
| `wind_charge` | `player_event_hurt_pvp_shot_wind_charge` | 命中玩家的冲量 |
| `experience_bottle` | `thrown_experience_bottle` | 命中后生成经验球 |
| `mace` | `player_event_hurt_pvp_mace_smash` | 重锤下砸 |
| `iron_spear` | `player_attack_spear_stab_lunge` | 手持矛刺击 |
| `golden_dandelion` | `player_event_hands_off_golden_dandelion_baby_chicken` | 副手使用 |

### 物品冷却（Rust 回归，不计入上表的逐刻对拍）

`cargo test -p mc-bamboo-game --lib cooldown` 覆盖对空使用物品时的冷却判断和客户端冷却包：

- 风弹同刻连点只消耗一枚，开始时返回 10 刻冷却，到期时返回 0 刻。紫颂果吃完后冷却 20 刻，期间再次右键仍确认交互序号，但不会开始吃下一颗。
- 鸡蛋和雪球加上同一个 `minecraft:use_cooldown` 组后，主副手共享计时。普通雪球仍可连扔。显式组名与另一物品的默认注册名相同时，共用一份计时。

右键方块（`UseItemOn`）按[方块优先规则](blocks-inventory.md#62-方块是否先处理右键)处理。手里的物品还在冷却时，仍能开箱、按按钮或往炼药锅倒细雪。冷却只挡住物品自己的 `useOn`：潜行时不能借机放置，胡萝卜不能种下或转为进食，细雪桶不能把细雪放在地上。拒绝放置仍会同步两格方块并确认序号。滑翔时手持烟花也可开箱，不会借此发射烟花。

用 `cargo test -p mc-bamboo-game --lib -- interaction::tests::cooldown_tests world::plugin::bucket_tests` 检查以上交互和启用桶事件监听器时的处理顺序。

### 死亡、拾取和物品使用（Rust 回归）

玩家还在死亡界面时，脚边的物品和经验球留在世界里，不向该玩家结算拾取，不抽取经验球，也不启动经验拾取冷却。附近的活玩家仍能捡走它们。重生后回到原处，尚未被捡走的物品和经验球可以正常拾取。

`cargo test -p mc-bamboo-game --lib world::entity_player_tests` 覆盖死亡、重生和两人同位置的拾取归属，并检查拾取包中的实体编号、接收者和数量。

开启保留物品栏时，死亡会中断正在进行的吃喝或武器蓄力。死亡画面里到达的放置、投掷和松弓请求不再消耗物品。重生后可重新开始使用。回归用例见 `world::player_death_tests`。

### 用剪刀剪生物（Rust 回归）

羊、哞菇、沼骸、雪傀儡分别走手剪和发射器两条路径。玩家剪成功时，在生物位置依次发出 `SHEAR` 和 `ENTITY_INTERACT`，来源是玩家；发射器在前方格子中心发出没有玩家来源的 `SHEAR`。两种路径的剪毛声都挂在原生物上，音源分别是 `PLAYERS`、`BLOCKS`。监听器拒绝剪毛时不发出这些事件、剪毛声或转换粒子。

玩家把哞菇剪成牛时，原哞菇的剪毛声先到，随后在哞菇半身高处出现一个爆炸粒子，再移除原实体。交互者和附近玩家都能看到粒子，下一轮追踪同步不会补发。运行 `cargo test -p mc-bamboo-blocks -p mc-bamboo-game --lib shear` 检查。

## 物品对方块使用

前 22 行按注册物品的 `useOn` 声明类去重。后面列出 `Item.useOn` 从 `block_transformer` 组件分派的动作和其他常用交互。
场景名以 `player_event_use_on_` 开头的行逐刻检查游戏事件、主手物品和数量、耐久损伤、实体类型、掉落物及所观察的方块状态。
剪绊线走破坏方块，命名牌和展示框走实体交互。

| 声明类或动作 | 场景 | 观察 |
| --- | --- | --- |
| `ArmorStandItem` | `player_event_use_on_stand` | 放置盔甲架 |
| `BlockItem` | `player_event_use_on_place` | 放置圆石 |
| `BoneMealItem` | `player_event_use_on_bone_meal`、`player_event_use_on_water_meal` | 小麦催熟和水下长海草 |
| `BrushItem` | `player_event_brush`、`player_event_brush_air` | 开始刷扫和未瞄准方块 |
| `CompassItem` | `player_event_use_on_compass` | 绑定磁石，检查追踪标志、维度和位置 |
| `CushionItem` | `player_event_use_on_cushion` | 放置坐垫 |
| `DebugStickItem` | `player_event_use_on_debug` | 创造模式切换原木轴向 |
| `EndCrystalItem` | `player_event_use_on_crystal` | 黑曜石上放末地水晶 |
| `EnderEyeItem` | `player_event_use_on_eye` | 向末地传送门框架嵌入末影之眼 |
| `FireChargeItem` | `player_event_use_on_charge` | 点燃蜡烛 |
| `FireworkRocketItem` | `player_event_use_on_firework` | 对方块发射烟花 |
| `FlintAndSteelItem` | `player_event_use_on_ignite` | 打火石在石头上生火 |
| `HangingEntityItem` | `player_event_use_on_frame` | 放置物品展示框 |
| `HoneycombItem` | `player_event_use_on_wax`、`player_event_use_on_creative`、`player_event_use_on_no_wax` | 铜块上蜡、创造模式与无效目标 |
| `LeadItem` | `player_event_use_on_lead` | 把牵引的动物拴到栅栏 |
| `MapItem` | `player_event_use_on_map_banner` | 锁定地图添加和移除红色旗帜标记 |
| `MinecartItem` | `player_event_use_on_minecart` | 铁轨上放矿车 |
| `PlaceOnWaterBlockItem` | `player_event_use_on_lily` | 睡莲浮在水面 |
| `PotionItem` | `player_event_use_on_mud` | 水瓶浇土成泥并返回玻璃瓶 |
| `ShearsItem` | `player_event_use_on_shears` | 剪海带至最大年龄 |
| `SolidBucketItem` | `player_event_use_on_snow` | 放置细雪并返回空桶 |
| `SpawnEggItem` | `player_event_use_on_egg` | 刷怪蛋对方块使用 |
| `axe_strip` | `player_event_use_on_strip` | 原木去皮 |
| `axe_scrape` | `player_event_use_on_scrape` | 氧化铜刮去一层 |
| `axe_unwax` | `player_event_use_on_unwax` | 斑驳的铜块去蜡 |
| `shovel_path` | `player_event_use_on_path` | 草方块压成土径 |
| `shovel_douse` | `player_event_use_on_douse` | 熄灭营火 |
| `hoe_till` | `player_event_use_on_till`、`player_event_use_on_roots` | 泥土变耕地、缠根泥土掉垂根 |
| `shear_pumpkin` | `player_event_use_on_pumpkin` | 南瓜雕刻朝向和种子 |
| `shear_hive` | `player_event_use_on_hive` | 满蜜蜂箱掉落蜜脾并清空蜜量 |
| `shear_wire` | `player_event_use_on_tripwire` | 剪断绊线时剪切与破坏事件的顺序 |
| `honey_bottle` | `player_event_use_on_honey` | 装瓶取蜜和蜜量重置 |
| `bucket` | `player_event_use_on_fill`、`player_event_use_on_pour` | 舀水和倒水 |
| `water_bottle` | `player_event_use_on_bottle` | 玻璃瓶装水 |
| `name_tag` | `player_event_use_on_name`、`player_event_use_on_name_creative`、`player_event_use_on_name_blank` | 生存与创造命名、持久化、空白命名牌不生效 |
| `sign_dye` | `player_event_use_on_sign_dye` | 告示牌染色 |
| `sign_glow` | `player_event_use_on_sign_glow`、`player_event_use_on_sign_ink` | 告示牌发光 |
| `sign_wax` | `player_event_use_on_sign_wax` | 告示牌打蜡 |
| `spawner` | `player_event_use_on_spawner`、`player_event_use_on_spawner_op`、`player_event_use_on_spawner_guest` | 刷怪蛋改写类型，只有管理员能写入年龄 |
| `trial_spawner` | `player_event_use_on_trial`、`player_event_use_on_trial_op`、`player_event_use_on_trial_guest` | 检查普通与不祥表的类型、年龄、权重和状态 |
| `respawn_anchor` | `player_event_use_on_anchor_dry`、`player_event_use_on_anchor_water` | 主世界使用充能锚，逐刻核对破坏、放火、世界随机源、冲量和玩家接触火焰 |
| `jukebox` | `player_event_use_on_jukebox`、`player_event_use_on_jukebox_finish` | 放入、自定义名称、弹出，整首播放计时、音乐事件、世界随机源和相邻红石灯 |
| `frame_map` | `player_event_use_on_map_frame` | 把地图挂进展示框再旋转，检查地图编号和旋转档位 |
