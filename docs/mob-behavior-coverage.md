# 26.3 生物逐刻对拍覆盖

袭击、围城、特殊刷怪和村民交互见[村庄和世界系统对拍覆盖](village-world-coverage.md)。

[实体设计](mob-entity-design.md)中的精确模式用同一初态、地形和随机流重放每一刻。下表按官方 `DefaultAttributes` 的 93 个注册项核对，去掉玩家后有 90 种 `Mob`，另列盔甲架和人偶。行名省略 `minecraft:`。每格记录一个能定位场景的名字或前缀，可用 `--only` 筛选。同一场景可以观察多项行为。

- 有名字表示逐刻记录该行为的一个分支。只比较该场景输出的状态，不代表所有目标、所有子分支都测过。末尾下划线表示按种子、物种或难度展开的共同前缀。
- **缺** 表示需要补逐刻样本。带 **单** 的格子只有表、单次调用或局部夹具，仍按未覆盖处理。**—** 表示该类型没有选取这项常规行为。分别统计睡眠与休息、受伤反应与避险、跟随主人或亲本与手持物引诱时，任一分支有样本即列出名字。
- 骑乘包括作为骑手或坐骑，静态骑乘只覆盖挂接和位置。驯服列含豹猫信任，繁殖列含复制。工作列含采集和运输。攻击列仅记生物发动的攻击。目标列不把作为其他生物的静止靶子计为自身 AI。
- 这里只盘点生物逐刻场景，结构生成、自然刷怪表、存档和单元测试不填入逐刻格。表内的缺口表示测试范围，不能据此判断实现是否缺失。

## 覆盖统计

每种实体在每列只计一次，多个行为共用的场景会分别计入相应列。92 种实体共 920 格，459 格有逐刻样本。统计只说明场景是否存在，已知差异见末尾的行为说明。

| 行为 | 逐刻 | 单 | 缺 | — |
| --- | ---: | ---: | ---: | ---: |
| 目标或大脑 | 89 | 0 | 0 | 3 |
| 繁殖 | 29 | 0 | 0 | 63 |
| 驯服 | 13 | 0 | 0 | 79 |
| 骑乘 | 29 | 0 | 0 | 63 |
| 交易或工作 | 8 | 0 | 0 | 84 |
| 受伤或逃跑 | 92 | 0 | 0 | 0 |
| 睡觉 | 5 | 0 | 0 | 87 |
| 跟随 | 44 | 0 | 0 | 48 |
| 攻击 | 59 | 0 | 0 | 33 |
| 特殊能力 | 91 | 0 | 0 | 1 |
| 合计 | 459 | 0 | 0 | 461 |

## 常见敌对生物

| 类型 | 目标或大脑 | 繁殖 | 驯服 | 骑乘 | 交易或工作 | 受伤或逃跑 | 睡觉 | 跟随 | 攻击 | 特殊能力 |
| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |
| `zombie` | `zombie_flat_chase_` | — | — | `zombie_ride_chicken` | — | `zombie_reinforce_` | — | — | `zombie_ride_melee` | `zombie_door_` |
| `skeleton` | `skeleton_bow_normal` | — | — | `spider_ride_chase` | — | `activity_hostile_skeleton_wolf` | — | — | `skeleton_bow_normal` | `skeleton_freeze` |
| `creeper` | `creeper_chase_` | — | — | — | — | `creeper_avoid_cat` | — | — | `creeper_ignited` | `creeper_powered` |
| `spider` | `spider_chase_` | — | — | `spider_ride_jockey` | — | `activity_hostile_spider_armadillo` | — | — | `spider_chase_` | `spider_wall` |
| `enderman` | `enderman_stare` | — | — | — | — | `enderman_arrow` | — | — | `enderman_stare` | `enderman_place` |
| `witch` | `witch_drink_speed` | — | — | — | — | `activity_hostile_witch_heal` | — | — | `witch_throw_near` | `witch_drink_fire` |
| `drowned` | `drowned_water_chase_3` | — | — | `nautilus_jockey` | — | `activity_hostile_drowned_hurt` | — | — | `drowned_flat_chase_3` | `drowned_swim_up_3` |
| `phantom` | `phantom_hunt` | — | — | — | — | `phantom_cat` | — | — | `phantom_hunt` | `phantom_burn` |

