"use strict";
const { T, crowd, redstone, texture, block, machine } = window.engine;
let G,
  cam,
  forest,
  pit,
  chips,
  stack,
  clocks,
  horde,
  logic,
  src,
  stats,
  marks,
  pic = {},
  tex = {},
  shots = {},
  live,
  logo;
const pi = Math.PI,
  S = Math.sin,
  C = Math.cos,
  cl = (x, a = 0, b = 1) => Math.min(b, Math.max(a, x)),
  out = (x) => 1 - (1 - cl(x)) ** 3,
  smo = (x) => cl(x) ** 2 * (3 - 2 * cl(x)),
  lerp = (a, b, x) => a + (b - a) * x,
  rand =
    (s = 1) =>
    () =>
      (s = (s * 16807) % 2147483647) / 2147483647;
const v = document.querySelector("#v"),
  ctx = v.getContext("2d", { alpha: false }),
  green = "#b8ff62",
  gold = "#ffdc63",
  snow = "#fffde8",
  ink = "#071512",
  ice = "#85dcff";
const img = async (url) => {
  let a = new Image();
  a.src = url;
  await a.decode();
  return a;
};
function imageMap(a) {
  let t = new T.Texture(a);
  t.colorSpace = T.SRGBColorSpace;
  t.magFilter = T.NearestFilter;
  t.minFilter = T.LinearMipMapLinearFilter;
  t.needsUpdate = true;
  return t;
}
function room(color, density, day = 1) {
  let s = new T.Scene();
  s.background = new T.Color(color);
  s.fog = new T.FogExp2(color, density);
  s.add(new T.HemisphereLight(0xfff7ea, 0x72739d, day * 1.98));
  let l = new T.DirectionalLight(0xffefcf, day * 2.05);
  l.position.set(-20, 40, 12);
  s.add(l);
  return s;
}
function group(s) {
  let box = new T.BoxGeometry(),
    m = new T.Matrix4(),
    groups = new Map();
  function put(x, y, z, w, h, d, color, n = "flat") {
    if (!groups.has(n)) groups.set(n, []);
    groups.get(n).push([x, y, z, w, h, d, color]);
  }
  function done() {
    for (const [key, cells] of groups) {
      const material = new T.MeshLambertMaterial({ map: tex[key] || null });
      const mesh = new T.InstancedMesh(box, material, cells.length);
      cells.forEach(([x, y, z, w, h, d, col], i) => {
        mesh.setMatrixAt(i, m.makeScale(w, h, d).setPosition(x, y, z));
        mesh.setColorAt(i, new T.Color(col));
      });
      s.add(mesh);
    }
  }
  return { put, done };
}
const river = (z) => 10 * S(z * 0.053) + 4 * S(0.114 * z);
function terrain() {
  const s = room(0xabcfd6, 0.0134),
    R = rand(791),
    { put, done } = group(s);
  const sky = new T.Mesh(
    new T.SphereGeometry(310, 48, 24),
    new T.ShaderMaterial({
      side: T.BackSide,
      depthWrite: false,
      vertexShader:
        "varying vec3 d;void main(){d=position;gl_Position=projectionMatrix*modelViewMatrix*vec4(position,1.);}",
      fragmentShader:
        "varying vec3 d;void main(){vec3 u=normalize(d);float a=clamp(u.y*1.95,0.,1.);vec3 c=mix(vec3(.90,.95,.93),vec3(.15,.53,.87),sqrt(a));float p=length(u-vec3(.36,.19,-.91));c+=vec3(.85,.55,.27)*pow(max(1.-p,0.),6.);if(max(abs(u.x-.36),abs(u.y-.19))<.048 && u.z<0.)c=vec3(1.,1.,.95);gl_FragColor=vec4(c,1.);}",
    }),
  );
  s.add(sky);
  s.sky = sky;
  const bushes = [0x377d3e, 0x5d993b, 0x306f47, 0x87b23e, 0x459153, 0x528031, 0x417b3c, 0x579947, 0xd58b32];
  for (let z = -249; z < 24; z++)
    for (let x = -66; x <= 66; x++) {
      let dd = Math.abs(x - river(z));
      let h = Math.floor(
        (dd - 5.5) * 0.43 +
          (1.4 + dd * 0.08) * (1 + S(x * 0.245 + z * 0.083) + C(z * 0.18) * 0.62) +
          0.75 * S(x * 0.67 + z * 0.34) +
          1.1 * C(z * 0.11),
      );
      if (dd <= 6 || h < 0) {
        if (dd < 5 || h < 0) continue;
        h = 0;
      }
      let coast = h < 1;
      put(x, h / 2 - 1.06, z, 1.002, h + 1.3, 1.002, 0x947963, "dirt");
      let k = R();
      put(
        x,
        h,
        z,
        1.002,
        1,
        1.002,
        coast ? 0xf7e7ad : h > 34 ? 0xf6fcff : k > 0.85 ? 0x90be46 : k > 0.56 ? 0x83b542 : 0x72ac42,
        coast ? "sand" : "grass",
      );
      if (!coast && k < 0.034 && dd > 9 && h < 34 && Math.abs(z + 59) > 3 && Math.abs(z + 116) > 3) {
        let b = 3 + Math.floor(R() * 4),
          c = bushes[Math.floor(R() * bushes.length)];
        put(x, h + 0.5 + b * 0.5, z, 1, b, 1, 0xc29b74, "oak_log");
        for (let y = 0; y < 4; y++) {
          let radius = y > 1 ? 1 : 2;
          for (let a = -radius; a <= radius; a++)
            for (let j = -radius; j <= radius; j++) {
              if (Math.abs(a) + Math.abs(j) === radius * 2 && R() < 0.69) continue;
              if (!a && !j && y === 0) continue;
              const col = new T.Color(c).multiplyScalar(0.68 + 0.46 * R() + 0.1 * y);
              put(x + a, h + b + y, z, 1, 1, 1, col, "leaf");
            }
        }
      } else if (dd < 9 && k > 0.81) {
        let hh = 2 + Math.round(R() * 9);
        for (let j = 0; j < hh; j++) put(x, h + 1 + j, z, 0.25, 1.002, 0.25, 0x85bd3c);
        put(x, h + hh, z, 1.65, 1.25, 1.5, 0x67a337, "leaf");
      } else if (!coast && k > 0.95) put(x, h + 0.82, z, 0.33, 0.6, 0.32, R() > 0.5 ? 0xffd551 : 0xfe7853);
    }
  put(0, -0.37, -112, 142, 0.2, 303, 0x209bbb);
  for (let i = 0; i < 1130; i++) {
    let z = -230 * R();
    put(river(z) + (R() - 0.5) * 12, -0.26, z, 0.2 + R() * 1.06, 0.015, 0.04, 0.5 < R() ? 0x89dede : 0x39bacc);
  }
  for (let z of [-59, -116, -172]) {
    let cx = Math.round(river(z));
    for (let x = -13; x <= 13; x++) {
      let h = 3 + Math.floor(2.4 * C(x * 0.13));
      put(x + cx, h, z, 1, 1, 3, 0xb97251, "oak_planks");
      for (let a of [-1, 1]) {
        put(x + cx, h + 1, z + a * 1.28, 1, 0.25, 0.25, 0xb14a2d);
        if (x % 4 === 0) {
          put(x + cx, h / 2, z + a * 1.28, 0.5, h + 3, 0.5, 0x733f24);
          put(x + cx, h + 1.8, z + a * 1.28, 0.5, 0.52, 0.5, 0xffdd53);
        }
      }
    }
  }
  for (let i = 0; i < 200; i++)
    put((R() - 0.5) * 235, 35 + R() * 10, -260 * R(), 5 + R() * 17, 0.9, 5 + R() * 8, 0xffffff);
  done();
  return s;
}
function arena() {
  const s = room(0x94cdd8, 0.009);
  const { put, done } = group(s);
  put(0, -2, 0, 16, 2, 16, 0xa38768, "dirt");
  const R = rand(59);
  for (let x = -36; x < 36; x++)
    for (let z = -36; z < 36; z++) {
      let m = Math.max(Math.abs(z + 0.5), Math.abs(x + 0.5));
      if (m < 8) continue;
      let h = Math.round(-4 + 2 * C(z * 0.41) + S(x * 0.35));
      put(x + 0.5, h * 0.5 - 6, z + 0.5, 1, 12 + h, 1, 0x557945, "grass");
      if (m > 13 && R() < 0.034) {
        put(x + 0.5, h + 2, z + 0.5, 1, 4, 1, 0xb68459, "oak_log");
        put(x + 0.5, h + 4, z + 0.5, 3, 3, 3, 0x46783b, "leaf");
      }
    }
  for (let k of [-1, 1])
    for (let b of [-1, 1]) {
      put(k * 8, -1, b * 8, 0.4, 13, 0.4, 0xffc547);
      put(k * 8, 5.65, b * 8, 0.72, 0.72, 0.72, 0xffff9d);
    }
  for (let k of [-1, 1]) {
    put(k * 8, 4, 0, 0.17, 0.14, 16, 0xf9dd7e);
    put(0, 4, k * 8, 16, 0.14, 0.17, 0xf9dd7e);
  }
  done();
  horde = crowd(s, 5000, false);
  return s;
}
function boards(kind, n) {
  const s = room(0x111629, kind === "arrays" ? 0.0038 : 0.0052, 1.1);
  s.add(new T.HemisphereLight(0xffd6e6, 0x331042, 0.72));
  const { put, done } = group(s),
    a = kind === "arrays",
    len = a ? 15 : 12,
    dep = a ? 15 : 1,
    loc = Array.from({ length: n }, (_, i) => machine(kind, i)),
    ctr = new T.Box3().setFromPoints(loc.map((pt) => new T.Vector3(...pt))).getCenter(new T.Vector3());
  let b = new T.BoxGeometry(),
    lights = new T.InstancedMesh(b, new T.MeshBasicMaterial({ map: tex.redstone_lamp_on }), n);
  let pad = new T.InstancedMesh(b, new T.MeshBasicMaterial({ map: tex[a ? "dustmap" : "redline"] }), n);
  let m = new T.Matrix4();
  const warm = new T.Color(0xffb182),
    dim = new T.Color(0x884565);
  loc.forEach(([x, y, z], i) => {
    x -= ctr.x;
    y -= ctr.y;
    z -= ctr.z;
    put(x, y, z, len, 0.92, dep, 0xbd9da7, "stone");
    put(x - len * 0.5 - 1.1, y + 0.65, z, 2, 1, 1, 0x685d65, "stone");
    lights.setMatrixAt(i, m.makeScale(1, 1, 1).setPosition(x + (len + 1) * 0.5, y + 0.8, z));
    pad.setMatrixAt(i, m.makeScale(len, 0.045, dep).setPosition(x, y + 0.5, z));
  });
  const glow = new T.Color(2.8, 2.35, 1.7);
  const lines = new T.InstancedMesh(b, new T.MeshBasicMaterial({}), n);
  loc.forEach(([x, y, z], i) =>
    lines.setMatrixAt(
      i,
      m.makeScale(len, 0.105, 0.135).setPosition(x - ctr.x, y - ctr.y + 0.48, z - ctr.z + dep / 2),
    ),
  );
  s.add(lines);
  let bright = new T.Color(0xff7645),
    soft = new T.Color(0x6f1821);
  s.update = (t) => {
    for (let i = 0; i < n; i++) {
      let on = (Math.floor(t * 5) + (i % (a ? 8 : 10)) + Math.floor(i / (a ? 64 : 400))) % 10 < 5;
      lines.setColorAt(i, on ? bright : soft);
      lights.setColorAt(i, on ? glow : dim);
      pad.setColorAt(i, on ? warm : dim);
    }
    lines.instanceColor.needsUpdate = lights.instanceColor.needsUpdate = pad.instanceColor.needsUpdate = true;
  };
  done();
  s.add(lights, pad);
  return s;
}
let recordingPlatform;
window.init = async ({ data, metrics, frames, marks: timecodes, platform }) => {
  recordingPlatform = { win32: "Windows", linux: "Linux", darwin: "macOS" }[platform] || "Windows";
  src = frames;
  marks = timecodes;
  stats = metrics;
  await document.fonts.load("24px pix", "竹林测试");
  logo = await img("/logo.svg");
  pic.word = await img("/word.svg");
  await Promise.all(
    Object.entries(data).map(async ([k, b]) => {
      pic[k] = await img("data:image/png;base64," + b);
      tex[k] = imageMap(pic[k]);
    }),
  );
  let R = rand(444);
  for (let k of ["grass", "leaf", "dustmap", "redline"]) {
    let a = document.createElement("canvas");
    a.width = a.height = k === "dustmap" ? 120 : 16;
    let p = a.getContext("2d");
    p.imageSmoothingEnabled = false;
    for (let y = 0; y < a.height; y++)
      for (let x = 0; x < a.width; x++) {
        p.fillStyle =
          k === "dustmap" || k === "redline"
            ? (x % 8 === 3 && k === "dustmap") || y % 8 === 4
              ? "#ff3915"
              : "#a39aaa"
            : "hsl(78,0%," + (k === "grass" ? 77 + R() * 22 : 51 + R() * 49) + "%)";
        p.fillRect(x, y, 1, 1);
      }
    tex[k] = imageMap(a);
  }
  G = new T.WebGLRenderer({ antialias: true, powerPreference: "high-performance", preserveDrawingBuffer: true });
  G.setSize(1440, 810, false);
  cam = new T.PerspectiveCamera(52, 16 / 9, 0.08, 500);
  forest = terrain();
  pit = arena();
  chips = room(0x180e21, 0.035, 1.15);
  logic = redstone(chips, "arrays", 1, false);
  let p = new T.PointLight(0xff3d11, 60, 12);
  p.position.set(-6, 2, 0);
  chips.add(p);
  chips.bulb = p;
  stack = boards("arrays", 2304);
  clocks = boards("clocks", 8000);
};
function display(scene, pos, aim, fov = 52, bank = 0, offset = 0) {
  cam.setViewOffset(1440, 810, offset, 0, 1440, 810);
  cam.fov = fov;
  cam.position.set(...pos);
  cam.lookAt(...aim);
  cam.rotateZ(bank);
  cam.updateProjectionMatrix();
  if (scene.sky) scene.sky.position.copy(cam.position);
  G.render(scene, cam);
  ctx.drawImage(G.domElement, 0, 0, 640, 360);
}

