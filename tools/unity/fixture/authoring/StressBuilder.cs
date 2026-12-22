// A scale test for the exporter, kept OUTSIDE Assets/ so the fixture stays small.
//
// It builds a scene the size of the game the format was studied on: about 10,000 objects,
// 3,174 procedural meshes with 2.38 million vertices saved in *_Meshes.asset containers, and
// 1,500 instances of a nested prefab. To run it (see tools/unity/README.md, "Scale test"):
//
//   cp tools/unity/fixture/authoring/StressBuilder.cs tools/unity/fixture/Assets/Editor/
//   Unity -batchmode -projectPath tools/unity/fixture \
//         -executeMethod Trino.Fixture.Editor.StressBuilder.Build -quit -logFile -
//   Unity -batchmode -projectPath tools/unity/fixture \
//         -executeMethod Trino.UnityExport.Exporter.Run -trinoExportOut /abs/out \
//         -trinoExportRoots Assets/Stress -trinoExportScenes Assets/Stress/Stress.unity -quit -logFile -
//   rm -r tools/unity/fixture/Assets/Stress* tools/unity/fixture/Assets/Editor/StressBuilder.cs*
using System.Collections.Generic;
using UnityEditor;
using UnityEditor.SceneManagement;
using UnityEngine;
using UnityEngine.SceneManagement;

namespace Trino.Fixture.Editor
{
    public static class StressBuilder
    {
        private const int MeshCount = 3174;
        private const int MeshesPerContainer = 106;
        private const int GridX = 25, GridZ = 30; // 750 vertices a mesh
        private const int PrefabInstances = 1500;
        private const int PlainObjects = 1000;

        public static void Build()
        {
            var watch = System.Diagnostics.Stopwatch.StartNew();
            const string dir = "Assets/Stress";
            if (AssetDatabase.IsValidFolder(dir)) AssetDatabase.DeleteAsset(dir);
            AssetDatabase.CreateFolder("Assets", "Stress");

            var material = new Material(Shader.Find("Universal Render Pipeline/Lit")) { name = "StressMat" };
            BaseShaderGUI.SetMaterialKeywords(material);
            AssetDatabase.CreateAsset(material, dir + "/StressMat.mat");

            // The meshes, in containers of about a hundred, as an Editor tool would save them.
            var meshes = new List<Mesh>(MeshCount);
            AssetDatabase.StartAssetEditing();
            try
            {
                for (int i = 0; i < MeshCount; i++)
                {
                    Mesh mesh = BuildMesh(i);
                    string path = dir + "/Chunk" + (i / MeshesPerContainer).ToString("00") + "_Meshes.asset";
                    if (i % MeshesPerContainer == 0) AssetDatabase.CreateAsset(mesh, path);
                    else AssetDatabase.AddObjectToAsset(mesh, path);
                    meshes.Add(mesh);
                }
            }
            finally
            {
                AssetDatabase.StopAssetEditing();
            }
            AssetDatabase.SaveAssets();
            Debug.Log("[StressBuilder] " + MeshCount + " meshes in " + watch.Elapsed.TotalSeconds.ToString("F1") + " s");

            Scene scene = EditorSceneManager.NewScene(NewSceneSetup.EmptyScene, NewSceneMode.Single);
            var meshRoot = new GameObject("Meshes");
            for (int i = 0; i < MeshCount; i++)
            {
                var go = new GameObject("Mesh " + i);
                go.transform.SetParent(meshRoot.transform, false);
                go.transform.localPosition = new Vector3(i % 60 * 6f, 0f, i / 60 * 7f);
                go.transform.localRotation = Quaternion.Euler(0f, i * 7f % 360f, 0f);
                go.AddComponent<MeshFilter>().sharedMesh = meshes[i];
                go.AddComponent<MeshRenderer>().sharedMaterial = material;
                if (i % 4 == 0) go.AddComponent<MeshCollider>().sharedMesh = meshes[i];
            }

            var prefab = AssetDatabase.LoadAssetAtPath<GameObject>("Assets/Prefabs/PrefabA.prefab");
            var prefabRoot = new GameObject("Instances");
            for (int i = 0; i < PrefabInstances; i++)
            {
                var instance = (GameObject)PrefabUtility.InstantiatePrefab(prefab, scene);
                instance.name = "Instance " + i;
                instance.transform.SetParent(prefabRoot.transform, false);
                instance.transform.localPosition = new Vector3(i % 50 * 3f, 10f, i / 50 * 3f);
                if (i % 3 == 0) instance.transform.localScale = Vector3.one * 1.5f;
            }

            var plainRoot = new GameObject("Plain");
            for (int i = 0; i < PlainObjects; i++)
            {
                var go = new GameObject("Plain " + i);
                go.transform.SetParent(plainRoot.transform, false);
                go.transform.localPosition = new Vector3(i % 40 * 2f, 20f, i / 40 * 2f);
                go.transform.localRotation = Quaternion.Euler(i * 3f % 90f, i * 11f % 360f, 0f);
                go.AddComponent<BoxCollider>().size = new Vector3(1f, 0.5f + i % 5, 1f);
                go.AddComponent<Trino.Fixture.FixtureMarker>().note = "plain " + i;
            }

            EditorSceneManager.SaveScene(scene, dir + "/Stress.unity");
            AssetDatabase.SaveAssets();
            int objects = 0;
            foreach (GameObject root in scene.GetRootGameObjects())
                objects += root.GetComponentsInChildren<Transform>(true).Length;
            Debug.Log("[StressBuilder] Done in " + watch.Elapsed.TotalSeconds.ToString("F1") + " s: "
                + objects + " objects, " + MeshCount + " meshes, " + (MeshCount * GridX * GridZ) + " vertices");
        }

        private static Mesh BuildMesh(int seed)
        {
            int count = GridX * GridZ;
            var positions = new Vector3[count];
            var uvs = new Vector2[count];
            var colors = new Color32[count];
            for (int z = 0; z < GridZ; z++)
            {
                for (int x = 0; x < GridX; x++)
                {
                    int v = z * GridX + x;
                    // A height that depends on the seed, so no two meshes share a binary.
                    float h = Mathf.Sin(x * 0.4f + seed) * Mathf.Cos(z * 0.3f + seed * 0.5f) * 0.5f;
                    positions[v] = new Vector3(x * 0.2f, h, z * 0.2f);
                    uvs[v] = new Vector2(x / (float)(GridX - 1), z / (float)(GridZ - 1));
                    colors[v] = new Color32((byte)(x * 10), (byte)(z * 8), (byte)(seed % 256), 255);
                }
            }
            var triangles = new int[(GridX - 1) * (GridZ - 1) * 6];
            int t = 0;
            for (int z = 0; z < GridZ - 1; z++)
            {
                for (int x = 0; x < GridX - 1; x++)
                {
                    int a = z * GridX + x, b = a + 1, c = a + GridX, d = c + 1;
                    triangles[t++] = a; triangles[t++] = c; triangles[t++] = b;
                    triangles[t++] = b; triangles[t++] = c; triangles[t++] = d;
                }
            }
            var mesh = new Mesh { name = "Visual" };
            mesh.vertices = positions;
            mesh.uv = uvs;
            mesh.colors32 = colors;
            mesh.triangles = triangles;
            mesh.RecalculateNormals();
            mesh.RecalculateTangents();
            mesh.RecalculateBounds();
            return mesh;
        }
    }
}
