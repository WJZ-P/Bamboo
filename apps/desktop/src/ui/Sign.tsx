import { type ReactNode, useState } from "react";
import styled, { css, keyframes } from "styled-components";

import { formatNumber, t } from "../i18n";
import { IconButton } from "./Button";
import { pressed } from "./effects";
import { media, scroll, tiled } from "./styles";
import { tip, type TipBody } from "./Tip";

// ---------------------------------------------------------------- 告示牌

const sway = keyframes`
  25% { transform: rotate(-1.6deg); }
  60% { transform: rotate(1.1deg); }
`;

const board = css`
  position: relative;
  display: block;
  width: 100%;
  max-width: 440px;
  margin-bottom: 40px;
  padding: 12px 26px 14px;
  border: 2px solid #1d1206;
  background-image:
    radial-gradient(#8a6535 1px, transparent 1.5px),
    linear-gradient(90deg, rgb(90 62 28 / 0.28) 0 14px, transparent 14px 40px, rgb(90 62 28 / 0.2) 40px 58px, transparent 58px),
    repeating-linear-gradient(#c39d62 0 2px, #b38b50 2px 24px, #9c763f 24px 26px, #5c4322 26px 28px);
  background-position: 6px 8px, 0 0, 0 12px;
  background-size: 46px 28px, 94px 100%, auto;
  box-shadow: inset 4px 4px 0 #cfab72, inset -4px -4px 0 #6a4e29, 0 6px 0 rgb(0 0 0 / 0.35);
  color: #1a0f03;
  line-height: 28px;
  text-align: center;
  text-shadow: 0 2px 0 rgb(255 236 190 / 0.45);
  overflow-wrap: anywhere;
  transform-origin: 50% 130%;
  transition: transform 120ms var(--out);

  /* 牌子底下的那根杆。 */
  &::after {
    content: "";
    position: absolute;
    top: 100%;
    left: calc(50% - 10px);
    width: 20px;
    height: 40px;
    border: 2px solid #1d1206;
    border-top: 0;
    ${tiled("plank")}
    filter: brightness(0.8);
  }

  & > b {
    display: block;
    font-size: var(--big);
    line-height: 32px;
  }

  & > span {
    display: block;
  }

  &[data-tone="bad"] > b {
    color: #5e0a04;
  }
`;

const Board = styled.div`
  ${board}
`;

const Pressable = styled.button`
  ${board}

  ${media.mouse} {
    &:hover {
      border-color: #ffffff;
      animation: ${sway} 320ms var(--out);
    }
  }

  &:active {
    transform: translateY(4px);
    animation: none;
  }
`;

export interface SignProps {
  /** 头一行大字。 */
  title: ReactNode;
  /** 底下几行，一行一句；是假的就跳过。告示牌一共四行最好看。 */
  lines?: readonly (ReactNode | false | null | undefined)[];
  /** `bad`：出事了，标题是红字。 */
  tone?: "plain" | "bad";
  /** 整块能点：复制地址。没有它就只是一块牌子。 */
  onClick?: () => void;
  /** 能点时读屏念的：点了会怎样。 */
  label?: string;
  hint?: TipBody;
  className?: string;
}

/** 插在地上的告示牌：服务器名、一句话状态、地址。 */
export function Sign({ title, lines = [], tone = "plain", onClick, label, hint, className }: SignProps) {
  const inside = (
    <>
      <b>{title}</b>
      {lines.map((line, index) => Boolean(line) && <span key={index}>{line}</span>)}
    </>
  );
  if (!onClick) {
    return (
      <Board data-tone={tone} className={className} {...tip(hint, { tap: true })}>
        {inside}
      </Board>
    );
  }
  return (
    <Pressable
      type="button"
      data-tone={tone}
      className={className}
      {...tip(hint)}
      aria-description={label}
      onClick={(event) => {
        pressed(event, "plank", { count: 10, pitch: 0.9 });
        onClick();
      }}
    >
      {inside}
    </Pressable>
  );
}

// ---------------------------------------------------------------- 书

const Cover = styled.article`
  display: flex;
  flex-direction: column;
  min-height: 0;
  max-width: 640px;
  border: 2px solid #1d1206;
  background: #f3e6cf;
  /* 皮封面露出一圈，里面是一叠纸。 */
  box-shadow:
    inset 0 0 0 4px #7a3b1c,
    inset 0 0 0 6px #4a2210,
    inset 0 0 0 8px #cdb986,
    8px 8px 0 rgb(0 0 0 / 0.4);
  --text: #2a1c0c;
  --dim: #6a5232;
  --gold: #7a3b1c;
  --bad: #8f1511;
  --green: #2a5c14;
  --focus: #1d4fb8;
  color: var(--text);
  text-shadow: none;

  & > header {
    padding: 24px 28px 0;
  }

  & > div {
    flex: 1;
    min-height: 0;
    padding: 16px 28px 24px;
    ${scroll}
    font: 16px / 28px var(--plain);
    -webkit-font-smoothing: antialiased;
    overflow-wrap: anywhere;
    white-space: pre-line;
  }

  & > footer {
    display: flex;
    align-items: center;
    justify-content: center;
    gap: 12px;
    padding: 0 28px 20px;
  }
`;

export interface BookProps {
  title?: ReactNode;
  /** 一页一份。只有一页就不出翻页的箭头。里面换行照样换行。 */
  pages: readonly ReactNode[];
  /** 翻到第几页，从 0 起；不给就自己记着。 */
  page?: number;
  onPage?: (page: number) => void;
  className?: string;
}

/** 摊开的书：插件说明、崩溃报告、更新说明这种长文字。正文用系统字，读起来不累。 */
export function Book({ title, pages, page, onPage, className }: BookProps) {
  const [own, setOwn] = useState(0);
  const at = Math.min(pages.length - 1, Math.max(0, page ?? own));
  const turn = (to: number) => {
    setOwn(to);
    onPage?.(to);
  };
  return (
    <Cover className={className}>
      {title && (
        <header>
          <h2>{title}</h2>
        </header>
      )}
      <div key={at} tabIndex={0} role="group" aria-label={t(`第 ${at + 1} 页`, `Page ${at + 1}`)}>
        {pages[at]}
      </div>
      {pages.length > 1 && (
        <footer>
          <IconButton size="small" icon="back" label={t("上一页", "Previous page")} disabled={at === 0} onClick={() => turn(at - 1)} />
          <span aria-live="polite">
            {t(`第 ${formatNumber(at + 1)} 页，共 ${formatNumber(pages.length)} 页`, `Page ${formatNumber(at + 1)} of ${formatNumber(pages.length)}`)}
          </span>
          <IconButton size="small" icon="chevronRight" label={t("下一页", "Next page")} disabled={at === pages.length - 1} onClick={() => turn(at + 1)} />
        </footer>
      )}
    </Cover>
  );
}