## 农场、坐骑和伙伴

| 类型 | 目标或大脑 | 繁殖 | 驯服 | 骑乘 | 交易或工作 | 受伤或逃跑 | 睡觉 | 跟随 | 攻击 | 特殊能力 |
| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |
| `cow` | `flat_` | `interact_breed` | — | — | — | `panic_` | — | `activity_farm_cow_parent` | — | `interact_milk` |
| `sheep` | `sheep_eat` | `sheep_breed_` | — | — | — | `activity_farm_sheep_panic` | — | `activity_farm_sheep_parent` | — | `sheep_shear` |
| `pig` | `pig_rod_tempt` | `pig_breed` | — | `pig_ride` | — | `activity_farm_pig_panic` | — | `activity_farm_pig_parent` | — | `pig_saddle` |
| `chicken` | `chicken_flap` | `chicken_breed` | — | `zombie_ride_chicken` | — | `activity_farm_chicken_panic` | — | `activity_farm_chicken_parent` | — | `chicken_lay` |
| `horse` | `zombie_equine_graze_6_` | `activity_breed_horse` | `zombie_equine_tame_6` | `zombie_equine_buck_6` | — | `zombie_equine_hurt_6` | — | `activity_farm_horse_parent` | — | `zombie_equine_graze_6_` |
| `donkey` | `zombie_equine_graze_7_` | `activity_breed_donkey` | `zombie_equine_tame_7` | `zombie_equine_buck_7` | — | `activity_farm_donkey_panic` | — | `activity_farm_donkey_parent` | — | `activity_mount_donkey_chest` |
| `mule` | `zombie_equine_graze_8_` | — | `zombie_equine_tame_8` | `zombie_equine_buck_8` | — | `zombie_equine_hurt_8` | — | `activity_farm_mule_parent` | — | `activity_mount_mule_chest` |
| `wolf` | `wolf_wander_` | `wolf_breed` | `wolf_tame_` | — | — | `activity_farm_wolf_fire` | — | `wolf_follow_`、`wolf_owner_legacy_` | `wolf_hunt_sheep` | `wolf_wet` |
| `cat` | `cat_idle` | `cat_breed` | `cat_tempt_tame` | — | — | `cat_avoid_player` | `cat_lie_bed` | `activity_farm_cat_owner` | `cat_hunt_rabbit` | `cat_sit_furnace` |
| `parrot` | `parrot_idle`、`parrot_hover` | — | `parrot_tame` | `parrot_shoulder_jump` | — | `activity_farm_parrot_fire` | — | `zombie_parrot_follow_` | — | `parrot_imitate` |
| `villager` | `villager_life_meet_walk` | `villager_life_breed` | — | — | `villager_trade_restock` | `villager_brain_panic_hurt` | `villager_p4_sleep_wake` | `villager_trade_follow` | — | `villager_life_gossip` |
| `iron_golem` | `golem_iron_idle` | — | — | — | — | `activity_hostile_iron_golem_hurt` | — | — | `golem_iron_attack` | `golem_offer_flower_` |
| `bee` | `bee_full_hive_cycle` | `activity_breed_bee` | — | — | `bee_full_pollinate_crop` | `bee_full_anger_swarm` | `bee_full_night` | `activity_bee_parent` | `bee_full_anger_swarm` | `bee_full_switch_hive` |

## 其他陆地动物

