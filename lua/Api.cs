using System;
using System.Collections.Concurrent;
using System.Collections.Generic;
using System.Linq;
using System.Reflection;
using MoonSharp.Interpreter;
using MoonSharp.Interpreter.Interop;
using MoonSharp.Interpreter.Platforms;
using UnityEngine;
using UnityEngine.Events;
using UnityEngine.SceneManagement;
using TotosModLoader.Scripting;
using Types = TotosModLoader.Scripting.Types;

namespace TotosModLoader.Lua
{
    /// <summary>
    /// What Lua scripts can call. README.md describes each function for modders, and the
    /// launcher's editor suggests them (src-tauri/src/lua.rs): keep the three in step.
    /// </summary>
    internal static class Api
    {
        private static bool ready;

        /// <summary>Assemblies loaded since, whose delegate types Lua functions should become.</summary>
        private static readonly ConcurrentQueue<Assembly> Loaded = new ConcurrentQueue<Assembly>();

        /// <summary>
        /// Once: any C# object handed to Lua shows its fields, properties and methods; io and
        /// os work (MoonSharp turns them off when it sees Unity, but the game has full .NET);
        /// and Lua functions can go wherever C# expects a delegate.
        /// </summary>
        public static void Prepare()
        {
            if (ready)
            {
                return;
            }
            ready = true;
            UserData.RegistrationPolicy = InteropRegistrationPolicy.Automatic;
            Script.GlobalOptions.Platform = new StandardPlatformAccessor();
            Values.Extra = UnityValues.Convert;
            AppDomain.CurrentDomain.AssemblyLoad += (sender, e) => Loaded.Enqueue(e.LoadedAssembly);
            foreach (var assembly in AppDomain.CurrentDomain.GetAssemblies())
            {
                Delegates.Teach(Delegates.In(assembly));
            }
            Delegates.Teach(CommonDelegates());
        }

        /// <summary>From the main thread: delegate types of assemblies loaded since.</summary>
        public static void TeachNewAssemblies()
        {
            while (Loaded.TryDequeue(out var assembly))
            {
                Delegates.Teach(Delegates.In(assembly));
            }
        }

        /// <summary>Generic delegates the game's events use, which no assembly declares as such.</summary>
        private static IEnumerable<Type> CommonDelegates()
        {
            var kinds = new[]
            {
                typeof(bool), typeof(int), typeof(float), typeof(double), typeof(string), typeof(object),
                typeof(Vector2), typeof(Vector3), typeof(Color), typeof(GameObject), typeof(Component),
                typeof(Collider2D), typeof(Collision2D), typeof(Scene),
            };
            foreach (var t in kinds)
            {
                yield return typeof(Action<>).MakeGenericType(t);
                yield return typeof(Func<>).MakeGenericType(t);
                yield return typeof(Func<,>).MakeGenericType(t, typeof(bool));
                yield return typeof(Predicate<>).MakeGenericType(t);
                yield return typeof(UnityAction<>).MakeGenericType(t);
            }
            yield return typeof(UnityAction<Scene, LoadSceneMode>);
            yield return typeof(UnityAction<Scene, Scene>);
            yield return typeof(Action<Scene, LoadSceneMode>);
        }

