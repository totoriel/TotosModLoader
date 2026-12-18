using System.Collections.Generic;
using System.Diagnostics;
using System.IO;
using BepInEx;
using BepInEx.Logging;
using UnityEngine;
using UnityEngine.SceneManagement;

namespace TotosModLoader.LiveEditor
{
    /// <summary>
    /// Lets the live editor in Toto's Mod Loader see and change the running game. It listens
    /// only on 127.0.0.1 and only answers a launcher that knows the password it writes
    /// into the profile's BepInEx folder. The launcher adds this plugin when it starts
    /// the game for editing, and takes it out again for normal play.
    /// </summary>
    [BepInPlugin(Guid, "Live editor (Toto's Mod Loader)", Version)]
    public sealed class LiveEditorPlugin : BaseUnityPlugin
    {
        public const string Guid = "com.totosmodloader.liveeditor";
        public const string Version = "1.0.0";

        private void Awake()
        {
            // Our own object, so the editor keeps working whatever happens to BepInEx's.
            var host = new GameObject("Toto's Mod Loader live editor");
            DontDestroyOnLoad(host);
            // The editing copy (a second copy of the game, see ViewMode) has its own connection file.
            if (ViewMode.On)
            {
                ViewMode.Begin(Logger);
            }
            string file = ViewMode.On ? "live-view.json" : "live-editor.json";
            host.AddComponent<Runner>().Begin(Logger, Path.Combine(Paths.BepInExRootPath, file));
        }
    }

    /// <summary>Does the editor's work on Unity's main thread, the only one allowed to touch the game.</summary>
    internal sealed class Runner : MonoBehaviour
    {
        internal static Runner Instance;
        internal ManualLogSource Log;
        internal readonly FrameGrabber Frames = new FrameGrabber();
        private readonly Stopwatch clock = new Stopwatch();
        private Server server;
        private string connectionFile;

        internal void Begin(ManualLogSource log, string file)
        {
            Instance = this;
            Log = log;
            connectionFile = file;
            server = new Server(log);
            int port = server.Start();
            File.WriteAllText(file, Json.Write(new Dictionary<string, object>
            {
                ["port"] = port,
                ["token"] = server.Token,
                ["pid"] = Process.GetCurrentProcess().Id,
                ["version"] = LiveEditorPlugin.Version,
                ["view"] = ViewMode.On,
            }));
            SceneManager.sceneLoaded += (scene, mode) => server?.Broadcast("scenes");
            SceneManager.sceneUnloaded += scene => server?.Broadcast("scenes");
            log.LogInfo("Live editor ready on 127.0.0.1:" + port);
        }

        private void Update()
        {
            if (ViewMode.On)
            {
                ViewMode.Tick();
            }
            if (server == null)
            {
                return;
            }
            // A few milliseconds a frame at most, so editing never makes the game stutter.
            clock.Restart();
            while (clock.ElapsedMilliseconds < 6 && server.Requests.TryDequeue(out var request))
            {
                Commands.Handle(request);
            }
        }

        // After the game's own updates: the mod's "keep applying" changes win.
        private void LateUpdate()
        {
            if (ViewMode.On)
            {
                LocalEdits.Tick();
            }
        }

        private void OnApplicationQuit() => Shutdown();

        private void OnDestroy() => Shutdown();

        private void Shutdown()
        {
            server?.Stop();
            server = null;
            try
            {
                File.Delete(connectionFile);
            }
            catch (System.Exception)
            {
                // Gone already, or locked: the launcher ignores a stale file anyway.
            }
        }
    }
}
