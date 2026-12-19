using System;
using System.Collections;
using System.Collections.Generic;
using System.IO;
using System.Linq;
using System.Reflection;
using System.Text.RegularExpressions;
using BepInEx.Logging;
using HarmonyLib;
using UnityEngine;

namespace TotosModLoader.LiveEditor
{
    /// <summary>
    /// The editing copy: a second copy of the game, started by the launcher with
    /// <see cref="Flag"/>, next to the copy being played. It's only for looking around and
    /// changing things, so it never saves (games, settings or shared data: the played copy
    /// uses the same files), makes no sound, ignores the keyboard and gamepads, hides
    /// Hornet, and its camera is the launcher's: dragged and zoomed from the game picture.
    /// It goes to the played copy's save and room when the launcher says so, and draws at
    /// 60 frames a second (the launcher keeps its window out of sight). The game's
    /// own code is found by name, so a game update that renames something breaks only that
    /// part.
    /// </summary>
    internal static class ViewMode
    {
        public const string Flag = "--toto-view";

        /// <summary>Frames a second (the live editor's picture streams as many).</summary>
        public const int Rate = 60;

        public static readonly bool On = Environment.GetCommandLineArgs().Contains(Flag);

        private static ManualLogSource log;
        private static readonly object Invulnerability = new object();
        private static GameObject hiddenHero;
        private static string goingTo;
        private static bool freeCamera;
        // Where the game's own camera was when the editor took it over (its view is framed in
        // the picture), and the played copy's camera when it's in the same room.
        private static Vector3? gameCamera;
        private static float gameOrthoSize;
        private static Vector3? playerCamera;
        // Physics holds still once the copy is in a room (edits to things with physics stay
        // put, as in Godot's editor), and runs while it travels (Hornet has to walk in).
        private static bool travelling;
        private static int trips;
        private static float settledSince = -1f;
        private static bool physicsPaused;
        private static SimulationMode2D physicsWas;

        // --- Starting: never save ---

        public static void Begin(ManualLogSource logger)
        {
            log = logger;
            Application.runInBackground = true;
            var harmony = new Harmony("com.totosmodloader.liveeditor.view");
            int blocked = 0;
            foreach (var (type, prefix) in new[]
            {
                // Games, restore points and backups.
                // (SaveGame, SaveGameData and SaveGameWithAutoSave.)
                ("GameManager", "SaveGame"),
                ("GameManager", "QueueSaveGame"),
                ("GameManager", "QueueAutoSave"),
                ("GameManager", "DoQueuedSaveGame"),
                ("GameManager", "DoSaveRestorePoint"),
                ("GameManager", "ClearSaveFile"),
                ("GameManager", "SaveStatusRecords"),
                ("Platform", "WriteSaveSlot"),
                ("Platform", "ClearSaveSlot"),
                ("Platform", "CreateSaveRestorePoint"),
                ("Platform", "WriteSaveBackup"),
                ("Platform", "SaveScreenCapture"),
                ("DesktopPlatform", "WriteSaveSlot"),
                ("DesktopPlatform", "ClearSaveSlot"),
                // Data shared between saves, and settings.
                ("CustomSharedData", "Save"),
                ("JsonSharedData", "Save"),
                ("JsonSharedData", "WriteAllBytesSafe"),
                ("PlayerPrefsSharedData", "Save"),
                ("DummyPlayerPrefsSharedData", "Save"),
                ("ConfigManager", "SaveConfig"),
                ("GameSettings", "Save"),
            })
            {
                blocked += Block(harmony, type, prefix);
            }
            log.LogInfo("Editing copy: saving is off (" + blocked + " of the game's save methods blocked).");
            // Doors don't take the hidden Hornet anywhere: the copy stays in the room it's shown.
            int doors = Block(harmony, "TransitionPoint", "OnTrigger");
            log.LogInfo("Editing copy: doors are off (" + doors + " methods).");
        }

