using System;
using System.Collections.Generic;
using System.IO;
using Trino.Fixture;
using UnityEditor;
using UnityEditor.Animations;
using UnityEditor.Events;
using UnityEditor.SceneManagement;
using UnityEditor.U2D.Sprites;
using UnityEngine;
using UnityEngine.Rendering;
using UnityEngine.Rendering.Universal;
using UnityEngine.SceneManagement;
using UnityEngine.UI;

namespace Trino.Fixture.Editor
{
    /// <summary>
    /// Constructs all Unity assets, prefabs, animations, URP settings, and FixtureScene.unity
    /// for tools/unity/fixture so that the checked-in project is 100% native Unity 6.3 URP data.
    /// The project is checked in as built. Running this again rebuilds the scene and the prefabs with
    /// new file ids: export the fixture again afterwards (tools/unity/README.md).
    ///   Unity -batchmode -projectPath tools/unity/fixture -executeMethod Trino.Fixture.Editor.FixtureBuilder.BuildAll -quit
    /// </summary>
    public static class FixtureBuilder
    {
        public static void BuildAll()
        {
            Debug.Log("[FixtureBuilder] Building Unity 6.3 URP fixture...");
            EnsureFolders();
            ConfigureProjectSettingsAndUrp();
            ConfigureTexturesAndAudio();
            ConfigureModels();
            var (procMesh1, procMesh2, procMat) = BuildProceduralMeshesAsset();
            var (matLit, matUnlit, matCustom) = BuildMaterials();
            var (configA, configB) = BuildScriptableObjects();
            var (prefabB, prefabA, prefabVariant, modelWrapper) = BuildPrefabs(matLit, matUnlit);
            var (heroWalk, matPulse, heroCtrl, genericCtrl) = BuildAnimationsAndControllers(matLit);
            VolumeProfile volProfile = BuildVolumeProfile();
            BuildScene(
                procMesh1, procMesh2, procMat,
                matLit, matUnlit, matCustom,
                configA,
                prefabA, prefabVariant, modelWrapper,
                heroCtrl, genericCtrl,
                volProfile);

            AssetDatabase.SaveAssets();
            AssetDatabase.Refresh();
            Debug.Log("[FixtureBuilder] Done!");
        }

        private static void EnsureFolders()
        {
            string[] dirs =
            {
                "Assets/Settings",
                "Assets/Meshes",
                "Assets/Materials",
                "Assets/Prefabs",
                "Assets/Animations",
                "Assets/Data",
                "Assets/Scenes",
            };
            foreach (string d in dirs)
            {
                if (!AssetDatabase.IsValidFolder(d))
                {
                    string parent = Path.GetDirectoryName(d).Replace('\\', '/');
                    string leaf = Path.GetFileName(d);
                    AssetDatabase.CreateFolder(parent, leaf);
                }
            }
        }

        private static void ConfigureProjectSettingsAndUrp()
        {
            PlayerSettings.productName = "TrinoUnityFixture";
            PlayerSettings.colorSpace = ColorSpace.Linear;

            // Create URP Renderer + Pipeline Asset
            const string rendererPath = "Assets/Settings/FixtureRenderer.asset";
            const string pipelinePath = "Assets/Settings/FixtureURP.asset";

            var rendererData = AssetDatabase.LoadAssetAtPath<UniversalRendererData>(rendererPath);
            if (rendererData == null)
            {
                rendererData = ScriptableObject.CreateInstance<UniversalRendererData>();
                AssetDatabase.CreateAsset(rendererData, rendererPath);
            }

            var urpAsset = AssetDatabase.LoadAssetAtPath<UniversalRenderPipelineAsset>(pipelinePath);
            if (urpAsset == null)
            {
                urpAsset = UniversalRenderPipelineAsset.Create(rendererData);
                AssetDatabase.CreateAsset(urpAsset, pipelinePath);
            }
            GraphicsSettings.defaultRenderPipeline = urpAsset;
            QualitySettings.renderPipeline = urpAsset;

            // Configure custom layers & tag in TagManager
            UnityEngine.Object[] tagMgr = AssetDatabase.LoadAllAssetsAtPath("ProjectSettings/TagManager.asset");
            if (tagMgr != null && tagMgr.Length > 0)
            {
                using (var so = new SerializedObject(tagMgr[0]))
                {
                    SerializedProperty layers = so.FindProperty("layers");
                    if (layers != null && layers.arraySize >= 12)
                    {
                        layers.GetArrayElementAtIndex(8).stringValue = "Ground";
                        layers.GetArrayElementAtIndex(9).stringValue = "Player";
                        layers.GetArrayElementAtIndex(10).stringValue = "Hazard";
                    }
                    SerializedProperty tags = so.FindProperty("tags");
                    if (tags != null)
                    {
                        tags.ClearArray();
                        tags.InsertArrayElementAtIndex(0);
                        tags.GetArrayElementAtIndex(0).stringValue = "FixtureTag";
                    }
                    so.ApplyModifiedPropertiesWithoutUndo();
                }
            }

            // Ignore collision between Ground (8) and Hazard (10)
            Physics.IgnoreLayerCollision(8, 10, true);
            AssetDatabase.SaveAssets();
        }

