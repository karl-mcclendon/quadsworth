import {spawnSync} from 'node:child_process'
import {createHash, randomInt} from 'node:crypto'
import {mkdirSync, mkdtempSync, readFileSync, renameSync, rmSync, writeFileSync} from 'node:fs'
import {join} from 'node:path'
import {fileURLToPath} from 'node:url'

const executable = fileURLToPath(new URL('../target/release/quadsworth', import.meta.url))
const requireThat = (ok, message) => { if (!ok) throw Error(message) }
const digest = data => createHash('sha256').update(data).digest('hex')
const encode = value => JSON.stringify(value, (_, v) => {
  requireThat(typeof v !== 'number' || Number.isFinite(v), 'non-finite number')
  return v
})
const read = path => JSON.parse(readFileSync(path, 'utf8'))
const save = (path, value) => writeFileSync(path, encode(value)+'\n', {flag:'wx'})
const clamp = (x,l,h) => Math.max(l,Math.min(h,x))
const safe = id => typeof id === 'string' && /^[a-zA-Z][a-zA-Z0-9_.-]{0,95}$/.test(id)
const entries = Object.entries
const keyed = (list, fn) => Object.fromEntries(list.map((v,i)=>[v,fn(v,i)]))

function qw(...args) {
  const r = spawnSync(executable,args,{encoding:'utf8',maxBuffer:64*1024*1024})
  if (r.error) throw r.error
  if (r.status !== 0 && !(args[0]==='verify' && r.status===2))
    throw Error(args[0]+': '+(r.stderr || r.stdout || r.signal).trim().slice(0,1800))
  return JSON.parse(r.stdout)
}

function checkMetric(m) {
  requireThat(safe(m.id) && m.unit && m.measure && ['require','observe','monitor'].includes(m.kind),
    'expected a named measure, unit and evidence kind')
  if (m.kind==='observe') requireThat(m.source && Number.isFinite(m.target), 'observation needs a source and target')
  if (m.kind==='monitor') requireThat(m.target==null && m.min==null && m.max==null,'monitors have no target')
  if (m.target!=null) requireThat(Number.isFinite(m.target) && m.min==null && m.max==null && m.tolerance>0,
    'target needs positive tolerance and no limits')
  const lo=m.target!=null ? m.target-m.tolerance : m.min
  const hi=m.target!=null ? m.target+m.tolerance : m.max
  if (m.kind==='require') requireThat(lo!=null || hi!=null, 'require a target or bounds')
  requireThat([lo,hi].every(v=>v==null || Number.isFinite(v)) && (lo==null || hi==null || lo<=hi),'invalid limits')
  const goal={name:m.id,measure:m.measure,hard:m.kind==='require'}
  if (lo!=null) goal.min=lo
  if (hi!=null) goal.max=hi
  if (m.kind==='monitor') goal.min=-Number.MAX_VALUE
  const scale=m.tolerance ?? (lo!=null && hi>lo ? (hi-lo)/2 : 1)
  requireThat(Number.isFinite(scale) && scale>0,'invalid measurement tolerance')
  return {...m,goal,scale}
}

function build(path,recipe,base) {
  save(path+'.json',recipe)
  const file=path+'.qw'
  if (!base) return qw('compose',file,path+'.json','--grouped')
  qw('fork',base.file,file,'--if-revision',base.revision)
  const revision=qw('inspect',file).revision
  const apply=['apply',file,path+'.json','--if-revision',revision]
  const preview=qw(...apply,'--dry-run')
  requireThat(!preview.unmet?.length,'unmet preview')
  const built=qw(...apply)
  requireThat(preview.candidate_revision===built.revision,'preview mismatch')
  return built
}

