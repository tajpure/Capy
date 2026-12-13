import {readFileSync, writeFileSync} from 'node:fs'
import assert from 'node:assert/strict'
import {execFileSync} from 'node:child_process'
const dir = process.argv[2]
const {sample, request, response} = JSON.parse(readFileSync(dir + '/reply.json'))
assert(sample && !response.result.isError)
const text = response.result.content[0].text
assert(!/Dinner|Messages|Codex/.test(text))
const goal = text.match(/^Free shipping.*$/m)[0]
const [,file,expr] = text.match(/Found in (shipping\.js): (total > 50)/)
const failure = text.match(/excerpt: (shipping\.js +FAIL .*?$)/m)[1]
assert.equal(request.params.arguments.source_app, 'Claude')
// Never execute captured text. These are two fixed local example implementations.
const run = code => {
    writeFileSync(dir+'/shipping.js',code)
    return JSON.parse(execFileSync(process.execPath,['-e',
       'const fee=require("./shipping.js"); console.log(JSON.stringify([49,50,51].map(fee)))'], {cwd:dir}))
}
const before=run('module.exports = total => total > 50 ? 0 : 5')
const after=run('module.exports = total => total >= 50 ? 0 : 5')
assert.deepEqual(before,[5,5,0])
assert.deepEqual(after,[5,0,0])
const tests=after.map((fee,i)=>'$'+(i+49)+'  →  $'+fee)
writeFileSync(dir+'/evidence.json',JSON.stringify({goal,file,expr,failure,tool:request.params.name,tests}))
// Original soft electric-piano score, 12 bars at 96 bpm.
const rate=48000, samples=new Float32Array(30*rate)
function tone(t,n,vol,len,decay) {
    const hz=440*2**((n-69)/12), start=Math.round(t*rate)
    for(let i=0;i<len*rate && start+i<samples.length;i++){
        const u=i/rate, x=2*Math.PI*hz*u
        const env=Math.min(1,u*140,(len-u)*12)*Math.exp(-u*decay)
        samples[start+i]+=vol*env*(Math.sin(x+.52*Math.sin(2*x)*Math.exp(-u*7))+.12*Math.sin(3*x))
    }
}
const chords=[[41,57,60,64,67],[43,55,59,62,69],[40,55,59,62,67],[45,57,60,64,71]]
for(let k=0;k<12;k++){
    const c=k===11?[36,55,60,64,72]:chords[k%4], t=k*2.5
    tone(t,c[0]+12,.085,2.45,1.55)
    for(let j=1;j<5;j++) tone(t+j*.037,c[j],.044,2.35,1.25)
    if(k!==11) [3,4,2].forEach((a,i)=>tone(t+[.625,1.5625,1.875][i],c[a]+12,.056,.99,4))
}
for (const t of [3.35,7.1,9.65,11.15,13.1,15.0,18.85,20.55,22.8,25.5]){
    tone(t,81,.046,.35,13)
    tone(t+.065,88,.028,.29,14)
}
writeFileSync(dir+'/score.raw',Buffer.from(samples.buffer))
