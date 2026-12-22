using System;
using System.Collections.Generic;
using System.Globalization;
using System.Reflection;
using UnityEditor;
using UnityEngine;

namespace Trino.UnityExport
{
    /// <summary>
    /// Generic SerializedObject / SerializedProperty walker per docs/unity/EXPORT_FORMAT.md §6.3.
    /// </summary>
    internal static class FieldSerializer
    {
        private static readonly HashSet<string> SkippedRootFields = new HashSet<string>(StringComparer.Ordinal)
        {
            "m_ObjectHideFlags",
            "m_CorrespondingSourceObject",
            "m_PrefabInstance",
            "m_PrefabAsset",
            "m_GameObject",
            "m_Enabled",
            "m_EditorHideFlags",
            "m_Script",
            "m_Name",
            "m_EditorClassIdentifier",
        };

        public static JsonArr SerializeObjectFields(UnityEngine.Object obj, ExportContext ctx, DocumentScope scope, string diagWhere)
        {
            var result = new JsonArr();
            if (obj == null) return result;

            using (var so = new SerializedObject(obj))
            {
                SerializedProperty it = so.GetIterator();
                bool enterChildren = true;
                var seenManagedRefs = new HashSet<long>();

                while (it.Next(enterChildren))
                {
                    enterChildren = false;
                    if (it.depth == 0)
                    {
                        if (SkippedRootFields.Contains(it.name))
                        {
                            continue;
                        }
                        result.Add(SerializeProperty(it, obj, ctx, scope, diagWhere, seenManagedRefs));
                    }
                }
            }
            return result;
        }

        public static JsonArr SerializeStructChildren(
            SerializedProperty parent,
            UnityEngine.Object targetObj,
            ExportContext ctx,
            DocumentScope scope,
            string diagWhere,
            HashSet<long> seenManagedRefs)
        {
            var fields = new JsonArr();
            SerializedProperty it = parent.Copy();
            SerializedProperty end = parent.GetEndProperty();
            int targetDepth = parent.depth + 1;

            if (!it.Next(true)) return fields;
            while (!SerializedProperty.EqualContents(it, end))
            {
                if (it.depth == targetDepth)
                {
                    fields.Add(SerializeProperty(it, targetObj, ctx, scope, diagWhere, seenManagedRefs));
                }
                if (!it.Next(false)) break;
            }
            return fields;
        }

        private static JsonObj SerializeProperty(
            SerializedProperty prop,
            UnityEngine.Object targetObj,
            ExportContext ctx,
            DocumentScope scope,
            string diagWhere,
            HashSet<long> seenManagedRefs)
        {
            var field = new JsonObj()
                .Set("name", prop.name)
                .Set("type", prop.type);

            if (prop.isArray && prop.propertyType != SerializedPropertyType.String)
            {
                field.Set("kind", "array");
                field.Set("element_type", prop.arrayElementType);
                int count = prop.arraySize;
                var arr = new JsonArr();
                string elemKind = null;
                for (int i = 0; i < count; i++)
                {
                    SerializedProperty elem = prop.GetArrayElementAtIndex(i);
                    JsonNode val = SerializeValue(elem, targetObj, ctx, scope, diagWhere, seenManagedRefs, out string k);
                    if (elemKind == null) elemKind = k;
                    arr.Add(val);
                }
                if (elemKind != null)
                {
                    field.Set("element_kind", elemKind);
                }
                field.Set("value", arr);
                return field;
            }

            JsonNode value = SerializeValue(prop, targetObj, ctx, scope, diagWhere, seenManagedRefs, out string kind);
            field.Set("kind", kind);
            field.Set("value", value);
            if (kind == "enum")
            {
                // The C# enum's full name, when the field's declared type can be found (`type` is always "Enum").
                Type enumType = ResolveFieldType(targetObj, prop.propertyPath);
                if (enumType != null && enumType.IsEnum && !string.IsNullOrEmpty(enumType.FullName))
                {
                    field.Set("enum_type", enumType.FullName);
                }
            }
            return field;
        }

