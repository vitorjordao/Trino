using System;
using System.Collections.Generic;
using System.Globalization;
using UnityEditor;
using UnityEditor.Animations;
using UnityEngine;

namespace Trino.UnityExport
{
    /// <summary>
    /// Exports components (typed props + generic field dump) per docs/unity/EXPORT_FORMAT.md §6.3.
    /// </summary>
    internal static class ComponentExporter
    {
        public static JsonObj ExportComponent(
            Component comp,
            string compId,
            string sourceFid,
            ExportContext ctx,
            DocumentScope scope,
            string diagWhere)
        {
            if (comp == null)
            {
                ctx.AddDiagnostic("warning", "missing_script", diagWhere, "Missing script component on GameObject");
                var missingObj = new JsonObj()
                    .Set("id", JsonNull.Instance)
                    .Set("kind", "missing_script")
                    .Set("type", "");
                return missingObj;
            }

            string typeName = ExportContext.GetTypeName(comp);
            string kind = ClassifyComponent(comp);

            var obj = new JsonObj()
                .Set("id", compId)
                .Set("kind", kind)
                .Set("type", typeName);

            if (TryGetEnabled(comp, out bool isEnabled) && !isEnabled)
            {
                obj.Set("enabled", false);
            }

            if (!string.IsNullOrEmpty(sourceFid))
            {
                obj.Set("source", sourceFid);
            }

            if (comp is MonoBehaviour mb)
            {
                obj.Set("script", ExportScriptMeta(mb, ctx));
            }

            JsonObj props = BuildProps(comp, kind, ctx, scope, diagWhere);
            if (props != null)
            {
                obj.Set("props", props);
            }

            // Spec §6.3: fields written for every component EXCEPT mesh_filter,
            // mesh_renderer, skinned_mesh_renderer, and the four colliders.
            if (!SkipGenericFields(kind))
            {
                obj.Set("fields", FieldSerializer.SerializeObjectFields(comp, ctx, scope, diagWhere));
            }

            // Collect (clip, rig) pairs from Animator components.
            if (comp is Animator animator)
            {
                CollectAnimatorClipPairs(animator, ctx, scope);
            }

            return obj;
        }

        public static JsonObj ExportScriptMeta(UnityEngine.Object scriptOwner, ExportContext ctx)
        {
            MonoScript ms = null;
            if (scriptOwner is MonoBehaviour mb) ms = MonoScript.FromMonoBehaviour(mb);
            else if (scriptOwner is ScriptableObject so) ms = MonoScript.FromScriptableObject(so);

            string guid = "";
            string fileId = "";
            string path = "";
            if (ms != null)
            {
                if (ExportContext.TryGetAssetId(ms, out string g, out string f))
                {
                    guid = g;
                    fileId = f;
                }
                path = (AssetDatabase.GetAssetPath(ms) ?? "").Replace('\\', '/');
                if (guid.Length > 0)
                {
                    // Scripts are never exported: like every guid that is not in `assets`, they are
                    // listed in manifest.external (§5.2).
                    ctx.RecordExternal(guid, fileId, path, "UnityEditor.MonoScript", ms.name);
                }
            }

            Type t = scriptOwner.GetType();
            if (ms == null)
            {
                // The object exists but its script cannot be loaded (spec §6.3): `guid` and `file_id` are "".
                ctx.AddDiagnostic("warning", "missing_script", ExportContext.GetTypeName(scriptOwner),
                    $"The script of {t.FullName ?? t.Name} '{scriptOwner.name}' cannot be loaded: its script reference is empty");
            }
            string fullName = string.IsNullOrEmpty(t.FullName) ? t.Name : t.FullName;
            string assembly = t.Assembly != null ? t.Assembly.GetName().Name : "";

            return new JsonObj()
                .Set("assembly", assembly)
                .Set("class", fullName)
                .Set("file_id", fileId)
                .Set("guid", guid)
                .Set("path", path);
        }

