# 26.3 战斗和物品逐刻对拍覆盖

附魔和状态效果分别按注册表列出 43 项和 40 项，行名省略命名空间。物品按用法列出 34 项。表中使用完整场景名，多场景以顿号分隔。移动和实体夹具在观察列另注。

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
| `bow` | `player_event_hurt_pvp_shot_bow` | 拉弓、松手和命中 |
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
| `wind_charge` | `player_event_hurt_pvp_shot_wind_charge` | 命中玩家的冲量 |
| `experience_bottle` | `thrown_experience_bottle` | 命中后生成经验球 |
| `mace` | `player_event_hurt_pvp_mace_smash` | 重锤下砸 |
| `iron_spear` | `player_attack_spear_stab_lunge` | 手持矛刺击 |
| `golden_dandelion` | `player_event_hands_off_golden_dandelion_baby_chicken` | 副手使用 |
