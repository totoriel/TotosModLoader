using System;
using System.Collections;
using System.Collections.Generic;
using System.Linq;
using IronPython.Runtime;
using IronPython.Runtime.Types;
using Microsoft.Scripting.Hosting;
using TotosModLoader.Scripting;

namespace TotosModLoader.Python
{
    /// <summary>
    /// Values as the console shows them: Python's own as Python writes them (42, 'hi',
    /// [1, 2]), the game's by name and class: Hornet (HeroController).
    /// </summary>
    internal static class PyShow
    {
        private const int Most = 20;

        public static string Value(ObjectOperations ops, object value, int depth = 0)
        {
            switch (value)
            {
                case null:
                    return "None";
                case bool b:
                    return b ? "True" : "False";
                case PythonType type:
                    return ops.Format(type);
                case Type type:
                    return "class " + type.FullName;
                case PythonList list:
                    return depth > 1 ? "[…]" : "[" + Items(ops, list, depth) + "]";
                case PythonTuple tuple:
                    return depth > 1 ? "(…)" : "(" + Items(ops, tuple, depth) + (tuple.Count == 1 ? ",)" : ")");
                case PythonDictionary dict:
                    return depth > 1 ? "{…}" : "{" + string.Join(", ", dict.Take(Most + 1).Select((pair, i) =>
                        i == Most ? "…" : Value(ops, pair.Key, depth + 1) + ": " + Value(ops, pair.Value, depth + 1))) + "}";
            }
            var kind = value.GetType();
            if (IsPython(kind) || kind.IsPrimitive || value is string || value is decimal || value is System.Numerics.BigInteger)
            {
                return ops.Format(value);
            }
            if (value is IList clrList && depth <= 1)
            {
                return "[" + Items(ops, clrList.Cast<object>(), depth) + "] (" + Types.Short(kind) + ")";
            }
            return Clr(value);
        }

        private static string Items(ObjectOperations ops, IEnumerable<object> items, int depth) =>
            string.Join(", ", items.Take(Most + 1).Select((v, i) => i == Most ? "…" : Value(ops, v, depth + 1)));

        private static bool IsPython(Type type)
        {
            string assembly = type.Assembly.GetName().Name;
            return assembly.StartsWith("IronPython", StringComparison.Ordinal)
                || assembly.StartsWith("Microsoft.Scripting", StringComparison.Ordinal)
                || assembly == "Microsoft.Dynamic";
        }

        /// <summary>One of the game's objects: its own text, then its class when that doesn't say it.</summary>
        private static string Clr(object value)
        {
            string text;
            try
            {
                text = value.ToString();
            }
            catch (Exception)
            {
                text = "?";
            }
            var type = value.GetType();
            string kind = Types.Short(type);
            if (text == type.FullName || text == kind)
            {
                return kind;
            }
            // Unity's objects already say what they are: "Hud (UnityEngine.GameObject)".
            return text.EndsWith("(" + type.FullName + ")", StringComparison.Ordinal) ? text : text + " (" + kind + ")";
        }
    }
}
