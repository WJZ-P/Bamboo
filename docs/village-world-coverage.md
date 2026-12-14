# 村庄和世界系统对拍覆盖

每行一个可单独验证的行为。逐刻记录状态和实体变化，逐事件在操作、计时器触发或存档读回时比较。场景列使用 `mob-oracle` 的完整场景名，另两条命令代表整套事件序列。名称测试核对注册表和命令入口。共 31 项，逐刻 21 项，逐事件 10 项。

| 系统 | 行为 | 粒度 | 场景或命令 | 观察项 |
|---|---|---|---|---|
| 袭击 | 不祥之兆转袭击之兆、到期发起 | 逐刻 | `raid_flow_easy`、`raid_flow_hard_bonus` | 效果、位置、等级 |
| 袭击 | 规则关闭 | 逐事件 | `raid_gamerule_off` | 不建表 |
| 袭击 | 固定点首波和骑手 | 逐刻 | `raid_trigger_easy`、`raid_trigger_normal`、`raid_wave7_hard` | 名册、位置、坐骑 |
| 袭击 | 简单、普通、困难各波与选址 | 逐刻 | `raid_flow_easy`、`raid_flow_easy_refind`、`raid_flow_normal_reload`、`raid_flow_hard_bonus` | 波数、额外波、坐标与旗手 |
| 袭击 | 号角听众与投影 | 逐刻 | `raid_horn_range` | 六个位置各自的音效包原始字节，含水平重合、64 格边界与远端首领栏观众 |
| 袭击 | 首领栏观众进出、死亡与重新加入 | 逐刻 | `raid_bar_range`、`raid_bar_return` | 三维 96 格边界、负坐标取整、存活条件、两次检查之间的观众名单和首领栏包原始字节 |
| 袭击 | 递补旗手 | 逐刻 | `raid_mob_banner` | 拾旗 |
| 袭击 | 胜利倒计时 | 逐刻 | `raid_victory` | 结束状态 |
| 袭击 | 村庄英雄 | 逐刻 | `raid_flow_normal_reload`、`raid_flow_hard_bonus` | 获奖玩家的效果 |
| 袭击 | 村庄消失后失败 | 逐刻 | `raid_flow_loss` | 结束状态 |
| 袭击 | 村民避难和庆祝 | 逐刻 | `villager_p4_raid_bell`、`villager_p4_raid_victory` | 活动和记忆 |
| 袭击 | raids.dat 读回继续 | 逐刻 | `raid_flow_normal_reload`、`raid_reload_easy_quick`、`raid_reload_easy_late`、`raid_reload_easy_restart`、`raid_reload_easy_loss` | 名册、旗手、Boss 栏、后续波与胜负 |
| 围城 | 午夜掷骰、白天与生成 | 逐事件 | `village_siege_night_a`、`village_siege_night_b`、`village_siege_no_roll`、`village_siege_day` | 僵尸位置与计数 |
| 刷怪 | 巡逻队 | 逐事件 | `patrol_day`、`patrol_day_hard`、`patrol_day_multiplayer`、`patrol_day_village`、`patrol_night`、`patrol_gamerule_off`、`patrol_no_enemies` | 时段、队长与队员 |
| 刷怪 | 幻翼 | 逐事件 | `phantom_spawn_night`、`phantom_spawn_rested`、`phantom_spawn_day`、`phantom_spawn_off` | 失眠、白天和规则 |
| 刷怪 | 猫 | 逐事件 | `cat_spawner_village`、`cat_spawner_village_b`、`cat_spawner_few_beds`、`cat_spawner_wild`、`cat_spawner_hut`、`cat_spawner_hut_origin`、`cat_spawner_hut_outside` | 床数、村外、女巫小屋结构件和原点花色 |
| 刷怪 | 流浪商人计时 | 逐事件 | `wandering_trader_spawner`、`wandering_trader_spawner_off` | 无玩家时延迟与概率 |
| 刷怪 | 有玩家时流浪商人生成 | 逐事件 | `wandering_trader_spawner_player`、`wandering_trader_spawner_bell`、`wandering_trader_spawner_two_bells`、`wandering_trader_spawner_no_ground`、`wandering_trader_spawner_piston`、`wandering_trader_spawner_empty_piston`、`wandering_trader_spawner_shulker` | 两口钟的遍历顺序、无地面对照、目标、坐标、年龄和拴绳 |
| 村民 | 有床繁殖 | 逐刻 | `villager_life_breed` | 食物、床票、幼崽 |
| 村民 | 无空床繁殖失败 | 逐刻 | `villager_life_breed_full` | 食物与幼崽数 |
| 村民 | 床、工作站、钟的认领与释放 | 逐事件 | `villager_poi_acquire`、`poi-oracle` | 三类票数、床脚、村庄距离与存档 |
| 村民 | 大脑选择和丢失 POI | 逐刻 | `villager_p4_sleep_wake`、`villager_p4_compete`、`villager_p4_unemploy`、`villager_life_meet_square` | 床、工作站和集合点 |
| 村民 | 八卦传播 | 逐刻 | `villager_life_gossip` | 各玩家的八卦条目 |
| 村民 | 每日衰减 | 逐刻 | `villager_life_gossip_decay` | 日期边界和消失阈值 |
| 村民 | 声望和英雄价格 | 逐事件 | `trade-oracle` | 正负声望、玩家隔离和调价 |
| 村民 | 补货 | 逐刻 | `villager_trade_restock` | 使用次数和需求 |
| 村民 | 需求改变实付价格 | 逐刻 | `villager_trade_demand` | 热销涨价、负需求、堆叠上限和每笔实付数量 |
| 村民 | 治愈折扣 | 逐刻 | `zombie_villager_cure_discount`、`zombie_villager_cure_equipment`、`zombie_villager_infect_quiet_zombie_hard`、`zombie_villager_infect_quiet_victim_hard`、`trade-oracle` | 治疗者在线时转化后的声望和实付数量，另验重复治愈 |
| 村民 | 恐慌召唤铁傀儡 | 逐刻 | `villager_life_golem` | 召唤位置和记忆 |
| 村民 | 八卦召唤铁傀儡 | 逐刻 | `villager_life_gossip_golem`、`villager_life_gossip_four` | 五人召唤、四人对照与冷却 |
| 村民 | 被闪电转化 | 逐事件 | `thunder_villager_easy`、`thunder_villager_peaceful` | 女巫、持久化、钟票及和平难度对照 |

