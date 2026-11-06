import {nextScheduleRun} from '../../src/main/schedule-trigger.ts';
import {writeFileSync}from'node:fs';
const fixtures:any[]=[];
function run(trigger:any,after:string|number,anchor?:string|number){const a=typeof after==='string'?Date.parse(after):after;const b=anchor===undefined?a:typeof anchor==='string'?Date.parse(anchor):anchor;try{fixtures.push({trigger,after:a,anchor:b,result:nextScheduleRun(trigger,a,b)});}catch(e){fixtures.push({trigger,after:a,anchor:b,error:String((e as Error).message)});}}
for(const at of ['2026-07-20T10:00:00+08:00','2026-01-01T00:00:00Z','not-a-date','2026-07-19T01:00:00Z'])run({type:'at',at},'2026-07-19T01:00:00Z');
for(const everyMs of [-1,0,1,1000,60000,86400000])for(const delta of [-300,0,1,45000,60000,90000])run({type:'interval',everyMs},1793928000000+delta,1793928000000);
for(const timezone of ['UTC','Asia/Shanghai','America/New_York','Europe/Berlin','Australia/Lord_Howe'])for(const after of ['2026-07-19T01:00:00Z','2026-03-08T06:59:00Z','2026-11-01T05:59:00Z'])for(const expression of ['* * * * *','*/15 * * * *','0 10 * * 1-5','0 9 29 2 *','30 2 * * *','0 0 1 * MON','0 12 L * *','0 9 * * MON#2'])run({type:'cron',expression,timezone},after);
for(const expression of ['0 * * *','0 0 0 * * *','61 * * * *'])run({type:'cron',expression,timezone:'UTC'},'2026-01-01T00:00:00Z');
for(const timezone of ['UTC','Asia/Shanghai','America/New_York','Europe/Berlin'])for(const rule of ['FREQ=DAILY','FREQ=WEEKLY;BYDAY=MO,WE,FR','FREQ=MONTHLY;BYMONTHDAY=1;BYHOUR=9;BYMINUTE=0','FREQ=MONTHLY;BYDAY=MO;BYSETPOS=-1','FREQ=YEARLY;BYMONTH=2;BYMONTHDAY=29','FREQ=DAILY;COUNT=2','RRULE:FREQ=HOURLY;INTERVAL=3','DTSTART:20260101T090000Z\nRRULE:FREQ=MONTHLY;COUNT=5','FREQ=DAILY;UNTIL=20260101T000000Z'])run({type:'rrule',rule,timezone},'2026-06-14T00:00:00Z','2026-06-01T00:00:00Z');
for(const rule of ['', 'FREQ=INVALID'])run({type:'rrule',rule,timezone:'UTC'},'2026-06-14T00:00:00Z');
writeFileSync('source/native/crates/backchat-core/tests/fixtures/schedule-oracle.json',JSON.stringify({source:'src/main/schedule-trigger.ts, original cron-parser and rrule dependencies',fixtures},null,2)+'\n');console.log(`Generated ${fixtures.length} original schedule fixtures`);

import {ScheduleStore}from'../../src/main/schedule-store.ts';
import {mkdtempSync,rmSync}from'node:fs';import{tmpdir}from'node:os';import{join}from'node:path';
const dir=mkdtempSync(join(tmpdir(),'backchat-schedules-oracle-'));let now=Date.parse('2026-07-19T01:00:00Z');Date.now=()=>now;
const store=new ScheduleStore(join(dir,'schedules.db'));const steps:any[]=[];
function call(method:string,...args:any[]){try{const result=(store as any)[method](...args);steps.push({method,args,at:now,result:result??null});return result;}catch(e){steps.push({method,args,at:now,error:(e as Error).message});}}
try{
 const base={name:' Daily check ',prompt:' Check build ',trigger:{type:'cron',expression:'0 10 * * *',timezone:'Asia/Shanghai'},target:'new_task',sourceSessionId:'task',agentId:'claude-acp',cwd:'/project'};
 const a=call('create',base);call('list');call('get','missing');call('due',now);call('update',{id:a.id,status:'paused'});call('due',now+86400000);call('update',{id:a.id,status:'active',name:'',prompt:'  ',notificationPolicy:'failures'});
 const b=call('create',{...base,name:'Once',trigger:{type:'at',at:'2026-07-20T10:00:00+08:00'},target:'current_task'});
 const c=call('create',{...base,name:'Interval',trigger:{type:'interval',everyMs:60000},sourceSessionId:'other'});
 call('beginRun',c.id,now+59999);let run=call('beginRun',c.id,now+60000);call('beginRun',c.id,now+60000);now+=65000;call('finishRun',run.run.id,{status:'failed',error:'actual error'});call('finishRun',run.run.id,{status:'succeeded',sessionId:'late'});call('listRuns',c.id);call('get',c.id);
 now=Date.parse('2026-07-20T02:00:00Z');call('due',now);run=call('beginRun',b.id,now);call('beginRun',b.id,now);call('finishRun',run.run.id,{status:'succeeded',sessionId:'child'});call('listRuns',b.id);call('get',b.id);call('update',{id:b.id,status:'active'});
 call('deleteBySourceSession','task');call('list');call('listRuns',b.id);call('delete',c.id);call('list');call('listRuns',c.id);
 call('create',{...base,name:' ',trigger:{type:'interval',everyMs:1000}});call('create',{...base,trigger:{type:'interval',everyMs:0}});call('update',{id:'absent',name:'X'});
 writeFileSync('source/native/crates/backchat-core/tests/fixtures/schedule-store-oracle.json',JSON.stringify({source:'src/main/schedule-store.ts (original)',steps},null,2)+'\n');console.log(`Generated ${steps.length} original schedule-store actions`);
}finally{store.close();rmSync(dir,{recursive:true,force:true});}
