import {bundledLanguages,bundledLanguagesInfo} from 'shiki/langs';
import light from 'shiki/themes/github-light.mjs';import dark from 'shiki/themes/github-dark.mjs';
import {highlightCode} from '../../src/renderer/src/lib/code-highlight';
import {writeFile,mkdir,readFile} from 'node:fs/promises';
const grammars:Record<string,any>={};const languages=[];
for(const info of bundledLanguagesInfo){const pack=(await bundledLanguages[info.id]()).default;languages.push({id:info.id,aliases:info.aliases??[],grammars:pack.map(g=>g.name)});for(const g of pack)grammars[g.name]=g;}
const samples:Record<string,string>={
 rust:`//! docs 中文\n#[derive(Debug)]\npub fn value<'a>(s: &'a str) -> Result<u32, Error> {\n let text = r##"raw string 中文"##;\n /* nested /* comment */ rest */\n println!("value: {}", s); Ok(42)\n}\n`,
 typescript:'/** doc */\nconst value: Map<string, Array<number>> = new Map();\nconst template = `hello ${value.size + 1}`;\nconst pattern = /(?<=a)b+/giu;\nexport async function f<T extends object>(arg: T): Promise<T> { return arg; }\n',
 tsx:'import React from "react";\nconst View = () => <div title={`name ${value}`}><span>{/* comment */}中文 🚀</span></div>;\n',
 python:'@decorator\ndef greet(name: str) -> str:\n    """multiline\n    docstring 中文"""\n    return f"Hello {name!r:>10} {3.14:.2f}"\n',
 html:'<!doctype html>\n<html><style>.x { color: red; }</style>\n<script type="module">const x = `value ${42}`;</script>\n<div data-x="a &amp; b">中文<!-- comment --></div></html>\n',
 markdown:'# Heading\n\n**bold** and `code` [link](https://example.com)\n\n> quote\n> continuation\n\n```typescript\nconst x = 1;\n```\n',
 shellscript:'#!/bin/bash\nvalue="中文 ${HOME:-x}"\ncat <<\'EOF\'\nhello $value\nEOF\nprintf "%s\\n" "$value"\n',
 json:'{ "name": "中文🚀", "number": -12.5e+2, "bool": true, "items": [null, "\\u0061"] }\n',
 yaml:'---\nname: 中文\nblock: |\n  embedded text\n  more text\nrefs: &a {x: 1}\ncopy: *a\n',
 swift:'import Foundation\nstruct Person { let name: String }\nlet name = "world"\nprint("hello \\(name)")\n',
 css:'@media (min-width: 600px) {\n .x:hover::before { content: "中文"; color: var(--brand, #ff00aa); }\n}\n',
 vue:'<template><div :title="name">{{ name }}</div></template>\n<script setup lang="ts">const name: string = "中文";</script>\n<style scoped>.x { color: red }</style>\n',
 svelte:'<script lang="ts">let count: number = 0;</script>\n<button on:click={() => count++}>{count}</button>\n{#if count > 0}<p>yes</p>{/if}\n',
};
const generic='// comment 中文 🚀\nconst value = "hello";\nfunction main(x) { return x + 42; }\n\n';
const cases=[];for(const info of bundledLanguagesInfo){const language=info.id,source=samples[language]??generic;try{cases.push({language,source,html:await highlightCode(source,language)});}catch(e){cases.push({language,source,error:String(e)});}}
for(const language of ['text','unknown'])cases.push({language,source:generic,html:await highlightCode(generic,language)});
for(const [id,source]of Object.entries({empty:'',blank:'\n\n',crlf:'const x = 1;\r\n// 中文\r\n',tabs:'\tconst\tvalue = "a";\n',trailing:'const x = 1;\n\n',incomplete:'const value = `未完成 ${foo('}))cases.push({id,language:'typescript',source,html:await highlightCode(source,'typescript')});
for(const [language,path]of [['typescript','src/renderer/src/lib/code-highlight.ts'],['rust','native/crates/backchat-desktop/src/chat_animation.rs'],['json','package.json'],['toml','native/crates/backchat-desktop/Cargo.toml'],['markdown','AGENTS.md']]){const source=await readFile(path,'utf8');cases.push({id:path,language,source,html:await highlightCode(source,language)});}
await mkdir('native/crates/backchat-desktop/src/assets/textmate',{recursive:true});
await writeFile('native/crates/backchat-desktop/src/assets/textmate/grammars.json',JSON.stringify({version:'4.4.1',languages,grammars}));
await writeFile('native/crates/backchat-desktop/src/assets/textmate/themes.json',JSON.stringify({light,dark}));
await writeFile('native/crates/backchat-desktop/tests/fixtures/shiki-original.json',JSON.stringify(cases,null,2));
await writeFile('../migration/original-shiki-manifest.json',JSON.stringify({version:'4.4.1',engine:'javascript',forgiving:true,languages:languages.length,grammars:Object.keys(grammars).length,cases:cases.length,failures:cases.filter(c=>'error'in c)},null,2));
console.log({languages:languages.length,grammars:Object.keys(grammars).length,cases:cases.length});
