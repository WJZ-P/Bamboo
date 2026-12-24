import { t } from "../i18n";
import { FRAGMENT_SHADER, VERTEX_SHADER } from "./shader";
import { generateTerrain, riverX, SEA_LEVEL, WORLD_SIZE } from "./terrain";

/**
 * 背景世界的渲染器：建 WebGL2 上下文、上传地形、管帧循环和省电。
 *
 * - 画布分辨率很低（每个「大像素」至少 2 个 CSS 像素，总像素数有上限），再整数倍放大；
 * - 每秒 30 帧。像素块这么大、镜头这么慢，60 帧看不出区别，显卡要多花一倍；
 * - `setMoving(false)` 时镜头缓缓停下，停稳后一帧都不画；尺寸、昼夜变了才补画；
 * - 显卡跟不上时先把大像素调大两档，还不行就停在静止画面，把机器让给服务端；
 * - 昼夜由 `setDay` 驱动，中间用缓动过渡，太阳升、月亮落各走各的仰角。
 *
 * The backdrop renderer: owns the WebGL2 context, the terrain texture, the frame loop
 * and the power-saving policy. It draws 30 frames a second while moving and nothing at
 * all once the camera has coasted to a stop.
 */

/** 两帧之间的毫秒数。 */
const FRAME_MS = 1000 / 30;
/** 镜头起步和停下各用多少秒。 */
const EASE_SECONDS = 0.7;
/** 每隔这么久看一次帧率，低于 `SLOW_FPS` 就降一档。 */
const SAMPLE_MS = 2000;
const SLOW_FPS = 20;

const PIXEL_BUDGET = 232_000;
const MIN_SCALE = 2;
const MAX_DEGRADE = 2;
/** 相机沿河飞的速度，格每秒。 */
const TRAVEL_SPEED = 1.35;
const LOOK_AHEAD = 24;
const CAMERA_HEIGHT = SEA_LEVEL + 6.2;
const VERTICAL_FOV = (56 * Math.PI) / 180;
const DAY_TRANSITION_MS = 2600;

type Vec3 = [number, number, number];

const normalize = ([x, y, z]: Vec3): Vec3 => {
  const length = Math.hypot(x, y, z) || 1;
  return [x / length, y / length, z / length];
};

const cross = (a: Vec3, b: Vec3): Vec3 => [
  a[1] * b[2] - a[2] * b[1],
  a[2] * b[0] - a[0] * b[2],
  a[0] * b[1] - a[1] * b[0],
];

const fromAngles = (azimuth: number, elevation: number): Vec3 => [
  Math.sin(azimuth) * Math.cos(elevation),
  Math.sin(elevation),
  Math.cos(azimuth) * Math.cos(elevation),
];

const easeInOutCubic = (t: number) => (t < 0.5 ? 4 * t * t * t : 1 - (-2 * t + 2) ** 3 / 2);
const lerp = (a: number, b: number, t: number) => a + (b - a) * t;
const radians = (degrees: number) => (degrees * Math.PI) / 180;

const UNIFORMS = [
  "uTerrain",
  "uRes",
  "uCam",
  "uRight",
  "uUp",
  "uFwd",
  "uTime",
  "uDay",
  "uLight",
  "uLightAmt",
  "uSunDir",
  "uMoonDir",
  "uCloud",
] as const;

type UniformName = (typeof UNIFORMS)[number];

function createShader(gl: WebGL2RenderingContext, type: number, source: string) {
  const shader = gl.createShader(type);
  if (!shader) {
    throw new Error(t("创建着色器失败", "Could not create a shader"));
  }
  gl.shaderSource(shader, source);
  gl.compileShader(shader);
  return shader;
}

/**
 * 没有显卡的机器（远程桌面、云主机）会用 CPU 模拟 WebGL，光线步进能吃掉六个核，帧率却还跟得上，
 * 只看帧率发现不了。浏览器也不一定当它是「性能太差」，所以再看一眼渲染器的名字。
 *
 * Without a GPU the browser emulates WebGL on the CPU. Ray marching then takes six cores
 * at a perfectly good frame rate, and `failIfMajorPerformanceCaveat` does not always catch it.
 */
