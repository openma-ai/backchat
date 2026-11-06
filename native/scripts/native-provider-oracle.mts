import {resolveAgentRuntimeAdapter,genericAcpRuntimeAdapter} from '../../src/renderer/src/lib/agent-runtime-adapters.ts';
import {writeFileSync} from 'node:fs';
const cases:any[]=[];
function add(provider:string,raw:any,tool?:any,context?:any,logical?:any){const adapter=resolveAgentRuntimeAdapter(provider)??genericAcpRuntimeAdapter;const expected=[...adapter.nativeAgentRawUpdates(raw),...(tool?[...adapter.nativeAgentToolUpdates(tool,context,logical)]:[])];cases.push({provider,raw,...(tool?{tool}:{}),...(context?{context}:{}),...(logical?{logical}:{}),expected});}
const task={toolCallId:'tool-1',toolName:'innocuous-name',rawInput:{description:'Review 世界',prompt:'Read code',subagent_type:'explore'},rawOutput:{metadata:{parentSessionId:'parent',sessionId:'child'}},status:'completed'};
for(const provider of ['opencode','kilo',' OpenCode ','custom']) {
 for(const status of ['pending','in_progress','completed','failed','error','denied','cancelled',undefined])for(const background of [undefined,false,true,null,'true']) {const t=structuredClone(task);if(status===undefined)delete t.status;else t.status=status;if(background!==undefined)t.rawInput.background=background;add(provider,{},t);}
 for(const t of [{...task,rawInput:{}},{...task,rawInput:{description:'',prompt:'x',subagent_type:'explore'}},{...task,rawOutput:{metadata:{sessionId:'child'}}},{...task,rawOutput:{metadata:{parentSessionId:'parent',sessionId:'child',background:true}}},{...task,rawOutput:{error:'actual error',metadata:task.rawOutput.metadata}},{...task,rawOutput:'{"metadata":{"parentSessionId":"p","sessionId":"c"}}'}])add(provider,{},t);
 add(provider,{}, {toolCallId:'tool-1',status:'completed'},undefined,task);
}
for(const provider of ['cursor','cursor-acp']){
 for(const status of ['pending','in_progress','completed','failed','error',undefined])for(const subagentType of ['explore',{custom:'custom worker'},'',null,{name:'wrong'}]){
  const t={toolCallId:'cursor-tool',rawInput:{_toolName:'TaSk',description:'do work',subagentType},status};add(provider,{},t);add(provider,{},t,{childId:'real-child'});
 }
 for(const error of ['',null,'failure',{}])add(provider,{}, {toolCallId:'c',rawInput:{_toolName:'task'},rawOutput:{error},status:'completed'});
 for(const type of ['acp.extension_request','acp.extension_notification'])for(const params of [{toolCallId:'tool',agentId:'child',description:'desc',subagentType:{custom:'custom'}},{toolCallId:'',agentId:'child'},{toolCallId:'tool'},null])add(provider,{type,method:'cursor/task',params});
 add(provider,{}, {toolCallId:'c',rawInput:{_toolName:' task'}});
 add(provider,{}, {toolCallId:'c',rawInput:{_toolName:'task'}},{childId:''});
}
for(const provider of ['claude-acp','cc','cc-test','claude-code'])for(const subtype of ['task_started','task_progress','task_notification','task_updated'])for(const usage of [{total_tokens:8,tool_uses:2,duration_ms:32},{total_tokens:0,tool_uses:0,duration_ms:0},{total_tokens:-1,tool_uses:1,duration_ms:1},{total_tokens:'8',tool_uses:2,duration_ms:1},null])add(provider,{type:'acp.extension_notification',method:'_claude/sdkMessage',params:{message:{type:'system',subtype,task_id:'child',subagent_type:'Explore',tool_use_id:'tool',description:'Description',last_tool_name:'Read',summary:'Progress',usage}}});
for(const field of ['task_id','subagent_type','type'])for(const value of ['',null,42]){const message:any={type:'system',subtype:'task_started',task_id:'child',subagent_type:'Explore'};message[field]=value;add('claude-acp',{type:'acp.extension_notification',method:'_claude/sdkMessage',params:{message}});}
const logical={toolCallId:'claude-tool',toolName:'Agent',rawInput:{prompt:'Review',description:'Review code',subagent_type:'Explore'},status:'in_progress',meta:{other:'kept',claudeCode:{agentId:'child',toolResponse:{agentId:'child',isAsync:true,status:'async_launched'}}}};
for(const patch of [{toolCallId:'claude-tool',status:'completed',meta:{claudeCode:{toolResponse:{agentId:'child',content:'done'}}}},{toolCallId:'claude-tool',status:'failed',rawInput:null,meta:{claudeCode:{toolResponse:{agentId:'child',error:'failed'}}}},{toolCallId:'claude-tool',status:'completed',meta:{third:'kept'}},{toolCallId:'claude-tool',status:null}])add('claude-acp',{},patch,undefined,logical);
writeFileSync(new URL('../crates/backchat-core/tests/fixtures/native-provider-oracle.json',import.meta.url),JSON.stringify(cases,null,2));console.log(cases.length);
