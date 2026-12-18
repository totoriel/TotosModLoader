using System;
using System.Collections.Generic;
using System.IO;
using System.Linq;
using System.Numerics;
using BepInEx;
using BepInEx.Configuration;
using BepInEx.Logging;
using Microsoft.Scripting.Hosting;
using UnityEngine;
using Object = UnityEngine.Object;
using TotosModLoader.Scripting;

namespace TotosModLoader.Python
{
    /// <summary>
    /// One Python mod: a folder with a main.py. It has its own Python engine, so mods can't
    /// step on each other, and it starts over (a new engine) whenever one of its files
    /// changes. The console (the launcher's "Python console") is one too, with no folder.
    /// </summary>
    internal sealed class PyMod : IPyOwner
    {
        public const string Entry = "main.py";

        /// <summary>Written by the live editor; runs after main.py.</summary>
        public const string LiveEdits = "LiveEdits/live_edits.py";

        /// <summary>The mod's folder; null for the console.</summary>
        public readonly string Dir;
        public readonly string Name;
        public readonly ManualLogSource Log;

        private readonly string configName;
        private ScriptEngine engine;
        private ScriptScope main;
        private ConfigFile config;
        private DateTime stamp;

        // What the scripts asked for.
        internal readonly List<object> Updates = new List<object>();
        internal readonly List<object> Scenes = new List<object>();
        internal readonly List<(KeyCode Key, object Fn)> Keys = new List<(KeyCode, object)>();
        internal readonly List<(float Due, object Fn)> Timers = new List<(float, object)>();
        internal readonly List<PyWatch> Watches = new List<PyWatch>();
        internal readonly List<GameObject> Made = new List<GameObject>();
        internal readonly PyRoutines Routines = new PyRoutines();

        /// <summary>listen(): takes the listeners off their events when the mod stops.</summary>
        internal readonly List<Action> Undo = new List<Action>();

        /// <summary>While the console runs a line: where log() and print() also go.</summary>
        internal Action<string> Echo;

        private float nextWatch;
        private bool keysUnavailable;

        public PyMod(string dir, string name = null)
        {
            Dir = dir;
            configName = dir != null ? Path.GetFileName(dir) : "python-console";
            if (name == null)
            {
                // Mod managers name folders "Team-ModName".
                int dash = configName.IndexOf('-');
                name = (dash > 0 && dash < configName.Length - 1 ? configName.Substring(dash + 1) : configName).Replace('_', ' ');
            }
            Name = name;
            Log = BepInEx.Logging.Logger.CreateLogSource(Name);
        }

        public ObjectOperations Ops => engine?.Operations;

        /// <summary>The mod's folder name ("Team-Name"), which the launcher goes by.</summary>
        public string Id => configName;

        public object Sync => this;

        public bool Running => engine != null;

        public void Load()
        {
            stamp = NewestChange();
            config = null;
            lock (Sync)
            {
                try
                {
                    engine = PyEngine.Create(new[] { Dir, Host.Lib }, Host.Assemblies, Say, SayWarning, new PyApi(this));
                }
                catch (Exception e)
                {
                    engine = null;
                    Report("Python", e);
                    return;
                }
                main = PyEngine.Module(engine, "__main__", Dir == null ? null : Path.Combine(Dir, Entry));
            }
            if (Dir == null)
            {
                return;
            }
            Run(main, Entry);
            if (File.Exists(Path.Combine(Dir, LiveEdits)))
            {
                Run(PyEngine.Module(engine, "live_edits", Path.Combine(Dir, LiveEdits)), LiveEdits);
            }
        }

        private void Run(ScriptScope scope, string relative)
        {
            lock (Sync)
            {
                try
                {
                    PyEngine.Run(engine, scope, Dir, relative);
                }
                catch (Exception e)
                {
                    Report(relative, e);
                }
            }
        }

        /// <summary>Takes back everything the mod did that would outlive its scripts.</summary>
        public void Unload()
        {
            Hooks.Remove(this);
            foreach (var undo in Undo)
            {
                try
                {
                    undo();
                }
                catch (Exception)
                {
                    // The object it was on is gone.
                }
            }
            Undo.Clear();
            foreach (var go in Made)
            {
                if (go != null)
                {
                    Object.Destroy(go);
                }
            }
            Made.Clear();
            Updates.Clear();
            Scenes.Clear();
            Keys.Clear();
            Timers.Clear();
            Watches.Clear();
            Routines.Clear();
            var old = engine;
            engine = null;
            main = null;
            try
            {
                old?.Runtime.Shutdown();
            }
            catch (Exception)
            {
                // It's going away anyway.
            }
        }

        /// <summary>Starts over if a file changed (the launcher copies saved files in while the game runs).</summary>
        public void ReloadIfChanged()
        {
            if (Dir == null)
            {
                return;
            }
            var now = NewestChange();
            if (now == stamp)
            {
                return;
            }
            Unload();
            Log.LogInfo("A file changed: starting the mod again.");
            Load();
        }

        private DateTime NewestChange()
        {
            if (Dir == null)
            {
                return DateTime.MinValue;
            }
            try
            {
                return Directory.EnumerateFiles(Dir, "*.py", SearchOption.AllDirectories)
                    .Take(500)
                    .Select(File.GetLastWriteTimeUtc)
                    .DefaultIfEmpty(DateTime.MinValue)
                    .Max();
            }
            catch (Exception)
            {
                return stamp;
            }
        }

        // --- Telling the modder ---

        public void Say(string text)
        {
            Log.LogInfo(text);
            Echo?.Invoke(text);
        }