        /// <summary>
        /// Every method of <paramref name="typeName"/> whose name starts with
        /// <paramref name="prefix"/> does nothing (and tells whoever waits that it worked).
        /// </summary>
        private static int Block(Harmony harmony, string typeName, string prefix)
        {
            var type = AccessTools.TypeByName(typeName);
            if (type == null)
            {
                log.LogWarning("Editing copy: no " + typeName + " in this game version.");
                return 0;
            }
            int count = 0;
            var skip = new HarmonyMethod(typeof(ViewMode).GetMethod(nameof(Skip), BindingFlags.NonPublic | BindingFlags.Static));
            foreach (var method in type.GetMethods(BindingFlags.Public | BindingFlags.NonPublic | BindingFlags.Instance | BindingFlags.Static | BindingFlags.DeclaredOnly))
            {
                if (!method.Name.StartsWith(prefix, StringComparison.Ordinal) || method.IsAbstract || method.IsGenericMethodDefinition)
                {
                    continue;
                }
                try
                {
                    harmony.Patch(method, prefix: skip);
                    count++;
                }
                catch (Exception e)
                {
                    log.LogWarning("Editing copy: couldn't stop " + typeName + "." + method.Name + ": " + e.Message);
                }
            }
            return count;
        }

        private static bool Skip(object[] __args)
        {
            foreach (var arg in __args ?? new object[0])
            {
                if (arg is Action<bool> done)
                {
                    try
                    {
                        done(true);
                    }
                    catch (Exception)
                    {
                        // Whatever waited is gone.
                    }
                }
            }
            return false;
        }

        // --- Every frame: no sound, no input, no Hornet, a steady 60 frames ---

        public static void Tick()
        {
            AudioListener.volume = 0f;
            // Only seen in the live editor's picture, which shows 60 frames a second: its
            // window is off screen, so it can't wait for the screen (the game sets these
            // from its settings as it goes).
            if (QualitySettings.vSyncCount != 0)
            {
                QualitySettings.vSyncCount = 0;
            }
            if (Application.targetFrameRate != Rate)
            {
                Application.targetFrameRate = Rate;
            }
            StopInput();
            HideHero();
            // While the view is moved, the interface is shown in the room (as Godot's editor
            // shows a CanvasLayer), not stuck to the view.
            InterfaceView.Tick(freeCamera, MainCamera(), gameCamera, gameOrthoSize);
            HoldPhysics();
        }

        /// <summary>
        /// Stops physics a moment after the copy has settled in a room, and lets it run again
        /// while it goes somewhere: the room only fades in once the hidden Hornet has walked in.
        /// </summary>
        private static void HoldPhysics()
        {
            string state = null;
            var gm = Singleton("GameManager");
            try
            {
                state = gm == null ? null : PropertyOf(gm, "GameState")?.GetValue(gm, null)?.ToString();
            }
            catch (Exception)
            {
                // Not ready yet.
            }
            float now = Time.unscaledTime;
            bool inRoom = !travelling && state == "PLAYING";
            if (!inRoom)
            {
                settledSince = -1f;
            }
            else if (settledSince < 0f)
            {
                settledSince = now;
            }
            bool pause = inRoom && now - settledSince > 1.5f;
            if (pause && !physicsPaused)
            {
                physicsWas = Physics2D.simulationMode;
                Physics2D.simulationMode = SimulationMode2D.Script;
                physicsPaused = true;
            }
            else if (!pause && physicsPaused)
            {
                Physics2D.simulationMode = physicsWas;
                physicsPaused = false;
            }
        }

        /// <summary>A trip to a room: physics runs until it's over.</summary>
        private static IEnumerator Trip(IEnumerator inner)
        {
            int mine = ++trips;
            travelling = true;
            try
            {
                while (inner.MoveNext())
                {
                    yield return inner.Current;
                }
            }
            finally
            {
                if (trips == mine)
                {
                    travelling = false;
                }
            }
        }

