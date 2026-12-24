import { type ReactNode, useEffect, useId, useRef, useSyncExternalStore } from "react";
import { createPortal } from "react-dom";
import styled, { keyframes } from "styled-components";

import { avatarOf } from "../../art/avatar";
import { Item, type ItemName } from "../../art/Pix";
import { useNav } from "../../state/nav";
import { type Toast, toastStore } from "../../state/toastStore";
import { appear, textShadow, truncate } from "../../theme/mixins";
import { Button } from "./Button";
import { Container, Slot } from "./Panel";

// ---------------------------------------------------------------- 状态灯

type LampState = "on" | "off" | "busy";

const LAMP = {
  on: { face: "#7fe04f", light: "#d6ffb8", halo: "rgba(127, 224, 79, 0.55)" },
  off: { face: "#6a3a36", light: "#8f5a52", halo: "transparent" },
  busy: { face: "#ffd83d", light: "#fff3a0", halo: "rgba(255, 216, 61, 0.5)" },
} as const;

/** 状态变化时亮起一次。 / Light up once on a state change. */
export const StatusLamp = styled.span<{ $state: LampState; $size?: number }>`
  position: relative;
  display: inline-block;
  flex: none;
  width: ${({ $size = 12 }) => $size}px;
  height: ${({ $size = 12 }) => $size}px;
  border: 2px solid ${({ theme }) => theme.color.ink};
  background: ${({ $state }) => LAMP[$state].face};
  box-shadow: inset 2px 2px 0 0 ${({ $state }) => LAMP[$state].light};
  ${appear}

  &::after {
    content: "";
    position: absolute;
    inset: -6px;
    border: 2px solid ${({ $state }) => LAMP[$state].halo};
  }
`;

// ---------------------------------------------------------------- 加载、空列表和错误

const Message = styled.div`
  display: flex;
  flex: 1;
  flex-direction: column;
  align-items: center;
  justify-content: center;
  gap: var(--gap);
  min-height: 0;
  padding: var(--inset);
  overflow-wrap: anywhere;
  color: ${({ theme }) => theme.color.textDim};
  text-align: center;
  ${appear}

  p {
    max-width: min(100%, 60ch);
    max-height: 30vh;
    overflow: auto;
    user-select: text;
  }

  h3 {
    color: ${({ theme }) => theme.color.text};
    font-size: ${({ theme }) => theme.font.title};
    line-height: 32px;
    ${textShadow()}
  }
`;

const Choices = styled.div`
  display: flex;
  flex-wrap: wrap;
  justify-content: center;
  gap: var(--gap);
`;

/** 列表和页面的状态说明及后续操作。 / A view state with its next action. */
export function StateMessage({ icon, title, hint, children }: {
  icon: ItemName | "head" | "grass";
  title: string;
  hint?: string;
  children?: ReactNode;
}) {
  return (
    <Message role={icon === "warning" ? "alert" : "status"}>
      <Item name={icon} scale={3} />
      <h3>{title}</h3>
      {hint && <p>{hint}</p>}
      {children && <Choices>{children}</Choices>}
    </Message>
  );
}

// ---------------------------------------------------------------- 滚动的数字

const Reel = styled.span`
  display: inline-block;
  height: 1.25em;
  overflow: hidden;
  line-height: 1.25;
  vertical-align: bottom;
`;

const Strip = styled.span`
  display: flex;
  flex-direction: column;
  transition: transform ${({ theme }) => theme.motion.quick}ms ${({ theme }) => theme.motion.ease};

  @media (prefers-reduced-motion: reduce) {
    transition: none;
  }
`;

const DIGITS = ["0", "1", "2", "3", "4", "5", "6", "7", "8", "9"];

/**
 * 像里程表一样逐位滚动的数字：每一位是一条 0 到 9 的竖带，换数字时整条上下滑（只动
 * `transform`）。不是数字的字符原样显示。
 */
