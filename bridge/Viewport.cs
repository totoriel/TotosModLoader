using System;
using System.Collections;
using System.Collections.Concurrent;
using System.Collections.Generic;
using System.Linq;
using System.Threading;
using UnityEngine;
using UnityEngine.Experimental.Rendering;
using UnityEngine.Rendering;
using UnityEngine.Tilemaps;
using UnityEngine.UI;
using Object = UnityEngine.Object;

namespace TotosModLoader.LiveEditor
{
    /// <summary>
    /// Pictures of the game for the launcher's viewport. The screen is copied on the GPU,
    /// shrunk, read back without waiting, and compressed on other threads. While the
    /// launcher streams, every drawn frame is sent (up to a rate), as long as it keeps
    /// asking; otherwise one picture per request.
    /// </summary>
    internal sealed class FrameGrabber
    {
        /// <summary>Whether the copied screen comes out upside down (it does on Direct3D).</summary>
        public static bool Flip = SystemInfo.graphicsUVStartsAtTop;

        /// <summary>Whether the pixels read back are sRGB-encoded (for the JPEG's colors).</summary>
        public static bool Srgb;

        /// <summary>The request id streamed pictures carry (requests start at 1).</summary>
        private const long StreamId = 0;

        /// <summary>
        /// Pictures being read back, compressed or sent at once. Reading back takes a few
        /// frames and compressing about one, so several overlap; past that, frames are
        /// skipped instead of piling up.
        /// </summary>
        private const int MaxBusy = 8;

        private readonly WaitForEndOfFrame endOfFrame = new WaitForEndOfFrame();
        private readonly ConcurrentBag<byte[]> buffers = new ConcurrentBag<byte[]>();
        private RenderTexture full;
        private RenderTexture small;
        private Texture2D fallback;
        private int busy;

        // The stream, while the launcher keeps asking for it.
        private Client streamTo;
        private int streamWidth;
        private GameObject streamSelected;
        private float interval;
        private float until;
        private float nextAt;
        private bool streaming;
        private bool warned;

        // Frames drawn and skipped (too many pictures under way) in the last second.
        private float countFrom;
        private int drawn;
        private int skipped;
        private int lastDrawn;
        private int lastSkipped;

        public void Capture(Request request)
        {
            int width = Json.Int(request.Args, "width", 960);
            var selected = Selected(request.Args);
            Runner.Instance.StartCoroutine(AtEndOfFrame(request, width, selected));
        }

        /// <summary>
        /// Starts sending pictures as they're drawn (or changes what's sent): at most
        /// <c>width</c> pixels wide and <c>fps</c> a second, with <c>select</c>'s box. It
        /// stops <c>seconds</c> after the launcher last asked, so a launcher that stops
        /// looking doesn't keep the game busy.
        /// </summary>
        public object Stream(Request request)
        {
            var a = request.Args;
            streamTo = request.Client;
            streamWidth = Json.Int(a, "width", 960);
            streamSelected = Selected(a);
            interval = 1f / Mathf.Clamp(Json.Int(a, "fps", 60), 1, 240);
            double seconds = Json.Has(a, "seconds") ? Json.Num(a, "seconds") : 1.5;
            until = Time.realtimeSinceStartup + Mathf.Clamp((float)seconds, 0.1f, 10f);
            if (!streaming)
            {
                streaming = true;
                nextAt = 0;
                Runner.Instance.StartCoroutine(Streaming());
            }
            return true;
        }

        private static GameObject Selected(Dictionary<string, object> args)
        {
            if (!Json.Has(args, "select"))
            {
                return null;
            }
            try
            {
                return Hierarchy.Go(Json.Long(args, "select"));
            }
            catch (Problem)
            {
                // Gone: just no selection box.
                return null;
            }
        }

        private IEnumerator AtEndOfFrame(Request request, int maxWidth, GameObject selected)
        {
            // The screen is only complete once the frame has been drawn.
            yield return endOfFrame;
            try
            {
                Grab(request.Client, request.Id, maxWidth, selected, request.Fail);
            }
            catch (Exception e)
            {
                request.Fail("Couldn't copy the game's picture: " + e.Message);
            }
        }

