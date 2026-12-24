import { useEffect, useState } from "react";
import styled, { css } from "styled-components";

import { isPanel } from "../../api/panel";
import { Glyph } from "../../art/Pix";
import { useServer } from "../../state/ServerContext";
import { appear } from "../../theme/mixins";
import { Button, ConfirmDialog, HoldButton } from "../ui";

const wide = css`
  min-width: 248px;
  @media (max-width: 560px) { flex: 1; min-width: 0; }
`;

const StopSlot = styled.span`
  display: flex;
  ${wide}
  & > button { flex: 1; }
`;

const PowerButton = styled(Button)`
  ${wide}
  ${({ $variant }) => $variant === "bamboo" && css`
    background-image: none;
    &:hover:not(:disabled) { background-color: #469d2b; }
  `}
`;

const RestartButton = styled(Button)`
  padding-inline: 18px;
  font-size: ${({ theme }) => theme.font.body};
`;

const ActionLabel = styled.span`
  display: flex;
  align-items: center;
  gap: var(--gap);
  ${appear}
`;

/** 「按住才停」写在按钮的字下面，小小一行。 / A small line that says the button has to be held. */
const Held = styled.span`
  display: grid;
  gap: 4px;
  text-align: left;
  small { font-size: ${({ theme }) => theme.font.tiny}; line-height: 12px; opacity: 0.85; }
`;

/** 有玩家在线时要多点一下的操作；没人在线就直接做，不多问。 */
function useOnlineCount() {
  const { snapshot } = useServer();
  return snapshot?.players.length ?? 0;
}

/** 重启：先问（有人在线时），再停服、存盘、按已保存的设置开服。总览和设置页共用。 */
export function useRestart() {
  const { phase, restart } = useServer();
  const online = useOnlineCount();
  const [asking, setAsking] = useState(false);
  useEffect(() => setAsking(false), [phase]);
  return {
    request: () => (online > 0 ? setAsking(true) : void restart()),
    dialog: asking && phase === "running" && (
      <ConfirmDialog
        title="重启服务器？"
        confirm="重启服务器"
        onConfirm={() => void restart()}
        onCancel={() => setAsking(false)}
      >
        <p>现在有 {online} 名玩家在线，重启时会断开连接。世界会先存盘，再用已保存的设置开服。</p>
      </ConfirmDialog>
    ),
  };
}

/** 总览页的启动、停止、强制停止和重启。 */
export function PowerControls() {
  const { phase, settings, start, stop, forceStop } = useServer();
  const online = useOnlineCount();
  const restart = useRestart();
  const [asking, setAsking] = useState(false);
  const [canForce, setCanForce] = useState(false);

  // 优雅停止要等世界存完盘；等了三秒还没完，才把按钮换成「强制停止」。
  useEffect(() => {
    setAsking(false);
    setCanForce(false);
    if (isPanel || phase !== "stopping") {
      return;
    }
    const timer = window.setTimeout(() => setCanForce(true), 3000);
    return () => window.clearTimeout(timer);
  }, [phase]);

  const showStop = phase === "running" || phase === "stopping";
  const label = {
    starting: "正在启动…",
    running: "停止服务器",
    stopping: canForce ? "强制停止" : "正在存盘…",
    stopped: "启动服务器",
  }[phase];
  const press = () => {
    if (phase === "stopping") setAsking(true);
    else if (phase === "stopped") void start();
  };
  const cancel = () => setAsking(false);
  const face = (
    <ActionLabel key={label}>
      <Glyph name={showStop ? "stop" : "play"} scale={3} />
      {phase === "running" ? <Held>{label}<small>按住一秒才停</small></Held> : label}
    </ActionLabel>
  );

  return (
    <>
      {phase === "running" ? (
        // 按住才停：不会误点，也不用再弹一次窗口问。
        <StopSlot><HoldButton $variant="redstone" $size="large" onDone={() => void stop()}
          holding={online > 0 ? `${online} 人会断开…` : "按住别放…"}
          title={`按住一秒停止服务器，世界会先存盘${online > 0 ? `。在线的 ${online} 人会断开` : ""}`}>
          {face}
        </HoldButton></StopSlot>
      ) : <PowerButton
        type="button"
        $variant={showStop ? "redstone" : "bamboo"}
        disabled={showStop ? phase === "stopping" && !canForce : phase === "starting" || !settings}
        $size="large"
        onClick={press}
      >
        {face}
      </PowerButton>}
      {phase === "running" && (
        <RestartButton type="button" $size="large" disabled={!settings} title="停服存盘，再用已保存的设置开服" onClick={restart.request}>
          <Glyph name="restart" />
          重启
        </RestartButton>
      )}
      {restart.dialog}
      {asking && phase === "stopping" && (
        <ConfirmDialog
          title="不等存盘，强制停止？"
          confirm="强制停止"
          cancel="继续等待"
          onConfirm={() => {
            cancel();
            void forceStop();
          }}
          onCancel={cancel}
        >
          <p>还没写进磁盘的世界改动会丢掉。世界越大存盘越久，没有卡死的话建议再等等。</p>
        </ConfirmDialog>
      )}
    </>
  );
}
