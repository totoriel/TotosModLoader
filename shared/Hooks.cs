using System;
using System.Collections.Generic;
using System.Linq;
using System.Reflection;
using System.Reflection.Emit;
using System.Runtime.ExceptionServices;
using HarmonyLib;

namespace TotosModLoader.Scripting
{
    /// <summary>A script mod, as hooks see it (lets this file work without Unity, for tests).</summary>
    internal interface IHookOwner
    {
        /// <summary>Taken while its scripts run: a script must never run on two threads at once.</summary>
        object Sync { get; }

        /// <summary>Tells the modder that something they wrote failed.</summary>
        void Report(string where, Exception error);
    }

    /// <summary>What a hook function decided.</summary>
    internal struct HookOutcome
    {
        /// <summary>before: don't run the game's method.</summary>
        public bool Skip;

        /// <summary>A result to give instead (already the method's return type).</summary>
        public bool HasResult;
        public object Result;

        /// <summary>
        /// Arguments the function changed (put into args, already of their parameters'
        /// types), by index.
        /// </summary>
        public bool[] Changed;
    }

    /// <summary>A function in a script's language, hooked on one of the game's methods.</summary>
    internal interface IHookFunction
    {
        /// <summary>
        /// Runs it with the object, the arguments (it may change them in place) and, after
        /// the method, its result.
        /// </summary>
        HookOutcome Run(object instance, object[] args, MethodBase method, object result, bool after);
    }

    /// <summary>
    /// before() and after(): script functions that run around the game's own methods. Each
    /// hooked method gets one Harmony patch that calls whichever functions are hooked on it
    /// right now, so mods can reload without patching the game again. Shared by the Lua and
    /// Python runtimes (each has its own copy, and its own patches).
    /// </summary>
    internal static class Hooks
    {
        private sealed class Entry
        {
            public IHookOwner Owner;
            public IHookFunction Fn;
            public string Target;
        }

        private static readonly Dictionary<MethodBase, List<Entry>> BeforeHooks = new Dictionary<MethodBase, List<Entry>>();
        private static readonly Dictionary<MethodBase, List<Entry>> AfterHooks = new Dictionary<MethodBase, List<Entry>>();
        private static readonly HashSet<MethodBase> Patched = new HashSet<MethodBase>();
        private static readonly object Gate = new object();
        private static Harmony harmony;

        /// <summary>
        /// A call the runtime makes itself, with arguments a hook changed: its hooks already ran.
        /// </summary>
        [ThreadStatic]
        private static MethodBase calling;

        /// <summary>Hooks every method called <paramref name="target"/> ("Class.Method"). Returns how many.</summary>
        public static int Add(IHookOwner owner, string target, IHookFunction fn, bool after)
        {
            var methods = Resolve(target);
            foreach (var method in methods)
            {
                lock (Gate)
                {
                    var map = after ? AfterHooks : BeforeHooks;
                    if (!map.TryGetValue(method, out var list))
                    {
                        map[method] = list = new List<Entry>();
                    }
                    list.Add(new Entry { Owner = owner, Fn = fn, Target = target });
                }
                Patch(method);
            }
            return methods.Count;
        }

        /// <summary>Takes away a mod's hooks (when it reloads or goes away).</summary>
        public static void Remove(IHookOwner owner)
        {
            lock (Gate)
            {
                foreach (var list in BeforeHooks.Values.Concat(AfterHooks.Values))
                {
                    list.RemoveAll(e => e.Owner == owner);
                }
            }
        }

        private static void Drop(Entry entry)
        {
            lock (Gate)
            {
                foreach (var list in BeforeHooks.Values.Concat(AfterHooks.Values))
                {
                    list.Remove(entry);
                }
            }
        }

        /// <summary>"Class.Method": every method with that name (all its overloads).</summary>
        public static List<MethodBase> Resolve(string target)
        {
            int dot = target?.LastIndexOf('.') ?? -1;
            if (dot <= 0 || dot == target.Length - 1)
            {
                throw new ScriptProblem(
                    "Name the method as \"Class.Method\", like \"HeroController.TakeDamage\" (got “" + target + "”).");
            }
            var type = Types.Find(target.Substring(0, dot));
            string name = target.Substring(dot + 1);
            const BindingFlags all = BindingFlags.Public | BindingFlags.NonPublic | BindingFlags.Instance
                | BindingFlags.Static | BindingFlags.DeclaredOnly;
            // "Class.new" is its constructors: code that runs as each one is made.
            var methods = name == "new"
                ? type.GetConstructors(BindingFlags.Public | BindingFlags.NonPublic | BindingFlags.Instance)
                    .Cast<MethodBase>()
                    .ToList()
                : type.GetMethods(all)
                    .Where(m => m.Name == name && !m.IsAbstract && !m.IsGenericMethodDefinition)
                    .Cast<MethodBase>()
                    .ToList();
            if (methods.Count == 0)
            {
                bool property = type.GetProperty(name, all) != null;
                throw new ScriptProblem(property
                    ? Types.Short(type) + "." + name + " is a property: hook \"" + Types.Short(type) + ".get_" + name
                        + "\" (when it's read) or \"" + Types.Short(type) + ".set_" + name + "\" (when it's changed)."
                    : Types.Short(type) + " has no method called “" + name + "”.");
            }
            return methods;
        }

