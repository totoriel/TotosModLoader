using System;
using System.Collections.Generic;
using System.Linq;
using System.Text;
using TMPro;
using UnityEngine;
using UnityEngine.SceneManagement;
using UnityEngine.UI;
using Object = UnityEngine.Object;

namespace TotosModLoader.LiveEditor
{
    /// <summary>
    /// The game's objects as the launcher sees them: ids, the scene tree, and paths.
    /// A path names an object by its scene and the names from its root down, like
    /// "Hud Canvas/Health/Mask". Names that appear twice under one parent get "#n".
    /// </summary>
    internal static class Hierarchy
    {
        public const string DontDestroyOnLoad = "DontDestroyOnLoad";
        private static readonly Dictionary<int, Object> Known = new Dictionary<int, Object>();

        /// <summary>An id the launcher can send back; valid while the object exists.</summary>
        public static int Id(Object o)
        {
            if (Known.Count > 100000)
            {
                foreach (var dead in Known.Where(p => p.Value == null).Select(p => p.Key).ToList())
                {
                    Known.Remove(dead);
                }
            }
            int id = o.GetInstanceID();
            Known[id] = o;
            return id;
        }

        public static GameObject Go(Dictionary<string, object> args) => Go(Json.Long(args, "id"));

        public static GameObject Go(long id)
        {
            if (Known.TryGetValue((int)id, out var o) && o is GameObject go && go != null)
            {
                return go;
            }
            throw new Problem("That object is gone (the game may have changed scenes).");
        }

        // --- The tree ---

        /// <summary>
        /// The tree's groups: "Interface" first (every top-level canvas, whatever scene it's
        /// in, so the menus and HUD are there without digging through the world), then each
        /// loaded scene, then the objects kept between scenes.
        /// </summary>
        public static List<object> Scenes()
        {
            var list = new List<object>
            {
                new Dictionary<string, object>
                {
                    ["name"] = "Interface",
                    ["active"] = false,
                    ["interface"] = true,
                    ["roots"] = Canvases().Cast<object>().ToList(),
                },
            };
            var active = SceneManager.GetActiveScene();
            for (int i = 0; i < SceneManager.sceneCount; i++)
            {
                var scene = SceneManager.GetSceneAt(i);
                if (scene.isLoaded)
                {
                    list.Add(SceneEntry(scene.name, scene.GetRootGameObjects(), scene == active));
                }
            }
            list.Add(SceneEntry(DontDestroyOnLoad, PersistentRoots().ToArray(), false));
            return list;
        }

        private static Dictionary<string, object> SceneEntry(string name, GameObject[] roots, bool active) =>
            new Dictionary<string, object>
            {
                ["name"] = name,
                ["active"] = active,
                ["roots"] = roots.Select(Node).Cast<object>().ToList(),
            };

        public static List<object> Children(GameObject go)
        {
            var t = go.transform;
            int count = Math.Min(t.childCount, 5000);
            var list = new List<object>(count);
            for (int i = 0; i < count; i++)
            {
                list.Add(Node(t.GetChild(i).gameObject));
            }
            return list;
        }

        public static Dictionary<string, object> Node(GameObject go) => new Dictionary<string, object>
        {
            ["id"] = Id(go),
            ["name"] = go.name,
            ["active"] = go.activeSelf,
            ["visible"] = go.activeInHierarchy,
            ["kids"] = go.transform.childCount,
            ["icon"] = Icon(go),
            ["made"] = Builder.IsMade(go),
            // How a Godot project would have it: its type, parts as child nodes, scripts.
            ["godot"] = GodotNodes.Json(go),
        };

        /// <summary>
        /// Every top-level canvas (hidden ones too), as tree nodes with their scene and path:
        /// the ones drawn on top first (screen overlays, then camera canvases, then canvases
        /// in the world; higher sorting order first).
        /// </summary>
        private static IEnumerable<Dictionary<string, object>> Canvases()
        {
            var host = Runner.Instance.transform;
            return Object.FindObjectsByType<Canvas>(FindObjectsInactive.Include, FindObjectsSortMode.InstanceID)
                .Where(c => c != null && c.gameObject.scene.IsValid()
                    && (c.gameObject.hideFlags & HideFlags.HideInHierarchy) == 0
                    && !c.transform.IsChildOf(host)
                    && TopCanvas(c.gameObject) == c)
                .Select(c => (Canvas: c, Path: PathOf(c.gameObject)))
                .OrderBy(c => Layer(c.Canvas))
                .ThenByDescending(c => c.Canvas.sortingOrder)
                .ThenBy(c => c.Path, StringComparer.OrdinalIgnoreCase)
                .Take(500)
                .Select(c =>
                {
                    var node = Node(c.Canvas.gameObject);
                    node["scene"] = SceneOf(c.Canvas.gameObject);
                    node["path"] = c.Path;
                    return node;
                });
        }

        private static int Layer(Canvas canvas)
        {
            switch (canvas.renderMode)
            {
                case RenderMode.ScreenSpaceOverlay:
                    return 0;
                case RenderMode.ScreenSpaceCamera:
                    return 1;
                default:
                    return 2;
            }
        }

        /// <summary>The outermost canvas an object is on (itself included), or null if it isn't interface.</summary>
        public static Canvas TopCanvas(GameObject go)
        {
            Canvas top = null;
            for (var t = go.transform; t != null; t = t.parent)
            {
                if (t.TryGetComponent<Canvas>(out var canvas))
                {
                    top = canvas;
                }
            }
            return top;
        }

        /// <summary>Objects kept between scenes (the HUD, cameras, managers), minus our own.</summary>
        public static IEnumerable<GameObject> PersistentRoots()
        {
            var host = Runner.Instance.gameObject;
            return host.scene.GetRootGameObjects().Where(go => go != host);
        }

