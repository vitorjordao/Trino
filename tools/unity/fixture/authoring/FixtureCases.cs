using System;
using System.Collections.Generic;
using System.IO;
using System.Linq;
using Trino.Fixture;
using Unity.Collections;
using UnityEditor;
using UnityEditor.Animations;
using UnityEditor.SceneManagement;
using UnityEditor.U2D.Sprites;
using UnityEngine;
using UnityEngine.Rendering;
using UnityEngine.SceneManagement;

namespace Trino.Fixture.Editor
{
    /// <summary>
    /// The cases that export version 2 added to the fixture (docs/unity/EXPORT_FORMAT.md section 12.1,
    /// "Added for version 2"), built from text like the rest: everything lands in Assets/Cases and in
    /// Assets/Scenes/CasesScene.unity, and the first fixture (FixtureScene and what it uses) is left
    /// as it was, so its ids stay.
    ///
    /// It is not under Assets/ on purpose: the project is checked in as built, and this file is the
    /// recipe. tools/unity/fixture/authoring/build_cases.sh copies it into Assets/Editor, runs it in
    /// batch mode and removes it again. The binary inputs (the TGA, the EXR, the big sprite sheet and
    /// the cluster model) come from generate_media.py and generate_fbx.py.
    ///
    /// Running it again deletes Assets/Cases and the scene and builds them with new ids.
    /// </summary>
    public static class FixtureCases
    {
        private const string CasesDir = "Assets/Cases";
        private const string ScenePath = "Assets/Scenes/CasesScene.unity";
        private const string MissingScenePath = "Assets/Scenes/RemovedScene.unity";
        private const string PackageTexturePath = "Packages/com.trino.fixture-art/Textures/PackagePixel.png";

        public static void BuildAll()
        {
            try
            {
                Build();
                Debug.Log("[FixtureCases] Done.");
            }
            catch (Exception ex)
            {
                Debug.LogError("[FixtureCases] FAILED: " + ex);
                EditorApplication.Exit(1);
            }
        }

        private static void Build()
        {
            // A clean start: the cases are rebuilt as a whole.
            EditorSceneManager.NewScene(NewSceneSetup.EmptyScene, NewSceneMode.Single);
            if (AssetDatabase.IsValidFolder(CasesDir)) AssetDatabase.DeleteAsset(CasesDir);
            AssetDatabase.DeleteAsset(ScenePath);
            AssetDatabase.CreateFolder("Assets", "Cases");

            ConfigureTextures();
            ConfigureClusterModel();
            Material texturedMat = BuildTexturedMaterials(out Material packageMat);
            GameObject orphanSource = BuildOrphanSourcePrefab();
            GameObject doomed = BuildDoomedPrefab();
            BuildHostOfMissingPrefab();
            GameObject skinCases = BuildSkinCasesPrefab();
            GameObject clusterRemoved = BuildClusterWithRemovedObject();
            (AnimationClip spin, AnimationClip bob, AnimationClip over, AnimationClip legacy, AnimationClip heroParam) clips = BuildClips();
            AnimatorController caseController = BuildSyncedController(clips.spin, clips.bob, clips.over);
            AnimatorController heroController = BuildHeroController(clips.heroParam);
            GameObject rig = BuildRigPrefab(caseController);
            BuildMutatingRigPrefab(caseController);

            BuildScene(orphanSource, doomed, skinCases, clusterRemoved, rig, heroController, texturedMat, packageMat, clips.legacy);

            // After the scene is saved, and never saved again: the prefab loses what the instance
            // overrides (an orphan override), and a prefab the scene still instantiates is deleted.
            EditorSceneManager.NewScene(NewSceneSetup.EmptyScene, NewSceneMode.Single);
            RemoveFromOrphanSource();
            foreach (string gone in new[] { "/Doomed.prefab", "/DoomedNested.prefab" })
            {
                if (!AssetDatabase.DeleteAsset(CasesDir + gone))
                {
                    throw new InvalidOperationException(gone + " could not be deleted");
                }
            }

            // The Build Settings list the two scenes and one whose file is gone.
            EditorBuildSettings.scenes = new[]
            {
                new EditorBuildSettingsScene("Assets/Scenes/FixtureScene.unity", true),
                new EditorBuildSettingsScene(ScenePath, true),
                new EditorBuildSettingsScene(MissingScenePath, true),
            };
            AssetDatabase.SaveAssets();
            AssetDatabase.Refresh();
        }

        // ---- textures -----------------------------------------------------------------------