        private static string ClassifyComponent(Component c)
        {
            if (c is MeshFilter) return "mesh_filter";
            if (c is MeshRenderer) return "mesh_renderer";
            if (c is SkinnedMeshRenderer) return "skinned_mesh_renderer";
            if (c is BoxCollider) return "box_collider";
            if (c is SphereCollider) return "sphere_collider";
            if (c is CapsuleCollider) return "capsule_collider";
            if (c is MeshCollider) return "mesh_collider";
            if (c is Rigidbody) return "rigidbody";
            if (c is CharacterController) return "character_controller";
            if (c is Light) return "light";
            if (c is Camera) return "camera";
            if (c is LODGroup) return "lod_group";
            if (c is Animator) return "animator";
            if (c is AudioSource) return "audio_source";
            if (c is MonoBehaviour) return "script";
            return "other";
        }

        private static bool SkipGenericFields(string kind)
        {
            switch (kind)
            {
                case "mesh_filter":
                case "mesh_renderer":
                case "skinned_mesh_renderer":
                case "box_collider":
                case "sphere_collider":
                case "capsule_collider":
                case "mesh_collider":
                    return true;
                default:
                    return false;
            }
        }

        private static bool TryGetEnabled(Component c, out bool enabled)
        {
            if (c is Behaviour b) { enabled = b.enabled; return true; }
            if (c is Renderer r) { enabled = r.enabled; return true; }
            if (c is Collider col) { enabled = col.enabled; return true; }
            if (c is LODGroup lod) { enabled = lod.enabled; return true; }
            if (c is Cloth cloth) { enabled = cloth.enabled; return true; }
            enabled = true;
            return false;
        }

