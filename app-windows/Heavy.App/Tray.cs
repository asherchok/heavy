using System.Runtime.InteropServices;
using Microsoft.UI.Dispatching;
using Microsoft.Win32;

namespace HeavyApp;

/// <summary>The cat beside the clock: calm while there is memory, full when it is tight, faded while Heavy is off.</summary>
public sealed partial class Tray : IDisposable
{
    private const string ClassName = "HeavyAppTray";
    private const uint Pressed = 0x8001; // WM_APP + 1
    private static readonly uint ShowApp = RegisterWindowMessage("HeavyAppShow");
    private static readonly uint TaskbarCreated = RegisterWindowMessage("TaskbarCreated");

    private readonly App app;
    private readonly DispatcherQueue queue = DispatcherQueue.GetForCurrentThread();
    private readonly WindowProcedure procedure; // Windows calls it, so it must stay alive
    private readonly nint window;
    private nint icon;
    private (string File, int Size, string Tip) shown;

    public Tray(App app)
    {
        this.app = app;
        procedure = Handle;
        var kind = new WindowClass { Procedure = Marshal.GetFunctionPointerForDelegate(procedure), Instance = GetModuleHandle(null), Name = ClassName };
        RegisterClass(ref kind);
        // A real window that is never shown: a message-only one wouldn't hear that the taskbar started again.
        window = CreateWindowEx(0, ClassName, "Heavy", 0, 0, 0, 0, 0, 0, 0, kind.Instance, 0);
        // Menus follow the dark theme only when asked, and only by number. Present in every Windows since 1809.
        try { AllowDarkMenus(1); } catch (EntryPointNotFoundException) { }
        Refresh();
    }

    /// <summary>Asks the app that already runs to show its window.</summary>
    public static void ShowRunningApp()
    {
        for (var i = 0; i < 20; i++) // it may still be starting
        {
            if (FindWindow(ClassName, null) is var other and not 0)
            {
                AllowSetForegroundWindow(-1);
                PostMessage(other, ShowApp, 0, 0);
                return;
            }
            Thread.Sleep(100);
        }
    }

    public void Refresh()
    {
        var (m, level) = (app.Monitor, Levels.Of(app.Monitor.Snapshot.Pressure));
        var isOff = m.Loaded && !m.Snapshot.Enabled;
        var cat = isOff ? "Off" : level == Level.Normal ? "Calm" : "Full";
        var tip = isOff ? "Heavy is off" : m.IsReady ? $"Heavy, memory {level}\n{Wording.Memory(m.Snapshot.AvailableMb)} available" : "Heavy";
        var file = Path.Combine(AppContext.BaseDirectory, "Assets", $"Tray{cat}{(IsTaskbarLight() ? "Black" : "White")}.ico");
        var taskbar = FindWindow("Shell_TrayWnd", null);
        var size = GetSystemMetricsForDpi(49, taskbar == 0 ? 96 : GetDpiForWindow(taskbar)); // SM_CXSMICON
        if (shown == (file, size, tip)) return;
        if (shown.File != file || shown.Size != size)
        {
            var old = icon;
            icon = LoadImage(0, file, 1, size, size, 0x10); // IMAGE_ICON, LR_LOADFROMFILE
            Put(tip);
            if (old != 0) DestroyIcon(old);
        }
        else Put(tip);
        shown = (file, size, tip);
    }

    private NotifyIcon Data(uint flags) => new()
    {
        Size = (uint)Marshal.SizeOf<NotifyIcon>(), Window = window, Id = 1, Flags = flags, Message = Pressed, Icon = icon, Tip = "", Info = "", InfoTitle = "",
    };

    private void Put(string tip)
    {
        var data = Data(0x1 | 0x2 | 0x4 | 0x80); // message, icon, tip, show the tip
        data.Tip = tip;
        if (Shell_NotifyIcon(1, ref data)) return; // NIM_MODIFY
        if (!Shell_NotifyIcon(0, ref data)) return; // NIM_ADD; there is no taskbar yet
        data.Version = 4;
        Shell_NotifyIcon(4, ref data); // NIM_SETVERSION
    }

