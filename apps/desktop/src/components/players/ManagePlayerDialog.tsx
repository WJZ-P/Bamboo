import { useId, useState } from "react";
import styled from "styled-components";

import type { PlayerView } from "../../api/bamboo";
import { avatarOf } from "../../art/avatar";
import type { RosterControl } from "../../state/useRosters";
import { Button, ConfirmDialog, Modal } from "../ui";
import { BanDialog } from "./BanDialog";
import { DialogForm } from "./DialogForm";

const Row = styled.div`
  display: flex;
  align-items: center;
  gap: 12px;
  padding-top: 10px;
  border-top: 2px solid rgba(0, 0, 0, 0.18);

  div { flex: 1; min-width: 0; }
  p { color: ${({ theme }) => theme.color.containerTextDim}; font-size: 14px; }
  button { min-width: 118px; }
`;

/** 撤掉管理员之前问一句。管理员名单和单个玩家的管理窗口共用。 */
export function DeopDialog({ player, control, onClose }: {
  player: { id: string; name: string };
  control: RosterControl;
  onClose: () => void;
}) {
  return (
    <ConfirmDialog title={`撤销「${player.name}」的管理员？`} confirm="撤销管理员" onCancel={onClose}
      onConfirm={() => {
        onClose();
        void control.change({ list: "operators", add: false, id: player.id },
          { title: "已撤销管理员", body: player.name, avatar: player.id });
      }}>
      <p>撤销后对方不能再用管理命令，还可以照常玩。</p>
    </ConfirmDialog>
  );
}

/** 对一名在线玩家能做的管理：管理员、白名单、封禁。 */
export function ManagePlayerDialog({ player, control, onClose }: {
  player: PlayerView;
  control: RosterControl;
  onClose: () => void;
}) {
  const { rosters, error, busy, live, load, change } = control;
  const [asking, setAsking] = useState<"deop" | "ban" | null>(null);
  const heading = useId();
  const { uuid: id, name } = player;
  const back = () => setAsking(null);

  if (asking === "ban") return <BanDialog name={name} id={id} control={control} onClose={back} onDone={onClose} />;
  if (asking === "deop") return <DeopDialog player={{ id, name }} control={control} onClose={back} />;

  const operator = rosters?.operators.some(entry => entry.id === id);
  const listed = rosters?.whitelist.some(entry => entry.id === id);
  const disabled = !rosters || busy || !live;
  return (
    <Modal labelledBy={heading} onClose={onClose}>
      <DialogForm as="div">
        <header>
          <img src={avatarOf(id)} alt="" width={40} height={40} />
          <div>
            <h2 id={heading}>管理 <bdi>{name}</bdi></h2>
            <code>{id}</code>
          </div>
        </header>
        {!live && <p role="alert">服务器没有在运行，启动之后才能改。</p>}
        {error && <p role="alert">读取名单失败：{error} <Button type="button" $size="small" onClick={() => void load()}>重新读取</Button></p>}
        <Row>
          <div>
            <b>管理员</b>
            <p>{operator ? "现在是管理员。" : "管理员能用所有命令，包括停服，只给信得过的人。"}</p>
          </div>
          {operator
            ? <Button type="button" disabled={disabled} onClick={() => setAsking("deop")}>撤销管理员</Button>
            : <Button type="button" disabled={disabled} onClick={() => void change({ list: "operators", add: true, id },
                { title: "已设为管理员", body: name, avatar: id })}>设为管理员</Button>}
        </Row>
        <Row>
          <div>
            <b>白名单</b>
            <p>
              {listed ? "已经在名单里。" : "不在名单里。"}
              {rosters && !rosters.whitelistOn && "白名单现在关着，谁都能进服。"}
            </p>
          </div>
          {listed
            ? <Button type="button" disabled={disabled} onClick={() => void change({ list: "whitelist", add: false, id },
                { title: "已移出白名单", body: name, avatar: id })}>移出白名单</Button>
            : <Button type="button" disabled={disabled} onClick={() => void change({ list: "whitelist", add: true, id },
                { title: "已加进白名单", body: name, avatar: id })}>加进白名单</Button>}
        </Row>
        <Row>
          <div>
            <b>封禁</b>
            <p>断开连接，以后也进不了服。</p>
          </div>
          <Button type="button" $variant="redstone" disabled={disabled} onClick={() => setAsking("ban")}>封禁…</Button>
        </Row>
        <footer><Button type="button" onClick={onClose}>关闭</Button></footer>
      </DialogForm>
    </Modal>
  );
}
