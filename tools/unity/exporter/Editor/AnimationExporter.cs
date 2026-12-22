using System;
using System.Collections.Generic;
using System.Globalization;
using System.IO;
using UnityEditor;
using UnityEditor.Animations;
using UnityEditor.SceneManagement;
using UnityEngine;
using UnityEngine.SceneManagement;

namespace Trino.UnityExport
{
    /// <summary>
    /// Exports Avatars (§7.2), AnimationClips + sampled TRS binaries (§8.1, §8.2),
    /// and AnimatorControllers (§8.3).
    /// </summary>
    internal static class AnimationExporter
    {
        public static JsonObj ExportAvatar(Avatar avatar, string fileId, ModelImporter modelImporter)
        {
            var entry = new JsonObj()
                .Set("file_id", fileId)
                .Set("is_human", avatar.isHuman)
                .Set("is_valid", avatar.isValid)
                .Set("name", avatar.name);

            if (avatar.isHuman)
            {
                HumanDescription hd = avatar.humanDescription;

                if (hd.human != null && hd.human.Length > 0)
                {
                    var humanArr = new JsonArr();
                    for (int i = 0; i < hd.human.Length; i++)
                    {
                        humanArr.Add(new JsonObj()
                            .Set("bone", hd.human[i].boneName ?? "")
                            .Set("human", hd.human[i].humanName ?? ""));
                    }
                    entry.Set("human", humanArr);
                }

                if (hd.skeleton != null && hd.skeleton.Length > 0)
                {
                    var skelArr = new JsonArr();
                    for (int i = 0; i < hd.skeleton.Length; i++)
                    {
                        SkeletonBone sb = hd.skeleton[i];
                        skelArr.Add(new JsonObj()
                            .Set("name", sb.name ?? "")
                            .Set("r", JsonHelpers.Quat(sb.rotation))
                            .Set("s", JsonHelpers.Vec3(sb.scale))
                            .Set("t", JsonHelpers.Vec3(sb.position)));
                    }
                    entry.Set("skeleton", skelArr);
                }

                entry.Set("settings", new JsonObj()
                    .Set("arm_stretch", hd.armStretch)
                    .Set("feet_spacing", hd.feetSpacing)
                    .Set("leg_stretch", hd.legStretch)
                    .Set("lower_arm_twist", hd.lowerArmTwist)
                    .Set("lower_leg_twist", hd.lowerLegTwist)
                    .Set("translation_dof", hd.hasTranslationDoF)
                    .Set("upper_arm_twist", hd.upperArmTwist)
                    .Set("upper_leg_twist", hd.upperLegTwist));
            }
            else if (modelImporter != null && !string.IsNullOrEmpty(modelImporter.motionNodeName))
            {
                entry.Set("root_motion_bone", modelImporter.motionNodeName);
            }

            return entry;
        }

