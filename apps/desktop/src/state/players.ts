import { getPlayers, onPlayersChanged, type PlayerInfo, type PlayersFrame } from "../api";
import { createStore } from "./store";

/**
 * 谁在线。有人进出、改模式、改权限时才变；每秒在变的（血量、在哪、延迟）在 `live.ts`。
 *
 *     const people = players.use((v) => v.list);
 *     const count = players.use((v) => v.list.length);
 *     const him = players.use((v) => v.byUuid.get(uuid));
 *
 * Who is online. What changes every second is in `live.ts`.
 */
export interface PlayersView {
  rev: number;
  list: readonly PlayerInfo[];
  byUuid: ReadonlyMap<string, PlayerInfo>;
  /** 本次开服里的编号，实况和岛用它指人。 */
  byN: ReadonlyMap<number, PlayerInfo>;
}

export const players = createStore<PlayersView>({ rev: 0, list: [], byUuid: new Map(), byN: new Map() });

/** 取来的和推来的，哪份新用哪份。 / Of a fetched and a pushed list the larger `rev` wins. */
function accept({ rev, players: list }: PlayersFrame) {
  if (rev <= players.get().rev) return;
  players.set({
    rev,
    list,
    byUuid: new Map(list.map((player) => [player.uuid, player])),
    byN: new Map(list.map((player) => [player.n, player])),
  });
}

let listening: Promise<unknown> | null = null;
export async function readPlayers() {
  await (listening ??= onPlayersChanged(accept));
  accept(await getPlayers());
}
