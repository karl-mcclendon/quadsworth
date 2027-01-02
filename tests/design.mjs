import {test} from 'node:test'
import assert from 'node:assert/strict'
import {mkdtempSync,readFileSync,rmSync} from 'node:fs'
import {tmpdir} from 'node:os'
import {join} from 'node:path'
import {explore,comparePair} from '../tools/design.mjs'
import {frame, referenceFrame, model, profile, ellipse, sample, ring} from '../tools/recipe.mjs'

test('recipe discovery matches the public module and generated edits',async()=>{
  const topic=JSON.parse(readFileSync(new URL('../docs/agents/recipes.json',import.meta.url)))
  const api=await import(new URL('../'+topic.module,import.meta.url))
  assert.deepEqual(Object.keys(topic.exports).sort(),Object.keys(api).sort())
  const m=api.model('part')
  for(const name of Object.keys(topic.frame)) assert.equal(typeof m[name],'function',name)
  for(const name of Object.keys(topic['model.append'])) assert.equal(typeof m[name],'function',name)
  const rows=[1,0].map(y=>topic['loft.row'].map(key=>({
    y,center_x:2,center_z:3,radius_x:4,radius_z:5,'exponent=1':1
  })[key]))
  const key=m.loft('section','#ff0000',rows,{n:4})
  m.mirror()
  assert.deepEqual(m.edits[0].loft.rows[0][0],[6,1,3])
  assert.deepEqual(m.edits[0].loft.color,[1,0,0])
  assert.equal(m.edits[1].mirror.object,key)
})

const target=(id,axis,value,kind='require')=>({id,unit:'mm',kind,target:value,tolerance:0.05,source:'drawing',
  measure:{section:{plane:{object:'part',origin:[0,0,0],along:[0,1,0],normal:axis},stat:{wall_mm:{at_mm:0,index:0}}}}})
const metrics=[target('width',[1,0,0],20),target('depth',[0,0,1],13,'observe')]
const options=(out)=>({out,source:import.meta.url,input:'empty',metrics})
function trial(t) {
  const dir=mkdtempSync(join(tmpdir(),'qw-test-'))
  t.after(()=>rmSync(dir,{force:true,recursive:true}))
  return join(dir,'pilot')
}
const part=({r,s})=>[{construct:{name:'form',surfaces:[{name:'part',color:[0.3,0.4,0.5],edge_mm:1.3,tolerance_mm:0.06,
  sections:[[-8,0,0,1,1,1],[-4,0,0,r,s,s],[4,0,0,r,s,s],[8,0,0,1,1,1]]}]}}]
test('fit a linked pair with ranked measurements and a null direction',t=>{
  const out=trial(t)
  const branch={controls:{r:[8,4,14,1],total:[13,10,20,1],idle:[1,0,2,1]},derive:p=>({s:p.total-p.r}),make:part}
  const x=explore({...options(out),alternatives:{free:branch,blocked:{...branch,controls:{...branch.controls,r:[7,5,8,1]}}}})
  const {free,blocked}=x.alternatives
  assert.ok(free.valid,JSON.stringify(free.attempts))
  assert.ok(Math.abs(free.values.width-20)<=.05 && Math.abs(free.values.depth-13)<.05)
  assert.ok(free.probes.some(p=>p.id==='idle' && !p.visible.length))
  assert.deepEqual(free.unobserved,['idle'])
  assert.equal(blocked.valid,false)
  assert.ok(blocked.attempts.every(r=>r.controls.r<=8))
  assert.equal(JSON.parse(readFileSync(join(out,'free','recipe.json'))).at(-1).require.name,'width')
  assert.throws(()=>comparePair({out,pair:['free','blocked'],scope:'test',views:[{name:'face',view:'front'}]}),/verified/)
})
test('missing material interval cannot satisfy a required clearance',t=>{
  const out=trial(t), opening=target('opening',[1,0,0],5)
  opening.measure.section.stat={clearance_mm:{at_mm:0,index:0}}
  const result=explore({...options(out),metrics:[opening,metrics[0]],alternatives:{solid:{fixed:{r:10,s:7},make:part}}})
  assert.equal(result.alternatives.solid.valid,false)
  assert.deepEqual(result.alternatives.solid.attempts[0].missing,['opening'])
  assert.ok(Math.abs(result.alternatives.solid.values.width-20)<.05)
})
test('duplicate IDs and stale inputs cannot launch a study',t=>{
  const opts={...options(trial(t)),alternatives:{fixed:{fixed:{r:10,s:7},make:part}}}
  assert.throws(()=>explore({...opts,metrics:[metrics[0],metrics[0]]}),/duplicate/)
  assert.throws(()=>explore({...opts,base:{file:'missing.qw'}}),/revision/)
})

