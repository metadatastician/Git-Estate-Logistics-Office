// SPDX-License-Identifier: MPL-2.0
use crate::model::{Order, Result};
use crate::plan::{eligible, Plan};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Debug, Default)]
pub struct Report {
    pub log: Vec<String>,
    pub tick: usize,
    pub spent: usize,
    pub peak: usize,
    pub delivered: Vec<String>,
    pub stop: Option<String>,
}

// Whole waves complete at a barrier. No worker slot carries into the next
// wave. A missing acknowledgement freezes the next wave, including siblings.
pub fn simulate(o: &Order, plan: &Plan, fault: Option<&str>) -> Result<Report> {
    let mut r = Report::default();
    let mut pending = match fault {
        None => None,
        Some(f) => match f.split_once(':') {
            Some((kind @ ("lost" | "down" | "busy" | "recall"), id))
                if o.targets.contains_key(id) =>
            {
                Some((kind, id))
            }
            _ => return Err("expected lost|down|busy|recall followed by :TARGET".into()),
        },
    };
    let mut dead = BTreeSet::new();
    let mut completed = BTreeSet::new();
    let mut attempts = BTreeMap::new();
    let mut q: Vec<_> = o.sequence.iter().collect();
    while !q.is_empty() && r.stop.is_none() {
        let mut used = vec![0; o.workers.len()];
        let mut wave = Vec::new();
        let mut duration = 0;
        let mut refusal = "no-admissible-route";
        for &id in &q {
            let t = &o.targets[id];
            if !t.deps.iter().all(|d| completed.contains(d)) {
                continue;
            }
            let bundle = &plan[id];
            if bundle.held {
                continue;
            }
            if pending == Some(("down", id.as_str())) {
                let domain = &o.workers[bundle.routes[0]].domain;
                dead.insert(domain);
                pending = None;
                r.log.push(format!(
                    "t={} domain={} withdrawn before-send",
                    r.tick, domain
                ));
            }
            // Revalidate at admission, including the shared budget already reserved
            // by earlier members of this same wave. Capacity waits are not outages.
            let Some(&idx) = bundle.routes.iter().find(|&&i| {
                let w = &o.workers[i];
                !dead.contains(&w.domain) && eligible(t, w, r.tick, o.credits - r.spent, o.until)
            }) else {
                refusal = "domain-expiry-or-credits";
                continue;
            };
            let w = &o.workers[idx];
            if used[idx] >= w.slots {
                continue;
            }
            used[idx] += 1;
            r.spent += w.cost;
            duration = duration.max(w.ticks);
            let attempt = attempts.entry(id).or_insert(0usize);
            *attempt += 1;
            let effect = match pending {
                Some((kind, target)) if target == id => {
                    pending = None;
                    kind
                }
                _ => "ok",
            };
            wave.push((id, idx, *attempt, effect));
            if wave.len() == o.wip {
                break;
            }
        }
        if wave.is_empty() {
            r.stop = Some(refusal.into());
            break;
        }
        r.peak = r.peak.max(wave.len());
        r.tick += duration;
        for (id, idx, attempt, effect) in wave {
            let w = &o.workers[idx];
            let result = match effect {
                "lost" => {
                    r.stop = Some(format!("reconcile {id}"));
                    "unknown"
                }
                "busy" if o.targets[id].repeatable && attempt == 1 => "rejected-retry-once",
                "busy" => {
                    r.stop = Some(format!("quarantine {id}"));
                    "rejected-stop"
                }
                _ => {
                    completed.insert(id.clone());
                    r.delivered.push(id.clone());
                    if effect == "recall" {
                        r.stop = Some(format!("recall {id}"));
                    }
                    "delivered"
                }
            };
            r.log.push(format!(
                "t={} effect={}/{}/{} attempt={} worker={}@{} status={}",
                r.tick, o.id, o.snapshot, id, attempt, w.id, w.version, result
            ));
        }
        q.retain(|id| !completed.contains(*id));
    }
    if let Some((kind, id)) = pending {
        r.log.push(format!("fault-unreached {kind}:{id}"));
    }
    if r.stop.is_some() {
        // Compensating actions require separate approval. Never recall an
        // uncertain outcome or pretend that a delivered effect was undone.
        for id in r.delivered.iter().rev() {
            r.log.push(format!("review-compensation {id}"));
        }
        for id in q {
            r.log.push(format!("unresolved {id}"));
        }
    }
    Ok(r)
}
