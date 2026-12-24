import { createStore } from "../../state/store";
import type { Person } from "./act";

/**
 * 一次选几个人。选着的时候点一行是选上或者放掉，右边换成「对他们做什么」。
 *
 * Several people at once. While choosing, pressing a row picks it, and the side offers what to do to them all.
 */
interface CrewView {
  on: boolean;
  /** 认 UUID，带着名字：人走了也说得出是谁。 */
  picked: ReadonlyMap<string, string>;
}

const NOBODY: ReadonlyMap<string, string> = new Map();
export const crew = createStore<CrewView>({ on: false, picked: NOBODY });

export const startCrew = () => crew.set({ on: true, picked: NOBODY });
export const endCrew = () => crew.set({ on: false, picked: NOBODY });
export const pickOnly = (people: readonly Person[]) =>
  crew.set({ on: true, picked: new Map(people.map(({ uuid, name }) => [uuid, name])) });
export function pickAlso(people: readonly Person[]) {
  crew.set({ on: true, picked: new Map([...crew.get().picked, ...people.map(({ uuid, name }) => [uuid, name] as const)]) });
}
export function togglePick({ uuid, name }: Person) {
  const picked = new Map(crew.get().picked);
  if (!picked.delete(uuid)) picked.set(uuid, name);
  crew.set({ on: true, picked });
}
export const usePicked = (uuid: string) => crew.use((view) => view.picked.has(uuid));
