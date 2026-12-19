"use strict";

// main.js owns the shared JSON request, language and server color palette.
(() => {
  const sky = $("#sky");
  sky.onclick = () => sky.setAttribute("aria-pressed", String($("#top").classList.toggle("night-sky")));
  const lab = $("#lab");
  const canvas = $("#world");
  const tr = (zh, en) => (short() === "zh" ? zh : en);
  const num = (n) => n.toLocaleString("en");
  const title = (kind) =>
    ({
      crowd: tr("单区块僵尸", "Zombie crowd"),
      arrays: tr("红石阵列", "Dust arrays"),
      clocks: tr("侦测器时钟", "Wire clocks"),
    })[kind];
  const rows = Object.create(null);
  let kind = "crowd",
    index = 0,
    round = 0,
    server = 0,
    pendingKind;
  let split = false,
    wide = false,
    playing = !reducedMotion.matches,
    speed = 1,
    elapsed = 0;
  let view,
    visible = false,
    last = 0,
    pending = false,
    frame = 0,
    dirty = true;
  let samples = [],
    counters = [],
    scrub,
    clock,
    metric = "tps";
  function button(label, click, active, hint = label) {
    const node = el("button", { type: "button", title: hint, "aria-label": hint, text: label });
    if (active !== undefined) node.setAttribute("aria-pressed", String(active));
    node.onclick = click;
    return node;
  }
  function icon(key) {
    const paths = {
      play: "M1 0h2v1h1v1h2v1h1v2H6v1H4v1H3v1H1z",
      pause: "M1 0h2v8H1zM5 0h2v8H5z",
      in: "M3 0h2v3h3v2H5v3H3V5H0V3h3z",
      out: "M0 3h8v2H0z",
      top: "M0 0h8v8H0zM1 1v6h6V1zM3 3h2v2H3z",
      reset: "M3 0h3v1h1v1h1v4H7v1H6v1H2V7H1V6h5V5h1V3H6V2H3v2L0 2l3-2z",
    };
    const ns = "http://www.w3.org/2000/svg";
    const svg = document.createElementNS(ns, "svg");
    svg.setAttribute("viewBox", "0 0 8 8");
    svg.setAttribute("aria-hidden", "true");
    const path = document.createElementNS(ns, "path");
    path.setAttribute("fill", "currentColor");
    path.setAttribute("fill-rule", "evenodd");
    path.setAttribute("d", paths[key]);
    svg.appendChild(path);
    return svg;
  }
  function select(label, labels, selected, change) {
    const node = el(
      "select",
      { "aria-label": label },
      labels.map((text, i) => el("option", { text, value: String(i) })),
    );
    node.selectedIndex = selected;
    node.onchange = () => change(node.selectedIndex);
    return el("label", {}, [el("span", { text: label }), node]);
  }
  const current = () => rows[kind][index];
  function measure(group) {
    return SERVERS.map(({ id }) => {
      const entry = group.cases.find((c) => c.server === id && ["default", "ac", "cache"].includes(c.mode));
      const read = (field) => {
        const values = entry.runs.map((r) => r[field]);
        return round ? values[round - 1] : values.sort((a, b) => a - b)[1];
      };
      return {
        tps: Number(read("tps").toFixed(2)),
        cpu: read("cpu_cores"),
        rss: read("rss_mib_peak"),
        runs: entry.runs.map((r) => r.tps.toFixed(2)).join(" / "),
      };
    });
  }
  // Playback time advances at wall-clock speed. Each renderer uses integer ticks only.
  function schedule() {
    if (!visible || document.hidden || frame) return;
    frame = requestAnimationFrame(draw);
  }
  function invalidate() {
    dirty = true;
    schedule();
  }
  function draw(now) {
    frame = 0;
    if (!visible || document.hidden) return;
    const before = elapsed;
    if (playing && last) elapsed = (elapsed + (now - last) * 0.001 * speed) % 60;
    last = now;
    const ticks = samples.map((m) => Math.floor(elapsed * m.tps));
    const changed = ticks.some((n, i) => (split || i === server) && n !== Math.floor(before * samples[i].tps));
    const staticLayout = wide && kind !== "crowd";
    if (dirty || (changed && !staticLayout)) {
      view?.draw(split ? ticks : ticks[server]);
    }
    dirty = false;
    counters.forEach((label, i) => {
      const n = ticks[i];
      if (label.textContent !== String(n)) {
        label.textContent = String(n);
      }
    });
    const shown = elapsed.toFixed(1) + " / 60 s";
    if (clock.textContent !== shown) clock.textContent = shown;
    scrub.value = String(elapsed);
    if (playing) schedule();
  }
  function rebuild() {
    view?.rebuild({ kind, count: current().count, wide, invalidate });
    invalidate();
  }
  function choose(which) {
    if (!rows[which]) {
      pendingKind = which;
      return;
    }
    kind = which;
    metric = kind === "clocks" ? "cpu" : "tps";
    index = rows[kind].length - 1;
    wide = false;
    elapsed = 0;
    round = 0;
    server = 0;
    render();
    rebuild();
  }
  $$("#quick-worlds a").forEach((a) => a.addEventListener("click", () => choose(a.dataset.kind)));
  function render() {
    const focused = [...lab.querySelectorAll("button,select")].indexOf(document.activeElement);
    const expanded = $("details", lab)?.open;
    const g = current();
    samples = measure(g);
    const url = new URL(location.href);
    url.searchParams.set("scene", kind);
    url.searchParams.set("count", g.count);
    url.hash = "performance";
    const crowd = kind === "crowd",
      array = kind === "arrays";
    const count = num(g.count);
    $(".lab-tabs", lab).replaceChildren(
      ...Object.keys(rows).map((k) => {
        const tab = button(title(k), () => choose(k), kind === k);
        tab.dataset.scene = k;
        tab.prepend(el("i", { class: "item " + k, "aria-hidden": "true" }));
        return tab;
      }),
    );
    const switchView = button(
      wide
        ? crowd
          ? tr("回到围栏", "Enclosure")
          : tr("查看单机", "One machine")
        : crowd
          ? tr("展开点数", "Spread out")
          : tr("查看全场", "All machines"),
      () => {
        wide = !wide;
        render();
        rebuild();
      },
    );
    switchView.className = "wide";
    const toolbar = $(".lab-top", lab);
    const compare = button(
      split ? tr("回到单屏", "Single") : tr("三端同屏", "Compare"),
      () => {
        split = !split;
        render();
      },
      split,
    );
    const basic = view?.diagram;
    const mode = el("span", {
      text: basic ? tr("平面图", "Diagram") : split ? tr("同一时刻", "In sync") : SERVERS[server].name,
      style: "color:" + (split ? "white" : SERVERS[server].text),
    });
    if (!basic && !split) {
      mode.append(el("span", { class: "scene-rate", text: " · " + samples[server].tps.toFixed(2) + " TPS" }));
    }
    if (basic && crowd) switchView.hidden = true;
    toolbar.replaceChildren(mode, ...(basic ? [] : [compare]), switchView);
    $(".viewport", lab).classList.toggle("split", split);
    $(".split-labels", lab).replaceChildren(
      ...(split
        ? SERVERS.map(({ name, text }, i) =>
            el("span", { style: "color:" + text }, [name, " ", samples[i].tps.toFixed(2)]),
          )
        : []),
    );
    if (basic) $("#plan").setAttribute("aria-label", title(kind) + " · " + count);
    canvas.setAttribute(
      "aria-label",
      title(kind) +
        " · " +
        count +
        " · " +
        tr("拖动旋转，左右方向键转动视角", "Drag or press the arrow keys to rotate"),
    );
    $(".camera", lab).replaceChildren(
      ...[
        ["in", tr("放大", "Zoom in")],
        ["out", tr("缩小", "Zoom out")],
        ["top", tr("俯视", "Top view")],
        ["reset", tr("复位", "Reset camera")],
      ].map(([key, label]) => {
        const action = button(
          "",
          () => {
            view?.control(key);
            invalidate();
          },
          undefined,
          label,
        );
        action.append(icon(key));
        return action;
      }),
    );
    const inspect = $(".inspect", lab);
    inspect.hidden = wide || basic || split;
    const targets = crowd
      ? [
          ["mob", tr("近看僵尸", "Front row")],
          ["perch", tr("玩家位置", "Perch")],
        ]
      : [
          ["driver", tr("侦测器", "Observers")],
          ["lamp", tr("末端灯", "Lamp")],
        ];
    inspect.replaceChildren(
      ...targets.map(([key, label]) =>
        button(label, () => {
          view?.control(key);
          invalidate();
        }),
      ),
    );
    $(".selectors", lab).replaceChildren(
      select(
        tr("实测负载", "Load"),
        rows[kind].map((r) => num(r.count) + (crowd ? tr(" 只", " mobs") : tr(" 台", " units"))),
        index,
        (i) => {
          index = i;
          elapsed = 0;
          render();
          rebuild();
        },
      ),
      select(
        tr("采样", "Sample"),
        [tr("三轮中位数", "Median"), ...[1, 2, 3].map((n) => tr("第 " + n + " 轮", "Run " + n))],
        round,
        (n) => {
          round = n;
          render();
        },
      ),
    );
    const metrics = { tps: "TPS", cpu: tr("平均 CPU", "Mean CPU"), rss: tr("峰值内存", "Peak RSS") };
    $(".metrics-toggle", lab).replaceChildren(
      ...Object.entries(metrics).map(([key, name]) => {
        const pick = button(
          name,
          () => {
            metric = key;
            render();
          },
          metric === key,
        );
        pick.dataset.metric = key;
        return pick;
      }),
    );
    const maximum = Math.max(metric === "tps" ? 20 : 0, ...samples.map((m) => m[metric]));
    counters = [];
    const cards = SERVERS.map(({ name, text: color, id }, i) => {
      const m = samples[i];
      const values = {
        tps: m.tps.toFixed(2) + " TPS",
        cpu: m.cpu.toFixed(2) + " " + tr("核", "cores"),
        rss: num(Math.round(m.rss)) + " MiB",
      };
      const detail = Object.keys(values)
        .filter((k) => k !== metric)
        .map((k) => values[k])
        .join(" · ");
      const item = button(
        name,
        () => {
          server = i;
          split = false;
          render();
        },
        !split && i === server,
        name + " · " + values[metric] + " · " + detail + " · " + tr("三轮 TPS ", "All TPS ") + m.runs,
      );
      item.dataset.server = id;
      const label = el("b"),
        track = el("i");
      counters.push(label);
      track.style.transform = "scaleX(" + m[metric] / maximum + ")";
      item.style.setProperty("--team", color);
      item.replaceChildren(
        el("strong", {}, [name, el("b", { text: values[metric] })]),
        el("span", { class: "tick-track" }, track),
        el("small", {}, [detail, el("span", {}, [label, " " + tr("刻", "ticks")])]),
      );
      return item;
    });
    $(".ranking", lab).replaceChildren(...cards);
    $(".lab-progress", lab).textContent = tr(
      "点击服务端切换演示 · 核数按进程计",
      "Select server · CPU in process cores",
    );
    clock = el("output");
    scrub = el("input", {
      type: "range",
      min: 0,
      max: 60,
      step: 0.05,
      "aria-label": tr("演示时间", "Playback time"),
    });
    scrub.oninput = () => {
      elapsed = Number(scrub.value);
      playing = false;
      updatePlay();
      last = 0;
      invalidate();
    };
    const play = button("", () => {
      playing = !playing;
      last = 0;
      updatePlay();
      invalidate();
    });
    function updatePlay() {
      play.replaceChildren(icon(playing ? "pause" : "play"));
      play.title = playing ? tr("暂停", "Pause") : tr("播放", "Play");
      play.setAttribute("aria-label", play.title);
    }
    updatePlay();
    const rate = button(
      speed + "×",
      () => {
        speed = speed === 1 ? 0.25 : speed === 0.25 ? 0.5 : 1;
        rate.textContent = speed + "×";
      },
      undefined,
      tr("切换播放速度", "Playback speed"),
    );
    $(".lab-controls", lab).replaceChildren(play, scrub, clock, rate);
    const sceneLabel =
      basic && (wide || crowd)
        ? tr("当前浏览器使用数量示意图，每格代表一个。", "Count diagram, one cell per object.")
        : crowd
          ? wide
            ? tr("每排 100 只，展开仅用于点数。", "100 per row, spread out for counting.")
            : tr(
                "16×16 玻璃围栏，内部 14×14 格。僵尸在生存玩家脚下重叠生成。",
                "A 16×16 glass pen. Zombies overlap in a 14×14 interior below one survival player.",
              )
          : wide
            ? tr("每块代表一台机器，按脚本中的坐标排列。", "One tile per machine at its scripted position.")
            : array
              ? tr(
                  "两台相向的侦测器驱动一个中继器、224 格红石粉和一盏灯。",
                  "Two facing observers drive one repeater, 224 dust and a lamp.",
                )
              : tr(
                  "两台相向的侦测器驱动 12 格红石线，末端接一盏灯。",
                  "Two facing observers feed a 12-block wire ending in a lamp.",
                );
    const hint = basic ? "" : tr("拖动旋转", "Drag to orbit");
    const note = tr(
      "动画按实测 TPS 匀速推进，动作和脉冲为示意。刻数按播放时间与显示 TPS 的乘积取整。",
      "Illustrative movement and pulses. Tick counts use playback time × measured TPS, rounded down.",
    );
    const detail = el("details");
    detail.open = Boolean(expanded);
    const table = el("table", {}, [
      el(
        "thead",
        {},
        el(
          "tr",
          {},
          [tr("服务端", "Server"), "TPS", tr("平均核数", "CPU cores"), "MiB"].map((text) => el("th", { text })),
        ),
      ),
      el(
        "tbody",
        {},
        SERVERS.flatMap(({ name, id }) =>
          g.cases
            .find((c) => c.server === id && ["default", "cache", "ac"].includes(c.mode))
            .runs.map((r, i) =>
              el(
                "tr",
                {},
                [
                  name + " #" + (i + 1),
                  r.tps.toFixed(2),
                  r.cpu_cores.toFixed(2),
                  num(Math.round(r.rss_mib_peak)),
                ].map((text) => el("td", { text })),
              ),
            ),
        ),
      ),
    ]);
    if (!crowd) {
      const headers = [tr("活跃台数", "Active"), tr("更新/台", "Updates")];
      for (const title of headers) table.tHead.rows[0].append(el("th", { text: title }));
      let i = 0;
      for (const run of SERVERS.flatMap(
        ({ id }) => g.cases.find((c) => c.server === id && ["cache", "ac"].includes(c.mode)).runs,
      )) {
        table.tBodies[0].rows[i++].append(
          el("td", { text: num(run.active) }),
          el("td", { text: num(run.updates_median) }),
        );
      }
    }
    const source = g.source;
    detail.append(
      el("summary", { text: tr("逐轮数据与来源", "All trials and source") }),
      el("div", { class: "trial-scroll" }, table),
      ...(!crowd
        ? [
            el("p", {
              text: tr(
                "更新/台为该轮 60 秒内每台线路末端的更新次数中位数，可能包含重复通知。",
                "Updates are median endpoint notifications per machine over 60 seconds, including possible duplicates.",
              ),
            }),
          ]
        : []),
      el("a", { href: "data/" + source, text: source }),
      " · ",
      el("a", { href: "docs/benchmarks.html", text: tr("测试方法", "Methodology") }),
    );
    const summary = $(".lab-summary", lab);
    summary.replaceChildren(
      el("p", {}, [
        el("b", {
          text:
            count +
            (crowd
              ? tr(" 只僵尸", " zombies")
              : array
                ? tr(" 台 15×15 阵列", " arrays · 15×15")
                : tr(" 台直线时钟", " wire clocks")),
        }),
        "  " + sceneLabel + "  " + hint,
      ]),
      ...(crowd && g.count === 5000
        ? [
            el("p", {}, [
              el("a", {
                href: "docs/benchmarks.html#5000-只时每只僵尸还在执行-ai-吗",
                text: tr("独立 AI 观测", "Separate AI probe"),
              }),
              tr(
                " · 5,000 只僵尸各完成 1,200 次全速 AI 步骤。",
                " · All 5,000 zombies completed 1,200 full-rate AI steps each.",
              ),
            ]),
          ]
        : []),
      el("small", {
        text:
          note +
          " " +
          (crowd
            ? tr("三家均用默认实体设置。", "Default entity settings.")
            : tr(
                "Bamboo 开缓存，Paper / Folia 启用 Alternate Current。",
                "Bamboo cache on, Paper / Folia Alternate Current.",
              )),
      }),
      detail,
      el("a", { class: "lab-link", href: url.href, text: tr("此负载的链接", "Link to this load") }),
    );
    if (focused >= 0) lab.querySelectorAll("button,select")[focused]?.focus({ preventScroll: true });
    invalidate();
  }

  canvas.onkeydown = (e) => {
    if (!["ArrowLeft", "ArrowRight"].includes(e.key)) return;
    e.preventDefault();
    view?.control(e.key === "ArrowLeft" ? "left" : "right");
    invalidate();
  };
  // An accessible, data-only alternative remains available with WebGL disabled.
  function fallback() {
    const replacement = el("canvas", { id: "plan", width: 720, height: 414 });
    canvas.replaceWith(replacement);
    replacement.setAttribute("role", "img");
    $(".camera", lab).hidden = true;
    const ctx = replacement.getContext("2d");
    split = false;
    view = {
      diagram: true,
      control() {},
      rebuild() {},
      draw(tick) {
        const g = current();
        const crowd = kind === "crowd",
          array = kind === "arrays";
        ctx.clearRect(0, 0, 720, 414);
        const scene = wide || crowd;
        const cols = crowd ? 100 : array ? 80 : 128;
        if (scene) {
          const n = Math.ceil(g.count / cols);
          const s = Math.min(610 / cols, 264 / n);
          for (let i = 0; i < g.count; i++) {
            ctx.fillStyle = crowd ? (i % 4 ? "#91c66e" : "#609857") : tick % 6 < 2 ? "#ffbf40" : "#bc4736";
            ctx.fillRect(
              360 + ((i % cols) - cols / 2) * s,
              206 + (Math.floor(i / cols) - n / 2) * s,
              Math.max(s - 1, 2),
              Math.max(s - 1, 2),
            );
          }
        } else {
          const size = array ? 18 : 33;
          for (let x = 0; x < (array ? 18 : 15); x++)
            for (let z = array ? -7 : 0; z <= (array ? 7 : 0); z++) {
              if ((x < 2 || x === 17) && z !== 0) continue;
              ctx.fillStyle =
                x < 2
                  ? "#a4a8a7"
                  : x === (array ? 17 : 14)
                    ? "#ffc340"
                    : array && x === 2 && z === 0
                      ? "#fff"
                      : "#851d1d";
              ctx.fillRect(360 + (x - (array ? 9 : 7.5)) * size, 206 + (z - 0.5) * size, size - 1, size - 1);
              if (tick % 6 < 2 && x >= 2) {
                ctx.fillStyle = "#ff6850";
                ctx.fillRect(360 + (x - (array ? 9 : 7.5)) * size, 204 + z * size, size, 4);
              }
            }
        }
        ctx.fillStyle = "white";
        ctx.font = "16px monospace";
        ctx.textAlign = "center";
        ctx.fillText(
          scene
            ? tr("数量示意 · 每格代表一个", "Count view · one per cell")
            : tr("单机示意 · 俯视", "Machine diagram · top view"),
          360,
          54,
        );
      },
    };
    render();
    rebuild();
  }
  async function loadView() {
    if (view || pending) return;
    pending = true;
    if (!canvas.getContext("webgl2", { alpha: true, antialias: false, powerPreference: "low-power" })) {
      fallback();
      return;
    }
    try {
      view = (await import("./scene.js")).mount(canvas);
      rebuild();
    } catch (error) {
      console.warn("Using benchmark diagrams", error);
      fallback();
    }
  }
  document.addEventListener("visibilitychange", () => {
    last = 0;
    schedule();
  });
  new ResizeObserver(invalidate).observe($(".viewport", lab));
  measurements.then(([, stress, limits, clocks]) => {
    if (!stress || !limits || !clocks) return;
    const tagged = (groups, source) => groups.map((g) => ({ ...g, source }));
    const base = tagged(stress, "stress.json");
    rows.crowd = base.filter((g) => g.kind === "crowd");
    rows.arrays = base.filter((g) => g.kind === "arrays").concat(tagged(limits, "array-limits.json"));
    rows.clocks = base.filter((g) => g.kind === "clocks").concat(tagged(clocks, "clock-pressure.json"));
    lab.hidden = false;
    const query = new URLSearchParams(location.search);
    const scene = query.get("scene");
    const initial = pendingKind || (rows[scene] ? scene : "crowd");
    choose(initial);
    if (!pendingKind && scene === initial) {
      const desired = rows[scene].findIndex((g) => g.count === Number(query.get("count")));
      if (desired !== -1) {
        index = desired;
        render();
      }
    }
    renderers.push(render);
    new IntersectionObserver(([entry]) => {
      visible = entry.isIntersecting;
      last = 0;
      if (visible) {
        loadView();
        invalidate();
      }
    }).observe($(".viewport", lab));
  });
})();
