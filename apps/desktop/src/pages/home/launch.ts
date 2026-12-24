import { errorText } from "../../i18n";
import { server, start } from "../../state/server";
import { createStore } from "../../state/store";

/**
 * 没开起来的原因。留在页面上，不是闪一下就没的通知；切走再回来还在，再开一次或者开好了才清掉。
 * Why the last start failed. Stays on the page until the next try or until the server runs.
 */
export const launch = createStore<{ busy: boolean; failed: string | null }>({ busy: false, failed: null });

export async function startServer() {
  if (launch.get().busy) return;
  launch.set({ busy: true, failed: null });
  try {
    await start();
    launch.set({ busy: false, failed: null });
  } catch (error) {
    launch.set({ busy: false, failed: errorText(error) });
  }
}

// 别的窗口、别的按钮开好的也算。 / Whoever got it running.
server.subscribe(() => {
  if (server.get().snapshot?.state === "running" && launch.get().failed) launch.set({ ...launch.get(), failed: null });
});