function isSoftware(gl: WebGL2RenderingContext) {
  const info = gl.getExtension("WEBGL_debug_renderer_info");
  const name = String(gl.getParameter(info ? info.UNMASKED_RENDERER_WEBGL : gl.RENDERER));
  return /swiftshader|llvmpipe|softpipe|lavapipe|software|basic render/i.test(name);
}

interface WorldEvents {
  /** 着色器编译好、第一帧画出来了。 */
  onReady: () => void;
  /** 着色器编译或链接失败，调用方应该退回静态背景。 */
  onFail: (reason: unknown) => void;
}

export class WorldRenderer {
  private readonly canvas: HTMLCanvasElement;
  private readonly gl: WebGL2RenderingContext;
  private readonly events: WorldEvents;
  private program: WebGLProgram | null = null;
  private shaders: WebGLShader[] = [];
  /** 着色器还在后台编译，编译完之前不画。 */
  private compiling = true;
  private announced = false;
  private texture: WebGLTexture | null = null;
  private buffer: WebGLBuffer | null = null;
  private vertexArray: WebGLVertexArrayObject | null = null;
  private uniforms = {} as Record<UniformName, WebGLUniformLocation | null>;

  private cssWidth = 0;
  private cssHeight = 0;
  private scale = MIN_SCALE;
  private degrade = 0;
  /** 降到最粗还是跟不上，以后只画静止画面。 */
  private exhausted = false;

  private moving = false;
  /** 镜头速度，0 到 1，起步和停下时渐变。 */
  private pace = 0;
  private hidden = false;
  private disposed = false;
  private lost = false;
  private frame = 0;
  private timer = 0;
  private dirty = true;

  private lastRender = 0;
  /** 相机沿河走过的距离和动画时钟，都只在真的画了一帧时才往前走。 */
  private travel = 37;
  private clock = 0;
  private cloudX = 0;
  private cloudZ = 0;

  private day = 0;
  private dayFrom = 0;
  private dayTo = 0;
  private dayStart = -1;

  private sampleStart = -1;
  private sampledFrames = 0;

  /**
   * 拿不到 WebGL2 时直接抛错。着色器在后台编译（有 `KHR_parallel_shader_compile` 时不卡
   * 主线程），结果通过 `events` 通知：成功后画出第一帧调 `onReady`，失败调 `onFail`。
   */
  constructor(canvas: HTMLCanvasElement, initialDay: number, events: WorldEvents) {
    const gl = canvas.getContext("webgl2", {
      alpha: false,
      antialias: false,
      depth: false,
      stencil: false,
      powerPreference: "low-power",
      preserveDrawingBuffer: false,
      failIfMajorPerformanceCaveat: true,
    });
    if (!gl || isSoftware(gl)) {
      throw new Error(t("这台设备没有可用的显卡加速", "No GPU acceleration on this device"));
    }
    this.canvas = canvas;
    this.gl = gl;
    this.events = events;
    this.day = this.dayFrom = this.dayTo = initialDay;
    this.setUp();
    canvas.addEventListener("webglcontextlost", this.onContextLost);
    canvas.addEventListener("webglcontextrestored", this.onContextRestored);
  }

