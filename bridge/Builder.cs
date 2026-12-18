using System;
using System.Collections.Generic;
using System.Linq;
using UnityEngine;
using UnityEngine.UI;
using Object = UnityEngine.Object;

namespace TotosModLoader.LiveEditor
{
    /// <summary>
    /// New interface elements, and the game's loaded assets (sprites, fonts…) by name.
    /// <see cref="Make"/> is copied into the LiveEdits.cs file the launcher writes into
    /// mods (src-tauri/src/live_edits.rs): keep the two the same.
    /// </summary>
    internal static class Builder
    {
        public static readonly string[] Kinds = { "canvas", "panel", "text", "image", "button", "empty" };
        private static readonly HashSet<int> Made = new HashSet<int>();

        public static bool IsMade(GameObject go) => Made.Contains(go.GetInstanceID());

        /// <summary>Counts an object as added in the live editor (so it can be renamed or deleted).</summary>
        public static GameObject MarkMade(GameObject go)
        {
            Made.Add(go.GetInstanceID());
            return go;
        }

        public static Dictionary<string, object> Create(Dictionary<string, object> args)
        {
            string kind = Json.Str(args, "kind");
            if (!Kinds.Contains(kind))
            {
                throw new Problem("Unknown element: " + kind);
            }
            string name = Json.OptStr(args, "name");
            GameObject parent = Json.Has(args, "parent") ? Hierarchy.Go(Json.Long(args, "parent")) : null;
            if (kind != "canvas" && (parent == null || parent.GetComponentInParent<Canvas>(true) == null))
            {
                throw new Problem("Select something on a canvas first, or add a canvas.");
            }
            var go = Make(kind, parent, string.IsNullOrWhiteSpace(name) ? null : name.Trim());
            Made.Add(go.GetInstanceID());
            var node = Hierarchy.Node(go);
            node["scene"] = Hierarchy.SceneOf(go);
            node["path"] = Hierarchy.PathOf(go);
            return node;
        }

        public static void Delete(GameObject go)
        {
            if (!IsMade(go))
            {
                throw new Problem("Only things you added can be deleted. To hide something of the game's, switch it off instead.");
            }
            Made.Remove(go.GetInstanceID());
            Object.Destroy(go);
        }

        public static Dictionary<string, object> Rename(GameObject go, string name)
        {
            if (!IsMade(go))
            {
                throw new Problem("Only things you added can be renamed: the game finds its own objects by name.");
            }
            if (string.IsNullOrWhiteSpace(name))
            {
                throw new Problem("Give it a name.");
            }
            go.name = name.Trim();
            var node = Hierarchy.Node(go);
            node["path"] = Hierarchy.PathOf(go);
            return node;
        }

        /// <summary>Names of the loaded assets of a type, for picking a sprite, font….</summary>
        public static List<object> Assets(string typeName, string query)
        {
            var type = FindType(typeName) ?? throw new Problem("Unknown type " + typeName + ".");
            return Resources.FindObjectsOfTypeAll(type)
                .Where(o => o != null && !string.IsNullOrEmpty(o.name)
                    && (string.IsNullOrEmpty(query) || o.name.IndexOf(query, StringComparison.OrdinalIgnoreCase) >= 0))
                .Select(o => o.name)
                .Distinct()
                .OrderBy(n => n, StringComparer.OrdinalIgnoreCase)
                .Take(300)
                .Cast<object>()
                .ToList();
        }

        public static Object FindAsset(Type type, string name) =>
            Resources.FindObjectsOfTypeAll(type).FirstOrDefault(o => o != null && o.name == name);

        private static Type FindType(string name)
        {
            foreach (var assembly in AppDomain.CurrentDomain.GetAssemblies())
            {
                try
                {
                    var type = assembly.GetType(name, false);
                    if (type != null)
                    {
                        return type;
                    }
                }
                catch (Exception)
                {
                    // Dynamic or broken assemblies.
                }
            }
            return null;
        }

        // --- Same as in the LiveEdits.cs the launcher writes ---

        public static GameObject Make(string kind, GameObject parent, string name)
        {
            if (kind == "canvas")
            {
                var root = new GameObject(name ?? "My canvas", typeof(RectTransform));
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
            var go = new GameObject(name ?? DefaultName(kind), typeof(RectTransform));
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

        private static string DefaultName(string kind) => kind switch
        {
            "panel" => "Panel",
            "image" => "Image",
            "text" => "Text",
            "button" => "Button",
            _ => "Group",
        };

        // Unity's classic Text, like the game's own menus: it works with the game's
        // fonts (TextMeshPro needs font assets the game doesn't always have loaded).
        private static void AddText(GameObject go, string text, int size)
        {
            var label = go.AddComponent<Text>();
            label.font = GameFont();
            label.text = text;
            label.fontSize = size;
            label.color = Color.white;
            label.alignment = TextAnchor.MiddleCenter;
            label.horizontalOverflow = HorizontalWrapMode.Wrap;
            label.verticalOverflow = VerticalWrapMode.Overflow;
            label.raycastTarget = false;
        }

        private static Font font;

        /// <summary>The font most of the game's text uses, so new text looks like it belongs.</summary>
        private static Font GameFont()
        {
            if (font != null)
            {
                return font;
            }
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
            return font != null ? font : font = Resources.GetBuiltinResource<Font>("LegacyRuntime.ttf");
        }
    }
}
