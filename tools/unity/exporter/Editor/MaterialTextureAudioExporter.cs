using System;
using System.Collections.Generic;
using System.Globalization;
using System.IO;
using UnityEditor;
using UnityEngine;
using UnityEngine.Rendering;

namespace Trino.UnityExport
{
    /// <summary>
    /// Exports Materials (§9.1), Textures & Sprites (§9.2), Audio (§9.3), and ScriptableObjects (§9.4).
    /// </summary>
    internal static class MaterialTextureAudioExporter
    {
        private static readonly HashSet<string> UrpShaderNames = new HashSet<string>(StringComparer.Ordinal)
        {
            "Universal Render Pipeline/Lit",
            "Universal Render Pipeline/Simple Lit",
            "Universal Render Pipeline/Unlit",
            "Universal Render Pipeline/Baked Lit",
        };

        public static JsonObj ExportMaterial(Material mat, string fileId, ExportContext ctx, string diagWhere)
        {
            ctx.SeenMaterials.Add(mat);
            Shader shader = mat.shader;
            string shaderName = shader != null ? shader.name : "";
            JsonNode shaderRef = ctx.MakeReference(shader, null, false, diagWhere);

            // Keywords (sorted)
            var kwList = new List<string>();
            string[] kws = mat.shaderKeywords;
            if (kws != null)
            {
                for (int i = 0; i < kws.Length; i++)
                {
                    if (!string.IsNullOrEmpty(kws[i])) kwList.Add(kws[i]);
                }
            }
            kwList.Sort(StringComparer.Ordinal);
            var kwArr = new JsonArr();
            for (int i = 0; i < kwList.Count; i++) kwArr.Add(kwList[i]);

            // Disabled passes: what the .mat stores (`disabledShaderPasses`), sorted.
            var disabledList = new List<string>();
            // Custom render queue and overridden stringTagMap from SerializedObject
            int customQueue = -1;
            var tagsArr = new JsonArr();
            using (var so = new SerializedObject(mat))
            {
                SerializedProperty qProp = so.FindProperty("m_CustomRenderQueue");
                if (qProp != null) customQueue = qProp.intValue;

                SerializedProperty disabledProp = so.FindProperty("disabledShaderPasses");
                if (disabledProp != null && disabledProp.isArray)
                {
                    for (int i = 0; i < disabledProp.arraySize; i++)
                    {
                        string passName = disabledProp.GetArrayElementAtIndex(i).stringValue;
                        if (!string.IsNullOrEmpty(passName) && !disabledList.Contains(passName)) disabledList.Add(passName);
                    }
                }

                // A material imported from a model file gets its RenderType tag from the render pipeline the
                // first time something loads it, which a single read of it may or may not see: the same
                // project would export two ways. Its tags are the import's, not the project's: not exported.
                bool importedFromModel = AssetImporter.GetAtPath(AssetDatabase.GetAssetPath(mat)) is ModelImporter;
                SerializedProperty tagMap = importedFromModel ? null : so.FindProperty("stringTagMap");
                if (tagMap != null && tagMap.isArray)
                {
                    var pairs = new List<(string k, string v)>();
                    for (int i = 0; i < tagMap.arraySize; i++)
                    {
                        SerializedProperty entry = tagMap.GetArrayElementAtIndex(i);
                        SerializedProperty first = entry.FindPropertyRelative("first");
                        SerializedProperty second = entry.FindPropertyRelative("second");
                        if (first != null && second != null)
                        {
                            pairs.Add((first.stringValue ?? "", second.stringValue ?? ""));
                        }
                    }
                    pairs.Sort((a, b) => string.Compare(a.k, b.k, StringComparison.Ordinal));
                    for (int i = 0; i < pairs.Count; i++)
                    {
                        tagsArr.Add(new JsonObj()
                            .Set("name", pairs[i].k)
                            .Set("value", pairs[i].v));
                    }
                }
            }

            disabledList.Sort(StringComparer.Ordinal);
            var disabledArr = new JsonArr();
            for (int i = 0; i < disabledList.Count; i++) disabledArr.Add(disabledList[i]);

            // Properties declared by the current shader, in shader order
            var propsArr = new JsonArr();
            var declaredProps = new HashSet<string>(StringComparer.Ordinal);
            if (shader != null)
            {
                int propCount = shader.GetPropertyCount();
                for (int i = 0; i < propCount; i++)
                {
                    string propName = shader.GetPropertyName(i);
                    declaredProps.Add(propName);
                    ShaderPropertyType pType = shader.GetPropertyType(i);
                    ShaderPropertyFlags pFlags = shader.GetPropertyFlags(i);

                    var flagsList = ShaderPropertyFlagNames(pFlags);
                    var flagsArr = new JsonArr();
                    for (int f = 0; f < flagsList.Count; f++) flagsArr.Add(flagsList[f]);

                    var propObj = new JsonObj()
                        .Set("flags", flagsArr)
                        .Set("name", propName);

                    switch (pType)
                    {
                        case ShaderPropertyType.Color:
                            propObj.Set("type", "color");
                            propObj.Set("value", JsonHelpers.Color(mat.GetColor(propName)));
                            break;
                        case ShaderPropertyType.Vector:
                            propObj.Set("type", "vector");
                            propObj.Set("value", JsonHelpers.Vec4(mat.GetVector(propName)));
                            break;
                        case ShaderPropertyType.Float:
                            propObj.Set("type", "float");
                            propObj.Set("value", mat.GetFloat(propName));
                            break;
                        case ShaderPropertyType.Range:
                            Vector2 limits = shader.GetPropertyRangeLimits(i);
                            propObj.Set("type", "range");
                            propObj.Set("min", limits.x);
                            propObj.Set("max", limits.y);
                            propObj.Set("value", mat.GetFloat(propName));
                            break;
                        case ShaderPropertyType.Int:
                            propObj.Set("type", "int");
                            propObj.Set("value", mat.GetInteger(propName));
                            break;
                        case ShaderPropertyType.Texture:
                            propObj.Set("type", "texture");
                            propObj.Set("texture", ctx.MakeReference(mat.GetTexture(propName), null, false, diagWhere));
                            propObj.Set("scale", JsonHelpers.Vec2(mat.GetTextureScale(propName)));
                            propObj.Set("offset", JsonHelpers.Vec2(mat.GetTextureOffset(propName)));
                            propObj.Set("dimension", TexDimName(shader.GetPropertyTextureDimension(i)));
                            break;
                    }
                    propsArr.Add(propObj);
                }
            }

            // Render state from well-known properties
            string cullStr = null;
            if (declaredProps.Contains("_Cull")) cullStr = CullModeName((int)Mathf.Round(mat.GetFloat("_Cull")));
            else if (declaredProps.Contains("_CullMode")) cullStr = CullModeName((int)Mathf.Round(mat.GetFloat("_CullMode")));

            JsonNode zWriteNode = declaredProps.Contains("_ZWrite")
                ? (JsonNode)JsonBool.Of(mat.GetFloat("_ZWrite") != 0f)
                : JsonNull.Instance;
            JsonNode zTestNode = declaredProps.Contains("_ZTest")
                ? (JsonNode)new JsonStr(CompareFuncName((int)Mathf.Round(mat.GetFloat("_ZTest"))))
                : JsonNull.Instance;

            JsonNode srcBlend = declaredProps.Contains("_SrcBlend")
                ? (JsonNode)new JsonStr(BlendModeName((int)Mathf.Round(mat.GetFloat("_SrcBlend"))))
                : JsonNull.Instance;
            JsonNode dstBlend = declaredProps.Contains("_DstBlend")
                ? (JsonNode)new JsonStr(BlendModeName((int)Mathf.Round(mat.GetFloat("_DstBlend"))))
                : JsonNull.Instance;
            JsonNode srcBlendAlpha = declaredProps.Contains("_SrcBlendAlpha")
                ? (JsonNode)new JsonStr(BlendModeName((int)Mathf.Round(mat.GetFloat("_SrcBlendAlpha"))))
                : JsonNull.Instance;
            JsonNode dstBlendAlpha = declaredProps.Contains("_DstBlendAlpha")
                ? (JsonNode)new JsonStr(BlendModeName((int)Mathf.Round(mat.GetFloat("_DstBlendAlpha"))))
                : JsonNull.Instance;

            JsonNode alphaClipNode;
            if (declaredProps.Contains("_AlphaClip"))
                alphaClipNode = JsonBool.Of(mat.GetFloat("_AlphaClip") != 0f || mat.IsKeywordEnabled("_ALPHATEST_ON"));
            else if (mat.IsKeywordEnabled("_ALPHATEST_ON"))
                alphaClipNode = JsonBool.True;
            else
                alphaClipNode = JsonNull.Instance;

            JsonNode cutoffNode = declaredProps.Contains("_Cutoff")
                ? (JsonNode)new JsonFloat(mat.GetFloat("_Cutoff"))
                : JsonNull.Instance;

            var stateObj = new JsonObj()
                .Set("alpha_clip", alphaClipNode)
                .Set("cull", cullStr != null ? (JsonNode)new JsonStr(cullStr) : JsonNull.Instance)
                .Set("cutoff", cutoffNode)
                .Set("dst_blend", dstBlend)
                .Set("dst_blend_alpha", dstBlendAlpha)
                .Set("src_blend", srcBlend)
                .Set("src_blend_alpha", srcBlendAlpha)
                .Set("z_test", zTestNode)
                .Set("z_write", zWriteNode);

            var matEntry = new JsonObj()
                .Set("custom_render_queue", customQueue)
                .Set("disabled_passes", disabledArr)
                .Set("double_sided_gi", mat.doubleSidedGI)
                .Set("file_id", fileId)
                .Set("instancing", mat.enableInstancing)
                .Set("keywords", kwArr)
                .Set("name", mat.name)
                .Set("properties", propsArr)
                .Set("render_queue", mat.renderQueue)
                .Set("shader", new JsonObj()
                    .Set("name", shaderName)
                    .Set("ref", shaderRef))
                .Set("state", stateObj)
                .Set("tags", tagsArr);

            if (mat.parent != null)
            {
                matEntry.Set("parent", ctx.MakeReference(mat.parent, null, false, diagWhere));
            }

            if (UrpShaderNames.Contains(shaderName))
            {
                matEntry.Set("urp", BuildUrpSummary(mat, declaredProps, cullStr, ctx, diagWhere));
            }

            return matEntry;
        }

