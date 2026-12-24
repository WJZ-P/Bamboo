import styled, { css } from "styled-components";

import { focusRing } from "../../theme/mixins";

export type ButtonVariant = "stone" | "bamboo" | "redstone";
type ButtonSize = "small" | "medium" | "large";

const SIZES = {
  small: css`
    height: 32px;
    padding: 0 10px 2px;
    gap: 6px;
    @media (pointer: coarse) { height: 40px; }
  `,
  medium: css`
    height: 40px;
    padding: 0 16px 2px;
    gap: 8px;
  `,
  large: css`
    height: 60px;
    padding: 0 28px 4px;
    gap: 12px;
    font-size: ${({ theme }) => theme.font.title};
  `,
};

interface ButtonProps {
  $variant?: ButtonVariant;
  $size?: ButtonSize;
  /** 只放一个图标的方按钮。 */
  $square?: boolean;
}

/**
 * 方块游戏里的那种按钮：材质面、黑描边、上亮下暗的斜面，底边厚一些像有厚度。
 * 悬停时描边变亮（不做过渡，和游戏里一样干脆）、浮起 2px，图标跟着轻轻一跳；按下时马上沉 2px、
 * 斜面反过来，松手弹回去。
 *
 * A block-game button: textured face, black outline and a bevel with a thicker bottom edge. Hover
 * lights the outline, lifts it 2px and nudges the icon; pressing sinks it at once and flips the bevel.
 */
export const Button = styled.button<ButtonProps>`
  position: relative;
  display: inline-flex;
  flex: none;
  align-items: center;
  justify-content: center;
  ${({ $size = "medium" }) => SIZES[$size]}
  ${({ $square, $size = "medium" }) =>
    $square &&
    css`
      width: ${$size === "small" ? 32 : $size === "medium" ? 40 : 60}px;
      padding-right: 0;
      padding-left: 0;
      ${$size === "small" && css`@media (pointer: coarse) { width: 40px; }`}
    `}
  border: 2px solid ${({ theme }) => theme.color.ink};
  background-color: ${({ theme, $variant = "stone" }) => theme.color[$variant].face};
  /* 竹子的亮条上白字看不清，盖一层很淡的暗色。 / A faint shade keeps white text readable on bamboo. */
  background-image: ${({ $variant = "stone" }) => $variant === "bamboo" && "linear-gradient(rgba(0, 0, 0, 0.14), rgba(0, 0, 0, 0.14)), "}var(--tex-${({ $variant = "stone" }) => $variant});
  background-size: 32px 32px;
  box-shadow:
    inset 2px 2px 0 0 rgba(255, 255, 255, 0.34),
    inset -2px -4px 0 0 rgba(0, 0, 0, 0.42);
  color: ${({ theme, $variant = "stone" }) => theme.color[$variant].text};
  line-height: 1;
  text-shadow: 2px 2px 0 rgba(0, 0, 0, 0.6);
  white-space: nowrap;

  ${focusRing}

  /* 触屏点完手指离开后悬停样式会粘住，只给有鼠标的设备。 */
  @media (hover: hover) {
    &:hover:not(:disabled) { border-color: ${({ theme }) => theme.color.edge}; }
  }

  &:active:not(:disabled) {
    box-shadow:
      inset 2px 4px 0 0 rgba(0, 0, 0, 0.42),
      inset -2px -2px 0 0 rgba(255, 255, 255, 0.2);
  }

  /* 不能点的按钮：面压暗、字变灰、去掉投影，和游戏里灰掉的按钮一样。压暗的是面，字还读得清。 */
  &:disabled {
    background-image: linear-gradient(rgba(34, 34, 40, 0.62), rgba(34, 34, 40, 0.62)), var(--tex-${({ $variant = "stone" }) => $variant});
    color: #cfcfd6;
    text-shadow: none;
    cursor: not-allowed;
  }

  @media (prefers-reduced-motion: no-preference) {
    transition: transform ${({ theme }) => theme.motion.quick}ms ${({ theme }) => theme.motion.spring};
    & svg { transition: transform ${({ theme }) => theme.motion.quick}ms ${({ theme }) => theme.motion.spring}; }

    @media (hover: hover) {
      &:hover:not(:disabled) { transform: translateY(-2px); }
      &:hover:not(:disabled) svg { transform: scale(1.12); }
      /* 浮起来以后底下补上那一条，指针停在边上时不会来回跳。 / Fills the gap, so hovering the edge never flickers. */
      &:hover:not(:disabled)::after {
        content: "";
        position: absolute;
        inset: 100% 0 -6px;
      }
    }
    &:active:not(:disabled) {
      transform: translateY(2px);
      transition-duration: 40ms;
    }
    &:active:not(:disabled) svg { transform: scale(0.94); }
  }
`;

/** 不带材质的文字按钮，用在面板标题右边这种次要的地方。 */
export const LinkButton = styled.button`
  display: inline-flex;
  align-items: center;
  gap: 6px;
  padding: 2px 4px;
  border: 0;
  background: none;
  color: ${({ theme }) => theme.color.textDim};
  ${focusRing}
  @media (pointer: coarse) { min-height: 40px; }

  &:hover {
    color: ${({ theme }) => theme.color.gold};
  }

  /* 后面跟着的小箭头往前挪一点。 */
  @media (prefers-reduced-motion: no-preference) {
    & > svg:last-child { transition: transform ${({ theme }) => theme.motion.quick}ms ${({ theme }) => theme.motion.spring}; }
    &:hover > svg:last-child { transform: translateX(3px); }
    &:active > svg:last-child { transform: translateX(5px); }
  }
`;