        // The game's code, found by name once: searching for a type goes through every
        // loaded assembly, which every frame held the copy to about 30 frames a second.
        private static readonly Dictionary<string, PropertyInfo> Instances = new Dictionary<string, PropertyInfo>();
        private static readonly Dictionary<(Type, string, int), MethodInfo> Methods = new Dictionary<(Type, string, int), MethodInfo>();
        private static readonly Dictionary<(Type, string), FieldInfo> Fields = new Dictionary<(Type, string), FieldInfo>();

        private static object Singleton(string typeName)
        {
            if (!Instances.TryGetValue(typeName, out var property))
            {
                for (var t = AccessTools.TypeByName(typeName); t != null && property == null; t = t.BaseType)
                {
                    property = t.GetProperty("Instance", BindingFlags.Public | BindingFlags.NonPublic | BindingFlags.Static)
                        ?? t.GetProperty("instance", BindingFlags.Public | BindingFlags.NonPublic | BindingFlags.Static);
                }
                Instances[typeName] = property;
            }
            if (property == null)
            {
                return null;
            }
            try
            {
                return property.GetValue(null, null);
            }
            catch (Exception)
            {
                return null;
            }
        }

        private static void Call(object target, string method, params object[] args)
        {
            if (target == null)
            {
                return;
            }
            var key = (target.GetType(), method, args.Length);
            if (!Methods.TryGetValue(key, out var found))
            {
                found = target.GetType().GetMethods(BindingFlags.Public | BindingFlags.NonPublic | BindingFlags.Instance)
                    .FirstOrDefault(m => m.Name == method && m.GetParameters().Length == args.Length);
                Methods[key] = found;
            }
            try
            {
                found?.Invoke(target, args);
            }
            catch (Exception)
            {
                // The game wasn't ready for it this frame.
            }
        }

        private static object FieldOf(object target, string name)
        {
            if (target == null)
            {
                return null;
            }
            var key = (target.GetType(), name);
            if (!Fields.TryGetValue(key, out var field))
            {
                field = AccessTools.Field(target.GetType(), name);
                Fields[key] = field;
            }
            return field?.GetValue(target);
        }

        private static readonly Dictionary<(Type, string), MethodInfo> NoArgMethods = new Dictionary<(Type, string), MethodInfo>();
        private static readonly Dictionary<(Type, string), PropertyInfo> Properties = new Dictionary<(Type, string), PropertyInfo>();

        private static MethodInfo MethodOf(object target, string name)
        {
            var key = (target.GetType(), name);
            if (!NoArgMethods.TryGetValue(key, out var method))
            {
                method = AccessTools.Method(target.GetType(), name);
                NoArgMethods[key] = method;
            }
            return method;
        }

        private static PropertyInfo PropertyOf(object target, string name)
        {
            var key = (target.GetType(), name);
            if (!Properties.TryGetValue(key, out var property))
            {
                property = AccessTools.Property(target.GetType(), name);
                Properties[key] = property;
            }
            return property;
        }

        private static float nextInputStop;

        private static void StopInput()
        {
            // The game turns input back on as it goes (menus, scenes): turn it off again.
            if (Time.unscaledTime < nextInputStop)
            {
                return;
            }
            nextInputStop = Time.unscaledTime + 0.25f;
            var input = Singleton("InputHandler");
            Call(input, "StopAcceptingInput");
            Call(input, "StopUIInput");
        }

        private static Renderer[] heroRenderers = new Renderer[0];
        private static float nextRendererLook;

