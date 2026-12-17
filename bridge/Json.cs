using System;
using System.Collections;
using System.Collections.Generic;
using System.Globalization;
using System.Text;

namespace TotosModLoader.LiveEditor
{
    /// <summary>
    /// Just enough JSON for the launcher's messages. Objects are read as
    /// Dictionary&lt;string, object&gt;, arrays as List&lt;object&gt;, numbers as double.
    /// </summary>
    internal static class Json
    {
        public static object Parse(string text)
        {
            int i = 0;
            object value = ReadValue(text, ref i);
            SkipSpace(text, ref i);
            if (i != text.Length)
            {
                throw new FormatException("Extra text after the JSON.");
            }
            return value;
        }

        public static string Write(object value)
        {
            var sb = new StringBuilder();
            WriteValue(sb, value);
            return sb.ToString();
        }

        // --- Reading arguments ---

        public static bool Has(Dictionary<string, object> a, string key) =>
            a.TryGetValue(key, out var v) && v != null;

        public static string Str(Dictionary<string, object> a, string key) =>
            OptStr(a, key) ?? throw new Problem("Missing \"" + key + "\".");

        public static string OptStr(Dictionary<string, object> a, string key) =>
            a.TryGetValue(key, out var v) ? v as string : null;

        public static double Num(Dictionary<string, object> a, string key) =>
            a.TryGetValue(key, out var v) && v is double d ? d : throw new Problem("Missing number \"" + key + "\".");

        public static long Long(Dictionary<string, object> a, string key) => (long)Math.Round(Num(a, key));

        public static int Int(Dictionary<string, object> a, string key, int fallback) =>
            a.TryGetValue(key, out var v) && v is double d ? (int)Math.Round(d) : fallback;

        public static bool Bool(Dictionary<string, object> a, string key) =>
            a.TryGetValue(key, out var v) && v is bool b && b;

        // --- Parser ---

        private static void SkipSpace(string s, ref int i)
        {
            while (i < s.Length && char.IsWhiteSpace(s[i]))
            {
                i++;
            }
        }

        private static void Expect(string s, ref int i, char c)
        {
            SkipSpace(s, ref i);
            if (i >= s.Length || s[i] != c)
            {
                throw new FormatException("Expected '" + c + "' in JSON.");
            }
            i++;
        }

        private static object ReadValue(string s, ref int i)
        {
            SkipSpace(s, ref i);
            if (i >= s.Length)
            {
                throw new FormatException("The JSON ended early.");
            }
            switch (s[i])
            {
                case '{':
                {
                    i++;
                    var map = new Dictionary<string, object>();
                    SkipSpace(s, ref i);
                    if (i < s.Length && s[i] == '}')
                    {
                        i++;
                        return map;
                    }
                    while (true)
                    {
                        SkipSpace(s, ref i);
                        string key = ReadString(s, ref i);
                        Expect(s, ref i, ':');
                        map[key] = ReadValue(s, ref i);
                        SkipSpace(s, ref i);
                        if (i < s.Length && s[i] == ',')
                        {
                            i++;
                            continue;
                        }
                        Expect(s, ref i, '}');
                        return map;
                    }
                }
                case '[':
                {
                    i++;
                    var list = new List<object>();
                    SkipSpace(s, ref i);
                    if (i < s.Length && s[i] == ']')
                    {
                        i++;
                        return list;
                    }
                    while (true)
                    {
                        list.Add(ReadValue(s, ref i));
                        SkipSpace(s, ref i);
                        if (i < s.Length && s[i] == ',')
                        {
                            i++;
                            continue;
                        }
                        Expect(s, ref i, ']');
                        return list;
                    }
                }
                case '"':
                    return ReadString(s, ref i);
                case 't':
                    ReadWord(s, ref i, "true");
                    return true;
                case 'f':
                    ReadWord(s, ref i, "false");
                    return false;
                case 'n':
                    ReadWord(s, ref i, "null");
                    return null;
                default:
                    return ReadNumber(s, ref i);
            }
        }

