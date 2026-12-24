import { Asks } from "./Dialog";
import { Tips } from "./Tip";
import { Toasts } from "./Toasts";

/** 浮在页面上的几样：`ask` 的弹窗、`toast` 的通知、`tip` 的提示。整个界面最外面放一个。 / Mount once. */
export function Overlays() {
  return (
    <>
      <Asks />
      <Toasts />
      <Tips />
    </>
  );
}
