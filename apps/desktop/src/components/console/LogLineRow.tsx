import { memo } from "react";
import styled from "styled-components";

import type { LogLevel, LogLine } from "../../api/bamboo";
import { formatClock } from "../../lib/format";

const Row = styled.div`
  display: flex;
  flex: none;
  height: var(--row);
  line-height: var(--row);
  white-space: nowrap;
`;

const Time = styled.span`
  flex: none;
  width: 76px;
  color: ${({ theme }) => theme.color.textFaint};
`;

const Level = styled.span<{ $level: LogLevel }>`
  flex: none;
  width: 56px;
  color: ${({ theme, $level }) => theme.log[$level]};
`;

const Message = styled.span<{ $level: LogLevel }>`
  min-width: 0;
  overflow: hidden;
  color: ${({ theme, $level }) =>
    theme.light ? theme.color.text : $level === "ERROR" ? "#ffb4ae" : $level === "WARN" ? "#ffe0a3" : theme.color.text};
  text-overflow: ellipsis;
`;

/** 单行日志，超出的部分省略；总览页的「最近日志」用它。 */
export const LogLineRow = memo(function LogLineRow({ line }: { line: LogLine }) {
  return (
    <Row>
      <Time>{formatClock(line.timestampMs)}</Time>
      <Level $level={line.level}>{line.level}</Level>
      <Message $level={line.level} title={line.message}>{line.message}</Message>
    </Row>
  );
});
