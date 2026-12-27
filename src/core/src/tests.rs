// SPDX-License-Identifier: MPL-2.0
use crate::{
    model::parse,
    plan::{oracle, plan},
    sim::simulate,
};
const PILOT: &str = include_str!("../../../tests/logistics/pilot.glo");
const LARGE: &str = include_str!("../../../tests/logistics/estate-360.glo");

#[test]
fn oracle_grid() -> Result<(), String> {
    let mut cases = 0;
    for mask in 0..32 {
        for fast in [true, false] {
            for repeatable in [true, false] {
                for live in [true, false] {
                    for credits in [1, 3, 50] {
                        let mut o = parse(PILOT)?;
                        o.fast = fast;
                        o.credits = credits;
                        for (i, w) in o.workers.iter_mut().enumerate() {
                            w.ready = mask & (1 << i) != 0;
                        }
                        for t in o.targets.values_mut() {
                            t.live = live;
                            t.repeatable = repeatable;
                        }
                        let p = plan(&o)?;
                        let reference = oracle(&o)?;
                        for (id, b) in p {
                            assert_eq!(b.assignments, reference[&id].assignments);
                            assert_eq!(b.routes, reference[&id].routes);
                            assert_eq!(b.held, b.routes.is_empty());
                            let viable = if live {
                                o.workers
                                    .iter()
                                    .filter(|w| w.ready && w.cost <= credits)
                                    .count()
                                    * (1 + usize::from(repeatable))
                            } else {
                                0
                            };
                            assert_eq!(
                                b.reasons.values().sum::<usize>() + viable,
                                8 * o.workers.len()
                            );
                        }
                        cases += 1;
                    }
                }
            }
        }
    }
    assert_eq!(cases, 768);
    Ok(())
}

#[test]
fn domain_separation_and_priority() -> Result<(), String> {
    let o = parse(PILOT)?;
    let p = plan(&o)?;
    let ids: Vec<_> = p["stage"]
        .routes
        .iter()
        .map(|&i| o.workers[i].id.as_str())
        .collect();
    assert_eq!(ids, ["north", "east", "west"]);
    let mut cheap = o.clone();
    cheap.fast = false;
    assert_eq!(cheap.workers[plan(&cheap)?["stage"].routes[0]].id, "west");
    assert_eq!(p["first"].reasons["non-idempotent-retry"], 4);
    assert_eq!(p["stage"].reasons["direct-write"], 16);
    Ok(())
}

#[test]
fn invalid_orders() -> Result<(), String> {
    for extra in [
        "target stage docs live once -",
        "target x docs live once missing",
        "target x docs live once x",
        "target x docs live maybe -",
        "target x docs live once stage,stage",
        "worker north v4 z docs api ready 1 2 3",
        "target x docs live once - more",
    ] {
        assert!(parse(&format!("{PILOT}\n{extra}")).is_err(), "{extra}");
    }
    assert!(parse(&PILOT.replace("repeatable -", "repeatable collect")).is_err());
    assert!(parse(&PILOT.replace("100 2", "100 0")).is_err());
    assert!(parse(&PILOT.replace("100 2", "100 65")).is_err());
    assert!(plan(&parse(&PILOT.replace("1000 fast", "1 fast"))?).is_err());
    Ok(())
}

#[test]
fn shuffled_inputs_and_joins() -> Result<(), String> {
    let o = parse(PILOT)?;
    let reordered = format!(
        "order pilot snap1 100 2 50 1000 fast\n{}",
        PILOT
            .lines()
            .filter(|l| !l.starts_with("order "))
            .rev()
            .collect::<Vec<_>>()
            .join("\n")
    );
    let other = parse(&reordered)?;
    let a = simulate(&o, &plan(&o)?, None)?;
    let b = simulate(&other, &plan(&other)?, None)?;
    assert_eq!(a.log, b.log);
    assert_eq!(a.delivered, ["stage", "first", "second", "collect"]);
    assert_eq!((a.tick, a.peak, a.spent), (3, 2, 16));
    Ok(())
}

#[test]
fn no_route_and_dependent_hold() -> Result<(), String> {
    for edit in ["archived", "missing"] {
        let s = if edit == "archived" {
            PILOT.replace("stage docs live", "stage docs archived")
        } else {
            PILOT.replace("stage docs live", "stage unknown live")
        };
        let o = parse(&s)?;
        let p = plan(&o)?;
        assert!(p.values().all(|b| b.held));
        let r = simulate(&o, &p, None)?;
        assert!(r.stop.is_some());
        assert_eq!(r.spent, 0);
    }
    Ok(())
}