        public static JsonObj ExportClip(AnimationClip clip, string fileId, ExportContext ctx, string diagWhere)
        {
            AnimationClipSettings settings = AnimationUtility.GetAnimationClipSettings(clip);

            var rootObj = new JsonObj()
                .Set("height_from_feet", settings.heightFromFeet)
                .Set("keep_original_orientation", settings.keepOriginalOrientation)
                .Set("keep_original_position_xz", settings.keepOriginalPositionXZ)
                .Set("keep_original_position_y", settings.keepOriginalPositionY)
                .Set("level", settings.level)
                .Set("loop_blend_orientation", settings.loopBlendOrientation)
                .Set("loop_blend_position_xz", settings.loopBlendPositionXZ)
                .Set("loop_blend_position_y", settings.loopBlendPositionY)
                .Set("mirror", settings.mirror)
                .Set("orientation_offset_y", settings.orientationOffsetY);

            // Events
            var eventsArr = new JsonArr();
            AnimationEvent[] events = AnimationUtility.GetAnimationEvents(clip);
            if (events != null)
            {
                for (int i = 0; i < events.Length; i++)
                {
                    AnimationEvent ev = events[i];
                    eventsArr.Add(new JsonObj()
                        .Set("float", ev.floatParameter)
                        .Set("function", ev.functionName ?? "")
                        .Set("int", ev.intParameter)
                        .Set("object", ctx.MakeReference(ev.objectReferenceParameter, null, false, diagWhere))
                        .Set("string", ev.stringParameter ?? "")
                        .Set("time", ev.time));
                }
            }

            // Non-Transform curves + skipped Humanoid muscle/root/IK curves
            var curvesArr = new JsonArr();
            uint skippedCurves = 0;

            EditorCurveBinding[] floatBindings = AnimationUtility.GetCurveBindings(clip);
            if (floatBindings != null)
            {
                for (int i = 0; i < floatBindings.Length; i++)
                {
                    EditorCurveBinding b = floatBindings[i];
                    if (b.type == typeof(Transform))
                    {
                        continue; // Handled by per-rig sampling (§8.2)
                    }
                    // A humanoid clip's muscles, root, motion and IK goals are the Avatar's to play and are
                    // skipped (counted in `skipped_curves`); any other Animator curve, such as a parameter
                    // the clip drives, is exported like every other curve.
                    if (clip.isHumanMotion && b.type == typeof(Animator) && IsHumanoidCurveName(b.propertyName))
                    {
                        skippedCurves++;
                        continue;
                    }
                    AnimationCurve curve = AnimationUtility.GetEditorCurve(clip, b);
                    curvesArr.Add(new JsonObj()
                        .Set("component_type", b.type != null ? (b.type.FullName ?? b.type.Name) : "")
                        .Set("curve", FieldSerializer.SerializeCurve(curve))
                        .Set("path", b.path ?? "")
                        .Set("property", b.propertyName ?? ""));
                }
            }

            EditorCurveBinding[] objBindings = AnimationUtility.GetObjectReferenceCurveBindings(clip);
            if (objBindings != null)
            {
                for (int i = 0; i < objBindings.Length; i++)
                {
                    EditorCurveBinding b = objBindings[i];
                    ObjectReferenceKeyframe[] keys = AnimationUtility.GetObjectReferenceCurve(clip, b);
                    var keysArr = new JsonArr();
                    if (keys != null)
                    {
                        for (int k = 0; k < keys.Length; k++)
                        {
                            keysArr.Add(new JsonObj()
                                .Set("time", keys[k].time)
                                .Set("value", ctx.MakeReference(keys[k].value, null, false, diagWhere)));
                        }
                    }
                    curvesArr.Add(new JsonObj()
                        .Set("component_type", b.type != null ? (b.type.FullName ?? b.type.Name) : "")
                        .Set("object_keys", keysArr)
                        .Set("path", b.path ?? "")
                        .Set("property", b.propertyName ?? ""));
                }
            }

            var entry = new JsonObj()
                .Set("average_angular_speed", clip.averageAngularSpeed)
                .Set("average_speed", JsonHelpers.Vec3(clip.averageSpeed))
                .Set("curves", curvesArr)
                .Set("events", eventsArr)
                .Set("file_id", fileId)
                .Set("frame_rate", clip.frameRate)
                .Set("has_motion_curves", clip.hasMotionCurves)
                .Set("has_root_curves", clip.hasRootCurves)
                .Set("human_motion", clip.isHumanMotion)
                .Set("legacy", clip.legacy)
                .Set("length", clip.length)
                .Set("loop", settings.loopTime)
                .Set("loop_pose", settings.loopBlend)
                .Set("name", clip.name)
                .Set("root", rootObj)
                .Set("samples", new JsonArr())
                .Set("wrap_mode", WrapModeName(clip.wrapMode));

            if (settings.cycleOffset != 0f)
            {
                entry.Set("cycle_offset", settings.cycleOffset);
            }
            if (skippedCurves > 0)
            {
                entry.Set("skipped_curves", skippedCurves);
            }

            return entry;
        }

        private static HashSet<string> _humanMuscleNames;

        /// <summary>
        /// The Animator curves of a humanoid clip that the Avatar plays: the muscles (the names of
        /// HumanTrait.MuscleName), RootT/RootQ, MotionT/MotionQ and the hand and foot IK goals.
        /// </summary>
        private static bool IsHumanoidCurveName(string name)
        {
            if (string.IsNullOrEmpty(name)) return false;
            if (_humanMuscleNames == null)
            {
                _humanMuscleNames = new HashSet<string>(HumanTrait.MuscleName, StringComparer.Ordinal);
            }
            if (_humanMuscleNames.Contains(name)) return true;
            // A finger muscle is named "LeftHand.Thumb.1 Stretched" in a clip's bindings but "Left Thumb 1
            // Stretched" in HumanTrait.MuscleName, so the list above misses all forty of them.
            if (IsFingerMuscleName(name)) return true;
            int dot = name.LastIndexOf('.');
            switch (dot > 0 ? name.Substring(0, dot) : name)
            {
                case "RootT":
                case "RootQ":
                case "MotionT":
                case "MotionQ":
                case "LeftFootT":
                case "LeftFootQ":
                case "RightFootT":
                case "RightFootQ":
                case "LeftHandT":
                case "LeftHandQ":
                case "RightHandT":
                case "RightHandQ":
                    return true;
                default:
                    return false;
            }
        }

        /// <summary>
        /// "LeftHand.Index.2 Stretched", "RightHand.Thumb.Spread": the finger muscles as a clip names them
        /// (a hand, a finger, then a joint's "Stretched" or the finger's "Spread").
        /// </summary>
        private static bool IsFingerMuscleName(string name)
        {
            string[] parts = name.Split('.');
            if (parts.Length != 3 && parts.Length != 4) return false;
            if (parts[0] != "LeftHand" && parts[0] != "RightHand") return false;
            switch (parts[1])
            {
                case "Thumb":
                case "Index":
                case "Middle":
                case "Ring":
                case "Little":
                    break;
                default:
                    return false;
            }
            string tail = string.Join(".", parts, 2, parts.Length - 2);
            return tail == "Spread"
                || tail == "1 Stretched" || tail == "2 Stretched" || tail == "3 Stretched";
        }