export function Odometer({ text }: { text: string }) {
  return (
    <span aria-label={text} role="text" style={{ whiteSpace: "nowrap" }}>
      {[...text].map((char, index) => {
        const digit = DIGITS.indexOf(char);
        if (digit < 0) {
          return (
            <span key={index} aria-hidden>
              {char}
            </span>
          );
        }
        return (
          <Reel key={index} aria-hidden>
            <Strip style={{ transform: `translateY(${-digit * 1.25}em)` }}>
              {DIGITS.map((value) => (
                <span key={value}>{value}</span>
              ))}
            </Strip>
          </Reel>
        );
      })}
    </span>
  );
}

// ---------------------------------------------------------------- 提示条

const slideIn = keyframes`
  from {
    opacity: 0;
    transform: translate3d(0, -14px, 0);
  }
  to {
    opacity: 1;
    transform: none;
  }
`;

const slideOut = keyframes`
  to {
    opacity: 0;
    transform: translate3d(0, -14px, 0);
  }
`;

const ToastStack = styled.div<{ $overview: boolean }>`
  --top: calc(${({ theme }) => theme.layout.titleBar + 14}px + var(--banner, 0px));
  position: fixed;
  top: var(--top);
  right: ${({ $overview }) => ($overview ? "var(--inset)" : "calc(50% - 172px)")};
  max-height: calc(100% - var(--top) - 16px);
  @media (max-width: 899px) {
    --top: calc(130px + var(--banner, 0px));
    right: var(--inset);
  }
  /* 弹窗开着时挪到边上，别挡住弹窗的标题和「关闭」。 */
  body:has([role="dialog"]) & {
    right: var(--inset);
    @media (max-width: 899px) { --top: 8px; }
  }
  overflow-x: hidden;
  overflow-y: auto;
  padding: 0 4px 4px 0;
  /* 比弹窗高：弹窗里点出来的结果和报错，不能压在它的遮罩底下。 */
  z-index: 300;
  display: flex;
  flex-direction: column;
  align-items: flex-end;
  gap: 8px;
  pointer-events: none;
`;

const TOAST_TITLE = { info: "#ffffff", success: "#ffd83d", error: "#ff7a6a" } as const;

const ToastCard = styled.div<{ $leaving?: boolean; $kind: Toast["kind"] }>`
  display: flex;
  align-items: center;
  flex: none;
  gap: var(--gap);
  width: min(340px, 100vw - 32px);
  padding: 10px 12px;
  border: 2px solid ${({ theme }) => theme.color.ink};
  background-color: ${({theme})=>theme.light ? theme.color.screenSolid : "#1c1c22"};
  background-image: ${({theme})=>theme.light ? "none" : "var(--tex-deepslate)"};
  background-size: 32px 32px;
  box-shadow:
    inset 2px 2px 0 0 rgba(255, 255, 255, 0.16),
    inset -2px -2px 0 0 rgba(0, 0, 0, 0.5),
    inset 0 0 0 4px ${({ $kind }) => ($kind === "error" ? "rgba(216, 56, 44, 0.55)" : "transparent")},
    4px 4px 0 0 rgba(0, 0, 0, 0.45);
  pointer-events: ${({ $kind }) => ($kind === "error" ? "auto" : "none")};
  animation: ${({ $leaving }) => ($leaving ? slideOut : slideIn)}
    ${({ theme, $leaving }) => ($leaving ? theme.motion.quick : theme.motion.enter)}ms
    ${({ theme, $leaving }) => ($leaving ? theme.motion.easeIn : theme.motion.ease)} both;

  @media (prefers-reduced-motion: reduce) {
    animation: none;
  }
`;

const ToastText = styled.div`
  flex: 1;
  min-width: 0;
  padding-top: 2px;
`;

const ToastTitle = styled.div<{ $kind: Toast["kind"] }>`
  ${truncate}
  color: ${({theme,$kind})=>theme.light ? ($kind === "error" ? theme.color.red : theme.color.green) : TOAST_TITLE[$kind]};
  line-height: 24px;
  ${textShadow()}
`;

