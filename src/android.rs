//! Android's emulators: which devices are set up, which are open, and how to open and close one.
use crate::config::Config;
use crate::sims::Device;
use crate::sys;
use crate::Res;
use std::collections::BTreeMap;
use std::fs::read_to_string;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

/// The emulator raises smaller settings to this much by itself.
const LEAST_RAM_MB: f64 = 2560.0;
/// What it uses besides the memory of the device inside it.
const EXTRA_MB: f64 = 1024.0;
/// A first start can be slow.
const START_MAX: f64 = 170.0;

/// The ports adb looks at, from the top: an emulator opened elsewhere takes the lowest free one.
fn ports() -> impl Iterator<Item = u32> {
    (5554..=5584).rev().step_by(2)
}

fn tool(sdk: &Path, name: &str) -> PathBuf {
    sdk.join(format!("{name}{}", std::env::consts::EXE_SUFFIX))
}

/// Where the SDK is, if its emulator is installed.
pub fn sdk(home: &Path) -> Option<PathBuf> {
    let named = ["ANDROID_HOME", "ANDROID_SDK_ROOT"].into_iter().filter_map(std::env::var_os).map(PathBuf::from);
    named.chain(["Library/Android/sdk", "Android/Sdk", "AppData/Local/Android/Sdk"].map(|p| home.join(p))).find(|p| tool(p, "emulator/emulator").exists())
}

fn avd_home(cfg: &Config) -> PathBuf {
    let var = |name: &str| std::env::var_os(name).filter(|v| !v.is_empty()).map(PathBuf::from);
    var("ANDROID_AVD_HOME").or_else(|| Some(var("ANDROID_USER_HOME")?.join("avd"))).unwrap_or_else(|| cfg.user_home.join(".android/avd"))
}

pub fn adb(cfg: &Config) -> Option<PathBuf> {
    Some(tool(cfg.android.as_ref()?, "platform-tools/adb"))
}

/// An open emulator, whoever opened it.
pub struct Open {
    pub pid: i32,
    pub avd: String,
    /// What adb calls it. Unknown when it picked its own port.
    pub serial: Option<String>,
}

/// Goes by the running programs, so a crash can't leave a wrong answer behind.
pub fn running(cfg: &Config) -> Res<Vec<Open>> {
    if cfg.test && cfg.android.is_none() {
        return Ok(vec![]);
    }
    let only = cfg.android.as_ref().filter(|_| cfg.test).map(|p| p.to_string_lossy().replace('\\', "/"));
    Ok(sys::command_lines()?.into_iter().filter_map(|(pid, line)| {
        let (program, _) = line.split_once(" -").or_else(|| line.split_once(" @"))?;
        let name = program.rsplit('/').next()?;
        if !name.starts_with("qemu-system-") || name.contains(' ') || only.as_ref().is_some_and(|o| !line.contains(o.as_str())) {
            return None;
        }
        let words: Vec<&str> = line[program.len()..].split_whitespace().collect();
        let after = |flag: &str| words.iter().position(|w| *w == flag).and_then(|i| words.get(i + 1)).copied();
        let avd = after("-avd").or_else(|| words.iter().find_map(|w| w.strip_prefix('@')))?;
        let port = after("-port").or_else(|| after("-ports")?.split(',').next());
        Some(Open { pid, avd: avd.into(), serial: port.map(|p| format!("emulator-{p}")) })
    }).collect())
}

fn settings(path: &Path) -> BTreeMap<String, String> {
    read_to_string(path).unwrap_or_default().lines()
        .filter_map(|l| l.split_once('=')).map(|(k, v)| (k.trim().to_string(), v.trim().to_string())).collect()
}

/// `1536M`, `2G` or plain megabytes.
fn megabytes(text: &str) -> Option<f64> {
    let digits = text.trim_end_matches(|c: char| c.is_ascii_alphabetic());
    let n: f64 = digits.trim().parse().ok()?;
    Some(if text[digits.len()..].to_lowercase().starts_with('g') { n * 1024.0 } else { n })
}

