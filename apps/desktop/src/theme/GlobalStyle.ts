import { createGlobalStyle } from "styled-components";

/**
 * 只剩旧部件（`src/components/ui/`）还在用的几个尺寸。底子和颜色都在 `base.css`，旧部件删掉时这个文件一起删。
 *
 * Only what the old parts still read. Everything else is in `base.css`; this goes when they go.
 */
export const GlobalStyle = createGlobalStyle`
  :root {
    --shadow: none;
    --gap: ${({ theme }) => theme.layout.gap}px;
    --inset: ${({ theme }) => theme.layout.inset}px;
    --row: ${({ theme }) => theme.layout.row}px;
    --header: ${({ theme }) => theme.layout.header}px;
  }

  @media (max-width: 899px) {
    :root {
      --gap: 8px;
      --inset: 10px;
      --header: 36px;
    }
  }
`;
