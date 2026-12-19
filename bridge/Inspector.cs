using System;
using System.Collections;
using System.Collections.Generic;
using System.Globalization;
using System.Linq;
using System.Reflection;
using UnityEngine;
using UnityEngine.EventSystems;
using Object = UnityEngine.Object;

namespace TotosModLoader.LiveEditor
{
    /// <summary>One field or property the inspector shows.</summary>
    internal sealed class MemberSpec
    {
        public string Name;
        public Type Type;
        public string Kind;
        public bool ReadOnly;
        public bool Public;
        public FieldInfo Field;
        public PropertyInfo Property;

        public object Get(object target) => Field != null ? Field.GetValue(target) : Property.GetValue(target, null);

        public void Set(object target, object value)
        {
            if (Field != null)
            {
                Field.SetValue(target, value);
            }
            else
            {
                Property.SetValue(target, value, null);
            }
        }
    }

    /// <summary>
    /// Reads and changes components, like Unity's inspector: for the game's own scripts
    /// the fields Unity saves, for Unity's components their public properties. "All"
    /// shows every field and property, private ones included.
    /// </summary>
    internal static class Inspector
    {
        private const BindingFlags Declared =
            BindingFlags.Instance | BindingFlags.Public | BindingFlags.NonPublic | BindingFlags.DeclaredOnly;

        private static readonly Dictionary<(Type, bool), List<MemberSpec>> Cache =
            new Dictionary<(Type, bool), List<MemberSpec>>();

        // Reading these makes Unity copy a material or mesh, or isn't a value at all.
        private static readonly HashSet<string> Skip = new HashSet<string>
        {
            "material", "materials", "mesh", "fontMaterial", "fontMaterials", "hideFlags", "name", "tag",
            "enabled", "useGUILayout", "runInEditMode", "isActiveAndEnabled", "transform", "gameObject",
            "destroyCancellationToken", "didStart", "didAwake",
        };

        private static readonly HashSet<Type> StopAt = new HashSet<Type>
        {
            typeof(Component), typeof(Behaviour), typeof(MonoBehaviour), typeof(Object), typeof(UIBehaviour),
        };

        private static readonly string[] TransformMembers = { "localPosition", "localEulerAngles", "localScale" };

        private static readonly string[] RectTransformMembers =
        {
            "anchoredPosition", "sizeDelta", "anchorMin", "anchorMax", "pivot", "localEulerAngles", "localScale",
        };

        // Components where most properties are noise (or log warnings when read).
        private static readonly Dictionary<string, string[]> OnlyThese = new Dictionary<string, string[]>
        {
            ["UnityEngine.Animator"] = new[] { "speed", "applyRootMotion", "updateMode", "cullingMode" },
            ["UnityEngine.CanvasRenderer"] = new[] { "cullTransparentMesh" },
            ["PlayMakerFSM"] = new[] { "FsmName", "ActiveStateName", "FsmDescription" },
        };

        public static Dictionary<string, object> Inspect(GameObject go, bool all)
        {
            var nth = new Dictionary<Type, int>();
            var components = new List<object>();
            foreach (var c in go.GetComponents<Component>())
            {
                if (c == null)
                {
                    // A script the game no longer has.
                    continue;
                }
                var type = c.GetType();
                nth.TryGetValue(type, out int index);
                nth[type] = index + 1;
                components.Add(Describe(c, index, all));
            }
            var canvas = Hierarchy.TopCanvas(go);
            return new Dictionary<string, object>
            {
                ["id"] = Hierarchy.Id(go),
                ["name"] = go.name,
                ["active"] = go.activeSelf,
                ["visible"] = go.activeInHierarchy,
                ["scene"] = Hierarchy.SceneOf(go),
                ["path"] = Hierarchy.PathOf(go),
                ["layer"] = LayerMask.LayerToName(go.layer),
                ["made"] = Builder.IsMade(go),
                ["ancestors"] = Hierarchy.Ancestors(go),
                // Where the tree's Interface group has it.
                ["canvas"] = canvas != null ? (object)Hierarchy.Id(canvas.gameObject) : null,
                ["components"] = components,
                ["godot"] = GodotNodes.Json(go),
            };
        }

