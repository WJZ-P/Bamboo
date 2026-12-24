import { memo } from "react";
import styled from "styled-components";

import type { TimelineEvent } from "../../api";
import { Item } from "../../art/Pix";
import { tell } from "../../lib/events";
import { formatWhen } from "../../lib/format";
import { errorText } from "../../state/toastStore";
import { timeline } from "../../state/timeline";
import { appear } from "../../theme/mixins";
import { LinkButton, Well } from "../ui";

const List = styled(Well)`
  flex: 1;
  min-height: 0;
  padding: 4px var(--gap);
  overflow-y: auto;

  ol { margin: 0; padding: 0; list-style: none; }
  /* 有昨天以前的，时间那列放宽，图标才对得齐。 */
  &[data-old] time { min-width: 88px; }
`;

const Row = styled.li`
  display: flex;
  align-items: center;
  gap: 12px;
  min-height: var(--row);
  line-height: var(--row);
  ${appear}

  &[data-tone="good"] > span { color: ${({ theme }) => theme.color.green}; }
  &[data-tone="wait"] > span { color: ${({ theme }) => theme.color.gold}; }
  &[data-tone="bad"] > span { color: ${({ theme }) => theme.color.red}; }

  time {
    flex: none;
    min-width: 48px;
    color: ${({ theme }) => theme.color.textFaint};
    white-space: nowrap;
  }
  span { min-width: 0; overflow-wrap: anywhere; }
`;

const Hint = styled.p`
  margin: auto;
  padding: 24px 0;
  color: ${({ theme }) => theme.color.textFaint};
  text-align: center;
`;

const EventRow = memo(function EventRow({ event }: { event: TimelineEvent }) {
  const { icon, text, tone } = tell(event);
  return (
    <Row data-tone={tone}>
      <time dateTime={new Date(event.atMs).toISOString()} title={new Date(event.atMs).toLocaleString("zh-CN")}>{formatWhen(event.atMs)}</time>
      <Item name={icon} scale={1} />
      <span>{text}</span>
    </Row>
  );
});

/** 发生过的事，新的在上面，往下滚接着看更早的。停着服也看得到。 */
export function RecentEvents() {
  const { events, more, loading, ready, error } = timeline.use((view) => view);
  return (
    <List tabIndex={0} role="region" aria-label="最近大事"
      data-old={events.slice(0, 12).some(({ atMs }) => formatWhen(atMs).length > 5) || undefined}
      onScroll={({ currentTarget: list }) => {
        if (more && !loading && !error && list.scrollHeight - list.scrollTop - list.clientHeight < 120) void timeline.older();
      }}>
      {events.length > 0 && <ol>{events.map((event) => <EventRow key={event.id} event={event} />)}</ol>}
      {error ? (
        <Hint role="alert">
          大事记没读出来：{errorText(error)}
          <LinkButton type="button" onClick={() => void timeline.refresh()}>再读一次</LinkButton>
        </Hint>
      ) : events.length === 0 && <Hint>{ready ? "还没有发生什么。谁来了、备份好了、哪里卡了，都会记在这里。" : "正在读取…"}</Hint>}
    </List>
  );
}
