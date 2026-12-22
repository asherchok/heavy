#!/bin/bash
# Runs the independent test groups side by side and prints each result.
cd "$(dirname "$0")" || exit 1
export out=$(mktemp -d); fail=0
names="Races Joining Order Update Crashes Leftovers Off Install Agents InBackground Report Readings Together StaysOpen Requests Budget Passing Overdue Learning NotIdle Pressure Exclusive Snapshot Hook SimSharing SimTight SimMakesWay SimDeadlock SimInJob SimNotes SimHook"
# HEAVY_TEST_JOBS limits how many run at once, for small computers.
printf '%s\n' $names | xargs -P "${HEAVY_TEST_JOBS:-40}" -I{} sh -c '/usr/bin/python3 -B test_heavy.py {} >"$out/{}" 2>&1 && touch "$out/{}.ok"'
for n in $names; do
  if [ -e "$out/$n.ok" ]; then echo "PASS $n: $(grep '^Ran' "$out/$n")"
  else fail=1; echo "FAIL $n"; cat "$out/$n"; fi
done
# This one keeps every core busy for a few seconds, so it runs alone.
if /usr/bin/python3 -B test_heavy.py BusyProcessor >"$out/busy" 2>&1; then echo "PASS BusyProcessor: $(grep '^Ran' "$out/busy")"
else fail=1; echo "FAIL BusyProcessor"; cat "$out/busy"; fi
rm -r "$out"
exit $fail
