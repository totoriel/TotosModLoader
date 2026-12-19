using System;
using System.Collections.Generic;
using System.IO;
using System.Linq;
using BepInEx;
using BepInEx.Configuration;
using BepInEx.Logging;
using UnityEngine;
using UnityEngine.SceneManagement;
using Object = UnityEngine.Object;
using TotosModLoader.Scripting;
using Types = TotosModLoader.Scripting.Types;

namespace TotosModLoader.Rust
{
    /// <summary>Unity's small structs as floats, and destroyed objects as null.</summary>
    internal sealed class UnityStructs : IStructs
    {
        public static readonly UnityStructs Instance = new UnityStructs();

        public bool TryWrite(object value, out byte tag, out float[] floats)
        {
            switch (value)
            {
                case Vector2 v:
                    tag = Tag.Vec2;
                    floats = new[] { v.x, v.y };
                    return true;
                case Vector3 v:
                    tag = Tag.Vec3;
                    floats = new[] { v.x, v.y, v.z };
                    return true;
                case Vector4 v:
                    tag = Tag.Vec4;
                    floats = new[] { v.x, v.y, v.z, v.w };
                    return true;
                case Color c:
                    tag = Tag.Color;
                    floats = new[] { c.r, c.g, c.b, c.a };
                    return true;
                case Color32 c32:
                {
                    Color c = c32;
                    tag = Tag.Color;
                    floats = new[] { c.r, c.g, c.b, c.a };
                    return true;
                }
                case Quaternion q:
                    tag = Tag.Quat;
                    floats = new[] { q.x, q.y, q.z, q.w };
                    return true;
                case Rect r:
                    tag = Tag.Rect;
                    floats = new[] { r.x, r.y, r.width, r.height };
                    return true;
                default:
                    tag = 0;
                    floats = null;
                    return false;
            }
        }

        public object Read(byte tag, float[] f)
        {
            switch (tag)
            {
                case Tag.Vec2:
                    return new Vector2(f[0], f[1]);
                case Tag.Vec3:
                    return new Vector3(f[0], f[1], f[2]);
                case Tag.Vec4:
                    return new Vector4(f[0], f[1], f[2], f[3]);
                case Tag.Color:
                    return new Color(f[0], f[1], f[2], f[3]);
                case Tag.Quat:
                    return new Quaternion(f[0], f[1], f[2], f[3]);
                default:
                    return new Rect(f[0], f[1], f[2], f[3]);
            }
        }

        public bool IsDestroyed(object value) => value is Object o && o == null;
    }

    /// <summary>
    /// One Rust mod in the game: a folder with a mod.wasm. It starts over (fresh memory,
    /// fresh objects) whenever a new mod.wasm arrives, like when the launcher builds a saved
    /// change while the game runs.
    /// </summary>
    internal sealed class RustMod : WasmMod
    {
        public const string Entry = "mod.wasm";

        public readonly string Dir;
        private readonly string name;
        private readonly string configName;
        private readonly ManualLogSource log;
        private ConfigFile config;
        private (DateTime, long) stamp;

        // What the mod asked for.
        private readonly List<Callback> scenes = new List<Callback>();
        private readonly List<(KeyCode Key, Callback Fn)> keys = new List<(KeyCode, Callback)>();
        private readonly List<Watch> watches = new List<Watch>();
        private readonly List<GameObject> made = new List<GameObject>();
        private float nextWatch;
        private bool keysUnavailable;

        public RustMod(string dir) : base(UnityStructs.Instance)
        {
            Dir = dir;
            configName = Path.GetFileName(dir);
            // Mod managers name folders "Team-ModName".
            int dash = configName.IndexOf('-');
            name = (dash > 0 && dash < configName.Length - 1 ? configName.Substring(dash + 1) : configName).Replace('_', ' ');
            log = BepInEx.Logging.Logger.CreateLogSource(name);
        }

        public override string Name => name;

        public override string Folder => Dir;

        protected override void Say(int level, string text)
        {
            switch (level)
            {
                case 1:
                    log.LogWarning(text);
                    break;
                case 2:
                    log.LogError(text);
                    break;
                default:
                    log.LogInfo(text);
                    break;
            }
        }

