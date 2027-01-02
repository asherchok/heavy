using System.Collections.ObjectModel;
using System.Globalization;
using Heavy.Core;
using Microsoft.VisualStudio.TestTools.UnitTesting;
using Monitor = Heavy.Core.Monitor;

[assembly: DoNotParallelize]

namespace Heavy.Tests;

[TestClass]
public class ReadingTests
{
    private const string Start = """
        {"available_mb": 20480, "total_mb": 36864, "swap_mb": 0, "pressure": 1, "enabled": true, "groups": [], "active": [], "recent": []
        """;

    private static Snapshot Read(string text) => Json.Parse(text, Json.Default.Snapshot);

    [TestMethod]
    public void A_command_without_the_newer_parts_still_works()
    {
        var s = Read(Start + "}");
        Assert.IsNull(s.Simulators);
        Assert.IsNull(s.ReserveMb);
        Assert.IsNull(s.Version);
    }

    [TestMethod]
    public void Reads_everything_the_command_reports()
    {
        var s = Read("""
            {"version": "1.2.3", "time": 1, "available_mb": 1, "total_mb": 2, "swap_mb": 3, "pressure": 4, "enabled": false, "reserve_mb": 3072,
             "groups": [{"id": "session:a", "kind": "session", "name": "Café", "session": {"id": "a", "name": "Café", "agent": "Codex", "cwd": "C:\\x\\y", "status": "", "pid": 1},
                         "mb": 1, "job_mb": 2, "loose_mb": 3, "skipped_heavy": true, "count": 4, "processes": [{"pid": 5, "name": "x.exe", "mb": 6, "job": null}, {"pid": 6, "name": "y.exe", "mb": 6, "job": 7}]},
                        {"id": "app:b", "kind": "ai_app", "name": "b", "session": null, "mb": 1, "job_mb": 0, "loose_mb": 0, "skipped_heavy": false, "count": 1, "processes": []}],
             "simulators": [{"udid": "P", "serial": null, "name": "P", "os": "Android 15 (API 35)", "mb": 3584.5, "state": "in_use", "opened_by_heavy": true, "session": null, "text": "in use"}],
             "active": [], "recent": [{"id": 9, "name": "n", "cwd": "", "session": "a", "mem_mb": 1, "peak_mb": 2, "exclusive": false, "state": "failed", "approved": false,
                         "asked": false, "submitted": 1.5, "started": null, "ended": 2.5, "code": 3221225786, "note": ""}]}
            """);
        Assert.AreEqual("Café", s.Groups[0].Session!.Name);
        Assert.AreEqual(7, s.Groups[0].Processes[1].Job);
        Assert.AreEqual(Kind.AiApp, s.Groups[1].Kind);
        Assert.AreEqual(3221225786, s.Recent[0].Code);
        Assert.IsTrue(s.Simulators![0].CanKeep);
        Assert.IsFalse((s.Simulators[0] with { State = "closing" }).CanKeep);
        Assert.IsFalse((s.Simulators[0] with { OpenedByHeavy = false }).CanKeep);
    }

    [TestMethod]
    public void Says_so_when_it_cannot_read_the_answer()
    {
        foreach (var text in new[] { "", "nonsense", "null", "{}", "[]" })
            StringAssert.StartsWith(Assert.ThrowsExactly<HeavyException>(() => Read(text)).Message, "Heavy sent something this app can’t read");
    }
}

[TestClass]
public class WordingTests
{
    [TestInitialize]
    public void English() => CultureInfo.CurrentCulture = CultureInfo.GetCultureInfo("en-US");

    private static Agent Agent(string key = "x", bool on = false, string problem = "", string note = "", bool tried = true) =>
        new() { Key = key, Name = "X", Note = note, Problem = problem, On = on, Declined = false, Tried = tried };

    [TestMethod]
    public void Memory_reads_like_the_other_apps()
    {
        Assert.AreEqual("0 MB", Wording.Memory(-0.0));
        Assert.AreEqual("999 MB", Wording.Memory(999));
        Assert.AreEqual("1.0 GB", Wording.Memory(1000));
        Assert.AreEqual("31.8 GB", Wording.Memory(32540));
        CultureInfo.CurrentCulture = CultureInfo.GetCultureInfo("de-DE");
        Assert.AreEqual("31,8 GB", Wording.Memory(32540));
    }

