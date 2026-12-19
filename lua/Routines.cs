using System;
using System.Collections.Generic;
using System.IO;
using System.Linq;
using System.Text;
using MoonSharp.Interpreter;
using TotosModLoader.Scripting;

namespace TotosModLoader.Lua
{
    /// <summary>
    /// start(function() … wait(2) … end): Lua coroutines the runtime resumes when their
    /// wait is over. wait() and wait_until() are Lua (see <see cref="Prelude"/>): they
    /// yield how long to wait. Doesn't need Unity: the host passes the time in.
    /// </summary>
    internal sealed class Routines
    {
        /// <summary>Lua the runtime adds to every script, before the mod's own.</summary>
        public const string Prelude = @"
function wait(seconds)
    local _, main = coroutine.running()
    if main then error('wait() only works inside start(function() ... end)', 2) end
    coroutine.yield(seconds or 0)
end

function wait_until(test)
    local _, main = coroutine.running()
    if main then error('wait_until() only works inside start(function() ... end)', 2) end
    while not test() do coroutine.yield(0) end
end
";

        private readonly List<(DynValue Co, double Due)> running = new List<(DynValue, double)>();

        public int Count => running.Count;

        /// <summary>Starts a function as a coroutine; its first part runs on the next tick.</summary>
        public void Start(Script script, Closure fn, double now) =>
            running.Add((script.CreateCoroutine(DynValue.NewClosure(fn)), now));

        public void Clear() => running.Clear();

        /// <summary>Resumes every coroutine whose wait is over.</summary>
        public void Tick(double now, IHookOwner owner)
        {
            for (int i = 0; i < running.Count; i++)
            {
                var (co, due) = running[i];
                if (due > now)
                {
                    continue;
                }
                double? next = null;
                lock (owner.Sync)
                {
                    try
                    {
                        var yielded = co.Coroutine.Resume();
                        if (co.Coroutine.State != CoroutineState.Dead)
                        {
                            next = now + Math.Max(0, yielded.Type == DataType.Number ? yielded.Number : 0);
                        }
                    }
                    catch (Exception e)
                    {
                        owner.Report("start", e);
                    }
                }
                if (next.HasValue)
                {
                    running[i] = (co, next.Value);
                }
                else
                {
                    running.RemoveAt(i--);
                }
            }
        }
    }

    /// <summary>Lua values as text for the console: 42, "hi", {1, 2, x = 3}, Hornet (HeroController).</summary>
    internal static class Show
    {
        public static string Value(DynValue value, int depth = 0)
        {
            switch (value.Type)
            {
                case DataType.Nil:
                case DataType.Void:
                    return "nil";
                case DataType.Boolean:
                    return value.Boolean ? "true" : "false";
                case DataType.Number:
                    return value.Number.ToString("R", System.Globalization.CultureInfo.InvariantCulture);
                case DataType.String:
                    return "\"" + value.String + "\"";
                case DataType.Tuple:
                    return string.Join(", ", value.Tuple.Select(v => Value(v, depth)));
                case DataType.Function:
                case DataType.ClrFunction:
                    return "function";
                case DataType.Table:
                    return depth > 1 ? "{…}" : Table(value.Table, depth);
                case DataType.UserData:
                {
                    var o = value.UserData.Object;
                    if (o == null)
                    {
                        return value.UserData.Descriptor?.Type is Type type ? "class " + type.FullName : "userdata";
                    }
                    string text;
                    try
                    {
                        text = o.ToString();
                    }
                    catch (Exception)
                    {
                        text = "?";
                    }
                    string kind = Types.Short(o.GetType());
                    if (text == o.GetType().FullName || text == kind)
                    {
                        return kind;
                    }
                    // Unity's objects already say what they are: "Hud (UnityEngine.GameObject)".
                    return text.EndsWith("(" + o.GetType().FullName + ")", StringComparison.Ordinal) ? text : text + " (" + kind + ")";
                }
                default:
                    return value.ToPrintString();
            }
        }

        private static string Table(Table table, int depth)
        {
            // The list part first, in order, then the named entries.
            var parts = new List<string>();
            int length = table.Length;
            for (int i = 1; i <= length && parts.Count <= 20; i++)
            {
                parts.Add(Value(table.Get(i), depth + 1));
            }
            foreach (var pair in table.Pairs)
            {
                if (parts.Count > 20)
                {
                    break;
                }
                bool listed = pair.Key.Type == DataType.Number && pair.Key.Number >= 1 && pair.Key.Number <= length
                    && pair.Key.Number % 1 == 0;
                if (!listed)
                {
                    parts.Add((pair.Key.Type == DataType.String ? pair.Key.String : "[" + Value(pair.Key, depth + 1) + "]")
                        + " = " + Value(pair.Value, depth + 1));
                }
            }
            if (parts.Count > 20)
            {
                parts[20] = "…";
            }
            return "{" + string.Join(", ", parts) + "}";
        }
    }
}
