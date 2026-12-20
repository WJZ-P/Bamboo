"use strict";

// main.js owns the shared JSON request, language and server order.
(() => {
  const lab = $("#lab");
  const canvas = $("#world");
  const tr = (zh, en) => (short() === "zh" ? zh : en);
  const num = (n) => n.toLocaleString("en");
  const title = (kind) =>
    ({
      crowd: tr("单区块僵尸", "Zombie crowd"),
      arrays: tr("红石阵列", "Redstone arrays"),
      clocks: tr("侦测器时钟", "Observer clocks"),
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
  const fields = {
    tps: { key: "tps", better: "higher", format: (value) => value.toFixed(2), unit: () => "TPS" },
    cpu: { key: "cpu_cores", better: "lower", format: (value) => value.toFixed(2), unit: () => tr("核", "cores") },
    rss: { key: "rss_mib_peak", better: "lower", format: (value) => num(Math.round(value)), unit: () => "MiB" },
  };
  function series(group, id) {
    return group.cases.find((c) => c.server === id && ["default", "ac", "cache"].includes(c.mode)).runs;
  }
  function score(value, key) {
    const field = fields[key];
    return field.format(value) + " " + field.unit();
  }
  function measure(group) {
    return SERVERS.map(({ id }) => {
      const runs = series(group, id);
      const read = (field) => {
        const values = runs.map((r) => r[field]);
        return round ? values[round - 1] : values.sort((a, b) => a - b)[1];
      };
      return {
        tps: Number(read("tps").toFixed(2)),
        cpu: read("cpu_cores"),
        rss: read("rss_mib_peak"),
        runs: runs.map((r) => r.tps.toFixed(2)).join(" / "),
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
    const field = fields[metric];
    const ranks = performanceRanks(
      samples.map((m) => m[metric]),
      field.better,
      field.format,
    );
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
          ? tr("排开数数", "Spread out")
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
      text: basic ? tr("平面图", "Diagram") : split ? tr("同步计时", "Same timer") : SERVERS[server].name,
      "data-rank": split || basic ? null : ranks[server],
    });
    if (!basic && !split) {
      mode.append(el("span", { class: "scene-rate", text: " · " + score(samples[server][metric], metric) }));
    }
    if (basic && crowd) switchView.hidden = true;
    toolbar.replaceChildren(mode, ...(basic ? [] : [compare]), switchView);
    $(".viewport", lab).classList.toggle("split", split);
    $(".split-labels", lab).replaceChildren(
      ...(split
        ? SERVERS.map(({ name }, i) =>
            el("span", { "data-rank": ranks[i] }, [name, " ", score(samples[i][metric], metric)]),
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
    const cards = SERVERS.map(({ name, id }, i) => {
      const m = samples[i];
      const values = Object.fromEntries(Object.keys(fields).map((key) => [key, score(m[key], key)]));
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
        name +
          " #" +
          ranks[i] +
          " · " +
          values[metric] +
          " · " +
          detail +
          " · " +
          tr("三轮 TPS：", "TPS by run: ") +
          m.runs,
      );
      item.dataset.server = id;
      const label = el("b"),
        track = el("i");
      counters.push(label);
      track.style.transform = "scaleX(" + m[metric] / maximum + ")";
      item.dataset.rank = ranks[i];
      item.replaceChildren(
        el("strong", {}, [name, el("b", { text: values[metric] })]),
        el("span", { class: "tick-track" }, track),
        el("small", {}, [detail, el("span", {}, [label, " " + tr("刻", "ticks")])]),
      );
      return item;
    });
    $(".ranking", lab).replaceChildren(...cards);
    $(".lab-progress", lab).textContent = tr(
      "点服务端看演示 · CPU 只算服务端进程",
      "Pick a server · CPU counts the server process only",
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
        ? tr("数一数这些小格子，每格代表一只僵尸或一台机器。", "Each square stands for one zombie or one machine.")
        : crowd
          ? wide
            ? tr(
                "这下看清了！每排 100 只。实测时它们可都挤在一个区块里。",
                "There they are! A hundred per row. In the test, they all shared one chunk.",
              )
            : tr(
                "围栏正中间，生存模式的玩家站在高台上。16×16 的玻璃围栏，扣掉四面墙，留给僵尸的只有 14×14 格！",
                "One player stands on the platform in survival mode. Take away the walls of the 16×16 glass pen and the zombies have just 14×14 blocks to share!",
              )
          : wide
            ? tr(
                "拉远看，每块都是一台独立的机器。它们摆的位置和压测脚本里一样。",
                "Each tile marks one machine, right where the test script built it.",
              )
            : array
              ? tr(
                  "看那两台面对面的侦测器！信号穿过中继器，在 224 格红石粉上铺开，最后点亮末端的灯。",
                  "Watch the two observers facing each other. Their pulse passes through a repeater, fans out across 224 blocks of redstone dust and lights the lamp.",
                )
              : tr(
                  "两台侦测器面对面，接上 12 格红石线和一盏灯。看不出灯闪得有多快？比比三个服的「平均 CPU」。",
                  "Two observers face each other, with 12 blocks of wire leading to a lamp. If the lamps blink at about the same pace, compare mean CPU use.",
                );
    const hint = basic ? "" : tr("拖动画面换个角度。", "Drag to look around.");
    const note = tr(
      "3D 场景使用 Minecraft Java 26.3 的贴图，按实测 TPS 匀速播放。动作和脉冲只是示意，不是录像。刻数 = 播放秒数 × 显示的 TPS，向下取整。",
      "The 3D scenes use Minecraft Java 26.3 textures and run at the measured TPS. Movements and pulses are illustrations, not recordings. Tick counts are elapsed seconds × displayed TPS, rounded down.",
    );
    const detail = el("details");
    detail.open = Boolean(expanded);
    // Rank each reading against the same trial on the other servers.
    const trials = SERVERS.map(({ id }) => series(g, id));
    const headers = [tr("服务端", "Server"), "TPS", tr("平均核数", "CPU cores"), "MiB"];
    if (!crowd) headers.push(tr("活跃台数", "Active"), tr("更新/台", "Updates"));
    const byRound = trials[0].map((_, run) =>
      Object.values(fields).map(({ key, better, format }) =>
        performanceRanks(
          trials.map((server) => server[run][key]),
          better,
          format,
        ),
      ),
    );
    const table = el("table", {}, [
      el(
        "thead",
        {},
        el(
          "tr",
          {},
          headers.map((text) => el("th", { text })),
        ),
      ),
      el(
        "tbody",
        {},
        trials.flatMap((runs, i) =>
          runs.map((run, j) =>
            el("tr", {}, [
              el("td", { text: SERVERS[i].name + " #" + (j + 1) }),
              ...Object.values(fields).map(({ key, format }, k) =>
                el("td", { text: format(run[key]), "data-rank": byRound[j][k][i] }),
              ),
              ...(!crowd ? [el("td", { text: num(run.active) }), el("td", { text: num(run.updates_median) })] : []),
            ]),
          ),
        ),
      ),
    ]);
    const source = g.source;
    detail.append(
      el("summary", { text: tr("展开看三轮实测和原始数据", "See all three runs and the raw data") }),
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
                text: tr(
                  "挤在墙角的僵尸还在追人吗？",
                  "Are the zombies in the corners still trying to reach the player?",
                ),
              }),
              tr(
                " 我们在 Bamboo 上单独追踪了 1,200 刻。32 只挤在墙角，没能往前挪一步，却一直盯着玩家！5,000 只僵尸每只都跑满了 1,200 次 AI 更新。",
                " In a separate Bamboo test, 32 were stuck in the corners but kept targeting the player for all 1,200 ticks! Each of the 5,000 zombies ran 1,200 full-rate AI steps.",
              ),
            ]),
          ]
        : []),
      el("small", {
        text:
          note +
          " " +
          (crowd
            ? tr("三个服都用各自的默认实体设置。", "Each server used its default entity settings.")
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
        ctx.fillStyle = getComputedStyle(document.documentElement).getPropertyValue("--text").trim();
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
    new MutationObserver(invalidate).observe(document.documentElement, {
      attributes: true,
      attributeFilter: ["data-theme"],
    });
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