        private static void ConfigureTextures()
        {
            var tga = (TextureImporter)AssetImporter.GetAtPath("Assets/Textures/Gradient.tga");
            tga.textureType = TextureImporterType.Default;
            tga.alphaIsTransparency = true;
            tga.mipmapEnabled = true;
            tga.SaveAndReimport();

            var exr = (TextureImporter)AssetImporter.GetAtPath("Assets/Textures/Sky.exr");
            exr.textureType = TextureImporterType.Default;
            exr.sRGBTexture = false;
            exr.mipmapEnabled = false;
            exr.filterMode = FilterMode.Point;
            exr.SaveAndReimport();

            // 64x32 on disk, imported at 32x16: the sprites' rects stay in the source's pixels.
            var big = (TextureImporter)AssetImporter.GetAtPath("Assets/Textures/SheetBig.png");
            big.textureType = TextureImporterType.Sprite;
            big.spriteImportMode = SpriteImportMode.Multiple;
            big.spritePixelsPerUnit = 32f;
            big.mipmapEnabled = false;
            big.maxTextureSize = 32;
            var factory = new SpriteDataProviderFactories();
            factory.Init();
            ISpriteEditorDataProvider dp = factory.GetSpriteEditorDataProviderFromObject(big);
            dp.InitSpriteEditorDataProvider();
            dp.SetSpriteRects(new[]
            {
                new SpriteRect
                {
                    name = "BigLeft",
                    spriteID = new GUID("7b1f0c2a4d3e45f6a7b8c9d0e1f20411"),
                    rect = new Rect(0, 0, 32, 32),
                    pivot = new Vector2(0.5f, 0.5f),
                    alignment = SpriteAlignment.Center,
                    border = new Vector4(4, 4, 4, 4),
                },
                new SpriteRect
                {
                    name = "BigRight",
                    spriteID = new GUID("7b1f0c2a4d3e45f6a7b8c9d0e1f20422"),
                    rect = new Rect(32, 0, 32, 32),
                    pivot = new Vector2(0.25f, 0.75f),
                    alignment = SpriteAlignment.Custom,
                    border = new Vector4(0, 8, 0, 8),
                },
            });
            dp.Apply();
            big.SaveAndReimport();
        }

        private static Material BuildTexturedMaterials(out Material packageMat)
        {
            Shader lit = Shader.Find("Universal Render Pipeline/Lit");
            var tga = AssetDatabase.LoadAssetAtPath<Texture2D>("Assets/Textures/Gradient.tga");
            var exr = AssetDatabase.LoadAssetAtPath<Texture2D>("Assets/Textures/Sky.exr");
            var pixel = AssetDatabase.LoadAssetAtPath<Texture2D>(PackageTexturePath);
            if (tga == null || exr == null || pixel == null)
            {
                throw new InvalidOperationException("a texture is missing: Gradient.tga, Sky.exr or " + PackageTexturePath);
            }

            var textured = new Material(lit) { name = "CaseTextured" };
            textured.SetTexture("_BaseMap", tga);
            textured.SetTexture("_EmissionMap", exr);
            textured.SetColor("_EmissionColor", Color.white);
            textured.EnableKeyword("_EMISSION");
            BaseShaderGUI.SetMaterialKeywords(textured);
            AssetDatabase.CreateAsset(textured, CasesDir + "/CaseTextured.mat");

            packageMat = new Material(lit) { name = "CasePackage" };
            packageMat.SetTexture("_BaseMap", pixel);
            BaseShaderGUI.SetMaterialKeywords(packageMat);
            AssetDatabase.CreateAsset(packageMat, CasesDir + "/CasePackage.mat");
            return textured;
        }

        private static void ConfigureClusterModel()
        {
            var imp = (ModelImporter)AssetImporter.GetAtPath("Assets/Models/ClusterModel.fbx");
            imp.animationType = ModelImporterAnimationType.None;
            imp.importAnimation = false;
            imp.SaveAndReimport();
        }

        // ---- prefabs ------------------------------------------------------------------------

        private static GameObject BuildOrphanSourcePrefab()
        {
            var root = new GameObject("OrphanSource");
            root.AddComponent<BoxCollider>().size = Vector3.one;
            root.AddComponent<FixtureMarker>().note = "source";
            var part = new GameObject("Part");
            part.transform.SetParent(root.transform, false);
            part.AddComponent<SphereCollider>().radius = 0.5f;
            var doomed = new GameObject("Doomed");
            doomed.transform.SetParent(root.transform, false);
            doomed.transform.localPosition = new Vector3(0f, 2f, 0f);
            doomed.AddComponent<CapsuleCollider>().height = 2f;
            GameObject prefab = PrefabUtility.SaveAsPrefabAsset(root, CasesDir + "/OrphanSource.prefab");
            UnityEngine.Object.DestroyImmediate(root);
            return prefab;
        }

