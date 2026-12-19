using System;
using System.Collections.Generic;
using System.IO;
using System.Linq;
using System.Reflection;
using BepInEx;
using BepInEx.Configuration;
using BepInEx.Logging;
using MoonSharp.Interpreter;
using MoonSharp.Interpreter.Loaders;
using UnityEngine;
using Object = UnityEngine.Object;
using TotosModLoader.Scripting;
using Types = TotosModLoader.Scripting.Types;

namespace TotosModLoader.Lua
{
    /// <summary>
    /// One Lua mod: a folder with a main.lua. Its scripts run in their own Lua state, so
    /// mods can't step on each other, and it starts over whenever one of its files changes.
    /// The console (the launcher's "Lua console") is one too, with no folder.
    /// </summary>
    internal sealed class LuaMod : ILuaOwner
    {
        public const string Entry = "main.lua";

        /// <summary>Written by the live editor; runs after main.lua.</summary>
        public const string LiveEdits = "LiveEdits/live_edits.lua";

        /// <summary>The mod's folder; null for the console.</summary>
        public readonly string Dir;
        public readonly string Name;
        public readonly ManualLogSource Log;

        private readonly string configName;
        private Script script;
        private ScriptDebugger debugger;
        private ConfigFile config;
        private DateTime stamp;

        // What the scripts asked for.
        internal readonly List<Closure> Updates = new List<Closure>();
        internal readonly List<Closure> Scenes = new List<Closure>();
        internal readonly List<(KeyCode Key, Closure Fn)> Keys = new List<(KeyCode, Closure)>();
        internal readonly List<(float Due, Closure Fn)> Timers = new List<(float, Closure)>();
        internal readonly List<Watch> Watches = new List<Watch>();
        internal readonly List<GameObject> Made = new List<GameObject>();
        internal readonly Routines Routines = new Routines();

        /// <summary>listen(): taken off their events when the mod stops.</summary>
        internal readonly List<(object Event, MethodInfo Remove, Delegate Listener)> Listeners =
            new List<(object, MethodInfo, Delegate)>();

        /// <summary>While the console runs a line: where log() and print() also go.</summary>
        internal Action<string> Echo;

        private float nextWatch;
        private bool keysUnavailable;

        public LuaMod(string dir, string name = null)
        {
            Dir = dir;
            configName = dir != null ? Path.GetFileName(dir) : "lua-console";
            if (name == null)
            {
                // Mod managers name folders "Team-ModName".
                int dash = configName.IndexOf('-');
                name = (dash > 0 && dash < configName.Length - 1 ? configName.Substring(dash + 1) : configName).Replace('_', ' ');
            }
            Name = name;
            Log = BepInEx.Logging.Logger.CreateLogSource(Name);
        }

        public Script Script => script;

        /// <summary>The mod's folder name ("Team-Name"), which the launcher's debugger goes by.</summary>
        public string Id => configName;

        public object Sync => this;

        public bool IsConsole => Dir == null;

        public void Load()
        {
            stamp = NewestChange();
            // Everything Lua has, io and os included: a Lua mod may do what a C# mod may.
            script = new Script(CoreModules.Preset_Complete);
            if (Dir != null)
            {
                string folder = Dir.Replace('\\', '/');
                script.Options.ScriptLoader = new FileSystemScriptLoader
                {
                    // require("helpers") finds helpers.lua (or helpers/init.lua) in the mod's folder.
                    ModulePaths = new[] { folder + "/?.lua", folder + "/?/init.lua" },
                };
            }
            script.Options.DebugPrint = Say;
            script.Options.Stdout = new LineWriter(Say);
            script.Options.Stderr = new LineWriter(SayWarning);
            config = null;
            Delegates.Own(script, this);
            if (Host.Testing && Dir != null)
            {
                // The launcher's step-by-step debugger (only while a modder tests).
                debugger = new ScriptDebugger(configName, Dir);
                script.AttachDebugger(debugger);
                LuaDebugger.Attach(debugger);
            }
            Api.Register(this, script);
            lock (Sync)
            {
                Compat.Register(script);
                script.DoString(Routines.Prelude, null, "runtime");
            }
            if (Dir == null)
            {
                return;
            }
            Run(Entry);
            if (File.Exists(Path.Combine(Dir, LiveEdits)))
            {
                Run(LiveEdits);
            }
        }