        /// <summary>
        /// `frame_count` of §8.2: floor(length × frame_rate + 0.5) + 1, computed in f64 from the two
        /// f32 values, so a reader gets the same number from the JSON.
        /// </summary>
        public static int FrameCount(AnimationClip clip, out float frameRate)
        {
            frameRate = clip.frameRate > 0f ? clip.frameRate : 30f;
            int n = (int)Math.Floor((double)clip.length * (double)frameRate + 0.5) + 1;
            return n < 1 ? 1 : n;
        }

        private static List<ClipRigPair> PendingPairs(ExportContext ctx, Predicate<ClipRigPair> filter)
        {
            var pairs = new List<ClipRigPair>();
            foreach (ClipRigPair p in ctx.ClipRigPairs)
            {
                if (!ctx.SampledPairs.Contains(p) && filter(p)) pairs.Add(p);
            }
            pairs.Sort((a, b) =>
            {
                int c = string.Compare(a.ClipGuid, b.ClipGuid, StringComparison.Ordinal);
                if (c != 0) return c;
                c = string.Compare(a.ClipFileId, b.ClipFileId, StringComparison.Ordinal);
                if (c != 0) return c;
                c = string.Compare(a.RigDocGuid, b.RigDocGuid, StringComparison.Ordinal);
                if (c != 0) return c;
                return string.Compare(a.RigObjectId, b.RigObjectId, StringComparison.Ordinal);
            });
            return pairs;
        }

        private static void SamplePairs(List<ClipRigPair> pairs, ExportContext ctx, DocumentScope sceneScope)
        {
            if (pairs.Count == 0) return;
            Scene previewScene = EditorSceneManager.NewPreviewScene();
            try
            {
                for (int i = 0; i < pairs.Count; i++)
                {
                    ClipRigPair pair = pairs[i];
                    ctx.SampledPairs.Add(pair);
                    JsonObj sampleEntry = SampleClipOnRig(pair, pair.Clip, previewScene, ctx, sceneScope);
                    if (sampleEntry == null) continue;
                    string key = pair.ClipGuid + ":" + pair.ClipFileId;
                    if (!ctx.ClipSamples.TryGetValue(key, out var list))
                    {
                        list = new List<KeyValuePair<string, JsonObj>>();
                        ctx.ClipSamples[key] = list;
                    }
                    list.Add(new KeyValuePair<string, JsonObj>(pair.RigDocGuid + ":" + pair.RigObjectId, sampleEntry));
                    if ((i + 1) % 20 == 0)
                    {
                        Debug.Log($"[TrinoExport] Sampled {i + 1}/{pairs.Count} clip-rig pair(s)...");
                    }
                }
            }
            finally
            {
                EditorSceneManager.ClosePreviewScene(previewScene);
            }
        }

        /// <summary>
        /// Samples the clips of the rigs that exist only in the scene just exported, while it is open.
        /// </summary>
        public static void SampleSceneRigs(ExportContext ctx, DocumentScope scope)
        {
            SamplePairs(PendingPairs(ctx, p => p.RigIsScene && p.RigDocGuid == scope.DocGuid), ctx, scope);
        }

        /// <summary>
        /// Samples every remaining (clip, rig) pair, attaches the `samples` entries and writes the
        /// documents that hold clips.
        /// </summary>
        public static void SampleAllClipsAndFlush(ExportContext ctx)
        {
            SamplePairs(PendingPairs(ctx, p => !p.RigIsScene), ctx, null);

            var docGuids = new List<string>(ctx.DeferredClipDocs.Keys);
            docGuids.Sort(StringComparer.Ordinal);
            for (int i = 0; i < docGuids.Count; i++)
            {
                DeferredClipDocument doc = ctx.DeferredClipDocs[docGuids[i]];
                foreach (var kv in doc.Clips)
                {
                    if (!ctx.ClipSamples.TryGetValue(doc.Guid + ":" + kv.Key, out var list)) continue;
                    list.Sort((a, b) => string.Compare(a.Key, b.Key, StringComparison.Ordinal));
                    var samplesArr = (JsonArr)kv.Value.entry.Get("samples");
                    for (int k = 0; k < list.Count; k++) samplesArr.Add(list[k].Value);
                }
                doc.Document.WriteToFile(Path.Combine(ctx.Options.OutDir, doc.RelativeFile));
            }
        }

