import { useCallback, useEffect, useState } from "react";
import styled from "styled-components";

import { type PluginFile, pluginFiles, type PluginView, readPluginFile, reloadPlugin, writePluginFile } from "../../api";
import { askRestart } from "../../app/power";
import { errorText, formatBytes, t } from "../../i18n";
import { server, useRunning } from "../../state/server";
import { createStore } from "../../state/store";
import { Button, Choices, Dim, Empty, Line, media, Notice, Skeleton, TextArea, toast } from "../../ui";
import { nameOf } from "./words";

/** 没存的改动，离开这一页也还在。键是「插件/文件」。 / Unsaved edits, kept when leaving the page. */
interface Draft {
  text: string;
  /** 从盘上读到时的样子，存的时候拿它对。 */
  read: string;
  hash: string;
}
const drafts = createStore<Readonly<Record<string, Draft>>>({});
const keep = (key: string, draft: Draft | null) => {
  const { [key]: _, ...rest } = drafts.get();
  drafts.set(draft ? { ...rest, [key]: draft } : rest);
};
const warn = (event: BeforeUnloadEvent) => event.preventDefault();
drafts.subscribe(() => {
  // 网页上关标签页时拦一下；桌面窗口关掉由外壳问。 / Only the browser needs this.
  if (server.get().snapshot?.host.kind !== "panel") return;
  window.removeEventListener("beforeunload", warn);
  if (Object.keys(drafts.get()).length) window.addEventListener("beforeunload", warn);
});

const Paper = styled(TextArea)`
  flex: 1 0 180px;
  min-height: 180px;

  & > textarea {
    align-self: stretch;
    height: auto;
    min-height: 0;
    resize: none;
  }

  ${media.narrow} {
    flex: none;
    height: 320px;
  }
`;

const Desk = styled.div`
  display: flex;
  flex-direction: column;
  gap: 12px;
  min-height: 100%;

  & > * {
    flex-shrink: 0;
  }
`;

/** 插件自己文件夹里的东西：能改的写在书上，别的只列出来。 / Its folder: text to edit, the rest listed. */
export function Files({ plugin }: { plugin: PluginView }) {
  const [files, setFiles] = useState<PluginFile[] | null>(null);
  const [error, setError] = useState<unknown>(null);
  const [chosen, setChosen] = useState<string | null>(null);
  const { id } = plugin;
  const read = useCallback(async () => {
    setError(null);
    try {
      setFiles(await pluginFiles(id));
    } catch (reason) {
      setError(reason);
    }
  }, [id]);
  useEffect(() => void read(), [read]);
  if (error !== null) {
    return <Empty bad title={t("读不出它的文件", "Its files cannot be read")} note={errorText(error)}><Button size="small" icon="restart" onClick={() => void read()}>{t("再试一次", "Try again")}</Button></Empty>;
  }
  if (!files) return <Skeleton rows={4} rowHeight={48} />;
  const texts = files.filter(({ editable }) => editable);
  const others = files.filter(({ editable }) => !editable);
  const file = texts.find(({ name }) => name === chosen) ?? texts[0];
  if (!files.length) {
    return <Empty icon="scroll" title={t("它没有配置文件", "It has no settings file")} note={plugin.state === "enabled" ? t("这个插件没什么要调的。", "There is nothing to adjust.") : t("有的插件头一次跑起来才会写一份出来。", "Some plugins write one the first time they run.")} />;
  }
  return (
    <Desk>
      {texts.length > 1 && <Choices label={t("哪个文件", "Which file")} value={file.name} options={texts.map(({ name }) => ({ value: name, label: name }))} onChange={setChosen} />}
      {file && <Editor key={`${id}/${file.name}`} plugin={plugin} file={file} alone={texts.length === 1} />}
      {others.length > 0 && <Dim>{t("别的文件，这里改不了：", "Other files, not editable here: ")}{others.slice(0, 12).map(({ name, bytes }) => `${name} (${formatBytes(bytes)})`).join(t("、", ", "))}{others.length > 12 && t(` 等 ${others.length} 个`, ` and ${others.length - 12} more`)}</Dim>}
    </Desk>
  );
}

