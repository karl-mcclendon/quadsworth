const check = (ok,message) => { if (!ok) throw Error(message) }
const point = p => Array.isArray(p) && p.length===3 && p.every(Number.isFinite)
const dot = (a,b) => a[0]*b[0]+a[1]*b[1]+a[2]*b[2]
const cross = ([x,y,z],[u,v,w]) => [y*w-z*v,z*u-x*w,x*v-y*u]
const scaled = (a,k) => a.map(x=>x*k)
const basis = [[1,0,0],[0,1,0],[0,0,1]]
const zero = [0,0,0]
export const clamp = t => Math.min(1,Math.max(0,t))
export const smooth = x => { const t=clamp(x); return t*t*(3-2*t) }
export const bell = (x,w) => Math.exp(-((x/w)**2))
export const signedPower = (x,e,epsilon=0) => Math.abs(x)<epsilon?0:Math.sign(x)*Math.abs(x)**e
export const mix = (a,b,t) => Array.isArray(a)?a.map((x,i)=>mix(x,b[i],t)):a+(b-a)*t
export const cubic = (a,b,c,d,t) => Array.isArray(a)
  ? a.map((x,i)=>cubic(x,b[i],c[i],d[i],t))
  : a*(1-t)**3+3*b*t*(1-t)**2+3*c*t*t*(1-t)+d*t**3

export function sample(n,fn,{from=0,to=1,closed=false}={}) {
  check(Number.isSafeInteger(n) && n>=2 && n<=2000000 && [from,to].every(Number.isFinite),'invalid sampling interval')
  const m=closed?n:n-1
  return Array.from({length:n},(_,i)=>fn(i===m?to:from+(to-from)*i/m,i))
}

export function ring(n,fn,from=0) {
  check(n>=3,'a ring needs at least three samples')
  return sample(n,fn,{from,to:from+2*Math.PI,closed:true})
}

export function profile(knots,{method='linear',extrapolate=false}={}) {
  check(['linear','cubic'].includes(method),'invalid profile interpolation')
  check(knots.length>=2 && knots.every((p,i)=>Array.isArray(p) && p.length>=2 &&
    p.length===knots[0].length && p.every(Number.isFinite) && (!i || p[0]>knots[i-1][0])),
    'expected rectangular profile with strictly increasing stations')
  const rows=knots.map(r=>r.slice())
  return x=>{
    check(Number.isFinite(x),'invalid profile station')
    const last=rows.length-1
    if (!extrapolate && (x<=rows[0][0] || x>=rows[last][0])) return rows[x<=rows[0][0]?0:last].slice()
    let i=0, j=last
    while (j-i>1) {
      const m=(i+j)>>1
      if (rows[m][0]<=x) i=m
      else j=m
    }
    const a=rows[i], b=rows[j], h=b[0]-a[0], t=(x-a[0])/h
    if (method==='linear') return mix(a,b,t)
    const prev=rows[Math.max(i-1,0)], next=rows[Math.min(last,j+1)]
    return a.map((v,k)=>k===0?x:cubic(v,v+h*(b[k]-prev[k])/(b[0]-prev[0])/3,
      b[k]-h*(next[k]-v)/(next[0]-a[0])/3,b[k],t))
  }
}

export function ellipse(rx,ry,{center=[0,0],exponent=1,epsilon=0}={}) {
  check([rx,ry,exponent].every(v=>Number.isFinite(v)&&v>0) &&
    center.length===2 && center.every(Number.isFinite) && Number.isFinite(epsilon) && epsilon>=0,
    'invalid section radius, center or exponent')
  const [cx,cy]=center
  const shape=t=>signedPower(t,exponent,epsilon)
  const extent=t=>Math.max(0,1-Math.abs(t)**(2/exponent))**(exponent/2)
  return {
    point:angle=>[cx+rx*shape(Math.cos(angle)),cy+ry*shape(Math.sin(angle))],
    x:(y,sign=1)=>cx+sign*rx*extent((y-cy)/ry),
    y:(x,sign=1)=>cy+sign*ry*extent((x-cx)/rx)
  }
}

export function frame(options={}) {
  return compose(options,basis,zero,1,null)
}

export function referenceFrame({origin,scale,axes,center,distance},{digits=null}={}) {
  check(distance==null,'a perspective camera needs a depth per sample')
  check(Array.isArray(origin) && origin.length===2 && origin.every(Number.isFinite) &&
    point(center) && axes?.length===3 && axes.every(point) && Number.isFinite(scale),
    'invalid reference camera')
  const [x,y,z]=axes
  check(axes.every(v=>Math.abs(dot(v,v)-1)<1e-4) && Math.abs(dot(x,y))<1e-4 &&
    Math.hypot(...cross(x,y).map((a,i)=>a-z[i]))<1e-4,'invalid reference axes')
  const normalize=v=>scaled(v,1/Math.hypot(...v))
  const right=normalize(x), forward=normalize(cross(x,y))
  return frame({origin:[...origin,0],scale,axes:[right,cross(forward,right),forward],offset:center,yDown:true,digits})
}

