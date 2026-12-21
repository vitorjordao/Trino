using System;
using System.Collections.Generic;
using System.Globalization;
using System.IO;
using System.Text;
using UnityEditor;
using UnityEngine;

namespace Trino.UnityExport
{
    internal sealed class ExportOptions
    {
        public string OutDir = "";
        public List<string> Roots = new List<string> { "Assets" };
        public string ScenesMode = "build"; // "build", "all", or comma-separated paths
        public string OnlyFilter = "";
        public List<(string clip, string rig)> ExtraClipPairs = new List<(string, string)>();
    }

    internal struct DiagnosticEntry
    {
        public string Severity; // "error", "warning", "info"
        public string Code;
        public string Where;
        public string Message;
    }

    internal struct ExternalEntry : IEquatable<ExternalEntry>
    {
        public string Guid;
        public string FileId;
        public string Path;
        public string Type;
        public string Name;

        public bool Equals(ExternalEntry other) =>
            string.Equals(Guid, other.Guid, StringComparison.Ordinal)
            && string.Equals(FileId, other.FileId, StringComparison.Ordinal);

        public override bool Equals(object obj) => obj is ExternalEntry e && Equals(e);

        public override int GetHashCode()
        {
            unchecked
            {
                int h = 17;
                h = h * 31 + (Guid != null ? StringComparer.Ordinal.GetHashCode(Guid) : 0);
                h = h * 31 + (FileId != null ? StringComparer.Ordinal.GetHashCode(FileId) : 0);
                return h;
            }
        }
    }

    internal sealed class AssetManifestEntry
    {
        public string Guid;
        public string Path;
        public string File;
        public string Kind;
        public string Main;
        public string MainType;
    }

    internal sealed class SceneManifestEntry
    {
        public string Guid;
        public string Path;
        public string File;
        public int BuildIndex;
        public string Name;
    }

    internal sealed class ClipRigPair : IEquatable<ClipRigPair>
    {
        public readonly AnimationClip Clip;
        public readonly string ClipGuid;
        public readonly string ClipFileId;
        public readonly GameObject RigRoot;
        public readonly string RigDocGuid;
        public readonly string RigDocPath;
        public readonly bool RigIsScene;
        public readonly string RigObjectId;

        public ClipRigPair(
            AnimationClip clip,
            string clipGuid,
            string clipFileId,
            GameObject rigRoot,
            string rigDocGuid,
            string rigDocPath,
            bool rigIsScene,
            string rigObjectId)
        {
            Clip = clip;
            ClipGuid = clipGuid;
            ClipFileId = clipFileId;
            RigRoot = rigRoot;
            RigDocGuid = rigDocGuid;
            RigDocPath = rigDocPath;
            RigIsScene = rigIsScene;
            RigObjectId = rigObjectId;
        }

        public bool Equals(ClipRigPair other) =>
            other != null
            && string.Equals(ClipGuid, other.ClipGuid, StringComparison.Ordinal)
            && string.Equals(ClipFileId, other.ClipFileId, StringComparison.Ordinal)
            && string.Equals(RigDocGuid, other.RigDocGuid, StringComparison.Ordinal)
            && string.Equals(RigObjectId, other.RigObjectId, StringComparison.Ordinal);

        public override bool Equals(object obj) => obj is ClipRigPair p && Equals(p);

        public override int GetHashCode()
        {
            unchecked
            {
                int h = 17;
                h = h * 31 + StringComparer.Ordinal.GetHashCode(ClipGuid);
                h = h * 31 + StringComparer.Ordinal.GetHashCode(ClipFileId);
                h = h * 31 + StringComparer.Ordinal.GetHashCode(RigDocGuid);
                h = h * 31 + StringComparer.Ordinal.GetHashCode(RigObjectId);
                return h;
            }
        }
    }

    /// <summary>
    /// Tracks local object/component identities for the document currently being serialized.
    /// </summary>
    internal sealed class DocumentScope
    {
        public readonly string DocPath;
        public readonly string DocGuid;
        public readonly bool IsScene;
        public readonly Dictionary<GameObject, string> GameObjectIds = new Dictionary<GameObject, string>();
        public readonly Dictionary<Component, string> ComponentIds = new Dictionary<Component, string>();
        public readonly Dictionary<Component, GameObject> ComponentOwners = new Dictionary<Component, GameObject>();
        public readonly Dictionary<UnityEngine.Object, string> LocalSubAssetIds = new Dictionary<UnityEngine.Object, string>();
        // Meshes and materials stored in the scene file, in the order their references were written.
        public readonly List<UnityEngine.Object> Embedded = new List<UnityEngine.Object>();