        private static IEnumerable<GameObject> AllRoots()
        {
            for (int i = 0; i < SceneManager.sceneCount; i++)
            {
                var scene = SceneManager.GetSceneAt(i);
                if (scene.isLoaded)
                {
                    foreach (var root in scene.GetRootGameObjects())
                    {
                        yield return root;
                    }
                }
            }
            foreach (var root in PersistentRoots())
            {
                yield return root;
            }
        }

        public static string Icon(GameObject go)
        {
            string best = go.transform is RectTransform ? "ui" : "object";
            int rank = 0;
            foreach (var c in go.GetComponents<Component>())
            {
                (string icon, int score) = c switch
                {
                    Canvas _ => ("canvas", 9),
                    TMP_Text _ => ("text", 8),
                    Text _ => ("text", 8),
                    Selectable _ => ("button", 7),
                    Graphic _ => ("image", 6),
                    Camera _ => ("camera", 6),
                    Light _ => ("light", 5),
                    AudioSource _ => ("audio", 4),
                    ParticleSystem _ => ("particles", 4),
                    SpriteRenderer _ => ("sprite", 3),
                    Renderer _ => ("sprite", 2),
                    Collider2D _ => ("collider", 1),
                    _ => (null, 0),
                };
                if (icon != null && score > rank)
                {
                    best = icon;
                    rank = score;
                }
            }
            return best;
        }

        // --- Finding by name ---

        public static List<object> Find(string query)
        {
            var found = new List<object>();
            if (string.IsNullOrWhiteSpace(query))
            {
                return found;
            }
            int visited = 0;
            var stack = new Stack<Transform>(AllRoots().Select(r => r.transform).Reverse());
            while (stack.Count > 0 && found.Count < 300 && visited < 300000)
            {
                var t = stack.Pop();
                visited++;
                if (t.name.IndexOf(query, StringComparison.OrdinalIgnoreCase) >= 0)
                {
                    found.Add(new Dictionary<string, object>
                    {
                        ["id"] = Id(t.gameObject),
                        ["name"] = t.name,
                        ["scene"] = SceneOf(t.gameObject),
                        ["path"] = PathOf(t.gameObject),
                        ["visible"] = t.gameObject.activeInHierarchy,
                        ["type"] = GodotNodes.TypeOf(t.gameObject),
                    });
                }
                for (int i = t.childCount - 1; i >= 0; i--)
                {
                    stack.Push(t.GetChild(i));
                }
            }
            return found;
        }

        // --- Paths ---

        public static string SceneOf(GameObject go) => go.scene.name;

        public static string PathOf(GameObject go)
        {
            var parts = new List<string>();
            for (var t = go.transform; t != null; t = t.parent)
            {
                parts.Add(Segment(t));
            }
            parts.Reverse();
            return string.Join("/", parts);
        }

        /// <summary>Ids from the root down to the object's parent, to open the tree there.</summary>
        public static List<object> Ancestors(GameObject go)
        {
            var ids = new List<object>();
            for (var t = go.transform.parent; t != null; t = t.parent)
            {
                ids.Add(Id(t.gameObject));
            }
            ids.Reverse();
            return ids;
        }

        private static IEnumerable<Transform> Siblings(Transform t)
        {
            if (t.parent != null)
            {
                var parent = t.parent;
                for (int i = 0; i < parent.childCount; i++)
                {
                    yield return parent.GetChild(i);
                }
            }
            else
            {
                foreach (var root in t.gameObject.scene.GetRootGameObjects())
                {
                    yield return root.transform;
                }
            }
        }

        private static string Segment(Transform t)
        {
            int same = 0;
            int index = 0;
            foreach (var s in Siblings(t))
            {
                if (s.name == t.name)
                {
                    if (s == t)
                    {
                        index = same;
                    }
                    same++;
                }
            }
            string name = t.name.Replace("\\", "\\\\").Replace("/", "\\/").Replace("#", "\\#");
            return same > 1 ? name + "#" + index : name;
        }

        private static List<(string Name, int Index)> Split(string path)
        {
            var parts = new List<(string, int)>();
            var name = new StringBuilder();
            string index = null;
            for (int i = 0; i <= path.Length; i++)
            {
                char c = i < path.Length ? path[i] : '/';
                if (c == '\\' && i + 1 < path.Length)
                {
                    name.Append(path[++i]);
                    continue;
                }
                if (c == '/')
                {
                    parts.Add((name.ToString(), index == null ? 0 : int.Parse(index)));
                    name.Clear();
                    index = null;
                    continue;
                }
                if (c == '#' && index == null)
                {
                    index = "";
                    continue;
                }
                if (index != null)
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

        /// <summary>The object at a scene and path, or null if it isn't loaded right now.</summary>
        public static GameObject Resolve(string scene, string path)
        {
            var segments = Split(path);
            if (segments.Count == 0)
            {
                return null;
            }
            IEnumerable<GameObject> roots = scene == DontDestroyOnLoad
                ? PersistentRoots()
                : AllRoots().Where(r => r.scene.name == scene);
            Transform current = Pick(roots.Select(r => r.transform), segments[0]);
            for (int i = 1; current != null && i < segments.Count; i++)
            {
                var parent = current;
                current = Pick(Enumerable.Range(0, parent.childCount).Select(parent.GetChild), segments[i]);
            }
            return current != null ? current.gameObject : null;
        }

        private static Transform Pick(IEnumerable<Transform> candidates, (string Name, int Index) segment)
        {
            int n = 0;
            foreach (var c in candidates)
            {
                if (c.name == segment.Name)
                {
                    if (n == segment.Index)
                    {
                        return c;
                    }
                    n++;
                }
            }
            return null;
        }
    }
}
