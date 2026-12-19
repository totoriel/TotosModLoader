using System;
using System.Collections.Generic;
using System.Diagnostics;
using System.IO;
using System.Linq;
using System.Threading;
using BepInEx;
using BepInEx.Logging;
using UnityEngine;
using UnityEngine.SceneManagement;
using TotosModLoader.Scripting;

namespace TotosModLoader.Rust
{
    /// <summary>
    /// Runs mods written in Rust: every folder in BepInEx/plugins with a mod.wasm is one
    /// (Rust compiled to WebAssembly, with the toto crate). See README.md.
    /// </summary>
    [BepInPlugin(Guid, "Rust mods (Toto's Mod Loader)", Version)]
    public sealed class RustPlugin : BaseUnityPlugin
    {
        public const string Guid = "com.totosmodloader.rust";
        public const string Version = "1.0.0";

        private void Awake()
        {
            // Our own object, so the mods keep running whatever happens to BepInEx's.
            var host = new GameObject("Toto's Mod Loader Rust mods");
            DontDestroyOnLoad(host);
            host.AddComponent<Host>().Begin(Logger, Paths.PluginPath);
        }
    }

    /// <summary>Finds the Rust mods, runs their events, and notices new builds.</summary>
    internal sealed class Host : MonoBehaviour
    {
        /// <summary>
        /// A modder is testing (the launcher put its live editor in): the game's classes get
        /// listed for the editor's suggestions.
        /// </summary>
        private static bool testing;

        private ManualLogSource log;
        private string plugins;
        private readonly Dictionary<string, RustMod> mods = new Dictionary<string, RustMod>(StringComparer.OrdinalIgnoreCase);
        private RustMod[] running = new RustMod[0];
        private float nextCheck;
        private float nextScan;
        private bool symbolsChecked;

        internal void Begin(ManualLogSource log, string plugins)
        {
            World.Anchor = gameObject;
            this.log = log;
            this.plugins = plugins;
            testing = File.Exists(Path.Combine(Path.Combine(plugins, "TotosModLoader-LiveEditor"), "TotosModLoader.LiveEditor.dll"));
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
                mods[gone].Stop();
                log.LogInfo("Stopped " + mods[gone].Name + " (its folder is gone).");
                mods.Remove(gone);
            }
            foreach (var dir in found.Where(d => !mods.ContainsKey(d)))
            {
                var mod = new RustMod(dir);
                mods[dir] = mod;
                log.LogInfo("Starting " + mod.Name + ".");
                var clock = Stopwatch.StartNew();
                mod.Load();
                if (clock.ElapsedMilliseconds > 500)
                {
                    log.LogInfo("Starting " + mod.Name + " took " + clock.ElapsedMilliseconds + " ms.");
                }
            }
            running = mods.Values.ToArray();
        }

        /// <summary>Folders with a mod.wasm, up to two levels into BepInEx/plugins.</summary>
        private List<string> ModFolders()
        {
            var list = new List<string>();
            try
            {
                foreach (var dir in Directory.GetDirectories(plugins))
                {
                    if (File.Exists(Path.Combine(dir, RustMod.Entry)))
                    {
                        list.Add(dir);
                        continue;
                    }
                    foreach (var inner in Directory.GetDirectories(dir))
                    {
                        if (File.Exists(Path.Combine(inner, RustMod.Entry)))
                        {
                            list.Add(inner);
                        }
                    }
                }
            }
            catch (Exception e)
            {
                log.LogWarning("Couldn't look for Rust mods: " + e.Message);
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

        private void LateUpdate()
        {
            foreach (var mod in running)
            {
                mod.LateUpdate();
            }
        }

        /// <summary>
        /// While a modder tests (the live editor is there), lists the game's classes for the
        /// launcher's suggestions, on another thread, once per game version.
        /// </summary>
        private void WriteSymbols()
        {
            if (!testing)
            {
                return;
            }
            string path = Path.Combine(Path.Combine(Paths.BepInExRootPath, "cache"), "rust-symbols.json");
            string game = Application.version;
            if (Symbols.UpToDate(path, game, RustPlugin.Version))
            {
                return;
            }
            ThreadPool.QueueUserWorkItem(_ =>
            {
                try
                {
                    Symbols.Write(path, game, RustPlugin.Version, type => typeof(Component).IsAssignableFrom(type));
                    log.LogInfo("Listed the game's classes for the launcher's suggestions.");
                }
                catch (Exception e)
                {
                    log.LogWarning("Couldn't list the game's classes: " + e.Message);
                }
            });
        }
    }
}
