import { type KeyboardEvent, useEffect, useId, useMemo, useRef, useState } from "react";
import styled from "styled-components";

import { listPlugins, runCommand } from "../../api";
import { Glyph } from "../../art/Pix";
import { readList, writeList } from "../../state/prefs";
import { server, useRunning } from "../../state/server";
import { currentRoute, replace } from "../../app/route";
import { t } from "../../i18n";
import { Button, media } from "../../ui";
import { COMMANDS } from "./commands";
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

const Bar = styled.form`
  position: relative;
  display: flex;
  flex: none;
  gap: 10px;
  margin-top: 10px;
`;

/* 聊天框：黑的，正在打字时白边。 */
const Field = styled.label`
  display: flex;
  flex: 1;
  align-items: center;
  gap: 8px;
  min-width: 0;
  height: 44px;
  padding: 0 12px;
  border: 2px solid #000000;
  background: rgb(0 0 0 / 0.72);
  color: var(--green);
  cursor: text;

  &[data-off] {
    color: var(--dim);
  }

  &:focus-within {
    border-color: var(--edge);
  }
`;

const Input = styled.input`
  flex: 1;
  min-width: 0;
  height: 100%;
  color: var(--text);
  outline: none;

  &:placeholder-shown {
    text-overflow: ellipsis;
  }
`;

const Popup = styled.div`
  position: absolute;
  bottom: 50px;
  left: 0;
  z-index: 5;
  min-width: min(460px, 100%);
  max-width: 100%;
  border: 2px solid #000000;
  background: rgb(8 9 14 / 0.96);

  & > p {
    padding: 6px 12px;
    border-top: 2px solid rgb(255 255 255 / 0.13);
    color: var(--dim);
  }
`;

const Suggestions = styled.ul`
  max-height: min(34dvh, 240px);
  overflow-y: auto;
`;

const Suggestion = styled.li`
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 4px 24px;
  min-height: 30px;
  padding: 0 12px;
  color: var(--dim);
  cursor: pointer;
  overflow-wrap: anywhere;

  &[aria-selected="true"] {
    background: rgb(255 255 255 / 0.12);
    color: #ffff55;
  }

  & > span + span {
    color: var(--dim);
    text-align: end;
  }

  ${media.touch} {
    min-height: 44px;
  }
`;

const BUILTIN = () => COMMANDS.map(({ text, hint }) => ({ text, hint: t(hint) }));

export function CommandBar({ onFailed }: { onFailed: (reason: unknown) => void }) {
  const running = useRunning();
  const startedAtMs = server.use((view) => view.snapshot?.startedAtMs);
  // 全局搜索里选了一条命令：`#/console?line=…`，填进来，不替人发。 / Chosen in the search: filled in, not sent.
  const [text, setText] = useState(() => currentRoute().query.line ?? "");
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
  }, [editingRoot, startedAtMs]);

  useEffect(() => {
    if (!currentRoute().query.line) return;
    replace("console");
    inputRef.current?.focus();
  }, []);

  // 和游戏里一样，按 / 就开始打命令。 / Slash starts a command, as it does in the game.
  useEffect(() => {
    if (!running) return;
    const onKey = (event: globalThis.KeyboardEvent) => {
      const target = event.target as HTMLElement | null;
      if (
        event.key !== "/" || event.ctrlKey || event.metaKey || event.altKey ||
        document.getElementById("root")?.inert ||
        target?.closest("input, textarea, select, [contenteditable]")
      ) return;
      event.preventDefault();
      setText((current) => current || "/");
      inputRef.current?.focus();
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [running]);

  const matches = useMemo(() => matchingCommands(text, BUILTIN(), editingRoot ? plugins : []), [text, editingRoot, plugins]);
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
    await runCommand(command).catch(onFailed);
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
          <Suggestions ref={listRef} id={listId} role="listbox" aria-label={t("命令补全", "Suggestions")}>
            {matches.map((command, index) => (
              <Suggestion
                key={command.text}
                id={`${listId}-${index}`}
                role="option"
                aria-selected={index === activeIndex}
                onPointerMove={event => { if (event.pointerType === "mouse") setActive(index); }}
                onPointerDown={event => event.preventDefault()}
                onClick={() => complete(command)}
              >
                <span>{command.text.trim()}</span>
                <span>{command.hint}</span>
              </Suggestion>
            ))}
          </Suggestions>
          {hasPlugin && <p id={`${listId}-note`}>{t("有的命令只有玩家能用。点一下或 Tab 只是填进去。", "Some commands only work for players. Clicking or Tab only fills them in.")}</p>}
        </Popup>
      )}
      <Field data-off={running ? undefined : ""}>
        <Glyph name="chevronRight" />
        <Input
          ref={inputRef}
          value={text}
          disabled={!running}
          spellCheck={false}
          autoComplete="off"
          aria-label={t("服务器命令", "Server command")}
          role="combobox"
          aria-autocomplete="list"
          aria-expanded={showMatches}
          aria-controls={showMatches ? listId : undefined}
          aria-activedescendant={showMatches ? `${listId}-${activeIndex}` : undefined}
          aria-describedby={showMatches && hasPlugin ? `${listId}-note` : undefined}
          placeholder={running
            ? t("输入命令。按 / 就能开始打，Tab 补全，上下键翻历史", "Type a command. / starts one, Tab completes, arrows recall")
            : t("开服以后才能发命令", "Commands need a running server")}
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
      <Button type="submit" disabled={!running || text.trim().length === 0}>
        {t("执行", "Run")}
      </Button>
    </Bar>
  );
}
