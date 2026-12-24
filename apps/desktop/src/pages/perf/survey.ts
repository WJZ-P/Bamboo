import { useCallback, useEffect } from "react";

import { surveyIsland } from "../../api";
import { createStore } from "../../state/store";

type Survey = Awaited<ReturnType<typeof surveyIsland>>;
interface Counted {
  value: Survey | null;
  error: unknown;
  busy: boolean;
}
const NOTHING: Counted = { value: null, error: null, busy: false };
/** 数过的岛留着，饼图和岛那一行看的是同一份。 / The pie and the row share one count per island. */
const counted = createStore<ReadonlyMap<number, Counted>>(new Map());
const put = (id: number, next: Partial<Counted>) =>
  counted.set(new Map([...counted.get()].slice(-40)).set(id, { ...(counted.get().get(id) ?? NOTHING), ...next }));

async function count(id: number) {
  if (counted.get().get(id)?.busy) return;
  put(id, { busy: true, error: null });
  try {
    put(id, { value: await surveyIsland(id), busy: false });
  } catch (error) {
    put(id, { error, busy: false });
  }
}

/** 数一数岛里有什么。点开就数；卡住的岛要等很久才回，由人自己按。 / Counted on opening, unless it is stuck. */
export function useSurvey(id: number | null, now: boolean) {
  const found = counted.use((all) => (id === null ? undefined : all.get(id)));
  const again = useCallback(() => {
    if (id !== null) void count(id);
  }, [id]);
  useEffect(() => {
    const at = id === null ? 0 : (counted.get().get(id)?.value?.atMs ?? 0);
    if (now && Date.now() - at > 10_000) again();
  }, [id, now, again]);
  return { ...(found ?? NOTHING), again };
}
