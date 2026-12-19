import { type KeyboardEvent, useMemo, useRef, useState } from "react";
import styled from "styled-components";

import { Glyph } from "../../art/Pix";
import { readList, writeList } from "../../state/prefs";
import { useServer } from "../../state/ServerContext";
import { appear } from "../../theme/mixins";
import { Button } from "../ui";

/**
 * 控制台最下面的命令输入栏，样子像游戏里的聊天栏。
 *
 * 回车发送，上下键翻历史（存在 localStorage，最多 50 条）；打字时上面浮出常用命令的
 * 提示，Tab 补全。命令交给服务器控制台执行，权限和命令行版的终端一样，输出走日志。
 *
 * The command line under the log, styled like the in-game chat bar: Enter sends, the
 * arrow keys walk the history, Tab completes from a short list of common commands.
 */
const HISTORY_KEY = "bamboo.console.history";
const HISTORY_LIMIT = 50;

const COMMANDS: readonly { text: string; hint: string }[] = [
  { text: "help", hint: "列出能用的命令" },
  { text: "list", hint: "看现在谁在线" },
  { text: "say ", hint: "以服务器的名义说一句话" },
  { text: "save-all", hint: "立刻把世界存盘" },
  { text: "stop", hint: "存盘并停止服务器" },
  { text: "time set day", hint: "把时间调到白天" },
  { text: "time set night", hint: "把时间调到夜晚" },
  { text: "weather clear", hint: "放晴" },
  { text: "weather rain", hint: "下雨" },
  { text: "difficulty peaceful", hint: "难度改成和平" },
  { text: "difficulty normal", hint: "难度改成普通" },
  { text: "gamemode creative ", hint: "把一名玩家改成创造模式" },
  { text: "gamemode survival ", hint: "把一名玩家改成生存模式" },
  { text: "tp ", hint: "传送玩家" },
  { text: "give ", hint: "给玩家物品" },
  { text: "kick ", hint: "把一名玩家请出去" },
  { text: "ban ", hint: "封禁一名玩家" },
  { text: "pardon ", hint: "解除封禁" },
  { text: "op ", hint: "给一名玩家管理员权限" },
  { text: "deop ", hint: "收回管理员权限" },
  { text: "whitelist add ", hint: "把玩家加进白名单" },
  { text: "whitelist list", hint: "看白名单" },
  { text: "seed", hint: "显示世界种子" },
  { text: "version", hint: "显示服务端版本" },
  { text: "plugins", hint: "列出装上的插件" },
  { text: "plugins dev-restart", hint: "插件开发重启：存状态、重启、交回状态" },
];

const Bar = styled.form`
  position: relative;
  display: flex;
  flex: none;
  gap: 8px;
  margin-top: var(--gap);
`;

const Field = styled.label<{ $disabled: boolean }>`
  display: flex;
  flex: 1;
  align-items: center;
  gap: 8px;
  min-width: 0;
  height: 40px;
  padding: 0 10px;
  border: 2px solid ${({ theme }) => theme.color.fieldBorder};
  background: ${({theme})=>theme.light ? theme.color.field : "rgba(0,0,0,.72)"};
  color: ${({ theme, $disabled }) => ($disabled ? theme.color.textFaint : theme.color.green)};
  cursor: text;

  &:focus-within {
    border-color: ${({ theme }) => theme.light ? theme.color.green : "#ffffff"};
  }
`;

const Input = styled.input`
  flex: 1;
  min-width: 0;
  height: 100%;
  padding: 0;
  border: 0;
  background: none;
  color: ${({ theme }) => theme.color.text};
  outline: none;
  user-select: text;

  &::placeholder {
    color: ${({ theme }) => theme.color.textFaint};
  }
`;

const Suggestions = styled.ul`
  ${appear}
  position: absolute;
  bottom: 44px;
  left: 0;
  z-index: 5;
  min-width: min(360px, 100%);
  max-width: 100%;
  margin: 0;
  padding: 2px;
  border: 2px solid ${({ theme }) => theme.color.ink};
  background: ${({ theme }) => theme.light ? theme.color.screenSolid : "rgba(8, 9, 14, 0.96)"};
  box-shadow: 4px 4px 0 0 rgba(0, 0, 0, 0.45);
  list-style: none;
`;

