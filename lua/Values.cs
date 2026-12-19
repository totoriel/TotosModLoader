using System;
using System.Reflection;
using MoonSharp.Interpreter;
using TotosModLoader.Scripting;

namespace TotosModLoader.Lua
{
    /// <summary>
    /// Lua values to C# ones and back, and reading or changing any field or property
    /// (private ones too). Doesn't need Unity: Unity's own types (vectors, colors) come
    /// in through <see cref="Extra"/>.
    /// </summary>
    internal static class Values
    {
        /// <summary>More conversions (Unity's types); null when it has nothing to say.</summary>
        public static Func<DynValue, Type, object> Extra;

        private const BindingFlags Everything =
            BindingFlags.Public | BindingFlags.NonPublic | BindingFlags.DeclaredOnly;

        public static DynValue ToLua(Script script, object value) =>
            value == null ? DynValue.Nil : DynValue.FromObject(script, value);

        /// <summary>A Lua value as a C# value of <paramref name="type"/>.</summary>
        public static object ToClr(DynValue value, Type type)
        {
            if (type.IsByRef)
            {
                type = type.GetElementType();
            }
            if (value == null || value.IsNil())
            {
                return type.IsValueType && Nullable.GetUnderlyingType(type) == null
                    ? Activator.CreateInstance(type)
                    : null;
            }
            type = Nullable.GetUnderlyingType(type) ?? type;
            if (value.Type == DataType.UserData && value.UserData.Object != null
                && type.IsInstanceOfType(value.UserData.Object))
            {
                return value.UserData.Object;
            }
            if (type.IsEnum)
            {
                if (value.Type == DataType.String)
                {
                    try
                    {
                        return Enum.Parse(type, value.String, true);
                    }
                    catch (ArgumentException)
                    {
                        throw new ScriptRuntimeException(
                            "“" + value.String + "” isn't one of " + type.Name + ": " + string.Join(", ", Enum.GetNames(type)) + ".");
                    }
                }
                if (value.Type == DataType.Number)
                {
                    return Enum.ToObject(type, (long)value.Number);
                }
            }
            if (value.Type == DataType.Function && typeof(Delegate).IsAssignableFrom(type)
                && type != typeof(Delegate) && type != typeof(MulticastDelegate))
            {
                return Delegates.Make(type, value.Function, "a function given to " + Types.Short(type));
            }
            if (Extra?.Invoke(value, type) is object converted)
            {
                return converted;
            }
            if (type == typeof(object))
            {
                return value.ToObject();
            }
            if (value.Type == DataType.Number && type.IsPrimitive)
            {
                return Convert.ChangeType(value.Number, type);
            }
            try
            {
                return value.ToObject(type);
            }
            catch (Exception)
            {
                throw new ScriptRuntimeException(
                    "Can't use " + Describe(value) + " as " + Types.Short(type) + ".");
            }
        }

        /// <summary>"a number", "the text “hi”", "a Vector2"… for messages.</summary>
        public static string Describe(DynValue value)
        {
            switch (value.Type)
            {
                case DataType.Nil:
                    return "nil";
                case DataType.Boolean:
                    return value.Boolean ? "true" : "false";
                case DataType.Number:
                    return "the number " + value.Number;
                case DataType.String:
                    return "the text “" + value.String + "”";
                case DataType.Table:
                    return "a table";
                case DataType.Function:
                case DataType.ClrFunction:
                    return "a function";
                case DataType.UserData:
                    return value.UserData.Object != null
                        ? "a " + Types.Short(value.UserData.Object.GetType())
                        : "a class";
                default:
                    return value.Type.ToString().ToLowerInvariant();
            }
        }

        // --- Any field or property, private ones too ---

        /// <summary>
        /// What get() and set() work on: an object, or a class (from class("…")) for its
        /// static members.
        /// </summary>
        public static (object Target, Type Type) Subject(DynValue value, string function)
        {
            if (value.Type == DataType.UserData)
            {
                var data = value.UserData;
                if (data.Object != null)
                {
                    return (data.Object, data.Object.GetType());
                }
                if (data.Descriptor?.Type != null)
                {
                    return (null, data.Descriptor.Type);
                }
            }
            throw new ScriptRuntimeException(
                function + "() needs a game object, component or class, not " + Describe(value) + ".");
        }

        public static MemberInfo Member(Type type, string name, bool isStatic)
        {
            var flags = Everything | (isStatic ? BindingFlags.Static : BindingFlags.Instance);
            for (var t = type; t != null; t = t.BaseType)
            {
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
            throw new ScriptRuntimeException(Types.Short(type) + " has no field or property called “" + name + "”.");
        }

        public static object Get(object target, Type type, string name)
        {
            var member = Member(type, name, target == null);
            try
            {
                return member is FieldInfo field ? field.GetValue(target) : ((PropertyInfo)member).GetValue(target, null);
            }
            catch (TargetInvocationException e)
            {
                throw new ScriptRuntimeException("Couldn't read " + name + ": " + (e.InnerException ?? e).Message);
            }
        }

        public static void Set(object target, Type type, string name, DynValue value)
        {
            var member = Member(type, name, target == null);
            try
            {
                if (member is FieldInfo field)
                {
                    field.SetValue(target, ToClr(value, field.FieldType));
                }
                else
                {
                    var property = (PropertyInfo)member;
                    if (!property.CanWrite)
                    {
                        throw new ScriptRuntimeException(name + " can only be read.");
                    }
                    property.SetValue(target, ToClr(value, property.PropertyType), null);
                }
            }
            catch (TargetInvocationException e)
            {
                throw new ScriptRuntimeException("Couldn't change " + name + ": " + (e.InnerException ?? e).Message);
            }
        }
    }
}
