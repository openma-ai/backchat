import {highlightCode} from '../../src/renderer/src/lib/code-highlight';
for(const lang of ['cmake','bsl','qmldir'])console.log(lang,await highlightCode('// comment 中文 🚀\nconst value = "hello";\nfunction main(x) { return x + 42; }\n\n',lang));
