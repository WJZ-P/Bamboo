// Original block models. Only the sampling rate comes from measured ticks.
// No client textures, recordings or captured entity trajectories.
import * as T from "three";
import { circuit, machine, spawnCell } from "./layout.mjs";

const box = new T.BoxGeometry();
const vector = new T.Vector3();
const matrix = new T.Matrix4();
const tint = new T.Color();

function blocks(scene, opacity = 1) {
  const batch = [];
  function add(x, y, z, w, h, d, color) {
    batch.push([x, y, z, w, h, d, color]);
  }
  function finish() {
    const material = new T.MeshLambertMaterial({ transparent: opacity < 1, opacity, depthWrite: opacity === 1 });
    const mesh = new T.InstancedMesh(box, material, batch.length);
    batch.forEach(([x, y, z, w, h, d, color], i) => {
      mesh.setMatrixAt(i, matrix.makeScale(w, h, d).setPosition(x, y, z));
      mesh.setColorAt(i, tint.set(color));
    });
    scene.add(mesh);
    return mesh;
  }
  return { add, finish };
}

// One rig per mob. Limbs rotate about the hips and shoulders on integer ticks on the GPU.
function crowd(scene, count, spread) {
  const pos = [],
    rgb = [],
    joints = [];
  const cube = box.toNonIndexed();
  const part = (x, y, z, w, h, d, shade, limb = 0) => {
    const { position, normal } = cube.attributes;
    for (let i = 0; i < position.count; i++) {
      vector.fromBufferAttribute(position, i);
      pos.push(x + vector.x * w, y + vector.y * h, z + vector.z * d);
      const brightness = normal.getY(i) > 0 ? 1.12 : normal.getZ(i) > 0 ? 0.89 : normal.getX(i) < 0 ? 0.7 : 0.53;
      tint.set(shade).multiplyScalar(brightness);
      rgb.push(tint.r, tint.g, tint.b);
      joints.push(limb);
    }
  };
  part(0, 1.55, 0, 0.63, 0.57, 0.59, 0x78ac56);
  part(0, 1.82, 0, 0.64, 0.09, 0.61, 0x5c873e);
  part(0, 1.42, 0.3, 0.22, 0.072, 0.025, 0x20362d);
  part(0, 1, 0, 0.56, 0.61, 0.32, 0x238e94);
  for (const side of [-1, 1]) {
    part(0.16 * side, 1.6, 0.303, 0.111, 0.087, 0.03, 0xffed92);
    part(0.144 * side, 0.36, 0, 0.242, 0.72, 0.28, 0x514685, side);
    part(0.39 * side, 1.15, 0.31, 0.207, 0.21, 0.82, 0x70a84d, side * 2);
  }
  cube.dispose();
  const geo = new T.InstancedBufferGeometry();
  geo.setAttribute("position", new T.Float32BufferAttribute(pos, 3));
  geo.setAttribute("tint", new T.Float32BufferAttribute(rgb, 3));
  geo.setAttribute("joint", new T.Float32BufferAttribute(joints, 1));
  const origins = [],
    columns = 100;
  for (let i = 0; i < count; i++) {
    const level = Math.floor(i / 196);
    const [cx, cz] = spawnCell(i);
    // Summons repeat the same 14×14 positions. Separate overlaps slightly for visibility.
    const x = spread ? ((i % columns) - 49.5) * 1.25 : cx + 0.33 * Math.sin(level * 2.4 + i);
    const z = spread ? Math.floor(i / columns) - (count / columns - 1) / 2 : cz + 0.33 * Math.cos(level * 1.7 + i);
    origins.push(x, z, (i * 2.39996) % 6.283, spread ? 0 : level * 0.021);
  }
  geo.instanceCount = count;
  geo.setAttribute("origin", new T.InstancedBufferAttribute(new Float32Array(origins), 4));
  const tick = { value: 0 };
  const material = new T.ShaderMaterial({
    uniforms: { tick },
    vertexShader: `
    uniform float tick;
    attribute vec4 origin;
    attribute float joint;
    attribute vec3 tint;
    varying vec3 light;
    void main(){
      float phase=origin.z;
      float a=tick*.36+phase;
      vec3 p=position;
      float angle=joint*sin(a)*(abs(joint)>1.5?.086:.29);
      float pivot=abs(joint)>1.5?1.15:.71;
      p.y-=pivot;
      p.yz=mat2(cos(angle),sin(angle),-sin(angle),cos(angle))*p.yz;
      p.y+=pivot;
      float yaw=.36+sin(phase)*.8+.15*sin(a*.36);
      p.xz=mat2(cos(yaw),-sin(yaw),sin(yaw),cos(yaw))*p.xz;
      p+=vec3(origin.x+.11*sin(a*.6),origin.w+.13*abs(cos(a)),origin.y+.08*cos(a));
      light=tint*(.83+.26*sin(phase*4.));
      gl_Position=projectionMatrix*modelViewMatrix*vec4(p,1.);
    }`,
    fragmentShader: `varying vec3 light;
    void main(){
      gl_FragColor=vec4(light,1.);
      #include <colorspace_fragment>
    }`,
  });
  const mesh = new T.Mesh(geo, material);
  mesh.frustumCulled = false;
  scene.add(mesh);
  const solid = blocks(scene);
  if (spread) {
    const rows = count / 100;
    for (let i = 0; i < 10; i++) {
      solid.add((i - 4.5) * 12.5, -0.45, 0, 12.2, 0.8, rows + 0.5, i % 2 ? 0x40515e : 0x344653);
    }
  } else {
    // Glass floor, walls and the single observation perch, local coordinates in the 16×16 chunk.
    const glass = blocks(scene, 0.17);
    for (let i = 0; i < 16; i++)
      for (let j = 0; j < 16; j++) {
        solid.add(i - 7.5, -0.5, j - 7.5, 1, 1, 1, [0x5e8086, 0x507479, 0x496170][(i * 17 + j * 5) % 3]);
      }
    for (const s of [-1, 1]) {
      glass.add(s * 7.5, 2, 0, 1, 4, 16, 0x97ecff);
      glass.add(0, 2, s * 7.5, 14, 4, 1, 0x97ecff);
      for (let i = -7.5; i <= 7.5; i++) {
        const color = i % 2 === -0.5 ? 0xa3deef : 0x80bccf;
        solid.add(s * 7.5, 4.04, i, 1, 0.1, 1, color);
        solid.add(i, 4, s * 7.5, 1, 0.1, 1, color);
        for (const y of [1, 2, 3]) {
          solid.add(s * 8, y, i, 0.048, 0.025, 1, 0x99cfdf);
          solid.add(i, y, s * 8, 1, 0.025, 0.048, 0x99cfdf);
        }
        for (const edge of [-8, 8]) {
          solid.add(edge, 2, i, 0.036, 4, 0.03, 0x83bacb);
          solid.add(i, 2, edge, 0.03, 4, 0.036, 0x83bacb);
        }
      }
    }
    glass.finish();
    solid.add(0.5, 3.5, 0.5, 1, 1, 1, 0x999991);
    solid.add(0.5, 5, 0.5, 0.66, 0.72, 0.36, 0xf5862d);
    solid.add(0.5, 5.65, 0.5, 0.62, 0.59, 0.62, 0xf4bb85);
    solid.add(0.5, 5.93, 0.5, 0.67, 0.2, 0.65, 0x713e25);
    for (const side of [-1, 1]) {
      solid.add(0.5 + 0.15 * side, 4.35, 0.5, 0.27, 0.7, 0.3, 0x423456);
      solid.add(0.5 + 0.42 * side, 5, 0.5, 0.2, 0.65, 0.3, 0xffb647);
      solid.add(0.5 + 0.16 * side, 5.64, 0.817, 0.09, 0.08, 0.03, 0x281e27);
    }
  }
  solid.finish();
  return {
    span: spread ? 135 : 25,
    height: spread ? 0.6 : 1.6,
    update: (t) => {
      tick.value = t;
    },
  };
}

