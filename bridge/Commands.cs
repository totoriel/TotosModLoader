using System;
using System.Collections.Generic;
using System.Linq;
using System.Reflection;
using UnityEngine;

namespace TotosModLoader.LiveEditor
{
    /// <summary>A mistake to show the user as is (not a bug).</summary>
    internal sealed class Problem : Exception
    {
        public Problem(string message)
            : base(message)
        {
        }
    }

    /// <summary>What the launcher can ask. Runs on the main thread.</summary>
    internal static class Commands
    {
        public static void Handle(Request request)
        {
            try
            {
                if (request.Cmd == "frame")
                {
                    // Answered later, once the frame has been drawn.
                    Runner.Instance.Frames.Capture(request);
                    return;
                }
                if (request.Cmd == "stream")
                {
                    // Pictures from now on, sent as they're drawn.
                    request.Reply(Runner.Instance.Frames.Stream(request));
                    return;
                }
                request.Reply(Run(request.Cmd, request.Args));
            }
            catch (Problem p)
            {
                request.Fail(p.Message);
            }
            catch (Exception e)
            {
                var inner = e is TargetInvocationException && e.InnerException != null ? e.InnerException : e;
                Runner.Instance.Log.LogWarning("Live editor: " + request.Cmd + " failed: " + inner);
                request.Fail(inner.Message);
            }
        }

        /// <summary>Calls the Lua runtime's console (lua/Plugin.cs), found by name: it's a separate plugin.</summary>
        private static object LuaConsole(string method, params object[] args) => CallLua("LuaConsole", method, args);

        private static object CallLua(string type, string method, params object[] args) =>
            CallRuntime("TotosModLoader.Lua." + type, "Lua", method, args);

        /// <summary>The Python runtime's console (python/Plugin.cs), the same way.</summary>
        private static object PythonConsole(string method, params object[] args) =>
            CallRuntime("TotosModLoader.Python.PythonConsole", "Python", method, args);

        private static object CallRuntime(string typeName, string language, string method, object[] args)
        {
            var found = AppDomain.CurrentDomain.GetAssemblies()
                .Select(assembly => assembly.GetType(typeName, false))
                .FirstOrDefault(t => t != null)
                ?? throw new Problem(language + " isn't running in this game: start it from a " + language + " mod (▶ Test in game).");
            try
            {
                return found.GetMethod(method).Invoke(null, args);
            }
            catch (TargetInvocationException e) when (e.InnerException != null)
            {
                throw new Problem(e.InnerException.Message);
            }
        }

        /// <summary>
        /// The Lua runtime's step-by-step debugger (lua/Debugger.cs). Called on the
        /// connection's own thread: it's thread-safe, and works while the game is paused.
        /// </summary>
        public static void Debugger(Request request)
        {
            try
            {
                var a = request.Args;
                switch (request.Cmd)
                {
                    case "lua-debug-state":
                        request.Reply(CallLua("LuaDebugger", "State"));
                        break;
                    case "lua-debug-command":
                        CallLua("LuaDebugger", "Command", Json.Str(a, "action"));
                        request.Reply(null);
                        break;
                    case "lua-debug-watches":
                        CallLua("LuaDebugger", "SetWatches", Json.OptStr(a, "code") ?? "");
                        request.Reply(null);
                        break;
                    case "lua-debug-breakpoints":
                        CallLua("LuaDebugger", "SetBreakpoints", Json.Str(a, "mod"), Json.Str(a, "file"), Json.OptStr(a, "lines") ?? "");
                        request.Reply(null);
                        break;
                    default:
                        request.Fail("The game's live editor doesn't know “" + request.Cmd + "”. Update the launcher?");
                        break;
                }
            }
            catch (Problem p)
            {
                request.Fail(p.Message);
            }
            catch (Exception e)
            {
                request.Fail(e.Message);
            }
        }

