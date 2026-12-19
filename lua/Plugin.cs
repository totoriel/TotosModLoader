using System;
using System.Collections.Generic;
using System.IO;
using System.Linq;
using System.Threading;
using BepInEx;
using BepInEx.Logging;
using UnityEngine;
using UnityEngine.SceneManagement;
using TotosModLoader.Scripting;
using Types = TotosModLoader.Scripting.Types;

namespace TotosModLoader.Lua
{
    /// <summary>
    /// Runs mods written in Lua: every folder in BepInEx/plugins with a main.lua is one.
    /// See README.md for what their scripts can do.
    /// </summary>
    [BepInPlugin(Guid, "Lua mods (Toto's Mod Loader)", Version)]
    public sealed class LuaPlugin : BaseUnityPlugin
    {
        public const string Guid = "com.totosmodloader.lua";
        public const string Version = "1.0.0";

        private void Awake()
        {
            // Our own object, so the mods keep running whatever happens to BepInEx's.
            var host = new GameObject("Toto's Mod Loader Lua mods");
            DontDestroyOnLoad(host);
            host.AddComponent<Host>().Begin(Logger, Paths.PluginPath);
        }
    }

    /// <summary>
    /// The launcher's Lua console: the live editor (bridge/Commands.cs) calls these by name
    /// to run a line of Lua in the game.
    /// </summary>
    public static class LuaConsole
    {
        /// <summary>Runs Lua; returns what it printed and what it gave back (one line each).</summary>
        public static string Run(string code) =>
            Host.Instance?.Console?.Execute(code) ?? "error: Lua mods haven't started yet.";

        /// <summary>Forgets everything the console made, hooked or remembered.</summary>
        public static void Reset() => Host.Instance?.ResetConsole();
    }

    /// <summary>Finds the Lua mods, runs their events, and notices when their files change.</summary>
    internal sealed class Host : MonoBehaviour
    {
        internal static Host Instance;

        /// <summary>
        /// A modder is testing (the launcher put its live editor in): the debugger is on and
        /// the game's classes get listed for the editor's suggestions.
        /// </summary>
        internal static bool Testing;

        private ManualLogSource log;
        private string plugins;
        private readonly Dictionary<string, LuaMod> mods = new Dictionary<string, LuaMod>(StringComparer.OrdinalIgnoreCase);
        private LuaMod[] running = new LuaMod[0];
        private float nextCheck;
        private float nextScan;
        private bool symbolsChecked;

        internal LuaMod Console { get; private set; }

        internal void ResetConsole()
        {
            Console.Unload();
            Console.Load();
        }

        internal void Begin(ManualLogSource log, string plugins)
        {
            Instance = this;
            World.Anchor = gameObject;
            this.log = log;
            this.plugins = plugins;
            Testing = File.Exists(Path.Combine(Path.Combine(plugins, "TotosModLoader-LiveEditor"), "TotosModLoader.LiveEditor.dll"));
            Console = new LuaMod(null, "Lua console");
            Console.Load();
            SceneManager.sceneLoaded += (scene, mode) =>
            {
                foreach (var mod in running)
                {
                    mod.SceneLoaded(scene.name);
                }
            };
            Scan();
        }

        /// <summary>Starts mods that appeared, and stops ones that went away.</summary>
        private void Scan()
        {
            var found = ModFolders();
            foreach (var gone in mods.Keys.Where(k => !found.Contains(k, StringComparer.OrdinalIgnoreCase)).ToList())
            {
                mods[gone].Unload();
                log.LogInfo("Stopped " + mods[gone].Name + " (its folder is gone).");
                mods.Remove(gone);
            }
            foreach (var dir in found.Where(d => !mods.ContainsKey(d)))
            {
                var mod = new LuaMod(dir);
                mods[dir] = mod;
                log.LogInfo("Starting " + mod.Name + ".");
                mod.Load();
            }
            running = mods.Values.Concat(new[] { Console }).ToArray();
        }

        /// <summary>Folders with a main.lua, up to two levels into BepInEx/plugins.</summary>
        private List<string> ModFolders()
        {
            var list = new List<string>();
            try
            {
                foreach (var dir in Directory.GetDirectories(plugins))
                {
                    if (File.Exists(Path.Combine(dir, LuaMod.Entry)))
                    {
                        list.Add(dir);
                        continue;
                    }
                    foreach (var inner in Directory.GetDirectories(dir))
                    {
                        if (File.Exists(Path.Combine(inner, LuaMod.Entry)))
                        {
                            list.Add(inner);
                        }
                    }
                }
            }
            catch (Exception e)
            {
                log.LogWarning("Couldn't look for Lua mods: " + e.Message);
            }
            list.Sort(StringComparer.OrdinalIgnoreCase);
            return list;
        }

        private void Update()
        {
            Api.TeachNewAssemblies();
            if (!symbolsChecked && Time.unscaledTime > 5f)
            {
                symbolsChecked = true;
                WriteSymbols();
            }
            float dt = Time.deltaTime;
            foreach (var mod in running)
            {
                mod.Update(dt);
            }
            float now = Time.unscaledTime;
            if (now >= nextCheck)
            {
                nextCheck = now + 1f;
                foreach (var mod in running)
                {
                    mod.ReloadIfChanged();
                }
            }
            if (now >= nextScan)
            {
                nextScan = now + 3f;
                Scan();
            }
        }

        /// <summary>
        /// While a modder tests (the live editor is there), lists the game's classes for the
        /// launcher's suggestions, on another thread, once per game version.
        /// </summary>
        private void WriteSymbols()
        {
            if (!Testing)
            {
                return;
            }
            string path = Path.Combine(Path.Combine(Paths.BepInExRootPath, "cache"), "lua-symbols.json");
            string game = Application.version;
            if (Symbols.UpToDate(path, game, LuaPlugin.Version))
            {
                return;
            }
            ThreadPool.QueueUserWorkItem(_ =>
            {
                try
                {
                    Symbols.Write(path, game, LuaPlugin.Version, type => typeof(Component).IsAssignableFrom(type));
                    log.LogInfo("Listed the game's classes for the launcher's suggestions.");
                }
                catch (Exception e)
                {
                    log.LogWarning("Couldn't list the game's classes: " + e.Message);
                }
            });
        }

        private void LateUpdate()
        {
            foreach (var mod in running)
            {
                mod.LateUpdate();
            }
        }
    }
}