const ToastBody = styled.div`
  color: ${({ theme }) => theme.color.text};
  line-height: var(--row);
  max-height: 24vh;
  overflow: auto;
  overflow-wrap: anywhere;
  user-select: text;
`;

const ToastActions = styled.div`
  display: flex;
  gap: 8px;
  margin-top: 8px;
`;

/**
 * 总览让开字标，其余页面让开右上角的操作栏。挂在 `body` 上：弹窗打开时 `#root` 整个不能点，
 * 提示条里的「知道了」要还能点。 / Keep controls and the wordmark clear, and stay usable over a dialog.
 */
export function Toasts() {
  const { page, go } = useNav();
  const all = useSyncExternalStore(toastStore.subscribe, toastStore.getSnapshot);
  const toasts = page === "console" || page === "players" ? all.filter((toast) => !toast.roster) : all;
  return createPortal(
    <ToastStack $overview={page === "overview"}>
      {toasts.map((toast) => (
        <ToastCard
          key={toast.id}
          $kind={toast.kind}
          $leaving={toast.leaving}
          role={toast.kind === "error" ? "alert" : "status"}
        >
          <Slot $size={44} $dark>
            {toast.avatar ? (
              <img src={avatarOf(toast.avatar)} alt="" width={32} height={32} />
            ) : (
              <Item name={toast.icon ?? "bamboo"} />
            )}
          </Slot>
          <ToastText>
            <ToastTitle $kind={toast.kind} title={toast.title}>{toast.title}</ToastTitle>
            {toast.body && <ToastBody>{toast.body}</ToastBody>}
            {(toast.kind === "error" || toast.sticky) && (
              <ToastActions>
                {toast.action && (
                  <Button
                    type="button"
                    $size="small"
                    $variant="bamboo"
                    onClick={() => {
                      if (toast.action) go(toast.action.page);
                      toastStore.dismiss(toast.id);
                    }}
                  >
                    {toast.action.label}
                  </Button>
                )}
                <Button type="button" $size="small" onClick={() => toastStore.dismiss(toast.id)}>
                  知道了
                </Button>
              </ToastActions>
            )}
          </ToastText>
        </ToastCard>
      ))}
    </ToastStack>,
    document.body,
  );
}

// ---------------------------------------------------------------- 弹窗

const fade = keyframes`
  from { opacity: 0; }
  to { opacity: 1; }
`;

const pop = keyframes`
  from {
    opacity: 0;
    transform: translate3d(0, 12px, 0) scale(0.98);
  }
  to {
    opacity: 1;
    transform: none;
  }
`;

const Overlay = styled.div`
  position: fixed;
  inset: 0;
  z-index: 250;
  display: flex;
  align-items: center;
  justify-content: center;
  padding: 56px 24px 24px;
  background: rgba(4, 5, 10, 0.72);
  animation: ${fade} ${({ theme }) => theme.motion.quick}ms ${({ theme }) => theme.motion.ease};

  @media (prefers-reduced-motion: reduce) {
    animation: none;
  }
`;

const Dialog = styled(Container)<{ $width: number }>`
  display: flex;
  flex-direction: column;
  width: min(${({ $width }) => $width}px, 100%);
  max-height: 100%;
  animation: ${pop} ${({ theme }) => theme.motion.enter}ms ${({ theme }) => theme.motion.ease};

  @media (prefers-reduced-motion: reduce) {
    animation: none;
  }
`;

interface ModalProps {
  labelledBy: string;
  /** 最宽多少像素，缺省 600。 */
  width?: number;
  onClose: () => void;
  children: ReactNode;
}