        public static void Register(LuaMod mod, Script script)
        {
            Prepare();
            var g = script.Globals;

            // About the mod itself.
            var about = new Table(script);
            about["name"] = mod.Name;
            about["folder"] = mod.Dir ?? "";
            g["mod"] = about;

            // --- Messages (the launcher's Game log shows them) ---
            Def(g, "log", a =>
            {
                mod.Say(Join(a));
                return DynValue.Nil;
            });
            Def(g, "warn", a =>
            {
                mod.SayWarning(Join(a));
                return DynValue.Nil;
            });

            // --- When things happen ---
            Def(g, "on_update", a =>
            {
                mod.Updates.Add(Fn(a, 0, "on_update"));
                return DynValue.Nil;
            });
            Def(g, "on_scene", a =>
            {
                mod.Scenes.Add(Fn(a, 0, "on_scene"));
                return DynValue.Nil;
            });
            Def(g, "on_key", a =>
            {
                mod.Keys.Add((World.Key(Str(a, 0, "on_key")), Fn(a, 1, "on_key")));
                return DynValue.Nil;
            });
            Def(g, "later", a =>
            {
                double seconds = a.AsType(0, "later", DataType.Number).Number;
                mod.Timers.Add((Time.unscaledTime + (float)Math.Max(0, seconds), Fn(a, 1, "later")));
                return DynValue.Nil;
            });
            Def(g, "start", a =>
            {
                mod.Routines.Start(script, Fn(a, 0, "start"), Time.unscaledTimeAsDouble);
                return DynValue.Nil;
            });

            // --- The game's objects ---
            Def(g, "find", a =>
            {
                // find(path) looks in every scene; find(scene, path) in one.
                bool two = a.Count >= 2 && a[1].Type == DataType.String;
                string scene = two ? Str(a, 0, "find") : null;
                string path = Str(a, two ? 1 : 0, "find");
                return Values.ToLua(script, World.Find(scene, path));
            });
            Def(g, "component", a =>
            {
                var go = GameObjectArg(a, 0, "component");
                string type = Str(a, 1, "component");
                int index = a.Count > 2 && a[2].Type == DataType.Number ? Math.Max(1, (int)a[2].Number) - 1 : 0;
                return Values.ToLua(script, World.Component(go, type, index));
            });
            Def(g, "class", a => UserData.CreateStatic(Types.Find(Str(a, 0, "class"))));
            Def(g, "typeof", a => Values.ToLua(script, Types.Find(Str(a, 0, "typeof"))));
            Def(g, "new", a =>
            {
                var type = Types.Find(Str(a, 0, "new"));
                var args = Enumerable.Range(1, Math.Max(0, a.Count - 1)).Select(i => a[i]).ToArray();
                return Values.ToLua(script, Construct(type, args));
            });
            Def(g, "add_component", a =>
            {
                var go = GameObjectArg(a, 0, "add_component");
                var type = Types.Find(Str(a, 1, "add_component"));
                if (!typeof(Component).IsAssignableFrom(type))
                {
                    throw new ScriptRuntimeException(Types.Short(type) + " isn't a component.");
                }
                return Values.ToLua(script, go.AddComponent(type));
            });
            Def(g, "get", a =>
            {
                var (target, type) = Values.Subject(a[0], "get");
                return Values.ToLua(script, Values.Get(target, type, Str(a, 1, "get")));
            });
            Def(g, "set", a =>
            {
                var (target, type) = Values.Subject(a[0], "set");
                Values.Set(target, type, Str(a, 1, "set"), a[2]);
                return DynValue.Nil;
            });
            Def(g, "asset", a => Values.ToLua(script, World.Asset(Str(a, 0, "asset"), Str(a, 1, "asset"))));
            Def(g, "make", a =>
            {
                string kind = Str(a, 0, "make");
                var parent = a[1].IsNil() ? null : GameObjectArg(a, 1, "make");
                string name = a.Count > 2 && a[2].Type == DataType.String ? a[2].String : null;
                var made = World.Make(kind, parent, name);
                mod.Made.Add(made);
                return Values.ToLua(script, made);
            });
            Def(g, "listen", a =>
            {
                var evt = a[0].Type == DataType.UserData ? a[0].UserData.Object : null;
                var add = evt?.GetType().GetMethod("AddListener");
                var remove = evt?.GetType().GetMethod("RemoveListener");
                if (add == null || remove == null || add.GetParameters().Length != 1)
                {
                    throw new ScriptRuntimeException(
                        "listen() needs one of the game's events, like button.onClick, not " + Values.Describe(a[0]) + ".");
                }
                var listener = Delegates.Make(add.GetParameters()[0].ParameterType, Fn(a, 1, "listen"), "listen");
                add.Invoke(evt, new object[] { listener });
                mod.Listeners.Add((evt, remove, listener));
                return DynValue.Nil;
            });
            Def(g, "delegate", a =>
            {
                var type = Types.Find(Str(a, 0, "delegate"));
                return Values.ToLua(script, Delegates.Make(type, Fn(a, 1, "delegate"), "delegate"));
            });
            Def(g, "when", a => Watch(mod, a, "when", false));
            Def(g, "every", a => Watch(mod, a, "every", true));

            // --- Changing the game's code ---
            Def(g, "before", a =>
            {
                Hooks.Add(mod, Str(a, 0, "before"), new LuaHookFunction(mod, Fn(a, 1, "before")), false);
                return DynValue.Nil;
            });
            Def(g, "after", a =>
            {
                Hooks.Add(mod, Str(a, 0, "after"), new LuaHookFunction(mod, Fn(a, 1, "after")), true);
                return DynValue.Nil;
            });

            // --- Settings players can change ---
            Def(g, "setting", a =>
            {
                string description = a.Count > 2 && a[2].Type == DataType.String ? a[2].String : null;
                return mod.Setting(Str(a, 0, "setting"), a[1], description);
            });

            // --- Unity's values ---
            Def(g, "vec2", a => Values.ToLua(script, new Vector2(Num(a, 0), Num(a, 1))));
            Def(g, "vec3", a => Values.ToLua(script, new Vector3(Num(a, 0), Num(a, 1), Num(a, 2))));
            Def(g, "vec4", a => Values.ToLua(script, new Vector4(Num(a, 0), Num(a, 1), Num(a, 2), Num(a, 3))));
            Def(g, "color", a => Values.ToLua(script, new Color(Num(a, 0), Num(a, 1), Num(a, 2), a[3].IsNil() ? 1f : Num(a, 3))));
            Def(g, "rotation", a => Values.ToLua(script, Quaternion.Euler(Num(a, 0), Num(a, 1), Num(a, 2))));
            Def(g, "rect", a => Values.ToLua(script, new Rect(Num(a, 0), Num(a, 1), Num(a, 2), Num(a, 3))));
        }

