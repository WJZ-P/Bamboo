// A bare offline-mode player for tests. It joins, answers what a client must answer, and stands
// where the server puts it.
import { once } from "node:events";
import { readFileSync } from "node:fs";
import { createConnection } from "node:net";
import { inflateSync } from "node:zlib";

/** Packet ids by path, such as `ids.play.clientbound.KEEP_ALIVE`, from the generated table. */
const ids = (() => {
  const source = new URL("../../../../crates/mc-bamboo-data/src/generated/packets.rs", import.meta.url);
  const root = {};
  const stack = [root];
  for (const line of readFileSync(source, "utf8").split("\n")) {
    const module = line.match(/pub mod (\w+) \{/)?.[1];
    const constant = line.match(/pub const (\w+): i32 = (\d+);/);
    if (module) stack.push(stack.at(-1)[module] = {});
    else if (constant) stack.at(-1)[constant[1]] = Number(constant[2]);
    else if (line.trim() === "}") stack.pop();
  }
  return root;
})();

function varint(value) {
  const bytes = [];
  for (value >>>= 0; value > 0x7f; value >>>= 7) bytes.push(value & 0x7f | 0x80);
  return Buffer.from([...bytes, value]);
}

/** The value at `at` and where it ends, or null when it is cut off. */
function readVarint(bytes, at) {
  for (let value = 0, shift = 0; at < bytes.length; shift += 7) {
    const byte = bytes[at++];
    value |= (byte & 0x7f) << shift;
    if (byte < 0x80) return [value, at];
  }
  return null;
}

const text = (value) => Buffer.concat([varint(Buffer.byteLength(value)), Buffer.from(value)]);
const float = (value) => {
  const bytes = Buffer.alloc(4);
  bytes.writeFloatBE(value);
  return bytes;
};

/** Join `127.0.0.1:port` as `name`. Resolves once the world has let the player in. */
export async function joinAs(name, port, { protocolVersion, gameVersion }) {
  const socket = createConnection(port, "127.0.0.1");
  await once(socket, "connect");
  let state = "login";
  let compressed = false;
  let place = null;
  const send = (id, ...parts) => {
    const packet = Buffer.concat([varint(id), ...parts]);
    const body = compressed ? Buffer.concat([varint(0), packet]) : packet;
    if (!socket.destroyed) socket.write(Buffer.concat([varint(body.length), body]));
  };
  const answer = (id, body) => {
    const { clientbound, serverbound } = ids[state];
    if (state === "login") {
      if (id === clientbound.LOGIN_COMPRESSION) compressed = true;
      if (id === clientbound.LOGIN_FINISHED) {
        send(serverbound.LOGIN_ACKNOWLEDGED);
        state = "configuration";
      }
    } else if (id === clientbound.KEEP_ALIVE) {
      send(serverbound.KEEP_ALIVE, body);
    } else if (id === clientbound.SELECT_KNOWN_PACKS) {
      send(serverbound.SELECT_KNOWN_PACKS, varint(1), text("minecraft"), text("core"), text(gameVersion));
    } else if (state === "configuration" && id === clientbound.FINISH_CONFIGURATION) {
      send(serverbound.FINISH_CONFIGURATION);
      state = "play";
    } else if (state === "play" && id === clientbound.LOGIN) {
      send(serverbound.PLAYER_LOADED);
      socket.emit("joined");
    } else if (state === "play" && id === clientbound.CHUNK_BATCH_FINISHED) {
      send(serverbound.CHUNK_BATCH_RECEIVED, float(64));
    } else if (state === "play" && id === clientbound.PLAYER_POSITION) {
      const [, end] = readVarint(body, 0);
      place = body.subarray(end, end + 24);
      send(serverbound.ACCEPT_TELEPORTATION, body.subarray(0, end), place, Buffer.alloc(8));
    }
  };
  let buffer = Buffer.alloc(0);
  socket.on("data", (data) => {
    buffer = Buffer.concat([buffer, data]);
    for (;;) {
      const length = readVarint(buffer, 0);
      if (!length || buffer.length < length[1] + length[0]) return;
      const end = length[1] + length[0];
      let packet = buffer.subarray(length[1], end);
      buffer = buffer.subarray(end);
      if (compressed) {
        const [size, start] = readVarint(packet, 0);
        packet = size ? inflateSync(packet.subarray(start)) : packet.subarray(start);
      }
      const [id, start] = readVarint(packet, 0);
      answer(id, packet.subarray(start));
    }
  });
  // A client says where it stands once a second.
  const standing = setInterval(() => {
    if (!place) return;
    send(ids.play.serverbound.MOVE_PLAYER_POS, place, Buffer.from([1]));
    send(ids.play.serverbound.CLIENT_TICK_END);
  }, 1000);
  socket.on("close", () => clearInterval(standing));
  // A server that stops or kicks closes the connection. The test looks at the server's side.
  socket.on("error", () => {});
  const joined = Promise.race([
    once(socket, "joined"),
    once(socket, "close").then(() => { throw new Error(name + " was turned away"); }),
  ]);
  const port16 = Buffer.from([port >> 8, port & 0xff]);
  send(0, varint(protocolVersion), text("127.0.0.1"), port16, varint(2));
  send(ids.login.serverbound.HELLO, text(name), Buffer.alloc(16));
  await joined;
  return {
    leave: async () => {
      socket.destroy();
      if (!socket.closed) await once(socket, "close");
    },
  };
}
