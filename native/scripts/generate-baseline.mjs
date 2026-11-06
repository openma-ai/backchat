// Execute the untouched TypeScript implementation as the compatibility oracle.
import { writeFileSync } from 'node:fs';
import { decideRunningMessageDelivery } from '../../src/shared/agent-interaction.ts';
import { toolCallOutcome, toolResultText } from '../../src/shared/tool-outcome.ts';
import { normalizeProjectFolders } from '../../src/shared/projects.ts';
const rows = [];
for (const agentId of [null, '', '  ', 'codex-acp', 'claude-acp', 'pi-acp', 'gemini', 'hermes', 'openclaw', 'opencode', 'unknown', ' codex-acp ']) {
  for (const intent of ['submit','queue','steer','interrupt','collect']) {
    for (let bits = 0; bits < 8; bits++) {
      const input = {agentId,intent,transport:{llmBoundary:!!(bits&1),interrupt:!!(bits&2),collect:!!(bits&4)}};
      rows.push({module:'interaction',input,expected:decideRunningMessageDelivery(input)});
    }
  }
}
const variants = [{}, {rawOutput:'ok'}, {raw_output:{is_error:true}}, {rawOutput:{isError:true}},
 {rawOutput:{something:1}}, {text:'Permission denied'}, {text:'failed unexpectedly'},
 {text:'errorless'}, {content:[{type:'diff'}]}, {content:[{type:'terminal'}]},
 {rawOutput:[{text:'a',message:'b',error:'c',content:[{text:'nested'}],data:'d'}]},
 {permission_outcome:'selected',option_kind:'allow_once'}, {option_id:'reject'},
 {permission_option_kind:'reject_always'}, {permission_outcome:'cancelled'},
 {terminal:{exitCode:0}}, {_meta:{terminal_exit:{exit_code:9}}},
 {terminal:{exitCode:0},permission_outcome:'denied'}, {rawOutput:{isError:true},text:'permission denied'}];
for (const status of [undefined,'pending','in_progress','completed','complete','failed','error','cancelled','canceled','COMPLETED','unknown']) {
  for (const variant of variants) {
    const input = {...variant,...(status ? {status}: {})};
    rows.push({module:'tool_outcome',input,expected:{outcome:toolCallOutcome(input)??null,text:toolResultText(input)}});
  }
}
for (const source_folders of [[],['/a'],[' /a ','/b','/a',''],[' A ','a','/b'],['/a/','/a']]) {
  for (const primary_folder of [null,'','/a',' /b ','/missing']) {
    const input = {source_folders,primary_folder};
    rows.push({module:'projects',input,expected:normalizeProjectFolders(input)});
  }
}
writeFileSync(new URL('../fixtures/shared-baseline.json',import.meta.url), JSON.stringify(rows,null,2)+'\n');
console.log(`Generated ${rows.length} fixtures from original TypeScript implementations.`);
