import styled from "styled-components";

import type { KnownPlayer } from "../../api";
import { avatarOf } from "../../art/avatar";
import { formatAgo, formatNumber, formatWhen } from "../../lib/format";
import { olderKnown, readKnown, useKnown } from "../../state/known";
import { errorText } from "../../state/toastStore";
import { textShadow } from "../../theme/mixins";
import { Button, StateMessage } from "../ui";
import { CardGrid, CardLink, CardScroll, PlayerSurface } from "./card";

const Row = styled(PlayerSurface)`
  img { display: block; flex: none; width: 40px; height: 40px; }
  div { flex: 1; min-width: 0; line-height: 1.45; }
  small { display: block; color: ${({ theme }) => theme.color.textDim}; font-size: 14px; }
  em { font-style: normal; color: ${({ theme }) => theme.color.gold}; }
  em[data-tone="bad"] { color: ${({ theme }) => theme.color.red}; }
  em[data-tone="good"] { color: ${({ theme }) => theme.color.green}; }
`;

const Name = styled(CardLink)`
  font-size: 18px;
  ${textShadow()}
`;

/** 来过的人，最近的在前面，往下滚接着取。点开看背包、经历，在不在线都行。 */
export function KnownList({ query, onOpen }: { query: string; onOpen: (who: KnownPlayer) => void }) {
  const { list, next, total, error } = useKnown(query);
  if (error != null && !list.length) {
    return <StateMessage icon="warning" title="来过的人没读出来" hint={errorText(error)}>
      <Button type="button" onClick={() => void readKnown()}>再读一次</Button>
    </StateMessage>;
  }
  if (total === null) return <StateMessage icon="clock" title="正在读取" />;
  if (!list.length) {
    return query ? <StateMessage icon="head" title="没有匹配的玩家" hint="可输入玩家名的一部分。" />
      : <StateMessage icon="head" title="还没有人来过" hint="有人进过服以后，下线了也能在这里找到他，看他的背包和经历。" />;
  }
  return (
    <CardScroll onScroll={({ currentTarget: box }) => {
      if (next && box.scrollHeight - box.scrollTop - box.clientHeight < 400) void olderKnown();
    }}>
      <CardGrid>
        {list.map((who) => (
          <Row key={who.uuid}>
            <img src={avatarOf(who.uuid)} alt="" />
            <div>
              <Name type="button" aria-haspopup="dialog" onClick={() => onOpen(who)}>{who.name}</Name>
              <small>
                {who.online ? <em data-tone="good">在线</em>
                  : who.lastSeenMs === null ? "不知道上次什么时候来的" : <span title={formatWhen(who.lastSeenMs)}>{formatAgo(who.lastSeenMs)}来过</span>}
                {who.opLevel > 0 && <> · <em>管理员</em></>}
                {who.whitelisted && " · 白名单"}
                {who.banned && <> · <em data-tone="bad">封禁中</em></>}
              </small>
            </div>
          </Row>
        ))}
      </CardGrid>
      {next && <Button type="button" style={{ marginTop: 12 }} onClick={() => void olderKnown()}>
        再看 {formatNumber(Math.min(100, total - list.length))} 个（一共 {formatNumber(total)} 个人来过）
      </Button>}
      {error != null && <p role="alert">后面的没读出来：{errorText(error)}</p>}
    </CardScroll>
  );
}