        /// <summary>
        /// What an instance still overrides is taken away from the prefab: its box collider (the
        /// override of a component) and its child "Doomed" (the overrides of an object and of a
        /// component of it). "Part" stays, with an ordinary override, to show the two side by side.
        /// </summary>
        private static void RemoveFromOrphanSource()
        {
            string path = CasesDir + "/OrphanSource.prefab";
            GameObject contents = PrefabUtility.LoadPrefabContents(path);
            try
            {
                UnityEngine.Object.DestroyImmediate(contents.GetComponent<BoxCollider>());
                UnityEngine.Object.DestroyImmediate(contents.transform.Find("Doomed").gameObject);
                PrefabUtility.SaveAsPrefabAsset(contents, path);
            }
            finally
            {
                PrefabUtility.UnloadPrefabContents(contents);
            }
        }

        private static GameObject BuildDoomedPrefab()
        {
            var root = new GameObject("DoomedPrefab");
            root.AddComponent<SphereCollider>().radius = 0.25f;
            GameObject prefab = PrefabUtility.SaveAsPrefabAsset(root, CasesDir + "/Doomed.prefab");
            UnityEngine.Object.DestroyImmediate(root);
            return prefab;
        }

        /// <summary>
        /// A prefab that holds an instance of another, which is deleted once the scene is saved: a
        /// missing instance inside a prefab asset (with an id of its own, like the scene's).
        /// </summary>
        private static void BuildHostOfMissingPrefab()
        {
            var nestedRoot = new GameObject("DoomedNested");
            nestedRoot.AddComponent<SphereCollider>();
            GameObject nested = PrefabUtility.SaveAsPrefabAsset(nestedRoot, CasesDir + "/DoomedNested.prefab");
            UnityEngine.Object.DestroyImmediate(nestedRoot);

            var host = new GameObject("HostOfMissing");
            host.AddComponent<FixtureMarker>().note = "host";
            var inside = (GameObject)PrefabUtility.InstantiatePrefab(nested);
            inside.transform.SetParent(host.transform, false);
            inside.transform.localPosition = new Vector3(1f, 0f, 0f);
            PrefabUtility.SaveAsPrefabAsset(host, CasesDir + "/HostOfMissing.prefab");
            UnityEngine.Object.DestroyImmediate(host);
        }

        /// <summary>
        /// A prefab that is an instance of a model with one of its objects deleted (a prefab
        /// variant of the model: `removed_objects`).
        /// </summary>
        private static GameObject BuildClusterWithRemovedObject()
        {
            var fbx = AssetDatabase.LoadAssetAtPath<GameObject>("Assets/Models/ClusterModel.fbx");
            var instance = (GameObject)PrefabUtility.InstantiatePrefab(fbx);
            instance.name = "ClusterRemoved";
            UnityEngine.Object.DestroyImmediate(instance.transform.Find("PartB").gameObject);
            GameObject prefab = PrefabUtility.SaveAsPrefabAsset(instance, CasesDir + "/ClusterRemoved.prefab");
            UnityEngine.Object.DestroyImmediate(instance);
            return prefab;
        }