        private static void ConfigureTexturesAndAudio()
        {
            // SpriteSheet.png: Sprite Multiple with 2 rects and 9-slice border
            const string sheetPath = "Assets/Textures/SpriteSheet.png";
            var sheetImp = AssetImporter.GetAtPath(sheetPath) as TextureImporter;
            if (sheetImp != null)
            {
                sheetImp.textureType = TextureImporterType.Sprite;
                sheetImp.spriteImportMode = SpriteImportMode.Multiple;
                sheetImp.spritePixelsPerUnit = 16f;
                sheetImp.filterMode = FilterMode.Point;
                sheetImp.mipmapEnabled = false;
                sheetImp.alphaIsTransparency = true;

                var factory = new SpriteDataProviderFactories();
                factory.Init();
                ISpriteEditorDataProvider dp = factory.GetSpriteEditorDataProviderFromObject(sheetImp);
                dp.InitSpriteEditorDataProvider();
                dp.SetSpriteRects(new[]
                {
                    new SpriteRect
                    {
                        name = "TileRed",
                        spriteID = new GUID("7b1f0c2a4d3e45f6a7b8c9d0e1f20311"),
                        rect = new Rect(0, 0, 16, 16),
                        pivot = new Vector2(0.5f, 0.5f),
                        alignment = SpriteAlignment.Center,
                        border = new Vector4(2, 2, 2, 2),
                    },
                    new SpriteRect
                    {
                        name = "TileBlue",
                        spriteID = new GUID("7b1f0c2a4d3e45f6a7b8c9d0e1f20322"),
                        rect = new Rect(16, 0, 16, 16),
                        pivot = new Vector2(0.25f, 0.75f),
                        alignment = SpriteAlignment.Custom,
                        border = new Vector4(1, 1, 1, 1),
                    },
                });
                dp.Apply();
                sheetImp.SaveAndReimport();
            }

            // Brick.jpg: JPEG with Standalone platform max_size override
            const string brickPath = "Assets/Textures/Brick.jpg";
            var brickImp = AssetImporter.GetAtPath(brickPath) as TextureImporter;
            if (brickImp != null)
            {
                brickImp.textureType = TextureImporterType.Default;
                brickImp.mipmapEnabled = true;
                brickImp.wrapMode = TextureWrapMode.Repeat;
                brickImp.maxTextureSize = 256;
                var ps = brickImp.GetPlatformTextureSettings("Standalone");
                ps.overridden = true;
                ps.maxTextureSize = 64;
                brickImp.SetPlatformTextureSettings(ps);
                brickImp.SaveAndReimport();
            }

            // Beep.ogg
            const string audioPath = "Assets/Audio/Beep.ogg";
            var audioImp = AssetImporter.GetAtPath(audioPath) as AudioImporter;
            if (audioImp != null)
            {
                audioImp.forceToMono = true;
                audioImp.SaveAndReimport();
            }
        }

        private static void ConfigureModels()
        {
            // AsymmetricF.fbx: Generic rig with embedded SpinF clip
            const string fPath = "Assets/Models/AsymmetricF.fbx";
            var fImp = AssetImporter.GetAtPath(fPath) as ModelImporter;
            if (fImp != null)
            {
                fImp.animationType = ModelImporterAnimationType.Generic;
                fImp.importAnimation = true;
                fImp.isReadable = false; // verifies exporter reads non-readable meshes!
                fImp.SaveAndReimport();
            }

            // HumanoidHero.fbx: Humanoid rig (> 32 bones, 4 weights)
            const string heroPath = "Assets/Models/HumanoidHero.fbx";
            var heroImp = AssetImporter.GetAtPath(heroPath) as ModelImporter;
            if (heroImp != null)
            {
                heroImp.animationType = ModelImporterAnimationType.Human;
                heroImp.avatarSetup = ModelImporterAvatarSetup.CreateFromThisModel;
                heroImp.importAnimation = true;
                heroImp.skinWeights = ModelImporterSkinWeights.Custom;
                heroImp.maxBonesPerVertex = 4;
                heroImp.isReadable = true;
                heroImp.SaveAndReimport();

                // Explicitly bind every required + finger humanoid bone so Avatar.isValid is guaranteed true.
                HumanDescription hd = heroImp.humanDescription;
                string[] mapped =
                {
                    "Hips", "Spine", "Chest", "UpperChest", "Neck", "Head", "Jaw",
                    "LeftShoulder", "LeftUpperArm", "LeftLowerArm", "LeftHand",
                    "RightShoulder", "RightUpperArm", "RightLowerArm", "RightHand",
                    "LeftUpperLeg", "LeftLowerLeg", "LeftFoot", "LeftToes",
                    "RightUpperLeg", "RightLowerLeg", "RightFoot", "RightToes",
                };
                var hbones = new HumanBone[mapped.Length];
                for (int i = 0; i < mapped.Length; i++)
                {
                    hbones[i] = new HumanBone
                    {
                        humanName = mapped[i],
                        boneName = mapped[i],
                        limit = new HumanLimit { useDefaultValues = true },
                    };
                }
                hd.human = hbones;
                heroImp.humanDescription = hd;
                heroImp.SaveAndReimport();

                foreach (UnityEngine.Object o in AssetDatabase.LoadAllAssetsAtPath(heroPath))
                {
                    if (o is Avatar av)
                    {
                        Debug.Log($"[FixtureBuilder] HumanoidHero Avatar: isValid={av.isValid}, isHuman={av.isHuman}, humanBones={av.humanDescription.human.Length}, skel={av.humanDescription.skeleton.Length}");
                    }
                }
            }
        }

        private static (Mesh, Mesh, Material) BuildProceduralMeshesAsset()
        {
            const string assetPath = "Assets/Meshes/Procedural_Meshes.asset";
            if (AssetDatabase.LoadMainAssetAtPath(assetPath) != null)
            {
                AssetDatabase.DeleteAsset(assetPath);
            }

            Mesh BuildQuadMesh(string name)
            {
                var m = new Mesh { name = name };
                m.vertices = new[]
                {
                    new Vector3(0f, 0f, 0f),
                    new Vector3(1f, 0f, 0f),
                    new Vector3(1f, 1f, 0f),
                    new Vector3(0f, 1f, 0f),
                };
                m.normals = new[] { Vector3.back, Vector3.back, Vector3.back, Vector3.back };
                m.colors32 = new[]
                {
                    new Color32(255, 0, 0, 255),
                    new Color32(0, 255, 0, 255),
                    new Color32(0, 0, 255, 255),
                    new Color32(255, 255, 0, 255),
                };
                m.uv = new[]
                {
                    new Vector2(0f, 0f),
                    new Vector2(1f, 0f),
                    new Vector2(1f, 1f),
                    new Vector2(0f, 1f),
                };
                m.uv2 = new[]
                {
                    new Vector2(0f, 0f),
                    new Vector2(0.5f, 0f),
                    new Vector2(0.5f, 0.5f),
                    new Vector2(0f, 0.5f),
                };
                m.triangles = new[] { 0, 2, 1, 0, 3, 2 };
                m.RecalculateBounds();
                return m;
            }

            // Two distinct Mesh objects with identical geometry -> deduplicate to one .tuxb hash!
            Mesh m1 = BuildQuadMesh("ProcQuad_A");
            Mesh m2 = BuildQuadMesh("ProcQuad_B");
            Shader unlitShader = Shader.Find("Universal Render Pipeline/Unlit");
            var embeddedMat = new Material(unlitShader) { name = "ProcEmbeddedMat" };
            embeddedMat.SetColor("_BaseColor", new Color(0.9f, 0.85f, 0.2f, 1f));
            // URP validates a material the first time the Editor loads it (keywords, the RenderType
            // tag, the MOTIONVECTORS pass) and saves it when it quits. A `.mat` gets that at import;
            // a material stored inside another asset or a scene only on a later launch, which made
            // the first export after a rebuild differ from the second. Validate it here.
            BaseShaderGUI.SetMaterialKeywords(embeddedMat);

            AssetDatabase.CreateAsset(m1, assetPath);
            AssetDatabase.AddObjectToAsset(m2, assetPath);
            AssetDatabase.AddObjectToAsset(embeddedMat, assetPath);
            AssetDatabase.SaveAssets();
            return (m1, m2, embeddedMat);
        }

