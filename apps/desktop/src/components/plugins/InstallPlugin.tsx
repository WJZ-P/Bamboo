import { type ReactNode, useCallback, useEffect, useId, useRef, useState } from "react";
import { createPortal } from "react-dom";
import styled from "styled-components";

import {
  droppedPlugin, installPlugin, onDragged, pickPlugin, type PluginDraft, type PluginsView, type PluginView, uploadPlugin,
} from "../../api";
import { Item } from "../../art/Pix";
import { formatSize } from "../../lib/format";
import { explain } from "../../lib/pluginTrouble";
import { useServer } from "../../state/ServerContext";
import { errorText } from "../../state/toastStore";
import { appear, textShadow, wellSurface } from "../../theme/mixins";
import { Button, DialogHeader, Modal, TextInput } from "../ui";
import { Bar } from "../world/BackupList";

/** 一个要装的文件，和怎么把它交给后端看。 */
interface Package {
  name: string;
  look: (progress: (part: number) => void) => Promise<PluginDraft>;
}

type Step =
  | { at: "sending"; file: string; part: number | null }
  | { at: "look"; draft: PluginDraft; file: string }
  | { at: "failed"; file: string; error: unknown };

const upload = (file: File): Package => ({
  name: file.name,
  look: (progress) => uploadPlugin(file, (sent) => progress(file.size ? sent / file.size : 1)),
});

/**
 * 装插件：选文件（桌面弹系统窗口，网页从浏览器传），或者拖进来。后端查完给人看一遍，点了才装。一次来几个就
 * 一个个问。
 *
 * Choose or drop a package, look at what it is, then install. Several files take turns.
 */
export function useInstall(plugins: readonly PluginView[], onDone: (view: PluginsView, draft: PluginDraft) => void) {
  const { snapshot } = useServer();
  const native = snapshot?.host.pickFiles ?? false;
  const [step, setStep] = useState<Step | null>(null);
  const [left, setLeft] = useState<readonly Package[]>([]);
  const [picking, setPicking] = useState(false);
  const input = useRef<HTMLInputElement>(null);
  /** 传到一半关掉的，结果回来也不理。 / Ignore the answer to an upload that was closed. */
  const turn = useRef(0);
  useEffect(() => () => void (turn.current += 1), []);

  const take = useCallback(async ([next, ...rest]: readonly Package[]) => {
    const mine = ++turn.current;
    setLeft(rest);
    if (!next) return setStep(null);
    const { name: file, look } = next;
    setStep({ at: "sending", file, part: null });
    try {
      const draft = await look((part) => mine === turn.current && setStep({ at: "sending", file, part }));
      if (mine === turn.current) setStep({ at: "look", draft, file });
    } catch (error) {
      if (mine === turn.current) setStep({ at: "failed", file, error });
    }
  }, []);

  const choose = async () => {
    if (!native) return input.current?.click();
    setPicking(true);
    try {
      const draft = await pickPlugin();
      if (draft) setStep({ at: "look", draft, file: "" });
    } catch (error) {
      setStep({ at: "failed", file: "", error });
    }
    setPicking(false);
  };
  const next = () => void take(left);
  const other = () => {
    next();
    if (!left.length) void choose();
  };
  const more = left.length > 0 && <p>后面还有 {left.length} 个，看完这个接着来。</p>;

  return {
    choose: () => void choose(),
    picking,
    parts: (
      <>
        {!native && (
          <input ref={input} type="file" accept=".zip" multiple hidden onChange={(event) => {
            const files = [...(event.target.files ?? [])];
            event.target.value = "";
            if (files.length) void take(files.map(upload));
          }} />
        )}
        <DropZone native={native} busy={step !== null || picking} onDrop={(files) => void take(files)} />
        {step?.at === "sending" && <Sending file={step.file} part={step.part} onClose={() => void take([])} />}
        {step?.at === "failed" && (
          <Refused title="这个文件装不了" file={step.file} onClose={next} onOther={other}>
            <p>{errorText(step.error)}</p>
            {more}
          </Refused>
        )}
        {step?.at === "look" && (step.draft.installable
          ? <Look key={step.draft.token} draft={step.draft} plugins={plugins} more={more} onClose={next}
              onDone={(view) => { onDone(view, step.draft); next(); }} />
          : <CannotInstall draft={step.draft} file={step.file} plugins={plugins} more={more} onClose={next} onOther={other} />)}
      </>
    ),
  };
}

