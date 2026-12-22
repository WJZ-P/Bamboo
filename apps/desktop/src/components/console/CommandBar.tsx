import { type KeyboardEvent, useEffect, useId, useMemo, useRef, useState } from "react";
import styled from "styled-components";

import { listPlugins } from "../../api/bamboo";
import { Glyph } from "../../art/Pix";
import { readList, writeList } from "../../state/prefs";
import { useServer } from "../../state/ServerContext";
import { appear } from "../../theme/mixins";
import { Button } from "../ui";
import { type CommandSuggestion, matchingCommands, pluginSuggestions } from "./commandSuggestions";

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

  &:placeholder-shown { text-overflow: ellipsis; }
`;

const Popup = styled.div`
  ${appear}
  position: absolute;
  bottom: 44px;
  left: 0;
  z-index: 5;
  min-width: min(360px, 100%);
  max-width: 100%;
  padding: 2px;
  border: 2px solid ${({ theme }) => theme.color.ink};
  background: ${({ theme }) => theme.light ? theme.color.screenSolid : "rgba(8, 9, 14, 0.96)"};
  box-shadow: 4px 4px 0 0 rgba(0, 0, 0, 0.45);
  p {
    border-top: 2px solid ${({ theme }) => theme.color.rule};
    padding: 5px 8px;
    font-size: 14px;
    color: ${({ theme }) => theme.color.textDim};
  }
`;

const Suggestions = styled.ul`
  max-height: min(34dvh, 240px);
  overflow-y: auto;
  margin: 0;
  padding: 0;
  list-style: none;
`;

const Suggestion = styled.li<{ $active: boolean }>`
  display: flex;
  justify-content: space-between;
  gap: 24px;
  min-height: 30px;
  padding: 0 8px;
  background: ${({ theme, $active }) => ($active ? theme.color.bamboo.face : "transparent")};
  color: ${({ theme, $active }) => ($active ? theme.color.bamboo.text : theme.color.text)};
  align-items: center;
  line-height: 22px;
  overflow-wrap: anywhere;
  @media (max-width: 600px) {
    flex-direction: column;
    align-items: stretch;
    gap: 0;
    padding-block: 4px;
    min-height: 40px;
  }
  cursor: pointer;
`;

const SuggestionHint = styled.span<{ $active: boolean }>`
  text-align: right;
  font-size: 14px;
  max-width: 58%;
  color: ${({ theme, $active }) => ($active ? "#e6ffd6" : theme.color.textFaint)};
  @media (max-width: 600px) {
    max-width: 100%;
    font-size: 12px;
    line-height: 16px;
    text-align: left;
  }