test('alternative sweeps and section surfaces satisfy the same gauge',t=>{
  const out=trial(t)
  const controls={r:[8,6,13,1]}
  const lathe={controls,derive:({r})=>({s:r}),make:part}
  const sweep={controls,make:({r})=>[{sweep:{name:'part',path:[[-0.01,-9,0,r,r],[0,0,0,r,r],[0,9,0,r,r]],
    segments:32,steps:3,up:[0,0,1],color:[0.2,0.3,0.1]}}]}
  const watch={id:'cost',kind:'monitor',unit:'faces',measure:{triangles:{objects:['part']}}}
  const study=explore({...options(out),metrics:[metrics[0],watch],alternatives:{lathe,sweep}})
  for (const result of Object.values(study.alternatives)) {
    assert.ok(result.valid,JSON.stringify(result.attempts))
    assert.ok(result.probes.some(p=>p.resolved.includes('width')))
  }
  assert.notEqual(study.alternatives.lathe.values.cost,study.alternatives.sweep.values.cost)
})
test('new work on an existing revision preserves the input and embedded limits',t=>{
  const out=trial(t)
  const seed=explore({...options(out),metrics:[metrics[0]],alternatives:{seed:{fixed:{r:10,s:6},make:part}}})
  const base={file:join(out,'seed','recipe.qw'),revision:seed.alternatives.seed.revision}
  const history=readFileSync(join(base.file,'project.json'))
  const edit={controls:{k:[1,.8,1.3,.1]},make:({k})=>[{transform:{objects:['part'],scale:[1,1,k],translate:[0,0,0]}}]}
  const run={...options(out+'-revision'),metrics:[metrics[1]],base,alternatives:{edit}}
  const result=explore(run).alternatives.edit
  assert.ok(result.valid,JSON.stringify(result.attempts))
  assert.ok(Math.abs(result.values.depth-13)<.05)
  assert.deepEqual(history,readFileSync(join(base.file,'project.json')))
  assert.throws(()=>explore({...run,base:{...base,revision:'0'.repeat(64)}}),/revision/)
})

test('observation error is kept separate from hard acceptance',t=>{
  const out=trial(t)
  const branch={fixed:{r:10,s:10},make:part}
  const {alternatives}=explore({...options(out),alternatives:{branch}})
  assert.ok(alternatives.branch.valid)
  const audit=JSON.parse(readFileSync(join(out,'branch','audit.json')))
  assert.equal(audit.results.goals.hard_failed,0)
  assert.equal(audit.results.goals.failed,1)
  const steps=JSON.parse(readFileSync(join(out,'branch','recipe.json')))
  assert.deepEqual(steps.filter(e=>e.require).map(e=>e.require.name),['width'])
})

