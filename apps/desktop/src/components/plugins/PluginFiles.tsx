import { useCallback, useEffect, useId, useState } from "react";
import styled from "styled-components";

import { type PluginFile, pluginFiles, type PluginView, readPluginFile, reloadPlugin, writePluginFile } from "../../api";
import { Glyph, Item } from "../../art/Pix";
import { formatSize } from "../../lib/format";
import { nameOf } from "../../lib/plugins";
import { keepDraft, pluginDrafts } from "../../state/pluginDrafts";
import { useServer } from "../../state/ServerContext";
import { errorText, toastStore } from "../../state/toastStore";
import { useRestart } from "../server/PowerControls";
import { Button, DialogHeader, Modal, Segmented, Select, StateMessage, TextArea } from "../ui";

const Desk = styled.div`
  display: grid;
  grid-template-columns: minmax(0, 1fr);
  gap: 12px;
  min-height: 0;
  overflow-y: auto;
  overflow-wrap: anywhere;
  line-height: 1.5;
  /* 弹窗是浅色的，部件里的浅字换成深的。 */
  h3, h3 + p { color: inherit; text-shadow: none; }
  small { font-size: 14px; }
  [role="alert"] { color: #8a170d; }
`;

const Paper = styled(TextArea)`
  height: min(46dvh, 420px);
  tab-size: 2;
  white-space: pre;
  overflow-wrap: normal;
`;

const Actions = styled.div`
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  gap: 8px var(--gap);
  & > p { flex: 1 1 200px; }
`;

/** 插件自己文件夹里的东西：能改的打开改，别的只列出来。 / Its folder: text to edit, the rest listed. */
export function PluginFiles({ plugin, onClose }: { plugin: PluginView; onClose: () => void }) {
  const heading = useId();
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
  const texts = files?.filter(({ editable }) => editable) ?? [];
  const others = files?.filter(({ editable }) => !editable) ?? [];
  const file = texts.find(({ name }) => name === chosen) ?? texts[0];
  const options = texts.map(({ name }) => ({ value: name, label: name }));
  return (
    <Modal labelledBy={heading} width={820} onClose={onClose}>
      <DialogHeader id={heading} icon={<Item name="plugin" />} title={`${nameOf(plugin)} 的配置`} note={file?.name} onClose={onClose} />
      <Desk>
        {error !== null ? (
          <StateMessage icon="warning" title="读不出它的文件" hint={errorText(error)}>
            <Button type="button" onClick={() => void read()}>再读一次</Button>
          </StateMessage>
        ) : !files ? <p role="status">正在读…</p> : !file && (
          <StateMessage icon="scroll" title="它没有能改的配置"
            hint={plugin.state === "enabled" ? "这个插件没什么要调的。" : "有的插件头一次跑起来才会写一份出来。"} />
        )}
        {file && options.length > 1 && (options.length <= 3
          ? <div><Segmented value={file.name} options={options} label="哪个文件" onChange={setChosen} /></div>
          : <Select value={file.name} options={options} label="哪个文件" onChange={setChosen} />)}
        {file && <Editor key={`${id}/${file.name}`} plugin={plugin} file={file} />}
        {others.length > 0 && (
          <small>
            别的文件，这里改不了：{others.slice(0, 8).map(({ name, bytes }) => `${name}（${formatSize(bytes)}）`).join("、")}
            {others.length > 8 && ` 等 ${others.length} 个`}
          </small>
        )}
      </Desk>
    </Modal>
  );
}