        private IEnumerator Streaming()
        {
            try
            {
                while (true)
                {
                    yield return endOfFrame;
                    var client = streamTo;
                    float now = Time.realtimeSinceStartup;
                    if (client == null || client.Closed || now > until)
                    {
                        yield break;
                    }
                    Count(now);
                    // Frames come at the game's pace: a little early still counts, so a
                    // game drawing exactly as fast as asked doesn't skip every other one.
                    if (now < nextAt - interval * 0.25f)
                    {
                        continue;
                    }
                    if (Volatile.Read(ref busy) >= MaxBusy)
                    {
                        skipped++;
                        continue;
                    }
                    nextAt = now - nextAt > interval ? now + interval : nextAt + interval;
                    try
                    {
                        Grab(client, StreamId, streamWidth, streamSelected, Warn);
                    }
                    catch (Exception e)
                    {
                        Warn("Couldn't copy the game's picture: " + e.Message);
                    }
                }
            }
            finally
            {
                streaming = false;
                streamTo = null;
            }
        }

        private void Count(float now)
        {
            drawn++;
            if (now - countFrom >= 1f)
            {
                lastDrawn = drawn;
                lastSkipped = skipped;
                drawn = 0;
                skipped = 0;
                countFrom = now;
            }
        }

        /// <summary>A streamed picture that fails is skipped (said once in the log).</summary>
        private void Warn(string problem)
        {
            if (!warned)
            {
                warned = true;
                Runner.Instance.Log.LogWarning("Live editor: " + problem);
            }
        }

        private void Grab(Client client, long id, int maxWidth, GameObject selected, Action<string> fail)
        {
            int sw = Screen.width;
            int sh = Screen.height;
            int w = Mathf.Clamp(maxWidth, 64, Mathf.Max(64, sw));
            int h = Mathf.Max(1, Mathf.RoundToInt(sh * (w / (float)sw)));
            full = Fit(full, sw, sh);
            small = Fit(small, w, h);
            ScreenCapture.CaptureScreenshotIntoRenderTexture(full);
            if (Flip)
            {
                Graphics.Blit(full, small, new Vector2(1f, -1f), new Vector2(0f, 1f));
            }
            else
            {
                Graphics.Blit(full, small);
            }
            string header = Json.Write(Header(sw, sh, w, h, selected));
            Interlocked.Increment(ref busy);
            try
            {
                ReadBack(client, id, header, w, h, fail);
            }
            catch (Exception)
            {
                Interlocked.Decrement(ref busy);
                throw;
            }
        }

        private void ReadBack(Client client, long id, string header, int w, int h, Action<string> fail)
        {
            if (SystemInfo.supportsAsyncGPUReadback)
            {
                AsyncGPUReadback.Request(small, 0, TextureFormat.RGBA32, result =>
                {
                    if (result.hasError)
                    {
                        Interlocked.Decrement(ref busy);
                        fail("Couldn't read the game's picture.");
                        return;
                    }
                    var data = result.GetData<byte>();
                    byte[] pixels = PixelBuffer(data.Length);
                    data.CopyTo(pixels);
                    ThreadPool.QueueUserWorkItem(_ => Send(client, id, header, pixels, w, h, fail));
                });
                return;
            }
            if (fallback == null || fallback.width != w || fallback.height != h)
            {
                Object.Destroy(fallback);
                fallback = new Texture2D(w, h, TextureFormat.RGBA32, false);
            }
            var previous = RenderTexture.active;
            RenderTexture.active = small;
            fallback.ReadPixels(new Rect(0, 0, w, h), 0, 0, false);
            RenderTexture.active = previous;
            byte[] copy = fallback.GetRawTextureData();
            ThreadPool.QueueUserWorkItem(_ => Send(client, id, header, copy, w, h, fail));
        }

        /// <summary>A buffer for one picture's pixels: reused, so streaming makes no garbage.</summary>
        private byte[] PixelBuffer(int length)
        {
            while (buffers.TryTake(out var buffer))
            {
                if (buffer.Length == length)
                {
                    return buffer;
                }
            }
            return new byte[length];
        }

        private void Send(Client client, long id, string header, byte[] pixels, int w, int h, Action<string> fail)
        {
            try
            {
                var format = Srgb ? GraphicsFormat.R8G8B8A8_SRGB : GraphicsFormat.R8G8B8A8_UNorm;
                byte[] jpeg = ImageConversion.EncodeArrayToJPG(pixels, format, (uint)w, (uint)h, 0, 72);
                client.SendFrame(id, header, jpeg);
            }
            catch (Exception e)
            {
                fail("Couldn't compress the game's picture: " + e.Message);
            }
            finally
            {
                if (buffers.Count < MaxBusy)
                {
                    buffers.Add(pixels);
                }
                Interlocked.Decrement(ref busy);
            }
        }