/// Android's name for an API level, such as `Android 15 (API 35)`.
fn os(target: &str) -> String {
    let api = target.trim_start_matches(|c: char| !c.is_ascii_digit());
    let api = &api[..api.find(|c: char| !c.is_ascii_digit()).unwrap_or(api.len())];
    let version = match api.parse::<u32>() {
        Ok(n) if n >= 33 => (n - 20).to_string(),
        Ok(31 | 32) => "12".into(),
        Ok(n @ 29..=30) => (n - 19).to_string(),
        Ok(28) => "9".into(),
        Ok(26 | 27) => "8".into(),
        Ok(24 | 25) => "7".into(),
        Ok(23) => "6".into(),
        Ok(_) => return format!("Android (API {api})"),
        Err(_) => return "Android".into(),
    };
    format!("Android {version} (API {api})")
}

/// Every device that is set up or open. Open ones are found even if this session doesn't know where the SDK is.
pub fn devices(cfg: &Config) -> Res<Vec<Device>> {
    let open = running(cfg)?;
    let mut all = vec![];
    let folder = cfg.android.as_ref().and_then(|_| std::fs::read_dir(avd_home(cfg)).ok());
    for entry in folder.into_iter().flatten().flatten() {
        let path = entry.path();
        let Some(name) = path.file_name().and_then(|n| n.to_str()?.strip_suffix(".ini")) else { continue };
        let outer = settings(&path);
        let Some(c) = outer.get("path").map(|p| settings(&Path::new(p).join("config.ini"))).filter(|c| !c.is_empty()) else { continue };
        let get = |k: &str| c.get(k).map_or("", String::as_str);
        let kind = format!("{} {} {}", get("tag.id"), get("tag.ids"), get("image.sysdir.1"));
        let number = |k: &str| get(k).parse::<f64>().unwrap_or(0.0);
        let across = number("hw.lcd.width").min(number("hw.lcd.height")) * 160.0 / number("hw.lcd.density").max(1.0);
        let shape = if kind.contains("wear") { "wear watch" }
            else if kind.contains("-tv") || kind.contains("google-tv") { "tv" }
            else if kind.contains("automotive") { "automotive car" }
            else if get("hw.device.name").contains("fold") { "foldable fold" }
            else if across >= 600.0 { "tablet" }
            else { "phone" };
        let image = get("image.sysdir.1").split(['/', '\\']).find(|p| p.starts_with("android-")).map(String::from);
        let now = open.iter().find(|o| o.avd == name);
        all.push(Device {
            udid: name.into(),
            name: name.into(),
            os: os(&image.or_else(|| outer.get("target").cloned()).unwrap_or_default()),
            booted: now.is_some(),
            off: now.is_none(),
            standard: true,
            android: true,
            mb: megabytes(get("hw.ramSize")).unwrap_or(0.0).max(LEAST_RAM_MB) + EXTRA_MB,
            model: get("hw.device.name").replace('_', " ").to_lowercase(),
            label: get("avd.ini.displayname").into(),
            shape,
            serial: now.and_then(|o| o.serial.clone()),
        });
    }
    // One whose folder this session can't see still counts as open.
    for o in open {
        if !all.iter().any(|d| d.udid == o.avd) {
            all.push(Device {
                udid: o.avd.clone(), name: o.avd, os: "Android".into(), booted: true, off: false, standard: false, android: true,
                mb: LEAST_RAM_MB + EXTRA_MB, model: String::new(), label: String::new(), shape: "", serial: o.serial,
            });
        }
    }
    Ok(all)
}

