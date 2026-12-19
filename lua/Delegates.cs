using System;
using System.Collections.Generic;
using System.Linq;
using System.Linq.Expressions;
using System.Reflection;
using MoonSharp.Interpreter;
using TotosModLoader.Scripting;

namespace TotosModLoader.Lua
{
    /// <summary>
    /// Lua functions as C# delegates of any type (UnityAction, Action&lt;T&gt;, the game's
    /// own…), so scripts can listen to buttons and events. A delegate made for a mod that
    /// has since started again does nothing: its old functions belong to a script that's gone.
    /// Doesn't need Unity.
    /// </summary>
    internal static class Delegates
    {
        /// <summary>Which mod each script belongs to (so a function knows whom to report to).</summary>
        private static readonly Dictionary<Script, ILuaOwner> Owners = new Dictionary<Script, ILuaOwner>();

        private static readonly HashSet<Type> Registered = new HashSet<Type>();

        private static readonly MethodInfo RunMethod =
            typeof(Delegates).GetMethod(nameof(Run), BindingFlags.NonPublic | BindingFlags.Static);

        public static void Own(Script script, ILuaOwner owner)
        {
            lock (Owners)
            {
                Owners[script] = owner;
            }
        }

        public static void Forget(Script script)
        {
            lock (Owners)
            {
                Owners.Remove(script);
            }
        }

        private static ILuaOwner OwnerOf(Closure fn)
        {
            lock (Owners)
            {
                return fn.OwnerScript != null && Owners.TryGetValue(fn.OwnerScript, out var owner) ? owner : null;
            }
        }

        private sealed class Target
        {
            public Closure Fn;
            public Script Script;
            public ILuaOwner Owner;
            public string Where;
        }

        /// <summary>A delegate of <paramref name="type"/> that calls <paramref name="fn"/>.</summary>
        public static Delegate Make(Type type, Closure fn, string where)
        {
            if (!typeof(Delegate).IsAssignableFrom(type) || type == typeof(Delegate) || type == typeof(MulticastDelegate))
            {
                throw new ScriptRuntimeException(Types.Short(type) + " isn't a kind of function.");
            }
            var invoke = type.GetMethod("Invoke");
            var parameters = invoke.GetParameters()
                .Select(p => Expression.Parameter(p.ParameterType, p.Name))
                .ToArray();
            var args = Expression.NewArrayInit(
                typeof(object),
                parameters.Select(p => (Expression)Expression.Convert(
                    p.Type.IsByRef ? Expression.Convert(p, p.Type.GetElementType()) : (Expression)p,
                    typeof(object))));
            var target = new Target { Fn = fn, Script = fn.OwnerScript, Owner = OwnerOf(fn), Where = where };
            Expression call = Expression.Call(RunMethod, Expression.Constant(target), Expression.Constant(invoke.ReturnType, typeof(Type)), args);
            if (invoke.ReturnType != typeof(void))
            {
                call = Expression.Convert(call, invoke.ReturnType);
            }
            return Expression.Lambda(type, call, parameters).Compile();
        }

        private static object Run(Target target, Type returns, object[] args)
        {
            object nothing = returns != typeof(void) && returns.IsValueType ? Activator.CreateInstance(returns) : null;
            var owner = target.Owner;
            // The mod started again (or stopped): this function is from its old script.
            if (owner == null || owner.Script != target.Script)
            {
                return nothing;
            }
            lock (owner.Sync)
            {
                try
                {
                    var answer = target.Fn.Call(args.Select(a => Values.ToLua(target.Script, a)).ToArray());
                    if (returns == typeof(void))
                    {
                        return null;
                    }
                    var first = answer.Type == DataType.Tuple ? (answer.Tuple.Length > 0 ? answer.Tuple[0] : DynValue.Nil) : answer;
                    return Values.ToClr(first, returns) ?? nothing;
                }
                catch (Exception e)
                {
                    owner.Report(target.Where, e);
                    return nothing;
                }
            }
        }

        /// <summary>
        /// Lets MoonSharp hand Lua functions to C# wherever a delegate of these types is
        /// expected (button.onClick:AddListener(function() … end)).
        /// </summary>
        public static void Teach(IEnumerable<Type> types)
        {
            var converters = Script.GlobalOptions.CustomConverters;
            foreach (var type in types)
            {
                if (type == null || type.IsGenericTypeDefinition || !typeof(Delegate).IsAssignableFrom(type)
                    || type == typeof(Delegate) || type == typeof(MulticastDelegate) || type.ContainsGenericParameters)
                {
                    continue;
                }
                lock (Registered)
                {
                    if (!Registered.Add(type))
                    {
                        continue;
                    }
                }
                var delegateType = type;
                converters.SetScriptToClrCustomConversion(DataType.Function, delegateType,
                    value => Make(delegateType, value.Function, "a function given to " + Types.Short(delegateType)));
            }
        }

        /// <summary>Every delegate type an assembly declares (not the generic ones).</summary>
        public static IEnumerable<Type> In(Assembly assembly)
        {
            Type[] types;
            try
            {
                types = assembly.GetTypes();
            }
            catch (ReflectionTypeLoadException e)
            {
                types = e.Types.Where(t => t != null).ToArray();
            }
            catch (Exception)
            {
                yield break;
            }
            foreach (var type in types)
            {
                if (type.BaseType == typeof(MulticastDelegate) && !type.IsGenericTypeDefinition)
                {
                    yield return type;
                }
            }
        }
    }
}