        private static JsonObj BuildUrpSummary(
            Material mat,
            HashSet<string> declared,
            string cullStr,
            ExportContext ctx,
            string diagWhere)
        {
            string surface = declared.Contains("_Surface")
                ? ((int)Mathf.Round(mat.GetFloat("_Surface")) == 1 ? "transparent" : "opaque")
                : "opaque";

            string blend = "alpha";
            if (declared.Contains("_Blend"))
            {
                switch ((int)Mathf.Round(mat.GetFloat("_Blend")))
                {
                    case 0: blend = "alpha"; break;
                    case 1: blend = "premultiply"; break;
                    case 2: blend = "additive"; break;
                    case 3: blend = "multiply"; break;
                }
            }

            JsonNode baseMapNode = JsonNull.Instance;
            if (declared.Contains("_BaseMap"))
            {
                baseMapNode = new JsonObj()
                    .Set("offset", JsonHelpers.Vec2(mat.GetTextureOffset("_BaseMap")))
                    .Set("scale", JsonHelpers.Vec2(mat.GetTextureScale("_BaseMap")))
                    .Set("texture", ctx.MakeReference(mat.GetTexture("_BaseMap"), null, false, diagWhere));
            }

            return new JsonObj()
                .Set("base_color", declared.Contains("_BaseColor") ? (JsonNode)JsonHelpers.Color(mat.GetColor("_BaseColor")) : JsonNull.Instance)
                .Set("base_map", baseMapNode)
                .Set("blend", blend)
                .Set("bump_scale", declared.Contains("_BumpScale") ? (JsonNode)new JsonFloat(mat.GetFloat("_BumpScale")) : JsonNull.Instance)
                .Set("double_sided", string.Equals(cullStr, "off", StringComparison.Ordinal))
                .Set("emission", mat.IsKeywordEnabled("_EMISSION"))
                .Set("emission_color", declared.Contains("_EmissionColor") ? (JsonNode)JsonHelpers.Color(mat.GetColor("_EmissionColor")) : JsonNull.Instance)
                .Set("emission_map", declared.Contains("_EmissionMap") ? ctx.MakeReference(mat.GetTexture("_EmissionMap"), null, false, diagWhere) : JsonNull.Instance)
                .Set("metallic", declared.Contains("_Metallic") ? (JsonNode)new JsonFloat(mat.GetFloat("_Metallic")) : JsonNull.Instance)
                .Set("metallic_gloss_map", declared.Contains("_MetallicGlossMap") ? ctx.MakeReference(mat.GetTexture("_MetallicGlossMap"), null, false, diagWhere) : JsonNull.Instance)
                .Set("normal_map", declared.Contains("_BumpMap") ? ctx.MakeReference(mat.GetTexture("_BumpMap"), null, false, diagWhere) : JsonNull.Instance)
                .Set("occlusion_map", declared.Contains("_OcclusionMap") ? ctx.MakeReference(mat.GetTexture("_OcclusionMap"), null, false, diagWhere) : JsonNull.Instance)
                .Set("occlusion_strength", declared.Contains("_OcclusionStrength") ? (JsonNode)new JsonFloat(mat.GetFloat("_OcclusionStrength")) : JsonNull.Instance)
                .Set("queue_offset", declared.Contains("_QueueOffset") ? (JsonNode)new JsonInt((int)Mathf.Round(mat.GetFloat("_QueueOffset"))) : JsonNull.Instance)
                .Set("receive_shadows", declared.Contains("_ReceiveShadows") ? (JsonNode)JsonBool.Of(mat.GetFloat("_ReceiveShadows") != 0f) : JsonNull.Instance)
                .Set("smoothness", declared.Contains("_Smoothness") ? (JsonNode)new JsonFloat(mat.GetFloat("_Smoothness")) : JsonNull.Instance)
                .Set("surface", surface);
        }

