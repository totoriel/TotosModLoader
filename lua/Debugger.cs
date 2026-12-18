using System;
using System.Collections.Concurrent;
using System.Collections.Generic;
using System.IO;
using System.Linq;
using System.Text;
using System.Text.RegularExpressions;
using System.Threading;
using MoonSharp.Interpreter;
using MoonSharp.Interpreter.Debugging;

namespace TotosModLoader.Lua
{
    /// <summary>
    /// The step-by-step debugger, for the launcher (bridge/Server.cs calls it by name, from
    /// its network thread: while a script is paused, the game's main thread waits in
    /// <see cref="ScriptDebugger.GetAction"/>, so the whole game holds still). Breakpoints
    /// are by mod (its folder's name) and file (relative to the mod). Doesn't need Unity.
    /// </summary>
    public static class LuaDebugger
    {
        private static readonly object Gate = new object();
        private static readonly Dictionary<(string Mod, string File), HashSet<int>> Breakpoints =
            new Dictionary<(string, string), HashSet<int>>();
        private static readonly List<ScriptDebugger> Attached = new List<ScriptDebugger>();
        private static readonly BlockingCollection<string> Commands = new BlockingCollection<string>();
        private static string pausedState;
        private static string[] watches = new string[0];
        private static long lastAsked = DateTime.UtcNow.Ticks;

        /// <summary>How long a pause lasts without the launcher asking: then the game goes on.</summary>
        public static TimeSpan Abandoned = TimeSpan.FromSeconds(10);

        internal static volatile bool PauseRequested;

        /// <summary>The breakpoints of one file, as line numbers ("3,7,12"; empty for none).</summary>
        public static void SetBreakpoints(string mod, string file, string lines)
        {
            var set = new HashSet<int>((lines ?? "").Split(new[] { ',' }, StringSplitOptions.RemoveEmptyEntries)
                .Select(l => int.TryParse(l.Trim(), out int n) ? n : 0)
                .Where(n => n > 0));
            List<ScriptDebugger> affected;
            lock (Gate)
            {
                Breakpoints[(mod, Normalize(file))] = set;
                affected = Attached.Where(d => d.Mod == mod).ToList();
            }
            foreach (var debugger in affected)
            {
                debugger.Apply();
            }
        }

        /// <summary>
        /// {"paused": false}, or where a script is paused: {"paused": true, "mod", "file",
        /// "line", "stack": [{"name", "file", "line"}], "locals": [{"name", "value"}]}.
        /// </summary>
        public static string State()
        {
            Interlocked.Exchange(ref lastAsked, DateTime.UtcNow.Ticks);
            return Volatile.Read(ref pausedState) ?? "{\"paused\":false}";
        }

        /// <summary>Expressions to show the values of at each pause, one per line ("ticks", "hero.hp").</summary>
        public static void SetWatches(string code)
        {
            Volatile.Write(ref watches, (code ?? "").Split('\n').Select(w => w.Trim()).Where(w => w.Length > 0).Distinct().Take(30).ToArray());
            // A pause on screen shows them right away.
            if (Volatile.Read(ref pausedState) != null)
            {
                Commands.Add("refresh");
            }
        }

        internal static string[] Watches => Volatile.Read(ref watches);

        /// <summary>"continue", "over", "into", "out", "pause" or "stop" (no more breakpoints, and go on).</summary>
        public static void Command(string action)
        {
            switch (action)
            {
                case "pause":
                    PauseRequested = true;
                    return;
                case "stop":
                    List<ScriptDebugger> all;
                    lock (Gate)
                    {
                        Breakpoints.Clear();
                        all = Attached.ToList();
                    }
                    foreach (var debugger in all)
                    {
                        debugger.Apply();
                    }
                    PauseRequested = false;
                    break;
            }
            Commands.Add(action);
        }

        internal static void Attach(ScriptDebugger debugger)
        {
            lock (Gate)
            {
                Attached.Add(debugger);
            }
        }

        internal static void Detach(ScriptDebugger debugger)
        {
            lock (Gate)
            {
                Attached.Remove(debugger);
            }
        }

