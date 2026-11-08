//! Exact controller port of patched common 0.11.1 agent-ui/react.js.
//! All time is injected. A write callback returns its measured synchronous cost;
//! callers schedule the returned deadline, or call tick once it becomes due.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ScheduledTick {
    pub id: u64,
    pub deadline_ms: f64,
    pub delay_ms: f64,
}
#[derive(Clone, Debug)]
pub struct PacerEffect {
    /// Clock after the synchronous write (input clock + measured write cost).
    pub now_ms: f64,
    pub scheduled: Option<ScheduledTick>,
    pub cancelled: Option<u64>,
    pub drained_at: Option<f64>,
}
impl PacerEffect {
    fn new(now_ms: f64) -> Self {
        Self {
            now_ms,
            scheduled: None,
            cancelled: None,
            drained_at: None,
        }
    }
}
#[derive(Clone, Debug)]
pub struct StreamTextPacer {
    pending: Vec<u16>,
    scheduled: Option<ScheduledTick>,
    disposed: bool,
    next_id: u64,
    velocity: f64,
    acceleration: f64,
    credit: f64,
    last_step: f64,
    last_write: f64,
    render_cost: f64,
}
impl StreamTextPacer {
    pub fn new(now_ms: f64) -> Self {
        Self {
            pending: Vec::new(),
            scheduled: None,
            disposed: false,
            next_id: 1,
            velocity: 1.,
            acceleration: 0.,
            credit: 0.,
            last_step: now_ms,
            last_write: f64::NEG_INFINITY,
            render_cost: 0.,
        }
    }
    pub fn pending_units(&self) -> usize {
        self.pending.len()
    }
    pub fn scheduled(&self) -> Option<ScheduledTick> {
        self.scheduled
    }
    pub fn disposed(&self) -> bool {
        self.disposed
    }
    /// UTF-8 frontend. Each emitted slice ends on a complete surrogate pair.
    pub fn enqueue(
        &mut self,
        text: &str,
        now_ms: f64,
        mut write: impl FnMut(&str) -> f64,
    ) -> PacerEffect {
        let units: Vec<_> = text.encode_utf16().collect();
        self.enqueue_utf16(&units, now_ms, |units| {
            write(&String::from_utf16_lossy(units))
        })
    }
    pub fn tick(&mut self, now_ms: f64, mut write: impl FnMut(&str) -> f64) -> PacerEffect {
        self.tick_utf16(now_ms, |units| write(&String::from_utf16_lossy(units)))
    }
    pub fn flush(&mut self, now_ms: f64, mut write: impl FnMut(&str) -> f64) -> PacerEffect {
        self.flush_utf16(now_ms, |units| write(&String::from_utf16_lossy(units)))
    }
    /// Raw UTF-16 frontend also represents JavaScript's lone-surrogate input.
    /// Native UTF-8 callers should normally use enqueue/tick/flush above.
    pub fn enqueue_utf16(
        &mut self,
        text: &[u16],
        now_ms: f64,
        mut write: impl FnMut(&[u16]) -> f64,
    ) -> PacerEffect {
        let mut effect = PacerEffect::new(now_ms);
        if self.disposed || text.is_empty() {
            return effect;
        }
        if self.pending.is_empty() {
            self.last_step = now_ms;
            self.credit = 0.;
            if now_ms - self.last_write > 100. {
                self.velocity = 1.;
                self.acceleration = 0.;
            }
        }
        self.pending.extend_from_slice(text);
        if self.scheduled.is_none() && now_ms - self.last_write >= 16. {
            self.emit(16.min(self.pending.len()), &mut effect, &mut write);
        }
        self.request_tick(&mut effect);
        effect
    }
    pub fn tick_utf16(&mut self, now_ms: f64, mut write: impl FnMut(&[u16]) -> f64) -> PacerEffect {
        self.scheduled = None;
        let mut effect = PacerEffect::new(now_ms);
        if self.disposed || self.pending.is_empty() {
            return effect;
        }
        let mut elapsed = (now_ms - self.last_step).max(0.);
        self.last_step = now_ms;
        while elapsed > 0. {
            let dt = elapsed.min(4.);
            let target_velocity = ((self.pending.len() as f64 - self.credit) / 64.).max(0.25);
            let desired_acceleration = ((target_velocity - self.velocity) / 48.).clamp(-0.24, 0.24);
            let previous_acceleration = self.acceleration;
            self.acceleration +=
                (desired_acceleration - self.acceleration).clamp(-0.002 * dt, 0.002 * dt);
            let previous_velocity = self.velocity;
            self.velocity =
                (self.velocity + (previous_acceleration + self.acceleration) * dt / 2.).max(0.);
            self.credit += (previous_velocity + self.velocity) * dt / 2.;
            elapsed -= dt;
        }
        let count = self.pending.len().min(self.credit.floor() as usize);
        if count > 0 {
            let before = self.pending.len();
            self.emit(count, &mut effect, &mut write);
            self.credit = (self.credit - (before - self.pending.len()) as f64).max(0.);
        }
        self.request_tick(&mut effect);
        effect
    }
    pub fn flush_utf16(
        &mut self,
        now_ms: f64,
        mut write: impl FnMut(&[u16]) -> f64,
    ) -> PacerEffect {
        let mut effect = PacerEffect::new(now_ms);
        effect.cancelled = self.scheduled.take().map(|v| v.id);
        if !self.pending.is_empty() && !self.disposed {
            self.emit(self.pending.len(), &mut effect, &mut write);
        }
        effect
    }
    pub fn dispose(&mut self, now_ms: f64) -> PacerEffect {
        let mut effect = PacerEffect::new(now_ms);
        effect.cancelled = self.scheduled.take().map(|v| v.id);
        self.pending.clear();
        self.disposed = true;
        effect
    }
    fn emit(
        &mut self,
        mut count: usize,
        effect: &mut PacerEffect,
        write: &mut impl FnMut(&[u16]) -> f64,
    ) {
        if count < self.pending.len() && (0xd800..=0xdbff).contains(&self.pending[count - 1]) {
            count += 1;
        }
        let text: Vec<_> = self.pending.drain(..count).collect();
        let elapsed = write(&text);
        self.render_cost = self.render_cost * 0.75 + elapsed * 0.25;
        effect.now_ms += elapsed;
        self.last_write = effect.now_ms;
        if self.pending.is_empty() {
            effect.drained_at = Some(effect.now_ms);
        }
    }
    fn request_tick(&mut self, effect: &mut PacerEffect) {
        if self.disposed || self.scheduled.is_some() || self.pending.is_empty() {
            return;
        }
        let interval = (self.render_cost * 2.).clamp(16., 32.);
        let tick = ScheduledTick {
            id: self.next_id,
            deadline_ms: effect.now_ms + interval,
            delay_ms: interval,
        };
        self.next_id += 1;
        self.scheduled = Some(tick);
        effect.scheduled = Some(tick);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};
    struct OracleRun {
        pacer: StreamTextPacer,
        clock: f64,
        costs: Vec<f64>,
        write_index: usize,
        writes: Vec<Value>,
        events: Vec<Value>,
        tasks: Vec<ScheduledTick>,
    }
    impl OracleRun {
        fn new(costs: Vec<f64>) -> Self {
            Self {
                pacer: StreamTextPacer::new(0.),
                clock: 0.,
                costs,
                write_index: 0,
                writes: vec![],
                events: vec![],
                tasks: vec![],
            }
        }
        fn step(&mut self, op: &str, text: &[u16]) {
            let at = self.clock;
            let writes = &mut self.writes;
            let index = &mut self.write_index;
            let costs = &self.costs;
            let write = |units: &[u16]| {
                writes.push(json!({"at":at,"units":units}));
                let cost = costs[*index % costs.len()];
                *index += 1;
                cost
            };
            let effect = match op {
                "enqueue" => self.pacer.enqueue_utf16(text, at, write),
                "tick" => self.pacer.tick_utf16(at, write),
                "flush" => self.pacer.flush_utf16(at, write),
                "dispose" => self.pacer.dispose(at),
                _ => panic!("unknown operation"),
            };
            if let Some(id) = effect.cancelled {
                self.tasks.retain(|t| t.id != id);
                self.events.push(json!({"kind":"cancel","id":id,"at":at}));
            }
            if let Some(at) = effect.drained_at {
                self.events.push(json!({"kind":"drain","at":at}));
            }
            self.clock = effect.now_ms;
            if let Some(t) = effect.scheduled {
                self.tasks.push(t);
                self.events.push(json!({"kind":"schedule","id":t.id,"at":self.clock,"delay":t.delay_ms,"deadline":t.deadline_ms}));
            }
        }
        fn advance(&mut self, to: f64) {
            let mut guard = 0;
            loop {
                self.tasks.sort_by(|a, b| {
                    a.deadline_ms
                        .total_cmp(&b.deadline_ms)
                        .then(a.id.cmp(&b.id))
                });
                let Some(t) = self.tasks.first().copied().filter(|t| t.deadline_ms <= to) else {
                    break;
                };
                self.tasks.remove(0);
                self.clock = self.clock.max(t.deadline_ms);
                self.step("tick", &[]);
                guard += 1;
                assert!(guard < 10000);
            }
            self.clock = self.clock.max(to);
        }
    }
    fn equivalent(a: &Value, b: &Value) -> bool {
        match (a, b) {
            (Value::Number(a), Value::Number(b)) => {
                (a.as_f64().unwrap() - b.as_f64().unwrap()).abs() < 1e-8
            }
            (Value::Array(a), Value::Array(b)) => {
                a.len() == b.len() && a.iter().zip(b).all(|(a, b)| equivalent(a, b))
            }
            (Value::Object(a), Value::Object(b)) => {
                a.len() == b.len()
                    && a.iter()
                        .all(|(k, v)| b.get(k).is_some_and(|b| equivalent(v, b)))
            }
            _ => a == b,
        }
    }
    #[::core::prelude::v1::test]
    fn exact_original_controller_schedules_and_utf16_writes() {
        let fixture: Value = serde_json::from_str(include_str!(
            "../../../../fixtures/stream-pacer-oracle.json"
        ))
        .unwrap();
        for scenario in fixture["scenarios"].as_array().unwrap() {
            let mut run = OracleRun::new(
                scenario["costs"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|v| v.as_f64().unwrap())
                    .collect(),
            );
            for action in scenario["actions"].as_array().unwrap() {
                let op = action["op"].as_str().unwrap();
                match op {
                    "advance" => run.advance(action["to"].as_f64().unwrap()),
                    "stall" => run.clock += action["ms"].as_f64().unwrap(),
                    "drain" => {
                        let mut guard = 0;
                        while !run.tasks.is_empty() {
                            let next = run
                                .tasks
                                .iter()
                                .map(|t| t.deadline_ms)
                                .min_by(f64::total_cmp)
                                .unwrap();
                            run.advance(next);
                            guard += 1;
                            assert!(guard < 10000);
                        }
                    }
                    _ => {
                        let units = action["units"]
                            .as_array()
                            .map(|a| {
                                a.iter()
                                    .map(|v| v.as_u64().unwrap() as u16)
                                    .collect::<Vec<_>>()
                            })
                            .unwrap_or_else(|| {
                                action["text"]
                                    .as_str()
                                    .unwrap_or("")
                                    .encode_utf16()
                                    .collect()
                            });
                        run.step(op, &units);
                    }
                }
            }
            assert!(
                equivalent(&json!(run.writes), &scenario["writes"]),
                "write sequence: {}",
                scenario["name"]
            );
            assert!(
                equivalent(&json!(run.events), &scenario["events"]),
                "timer/cancel/drain sequence: {}\nactual {}\nexpected {}",
                scenario["name"],
                json!(run.events),
                scenario["events"]
            );
            assert!(
                (run.clock - scenario["clock"].as_f64().unwrap()).abs() < 1e-8,
                "final clock: {}",
                scenario["name"]
            );
            let pending: Vec<_> = run
                .tasks
                .iter()
                .map(|t| json!({"id":t.id,"deadline":t.deadline_ms}))
                .collect();
            assert!(
                equivalent(&json!(pending), &scenario["pendingTimers"]),
                "pending timers: {}",
                scenario["name"]
            );
        }
    }
}
