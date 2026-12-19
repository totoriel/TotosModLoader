using System;
using MoonSharp.Interpreter;
using UnityEngine;

namespace TotosModLoader.Lua
{
    /// <summary>Unity's values from Lua: {x, y} tables as vectors, colors as Color32, and so on.</summary>
    internal static class UnityValues
    {
        public static object Convert(DynValue value, Type type)
        {
            if (value.Type == DataType.Table)
            {
                var t = value.Table;
                float N(int i, string key, float otherwise)
                {
                    var d = t.Get(key);
                    if (d.Type != DataType.Number)
                    {
                        d = t.Get(i);
                    }
                    return d.Type == DataType.Number ? (float)d.Number : otherwise;
                }
                if (type == typeof(Vector2))
                {
                    return new Vector2(N(1, "x", 0), N(2, "y", 0));
                }
                if (type == typeof(Vector3))
                {
                    return new Vector3(N(1, "x", 0), N(2, "y", 0), N(3, "z", 0));
                }
                if (type == typeof(Vector4))
                {
                    return new Vector4(N(1, "x", 0), N(2, "y", 0), N(3, "z", 0), N(4, "w", 0));
                }
                if (type == typeof(Vector2Int))
                {
                    return Vector2Int.RoundToInt(new Vector2(N(1, "x", 0), N(2, "y", 0)));
                }
                if (type == typeof(Vector3Int))
                {
                    return Vector3Int.RoundToInt(new Vector3(N(1, "x", 0), N(2, "y", 0), N(3, "z", 0)));
                }
                if (type == typeof(Color))
                {
                    return new Color(N(1, "r", 0), N(2, "g", 0), N(3, "b", 0), N(4, "a", 1));
                }
                if (type == typeof(Color32))
                {
                    return (Color32)new Color(N(1, "r", 0), N(2, "g", 0), N(3, "b", 0), N(4, "a", 1));
                }
                if (type == typeof(Rect))
                {
                    return new Rect(N(1, "x", 0), N(2, "y", 0), N(3, "width", 0), N(4, "height", 0));
                }
                if (type == typeof(Quaternion))
                {
                    return Quaternion.Euler(N(1, "x", 0), N(2, "y", 0), N(3, "z", 0));
                }
            }
            if (value.Type == DataType.UserData)
            {
                switch (value.UserData.Object)
                {
                    case Color c when type == typeof(Color32):
                        return (Color32)c;
                    case Color32 c when type == typeof(Color):
                        return (Color)c;
                    case Vector2 v when type == typeof(Vector2Int):
                        return Vector2Int.RoundToInt(v);
                    case Vector3 v when type == typeof(Vector3Int):
                        return Vector3Int.RoundToInt(v);
                    case Vector3 v when type == typeof(Vector2):
                        return (Vector2)v;
                    case Vector2 v when type == typeof(Vector3):
                        return (Vector3)v;
                }
            }
            if (value.Type == DataType.Number && type == typeof(LayerMask))
            {
                return (LayerMask)(int)value.Number;
            }
            return null;
        }
    }
}
