import { useEffect, useId, useRef, useState } from "react";
import styled from "styled-components";

import { createBackup, listBackups, verifyBackup, type BackupInfo } from "../../api/bamboo";
import { Glyph, Item } from "../../art/Pix";
import { copyText } from "../../lib/format";
import { useServer } from "../../state/ServerContext";
import { errorText } from "../../state/toastStore";
import { wellSurface } from "../../theme/mixins";
import { Button, Modal } from "../ui";

const OpenButton = styled(Button)`
  padding-inline: 5px;
`;

const Header = styled.header`
  display: flex;
  align-items: center;
  gap: 8px;
  margin-bottom: var(--gap);
  h2 { font-size: 22px; line-height: 30px; margin-right: auto; }
`;

const Body = styled.div`
  display: flex;
  flex-direction: column;
  gap: 10px;
  min-height: 0;
  overflow-y: auto;
  overflow-wrap: anywhere;
  line-height: 1.5;
  & > * { flex: none; }
  code { font-family: inherit; user-select: text; }
  & > [role="alert"] { color: #861c16; user-select: text; }
  [role="status"] { color: #184d13; }
`;

const Controls = styled.div`
  display: flex;
  flex-wrap: wrap;
  gap: 8px;
  button { flex: 1; padding-inline: 8px; }
`;

const History = styled.section`
  ${wellSurface}
  background: ${({ theme }) => theme.color.screenSolid};
  color: ${({ theme }) => theme.color.text};
  padding: 10px 12px;
  h3 { color: ${({ theme }) => theme.color.green}; font-size: 16px; }
  ul { list-style: none; padding: 0; margin: 0; }
  li { border-top: 2px solid ${({ theme }) => theme.color.rule}; margin-top: 10px; padding-top: 8px; }
  p { margin: 6px 0; color: ${({ theme }) => theme.color.textDim}; }
  p[role="status"] { color: ${({ theme }) => theme.color.green}; }
  p[role="alert"] { color: ${({ theme }) => theme.color.red}; }
`;

const Metadata = styled.div`
  display: flex;
  gap: 2px 14px;
  flex-wrap: wrap;
  align-items: baseline;
  span { margin-right: auto; }
  time, small { font-size: 14px; color: ${({ theme }) => theme.color.textDim}; }
`;

const FileRow = styled.div`
  display: flex;
  align-items: center;
  gap: 10px;
  margin-top: 4px;
  code { min-width: 0; flex: 1; font-size: 14px; word-break: break-all; text-wrap: balance; }
  button { padding-inline: 8px; }
  @media (max-width: 540px) {
    flex-wrap: wrap;
    gap: 6px;
    code { flex-basis: 100%; }
    button { flex: 1; }
  }
`;

const dateFormat = new Intl.DateTimeFormat("zh-CN", {
  year: "numeric", month: "2-digit", day: "2-digit",
  hour: "2-digit", minute: "2-digit", second: "2-digit", hour12: false,
});

function fileSize(bytes: number) {
  const units = ["B", "KiB", "MiB", "GiB", "TiB"];
  let unit = 0;
  while (bytes >= 1024 && unit < units.length - 1) {
    bytes /= 1024;
    unit++;
  }
  return `${Number(bytes.toFixed(2))} ${units[unit]}`;
}

type Check = { name: string; status: "working" | "ok" | "error"; message: string };

function BackupFile({ file, check, onVerify }: {
  file: BackupInfo;
  check: Check | null;
  onVerify: (name: string) => void;
}) {
  const [copied, setCopied] = useState<boolean | null>(null);
  const date = new Date(file.createdAtMs);
  const own = check?.name === file.name ? check : null;
  return (
    <li>
      <Metadata>
        <span>{file.world}</span>
        <time dateTime={date.toISOString()}>{dateFormat.format(date)}</time>
        <small title={`${file.size} 字节`}>{fileSize(file.size)}</small>
      </Metadata>
      <FileRow>
        <code>{file.name}</code>
        <Button type="button" $size="small" aria-label={`校验备份：${file.name}`}
          disabled={check?.status === "working"} onClick={() => onVerify(file.name)}>
          {own?.status === "working" ? "校验中…" : "校验"}
        </Button>
        <Button type="button" $size="small" aria-label={`复制文件名：${file.name}`}
          onClick={async () => setCopied(await copyText(file.name))}>
          <Glyph name={copied ? "check" : "copy"} />{copied ? "已复制" : "复制"}
        </Button>
      </FileRow>
      {own && <p role={own.status === "error" ? "alert" : "status"}>{own.message}</p>}
      {copied === false && <p role="alert">复制失败，请选中文件名手动复制。</p>}
    </li>
  );
}

