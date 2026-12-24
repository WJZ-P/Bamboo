import styled from "styled-components";

/** 标题里的玩家名。名字可能是从右往左写的，用 `bdi` 隔开，免得把前后的字也带着倒过来。 */
export const Name = styled.bdi`
  color: #214b1c;
`;

/** 玩家相关弹窗共用的表单排版。 */
export const DialogForm = styled.form`
  display: grid;
  grid-template-columns: minmax(0, 1fr);
  gap: 12px;
  min-height: 0;
  overflow-y: auto;
  overflow-wrap: anywhere;
  line-height: 1.5;

  header, footer, label { display: flex; gap: 10px; align-items: center; }
  h2 { display: flex; flex-wrap: wrap; column-gap: 10px; font-size: ${({ theme }) => theme.font.title}; line-height: 30px; }
  code { display: block; font-family: inherit; font-size: 14px; user-select: text; }
  @media (max-width: 460px) { code { font-size: 12px; } }
  label { justify-content: space-between; margin-bottom: 4px; }
  textarea { display: block; min-height: 80px; }
  & > [role="radiogroup"] { justify-self: start; }
  footer { justify-content: flex-end; flex-wrap: wrap; }
  [role="alert"] { color: #8a170d; }
`;
