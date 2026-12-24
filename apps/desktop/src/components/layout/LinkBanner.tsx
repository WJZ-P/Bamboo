import { useLayoutEffect, useRef, useSyncExternalStore } from "react";
import styled from "styled-components";

import { link } from "../../api/panel";
import { Item } from "../../art/Pix";
import { appear } from "../../theme/mixins";
import { Button } from "../ui";

const Bar = styled.div`
  position: relative;
  z-index: 15;
  display: flex;
  flex: none;
  align-items: center;
  justify-content: center;
  gap: var(--gap);
  padding: 8px var(--inset) 6px;
  border-bottom: 2px solid ${({ theme }) => theme.color.ink};
  background-color: ${({ theme }) => theme.color.redstone.dark};
  color: #ffffff;
  line-height: 22px;
  ${appear}
`;

/** 网页面板断线时的横幅。页面照常能看，连上以后自己消失。 */
export function LinkBanner() {
  const connected = useSyncExternalStore(link.subscribe, link.getSnapshot);
  const bar = useRef<HTMLDivElement>(null);
  // 横幅有多高告诉提示条（`--banner`），它们才不会盖住这行字；窄屏上字会折成两三行。
  useLayoutEffect(() => {
    if (!bar.current) return;
    const { style } = document.documentElement;
    const observer = new ResizeObserver(([entry]) =>
      style.setProperty("--banner", `${Math.ceil(entry.borderBoxSize[0].blockSize)}px`));
    observer.observe(bar.current);
    return () => {
      observer.disconnect();
      style.removeProperty("--banner");
    };
  }, [connected]);
  if (connected) return null;
  return (
    <Bar ref={bar} role="alert">
      <Item name="warning" scale={1} />
      <span>和面板的连接断了，正在重连。下面是断开前的内容。</span>
      <Button type="button" $size="small" onClick={link.retry}>立即重试</Button>
    </Bar>
  );
}
