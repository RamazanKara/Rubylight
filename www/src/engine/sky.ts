/** The sky: four sheets of paper, one behind the other, each with a cut lower edge. Stars are pinholes in them, and the
 *  moon is a crescent cut with a knife that hangs on a thread. */

import { type GL, type Program, program, sampler, set } from './gl.ts'
import type { Lens } from './lens.ts'
import { film } from './light.ts'
import type { Vec3 } from './math.ts'

const vertex = `
out vec2 p;
void main(){ p=vec2((gl_VertexID<<1)&2,gl_VertexID&2)*2.-1.; gl_Position=vec4(p,1.,1.); }`

const fragment = `
in vec2 p; out vec4 o;
uniform sampler2D fibre;
uniform vec3 sheets[4], cut, hole; uniform vec4 lens; uniform vec3 moon; uniform float day, time;
${film}
float hash(vec2 q){ return fract(sin(dot(q,vec2(127.1,311.7)))*43758.5453); }
// the cut runs by hand: long swings with short, straight strokes in them
float edge(float x,float k){
  float s=floor(x*26.+k*3.),f=fract(x*26.+k*3.);
  float hand=mix(hash(vec2(s,k)),hash(vec2(s+1.,k)),f)-.5;
  return sin(x*(4.1+k)+k*2.4)*.62+sin(x*(9.7-k*1.3)+k*4.1)*.38+hand*.34;
}
void main(){
  vec2 d=vec2(lens.x+p.x*lens.z*.5,lens.y+p.y*lens.w*.5);     // where this pixel looks, at a distance of 1
  float pixel=lens.z*veil.w;
  vec3 c=sheets[3]; float deep=0.;
  const float at[3]=float[3](.047,.098,.178), swing[3]=float[3](.0065,.011,.018);
  for(int i=0;i<3;i++){
    float line=at[i]+swing[i]*edge(d.x,float(i));
    float over=d.y-line;                                     // above the line hangs the next sheet, nearer to us
    float shadow=exp(min(over,0.)/(.010+.006*float(i)))*(1.-smoothstep(-pixel,pixel,over));
    c*=1.-shadow*mix(.42,.13,day);
    float in_=smoothstep(-pixel*.7,pixel*.7,over);
    c=mix(c,sheets[2-i],in_);
    float rim=in_*(1.-smoothstep(pixel*.6,pixel*1.9,over));
    c=mix(c,cut,rim*mix(.55,.8,day));
    deep+=in_;
  }
  c*=1.+(texture(fibre,d*5.3).r-.5)*.10+(texture(fibre,d*1.1).r-.5)*.07;
  // pinholes: behind the night hangs something warm. None lies behind the page's bar
  if(day<.99){
    vec2 q=d*46.; vec2 cell=floor(q); vec2 r=vec2(hash(cell),hash(cell+7.3)); float big=hash(cell+3.1);
    if(big>.80&&d.y>.05){
      vec2 e=(q-cell-.2-.6*r)/46.; float turn=r.x*6.28; e=mat2(cos(turn),sin(turn),-sin(turn),cos(turn))*e;
      float size=max(.00022+.00042*pow((big-.80)*5.,3.),pixel*.62);
      float s=length(e*vec2(1.,1.28))+size*.16*sin(atan(e.y,e.x)*3.+r.y*9.);
      float lit=smoothstep(size+pixel*.6,size-pixel*.5,s)*(.74+.26*sin(time*(.35+r.x*.5)+r.y*40.));
      c=mix(c,hole,lit*(.30+.62*(big-.80)*5.)*smoothstep(.05,.085,d.y)*smoothstep(.90,.82,p.y)*(1.-day));
    }
  }
  if(moon.z>0.){
    vec2 m=(d-moon.xy)/moon.z; float w=pixel/moon.z;
    float out_=length(m)-1., bite=length(m-vec2(.46,.20))-.86;
    float face=smoothstep(w*.7,-w*.7,max(out_,-bite));
    // its shadow on the sky's paper, and the thread it hangs on
    vec2 n=m-vec2(.10,-.13); float under=max(length(n)-1.,.86-length(n-vec2(.46,.20)));
    c*=1.-.40*smoothstep(.16,-.05,under)*(1.-face);
    vec2 knot=vec2(-.18,.94);
    float thread=smoothstep(w*.8,w*.1,abs(m.x-knot.x))*step(knot.y,m.y)*smoothstep(3.4,1.4,m.y);
    c=mix(c,mix(hole*.42,vec3(1.),day),thread*.6);
    float fold=smoothstep(-.02,.02,dot(m-vec2(-.55,-.08),vec2(.35,1.)));
    vec3 paper_=mix(hole*vec3(1.,.985,.95),vec3(1.,.99,.97),day)*mix(.90,1.,fold)*(1.+(texture(fibre,m*.23).r-.5)*.16);
    o=print(c); o.rgb=mix(o.rgb,paper_,face); return;
  }
  o=print(c);
}`

export interface Heaven {
  /** Four colours from the top sheet to the horizon, as the window shows them. */
  sheets: Float32Array
  cut: Vec3
  hole: Vec3
  moon: Vec3
  day: number
}

export class Sky {
  private readonly gl: GL
  private readonly program: Program
  private readonly fibre: WebGLTexture

  constructor(gl: GL, fibre: WebGLTexture) {
    this.gl = gl
    this.fibre = fibre
    this.program = program(gl, vertex, fragment)
  }

  ready(): boolean {
    return this.program.ready()
  }

  /** Last of the solid things, so that only the pixels nothing covers are painted. */
  draw(lens: Lens, aspect: number, heaven: Heaven, veil: readonly number[], time: number) {
    const { gl, program: p } = this
    p.use()
    gl.activeTexture(gl.TEXTURE0)
    gl.bindTexture(gl.TEXTURE_2D, this.fibre)
    sampler(gl, p, 'fibre', 0)
    const tilt = Math.tan((lens.pitch * Math.PI) / 180)
    gl.uniform3fv(p.at['sheets'] ?? null, heaven.sheets)
    set(gl, p, { lens: [lens.x, lens.y + tilt, lens.span, lens.span * aspect], cut: heaven.cut, hole: heaven.hole, moon: heaven.moon, day: heaven.day, veil, time })
    gl.drawArrays(gl.TRIANGLES, 0, 3)
  }
}