        private static JsonNode SerializeValue(
            SerializedProperty prop,
            UnityEngine.Object targetObj,
            ExportContext ctx,
            DocumentScope scope,
            string diagWhere,
            HashSet<long> seenManagedRefs,
            out string kind)
        {
            if (prop.isArray && prop.propertyType != SerializedPropertyType.String)
            {
                // Nested array (e.g. inside a struct or array).
                kind = "array";
                var arr = new JsonArr();
                int count = prop.arraySize;
                for (int i = 0; i < count; i++)
                {
                    SerializedProperty elem = prop.GetArrayElementAtIndex(i);
                    arr.Add(SerializeValue(elem, targetObj, ctx, scope, diagWhere, seenManagedRefs, out _));
                }
                return arr;
            }

            switch (prop.propertyType)
            {
                case SerializedPropertyType.Integer:
                    kind = "int";
                    if (prop.numericType == SerializedPropertyNumericType.UInt64)
                        return new JsonUInt(prop.ulongValue);
                    if (prop.numericType == SerializedPropertyNumericType.UInt32
                        || prop.numericType == SerializedPropertyNumericType.UInt16
                        || prop.numericType == SerializedPropertyNumericType.UInt8)
                        return new JsonUInt(prop.uintValue);
                    return new JsonInt(prop.longValue);

                case SerializedPropertyType.Character:
                    kind = "char";
                    return new JsonInt(prop.intValue);

                case SerializedPropertyType.Boolean:
                    kind = "bool";
                    return JsonBool.Of(prop.boolValue);

                case SerializedPropertyType.String:
                    kind = "string";
                    return new JsonStr(prop.stringValue ?? "");

                case SerializedPropertyType.Float:
                    kind = "float";
                    if (string.Equals(prop.type, "double", StringComparison.Ordinal))
                        return new JsonDouble(prop.doubleValue);
                    return new JsonFloat(prop.floatValue);

                case SerializedPropertyType.Enum:
                    kind = "enum";
                    return SerializeEnum(prop, targetObj);

                case SerializedPropertyType.LayerMask:
                    kind = "layer_mask";
                    return new JsonUInt((uint)prop.intValue);

                case SerializedPropertyType.Vector2:
                    kind = "vec2";
                    return JsonHelpers.Vec2(prop.vector2Value);

                case SerializedPropertyType.Vector3:
                    kind = "vec3";
                    return JsonHelpers.Vec3(prop.vector3Value);

                case SerializedPropertyType.Vector4:
                    kind = "vec4";
                    return JsonHelpers.Vec4(prop.vector4Value);

                case SerializedPropertyType.Quaternion:
                    kind = "quat";
                    return JsonHelpers.Quat(prop.quaternionValue);

                case SerializedPropertyType.Color:
                    kind = "color";
                    return JsonHelpers.Color(prop.colorValue);

                case SerializedPropertyType.Vector2Int:
                    kind = "vec2i";
                    return JsonHelpers.Vec2I(prop.vector2IntValue);

                case SerializedPropertyType.Vector3Int:
                    kind = "vec3i";
                    return JsonHelpers.Vec3I(prop.vector3IntValue);

                case SerializedPropertyType.Rect:
                    kind = "rect";
                    return JsonHelpers.Rect(prop.rectValue);

                case SerializedPropertyType.RectInt:
                    kind = "recti";
                    return JsonHelpers.RectI(prop.rectIntValue);

                case SerializedPropertyType.Bounds:
                    kind = "bounds";
                    return JsonHelpers.Bounds(prop.boundsValue);

                case SerializedPropertyType.BoundsInt:
                    kind = "boundsi";
                    return JsonHelpers.BoundsI(prop.boundsIntValue);

                case SerializedPropertyType.Hash128:
                    kind = "hash128";
                    return new JsonStr(prop.hash128Value.ToString());

                case SerializedPropertyType.ObjectReference:
                    kind = "ref";
                    {
                        UnityEngine.Object objRef = prop.objectReferenceValue;
                        bool missing = objRef == null && prop.objectReferenceInstanceIDValue != 0;
                        return ctx.MakeReference(objRef, scope, missing, diagWhere);
                    }

                case SerializedPropertyType.ExposedReference:
                    kind = "exposed_ref";
                    {
                        // A reference resolved by name through a table the owner provides (a Timeline's
                        // director): the name and the default, which is what the asset itself stores.
                        SerializedProperty exposedName = prop.FindPropertyRelative("exposedName");
                        SerializedProperty defaultValue = prop.FindPropertyRelative("defaultValue");
                        UnityEngine.Object objRef = defaultValue != null ? defaultValue.objectReferenceValue : null;
                        bool missing = objRef == null && defaultValue != null && defaultValue.objectReferenceInstanceIDValue != 0;
                        return new JsonObj()
                            .Set("default", ctx.MakeReference(objRef, scope, missing, diagWhere))
                            .Set("exposed_name", exposedName != null ? exposedName.stringValue ?? "" : "");
                    }

                case SerializedPropertyType.AnimationCurve:
                    kind = "curve";
                    return SerializeCurve(prop.animationCurveValue);

                case SerializedPropertyType.Gradient:
                    kind = "gradient";
                    return SerializeGradient(prop.gradientValue);

                case SerializedPropertyType.Generic:
                    kind = "struct";
                    return SerializeStructChildren(prop, targetObj, ctx, scope, diagWhere, seenManagedRefs);

                case SerializedPropertyType.ManagedReference:
                    kind = "managed_ref";
                    return SerializeManagedRef(prop, targetObj, ctx, scope, diagWhere, seenManagedRefs);

                case SerializedPropertyType.RenderingLayerMask:
                    kind = "int";
                    return new JsonUInt(prop.uintValue);

                default:
                    kind = "unsupported";
                    ctx.AddDiagnostic("warning", "unsupported_property", diagWhere,
                        $"Unsupported SerializedPropertyType '{prop.propertyType}' on '{prop.propertyPath}' (type '{prop.type}')");
                    return new JsonStr(prop.propertyType.ToString());
            }
        }