        private static JsonObj SampleClipOnRig(
            ClipRigPair pair,
            AnimationClip clip,
            Scene previewScene,
            ExportContext ctx,
            DocumentScope sceneScope)
        {
            string clipDocPath = (AssetDatabase.GetAssetPath(clip) ?? "").Replace('\\', '/');
            GameObject sourceRig = pair.RigRoot;
            if (sourceRig == null && !pair.RigIsScene)
            {
                sourceRig = AssetDatabase.LoadAssetAtPath<GameObject>(pair.RigDocPath);
            }
            if (sourceRig == null || clip == null)
            {
                ctx.AddDiagnostic("warning", "clip_not_sampled", clipDocPath,
                    $"The rig {pair.RigDocPath}#{pair.RigObjectId} was gone before its clips were sampled");
                return null;
            }

            // Collect joint IDs in the rig document's DFS order (root first).
            var sourceJoints = new List<GameObject>();
            CollectSubtreeDfs(sourceRig, sourceJoints);

            var jointIds = new JsonArr();
            var relPaths = new HashSet<string>(StringComparer.Ordinal);
            for (int j = 0; j < sourceJoints.Count; j++)
            {
                GameObject jGo = sourceJoints[j];
                string jId;
                if (sceneScope != null)
                {
                    jId = sceneScope.GameObjectIds[jGo];
                }
                else if (AssetDatabase.TryGetGUIDAndLocalFileIdentifier(jGo, out string g, out long fid)
                    && fid != 0
                    && string.Equals(g, pair.RigDocGuid, StringComparison.OrdinalIgnoreCase))
                {
                    jId = fid.ToString(CultureInfo.InvariantCulture);
                }
                else
                {
                    GlobalObjectId gid = GlobalObjectId.GetGlobalObjectIdSlow(jGo);
                    jId = gid.targetPrefabId != 0
                        ? ExportContext.FormatSceneId(gid)
                        : gid.targetObjectId.ToString(CultureInfo.InvariantCulture);
                }
                jointIds.Add(jId);
                relPaths.Add(j == 0 ? "" : AnimationUtility.CalculateTransformPath(jGo.transform, sourceRig.transform));
            }

            // Transform bindings of the clip with no object in the rig.
            var missingPathsList = new List<string>();
            var missingSeen = new HashSet<string>(StringComparer.Ordinal);
            EditorCurveBinding[] bindings = AnimationUtility.GetCurveBindings(clip);
            if (bindings != null)
            {
                for (int i = 0; i < bindings.Length; i++)
                {
                    if (bindings[i].type != typeof(Transform)) continue;
                    string bp = bindings[i].path ?? "";
                    if (!relPaths.Contains(bp) && missingSeen.Add(bp)) missingPathsList.Add(bp);
                }
            }
            missingPathsList.Sort(StringComparer.Ordinal);
            var missingPathsArr = new JsonArr();
            for (int i = 0; i < missingPathsList.Count; i++) missingPathsArr.Add(missingPathsList[i]);
            if (missingPathsList.Count > 0)
            {
                ctx.AddDiagnostic("warning", "curve_path_not_in_rig", $"{clipDocPath}#{pair.ClipFileId}",
                    $"{missingPathsList.Count} transform path(s) of clip '{clip.name}' are not in rig "
                    + $"{pair.RigDocPath}#{pair.RigObjectId} (the first: '{missingPathsList[0]}')");
            }

            // Instantiate the rig under a holder that is already in the preview scene, so that the copy
            // never exists in a scene of the project (its Awake and OnEnable run there, never in the
            // project's scenes: §8.2).
            var holder = new GameObject("TrinoRigHolder");
            SceneManager.MoveGameObjectToScene(holder, previewScene);
            GameObject instance = UnityEngine.Object.Instantiate(sourceRig, holder.transform, false);
            instance.name = sourceRig.name;

            // The copy's joints are matched to the source's by walking both trees together, comparing
            // names: a script that adds or removes children while the copy wakes up does not shift
            // the others. A joint with no counterpart keeps its rest pose.
            int jointCount = sourceJoints.Count;
            var transforms = new Transform[jointCount];
            int next = 0;
            int unmatched = 0;
            MatchJoints(sourceRig.transform, instance.transform, transforms, ref next, ref unmatched);
            if (unmatched > 0)
            {
                ctx.AddDiagnostic("warning", "rig_instance_differs", $"{clipDocPath}#{pair.ClipFileId}",
                    $"{unmatched} joint(s) of rig {pair.RigDocPath}#{pair.RigObjectId} have no counterpart in its copy "
                    + "(a script changed the hierarchy while the copy woke up): they keep their rest pose");
            }

            // The rest pose is the rig document's own `local` values.
            var restPos = new Vector3[jointCount];
            var restRot = new Quaternion[jointCount];
            var restScale = new Vector3[jointCount];
            for (int j = 0; j < jointCount; j++)
            {
                Transform src = sourceJoints[j].transform;
                restPos[j] = src.localPosition;
                restRot[j] = src.localRotation;
                restScale[j] = src.localScale;
            }

            int frameCount = FrameCount(clip, out float frameRate);
            float[] trs = new float[frameCount * jointCount * 10];
            bool startedMode = !AnimationMode.InAnimationMode();
            try
            {
                if (startedMode) AnimationMode.StartAnimationMode();
                int o = 0;
                for (int f = 0; f < frameCount; f++)
                {
                    for (int j = 0; j < jointCount; j++)
                    {
                        if (transforms[j] == null) continue;
                        transforms[j].localPosition = restPos[j];
                        transforms[j].localRotation = restRot[j];
                        transforms[j].localScale = restScale[j];
                    }

                    float t = Mathf.Min(f / frameRate, clip.length);
                    AnimationMode.BeginSampling();
                    AnimationMode.SampleAnimationClip(instance, clip, t);
                    AnimationMode.EndSampling();

                    for (int j = 0; j < jointCount; j++)
                    {
                        bool known = transforms[j] != null;
                        Vector3 p = known ? transforms[j].localPosition : restPos[j];
                        Quaternion r = known ? transforms[j].localRotation : restRot[j];
                        Vector3 sc = known ? transforms[j].localScale : restScale[j];
                        trs[o++] = p.x; trs[o++] = p.y; trs[o++] = p.z;
                        trs[o++] = r.x; trs[o++] = r.y; trs[o++] = r.z; trs[o++] = r.w;
                        trs[o++] = sc.x; trs[o++] = sc.y; trs[o++] = sc.z;
                    }
                }
            }
            finally
            {
                if (startedMode) AnimationMode.StopAnimationMode();
                UnityEngine.Object.DestroyImmediate(holder);
            }

            byte[] trsBytes = new byte[trs.Length * 4];
            Buffer.BlockCopy(trs, 0, trsBytes, 0, trsBytes.Length);
            var streams = new List<TuxbStream>
            {
                new TuxbStream("TRS ", TuxbElementType.F32, 10, 0, (uint)(frameCount * jointCount), trsBytes),
            };
            string binHash = ctx.Bins.Write(TuxbKind.ClipSamples, streams);

            JsonObj rigRef = new JsonObj()
                .Set("file_id", pair.RigObjectId)
                .Set("guid", pair.RigDocGuid)
                .Set("type", "UnityEngine.GameObject");

            return new JsonObj()
                .Set("data", binHash)
                .Set("frame_count", (uint)frameCount)
                .Set("joints", jointIds)
                .Set("missing_paths", missingPathsArr)
                .Set("rig", rigRef);
        }

