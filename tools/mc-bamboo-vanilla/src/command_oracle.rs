//! `command-oracle`：把一组实体选择器和命令交给官方 26.3 跑，Bamboo 侧重放比较。
//!
//! Java 侧 `CommandOracle.java` 不启动服务端，用官方 `EntitySelectorParser` 解析 24 个
//! 选择器并逐项跑官方 predicate / order；Rust 侧用 `mc-bamboo-command` 重放同一串输入，
//! 比较选中的实体列表。`--break-self-test` 故意改坏一个结果确认会被抓到。
//!
//! `command-oracle`: run a set of entity selectors through official 26.3 and
//! replay them in Bamboo, comparing the selected entity lists.
//! `--break-self-test` deliberately corrupts one result.

use std::process::Command;

use mc_bamboo_command::{StringReader, Value, argument::entity::parse_entity, permission};
use serde_json::Value as Json;

const ARGUMENT_CASES: &[&str] = &[
    "item replace entity @s hotbar.0 from entity @s {type:contents,slot_source:{type:empty},component:damage}",
    "item replace entity @s hotbar.0 from entity @s {type:nope}",
    "item replace entity @s hotbar.0 from entity @s {type:slot_range,slots:nope}",
    "item replace entity @s hotbar.0 from entity @s {}",
    "item replace entity @s hotbar.0 from entity @s {type:filtered}",
    "item replace entity @s hotbar.0 from entity @s {type:group}",
    "item replace entity @s hotbar.0 from entity @s {type:contents,slot_source:{type:empty},component:foo}",
    "item replace entity @s hotbar.0 from entity @s {type:limit_slots,limit:0,slot_source:{type:empty}}",
    "item replace entity @s hotbar.0 from entity @s {type:group,terms:[{type:nope}]}",
    "item replace entity @s hotbar.0 from entity @s {type:slot_range,source:xx,slots:invalid}",
    "item replace entity @s hotbar.0 from entity @s {type:slot_range}",
    "item replace entity @s hotbar.0 from entity @s {type:filtered,slot_source:{type:empty}}",
    "item replace entity @s hotbar.0 from entity @s {type:limit_slots,limit:1,slot_source:nope}",
    "item replace entity @s hotbar.0 from entity @s {type:limit_slots}",
    "item replace entity @s hotbar.0 from entity @s {type:filtered,slot_source:{type:empty},item_filter:{items:unknown}}",
    "tellraw @s {}",
    "tellraw @s 42",
    "tellraw @s []",
    "tellraw @s {text:42}",
    "tellraw @s {text:\"x\",color:\"zzz\"}",
    "tellraw @s {text:\"x\",extra:[]}",
    "tellraw @s {type:\"foo\"}",
    "tellraw @s {text:\"\",extra:[{}]}",
    "tellraw @s {type:text}",
    "tellraw @s {type:text,text:1}",
    "tellraw @s {text:ok,color:1}",
    "tellraw @s {text:ok,extra:1}",
    "tellraw @s {text:ok,bold:bad}",
    "tellraw @s [1]",
    "tellraw @s {text:ok,color:'#fffffff'}",
    "tellraw @s {text:ok,color:'#zzzzzz'}",
    "give @s stick[custom_data={a:1 ",
    "give @s stick[custom_data={a:1",
    "give @s stick[custom_data={a:-11",
    "give @s stick[custom_data={a:{b:1",
    "give @s stick[damage=2147483648]",
    "give @s stick[damage=-2147483649]",
    "give @s stick[damage=2_147_483_648]",
    "give @s stick[food={nutrition:\"bad\",saturation:\"bad\"}]",
    "give @s diamond_sword[enchantments={sharpness:5}]",
    "give @s diamond_sword[damage=5,!max_damage]",
    "give @s stick[nope=1]",
    "give @s stick[damage]",
    "give @s stick[damage=one]",
    "give @s stick[max_stack_size=0]",
    "give @s stick[damage=-1]",
    "give @s stick[max_damage=0]",
    "give @s stick[!damage,damage=1]",
    "give @s stick[damage=1,",
    "clear @s *[count={min:1}]",
    "clear @s #minecraft:swords[damage~{durability:{min:10}}|!enchantments]",
    "clear @s *[custom_data~{a:1b},count~{max:4}]",
    "clear @s *[foo~{}]",
    "clear @s *[damage=abc]",
    "clear @s *[damage,]",
    "clear @s *[damage~1]",
    "clear @s *[damage | ]",
    "setblock ~ ~ ~ chest{LootTable:'minecraft:chests/simple_dungeon'}",
    "setblock ~ ~ ~ chest[facing=west]{Items:[]} strict",
    "setblock ~ ~ ~ chest{a:}",
    "setblock ~ ~ ~ chest{a=1}",
    "give @s[nbt=!{SelectedItem:{id:'minecraft:stick'}}] stick",
    "give @s[nbt={a:}] stick",
    "give @s[advancements={story/root={crafting_table=true}}] stick",
    "give @s[advancements={story/root=maybe}] stick",
    "give @s[advancements={},advancements={}] stick",
    "give @s[predicate=!does_not_exist] stick",
    "give @s[predicate=bad:Bad] stick",
    "give @s stick[equippable={slot:no_such_slot}]",
    "give @s stick[lore=12]",
    "give @s stick[custom_data=1]",
    "give @s stick[custom_data=\"oops\"]",
    "give @s stick[custom_data={]",
    "give @s stick[custom_data={a:1 b:2}]",
    "give @s stick[enchantments={smite:257,looting:-1,sharpness:0}]",
    "give @s stick[enchantments={oops:0}]",
    "item replace entity @s hotbar.0 from entity @s {type:filtered,slot_source:{type:slot_range,slots:'hotbar.*'},item_filter:{items:stick}}",
    "item replace entity @s hotbar.0 from entity @s {type:filtered,slot_source:{type:slot_range,slots:'hotbar.*'},item_filter:{items:}}",
    "give @s stick[!creative_slot_lock]",
    "give @s painting[painting/variant=\"minecraft:kebab\"]",
    "give @s painting[painting/variant=\"minecraft:nope\"]",
    "give @s painting[painting/variant={asset_id:\"minecraft:kebab\",width:1,height:1}]",
    "give @s painting[painting/variant=3]",
    "item replace entity @s hotbar.0 with painting[minecraft:painting/variant=\"minecraft:wither\"]",
    "give @s wolf_spawn_egg[wolf/variant=\"minecraft:nope\"]",
    "give @s goat_horn[instrument=\"minecraft:nope\"]",
    "loot give @s mine 1 2 3 diamond_pickaxe[enchantments={silk_touch:1}]",
    "loot give @s mine 1 2 3 diamond_pickaxe[enchantments={nope:1}]",
    "loot give @s mine 1 2 3 mainhand",
    "loot give @s mine 1 2 3 offhand",
    "loot give @s mine 1 2 3 nope",
    "loot give @s mine 1 2 3 shears 2",
    "loot give @s fish minecraft:gameplay/fishing 1 2 3 fishing_rod[enchantments={luck_of_the_sea:3}]",
    "loot give @s fish minecraft:gameplay/fishing 1 2 3 offhand",
    "#owner datapack list available",
    "#owner datapack enable \"file/foo.zip\" before vanilla",
    "#owner datapack disable \"file/foo\"",
    "#owner datapack create \"abc\" {text:\"Hello\"}",
    "#owner reload",
    "#owner kick @a Maintenance in 2 minutes",
    "#owner kick @e[type=cow]",
    "#owner save-all flush",
    "#owner save-on",
    "#owner save-off",
    "#owner setidletimeout 0",
    "#owner setidletimeout -1",
    "#owner stop",
    "#owner version",
    "#owner transfer example.invalid 65535 @a",
    "#owner transfer example.invalid 65536",
    "#owner transfer example.invalid 0",
    "dialog clear @s",
    "dialog show @s test:example",
    "function #test:entry",
    "function test:main with storage test:vars args[0]",
    "function test:main {message:'ok'}",
    "return fail",
    "return -2147483648",
    "return 2147483648",
    "schedule function test:foo 0.5d append",
    "schedule function test:foo -1t",
    "schedule clear test:foo",
    "locate biome #minecraft:is_ocean",
    "locate poi minecraft:home",
    "locate structure minecraft:village_plains",
    "place feature minecraft:oak ~ ~ ~",
    "place jigsaw minecraft:village/plains/town_centers minecraft:test 8",
    "place jigsaw minecraft:village/plains/town_centers minecraft:test 0",
    "place structure minecraft:igloo ~ ~ ~",
    "place template minecraft:test ~ ~ ~ clockwise_90 front_back 1 10 strict",
    "place template minecraft:test ~ ~ ~ none none -0.5",
    "posteffect add @a minecraft:blur",
    "posteffect remove @s minecraft:blur",
    "posteffect clear @s",
    "posteffect list @s",
    "damage @s 0.5 minecraft:fall at ~ ~ ~",
    "damage @s -1",
    "damage @s 4 minecraft:magic by @s from @p",
    "ride @s mount @e[type=pig,limit=1]",
    "ride @e[type=cow] dismount",
    "rotate @s ~1 ~-10",
    "rotate @s facing entity @p eyes",
    "rotate @s facing entity @p hands",
    "spreadplayers ~ ~ 0 1 under 64 true @a",
    "spreadplayers 0 0 -1 32 false @a",
    "spreadplayers 0 0 2 0 false @a",
    "summon minecraft:pig ~ ~ ~ {Tags:['t'],Passengers:[{id:'minecraft:chicken'}]}",
    "summon minecraft:pig ~ ~ ~ {Tags:[}",
    "summon minecraft:pig ~ ~ ~ {Tags:[  }",
    "summon minecraft:pig ~ ~ ~ {Tags:[one,}",
    "summon minecraft:pig ~ ~ ~ {Tags:[one two]}",
    "summon minecraft:pig ~ ~ ~ {Tags:[one}",
    "summon minecraft:pig ~ ~ ~ {Tags:[",
    "summon minecraft:pig ~ ~ ~ {Tags:[one",
    "summon minecraft:pig ~ ~ ~ {Tags:['one' two]}",
    "summon minecraft:pig ~ ~ ~ {Tags:[1}",
    "summon minecraft:pig ~ ~ ~ {Tags:[1b}",
    "summon minecraft:pig ~ ~ ~ {Tags:[1.2f}",
    "summon minecraft:pig ~ ~ ~ {Tags:[true}",
    "summon minecraft:pig ~ ~ ~ {Tags:[{}",
    "summon minecraft:pig ~ ~ ~ {Tags:[[]}",
    "summon minecraft:pig ~ ~ ~ {Tags:['one'",
    "summon minecraft:pig ~ ~ ~ {Tags:[,]}",
    "summon minecraft:pig ~ ~ ~ {Tags:[B;1b,}",
    "summon minecraft:pig ~ ~ ~ {Tags:[B;1b}",
    "summon minecraft:pig ~ ~ ~ {Tags:[I;]}",
    "summon minecraft:pig ~ ~ ~ {Tags:[I;}",
    "summon minecraft:pig ~ ~ ~ {Tags:[one,",
    "summon minecraft:pig ~ ~ ~ {Tags:[12,}",
    "summon minecraft:pig ~ ~ ~ {Tags:[B}",
    "summon minecraft:pig ~ ~ ~ {Tags:[one]}",
    "summon Minecraft:pig",
    "damage @s -0.1",
    "random value -20..30 test:key",
    "random roll 10..2",
    "random reset * 123 true false",
    "stopwatch create test:timer",
    "stopwatch query test:timer 0.25",
    "stopwatch restart test:timer",
    "stopwatch remove test:timer",
];

