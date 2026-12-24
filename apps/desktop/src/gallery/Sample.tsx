import type { ReactNode } from "react";
import styled from "styled-components";

import { Window } from "../ui";

const Case = styled.div`
  display: grid;
  gap: 6px;
  min-width: 0;

  & + & {
    margin-top: 14px;
  }

  & > small {
    color: var(--dim);
    font-size: var(--tiny);
    line-height: 18px;
  }

  & > div {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 10px;
    min-width: 0;
  }

  & > div > * {
    max-width: 100%;
  }

  .wide {
    flex: 1 1 100%;
    min-width: 0;
  }
`;

/** 样张里的一条：上面一行小字写是什么样子，底下摆出来。 */
export const Sample = ({ name, children }: { name: string; children: ReactNode }) => (
  <Case>
    <small>{name}</small>
    <div>{children}</div>
  </Case>
);

const Anchored = styled.div`
  min-width: 0;
  scroll-margin-top: 12px;

  &[data-wide] {
    grid-column: 1 / -1;
  }
`;

export const Group = ({ id, title, wide, children }: { id: string; title: string; wide?: boolean; children: ReactNode }) => (
  <Anchored id={id} data-wide={wide ? "" : undefined}>
    <Window title={title}>{children}</Window>
  </Anchored>
);

/** 键盘走到时的样子，样张里直接画出来。 */
export const Focused = styled.span`
  display: inline-flex;
  outline: 2px solid var(--focus);
  outline-offset: 2px;
`;
