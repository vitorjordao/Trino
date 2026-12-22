using UnityEngine;

namespace Trino.Fixture
{
    /// <summary>
    /// Changes its own hierarchy when it wakes up in the Editor: adds a child in front of the others
    /// and removes the one named "Twin". The exporter samples a clip on a copy of a rig that wakes
    /// this way, so the copy's joints are not the rig's (spec section 8.2, `rig_instance_differs`).
    /// </summary>
    [ExecuteAlways]
    public class FixtureRigMutator : MonoBehaviour
    {
        private void Awake()
        {
            if (Application.isPlaying) return;
            Transform twin = transform.Find("Twin");
            if (twin == null) return; // the copy that has already changed (or the rig of another scene)
            DestroyImmediate(twin.gameObject);
            var added = new GameObject("Added");
            added.transform.SetParent(transform, false);
            added.transform.SetAsFirstSibling();
        }
    }
}
