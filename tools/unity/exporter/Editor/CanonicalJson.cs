using System;
using System.Collections.Generic;
using System.Globalization;
using System.IO;
using System.Text;
using UnityEngine;

namespace Trino.UnityExport
{
    /// <summary>
    /// Minimal canonical JSON AST and serializer conforming to docs/unity/EXPORT_FORMAT.md §3.1:
    /// - UTF-8 without BOM, LF line endings, one trailing LF.
    /// - 2-space indent; objects one member per line with keys sorted ascending by UTF-16/UTF-8 code unit.
    /// - Primitive-only arrays on one line; arrays containing objects or arrays one element per line.
    /// - Empty containers written as {} and [].
    /// - Floats written with "R" (InvariantCulture); non-finite floats as strings "NaN", "Infinity", "-Infinity".
    /// </summary>
    internal abstract class JsonNode
    {
        public abstract bool IsContainer { get; }
        public abstract void WriteTo(StringBuilder sb, int indent);

        public string ToCanonicalString()
        {
            var sb = new StringBuilder(256);
            WriteTo(sb, 0);
            sb.Append('\n');
            return sb.ToString();
        }

        public void WriteToFile(string path)
        {
            string dir = Path.GetDirectoryName(path);
            if (!string.IsNullOrEmpty(dir))
            {
                Directory.CreateDirectory(dir);
            }
            var utf8NoBom = new UTF8Encoding(false);
            File.WriteAllText(path, ToCanonicalString(), utf8NoBom);
        }

        protected static void AppendIndent(StringBuilder sb, int indent)
        {
            for (int i = 0; i < indent; i++)
            {
                sb.Append("  ");
            }
        }