const USAGE: &str = "usage: command-oracle <java> [--show N] [--break-self-test]";

#[derive(Debug)]
struct Options {
    show: usize,
    break_self_test: bool,
}

impl Options {
    fn parse(args: &[&str]) -> Result<Self, String> {
        let mut options = Self {
            show: 8,
            break_self_test: false,
        };
        let mut args = args.iter();
        while let Some(&arg) = args.next() {
            match arg {
                "--show" => {
                    options.show = args.next().ok_or(USAGE)?.parse().map_err(|_| USAGE)?;
                }
                "--break-self-test" => options.break_self_test = true,
                _ => return Err(USAGE.to_owned()),
            }
        }
        Ok(options)
    }
}

#[derive(Debug, Default)]
struct Stats {
    selectors: u64,
    advancement_commands: u64,
    mismatches: Vec<String>,
}

/// 和 Java 侧 `ADVANCEMENT_COMMANDS` 一致。
const ADVANCEMENT_COMMANDS: &[&str] = &[
    "advancement grant @s everything",
    "advancement revoke @s everything",
    "advancement grant @s only minecraft:story/root",
    "advancement grant @s only minecraft:story/root crafting_table",
    "advancement revoke @s only minecraft:story/mine_stone get_stone",
    "advancement grant @s from minecraft:story/root",
    "advancement revoke @s until minecraft:story/mine_stone",
    "advancement grant @s through minecraft:story/upgrade_tools",
    "advancement grant Kitten everything",
    "advancement grant @s only minecraft:does_not_exist",
    "advancement grant @s nope",
    "advancement grant @s everything extra",
];

/// 和 `CommandOracle.java` 的 `SELECTORS` 一致。
const SELECTORS: &[&str] = &[
    "@e",
    "@e[type=minecraft:cow]",
    "@e[type=!minecraft:cow]",
    "@e[type=#minecraft:animals]",
    "@e[type=!#minecraft:animals]",
    "@e[type=minecraft:player]",
    "@e[type=item,distance=..3]",
    "@e[distance=2..]",
    "@e[x=8,y=0,z=8,dx=3,dy=3,dz=3]",
    "@e[sort=nearest,limit=2]",
    "@e[sort=furthest,limit=2]",
    "@e[limit=1]",
    "@e[type=minecraft:cow,name=Cow]",
    "@e[type=minecraft:cow,name=!Cow]",
    "@e[type=minecraft:cow,tag=]",
    "@e[type=minecraft:cow,tag=!]",
    "@e[gamemode=creative]",
    "@e[gamemode=!creative]",
    "@e[level=0]",
    "@e[level=1]",
    "@s",
    "@n",
    "@a",
    "@p",
];

/// Rust 场景里固定三名候选：玩家 1、牛 `FIRST_ENTITY_ID`、物品 `FIRST_ENTITY_ID+1`。
const PLAYER: i32 = 1;
const COW: i32 = 1 << 24;
const ITEM: i32 = (1 << 24) + 1;
const SPAWN: (f64, f64, f64) = (8.0, 0.0, 8.0);

const TICK_COMMANDS: &[&str] = &[
    "tick query",
    "tick step",
    "tick step stop",
    "tick sprint stop",
    "tick rate 1.25",
    "tick query",
    "tick rate 10000",
    "tick query",
    "tick freeze",
    "tick query",
    "tick step",
    "tick step 8388609",
    "tick step 5",
    "tick step 1s",
    "tick step stop",
    "tick unfreeze",
    "tick sprint 2",
    "tick query",
    "tick sprint 1s",
    "tick sprint stop",
    "tick sprint 10",
    "tick freeze",
    "tick unfreeze",
    "tick rate 0",
    "tick rate 10001",
    "tick rate nope",
    "tick step 0",
    "tick step 3q",
    "tick sprint -2",
    "tick query extra",
];