/** Reads only on open/refresh. Creation is always an explicit action against the saved world. */
export function WorldBackups() {
  const { phase, settings } = useServer();
  const heading = useId();
  const [open, setOpen] = useState(false);
  const [revision, setRevision] = useState(0);
  const [files, setFiles] = useState<BackupInfo[] | null>(null);
  const [error, setError] = useState("");
  const [created, setCreated] = useState("");
  const [creating, setCreating] = useState(false);
  const [check, setCheck] = useState<Check | null>(null);
  const writing = useRef(false);
  const stopped = phase === "stopped";

  useEffect(() => {
    if (!open) return;
    let active = true;
    void listBackups().then(result => {
      if (active) setFiles([...result].sort((a, b) => b.createdAtMs - a.createdAtMs).slice(0, 50));
    }, reason => {
      if (active) setError(`读取备份列表失败：${errorText(reason)}`);
    });
    return () => { active = false; };
  }, [open, revision]);

  const refresh = () => {
    if (writing.current) return;
    setOpen(true);
    setFiles(null);
    setCheck(current => current?.status === "working" ? current : null);
    setCreated("");
    setError("");
    setRevision(n => n + 1);
  };

  const verify = async (name: string) => {
    if (check?.status === "working") return;
    setCheck({ name, status: "working", message: "正在逐个读取文件，不会解压到磁盘。" });
    try {
      const result = await verifyBackup(name);
      setCheck({ name, status: "ok",
        message: `ZIP 校验通过 · ${result.files} 个文件 · 解压后 ${fileSize(result.uncompressedBytes)}` });
    } catch (reason) {
      setCheck({ name, status: "error", message: `校验失败：${errorText(reason)}` });
    }
  };

  const create = async () => {
    if (!stopped || !settings || !files || writing.current) return;
    writing.current = true;
    setCreating(true);
    setError("");
    setCreated("");
    try {
      const file = await createBackup(settings.levelName);
      setFiles([file, ...files.filter(old => old.name !== file.name)].slice(0, 50));
      setCreated(file.world);
    } catch (reason) {
      setError(`创建备份失败：${errorText(reason)}`);
    } finally {
      writing.current = false;
      setCreating(false);
    }
  };

  const close = () => { if (!writing.current) setOpen(false); };
  return (
    <>
      <OpenButton type="button" $size="small" aria-haspopup="dialog" title="世界备份" onClick={refresh}>备份</OpenButton>
      {open && (
        <Modal labelledBy={heading} onClose={close}>
          <Header>
            <Item name="folder" />
            <h2 id={heading}>世界备份</h2>
            <Button type="button" $size="small" aria-label="关闭世界备份" disabled={creating} onClick={close}>关闭</Button>
          </Header>
          <Body>
            <p>
              只备份已保存的配置中指定的世界{settings && <>「<code>{settings.levelName}</code>」</>}。
              文件保存在服务器目录的 <code>backups/</code> 下，插件数据和服务器设置请另行备份。
            </p>
            {!stopped && <p>运行中会按设置自动备份，也可查看和校验已有备份。手动创建请先停止服务器。</p>}
            {stopped && <p>世界越大，备份需要的时间越长，请耐心等待。</p>}
            <Controls>
              <Button type="button" disabled={creating || (!files && !error)} onClick={refresh}>刷新列表</Button>
              <Button type="button" $variant="bamboo" disabled={!stopped || !settings || !files || creating}
                onClick={() => void create()}>
                {creating ? "正在备份…" : "创建备份"}
              </Button>
            </Controls>
            {error && <p role="alert">{error}</p>}
            {creating && <p role="status">正在写入备份，请保持面板打开。</p>}
            {created && <p role="status">已创建「{created}」的备份。</p>}
            {(!error || files) && <History aria-busy={!files}>
              <h3>最近备份</h3>
              {!files && !error && <p>正在读取备份列表…</p>}
              {files?.length === 0 && <p>还没有世界备份。</p>}
              {files && files.length > 0 && (
                <ul>{files.map(file =>
                  <BackupFile key={file.name} file={file} check={check} onVerify={verify} />)}</ul>
              )}
            </History>}
          </Body>
        </Modal>
      )}
    </>
  );
}
