import {writeFileSync} from 'node:fs'

const color = c => {
  if (Array.isArray(c)) return c
  const hex=c.replace(/^#/,'')
  if (!/^[\da-f]{6}$/i.test(hex)) throw Error('invalid color '+c)
  return hex.match(/../g).map(h=>parseInt(h,16)/255).map(v=>v<=.04045?v/12.92:((v+.055)/1.055)**2.4)
}
const signed = (v,e) => Math.sign(v)*Math.abs(v)**e

export function model(prefix,{scale=1,origin=[0,0,0],yDown=false,output=prefix+'.json'}={}) {
  if (!(Number.isFinite(scale) && scale>0)) throw Error('Expected a positive unit scale')
  const sign=yDown?-1:1
  const vector=([x,y,z])=>[x,sign*y,z]
  const pt=([x,y,z])=>[(x-origin[0])*scale,sign*(y-origin[1])*scale,(z-origin[2])*scale]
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
    return patch(name,c,rows.map(([y,x,z,rx,rz,e=1],i)=>Array.from({length:n},(_,j)=>{
      const t=j*2*Math.PI/n
      return warp([x+rx*signed(Math.cos(t),e),y,z+rz*signed(Math.sin(t),e)],t,i)
    })),{closed:true,caps,steps,around,flip})
  }
  function tube(name,c,path,radius,{n=12,steps=5,up=[0,0,1],closed=false}={}) {
    const key=id(name)
    const points=path.map(([x,y,z,r=radius,s=r])=>[...pt([x,y,z]),r*scale,s*scale])
    if(closed && points.length>2 && points[0].slice(0,3).every((x,i)=>Math.abs(x-points.at(-1)[i])<.00001)) points.pop()
    edits.push({sweep:{name:key,color:color(c),path:points,segments:n,steps,up:vector(up),closed}})
    return key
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
  return {loft,patch,tube,oval,save,mirror,edits,pt,color}
}