        private static void HideHero()
        {
            var hero = Singleton("HeroController") as Component;
            if (hero == null)
            {
                hiddenHero = null;
                return;
            }
            // Her parts, looked for again a few times a second (effects come and go).
            if (hiddenHero != hero.gameObject || Time.unscaledTime >= nextRendererLook)
            {
                heroRenderers = hero.GetComponentsInChildren<Renderer>(true);
                nextRendererLook = Time.unscaledTime + 0.2f;
            }
            foreach (var renderer in heroRenderers)
            {
                if (renderer != null && renderer.enabled)
                {
                    renderer.enabled = false;
                }
            }
            if (hiddenHero == hero.gameObject)
            {
                return;
            }
            hiddenHero = hero.gameObject;
            // She still walks in through doors (the game shows a room once she has), but
            // takes no damage and, with input off, stands still.
            Call(hero, "RelinquishControl");
            Call(hero, "IgnoreInput");
            Call(hero, "AddInvulnerabilitySource", Invulnerability);
        }

        // --- Where it is: the played copy's save and room ---

        /// <summary>What a copy shows: the save slot, the room, and whether it's in the game.</summary>
        public static Dictionary<string, object> State()
        {
            var gm = Singleton("GameManager");
            object Field(string name) => FieldOf(gm, name);
            bool gameplay = false;
            try
            {
                gameplay = gm != null && (bool)MethodOf(gm, "IsGameplayScene").Invoke(gm, null);
            }
            catch (Exception)
            {
                // Not ready yet.
            }
            var cam = MainCamera();
            return new Dictionary<string, object>
            {
                ["view"] = On,
                ["slot"] = Field("profileID"),
                ["scene"] = Field("sceneName") as string,
                ["gate"] = Field("entryGateName") as string,
                ["gameplay"] = gameplay,
                ["state"] = gm == null ? null : PropertyOf(gm, "GameState")?.GetValue(gm, null)?.ToString(),
                ["camera"] = cam == null ? null : new List<object> { cam.transform.position.x, cam.transform.position.y, cam.transform.position.z },
                ["freeCamera"] = freeCamera,
                ["goingTo"] = goingTo,
                ["physicsPaused"] = physicsPaused,
            };
        }

        /// <summary>
        /// Goes to a room of a save (loading the save from the title screen first), entering
        /// by <paramref name="gate"/> (the door the played copy came in by). With
        /// <paramref name="camera"/>, the camera is put there once it's in (the played
        /// copy's camera: both copies' rooms have the same coordinates); otherwise it
        /// follows the game again.
        /// </summary>
        public static object Go(int slot, string scene, string gate, Vector3? camera)
        {
            if (!On)
            {
                throw new Problem("Only the editing copy goes to rooms on its own.");
            }
            goingTo = scene;
            Runner.Instance.StartCoroutine(Trip(GoRoutine(slot, scene, gate ?? "", camera)));
            return State();
        }