        private static JsonObj SerializeEnum(SerializedProperty prop, UnityEngine.Object targetObj)
        {
            int rawVal = prop.enumValueFlag;
            string declaredName = null;

            // Try to resolve exact C# enum type to distinguish single declared members from flags combinations.
            Type enumType = ResolveFieldType(targetObj, prop.propertyPath);
            if (enumType != null && enumType.IsEnum)
            {
                try
                {
                    object boxed = Enum.ToObject(enumType, rawVal);
                    if (Enum.IsDefined(enumType, boxed))
                    {
                        declaredName = Enum.GetName(enumType, boxed);
                    }
                }
                catch
                {
                    declaredName = null;
                }
            }
            else
            {
                int idx = prop.enumValueIndex;
                string[] names = prop.enumNames;
                if (names != null && idx >= 0 && idx < names.Length)
                {
                    declaredName = names[idx];
                }
            }

            return new JsonObj()
                .Set("name", declaredName)
                .Set("value", rawVal);
        }

        private static Type ResolveFieldType(UnityEngine.Object targetObj, string propertyPath)
        {
            if (targetObj == null || string.IsNullOrEmpty(propertyPath)) return null;
            Type current = targetObj.GetType();
            string[] parts = propertyPath.Split('.');
            for (int i = 0; i < parts.Length && current != null; i++)
            {
                string part = parts[i];
                if (part == "Array" && i + 1 < parts.Length && parts[i + 1].StartsWith("data[", StringComparison.Ordinal))
                {
                    if (current.IsArray)
                    {
                        current = current.GetElementType();
                    }
                    else if (current.IsGenericType && current.GetGenericTypeDefinition() == typeof(List<>))
                    {
                        current = current.GetGenericArguments()[0];
                    }
                    else
                    {
                        return null;
                    }
                    i++;
                    continue;
                }
                FieldInfo fi = FindFieldInHierarchy(current, part);
                if (fi == null) return null;
                current = fi.FieldType;
            }
            return current;
        }