function measure(path,recipe,base,metrics,closed) {
  const built=build(path,recipe,base)
  const checks=metrics.map(m=>m.goal)
  const suite=path+'-suite.json'
  save(suite,{closed,checks})
  const verify=qw('verify',path+'.qw','--suite',suite,'--if-revision',built.revision)
  const {goals}=verify.results
  const byId=new Map(goals?.checks?.map(c=>[c.name,c]))
  if (goals?.unmeasured && checks.length>1) {
    verify.individual=[]
    for (const [i,check] of checks.entries()) {
      const single=path+'-'+i+'.json'
      save(single,{closed,checks:[check]})
      const item=qw('verify',path+'.qw','--suite',single,'--if-revision',built.revision).results.goals
      verify.individual.push({id:check.name,report:item})
      for (const c of item.checks??[]) byId.set(c.name,c)
    }
  }
  const values={}, missing=[], failures=verify.failures.filter(k=>k!=='goals')
  const residuals={}
  if (built.unmet?.length) failures.push('unmet')
  if (goals?.reason) failures.push(goals.reason)
  for (const c of byId.values()) if (!c.passed && !checks.some(g=>g.name===c.name)) failures.push(c.name)
  for (const {id,goal,kind,target,scale} of metrics) {
    const v=byId.get(id)?.value
    values[id]=v??null
    if (!Number.isFinite(v)) { missing.push(id); continue }
    if (kind==='monitor') continue
    const error=v-clamp(v,goal.min??-Infinity,goal.max??Infinity)
    if (kind==='require' && error!==0) failures.push(id)
    residuals[id]=(target!=null && (kind==='observe' || error!==0) ? v-target : error)/scale
  }
  const row={revision:built.revision,values,missing,failures,unmet:built.unmet??[],residuals}
  row.valid=!row.failures.length && !row.missing.length
  row.loss=metrics.reduce((s,m)=>s+(m.kind==='monitor'?0:(row.residuals[m.id]??0)**2),0)
  return {row,verify}
}

function step(rows,n) {
  const a=Array.from({length:n},(_,i)=>Array.from({length:n+1},(_,j)=>
    rows.reduce((s,{slope,r})=>s+slope[i]*(j===n?-r:slope[j]),i===j?1e-5:0)))
  for (let i=0;i<n;i++) {
    const k=a.reduce((p,r,j)=>j>=i && Math.abs(r[i])>Math.abs(a[p][i])?j:p,i)
    ;[a[i],a[k]]=[a[k],a[i]]
    const d=a[i][i]
    a[i]=a[i].map(v=>v/d)
    for (let j=0;j<n;j++) if (j!==i) a[j]=a[j].map((v,k)=>v-a[j][i]*a[i][k])
  }
  return a.map(r=>r[n])
}

