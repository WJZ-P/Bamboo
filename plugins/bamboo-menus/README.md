# Bamboo Menus

输入 `/menu` 打开三行的原版箱子界面。物品是只读按钮，不占用玩家背包或世界里的箱子，无需客户端模组。
这是 Bamboo 原生插件，不读取 Spigot 的插件或配置文件。

## 安装

0.2.0 需要带 `open_chest`、`chest_user` 和 `finish_chest` 的 Bamboo 1.3 开发版服务端。
停服后把 `bamboo_menus.zip` 整包放进插件目录，第一次启动自动写入 `bamboo_menus/config.toml`。
改完配置后重启。已有配置不会被覆盖。**从 0.1 升级**时，旧的 `columns` 页面仍是对话框。要切换到箱子，请备份配置后参考[新版默认配置](default.toml)设置 `rows`、`slot` 和 `icon`。

- `/menu` 打开 `main`，`/menu shortcuts` 打开常用命令。重名时用 `/bamboo_menus:menu`。
- 默认的回家、传送需要 [Bamboo Essentials](../bamboo-essentials/README.md)，服规需要 [Bamboo Welcome](../bamboo-welcome/README.md)。没有安装时可删掉对应按钮。
- 菜单只发给输入命令的玩家。按钮执行的是玩家命令，服主不能靠菜单把控制台权限交给玩家。
- 左键点指南针打开常用命令，左键点床回家，右键点床列出所有家。箭头返回，屏障或 Esc 关闭。

## 可直接使用的配置

```toml
[permissions]
"menus.staff" = 2

[menus.main]
title = "{player} 的菜单"
rows = 3
buttons = [
  { slot=10, icon="minecraft:player_head", label="在线玩家", command="/list" },
  { slot=12, icon="minecraft:book", label="帮助", command="/help", right_command="/list", lore=["左键：命令帮助", "右键：在线玩家"] },
  { slot=14, icon="minecraft:ender_pearl", label="输入玩家名", suggest="/tpa " },
  { slot=16, icon="minecraft:redstone", label="管理工具", open="staff" },
  { slot=22, icon="minecraft:barrier", label="关闭", close=true },
]

[menus.staff]
title = "管理工具"
columns = 1
permission = "menus.staff"
buttons = [
  { label = "已装插件", command = "/plugins" },
  { label = "返回", open = "main" },
]
```

页面 ID 由 1–32 位英文字母、数字或下划线组成。必须有 `main`，每页选择一种布局：

- `rows = 1` 到 `6`：每行 9 格。从左上角第 0 格开始，向右再向下。每个按钮指定唯一的 `slot` 和物品注册名 `icon`。可选 `count`（默认 1，遵守物品堆叠上限）、`lore`（最多 8 行）、`right_command`（不设时左右键相同）。
- `columns = 1` 到 `4`：原版对话框，1–32 个按钮，不填箱子专用字段。

每个按钮选择一种动作：`command`（执行）、`open`（跳页）、`suggest`（预填）或 `close=true`（仅箱子，关闭）。箱子预填会先关闭菜单，再发送一条可点击的私聊提示。命令须以斜杠开头。
`{player}` 只替换标题、按钮文字和提示，不替换命令。配置结构在启动时校验，物品注册名和数量在开窗时按宿主注册表校验。

页面和按钮均可用 `permission` 引用上方声明的权限节点，值为默认最低 OP 等级 0–4。
玩家无权访问的子菜单入口自动隐藏，直接输入页名也要重新检查。按钮权限只控制展示，目标命令仍应自行检查权限。

查看[默认配置](default.toml)和[插件源码](src/lib.rs)。在仓库根目录运行 `cargo test --locked -p bamboo-menus`。
