import type { ReactNode } from "react";
import styled from "styled-components";

import { media } from "../ui";

/** 样张里的一组：左边写是什么样子，右边摆出来。 */
const Line = styled.div`
  display: grid;
  grid-template-columns: 88px minmax(0, 1fr);
  gap: 8px 12px;
  padding: 10px 0;

  & > span {
    color: var(--dim);
    font-size: 13px;
    line-height: 32px;
  }

  & > div {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 12px;
    min-width: 0;
  }

  ${media.phone} {
    grid-template-columns: minmax(0, 1fr);
    gap: 0;
  }
`;

export const Sample = ({ name, children }: { name: string; children: ReactNode }) => (
  <Line>
    <span>{name}</span>
    <div>{children}</div>
  </Line>
);

const Box = styled.section`
  scroll-margin-top: 64px;
  padding: 24px var(--edge);
  border-top: 2px solid var(--deep);

  & > h2 {
    margin-bottom: 8px;
    font-size: 20px;
    line-height: 28px;
  }
`;

export const Group = ({ id, title, children }: { id: string; title: string; children: ReactNode }) => (
  <Box id={id} aria-labelledby={`${id}-title`}>
    <h2 id={`${id}-title`}>{title}</h2>
    {children}
  </Box>
);

/** 键盘走到时的样子，样张里直接画出来。 */
export const Focused = styled.span`
  display: inline-flex;
  outline: 2px solid var(--sand);
  outline-offset: 2px;
`;

/** 固定多宽，看放不下时怎么办。 */
export const Narrow = styled.div<{ $width: number }>`
  width: min(${({ $width }) => $width}px, 100%);
  min-width: 0;
`;
