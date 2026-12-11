// Passes over a whole target. (common.hlsl comes first.)

Texture2D src : register(t0);
SamplerState lin : register(s0);

// Half the size: one level of a mip chain from the one above.
float4 ps_down(FO i) : SV_Target {
    return src.SampleLevel(lin, i.uv, 0);
}

// An eighth of the size in one pass: each texel the mean of the 8 x 8 above
// it, as 16 bilinear taps between texel quads (push.target: the source's size).
float4 ps_seen(FO i) : SV_Target {
    float2 t = 1 / push.target;
    float4 sum = 0;
    [unroll] for (int y = -3; y <= 3; y += 2)
        [unroll] for (int x = -3; x <= 3; x += 2)
            sum += src.SampleLevel(lin, i.uv + float2(x, y) * t, 0);
    return sum / 16;
}

// The scene's light: what the app shows, very small, eased in over time.
float4 ps_scene(FO i) : SV_Target {
    float3 sum = 0;
    float lod = max(0, log2(push.region.z * push.target.x / 48) - SEEN);
    [loop] for (int k = 0; k < 8; k++) {
        float2 j = float2(cos(k * 2.4), sin(k * 2.4)) * sqrt((k + 0.5) / 8) * 0.03;
        float2 uv = clamp(i.uv + j, 0.01, 0.99);
        sum += src.SampleLevel(lin, push.region.xy + uv * push.region.zw, lod).rgb;
    }
    return float4(sum / 8, push.amount);
}

// That light spread wide: once, at the ambient's size.
float4 ps_spread(FO i) : SV_Target {
    float3 c = 0;
    const int N = 24;
    [loop] for (int k = 0; k < N; k++) {
        float r = 0.11 * sqrt((k + 0.5) / N);
        float a = k * 2.39996323;
        c += src.SampleLevel(lin, i.uv + r * float2(cos(a), sin(a)), 0).rgb;
    }
    return float4(c / N, 1);
}

// The window's ground: that light, dimmed and spread over it, under the
// blue glow of deep space.
float4 ps_ground(FO i) : SV_Target {
    float3 c = src.SampleLevel(lin, i.uv, 0).rgb;
    const float3 space = float3(5, 7, 11) / 255, blue = float3(45, 140, 255) / 255;
    c = saturate(lerp(dot(c, LUMA).xxx, c, 1.15)) * float3(0.78, 0.92, 1.10) * 0.36 + space;
    c = lerp(c, space, lerp(0.10, 0.60, i.uv.y));
    float g1 = saturate(1 - length((i.uv - float2(0.04, 1.0)) / float2(0.60, 0.60)));
    float g2 = saturate(1 - length((i.uv - float2(0.82, 0.04)) / float2(0.58, 0.70)));
    c = lerp(c, blue, 0.26 * g1);
    c = lerp(c, blue, 0.42 * g2);
    c += (noise(i.pos.xy + push.seed) - 0.5) * 1.5 / 255;
    return float4(c, 1);
}
