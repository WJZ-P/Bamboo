import type { ServerSnapshot } from "../api/bamboo";

const hostOf = (address: string) => address.slice(0, address.lastIndexOf(":")).replace(/^\[|\]$/g, "");
const portOf = (address: string) => address.slice(address.lastIndexOf(":") + 1);
const isWildcard = (host: string) => host === "0.0.0.0" || host === "::";
const isLoopback = (host: string) => /^127\./.test(host) || host === "::1" || host.toLowerCase() === "localhost";

/** 设置里的监听地址和端口拼成一个地址；IPv6 要带方括号，不然分不清哪段是端口。 */
export const joinAddress = (host: string, port: number) =>
  host.includes(":") && !host.startsWith("[") ? `[${host}]:${port}` : `${host}:${port}`;

/** 通配监听地址对应本机的环回入口。 / Resolve wildcard listeners for a local connection. */
export const localAddress = (address: string) =>
  isWildcard(hostOf(address)) ? joinAddress(hostOf(address) === "::" ? "::1" : "127.0.0.1", Number(portOf(address))) : address;

/** 状态栏、提示条里写的那个地址：能告诉别人的优先，`0.0.0.0` 谁也填不了，不写。 */
export const shownAddress = ({ address, lanAddress }: Pick<ServerSnapshot, "address" | "lanAddress">) =>
  lanAddress ?? (address ? localAddress(address) : null);

export interface ConnectGuide {
  /** 大按钮里的那一项。`copy` 为假时它不是能填进游戏的地址，不给复制。 */
  label: string;
  value: string;
  copy: boolean;
  /** 地址上面的一句说明。 */
  hint: string;
  /** 没人在线时，玩家页告诉服主第一个人怎么进来。 */
  first: string;
}

/**
 * 这台服务器谁能连、该填什么。`listener` 是正在用的（没开时是设置里的）监听地址；
 * `remote` 表示在网页面板里看，看的人多半不在服务器那台机器上，「本机」对他没有意义。
 * `proxied` 是开了代理转发：这时玩家直接连会被拒绝，监听 `127.0.0.1` 反而是推荐的配法。
 * `shared` 是服主在设置里写的「给朋友的地址」，写了就给它：隧道、域名、代理的地址只有服主知道。
 */
export function connectGuide({ shared, ...server }: {
  listener: string;
  lan: string | null;
  running: boolean;
  remote: boolean;
  proxied: boolean;
  shared: string;
}): ConnectGuide {
  const own = serverGuide(server);
  const value = shared.trim();
  if (!value) return own;
  const add = "在游戏的「多人游戏」里添加服务器，";
  return {
    label: "给朋友的地址", value, copy: true,
    hint: server.proxied ? `${add}填下面的地址。${own.label}：${own.value}。`
      : server.lan ? `${add}填下面的地址，同一局域网的也可以填 ${server.lan}。` : `${add}填下面的地址。`,
    first: `${add}填 ${value}。`,
  };
}

function serverGuide({ listener, lan, running, remote, proxied }: {
  listener: string;
  lan: string | null;
  running: boolean;
  remote: boolean;
  proxied: boolean;
}): ConnectGuide {
  const host = hostOf(listener);
  const port = portOf(listener);
  const add = "在游戏的「多人游戏」里添加服务器，";
  if (proxied) {
    const value = !isWildcard(host) ? listener : !remote ? localAddress(listener) : lan ?? port;
    return {
      label: value === port ? "给代理填的端口" : "给代理填的地址", value, copy: value !== port,
      hint: "开着代理转发，玩家从代理的地址进。下面这个填进代理的配置。",
      first: "开着代理转发，玩家要从代理的地址进，直接连这台服务器会被拒绝。",
    };
  }
  if (isLoopback(host)) {
    const hint = `只有${remote ? "服务器那台" : "这台"}电脑自己能进。要让别人进，把设置里的监听地址改成 0.0.0.0。`;
    return { label: "只限本机连接", value: listener, copy: !remote, hint, first: hint };
  }
  if (!isWildcard(host)) {
    return {
      label: "连接地址", value: listener, copy: true, hint: `${add}填下面的地址。`,
      first: `${add}填 ${listener}。`,
    };
  }
  if (remote) {
    const outside = `局域网外的玩家填服务器的公网 IP 或域名，端口 ${port}。`;
    return lan
      ? { label: "局域网连接地址", value: lan, copy: true, hint: outside, first: `${add}同一局域网填 ${lan}。${outside}` }
      : { label: "游戏端口", value: port, copy: false, hint: outside, first: `${add}填服务器的 IP 或域名，端口 ${port}。` };
  }
  // 局域网地址在这台电脑上也能用，所以只给这一个，不用人分辨该填哪个。
  // The LAN address works on this computer too, so it is the only one shown.
  const value = lan ?? localAddress(listener);
  return {
    label: lan ? "服务器地址" : running ? "只有这台电脑能用的地址" : "启动后，在这台电脑上填",
    value,
    copy: true,
    hint: lan
      ? "你和同一局域网的朋友都填下面这个地址。"
      : running
        ? "没查到局域网地址，请检查网络。这台电脑直接连着公网的话，玩家填公网 IP。"
        : "启动后，同一局域网的玩家也能进，要填的地址会显示在这里。",
    first: lan ? `${add}你和同一局域网的玩家都填 ${lan}。` : `${add}填 ${value}。`,
  };
}
