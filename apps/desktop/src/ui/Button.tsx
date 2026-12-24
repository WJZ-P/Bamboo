import type { AnchorHTMLAttributes, ButtonHTMLAttributes, CSSProperties, MouseEvent, ReactNode, Ref } from "react";
import styled, { css, keyframes } from "styled-components";

import { type Dust, pressed } from "./effects";
import { Icon, type IconName } from "./Icon";
import { media, nudge, onDark, refuse, tiled } from "./styles";
import { tip, type TipBody } from "./Tip";

/**
 * 石头是平常的；竹子是主要的那一个，一屏只有一个；木板是次要但常用的；红石是危险的；`bare` 没有底，
 * `link` 放在句子里。
 *
 * Stone is ordinary, bamboo the one main action on a screen, plank secondary, redstone dangerous.
 */
export type ButtonTone = "stone" | "bamboo" | "plank" | "redstone" | "bare" | "link";
/** 高 34、44、60。手机上、手指点的时候矮的一律变 44。 / Small ones grow to 44 for fingers. */
export type ButtonSize = "small" | "normal" | "big";

interface Look {
  /** 缺省 `stone`。 */
  tone?: ButtonTone;
  /** 缺省 `normal`。 */
  size?: ButtonSize;
  icon?: IconName;
  /** 撑满一行。 */
  wide?: boolean;
  /** 鼠标放上去看的说明。 */
  hint?: TipBody;
}

export interface ButtonProps extends Look, Omit<ButtonHTMLAttributes<HTMLButtonElement>, "type" | "title"> {
  type?: "button" | "submit";
  /**
   * 正在做：按不动，但焦点还在，读屏也知道在忙。给 0 到 1 的数就是做到了几成。
   *
   * Working. It ignores presses yet keeps focus, and a number from 0 to 1 shows how far along it is.
   */
  busy?: boolean | number;
  /** 刚才没做成：红边，晃一下。 / The last try failed. */
  invalid?: boolean;
  /** 选中的那个：一排里挑一个时用。 */
  pressed?: boolean;
  ref?: Ref<HTMLButtonElement>;
  children?: ReactNode;
}

const run = keyframes`
  from { transform: translateX(0); }
  to { transform: translateX(233%); }
`;

/** 能按的一块方块：材质面、黑描边、厚底边。别的部件（下拉、折叠）也用它。 */
export const blockLook = css`
  position: relative;
  display: inline-flex;
  flex: none;
  align-items: center;
  justify-content: center;
  gap: 10px;
  max-width: 100%;
  min-height: 44px;
  padding: 0 18px 4px;
  overflow: hidden;
  border: 2px solid #000000;
  background-color: #6f6f6f;
  ${tiled("stone")}
  ${onDark}
  box-shadow:
    inset 2px 2px 0 rgb(255 255 255 / 0.45),
    inset -2px -6px 0 rgb(0 0 0 / 0.45),
    0 4px 0 rgb(0 0 0 / 0.4);
  white-space: nowrap;
  user-select: none;
  transition: transform 120ms var(--out), filter 120ms;

  & > svg,
  & > img {
    pointer-events: none;
  }

  /* 悬停时斜着扫过去的一道光。 */
  &::after {
    content: "";
    position: absolute;
    inset: 0;
    background: linear-gradient(110deg, transparent 42%, rgb(255 255 255 / 0.42) 42% 48%, transparent 48% 52%, rgb(255 255 255 / 0.28) 52% 55%, transparent 55%);
    transform: translateX(-100%);
    pointer-events: none;
  }

  ${media.mouse} {
    &:hover:not(:disabled, [aria-disabled="true"]) {
      border-color: #ffffff;
      transform: translateY(-2px);
      filter: brightness(1.14);

      &::after {
        transform: translateX(100%);
        transition: transform 320ms steps(14);
      }

      & > svg,
      & > img {
        animation: ${nudge} 300ms var(--back);
      }
    }
  }

  &:active:not(:disabled, [aria-disabled="true"]) {
    transform: translateY(4px);
    filter: brightness(0.94);
    box-shadow:
      inset 2px 4px 0 rgb(0 0 0 / 0.45),
      inset -2px -2px 0 rgb(255 255 255 / 0.2);
    transition-duration: 60ms;
  }

  &:disabled {
    color: #d0d0d6;
    filter: saturate(0.2) brightness(0.72);
  }
`;