        public void Load()
        {
            stamp = Stamp();
            config = null;
            byte[] wasm;
            try
            {
                wasm = File.ReadAllBytes(Path.Combine(Dir, Entry));
            }
            catch (Exception e)
            {
                Say(2, "Couldn't read mod.wasm: " + e.Message);
                return;
            }
            Start(wasm, Time.unscaledTimeAsDouble);
        }

        /// <summary>Starts over if a new mod.wasm arrived.</summary>
        public void ReloadIfChanged()
        {
            var now = Stamp();
            if (now == stamp || now.Item2 == 0)
            {
                return;
            }
            Stop();
            log.LogInfo("A new build arrived: starting the mod again.");
            Load();
        }

        private (DateTime, long) Stamp()
        {
            try
            {
                var info = new FileInfo(Path.Combine(Dir, Entry));
                return info.Exists ? (info.LastWriteTimeUtc, info.Length) : (DateTime.MinValue, 0);
            }
            catch (Exception)
            {
                return stamp;
            }
        }

        protected override void Clean()
        {
            foreach (var go in made)
            {
                if (go != null)
                {
                    Object.Destroy(go);
                }
            }
            made.Clear();
            scenes.Clear();
            keys.Clear();
            watches.Clear();
        }

        // --- Every frame, from the host ---

        public void Update(float dt)
        {
            if (!Running)
            {
                return;
            }
            Enter("on_update", () => Engine.Frame(Time.unscaledTimeAsDouble, dt));
            if (keys.Count > 0 && !keysUnavailable)
            {
                foreach (var (key, fn) in keys.ToList())
                {
                    bool pressed;
                    try
                    {
                        pressed = Input.GetKeyDown(key);
                    }
                    catch (Exception e)
                    {
                        keysUnavailable = true;
                        Say(1, "Keys can't be read in this game: " + e.Message);
                        break;
                    }
                    if (pressed)
                    {
                        Invoke(fn, "on_key(\"" + key + "\")", new object[0], out _);
                    }
                }
            }
            if (watches.Count > 0 && Time.unscaledTime >= nextWatch)
            {
                // Objects come and go with scenes and menus: look for them twice a second.
                nextWatch = Time.unscaledTime + 0.5f;
                foreach (var watch in watches.Where(w => !w.Every).ToList())
                {
                    var go = Scripting.World.Find(watch.Scene, watch.Path);
                    if (go != null && watch.Done.Add(go.GetInstanceID()))
                    {
                        Invoke(watch.Fn, "when(\"" + watch.Path + "\")", new object[] { go }, out _);
                    }
                }
            }
        }

        public void LateUpdate()
        {
            if (!Running)
            {
                return;
            }
            foreach (var watch in watches.Where(w => w.Every).ToList())
            {
                if (watch.Cached == null)
                {
                    if (Time.unscaledTime < watch.NextLook)
                    {
                        continue;
                    }
                    watch.NextLook = Time.unscaledTime + 0.5f;
                    watch.Cached = Scripting.World.Find(watch.Scene, watch.Path);
                    if (watch.Cached == null)
                    {
                        continue;
                    }
                }
                Invoke(watch.Fn, "every(\"" + watch.Path + "\")", new object[] { watch.Cached }, out _);
            }
        }

        public void SceneLoaded(string scene)
        {
            foreach (var fn in scenes.ToList())
            {
                Invoke(fn, "on_scene", new object[] { scene }, out _);
            }
        }

        // --- The game's world ---

        private static GameObject GameObjectOf(object value, string what)
        {
            switch (value)
            {
                case GameObject go when go != null:
                    return go;
                case Component c when c != null:
                    return c.gameObject;
                default:
                    throw new WireProblem(what + " needs a game object or a component, not " + Conversions.Describe(value) + ".");
            }
        }

        private static T Arg<T>(object[] args, int i)
        {
            var value = i < args.Length ? args[i] : null;
            if (value is T typed)
            {
                return typed;
            }
            if (value == null && !typeof(T).IsValueType)
            {
                return default;
            }
            throw new WireProblem("Expected " + Types.Short(typeof(T)) + ", got " + Conversions.Describe(value) + ".");
        }

        private static object First(object[] args) => args.Length > 0 ? args[0] : null;

