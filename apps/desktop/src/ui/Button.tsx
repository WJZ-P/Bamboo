import type { AnchorHTMLAttributes, ButtonHTMLAttributes, CSSProperties, MouseEvent, ReactNode, Ref } from "react";
import styled, { css, keyframes } from "styled-components";

import { Icon, type IconName } from "./Icon";
import { media, pressable } from "./styles";

/** 主按钮一屏最多一个；危险的只用在真的要做那件事的最后一下；链接样的放在句子和表格里。 */
export type ButtonKind = "plain" | "go" | "bare" | "danger" | "link";
/** 多高。手机上、手指点的时候矮的一律变 44。 / Anything shorter grows to 44 for fingers. */
export type ButtonHeight = 32 | 36 | 44 | 56;

interface Look {
  /** 缺省 `plain`。 */
  kind?: ButtonKind;
  /** 缺省 32。弹窗、右栏里的用 36，开服页用 44 和 56。 */
  height?: ButtonHeight;
  icon?: IconName;
  /** 撑满一行。 */
  wide?: boolean;
}

export interface ButtonProps extends Look, Omit<ButtonHTMLAttributes<HTMLButtonElement>, "type"> {
  type?: "button" | "submit";
  /**
   * 正在做：按不动，但焦点还在，读屏也知道在忙。给 0 到 1 的数就是做到了几成。
   *
   * Working. It ignores presses yet keeps focus, and a number from 0 to 1 shows how far along it is.
   */
  busy?: boolean | number;
  ref?: Ref<HTMLButtonElement>;
  children?: ReactNode;
}

const run = keyframes`
  from { left: 0; }
  to { left: 70%; }
`;

const look = css<{ $wide?: boolean }>`
  position: relative;
  display: inline-flex;
  flex: none;
  align-items: center;
  justify-content: center;
  gap: 8px;
  ${({ $wide }) => $wide && "width: 100%;"}
  height: var(--height);
  padding: 0 14px;
  background: var(--raise);
  color: var(--text);
  font-weight: 500;
  white-space: nowrap;
  user-select: none;
  ${pressable}

  ${media.mouse} {
    &:hover:not(:disabled, [aria-disabled="true"]) {
      background: var(--lift);
    }
  }

  &:disabled,
  &[aria-disabled="true"] {
    color: var(--dim);
    cursor: default;
  }

  &[data-height="44"] {
    padding: 0 20px;
  }

  &[data-height="56"] {
    padding: 0 32px;
    font-size: 15px;
    font-weight: 600;
  }

  &[data-kind="go"] {
    background: var(--leaf);
    color: var(--on-leaf);
    ${media.mouse} {
      &:hover:not(:disabled, [aria-disabled="true"]) {
        background: color-mix(in srgb, var(--leaf), #fff 8%);
      }
    }
    &:disabled {
      background: var(--raise);
      color: var(--dim);
    }
  }

  &[data-kind="danger"] {
    background: var(--red);
    color: var(--on-red);
    ${media.mouse} {
      &:hover:not(:disabled, [aria-disabled="true"]) {
        background: color-mix(in srgb, var(--red), #000 12%);
      }
    }
    &:disabled {
      background: var(--raise);
      color: var(--dim);
    }
  }

  &[data-kind="bare"] {
    background: none;
    box-shadow: none;
    color: var(--dim);
    ${media.mouse} {
      &:hover:not(:disabled, [aria-disabled="true"]) {
        background: var(--raise);
        color: var(--text);
      }
    }
  }

  &[data-kind="link"] {
    height: auto;
    padding: 0;
    background: none;
    box-shadow: none;
    color: var(--sand);
    font-weight: inherit;
    text-align: left;
    ${media.mouse} {
      &:hover:not(:disabled, [aria-disabled="true"]) {
        background: none;
        text-decoration: underline;
        text-underline-offset: 3px;
      }
    }
  }

  ${media.touch} {
    &:not([data-kind="link"]) {
      min-height: 44px;
    }
    /* 字还在原来的位置，能点的地方上下各多出 11 像素。 */
    &[data-kind="link"] {
      margin: -11px 0;
      padding: 11px 0;
    }
  }

  /* 忙的时候底边那一道来回走；知道做到几成就填到几成。 */
  &[aria-busy="true"]::after {
    content: "";
    position: absolute;
    bottom: 0;
    left: 0;
    width: 30%;
    height: calc(var(--dot) * 1.5);
    background: currentColor;
    animation: ${run} 900ms steps(14) infinite alternate;
  }

  &[data-part]::after {
    width: calc(var(--part) * 100%);
    animation: none;
  }
`;

const Base = styled.button<{ $wide?: boolean }>`
  ${look}
`;

const Anchor = styled.a<{ $wide?: boolean }>`
  ${look}
`;

const sizes = (height: ButtonHeight, style?: CSSProperties) =>
  ({ "--height": `${height}px`, ...style }) as CSSProperties;

export function Button({
  kind = "plain",
  height = 32,
  icon,
  wide,
  busy = false,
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
      {...rest}
      type={type}
      data-kind={kind}
      data-height={height}
      data-part={part === undefined ? undefined : ""}
      $wide={wide}
      aria-busy={working || undefined}
      aria-disabled={working || undefined}
      style={{ ...sizes(height, style), ...(part === undefined ? null : { "--part": part }) } as CSSProperties}
      onClick={
        working
          ? (event: MouseEvent) => {
              // 忙的时候按提交也不能真的提交。 / A busy submit button must not submit.
              event.preventDefault();
              event.stopPropagation();
            }
          : onClick
      }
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

const Square = styled(Button)`
  width: var(--height);
  padding: 0;
  ${media.touch} {
    min-width: 44px;
  }
`;

/** 只有一个图标的方按钮，缺省是平的。 */
export function IconButton({ icon, label, kind = "bare", ...rest }: IconButtonProps) {
  return <Square {...rest} kind={kind} icon={icon} aria-label={label} title={rest.title ?? label} />;
}

export interface LinkProps extends Look, AnchorHTMLAttributes<HTMLAnchorElement> {
  ref?: Ref<HTMLAnchorElement>;
  children?: ReactNode;
}

/**
 * 去别的地方用它，不用按钮：地址在 `href` 里，能中键打开、能复制。缺省是链接样，也能像按钮。
 *
 * For going somewhere. The address is a real `href`, so it can be copied or opened in a new tab.
 */
export function Link({ kind = "link", height = 32, icon, wide, style, children, ...rest }: LinkProps) {
  return (
    <Anchor {...rest} data-kind={kind} data-height={height} $wide={wide} style={sizes(height, style)}>
      {icon && <Icon name={icon} />}
      {children}
    </Anchor>
  );
}
