// Finds the native `eda` for this machine and runs it. Everything else is the binary's job.
using System.Diagnostics;
using System.Runtime.InteropServices;

var os = OperatingSystem.IsWindows() ? "win" : OperatingSystem.IsMacOS() ? "osx" : "linux";
var arch = RuntimeInformation.OSArchitecture.ToString().ToLowerInvariant();
var binary = Path.Combine(
    AppContext.BaseDirectory, "native", $"{os}-{arch}", OperatingSystem.IsWindows() ? "eda.exe" : "eda");

if (!File.Exists(binary))
{
    Console.Error.WriteLine($"eda: {os}-{arch} is not supported");
    return 1;
}

if (!OperatingSystem.IsWindows())
{
    // A NuGet package does not keep the executable bit.
    const UnixFileMode execute = UnixFileMode.UserExecute | UnixFileMode.GroupExecute | UnixFileMode.OtherExecute;
    var mode = File.GetUnixFileMode(binary);
    if ((mode & execute) != execute)
    {
        File.SetUnixFileMode(binary, mode | execute);
    }
}

var start = new ProcessStartInfo(binary) { UseShellExecute = false };
foreach (var argument in args)
{
    start.ArgumentList.Add(argument);
}

Process? child = null;

// An editor stops `eda --acp` by signalling the process it started, which is this one.
void Forward(PosixSignalContext context, int number)
{
    context.Cancel = true;
    if (!OperatingSystem.IsWindows() && child is { HasExited: false })
    {
        _ = kill(child.Id, number);
    }
}

using var hangup = PosixSignalRegistration.Create(PosixSignal.SIGHUP, context => Forward(context, 1));
using var interrupt = PosixSignalRegistration.Create(PosixSignal.SIGINT, context => Forward(context, 2));
using var terminate = PosixSignalRegistration.Create(PosixSignal.SIGTERM, context => Forward(context, 15));

child = Process.Start(start)!;
child.WaitForExit();
return child.ExitCode;

[DllImport("libc")]
static extern int kill(int pid, int signal);
