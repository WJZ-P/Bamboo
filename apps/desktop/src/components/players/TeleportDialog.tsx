import { type FormEvent, useId, useState } from "react";
import styled from "styled-components";

import type { PlayerAction } from "../../api";
import { avatarOf } from "../../art/avatar";
import { actOn } from "../../lib/actOn";
import { dimensionName, placeText } from "../../lib/format";
import { living } from "../../state/live";
import { players } from "../../state/players";
import { world } from "../../state/world";
import { Button, Modal, Segmented, Select, TextInput } from "../ui";
import { DialogForm, Name } from "./DialogForm";

const Axes = styled.div`
  display: grid;
  grid-template-columns: repeat(3, minmax(0, 1fr));
  gap: 8px;
  label { display: grid; gap: 4px; margin: 0; }
`;

type Goal = "player" | "spawn" | "place";
const DIMENSIONS = ["minecraft:overworld", "minecraft:the_nether", "minecraft:the_end"].map((value) => ({ value, label: dimensionName(value) }));

/** 把一个在线的人送到谁身边、出生点或者一个坐标。 */
export function TeleportDialog({ player, onClose }: { player: { uuid: string; name: string }; onClose: () => void }) {
  const id = useId();
  const others = players.use((view) => view.list);
  const online = others.some(({ uuid }) => uuid === player.uuid);
  const list = others.filter(({ uuid }) => uuid !== player.uuid).sort((a, b) => a.name.localeCompare(b.name));
  const spawn = world.use((view) => view.info?.spawn);
  const [goal, setGoal] = useState<Goal>(list.length ? "player" : "spawn");
  const [picked, setPicked] = useState<string | null>(null);
  const [dim, setDim] = useState(DIMENSIONS[0].value);
  const [at, setAt] = useState({ x: "", y: "", z: "" });
  const [busy, setBusy] = useState(false);
  const target = list.find(({ uuid }) => uuid === picked) ?? list[0];
  const numbers = [at.x, at.y, at.z].map((text) => (text.trim() ? Number(text) : NaN));
  const wrong = [at.x, at.y, at.z].some((text) => text.trim() && Number.isNaN(Number(text)));
  const ready = online && (goal === "spawn" || (goal === "player" ? !!target : !numbers.some(Number.isNaN)));

  const submit = async (event: FormEvent) => {
    event.preventDefault();
    if (!ready || busy) return;
    const [x, y, z] = numbers;
    const to: Extract<PlayerAction, { kind: "teleport" }>["to"] =
      goal === "spawn" ? "spawn" : goal === "player" ? { player: target.uuid } : { place: { dim, x, y, z } };
    setBusy(true);
    const done = await actOn(player, { kind: "teleport", to }, { title: "传送好了", failed: "没传送成", icon: "map" });
    setBusy(false);
    if (done) onClose();
  };
  return (
    <Modal labelledBy={id} onClose={onClose}>
      <DialogForm onSubmit={submit}>
        <header>
          <img src={avatarOf(player.uuid)} alt="" width={40} height={40} />
          <h2 id={id}>传送 <Name>{player.name}</Name></h2>
        </header>
        <Segmented<Goal> value={goal} label="去哪里" onChange={setGoal} options={[
          { value: "player", label: "到谁身边" }, { value: "spawn", label: "出生点" }, { value: "place", label: "坐标" },
        ]} />
        {goal === "player" && (target
          ? <Select value={target.uuid} label="到谁身边" onChange={setPicked} options={list.map(({ uuid, name, n }) => {
            const now = living.get().byN.get(n);
            return { value: uuid, label: now ? `${name} · ${dimensionName(now.dim)} ${placeText(now.x, now.y, now.z)}` : name };
          })} />
          : <p>现在没有别的人在线。</p>)}
        {goal === "spawn" && <p>{spawn ? `${dimensionName(spawn.dim)} ${placeText(spawn.x, spawn.y, spawn.z)}` : "这个世界的出生点。"}</p>}
        {goal === "place" && <>
          <Segmented value={dim} label="哪个维度" options={DIMENSIONS} onChange={setDim} />
          <Axes>
            {(["x", "y", "z"] as const).map((axis) => (
              <label key={axis}>
                {axis.toUpperCase()}
                <TextInput value={at[axis]} spellCheck={false} autoComplete="off"
                  aria-invalid={at[axis].trim() !== "" && Number.isNaN(Number(at[axis]))}
                  onChange={({ target: { value } }) => {
                    // 贴进来「-742 68 388」就拆开填。 / Pasting all three fills all three.
                    const parts = value.trim().split(/[\s,，]+/);
                    setAt(parts.length === 3 ? { x: parts[0], y: parts[1], z: parts[2] } : { ...at, [axis]: value });
                  }} />
              </label>
            ))}
          </Axes>
          <p role={wrong ? "alert" : undefined}>
            {wrong ? "坐标只能填数字。" : "会照这个高度放下，不会自己找落脚的地方：太高会摔，太低会卡在土里。"}
          </p>
        </>}
        {!online && <p role="alert">{player.name} 已经下线了，等他回来再传送。</p>}
        <footer>
          <Button type="button" onClick={onClose}>取消</Button>
          <Button type="submit" $variant="bamboo" disabled={!ready || busy}>{busy ? "请稍等…" : "传送"}</Button>
        </footer>
      </DialogForm>
    </Modal>
  );
}
