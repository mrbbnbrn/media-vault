// Draws a SHARP scene (splat.ts, sharp.rs "MVG1") with WebGL2: every blob is a
// small square, turned and stretched to how it looks from the camera, fading
// out from its middle; the farthest first, as they are packed (the camera hardly
// moves, so that order stays right). The graphics card reads the packed bytes
// as they are. The camera is Depth3D's (depth.ts framePose), so the same amounts
// move a picture about as far either way.

export interface SplatPose {
  /** Share of the picture (0-1 each way), as Depth3D's uShift. */
  shift: { x: number; y: number };
  dolly: number;
  scale: number;
  /** Tilt (radians, clockwise). */
  roll?: number;
}

const VERT = `#version 300 es
precision highp float;
layout(location=0) in vec2 aCorner;
layout(location=1) in vec3 aPos;
layout(location=2) in vec3 aSize;
layout(location=3) in vec4 aRot;
layout(location=4) in vec4 aCol;
uniform vec2 uZ;       // ln z of 0 and 1
uniform vec2 uD;       // disparity taken as far and as near
uniform float uPivot;
uniform vec2 uShift;   // in -1..1 units
uniform float uDolly;
uniform float uScale;
uniform vec2 uHalf;    // half the picture in pixels
uniform vec2 uRoll;    // cos, sin of the tilt
out vec2 vAt;
out vec4 vCol;
void main() {
  gl_Position = vec4(2.0, 2.0, 2.0, 1.0);
  vec2 u = mix(vec2(-1.6), vec2(1.6), aPos.xy);
  float z = exp(mix(uZ.x, uZ.y, aPos.z));
  float range = uD.y - uD.x;
  float e = (1.0 / z - uD.x) / range - uPivot;
  float de = -1.0 / (z * z * range);
  float k = 1.0 / (1.0 - uDolly * e);
  vec2 top = u + uShift * e;
  vec2 at = top * k * uScale;
  // How the point on the screen moves with x, y and z.
  float dx = k / z * uScale;
  vec2 dz = ((-u / z + uShift * de) * k + top * uDolly * de * k * k) * uScale;
  vec4 q = normalize(aRot);
  mat3 R = mat3(
    1.0 - 2.0 * (q.z * q.z + q.w * q.w), 2.0 * (q.y * q.z + q.x * q.w), 2.0 * (q.y * q.w - q.x * q.z),
    2.0 * (q.y * q.z - q.x * q.w), 1.0 - 2.0 * (q.y * q.y + q.w * q.w), 2.0 * (q.z * q.w + q.x * q.y),
    2.0 * (q.y * q.w + q.x * q.z), 2.0 * (q.z * q.w - q.x * q.y), 1.0 - 2.0 * (q.y * q.y + q.z * q.z));
  vec3 s = exp(-12.0 + 12.0 * aSize);
  // Its three axes on the screen, in pixels.
  vec2 a = (vec2(R[0].x, R[0].y) * dx + dz * R[0].z) * s.x * uHalf;
  vec2 b = (vec2(R[1].x, R[1].y) * dx + dz * R[1].z) * s.y * uHalf;
  vec2 c = (vec2(R[2].x, R[2].y) * dx + dz * R[2].z) * s.z * uHalf;
  float xx = a.x * a.x + b.x * b.x + c.x * c.x + 0.08;
  float yy = a.y * a.y + b.y * b.y + c.y * c.y + 0.08;
  float xy = a.x * a.y + b.x * b.y + c.x * c.y;
  float m = 0.5 * (xx + yy);
  float d = sqrt(max(0.0, 0.25 * (xx - yy) * (xx - yy) + xy * xy));
  float l1 = m + d;
  float l2 = max(m - d, 0.02);
  vec2 v1 = abs(xy) > 1e-6 ? normalize(vec2(xy, l1 - xx)) : (xx >= yy ? vec2(1.0, 0.0) : vec2(0.0, 1.0));
  vec2 v2 = vec2(-v1.y, v1.x);
  // (A faint one ends sooner: past this it is too thin to be drawn at all, see the fragment shader.)
  float REACH = min(2.8, sqrt(2.0 * log(max(aCol.a, 0.0022) / 0.002)));
  vec2 off = (v1 * min(sqrt(l1), 400.0) * aCorner.x + v2 * min(sqrt(l2), 400.0) * aCorner.y) * REACH;
  vAt = aCorner * REACH;
  vCol = aCol;
  vec2 p = at * uHalf + off;
  p = vec2(uRoll.x * p.x - uRoll.y * p.y, uRoll.x * p.y + uRoll.y * p.x) / uHalf;
  gl_Position = vec4(p.x, -p.y, 0.0, 1.0);
}`;

const FRAG = `#version 300 es
precision highp float;
in vec2 vAt;
in vec4 vCol;
out vec4 o;
void main() {
  float a = exp(-0.5 * dot(vAt, vAt)) * vCol.a;
  if (a < 0.002) discard;
  o = vec4(vCol.rgb * a, a);
}`;

export interface SplatDrawer {
  load(scene: Uint8Array): void;
  /** Into the current canvas: `box` in pixels from the bottom left. */
  draw(pose: SplatPose, box: { x: number; y: number; w: number; h: number }): void;
  pivot: number;
  /** Nothing is on it any more (its canvas is kept for the next picture). */
  clear(): void;
  free(): void;
}

/** Drawn at this share of the screen's pixels while the camera moves (half the pixels), and at all of them once it rests. */
export const MOVING_SCALE = 0.7;
/** The camera counts as resting this long after its last step (following the mouse, it stops and goes all the time). */
export const REST_MS = 180;

