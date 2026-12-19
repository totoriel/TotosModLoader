using System;
using System.Collections.Generic;
using System.Diagnostics;
using System.IO;
using System.Linq;
using System.Numerics;
using System.Reflection;
using TotosModLoader.Rust;

public enum Mood { Calm, Angry }

/// <summary>What the test mod reaches: fields, properties, overloads, events, delegates.</summary>
public class Sample
{
    public static int Count;
    public static string Last;
    public static int Frames;
    public static object Nothing;
    public static Func<int, int> Doubler;
    public static Func<int, int> Boom;
    public static Func<int, int> Nested;
    public static Func<int, int> Spin;
    public static Func<int, int> Misuse;
    public static event Action<int> Ticked;

    public int health = 5;
    private int secret = 42;
    public Mood mood;
    public Vector3 Spot;
    public string Name { get; set; } = "Hornet";
    public List<int> Numbers = new List<int> { 1, 2, 3 };
    public Dictionary<string, int> Table = new Dictionary<string, int> { { "a", 1 } };

    public Sample() { }

    public Sample(string name) => Name = name;

    public int Add(int a, int b) => a + b;

    public double Add(double a, double b) => a + b + 0.5;

    public string Join(params string[] parts) => string.Join("-", parts);

    public bool TryHalf(int n, out int half)
    {
        half = n / 2;
        return n % 2 == 0;
    }

    private string Whisper(string s) => s.ToLowerInvariant() + (secret == 42 ? "" : "?");

    public static int Sum(int[] xs) => xs.Sum();

    public static int Through(Func<int, int> f, int x) => f(x);

    public static void Tick(int n) => Ticked?.Invoke(n);

    public int Hit(int amount)
    {
        health -= amount;
        return health;
    }

    public override string ToString() => "Sample " + Name;
}

/// <summary>System.Numerics stands in for Unity's vectors.</summary>
internal sealed class TestStructs : IStructs
{
    public bool TryWrite(object value, out byte tag, out float[] floats)
    {
        switch (value)
        {
            case Vector2 v:
                tag = Tag.Vec2;
                floats = new[] { v.X, v.Y };
                return true;
            case Vector3 v:
                tag = Tag.Vec3;
                floats = new[] { v.X, v.Y, v.Z };
                return true;
            default:
                tag = 0;
                floats = null;
                return false;
        }
    }

    public object Read(byte tag, float[] f) =>
        tag == Tag.Vec2 ? new Vector2(f[0], f[1]) : tag == Tag.Vec3 ? new Vector3(f[0], f[1], f[2]) : (object)new Vector4(f[0], f[1], f[2], f[3]);

    public bool IsDestroyed(object value) => false;
}

internal sealed class TestMod : WasmMod
{
    public readonly List<string> Lines = new List<string>();
    private readonly string folder;

    public TestMod(string folder) : base(new TestStructs()) => this.folder = folder;

    public override string Name => "Test Mod";

    public override string Folder => folder;

    protected override void Say(int level, string text)
    {
        string line = (level == 2 ? "error: " : level == 1 ? "warning: " : "") + text;
        Lines.Add(line);
        Console.WriteLine("  [mod] " + line);
    }

    protected override object World(Op op, object[] args) => throw new WireProblem(op + " needs the game.");

    protected override object Setting(string key, object fallback, string description) => fallback;

    protected override void Clean() { }

    public bool Begin(byte[] wasm) => Start(wasm, 0);

    public void Tick(double time, double dt) => Enter("on_update", () => Engine.Frame(time, dt));
}

internal static class Program
{
    private static int failures;

    private static void Check(string what, bool ok)
    {
        Console.WriteLine((ok ? "ok   " : "FAIL ") + what);
        if (!ok)
        {
            failures++;
        }
    }

