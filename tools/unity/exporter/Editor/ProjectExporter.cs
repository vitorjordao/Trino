using System;
using System.Collections.Generic;
using System.IO;
using UnityEditor;
using UnityEngine;
using UnityEngine.Rendering;

namespace Trino.UnityExport
{
    /// <summary>
    /// Exports project.json per docs/unity/EXPORT_FORMAT.md §4.2.
    /// </summary>
    internal static class ProjectExporter
    {
        public static void ExportProjectSettings(ExportContext ctx)
        {
            using (ctx.RootsOnly())
            {
                Write(ctx);
            }
        }

        // The scripting property is deprecated; the project setting is still stored.
        private static bool AutoSyncTransforms()
        {
            UnityEngine.Object[] dyn = AssetDatabase.LoadAllAssetsAtPath("ProjectSettings/DynamicsManager.asset");
            if (dyn == null || dyn.Length == 0 || dyn[0] == null) return false;
            using (var so = new SerializedObject(dyn[0]))
            {
                SerializedProperty p = so.FindProperty("m_AutoSyncTransforms");
                return p != null && p.boolValue;
            }
        }

        private static void Write(ExportContext ctx)
        {
            // Render pipeline: the one the active quality level uses, else the project's default
            // (what a player at that level renders with; the other levels' are in `quality.levels`).
            RenderPipelineAsset rp = QualitySettings.renderPipeline != null
                ? QualitySettings.renderPipeline
                : GraphicsSettings.defaultRenderPipeline;
            string rpName = rp != null ? ExportContext.GetTypeName(rp) : "builtin";
            JsonNode rpAsset = ctx.MakeReference(rp, null, false, "project.json");

            var rpObj = new JsonObj()
                .Set("asset", rpAsset)
                .Set("name", rpName);

            // Physics
            var physicsObj = new JsonObj()
                .Set("auto_sync_transforms", AutoSyncTransforms())
                .Set("bounce_threshold", Physics.bounceThreshold)
                .Set("default_contact_offset", Physics.defaultContactOffset)
                .Set("default_solver_iterations", Physics.defaultSolverIterations)
                .Set("gravity", JsonHelpers.Vec3(Physics.gravity))
                .Set("queries_hit_triggers", Physics.queriesHitTriggers)
                .Set("simulation_mode", JsonHelpers.EnumSnake(Physics.simulationMode))
                .Set("sleep_threshold", Physics.sleepThreshold);

            // Time
            var timeObj = new JsonObj()
                .Set("fixed_timestep", Time.fixedDeltaTime)
                .Set("maximum_allowed_timestep", Time.maximumDeltaTime)
                .Set("time_scale", Time.timeScale);

            // Layers (32)
            var layersArr = new JsonArr();
            for (int i = 0; i < 32; i++)
            {
                layersArr.Add(LayerMask.LayerToName(i) ?? "");
            }

            // Collision matrix (32 u32 bitmasks: bit j set when layers i and j collide)
            var matrixArr = new JsonArr();
            for (int i = 0; i < 32; i++)
            {
                uint row = 0;
                for (int j = 0; j < 32; j++)
                {
                    if (!Physics.GetIgnoreLayerCollision(i, j))
                    {
                        row |= (1u << j);
                    }
                }
                matrixArr.Add(row);
            }

            // Tags, built-ins included, in Unity's order.
            var tagsArr = new JsonArr();
            string[] allTags = UnityEditorInternal.InternalEditorUtility.tags;
            for (int i = 0; i < allTags.Length; i++) tagsArr.Add(allTags[i]);

            // Sorting layers
            var sortingArr = new JsonArr();
            SortingLayer[] sLayers = SortingLayer.layers;
            for (int i = 0; i < sLayers.Length; i++)
            {
                sortingArr.Add(new JsonObj()
                    .Set("name", sLayers[i].name)
                    .Set("unique_id", sLayers[i].id));
            }

            // Quality settings
            var levelsArr = new JsonArr();
            UnityEngine.Object[] qualityAssets = AssetDatabase.LoadAllAssetsAtPath("ProjectSettings/QualitySettings.asset");
            if (qualityAssets != null && qualityAssets.Length > 0 && qualityAssets[0] != null)
            {
                using (var so = new SerializedObject(qualityAssets[0]))
                {
                    SerializedProperty qsArr = so.FindProperty("m_QualitySettings");
                    if (qsArr != null && qsArr.isArray)
                    {
                        for (int i = 0; i < qsArr.arraySize; i++)
                        {
                            SerializedProperty lvl = qsArr.GetArrayElementAtIndex(i);
                            SerializedProperty nameProp = lvl.FindPropertyRelative("name");
                            SerializedProperty rpProp = lvl.FindPropertyRelative("customRenderPipeline");
                            UnityEngine.Object lvlRp = rpProp != null ? rpProp.objectReferenceValue : null;
                            var seenManaged = new HashSet<long>();
                            JsonArr fields = FieldSerializer.SerializeStructChildren(lvl, qualityAssets[0], ctx, null, "project.json", seenManaged);

                            levelsArr.Add(new JsonObj()
                                .Set("fields", fields)
                                .Set("name", nameProp != null ? (nameProp.stringValue ?? "") : "")
                                .Set("render_pipeline", ctx.MakeReference(lvlRp, null, false, "project.json")));
                        }
                    }
                }
            }

            var qualityObj = new JsonObj()
                .Set("current", (uint)QualitySettings.GetQualityLevel())
                .Set("levels", levelsArr);

            var doc = new JsonObj()
                .Set("collision_matrix", matrixArr)
                .Set("color_space", PlayerSettings.colorSpace == ColorSpace.Linear ? "linear" : "gamma")
                .Set("layers", layersArr)
                .Set("physics", physicsObj)
                .Set("quality", qualityObj)
                .Set("render_pipeline", rpObj)
                .Set("sorting_layers", sortingArr)
                .Set("tags", tagsArr)
                .Set("time", timeObj);

            doc.WriteToFile(Path.Combine(ctx.Options.OutDir, "project.json"));
        }
    }
}
