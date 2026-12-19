using System;
using System.Collections;
using System.Linq;
using System.Reflection;
using Microsoft.Scripting.Hosting;
using TotosModLoader.Scripting;

namespace TotosModLoader.Python
{
    /// <summary>
    /// private(obj).name in Python: fields, properties and methods by name, private ones
    /// too, on the object's class or the ones it comes from. Doesn't need Unity (for tests).
    /// </summary>
    internal static class PyMembers
    {
        private const BindingFlags Everything = BindingFlags.Public | BindingFlags.NonPublic | BindingFlags.FlattenHierarchy;

        public static bool IsMethod(Type type, string name) =>
            type.GetMethods(Everything | BindingFlags.Instance | BindingFlags.Static).Any(m => m.Name == name)
            && Field(type, name) == null;

        public static object Get(object target, Type type, string name)
        {
            var member = Member(type, name);
            try
            {
                return member is FieldInfo field ? field.GetValue(target) : ((PropertyInfo)member).GetValue(target, null);
            }
            catch (TargetInvocationException e)
            {
                throw new InvalidOperationException("Couldn't read " + name + ": " + (e.InnerException ?? e).Message);
            }
        }

        public static void Set(ObjectOperations ops, object target, Type type, string name, object value)
        {
            var member = Member(type, name);
            try
            {
                if (member is FieldInfo field)
                {
                    field.SetValue(target, PythonHookFunction.Convert(ops, value, field.FieldType));
                    return;
                }
                var property = (PropertyInfo)member;
                var setter = property.GetSetMethod(true);
                if (setter == null)
                {
                    throw new InvalidOperationException(name + " can only be read.");
                }
                setter.Invoke(target, new[] { PythonHookFunction.Convert(ops, value, property.PropertyType) });
            }
            catch (TargetInvocationException e)
            {
                throw new InvalidOperationException("Couldn't change " + name + ": " + (e.InnerException ?? e).Message);
            }
        }

        public static object Call(ObjectOperations ops, object target, Type type, string name, IList args)
        {
            var flags = Everything | (target == null ? BindingFlags.Static : BindingFlags.Instance | BindingFlags.Static);
            var candidates = type.GetMethods(flags).Where(m => m.Name == name && m.GetParameters().Length == args.Count && !m.IsGenericMethodDefinition);
            foreach (var method in candidates)
            {
                object[] values;
                try
                {
                    var parameters = method.GetParameters();
                    values = args.Cast<object>().Select((v, i) => PythonHookFunction.Convert(ops, v, parameters[i].ParameterType)).ToArray();
                }
                catch (Exception)
                {
                    continue;
                }
                try
                {
                    return method.Invoke(method.IsStatic ? null : target, values);
                }
                catch (TargetInvocationException e)
                {
                    throw new InvalidOperationException(name + "() failed: " + (e.InnerException ?? e).Message);
                }
            }
            var ways = type.GetMethods(flags).Where(m => m.Name == name)
                .Select(m => name + "(" + string.Join(", ", m.GetParameters().Select(p => Types.Short(p.ParameterType) + " " + p.Name)) + ")")
                .Distinct().ToList();
            throw new ArgumentException("Couldn't call " + name + " with those values. It takes " + string.Join(" or ", ways) + ".");
        }

        private static FieldInfo Field(Type type, string name)
        {
            for (var t = type; t != null; t = t.BaseType)
            {
                var field = t.GetField(name, Everything | BindingFlags.Instance | BindingFlags.Static | BindingFlags.DeclaredOnly);
                if (field != null)
                {
                    return field;
                }
            }
            return null;
        }

        private static MemberInfo Member(Type type, string name)
        {
            for (var t = type; t != null; t = t.BaseType)
            {
                var flags = Everything | BindingFlags.Instance | BindingFlags.Static | BindingFlags.DeclaredOnly;
                var field = t.GetField(name, flags);
                if (field != null)
                {
                    return field;
                }
                var property = t.GetProperty(name, flags);
                if (property != null && property.GetIndexParameters().Length == 0)
                {
                    return property;
                }
            }
            throw new ArgumentException(Types.Short(type) + " has no field, property or method called “" + name + "”.");
        }
    }
}
