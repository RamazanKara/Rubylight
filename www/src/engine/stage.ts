/** The paper world. Its light was path-traced once into six masks (scene/bake.py): the moon, the ruby, the morning and
 *  three parts of every screen. Here they are added up with the colours of the moment, so the game lights the rooms. */

import { type GL, type Program, buffer, filter, indices, load, program, sampler, set, whole } from './gl.ts'
import type { Lens, View } from './lens.ts'
import { type Joint, type Life, turns } from './life.ts'
import { film } from './light.ts'
import { type Vec3, scale } from './math.ts'

export type Room = 'outside' | 'study' | 'living' | 'bed' | 'kitchen' | 'cabin' | 'train'
export type Screen = 'tv' | 'monitor' | 'handheld' | 'laptop' | 'cabin' | 'train'
export type Place = 'hero' | 'house' | 'living' | 'bed' | 'kitchen' | 'study' | 'cabin' | 'train'
export type Guest = 'in study' | 'in living' | 'in bed' | 'in kitchen' | 'in the morning'
export type PartName = 'home' | 'land' | 'cabin' | 'train' | Guest

interface PartFile {
  name: PartName
  vertices: number
  triangles: number
  low: Vec3
  high: Vec3
  at: number
  /** What can turn in it (life.ts). */
  joints: Joint[]
}

export interface StageFile {
  rooms: Room[]
  /** The land is the same again after this many metres. */
  period: number
  scales: Record<'moon' | 'ruby' | 'morning' | 'left' | 'right' | 'low', number>
  parts: PartFile[]
  screens: Record<Screen, { room: number; corners: Vec3[] }>
  /** Top, eight corners around the waist, bottom. */
  ruby: Vec3[]
  views: Record<Place, View>
  /** For each of the two light textures a few points, from its upper left corner, and the colours they have there. */
  spots: Spot[][]
}
type Spot = [x: number, y: number, red: number, green: number, blue: number]

export interface Light {
  /** Each room's screen, in the order of `rooms`: light of its own (red, green, blue), then how strongly the game shines there. */
  screens: Float32Array
  moon: Vec3
  ruby: Vec3
  morning: Vec3
  /** The colour the distance fades to, as the window shows it. */
  haze: Vec3
  exposure: number
}

interface Part extends PartFile {
  array: WebGLVertexArrayObject
}

const vertex = `
layout(location=0) in vec3 pos; layout(location=1) in vec2 spot; layout(location=2) in vec4 paint;
uniform mat4 view, joints[${turns}]; uniform vec3 low, high, shift, areas; uniform vec4 screens[7]; uniform sampler2D glow;
out vec2 uv; out vec3 at; out vec3 own; flat out vec3 colour, left, right, below;
void main(){
  int code=int(paint.a*255.+.5); // the room, and what it turns with
  own=mix(low,high,pos); at=(joints[code>>3]*vec4(own,1.)).xyz+shift; uv=spot; colour=pow(paint.rgb,vec3(2.2));
  vec4 screen=screens[code&7]; vec3 part[3];
  for(int i=0;i<3;i++){ vec3 c=texelFetch(glow,ivec2(i,0),0).rgb; part[i]=(screen.rgb+c*c*screen.a)*areas[i]; }
  left=part[0]; right=part[1]; below=part[2];
  gl_Position=view*vec4(at,1.);
}`

const fragment = (fades: boolean) => `
in vec2 uv; in vec3 at; in vec3 own; flat in vec3 colour, left, right, below;
uniform sampler2D first, second, fibre;
uniform vec3 moon, ruby, morning, haze, eye; uniform vec2 air; uniform float exposure, here;
out vec4 o;
${film}
void main(){
  ${fades ? 'if(noise(gl_FragCoord.xy+17.)>=here) discard;' : ''}
  vec3 a=pow(texture(first,uv).rgb,vec3(2.2)), b=pow(texture(second,uv).rgb,vec3(2.2));
  float far=distance(eye,at);
  // the gaps between sheets are thinner than a pixel from afar, and would show as black dashes
  a=max(a,smoothstep(16.,40.,far)*vec3(.16,0.,.16));
  // every sheet has fibres; they show from close by and drown in the distance
  vec3 side=abs(cross(dFdx(own),dFdy(own)));
  vec2 sheet=side.x>side.y&&side.x>side.z?own.yz:side.y>side.z?own.xz:own.xy;
  float close=clamp(1.5-far*.09,0.,1.);
  float grain=(texture(fibre,sheet*2.6).r-.5)*.13*close+(texture(fibre,sheet*.43).r-.5)*.07;
  vec3 light=moon*a.r+ruby*a.g+morning*a.b+left*b.r+right*b.g+below*b.b;
  vec3 c=film(colour*(1.+grain)*light*exposure);
  o=print(mix(c,haze,1.-exp(-max(far-air.x,0.)*air.y)));
}`

