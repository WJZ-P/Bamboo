import { type KeyboardEvent, type ReactNode, useId, useRef } from "react";
import styled from "styled-components";

import { formatNumber } from "../i18n";
import { media } from "./styles";

const Row = styled.div`
  display: flex;
  align-items: center;
  gap: 4px;
  min-width: 0;
`;

const List = styled.div`
  display: flex;
  flex: 1;
  gap: 4px;
  min-width: 0;
  overflow-x: auto;
  scrollbar-width: none;
`;

const Tab = styled.button`
  display: inline-flex;
  flex: none;
  align-items: center;
  gap: 6px;
  height: 40px;
  padding: 0 12px;
  color: var(--dim);
  white-space: nowrap;

  ${media.mouse} {
    &:hover {
      color: var(--text);
    }
  }

  &[aria-selected="true"] {
    box-shadow: inset 0 calc(var(--dot) * -1) 0 var(--sand);
    color: var(--text);
    font-weight: 600;
  }

  &:focus-visible {
    outline-offset: -2px;
  }

  ${media.touch} {
    height: 44px;
  }
`;

export interface TabsProps<T extends string> {
  /** 读屏念的名字，例如「看哪些人」。 */
  label: string;
  value: T;
  tabs: readonly { id: T; label: ReactNode; count?: number }[];
  onChange: (value: T) => void;
  /** 和 `TabPanel` 的 `id` 一样，读屏才知道哪个标签管哪块。 */
  id?: string;
  /** 靠右的东西，例如找名字的框。手机上放到下一行。 */
  children?: ReactNode;
  className?: string;
}

export function Tabs<T extends string>({ label, value, tabs, onChange, id, children, className }: TabsProps<T>) {
  const own = useId();
  const base = id ?? own;
  const list = useRef<HTMLDivElement>(null);
  const keys = (event: KeyboardEvent) => {
    const at = tabs.findIndex((tab) => tab.id === value);
    const next = { ArrowLeft: at - 1, ArrowRight: at + 1, Home: 0, End: tabs.length - 1 }[event.key];
    if (next === undefined) return;
    event.preventDefault();
    const to = (next + tabs.length) % tabs.length;
    onChange(tabs[to].id);
    const button = list.current?.children[to] as HTMLElement | undefined;
    button?.focus();
    button?.scrollIntoView({ block: "nearest", inline: "nearest" });
  };
  return (
    <Row className={className}>
      <List ref={list} role="tablist" aria-label={label} onKeyDown={keys}>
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
              onClick={() => onChange(tab.id)}
            >
              {tab.label}
              {tab.count !== undefined && <span>{formatNumber(tab.count)}</span>}
            </Tab>
          );
        })}
      </List>
      {children}
    </Row>
  );
}

interface TabPanelProps {
  /** 和 `Tabs` 的 `id` 一样。 */
  id: string;
  /** 现在是哪一个标签。 */
  tab: string;
  children: ReactNode;
  className?: string;
}

export function TabPanel({ id, tab, children, className }: TabPanelProps) {
  return (
    <div role="tabpanel" id={`${id}-panel`} aria-labelledby={`${id}-${tab}`} className={className}>
      {children}
    </div>
  );
}
