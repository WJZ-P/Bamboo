// Node 24: node --test apps/desktop/scripts/test-address.mjs
import assert from "node:assert/strict";
import { test } from "node:test";
import { connectGuide, joinAddress, localAddress, shownAddress } from "../src/lib/address.ts";

const LAN = "192.168.1.20:25565";
const guide = (listener, rest) => connectGuide({ listener, lan: null, running: true, remote: false, proxied: false, ...rest });

test("a wildcard listener is never offered as something to type into the game", () => {
  for (const listener of ["0.0.0.0:25565", "[::]:25565"]) {
    for (const remote of [false, true]) {
      for (const lan of [null, LAN]) {
        for (const running of [false, true]) {
          const { value, copy, first } = guide(listener, { remote, lan, running });
          assert.ok(!/0\.0\.0\.0|\[::\]/.test(value + first), `${listener} ${remote} ${lan} ${running}`);
          assert.equal(copy, value.includes(":"));
        }
      }
    }
  }
});

test("on the desktop the button is for this computer and the LAN address is there to share", () => {
  const running = guide("0.0.0.0:25565", { lan: LAN });
  assert.equal(running.value, "127.0.0.1:25565");
  assert.equal(running.share, LAN);
  assert.ok(running.first.includes("127.0.0.1:25565") && running.first.includes(LAN));
  const stopped = guide("0.0.0.0:25565", { running: false });
  assert.equal(stopped.share, null);
  assert.match(stopped.hint, /启动后/);
});

test("the panel is read from another machine, so it does not talk about this computer", () => {
  const running = guide("0.0.0.0:25565", { lan: LAN, remote: true });
  assert.equal(running.value, LAN);
  const stopped = guide("0.0.0.0:26001", { running: false, remote: true });
  assert.deepEqual([stopped.value, stopped.copy], ["26001", false]);
  for (const { hint, first, label } of [running, stopped]) {
    assert.doesNotMatch(hint + first + label, /本机|这台电脑|127\.0\.0\.1/);
    assert.match(first, /公网 IP|IP 或域名/);
  }
});

test("a loopback listener says nobody else can join and how to change that", () => {
  for (const listener of ["127.0.0.1:25565", "localhost:25565", "[::1]:25565"]) {
    for (const remote of [false, true]) {
      const { hint, first, share, copy } = guide(listener, { remote });
      assert.match(hint, /监听地址改成 0\.0\.0\.0/);
      assert.equal(first, hint);
      assert.equal(share, null);
      assert.equal(copy, !remote);
    }
  }
});

test("behind a proxy nobody is told to connect directly or to open the listener up", () => {
  for (const listener of ["127.0.0.1:25565", "0.0.0.0:25565", "10.0.0.2:25565"]) {
    for (const remote of [false, true]) {
      const { hint, first, share, value } = guide(listener, { remote, lan: LAN, proxied: true });
      assert.match(hint, /代理的地址/);
      assert.match(first, /代理的地址/);
      assert.doesNotMatch(hint + first, /改成/);
      assert.equal(share, null);
      assert.ok(!value.startsWith("0.0.0.0"));
    }
  }
  assert.deepEqual(
    [guide("0.0.0.0:26001", { remote: true, running: false, proxied: true })].map(({ value, copy }) => [value, copy]),
    [["26001", false]],
  );
});

test("a listener bound to one address is that address everywhere", () => {
  const { value, copy, first } = guide("192.168.1.5:25565", { remote: true });
  assert.deepEqual([value, copy], ["192.168.1.5:25565", true]);
  assert.ok(first.includes("192.168.1.5:25565"));
});

test("addresses are joined, resolved and shown the same way for IPv4 and IPv6", () => {
  assert.equal(joinAddress("0.0.0.0", 25565), "0.0.0.0:25565");
  assert.equal(joinAddress("::", 25565), "[::]:25565");
  assert.equal(joinAddress("[::1]", 25565), "[::1]:25565");
  assert.equal(localAddress("[::]:25565"), "[::1]:25565");
  assert.equal(localAddress("10.0.0.2:1"), "10.0.0.2:1");
  assert.equal(shownAddress({ address: "0.0.0.0:25565", lanAddress: LAN }), LAN);
  assert.equal(shownAddress({ address: "0.0.0.0:25565", lanAddress: null }), "127.0.0.1:25565");
  assert.equal(shownAddress({ address: null, lanAddress: null }), null);
});