        public DocumentScope(string docPath, string docGuid, bool isScene)
        {
            DocPath = docPath;
            DocGuid = docGuid;
            IsScene = isScene;
        }
    }

    internal sealed class ExportContext
    {
        public const string ExporterVersion = "1.0.0";
        public const string BuiltinDefaultResourcesPath = "Library/unity default resources";
        public const string BuiltinExtraResourcesPath = "Resources/unity_builtin_extra";

        public readonly ExportOptions Options;
        public readonly TuxbStore Bins;
        public readonly List<DiagnosticEntry> Diagnostics = new List<DiagnosticEntry>();
        /// <summary>Every material written, to say at the end which ones Unity changed while loading.</summary>
        public readonly List<Material> SeenMaterials = new List<Material>();
        public readonly List<SceneManifestEntry> Scenes = new List<SceneManifestEntry>();
        public readonly Dictionary<string, AssetManifestEntry> ExportedAssetsByGuid = new Dictionary<string, AssetManifestEntry>(StringComparer.Ordinal);
        public readonly HashSet<ExternalEntry> ExternalRefs = new HashSet<ExternalEntry>();

        // Pending asset paths (by GUID) to export in closure waves.
        private readonly Dictionary<string, string> _pendingAssetsByGuid = new Dictionary<string, string>(StringComparer.Ordinal);
        // For built-in multi-resource containers, track the specific sub-assets referenced so we only export those.
        public readonly Dictionary<string, HashSet<UnityEngine.Object>> BuiltinReferencedObjects =
            new Dictionary<string, HashSet<UnityEngine.Object>>(StringComparer.Ordinal);

        // Clip sampling requests discovered while exporting scenes, prefabs, models.
        public readonly HashSet<ClipRigPair> ClipRigPairs = new HashSet<ClipRigPair>();

        // Pairs already sampled, and their `samples` entries by "<clip guid>:<clip file id>", each with
        // the rig's key that orders them.
        public readonly HashSet<ClipRigPair> SampledPairs = new HashSet<ClipRigPair>();
        public readonly Dictionary<string, List<KeyValuePair<string, JsonObj>>> ClipSamples =
            new Dictionary<string, List<KeyValuePair<string, JsonObj>>>(StringComparer.Ordinal);

        // Documents with clips are deferred until after all Animators are discovered and clips are sampled.
        public readonly Dictionary<string, DeferredClipDocument> DeferredClipDocs =
            new Dictionary<string, DeferredClipDocument>(StringComparer.Ordinal);

        // Remember scene paths that were exported, so scene-only rigs can be re-opened if needed for sampling.
        public readonly HashSet<string> ExportedSceneGuids = new HashSet<string>(StringComparer.Ordinal);

        public ExportContext(ExportOptions options)
        {
            Options = options;
            Bins = new TuxbStore(options.OutDir);
        }

        private int _rootsOnlyDepth;

        /// <summary>
        /// While the returned scope lives, references are followed only to assets under the roots (§2).
        /// </summary>
        public RootsOnlyScope RootsOnly() => new RootsOnlyScope(this);

        public readonly struct RootsOnlyScope : IDisposable
        {
            private readonly ExportContext _ctx;
            public RootsOnlyScope(ExportContext ctx) { _ctx = ctx; _ctx._rootsOnlyDepth++; }
            public void Dispose() { _ctx._rootsOnlyDepth--; }
        }

        /// <summary>
        /// The Editor's active build target as the manifest's <c>build_target</c> (spec §4.1): texture
        /// and audio import results are the ones this target gets.
        /// </summary>
        public static string BuildTargetName => JsonHelpers.EnumName(EditorUserBuildSettings.activeBuildTarget);

        /// <summary>The importers' name for the active build target's platform ("Standalone", "Android"...).</summary>
        public string ImporterPlatformName => BuildPipeline.GetBuildTargetName(EditorUserBuildSettings.activeBuildTarget);