/// `android`, a shape such as `android tablet`, a model such as `Pixel 9`, or the device's own name or serial.
pub fn matches(d: &Device, device: &str, os: Option<&str>) -> bool {
    let plain = |t: &str| t.trim().to_lowercase().replace(['_', '-'], " ");
    let want = plain(device);
    let os_ok = os.is_none_or(|o| {
        let numbers = |t: &str| t.split(|c: char| !c.is_ascii_digit()).filter(|p| !p.is_empty()).map(String::from).collect::<Vec<_>>();
        // Either number will do: nobody asks for Android 35 or API 15.
        numbers(o).first().is_some_and(|n| numbers(&d.os).contains(n))
    });
    if !os_ok || want.is_empty() {
        return false;
    }
    if [&d.udid, &d.label].into_iter().chain(&d.serial).any(|n| plain(n) == want) {
        return true;
    }
    if !d.standard {
        return false;
    }
    let handheld = ["phone", "tablet", "foldable fold"].contains(&d.shape);
    let known = format!("{} {} emulator", d.shape, d.model);
    let rest: Vec<&str> = want.split(' ').filter(|w| !w.is_empty() && *w != "android").collect();
    let described = rest.iter().all(|w| known.split(' ').any(|k| k == *w));
    if want.split(' ').any(|w| w == "android") {
        described && (handheld || d.shape.split(' ').any(|s| rest.contains(&s)))
    } else {
        !d.model.is_empty() && d.model.contains(&want)
    }
}

/// Whether someone asking for this wants an Android device, even one that isn't here.
pub fn is_wanted(devices: &[Device], device: &str) -> bool {
    let want = device.to_lowercase();
    ["android", "pixel", "nexus", "galaxy"].iter().any(|w| want.contains(w)) || devices.iter().any(|d| d.android && matches(d, device, None))
}

/// How to add a device like the one wanted from what is already installed, or why that isn't possible.
pub fn how_to_add(cfg: &Config, wanted: &str) -> String {
    let Some(sdk) = &cfg.android else { return String::new() };
    let sub = |p: &Path| -> Vec<PathBuf> { std::fs::read_dir(p).into_iter().flatten().flatten().map(|e| e.path()).filter(|p| p.is_dir()).collect() };
    let mut images: Vec<PathBuf> = sub(&sdk.join("system-images")).iter().flat_map(|a| sub(a)).flat_map(|t| sub(&t)).collect();
    let wanted = wanted.to_lowercase();
    let has = |words: &[&str]| words.iter().any(|w| wanted.split(|c: char| !c.is_alphanumeric()).any(|x| x == *w));
    let (sort, model) = if has(&["watch", "wear"]) { ("wear", "wearos_large_round") } else if has(&["tv"]) { ("tv", "tv_1080p") }
        else if has(&["car", "automotive"]) { ("automotive", "automotive_1024p_landscape") }
        else if has(&["tablet"]) { ("", "pixel_tablet") } else { ("", "pixel_9") };
    let special = |p: &Path, of: &str| p.parent().and_then(|p| p.file_name()).is_some_and(|t| t.to_string_lossy().contains(of));
    images.retain(|p| if sort.is_empty() { !["wear", "tv", "automotive"].iter().any(|s| special(p, s)) } else { special(p, sort) });
    let api = |p: &Path| p.components().find_map(|c| c.as_os_str().to_str()?.strip_prefix("android-")?.split(['-', '.']).next()?.parse::<u32>().ok());
    images.sort_by_key(|p| (api(p.strip_prefix(sdk).unwrap_or(p)), p.clone()));
    let Some(newest) = images.last().and_then(|p| p.strip_prefix(sdk).ok()) else {
        return "No system image for that is installed, so ask the user before downloading one".into();
    };
    let image = newest.components().map(|c| c.as_os_str().to_string_lossy()).collect::<Vec<_>>().join(";");
    format!("Another can be made from what is installed: `{} create avd -n <name> -k \"{image}\" -d {model}`. It takes several GB \
             of disk and shows up in the user's Android Studio, so ask them first",
            sdk.join("cmdline-tools/latest/bin/avdmanager").display())
}

/// A port nobody has, as a serial.
pub fn free_serial(taken: &[String]) -> Option<String> {
    ports().map(|p| format!("emulator-{p}")).find(|s| !taken.contains(s))
}