function Editor({ plugin, file, alone }: { plugin: PluginView; file: PluginFile; alone: boolean }) {
  const key = `${plugin.id}/${file.name}`;
  const kept = drafts.use((all) => all[key]);
  const running = useRunning();
  const [onDisk, setOnDisk] = useState<{ text: string; hash: string } | null>(kept ? { text: kept.read, hash: kept.hash } : null);
  const [failed, setFailed] = useState<unknown>(null);
  const [error, setError] = useState<unknown>(null);
  const [busy, setBusy] = useState<"save" | "reload" | null>(null);
  const [saved, setSaved] = useState(false);
  const read = useCallback(async () => {
    setFailed(null);
    setError(null);
    try {
      setOnDisk(await readPluginFile(plugin.id, file.name));
    } catch (reason) {
      setFailed(reason);
    }
  }, [plugin.id, file.name]);
  useEffect(() => {
    if (!drafts.get()[key]) void read();
  }, [key, read]);

  if (failed !== null) return <Empty bad title={t("打不开这个文件", "This file cannot be opened")} note={errorText(failed)}><Button size="small" icon="restart" onClick={() => void read()}>{t("再试一次", "Try again")}</Button></Empty>;
  if (!onDisk) return <Skeleton rows={6} rowHeight={40} />;
  const text = kept?.text ?? onDisk.text;
  const dirty = kept !== undefined;
  // 重读只有在跑、而且有这个命令的插件才行。 / Rereading needs a running plugin that supports it.
  const live = running && plugin.canReload && plugin.pending !== "remove";
  const change = (next: string) => {
    setSaved(false);
    keep(key, next === onDisk.text ? null : { text: next, read: onDisk.text, hash: onDisk.hash });
  };
  const save = async () => {
    if (!dirty || busy) return;
    setBusy("save");
    setError(null);
    try {
      const { hash } = await writePluginFile(plugin.id, file.name, text, onDisk.hash);
      setOnDisk({ text, hash });
      // 存的时候又打了几个字，那几个字还算没存。 / Keep what was typed while it was saving.
      const now = drafts.get()[key];
      keep(key, now && now.text !== text ? { text: now.text, read: text, hash } : null);
      setSaved(true);
    } catch (reason) {
      setError(reason);
    }
    setBusy(null);
  };
  const reload = async () => {
    setBusy("reload");
    try {
      const { ok, output } = await reloadPlugin(plugin.id);
      if (!ok) throw new Error(output.join("\n") || t("它没说为什么。", "It did not say why."));
      setSaved(false);
      toast({ title: t(`${nameOf(plugin)} 用上新配置了`, `${nameOf(plugin)} uses the new settings`), text: output.join("\n"), icon: "scroll" });
    } catch (reason) {
      toast.bad({ title: t("它没能重读配置", "It could not read its settings again"), text: errorText(reason) });
    }
    setBusy(null);
  };
  return (
    <>
      {alone && <Dim>{file.name}</Dim>}
      <Paper
        look="book"
        mono
        value={text}
        invalid={error !== null}
        aria-label={file.name}
        onChange={change}
        onKeyDown={(event) => {
          if ((event.ctrlKey || event.metaKey) && event.key.toLowerCase() === "s") {
            event.preventDefault();
            void save();
          }
        }}
      />
      {!file.checked && <Dim>{t("这种文件存的时候不检查写没写错。写错了插件会读不出来，改完看看它还好不好。", "This kind of file is not checked for mistakes when saved. With a mistake the plugin cannot read it, so look whether it still works.")}</Dim>}
      {error !== null && (
        <Notice tone="bad" action={<Button size="small" onClick={() => { keep(key, null); void read(); }}>{t("扔掉改动，重新打开", "Drop my changes and reopen")}</Button>}>{errorText(error)}</Notice>
      )}
      {saved && !dirty && (
        <Notice tone="wait" icon="check" action={live
          ? <Button size="small" icon="restart" busy={busy === "reload"} onClick={() => void reload()}>{t("让它现在重读", "Have it read them now")}</Button>
          : running && <Button size="small" icon="restart" onClick={() => void askRestart()}>{t("重启…", "Restart…")}</Button>}>
          {live ? t("存好了，插件还没重读。", "Saved. The plugin has not read it yet.") : running ? t("存好了，重启服务器以后生效。", "Saved. It takes effect after the server restarts.") : t("存好了，下次开服时用上。", "Saved. It is used from the next start.")}
        </Notice>
      )}
      <Line>
        <Button tone="plank" icon="save" busy={busy === "save"} disabled={!dirty} onClick={() => void save()}>{dirty ? t("保存", "Save") : t("没有改动", "No changes")}</Button>
        {dirty && <Button tone="bare" icon="undo" disabled={busy !== null} onClick={() => { setError(null); keep(key, null); }}>{t("改回去", "Undo")}</Button>}
        <Dim>{running ? (live ? t("改完能让它马上重读。", "It can read changes right away.") : t("改完要重启服务器才生效。", "Changes need a server restart.")) : null}</Dim>
      </Line>
    </>
  );
}
