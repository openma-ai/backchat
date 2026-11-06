import {vi,afterAll} from 'vitest';
import fs from 'node:fs';
const rows=vi.hoisted(()=>[] as unknown[]);
vi.mock('../../src/shared/openma-event.js',async(importOriginal)=>{
 const original=await importOriginal<Record<string,unknown>>();
 return Object.fromEntries(Object.entries(original).map(([name,value])=>[name,typeof value==='function'?function(...args:unknown[]){const result=(value as Function)(...args);rows.push({name,args,result:result===undefined?null:result});return result}:value]));
});
import '../../src/shared/openma-event.test.ts';
afterAll(()=>fs.writeFileSync(new URL('../fixtures/product-events-oracle.json',import.meta.url),JSON.stringify(rows,null,2)+'\n'));