        private static object Run(string cmd, Dictionary<string, object> a)
        {
            switch (cmd)
            {
                case "hello":
                    return new Dictionary<string, object>
                    {
                        ["bridge"] = LiveEditorPlugin.Version,
                        ["game"] = Application.productName,
                        ["gameVersion"] = Application.version,
                        ["unity"] = Application.unityVersion,
                        ["screen"] = new List<object> { Screen.width, Screen.height },
                        // Sends pictures as they're drawn ("stream"), not only when asked.
                        ["stream"] = true,
                    };
                case "scenes":
                    return Hierarchy.Scenes();
                case "children":
                    return Hierarchy.Children(Hierarchy.Go(a));
                case "find":
                    return Hierarchy.Find(Json.OptStr(a, "query"));
                case "locate":
                {
                    // Where an object is, so the other copy of the game can find its own one.
                    var go = Hierarchy.Go(a);
                    return new Dictionary<string, object>
                    {
                        ["scene"] = Hierarchy.SceneOf(go),
                        ["path"] = Hierarchy.PathOf(go),
                    };
                }
                case "resolve":
                {
                    var go = Hierarchy.Resolve(Json.Str(a, "scene"), Json.Str(a, "path"));
                    return go != null ? (object)Hierarchy.Id(go) : null;
                }
                case "inspect":
                    return Inspector.Inspect(Hierarchy.Go(a), Json.Bool(a, "all"));
                case "set":
                    return Inspector.Set(a);
                case "enable":
                    return Inspector.Enable(a);
                case "activate":
                {
                    var go = Hierarchy.Go(a);
                    go.SetActive(Json.Bool(a, "active"));
                    return go.activeSelf;
                }
                case "pick":
                    return Viewport.Pick(Json.Num(a, "x"), Json.Num(a, "y"));
                case "move":
                    return Viewport.Move(Hierarchy.Go(a), (float)Json.Num(a, "dx"), (float)Json.Num(a, "dy"));
                case "assets":
                    return Builder.Assets(Json.Str(a, "type"), Json.OptStr(a, "query"));
                case "create":
                    return Builder.Create(a);
                case "delete":
                    Builder.Delete(Hierarchy.Go(a));
                    return null;
                case "rename":
                    return Builder.Rename(Hierarchy.Go(a), Json.Str(a, "name"));
                case "picture":
                    // How the game's picture is copied (for checking it on new graphics setups).
                    if (Json.Has(a, "flip"))
                    {
                        FrameGrabber.Flip = Json.Bool(a, "flip");
                    }
                    if (Json.Has(a, "srgb"))
                    {
                        FrameGrabber.Srgb = Json.Bool(a, "srgb");
                    }
                    return new Dictionary<string, object>
                    {
                        ["flip"] = FrameGrabber.Flip,
                        ["srgb"] = FrameGrabber.Srgb,
                        ["graphics"] = SystemInfo.graphicsDeviceType.ToString(),
                        ["linear"] = QualitySettings.activeColorSpace == ColorSpace.Linear,
                        ["asyncReadback"] = SystemInfo.supportsAsyncGPUReadback,
                    };
                case "lua":
                    // The launcher's Lua console, run by the Lua runtime when the game has it.
                    return LuaConsole("Run", Json.Str(a, "code"));
                case "lua-reset":
                    LuaConsole("Reset");
                    return null;
                case "python":
                    // The launcher's Python console, run by the Python runtime when the game has it.
                    return PythonConsole("Run", Json.Str(a, "code"));
                case "python-reset":
                    PythonConsole("Reset");
                    return null;
                case "view-state":
                    // Either copy: its save slot, room and camera (the editing copy follows the played one).
                    return ViewMode.State();
                case "view-go":
                {
                    Vector3? camera = null;
                    if (Json.Has(a, "x") && Json.Has(a, "y") && Json.Has(a, "z"))
                    {
                        camera = new Vector3((float)Json.Num(a, "x"), (float)Json.Num(a, "y"), (float)Json.Num(a, "z"));
                    }
                    return ViewMode.Go((int)Json.Long(a, "slot"), Json.OptStr(a, "scene"), Json.OptStr(a, "gate"), camera);
                }
                case "rooms":
                    // Every room of the game (the Local view opens any of them).
                    return ViewMode.Rooms();
                case "saves":
                    return ViewMode.Saves();
                case "view-place":
                    return ViewMode.Place(Json.Num(a, "x"), Json.Num(a, "y"), Json.Num(a, "z"));
                case "view-player":
                    return ViewMode.SetPlayer(a);
                case "script-outline":
                    // A script of the game's: its class, and its methods' names and parameters
                    // (read by reflection: no code).
                    return Inspector.Outline(Hierarchy.Go(a), Json.Str(a, "type"), Json.Int(a, "index", 0));
                case "view-frame":
                    return ViewMode.FrameRoom();
                case "view-title":
                    return ViewMode.TitleScreen();
                case "local-edits":
                    // The mod's kept changes, made by the editing copy itself.
                    return LocalEdits.Set(a.TryGetValue("edits", out var edits) ? edits as List<object> : null);
                case "view-camera":
                    return ViewMode.MoveCamera(
                        Json.Has(a, "dx") ? Json.Num(a, "dx") : 0,
                        Json.Has(a, "dy") ? Json.Num(a, "dy") : 0,
                        Json.Has(a, "zoom") ? Json.Num(a, "zoom") : 1,
                        Json.Has(a, "fx") ? Json.Num(a, "fx") : 0.5,
                        Json.Has(a, "fy") ? Json.Num(a, "fy") : 0.5,
                        Json.Has(a, "reset") && Json.Bool(a, "reset"));
                case "time":
                    if (Json.Has(a, "scale"))
                    {
                        Time.timeScale = Mathf.Clamp((float)Json.Num(a, "scale"), 0f, 10f);
                    }
                    return Time.timeScale;
                default:
                    throw new Problem("The game's live editor doesn't know “" + cmd + "”. Update the launcher?");
            }
        }
    }
}