function Editor({ plugin, file }: { plugin: PluginView; file: PluginFile }) {
  const key = `${plugin.id}/${file.name}`;
  const kept = pluginDrafts.use((all) => all[key]);
  const running = useServer().phase === "running";
  const restart = useRestart();
  const [onDisk, setOnDisk] = useState<{ text: string; hash: string } | null>(kept ? { text: kept.read, hash: kept.hash } : null);
  const [failed, setFailed] = useState<unknown>(null);
  const [error, setError] = useState("");
  const [busy, setBusy] = useState<"save" | "reload" | null>(null);
  const [saved, setSaved] = useState(false);
  const [reply, setReply] = useState("");
  const read = useCallback(async () => {
    setFailed(null);
    setError("");
    try {
      setOnDisk(await readPluginFile(plugin.id, file.name));
    } catch (reason) {
      setFailed(reason);
    }
  }, [plugin.id, file.name]);
  useEffect(() => {
    if (!pluginDrafts.get()[key]) void read();
  }, [key, read]);

  if (failed !== null) {
    return (
      <StateMessage icon="warning" title="打不开这个文件" hint={errorText(failed)}>
        <Button type="button" onClick={() => void read()}>再读一次</Button>
      </StateMessage>
    );
  }
  if (!onDisk) return <p role="status">正在读…</p>;
  const text = kept?.text ?? onDisk.text;
  const dirty = kept !== undefined;
  // 重读只有在跑、而且有这个命令的插件才行。 / Only a running plugin that offers it can read again.
  const live = running && plugin.canReload && plugin.pending !== "remove";
  const change = (next: string) => {
    setSaved(false);
    setReply("");
    keepDraft(key, next === onDisk.text ? null : { text: next, read: onDisk.text, hash: onDisk.hash });
  };
  const save = async () => {
    if (!dirty || busy) return;
    setBusy("save");
    setError("");
    try {
      const { hash } = await writePluginFile(plugin.id, file.name, text, onDisk.hash);
      setOnDisk({ text, hash });
      // 存的时候又打了几个字，那几个字还算没存。 / Keep what was typed while it was saving.
      const now = pluginDrafts.get()[key];
      keepDraft(key, now && now.text !== text ? { text: now.text, read: text, hash } : null);
      setSaved(true);
    } catch (reason) {
      setError(errorText(reason));
    }
    setBusy(null);
  };
  const reload = async () => {
    setBusy("reload");
    setError("");
    try {
      const { ok, output } = await reloadPlugin(plugin.id);
      if (!ok) throw new Error(output.join("\n") || "它没说为什么。");
      setSaved(false);
      // 新配置写得不对时，插件多半只是回一句哪里错，命令仍算做成了。
      // A plugin that turns the new config down often just says so and the command still succeeds.
      const said = output.join("\n");
      setReply(said);
      if (!said) toastStore.push({ kind: "success", title: "用上新配置了", body: nameOf(plugin), icon: "plugin" });
    } catch (reason) {
      setError(`存好了，但它没能重读：${errorText(reason)}`);
    }
    setBusy(null);
  };
  return (
    <>
      <Paper value={text} spellCheck={false} autoCapitalize="off" aria-label={file.name} aria-invalid={error !== "" && dirty}
        onChange={(event) => change(event.target.value)}
        onKeyDown={(event) => {
          if ((event.ctrlKey || event.metaKey) && event.key.toLowerCase() === "s") {
            event.preventDefault();
            void save();
          }
        }} />
      {!file.checked && <small>这种文件存的时候不检查写没写错。写错了插件会读不出来，改完看看它还好不好。</small>}
      {error && <p role="alert">{error}</p>}
      <Actions>
        <p role="status">
          {dirty ? "改动还没存。"
            : reply ? `重读过了，它说：${reply}`
            : saved ? (live ? "存好了，插件还没重读。" : running ? "存好了，重启服务器以后生效。" : "存好了，下次开服时用上。")
            : live ? "改完能让插件马上重读，不用重启。" : running ? "改完要重启服务器才生效。" : "改完下次开服时用上。"}
        </p>
        {saved && !dirty && (live
          ? <Button type="button" $variant="bamboo" disabled={busy !== null} onClick={() => void reload()}><Glyph name="restart" />{busy === "reload" ? "正在重读…" : "让它现在重读"}</Button>
          : running && <Button type="button" onClick={restart.request}><Glyph name="restart" />重启服务器</Button>)}
        {dirty && <Button type="button" disabled={busy !== null} onClick={() => {
          keepDraft(key, null);
          // 没存成多半是别处改过，重新读一次盘上的。 / It may have changed elsewhere, so read it again.
          if (error) void read();
        }}><Glyph name="undo" />{error ? "扔掉改动，重新打开" : "改回去"}</Button>}
        {(dirty || !saved) && <Button type="button" $variant="bamboo" disabled={!dirty || busy !== null} title="Ctrl / ⌘ + S" onClick={() => void save()}>
          <Glyph name="save" />{busy === "save" ? "正在存…" : "保存"}
        </Button>}
      </Actions>
      {restart.dialog}
    </>
  );
}