function compose(options,parent,translation,unit,precision) {
  const {scale=1,origin=zero,offset=zero,axes=basis,yDown=false,digits=precision}=options
  check(Number.isFinite(scale) && scale>0 && Number.isFinite(unit*scale),'expected a positive unit scale')
  check(point(origin) && point(offset) && axes.length===3 && axes.every(point) &&
    (digits===null || (Number.isInteger(digits)&&digits>=0&&digits<=15)),'invalid coordinate frame')
  const apply=(basis,p)=>basis[0].map((v,i)=>v*p[0]+basis[1][i]*p[1]+basis[2][i]*p[2])
  const mapped=axes.map((a,i)=>apply(parent,i===1&&yDown?scaled(a,-1):a))
  const determinant=dot(cross(mapped[0],mapped[1]),mapped[2])
  check(Number.isFinite(determinant) && Math.abs(determinant)>1e-12,'singular coordinate frame')
  const sign=Math.sign(determinant), mm=unit*scale
  const round=x=>digits===null?x:+x.toFixed(digits)
  const vector=p=>{
    check(point(p),'expected three finite coordinates')
    return apply(mapped,p)
  }
  const distance=v=>round(v*mm)
  const anchor=apply(parent,scaled(offset,unit)).map((x,i)=>x+translation[i])
  const raw=p=>vector(p.map((v,i)=>(v-origin[i])*mm)).map((x,i)=>x+anchor[i])
  const pt=p=>raw(p).map(round)
  const place=([x,y,z,...rest])=>[...pt([x,y,z]),...rest]
  const local=child=>compose(child,mapped,raw(zero),mm,digits)
  const wall=(object,at,normal,along=[0,1,0],stat={wall_mm:{index:0,at_mm:0}})=>
    ({section:{plane:{object,origin:pt(at),normal:vector(normal),along:vector(along)},stat}})
  const thickness=(name,object,at,normal,width,tolerance_mm,along=[0,1,0])=>{
    check(Number.isFinite(width)&&width>0&&Number.isFinite(tolerance_mm)&&tolerance_mm>0,
      'expected positive thickness and tolerance')
    const target=distance(width)
    return {require:{name,measure:wall(object,at,normal,along),hard:true,min:target-tolerance_mm,max:target+tolerance_mm}}
  }
  const axes3=[mapped[0],scaled(mapped[1],sign),mapped[2]]
  const planar=()=>{
    check(axes3.every((a,i)=>axes3.every((b,j)=>Math.abs(dot(a,b)-Number(i===j))<1e-9)),
      'construct requires orthonormal axes')
  }
  const axis=(i,v)=>round(dot(axes3[i],anchor)+(v-origin[i])*mm*(i===1?sign:1))
  const orientation=()=>axes3.every((a,i)=>a.every((x,j)=>x===basis[i][j]))?{}:{x_axis:axes3[0],y_axis:axes3[1]}
  function sections(rows) {
    planar()
    const values=rows.map(([y,x,z,rx,front,rear])=>[axis(1,y),axis(0,x),axis(2,z),distance(rx),distance(front),distance(rear)])
    if (values[0]?.[0]>values.at(-1)?.[0]) values.reverse()
    check(values.length>=2 && values.every((r,i)=>r.every(Number.isFinite) && (!i || r[0]>values[i-1][0])),
      'expected ordered surface sections')
    return values
  }
  function bounds([x,y],[w,h]) {
    planar()
    check(w>0 && h>0,'expected positive half extents')
    return [axis(0,x-w),axis(1,y-sign*h),axis(0,x+w),axis(1,y+sign*h)]
  }
  function guide(knots,{side=1,...opts}={}) {
    planar()
    check(side===1||side===-1,'expected guide side 1 or -1')
    const points=knots.map(([x,y,r,h=0])=>[axis(0,side*x),axis(1,y),distance(r),distance(h)])
    if (side<0) points.reverse()
    return {points,...opts}
  }
  const body=(name,color,rows,opts)=>({name,color,...orientation(),sections:sections(rows),guides:[],...opts})
  const layer=(name,color,on,center,halfSize,{offset=0,...opts})=>({
    name,color,on,...orientation(),bounds:bounds(center,halfSize),offset_mm:distance(offset),guides:[],...opts
  })
  return {pt,vector,place,distance,local,wall,thickness,sections,bounds,guide,body,layer,sign}
}
