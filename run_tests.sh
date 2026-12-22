#!/bin/bash
# Runs the independent test groups side by side and prints each result.
cd "$(dirname "$0")" || exit 1
out=$(mktemp -d); fail=0; pids=(); names=(Races Joining Order Update Crashes Leftovers Off Install Report Readings Together StaysOpen Requests Budget Passing Overdue Learning NotIdle Pressure Exclusive Snapshot Hook SimSharing SimTight SimMakesWay SimDeadlock SimInJob SimNotes SimHook)
for n in "${names[@]}"; do
  /usr/bin/python3 -B test_heavy.py "$n" >"$out/$n" 2>&1 & pids+=($!)
done
for i in "${!pids[@]}"; do
  if wait "${pids[$i]}"; then echo "PASS ${names[$i]}: $(grep '^Ran' "$out/${names[$i]}")"
  else fail=1; echo "FAIL ${names[$i]}"; cat "$out/${names[$i]}"; fi
done
# This one keeps every core busy for a few seconds, so it runs alone.
if /usr/bin/python3 -B test_heavy.py BusyProcessor >"$out/busy" 2>&1; then echo "PASS BusyProcessor: $(grep '^Ran' "$out/busy")"
else fail=1; echo "FAIL BusyProcessor"; cat "$out/busy"; fi
rm -r "$out"
exit $fail