        /// <summary>
        /// Walks a rig and its copy together in depth-first order, filling `matched[i]` with the copy's
        /// transform for the i-th joint of the rig (null for one with no namesake among the copy's children).
        /// </summary>
        private static void MatchJoints(Transform src, Transform copy, Transform[] matched, ref int next, ref int unmatched)
        {
            int index = next++;
            matched[index] = copy;
            if (copy == null) unmatched++;
            var taken = new HashSet<int>();
            for (int c = 0; c < src.childCount; c++)
            {
                Transform sc = src.GetChild(c);
                Transform cc = null;
                if (copy != null)
                {
                    if (c < copy.childCount && copy.GetChild(c).name == sc.name)
                    {
                        cc = copy.GetChild(c);
                        taken.Add(c);
                    }
                    else
                    {
                        for (int k = 0; k < copy.childCount; k++)
                        {
                            if (!taken.Contains(k) && copy.GetChild(k).name == sc.name)
                            {
                                cc = copy.GetChild(k);
                                taken.Add(k);
                                break;
                            }
                        }
                    }
                }
                MatchJoints(sc, cc, matched, ref next, ref unmatched);
            }
        }

        private static void CollectSubtreeDfs(GameObject root, List<GameObject> outList)
        {
            outList.Add(root);
            Transform tr = root.transform;
            int childCount = tr.childCount;
            for (int i = 0; i < childCount; i++)
            {
                CollectSubtreeDfs(tr.GetChild(i).gameObject, outList);
            }
        }