        private static JsonObj BuildProps(Component c, string kind, ExportContext ctx, DocumentScope scope, string diagWhere)
        {
            switch (kind)
            {
                case "mesh_filter":
                {
                    var mf = (MeshFilter)c;
                    return new JsonObj()
                        .Set("mesh", ctx.MakeReference(mf.sharedMesh, scope, false, diagWhere));
                }

                case "mesh_renderer":
                {
                    var mr = (MeshRenderer)c;
                    return FillRendererProps(mr, ctx, scope, diagWhere);
                }

                case "skinned_mesh_renderer":
                {
                    var smr = (SkinnedMeshRenderer)c;
                    var p = FillRendererProps(smr, ctx, scope, diagWhere);
                    p.Set("mesh", ctx.MakeReference(smr.sharedMesh, scope, false, diagWhere));

                    var bonesArr = new JsonArr();
                    Transform[] bones = smr.bones;
                    if ((bones == null || bones.Length == 0) && smr.sharedMesh != null && smr.sharedMesh.bindposeCount > 0)
                    {
                        // The model was imported with "Optimize Game Objects": the skeleton is Unity's own,
                        // not a list of transforms. `bones` is empty; the mesh's bind poses stay.
                        ctx.AddDiagnostic("warning", "optimized_hierarchy", diagWhere,
                            $"The skinned renderer of '{smr.gameObject.name}' has no bones although its mesh has "
                            + $"{smr.sharedMesh.bindposeCount} bind poses (an optimized hierarchy): its skeleton is not exported");
                    }
                    if (bones != null)
                    {
                        for (int i = 0; i < bones.Length; i++)
                        {
                            bonesArr.Add(ctx.MakeReference(bones[i], scope, false, diagWhere));
                        }
                    }
                    p.Set("bones", bonesArr);
                    p.Set("root_bone", ctx.MakeReference(smr.rootBone, scope, false, diagWhere));
                    p.Set("quality", (uint)smr.quality);
                    p.Set("update_when_offscreen", smr.updateWhenOffscreen);

                    var weights = new JsonArr();
                    if (smr.sharedMesh != null)
                    {
                        int bsCount = smr.sharedMesh.blendShapeCount;
                        for (int i = 0; i < bsCount; i++)
                        {
                            weights.Add(smr.GetBlendShapeWeight(i));
                        }
                    }
                    p.Set("blend_shape_weights", weights);
                    return p;
                }

                case "box_collider":
                {
                    var bc = (BoxCollider)c;
                    return FillColliderProps(bc, ctx, scope, diagWhere)
                        .Set("center", JsonHelpers.Vec3(bc.center))
                        .Set("size", JsonHelpers.Vec3(bc.size));
                }

                case "sphere_collider":
                {
                    var sc = (SphereCollider)c;
                    return FillColliderProps(sc, ctx, scope, diagWhere)
                        .Set("center", JsonHelpers.Vec3(sc.center))
                        .Set("radius", sc.radius);
                }

                case "capsule_collider":
                {
                    var cc = (CapsuleCollider)c;
                    return FillColliderProps(cc, ctx, scope, diagWhere)
                        .Set("center", JsonHelpers.Vec3(cc.center))
                        .Set("direction", (uint)cc.direction)
                        .Set("height", cc.height)
                        .Set("radius", cc.radius);
                }

                case "mesh_collider":
                {
                    var mc = (MeshCollider)c;
                    return FillColliderProps(mc, ctx, scope, diagWhere)
                        .Set("convex", mc.convex)
                        .Set("cooking_options", (uint)mc.cookingOptions)
                        .Set("mesh", ctx.MakeReference(mc.sharedMesh, scope, false, diagWhere));
                }

                case "rigidbody":
                {
                    var rb = (Rigidbody)c;
                    return new JsonObj()
                        .Set("angular_damping", rb.angularDamping)
                        .Set("automatic_center_of_mass", rb.automaticCenterOfMass)
                        .Set("center_of_mass", JsonHelpers.Vec3(rb.centerOfMass))
                        .Set("collision_detection", JsonHelpers.EnumSnake(rb.collisionDetectionMode))
                        .Set("constraints", (uint)rb.constraints)
                        .Set("interpolation", JsonHelpers.EnumSnake(rb.interpolation))
                        .Set("is_kinematic", rb.isKinematic)
                        .Set("linear_damping", rb.linearDamping)
                        .Set("mass", rb.mass)
                        .Set("use_gravity", rb.useGravity);
                }

                case "character_controller":
                {
                    var cc = (CharacterController)c;
                    return new JsonObj()
                        .Set("center", JsonHelpers.Vec3(cc.center))
                        .Set("height", cc.height)
                        .Set("min_move_distance", cc.minMoveDistance)
                        .Set("radius", cc.radius)
                        .Set("skin_width", cc.skinWidth)
                        .Set("slope_limit", cc.slopeLimit)
                        .Set("step_offset", cc.stepOffset);
                }

                case "light":
                {
                    var l = (Light)c;
                    return new JsonObj()
                        .Set("area_size", JsonHelpers.Vec2(l.areaSize))
                        .Set("bounce_intensity", l.bounceIntensity)
                        .Set("color", JsonHelpers.Color(l.color))
                        .Set("color_temperature", l.colorTemperature)
                        .Set("cookie", ctx.MakeReference(l.cookie, scope, false, diagWhere))
                        .Set("culling_mask", (uint)l.cullingMask)
                        .Set("inner_spot_angle", l.innerSpotAngle)
                        .Set("intensity", l.intensity)
                        .Set("mode", JsonHelpers.EnumSnake(l.lightmapBakeType))
                        .Set("range", l.range)
                        .Set("shadow_bias", l.shadowBias)
                        .Set("shadow_near_plane", l.shadowNearPlane)
                        .Set("shadow_normal_bias", l.shadowNormalBias)
                        .Set("shadow_strength", l.shadowStrength)
                        .Set("shadows", JsonHelpers.EnumSnake(l.shadows))
                        .Set("spot_angle", l.spotAngle)
                        .Set("type", LightTypeName(l.type))
                        .Set("use_color_temperature", l.useColorTemperature);
                }

                case "camera":
                {
                    var cam = (Camera)c;
                    return new JsonObj()
                        .Set("allow_hdr", cam.allowHDR)
                        .Set("background", JsonHelpers.Color(cam.backgroundColor))
                        .Set("clear_flags", ClearFlagsName(cam.clearFlags))
                        .Set("culling_mask", (uint)cam.cullingMask)
                        .Set("depth", cam.depth)
                        .Set("far", cam.farClipPlane)
                        .Set("field_of_view", cam.fieldOfView)
                        .Set("near", cam.nearClipPlane)
                        .Set("orthographic", cam.orthographic)
                        .Set("orthographic_size", cam.orthographicSize)
                        .Set("rect", JsonHelpers.Rect(cam.rect))
                        .Set("target_texture", ctx.MakeReference(cam.targetTexture, scope, false, diagWhere));
                }

                case "lod_group":
                {
                    var lg = (LODGroup)c;
                    var lodsArr = new JsonArr();
                    LOD[] lods = lg.GetLODs();
                    for (int i = 0; i < lods.Length; i++)
                    {
                        var rends = new JsonArr();
                        if (lods[i].renderers != null)
                        {
                            for (int r = 0; r < lods[i].renderers.Length; r++)
                            {
                                rends.Add(ctx.MakeReference(lods[i].renderers[r], scope, false, diagWhere));
                            }
                        }
                        lodsArr.Add(new JsonObj()
                            .Set("fade_transition_width", lods[i].fadeTransitionWidth)
                            .Set("renderers", rends)
                            .Set("screen_relative_height", lods[i].screenRelativeTransitionHeight));
                    }
                    return new JsonObj()
                        .Set("animate_cross_fading", lg.animateCrossFading)
                        .Set("fade_mode", JsonHelpers.EnumSnake(lg.fadeMode))
                        .Set("local_reference_point", JsonHelpers.Vec3(lg.localReferencePoint))
                        .Set("lods", lodsArr)
                        .Set("size", lg.size);
                }

                case "animator":
                {
                    var anim = (Animator)c;
                    return new JsonObj()
                        .Set("apply_root_motion", anim.applyRootMotion)
                        .Set("avatar", ctx.MakeReference(anim.avatar, scope, false, diagWhere))
                        .Set("controller", ctx.MakeReference(anim.runtimeAnimatorController, scope, false, diagWhere))
                        .Set("culling_mode", CullingModeName(anim.cullingMode))
                        .Set("update_mode", UpdateModeName(anim.updateMode));
                }

                case "audio_source":
                {
                    var a = (AudioSource)c;
                    return new JsonObj()
                        .Set("clip", ctx.MakeReference(a.clip, scope, false, diagWhere))
                        .Set("loop", a.loop)
                        .Set("max_distance", a.maxDistance)
                        .Set("min_distance", a.minDistance)
                        .Set("mute", a.mute)
                        .Set("output", ctx.MakeReference(a.outputAudioMixerGroup, scope, false, diagWhere))
                        .Set("pitch", a.pitch)
                        .Set("play_on_awake", a.playOnAwake)
                        .Set("priority", a.priority)
                        .Set("rolloff", JsonHelpers.EnumSnake(a.rolloffMode))
                        .Set("spatial_blend", a.spatialBlend)
                        .Set("volume", a.volume);
                }

                default:
                    return null;
            }
        }

