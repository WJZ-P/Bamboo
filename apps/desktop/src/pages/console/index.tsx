import { useState } from "react";

import { CommandBar } from "../../components/console/CommandBar";
import { LogView } from "../../components/console/LogView";
import { errorText, t } from "../../i18n";
import { logs } from "../../state/logs";

/**
 * 控制台。地址：`#/console`、`#/console/<日期>` 是翻旧日志。
 *
 * 从哪取数：
 * - 实时日志：`state/logs` 的 `logs.useLines()`，最多一万行，头一次用到才去取
 * - 旧日志：`api` 的 `logDays()`、`readLog(哪天, 从第几行, 几行, 搜什么)`，接着翻用 `offset + lines.length`、看 `more`
 * - 执行命令：`api` 的 `runCommand(line)`，回 `{ ok, output }`；对大家说话 `say(…)`
 * - 命令补全里的插件命令：`state/lists` 的 `plugins`；在线的人：`state/players` 的 `players`
 * - 大事记：`state/timeline` 的 `timeline`，只看几种用 `timelineOf(…)`
 *
 * 旧控制台留下来的 `components/console/`：`LogView`（虚拟列表、自己折行、复制出来是干净的）和 `CommandBar`
 * （历史、补全、输入法），已经接上，外观归这一页改，用不上就删。
 *
 * The console. `components/console/` is what remains of the old one, already connected.
 */
export default function ConsolePage() {
  const lines = logs.useLines();
  const [follow, setFollow] = useState(true);
  const [failed, setFailed] = useState("");
  return (
    <div style={{ display: "flex", flexDirection: "column", height: "100%" }}>
      <h1>{t("控制台", "Console")}</h1>
      {failed && <p role="alert">{failed}</p>}
      <LogView
        lines={lines}
        query=""
        follow={follow}
        onFollowChange={setFollow}
        containsPrivateValue={() => false}
        empty={t("还没有日志", "No log lines yet")}
      />
      <CommandBar onFailed={(reason) => setFailed(errorText(reason))} />
    </div>
  );
}
