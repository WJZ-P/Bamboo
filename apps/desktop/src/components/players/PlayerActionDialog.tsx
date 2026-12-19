import { type FormEvent, useEffect, useId, useLayoutEffect, useRef, useState } from "react";
import styled from "styled-components";

import { getSnapshot } from "../../api/bamboo";
import { avatarOf } from "../../art/avatar";
import { MAX_PLAYER_TEXT, playerCommand, playerTargetError, playerTextError, type PlayerAction } from "../../lib/playerActions";
import { useServer } from "../../state/ServerContext";
import { toastStore } from "../../state/toastStore";
import { Button, Modal, TextArea } from "../ui";

const Form = styled.form`
  display: grid;
  grid-template-columns: minmax(0, 1fr);
  gap: 12px;
  min-height: 0;
  overflow-y: auto;
  overflow-wrap: anywhere;
  line-height: 1.5;

  header, footer, label { display: flex; gap: 10px; align-items: center; }
  h2 { display: flex; flex-wrap: wrap; column-gap: 10px; font-size: 22px; }
  bdi { color: #214b1c; }
  code { display: block; font-family: inherit; font-size: 14px; user-select: text; }
  @media (max-width: 460px) { code { font-size: 12px; } }
  label { justify-content: space-between; margin-bottom: 4px; }
  textarea { display: block; min-height: 80px; }
  footer { justify-content: flex-end; flex-wrap: wrap; }
  [role="alert"] { color: #8a170d; }
`;

interface Props {
  action: PlayerAction;
  onClose: () => void;
}

export function PlayerActionDialog({ action, onClose }: Props) {
  const { snapshot, phase, runCommand } = useServer();
  const { player, kind } = action;
  const kicking = kind === "kick";
  const label = kicking ? "踢出原因（可选）" : "消息内容";
  const [input, setInput] = useState("");
  const [busy, setBusy] = useState(false);
  const [failure, setFailure] = useState("");
  const [invalidated, setInvalidated] = useState("");
  const pending = useRef(false);
  const stale = useRef(false);
  const editor = useRef<HTMLTextAreaElement>(null);
  const id = useId();

  const targetError = phase === "running"
    ? playerTargetError(action, snapshot)
    : "服务器状态已变化，请重新选择玩家。";
  const inputError = playerTextError(kind, input);
  const problem = invalidated || targetError || failure || (input && inputError);
  const disabled = busy || !!invalidated || !!targetError;

  // Once the player leaves, a later reconnect must not re-arm an old confirmation.
  useLayoutEffect(() => {
    if (targetError) {
      stale.current = true;
      setInvalidated(targetError);
    }
  }, [targetError]);

  useEffect(() => {
    const frame = requestAnimationFrame(() => editor.current?.focus());
    return () => cancelAnimationFrame(frame);
  }, []);

  const submit = async (event: FormEvent) => {
    event.preventDefault();
    if (disabled || inputError || pending.current) return;
    pending.current = true;
    setBusy(true);
    setFailure("");
    try {
      // Another panel can stop the server or kick a player while this dialog is open.
      const latest = await getSnapshot();
      if (stale.current || !editor.current?.isConnected) return;
      const result = playerCommand(action, latest, input);
      if (result.error !== undefined) {
        setInvalidated(result.error);
        return;
      }
      if (!await runCommand(result.command)) {
        setFailure("命令提交失败，请检查服务器状态后重试。");
        return;
      }
      toastStore.push({
        kind: "success",
        title: kicking ? "踢出指令已提交" : "私信指令已提交",
        body: player.name,
        avatar: player.uuid,
      });
      onClose();
    } catch {
      setFailure("核对在线名单失败，本次没有提交命令。请稍后重试。");
    } finally {
      pending.current = false;
      setBusy(false);
    }
  };

  return (
    <Modal labelledBy={id} onClose={() => { if (!pending.current) onClose(); }}>
      <Form onSubmit={submit}>
        <header>
          <img src={avatarOf(player.uuid)} alt="" width={40} height={40} />
          <div>
            <h2 id={id}>{kicking ? "踢出玩家" : "发送私信"} <bdi>{player.name}</bdi></h2>
            <code>{player.uuid}</code>
          </div>
        </header>
        <p id={`${id}-hint`}>
          {kicking
            ? "确认后会断开这名玩家的连接。留空使用默认原因。"
            : "仅向这名玩家发消息。对方关闭聊天时可能看不到。"}
          控制台日志会记录原文。
        </p>
        <div>
          <label htmlFor={`${id}-text`}>
            {label}
            <span aria-hidden>{Array.from(input).length} / {MAX_PLAYER_TEXT}</span>
          </label>
          <TextArea
            id={`${id}-text`}
            ref={editor}
            aria-label={label}
            rows={2}
            value={input}
            readOnly={disabled}
            aria-describedby={problem ? `${id}-hint ${id}-problem` : `${id}-hint`}
            aria-invalid={!!input && !!inputError}
            placeholder={kicking ? "例如：服务器维护" : "输入单行消息，按回车发送"}
            onChange={event => {
              setInput(event.target.value);
              setFailure("");
            }}
            onKeyDown={event => {
              if (event.key !== "Enter" || event.nativeEvent.isComposing) return;
              event.preventDefault();
              // A kick requires explicit activation of the confirmation button.
              if (!kicking) event.currentTarget.form?.requestSubmit();
            }}
          />
        </div>
        {problem && <p id={`${id}-problem`} role="alert">{problem}</p>}
        <footer>
          <Button type="button" disabled={busy} onClick={onClose}>取消</Button>
          <Button type="submit" $variant={kicking ? "redstone" : "bamboo"} disabled={disabled || !!inputError}>
            {busy ? "提交中…" : kicking ? "确认踢出" : "发送私信"}
          </Button>
        </footer>
      </Form>
    </Modal>
  );
}