        private static GameObject BuildSkinCasesPrefab()
        {
            Material unlit = AssetDatabase.LoadAssetAtPath<Material>("Assets/Materials/UrpUnlitFlat.mat");

            var root = new GameObject("SkinCases");
            var skeleton = new GameObject("Skeleton");
            skeleton.transform.SetParent(root.transform, false);
            var bones = new Transform[6];
            for (int i = 0; i < bones.Length; i++)
            {
                var b = new GameObject("Bone" + i);
                b.transform.SetParent(skeleton.transform, false);
                b.transform.localPosition = new Vector3(0.2f * i, 0.1f * i, 0f);
                bones[i] = b.transform;
            }
            var bind = new Matrix4x4[bones.Length];
            for (int i = 0; i < bones.Length; i++)
            {
                bind[i] = bones[i].worldToLocalMatrix * root.transform.localToWorldMatrix;
            }

            string meshPath = CasesDir + "/SkinMany.asset";
            Mesh many = Quad("SkinMany");
            // Four vertices with six, one, two and five influences. Unity's variable-count API takes
            // a vertex's weights heaviest first, and drops every weight when one vertex has none
            // (a vertex with no influence is made with the BoneWeight[] setter, below).
            var perVertex = new NativeArray<byte>(new byte[] { 6, 1, 2, 5 }, Allocator.Temp);
            var weights = new NativeArray<BoneWeight1>(new[]
            {
                Weight(0, 0.4f), Weight(1, 0.25f), Weight(2, 0.15f), Weight(3, 0.1f), Weight(4, 0.06f), Weight(5, 0.04f),
                Weight(1, 1f),
                Weight(2, 0.75f), Weight(3, 0.25f),
                Weight(5, 0.5f), Weight(4, 0.2f), Weight(3, 0.15f), Weight(2, 0.1f), Weight(1, 0.05f),
            }, Allocator.Temp);
            many.SetBoneWeights(perVertex, weights);
            many.bindposes = bind;
            perVertex.Dispose();
            weights.Dispose();
            AssetDatabase.CreateAsset(many, meshPath);

            // A vertex that no bone moves (the third), beside ones with two, one and three.
            Mesh unweighted = Quad("SkinUnweighted");
            unweighted.boneWeights = new[]
            {
                new BoneWeight { boneIndex0 = 0, weight0 = 0.6f, boneIndex1 = 1, weight1 = 0.4f },
                new BoneWeight { boneIndex0 = 1, weight0 = 1f },
                new BoneWeight(),
                new BoneWeight { boneIndex0 = 2, weight0 = 0.5f, boneIndex1 = 3, weight1 = 0.25f, boneIndex2 = 1, weight2 = 0.25f },
            };
            unweighted.bindposes = new[] { bind[0], bind[1], bind[2], bind[3] };
            AssetDatabase.AddObjectToAsset(unweighted, meshPath);

            Mesh blend = Quad("SkinBlend");
            var one = new NativeArray<byte>(new byte[] { 1, 1, 1, 1 }, Allocator.Temp);
            var oneWeights = new NativeArray<BoneWeight1>(new[] { Weight(0, 1f), Weight(0, 1f), Weight(0, 1f), Weight(0, 1f) }, Allocator.Temp);
            blend.SetBoneWeights(one, oneWeights);
            blend.bindposes = new[] { bind[0] };
            one.Dispose();
            oneWeights.Dispose();
            var up = new[] { Vector3.up * 0.1f, Vector3.up * 0.1f, Vector3.up * 0.2f, Vector3.up * 0.2f };
            var tilt = new[] { Vector3.forward, Vector3.forward, Vector3.forward, Vector3.forward };
            var none = new Vector3[4];
            blend.AddBlendShapeFrame("Smile", 100f, up, tilt, none);
            blend.AddBlendShapeFrame("Wide", 50f, new[] { Vector3.right * 0.05f, Vector3.zero, Vector3.zero, Vector3.right * 0.05f }, none, none);
            blend.AddBlendShapeFrame("Wide", 100f, new[] { Vector3.right * 0.1f, Vector3.zero, Vector3.zero, Vector3.right * 0.1f }, none, none);
            AssetDatabase.AddObjectToAsset(blend, meshPath);

            Mesh big = new Mesh { name = "Index32Quad", indexFormat = IndexFormat.UInt32 };
            big.vertices = QuadVertices();
            big.triangles = new[] { 0, 2, 1, 0, 3, 2 };
            big.RecalculateNormals();
            big.RecalculateBounds();
            AssetDatabase.AddObjectToAsset(big, meshPath);

            var manyGo = new GameObject("SkinMany");
            manyGo.transform.SetParent(root.transform, false);
            var smr = manyGo.AddComponent<SkinnedMeshRenderer>();
            smr.sharedMesh = many;
            smr.bones = bones;
            smr.rootBone = bones[0];
            smr.sharedMaterial = unlit;

            var unweightedGo = new GameObject("SkinUnweighted");
            unweightedGo.transform.SetParent(root.transform, false);
            unweightedGo.transform.localPosition = new Vector3(1f, 0f, 0f);
            var smr3 = unweightedGo.AddComponent<SkinnedMeshRenderer>();
            smr3.sharedMesh = unweighted;
            smr3.bones = new[] { bones[0], bones[1], bones[2], bones[3] };
            smr3.rootBone = bones[0];
            smr3.sharedMaterial = unlit;

            var blendGo = new GameObject("SkinBlend");
            blendGo.transform.SetParent(root.transform, false);
            blendGo.transform.localPosition = new Vector3(2f, 0f, 0f);
            var smr2 = blendGo.AddComponent<SkinnedMeshRenderer>();
            smr2.sharedMesh = blend;
            smr2.bones = new[] { bones[0] };
            smr2.rootBone = bones[0];
            smr2.sharedMaterial = unlit;
            smr2.SetBlendShapeWeight(0, 40f);

            var bigGo = new GameObject("Index32");
            bigGo.transform.SetParent(root.transform, false);
            bigGo.transform.localPosition = new Vector3(4f, 0f, 0f);
            bigGo.AddComponent<MeshFilter>().sharedMesh = big;
            bigGo.AddComponent<MeshRenderer>().sharedMaterial = unlit;

            AssetDatabase.SaveAssets();
            GameObject prefab = PrefabUtility.SaveAsPrefabAsset(root, CasesDir + "/SkinCases.prefab");
            UnityEngine.Object.DestroyImmediate(root);
            return prefab;
        }

