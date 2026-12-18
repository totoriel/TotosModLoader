using System;
using System.Reflection;
using MoonSharp.Interpreter;
using TotosModLoader.Scripting;

namespace TotosModLoader.Lua
{
    /// <summary>A Lua mod, for what needs its Lua state (hooks, delegates).</summary>
    internal interface ILuaOwner : IHookOwner
    {
        Script Script { get; }
    }

    /// <summary>
    /// A Lua function hooked with before() or after() (shared/Hooks.cs runs it).
    /// before: fn(self, args); return false to skip the game's method, false, value to also
    /// give its result; changing args[n] changes what it gets. after: fn(self, args, result);
    /// return a value to replace the result; changing a ref or out args[n] changes what the
    /// caller gets.
    /// </summary>
    internal sealed class LuaHookFunction : IHookFunction
    {
        private readonly ILuaOwner owner;
        private readonly Closure fn;

        public LuaHookFunction(ILuaOwner owner, Closure fn)
        {
            this.owner = owner;
            this.fn = fn;
        }

        public HookOutcome Run(object instance, object[] args, MethodBase method, object result, bool after)
        {
            var script = owner.Script ?? fn.OwnerScript;
            var returns = method is MethodInfo info ? info.ReturnType : typeof(void);
            var table = new Table(script);
            var before = new DynValue[args?.Length ?? 0];
            for (int i = 0; i < before.Length; i++)
            {
                before[i] = Values.ToLua(script, args[i]);
                table.Set(i + 1, before[i]);
            }
            var answer = after
                ? fn.Call(Values.ToLua(script, instance), DynValue.NewTable(table),
                    returns == typeof(void) ? DynValue.Nil : Values.ToLua(script, result))
                : fn.Call(Values.ToLua(script, instance), DynValue.NewTable(table));

            var outcome = new HookOutcome { Changed = WriteBack(table, before, args, method, onlyByRef: after) };
            var first = answer.Type == DataType.Tuple ? (answer.Tuple.Length > 0 ? answer.Tuple[0] : DynValue.Nil) : answer;
            if (!after)
            {
                if (first.Type == DataType.Boolean && !first.Boolean)
                {
                    outcome.Skip = true;
                    if (returns != typeof(void) && answer.Type == DataType.Tuple && answer.Tuple.Length > 1)
                    {
                        outcome.HasResult = true;
                        outcome.Result = Values.ToClr(answer.Tuple[1], returns);
                    }
                }
            }
            else if (returns != typeof(void) && !first.IsNil())
            {
                outcome.HasResult = true;
                outcome.Result = Values.ToClr(first, returns);
            }
            return outcome;
        }

        /// <summary>Puts the arguments the function changed into <paramref name="args"/>; says which.</summary>
        private static bool[] WriteBack(Table table, DynValue[] before, object[] args, MethodBase method, bool onlyByRef)
        {
            if (args == null)
            {
                return null;
            }
            var changed = new bool[args.Length];
            var parameters = method.GetParameters();
            for (int i = 0; i < args.Length && i < parameters.Length; i++)
            {
                var now = table.Get(i + 1);
                bool byRef = parameters[i].ParameterType.IsByRef;
                if ((byRef || !onlyByRef) && !ReferenceEquals(now, before[i]) && !now.Equals(before[i]))
                {
                    args[i] = Values.ToClr(now, parameters[i].ParameterType);
                    changed[i] = true;
                }
            }
            return changed;
        }
    }
}
