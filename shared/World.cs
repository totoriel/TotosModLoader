using System;
using System.Collections.Generic;
using System.Linq;
using System.Text;
using UnityEngine;
using UnityEngine.SceneManagement;
using UnityEngine.UI;
using Object = UnityEngine.Object;

namespace TotosModLoader.Scripting
{
    /// <summary>
    /// The game's objects for scripts: found by path the way the live editor names them
    /// ("Hud Canvas/Health"; "#n" picks the n-th child with one name; "\" escapes "/",
    /// "#" and "\"), their components, loaded assets, and new interface elements.
    /// </summary>
    internal static class World
    {
        public const string DontDestroyOnLoad = "DontDestroyOnLoad";

        /// <summary>The runtime's own object: its scene is the one kept between scenes.</summary>
        public static GameObject Anchor;

        /// <summary>A key by name: "F5", "Space", "A", "1", "LeftShift", "enter", "esc"…</summary>
        public static KeyCode Key(string name)
        {
            name = name.Trim();
            if (name.Length == 1 && char.IsDigit(name[0]))
            {
                name = "Alpha" + name;
            }
            switch (name.ToLowerInvariant())
            {
                case "enter":
                    return KeyCode.Return;
                case "esc":
                    return KeyCode.Escape;
                case "ctrl":
                    return KeyCode.LeftControl;
                case "shift":
                    return KeyCode.LeftShift;
                case "alt":
                    return KeyCode.LeftAlt;
            }
            if (!char.IsDigit(name.FirstOrDefault()) && Enum.TryParse(name, true, out KeyCode code))
            {
                return code;
            }
            throw new ScriptProblem("There's no key called “" + name + "”. Use names like \"F5\", \"Space\", \"A\" or \"1\".");
        }

        /// <summary>The object at <paramref name="path"/> in <paramref name="scene"/> (any scene if null), or null.</summary>
        public static GameObject Find(string scene, string path)
        {
            var parts = Split(path ?? "");
            if (parts.Count == 0)
            {
                return null;
            }
            foreach (var roots in Roots(scene))
            {
                var found = Walk(roots, parts);
                if (found != null)
                {
                    return found;
                }
            }
            return null;
        }

        private static IEnumerable<GameObject[]> Roots(string scene)
        {
            for (int i = 0; i < SceneManager.sceneCount; i++)
            {
                var s = SceneManager.GetSceneAt(i);
                if (s.isLoaded && (scene == null || s.name == scene))
                {
                    yield return s.GetRootGameObjects();
                }
            }
            if ((scene == null || scene == DontDestroyOnLoad) && Anchor != null)
            {
                // Our own object lives there, so its scene is the one kept between scenes.
                yield return Anchor.scene.GetRootGameObjects();
            }
        }

        private static GameObject Walk(GameObject[] roots, List<(string Name, int Index)> parts)
        {
            Transform at = null;
            for (int p = 0; p < parts.Count; p++)
            {
                var (name, index) = parts[p];
                Transform next = null;
                int n = 0;
                if (p == 0)
                {
                    foreach (var root in roots)
                    {
                        if (root.name == name && n++ == index)
                        {
                            next = root.transform;
                            break;
                        }
                    }
                }
                else
                {
                    for (int i = 0; i < at.childCount; i++)
                    {
                        var child = at.GetChild(i);
                        if (child.name == name && n++ == index)
                        {
                            next = child;
                            break;
                        }
                    }
                }
                if (next == null)
                {
                    return null;
                }
                at = next;
            }
            return at.gameObject;
        }

        private static List<(string Name, int Index)> Split(string path)
        {
            var parts = new List<(string, int)>();
            if (path.Length == 0)
            {
                return parts;
            }
            var name = new StringBuilder();
            string index = null;
            for (int i = 0; i <= path.Length; i++)
            {
                char c = i < path.Length ? path[i] : '/';
                if (c == '\\' && i + 1 < path.Length)
                {
                    name.Append(path[++i]);
                }
                else if (c == '/')
                {
                    parts.Add((name.ToString(), index != null && int.TryParse(index, out int n) ? n : 0));
                    name.Clear();
                    index = null;
                }
                else if (c == '#' && index == null)
                {
                    index = "";
                }
                else if (index != null)
                {
                    index += c;
                }
                else
                {
                    name.Append(c);
                }
            }
            return parts;
        }

        /// <summary>The n-th component (0 = the first) whose class is called <paramref name="type"/> (short or full name).</summary>
        public static Component Component(GameObject go, string type, int index)
        {
            int n = 0;
            foreach (var c in go.GetComponents<Component>())
            {
                if (c == null)
                {
                    continue;
                }
                var t = c.GetType();
                if ((t.Name == type || t.FullName.Replace('+', '.') == type) && n++ == index)
                {
                    return c;
                }
            }
            return null;
        }