        private static BoneWeight1 Weight(int bone, float weight) => new BoneWeight1 { boneIndex = bone, weight = weight };

        private static Vector3[] QuadVertices() => new[]
        {
            new Vector3(0f, 0f, 0f), new Vector3(1f, 0f, 0f), new Vector3(1f, 1f, 0f), new Vector3(0f, 1f, 0f),
        };

        private static Mesh Quad(string name)
        {
            var m = new Mesh { name = name };
            m.vertices = QuadVertices();
            m.normals = new[] { Vector3.back, Vector3.back, Vector3.back, Vector3.back };
            m.uv = new[] { new Vector2(0f, 0f), new Vector2(1f, 0f), new Vector2(1f, 1f), new Vector2(0f, 1f) };
            m.triangles = new[] { 0, 2, 1, 0, 3, 2 };
            m.RecalculateBounds();
            return m;
        }

        // ---- clips and controllers ----------------------------------------------------------

        private static (AnimationClip, AnimationClip, AnimationClip, AnimationClip, AnimationClip) BuildClips()
        {
            var spin = new AnimationClip { name = "CaseSpin", frameRate = 30f };
            spin.SetCurve("Arm", typeof(Transform), "localEulerAngles.z",
                new AnimationCurve(new Keyframe(0f, 0f), new Keyframe(0.5f, 90f)));
            AssetDatabase.CreateAsset(spin, CasesDir + "/CaseSpin.anim");

            var bob = new AnimationClip { name = "CaseBob", frameRate = 30f };
            bob.SetCurve("Arm/Hand", typeof(Transform), "localPosition.y",
                new AnimationCurve(new Keyframe(0f, 0f), new Keyframe(0.25f, 0.5f), new Keyframe(0.5f, 0f)));
            AssetDatabase.CreateAsset(bob, CasesDir + "/CaseBob.anim");

            // Played only by a synced layer's override: nothing else names it.
            var over = new AnimationClip { name = "CaseOverride", frameRate = 30f };
            over.SetCurve("Arm", typeof(Transform), "localPosition.x",
                new AnimationCurve(new Keyframe(0f, 0f), new Keyframe(0.4f, 1f)));
            AssetDatabase.CreateAsset(over, CasesDir + "/CaseOverride.anim");

            var legacy = new AnimationClip { name = "CaseLegacy", frameRate = 30f, legacy = true, wrapMode = WrapMode.Loop };
            legacy.SetCurve("", typeof(Transform), "localPosition.x",
                new AnimationCurve(new Keyframe(0f, 0f), new Keyframe(1f, 2f)));
            AssetDatabase.CreateAsset(legacy, CasesDir + "/CaseLegacy.anim");

            // A Humanoid clip that also drives a parameter of the Animator it plays on.
            AnimationClip humanSource = null;
            foreach (UnityEngine.Object obj in AssetDatabase.LoadAllAssetsAtPath("Assets/Models/HumanoidHero.fbx"))
            {
                if (obj is AnimationClip c && !c.name.StartsWith("__preview__", StringComparison.Ordinal))
                {
                    humanSource = c;
                    break;
                }
            }
            if (humanSource == null) throw new InvalidOperationException("HumanoidHero.fbx has no clip");
            var heroParam = new AnimationClip { name = "HeroWalkParam" };
            EditorUtility.CopySerialized(humanSource, heroParam);
            heroParam.name = "HeroWalkParam";
            AnimationUtility.SetEditorCurve(heroParam,
                EditorCurveBinding.FloatCurve("", typeof(Animator), "SpeedParam"),
                new AnimationCurve(new Keyframe(0f, 0f), new Keyframe(0.25f, 1f)));
            AssetDatabase.CreateAsset(heroParam, CasesDir + "/HeroWalkParam.anim");

            AssetDatabase.SaveAssets();
            return (spin, bob, over, legacy, heroParam);
        }

