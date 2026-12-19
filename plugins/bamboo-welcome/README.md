# Bamboo Welcome

原生 Rust 插件 · 作者 Bamboo Contributors · 版本 0.1.0 · Bamboo SDK 1.3。

每位玩家进服时收到自己的欢迎语，不会把提示刷到其他人的聊天栏里。

| 命令 | 效果 |
| --- | --- |
| `/welcome` | 再看一次欢迎语，关闭进服提醒时改为显示服规 |
| `/rules` | 查看本服规则 |

两个命令对所有玩家开放。遇到同名命令时用 `/bamboo_welcome:welcome` 和 `/bamboo_welcome:rules`。

## 安装与配置

在仓库根目录运行 `python3 tools/package-plugins.py`（Python 3.11+），把生成的 `target/plugin-packages/bamboo_welcome.zip` 放入服务器的插件目录并重启。选择与服主系统匹配的原生库，不要重命名 ZIP。

首次启动会在插件目录的 `bamboo_welcome/config.toml` 写入[示例配置](default.toml)。每行是纯文本，`{player}` 代表正在查看消息的玩家。例如：

```toml
welcome = ["{player}，欢迎来竹林！从出生点向北走就是公共农场。"]
rules = ["进出牧场随手关门。", "砍完树记得补种！"]
```

修改后重启生效。欢迎语 0–8 行，设 `welcome = []` 关闭进服提醒；服规 1–32 行。每行最多 512 字节，不能是空行。配置错误时会记录错误并跳过加载，不会覆盖你的文件。

测试：`cargo test --locked -p bamboo-welcome`。
