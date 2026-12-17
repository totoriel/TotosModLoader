using System;
using System.Collections;
using System.Collections.Generic;
using System.Linq;
using System.Threading;
using UnityEngine;
using UnityEngine.Experimental.Rendering;
using UnityEngine.Rendering;
using UnityEngine.UI;
using Object = UnityEngine.Object;

namespace TotosModLoader.LiveEditor
{
    /// <summary>
    /// Pictures of the game for the launcher's viewport. The screen is copied on the GPU,
    /// shrunk, read back without waiting, and compressed on another thread.
    /// </summary>
    internal sealed class FrameGrabber
    {
        /// <summary>Whether the copied screen comes out upside down (it does on Direct3D).</summary>
        public static bool Flip = SystemInfo.graphicsUVStartsAtTop;

        /// <summary>Whether the pixels read back are sRGB-encoded (for the JPEG's colors).</summary>
        public static bool Srgb;

        private readonly WaitForEndOfFrame endOfFrame = new WaitForEndOfFrame();
        private RenderTexture full;
        private RenderTexture small;
        private Texture2D fallback;

        public void Capture(Request request)
        {
            int width = Json.Int(request.Args, "width", 960);
            GameObject selected = null;
            if (Json.Has(request.Args, "select"))
            {
                try
                {
                    selected = Hierarchy.Go(Json.Long(request.Args, "select"));
                }
                catch (Problem)
                {
                    // Gone: just no selection box.
                }
            }
            Runner.Instance.StartCoroutine(AtEndOfFrame(request, width, selected));
        }

        private IEnumerator AtEndOfFrame(Request request, int maxWidth, GameObject selected)
        {
            // The screen is only complete once the frame has been drawn.
            yield return endOfFrame;
            try
            {
                Grab(request, maxWidth, selected);
            }
            catch (Exception e)
            {
                request.Fail("Couldn't copy the game's picture: " + e.Message);
            }
        }

        private void Grab(Request request, int maxWidth, GameObject selected)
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
            if (SystemInfo.supportsAsyncGPUReadback)
            {
                AsyncGPUReadback.Request(small, 0, TextureFormat.RGBA32, result =>
                {
                    if (result.hasError)
                    {
                        request.Fail("Couldn't read the game's picture.");
                        return;
                    }
                    byte[] pixels = result.GetData<byte>().ToArray();
                    ThreadPool.QueueUserWorkItem(_ => Send(request, header, pixels, w, h));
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
            byte[] data = fallback.GetRawTextureData();
            ThreadPool.QueueUserWorkItem(_ => Send(request, header, data, w, h));
        }

        private static void Send(Request request, string header, byte[] pixels, int w, int h)
        {
            try
            {
                var format = Srgb ? GraphicsFormat.R8G8B8A8_SRGB : GraphicsFormat.R8G8B8A8_UNorm;
                byte[] jpeg = ImageConversion.EncodeArrayToJPG(pixels, format, (uint)w, (uint)h, 0, 72);
                request.Client.SendFrame(request.Id, header, jpeg);
            }
            catch (Exception e)
            {
                request.Fail("Couldn't compress the game's picture: " + e.Message);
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

        private static Dictionary<string, object> Header(int sw, int sh, int w, int h, GameObject selected)
        {
            var header = new Dictionary<string, object>
            {
                ["screen"] = new List<object> { sw, sh },
                ["size"] = new List<object> { w, h },
                ["timeScale"] = Time.timeScale,
            };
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
            var canvas = go.transform is RectTransform ? go.GetComponentInParent<Canvas>() : null;
            if (canvas != null)
            {
                var cam = CanvasCamera(canvas);
                ((RectTransform)go.transform).GetWorldCorners(Corners);
                box = Enclose(Corners.Select(c => (Vector3)RectTransformUtility.WorldToScreenPoint(cam, c)));
            }
            else
            {
                var cam = CameraFor(go.layer);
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
            return new Rect(b.x, Screen.height - b.yMax, b.width, b.height);
        }

        /// <summary>Everything under a point of the picture (0–1 from the top-left), topmost first.</summary>
        public static List<object> Pick(double x, double y)
        {
            var point = new Vector2((float)(x * Screen.width), (float)((1 - y) * Screen.height));
            var hits = new List<(GameObject Go, float Group, float Order, float Depth)>();

            // Interface first: canvases draw over the world.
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
                if (!RectTransformUtility.RectangleContainsScreenPoint(graphic.rectTransform, point, CanvasCamera(root)))
                {
                    continue;
                }
                float group = root.renderMode == RenderMode.ScreenSpaceOverlay ? 3 : 2;
                hits.Add((graphic.gameObject, group, root.sortingOrder, graphic.depth));
            }

            // Then sprites and meshes, by camera, sorting layer and order.
            float big = Screen.width * 0.95f;
            foreach (var r in Object.FindObjectsByType<Renderer>(FindObjectsSortMode.None))
            {
                if (!r.enabled || !r.isVisible || r is ParticleSystemRenderer || r is TrailRenderer || r is LineRenderer)
                {
                    continue;
                }
                if (r is SpriteRenderer sprite && (sprite.sprite == null || sprite.color.a < 0.02f))
                {
                    continue;
                }
                var cam = CameraFor(r.gameObject.layer);
                if (cam == null || !(Project(cam, r.bounds) is Rect box) || !box.Contains(point))
                {
                    continue;
                }
                // Backgrounds and screen fades cover everything; they'd always win.
                if (box.width >= big && box.height >= Screen.height * 0.95f)
                {
                    continue;
                }
                float order = cam.depth * 100000f + SortingLayer.GetLayerValueFromID(r.sortingLayerID) * 1000f + r.sortingOrder;
                hits.Add((r.gameObject, 1, order, -Vector3.Distance(cam.transform.position, r.bounds.center)));
            }

            return hits
                .OrderByDescending(h => h.Group)
                .ThenByDescending(h => h.Order)
                .ThenByDescending(h => h.Depth)
                .Select(h => h.Go)
                .Distinct()
                .Take(15)
                .Select(go => (object)new Dictionary<string, object>
                {
                    ["id"] = Hierarchy.Id(go),
                    ["name"] = go.name,
                    ["path"] = Hierarchy.PathOf(go),
                })
                .ToList();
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
                Vector2 screen = RectTransformUtility.WorldToScreenPoint(cam, rt.position);
                var plane = rt.parent as RectTransform;
                if (RectTransformUtility.ScreenPointToWorldPointInRectangle(plane != null ? plane : rt, screen + delta, cam, out var world))
                {
                    rt.position = world;
                }
                return Moved("UnityEngine.RectTransform", "anchoredPosition", "vector2", before, Inspector.Encode(rt.anchoredPosition, "vector2"));
            }
            var camera = CameraFor(go.layer) ?? throw new Problem("No camera shows this object.");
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
                if ((cam.cullingMask & (1 << layer)) == 0)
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

        private static Rect? Enclose(IEnumerable<Vector3> points)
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
}