        private static void ReadWord(string s, ref int i, string word)
        {
            if (string.CompareOrdinal(s, i, word, 0, word.Length) != 0)
            {
                throw new FormatException("Unexpected text in JSON.");
            }
            i += word.Length;
        }

        private static double ReadNumber(string s, ref int i)
        {
            int start = i;
            while (i < s.Length && "+-0123456789.eE".IndexOf(s[i]) >= 0)
            {
                i++;
            }
            if (start == i)
            {
                throw new FormatException("Unexpected character in JSON.");
            }
            return double.Parse(s.Substring(start, i - start), NumberStyles.Float, CultureInfo.InvariantCulture);
        }

        private static string ReadString(string s, ref int i)
        {
            if (i >= s.Length || s[i] != '"')
            {
                throw new FormatException("Expected a string in JSON.");
            }
            i++;
            var sb = new StringBuilder();
            while (i < s.Length)
            {
                char c = s[i++];
                if (c == '"')
                {
                    return sb.ToString();
                }
                if (c != '\\')
                {
                    sb.Append(c);
                    continue;
                }
                if (i >= s.Length)
                {
                    break;
                }
                char e = s[i++];
                switch (e)
                {
                    case 'n': sb.Append('\n'); break;
                    case 'r': sb.Append('\r'); break;
                    case 't': sb.Append('\t'); break;
                    case 'b': sb.Append('\b'); break;
                    case 'f': sb.Append('\f'); break;
                    case 'u':
                        sb.Append((char)int.Parse(s.Substring(i, 4), NumberStyles.HexNumber, CultureInfo.InvariantCulture));
                        i += 4;
                        break;
                    default: sb.Append(e); break;
                }
            }
            throw new FormatException("A JSON string never ended.");
        }

        // --- Writer ---

        private static void WriteValue(StringBuilder sb, object value)
        {
            switch (value)
            {
                case null:
                    sb.Append("null");
                    break;
                case string text:
                    WriteString(sb, text);
                    break;
                case bool b:
                    sb.Append(b ? "true" : "false");
                    break;
                case float f:
                    sb.Append(float.IsNaN(f) || float.IsInfinity(f) ? "null" : f.ToString("R", CultureInfo.InvariantCulture));
                    break;
                case double d:
                    sb.Append(double.IsNaN(d) || double.IsInfinity(d) ? "null" : d.ToString("R", CultureInfo.InvariantCulture));
                    break;
                case int _:
                case long _:
                case short _:
                case byte _:
                case sbyte _:
                case ushort _:
                case uint _:
                case ulong _:
                    sb.Append(Convert.ToString(value, CultureInfo.InvariantCulture));
                    break;
                case IDictionary<string, object> map:
                {
                    sb.Append('{');
                    bool first = true;
                    foreach (var pair in map)
                    {
                        if (!first)
                        {
                            sb.Append(',');
                        }
                        first = false;
                        WriteString(sb, pair.Key);
                        sb.Append(':');
                        WriteValue(sb, pair.Value);
                    }
                    sb.Append('}');
                    break;
                }
                case IEnumerable list:
                {
                    sb.Append('[');
                    bool first = true;
                    foreach (var item in list)
                    {
                        if (!first)
                        {
                            sb.Append(',');
                        }
                        first = false;
                        WriteValue(sb, item);
                    }
                    sb.Append(']');
                    break;
                }
                default:
                    WriteString(sb, value.ToString());
                    break;
            }
        }

        private static void WriteString(StringBuilder sb, string text)
        {
            sb.Append('"');
            foreach (char c in text)
            {
                switch (c)
                {
                    case '"': sb.Append("\\\""); break;
                    case '\\': sb.Append("\\\\"); break;
                    case '\n': sb.Append("\\n"); break;
                    case '\r': sb.Append("\\r"); break;
                    case '\t': sb.Append("\\t"); break;
                    default:
                        if (c < 0x20)
                        {
                            sb.Append("\\u").Append(((int)c).ToString("x4", CultureInfo.InvariantCulture));
                        }
                        else
                        {
                            sb.Append(c);
                        }
                        break;
                }
            }
            sb.Append('"');
        }
    }
}
