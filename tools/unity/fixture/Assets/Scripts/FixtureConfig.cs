using UnityEngine;

namespace Trino.Fixture
{
    [CreateAssetMenu(fileName = "FixtureConfig", menuName = "Trino Fixture/Config")]
    public class FixtureConfig : ScriptableObject
    {
        public string label = "default";
        public float speed = 5.5f;
        public int maxCount = 12;
        public FixtureConfig nextConfig;
    }
}
