using System;
using System.Linq;
using System.Runtime.CompilerServices;
using MoonSharp.Interpreter;
using MoonSharp.Interpreter.Interop;
using TotosModLoader.Lua;
using TotosModLoader.Scripting;
using Closure = MoonSharp.Interpreter.Closure;

namespace TotosModLoader.Lua.Tests
{
    /// <summary>Stands in for one of the game's classes.</summary>
    public class Game
    {
        public int Health = 10;
        private int secret = 7;

        [MethodImpl(MethodImplOptions.NoInlining)]
        public int Damage(int amount)
        {
            Health -= amount;
            return Health;
        }

        [MethodImpl(MethodImplOptions.NoInlining)]
        public static string Greet(string name) => "Hello " + name;

        [MethodImpl(MethodImplOptions.NoInlining)]
        public void Hit(int amount) => Health -= amount;

        [MethodImpl(MethodImplOptions.NoInlining)]
        public float Speed() => 1.5f;

        [MethodImpl(MethodImplOptions.NoInlining)]
        public static void Count() => Counted++;

        public static int Counted;

        public int Secret => secret;

        public static int Made;

        public Game() => Made++;

        /// <summary>Like a game event: takes a callback.</summary>
        public static int Notify(Action<int> listener, int value)
        {
            listener(value);
            return value;
        }

        public static string Ask(Func<string, string> question) => question("who");

        [MethodImpl(MethodImplOptions.NoInlining)]
        public static void Adjust(ref int value) => value += 1;

        [MethodImpl(MethodImplOptions.NoInlining)]
        public static bool Take(int amount, out int left)
        {
            left = 100 - amount;
            return true;
        }
    }

    public delegate int Doubler(int x);

    internal sealed class Owner : ILuaOwner
    {
        public Script Script { get; set; } = new Script();

        public object Sync => this;

        public int Reports;

