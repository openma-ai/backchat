//! The per-message clock from common 0.11.1 chat-ui/acp.js.
use std::collections::HashMap;
#[derive(Clone, Default)]
struct Span { started: i64, last: i64, next: Option<i64> }
#[derive(Clone, Default)]
pub struct ThoughtTiming { spans: HashMap<String,Span>, previous: Option<String>, last: Option<i64> }
impl ThoughtTiming {
    /// `None` is a non-thought event; the empty key is an anonymous thought.
    pub fn observe(&mut self,key:Option<String>,at:i64) {
        if let Some(previous)=self.previous.take() { if let Some(span)=self.spans.get_mut(&previous) { span.next=Some(at); } }
        if let Some(key)=key {
            let span=self.spans.entry(key.clone()).or_insert(Span {started:at,last:at,next:None});
            span.last=at;span.next=None;self.previous=Some(key);
        }
        self.last=Some(at);
    }
    pub fn seconds(&self,message_id:&str,ended:Option<i64>)->i64 {
        self.spans.get(message_id).map_or(0,|span| {
            let end=span.next.or(ended).or(self.last).unwrap_or(span.started);
            ((end-span.started) as f64/1000.).ceil().max(1.) as i64
        })
    }
    /// Durable history precedes the overlapping live tail. Keep its first
    /// observation while taking a later tail's final boundary for each key.
    pub fn merge_tail(&mut self,tail:&Self) {
        for(key,incoming)in &tail.spans {
            self.spans.entry(key.clone()).and_modify(|span| {
                if incoming.last>=span.last {span.last=incoming.last;span.next=incoming.next;}
            }).or_insert_with(||incoming.clone());
        }
        if tail.last>self.last { self.last=tail.last;self.previous=tail.previous.clone(); }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn original_common_thought_clock_oracle() {
        let fixture:serde_json::Value=serde_json::from_str(include_str!("../../../fixtures/thought-timing.json")).unwrap();
        for(case_index,case)in fixture["cases"].as_array().unwrap().iter().enumerate() {
            let mut clock=ThoughtTiming::default();
            for event in case["events"].as_array().unwrap() {clock.observe(crate::turn::thought_message_id(&event["payload"]),event["receivedAt"].as_i64().unwrap());}
            for expected in case["expected"].as_array().unwrap() {assert_eq!(clock.seconds(expected["messageId"].as_str().unwrap(),case["endedAt"].as_i64()),expected["seconds"].as_i64().unwrap(),"original case {case_index}");}
        }
    }
    #[test]
    fn merged_history_keeps_first_thought_and_later_boundary() {
        let mut durable=ThoughtTiming::default();durable.observe(Some("a".into()),1000);durable.observe(Some("a".into()),2000);
        let mut live=ThoughtTiming::default();live.observe(Some("a".into()),2000);live.observe(None,4500);
        durable.merge_tail(&live);assert_eq!(durable.seconds("a",Some(9999)),4);
        assert_eq!(durable.seconds("missing",Some(9999)),0);
    }
}
