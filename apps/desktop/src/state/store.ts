import { useEffect, useSyncExternalStore } from "react";

/**
 * 放在 React 外面的一份数据。组件用 `use(pick)` 取自己要的那一点，只有那一点变了才重画。
 * `pick` 只许取现成的值，不许现场拼新对象、新数组，不然每次都算变了，会一直重画。
 *
 * One piece of data outside React. `use(pick)` repaints a component only when what it picked
 * changed, so `pick` must return something that already exists, never a fresh object or array.
 */
export interface Store<T> {
  get(): T;
  set(next: T): void;
  use<S>(pick: (value: T) => S): S;
  subscribe(watcher: () => void): () => void;
}

export function createStore<T>(initial: T): Store<T> {
  let value = initial;
  const watchers = new Set<() => void>();
  const subscribe = (watcher: () => void) => {
    watchers.add(watcher);
    return () => {
      watchers.delete(watcher);
    };
  };
  return {
    get: () => value,
    set(next) {
      if (Object.is(next, value)) return;
      value = next;
      watchers.forEach((watcher) => watcher());
    },
    use: (pick) => useSyncExternalStore(subscribe, () => pick(value)),
    subscribe,
  };
}

/**
 * 「变了才推」的那种数据怎么取：先听着，再取一次；取的时候有新的推来，就不要取回来的那份。
 * 返回的函数是再取一次，断线回来、点「重新读取」时用。
 *
 * For data that is pushed on change: listen first, then fetch once, and drop the answer if
 * something newer was pushed meanwhile. Returns a function that fetches again.
 */
export function follow<T>({ listen, read, accept, failed }: {
  listen: (handler: (value: T) => void) => Promise<unknown>;
  read: () => Promise<T>;
  accept: (value: T) => void;
  failed?: (error: unknown) => void;
}): () => Promise<void> {
  let turn = 0;
  // 头一次取的时候才开始听：引用这个文件时假后端可能还没装好。 / Not on import: the fake backend comes first.
  let listening: Promise<unknown> | undefined;
  return async () => {
    const mine = ++turn;
    try {
      await (listening ??= listen((value) => {
        turn += 1;
        accept(value);
      }));
      const value = await read();
      if (mine === turn) accept(value);
    } catch (error) {
      if (mine === turn) failed?.(error);
    }
  };
}

/** 问了才有的数据。`value` 是上一次取到的，再取的时候照样留着给人看。 */
export interface Answer<T> {
  value: T | null;
  /** 最近一次没取成的原因，取成了就是 null。 */
  error: unknown;
  loading: boolean;
}

export interface Query<T> extends Store<Answer<T>> {
  /** 组件里用：打开时取一次，手里有旧的先显示旧的。 */
  useAnswer(): Answer<T>;
  /** 再取一次。 */
  refresh(): Promise<void>;
  /** 可能变了：有人在看才再取，没人看就等下次打开。 / Fetch again if anyone is looking. */
  touch(): void;
  /** 别的请求已经把新的带回来了。 / A newer value came with another answer. */
  put(value: T): void;
}

export function createQuery<T>(read: () => Promise<T>): Query<T> {
  const store = createStore<Answer<T>>({ value: null, error: null, loading: false });
  let turn = 0;
  let users = 0;
  const put = (value: T) => {
    turn += 1;
    store.set({ value, error: null, loading: false });
  };
  const refresh = async () => {
    const mine = ++turn;
    store.set({ ...store.get(), loading: true });
    try {
      const value = await read();
      if (mine === turn) store.set({ value, error: null, loading: false });
    } catch (error) {
      if (mine === turn) store.set({ ...store.get(), error, loading: false });
    }
  };
  return {
    ...store,
    refresh,
    put,
    touch() {
      if (users) void refresh();
    },
    useAnswer() {
      useEffect(() => {
        users += 1;
        if (users === 1) void refresh();
        return () => {
          users -= 1;
        };
      }, []);
      return store.use((answer) => answer);
    },
  };
}