        private static void Patch(MethodBase method)
        {
            lock (Gate)
            {
                if (!Patched.Add(method))
                {
                    return;
                }
            }
            harmony = harmony ?? new Harmony("com.totosmodloader.scripting.hooks." + typeof(Hooks).Assembly.GetName().Name);
            if (method.GetParameters().Any(p => p.ParameterType.IsByRef))
            {
                // HarmonyX writes a postfix's __args back to ref and out arguments without
                // reading them again after the method ran, which would undo the method's own
                // results. These patches name those arguments, so they can keep __args current.
                var (prefix, postfix) = ByRefPatches.Make(method);
                harmony.Patch(method, prefix: new HarmonyMethod(prefix), postfix: new HarmonyMethod(postfix));
                return;
            }
            bool returns = method is MethodInfo info && info.ReturnType != typeof(void);
            // Harmony fills in parameters by name, and some only exist for some methods.
            string variant = (method.IsStatic ? "Static" : "Instance") + (returns ? "Value" : "Void");
            harmony.Patch(
                method,
                prefix: new HarmonyMethod(AccessTools.Method(typeof(Hooks), "Before" + variant)),
                postfix: new HarmonyMethod(AccessTools.Method(typeof(Hooks), "After" + variant)));
        }

        // --- What Harmony calls: one of each kind of method ---
        // (__state carries "the hooks already ran" from a call's prefix to its postfix.)

        private static bool BeforeInstanceValue(object __instance, object[] __args, MethodBase __originalMethod, ref object __result, out bool __state) =>
            RunBefore(__instance, __args, __originalMethod, ref __result, out __state);

        private static bool BeforeInstanceVoid(object __instance, object[] __args, MethodBase __originalMethod, out bool __state)
        {
            object ignored = null;
            return RunBefore(__instance, __args, __originalMethod, ref ignored, out __state);
        }

        private static bool BeforeStaticValue(object[] __args, MethodBase __originalMethod, ref object __result, out bool __state) =>
            RunBefore(null, __args, __originalMethod, ref __result, out __state);

        private static bool BeforeStaticVoid(object[] __args, MethodBase __originalMethod, out bool __state)
        {
            object ignored = null;
            return RunBefore(null, __args, __originalMethod, ref ignored, out __state);
        }

        private static void AfterInstanceValue(object __instance, object[] __args, MethodBase __originalMethod, ref object __result, bool __state)
        {
            if (!__state)
            {
                RunAfter(__instance, __args, __originalMethod, ref __result);
            }
        }

        private static void AfterInstanceVoid(object __instance, object[] __args, MethodBase __originalMethod, bool __state)
        {
            object ignored = null;
            if (!__state)
            {
                RunAfter(__instance, __args, __originalMethod, ref ignored);
            }
        }

        private static void AfterStaticValue(object[] __args, MethodBase __originalMethod, ref object __result, bool __state)
        {
            if (!__state)
            {
                RunAfter(null, __args, __originalMethod, ref __result);
            }
        }

        private static void AfterStaticVoid(object[] __args, MethodBase __originalMethod, bool __state)
        {
            object ignored = null;
            if (!__state)
            {
                RunAfter(null, __args, __originalMethod, ref ignored);
            }
        }

        private static List<Entry> Hooked(Dictionary<MethodBase, List<Entry>> map, MethodBase method)
        {
            lock (Gate)
            {
                return map.TryGetValue(method, out var list) && list.Count > 0 ? list.ToList() : null;
            }
        }

        private static Type ReturnType(MethodBase method) =>
            method is MethodInfo info ? info.ReturnType : typeof(void);