const ITEM_AND_DATA: &[&str] = &[
    "give @s diamond_sword[enchantments={sharpness:5},!damage]",
    "give @s stick[max_stack_size=2,custom_data={a:1}] 5",
    "give @s chest[container_loot={loot_table:\"minecraft:chests/simple_dungeon\"}]",
    "give @s stick[max_stack_size=2] 201",
    "give @s diamond_sword[damage=2,enchantments={sharpness:5}] ;; execute store result score #total result run clear @s *[damage~{damage:2},enchantments~[{enchantments:'minecraft:sharpness',levels:5}]]",
    "give @s enchanted_book[stored_enchantments={sharpness:3}] ;; execute store result score #total result run clear @s *[stored_enchantments~[{levels:3}]]",
    "give @s potion[potion_contents={potion:'minecraft:healing'}] ;; execute store result score #total result run clear @s *[potion_contents~{potions:'minecraft:healing'}]",
    "give @s chest[container=[{slot:0,item:{id:'minecraft:stick'}}]] ;; execute store result score #total result run clear @s *[container~{items:{contains:[{items:'minecraft:stick'}]}}]",
    "give @s bundle[bundle_contents=[{id:'minecraft:stick'}]] ;; execute store result score #total result run clear @s *[bundle_contents~{items:{size:1}}]",
    "give @s firework_star[firework_explosion={shape:'small_ball',colors:[I;1]}] ;; execute store result score #total result run clear @s *[firework_explosion~{shape:'small_ball'}]",
    "give @s firework_rocket[fireworks={flight_duration:2,explosions:[]}] ;; execute store result score #total result run clear @s *[fireworks~{flight_duration:2}]",
    "give @s writable_book[writable_book_content={pages:['hello']}] ;; execute store result score #total result run clear @s *[writable_book_content~{pages:{contains:['hello']}}]",
    "give @s written_book[written_book_content={title:'Notes',author:'Kitten',pages:['hello']}] ;; execute store result score #total result run clear @s *[written_book_content~{author:'Kitten'}]",
    "give @s diamond_sword ;; execute store result score #total result run clear @s *[attribute_modifiers~{modifiers:{size:{min:1}}}]",
    "give @s iron_chestplate[trim={material:'minecraft:gold',pattern:'minecraft:coast'}] ;; execute store result score #total result run clear @s *[trim~{material:'minecraft:gold'}]",
    "give @s music_disc_cat ;; execute store result score #total result run clear @s *[jukebox_playable~{song:'minecraft:cat'}]",
    "give @s villager_spawn_egg[villager/variant='minecraft:desert'] ;; execute store result score #total result run clear @s *[villager/variant~'minecraft:desert']",
    "give @s stick[custom_data={a:1b,b:2}] 3 ;; clear @s *[custom_data~{a:1b},count~{min:2}] 2",
    "give @s stick[custom_data={a:1b}] ;; clear @s *[custom_data~{a:1}]",
    "give @s stick 3 ;; execute store result score #total result run clear @s *[count=3]",
    "give @s stick 3 ;; execute store result score #total result run clear @s *[count={max:2}]",
    "give @s stick 3 ;; execute store result score #total result run clear @s *[!count={min:4}]",
    "give @s diamond_sword[enchantments={sharpness:5}] ;; clear @s #minecraft:swords[enchantments~[{enchantments:sharpness,levels:5}]]",
    "item replace entity @s hotbar.2 with diamond 4 ;; item replace entity @s hotbar.4 from entity @s {type:filtered,slot_source:{type:slot_range,slots:'hotbar.*'},item_filter:{items:diamond,count:{min:3}}}",
    "item replace entity @s hotbar.2 with diamond 4 ;; item replace entity @s hotbar.4 from entity @s {type:filtered,slot_source:{type:slot_range,slots:'hotbar.*'},item_filter:{items:diamond,count:{min:5}}}",
    "setblock 2 -60 2 chest{LootTable:'chests/simple_dungeon',LootTableSeed:-1.25d} strict",
    "setblock 2 -60 2 chest{LootTable:'chests/simple_dungeon',LootTableSeed:-1.25f} strict",
    "setblock 2 -60 2 chest{LootTable:'Bad key',Items:[{Slot:0b,id:'minecraft:stick',count:1}]} strict",
    "setblock 2 -60 2 chest{LootTable:'minecraft:chests/simple_dungeon',LootTableSeed:7L} strict",
    "setblock 2 -60 2 chest{LootTable:'minecraft:chests/simple_dungeon'} strict ;; setblock 2 -60 2 chest{LootTable:'minecraft:chests/simple_dungeon'} strict",
    "setblock 2 -60 2 chest{LootTable:'minecraft:chests/simple_dungeon'} strict ;; setblock 2 -60 2 chest{} strict",
    "setblock 2 -60 2 chest{Items:[{Slot:3b,id:'minecraft:diamond',count:3}]} strict ;; fill 2 -60 2 2 -60 2 barrel{Items:[]} replace chest{Items:[{id:'minecraft:diamond'}]}",
    "setblock 2 -60 2 chest{Items:[{Slot:3b,id:'minecraft:diamond',count:3}]} strict ;; clone 2 -60 2 2 -60 2 4 -60 6 filtered chest{Items:[{count:2}]}",
    "setblock 2 -60 2 chest{Items:[{Slot:3b,id:'minecraft:diamond',count:3}]} strict ;; clone 2 -60 2 2 -60 2 4 -60 6 filtered chest{Items:[{count:3}]}",
    "tag @e[type=cow,nbt={OnGround:0b}] add cmd_selected",
    "tag @e[type=cow,nbt=!{OnGround:0b}] add cmd_selected",
    "data merge entity @n[type=cow] {OnGround:1b} ;; tag @e[type=cow,nbt={OnGround:1b}] add cmd_selected",
    "setblock 2 -60 2 chest{LootTable:'minecraft:chests/simple_dungeon'} strict ;; execute if block 2 -60 2 #minecraft:mineable/axe{LootTable:'minecraft:chests/simple_dungeon'}",
    "tag @e[type=cow,nbt={id:'minecraft:cow'}] add cmd_selected",
    "tag @e[type=cow,nbt={Pos:[2.5d]}] add cmd_selected",
    "item replace entity @s weapon.mainhand with stick[custom_data={n:1b}] ;; tag @s[nbt={SelectedItem:{id:'minecraft:stick',components:{'minecraft:custom_data':{n:1b}}}}] add cmd_selected",
    "tag @s[advancements={story/root=false}] add cmd_selected",
    "advancement grant @s only story/root ;; tag @s[advancements={story/root={crafting_table=true}}] add cmd_selected",
    "tag @s[advancements={story/root={missing=false}}] add cmd_selected",
    "tag @s[advancements={test:absent=false}] add cmd_selected",
    "tag @e[type=cow,predicate=tool/can_shear] add cmd_selected",
    "tag @e[type=cow,predicate=!tool/can_shear,nbt={Pos:[2.5d]}] add cmd_selected",
    "tag @e[type=cow,predicate=!test:missing] add cmd_selected",
    "tag @e[type=cow,predicate=test:missing] add cmd_selected",
    "give @s stick[max_damage=3]",
    "item replace entity @s weapon.mainhand with stick[max_stack_size=2] 3",
    "give @s painting[painting/variant=\"minecraft:kebab\"]",
    "give @s painting[minecraft:painting/variant=kebab] 2",
    "give @s stick ;; item replace entity @s hotbar.4 with painting[painting/variant=\"minecraft:wither\"]",
    "give @s painting[painting/variant=\"minecraft:kebab\"] ;; execute store result score #total result run clear @s painting[painting/variant=\"minecraft:kebab\"] 0",
    "give @s painting[painting/variant=\"minecraft:kebab\"] ;; execute store result score #total result run clear @s painting[painting/variant=\"minecraft:alban\"] 0",
    "give @s stick[painting/variant=\"minecraft:earth\"]",
    "give @s goat_horn[instrument=\"minecraft:sing_goat_horn\"]",
    "give @s stick[jukebox_playable=\"minecraft:13\"] ;; execute store result score #total result run clear @s stick[jukebox_playable=\"minecraft:13\"] 0",
    "give @s white_banner[banner_patterns=[{pattern:\"minecraft:creeper\",color:\"red\"}]]",
    "give @s wolf_spawn_egg[wolf/variant=\"minecraft:snowy\"]",
    "give @s wolf_spawn_egg[wolf/sound_variant=\"minecraft:angry\"]",
    "give @s cat_spawn_egg[cat/variant=\"minecraft:black\"]",
    "give @s frog_spawn_egg[frog/variant=\"minecraft:warm\"]",
    "give @s pig_spawn_egg[pig/variant=\"minecraft:cold\"]",
    "give @s cow_spawn_egg[cow/variant=\"minecraft:warm\"]",
    "give @s chicken_spawn_egg[chicken/variant=\"minecraft:cold\"]",
    "give @s potion[potion_contents=\"minecraft:healing\"] ;; execute store result score #total result run clear @s potion[potion_contents={potion:\"minecraft:healing\"}] 0",
    "give @s stick[stored_enchantments={\"minecraft:sharpness\":2}]",
    "give @s stick[damage_resistant={types:\"#minecraft:is_fire\"}]",
    "give @s stick[provides_banner_patterns=\"#minecraft:pattern_item/creeper\"]",
    "give @s stick[repairable={items:\"#minecraft:planks\"}]",
    "give @s stick[can_break={blocks:\"minecraft:stone\"}]",
    "give @s stick[equippable={slot:\"head\",equip_sound:\"minecraft:item.armor.equip_gold\"}]",
    "summon minecart 4 -60 6 {UUID:[I;324508639,0,0,1]} ;; execute as 13579bdf-0000-0000-0000-000000000001 if entity @s[type=minecart] run setblock 4 -60 6 stone",
    "summon minecart 4 -60 6 {UUID:[I;324508639,0,0,1]} ;; summon cow 6 -60 6 {UUID:[I;324508639,0,0,1]}",
    "summon item 4 -60 6 {UUID:[I;324508639,0,0,1],Item:{id:'minecraft:stone',count:1}} ;; execute as 13579bdf-0000-0000-0000-000000000001 if entity @s[type=item] run setblock 4 -60 6 stone",
    "summon item 4 -60 6 {UUID:[I;324508639,0,0,1],Item:{id:'minecraft:stone',count:1}} ;; summon cow 6 -60 6 {UUID:[I;324508639,0,0,1]}",
    "summon experience_orb 4 -60 6 {UUID:[I;324508639,0,0,1]} ;; execute as 13579bdf-0000-0000-0000-000000000001 if entity @s[type=experience_orb] run setblock 4 -60 6 stone",
    "summon experience_orb 4 -60 6 {UUID:[I;324508639,0,0,1]} ;; summon cow 6 -60 6 {UUID:[I;324508639,0,0,1]}",
    "summon tnt 4 -60 6 {UUID:[I;324508639,0,0,1]} ;; execute as 13579bdf-0000-0000-0000-000000000001 if entity @s[type=tnt] run setblock 4 -60 6 stone",
    "summon tnt 4 -60 6 {UUID:[I;324508639,0,0,1]} ;; summon cow 6 -60 6 {UUID:[I;324508639,0,0,1]}",
    "summon falling_block 4 -60 6 {UUID:[I;324508639,0,0,1],BlockState:{Name:'minecraft:sand'}} ;; execute as 13579bdf-0000-0000-0000-000000000001 if entity @s[type=falling_block] run setblock 4 -60 6 stone",
    "summon falling_block 4 -60 6 {UUID:[I;324508639,0,0,1],BlockState:{Name:'minecraft:sand'}} ;; summon cow 6 -60 6 {UUID:[I;324508639,0,0,1]}",
    "summon end_crystal 4 -60 6 {UUID:[I;324508639,0,0,1]} ;; execute as 13579bdf-0000-0000-0000-000000000001 if entity @s[type=end_crystal] run setblock 4 -60 6 stone",
    "summon end_crystal 4 -60 6 {UUID:[I;324508639,0,0,1]} ;; summon cow 6 -60 6 {UUID:[I;324508639,0,0,1]}",
    "summon arrow 4 -60 6 {UUID:[I;324508639,0,0,1]} ;; execute as 13579bdf-0000-0000-0000-000000000001 if entity @s[type=arrow] run setblock 4 -60 6 stone",
    "summon arrow 4 -60 6 {UUID:[I;324508639,0,0,1]} ;; summon cow 6 -60 6 {UUID:[I;324508639,0,0,1]}",
    "summon pig 4 -60 6 {UUID:[I;324508639,0,0,1]} ;; execute as 13579bdf-0000-0000-0000-000000000001 if entity @s[type=pig] run setblock 4 -60 6 stone",
    "summon pig 4 -60 6 {UUID:[I;324508639,0,0,1]} ;; summon cow 6 -60 6 {UUID:[I;324508639,0,0,1]}",
    "summon item 4 -60 6 {UUID:[I;324508639,0,0,1],Item:{id:\"minecraft:stone\",count:1}} ;; summon tnt 5 -60 6 {Passengers:[{id:\"minecraft:falling_block\",UUID:[I;324508639,0,0,1]}]}",
    "summon tnt 4 -60 6 {UUID:[I;324508639,0,0,1],Passengers:[{id:\"minecraft:minecart\",UUID:[I;324508639,0,0,1]}]}",
    "summon falling_block 4 -60 6 {Passengers:[{id:\"minecraft:tnt\",Passengers:[{id:\"minecraft:item\",Item:{id:\"minecraft:stone\",count:1},Passengers:[{id:\"minecraft:cow\"}]}]}]} ;; execute as @e[type=cow] on vehicle on vehicle on vehicle if entity @s[type=falling_block] run setblock 4 -60 6 stone",
    "summon item 4 -60 6 {Item:{id:'minecraft:diamond',count:3}}",
    "summon trident 4 -60 6 ;; data get entity @e[type=trident,limit=1] item",
    "summon spectral_arrow 4 -60 6 ;; data get entity @e[type=spectral_arrow,limit=1] item",
    "summon wind_charge 4 -60 6 ;; data get entity @e[type=wind_charge,limit=1] acceleration_power",
    "summon egg 4 -60 6 ;; data get entity @e[type=egg,limit=1] Item",
    "summon ominous_item_spawner 4 -60 6 ;; data get entity @e[type=ominous_item_spawner,limit=1] spawn_item_after_ticks",
    "summon furnace_minecart 4 -60 6 {Fuel:17s} ;; data get entity @e[type=furnace_minecart,limit=1] Fuel",
    "summon item 4 -60 6",
    "summon item 4 -60 6 ;; execute if entity @e[type=item] run setblock 4 -60 6 stone",
    "summon oak_boat 4 -60 6",
    "summon tnt 4 -60 6 {fuse:13s} ;; data get entity @e[type=tnt,limit=1] fuse",
    "summon experience_orb 4 -60 6 {Value:9s,Motion:[0.2d,0.1d,0.3d]} ;; data get entity @e[type=experience_orb,limit=1] Motion",
    "summon wither_skull 4 -60 6 {dangerous:1b,acceleration_power:0.4d} ;; data get entity @e[type=wither_skull,limit=1] acceleration_power",
    "summon dragon_fireball 4 -60 6 ;; data get entity @e[type=dragon_fireball,limit=1] acceleration_power",
    "summon oak_boat 4 -60 6 {Passengers:[{id:'minecraft:pig',UUID:[I;1,2,3,4]},{id:'minecraft:sheep',UUID:[I;1,2,3,4]}]}",
    "summon oak_boat 4 -60 6 {Passengers:[{id:'minecraft:pig',UUID:[I;1,2,3,4]},{id:'minecraft:sheep',UUID:[I;1,2,3,4]}]} ;; execute if entity @e[type=sheep]",
    "summon oak_boat 4 -60 6 {UUID:[I;1,2,3,4]} ;; summon minecraft:marker 4 -60 6 {UUID:[I;1,2,3,4]}",
    "summon end_crystal 1 -60 1 {UUID:[I;1,2,3,4]} ;; summon minecart 4 -60 6 {Passengers:[{id:'minecraft:cow',UUID:[I;1,2,3,4]}]}",
    "summon oak_boat 4 -60 6 {Passengers:[{id:'minecraft:pig',Pos:[20d,30d,40d]},{id:'minecraft:sheep'}]} ;; data get entity @e[type=oak_boat,limit=1] Passengers[0].Pos",
    "summon oak_boat 4 -60 6 {Passengers:[{id:'minecraft:pig'},{id:'minecraft:sheep'}]} ;; data get entity @e[type=oak_boat,limit=1] Passengers[1].id",
    "item replace entity @s hotbar.2 with diamond 3",
    "item replace entity @s container.40 with stone",
    "summon pillager 2 -60 2 {} ;; item replace entity @e[type=pillager] mob.inventory.4 with iron_ingot 3 ;; execute if items entity @e[type=pillager] mob.inventory.* iron_ingot",
    "summon pillager 2 -60 2 {} ;; item replace entity @e[type=pillager] mob.inventory.5 with stone",
    "summon item_display 2 -60 2 ;; item replace entity @e[type=item_display] contents with diamond 4 ;; data get entity @e[type=item_display,limit=1] item.count",
    "summon small_fireball 2 -60 2 ;; item replace entity @e[type=small_fireball] contents with stone 4 ;; execute if items entity @e[type=small_fireball] contents stone",
    "summon fireball 2 -60 2 ;; item replace entity @e[type=fireball] contents from entity @s hotbar.0 ;; execute if items entity @e[type=fireball] contents fire_charge",
    "summon nautilus 2 -60 2 {} ;; item replace entity @e[type=nautilus] horse.0 with stone",
    "summon zombie_nautilus 2 -60 2 {} ;; item replace entity @e[type=zombie_nautilus] horse.0 with stone",
    "execute summon snowball run item replace entity @s contents with stone",
    "item replace entity @s armor.body with iron_horse_armor ;; execute if items entity @s armor.body iron_horse_armor",
    "item replace entity @s saddle with saddle ;; execute store result score #total result run clear @s saddle 0",
    "item replace entity @s armor.chest with iron_chestplate",
    "item replace entity @s armor.chest with iron_chestplate ;; item replace entity @s armor.chest from entity @s hotbar.8",
    "item replace entity @s saddle with saddle",
    "item replace entity @e[type=cow,sort=nearest,limit=1] armor.head with iron_helmet",
    "item replace entity @s armor.chest with iron_chestplate ;; item replace entity @s armor.chest with iron_chestplate",
    "summon pig 2 -60 2 ;; item replace entity @e[type=pig] saddle with saddle",
    "item replace entity @s saddle with iron_horse_armor",
    "item replace entity @s armor.body with saddle",
    "item replace entity @s saddle with saddle ;; data get entity @s equipment.saddle.id",
    "setblock 2 -60 2 chiseled_bookshelf strict ;; item replace block 2 -60 2 container.3 with book 3 ;; execute if block 2 -60 2 chiseled_bookshelf[slot_3_occupied=true] run data get block 2 -60 2 last_interacted_slot",
    "setblock 2 -60 2 chiseled_bookshelf strict ;; item replace block 2 -60 2 container.0 with stone ;; execute if block 2 -60 2 chiseled_bookshelf[slot_0_occupied=false]",
    "setblock 2 -60 2 chiseled_bookshelf strict ;; item replace block 2 -60 2 container.3 with book",
    "setblock 2 -60 2 chiseled_bookshelf strict ;; item replace block 2 -60 2 container.3 with book ;; item replace block 2 -60 2 container.3 from entity @s hotbar.8",
    "setblock 2 -60 2 decorated_pot strict ;; item replace block 2 -60 2 contents with stone 24",
    "setblock 2 -60 2 jukebox strict ;; item replace block 2 -60 2 contents with music_disc_13",
    "setblock 2 -60 2 jukebox strict ;; item replace block 2 -60 2 contents with music_disc_13 ;; item replace block 2 -60 2 contents with stone",
    "setblock 2 -60 2 jukebox strict ;; item replace block 2 -60 2 contents with stone ;; execute if block 2 -60 2 jukebox[has_record=true]",
    "setblock 2 -60 2 oak_shelf strict ;; item replace block 2 -60 2 container.1 with diamond 3",
    "setblock 2 -60 2 decorated_pot strict ;; item replace block 2 -60 2 contents with stone 5 ;; data get block 2 -60 2 item.count",
    "setblock 2 -60 2 chiseled_bookshelf strict ;; loot replace block 2 -60 2 contents loot minecraft:blocks/dirt ;; execute if block 2 -60 2 chiseled_bookshelf[slot_0_occupied=false]",
    "setblock 2 -60 2 oak_shelf strict ;; loot replace block 2 -60 2 container.1 loot minecraft:blocks/dirt",
    "setblock 2 -60 2 decorated_pot strict ;; loot replace block 2 -60 2 contents loot minecraft:blocks/dirt ;; data get block 2 -60 2 item.id",
    "setblock 2 -60 2 jukebox strict ;; loot replace block 2 -60 2 contents loot minecraft:blocks/dirt",
    "fetchprofile entity @s",
    "item replace block 2 -60 2 container.0 with stone",
    "setblock 2 -60 2 chest strict ;; item replace block 2 -60 2 container.27 with stone",
    "setblock 2 -60 2 chest strict ;; item replace block 2 -60 2 container.26 with diamond 4",
    "setblock 2 -60 2 chest strict ;; item replace block 2 -60 2 container.0 with diamond 4 ;; item replace entity @s hotbar.1 from block 2 -60 2 container.0 ;; execute store result score #total result run clear @s diamond 0",
    "item replace entity @s hotbar.1 with stone 2 ;; item modify entity @s hotbar.1 {type:\"set_count\",count:4}",
    "item replace entity @s hotbar.1 with stone 2 ;; item modify entity @s hotbar.1 {type:\"set_count\",count:4} ;; execute store result score #total result run clear @s stone 0",
    "give @s stick 3 ;; item replace entity @s hotbar.4 with dirt 2 ;; item replace entity @s hotbar.5 with dirt ;; item replace entity @s inventory.0 from entity @s {type:limit_slots,limit:1,slot_source:{type:filtered,slot_source:{type:slot_range,slots:'hotbar.*'},item_filter:{items:dirt}}}",
    "give @s stick 3 ;; item replace entity @s hotbar.4 with dirt 2 ;; item replace entity @s inventory.0 from entity @s {type:filtered,slot_source:{type:limit_slots,limit:2,slot_source:{type:slot_range,slots:'hotbar.*'}},item_filter:{items:dirt}}",
    "give @s stick ;; item replace entity @s {type:limit_slots,limit:2,slot_source:{type:slot_range,slots:'hotbar.*'}} with diamond",
    "give @s stick ;; item replace entity @s hotbar.3 with dirt ;; item replace entity @s hotbar.0 with air ;; item modify entity @s {type:limit_slots,limit:1,slot_source:{type:slot_range,slots:'hotbar.*'}} {type:\"set_count\",count:5}",
    "give @s stick ;; item replace entity @s {type:limit_slots,limit:3,slot_source:{type:limit_slots,limit:1,slot_source:{type:slot_range,slots:'hotbar.*'}}} with diamond",
    "give @s stick ;; item replace entity @e[type=cow] {type:limit_slots,limit:1,slot_source:{type:slot_range,slots:'weapon.mainhand'}} with diamond ;; execute store result score #total result run execute if entity @e[type=cow,nbt={equipment:{mainhand:{id:'minecraft:diamond'}}}]",
    "give @s stick ;; item replace entity @s inventory.* from entity @s {type:limit_slots,limit:2,slot_source:[{type:slot_range,slots:'hotbar.0'},{type:slot_range,slots:'hotbar.0'},{type:slot_range,slots:'hotbar.0'}]}",
    "give @s stick ;; item replace entity @s {type:filtered,item_filter:{items:air},slot_source:{type:limit_slots,limit:3,slot_source:{type:slot_range,slots:'hotbar.*'}}} with diamond",
    "give @s diamond 2 ;; item replace entity @s player.cursor with diamond 5 ;; clear @s diamond 0",
    "give @s diamond 2 ;; item replace entity @s player.cursor with diamond 5 ;; clear @s diamond 4",
    "give @s diamond 2 ;; item replace entity @s player.cursor with diamond 5 ;; clear @s diamond 4 ;; execute store result score #total result run clear @s diamond 0",
    "item replace entity @s player.cursor with diamond 5 ;; clear @s",
    "setblock 2 -60 2 furnace strict ;; item replace block 2 -60 2 container.1 with coal 5 ;; execute store result score #total result run data get block 2 -60 2 Items[0].count",
    "setblock 2 -60 2 furnace strict ;; item replace block 2 -60 2 container.0 with iron_ore 3 ;; execute store result score #total result run execute if items block 2 -60 2 container.* iron_ore",
    "setblock 2 -60 2 blast_furnace strict ;; item replace block 2 -60 2 container.2 with iron_ingot 2 ;; item replace entity @s hotbar.0 from block 2 -60 2 container.2",
    "setblock 2 -60 2 smoker strict ;; item replace block 2 -60 2 container.0 with beef 4 ;; item modify block 2 -60 2 container.0 {type:\"set_count\",count:9}",
    "setblock 2 -60 2 brewing_stand strict ;; item replace block 2 -60 2 container.3 with nether_wart 7 ;; execute store result score #total result run data get block 2 -60 2 Items[0].Slot",
    "setblock 2 -60 2 brewing_stand strict ;; execute store result score #total result run execute if slots block 2 -60 2 container.*",
    "setblock 2 -60 2 furnace strict ;; loot replace block 2 -60 2 container.1 loot minecraft:blocks/diamond_ore",
    "setblock 2 -60 2 furnace strict ;; loot replace block 2 -60 2 container.1 loot minecraft:blocks/coal_ore ;; execute store result score #total result run data get block 2 -60 2 Items[0].count",
    "setblock 2 -60 2 chest{Items:[{Slot:0b,id:'minecraft:diamond',count:63}]} strict ;; loot insert 2 -60 2 loot minecraft:blocks/diamond_ore",
    "setblock 2 -60 2 chest{Items:[{Slot:0b,id:'minecraft:stone',count:1}]} strict ;; loot insert 2 -60 2 loot minecraft:blocks/diamond_ore",
    "setblock 2 -60 2 furnace strict ;; loot insert 2 -60 2 loot minecraft:blocks/coal_ore ;; execute store result score #total result run data get block 2 -60 2 Items[0].Slot",
    "setblock 2 -60 2 stone strict ;; loot insert 2 -60 2 loot minecraft:blocks/diamond_ore",
    "setblock 2 -60 2 hopper{Items:[{Slot:0b,id:'minecraft:stone',count:64},{Slot:1b,id:'minecraft:dirt',count:1},{Slot:2b,id:'minecraft:dirt',count:1},{Slot:3b,id:'minecraft:dirt',count:1},{Slot:4b,id:'minecraft:dirt',count:1}]} strict ;; loot insert 2 -60 2 loot minecraft:blocks/diamond_ore",
    "setblock 2 -60 2 hopper{Items:[{Slot:0b,id:'minecraft:diamond',count:64},{Slot:1b,id:'minecraft:dirt',count:1},{Slot:2b,id:'minecraft:dirt',count:1},{Slot:3b,id:'minecraft:dirt',count:1},{Slot:4b,id:'minecraft:dirt',count:1}]} strict ;; loot insert 2 -60 2 loot minecraft:blocks/diamond_ore",
    "setblock 2 -60 2 chest{LootTable:'minecraft:chests/simple_dungeon',LootTableSeed:7L} strict ;; loot insert 2 -60 2 loot minecraft:blocks/diamond_ore",
    "setblock 2 -60 2 brewing_stand strict ;; loot insert 2 -60 2 loot minecraft:blocks/diamond_ore ;; execute store result score #total result run data get block 2 -60 2 Items[0].Slot",
    "data merge storage minecraft:t {a:[{b:[]},{b:[]}],c:{d:1}} ;; data get storage minecraft:t a[].b[].e",
    "data merge storage minecraft:t {a:[{b:[]},{b:[]}],c:{d:1}} ;; data get storage minecraft:t c.x.y",
    "data merge storage minecraft:t {a:[{b:[]},{b:[]}],c:{d:1}} ;; data modify storage minecraft:t c.e set from storage minecraft:t a[1].b[0]",
    "summon item 3 -60 3 {Item:{id:'minecraft:diamond',count:1},NoGravity:1b} ;; execute store result score #total result if entity @e[type=item,name=Diamond]",
    "summon item 3 -60 3 {Item:{id:'minecraft:diamond',count:1,components:{'minecraft:custom_name':'Shiny'}},NoGravity:1b} ;; execute store result score #total result if entity @e[type=item,name=Diamond]",
    "summon falling_block 3 -60 3 {BlockState:{Name:'minecraft:sand'},NoGravity:1b,Time:-1000} ;; execute store result score #total result if entity @e[type=falling_block,name='Falling Sand']",
    "summon villager 3 -60 3 {VillagerData:{profession:'minecraft:farmer',level:1,type:'minecraft:plains'},NoAI:1b} ;; execute store result score #total result if entity @e[type=villager,name=Farmer]",
    "summon villager 3 -60 3 {NoAI:1b} ;; execute store result score #total result if entity @e[type=villager,name=Villager]",
    "summon zombie_villager 3 -60 3 {NoAI:1b} ;; execute store result score #total result if entity @e[type=zombie_villager,name='Zombie Villager']",
    "summon tnt 3 -60 3 {fuse:1000,NoGravity:1b} ;; execute store result score #total result if entity @e[type=tnt,name='Primed TNT']",
    "summon armor_stand 3 -60 3 {CustomName:'Stand'} ;; execute store result score #total result if entity @e[type=armor_stand,name=Stand]",
    "summon chest_minecart 3 -60 3 {LootTable:'minecraft:chests/simple_dungeon',LootTableSeed:7L} ;; execute store result score #total result if items entity @e[type=chest_minecart,limit=1] container.* *",
    "summon chest_minecart 3 -60 3 {LootTable:'minecraft:chests/simple_dungeon',LootTableSeed:7L} ;; execute if slots entity @e[type=chest_minecart,limit=1] container.* ;; execute store result score #total result run data get entity @e[type=chest_minecart,limit=1] LootTableSeed",
    "summon chest_minecart 3 -60 3 {LootTable:'minecraft:chests/simple_dungeon',LootTableSeed:7L} ;; item replace entity @e[type=chest_minecart,limit=1] container.0 with stone ;; execute store result score #total result if items entity @e[type=chest_minecart,limit=1] container.* *",
    "summon chest_minecart 3 -60 3 {LootTable:'minecraft:chests/simple_dungeon',LootTableSeed:7L} ;; item replace entity @e[type=chest_minecart,limit=1] weapon.mainhand with stone ;; execute store result score #total result run data get entity @e[type=chest_minecart,limit=1] LootTableSeed",
    "summon chest_minecart 3 -60 3 {LootTable:'minecraft:chests/simple_dungeon',LootTableSeed:7L} ;; item replace entity @s hotbar.0 from entity @e[type=chest_minecart,limit=1] container.3 ;; execute store result score #total result if items entity @e[type=chest_minecart,limit=1] container.* *",
    "summon oak_chest_boat 3 -60 3 {LootTable:'minecraft:chests/simple_dungeon',LootTableSeed:7L} ;; execute store result score #total result if items entity @e[type=oak_chest_boat,limit=1] container.* *",
    "summon oak_chest_boat 3 -60 3 {LootTable:'minecraft:chests/simple_dungeon',LootTableSeed:7L} ;; item modify entity @e[type=oak_chest_boat,limit=1] container.0 {type:'set_count',count:1} ;; execute store result score #total result if items entity @e[type=oak_chest_boat,limit=1] container.* *",
    "setblock 2 -60 2 chest{Items:[{Slot:0b,id:'minecraft:diamond',count:1}]} strict ;; setblock 4 -60 4 chest strict ;; execute store result score #total result if blocks 2 -60 2 2 -60 2 4 -60 4 all",
    "setblock 2 -60 2 chest{Items:[{Slot:0b,id:'minecraft:diamond',count:1}]} strict ;; setblock 4 -60 4 chest{Items:[{Slot:0b,id:'minecraft:diamond',count:1}]} strict ;; execute store result score #total result if blocks 2 -60 2 2 -60 2 4 -60 4 all",
    "setblock 2 -60 2 chest strict ;; setblock 4 -60 4 chest{CustomName:'\"x\"'} strict ;; execute store result score #total result if blocks 2 -60 2 2 -60 2 4 -60 4 all",
    "setblock 2 -60 2 chest strict ;; setblock 4 -60 4 chest{components:{'minecraft:lore':['\"a\"']}} strict ;; execute store result score #total result if blocks 2 -60 2 2 -60 2 4 -60 4 all",
    "setblock 2 -60 2 chest{LootTable:'minecraft:chests/simple_dungeon'} strict ;; setblock 4 -60 4 chest{LootTable:'minecraft:chests/simple_dungeon'} strict ;; execute store result score #total result if blocks 2 -60 2 2 -60 2 4 -60 4 masked",
    "setblock 2 -60 2 stone strict ;; setblock 4 -60 4 stone strict ;; execute store result score #total result if blocks 2 -60 2 2 -60 2 4 -60 4 all",
    "setblock 2 -60 2 barrel strict ;; setblock 4 -60 4 barrel{Items:[{Slot:3b,id:'minecraft:stone',count:2}]} strict ;; execute store result score #total result if blocks 2 -60 2 2 -60 2 4 -60 4 all",
    "give @s diamond 3 ;; setblock 2 -60 2 chest strict ;; item replace block 2 -60 2 container.0 from block 2 -60 2 {type:slot_range,source:this,slots:'hotbar.0'} ;; execute store result score #total result run data get block 2 -60 2 Items[0].count",
    "give @s stick ;; setblock 2 -60 2 chest strict ;; item replace block 2 -60 2 {type:slot_range,source:this,slots:'hotbar.1'} with stone 2",
    "give @s stone 2 ;; setblock 2 -60 2 chest strict ;; item modify block 2 -60 2 {type:slot_range,source:this,slots:'hotbar.0'} {type:\"set_count\",count:5}",
    "give @s stick ;; item replace entity @e[type=cow] {type:slot_range,source:this,slots:'hotbar.*'} with diamond",
    "give @s stone 5 ;; execute store result score #total result run execute if items entity @e[type=cow] {type:slot_range,source:this,slots:'hotbar.*'} stone",
    "give @s stone 5 ;; execute store result score #total result run execute if slots entity @e[type=cow] [{type:slot_range,source:this,slots:'hotbar.*'},{type:slot_range,slots:'weapon.*'}]",
    "give @s stick ;; item replace entity @s hotbar.1 from entity @e[type=cow,limit=1] {type:slot_range,source:attacker,slots:'weapon.mainhand'}",
    "give @s stick ;; item replace entity @s hotbar.2 from entity @e[type=cow,limit=1] {type:slot_range,source:container,slots:'weapon.mainhand'}",
    "give @s stick ;; execute as @e[type=cow,limit=1] run item replace entity @p {type:slot_range,source:this,slots:'weapon.mainhand'} with diamond",
    "give @s shulker_box ;; item replace entity @s {type:contents,component:container,slot_source:{type:slot_range,slots:'hotbar.0'}} with diamond 3",
    "give @s shulker_box ;; item replace entity @s {type:contents,component:container,slot_source:{type:slot_range,slots:'hotbar.0'}} with diamond 3 ;; item replace entity @s hotbar.1 from entity @s {type:contents,component:container,slot_source:{type:slot_range,slots:'hotbar.0'}}",
    "give @s shulker_box ;; item replace entity @s {type:contents,component:container,slot_source:{type:slot_range,slots:'hotbar.0'}} with diamond 3 ;; execute store result score #total result run execute if items entity @s {type:contents,component:container,slot_source:{type:slot_range,slots:'hotbar.0'}} diamond",
    "give @s shulker_box ;; item replace entity @s {type:contents,component:container,slot_source:{type:slot_range,slots:'hotbar.0'}} with diamond 3 ;; item modify entity @s {type:contents,component:container,slot_source:{type:slot_range,slots:'hotbar.0'}} {type:\"set_count\",count:5} ;; item replace entity @s hotbar.1 from entity @s {type:contents,component:container,slot_source:{type:slot_range,slots:'hotbar.0'}}",
    "give @s shulker_box ;; item replace entity @s {type:contents,component:container,slot_source:{type:slot_range,slots:'hotbar.0'}} with diamond 3 ;; item replace entity @s inventory.0 from entity @s {type:limit_slots,limit:1,slot_source:{type:contents,component:container,slot_source:{type:slot_range,slots:'hotbar.0'}}} ;; execute store result score #total result run execute if slots entity @s {type:contents,component:container,slot_source:{type:slot_range,slots:'hotbar.0'}}",
    "give @s stick ;; item replace entity @s {type:contents,component:container,slot_source:{type:slot_range,slots:'hotbar.0'}} with dirt 2 ;; item replace entity @s hotbar.1 from entity @s {type:contents,component:container,slot_source:{type:slot_range,slots:'hotbar.0'}}",
    "give @s bundle ;; item replace entity @s {type:contents,component:'minecraft:bundle_contents',slot_source:{type:slot_range,slots:'hotbar.0'}} with dirt 64 ;; item replace entity @s {type:contents,component:'minecraft:bundle_contents',slot_source:{type:slot_range,slots:'hotbar.0'}} with stone",
    "give @s bundle ;; item replace entity @s {type:contents,component:'minecraft:bundle_contents',slot_source:{type:slot_range,slots:'hotbar.0'}} with dirt 64 ;; item replace entity @s {type:contents,component:'minecraft:bundle_contents',slot_source:{type:slot_range,slots:'hotbar.0'}} with shulker_box",
    "give @s bundle ;; item replace entity @s {type:contents,component:'minecraft:bundle_contents',slot_source:{type:slot_range,slots:'hotbar.0'}} with dirt 63 ;; item replace entity @s hotbar.1 with egg 4 ;; item replace entity @s {type:limit_slots,limit:4,slot_source:{type:contents,component:'minecraft:bundle_contents',slot_source:{type:slot_range,slots:'hotbar.0'}}} from entity @s hotbar.1",
    "give @s bundle ;; item replace entity @s {type:contents,component:'minecraft:bundle_contents',slot_source:{type:slot_range,slots:'hotbar.0'}} with dirt 32 ;; item replace entity @s hotbar.1 from entity @s {type:contents,component:'minecraft:bundle_contents',slot_source:{type:slot_range,slots:'hotbar.0'}}",
    "give @s crossbow ;; item replace entity @s {type:contents,component:charged_projectiles,slot_source:{type:slot_range,slots:'hotbar.0'}} with arrow 2 ;; item replace entity @s hotbar.1 from entity @s {type:contents,component:charged_projectiles,slot_source:{type:slot_range,slots:'hotbar.0'}}",
    "execute store result score #total result run item replace entity @e[type=cow] weapon.mainhand with stone",
    "item replace entity @e[type=cow] weapon.mainhand with stone ;; execute if items entity @e[type=cow] weapon.mainhand stone",
    "item replace entity @s hotbar.1 from entity @s container.40",
    "data merge storage minecraft:t {s:\"hello\"} ;; data modify storage minecraft:t x set string storage minecraft:t s 1 4 ;; data get storage minecraft:t x",
    "data merge storage minecraft:t {s:\"hello\"} ;; data modify storage minecraft:t x set string storage minecraft:t s -2 ;; data get storage minecraft:t x",
    "data merge storage minecraft:t {n:3b} ;; data modify storage minecraft:t x set string storage minecraft:t n ;; data get storage minecraft:t x",
    "data merge storage minecraft:t {s:\"abc\"} ;; data modify storage minecraft:t x set string storage minecraft:t s -1 1",
    "data merge storage minecraft:t {a:{k:1}} ;; data modify storage minecraft:t x set string storage minecraft:t a",
    // `/loot … mine` / `fish` 的工具参数（官方 `LootCommand` 的 `mainhand` / `offhand` / `<tool>`），
    // 带 ` mine ` / ` fish ` 的题两边都比背包 36 格。
    // The `/loot … mine` / `fish` tool argument (vanilla `LootCommand` `mainhand` /
    // `offhand` / `<tool>`); cases with ` mine ` / ` fish ` compare the 36 inventory slots.
    "setblock 5 -60 5 stone strict ;; loot give @s mine 5 -60 5",
    "setblock 5 -60 5 stone strict ;; loot give @s mine 5 -60 5 diamond_pickaxe[enchantments={silk_touch:1}]",
    "setblock 5 -60 5 diamond_ore strict ;; loot give @s mine 5 -60 5 diamond_pickaxe[enchantments={fortune:3}]",
    "setblock 5 -60 5 diamond_ore strict ;; loot give @s mine 5 -60 5 diamond_pickaxe",
    "setblock 5 -60 5 oak_leaves strict ;; loot give @s mine 5 -60 5 shears",
    "setblock 5 -60 5 oak_leaves strict ;; loot give @s mine 5 -60 5",
    "setblock 5 -60 5 short_grass strict ;; loot give @s mine 5 -60 5 shears",
    "setblock 5 -60 5 stone strict ;; item replace entity @s weapon.mainhand with diamond_pickaxe[enchantments={silk_touch:1}] ;; loot give @s mine 5 -60 5 mainhand",
    "setblock 5 -60 5 oak_leaves strict ;; item replace entity @s weapon.offhand with shears ;; loot give @s mine 5 -60 5 offhand",
    "setblock 5 -60 5 stone strict ;; item replace entity @s weapon.offhand with diamond_pickaxe[enchantments={silk_touch:1}] ;; loot give @s mine 5 -60 5 mainhand",
    "setblock 5 -60 5 stone strict ;; item replace entity @s weapon.mainhand with diamond_pickaxe[damage=5,enchantments={silk_touch:1}] ;; loot give @s mine 5 -60 5 mainhand",
    "setblock 5 -60 5 stone strict ;; execute as @e[type=cow,limit=1,sort=nearest] run loot give Kitten mine 5 -60 5 mainhand",
    "setblock 5 -60 5 stone strict ;; summon minecart 4 -60 6 ;; execute as @e[type=minecart] run loot give Kitten mine 5 -60 5 mainhand",
    "loot give @s mine 5 -60 5",
    "loot give @s mine 5 400 5 shears",
    "setblock 5 -60 5 stone strict ;; loot give @s mine 5 -60 5 stick[max_damage=3,max_stack_size=2]",
    "setblock 5 -60 5 stone strict ;; loot replace entity @s hotbar.3 mine 5 -60 5 diamond_pickaxe[enchantments={silk_touch:1}]",
    "setblock 5 -60 5 stone strict ;; setblock 2 -60 2 chest strict ;; loot insert 2 -60 2 mine 5 -60 5 diamond_pickaxe[enchantments={silk_touch:1}]",
    "setblock 5 -60 5 stone strict ;; setblock 2 -60 2 chest strict ;; loot replace block 2 -60 2 container.4 mine 5 -60 5 diamond_pickaxe[enchantments={silk_touch:1}]",
    "setblock 5 -60 5 stone strict ;; loot spawn 5 -59 5 mine 5 -60 5 diamond_pickaxe[enchantments={silk_touch:1}]",
    "setblock 5 -60 5 bookshelf strict ;; loot give @s mine 5 -60 5 diamond_axe[enchantments={silk_touch:1}]",
    "loot give @s fish {pools:[{rolls:1,entries:[{type:\"minecraft:item\",name:\"minecraft:stick\",condition:{type:\"minecraft:match_tool\",predicate:{items:\"minecraft:shears\"}}}]}]} 5 -60 5 shears",
    "loot give @s fish {pools:[{rolls:1,entries:[{type:\"minecraft:item\",name:\"minecraft:stick\",condition:{type:\"minecraft:match_tool\",predicate:{items:\"minecraft:shears\"}}}]}]} 5 -60 5",
    "item replace entity @s weapon.offhand with shears ;; loot give @s fish {pools:[{rolls:1,entries:[{type:\"minecraft:item\",name:\"minecraft:stick\",condition:{type:\"minecraft:match_tool\",predicate:{items:\"minecraft:shears\"}}}]}]} 5 -60 5 offhand",
    "loot give @s fish {pools:[{rolls:1,entries:[{type:\"minecraft:item\",name:\"minecraft:stick\",condition:{type:\"minecraft:all_of\",terms:[{type:\"minecraft:entity_properties\",entity:\"this\",predicate:{\"minecraft:entity_type\":\"minecraft:player\"}},{type:\"minecraft:location_check\",predicate:{position:{x:5.5,y:-59.5}}}]}}]}]} 5 -60 5 stick",
    "loot give @s fish minecraft:gameplay/fishing 5 -60 5 fishing_rod",
    "loot give @s fish minecraft:gameplay/fishing 5 -60 5 fishing_rod[enchantments={luck_of_the_sea:3}]",
    "loot give @s fish minecraft:gameplay/fishing 5 400 5",
    "loot give @s mine 5 -60 5 ;; loot give @s fish {pools:[{rolls:1,entries:[{type:\"minecraft:item\",name:\"minecraft:stick\"}]}]} 5 -60 5",
    r#"loot give @s loot {pools:[{rolls:1,entries:[{type:"minecraft:item",name:"minecraft:stick",condition:{type:"minecraft:entity_properties",entity:"this",predicate:{"minecraft:type_specific/player":{stats:[{type:"minecraft:mined",stat:"minecraft:stone",value:0}]}}}}]}]}"#,
    r#"loot give @s loot {pools:[{rolls:1,entries:[{type:"minecraft:item",name:"minecraft:stick",condition:{type:"minecraft:entity_properties",entity:"this",predicate:{"minecraft:type_specific/player":{stats:[{type:"minecraft:mined",stat:"minecraft:stone",value:1}]}}}}]}]}"#,
    "loot give @s loot {pools:[{rolls:1,entries:[{type:\"minecraft:item\",name:\"minecraft:stick\",condition:{type:\"minecraft:all_of\",terms:[{type:\"minecraft:entity_properties\",entity:\"this\",predicate:{\"minecraft:entity_type\":\"minecraft:player\"}},{type:\"minecraft:location_check\",predicate:{position:{x:8.5,z:8.5}}}]}}]}]}",
    // 物品名字跟着组件变（官方 `Item.getName(stack)` 的覆写）：药水 / 喷溅 / 滞留 / 药水箭、
    // 磁石指针、带名字的玩家头颅、有底色的盾牌；成书标题是 `getCustomName`。
    // Names that follow components (vanilla `Item.getName(stack)` overrides): potions,
    // splash / lingering potions, tipped arrows, lodestone compasses, named player heads
    // and coloured shields; a written book's title is `getCustomName`.
    "give @s potion[potion_contents=\"minecraft:healing\"]",
    "give @s potion",
    "give @s potion[!potion_contents]",
    "give @s potion[potion_contents={custom_color:3}]",
    "give @s splash_potion[potion_contents=\"minecraft:strong_harming\"]",
    "give @s lingering_potion[potion_contents={potion:\"minecraft:long_night_vision\",custom_name:\"odd\"}]",
    "give @s tipped_arrow[potion_contents=\"minecraft:long_turtle_master\"] 3",
    "give @s tipped_arrow 2",
    "give @s potion[potion_contents=\"minecraft:water\",custom_name=\"Named\"]",
    "give @s potion[potion_contents=\"minecraft:healing\",item_name=\"Other\"]",
    "give @s compass[lodestone_tracker={tracked:false}]",
    "give @s compass",
    "give @s player_head[profile={name:\"Kitten\"}]",
    "give @s player_head[profile={id:[I;1,2,3,4]}]",
    "give @s shield[base_color=\"red\"]",
    "give @s written_book[written_book_content={title:\"Notes\",author:\"Kitten\",pages:[\"hi\"]}]",
    "give @s written_book[written_book_content={title:\" \",author:\"Kitten\",pages:[\"hi\"]}]",
    "item replace entity @s hotbar.3 with splash_potion[potion_contents=\"minecraft:swiftness\"]",
    "summon item 4 -60 6 {Item:{id:\"minecraft:potion\",count:1,components:{\"minecraft:potion_contents\":{potion:\"minecraft:long_swiftness\"}}}}",
    // 方块类覆写的 `getDrops`（官方 `LootCommand.dropBlockLoot` 走 `BlockState.getDrops`）：
    // 裂开的饰纹陶罐按左、后、前、右掉出 `minecraft:sherds`，没裂开的整罐带着装饰；潜影盒的
    // `minecraft:contents`（原版表不读它）。
    // The `getDrops` overrides of block classes (vanilla `LootCommand.dropBlockLoot` goes
    // through `BlockState.getDrops`): a cracked decorated pot drops `minecraft:sherds` in
    // left, back, front, right order and an intact one keeps its decorations; the shulker
    // box's `minecraft:contents` (unused by the vanilla table).
    "setblock 5 -60 5 decorated_pot[cracked=true]{sherds:{back:\"minecraft:brick\",left:\"minecraft:angler_pottery_sherd\",right:\"minecraft:skull_pottery_sherd\",front:{id:\"minecraft:prize_pottery_sherd\",components:{\"minecraft:custom_name\":\"prize\"}}}} strict ;; loot give @s mine 5 -60 5",
    "setblock 5 -60 5 decorated_pot[cracked=true]{sherds:{left:\"minecraft:angler_pottery_sherd\"}} strict ;; loot give @s mine 5 -60 5",
    "setblock 5 -60 5 decorated_pot[cracked=true] strict ;; loot give @s mine 5 -60 5",
    "setblock 5 -60 5 decorated_pot{sherds:{left:\"minecraft:angler_pottery_sherd\"}} strict ;; loot give @s mine 5 -60 5",
    "setblock 5 -60 5 shulker_box{Items:[{Slot:0b,id:\"minecraft:diamond\",count:7}]} strict ;; loot give @s mine 5 -60 5",
    // `copy_components` 把方块实体的组件写进物品：照 `PatchedDataComponentMap.applyPatch`，
    // 和物品默认组件相等的值（空的图案列表）不进补丁。
    // `copy_components` writes the block entity's components onto the item: per
    // `PatchedDataComponentMap.applyPatch` a value equal to the item's prototype (empty
    // layers) never enters the patch.
    "setblock 5 -60 5 white_banner{patterns:[{pattern:\"minecraft:creeper\",color:\"red\"}],CustomName:'\"flag\"'} strict ;; loot give @s mine 5 -60 5",
    "setblock 5 -60 5 white_banner{patterns:[]} strict ;; loot give @s mine 5 -60 5",
    "setblock 5 -60 5 white_banner strict ;; loot give @s mine 5 -60 5",
    // `BeehiveBlock.getDrops`：来源是点燃的 TNT 时先紧急放蜂，复制到物品上的 `bees` 就空了。
    // `BeehiveBlock.getDrops`: with a primed TNT as the source the bees are released first,
    // so the `bees` copied onto the item are empty.
    "setblock 5 -60 5 beehive{bees:[{entity_data:{id:\"minecraft:bee\"},ticks_in_hive:10,min_ticks_in_hive:600}]} strict ;; summon tnt 4 -60 6 {fuse:200} ;; execute as @e[type=tnt,limit=1] run loot give Kitten mine 5 -60 5 diamond_axe[enchantments={silk_touch:1}]",
    "setblock 5 -60 5 beehive{bees:[{entity_data:{id:\"minecraft:bee\"},ticks_in_hive:10,min_ticks_in_hive:600}]} strict ;; loot give @s mine 5 -60 5 diamond_axe[enchantments={silk_touch:1}]",
    // `/loot … kill`（官方 `LootCommand.dropKillLoot`）：目标的掉落表（`DeathLootTable` 优先），
    // 玩家来源才有 `LAST_DAMAGE_PLAYER`，没有表的实体报 `no_loot_table.entity`。
    // `/loot … kill` (vanilla `LootCommand.dropKillLoot`): the target's table
    // (`DeathLootTable` first), `LAST_DAMAGE_PLAYER` only for a player source, and
    // `no_loot_table.entity` for entities without one.
    "loot give @s kill @e[type=cow,limit=1,sort=nearest]",
    "loot give @s kill @s",
    "loot give @s kill @e[type=cow]",
    "loot give @s kill @e[type=pig]",
    "summon minecart 4 -60 6 ;; loot give @s kill @e[type=minecart,limit=1]",
    "summon tnt 4 -60 6 {fuse:200} ;; loot give @s kill @e[type=tnt,limit=1]",
    "summon item 4 -60 6 {Item:{id:\"minecraft:potion\",count:1,components:{\"minecraft:potion_contents\":{potion:\"minecraft:healing\"}}}} ;; loot give @s kill @e[type=item,limit=1]",
    "summon pig 4 -60 6 {DeathLootTable:\"minecraft:entities/blaze\"} ;; loot give @s kill @e[type=pig,limit=1]",
    "summon pig 4 -60 6 {DeathLootTable:\"minecraft:entities/blaze\"} ;; execute as @e[type=cow,limit=1,sort=nearest] run loot give Kitten kill @e[type=pig,limit=1]",
    "summon pig 4 -60 6 {DeathLootTable:\"blocks/dirt\"} ;; loot give @s kill @e[type=pig,limit=1]",
    "summon pig 4 -60 6 {DeathLootTable:\"\"} ;; loot give @s kill @e[type=pig,limit=1]",
    "summon pig 4 -60 6 {DeathLootTable:\"minecraft:empty\"} ;; loot give @s kill @e[type=pig,limit=1]",
    "summon pig 4 -60 6 {DeathLootTable:\"INVALID!\"} ;; loot give @s kill @e[type=pig,limit=1]",
    "loot spawn 5 -59 5 kill @e[type=cow,limit=1,sort=nearest]",
    "loot replace entity @s hotbar.2 kill @e[type=cow,limit=1,sort=nearest]",
    // 装备和槽位的物品谓词带组件：官方 `EntityEquipmentPredicate` / `SlotsPredicate` 把真实
    // 物品堆交给 `ItemPredicate`，组件按 `DataComponentGetter` 取（补丁、移除、物品默认值），
    // 所以精确表、部分谓词、移除过的组件和只有默认值的组件都要算得出来。
    // Item predicates with components on equipment and slots: vanilla
    // `EntityEquipmentPredicate` and `SlotsPredicate` hand the real stack to
    // `ItemPredicate`, whose components come from the `DataComponentGetter` (the patch, a
    // removal, the item's prototype), so the exact map, the partial predicates, a removed
    // component and a prototype-only component all have to resolve.
    "item replace entity @s weapon.mainhand with diamond_pickaxe[damage=120] ;; execute if predicate {type:\"minecraft:entity_properties\",entity:\"this\",predicate:{equipment:{mainhand:{items:\"minecraft:diamond_pickaxe\",components:{\"minecraft:damage\":120}}}}}",
    "item replace entity @s weapon.mainhand with diamond_pickaxe[damage=120] ;; execute if predicate {type:\"minecraft:entity_properties\",entity:\"this\",predicate:{equipment:{mainhand:{components:{\"minecraft:damage\":7}}}}}",
    "item replace entity @s weapon.mainhand with diamond_pickaxe ;; execute if predicate {type:\"minecraft:entity_properties\",entity:\"this\",predicate:{equipment:{mainhand:{components:{\"minecraft:damage\":0}}}}}",
    "item replace entity @s weapon.mainhand with diamond_pickaxe[damage=120] ;; execute if predicate {type:\"minecraft:entity_properties\",entity:\"this\",predicate:{equipment:{mainhand:{predicates:{\"minecraft:damage\":{durability:{min:1400}}}}}}}",
    "item replace entity @s weapon.mainhand with diamond_pickaxe[damage=120] ;; execute if predicate {type:\"minecraft:entity_properties\",entity:\"this\",predicate:{equipment:{mainhand:{predicates:{\"minecraft:damage\":{durability:{min:1500}}}}}}}",
    "item replace entity @s weapon.mainhand with diamond_pickaxe[!damage] ;; execute if predicate {type:\"minecraft:entity_properties\",entity:\"this\",predicate:{equipment:{mainhand:{predicates:{\"minecraft:damage\":{durability:{min:1}}}}}}}",
    "item replace entity @s armor.head with iron_helmet[enchantments={protection:4}] ;; execute if predicate {type:\"minecraft:entity_properties\",entity:\"this\",predicate:{equipment:{head:{predicates:{\"minecraft:enchantments\":[{enchantments:\"minecraft:protection\",levels:{min:4}}]}}}}}",
    "item replace entity @s container.5 with written_book[custom_name=\"Notes\"] ;; execute if predicate {type:\"minecraft:entity_properties\",entity:\"this\",predicate:{slots:{\"container.*\":{items:\"minecraft:written_book\",components:{\"minecraft:custom_name\":\"Notes\"}}}}}",
    "item replace entity @s container.5 with written_book[custom_name=\"Notes\"] ;; execute if predicate {type:\"minecraft:entity_properties\",entity:\"this\",predicate:{slots:{\"container.*\":{components:{\"minecraft:custom_name\":\"Other\"}}}}}",
    "item replace entity @s weapon.offhand with diamond_sword[enchantments={sharpness:5},custom_name=\"Edge\"] ;; execute if predicate {type:\"minecraft:entity_properties\",entity:\"this\",predicate:{slots:{\"weapon.offhand\":{predicates:{\"minecraft:enchantments\":[{enchantments:\"minecraft:sharpness\",levels:{min:5}}]},components:{\"minecraft:custom_name\":\"Edge\"}}}}}",
    "item replace entity @e[type=cow,limit=1] weapon.mainhand with golden_apple[custom_name=\"Snack\"] ;; execute as @e[type=cow,limit=1] if predicate {type:\"minecraft:entity_properties\",entity:\"this\",predicate:{equipment:{mainhand:{components:{\"minecraft:custom_name\":\"Snack\"}}}}}",
];

