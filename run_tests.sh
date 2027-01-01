#!/bin/bash
# Runs the independent test groups side by side and prints each result.
cd "$(dirname "$0")" || exit 1
export out=$(mktemp -d); fail=0
names="Races Joining Order Update Crashes Leftovers Off Install Agents InBackground Report Readings Together StaysOpen Requests Budget Passing Overdue Learning NotIdle Pressure Exclusive Snapshot Hook SimSharing SimTight SimMakesWay SimDeadlock SimInJob SimNotes SimHook AndroidSharing AndroidMatching AndroidChoices AndroidTight AndroidRoom AndroidNotes AndroidSessions AndroidTrouble AndroidBesideApple AndroidHook"
# HEAVY_TEST_JOBS limits how many run at once, for small computers.
printf '%s\n' $names | xargs -P "${HEAVY_TEST_JOBS:-40}" -I{} sh -c '/usr/bin/python3 -B test_heavy.py {} >"$out/{}" 2>&1 && touch "$out/{}.ok"'
for n in $names; do
  if [ -e "$out/$n.ok" ]; then echo "PASS $n: $(grep '^Ran' "$out/$n")"
  else fail=1; echo "FAIL $n"; cat "$out/$n"; fi
done
rm -r "$out"
exit $fail