| 类型 | 目标或大脑 | 繁殖 | 驯服 | 骑乘 | 交易或工作 | 受伤或逃跑 | 睡觉 | 跟随 | 攻击 | 特殊能力 |
| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |
| `armadillo` | `armadillo_wander_` | `activity_wild_armadillo_breed` | — | — | — | `armadillo_hurt` | — | `armadillo_tempt` | — | `armadillo_brush` |
| `camel` | `camel_wander_` | `activity_wild_camel_breed` | — | `player_event_ride_camel_two_players` | — | `camel_hurt` | — | `camel_tempt` | — | `camel_sit_stand` |
| `fox` | `fox_day_` | `activity_wild_fox_breed` | — | — | — | `fox_flee_player` | `fox_sleep_roof` | `activity_wild_fox_parent` | `fox_hunt_chicken` | `fox_berries` |
| `goat` | `goat_wander_` | `goat_breed` | — | — | — | `activity_wild_goat_panic` | — | `goat_tempt` | `goat_ram_cow` | `goat_long_jump` |
| `llama` | `zombie_equine_graze_9_` | `activity_breed_llama` | `zombie_equine_tame_9` | `zombie_equine_buck_9` | — | `activity_farm_llama_panic` | — | `zombie_caravan_leashed` | `zombie_equine_llama_wolf_near` | `llama_spit` |
| `mooshroom` | `mooshroom_baby` | `mooshroom_breed_red` | — | — | — | `activity_farm_mooshroom_panic` | — | `activity_farm_mooshroom_parent` | — | `mooshroom_stew` |
| `ocelot` | `ocelot_idle` | `ocelot_breed` | `ocelot_tempt_trust` | — | — | `ocelot_avoid_player` | — | `activity_farm_ocelot_tempt` | `ocelot_hunt_chicken` | `ocelot_tempt_trust` |
| `panda` | `panda_idle` | `panda_breed` | — | — | — | `activity_special_panda_fire` | — | `activity_special_panda_tempt` | `activity_special_panda_retaliate` | `panda_sneeze` |
| `polar_bear` | `polar_bear_warn` | — | — | — | — | `polar_bear_panic_fire` | — | `activity_wild_polar_bear_parent` | `polar_bear_fight_cub` | `polar_bear_fight_fox` |
| `rabbit` | `rabbit_hop_` | `activity_breed_rabbit` | — | — | — | `rabbit_flee_player` | — | `activity_farm_rabbit_tempt` | `rabbit_killer_hunts` | `rabbit_raid` |
| `sniffer` | `sniffer_wander_11` | `sniffer_breed` | — | — | `sniffer_dig_` | `sniffer_interrupted` | — | `activity_wild_sniffer_tempt` | — | `sniffer_leashed` |
| `strider` | `strider_lava_stroll_` | `lava_strider_breed` | — | `strider_jockey_` | — | `strider_hurt` | — | `strider_tempt` | — | `strider_shiver_` |
| `trader_llama` | `zombie_caravan_leashed` | `activity_breed_trader_llama` | `activity_mount_trader_llama_tame` | `activity_mount_trader_llama_tame` | — | `activity_farm_trader_llama_panic` | — | `zombie_caravan_leashed` | `wt_defend` | `wt_releash` |
| `turtle` | `zombie_turtle_ai_beach_` | `zombie_turtle_egg_lay_` | — | — | — | `activity_farm_turtle_panic` | — | `activity_farm_turtle_tempt` | — | `zombie_turtle_egg_go_home` |

## 水生、两栖和飞行生物