        // Enums with two names for one value (Area/Rectangle, Color/SolidColor, Fixed/AnimatePhysics)
        // are named here: Enum.ToString may pick either.
        private static string LightTypeName(LightType t)
        {
            switch ((int)t)
            {
                case 0: return "spot";
                case 1: return "directional";
                case 2: return "point";
                case 3: return "rectangle";
                case 4: return "disc";
                case 5: return "pyramid";
                case 6: return "box";
                case 7: return "tube";
                default: return ((int)t).ToString(CultureInfo.InvariantCulture);
            }
        }

        private static string ClearFlagsName(CameraClearFlags f)
        {
            switch ((int)f)
            {
                case 1: return "skybox";
                case 2: return "solid_color";
                case 3: return "depth";
                case 4: return "nothing";
                default: return ((int)f).ToString(CultureInfo.InvariantCulture);
            }
        }

        private static string UpdateModeName(AnimatorUpdateMode m)
        {
            switch ((int)m)
            {
                case 0: return "normal";
                case 1: return "fixed";
                case 2: return "unscaled_time";
                default: return ((int)m).ToString(CultureInfo.InvariantCulture);
            }
        }

        private static string CullingModeName(AnimatorCullingMode m)
        {
            switch ((int)m)
            {
                case 0: return "always_animate";
                case 1: return "cull_update_transforms";
                case 2: return "cull_completely";
                default: return ((int)m).ToString(CultureInfo.InvariantCulture);
            }
        }

