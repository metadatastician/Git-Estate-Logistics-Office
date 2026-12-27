// SPDX-License-Identifier: MPL-2.0
#![forbid(unsafe_code)]
mod model;
mod plan;
mod sim;
#[cfg(test)]
mod tests;

use model::{parse, Result};
use std::io::Read;

const USAGE:&str="git-logistics inventory|plan|explain|oracle|dag --fan-in|dag --fan-out|simulate [lost:ID|busy:ID|down:ID|recall:ID] < order.glo";

fn run() -> Result<bool> {
    let args: Vec<_> = std::env::args().skip(1).collect();
    let args: Vec<_> = args.iter().map(String::as_str).collect();
    match args.as_slice() {
        ["--help"] => {
            println!("{USAGE}");
            return Ok(true);
        }
        ["--version"] => {
            println!("git-logistics {}", env!("CARGO_PKG_VERSION"));
            return Ok(true);
        }
        ["dag", "--fan-in" | "--fan-out"]
        | ["plan" | "explain" | "inventory" | "oracle" | "simulate"]
        | ["simulate", _] => {}
        _ => return Err(USAGE.into()),
    }
    let mut input = String::new();
    std::io::stdin()
        .take(1_048_577)
        .read_to_string(&mut input)
        .map_err(|e| e.to_string())?;
    if input.len() > 1_048_576 {
        return Err("input exceeds 1 MiB".into());
    }
    let o = parse(&input)?;
    let header = format!(
        "simulation-only order={} snapshot={} targets={} workers={}",
        o.id,
        o.snapshot,
        o.sequence.len(),
        o.workers.len()
    );
    match args[0] {
        "inventory" => {
            println!("{header}");
            for w in &o.workers {
                println!(
                    "{}@{} class={} domain={} ready={} slots={}",
                    w.id, w.version, w.class, w.domain, w.ready, w.slots
                );
            }
        }
        "dag" => {
            println!("{header}");
            for id in &o.sequence {
                let ids: Vec<_> = if args[1] == "--fan-in" {
                    o.targets[id].deps.iter().cloned().collect()
                } else {
                    o.targets
                        .iter()
                        .filter(|(_, t)| t.deps.contains(id))
                        .map(|(k, _)| k.clone())
                        .collect()
                };
                println!("{} {} {}", id, args[1], ids.join(","));
            }
        }
        "simulate" => {
            let p = plan::plan(&o)?;
            let r = sim::simulate(&o, &p, args.get(1).copied())?;
            println!("{header}");
            for event in &r.log {
                println!("{event}");
            }
            println!(
                "delivered={} tick={} peak={} spent={} outcome={}",
                r.delivered.len(),
                r.tick,
                r.peak,
                r.spent,
                r.stop.as_deref().unwrap_or("complete")
            );
            return Ok(r.stop.is_none());
        }
        _ => {
            let p = plan::plan(&o)?;
            if args[0] == "oracle" {
                let expected = plan::oracle(&o)?;
                if p.iter().any(|(k, b)| {
                    b.assignments != expected[k].assignments || b.routes != expected[k].routes
                }) {
                    return Err("differential mismatch".into());
                }
                println!("oracle-agrees");
            }
            println!("{header}");
            for id in &o.sequence {
                let b = &p[id];
                if b.held {
                    println!("{id} HOLD");
                } else {
                    let routes: Vec<_> = b
                        .routes
                        .iter()
                        .map(|&i| {
                            let w = &o.workers[i];
                            format!("{}@{}/{}/pr/{}", w.id, w.version, w.domain, w.transport)
                        })
                        .collect();
                    println!(
                        "{} {} retry={} stop=quarantine",
                        id,
                        routes.join(" > "),
                        u8::from(o.targets[id].repeatable)
                    );
                }
                if args[0] == "explain" {
                    println!("  exclusions={:?}", b.reasons);
                }
            }
            return Ok(!p.values().any(|b| b.held));
        }
    }
    Ok(true)
}
fn main() {
    match run() {
        Ok(true) => {}
        Ok(false) => std::process::exit(3),
        Err(msg) => {
            eprintln!("error: {msg}");
            std::process::exit(2)
        }
    }
}