        private static RenderTexture Fit(RenderTexture texture, int w, int h)
        {
            if (texture != null && texture.width == w && texture.height == h)
            {
                return texture;
            }
            if (texture != null)
            {
                texture.Release();
                Object.Destroy(texture);
            }
            var made = new RenderTexture(w, h, 0, RenderTextureFormat.ARGB32) { name = "Live editor picture" };
            made.Create();
            return made;
        }

        private Dictionary<string, object> Header(int sw, int sh, int w, int h, GameObject selected)
        {
            var header = new Dictionary<string, object>
            {
                ["screen"] = new List<object> { sw, sh },
                ["size"] = new List<object> { w, h },
                ["timeScale"] = Time.timeScale,
                // While streaming: the game's frames in the last second, and how many of
                // them had no picture because too many were under way.
                ["fps"] = lastDrawn,
                ["skipped"] = lastSkipped,
            };
            // The editing copy: the game's camera and the player's view, framed.
            ViewMode.AddFrames(header);
            if (selected != null && selected.activeInHierarchy && Viewport.ScreenRect(selected) is Rect r)
            {
                header["selection"] = new List<object> { r.x, r.y, r.width, r.height };
            }
            return header;
        }
    }

    /// <summary>Where things are on screen: selection boxes, clicking to select, dragging.</summary>
    internal static class Viewport
    {
        private static readonly Vector3[] Corners = new Vector3[4];

        /// <summary>The object's box on screen, in pixels from the top-left corner.</summary>
        public static Rect? ScreenRect(GameObject go)
        {
            Rect? box;
            Camera drawnBy;
            var canvas = go.transform is RectTransform ? go.GetComponentInParent<Canvas>() : null;
            if (canvas != null)
            {
                var cam = CanvasCamera(canvas);
                drawnBy = cam;
                ((RectTransform)go.transform).GetWorldCorners(Corners);
                box = Enclose(Corners.Select(c => (Vector3)RectTransformUtility.WorldToScreenPoint(cam, c)));
            }
            else
            {
                var cam = CameraFor(go.layer);
                drawnBy = cam;
                if (cam == null)
                {
                    return null;
                }
                var bounds = RendererBounds(go);
                box = bounds.HasValue
                    ? Project(cam, bounds.Value)
                    : Enclose(new[] { cam.WorldToScreenPoint(go.transform.position) });
            }
            if (!box.HasValue)
            {
                return null;
            }
            var b = box.Value;
            if (InterfaceView.Draws(drawnBy))
            {
                b = InterfaceView.FromInterface(b);
            }
            return new Rect(b.x, Screen.height - b.yMax, b.width, b.height);
        }

        /// <summary>Something drawn under the pointer, with what decides how it's drawn.</summary>
        private sealed class Hit
        {
            public GameObject Go;
            public bool Ui;
            /// <summary>2: screen-overlay interface (drawn after every camera); 1: drawn by a camera.</summary>
            public int Band;
            public float CameraDepth;
            /// <summary>1 if drawn with the see-through things (after everything solid).</summary>
            public int Transparent;
            public int SortingLayer;
            public int SortingOrder;
            public int RenderQueue;
            /// <summary>How far back it's sorted (the camera's way): smaller is in front.</summary>
            public float Distance;
            /// <summary>Interface: later in its canvas is drawn on top.</summary>
            public float UiDepth;
            /// <summary>Fills the whole screen (backgrounds, fades): only picked when nothing else is there.</summary>
            public bool Cover;
            public Renderer Renderer;
            public Graphic Graphic;
            public Camera Camera;
            /// <summary>The pointer as its camera sees it (in the interface's picture, while that's in the room).</summary>
            public Vector2 Point;
        }

