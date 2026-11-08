import {highlightCode} from '../../src/renderer/src/lib/code-highlight';import {readFile,writeFile} from 'node:fs/promises';
const cases=JSON.parse(await readFile('native/crates/backchat-desktop/tests/fixtures/shiki-original.json','utf8'));const rows=[];
for(const c of cases){const actual=await highlightCode(c.source,c.language);if(actual!==c.html)rows.push({language:c.language,id:c.id,expected:c.html,actual});}
const retries=[];for(const language of ['bsl','cmake']){const c=cases.find(c=>c.language===language);retries.push({language,html:await highlightCode(c.source,language)});}
await writeFile('../migration/shiki-source-repeat.json',JSON.stringify({differences:rows,retries},null,2));console.log('source repeat differences',rows.map(r=>r.language+':'+r.id));