        private static IEnumerator GoRoutine(int slot, string scene, string gate, Vector3? camera)
        {
            bool InGame() => (bool)(State()["gameplay"] ?? false);
            if (InGame() && slot > 0 && !Equals(State()["slot"], slot))
            {
                // Another save: back to the title screen first (nothing is saved here).
                log.LogInfo("Editing copy: switching to save " + slot + ".");
                Call(Singleton("GameManager"), "ReturnToMainMenuNoSave");
                float until = Time.unscaledTime + 60f;
                while (Time.unscaledTime < until && goingTo == scene && State()["state"] as string != "MAIN_MENU")
                {
                    yield return null;
                }
            }
            if (string.IsNullOrEmpty(gate) && !string.IsNullOrEmpty(scene))
            {
                // Through one of the room's own doors (the map knows them).
                gate = RoomMap().TryGetValue(scene, out var room) ? room.Gates.FirstOrDefault() ?? "" : "";
            }
            if (!InGame() && slot > 0)
            {
                log.LogInfo("Editing copy: loading save " + slot + ".");
                float until = Time.unscaledTime + 90f;
                float again = 0f;
                while (!InGame() && Time.unscaledTime < until && goingTo == scene)
                {
                    // The title screen ignores a load until it has settled: ask again while
                    // it's still there.
                    if (Time.unscaledTime >= again && State()["state"] as string == "MAIN_MENU")
                    {
                        again = Time.unscaledTime + 5f;
                        Call(Singleton("GameManager"), "LoadGameFromUI", slot);
                    }
                    yield return null;
                }
            }
            string now = State()["scene"] as string;
            if (!string.IsNullOrEmpty(scene) && now != scene && goingTo == scene)
            {
                // The room the save (or the last trip) is entering has to be fully in first:
                // leaving it while Hornet is still arriving breaks her arrival in the next.
                float settled = Time.unscaledTime + 60f;
                while (Time.unscaledTime < settled && goingTo == scene && InGame() && State()["state"] as string != "PLAYING")
                {
                    yield return null;
                }
                yield return new WaitForSecondsRealtime(0.5f);
                if (goingTo != scene)
                {
                    yield break;
                }
                log.LogInfo("Editing copy: going to " + scene + (gate.Length > 0 ? " by " + gate : "") + ".");
                Call(Singleton("GameManager"), "ChangeToScene", scene, gate, 0f);
                float until = Time.unscaledTime + 30f;
                while (Time.unscaledTime < until && !(State()["scene"] as string == scene && State()["state"] as string == "PLAYING"))
                {
                    yield return null;
                }
            }
            if (goingTo != scene)
            {
                // Asked to go somewhere else meanwhile.
                yield break;
            }
            if (camera.HasValue)
            {
                var cam = MainCamera();
                if (cam != null)
                {
                    SetFree(true);
                    var mover = cam.transform.parent != null ? cam.transform.parent : cam.transform;
                    mover.position += camera.Value - cam.transform.position;
                }
            }
            else
            {
                SetFree(false);
            }
        }

        // --- The camera: dragged and zoomed from the launcher ---

        private static object Cameras() => Singleton("GameCameras");

        private static UnityEngine.Camera MainCamera()
        {
            var cameras = Cameras();
            var cam = FieldOf(cameras, "mainCamera") as UnityEngine.Camera;
            return cam != null ? cam : UnityEngine.Camera.main;
        }

        /// <summary>Turns the game's camera control off (the launcher moves it) or back on (it follows Hornet).</summary>
        private static void SetFree(bool free)
        {
            if (free && !freeCamera && MainCamera() is UnityEngine.Camera cam && cam != null)
            {
                gameCamera = cam.transform.position;
                gameOrthoSize = cam.orthographicSize;
            }
            else if (!free && freeCamera && gameCamera is Vector3 home && MainCamera() is UnityEngine.Camera back && back != null)
            {
                // Back where the game had it: the game steers the camera sideways and up and
                // down, but not how far back it is (zooming changed that).
                var mover = back.transform.parent != null ? back.transform.parent : back.transform;
                mover.position += home - back.transform.position;
                if (back.orthographic)
                {
                    back.orthographicSize = gameOrthoSize;
                }
            }
            if (!free)
            {
                gameCamera = null;
            }
            var cameras = Cameras();
            if (cameras != null)
            {
                foreach (var name in new[] { "cameraController", "cameraTarget" })
                {
                    if (FieldOf(cameras, name) is Behaviour behaviour && behaviour != null)
                    {
                        behaviour.enabled = !free;
                    }
                }
            }
            freeCamera = free;
        }