        private void Run(string relative)
        {
            lock (Sync)
            {
                try
                {
                    string code = File.ReadAllText(Path.Combine(Dir, relative));
                    script.DoString(code, null, relative);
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
            foreach (var (evt, remove, listener) in Listeners)
            {
                try
                {
                    remove.Invoke(evt, new object[] { listener });
                }
                catch (Exception)
                {
                    // The object it was on is gone.
                }
            }
            Listeners.Clear();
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
            if (script != null)
            {
                Delegates.Forget(script);
            }
            if (debugger != null)
            {
                LuaDebugger.Detach(debugger);
                debugger = null;
            }
            script = null;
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
                return Directory.EnumerateFiles(Dir, "*.lua", SearchOption.AllDirectories)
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
            string message = error is InterpreterException lua
                ? lua.DecoratedMessage ?? lua.Message
                : error.Message;
            Log.LogError(where + ": " + message);
            Echo?.Invoke("error: " + where + ": " + message);
        }

        /// <summary>Runs a Lua function; on an error, says so and returns false.</summary>
        public bool Call(string where, Closure fn, params object[] args)
        {
            if (script == null)
            {
                return false;
            }
            lock (Sync)
            {
                try
                {
                    fn.Call(args);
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

        /// <summary>Runs a line of Lua; returns what it printed and what it gave back.</summary>
        public string Execute(string code)
        {
            var output = new List<string>();
            Echo = output.Add;
            try
            {
                lock (Sync)
                {
                    DynValue result;
                    try
                    {
                        // An expression shows its value: "find('Hud')" as if it were "return find('Hud')".
                        result = script.DoString("return " + code, null, "console");
                    }
                    catch (SyntaxErrorException)
                    {
                        result = script.DoString(code, null, "console");
                    }
                    if (!result.IsNil() && result.Type != DataType.Void)
                    {
                        output.Add(Show.Value(result));
                    }
                }
            }
            catch (InterpreterException e)
            {
                output.Add("error: " + (e.DecoratedMessage ?? e.Message));
            }
            catch (Exception e)
            {
                output.Add("error: " + (e.InnerException ?? e).Message);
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
            if (script == null)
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
                        Call("on_key \"" + key + "\"", fn);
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
                        Call("when \"" + watch.Path + "\"", watch.Fn, go);
                    }
                }
            }
        }

        public void LateUpdate()
        {
            if (script == null)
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
                if (!Call("every \"" + watch.Path + "\"", watch.Fn, watch.Cached))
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

        public DynValue Setting(string key, DynValue fallback, string description)
        {
            // A fresh file each start, so changing a setting's kind (1 → 1.5) never clashes.
            config = config ?? new ConfigFile(Path.Combine(Paths.ConfigPath, configName + ".cfg"), true);
            description = description ?? "";
            switch (fallback.Type)
            {
                case DataType.Boolean:
                    return DynValue.NewBoolean(config.Bind("Settings", key, fallback.Boolean, description).Value);
                case DataType.Number when Math.Abs(fallback.Number % 1) < double.Epsilon && Math.Abs(fallback.Number) < int.MaxValue:
                    return DynValue.NewNumber(config.Bind("Settings", key, (int)fallback.Number, description).Value);
                case DataType.Number:
                    return DynValue.NewNumber(config.Bind("Settings", key, (float)fallback.Number, description).Value);
                case DataType.String:
                    return DynValue.NewString(config.Bind("Settings", key, fallback.String, description).Value);
                default:
                    throw new ScriptRuntimeException("A setting's default is a number, true/false or text, not " + Values.Describe(fallback) + ".");
            }
        }
    }

    /// <summary>when() and every(): a function for an object found by path.</summary>
    internal sealed class Watch
    {
        public string Scene;
        public string Path;
        public Closure Fn;
        public bool Every;
        public readonly HashSet<int> Done = new HashSet<int>();
        public GameObject Cached;
        public float NextLook;
    }
}