        public static JsonObj ExportTexture(
            Texture tex,
            string fileId,
            string assetPath,
            string slug,
            string guid,
            TextureImporter importer,
            ExportContext ctx,
            string diagWhere)
        {
            int width = tex.width;
            int height = tex.height;
            int sourceWidth = width;
            int sourceHeight = height;

            if (importer != null)
            {
                importer.GetSourceTextureWidthAndHeight(out int sw, out int sh);
                if (sw > 0 && sh > 0)
                {
                    sourceWidth = sw;
                    sourceHeight = sh;
                }
            }

            string formatStr = tex is Texture2D t2
                ? JsonHelpers.EnumName(t2.format)
                : JsonHelpers.EnumName(tex.graphicsFormat);
            uint mipCount = (uint)tex.mipmapCount;

            // Width, height, format and mip count are what the importer makes for the Editor's active
            // build target (spec §4.1 `build_target`, §9.2): say so when that target has settings of
            // its own, because another target would give other numbers.
            if (importer != null)
            {
                TextureImporterPlatformSettings active = importer.GetPlatformTextureSettings(ctx.ImporterPlatformName);
                if (active != null && active.overridden)
                {
                    ctx.AddDiagnostic("info", "platform_override", diagWhere,
                        $"Texture '{tex.name}' has import settings of its own for the {ctx.ImporterPlatformName} "
                        + $"platform (max size {active.maxTextureSize}, format {JsonHelpers.EnumName(active.format)}): "
                        + "width, height, format and mip_count are as imported for it.");
                }
            }

            string ext = Path.GetExtension(assetPath ?? "").ToLowerInvariant();
            string sourceFile = string.IsNullOrEmpty(assetPath) ? null : ExportContext.PhysicalPath(assetPath);
            bool canCopySource = CopiedImageExtensions.Contains(ext) && sourceFile != null && File.Exists(sourceFile);

            string relImagePath = null;
            string origin = "none";

            string texturesDir = Path.Combine(ctx.Options.OutDir, "textures");
            Directory.CreateDirectory(texturesDir);

            if (canCopySource)
            {
                string fileName = $"{slug}.{guid}{ext}";
                relImagePath = $"textures/{fileName}";
                File.Copy(sourceFile, Path.Combine(texturesDir, fileName), true);
                origin = "source";
            }
            else
            {
                string readbackExt = null;
                byte[] bytes = tex is Texture2D ? ReadbackTexture(tex, out readbackExt) : null;
                if (bytes != null)
                {
                    string fileName = $"{slug}.{guid}.{fileId}.{readbackExt}";
                    relImagePath = $"textures/{fileName}";
                    File.WriteAllBytes(Path.Combine(texturesDir, fileName), bytes);
                    origin = "readback";
                }
                else
                {
                    ctx.AddDiagnostic("warning", "unreadable_texture", diagWhere,
                        $"No image for texture '{tex.name}' ({tex.GetType().Name}): its source is not one of "
                        + "png, jpg, tga, psd, tif, exr or hdr and it could not be read back");
                }
            }

            return new JsonObj()
                .Set("file_id", fileId)
                .Set("format", formatStr)
                .Set("height", (uint)height)
                .Set("image", relImagePath != null ? (JsonNode)new JsonStr(relImagePath) : JsonNull.Instance)
                .Set("image_origin", origin)
                .Set("mip_count", mipCount)
                .Set("name", tex.name)
                .Set("source_height", (uint)sourceHeight)
                .Set("source_width", (uint)sourceWidth)
                .Set("width", (uint)width);
        }

