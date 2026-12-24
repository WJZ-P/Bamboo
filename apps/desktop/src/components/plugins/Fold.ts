import styled from "styled-components";

import { focusRing } from "../../theme/mixins";

/** 插件详情里点开才看的一段。 / A section of the plugin detail that opens on demand. */
export const Fold = styled.details`
  font-size: 14px;
  line-height: 21px;
  summary {
    cursor: pointer;
    color: ${({ theme }) => theme.color.green};
    padding-block: 5px;
    ${focusRing}
  }
  summary span, p { color: ${({ theme }) => theme.color.textDim}; }
`;