function rect(x, y, w, h, c) {
  ctx.fillStyle = c;
  ctx.fillRect(x, y, w, h);
}
function fade(val, fn) {
  if (val <= 0) return;
  ctx.save();
  ctx.globalAlpha *= cl(val);
  fn();
  ctx.restore();
}
function shade(x, y, a, b, st) {
  let g = ctx.createLinearGradient(x, y, a, b);
  st.forEach((s, i) => g.addColorStop(i / (st.length - 1), s));
  rect(0, 0, 640, 360, g);
}
function panel(x, y, w, h, c) {
  rect(x + 3, y, w - 6, h, c);
  rect(x, y + 3, 3, h - 6, c);
  rect(x + w - 3, y + 3, 3, h - 6, c);
}
function text(s, x, y, size = 12, c = snow, align = "left", extrude = true) {
  ctx.save();
  ctx.font = size + "px pix";
  ctx.textAlign = align;
  ctx.textBaseline = "middle";
  ctx.lineJoin = "round";
  if (extrude) {
    ctx.strokeStyle = "#0c141ce0";
    ctx.lineWidth = size >= 22 ? Math.max(2.1, size / 14) : 1.8;
    ctx.strokeText(s, x, y);
    ctx.strokeText(s, x, y + Math.ceil(size * 0.055));
    ctx.fillStyle = "#0c1d29";
    ctx.fillText(s, x, y + Math.ceil(size * 0.055));
  }
  ctx.fillStyle = c;
  ctx.fillText(s, x, y);
  ctx.restore();
}
function move(s, x, y, size, c, progress, align = "left") {
  const k = out(progress);
  fade(k, () => text(s, x - (align === "left" ? 24 : 0) * (1 - k), y + 15 * (1 - k), size, c, align));
}
function ticker(t) {
  const ss = t - Math.floor(t),
    f = cl(ss * 20);
  for (let x = 0; x < 20; x++) rect(321 + (x - 10) * 14, 251, 11, 7, x < f ? green : "#ffffff52");
}
function sky(t, i) {
  const x = 320 + (i === 3 ? 18 : -9) * t,
    y = 146 + 6 * S(t * 0.7),
    w = 846 - t * 10;
  ctx.drawImage(pic[i], x - w / 2, y - w / 2, w, w);
}
function grain(t, n = 36) {
  const R = rand(31);
  for (let i = 0; i < n; i++) {
    let r = R(),
      q = ((R() * 660 + t * (9 + 24 * r)) % 670) - 18,
      w = ((R() * 385 + S(t * 1.6 + i) * 6 - t * (4 + 8 * r) + 770) % 385) - 8;
    fade(0.35 + 0.32 * S(t * 3 + i), () =>
      rect(
        Math.floor(q),
        Math.floor(w),
        1 + Math.floor(3 * r),
        1 + Math.floor(3 * r),
        i % 3 === 1 ? green : gold,
      ),
    );
  }
}
function leaves(t, edge) {
  let R = rand(4875);
  for (let s of [-1, 1])
    for (let k = 0; k < 4; k++) {
      const w = 5 + k * 2.5,
        x = (s === -1 ? 0 : 640) - s * (R() * 88 - edge * 95 - 4 + k * 2 + S(t * 0.37 + k) * 6),
        col = ["#336841", "#346533", "#4f7d29", "#1e3824"][k];
      ctx.save();
      ctx.translate(x, 360);
      ctx.rotate(s * (0.02 + R() * 0.09) + 0.012 * S(t + k));
      ctx.scale(w / 10, w / 10);
      let max = 7 + R() * 4;
      for (let j = 0; j < max; j++) {
        let y = -j * 48 - 29;
        rect(0, y - 47, 10, 46, col);
        rect(1, y - 47, 2, 46, "#a6d447");
        rect(8, y - 47, 2, 46, "#202f1a");
        rect(-1, y, 12, 3, "#d8c96a");
        rect(0, y + 3, 10, 2, "#1e3925");
        if (R() > 0.45)
          for (let b = 0; b < 4; b++) {
            let dir = R() > 0.5 ? -1 : 1,
              d = 12 + Math.floor(28 * R());
            for (let z = 0; z < d; z += 4)
              rect(
                4 + z * dir,
                y - 1 - Math.round(S((z / d) * pi) * 7 + z * 0.32) + b * 4,
                5,
                3 + (b % 2),
                b % 2 ? "#42771f" : "#83b333",
              );
          }
      }
      ctx.restore();
    }
}
function namecard(t, closing) {
  const top = closing ? 91 : 104;
  ctx.save();
  ctx.imageSmoothingEnabled = false;
  let R = rand(45);
  for (let j = 0; j < 6; j++) {
    let z = out((t - j * 0.052) / 0.51);
    if (!z) continue;
    const w = 71,
      h = (w * 4) / 3,
      k = 1 - z;
    ctx.save();
    ctx.translate(320 + (j - 2.5) * w, top + h * 0.5 - k * (130 + 90 * R()) + S(t * 1.5 + j * 0.6) * 1.25);
    ctx.scale(1 + 0.1 * k, 1 + 0.1 * k);
    ctx.globalAlpha = z;
    ctx.drawImage(pic.word, j * 90, 0, 90, 120, -w * 0.5, -h * 0.5, w + 0.5, h);
    ctx.restore();
  }
  ctx.restore();
}
function outline(t, k, color) {
  ctx.save();
  ctx.imageSmoothingEnabled = false;
  ctx.drawImage(logo, 21, 15, 20, 20);
  ctx.restore();
  text("BAMBOO", 47, 24, 12, snow);
  if (k) {
    text("/   " + k, 100, 24, 12, color);
  }
  const p = (t / 48) * 640;
  rect(0, 357, 640, 3, "#101d23");
  rect(0, 357, p, 3, color);
  rect(p, 357, 4, 3, "white");
}
function phase(id, stamp, col) {
  panel(486, 14, 133, 23, "#09141fea");
  rect(494, 21, 7, 7, col);
  text(stamp, 509, 25, 11.5, "white", "left", false);
}
function footer(s) {
  shade(0, 303, 0, 360, ["#04081500", "#0408157e", "#040815f3"]);
  text(s, 26, 335, 12, "#ebf1e9");
}
function card(x, y, vals, unit, k, sub = "TPS · 取三轮中位数", max = 20, round = 2) {
  const w = 241;
  ctx.save();
  let a = out(k / 0.4);
  ctx.translate(x + 34 * (1 - a), y);
  ctx.globalAlpha = a;
  panel(0, 4, w, 132, "#00081993");
  panel(0, 0, w, 132, "#0a141ef5");
  rect(4, 0, w - 8, 1.5, "#67828b");
  text(sub, 13, 16, 12, "#edf5ed", "left", false);
  rect(14, 28, w - 28, 1, "#657c846f");
  for (let j = 0; j < 3; j++) {
    let v = vals[j],
      u = out((k - 0.12 - 0.085 * j) / 0.61),
      yy = 47 + j * 32,
      c = [green, "#89d1ff", "#ffc657"][j];
    text(["Bamboo", "Paper", "Folia"][j], 13, yy, 14, c, "left", false);
    rect(73, yy - 5, 92, 10, "#2e4046");
    for (let m = 0; m < 23; m++)
      if (m / 23 < (u * v) / max - 0.0001) {
        rect(73 + m * 4, yy - 5, 3.5, 10, c);
        rect(73 + m * 4, yy - 5, 3.5, 2, "#ffffff66");
      }
    text(v.toFixed(round), w - 13, yy, 16, c, "right", false);
  }
  ctx.restore();
}
function count(x, y, n, size, tail, p, color = green) {
  const k = out(p / 0.65);
  ctx.save();
  let val = Math.round(n * k).toLocaleString("en-US");
  text(val, x, y, size, color);
  ctx.font = size + "px pix";
  let xpos = ctx.measureText(val).width + x + 10;
  if (k > 0.86) text(tail, xpos, y + size * 0.13, 22, snow);
  ctx.restore();
}
function light(x, y, r, clr) {
  let rad = ctx.createRadialGradient(x, y, 0, x, y, r);
  rad.addColorStop(0, clr);
  rad.addColorStop(1, "#ffbd6400");
  ctx.save();
  ctx.globalCompositeOperation = "screen";
  rect(0, 0, 640, 360, rad);
  ctx.restore();
}
function wipe(t, hit, col) {
  const v = t - hit;
  if (Math.abs(v) > 0.235) return;
  let u = (v + 0.235) / 0.47,
    R = rand(9766);
  for (let y = 0; y <= 360; y += 12) {
    let r = R() * 29,
      x = Math.floor((u * 1030 - 215 + r - y * 0.38) / 8) * 8;
    rect(x - 56, y, 95, 12, ink);
    rect(x + 16, y, 65, 12, col);
    rect(x + 84, y, 12, 12, "#e5f989");
    if (R() > 0.34) rect(x + 100 + Math.floor(R() * 35), y, 9, 10, col);
  }
}
function lens(t) {
  let r = ctx.createRadialGradient(320, 170, 126, 320, 170, 376);
  r.addColorStop(0, "#03071a00");
  r.addColorStop(1, "#0107167d");
  rect(0, 0, 640, 360, r);
}
function fly(t, alt = 0) {
  let z = 6 - 20 * t;
  let x = river(z),
    h = 13 + 3.8 * C(t * 1.54) + alt;
  display(forest, [x, h, z], [river(z - 22), 4 + alt * 0.33, z - 22], 64 + 5 * S(t), 0.055 * S(t * 1.6));
  light(493, 40, 215, "#ffda7745");
}
// Timeline (seconds): clock, ident, flight, entities, arrays, clocks, live UI, end card.
function cinem(t) {
  const tick = Math.floor(t * 20);
  if (t < 4) {
    logic.update(tick);
    chips.bulb.position.x = 6 * S(t * 3);
    if (t < 2) display(chips, [-8 + 3 * t, 1.3 + 0.5 * t, 2.8 + 2 * t], [-5.5 + t * 2, 0, 0], 49, -0.09);
    else display(chips, [2.6 * S(t), 7 + (t - 2) * 2, 9.5 - (t - 2) * 2.5], [1, 0, 0], 60, 0.04 * S(t));
    shade(0, 0, 0, 360, ["#0d08187f", "#11091e55", "#160611a1"]);
    light(80, 270, 266, "#e7251250");
    grain(t, 48);
    let u = t % 2,
      f = out(u / 0.28);
    ctx.save();
    ctx.translate(320, 172);
    ctx.scale(0.85 + f * 0.15, 0.85 + f * 0.15);
    ctx.translate(-320, -172);
    if (t < 2) {
      move("满速的世界，每秒", 320, 97, 21, snow, t / 0.24, "center");
      text("20", 282, 173, 104, green, "center");
      text("刻", 384, 183, 46, snow, "center");
    } else {
      move("留给每一刻的时间", 320, 97, 21, snow, u / 0.24, "center");
      text("50", 277, 173, 104, gold, "center");
      text("ms", 390, 186, 43, snow, "center");
    }
    ctx.restore();
    ticker(t);
    outline(t, "JAVA 26.3", gold);
  } else if (t < 8) {
    let q = t - 4;
    sky(q, 3);
    shade(0, 0, 0, 360, ["#162a5126", "#06210d27", "#051b18ad"]);
    leaves(q, 0.09 + q * 0.08);
    light(442, 12, 201, "#ffd56a78");
    grain(t, 64);
    namecard(q, false);
    fade(out((q - 0.65) / 0.42), () => {
      panel(169, 218, 302, 30, "#0d231ae5");
      text("用 Rust 从零写的 Minecraft 服务端", 320, 233, 16, snow, "center", false);
      text("Java 26.3   /   多岛并行   /   原生 + WASM 插件", 320, 270, 14, green, "center");
    });
  } else if (t < 14.5) {
    let q = t - 8;
    fly(q);
    shade(0, 0, 0, 360, ["#0b183747", "#00251300", "#08161a99"]);
    outline(t, "01   /   跑图", green);
    phase(1, "历史实测 · 场景还原", green);
    if (q < 2.2) {
      move("20 人同时起飞", 320, 156, 40, snow, q / 0.32, "center");
      move("跑图时，世界还能跑满吗？", 320, 208, 18, gold, (q - 0.2) / 0.32, "center");
    } else {
      shade(0, 0, 630, 0, ["#07172080", "#041a1a00", "#08132032"]);
      move("20 人飞行跑图", 29, 119, 26, snow, (q - 2.2) / 0.34);
      move(stats.flight[0].toFixed(2), 27, 179, 61, green, (q - 2.3) / 0.34);
      text("TPS", 183, 192, 20, snow);
      move("Bamboo  ·  主控刻率", 32, 225, 15, snow, (q - 2.4) / 0.4);
      card(371, 111, stats.flight, "TPS", q - 2.35, "跑图刻率  /  TPS", 20);
    }
    footer("Apple M4 Pro  ·  14 核  ·  48 GB    /    三轮中位数    /    此处仅比较 TPS");
  } else if (t < 22) {
    let q = t - 14.5;
    horde.update(tick);
    horde.inspectFront(q < 2.45);
    if (q < 2.45) {
      let radius = 11.5 + 8 * smo((q - 0.35) / 2.1);
      display(
        pit,
        [S(q * 0.24) * radius, 1.65 + 21 * smo((q - 0.68) / 1.64), C(q * 0.24) * radius],
        [0, 1.15, 0],
        55,
        0.012,
      );
    } else {
      let r = 19.85 - 3 * S(q * 0.64);
      display(pit, [r * S(q * 0.22), 12 + 7 * S(q * 0.61), r * C(q * 0.22)], [0, 1.6, 0], 51, 0, -273);
    }
    if (q < 2.45) shade(0, 75, 0, 350, ["#0b1b2433", "#07141c05", "#07101fee"]);
    else shade(0, 0, 500, 0, ["#050d1cf2", "#060f1caf", "#030a1100"]);
    outline(t, "02   /   实体", green);
    phase(2, "历史实测 · 场景还原", green);
    if (q < 2.45) {
      move("一个区块，塞进", 29, 213, 23, snow, q / 0.35);
      count(26, 267, 5000, 65, "只僵尸", q - 0.18, gold);
    } else {
      move("单区块  5,000 只僵尸", 28, 80, 22, snow, (q - 2.45) / 0.33);
      card(27, 110, stats.crowd, "TPS", q - 2.55, "实体压测  /  TPS", 20);
      move("Bamboo 峰值内存  " + Math.round(stats.rss[0]) + " MiB", 28, 273, 16, green, (q - 3) / 0.42);
    }
    footer("Apple M4 Pro  ·  14 核  ·  48 GB    /    三轮中位数    /    实体位置及动作示意");
  } else if (t < 29.5) {
    let q = t - 22;
    if (q < 2.5) {
      logic.update(tick);
      chips.bulb.position.x = 6 * S(t * 3);
      display(chips, [9 - q * 5, 6 + 3 * q, 10 + q * 1.7], [0, 0, 0], 48, -0.14 + 0.11 * q);
      light(230, 220, 282, "#ff211126");
      shade(0, 130, 0, 350, ["#10051600", "#070a19ce"]);
      move("15 × 15", 30, 223, 47, gold, q / 0.35);
      move("红石阵列，同时运行。", 32, 269, 24, snow, (q - 0.15) / 0.45);
    } else {
      let a = q - 2.5;
      stack.update(t);
      display(
        stack,
        [82 + 66 * out(a / 5), 52 + 51 * smo(a / 5), 94 + 48 * out(a / 5)],
        [18, 1, 12],
        54,
        -0.09 + 0.024 * a,
        243,
      );
      shade(650, 0, 68, 0, ["#12081ae6", "#0d041583", "#0b051000"]);
      count(351, 95, 2304, 48, "组", a, gold);
      card(354, 146, stats.array, "TPS", a - 0.65, "阵列同时运行  /  TPS", 20);
    }
    outline(t, "03   /   红石", gold);
    phase(3, "历史实测 · 场景还原", gold);
    footer("M4 Pro  ·  三轮中位数  /  Bamboo 缓存开  ·  Paper、Folia 开启 Alternate Current");
  } else if (t < 34) {
    let q = t - 29.5;
    clocks.update(t);
    display(clocks, [83 + q * 6, 62 - q * 6, 83 + q * 7], [3 + q * 4, 0, -24], 66, 0.045 * S(q), -118);
    shade(0, 0, 520, 0, ["#040a19ee", "#0c061b99", "#0b0e1800"]);
    outline(t, "04   /   高频时钟", gold);
    phase(4, "历史实测 · 场景还原", gold);
    move("8,000 台直线时钟", 25, 83, 24, snow, q / 0.28);
    card(27, 112, stats.clock, "核", q - 0.12, "平均 CPU 占用  /  核", 2.6);
    move("Bamboo 仍保持 " + stats.clockTps[0].toFixed(2) + " TPS", 28, 272, 16, green, (q - 0.47) / 0.5);
    footer("M4 Pro  ·  三轮中位数  /  Bamboo 缓存开  ·  Paper、Folia 开启 Alternate Current");
  } else if (t >= 42) {
    let q = t - 42;
    sky(q, 1);
    shade(0, 0, 0, 360, ["#261a0f10", "#11241b44", "#080b15bf"]);
    leaves(q, 0.46 - 0.065 * q);
    grain(t, 72);
    light(438, 21, 181, "#ffd37b55");
    namecard(q, true);
    move("开个服，叫上朋友。", 320, 215, 23, snow, (q - 0.52) / 0.5, "center");
    fade(out((q - 1.02) / 0.35), () => {
      panel(159, 246, 322, 35, "#071914ee");
      rect(159, 278, 322, 3, green);
      text("github.com/WJZ-P/Bamboo", 320, 263, 20, green, "center", false);
    });
    move("0.1.0-beta.1   /   Windows + Linux   /   开源测试版", 320, 306, 13, snow, (q - 1.18) / 0.55, "center");
  }
}
// Work from measured frame timestamps, not an assumed browser capture FPS.
async function actual(t) {
  let q = t - 34;
  const part = q < 2.5,
    ms = part
      ? lerp(0, marks.twenty + 450, q / 2.5)
      : lerp(marks.modal + 160, (marks.endModal ?? marks.normal + 2500) - 60, (q - 2.5) / 5.5);
  let i = src.findIndex((x) => x >= ms);
  i = i < 0 ? src.length - 1 : i;
  if (!live || live.i !== i) live = { i, a: await img("/capture/" + i + ".jpg") };
  rect(0, 0, 640, 360, "#0d1720");
  let h = part ? 290 : 343,
    w = (h * 16) / 9,
    x = part ? 0.5 * (640 - w) : -115,
    y = part ? 36 : 8;
  if (part) {
    sky(t * 0.1, 3);
    rect(0, 0, 640, 360, "#00130be0");
    rect(x - 2, y - 2, w + 4, h + 4, "#baf379");
    ctx.drawImage(live.a, x, y, w, h);
    text("本机实录    /    一键开服", x, 18, 14, green);
    text(recordingPlatform + "  ·  超平坦空服  ·  3 款插件", x + w, 18, 12, snow, "right");
    text("Bamboo  0.1.0-beta.1    /    Web 管理面板", 320, 343, 13, snow, "center");
  } else {
    ctx.drawImage(live.a, x, y, w, h);
    shade(304, 0, 640, 0, ["#0d172000", "#0d1720ff", "#0d1720ff"]);
    rect(429, 0, 211, 360, "#0d1720");
    text("●  实机录屏", 386, 74, 16, gold);
    move("在线调速", 386, 114, 28, snow, (q - 2.5) / 0.35);
    text("10", 386, 166, 38, ice);
    text("→", 449, 165, 24, snow);
    text("20", 490, 166, 38, ms >= marks.normal ? green : "#536271");
    text("TPS", 548, 171, 16, snow);
    panel(384, 202, 200, 30, "#040b0f");
    text(ms < marks.request20 ? "> tick rate 10" : "> tick rate 20", 395, 217, 16, green, "left", false);
    text(recordingPlatform + "  ·  超平坦空服", 386, 260, 14, snow);
    text("本机功能验证，非压测对比", 386, 282, 12, "#aec2c7");
  }
}
window.shot = async (t) => {
  ctx.setTransform(3, 0, 0, 3, 0, 0);
  ctx.imageSmoothingEnabled = true;
  ctx.globalAlpha = 1;
  if (t >= 34 && t < 42) await actual(t);
  else cinem(t);
  if (t < 34 || t >= 42) lens(t);
  if (t >= 8 && t < 34) {
    fade(0.64, () => {
      rect(488, 47, 130, 1, "#ffffff77");
      rect(488 + 130 * (t % 1), 45, 3, 5, "#f4ffdb");
    });
  }
  if (t >= 8 && t < 10.2) {
    const R = rand(177);
    for (let k = 0; k < 85; k++) {
      let a = R() * pi * 2,
        s = (t * 1.32 + R()) % 1,
        r = 150 + 250 * s,
        l = 5 + 42 * s;
      ctx.beginPath();
      ctx.moveTo(320 + C(a) * r * 1.35, 180 + S(a) * r);
      ctx.lineTo(320 + C(a) * (r + l) * 1.35, 180 + S(a) * (r + l));
      ctx.lineWidth = 0.7;
      ctx.strokeStyle = "rgba(255,255,200," + 0.25 * S(pi * s) + ")";
      ctx.stroke();
    }
  }
  if (t >= 24.5 && t < 34) {
    light(120 + 170 * S(1.3 * t), 55 + 80 * S(1.2 * t), 205, "#fd683436");
    grain(t, 27);
  }

  for (let hit of [2, 4, 8, 10.2, 14.5, 16.95, 22, 24.5, 29.5, 34, 36.5, 42]) {
    let d = t - hit;
    if (d >= 0 && d < 0.18) fade((1 - d / 0.18) ** 3 * 0.42, () => rect(0, 0, 640, 360, "#ffefd0"));
  }
  for (let hit of [4, 14.5, 22, 34, 42]) wipe(t, hit, hit === 22 ? "#ff9a40" : green);
  if (t < 0.23) fade(1 - out(t / 0.23), () => rect(0, 0, 640, 360, "black"));
  if (t > 47.36) fade(smo((t - 47.36) / 0.6), () => rect(0, 0, 640, 360, "#020804"));
};
