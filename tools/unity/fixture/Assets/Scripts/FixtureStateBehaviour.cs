using UnityEngine;

namespace Trino.Fixture
{
    /// <summary>
    /// A StateMachineBehaviour with a few fields, put on a state, on a sub-state machine and on a
    /// synced layer's override by FixtureCases (spec section 8.3 `behaviours`).
    /// </summary>
    public class FixtureStateBehaviour : StateMachineBehaviour
    {
        public string label = "";
        public float amount = 1f;
        public int times = 1;
    }
}