        /// <summary>
        /// Everything drawn at a point of the picture (0–1 from the top-left), the one in
        /// front first, like the game draws it: by camera, solid before see-through, sorting
        /// layer and order, then how far back. Sprites and meshes count only where they
        /// have visible pixels (their see-through parts don't catch the pointer). Each comes
        /// with its box on screen, for the launcher's list of what's there.
        /// </summary>
        public static List<object> Pick(double x, double y)
        {
            var point = new Vector2((float)(x * Screen.width), (float)((1 - y) * Screen.height));
            var hits = new List<Hit>();

            foreach (var graphic in Object.FindObjectsByType<Graphic>(FindObjectsSortMode.None))
            {
                // Invisible pieces (faded out, or flash effects waiting to play) don't count.
                if (!graphic.isActiveAndEnabled || graphic.canvas == null || graphic.canvasRenderer.cull
                    || graphic.color.a < 0.02f || graphic.canvasRenderer.GetAlpha() < 0.02f
                    || graphic.canvasRenderer.GetInheritedAlpha() < 0.02f)
                {
                    continue;
                }
                var root = graphic.canvas.rootCanvas;
                var cam = CanvasCamera(root);
                // The interface shown in the room: the pointer in its picture.
                bool inPicture = InterfaceView.Draws(cam);
                var at = point;
                if (inPicture && !InterfaceView.ToInterface(point, out at))
                {
                    continue;
                }
                if (!RectTransformUtility.RectangleContainsScreenPoint(graphic.rectTransform, at, cam))
                {
                    continue;
                }
                var sorting = SortingCanvas(graphic.canvas);
                var hit = new Hit
                {
                    Go = graphic.gameObject,
                    Ui = true,
                    Band = root.renderMode == RenderMode.ScreenSpaceOverlay || cam == null || inPicture ? 2 : 1,
                    CameraDepth = cam != null ? cam.depth : 0,
                    Transparent = 1,
                    SortingLayer = UnityEngine.SortingLayer.GetLayerValueFromID(sorting.sortingLayerID),
                    SortingOrder = sorting.sortingOrder,
                    RenderQueue = 3000,
                    UiDepth = graphic.depth,
                    Graphic = graphic,
                    Camera = cam,
                    Point = at,
                };
                if (hit.Band == 1 && !inPicture)
                {
                    hit.Distance = root.renderMode == RenderMode.ScreenSpaceCamera
                        ? root.planeDistance
                        : SortDistance(cam, graphic.rectTransform.position);
                }
                hits.Add(hit);
            }

            float wide = Screen.width * 0.95f, tall = Screen.height * 0.95f;
            foreach (var r in Object.FindObjectsByType<Renderer>(FindObjectsSortMode.None))
            {
                if (!r.enabled || !r.isVisible || r is ParticleSystemRenderer || r is TrailRenderer || r is LineRenderer
                    || InterfaceView.IsOwn(r))
                {
                    continue;
                }
                if (r is SpriteRenderer sprite && (sprite.sprite == null || sprite.color.a < 0.02f))
                {
                    continue;
                }
                var cam = CameraFor(r.gameObject.layer);
                // Drawn into the interface's picture (the HUD, while it's in the room): the pointer there.
                bool inPicture = InterfaceView.Draws(cam);
                var at = point;
                if (cam == null || (inPicture && !InterfaceView.ToInterface(point, out at))
                    || !(Project(cam, r.bounds) is Rect box) || !box.Contains(at))
                {
                    continue;
                }
                var material = r.sharedMaterial;
                int queue = material != null ? material.renderQueue : 2000;
                // A sorting group sorts everything in it as one, at the group's place.
                var group = OutermostSortingGroup(r);
                int layerId = group != null ? group.sortingLayerID : r.sortingLayerID;
                Vector3 sortPoint = group != null
                    ? group.transform.position
                    : r is SpriteRenderer s && s.spriteSortPoint == SpriteSortPoint.Pivot ? r.transform.position : r.bounds.center;
                hits.Add(new Hit
                {
                    Go = r.gameObject,
                    Ui = inPicture,
                    Band = inPicture ? 2 : 1,
                    Point = at,
                    CameraDepth = cam.depth,
                    Transparent = queue > 2500 ? 1 : 0,
                    SortingLayer = UnityEngine.SortingLayer.GetLayerValueFromID(layerId),
                    SortingOrder = group != null ? group.sortingOrder : r.sortingOrder,
                    RenderQueue = queue,
                    Distance = SortDistance(cam, sortPoint),
                    UiDepth = group != null ? r.sortingOrder : 0,
                    Cover = box.width >= wide && box.height >= tall,
                    Renderer = r,
                    Camera = cam,
                });
            }

            var ordered = hits
                .OrderBy(h => h.Cover)
                .ThenByDescending(h => h.Band)
                .ThenByDescending(h => h.CameraDepth)
                .ThenByDescending(h => h.Transparent)
                .ThenByDescending(h => h.SortingLayer)
                .ThenByDescending(h => h.SortingOrder)
                .ThenByDescending(h => h.RenderQueue)
                .ThenBy(h => h.Distance)
                .ThenByDescending(h => h.UiDepth);

            // Only where it really has pixels (a few dozen checks at most). Faint layers in
            // front (fog, haze, soft shadows) come after what's clearly visible, and things
            // filling the whole screen last: clicking picks what the eye sees there.
            var seen = new HashSet<GameObject>();
            var solid = new List<Hit>();
            var faint = new List<Hit>();
            var covers = new List<Hit>();
            int tested = 0;
            foreach (var h in ordered)
            {
                if (solid.Count + faint.Count + covers.Count >= 60 || !seen.Add(h.Go))
                {
                    continue;
                }
                float alpha = 1f;
                if (h.Graphic != null && tested++ < 80)
                {
                    alpha = PixelTest.UiAlpha(h.Graphic, h.Camera, h.Point);
                    if (alpha < PixelTest.Visible)
                    {
                        seen.Remove(h.Go);
                        continue;
                    }
                }
                else if (h.Renderer != null && tested++ < 80)
                {
                    alpha = PixelTest.Alpha(h.Renderer, h.Camera, h.Point);
                    if (alpha < PixelTest.Visible)
                    {
                        seen.Remove(h.Go);
                        continue;
                    }
                    if (PixelTest.Additive(h.Renderer))
                    {
                        alpha = Mathf.Min(alpha, PixelTest.Faint * 0.5f);
                    }
                }
                (h.Cover ? covers : alpha < PixelTest.Faint ? faint : solid).Add(h);
            }
            var found = new List<object>();
            foreach (var h in solid.Concat(faint).Concat(covers).Take(25))
            {
                var entry = new Dictionary<string, object>
                {
                    ["id"] = Hierarchy.Id(h.Go),
                    ["name"] = h.Go.name,
                    ["path"] = Hierarchy.PathOf(h.Go),
                    ["scene"] = Hierarchy.SceneOf(h.Go),
                    ["icon"] = Hierarchy.Icon(h.Go),
                    ["type"] = GodotNodes.TypeOf(h.Go),
                    ["ui"] = h.Ui,
                };
                if (ScreenRect(h.Go) is Rect r)
                {
                    entry["box"] = new List<object> { r.x, r.y, r.width, r.height };
                }
                found.Add(entry);
            }
            return found;
        }