const look = css<{ $wide?: boolean }>`
  ${blockLook}
  ${({ $wide }) => $wide && "width: 100%;"}

  &[data-tone="bamboo"] {
    background-color: #3f8f27;
    background-image: var(--tex-bamboo);
  }

  &[data-tone="redstone"] {
    background-color: #b3271d;
    background-image: var(--tex-redstone);
  }

  &[data-tone="plank"] {
    background-color: #a37f47;
    background-image: var(--tex-plank);
  }

  &[data-size="small"] {
    gap: 8px;
    min-height: 34px;
    padding: 0 10px 4px;
    box-shadow:
      inset 2px 2px 0 rgb(255 255 255 / 0.45),
      inset -2px -4px 0 rgb(0 0 0 / 0.45),
      0 2px 0 rgb(0 0 0 / 0.4);
  }

  &[data-size="big"] {
    min-height: 60px;
    padding: 0 28px 6px;
    font-size: var(--big);
    line-height: 32px;
    white-space: normal;
  }

  &[data-square] {
    width: 44px;
    padding: 0 0 4px;
    &[data-size="small"] {
      width: 34px;
    }
    &[data-size="big"] {
      width: 60px;
    }
  }

  ${media.touch} {
    &[data-size="small"] {
      min-height: 44px;
    }
    &[data-square][data-size="small"] {
      width: 44px;
    }
  }

  ${media.phone} {
    &[data-size="big"] {
      min-height: 52px;
      padding: 0 16px 6px;
    }
  }

  /* 一排里选中的那个：白框。 */
  &[aria-pressed="true"] {
    border-color: #ffffff;
    filter: brightness(1.1);
  }

  &[data-invalid] {
    border-color: #ff5a4a;
    animation: ${refuse} 300ms steps(6);
  }

  &[data-tone="bare"] {
    border-color: transparent;
    background: none;
    box-shadow: none;
    ${media.mouse} {
      &:hover:not(:disabled, [aria-disabled="true"]) {
        background: rgb(255 255 255 / 0.14);
      }
    }
    &:active:not(:disabled, [aria-disabled="true"]) {
      background: rgb(0 0 0 / 0.3);
      box-shadow: none;
    }
  }

  &[data-tone="link"] {
    display: inline;
    min-height: 0;
    padding: 0;
    overflow: visible;
    border: 0;
    background: none;
    box-shadow: none;
    font-size: inherit;
    text-align: start;
    text-decoration: underline;
    text-decoration-thickness: 2px;
    text-underline-offset: 4px;
    white-space: normal;

    &::after {
      display: none;
    }

    ${media.mouse} {
      &:hover:not(:disabled, [aria-disabled="true"]) {
        color: #ffff55;
        transform: none;
      }
    }

    &:active:not(:disabled, [aria-disabled="true"]) {
      box-shadow: none;
      transform: translateY(2px);
    }

    /* 字还在原来的位置，能点的地方上下各多出 10 像素。 */
    ${media.touch} {
      padding: 10px 0;
    }
  }

  &[aria-disabled="true"] {
    cursor: progress;
  }

  /* 忙的时候底下一小段来回走；知道做到几成就填到几成。 */
  &[aria-busy="true"]::before {
    content: "";
    position: absolute;
    bottom: 0;
    left: 0;
    width: 30%;
    height: 6px;
    background: #80ff20;
    box-shadow: inset 0 2px 0 #c8ff8f, inset 0 -2px 0 #4f9a10;
    animation: ${run} 900ms steps(14) infinite alternate;
  }

  &[data-part]::before {
    width: 100%;
    transform: scaleX(var(--part));
    transform-origin: 0 0;
    animation: none;
  }
`;

const Base = styled.button<{ $wide?: boolean }>`
  ${look}
`;

const Anchor = styled.a<{ $wide?: boolean }>`
  ${look}
`;

const DUSTS: Record<ButtonTone, Dust> = {
  stone: "stone", bamboo: "bamboo", plank: "plank", redstone: "redstone", bare: "stone", link: "stone",
};

export function Button({
  tone = "stone",
  size = "normal",
  icon,
  wide,
  hint,
  busy = false,
  invalid,
  pressed: chosen,
  type = "button",
  style,
  onClick,
  children,
  ...rest
}: ButtonProps) {
  const working = busy !== false;
  const part = typeof busy === "number" ? Math.min(1, Math.max(0, busy)) : undefined;
  return (
    <Base
      {...tip(hint)}
      {...rest}
      type={type}
      data-tone={tone}
      data-size={size}
      data-part={part === undefined ? undefined : ""}
      data-invalid={invalid ? "" : undefined}
      $wide={wide}
      aria-pressed={chosen}
      aria-busy={working || undefined}
      aria-disabled={working || undefined}
      style={{ ...style, ...(part === undefined ? null : { "--part": part }) } as CSSProperties}
      onClick={(event: MouseEvent<HTMLButtonElement>) => {
        if (working) {
          // 忙的时候按提交也不能真的提交。 / A busy submit button must not submit.
          event.preventDefault();
          event.stopPropagation();
          return;
        }
        if (tone !== "link") pressed(event, DUSTS[tone], { count: tone === "bare" ? 0 : size === "small" ? 7 : 12 });
        onClick?.(event);
      }}
    >
      {icon && <Icon name={icon} />}
      {children}
    </Base>
  );
}

export interface IconButtonProps extends Omit<ButtonProps, "children" | "icon" | "wide" | "aria-label"> {
  icon: IconName;
  /** 没有字，所以名字一定要给：读屏念它，悬停也显示它。 / Read aloud and shown on hover. */
  label: string;
}

/** 只有一个图标的方按钮。 */
export function IconButton({ icon, label, hint, ...rest }: IconButtonProps) {
  return <Button {...rest} {...{ "data-square": "" }} icon={icon} aria-label={label} hint={hint ?? label} />;
}

export interface LinkProps extends Look, Omit<AnchorHTMLAttributes<HTMLAnchorElement>, "title"> {
  ref?: Ref<HTMLAnchorElement>;
  children?: ReactNode;
}

/**
 * 去别的地方用它，不用按钮：地址在 `href` 里，能中键打开、能复制。缺省是句子里的链接，也能像按钮。
 *
 * For going somewhere. The address is a real `href`, so it can be copied or opened in a new tab.
 */
export function Link({ tone = "link", size = "normal", icon, wide, hint, children, onClick, ...rest }: LinkProps) {
  return (
    <Anchor
      {...tip(hint)}
      {...rest}
      data-tone={tone}
      data-size={size}
      $wide={wide}
      onClick={(event) => {
        if (tone !== "link") pressed(event, DUSTS[tone]);
        onClick?.(event);
      }}
    >
      {icon && <Icon name={icon} />}
      {children}
    </Anchor>
  );
}