function redstone(scene, kind, count, overview) {
  const base = blocks(scene),
    power = blocks(scene),
    output = blocks(scene);
  const array = kind === "arrays",
    center = array ? 8.5 : 7;
  if (overview) {
    // One board per physical machine, with the extra rows in their measured positions.
    const pts = Array.from({ length: count }, (_, i) => machine(kind, i));
    const bounds = new T.Box3();
    pts.forEach((v) => bounds.expandByPoint(vector.fromArray(v)));
    const c = bounds.getCenter(new T.Vector3());
    pts.forEach(([x, y, z], i) => {
      x -= c.x;
      y -= c.y;
      z -= c.z;
      base.add(x, y, z, array ? 15 : 12, 1, array ? 15 : 1, i % 2 ? 0x76808e : 0x606b72);
      power.add(x, y + 0.6, z, array ? 13 : 12, 0.25, array ? 13 : 1, 0xb9281e);
      output.add(x + (array ? 8 : 6.5), y + 0.6, z, 1.1, 1.1, 1.1, 0xffc65c);
    });
  } else {
    const palette = [0x93969a, 0x858991, 0xa0a1a5, 0x8f9499];
    for (const [type, col, z] of circuit(kind)) {
      const x = col - center;
      if (type === "observer") {
        base.add(x, 0.5, z, 0.992, 1, 1, 0x474d55);
        base.add(x, 0.91, z, 0.94, 0.17, 0.92, 0x818a93);
        base.add(x, 0.52, 0.505, 0.76, 0.56, 0.03, 0x656a70);
        for (let step = -1; step <= 1; step++)
          base.add(
            x + (1 - Math.abs(step)) * (col ? 1 : -1) * 0.2,
            1.02,
            z + step * 0.16,
            0.19,
            0.05,
            0.16,
            0x333645,
          );
        power.add(x, 0.5, 0.53, 0.23, 0.21, 0.03, 0xc11312);
      } else if (type === "lamp") {
        base.add(x, 0.5, z, 1, 1, 1, 0x6e3926);
        for (const u of [-0.21, 0.21])
          for (const v of [-0.21, 0.21]) {
            output.add(x + u, 1.01, v, 0.33, 0.025, 0.33, 0xffda72);
            output.add(x + u, 0.5 + v, 0.51, 0.33, 0.33, 0.02, 0xffc758);
            output.add(x + 0.51, 0.5 + u, v, 0.02, 0.33, 0.33, 0xffb453);
          }
      } else {
        base.add(x, -0.5, z, 0.998, 1, 0.998, palette[(col * 7 + z * 5 + 40) % 4]);
        base.add(x + 0.17, -0.38, z + 0.5, 0.31, 0.21, 0.012, 0x6a6e76);
        base.add(x - 0.24, 0.005, z + 0.25, 0.28, 0.01, 0.13, 0xb1b3b2);
        if (type === "repeater") {
          base.add(x, 0.09, z, 1, 0.18, 1, 0xebe1cb);
          for (const dx of [-0.26, 0.26]) {
            base.add(x + dx, 0.34, z, 0.13, 0.33, 0.13, 0x57352b);
            power.add(x + dx, 0.54, z, 0.24, 0.25, 0.24, 0xe40802);
          }
        } else {
          const distance = col - 2 + Math.abs(z);
          const line = array && distance > 14 ? base : power;
          const color = distance > 14 ? 0x6c1819 : distance > 9 ? 0xab2020 : 0xd52719;
          line.add(x, 0.035, z, 1, 0.055, 0.15, color);
          line.add(x, 0.06, z, 0.34, 0.075, 0.34, color);
          if (array) line.add(x, 0.035, z, 0.15, 0.055, 1, color);
        }
      }
    }
  }
  base.finish();
  const wire = power.finish(),
    lamp = output.finish();
  return {
    span: overview ? (array ? 480 : 300) : array ? 30 : 18,
    height: 0,
    update(tick) {
      // Keep the overview stable. Thousands of simultaneous flashing lamps obscure the layout.
      if (overview) return;
      const on = (tick + (array ? 2 : 0)) % 6 < 2;
      wire.material.color.setScalar(on ? 1 : 0.5);
      wire.material.emissive.setHex(on ? 0x581100 : 0x100000);
      lamp.material.color.setScalar(on ? 1.2 : 0.34);
      lamp.material.emissive.setHex(on ? 0xff8e1c : 0x311805);
    },
  };
}