        private static (Material, Material, Material) BuildMaterials()
        {
            Texture2D brickTex = AssetDatabase.LoadAssetAtPath<Texture2D>("Assets/Textures/Brick.jpg");

            // 1. URP Lit: transparent, two-sided, emissive, with tiling & offset
            const string litPath = "Assets/Materials/UrpLitGlass.mat";
            Shader litShader = Shader.Find("Universal Render Pipeline/Lit");
            var matLit = new Material(litShader) { name = "UrpLitGlass" };
            matLit.SetFloat("_Surface", 1f); // Transparent
            matLit.SetFloat("_Blend", 0f);   // Alpha
            matLit.SetFloat("_Cull", 0f);    // Off (two-sided)
            matLit.SetFloat("_ZWrite", 0f);
            matLit.SetFloat("_SrcBlend", (float)BlendMode.SrcAlpha);
            matLit.SetFloat("_DstBlend", (float)BlendMode.OneMinusSrcAlpha);
            matLit.SetColor("_BaseColor", new Color(0.3f, 0.7f, 0.9f, 0.6f));
            matLit.SetTexture("_BaseMap", brickTex);
            matLit.SetTextureScale("_BaseMap", new Vector2(2f, 3f));
            matLit.SetTextureOffset("_BaseMap", new Vector2(0.1f, 0.2f));
            matLit.SetFloat("_Smoothness", 0.8f);
            matLit.SetFloat("_Metallic", 0.15f);
            matLit.EnableKeyword("_EMISSION");
            matLit.EnableKeyword("_SURFACE_TYPE_TRANSPARENT");
            matLit.SetColor("_EmissionColor", new Color(1.5f, 0.5f, 0.1f, 1f));
            matLit.renderQueue = (int)RenderQueue.Transparent;
            AssetDatabase.CreateAsset(matLit, litPath);

            // 2. URP Unlit
            const string unlitPath = "Assets/Materials/UrpUnlitFlat.mat";
            Shader unlitShader = Shader.Find("Universal Render Pipeline/Unlit");
            var matUnlit = new Material(unlitShader) { name = "UrpUnlitFlat" };
            matUnlit.SetColor("_BaseColor", new Color(0.2f, 0.8f, 0.4f, 1f));
            AssetDatabase.CreateAsset(matUnlit, unlitPath);

            // 3. Custom shader material
            const string customPath = "Assets/Materials/CustomMat.mat";
            Shader customShader = Shader.Find("TrinoFixture/SimpleCustom");
            var matCustom = new Material(customShader) { name = "CustomMat" };
            matCustom.SetColor("_Tint", new Color(0.8f, 0.3f, 0.6f, 1f));
            matCustom.SetTexture("_Albedo", brickTex);
            matCustom.SetFloat("_Gloss", 0.65f);
            matCustom.SetFloat("_Scale", 3.0f);
            matCustom.SetVector("_OffsetVec", new Vector4(1f, 2f, 3f, 4f));
            matCustom.SetInteger("_ModeInt", 5);
            AssetDatabase.CreateAsset(matCustom, customPath);

            AssetDatabase.SaveAssets();
            return (matLit, matUnlit, matCustom);
        }

        private static (FixtureConfig, FixtureConfig) BuildScriptableObjects()
        {
            const string bPath = "Assets/Data/ConfigB.asset";
            const string aPath = "Assets/Data/ConfigA.asset";

            var cfgB = ScriptableObject.CreateInstance<FixtureConfig>();
            cfgB.label = "config_b";
            cfgB.speed = 9.0f;
            cfgB.maxCount = 24;
            AssetDatabase.CreateAsset(cfgB, bPath);

            var cfgA = ScriptableObject.CreateInstance<FixtureConfig>();
            cfgA.label = "config_a";
            cfgA.speed = 4.25f;
            cfgA.maxCount = 8;
            cfgA.nextConfig = cfgB;
            AssetDatabase.CreateAsset(cfgA, aPath);

            AssetDatabase.SaveAssets();
            return (cfgA, cfgB);
        }

