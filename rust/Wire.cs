using System;
using System.Collections.Generic;
using System.IO;
using System.Text;

namespace TotosModLoader.Rust
{
    /// <summary>
    /// How values travel between a mod and the game: a tag byte, then the value. Keep in
    /// step with rust/toto/src/value.rs. Doesn't need Unity (Unity's structs go through
    /// <see cref="IStructs"/>).
    /// </summary>
    internal static class Tag
    {
        public const byte Null = 0, Bool = 1, Int = 2, Float = 3, Str = 4, Obj = 5, Class = 6,
            Vec2 = 7, Vec3 = 8, Vec4 = 9, Color = 10, Quat = 11, Rect = 12, List = 13, Bytes = 14, Func = 15;

        /// <summary>How many floats each of Unity's structs has.</summary>
        public static int Floats(byte tag) => tag == Vec2 ? 2 : tag == Vec3 ? 3 : 4;
    }

    /// <summary>A class, for its static members (Rust's Class).</summary>
    internal sealed class ClassRef
    {
        public readonly Type Type;

        public ClassRef(Type type) => Type = type;
    }

    /// <summary>One of the mod's functions, by number (Rust's Func).</summary>
    internal sealed class Callback
    {
        public readonly int Id;

        public Callback(int id) => Id = id;
    }

    /// <summary>Several values from the mod (Rust's Value::List), before they become an array or list.</summary>
    internal sealed class WireList
    {
        public readonly object[] Items;

        public WireList(object[] items) => Items = items;
    }

    /// <summary>Unity's small structs as floats, and which of Unity's objects are destroyed.</summary>
    internal interface IStructs
    {
        bool TryWrite(object value, out byte tag, out float[] floats);
        object Read(byte tag, float[] floats);

        /// <summary>A destroyed object of Unity's: the mod sees null.</summary>
        bool IsDestroyed(object value);
    }

    /// <summary>A value the mod sent that the game can't read, or can't use.</summary>
    internal sealed class WireProblem : Exception
    {
        public WireProblem(string message) : base(message) { }
    }

    internal sealed class WireReader
    {
        private readonly byte[] bytes;
        private readonly Handles handles;
        private readonly IStructs structs;
        private int at;

        public WireReader(byte[] bytes, Handles handles, IStructs structs)
        {
            this.bytes = bytes;
            this.handles = handles;
            this.structs = structs;
        }

        private void Need(int n)
        {
            if (n < 0 || at + n > bytes.Length)
            {
                throw new WireProblem("The mod sent a damaged value.");
            }
        }

        private byte U8()
        {
            Need(1);
            return bytes[at++];
        }

        private int U32()
        {
            Need(4);
            int value = BitConverter.ToInt32(bytes, at);
            at += 4;
            return value;
        }

        /// <summary>A list of values (a count, then each).</summary>
        public object[] List()
        {
            if (bytes.Length == 0)
            {
                return new object[0];
            }
            int count = U32();
            if (count < 0 || count > bytes.Length)
            {
                throw new WireProblem("The mod sent a damaged value.");
            }
            var items = new object[count];
            for (int i = 0; i < count; i++)
            {
                items[i] = Value();
            }
            return items;
        }

        public object Value()
        {
            byte tag = U8();
            switch (tag)
            {
                case Tag.Null:
                    return null;
                case Tag.Bool:
                    return U8() != 0;
                case Tag.Int:
                    Need(8);
                    at += 8;
                    return BitConverter.ToInt64(bytes, at - 8);
                case Tag.Float:
                    Need(8);
                    at += 8;
                    return BitConverter.ToDouble(bytes, at - 8);
                case Tag.Str:
                {
                    int len = U32();
                    Need(len);
                    at += len;
                    return Encoding.UTF8.GetString(bytes, at - len, len);
                }
                case Tag.Obj:
                    return handles.Get(U32());
                case Tag.Class:
                {
                    var type = handles.Get(U32()) as Type;
                    if (type == null)
                    {
                        throw new WireProblem("The mod sent a class that isn't one.");
                    }
                    return new ClassRef(type);
                }
                case Tag.Vec2:
                case Tag.Vec3:
                case Tag.Vec4:
                case Tag.Color:
                case Tag.Quat:
                case Tag.Rect:
                {
                    var floats = new float[Tag.Floats(tag)];
                    Need(4 * floats.Length);
                    for (int i = 0; i < floats.Length; i++)
                    {
                        floats[i] = BitConverter.ToSingle(bytes, at);
                        at += 4;
                    }
                    return structs.Read(tag, floats);
                }
                case Tag.List:
                    return new WireList(List());
                case Tag.Bytes:
                {
                    int len = U32();
                    Need(len);
                    var data = new byte[len];
                    Buffer.BlockCopy(bytes, at, data, 0, len);
                    at += len;
                    return data;
                }
                case Tag.Func:
                    return new Callback(U32());
                default:
                    throw new WireProblem("The mod sent a value of an unknown kind (" + tag + "): is its toto crate newer than this runtime?");
            }
        }
    }

