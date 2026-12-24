import { language } from "../../i18n/index.ts";

/**
 * 物品和附魔的中文名。后端给的是官方英文名；一千六百多种逐个写太大，所以常见的写全，成套的（木头、石头、颜色、
 * 工具、盔甲）按「材料 + 形状」拼。拼不出来的照英文名显示，不会猜。
 *
 * Chinese names for items and enchantments. The backend gives the official English one. Common items are
 * listed and whole families are put together from material and shape; anything else stays in English.
 */
const table = (...lines: readonly string[]) =>
  new Map(lines.join(" ").split(" ").map((pair) => pair.split(":") as [string, string]));

const ITEMS = table(
  "stone:石头 granite:花岗岩 diorite:闪长岩 andesite:安山岩 deepslate:深板岩 cobbled_deepslate:深板岩圆石 calcite:方解石 tuff:凝灰岩", // verbatim
  "dripstone_block:滴水石块 pointed_dripstone:滴水石锥 grass_block:草方块 dirt:泥土 coarse_dirt:砂土 podzol:灰化土 rooted_dirt:缠根泥土 mud:泥巴", // verbatim
  "packed_mud:泥坯 cobblestone:圆石 bedrock:基岩 sand:沙子 red_sand:红沙 gravel:沙砾 suspicious_sand:可疑的沙子 suspicious_gravel:可疑的沙砾", // verbatim
  "nether_gold_ore:下界金矿石 nether_quartz_ore:下界石英矿石 ancient_debris:远古残骸 raw_iron_block:粗铁块 raw_copper_block:粗铜块 raw_gold_block:粗金块", // verbatim
  "coal_block:煤炭块 iron_block:铁块 gold_block:金块 diamond_block:钻石块 netherite_block:下界合金块 emerald_block:绿宝石块 lapis_block:青金石块", // verbatim
  "redstone_block:红石块 quartz_block:石英块 amethyst_block:紫水晶块 copper_block:铜块 resin_block:树脂块 slime_block:黏液块 honey_block:蜂蜜块", // verbatim
  "honeycomb_block:蜜脾块 bone_block:骨块 hay_block:干草捆 dried_kelp_block:干海带块 snow_block:雪块 moss_block:苔藓块 magma_block:岩浆块", // verbatim
  "nether_wart_block:下界疣块 warped_wart_block:诡异疣块 heavy_core:沉重核心 sponge:海绵 wet_sponge:湿海绵 glass:玻璃 tinted_glass:遮光玻璃", // verbatim
  "glass_pane:玻璃板 cobweb:蜘蛛网 short_grass:矮草丛 tall_grass:高草丛 fern:蕨 large_fern:大型蕨 bush:灌木丛 azalea:杜鹃花丛", // verbatim
  "flowering_azalea:盛开的杜鹃花丛 dead_bush:枯萎的灌木 firefly_bush:萤火虫灌木丛 seagrass:海草 sea_pickle:海泡菜 kelp:海带 dried_kelp:干海带", // verbatim
  "dandelion:蒲公英 poppy:虞美人 blue_orchid:兰花 allium:绒球葱 azure_bluet:蓝花美耳草 red_tulip:红色郁金香 orange_tulip:橙色郁金香", // verbatim
  "white_tulip:白色郁金香 pink_tulip:粉红色郁金香 oxeye_daisy:滨菊 cornflower:矢车菊 lily_of_the_valley:铃兰 wither_rose:凋灵玫瑰", // verbatim
  "torchflower:火把花 torchflower_seeds:火把花种子 pitcher_plant:瓶子草 pitcher_pod:瓶子草荚果 spore_blossom:孢子花 sunflower:向日葵 lilac:丁香", // verbatim
  "rose_bush:玫瑰丛 peony:牡丹 pink_petals:粉红色花簇 wildflowers:野花簇 brown_mushroom:棕色蘑菇 red_mushroom:红色蘑菇 crimson_fungus:绯红菌", // verbatim
  "warped_fungus:诡异菌 crimson_roots:绯红菌索 warped_roots:诡异菌索 nether_sprouts:下界苗 weeping_vines:垂泪藤 twisting_vines:缠怨藤", // verbatim
  "sugar_cane:甘蔗 cactus:仙人掌 cactus_flower:仙人掌花 vine:藤蔓 lily_pad:睡莲 glow_lichen:发光地衣 hanging_roots:垂根 big_dripleaf:大型垂滴叶", // verbatim
  "small_dripleaf:小型垂滴叶 bamboo:竹子 bamboo_block:竹块 stripped_bamboo_block:去皮竹块 bamboo_mosaic:竹马赛克 mangrove_propagule:红树胎生苗", // verbatim
  "mangrove_roots:红树根 muddy_mangrove_roots:沾泥的红树根 crimson_nylium:绯红菌岩 warped_nylium:诡异菌岩 mycelium:菌丝体 mushroom_stem:蘑菇柄", // verbatim
  "bricks:红砖块 bookshelf:书架 decorated_pot:饰纹陶罐 obsidian:黑曜石 crying_obsidian:哭泣的黑曜石 torch:火把 soul_torch:灵魂火把", // verbatim
  "copper_torch:铜火把 redstone_torch:红石火把 end_rod:末地烛 chorus_plant:紫颂植株 chorus_flower:紫颂花 chorus_fruit:紫颂果", // verbatim
  "popped_chorus_fruit:爆裂紫颂果 purpur_block:紫珀块 purpur_pillar:紫珀柱 spawner:刷怪笼 creaking_heart:嘎枝之心 chest:箱子 trapped_chest:陷阱箱", // verbatim
  "ender_chest:末影箱 copper_chest:铜箱子 crafting_table:工作台 crafter:合成器 furnace:熔炉 smoker:烟熏炉 blast_furnace:高炉 ladder:梯子 snow:雪", // verbatim
  "ice:冰 packed_ice:浮冰 blue_ice:蓝冰 clay:黏土块 clay_ball:黏土球 jukebox:唱片机 pumpkin:南瓜 carved_pumpkin:雕刻过的南瓜", // verbatim
  "jack_o_lantern:南瓜灯 melon:西瓜 netherrack:下界岩 soul_sand:灵魂沙 soul_soil:灵魂土 basalt:玄武岩 smooth_basalt:平滑玄武岩", // verbatim
  "blackstone:黑石 gilded_blackstone:镶金黑石 glowstone:荧石 glowstone_dust:荧石粉 shroomlight:菌光体 iron_bars:铁栏杆 copper_bars:铜栏杆", // verbatim
  "iron_chain:铁锁链 copper_chain:铜锁链 sculk:幽匿块 sculk_vein:幽匿脉络 sculk_catalyst:幽匿催发体 sculk_shrieker:幽匿尖啸体", // verbatim
  "sculk_sensor:幽匿感测体 calibrated_sculk_sensor:校频幽匿感测体 enchanting_table:附魔台 end_portal_frame:末地传送门框架 end_stone:末地石", // verbatim
  "dragon_egg:龙蛋 command_block:命令方块 beacon:信标 anvil:铁砧 chipped_anvil:开裂的铁砧 damaged_anvil:损坏的铁砧 quartz_pillar:石英柱", // verbatim
  "barrier:屏障 light:光源方块 structure_block:结构方块 structure_void:结构空位 jigsaw:拼图方块 terracotta:陶瓦 sea_lantern:海晶灯 prismarine:海晶石", // verbatim
  "turtle_egg:海龟蛋 sniffer_egg:嗅探兽蛋 dried_ghast:失水恶魂 conduit:潮涌核心 scaffolding:脚手架 redstone:红石粉 repeater:红石中继器", // verbatim
  "comparator:红石比较器 piston:活塞 sticky_piston:黏性活塞 observer:侦测器 hopper:漏斗 dispenser:发射器 dropper:投掷器 lectern:讲台 target:标靶", // verbatim
  "lever:拉杆 lightning_rod:避雷针 daylight_detector:阳光探测器 tripwire_hook:绊线钩 tnt:TNT redstone_lamp:红石灯 note_block:音符盒", // verbatim
  "light_weighted_pressure_plate:轻质测重压力板 heavy_weighted_pressure_plate:重质测重压力板 powered_rail:动力铁轨 detector_rail:探测铁轨", // verbatim
  "rail:铁轨 activator_rail:激活铁轨 saddle:鞍 minecart:矿车 chest_minecart:运输矿车 furnace_minecart:动力矿车 tnt_minecart:TNT矿车", // verbatim
  "hopper_minecart:漏斗矿车 command_block_minecart:命令方块矿车 carrot_on_a_stick:胡萝卜钓竿 warped_fungus_on_a_stick:诡异菌钓竿", // verbatim
  "phantom_membrane:幻翼膜 elytra:鞘翅 bamboo_raft:竹筏 bamboo_chest_raft:运输竹筏 turtle_helmet:海龟壳 turtle_scute:海龟鳞甲", // verbatim
  "armadillo_scute:犰狳鳞甲 wolf_armor:狼铠 flint_and_steel:打火石 flint:燧石 bowl:碗 apple:苹果 golden_apple:金苹果", // verbatim
  "enchanted_golden_apple:附魔金苹果 bow:弓 arrow:箭 spectral_arrow:光灵箭 tipped_arrow:药箭 crossbow:弩 trident:三叉戟 mace:重锤 shield:盾牌", // verbatim
  "coal:煤炭 charcoal:木炭 diamond:钻石 emerald:绿宝石 lapis_lazuli:青金石 quartz:下界石英 amethyst_shard:紫水晶碎片 echo_shard:回响碎片", // verbatim
  "raw_iron:粗铁 raw_copper:粗铜 raw_gold:粗金 iron_ingot:铁锭 copper_ingot:铜锭 gold_ingot:金锭 netherite_ingot:下界合金锭", // verbatim
  "netherite_scrap:下界合金碎片 iron_nugget:铁粒 gold_nugget:金粒 copper_nugget:铜粒 stick:木棍 string:线 feather:羽毛 gunpowder:火药", // verbatim
  "wheat_seeds:小麦种子 wheat:小麦 bread:面包 pumpkin_seeds:南瓜种子 melon_seeds:西瓜种子 beetroot:甜菜根 beetroot_seeds:甜菜种子", // verbatim
  "beetroot_soup:甜菜汤 mushroom_stew:蘑菇煲 rabbit_stew:兔肉煲 suspicious_stew:谜之炖菜 porkchop:生猪排 cooked_porkchop:熟猪排 beef:生牛肉", // verbatim
  "cooked_beef:牛排 chicken:生鸡肉 cooked_chicken:熟鸡肉 mutton:生羊肉 cooked_mutton:熟羊肉 rabbit:生兔肉 cooked_rabbit:熟兔肉 cod:生鳕鱼", // verbatim
  "cooked_cod:熟鳕鱼 salmon:生鲑鱼 cooked_salmon:熟鲑鱼 tropical_fish:热带鱼 pufferfish:河豚 rotten_flesh:腐肉 cookie:曲奇 cake:蛋糕", // verbatim
  "pumpkin_pie:南瓜派 melon_slice:西瓜片 glistering_melon_slice:闪烁的西瓜片 sweet_berries:甜浆果 glow_berries:发光浆果 carrot:胡萝卜", // verbatim
  "golden_carrot:金胡萝卜 potato:马铃薯 baked_potato:烤马铃薯 poisonous_potato:毒马铃薯 honey_bottle:蜂蜜瓶 honeycomb:蜜脾", // verbatim
  "painting:画 bucket:桶 water_bucket:水桶 lava_bucket:熔岩桶 powder_snow_bucket:细雪桶 milk_bucket:奶桶 pufferfish_bucket:河豚桶", // verbatim
  "salmon_bucket:鲑鱼桶 cod_bucket:鳕鱼桶 tropical_fish_bucket:热带鱼桶 axolotl_bucket:美西螈桶 tadpole_bucket:蝌蚪桶 snowball:雪球", // verbatim
  "leather:皮革 rabbit_hide:兔子皮 rabbit_foot:兔子脚 brick:红砖 nether_brick:下界砖 resin_brick:树脂砖 resin_clump:树脂团 paper:纸 book:书", // verbatim
  "writable_book:书与笔 written_book:成书 enchanted_book:附魔书 knowledge_book:知识之书 slime_ball:黏液球 egg:鸡蛋 blue_egg:蓝色鸡蛋", // verbatim
  "brown_egg:棕色鸡蛋 compass:指南针 recovery_compass:追溯指针 bundle:收纳袋 fishing_rod:钓鱼竿 clock:时钟 spyglass:望远镜 shears:剪刀", // verbatim
  "brush:刷子 lead:拴绳 name_tag:命名牌 ink_sac:墨囊 glow_ink_sac:荧光墨囊 cocoa_beans:可可豆 bone_meal:骨粉 bone:骨头 sugar:糖", // verbatim
  "map:空地图 filled_map:地图 ender_pearl:末影珍珠 ender_eye:末影之眼 blaze_rod:烈焰棒 blaze_powder:烈焰粉 breeze_rod:旋风棒", // verbatim
  "ghast_tear:恶魂之泪 nether_wart:下界疣 glass_bottle:玻璃瓶 potion:药水 splash_potion:喷溅药水 lingering_potion:滞留药水", // verbatim
  "dragon_breath:龙息 experience_bottle:附魔之瓶 ominous_bottle:不祥之瓶 spider_eye:蜘蛛眼 fermented_spider_eye:发酵蛛眼 magma_cream:岩浆膏", // verbatim
  "brewing_stand:酿造台 cauldron:炼药锅 fire_charge:火焰弹 wind_charge:风弹 item_frame:物品展示框 glow_item_frame:荧光物品展示框 flower_pot:花盆", // verbatim
  "skeleton_skull:骷髅头颅 wither_skeleton_skull:凋灵骷髅头颅 player_head:玩家的头 zombie_head:僵尸的头 creeper_head:苦力怕的头", // verbatim
  "dragon_head:龙首 piglin_head:猪灵的头 nether_star:下界之星 firework_rocket:烟花火箭 firework_star:烟火之星 prismarine_shard:海晶碎片", // verbatim
  "prismarine_crystals:海晶砂粒 armor_stand:盔甲架 end_crystal:末影水晶 totem_of_undying:不死图腾 shulker_shell:潜影壳 shulker_box:潜影盒", // verbatim
  "nautilus_shell:鹦鹉螺壳 heart_of_the_sea:海洋之心 disc_fragment_5:唱片残片 goat_horn:山羊角 loom:织布机 composter:堆肥桶 barrel:木桶", // verbatim
  "cartography_table:制图台 fletching_table:制箭台 grindstone:砂轮 smithing_table:锻造台 stonecutter:切石机 bell:钟 lantern:灯笼", // verbatim
  "soul_lantern:灵魂灯笼 copper_lantern:铜灯笼 campfire:营火 soul_campfire:灵魂营火 bee_nest:蜂巢 beehive:蜂箱 lodestone:磁石", // verbatim
  "respawn_anchor:重生锚 candle:蜡烛 small_amethyst_bud:小型紫晶芽 medium_amethyst_bud:中型紫晶芽 large_amethyst_bud:大型紫晶芽", // verbatim
  "amethyst_cluster:紫水晶簇 budding_amethyst:紫水晶母岩 ochre_froglight:赭黄蛙明灯 verdant_froglight:青翠蛙明灯 pearlescent_froglight:珠光蛙明灯", // verbatim
  "frogspawn:青蛙卵 trial_spawner:试炼刷怪笼 trial_key:试炼钥匙 ominous_trial_key:不祥试炼钥匙 vault:宝库 moss_carpet:苔藓地毯", // verbatim
  "pale_moss_block:苍白苔藓块 pale_moss_carpet:苍白苔藓地毯 pale_hanging_moss:苍白垂须 lightning_rod:避雷针 reinforced_deepslate:强化深板岩", // verbatim
  "netherite_upgrade_smithing_template:下界合金升级锻造模板 azalea_leaves:杜鹃树叶 flowering_azalea_leaves:盛开的杜鹃树叶 dirt_path:土径 farmland:耕地", // verbatim
);