    [TestMethod]
    public void Folders_and_lists()
    {
        Assert.AreEqual("shop", Wording.LastPart(@"C:\Users\sam\code\shop\"));
        Assert.AreEqual("shop", Wording.LastPart("/home/sam/shop"));
        Assert.AreEqual("", Wording.LastPart(""));
        Assert.AreEqual("A", Wording.AndList(["A"]));
        Assert.AreEqual("A and B", Wording.AndList(["A", "B"]));
        Assert.AreEqual("A, B and C", Wording.AndList(["A", "B", "C"]));
    }

    [TestMethod]
    public void Says_what_to_know_about_an_agent()
    {
        Assert.AreEqual("", Wording.About(Agent()));
        Assert.AreEqual("Not fully tested yet\nA note", Wording.About(Agent(note: "A note", tried: false)));
        Assert.AreEqual("Can’t be used yet: too old", Wording.About(Agent(problem: "too old", note: "A note", tried: false)));
    }

    [TestMethod]
    public void Setting_up_adds_the_ticked_agents_that_can_be_used()
    {
        List<Agent> agents = [Agent("a"), Agent("b", problem: "too old"), Agent("c")];
        CollectionAssert.AreEqual(new[] { "a", "c" }, SetUpChoice.Answer(agents, new HashSet<string>()));
        CollectionAssert.AreEqual(new[] { "c" }, SetUpChoice.Answer(agents, new HashSet<string> { "a" }));
        Assert.IsFalse(SetUpChoice.IsReady(agents, new HashSet<string> { "a", "c" }));
        Assert.IsNull(SetUpChoice.Answer([], new HashSet<string>()));
        Assert.IsTrue(SetUpChoice.IsReady([], new HashSet<string>()));
    }

    [TestMethod]
    public void Keeps_at_most_half_unless_more_was_chosen()
    {
        Assert.AreEqual(18, Monitor.MostToKeep(36, 8));
        Assert.AreEqual(20, Monitor.MostToKeep(36, 20));
        Assert.AreEqual(1, Monitor.MostToKeep(1, 0));
    }

    [TestMethod]
    public void A_report_passes_on_the_note_and_time_as_they_are()
    {
        CollectionAssert.AreEqual(new[] { "report", "--print", "--note=It --stopped" }, Monitor.ReportArguments(" It --stopped\n", null));
        CollectionAssert.AreEqual(new[] { "report", "--print", "--note=", "--around=09:05" }, Monitor.ReportArguments("", new TimeSpan(9, 5, 0)));
    }
}

[TestClass]
public class JobTests
{
    private static Job Job(long id, string state) => new()
    {
        Id = id, Name = "cargo build", Cwd = @"C:\code\webshop", Session = "s1", State = state, Note = "", MemMb = 8192, PeakMb = 0,
        Submitted = 0, Asked = false, Approved = false, Exclusive = false,
    };
    private static string State(Job job) => new JobShown(job, null, false).State;

    [TestMethod]
    public void States_read_like_the_other_apps()
    {
        foreach (var (name, text) in new[] { ("running", "Running"), ("serving", "Staying open"), ("lingering", "Closing down"), ("queued", "Waiting"),
            ("parked", "Stopped waiting: its session has to act"), ("done", "Finished"), ("failed", "Failed, exit code 1"), ("lost", "Stopped while waiting"), ("cancelled", "Cancelled") })
            Assert.AreEqual(text, State(Job(1, name)));
        Assert.AreEqual("Failed, exit code 137", State(Job(1, "failed") with { Code = 137 }));
        foreach (var name in new[] { "queued", "parked" }) Assert.AreEqual("Needs your decision", State(Job(1, name) with { Asked = true }));
        Assert.AreEqual("Waiting", State(Job(1, "queued") with { Asked = true, Approved = true }));
    }

    [TestMethod]
    public void Only_queued_jobs_behind_another_can_move_to_the_front()
    {
        var shown = JobShown.From([Job(1, "parked"), Job(2, "queued"), Job(3, "queued"), Job(4, "parked")], new Dictionary<string, string> { ["s1"] = "Search" });
        CollectionAssert.AreEqual(new long[] { 3 }, shown.Where(s => s.CanMoveUp).Select(s => s.Job.Id).ToArray());
        Assert.AreEqual("Search · webshop", shown[0].Place);
        Assert.IsFalse(JobShown.From([Job(5, "running")], new Dictionary<string, string>())[0].CanMoveUp);
    }

    [TestMethod]
    public void Only_unfinished_jobs_have_buttons()
    {
        foreach (var s in new[] { "queued", "parked", "running", "serving", "lingering" }) Assert.IsTrue(new JobShown(Job(1, s), null, false).HasButtons, s);
        foreach (var s in new[] { "done", "failed", "lost", "cancelled" }) Assert.IsFalse(new JobShown(Job(1, s), null, false).HasButtons, s);
    }

    [TestMethod]
    public void A_row_stays_the_same_until_its_job_changes()
    {
        Assert.AreEqual(new JobShown(Job(1, "queued"), "a", true), new JobShown(Job(1, "queued"), "a", true));
        Assert.AreNotEqual(new JobShown(Job(1, "queued"), "a", true), new JobShown(Job(1, "running"), "a", true));
    }

    private sealed class Row(string id) { public string Id = id; public int Shown; }

    [TestMethod]
    public void Lists_keep_the_rows_of_what_is_still_here()
    {
        ObservableCollection<Row> rows = [];
        void Show(params string[] ids) => rows.Follow(ids, (r, id) => r.Id == id, id => new Row(id), (r, _) => r.Shown++);
        string Ids() => string.Concat(rows.Select(r => r.Id));
        Show("a", "b", "c");
        var b = rows[1];
        Show("c", "x", "b");
        Assert.AreEqual("cxb", Ids());
        Assert.AreSame(b, rows[2]);
        Assert.AreEqual(1, b.Shown);
        Show("b", "c");
        Assert.AreEqual("bc", Ids());
        Show();
        Assert.IsEmpty(rows);
    }
}

[TestClass]
public class ChartTests
{
    private const double Hour = 3600, Day = 86400;
    private static Sample Sample(double time, double ai = 1024, double jobs = 1024, double other = 2048) =>
        new() { Time = time, AiMb = ai, JobsMb = jobs, OtherMb = other, AvailableMb = 0, SwapMb = 0, Pressure = 1 };

    [TestMethod]
    public void Splits_where_nothing_was_recorded()
    {
        Assert.IsEmpty(Chart.Runs([], 10));
        CollectionAssert.AreEqual(new[] { 0..1 }, Chart.Runs([5], 10));
        CollectionAssert.AreEqual(new[] { 0..2, 2..4 }, Chart.Runs([0, 60, 121, 130], 10));
        CollectionAssert.AreEqual(new[] { 0..2, 2..3 }, Chart.Runs([0, 300, 601], 100));
    }

    [TestMethod]
    public void Amounts_are_round_and_reach_the_top()
    {
        CollectionAssert.AreEqual(new[] { 0, 0.5, 1 }, Chart.AmountTicks(0));
        CollectionAssert.AreEqual(new[] { 0, 0.5, 1, 1.5 }, Chart.AmountTicks(1.2));
        CollectionAssert.AreEqual(new double[] { 0, 2, 4, 6, 8, 10 }, Chart.AmountTicks(10));
        CollectionAssert.AreEqual(new double[] { 0, 5, 10, 15, 20 }, Chart.AmountTicks(17.3));
        CollectionAssert.AreEqual(new double[] { 0, 50, 100, 150 }, Chart.AmountTicks(130));
        for (var i = 0; i < 2000; i++)
        {
            var ticks = Chart.AmountTicks(i / 7.0);
            Assert.IsTrue(ticks[^1] >= i / 7.0 - 1e-6 && ticks.Count is >= 3 and <= 6, $"{i}");
        }
    }

    [TestMethod]
    public void Times_are_round_in_local_time()
    {
        CollectionAssert.AreEqual(new double[] { 900, 1800, 2700, 3600 }, Chart.TimeTicks(100, 100 + Hour, 4, _ => 0));
        CollectionAssert.AreEqual(new[] { 0.5 * Hour, 6.5 * Hour, 12.5 * Hour, 18.5 * Hour }, Chart.TimeTicks(0, Day, 4, _ => 5.5 * Hour));
        CollectionAssert.AreEqual(Enumerable.Range(1, 7).Select(d => d * Day).ToArray(), Chart.TimeTicks(1, 7 * Day, 9, _ => 0));
        CollectionAssert.AreEqual(new[] { 2 * Day, 4 * Day, 6 * Day }, Chart.TimeTicks(1, 7 * Day, 4, _ => 0));
        CollectionAssert.AreEqual(new[] { Day, 2 * Day, 3 * Day - Hour, 4 * Day - Hour }, Chart.TimeTicks(Day, 4 * Day, 9, t => t < 2.5 * Day ? 0 : Hour));
        CollectionAssert.AreEqual(new double[] { 61 }, Chart.TimeTicks(61, 71, 5, _ => 0));
        CollectionAssert.AreEqual(new double[] { 61 }, Chart.TimeTicks(61, 61, 0, _ => 0));
    }

    [TestMethod]
    public void Finds_the_closest_sample()
    {
        Assert.AreEqual(-1, Chart.Nearest([], 3));
        List<Sample> samples = [Sample(10), Sample(20), Sample(40)];
        CollectionAssert.AreEqual(new[] { 0, 0, 1, 2, 2 }, new double[] { 0, 14, 16, 31, 99 }.Select(t => Chart.Nearest(samples, t)).ToArray());
    }

    [TestMethod]
    public void The_tip_stays_inside()
    {
        Assert.AreEqual(108, Chart.TipLeft(100, 150, 400));
        Assert.AreEqual(232, Chart.TipLeft(390, 150, 400));
        Assert.AreEqual(0, Chart.TipLeft(150, 200, 280));
    }

    [TestMethod]
    public void Parts_are_stacked_on_each_other()
    {
        var history = new History { BucketSeconds = 10, Peaks = [], Samples = [Sample(0), Sample(50), Sample(1000)] };
        var area = new Chart.Area(0, 0, 100, 40, 0, 1000, 4);
        var bottom = Chart.Outlines(history, 0, area);
        Assert.HasCount(2, bottom); // a gap
        Assert.AreEqual((0, 30), bottom[0][1]);
        Assert.AreEqual((0, 40), bottom[0][^1]);
        Assert.AreEqual((0, 0), Chart.Outlines(history, 2, area)[0][1]);
        Assert.AreEqual(2, bottom[1].Max(p => p.X) - bottom[1].Min(p => p.X)); // a lone sample can still be seen
    }
}

[TestClass]
public class UpdateTests
{
    private const string Page = "https://github.com/x/y", X64 = "heavy-app-windows-x86_64.zip";
    private static Release? Update(string tag, string url, string file, string current, string processor = "x86_64") =>
        Updates.Read($$"""{"tag_name": "{{tag}}", "html_url": "{{url}}", "draft": false, "assets": [{"name": "{{file}}", "size": 1}]}""").UpdateFor(current, processor);

    [TestMethod]
    public void Only_newer_versions_count()
    {
        foreach (var (current, tag, expected) in new[] { ("0.9.8", "v0.9.9", true), ("0.9.8", "v0.10.0", true), ("0.9.8", "v1.0", true),
            ("0.9.8", "v0.9.8", false), ("1.0", "v1.0.0", false), ("0.10.0", "v0.9.9", false) })
            Assert.AreEqual(expected, Update(tag, Page, X64, current) is not null, $"{current} to {tag}");
        Assert.AreEqual("1.2.3", Update("v1.2.3", Page, X64, "1.0")!.Version);
    }

    [TestMethod]
    public void A_release_for_other_systems_is_no_update()
    {
        Assert.IsNull(Update("v2.0.0", Page, "heavy-macos.zip", "0.9.8"));
        Assert.IsNull(Update("v2.0.0", Page, X64, "0.9.8", "arm64"));
        Assert.IsNotNull(Update("v2.0.0", Page, "heavy-app-windows-arm64.zip", "0.9.8", "arm64"));
    }

    [TestMethod]
    public void Odd_addresses_and_versions_are_ignored()
    {
        foreach (var url in new[] { "http://github.com/x/y", "https://github.com.example.org/x", "file:///c:/windows" }) Assert.IsNull(Update("v2.0.0", url, X64, "0.9.8"), url);
        Assert.IsNull(Update("v2.0.0<b>", Page, X64, "0.9.8"));
        Assert.ThrowsExactly<HeavyException>(() => Updates.Read("{}"));
    }

    [TestMethod]
    public void The_app_has_the_version_in_Cargo_toml() => StringAssert.Matches(Wording.Version, new(@"^\d+\.\d+\.\d+$"));

    [TestMethod]
    public void Remembers_the_settings()
    {
        var folder = Path.Combine(Path.GetTempPath(), $"heavy-app-test-{Environment.ProcessId}");
        var file = Path.Combine(folder, "new", "settings.json");
        Assert.AreEqual(new Saved(), Saved.Read(file));
        var changed = new Saved { CheckForUpdates = false, WhenQuitting = QuitChoice.TurnOff, ToldAboutTray = true };
        changed.Write(file);
        Assert.AreEqual(changed, Saved.Read(file));
        File.WriteAllText(file, "nonsense");
        Assert.IsTrue(Saved.Read(file).CheckForUpdates);
        File.WriteAllText(file, "{}");
        Assert.IsTrue(Saved.Read(file).CheckForUpdates);
        Directory.Delete(folder, true);
    }
}

/// <summary>Presses the buttons against the pretend command that HEAVY_TEST_COMMAND points to.</summary>
[TestClass]
public class CommandTests
{
    private string folder = "", program = "";

    [TestInitialize]
    public void Prepare()
    {
        program = Environment.GetEnvironmentVariable("HEAVY_TEST_COMMAND") ?? "";
        if (program.Length == 0) Assert.Inconclusive("Set HEAVY_TEST_COMMAND to the pretend heavy.exe");
        folder = Directory.CreateTempSubdirectory("heavy-pretend").FullName;
        Environment.SetEnvironmentVariable("HEAVY_PRETEND", folder);
        Environment.SetEnvironmentVariable("HEAVY_PRETEND_MOOD", null);
    }

    [TestCleanup]
    public void Clean() { if (folder.Length > 0) Directory.Delete(folder, true); }

    [TestMethod]
    public async Task Buttons_reach_the_command()
    {
        var m = new Monitor(program, null);
        List<string> told = [];
        m.Told += told.Add;
        await m.ReadSnapshot();
        Assert.IsTrue(m.IsReady, m.Problem?.Message);
        Assert.AreEqual("Café menu recommendations", m.SessionNames["s4"]); // UTF-8 survives the trip
        Assert.AreEqual(3, m.ReserveGb);
        Job At(long id) => m.Snapshot.Active.Concat(m.Snapshot.Recent).First(j => j.Id == id);
        Assert.IsTrue(await m.Approve(At(45)));
        Assert.IsTrue(At(45).Approved);
        Assert.IsTrue(await m.MoveUp(At(44)));
        Assert.AreEqual(44, m.Snapshot.Active.First(j => j.State == "queued").Id);
        Assert.IsTrue(await m.Cancel(At(43)));
        Assert.AreEqual("cancelled", At(43).State);
        Assert.IsTrue(await m.Turn(false));
        Assert.IsFalse(m.Snapshot.Enabled);
        Assert.IsTrue(await m.Turn(true));
        Assert.IsTrue(await m.KeepFree(5));
        Assert.AreEqual(5, m.ReserveGb);
        Assert.IsTrue(await m.Keep("Pixel_9"));
        Assert.IsFalse(m.Snapshot.Simulators![0].CanKeep);
        await m.SetRange(1);
        Assert.IsGreaterThan(100, m.History!.Samples.Count);
        Assert.IsEmpty(told);
        Assert.IsFalse(await m.Cancel(At(44) with { Id = 99 }));
        CollectionAssert.AreEqual(new[] { "#99 is not waiting" }, told);
        CollectionAssert.AreEqual(new[] { "approve 45", "bump 44", "cancel 43 --user-said-so", "off --user-said-so", "on", "reserve 5G", "sim keep Pixel_9" },
            File.ReadAllLines(Path.Combine(folder, "asked.txt")));
    }

    [TestMethod]
    public async Task Problems_are_told_apart()
    {
        var missing = new Monitor(Path.Combine(folder, "heavy.exe"), null);
        await missing.ReadSnapshot();
        Assert.IsTrue(missing.IsMissing);
        Environment.SetEnvironmentVariable("HEAVY_PRETEND_MOOD", "broken");
        var broken = new Monitor(program, null);
        await broken.ReadSnapshot();
        Assert.IsFalse(broken.IsMissing);
        Assert.AreEqual("Couldn’t open the list of jobs: the disk is full", broken.Problem!.Message);
    }
}