export function mount(canvas) {
  const renderer = new T.WebGLRenderer({ canvas, antialias: false, alpha: true, powerPreference: "low-power" });
  const scene = new T.Scene();
  const camera = new T.OrthographicCamera(-1, 1, 1, -1, 0.1, 3000);
  let world,
    yaw,
    pitch,
    zoom = 1,
    drag,
    config;
  const focus = new T.Vector3();
  function reset() {
    focus.set(0, 0, 0);
    zoom = 1;
    yaw = config.wide ? -0.22 : config.kind === "clocks" ? 0.32 : 0.58;
    pitch = config.wide ? 0.43 : config.kind === "arrays" ? 0.82 : 0.48;
  }
  function rebuild(next) {
    scene.traverse((obj) => {
      if (obj.geometry && obj.geometry !== box) obj.geometry.dispose();
      obj.material?.dispose();
      if (obj.isInstancedMesh) obj.dispose();
    });
    scene.clear();
    const sun = new T.DirectionalLight(0xfff3dc, 2.25);
    sun.position.set(-2, 4, 2);
    scene.add(sun, new T.HemisphereLight(0xf7feff, 0x9d9183, 1.55));
    config = next;
    reset();
    world =
      next.kind === "crowd"
        ? crowd(scene, next.count, next.wide)
        : redstone(scene, next.kind, next.count, next.wide);
    canvas.dataset.instances = next.wide || next.kind === "crowd" ? next.count : 1;
  }
  function draw(ticks) {
    if (!world || !canvas.clientWidth) return;
    const width = canvas.clientWidth,
      height = canvas.clientHeight;
    const factor = Math.min(devicePixelRatio, 1.5, 940 / width);
    const w = Math.round(width * factor),
      h = Math.round(height * factor);
    if (canvas.width !== w || canvas.height !== h) renderer.setSize(w, h, false);
    const panes = Array.isArray(ticks) ? ticks : [ticks];
    const multi = panes.length > 1;
    const stack = multi && ((config.kind === "clocks" && !config.wide) || width < 510);
    renderer.setScissorTest(false);
    renderer.clear();
    renderer.setScissorTest(true);
    canvas.parentElement.classList.toggle("stacked", stack);
    const band = Math.round(factor * (multi ? 48 : 34));
    const available = h - 2 * band;
    const pw = stack ? w : Math.floor(w / panes.length);
    const ph = stack ? Math.floor(available / panes.length) : available;
    const aspect = pw / ph;
    const clock = config.kind === "clocks" && !config.wide;
    const ideal = clock
      ? 2.6
      : config.wide
        ? config.kind === "crowd"
          ? 1.9
          : 1.33
        : config.kind === "arrays"
          ? 1.33
          : 1.5;
    const span = (world.span * Math.max(1, aspect / ideal)) / zoom;
    camera.left = -span / 2;
    camera.right = span / 2;
    camera.top = span / aspect / 2;
    camera.bottom = -camera.top;
    camera.position.set(
      650 * Math.sin(yaw) * Math.cos(pitch),
      world.height + 650 * Math.sin(pitch),
      650 * Math.cos(yaw) * Math.cos(pitch),
    );
    camera.position.add(focus);
    camera.lookAt(focus.x, world.height + focus.y, focus.z);
    camera.updateProjectionMatrix();
    panes.forEach((tick, i) => {
      const x = stack ? 0 : i * pw;
      const y = band + (stack ? (2 - i) * ph : 0);
      renderer.setViewport(x, y, pw, ph);
      renderer.setScissor(x, y, pw, ph);
      world.update(tick);
      renderer.render(scene, camera);
    });
  }
  canvas.addEventListener("pointerdown", (e) => {
    canvas.setPointerCapture(e.pointerId);
    drag = [e.clientX, e.clientY, yaw, pitch];
  });
  canvas.addEventListener("pointermove", (e) => {
    if (!drag || !canvas.hasPointerCapture(e.pointerId)) return;
    yaw = drag[2] + (e.clientX - drag[0]) * 0.012;
    pitch = Math.max(0.07, Math.min(1.55, drag[3] + (e.clientY - drag[1]) * 0.009));
    config.invalidate();
  });
  canvas.addEventListener("lostpointercapture", () => {
    drag = null;
  });
  return {
    rebuild,
    draw,
    control(action) {
      if (action === "reset") reset();
      if (action === "mob") {
        focus.set(0, -0.22, 6.6);
        yaw = 0.08;
        pitch = 0.12;
        zoom = 3.2;
      }
      if (action === "perch") {
        focus.set(0.5, 2.6, 0.5);
        yaw = 0.55;
        pitch = 0.37;
        zoom = 2;
      }
      if (action === "driver" || action === "lamp") {
        const array = config.kind === "arrays";
        const lamp = action === "lamp";
        const offset = (array ? 7.7 : 6.3) * (lamp ? 1 : -1);
        focus.set(offset, 0.32, 0);
        yaw = lamp ? 0.83 : -0.74;
        pitch = 0.51;
        zoom = array ? 4.6 : 2.85;
      }
      if (action === "in" || action === "out")
        zoom = Math.min(6, Math.max(0.5, zoom * (action === "in" ? 1.25 : 0.8)));
      if (action === "left" || action === "right") yaw += action === "left" ? -0.24 : 0.24;
      if (action === "top") {
        reset();
        pitch = 1.54;
        yaw = 0;
      }
    },
  };
}