        /// <summary>
        /// Layer 0 has a state named with a slash, a sub-state machine with an exit transition and
        /// a state-machine behaviour on a state and on the sub-machine; layer 1 syncs with it and
        /// overrides one state's motion and behaviours.
        /// </summary>
        private static AnimatorController BuildSyncedController(AnimationClip spin, AnimationClip bob, AnimationClip over)
        {
            string path = CasesDir + "/CaseController.controller";
            AnimatorController ctrl = AnimatorController.CreateAnimatorControllerAtPath(path);
            ctrl.AddParameter("Speed", AnimatorControllerParameterType.Float);
            ctrl.AddParameter("Go", AnimatorControllerParameterType.Trigger);
            ctrl.AddParameter("Mode", AnimatorControllerParameterType.Int);
            ctrl.AddParameter("Flag", AnimatorControllerParameterType.Bool);

            AnimatorStateMachine root = ctrl.layers[0].stateMachine;
            AnimatorState idle = root.AddState("Idle", new Vector3(200, 60, 0));
            idle.motion = spin;
            root.defaultState = idle;
            AnimatorState fast = root.AddState("Run/Fast", new Vector3(200, 160, 0));
            fast.motion = bob;

            AnimatorStateMachine sub = root.AddStateMachine("Sub", new Vector3(480, 100, 0));
            AnimatorState inner = sub.AddState("Inner", new Vector3(240, 60, 0));
            inner.motion = bob;
            sub.defaultState = inner;
            sub.AddEntryTransition(inner);

            FixtureStateBehaviour idleBehaviour = idle.AddStateMachineBehaviour<FixtureStateBehaviour>();
            idleBehaviour.label = "idle";
            idleBehaviour.amount = 2.5f;
            idleBehaviour.times = 3;
            FixtureStateBehaviour subBehaviour = sub.AddStateMachineBehaviour<FixtureStateBehaviour>();
            subBehaviour.label = "sub";

            AnimatorStateTransition toFast = idle.AddTransition(fast);
            toFast.hasExitTime = true;
            toFast.exitTime = 0.9f;
            toFast.AddCondition(AnimatorConditionMode.Greater, 0.1f, "Speed");
            AnimatorStateTransition toSub = fast.AddTransition(sub);
            toSub.hasExitTime = false;
            toSub.AddCondition(AnimatorConditionMode.Equals, 2f, "Mode");
            AnimatorStateTransition toInner = idle.AddTransition(inner);
            toInner.hasExitTime = false;
            toInner.AddCondition(AnimatorConditionMode.If, 0f, "Flag");
            AnimatorStateTransition any = root.AddAnyStateTransition(fast);
            any.AddCondition(AnimatorConditionMode.If, 0f, "Go");

            // Out of the sub-machine: to a state of its parent, and to the exit.
            AnimatorTransition leave = root.AddStateMachineTransition(sub, idle);
            leave.AddCondition(AnimatorConditionMode.IfNot, 0f, "Flag");
            AnimatorStateTransition exit = inner.AddExitTransition();
            exit.hasExitTime = true;
            exit.exitTime = 1f;

            ctrl.AddLayer("Synced");
            AnimatorControllerLayer[] layers = ctrl.layers;
            AnimatorControllerLayer synced = layers[1];
            synced.syncedLayerIndex = 0;
            synced.defaultWeight = 0.75f;
            synced.SetOverrideMotion(idle, over);
            var overrideBehaviour = ScriptableObject.CreateInstance<FixtureStateBehaviour>();
            overrideBehaviour.name = "FixtureStateBehaviour";
            overrideBehaviour.label = "synced";
            AssetDatabase.AddObjectToAsset(overrideBehaviour, ctrl);
            synced.SetOverrideBehaviours(idle, new StateMachineBehaviour[] { overrideBehaviour });
            layers[1] = synced;
            ctrl.layers = layers;

            EditorUtility.SetDirty(ctrl);
            AssetDatabase.SaveAssets();
            return ctrl;
        }