const COLOURS = table(
  "white:白色 orange:橙色 magenta:品红色 light_blue:淡蓝色 yellow:黄色 lime:黄绿色 pink:粉红色 light_gray:淡灰色 gray:灰色 cyan:青色", // verbatim
  "purple:紫色 blue:蓝色 brown:棕色 green:绿色 red:红色 black:黑色", // verbatim
);
const COLOURED = table(
  "wool:羊毛 carpet:地毯 concrete:混凝土 concrete_powder:混凝土粉末 terracotta:陶瓦 glazed_terracotta:带釉陶瓦 stained_glass:染色玻璃", // verbatim
  "stained_glass_pane:染色玻璃板 bed:床 banner:旗帜 candle:蜡烛 shulker_box:潜影盒 bundle:收纳袋 harness:挽具 dye:染料", // verbatim
  "cushion:坐垫 wool_stairs:羊毛楼梯 wool_slab:羊毛台阶 concrete_stairs:混凝土楼梯 concrete_slab:混凝土台阶", // verbatim
);

const WOODS = table(
  "oak:橡木 spruce:云杉 birch:白桦 jungle:丛林 acacia:金合欢 cherry:樱花 dark_oak:深色橡木 pale_oak:苍白橡木 mangrove:红树", // verbatim
  "poplar:杨木 bamboo:竹 crimson:绯红 warped:诡异", // verbatim
);
/** 直接接在树名后面的：云杉木板、绯红菌柄。 */
const TIMBER = table("planks:木板 log:原木 stem:菌柄 hyphae:菌核"); // verbatim
const LEAFY = table("leaves:树叶 sapling:树苗"); // verbatim
/** 前面要有个「木」字的：云杉木楼梯。 */
const JOINERY = table(
  "wood: stairs:楼梯 slab:台阶 fence:栅栏 fence_gate:栅栏门 door:门 trapdoor:活板门 button:按钮 pressure_plate:压力板 sign:告示牌", // verbatim
  "hanging_sign:悬挂式告示牌 boat:船 chest_boat:运输船 shelf:展示架", // verbatim
);