/// Runs adb, but not for ever: it can hang on an emulator that is stuck.
fn ask(adb: &Path, serial: &str, args: &[&str]) -> Option<String> {
    let mut child = Command::new(adb).args(["-s", serial]).args(args)
        .stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn().ok()?;
    let end = Instant::now() + Duration::from_secs(10);
    while child.try_wait().ok()?.is_none() {
        if Instant::now() > end {
            let _ = child.kill();
            let _ = child.wait();
            return None;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    let out = child.wait_with_output().ok()?;
    out.status.success().then(|| String::from_utf8_lossy(&out.stdout).trim().to_string())
}

fn is_ready(adb: &Path, serial: &str) -> bool {
    ask(adb, serial, &["shell", "getprop", "sys.boot_completed"]).as_deref() == Some("1")
}

/// Whether an open one answers, giving it time in case it is still starting.
pub fn answers(adb: &str, serial: &str) -> bool {
    let end = Instant::now() + Duration::from_secs(60);
    while !is_ready(Path::new(adb), serial) {
        if Instant::now() > end || sys::stop_requested() {
            return false;
        }
        std::thread::sleep(Duration::from_millis(500));
    }
    true
}

/// Open a device without a window and wait until it can be used. Err says why it couldn't.
pub fn open(cfg: &Config, d: &Device, serial: &str) -> Res<Result<(), String>> {
    let sdk = cfg.android.as_ref().ok_or("Android's emulator isn't installed")?;
    let adb = tool(sdk, "platform-tools/adb");
    let log = cfg.home.join(format!("{serial}.log"));
    let file = std::fs::File::create(&log)?;
    sys::private_file(&log)?;
    let mut cmd = Command::new(tool(sdk, "emulator/emulator"));
    // No snapshots: what is installed stays on its disk, and the user's own quick-start state isn't overwritten.
    cmd.args(["-avd", &d.udid, "-port", serial.trim_start_matches("emulator-"), "-no-window", "-no-audio", "-no-boot-anim", "-no-snapshot"])
        .stdin(Stdio::null()).stdout(file.try_clone()?).stderr(file);
    let mut child = sys::start_apart(&mut cmd)?;
    let begun = Instant::now();
    loop {
        if child.try_wait()?.is_some() {
            let said = read_to_string(&log).unwrap_or_default();
            let why = said.lines().rev().find(|l| l.contains("ERROR") || l.contains("FATAL")).unwrap_or("it ended straight away");
            return Ok(Err(format!("{} ({})", why.split('|').next_back().unwrap_or(why).trim(), log.display())));
        }
        if is_ready(&adb, serial) {
            return Ok(Ok(()));
        }
        if sys::stop_requested() || begun.elapsed().as_secs_f64() > START_MAX {
            stop(child.id() as i32, || child.try_wait().is_ok_and(|s| s.is_some()));
            return Ok(Err(if sys::stop_requested() { "stopped".into() } else { "it took too long to start".into() }));
        }
        std::thread::sleep(Duration::from_millis(500));
    }
}

/// Ask it to end, and make it if it hasn't after a while.
fn stop(pid: i32, mut ended: impl FnMut() -> bool) {
    sys::stop(pid, false);
    for _ in 0..50 {
        if ended() {
            return;
        }
        std::thread::sleep(Duration::from_millis(200));
    }
    sys::stop(pid, true);
}

/// Turn it off properly, so that what was just installed or changed is saved. `force` is for one that didn't react.
/// `adb` is the one it was opened with, since this session may not know where that is.
pub fn close(cfg: &Config, avd: &str, serial: &str, adb: &str, force: bool) {
    let ask = || Command::new(adb).args(["-s", serial, "shell", "reboot", "-p"])
        .stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn(); // finishes on its own
    if !force && ask().is_ok() {
        return;
    }
    for o in running(cfg).unwrap_or_default() {
        if o.avd == avd && o.serial.as_deref() == Some(serial) {
            stop(o.pid, || running(cfg).is_ok_and(|l| !l.iter().any(|x| x.pid == o.pid)));
        }
    }
}

/// Wait for one that is closing, so that its memory is free.
pub fn wait_closed(cfg: &Config, avd: &str) {
    let end = Instant::now() + Duration::from_secs(25);
    while Instant::now() < end && !sys::stop_requested() && running(cfg).is_ok_and(|l| l.iter().any(|o| o.avd == avd)) {
        std::thread::sleep(Duration::from_millis(300));
    }
}
