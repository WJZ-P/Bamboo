import { useState } from "react";
import styled from "styled-components";

import type { BanDetail } from "../../api/bamboo";
import { formatWhen } from "../../lib/format";
import type { RosterControl } from "../../state/useRosters";
import { Button, ConfirmDialog } from "../ui";
import { BanDialog } from "./BanDialog";

const Row = styled.div`
  display: flex;
  align-items: center;
  gap: 12px;
  padding-top: 10px;
  border-top: 2px solid rgba(0, 0, 0, 0.18);

  div { flex: 1; min-width: 0; line-height: 1.5; }
  p { color: ${({ theme }) => theme.color.containerTextDim}; font-size: 14px; }
  button { min-width: 118px; }
`;

export const banText = ({ reason, expiresAtMs }: Partial<BanDetail>) =>
  `${reason ? `原因：${reason}` : "没有写原因"} · ${expiresAtMs ? `到 ${formatWhen(expiresAtMs)}` : "永久"}`;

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

/** 一个人的管理员、白名单、封禁。在不在线都能改。 */
export function ManagePlayer({ player: { uuid: id, name }, control }: {
  player: { uuid: string; name: string };
  control: RosterControl;
}) {
  const { rosters, error, busy, live, load, change } = control;
  const [asking, setAsking] = useState<"deop" | "ban" | null>(null);
  const back = () => setAsking(null);
  const operator = rosters?.operators.some(entry => entry.id === id);
  const listed = rosters?.whitelist.some(entry => entry.id === id);
  const ban = rosters?.bans.find(entry => entry.id === id);
  const disabled = !rosters || busy || !live;
  const who = { body: name, avatar: id };
  return (
    <>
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
              { title: "已设为管理员", ...who })}>设为管理员</Button>}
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
              { title: "已移出白名单", ...who })}>移出白名单</Button>
          : <Button type="button" disabled={disabled} onClick={() => void change({ list: "whitelist", add: true, id },
              { title: "已加进白名单", ...who })}>加进白名单</Button>}
      </Row>
      <Row>
        <div>
          <b>封禁</b>
          <p>{ban ? `现在封着。${banText(ban)}` : "断开连接，以后也进不了服。"}</p>
        </div>
        {ban
          ? <Button type="button" disabled={disabled} onClick={() => void change({ list: "bans", add: false, id },
              { title: "已解除封禁", ...who })}>解除封禁</Button>
          : <Button type="button" $variant="redstone" disabled={disabled} onClick={() => setAsking("ban")}>封禁…</Button>}
      </Row>
      {asking === "ban" && <BanDialog name={name} id={id} control={control} onClose={back} onDone={back} />}
      {asking === "deop" && <DeopDialog player={{ id, name }} control={control} onClose={back} />}
    </>
  );
}
