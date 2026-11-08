import {traceLongFrames} from '../../src/renderer/src/lib/telemetry.ts';
import {writeFileSync} from 'node:fs';
const cases:any[]=[];
const scripts=[undefined,[],[{duration:20,invokerType:'event-listener',invoker:'BUTTON.onclick'},{duration:200,invokerType:'user-callback',invoker:'FrameRequestCallback',sourceFunctionName:'pinDuringSettle'}],[{duration:100,invoker:'first'},{duration:100,invoker:'second'}],[{duration:200,invokerType:'native',invoker:'x'.repeat(150),sourceFunctionName:'世界🙂'.repeat(55)}]];
for(const duration of [0,99,99.999,100,100.49,100.5,120,240.4])for(const blockingDuration of [undefined,0,49.5,190.6])for(const list of scripts){
 const entry:any={startTime:1000,duration,...(blockingDuration===undefined?{}:{blockingDuration}),...(list===undefined?{}:{scripts:list})};const route=cases.length%2?'/chat/$sessionId':undefined;let callback:any;let expected:any=null;
 class Observer{static supportedEntryTypes=['long-animation-frame'];constructor(cb:any){callback=cb}observe(){}disconnect(){}}
 const tracer={startSpan(name:any,options:any){expected={name,...options};return{end(end:any){expected.end=end}}}};
 const stop=traceLongFrames(tracer as any,()=>route,Observer as any);callback({getEntries:()=>[entry]});stop();cases.push({entry,...(route?{route}:{}),expected:expected?.attributes??null});
}
writeFileSync(new URL('../crates/backchat-core/tests/fixtures/frame-oracle.json',import.meta.url),JSON.stringify(cases,null,2));console.log(cases.length);
