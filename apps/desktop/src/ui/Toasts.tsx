import { useSyncExternalStore } from "react";
import { createPortal } from "react-dom";
import styled, { keyframes } from "styled-components";

import { t } from "../i18n";
import { Button } from "./Button";
import { media } from "./styles";
import { toast, type Toast } from "./toast";

const rise = keyframes`
  from { opacity: 0; transform: translateY(8px); }
  to { opacity: 1; transform: none; }
`;

/* 比弹窗高：弹窗里点出来的结果不能压在遮罩底下。 / Above dialogs, so results show over the veil. */
const Stack = styled.div`
  position: fixed;
  right: calc(var(--toast-right, var(--side)) + 22px);
  bottom: 24px;
  z-index: 60;
  display: grid;
  justify-items: end;
  gap: 8px;
  max-width: min(420px, calc(100vw - 32px));
  pointer-events: none;

  ${media.phone} {
    right: var(--edge);
    bottom: calc(84px + env(safe-area-inset-bottom));
    left: var(--edge);
    justify-items: stretch;
    max-width: none;
  }
`;

const Card = styled.div`
  display: flex;
  align-items: baseline;
  gap: 16px;
  padding: 10px 16px;
  background: var(--text);
  color: var(--deep);
  overflow-wrap: anywhere;
  pointer-events: auto;
  animation: ${rise} 160ms steps(4);

  &[data-bad] {
    background: var(--coral);
    color: var(--on-coral);
  }

  & > span {
    flex: 1;
    min-width: 0;
  }

  & button[data-kind] {
    color: inherit;
    text-decoration: underline;
    text-underline-offset: 3px;
    &:focus-visible {
      outline-color: currentColor;
    }
  }
`;

const One = ({ item }: { item: Toast }) => (
  <Card data-bad={item.bad ? "" : undefined}>
    <span>{item.text}</span>
    {item.action && (
      <Button
        kind="link"
        onClick={() => {
          toast.dismiss(item.id);
          item.action?.run();
        }}
      >
        {item.action.label}
      </Button>
    )}
    {item.bad && (
      <Button kind="link" onClick={() => toast.dismiss(item.id)}>
        {t("知道了", "OK")}
      </Button>
    )}
  </Card>
);

/** 画 `toast` 说的那些。两块读屏区一直在，内容变了才念。 */
export function Toasts() {
  const list = useSyncExternalStore(toast.subscribe, toast.current);
  return createPortal(
    <Stack
      onPointerEnter={() => toast.hold(true)}
      onPointerLeave={() => toast.hold(false)}
      onFocus={() => toast.hold(true)}
      onBlur={() => toast.hold(false)}
    >
      <div role="alert" style={{ display: "contents" }}>
        {list.filter((item) => item.bad).map((item) => <One key={item.id} item={item} />)}
      </div>
      <div role="status" style={{ display: "contents" }}>
        {list.filter((item) => !item.bad).map((item) => <One key={item.id} item={item} />)}
      </div>
    </Stack>,
    document.body,
  );
}