    /// <summary>A note that goes away by itself and never takes the focus.</summary>
    public void Say(string title, string text)
    {
        var data = Data(0x10); // NIF_INFO
        (data.InfoTitle, data.Info, data.InfoFlags) = (title, text, 0x10 | 0x80); // no sound, not while the user is busy
        Shell_NotifyIcon(1, ref data);
    }

    private static bool IsTaskbarLight()
    {
        if (new Windows.UI.ViewManagement.AccessibilitySettings().HighContrast)
        {
            var c = GetSysColor(5); // COLOR_WINDOW
            return (c & 255) + (c >> 8 & 255) + (c >> 16 & 255) > 382;
        }
        using var key = Registry.CurrentUser.OpenSubKey(@"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize");
        return key?.GetValue("SystemUsesLightTheme") is 1; // missing before version 1903, where the taskbar is dark
    }

    private nint Handle(nint hwnd, uint message, nint wide, nint tall)
    {
        switch (message)
        {
            case Pressed:
                var what = (uint)(tall & 0xFFFF);
                if (what is 0x400 or 0x401) queue.TryEnqueue(() => app.Window.ShowInFront()); // a click, or Enter
                if (what == 0x7B) ShowMenu((short)(wide & 0xFFFF), (short)(wide >> 16 & 0xFFFF));
                return 0;
            case 0x1A or 0x7E or 0x31A: // settings, screens or theme changed
                queue.TryEnqueue(Refresh);
                break;
            default:
                if (message == ShowApp) queue.TryEnqueue(() => app.Window.ShowInFront());
                if (message == TaskbarCreated) queue.TryEnqueue(() => Put(shown.Tip));
                break;
        }
        return DefWindowProc(hwnd, message, wide, tall);
    }

    private void ShowMenu(int x, int y)
    {
        var m = app.Monitor;
        var menu = CreatePopupMenu();
        List<Action> actions = [];
        void Add(string text, Action? action = null, bool isTicked = false)
        {
            if (action is not null) actions.Add(action);
            AppendMenu(menu, (action is null ? 0x1u : 0) | (isTicked ? 0x8u : 0), action is null ? 0 : actions.Count, text.Replace("&", "&&"));
        }
        void Line() => AppendMenu(menu, 0x800, 0, null);

        if (m.Loaded)
        {
            Add($"{Wording.Memory(m.Snapshot.AvailableMb)} available");
            foreach (var job in m.Snapshot.Active.Take(12)) Add($"{(job.IsWaiting ? "…" : "▶")} {job.Name}");
            Line();
        }
        if (m.IsReady)
        {
            var on = m.Snapshot.Enabled;
            Add(on ? "Heavy is on" : "Heavy is off", () => _ = m.Turn(!on), on);
            Line();
        }
        Add("Open Heavy", () => app.Window.ShowInFront());
        Add("Report a problem…", () => app.Window.ShowInFront("report"));
        Add(app.UpdateText, () => _ = app.CheckForUpdates());
        Add("Settings…", () => app.Window.ShowInFront("settings"));
        Add("Quit Heavy", () => _ = app.Quit());
        SetForegroundWindow(window); // so that the menu closes when the user clicks elsewhere
        var chosen = TrackPopupMenuEx(menu, 0x100 | 0x2, x, y, window, 0); // return the choice, either button
        PostMessage(window, 0, 0, 0);
        DestroyMenu(menu);
        if (chosen > 0) queue.TryEnqueue(() => actions[chosen - 1]());
    }

    public void Dispose()
    {
        var data = Data(0);
        Shell_NotifyIcon(2, ref data); // NIM_DELETE
        DestroyWindow(window);
        if (icon != 0) DestroyIcon(icon);
    }

