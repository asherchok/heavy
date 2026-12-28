<p align="center"><img src="app-macos/Resources/Chunky.png" width="220" alt="Chunky, a very round cat"></p>

# Heavy

Heavy stops AI coding sessions from running your computer out of memory.

When several agents each start a big build, emulator or local model, every job is fine alone, but
together they fill the memory. With Heavy, sessions ask first. Big jobs run side by side for as long as they fit in
memory, and the rest wait their turn.

**Status:** early. It works on Mac and Linux. It has had the most use on one 36 GB Apple silicon Mac; on Linux it
passes the same tests but is new, and so is the Linux app. Windows isn't supported yet.

## What it does

- **Checks real memory** before starting a job, and leaves 3 GB free. Change that with `heavy reserve 6G`, or in the app's Settings.
- **Runs as many jobs together as fit in memory.** Performance tests can ask to run alone.
- **Keeps the line fair.** Small jobs may slip ahead, but not forever: after 10 minutes, only those that
  won't delay a waiting big job still can.
- **Learns from earlier runs** of the same command, in case an estimate was too low or too high.
- **Shares iOS, iPadOS, watchOS and visionOS simulators** between sessions, on a Mac.
- **Spots deadlocks**, jobs that outgrow their estimate, and repeated crashes.
- **Explains itself.** `heavy log` shows what it decided and why.
- **Asks you** when a job can't fit, instead of guessing.

Heavy keeps its records in `~/.heavy` and doesn't send them anywhere. The Mac and Linux apps ask GitHub once a day whether
there is a newer version, which you can turn off in their settings.

## Install

> Heavy is in beta. If something goes wrong, [open an issue](https://github.com/asherchok/heavy/issues).

Heavy works with several [coding agents](#coding-agents), and you choose which.

**Mac:** download [Heavy.dmg](https://github.com/asherchok/heavy/releases/latest/download/Heavy.dmg), drag Heavy to
Applications, open it, tick the agents that should use Heavy and click **Set up Heavy**. The app needs macOS 14 or later.

**Linux, with the app.** The app is new. It needs GTK 4.14 and libadwaita 1.5 or later, which come with systems from
2024 on, such as Ubuntu 24.04. This installs or updates it:

```bash
curl -fsSL https://github.com/asherchok/heavy/releases/latest/download/get.sh | sh -s -- --app
```

Then open Heavy from your apps menu. Or download it yourself:

- **Debian or Ubuntu:** the .deb for [x86_64](https://github.com/asherchok/heavy/releases/latest/download/heavy-app-linux-x86_64.deb)
  or [arm64](https://github.com/asherchok/heavy/releases/latest/download/heavy-app-linux-arm64.deb). Install it with
  `sudo apt install ./heavy-app-linux-x86_64.deb`, open Heavy and set it up there.
- **Any other:** the .tar.gz for [x86_64](https://github.com/asherchok/heavy/releases/latest/download/heavy-app-linux-x86_64.tar.gz)
  or [arm64](https://github.com/asherchok/heavy/releases/latest/download/heavy-app-linux-arm64.tar.gz). Unpack it and run
  `./heavy-app`, or `./install.sh` to add it to your apps menu. `./install.sh --remove` takes it out again.
  If its small icons are missing, install librsvg.

**Linux without the app, such as a server, or a Mac from the terminal.** On Linux this installs only the command, which
works by itself. On a Mac the app comes too. Run it again to update:

```bash
curl -fsSL https://github.com/asherchok/heavy/releases/latest/download/get.sh | sh
```

Restart open sessions afterwards, so they know about Heavy.

To choose which agents use Heavy, open the app's Settings, or run `heavy agents` to see them and
`heavy agents off cursor` or `heavy agents on codex` to change one. Updating Heavy never adds it to an agent by itself.

### What it changes

- Puts the `heavy` command in `~/.local/bin`.
- Adds a section to each agent's instructions, such as `~/.claude/CLAUDE.md`, that tells sessions how to use Heavy.
- Adds a check to each agent's settings, such as `~/.claude/settings.json`, that catches big commands and points them
  to Heavy.

It leaves the rest of those files alone and keeps copies of the originals in `~/.heavy/backups`. `heavy uninstall`
undoes all three.

### Coding agents

| Agent | Told how to use Heavy | Big commands are caught | Tried with the real agent |
|---|---|---|---|
| Claude Code | Yes | Yes | Yes, in daily use |
| OpenCode 2 | Yes | Yes | Yes, with a pretend model |
| Codex | Yes | Yes, once you approve the hook with `/hooks` | Yes, in the ChatGPT desktop app |
| Copilot CLI | Yes | Yes | Not yet |
| Gemini CLI | Yes | Yes | Not yet |
| Antigravity | Yes | Yes | Yes, the desktop app. The terminal version with a pretend model |
| Cursor | Only when a command is caught | Yes | Not yet |

"Not yet" means the setup follows the agent's documentation and has automated tests, but nobody has used it for real. Reports are welcome.

For any other agent, such as Aider, add what `heavy rules` prints to its instructions. Nothing catches its commands
then, so it depends on the agent following them.

An agent that runs commands in a sandbox has to run `heavy` outside it, because Heavy needs to see the whole computer.

### Build it yourself

You need [Rust](https://rustup.rs). This builds the command and sets it up:

```bash
./install.sh
```

The Mac app also needs Xcode:

```bash
./app-macos/build_app.sh && open app-macos/build/Heavy.app
```

The Linux app also needs GTK and libadwaita, on Ubuntu `sudo apt install libgtk-4-dev libadwaita-1-dev`:

```bash
cd app-linux && cargo run --release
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
- `app-linux/`: the Linux app, in Rust with GTK. `cargo test` there runs its own tests.
- [RELEASING.md](RELEASING.md): how a new version is published.

## Licence

[MIT](LICENSE)
