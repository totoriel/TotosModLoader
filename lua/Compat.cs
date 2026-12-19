using System;
using System.Collections.Generic;
using System.Text;
using MoonSharp.Interpreter;

namespace TotosModLoader.Lua
{
    /// <summary>
    /// What Lua 5.3 and 5.4 added to the standard library, for MoonSharp's Lua 5.2: utf8,
    /// math.tointeger and friends, table.move, coroutine.isyieldable and coroutine.close.
    /// (Their new syntax, // and the bitwise operators, is rewritten by the launcher.)
    /// MoonSharp's strings are .NET text: positions count UTF-16 characters, not bytes.
    /// Doesn't need Unity.
    /// </summary>
    internal static class Compat
    {
        public const string Lua = @"
-- Lua 5.2's numbers are all floats: whole ones up to 2^53 count as integers here.
math.maxinteger = 9007199254740991
math.mininteger = -9007199254740991
function math.tointeger(x)
    if type(x) == 'number' and x == math.floor(x) and x >= math.mininteger and x <= math.maxinteger then return x end
    return nil
end
function math.type(x)
    if type(x) ~= 'number' then return nil end
    if math.tointeger(x) then return 'integer' end
    return 'float'
end
function math.ult(m, n)
    if m < 0 then m = m + 18446744073709551616 end
    if n < 0 then n = n + 18446744073709551616 end
    return m < n
end
if not table.move then
    function table.move(a1, f, e, t, a2)
        a2 = a2 or a1
        if e >= f then
            if t > e or t <= f or a1 ~= a2 then
                for i = 0, e - f do a2[t + i] = a1[f + i] end
            else
                for i = e - f, 0, -1 do a2[t + i] = a1[f + i] end
            end
        end
        return a2
    end
end
if not coroutine.isyieldable then
    function coroutine.isyieldable()
        local _, main = coroutine.running()
        return not main
    end
end
if not coroutine.close then
    function coroutine.close(co)
        return coroutine.status(co) ~= 'running'
    end
end
";

        /// <summary>Adds utf8 (in C#: it works on whole characters) and the Lua above.</summary>
        public static void Register(Script script)
        {
            var utf8 = new Table(script);
            utf8["charpattern"] = ".";
            utf8["char"] = new CallbackFunction((context, args) =>
            {
                var text = new StringBuilder();
                for (int i = 0; i < args.Count; i++)
                {
                    text.Append(char.ConvertFromUtf32((int)args.AsType(i, "char", DataType.Number).Number));
                }
                return DynValue.NewString(text.ToString());
            }, "char");
            utf8["len"] = new CallbackFunction((context, args) =>
            {
                string s = args.AsType(0, "len", DataType.String).String;
                var (from, to) = Range(s, args, 1, 1, -1);
                int count = 0;
                for (int i = from; i <= to; i++)
                {
                    if (i > from && char.IsLowSurrogate(s[i]) && char.IsHighSurrogate(s[i - 1]))
                    {
                        continue;
                    }
                    count++;
                }
                return DynValue.NewNumber(count);
            }, "len");
            utf8["codepoint"] = new CallbackFunction((context, args) =>
            {
                string s = args.AsType(0, "codepoint", DataType.String).String;
                int first = args.Count > 1 && args[1].Type == DataType.Number ? (int)args[1].Number : 1;
                var (from, to) = Range(s, args, 1, 1, first);
                var points = new List<DynValue>();
                for (int i = from; i <= to && i < s.Length; i++)
                {
                    int point = char.ConvertToUtf32(s, i);
                    points.Add(DynValue.NewNumber(point));
                    if (point > 0xFFFF)
                    {
                        i++;
                    }
                }
                return DynValue.NewTuple(points.ToArray());
            }, "codepoint");
            utf8["codes"] = new CallbackFunction((context, args) =>
            {
                string s = args.AsType(0, "codes", DataType.String).String;
                int at = 0;
                var next = new CallbackFunction((c, a) =>
                {
                    if (at >= s.Length)
                    {
                        return DynValue.Nil;
                    }
                    int position = at + 1;
                    int point = char.ConvertToUtf32(s, at);
                    at += point > 0xFFFF ? 2 : 1;
                    return DynValue.NewTuple(DynValue.NewNumber(position), DynValue.NewNumber(point));
                });
                return DynValue.NewTuple(DynValue.NewCallback(next), DynValue.Nil, DynValue.Nil);
            }, "codes");
            utf8["offset"] = new CallbackFunction((context, args) =>
            {
                string s = args.AsType(0, "offset", DataType.String).String;
                int n = (int)args.AsType(1, "offset", DataType.Number).Number;
                int i = args.Count > 2 && args[2].Type == DataType.Number ? (int)args[2].Number : (n >= 0 ? 1 : s.Length + 1);
                int at = (i < 0 ? s.Length + i + 1 : i) - 1;
                bool Starts(int k) => k >= s.Length || !(char.IsLowSurrogate(s[k]) && k > 0 && char.IsHighSurrogate(s[k - 1]));
                if (n == 0)
                {
                    while (at > 0 && !Starts(at))
                    {
                        at--;
                    }
                    return DynValue.NewNumber(at + 1);
                }
                if (n > 0)
                {
                    for (int left = n - 1; left > 0; left--)
                    {
                        do
                        {
                            at++;
                        }
                        while (at < s.Length && !Starts(at));
                        if (at > s.Length)
                        {
                            return DynValue.Nil;
                        }
                    }
                    return at <= s.Length ? DynValue.NewNumber(at + 1) : DynValue.Nil;
                }
                for (int left = -n; left > 0; left--)
                {
                    do
                    {
                        at--;
                    }
                    while (at > 0 && !Starts(at));
                    if (at < 0)
                    {
                        return DynValue.Nil;
                    }
                }
                return DynValue.NewNumber(at + 1);
            }, "offset");
            script.Globals["utf8"] = utf8;
            script.DoString(Lua, null, "runtime");
        }

        /// <summary>Lua's i, j positions (from 1; negative ones from the end) as 0-based indices.</summary>
        private static (int From, int To) Range(string s, CallbackArguments args, int at, int i, int j)
        {
            if (args.Count > at && args[at].Type == DataType.Number)
            {
                i = (int)args[at].Number;
            }
            if (args.Count > at + 1 && args[at + 1].Type == DataType.Number)
            {
                j = (int)args[at + 1].Number;
            }
            int from = (i < 0 ? s.Length + i + 1 : i) - 1;
            int to = (j < 0 ? s.Length + j + 1 : j) - 1;
            return (Math.Max(0, from), Math.Min(s.Length - 1, to));
        }
    }
}