| 类型 | 目标或大脑 | 繁殖 | 驯服 | 骑乘 | 交易或工作 | 受伤或逃跑 | 睡觉 | 跟随 | 攻击 | 特殊能力 |
| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |
| `allay` | `allay_look_cow` | `allay_duplicate` | — | — | `allay_note_block` | `activity_special_allay_panic` | — | `allay_give_player` | — | `allay_dance` |
| `axolotl` | `axolotl_ai_swim_` | `activity_pool_axolotl_breed` | — | — | — | `axolotl_ai_play_dead` | — | `activity_pool_axolotl_tempt` | `axolotl_ai_hunt_squid` | `axolotl_ai_land` |
| `bat` | `bat_open` | — | — | — | — | `bat_hurt` | `bat_wake` | — | — | `bat_low` |
| `cod` | `cod_swim` | — | — | — | — | `cod_avoid_player` | — | `activity_pool_cod_school` | — | `cod_beached` |
| `dolphin` | `dolphin_grace_swimming` | — | — | — | `dolphin_treasure_swim` | `activity_pool_dolphin_retaliate` | — | `dolphin_grace_swimming` | `activity_pool_dolphin_retaliate` | `dolphin_land` |
| `frog` | `frog_wander_` | `frog_breed` | — | — | — | `frog_hurt` | — | `activity_special_frog_tempt` | `frog_tongue_close` | `frog_long_jump` |
| `glow_squid` | `glow_squid_swim` | — | — | — | — | `glow_squid_hurt` | — | — | — | `glow_squid_hurt` |
| `happy_ghast` | `happy_ghast_ai_adult` | — | — | `happy_ghast_ai_ride` | — | `activity_special_happy_ghast_panic` | — | `happy_ghast_ai_tempt` | — | `happy_ghast_ai_grow` |
| `nautilus` | `nautilus_swim` | `nautilus_breed` | `activity_pool_nautilus_tame` | `nautilus_saddle` | — | `activity_pool_nautilus_hurt` | — | `activity_pool_nautilus_tempt` | `activity_pool_nautilus_charge` | `activity_pool_nautilus_charge` |
| `pufferfish` | `pufferfish_puff` | — | — | — | — | `activity_pool_pufferfish_panic` | — | — | `pufferfish_puff` | `pufferfish_puff` |
| `salmon` | `salmon_swim` | — | — | — | — | `activity_pool_salmon_panic` | — | `activity_pool_salmon_school` | — | `activity_pool_salmon_school` |
| `squid` | `squid_swim` | — | — | — | — | `squid_hurt` | — | — | — | `squid_beached` |
| `tadpole` | `tadpole_swim_` | — | — | — | — | `tadpole_hurt` | — | `tadpole_tempt` | — | `tadpole_grow_up` |
| `tropical_fish` | `tropical_fish_swim` | — | — | — | — | `activity_pool_tropical_fish_panic` | — | `activity_pool_tropical_fish_school` | — | `activity_pool_tropical_fish_school` |
| `zombie_nautilus` | `activity_pool_zombie_nautilus_tempt` | — | `activity_pool_zombie_nautilus_tame` | `nautilus_jockey` | — | `activity_pool_zombie_nautilus_hurt` | — | `activity_pool_zombie_nautilus_tempt` | `activity_pool_zombie_nautilus_charge` | `activity_pool_zombie_nautilus_charge` |

## 村庄、袭击和其他主世界生物