        /// <summary>
        /// The file behind an asset path on disk, for a project asset and for one in a package
        /// (<c>Packages/com.x/...</c> may live in the package cache, not under the project folder).
        /// </summary>
        public static string PhysicalPath(string assetPath)
        {
            string physical = FileUtil.GetPhysicalPath(assetPath);
            return string.IsNullOrEmpty(physical) ? Path.GetFullPath(assetPath) : physical;
        }

        public bool HasErrors
        {
            get
            {
                for (int i = 0; i < Diagnostics.Count; i++)
                {
                    if (Diagnostics[i].Severity == "error") return true;
                }
                return false;
            }
        }

        public void AddDiagnostic(string severity, string code, string where, string message)
        {
            Diagnostics.Add(new DiagnosticEntry
            {
                Severity = severity,
                Code = code,
                Where = where ?? "",
                Message = message ?? "",
            });
        }

        public bool IsInsideRoots(string assetPath)
        {
            if (string.IsNullOrEmpty(assetPath)) return false;
            string norm = assetPath.Replace('\\', '/');
            for (int i = 0; i < Options.Roots.Count; i++)
            {
                string root = Options.Roots[i].Replace('\\', '/').TrimEnd('/');
                if (norm.Equals(root, StringComparison.OrdinalIgnoreCase)
                    || norm.StartsWith(root + "/", StringComparison.OrdinalIgnoreCase))
                {
                    return true;
                }
            }
            return false;
        }

        public static bool IsScenePath(string assetPath)
        {
            return !string.IsNullOrEmpty(assetPath) && assetPath.EndsWith(".unity", StringComparison.OrdinalIgnoreCase);
        }

        public static bool IsBuiltinContainerPath(string assetPath)
        {
            return string.Equals(assetPath, BuiltinDefaultResourcesPath, StringComparison.OrdinalIgnoreCase)
                || string.Equals(assetPath, BuiltinExtraResourcesPath, StringComparison.OrdinalIgnoreCase);
        }

        public static string MakeSlug(string assetPath)
        {
            string fileName = Path.GetFileName(assetPath ?? "");
            int dot = fileName.LastIndexOf('.');
            string stem = dot > 0 ? fileName.Substring(0, dot) : fileName;
            var sb = new StringBuilder(Math.Min(stem.Length, 64));
            int limit = Math.Min(stem.Length, 64);
            for (int i = 0; i < limit; i++)
            {
                char c = stem[i];
                bool ok = (c >= 'A' && c <= 'Z')
                    || (c >= 'a' && c <= 'z')
                    || (c >= '0' && c <= '9')
                    || c == '_' || c == '-';
                sb.Append(ok ? c : '_');
            }
            return sb.Length == 0 ? "_" : sb.ToString();
        }

        public static bool TryGetAssetId(UnityEngine.Object obj, out string guid, out string fileId)
        {
            if (obj != null && AssetDatabase.TryGetGUIDAndLocalFileIdentifier(obj, out guid, out long localId))
            {
                if (!string.IsNullOrEmpty(guid) && localId != 0)
                {
                    guid = guid.ToLowerInvariant();
                    fileId = localId.ToString(CultureInfo.InvariantCulture);
                    return true;
                }
            }
            guid = null;
            fileId = null;
            return false;
        }

        public static string FormatSceneId(GlobalObjectId gid)
        {
            return gid.targetObjectId.ToString(CultureInfo.InvariantCulture)
                + "-"
                + gid.targetPrefabId.ToString(CultureInfo.InvariantCulture);
        }

        /// <summary>
        /// The scene ids of §5.1 for many objects in one call: the single-object API costs a
        /// native round trip each, which a scene of 10,000 objects and their components feels.
        /// </summary>
        public static string[] GetSceneObjectIds(UnityEngine.Object[] objects)
        {
            var gids = new GlobalObjectId[objects.Length];
            GlobalObjectId.GetGlobalObjectIdsSlow(objects, gids);
            var ids = new string[objects.Length];
            for (int i = 0; i < objects.Length; i++) ids[i] = FormatSceneId(gids[i]);
            return ids;
        }

        public static string GetTypeName(UnityEngine.Object obj)
        {
            if (obj == null) return "UnityEngine.Object";
            Type t = obj.GetType();
            return string.IsNullOrEmpty(t.FullName) ? t.Name : t.FullName;
        }