        private static JsonObj FillRendererProps(Renderer r, ExportContext ctx, DocumentScope scope, string diagWhere)
        {
            var matsArr = new JsonArr();
            Material[] mats = r.sharedMaterials;
            if (mats != null)
            {
                for (int i = 0; i < mats.Length; i++)
                {
                    matsArr.Add(ctx.MakeReference(mats[i], scope, false, diagWhere));
                }
            }

            return new JsonObj()
                .Set("bounds_local", JsonHelpers.Bounds(r.localBounds))
                .Set("bounds_world", JsonHelpers.Bounds(r.bounds))
                .Set("cast_shadows", JsonHelpers.EnumSnake(r.shadowCastingMode))
                .Set("light_probes", JsonHelpers.EnumSnake(r.lightProbeUsage))
                .Set("lightmap_index", r.lightmapIndex)
                .Set("lightmap_scale_offset", JsonHelpers.Vec4(r.lightmapScaleOffset))
                .Set("materials", matsArr)
                .Set("receive_shadows", r.receiveShadows)
                .Set("reflection_probes", JsonHelpers.EnumSnake(r.reflectionProbeUsage))
                .Set("rendering_layer_mask", r.renderingLayerMask)
                .Set("sorting_layer_id", r.sortingLayerID)
                .Set("sorting_order", r.sortingOrder);
        }

        private static JsonObj FillColliderProps(Collider col, ExportContext ctx, DocumentScope scope, string diagWhere)
        {
            return new JsonObj()
                .Set("exclude_layers", (uint)col.excludeLayers.value)
                .Set("include_layers", (uint)col.includeLayers.value)
                .Set("is_trigger", col.isTrigger)
                .Set("layer_override_priority", col.layerOverridePriority)
                .Set("material", ctx.MakeReference(col.sharedMaterial, scope, false, diagWhere));
        }

        private static void CollectAnimatorClipPairs(Animator animator, ExportContext ctx, DocumentScope scope)
        {
            RuntimeAnimatorController rac = animator.runtimeAnimatorController;
            if (rac == null) return;

            var clips = new List<AnimationClip>();
            CollectClipsFromController(rac, clips);
            if (clips.Count == 0) return;

            // Spec §8.2:
            // "A rig is the transform subtree under an Animator's GameObject, in the asset where that
            // Animator comes from (GetCorrespondingObjectFromOriginalSource; for an Animator that exists
            // only in a scene, the scene object)."
            GameObject rigRoot = null;
            string rigDocGuid = null;
            string rigDocPath = null;
            bool rigIsScene = false;
            string rigObjectId = null;

            // The asset where the Animator component itself comes from: a prefab that adds an Animator
            // to a model instance is the rig, not the model.
            Animator origAnimator = PrefabUtility.GetCorrespondingObjectFromOriginalSource(animator);
            GameObject origSource = origAnimator != null ? origAnimator.gameObject : null;
            if (origSource != null && ExportContext.TryGetAssetId(origSource, out string origGuid, out string origFid))
            {
                string origPath = (AssetDatabase.GetAssetPath(origSource) ?? "").Replace('\\', '/');
                if (!string.IsNullOrEmpty(origPath) && ctx.ShouldExportAsset(origPath, origSource))
                {
                    ctx.EnqueueAssetPath(origPath, origSource);
                    rigRoot = origSource;
                    rigDocGuid = origGuid;
                    rigDocPath = origPath;
                    rigIsScene = false;
                    rigObjectId = origFid;
                }
            }

            if (rigRoot == null)
            {
                rigRoot = animator.gameObject;
                rigDocGuid = scope.DocGuid;
                rigDocPath = scope.DocPath;
                rigIsScene = scope.IsScene;
                rigObjectId = scope.GameObjectIds[animator.gameObject];
            }

            for (int i = 0; i < clips.Count; i++)
            {
                AnimationClip clip = clips[i];
                if (clip == null) continue;
                if (!ExportContext.TryGetAssetId(clip, out string cGuid, out string cFid)) continue;
                string clipPath = AssetDatabase.GetAssetPath(clip);
                if (ctx.ShouldExportAsset(clipPath, clip))
                {
                    ctx.EnqueueAssetPath(clipPath, clip);
                    ctx.ClipRigPairs.Add(new ClipRigPair(
                        clip, cGuid, cFid,
                        rigRoot, rigDocGuid, rigDocPath, rigIsScene, rigObjectId));
                }
            }
        }

