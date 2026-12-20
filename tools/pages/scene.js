// Block positions come from the workload generator. Motion illustrates the
// measured tick rate; it is not a recording of entity paths.
import * as T from "three";
import { circuit, machine, spawnCell } from "./layout.mjs";
import { block, enclosure, humanoid, observer, place, repeater, texture } from "./materials.js";

function batch(scene, geometry, material, locations) {
  const mesh = new T.InstancedMesh(geometry, material, locations.length);
  const matrix = new T.Matrix4();
  locations.forEach(([x, y, z], i) => mesh.setMatrixAt(i, matrix.makeTranslation(x, y, z)));
  scene.add(mesh);
  return mesh;
}

// Share one textured rig and one draw call for the entire horde, including
// the spread view. Swing arms and legs around their joints on integer ticks.
function crowd(scene, count, spread) {
  const body = humanoid(true);
  const geo = new T.InstancedBufferGeometry();
  geo.setIndex(body.index);
  for (const [name, attr] of Object.entries(body.attributes)) geo.setAttribute(name, attr);
  const origins = [], columns = 100;
  for (let i = 0; i < count; i++) {
    const level = Math.floor(i / 196);
    const [cx, cz] = spawnCell(i);
    // Summons repeat the same 14×14 positions. Separate overlaps slightly for visibility.
    const x = spread ? ((i % columns) - 49.5) * 1.25 : cx + 0.08 * Math.sin(level * 2.4 + i);
    const z = spread ? Math.floor(i / columns) - (count / columns - 1) / 2 : cz + 0.08 * Math.cos(level * 1.7 + i);
    origins.push(x, z, (i * 2.39996) % 6.283, spread ? 0 : level * 0.004);
  }
  geo.instanceCount = count;
  geo.setAttribute("origin", new T.InstancedBufferAttribute(new Float32Array(origins), 4));
  const tick = { value: 0 }, inspect = { value: false };
  const material = new T.ShaderMaterial({
    uniforms: { tick, inspect, skin: { value: texture("zombie") } },
    vertexShader: `
    uniform float tick;
    uniform bool inspect;
    attribute vec4 origin;
    attribute float joint;
    varying vec2 texel;
    varying float light;
    void main(){
      float phase=origin.z;
      float a=tick*.36+phase;
      vec3 p=position;
      float angle=joint*sin(a)*(abs(joint)>1.5?.070:.29);
      float pivot=abs(joint)>1.5?1.375:.75;
      p.y-=pivot;
      p.yz=mat2(cos(angle),sin(angle),-sin(angle),cos(angle))*p.yz;
      p.y+=pivot;
      // Pull one row clear of the overlapping summons for the close-up only.
      bool front=inspect && gl_InstanceID>=182 && gl_InstanceID<196;
      float yaw=front ? .18*sin(phase)+.1 : .36+sin(phase)*.8+.15*sin(a*.36);
      p.xz=mat2(cos(yaw),-sin(yaw),sin(yaw),cos(yaw))*p.xz;
      p+=vec3(origin.x+.04*sin(a*.6),origin.w+.065*abs(cos(a)),origin.y+.04*cos(a));
      if(front) p.z+=7.65-origin.y;
      texel=uv;
      float shade=normal.y>0.5?1.0:(normal.z>0.5?.90:(normal.x<-.5?.72:.58));
      light=shade*(.94+.10*sin(phase*4.));
      gl_Position=projectionMatrix*modelViewMatrix*vec4(p,1.);
    }`,
    fragmentShader: `
    uniform sampler2D skin;
    varying vec2 texel;
    varying float light;
    void main(){
      gl_FragColor=vec4(texture2D(skin,texel).rgb*light,1.);
      #include <colorspace_fragment>
    }`,
  });
  const mesh = new T.Mesh(geo, material);
  mesh.frustumCulled = false;
  scene.add(mesh);
  const nearWall = spread ? [] : enclosure(scene);
  if (spread) {
    const rows = count / columns;
    const floor = new T.PlaneGeometry(12, rows);
    const uv = floor.attributes.uv;
    for (let i = 0; i < uv.count; i++) uv.setXY(i, uv.getX(i) * 12, (1 - uv.getY(i)) * rows);
    batch(scene, floor.rotateX(-Math.PI / 2), block("stone"), Array.from({length: 10}, (_, i) => [(i - 4.5) * 12.5, 0, 0]));
  }
  return {
    span: spread ? 135 : 25,
    height: spread ? 0.6 : 1.6,
    inspectFront(active) {
      inspect.value = active;
      for (const part of nearWall) part.visible = !active;
    },
    update: (t) => { tick.value = t; },
  };
}

