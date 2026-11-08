import {createStreamTextPacer} from '@openma/common/agent-ui/react';
import {writeFileSync} from 'node:fs';
const units=s=>Array.from({length:s.length},(_,i)=>s.charCodeAt(i));
function run(name,actions,costs=[0]){let clock=0,nextId=1,writes=[],events=[],tasks=new Map(),writeIndex=0;
 const pacer=createStreamTextPacer({now:()=>clock,write:text=>{writes.push({at:clock,units:units(text)});clock+=costs[writeIndex++%costs.length]},schedule:(callback,delay)=>{let id=nextId++;tasks.set(id,{callback,deadline:clock+delay});events.push({kind:'schedule',id,at:clock,delay,deadline:clock+delay});return id},cancel:id=>{tasks.delete(id);events.push({kind:'cancel',id,at:clock})},onDrain:()=>events.push({kind:'drain',at:clock})});
 function advance(to){let guard=0;for(;;){const item=[...tasks].sort((a,b)=>a[1].deadline-b[1].deadline||a[0]-b[0])[0];if(!item||item[1].deadline>to)break;if(++guard>10000)throw Error('timer loop');tasks.delete(item[0]);clock=Math.max(clock,item[1].deadline);item[1].callback();}clock=Math.max(clock,to)}
 for(const action of actions){if(action.op==='advance')advance(action.to);else if(action.op==='stall')clock+=action.ms;else if(action.op==='enqueue')pacer.enqueue(action.units?String.fromCharCode(...action.units):action.text);else if(action.op==='flush')pacer.flush();else if(action.op==='dispose')pacer.dispose();else if(action.op==='drain'){let guard=0;while(tasks.size){if(++guard>10000)throw Error('drain loop');advance(Math.min(...[...tasks.values()].map(t=>t.deadline)));}}else throw Error(action.op)}
 return {name,actions,costs,writes,events,clock,pendingTimers:[...tasks].map(([id,t])=>({id,deadline:t.deadline}))};
}
const scenarios=[];const add=(...args)=>scenarios.push(run(...args));
add('small immediate Unicode',[{op:'enqueue',text:'Hello 中文 🦀'},{op:'drain'}]);
add('large burst',[{op:'enqueue',text:'abcdef0123456789'.repeat(256)},{op:'drain'}]);
add('second burst while acceleration ramps',[{op:'enqueue',text:'first '.repeat(100)},{op:'advance',to:8},{op:'enqueue',text:'second '.repeat(300)},{op:'advance',to:53},{op:'enqueue',text:'third '.repeat(500)},{op:'drain'}]);
add('source pauses and exact reset boundary',[{op:'enqueue',text:'a'},{op:'advance',to:1},{op:'enqueue',text:'b'},{op:'advance',to:17},{op:'enqueue',text:'c'},{op:'advance',to:117},{op:'enqueue',text:'d'.repeat(100)},{op:'drain'},{op:'advance',to:1000},{op:'enqueue',text:'after pause '.repeat(80)},{op:'drain'}]);
add('expensive parser coalesces to 32ms',[{op:'enqueue',text:'slow parse '.repeat(400)},{op:'advance',to:600},{op:'enqueue',text:'burst '.repeat(300)},{op:'drain'}],[40,80,12,100]);
add('slow frame keeps elapsed integration',[{op:'enqueue',text:'abcdef'.repeat(1200)},{op:'stall',ms:450},{op:'advance',to:500},{op:'drain'}],[1,2,0]);
add('flush cancels timer and drains exactly once',[{op:'enqueue',text:'abcdef'.repeat(100)},{op:'advance',to:3},{op:'flush'},{op:'flush'},{op:'advance',to:1000}],[12]);
add('dispose cancels and ignores future writes',[{op:'enqueue',text:'discard '.repeat(100)},{op:'advance',to:4},{op:'dispose'},{op:'enqueue',text:'ignored'},{op:'flush'},{op:'advance',to:999}]);
add('surrogate exactly at initial 16-unit slice',[{op:'enqueue',text:'a'.repeat(15)+'🦀'+'中文🙂'.repeat(60)},{op:'drain'}]);
add('UTF16 arbitrary chunks preserve original behavior',[{op:'enqueue',units:[0xd83e]},{op:'enqueue',units:[0xdd80]},{op:'advance',to:17},{op:'enqueue',units:[...units('a'.repeat(15)),0xd83d,0xde42,65]},{op:'drain'}]);
add('short bursts share scheduled frame',[{op:'enqueue',text:'a'},{op:'enqueue',text:'b'},{op:'advance',to:4},{op:'enqueue',text:'c'},{op:'advance',to:15},{op:'enqueue',text:'d'},{op:'advance',to:16},{op:'enqueue',text:'e'},{op:'drain'}]);
add('fractional render costs and clocks',[{op:'advance',to:.5},{op:'enqueue',text:'fraction '.repeat(500)},{op:'advance',to:30.75},{op:'enqueue',text:'😀'.repeat(100)},{op:'drain'}],[1.25,34.75,.125,0]);
add('long main-thread gap',[{op:'enqueue',text:'gap '.repeat(10000)},{op:'stall',ms:3000},{op:'advance',to:3010},{op:'drain'}]);
let seed=424242;const rand=()=>{seed=(Math.imul(seed,1664525)+1013904223)>>>0;return seed};
for(let n=0;n<20;n++){let actions=[],time=0;for(let i=0;i<15;i++){time+=rand()%90;actions.push({op:'advance',to:time},{op:'enqueue',text:['hello','中文','🦀','`code`\n'][rand()%4].repeat(1+rand()%90)});if(rand()%7===0)actions.push({op:'stall',ms:rand()%150});if(rand()%13===0)actions.push({op:'flush'});}actions.push({op:'drain'});add('deterministic mixed schedule '+n,actions,[rand()%40,rand()%90,rand()%6]);}
writeFileSync(new URL('../fixtures/stream-pacer-oracle.json',import.meta.url),JSON.stringify({source:'Original patched @openma/common 0.11.1 createStreamTextPacer directly imported',scenarios},null,2)+'\n');console.log(`Captured ${scenarios.length} schedules, ${scenarios.reduce((n,s)=>n+s.writes.length,0)} actual parser writes`);