        /// <summary>
        /// The before hooks: one can skip the game's method (and give its result), and
        /// change the arguments it gets.
        /// </summary>
        internal static bool RunBefore(object instance, object[] args, MethodBase method, ref object result, out bool alreadyRan)
        {
            alreadyRan = calling == method;
            if (alreadyRan)
            {
                calling = null;
                return true;
            }
            var hooks = Hooked(BeforeHooks, method);
            if (hooks == null)
            {
                return true;
            }
            bool runOriginal = true;
            bool changed = false;
            var parameters = method.GetParameters();
            foreach (var hook in hooks)
            {
                lock (hook.Owner.Sync)
                {
                    try
                    {
                        var outcome = hook.Fn.Run(instance, args, method, null, false);
                        for (int i = 0; outcome.Changed != null && i < outcome.Changed.Length && i < parameters.Length; i++)
                        {
                            // HarmonyX hands changed ref and out arguments on by itself.
                            changed |= outcome.Changed[i] && !parameters[i].ParameterType.IsByRef;
                        }
                        if (outcome.Skip)
                        {
                            runOriginal = false;
                            var returns = ReturnType(method);
                            if (returns != typeof(void))
                            {
                                result = outcome.HasResult ? outcome.Result
                                    : returns.IsValueType ? Activator.CreateInstance(returns) : null;
                            }
                        }
                    }
                    catch (Exception e)
                    {
                        Drop(hook);
                        hook.Owner.Report("before(\"" + hook.Target + "\")", e);
                    }
                }
            }
            if (runOriginal && changed)
            {
                // HarmonyX doesn't hand changed arguments on to the game's method, so call it
                // with them here (its hooks already ran) and skip the call that came in.
                result = CallWith(instance, args, method);
                return false;
            }
            return runOriginal;
        }

        private static object CallWith(object instance, object[] args, MethodBase method)
        {
            calling = method;
            try
            {
                return method.Invoke(instance, args);
            }
            catch (TargetInvocationException e) when (e.InnerException != null)
            {
                // The game's own error, as if nothing were in between.
                ExceptionDispatchInfo.Capture(e.InnerException).Throw();
                throw;
            }
            finally
            {
                calling = null;
            }
        }

        /// <summary>The after hooks: one can replace the result, and set ref and out arguments.</summary>
        internal static void RunAfter(object instance, object[] args, MethodBase method, ref object result)
        {
            var hooks = Hooked(AfterHooks, method);
            if (hooks == null)
            {
                return;
            }
            foreach (var hook in hooks)
            {
                lock (hook.Owner.Sync)
                {
                    try
                    {
                        var outcome = hook.Fn.Run(instance, args, method, result, true);
                        if (outcome.HasResult && ReturnType(method) != typeof(void))
                        {
                            result = outcome.Result;
                        }
                    }
                    catch (Exception e)
                    {
                        Drop(hook);
                        hook.Owner.Report("after(\"" + hook.Target + "\")", e);
                    }
                }
            }
        }
    }

    /// <summary>What generated patches call (they live in another assembly, so this is public).</summary>
    public static class HookCalls
    {
        public static bool Before(object instance, object[] args, MethodBase method, ref object result, out bool alreadyRan) =>
            Hooks.RunBefore(instance, args, method, ref result, out alreadyRan);

        public static void After(object instance, object[] args, MethodBase method, ref object result, bool alreadyRan)
        {
            if (!alreadyRan)
            {
                Hooks.RunAfter(instance, args, method, ref result);
            }
        }
    }

    /// <summary>
    /// Patch methods made at run time for a method with ref or out arguments: the prefix
    /// forwards to <see cref="HookCalls.Before"/>; the postfix first copies the arguments'
    /// current values into __args (the method may have changed them), runs the after hooks,
    /// then copies __args back into the arguments.
    /// </summary>
    internal static class ByRefPatches
    {
        private static ModuleBuilder module;
        private static int count;