        private static Dictionary<string, object> Describe(Component c, int index, bool all)
        {
            var type = c.GetType();
            var members = new List<object>();
            foreach (var m in Members(type, all))
            {
                var entry = new Dictionary<string, object>
                {
                    ["name"] = m.Name,
                    ["kind"] = m.Kind,
                    ["type"] = TypeName(m.Type),
                    ["typePublic"] = m.Type.IsVisible,
                    ["readonly"] = m.ReadOnly,
                    ["public"] = m.Public,
                };
                try
                {
                    entry["value"] = Encode(m.Get(c), m.Kind);
                }
                catch (Exception e)
                {
                    entry["value"] = null;
                    entry["error"] = (e.InnerException ?? e).Message;
                }
                if (m.Kind == "enum")
                {
                    entry["options"] = Enum.GetNames(m.Type).Cast<object>().ToList();
                }
                members.Add(entry);
            }
            var enabled = EnabledProperty(type);
            return new Dictionary<string, object>
            {
                ["type"] = type.Name,
                ["full"] = TypeName(type),
                ["index"] = index,
                ["public"] = type.IsVisible,
                ["enabled"] = enabled != null ? enabled.GetValue(c, null) : null,
                ["members"] = members,
            };
        }

        public static object Set(Dictionary<string, object> args)
        {
            var go = Hierarchy.Go(args);
            var c = FindComponent(go, Json.Str(args, "type"), Json.Int(args, "index", 0));
            string name = Json.Str(args, "member");
            var member = Members(c.GetType(), false).Concat(Members(c.GetType(), true)).FirstOrDefault(m => m.Name == name)
                ?? throw new Problem(c.GetType().Name + " has no “" + name + "”.");
            if (member.ReadOnly)
            {
                throw new Problem(name + " can't be changed.");
            }
            args.TryGetValue("value", out var json);
            member.Set(c, Decode(json, member.Kind, member.Type));
            return Encode(member.Get(c), member.Kind);
        }

        public static object Enable(Dictionary<string, object> args)
        {
            var go = Hierarchy.Go(args);
            var c = FindComponent(go, Json.Str(args, "type"), Json.Int(args, "index", 0));
            var enabled = EnabledProperty(c.GetType()) ?? throw new Problem("This component can't be switched off.");
            enabled.SetValue(c, Json.Bool(args, "enabled"), null);
            return enabled.GetValue(c, null);
        }

        /// <summary>
        /// A script's outline: its class, the classes it builds on, and its methods' names,
        /// parameters and results (the names a mod hooks), read by reflection. Never code.
        /// </summary>
        public static Dictionary<string, object> Outline(GameObject go, string fullType, int index)
        {
            var type = FindComponent(go, fullType, index).GetType();
            var bases = new List<object>();
            for (var t = type.BaseType; t != null && t != typeof(MonoBehaviour) && t != typeof(Behaviour) && t != typeof(Component) && t != typeof(object); t = t.BaseType)
            {
                bases.Add(TypeName(t));
            }
            string Short(Type t) => t.IsByRef ? "ref " + Short(t.GetElementType()) : t.Name;
            var methods = type.GetMethods(Declared | BindingFlags.Static)
                .Where(m => !m.IsSpecialName && !m.Name.StartsWith("<", StringComparison.Ordinal)
                    && !m.IsDefined(typeof(System.Runtime.CompilerServices.CompilerGeneratedAttribute), false))
                .OrderBy(m => m.Name, StringComparer.OrdinalIgnoreCase)
                .Take(500)
                .Select(m => (object)new Dictionary<string, object>
                {
                    ["name"] = m.Name,
                    ["params"] = string.Join(", ", m.GetParameters().Select(p => Short(p.ParameterType) + " " + p.Name)),
                    ["returns"] = Short(m.ReturnType),
                    ["static"] = m.IsStatic,
                    ["public"] = m.IsPublic,
                })
                .ToList();
            return new Dictionary<string, object>
            {
                ["type"] = TypeName(type),
                ["name"] = type.Name,
                ["bases"] = bases,
                ["methods"] = methods,
            };
        }