/** The canvas and the picture's place in it (from the bottom left, whole pixels), for a box of CSS pixels at `scale` pixels each. */
export function splatBox(cw: number, ch: number, box: { left: number; top: number; width: number; height: number }, scale: number) {
  const px = (v: number) => Math.round(v * scale);
  const H = Math.max(1, px(ch));
  const h = Math.max(1, px(box.height));
  return { W: Math.max(1, px(cw)), H, x: px(box.left), y: H - px(box.top) - h, w: Math.max(1, px(box.width)), h };
}

/** Null: no WebGL2 here. */
export function splatDrawer(canvas: HTMLCanvasElement): SplatDrawer | null {
  const gl = canvas.getContext('webgl2', { alpha: true, premultipliedAlpha: true, antialias: false, depth: false, stencil: false });
  if (!gl) return null;
  const shader = (type: number, text: string) => {
    const s = gl.createShader(type)!;
    gl.shaderSource(s, text);
    gl.compileShader(s);
    if (!gl.getShaderParameter(s, gl.COMPILE_STATUS)) throw new Error(gl.getShaderInfoLog(s) ?? 'shader');
    return s;
  };
  let prog: WebGLProgram;
  try {
    prog = gl.createProgram()!;
    gl.attachShader(prog, shader(gl.VERTEX_SHADER, VERT));
    gl.attachShader(prog, shader(gl.FRAGMENT_SHADER, FRAG));
    gl.linkProgram(prog);
    if (!gl.getProgramParameter(prog, gl.LINK_STATUS)) throw new Error(gl.getProgramInfoLog(prog) ?? 'link');
  } catch (e) {
    console.warn('SHARP drawing:', e);
    return null;
  }
  const U = (n: string) => gl.getUniformLocation(prog, n);
  const u = { z: U('uZ'), d: U('uD'), pivot: U('uPivot'), shift: U('uShift'), dolly: U('uDolly'), scale: U('uScale'), half: U('uHalf'), roll: U('uRoll') };
  const vao = gl.createVertexArray();
  gl.bindVertexArray(vao);
  const corners = gl.createBuffer();
  gl.bindBuffer(gl.ARRAY_BUFFER, corners);
  gl.bufferData(gl.ARRAY_BUFFER, new Float32Array([-1, -1, 1, -1, -1, 1, 1, 1]), gl.STATIC_DRAW);
  gl.enableVertexAttribArray(0);
  gl.vertexAttribPointer(0, 2, gl.FLOAT, false, 0, 0);
  const blobs = gl.createBuffer();
  gl.bindBuffer(gl.ARRAY_BUFFER, blobs);
  const attr = (at: number, n: number, type: number, offset: number) => {
    gl.enableVertexAttribArray(at);
    gl.vertexAttribPointer(at, n, type, true, 20, offset);
    gl.vertexAttribDivisor(at, 1);
  };
  attr(1, 3, gl.UNSIGNED_SHORT, 0);
  attr(2, 3, gl.UNSIGNED_SHORT, 6);
  attr(3, 4, gl.BYTE, 12);
  attr(4, 4, gl.UNSIGNED_BYTE, 16);
  gl.useProgram(prog);
  gl.enable(gl.BLEND);
  gl.blendFunc(gl.ONE, gl.ONE_MINUS_SRC_ALPHA);
  gl.clearColor(0, 0, 0, 0);
  let count = 0;
  /** What is in the card's memory: the same scene again isn't sent again. */
  let loaded: Uint8Array | null = null;
  const me: SplatDrawer = {
    pivot: 0.5,
    load(scene) {
      if (scene === loaded) return;
      loaded = scene;
      const v = new DataView(scene.buffer, scene.byteOffset, scene.byteLength);
      count = v.getUint32(4, true);
      gl.uniform2f(u.z, v.getFloat32(8, true), v.getFloat32(12, true));
      gl.uniform2f(u.d, v.getFloat32(16, true), v.getFloat32(20, true));
      me.pivot = v.getFloat32(24, true);
      gl.uniform1f(u.pivot, me.pivot);
      gl.bindBuffer(gl.ARRAY_BUFFER, blobs);
      gl.bufferData(gl.ARRAY_BUFFER, scene.subarray(32), gl.STATIC_DRAW);
    },
    draw(p, box) {
      gl.clear(gl.COLOR_BUFFER_BIT);
      gl.viewport(box.x, box.y, box.w, box.h);
      // (Blobs reach past the picture: nothing outside its place.)
      gl.enable(gl.SCISSOR_TEST);
      gl.scissor(box.x, box.y, box.w, box.h);
      gl.uniform2f(u.shift, p.shift.x * 2, p.shift.y * 2);
      gl.uniform1f(u.dolly, p.dolly);
      gl.uniform1f(u.scale, p.scale);
      gl.uniform2f(u.half, box.w / 2, box.h / 2);
      gl.uniform2f(u.roll, Math.cos(p.roll ?? 0), Math.sin(p.roll ?? 0));
      gl.drawArraysInstanced(gl.TRIANGLE_STRIP, 0, 4, count);
      gl.disable(gl.SCISSOR_TEST);
    },
    clear() {
      if (!gl.isContextLost()) gl.clear(gl.COLOR_BUFFER_BIT);
    },
    free() {
      loaded = null;
      gl.deleteBuffer(corners);
      gl.deleteBuffer(blobs);
      gl.deleteVertexArray(vao);
      gl.deleteProgram(prog);
      gl.getExtension('WEBGL_lose_context')?.loseContext();
    },
  };
  return me;
}