        /// <summary>
        /// A function for Lua. C# errors become Lua errors, so messages say which line of
        /// the script they came from.
        /// </summary>
        private static void Def(Table globals, string name, Func<CallbackArguments, DynValue> body)
        {
            globals[name] = new CallbackFunction((context, args) =>
            {
                try
                {
                    return body(args);
                }
                catch (InterpreterException)
                {
                    throw;
                }
                catch (Exception e)
                {
                    throw new ScriptRuntimeException(name + "(): " + e.Message);
                }
            }, name);
        }

        /// <summary>A new object of a class: the first constructor the values fit.</summary>
        private static object Construct(Type type, DynValue[] args)
        {
            if (args.Length == 0 && type.IsValueType)
            {
                return Activator.CreateInstance(type);
            }
            var constructors = type.GetConstructors().Where(c => c.GetParameters().Length == args.Length).ToList();
            foreach (var constructor in constructors)
            {
                object[] values;
                try
                {
                    var parameters = constructor.GetParameters();
                    values = args.Select((v, i) => Values.ToClr(v, parameters[i].ParameterType)).ToArray();
                }
                catch (Exception)
                {
                    continue;
                }
                try
                {
                    return constructor.Invoke(values);
                }
                catch (TargetInvocationException e)
                {
                    throw new ScriptRuntimeException("Couldn't make a " + Types.Short(type) + ": " + (e.InnerException ?? e).Message);
                }
            }
            var ways = type.GetConstructors()
                .Select(c => "(" + string.Join(", ", c.GetParameters().Select(p => Types.Short(p.ParameterType) + " " + p.Name)) + ")")
                .ToList();
            throw new ScriptRuntimeException("Couldn't make a " + Types.Short(type) + " from those values. "
                + (ways.Count > 0 ? "It takes " + string.Join(" or ", ways) + "." : "It can't be made with new()."));
        }

        private static DynValue Watch(LuaMod mod, CallbackArguments a, string name, bool every)
        {
            mod.Watches.Add(new Watch
            {
                Scene = Str(a, 0, name),
                Path = Str(a, 1, name),
                Fn = Fn(a, 2, name),
                Every = every,
            });
            return DynValue.Nil;
        }

        private static string Join(CallbackArguments a) =>
            string.Join(" ", Enumerable.Range(0, a.Count).Select(i => a[i].ToPrintString()));

        private static string Str(CallbackArguments a, int i, string name) =>
            a.AsType(i, name, DataType.String).String;

        private static Closure Fn(CallbackArguments a, int i, string name) =>
            a.AsType(i, name, DataType.Function).Function;

        private static float Num(CallbackArguments a, int i) =>
            a[i].Type == DataType.Number ? (float)a[i].Number : 0f;

        private static GameObject GameObjectArg(CallbackArguments a, int i, string name)
        {
            var value = a[i];
            switch (value.Type == DataType.UserData ? value.UserData.Object : null)
            {
                case GameObject go when go != null:
                    return go;
                case Component c when c != null:
                    return c.gameObject;
                default:
                    throw new ScriptRuntimeException(
                        name + "() needs a game object (from find), not " + Values.Describe(value) + ".");
            }
        }
    }
}