        public static Component FindComponent(GameObject go, string fullType, int index)
        {
            int n = 0;
            foreach (var c in go.GetComponents<Component>())
            {
                if (c != null && TypeName(c.GetType()) == fullType)
                {
                    if (n == index)
                    {
                        return c;
                    }
                    n++;
                }
            }
            throw new Problem("The object no longer has that component.");
        }

        private static PropertyInfo EnabledProperty(Type type)
        {
            var p = type.GetProperty("enabled", BindingFlags.Instance | BindingFlags.Public);
            return p != null && p.PropertyType == typeof(bool) && p.CanWrite ? p : null;
        }

        /// <summary>The name C# code uses for a type ("Outer.Inner", not "Outer+Inner").</summary>
        public static string TypeName(Type t) => (t.FullName ?? t.Name).Replace('+', '.');

        // --- Which members to show ---

        public static List<MemberSpec> Members(Type type, bool all)
        {
            if (Cache.TryGetValue((type, all), out var cached))
            {
                return cached;
            }
            var list = new List<MemberSpec>();
            if (typeof(Transform).IsAssignableFrom(type))
            {
                var names = typeof(RectTransform).IsAssignableFrom(type) ? RectTransformMembers : TransformMembers;
                foreach (var name in names)
                {
                    AddProperty(list, type.GetProperty(name, BindingFlags.Instance | BindingFlags.Public));
                }
            }
            else if (!all && OnlyThese.TryGetValue(TypeName(type), out var only))
            {
                foreach (var name in only)
                {
                    AddProperty(list, type.GetProperty(name, BindingFlags.Instance | BindingFlags.Public));
                }
            }
            else
            {
                bool unity = IsUnityType(type);
                var seen = new HashSet<string>();
                for (var t = type; t != null && !StopAt.Contains(t); t = t.BaseType)
                {
                    foreach (var f in t.GetFields(Declared))
                    {
                        if (f.Name.IndexOf('<') >= 0 || f.IsDefined(typeof(ObsoleteAttribute), false))
                        {
                            continue;
                        }
                        bool show = all
                            || (f.IsPublic && !f.IsNotSerialized)
                            || (!unity && !f.IsPublic && f.IsDefined(typeof(SerializeField), false));
                        if (show && seen.Add(f.Name))
                        {
                            Add(list, new MemberSpec
                            {
                                Name = f.Name,
                                Type = f.FieldType,
                                Field = f,
                                Public = f.IsPublic,
                                ReadOnly = f.IsInitOnly || f.IsLiteral,
                            });
                        }
                    }
                    if (!unity && !all)
                    {
                        continue;
                    }
                    foreach (var p in t.GetProperties(Declared))
                    {
                        if (p.GetIndexParameters().Length > 0 || Skip.Contains(p.Name)
                            || p.IsDefined(typeof(ObsoleteAttribute), false))
                        {
                            continue;
                        }
                        var getter = p.GetGetMethod(true);
                        var setter = p.GetSetMethod(true);
                        if (getter == null || getter.IsStatic)
                        {
                            continue;
                        }
                        bool open = getter.IsPublic && setter != null && setter.IsPublic;
                        if ((all || open) && seen.Add(p.Name))
                        {
                            Add(list, new MemberSpec
                            {
                                Name = p.Name,
                                Type = p.PropertyType,
                                Property = p,
                                Public = open,
                                ReadOnly = setter == null,
                            });
                        }
                    }
                }
            }
            if (list.Count > 400)
            {
                list.RemoveRange(400, list.Count - 400);
            }
            Cache[(type, all)] = list;
            return list;
        }

