using System;
using System.Collections.Generic;
using System.IO;
using System.Linq;
using System.Reflection;
using System.Text;

namespace TotosModLoader.Scripting
{
    /// <summary>
    /// A list of the game's classes and their members, for the launcher's editor to suggest
    /// (src-tauri/src/lua.rs reads it). Written to the profile's BepInEx/cache when a mod is
    /// tested with the live editor. Doesn't need Unity: the caller says what's a component.
    /// </summary>
    internal static class Symbols
    {
        public const int Format = 1;

        /// <summary>Assemblies worth suggesting from: the game's code and the Unity parts mods use.</summary>
        private static readonly string[] Wanted =
        {
            "Assembly-CSharp", "TeamCherry.", "PlayMaker", "UnityEngine.CoreModule", "UnityEngine.UI",
            "UnityEngine.UIModule", "UnityEngine.TextRenderingModule", "UnityEngine.Physics2DModule",
            "UnityEngine.PhysicsModule", "UnityEngine.AudioModule", "UnityEngine.AnimationModule",
            "UnityEngine.InputLegacyModule", "Unity.TextMeshPro",
        };

        public static bool Indexed(Assembly assembly)
        {
            string name = assembly.GetName().Name;
            return Wanted.Any(w => name.StartsWith(w, StringComparison.Ordinal));
        }

        /// <summary>Whether the file at <paramref name="path"/> was written for this game and runtime.</summary>
        public static bool UpToDate(string path, string game, string runtime)
        {
            try
            {
                using (var reader = new StreamReader(path))
                {
                    var head = new char[400];
                    int n = reader.Read(head, 0, head.Length);
                    string start = new string(head, 0, n);
                    return start.Contains("\"game\":" + Quote(game) + ",") && start.Contains("\"runtime\":" + Quote(runtime) + ",")
                        && start.Contains("\"version\":" + Format + ",");
                }
            }
            catch (Exception)
            {
                return false;
            }
        }

        /// <summary>
        /// Writes {"version", "game", "runtime", "types": [[name, full name, base class,
        /// 1 if a component, [members]]]}. A member is a kind letter, then its name and
        /// signature: m method, s static method, c constructor, p/P property (P static),
        /// f/F field, e event. For example "mTakeDamage(GameObject go, int amount): Void".
        /// </summary>
        public static void Write(string path, string game, string runtime, Func<Type, bool> isComponent)
        {
            var text = new StringBuilder(1 << 20);
            text.Append("{\"version\":").Append(Format)
                .Append(",\"game\":").Append(Quote(game))
                .Append(",\"runtime\":").Append(Quote(runtime))
                .Append(",\"types\":[");
            bool firstType = true;
            foreach (var assembly in AppDomain.CurrentDomain.GetAssemblies().Where(Indexed))
            {
                foreach (var type in TypesOf(assembly))
                {
                    if (type.Name.Contains('<') || type.IsGenericTypeDefinition || type.FullName == null)
                    {
                        continue;
                    }
                    string entry;
                    try
                    {
                        var one = new StringBuilder().Append('[')
                            .Append(Quote(type.Name)).Append(',')
                            .Append(Quote(type.FullName.Replace('+', '.'))).Append(',')
                            .Append(Quote(type.BaseType?.FullName?.Replace('+', '.') ?? "")).Append(',')
                            .Append(Safe(() => isComponent(type)) ? '1' : '0').Append(",[");
                        bool firstMember = true;
                        foreach (string member in Members(type))
                        {
                            one.Append(firstMember ? "" : ",").Append(Quote(member));
                            firstMember = false;
                        }
                        entry = one.Append("]]").ToString();
                    }
                    catch (Exception)
                    {
                        // One odd class doesn't spoil the list.
                        continue;
                    }
                    text.Append(firstType ? "" : ",").Append(entry);
                    firstType = false;
                }
            }
            text.Append("]}");
            Directory.CreateDirectory(Path.GetDirectoryName(path));
            string temporary = path + ".writing";
            File.WriteAllText(temporary, text.ToString(), new UTF8Encoding(false));
            if (File.Exists(path))
            {
                File.Delete(path);
            }
            File.Move(temporary, path);
        }

        public static IEnumerable<string> Members(Type type)
        {
            const BindingFlags declared = BindingFlags.Public | BindingFlags.NonPublic | BindingFlags.Instance
                | BindingFlags.Static | BindingFlags.DeclaredOnly;
            var list = new List<string>();
            foreach (var c in Safe(() => type.GetConstructors(BindingFlags.Public | BindingFlags.NonPublic | BindingFlags.Instance), new ConstructorInfo[0]))
            {
                list.Add("cnew(" + Parameters(c) + ")");
            }
            foreach (var m in Safe(() => type.GetMethods(declared), new MethodInfo[0]))
            {
                if (m.IsSpecialName || m.Name.Contains('<') || m.Name.Contains('.'))
                {
                    continue;
                }
                list.Add((m.IsStatic ? "s" : "m") + m.Name + "(" + Parameters(m) + "): " + Name(m.ReturnType));
            }
            foreach (var p in Safe(() => type.GetProperties(declared), new PropertyInfo[0]))
            {
                if (p.GetIndexParameters().Length > 0 || p.Name.Contains('.'))
                {
                    continue;
                }
                bool isStatic = (p.GetGetMethod(true) ?? p.GetSetMethod(true))?.IsStatic ?? false;
                list.Add((isStatic ? "P" : "p") + p.Name + ": " + Name(p.PropertyType));
            }
            foreach (var f in Safe(() => type.GetFields(declared), new FieldInfo[0]))
            {
                if (f.Name.Contains('<') || f.IsSpecialName)
                {
                    continue;
                }
                list.Add((f.IsStatic ? "F" : "f") + f.Name + ": " + Name(f.FieldType));
            }
            foreach (var e in Safe(() => type.GetEvents(declared), new EventInfo[0]))
            {
                list.Add("e" + e.Name + ": " + Name(e.EventHandlerType));
            }
            return list;
        }

        private static string Parameters(MethodBase method) =>
            string.Join(", ", Safe(() => method.GetParameters(), new ParameterInfo[0])
                .Select(p => (p.ParameterType.IsByRef ? (p.IsOut ? "out " : "ref ") : "") + Name(p.ParameterType) + " " + p.Name));

        private static string Name(Type type)
        {
            if (type.IsByRef)
            {
                type = type.GetElementType();
            }
            return Types.Short(type);
        }

        private static IEnumerable<Type> TypesOf(Assembly assembly)
        {
            try
            {
                return assembly.GetTypes();
            }
            catch (ReflectionTypeLoadException e)
            {
                return e.Types.Where(t => t != null);
            }
            catch (Exception)
            {
                return Enumerable.Empty<Type>();
            }
        }

        private static T Safe<T>(Func<T> get, T otherwise = default)
        {
            try
            {
                return get();
            }
            catch (Exception)
            {
                return otherwise;
            }
        }

        private static string Quote(string text)
        {
            var sb = new StringBuilder(text.Length + 2).Append('"');
            foreach (char c in text)
            {
                switch (c)
                {
                    case '"':
                        sb.Append("\\\"");
                        break;
                    case '\\':
                        sb.Append("\\\\");
                        break;
                    default:
                        if (c < 0x20)
                        {
                            sb.Append("\\u").Append(((int)c).ToString("x4"));
                        }
                        else
                        {
                            sb.Append(c);
                        }
                        break;
                }
            }
            return sb.Append('"').ToString();
        }
    }
}
