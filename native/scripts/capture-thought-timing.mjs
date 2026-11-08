import {projectAcpChatTurn} from '@openma/common/chat-ui';
import {writeFileSync} from 'node:fs';
const cases=[];
function add(events,endedAt){const input={id:'turn',status:endedAt===undefined?'running':'complete',startedAt:0,promptText:'prompt',events:events.map(([at,key])=>({receivedAt:at,payload:key===null?{sessionUpdate:'agent_message_chunk',content:{type:'text',text:'answer'}}:{sessionUpdate:'agent_thought_chunk',content:{type:'text',text:'thought'},...(key?{_meta:{messageId:key},messageId:key}:{})}})),...(endedAt===undefined?{}:{endedAt})}; const rendered=projectAcpChatTurn(input);cases.push({events:input.events,endedAt:endedAt??null,expected:rendered.items.filter(i=>i.kind==='thinking').map(i=>({messageId:i.messageId??'',seconds:i.content.durationSeconds}))});}
add([[1000,'']]);add([[1000,''],[1200,''],[2300,null]]);add([[1000,'a'],[1200,'b'],[2300,'a'],[4300,null]],9999);add([[9000,''],[1000,null]],5000);add([[10,''],[20,null],[5000,''],[6000,null]]);
let seed=9923;const rand=()=>seed=(Math.imul(seed,1664525)+1013904223)>>>0;
for(let i=0;i<120;i++){let at=0,events=[];for(let j=0;j<12;j++){at+=rand()%1300;events.push([at,[null,'','a','b'][rand()%4]]);}add(events,i%2?at+rand()%1500:undefined);}
writeFileSync(new URL('../fixtures/thought-timing.json',import.meta.url),JSON.stringify({source:'patched @openma/common@0.11.1 projectAcpChatTurn',cases},null,2)+'\n');console.log(`Captured ${cases.length} original thought clocks`);