        private static (GameObject, GameObject, GameObject, GameObject) BuildPrefabs(Material matLit, Material matUnlit)
        {
            Mesh builtinCube = Resources.GetBuiltinResource<Mesh>("Cube.fbx");

            // PrefabB: root + Leaf child (MeshFilter, MeshRenderer, BoxCollider)
            var tmpB = new GameObject("PrefabB");
            var leaf = new GameObject("Leaf");
            leaf.transform.SetParent(tmpB.transform, false);
            leaf.transform.localPosition = new Vector3(0f, 1f, 0f);
            leaf.AddComponent<MeshFilter>().sharedMesh = builtinCube;
            leaf.AddComponent<MeshRenderer>().sharedMaterial = matUnlit;
            leaf.AddComponent<BoxCollider>().size = new Vector3(1f, 1f, 1f);
            GameObject prefabB = PrefabUtility.SaveAsPrefabAsset(tmpB, "Assets/Prefabs/PrefabB.prefab");
            UnityEngine.Object.DestroyImmediate(tmpB);

            // PrefabA: root + nested PrefabB instance + Extra child
            var tmpA = new GameObject("PrefabA");
            var nestedB = (GameObject)PrefabUtility.InstantiatePrefab(prefabB);
            nestedB.transform.SetParent(tmpA.transform, false);
            nestedB.transform.localPosition = new Vector3(1f, 0f, 0f);
            var extra = new GameObject("Extra");
            extra.transform.SetParent(tmpA.transform, false);
            extra.transform.localPosition = new Vector3(-1f, 0f, 0f);
            GameObject prefabA = PrefabUtility.SaveAsPrefabAsset(tmpA, "Assets/Prefabs/PrefabA.prefab");
            UnityEngine.Object.DestroyImmediate(tmpA);

            // PrefabAVariant: variant of PrefabA overriding Leaf material
            var tmpVar = (GameObject)PrefabUtility.InstantiatePrefab(prefabA);
            tmpVar.name = "PrefabAVariant";
            Transform varLeaf = tmpVar.transform.Find("PrefabB/Leaf");
            if (varLeaf != null)
            {
                varLeaf.GetComponent<MeshRenderer>().sharedMaterial = matLit;
            }
            GameObject prefabVariant = PrefabUtility.SaveAsPrefabAsset(tmpVar, "Assets/Prefabs/PrefabAVariant.prefab");
            UnityEngine.Object.DestroyImmediate(tmpVar);

            // ModelWrapper: a prefab whose root is an instance of AsymmetricF.fbx
            GameObject fbxModel = AssetDatabase.LoadAssetAtPath<GameObject>("Assets/Models/AsymmetricF.fbx");
            var tmpModel = (GameObject)PrefabUtility.InstantiatePrefab(fbxModel);
            tmpModel.name = "ModelWrapper";
            GameObject modelWrapper = PrefabUtility.SaveAsPrefabAsset(tmpModel, "Assets/Prefabs/ModelWrapper.prefab");
            UnityEngine.Object.DestroyImmediate(tmpModel);

            AssetDatabase.SaveAssets();
            return (prefabB, prefabA, prefabVariant, modelWrapper);
        }

        private static (AnimationClip, AnimationClip, AnimatorController, AnimatorController) BuildAnimationsAndControllers(Material matLit)
        {
            // Extract Humanoid walk clip from HumanoidHero.fbx into standalone .anim with an event
            AnimationClip fbxHumanClip = null;
            foreach (UnityEngine.Object obj in AssetDatabase.LoadAllAssetsAtPath("Assets/Models/HumanoidHero.fbx"))
            {
                if (obj is AnimationClip c && !c.name.StartsWith("__preview__", StringComparison.Ordinal))
                {
                    fbxHumanClip = c;
                    break;
                }
            }

            const string walkAnimPath = "Assets/Animations/HeroWalk.anim";
            var walkClip = new AnimationClip { name = "HeroWalk" };
            if (fbxHumanClip != null)
            {
                EditorUtility.CopySerialized(fbxHumanClip, walkClip);
                walkClip.name = "HeroWalk";
            }
            var walkSettings = AnimationUtility.GetAnimationClipSettings(walkClip);
            walkSettings.loopTime = true;
            AnimationUtility.SetAnimationClipSettings(walkClip, walkSettings);

            AnimationUtility.SetAnimationEvents(walkClip, new[]
            {
                new AnimationEvent
                {
                    time = 0.25f,
                    functionName = "OnFootstep",
                    floatParameter = 1.0f,
                    intParameter = 2,
                    stringParameter = "left_foot",
                },
            });
            AssetDatabase.CreateAsset(walkClip, walkAnimPath);

            // Clip animating a material property (exercises `curves`)
            const string pulseAnimPath = "Assets/Animations/MatPulse.anim";
            var pulseClip = new AnimationClip { name = "MatPulse", frameRate = 30f };
            var curve = new AnimationCurve(new Keyframe(0f, 0.2f), new Keyframe(0.5f, 1.0f));
            pulseClip.SetCurve("HeroBody", typeof(SkinnedMeshRenderer), "material._BaseColor.r", curve);
            AssetDatabase.CreateAsset(pulseClip, pulseAnimPath);

            // HeroController: 2 layers, Float "Speed", Trigger "Jump", 1D BlendTree, conditional exit-time transition, any-state transition
            const string ctrlPath = "Assets/Animations/HeroController.controller";
            if (AssetDatabase.LoadMainAssetAtPath(ctrlPath) != null) AssetDatabase.DeleteAsset(ctrlPath);
            AnimatorController ctrl = AnimatorController.CreateAnimatorControllerAtPath(ctrlPath);
            ctrl.AddParameter("Speed", AnimatorControllerParameterType.Float);
            ctrl.AddParameter("Jump", AnimatorControllerParameterType.Trigger);

            AnimatorStateMachine baseSm = ctrl.layers[0].stateMachine;
            AnimatorState locoState = baseSm.AddState("Locomotion", new Vector3(240, 60, 0));
            var bt = new BlendTree
            {
                name = "LocomotionBlend",
                blendType = BlendTreeType.Simple1D,
                blendParameter = "Speed",
                useAutomaticThresholds = false,
            };
            AssetDatabase.AddObjectToAsset(bt, ctrl);
            bt.AddChild(walkClip, 0f);
            bt.AddChild(walkClip, 1f);
            locoState.motion = bt;
            baseSm.defaultState = locoState;

            AnimatorState actionState = baseSm.AddState("Action", new Vector3(480, 60, 0));
            actionState.motion = pulseClip;

            AnimatorStateTransition t1 = locoState.AddTransition(actionState);
            t1.hasExitTime = true;
            t1.exitTime = 0.8f;
            t1.duration = 0.15f;
            t1.AddCondition(AnimatorConditionMode.Greater, 0.5f, "Speed");

            AnimatorStateTransition anyT = baseSm.AddAnyStateTransition(actionState);
            anyT.hasExitTime = false;
            anyT.duration = 0.1f;
            anyT.AddCondition(AnimatorConditionMode.If, 0f, "Jump");

            // Layer 2 (additive)
            var upperSm = new AnimatorStateMachine { name = "UpperBody" };
            AssetDatabase.AddObjectToAsset(upperSm, ctrl);
            AnimatorState upperIdle = upperSm.AddState("UpperIdle", new Vector3(200, 50, 0));
            upperIdle.motion = pulseClip;
            upperSm.defaultState = upperIdle;
            ctrl.AddLayer(new AnimatorControllerLayer
            {
                name = "UpperBody",
                defaultWeight = 0.5f,
                blendingMode = AnimatorLayerBlendingMode.Additive,
                stateMachine = upperSm,
            });

            // Generic controller for AsymmetricF's embedded SpinF clip
            AnimationClip spinClip = null;
            foreach (UnityEngine.Object obj in AssetDatabase.LoadAllAssetsAtPath("Assets/Models/AsymmetricF.fbx"))
            {
                if (obj is AnimationClip c && !c.name.StartsWith("__preview__", StringComparison.Ordinal))
                {
                    spinClip = c;
                    break;
                }
            }
            const string genCtrlPath = "Assets/Animations/GenericFController.controller";
            if (AssetDatabase.LoadMainAssetAtPath(genCtrlPath) != null) AssetDatabase.DeleteAsset(genCtrlPath);
            AnimatorController genCtrl = AnimatorController.CreateAnimatorControllerAtPath(genCtrlPath);
            AnimatorState spinState = genCtrl.layers[0].stateMachine.AddState("Spin", new Vector3(200, 50, 0));
            spinState.motion = spinClip;
            genCtrl.layers[0].stateMachine.defaultState = spinState;

            AssetDatabase.SaveAssets();
            return (walkClip, pulseClip, ctrl, genCtrl);
        }

