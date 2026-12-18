using System;
using System.Collections.Generic;
using System.Diagnostics;
using System.IO;
using System.Linq;
using System.Reflection;
using System.Threading;
using BepInEx;
using BepInEx.Logging;
using UnityEngine;
using UnityEngine.SceneManagement;
using TotosModLoader.Scripting;

namespace TotosModLoader.Python
{
    /// <summary>
    /// Runs mods written in Python: every folder in BepInEx/plugins with a main.py is one.
    /// See README.md for what their scripts can do.
    /// </summary>
    [BepInPlugin(Guid, "Python mods (Toto's Mod Loader)", Version)]
    public sealed class PyPlugin : BaseUnityPlugin
    {
        public const string Guid = "com.totosmodloader.python";
        public const string Version = "1.0.0";

        private void Awake()
        {
            // Our own object, so the mods keep running whatever happens to BepInEx's.
            var host = new GameObject("Toto's Mod Loader Python mods");
            DontDestroyOnLoad(host);
            host.AddComponent<Host>().Begin(Logger, Paths.PluginPath);
        }
    }

    /// <summary>
    /// The launcher's Python console: the live editor (bridge/Commands.cs) calls these by name
    /// to run Python in the game.
    /// </summary>
    public static class PythonConsole
    {
        /// <summary>Runs Python; returns what it printed and what it gave back.</summary>
        public static string Run(string code) =>
            Host.Instance?.ConsoleMod?.Execute(code) ?? "error: Python mods haven't started yet.";

        /// <summary>Forgets everything the console made, hooked or remembered.</summary>
        public static void Reset() => Host.Instance?.ResetConsole();
    }

    /// <summary>Finds the Python mods, runs their events, and notices when their files change.</summary>
    internal sealed class Host : MonoBehaviour
    {
        internal static Host Instance;

        /// <summary>
        /// A modder is testing (the launcher put its live editor in): the game's classes get
        /// listed for the editor's suggestions.
        /// </summary>
        internal static bool Testing;

        /// <summary>Python's standard library, next to this DLL.</summary>
        internal static string Lib;

        /// <summary>What Python mods can import: the game's, Unity's and BepInEx's classes.</summary>
        internal static Assembly[] Assemblies = new Assembly[0];

        private ManualLogSource log;
        private string plugins;
        private readonly Dictionary<string, PyMod> mods = new Dictionary<string, PyMod>(StringComparer.OrdinalIgnoreCase);
        private PyMod[] running = new PyMod[0];
        private PyMod console;
        private float nextCheck;
        private float nextScan;
        private bool symbolsChecked;

        /// <summary>The console, started the first time it's used.</summary>
        internal PyMod ConsoleMod
        {
            get
            {
                if (console == null)
                {
                    console = new PyMod(null, "Python console");
                    console.Load();
                    running = running.Concat(new[] { console }).ToArray();
                }
                return console;
            }
        }

        internal void ResetConsole()
        {
            ConsoleMod.Unload();
            console.Load();
        }

        internal void Begin(ManualLogSource log, string plugins)
        {
            Instance = this;
            World.Anchor = gameObject;
            this.log = log;
            this.plugins = plugins;
            Testing = File.Exists(Path.Combine(Path.Combine(plugins, "TotosModLoader-LiveEditor"), "TotosModLoader.LiveEditor.dll"));
            Lib = Path.Combine(Path.GetDirectoryName(typeof(Host).Assembly.Location) ?? "", "Lib");
            Assemblies = GameAssemblies();
            SceneManager.sceneLoaded += (scene, mode) =>
            {
                foreach (var mod in running)
                {
                    mod.SceneLoaded(scene.name);
                }
            };
            Scan();
        }

        /// <summary>The game's own assemblies (its Managed folder), BepInEx and Harmony.</summary>
        private static Assembly[] GameAssemblies()
        {
            string managed = Path.GetFullPath(Path.Combine(Application.dataPath, "Managed"));
            return AppDomain.CurrentDomain.GetAssemblies()
                .Where(a => !a.IsDynamic)
                .Where(a =>
                {
                    string name = a.GetName().Name;
                    if (name == "BepInEx" || name == "0Harmony")
                    {
                        return true;
                    }
                    try
                    {
                        string location = a.Location;
                        return !string.IsNullOrEmpty(location)
                            && Path.GetFullPath(location).StartsWith(managed, StringComparison.OrdinalIgnoreCase);
                    }
                    catch (Exception)
                    {
                        return false;
                    }
                })
                .ToArray();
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
                var mod = new PyMod(dir);
                mods[dir] = mod;
                log.LogInfo("Starting " + mod.Name + ".");
                var clock = Stopwatch.StartNew();
                mod.Load();
                if (clock.ElapsedMilliseconds > 500)
                {
                    log.LogInfo("Python took " + clock.ElapsedMilliseconds + " ms to start " + mod.Name + ".");
                }
            }
            running = mods.Values.Concat(console != null ? new[] { console } : new PyMod[0]).ToArray();
        }

        /// <summary>Folders with a main.py, up to two levels into BepInEx/plugins.</summary>
        private List<string> ModFolders()
        {
            var list = new List<string>();
            try
            {
                foreach (var dir in Directory.GetDirectories(plugins))
                {
                    if (File.Exists(Path.Combine(dir, PyMod.Entry)))
                    {
                        list.Add(dir);
                        continue;
                    }
                    foreach (var inner in Directory.GetDirectories(dir))
                    {
                        if (File.Exists(Path.Combine(inner, PyMod.Entry)))
                        {
                            list.Add(inner);
                        }
                    }
                }
            }
            catch (Exception e)
            {
                log.LogWarning("Couldn't look for Python mods: " + e.Message);
            }
            list.Sort(StringComparer.OrdinalIgnoreCase);
            return list;
        }

        private void Update()
        {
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
            string path = Path.Combine(Path.Combine(Paths.BepInExRootPath, "cache"), "python-symbols.json");
            string game = Application.version;
            if (Symbols.UpToDate(path, game, PyPlugin.Version))
            {
                return;
            }
            ThreadPool.QueueUserWorkItem(_ =>
            {
                try
                {
                    Symbols.Write(path, game, PyPlugin.Version, type => typeof(Component).IsAssignableFrom(type));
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
