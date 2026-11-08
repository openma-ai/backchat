import {readFile,writeFile} from 'node:fs/promises';
import {defaultJavaScriptRegexConstructor} from 'shiki/engine/javascript';
const data=JSON.parse(await readFile('native/crates/backchat-desktop/src/assets/textmate/grammars.json','utf8'));
const seen=new Map<string,any>();const rejected:Record<string,string>={};
function walk(value:any){if(!value||typeof value!=='object')return;for(const[key,v]of Object.entries(value)){if(['match','begin','end','while'].includes(key)&&typeof v==='string'&&!seen.has(v)){try{const re=defaultJavaScriptRegexConstructor(v);re.exec('');seen.set(v,true)}catch(e){rejected[v]=String(e);seen.set(v,false)}}else walk(v)}}
walk(data.grammars);
await writeFile('native/crates/backchat-desktop/src/assets/textmate/regex-compat.json',JSON.stringify({version:'4.4.1',engine:'javascript',rules:{asciiWordBoundaries:true,allowOrphanBackrefs:true,captureGroup:true,recursionLimit:5,singleline:true},patterns:seen.size,rejected},null,2));
console.log({patterns:seen.size,rejected:Object.keys(rejected).length});