        /// <summary>The canvas whose sorting a graphic's canvas uses (itself if it overrides it, else its root's).</summary>
        private static Canvas SortingCanvas(Canvas canvas)
        {
            for (var c = canvas; c != null;)
            {
                if (c.isRootCanvas || c.overrideSorting)
                {
                    return c;
                }
                var parent = c.transform.parent;
                c = parent != null ? parent.GetComponentInParent<Canvas>() : null;
            }
            return canvas.rootCanvas;
        }

        private static SortingGroup OutermostSortingGroup(Renderer r)
        {
            SortingGroup outermost = null;
            for (var t = r.transform; t != null; t = t.parent)
            {
                if (t.TryGetComponent<SortingGroup>(out var g) && g.enabled)
                {
                    outermost = g;
                }
            }
            return outermost;
        }

        /// <summary>
        /// How far back the camera sorts a point when it draws see-through things (larger
        /// is drawn first, so behind): straight-line distance for a perspective camera,
        /// depth along the view for an orthographic one, or the game's own axis.
        /// </summary>
        private static float SortDistance(Camera cam, Vector3 p)
        {
            var mode = cam.transparencySortMode;
            var axis = cam.transparencySortAxis;
            if (mode == TransparencySortMode.Default)
            {
                mode = GraphicsSettings.transparencySortMode;
                axis = GraphicsSettings.transparencySortAxis;
            }
            if (mode == TransparencySortMode.Default)
            {
                mode = cam.orthographic ? TransparencySortMode.Orthographic : TransparencySortMode.Perspective;
            }
            var from = cam.transform.position;
            switch (mode)
            {
                case TransparencySortMode.Perspective:
                    return (p - from).magnitude;
                case TransparencySortMode.Orthographic:
                    return Vector3.Dot(p - from, cam.transform.forward);
                default:
                    return Vector3.Dot(p, axis);
            }
        }

        /// <summary>Moves an object by a distance on screen (pixels; down is positive).</summary>
        public static Dictionary<string, object> Move(GameObject go, float dx, float dy)
        {
            var delta = new Vector2(dx, -dy);
            var canvas = go.transform is RectTransform ? go.GetComponentInParent<Canvas>() : null;
            if (canvas != null)
            {
                var rt = (RectTransform)go.transform;
                var before = Inspector.Encode(rt.anchoredPosition, "vector2");
                var cam = CanvasCamera(canvas);
                if (InterfaceView.Draws(cam))
                {
                    delta /= InterfaceView.Scale;
                }
                Vector2 screen = RectTransformUtility.WorldToScreenPoint(cam, rt.position);
                var plane = rt.parent as RectTransform;
                if (RectTransformUtility.ScreenPointToWorldPointInRectangle(plane != null ? plane : rt, screen + delta, cam, out var world))
                {
                    rt.position = world;
                }
                return Moved("UnityEngine.RectTransform", "anchoredPosition", "vector2", before, Inspector.Encode(rt.anchoredPosition, "vector2"));
            }
            var camera = CameraFor(go.layer) ?? throw new Problem("No camera shows this object.");
            if (InterfaceView.Draws(camera))
            {
                delta /= InterfaceView.Scale;
            }
            var t = go.transform;
            var was = Inspector.Encode(t.localPosition, "vector3");
            var p = camera.WorldToScreenPoint(t.position);
            p.x += delta.x;
            p.y += delta.y;
            t.position = camera.ScreenToWorldPoint(p);
            return Moved(Inspector.TypeName(t.GetType()), "localPosition", "vector3", was, Inspector.Encode(t.localPosition, "vector3"));
        }

