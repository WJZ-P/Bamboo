# Bamboo 短片《一刻，50 毫秒》

16:9，1920×1080，30 fps，48 秒。镜头与字幕由 `film.js` 控制，`score.py` 合成原创配乐与转场音效。渲染器复用官网的区块布置、实体实例和红石电路。Git 只存工程，不存客户端原图、个人录屏和大体积视频。

## 时间轴和数据口径

| 时间 | 镜头 | 依据 |
|---|---|---|
| 0–8 s | 红石脉冲、20 TPS 与 50 ms 的关系、竹林片名 | 目标刻率换算，背景取自制作者提供的本地 26.3 客户端 |
| 8–14.5 s | 20 人飞行跑图 | [results.json](../../docs/bench/results.json) 的 `explore-20`，仅比较 TPS，不代表区块吞吐量 |
| 14.5–22 s | 单区块 5,000 只僵尸 | [stress.json](../../docs/bench/stress.json)，实体姿态和重叠位置为示意 |
| 22–29.5 s | 2,304 组 15×15 红石阵列 | [array-limits.json](../../docs/bench/array-limits.json) |
| 29.5–34 s | 8,000 台直线时钟 | [clock-pressure.json](../../docs/bench/clock-pressure.json)，平均 CPU 占用以核计 |
| 34–42 s | 启动、在线调整刻率 10 → 20 | 独立临时超平坦空服，实际 Web 面板录屏；不是上面几组压测的现场 |
| 42–48 s | 项目地址 | GitHub 仓库 |

比较数据来自[历史实测](../../docs/benchmarks.md)，Apple M4 Pro，14 核，48 GB，三轮中位数。红石对比采用 Bamboo 开缓存、Paper 和 Folia 开启 Alternate Current。动画没有逐帧复原玩家轨迹、实体位置或电路波形。请勿将其描述为当前 Beta 版本的原版客户端跑分录像。

## 复剪

从仓库根目录运行。需要 Python 3.11+、NumPy、Node 24、Playwright、WebGL2 和带 libx264 的 FFmpeg。Windows 默认使用 Edge；其他平台需安装 Playwright Chromium。用本地 **26.3 客户端** 的 JAR 和对应的 assets 目录；全景图在资源索引中，JAR 内的同名占位图只有 1 像素。

```powershell
npm --prefix tools/pages ci --ignore-scripts
npm install --prefix media/teaser --no-save --no-package-lock playwright@1.62.1
python -m pip install numpy
$env:PANEL_BIN = 'target/release/bamboo-panel.exe'
$env:BAMBOO_BUILT_PLUGINS = 'target/plugin-packages'
python media/teaser/build.py --client '你的客户端.jar' --assets '你的.minecraft/assets'
```

先按[运行说明](../../docs/running.md)构建嵌入正式前端的面板，再用 `python tools/package-plugins.py` 构建本仓库的三个可信插件。录制器会从上述目录复制并在临时世界加载它们，只监听回环地址。不要指向日常服务器或其他来源的动态库。发布前检查录屏中可能显示的本机路径。

默认输出到 `target/teaser/`，也可通过 `TEASER_OUT` 指向独立目录。用 `--stills` 先抽帧；再次运行加 `--reuse-recording` 复用录屏和采样。复剪时保留 `capture/`，其中 `data.json` 是帧时间戳、切点、插件版本和实测样本。更换机器重录后检查字幕、窗口和切点；成片对照表为 `medians.json`。
