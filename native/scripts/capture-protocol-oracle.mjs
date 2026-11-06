// Regenerate expectations from the original installed @openma/common 0.11.1.
// Run from repository root after pnpm install. This is test tooling, not runtime.
import {writeFile} from 'node:fs/promises';
import * as managed from '../../node_modules/@openma/common/dist/protocol/managed/index.js';
import * as openai from '../../node_modules/@openma/common/dist/protocol/openai-agents/index.js';
import * as cursor from '../../node_modules/@openma/common/dist/protocol/cursor-cloud/index.js';
import {createOpenMAEvent} from '../../node_modules/@openma/common/dist/session-events/openma.js';
const context={sessionId:'s-one',turnId:'t-one',ingestedAt:'2026-11-06T02:00:00.000Z',seq:7,eventId:'pending-one',now:'2026-11-06T02:00:00.000Z'};
const rows=[];
function add(decoder,wire,ctx=context,label=''){const runtime={...ctx,now:()=>ctx.now};const fn={managed:managed.decodeManagedStreamEvent,managed_session:managed.decodeManagedSessionEvent,openai_item:openai.decodeOpenAIAgentsItem,openai_turn:openai.decodeOpenAIAgentsTurn,openai_stream:openai.decodeOpenAIAgentsStreamEvent,openai_pending:openai.decodeOpenAIAgentsPendingActions,cursor:cursor.decodeCursorCloudRunStreamEvent,create:createOpenMAEvent}[decoder];rows.push(JSON.parse(JSON.stringify({name:label||`${decoder}:${wire.type??wire.event??rows.length}`,decoder,wire,context:ctx,expected:fn(wire,runtime)})));}
const managedTypes=['agent.custom_tool_use','agent.mcp_tool_result','agent.mcp_tool_use','agent.message','agent.thinking','agent.thread_context_compacted','agent.thread_message_received','agent.thread_message_sent','agent.tool_result','agent.tool_use','session.deleted','session.error','session.status_idle','session.status_rescheduled','session.status_running','session.status_terminated','session.thread_created','session.thread_status_idle','session.thread_status_rescheduled','session.thread_status_running','session.thread_status_terminated','session.updated','session.usage','span.model_request_end','span.model_request_start','span.outcome_evaluation_end','span.outcome_evaluation_ongoing','span.outcome_evaluation_start','system.message','user.custom_tool_result','user.define_outcome','user.interrupt','user.message','user.tool_confirmation','user.tool_result','future.unknown'];
for(const type of managedTypes){
 const rich={id:'managed-id',type,processed_at:'2026-11-05T23:14:00.123Z',session_thread_id:'thread-1',name:'tool-name',input:{file:'a.txt'},mcp_server_name:'server',evaluated_permission:'ask',content:[{type:'text',text:'first'},{type:'image',data:'xyz'},{type:'text',text:'second'}],is_error:true,tool_use_id:'tool-1',mcp_tool_use_id:'mcp-1',custom_tool_use_id:'custom-1',stop_reason:'end_turn',error:{message:'failure',type:'rate_limit',retry_status:'retry'},usage:{input_tokens:3},budget:null,title:null,metadata:{tag:'test'},agent:'agent-1',result:'allow',deny_message:'because',outcome_id:'outcome-1',description:'finish task',rubric:{pass:true},max_iterations:3,iteration:2,outcome_evaluation_start_id:'span-1',explanation:'complete'};
 add('managed',rich);add('managed_session',{id:'sparse-id',type,...(type==='session.error'?{error:{}}:{})},{sessionId:'s',now:context.now},`${type}:sparse`);
}
add('managed',{type:'user.message',content:'missing id'},context,'malformed-no-id');
add('managed',{id:'',type:'agent.message',processed_at:null},context,'malformed-empty-id');
add('managed',{id:'valid',type:'user.message',content:'simple'},context,'missing-timestamp');
add('managed',{id:'valid',type:'agent.message',content:[null,3,{text:9},{text:''},{text:'safe'}]},context,'heterogeneous-content');
add('managed',{type:'event_start',event:{id:'preview',type:'agent.message',content:[]}});
add('managed',{type:'event_delta',event_id:'message',delta:{type:'text_delta',index:0,content:{type:'text',text:'你好'}}});
add('managed',{type:'event_delta',event_id:'message',delta:{content:{}}},{sessionId:'s',now:context.now},'sparse-delta');
for(const item of [
{id:'m',type:'message',status:'completed',role:'user',content:'hello'},
{id:'m',type:'message',status:'in_progress',role:'assistant',content:[{text:'a'},{text:null},{text:3},{type:'image'},{text:'b'}]},
{type:'message',role:'assistant',content:[],turn_id:'turn-fallback'},
{id:'r',type:'reasoning',summary:[{text:'reason'},{text:'ing'}]},
{id:'out',type:'function_call_output',call_id:'call',status:'completed',output:null,error:null},
{id:'out',type:'function_call_output',call_id:'call',status:'failed',output:'bad',error:{code:1}},
{id:'future',type:'unknown_item',other:{keep:true}},
...['in_progress','completed','failed','queued'].flatMap(status=>['function_call','command_execution','web_search_call'].map(type=>({id:'tool',type,status,call_id:null,name:null,arguments:null,command:'pwd',output:['done'],error:null}))),
{id:'tool',type:'function_call',status:'completed',name:'named',call_id:'named-call',arguments:'{}'},
{id:'nostatus',type:'function_call',name:'vendor'},
])add('openai_item',item);
for(const status of ['completed','failed','cancelled','queued','in_progress','waiting','future'])add('openai_turn',{id:'turn',status,created_at:1700000000.123,completed_at:status==='completed'?1700000001.001:null,error:{message:'explain'}});
add('openai_turn',{id:'turn',status:'completed',created_at:0,error:null});
for(const type of ['agent.session.turn.item.added','agent.session.turn.item.done'])add('openai_stream',{type,item:{id:'m',type:'message',status:'completed',role:'assistant',turn_id:'t',content:'text'}});
add('openai_stream',{type:'agent.session.turn.output_text.delta',event_id:'delta',item_id:'i',turn_id:'t',delta:'chunk'});
add('openai_stream',{type:'agent.session.turn.output_text.delta',event_id:'delta',item_id:'i',turn_id:null,delta:''});
add('openai_stream',{type:'agent.session.turn.completed',event_id:'end',turn:{id:'t',status:'completed',created_at:0}});
for(const status of ['idle','failed','running'])add('openai_stream',{type:'agent.session.updated',event_id:'session',session:{status,error:null,required_actions:[{type:'function_call',call_id:'call',name:'Fn',arguments:'{}',turn_id:'turn'},{type:'new_action',value:1}]}});
add('openai_stream',{type:'unknown',event_id:'opaque',turn_id:null,data:{keep:'yes'}});
add('openai_pending',{required_actions:null});add('openai_pending',{required_actions:[{type:'function_call'},{type:'other',x:1}]});
for(const status of ['CREATING','RUNNING','FINISHED','ERROR','CANCELLED','UNKNOWN',null]){add('cursor',{event:'status',data:{status,runId:'run'}});add('cursor',{event:'status',id:'opaque/37',data:{status,runId:'run'}})}
for(const event of ['assistant','thinking'])for(const data of [{text:'你好'},{text:''},{text:null},null,[],{}])add('cursor',{event,id:'stream-id',data});
for(const status of ['running','completed','failed','error',null])add('cursor',{event:'tool_call',data:{callId:'tool',name:'read',status,args:null,result:{success:{content:'ok'}},truncated:false}});
add('cursor',{event:'tool_call',id:'123',data:{callId:'tool',name:'read',status:'completed',result:null}});
add('cursor',{event:'tool_call',data:{callId:'',name:'read',status:'completed'}});
for(const status of ['FINISHED','ERROR','EXPIRED','CANCELLED','RUNNING',null]){add('cursor',{event:'result',data:{status,text:'final',durationMs:0,runId:'r',git:{branch:'work'}}});add('cursor',{event:'result',id:'result-id',data:{status,git:null}})}
for(const data of [{type:'user-message-appended',userMessage:{text:'input',session_id:'run',extra:1}},{type:'user-message-appended',userMessage:{text:''}},{type:'text-delta',text:'repeat'},null])add('cursor',{event:'interaction_update',id:'interaction-id',data});
for(const data of [{code:'stream_unavailable',message:'reconnect'},{code:'error',message:'failed'},{code:'error'},null])add('cursor',{event:'error',data});
for(const event of ['heartbeat','done','new_event',''])add('cursor',{event,id:'cursor',data:{keep:true}});
add('create',{event_id:'id',type:'custom',schema:'override',data:null});
add('create',{schema_version:'override',unknown:{preserve:true}});
await writeFile(new URL('../crates/backchat-core/tests/fixtures/protocol-oracle.json',import.meta.url),JSON.stringify(rows,null,2)+'\n');
console.log(`Captured ${rows.length} original protocol cases`);