        public static JsonObj ExportAnimatorController(AnimatorController ac, string fileId, ExportContext ctx, DocumentScope scope, string diagWhere)
        {
            var paramsArr = new JsonArr();
            AnimatorControllerParameter[] parameters = ac.parameters;
            for (int i = 0; i < parameters.Length; i++)
            {
                AnimatorControllerParameter p = parameters[i];
                paramsArr.Add(new JsonObj()
                    .Set("default_bool", p.defaultBool)
                    .Set("default_float", p.defaultFloat)
                    .Set("default_int", p.defaultInt)
                    .Set("name", p.name)
                    .Set("type", ParamTypeName(p.type)));
            }

            var layersArr = new JsonArr();
            AnimatorControllerLayer[] layers = ac.layers;
            var pathsOfLayer = new List<(Dictionary<AnimatorState, string> states, Dictionary<AnimatorStateMachine, string> machines)>();
            for (int i = 0; i < layers.Length; i++)
            {
                var statePaths = new Dictionary<AnimatorState, string>();
                var machinePaths = new Dictionary<AnimatorStateMachine, string>();
                // A synced layer has no machine of its own: its states are those of the layer it syncs with.
                if (layers[i].syncedLayerIndex < 0 && layers[i].stateMachine != null)
                {
                    IndexMachinePaths(layers[i].stateMachine, "", statePaths, machinePaths);
                }
                pathsOfLayer.Add((statePaths, machinePaths));
            }

            for (int i = 0; i < layers.Length; i++)
            {
                AnimatorControllerLayer layer = layers[i];
                var statePaths = pathsOfLayer[i].states;
                var machinePaths = pathsOfLayer[i].machines;
                int synced = layer.syncedLayerIndex;
                bool isSynced = synced >= 0 && synced < layers.Length && synced != i;

                JsonNode machine = JsonNull.Instance;
                var overrides = new JsonArr();
                if (isSynced)
                {
                    // Spec §8.3: `machine` is null and `synced_layer` is the source layer; what the layer
                    // changes is `state_overrides`, one entry per state of the source with its own motion
                    // or its own behaviours (the motion of a state the layer leaves alone is the source's).
                    var sourceStates = pathsOfLayer[synced].states;
                    var ordered = new List<KeyValuePair<AnimatorState, string>>(sourceStates);
                    ordered.Sort((a, b) => string.CompareOrdinal(a.Value, b.Value));
                    for (int k = 0; k < ordered.Count; k++)
                    {
                        AnimatorState st = ordered[k].Key;
                        Motion overrideMotion = layer.GetOverrideMotion(st);
                        StateMachineBehaviour[] overrideBehaviours = layer.GetOverrideBehaviours(st);
                        if (overrideMotion == null && (overrideBehaviours == null || overrideBehaviours.Length == 0)) continue;
                        overrides.Add(new JsonObj()
                            .Set("behaviours", ExportBehaviours(overrideBehaviours, ctx, scope, diagWhere))
                            .Set("motion", ExportMotion(overrideMotion, ctx, diagWhere))
                            .Set("state", ordered[k].Value));
                    }
                }
                else
                {
                    if (synced >= 0)
                    {
                        ctx.AddDiagnostic("warning", "bad_synced_layer", diagWhere,
                            $"Layer '{layer.name}' syncs with layer {synced}, which is not another layer of the controller: exported as a layer with its own machine");
                    }
                    if (layer.stateMachine != null)
                    {
                        machine = ExportStateMachine(layer.stateMachine, null, statePaths, machinePaths, ctx, scope, diagWhere);
                    }
                }

                layersArr.Add(new JsonObj()
                    .Set("avatar_mask", ctx.MakeReference(layer.avatarMask, null, false, diagWhere))
                    .Set("blending", layer.blendingMode == AnimatorLayerBlendingMode.Additive ? "additive" : "override")
                    .Set("default_weight", layer.defaultWeight)
                    .Set("ik_pass", layer.iKPass)
                    .Set("machine", machine)
                    .Set("name", layer.name)
                    .Set("state_overrides", overrides)
                    .Set("synced_layer", isSynced ? synced : -1));
            }

            return new JsonObj()
                .Set("file_id", fileId)
                .Set("layers", layersArr)
                .Set("name", ac.name)
                .Set("parameters", paramsArr);
        }

        private static void IndexMachinePaths(
            AnimatorStateMachine sm,
            string prefix,
            Dictionary<AnimatorState, string> statePaths,
            Dictionary<AnimatorStateMachine, string> machinePaths)
        {
            if (sm == null) return;
            machinePaths[sm] = prefix;

            ChildAnimatorState[] states = sm.states;
            for (int i = 0; i < states.Length; i++)
            {
                AnimatorState st = states[i].state;
                if (st == null) continue;
                string seg = ExportContext.EscapePathSegment(st.name);
                string p = string.IsNullOrEmpty(prefix) ? seg : prefix + "/" + seg;
                statePaths[st] = p;
            }

            ChildAnimatorStateMachine[] subs = sm.stateMachines;
            for (int i = 0; i < subs.Length; i++)
            {
                AnimatorStateMachine sub = subs[i].stateMachine;
                if (sub == null) continue;
                string subSeg = ExportContext.EscapePathSegment(sub.name);
                string subPrefix = string.IsNullOrEmpty(prefix) ? subSeg : prefix + "/" + subSeg;
                IndexMachinePaths(sub, subPrefix, statePaths, machinePaths);
            }
        }