        public void SayWarning(string text)
        {
            Log.LogWarning(text);
            Echo?.Invoke("warning: " + text);
        }

        public void Report(string where, Exception error)
        {
            string message = PyEngine.Describe(engine, error, Dir);
            Log.LogError(where + ": " + message);
            Echo?.Invoke("error: " + where + ": " + message);
        }

        /// <summary>Runs a Python function; on an error, says so and returns false.</summary>
        public bool Call(string where, object fn, params object[] args)
        {
            var ops = Ops;
            if (ops == null)
            {
                return false;
            }
            lock (Sync)
            {
                try
                {
                    object _ = ops.Invoke(fn, args);
                    return true;
                }
                catch (Exception e)
                {
                    Report(where, e);
                    return false;
                }
            }
        }

        // --- The console ---

        /// <summary>Runs Python; returns what it printed and, for an expression, its value.</summary>
        public string Execute(string code)
        {
            if (engine == null)
            {
                return "error: Python couldn't start (see the game log).";
            }
            var output = new List<string>();
            Echo = output.Add;
            try
            {
                lock (Sync)
                {
                    if (PyEngine.Evaluate(engine, main, code, out object result) && result != null)
                    {
                        output.Add(PyShow.Value(engine.Operations, result));
                    }
                }
            }
            catch (Exception e)
            {
                output.Add("error: " + PyEngine.Brief(engine, e));
            }
            finally
            {
                Echo = null;
            }
            return string.Join("\n", output);
        }

        // --- Events, from the host every frame ---

        public void Update(float dt)
        {
            if (engine == null)
            {
                return;
            }
            foreach (var fn in Updates.ToList())
            {
                if (!Call("on_update", fn, dt))
                {
                    // Once a frame, an error would fill the log: stop until the file changes.
                    Updates.Remove(fn);
                    Log.LogWarning("That on_update function stopped. Save the file to try again.");
                }
            }
            if (Keys.Count > 0 && !keysUnavailable)
            {
                foreach (var (key, fn) in Keys.ToList())
                {
                    bool pressed;
                    try
                    {
                        pressed = Input.GetKeyDown(key);
                    }
                    catch (Exception e)
                    {
                        keysUnavailable = true;
                        Log.LogWarning("Keys can't be read in this game: " + e.Message);
                        break;
                    }
                    if (pressed)
                    {
                        Call("on_key(\"" + key + "\")", fn);
                    }
                }
            }
            if (Timers.Count > 0)
            {
                float now = Time.unscaledTime;
                foreach (var timer in Timers.Where(t => t.Due <= now).ToList())
                {
                    Timers.Remove(timer);
                    Call("later", timer.Fn);
                }
            }
            if (Routines.Count > 0)
            {
                Routines.Tick(Time.unscaledTimeAsDouble, this);
            }
            if (Watches.Count > 0 && Time.unscaledTime >= nextWatch)
            {
                // Objects come and go with scenes and menus: look for them twice a second.
                nextWatch = Time.unscaledTime + 0.5f;
                foreach (var watch in Watches.Where(w => !w.Every).ToList())
                {
                    var go = World.Find(watch.Scene, watch.Path);
                    if (go != null && watch.Done.Add(go.GetInstanceID()))
                    {
                        Call("when(\"" + watch.Path + "\")", watch.Fn, go);
                    }
                }
            }
        }

        public void LateUpdate()
        {
            if (engine == null)
            {
                return;
            }
            foreach (var watch in Watches.Where(w => w.Every).ToList())
            {
                if (watch.Cached == null)
                {
                    if (Time.unscaledTime < watch.NextLook)
                    {
                        continue;
                    }
                    watch.NextLook = Time.unscaledTime + 0.5f;
                    watch.Cached = World.Find(watch.Scene, watch.Path);
                    if (watch.Cached == null)
                    {
                        continue;
                    }
                }
                if (!Call("every(\"" + watch.Path + "\")", watch.Fn, watch.Cached))
                {
                    watch.Cached = null;
                    watch.NextLook = Time.unscaledTime + 5f;
                }
            }
        }

        public void SceneLoaded(string name)
        {
            foreach (var fn in Scenes.ToList())
            {
                Call("on_scene", fn, name);
            }
        }

        // --- Settings players can change (BepInEx/config/<folder>.cfg) ---

        public object Setting(string key, object fallback, string description)
        {
            // A fresh file each start, so changing a setting's kind (1 → 1.5) never clashes.
            config = config ?? new ConfigFile(Path.Combine(Paths.ConfigPath, configName + ".cfg"), true);
            description = description ?? "";
            switch (fallback)
            {
                case bool b:
                    return config.Bind("Settings", key, b, description).Value;
                case int i:
                    return config.Bind("Settings", key, i, description).Value;
                case double d:
                    return (double)config.Bind("Settings", key, (float)d, description).Value;
                case float f:
                    return config.Bind("Settings", key, f, description).Value;
                case string s:
                    return config.Bind("Settings", key, s, description).Value;
                case BigInteger _:
                    throw new ArgumentException("That number is too big for a setting.");
                default:
                    throw new ArgumentException("A setting's default is a number, True/False or text, not "
                        + (fallback == null ? "None" : fallback.GetType().Name) + ".");
            }
        }
    }

    /// <summary>when() and every(): a function for an object found by path.</summary>
    internal sealed class PyWatch
    {
        public string Scene;
        public string Path;
        public object Fn;
        public bool Every;
        public readonly HashSet<int> Done = new HashSet<int>();
        public GameObject Cached;
        public float NextLook;
    }
}
