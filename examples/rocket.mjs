import {model} from '../tools/recipe.mjs'
import {fileURLToPath} from 'node:url'

const {loft,tube,oval,save} = model('ship')
const ivory='#f9e5be', coral='#c14a35', teal='#19545d', brass='#eaa24e', ink='#122c3b'
const hull = (name,color,rings) => loft(name,color,rings.map(([y,r])=>[y,0,0,r,r]))
hull('body',ivory,[[54,1],[48,7],[35,15],[20,19],[6,20],[-5,19],[-22,14],[-36,9]])
hull('nose',coral,[[55,.4],[53,2.7],[48,7.5],[39,13.5],[38,14]])
hull('trim',brass,[[38.3,14],[37.5,14.5],[36.6,14.8]])
hull('belt',teal,[[-5,19.2],[-7,18.9],[-10,18.2]])
hull('trim',brass,[[-10,18.23],[-11,18]])
hull('engine',ink,[[-32,10.8],[-34,11],[-38,9],[-45,12]])
hull('exhaust',brass,[[-43,11.7],[-45,12.6],[-46,12.6]])
for(const a of [-Math.PI/6,Math.PI/2,7*Math.PI/6]) {
  loft('fin',coral,[[1,18,0,.7,.5],[-5,20,0,3,2],[-20,23,0,8,3],
    [-29,24,0,10,3],[-38,30,0,5,2],[-48,34,0,2,1.5]],{
    warp:([x,y,z])=>[x*Math.cos(a)-z*Math.sin(a),y,x*Math.sin(a)+z*Math.cos(a)]})
}
const circle = (r,n) => Array.from({length:n},(_,i)=>{
  const a=i*2*Math.PI/n
  return [r*Math.cos(a),14+r*Math.sin(a)]
})
oval('port',teal,[0,14,18],[10,10,3.5])
oval('glass','#247e93',[0,14,20],[7.3,7.3,3.4])
tube('rim',brass,circle(8,32).map(([x,y])=>[x,y,20]),1.4,{closed:true})
for(const [x,y] of circle(8,10)) oval('rivet',ivory,[x,y,21.3],[.45,.45,.35])
tube('glint',ivory,[[-5,16,22.35],[-4,17.5,22.42],[-2,18.6,22.55]],.48)
save(fileURLToPath(new URL('rocket.json',import.meta.url)))