## 袭击流程的边界

玩家效果从不祥之兆开始逐刻推进。转化当刻迭代器失效，两个效果同时存在，下一刻才移除不祥之兆。袭击阶段独立计时，在平地上自行选址，逐只记录位置、坐骑和本波队长。每波生成后的下一刻注入击杀事件，比较名册、英雄、冷却和下一波。简单 3 波，普通 5 波，困难三级袭击之兆 7 波加 1 波。失败场景在首波后归还最后一张钟票。

普通场景在第一波清空后读回维度存档的 data 部分，比较读回后的英雄、进度和剩余各波。随机源不在存档中，读回时两端重新设置同一种子。另四个简单难度场景保留第二波的两名队员，分别在 20 刻清点前后载回旗手，或模拟重启后分批载回两个区块。逐刻比较每位队员、旗手、总血量、Boss 栏可见性、观众及完整添加包，继续到第三波胜利或村庄失守。两侧给同一次创建的 Boss 栏指定相同 UUID。

官方效果表使用对象身份哈希，第二刻可能先扣袭击之兆再被不祥之兆刷新，启动相差一刻。夹具固定按加入顺序遍历，先处理不祥之兆，保留官方的插入、更新、移除和到期逻辑。反序验证时，第二刻袭击之兆仍为 600，效果阶段末尾尚余 1 刻。