    private delegate nint WindowProcedure(nint window, uint message, nint wide, nint tall);

    [StructLayout(LayoutKind.Sequential, CharSet = CharSet.Unicode)]
    private struct WindowClass
    {
        public uint Style; public nint Procedure; public int ClassExtra, WindowExtra; public nint Instance, Icon, Cursor, Background;
        public string? Menu; public string Name;
    }

    [StructLayout(LayoutKind.Sequential, CharSet = CharSet.Unicode)]
    private struct NotifyIcon
    {
        public uint Size; public nint Window; public uint Id, Flags, Message; public nint Icon;
        [MarshalAs(UnmanagedType.ByValTStr, SizeConst = 128)] public string Tip;
        public uint State, StateMask;
        [MarshalAs(UnmanagedType.ByValTStr, SizeConst = 256)] public string Info;
        public uint Version;
        [MarshalAs(UnmanagedType.ByValTStr, SizeConst = 64)] public string InfoTitle;
        public uint InfoFlags; public Guid Item; public nint BalloonIcon;
    }

    [DllImport("shell32", CharSet = CharSet.Unicode, EntryPoint = "Shell_NotifyIconW")] private static extern bool Shell_NotifyIcon(uint what, ref NotifyIcon data);
    [DllImport("user32", CharSet = CharSet.Unicode, EntryPoint = "RegisterClassW")] private static extern ushort RegisterClass(ref WindowClass kind);
    [DllImport("user32", CharSet = CharSet.Unicode, EntryPoint = "CreateWindowExW")]
    private static extern nint CreateWindowEx(uint extra, string kind, string title, uint style, int x, int y, int width, int height, nint parent, nint menu, nint instance, nint data);
    [DllImport("user32", EntryPoint = "DefWindowProcW")] private static extern nint DefWindowProc(nint window, uint message, nint wide, nint tall);
    [DllImport("user32")] private static extern bool DestroyWindow(nint window);
    [DllImport("user32", CharSet = CharSet.Unicode, EntryPoint = "RegisterWindowMessageW")] private static extern uint RegisterWindowMessage(string name);
    [DllImport("user32", CharSet = CharSet.Unicode, EntryPoint = "FindWindowW")] private static extern nint FindWindow(string kind, string? title);
    [DllImport("user32", EntryPoint = "PostMessageW")] private static extern bool PostMessage(nint window, uint message, nint wide, nint tall);
    [DllImport("user32")] private static extern bool AllowSetForegroundWindow(int process);
    [DllImport("user32")] internal static extern bool SetForegroundWindow(nint window);
    [DllImport("user32")] internal static extern uint GetDpiForWindow(nint window);
    [DllImport("user32")] private static extern int GetSystemMetricsForDpi(int what, uint dpi);
    [DllImport("user32")] private static extern int GetSysColor(int what);
    [DllImport("user32", CharSet = CharSet.Unicode, EntryPoint = "LoadImageW")] private static extern nint LoadImage(nint instance, string file, uint kind, int width, int height, uint flags);
    [DllImport("user32")] private static extern bool DestroyIcon(nint icon);
    [DllImport("user32")] private static extern nint CreatePopupMenu();
    [DllImport("user32", CharSet = CharSet.Unicode, EntryPoint = "AppendMenuW")] private static extern bool AppendMenu(nint menu, uint flags, nint id, string? text);
    [DllImport("user32")] private static extern int TrackPopupMenuEx(nint menu, uint flags, int x, int y, nint window, nint area);
    [DllImport("user32")] private static extern bool DestroyMenu(nint menu);
    [DllImport("kernel32", CharSet = CharSet.Unicode, EntryPoint = "GetModuleHandleW")] private static extern nint GetModuleHandle(string? name);
    [DllImport("uxtheme", EntryPoint = "#135")] private static extern int AllowDarkMenus(int mode);
}
