import { type FormEvent, type ReactNode, useId, useRef, useState, useSyncExternalStore } from "react";
import { createPortal } from "react-dom";
import styled, { keyframes } from "styled-components";

import { errorText, t } from "../i18n";
import { Button } from "./Button";
import { HoldButton } from "./HoldButton";
import { useLayer } from "./layers";
import { chestFace, scroll } from "./styles";

const fade = keyframes`
  from { opacity: 0; }
`;

const lid = keyframes`
  from { opacity: 0; transform: translateY(30px) scaleY(0.4); }
`;

const Veil = styled.div`
  position: fixed;
  inset: 0;
  z-index: 40;
  display: grid;
  place-items: center;
  padding: 12px;
  background: rgb(0 0 0 / 0.6);
  animation: ${fade} 150ms;
`;

const Chest = styled.div<{ $width: number }>`
  display: flex;
  flex-direction: column;
  width: min(${({ $width }) => $width}px, 100%);
  max-height: 100%;
  ${chestFace}
  transform-origin: 50% 100%;
  animation: ${lid} 240ms var(--back);

  &:focus-visible {
    outline: none;
  }

  /* 浅灰底上白字的链接看不清。 / White links vanish on light grey. */
  & :is(a, button)[data-tone="link"] {
    &, &:hover:not(:disabled, [aria-disabled="true"]) {
      color: #1b3a94;
      text-shadow: none;
    }
  }

  & > header {
    display: flex;
    flex: none;
    gap: 14px;
    align-items: center;
    padding: 18px 20px 0;
  }

  & > header h2 {
    overflow-wrap: anywhere;
  }

  & > header p {
    color: var(--dim);
    overflow-wrap: anywhere;
  }

  & > footer {
    display: flex;
    flex: none;
    flex-wrap: wrap;
    align-items: center;
    justify-content: flex-end;
    gap: 10px;
    padding: 18px 20px 24px;
  }
`;

/** 正文太长只滚它，标题和按钮一直看得到。上下多留一点，别把焦点圈裁掉。 */
const Body = styled.div`
  display: grid;
  flex: 0 1 auto;
  gap: 14px;
  min-height: 0;
  margin: 8px 4px 0;
  padding: 6px 16px 8px;
  overflow-wrap: anywhere;
  ${scroll}

  &:empty {
    display: none;
  }
`;

const Trouble = styled.p`
  flex: none;
  padding: 12px 20px 0;
  color: var(--bad);
  overflow-wrap: anywhere;
`;

export interface DialogProps {
  title: ReactNode;
  /** 标题左边放什么：谁的头像、一个图标。 */
  icon?: ReactNode;
  /** 标题底下的说明，读屏打开时会一起念。 */
  note?: ReactNode;
  onClose: () => void;
  children?: ReactNode;
  /** 底下靠右的一排按钮。最后一个是主要的。 */
  actions?: ReactNode;
  /** 没做成的原因，写在按钮上面。 */
  error?: ReactNode;
  /** 有它整个弹窗就是一张表单，回车提交。 */
  onSubmit?: () => void;
  /** 正在做不能中断的事：Esc、点外面都先不关。 */
  busy?: boolean;
  /** 最宽多少，缺省 480。 */
  width?: number;
}

/**
 * 弹窗只用来确认，或者填一两样东西。打开时焦点放在第一个要填的上，没有要填的就放在头一个按钮（取消）上，
 * 误按回车不会真的执行。
 *
 * For confirming, or filling in a field or two. With nothing to fill in, focus lands on the first
 * button, which is always the harmless one.
 */
export function Dialog({ title, icon, note, onClose, children, actions, error, onSubmit, busy, width = 480 }: DialogProps) {
  const id = useId();
  const box = useRef<HTMLDivElement>(null);
  const pressed = useRef(false);
  const close = () => !busy && onClose();
  useLayer(box, {
    modal: true,
    onClose: close,
    focus: (paper) => paper.querySelector<HTMLElement>("[data-autofocus], input:not(:disabled), textarea:not(:disabled)")
      ?? paper.querySelector<HTMLElement>("footer button:not(:disabled)"),
  });
  const submit = (event: FormEvent) => {
    event.preventDefault();
    if (!busy) onSubmit?.();
  };
  return createPortal(
    <Veil
      // 在里面按下、拖到外面松手（选字时常有）不算点外面。 / Dragging out of the box is not a click outside.
      onPointerDown={(event) => {
        pressed.current = event.target === event.currentTarget;
      }}
      onClick={(event) => {
        if (pressed.current && event.target === event.currentTarget) close();
      }}
    >
      <Chest
        ref={box}
        as={onSubmit ? "form" : "div"}
        {...(onSubmit && { onSubmit: submit, noValidate: true })}
        role="dialog"
        aria-modal="true"
        aria-labelledby={`${id}-title`}
        aria-describedby={note ? `${id}-note` : undefined}
        tabIndex={-1}
        $width={width}
      >
        <header>
          {icon}
          <div>
            <h2 id={`${id}-title`}>{title}</h2>
            {note && <p id={`${id}-note`}>{note}</p>}
          </div>
        </header>
        <Body>{children}</Body>
        {error && <Trouble role="alert">{error}</Trouble>}
        {actions && <footer>{actions}</footer>}
      </Chest>
    </Veil>,
    document.body,
  );
}