pub fn run(
    mut command: Command,
    ticks: Command,
    mut execution: Command,
    args: &[&str],
) -> Result<(), String> {
    let options = Options::parse(args)?;
    let output = command
        .args(ARGUMENT_CASES)
        .output()
        .map_err(|error| format!("cannot run java: {error}"))?;
    if !output.status.success() {
        return Err(format!(
            "CommandOracle.java failed: {}\n{}",
            output.status,
            String::from_utf8_lossy(&output.stderr)
        ));
    }
    let text = String::from_utf8(output.stdout)
        .map_err(|error| format!("oracle stdout is not UTF-8: {error}"))?;
    let mut stats = Stats::default();
    let mut seen_compounds = 0;
    let mut seen_tags = 0;
    let mut tags = Vec::new();
    let mut capacity = mc_bamboo_protocol::components::java_hash::TagCapacity::default();
    let mut seen_arguments = Vec::new();
    let mut seen_selectors = Vec::new();
    let mut seen_advancements = Vec::new();
    let (graph, _) = mc_bamboo_game::command::test_commands();
    for line in text.lines().filter(|line| !line.trim().is_empty()) {
        let value: Json =
            serde_json::from_str(line).map_err(|error| format!("bad oracle line: {error}"))?;
        match value.get("type").and_then(Json::as_str) {
            Some("header") => {
                if !value
                    .get("version")
                    .and_then(Json::as_str)
                    .is_some_and(|id| id == mc_bamboo_data::version::GAME_VERSION)
                {
                    return Err("oracle version does not match the generated data".to_owned());
                }
            }
            Some("tags") => {
                let operation = line_string(&value, "input")?;
                let expected = line_string(&value, "result")?;
                if operation == "reload" {
                    capacity = Default::default();
                    tags = capacity.reload(tags);
                } else if let Some(key) = operation.strip_prefix('+') {
                    if tags.is_empty() {
                        capacity = Default::default();
                    }
                    capacity.insert(&mut tags, key);
                } else if let Some(key) = operation.strip_prefix('-') {
                    capacity.remove(&mut tags, key);
                } else {
                    return Err(format!("unexpected tag operation: {operation}"));
                }
                let ours = tags.join(",");
                if ours != expected {
                    stats.mismatches.push(format!(
                        "tags {seen_tags} {operation}: java {expected}, rust {ours}"
                    ));
                }
                seen_tags += 1;
            }
            Some("compound") => {
                let input = line_string(&value, "input")?;
                let expected = line_string(&value, "result")?;
                let keys: Vec<_> = input.split(',').map(str::to_owned).collect();
                let order = mc_bamboo_protocol::components::java_hash::iteration_order(&keys);
                let ours = order
                    .into_iter()
                    .map(|i| keys[i].as_str())
                    .collect::<Vec<_>>()
                    .join(",");
                if ours != expected {
                    stats.mismatches.push(format!(
                        "compound {seen_compounds}: java {expected}, rust {ours}"
                    ));
                }
                seen_compounds += 1;
            }
            Some("selector") => {
                let input = line_string(&value, "input")?;
                let expected = line_string(&value, "result")?;
                let mut ours = select(&input);
                if options.break_self_test && input == "@e[type=minecraft:cow]" {
                    ours = "cow@999".to_owned();
                }
                stats.selectors += 1;
                seen_selectors.push(input.clone());
                if ours != expected {
                    stats
                        .mismatches
                        .push(format!("selector {input}: java {expected}, rust {ours}"));
                }
            }
            Some("advancement") => {
                let input = line_string(&value, "input")?;
                let expected = line_string(&value, "result")?;
                let ours = advancement_parse(&graph, &input);
                if options.break_self_test && input == "advancement grant @s everything" {
                    stats.mismatches.push("break-self-test".to_owned());
                }
                stats.advancement_commands += 1;
                seen_advancements.push(input.clone());
                if ours != expected {
                    stats
                        .mismatches
                        .push(format!("advancement {input}: java {expected}, rust {ours}"));
                }
            }
            Some("argument") => {
                let input = line_string(&value, "input")?;
                let expected = line_string(&value, "result")?;
                let (command, level) = input
                    .strip_prefix("#owner ")
                    .map_or((input.as_str(), permission::GAMEMASTERS), |command| {
                        (command, permission::OWNERS)
                    });
                let ours = match graph.parse(command, level) {
                    Ok(_) => "ok".to_owned(),
                    Err(failure) => {
                        let cursor = failure
                            .error
                            .context_cursor(failure.cursor)
                            .map_or(-1, |v| v as i32);
                        let mut message = format!("{cursor}|{}", failure.error.key);
                        for arg in failure.error.args {
                            use mc_bamboo_command::ErrorArg;
                            message.push('|');
                            message.push_str(&match arg {
                                ErrorArg::Text(text) => text,
                                ErrorArg::Int(value) => value.to_string(),
                                ErrorArg::Float(value)
                                    if failure.error.key.starts_with("argument.float.") =>
                                {
                                    mc_bamboo_nbt::java_float_to_string(value as f32)
                                }
                                ErrorArg::Float(value) => {
                                    mc_bamboo_nbt::java_double_to_string(value)
                                }
                                ErrorArg::Bool(value) => value.to_string(),
                            });
                        }
                        message
                    }
                };
                if ours != expected {
                    stats
                        .mismatches
                        .push(format!("{input}: java {expected}, rust {ours}"));
                }
                seen_arguments.push(input);
            }
            Some("command") => return Err("unexpected oracle command line".to_owned()),
            Some("end") => {}
            other => return Err(format!("unexpected oracle line type {other:?}")),
        }
    }
    if seen_tags != 3 * 193 {
        return Err(format!("expected 579 entity tag orders, got {seen_tags}"));
    }
    if seen_compounds != 3 * 96 {
        return Err(format!(
            "expected 288 compound orders, got {seen_compounds}"
        ));
    }
    if seen_arguments != ARGUMENT_CASES {
        return Err("missing or unexpected argument cases".into());
    }
    for selector in SELECTORS {
        if !seen_selectors.iter().any(|seen| seen == selector) {
            return Err(format!("oracle did not emit selector {selector}"));
        }
    }
    for command in ADVANCEMENT_COMMANDS {
        if !seen_advancements.iter().any(|seen| seen == command) {
            return Err(format!("oracle did not emit advancement command {command}"));
        }
    }
    let (tick_commands, world_ticks) = compare_tick_cases(ticks, &mut stats)?;
    let output = execution
        .arg("items")
        .args(ITEM_AND_DATA)
        .output()
        .map_err(|err| err.to_string())?;
    if !output.status.success() || std::env::var_os("EXECUTE_ORACLE_TRACE").is_some() {
        eprint!("{}", String::from_utf8_lossy(&output.stderr));
    }
    if !output.status.success() {
        return Err(format!("command execution failed: {}", output.status));
    }
    let mut seen = Vec::new();
    for line in String::from_utf8_lossy(&output.stdout)
        .lines()
        .filter(|line| line.starts_with('{'))
    {
        let value: Json = serde_json::from_str(line).map_err(|err| err.to_string())?;
        if value["type"] == "case" {
            let input = line_string(&value, "input")?;
            let expected = crate::execute_oracle::effects(&value)?;
            use mc_bamboo_game::ExecuteSnapshot;
            let snapshots = [
                ("inventory", ExecuteSnapshot::Inventory),
                ("block_entities", ExecuteSnapshot::BlockEntities),
                ("selected", ExecuteSnapshot::Selected),
            ];
            let ours = if let Some((field, kind)) = snapshots
                .iter()
                .copied()
                .find(|(field, _)| value.get(*field).is_some())
            {
                let command = input.clone();
                let (result, snapshot) = std::thread::Builder::new()
                    .stack_size(64 << 20)
                    .spawn(move || {
                        let _bound = mc_bamboo_data::world_data::bind_built_in();
                        let mut out = Vec::new();
                        let result = mc_bamboo_game::replay_execute_with_snapshot(
                            &command,
                            Some((kind, &mut out)),
                        );
                        (result, out)
                    })
                    .map_err(|e| e.to_string())?
                    .join()
                    .map_err(|_| "snapshot replay panicked")?;
                let expected: Vec<String> =
                    serde_json::from_value(value[field].clone()).map_err(|e| e.to_string())?;
                if snapshot != expected {
                    stats.mismatches.push(format!(
                        "{input}: java {field} {expected:?}, rust {snapshot:?}"
                    ));
                }
                result
            } else {
                crate::execute_oracle::replay_on_large_stack(&input)?
            };
            if expected != ours {
                stats
                    .mismatches
                    .push(format!("{input}: java {expected:?}, rust {ours:?}"));
            }
            seen.push(input);
        }
    }
    if seen != ITEM_AND_DATA {
        return Err("missing or unexpected item and data cases".into());
    }
    for mismatch in stats.mismatches.iter().take(options.show) {
        println!("{mismatch}");
    }
    if stats.mismatches.is_empty() {
        println!(
            "command-oracle: {} argument cases, {} selectors, {} advancement commands, {} tick commands, {} world ticks, {} item and data commands, all matched",
            seen_arguments.len(),
            stats.selectors,
            stats.advancement_commands,
            tick_commands,
            world_ticks,
            seen.len()
        );
        Ok(())
    } else {
        Err(format!(
            "command-oracle: {} mismatch(es) in {} selectors, {} advancement commands, {tick_commands} tick commands, {world_ticks} world ticks and {} item and data commands",
            stats.mismatches.len(),
            stats.selectors,
            stats.advancement_commands,
            seen.len()
        ))
    }
}

