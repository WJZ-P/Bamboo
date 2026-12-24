import { useEffect, useRef, useState } from "react";

import { attention } from "../../state/attention";
import type { Answer } from "../../state/store";

/** 上下键连着走过好几个人时，停下来的那个才去问。 / Walking past people asks only about the last. */
const SETTLE_MS = 120;

/**
 * 问一件只有这里要的事：打开时问，`turn` 变了再问，给了 `every` 就隔一阵再问（看不见时不问）。
 * 换了人整个组件重来（`key`），所以手里的一定是这个人的。
 *
 * Fetches something only this component needs, again when `turn` changes and every so often if asked to.
 */
export function useAsk<T>(read: () => Promise<T>, { turn, every }: { turn?: unknown; every?: number } = {}) {
  const [answer, setAnswer] = useState<Answer<T>>({ value: null, error: null, loading: true });
  const latest = useRef(read);
  latest.current = read;
  const last = useRef("");
  const asks = useRef(0);
  const ask = useRef(async () => {
    const mine = ++asks.current;
    try {
      const value = await latest.current();
      if (mine !== asks.current) return;
      // 和手里的一样就不重画。 / Nothing new, nothing to repaint.
      const text = JSON.stringify(value);
      if (text === last.current) return setAnswer((old) => (old.error || old.loading ? { ...old, error: null, loading: false } : old));
      last.current = text;
      setAnswer({ value, error: null, loading: false });
    } catch (error) {
      if (mine === asks.current) setAnswer((old) => ({ ...old, error, loading: false }));
    }
  }).current;
  useEffect(() => {
    const first = window.setTimeout(ask, SETTLE_MS);
    const again = every ? window.setInterval(() => attention.getSnapshot().visible && void ask(), every) : 0;
    return () => {
      window.clearTimeout(first);
      window.clearInterval(again);
      asks.current += 1;
    };
  }, [ask, every, turn]);
  const again = () => {
    setAnswer((old) => ({ ...old, error: null, loading: true }));
    void ask();
  };
  return { ...answer, again };
}
