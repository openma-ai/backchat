import fs from 'node:fs';
import * as api from '../../src/shared/auth-errors.ts';
const rows:any[]=[];
function call(name:string,...args:any[]){rows.push({name,args,result:(api as any)[name](...args)??null});}
for(const message of ['ordinary failure','Authentication required','authentication fails: no account','invalid api key','API key = abc is invalid','auth_unavailable','No auth available','Not authenticated','Unauthorized','missing credentials','quota exceeded','Bearer test-secret sk-abcdef123456 token=example','🦀'.repeat(2100)]){
 call('isAuthenticationFailureMessage',message);call('sanitizeAuthenticationMessage',message);call('isAuthenticationRequiredError',message);
 for(const agent of [undefined,'codex-acp','claude-acp'])for(const code of [-32000,-32603,401,undefined])call('isAuthenticationRequiredError',{message,code},agent);
 call('sessionErrorDetails',{message,code:-32603,data:{message,authorization:'synthetic',access_token:'synthetic',refreshToken:'synthetic',apiKey:'synthetic',password:'synthetic',nested:[message,1,null,false,{token:'synthetic'}]}});
}
for(const agent of ['codex-acp','claude-acp',undefined])for(const code of [-32603,-32600])for(const key of ['httpConnectionFailed','responseStreamConnectionFailed','responseStreamDisconnected','responseTooManyFailedAttempts','unknown'])for(const status of [401,403])call('isAuthenticationRequiredError',{message:'ordinary',code,data:{codexErrorInfo:{[key]:{httpStatusCode:status}}}},agent);
let nested:any={a:'safe'};for(let i=0;i<12;i++)nested={nested};call('sessionErrorDetails',{message:'deep',data:{nested,long:Array.from({length:110},(_,i)=>i),fields:Object.fromEntries(Array.from({length:110},(_,i)=>['f'+i,i]))}});
for(const value of [null,3,true,[],{},'nope'])for(const name of ['sessionErrorDetails','isAuthenticationRequiredError'])call(name,value);
fs.writeFileSync(new URL('../fixtures/auth-errors-oracle.json',import.meta.url),JSON.stringify(rows,null,2)+'\n');console.log(rows.length);