  private setUp() {
    const { gl } = this;
    const vertex = createShader(gl, gl.VERTEX_SHADER, VERTEX_SHADER);
    const fragment = createShader(gl, gl.FRAGMENT_SHADER, FRAGMENT_SHADER);
    const program = gl.createProgram();
    if (!program) {
      throw new Error(t("创建着色器程序失败", "Could not create the shader program"));
    }
    gl.attachShader(program, vertex);
    gl.attachShader(program, fragment);
    gl.bindAttribLocation(program, 0, "aPosition");
    gl.linkProgram(program);
    this.program = program;
    this.shaders = [vertex, fragment];
    this.compiling = true;

    // 一个盖住整个画面的大三角形。
    this.vertexArray = gl.createVertexArray();
    gl.bindVertexArray(this.vertexArray);
    this.buffer = gl.createBuffer();
    gl.bindBuffer(gl.ARRAY_BUFFER, this.buffer);
    gl.bufferData(gl.ARRAY_BUFFER, new Float32Array([-1, -1, 3, -1, -1, 3]), gl.STATIC_DRAW);
    gl.enableVertexAttribArray(0);
    gl.vertexAttribPointer(0, 2, gl.FLOAT, false, 0, 0);

    this.texture = gl.createTexture();
    gl.activeTexture(gl.TEXTURE0);
    gl.bindTexture(gl.TEXTURE_2D, this.texture);
    gl.pixelStorei(gl.UNPACK_ALIGNMENT, 1);
    gl.texImage2D(
      gl.TEXTURE_2D,
      0,
      gl.RGBA8,
      WORLD_SIZE,
      WORLD_SIZE,
      0,
      gl.RGBA,
      gl.UNSIGNED_BYTE,
      generateTerrain(),
    );
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MIN_FILTER, gl.NEAREST);
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MAG_FILTER, gl.NEAREST);
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_S, gl.REPEAT);
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_T, gl.REPEAT);

    gl.disable(gl.DEPTH_TEST);
    gl.disable(gl.BLEND);
    this.dirty = true;
  }

  /**
   * 看着色器编译完没有。编译完就查结果、取 uniform 的位置；失败时抛错。
   * 没有并行编译扩展时，第一次查询会一直等到编译结束。
   */
  private finishCompiling() {
    const { gl, program } = this;
    if (!program) {
      return false;
    }
    const parallel = gl.getExtension("KHR_parallel_shader_compile");
    if (parallel && !gl.getProgramParameter(program, parallel.COMPLETION_STATUS_KHR)) {
      return false;
    }
    if (!gl.getProgramParameter(program, gl.LINK_STATUS)) {
      const log = [gl.getProgramInfoLog(program), ...this.shaders.map((shader) => gl.getShaderInfoLog(shader))]
        .filter(Boolean)
        .join("\n");
      throw new Error(t(`着色器编译失败：${log}`, `The shaders do not compile: ${log}`));
    }
    this.shaders.forEach((shader) => gl.deleteShader(shader));
    this.shaders = [];
    for (const name of UNIFORMS) {
      this.uniforms[name] = gl.getUniformLocation(program, name);
    }
    gl.useProgram(program);
    gl.uniform1i(this.uniforms.uTerrain, 0);
    this.compiling = false;
    return true;
  }

  private readonly onContextLost = (event: Event) => {
    event.preventDefault();
    this.lost = true;
  };

  private readonly onContextRestored = () => {
    try {
      this.setUp();
      this.lost = false;
      this.applySize();
    } catch {
      // 恢复不了就保持最后一帧，不再重试。
    }
  };

  /** 容器的 CSS 尺寸变了。 */
  resize(cssWidth: number, cssHeight: number) {
    if (cssWidth === this.cssWidth && cssHeight === this.cssHeight) {
      return;
    }
    this.cssWidth = cssWidth;
    this.cssHeight = cssHeight;
    this.applySize();
  }

  private applySize() {
    if (this.cssWidth <= 0 || this.cssHeight <= 0) {
      return;
    }
    let scale = MIN_SCALE;
    while ((this.cssWidth / scale) * (this.cssHeight / scale) > PIXEL_BUDGET) {
      scale += 1;
    }
    this.scale = scale + this.degrade;
    const width = Math.ceil(this.cssWidth / this.scale);
    const height = Math.ceil(this.cssHeight / this.scale);
    if (this.canvas.width !== width || this.canvas.height !== height) {
      this.canvas.width = width;
      this.canvas.height = height;
    }
    // 画布按整数倍放大，多出来的一两个像素由容器裁掉。
    this.canvas.style.width = `${width * this.scale}px`;
    this.canvas.style.height = `${height * this.scale}px`;
    this.invalidate();
  }

  /** 0 是夜晚，1 是白天。`immediate` 为真时直接跳过去，不播过渡。 */
  setDay(target: number, immediate: boolean) {
    if (immediate) {
      this.day = this.dayFrom = this.dayTo = target;
      this.dayStart = -1;
      this.invalidate();
      return;
    }
    if (target === this.dayTo) {
      return;
    }
    this.dayFrom = this.day;
    this.dayTo = target;
    this.dayStart = performance.now();
    this.invalidate();
  }

  /** 镜头要不要往前飞。`immediate` 为真时说停就停，不滑行。 */
  setMoving(moving: boolean, immediate: boolean) {
    this.moving = moving && !this.exhausted;
    if (immediate && !moving) {
      this.pace = 0;
    }
    if (this.moving) {
      this.invalidate();
    }
  }

  private cancel() {
    cancelAnimationFrame(this.frame);
    window.clearTimeout(this.timer);
    this.frame = this.timer = 0;
  }

  /** 尽快画一帧。 */
  private invalidate() {
    this.dirty = true;
    if (!this.disposed && !this.frame && !this.hidden && this.cssWidth && this.cssHeight) {
      this.cancel();
      this.frame = requestAnimationFrame(this.tick);
    }
  }

  /** 隔一帧的时间再画。用计时器等，不让 `requestAnimationFrame` 每次刷新屏幕都叫醒页面。 */
  private schedule() {
    this.timer = window.setTimeout(() => {
      this.timer = 0;
      this.frame = requestAnimationFrame(this.tick);
    }, FRAME_MS - 14);
  }

  setHidden(hidden: boolean) {
    if (this.hidden === hidden) return;
    this.hidden = hidden;
    this.sampleStart = -1;
    if (hidden) {
      this.cancel();
    } else {
      this.invalidate();
    }
  }

  /** 现在每个大像素占几个 CSS 像素，还在不在动，给自查用。 */
  stats() {
    return {
      scale: this.scale,
      width: this.canvas.width,
      height: this.canvas.height,
      exhausted: this.exhausted,
      pace: this.pace,
    };
  }

  dispose() {
    this.disposed = true;
    this.cancel();
    this.canvas.removeEventListener("webglcontextlost", this.onContextLost);
    this.canvas.removeEventListener("webglcontextrestored", this.onContextRestored);
    const { gl } = this;
    // 不主动丢弃上下文：同一张画布再建渲染器时拿到的还是这个上下文。
    this.shaders.forEach((shader) => gl.deleteShader(shader));
    gl.deleteProgram(this.program);
    gl.deleteTexture(this.texture);
    gl.deleteBuffer(this.buffer);
    gl.deleteVertexArray(this.vertexArray);
  }

  private readonly tick = (now: number) => {
    this.frame = 0;
    if (this.disposed || this.hidden || this.lost || !this.cssWidth || !this.cssHeight) {
      return;
    }
    if (this.compiling) {
      try {
        if (!this.finishCompiling()) {
          this.invalidate();
          return;
        }
      } catch (reason) {
        this.dispose();
        this.events.onFail(reason);
        return;
      }
    }

    // 留 3 毫秒余量：显示器的帧间隔本身会抖，卡着整数比较会无故跳帧。
    const elapsed = now - this.lastRender;
    if (!this.dirty && elapsed < FRAME_MS - 3) {
      this.frame = requestAnimationFrame(this.tick);
      return;
    }
    this.lastRender = now;

    if (this.moving || this.pace > 0) {
      // 隔了很久才回来（比如切回窗口）时不要一下子跳出去一大段。
      const step = Math.min(elapsed, 100) / 1000;
      const change = step / EASE_SECONDS;
      this.pace = Math.min(1, Math.max(0, this.pace + (this.moving ? change : -change)));
      const drift = step * this.pace * this.pace * (3 - 2 * this.pace);
      this.travel = (this.travel + drift * TRAVEL_SPEED) % WORLD_SIZE;
      this.clock = (this.clock + drift) % 3600;
      this.cloudX = (this.cloudX + drift * 0.9) % WORLD_SIZE;
      this.cloudZ = (this.cloudZ + drift * 0.3) % WORLD_SIZE;
    }
    if (this.dayStart >= 0) {
      const progress = Math.min(1, (now - this.dayStart) / DAY_TRANSITION_MS);
      this.day = lerp(this.dayFrom, this.dayTo, easeInOutCubic(progress));
      if (progress >= 1) {
        this.dayStart = -1;
        this.dayFrom = this.dayTo;
      }
    }
    this.dirty = false;
    this.draw();
    if (!this.announced) {
      this.announced = true;
      this.events.onReady();
    }
    if (this.moving || this.pace > 0 || this.dayStart >= 0) {
      this.watchFrameRate(now);
      this.schedule();
    } else {
      this.sampleStart = -1;
    }
  };

  /** 一直在动却画不到每秒 20 帧就降档：先放大像素，最后停下。 */
  private watchFrameRate(now: number) {
    if (this.sampleStart < 0) {
      this.sampleStart = now;
      this.sampledFrames = 0;
      return;
    }
    this.sampledFrames += 1;
    const span = now - this.sampleStart;
    if (span < SAMPLE_MS) {
      return;
    }
    const slow = (this.sampledFrames * 1000) / span < SLOW_FPS;
    this.sampleStart = -1;
    if (slow && this.degrade < MAX_DEGRADE) {
      this.degrade += 1;
      this.applySize();
    } else if (slow) {
      this.exhausted = true;
      this.moving = false;
    }
  }

  private draw() {
    const { gl, uniforms } = this;
    const width = this.canvas.width;
    const height = this.canvas.height;
    gl.viewport(0, 0, width, height);

    // 相机沿河心飞，盯着前面一段的河心，略微俯视。
    const z = this.travel;
    const x = riverX(z);
    const aheadX = riverX(z + LOOK_AHEAD);
    const position: Vec3 = [x, CAMERA_HEIGHT + Math.sin(this.clock * 0.5) * 0.18, z];
    const flat = Math.hypot(aheadX - x, LOOK_AHEAD);
    const forward = normalize([aheadX - x, -0.13 * flat, LOOK_AHEAD]);
    const right = normalize(cross([0, 1, 0], forward));
    const up = cross(forward, right);
    const tanHalf = Math.tan(VERTICAL_FOV / 2);
    const aspect = width / height;
    const yaw = Math.atan2(forward[0], forward[2]);

    // 天上画的太阳、月亮跟着相机朝向转七成半，保证它们一直在画面右上方。
    const day = this.day;
    const sunRise = easeInOutCubic(Math.min(1, Math.max(0, (day - 0.15) / 0.85)));
    const moonSet = easeInOutCubic(Math.min(1, Math.max(0, day / 0.7)));
    const sun = fromAngles(yaw * 0.75 + radians(21), radians(lerp(-12, 9.5, sunRise)));
    const moon = fromAngles(yaw * 0.75 + radians(24), radians(lerp(10.5, -12, moonSet)));
    // 打光的方向另算：从右前方斜着照下来，方块的明暗面和影子才好看。
    const light = fromAngles(yaw * 0.75 + radians(day > 0.5 ? 62 : 52), radians(day > 0.5 ? 40 : 46));
    const lightAmount = Math.min(1, Math.abs(day * 2 - 1) * 1.6);

    gl.uniform2f(uniforms.uRes, width, height);
    gl.uniform3f(uniforms.uCam, position[0], position[1], position[2]);
    gl.uniform3f(
      uniforms.uRight,
      right[0] * tanHalf * aspect,
      right[1] * tanHalf * aspect,
      right[2] * tanHalf * aspect,
    );
    gl.uniform3f(uniforms.uUp, up[0] * tanHalf, up[1] * tanHalf, up[2] * tanHalf);
    gl.uniform3f(uniforms.uFwd, forward[0], forward[1], forward[2]);
    gl.uniform1f(uniforms.uTime, this.clock);
    gl.uniform1f(uniforms.uDay, day);
    gl.uniform3f(uniforms.uLight, light[0], light[1], light[2]);
    gl.uniform1f(uniforms.uLightAmt, lightAmount);
    gl.uniform3f(uniforms.uSunDir, sun[0], sun[1], sun[2]);
    gl.uniform3f(uniforms.uMoonDir, moon[0], moon[1], moon[2]);
    gl.uniform2f(uniforms.uCloud, this.cloudX, this.cloudZ);
    gl.drawArrays(gl.TRIANGLES, 0, 3);
  }
}
