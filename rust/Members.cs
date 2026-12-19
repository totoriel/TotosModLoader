using System;
using System.Collections;
using System.Collections.Generic;
using System.Linq;
using System.Reflection;
using TotosModLoader.Scripting;

namespace TotosModLoader.Rust
{
    /// <summary>
    /// Fields, properties and methods by name, private ones too, on an object's class or
    /// the ones it comes from: what Obj::get, set and call do. Doesn't need Unity.
    /// </summary>
    internal static class Members
    {
        private const BindingFlags Declared = BindingFlags.Public | BindingFlags.NonPublic | BindingFlags.Instance
            | BindingFlags.Static | BindingFlags.DeclaredOnly;

        private static readonly Dictionary<(Type, string), MemberInfo> Values = new Dictionary<(Type, string), MemberInfo>();
        private static readonly Dictionary<(Type, string), MethodBase[]> Methods = new Dictionary<(Type, string), MethodBase[]>();

        /// <summary>A field or property (not an indexer) by name, nearest class first; null if none.</summary>
        private static MemberInfo Value(Type type, string name)
        {
            lock (Values)
            {
                if (Values.TryGetValue((type, name), out var known))
                {
                    return known;
                }
                MemberInfo found = null;
                for (var t = type; t != null && found == null; t = t.BaseType)
                {
                    found = (MemberInfo)t.GetField(name, Declared)
                        ?? t.GetProperties(Declared).FirstOrDefault(p => p.Name == name && p.GetIndexParameters().Length == 0);
                }
                Values[(type, name)] = found;
                return found;
            }
        }

        /// <summary>The methods called <paramref name="name"/> (nearest class's version of each).</summary>
        private static MethodBase[] MethodsNamed(Type type, string name)
        {
            lock (Methods)
            {
                if (Methods.TryGetValue((type, name), out var known))
                {
                    return known;
                }
                var seen = new HashSet<string>();
                var list = new List<MethodBase>();
                for (var t = type; t != null; t = t.BaseType)
                {
                    foreach (var method in t.GetMethods(Declared))
                    {
                        if (method.Name == name && !method.IsGenericMethodDefinition
                            && seen.Add(string.Join(",", method.GetParameters().Select(p => p.ParameterType.FullName))))
                        {
                            list.Add(method);
                        }
                    }
                }
                var array = list.ToArray();
                Methods[(type, name)] = array;
                return array;
            }
        }

        private static bool IsStatic(MemberInfo member) =>
            member is FieldInfo f ? f.IsStatic
            : member is PropertyInfo p ? (p.GetGetMethod(true) ?? p.GetSetMethod(true)).IsStatic
            : member is MethodBase m && m.IsStatic;

        public static object Get(object target, Type type, string name)
        {
            var member = Value(type, name);
            if (member == null)
            {
                throw Missing(type, name, MethodsNamed(type, name).Length > 0
                    ? Types.Short(type) + "." + name + " is a method: call it with .call(\"" + name + "\", …)."
                    : null);
            }
            CheckStatic(target, type, member);
            try
            {
                if (member is FieldInfo field)
                {
                    return field.GetValue(field.IsStatic ? null : target);
                }
                var property = (PropertyInfo)member;
                var getter = property.GetGetMethod(true);
                if (getter == null)
                {
                    throw new WireProblem(Types.Short(type) + "." + name + " can only be changed, not read.");
                }
                return getter.Invoke(getter.IsStatic ? null : target, null);
            }
            catch (TargetInvocationException e)
            {
                throw new WireProblem("Reading " + Types.Short(type) + "." + name + " failed: " + Inner(e));
            }
        }

        public static void Set(object target, Type type, string name, object value, Conversions convert)
        {
            var member = Value(type, name);
            if (member == null)
            {
                throw Missing(type, name, null);
            }
            CheckStatic(target, type, member);
            try
            {
                if (member is FieldInfo field)
                {
                    if (field.IsLiteral)
                    {
                        throw new WireProblem(Types.Short(type) + "." + name + " is a constant.");
                    }
                    field.SetValue(field.IsStatic ? null : target, convert.To(value, field.FieldType));
                    return;
                }
                var property = (PropertyInfo)member;
                var setter = property.GetSetMethod(true);
                if (setter == null)
                {
                    throw new WireProblem(Types.Short(type) + "." + name + " can only be read.");
                }
                setter.Invoke(setter.IsStatic ? null : target, new[] { convert.To(value, property.PropertyType) });
            }
            catch (TargetInvocationException e)
            {
                throw new WireProblem("Changing " + Types.Short(type) + "." + name + " failed: " + Inner(e));
            }
        }

