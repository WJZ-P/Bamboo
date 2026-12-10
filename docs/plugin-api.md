# 原生插件 API

把插件放在服务器目录的 `plugins/<id>/`，重启后生效。目录名和清单 `plugin.toml` 的 `id` 相同。动态库放在 `lib/<目标三元组>/`，例如 macOS 的 `lib/aarch64-apple-darwin/libguard.dylib`。必需依赖先装载，同一层按标识符字节序装载。目录为空时使用原有命令树。

## 契约与生命周期

当前 ABI 为 0.1，实验期要求主、小版本都匹配。插件导出 `bamboo_plugin_v1`，返回含尺寸和版本的静态 `PluginDescriptor`。C 声明见 [bamboo_plugin.h](../crates/mc-bamboo-plugin-abi/include/bamboo_plugin.h)。函数表在尾部扩展。文本视图是指针和 UTF-8 字节数，只在调用期间借用。输出字符串写入调用方的 `TextBuffer`，容量不足时返回 `TOO_OLD` 并写回所需字节数。玩家、维度和方块状态句柄只在当前服务器实例有效，方块建议以注册名保存。

| 回调 | 可用操作 |
| --- | --- |
| `on_load(host, info)` | 读取配置和登记事件、命令。第二个参数 `LoadInfo` 携带插件根目录的绝对 UTF-8 路径。SDK 的 `Registrar::plugin_dir()` 持有其副本。 |
| `on_enable()` | 世界已打开，主控尚未开始第一刻。可以解析方块名、排任务、发消息。 |
| `on_disable()` | 正常关服时，各岛已交回，最终保存玩家之前逆装载序执行。返回 `Status`，关闭失败会记录插件名，其余插件继续停用。 |

每个经过 SDK 导出的回调都捕获 Rust panic，插件使用 `panic = "unwind"`。宿主保留原生库直到进程退出，更新插件后重启。C 回调需要自行处理其语言的异常。

## 事件与命令

进服和离开在主控通知。聊天和命令预处理也在主控执行，可取消。签名聊天已通过合法性和签名检查，取消只抑制广播，发件人的链继续推进。命令文本不带开头的斜杠。破坏和放置在拥有方块的岛上执行，齐步模式由主控在该岛上执行。取消后客户端沿用现有的方块纠正和预测确认。

监听器按优先级、插件装载序、插件内登记序执行。普通登记使用 `Registrar::event`。参数 `ignore_cancelled = true` 时跳过已经取消的事件。最后的 `Registrar::monitor` 在 SDK 层只收到只读事件。宿主只采纳普通监听器写回的取消位。嵌套最多八层。

`Registrar::command("hello", 0, cookie)` 登记根字面量和可选的贪婪字符串参数。权限等级为 0 到 4。插件 `guard` 登记的命令也可写成 `/guard:hello`。遇到官方重名时使用带前缀的形式，插件间相同的短名由最先登记者取得。玩家在发起人的岛上执行，控制台的玩家句柄为零。`/plugins` 列出装载的插件。

## 上下文与调度

从 `Registrar::api()` 取得可保存的函数表。每次调用都使用当前线程正在执行的插件回调。可以读取本岛玩家的名字、UUID、坐标、维度和游戏模式，用 `read_block` 读方块，用 `write_block` 走标准方块更新路径。全局回调没有同步借到任何岛。`find_block` 以注册名解析默认状态，`block_name` 反查注册名，`game_tick` 读取主控刻或本岛收到的快照。

`message` 发送纯文本，`message_json` 发送经过组件解析的 JSON，玩家句柄零表示广播。给别的岛上的玩家发消息时，效果交给主控，经目标岛投递。全局写的时限取决于岛交回的时间：

- 按时交回的岛，最晚下一刻生效。
- 慢岛在实际交回时落地。
- 岛被判死后，其未交回的效果丢弃。

`run_global(delay, cookie)` 在主控执行。`run_at(dim, chunk_x, chunk_z, delay, cookie)` 在到期时拥有区块的岛执行。`run_on_player(uuid, delay, cookie)` 在到期时重新解析玩家的位置，传送和换维度后仍跟随。延时以全局游戏刻计，最短一刻。同一到期刻按提交序执行，慢岛交回后继续派发。区块未加载或玩家离线时，宿主在主控调用 `on_retired(cookie)`。任务不会主动加载区块。插件自己的跨岛共享状态仍需同步。

| 结果 | 插件的处理 |
| --- | --- |
| `NO_CONTEXT` | 当前回调已结束、派工已撤销或调用来自插件自己的线程。结束这次操作。可以在有效回调中提前安排需要的后续任务。 |
| `NOT_OWNED` | 当前岛没有目标玩家或区块。按位置或玩家排任务，在目标岛执行。 |
| `PANICKED` | 宿主记录失败的插件和回调，禁用其监听器和任务。查看日志，修复后重启。 |

## 示例

`tools/mc-bamboo-plugin-example` 下的 `guard` 是可装载、也可在测试里静态登记的插件。示例配置保护主世界中的一个闭区间，`/guard mark` 在 20 刻后把指定方块放在发起人当时的脚下。

```toml
mark_block = "minecraft:gold_block"

[box]
dimension = "minecraft:overworld"
min = [0, 60, 0]
max = [15, 80, 15]
```

```rust
fn on_command(&self, player: u64, _: &str, _: u64) -> Result<(), Status> {
    let uuid = self.api.player(player)?.uuid;
    self.api.run_on_player(uuid, 20, 0)
}
```

## 行为对照

`BAMBOO_TEST_PLUGIN=noop` 通过静态描述符登记六个空监听器，并在每次全局任务中安排下一刻的空任务。测试插件不发布命令根。`BAMBOO_TEST_PLUGIN=noop-cancel-chat` 是同一门槛的负对照，它会取消聊天。用后者运行 `chat_reaches_everyone_in_the_world_including_the_sender` 时，应当观察到缺少聊天帧，测试失败。

## 与初稿的偏离

- `on_disable` 返回 `Status`。装载时另传带尺寸前缀的 `LoadInfo`，目录无法表示为 UTF-8 时跳过该插件。
- 单岛关服超时而岛未归还时，跳过插件停用并保留现有存盘时限。混合模式按派工票据撤销新回调和上下文权限，已进入的原生回调自行返回。关服时还有回调未归还的插件保留资源，日志记下插件和回调，其余插件照常逆序停用。
- 方块层仅增加一处通用放置检查，在实际位置和拟放状态确定之后、首次方块写入之前。它覆盖脚手架延伸与双格植物的上格清理，方块层只接收调用方的检查函数。
- 全局写的下一刻上限适用于按时交回的岛。慢岛与判死岛沿用现有的全局效果交回规则。