/** Undoes scene/bake.py's packing: differences, low bytes apart from high ones. */
function planes(bytes: Uint8Array, at: number, count: number, size: number): Uint16Array {
  const out = new Uint16Array(count * size)
  for (let k = 0; k < size; k++) {
    let last = 0
    for (let i = 0; i < count; i++) {
      const step = (bytes[at + i] as number) | ((bytes[at + count + i] as number) << 8)
      last = (last + ((step >>> 1) ^ -(step & 1))) & 0xffff
      out[i * size + k] = last
    }
    at += count * 2
  }
  return out
}

function corners(bytes: Uint8Array, at: number, count: number): Uint16Array {
  const out = new Uint16Array(count)
  let top = 0
  for (let i = 0; i < count; i++) {
    const v = top - ((bytes[at + i] as number) | ((bytes[at + count + i] as number) << 8))
    out[i] = v
    if (v >= top) top = v + 1
  }
  return out
}

/** A small tile of paper: long soft fibres and fine tooth, made here so nothing has to be loaded. */
function paper(gl: GL): WebGLTexture {
  const size = 256
  const data = new Float32Array(size * size)
  let seed = 7
  const chance = () => {
    seed = (Math.imul(seed, 1103515245) + 12345) >>> 0
    return seed / 4294967296
  }
  for (let i = 0; i < data.length; i++) data[i] = (chance() - 0.5) * 0.55
  for (let k = 0; k < 1500; k++) {
    let x = chance() * size
    let y = chance() * size
    let way = chance() * Math.PI * 2
    const dark = (chance() - 0.5) * 0.5
    for (let j = 0; j < 26; j++) {
      const i = (Math.floor(y) & 255) * size + (Math.floor(x) & 255)
      data[i] = (data[i] as number) + dark
      way += (chance() - 0.5) * 0.3
      x += Math.cos(way)
      y += Math.sin(way)
    }
  }
  const out = new Uint8Array(size * size)
  for (let y = 0; y < size; y++) {
    for (let x = 0; x < size; x++) {
      let sum = 0
      for (const [dx, dy, w] of [[0, 0, 0.4], [1, 0, 0.15], [-1, 0, 0.15], [0, 1, 0.15], [0, -1, 0.15]] as const) sum += (data[((y + dy) & 255) * size + ((x + dx) & 255)] as number) * w
      out[y * size + x] = Math.max(0, Math.min(255, 128 + sum * 170))
    }
  }
  const texture = gl.createTexture()
  gl.bindTexture(gl.TEXTURE_2D, texture)
  gl.texImage2D(gl.TEXTURE_2D, 0, gl.R8, size, size, 0, gl.RED, gl.UNSIGNED_BYTE, out)
  filter(gl, { repeat: true, mips: true })
  return texture
}

const copy = `
uniform sampler2D light; out vec4 o;
void main(){ o=texelFetch(light,ivec2(gl_FragCoord.xy),0).rrrr; }`

/** Puts each three lights into the red, green and blue of one texture. They arrive as plain grey pictures, which every
 *  browser opens, but a room needs them all at once. */