| 类型 | 目标或大脑 | 繁殖 | 驯服 | 骑乘 | 交易或工作 | 受伤或逃跑 | 睡觉 | 跟随 | 攻击 | 特殊能力 |
| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |
| `bogged` | `bogged_bow_normal` | — | — | — | — | `activity_hostile_bogged_wolf` | — | — | `bogged_bow_normal` | `bogged_shear` |
| `breeze` | `breeze_slide` | — | — | — | — | `activity_enemy_breeze_hurt` | — | — | `breeze_shoot` | `breeze_jump` |
| `camel_husk` | `activity_wild_hurt_camel_husk_alone` | — | — | `camel_husk_ride_static` | — | `activity_wild_hurt_camel_husk_ridden` | — | `activity_wild_husk_tempt` | — | `activity_enemy_husk_jockey` |
| `cave_spider` | `cave_spider_chase` | — | — | — | — | `activity_hostile_cave_spider_armadillo` | — | — | `cave_spider_chase` | `activity_enemy_cave_spider_poison` |
| `copper_golem` | `copper_golem_transport` | — | — | — | `copper_golem_transport` | `activity_special_copper_golem_panic` | — | — | — | `copper_golem_oxidize` |
| `creaking` | `creaking_watched` | — | — | — | — | `creaking_hurt` | — | — | `creaking_chase` | `creaking_heart_removed` |
| `elder_guardian` | `elder_home_far` | — | — | — | — | `activity_enemy_elder_guardian_laser` | — | — | `laser_player_elder` | `elder_fatigue_survival` |
| `evoker` | `evoker_summon` | — | — | `evoker_raid_ride` | — | `evoker_raid_hurt` | — | — | `evoker_fangs_line` | `evoker_wololo` |
| `giant` | — | — | — | — | — | `activity_other_giant_hurt` | — | — | — | — |
| `guardian` | `guardian_swim` | — | — | — | — | `guardian_thorns_static` | — | — | `laser_player_normal` | `guardian_flop` |
| `husk` | `zombie_husk` | — | — | `activity_enemy_husk_jockey` | — | `activity_hostile_husk_hurt` | — | — | `zombie_husk_hunger_` | `activity_enemy_husk_sun` |
| `illusioner` | `illusioner_blind_arrow` | — | — | — | — | `illusioner_enemy_hurt` | — | — | `illusioner_blind_arrow` | `illusioner_blind_arrow` |
| `parched` | `parched_bow_normal` | — | — | `activity_enemy_husk_jockey` | — | `activity_hostile_parched_wolf` | — | — | `parched_bow_normal` | `parched_burn_day` |
| `pillager` | `pillager_patrol` | — | — | `activity_raid_pillager_ride` | — | `activity_raid_pillager_hurt` | — | `pillager_patrol` | `pillager_crossbow_normal` | `raid_mob_banner` |
| `ravager` | `raid_mob_ravager_crops` | — | — | `activity_raid_vindicator_ride` | — | `activity_raid_ravager_hurt` | — | — | `raid_mob_ravager_roar` | `raid_mob_ravager_crops` |
| `silverfish` | `silverfish_merge` | — | — | — | — | `silverfish_wake` | — | — | `silverfish_melee` | `silverfish_merge` |
| `skeleton_horse` | `skeleton_horse_ride_chase` | — | `undead_horse_tick` | `skeleton_horse_ride_chase` | — | `activity_enemy_skeleton_horse_hurt` | — | `activity_enemy_skeleton_horse_follow` | — | `undead_horse_tick` |
| `slime` | `slime_hop_` | — | — | — | — | `slime_split_` | — | — | `slime_chase_` | `slime_water` |
| `snow_golem` | `golem_snow_idle` | — | — | — | — | `golem_snow_wet` | — | — | `golem_snow_shoot` | `golem_snow_shear` |
| `stray` | `stray_bow_normal` | — | — | — | — | `activity_hostile_stray_wolf` | — | — | `stray_bow_normal` | `stray_bow_hard` |
| `sulfur_cube` | `sulfur_cube_hop` | — | — | — | — | `sulfur_cube_hurt` | — | `sulfur_cube_tempt` | — | `sulfur_cube_swallow` |
| `vex` | `vex_charge` | — | — | — | — | `activity_enemy_vex_hurt` | — | — | `vex_charge` | `vex_life` |
| `vindicator` | `raid_mob_vindicator_door` | — | — | `activity_raid_vindicator_ride` | — | `activity_raid_vindicator_hurt` | — | — | `activity_raid_vindicator_attack` | `raid_mob_vindicator_door` |
| `wandering_trader` | `wt_wander` | — | — | — | `wt_trade` | `wt_avoid_zombie` | — | — | — | `wt_drink_night` |
| `warden` | `warden_investigate` | — | — | — | — | `warden_projectile` | — | — | `warden_sonic_boom` | `warden_emerge` |
| `zombie_horse` | `undead_horse_tick` | — | `undead_horse_tick` | `activity_other_zombie_horse_ride` | — | `activity_other_zombie_horse_hurt` | — | `activity_other_zombie_horse_tempt` | — | `activity_other_zombie_horse_armor` |
| `zombie_villager` | `zombie_villager_sunburn` | — | — | — | — | `activity_other_zombie_villager_hurt` | — | — | `activity_other_zombie_villager_chase` | `zombie_villager_cure_bed` |

## 下界、末地及首领