        public static void WriteEscapedString(StringBuilder sb, string s)
        {
            sb.Append('"');
            for (int i = 0; i < s.Length; i++)
            {
                char c = s[i];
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
                            sb.Append("\\u00");
                            sb.Append(((int)c).ToString("x2", CultureInfo.InvariantCulture));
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

    internal sealed class JsonNull : JsonNode
    {
        public static readonly JsonNull Instance = new JsonNull();
        private JsonNull() { }
        public override bool IsContainer => false;
        public override void WriteTo(StringBuilder sb, int indent) => sb.Append("null");
    }

    internal sealed class JsonBool : JsonNode
    {
        public static readonly JsonBool True = new JsonBool(true);
        public static readonly JsonBool False = new JsonBool(false);
        public readonly bool Value;
        private JsonBool(bool v) { Value = v; }
        public static JsonBool Of(bool v) => v ? True : False;
        public override bool IsContainer => false;
        public override void WriteTo(StringBuilder sb, int indent) => sb.Append(Value ? "true" : "false");
    }

    internal sealed class JsonInt : JsonNode
    {
        public readonly long Value;
        public JsonInt(long v) { Value = v; }
        public override bool IsContainer => false;
        public override void WriteTo(StringBuilder sb, int indent) => sb.Append(Value.ToString(CultureInfo.InvariantCulture));
    }

    internal sealed class JsonUInt : JsonNode
    {
        public readonly ulong Value;
        public JsonUInt(ulong v) { Value = v; }
        public override bool IsContainer => false;
        public override void WriteTo(StringBuilder sb, int indent) => sb.Append(Value.ToString(CultureInfo.InvariantCulture));
    }

    internal sealed class JsonFloat : JsonNode
    {
        public readonly float Value;
        public JsonFloat(float v) { Value = v; }
        public override bool IsContainer => false;
        public override void WriteTo(StringBuilder sb, int indent)
        {
            if (float.IsNaN(Value))
            {
                sb.Append("\"NaN\"");
            }
            else if (float.IsPositiveInfinity(Value))
            {
                sb.Append("\"Infinity\"");
            }
            else if (float.IsNegativeInfinity(Value))
            {
                sb.Append("\"-Infinity\"");
            }
            else
            {
                sb.Append(Value.ToString("R", CultureInfo.InvariantCulture));
            }
        }
    }

    internal sealed class JsonDouble : JsonNode
    {
        public readonly double Value;
        public JsonDouble(double v) { Value = v; }
        public override bool IsContainer => false;
        public override void WriteTo(StringBuilder sb, int indent)
        {
            if (double.IsNaN(Value))
            {
                sb.Append("\"NaN\"");
            }
            else if (double.IsPositiveInfinity(Value))
            {
                sb.Append("\"Infinity\"");
            }
            else if (double.IsNegativeInfinity(Value))
            {
                sb.Append("\"-Infinity\"");
            }
            else
            {
                sb.Append(Value.ToString("R", CultureInfo.InvariantCulture));
            }
        }
    }

    internal sealed class JsonStr : JsonNode
    {
        public readonly string Value;
        public JsonStr(string v) { Value = v ?? ""; }
        public override bool IsContainer => false;
        public override void WriteTo(StringBuilder sb, int indent) => WriteEscapedString(sb, Value);
    }

    internal sealed class JsonArr : JsonNode
    {
        public readonly List<JsonNode> Items = new List<JsonNode>();
        public override bool IsContainer => true;

        public JsonArr Add(JsonNode node)
        {
            Items.Add(node ?? JsonNull.Instance);
            return this;
        }

        public JsonArr Add(string v) => Add(v == null ? (JsonNode)JsonNull.Instance : new JsonStr(v));
        public JsonArr Add(bool v) => Add(JsonBool.Of(v));
        public JsonArr Add(int v) => Add(new JsonInt(v));
        public JsonArr Add(long v) => Add(new JsonInt(v));
        public JsonArr Add(uint v) => Add(new JsonUInt(v));
        public JsonArr Add(float v) => Add(new JsonFloat(v));
        public JsonArr Add(double v) => Add(new JsonDouble(v));

        public override void WriteTo(StringBuilder sb, int indent)
        {
            if (Items.Count == 0)
            {
                sb.Append("[]");
                return;
            }

            bool hasContainer = false;
            for (int i = 0; i < Items.Count; i++)
            {
                if (Items[i].IsContainer)
                {
                    hasContainer = true;
                    break;
                }
            }

            if (!hasContainer)
            {
                sb.Append('[');
                for (int i = 0; i < Items.Count; i++)
                {
                    if (i > 0) sb.Append(", ");
                    Items[i].WriteTo(sb, indent);
                }
                sb.Append(']');
            }
            else
            {
                sb.Append("[\n");
                for (int i = 0; i < Items.Count; i++)
                {
                    AppendIndent(sb, indent + 1);
                    Items[i].WriteTo(sb, indent + 1);
                    if (i + 1 < Items.Count) sb.Append(',');
                    sb.Append('\n');
                }
                AppendIndent(sb, indent);
                sb.Append(']');
            }
        }
    }

    internal sealed class JsonObj : JsonNode
    {
        private readonly SortedDictionary<string, JsonNode> _members =
            new SortedDictionary<string, JsonNode>(StringComparer.Ordinal);

        public override bool IsContainer => true;
        public int Count => _members.Count;

        public bool ContainsKey(string key) => _members.ContainsKey(key);

        public JsonNode Get(string key) => _members.TryGetValue(key, out var v) ? v : null;

        public JsonObj Set(string key, JsonNode value)
        {
            _members[key] = value ?? JsonNull.Instance;
            return this;
        }

        public JsonObj Set(string key, string value) => Set(key, value == null ? (JsonNode)JsonNull.Instance : new JsonStr(value));
        public JsonObj Set(string key, bool value) => Set(key, JsonBool.Of(value));
        public JsonObj Set(string key, int value) => Set(key, new JsonInt(value));
        public JsonObj Set(string key, long value) => Set(key, new JsonInt(value));
        public JsonObj Set(string key, uint value) => Set(key, new JsonUInt(value));
        public JsonObj Set(string key, ulong value) => Set(key, new JsonUInt(value));
        public JsonObj Set(string key, float value) => Set(key, new JsonFloat(value));
        public JsonObj Set(string key, double value) => Set(key, new JsonDouble(value));

        public override void WriteTo(StringBuilder sb, int indent)
        {
            if (_members.Count == 0)
            {
                sb.Append("{}");
                return;
            }

            sb.Append("{\n");
            int idx = 0;
            int total = _members.Count;
            foreach (var kv in _members)
            {
                AppendIndent(sb, indent + 1);
                WriteEscapedString(sb, kv.Key);
                sb.Append(": ");
                kv.Value.WriteTo(sb, indent + 1);
                if (++idx < total) sb.Append(',');
                sb.Append('\n');
            }
            AppendIndent(sb, indent);
            sb.Append('}');
        }
    }

    internal static class JsonHelpers
    {
        public static JsonArr Vec2(Vector2 v) => new JsonArr().Add(v.x).Add(v.y);
        public static JsonArr Vec3(Vector3 v) => new JsonArr().Add(v.x).Add(v.y).Add(v.z);
        public static JsonArr Vec4(Vector4 v) => new JsonArr().Add(v.x).Add(v.y).Add(v.z).Add(v.w);
        public static JsonArr Vec2I(Vector2Int v) => new JsonArr().Add(v.x).Add(v.y);
        public static JsonArr Vec3I(Vector3Int v) => new JsonArr().Add(v.x).Add(v.y).Add(v.z);
        public static JsonArr Quat(Quaternion q) => new JsonArr().Add(q.x).Add(q.y).Add(q.z).Add(q.w);
        public static JsonArr Color(Color c) => new JsonArr().Add(c.r).Add(c.g).Add(c.b).Add(c.a);
        public static JsonArr Rect(Rect r) => new JsonArr().Add(r.x).Add(r.y).Add(r.width).Add(r.height);
        public static JsonArr RectI(RectInt r) => new JsonArr().Add(r.x).Add(r.y).Add(r.width).Add(r.height);

        public static JsonObj Bounds(Bounds b) => new JsonObj()
            .Set("center", Vec3(b.center))
            .Set("extents", Vec3(b.extents));

        public static JsonObj BoundsI(BoundsInt b) => new JsonObj()
            .Set("position", Vec3I(b.position))
            .Set("size", Vec3I(b.size));

        public static JsonArr Mat34(Matrix4x4 m) => new JsonArr()
            .Add(m.m00).Add(m.m01).Add(m.m02).Add(m.m03)
            .Add(m.m10).Add(m.m11).Add(m.m12).Add(m.m13)
            .Add(m.m20).Add(m.m21).Add(m.m22).Add(m.m23);

        public static bool IsAffineMatrix(Matrix4x4 m)
        {
            return Mathf.Abs(m.m30) <= 1e-4f
                && Mathf.Abs(m.m31) <= 1e-4f
                && Mathf.Abs(m.m32) <= 1e-4f
                && Mathf.Abs(m.m33 - 1f) <= 1e-4f;
        }

        /// <summary>
        /// The name of an enum value that does not depend on which alias <c>Enum.ToString</c> picks
        /// (spec §6.3): among the fields with this value the one that is not <c>[Obsolete]</c>, and
        /// among those the first by ordinal order. A value with no field (a flags combination, an
        /// undeclared number) is its number as text.
        /// </summary>
        public static string EnumName(Enum value)
        {
            Type type = value.GetType();
            long number = Convert.ToInt64(value, CultureInfo.InvariantCulture);
            string best = null;
            bool bestObsolete = true;
            foreach (var field in type.GetFields(System.Reflection.BindingFlags.Public | System.Reflection.BindingFlags.Static))
            {
                if (Convert.ToInt64(field.GetRawConstantValue(), CultureInfo.InvariantCulture) != number) continue;
                bool obsolete = Attribute.IsDefined(field, typeof(ObsoleteAttribute));
                if (best == null
                    || (bestObsolete && !obsolete)
                    || (bestObsolete == obsolete && string.CompareOrdinal(field.Name, best) < 0))
                {
                    best = field.Name;
                    bestObsolete = obsolete;
                }
            }
            return best ?? number.ToString(CultureInfo.InvariantCulture);
        }

        /// <summary><see cref="EnumName"/> in lower snake case (a number stays a number).</summary>
        public static string EnumSnake(Enum value) => ToSnakeCase(EnumName(value));

        /// <summary>
        /// Unity's enum names in lower snake case (docs/unity/EXPORT_FORMAT.md §3.1): a `_` goes before an
        /// upper-case letter that follows a lower-case letter or a digit, and before the last upper-case
        /// letter of a run that a lower-case letter follows; then everything is lower-cased.
        /// `TwoSided` → `two_sided`, `CompressedHQ` → `compressed_hq`, `MP3` → `mp3`.
        /// </summary>
        public static string ToSnakeCase(string name)
        {
            if (string.IsNullOrEmpty(name)) return "";
            var sb = new StringBuilder(name.Length + 4);
            for (int i = 0; i < name.Length; i++)
            {
                char c = name[i];
                if (c >= 'A' && c <= 'Z')
                {
                    if (i > 0 && sb[sb.Length - 1] != '_')
                    {
                        char prev = name[i - 1];
                        bool prevLowerOrDigit = (prev >= 'a' && prev <= 'z') || (prev >= '0' && prev <= '9');
                        bool prevUpper = prev >= 'A' && prev <= 'Z';
                        bool nextLower = i + 1 < name.Length && name[i + 1] >= 'a' && name[i + 1] <= 'z';
                        if (prevLowerOrDigit || (prevUpper && nextLower)) sb.Append('_');
                    }
                    sb.Append((char)(c + 32));
                }
                else
                {
                    sb.Append(c);
                }
            }
            return sb.ToString();
        }
    }
}
