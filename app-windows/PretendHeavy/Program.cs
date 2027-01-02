// A pretend `heavy` that prints sample answers. What the app asks it to do goes into asked.txt in the folder
// HEAVY_PRETEND, and changes later answers a little, so that a test can press the app's buttons.
using System.Reflection;
using System.Text;
using System.Text.Json;
using System.Text.Json.Nodes;

var version = Assembly.GetExecutingAssembly().GetCustomAttribute<AssemblyInformationalVersionAttribute>()!.InformationalVersion;
var folder = Environment.GetEnvironmentVariable("HEAVY_PRETEND") ?? Path.Combine(Path.GetTempPath(), "heavy-pretend");
var mood = Environment.GetEnvironmentVariable("HEAVY_PRETEND_MOOD") ?? ""; // "", "calm", "empty" or "broken"
Directory.CreateDirectory(folder);
var log = Path.Combine(folder, "asked.txt");
string[] asked = [];
if (File.Exists(log)) using (var reader = new StreamReader(Open(FileMode.Open))) asked = reader.ReadToEnd().Split('\n', StringSplitOptions.RemoveEmptyEntries);
var now = DateTimeOffset.UtcNow.ToUnixTimeSeconds();

// Several of these run at once, and the test reads the file too.
FileStream Open(FileMode mode) => new(log, mode, mode == FileMode.Open ? FileAccess.Read : FileAccess.Write, FileShare.ReadWrite);

void Print(string text)
{
    // Plain UTF-8, whatever the console would use, as the real command does.
    using var output = Console.OpenStandardOutput();
    output.Write(Encoding.UTF8.GetBytes(text + "\n"));
}

int Fail(string why)
{
    using var errors = Console.OpenStandardError();
    errors.Write(Encoding.UTF8.GetBytes($"[Heavy] {why}\n"));
    return 1;
}

if (args is ["--version"]) { Print($"heavy {version}"); return 0; }
if (args is ["snapshot", ..])
{
    if (mood == "broken") return Fail("Couldn’t open the list of jobs: the disk is full");
    Print(Snapshot().ToJsonString());
    return 0;
}
if (args is ["history", "--hours", var hours]) { Print(History(double.Parse(hours)).ToJsonString()); return 0; }
if (args is ["agents", "--json"]) { Print(Agents().ToJsonString()); return 0; }
if (args is ["report", ..])
{
    Print("# Heavy report\n\nHeavy " + version + " on Windows 11, 32 GB\n\n## What went wrong\n\n"
        + args.FirstOrDefault(a => a.StartsWith("--note="))?[7..] + "\n\n## Decisions\n\n14:02 job A waits: 9.8 GB available, needs 10.0 GB\n14:05 job A starts");
    return 0;
}
if (args is ["cancel", "99", ..]) return Fail("#99 is not waiting");
using (var writer = new StreamWriter(Open(FileMode.Append))) writer.Write(string.Join(' ', args) + "\n");
if (args is ["install", ..])
{
    var to = Path.Combine(Environment.GetEnvironmentVariable("USERPROFILE")!, ".local", "bin");
    Directory.CreateDirectory(to);
    File.Copy(Environment.ProcessPath!, Path.Combine(to, "heavy.exe"), true);
}
return 0;

// Opening the app undoes only the "off" of quitting it, as in the real command.
bool IsOn()
{
    var off = "";
    foreach (var a in asked)
        if (a == "on" || a == "on --app-opened" && off.Contains("--until-app-opens")) off = "";
        else if (a == "off" || a.StartsWith("off ")) off = a;
    return off == "";
}

bool Was(string start) => asked.Any(a => (a + " ").StartsWith(start + " "));

JsonObject Job(int id, string name, string folderName, string session, string state, double mem, double peak, double minutesAgo,
    string note = "", bool needsUser = false, double? endedMinutesAgo = null, long? code = null) => new()
{
    ["id"] = id, ["name"] = name, ["cwd"] = $@"C:\Users\sam\code\{folderName}", ["session"] = session, ["mem_mb"] = mem * 1024, ["peak_mb"] = peak * 1024,
    ["exclusive"] = false, ["state"] = state, ["approved"] = Was($"approve {id}"), ["asked"] = needsUser, ["submitted"] = now - minutesAgo * 60 - 20,
    ["started"] = state is "queued" or "parked" ? null : now - minutesAgo * 60, ["ended"] = endedMinutesAgo is { } e ? now - e * 60 : null,
    ["code"] = code, ["note"] = note,
};

