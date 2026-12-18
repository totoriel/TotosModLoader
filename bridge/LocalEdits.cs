using System;
using System.Collections.Generic;
using System.Linq;
using UnityEngine;
using Object = UnityEngine.Object;

namespace TotosModLoader.LiveEditor
{
    /// <summary>
    /// The mod's kept changes, in the editing copy (the live editor's Local view). That
    /// copy doesn't run the mod, so it makes the changes itself, the way the mod's
    /// LiveEdits code does in the game: each one whenever its object appears (looked for
    /// twice a second), "keep applying" ones every frame. The launcher sends the whole
    /// list whenever it changes; changes that left the list are put back as they were.
    /// </summary>
    internal static class LocalEdits
    {
        private sealed class Entry
        {
            public string Key;
            public string Kind;
            public Dictionary<string, object> Edit;
            /// <summary>Objects (instance ids) it was made on; 0 for a canvas made once.</summary>
            public readonly HashSet<int> Done = new HashSet<int>();
            public GameObject Kept;
            public float NextLook;
            public bool Warned;
        }

        private static List<Entry> entries = new List<Entry>();
        private static float nextScan;

        public static object Set(List<object> edits)
        {
            if (!ViewMode.On)
            {
                throw new Problem("Only the editing copy makes the mod's changes itself (the game has the mod for that).");
            }
            var incoming = (edits ?? new List<object>())
                .OfType<Dictionary<string, object>>()
                .Select(e => new Entry { Key = Json.Write(e), Kind = Json.OptStr(e, "kind"), Edit = e })
                .ToList();
            var keys = new HashSet<string>(incoming.Select(e => e.Key));
            // Gone from the list: put back as it was, newest first (unless a newer change
            // to the same thing replaced it: that one is made next).
            for (int i = entries.Count - 1; i >= 0; i--)
            {
                var old = entries[i];
                if (!keys.Contains(old.Key) && !incoming.Any(e => SameSlot(e, old)))
                {
                    Try(old, Undo);
                }
            }
            var known = new Dictionary<string, Entry>();
            foreach (var e in entries)
            {
                known[e.Key] = e;
            }
            entries = incoming.Select(e => known.TryGetValue(e.Key, out var same) ? same : e).ToList();
            nextScan = 0;
            return entries.Count;
        }

        /// <summary>Called every frame (after the game's own updates, so kept values win).</summary>
        public static void Tick()
        {
            if (entries.Count == 0)
            {
                return;
            }
            float now = Time.unscaledTime;
            bool scan = now >= nextScan;
            if (scan)
            {
                nextScan = now + 0.5f;
            }
            foreach (var e in entries)
            {
                if (e.Kind == "set" && Json.Has(e.Edit, "keep") && Json.Bool(e.Edit, "keep"))
                {
                    Try(e, entry => Keep(entry, now));
                }
                else if (scan)
                {
                    Try(e, Once);
                }
            }
        }

        private static void Try(Entry e, Action<Entry> action)
        {
            try
            {
                action(e);
            }
            catch (Exception ex)
            {
                if (!e.Warned)
                {
                    e.Warned = true;
                    var inner = ex.InnerException ?? ex;
                    Runner.Instance.Log.LogWarning("Live editor: couldn't make a change of the mod (" + e.Kind + "): " + inner.Message);
                }
            }
        }

        private static GameObject Find(Dictionary<string, object> target) =>
            target == null ? null : Hierarchy.Resolve(Json.Str(target, "scene"), Json.Str(target, "path"));

        private static Dictionary<string, object> Target(Entry e, string key = "target") =>
            e.Edit.TryGetValue(key, out var t) ? t as Dictionary<string, object> : null;

        private static void Once(Entry e)
        {
            if (e.Kind == "create")
            {
                Create(e);
                return;
            }
            var go = Find(Target(e));
            if (go == null || !e.Done.Add(go.GetInstanceID()))
            {
                return;
            }
            Make(e, go, false);
        }

        private static void Keep(Entry e, float now)
        {
            if (e.Kept == null)
            {
                if (now < e.NextLook)
                {
                    return;
                }
                e.NextLook = now + 0.5f;
                e.Kept = Find(Target(e));
                if (e.Kept == null)
                {
                    return;
                }
            }
            Make(e, e.Kept, false);
        }

        /// <summary>Makes the change on an object (or, with <paramref name="undo"/>, puts back what was before).</summary>
        private static void Make(Entry e, GameObject go, bool undo)
        {
            var a = e.Edit;
            string value = undo ? "before" : e.Kind == "enable" ? "enabled" : e.Kind == "active" ? "active" : "value";
            switch (e.Kind)
            {
                case "set":
                    a.TryGetValue(value, out var json);
                    Inspector.Set(new Dictionary<string, object>
                    {
                        ["id"] = (double)Hierarchy.Id(go),
                        ["type"] = Json.Str(a, "component"),
                        ["index"] = Json.Has(a, "index") ? Json.Num(a, "index") : 0,
                        ["member"] = Json.Str(a, "member"),
                        ["value"] = json,
                    });
                    break;
                case "enable":
                    Inspector.Enable(new Dictionary<string, object>
                    {
                        ["id"] = (double)Hierarchy.Id(go),
                        ["type"] = Json.Str(a, "component"),
                        ["index"] = Json.Has(a, "index") ? Json.Num(a, "index") : 0,
                        ["enabled"] = Json.Bool(a, value),
                    });
                    break;
                case "active":
                    go.SetActive(Json.Bool(a, value));
                    break;
            }
        }

        private static void Create(Entry e)
        {
            var made = Target(e, "made");
            string element = Json.Str(e.Edit, "element");
            string name = Json.OptStr(e.Edit, "name");
            var parentTarget = Target(e, "parent");
            if (parentTarget == null)
            {
                // A canvas of its own: made once (it stays between rooms).
                if (e.Done.Contains(0))
                {
                    return;
                }
                e.Done.Add(0);
                if (Find(made) == null)
                {
                    Builder.MarkMade(Builder.Make(element, null, name));
                }
                return;
            }
            var parent = Find(parentTarget);
            if (parent == null || !e.Done.Add(parent.GetInstanceID()))
            {
                return;
            }
            // Already there (just made in the live editor, for one).
            if (Find(made) is GameObject existing)
            {
                Builder.MarkMade(existing);
                return;
            }
            Builder.MarkMade(Builder.Make(element, parent, name));
        }

        private static void Undo(Entry e)
        {
            if (e.Kind == "create")
            {
                var go = Find(Target(e, "made"));
                if (go != null && Builder.IsMade(go))
                {
                    Builder.Delete(go);
                }
                return;
            }
            var target = Find(Target(e));
            if (target != null)
            {
                Make(e, target, true);
            }
        }

        /// <summary>Whether two changes change the same thing (a newer one replaces the older).</summary>
        private static bool SameSlot(Entry a, Entry b)
        {
            if (a.Kind != b.Kind || a.Kind == "create")
            {
                return false;
            }
            string Where(Entry e)
            {
                var t = Target(e);
                return t == null ? "" : Json.OptStr(t, "scene") + "\n" + Json.OptStr(t, "path");
            }
            if (Where(a) != Where(b))
            {
                return false;
            }
            string Slot(Entry e) => Json.OptStr(e.Edit, "component") + "\n" + (Json.Has(e.Edit, "index") ? Json.Num(e.Edit, "index") : 0)
                + "\n" + Json.OptStr(e.Edit, "member");
            return a.Kind == "active" || Slot(a) == Slot(b);
        }
    }
}