/** 石头这一类：能做成楼梯、台阶、墙的。 */
const STONES = table(
  "stone:石 smooth_stone:平滑石 cobblestone:圆石 mossy_cobblestone:苔石 granite:花岗岩 diorite:闪长岩 andesite:安山岩 tuff:凝灰岩", // verbatim
  "cobbled_deepslate:深板岩圆石 deepslate:深板岩 deepslate_brick:深板岩砖 deepslate_tile:深板岩瓦 tuff_brick:凝灰岩砖 stone_brick:石砖", // verbatim
  "mossy_stone_brick:苔石砖 brick:红砖 mud_brick:泥砖 nether_brick:下界砖 red_nether_brick:红色下界砖 resin_brick:树脂砖 end_stone_brick:末地石砖", // verbatim
  "sandstone:砂岩 red_sandstone:红砂岩 quartz:石英 purpur:紫珀 prismarine:海晶石 prismarine_brick:海晶石砖 dark_prismarine:暗海晶石", // verbatim
  "blackstone:黑石 blackstone_brick:黑石砖 basalt:玄武岩 cut_copper:切制铜 copper:铜 bamboo_mosaic:竹马赛克 iron:铁 quartz_block:石英块 quartz_brick:石英砖", // verbatim
  "sulfur:硫磺 sulfur_brick:硫磺砖 cinnabar:朱砂 cinnabar_brick:朱砂砖", // verbatim
);
const MASONRY = table(
  "stairs:楼梯 slab:台阶 wall:墙 fence:栅栏 door:门 trapdoor:活板门 button:按钮 pressure_plate:压力板 bricks:砖 tiles:瓦 grate:格栅 bulb:灯", // verbatim
  "chest:箱子 bars:栏杆 chain:锁链 lantern:灯笼 golem_statue:傀儡像", // verbatim
);