        /// <summary>
        /// Decides whether an asset at `assetPath` (referenced via `target`) should be exported as a
        /// document or recorded in `manifest.external`.
        /// </summary>
        public bool ShouldExportAsset(string assetPath, UnityEngine.Object target)
        {
            if (string.IsNullOrEmpty(assetPath)) return false;

            // Code, shaders, folders, scenes, fonts, text, mixers, render textures and lighting data have
            // no document in the format: they are listed in manifest.external (§2).
            if (target is MonoScript
                || target is Shader
                || target is ComputeShader
                || target is ShaderVariantCollection
                || target is DefaultAsset
                || target is SceneAsset
                || target is TextAsset
                || target is Font
                || target is UnityEngine.Audio.AudioMixer
                || target is UnityEngine.Audio.AudioMixerGroup
                || target is UnityEngine.Audio.AudioMixerSnapshot
                || target is RenderTexture
                || target is LightingSettings
                || target is LightingDataAsset)
            {
                return false;
            }

            string ext = Path.GetExtension(assetPath).ToLowerInvariant();
            if (ext == ".cs" || ext == ".shader" || ext == ".compute" || ext == ".hlsl" || ext == ".cginc"
                || ext == ".shadergraph" || ext == ".shadersubgraph" || ext == ".asmdef" || ext == ".asmref"
                || ext == ".ttf" || ext == ".otf" || ext == ".mixer" || ext == ".rendertexture"
                || ext == ".lighting" || ext == ".dll" || ext == ".unity")
            {
                return false;
            }

            if (!IsBuiltinContainerPath(assetPath) && IsInsideRoots(assetPath))
            {
                return true;
            }

            // Outside the roots (packages, Unity's built-in resources): only what is drawn, and only when
            // the reference comes from a scene, a prefab, a model, a material, a clip or a controller.
            // A ScriptableObject's dump (a pipeline asset, a volume profile) and project.json do not
            // pull the render pipeline's internal resources into the export.
            if (_rootsOnlyDepth > 0) return false;
            return target is Mesh || target is Material || target is Texture || target is Sprite;
        }

        public void EnqueueAssetPath(string assetPath, UnityEngine.Object specificTarget = null)
        {
            if (string.IsNullOrEmpty(assetPath)) return;
            string guid = AssetDatabase.AssetPathToGUID(assetPath);
            if (string.IsNullOrEmpty(guid))
            {
                if (specificTarget != null && TryGetAssetId(specificTarget, out string tGuid, out _))
                {
                    guid = tGuid;
                }
                else
                {
                    return;
                }
            }
            guid = guid.ToLowerInvariant();

            if (IsBuiltinContainerPath(assetPath) && specificTarget != null)
            {
                if (!BuiltinReferencedObjects.TryGetValue(guid, out var set))
                {
                    set = new HashSet<UnityEngine.Object>();
                    BuiltinReferencedObjects[guid] = set;
                }
                bool added = set.Add(specificTarget);
                if (specificTarget is Sprite sp && sp.texture != null)
                {
                    added |= set.Add(sp.texture);
                }
                // Re-enqueue only if this is a newly discovered sub-asset or not yet exported.
                if (added || !ExportedAssetsByGuid.ContainsKey(guid))
                {
                    _pendingAssetsByGuid[guid] = assetPath;
                }
                return;
            }

            if (!ExportedAssetsByGuid.ContainsKey(guid) && !_pendingAssetsByGuid.ContainsKey(guid))
            {
                _pendingAssetsByGuid[guid] = assetPath;
            }
        }

        public List<KeyValuePair<string, string>> DequeuePendingWave()
        {
            if (_pendingAssetsByGuid.Count == 0) return null;
            var list = new List<KeyValuePair<string, string>>(_pendingAssetsByGuid);
            _pendingAssetsByGuid.Clear();
            list.Sort((a, b) => string.Compare(a.Value, b.Value, StringComparison.Ordinal));
            return list;
        }

        public void RecordExternal(string guid, string fileId, string path, string type, string name)
        {
            ExternalRefs.Add(new ExternalEntry
            {
                Guid = guid.ToLowerInvariant(),
                FileId = fileId,
                Path = path ?? "",
                Type = type ?? "UnityEngine.Object",
                Name = name ?? "",
            });
        }

