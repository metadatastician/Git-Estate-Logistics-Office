#!/usr/bin/env bash
# SPDX-License-Identifier: MPL-2.0
set -euo pipefail
cd "$(dirname "$0")/../.."
manifest=src/core/Cargo.toml
cargo test --locked --offline --manifest-path "$manifest"
cargo build --locked --offline --manifest-path "$manifest"
cli="${CARGO_TARGET_DIR:-src/core/target}/debug/git-logistics"
pilot=tests/logistics/pilot.glo
"$cli" inventory < "$pilot"
"$cli" oracle < "$pilot"
"$cli" explain < "$pilot"
"$cli" dag --fan-in < "$pilot" | grep -Fx 'collect --fan-in first,second'
"$cli" dag --fan-out < "$pilot" | grep -Fx 'stage --fan-out first,second'
"$cli" simulate < tests/logistics/estate-360.glo | grep -Fx 'delivered=360 tick=45 peak=8 spent=360 outcome=complete'
rc=0
result=$("$cli" simulate lost:first < "$pilot") || rc=$?
test "$rc" = 3
grep -F 'outcome=reconcile first' <<< "$result"
rc=0
"$cli" dispatch < "$pilot" || rc=$?
test "$rc" = 2