        private static void AddProperty(List<MemberSpec> list, PropertyInfo p)
        {
            if (p == null)
            {
                return;
            }
            var setter = p.GetSetMethod();
            Add(list, new MemberSpec
            {
                Name = p.Name,
                Type = p.PropertyType,
                Property = p,
                Public = true,
                ReadOnly = setter == null,
            });
        }

        private static void Add(List<MemberSpec> list, MemberSpec m)
        {
            m.Kind = KindOf(m.Type);
            if (m.Kind == null)
            {
                return;
            }
            if (m.Kind == "list" || m.Kind == "other" || m.Kind == "ref")
            {
                m.ReadOnly = true;
            }
            list.Add(m);
        }

        private static bool IsUnityType(Type t)
        {
            string ns = t.Namespace ?? "";
            return ns.StartsWith("UnityEngine", StringComparison.Ordinal)
                || ns.StartsWith("TMPro", StringComparison.Ordinal)
                || ns.StartsWith("Unity.", StringComparison.Ordinal)
                || ns.StartsWith("Coffee.", StringComparison.Ordinal);
        }

        // --- Values to and from JSON ---

        public static string KindOf(Type t)
        {
            if (t == typeof(bool)) return "bool";
            if (t.IsEnum) return "enum";
            if (t == typeof(int) || t == typeof(long) || t == typeof(short) || t == typeof(byte)
                || t == typeof(uint) || t == typeof(ushort) || t == typeof(sbyte) || t == typeof(LayerMask)) return "int";
            if (t == typeof(float) || t == typeof(double)) return "float";
            if (t == typeof(string)) return "string";
            if (t == typeof(Vector2)) return "vector2";
            if (t == typeof(Vector3)) return "vector3";
            if (t == typeof(Vector4)) return "vector4";
            if (t == typeof(Vector2Int)) return "vector2i";
            if (t == typeof(Vector3Int)) return "vector3i";
            if (t == typeof(Color) || t == typeof(Color32)) return "color";
            if (t == typeof(Rect)) return "rect";
            if (t == typeof(Quaternion)) return "rotation";
            if (typeof(GameObject).IsAssignableFrom(t) || typeof(Component).IsAssignableFrom(t)) return "ref";
            if (typeof(Object).IsAssignableFrom(t)) return "asset";
            if (typeof(Delegate).IsAssignableFrom(t) || t.IsPointer || t.IsByRef || t == typeof(IntPtr)) return null;
            if (t.IsArray || typeof(ICollection).IsAssignableFrom(t)) return "list";
            return "other";
        }

        public static object Encode(object v, string kind)
        {
            switch (kind)
            {
                case "bool":
                    return v is bool b && b;
                case "int":
                    return v is LayerMask mask ? mask.value : v == null ? 0L : Convert.ToInt64(v, CultureInfo.InvariantCulture);
                case "float":
                    return v is float f ? (object)f : Convert.ToDouble(v, CultureInfo.InvariantCulture);
                case "string":
                    return v as string;
                case "enum":
                    return v?.ToString();
                case "vector2":
                {
                    var x = (Vector2)v;
                    return Floats(x.x, x.y);
                }
                case "vector3":
                {
                    var x = (Vector3)v;
                    return Floats(x.x, x.y, x.z);
                }
                case "vector4":
                {
                    var x = (Vector4)v;
                    return Floats(x.x, x.y, x.z, x.w);
                }
                case "vector2i":
                {
                    var x = (Vector2Int)v;
                    return new List<object> { x.x, x.y };
                }
                case "vector3i":
                {
                    var x = (Vector3Int)v;
                    return new List<object> { x.x, x.y, x.z };
                }
                case "color":
                {
                    Color c = v is Color32 c32 ? c32 : (Color)v;
                    return Floats(c.r, c.g, c.b, c.a);
                }
                case "rect":
                {
                    var r = (Rect)v;
                    return Floats(r.x, r.y, r.width, r.height);
                }
                case "rotation":
                {
                    var e = ((Quaternion)v).eulerAngles;
                    return Floats(e.x, e.y, e.z);
                }
                case "asset":
                {
                    var o = v as Object;
                    return o == null ? null : new Dictionary<string, object> { ["name"] = o.name, ["type"] = o.GetType().Name };
                }
                case "ref":
                {
                    var o = v as Object;
                    if (o == null)
                    {
                        return null;
                    }
                    var go = o is Component component ? component.gameObject : o as GameObject;
                    return new Dictionary<string, object>
                    {
                        ["name"] = o.name,
                        ["type"] = o.GetType().Name,
                        ["id"] = go != null ? Hierarchy.Id(go) : 0,
                    };
                }
                case "list":
                    return v == null ? "null" : v is ICollection items ? ElementName(v.GetType()) + " × " + items.Count : v.GetType().Name;
                default:
                {
                    if (v == null)
                    {
                        return "null";
                    }
                    string text = v.ToString();
                    return text.Length > 200 ? text.Substring(0, 200) + "…" : text;
                }
            }
        }

