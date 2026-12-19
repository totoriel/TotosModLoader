using System;
using System.Collections;
using System.Collections.Generic;
using System.IO;
using System.Linq;
using System.Reflection;
using System.Runtime.CompilerServices;
using Microsoft.Scripting.Hosting;
using TotosModLoader.Scripting;

namespace TotosModLoader.Python.Tests
{
    /// <summary>Where the IronPython standard library is (from the project file).</summary>
    [AttributeUsage(AttributeTargets.Assembly)]
    public sealed class StdLibAttribute : Attribute
    {
        public readonly string Path;

        public StdLibAttribute(string path) => Path = path;
    }

    /// <summary>Stands in for one of the game's classes.</summary>
    public class Game
    {
        public int Health = 10;
        private int secret = 7;
        private static string motto = "hi";

        public static Game Main = new Game();

        [MethodImpl(MethodImplOptions.NoInlining)]
        public int Damage(int amount)
        {
            Health -= amount;
            return Health;
        }

        [MethodImpl(MethodImplOptions.NoInlining)]
        public static string Greet(string name) => "Hello " + name;

        [MethodImpl(MethodImplOptions.NoInlining)]
        public float Speed() => 1.5f;

        [MethodImpl(MethodImplOptions.NoInlining)]
        public static bool Take(int amount, out int left)
        {
            left = 100 - amount;
            return true;
        }

        [MethodImpl(MethodImplOptions.NoInlining)]
        public void Hit(float amount) => Health -= (int)amount;

        private int Twice(int x) => x * 2;

        public int Secret => secret;

        public static string Motto => motto;

        public event Action<int> Changed;

        public void Change(int value) => Changed?.Invoke(value);
    }

    /// <summary>The runtime's _api, minus Unity: what these tests need.</summary>
    public sealed class TestApi
    {
        internal Owner Owner;
        public string ModName => "Test mod";
        public string ModFolder => "";
        public readonly List<string> Logged = new List<string>();
        public readonly List<object> Updates = new List<object>();

        public void Log(string text) => Logged.Add(text);

        public void Warn(string text) => Logged.Add("warning: " + text);

        public void OnUpdate(object fn) => Updates.Add(fn);

        public void Start(object generator) => Owner.Routines.Start(generator, Owner.Now);

        public WaitUntil Until(object test) => new WaitUntil(test);

        public int Hook(string target, object fn, bool after, int? takes) =>
            Hooks.Add(Owner, target, new PythonHookFunction(Owner, fn, takes), after);

        public bool IsMethod(Type type, string name) => PyMembers.IsMethod(type, name);

        public object GetPrivate(object target, Type type, string name) => PyMembers.Get(target, type, name);

        public void SetPrivate(object target, Type type, string name, object value) => PyMembers.Set(Owner.Ops, target, type, name, value);

        public object CallPrivate(object target, Type type, string name, IList args) => PyMembers.Call(Owner.Ops, target, type, name, args);
    }

    internal sealed class Owner : IPyOwner
    {
        public ScriptEngine Engine;
        public ObjectOperations Ops => Engine?.Operations;
        public object Sync => this;
        public readonly PyRoutines Routines = new PyRoutines();
        public double Now;
        public readonly List<string> Reports = new List<string>();

        public void Report(string where, Exception error)
        {
            string text = PyEngine.Describe(Engine, error);
            Reports.Add(where + ": " + text);
            Console.WriteLine("  (reported) " + where + ": " + text.Replace("\n", "\n  "));
        }
    }

    internal static class Program
    {
        private static int failures;

        private static void Check(bool ok, string what)
        {
            Console.WriteLine((ok ? "ok   " : "FAIL ") + what);
            if (!ok)
            {
                failures++;
            }
        }

