import { useSyncExternalStore } from "react";
import { createPortal } from "react-dom";
import styled, { keyframes } from "styled-components";

import { t } from "../i18n";
import { Button } from "./Button";
import { Icon } from "./Icon";
import { media, onDark } from "./styles";
import { toast, type Toast } from "./toast";

const slide = keyframes`
  from { transform: translateX(110%); }
`;

/* 顶栏底下、贴着右边。比弹窗高：弹窗里点出来的结果不能压在遮罩底下。 */
const Stack = styled.div`
  position: fixed;
  top: 52px;
  right: 0;
  z-index: 80;
  display: grid;
  justify-items: end;
  gap: 6px;
  max-width: min(440px, 100vw);
  overflow: hidden;
  pointer-events: none;
`;

/* 成就那种木框：深灰面，亮边在左上。 */
const Card = styled.div`
  display: flex;
  align-items: center;
  gap: 14px;
  min-width: min(340px, 100vw);
  padding: 12px 18px 14px 14px;
  border: 2px solid #000000;
  background: #212121;
  box-shadow: inset 2px 2px 0 #7a7a7a, inset -2px -2px 0 #4a4a4a;
  ${onDark}
  overflow-wrap: anywhere;
  pointer-events: auto;
  animation: ${slide} 320ms var(--out);

  & > div {
    flex: 1;
    min-width: 0;
  }

  & b {
    display: block;
    color: #ffff00;
  }

  &[data-bad] b {
    color: #ff8a7a;
  }

  ${media.phone} {
    min-width: 0;
  }
`;

const One = ({ item }: { item: Toast }) => (
  <Card data-bad={item.bad ? "" : undefined}>
    <Icon name={item.icon} />
    <div>
      <b>{item.title}</b>
      {item.text}
    </div>
    {item.action && (
      <Button
        size="small"
        onClick={() => {
          toast.dismiss(item.id);
          item.action?.run();
        }}
      >
        {item.action.label}
      </Button>
    )}
    {item.bad && (
      <Button size="small" onClick={() => toast.dismiss(item.id)}>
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
