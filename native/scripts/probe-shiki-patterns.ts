import {defaultJavaScriptRegexConstructor} from 'shiki/engine/javascript';import {readFile} from 'node:fs/promises';
const gs=JSON.parse(await readFile('native/crates/backchat-desktop/src/assets/textmate/grammars.json','utf8')).grammars;
for(const [language,index,text]of [['bsl',2,'function main(x) { return x + 42; }\n'],['cmake',1,'// comment 中文 🚀\n'],['crystal',0,'// comment 中文 🚀\n']] as const){let g=gs[language].patterns[index],p=g.match??g.begin;let re=defaultJavaScriptRegexConstructor(p);console.log({language,source:re.source,flags:re.flags,match:re.exec(text)})}