        protected override object World(Op op, object[] args)
        {
            switch (op)
            {
                case Op.Find:
                    return Scripting.World.Find(Arg<string>(args, 0), Arg<string>(args, 1));
                case Op.Component:
                    return Scripting.World.Component(GameObjectOf(First(args), "component()"), Arg<string>(args, 1), (int)Math.Max(0, Arg<long>(args, 2)));
                case Op.AddComponent:
                {
                    var go = GameObjectOf(First(args), "add_component()");
                    var type = Types.Find(Arg<string>(args, 1));
                    if (!typeof(Component).IsAssignableFrom(type))
                    {
                        throw new WireProblem(Types.Short(type) + " isn't a component.");
                    }
                    return go.AddComponent(type);
                }
                case Op.GameObject:
                    return GameObjectOf(First(args), "game_object()");
                case Op.Child:
                    return GameObjectOf(First(args), "child()").transform.Find(Arg<string>(args, 1))?.gameObject;
                case Op.Children:
                {
                    var transform = GameObjectOf(First(args), "children()").transform;
                    var children = new object[transform.childCount];
                    for (int i = 0; i < children.Length; i++)
                    {
                        children[i] = transform.GetChild(i).gameObject;
                    }
                    return new WireList(children);
                }
                case Op.Destroy:
                    if (First(args) is Object o && o != null)
                    {
                        Object.Destroy(o);
                        return null;
                    }
                    throw new WireProblem("destroy() needs a game object or a component, not " + Conversions.Describe(First(args)) + ".");
                case Op.Make:
                {
                    var parent = args.Length > 1 && args[1] != null ? GameObjectOf(args[1], "make()") : null;
                    var go = Scripting.World.Make(Arg<string>(args, 0), parent, Arg<string>(args, 2));
                    made.Add(go);
                    return go;
                }
                case Op.Asset:
                    return Scripting.World.Asset(Arg<string>(args, 0), Arg<string>(args, 1));
                case Op.OnScene:
                    scenes.Add(Arg<Callback>(args, 0));
                    return null;
                case Op.OnKey:
                    keys.Add((Scripting.World.Key(Arg<string>(args, 0)), Arg<Callback>(args, 1)));
                    return null;
                case Op.Watch:
                    watches.Add(new Watch
                    {
                        Scene = Arg<string>(args, 0),
                        Path = Arg<string>(args, 1),
                        Fn = Arg<Callback>(args, 2),
                        Every = Arg<bool>(args, 3),
                    });
                    return null;
                case Op.Scene:
                    return SceneManager.GetActiveScene().name;
                case Op.Key:
                {
                    var key = Scripting.World.Key(Arg<string>(args, 0));
                    return Arg<bool>(args, 1) ? Input.GetKey(key) : Input.GetKeyDown(key);
                }
                default:
                    throw new WireProblem("This Rust runtime doesn't know operation " + (int)op + ": update Totoriel-RustRuntime.");
            }
        }

        // --- Settings players can change (BepInEx/config/<folder>.cfg) ---

        protected override object Setting(string key, object fallback, string description)
        {
            // A fresh file each start, so changing a setting's kind (1 → 1.5) never clashes.
            config = config ?? new ConfigFile(Path.Combine(Paths.ConfigPath, configName + ".cfg"), true);
            description = description ?? "";
            switch (fallback)
            {
                case bool b:
                    return config.Bind("Settings", key, b, description).Value;
                case long l when l >= int.MinValue && l <= int.MaxValue:
                    return (long)config.Bind("Settings", key, (int)l, description).Value;
                case double d:
                    return (double)config.Bind("Settings", key, (float)d, description).Value;
                case string s:
                    return config.Bind("Settings", key, s, description).Value;
                default:
                    throw new WireProblem("A setting's default is a bool, an i32, a float or text, not " + Conversions.Describe(fallback) + ".");
            }
        }

        /// <summary>when() and every(): a function for an object found by path.</summary>
        private sealed class Watch
        {
            public string Scene;
            public string Path;
            public Callback Fn;
            public bool Every;
            public readonly HashSet<int> Done = new HashSet<int>();
            public GameObject Cached;
            public float NextLook;
        }
    }
}
