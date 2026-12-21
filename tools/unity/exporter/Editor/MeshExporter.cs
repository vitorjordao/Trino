using System;
using System.Collections.Generic;
using System.IO;
using Unity.Collections;
using UnityEditor;
using UnityEngine;
using UnityEngine.Rendering;

namespace Trino.UnityExport
{
    /// <summary>
    /// Exports Mesh sub-assets (JSON metadata + .tuxb kind 1 binary) and ModelImporter settings
    /// per docs/unity/EXPORT_FORMAT.md §7.1 and §7.3.
    /// </summary>
    internal static class MeshExporter
    {
        public static JsonObj ExportMesh(Mesh mesh, string fileId, string origin, ExportContext ctx, string diagWhere)
        {
            int vertCount = mesh.vertexCount;
            int subMeshCount = mesh.subMeshCount;

            var streams = new List<TuxbStream>();
            var submeshesArr = new JsonArr();
            uint totalIndexCount = 0;
            uint bonesPerVertex = 0;
            int bindPoseCount = 0;
            JsonArr blendShapesArr = null;
            string binHash = null;
            bool readable = true;

            // Only the reading of the mesh is guarded: a mesh Unity cannot hand over is one warning. A
            // failure of the writer (a full disk, a refused permission) is not the mesh's and stops the export.
            try
            {
                // POS (f32 x 3)
                Vector3[] vertices = mesh.vertices;
                if (vertices != null && vertices.Length == vertCount && vertCount > 0)
                {
                    streams.Add(MakeVec3Stream("POS ", vertices));
                }

                // NRM (f32 x 3)
                if (mesh.HasVertexAttribute(VertexAttribute.Normal))
                {
                    Vector3[] normals = mesh.normals;
                    if (normals != null && normals.Length == vertCount)
                    {
                        streams.Add(MakeVec3Stream("NRM ", normals));
                    }
                }

                // TAN (f32 x 4)
                if (mesh.HasVertexAttribute(VertexAttribute.Tangent))
                {
                    Vector4[] tangents = mesh.tangents;
                    if (tangents != null && tangents.Length == vertCount)
                    {
                        streams.Add(MakeVec4Stream("TAN ", tangents));
                    }
                }

                // COL (u8 x 4 or f32 x 4 in mesh's own format)
                if (mesh.HasVertexAttribute(VertexAttribute.Color))
                {
                    VertexAttributeFormat colFmt = mesh.GetVertexAttributeFormat(VertexAttribute.Color);
                    if (colFmt == VertexAttributeFormat.UNorm8)
                    {
                        Color32[] cols32 = mesh.colors32;
                        if (cols32 != null && cols32.Length == vertCount)
                        {
                            byte[] bytes = new byte[vertCount * 4];
                            for (int i = 0; i < vertCount; i++)
                            {
                                bytes[i * 4 + 0] = cols32[i].r;
                                bytes[i * 4 + 1] = cols32[i].g;
                                bytes[i * 4 + 2] = cols32[i].b;
                                bytes[i * 4 + 3] = cols32[i].a;
                            }
                            streams.Add(new TuxbStream("COL ", TuxbElementType.U8, 4, 0, (uint)vertCount, bytes));
                        }
                    }
                    else
                    {
                        Color[] cols = mesh.colors;
                        if (cols != null && cols.Length == vertCount)
                        {
                            streams.Add(MakeColorStream("COL ", cols));
                        }
                    }
                }

                // UV0 .. UV7 (f32 x 2, 3, or 4)
                for (int ch = 0; ch < 8; ch++)
                {
                    VertexAttribute attr = (VertexAttribute)((int)VertexAttribute.TexCoord0 + ch);
                    if (!mesh.HasVertexAttribute(attr)) continue;
                    int dim = mesh.GetVertexAttributeDimension(attr);
                    if (dim < 2 || dim > 4) continue;
                    string tag = "UV" + ch + " ";
                    if (dim == 2)
                    {
                        var list = new List<Vector2>(vertCount);
                        mesh.GetUVs(ch, list);
                        if (list.Count == vertCount) streams.Add(MakeVec2Stream(tag, list));
                    }
                    else if (dim == 3)
                    {
                        var list = new List<Vector3>(vertCount);
                        mesh.GetUVs(ch, list);
                        if (list.Count == vertCount) streams.Add(MakeVec3Stream(tag, list));
                    }
                    else
                    {
                        var list = new List<Vector4>(vertCount);
                        mesh.GetUVs(ch, list);
                        if (list.Count == vertCount) streams.Add(MakeVec4Stream(tag, list));
                    }
                }

                // IDX (u32 x 1): concatenated submeshes in order, base vertex applied.
                var allIndices = new List<uint>();
                for (int s = 0; s < subMeshCount; s++)
                {
                    SubMeshDescriptor smd = mesh.GetSubMesh(s);
                    int[] subIdx = mesh.GetIndices(s, true);
                    uint start = (uint)allIndices.Count;
                    uint count = subIdx != null ? (uint)subIdx.Length : 0u;
                    if (subIdx != null)
                    {
                        for (int k = 0; k < subIdx.Length; k++)
                        {
                            allIndices.Add((uint)subIdx[k]);
                        }
                    }

                    submeshesArr.Add(new JsonObj()
                        .Set("bounds", JsonHelpers.Bounds(smd.bounds))
                        .Set("index_count", count)
                        .Set("index_start", start)
                        .Set("topology", TopologyName(smd.topology)));
                }
                totalIndexCount = (uint)allIndices.Count;
                if (totalIndexCount > 0)
                {
                    byte[] idxBytes = new byte[allIndices.Count * 4];
                    using (var ms = new MemoryStream(idxBytes, true))
                    using (var bw = new BinaryWriter(ms))
                    {
                        for (int i = 0; i < allIndices.Count; i++) bw.Write(allIndices[i]);
                    }
                    streams.Add(new TuxbStream("IDX ", TuxbElementType.U32, 1, 0, totalIndexCount, idxBytes));
                }

                // BIX (u16 x N) and BWT (f32 x N)
                NativeArray<byte> bpv = mesh.GetBonesPerVertex();
                if (bpv.IsCreated && bpv.Length == vertCount && vertCount > 0)
                {
                    byte maxN = 0;
                    for (int i = 0; i < vertCount; i++)
                    {
                        if (bpv[i] > maxN) maxN = bpv[i];
                    }
                    if (maxN > 0)
                    {
                        bonesPerVertex = maxN;
                        NativeArray<BoneWeight1> allWeights = mesh.GetAllBoneWeights();
                        byte[] bixBytes = new byte[vertCount * maxN * 2];
                        byte[] bwtBytes = new byte[vertCount * maxN * 4];
                        var tmp = new List<BoneWeight1>(maxN);
                        int unweighted = 0;

                        using (var msI = new MemoryStream(bixBytes, true))
                        using (var bwI = new BinaryWriter(msI))
                        using (var msW = new MemoryStream(bwtBytes, true))
                        using (var bwW = new BinaryWriter(msW))
                        {
                            int cursor = 0;
                            for (int v = 0; v < vertCount; v++)
                            {
                                int n = bpv[v];
                                if (n == 0) unweighted++;
                                tmp.Clear();
                                for (int k = 0; k < n; k++) tmp.Add(allWeights[cursor + k]);
                                cursor += n;
                                // Ensure heaviest first (deterministic tie-break by boneIndex).
                                tmp.Sort((a, b) =>
                                {
                                    int cmp = b.weight.CompareTo(a.weight);
                                    return cmp != 0 ? cmp : a.boneIndex.CompareTo(b.boneIndex);
                                });
                                for (int k = 0; k < maxN; k++)
                                {
                                    if (k < n)
                                    {
                                        bwI.Write((ushort)tmp[k].boneIndex);
                                        bwW.Write(tmp[k].weight);
                                    }
                                    else
                                    {
                                        bwI.Write((ushort)0);
                                        bwW.Write(0f);
                                    }
                                }
                            }
                        }

                        streams.Add(new TuxbStream("BIX ", TuxbElementType.U16, maxN, 0, (uint)vertCount, bixBytes));
                        streams.Add(new TuxbStream("BWT ", TuxbElementType.F32, maxN, 0, (uint)vertCount, bwtBytes));
                        if (unweighted > 0)
                        {
                            // Spec §7.1: such a vertex keeps its `maxN` slots, all of bone 0 with weight 0.
                            ctx.AddDiagnostic("warning", "unweighted_vertex", diagWhere,
                                $"{unweighted} vertex(es) of mesh '{mesh.name}' have no bone influence: "
                                + "their weights are all 0 and they follow no bone");
                        }
                    }
                }

                // BIND (f32 x 12)
                Matrix4x4[] bindposes = mesh.bindposes;
                if (bindposes != null && bindposes.Length > 0)
                {
                    bindPoseCount = bindposes.Length;
                    byte[] bindBytes = new byte[bindPoseCount * 12 * 4];
                    using (var ms = new MemoryStream(bindBytes, true))
                    using (var bw = new BinaryWriter(ms))
                    {
                        for (int i = 0; i < bindPoseCount; i++)
                        {
                            Matrix4x4 m = bindposes[i];
                            if (!JsonHelpers.IsAffineMatrix(m))
                            {
                                ctx.AddDiagnostic("warning", "non_affine_matrix", diagWhere,
                                    $"Non-affine bindpose[{i}] on mesh '{mesh.name}'");
                            }
                            bw.Write(m.m00); bw.Write(m.m01); bw.Write(m.m02); bw.Write(m.m03);
                            bw.Write(m.m10); bw.Write(m.m11); bw.Write(m.m12); bw.Write(m.m13);
                            bw.Write(m.m20); bw.Write(m.m21); bw.Write(m.m22); bw.Write(m.m23);
                        }
                    }
                    streams.Add(new TuxbStream("BIND", TuxbElementType.F32, 12, 0, (uint)bindPoseCount, bindBytes));
                }

                // Blend shapes (BSDP, BSDN, BSDT in ascending frame index)
                int shapeCount = mesh.blendShapeCount;
                if (shapeCount > 0)
                {
                    blendShapesArr = new JsonArr();
                    ushort frameIndex = 0;
                    var deltaPos = new Vector3[vertCount];
                    var deltaNrm = new Vector3[vertCount];
                    var deltaTan = new Vector3[vertCount];

                    for (int s = 0; s < shapeCount; s++)
                    {
                        int fc = mesh.GetBlendShapeFrameCount(s);
                        var framesArr = new JsonArr();
                        for (int f = 0; f < fc; f++)
                        {
                            float w = mesh.GetBlendShapeFrameWeight(s, f);
                            mesh.GetBlendShapeFrameVertices(s, f, deltaPos, deltaNrm, deltaTan);

                            streams.Add(MakeVec3Stream("BSDP", deltaPos, frameIndex));
                            if (HasAnyNonZero(deltaNrm))
                                streams.Add(MakeVec3Stream("BSDN", deltaNrm, frameIndex));
                            if (HasAnyNonZero(deltaTan))
                                streams.Add(MakeVec3Stream("BSDT", deltaTan, frameIndex));

                            framesArr.Add(new JsonObj()
                                .Set("index", (uint)frameIndex)
                                .Set("weight", w));
                            frameIndex++;
                        }
                        blendShapesArr.Add(new JsonObj()
                            .Set("frames", framesArr)
                            .Set("name", mesh.GetBlendShapeName(s)));
                    }
                }

            }
            catch (Exception ex) when (!(ex is IOException))
            {
                ctx.AddDiagnostic("warning", "unreadable_mesh", diagWhere,
                    $"Could not read mesh '{mesh.name}': {ex.Message}");
                readable = false;
            }

            if (readable)
            {
                binHash = ctx.Bins.Write(TuxbKind.Mesh, streams);
            }

            var entry = new JsonObj()
                .Set("bind_pose_count", (uint)bindPoseCount)
                .Set("bones_per_vertex", bonesPerVertex)
                .Set("bounds", JsonHelpers.Bounds(mesh.bounds))
                .Set("data", binHash != null ? (JsonNode)new JsonStr(binHash) : JsonNull.Instance)
                .Set("file_id", fileId)
                .Set("index_count", totalIndexCount)
                .Set("name", mesh.name)
                .Set("origin", origin)
                .Set("readable", mesh.isReadable)
                .Set("source_index_format", mesh.indexFormat == IndexFormat.UInt32 ? 32u : 16u)
                .Set("submeshes", submeshesArr)
                .Set("vertex_count", (uint)vertCount);

            if (blendShapesArr != null)
            {
                entry.Set("blend_shapes", blendShapesArr);
            }

            return entry;
        }