        internal static HashSet<int> LinesOf(string mod, string file)
        {
            lock (Gate)
            {
                return Breakpoints.TryGetValue((mod, Normalize(file)), out var lines) ? new HashSet<int>(lines) : new HashSet<int>();
            }
        }

        internal static string Normalize(string file) => (file ?? "").Replace('\\', '/').TrimStart('/');

        /// <summary>
        /// Holds the script (and so the game) still until the launcher says how to go on.
        /// If the launcher stops asking (it closed), the game goes on by itself.
        /// </summary>
        internal static DebuggerAction.ActionType Wait(string state, bool newPause)
        {
            while (newPause && Commands.TryTake(out _))
            {
                // Clicks from before this pause don't count (but ones after a refresh do).
            }
            PauseRequested = false;
            Interlocked.Exchange(ref lastAsked, DateTime.UtcNow.Ticks);
            Volatile.Write(ref pausedState, state);
            try
            {
                while (true)
                {
                    if (Commands.TryTake(out string command, 200))
                    {
                        switch (command)
                        {
                            case "over":
                                return DebuggerAction.ActionType.StepOver;
                            case "into":
                                return DebuggerAction.ActionType.StepIn;
                            case "out":
                                return DebuggerAction.ActionType.StepOut;
                            case "continue":
                            case "stop":
                                return DebuggerAction.ActionType.Run;
                            case "refresh":
                                return DebuggerAction.ActionType.Refresh;
                        }
                    }
                    else if (DateTime.UtcNow.Ticks - Interlocked.Read(ref lastAsked) > Abandoned.Ticks)
                    {
                        return DebuggerAction.ActionType.Run;
                    }
                }
            }
            finally
            {
                Volatile.Write(ref pausedState, null);
            }
        }

        internal static string Json(string mod, string file, int line, List<(string Name, string File, int Line)> stack,
            List<(string Name, string Value)> locals, List<(string Name, string Value)> watched = null)
        {
            var text = new StringBuilder("{\"paused\":true,\"mod\":").Append(Quote(mod))
                .Append(",\"file\":").Append(Quote(file))
                .Append(",\"line\":").Append(line)
                .Append(",\"stack\":[");
            text.Append(string.Join(",", stack.Select(s => "{\"name\":" + Quote(s.Name) + ",\"file\":" + Quote(s.File) + ",\"line\":" + s.Line + "}")));
            text.Append("],\"locals\":[");
            text.Append(string.Join(",", locals.Select(l => "{\"name\":" + Quote(l.Name) + ",\"value\":" + Quote(l.Value) + "}")));
            text.Append("],\"watches\":[");
            text.Append(string.Join(",", (watched ?? new List<(string, string)>()).Select(l => "{\"name\":" + Quote(l.Name) + ",\"value\":" + Quote(l.Value) + "}")));
            return text.Append("]}").ToString();
        }

        private static string Quote(string text)
        {
            var sb = new StringBuilder("\"");
            foreach (char c in text ?? "")
            {
                if (c == '"' || c == '\\')
                {
                    sb.Append('\\').Append(c);
                }
                else if (c < 0x20)
                {
                    sb.Append("\\u").Append(((int)c).ToString("x4"));
                }
                else
                {
                    sb.Append(c);
                }
            }
            return sb.Append('"').ToString();
        }
    }

    /// <summary>MoonSharp's side of the debugger, one per script (each mod's).</summary>
    internal sealed class ScriptDebugger : IDebugger
    {
        public readonly string Mod;
        private readonly string folder;
        private readonly List<SourceCode> sources = new List<SourceCode>();
        private DebugService service;
        private List<WatchItem> stack = new List<WatchItem>();
        private List<WatchItem> locals = new List<WatchItem>();

        /// <summary>The last answer was a step: the next stop is where it lands.</summary>
        private DebuggerAction.ActionType stepping = DebuggerAction.ActionType.Run;

        /// <summary>A pause has begun: values are being refreshed for it.</summary>
        private bool pausing;

