import {vi,afterAll} from 'vitest';
import fs from 'node:fs';
const capture=vi.hoisted(()=>({rows:[] as unknown[],next:0}));
vi.mock('../../src/main/session-event-enricher.js',async(importOriginal)=>{
 const original=await importOriginal<any>();const permission=await import("../../src/main/permission-policy.js");
 return {...original,createSessionEventEnricher(now:()=>string,initial?:(id:string)=>number){const instance=++capture.next;const seeds:Record<string,number>={};const fn=original.createSessionEventEnricher(now,(id:string)=>seeds[id]=initial?.(id)??0);return(message:any)=>{const result=fn(message);capture.rows.push({instance,seed:seeds[message.session_id]??0,now:now(),decision:permission.rememberedPermissionDecision(message.session_id,result.openma_event?.data?.tool_call_id),message,result});return result;};},shouldPersistSessionEvent(event:any){const result=original.shouldPersistSessionEvent(event);capture.rows.push({name:'shouldPersist',event,result});return result;}};
});
import '../../src/main/session-event-enricher.test.ts';
afterAll(()=>fs.writeFileSync(new URL('../fixtures/event-enricher-oracle.json',import.meta.url),JSON.stringify(capture.rows,null,2)+'\n'));
