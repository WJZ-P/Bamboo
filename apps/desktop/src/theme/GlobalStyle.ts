import { createGlobalStyle } from "styled-components";

import fusionPixelUrl from "../assets/fonts/fusion-pixel-12px-proportional-zh_hans.otf.woff2?url";
import zeroUrl from "../assets/fonts/zero.ttf?url";

export const GlobalStyle = createGlobalStyle`
  @font-face {
    font-family: "Fusion Pixel";
    src: url(${fusionPixelUrl}) format("woff2");
    font-display: swap;
  }

  /* 只换「0」：原来的中间有斜杠，正文大小时和「8」分不清。见 scripts/make-zero.mjs。 / Only the zero. */
  @font-face {
    font-family: "Fusion Pixel";
    src: url(${zeroUrl}) format("truetype");
    font-display: swap;
    unicode-range: U+30;
  }

  *, *::before, *::after {
    box-sizing: border-box;
  }

  :root {
    color-scheme: ${({ theme }) => theme.light ? "light" : "dark"};
    --shadow: ${({theme})=>theme.light ? "none" : "2px 2px 0 rgba(0,0,0,0.75)"};
    --gap: ${({ theme }) => theme.layout.gap}px;
    --inset: ${({ theme }) => theme.layout.inset}px;
    --row: ${({ theme }) => theme.layout.row}px;
    --header: ${({ theme }) => theme.layout.header}px;
  }

  html, body, #root {
    height: 100%;
    margin: 0;
  }

  @media (max-width: 899px) {
    :root {
      --gap: 8px;
      --inset: 10px;
      --header: 36px;
    }
    body { height: 100dvh; }
  }

  /* 横屏或弹出键盘时可上下滚动，登录页保留自己的紧凑布局。 */
  @media (max-height: 579px) {
    html { overflow: auto; }
    body:has(#root > div) { height: 580px; }
  }

  body {
    overflow: hidden;
    background: ${({ theme }) => theme.color.void};
    color: ${({ theme }) => theme.color.text};
    font-family: ${({ theme }) => theme.font.family};
    font-size: ${({ theme }) => theme.font.body};
    line-height: var(--row);
    font-variant-numeric: tabular-nums;
    image-rendering: pixelated;
    -webkit-font-smoothing: none;
    font-smooth: never;
    text-rendering: optimizeSpeed;
    user-select: none;
    cursor: default;
  }

  button, input, select, textarea {
    font: inherit;
    font-variant-numeric: tabular-nums;
    color: inherit;
  }

  button {
    cursor: pointer;
  }

  img, canvas, svg {
    image-rendering: pixelated;
  }

  h1, h2, h3, p {
    margin: 0;
    font-weight: 400;
  }

  ::selection {
    background: ${({ theme }) => theme.color.bamboo.face};
    color: #ffffff;
  }

  ::-webkit-scrollbar {
    width: 12px;
    height: 12px;
  }

  ::-webkit-scrollbar-track {
    background: rgba(0, 0, 0, 0.4);
    box-shadow: inset 2px 0 0 0 rgba(0, 0, 0, 0.5);
  }

  ::-webkit-scrollbar-thumb {
    border: 2px solid ${({ theme }) => theme.color.ink};
    background: ${({ theme }) => theme.color.stone.face};
    box-shadow:
      inset 2px 2px 0 0 ${({ theme }) => theme.color.stone.light},
      inset -2px -2px 0 0 ${({ theme }) => theme.color.stone.dark};
  }

  ::-webkit-scrollbar-thumb:hover {
    background: #858585;
  }

  ::-webkit-scrollbar-corner {
    background: transparent;
  }
`;