        /// <summary>This pause has already waited once (now it's refreshing for new watches).</summary>
        private bool waited;

        /// <summary>What MoonSharp evaluates at the pause: the names on its line, then the launcher's watches.</summary>
        private List<DynamicExpression> watchList = new List<DynamicExpression>();
        private int lineNames;
        private List<WatchItem> watched = new List<WatchItem>();

        private static readonly HashSet<string> Keywords = new HashSet<string>
        {
            "and", "break", "do", "else", "elseif", "end", "false", "for", "function", "goto", "if", "in",
            "local", "nil", "not", "or", "repeat", "return", "then", "true", "until", "while", "self",
        };

        private static readonly Regex Name = new Regex(@"(?<![\w.:])[A-Za-z_]\w*(?!\s*[\w(""'{])");

        public ScriptDebugger(string mod, string folder)
        {
            Mod = mod;
            this.folder = folder != null ? LuaDebugger.Normalize(folder) : null;
        }

        /// <summary>A source's file, relative to the mod ("main.lua"); require'd ones come by full path.</summary>
        public string FileOf(SourceCode source)
        {
            string name = LuaDebugger.Normalize(source?.Name);
            if (folder != null && name.StartsWith(folder + "/", StringComparison.OrdinalIgnoreCase))
            {
                name = name.Substring(folder.Length + 1);
            }
            return name;
        }

        /// <summary>Puts the launcher's breakpoints on the sources loaded so far.</summary>
        public void Apply()
        {
            List<SourceCode> loaded;
            lock (sources)
            {
                loaded = sources.ToList();
            }
            foreach (var source in loaded)
            {
                service?.ResetBreakPoints(source, LuaDebugger.LinesOf(Mod, FileOf(source)));
            }
        }

        public DebuggerCaps GetDebuggerCaps() => DebuggerCaps.CanDebugSourceCode | DebuggerCaps.HasLineBasedBreakpoints;

        public void SetDebugService(DebugService debugService) => service = debugService;

        public void SetSourceCode(SourceCode sourceCode)
        {
            lock (sources)
            {
                sources.Add(sourceCode);
            }
            service?.ResetBreakPoints(sourceCode, LuaDebugger.LinesOf(Mod, FileOf(sourceCode)));
        }

        public void SetByteCode(string[] byteCode)
        {
        }

        public bool IsPauseRequested() => LuaDebugger.PauseRequested;

        public bool SignalRuntimeException(ScriptRuntimeException ex) => false;