        private static Dictionary<string, object> Moved(string type, string member, string kind, object before, object value) =>
            new Dictionary<string, object>
            {
                ["type"] = type,
                ["member"] = member,
                ["kind"] = kind,
                ["before"] = before,
                ["value"] = value,
            };

        /// <summary>The camera that draws a layer: the main one if it does, else the topmost.</summary>
        public static Camera CameraFor(int layer)
        {
            var main = Camera.main;
            Camera best = null;
            foreach (var cam in Camera.allCameras)
            {
                if ((cam.cullingMask & (1 << layer)) == 0 || InterfaceView.IsOwn(cam))
                {
                    continue;
                }
                if (cam == main)
                {
                    return cam;
                }
                if (best == null || cam.depth > best.depth)
                {
                    best = cam;
                }
            }
            return best != null ? best : main;
        }

        private static Camera CanvasCamera(Canvas canvas)
        {
            var root = canvas.rootCanvas;
            if (root.renderMode == RenderMode.ScreenSpaceOverlay)
            {
                return null;
            }
            return root.worldCamera != null ? root.worldCamera : Camera.main;
        }

        private static Bounds? RendererBounds(GameObject go)
        {
            var renderers = go.GetComponents<Renderer>().Where(r => r.enabled).ToList();
            if (renderers.Count == 0)
            {
                renderers = go.GetComponentsInChildren<Renderer>(false).Where(r => r.enabled).Take(500).ToList();
            }
            if (renderers.Count == 0)
            {
                return null;
            }
            var bounds = renderers[0].bounds;
            foreach (var r in renderers.Skip(1))
            {
                bounds.Encapsulate(r.bounds);
            }
            return bounds;
        }

        /// <summary>A world box's outline on screen (pixels from the bottom-left).</summary>
        private static Rect? Project(Camera cam, Bounds b)
        {
            var min = b.min;
            var max = b.max;
            var points = new[]
            {
                new Vector3(min.x, min.y, min.z), new Vector3(max.x, min.y, min.z),
                new Vector3(min.x, max.y, min.z), new Vector3(max.x, max.y, min.z),
                new Vector3(min.x, min.y, max.z), new Vector3(max.x, min.y, max.z),
                new Vector3(min.x, max.y, max.z), new Vector3(max.x, max.y, max.z),
            };
            return Enclose(points.Select(cam.WorldToScreenPoint).Where(p => p.z >= 0));
        }

        internal static Rect? Enclose(IEnumerable<Vector3> points)
        {
            bool any = false;
            float minX = float.MaxValue, minY = float.MaxValue, maxX = float.MinValue, maxY = float.MinValue;
            foreach (var p in points)
            {
                any = true;
                minX = Mathf.Min(minX, p.x);
                minY = Mathf.Min(minY, p.y);
                maxX = Mathf.Max(maxX, p.x);
                maxY = Mathf.Max(maxY, p.y);
            }
            return any ? new Rect(minX, minY, maxX - minX, maxY - minY) : (Rect?)null;
        }
    }

    /// <summary>
    /// Whether a sprite or mesh has a visible pixel at a point of the screen: the point is
    /// found on its triangles, and its texture is read there (on the GPU, so the game's
    /// textures don't have to be readable). Anything it can't check counts as there.
    /// </summary>
    internal static class PixelTest
    {
        /// <summary>Below this, a pixel doesn't count as drawn at all.</summary>
        public const float Visible = 0.05f;

        /// <summary>Below this, it's a faint layer (fog, haze, a soft shadow) over what's behind.</summary>
        public const float Faint = 0.4f;

        private static RenderTexture probe;
        private static Texture2D readBack;

