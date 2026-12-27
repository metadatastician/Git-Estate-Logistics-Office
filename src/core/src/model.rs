// SPDX-License-Identifier: MPL-2.0
use std::collections::{BTreeMap, BTreeSet};

pub type Result<T> = std::result::Result<T, String>;

#[derive(Debug, Clone)]
pub struct Target {
    pub class: String,
    pub live: bool,
    pub repeatable: bool,
    pub deps: BTreeSet<String>,
}

#[derive(Debug, Clone)]
pub struct Worker {
    pub id: String,
    pub version: String,
    pub domain: String,
    pub class: String,
    pub transport: String,
    pub ready: bool,
    pub slots: usize,
    pub ticks: usize,
    pub cost: usize,
}

#[derive(Debug, Clone)]
pub struct Order {
    pub id: String,
    pub snapshot: String,
    pub until: usize,
    pub wip: usize,
    pub credits: usize,
    pub limit: usize,
    pub fast: bool,
    pub workers: Vec<Worker>,
    pub targets: BTreeMap<String, Target>,
    pub sequence: Vec<String>,
}

fn name(s: &str) -> Result<String> {
    if s.is_empty()
        || s.len() > 48
        || !s.as_bytes()[0].is_ascii_alphanumeric()
        || !s
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"_-.".contains(&c))
    {
        return Err(format!("invalid identifier {s:?}"));
    }
    Ok(s.to_owned())
}
fn count(s: &str, max: usize) -> Result<usize> {
    s.parse::<usize>()
        .ok()
        .filter(|n| (1..=max).contains(n))
        .ok_or_else(|| format!("expected 1..={max}, got {s:?}"))
}
fn choice(s: &str, yes: &str, no: &str) -> Result<bool> {
    if s == yes {
        Ok(true)
    } else if s == no {
        Ok(false)
    } else {
        Err(format!("expected {yes} or {no}"))
    }
}
pub fn parse(input: &str) -> Result<Order> {
    let mut lines = input
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('#'));
    let head: Vec<_> = lines.next().unwrap_or("").split_whitespace().collect();
    let ["order", id, snapshot, until, wip, credits, limit, priority] = head.as_slice() else {
        return Err("expected order header".into());
    };
    let mut o = Order {
        id: name(id)?,
        snapshot: name(snapshot)?,
        until: count(until, 1_000_000)?,
        wip: count(wip, 64)?,
        credits: count(credits, 100_000_000)?,
        limit: count(limit, 1_000_000)?,
        fast: choice(priority, "fast", "cheap")?,
        workers: Vec::new(),
        targets: BTreeMap::new(),
        sequence: Vec::new(),
    };
    let mut edges = 0;
    for line in lines {
        let row: Vec<_> = line.split_whitespace().collect();
        match row.as_slice() {
            ["target", id, class, state, effect, parents] => {
                if o.targets.len() >= 4096 {
                    return Err("target bound".into());
                }
                let mut deps = BTreeSet::new();
                if *parents != "-" {
                    for parent in parents.split(',') {
                        edges += 1;
                        if edges > 16384 || !deps.insert(name(parent)?) {
                            return Err("duplicate edge or edge bound".into());
                        }
                    }
                }
                let t = Target {
                    class: name(class)?,
                    live: choice(state, "live", "archived")?,
                    repeatable: choice(effect, "repeatable", "once")?,
                    deps,
                };
                if o.targets.insert(name(id)?, t).is_some() {
                    return Err("duplicate target".into());
                }
            }
            ["worker", id, version, domain, class, transport, state, slots, ticks, cost] => {
                if o.workers.len() >= 128 || o.workers.iter().any(|w| w.id == *id) {
                    return Err("duplicate worker or worker bound".into());
                }
                choice(transport, "api", "local")?;
                o.workers.push(Worker {
                    id: name(id)?,
                    version: name(version)?,
                    domain: name(domain)?,
                    class: name(class)?,
                    transport: name(transport)?,
                    ready: choice(state, "ready", "offline")?,
                    slots: count(slots, 64)?,
                    ticks: count(ticks, 10000)?,
                    cost: count(cost, 10000)?,
                });
            }
            _ => return Err("unknown record or wrong field count".into()),
        }
    }
    if o.targets.is_empty() || o.workers.is_empty() {
        return Err("empty estate or fleet".into());
    }
    o.workers.sort_by(|a, b| a.id.cmp(&b.id));
    // Stable Kahn traversal. A cycle rejects the whole order before any output.
    let mut degrees = BTreeMap::new();
    let mut next: BTreeMap<&String, Vec<&String>> = BTreeMap::new();
    let mut ready = BTreeSet::new();
    for (id, t) in &o.targets {
        degrees.insert(id, t.deps.len());
        if t.deps.is_empty() {
            ready.insert(id);
        }
        for parent in &t.deps {
            if !o.targets.contains_key(parent) {
                return Err(format!("unknown dependency {parent}"));
            }
            next.entry(parent).or_default().push(id);
        }
    }
    while let Some(id) = ready.pop_first() {
        o.sequence.push(id.clone());
        for &child in next.get(id).into_iter().flatten() {
            let degree = degrees.get_mut(child).ok_or("missing dependency counter")?;
            *degree = degree.checked_sub(1).ok_or("invalid dependency count")?;
            if *degree == 0 {
                ready.insert(child);
            }
        }
    }
    if o.sequence.len() != o.targets.len() {
        return Err("cycle in target graph".into());
    }
    Ok(o)
}