const Sheet = styled.div`
  display: grid;
  grid-template-columns: minmax(0, 1fr);
  gap: 12px;
  min-height: 0;
  overflow-y: auto;
  overflow-wrap: anywhere;
  line-height: 1.5;
  footer { display: flex; flex-wrap: wrap; justify-content: flex-end; gap: var(--gap); }
  label { display: grid; gap: 4px; }
  [role="alert"] { color: #8a170d; }
`;

/** 浅色弹窗里往下凹的深色一块，放「它是什么」。 */
export const Facts = styled.dl`
  ${wellSurface}
  display: grid;
  grid-template-columns: max-content minmax(0, 1fr);
  gap: 4px var(--inset);
  margin: 0;
  padding: 12px;
  background: ${({ theme }) => theme.color.screenSolid};
  color: ${({ theme }) => theme.color.text};
  dt { color: ${({ theme }) => theme.color.textFaint}; }
  dd { margin: 0; user-select: text; }
`;

export const Warning = styled.p`
  padding: 8px 12px;
  border: 2px solid ${({ theme }) => theme.color.goldDeep};
  background: ${({ theme }) => theme.color.screenSolid};
  color: ${({ theme }) => theme.color.text};
`;

export const Original = styled.pre`
  ${wellSurface}
  max-height: 160px;
  margin: 0;
  padding: 8px 12px;
  overflow: auto;
  background: ${({ theme }) => theme.color.screenSolid};
  color: ${({ theme }) => theme.color.text};
  font: inherit;
  font-size: 14px;
  line-height: 20px;
  overflow-wrap: anywhere;
  white-space: pre-wrap;
  user-select: text;
`;

function Sending({ file, part, onClose }: { file: string; part: number | null; onClose: () => void }) {
  const id = useId();
  const sending = part !== null && part < 1;
  return (
    <Modal labelledBy={id} onClose={onClose}>
      <Sheet>
        <h2 id={id}>{sending ? "正在传到服务器" : "正在看里面有什么"}</h2>
        <p role="status">{file}{sending && ` · ${Math.round(part * 100)}%`}</p>
        <Bar aria-hidden><i style={{ transform: `scaleX(${part ?? 1})` }} /></Bar>
        <footer><Button type="button" onClick={onClose}>取消</Button></footer>
      </Sheet>
    </Modal>
  );
}

function Refused({ title, file, children, onClose, onOther }: {
  title: string;
  file: string;
  children: ReactNode;
  onClose: () => void;
  onOther: () => void;
}) {
  const id = useId();
  return (
    <Modal labelledBy={id} onClose={onClose}>
      <DialogHeader id={id} icon={<Item name="warning" />} title={title} note={file || undefined} onClose={onClose} />
      <Sheet>
        {children}
        <footer><Button type="button" $variant="bamboo" onClick={onOther}>换一个文件</Button></footer>
      </Sheet>
    </Modal>
  );
}

function CannotInstall({ draft, file, plugins, more, onClose, onOther }: {
  draft: PluginDraft;
  file: string;
  plugins: readonly PluginView[];
  more: ReactNode;
  onClose: () => void;
  onOther: () => void;
}) {
  const name = draft.name || draft.id;
  const { why, fix } = explain(draft.problem, draft.facts, plugins);
  return (
    <Refused title={name ? `「${name}」装不了` : "这个文件装不了"} file={file} onClose={onClose} onOther={onOther}>
      <p>{why}{fix}</p>
      {draft.detail && <Original aria-label="给作者看的原文" tabIndex={0}>{draft.detail}</Original>}
      {more}
    </Refused>
  );
}