fn compare_tick_cases(mut command: Command, stats: &mut Stats) -> Result<(usize, usize), String> {
    let output = command
        .arg("ticks")
        .args(TICK_COMMANDS)
        .output()
        .map_err(|e| e.to_string())?;
    if !output.status.success() {
        return Err(format!(
            "tick commands: {}",
            String::from_utf8_lossy(&output.stderr)
        ));
    }
    let mut rows = Vec::new();
    let mut trace = Vec::new();
    for line in String::from_utf8_lossy(&output.stdout)
        .lines()
        .filter(|line| line.starts_with('{'))
    {
        let mut row: Json = serde_json::from_str(line).map_err(|e| e.to_string())?;
        if row["type"] == "tick" {
            row.as_object_mut().unwrap().remove("type");
            rows.push(row);
        } else if row["type"] == "tick_world" {
            trace.push(row["trace"].clone());
        }
    }
    if rows.len() != TICK_COMMANDS.len() {
        return Err(format!(
            "expected {} tick commands, got {}",
            TICK_COMMANDS.len(),
            rows.len()
        ));
    }
    for (java, rust) in rows
        .iter()
        .zip(mc_bamboo_game::command::replay_tick_commands(TICK_COMMANDS))
    {
        if *java != rust {
            stats
                .mismatches
                .push(format!("tick command: java {java}, rust {rust}"));
        }
    }
    let ours = serde_json::json!(mc_bamboo_game::command::replay_tick_world());
    if serde_json::json!(trace) != ours {
        stats
            .mismatches
            .push(format!("tick world: java {trace:?}, rust {ours}"));
    }
    Ok((rows.len(), trace.len()))
}

