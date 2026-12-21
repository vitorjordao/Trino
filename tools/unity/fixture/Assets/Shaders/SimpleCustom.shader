Shader "TrinoFixture/SimpleCustom"
{
    Properties
    {
        [MainColor] _Tint ("Tint Color", Color) = (0.8, 0.4, 0.2, 1)
        [MainTexture] _Albedo ("Albedo Texture", 2D) = "white" {}
        _Gloss ("Glossiness", Range(0, 1)) = 0.35
        _Scale ("UV Scale", Float) = 2.0
        _OffsetVec ("Offset Vector", Vector) = (1, 2, 3, 4)
        _ModeInt ("Mode Int", Integer) = 2
        _Cull ("Cull Mode", Float) = 2
        _ZWrite ("ZWrite", Float) = 1
    }
    SubShader
    {
        Tags { "RenderType"="Opaque" "RenderPipeline"="UniversalPipeline" }
        Pass
        {
            Cull [_Cull]
            ZWrite [_ZWrite]
            HLSLPROGRAM
            #pragma vertex vert
            #pragma fragment frag
            #include "Packages/com.unity.render-pipelines.universal/ShaderLibrary/Core.hlsl"

            struct Attributes { float4 positionOS : POSITION; float2 uv : TEXCOORD0; };
            struct Varyings { float4 positionCS : SV_POSITION; float2 uv : TEXCOORD0; };

            TEXTURE2D(_Albedo);
            SAMPLER(sampler_Albedo);

            CBUFFER_START(UnityPerMaterial)
                float4 _Tint;
                float4 _Albedo_ST;
                float _Gloss;
                float _Scale;
                float4 _OffsetVec;
                int _ModeInt;
            CBUFFER_END

            Varyings vert(Attributes IN)
            {
                Varyings OUT;
                OUT.positionCS = TransformObjectToHClip(IN.positionOS.xyz);
                OUT.uv = TRANSFORM_TEX(IN.uv, _Albedo);
                return OUT;
            }

            half4 frag(Varyings IN) : SV_Target
            {
                return SAMPLE_TEXTURE2D(_Albedo, sampler_Albedo, IN.uv) * _Tint;
            }
            ENDHLSL
        }
    }
}
