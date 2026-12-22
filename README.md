<p align="center"><img src="app-macos/Resources/Chunky.png" width="220" alt="Chunky, a very round cat"></p>

# Heavy

Heavy stops AI coding sessions from running your computer out of memory.

When several Claude Code sessions each start a big build, emulator or local model, every job is fine alone, but
together they fill the memory. With Heavy, sessions ask first. A big job starts when there is clearly room, a few run
together when they fit, and the rest wait their turn.

**Status:** early. It works on Mac and Linux. It has had the most use on one 36 GB Apple silicon Mac; on Linux it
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

Heavy keeps its records in `~/.heavy` and doesn't send them anywhere. The Mac app asks GitHub once a day whether there
is a newer version, which you can turn off in its settings.

## Install

> The first release isn't out yet. Until then, [build it yourself](#build-it-yourself).

Heavy is made for [Claude Code](https://claude.com/claude-code).

**Mac:** download [Heavy.dmg](https://github.com/asherchok/heavy/releases/latest/download/Heavy.dmg), drag Heavy to
Applications, open it and click **Set up Heavy**. The app needs macOS 14 or later.

**Linux, or a Mac from the terminal.** Run the same command again to update:

```bash
curl -fsSL https://github.com/asherchok/heavy/releases/latest/download/get.sh | sh
```

Restart open Claude Code sessions afterwards, so they know about Heavy.

### What it changes

- Puts the `heavy` command in `~/.local/bin`.
- Adds a section to `~/.claude/CLAUDE.md` that tells sessions how to use Heavy.
- Adds a hook to `~/.claude/settings.json` that catches big commands and points them to Heavy.

It leaves the rest of those files alone and keeps copies of the originals in `~/.heavy/backups`. `heavy uninstall`
undoes all three.

### Build it yourself

You need [Rust](https://rustup.rs). This builds the command and sets it up:

```bash
./install.sh
```

The Mac app also needs Xcode:

```bash
./app-macos/build_app.sh && open app-macos/build/Heavy.app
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

## Contributing

Pull requests are welcome. GitHub tests each one on Mac and Linux. To run the tests yourself:

```bash
cargo build --release && ./run_tests.sh
```

They use small pretend jobs, a throwaway folder and simulated memory readings.

- `src/`: the `heavy` command, in Rust. What differs between systems is in `src/sys/`.
- `src/rules.md`: what sessions are told.
- `app-macos/`: the Mac app, in SwiftUI.
- [RELEASING.md](RELEASING.md): how a new version is published.

## Licence

[MIT](LICENSE)
