/**
 * 背景世界的着色器。
 *
 * 整个世界画在一张铺满画布的三角形上：片元着色器对每个像素发一条光线，按列在
 * 高度图里做 2D DDA（见 `terrain.ts` 的列格式），命中后在着色器里现算方块贴图、
 * 逐纹素的光照和阴影、水面倒影、天空和云。画布本身分辨率很低，再整数倍放大，
 * 所以每个屏幕像素就是一个「大像素」。
 *
 * 贴图全部是哈希现算的原创图案，不含任何外部素材。
 *
 * The backdrop world's shaders. A full-screen triangle; the fragment shader casts one
 * ray per pixel and walks the column heightmap with a 2D DDA, then computes block
 * textures, per-texel lighting and shadows, water reflections, sky and clouds
 * procedurally. No external assets.
 */

export const VERTEX_SHADER = `#version 300 es
in vec2 aPosition;
void main() {
  gl_Position = vec4(aPosition, 0.0, 1.0);
}
`;

export const FRAGMENT_SHADER = `#version 300 es
precision highp float;
precision highp int;
precision highp sampler2D;

uniform sampler2D uTerrain;
uniform vec2 uRes;
uniform vec3 uCam;
uniform vec3 uRight;
uniform vec3 uUp;
uniform vec3 uFwd;
uniform float uTime;
uniform float uDay;
uniform vec3 uLight;
uniform float uLightAmt;
uniform vec3 uSunDir;
uniform vec3 uMoonDir;
uniform vec2 uCloud;

out vec4 outColor;

const float SEA = 20.0;
const float WATER = SEA - 0.125;
const float INF = 1.0e9;
const float FOG_START = 46.0;
const float FOG_END = 112.0;
const float TAU = 6.2831853;

#define RGB(r, g, b) (vec3(r, g, b) / 255.0)

float gDither;

// ---------------------------------------------------------------- Hashes

uint pcg(uint v) {
  uint s = v * 747796405u + 2891336453u;
  uint w = ((s >> ((s >> 28u) + 4u)) ^ s) * 277803737u;
  return (w >> 22u) ^ w;
}

float rnd(ivec2 p, int salt) {
  uint h = pcg(uint(p.x) + pcg(uint(p.y) + pcg(uint(salt))));
  return float(h) * (1.0 / 4294967296.0);
}

float bayer(vec2 p) {
  const int m[16] = int[16](0, 8, 2, 10, 12, 4, 14, 6, 3, 11, 1, 9, 15, 7, 13, 5);
  ivec2 i = ivec2(p) & 3;
  return (float(m[i.x + i.y * 4]) + 0.5) / 16.0;
}

vec3 pick4(float r, vec3 a, vec3 b, vec3 c, vec3 d) {
  return r < 0.25 ? a : (r < 0.5 ? b : (r < 0.75 ? c : d));
}

// ---------------------------------------------------------------- Sky

float disc(vec3 rd, vec3 dir, out vec2 s) {
  float d = dot(rd, dir);
  s = vec2(0.0);
  if (d <= 0.0) {
    return 99.0;
  }
  vec3 r = normalize(cross(vec3(0.0, 1.0, 0.0), dir));
  vec3 u = cross(dir, r);
  s = vec2(dot(rd, r), dot(rd, u)) / d;
  return max(abs(s.x), abs(s.y));
}

vec3 skyGradient(vec3 rd) {
  float f = pow(clamp(rd.y, 0.0, 1.0), 0.5);
  float bands = 10.0;
  float fq = clamp(floor(f * bands + gDither) / bands, 0.0, 1.0);
  vec3 day = mix(RGB(184.0, 222.0, 255.0), RGB(84.0, 148.0, 236.0), fq);
  vec3 night = mix(RGB(34.0, 44.0, 92.0), RGB(7.0, 9.0, 26.0), fq);
  vec3 col = mix(night, day, uDay);

  // Dawn and dusk: orange at the horizon near the sun, fading up to pink.
  float dawn = 1.0 - abs(uDay * 2.0 - 1.0);
  vec2 flat_ = normalize(rd.xz + vec2(1.0e-5));
  float toward = max(dot(flat_, normalize(uSunDir.xz)), 0.0);
  float glow = dawn * (1.0 - f) * (0.3 + 0.7 * toward * toward);
  float gq = floor(glow * 8.0 + gDither) / 8.0;
  vec3 warm = mix(RGB(255.0, 120.0, 150.0), RGB(255.0, 176.0, 84.0), 1.0 - f);
  return mix(col, warm, clamp(gq, 0.0, 1.0));
}

vec3 sky(vec3 rd, vec3 ro) {
  vec3 col = skyGradient(rd);
  float night = (1.0 - uDay) * (1.0 - uDay);

  // Stars: one cell per direction, a hash decides whether, how bright and how it twinkles.
  if (night > 0.02 && rd.y > 0.0) {
    vec2 g = floor(vec2(atan(rd.x, rd.z) * 220.0, rd.y * 300.0));
    float star = rnd(ivec2(g), 7);
    if (star > 0.9935) {
      float phase = rnd(ivec2(g), 11) * TAU;
      float twinkle = 0.6 + 0.4 * step(0.0, sin(uTime * (0.6 + star * 40.0 - 39.6) + phase));
      vec3 tint = mix(RGB(190.0, 210.0, 255.0), RGB(255.0, 244.0, 214.0), rnd(ivec2(g), 13));
      col = mix(col, tint, night * twinkle * smoothstep(0.0, 0.12, rd.y));
    }
  }

  // A square moon with a few dark patches.
  vec2 s;
  float md = disc(rd, uMoonDir, s);
  const float MOON = 0.052;
  if (md < MOON) {
    vec2 cell = floor((s / MOON * 0.5 + 0.5) * 6.0);
    float crater = rnd(ivec2(cell), 21);
    vec3 moon = crater > 0.7 ? RGB(176.0, 188.0, 212.0) : RGB(226.0, 233.0, 246.0);
    if (max(abs(s.x), abs(s.y)) > MOON * 0.84) {
      moon = RGB(244.0, 248.0, 255.0);
    }
    col = moon;
  } else if (md < MOON * 1.4 && gDither < 0.5) {
    col += RGB(40.0, 52.0, 90.0) * 0.6 * (1.0 - uDay);
  }

  // A square sun: bright core, golden rim and two stepped halos.
  float sd = disc(rd, uSunDir, s);
  const float SUN = 0.064;
  if (sd < SUN * 0.7) {
    col = RGB(255.0, 252.0, 224.0);
  } else if (sd < SUN) {
    col = RGB(255.0, 226.0, 122.0);
  } else if (sd < SUN * 1.42) {
    col += RGB(255.0, 214.0, 130.0) * 0.24;
  } else if (sd < SUN * 1.84 && gDither < 0.5) {
    // The outer ring fades out in a checker dither.
    col += RGB(255.0, 200.0, 120.0) * 0.16;
  }

  // Blocky clouds: one plane high up, 8 blocks a piece, repeating every 256.
  if (rd.y > 0.012) {
    float tc = (78.0 - ro.y) / rd.y;
    vec2 pc = ro.xz + rd.xz * tc + uCloud;
    ivec2 cc = ivec2(floor(pc / 8.0));
    float big = rnd((cc >> 2) & 7, 31);
    float small = rnd(cc & 31, 37);
    bool cloud = (big > 0.52 && small > 0.22) || (big > 0.36 && small > 0.9);
    if (cloud) {
      float fade = 1.0 - smoothstep(170.0, 420.0, tc);
      float fq = floor(fade * 5.0 + gDither) / 5.0;
      vec3 lit = mix(RGB(58.0, 66.0, 104.0), RGB(255.0, 255.0, 255.0), uDay);
      float dawn = 1.0 - abs(uDay * 2.0 - 1.0);
      lit = mix(lit, RGB(255.0, 190.0, 160.0), dawn * 0.7);
      col = mix(col, lit, clamp(fq, 0.0, 1.0) * mix(0.5, 0.88, uDay));
    }
  }
  return col;
}

// ---------------------------------------------------------------- Ray marching

struct Hit {
  float t;
  vec3 n;
  int kind; // 1 ground, 2 water, 3 trunk, 4 leaves
  int sub;  // tree: 0 oak, 1 birch, 2 bamboo
  vec4 c;   // this column's data
  vec2 cell;
};

float boxHit(vec3 ro, vec3 rd, vec3 inv, vec3 bmin, vec3 bmax, out vec3 n) {
  vec3 ta = (bmin - ro) * inv;
  vec3 tb = (bmax - ro) * inv;
  vec3 tmin = min(ta, tb);
  vec3 tmax = max(ta, tb);
  float tn = max(max(tmin.x, tmin.y), tmin.z);
  float tf = min(min(tmax.x, tmax.y), tmax.z);
  n = vec3(0.0);
  if (tn > tf || tn < 0.0) {
    return INF;
  }
  n = -sign(rd) * step(tmin.yzx, tmin.xyz) * step(tmin.zxy, tmin.xyz);
  return tn;
}

bool trace(vec3 ro, vec3 rd, int steps, float tMax, out Hit hit) {
  vec3 inv = 1.0 / rd;
  vec2 cell = floor(ro.xz);
  vec2 stp = sign(rd.xz);
  vec2 delta = abs(inv.xz);
  vec2 side = (cell + max(stp, 0.0) - ro.xz) * inv.xz;
  float t0 = 0.0;
  vec3 n0 = vec3(0.0, 1.0, 0.0);
  hit.t = INF;
  hit.kind = 0;
  hit.sub = 0;
  hit.n = n0;
  hit.c = vec4(0.0);
  hit.cell = cell;

  for (int i = 0; i < 176; i++) {
    if (i >= steps || t0 > tMax) {
      break;
    }
    float t1 = min(side.x, side.y);
    vec4 c = floor(texelFetch(uTerrain, ivec2(cell) & 255, 0) * 255.0 + 0.5);
    float h = mod(c.r, 64.0);
    float y0 = ro.y + rd.y * t0;
    float y1 = ro.y + rd.y * t1;

    float best = INF;
    vec3 bn = n0;
    int kind = 0;
    int sub = 0;
    if (y0 < h) {
      best = t0;
      kind = 1;
    } else if (y1 < h) {
      best = (h - ro.y) * inv.y;
      bn = vec3(0.0, 1.0, 0.0);
      kind = 1;
    } else if (h < SEA && y1 < WATER) {
      best = max(t0, (WATER - ro.y) * inv.y);
      bn = vec3(0.0, 1.0, 0.0);
      kind = 2;
    }

    if (c.g > 0.5) {
      int tk = int(c.g) >> 6;
      float hw = tk == 2 ? 0.1875 : 0.5;
      vec3 n;
      float tb = boxHit(
        ro, rd, inv,
        vec3(cell.x + 0.5 - hw, h, cell.y + 0.5 - hw),
        vec3(cell.x + 0.5 + hw, mod(c.g, 64.0), cell.y + 0.5 + hw),
        n
      );
      if (tb < best) {
        best = tb;
        bn = n;
        kind = 3;
        sub = tk;
      }
    }
    if (c.a > 0.5) {
      int lk = int(c.b) >> 6;
      float hw = lk == 2 ? 0.375 : 0.5;
      vec3 n;
      float tb = boxHit(
        ro, rd, inv,
        vec3(cell.x + 0.5 - hw, mod(c.b, 64.0), cell.y + 0.5 - hw),
        vec3(cell.x + 0.5 + hw, c.a, cell.y + 0.5 + hw),
        n
      );
      if (tb < best) {
        best = tb;
        bn = n;
        kind = 4;
        sub = lk;
      }
    }

    if (kind != 0) {
      hit.t = best;
      hit.n = bn;
      hit.kind = kind;
      hit.sub = sub;
      hit.c = c;
      hit.cell = cell;
      return true;
    }
    if (rd.y > 0.0 && y1 > 62.0) {
      break;
    }
    if (side.x < side.y) {
      t0 = side.x;
      side.x += delta.x;
      cell.x += stp.x;
      n0 = vec3(-stp.x, 0.0, 0.0);
    } else {
      t0 = side.y;
      side.y += delta.y;
      cell.y += stp.y;
      n0 = vec3(0.0, 0.0, -stp.y);
    }
  }
  return false;
}

// ---------------------------------------------------------------- Block textures

// Texels of a 16x16 face. One fixed pattern per material, the same on every block.
vec3 grassTop(ivec2 tx) {
  float r = rnd(tx, 101);
  float blot = rnd(tx >> 1, 102);
  vec3 col = pick4(r, RGB(92.0, 158.0, 58.0), RGB(104.0, 170.0, 66.0), RGB(84.0, 147.0, 52.0), RGB(116.0, 181.0, 74.0));
  return blot > 0.86 ? RGB(72.0, 132.0, 46.0) : col;
}

vec3 dirt(ivec2 tx) {
  float r = rnd(tx, 111);
  vec3 col = pick4(r, RGB(121.0, 85.0, 58.0), RGB(134.0, 96.0, 67.0), RGB(108.0, 75.0, 50.0), RGB(121.0, 85.0, 58.0));
  return rnd(tx, 112) > 0.93 ? RGB(150.0, 134.0, 120.0) : col;
}

vec3 stone(ivec2 tx) {
  float r = rnd(tx, 121);
  float blot = rnd(ivec2(tx.x >> 2, tx.y >> 1), 122);
  vec3 col = pick4(r, RGB(125.0, 125.0, 130.0), RGB(136.0, 136.0, 141.0), RGB(116.0, 116.0, 121.0), RGB(128.0, 128.0, 133.0));
  return blot > 0.74 ? col * 0.84 : col;
}

vec3 sand(ivec2 tx) {
  float r = rnd(tx, 131);
  return pick4(r, RGB(222.0, 208.0, 152.0), RGB(231.0, 219.0, 166.0), RGB(212.0, 197.0, 140.0), RGB(226.0, 213.0, 158.0));
}

vec3 snow(ivec2 tx) {
  float r = rnd(tx, 141);
  return pick4(r, RGB(244.0, 248.0, 252.0), RGB(232.0, 240.0, 248.0), RGB(250.0, 252.0, 255.0), RGB(240.0, 245.0, 251.0));
}

vec3 groundTop(int mat, ivec2 tx) {
  return mat == 0 ? grassTop(tx) : (mat == 1 ? sand(tx) : (mat == 2 ? stone(tx) : snow(tx)));
}

/** Ground from the side: a grass or snow lip on top, dirt below, then stone. */
vec3 groundSide(int mat, ivec2 tx, float depth) {
  if (mat == 2) {
    return stone(tx);
  }
  if (mat == 1) {
    return depth < 3.0 ? sand(tx) * 0.96 : stone(tx);
  }
  if (depth < 1.0) {
    int fringe = (mat == 3 ? 3 : 2) + int(rnd(ivec2(tx.x, 0), 151) * 3.0);
    if (15 - tx.y < fringe) {
      return mat == 3 ? snow(tx) : grassTop(tx) * 0.94;
    }
  }
  if (mat == 3) {
    return stone(tx);
  }
  return depth < 3.0 ? dirt(tx) : stone(tx);
}

vec3 trunkSide(int kind, ivec2 tx) {
  if (kind == 2) {
    // Bamboo: a joint every 8 texels with a light line above it.
    int seg = tx.y & 7;
    vec3 col = RGB(104.0, 168.0, 50.0);
    if (seg == 0) {
      col = RGB(62.0, 112.0, 30.0);
    } else if (seg == 1) {
      col = RGB(142.0, 200.0, 78.0);
    }
    return col;
  }
  if (kind == 1) {
    // Birch: white with short black scars.
    float r = rnd(tx, 161);
    vec3 col = pick4(r, RGB(222.0, 222.0, 214.0), RGB(234.0, 234.0, 226.0), RGB(208.0, 208.0, 200.0), RGB(228.0, 228.0, 220.0));
    float scar = rnd(ivec2(tx.x / 3, tx.y), 162);
    return scar > 0.86 ? RGB(52.0, 50.0, 46.0) : col;
  }
  // Oak: vertical stripes.
  float stripe = rnd(ivec2(tx.x, 0), 171);
  vec3 col = pick4(stripe, RGB(98.0, 74.0, 44.0), RGB(112.0, 86.0, 52.0), RGB(84.0, 62.0, 36.0), RGB(104.0, 79.0, 47.0));
  return rnd(tx, 172) > 0.88 ? col * 0.8 : col;
}

vec3 trunkTop(int kind, ivec2 tx) {
  if (kind == 2) {
    return RGB(150.0, 204.0, 88.0);
  }
  int ring = max(abs(tx.x * 2 - 15), abs(tx.y * 2 - 15)) / 4;
  vec3 light = kind == 1 ? RGB(214.0, 196.0, 150.0) : RGB(184.0, 148.0, 92.0);
  return (ring & 1) == 0 ? light : light * 0.82;
}

vec3 leaves(int kind, ivec2 tx) {
  float r = rnd(tx, 181 + kind);
  float clump = rnd(tx >> 1, 191 + kind);
  vec3 col;
  if (kind == 2) {
    col = pick4(r, RGB(96.0, 176.0, 54.0), RGB(112.0, 190.0, 66.0), RGB(84.0, 160.0, 46.0), RGB(126.0, 202.0, 78.0));
  } else if (kind == 1) {
    col = pick4(r, RGB(104.0, 158.0, 68.0), RGB(118.0, 172.0, 78.0), RGB(92.0, 144.0, 60.0), RGB(130.0, 184.0, 88.0));
  } else {
    col = pick4(r, RGB(56.0, 124.0, 40.0), RGB(66.0, 138.0, 46.0), RGB(48.0, 110.0, 34.0), RGB(76.0, 150.0, 54.0));
  }
  return clump > 0.8 ? col * 0.66 : col;
}

struct Surface {
  vec3 albedo;
  vec3 q; // snapped to the texel centre and lifted off the face; light and shadow start here
};

Surface surfaceOf(Hit hit, vec3 ro, vec3 rd) {
  vec3 p = ro + rd * hit.t;
  vec3 n = hit.n;
  vec3 inside = p - n * 0.004;
  vec3 blk = floor(inside);
  vec3 f = inside - blk;
  vec2 uv = abs(n.y) > 0.5 ? f.xz : (abs(n.x) > 0.5 ? vec2(f.z, f.y) : vec2(f.x, f.y));
  ivec2 tx = ivec2(clamp(floor(uv * 16.0), 0.0, 15.0));
  float h = mod(hit.c.r, 64.0);
  int mat = int(hit.c.r) >> 6;

  Surface s;
  if (hit.kind == 1) {
    s.albedo = n.y > 0.5 ? groundTop(mat, tx) : groundSide(mat, tx, h - 1.0 - blk.y);
  } else if (hit.kind == 3) {
    s.albedo = abs(n.y) > 0.5 ? trunkTop(hit.sub, tx) : trunkSide(hit.sub, tx);
  } else {
    s.albedo = leaves(hit.sub, tx);
    if (n.y < -0.5) {
      s.albedo *= 0.8;
    }
  }
  vec3 snapped = (floor(p * 16.0) + 0.5) / 16.0;
  s.q = mix(snapped, p, abs(n)) + n * 0.02;
  return s;
}

/** Base shade by facing, as in block games: top brightest, east and west darkest. */
float faceShade(vec3 n) {
  return n.y > 0.5 ? 1.0 : (n.y < -0.5 ? 0.5 : (abs(n.x) > 0.5 ? 0.64 : 0.82));
}

vec3 ambientColor() {
  return mix(RGB(44.0, 56.0, 104.0), RGB(150.0, 172.0, 214.0), uDay);
}

vec3 lightColor() {
  float dawn = 1.0 - abs(uDay * 2.0 - 1.0);
  vec3 col = mix(RGB(112.0, 140.0, 214.0) * 0.62, RGB(255.0, 240.0, 206.0) * 0.82, step(0.5, uDay));
  return mix(col, RGB(255.0, 170.0, 110.0) * 0.6, dawn * 0.6) * uLightAmt;
}

vec3 applyFog(vec3 col, vec3 rd, float t) {
  float fog = smoothstep(FOG_START, FOG_END, t);
  vec3 horizon = skyGradient(normalize(vec3(rd.x, max(rd.y, 0.0) * 0.35, rd.z)));
  return mix(col, horizon, fog);
}

float occluder(vec2 cell, float h) {
  vec4 c = floor(texelFetch(uTerrain, ivec2(cell) & 255, 0) * 255.0 + 0.5);
  float nh = mod(c.r, 64.0);
  bool log_ = c.g > 0.5 && (int(c.g) >> 6) != 2 && mod(c.g, 64.0) > h;
  return (nh > h || log_) ? 1.0 : 0.0;
}

/** Dark corners where blocks meet: tops look at eight neighbours, sides at the block below. */
float ambientOcclusion(Hit hit, vec3 q) {
  vec3 n = hit.n;
  float occ = 0.0;
  if (hit.kind == 1 && n.y > 0.5) {
    float h = mod(hit.c.r, 64.0);
    vec2 f = fract(q.xz);
    vec2 c = hit.cell;
    float w = occluder(c + vec2(-1.0, 0.0), h);
    float e = occluder(c + vec2(1.0, 0.0), h);
    float s = occluder(c + vec2(0.0, -1.0), h);
    float o = occluder(c + vec2(0.0, 1.0), h);
    occ = max(max(w * (1.0 - f.x), e * f.x), max(s * (1.0 - f.y), o * f.y));
    occ = max(occ, occluder(c + vec2(-1.0, -1.0), h) * (1.0 - f.x) * (1.0 - f.y));
    occ = max(occ, occluder(c + vec2(1.0, -1.0), h) * f.x * (1.0 - f.y));
    occ = max(occ, occluder(c + vec2(-1.0, 1.0), h) * (1.0 - f.x) * f.y);
    occ = max(occ, occluder(c + vec2(1.0, 1.0), h) * f.x * f.y);
  } else if (abs(n.y) < 0.5 && hit.kind != 4) {
    vec2 front = floor(q.xz + n.xz * 0.5);
    vec4 c = floor(texelFetch(uTerrain, ivec2(front) & 255, 0) * 255.0 + 0.5);
    float floor_ = max(mod(c.r, 64.0), mod(c.r, 64.0) < SEA ? WATER : 0.0);
    occ = clamp(1.0 - (q.y - floor_), 0.0, 1.0);
  }
  return 1.0 - 0.42 * occ * occ;
}

vec3 shade(Hit hit, vec3 ro, vec3 rd, bool detail) {
  Surface s = surfaceOf(hit, ro, rd);
  float lambert = max(dot(hit.n, uLight), 0.0);
  float shadow = 1.0;
  float ao = 1.0;
  if (detail) {
    ao = ambientOcclusion(hit, s.q);
    if (lambert > 0.0 && uLightAmt > 0.01) {
      Hit blocker;
      if (trace(s.q, uLight, 44, 64.0, blocker)) {
        shadow = 0.0;
      }
    }
  }
  vec3 light = ambientColor() * faceShade(hit.n) * ao + lightColor() * lambert * shadow;
  // Light comes in a dozen steps, one flat colour per texel, never a smooth ramp.
  light = floor(light * 14.0 + 0.5) / 14.0;
  return s.albedo * light;
}

// ---------------------------------------------------------------- Water

vec3 water(Hit hit, vec3 ro, vec3 rd) {
  vec3 p = ro + rd * hit.t;
  float depth = WATER - mod(hit.c.r, 64.0);
  ivec2 tx = ivec2(floor(p.xz * 16.0)) & 15;
  // Waves move eight steps a second, like hand-drawn frames.
  float clock = floor(uTime * 8.0) / 8.0;
  float wave =
    sin(TAU / 16.0 * float(tx.x + tx.y * 2) + clock * 1.6) +
    sin(TAU / 16.0 * float(tx.x * 3 - tx.y) - clock * 1.1);

  vec3 shallow = mix(RGB(24.0, 52.0, 110.0), RGB(62.0, 150.0, 204.0), uDay);
  vec3 deep = mix(RGB(10.0, 22.0, 64.0), RGB(34.0, 86.0, 168.0), uDay);
  vec3 base = mix(shallow, deep, smoothstep(0.6, 4.2, depth));
  // Far waves are smaller than a pixel and flicker, so only near ones are drawn.
  if (hit.t < 30.0) {
    if (wave > 1.25) {
      base *= 1.14;
    } else if (wave < -1.3) {
      base *= 0.9;
    }
  }

  vec3 snapped = vec3((floor(p.xz * 16.0) + 0.5) / 16.0, 0.0);
  vec3 q = vec3(snapped.x, WATER + 0.02, snapped.y);
  float shadow = 1.0;
  if (uLightAmt > 0.01) {
    Hit blocker;
    if (trace(q, uLight, 44, 64.0, blocker)) {
      shadow = 0.0;
    }
  }
  vec3 light = ambientColor() + lightColor() * uLight.y * shadow;
  light = floor(light * 14.0 + 0.5) / 14.0;
  base *= light;

  // Reflection: mirror the ray, then sway it with the waves.
  vec3 rr = normalize(vec3(rd.x + wave * 0.012, -rd.y, rd.z + wave * 0.008));
  rr.y = max(rr.y, 0.02);
  Hit mirror;
  vec3 reflection;
  if (trace(q, rr, 72, 90.0, mirror) && mirror.kind != 2) {
    reflection = applyFog(shade(mirror, q, rr, false), rr, mirror.t);
  } else {
    reflection = sky(rr, q);
  }
  float fresnel = 0.1 + 0.72 * pow(1.0 - max(-rd.y, 0.0), 2.6);
  return mix(base, reflection, fresnel * mix(0.82, 1.0, shadow));
}

// ---------------------------------------------------------------- Main

void main() {
  gDither = bayer(gl_FragCoord.xy);
  vec2 uv = gl_FragCoord.xy / uRes * 2.0 - 1.0;
  vec3 rd = normalize(uFwd + uv.x * uRight + uv.y * uUp);
  // The DDA divides by each component, so none may be exactly 0.
  rd = mix(rd, vec3(1.0e-4), step(abs(rd), vec3(1.0e-4)));

  Hit hit;
  vec3 col;
  if (trace(uCam, rd, 176, FOG_END, hit)) {
    col = hit.kind == 2 ? water(hit, uCam, rd) : shade(hit, uCam, rd, true);
    col = applyFog(col, rd, hit.t);
  } else {
    col = sky(rd, uCam);
  }
  outColor = vec4(col, 1.0);
}
`;