#[test]
fn loss_freezes_next_wave_and_preserves_inflight_outcomes() -> Result<(), String> {
    let o = parse(PILOT)?;
    for target in ["first", "second"] {
        let r = simulate(&o, &plan(&o)?, Some(&format!("lost:{target}")))?;
        assert_eq!(r.stop, Some(format!("reconcile {target}")));
        assert_eq!(r.delivered.len(), 2);
        assert!(!r.delivered.iter().any(|x| x == "collect" || x == target));
        assert_eq!(
            r.log
                .iter()
                .filter(|l| l.contains("status=unknown"))
                .count(),
            1
        );
        assert!(!r.log.iter().any(|l| l.contains("attempt=2")));
    }
    Ok(())
}

#[test]
fn pre_send_failover_and_bounded_replay() -> Result<(), String> {
    let o = parse(PILOT)?;
    let p = plan(&o)?;
    let r = simulate(&o, &p, Some("down:stage"))?;
    assert!(r.stop.is_none());
    assert!(r
        .log
        .iter()
        .filter(|s| s.contains("worker="))
        .all(|s| s.contains("worker=east@")));
    let busy = simulate(&o, &p, Some("busy:stage"))?;
    assert_eq!(
        busy.log.iter().filter(|s| s.contains("attempt=2")).count(),
        1
    );
    assert_eq!(busy.spent, 20);
    assert_eq!(
        simulate(&o, &p, Some("busy:first"))?.stop.as_deref(),
        Some("quarantine first")
    );
    assert!(simulate(&o, &p, Some("lost:nonexistent")).is_err());
    Ok(())
}

#[test]
fn recall_is_review_in_reverse_delivery_order() -> Result<(), String> {
    let o = parse(PILOT)?;
    let r = simulate(&o, &plan(&o)?, Some("recall:second"))?;
    assert_eq!(
        r.log
            .iter()
            .filter_map(|s| s.strip_prefix("review-compensation "))
            .collect::<Vec<_>>(),
        ["second", "first", "stage"]
    );
    assert_eq!(r.stop.as_deref(), Some("recall second"));
    Ok(())
}

#[test]
fn shared_budget_and_expiry() -> Result<(), String> {
    let mut o = parse(PILOT)?;
    o.credits = 4;
    let r = simulate(&o, &plan(&o)?, None)?;
    assert_eq!(r.spent, 4);
    assert!(r.stop.is_some());
    o.credits = 100;
    o.until = 1;
    let r = simulate(&o, &plan(&o)?, None)?;
    assert_eq!(r.delivered, ["stage"]);
    assert!(r.stop.is_some());
    Ok(())
}

#[test]
fn bounded_360() -> Result<(), String> {
    let mut o = parse(LARGE)?;
    assert!(oracle(&o).is_err());
    let p = plan(&o)?;
    assert_eq!(p.len(), 360);
    let r = simulate(&o, &p, None)?;
    assert_eq!(
        (r.delivered.len(), r.tick, r.spent, r.peak),
        (360, 45, 360, 8)
    );
    assert!(r.stop.is_none());
    o.credits = 100_000;
    let full = simulate(&o, &plan(&o)?, None)?;
    assert_eq!(r.log, full.log);
    o.workers.iter_mut().for_each(|w| w.slots = 2);
    assert_eq!(simulate(&o, &plan(&o)?, None)?.peak, 2);
    Ok(())
}

#[test]
fn oracle_checks_hidden_routes_and_mixed_classes() -> Result<(), String> {
    let s=format!("{PILOT}worker extra v3 z docs local ready 1 4 10\nworker art v1 y art api ready 1 1 1\ntarget cover art live once stage\n");
    let mut o = parse(&s)?;
    for deadline in [1, 2, 3, 4] {
        o.until = deadline;
        let p = plan(&o)?;
        let reference = oracle(&o)?;
        for (id, b) in &p {
            assert_eq!(b.assignments, reference[id].assignments);
            assert_eq!(b.routes, reference[id].routes);
        }
        assert_eq!(p["cover"].assignments[0].count_ones(), 1);
        assert_eq!(p["cover"].assignments[1], 0);
        if deadline == 4 {
            assert_eq!(p["stage"].assignments[0].count_ones(), 5);
            assert_eq!(p["stage"].routes.len(), 3);
        }
    }
    Ok(())
}

#[test]
fn last_worker_bit_and_hard_limit() -> Result<(), String> {
    let mut s = String::from("order x snap 1 1 1 1 fast\ntarget a docs live once -\n");
    for i in 0..127 {
        s.push_str(&format!("worker a{i} v1 a other api ready 1 1 1\n"));
    }
    s.push_str("worker z v1 last docs local ready 1 1 1\n");
    let o = parse(&s)?;
    let p = plan(&o)?;
    assert_eq!(p["a"].assignments, [1u128 << 127, 0]);
    assert_eq!(p["a"].routes, vec![127]);
    s.push_str("worker overflow v1 d docs api ready 1 1 1\n");
    assert!(parse(&s).is_err());
    Ok(())
}
