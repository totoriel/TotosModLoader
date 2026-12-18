using System;
using System.Collections.Generic;
using System.Reflection;
using IronPython.Runtime;
using Microsoft.Scripting.Hosting;
using TotosModLoader.Scripting;

namespace TotosModLoader.Python
{
    /// <summary>A Python mod, for what needs its engine (hooks, routines).</summary>
    internal interface IPyOwner : IHookOwner
    {
        /// <summary>Calls Python functions and converts values; null once the mod stopped.</summary>
        ObjectOperations Ops { get; }
    }

    /// <summary>
    /// A Python function hooked with before() or after() (shared/Hooks.cs runs it).
    /// before: fn(self, args); return False to skip the game's method, (False, value) to
    /// also give its result; changing args[n] changes what it gets. after: fn(self, args,
    /// result); return a value to replace the result; changing a ref or out args[n] changes
    /// what the caller gets. A function may leave the last arguments out.
    /// </summary>
    internal sealed class PythonHookFunction : IHookFunction
    {
        private readonly IPyOwner owner;
        private readonly object fn;
        private readonly int? takes;

        public PythonHookFunction(IPyOwner owner, object fn, int? takes)
        {
            this.owner = owner;
            this.fn = fn;
            this.takes = takes;
        }

        public HookOutcome Run(object instance, object[] args, MethodBase method, object result, bool after)
        {
            var ops = owner.Ops;
            if (ops == null)
            {
                return default;
            }
            var returns = method is MethodInfo info ? info.ReturnType : typeof(void);
            var list = new PythonList();
            var before = args ?? new object[0];
            foreach (var arg in before)
            {
                list.append(arg);
            }
            before = (object[])before.Clone();
            var given = new List<object> { instance, list };
            if (after)
            {
                given.Add(returns == typeof(void) ? null : result);
            }
            if (takes.HasValue && takes.Value < given.Count)
            {
                given.RemoveRange(Math.Max(0, takes.Value), given.Count - Math.Max(0, takes.Value));
            }
            object answer = ops.Invoke(fn, given.ToArray());

            var outcome = new HookOutcome { Changed = WriteBack(ops, list, before, args, method, onlyByRef: after) };
            if (!after)
            {
                object value = null;
                bool skip = answer is bool no && !no;
                if (answer is PythonTuple tuple && tuple.Count > 0 && tuple[0] is bool first && !first)
                {
                    skip = true;
                    if (tuple.Count > 1)
                    {
                        value = tuple[1];
                        outcome.HasResult = returns != typeof(void);
                    }
                }
                outcome.Skip = skip;
                if (outcome.HasResult)
                {
                    outcome.Result = Convert(ops, value, returns);
                }
            }
            else if (returns != typeof(void) && answer != null)
            {
                outcome.HasResult = true;
                outcome.Result = Convert(ops, answer, returns);
            }
            return outcome;
        }

        /// <summary>Puts the arguments the function changed into <paramref name="args"/>; says which.</summary>
        private static bool[] WriteBack(ObjectOperations ops, PythonList list, object[] before, object[] args, MethodBase method, bool onlyByRef)
        {
            if (args == null)
            {
                return null;
            }
            var changed = new bool[args.Length];
            var parameters = method.GetParameters();
            for (int i = 0; i < args.Length && i < parameters.Length && i < list.Count; i++)
            {
                var now = list[i];
                bool byRef = parameters[i].ParameterType.IsByRef;
                if ((byRef || !onlyByRef) && !ReferenceEquals(now, before[i]) && !Equals(now, before[i]))
                {
                    args[i] = Convert(ops, now, parameters[i].ParameterType);
                    changed[i] = true;
                }
            }
            return changed;
        }

        /// <summary>A Python value as a parameter or result of <paramref name="type"/>.</summary>
        public static object Convert(ObjectOperations ops, object value, Type type)
        {
            if (type.IsByRef)
            {
                type = type.GetElementType();
            }
            if (value == null)
            {
                return type.IsValueType ? Activator.CreateInstance(type) : null;
            }
            if (type == typeof(object) || type.IsInstanceOfType(value))
            {
                return value;
            }
            return ops.ConvertTo(value, type);
        }
    }
}
