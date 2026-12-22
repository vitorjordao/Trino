using System;
using System.Collections.Generic;
using UnityEngine;
using UnityEngine.Events;

namespace Trino.Fixture
{
    public enum FixtureMode
    {
        Idle = 0,
        Patrol = 1,
        Chase = 2,
    }

    [Flags]
    public enum FixtureFlags
    {
        None = 0,
        Alpha = 1 << 0,
        Beta = 1 << 1,
        Gamma = 1 << 2,
    }

    [Serializable]
    public struct TrackSection
    {
        public float length;
        public float turnDegrees;
    }

    public interface IFixturePayload { }

    [Serializable]
    public class BouncePayload : IFixturePayload
    {
        public float height = 3.25f;
        public string tag = "spring";
    }

    public class FixtureBehaviour : MonoBehaviour
    {
        [Header("Primitives")]
        public int intVal = 42;
        public long longVal = 9000000000123L;
        public float floatVal = 3.5f;
        public double doubleVal = 1.23456789012345;
        public bool boolVal = true;
        public string stringVal = "hello \"trino\"\nline2";

        [Header("Enums & Mask")]
        public FixtureMode mode = FixtureMode.Patrol;
        public FixtureFlags flags = FixtureFlags.Alpha | FixtureFlags.Gamma;
        public LayerMask layerMask;

        [Header("Math & Unity Types")]
        public Vector2 vec2Val = new Vector2(1.5f, -2.5f);
        public Vector3 vec3Val = new Vector3(1f, 2f, 3f);
        public Vector4 vec4Val = new Vector4(0.1f, 0.2f, 0.3f, 0.4f);
        public Quaternion quatVal = Quaternion.identity;
        public Color colorVal = new Color(0.25f, 0.5f, 0.75f, 1f);
        public Vector2Int vec2IntVal = new Vector2Int(4, 8);
        public Vector3Int vec3IntVal = new Vector3Int(1, 2, 3);
        public Rect rectVal = new Rect(10f, 20f, 100f, 50f);
        public Bounds boundsVal = new Bounds(new Vector3(0f, 1f, 0f), new Vector3(2f, 2f, 2f));

        [Header("Curve & Gradient")]
        public AnimationCurve easeCurve;
        public Gradient colorGradient;

        [Header("Collections")]
        public TrackSection[] sections;
        public List<float> weights = new List<float> { 0.25f, 0.5f, 1.0f };
        public int[] emptyInts = new int[0];

        [Header("Event & Managed Ref")]
        public UnityEvent onTriggerEvent;
        [SerializeReference]
        public IFixturePayload payload;

        [Header("References")]
        public GameObject otherObject;
        public Transform otherTransform;
        public BoxCollider otherCollider;
        public GameObject prefabInstanceChild;
        public GameObject prefabAsset;
        public Material materialAsset;
        public Sprite spriteAsset;
        public FixtureConfig configAsset;
        public GameObject missingRef;

        public void OnFixtureSignal() { }
    }
}