const Suggestion = styled.li<{ $active: boolean }>`
  display: flex;
  justify-content: space-between;
  gap: 24px;
  height: 28px;
  padding: 0 8px;
  background: ${({ theme, $active }) => ($active ? theme.color.bamboo.face : "transparent")};
  color: ${({ theme, $active }) => ($active ? theme.color.bamboo.text : theme.color.text)};
  line-height: 28px;
  white-space: nowrap;
  @media (max-width: 460px) {
    gap: 6px;
    height: auto;
    min-height: 34px;
    white-space: normal;
    overflow-wrap: anywhere;
  }
  cursor: pointer;
`;

const SuggestionHint = styled.span<{ $active: boolean }>`
  color: ${({ theme, $active }) => ($active ? "#e6ffd6" : theme.color.textFaint)};
`;

export function CommandBar() {
  const { phase, runCommand } = useServer();
  const [text, setText] = useState("");
  const [focused, setFocused] = useState(false);
  const [active, setActive] = useState(0);
  /** 正在翻的历史位置，-1 表示没在翻；翻之前打的字留在 `stash` 里。 */
  const [cursor, setCursor] = useState(-1);
  const stash = useRef("");
  const history = useRef<string[]>(readList(HISTORY_KEY));
  const inputRef = useRef<HTMLInputElement>(null);
  const running = phase === "running";

  const matches = useMemo(() => {
    const typed = text.replace(/^\//, "").toLowerCase();
    if (typed.length === 0 || cursor >= 0) {
      return [];
    }
    return COMMANDS.filter((command) => command.text.startsWith(typed) && command.text !== typed).slice(0, 6);
  }, [text, cursor]);
  const showMatches = focused && running && matches.length > 0;
  const activeIndex = Math.min(active, matches.length - 1);

  const send = async () => {
    const command = text.trim();
    if (command.length === 0 || !running) {
      return;
    }
    history.current = [command, ...history.current.filter((item) => item !== command)].slice(0, HISTORY_LIMIT);
    writeList(HISTORY_KEY, history.current);
    setText("");
    setCursor(-1);
    await runCommand(command);
  };

  const recall = (next: number) => {
    if (next < -1 || next >= history.current.length) {
      return;
    }
    if (cursor === -1) {
      stash.current = text;
    }
    setCursor(next);
    setText(next === -1 ? stash.current : history.current[next]);
  };

  const onKeyDown = (event: KeyboardEvent<HTMLInputElement>) => {
    if (event.key === "Tab" && showMatches) {
      event.preventDefault();
      setText(matches[activeIndex].text);
      setActive(0);
    } else if (event.key === "ArrowUp") {
      event.preventDefault();
      if (showMatches) {
        setActive(Math.max(0, activeIndex - 1));
      } else {
        recall(cursor + 1);
      }
    } else if (event.key === "ArrowDown") {
      event.preventDefault();
      if (showMatches) {
        setActive(Math.min(matches.length - 1, activeIndex + 1));
      } else {
        recall(cursor - 1);
      }
    } else if (event.key === "Escape") {
      setText("");
      setCursor(-1);
    }
  };

  return (
    <Bar
      onSubmit={(event) => {
        event.preventDefault();
        void send();
      }}
    >
      {showMatches && (
        <Suggestions role="listbox" aria-label="常用命令">
          {matches.map((command, index) => (
            <Suggestion
              key={command.text}
              role="option"
              aria-selected={index === activeIndex}
              $active={index === activeIndex}
              onPointerEnter={() => setActive(index)}
              // 用 pointerdown：等到 click 输入框已经失焦，提示早就收起来了。
              onPointerDown={(event) => {
                event.preventDefault();
                setText(command.text);
                inputRef.current?.focus();
              }}
            >
              <span>{command.text.trim()}</span>
              <SuggestionHint $active={index === activeIndex}>{command.hint}</SuggestionHint>
            </Suggestion>
          ))}
        </Suggestions>
      )}
      <Field $disabled={!running}>
        <Glyph name="chevronRight" />
        <Input
          ref={inputRef}
          value={text}
          disabled={!running}
          spellCheck={false}
          autoComplete="off"
          aria-label="服务器命令"
          placeholder={running ? "输入命令，回车发送；Tab 补全，上下键翻历史" : "服务器启动后才能发命令"}
          onChange={(event) => {
            setText(event.target.value);
            setCursor(-1);
            setActive(0);
          }}
          onKeyDown={onKeyDown}
          onFocus={() => setFocused(true)}
          onBlur={() => setFocused(false)}
        />
      </Field>
      <Button type="submit" $variant="bamboo" disabled={!running || text.trim().length === 0}>
        <Glyph name="enter" />
        发送
      </Button>
    </Bar>
  );
}