        private static AnimatorController BuildHeroController(AnimationClip heroParam)
        {
            string path = CasesDir + "/CaseHeroController.controller";
            AnimatorController ctrl = AnimatorController.CreateAnimatorControllerAtPath(path);
            ctrl.AddParameter("SpeedParam", AnimatorControllerParameterType.Float);
            AnimatorState walk = ctrl.layers[0].stateMachine.AddState("Walk", new Vector3(200, 60, 0));
            walk.motion = heroParam;
            ctrl.layers[0].stateMachine.defaultState = walk;
            AssetDatabase.SaveAssets();
            return ctrl;
        }

        private static GameObject BuildRigPrefab(AnimatorController controller)
        {
            var root = new GameObject("CaseRig");
            var arm = new GameObject("Arm");
            arm.transform.SetParent(root.transform, false);
            arm.transform.localPosition = new Vector3(0f, 1f, 0f);
            var hand = new GameObject("Hand");
            hand.transform.SetParent(arm.transform, false);
            hand.transform.localPosition = new Vector3(0.5f, 0f, 0f);
            root.AddComponent<Animator>().runtimeAnimatorController = controller;
            GameObject prefab = PrefabUtility.SaveAsPrefabAsset(root, CasesDir + "/CaseRig.prefab");
            UnityEngine.Object.DestroyImmediate(root);
            return prefab;
        }

        /// <summary>
        /// A rig whose script changes the hierarchy when its copy wakes up (adds a child in front,
        /// removes "Twin"): the clip is sampled on a copy that is not the rig.
        /// </summary>
        private static void BuildMutatingRigPrefab(AnimatorController controller)
        {
            // The script first: it changes the hierarchy it wakes up on (it does in the Editor, and
            // the exporter's copy), so it must wake up before the children exist. The prefab is in no
            // scene: a scene object that mutated on load would no longer be what the file says.
            var root = new GameObject("MutatingRig");
            root.AddComponent<FixtureRigMutator>();
            var arm = new GameObject("Arm");
            arm.transform.SetParent(root.transform, false);
            arm.transform.localPosition = new Vector3(0f, 1f, 0f);
            var hand = new GameObject("Hand");
            hand.transform.SetParent(arm.transform, false);
            hand.transform.localPosition = new Vector3(0.5f, 0f, 0f);
            var twin = new GameObject("Twin");
            twin.transform.SetParent(root.transform, false);
            twin.transform.localPosition = new Vector3(0f, 0f, 1f);
            root.AddComponent<Animator>().runtimeAnimatorController = controller;
            PrefabUtility.SaveAsPrefabAsset(root, CasesDir + "/MutatingRig.prefab");
            UnityEngine.Object.DestroyImmediate(root);
        }

        // ---- the scene ----------------------------------------------------------------------

