import {writeFileSync} from 'node:fs';
import {defaultFilter} from 'cmdk';
import {applyGroupedCommandMenuSearch} from '../../src/renderer/src/components/ui/grouped-command-menu-search.ts';
const texts=['anthropic-proxy model 0','anthropic-proxy model 1','openai-codex model 2','devin model 1','GPT-5.6-Sol','deepseek-anthropic/DeepSeek V4 Flash','Local','Footer project','中文 🦀 模型','A/B_C-D.E#F','Ábc','İstanbul','foo  bar','abc','aab','ba'];
const queries=['',' ','d','devin 1','proxy 1','open cod 2','gpt56','DeepSeek Flash','Local','ftr prj','模型','🦀','ab','ba','aab',' A B ','abc','acb','xyz','İ','i','á','a/b','foo bar'];
const groups=['anthropic-proxy','openai-codex','devin'].map(group=>({heading:group,items:Array.from({length:4},(_,i)=>({id:group+'-'+i,value:`${group} model ${i} ${group}`,keywords:[group,`model ${i}`,group+'-'+i]}))}));
const fixture={scores:texts.flatMap(text=>queries.map(query=>[text,query,defaultFilter(text,query)])),groups:queries.map(query=>({query,input:groups,expected:applyGroupedCommandMenuSearch(groups,query)}))};
writeFileSync(new URL('../fixtures/composer-menu-search.json',import.meta.url),JSON.stringify(fixture,null,2)+'\n');console.log(`${fixture.scores.length} cmdk scores, ${fixture.groups.length} original grouped search cases`);
