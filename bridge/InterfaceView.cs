using System.Collections.Generic;
using System.Linq;
using UnityEngine;
using Object = UnityEngine.Object;

namespace TotosModLoader.LiveEditor
{
    /// <summary>
    /// The editing copy's interface, like Godot's editor shows a CanvasLayer: not stuck to the
    /// view. While the launcher has moved the camera, everything the game draws over its
    /// world (screen canvases, and what its HUD camera draws) is drawn into a picture of the
    /// screen, shown in the room inside the game camera's frame: panning and zooming move
    /// it with everything else. Back on the game's camera, it's all put back as it was.
    /// </summary>
    internal static class InterfaceView
    {
        private static GameObject root;
        private static RenderTexture picture;
        private static Camera clearCamera;
        private static Camera canvasCamera;
        private static MeshRenderer quad;
        private static readonly Dictionary<Camera, RenderTexture> Cameras = new Dictionary<Camera, RenderTexture>();
        private static readonly Dictionary<Canvas, (RenderMode Mode, Camera Camera, float Plane)> Canvases =
            new Dictionary<Canvas, (RenderMode, Camera, float)>();
        private static float nextScan;

        // The frame it's shown in: where in the room, and where on screen (pixels from the bottom-left).
        private static Vector3 frameCenter;
        private static Vector2 frameSize;
        private static Rect? frameOnScreen;

        /// <summary>Whether the interface is shown in the room (rather than over the screen).</summary>
        public static bool Framed => quad != null && quad.enabled;

        /// <summary>Called every frame in the editing copy.</summary>
        public static void Tick(bool viewMoved, Camera main, Vector3? gameCamera, float gameOrthoSize)
        {
            if (!viewMoved || main == null || !(gameCamera is Vector3 at))
            {
                if (Framed || Cameras.Count > 0 || Canvases.Count > 0)
                {
                    Restore();
                }
                return;
            }
            Setup(main);
            // The game camera's view of the room's plane (z = 0): the frame.
            float halfHeight = main.orthographic
                ? gameOrthoSize
                : Mathf.Abs(at.z) * Mathf.Tan(main.fieldOfView * 0.5f * Mathf.Deg2Rad);
            frameSize = new Vector2(halfHeight * 2f * main.aspect, halfHeight * 2f);
            frameCenter = new Vector3(at.x, at.y, 0f);
            var t = quad.transform;
            t.position = frameCenter;
            t.rotation = Quaternion.identity;
            t.localScale = new Vector3(frameSize.x, frameSize.y, 1f);
            quad.enabled = true;
            var corners = new[]
            {
                frameCenter + new Vector3(-frameSize.x / 2f, -frameSize.y / 2f),
                frameCenter + new Vector3(frameSize.x / 2f, frameSize.y / 2f),
            };
            frameOnScreen = Viewport.Enclose(corners.Select(main.WorldToScreenPoint).Where(c => c.z >= 0));
            if (Time.unscaledTime >= nextScan)
            {
                nextScan = Time.unscaledTime + 0.5f;
                Gather(main);
            }
        }

        private static void Setup(Camera main)
        {
            if (root == null)
            {
                root = new GameObject("Interface view");
                root.transform.SetParent(Runner.Instance.transform, false);
                clearCamera = root.AddComponent<Camera>();
                clearCamera.clearFlags = CameraClearFlags.SolidColor;
                clearCamera.backgroundColor = new Color(0, 0, 0, 0);
                clearCamera.cullingMask = 0;
                clearCamera.depth = -1000;
                // The screen canvases, far from everything (it sees nothing else).
                var canvasHolder = new GameObject("Interface canvases camera");
                canvasHolder.transform.SetParent(root.transform, false);
                canvasHolder.transform.position = new Vector3(0f, -100000f, 0f);
                canvasCamera = canvasHolder.AddComponent<Camera>();
                canvasCamera.clearFlags = CameraClearFlags.Depth;
                canvasCamera.orthographic = true;
                canvasCamera.nearClipPlane = 0.1f;
                canvasCamera.farClipPlane = 10f;
                canvasCamera.depth = 1000;
                var quadObject = GameObject.CreatePrimitive(PrimitiveType.Quad);
                quadObject.name = "Interface in the room";
                Object.Destroy(quadObject.GetComponent<Collider>());
                quadObject.transform.SetParent(root.transform, false);
                quad = quadObject.GetComponent<MeshRenderer>();
                quad.sharedMaterial = new Material(Shader.Find("Sprites/Default"));
                // Over the room, as a CanvasLayer is over the world.
                var layers = SortingLayer.layers;
                quad.sortingLayerID = layers.Length > 0 ? layers.OrderBy(l => l.value).Last().id : 0;
                quad.sortingOrder = short.MaxValue;
            }
            if (picture == null || picture.width != Screen.width || picture.height != Screen.height)
            {
                if (picture != null)
                {
                    picture.Release();
                    Object.Destroy(picture);
                }
                picture = new RenderTexture(Screen.width, Screen.height, 24, RenderTextureFormat.ARGB32) { name = "Live editor interface" };
                picture.Create();
                clearCamera.targetTexture = picture;
                canvasCamera.targetTexture = picture;
                quad.sharedMaterial.mainTexture = picture;
                foreach (var cam in Cameras.Keys.Where(c => c != null))
                {
                    cam.targetTexture = picture;
                }
            }
            // A layer the room's camera draws.
            int layer = Enumerable.Range(0, 32).FirstOrDefault(l => (main.cullingMask & (1 << l)) != 0);
            quad.gameObject.layer = layer;
            clearCamera.enabled = true;
            canvasCamera.enabled = true;
        }

