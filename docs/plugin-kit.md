# 高层写法：事件、任务、命令和菜单

`bamboo-plugin` 有两种写法，装进同一台服务器互不影响：

| | 高层写法 | 底层写法 |
|---|---|---|
| 入口 | `use bamboo_plugin::prelude::*;`、`plugin!(P)` | `bamboo_plugin::Plugin`、`export_plugin!(P)` |
| 事件和命令 | 登记处直接写处理函数，参数就是事件和命令参数 | 登记编号，再在 `on_event`、`on_command` 里分支 |
| 任务 | 提交闭包，状态写在闭包里 | 提交编号，在 `on_task` 里分支 |
| 认人、认地方 | `Player`、`Island` 只在够得着的回调里有对应的方法，用错编译不过 | 句柄，用错返回 `NOT_OWNED` |
| 说明 | 这一页 | [接口速查](plugin-reference.md)、[API 参考](plugin-api.md) |

新插件从高层写法开始。它没包到的，用 `server.api()` 拿底层的 `Api`，全部函数都在。
每种回调在哪条线程、能不能拿着锁调宿主这些规矩两种写法一样，见[你的代码会在哪条线程上跑](plugin-guide.md#你的代码会在哪条线程上跑)。

下面的例子都能编译，SDK 的文档测试会逐个检查。执行命令、隐身、改聊天正文、`remote` 这几样要 1.4 的服务端，在更旧的上面返回 `TOO_OLD` 的错误；
方法说明里写着「1.4 的 …」的都是这种。

例子里的 `serde` 要写进自己的 `Cargo.toml`，模板里已经有了：`serde = { version = "1", features = ["derive"] }`。

## 第一个插件

```rust
use bamboo_plugin::prelude::*;

struct Hello {
    visits: Stored<u32>,
}
impl Hello {
    fn joined(&self, e: On<PlayerJoin>) -> Result {
        let count = self.visits.edit(e.player(), |n| {
            *n += 1;
            Ok(*n)
        })?;
        e.player().send(text(format!("第 {count} 次来")).gold())
    }
}
impl Plugin for Hello {
    fn load(app: &mut App<Self>) -> Result<Self> {
        app.on(Self::joined);
        app.command(cmd("hello").run(|_: &Self, call: Call| call.reply("你好")));
        Ok(Self { visits: app.stored("visits") })
    }
    fn enable(&self, server: Server) -> Result {
        server.info("准备好了");
        Ok(())
    }
}
plugin!(Hello);
```

- `load` 里登记事件和命令、读配置，返回插件自己。登记有几处写错，一次全报出来。
- `enable` 在所有插件装好之后来，`disable` 在关服时来，都可以不写。
- 处理函数写成方法或闭包都行，第一个参数是插件自己（闭包写 `|me: &Self, ..|`），什么都不返回或者返回 `Result`。
- `self` 由各岛的线程共用，要改的东西放进 `Mutex`、原子变量或下面的几种存储。

## 出错了会怎样

`?` 传出去的错误只算这一次没做成：写进日志（带源码行号，同一处重复出错时只记第 1、2、4、8…次），插件照常工作。
命令出错时执行的人还会看到原版那句「尝试执行该命令时出现意外错误」。

说给玩家听的话用 `Error::say`，不进日志：

```rust
# use bamboo_plugin::prelude::*;
fn pay(purse: &mut i64, price: i64) -> Result {
    if *purse < price {
        return Err(Error::say(text("钱不够").red()));
    }
    *purse -= price;
    Ok(())
}
```

`.context("读价目表")` 给错误加一句说明，`Option` 也能用：`player.held()?.context("手上没东西")?`。
panic 会让整个插件停用，别用它表示普通的失败。

事件里取消了还想说一句，先取消再返回那句话：`e.cancel(); return Err(Error::say("这里是别人的领地"));`。取消了
就是取消了，后面不管返回什么都不会撤回。

## 事件

`On<事件名>` 就是要订阅的事件，字段直接读：`e.damage_type`、`e.to.x`。全部名字和字段见[事件速查](https://wjz-p.github.io/Bamboo/plugins.html)。

```rust
# use bamboo_plugin::prelude::*;
# struct Guard;
# impl Plugin for Guard { fn load(app: &mut App<Self>) -> Result<Self> {
app.on(|_: &Self, e: On<PlayerChat>| {
    if e.text().contains("广告") {
        e.cancel();
    }
});
app.on(|_: &Self, e: On<PlayerHurt>| e.set_damage(e.damage()? * 0.5)).priority(Priority::High);
app.on(|_: &Self, e: On<EntityDrops>| {
    let mut items = e.items()?;
    items.push(e.server().item("emerald", 1)?);
    e.set_items(&items)
});
app.watch(|_: &Self, e: Seen<BlockBreak>| {
    e.server().info(format!("{} 挖了一块，取消={}", e.player().name(), e.is_cancelled()));
});
# Ok(Self) } }
```

- `app.on` 能改能取消，`.priority(..)` 排先后，`.skip_cancelled()` 跳过已经取消的。`app.watch` 只看最终结果。
- 只读通知没有 `cancel`，观察者改不了结果，写了编译不过，报错里说该用什么。
- 骑乘、给羊染色、苦力怕充能、唤魔者施法这类少数事件会让每座岛的实体阶段改成单线程，要写 `app.on_precise` 才订得上。
- `e.dim()` 是在哪个维度，`e.pos` 是哪一格；带位置的事件写 `e.to.dim()`、`e.to.block()`。
- `e.player()` 能做什么看这个事件借出了多少。死亡、受伤这些回调里碰不到背包和血量，编译器会拦住，写成
  `e.player().defer(|_: &Self, player| player.set_food(20, 5.0))?` 推到下一刻。

能改内容的事件：

| 事件 | 能改什么 |
|---|---|
| `PlayerChat` | `replace` 换掉整条，`show_as` 只换正文，`only_to` 只给一部分人看 |
| `PlayerHurt`、`EntityHurt` | `damage`、`set_damage`、`source`、`weapon` |
| `PlayerDeath` | `set_outcome(DeathOutcome::default().keep_items().respawn_now())` |
| `EntityDrops`、`BlockDropItem`、`PlayerFish` | `items`、`set_items`；`EntityDrops` 的 `set_amount` 改经验 |
| `BlockExplode`、`BlockFertilize`、`StructureGrow` | `cells` 看是哪些格，`retain` 挑出要留的 |
| `PrepareResult`、`CraftResult` | `ingredient` 看材料，`result`、`set_result` 换成品 |
| `EntityKnockback`、`PlayerVelocity` | `set_velocity` |
| `SignEdit`、`Announcement` | `set_lines`、`set_text` |
| `PreLogin`、`ServerListPing` | `deny` 拒绝并说原因，`set_listing` 改服务器列表 |

## 任务

```rust
# use bamboo_plugin::prelude::*;
# struct P { round: TaskGroup }
# impl P { fn show(&self, player: Player, server: Server) -> Result {
// 跟着玩家走，他换岛也找得到；下线就算了。
player.after(20, |_: &Self, player| player.send("一秒后"))?;
// 闭包能改自己捕获的东西，倒计时不用另外存。
let mut left = 3;
player.every(20, move |_: &Self, player| -> Result<Next> {
    if left == 0 {
        player.title(text("开始！").red(), "")?;
        return Ok(Next::Stop);
    }
    player.title(left.to_string(), "")?;
    left -= 1;
    Ok(Next::Again)
})?;
// 投到别的地方去做：一个人、一片区块、主控、整个世界。
server.at(Dimension::Overworld, [0, 0]).run(|_: &Self, island: Island| {
    let top = abi::BlockPos { x: 0, y: 64, z: 0 };
    island.set_block(Dimension::Overworld, top, &Block::new("gold_block"))
})?;
// 一批人各做一件，各在自己的岛上；不在线的跳过。
server.each(|_: &Self, player: Player| player.set_food(20, 5.0))?;
// 几个人的岛合在一起跑一次，两边的背包一起动。
let (a, b) = (player.id(), player.id());
server.together([a, b]).run(move |_: &Self, island: Island| {
    let (Some(a), Some(b)) = (island.player_here(a), island.player_here(b)) else { return Ok(()) };
    let gem = island.item("diamond", 1)?;
    if a.take(gem, 1)? { b.give(gem)?; }
    Ok(())
})?;
// 慢活在后台线程上做，做完回到玩家身边。
server
    .background(|_: &Self| std::fs::read_to_string("top.txt"))
    .then_with(player.id(), |_: &Self, player, text| player.send(text?))?;
// 归到一组，散场时一次撤掉。
server.global().group(&self.round).every(20, |_: &Self, server| server.broadcast("滴"))?;
self.round.cancel();
# Ok(()) } }
```

- `run`、`after`、`every` 返回的 `Task` 可以 `cancel()`；丢掉它任务照跑。
- `.gone(|me: &Self, server, why| ..)` 在玩家下线、区块卸载时改跑这个。
- `TaskGroup` 撤过就关了，下一局另建一个。
- 别的线程（自己起的 HTTP 服务、数据库回调）先在回调里拿 `server.remote()?`，那边用
  `remote.with(id).run(..)` 回来。插件停用或关服以后，这个入口上的调用都返回错误。

## 流程：把「等一会儿再接着做」写成直线

```rust
# use bamboo_plugin::prelude::*;
# struct Warp;
# impl Warp {
fn home(&self, player: Player) -> Result {
    let from = player.location()?;
    player.flow(move |_: Me<Self>, cx: Flow| async move {
        for left in (1..=3).rev() {
            cx.player()?.send(format!("{left}……"))?;
            cx.sleep(20).await?;
            if cx.player()?.location()?.distance(from).is_none_or(|moved| moved > 0.5) {
                return Err(Error::say("你动了，传送取消。"));
            }
        }
        let player = cx.teleport(from, 0.0, 0.0).await?;
        player.send("到了")
    })?;
    Ok(())
}
# }
```

| 等什么 | 写法 |
|---|---|
| 时间 | `cx.sleep(刻).await?` |
| 有人叫醒，最多等这么久 | `cx.wait(&self.ready, 刻).await?`，叫醒了是 `true`；另一头 `self.ready.raise()` |
| 换到别人、别处、主控、整个世界 | `cx.hop(id)`、`cx.hop_to(dim, chunk)`、`cx.hop_global()`、`cx.hop_world()` |
| 区块加载 | `cx.load(..)`，返回的 `Ticket` 留着就不卸载 |
| 传送、复活存档、放结构、执行命令 | `cx.teleport`、`cx.restore`、`cx.place_structure`、`cx.run_command` |
| 后台线程算完 | `cx.background(..)` |

玩家、岛和世界只借给这一步，`.await` 之后要重新 `cx.player()?`，忘了编译不过，报错里说 `not Send`、指着那个变量。
后面不再用它也算拿着，所以把用到 `player`、`island` 的几行包进一对 `{ }`，或者像上面那样直接连着写。

玩家下线、区块卸载时流程收到错误，`why_gone()` 说得出原因。流程一次只等一件事，`join`、`select` 两个 `.await` 会当场
报错，要同时做就开两个流程。别的库的 future 不会被叫醒，在流程里等它也会当场报错；把它放进 `cx.background`。

## 命令

```rust
# use bamboo_plugin::prelude::*;
# struct Mod;
# impl Mod {
fn ban(&self, call: Call, who: PlayerId, time: Span, why: Option<String>) -> Result {
    let name = call.server().name_of(who).unwrap_or_default();
    call.reply(format!("封了 {name} {time}：{}", why.unwrap_or_default()))
}
# }
# impl Plugin for Mod { fn load(app: &mut App<Self>) -> Result<Self> {
app.command(
    cmd("ban2")
        .about("封禁玩家")
        .permission("mod.ban", 3)
        .arg(arg::anyone("who"))
        .arg(arg::duration("time").or(Span::FOREVER))
        .arg(arg::rest("why").optional())
        .run(Self::ban)
        .sub(cmd("list").run(|_: &Self, call: Call| call.pages("/ban2 list", 1, 8, ["没有人"]))),
);
# Ok(Self) } }
```

- 处理函数按声明的顺序收参数，每个 `.arg` 一个；`.optional()` 是 `Option<T>`，`.or(值)` 是 `T`。对不上时编译器指出来。
- 第一个参数写 `Player` 就只有玩家能执行，写 `Call` 控制台也行。`call.reply` 总是回给执行的人，控制台执行时写进控制台。
- 有子命令、没写 `.run` 的命令，直接执行时列出玩家能用的子命令和说明。说明可以写文案的键，按各人的语言显示。
- 要一次动几座岛上的人，在最上面写 `.whole_world()`，处理函数多收一个 `World`。它会让所有岛停下来等，只给偶尔一次的活用。
- `.replace_vanilla()` 让不带前缀的名字归自己，原版的仍叫 `/minecraft:名字`。
- 执行别的命令：`server.run_command`、`cx.run_command` 以控制台身份，4 级，别把玩家打的字拼进去；菜单的 `After::Run`
  以玩家身份，按 0 级，他自己的等级和权限都不看，所以缺省要更高等级的命令用不了；要看权限就在按钮的回调里用 `player.has` 判断，直接做事。

| 参数 | 得到 |
|---|---|
| `int`、`long`、`number`、`flag` | 数和是非，`.range(1..=64)` 限范围 |
| `word`、`quoted`、`rest` | 一个词、带引号的一句、剩下的全部；`.one_of([..])` 限定几样，`.suggest(..)` 自己补全 |
| `player`、`players` | 在线玩家的 `PlayerId`，认 `@p`、`@a` |
| `anyone` | 来过的人，不在线也行 |
| `entities` | 选中的实体，`target.on(island)` 取出本岛的 |
| `block_pos`、`position`、`dimension` | 坐标和维度，认 `~` |
| `duration` | `1d12h`、`30m`、`perm` |

## 文字和语言

`text("你好").gold().bold().hover("提示").run("/home")` 拼一段，`+` 接起来。服主写在文件里的用标记：
`<gold>`、`<#ff8800>`、`<b>`、`<gradient:red:gold>`、`<click:run:/home>`，也认 `&a`、`&l`、`&#ff8800`。

```rust
# use bamboo_plugin::prelude::*;
# struct Shop;
# impl Plugin for Shop { fn load(app: &mut App<Self>) -> Result<Self> {
app.messages(&[
    ("zh_cn", "bought = \"买了 <gold>{count}</gold> 个\""),
    ("en_us", "bought = \"Bought <gold>{count}</gold>\""),
])?;
app.command(cmd("buy").run(|_: &Self, player: Player| player.tell("bought", &[("count", 3.into())])));
# Ok(Self) } }
```

文件在插件目录的 `lang/<语言>.toml`，第一次启动时写出来，服主改了不会被覆盖；升级后文件里没有的新键用自带的。
按玩家客户端的语言选，缺的一条一条往后退：`zh_tw` → `zh_cn` → `en_us` → 第一份。
`bamboo.` 开头的键是 SDK 自己的提示（冷却、只能由玩家执行、翻页、时长……），中英各一份，写同名的键就换掉它。

## 配置和数据

```rust
# use bamboo_plugin::prelude::*;
#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Settings {
    price: i64,
    wait: Span,
}
impl Config for Settings {
    fn check(&self) -> Result<(), Problem> {
        Problem::unless(self.price > 0, "price", "要大于 0")
    }
}
# struct Shop;
# impl Plugin for Shop { fn load(app: &mut App<Self>) -> Result<Self> {
let settings: Live<Settings> = app.config("config.toml", "price = 10\nwait = \"30s\"\n")?;
let total = settings.price * 2;
settings.reload()?;
# let _ = total;
# Ok(Self) } }
```

`config` 的第二个参数是带注释的默认配置，通常写成 `include_str!("../default.toml")`。没有文件时写出这一份；升级后里面新加的
选项连同注释补进服主的文件，他写的不动，删掉的不会补回来。新选项在结构体上要有 `#[serde(default)]`，缺省值和 `default.toml`
里写的一样，细则见[配置文件](plugin-guide.md#配置文件)。

有 `deny_unknown_fields` 时，写错的名字只在日志里提醒，例如 `config.toml:2 不认识 prcie，是不是想写 price`，别的选项照常生效；不写就没有提醒。

写错值时插件不装，日志里是 `config.toml:1 price: 要大于 0`。`reload` 出错时继续用原来的；想让执行重载的人也看到写错在哪，
写 `settings.reload().or_else(|error| Err(Error::say(error.to_string())))?`。

| 数据 | 用什么 | 什么时候没 |
|---|---|---|
| 每个玩家一份，跟着存档走 | `app.stored("home")` → `Stored<T>` | 不会 |
| 插件自己的一份 | `app.saved("warps")` → `Saved<T>`，在插件目录的 `warps.json` | 不会；改过一秒内写盘，关服前写完 |
| 同上，跟着世界走 | `app.saved_in_world(..)` | 不会 |
| 在线玩家的临时数据 | `app.player_map()` → `PlayerMap<T>` | 下线 |
| 冷却 | `app.cooldown(刻)` → `self.cd.take(player)?` | 停服；退出重进不清 |
| 每座岛一份 | `app.island_state()` → `IslandState<T>`，不用锁 | 停服；两岛合并时只留一份，要相加用 `island_state_merged` |

`edit(|value| ..)` 里返回 `Err` 就当没改过。`Saved` 的文件读不懂时插件不装、文件原样留着；丢了也不要紧的用
`saved_or_new`，坏文件改名成 `.bad` 再从空的开始。先写临时文件再改名，断电不会留下半个。

- 存的结构体上写 `#[serde(default)]`，升级时才能加字段；不写的话旧文件缺了新字段就读不懂。
- 读不回来的东西存不进去，`edit` 当场返回错误：小数不能是 NaN，表的键只能是文字、整数或 `PlayerId`。
- `edit` 的闭包里只改数据。在里面再改同一份是错误，宿主函数也可能绕一圈触发你自己的监听器。
- 同一个名字只打开一次，别处要用就 `clone()`，拿到的是同一份。

## 圈地

```rust
# use bamboo_plugin::prelude::*;
# use std::sync::Mutex;
struct Park {
    spawn: Mutex<Option<Region>>,
}
impl Park {
    fn crossed(&self, e: On<RegionCross>) -> Result {
        if e.is_entering() && !e.player().has("park.enter") {
            e.cancel();
            return Err(Error::say("要有门票"));
        }
        Ok(())
    }
}
impl Plugin for Park {
    fn load(app: &mut App<Self>) -> Result<Self> {
        app.on(Self::crossed);
        // 只听圈里面的，圈外挖方块不花一点时间。
        app.on(|_: &Self, e: On<BlockBreak>| e.cancel()).in_regions();
        Ok(Self { spawn: Mutex::default() })
    }
    fn enable(&self, server: Server) -> Result {
        let corners = [(-32, -64, -32), (31, 319, 31)].map(|(x, y, z)| abi::BlockPos { x, y, z });
        *self.spawn.lock().unwrap() = Some(server.region(Dimension::Overworld, corners, Watch::Ask)?);
        Ok(())
    }
}
```

- 两头的角都算在内，下一刻生效。`Region` 丢掉就撤了，要存着；它只管这一次运行，开服时在 `enable` 里照存盘的数据重新圈。
- `Watch::Ask` 进出前先问，能 `cancel`；`Watch::Cross` 只告诉一声；`Watch::Listen` 不报进出，只给 `in_regions` 用。
- 圈了好几块时用 `e.region` 和 `region.id()` 对。

## 货币

```rust
# use bamboo_plugin::prelude::*;
struct Bank {
    coins: Coins,
}
impl Bank {
    fn pay(&self, player: Player, who: PlayerId, amount: String) -> Result {
        let amount = self.coins.parse(&amount).say("金额写错了")?;
        match self.coins.transfer(player.id(), who, amount) {
            Ok(_) => player.send(format!("付了 {}", self.coins.format(amount))),
            Err(PayError::Insufficient { .. }) => Err(Error::say("钱不够")),
            Err(error) => Err(error.into()),
        }
    }
}
impl Plugin for Bank {
    fn load(app: &mut App<Self>) -> Result<Self> {
        app.command(cmd("pay").arg(arg::anyone("who")).arg(arg::word("amount")).run(Self::pay));
        Ok(Self { coins: app.currency("coins", 2) })
    }
}
```

金额是整数，`1250` 就是 `12.50`，`parse` 和 `format` 换算。存盘、转账两边一起成都由服务端管，对方不在线也行。
启用时才打开，`load` 里还不能用。用别的插件的货币写 `app.currency_of_another("coins")`，见[经济账本](plugin-api-1.3.md#经济账本)。

## 物品和方块

```rust
# use bamboo_plugin::prelude::*;
# const LEVEL: PersistentKey<i32> = PersistentKey::new("level");
# struct Forge { ruby: ItemDef }
# impl Forge {
fn forge(&self, player: Player) -> Result {
    let server = player.server();
    let gem = self.ruby.make(server, 3)?.write(&LEVEL, &1)?;
    player.give(gem)?;
    if let Some(held) = player.held()?
        && self.ruby.is(held)?
    {
        player.send(format!("{} 件，{:?} 级", held.count()?, held.read(&LEVEL)?))?;
    }
    if !player.take(server.item("diamond", 1)?, 5)? {
        return Err(Error::say("要 5 颗钻石"));
    }
    let (island, at) = (player.island(), player.location()?.block());
    let chest = Block::new("chest").with("facing", Direction::facing(0.0).turned(Turn::Around));
    island.set_block(Dimension::Overworld, at, &chest)?;
    island.container(Dimension::Overworld, at).give(gem)?;
    Ok(())
}
# }
# impl Plugin for Forge { fn load(app: &mut App<Self>) -> Result<Self> {
let ruby = app.item("ruby", Icon::new("diamond").name(text("红宝石").red()).glint());
# Ok(Self { ruby }) } }
```

- `Stack` 是副本，改它不动背包，要 `give`、`set_slot` 放回去。它只在这次回调里有效，存起来用 `to_bytes`。
- `ItemDef` 认的是藏在物品里的记号，铁砧改名骗不过。`ruby.recipe(Recipe::shapeless(["redstone"]), 1)` 写出能合成它的数据包配方。
- 背包和箱子都是 `Holder`：`give` 返回放不下几件，`give_all`、`take` 要么全做要么不动。`player.give` 放不下的丢在脚边。
- `island.players_near(at, 16.0)?`、`entities_near(at, 16.0, Some("cow"))?` 由近到远，半径最大 256。没加载和别的岛上的区块看不到，
  `skipped` 说有几块；要找全用 `whole_world`。

## 菜单

```rust
# use bamboo_plugin::prelude::*;
# struct Shop;
# impl Shop {
fn open(&self, player: Player) -> Result {
    Menu::chest("收购", 3)
        .put(13, input())
        .put(22, button(Icon::new("emerald").name("看看价"), |_: &Self, press: Press| {
            let count = press.item(13)?.map_or(Ok(0), |item| item.count())?;
            press.player.send(format!("{} 块", count * 2))
        }))
        .on_close(|_: &Self, closed: Closed| {
            let Some(item) = closed.take(13)? else { return Ok(()) };
            closed.player.send(format!("收下 {} 件", item.count()?))
        })
        .open(player)
}
# }
```

- 回调什么都不返回就留着菜单；返回 `After::Close`、`After::Open(menu)`、`After::Run("/spawn".into())` 换别的。
- `Menu::pages(标题, 行数, 按钮列表)` 自动分页，翻页键用玩家的语言；另外 `.put` 的格子每一页都在。
- `input()` 的格子里东西一直是玩家的，`on_close` 里 `take` 才收走；那里返回错误就全还给他，崩服也不丢。
- `Dialog` 是原版的对话框，用来问一句是不是。

## 花多少

订阅、派发、任务都没有额外的查表：事件回调比直接用 C 写多不到 1 纳秒，提交一个闭包任务约 0.1 微秒。
没用到的部分（菜单、配置、文案文件、JSON 解析）不会编进动态库。

## 从底层写法搬过来

两种写法一个插件里只能选一种，但可以分批：先换成 `plugin!`，还没改的部分用 `app.api()`、`server.api()` 接着调原来的函数。
按编号登记的旧回调（`registrar.event`、`registrar.command`）在 `plugin!` 下没有人接，第一次来时会在标准错误里提醒。
[Bamboo Welcome](../plugins/bamboo-welcome/src/lib.rs) 是用高层写法写的完整插件，带测试。