        public static (MethodInfo Prefix, MethodInfo Postfix) Make(MethodBase method)
        {
            if (module == null)
            {
                var assembly = AssemblyBuilder.DefineDynamicAssembly(new AssemblyName("TotosModLoader.Lua.Patches"), AssemblyBuilderAccess.Run);
                module = assembly.DefineDynamicModule("Patches");
            }
            var type = module.DefineType("Patch" + count++, TypeAttributes.Public | TypeAttributes.Sealed | TypeAttributes.Abstract);
            bool isStatic = method.IsStatic;
            var returnType = method is MethodInfo info ? info.ReturnType : typeof(void);
            bool returns = returnType != typeof(void);
            var parameters = method.GetParameters();

            // The parameters Harmony fills in by name, shared by both patches.
            var common = new List<(Type Type, string Name)>();
            if (!isStatic)
            {
                common.Add((typeof(object), "__instance"));
            }
            common.Add((typeof(object[]), "__args"));
            common.Add((typeof(MethodBase), "__originalMethod"));
            if (returns)
            {
                common.Add((typeof(object).MakeByRefType(), "__result"));
            }

            // bool Prefix(…, out bool __state)
            var prefixParams = new List<(Type Type, string Name)>(common) { (typeof(bool).MakeByRefType(), "__state") };
            var prefix = Define(type, "Prefix", typeof(bool), prefixParams);
            var il = prefix.GetILGenerator();
            var scratch = il.DeclareLocal(typeof(object));
            EmitCommon(il, isStatic, returns, scratch);
            il.Emit(OpCodes.Ldarg, prefixParams.Count - 1);
            il.Emit(OpCodes.Call, typeof(HookCalls).GetMethod(nameof(HookCalls.Before)));
            il.Emit(OpCodes.Ret);

            // void Postfix(…, bool __state, ref T name…)
            var postfixParams = new List<(Type Type, string Name)>(common) { (typeof(bool), "__state") };
            var byRef = new List<(int Index, int Arg, Type Element)>();
            for (int i = 0; i < parameters.Length; i++)
            {
                if (parameters[i].ParameterType.IsByRef)
                {
                    byRef.Add((i, postfixParams.Count, parameters[i].ParameterType.GetElementType()));
                    postfixParams.Add((parameters[i].ParameterType, parameters[i].Name));
                }
            }
            var postfix = Define(type, "Postfix", typeof(void), postfixParams);
            il = postfix.GetILGenerator();
            scratch = il.DeclareLocal(typeof(object));
            int argsAt = isStatic ? 0 : 1;
            foreach (var (index, arg, element) in byRef)
            {
                // __args[index] = name;
                il.Emit(OpCodes.Ldarg, argsAt);
                il.Emit(OpCodes.Ldc_I4, index);
                il.Emit(OpCodes.Ldarg, arg);
                if (element.IsValueType)
                {
                    il.Emit(OpCodes.Ldobj, element);
                    il.Emit(OpCodes.Box, element);
                }
                else
                {
                    il.Emit(OpCodes.Ldind_Ref);
                }
                il.Emit(OpCodes.Stelem_Ref);
            }
            EmitCommon(il, isStatic, returns, scratch);
            il.Emit(OpCodes.Ldarg, common.Count);
            il.Emit(OpCodes.Call, typeof(HookCalls).GetMethod(nameof(HookCalls.After)));
            foreach (var (index, arg, element) in byRef)
            {
                // name = (T)__args[index];
                il.Emit(OpCodes.Ldarg, arg);
                il.Emit(OpCodes.Ldarg, argsAt);
                il.Emit(OpCodes.Ldc_I4, index);
                il.Emit(OpCodes.Ldelem_Ref);
                if (element.IsValueType)
                {
                    il.Emit(OpCodes.Unbox_Any, element);
                    il.Emit(OpCodes.Stobj, element);
                }
                else
                {
                    il.Emit(OpCodes.Castclass, element);
                    il.Emit(OpCodes.Stind_Ref);
                }
            }
            il.Emit(OpCodes.Ret);

            var made = type.CreateTypeInfo().AsType();
            return (made.GetMethod("Prefix"), made.GetMethod("Postfix"));
        }

        private static MethodBuilder Define(TypeBuilder type, string name, Type returns, List<(Type Type, string Name)> parameters)
        {
            var method = type.DefineMethod(name, MethodAttributes.Public | MethodAttributes.Static, returns,
                parameters.Select(p => p.Type).ToArray());
            for (int i = 0; i < parameters.Count; i++)
            {
                var attributes = parameters[i].Name == "__state" && parameters[i].Type.IsByRef ? ParameterAttributes.Out : ParameterAttributes.None;
                method.DefineParameter(i + 1, attributes, parameters[i].Name);
            }
            return method;
        }

        /// <summary>Pushes instance, __args, __originalMethod and a ref to __result (or to a spare local).</summary>
        private static void EmitCommon(ILGenerator il, bool isStatic, bool returns, LocalBuilder scratch)
        {
            int at = 0;
            if (isStatic)
            {
                il.Emit(OpCodes.Ldnull);
            }
            else
            {
                il.Emit(OpCodes.Ldarg, at++);
            }
            il.Emit(OpCodes.Ldarg, at++);
            il.Emit(OpCodes.Ldarg, at++);
            if (returns)
            {
                il.Emit(OpCodes.Ldarg, at);
            }
            else
            {
                il.Emit(OpCodes.Ldloca, scratch);
            }
        }
    }
}
