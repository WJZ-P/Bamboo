# 提交插件到 Bamboo 插件目录

[浏览插件目录](https://wjz-p.github.io/Bamboo/catalog.html) · [编辑目录条目](https://github.com/WJZ-P/Bamboo/edit/main/plugins/catalog.json) · [开发教程](../docs/plugin-guide.md)

有自己的插件？只需向 [catalog.json](catalog.json) 提交一条记录。源码继续放在你的仓库，别把动态库、压缩包或令牌提交到这里。合并后 Pages 会自动更新；页面只展示信息，不下载或运行第三方插件。

## 获取仓库自带的插件

[Bamboo Menus](bamboo-menus/README.md) 用 `/menu` 打开可配置的只读箱子菜单，支持左右键和原版对话框，可连接回家、传送和服规等命令。

[Bamboo Welcome](bamboo-welcome/README.md) 可以在插件首次记录玩家时私发新人说明，输入 `/welcome first` 重看，`/rules 2` 查看第二页服规。

[Wasm Host](../docs/plugin-guide.md#装上宿主) 是用来装 `.wasm` 组件插件的，自己不加玩法。只装原生插件时不需要它。

从[发布页](https://github.com/WJZ-P/Bamboo/releases)下载的 Windows 和 Linux 包里，`optional-plugins/` 已经带着这五个插件（Wasm Host 从 0.1.0-beta.2 的下一版起），停服后把要用的 ZIP 原样放进插件目录就行。

想要还没发布的版本，登录 GitHub 后打开 [Native plugin ZIPs 构建记录](https://github.com/WJZ-P/Bamboo/actions/workflows/native-plugins.yml)，选择对应提交的成功构建，
在 Artifacts 中下载 `bamboo-native-plugins-windows-linux-x86_64`。只解压下载的**外层**压缩包。
里面的每个插件 ZIP 都包含 Windows 和 Linux 的 x86_64 动态库，服务端按平台选择。用 `SHA256SUMS` 核对文件，
停服后把要用的 ZIP 原样放到[插件目录](../docs/plugin-guide.md#安装到服务端)，不要改名或将其拆开。其他架构请按源码自行编译。

从源码打包当前平台，或合并两个平台已经分别编译和验证过的构建（Python 3.11+）：

```bash
python3 tools/package-plugins.py
python3 tools/merge-plugins.py --windows path/to/windows-build --linux path/to/linux-build --output-dir target/native-plugins
```

合并只接收本仓库维护的五款插件，不接受额外文件。合并器会比对两边的清单、目标平台、动态库头和文件名。
社区插件请到对应作者的发布页下载。

## 提交或更新

1. 把下面的示例放在 JSON 数组末尾，记得和前一条之间加逗号。换成你自己的插件信息、命令和源码链接。更新已有插件时，按原来的 `id` 修改同一条。
2. 检查 `plugin.toml` 中的名称、版本和 ID。在源码仓库写清适用的服务端版本、所需权限、如何构建和安装。
3. 在仓库根目录运行下方自检，再提交 Pull Request，说明测试过的平台、版本和基本用法。维护者会核对条目和链接。目录收录不代表代码经过安全审计。

```json
{
  "id": "example_greeter",
  "name": "Example Greeter",
  "author": "Example Team",
  "version": "0.1.0",
  "abi": "1.3",
  "runtime": "native",
  "language": "Rust",
  "category": "administration",
  "description": {
    "zh": "玩家第一次进服时，给他发一条欢迎消息。",
    "en": "Send players a welcome message on their first visit."
  },
  "commands": ["/greet <player>"],
  "source": "https://github.com/your-account/example-greeter"
}
```

## 字段说明

- `id` 只用小写英文字母、数字和下划线，必须与清单一致。`id` 和显示名称 `name` 在目录内各自唯一；`sky`、`content` 是页面保留的 ID。
- `author` 填作者或团队；`version` 用三段版本号；`abi` 写编译时对应的 Bamboo 插件接口版本，比如 `"1.3"`，不是游戏版本。
- `runtime` 填 `native` 或 `wasm`，`language` 填编程语言。
- `category` 选择一种：`protection` 领地保护、`travel` 传送、`administration` 管理、`gameplay` 玩法、`tools` 工具、`other` 其他。
- `description.zh` 和 `description.en` 都填纯文本，说明玩家怎么用、有什么限制。`commands` 是斜杠开头的命令数组，没有命令就填 `[]`。
- `source` 填公开可访问的 HTTPS 源码地址。只有本仓库维护的插件才使用 `plugins/目录名`。如果已经发布，可以另加 `release` 字段指向 HTTPS 发布页；未发布就省略。请勿使用短链、临时签名链接或需要登录的页面。

## 提交前自检

只改目录时，准备 Node.js 24 和 Python 3.11+，不需要安装 npm 依赖或 Rust：

```sh
npm --prefix tools/pages run check:catalog
```

命令会检查 JSON、目录条目和仓库自带插件的清单。若找不到 Python，可把环境变量 `PYTHON` 设为解释器的完整路径。
报错里的数组下标从 0 开始。例如：

- `catalog.json[3] (example_greeter) description.en`：第 4 条记录缺少英文说明，或内容为空。
- `commands[1]: duplicate of commands[0]`：第二条命令与第一条重复，删掉一条即可。
- `catalog.json:18:3: invalid JSON`：检查第 18 行第 3 列附近的引号、逗号或括号。

提交后查看 PR 里的 **Plugin catalog check**。它使用目标分支的校验脚本，只读取拟合并的目录和自带插件清单，
不会访问社区链接、编译或加载插件，也不会部署网页。链接能否访问、版本是否可用仍需人工确认。

## 本地预览

想看看卡片和搜索效果，再在仓库根目录运行以下命令。构建会校验条目和站内链接。

```bash
npm --prefix tools/pages ci --ignore-scripts
npm --prefix tools/pages test
npm --prefix tools/pages run build
python3 -m http.server --bind 127.0.0.1 --directory target/pages 8080
```

打开 `http://127.0.0.1:8080/catalog.html`，试试按插件名或命令查找。目录的公开 JSON 在 `data/catalog.json`。

## Contributing a plugin

Open a pull request adding one entry to [catalog.json](catalog.json), following the example above. Use the manifest ID, a unique name, both descriptions and a public HTTPS source URL. List commands with their leading slash or use `[]`. Add `release` only if a release page exists. For updates, edit the existing entry instead of creating another one.

Run `npm --prefix tools/pages run check:catalog` with Node.js 24 and Python 3.11+ before submitting. It uses zero-based array indexes in errors. The PR check reads metadata only: it does not build plugins, fetch linked repositories or deploy the website.

Document the build, installation, permissions and supported platforms in your repository. Include the platforms and server versions you tested in the pull request. The catalog publishes metadata only; keep binaries in your own releases.