const METALS = table("wooden:木 stone:石 copper:铜 iron:铁 golden:金 diamond:钻石 netherite:下界合金 leather:皮革 chainmail:锁链"); // verbatim
const GEAR = table(
  "sword:剑 pickaxe:镐 axe:斧 shovel:锹 hoe:锄 spear:矛 helmet:头盔 chestplate:胸甲 leggings:护腿 boots:靴子 horse_armor:马铠", // verbatim
  "nautilus_armor:鹦鹉螺铠", // verbatim
);
/** 皮革的叫法不一样。 */
const LEATHER = table("helmet:皮革帽子 chestplate:皮革外套 leggings:皮革裤子 boots:皮革靴子"); // verbatim
const ORES = table("coal:煤 iron:铁 copper:铜 gold:金 redstone:红石 emerald:绿宝石 lapis:青金石 diamond:钻石"); // verbatim
const CORALS = table("tube:管 brain:脑纹 bubble:气泡 fire:火 horn:鹿角"); // verbatim

/** 写在最前面的：打过蜡、生了锈、磨过。顺序就是剥的顺序。 */
const BEFORE = table(
  "waxed:涂蜡的 exposed:斑驳的 weathered:锈蚀的 oxidized:氧化的 infested:被虫蚀的 dead:失活的 cracked:裂纹 chiseled:雕纹 polished:磨制 smooth:平滑 mossy:苔 cut:切制", // verbatim
);

