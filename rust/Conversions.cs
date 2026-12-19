using System;
using System.Collections;
using System.Collections.Generic;
using System.Linq;
using System.Reflection;
using TotosModLoader.Scripting;

namespace TotosModLoader.Rust
{
    /// <summary>
    /// Values from a mod as what C# expects: a number for an int, a float or an enum, text
    /// for an enum or a class, a list for an array, a function for a delegate. Doesn't
    /// need Unity.
    /// </summary>
    internal sealed class Conversions
    {
        /// <summary>Makes a delegate of a type that calls one of the mod's functions.</summary>
        private readonly Func<Callback, Type, Delegate> makeDelegate;

        public Conversions(Func<Callback, Type, Delegate> makeDelegate) => this.makeDelegate = makeDelegate;

        /// <summary>The value as <paramref name="type"/>; throws WireProblem when it can't be one.</summary>
        public object To(object value, Type type) => TryTo(value, type, out object result, out _)
            ? result
            : throw new WireProblem("Can't use " + Describe(value) + " as " + Types.Short(type) + ".");

        /// <summary>
        /// The value as <paramref name="type"/>, and how well it fits (3 exactly that
        /// type, 2 a kind of it, 1 converted), for choosing between overloads.
        /// </summary>
        public bool TryTo(object value, Type type, out object result, out int fit)
        {
            result = null;
            fit = 0;
            if (type.IsByRef)
            {
                type = type.GetElementType();
            }
            var nullable = Nullable.GetUnderlyingType(type);
            if (value == null)
            {
                fit = 2;
                if (type.IsValueType && nullable == null)
                {
                    return false;
                }
                return true;
            }
            if (type == typeof(object))
            {
                fit = 1;
                result = Plain(value);
                return true;
            }
            if (value.GetType() == type)
            {
                fit = 3;
                result = value;
                return true;
            }
            if (type.IsInstanceOfType(value))
            {
                fit = 2;
                result = value;
                return true;
            }
            var target = nullable ?? type;
            fit = 1;
            try
            {
                switch (value)
                {
                    case long l:
                        if (target.IsEnum)
                        {
                            result = Enum.ToObject(target, l);
                            return true;
                        }
                        if (IsNumber(target))
                        {
                            result = Convert.ChangeType(l, target);
                            return true;
                        }
                        break;
                    case double d:
                        if (target == typeof(float) || target == typeof(double) || target == typeof(decimal))
                        {
                            result = Convert.ChangeType(d, target);
                            return true;
                        }
                        if (IsNumber(target) && Math.Floor(d) == d)
                        {
                            result = Convert.ChangeType(d, target);
                            return true;
                        }
                        break;
                    case string s:
                        if (target.IsEnum)
                        {
                            result = Enum.Parse(target, s, true);
                            return true;
                        }
                        if (target == typeof(char) && s.Length == 1)
                        {
                            result = s[0];
                            return true;
                        }
                        if (target == typeof(Type))
                        {
                            result = Types.Find(s);
                            return true;
                        }
                        break;
                    case ClassRef c:
                        if (target.IsAssignableFrom(typeof(Type)))
                        {
                            result = c.Type;
                            return true;
                        }
                        break;
                    case Callback f:
                        if (typeof(Delegate).IsAssignableFrom(target) && target != typeof(Delegate) && target != typeof(MulticastDelegate))
                        {
                            result = makeDelegate(f, target);
                            return true;
                        }
                        break;
                    case WireList list:
                        return TryList(list, target, out result);
                }
            }
            catch (Exception e) when (e is OverflowException || e is ArgumentException || e is InvalidCastException || e is FormatException || e is ScriptProblem)
            {
                return false;
            }
            // Unity's own conversions: Vector2 to Vector3, Color to Color32…
            var conversion = Operator(value.GetType(), target);
            if (conversion != null)
            {
                result = conversion.Invoke(null, new[] { value });
                return true;
            }
            return false;
        }

        private bool TryList(WireList list, Type target, out object result)
        {
            result = null;
            Type element = null;
            if (target.IsArray)
            {
                element = target.GetElementType();
            }
            else if (target.IsGenericType)
            {
                var definition = target.GetGenericTypeDefinition();
                if (definition == typeof(List<>) || definition == typeof(IList<>) || definition == typeof(ICollection<>)
                    || definition == typeof(IEnumerable<>) || definition == typeof(IReadOnlyList<>) || definition == typeof(IReadOnlyCollection<>))
                {
                    element = target.GetGenericArguments()[0];
                }
            }
            else if (target == typeof(IList) || target == typeof(IEnumerable) || target == typeof(ICollection))
            {
                element = typeof(object);
            }
            if (element == null)
            {
                return false;
            }
            var items = list.Items.Select(item => To(item, element)).ToArray();
            if (target.IsArray)
            {
                var array = Array.CreateInstance(element, items.Length);
                for (int i = 0; i < items.Length; i++)
                {
                    array.SetValue(items[i], i);
                }
                result = array;
            }
            else
            {
                var made = (IList)Activator.CreateInstance(typeof(List<>).MakeGenericType(element));
                foreach (var item in items)
                {
                    made.Add(item);
                }
                result = made;
            }
            return true;
        }

        /// <summary>A value where C# takes any object: whole numbers as int when they fit, fractions as float (as Unity mostly uses).</summary>
        private object Plain(object value)
        {
            switch (value)
            {
                case long l when l >= int.MinValue && l <= int.MaxValue:
                    return (int)l;
                case double d:
                    return (float)d;
                case ClassRef c:
                    return c.Type;
                case WireList list:
                    return list.Items.Select(Plain).ToArray();
                default:
                    return value;
            }
        }

        private static bool IsNumber(Type type) =>
            type == typeof(int) || type == typeof(long) || type == typeof(float) || type == typeof(double)
            || type == typeof(short) || type == typeof(byte) || type == typeof(uint) || type == typeof(ulong)
            || type == typeof(ushort) || type == typeof(sbyte) || type == typeof(decimal);

        private static readonly Dictionary<(Type, Type), MethodInfo> Operators = new Dictionary<(Type, Type), MethodInfo>();

        private static MethodInfo Operator(Type from, Type to)
        {
            lock (Operators)
            {
                if (Operators.TryGetValue((from, to), out var known))
                {
                    return known;
                }
                var found = new[] { to, from }
                    .SelectMany(t => t.GetMethods(BindingFlags.Public | BindingFlags.Static))
                    .FirstOrDefault(m => (m.Name == "op_Implicit" || m.Name == "op_Explicit")
                        && m.ReturnType == to
                        && m.GetParameters().Length == 1
                        && m.GetParameters()[0].ParameterType.IsAssignableFrom(from));
                Operators[(from, to)] = found;
                return found;
            }
        }

        /// <summary>A value in a few words, for messages.</summary>
        public static string Describe(object value)
        {
            switch (value)
            {
                case null:
                    return "null";
                case string s:
                    return "text \"" + (s.Length > 40 ? s.Substring(0, 40) + "…" : s) + "\"";
                case long l:
                    return "the number " + l;
                case double d:
                    return "the number " + d.ToString(System.Globalization.CultureInfo.InvariantCulture);
                case bool b:
                    return b ? "true" : "false";
                case ClassRef c:
                    return "the class " + Types.Short(c.Type);
                case Callback _:
                    return "a function";
                case WireList list:
                    return "a list of " + list.Items.Length;
                default:
                    return "a " + Types.Short(value.GetType());
            }
        }
    }
}