        /// <summary>Source image formats copied byte for byte (spec §9.2).</summary>
        private static readonly HashSet<string> CopiedImageExtensions = new HashSet<string>(StringComparer.Ordinal)
        {
            ".png", ".jpg", ".jpeg", ".tga", ".psd", ".tif", ".tiff", ".exr", ".hdr",
        };

        /// <summary>
        /// The imported pixels as an image file: a PNG, or an EXR for a texture of a float format
        /// (a PNG would clamp it to 8 bits). <c>extension</c> is the file's, without the dot.
        /// </summary>
        private static byte[] ReadbackTexture(Texture tex, out string extension)
        {
            extension = "png";
            bool hdr = UnityEngine.Experimental.Rendering.GraphicsFormatUtility.IsFloatFormat(tex.graphicsFormat)
                || UnityEngine.Experimental.Rendering.GraphicsFormatUtility.IsHalfFormat(tex.graphicsFormat);

            if (tex is Texture2D t2 && t2.isReadable)
            {
                try
                {
                    byte[] direct = hdr ? t2.EncodeToEXR() : t2.EncodeToPNG();
                    if (direct != null && direct.Length > 0)
                    {
                        extension = hdr ? "exr" : "png";
                        return direct;
                    }
                }
                catch { /* fall back to RT blit */ }
            }

            if (SystemInfo.graphicsDeviceType == UnityEngine.Rendering.GraphicsDeviceType.Null)
            {
                return null; // -nographics: nothing to blit with
            }

            RenderTexture prev = RenderTexture.active;
            bool srgb = !hdr && UnityEngine.Experimental.Rendering.GraphicsFormatUtility.IsSRGBFormat(tex.graphicsFormat);
            RenderTexture rt = RenderTexture.GetTemporary(tex.width, tex.height, 0,
                hdr ? RenderTextureFormat.ARGBFloat : RenderTextureFormat.ARGB32,
                srgb ? RenderTextureReadWrite.sRGB : RenderTextureReadWrite.Linear);
            try
            {
                Graphics.Blit(tex, rt);
                RenderTexture.active = rt;
                var copy = new Texture2D(tex.width, tex.height, hdr ? TextureFormat.RGBAFloat : TextureFormat.RGBA32, false, false);
                copy.ReadPixels(new Rect(0, 0, tex.width, tex.height), 0, 0);
                copy.Apply();
                byte[] bytes = hdr ? copy.EncodeToEXR() : copy.EncodeToPNG();
                UnityEngine.Object.DestroyImmediate(copy);
                extension = hdr ? "exr" : "png";
                return bytes;
            }
            catch
            {
                return null;
            }
            finally
            {
                RenderTexture.active = prev;
                RenderTexture.ReleaseTemporary(rt);
            }
        }

