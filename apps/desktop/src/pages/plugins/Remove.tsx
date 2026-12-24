import { useState } from "react";

import { type PluginView, removePlugin } from "../../api";
import { formatList, t } from "../../i18n";
import { pluginRelations } from "../../lib/pluginRelations";
import { plugins } from "../../state/lists";
import { useRunning } from "../../state/server";
import { ConfirmDialog, Dim, Stack, Tick } from "../../ui";
import { nameOf } from "./words";

/** 在用的插件里，哪些没有它就起不来。 / Plugins in use that will not load without this one. */
export function leaning(all: PluginView[], plugin: PluginView) {
  return pluginRelations(all, plugin).dependents
    .filter(({ optional, target }) => !optional && target && target.state !== "skipped")
    .map(({ target }) => nameOf(target!));
}

/** 删插件：按住才算，数据留不留自己选，缺省留着。 */
export function RemoveDialog({ plugin, all, onClose, onDone }: { plugin: PluginView; all: PluginView[]; onClose: () => void; onDone: () => void }) {
  const running = useRunning();
  const [wipe, setWipe] = useState(false);
  const need = leaning(all, plugin);
  // 多出来的一份、读不出 id 的坏包，数据不是它的。 / The data belongs to the copy in use, not to a spare.
  const spare = plugin.reason === "duplicateId" || plugin.reason === "manifest";
  return (
    <ConfirmDialog
      danger
      title={t(`删掉「${nameOf(plugin)}」？`, `Delete ${nameOf(plugin)}?`)}
      note={spare ? t(`只删「${plugin.file}」这一份。`, `Only this copy, "${plugin.file}".`) : running ? t("现在在跑的不动，重启以后就没有它了。", "What is running stays until the restart; after that it is gone.") : undefined}
      confirm={t("按住删除", "Hold to delete")}
      onConfirm={async () => {
        plugins.put(await removePlugin(plugin.file, !wipe));
        onDone();
      }}
      onClose={onClose}
    >
      <Stack $gap={10}>
        {need.length > 0 && <p>{t(`${formatList(need)} 要靠它，没有它也起不来。`, `${formatList(need)} cannot load without it.`)}</p>}
        {!spare && <Tick on={wipe} onChange={setWipe}>{t("它的配置和数据也一起删", "Delete its settings and data as well")}</Tick>}
        <Dim>
          {wipe
            ? t("存在玩家和世界里的那些（比如背包物品上的记号）删不掉，会留在存档里。", "What it stored on players and in the world stays in the save and cannot be removed here.")
            : !spare && t("配置和数据留着，以后装回来还能接着用。", "Its settings and data stay, ready for when you install it again.")}
          {t("", " ")}
          {t("删掉的先挪到插件文件夹里的 .trash，30 天后才真的清掉。", "Deleted files move to .trash in the plugin folder and are cleared after 30 days.")}
        </Dim>
      </Stack>
    </ConfirmDialog>
  );
}
