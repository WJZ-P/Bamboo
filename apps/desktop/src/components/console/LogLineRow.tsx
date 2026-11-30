import { memo } from "react";
import styled from "styled-components";

import type { LogLevel, LogLine } from "../../api/bamboo";
import { formatClock } from "../../lib/format";

const Row = styled.div<{ $level: LogLevel }>`
  display: flex;
  gap: 10px;
  height: 24px;
  line-height: 24px;
  white-space: nowrap;
`;

const Time = styled.span`
  flex: none;
  color: ${({ theme }) => theme.color.textFaint};
`;

const Level = styled.span<{ $level: LogLevel }>`
  flex: none;
  width: 48px;
  color: ${({ theme, $level }) => theme.log[$level]};
`;

const Message = styled.span<{ $level: LogLevel }>`
  min-width: 0;
  overflow: hidden;
  color: ${({ theme, $level }) =>
    $level === "ERROR" ? "#ffb4ae" : $level === "WARN" ? "#ffe0a3" : theme.color.text};
  text-overflow: ellipsis;
`;

/** 单行日志，超出的部分省略；总览页的「最近日志」用它。 */
export const LogLineRow = memo(function LogLineRow({ line }: { line: LogLine }) {
  return (
    <Row $level={line.level}>
      <Time>{formatClock(line.timestampMs)}</Time>
      <Level $level={line.level}>{line.level}</Level>
      <Message $level={line.level}>{line.message}</Message>
    </Row>
  );
});
