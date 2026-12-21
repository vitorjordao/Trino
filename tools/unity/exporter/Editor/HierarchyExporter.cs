using System;
using System.Collections.Generic;
using System.Globalization;
using UnityEditor;
using UnityEditor.SceneManagement;
using UnityEngine;
using UnityEngine.SceneManagement;

namespace Trino.UnityExport
{
    /// <summary>
    /// Exports GameObject hierarchies (scenes, prefabs, models), prefab instance annotations,
    /// and scene RenderSettings per docs/unity/EXPORT_FORMAT.md §5, §6.1, §6.2, §6.4.
    /// </summary>
    internal static class HierarchyExporter
    {
        public static JsonArr ExportHierarchy(
            List<GameObject> roots,
            ExportContext ctx,
            DocumentScope scope,
            bool isModelAsset = false)
        {
            // 1. Collect all GameObjects in DFS order (siblings in sibling order).
            var allObjects = new List<GameObject>();
            var paths = new Dictionary<GameObject, string>();
            CollectDfs(roots, null, "", allObjects, paths);

            // 2. Assign stable IDs to every GameObject and every Component before serializing
            //    so forward references within the same document resolve locally (§5.2).
            // One set for both: an id names a GameObject or a component, never two things (§5.1).
            var usedIds = new Dictionary<string, string>(StringComparer.Ordinal);

            var identified = new List<UnityEngine.Object>(allObjects.Count * 3);
            var componentsOf = new Dictionary<GameObject, Component[]>(allObjects.Count);
            for (int i = 0; i < allObjects.Count; i++)
            {
                GameObject go = allObjects[i];
                identified.Add(go);
                Component[] comps = go.GetComponents<Component>();
                componentsOf[go] = comps;
                for (int c = 0; c < comps.Length; c++)
                {
                    if (comps[c] != null && !(comps[c] is Transform)) identified.Add(comps[c]);
                }
            }

            string[] ids;
            if (scope.IsScene)
            {
                ids = ExportContext.GetSceneObjectIds(identified.ToArray());
            }
            else
            {
                ids = new string[identified.Count];
                for (int i = 0; i < ids.Length; i++) ids[i] = ComputeAssetObjectId(identified[i], scope);
            }
            NameMissingInstances(identified, ids, scope);

            for (int i = 0; i < identified.Count; i++)
            {
                if (identified[i] is GameObject go)
                {
                    if (usedIds.TryGetValue(ids[i], out string firstUse))
                    {
                        ctx.AddDiagnostic("error", "id_collision", $"{scope.DocPath}#{ids[i]}",
                            $"Duplicate id '{ids[i]}': GameObject '{paths[go]}' and {firstUse}");
                    }
                    else
                    {
                        usedIds[ids[i]] = $"GameObject '{paths[go]}'";
                    }
                    scope.GameObjectIds[go] = ids[i];
                }
                else
                {
                    var comp = (Component)identified[i];
                    if (usedIds.TryGetValue(ids[i], out string firstUse))
                    {
                        ctx.AddDiagnostic("error", "id_collision", $"{scope.DocPath}#{ids[i]}",
                            $"Duplicate id '{ids[i]}': component {comp.GetType().FullName} on '{paths[comp.gameObject]}' and {firstUse}");
                    }
                    else
                    {
                        usedIds[ids[i]] = $"component {comp.GetType().FullName} on '{paths[comp.gameObject]}'";
                    }
                    scope.ComponentIds[comp] = ids[i];
                    scope.ComponentOwners[comp] = comp.gameObject;
                }
            }

            // 3. Serialize every GameObject.
            var objectsArr = new JsonArr();
            for (int i = 0; i < allObjects.Count; i++)
            {
                GameObject go = allObjects[i];
                string goId = scope.GameObjectIds[go];
                string diagWhere = $"{scope.DocPath}#{goId}";
                Transform tr = go.transform;

                Transform parentTr = tr.parent;
                JsonNode parentNode = (parentTr != null && scope.GameObjectIds.TryGetValue(parentTr.gameObject, out string pId))
                    ? (JsonNode)new JsonStr(pId)
                    : JsonNull.Instance;

                Matrix4x4 worldMat = tr.localToWorldMatrix;
                if (!JsonHelpers.IsAffineMatrix(worldMat))
                {
                    ctx.AddDiagnostic("warning", "non_affine_matrix", diagWhere,
                        $"Non-affine localToWorldMatrix on '{paths[go]}'");
                }

                var localObj = new JsonObj()
                    .Set("r", JsonHelpers.Quat(tr.localRotation))
                    .Set("s", JsonHelpers.Vec3(tr.localScale))
                    .Set("t", JsonHelpers.Vec3(tr.localPosition));

                var goJson = new JsonObj()
                    .Set("id", goId)
                    .Set("local", localObj)
                    .Set("name", go.name)
                    .Set("parent", parentNode)
                    .Set("path", paths[go])
                    .Set("world", JsonHelpers.Mat34(worldMat));

                if (tr is RectTransform rt)
                {
                    goJson.Set("rect", new JsonObj()
                        .Set("anchor_max", JsonHelpers.Vec2(rt.anchorMax))
                        .Set("anchor_min", JsonHelpers.Vec2(rt.anchorMin))
                        .Set("anchored_position", JsonHelpers.Vec2(rt.anchoredPosition))
                        .Set("pivot", JsonHelpers.Vec2(rt.pivot))
                        .Set("size_delta", JsonHelpers.Vec2(rt.sizeDelta)));
                }

                if (!go.activeSelf)
                {
                    goJson.Set("active", false);
                }
                if (go.layer != 0)
                {
                    goJson.Set("layer", (uint)go.layer);
                }
                if (!string.Equals(go.tag, "Untagged", StringComparison.Ordinal))
                {
                    goJson.Set("tag", go.tag);
                }
                uint staticFlags = (uint)GameObjectUtility.GetStaticEditorFlags(go);
                if (staticFlags != 0)
                {
                    goJson.Set("static_flags", staticFlags);
                }

                // Prefab instance annotations (§6.2). Raw model assets never have prefab instances.
                GameObject instRoot = null;
                bool isPartOfInst = !isModelAsset && IsPartOfInstanceInDocument(go, scope, out instRoot);
                if (isPartOfInst)
                {
                    // An object added to an instance has no `prefab` naming it, unless it is the root of
                    // an instance of its own (a prefab added inside another instance: Unity calls it an
                    // added object of the outer one too, and the root of the instance it is).
                    if (go == instRoot || !PrefabUtility.IsAddedGameObjectOverride(go))
                    {
                        GameObject srcGo = PrefabUtility.GetCorrespondingObjectFromSource(go);
                        string srcFid = null;
                        if (srcGo != null && ExportContext.TryGetAssetId(srcGo, out _, out string fid))
                        {
                            srcFid = fid;
                        }
                        else if (go == instRoot && (srcGo == null || PrefabUtility.IsPrefabAssetMissing(go)))
                        {
                            // The asset is gone: the file id its instance still stores for the root (§6.2).
                            srcFid = TryReadMissingSource(go, out _, out long lostFid)
                                ? lostFid.ToString(CultureInfo.InvariantCulture)
                                : "0";
                        }
                        if (srcFid != null && scope.GameObjectIds.TryGetValue(instRoot, out string instRootId))
                        {
                            goJson.Set("prefab", new JsonObj()
                                .Set("root", instRootId)
                                .Set("source", srcFid));
                        }
                    }

                    if (go == instRoot)
                    {
                        JsonObj instObj = BuildPrefabInstanceInfo(instRoot, ctx, scope, diagWhere);
                        if (instObj != null)
                        {
                            goJson.Set("instance", instObj);
                        }
                    }
                }

                // Components (in GetComponents order, skipping Transform).
                Component[] comps = componentsOf[go];
                var compsArr = new JsonArr();
                for (int c = 0; c < comps.Length; c++)
                {
                    Component comp = comps[c];
                    if (comp is Transform) continue;

                    string compId = comp != null ? scope.ComponentIds[comp] : null;
                    string compSourceFid = null;
                    if (comp != null && isPartOfInst && !PrefabUtility.IsAddedComponentOverride(comp))
                    {
                        Component srcComp = PrefabUtility.GetCorrespondingObjectFromSource(comp);
                        if (srcComp != null && ExportContext.TryGetAssetId(srcComp, out _, out string cFid))
                        {
                            compSourceFid = cFid;
                        }
                    }

                    compsArr.Add(ComponentExporter.ExportComponent(
                        comp, compId, compSourceFid, ctx, scope, diagWhere));
                }

                if (compsArr.Items.Count > 0)
                {
                    goJson.Set("components", compsArr);
                }

                objectsArr.Add(goJson);
            }

            return objectsArr;
        }

