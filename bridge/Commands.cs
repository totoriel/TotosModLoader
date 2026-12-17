using System;
using System.Collections.Generic;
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
                    };
                case "scenes":
                    return Hierarchy.Scenes();
                case "children":
                    return Hierarchy.Children(Hierarchy.Go(a));
                case "find":
                    return Hierarchy.Find(Json.OptStr(a, "query"));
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