test('calibrated planes, dimensions, guides and layers share one datum',()=>{
  const camera={origin:[10,20],scale:2,axes:[[0,0,-1],[0,1,0],[1,0,0]],center:[30,4,6],distance:null}
  const f=referenceFrame(camera)
  assert.deepEqual(f.pt([14,15,3]),[36,14,-2])
  assert.deepEqual(f.vector([0,1,0]),[0,-1,0])
  assert.deepEqual(f.place([14,15,3,8,9]),[36,14,-2,8,9])
  const child=f.local({offset:[14,15,3],yDown:true,scale:0.5})
  assert.deepEqual(child.pt([0,4,7]),[43,18,-2])
  const wall=child.thickness('span','beam',[0,4,7],[1,0,0],8,0.2).require
  assert.deepEqual(wall.measure.section.plane,{object:'beam',origin:[43,18,-2],normal:[0,0,-1],along:[0,1,0]})
  assert.equal(wall.max,8.2)
  const a=f.body('stock',[1,0,0],[[18,11,4,5,4,3],[20,11,4,4,4,3]],{edge_mm:1,tolerance_mm:0.1})
  assert.deepEqual(a.sections,[[4,-4,38,8,8,6],[8,-4,38,10,8,6]])
  assert.deepEqual(a.x_axis,[0,0,-1])
  const layer=f.layer('top',[0,1,0],'stock',[11,19],[2,1],{offset:-1,thickness_mm:4})
  assert.deepEqual(layer.bounds,[-8,4,0,8])
  assert.equal(layer.offset_mm,-2)
  assert.deepEqual(frame({scale:2}).guide([[1,2,3,4],[3,1,4]],{side:-1}).points,[[-6,2,8,0],[-2,4,6,8]])
  assert.throws(()=>referenceFrame({...camera,distance:120}),/perspective/)
  assert.throws(()=>referenceFrame({...camera,scale:-1}),/scale/)
  assert.throws(()=>frame({axes:[[1,0,0],[1,0,0],[0,0,1]]}),/singular/)
  assert.throws(()=>frame({axes:[[1,0,0],[1,1,0],[0,0,1]]}).guide([]),/orthonormal/)
})

test('dependent cross sections and attachments interpolate the same profile',()=>{
  const knots=[[1,4,2],[3,6,3],[9,12,6]]
  const round=profile(knots,{method:'cubic'})
  assert.deepEqual(round(0),knots[0])
  assert.deepEqual(round(9),knots[2])
  assert.deepEqual(profile(knots,{extrapolate:true})(11),[11,14,7])
  const [,a,b]=round(6)
  const r=ellipse(a,b,{exponent:0.6,center:[3,1]})
  const [x,y]=r.point(Math.PI/6)
  assert.ok(Math.abs(r.x(y)-x)<1e-10)
  assert.ok(Math.abs(r.y(x)-y)<1e-10)
  assert.equal(r.y(3,-1),-3.5)
  assert.deepEqual(sample(3,t=>t,{from:-1,to:1}),[-1,0,1])
  assert.equal(ring(4,t=>t).at(-1),1.5*Math.PI)
  assert.throws(()=>profile([[1,1],[1,2]]),/increasing/)
  assert.throws(()=>ellipse(1,0),/radius/)
})

test('each study trial regenerates its stitched shell, station map and gauge',t=>{
  const out=trial(t)
  const coords=frame({scale:2,offset:[1,2,3]})
  const make=({r})=>{
    const part=model('duct',{frame:coords})
    const rows=[-3,3].map(y=>sample(17,a=>[r*Math.cos(a),y,r*Math.sin(a)],{to:Math.PI*2}))
    const name=part.stitch('liner','#c3abcd',[{name:'shell',rows,start:[0,-3,0],end:[0,3,0]}],
      {weld_mm:0.001,closed:true})
    part.remap([name],[0,1,0],[[0,0],[3,4]],{max_shift_mm:2})
    return part.edits
  }
  const check={...metrics[0],measure:coords.wall('duct_liner',[0,0,0],[1,0,0])}
  const study=explore({...options(out),alternatives:{tube:{controls:{r:[3,1,8,1]},make}},metrics:[check]})
  const result=study.alternatives.tube
  assert.ok(result.valid,JSON.stringify(result.attempts))
  assert.ok(Math.abs(result.values.width-20)<0.05)
  const recipe=JSON.parse(readFileSync(join(out,'tube','recipe.json')))
  assert.deepEqual(recipe.map(edit=>Object.keys(edit)[0]),['stitch','remap','require'])
  assert.deepEqual(recipe[1].remap.stations_mm,[[0,0],[6,8]])
})