        /// <summary>
        /// Moves the camera: <paramref name="dx"/>, <paramref name="dy"/> drag the picture by
        /// those fractions of its width and height; <paramref name="zoom"/> (above 1 closer,
        /// below 1 farther) keeps the point at <paramref name="fx"/>, <paramref name="fy"/>
        /// (fractions from the top left) where it is.
        /// </summary>
        public static object MoveCamera(double dx, double dy, double zoom, double fx, double fy, bool reset)
        {
            if (!On)
            {
                throw new Problem("Only the editing copy's camera moves freely.");
            }
            if (reset)
            {
                SetFree(false);
                return State();
            }
            var cam = MainCamera();
            if (cam == null)
            {
                throw new Problem("The game has no camera right now.");
            }
            if (!freeCamera)
            {
                SetFree(true);
            }
            // What the camera moves: the object the game's camera control moves.
            var mover = cam.transform.parent != null ? cam.transform.parent : cam.transform;
            float aspect = cam.aspect;
            float Height() => cam.orthographic
                ? cam.orthographicSize * 2f
                : 2f * Mathf.Abs(cam.transform.position.z) * Mathf.Tan(cam.fieldOfView * 0.5f * Mathf.Deg2Rad);
            float height = Height();
            float width = height * aspect;
            if (dx != 0 || dy != 0)
            {
                mover.position += new Vector3(-(float)dx * width, (float)dy * height, 0f);
            }
            if (zoom > 0 && Math.Abs(zoom - 1) > 1e-6)
            {
                // The point under the pointer, relative to the picture's middle, before and after.
                float ox = (float)(fx - 0.5), oy = (float)(0.5 - fy);
                float factor = Mathf.Clamp((float)(1 / zoom), 0.05f, 20f);
                if (cam.orthographic)
                {
                    cam.orthographicSize = Mathf.Clamp(cam.orthographicSize * factor, 0.5f, 500f);
                }
                else
                {
                    // The world is around z = 0 and the camera looks at it from in front:
                    // moving it nearer or farther zooms (the game's layers keep their depth).
                    float z = cam.transform.position.z;
                    float side = z <= 0 ? -1f : 1f;
                    float distance = Mathf.Abs(z);
                    float wanted = Mathf.Clamp(distance * factor, 2f, 2000f);
                    mover.position += new Vector3(0f, 0f, side * (wanted - distance));
                }
                float newHeight = Height();
                float newWidth = newHeight * aspect;
                mover.position += new Vector3(ox * (width - newWidth), oy * (height - newHeight), 0f);
            }
            return State();
        }
        // --- Rooms: any of the game's rooms, opened in the editing copy ---

        private sealed class Room
        {
            public string Zone;
            public List<string> Gates = new List<string>();
        }

        private static Dictionary<string, Room> roomMap;

        /// <summary>The game's map of its rooms (SceneTeleportMap): each one's area and doors.</summary>
        private static Dictionary<string, Room> RoomMap()
        {
            if (roomMap != null)
            {
                return roomMap;
            }
            var found = new Dictionary<string, Room>();
            try
            {
                var type = AccessTools.TypeByName("SceneTeleportMap");
                var get = type?.GetMethod("GetTeleportMap", BindingFlags.Public | BindingFlags.NonPublic | BindingFlags.Static | BindingFlags.Instance);
                object target = get == null || get.IsStatic ? null : Singleton("SceneTeleportMap");
                if (get?.Invoke(target, null) is IEnumerable map)
                {
                    foreach (var item in map)
                    {
                        object key, value;
                        if (item is DictionaryEntry entry)
                        {
                            key = entry.Key;
                            value = entry.Value;
                        }
                        else
                        {
                            var t = item.GetType();
                            key = t.GetProperty("Key")?.GetValue(item, null);
                            value = t.GetProperty("Value")?.GetValue(item, null);
                        }
                        if (!(key is string name) || value == null)
                        {
                            continue;
                        }
                        var room = new Room { Zone = FieldOf(value, "MapZone")?.ToString() };
                        if (FieldOf(value, "TransitionGates") is IEnumerable gates)
                        {
                            room.Gates.AddRange(gates.OfType<string>().Where(g => !string.IsNullOrEmpty(g)));
                        }
                        found[name] = room;
                    }
                }
            }
            catch (Exception e)
            {
                log?.LogWarning("Live editor: couldn't read the game's map of rooms: " + (e.InnerException ?? e).Message);
            }
            roomMap = found;
            return found;
        }