        public static JsonObj ExportModelImportSettings(ModelImporter mi, ExportContext ctx, string diagWhere)
        {
            var extObjs = new JsonArr();
            Dictionary<AssetImporter.SourceAssetIdentifier, UnityEngine.Object> map = mi.GetExternalObjectMap();
            if (map != null && map.Count > 0)
            {
                var list = new List<KeyValuePair<AssetImporter.SourceAssetIdentifier, UnityEngine.Object>>(map);
                list.Sort((a, b) =>
                {
                    int cmp = string.Compare(a.Key.type?.FullName ?? "", b.Key.type?.FullName ?? "", StringComparison.Ordinal);
                    return cmp != 0 ? cmp : string.Compare(a.Key.name ?? "", b.Key.name ?? "", StringComparison.Ordinal);
                });
                for (int i = 0; i < list.Count; i++)
                {
                    var kv = list[i];
                    extObjs.Add(new JsonObj()
                        .Set("name", kv.Key.name ?? "")
                        .Set("target", ctx.MakeReference(kv.Value, null, false, diagWhere))
                        .Set("type", kv.Key.type != null ? (kv.Key.type.FullName ?? kv.Key.type.Name) : ""));
                }
            }

            return new JsonObj()
                .Set("animation_type", ModelAnimTypeName(mi.animationType))
                .Set("bake_axis_conversion", mi.bakeAxisConversion)
                .Set("external_objects", extObjs)
                .Set("file_scale", mi.fileScale)
                .Set("global_scale", mi.globalScale)
                .Set("import_animation", mi.importAnimation)
                .Set("import_blend_shapes", mi.importBlendShapes)
                .Set("index_format", IndexFormatName(mi.indexFormat))
                .Set("material_import_mode", MaterialImportModeName(mi.materialImportMode))
                .Set("max_bones_per_vertex", (uint)mi.maxBonesPerVertex)
                .Set("mesh_compression", JsonHelpers.EnumSnake(mi.meshCompression))
                .Set("normals", JsonHelpers.EnumSnake(mi.importNormals))
                .Set("optimize_bones", mi.optimizeBones)
                .Set("source_avatar", ctx.MakeReference(mi.sourceAvatar, null, false, diagWhere))
                .Set("tangents", JsonHelpers.EnumSnake(mi.importTangents))
                .Set("use_file_scale", mi.useFileScale)
                .Set("use_file_units", mi.useFileUnits)
                .Set("weld_vertices", mi.weldVertices);
        }