export interface ConfirmProps {
  title: ReactNode;
  icon?: ReactNode;
  note?: ReactNode;
  /** 做那件事的按钮写什么：动词，和标题里的一样；`danger` 的写上「按住」。 */
  confirm: ReactNode;
  cancel?: ReactNode;
  /** 做了收不回来的：按钮是红石，要按住裂满才算，回车提交也不行。 / Needs holding; Enter will not do. */
  danger?: boolean;
  /** 还没填好，先不能按。 */
  blocked?: boolean;
  /**
   * 给的是 `Promise` 就等它做完再关，等的时候按钮在忙；没做成把原因写在弹窗里，不关。
   *
   * A promise keeps the dialog open and busy; a rejection is shown in it instead of closing.
   */
  onConfirm: () => unknown;
  onClose: () => void;
  /** 取消和确认之间再放一个按钮。 */
  extra?: ReactNode;
  width?: number;
  children?: ReactNode;
}

/** 要人点头的弹窗：取消在左，做在右，焦点先在取消上（有要填的就在那上面）。 */
export function ConfirmDialog({
  title,
  icon,
  note,
  confirm,
  cancel = t("取消", "Cancel"),
  danger,
  blocked,
  onConfirm,
  onClose,
  extra,
  width,
  children,
}: ConfirmProps) {
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string>();
  const act = async () => {
    if (blocked) return;
    setError(undefined);
    try {
      const result = onConfirm();
      if (result instanceof Promise) {
        setBusy(true);
        await result;
      }
      onClose();
    } catch (reason) {
      setError(errorText(reason));
      setBusy(false);
    }
  };
  return (
    <Dialog
      title={title}
      icon={icon}
      note={note}
      width={width}
      busy={busy}
      error={error}
      onClose={onClose}
      onSubmit={danger ? undefined : () => void act()}
      actions={
        <>
          <Button disabled={busy} onClick={onClose}>
            {cancel}
          </Button>
          {extra}
          {danger ? (
            <HoldButton busy={busy} disabled={blocked} onDone={act}>
              {confirm}
            </HoldButton>
          ) : (
            <Button type="submit" tone="bamboo" busy={busy} disabled={blocked}>
              {confirm}
            </Button>
          )}
        </>
      }
    >
      {children}
    </Dialog>
  );
}

// ---------------------------------------------------------------- 一句话问完的

export interface Question extends Omit<ConfirmProps, "onConfirm" | "onClose" | "children" | "extra" | "blocked"> {
  /** 确认以后做什么；给 `Promise` 时弹窗等它做完。 */
  run?: () => unknown;
}

interface Asked extends Question {
  id: number;
  answer: (yes: boolean) => void;
}

let asked: readonly Asked[] = [];
let count = 0;
const watchers = new Set<() => void>();
const put = (next: readonly Asked[]) => {
  asked = next;
  watchers.forEach((watcher) => watcher());
};

/**
 * 问一句，等人点了再往下走：`if (await ask({ title, confirm })) …`。要填东西的自己写 `ConfirmDialog`。
 * 页面最外面要放一个 `<Overlays />`。
 *
 * Ask one question and wait for the answer. Needs one `<Overlays />` near the root.
 */
export const ask = (question: Question) =>
  new Promise<boolean>((resolve) => {
    const id = ++count;
    put([
      ...asked,
      {
        ...question,
        id,
        answer: (yes) => {
          put(asked.filter((item) => item.id !== id));
          resolve(yes);
        },
      },
    ]);
  });

function Asking({ answer, run, ...question }: Asked) {
  const agreed = useRef(false);
  return (
    <ConfirmDialog
      {...question}
      onConfirm={() => {
        const result = run?.();
        if (result instanceof Promise) return result.then(() => (agreed.current = true));
        agreed.current = true;
      }}
      onClose={() => answer(agreed.current)}
    />
  );
}

/** 画 `ask` 问的那些。整个界面只放一个。 */
export function Asks() {
  const list = useSyncExternalStore(
    (watcher) => {
      watchers.add(watcher);
      return () => {
        watchers.delete(watcher);
      };
    },
    () => asked,
  );
  return list.map((item) => <Asking key={item.id} {...item} />);
}
