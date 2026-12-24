import { type ReactNode, useCallback, useEffect, useRef, useState } from "react";
import { createPortal } from "react-dom";
import styled, { keyframes } from "styled-components";

import { droppedPlugin, installPlugin, onDragged, pickPlugin, type PluginDraft, uploadPlugin } from "../../api";
import { errorText, formatBytes, formatList, t } from "../../i18n";
import { plugins } from "../../state/lists";
import { server } from "../../state/server";
import { BossBar, Button, ConfirmDialog, Dialog, Dim, Facts, Field, Icon, Input, Notice, Stack } from "../../ui";
import { explain, Original } from "./trouble";

/** 拖进桌面窗口的一个，后端认号码。 / One dropped on the desktop window, known by its number. */
interface Dropped {
  name: string;
  number: number;
}

type Step =
  | { at: "sending"; file: string; part: number }
  | { at: "look"; draft: PluginDraft; file: string }
  | { at: "failed"; file: string; error: unknown };

/**
 * 装插件：选文件（桌面弹系统窗口，网页从浏览器传）或者拖进来，查完给人看一遍，点了才装。一次拖几个就一个个来。
 * 装好了那一声由外壳说。
 *
 * Choose or drop a package, look at what it is, then install. Several dropped files take turns.
 */
export function useInstall(onDone: (id: string) => void) {
  const picks = server.use((view) => view.snapshot?.host.pickFiles ?? false);
  const [step, setStep] = useState<Step | null>(null);
  const [left, setLeft] = useState<readonly (File | Dropped)[]>([]);
  const [picking, setPicking] = useState(false);
  const input = useRef<HTMLInputElement>(null);
  // 传到一半关掉的，结果回来也不理。 / Ignore the answer to an upload that was closed.
  const turn = useRef(0);

  const take = useCallback(async (files: readonly (File | Dropped)[]) => {
    const [file, ...rest] = files;
    const mine = ++turn.current;
    setLeft(rest);
    if (!file) return setStep(null);
    const dropped = "number" in file;
    setStep({ at: "sending", file: file.name, part: dropped ? 1 : 0 });
    try {
      const draft = dropped ? await droppedPlugin(file.number) : await uploadPlugin(file, (sent) => {
        if (mine === turn.current) setStep({ at: "sending", file: file.name, part: file.size ? sent / file.size : 1 });
      });
      if (mine === turn.current) setStep({ at: "look", draft, file: file.name });
    } catch (error) {
      if (mine === turn.current) setStep({ at: "failed", file: file.name, error });
    }
  }, []);

  const choose = async () => {
    if (!picks) return input.current?.click();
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
  const more = left.length > 0 && <Dim>{t(`后面还有 ${left.length} 个`, `${left.length} more to go`)}</Dim>;

  return {
    choose,
    picking,
    parts: (
      <>
        {picks ? <WindowDrop busy={step !== null} onDrop={(files) => void take(files)} /> : (
          <>
            <input
              ref={input}
              type="file"
              accept=".zip"
              multiple
              hidden
              onChange={(event) => {
                const files = [...(event.target.files ?? [])];
                event.target.value = "";
                if (files.length) void take(files);
              }}
            />
            <DropZone busy={step !== null} onDrop={(files) => void take(files)} />
          </>
        )}
        {step?.at === "sending" && (
          <Dialog title={t("正在传", "Uploading")} note={step.file} onClose={() => void take([])} actions={<Button onClick={() => void take([])}>{t("取消", "Cancel")}</Button>}>
            <BossBar
              title={step.part < 1 ? t("传到服务器", "To the server") : t("正在看里面有什么", "Checking what is in it")}
              value={step.part < 1 ? step.part : null}
            />
          </Dialog>
        )}
        {step?.at === "failed" && (
          <Dialog
            title={t("这个文件装不了", "This file cannot be installed")}
            icon={<Icon name="warning" />}
            note={step.file || undefined}
            onClose={next}
            actions={<>
              <Button onClick={next}>{t("关掉", "Close")}</Button>
              <Button tone="bamboo" onClick={other}>{t("换一个文件", "Choose another")}</Button>
            </>}
          >
            <p>{errorText(step.error)}</p>
            {more}
          </Dialog>
        )}
        {step?.at === "look" && <Look key={step.draft.token} draft={step.draft} file={step.file} more={more} onClose={next} onDone={onDone} onOther={other} />}
      </>
    ),
  };
}

function Look({ draft, file, more, onClose, onDone, onOther }: { draft: PluginDraft; file: string; more: ReactNode; onClose: () => void; onDone: (id: string) => void; onOther: () => void }) {
  const panel = server.use((view) => view.snapshot?.host.kind === "panel");
  const running = server.use((view) => view.snapshot?.state === "running");
  const all = plugins.use((answer) => answer.value?.plugins);
  const [key, setKey] = useState("");
  const name = draft.name || draft.id || file;
  const told = draft.problem !== null || draft.facts ? explain(draft.problem, draft.facts, all ?? []) : null;
  if (!draft.installable) {
    return (
      <Dialog
        title={name ? t(`「${name}」装不了`, `${name} cannot be installed`) : t("这个包装不了", "This package cannot be installed")}
        icon={<Icon name="warning" />}
        note={file && file !== name ? file : undefined}
        onClose={onClose}
        actions={<>
          <Button onClick={onClose}>{t("关掉", "Close")}</Button>
          <Button tone="bamboo" onClick={onOther}>{t("换一个文件", "Choose another")}</Button>
        </>}
      >
        <p>{told?.why}</p>
        {told?.fix && <Dim>{told.fix}</Dim>}
        {draft.detail && <Original text={draft.detail} />}
        {more}
      </Dialog>
    );
  }
  const install = async () => {
    const view = await installPlugin(draft.token, panel ? key : undefined);
    // 桌面版的系统框里没点头：当没按过，窗口留着。 / Declined in the system dialog: stay here.
    if (!view) throw new Error(t("没有装。想装的话再点一次，在弹出来的框里答应。", "Nothing was installed. To go ahead, press again and agree in the system dialog."));
    plugins.put(view);
    onDone(draft.id);
  };
  const { replaces } = draft;
  return (
    <ConfirmDialog
      width={560}
      title={replaces ? t(`把「${name}」换成 ${draft.version}？`, `Replace ${name} with ${draft.version}?`) : t(`装「${name}」？`, `Install ${name}?`)}
      icon={<Icon name="plugin" />}
      confirm={replaces ? t("换上", "Replace") : t("装上", "Install")}
      blocked={panel && !key}
      onConfirm={install}
      onClose={onClose}
    >
      <Stack>
        {draft.description && <p>{draft.description}</p>}
        <Facts items={[
          [t("版本", "Version"), replaces ? t(`${draft.version}（现在是 ${replaces}）`, `${draft.version} (now ${replaces})`) : draft.version],
          draft.authors.length > 0 && [t("作者", "By"), formatList(draft.authors)],
          [t("大小", "Size"), formatBytes(draft.bytes)],
        ]} />
        {draft.downgrade && <Notice tone="wait" icon="warning">{t(`这是更旧的版本，可能读不懂 ${replaces} 写过的配置和数据。先备一份再换。`, `This version is older and may not understand settings and data written by ${replaces}. Keep a copy first.`)}</Notice>}
        {told && <Notice tone="wait" icon="warning">{told.why}<br /><Dim>{t("可以先装上，前置插件接着装。", "You can install it now and that one next.")}</Dim></Notice>}
        <Notice icon="shield">{t(draft.trust)}</Notice>
        {panel && (
          <Field label={t("再输一次管理令牌", "The admin token once more")} note={t("插件能动这台机器上的一切，所以要确认是你本人。", "A plugin can do anything on this machine, so make sure it is you.")}>
            <Input type="password" mono value={key} onChange={setKey} autoComplete="off" />
          </Field>
        )}
        <Dim>{running ? t("现在在跑的不动，重启以后才用上。", "Nothing changes until the restart.") : t("下次开服时用上。", "It loads at the next start.")}{replaces && t("旧的那份在 .trash 里留 30 天。", " The old one stays in .trash for 30 days.")}</Dim>
        {more}
      </Stack>
    </ConfirmDialog>
  );
}

const arrive = keyframes`
  from { opacity: 0; }
`;

const Zone = styled.div`
  position: fixed;
  inset: 0;
  z-index: 38;
  display: grid;
  place-content: center;
  justify-items: center;
  gap: 18px;
  background: rgb(8 14 8 / 0.78);
  color: #ffffff;
  font-size: var(--big);
  text-shadow: 2px 2px 0 #000000;
  pointer-events: none;
  animation: ${arrive} 120ms;

  &::before {
    content: "";
    position: absolute;
    inset: 16px;
    border: 4px dashed #80ff20;
  }
`;

/** 桌面窗口里网页拿不到拖进来的文件，由后端说。 / In the desktop window the backend tells of drops. */
function WindowDrop({ busy, onDrop }: { busy: boolean; onDrop: (files: Dropped[]) => void }) {
  const [over, setOver] = useState(false);
  const act = useRef(onDrop);
  act.current = onDrop;
  useEffect(() => {
    const listening = onDragged(({ over, files }) => {
      setOver(over);
      if (!busy && files.length) act.current(files.map(([number, name]) => ({ number, name })));
    });
    return () => void listening.then((stop) => stop());
  }, [busy]);
  return over && !busy ? <Here /> : null;
}

/** 整页都能接文件，拖到哪松手都行。 / The whole page takes the drop. */
function DropZone({ busy, onDrop }: { busy: boolean; onDrop: (files: File[]) => void }) {
  const [over, setOver] = useState(false);
  const act = useRef(onDrop);
  act.current = onDrop;
  useEffect(() => {
    // 经过每个子元素都会进进出出，数着才知道是不是真的走了。 / Enter and leave fire for every child.
    let depth = 0;
    const files = (event: DragEvent) => event.dataTransfer?.types.includes("Files") ?? false;
    const enter = (event: DragEvent) => {
      if (!files(event)) return;
      event.preventDefault();
      depth += 1;
      setOver(true);
    };
    const move = (event: DragEvent) => {
      if (!files(event)) return;
      // 不拦的话浏览器会直接打开那个文件。 / Otherwise the browser would open the file itself.
      event.preventDefault();
      event.dataTransfer!.dropEffect = busy ? "none" : "copy";
    };
    const leave = (event: DragEvent) => {
      if (files(event) && (depth = Math.max(0, depth - 1)) === 0) setOver(false);
    };
    const drop = (event: DragEvent) => {
      if (!files(event)) return;
      event.preventDefault();
      depth = 0;
      setOver(false);
      if (!busy && event.dataTransfer!.files.length) act.current([...event.dataTransfer!.files]);
    };
    window.addEventListener("dragenter", enter);
    window.addEventListener("dragover", move);
    window.addEventListener("dragleave", leave);
    window.addEventListener("drop", drop);
    return () => {
      window.removeEventListener("dragenter", enter);
      window.removeEventListener("dragover", move);
      window.removeEventListener("dragleave", leave);
      window.removeEventListener("drop", drop);
    };
  }, [busy]);
  return over && !busy ? <Here /> : null;
}

const Here = () => createPortal(
  <Zone aria-hidden>
    <Icon name="plugin" dots={4} />
    {t("松手就装", "Drop to install")}
  </Zone>,
  document.body,
);
