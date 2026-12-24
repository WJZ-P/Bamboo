import { type KeyboardEvent, type ReactNode, useId, useRef } from "react";
import styled from "styled-components";

import { formatNumber } from "../i18n";
import { clickSound } from "./effects";
import { Icon, type IconName } from "./Icon";
import { media, nudge, onDark } from "./styles";

/* 底下 4 像素插在窗口后面，选中的那个和窗口连成一片。 / Tucked four pixels behind the window below. */
const List = styled.div`
  position: relative;
  z-index: 1;
  display: flex;
  flex: none;
  gap: 4px;
  min-width: 0;
  height: 48px;
  margin-bottom: -4px;
  padding: 0 14px;
  overflow-x: auto;
  overflow-y: hidden;
  scrollbar-width: none;

  &::-webkit-scrollbar {
    display: none;
  }

  ${media.phone} {
    padding: 0 4px;
  }
`;

const Tab = styled.button`
  display: flex;
  flex: none;
  align-items: center;
  gap: 8px;
  height: 48px;
  padding: 0 12px 6px;
  border: 2px solid #000000;
  border-bottom: 0;
  background: #2b2e39;
  box-shadow: inset 2px 2px 0 rgb(255 255 255 / 0.16), inset -2px 0 0 rgb(0 0 0 / 0.4);
  ${onDark}
  color: #c6c9d4;
  white-space: nowrap;
  transform: translateY(6px);
  transition: transform 140ms var(--out);

  ${media.mouse} {
    &:hover {
      color: #ffffff;
      transform: translateY(2px);
      & > svg,
      & > img {
        animation: ${nudge} 300ms var(--back);
      }
    }
  }

  &:active {
    transform: translateY(8px);
  }

  &[aria-selected="true"] {
    background: #4a4f60;
    box-shadow: inset 2px 2px 0 rgb(255 255 255 / 0.4), inset -2px 0 0 rgb(0 0 0 / 0.4);
    color: #ffffff;
    transform: none;
  }

  /* 上下都被裁着，焦点圈画在里面。 */
  &:focus-visible {
    outline-offset: -6px;
  }

  & > small {
    color: #80ff20;
    font-size: inherit;
  }
`;

export interface TabItem<T extends string> {
  id: T;
  label: ReactNode;
  icon?: IconName;
  /** 名字后面的绿数字。 */
  count?: number;
}

export interface TabsProps<T extends string> {
  /** 读屏念的名字，例如「看哪些人」。 */
  label: string;
  value: T;
  tabs: readonly TabItem<T>[];
  onChange: (value: T) => void;
  /** 和 `TabPanel` 的 `id` 一样，读屏才知道哪个标签管哪块。 */
  id?: string;
  className?: string;
}

/** 创造模式那样的标签，紧挨着放在 `Window` 上面。左右键换。 */
export function Tabs<T extends string>({ label, value, tabs, onChange, id, className }: TabsProps<T>) {
  const own = useId();
  const base = id ?? own;
  const list = useRef<HTMLDivElement>(null);
  const keys = (event: KeyboardEvent) => {
    const at = tabs.findIndex((tab) => tab.id === value);
    const next = { ArrowLeft: at - 1, ArrowRight: at + 1, Home: 0, End: tabs.length - 1 }[event.key];
    if (next === undefined) return;
    event.preventDefault();
    const to = (next + tabs.length) % tabs.length;
    clickSound();
    onChange(tabs[to].id);
    const button = list.current?.children[to] as HTMLElement | undefined;
    button?.focus();
    button?.scrollIntoView({ block: "nearest", inline: "nearest" });
  };
  return (
    <List ref={list} role="tablist" aria-label={label} onKeyDown={keys} className={className}>
      {tabs.map((tab) => {
        const on = tab.id === value;
        return (
          <Tab
            key={tab.id}
            type="button"
            role="tab"
            id={`${base}-${tab.id}`}
            aria-selected={on}
            aria-controls={id && on ? `${id}-panel` : undefined}
            tabIndex={on ? 0 : -1}
            onClick={(event) => {
              clickSound();
              event.currentTarget.scrollIntoView({ block: "nearest", inline: "nearest" });
              if (!on) onChange(tab.id);
            }}
          >
            {tab.icon && <Icon name={tab.icon} />}
            {tab.label}
            {tab.count !== undefined && <small>{formatNumber(tab.count)}</small>}
          </Tab>
        );
      })}
    </List>
  );
}

export interface TabPanelProps {
  /** 和 `Tabs` 的 `id` 一样。 */
  id: string;
  /** 现在是哪一个标签。 */
  tab: string;
  children: ReactNode;
  className?: string;
}

/** 标签管的那一块，里面一般放一个 `Window`。撑满剩下的高度。 */
export function TabPanel({ id, tab, children, className }: TabPanelProps) {
  return (
    <Panel role="tabpanel" id={`${id}-panel`} aria-labelledby={`${id}-${tab}`} className={className}>
      {children}
    </Panel>
  );
}

const Panel = styled.div`
  display: grid;
  flex: 1;
  grid-template-columns: minmax(0, 1fr);
  min-width: 0;
  min-height: 0;
`;