    internal sealed class WireWriter
    {
        private readonly MemoryStream stream = new MemoryStream();
        private readonly BinaryWriter writer;
        private readonly Handles handles;
        private readonly IStructs structs;

        public WireWriter(Handles handles, IStructs structs)
        {
            writer = new BinaryWriter(stream, new UTF8Encoding(false));
            this.handles = handles;
            this.structs = structs;
        }

        public byte[] ToArray() => stream.ToArray();

        public void List(IList<object> items)
        {
            writer.Write(items.Count);
            foreach (var item in items)
            {
                Value(item);
            }
        }

        public void Value(object value)
        {
            switch (value)
            {
                case null:
                    writer.Write(Tag.Null);
                    return;
                case bool b:
                    writer.Write(Tag.Bool);
                    writer.Write((byte)(b ? 1 : 0));
                    return;
                case string s:
                {
                    var data = Encoding.UTF8.GetBytes(s);
                    writer.Write(Tag.Str);
                    writer.Write(data.Length);
                    writer.Write(data);
                    return;
                }
                case char c:
                    Value(c.ToString());
                    return;
                case sbyte _:
                case byte _:
                case short _:
                case ushort _:
                case int _:
                case uint _:
                case long _:
                    writer.Write(Tag.Int);
                    writer.Write(Convert.ToInt64(value));
                    return;
                case ulong u:
                    writer.Write(Tag.Int);
                    writer.Write(unchecked((long)u));
                    return;
                case float _:
                case double _:
                case decimal _:
                    writer.Write(Tag.Float);
                    writer.Write(Convert.ToDouble(value));
                    return;
                case ClassRef c:
                    writer.Write(Tag.Class);
                    writer.Write(handles.Add(c.Type));
                    return;
                case WireList list:
                    writer.Write(Tag.List);
                    List(list.Items);
                    return;
                case byte[] data:
                    writer.Write(Tag.Bytes);
                    writer.Write(data.Length);
                    writer.Write(data);
                    return;
                case Callback f:
                    writer.Write(Tag.Func);
                    writer.Write(f.Id);
                    return;
            }
            if (structs.TryWrite(value, out byte tag, out float[] floats))
            {
                writer.Write(tag);
                foreach (var f in floats)
                {
                    writer.Write(f);
                }
                return;
            }
            if (structs.IsDestroyed(value))
            {
                writer.Write(Tag.Null);
                return;
            }
            writer.Write(Tag.Obj);
            writer.Write(handles.Add(value));
        }
    }

    /// <summary>
    /// The game's objects a mod holds, by number. The mod lets go of them (Rust drops its
    /// Obj), and they're all forgotten when it stops.
    /// </summary>
    internal sealed class Handles
    {
        private readonly List<object> slots = new List<object> { null };
        private readonly Stack<int> free = new Stack<int>();

        public int Count => slots.Count - 1 - free.Count;

        public int Add(object value)
        {
            if (free.Count > 0)
            {
                int reused = free.Pop();
                slots[reused] = value;
                return reused;
            }
            slots.Add(value);
            return slots.Count - 1;
        }

        public object Get(int handle)
        {
            if (handle <= 0 || handle >= slots.Count)
            {
                throw new WireProblem("The mod used an object it doesn't have (" + handle + ").");
            }
            return slots[handle];
        }

        public void Release(int handle)
        {
            if (handle > 0 && handle < slots.Count)
            {
                slots[handle] = null;
                free.Push(handle);
            }
        }

        public void Clear()
        {
            slots.Clear();
            slots.Add(null);
            free.Clear();
        }
    }
}