        /// <summary>
        /// The placeholder Unity makes for an instance of a prefab that is gone has no object id of
        /// its own (its <c>GlobalObjectId</c> is all zeros, and two of them would be one id). The
        /// instance's own record, the PrefabInstance the scene or the prefab stores, has one: that
        /// names the object, with the same shape as every other id of the document.
        /// </summary>
        private static void NameMissingInstances(List<UnityEngine.Object> identified, string[] ids, DocumentScope scope)
        {
            for (int i = 0; i < identified.Count; i++)
            {
                if (!(identified[i] is GameObject go)) continue;
                if (!PrefabUtility.IsPartOfPrefabInstance(go) || !PrefabUtility.IsPrefabAssetMissing(go)) continue;
                UnityEngine.Object handle = PrefabUtility.GetPrefabInstanceHandle(go);
                if (handle == null) continue;
                string id = scope.IsScene
                    ? ExportContext.FormatSceneId(GlobalObjectId.GetGlobalObjectIdSlow(handle))
                    : ComputeAssetObjectId(handle, scope);
                if (id != "0-0" && id != "0") ids[i] = id;
            }
        }

        private static string ComputeAssetObjectId(UnityEngine.Object obj, DocumentScope scope)
        {
            // For asset documents (prefabs, models): spec §5.1 uses local file id,
            // with GlobalObjectId fallback if TryGetGUIDAndLocalFileIdentifier fails or belongs
            // to a different asset (nested prefab instance).
            if (AssetDatabase.TryGetGUIDAndLocalFileIdentifier(obj, out string guid, out long localId)
                && localId != 0
                && string.Equals(guid, scope.DocGuid, StringComparison.OrdinalIgnoreCase))
            {
                return localId.ToString(CultureInfo.InvariantCulture);
            }

            // Fallback to GlobalObjectId for nested instances inside a prefab asset whose localId
            // is stripped/redirected by Unity.
            GlobalObjectId gid = GlobalObjectId.GetGlobalObjectIdSlow(obj);
            if (gid.targetPrefabId != 0)
            {
                return gid.targetObjectId.ToString(CultureInfo.InvariantCulture)
                    + "-"
                    + gid.targetPrefabId.ToString(CultureInfo.InvariantCulture);
            }
            return gid.targetObjectId.ToString(CultureInfo.InvariantCulture);
        }

