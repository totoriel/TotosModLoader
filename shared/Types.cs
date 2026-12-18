using System;
using System.Collections.Generic;
using System.Linq;
using System.Reflection;

namespace TotosModLoader.Scripting
{
    /// <summary>
    /// A mistake in a script, to tell the modder as is. Each runtime shows it as its own
    /// language's error, at the line that caused it.
    /// </summary>
    internal sealed class ScriptProblem : Exception
    {
        public ScriptProblem(string message)
            : base(message)
        {
        }
    }

    /// <summary>The game's classes (and Unity's), found by name. Shared by the Lua and Python runtimes; doesn't need Unity.</summary>
    internal static class Types
    {
        private static readonly Dictionary<string, Type> Cache = new Dictionary<string, Type>();

        /// <summary>
        /// A class by full name ("UnityEngine.UI.Text") or short name ("HeroController"),
        /// preferring the game's own code. Throws a message for the script if there's none.
        /// </summary>
        public static Type Find(string name)
        {
            if (string.IsNullOrWhiteSpace(name))
            {
                throw new ScriptProblem("Give a class name, like \"HeroController\".");
            }
            name = name.Trim();
            lock (Cache)
            {
                if (Cache.TryGetValue(name, out var cached))
                {
                    return cached;
                }
            }
            var found = Search(name)
                ?? throw new ScriptProblem("There's no class called “" + name + "” in the game.");
            lock (Cache)
            {
                Cache[name] = found;
            }
            return found;
        }

        private static Type Search(string name)
        {
            var assemblies = AppDomain.CurrentDomain.GetAssemblies()
                .OrderBy(a => a.GetName().Name == "Assembly-CSharp" ? 0 : 1)
                .ToList();
            foreach (var assembly in assemblies)
            {
                var type = SafeGet(assembly, name) ?? SafeGet(assembly, Nested(name));
                if (type != null)
                {
                    return type;
                }
            }
            if (name.Contains('.'))
            {
                return null;
            }
            // A short name: the first public class with it, the game's own first.
            foreach (var assembly in assemblies)
            {
                foreach (var type in SafeTypes(assembly))
                {
                    if (type.Name == name && !type.IsGenericTypeDefinition)
                    {
                        return type;
                    }
                }
            }
            return null;
        }

        /// <summary>"A.B.C" as a nested class "A.B+C", how .NET names those.</summary>
        private static string Nested(string name)
        {
            int dot = name.LastIndexOf('.');
            return dot < 0 ? name : name.Substring(0, dot) + "+" + name.Substring(dot + 1);
        }

        private static Type SafeGet(Assembly assembly, string name)
        {
            try
            {
                return assembly.GetType(name, false);
            }
            catch (Exception)
            {
                return null;
            }
        }

        private static IEnumerable<Type> SafeTypes(Assembly assembly)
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

        /// <summary>A short name for messages: "HeroController", "List&lt;Int32&gt;".</summary>
        public static string Short(Type type)
        {
            if (!type.IsGenericType)
            {
                return type.Name;
            }
            // A class inside a generic class is generic too, without a `n in its own name.
            int tick = type.Name.IndexOf('`');
            string name = tick >= 0 ? type.Name.Substring(0, tick) : type.Name;
            return name + "<" + string.Join(", ", type.GetGenericArguments().Select(Short)) + ">";
        }
    }
}