fn line_string(value: &Json, name: &str) -> Result<String, String> {
    value
        .get(name)
        .and_then(Json::as_str)
        .map(str::to_owned)
        .ok_or_else(|| format!("oracle line missing {name}"))
}

/// 用 Bamboo 的解析器算一个选择器在固定场景里的结果，格式和 Java 侧一致。
fn select(input: &str) -> String {
    let mut reader = StringReader::new(input);
    let Ok(Value::Entity(selector)) = parse_entity(&mut reader, false, false) else {
        return "error:parse".to_owned();
    };
    if reader.can_read() {
        return "error:trailing".to_owned();
    }
    let found = candidates(&selector);
    found
        .iter()
        .map(|(name, id)| format!("{name}@{id}"))
        .collect::<Vec<_>>()
        .join(",")
}

/// 固定场景的选择器结果。和 `select.rs` 的官方规则同一套；这里只算结果，不碰 `Region`。
fn candidates(selector: &mc_bamboo_command::EntitySelector) -> Vec<(&'static str, i32)> {
    let all = [
        ("Player", PLAYER, 8.5, 0.0, 8.5, "minecraft:player"),
        ("Cow", COW, 9.5, 0.0, 8.5, "minecraft:cow"),
        ("Item", ITEM, 10.5, 0.0, 8.5, "minecraft:item"),
    ];
    let origin = selector.position(mc_bamboo_core::Vec3::new(SPAWN.0, SPAWN.1, SPAWN.2));
    let mut found = Vec::new();
    for (name, id, x, y, z, kind) in all {
        use mc_bamboo_command::SelectorFilter;
        if selector.level.is_some()
            || !selector.filters.iter().all(|test| match test {
                SelectorFilter::Name(text, inverted) => (name == text) != *inverted,
                SelectorFilter::Type(text, inverted) => (short(text) == short(kind)) != *inverted,
                SelectorFilter::TypeTag(tag, inverted) => entity_tag_has(tag, kind) != *inverted,
                SelectorFilter::Tag(tag, inverted) => tag.is_empty() != *inverted,
                SelectorFilter::GameMode(..) => false,
                _ => true,
            })
        {
            continue;
        }
        if selector
            .distance
            .as_ref()
            .is_some_and(|bounds| !in_range(*bounds, squared(x, y, z, origin)))
        {
            continue;
        }
        if let Some(box_) = volume_box(origin, selector)
            && !box_.intersects(mc_bamboo_core::Aabb::new(
                x - 0.3,
                y,
                z - 0.3,
                x + 0.3,
                y + 1.0,
                z + 0.3,
            ))
        {
            continue;
        }
        found.push((name, id, squared(x, y, z, origin), kind));
    }
    if found.len() > 1 {
        match selector.order {
            mc_bamboo_command::SortOrder::Arbitrary => {}
            mc_bamboo_command::SortOrder::Nearest => {
                found.sort_by(|a, b| a.2.total_cmp(&b.2));
            }
            mc_bamboo_command::SortOrder::Furthest => {
                found.sort_by(|a, b| b.2.total_cmp(&a.2));
            }
            mc_bamboo_command::SortOrder::Random => {
                // 官方用 `Collections.shuffle`，结果不可复现；对拍不比较随机顺序。
                // Official uses `Collections.shuffle`; the oracle does not compare it.
            }
        }
    }
    let limit = selector.max_results.max(0) as usize;
    found.truncate(limit);
    found
        .into_iter()
        .map(|(_name, id, _, kind)| (output_name(kind), id))
        .collect()
}