        private static bool IsPartOfInstanceInDocument(GameObject go, DocumentScope scope, out GameObject outermostRoot)
        {
            outermostRoot = null;
            if (!PrefabUtility.IsPartOfPrefabInstance(go)) return false;
            GameObject root = PrefabUtility.GetOutermostPrefabInstanceRoot(go);
            if (root == null || !scope.GameObjectIds.ContainsKey(root)) return false;
            outermostRoot = root;
            return true;
        }

        private static JsonObj BuildPrefabInstanceInfo(GameObject instRoot, ExportContext ctx, DocumentScope scope, string diagWhere)
        {
            GameObject sourceRoot = PrefabUtility.GetCorrespondingObjectFromSource(instRoot);
            string assetKind;
            if (sourceRoot == null || PrefabUtility.IsPrefabAssetMissing(instRoot))
            {
                assetKind = "missing";
            }
            else
            {
                PrefabAssetType pat = PrefabUtility.GetPrefabAssetType(sourceRoot);
                switch (pat)
                {
                    case PrefabAssetType.Model: assetKind = "model"; break;
                    case PrefabAssetType.Variant: assetKind = "variant"; break;
                    case PrefabAssetType.Regular: assetKind = "prefab"; break;
                    default: assetKind = "missing"; break;
                }
            }

            JsonNode assetRef;
            if (sourceRoot != null)
            {
                assetRef = ctx.MakeReference(sourceRoot, null, false, diagWhere);
            }
            else
            {
                assetRef = new JsonObj().Set("missing", true);
                ctx.AddDiagnostic("warning", "missing_reference", diagWhere,
                    $"The prefab asset of instance '{instRoot.name}' is missing{MissingSourceDetail(instRoot)}: "
                    + "its overrides are in orphan_modifications.");
            }

            // Modifications (spec §6.2). An override whose target is gone from the asset (Unity keeps it
            // in the instance with a null target), or is not an object or a component of the asset, has
            // no place in `modifications`: it would read as an override of the root. It goes to
            // `orphan_modifications` with one `orphan_override` warning for the instance.
            var modsArr = new JsonArr();
            var orphansArr = new JsonArr();
            var orphanProps = new List<string>();
            PropertyModification[] mods = PrefabUtility.GetPropertyModifications(instRoot);
            if (mods != null)
            {
                for (int i = 0; i < mods.Length; i++)
                {
                    PropertyModification m = mods[i];
                    if (m == null) continue;
                    JsonNode objRef = ctx.MakeReference(m.objectReference, scope, false, diagWhere);
                    bool placeable = m.target is GameObject || m.target is Component;
                    if (!placeable)
                    {
                        orphansArr.Add(new JsonObj()
                            .Set("object", objRef)
                            .Set("property", m.propertyPath ?? "")
                            .Set("value", m.value ?? ""));
                        orphanProps.Add(m.propertyPath ?? "");
                        continue;
                    }
                    modsArr.Add(new JsonObj()
                        .Set("object", objRef)
                        .Set("property", m.propertyPath ?? "")
                        .Set("target", ctx.MakeReference(m.target, null, false, diagWhere))
                        .Set("target_path", ComputeTargetPathInAsset(m.target, sourceRoot))
                        .Set("value", m.value ?? ""));
                }
            }
            if (orphanProps.Count > 0)
            {
                string first = string.Join(", ", orphanProps.GetRange(0, Math.Min(3, orphanProps.Count)));
                ctx.AddDiagnostic("warning", "orphan_override", diagWhere,
                    $"{orphanProps.Count} override(s) of instance '{instRoot.name}' name an object or component that is not in "
                    + $"its prefab asset any more ({first}{(orphanProps.Count > 3 ? ", ..." : "")}): "
                    + "kept in orphan_modifications, with no target.");
            }

            // Added objects
            var addedObjectsArr = new JsonArr();
            List<AddedGameObject> addedGos = PrefabUtility.GetAddedGameObjects(instRoot);
            if (addedGos != null)
            {
                for (int i = 0; i < addedGos.Count; i++)
                {
                    GameObject ago = addedGos[i].instanceGameObject;
                    if (ago != null && scope.GameObjectIds.TryGetValue(ago, out string id))
                    {
                        addedObjectsArr.Add(id);
                    }
                }
            }

            // Added components
            var addedCompsArr = new JsonArr();
            List<AddedComponent> addedComps = PrefabUtility.GetAddedComponents(instRoot);
            if (addedComps != null)
            {
                for (int i = 0; i < addedComps.Count; i++)
                {
                    Component ac = addedComps[i].instanceComponent;
                    if (ac != null && scope.ComponentIds.TryGetValue(ac, out string id))
                    {
                        addedCompsArr.Add(id);
                    }
                }
            }

            // Removed components
            var removedCompsArr = new JsonArr();
            List<RemovedComponent> removedComps = PrefabUtility.GetRemovedComponents(instRoot);
            if (removedComps != null)
            {
                for (int i = 0; i < removedComps.Count; i++)
                {
                    Component rc = removedComps[i].assetComponent;
                    if (rc == null) continue;
                    removedCompsArr.Add(new JsonObj()
                        .Set("target", ctx.MakeReference(rc, null, false, diagWhere))
                        .Set("target_path", ComputeTargetPathInAsset(rc, sourceRoot)));
                }
            }

            // Removed objects
            var removedObjectsArr = new JsonArr();
            List<RemovedGameObject> removedGos = PrefabUtility.GetRemovedGameObjects(instRoot);
            if (removedGos != null)
            {
                for (int i = 0; i < removedGos.Count; i++)
                {
                    GameObject rgo = removedGos[i].assetGameObject;
                    if (rgo == null) continue;
                    removedObjectsArr.Add(new JsonObj()
                        .Set("target", ctx.MakeReference(rgo, null, false, diagWhere))
                        .Set("target_path", ComputeTargetPathInAsset(rgo, sourceRoot)));
                }
            }

            return new JsonObj()
                .Set("added_components", addedCompsArr)
                .Set("added_objects", addedObjectsArr)
                .Set("asset", assetRef)
                .Set("asset_kind", assetKind)
                .Set("modifications", modsArr)
                .Set("orphan_modifications", orphansArr)
                .Set("removed_components", removedCompsArr)
                .Set("removed_objects", removedObjectsArr);
        }