        public static JsonObj ExportTextureImportSettings(TextureImporter ti)
        {
            // One entry per platform the importer stores settings for (the .meta's
            // `platformSettings`), sorted by name; the default platform is the fields beside it.
            var targets = new List<string>();
            using (var so = new SerializedObject(ti))
            {
                SerializedProperty ps = so.FindProperty("m_PlatformSettings");
                if (ps != null && ps.isArray)
                {
                    for (int i = 0; i < ps.arraySize; i++)
                    {
                        SerializedProperty bt = ps.GetArrayElementAtIndex(i).FindPropertyRelative("m_BuildTarget");
                        string name = bt != null ? bt.stringValue : null;
                        if (!string.IsNullOrEmpty(name) && name != "DefaultTexturePlatform" && !targets.Contains(name))
                        {
                            targets.Add(name);
                        }
                    }
                }
            }
            targets.Sort(StringComparer.Ordinal);

            var platformsArr = new JsonArr();
            for (int i = 0; i < targets.Count; i++)
            {
                TextureImporterPlatformSettings ps = ti.GetPlatformTextureSettings(targets[i]);
                platformsArr.Add(new JsonObj()
                    .Set("compression", JsonHelpers.EnumSnake(ps.textureCompression))
                    .Set("format", JsonHelpers.EnumName(ps.format))
                    .Set("max_size", (uint)ps.maxTextureSize)
                    .Set("overridden", ps.overridden)
                    .Set("target", targets[i]));
            }

            return new JsonObj()
                .Set("alpha_is_transparency", ti.alphaIsTransparency)
                .Set("alpha_source", TextureAlphaSourceName(ti.alphaSource))
                .Set("aniso", ti.anisoLevel)
                .Set("compression", JsonHelpers.EnumSnake(ti.textureCompression))
                .Set("filter", JsonHelpers.EnumSnake(ti.filterMode))
                .Set("max_size", (uint)ti.maxTextureSize)
                .Set("mipmaps", ti.mipmapEnabled)
                .Set("npot_scale", JsonHelpers.EnumSnake(ti.npotScale))
                .Set("pixels_per_unit", ti.spritePixelsPerUnit)
                .Set("platforms", platformsArr)
                .Set("readable", ti.isReadable)
                .Set("shape", TextureShapeName(ti.textureShape))
                .Set("sprite_mode", SpriteModeName(ti.spriteImportMode))
                .Set("srgb", ti.sRGBTexture)
                .Set("type", TextureTypeName(ti.textureType))
                .Set("wrap_u", JsonHelpers.EnumSnake(ti.wrapModeU))
                .Set("wrap_v", JsonHelpers.EnumSnake(ti.wrapModeV))
                .Set("wrap_w", JsonHelpers.EnumSnake(ti.wrapModeW));
        }

