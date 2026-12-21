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
    /// Entry point for the Trino Unity exporter (trino-unity-export, version 2).
    /// Batch mode:
    ///   Unity -batchmode -projectPath &lt;proj&gt; -executeMethod Trino.UnityExport.Exporter.Run
    ///         -trinoExportOut &lt;dir&gt; [-trinoExportRoots Assets] [-trinoExportScenes build|all|&lt;list&gt;]
    ///         [-trinoExportOnly &lt;filter&gt;] [-trinoExportClipPairs &lt;clip=rig,...&gt;] -quit
    /// </summary>
    public static class Exporter
    {
        private static readonly string[] ExportDirs =
        {
            "audio", "bin", "clips", "controllers", "data", "materials", "meshes", "models", "prefabs",
            "scenes", "textures",
        };

        [MenuItem("Tools/Trino/Export Project...")]
        public static void RunInteractive()
        {
            string outDir = EditorUtility.OpenFolderPanel("Trino export: an empty folder, or an earlier export", "", "");
            if (string.IsNullOrEmpty(outDir)) return;
            if (!EditorSceneManager.SaveCurrentModifiedScenesIfUserWantsTo()) return;

            SceneSetup[] setup = EditorSceneManager.GetSceneManagerSetup();
            try
            {
                string error = RunWithOptions(new ExportOptions { OutDir = outDir });
                if (error != null)
                {
                    EditorUtility.DisplayDialog("Trino export", error, "OK");
                }
                else
                {
                    EditorUtility.RevealInFinder(Path.Combine(outDir, "manifest.json"));
                }
            }
            catch (Exception e)
            {
                Debug.LogException(e);
                EditorUtility.DisplayDialog("Trino export", "The export failed: " + e.Message, "OK");
            }
            finally
            {
                EditorUtility.ClearProgressBar();
                if (setup != null && setup.Length > 0) EditorSceneManager.RestoreSceneManagerSetup(setup);
            }
        }

        /// <summary>
        /// The batch entry point (`-executeMethod Trino.UnityExport.Exporter.Run`). Exit codes: 0 the
        /// export is valid, 1 it failed or has an `error` diagnostic, 2 the command line is wrong.
        /// </summary>
        public static void Run()
        {
            ExportOptions opts = ParseCommandLineArgs(Environment.GetCommandLineArgs());
            string usage = null;
            if (string.IsNullOrEmpty(opts.OutDir))
            {
                usage = "missing -trinoExportOut <dir>";
            }
            else if (!Path.IsPathRooted(opts.OutDir))
            {
                // Unity changes the working directory to the project's, so a relative path would
                // land inside the project.
                usage = $"-trinoExportOut must be an absolute path (got '{opts.OutDir}')";
            }
            if (usage != null)
            {
                Debug.LogError("[TrinoExport] " + usage);
                if (Application.isBatchMode) EditorApplication.Exit(2);
                return;
            }

            string error;
            try
            {
                error = RunWithOptions(opts);
            }
            catch (Exception e)
            {
                Debug.LogException(e);
                error = "the export failed: " + e.Message;
            }
            if (error != null)
            {
                Debug.LogError("[TrinoExport] " + error);
                if (Application.isBatchMode) EditorApplication.Exit(1);
            }
        }

        /// <summary>Runs an export; returns null when it is valid, else what went wrong.</summary>
        internal static string RunWithOptions(ExportOptions opts)
        {
            var watch = System.Diagnostics.Stopwatch.StartNew();
            opts.OutDir = Path.GetFullPath(opts.OutDir);
            Debug.Log($"[TrinoExport] Exporting to {opts.OutDir}");

            // What the command line names is checked before the folder is touched: a wrong scene
            // path or clip pair leaves an earlier export as it was.
            for (int i = 0; i < opts.Roots.Count; i++)
            {
                if (!AssetDatabase.IsValidFolder(opts.Roots[i]))
                {
                    return $"-trinoExportRoots: '{opts.Roots[i]}' is not a folder of this project";
                }
            }
            var sceneNotes = new List<DiagnosticEntry>();
            List<SceneToExport> scenes = DiscoverScenes(opts, sceneNotes, out string sceneError);
            if (sceneError != null) return sceneError;
            string pairError = CheckClipPairs(opts);
            if (pairError != null) return pairError;

            string refused = PrepareOutDir(opts.OutDir);
            if (refused != null) return refused;

            var ctx = new ExportContext(opts);
            ctx.Diagnostics.AddRange(sceneNotes);

            // 1. Scenes: each is opened alone, written, and its scene-only rigs sampled while open.
            Debug.Log($"[TrinoExport] {scenes.Count} scene(s)");
            for (int i = 0; i < scenes.Count; i++)
            {
                ExportScene(scenes[i], i, scenes.Count, ctx);
            }
            if (scenes.Count > 0)
            {
                // Leave no exported scene open: its objects are done with.
                EditorSceneManager.NewScene(NewSceneSetup.EmptyScene, NewSceneMode.Single);
                EditorUtility.UnloadUnusedAssetsImmediate();
            }

            // 2. Every prefab, model and ScriptableObject under the roots.
            EnqueueRootAssets(ctx);

            // 3. Extra (clip, rig) pairs from the command line.
            EnqueueExtraClipPairs(ctx);

            // 4. Project settings (the render pipeline assets come in through their references).
            ProjectExporter.ExportProjectSettings(ctx);

            // 5. The closure of what those reference, in waves sorted by path.
            int exported = 0;
            while (true)
            {
                List<KeyValuePair<string, string>> wave = ctx.DequeuePendingWave();
                if (wave == null || wave.Count == 0) break;
                for (int i = 0; i < wave.Count; i++)
                {
                    // A document of this wave that an earlier one of it referenced was queued again
                    // while it waited: written once is enough (its warnings would be listed twice). Unity's
                    // built-in containers are the exception, written again as more of them is used.
                    if (ctx.ExportedAssetsByGuid.ContainsKey(wave[i].Key)
                        && !ExportContext.IsBuiltinContainerPath(wave[i].Value))
                    {
                        continue;
                    }
                    ExportAssetDocument(wave[i].Key, wave[i].Value, ctx);
                    exported++;
                    if (exported % 100 == 0)
                    {
                        Debug.Log($"[TrinoExport] {exported} asset document(s), {ctx.Bins.Count} binaries "
                            + $"({watch.Elapsed.TotalSeconds.ToString("F0", CultureInfo.InvariantCulture)} s)");
                    }
                }
            }

            // 6. Sample the remaining (clip, rig) pairs and write the documents that hold clips.
            AnimationExporter.SampleAllClipsAndFlush(ctx);

            // 7. The manifest, last: a folder with one is a whole export.
            WriteManifest(ctx);

            int errors = 0, warnings = 0;
            for (int i = 0; i < ctx.Diagnostics.Count; i++)
            {
                if (ctx.Diagnostics[i].Severity == "error") errors++;
                else if (ctx.Diagnostics[i].Severity == "warning") warnings++;
            }
            Debug.Log($"[TrinoExport] Done in {watch.Elapsed.TotalSeconds.ToString("F1", CultureInfo.InvariantCulture)} s: "
                + $"{ctx.Scenes.Count} scene(s), {ctx.ExportedAssetsByGuid.Count} asset document(s), "
                + $"{ctx.Bins.Count} binaries, {ctx.ExternalRefs.Count} external, "
                + $"{errors} error(s), {warnings} warning(s)");

            ReportChangedMaterials(ctx);

            return errors > 0
                ? $"the export has {errors} error diagnostic(s): see manifest.json"
                : null;
        }

        /// <summary>
        /// Empties an earlier export and nothing else: the folder must be empty or hold a
        /// `manifest.json` of this format, and only the format's own files and folders are removed.
        /// </summary>
        private static string PrepareOutDir(string dir)
        {
            if (File.Exists(dir)) return $"'{dir}' is a file";
            if (Directory.Exists(dir) && Directory.GetFileSystemEntries(dir).Length > 0)
            {
                string manifest = Path.Combine(dir, "manifest.json");
                if (!File.Exists(manifest) || !File.ReadAllText(manifest).Contains("\"trino-unity-export\""))
                {
                    return $"'{dir}' is not empty and is not an earlier export (no manifest.json of this format): "
                        + "nothing was deleted. Give an empty folder";
                }
                File.Delete(manifest);
                string project = Path.Combine(dir, "project.json");
                if (File.Exists(project)) File.Delete(project);
                for (int i = 0; i < ExportDirs.Length; i++)
                {
                    string sub = Path.Combine(dir, ExportDirs[i]);
                    if (Directory.Exists(sub)) Directory.Delete(sub, true);
                }
            }
            Directory.CreateDirectory(dir);
            return null;
        }

        private static ExportOptions ParseCommandLineArgs(string[] args)
        {
            var opts = new ExportOptions();
            for (int i = 0; i < args.Length; i++)
            {
                string a = args[i];
                if (a == "-trinoExportOut" && i + 1 < args.Length)
                {
                    opts.OutDir = args[++i];
                }
                else if (a == "-trinoExportRoots" && i + 1 < args.Length)
                {
                    opts.Roots.Clear();
                    foreach (string r in args[++i].Split(','))
                    {
                        string trimmed = r.Trim().Replace('\\', '/').TrimEnd('/');
                        if (!string.IsNullOrEmpty(trimmed)) opts.Roots.Add(trimmed);
                    }
                    if (opts.Roots.Count == 0) opts.Roots.Add("Assets");
                }
                else if (a == "-trinoExportScenes" && i + 1 < args.Length)
                {
                    opts.ScenesMode = args[++i].Trim();
                }
                else if (a == "-trinoExportOnly" && i + 1 < args.Length)
                {
                    opts.OnlyFilter = args[++i].Trim();
                }
                else if (a == "-trinoExportClipPairs" && i + 1 < args.Length)
                {
                    foreach (string pair in args[++i].Split(','))
                    {
                        if (pair.Trim().Length == 0) continue;
                        // A pair without `=` is kept with an empty rig: CheckClipPairs names it.
                        int eq = pair.IndexOf('=');
                        opts.ExtraClipPairs.Add(eq < 0
                            ? (pair.Trim(), "")
                            : (pair.Substring(0, eq).Trim(), pair.Substring(eq + 1).Trim()));
                    }
                }
            }
            return opts;
        }

        private struct SceneToExport
        {
            public string Path;
            public int BuildIndex;
        }

        /// <summary>
        /// The scenes to export: the ones in the build first, in build order, then the others by path.
        /// `build_index` is the scene's index among the enabled build scenes that exist, -1 outside the build.
        /// A scene the Build Settings list as enabled but whose file is gone is skipped with a `missing_scene`
        /// warning when the build's scenes are asked for (`build`); a scene named by hand must exist.
        /// </summary>
        private static List<SceneToExport> DiscoverScenes(ExportOptions opts, List<DiagnosticEntry> notes, out string error)
        {
            error = null;
            var paths = new List<string>();
            if (string.Equals(opts.ScenesMode, "build", StringComparison.OrdinalIgnoreCase))
            {
                EditorBuildSettingsScene[] scenes = EditorBuildSettings.scenes;
                for (int i = 0; i < scenes.Length; i++)
                {
                    if (!scenes[i].enabled || string.IsNullOrEmpty(scenes[i].path)) continue;
                    string path = scenes[i].path.Replace('\\', '/');
                    if (string.IsNullOrEmpty(AssetDatabase.AssetPathToGUID(path)) || !File.Exists(path))
                    {
                        notes.Add(new DiagnosticEntry
                        {
                            Severity = "warning",
                            Code = "missing_scene",
                            Where = path,
                            Message = "The Build Settings list this scene as enabled, but its file is not in the project: "
                                + "it is not exported.",
                        });
                        continue;
                    }
                    paths.Add(path);
                }
            }
            else if (string.Equals(opts.ScenesMode, "all", StringComparison.OrdinalIgnoreCase))
            {
                string[] guids = AssetDatabase.FindAssets("t:Scene", opts.Roots.ToArray());
                for (int i = 0; i < guids.Length; i++)
                {
                    string p = AssetDatabase.GUIDToAssetPath(guids[i]).Replace('\\', '/');
                    if (ExportContext.IsScenePath(p)) paths.Add(p);
                }
            }
            else
            {
                foreach (string raw in opts.ScenesMode.Split(','))
                {
                    string p = raw.Trim().Replace('\\', '/');
                    if (!string.IsNullOrEmpty(p)) paths.Add(p);
                }
            }

            var list = new List<SceneToExport>();
            var seen = new HashSet<string>(StringComparer.Ordinal);
            for (int i = 0; i < paths.Count; i++)
            {
                string p = paths[i];
                if (!seen.Add(p) || !MatchesOnlyFilter(p, opts.OnlyFilter)) continue;
                if (string.IsNullOrEmpty(AssetDatabase.AssetPathToGUID(p)) || !File.Exists(p))
                {
                    error = $"no scene at '{p}' (-trinoExportScenes takes build, all, or project-relative paths split by commas)";
                    return null;
                }
                list.Add(new SceneToExport { Path = p, BuildIndex = BuildIndexOf(p) });
            }
            list.Sort((x, y) =>
            {
                bool xb = x.BuildIndex >= 0, yb = y.BuildIndex >= 0;
                if (xb != yb) return xb ? -1 : 1;
                if (xb && x.BuildIndex != y.BuildIndex) return x.BuildIndex.CompareTo(y.BuildIndex);
                return string.Compare(x.Path, y.Path, StringComparison.Ordinal);
            });
            return list;
        }

        /// <summary>
        /// The scene's index among the Build Settings' enabled scenes whose file exists (the index a
        /// player build gives it), -1 when it is not one of them.
        /// </summary>
        private static int BuildIndexOf(string scenePath)
        {
            int index = 0;
            foreach (EditorBuildSettingsScene scene in EditorBuildSettings.scenes)
            {
                if (!scene.enabled || string.IsNullOrEmpty(scene.path)) continue;
                string path = scene.path.Replace('\\', '/');
                if (string.IsNullOrEmpty(AssetDatabase.AssetPathToGUID(path)) || !File.Exists(path)) continue;
                if (string.Equals(path, scenePath, StringComparison.Ordinal)) return index;
                index++;
            }
            return -1;
        }

        private static bool MatchesOnlyFilter(string assetPath, string filter)
        {
            if (string.IsNullOrEmpty(filter)) return true;
            return assetPath.IndexOf(filter, StringComparison.OrdinalIgnoreCase) >= 0;
        }

        private static void EnqueueRootAssets(ExportContext ctx)
        {
            string[] roots = ctx.Options.Roots.ToArray();
            var candidatePaths = new SortedSet<string>(StringComparer.Ordinal);

            // Spec §2: every prefab, model and ScriptableObject under the configured roots.
            string[] prefabGuids = AssetDatabase.FindAssets("t:Prefab", roots);
            for (int i = 0; i < prefabGuids.Length; i++)
            {
                string p = AssetDatabase.GUIDToAssetPath(prefabGuids[i]).Replace('\\', '/');
                if (MatchesOnlyFilter(p, ctx.Options.OnlyFilter)) candidatePaths.Add(p);
            }

            string[] modelGuids = AssetDatabase.FindAssets("t:Model", roots);
            for (int i = 0; i < modelGuids.Length; i++)
            {
                string p = AssetDatabase.GUIDToAssetPath(modelGuids[i]).Replace('\\', '/');
                if (MatchesOnlyFilter(p, ctx.Options.OnlyFilter)) candidatePaths.Add(p);
            }

            string[] soGuids = AssetDatabase.FindAssets("t:ScriptableObject", roots);
            for (int i = 0; i < soGuids.Length; i++)
            {
                string p = AssetDatabase.GUIDToAssetPath(soGuids[i]).Replace('\\', '/');
                if (p.EndsWith(".asset", StringComparison.OrdinalIgnoreCase)
                    && MatchesOnlyFilter(p, ctx.Options.OnlyFilter))
                {
                    candidatePaths.Add(p);
                }
            }

            foreach (string p in candidatePaths)
            {
                UnityEngine.Object main = AssetDatabase.LoadMainAssetAtPath(p);
                if (main != null && ctx.ShouldExportAsset(p, main))
                {
                    ctx.EnqueueAssetPath(p, main);
                }
            }
        }

        /// <summary>
        /// Every `-trinoExportClipPairs` pair names an AnimationClip and a prefab or model, each by
        /// project path or GUID; returns what is wrong with the first one that does not.
        /// </summary>
        private static string CheckClipPairs(ExportOptions opts)
        {
            foreach (var (clipSpec, rigSpec) in opts.ExtraClipPairs)
            {
                string pair = $"-trinoExportClipPairs '{clipSpec}={rigSpec}'";
                if (clipSpec.Length == 0 || rigSpec.Length == 0)
                {
                    return pair + ": a pair is <clip>=<rig>, each a project path or a GUID";
                }
                string clipPath = ResolvePathOrGuid(clipSpec);
                if (clipPath == null || AssetDatabase.LoadAssetAtPath<AnimationClip>(clipPath) == null)
                {
                    return pair + $": '{clipSpec}' is not an animation clip of this project";
                }
                string rigPath = ResolvePathOrGuid(rigSpec);
                if (rigPath == null || AssetDatabase.LoadAssetAtPath<GameObject>(rigPath) == null)
                {
                    return pair + $": '{rigSpec}' is not a prefab or a model of this project";
                }
            }
            return null;
        }

        private static void EnqueueExtraClipPairs(ExportContext ctx)
        {
            for (int i = 0; i < ctx.Options.ExtraClipPairs.Count; i++)
            {
                var (clipSpec, rigSpec) = ctx.Options.ExtraClipPairs[i];
                string clipPath = ResolvePathOrGuid(clipSpec);
                string rigPath = ResolvePathOrGuid(rigSpec);
                if (string.IsNullOrEmpty(clipPath) || string.IsNullOrEmpty(rigPath)) continue;

                AnimationClip clip = AssetDatabase.LoadAssetAtPath<AnimationClip>(clipPath);
                GameObject rig = AssetDatabase.LoadAssetAtPath<GameObject>(rigPath);
                if (clip == null || rig == null) continue;

                if (ExportContext.TryGetAssetId(clip, out string cGuid, out string cFid)
                    && ExportContext.TryGetAssetId(rig, out string rGuid, out string rFid))
                {
                    ctx.EnqueueAssetPath(clipPath, clip);
                    ctx.EnqueueAssetPath(rigPath, rig);
                    ctx.ClipRigPairs.Add(new ClipRigPair(clip, cGuid, cFid, rig, rGuid, rigPath, false, rFid));
                }
            }
        }

        private static string ResolvePathOrGuid(string spec)
        {
            if (string.IsNullOrEmpty(spec)) return null;
            if (File.Exists(ExportContext.PhysicalPath(spec))) return spec.Replace('\\', '/');
            string byGuid = AssetDatabase.GUIDToAssetPath(spec);
            return string.IsNullOrEmpty(byGuid) ? null : byGuid.Replace('\\', '/');
        }

        private static void ExportScene(SceneToExport entry, int index, int count, ExportContext ctx)
        {
            string scenePath = entry.Path;
            string guid = AssetDatabase.AssetPathToGUID(scenePath).ToLowerInvariant();
            string slug = ExportContext.MakeSlug(scenePath);
            string relFile = $"scenes/{slug}.{guid}.json";

            Scene scene = EditorSceneManager.OpenScene(scenePath, OpenSceneMode.Single);
            var scope = new DocumentScope(scenePath, guid, true);
            // Known before any document refers to this scene's objects (a scene-only rig, §8.2).
            ctx.ExportedSceneGuids.Add(guid);

            var roots = new List<GameObject>(scene.GetRootGameObjects());
            JsonArr objectsArr = HierarchyExporter.ExportHierarchy(roots, ctx, scope, false);
            JsonObj renderSettings = HierarchyExporter.ExportRenderSettings(ctx, scope);

            string importerName = ImporterName(scenePath, AssetImporter.GetAtPath(scenePath), "DefaultImporter");

            var doc = new JsonObj()
                .Set("guid", guid)
                .Set("importer", importerName)
                .Set("kind", "scenes")
                .Set("lighting", JsonNull.Instance)
                .Set("objects", objectsArr)
                .Set("path", scenePath)
                .Set("render_settings", renderSettings);

            // Meshes and materials stored in the scene file itself (§7.1 `origin: "scene"`), found
            // as the references to them were written. A material may bring in more.
            var meshes = new List<KeyValuePair<long, JsonObj>>();
            var materials = new List<KeyValuePair<long, JsonObj>>();
            for (int i = 0; i < scope.Embedded.Count; i++)
            {
                UnityEngine.Object obj = scope.Embedded[i];
                string fid = scope.LocalSubAssetIds[obj];
                long order = long.Parse(fid, CultureInfo.InvariantCulture);
                if (obj is Mesh mesh)
                {
                    meshes.Add(new KeyValuePair<long, JsonObj>(order,
                        MeshExporter.ExportMesh(mesh, fid, "scene", ctx, $"{scenePath}#{fid}")));
                }
                else if (obj is Material mat)
                {
                    materials.Add(new KeyValuePair<long, JsonObj>(order,
                        MaterialTextureAudioExporter.ExportMaterial(mat, fid, ctx, $"{scenePath}#{fid}")));
                }
            }
            if (meshes.Count > 0) doc.Set("meshes", SortedSection(meshes));
            if (materials.Count > 0) doc.Set("materials", SortedSection(materials));

            doc.WriteToFile(Path.Combine(ctx.Options.OutDir, relFile));

            ctx.Scenes.Add(new SceneManifestEntry
            {
                Guid = guid,
                Path = scenePath,
                File = relFile,
                BuildIndex = entry.BuildIndex,
                Name = scene.name,
            });

            // The clips of rigs that exist only in this scene, while it is open.
            AnimationExporter.SampleSceneRigs(ctx, scope);

            Debug.Log($"[TrinoExport] Scene {index + 1}/{count} {scenePath}: {objectsArr.Items.Count} object(s)");
        }

        private static JsonArr SortedSection(List<KeyValuePair<long, JsonObj>> entries)
        {
            entries.Sort((x, y) => x.Key.CompareTo(y.Key));
            var arr = new JsonArr();
            for (int i = 0; i < entries.Count; i++) arr.Add(entries[i].Value);
            return arr;
        }

        private static void ExportAssetDocument(string guid, string assetPath, ExportContext ctx)
        {
            bool isBuiltin = ExportContext.IsBuiltinContainerPath(assetPath);
            UnityEngine.Object mainAsset = isBuiltin ? null : AssetDatabase.LoadMainAssetAtPath(assetPath);
            UnityEngine.Object[] allAssets;

            if (isBuiltin)
            {
                if (!ctx.BuiltinReferencedObjects.TryGetValue(guid, out var refSet) || refSet.Count == 0)
                {
                    return;
                }
                allAssets = new UnityEngine.Object[refSet.Count];
                refSet.CopyTo(allAssets);
            }
            else
            {
                allAssets = AssetDatabase.LoadAllAssetsAtPath(assetPath);
                if (allAssets == null || allAssets.Length == 0)
                {
                    if (mainAsset != null) allAssets = new[] { mainAsset };
                    else
                    {
                        ctx.AddDiagnostic("warning", "unreadable_asset", assetPath,
                            "The AssetDatabase loads no object from this file: it is not in the export");
                        return;
                    }
                }
            }

            string kind = ExportContext.ClassifyAsset(assetPath, mainAsset, allAssets);
            string slug = ExportContext.MakeSlug(assetPath);
            string relFile = $"{kind}/{slug}.{guid}.json";

            AssetImporter importer = isBuiltin ? null : AssetImporter.GetAtPath(assetPath);
            string importerName = isBuiltin
                ? "builtin"
                : ImporterName(assetPath, importer, "NativeFormatImporter");

            var scope = new DocumentScope(assetPath, guid, false);

            // Categorize sub-assets sorted by signed 64-bit file_id.
            var meshes = new List<(long fid, Mesh obj)>();
            var materials = new List<(long fid, Material obj)>();
            var textures = new List<(long fid, Texture obj)>();
            var sprites = new List<(long fid, Sprite obj)>();
            var clips = new List<(long fid, AnimationClip obj)>();
            var avatars = new List<(long fid, Avatar obj)>();
            var controllers = new List<(long fid, AnimatorController obj)>();
            var audios = new List<(long fid, AudioClip obj)>();
            var scriptables = new List<(long fid, ScriptableObject obj)>();
            var natives = new List<(long fid, UnityEngine.Object obj)>();

            var seenSubIds = new HashSet<string>(StringComparer.Ordinal);
            for (int i = 0; i < allAssets.Length; i++)
            {
                UnityEngine.Object sub = allAssets[i];
                if (sub == null || sub is GameObject || sub is Component) continue;
                if (!AssetDatabase.TryGetGUIDAndLocalFileIdentifier(sub, out string subGuid, out long fid) || fid == 0)
                    continue;
                if (!string.Equals(subGuid, guid, StringComparison.OrdinalIgnoreCase))
                    continue;

                string dedupKey = sub.GetType().FullName + ":" + fid.ToString(CultureInfo.InvariantCulture);
                if (!seenSubIds.Add(dedupKey)) continue;

                // Skip internal Unity preview clips (like __preview__Take 001).
                if (sub is AnimationClip ac && ac.name.StartsWith("__preview__", StringComparison.Ordinal))
                    continue;

                if (sub is Mesh m) meshes.Add((fid, m));
                else if (sub is Material mat) materials.Add((fid, mat));
                else if (sub is Texture tex) textures.Add((fid, tex));
                else if (sub is Sprite sp) sprites.Add((fid, sp));
                else if (sub is AnimationClip clip) clips.Add((fid, clip));
                else if (sub is Avatar av) avatars.Add((fid, av));
                else if (sub is AnimatorController ctrl) controllers.Add((fid, ctrl));
                else if (sub is AudioClip audio) audios.Add((fid, audio));
                else if (kind == "controllers") continue; // states, transitions and trees are in `controllers`
                else if (sub is ScriptableObject so) scriptables.Add((fid, so));
                // An object with no class of its own is one of Unity's records (a prefab file's
                // PrefabInstance): the `instance` annotations already say what it holds.
                else if (sub.GetType() == typeof(UnityEngine.Object)) continue;
                else if (!(sub is MonoScript) && !(sub is Shader)) natives.Add((fid, sub));
            }

            meshes.Sort((a, b) => a.fid.CompareTo(b.fid));
            materials.Sort((a, b) => a.fid.CompareTo(b.fid));
            textures.Sort((a, b) => a.fid.CompareTo(b.fid));
            sprites.Sort((a, b) => a.fid.CompareTo(b.fid));
            clips.Sort((a, b) => a.fid.CompareTo(b.fid));
            avatars.Sort((a, b) => a.fid.CompareTo(b.fid));
            controllers.Sort((a, b) => a.fid.CompareTo(b.fid));
            audios.Sort((a, b) => a.fid.CompareTo(b.fid));
            scriptables.Sort((a, b) => a.fid.CompareTo(b.fid));
            natives.Sort((a, b) => a.fid.CompareTo(b.fid));

            // The main object. Unity's built-in containers have none: "0".
            string mainFid = "0";
            string mainType = "UnityEngine.Object";
            if (mainAsset != null && AssetDatabase.TryGetGUIDAndLocalFileIdentifier(mainAsset, out _, out long mf) && mf != 0)
            {
                mainFid = mf.ToString(CultureInfo.InvariantCulture);
                mainType = ExportContext.GetTypeName(mainAsset);
            }

            // Record in manifest before serializing sub-assets to prevent cycles.
            ctx.ExportedAssetsByGuid[guid] = new AssetManifestEntry
            {
                Guid = guid,
                Path = assetPath,
                File = relFile,
                Kind = kind,
                Main = mainFid,
                MainType = mainType,
            };

            var doc = new JsonObj()
                .Set("guid", guid)
                .Set("importer", importerName)
                .Set("kind", kind)
                .Set("main", mainFid)
                .Set("path", assetPath);

            // Hierarchy for prefabs and models
            if ((kind == "prefabs" || kind == "models") && mainAsset is GameObject rootGo)
            {
                JsonArr objectsArr = HierarchyExporter.ExportHierarchy(
                    new List<GameObject> { rootGo },
                    ctx,
                    scope,
                    isModelAsset: kind == "models");
                doc.Set("objects", objectsArr);
            }

            // Meshes
            if (meshes.Count > 0)
            {
                string meshOrigin = isBuiltin ? "builtin" : (importer is ModelImporter ? "model" : "asset");
                var meshesArr = new JsonArr();
                for (int i = 0; i < meshes.Count; i++)
                {
                    string fidStr = meshes[i].fid.ToString(CultureInfo.InvariantCulture);
                    meshesArr.Add(MeshExporter.ExportMesh(meshes[i].obj, fidStr, meshOrigin, ctx, $"{assetPath}#{fidStr}"));
                }
                doc.Set("meshes", meshesArr);
            }

            // Materials
            if (materials.Count > 0)
            {
                var matsArr = new JsonArr();
                for (int i = 0; i < materials.Count; i++)
                {
                    string fidStr = materials[i].fid.ToString(CultureInfo.InvariantCulture);
                    matsArr.Add(MaterialTextureAudioExporter.ExportMaterial(materials[i].obj, fidStr, ctx, $"{assetPath}#{fidStr}"));
                }
                doc.Set("materials", matsArr);
            }

            // Textures
            if (textures.Count > 0)
            {
                var texImporter = importer as TextureImporter;
                var texArr = new JsonArr();
                for (int i = 0; i < textures.Count; i++)
                {
                    string fidStr = textures[i].fid.ToString(CultureInfo.InvariantCulture);
                    texArr.Add(MaterialTextureAudioExporter.ExportTexture(
                        textures[i].obj, fidStr, assetPath, slug, guid, texImporter, ctx, $"{assetPath}#{fidStr}"));
                }
                doc.Set("textures", texArr);
            }

            // Sprites
            if (sprites.Count > 0)
            {
                var spArr = new JsonArr();
                for (int i = 0; i < sprites.Count; i++)
                {
                    string fidStr = sprites[i].fid.ToString(CultureInfo.InvariantCulture);
                    spArr.Add(MaterialTextureAudioExporter.ExportSprite(sprites[i].obj, fidStr, importer as TextureImporter, ctx, $"{assetPath}#{fidStr}"));
                }
                doc.Set("sprites", spArr);
            }

            // Avatars
            if (avatars.Count > 0)
            {
                var mi = importer as ModelImporter;
                var avArr = new JsonArr();
                for (int i = 0; i < avatars.Count; i++)
                {
                    string fidStr = avatars[i].fid.ToString(CultureInfo.InvariantCulture);
                    avArr.Add(AnimationExporter.ExportAvatar(avatars[i].obj, fidStr, mi));
                }
                doc.Set("avatars", avArr);
            }

            // Clips (deferred write until sampling finishes)
            DeferredClipDocument deferred = null;
            if (clips.Count > 0)
            {
                var clipsArr = new JsonArr();
                deferred = new DeferredClipDocument
                {
                    RelativeFile = relFile,
                    Guid = guid,
                    Path = assetPath,
                    Document = doc,
                };
                for (int i = 0; i < clips.Count; i++)
                {
                    string fidStr = clips[i].fid.ToString(CultureInfo.InvariantCulture);
                    JsonObj clipEntry = AnimationExporter.ExportClip(clips[i].obj, fidStr, ctx, $"{assetPath}#{fidStr}");
                    clipsArr.Add(clipEntry);
                    deferred.Clips[fidStr] = (clips[i].obj, clipEntry);
                }
                doc.Set("clips", clipsArr);
                ctx.DeferredClipDocs[guid] = deferred;
            }

            // Controllers
            if (controllers.Count > 0)
            {
                var ctrlArr = new JsonArr();
                for (int i = 0; i < controllers.Count; i++)
                {
                    string fidStr = controllers[i].fid.ToString(CultureInfo.InvariantCulture);
                    ctrlArr.Add(AnimationExporter.ExportAnimatorController(controllers[i].obj, fidStr, ctx, scope, $"{assetPath}#{fidStr}"));
                }
                doc.Set("controllers", ctrlArr);
            }

            // Audio
            if (audios.Count > 0)
            {
                var audioArr = new JsonArr();
                for (int i = 0; i < audios.Count; i++)
                {
                    string fidStr = audios[i].fid.ToString(CultureInfo.InvariantCulture);
                    audioArr.Add(MaterialTextureAudioExporter.ExportAudioClip(
                        audios[i].obj, fidStr, assetPath, slug, guid, importer as AudioImporter, ctx, $"{assetPath}#{fidStr}"));
                }
                doc.Set("audio", audioArr);
            }

            // ScriptableObjects
            if (scriptables.Count > 0)
            {
                var soArr = new JsonArr();
                for (int i = 0; i < scriptables.Count; i++)
                {
                    string fidStr = scriptables[i].fid.ToString(CultureInfo.InvariantCulture);
                    soArr.Add(MaterialTextureAudioExporter.ExportScriptableObject(
                        scriptables[i].obj, fidStr, ctx, scope, $"{assetPath}#{fidStr}"));
                }
                doc.Set("scriptable_objects", soArr);
            }

            // Any other native object (a physics material, an avatar mask, an override controller)
            if (natives.Count > 0)
            {
                var nativeArr = new JsonArr();
                for (int i = 0; i < natives.Count; i++)
                {
                    string fidStr = natives[i].fid.ToString(CultureInfo.InvariantCulture);
                    nativeArr.Add(MaterialTextureAudioExporter.ExportNativeObject(
                        natives[i].obj, fidStr, ctx, scope, $"{assetPath}#{fidStr}"));
                }
                doc.Set("native", nativeArr);
            }

            // Import settings
            if (importer is ModelImporter modelImp)
            {
                doc.Set("model_import", MeshExporter.ExportModelImportSettings(modelImp, ctx, assetPath));
            }
            else if (importer is TextureImporter texImp)
            {
                doc.Set("texture_import", MaterialTextureAudioExporter.ExportTextureImportSettings(texImp));
            }
            else if (importer is AudioImporter audioImp)
            {
                doc.Set("audio_import", MaterialTextureAudioExporter.ExportAudioImportSettings(audioImp));
            }

            if (deferred == null)
            {
                doc.WriteToFile(Path.Combine(ctx.Options.OutDir, relFile));
            }
        }

        /// <summary>
        /// The importer's class name. Unity gives native assets and scenes the base
        /// <c>AssetImporter</c> type through the API; the name it stores is the first
        /// top-level key of the asset's <c>.meta</c> file after <c>guid</c>.
        /// </summary>
        private static string ImporterName(string assetPath, AssetImporter importer, string fallback)
        {
            if (importer != null && importer.GetType() != typeof(AssetImporter))
                return importer.GetType().Name;
            try
            {
                string meta = assetPath + ".meta";
                if (File.Exists(meta))
                {
                    foreach (string line in File.ReadLines(meta))
                    {
                        if (line.Length == 0 || line[0] == ' ' || line[0] == '\t' || line[0] == '#' || line[0] == '%')
                            continue;
                        int colon = line.IndexOf(':');
                        if (colon <= 0) continue;
                        string key = line.Substring(0, colon);
                        if (key == "fileFormatVersion" || key == "guid" || key == "folderAsset"
                            || key == "timeCreated" || key == "licenseType")
                            continue;
                        return key;
                    }
                }
            }
            catch (IOException) { }
            return fallback;
        }

        /// <summary>
        /// Says which exported materials Unity itself changed while loading them. A render pipeline
        /// validates a material the first time the Editor loads it (URP sets keywords, the
        /// RenderType tag and disabled passes) and the Editor saves it when it quits, so the next
        /// export of the same project can differ from this one. The export never saves anything.
        /// </summary>
        private static void ReportChangedMaterials(ExportContext ctx)
        {
            var paths = new SortedSet<string>(StringComparer.Ordinal);
            for (int i = 0; i < ctx.SeenMaterials.Count; i++)
            {
                Material m = ctx.SeenMaterials[i];
                // An imported material (inside an FBX) is validated on every load and never saved.
                if (m == null || !EditorUtility.IsPersistent(m) || !AssetDatabase.IsNativeAsset(m)
                    || !EditorUtility.IsDirty(m)) continue;
                string path = AssetDatabase.GetAssetPath(m);
                if (!string.IsNullOrEmpty(path) && path.StartsWith("Assets/", StringComparison.Ordinal))
                    paths.Add(path);
            }
            if (paths.Count == 0) return;
            Debug.LogWarning("[TrinoExport] Unity changed " + paths.Count + " material asset(s) while loading them "
                + "(the render pipeline's own validation) and saves them when it quits: "
                + string.Join(", ", paths) + ". Export once more for a result that repeats.");
        }

        private static void WriteManifest(ExportContext ctx)
        {
            string projectRoot = Path.GetFullPath(Path.Combine(Application.dataPath, ".."));
            string commit = ExportContext.ReadGitHeadCommit(projectRoot);

            var rootsArr = new JsonArr();
            for (int i = 0; i < ctx.Options.Roots.Count; i++)
            {
                rootsArr.Add(ctx.Options.Roots[i]);
            }

            // Scenes in build order
            var scenesArr = new JsonArr();
            for (int i = 0; i < ctx.Scenes.Count; i++)
            {
                var s = ctx.Scenes[i];
                scenesArr.Add(new JsonObj()
                    .Set("build_index", s.BuildIndex)
                    .Set("file", s.File)
                    .Set("guid", s.Guid)
                    .Set("name", s.Name)
                    .Set("path", s.Path));
            }

            // Assets sorted by path
            var assetList = new List<AssetManifestEntry>(ctx.ExportedAssetsByGuid.Values);
            assetList.Sort((a, b) => string.Compare(a.Path, b.Path, StringComparison.Ordinal));
            var assetsArr = new JsonArr();
            for (int i = 0; i < assetList.Count; i++)
            {
                var a = assetList[i];
                assetsArr.Add(new JsonObj()
                    .Set("file", a.File)
                    .Set("guid", a.Guid)
                    .Set("kind", a.Kind)
                    .Set("main", a.Main)
                    .Set("main_type", a.MainType)
                    .Set("path", a.Path));
            }

            // External sorted by guid then file_id
            var extList = new List<ExternalEntry>(ctx.ExternalRefs);
            extList.Sort((a, b) =>
            {
                int c = string.Compare(a.Guid, b.Guid, StringComparison.Ordinal);
                return c != 0 ? c : string.Compare(a.FileId, b.FileId, StringComparison.Ordinal);
            });
            var extArr = new JsonArr();
            for (int i = 0; i < extList.Count; i++)
            {
                var e = extList[i];
                extArr.Add(new JsonObj()
                    .Set("file_id", e.FileId)
                    .Set("guid", e.Guid)
                    .Set("name", e.Name)
                    .Set("path", e.Path)
                    .Set("type", e.Type));
            }

            // Bins sorted by hash
            var binList = new List<BinRecord>(ctx.Bins.Records);
            binList.Sort((a, b) => string.Compare(a.Hash, b.Hash, StringComparison.Ordinal));
            var binsArr = new JsonArr();
            for (int i = 0; i < binList.Count; i++)
            {
                var b = binList[i];
                binsArr.Add(new JsonObj()
                    .Set("bytes", b.Bytes)
                    .Set("hash", b.Hash)
                    .Set("kind", b.Kind));
            }

            // Diagnostics sorted by where then code then message
            var diagList = new List<DiagnosticEntry>(ctx.Diagnostics);
            diagList.Sort((a, b) =>
            {
                int c = string.Compare(a.Where, b.Where, StringComparison.Ordinal);
                if (c != 0) return c;
                c = string.Compare(a.Code, b.Code, StringComparison.Ordinal);
                if (c != 0) return c;
                return string.Compare(a.Message, b.Message, StringComparison.Ordinal);
            });
            var diagArr = new JsonArr();
            for (int i = 0; i < diagList.Count; i++)
            {
                var d = diagList[i];
                diagArr.Add(new JsonObj()
                    .Set("code", d.Code)
                    .Set("message", d.Message)
                    .Set("severity", d.Severity)
                    .Set("where", d.Where));
            }

            var manifest = new JsonObj()
                .Set("assets", assetsArr)
                .Set("bins", binsArr)
                .Set("commit", commit != null ? (JsonNode)new JsonStr(commit) : JsonNull.Instance)
                .Set("build_target", ExportContext.BuildTargetName)
                .Set("diagnostics", diagArr)
                .Set("exporter_version", ExportContext.ExporterVersion)
                .Set("external", extArr)
                .Set("format", "trino-unity-export")
                .Set("format_revision", 0u)
                .Set("format_version", 2u)
                .Set("product_name", PlayerSettings.productName)
                .Set("roots", rootsArr)
                .Set("scenes", scenesArr)
                .Set("unity_version", Application.unityVersion);

            manifest.WriteToFile(Path.Combine(ctx.Options.OutDir, "manifest.json"));
        }
    }
}