        /// <summary>
        /// What Unity still knows of a prefab asset that is gone: the GUID and file id its instance
        /// stores, when they can be read; empty when they cannot.
        /// </summary>
        private static string MissingSourceDetail(GameObject instRoot)
        {
            return TryReadMissingSource(instRoot, out string guid, out long fileId)
                ? $" (GUID {guid}, file id {fileId.ToString(CultureInfo.InvariantCulture)})"
                : "";
        }

        /// <summary>The GUID and file id of the asset root a missing instance still names, when Unity says them.</summary>
        private static bool TryReadMissingSource(GameObject instRoot, out string guid, out long fileId)
        {
            guid = null;
            fileId = 0;
            try
            {
                using (var so = new SerializedObject(instRoot))
                {
                    SerializedProperty source = so.FindProperty("m_CorrespondingSourceObject");
#pragma warning disable CS0618 // the instance id overloads: SerializedProperty has no EntityId value in 6000.3
                    return source != null
                        && AssetDatabase.TryGetGUIDAndLocalFileIdentifier(
                            source.objectReferenceInstanceIDValue, out guid, out fileId)
                        && !string.IsNullOrEmpty(guid) && guid != "00000000000000000000000000000000";
#pragma warning restore CS0618
                }
            }
            catch (Exception)
            {
                // The instance gives no way to read it: the message says the asset is missing, nothing more.
                return false;
            }
        }