        /// <summary>
        /// How opaque it is at a point of the screen (0 where it has no pixel there, 1 if
        /// it can't be checked).
        /// </summary>
        public static float Alpha(Renderer r, Camera cam, Vector2 point)
        {
            try
            {
                switch (r)
                {
                    case SpriteRenderer sprite:
                        return SpriteAlpha(sprite, cam, point);
                    case TilemapRenderer tiles:
                        return TilesAlpha(tiles, cam, point);
                    case MeshRenderer mesh:
                        return MeshAlpha(mesh, cam, point);
                    default:
                        return 1f;
                }
            }
            catch (Exception)
            {
                return 1f;
            }
        }

        /// <summary>
        /// How opaque a piece of interface is at a point of the screen: its color, its fade,
        /// and for pictures the pixel of the picture there (a button's flash waits as a
        /// blank, see-through frame).
        /// </summary>
        public static float UiAlpha(Graphic graphic, Camera cam, Vector2 point)
        {
            float alpha = graphic.color.a * graphic.canvasRenderer.GetInheritedAlpha();
            try
            {
                var rt = graphic.rectTransform;
                if (alpha < Visible || !RectTransformUtility.ScreenPointToLocalPointInRectangle(rt, point, cam, out var local))
                {
                    return alpha;
                }
                var rect = rt.rect;
                if (rect.width <= 0 || rect.height <= 0)
                {
                    return alpha;
                }
                var at = new Vector2((local.x - rect.xMin) / rect.width, (local.y - rect.yMin) / rect.height);
                switch (graphic)
                {
                    case Image image when image.overrideSprite != null
                        && (image.type == Image.Type.Simple || image.type == Image.Type.Filled):
                    {
                        var sprite = image.overrideSprite;
                        if (image.preserveAspect && image.type == Image.Type.Simple)
                        {
                            // Drawn at its own shape inside the rectangle, centred on its pivot.
                            float spriteAspect = sprite.rect.width / Mathf.Max(1f, sprite.rect.height);
                            float rectAspect = rect.width / rect.height;
                            var pivot = rt.pivot;
                            if (spriteAspect > rectAspect)
                            {
                                float h = rectAspect / spriteAspect;
                                at.y = (at.y - pivot.y * (1 - h)) / h;
                            }
                            else
                            {
                                float w = spriteAspect / rectAspect;
                                at.x = (at.x - pivot.x * (1 - w)) / w;
                            }
                            if (at.x < 0 || at.x > 1 || at.y < 0 || at.y > 1)
                            {
                                return 0f;
                            }
                        }
                        var outer = UnityEngine.Sprites.DataUtility.GetOuterUV(sprite);
                        var uv = new Vector2(Mathf.Lerp(outer.x, outer.z, at.x), Mathf.Lerp(outer.y, outer.w, at.y));
                        return alpha * AlphaAt(sprite.texture, uv);
                    }
                    case RawImage raw when raw.texture != null:
                    {
                        var r = raw.uvRect;
                        return alpha * AlphaAt(raw.texture, new Vector2(r.x + at.x * r.width, r.y + at.y * r.height));
                    }
                    default:
                        return alpha;
                }
            }
            catch (Exception)
            {
                return alpha;
            }
        }

        /// <summary>Whether it's drawn by adding light (glows, light shafts): it never hides what's behind.</summary>
        public static bool Additive(Renderer r)
        {
            var material = r.sharedMaterial;
            if (material == null)
            {
                return false;
            }
            string shader = material.shader != null ? material.shader.name : "";
            if (shader.IndexOf("Additive", StringComparison.OrdinalIgnoreCase) >= 0
                || shader.IndexOf("/Add", StringComparison.OrdinalIgnoreCase) >= 0)
            {
                return true;
            }
            // Blend One One / SrcAlpha One.
            return material.HasProperty("_DstBlend") && Mathf.RoundToInt(material.GetFloat("_DstBlend")) == (int)BlendMode.One;
        }

        private static float SpriteAlpha(SpriteRenderer r, Camera cam, Vector2 point)
        {
            var sprite = r.sprite;
            if (r.drawMode != SpriteDrawMode.Simple)
            {
                return r.color.a;
            }
            var vertices = sprite.vertices;
            var triangles = sprite.triangles;
            var uv = sprite.uv;
            var flip = new Vector2(r.flipX ? -1 : 1, r.flipY ? -1 : 1);
            var screen = new Vector3[vertices.Length];
            for (int i = 0; i < vertices.Length; i++)
            {
                screen[i] = cam.WorldToScreenPoint(r.transform.TransformPoint(Vector2.Scale(vertices[i], flip)));
            }
            float best = 0f;
            for (int t = 0; t + 2 < triangles.Length; t += 3)
            {
                int a = triangles[t], b = triangles[t + 1], c = triangles[t + 2];
                if (Barycentric(point, screen[a], screen[b], screen[c]) is Vector3 w)
                {
                    var at = uv[a] * w.x + uv[b] * w.y + uv[c] * w.z;
                    best = Mathf.Max(best, AlphaAt(sprite.texture, at) * r.color.a);
                    if (best >= Faint)
                    {
                        break;
                    }
                }
            }
            return best;
        }