function together(gl: GL, lights: ImageBitmap[], spots: Spot[][]): [WebGLTexture, WebGLTexture] {
  const { width, height } = lights[0] as ImageBitmap
  const p = program(gl, whole, copy)
  p.use()
  const grey = gl.createTexture()
  const frame = gl.createFramebuffer()
  gl.bindFramebuffer(gl.FRAMEBUFFER, frame)
  gl.viewport(0, 0, width, height)
  const three = (first: number) => {
    const texture = gl.createTexture()
    gl.bindTexture(gl.TEXTURE_2D, texture)
    gl.texStorage2D(gl.TEXTURE_2D, 3, gl.RGBA8, width, height)
    gl.framebufferTexture2D(gl.FRAMEBUFFER, gl.COLOR_ATTACHMENT0, gl.TEXTURE_2D, texture, 0)
    gl.bindTexture(gl.TEXTURE_2D, grey)
    for (const [i, light] of lights.slice(first, first + 3).entries()) {
      gl.texImage2D(gl.TEXTURE_2D, 0, gl.R8, gl.RED, gl.UNSIGNED_BYTE, light)
      gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MIN_FILTER, gl.NEAREST)
      light.close()
      gl.colorMask(i === 0, i === 1, i === 2, false)
      gl.drawArrays(gl.TRIANGLES, 0, 3)
    }
    check(gl, spots[first / 3] ?? [])
    gl.bindTexture(gl.TEXTURE_2D, texture)
    filter(gl, { mips: true, most: 2 })
    return texture
  }
  const both: [WebGLTexture, WebGLTexture] = [three(0), three(3)]
  gl.colorMask(true, true, true, true)
  gl.bindFramebuffer(gl.FRAMEBUFFER, null)
  gl.deleteFramebuffer(frame)
  gl.deleteTexture(grey)
  return both
}

/** A browser that converts the lights like photos, or opens them wrongly, would tint every room. So a few known points are
 *  compared before anything is shown. */
function check(gl: GL, spots: Spot[]) {
  const seen = new Uint8Array(4)
  let worst = 0
  let white = true
  for (const [x, y, ...colour] of spots) {
    gl.readPixels(x, y, 1, 1, gl.RGBA, gl.UNSIGNED_BYTE, seen)
    for (const [i, value] of colour.entries()) worst = Math.max(worst, Math.abs(value - (seen[i] as number)))
    white &&= seen.every((value) => value === 255)
  }
  // white everywhere is the answer of a browser that lets no page read its pictures, and says nothing
  if (worst > 20 && !white) throw new Error(`the light came out wrong by ${worst}`)
}

export interface Files {
  stage: StageFile
  bytes: Uint8Array
  /** In the order of `names`. */
  lights: ImageBitmap[]
}

/** The lights of the first texture and of the second (LIGHTS in scene/bake.py). */
const names = ['moon', 'ruby', 'morning', 'left', 'right', 'low']

/** Everything the paper world needs from the server. */
export async function fetchStage(folder: string): Promise<Files> {
  const get = async (name: string) => {
    const answer = await fetch(folder + name)
    if (!answer.ok) throw new Error(`${name}: ${answer.status}`)
    return answer
  }
  const [stage, bytes, lights] = await Promise.all([
    get('stage.json').then((r) => r.json() as Promise<StageFile>),
    get('stage.bin').then(async (r) => new Uint8Array(await r.arrayBuffer())),
    Promise.all(names.map((name) => load(`${folder}light-${name}.avif`))),
  ])
  return { stage, bytes, lights }
}

/** Everything as it was folded. */
const rest = new Float32Array(turns * 16)
for (let i = 0; i < rest.length; i++) rest[i] = i % 16 % 5 ? 0 : 1

/** How far away the haze begins and how quickly it thickens. The house stays clear from everywhere. */
const airs: Partial<Record<PartName, readonly [number, number]>> = { land: [32, 0.0085], cabin: [30, 0.002], train: [90, 0.001] }

export class Stage {
  readonly file: StageFile
  private readonly gl: GL
  private readonly solid: Program
  /** For people, who come and go: only this one may leave out pixels, which costs phones some speed. */
  private readonly fading: Program
  private readonly parts: Part[]
  private readonly textures: [WebGLTexture, WebGLTexture, WebGLTexture]

