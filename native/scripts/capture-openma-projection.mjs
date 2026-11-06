import ts from 'typescript';import fs from 'node:fs';import vm from 'node:vm';import{createRequire}from'node:module';const require=createRequire(import.meta.url);
const transpile=file=>ts.transpileModule(fs.readFileSync(new URL(file,import.meta.url),'utf8'),{compilerOptions:{module:ts.ModuleKind.CommonJS,target:ts.ScriptTarget.ES2022}}).outputText;
const canonical=await import('@openma/common/session-events/openma');
const agentui=await import('@openma/common/agent-ui');
const actions=require('../../src/shared/openma-actions.ts');const exports={};vm.runInNewContext(transpile('../../src/renderer/src/lib/openma-task-projection.ts'),{exports,require:p=>p==='@shared/openma-actions'?actions:p==='@openma/common/agent-ui'?agentui:require(p),console});
const records=[];let name='';const project=snapshot=>{const expected=exports.projectOpenmaTask(snapshot);records.push(JSON.parse(JSON.stringify({name,snapshot,expected})));return expected};
const fakeExpectation=new Proxy(()=>fakeExpectation,{get:()=>fakeExpectation,apply:()=>fakeExpectation});const test=(n,f)=>{name=n;f()};test.each=rows=>(n,f)=>rows.forEach(row=>{name=n;f(...(Array.isArray(row)?row:[row]))});
class Store{data=new Map;newDraft(){return'draft'}setExecutionTarget(){}get(){}clearOpenmaTasks(){}applyOpenmaSnapshot(s){this.data.set(s.task.id,project(s))}turnsFor(id){return this.data.get(id)?.turns??[]}}
for(const file of ['openma-task-projection.test.ts','direct-task-projection.test.ts'])vm.runInNewContext(transpile('../../src/renderer/src/lib/'+file),{require:p=>p==='@openma/common/session-events/openma'?canonical:p==='vitest'?{describe:(n,f)=>f(),it:test,test,expect:fakeExpectation}:p==='./openma-task-projection'?{...exports,projectOpenmaTask:project}:p==='./session-store'?{SessionStore:Store}:p==='./reduce-turn'?require('../../src/renderer/src/lib/reduce-turn.ts'):require(p),exports:{},console});
const original=[...records];
for(const row of original){for(let n=0;n<row.snapshot.events.length;n++){name=row.name+' / prefix '+n;project({...row.snapshot,events:row.snapshot.events.slice(0,n)});}}
const direct=original.find(r=>r.snapshot.task.provider==='openai-agents').snapshot;
const e=(id,type,data={},seq)=>({id,type,canonical:{schema:'oma.event.v1',event_id:id,session_id:'s',turn_id:'t',occurred_at:'2026-09-17T00:00:00Z',type,data,...(seq===undefined?{}:{seq})}});
for(const seq of [
 [e('u','user.message',{text:'Question'}),e('1','agent.message_chunk',{message_id:'m',text:'12345678abc'}),e('2','agent.message_chunk',{message_id:'m',text:'45678abcdefghi'}),e('3','agent.message',{message_id:'m',text:'Authoritative final'})],
 [e('a','agent.message_chunk',{message_id:'same',text:'Before'}),e('t','tool.started',{tool_call_id:'tool',tool_name:'Read',raw_input:{path:'x'}}),e('b','agent.message_chunk',{message_id:'same',text:'After'}),e('r','tool.completed',{tool_call_id:'tool',raw_output:'actual output'})],
 [e('t','agent.thinking',{text:'计划'}),e('t2','agent.thinking',{text:'计划完成'}),e('a','agent.message',{text:'Answer'}),e('r','session.running'),{id:'idle',canonical:{event_id:'idle',session_id:'s',type:'session.idle',occurred_at:'2026-09-17T00:00:01Z',data:{stop_reason:'end_turn'}}}],
 [e('a','agent.message',{text:'Late'},9),e('u','user.message',{text:'First'},1),e('c','turn.cancelled',{reason:'user_cancelled'},10),e('a','agent.message',{text:'Duplicate'},11)],
]){for(let n=0;n<=seq.length;n++){name='canonical edge sequence '+records.length;project({...direct,events:seq.slice(0,n)})}}
fs.writeFileSync(new URL('../fixtures/openma-projection.json',import.meta.url),JSON.stringify(records,null,2)+'\n');console.log('Captured',records.length,'original cloud/direct task projections');
