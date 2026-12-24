import { errorText, t } from "../../i18n";
import { settings } from "../../state/settings";

/**
 * 设置。地址：`#/settings/<哪一类>`，类的名字在 `settings/fields.ts` 的 `GROUPS`；后面再接一项的名字是跳到那一项
 * （全局搜索会这样走，例如 `#/settings/basic/port`）。`#/settings/panel` 留给「这个界面」和登录着的设备。
 *
 * 从哪取数：
 * - 每一项：`state/settings` 的 `settings.useValue("port")`、`settings.edit("port", 25566)`；每一项的说明、上下限和
 *   校验在 `settings/fields.ts`，搜索在 `settings/settingsSearch.ts`
 * - 存、不要了：`settings.save()`、`settings.discard()`；存不成而 `clashes` 里有东西，是别处也改了同样的项，让人选
 * - 哪些要重启：`save()` 回来的 `waiting`，或者一直看 `server` 的 `snapshot.waiting`
 * - 文件写坏了：`error` 和 `damaged`，`settings.repair()` 重新生成
 * - 网页面板登录着的设备：`api/panel` 的 `listDevices()`、`forgetDevice(id)`（`null` 是除了自己都退出）、`logout()`；
 *   只有 `snapshot.host.kind` 是 `panel` 时有
 * - 语言：`i18n` 的 `useLanguageChoice()`、`setLanguage(…)`
 *
 * Settings, one group per address.
 */
export default function SettingsPage() {
  const { saved, error } = settings.use((view) => view);
  const unsaved = settings.useUnsaved();
  const motd = settings.useValue("motd") ?? "";
  return (
    <>
      <h1>{t("设置", "Settings")}</h1>
      {error != null && <p>{errorText(error)}</p>}
      {saved && (
        <label>
          {t("服务器介绍", "Description")}{" "}
          <input value={motd} onChange={(event) => settings.edit("motd", event.target.value)} /> {unsaved}
        </label>
      )}
    </>
  );
}
