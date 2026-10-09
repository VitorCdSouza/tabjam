using Avalonia;
using System;

namespace TabJam;

class Program
{
    // Initialization code. Don't use any Avalonia, third-party APIs or any
    // SynchronizationContext-reliant code before AppMain is called: things aren't initialized
    // yet and stuff might break.
    [STAThread]
    public static int Main(string[] args)
    {
        if (args is ["--selftest", ..])
            return SelfTest.RunAsync(args.Length > 1 ? args[1] : "selftest-out").GetAwaiter().GetResult();

        if (args is ["--pedal-selftest"])
            return PedalSelfTest.Run();

        if (args is ["--pedal-hwtest"])
            return PedalSelfTest.HardwareTest();

        if (args is ["--pedal-probe"])
            return PedalSelfTest.Probe();

        if (args is ["--listen", var name, var seconds])
            return SelfTest.Listen(name, int.Parse(seconds));

        return BuildAvaloniaApp().StartWithClassicDesktopLifetime(args);
    }

    // Avalonia configuration, don't remove; also used by visual designer.
    public static AppBuilder BuildAvaloniaApp()
        => AppBuilder.Configure<App>()
            .UsePlatformDetect()
#if DEBUG
            .WithDeveloperTools()
#endif
            .WithInterFont()
            .LogToTrace();
}