        /// <summary>A sprite, font, sound… the game has loaded, by name; null if it isn't loaded.</summary>
        public static Object Asset(string type, string name)
        {
            foreach (var o in Resources.FindObjectsOfTypeAll(Types.Find(type)))
            {
                if (o != null && o.name == name)
                {
                    return o;
                }
            }
            return null;
        }

        // --- New interface elements. Made the way the live editor makes them
        // (bridge/Builder.cs, and Make in src-tauri/src/live_edits.rs): keep the three alike. ---

        public static readonly string[] Kinds = { "canvas", "panel", "text", "image", "button", "empty" };

        public static GameObject Make(string kind, GameObject parent, string name)
        {
            if (Array.IndexOf(Kinds, kind) < 0)
            {
                throw new ScriptProblem(
                    "make() makes a " + string.Join(", ", Kinds) + "; not “" + kind + "”.");
            }
            name = string.IsNullOrWhiteSpace(name) ? "My " + kind : name;
            if (kind == "canvas")
            {
                var root = new GameObject(name, typeof(RectTransform));
                var canvas = root.AddComponent<Canvas>();
                canvas.renderMode = RenderMode.ScreenSpaceOverlay;
                canvas.sortingOrder = 100;
                var scaler = root.AddComponent<CanvasScaler>();
                scaler.uiScaleMode = CanvasScaler.ScaleMode.ScaleWithScreenSize;
                scaler.referenceResolution = new Vector2(1920, 1080);
                scaler.matchWidthOrHeight = 0.5f;
                root.AddComponent<GraphicRaycaster>();
                if (parent != null)
                {
                    root.transform.SetParent(parent.transform, false);
                }
                else
                {
                    Object.DontDestroyOnLoad(root);
                }
                return root;
            }
            if (parent == null || parent.GetComponentInParent<Canvas>(true) == null)
            {
                throw new ScriptProblem(
                    "make(\"" + kind + "\", …) needs a parent on a canvas: make(\"canvas\") first, or find() one of the game's.");
            }
            var go = new GameObject(name, typeof(RectTransform));
            go.layer = parent.layer;
            var rect = (RectTransform)go.transform;
            rect.SetParent(parent.transform, false);
            switch (kind)
            {
                case "panel":
                    rect.sizeDelta = new Vector2(500, 300);
                    go.AddComponent<Image>().color = new Color(0.08f, 0.08f, 0.1f, 0.8f);
                    break;
                case "image":
                    rect.sizeDelta = new Vector2(100, 100);
                    go.AddComponent<Image>().raycastTarget = false;
                    break;
                case "text":
                    rect.sizeDelta = new Vector2(400, 80);
                    AddText(go, "New text", 36);
                    break;
                case "button":
                {
                    rect.sizeDelta = new Vector2(260, 70);
                    var background = go.AddComponent<Image>();
                    background.color = new Color(0.2f, 0.2f, 0.25f, 0.9f);
                    go.AddComponent<Button>().targetGraphic = background;
                    var label = new GameObject("Label", typeof(RectTransform));
                    label.layer = go.layer;
                    var labelRect = (RectTransform)label.transform;
                    labelRect.SetParent(rect, false);
                    labelRect.anchorMin = Vector2.zero;
                    labelRect.anchorMax = Vector2.one;
                    labelRect.offsetMin = Vector2.zero;
                    labelRect.offsetMax = Vector2.zero;
                    AddText(label, "Button", 30);
                    break;
                }
                default:
                    rect.sizeDelta = new Vector2(100, 100);
                    break;
            }
            return go;
        }

        private static Font font;

        // Unity's classic Text, like the game's own menus, in the font most of the game's text uses.
        private static void AddText(GameObject go, string text, int size)
        {
            var label = go.AddComponent<Text>();
            if (font == null)
            {
                var uses = new Dictionary<Font, int>();
                foreach (var other in Object.FindObjectsByType<Text>(FindObjectsSortMode.None))
                {
                    if (other.font != null)
                    {
                        uses.TryGetValue(other.font, out int n);
                        uses[other.font] = n + 1;
                    }
                }
                foreach (var pair in uses)
                {
                    if (font == null || pair.Value > uses[font])
                    {
                        font = pair.Key;
                    }
                }
                if (font == null)
                {
                    font = Resources.GetBuiltinResource<Font>("LegacyRuntime.ttf");
                }
            }
            label.font = font;
            label.text = text;
            label.fontSize = size;
            label.color = Color.white;
            label.alignment = TextAnchor.MiddleCenter;
            label.horizontalOverflow = HorizontalWrapMode.Wrap;
            label.verticalOverflow = VerticalWrapMode.Overflow;
            label.raycastTarget = false;
        }
    }
}
