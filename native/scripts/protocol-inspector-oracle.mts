import {readFileSync,writeFileSync}from'node:fs';import ts from'typescript';import{latestPlanDocumentForRender}from'../../src/renderer/src/lib/session-plan.ts';import{resolveAgentRuntimeAdapter}from'../../src/renderer/src/lib/agent-runtime-adapters.ts';
// Compile only the original pure inspector declarations, omitting imports and
// the React display component. Expected results are produced by its own code.
const source=readFileSync('src/renderer/src/components/chat/RawEventInspector.tsx','utf8').split('export function RawEventInspector(')[0].replace(/^import .*;\n/gm,'');
const compiled=ts.transpileModule(source,{compilerOptions:{module:ts.ModuleKind.CommonJS,target:ts.ScriptTarget.ES2022}}).outputText;const exports:any={};new Function('exports',compiled)(exports);
const raw:any[]=[];function add(payload:any){raw.push({payload,expected:exports.inspectRawTurnEvents([{payload}])})}
for(const type of ['acp.extension_notification','acp.extension_request','acp.mcp_notification','vendor.event','unknown','tool.completed'])for(const body of [undefined,null,{},[],{status:'in_progress'},{phase:'complete'},{status:'',phase:'queued'},{status:1,error:null},{error:{message:'Failure'}},{errorMessage:'No access'},{error_message:false},{error:null,errorMessage:'Fallback'}]){
 add({type,method:'fixture/method',params:body});add({update:{type,method:'fixture/method',payload:body}});
 add({schema_version:'oma.event.v1',type:'vendor.event',data:{kind:'vendor',name:'fixture/method',namespace:type,data:body}});
 add({schema:'oma.event.v1',type:'raw.event',data:{kind:'raw',method:'fixture/method',event_type:type,payload:body}});
 add({schema:'oma.event.v1',type,params:body});
}
for(const payload of [null,1,[],{},'text',{type:'acp.extension_request'},{sessionUpdate:'acp.mcp_notification',method:'',params:null,payload:{phase:'ready'}},{type:'raw.event',data:{kind:'wrong'}},{type:'vendor.event',data:{kind:'vendor',namespace:'acp.extension_request'}}])add(payload);
const reviews:any[]=[];const review={toolCallId:'opaque',rawInput:{reviewId:'review',threadId:'thread',turnId:'turn',review:{status:'approved'},action:{type:'command'}}};
for(const provider of ['codex-acp',' MY-CODEX ','claude-acp','dsh','unknown'])for(const status of [undefined,'completed','in_progress','failed','cancelled','denied'])for(const reviewStatus of ['inProgress','approved','denied','timedOut','aborted','']){
 const tool={...review,status,rawInput:{...review.rawInput,review:{status:reviewStatus}}};reviews.push({provider,tool,expected:resolveAgentRuntimeAdapter(provider)?.isInternalToolActivity?.(tool)??false});}
for(const output of [undefined,null,{},[],{reviewId:'',threadId:'',turnId:'',review:{status:'approved'},action:{}},{...review.rawInput,review:[]}]){const tool={...review,rawOutput:output};reviews.push({provider:'codex-acp',tool,expected:resolveAgentRuntimeAdapter('codex-acp')!.isInternalToolActivity!(tool)})}
const plans:any[]=[];
for(const agent of ['claude-acp','codex-acp',' CLAUDE-ACP '])for(const doc of [undefined,{}, {markdown:'Plan body',id:'plan',title:'Title'},{markdown:'',uri:'file:///plan.md'},{uri:'file:///plan.md',title:''},{uri:''}])for(const tools of [[],[{toolCallId:'first',toolName:'ExitPlanMode',rawInput:{plan:'# Heading\nbody'}}],[{toolCallId:'ignored',toolName:'exitplanmode',rawInput:{plan:'Wrong name'}}],[{toolCallId:'empty',toolName:'ExitPlanMode',rawInput:{plan:''}}]]){const snapshot={tools,planDocument:doc};plans.push({agent,snapshot,expected:latestPlanDocumentForRender(snapshot as any,agent)??null})}
writeFileSync('native/fixtures/protocol-inspector.json',JSON.stringify({raw,reviews,plans}));console.log({raw:raw.length,reviews:reviews.length,plans:plans.length});