        /// <summary>
        /// Creates a canonical reference JSON node per docs/unity/EXPORT_FORMAT.md §5.2.
        /// </summary>
        public JsonNode MakeReference(UnityEngine.Object target, DocumentScope scope, bool isMissing = false, string diagWhere = null)
        {
            if (isMissing)
            {
                AddDiagnostic("warning", "missing_reference", diagWhere ?? scope?.DocPath ?? "", "Unresolved object reference");
                return new JsonObj().Set("missing", true);
            }

            if (target == null)
            {
                return JsonNull.Instance;
            }

            // 1. Check local GameObject / Transform / RectTransform / Component in current document.
            if (scope != null)
            {
                if (target is GameObject go && scope.GameObjectIds.TryGetValue(go, out string goId))
                {
                    return new JsonObj()
                        .Set("object", goId)
                        .Set("type", "UnityEngine.GameObject");
                }
                if (target is Transform tr && scope.GameObjectIds.TryGetValue(tr.gameObject, out string trGoId))
                {
                    return new JsonObj()
                        .Set("object", trGoId)
                        .Set("type", GetTypeName(tr));
                }
                if (target is Component comp && scope.ComponentIds.TryGetValue(comp, out string compId))
                {
                    GameObject owner = scope.ComponentOwners[comp];
                    string ownerId = scope.GameObjectIds[owner];
                    return new JsonObj()
                        .Set("component", compId)
                        .Set("object", ownerId)
                        .Set("type", GetTypeName(comp));
                }
                // A mesh or a material stored in the scene file itself (an Editor script made it and
                // the scene was saved). Unity's public API has no id for it (GlobalObjectId is null),
                // so they are numbered from 1 in the order the document first refers to them (§5.1).
                if (scope.IsScene && (target is Mesh || target is Material) && !EditorUtility.IsPersistent(target)
                    && (target.hideFlags & HideFlags.DontSave) == 0
                    && !scope.LocalSubAssetIds.ContainsKey(target))
                {
                    scope.Embedded.Add(target);
                    scope.LocalSubAssetIds[target] = scope.Embedded.Count.ToString(CultureInfo.InvariantCulture);
                }
                if (scope.LocalSubAssetIds.TryGetValue(target, out string localSubId))
                {
                    return new JsonObj()
                        .Set("file_id", localSubId)
                        .Set("guid", scope.DocGuid)
                        .Set("type", GetTypeName(target));
                }
            }

            // 2. Asset or sub-asset reference. A Transform is not a component in this format: the
            //    reference names its GameObject and keeps the Transform's type (§5.2).
            UnityEngine.Object idSource = target is Transform foreignTr ? foreignTr.gameObject : target;
            if (TryGetAssetId(idSource, out string guid, out string fileId))
            {
                string assetPath = AssetDatabase.GetAssetPath(target);
                if (string.IsNullOrEmpty(assetPath))
                {
                    assetPath = AssetDatabase.GUIDToAssetPath(guid);
                }
                assetPath = (assetPath ?? "").Replace('\\', '/');

                string typeName = GetTypeName(target);
                if (ExportedSceneGuids.Contains(guid) || IsScenePath(assetPath))
                {
                    // An object of a scene seen from another document (a scene-only rig): §8.2.
                }
                else if (ShouldExportAsset(assetPath, target))
                {
                    EnqueueAssetPath(assetPath, target);
                }
                else
                {
                    RecordExternal(guid, fileId, assetPath, typeName, target.name);
                }

                return new JsonObj()
                    .Set("file_id", fileId)
                    .Set("guid", guid)
                    .Set("type", typeName);
            }

            // Could not resolve to a local object or an asset (e.g., runtime-only or broken ref).
            AddDiagnostic("warning", "missing_reference", diagWhere ?? scope?.DocPath ?? "",
                $"Object '{target.name}' ({GetTypeName(target)}) has no persistent asset or local id");
            return new JsonObj().Set("missing", true);
        }