        /// <summary>
        /// Calls the method that best fits the arguments. With ref or out parameters, gives
        /// a list: the result, then their values.
        /// </summary>
        public static object Call(object target, Type type, string name, object[] args, Conversions convert)
        {
            var methods = MethodsNamed(type, name)
                .Where(m => target != null || m.IsStatic)
                .ToArray();
            if (methods.Length == 0)
            {
                bool instanceOnly = target == null && MethodsNamed(type, name).Length > 0;
                throw Missing(type, name, instanceOnly
                    ? Types.Short(type) + "." + name + " isn't static: call it on one of its objects."
                    : Value(type, name) != null
                        ? Types.Short(type) + "." + name + " is a field or property: use .get(\"" + name + "\")."
                        : null, methodsOnly: true);
            }
            var (method, values) = Choose(methods, args, convert, type, name);
            object result;
            try
            {
                result = method.Invoke(method.IsStatic ? null : target, values);
            }
            catch (TargetInvocationException e)
            {
                throw new WireProblem(Types.Short(type) + "." + name + "() failed: " + Inner(e));
            }
            var parameters = method.GetParameters();
            if (parameters.Any(p => p.ParameterType.IsByRef))
            {
                var all = new List<object> { result };
                for (int i = 0; i < parameters.Length; i++)
                {
                    if (parameters[i].ParameterType.IsByRef)
                    {
                        all.Add(values[i]);
                    }
                }
                return new WireList(all.ToArray());
            }
            return result;
        }

        /// <summary>A new object, from the constructor that best fits the arguments.</summary>
        public static object New(Type type, object[] args, Conversions convert)
        {
            if (type.IsAbstract)
            {
                throw new WireProblem(Types.Short(type) + " can't be made (it's abstract" + (type.IsSealed ? ", or static" : "") + ").");
            }
            if (type.IsValueType && args.Length == 0)
            {
                return Activator.CreateInstance(type);
            }
            var constructors = type.GetConstructors(BindingFlags.Public | BindingFlags.NonPublic | BindingFlags.Instance);
            if (constructors.Length == 0)
            {
                throw new WireProblem(Types.Short(type) + " has no constructor to make one with.");
            }
            var (constructor, values) = Choose(constructors, args, convert, type, "new");
            try
            {
                return ((ConstructorInfo)constructor).Invoke(values);
            }
            catch (TargetInvocationException e)
            {
                throw new WireProblem("Making a " + Types.Short(type) + " failed: " + Inner(e));
            }
        }

        private static (MethodBase, object[]) Choose(MethodBase[] methods, object[] args, Conversions convert, Type type, string name)
        {
            MethodBase best = null;
            object[] bestValues = null;
            int bestFit = -1;
            foreach (var method in methods)
            {
                if (Fit(method.GetParameters(), args, convert, out var values, out int fit) && fit > bestFit)
                {
                    best = method;
                    bestValues = values;
                    bestFit = fit;
                }
            }
            if (best != null)
            {
                return (best, bestValues);
            }
            var ways = methods
                .Select(m => name + "(" + string.Join(", ", m.GetParameters().Select(p => Types.Short(p.ParameterType) + " " + p.Name)) + ")")
                .Distinct()
                .ToList();
            throw new WireProblem("Couldn't call " + Types.Short(type) + "." + name + " with ("
                + string.Join(", ", args.Select(Conversions.Describe)) + "). It takes " + string.Join(" or ", ways) + ".");
        }

        /// <summary>The arguments as the parameters' types (filling in optional ones and params arrays).</summary>
        private static bool Fit(ParameterInfo[] parameters, object[] args, Conversions convert, out object[] values, out int fit)
        {
            values = new object[parameters.Length];
            fit = 0;
            bool hasParams = parameters.Length > 0 && parameters[parameters.Length - 1].IsDefined(typeof(ParamArrayAttribute), false);
            int fixedCount = hasParams ? parameters.Length - 1 : parameters.Length;
            if (args.Length > parameters.Length && !hasParams)
            {
                return false;
            }
            for (int i = 0; i < fixedCount; i++)
            {
                if (i < args.Length)
                {
                    if (!convert.TryTo(args[i], parameters[i].ParameterType, out values[i], out int f))
                    {
                        // An out parameter the mod left as null gets its default.
                        if (!(args[i] == null && parameters[i].IsOut))
                        {
                            return false;
                        }
                        values[i] = Default(parameters[i].ParameterType.GetElementType());
                    }
                    fit += f;
                }
                else if (parameters[i].IsOptional)
                {
                    values[i] = parameters[i].HasDefaultValue && parameters[i].DefaultValue != DBNull.Value
                        ? parameters[i].DefaultValue
                        : Default(parameters[i].ParameterType);
                }
                else if (parameters[i].IsOut)
                {
                    values[i] = Default(parameters[i].ParameterType.GetElementType());
                }
                else
                {
                    return false;
                }
            }
            if (hasParams)
            {
                var last = parameters[parameters.Length - 1];
                var element = last.ParameterType.GetElementType();
                // Already an array of the right kind?
                if (args.Length == parameters.Length && convert.TryTo(args[args.Length - 1], last.ParameterType, out object whole, out int f))
                {
                    values[values.Length - 1] = whole;
                    fit += f;
                    return true;
                }
                int extra = Math.Max(0, args.Length - fixedCount);
                var array = Array.CreateInstance(element, extra);
                for (int i = 0; i < extra; i++)
                {
                    if (!convert.TryTo(args[fixedCount + i], element, out object item, out int g))
                    {
                        return false;
                    }
                    array.SetValue(item, i);
                    fit += g;
                }
                values[values.Length - 1] = array;
            }
            return true;
        }