| 类型 | 目标或大脑 | 繁殖 | 驯服 | 骑乘 | 交易或工作 | 受伤或逃跑 | 睡觉 | 跟随 | 攻击 | 特殊能力 |
| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |
| `blaze` | `nether_blaze_idle` | — | — | — | — | `nether_blaze_water` | — | — | `nether_blaze_player` | `nether_blaze_high` |
| `endermite` | `endermite_target` | — | — | — | — | `activity_other_endermite_hurt` | — | — | `endermite_melee` | `endermite_life` |
| `ender_dragon` | `activity_dragon_crystal` | — | — | — | — | `activity_dragon_crystal` | — | — | `activity_dragon_flame` | `activity_dragon_crystal` |
| `ghast` | `nether_ghast_idle` | — | — | — | — | `nether_ghast_deflect` | — | — | `nether_ghast_player` | `nether_ghast_player_no_grief` |
| `hoglin` | `nether_hoglin_idle_11` | `activity_other_hoglin_breed` | — | `nether_hoglin_piglin_ride` | — | `nether_hoglin_baby_flee` | — | `activity_other_hoglin_follow` | `nether_hoglin_player` | `nether_hoglin_zombify` |
| `magma_cube` | `magma_cube_hop_` | — | — | — | — | `magma_cube_split_` | — | — | `magma_cube_chase_` | `magma_cube_lava` |
| `piglin` | `piglin_idle` | — | — | `nether_hoglin_piglin_ride` | `piglin_barter_interact` | `piglin_hurt_group` | — | `piglin_extra_follow` | `piglin_attack` | `piglin_zombify` |
| `piglin_brute` | `piglin_brute_home` | — | — | — | — | `piglin_extra_brute_hurt` | — | — | `piglin_brute_attack` | `piglin_extra_brute_zombify` |
| `shulker` | `shulker_idle` | `shulker_duplicate` | — | — | — | `shulker_hurt` | — | — | `shulker_attack` | `shulker_teleport` |
| `wither` | `wither_invul` | — | — | — | — | `wither_arrow` | — | — | `wither_skull` | `wither_explode` |
| `wither_skeleton` | `wither_skeleton_stroll` | — | — | — | — | `activity_hostile_wither_skeleton_wolf` | — | — | `wither_skeleton_chase_` | `wither_skeleton_sun` |
| `zoglin` | `nether_zoglin_cow` | — | — | — | — | `activity_other_zoglin_hurt` | — | — | `nether_zoglin_player` | `nether_zoglin_kill` |
| `zombified_piglin` | `zombified_piglin_stroll` | — | — | `strider_jockey_` | — | `zombified_piglin_anger_` | — | — | `zombified_piglin_group` | `zombified_piglin_universal_` |

## 另列的活体

| 类型 | 目标或大脑 | 繁殖 | 驯服 | 骑乘 | 交易或工作 | 受伤或逃跑 | 睡觉 | 跟随 | 攻击 | 特殊能力 |
| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |
| `armor_stand` | — | — | — | — | — | `armor_stand_break` | — | — | — | `armor_stand_cart_near` |
| `mannequin` | — | — | — | — | — | `mannequin_hurt` | — | — | — | `mannequin_immovable` |

## 常见行为的边界