        public void Report(string where, Exception error)
        {
            Reports++;
            Console.WriteLine("  (reported) " + where + ": " + error.Message);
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
            UserData.RegistrationPolicy = InteropRegistrationPolicy.Automatic;
            var owner = new Owner();
            var lua = owner.Script;
            lua.Globals["before"] = (Func<string, Closure, int>)((target, fn) => Hooks.Add(owner, target, new LuaHookFunction(owner, fn), false));
            lua.Globals["after"] = (Func<string, Closure, int>)((target, fn) => Hooks.Add(owner, target, new LuaHookFunction(owner, fn), true));
            lua.Globals["get"] = (Func<DynValue, string, DynValue>)((o, name) =>
            {
                var (target, type) = Values.Subject(o, "get");
                return Values.ToLua(lua, Values.Get(target, type, name));
            });
            lua.Globals["set"] = (Action<DynValue, string, DynValue>)((o, name, value) =>
            {
                var (target, type) = Values.Subject(o, "set");
                Values.Set(target, type, name, value);
            });
            const string prefix = "TotosModLoader.Lua.Tests.";
            lua.DoString(@"
                before('" + prefix + @"Game.Damage', function(self, args) args[1] = args[1] * 2 end)
                after('" + prefix + @"Game.Damage', function(self, args, result) return result + 100 end)
                before('" + prefix + @"Game.Greet', function(self, args) if args[1] == 'skip' then return false, 'skipped' end end)
                after('" + prefix + @"Game.Speed', function(self, args, result) return result * 2 end)
                before('" + prefix + @"Game.Hit', function(self, args) self.Health = 99; return false end)
                after('" + prefix + @"Game.Count', function() end)
            ");

            int damaged = new Game().Damage(3);
            Check(damaged == 10 - 6 + 100, "before changes an argument, after replaces the result (got " + damaged + ")");
            lua.DoString("before('" + prefix + "Game.Greet', function(self, args) if args[1] == 'Ann' then args[1] = 'Annie' end end)");
            Check(Game.Greet("Ann") == "Hello Annie", "a changed argument on a static method");
            Check(Game.Greet("skip") == "skipped", "before skips a static method and gives its result");
            Check(Game.Greet("Bob") == "Hello Bob", "otherwise the game's method runs");
            Check(new Game().Speed() == 3f, "after works on a float result");
            var hit = new Game();
            hit.Hit(5);
            Check(hit.Health == 99, "before skips a void method; self's fields change from Lua");
            Game.Count();
            Check(Game.Counted == 1, "after on a static void method");

            var g = new Game();
            lua.Globals["g"] = g;
            lua.DoString("set(g, 'secret', 42)");
            Check(g.Secret == 42, "set() reaches private fields");
            Check(lua.DoString("return get(g, 'secret')").Number == 42, "get() reads them");

            lua.DoString("before('" + prefix + "Game.Speed', function() error('boom') end)");
            new Game().Speed();
            new Game().Speed();
            Check(owner.Reports == 1, "a failing hook is reported once, then dropped");

            try
            {
                lua.DoString("before('NoSuchClass.Method', function() end)");
                Check(false, "an unknown class is refused");
            }
            catch (Exception e)
            {
                Check(e.Message.Contains("NoSuchClass"), "an unknown class is refused: " + e.Message);
            }

            Hooks.Remove(owner);
            Check(new Game().Damage(3) == 7, "a mod's hooks go when it unloads");
            Check(Game.Greet("skip") == "Hello skip", "the game's method runs normally again");

            // --- ref and out arguments ---
            lua.DoString("before('" + prefix + "Game.Adjust', function(self, args) args[1] = 10 end)");
            lua.DoString("after('" + prefix + "Game.Take', function(self, args, result) args[2] = 7 end)");
            int value = 5;
            Game.Adjust(ref value);
            Check(value == 11, "before changes a ref argument, and the caller sees the method's result (got " + value + ")");
            Game.Take(30, out int left);
            Check(left == 7, "after changes an out argument (got " + left + ")");
            Hooks.Remove(owner);
            // Hooked but unchanged: the method's own results still reach the caller.
            lua.DoString("seen = nil; after('" + prefix + "Game.Adjust', function(self, args) seen = args[1] end)");
            lua.DoString("after('" + prefix + "Game.Take', function(self, args) end)");
            value = 5;
            Game.Adjust(ref value);
            Check(value == 6 && lua.Globals.Get("seen").Number == 6, "a hooked ref argument keeps the method's change, and after sees it (got " + value + ")");
            Game.Take(30, out left);
            Check(left == 70, "a hooked out argument keeps the method's value (got " + left + ")");
            Hooks.Remove(owner);

            // --- Lua functions as C# delegates ---
            Delegates.Own(lua, owner);
            Delegates.Teach(new[] { typeof(Action<int>), typeof(Func<string, string>) });
            lua.Globals["Game"] = UserData.CreateStatic(typeof(Game));
            lua.DoString("heard = 0; Game.Notify(function(v) heard = v end, 5)");
            Check(lua.Globals.Get("heard").Number == 5, "a Lua function goes where C# wants an Action<int>");
            Check(lua.DoString("return Game.Ask(function(who) return 'hello ' .. who end)").String == "hello who",
                "and a Func<string, string>, with its result");
            var doubler = (Doubler)Delegates.Make(typeof(Doubler), lua.DoString("return function(x) return x * 2 end").Function, "test");
            Check(doubler(21) == 42, "any delegate type, made on request");
            var stale = (Doubler)Values.ToClr(lua.DoString("return function(x) return x + 1 end"), typeof(Doubler));
            owner.Script = new Script();
            Check(stale(1) == 0, "a function from a script that restarted does nothing");
            owner.Script = lua;

            // --- Hooks on constructors ---
            lua.DoString("made = 0; after('" + prefix + "Game.new', function(self) made = made + 1; self.Health = 50 end)");
            var fresh = new Game();
            Check(lua.Globals.Get("made").Number == 1 && fresh.Health == 50, "after(\"Class.new\") runs as objects are made");
            Hooks.Remove(owner);

            // --- start() and wait() ---
            var routines = new Routines();
            lua.DoString(Routines.Prelude);
            lua.DoString("steps = ''");
            routines.Start(lua, lua.DoString("return function() steps = steps .. 'a'; wait(1); steps = steps .. 'b'; wait_until(function() return go end); steps = steps .. 'c' end").Function, 0);
            routines.Tick(0, owner);
            routines.Tick(0.5, owner);
            Check(lua.Globals.Get("steps").String == "a", "a routine waits (got " + lua.Globals.Get("steps").String + ")");
            routines.Tick(1.1, owner);
            routines.Tick(1.2, owner);
            Check(lua.Globals.Get("steps").String == "ab", "then goes on, and waits for a condition");
            lua.Globals["go"] = true;
            routines.Tick(1.3, owner);
            Check(lua.Globals.Get("steps").String == "abc" && routines.Count == 0, "and finishes");
            int before = owner.Reports;
            try
            {
                lua.DoString("wait(1)");
            }
            catch (ScriptRuntimeException e)
            {
                Check(e.Message.Contains("start("), "wait() outside start() says where it works");
            }

            // --- What the console shows ---
            Check(Show.Value(lua.DoString("return 1.5, 'hi', nil")) == "1.5, \"hi\", nil", "console values: " + Show.Value(lua.DoString("return 1.5, 'hi', nil")));
            Check(Show.Value(lua.DoString("return {1, 2, x = 3}")) == "{1, 2, x = 3}", "console tables: " + Show.Value(lua.DoString("return {1, 2, x = 3}")));

            // --- The symbol list ---
            var members = Symbols.Members(typeof(Game)).ToList();
            Check(members.Contains("mDamage(Int32 amount): Int32") && members.Contains("sGreet(String name): String")
                && members.Contains("fHealth: Int32") && members.Contains("pSecret: Int32") && members.Contains("cnew()"),
                "symbols: " + string.Join(" | ", members.Take(6)));

            // --- Lua 5.3/5.4's library ---
            var newer = new Script(CoreModules.Preset_Complete);
            Compat.Register(newer);
            Check(newer.DoString("return utf8.len('héllo🙂')").Number == 6, "utf8.len counts characters");
            Check(newer.DoString("return utf8.char(72, 105, 128578)").String == "Hi🙂", "utf8.char");
            Check(newer.DoString("local n = 0; for p, c in utf8.codes('a🙂b') do n = n + 1 end; return n").Number == 3, "utf8.codes");
            Check(newer.DoString("return math.tointeger(3.0) == 3 and math.tointeger(3.5) == nil and math.type(2) == 'integer' and math.type(2.5) == 'float'").Boolean, "math.tointeger and math.type");
            Check(newer.DoString("return table.concat(table.move({1, 2, 3}, 1, 3, 2), ',')").String == "1,1,2,3", "table.move");

            // --- The debugger ---
            var debugged = new Script(CoreModules.Preset_Complete);
            var stepper = new ScriptDebugger("Me-Test", null);
            debugged.AttachDebugger(stepper);
            LuaDebugger.Attach(stepper);
            LuaDebugger.SetBreakpoints("Me-Test", "test.lua", "3");
            string code = "local total = 0\nfor i = 1, 2 do\n    total = total + i\nend\nreturn total\n";
            double answer = 0;
            var runner = new System.Threading.Thread(() => answer = debugged.DoString(code, null, "test.lua").Number);
            runner.Start();
            string Paused()
            {
                for (int i = 0; i < 100; i++)
                {
                    string state = LuaDebugger.State();
                    if (state.Contains("\"paused\":true"))
                    {
                        return state;
                    }
                    System.Threading.Thread.Sleep(20);
                }
                return LuaDebugger.State();
            }
            // After a command: the next pause (waiting until the state has changed).
            string Next(string previous)
            {
                for (int i = 0; i < 100 && LuaDebugger.State() == previous; i++)
                {
                    System.Threading.Thread.Sleep(20);
                }
                return Paused();
            }
            string first = Paused();
            Check(first.Contains("\"file\":\"test.lua\"") && first.Contains("\"line\":3"), "pauses at a breakpoint: " + first);
            Check(first.Contains("{\"name\":\"total\",\"value\":\"0\"}"), "and shows the local variables");
            LuaDebugger.Command("continue");
            string second = Next(first);
            Check(second.Contains("\"line\":3") && second.Contains("\"value\":\"1\"}"), "continue runs to the breakpoint again (the loop's next turn)");
            LuaDebugger.SetBreakpoints("Me-Test", "test.lua", "");
            LuaDebugger.Command("over");
            string third = Next(second);
            Check(third.Contains("\"line\":2") || third.Contains("\"line\":4") || third.Contains("\"line\":5"), "step over goes to the next line: " + third);
            LuaDebugger.Command("continue");
            runner.Join(2000);
            Check(!runner.IsAlive && answer == 3, "and continue lets the script finish (got " + answer + ")");
            // An upvalue on the paused line shows; so do watches, also ones added while paused.
            LuaDebugger.SetBreakpoints("Me-Test", "up.lua", "4");
            string upCode = "local count = 41\nlocal function bump()\n    local here = 1\n    count = count + here\nend\nbump()\nreturn count\n";
            var upRunner = new System.Threading.Thread(() => answer = debugged.DoString(upCode, null, "up.lua").Number);
            upRunner.Start();
            string up = Paused();
            Check(up.Contains("{\"name\":\"count\",\"value\":\"41\"}") && up.Contains("{\"name\":\"here\",\"value\":\"1\"}"),
                "the paused line's names show, upvalues too: " + up);
            Check(up.Contains("\"name\":\"bump (local)\""), "functions have readable names");
            LuaDebugger.SetWatches("count * 2\nnot lua (");
            string watchedState = Next(up);
            Check(watchedState.Contains("{\"name\":\"count * 2\",\"value\":\"82\"}") && watchedState.Contains("{\"name\":\"not lua (\",\"value\":\"error\"}"),
                "watches added while paused show at once: " + watchedState);
            LuaDebugger.SetWatches("");
            LuaDebugger.SetBreakpoints("Me-Test", "up.lua", "");
            LuaDebugger.Command("continue");
            upRunner.Join(2000);
            Check(!upRunner.IsAlive && answer == 42, "and it goes on");

            // Nobody asking any more (the launcher closed): the game goes on by itself.
            LuaDebugger.Abandoned = TimeSpan.FromMilliseconds(300);
            LuaDebugger.SetBreakpoints("Me-Test", "test.lua", "3");
            var alone = new System.Threading.Thread(() => debugged.DoString(code, null, "test.lua"));
            alone.Start();
            Check(alone.Join(5000), "a pause nobody watches ends by itself");
            LuaDebugger.Detach(stepper);

            Console.WriteLine(failures == 0 ? "All good." : failures + " failed.");
            return failures == 0 ? 0 : 1;
        }
    }
}