        public static object Decode(object json, string kind, Type t)
        {
            switch (kind)
            {
                case "bool":
                    return Convert.ToBoolean(json, CultureInfo.InvariantCulture);
                case "int":
                {
                    double d = Math.Round(Convert.ToDouble(json, CultureInfo.InvariantCulture));
                    return t == typeof(LayerMask) ? (object)(LayerMask)(int)d : Convert.ChangeType(d, t, CultureInfo.InvariantCulture);
                }
                case "float":
                    return Convert.ChangeType(Convert.ToDouble(json, CultureInfo.InvariantCulture), t, CultureInfo.InvariantCulture);
                case "string":
                    return json as string ?? "";
                case "enum":
                    return Enum.Parse(t, json as string ?? throw new Problem("Pick a value."));
                case "vector2":
                {
                    var f = Numbers(json, 2);
                    return new Vector2(f[0], f[1]);
                }
                case "vector3":
                {
                    var f = Numbers(json, 3);
                    return new Vector3(f[0], f[1], f[2]);
                }
                case "vector4":
                {
                    var f = Numbers(json, 4);
                    return new Vector4(f[0], f[1], f[2], f[3]);
                }
                case "vector2i":
                {
                    var f = Numbers(json, 2);
                    return new Vector2Int(Mathf.RoundToInt(f[0]), Mathf.RoundToInt(f[1]));
                }
                case "vector3i":
                {
                    var f = Numbers(json, 3);
                    return new Vector3Int(Mathf.RoundToInt(f[0]), Mathf.RoundToInt(f[1]), Mathf.RoundToInt(f[2]));
                }
                case "color":
                {
                    var f = Numbers(json, 4);
                    var c = new Color(f[0], f[1], f[2], f[3]);
                    return t == typeof(Color32) ? (object)(Color32)c : c;
                }
                case "rect":
                {
                    var f = Numbers(json, 4);
                    return new Rect(f[0], f[1], f[2], f[3]);
                }
                case "rotation":
                {
                    var f = Numbers(json, 3);
                    return Quaternion.Euler(f[0], f[1], f[2]);
                }
                case "asset":
                {
                    if (json == null)
                    {
                        return null;
                    }
                    string name = json is Dictionary<string, object> d ? Json.Str(d, "name") : json as string;
                    return Builder.FindAsset(t, name) ?? throw new Problem("No " + t.Name + " named “" + name + "” is loaded right now.");
                }
                default:
                    throw new Problem("This value can't be changed here.");
            }
        }

        private static List<object> Floats(params float[] values) => values.Cast<object>().ToList();

        private static float[] Numbers(object json, int count)
        {
            if (!(json is List<object> list) || list.Count != count)
            {
                throw new Problem("Expected " + count + " numbers.");
            }
            return list.Select(x => (float)Convert.ToDouble(x, CultureInfo.InvariantCulture)).ToArray();
        }

        private static string ElementName(Type t)
        {
            if (t.IsArray)
            {
                return t.GetElementType().Name;
            }
            var args = t.IsGenericType ? t.GetGenericArguments() : Type.EmptyTypes;
            return args.Length == 1 ? args[0].Name : t.Name;
        }
    }
}