/** 浅灰「容器」样子的确认弹窗。Esc 或者点外面关闭，打开时焦点落到弹窗里。 */
export function Modal({ labelledBy, width = 600, onClose, children }: ModalProps) {
  const dialogRef = useRef<HTMLElement>(null);
  // 调用方每次渲染都会给一个新的 onClose，放进 ref 里，免得弹窗开着时反复抢焦点。
  const closeRef = useRef(onClose);
  closeRef.current = onClose;

  useEffect(() => {
    const previous = document.activeElement as HTMLElement | null;
    const root = document.getElementById("root");
    const outer = root?.inert ?? false;
    if (root) root.inert = true;
    // 小屏上长弹窗的按钮在最底下，聚焦时别把开头滚走。
    dialogRef.current?.querySelector<HTMLElement>("button")?.focus({ preventScroll: true });
    const onKey = (event: KeyboardEvent) => {
      // 窗口上又开了一个窗口时，只关最上面那个。 / Only the topmost dialog closes.
      if (event.key === "Escape" && [...document.querySelectorAll('[role="dialog"]')].at(-1) === dialogRef.current) {
        closeRef.current();
      }
    };
    window.addEventListener("keydown", onKey);
    return () => {
      window.removeEventListener("keydown", onKey);
      if (root) root.inert = outer;
      previous?.focus();
    };
  }, []);

  return createPortal(
    <Overlay
      onPointerDown={(event) => {
        if (event.target === event.currentTarget) {
          onClose();
        }
      }}
    >
      <Dialog ref={dialogRef} $width={width} role="dialog" aria-modal="true" aria-labelledby={labelledBy}>
        {children}
      </Dialog>
    </Overlay>,
    document.body,
  );
}

const Head = styled.header`
  display: flex;
  flex: none;
  align-items: center;
  gap: 10px;
  margin-bottom: var(--gap);

  img { flex: none; }
  div { flex: 1; min-width: 0; overflow-wrap: anywhere; }
  h2 { font-size: ${({ theme }) => theme.font.title}; line-height: 30px; }
  code { display: block; font-family: inherit; font-size: 14px; line-height: 20px; user-select: text; }
  @media (max-width: 460px) { code { font-size: 12px; } }
`;

/**
 * 看完就关的弹窗顶上那一行：图标、标题、右边「关闭」。放在会滚动的正文外面，内容再长也一直看得到；
 * 打开时焦点落在「关闭」上，误按回车只会关掉它。
 */
export function DialogHeader({ id, icon, title, note, busy, onClose }: {
  /** 和 `Modal` 的 `labelledBy` 一样。 */
  id: string;
  icon: ReactNode;
  title: ReactNode;
  note?: string;
  /** 正在做不能中断的事，先不让关。 */
  busy?: boolean;
  onClose: () => void;
}) {
  return (
    <Head>
      {icon}
      <div>
        <h2 id={id}>{title}</h2>
        {note && <code>{note}</code>}
      </div>
      <Button type="button" $size="small" title="关闭（Esc）" disabled={busy} onClick={onClose}>关闭</Button>
    </Head>
  );
}

const Confirmation = styled.div`
  display: flex;
  flex-direction: column;
  gap: var(--inset);
  overflow-y: auto;

  h2 { font-size: ${({ theme }) => theme.font.title}; }

  footer {
    display: flex;
    flex-wrap: wrap;
    justify-content: flex-end;
    gap: var(--gap);
  }
`;

/** 危险操作前多问一句。焦点先落在「取消」上，误按回车不会真的执行。 */
export function ConfirmDialog({ title, confirm, cancel = "取消", onConfirm, onCancel, children }: {
  title: string;
  /** 按钮上的字；要按住的给一个 `HoldButton`。 */
  confirm: ReactNode;
  cancel?: string;
  onConfirm?: () => void;
  onCancel: () => void;
  children: ReactNode;
}) {
  const id = useId();
  return (
    <Modal labelledBy={id} onClose={onCancel}>
      <Confirmation>
        <h2 id={id}>{title}</h2>
        {children}
        <footer>
          <Button type="button" onClick={onCancel}>{cancel}</Button>
          {onConfirm ? <Button type="button" $variant="redstone" onClick={onConfirm}>{confirm}</Button> : confirm}
        </footer>
      </Confirmation>
    </Modal>
  );
}