`;

export function CommandBar() {
  const { phase, snapshot, runCommand } = useServer();
  const [text, setText] = useState("");
  const [focused, setFocused] = useState(false);
  const [active, setActive] = useState(0);
  const [composing, setComposing] = useState(false);
  const [plugins, setPlugins] = useState<CommandSuggestion[]>([]);
  const listId = useId();
  const listRef = useRef<HTMLUListElement>(null);
  /** 正在翻的历史位置，-1 表示没在翻；翻之前打的字留在 `stash` 里。 */
  const [cursor, setCursor] = useState(-1);
  const stash = useRef("");
  const history = useRef<string[]>(readList(HISTORY_KEY));
  const inputRef = useRef<HTMLInputElement>(null);
  const running = phase === "running";
  const editingRoot = running && focused && cursor < 0 && !composing && /^\/?[a-z0-9_:]+$/i.test(text);

  // Only request a live snapshot while editing a root. Prefix changes reuse the same
  // request; the next poll catches disabled plugins and in-process restarts.
  useEffect(() => {
    setPlugins([]);
    if (!editingRoot) return;
    let disposed = false;
    let timer = 0;
    const refresh = async () => {
      try {
        const view = await listPlugins();
        if (!disposed) setPlugins(pluginSuggestions(view));
      } catch {
        // Keep built-in completions available if the plugin list cannot be refreshed.
        if (!disposed) setPlugins([]);
      }
      if (!disposed) timer = window.setTimeout(refresh, 2000);
    };
    void refresh();
    return () => {
      disposed = true;
      window.clearTimeout(timer);
    };
  }, [editingRoot, snapshot?.startedAtMs]);

  // 和游戏里一样，按 / 就开始打命令。 / Slash starts a command, as it does in the game.
  useEffect(() => {
    if (!running) return;
    const onKey = (event: globalThis.KeyboardEvent) => {
      const target = event.target as HTMLElement | null;
      if (
        event.key !== "/" || event.ctrlKey || event.metaKey || event.altKey ||
        document.querySelector('[role="dialog"]') ||
        target?.closest("input, textarea, select, [contenteditable]")
      ) return;
      event.preventDefault();
      setText((current) => current || "/");
      inputRef.current?.focus();
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [running]);

  const matches = useMemo(() => matchingCommands(text, COMMANDS, editingRoot ? plugins : []), [text, editingRoot, plugins]);
  const showMatches = focused && running && !composing && cursor < 0 && matches.length > 0;
  const activeIndex = Math.min(active, matches.length - 1);
  const hasPlugin = matches.some(option => option.root);

  const complete = (option: CommandSuggestion) => {
    setText(option.text);
    setActive(0);
    inputRef.current?.focus();
  };

  const move = (delta: number) => {
    const next = Math.max(0, Math.min(matches.length - 1, activeIndex + delta));
    setActive(next);
    listRef.current?.children[next]?.scrollIntoView({ block: "nearest" });
  };

  const send = async () => {
    const command = text.trim();
    if (command.length === 0 || !running || composing) {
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
    if (composing || event.nativeEvent.isComposing || event.nativeEvent.keyCode === 229) return;
    if (event.key === "Tab" && !event.shiftKey && showMatches) {
      event.preventDefault();
      complete(matches[activeIndex]);
    } else if (event.key === "ArrowUp") {
      event.preventDefault();
      if (showMatches) {
        move(-1);
      } else {
        recall(cursor + 1);
      }
    } else if (event.key === "ArrowDown") {
      event.preventDefault();
      if (showMatches) {
        move(1);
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
        <Popup>
          <Suggestions ref={listRef} id={listId} role="listbox" aria-label="命令补全">
            {matches.map((command, index) => (
              <Suggestion
                key={command.text}
                id={`${listId}-${index}`}
                role="option"
                aria-selected={index === activeIndex}
                $active={index === activeIndex}
                onPointerMove={event => { if (event.pointerType === "mouse") setActive(index); }}
                onPointerDown={event => event.preventDefault()}
                onClick={() => complete(command)}
              >
                <span>{command.text.trim()}</span>
                <SuggestionHint $active={index === activeIndex}>{command.hint}</SuggestionHint>
              </Suggestion>
            ))}
          </Suggestions>
          {hasPlugin && <p id={`${listId}-note`}>部分命令仅供玩家使用。点选或 Tab 只填入。</p>}
        </Popup>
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
          role="combobox"
          aria-autocomplete="list"
          aria-expanded={showMatches}
          aria-controls={showMatches ? listId : undefined}
          aria-activedescendant={showMatches ? `${listId}-${activeIndex}` : undefined}
          aria-describedby={showMatches && hasPlugin ? `${listId}-note` : undefined}
          placeholder={running ? "输入命令，按 / 直接开始；Tab 补全，上下键翻历史" : "服务器启动后才能发命令"}
          onChange={(event) => {
            setText(event.target.value);
            setCursor(-1);
            setActive(0);
            listRef.current?.scrollTo({ top: 0 });
          }}
          onKeyDown={onKeyDown}
          onCompositionStart={() => setComposing(true)}
          onCompositionEnd={() => setComposing(false)}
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