        /// <summary>
        /// Every room of the game, from its map of rooms and its catalog of scenes ("Scenes/…"
        /// in Addressables): name, area and doors.
        /// </summary>
        public static List<object> Rooms()
        {
            var map = RoomMap();
            var names = new HashSet<string>(map.Keys);
            foreach (var key in AddressableKeys())
            {
                if (key.StartsWith("Scenes/", StringComparison.Ordinal))
                {
                    names.Add(key.Substring("Scenes/".Length));
                }
            }
            return names
                .OrderBy(n => n, StringComparer.OrdinalIgnoreCase)
                .Select(n =>
                {
                    map.TryGetValue(n, out var room);
                    return (object)new Dictionary<string, object>
                    {
                        ["name"] = n,
                        ["zone"] = room?.Zone,
                        ["gates"] = (room?.Gates ?? new List<string>()).Cast<object>().ToList(),
                    };
                })
                .ToList();
        }

        private static IEnumerable<string> AddressableKeys()
        {
            var keys = new List<string>();
            try
            {
                var addressables = AccessTools.TypeByName("UnityEngine.AddressableAssets.Addressables");
                var locators = addressables?.GetProperty("ResourceLocators", BindingFlags.Public | BindingFlags.Static)?.GetValue(null, null) as IEnumerable;
                foreach (var locator in locators ?? new object[0])
                {
                    var list = locator.GetType().GetProperty("Keys")?.GetValue(locator, null) as IEnumerable;
                    keys.AddRange((list ?? new object[0]).OfType<string>());
                }
            }
            catch (Exception)
            {
                // No catalog: the map is enough.
            }
            return keys;
        }

        private static readonly Regex SaveFile = new Regex(@"^user(\d+)\.dat$", RegexOptions.IgnoreCase);

        /// <summary>The game's save slots on this computer, the last one played first.</summary>
        public static List<object> Saves()
        {
            var newest = new Dictionary<int, DateTime>();
            try
            {
                var root = Application.persistentDataPath;
                foreach (var dir in new[] { root }.Concat(Directory.GetDirectories(root)))
                {
                    foreach (var file in Directory.GetFiles(dir, "user*.dat"))
                    {
                        var match = SaveFile.Match(Path.GetFileName(file));
                        if (!match.Success || !int.TryParse(match.Groups[1].Value, out int slot))
                        {
                            continue;
                        }
                        var at = File.GetLastWriteTimeUtc(file);
                        if (!newest.TryGetValue(slot, out var seen) || at > seen)
                        {
                            newest[slot] = at;
                        }
                    }
                }
            }
            catch (Exception e)
            {
                log?.LogWarning("Live editor: couldn't list the saves: " + e.Message);
            }
            return newest
                .OrderByDescending(p => p.Value)
                .Select(p => (object)new Dictionary<string, object>
                {
                    ["slot"] = p.Key,
                    ["modified"] = p.Value.ToString("o"),
                })
                .ToList();
        }

        /// <summary>Back to the title screen (to edit the menus). Nothing is saved.</summary>
        public static object TitleScreen()
        {
            if (!On)
            {
                throw new Problem("Only the editing copy goes to the title screen on its own.");
            }
            goingTo = null;
            Call(Singleton("GameManager"), "ReturnToMainMenuNoSave");
            return State();
        }

        /// <summary>Moves the camera back so the whole room is in the picture.</summary>
        public static object FrameRoom()
        {
            if (!On)
            {
                throw new Problem("Only the editing copy's camera moves freely.");
            }
            var cam = MainCamera() ?? throw new Problem("The game has no camera right now.");
            var gm = Singleton("GameManager");
            float width = FieldOf(gm, "sceneWidth") is float w ? w : 0f;
            float height = FieldOf(gm, "sceneHeight") is float h ? h : 0f;
            if (width <= 0 || height <= 0)
            {
                throw new Problem("This isn't a room (open one in Rooms first).");
            }
            SetFree(true);
            var mover = cam.transform.parent != null ? cam.transform.parent : cam.transform;
            var center = new Vector3(width / 2f, height / 2f, 0f);
            Vector3 wanted;
            if (cam.orthographic)
            {
                cam.orthographicSize = Mathf.Clamp(Mathf.Max(height / 2f, width / 2f / cam.aspect) * 1.05f, 0.5f, 500f);
                wanted = new Vector3(center.x, center.y, cam.transform.position.z);
            }
            else
            {
                float tan = Mathf.Tan(cam.fieldOfView * 0.5f * Mathf.Deg2Rad);
                float distance = Mathf.Max(height / 2f / tan, width / 2f / (tan * cam.aspect)) * 1.05f;
                wanted = new Vector3(center.x, center.y, -Mathf.Clamp(distance, 2f, 2000f));
            }
            mover.position += wanted - cam.transform.position;
            return State();
        }
        // --- Where the cameras are: the game's own and the player's, framed in the picture ---