        /// <summary>
        /// A sprite (spec §9.2). Its rect, pivot and border are the importer's own, in pixels of the
        /// source file (<c>source_width</c> × <c>source_height</c> of the texture), so a platform's
        /// maximum texture size does not move them: <c>Sprite.rect</c> is in imported pixels.
        /// </summary>
        public static JsonObj ExportSprite(Sprite sp, string fileId, TextureImporter importer, ExportContext ctx, string diagWhere)
        {
            Rect rect = sp.rect;
            float pixelsPerUnit = sp.pixelsPerUnit;
            Vector4 border = sp.border;
            Vector2 pivotNorm = new Vector2(
                rect.width > 0f ? sp.pivot.x / rect.width : 0.5f,
                rect.height > 0f ? sp.pivot.y / rect.height : 0.5f);

            if (importer != null)
            {
                importer.GetSourceTextureWidthAndHeight(out int sw, out int sh);
                Texture imported = sp.texture;
                if (sw > 0 && sh > 0 && imported != null)
                {
                    // `Sprite.pixelsPerUnit` is that of the imported pixels (halved when the texture is
                    // imported at half size, so the sprite keeps its size in the world): with the rect in
                    // the source's pixels, the source's value gives the same size in units.
                    pixelsPerUnit = importer.spritePixelsPerUnit;
                    bool found = false;
                    if (importer.spriteImportMode == SpriteImportMode.Single)
                    {
                        rect = new Rect(0f, 0f, sw, sh);
                        border = importer.spriteBorder;
                        pivotNorm = importer.spritePivot;
                        found = true;
                    }
                    else if (importer.spriteImportMode == SpriteImportMode.Multiple)
                    {
#pragma warning disable CS0618 // TextureImporter.spritesheet: the sprite editor's data provider needs another package
                        SpriteMetaData[] sheet = importer.spritesheet;
#pragma warning restore CS0618
                        foreach (SpriteMetaData meta in sheet)
                        {
                            if (!string.Equals(meta.name, sp.name, StringComparison.Ordinal)) continue;
                            rect = meta.rect;
                            border = meta.border;
                            pivotNorm = SpritePivot(meta);
                            found = true;
                            break;
                        }
                    }
                    if (!found && (imported.width != sw || imported.height != sh))
                    {
                        // A polygon sprite, or one the sprite sheet lost: scale the imported rect back.
                        float kx = (float)sw / imported.width;
                        float ky = (float)sh / imported.height;
                        rect = new Rect(rect.x * kx, rect.y * ky, rect.width * kx, rect.height * ky);
                        border = new Vector4(border.x * kx, border.y * ky, border.z * kx, border.w * ky);
                    }
                }
            }

            return new JsonObj()
                .Set("border", JsonHelpers.Vec4(border))
                .Set("file_id", fileId)
                .Set("name", sp.name)
                .Set("pixels_per_unit", pixelsPerUnit)
                .Set("pivot", JsonHelpers.Vec2(pivotNorm))
                .Set("rect", JsonHelpers.Rect(rect))
                .Set("texture", ctx.MakeReference(sp.texture, null, false, diagWhere));
        }

