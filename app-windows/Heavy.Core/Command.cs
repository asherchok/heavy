using System.ComponentModel;
using System.Diagnostics;
using System.Text;

namespace Heavy.Core;

/// <summary>A problem in words that the user can read.</summary>
public sealed class HeavyException(string message) : Exception(message)
{
    public bool IsNotInstalled { get; private init; }

    public static HeavyException NotInstalled() =>
        new("The heavy command isn’t installed. Get it from github.com/asherchok/heavy.") { IsNotInstalled = true };
}

/// <summary>Runs the `heavy` command. All rules live there; the app only reads what it reports.</summary>
public static class Command
{
    public static string Installed => Path.Combine(
        Environment.GetEnvironmentVariable("USERPROFILE") ?? Environment.GetFolderPath(Environment.SpecialFolder.UserProfile),
        ".local", "bin", "heavy.exe");

    /// <summary>The copy that came with the app, which can install itself.</summary>
    public static string? Bundled
    {
        get
        {
            var beside = Path.Combine(AppContext.BaseDirectory, "heavy.exe");
            return File.Exists(beside) && !string.Equals(Path.GetFullPath(beside), Path.GetFullPath(Installed), StringComparison.OrdinalIgnoreCase)
                ? beside : null;
        }
    }

    /// <summary>What the command printed. Never shows a console window.</summary>
    public static Task<string> Run(string program, IEnumerable<string> arguments) => Task.Run(async () =>
    {
        if (!File.Exists(program)) throw HeavyException.NotInstalled();
        var start = new ProcessStartInfo(program)
        {
            UseShellExecute = false, CreateNoWindow = true,
            RedirectStandardInput = true, RedirectStandardOutput = true, RedirectStandardError = true,
            StandardOutputEncoding = Encoding.UTF8, StandardErrorEncoding = Encoding.UTF8,
            WorkingDirectory = Path.GetDirectoryName(program),
        };
        foreach (var argument in arguments) start.ArgumentList.Add(argument);
        try
        {
            using var process = Process.Start(start) ?? throw new HeavyException("Heavy didn’t start.");
            process.StandardInput.Close();
            // Both at once: a full pipe would stop the command.
            var (output, errors) = (process.StandardOutput.ReadToEndAsync(), process.StandardError.ReadToEndAsync());
            await process.WaitForExitAsync();
            if (process.ExitCode == 0) return await output;
            var why = (await errors).Replace("[Heavy] ", "").Trim();
            throw new HeavyException(why.Length > 0 ? why : $"Heavy stopped with exit code {process.ExitCode}.");
        }
        catch (Win32Exception e)
        {
            throw new HeavyException(e.Message);
        }
    });
}
