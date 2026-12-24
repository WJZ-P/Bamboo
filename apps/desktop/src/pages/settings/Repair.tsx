import { useState } from "react";

import { openServerDir } from "../../api";
import { errorText, formatList, t } from "../../i18n";
import { server, usePhase } from "../../state/server";
import { settings } from "../../state/settings";
import { Button, Dim, HoldButton, Line, Sign, Stack, toast, Window } from "../../ui";

/**
 * 设置文件读不出来。能自己改的说清哪里坏了，不想改的给一份新的；坏的那份改名留着。
 * Damaged settings files: say what is wrong for those who will fix it, or start from fresh ones.
 */
export function Repair() {
  const { error, damaged } = settings.use((view) => view);
  const folders = server.use((view) => view.snapshot?.host.openFolders ?? false);
  const stopped = usePhase() === "stopped";
  const [busy, setBusy] = useState(false);
  const files = formatList(damaged);
  const again = async () => {
    setBusy(true);
    await settings.load();
    setBusy(false);
    if (!settings.get().error) toast({ title: t("读到了", "Read them"), text: t("文件好了，设置都在", "The files are fine again"), icon: "gear" });
  };
  const repair = async () => {
    try {
      const kept = await settings.repair();
      toast({ title: t("换成新的了", "Replaced"), text: t(`坏的那份留成了 ${formatList(kept)}`, `The damaged ones are kept as ${formatList(kept)}`), icon: "gear" });
    } catch (reason) {
      toast.bad({ title: t("没换成", "Could not replace them"), text: errorText(reason) });
      throw reason;
    }
  };
  return (
    <Stack>
      <Sign
        tone="bad"
        title={damaged.length ? t("设置文件写坏了", "Damaged settings") : t("设置读不出来", "Unreadable settings")}
        lines={[damaged.length > 0 && files, t("修好以前开不了服", "The server cannot start until this is fixed")]}
      />
      <Window title={t("哪里坏了", "What is wrong")}>
        <Stack>
          <p style={{ userSelect: "text" }}>{errorText(error)}</p>
          <Line>
            <Button tone="bamboo" icon="restart" busy={busy} onClick={() => void again()}>{t("我改好了，再读一次", "I fixed it, read again")}</Button>
            {folders && <Button icon="folder" onClick={() => void openServerDir().catch(toast.bad)}>{t("打开文件夹", "Open the folder")}</Button>}
          </Line>
        </Stack>
      </Window>
      {damaged.length > 0 && (
        <Window title={t("不想自己改", "Rather not fix it by hand")}>
          <Stack>
            <p>
              {t(
                `把 ${files} 换成一份新的，里面都是缺省值。坏的那份改个名字留在旁边，以后还能照着抄。世界、备份、名单都不动。`,
                `Replaces ${files} with fresh files holding the defaults. The damaged ones stay next to them under another name to copy from. Worlds, backups and player lists are not touched.`,
              )}
            </p>
            <Line>
              <HoldButton disabled={!stopped} onDone={repair}>{t("按住换成新的", "Hold to replace them")}</HoldButton>
              {!stopped && <Dim>{t("要先停服。", "Stop the server first.")}</Dim>}
            </Line>
          </Stack>
        </Window>
      )}
    </Stack>
  );
}