const both = (first: Map<string, string>, second: Map<string, string>, id: string, join = "") => {
  for (let at = id.indexOf("_"); at > 0; at = id.indexOf("_", at + 1)) {
    const [a, b] = [first.get(id.slice(0, at)), second.get(id.slice(at + 1))];
    if (a !== undefined && b !== undefined) return a + (join && !/[木竹]$/.test(a) ? join : "") + b; // verbatim
  }
};
const WOOD = "木"; // verbatim

function build(id: string): string | undefined {
  const known = ITEMS.get(id);
  if (known) return known;
  const leather = id.startsWith("leather_") && LEATHER.get(id.slice(8));
  if (leather) return leather;
  const bare = id.replace(/^stripped_/, "");
  const wood = both(WOODS, TIMBER, bare) ?? both(WOODS, JOINERY, bare, WOOD);
  if (wood) return bare === id ? wood : `去皮${wood}`; // verbatim
  const leafy = both(WOODS, LEAFY, id);
  if (leafy) return leafy.replace(/木树/, "树树").replace("杨木", "杨树"); // verbatim
  const ore = /^(deepslate_)?(\w+)_ore$/.exec(id);
  if (ore && ORES.has(ore[2])) return `${ore[1] ? "深层" : ""}${ORES.get(ore[2])}矿石`; // verbatim
  const coral = /^(\w+)_coral(_block|_fan)?$/.exec(id);
  if (coral && CORALS.has(coral[1])) return `${CORALS.get(coral[1])}珊瑚${coral[2] === "_block" ? "块" : coral[2] ? "扇" : ""}`; // verbatim
  if (id.endsWith("_smithing_template")) return "盔甲纹饰锻造模板"; // verbatim
  if (id.endsWith("_pottery_sherd")) return "纹样陶片"; // verbatim
  if (id.endsWith("_banner_pattern")) return "旗帜图案"; // verbatim
  if (id.startsWith("music_disc_")) return "音乐唱片"; // verbatim
  if (id.endsWith("_map")) return "探险家地图"; // verbatim
  const made = both(COLOURS, COLOURED, id) ?? both(METALS, GEAR, id) ?? both(STONES, MASONRY, id)
    ?? STONES.get(id.replace(/s$/, ""));
  if (made) return made;
  const at = id.indexOf("_");
  const before = at > 0 && BEFORE.get(id.slice(0, at));
  if (before) {
    const rest = build(id.slice(at + 1));
    if (rest) return before + rest;
  }
}