function optimize(branch,metrics,rounds,evaluate) {
  const controls=branch.controls??{}
  const names=Object.keys(controls)
  for (const [id,r] of entries(controls)) {
    requireThat(safe(id) && Array.isArray(r) && r.length===4 && r.every(Number.isFinite)
      && r[1]<=r[0] && r[0]<=r[2] && r[1]<r[2] && r[3]>0,'invalid control '+id)
  }
  const attempts=[], probes=[]
  let best
  const merit=r=>[Number(!r.valid),r.missing.length,r.loss,r.failures.length]
  const better=(a,b)=>{
    const i=a.findIndex((v,i)=>v!==b[i])
    return i>=0 && a[i]<b[i]
  }
  requireThat(names.every(k=>!Object.hasOwn(branch.fixed??{},k)),'fixed name collision')
  const seen=new Map()
  function test(p) {
    const key=encode(p)
    if (seen.has(key)) return seen.get(key)
    const row={trial:attempts.length,controls:p}
    attempts.push(row)
    try {
      const input=Object.freeze({...branch.fixed,...p})
      const derived=branch.derive?.(input)??{}
      requireThat(Object.keys(derived).every(k=>!Object.hasOwn(input,k)),'derived name collision')
      row.derived=derived
      const recipe=branch.make(Object.freeze({...input,...derived}))
      requireThat(Array.isArray(recipe) && recipe.length,'empty recipe')
      const result=evaluate(recipe)
      Object.assign(row,result.row)
      if (!best || better(merit(row),merit(best.row))) best={row,recipe:structuredClone(recipe),verify:result.verify}
    } catch (e) { row.valid=false; row.error=e.message }
    seen.set(key,row)
    return row
  }
  let center=test(keyed(names,k=>controls[k][0]))
  for (let round=0;round<rounds && names.length;round++) {
    const columns=[]
    for (const id of names) {
      const [,lo,hi,h]=controls[id], x=center.controls[id]
      const dir=hi-x>=h || hi-x>=x-lo ? 1 : -1
      let chosen
      const scales=dir>0 ? (hi-x)/h : (x-lo)/h
      const factors=scales>=2 ? [1,2] : [scales/2,scales]
      for (const factor of [...factors,-1]) {
        if (factor<0 && chosen?.visible.length) break
        const y=clamp(x+dir*h*factor,lo,hi)
        if (y===x) continue
        const trial=test({...center.controls,[id]:y})
        if (trial===chosen?.trial) continue
        const slope={}, effect={}
        for (const m of metrics) {
          const v=trial.values?.[m.id], base=center.values?.[m.id]
          if (!Number.isFinite(v) || !Number.isFinite(base)) continue
          effect[m.id]=v-base
          slope[m.id]=(v-base)/(y-x)*h/m.scale
        }
        const visible=metrics.filter(m=>Math.abs(slope[m.id]??0)>1e-6).map(m=>m.id)
        const resolved=metrics.filter(m=>Math.abs(effect[m.id]??0)>=m.scale).map(m=>m.id)
        probes.push({from:center.trial,to:trial.trial,id,delta:y-x,effect,visible,resolved})
        if (!chosen || visible.length>chosen.visible.length) chosen={trial,slope,visible}
        if (round>0 && visible.length) break
      }
      columns.push(chosen?.slope??{})
    }
    if (!best || (best.row.loss<1e-10 && best.row.valid)) break
    const equations=metrics.filter(m=>m.kind!=='monitor' && center.residuals?.[m.id]!=null)
      .map(m=>({r:center.residuals[m.id],slope:columns.map(c=>c[m.id]??0)}))
    const shift=step(equations,names.length)
    for (const gain of [1,0.5,0.25]) {
      test(keyed(names,(id,i)=>{
        const [,lo,hi,h]=controls[id]
        return clamp(center.controls[id]+gain*h*clamp(shift[i],-6,6),lo,hi)
      }))
      if (best.row!==center) break
    }
    if (best.row===center) break
    center=best.row
  }
  return {attempts,probes,best}
}

export function explore({out,source,input,base,alternatives,metrics,rounds=2,closed=true}) {
  requireThat(Number.isInteger(rounds) && rounds>=1 && rounds<=20, 'rounds must be 1–20')
  requireThat(input && source && metrics?.length && Object.keys(alternatives).length,'missing study inputs')
  const src=readFileSync(source instanceof URL ? source : String(source).startsWith('file:') ? fileURLToPath(source) : source)
  const goals=metrics.map(checkMetric)
  requireThat(new Set(goals.map(m=>m.id)).size===goals.length,'duplicate measurement')
  if (base) {
    requireThat(base.revision && base.file,'base revision required')
    qw('inspect',base.file,'--if-revision',base.revision)
  }
  mkdirSync(out)
  writeFileSync(join(out,'source.mjs'),src,{flag:'wx'})
  const study={input,base,source:digest(src),metrics,closed,rounds,alternatives:{}}
  const temp=mkdtempSync(join(out,'.trials-'))
  let n=0
  try {
    for (const [id,branch] of entries(alternatives)) {
      requireThat(safe(id),'invalid alternative id')
      const folder=join(out,id)
      mkdirSync(folder)
      const {best,attempts,probes}=optimize(branch,goals,rounds,recipe=>{
        const path=mkdtempSync(join(temp,'case-'))
        try { return measure(join(path,String(n++)),recipe,base,goals,closed) }
        finally {rmSync(path,{recursive:true,force:true})}
      })
      const unobserved=Object.keys(branch.controls??{}).filter(k=>
        !probes.some(p=>p.id===k && p.resolved.some(id=>goals.find(m=>m.id===id).kind!=='monitor')))
      const result={fixed:branch.fixed,controls:branch.controls,attempts,probes,unobserved,valid:false}
      study.alternatives[id]=result
      if (!best) continue
      result.selected=best.row.trial
      result.values=best.row.values
      save(join(folder,'evidence.json'),best.verify)
      const recipe=best.recipe.slice()
      if (best.row.valid) for (const m of goals) if (m.kind==='require') recipe.push({require:m.goal})
      const path=join(folder,'recipe')
      const built=build(path,recipe,base)
      const suite=join(folder,'verify.json')
      save(suite,{closed,checks:goals.filter(m=>!best.row.valid || m.kind!=='require').map(m=>m.goal)})
      const audit=qw('verify',path+'.qw','--suite',suite,'--if-revision',built.revision)
      save(join(folder,'audit.json'),audit)
      const final=new Map(audit.results.goals?.checks?.map(c=>[c.name,c.value]))
      result.revision=built.revision
      result.recipe=digest(readFileSync(path+'.json'))
      result.valid=best.row.valid && !built.unmet?.length && audit.results.topology.passed
        && audit.results.self_intersections.passed && audit.results.goals?.hard_failed===0
        && goals.every(m=>final.get(m.id)===best.row.values[m.id])
    }
    if (base) qw('inspect',base.file,'--if-revision',base.revision)
    save(join(out,'study.json'),study)
    return study
  } finally {rmSync(temp,{recursive:true,force:true})}
}

