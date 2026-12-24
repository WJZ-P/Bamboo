import { useState } from "react";

import { t } from "../../i18n";
import { start, usePhase } from "../../state/server";
import { world } from "../../state/world";
import { Button, Notice } from "../../ui";
import { told } from "./words";

/** 没开服时说一声改不了，旁边就能开。开着时什么都不画。 / Says why nothing can be changed, with a way out. */
export function Closed() {
  const phase = usePhase();
  const broken = world.use((view) => view.error !== null);
  const [busy, setBusy] = useState(false);
  if (phase === null || phase === "running") return null;
  if (phase !== "stopped") {
    return (
      <Notice tone="wait">
        {phase === "stopping" ? t("正在存盘停服，这会儿改不了。", "Saving and stopping; nothing can be changed right now.") : t("正在开服，开好就能改了。", "Starting up. You can change things once it is up.")}
      </Notice>
    );
  }
  return (
    <Notice
      action={!broken && (
        <Button size="small" icon="play" busy={busy} onClick={async () => {
          setBusy(true);
          await told(start(), t("没开起来", "It did not start"));
          setBusy(false);
        }}>{t("开服", "Start")}</Button>
      )}
    >
      {t("没开服。这里是存档里的样子，开服后才能改。", "The server is stopped. This is what the save holds; start it to change things.")}
    </Notice>
  );
}