        public static string ClassifyAsset(string assetPath, UnityEngine.Object mainAsset, UnityEngine.Object[] allAssets)
        {
            if (assetPath.EndsWith(".unity", StringComparison.OrdinalIgnoreCase))
                return "scenes";

            AssetImporter importer = AssetImporter.GetAtPath(assetPath);
            if (importer is ModelImporter)
                return "models";

            if (assetPath.EndsWith(".prefab", StringComparison.OrdinalIgnoreCase)
                || (importer != null && string.Equals(importer.GetType().Name, "PrefabImporter", StringComparison.Ordinal)))
                return "prefabs";

            if (allAssets != null)
            {
                for (int i = 0; i < allAssets.Length; i++)
                {
                    if (allAssets[i] is Mesh)
                        return "meshes";
                }
            }

            if (mainAsset is Material) return "materials";
            if (mainAsset is Texture) return "textures";
            if (mainAsset is AnimationClip) return "clips";
            if (mainAsset is UnityEditor.Animations.AnimatorController) return "controllers";
            if (mainAsset is AudioClip) return "audio";

            // Built-in containers can hold Materials/Textures without a mainAsset.
            if (mainAsset == null && allAssets != null)
            {
                for (int i = 0; i < allAssets.Length; i++)
                {
                    if (allAssets[i] is Material) return "materials";
                }
                for (int i = 0; i < allAssets.Length; i++)
                {
                    if (allAssets[i] is Texture) return "textures";
                }
            }

            return "data";
        }

        public static string EscapePathSegment(string name)
        {
            if (string.IsNullOrEmpty(name)) return "";
            var sb = new StringBuilder(name.Length);
            for (int i = 0; i < name.Length; i++)
            {
                char c = name[i];
                if (c == '\\' || c == '/' || c == '#')
                {
                    sb.Append('\\');
                }
                sb.Append(c);
            }
            return sb.ToString();
        }

        public static string ReadGitHeadCommit(string projectRoot)
        {
            try
            {
                string gitEntry = Path.Combine(projectRoot, ".git");
                string gitDir = null;
                if (Directory.Exists(gitEntry))
                {
                    gitDir = gitEntry;
                }
                else if (File.Exists(gitEntry))
                {
                    string text = File.ReadAllText(gitEntry).Trim();
                    const string prefix = "gitdir:";
                    if (text.StartsWith(prefix, StringComparison.OrdinalIgnoreCase))
                    {
                        string rel = text.Substring(prefix.Length).Trim();
                        gitDir = Path.IsPathRooted(rel) ? rel : Path.GetFullPath(Path.Combine(projectRoot, rel));
                    }
                }
                if (string.IsNullOrEmpty(gitDir)) return null;

                // A linked worktree's .git points at <repo>/.git/worktrees/<name>: its HEAD is there,
                // but the branches and packed-refs are in the directory `commondir` names.
                string commonDir = gitDir;
                string commonFile = Path.Combine(gitDir, "commondir");
                if (File.Exists(commonFile))
                {
                    string rel = File.ReadAllText(commonFile).Trim();
                    if (rel.Length > 0)
                    {
                        commonDir = Path.IsPathRooted(rel) ? rel : Path.GetFullPath(Path.Combine(gitDir, rel));
                    }
                }

                string headPath = Path.Combine(gitDir, "HEAD");
                if (!File.Exists(headPath)) return null;
                string head = File.ReadAllText(headPath).Trim();
                const string refPrefix = "ref:";
                if (!head.StartsWith(refPrefix, StringComparison.OrdinalIgnoreCase))
                {
                    return head.Length >= 7 ? head : null;
                }
                string refName = head.Substring(refPrefix.Length).Trim();
                foreach (string dir in new[] { gitDir, commonDir })
                {
                    string refPath = Path.Combine(dir, refName.Replace('/', Path.DirectorySeparatorChar));
                    if (File.Exists(refPath))
                    {
                        return File.ReadAllText(refPath).Trim();
                    }
                }
                string packedPath = Path.Combine(commonDir, "packed-refs");
                if (File.Exists(packedPath))
                {
                    foreach (string line in File.ReadAllLines(packedPath))
                    {
                        if (line.Length == 0 || line[0] == '#' || line[0] == '^') continue;
                        int sp = line.IndexOf(' ');
                        if (sp > 0 && line.Substring(sp + 1).Trim() == refName)
                        {
                            return line.Substring(0, sp).Trim();
                        }
                    }
                }
                return null;
            }
            catch
            {
                return null;
            }
        }
    }

    internal sealed class DeferredClipDocument
    {
        public string RelativeFile;
        public string Guid;
        public string Path;
        public JsonObj Document;
        // Maps clip file_id -> (AnimationClip, JsonObj clipEntry)
        public readonly Dictionary<string, (AnimationClip clip, JsonObj entry)> Clips =
            new Dictionary<string, (AnimationClip, JsonObj)>(StringComparer.Ordinal);
    }
}
