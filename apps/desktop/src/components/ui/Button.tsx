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
 * 悬停时描边变亮（不做过渡，和游戏里一样干脆），按下时整体下沉 2px、斜面反过来。
 *
 * A block-game button: textured face, black outline and a bevel with a thicker bottom
 * edge. Hover lights the outline instantly; pressing sinks it 2px and flips the bevel.
 */
export const Button = styled.button<ButtonProps>`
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
  background-image: var(--tex-${({ $variant = "stone" }) => $variant});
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

  /* 不能点的按钮：面压暗、字变灰、去掉投影，和游戏里灰掉的按钮一样。 */
  &:disabled {
    color: #dedee4;
    text-shadow: none;
    cursor: not-allowed;
    filter: saturate(0.3) brightness(0.76);
  }

  @media (prefers-reduced-motion: no-preference) {
    transition: transform ${({ theme }) => theme.motion.press}ms ${({ theme }) => theme.motion.ease};

    @media (hover: hover) {
      &:hover:not(:disabled) { transform: translateY(-2px); }
    }
    &:active:not(:disabled) { transform: translateY(2px); }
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
`;