JsonObject Group(string id, string kind, string name, double gb, int count, double jobs = 0, double loose = 0, JsonObject? session = null, params (string Name, double Gb, int? Job)[] processes) => new()
{
    ["id"] = id, ["kind"] = kind, ["name"] = name, ["session"] = session, ["mb"] = gb * 1024, ["job_mb"] = jobs * 1024, ["loose_mb"] = loose * 1024,
    ["skipped_heavy"] = loose >= 1, ["count"] = count,
    ["processes"] = new JsonArray([.. processes.Select((p, i) => (JsonNode)new JsonObject
        { ["pid"] = 4200 + id.Length * 97 + i * 36, ["name"] = p.Name, ["mb"] = p.Gb * 1024, ["job"] = p.Job })]),
};

JsonObject Session(string id, string name, string agent, string folderName, string status) => new()
    { ["id"] = id, ["name"] = name, ["agent"] = agent, ["cwd"] = $@"C:\Users\sam\code\{folderName}", ["status"] = status, ["pid"] = 4000 };

JsonObject Snapshot()
{
    var empty = mood == "empty";
    List<JsonObject> active =
    [
        Job(41, "msbuild shop.sln", "shop", "s1", "running", 8, 7.1, 6),
        Job(42, "Pixel_9 emulator", "travel-app", "s2", "serving", 4, 3.4, 42),
        Job(43, "cargo build", "notes", "s3", "queued", 10, 0, 3,
            "#43 queued, 0 waiting ahead; running: #41 msbuild shop.sln: not enough memory for both: 9.8 GB available, up to 0.9 GB promised to running jobs, this one needs 10.0 GB, and 3.0 GB stays free"),
        Job(44, "gradle assembleRelease", "travel-app", "s2", "queued", 6, 0, 2, "#44 queued, 1 waiting ahead"),
        Job(45, "train.py", "café-menu", "s4", "queued", 30, 0, 1, "it needs 30.0 GB, and this PC can’t free more than 24.6 GB", needsUser: true),
    ];
    if (mood == "calm") active.RemoveRange(1, 4);
    List<JsonObject> recent =
    [
        Job(40, "npm run build", "shop", "s1", "done", 4, 2.9, 30, endedMinutesAgo: 24),
        Job(39, "cargo test", "notes", "s3", "failed", 6, 5.2, 55, endedMinutesAgo: 49, code: 3221225786),
        Job(38, "blender render", "logo", "s9", "cancelled", 12, 0, 80, endedMinutesAgo: 75),
        Job(37, "docker build", "travel-app", "s2", "lost", 8, 0, 130, endedMinutesAgo: 110),
    ];
    if (empty) { active.Clear(); recent.Clear(); }
    foreach (var line in asked.Select(a => a.Split(' ')).Where(a => a.Length > 1 && a[0] is "bump" or "cancel"))
    {
        if (active.Find(j => j["id"]!.ToString() == line[1]) is not { } job) continue;
        active.Remove(job);
        if (line[0] == "bump") active.Insert(active.FindIndex(j => (string?)j["state"] == "queued"), job);
        else { job["state"] = "cancelled"; job["ended"] = now; recent.Insert(0, job); }
    }
    List<JsonObject> groups =
    [
        Group("session:s1", "session", "Fix checkout totals", 8.2, 14, jobs: 7.1, session: Session("s1", "Fix checkout totals", "Claude Code", "shop", "busy"),
            processes: [("cl.exe", 2.6, 41), ("link.exe", 2.1, 41), ("MSBuild.exe", 1.4, 41), ("node.exe", 0.6, null)]),
        Group("session:s2", "session", "New onboarding", 4.1, 5, jobs: 3.4, session: Session("s2", "New onboarding", "Claude Code", "travel-app", "waiting"),
            processes: [("qemu-system-x86_64.exe", 3.4, 42), ("claude.exe", 0.5, null)]),
        Group("session:s4", "session", "Café menu recommendations", 2.9, 4, loose: 2.3, session: Session("s4", "Café menu recommendations", "Codex", "café-menu", ""),
            processes: [("python.exe", 2.3, null), ("codex.exe", 0.4, null)]),
        Group("session:s3", "session", "Speed up search", 0.6, 2, session: Session("s3", "Speed up search", "Claude Code", "notes", "idle"), processes: [("claude.exe", 0.5, null)]),
        Group("app:Claude", "ai_app", "Claude", 1.1, 9, processes: [("Claude.exe", 0.6, null), ("Claude.exe", 0.3, null)]),
        Group("app:Ollama", "ai_app", "Ollama", 0.2, 1, processes: [("ollama.exe", 0.2, null)]),
        Group("app:Google Chrome", "other", "Google Chrome", 3.4, 31, processes: [("chrome.exe", 0.9, null), ("chrome.exe", 0.5, null), ("chrome.exe", 0.4, null)]),
        Group("app:Visual Studio Code", "other", "Visual Studio Code", 1.3, 12, processes: [("Code.exe", 0.7, null)]),
        Group("app:Windows Explorer", "other", "Windows Explorer", 0.3, 1, processes: [("explorer.exe", 0.3, null)]),
        Group("app:Microsoft Defender", "other", "Microsoft Defender", 0.25, 2, processes: [("MsMpEng.exe", 0.22, null)]),
        Group("app:tiny", "other", "A tiny program", 0.01, 1, processes: [("tiny.exe", 0.01, null)]),
    ];
    if (empty) groups.RemoveRange(0, 6);
    return new()
    {
        ["version"] = Environment.GetEnvironmentVariable("HEAVY_PRETEND_VERSION") ?? version, ["time"] = now,
        ["available_mb"] = mood is "calm" or "empty" ? 21504 : 10035, ["total_mb"] = 32540, ["pressure"] = mood is "calm" or "empty" ? 1 : 2, ["swap_mb"] = empty ? 0 : 2355,
        ["reserve_mb"] = 1024 * (asked.LastOrDefault(a => a.StartsWith("reserve ")) is { } r ? int.Parse(r[8..^1]) : 3),
        ["enabled"] = IsOn(),
        ["groups"] = new JsonArray([.. groups]),
        ["simulators"] = empty ? new JsonArray() : new JsonArray(
            new JsonObject { ["udid"] = "Pixel_9", ["serial"] = "emulator-5554", ["name"] = "Pixel_9", ["os"] = "Android 15 (API 35)", ["mb"] = 3482,
                ["state"] = Was("sim keep Pixel_9") ? "user" : "in_use", ["opened_by_heavy"] = !Was("sim keep Pixel_9"), ["session"] = "s2",
                ["text"] = Was("sim keep Pixel_9") ? "opened by you or outside Heavy; Heavy leaves it alone" : "in use by \"New onboarding\" for 12m" }),
        ["active"] = new JsonArray([.. active]), ["recent"] = new JsonArray([.. recent]),
    };
}