        /// <summary>
        /// `target_path` (§6.2): the target object's `path` in the asset's document without the
        /// root's segment, so with the same escapes and the same `#n` for homonym siblings.
        /// </summary>
        private static string ComputeTargetPathInAsset(UnityEngine.Object target, GameObject assetRoot)
        {
            if (target == null) return "";
            GameObject go = target as GameObject;
            if (go == null && target is Component c) go = c.gameObject;
            if (go == null) return "";

            var parts = new List<string>();
            Transform cur = go.transform;
            while (cur != null && cur.parent != null && (assetRoot == null || cur.gameObject != assetRoot))
            {
                Transform parent = cur.parent;
                int before = 0;
                int index = cur.GetSiblingIndex();
                for (int i = 0; i < index; i++)
                {
                    if (string.Equals(parent.GetChild(i).name, cur.name, StringComparison.Ordinal)) before++;
                }
                string seg = ExportContext.EscapePathSegment(cur.name);
                parts.Add(before == 0 ? seg : seg + "#" + before.ToString(CultureInfo.InvariantCulture));
                cur = parent;
            }
            parts.Reverse();
            return string.Join("/", parts);
        }

        private static void CollectDfs(
            List<GameObject> siblings,
            GameObject parent,
            string parentPath,
            List<GameObject> outList,
            Dictionary<GameObject, string> outPaths)
        {
            var siblingCounts = new Dictionary<string, int>(StringComparer.Ordinal);
            for (int i = 0; i < siblings.Count; i++)
            {
                GameObject go = siblings[i];
                if (go == null) continue;

                string escaped = ExportContext.EscapePathSegment(go.name);
                siblingCounts.TryGetValue(go.name, out int seen);
                siblingCounts[go.name] = seen + 1;
                string seg = seen == 0 ? escaped : escaped + "#" + seen.ToString(CultureInfo.InvariantCulture);
                string fullPath = string.IsNullOrEmpty(parentPath) ? seg : parentPath + "/" + seg;

                outList.Add(go);
                outPaths[go] = fullPath;

                Transform tr = go.transform;
                int childCount = tr.childCount;
                if (childCount > 0)
                {
                    var children = new List<GameObject>(childCount);
                    for (int c = 0; c < childCount; c++)
                    {
                        children.Add(tr.GetChild(c).gameObject);
                    }
                    CollectDfs(children, go, fullPath, outList, outPaths);
                }
            }
        }

        public static JsonObj ExportRenderSettings(ExportContext ctx, DocumentScope scope)
        {
            return new JsonObj()
                .Set("ambient_equator", JsonHelpers.Color(RenderSettings.ambientEquatorColor))
                .Set("ambient_ground", JsonHelpers.Color(RenderSettings.ambientGroundColor))
                .Set("ambient_intensity", RenderSettings.ambientIntensity)
                .Set("ambient_mode", JsonHelpers.EnumSnake(RenderSettings.ambientMode))
                .Set("ambient_sky", JsonHelpers.Color(RenderSettings.ambientSkyColor))
                .Set("custom_reflection", ctx.MakeReference(RenderSettings.customReflectionTexture, scope, false, scope.DocPath))
                .Set("fog", RenderSettings.fog)
                .Set("fog_color", JsonHelpers.Color(RenderSettings.fogColor))
                .Set("fog_density", RenderSettings.fogDensity)
                .Set("fog_end", RenderSettings.fogEndDistance)
                .Set("fog_mode", JsonHelpers.EnumSnake(RenderSettings.fogMode))
                .Set("fog_start", RenderSettings.fogStartDistance)
                .Set("reflection_bounces", RenderSettings.reflectionBounces)
                .Set("reflection_intensity", RenderSettings.reflectionIntensity)
                .Set("reflection_mode", JsonHelpers.EnumSnake(RenderSettings.defaultReflectionMode))
                .Set("skybox", ctx.MakeReference(RenderSettings.skybox, scope, false, scope.DocPath))
                .Set("subtractive_shadow_color", JsonHelpers.Color(RenderSettings.subtractiveShadowColor))
                .Set("sun", ctx.MakeReference(RenderSettings.sun, scope, false, scope.DocPath));
        }
    }
}