        private static JsonObj ExportStateMachine(
            AnimatorStateMachine sm,
            AnimatorStateMachine parent,
            Dictionary<AnimatorState, string> statePaths,
            Dictionary<AnimatorStateMachine, string> machinePaths,
            ExportContext ctx,
            DocumentScope scope,
            string diagWhere)
        {
            var statesArr = new JsonArr();
            ChildAnimatorState[] states = sm.states;
            for (int i = 0; i < states.Length; i++)
            {
                AnimatorState st = states[i].state;
                if (st == null) continue;
                var transArr = new JsonArr();
                AnimatorStateTransition[] trans = st.transitions;
                for (int t = 0; t < trans.Length; t++)
                {
                    transArr.Add(ExportStateTransition(trans[t], statePaths, machinePaths));
                }

                statesArr.Add(new JsonObj()
                    .Set("behaviours", ExportBehaviours(st.behaviours, ctx, scope, diagWhere))
                    .Set("cycle_offset", st.cycleOffset)
                    .Set("cycle_offset_parameter", st.cycleOffsetParameterActive ? (st.cycleOffsetParameter ?? "") : "")
                    .Set("foot_ik", st.iKOnFeet)
                    .Set("mirror", st.mirror)
                    .Set("mirror_parameter", st.mirrorParameterActive ? (st.mirrorParameter ?? "") : "")
                    .Set("motion", ExportMotion(st.motion, ctx, diagWhere))
                    .Set("name", st.name)
                    .Set("position", JsonHelpers.Vec2(new Vector2(states[i].position.x, states[i].position.y)))
                    .Set("speed", st.speed)
                    .Set("speed_parameter", st.speedParameterActive ? (st.speedParameter ?? "") : "")
                    .Set("tag", st.tag ?? "")
                    .Set("time_parameter", st.timeParameterActive ? (st.timeParameter ?? "") : "")
                    .Set("transitions", transArr)
                    .Set("write_defaults", st.writeDefaultValues));
            }

            var subMachinesArr = new JsonArr();
            ChildAnimatorStateMachine[] subs = sm.stateMachines;
            for (int i = 0; i < subs.Length; i++)
            {
                if (subs[i].stateMachine == null) continue;
                subMachinesArr.Add(ExportStateMachine(subs[i].stateMachine, sm, statePaths, machinePaths, ctx, scope, diagWhere));
            }

            var anyTransArr = new JsonArr();
            AnimatorStateTransition[] anyTrans = sm.anyStateTransitions;
            for (int i = 0; i < anyTrans.Length; i++)
            {
                anyTransArr.Add(ExportStateTransition(anyTrans[i], statePaths, machinePaths));
            }

            var entryTransArr = new JsonArr();
            AnimatorTransition[] entryTrans = sm.entryTransitions;
            for (int i = 0; i < entryTrans.Length; i++)
            {
                entryTransArr.Add(ExportTransitionBase(entryTrans[i], statePaths, machinePaths));
            }

            // The transitions that leave a sub-machine for its parent's states (spec §8.3): only the
            // conditions and the destination apply to them. The root machine has none.
            var exitTransArr = new JsonArr();
            if (parent != null)
            {
                AnimatorTransition[] exitTrans = parent.GetStateMachineTransitions(sm);
                for (int i = 0; i < exitTrans.Length; i++)
                {
                    exitTransArr.Add(ExportTransitionBase(exitTrans[i], statePaths, machinePaths));
                }
            }

            JsonNode defaultState = sm.defaultState != null
                ? (JsonNode)new JsonStr(sm.defaultState.name)
                : JsonNull.Instance;

            return new JsonObj()
                .Set("any_state_transitions", anyTransArr)
                .Set("behaviours", ExportBehaviours(sm.behaviours, ctx, scope, diagWhere))
                .Set("default_state", defaultState)
                .Set("entry_transitions", entryTransArr)
                .Set("exit_transitions", exitTransArr)
                .Set("machines", subMachinesArr)
                .Set("name", sm.name)
                .Set("states", statesArr);
        }

        private static JsonObj ExportStateTransition(
            AnimatorStateTransition tr,
            Dictionary<AnimatorState, string> statePaths,
            Dictionary<AnimatorStateMachine, string> machinePaths)
        {
            var obj = ExportTransitionBase(tr, statePaths, machinePaths);
            obj.Set("can_transition_to_self", tr.canTransitionToSelf)
                .Set("duration", tr.duration)
                .Set("exit_time", tr.exitTime)
                .Set("fixed_duration", tr.hasFixedDuration)
                .Set("has_exit_time", tr.hasExitTime)
                .Set("interruption", InterruptionName(tr.interruptionSource))
                .Set("offset", tr.offset)
                .Set("ordered_interruption", tr.orderedInterruption);
            return obj;
        }

        private static JsonObj ExportTransitionBase(
            AnimatorTransitionBase tr,
            Dictionary<AnimatorState, string> statePaths,
            Dictionary<AnimatorStateMachine, string> machinePaths)
        {
            var condsArr = new JsonArr();
            AnimatorCondition[] conds = tr.conditions;
            for (int i = 0; i < conds.Length; i++)
            {
                // Written as stored: the Editor keeps the threshold of an int parameter as a whole number.
                condsArr.Add(new JsonObj()
                    .Set("mode", ConditionModeName(conds[i].mode))
                    .Set("parameter", conds[i].parameter ?? "")
                    .Set("threshold", conds[i].threshold));
            }

            JsonNode toState = (tr.destinationState != null && statePaths.TryGetValue(tr.destinationState, out string sp))
                ? (JsonNode)new JsonStr(sp)
                : JsonNull.Instance;
            JsonNode toMachine = (tr.destinationStateMachine != null && machinePaths.TryGetValue(tr.destinationStateMachine, out string mp))
                ? (JsonNode)new JsonStr(mp)
                : JsonNull.Instance;

            return new JsonObj()
                .Set("conditions", condsArr)
                .Set("mute", tr.mute)
                .Set("solo", tr.solo)
                .Set("to_exit", tr.isExit)
                .Set("to_machine", toMachine)
                .Set("to_state", toState);
        }

