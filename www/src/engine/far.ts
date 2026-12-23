/** What stands around the lit window far away on the hills: a friend's little house, or the last train. Paper as well, but seen
 *  from so far away that a flat sheet does. The game in the window is a sheet of its own (journey.ts). */

import { type GL, type Program, program, set } from './gl.ts'
import { film } from './light.ts'
import type { Vec3 } from './math.ts'

const vertex = `
uniform mat4 view; uniform vec3 middle; out vec2 at;
void main(){ vec2 q=vec2(gl_VertexID&1,gl_VertexID>>1); at=mix(vec2(-2.4,-1.),vec2(9.,1.3),q); gl_Position=view*vec4(middle+vec3(at.x,.03,at.y),1.); }`

const fragment = `
in vec2 at; out vec4 o;
uniform float much, train, day, lit;
${film}
float box(vec2 p, vec2 b){ p=abs(p)-b; return max(p.x,p.y); }
void main(){
  vec3 wall=mix(vec3(.275,.285,.445),vec3(.955,.93,.885),day), high=mix(vec3(.37,.385,.58),vec3(.88,.845,.79),day);
  vec3 low=mix(vec3(.2,.205,.335),vec3(.80,.765,.72),day), warm=mix(vec3(1.,.76,.5),vec3(.70,.80,.90),day);
  vec3 c; float d;
  if(train<.5){
    // it unfolds from the ground like a page of a pop-up book
    vec2 p=vec2(at.x,(at.y+.62)/max(much,.01)-.62);
    float gable=abs(p.x)*.86+p.y;
    float body=max(box(p-vec2(0.,.2),vec2(.62,.82)),gable-.86), roof=max(max(gable-1.02,.82-gable),.22-p.y);
    float chimney=box(p-vec2(.38,.78),vec2(.075,.2)), door=box(p-vec2(-.42,-.4),vec2(.1,.22));
    d=min(min(body,roof),chimney);
    c=min(roof,chimney)<0.?high:door<0.?low:wall;
    c*=mix(.86,1.,smoothstep(.6,-.5,p.x));
  } else {
    // it comes out from behind the house, three carriages long
    vec2 p=vec2(at.x-9.*(1.-much),at.y);
    float n=clamp(floor((p.x+1.05)/2.1),0.,3.); vec2 q=vec2(p.x-n*2.1,p.y-.03);
    float front=n<.5?(q.x+.98)*.8-(q.y+.45)*.34:1.;
    d=max(box(q,vec2(1.,.42)),-front);
    c=q.y>.33?high:q.y<-.26?low:wall;
    float seat=min(box(vec2(abs(q.x)-.68,q.y+.03),vec2(.2,.16)),n<.5?9.:box(q+vec2(0.,.03),vec2(.32,.16)));
    c=mix(c,warm*mix(.82,1.,day),smoothstep(.012,-.012,seat)*(n<.5?step(0.,q.x):1.));
    float wheel=length(vec2(abs(q.x)-.6,q.y+.47))-.11;
    if(wheel<0.&&d>0.) c=low*.7;
    d=min(d,wheel);
    // the rails
    float rail=abs(at.y+.58)-.018;
    if(rail<d){ d=rail; c=high*.8; }
  }
  // the window is dark until the game is in it, and then its light falls out
  float pane=box(at,vec2(.32,.18));
  if(pane<0.) c=low*.55;
  c+=warm*(1.-day)*.32*lit*exp(-5.5*max(pane,0.));
  float edge=max(fwidth(d),1e-4);
  o=print(c);
  o.a=smoothstep(edge*.6,-edge*.6,d)*smoothstep(0.,.12,much);
}`

export interface Hills {
  /** From 0, nothing there, to 1. */
  much: number
  /** Whether the game is in its window. */
  lit: number
  /** 0 a house, 1 the train. */
  train: number
  middle: Vec3
}

export class Far {
  private readonly gl: GL
  private readonly program: Program

  constructor(gl: GL) {
    this.gl = gl
    this.program = program(gl, vertex, fragment)
  }

  ready(): boolean {
    return this.program.ready()
  }

  /** Last of all: its edges are soft, and whatever is nearer covers it. */
  draw(view: Float32Array, { middle, ...rest }: Hills, day: number, veil: readonly number[]) {
    const { gl, program: p } = this
    p.use()
    set(gl, p, { view, middle, day, veil, ...rest })
    gl.enable(gl.BLEND)
    gl.blendFunc(gl.SRC_ALPHA, gl.ONE_MINUS_SRC_ALPHA)
    gl.depthMask(false)
    gl.drawArrays(gl.TRIANGLE_STRIP, 0, 4)
    gl.depthMask(true)
    gl.disable(gl.BLEND)
  }
}