        public DebuggerAction GetAction(int ip, SourceRef sourceref)
        {
            if (!pausing)
            {
                // MoonSharp also asks at a script's very first instruction: only stop for a
                // breakpoint, a step, or a pause the launcher asked for.
                bool stepped = stepping != DebuggerAction.ActionType.Run;
                bool atBreakpoint = sourceref != null && sourceref.Breakpoint;
                if (!stepped && !atBreakpoint && !LuaDebugger.PauseRequested)
                {
                    return new DebuggerAction { Action = DebuggerAction.ActionType.Run };
                }
                if (sourceref == null && stepped)
                {
                    // Between Lua lines (in C#): keep stepping to the next one.
                    return new DebuggerAction { Action = stepping };
                }
                // MoonSharp works out watched values when it refreshes, before it asks
                // here: ask for one more refresh, with this line's names to watch.
                pausing = true;
                PrepareWatches(sourceref);
                return new DebuggerAction { Action = DebuggerAction.ActionType.Refresh };
            }
            var source = sourceref != null ? service?.OwnerScript?.GetSourceCode(sourceref.SourceIdx) : null;
            string file = FileOf(source);
            int line = sourceref?.FromLine ?? 0;
            var frames = stack.Select(w =>
            {
                var at = w.Location;
                var code = at != null ? service?.OwnerScript?.GetSourceCode(at.SourceIdx) : null;
                string name = string.IsNullOrEmpty(w.Name) ? "(main chunk)" : w.Name;
                // MoonSharp names functions without a name after where they are: "<main.lua:10>".
                if (name.StartsWith("<", StringComparison.Ordinal) && name.EndsWith(">", StringComparison.Ordinal))
                {
                    name = "function at " + name.Substring(1, name.Length - 2);
                }
                return (Name: name, File: FileOf(code), Line: at?.FromLine ?? 0);
            }).ToList();
            var values = locals
                .Where(w => !string.IsNullOrEmpty(w.Name) && !w.Name.StartsWith("(", StringComparison.Ordinal)
                    && w.Name != "_ENV" && w.Name != "...")
                .Select(w => (w.Name, w.Value != null ? Show.Value(w.Value) : "nil"))
                .ToList();
            // The names on the paused line that aren't locals (upvalues, globals), if they hold data.
            foreach (var w in watched.Take(lineNames))
            {
                if (w.Value != null && !w.IsError && !values.Any(v => v.Name == w.Name)
                    && w.Value.Type != DataType.Nil && w.Value.Type != DataType.Function && w.Value.Type != DataType.ClrFunction)
                {
                    values.Add((w.Name, Show.Value(w.Value)));
                }
            }
            var mine = watched.Skip(lineNames)
                .Select(w => (w.Name, w.IsError || w.Value == null ? (w.IsError ? "error" : "nil") : Show.Value(w.Value)))
                .ToList();
            var action = LuaDebugger.Wait(LuaDebugger.Json(Mod, file, line, frames, values, mine), !waited);
            if (action == DebuggerAction.ActionType.Refresh)
            {
                // New watches while paused: evaluate them, then wait again.
                waited = true;
                PrepareWatches(sourceref);
                return new DebuggerAction { Action = action };
            }
            pausing = false;
            waited = false;
            stepping = action;
            return new DebuggerAction { Action = action };
        }

        public void SignalExecutionEnded()
        {
        }

        /// <summary>The names used on the paused line, then the launcher's watches, for MoonSharp to evaluate.</summary>
        private void PrepareWatches(SourceRef at)
        {
            var script = service?.OwnerScript;
            var list = new List<DynamicExpression>();
            var names = new List<string>();
            var code = at != null ? script?.GetSourceCode(at.SourceIdx)?.Code : null;
            if (code != null)
            {
                var lines = code.Split('\n');
                if (at.FromLine >= 1 && at.FromLine <= lines.Length)
                {
                    string text = lines[at.FromLine - 1];
                    int comment = text.IndexOf("--", StringComparison.Ordinal);
                    text = comment >= 0 ? text.Substring(0, comment) : text;
                    text = Regex.Replace(text, @"""(\\.|[^""])*""|'(\\.|[^'])*'", "");
                    names = Name.Matches(text).Cast<Match>().Select(m => m.Value)
                        .Where(n => !Keywords.Contains(n)).Distinct().Take(12).ToList();
                }
            }
            foreach (string name in names)
            {
                try
                {
                    list.Add(script.CreateDynamicExpression(name));
                }
                catch (Exception)
                {
                    // Not something to show.
                }
            }
            lineNames = list.Count;
            foreach (string expression in LuaDebugger.Watches)
            {
                try
                {
                    list.Add(script.CreateDynamicExpression(expression));
                }
                catch (Exception)
                {
                    // A watch that isn't Lua shows as such.
                    list.Add(script.CreateConstantDynamicExpression(expression, DynValue.NewString("not an expression")));
                }
            }
            watchList = list;
            watched = new List<WatchItem>();
        }

        public void Update(WatchType watchType, IEnumerable<WatchItem> items)
        {
            if (watchType == WatchType.Watches)
            {
                watched = items?.ToList() ?? new List<WatchItem>();
            }
            else if (watchType == WatchType.CallStack)
            {
                stack = items?.ToList() ?? new List<WatchItem>();
            }
            else if (watchType == WatchType.Locals)
            {
                locals = items?.ToList() ?? new List<WatchItem>();
            }
        }

        public List<DynamicExpression> GetWatchItems() => watchList;

        public void RefreshBreakpoints(IEnumerable<SourceRef> refs)
        {
        }
    }
}