export function comparePair({out,pair,views,scope,labels=['A','B']}) {
  const study=read(join(out,'study.json'))
  requireThat(pair.length===2 && new Set(pair).size===2 && scope && views.length,'expected pair, scope, views')
  requireThat(labels.length===2 && labels.every(l=>safe(l) && !['tie','reject'].includes(l))
    && new Set(labels).size===2,'invalid labels')
  requireThat(views.every(v=>safe(v.name)) && new Set(views.map(v=>v.name)).size===views.length,
    'expected unique view IDs')
  const ids=randomInt(2)?pair.slice().reverse():pair.slice()
  const choices=keyed(labels,(_,i)=>ids[i])
  requireThat(ids.every(id=>study.alternatives[id]?.valid),'pair requires verified alternatives')
  const dir=mkdtempSync(join(out,'.review-'))
  try {
    const {hashes,settings}=renderPair(out,study,choices,views,dir)
    requireThat(views.some(v=>hashes[labels[0]+'-'+v.name]!==hashes[labels[1]+'-'+v.name]),'identical previews')
    renameSync(dir,join(out,'review'))
    save(join(out,'pair.json'),{scope,views,settings,choices,hashes,revisions:keyed(ids,id=>study.alternatives[id].revision)})
    return join(out,'review')
  } finally {rmSync(dir,{recursive:true,force:true})}
}

function renderPair(out,study,choices,views,dir) {
  const hashes={},settings={}
  for (const [label,id] of entries(choices)) {
    const file=join(out,id,'recipe.qw')
    const revision=study.alternatives[id].revision
    qw('inspect',file,'--if-revision',revision)
    for (const {name,view,size=480,center,span,lighting,channel='beauty'} of views) {
      const image=join(dir,label+'-'+name+'.png')
      const args=['render',file,image,'--view',view,'--size',String(size),'--channel',channel,'--no-daemon']
      if (lighting) args.push('--lighting',lighting)
      if (center) args.push('--center='+center.join(','))
      if (span) args.push('--span',String(span))
      const rendered=qw(...args)
      requireThat(rendered.revision===revision,'render revision mismatch')
      const {cameras,lighting_revision,size:width,shadow_size,shadow_mode}=rendered.pbr
      const actual={cameras,lighting_revision,width,shadow_size,shadow_mode}
      if (Object.hasOwn(settings,name)) requireThat(encode(settings[name])===encode(actual),
        'unequal camera or lighting for '+name+' — specify a common center and span')
      settings[name]=actual
      hashes[label+'-'+name]=digest(readFileSync(image))
    }
  }
  return {hashes,settings}
}

export function decide(out,choice,note='') {
  const record=read(join(out,'pair.json'))
  const selected=Object.hasOwn(record.choices,choice)?record.choices[choice]:null
  requireThat(selected || ['tie','reject'].includes(choice),'invalid choice')
  for (const [id,rev] of entries(record.revisions)) qw('inspect',join(out,id,'recipe.qw'),'--if-revision',rev)
  for (const [file,hash] of entries(record.hashes))
    requireThat(digest(readFileSync(join(out,'review',file+'.png')))===hash,'changed review')
  save(join(out,'decision.json'),{...record,choice,note,selected})
  return selected
}