function Look({ draft, plugins, more, onClose, onDone }: {
  draft: PluginDraft;
  plugins: readonly PluginView[];
  more: ReactNode;
  onClose: () => void;
  onDone: (view: PluginsView) => void;
}) {
  const id = useId();
  const { snapshot, phase } = useServer();
  // 网页面板要再输一次令牌；桌面窗口由系统弹框确认。 / The panel asks for its token once more.
  const guarded = snapshot?.host.kind === "panel";
  const [key, setKey] = useState("");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const { replaces, downgrade } = draft;
  const name = draft.name || draft.id;
  const install = async () => {
    if (busy || (guarded && !key)) return;
    setBusy(true);
    setError("");
    try {
      const view = await installPlugin(draft.token, guarded ? key : undefined);
      if (view) return onDone(view);
      setError("没有装。想装的话再点一次，在弹出来的框里答应。");
    } catch (reason) {
      setError(errorText(reason));
    }
    setBusy(false);
  };
  return (
    <Modal labelledBy={id} onClose={() => { if (!busy) onClose(); }}>
      <DialogHeader id={id} icon={<Item name="plugin" />} title={replaces ? `把「${name}」换成 ${draft.version}？` : `装「${name}」？`} busy={busy} onClose={onClose} />
      <Sheet as="form" onSubmit={(event) => { event.preventDefault(); void install(); }}>
        {draft.description && <p>{draft.description}</p>}
        <Facts>
          <dt>版本</dt><dd>{draft.version}{replaces && `（现在装着 ${replaces}）`}</dd>
          {draft.authors.length > 0 && <><dt>作者</dt><dd>{draft.authors.join("、")}</dd></>}
          <dt>大小</dt><dd>{formatSize(draft.bytes)}</dd>
        </Facts>
        {downgrade && <Warning>这是更旧的版本，可能读不懂 {replaces} 写过的配置和数据。先备一份再换。</Warning>}
        {(draft.problem || draft.missing.length > 0) && (
          <Warning>{explain(draft.problem ?? "dependency", draft.facts, plugins).why}可以先装上它，前置插件接着装。</Warning>
        )}
        <Warning>{draft.trust.zh}</Warning>
        {guarded && (
          <label>
            再输一次管理令牌，确认是你本人
            <TextInput type="password" value={key} autoComplete="off" disabled={busy} onChange={(event) => setKey(event.target.value)} />
          </label>
        )}
        <p>{phase === "running" ? "现在在跑的不动，重启服务器以后才用上。" : "下次开服时用上。"}{replaces && "旧的那份在插件目录的 .trash 里留 30 天。"}</p>
        {error && <p role="alert">{error}</p>}
        {more}
        <footer>
          <Button type="button" disabled={busy} onClick={onClose}>不装了</Button>
          <Button type="submit" $variant="bamboo" disabled={busy || (guarded && !key)}>
            {busy ? "正在装…" : replaces ? "换上" : "装上"}
          </Button>
        </footer>
      </Sheet>
    </Modal>
  );
}

const Zone = styled.div`
  position: fixed;
  inset: 0;
  z-index: 240;
  display: grid;
  place-content: center;
  justify-items: center;
  gap: 18px;
  background: rgba(4, 5, 10, 0.72);
  color: #ffffff;
  font-size: ${({ theme }) => theme.font.title};
  ${textShadow("#000000")}
  pointer-events: none;
  ${appear}

  &::before {
    content: "";
    position: absolute;
    inset: 16px;
    border: 4px dashed #7fe04f;
  }
`;

/**
 * 整个窗口都能接文件，拖到哪松手都行。桌面窗口的拖放由后端接，这里只听它说；网页自己接。
 * The whole window takes the drop: the host reports it on the desktop, the browser on the web panel.
 */
function DropZone({ native, busy, onDrop }: { native: boolean; busy: boolean; onDrop: (files: Package[]) => void }) {
  const [over, setOver] = useState(false);
  const latest = useRef({ busy, onDrop });
  latest.current = { busy, onDrop };
  useEffect(() => {
    const drop = (files: Package[]) => {
      setOver(false);
      if (!latest.current.busy && files.length && !document.querySelector('[role="dialog"]')) latest.current.onDrop(files);
    };
    if (native) {
      const listening = onDragged(({ over: inside, files }) => {
        setOver(inside);
        if (files.length) drop(files.map(([number, name]) => ({ name, look: () => droppedPlugin(number) })));
      });
      return () => void listening.then((stop) => stop());
    }
    // 经过每个子元素都会进进出出，数着才知道是不是真的走了。 / Enter and leave fire for every child.
    let depth = 0;
    const abort = new AbortController();
    const on = (type: "dragenter" | "dragover" | "dragleave" | "drop", handler: (data: DataTransfer) => void) =>
      window.addEventListener(type, (event) => {
        if (!event.dataTransfer?.types.includes("Files")) return;
        // 不拦的话浏览器会直接打开那个文件。 / Otherwise the browser would open the file itself.
        event.preventDefault();
        handler(event.dataTransfer);
      }, { signal: abort.signal });
    on("dragenter", () => {
      depth += 1;
      setOver(true);
    });
    on("dragover", (data) => { data.dropEffect = latest.current.busy ? "none" : "copy"; });
    on("dragleave", () => {
      depth = Math.max(0, depth - 1);
      if (!depth) setOver(false);
    });
    on("drop", (data) => {
      depth = 0;
      drop([...data.files].map(upload));
    });
    return () => abort.abort();
  }, [native]);
  if (!over || busy) return null;
  return createPortal(<Zone aria-hidden><Item name="plugin" scale={4} />松手就看看能不能装</Zone>, document.body);
}
