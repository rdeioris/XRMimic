// Text and icons: coverage from the atlas, in their colour, one quad per glyph.
// (common.hlsl comes first.)

struct Ink {
    float4 rect;    // x, y, w, h in whole pixels
    float4 from;    // where it is in the atlas: x, y (texels); contrast
    float4 color;   // not premultiplied; alpha includes the layer's
    float4 clip;    // left, top, right, bottom
};
StructuredBuffer<Ink> inks : register(t0);
Texture2D<float> atlas : register(t1);

struct VO { float4 pos : SV_Position; nointerpolation uint i : TEXCOORD0; };
VO vs(uint v : SV_VertexID, uint n : SV_InstanceID) {
    static const float2 q[6] = { float2(0,0), float2(1,0), float2(0,1), float2(0,1), float2(1,0), float2(1,1) };
    uint i = push.base + n;
    Ink s = inks[i];
    float2 lo = max(s.rect.xy, s.clip.xy);
    float2 hi = max(min(s.rect.xy + s.rect.zw, s.clip.zw), lo);
    float2 p = lerp(lo, hi, q[v]);
    VO o;
    o.pos = float4((p / push.target * 2 - 1) * float2(1, -1), 0, 1);
    o.i = i;
    return o;
}

float4 ps(VO i) : SV_Target {
    Ink s = inks[i.i];
    float2 px = i.pos.xy;
    if (any(px < s.clip.xy) || any(px > s.clip.zw)) discard;
    int2 t = int2(px - s.rect.xy) + int2(s.from.xy);
    float a = atlas.Load(int3(t, 0));
    // Thin strokes read heavier, as DirectWrite's grayscale text does.
    float k = s.from.z;
    a = a * (k + 1) / (a * k + 1);
    a *= s.color.a;
    return float4(s.color.rgb * a, a);
}
