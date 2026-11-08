import {launchApp} from '../../e2e/helpers';
import {build} from '../../node_modules/.pnpm/esbuild@0.25.12/node_modules/esbuild/lib/main.js';
import {readFile,writeFile} from 'node:fs/promises';
const bundle=await build({stdin:{contents:`import {highlightCode} from './src/renderer/src/lib/code-highlight';globalThis.__oracleHighlightCode=highlightCode;`,resolveDir:process.cwd()},bundle:true,write:false,format:'iife',platform:'browser',target:'chrome148'});
const cases=JSON.parse(await readFile('native/crates/backchat-desktop/tests/fixtures/shiki-original.json','utf8'));
const rows=[];
for(const language of ['bsl','cmake','vb']) {
 const a=await launchApp({language:'en'});
 try {
  await a.page.evaluate(bundle.outputFiles[0].text);
  const c=cases.find(c=>c.language===language);
  const row=await a.page.evaluate(async c=>({...c,html:await(globalThis as any).__oracleHighlightCode(c.source,c.language),userAgent:navigator.userAgent}),c);
  rows.push(row);
 } finally { await a.cleanup(); }
}
await writeFile('../migration/shiki-electron-cold.json',JSON.stringify(rows,null,2));
console.log(rows.map(c=>({language:c.language,differsFromWarm:c.html!==cases.find(x=>x.language===c.language).html})));