        /// <summary>Puts the camera at a place (the launcher's Back after Frame room).</summary>
        public static object Place(double x, double y, double z)
        {
            if (!On)
            {
                throw new Problem("Only the editing copy's camera moves freely.");
            }
            var cam = MainCamera() ?? throw new Problem("The game has no camera right now.");
            if (!freeCamera)
            {
                SetFree(true);
            }
            var mover = cam.transform.parent != null ? cam.transform.parent : cam.transform;
            mover.position += new Vector3((float)x, (float)y, (float)z) - cam.transform.position;
            return State();
        }

        /// <summary>Where the played copy's camera is (null: not in this room), to frame what the player sees.</summary>
        public static object SetPlayer(Dictionary<string, object> args)
        {
            playerCamera = Json.Has(args, "x") && Json.Has(args, "y") && Json.Has(args, "z")
                ? new Vector3((float)Json.Num(args, "x"), (float)Json.Num(args, "y"), (float)Json.Num(args, "z"))
                : (Vector3?)null;
            return null;
        }

        /// <summary>
        /// For each picture: what the game's own camera shows (while the editor has moved the
        /// view) and what the player sees, as boxes on screen, like Godot's camera frames.
        /// </summary>
        public static void AddFrames(Dictionary<string, object> header)
        {
            if (!On)
            {
                return;
            }
            var cam = MainCamera();
            if (cam == null)
            {
                return;
            }
            if (freeCamera && gameCamera is Vector3 game && ViewRect(cam, game, gameOrthoSize) is Rect g)
            {
                header["gameView"] = new List<object> { g.x, g.y, g.width, g.height };
            }
            if (playerCamera is Vector3 player && ViewRect(cam, player, gameOrthoSize > 0 ? gameOrthoSize : cam.orthographicSize) is Rect p)
            {
                header["playerView"] = new List<object> { p.x, p.y, p.width, p.height };
            }
        }

        /// <summary>
        /// What a camera like the game's, at <paramref name="at"/>, shows of the room's plane
        /// (z = 0), as a box on the screen of <paramref name="cam"/> (pixels from the top-left).
        /// </summary>
        private static Rect? ViewRect(UnityEngine.Camera cam, Vector3 at, float orthoSize)
        {
            float halfHeight = cam.orthographic
                ? orthoSize
                : Mathf.Abs(at.z) * Mathf.Tan(cam.fieldOfView * 0.5f * Mathf.Deg2Rad);
            float halfWidth = halfHeight * cam.aspect;
            var corners = new[]
            {
                new Vector3(at.x - halfWidth, at.y - halfHeight, 0f),
                new Vector3(at.x + halfWidth, at.y - halfHeight, 0f),
                new Vector3(at.x - halfWidth, at.y + halfHeight, 0f),
                new Vector3(at.x + halfWidth, at.y + halfHeight, 0f),
            };
            var box = Viewport.Enclose(corners.Select(cam.WorldToScreenPoint).Where(c => c.z >= 0));
            if (!(box is Rect b))
            {
                return null;
            }
            return new Rect(b.x, Screen.height - b.yMax, b.width, b.height);
        }
    }
}
