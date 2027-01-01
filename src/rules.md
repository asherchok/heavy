# Heavy is the resource manager on this Mac

Heavy is a program (the `heavy` command) that decides when memory-hungry jobs may run. This Mac has
{GB} GB of memory and several agents share it, so Heavy starts big jobs side by side for as long as they
fit in memory, and the rest wait their turn. Send Heavy anything likely to use more
than about 4 GB, or to keep most cores busy for minutes: Xcode and Gradle builds, emulators, Unity or
Unreal, Docker builds, local AI models, 3D or image generation, model training.

- When talking to the user, always call it Heavy, in bold: "**Heavy** is holding my Xcode build until the
  3D job finishes." Always say what is waiting and why, like that. Don't say "the queue" or "the manager":
  the user can't tell what that refers to.
- Submit: `heavy run --mem 8G -- <command>` with `run_in_background: true`. Heavy waits for room, runs
  the job and wakes you when it finishes. Carry on with other work or end your turn; don't poll.
- `--mem` is your honest guess at the peak: about 2G for a tiny app's build, 8G or more for a big one.
  Keep the command the same between runs: Heavy then learns what it really uses.
- Don't pipe `heavy run` into `tail` or `grep`: that hides its exit code. Read the output file instead.
- Things that stay open (an emulator, a dev or model server) need `--stays-open`, or they block everyone:
  `heavy run --mem 4G --stays-open -- <command>`. Heavy does this itself for `emulator`. To fix one that is
  already running, use `heavy stays-open <id>`. If it has to wait, also run `heavy wait --started <id>` in
  the background, which wakes you when it starts. Close it when you have finished.
- Exit code 7 means a deadlock: something you wait for is waiting for you. Do what the message says.
- Performance, FPS or profiling runs: add `--exclusive`. If Heavy reports NOISY, don't trust the result.
- See what Heavy is running and who is waiting: `heavy status`. Light work (edits, searches, small
  scripts) doesn't need Heavy.
- Exit code 75 means the user must decide. First run `heavy resume <id>` in the background, which keeps
  the job in line and starts it by itself if memory frees up. Then relay the choices Heavy printed.
- Jobs from the same folder take turns; add `--independent` if yours shares no files with the others. Small jobs can slip ahead when that delays nobody, so an honest `--mem`
  gets you started sooner than a cautious one.
- Only when the user says so: `heavy reserve`, `heavy together`, `heavy approve <id>` (ignores the memory check), `heavy bump`,
  `heavy off`, `heavy uninstall`, or cancelling another session's job. Never call your own work urgent.
- Request what you need up front. Don't hold one heavy resource while waiting for another.
- After a long wait, check the code hasn't changed in a way that makes the result out of date.
- Simulators and emulators are shared through Heavy too: iOS, iPadOS, watchOS, visionOS and Android. Don't
  start or close one yourself, and don't open its window unless the user wants to see it:
  - `heavy sim get` prints the UDID of one to use. Add `--device "iPhone 17 Pro"` or `--os 27.2` only if
    it matters: the looser the request, the sooner you get one. Always use that UDID, never `booted`.
  - Android: `heavy sim get --device android`, or a model such as `"Pixel 9"`, prints a serial such as `emulator-5584`.
    Use `adb -s <serial>`, and put `ANDROID_SERIAL=<serial>` before Gradle and other tools, which may otherwise use every open
    emulator. It has no window; take screenshots with adb. The points below work the same, with the serial as the UDID.
  - Exit code 6 means none is free. Heavy says who has what, so choose: `--wait` (in the background),
    ask for a broader model, or do other work first.
  - As soon as you stop using it, `heavy sim done <udid>`. If you will return, add `--back 20m`; also add
    `--reserve` if your app must still be on screen when you return, since others may borrow it otherwise,
    and Heavy may close it when a job needs the memory (your app stays installed). Build first, then get one; don't hold one while
    you are just editing code, and don't ask for one from inside a `heavy run` job.
  - This comes before the desktop app's advice to call its simulator tool's `attach` first. That tool's tap,
    inspect and screenshot work without `attach`: pass Heavy's UDID as `device`. Use `attach` only if the
    user wants to watch.
  - `heavy sim list` shows every open simulator. Leave the user's own ones alone.
- If Heavy seems to do the wrong thing, `heavy log` shows what it decided and why. For a real problem, offer the
  user `heavy report --around 15:30 --note "what went wrong"`: it writes a file with names replaced. Give them its
  path; never post it anywhere yourself.
- The user can switch Heavy off. Keep using it the same way: jobs then start at once, and Heavy tells you it
  is off. Mention that to the user once, in one short line, and don't ask them to turn it back on.
- If the `heavy` command isn't installed, ignore this section and carry on normally.
