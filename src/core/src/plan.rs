// SPDX-License-Identifier: MPL-2.0
use crate::model::{Order, Result, Target, Worker};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Debug)]
pub struct Bundle {
    pub routes: Vec<usize>,
    // One bit per worker, keyed by the stable worker index. Only PR mode
    // and each worker's declared transport can survive. No product is stored.
    pub assignments: [u128; 2],
    pub reasons: BTreeMap<&'static str, usize>,
    pub held: bool,
}
pub type Plan = BTreeMap<String, Bundle>;

fn reject(reasons: &mut BTreeMap<&'static str, usize>, reason: &'static str, n: usize) {
    if n > 0 {
        *reasons.entry(reason).or_default() += n;
    }
}

// Feasibility precedes scoring. A more expensive route in another failure
// domain may be the only viable fallback. Never dominate it away.
fn rank(o: &Order, candidates: &[usize]) -> Vec<usize> {
    let mut frontier: Vec<_> = candidates
        .iter()
        .copied()
        .filter(|&i| {
            let a = &o.workers[i];
            !candidates.iter().any(|&j| {
                let b = &o.workers[j];
                a.domain == b.domain
                    && a.transport == b.transport
                    && b.cost <= a.cost
                    && b.ticks <= a.ticks
                    && b.slots >= a.slots
                    && (b.cost < a.cost || b.ticks < a.ticks || b.slots > a.slots)
            })
        })
        .collect();
    frontier.sort_by_key(|&i| {
        let w = &o.workers[i];
        let (x, y) = if o.fast {
            (w.ticks, w.cost)
        } else {
            (w.cost, w.ticks)
        };
        (x, y, std::cmp::Reverse(w.slots), i)
    });
    let mut seen = BTreeSet::new();
    frontier.retain(|&i| seen.insert(&o.workers[i].domain));
    frontier.truncate(3);
    frontier
}

pub fn eligible(t: &Target, w: &Worker, now: usize, credits: usize, until: usize) -> bool {
    t.live
        && w.ready
        && w.class == t.class
        && w.cost <= credits
        && now < until
        && w.ticks <= until - now
}

pub fn plan(o: &Order) -> Result<Plan> {
    let mut by_class: BTreeMap<&str, Vec<usize>> = BTreeMap::new();
    for (i, w) in o.workers.iter().enumerate() {
        by_class.entry(&w.class).or_default().push(i);
    }
    let mut plans: Plan = BTreeMap::new();
    let mut examined = 0;
    for id in &o.sequence {
        let t = &o.targets[id];
        let pool = by_class
            .get(t.class.as_str())
            .map(Vec::as_slice)
            .unwrap_or_default();
        let mut reasons = BTreeMap::new();
        let mut candidates = Vec::new();
        // For each worker: {direct, PR} x {api, local} x {single, retry}.
        // Record counts for entire forbidden regions without expanding them.
        if !t.live {
            reject(&mut reasons, "archived", o.workers.len() * 8);
        } else {
            reject(
                &mut reasons,
                "wrong-class",
                (o.workers.len() - pool.len()) * 8,
            );
            for &i in pool {
                examined += 1;
                if examined > o.limit {
                    return Err("search bound exceeded, no partial plan".into());
                }
                let w = &o.workers[i];
                if !w.ready {
                    reject(&mut reasons, "offline", 8);
                    continue;
                }
                reject(&mut reasons, "direct-write", 4);
                reject(&mut reasons, "unsupported-transport", 2);
                if !t.repeatable {
                    reject(&mut reasons, "non-idempotent-retry", 1);
                }
                let count = if t.repeatable { 2 } else { 1 };
                if w.cost > o.credits {
                    reject(&mut reasons, "credits", count);
                } else if w.ticks > o.until {
                    reject(&mut reasons, "stale", count);
                } else {
                    candidates.push(i);
                }
            }
        }
        let mut assignments = [0u128; 2];
        for &i in &candidates {
            assignments[0] |= 1u128 << i;
            if t.repeatable {
                assignments[1] |= 1u128 << i;
            }
        }
        let routes = rank(o, &candidates);
        let held = routes.is_empty() || t.deps.iter().any(|d| plans[d].held);
        plans.insert(
            id.clone(),
            Bundle {
                routes,
                reasons,
                held,
                assignments,
            },
        );
    }
    Ok(plans)
}

// Deliberately independent M1 reference. Materialise every axis only on
// tiny estates, then sort by the explicit preference tuple and deduplicate.
pub struct Reference {
    pub assignments: [u128; 2],
    pub routes: Vec<usize>,
}
pub fn oracle(o: &Order) -> Result<BTreeMap<String, Reference>> {
    if o.targets.len() > 5 || o.workers.len() > 8 {
        return Err("oracle bound: 5 targets and 8 workers".into());
    }
    let mut result = BTreeMap::new();
    for (id, t) in &o.targets {
        let mut all = Vec::new();
        let mut assignments = [0u128; 2];
        for (i, w) in o.workers.iter().enumerate() {
            for mode in ["direct", "pr"] {
                for transport in ["api", "local"] {
                    for retry in [false, true] {
                        if mode == "pr"
                            && transport == w.transport
                            && (!retry || t.repeatable)
                            && t.live
                            && t.class == w.class
                            && w.ready
                            && w.cost <= o.credits
                            && w.ticks <= o.until
                        {
                            assignments[usize::from(retry)] |= 1u128 << i;
                            let key = if o.fast {
                                (w.ticks, w.cost)
                            } else {
                                (w.cost, w.ticks)
                            };
                            all.push((key, 64 - w.slots, &w.id, i));
                        }
                    }
                }
            }
        }
        all.sort();
        let mut routes: Vec<usize> = Vec::new();
        for (_, _, _, i) in all {
            if !routes
                .iter()
                .any(|&j| o.workers[j].domain == o.workers[i].domain)
            {
                routes.push(i);
            }
            if routes.len() == 3 {
                break;
            }
        }
        result.insert(
            id.clone(),
            Reference {
                routes,
                assignments,
            },
        );
    }
    Ok(result)
}
