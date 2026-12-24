import { type FormEvent, useEffect, useId, useRef, useState } from "react";

import { MAX_PLAYER_TEXT } from "../../lib/playerActions";
import type { RosterControl } from "../../state/useRosters";
import { Button, HoldButton, Modal, Segmented, TextArea } from "../ui";
import { DialogForm, Name } from "./DialogForm";

const DAY = 86_400_000;
const TERMS = [
  { value: "0", label: "永久" }, { value: "1", label: "1 天" }, { value: "7", label: "7 天" }, { value: "30", label: "30 天" },
];

/** 封禁前确认并填原因。`id` 是在线玩家的 UUID，只知道名字时不给。 */
export function BanDialog({ name, id, control, onClose, onDone }: {
  name: string;
  id?: string;
  control: RosterControl;
  onClose: () => void;
  onDone: () => void;
}) {
  const { busy, live, change } = control;
  const [reason, setReason] = useState("");
  const [days, setDays] = useState("0");
  const editor = useRef<HTMLTextAreaElement>(null);
  const heading = useId();
  const problem = !live
    ? "服务器没有在运行，启动之后才能封禁。"
    : Array.from(reason).length > MAX_PLAYER_TEXT ? `原因最多 ${MAX_PLAYER_TEXT} 个字。` : "";

  useEffect(() => {
    const frame = requestAnimationFrame(() => editor.current?.focus());
    return () => cancelAnimationFrame(frame);
  }, []);

  const submit = async () => {
    if (problem || busy) return;
    const target = id ? { id } : { name };
    const text = reason.trim();
    const done = await change(
      { list: "bans", add: true, ...target, ...(text && { reason: text }), ...(days !== "0" && { untilMs: Date.now() + Number(days) * DAY }) },
      { title: "已封禁", body: name, avatar: id },
    );
    if (done) onDone();
  };

  return (
    <Modal labelledBy={heading} onClose={() => { if (!busy) onClose(); }}>
      <DialogForm onSubmit={(event: FormEvent) => event.preventDefault()}>
        <h2 id={heading}>封禁 <Name>{name}</Name></h2>
        <p>封禁后进不了服，在线的话马上断开。之后可以在「封禁」名单里解除。</p>
        <div>
          <label htmlFor={`${heading}-reason`}>
            原因（可选，对方看得到）
            <span aria-hidden>{Array.from(reason).length} / {MAX_PLAYER_TEXT}</span>
          </label>
          <TextArea id={`${heading}-reason`} ref={editor} rows={2} value={reason} readOnly={busy}
            placeholder="例如：破坏别人的房子" aria-label="封禁原因（可选）"
            onChange={event => setReason(event.target.value.replace(/[\r\n]+/g, " "))}
            onKeyDown={event => {
              // 封禁只认按钮，回车不提交。
              if (event.key === "Enter" && !event.nativeEvent.isComposing) event.preventDefault();
            }} />
        </div>
        <Segmented value={days} options={TERMS} label="封多久" disabled={busy} onChange={setDays} />
        {problem && <p role="alert">{problem}</p>}
        <footer>
          <Button type="button" disabled={busy} onClick={onClose}>取消</Button>
          <HoldButton $variant="redstone" disabled={busy || !!problem} onDone={() => void submit()}>
            {busy ? "正在封禁…" : "按住封禁"}
          </HoldButton>
        </footer>
      </DialogForm>
    </Modal>
  );
}
