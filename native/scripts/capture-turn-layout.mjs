// Execute original common AgentUITurnView with a read-only observation inserted
// after it has computed its sections. No reimplementation of expected rules.
import {readFileSync,writeFileSync,realpathSync} from 'node:fs';
import {createRequire} from 'node:module';
import {pathToFileURL,fileURLToPath} from 'node:url';
import path from 'node:path';
const root=path.resolve(path.dirname(fileURLToPath(import.meta.url)),'../..');
const file=realpathSync(path.join(root,'node_modules/@openma/common/dist/chat-ui/components.js'));
const require=createRequire(file);
const React=require('react');
const {renderToStaticMarkup}=require('react-dom/server');
let src=readFileSync(file,'utf8');
const anchor='const processHeaderIndex = processSections.findIndex(section => section.kind === "activity");';
if(!src.includes(anchor))throw new Error('Original observation anchor changed');
src=src.replace(anchor,anchor+`
    globalThis.__captureLayout({items,processItems,answerItems,activityGroups,processActivitySequences,processSections,processHeaderIndex,hasProcess,hasRunningTool,hasLiveThought,hasActiveCompaction,showThinkingFallback,thinkingInProcessHeader,answerText,elapsedSeconds,isStreaming,isStopped});
    return null; // Stop after observing computed presentation; no DOM or browser globals needed.
`);
src=src.replace(/from\s+(["'])([^"']+)\1/g,(_,q,s)=>'from '+JSON.stringify(pathToFileURL(s.startsWith('.')?path.resolve(path.dirname(file),s):require.resolve(s)).href));
const {AgentUITurnView}=await import('data:text/javascript;base64,'+Buffer.from(src).toString('base64'));
const {projectAcpChatTurn}=await import(pathToFileURL(path.join(root,'node_modules/@openma/common/dist/chat-ui/acp.js')));
const cases=[];
function capture(name,kinds,status='running',supplemental=false,pending=false){
 const timeline=[],tools=[];
 for(const [i,k]of kinds.entries()){
  if(k==='answer'||k==='commentary')timeline.push({kind:'assistant_text',segmentId:i,text:`text${i} 🦀`,...(k==='commentary'?{phase:'commentary'}:{})});
  else if(k==='thought'||k==='empty-thought')timeline.push({kind:'thought',segmentId:i,text:k==='thought'?`thought${i}`:'  '});
  else if(k==='input')timeline.push({kind:'user_input',clientId:`input${i}`,text:`steer${i}`});
  else if(k.startsWith('compact'))timeline.push({kind:'compaction',compaction:{id:`compact${i}`,status:k==='compact-live'?'in_progress':'completed'}});
  else if(k.startsWith('tool')){timeline.push({kind:'tool',toolCallId:`tool${i}`});const state=k.slice(5);tools.push({toolCallId:`tool${i}`,kind:'read',title:`file${i}`,...(state==='missing'?{}:{status:state})});}
  else if(k==='orphan')timeline.push({kind:'tool',toolCallId:`missing${i}`});
 }
 const snapshot={timeline,tools};
 let turn=projectAcpChatTurn({id:'t',promptText:'prompt',events:[],status:pending?'complete':status,startedAt:1000,endedAt:status==='running'?undefined:4501},{rendered:snapshot});
 turn={...turn,items:turn.items.filter(item=>item.kind!=='thinking'||item.text.trim().length>0)};
 const ids=new Map();timeline.forEach((e,i)=>ids.set(e.kind==='tool'?e.toolCallId:e.kind==='compaction'?`t:compaction:${e.compaction.id}`:e.kind==='user_input'?`t:user-input:${e.clientId}`:`t:${e.kind==='thought'?'thought':'assistant'}:${i}`,i));
 let result;
 globalThis.__captureLayout=x=>{
  const groups=[...x.activityGroups.values()].map(g=>{const node=x.processActivitySequences.find(s=>s.node.key===`event-sequence-${g[0].index}`).node;return{indices:g.map(c=>ids.get(c.item.id)),active:node.props.active,waiting:node.props.forceGroup,nodeLive:node.props.nodes.map(n=>n.projection.live),contentLive:node.props.nodes.map(n=>n.content.props.live)}});
  result={process:x.processItems.map(i=>ids.get(i.id)),answer:x.answerItems.map(i=>ids.get(i.id)),groups,sections:x.processSections.map(s=>({kind:s.kind,indices:s.nodes.flatMap(n=>n.key.startsWith('event-sequence-')?n.props.nodes.map(n=>ids.get(n.key)):[ids.get(n.key)])})),processHeaderIndex:x.processHeaderIndex,hasProcess:x.hasProcess,hasRunningTool:x.hasRunningTool,hasLiveThought:x.hasLiveThought,hasActiveCompaction:x.hasActiveCompaction,showThinkingFallback:x.showThinkingFallback,thinkingInProcessHeader:x.thinkingInProcessHeader,answerText:x.answerText,elapsedSeconds:x.elapsedSeconds,footer:x.isStreaming?'reserved':x.isStopped?'settled':null};
 };
 const slot=({item,tool,live})=>React.createElement('span',{'data-id':(item??tool).id,live:String(live)});
 const html=renderToStaticMarkup(React.createElement(AgentUITurnView,{turn,thoughts:'history',activityTools:'all',now:9001,slots:{renderAssistant:slot,renderThought:slot,renderTool:slot,renderUserInput:slot,renderCompaction:slot,projectThoughtActivity:({live})=>({live}),projectToolActivity:({live})=>({live}),hasSupplementalProcess:()=>supplemental},labels:{workingFor:n=>`Working${n}`,workedFor:n=>`Worked${n}`,thinking:'Thinking',thoughtFor:n=>`Thought${n}`,toolActivity:()=>'',toolRunSummary:()=>''}}));
 result.groups.forEach(g=>{g.contentLive=g.contentLive.map(v=>v==='true')});
 cases.push({name,status,pending,supplemental,snapshot,expected:result});
}
const kinds=['answer','commentary','thought','empty-thought','input','tool-completed','tool-in_progress','compact-live'];
for(const status of ['running','complete','cancelled','error','pending']){
 capture(`${status}:empty`,[],status);
 for(const a of kinds){capture(`${status}:${a}`,[a],status);for(const b of kinds){capture(`${status}:${a}/${b}`,[a,b],status);for(const c of kinds)capture(`${status}:${a}/${b}/${c}`,[a,b,c],status);}}
}
for(const status of ['running','complete'])for(const kinds of [['tool-missing','commentary'],['tool-pending','input','tool-failed','commentary'],['thought','answer','input','tool-completed','commentary'],['tool-completed','input','tool-completed','input','thought'],['orphan'],['thought','compact-done','thought'],['tool-in_progress','empty-thought']])capture(`${status}:edge:${kinds}`,kinds,status);
for(const pending of [false,true])for(const supplemental of [false,true])capture(`slots:${pending}:${supplemental}`,[],'running',supplemental,pending);
writeFileSync(path.join(root,'native/fixtures/turn-layout.json'),JSON.stringify(cases));console.log(`${cases.length} original AgentUITurnView layouts captured`);