        private static void BuildScene(
            GameObject orphanSource, GameObject doomed, GameObject skinCases, GameObject clusterRemoved,
            GameObject rig, AnimatorController heroController, Material texturedMat, Material packageMat,
            AnimationClip legacyClip)
        {
            Scene scene = EditorSceneManager.NewScene(NewSceneSetup.EmptyScene, NewSceneMode.Single);

            // 1. An instance whose overrides name a component and an object the prefab no longer has
            //    (taken away after the scene is saved), beside one that still has its target.
            var orphan = (GameObject)PrefabUtility.InstantiatePrefab(orphanSource);
            orphan.name = "OrphanInstance";
            orphan.GetComponent<BoxCollider>().size = new Vector3(2f, 3f, 4f);
            orphan.GetComponent<FixtureMarker>().note = "override";
            orphan.transform.Find("Part").GetComponent<SphereCollider>().radius = 0.9f;
            orphan.transform.Find("Doomed").localPosition = new Vector3(0f, 5f, 0f);
            orphan.transform.Find("Doomed").GetComponent<CapsuleCollider>().height = 3f;

            // 2. A prefab instance added inside another instance.
            var prefabA = AssetDatabase.LoadAssetAtPath<GameObject>("Assets/Prefabs/PrefabA.prefab");
            var prefabB = AssetDatabase.LoadAssetAtPath<GameObject>("Assets/Prefabs/PrefabB.prefab");
            var host = (GameObject)PrefabUtility.InstantiatePrefab(prefabA);
            host.name = "AddedNestedHost";
            host.transform.localPosition = new Vector3(4f, 0f, 0f);
            var inner = (GameObject)PrefabUtility.InstantiatePrefab(prefabB, host.transform.Find("Extra"));
            inner.name = "InnerB";
            inner.transform.localPosition = new Vector3(0f, 0.5f, 0f);

            // 3. An instance of a prefab that is deleted once the scene is saved.
            var gone = (GameObject)PrefabUtility.InstantiatePrefab(doomed);
            gone.name = "DoomedInstance";
            gone.transform.localPosition = new Vector3(8f, 0f, 0f);
            var gone2 = (GameObject)PrefabUtility.InstantiatePrefab(doomed);
            gone2.name = "DoomedInstanceToo";
            gone2.transform.localPosition = new Vector3(9f, 0f, 0f);

            // 4. Skin: six influences, one, none, two; blend shapes; 32-bit indices.
            var skin = (GameObject)PrefabUtility.InstantiatePrefab(skinCases);
            skin.transform.localPosition = new Vector3(12f, 0f, 0f);

            // 5. A model prefab with an object removed, and a model instance with one removed here.
            var removedPrefab = (GameObject)PrefabUtility.InstantiatePrefab(clusterRemoved);
            removedPrefab.transform.localPosition = new Vector3(16f, 0f, 0f);
            var cluster = AssetDatabase.LoadAssetAtPath<GameObject>("Assets/Models/ClusterModel.fbx");
            var removedHere = (GameObject)PrefabUtility.InstantiatePrefab(cluster);
            removedHere.name = "ClusterModelRemovedHere";
            removedHere.transform.localPosition = new Vector3(18f, 0f, 0f);
            UnityEngine.Object.DestroyImmediate(removedHere.transform.Find("PartC").gameObject);

            // 6. The synced controller, on a rig that is a prefab.
            var rigInstance = (GameObject)PrefabUtility.InstantiatePrefab(rig);
            rigInstance.transform.localPosition = new Vector3(20f, 0f, 0f);

            // 7. A Humanoid clip that drives a parameter, on a Humanoid model's instance.
            var hero = AssetDatabase.LoadAssetAtPath<GameObject>("Assets/Models/HumanoidHero.fbx");
            var heroInstance = (GameObject)PrefabUtility.InstantiatePrefab(hero);
            heroInstance.name = "HeroParamInstance";
            heroInstance.transform.localPosition = new Vector3(24f, 0f, 0f);
            Animator heroAnimator = heroInstance.GetComponent<Animator>();
            if (heroAnimator == null) heroAnimator = heroInstance.AddComponent<Animator>();
            heroAnimator.runtimeAnimatorController = heroController;

            // 8. Textures: a TGA, an EXR and one of a package that is not under the project.
            AddQuad("TexturedQuad", texturedMat, new Vector3(28f, 0f, 0f));
            AddQuad("PackageQuad", packageMat, new Vector3(30f, 0f, 0f));

            // 9. A sprite sheet whose texture is imported below its source size.
            Sprite[] sprites = AssetDatabase.LoadAllAssetsAtPath("Assets/Textures/SheetBig.png").OfType<Sprite>()
                .OrderBy(s => s.name, StringComparer.Ordinal).ToArray();
            for (int i = 0; i < sprites.Length; i++)
            {
                var go = new GameObject("Sprite_" + sprites[i].name);
                go.transform.localPosition = new Vector3(32f + 2f * i, 0f, 0f);
                go.AddComponent<SpriteRenderer>().sprite = sprites[i];
            }

            // 10. A legacy clip, played by an Animation component.
            var legacyHolder = new GameObject("LegacyHolder");
            legacyHolder.transform.localPosition = new Vector3(36f, 0f, 0f);
            var animation = legacyHolder.AddComponent<Animation>();
            animation.clip = legacyClip;
            using (var so = new SerializedObject(animation))
            {
                SerializedProperty list = so.FindProperty("m_Animations");
                list.arraySize = 1;
                list.GetArrayElementAtIndex(0).objectReferenceValue = legacyClip;
                so.ApplyModifiedPropertiesWithoutUndo();
            }

            if (!EditorSceneManager.SaveScene(scene, ScenePath))
            {
                throw new InvalidOperationException("the scene could not be saved");
            }
        }

        private static void AddQuad(string name, Material material, Vector3 position)
        {
            var go = new GameObject(name);
            go.transform.localPosition = position;
            go.AddComponent<MeshFilter>().sharedMesh = Resources.GetBuiltinResource<Mesh>("Quad.fbx");
            go.AddComponent<MeshRenderer>().sharedMaterial = material;
        }
    }
}