        private static string ModelAnimTypeName(ModelImporterAnimationType t)
        {
            switch (t)
            {
                case ModelImporterAnimationType.None: return "none";
                case ModelImporterAnimationType.Legacy: return "legacy";
                case ModelImporterAnimationType.Generic: return "generic";
                case ModelImporterAnimationType.Human: return "human";
                default: return JsonHelpers.EnumSnake(t);
            }
        }

        private static string IndexFormatName(ModelImporterIndexFormat f)
        {
            switch ((int)f)
            {
                case 0: return "auto";
                case 1: return "uint16";
                case 2: return "uint32";
                default: return ((int)f).ToString(System.Globalization.CultureInfo.InvariantCulture);
            }
        }

        // By value: the enum has an obsolete alias, so its ToString() is not a stable name.
        private static string MaterialImportModeName(ModelImporterMaterialImportMode m)
        {
            switch ((int)m)
            {
                case 0: return "none";
                case 1: return "import_standard";
                case 2: return "import_via_material_description";
                default: return ((int)m).ToString(System.Globalization.CultureInfo.InvariantCulture);
            }
        }

        private static string TopologyName(MeshTopology t)
        {
            switch (t)
            {
                case MeshTopology.Triangles: return "triangles";
                case MeshTopology.Quads: return "quads";
                case MeshTopology.Lines: return "lines";
                case MeshTopology.LineStrip: return "line_strip";
                case MeshTopology.Points: return "points";
                default: return JsonHelpers.EnumSnake(t);
            }
        }