        /// <summary>
        /// The StateMachineBehaviours of a state, a machine or a synced layer's override (§8.3), each
        /// as a `scriptable_objects` entry. One whose script cannot be loaded is a `missing_script`
        /// diagnostic and is left out: there is nothing to dump.
        /// </summary>
        private static JsonArr ExportBehaviours(StateMachineBehaviour[] behaviours, ExportContext ctx, DocumentScope scope, string diagWhere)
        {
            var arr = new JsonArr();
            if (behaviours == null) return arr;
            for (int i = 0; i < behaviours.Length; i++)
            {
                StateMachineBehaviour b = behaviours[i];
                if (b == null)
                {
                    ctx.AddDiagnostic("warning", "missing_script", diagWhere,
                        $"Behaviour {i} of a state or machine has no script (the class was deleted or renamed): left out");
                    continue;
                }
                string fileId = "0";
                if (AssetDatabase.Contains(b)
                    && AssetDatabase.TryGetGUIDAndLocalFileIdentifier(b, out string _, out long fid))
                {
                    fileId = fid.ToString(CultureInfo.InvariantCulture);
                }
                arr.Add(MaterialTextureAudioExporter.ExportScriptableObject(b, fileId, ctx, scope, diagWhere));
            }
            return arr;
        }

        private static JsonNode ExportMotion(Motion m, ExportContext ctx, string diagWhere)
        {
            if (m == null) return JsonNull.Instance;
            if (m is AnimationClip clip)
            {
                return new JsonObj().Set("clip", ctx.MakeReference(clip, null, false, diagWhere));
            }
            if (m is BlendTree bt)
            {
                var childrenArr = new JsonArr();
                ChildMotion[] children = bt.children;
                for (int i = 0; i < children.Length; i++)
                {
                    ChildMotion cm = children[i];
                    childrenArr.Add(new JsonObj()
                        .Set("cycle_offset", cm.cycleOffset)
                        .Set("direct_parameter", cm.directBlendParameter ?? "")
                        .Set("mirror", cm.mirror)
                        .Set("motion", ExportMotion(cm.motion, ctx, diagWhere))
                        .Set("position", JsonHelpers.Vec2(cm.position))
                        .Set("threshold", cm.threshold)
                        .Set("time_scale", cm.timeScale));
                }

                return new JsonObj().Set("blend_tree", new JsonObj()
                    .Set("automatic_thresholds", bt.useAutomaticThresholds)
                    .Set("children", childrenArr)
                    .Set("max_threshold", bt.maxThreshold)
                    .Set("min_threshold", bt.minThreshold)
                    .Set("name", bt.name)
                    .Set("parameter", bt.blendParameter ?? "")
                    .Set("parameter_y", bt.blendParameterY ?? "")
                    .Set("type", BlendTreeTypeName(bt.blendType)));
            }
            return JsonNull.Instance;
        }

        private static string WrapModeName(WrapMode m)
        {
            // Once and Clamp share a value.
            switch ((int)m)
            {
                case 0: return "default";
                case 1: return "once";
                case 2: return "loop";
                case 4: return "ping_pong";
                case 8: return "clamp_forever";
                default: return ((int)m).ToString(CultureInfo.InvariantCulture);
            }
        }

        private static string ParamTypeName(AnimatorControllerParameterType t)
        {
            switch (t)
            {
                case AnimatorControllerParameterType.Float: return "float";
                case AnimatorControllerParameterType.Int: return "int";
                case AnimatorControllerParameterType.Bool: return "bool";
                case AnimatorControllerParameterType.Trigger: return "trigger";
                default: return JsonHelpers.EnumSnake(t);
            }
        }

        private static string ConditionModeName(AnimatorConditionMode m)
        {
            switch (m)
            {
                case AnimatorConditionMode.If: return "if";
                case AnimatorConditionMode.IfNot: return "if_not";
                case AnimatorConditionMode.Greater: return "greater";
                case AnimatorConditionMode.Less: return "less";
                case AnimatorConditionMode.Equals: return "equals";
                case AnimatorConditionMode.NotEqual: return "not_equal";
                default: return JsonHelpers.EnumSnake(m);
            }
        }

        private static string InterruptionName(TransitionInterruptionSource s)
        {
            switch (s)
            {
                case TransitionInterruptionSource.None: return "none";
                case TransitionInterruptionSource.Source: return "source";
                case TransitionInterruptionSource.Destination: return "destination";
                case TransitionInterruptionSource.SourceThenDestination: return "source_then_destination";
                case TransitionInterruptionSource.DestinationThenSource: return "destination_then_source";
                default: return JsonHelpers.EnumSnake(s);
            }
        }

        private static string BlendTreeTypeName(BlendTreeType t)
        {
            switch (t)
            {
                case BlendTreeType.Simple1D: return "simple_1d";
                case BlendTreeType.SimpleDirectional2D: return "simple_directional_2d";
                case BlendTreeType.FreeformDirectional2D: return "freeform_directional_2d";
                case BlendTreeType.FreeformCartesian2D: return "freeform_cartesian_2d";
                case BlendTreeType.Direct: return "direct";
                default: return JsonHelpers.EnumSnake(t);
            }
        }
    }
}
