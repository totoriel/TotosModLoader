using System;
using System.Collections;
using System.Linq;
using System.Reflection;
using UnityEngine;
using TotosModLoader.Scripting;
using Types = TotosModLoader.Scripting.Types;

namespace TotosModLoader.Python
{
    /// <summary>
    /// The C# side of prelude.py (Python sees it as _api): one per mod. Its errors become
    /// Python errors, so tracebacks point at the mod's line.
    /// </summary>
    public sealed class PyApi
    {
        private const BindingFlags Everything = BindingFlags.Public | BindingFlags.NonPublic | BindingFlags.FlattenHierarchy;

        private readonly PyMod mod;

        internal PyApi(PyMod mod) => this.mod = mod;

        public string ModName => mod.Name;

        public string ModFolder => mod.Dir ?? "";

        // --- Messages ---

        public void Log(string text) => mod.Say(text);

        public void Warn(string text) => mod.SayWarning(text);

        // --- When things happen ---

        public void OnUpdate(object fn) => mod.Updates.Add(fn);

        public void OnScene(object fn) => mod.Scenes.Add(fn);

        public void OnKey(string key, object fn) => mod.Keys.Add((Wrap(() => World.Key(key)), fn));

        public void Later(double seconds, object fn) => mod.Timers.Add((Time.unscaledTime + (float)Math.Max(0, seconds), fn));

        public void Start(object generator) => mod.Routines.Start(generator, Time.unscaledTimeAsDouble);

        public WaitUntil Until(object test) => new WaitUntil(test);

        // --- The game's objects ---

        public GameObject Find(string scene, string path) => World.Find(scene, path);

        public Component Component(object obj, string type, int index) =>
            Wrap(() => World.Component(GameObjectOf(obj, "component"), type, Math.Max(0, index)));

        public Component AddComponent(object obj, string name)
        {
            var go = GameObjectOf(obj, "add_component");
            var type = Wrap(() => Types.Find(name));
            if (!typeof(Component).IsAssignableFrom(type))
            {
                throw new ArgumentException(Types.Short(type) + " isn't a component.");
            }
            return go.AddComponent(type);
        }

        public Type FindType(string name) => Wrap(() => Types.Find(name));

        public UnityEngine.Object Asset(string type, string name) => Wrap(() => World.Asset(type, name));

        public GameObject Make(string kind, object parent, string name)
        {
            var made = Wrap(() => World.Make(kind, parent == null ? null : GameObjectOf(parent, "make"), name));
            mod.Made.Add(made);
            return made;
        }

        public void Listen(object evt, object fn)
        {
            var add = evt?.GetType().GetMethod("AddListener");
            var remove = evt?.GetType().GetMethod("RemoveListener");
            if (add == null || remove == null || add.GetParameters().Length != 1)
            {
                throw new ArgumentException("listen() needs one of the game's events, like button.onClick, not "
                    + Describe(evt) + ". For a C# event, give the object and its name: listen(obj, \"Changed\", fn).");
            }
            var listener = (Delegate)mod.Ops.ConvertTo(fn, add.GetParameters()[0].ParameterType);
            add.Invoke(evt, new object[] { listener });
            mod.Undo.Add(() => remove.Invoke(evt, new object[] { listener }));
        }

        public void ListenEvent(object target, Type type, string name, object fn)
        {
            var info = type.GetEvent(name, Everything | (target == null ? BindingFlags.Static : BindingFlags.Instance));
            if (info == null)
            {
                throw new ArgumentException(Types.Short(type) + " has no event called “" + name + "”.");
            }
            var handler = (Delegate)mod.Ops.ConvertTo(fn, info.EventHandlerType);
            var add = info.GetAddMethod(true);
            var remove = info.GetRemoveMethod(true);
            add.Invoke(target, new object[] { handler });
            mod.Undo.Add(() => remove.Invoke(target, new object[] { handler }));
        }

        public void Watch(string scene, string path, object fn, bool every) =>
            mod.Watches.Add(new PyWatch { Scene = scene, Path = path, Fn = fn, Every = every });

        // --- Fields, properties and methods, private ones too (private() in Python) ---

        public bool IsMethod(Type type, string name) => PyMembers.IsMethod(type, name);

        public object GetPrivate(object target, Type type, string name) => PyMembers.Get(target, type, name);

        public void SetPrivate(object target, Type type, string name, object value) =>
            PyMembers.Set(mod.Ops, target, type, name, value);

        public object CallPrivate(object target, Type type, string name, IList args) =>
            PyMembers.Call(mod.Ops, target, type, name, args);

        // --- Changing the game's code ---

        public int Hook(string target, object fn, bool after, int? takes) =>
            Wrap(() => Hooks.Add(mod, target, new PythonHookFunction(mod, fn, takes), after));

        // --- Settings players can change ---

        public object Setting(string key, object fallback, string description) => Wrap(() => mod.Setting(key, fallback, description));

        // --- Helpers ---

        private static GameObject GameObjectOf(object value, string function)
        {
            switch (value)
            {
                case GameObject go when go != null:
                    return go;
                case Component c when c != null:
                    return c.gameObject;
                default:
                    throw new ArgumentException(function + "() needs a game object (from find), not " + Describe(value) + ".");
            }
        }

        private static string Describe(object value) =>
            value == null ? "None" : value is string s ? "\"" + s + "\"" : Types.Short(value.GetType());

        /// <summary>The shared code's problems as errors Python shows plainly.</summary>
        private static T Wrap<T>(Func<T> body)
        {
            try
            {
                return body();
            }
            catch (ScriptProblem e)
            {
                throw new ArgumentException(e.Message);
            }
        }
    }
}