        private static Vector2 SpritePivot(SpriteMetaData meta)
        {
            switch (meta.alignment)
            {
                case (int)SpriteAlignment.TopLeft: return new Vector2(0f, 1f);
                case (int)SpriteAlignment.TopCenter: return new Vector2(0.5f, 1f);
                case (int)SpriteAlignment.TopRight: return new Vector2(1f, 1f);
                case (int)SpriteAlignment.LeftCenter: return new Vector2(0f, 0.5f);
                case (int)SpriteAlignment.Center: return new Vector2(0.5f, 0.5f);
                case (int)SpriteAlignment.RightCenter: return new Vector2(1f, 0.5f);
                case (int)SpriteAlignment.BottomLeft: return new Vector2(0f, 0f);
                case (int)SpriteAlignment.BottomCenter: return new Vector2(0.5f, 0f);
                case (int)SpriteAlignment.BottomRight: return new Vector2(1f, 0f);
                default: return meta.pivot; // Custom
            }
        }

        public static JsonObj ExportAudioClip(
            AudioClip clip,
            string fileId,
            string assetPath,
            string slug,
            string guid,
            AudioImporter importer,
            ExportContext ctx,
            string diagWhere)
        {
            string ext = Path.GetExtension(assetPath ?? "").ToLowerInvariant();
            if (string.IsNullOrEmpty(ext)) ext = ".bin";
            string fileName = $"{slug}.{guid}{ext}";
            string relPath = $"audio/{fileName}";
            string audioDir = Path.Combine(ctx.Options.OutDir, "audio");
            Directory.CreateDirectory(audioDir);

            string srcFull = ExportContext.PhysicalPath(assetPath);
            if (File.Exists(srcFull))
            {
                File.Copy(srcFull, Path.Combine(audioDir, fileName), true);
            }
            else
            {
                ctx.AddDiagnostic("warning", "unreadable_asset", diagWhere,
                    $"The source file of audio clip '{clip.name}' ({assetPath}) is not on disk: it is not in the export.");
            }

            // Frequency and samples are what the importer makes for the active build target.
            if (importer != null && importer.ContainsSampleSettingsOverride(ctx.ImporterPlatformName))
            {
                ctx.AddDiagnostic("info", "platform_override", diagWhere,
                    $"Audio clip '{clip.name}' has sample settings of its own for the {ctx.ImporterPlatformName} "
                    + "platform: frequency and samples are as imported for it.");
            }

            return new JsonObj()
                .Set("channels", (uint)clip.channels)
                .Set("file", relPath)
                .Set("file_id", fileId)
                .Set("frequency", (uint)clip.frequency)
                .Set("length", clip.length)
                .Set("name", clip.name)
                .Set("samples", (uint)clip.samples);
        }

        public static JsonObj ExportAudioImportSettings(AudioImporter ai)
        {
            AudioImporterSampleSettings ss = ai.defaultSampleSettings;
            return new JsonObj()
                .Set("ambisonic", ai.ambisonic)
                .Set("compression_format", JsonHelpers.EnumSnake(ss.compressionFormat))
                .Set("force_to_mono", ai.forceToMono)
                .Set("load_in_background", ai.loadInBackground)
                .Set("load_type", JsonHelpers.EnumSnake(ss.loadType))
                .Set("preload", ss.preloadAudioData)
                .Set("quality", ss.quality)
                .Set("sample_rate_override", ss.sampleRateOverride)
                .Set("sample_rate_setting", JsonHelpers.EnumSnake(ss.sampleRateSetting));
        }

        public static JsonObj ExportScriptableObject(ScriptableObject so, string fileId, ExportContext ctx, DocumentScope scope, string diagWhere)
        {
            using (ctx.RootsOnly())
            {
                return new JsonObj()
                    .Set("fields", FieldSerializer.SerializeObjectFields(so, ctx, scope, diagWhere))
                    .Set("file_id", fileId)
                    .Set("name", so.name)
                    .Set("script", ComponentExporter.ExportScriptMeta(so, ctx));
            }
        }

        /// <summary>
        /// Any other native asset object (a physics material, an avatar mask): its type and its dump (§9.5).
        /// </summary>
        public static JsonObj ExportNativeObject(UnityEngine.Object obj, string fileId, ExportContext ctx, DocumentScope scope, string diagWhere)
        {
            using (ctx.RootsOnly())
            {
                return new JsonObj()
                    .Set("fields", FieldSerializer.SerializeObjectFields(obj, ctx, scope, diagWhere))
                    .Set("file_id", fileId)
                    .Set("name", obj.name)
                    .Set("type", ExportContext.GetTypeName(obj));
            }
        }