fn output_name(kind: &str) -> &'static str {
    match kind {
        "minecraft:player" => "player",
        "minecraft:cow" => "cow",
        _ => "item",
    }
}

fn short(name: &str) -> &str {
    name.strip_prefix("minecraft:").unwrap_or(name)
}

fn entity_tag_has(tag: &str, kind: &str) -> bool {
    let id = mc_bamboo_data::registries::entity_type::NAMES
        .iter()
        .position(|name| short(name) == short(kind))
        .unwrap_or(usize::MAX) as i32;
    mc_bamboo_data::tags::TAG_GROUPS
        .iter()
        .find(|group| group.registry == "minecraft:entity_type")
        .and_then(|group| {
            group
                .tags
                .iter()
                .find(|entry| short(entry.name.trim_start_matches("minecraft:")) == short(tag))
        })
        .is_some_and(|entry| entry.ids.contains(&id))
}

fn squared(x: f64, y: f64, z: f64, origin: mc_bamboo_core::Vec3) -> f64 {
    let dx = x - origin.x;
    let dy = y - origin.y;
    let dz = z - origin.z;
    dx * dx + dy * dy + dz * dz
}

fn in_range(bounds: mc_bamboo_command::NumberBounds<f64>, squared: f64) -> bool {
    if let Some(min) = bounds.min
        && squared < min * min
    {
        return false;
    }
    if let Some(max) = bounds.max
        && squared > max * max
    {
        return false;
    }
    true
}