JsonObject History(double hours)
{
    var step = Math.Max(10, hours * 3600 / 400);
    var samples = new JsonArray();
    if (mood != "empty")
        for (var t = now - hours * 3600; t <= now; t += step)
        {
            var part = (now - t) / (hours * 3600);
            if (part is > 0.55 and < 0.68) continue; // the app was closed
            var wave = Math.Sin(part * 21) + Math.Sin(part * 57) * 0.4;
            double ai = 5200 + 1300 * wave, jobs = Math.Max(0, 7600 * Math.Sin(part * 13 + 1)), other = 6400 + 500 * Math.Cos(part * 9);
            samples.Add((JsonNode)new JsonObject { ["time"] = t, ["available_mb"] = 32540 - ai - jobs - other, ["pressure"] = 1, ["swap_mb"] = 1800 + 400 * wave,
                ["jobs_mb"] = jobs, ["ai_mb"] = ai, ["other_mb"] = other });
        }
    JsonObject Peak(string name, string kind, double gb, double ago) => new() { ["name"] = name, ["kind"] = kind, ["mb"] = gb * 1024, ["time"] = now - ago * hours * 3600 };
    return new()
    {
        ["bucket_seconds"] = step, ["samples"] = samples,
        ["peaks"] = mood == "empty" ? new JsonArray() : new JsonArray(Peak("Fix checkout totals", "session", 9.4, 0.2), Peak("New onboarding", "session", 6.2, 0.4),
            Peak("Google Chrome", "other", 4.4, 0.1), Peak("Café menu recommendations", "session", 2.9, 0.05), Peak("Claude", "ai_app", 1.6, 0.5)),
    };
}

JsonArray Agents()
{
    JsonObject Agent(string key, string name, bool on, string note = "", string problem = "", bool declined = false, bool tried = true) => new()
        { ["key"] = key, ["name"] = name, ["note"] = note, ["problem"] = problem, ["on"] = (on || Was($"agents on {key}")) && !Was($"agents off {key}"),
            ["declined"] = declined || Was($"agents off {key}"), ["tried"] = tried };
    var isNew = !File.Exists(Path.Combine(Environment.GetEnvironmentVariable("USERPROFILE") ?? "", ".local", "bin", "heavy.exe"));
    return mood == "empty" ? [] : new JsonArray(Agent("claude", "Claude Code", !isNew), Agent("codex", "Codex", false, "Codex asks you to trust the check once.", tried: false),
        Agent("gemini", "Gemini CLI", false, problem: "version 0.21 or later is needed"));
}