        public static void CollectClipsFromController(RuntimeAnimatorController rac, List<AnimationClip> outClips)
        {
            var seen = new HashSet<AnimationClip>();
            if (rac is AnimatorOverrideController aoc)
            {
                var overrides = new List<KeyValuePair<AnimationClip, AnimationClip>>();
                aoc.GetOverrides(overrides);
                for (int i = 0; i < overrides.Count; i++)
                {
                    AnimationClip c = overrides[i].Value != null ? overrides[i].Value : overrides[i].Key;
                    if (c != null && seen.Add(c)) outClips.Add(c);
                }
                return;
            }
            if (rac is AnimatorController ac)
            {
                AnimatorControllerLayer[] layers = ac.layers;
                for (int l = 0; l < layers.Length; l++)
                {
                    int synced = layers[l].syncedLayerIndex;
                    if (synced < 0)
                    {
                        CollectClipsFromStateMachine(layers[l].stateMachine, seen, outClips);
                    }
                    else if (synced < layers.Length)
                    {
                        // A synced layer plays the motions it overrides instead of its source's (§8.3).
                        CollectOverrideMotions(layers[l], layers[synced].stateMachine, seen, outClips);
                    }
                }
                return;
            }
            AnimationClip[] fallback = rac.animationClips;
            if (fallback != null)
            {
                for (int i = 0; i < fallback.Length; i++)
                {
                    if (fallback[i] != null && seen.Add(fallback[i])) outClips.Add(fallback[i]);
                }
            }
        }

        private static void CollectOverrideMotions(AnimatorControllerLayer layer, AnimatorStateMachine source, HashSet<AnimationClip> seen, List<AnimationClip> outClips)
        {
            if (source == null) return;
            foreach (var cs in source.states)
            {
                if (cs.state != null) CollectClipsFromMotion(layer.GetOverrideMotion(cs.state), seen, outClips);
            }
            foreach (var sub in source.stateMachines)
            {
                CollectOverrideMotions(layer, sub.stateMachine, seen, outClips);
            }
        }

        private static void CollectClipsFromStateMachine(AnimatorStateMachine sm, HashSet<AnimationClip> seen, List<AnimationClip> outClips)
        {
            if (sm == null) return;
            foreach (var cs in sm.states)
            {
                if (cs.state != null) CollectClipsFromMotion(cs.state.motion, seen, outClips);
            }
            foreach (var sub in sm.stateMachines)
            {
                CollectClipsFromStateMachine(sub.stateMachine, seen, outClips);
            }
        }

        private static void CollectClipsFromMotion(Motion m, HashSet<AnimationClip> seen, List<AnimationClip> outClips)
        {
            if (m == null) return;
            if (m is AnimationClip clip)
            {
                if (seen.Add(clip)) outClips.Add(clip);
            }
            else if (m is BlendTree bt)
            {
                ChildMotion[] children = bt.children;
                for (int i = 0; i < children.Length; i++)
                {
                    CollectClipsFromMotion(children[i].motion, seen, outClips);
                }
            }
        }
    }
}