fn volume_box(
    origin: mc_bamboo_core::Vec3,
    selector: &mc_bamboo_command::EntitySelector,
) -> Option<mc_bamboo_core::Aabb> {
    if selector.delta_x.is_none() && selector.delta_y.is_none() && selector.delta_z.is_none() {
        let max = selector.distance?.max?;
        return Some(mc_bamboo_core::Aabb::new(
            origin.x - max,
            origin.y - max,
            origin.z - max,
            origin.x + max + 1.0,
            origin.y + max + 1.0,
            origin.z + max + 1.0,
        ));
    }
    let axis = |value: Option<f64>| {
        let value = value.unwrap_or(0.0);
        if value < 0.0 {
            (value, 0.0)
        } else {
            (0.0, value + 1.0)
        }
    };
    let (x0, x1) = axis(selector.delta_x);
    let (y0, y1) = axis(selector.delta_y);
    let (z0, z1) = axis(selector.delta_z);
    Some(mc_bamboo_core::Aabb::new(
        origin.x + x0,
        origin.y + y0,
        origin.z + z0,
        origin.x + x1,
        origin.y + y1,
        origin.z + z1,
    ))
}

/// 用 Bamboo 命令树解析一整行 `/advancement`，结果格式和 Java 侧一致：
/// 能解析 `ok`、有剩余输入 `trailing:<光标>`、解析失败 `error:<异常个数>`。
fn advancement_parse(graph: &mc_bamboo_command::CommandGraph, input: &str) -> String {
    match graph.parse(input, permission::GAMEMASTERS) {
        Ok(parsed) => {
            if parsed.cursor < input.len() {
                format!("trailing:{}", parsed.cursor)
            } else {
                "ok".to_owned()
            }
        }
        Err(failure) => {
            // 官方 `ParseResults` 对剩余输入报 `canRead()`，Bamboo 的 `parse`
            // 把它折成一条异常；按光标位置区分两种结果。
            if failure.error.key == "command.unknown.argument" {
                format!("trailing:{}", failure.cursor)
            } else {
                "error:1".to_owned()
            }
        }
    }
}