const built = new Map<string, string | undefined>();
/** 中文名，拼不出来是空的。 */
export function chineseName(id: string) {
  const plain = id.replace(/^minecraft:/, "");
  if (!built.has(plain)) built.set(plain, build(plain));
  return built.get(plain);
}
/** 这样东西叫什么；`english` 是后端给的名字。药水的名字带着效果，照后端的写。 */
export function itemName(id: string, english: string) {
  if (language() === "en" || /potion$|tipped_arrow$/.test(id)) return english;
  return chineseName(id) ?? english;
}

const MAGIC = table(
  "aqua_affinity:水下速掘 bane_of_arthropods:节肢杀手 binding_curse:绑定诅咒 blast_protection:爆炸保护 breach:破甲 channeling:引雷", // verbatim
  "density:致密 depth_strider:深海探索者 efficiency:效率 feather_falling:摔落缓冲 fire_aspect:火焰附加 fire_protection:火焰保护", // verbatim
  "flame:火矢 fortune:时运 frost_walker:冰霜行者 impaling:穿刺 infinity:无限 knockback:击退 looting:抢夺 loyalty:忠诚", // verbatim
  "luck_of_the_sea:海之眷顾 lure:饵钓 mending:经验修补 multishot:多重射击 piercing:穿透 power:力量", // verbatim
  "projectile_protection:弹射物保护 protection:保护 punch:冲击 quick_charge:快速装填 respiration:水下呼吸 riptide:激流 sharpness:锋利", // verbatim
  "silk_touch:精准采集 smite:亡灵杀手 soul_speed:灵魂疾行 sweeping_edge:横扫之刃 swift_sneak:迅捷潜行 thorns:荆棘 unbreaking:耐久", // verbatim
  "vanishing_curse:消失诅咒 wind_burst:风爆", // verbatim
);
const ROMAN = ["", "I", "II", "III", "IV", "V", "VI", "VII", "VIII", "IX", "X"];
/** 只有一级的，游戏里不写数字。 */
const SINGLE = /aqua_affinity|curse|channeling|flame|infinity|mending|multishot|silk_touch/;

/** 锋利 IV、Sharpness IV。数据包加的照编号写。 */
export function enchantmentName(id: string, level: number) {
  const plain = id.replace(/^minecraft:/, "");
  const english = plain.replace(/^\w+:/, "").replaceAll("_", " ").replace(/^./, (first) => first.toUpperCase());
  const name = (language() === "zh" && MAGIC.get(plain)) || english;
  return level === 1 && SINGLE.test(plain) ? name : `${name} ${ROMAN[level] ?? level}`;
}
