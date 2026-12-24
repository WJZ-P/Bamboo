import { useId, useState } from "react";
import styled from "styled-components";

import { Item } from "../../art/Pix";
import { wellSurface } from "../../theme/mixins";
import { Button, DialogHeader, Modal } from "../ui";
import { BackupList } from "../world/BackupList";

const OpenButton = styled(Button)`
  padding-inline: 5px;
`;

const Body = styled.div`
  ${wellSurface}
  min-height: 0;
  padding: 12px;
  overflow-y: auto;
  background: ${({ theme }) => theme.color.screenSolid};
  color: ${({ theme }) => theme.color.text};
`;

/** 总览上的「备份」：和世界页的「备份」是同一份东西，放在窗口里。 */
export function WorldBackups() {
  const heading = useId();
  const [open, setOpen] = useState(false);
  const close = () => setOpen(false);
  return (
    <>
      <OpenButton type="button" $size="small" aria-haspopup="dialog" title="世界备份" onClick={() => setOpen(true)}>备份</OpenButton>
      {open && (
        <Modal labelledBy={heading} width={760} onClose={close}>
          <DialogHeader id={heading} icon={<Item name="chest" />} title="世界备份" onClose={close} />
          <Body><BackupList /></Body>
        </Modal>
      )}
    </>
  );
}
