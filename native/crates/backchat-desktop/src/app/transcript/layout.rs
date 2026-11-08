//! AgentUITurnView chronological process sections. Oracle executes common 0.11.1.
use serde::Serialize;
use serde_json::Value;
#[derive(Clone,Debug,Serialize)]
#[serde(rename_all="camelCase")]
pub(in crate::app) struct ActivityGroup {
    pub indices:Vec<usize>,pub active:bool,pub waiting:bool,
    pub node_live:Vec<bool>,pub content_live:Vec<bool>,
}
#[derive(Clone,Debug,Serialize)]
pub(in crate::app) struct Section {pub kind:&'static str,pub indices:Vec<usize>}
#[derive(Clone,Debug,Serialize)]
#[serde(rename_all="camelCase")]
pub(in crate::app) struct Layout {
    pub process:Vec<usize>,pub answer:Vec<usize>,pub groups:Vec<ActivityGroup>,pub sections:Vec<Section>,
    pub process_header_index:i64,pub has_process:bool,pub has_running_tool:bool,pub has_live_thought:bool,
    pub has_active_compaction:bool,pub show_thinking_fallback:bool,pub thinking_in_process_header:bool,
    pub answer_text:String,pub footer:Option<&'static str>,
}
pub(in crate::app) fn tool_running(tool:&Value,running:bool)->bool {
    running && !matches!(tool["status"].as_str(),Some("completed"|"failed"|"cancelled"))
}
pub(in crate::app) fn project(snapshot:&Value,status:&str,supplemental:bool,pending:bool)->Layout {
    let timeline=snapshot["timeline"].as_array().map(Vec::as_slice).unwrap_or(&[]);
    let tools=snapshot["tools"].as_array().map(Vec::as_slice).unwrap_or(&[]);
    let running=status=="running"&&!pending;
    let tool=|i:usize| tools.iter().find(|t|t["toolCallId"]==timeline[i]["toolCallId"]);
    let indices=timeline.iter().enumerate().filter_map(|(i,item)|match item["kind"].as_str(){
        Some("thought") if item["text"].as_str().unwrap_or("").trim().is_empty()=>None,
        Some("assistant_text"|"thought"|"compaction"|"user_input")=>Some(i),
        _=>tool(i).map(|_|i),
    }).collect::<Vec<_>>();
    let end=indices.iter().rposition(|i| timeline[*i]["kind"]!="assistant_text"||timeline[*i]["phase"]=="commentary");
    let limit=end.map_or(0,|i|i+1);
    let process=indices[..limit].to_vec();let answer=indices[limit..].to_vec();
    let has_process=!process.is_empty()||supplemental||(running&&answer.is_empty());
    let has_running_tool=indices.iter().any(|i|timeline[*i]["kind"]=="tool"&&tool(*i).is_some_and(|t|tool_running(t,running)));
    let input_tail=indices.last().is_some_and(|i|timeline[*i]["kind"]=="user_input");
    let thought_live=|i:usize|running&&i+1==timeline.len();
    let has_live_thought=!input_tail&&indices.iter().rev().find(|i|timeline[**i]["kind"]!="user_input").is_some_and(|i|timeline[*i]["kind"]=="thought"&&thought_live(*i));
    let has_active_compaction=indices.iter().any(|i|timeline[*i]["kind"]=="compaction"&&timeline[*i]["compaction"]["status"]=="in_progress");
    let show_thinking_fallback=running&&!has_running_tool&&!has_live_thought&&!has_active_compaction;
    let mut groups:Vec<ActivityGroup>=vec![];let mut current=vec![];
    let flush=|current:&mut Vec<usize>,groups:&mut Vec<ActivityGroup>|{if !current.is_empty(){groups.push(ActivityGroup{indices:std::mem::take(current),active:false,waiting:false,node_live:vec![],content_live:vec![]})}};
    for i in &process {if matches!(timeline[*i]["kind"].as_str(),Some("assistant_text"|"compaction"|"user_input")){flush(&mut current,&mut groups)}else if matches!(timeline[*i]["kind"].as_str(),Some("thought"|"tool")){current.push(*i)}}
    flush(&mut current,&mut groups);
    let last_live=groups.last().is_some_and(|g|g.indices.iter().any(|i|if timeline[*i]["kind"]=="thought"{thought_live(*i)}else{tool(*i).is_some_and(|t|tool_running(t,running))}));
    let thinking_in_process_header=show_thinking_fallback&&!input_tail&&answer.is_empty()&&!groups.is_empty()&&!last_live;
    let group_count=groups.len();
    for (n,g) in groups.iter_mut().enumerate(){
        g.active=running&&n+1==group_count&&last_live;
        g.waiting=thinking_in_process_header&&n+1==group_count;
        g.node_live=g.indices.iter().enumerate().map(|(p,_)|g.active&&p+1==g.indices.len()).collect();
        g.content_live=g.indices.iter().enumerate().map(|(p,i)|g.node_live[p]&&(timeline[*i]["kind"]=="thought"||tool(*i).is_some_and(|t|tool_running(t,running)))).collect();
    }
    let mut sections:Vec<Section>=vec![];
    for i in &process{let kind=if timeline[*i]["kind"]=="user_input"{"input"}else{"activity"};
        if kind=="activity"&&sections.last().is_some_and(|s|s.kind=="activity"){sections.last_mut().unwrap().indices.push(*i)}else{sections.push(Section{kind,indices:vec![*i]})}}
    if sections.is_empty()&&has_process{sections.push(Section{kind:"activity",indices:vec![]})}
    let process_header_index=sections.iter().position(|s|s.kind=="activity").map_or(-1,|i|i as i64);
    let answer_text=answer.iter().filter(|i|timeline[**i]["kind"]=="assistant_text").filter_map(|i|timeline[*i]["text"].as_str()).collect::<String>().trim().to_owned();
    Layout{process,answer,groups,sections,process_header_index,has_process,has_running_tool,has_live_thought,has_active_compaction,show_thinking_fallback,thinking_in_process_header,answer_text,footer:if running{Some("reserved")}else if pending||matches!(status,"complete"|"completed"|"error"|"failed"|"cancelled"){Some("settled")}else{None}}
}
#[cfg(test)]mod tests{
 use super::*;
 #[test]fn original_agent_ui_turn_layout_oracle(){
 let rows:Vec<Value>=serde_json::from_str(include_str!("../../../../../fixtures/turn-layout.json")).unwrap();
 for row in rows{let actual=serde_json::to_value(project(&row["snapshot"],row["status"].as_str().unwrap(),row["supplemental"]==true,row["pending"]==true)).unwrap();let mut expected=row["expected"].clone();expected.as_object_mut().unwrap().remove("elapsedSeconds");assert_eq!(actual,expected,"{}",row["name"]);}
 }
}