        private static bool HasAnyNonZero(Vector3[] arr)
        {
            for (int i = 0; i < arr.Length; i++)
            {
                if (arr[i].x != 0f || arr[i].y != 0f || arr[i].z != 0f) return true;
            }
            return false;
        }

        private static TuxbStream MakeVec2Stream(string tag, IList<Vector2> data, ushort index = 0)
        {
            byte[] bytes = new byte[data.Count * 2 * 4];
            using (var ms = new MemoryStream(bytes, true))
            using (var bw = new BinaryWriter(ms))
            {
                for (int i = 0; i < data.Count; i++)
                {
                    bw.Write(data[i].x);
                    bw.Write(data[i].y);
                }
            }
            return new TuxbStream(tag, TuxbElementType.F32, 2, index, (uint)data.Count, bytes);
        }

        private static TuxbStream MakeVec3Stream(string tag, IList<Vector3> data, ushort index = 0)
        {
            byte[] bytes = new byte[data.Count * 3 * 4];
            using (var ms = new MemoryStream(bytes, true))
            using (var bw = new BinaryWriter(ms))
            {
                for (int i = 0; i < data.Count; i++)
                {
                    bw.Write(data[i].x);
                    bw.Write(data[i].y);
                    bw.Write(data[i].z);
                }
            }
            return new TuxbStream(tag, TuxbElementType.F32, 3, index, (uint)data.Count, bytes);
        }

        private static TuxbStream MakeVec4Stream(string tag, IList<Vector4> data, ushort index = 0)
        {
            byte[] bytes = new byte[data.Count * 4 * 4];
            using (var ms = new MemoryStream(bytes, true))
            using (var bw = new BinaryWriter(ms))
            {
                for (int i = 0; i < data.Count; i++)
                {
                    bw.Write(data[i].x);
                    bw.Write(data[i].y);
                    bw.Write(data[i].z);
                    bw.Write(data[i].w);
                }
            }
            return new TuxbStream(tag, TuxbElementType.F32, 4, index, (uint)data.Count, bytes);
        }

        private static TuxbStream MakeColorStream(string tag, IList<Color> data, ushort index = 0)
        {
            byte[] bytes = new byte[data.Count * 4 * 4];
            using (var ms = new MemoryStream(bytes, true))
            using (var bw = new BinaryWriter(ms))
            {
                for (int i = 0; i < data.Count; i++)
                {
                    bw.Write(data[i].r);
                    bw.Write(data[i].g);
                    bw.Write(data[i].b);
                    bw.Write(data[i].a);
                }
            }
            return new TuxbStream(tag, TuxbElementType.F32, 4, index, (uint)data.Count, bytes);
        }
    }
}
