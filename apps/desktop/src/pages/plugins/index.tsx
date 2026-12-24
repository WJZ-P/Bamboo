import { errorText, t } from "../../i18n";
import { plugins } from "../../state/lists";

/**
 * 插件。地址：`#/plugins/<文件名>` 是打开着的那个（同一个 id 可能有几份，所以认 `file`）。
 *
 * 从哪取数：
 * - 列表：`state/lists` 的 `plugins.useAnswer()`
 * - 装：`snapshot.host.pickFiles` 为真用 `api` 的 `pickPlugin()`，不然让人选文件再 `uploadPlugin(file, 进度)`；
 *   看过草稿再 `installPlugin(token, key)`。网页面板要人再输一次管理令牌当 `key`；桌面端会弹系统的确认框，
 *   没答应时回 null
 * - 停、启、删：`setPlugin(id, on)`、`removePlugin(file, keepData)`。这几个和安装一样，回来的就是新列表：
 *   `plugins.put(…)`
 * - 配置：`pluginFiles`、`readPluginFile`、`writePluginFile`；`checked` 是 false 的（yml）要写明不检查写没写错；
 *   `canReload` 的可以 `reloadPlugin(id)` 马上生效
 * - 搜索和说人话：`lib/plugins`、`lib/pluginRelations`、`lib/pluginActivity`
 *
 * Plugins, opened by file name since several files can share an id.
 */
export default function PluginsPage() {
  const { value, error } = plugins.useAnswer();
  return (
    <>
      <h1>{t("插件", "Plugins")}</h1>
      {error != null && <p>{errorText(error)}</p>}
      <ul>{value?.plugins.map((plugin) => <li key={plugin.file}>{plugin.file} {plugin.state} {plugin.version}</li>)}</ul>
    </>
  );
}
