import { type PluginView, setPlugin } from "../../api";
import { formatList, t } from "../../i18n";
import { plugins } from "../../state/lists";
import { ask } from "../../ui";
import { leaning } from "./Remove";
import { nameOf, told } from "./words";

/** 停用、启用。有别的插件靠着它时先问一句。 / Turn off or on, asking first when others lean on it. */
export async function flip(plugin: PluginView, on: boolean) {
  const need = on ? [] : leaning(plugins.get().value?.plugins ?? [], plugin);
  if (need.length) {
    const sure = await ask({
      title: t(`停用「${nameOf(plugin)}」？`, `Turn off ${nameOf(plugin)}?`),
      note: t(`${formatList(need)} 要靠它，重启后也会跟着起不来。`, `${formatList(need)} cannot load without it after the restart.`),
      confirm: t("停用", "Turn off"),
    });
    if (!sure) return false;
  }
  return told(
    setPlugin(plugin.id, on).then(plugins.put),
    on ? t("没启用成", "Could not turn it on") : t("没停用成", "Could not turn it off"),
  );
}
