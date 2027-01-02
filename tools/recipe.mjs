import {writeFileSync} from 'node:fs'
import {frame, ring, signedPower} from './geometry.mjs'
export * from './geometry.mjs'

const color = c => {
  if (Array.isArray(c)) return c
  const hex=c.replace(/^#/,'')
  if (!/^[\da-f]{6}$/i.test(hex)) throw Error('invalid color '+c)
  return hex.match(/../g).map(h=>parseInt(h,16)/255).map(v=>v<=.04045?v/12.92:((v+.055)/1.055)**2.4)
}
export function model(prefix,{frame:space,output=prefix+'.json',...options}={}) {
  if (space && Object.keys(options).length) throw Error('specify a frame or coordinate options')
  const units=space??frame(options)
  const {pt,vector,distance,sign}=units
  const edits=[], used=new Set()
  let first=0
  const id = name => {
    let i=1, base=prefix+'_'+name, key=base
    while(used.has(key)) key=base+'_'+(++i)
    used.add(key)
    return key
  }
  function patch(name,c,rows,{closed=false,caps=false,steps=5,around=4,flip=false}={}) {
    const key=id(name)
    edits.push({loft:{name:key,color:color(c),rows:rows.map(row=>row.map(pt)),closed,caps,steps,around,flip}})
    return key
  }
  function loft(name,c,rows,{n=32,steps=5,around=2,caps=true,warp=p=>p,flip=false}={}) {
    return patch(name,c,rows.map(([y,x,z,rx,rz,e=1],i)=>ring(n,t=>{
      return warp([x+rx*signedPower(Math.cos(t),e),y,z+rz*signedPower(Math.sin(t),e)],t,i)
    })),{closed:true,caps,steps,around,flip})
  }
  function tube(name,c,path,radius,{n=12,steps=5,up=[0,0,1],closed=false}={}) {
    const key=id(name)
    const points=path.map(([x,y,z,r=radius,s=r])=>[...pt([x,y,z]),distance(r),distance(s)])
    if(closed && points.length>2 && points[0].slice(0,3).every((x,i)=>Math.abs(x-points.at(-1)[i])<.00001)) points.pop()
    edits.push({sweep:{name:key,color:color(c),path:points,segments:n,steps,up:vector(up),closed}})
    return key
  }
  function stitch(name,c,patches,{curves={},...opts}={}) {
    const key=id(name)
    const node=p=>Array.isArray(p)?pt(p):{
      ...p,point:pt(p.point),...(p.color==null?{}:{color:color(p.color)})
    }
    const sections=patches.map(({rows,start,end,...patch})=>({
      ...patch,...(rows?{rows:rows.map(row=>row.map(node))}:{}),
      ...(start?{start:node(start)}:{}),...(end?{end:node(end)}:{})
    }))
    const paths=Object.fromEntries(Object.entries(curves).map(([k,path])=>[k,path.map(pt)]))
    edits.push({stitch:{...opts,name:key,color:color(c),curves:paths,patches:sections}})
    return key
  }
  function remap(objects,axis,stations,{origin=[0,0,0],max_shift_mm}={}) {
    if (!(Number.isFinite(max_shift_mm)&&max_shift_mm>=0)) throw Error('expected a displacement bound in mm')
    edits.push({remap:{objects,axis:vector(axis),origin_mm:pt(origin),
      stations_mm:stations.map(pair=>pair.map(distance)),max_shift_mm}})
  }
  function oval(name,c,[x,y,z],[rx,ry,rz],{n=24,steps=2,around=1,...rest}={}) {
    const rings=Array.from({length:17},(_,i)=>{
      const a=(i/16-.5)*(Math.PI-.012)
      return [y-sign*ry*Math.sin(a),x,z,rx*Math.cos(a),rz*Math.cos(a)]
    })
    return loft(name,c,rings,{n,steps,around,...rest})
  }
  function mirror(start=first) {
    for (const entry of edits.slice(start)) {
      const op=Object.values(entry)[0]
      if(op?.name) edits.push({mirror:{object:op.name,name:id(op.name.slice(prefix.length+1)+'_mirrored')}})
    }
    first=edits.length
  }
  function save(destination=output) {
    writeFileSync(destination,'[\n'+edits.map(edit=>JSON.stringify(edit,(_,v)=>{
      if(typeof v!=='number') return v
      if(!Number.isFinite(v)) throw Error('invalid number in '+Object.values(edit)[0].name)
      return +v.toFixed(6)
    })).join(',\n')+'\n]\n')
  }
  return {...units,loft,patch,tube,oval,stitch,remap,save,mirror,edits,color}
}