| 行为 | 逐刻场景 | 核对内容 |
| --- | --- | --- |
| 村民工作 | `villager_p4_farmer`、`villager_p4_bonemeal` | 职业活动、农田和物品变化 |
| 村民交易与补货 | `villager_trade_follow`、`villager_trade_restock`、`villager_trade_levelup` | 交易对象、报价使用次数、补货和升级 |
| 村民睡觉 | `villager_p4_sleep_wake` | 夜间占床、睡眠位置和清晨唤醒 |
| 村民聚会 | `villager_life_meet_walk`、`villager_life_meet_square` | 自行认领钟，按日程走到集合点，在广场主动找人交谈并交换八卦 |
| 村民恐慌 | `villager_brain_panic_hurt`、`villager_brain_panic_zombie`、`villager_life_golem` | 受伤、发现威胁、恐慌和召唤铁傀儡 |
| 蜜蜂 | `bee_full_hive_cycle`、`bee_full_night`、`bee_full_rain` | 真正运行目标、飞行和蜂巢逻辑。旧的 `bee_ai_` 关闭 AI，只看状态变化 |
| 猪和炽足兽 | `pig_ride`、`strider_ride` | 加速期间逐刻比速度和朝向，空手切换控制的连续动作另有单元测试 |
| 马科 | `zombie_equine_` | 名字沿用多生物夹具，6、7、8、9 依次是马、驴、骡、羊驼。骡不能繁殖 |
| 骆驼 | `activity_wild_camel_breed`、`activity_wild_camel_injured`、`activity_wild_camel_ridden` | 比较幼崽和亲本。受伤后未回满血或载有乘客时，进食发情也不能配对 |
| 尸壳骆驼 | `activity_wild_hurt_camel_`、`activity_wild_husk_tempt` | 两种骆驼各比空背和载客时的惊逃、朝向和坐姿。尸壳骆驼受兔脚引诱，攻击由骑手发动 |
| 袭击骑手 | `activity_raid_pillager_ride`、`activity_raid_vindicator_ride`、`evoker_raid_ride` | 按袭击波次的三种搭配，让劫掠兽载着骑手追逐玩家。比较座位、双方朝向和施法时的路径 |
| 群游鱼 | `activity_pool_cod_school`、`activity_pool_salmon_school`、`activity_pool_tropical_fish_school` | 三条同种鱼自行结群。逐刻核对首领、群体大小、路径、三种鲑鱼尺寸和热带鱼的花纹颜色 |
| 鹦鹉螺 | `activity_pool_nautilus_`、`activity_pool_zombie_nautilus_` | 用鳕鱼引诱，用河豚驯服，受伤后对水中攻击者冲撞并进入冷却 |
| 熊猫 | `activity_special_panda_fire`、`activity_special_panda_retaliate` | 环境伤害触发惊逃，普通熊猫受玩家攻击后反击一次 |
| 快乐恶魂幼崽 | `activity_special_ghast_player`、`activity_special_ghast_adult` | 同时有玩家和成年同类时优先跟随玩家。没有玩家时跟随成年同类 |
| 硫磺立方怪 | `sulfur_cube_hurt` | 空腹与吞入免疫摔伤方块时，施加相同的摔落伤害，逐刻比较血量和后续运动 |
| 尸壳与焦骸 | `activity_enemy_husk_jockey` | 尸壳在前座驱动坐骑追玩家，后座焦骸持弓独立寻路。两名骑手都随坐骑转身 |
| 远古守卫者 | `activity_enemy_elder_guardian_laser`、`activity_enemy_elder_guardian_hurt` | 分别在锁定玩家后和锁定前受击。后者水中摆动在部分平台有浮点末位差，仍逐位比较 |
| 巨人 | `activity_other_giant_idle`、`activity_other_giant_hurt` | `Giant` 没有覆写 `registerGoals`，只提供属性和寻路权重。玩家在旁时保持原位，受到无击退伤害后掉血但不选敌，没有另列的特殊能力 |
| 流浪商人 | `wt_trade` | `WanderingTrader.registerGoals` 注册注视交易对象的目标，`TradeWithPlayerGoal.start` 停止导航。没有跟随或引诱目标 |
| 猪灵 | `piglin_extra_loved`、`piglin_extra_follow` | 分别验证手持金锭的玩家成为注视目标、空手玩家成为行走目标。两位玩家都穿金甲 |
| 疣猪兽 | `activity_other_hoglin_breed` | 创造玩家喂两只成年疣猪兽绯红菌，比较双方的配偶记忆、幼崽、持久化状态和经验球 |
| 亡灵坐骑 | `activity_other_zombie_horse_sun`、`activity_other_zombie_horse_armor`、`activity_other_zombie_nautilus_` | 晒太阳时检查身体栏装备能否遮阳，同时比较僵尸鹦鹉螺在陆地上的氧气值 |
| 末影龙 | `activity_dragon_crystal`、`activity_dragon_flame` | 在末地逐刻比较身体各部位、阶段、生命值与事件。分别触发飞行受击和水晶治疗，以及坐姿扫视、吼叫和喷吐龙息 |
| 人偶 | `mannequin_hurt`、`mannequin_immovable` | 比较自由落体与固定状态下的人偶受击后的血量、受伤计时和位置速度 |

## 已知平台差异

### ARM64 上远古守卫者受击后的水中摆动

`activity_enemy_elder_guardian_hurt` 第 4 至 17 刻出现 14 行差异，涉及 `z`、`dy` 和 `dz` 共 20 个字段值，最大绝对差为 `8.326672684688674e-17`。第 18 至 80 刻逐位一致。锁定玩家后受击的 `activity_enemy_elder_guardian_laser` 没有这组差异。

第 4 刻，`GuardianMoveControl.tick` 分别对摆动相位和朝向弧度取正弦。相同输入在 ARM64 上的末位舍入结果如下。

| 输入 | 官方 Math.sin | 本机 f64::sin |
| ---: | ---: | ---: |
| 8388610.0 | -0.9998419264492278 | -0.9998419264492276 |
| 4.71238899230957 | -1.0 | -0.9999999999999999 |

把两项依次代入 `sin(相位) × 0.05 × sin(朝向) × 0.9`，得到该刻官方 `dz = 0.044992886690215256`，本机 `dz = 0.04499288669021524`。这 14 行计入场景差异，另有 12 行 `Mth.COS_TAB` 表头差异。两者都保留逐位比较。