        private static float MeshAlpha(MeshRenderer r, Camera cam, Vector2 point)
        {
            var filter = r.GetComponent<MeshFilter>();
            var mesh = filter != null ? filter.sharedMesh : null;
            if (mesh == null || !mesh.isReadable || mesh.vertexCount > 8192)
            {
                return 1f;
            }
            var vertices = mesh.vertices;
            var triangles = mesh.triangles;
            var uv = mesh.uv;
            var colors = mesh.colors;
            var material = r.sharedMaterial;
            Texture texture = null;
            if (material != null && material.HasProperty("_MainTex"))
            {
                texture = material.GetTexture("_MainTex");
            }
            var screen = new Vector3[vertices.Length];
            for (int i = 0; i < vertices.Length; i++)
            {
                screen[i] = cam.WorldToScreenPoint(r.transform.TransformPoint(vertices[i]));
            }
            float best = 0f;
            for (int t = 0; t + 2 < triangles.Length; t += 3)
            {
                int a = triangles[t], b = triangles[t + 1], c = triangles[t + 2];
                if (!(Barycentric(point, screen[a], screen[b], screen[c]) is Vector3 w))
                {
                    continue;
                }
                float alpha = colors.Length == vertices.Length ? colors[a].a * w.x + colors[b].a * w.y + colors[c].a * w.z : 1f;
                if (texture != null && uv.Length == vertices.Length)
                {
                    alpha *= AlphaAt(texture, uv[a] * w.x + uv[b] * w.y + uv[c] * w.z);
                }
                best = Mathf.Max(best, alpha);
                if (best >= Faint)
                {
                    break;
                }
            }
            // 0: no triangle here.
            return best;
        }

        private static float TilesAlpha(TilemapRenderer r, Camera cam, Vector2 point)
        {
            var map = r.GetComponent<Tilemap>();
            if (map == null)
            {
                return 1f;
            }
            // Where the pointer's ray meets the tilemap's plane.
            var ray = cam.ScreenPointToRay(point);
            var plane = new Plane(map.transform.forward, map.transform.position);
            if (!plane.Raycast(ray, out float along))
            {
                return 1f;
            }
            var cell = map.WorldToCell(ray.GetPoint(along));
            return map.HasTile(cell) ? map.GetColor(cell).a * map.color.a : 0f;
        }

        /// <summary>Where a point is in a triangle on screen (weights of its corners), or null if outside.</summary>
        private static Vector3? Barycentric(Vector2 p, Vector3 a, Vector3 b, Vector3 c)
        {
            if (a.z < 0 || b.z < 0 || c.z < 0)
            {
                return null;
            }
            float d = (b.y - c.y) * (a.x - c.x) + (c.x - b.x) * (a.y - c.y);
            if (Mathf.Abs(d) < 1e-6f)
            {
                return null;
            }
            float wa = ((b.y - c.y) * (p.x - c.x) + (c.x - b.x) * (p.y - c.y)) / d;
            float wb = ((c.y - a.y) * (p.x - c.x) + (a.x - c.x) * (p.y - c.y)) / d;
            float wc = 1 - wa - wb;
            const float edge = -1e-4f;
            return wa >= edge && wb >= edge && wc >= edge ? new Vector3(wa, wb, wc) : (Vector3?)null;
        }

        /// <summary>A texture's opacity at a point (0–1 coordinates from the bottom-left).</summary>
        private static float AlphaAt(Texture texture, Vector2 uv)
        {
            if (texture == null)
            {
                return 1f;
            }
            if (probe == null)
            {
                probe = new RenderTexture(1, 1, 0, RenderTextureFormat.ARGB32) { name = "Live editor pixel test" };
                probe.Create();
                readBack = new Texture2D(1, 1, TextureFormat.RGBA32, false);
            }
            // Every pixel of the 1×1 target samples the texture at uv.
            Graphics.Blit(texture, probe, Vector2.zero, uv);
            var previous = RenderTexture.active;
            RenderTexture.active = probe;
            readBack.ReadPixels(new Rect(0, 0, 1, 1), 0, 0, false);
            RenderTexture.active = previous;
            return readBack.GetPixel(0, 0).a;
        }
    }
}