        private static VolumeProfile BuildVolumeProfile()
        {
            const string path = "Assets/Data/GlobalVolumeProfile.asset";
            if (AssetDatabase.LoadMainAssetAtPath(path) != null) AssetDatabase.DeleteAsset(path);
            var profile = ScriptableObject.CreateInstance<VolumeProfile>();
            AssetDatabase.CreateAsset(profile, path);

            var bloom = profile.Add<Bloom>(true);
            bloom.threshold.overrideState = true;
            bloom.threshold.value = 0.9f;
            bloom.intensity.overrideState = true;
            bloom.intensity.value = 0.45f;
            AssetDatabase.AddObjectToAsset(bloom, profile);
            EditorUtility.SetDirty(profile);
            AssetDatabase.SaveAssets();
            return profile;
        }

        private static void BuildScene(
            Mesh procMesh1, Mesh procMesh2, Material procMat,
            Material matLit, Material matUnlit, Material matCustom,
            FixtureConfig configA,
            GameObject prefabA, GameObject prefabVariant, GameObject modelWrapper,
            AnimatorController heroCtrl, AnimatorController genericCtrl,
            VolumeProfile volProfile)
        {
            Scene scene = EditorSceneManager.NewScene(NewSceneSetup.EmptyScene, NewSceneMode.Single);
            Mesh builtinCube = Resources.GetBuiltinResource<Mesh>("Cube.fbx");

            // RenderSettings
            RenderSettings.fog = true;
            RenderSettings.fogMode = FogMode.Linear;
            RenderSettings.fogColor = new Color(0.55f, 0.65f, 0.78f, 1f);
            RenderSettings.fogStartDistance = 12f;
            RenderSettings.fogEndDistance = 95f;
            RenderSettings.ambientMode = AmbientMode.Trilight;
            RenderSettings.ambientSkyColor = new Color(0.4f, 0.5f, 0.7f, 1f);
            RenderSettings.ambientEquatorColor = new Color(0.3f, 0.35f, 0.4f, 1f);
            RenderSettings.ambientGroundColor = new Color(0.15f, 0.12f, 0.1f, 1f);

            // --- 1. Transform edge cases ---
            var rot3 = new GameObject("Rot3Axes");
            rot3.transform.localPosition = new Vector3(1f, 2f, 3f);
            rot3.transform.localRotation = Quaternion.Euler(25f, 40f, -15f);

            var gimbal = new GameObject("Gimbal90Y");
            gimbal.transform.localPosition = new Vector3(4f, 0f, 0f);
            gimbal.transform.localRotation = Quaternion.Euler(30f, 90f, 15f);

            var negScale = new GameObject("NegScale");
            negScale.transform.localPosition = new Vector3(-3f, 0f, 2f);
            negScale.transform.localScale = new Vector3(-1f, 1f, 1f);

            var nonUniformParent = new GameObject("NonUniformParent");
            nonUniformParent.transform.localPosition = new Vector3(0f, 1f, -4f);
            nonUniformParent.transform.localRotation = Quaternion.Euler(10f, 35f, 20f);
            nonUniformParent.transform.localScale = new Vector3(2f, 0.5f, 1.5f);
            var nonUniformChild = new GameObject("NonUniformChild");
            nonUniformChild.transform.SetParent(nonUniformParent.transform, false);
            nonUniformChild.transform.localPosition = new Vector3(1.5f, 2f, -0.5f);
            nonUniformChild.transform.localRotation = Quaternion.Euler(15f, -20f, 45f);

            // --- 2. Sibling homonyms, special name, inactive ---
            var sib1 = new GameObject("Sibling");
            sib1.transform.localPosition = new Vector3(0f, 0f, 5f);
            var sib2 = new GameObject("Sibling");
            sib2.transform.localPosition = new Vector3(1f, 0f, 5f);

            var weird = new GameObject("Weird/Name #1 café ");
            weird.transform.localPosition = new Vector3(2f, 0f, 5f);

            // A rig-style name: a colon, dots and a space (nothing here is escaped in `path`).
            var colon = new GameObject("mixamorig:Left.Arm 07.5");
            colon.transform.localPosition = new Vector3(3f, 0f, 5f);
            colon.AddComponent<FixtureMarker>().note = "colon";

            var inactiveObj = new GameObject("InactiveObj");
            inactiveObj.SetActive(false);

            // --- 3. Prefab instances + overrides ---
            var instA = (GameObject)PrefabUtility.InstantiatePrefab(prefabA);
            instA.name = "PrefabA_Renamed";
            instA.transform.localPosition = new Vector3(10f, 0f, 0f);
            Transform instLeaf = instA.transform.Find("PrefabB/Leaf");
            instLeaf.localPosition = new Vector3(0.5f, 2.25f, -0.5f);
            instLeaf.GetComponent<MeshRenderer>().sharedMaterial = matCustom;
            UnityEngine.Object.DestroyImmediate(instLeaf.GetComponent<BoxCollider>());
            var addedChild = new GameObject("AddedChild");
            addedChild.transform.SetParent(instA.transform, false);
            addedChild.transform.localPosition = new Vector3(0f, 3f, 0f);
            instA.AddComponent<SphereCollider>().radius = 0.75f;

            var instVariant = (GameObject)PrefabUtility.InstantiatePrefab(prefabVariant);
            instVariant.transform.localPosition = new Vector3(14f, 0f, 0f);

            var instModelWrapper = (GameObject)PrefabUtility.InstantiatePrefab(modelWrapper);
            instModelWrapper.transform.localPosition = new Vector3(18f, 0f, 0f);

            // Direct AsymmetricF FBX instance with two submeshes/materials + Generic Animator
            GameObject fbxF = AssetDatabase.LoadAssetAtPath<GameObject>("Assets/Models/AsymmetricF.fbx");
            var instF = (GameObject)PrefabUtility.InstantiatePrefab(fbxF);
            instF.name = "AsymmetricF_Anim";
            instF.transform.localPosition = new Vector3(22f, 0f, 0f);
            var fMr = instF.GetComponentInChildren<MeshRenderer>();
            if (fMr != null) fMr.sharedMaterials = new[] { matUnlit, matCustom };
            var fAnim = instF.GetComponent<Animator>();
            if (fAnim == null) fAnim = instF.AddComponent<Animator>();
            fAnim.runtimeAnimatorController = genericCtrl;

            // --- 4. Procedural meshes (hash dedup) + built-in cube ---
            var proc1 = new GameObject("ProceduralMeshObj1");
            proc1.transform.localPosition = new Vector3(-8f, 0f, 0f);
            proc1.AddComponent<MeshFilter>().sharedMesh = procMesh1;
            proc1.AddComponent<MeshRenderer>().sharedMaterial = procMat;

            var proc2 = new GameObject("ProceduralMeshObj2");
            proc2.transform.localPosition = new Vector3(-6f, 0f, 0f);
            proc2.AddComponent<MeshFilter>().sharedMesh = procMesh2;
            proc2.AddComponent<MeshRenderer>().sharedMaterial = matLit;

            var cubeObj = new GameObject("BuiltinCube");
            cubeObj.transform.localPosition = new Vector3(-4f, 0f, 0f);
            cubeObj.AddComponent<MeshFilter>().sharedMesh = builtinCube;
            cubeObj.AddComponent<MeshRenderer>().sharedMaterial = matUnlit;
            GameObjectUtility.SetStaticEditorFlags(cubeObj, StaticEditorFlags.BatchingStatic | StaticEditorFlags.OccluderStatic);

            // --- 5. Humanoid character ---
            GameObject heroFbx = AssetDatabase.LoadAssetAtPath<GameObject>("Assets/Models/HumanoidHero.fbx");
            var instHero = (GameObject)PrefabUtility.InstantiatePrefab(heroFbx);
            instHero.name = "HeroInstance";
            instHero.transform.localPosition = new Vector3(0f, 0f, -8f);
            var heroAnim = instHero.GetComponent<Animator>();
            if (heroAnim == null) heroAnim = instHero.AddComponent<Animator>();
            heroAnim.runtimeAnimatorController = heroCtrl;
            heroAnim.applyRootMotion = true;

            // --- 6. Colliders & bodies ---
            var rotBox = new GameObject("RotatedBox");
            rotBox.layer = 8; // Ground
            rotBox.tag = "FixtureTag";
            rotBox.transform.localPosition = new Vector3(2f, 1f, 0f);
            rotBox.transform.localRotation = Quaternion.Euler(0f, 0f, 30f);
            var rotBoxCol = rotBox.AddComponent<BoxCollider>();
            rotBoxCol.center = new Vector3(0f, 0.1f, 0f);
            rotBoxCol.size = new Vector3(4f, 0.2f, 2f);

            var sphObj = new GameObject("SphereObj");
            sphObj.transform.localPosition = new Vector3(5f, 1f, 0f);
            sphObj.AddComponent<SphereCollider>().radius = 0.6f;

            var capObj = new GameObject("CapsuleXObj");
            capObj.transform.localPosition = new Vector3(7f, 1f, 0f);
            var capCol = capObj.AddComponent<CapsuleCollider>();
            capCol.direction = 0; // X
            capCol.radius = 0.4f;
            capCol.height = 2.0f;

            var convexMc = new GameObject("ConvexMeshColObj");
            convexMc.transform.localPosition = new Vector3(9f, 1f, 2f);
            var cmc = convexMc.AddComponent<MeshCollider>();
            cmc.sharedMesh = builtinCube;
            cmc.convex = true;

            var concaveMc = new GameObject("ConcaveMeshColObj");
            concaveMc.transform.localPosition = new Vector3(11f, 1f, 2f);
            var cnmc = concaveMc.AddComponent<MeshCollider>();
            cnmc.sharedMesh = procMesh1;
            cnmc.convex = false;

            // A physics material on a collider: a native asset with no typed kind (`native`).
            const string bouncyPath = "Assets/Data/Bouncy.physicMaterial";
            if (AssetDatabase.LoadMainAssetAtPath(bouncyPath) != null) AssetDatabase.DeleteAsset(bouncyPath);
            var bouncy = new PhysicsMaterial("Bouncy")
            {
                bounciness = 0.8f,
                dynamicFriction = 0.2f,
                staticFriction = 0.3f,
                bounceCombine = PhysicsMaterialCombine.Maximum,
            };
            AssetDatabase.CreateAsset(bouncy, bouncyPath);
            sphObj.GetComponent<SphereCollider>().sharedMaterial = bouncy;

            // A mesh and a material that live in the scene file itself (no asset).
            var sceneMesh = new Mesh { name = "SceneQuad" };
            sceneMesh.vertices = new[]
            {
                new Vector3(0f, 0f, 0f), new Vector3(0f, 1f, 0f), new Vector3(2f, 1f, 0f), new Vector3(2f, 0f, 0f),
            };
            sceneMesh.normals = new[] { Vector3.back, Vector3.back, Vector3.back, Vector3.back };
            sceneMesh.uv = new[] { new Vector2(0f, 0f), new Vector2(0f, 1f), new Vector2(1f, 1f), new Vector2(1f, 0f) };
            sceneMesh.triangles = new[] { 0, 1, 2, 0, 2, 3 };
            sceneMesh.RecalculateBounds();
            var sceneMat = new Material(Shader.Find("Universal Render Pipeline/Unlit")) { name = "SceneMat" };
            sceneMat.SetColor("_BaseColor", new Color(0.9f, 0.4f, 0.1f, 1f));
            BaseShaderGUI.SetMaterialKeywords(sceneMat);
            var sceneMeshGo = new GameObject("SceneMeshObj");
            sceneMeshGo.transform.localPosition = new Vector3(-12f, 0f, 0f);
            sceneMeshGo.AddComponent<MeshFilter>().sharedMesh = sceneMesh;
            sceneMeshGo.AddComponent<MeshRenderer>().sharedMaterial = sceneMat;

            // A component whose script is gone: the marker's script id is replaced in the saved file.
            var lostGo = new GameObject("MissingScriptObj");
            lostGo.transform.localPosition = new Vector3(-14f, 0f, 0f);
            lostGo.AddComponent<FixtureMarker>().note = "lost";
            lostGo.AddComponent<BoxCollider>();

            var trigBox = new GameObject("TriggerBox");
            trigBox.layer = 10; // Hazard
            trigBox.transform.localPosition = new Vector3(0f, 1f, 3f);
            var tb = trigBox.AddComponent<BoxCollider>();
            tb.isTrigger = true;
            tb.size = new Vector3(2f, 2f, 2f);

            var rbObj = new GameObject("RigidBodyObj");
            rbObj.transform.localPosition = new Vector3(-2f, 2f, 3f);
            var rb = rbObj.AddComponent<Rigidbody>();
            rb.mass = 2.5f;
            rb.linearDamping = 0.2f;
            rb.angularDamping = 0.1f;
            rb.interpolation = RigidbodyInterpolation.Interpolate;
            rb.constraints = RigidbodyConstraints.FreezeRotationX | RigidbodyConstraints.FreezeRotationZ;

            var ccObj = new GameObject("CharCtrlObj");
            ccObj.layer = 9; // Player
            ccObj.transform.localPosition = new Vector3(-4f, 1f, 3f);
            var cc = ccObj.AddComponent<CharacterController>();
            cc.height = 1.8f;
            cc.radius = 0.35f;
            cc.slopeLimit = 45f;
            cc.stepOffset = 0.3f;

            // --- 7. Lights, Camera, LOD, Particle, Trail, Audio, Canvas, Volume ---
            var sunGo = new GameObject("SunLight");
            sunGo.transform.localRotation = Quaternion.Euler(50f, -30f, 0f);
            var sun = sunGo.AddComponent<Light>();
            sun.type = LightType.Directional;
            sun.color = new Color(1f, 0.95f, 0.85f, 1f);
            sun.intensity = 1.2f;
            sun.shadows = LightShadows.Soft;
            RenderSettings.sun = sun;

            var pointGo = new GameObject("PointLight");
            pointGo.transform.localPosition = new Vector3(3f, 3f, 2f);
            var pt = pointGo.AddComponent<Light>();
            pt.type = LightType.Point;
            pt.color = new Color(1f, 0.5f, 0.2f, 1f);
            pt.range = 8f;
            pt.intensity = 2.5f;

            var spotGo = new GameObject("SpotLight");
            spotGo.transform.localPosition = new Vector3(-3f, 4f, 2f);
            spotGo.transform.localRotation = Quaternion.Euler(65f, 0f, 0f);
            var sp = spotGo.AddComponent<Light>();
            sp.type = LightType.Spot;
            sp.color = new Color(0.3f, 0.8f, 1f, 1f);
            sp.range = 12f;
            sp.spotAngle = 45f;
            sp.innerSpotAngle = 25f;

            var camGo = new GameObject("Main Camera");
            camGo.tag = "MainCamera";
            camGo.transform.localPosition = new Vector3(0f, 5f, -12f);
            camGo.transform.localRotation = Quaternion.Euler(15f, 0f, 0f);
            var cam = camGo.AddComponent<Camera>();
            cam.fieldOfView = 60f;
            cam.nearClipPlane = 0.3f;
            cam.farClipPlane = 500f;

            var lodGo = new GameObject("LodObj");
            lodGo.transform.localPosition = new Vector3(-10f, 0f, 4f);
            var lodGroup = lodGo.AddComponent<LODGroup>();
            var lod0Go = new GameObject("LOD0");
            lod0Go.transform.SetParent(lodGo.transform, false);
            lod0Go.AddComponent<MeshFilter>().sharedMesh = builtinCube;
            var lod0R = lod0Go.AddComponent<MeshRenderer>();
            lod0R.sharedMaterial = matUnlit;
            var lod1Go = new GameObject("LOD1");
            lod1Go.transform.SetParent(lodGo.transform, false);
            lod1Go.AddComponent<MeshFilter>().sharedMesh = procMesh1;
            var lod1R = lod1Go.AddComponent<MeshRenderer>();
            lod1R.sharedMaterial = matLit;
            lodGroup.SetLODs(new[]
            {
                new LOD(0.5f, new Renderer[] { lod0R }),
                new LOD(0.15f, new Renderer[] { lod1R }),
            });
            lodGroup.RecalculateBounds();

            var psGo = new GameObject("ParticleObj");
            psGo.transform.localPosition = new Vector3(-10f, 1f, -2f);
            psGo.AddComponent<ParticleSystem>();

            var trailGo = new GameObject("TrailObj");
            trailGo.transform.localPosition = new Vector3(-8f, 1f, -2f);
            var tr = trailGo.AddComponent<TrailRenderer>();
            tr.time = 0.5f;
            tr.sharedMaterial = matUnlit;

            var audioGo = new GameObject("AudioObj");
            audioGo.transform.localPosition = new Vector3(-6f, 1f, -2f);
            var aSrc = audioGo.AddComponent<AudioSource>();
            aSrc.clip = AssetDatabase.LoadAssetAtPath<AudioClip>("Assets/Audio/Beep.ogg");
            aSrc.spatialBlend = 1f;
            aSrc.minDistance = 1f;
            aSrc.maxDistance = 20f;
            aSrc.volume = 0.8f;

            var canvasGo = new GameObject("UICanvas");
            var canvas = canvasGo.AddComponent<Canvas>();
            canvas.renderMode = RenderMode.ScreenSpaceOverlay;
            canvasGo.AddComponent<CanvasScaler>();
            canvasGo.AddComponent<GraphicRaycaster>();

            Sprite[] sheetSprites = LoadSprites("Assets/Textures/SpriteSheet.png");
            var imgGo = new GameObject("HudIcon");
            imgGo.transform.SetParent(canvasGo.transform, false);
            var imgRt = imgGo.AddComponent<RectTransform>();
            imgRt.anchorMin = new Vector2(0f, 1f);
            imgRt.anchorMax = new Vector2(0f, 1f);
            imgRt.anchoredPosition = new Vector2(32f, -32f);
            imgRt.sizeDelta = new Vector2(48f, 48f);
            var img = imgGo.AddComponent<Image>();
            if (sheetSprites.Length > 0) img.sprite = sheetSprites[0];

            var txtGo = new GameObject("HudLabel");
            txtGo.transform.SetParent(canvasGo.transform, false);
            var txtRt = txtGo.AddComponent<RectTransform>();
            txtRt.anchoredPosition = new Vector2(100f, -32f);
            txtRt.sizeDelta = new Vector2(160f, 30f);
            var txt = txtGo.AddComponent<Text>();
            txt.text = "Fixture HUD";

            var volGo = new GameObject("GlobalVolume");
            var vol = volGo.AddComponent<Volume>();
            vol.isGlobal = true;
            vol.sharedProfile = volProfile;

            // --- 8. ScriptHost with FixtureBehaviour (every §6.3 field kind + ref form) ---
            var scriptGo = new GameObject("ScriptHost");
            scriptGo.transform.localPosition = new Vector3(0f, 0f, 0f);
            var beh = scriptGo.AddComponent<FixtureBehaviour>();
            beh.layerMask = (1 << 8) | (1 << 9);

            // Curve with a constant (Infinity) tangent and a weighted key!
            var k0 = new Keyframe(0f, 0f, 0f, float.PositiveInfinity);
            var k1 = new Keyframe(0.5f, 1f, 0f, 0f, 0.25f, 0.75f) { weightedMode = WeightedMode.Both };
            var k2 = new Keyframe(1f, 0.5f, -1f, 0f);
            beh.easeCurve = new AnimationCurve(k0, k1, k2)
            {
                preWrapMode = WrapMode.ClampForever,
                postWrapMode = WrapMode.Loop,
            };

            beh.colorGradient = new Gradient();
            beh.colorGradient.SetKeys(
                new[] { new GradientColorKey(Color.red, 0f), new GradientColorKey(Color.blue, 1f) },
                new[] { new GradientAlphaKey(1f, 0f), new GradientAlphaKey(0.25f, 1f) });

            beh.sections = new[]
            {
                new TrackSection { length = 190f, turnDegrees = 0f },
                new TrackSection { length = 15.707963f, turnDegrees = 90f },
            };
            beh.weights = new List<float> { 0.25f, 0.5f, 1.0f };
            beh.emptyInts = new int[0];
            beh.payload = new BouncePayload { height = 4.5f, tag = "super_spring" };

            beh.onTriggerEvent = new UnityEngine.Events.UnityEvent();
            UnityEventTools.AddPersistentListener(beh.onTriggerEvent, beh.OnFixtureSignal);

            beh.otherObject = rotBox;
            beh.otherTransform = rotBox.transform;
            beh.otherCollider = rotBoxCol;
            beh.prefabInstanceChild = instLeaf.gameObject;
            beh.prefabAsset = prefabA;
            beh.materialAsset = matLit;
            if (sheetSprites.Length > 0) beh.spriteAsset = sheetSprites[0];
            beh.configAsset = configA;

            // Create a temporary object and delete it after assigning? Better: assign a dummy prefab, save scene, then delete the dummy asset so `missingRef` becomes a genuine missing reference!
            var tempMissing = new GameObject("TempMissingAsset");
            GameObject tempPrefab = PrefabUtility.SaveAsPrefabAsset(tempMissing, "Assets/Prefabs/TempMissing.prefab");
            UnityEngine.Object.DestroyImmediate(tempMissing);
            beh.missingRef = tempPrefab;

            const string scenePath = "Assets/Scenes/FixtureScene.unity";
            EditorSceneManager.SaveScene(scene, scenePath);

            // Delete TempMissing.prefab so `beh.missingRef` is a real broken/missing reference!
            AssetDatabase.DeleteAsset("Assets/Prefabs/TempMissing.prefab");

            // Break MissingScriptObj's script: close the scene, point that one component at a script
            // id that does not exist, and import the file again.
            EditorSceneManager.NewScene(NewSceneSetup.EmptyScene, NewSceneMode.Single);
            string markerGuid = AssetDatabase.AssetPathToGUID("Assets/Scripts/FixtureMarker.cs");
            string text = File.ReadAllText(scenePath);
            int note = text.IndexOf("note: lost", StringComparison.Ordinal);
            string scriptRef = "guid: " + markerGuid;
            int at = note >= 0 ? text.LastIndexOf(scriptRef, note, StringComparison.Ordinal) : -1;
            if (at < 0) throw new InvalidOperationException("MissingScriptObj's script reference was not found in the scene file");
            text = text.Substring(0, at) + "guid: 00000000deadbeef00000000deadbeef" + text.Substring(at + scriptRef.Length);
            File.WriteAllText(scenePath, text);
            AssetDatabase.ImportAsset(scenePath, ImportAssetOptions.ForceUpdate);

            EditorBuildSettings.scenes = new[]
            {
                new EditorBuildSettingsScene(scenePath, true),
            };
            AssetDatabase.SaveAssets();
        }

        private static Sprite[] LoadSprites(string path)
        {
            var list = new List<Sprite>();
            foreach (UnityEngine.Object o in AssetDatabase.LoadAllAssetsAtPath(path))
            {
                if (o is Sprite s) list.Add(s);
            }
            list.Sort((a, b) => string.Compare(a.name, b.name, StringComparison.Ordinal));
            return list.ToArray();
        }
    }
}
