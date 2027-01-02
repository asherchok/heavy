#!/bin/bash
# Runs the independent test groups side by side and prints each result.
cd "$(dirname "$0")" || exit 1
export out=$(mktemp -d) py=/usr/bin/python3; fail=0
case "$(uname -s)" in MINGW*|MSYS*) # Git Bash, on Windows
  export py=python PYTHONUTF8=1
  "$py" -B -c 'import test_heavy; test_heavy.compiled()' || exit 1 # once, before the groups all need it
  echo "PowerShell's first start, which is slow on GitHub's computers:"
  time powershell -NoProfile -Command exit ;;
esac
names="Races Joining Order Update Crashes Leftovers Off Install WindowsInstall Agents InBackground WindowsBasics Report Readings Together StaysOpen Requests Budget Passing Overdue Learning NotIdle Pressure Exclusive Snapshot PowerShellHook Hook SimSharing SimTight SimMakesWay SimDeadlock SimInJob SimNotes SimHook AndroidSharing AndroidMatching AndroidChoices AndroidTight AndroidRoom AndroidNotes AndroidSessions AndroidTrouble AndroidBesideApple AndroidHook"
# HEAVY_TEST_JOBS limits how many run at once, for small computers.
printf '%s\n' $names | xargs -P "${HEAVY_TEST_JOBS:-40}" -I{} sh -c '"$py" -B test_heavy.py {} >"$out/{}" 2>&1 && touch "$out/{}.ok"'
for n in $names; do
  if [ -e "$out/$n.ok" ]; then echo "PASS $n: $(grep '^Ran' "$out/$n")"
  else fail=1; echo "FAIL $n"; cat "$out/$n"; fi
done
rm -r "$out"
exit $fail