function redstone(scene, kind, count, overview) {
  const array = kind === "arrays";
  if (overview) {
    // Keep the overview schematic and stable: three batches even for 8,000 clocks.
    const machines = Array.from({ length: count }, (_, i) => machine(kind, i));
    const bounds = new T.Box3(), vector = new T.Vector3();
    machines.forEach(v => bounds.expandByPoint(vector.fromArray(v)));
    const center = bounds.getCenter(vector);
    const board = machines.map(([x, y, z]) => [x - center.x, y - center.y, z - center.z]);
    const w = array ? 15 : 12, d = array ? 15 : 1;
    batch(scene, new T.BoxGeometry(w, 1, d), block("stone"), board);
    batch(scene, new T.BoxGeometry(w, 0.2, d), new T.MeshLambertMaterial({ color: 0xb9281e }),
      board.map(([x, y, z]) => [x, y + 0.6, z]));
    batch(scene, new T.BoxGeometry(), block("redstone_lamp_on"),
      board.map(([x, y, z]) => [x + (w + 1) / 2, y + 0.6, z]));
    return { span: array ? 480 : 300, height: 0, update() {} };
  }

  const updates = [], supports = [], lit = [], dark = [];
  const lamp = block("redstone_lamp");
  for (const [type, col, z] of circuit(kind)) {
    const x = col - (array ? 8.5 : 7);
    if (type === "observer") {
      updates.push(observer(scene, x, col === 0));
    } else if (type === "lamp") {
      place(scene, new T.BoxGeometry(), lamp, x, 0.5, z);
    } else {
      supports.push([x, -0.5, z]);
      if (type === "repeater") updates.push(repeater(scene, x));
      else {
        const distance = col - 2 + Math.abs(z);
        (distance > 14 ? dark : lit).push([x, 0.25 / 16, z, distance]);
      }
    }
  }
  batch(scene, new T.BoxGeometry(), block("stone"), supports);
  const dust = new T.PlaneGeometry().rotateX(-Math.PI / 2);
  const uv = dust.attributes.uv;
  for (let i = 0; i < uv.count; i++) uv.setY(i, 1 - uv.getY(i));
  const name = array ? "cross" : "wire";
  const wire = batch(scene, dust, new T.MeshBasicMaterial({ map: texture(name), alphaTest: 0.5 }), lit);
  const color = new T.Color();
  lit.forEach(([, , , distance], i) => {
    const level = Math.min(1, (15 - distance + Number(array)) / 15);
    wire.setColorAt(i, color.setRGB(0.4 + 0.6 * level, Math.max(0, 0.7 * level ** 2 - 0.5), 0, T.SRGBColorSpace));
  });
  if (dark.length) batch(scene, dust, new T.MeshBasicMaterial({ map: texture(name), color: 0x4c0000, alphaTest: 0.5 }), dark);
  return {
    span: array ? 30 : 18,
    height: 0,
    update(tick) {
      const on = (tick + (array ? 2 : 0)) % 6 < 2;
      for (const update of updates) update(on);
      wire.material.color.setScalar(on ? 1 : 0.25);
      lamp.map = texture(on ? "redstone_lamp_on" : "redstone_lamp");
    },
  };
}

export function mount(canvas) {
  const renderer = new T.WebGLRenderer({ canvas, antialias: false, alpha: true, powerPreference: "low-power" });
  renderer.setClearColor(0, 0);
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
    world?.inspectFront?.(false);
    focus.set(0, 0, 0);
    zoom = 1;
    yaw = config.wide ? -0.22 : config.kind === "clocks" ? 0.32 : 0.58;
    pitch = config.wide ? 0.43 : config.kind === "arrays" ? 0.82 : 0.48;
  }
  function rebuild(next) {
    const resources = new Set();
    scene.traverse((obj) => {
      if (obj.geometry) resources.add(obj.geometry);
      if (Array.isArray(obj.material)) obj.material.forEach(m => resources.add(m));
      else if (obj.material) resources.add(obj.material);
      if (obj.isInstancedMesh) obj.dispose();
    });
    for (const resource of resources) resource.dispose();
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
    // Orbit opposite the horizontal drag so the near side follows the pointer.
    yaw = drag[2] - (e.clientX - drag[0]) * 0.012;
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
        world.inspectFront(true);
        focus.set(0, -0.4, 7.6);
        yaw = 0.08;
        pitch = 0.08;
        zoom = 4.5;
      }
      if (action === "perch") {
        world.inspectFront(false);
        focus.set(0.5, 3.05, 0.5);
        yaw = 0.38;
        pitch = 0.23;
        zoom = 3.2;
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
      if (action === "left" || action === "right") yaw += action === "left" ? 0.24 : -0.24;
      if (action === "top") {
        reset();
        pitch = 1.54;
        yaw = 0;
      }
    },
  };
}