        private static object Default(Type type) => type != null && type.IsValueType ? Activator.CreateInstance(type) : null;

        // --- Arrays, lists and dictionaries ---

        public static object Index(object target, object key, Conversions convert)
        {
            switch (target)
            {
                case string s:
                    return s[Position(key, s.Length)].ToString();
                case Array array when array.Rank == 1:
                    return array.GetValue(Position(key, array.Length));
                case IList list when !(key is string):
                    return list[Position(key, list.Count)];
            }
            var indexer = Indexer(target.GetType());
            try
            {
                return indexer.GetValue(target, new[] { convert.To(key, indexer.GetIndexParameters()[0].ParameterType) });
            }
            catch (TargetInvocationException e)
            {
                throw new WireProblem("No item " + Conversions.Describe(key) + ": " + Inner(e));
            }
        }

        public static void SetIndex(object target, object key, object value, Conversions convert)
        {
            switch (target)
            {
                case Array array when array.Rank == 1:
                    array.SetValue(convert.To(value, array.GetType().GetElementType()), Position(key, array.Length));
                    return;
            }
            var indexer = Indexer(target.GetType());
            if (indexer.GetSetMethod(true) == null)
            {
                throw new WireProblem("The items of a " + Types.Short(target.GetType()) + " can only be read.");
            }
            try
            {
                indexer.SetValue(target, convert.To(value, indexer.PropertyType),
                    new[] { convert.To(key, indexer.GetIndexParameters()[0].ParameterType) });
            }
            catch (TargetInvocationException e)
            {
                throw new WireProblem("Couldn't change item " + Conversions.Describe(key) + ": " + Inner(e));
            }
        }

        public static int Count(object target)
        {
            switch (target)
            {
                case string s:
                    return s.Length;
                case Array array:
                    return array.Length;
                case ICollection collection:
                    return collection.Count;
            }
            var count = Value(target.GetType(), "Count") ?? Value(target.GetType(), "Length");
            if (count is PropertyInfo p && (p.PropertyType == typeof(int)))
            {
                return (int)p.GetValue(target, null);
            }
            throw new WireProblem("A " + Types.Short(target.GetType()) + " has no length.");
        }

        public static object[] Items(object target)
        {
            if (!(target is IEnumerable enumerable) || target is string)
            {
                throw new WireProblem("A " + Types.Short(target.GetType()) + " has no items to go through.");
            }
            var items = new List<object>();
            foreach (var item in enumerable)
            {
                items.Add(item);
                if (items.Count >= 1000000)
                {
                    break;
                }
            }
            return items.ToArray();
        }

        private static int Position(object key, int length)
        {
            if (!(key is long l))
            {
                throw new WireProblem("A position is a whole number, not " + Conversions.Describe(key) + ".");
            }
            if (l < 0 || l >= length)
            {
                throw new WireProblem("No item " + l + ": there are " + length + ".");
            }
            return (int)l;
        }

        private static PropertyInfo Indexer(Type type)
        {
            for (var t = type; t != null; t = t.BaseType)
            {
                var found = t.GetProperties(Declared).FirstOrDefault(p => p.GetIndexParameters().Length == 1);
                if (found != null)
                {
                    return found;
                }
            }
            throw new WireProblem("A " + Types.Short(type) + " has no items to get by position or key.");
        }

        // --- Messages ---

        private static void CheckStatic(object target, Type type, MemberInfo member)
        {
            if (target == null && !IsStatic(member))
            {
                throw new WireProblem(Types.Short(type) + "." + member.Name + " isn't static: get it from one of its objects.");
            }
        }

        private static WireProblem Missing(Type type, string name, string why, bool methodsOnly = false)
        {
            if (why != null)
            {
                return new WireProblem(why);
            }
            string kind = methodsOnly ? "method" : "field or property";
            // A wrong capital is the usual mistake.
            string close = null;
            for (var t = type; t != null && close == null; t = t.BaseType)
            {
                close = t.GetMembers(Declared)
                    .Select(m => m.Name)
                    .FirstOrDefault(n => string.Equals(n, name, StringComparison.OrdinalIgnoreCase) && n != name);
            }
            return new WireProblem(Types.Short(type) + " has no " + kind + " called “" + name + "”."
                + (close != null ? " Did you mean “" + close + "”?" : ""));
        }

        public static string Inner(Exception e)
        {
            while ((e is TargetInvocationException || e is AggregateException) && e.InnerException != null)
            {
                e = e.InnerException;
            }
            return e.GetType().Name + ": " + e.Message;
        }
    }
}
