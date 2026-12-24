import styled, { keyframes } from "styled-components";

import { wordmark } from "../../art/wordmark";
import { media } from "../../ui";

const boing = keyframes`
  50% { transform: rotate(-12deg) scale(1.16); }
`;

const Mark = styled.div`
  position: relative;
  width: fit-content;
  max-width: calc(100% - 40px);
  margin: 14px 0 26px;

  & > img {
    max-width: 100%;
    height: auto;
  }

  /* 标题画面上那句黄字。 / The yellow splash of the title screen. */
  & > span {
    position: absolute;
    right: -58px;
    bottom: -12px;
    color: #ffff55;
    font-size: var(--big);
    line-height: 32px;
    white-space: nowrap;
    transform: rotate(-12deg);
  }

  ${media.mouse} {
    &:hover > span {
      animation: ${boing} 320ms var(--out);
    }
  }

  ${media.phone} {
    margin: 4px 0 18px;
    & > span {
      right: -24px;
    }
  }
`;

export function Logo({ splash }: { splash: string }) {
  const { url, width, height } = wordmark();
  return (
    <Mark aria-hidden>
      <img src={url} width={width * 2} height={height * 2} alt="" draggable={false} />
      <span>{splash}</span>
    </Mark>
  );
}
