<p align="center"><img src="app-macos/Resources/Chunky.png" width="220" alt="Chunky, a very round cat"></p>

# Heavy

Heavy is a resource manager for computers that run many AI coding sessions at once. It decides when
memory-hungry jobs may run, so several Claude Code sessions can build apps, games and containers
side by side without the computer running out of memory.

Sessions send big jobs to Heavy. It starts one when there is clearly room, runs a few together when
they fit, and keeps the rest in line.

**Status:** early. On the Mac it has been stress tested on one 36 GB Apple silicon computer. On Linux it
passes the same tests but is new. Windows isn't supported yet.

## What it does

- **Checks real memory** before starting a job, and keeps a safety margin.
- **Runs up to three jobs together** when they clearly fit. Performance tests can ask to run alone.
- **Keeps the line fair.** Small jobs may slip ahead, but not forever: after 10 minutes, a big job that
  could fit goes next.
- **Learns from earlier runs** of the same command, in case an estimate was too low or too high.
- **Shares iOS, iPadOS, watchOS and visionOS simulators** between sessions, on a Mac.
- **Spots deadlocks**, jobs that outgrow their estimate, and repeated crashes.
- **Explains itself.** `heavy log` shows what it decided and why.
- **Asks you** when a job can't fit, instead of guessing.

There is no background service. Heavy keeps its records in `~/.heavy` and doesn't send them
anywhere. The Mac app asks GitHub once a day whether there is a newer version; you can turn that off in its
settings.

## Install

You need a Mac or Linux, and [Claude Code](https://claude.com/claude-code). The same command updates it later.

```bash
curl -fsSL https://github.com/asherchok/heavy/releases/latest/download/get.sh | sh
```

This downloads the latest release, checks that it arrived intact, and then:

- puts the `heavy` command in `~/.local/bin`, and on a Mac, Heavy.app in Applications
- adds a section to `~/.claude/CLAUDE.md` that tells sessions how to use it
- adds a hook to `~/.claude/settings.json` that sends known heavy commands through Heavy

It changes only its own parts of those files and keeps copies of the originals in `~/.heavy/backups`.
Restart open sessions afterwards. `heavy uninstall` takes it all out again.

The Mac app shows memory, running and waiting jobs, and simulators. It needs macOS 14 or later.
You can also get just the app: download [Heavy.dmg](https://github.com/asherchok/heavy/releases/latest/download/Heavy.dmg),
drag it to Applications, and it offers to set up the rest. Apple has notarized it.

### Build it yourself

You need [Rust](https://rustup.rs).

```bash
./install.sh
```

The Mac app also needs Xcode.

```bash
./app-macos/build_app.sh
```

```bash
open app-macos/build/Heavy.app
```

## Use

Sessions do most of this themselves.

```bash
heavy run --mem 8G -- xcodebuild -scheme MyApp build
```

| Command | What it does |
|---|---|
| `heavy status` | Shows memory and who is running or waiting |
| `heavy log` | Shows what Heavy decided and why |
| `heavy sim list` | Shows open simulators and who has them |
| `heavy cancel <id>` | Drops or stops a job |
| `heavy approve <id>` | Lets a job skip the memory check |
| `heavy off` / `heavy on` | Turns Heavy off or on |
| `heavy report` | Writes a problem report with names replaced, for you to share if you want |

`heavy --help` lists the rest.

## Known limits

- Heavy manages only the jobs sent to it. Other apps still use memory as they like.
- Stopping a job may not stop work it handed to Docker, Ollama or UTM.
- It can't tell you how long a wait will be.

## Tests

The tests use small pretend jobs, a throwaway folder and simulated memory readings.

```bash
cargo build --release
```

```bash
./run_tests.sh
```

## Layout

- `src/`: the `heavy` command, in Rust. What differs between systems is in `src/sys/`.
- `src/rules.md`: what sessions are told.
- `app-macos/`: the Mac app, in SwiftUI.
- `.github/workflows/`: tests on every change, and releases.

## Releasing

All systems share one version number. Change it in `Cargo.toml`, run `cargo build` so `Cargo.lock` follows,
merge, then push a tag with the same number, such as `v1.2.0`. GitHub tests everything, builds each system and
then waits for the owner to approve. After that it signs the Mac downloads, has Apple notarize them and publishes
the release. If anything fails, nothing is published. Running the Release workflow by hand does all of that except
publishing.

The signing secrets are in the `release` environment in the repository's settings: `DEVELOPER_ID_P12` (the Developer ID
Application certificate as a .p12, in base64), `DEVELOPER_ID_PASSWORD`, `ASC_KEY_P8` (an App Store Connect team key),
`ASC_KEY_ID` and `ASC_ISSUER_ID`.

## Licence

[MIT](LICENSE)