        /// <summary>The interface's cameras (drawing over the room's) and screen canvases go into the picture.</summary>
        private static void Gather(Camera main)
        {
            foreach (var cam in Camera.allCameras)
            {
                if (IsOwn(cam) || cam == main || Cameras.ContainsKey(cam) || cam.targetTexture != null || cam.depth <= main.depth)
                {
                    continue;
                }
                Cameras[cam] = cam.targetTexture;
                cam.targetTexture = picture;
            }
            int layers = 0;
            foreach (var canvas in Object.FindObjectsByType<Canvas>(FindObjectsSortMode.None))
            {
                if (canvas == null || !canvas.isRootCanvas || canvas.transform.IsChildOf(Runner.Instance.transform))
                {
                    continue;
                }
                bool onScreen = canvas.renderMode == RenderMode.ScreenSpaceOverlay
                    || (canvas.renderMode == RenderMode.ScreenSpaceCamera && (canvas.worldCamera == null || canvas.worldCamera == main));
                if (Canvases.ContainsKey(canvas))
                {
                    layers |= 1 << canvas.gameObject.layer;
                    continue;
                }
                if (!onScreen)
                {
                    continue;
                }
                Canvases[canvas] = (canvas.renderMode, canvas.worldCamera, canvas.planeDistance);
                canvas.renderMode = RenderMode.ScreenSpaceCamera;
                canvas.worldCamera = canvasCamera;
                canvas.planeDistance = 1f;
                layers |= 1 << canvas.gameObject.layer;
            }
            canvasCamera.cullingMask = layers;
        }

        private static void Restore()
        {
            foreach (var pair in Cameras)
            {
                if (pair.Key != null)
                {
                    pair.Key.targetTexture = pair.Value;
                }
            }
            Cameras.Clear();
            foreach (var pair in Canvases)
            {
                if (pair.Key != null)
                {
                    pair.Key.renderMode = pair.Value.Mode;
                    pair.Key.worldCamera = pair.Value.Camera;
                    pair.Key.planeDistance = pair.Value.Plane;
                }
            }
            Canvases.Clear();
            if (quad != null)
            {
                quad.enabled = false;
            }
            if (clearCamera != null)
            {
                clearCamera.enabled = false;
                canvasCamera.enabled = false;
            }
            frameOnScreen = null;
        }

        /// <summary>One of the live editor's own cameras or renderers (not the game's).</summary>
        public static bool IsOwn(Component c) => root != null && c != null && c.transform.IsChildOf(root.transform);

        /// <summary>Whether a camera draws into the interface's picture (while it's in the room).</summary>
        public static bool Draws(Camera cam) => Framed && cam != null && cam.targetTexture == picture;

        /// <summary>
        /// A point of the screen (pixels from the bottom-left) as a point of the interface's
        /// picture; false if it's outside the frame.
        /// </summary>
        public static bool ToInterface(Vector2 screen, out Vector2 point)
        {
            point = screen;
            if (!(frameOnScreen is Rect f) || f.width <= 0 || f.height <= 0 || !f.Contains(screen))
            {
                return false;
            }
            point = new Vector2((screen.x - f.x) / f.width * Screen.width, (screen.y - f.y) / f.height * Screen.height);
            return true;
        }

        /// <summary>A box in the interface's picture as where it is on screen (pixels from the bottom-left).</summary>
        public static Rect FromInterface(Rect box)
        {
            if (!(frameOnScreen is Rect f))
            {
                return box;
            }
            float sx = f.width / Screen.width, sy = f.height / Screen.height;
            return new Rect(f.x + box.x * sx, f.y + box.y * sy, box.width * sx, box.height * sy);
        }

        /// <summary>Screen pixels per pixel of the interface's picture (for dragging in it).</summary>
        public static float Scale => frameOnScreen is Rect f && f.width > 0 ? f.width / Screen.width : 1f;
    }
}
