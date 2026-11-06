import * as p from '../../src/renderer/src/lib/chat-tool-presentation';
import {readFile,writeFile} from 'node:fs/promises';
import ts from 'typescript';
const kinds=[undefined,'read','edit','delete','move','search','grep','execute','terminal','fetch','web','think','list','tree','switch_mode','custom'];
const statuses=[undefined,'pending','in_progress','completed','failed','cancelled','denied'];
const cases:any[]=[];
for(const kind of kinds)for(const status of statuses)for(const denied of [false,true]){const tool={kind,status,...denied?{meta:{permission_outcome:'denied'}}:{}};cases.push({tool,verb:p.toolActivityVerbKey(tool),target:p.pickToolActivityTarget(tool),summary:p.toolRunSummaryKeys([tool,tool])});}
for(const tool of [{kind:'execute',rawInput:{command:['bash','-lc','echo hello']}},{kind:'read',locations:[{path:'/a/skills/.system/code/SKILL.md'}]},{kind:'read',rawInput:{command:['cat','/a/skills/my-skill/SKILL.md']}},{title:'Label',locations:[{path:'/a/b/c'}]},{content:[{type:'diff',path:'/a/b/c'}]},{content:[{type:'content',content:{type:'text',text:'  first\nsecond'}}]}])cases.push({tool,verb:p.toolActivityVerbKey(tool),target:p.pickToolActivityTarget(tool),summary:p.toolRunSummaryKeys([tool])});
await writeFile('native/crates/backchat-desktop/src/assets/tool-ui-oracle.json',JSON.stringify(cases));
const ast=ts.createSourceFile('i18n.ts',await readFile('src/renderer/src/lib/i18n.ts','utf8'),ts.ScriptTarget.Latest,true);const locales:any={};
function walk(n:ts.Node){if(ts.isVariableDeclaration(n)&&ts.isIdentifier(n.name)&&['en','zhCN'].includes(n.name.text)&&n.initializer){let v=n.initializer;if(ts.isAsExpression(v))v=v.expression;if(ts.isObjectLiteralExpression(v)){const map:any={};for(const e of v.properties)if(ts.isPropertyAssignment(e)&&ts.isStringLiteral(e.name)&&ts.isStringLiteral(e.initializer))map[e.name.text]=e.initializer.text;locales[n.name.text]=map;}}ts.forEachChild(n,walk)}walk(ast);await writeFile('native/crates/backchat-desktop/src/assets/locales.json',JSON.stringify(locales));console.log({cases:cases.length,locales:Object.fromEntries(Object.entries(locales).map(([k,v])=>[k,Object.keys(v as any).length]))});