    private static int Main()
    {
        string here = Path.GetFullPath(Path.Combine(AppContext.BaseDirectory, "..", "..", "..", ".."));
        string crate = Path.Combine(here, "tests", "testmod");
        Console.WriteLine("Building the test mod…");
        var build = Process.Start(new ProcessStartInfo("cargo", "build --release --target wasm32-unknown-unknown")
        {
            WorkingDirectory = crate,
            UseShellExecute = false,
        });
        build.WaitForExit();
        if (build.ExitCode != 0)
        {
            Console.WriteLine("cargo build failed.");
            return 1;
        }
        var wasm = File.ReadAllBytes(Path.Combine(crate, "target", "wasm32-unknown-unknown", "release", "testmod.wasm"));
        string folder = Path.Combine(Path.GetTempPath(), "rust-runtime-test");
        Directory.CreateDirectory(folder);

        // HarmonyX 2.9 can't patch on .NET 8: mark the hooked method as patched, and call
        // the hooks the way Harmony's patches do in the game.
        var hit = typeof(Sample).GetMethod(nameof(Sample.Hit));
        var patched = (HashSet<MethodBase>)typeof(TotosModLoader.Scripting.Hooks)
            .GetField("Patched", BindingFlags.NonPublic | BindingFlags.Static).GetValue(null);
        patched.Add(hit);

        // --- Everything main() checks ---
        var mod = new TestMod(folder);
        var clock = Stopwatch.StartNew();
        Check("starts", mod.Begin(wasm));
        Console.WriteLine("  (started in " + clock.ElapsedMilliseconds + " ms)");
        Check("no failed checks in main", !mod.Lines.Any(l => l.Contains("FAILED")));
        Check("all of main's checks ran", mod.Lines.Count(l => l.StartsWith("ok ")) == System.Text.RegularExpressions.Regex.Matches(File.ReadAllText(Path.Combine(crate, "src", "lib.rs")), @"check\(\s*""").Count);
        Check("main ran to the end", mod.Lines.Contains("main done"));
        Check("live edits applied after main", mod.Lines.IndexOf("live edits applied") > mod.Lines.IndexOf("main done"));
        Check("mod name", mod.Lines.Contains("hello from Test Mod"));
        Check("task started right away", mod.Lines.Contains("task started"));

        // --- Delegates, events, hooks ---
        Check("delegate", Sample.Doubler(21) == 42);
        Sample.Tick(7);
        Check("C# event", Sample.Last == "ticked 7");
        var target = new Sample();
        var hitArgs = new object[] { 1 };
        object hitResult = null;
        bool runGame = TotosModLoader.Scripting.Hooks.RunBefore(target, hitArgs, hit, ref hitResult, out bool alreadyRan);
        if (runGame)
        {
            hitResult = hit.Invoke(target, hitArgs);
        }
        TotosModLoader.Scripting.Hooks.RunAfter(target, hitArgs, hit, ref hitResult);
        Check("before hook changes an argument", target.health == 3 && (int)hitArgs[0] == 2);
        Check("after hook changes the result", hitResult is int hurt && hurt == 103);

        // --- Frames, timers, tasks ---
        for (int i = 1; i <= 30; i++)
        {
            mod.Tick(i * 0.05, 0.05);
        }
        Check("on_update every frame", Sample.Frames == 30);
        Check("task waited", mod.Lines.Contains("task waited"));
        Check("task done", mod.Lines.Contains("task done"));
        Check("later ran after a second", mod.Lines.Contains("later ran"));
        Check("objects let go of are forgotten", mod.HeldObjects < 20);
        Console.WriteLine("  (" + mod.HeldObjects + " objects held)");

        // --- A panic stops the mod and says where ---
        Check("delegate before the panic", Sample.Boom(2) == 2);
        Check("a panicking delegate returns the default", Sample.Boom(13) == 0);
        Check("the panic is reported with its line", mod.Lines.Any(l => l.Contains("panicked at src/lib.rs:") && l.Contains("unlucky 13")));
        Check("the mod stopped", !mod.Running);
        Check("a stopped mod's delegates do nothing", Sample.Doubler(21) == 0);
        Sample.Tick(8);
        Check("a stopped mod's listeners are gone", Sample.Last == "ticked 7");

        // --- A panic inside a call inside a call stops the outer call too ---
        mod.Lines.Clear();
        Check("starts again", mod.Begin(wasm));
        Check("nested panic gives the default", Sample.Nested(0) == 0);
        Check("nested panic reported once", mod.Lines.Count(l => l.Contains("The mod stopped")) == 1);
        Check("nested panic stopped the mod", !mod.Running);
        mod.Lines.Clear();
        Check("starts after a nested panic", mod.Begin(wasm) && mod.Lines.Contains("main done") && !mod.Lines.Any(l => l.Contains("FAILED")));
        Check("works after a nested panic", Sample.Doubler(4) == 8);

        // --- A mistake is a panic at the mod's own line ---
        mod.Lines.Clear();
        Sample.Misuse(0);
        Check("a mistake names the mod's line", mod.Lines.Any(l => l.Contains("src/lib.rs:") && l.Contains("no field or property called “Missing”")));

        // --- A loop that never ends is stopped ---
        mod.Lines.Clear();
        mod.Begin(wasm);
        long steps = WasmEngine.Steps;
        WasmEngine.Steps = 20_000_000;
        mod.Lines.Clear();
        mod.Begin(wasm);
        clock.Restart();
        Sample.Spin(0);
        Check("an endless loop is stopped", mod.Lines.Any(l => l.Contains("ran too long")));
        Console.WriteLine("  (stopped after " + clock.ElapsedMilliseconds + " ms)");
        WasmEngine.Steps = steps;

        // --- Speed ---
        mod.Lines.Clear();
        mod.Begin(wasm);
        clock.Restart();
        for (int i = 0; i < 2000; i++)
        {
            Sample.Doubler(i);
        }
        Console.WriteLine("  (2000 calls from C# in " + clock.ElapsedMilliseconds + " ms)");
        clock.Restart();
        for (int i = 0; i < 300; i++)
        {
            mod.Tick(10 + i * 0.016, 0.016);
        }
        Console.WriteLine("  (300 frames in " + clock.ElapsedMilliseconds + " ms)");

        Console.WriteLine(failures == 0 ? "All good." : failures + " failed.");
        return failures == 0 ? 0 : 1;
    }
}