        private static FieldInfo FindFieldInHierarchy(Type t, string name)
        {
            const BindingFlags flags = BindingFlags.Instance | BindingFlags.Public | BindingFlags.NonPublic | BindingFlags.DeclaredOnly;
            while (t != null)
            {
                FieldInfo fi = t.GetField(name, flags);
                if (fi != null) return fi;
                t = t.BaseType;
            }
            return null;
        }

        public static JsonObj SerializeCurve(AnimationCurve curve)
        {
            var keysArr = new JsonArr();
            if (curve != null)
            {
                Keyframe[] keys = curve.keys;
                for (int i = 0; i < keys.Length; i++)
                {
                    Keyframe k = keys[i];
                    keysArr.Add(new JsonArr()
                        .Add(k.time)
                        .Add(k.value)
                        .Add(k.inTangent)
                        .Add(k.outTangent)
                        .Add(k.inWeight)
                        .Add(k.outWeight)
                        .Add((int)k.weightedMode));
                }
                return new JsonObj()
                    .Set("keys", keysArr)
                    .Set("post_wrap", (int)curve.postWrapMode)
                    .Set("pre_wrap", (int)curve.preWrapMode);
            }
            return new JsonObj()
                .Set("keys", keysArr)
                .Set("post_wrap", 0)
                .Set("pre_wrap", 0);
        }

        private static JsonObj SerializeGradient(Gradient g)
        {
            var alphaKeys = new JsonArr();
            var colorKeys = new JsonArr();
            if (g != null)
            {
                GradientAlphaKey[] ak = g.alphaKeys;
                for (int i = 0; i < ak.Length; i++)
                {
                    alphaKeys.Add(new JsonArr().Add(ak[i].time).Add(ak[i].alpha));
                }
                GradientColorKey[] ck = g.colorKeys;
                for (int i = 0; i < ck.Length; i++)
                {
                    colorKeys.Add(new JsonArr().Add(ck[i].time).Add(ck[i].color.r).Add(ck[i].color.g).Add(ck[i].color.b));
                }
                return new JsonObj()
                    .Set("alpha_keys", alphaKeys)
                    .Set("color_keys", colorKeys)
                    .Set("color_space", (int)g.colorSpace)
                    .Set("mode", (int)g.mode);
            }
            return new JsonObj()
                .Set("alpha_keys", alphaKeys)
                .Set("color_keys", colorKeys)
                .Set("color_space", 0)
                .Set("mode", 0);
        }

        private static JsonNode SerializeManagedRef(
            SerializedProperty prop,
            UnityEngine.Object targetObj,
            ExportContext ctx,
            DocumentScope scope,
            string diagWhere,
            HashSet<long> seenManagedRefs)
        {
            long refId = prop.managedReferenceId;
            if (refId == -2)
            {
                return JsonNull.Instance;
            }
            if (string.IsNullOrEmpty(prop.managedReferenceFullTypename))
            {
                // The reference holds an object (its id is not the null id) whose class was renamed or
                // deleted: Unity keeps the data but gives no type, so there is nothing to dump (§6.3).
                ctx.AddDiagnostic("warning", "missing_managed_type", diagWhere,
                    $"The managed reference '{prop.propertyPath}' (id {refId.ToString(CultureInfo.InvariantCulture)}) "
                    + "names a class that no longer exists: exported as null");
                return JsonNull.Instance;
            }
            if (!seenManagedRefs.Add(refId))
            {
                return new JsonObj().Set("ref_id", refId);
            }

            var fields = SerializeStructChildren(prop, targetObj, ctx, scope, diagWhere, seenManagedRefs);
            seenManagedRefs.Remove(refId);

            return new JsonObj()
                .Set("fields", fields)
                .Set("managed_type", prop.managedReferenceFullTypename)
                .Set("ref_id", refId);
        }
    }
}