        private static List<string> ShaderPropertyFlagNames(ShaderPropertyFlags flags)
        {
            var list = new List<string>();
            if ((flags & ShaderPropertyFlags.HideInInspector) != 0) list.Add("hide_in_inspector");
            if ((flags & ShaderPropertyFlags.PerRendererData) != 0) list.Add("per_renderer_data");
            if ((flags & ShaderPropertyFlags.NoScaleOffset) != 0) list.Add("no_scale_offset");
            if ((flags & ShaderPropertyFlags.Normal) != 0) list.Add("normal");
            if ((flags & ShaderPropertyFlags.HDR) != 0) list.Add("hdr");
            if ((flags & ShaderPropertyFlags.Gamma) != 0) list.Add("gamma");
            if ((flags & ShaderPropertyFlags.NonModifiableTextureData) != 0) list.Add("non_modifiable_texture_data");
            if ((flags & ShaderPropertyFlags.MainTexture) != 0) list.Add("main_texture");
            if ((flags & ShaderPropertyFlags.MainColor) != 0) list.Add("main_color");
            list.Sort(StringComparer.Ordinal);
            return list;
        }

        private static string TexDimName(TextureDimension dim)
        {
            switch (dim)
            {
                case TextureDimension.Tex2D: return "2d";
                case TextureDimension.Tex3D: return "3d";
                case TextureDimension.Cube: return "cube";
                case TextureDimension.Tex2DArray: return "2d_array";
                case TextureDimension.CubeArray: return "cube_array";
                default: return JsonHelpers.EnumSnake(dim);
            }
        }

        private static string CullModeName(int v)
        {
            switch (v)
            {
                case 0: return "off";
                case 1: return "front";
                case 2: return "back";
                default: return v.ToString(CultureInfo.InvariantCulture);
            }
        }

        private static string CompareFuncName(int v)
        {
            if (Enum.IsDefined(typeof(CompareFunction), v))
                return JsonHelpers.EnumSnake((CompareFunction)v);
            return v.ToString(CultureInfo.InvariantCulture);
        }

        private static string BlendModeName(int v)
        {
            if (Enum.IsDefined(typeof(BlendMode), v))
                return JsonHelpers.EnumSnake((BlendMode)v);
            return v.ToString(CultureInfo.InvariantCulture);
        }

        private static string TextureAlphaSourceName(TextureImporterAlphaSource s)
        {
            switch (s)
            {
                case TextureImporterAlphaSource.None: return "none";
                case TextureImporterAlphaSource.FromInput: return "from_input";
                case TextureImporterAlphaSource.FromGrayScale: return "from_gray_scale";
                default: return JsonHelpers.EnumSnake(s);
            }
        }

        private static string TextureShapeName(TextureImporterShape s)
        {
            switch (s)
            {
                case TextureImporterShape.Texture2D: return "2d";
                case TextureImporterShape.TextureCube: return "cube";
                case TextureImporterShape.Texture2DArray: return "2d_array";
                case TextureImporterShape.Texture3D: return "3d";
                default: return JsonHelpers.EnumSnake(s);
            }
        }

        private static string SpriteModeName(SpriteImportMode m)
        {
            switch (m)
            {
                case SpriteImportMode.None: return "none";
                case SpriteImportMode.Single: return "single";
                case SpriteImportMode.Multiple: return "multiple";
                case SpriteImportMode.Polygon: return "polygon";
                default: return JsonHelpers.EnumSnake(m);
            }
        }

        private static string TextureTypeName(TextureImporterType t)
        {
            switch (t)
            {
                case TextureImporterType.Default: return "default";
                case TextureImporterType.NormalMap: return "normal_map";
                case TextureImporterType.GUI: return "gui";
                case TextureImporterType.Sprite: return "sprite";
                case TextureImporterType.Cursor: return "cursor";
                case TextureImporterType.Cookie: return "cookie";
                case TextureImporterType.Lightmap: return "lightmap";
                case TextureImporterType.SingleChannel: return "single_channel";
                case TextureImporterType.Shadowmask: return "shadowmask";
                case TextureImporterType.DirectionalLightmap: return "directional_lightmap";
                default: return JsonHelpers.EnumSnake(t);
            }
        }
    }
}
