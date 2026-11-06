import fs from 'node:fs';
import * as api from '../../src/shared/openma-event.ts';
const path=new URL('../fixtures/product-events-oracle.json',import.meta.url);
const rows=JSON.parse(fs.readFileSync(path,'utf8'));const base=rows.slice();
for(const row of base){if(!row.args[1])continue;for(const changes of [{harness:'codex-acp',adapter:'codex'},{harness:'cursor-acp',adapter:'cursor'},{harness:'pi-acp',adapter:'pi'},{occurredAt:'2030-01-01T00:00:00.000Z'}]){const args=[row.args[0],{...row.args[1],...changes}];const result=(api as any)[row.name](...args);rows.push({name:row.name,args,result:result??null});}}
const context={sessionId:'中文🦀',turnId:'turn-1',occurredAt:'2026-11-06T00:00:00.000Z',adapter:'codex'};
function add(name:string,a:any,b:any=context){const args=[a,b];rows.push({name,args,result:(api as any)[name](...args)??null});}
for(const status of ['running','complete','error','cancelled','unknown','unrecognized',undefined])for(const extra of [{},{toolCallId:'tool-1',task:'中文 task',errorMessage:'failed',reason:'original'},{usage:{inputTokens:10,outputTokens:12,cachedReadTokens:0,cachedWriteTokens:3,totalTokens:25}},{progress:{kind:'subagent_progress',elapsedTimeSeconds:4}}])add('nativeAgentUpdateToOpenMAEvent',{provider:'codex',childId:'child-1',status,...extra});
for(const kind of ['text','thought','content','tool','usage','unknown'])for(const extra of [{},{text:'你好🦀',messageId:'msg',content:[{type:'text',text:'hello'}],toolCallId:'tool',toolName:'Read',payload:{a:1},usage:{inputTokens:1,outputTokens:2,totalTokens:3}}])add('nativeAgentTranscriptToOpenMAEvent',{provider:'claude',parentToolUseId:'parent',kind,...extra},{...context,childId:'child'});
add('nativeAgentReidentifiedToOpenMAEvent',{provider:'codex',previousChildId:'old',childId:'new',toolCallId:'parent'});
for(const status of ['running','completed','failed','killed'])for(const phase of ['lifecycle','progress','classification'])add('runtimeWorkItemUpdateToOpenMAEvents',{id:'job',previousId:'before',kind:'bash',phase,status,title:'build',command:'cargo check',canStop:false,progress:{a:1},result:null,error:'e',reason:'r'});
add('runtimePlanUpdateToOpenMAEvent',{planId:'plan',updateMode:'merge',entries:[{id:'1',content:'test',status:'pending'}]});
for(const extra of [{},{monitorId:'monitor'}])add('runtimeMonitorEventToOpenMAEvent',{description:'watch',text:'updated',...extra});
const options={occurredAt:context.occurredAt,harness:'codex-acp',adapter:'acp'};
for(const phase of ['started','output','completed','failed','killed','terminated'])for(const extra of [{},{command:'echo',args:['a','b'],cwd:'/tmp',output:'ok',exit_code:3,signal:'SIGINT',error:'oops',reason:'killed'}])add('toOpenMAEvent',{type:'session.background_process',session_id:'s',process_id:'p',seq:2,phase,...extra},options);
for(const status of ['running','complete','error','cancelled','unknown'])add('toOpenMAEvent',{type:'session.native_subagent',session_id:'s',turn_id:'t',child_id:'child',tool_call_id:'parent',provider:'codex',status,task:'hi',result:{a:1},error_message:'oops'},options);
fs.writeFileSync(path,JSON.stringify(rows,null,2)+'\n');console.log(rows.length);
