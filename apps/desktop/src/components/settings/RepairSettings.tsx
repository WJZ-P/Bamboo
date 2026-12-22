import { useCallback, useState } from "react";

import { damagedSettings, resetSettings } from "../../api/bamboo";
import { errorText, toastStore } from "../../state/toastStore";
import { ConfirmDialog } from "../ui";

/**
 * 配置文件写坏时的出路：先查是哪一份读不懂，再问一句，坏的改名留底、写一份默认的。
 * `ask()` 查到写坏的文件就打开确认窗并返回 true。
 */
export function useSettingsRepair(onRepaired: () => void) {
  const [files, setFiles] = useState<string[] | null>(null);
  const ask = useCallback(async () => {
    const found = await damagedSettings().catch(() => []);
    if (found.length > 0) setFiles(found);
    return found.length > 0;
  }, []);

  const repair = async () => {
    setFiles(null);
    try {
      const kept = await resetSettings();
      // 留底的文件名要抄得下来，提示不自己消失。
      toastStore.push({
        kind: "success",
        title: "已换成默认设置",
        body: `坏掉的文件留在服务器目录的 ${kept.join("、")}。启动前先到设置页核对一遍。`,
        icon: "gear",
        sticky: true,
        action: { page: "settings", label: "去设置" },
      });
      onRepaired();
    } catch (reason) {
      toastStore.push({ kind: "error", title: "没有重新生成", body: errorText(reason), icon: "warning" });
    }
  };

  const dialog = files && (
    <ConfirmDialog title="用默认设置重新生成？" confirm="重新生成" onCancel={() => setFiles(null)}
      onConfirm={() => void repair()}>
      <p>
        会把读不懂的 <b>{files.join("、")}</b> 改名留在原处（名字后面加 .broken），再写一份默认的。
        其他文件和世界不动。
      </p>
      {files.includes("server.properties") && (
        <p>世界名字、端口、人数这些会变回默认值。世界不叫 world 的话，启动前先把世界名字改回来，不然会新建一个世界。</p>
      )}
      {files.includes("bamboo.toml") && (
        <p>用 Velocity 或 BungeeCord 的话，启动前要先把代理转发和密钥填回来，不然别人能冒用任何名字进服。</p>
      )}
      <p>只是写错了一两个字的话，照提示里说的那一行改好文件更省事。</p>
    </ConfirmDialog>
  );
  return { ask, dialog };
}