        private static int Main()
        {
            string lib = typeof(Program).Assembly.GetCustomAttribute<StdLibAttribute>().Path;
            string dir = Path.Combine(Path.GetTempPath(), "totos-python-tests");
            Directory.CreateDirectory(dir);
            File.WriteAllText(Path.Combine(dir, "helpers.py"), "def twice(x):\n    log('twice', x)\n    return x * 2\n");

            var api = new TestApi();
            var owner = new Owner();
            api.Owner = owner;
            var printed = new List<string>();
            var clock = System.Diagnostics.Stopwatch.StartNew();
            owner.Engine = PyEngine.Create(new[] { dir, lib }, new[] { typeof(Game).Assembly }, printed.Add, w => printed.Add("warning: " + w), api);
            Console.WriteLine("  (engine in " + clock.ElapsedMilliseconds + " ms)");
            var engine = owner.Engine;
            var main = PyEngine.Module(engine, "__main__", Path.Combine(dir, "main.py"));

            object Eval(string code)
            {
                PyEngine.Evaluate(engine, main, code, out object value);
                return value;
            }

            void Exec(string code) => Eval(code);

            // --- The prelude ---
            Exec("log('a', 1, None)\nprint('printed')\nwarn('careful')");
            Check(api.Logged.SequenceEqual(new[] { "a 1 None", "warning: careful" }), "log and warn: " + string.Join(" | ", api.Logged));
            Check(printed.Contains("printed"), "print goes to the log");
            Check((string)Eval("mod.name") == "Test mod", "mod.name");
            Exec("import helpers\nresult = helpers.twice(21)");
            Check(Equals(Eval("result"), 42) && api.Logged.Contains("twice 21"), "a mod's own module sees the prelude");
            Exec("@on_update\ndef tick(dt):\n    pass");
            Check(api.Updates.Count == 1, "decorators register");
            Check(Equals(Eval("tick.__name__"), "tick"), "decorators give the function back");
            try
            {
                Exec("on_update(3)");
                Check(false, "on_update(3) fails");
            }
            catch (Exception e)
            {
                Check(PyEngine.Brief(engine, e) == "TypeError: on_update() needs a function, not 3", "a clear error: " + PyEngine.Brief(engine, e));
            }

            // --- Game classes ---
            Exec("from TotosModLoader.Python.Tests import Game");
            Check(Equals(Eval("Game.Main.Health"), 10), "game classes import");
            Check(Equals(Eval("private(Game.Main).secret"), 7), "private(obj) reads a private field");
            Exec("private(Game.Main).secret = 8");
            Check(Game.Main.Secret == 8, "private(obj) changes a private field");
            Check(Equals(Eval("private(Game).motto"), "hi"), "private(class) reads a static one");
            Check(Equals(Eval("private(Game.Main).Twice(4)"), 8), "private(obj) calls a private method");
            Exec("got = []\ngame = Game()\ngame.Changed += lambda v: got.append(v)\ngame.Change(5)");
            Check(PyShow.Value(engine.Operations, Eval("got")) == "[5]", "C# events take Python functions");

            // --- Hooks ---
            Exec(@"
@before('TotosModLoader.Python.Tests.Game.Damage')
def halve(self, args):
    args[0] = args[0] // 2

@after('Game.Speed')
def faster(self, args, result):
    return result * 2

@before('Game.Greet')
def greet(self, args):
    if args[0] == 'skip':
        return False, 'skipped'

@after('Game.Take')
def take(self, args, result):
    args[1] = 7

@before('Game.Hit')
def only_self(self):
    pass
");
            var g = new Game();
            Check(g.Damage(4) == 8, "before changes an argument (10 - 4/2)");
            Check(Math.Abs(g.Speed() - 3f) < 0.001f, "after replaces the result (float)");
            Check(Game.Greet("skip") == "skipped" && Game.Greet("you") == "Hello you", "before skips with a result");
            Game.Take(10, out int left);
            Check(left == 7, "after sets an out argument");
            g.Hit(1);
            Check(g.Health == 7 && owner.Reports.Count == 0, "a hook may leave arguments out");
            Exec("@before('Game.Damage')\ndef broken(self, args):\n    raise ValueError('nope')");
            g.Damage(2);
            Check(owner.Reports.Any(r => r.Contains("ValueError: nope") && r.Contains("line 3")), "a failing hook is reported with its line");
            Hooks.Remove(owner);
            Check(new Game().Damage(4) == 6, "hooks come off");

            // --- Routines ---
            Exec(@"
steps = []
@start
def walk():
    steps.append('a')
    yield wait(1)
    steps.append('b')
    yield
    steps.append('c')
    yield wait_until(lambda: len(steps) > 3)
    steps.append('e')

def bad():
    yield
    raise KeyError('k')
start(bad)
");
            string Steps() => string.Join("", ((IEnumerable)Eval("steps")).Cast<object>());
            owner.Now = 0; owner.Routines.Tick(0, owner);
            Check(Steps() == "a", "a routine starts on the next tick");
            owner.Routines.Tick(0.5, owner);
            Check(Steps() == "a", "wait(1) waits");
            owner.Routines.Tick(1.0, owner);
            Check(Steps() == "ab", "and carries on");
            owner.Routines.Tick(1.1, owner);
            Check(Steps() == "abc", "a bare yield waits a frame");
            owner.Routines.Tick(1.2, owner);
            Check(Steps() == "abc", "wait_until waits");
            Exec("steps.append('d')");
            owner.Routines.Tick(1.3, owner);
            Check(Steps() == "abcde" && owner.Routines.Count == 0, "wait_until carries on; finished routines go");
            Check(owner.Reports.Any(r => r.StartsWith("start") && r.Contains("KeyError")), "a failing routine is reported");
            try
            {
                Exec("@start\ndef plain():\n    pass");
                Check(false, "start() wants a generator");
            }
            catch (Exception e)
            {
                Check(PyEngine.Brief(engine, e).StartsWith("TypeError: start() needs a function with yield"), "start() explains generators: " + PyEngine.Brief(engine, e).Replace("\n", " / "));
            }

            // --- The console ---
            var ops = engine.Operations;
            Check(PyShow.Value(ops, Eval("1 + 2")) == "3", "an expression's value");
            Check(Eval("x = 5") == null && Equals(Eval("x"), 5), "statements run, and remember");
            Check(PyShow.Value(ops, Eval("[1, 'a', None, 2.5]")) == "[1, 'a', None, 2.5]", "lists as Python shows them: " + PyShow.Value(ops, Eval("[1, 'a', None, 2.5]")));
            Check(PyShow.Value(ops, Eval("{'a': (1,)}")) == "{'a': (1,)}", "dicts and tuples");
            Check(PyShow.Value(ops, Eval("Game.Main")) == "Game", "a game object: " + PyShow.Value(ops, Eval("Game.Main")));
            Check(PyShow.Value(ops, Eval("[Game.Main]")) == "[Game]", "in a list");
            try
            {
                Exec("1 / 0");
            }
            catch (Exception e)
            {
                Check(PyEngine.Brief(engine, e).StartsWith("ZeroDivisionError"), "console errors are short: " + PyEngine.Brief(engine, e));
            }
            try
            {
                Exec("helpers.twice(None)");
            }
            catch (Exception e)
            {
                string brief = PyEngine.Brief(engine, e);
                Check(brief.Contains("helpers.py\", line 3") && brief.Contains("TypeError"), "errors elsewhere keep where: " + brief.Replace("\n", " / "));
            }

            // --- The standard library ---
            try
            {
                Exec("import json, re, random, math, collections, itertools, functools, datetime, os, warnings, string\nwarnings.warn('w')");
                Check(Equals(Eval("json.dumps({'a': [1, 2]})"), "{\"a\": [1, 2]}"), "json");
                Check(Equals(Eval("re.sub(r'\\d', '#', 'a1b2')"), "a#b#"), "re");
                Check(Equals(Eval("collections.Counter('aab')['a']"), 2), "collections");
            }
            catch (Exception e)
            {
                Check(false, "the standard library: " + PyEngine.Describe(engine, e));
            }

            // --- Errors in a file name the file ---
            File.WriteAllText(Path.Combine(dir, "main.py"), "x = 1\n\ndef f():\n    return undefined_name\n\nf()\n");
            try
            {
                PyEngine.Run(engine, PyEngine.Module(engine, "__main__", null), dir, "main.py");
            }
            catch (Exception e)
            {
                string text = PyEngine.Describe(engine, e);
                Check(text.Contains("File \"main.py\", line 4, in f") && text.Contains("NameError"), "tracebacks name main.py: " + text.Replace("\n", " / "));
            }
            try
            {
                Exec("helpers.twice(None)");
            }
            catch (Exception e)
            {
                string text = PyEngine.Describe(engine, e, dir);
                Check(text.Contains("File \"helpers.py\", line 3, in twice"), "other files by their path in the mod: " + text.Replace("\n", " / "));
            }

            clock.Restart();
            var second = PyEngine.Create(new[] { dir, lib }, new[] { typeof(Game).Assembly }, _ => { }, _ => { }, new TestApi());
            Console.WriteLine("  (another engine in " + clock.ElapsedMilliseconds + " ms)");

            Console.WriteLine(failures == 0 ? "All good." : failures + " failed.");
            return failures == 0 ? 0 : 1;
        }
    }
}