  constructor(gl: GL, files: Files) {
    this.gl = gl
    this.file = files.stage
    this.solid = program(gl, vertex, fragment(false))
    this.fading = program(gl, vertex, fragment(true))
    this.parts = files.stage.parts.map((part) => {
      const array = gl.createVertexArray()
      gl.bindVertexArray(array)
      let at = part.at
      buffer(gl, planes(files.bytes, at, part.vertices, 3), [{ spot: 0, size: 3, type: gl.UNSIGNED_SHORT, scaled: true }])
      at += part.vertices * 6
      buffer(gl, planes(files.bytes, at, part.vertices, 2), [{ spot: 1, size: 2, type: gl.UNSIGNED_SHORT, scaled: true }])
      at += part.vertices * 4
      const paint = new Uint8Array(part.vertices * 4)
      for (let k = 0; k < 4; k++) for (let i = 0; i < part.vertices; i++) paint[i * 4 + k] = files.bytes[at + k * part.vertices + i] as number
      buffer(gl, paint, [{ spot: 2, size: 4, type: gl.UNSIGNED_BYTE, scaled: true }])
      at += part.vertices * 4
      indices(gl, corners(files.bytes, at, part.triangles * 3))
      gl.bindVertexArray(null)
      return { ...part, array }
    })
    this.textures = [...together(gl, files.lights, files.stage.spots), paper(gl)]
  }

  get fibre(): WebGLTexture {
    return this.textures[2]
  }

  ready(): boolean {
    return this.solid.ready() && this.fading.ready()
  }

  /** `ride`: how far everything outside has gone past the train, which itself stands still. `there`: who is in, from 0 to 1.
   *  `poses`: how things are turned, if not as they were folded. */
  draw(view: Float32Array, lens: Lens, light: Light, glow: WebGLTexture, ride: number, there: Partial<Record<Guest, number>>, poses: Life['poses'], veil: readonly number[]) {
    const { gl, file } = this
    ;[...this.textures, glow].forEach((texture, slot) => {
      gl.activeTexture(gl.TEXTURE0 + slot)
      gl.bindTexture(gl.TEXTURE_2D, texture)
    })
    const { scales } = file
    for (const p of [this.solid, this.fading]) {
      const guests = p === this.fading
      const parts = this.parts.filter((part) => (guests ? (there[part.name as Guest] ?? 0) > 0.004 : !part.name.startsWith('in ')))
      if (!parts.length) continue
      p.use()
      ;['first', 'second', 'fibre', 'glow'].forEach((name, slot) => sampler(gl, p, name, slot))
      set(gl, p, {
        view, veil, eye: lens.eye, haze: light.haze, exposure: light.exposure,
        moon: scale(light.moon, scales.moon), ruby: scale(light.ruby, scales.ruby), morning: scale(light.morning, scales.morning),
        areas: [scales.left, scales.right, scales.low],
      })
      gl.uniform4fv(p.at['screens'] ?? null, light.screens)
      for (const part of parts) {
        set(gl, p, { low: part.low, high: part.high, air: airs[part.name] ?? [0, 0], here: there[part.name as Guest] ?? 1 })
        gl.uniformMatrix4fv(p.at['joints'] ?? null, false, poses[part.name] ?? rest)
        gl.bindVertexArray(part.array)
        for (const x of this.places(part, lens, ride)) {
          set(gl, p, { shift: [x, 0, 0] })
          gl.drawElements(gl.TRIANGLES, part.triangles * 3, gl.UNSIGNED_SHORT, 0)
        }
      }
    }
    gl.bindVertexArray(null)
  }

  /** Where the house is while the train rides: it comes past again every third time the land repeats. */
  past(ride: number): number {
    const round = this.file.period * 3
    return ((((ride + round / 2) % round) + round) % round) - round / 2
  }

  private places(part: Part, lens: Lens, ride: number): number[] {
    if (part.name === 'train') return [0]
    if (part.name !== 'land') return [this.past(ride)]
    // as many copies side by side as it takes from the eye to the last hill
    const { period } = this.file
    const away = part.high[1] - lens.eye[1]
    const from = lens.eye[0] + Math.min(0, lens.x - lens.span / 2) * away - part.high[0] - ride
    const to = lens.eye[0] + Math.max(0, lens.x + lens.span / 2) * away - part.low[0] - ride
    const out: number[] = []
    for (let k = Math.ceil(from / period); k * period <= to; k++) out.push(k * period + ride)
    return out
  }
}
