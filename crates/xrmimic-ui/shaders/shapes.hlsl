// Rounded rectangles: glass, fill, light, line and shadow, one instance each.
// (common.hlsl comes first.)

struct Inst {
    float4 rect;    // x, y, w, h in pixels
    float4 clip;    // left, top, right, bottom
    float4 fill0;
    float4 fill1;
    float4 tint;
    float4 stroke;
    float4 light;
    float4 a;       // radius, smooth, line width, diagonal
    float4 b;       // shadow: blur, down, strength; the layer's alpha
    float4 c;       // glass, blur sigma, saturation, scale
};
StructuredBuffer<Inst> insts : register(t0);
Texture2D behind : register(t1);
SamplerState lin : register(s0);

struct VO { float4 pos : SV_Position; nointerpolation uint i : TEXCOORD0; };
VO vs(uint v : SV_VertexID, uint n : SV_InstanceID) {
    static const float2 q[6] = { float2(0,0), float2(1,0), float2(0,1), float2(0,1), float2(1,0), float2(1,1) };
    uint i = push.base + n;
    Inst s = insts[i];
    float m = s.b.z > 0 ? s.b.x * 1.1 + abs(s.b.y) + 2 : 1;
    float2 lo = max(s.rect.xy - m, s.clip.xy);
    float2 hi = max(min(s.rect.xy + s.rect.zw + m, s.clip.zw), lo);
    float2 p = lerp(lo, hi, q[v]);
    VO o;
    o.pos = float4((p / push.target * 2 - 1) * float2(1, -1), 0, 1);
    o.i = i;
    return o;
}

// The distance to a rounded box's edge (inside: negative), with corners of
// circles, or superellipses where `sm` (their distance made true by its slope).
float box(float2 p, float2 hb, float r, bool sm) {
    if (sm) r = min(r * 1.28, min(hb.x, hb.y));
    float2 q = abs(p) - hb + r;
    float2 m = max(q, 0);
    if (m.x <= 0 || m.y <= 0) return min(max(q.x, q.y), 0) + max(m.x, m.y) - r;
    if (!sm) return length(m) - r;
    const float n = 2.6;
    float l = pow(pow(m.x, n) + pow(m.y, n), 1 / n);
    float2 g = pow(m / l, n - 1);
    return (l - r) / length(g);
}

// The picture behind, blurred: taps spread like a Gaussian, in a mip level
// coarse enough that they meet.
float3 blurred(float2 px, float sigma) {
    float lod = max(0, log2(sigma * 0.75) - SEEN);
    float3 sum = 0;
    const int N = 24;
    [loop] for (int k = 0; k < N; k++) {
        float r = sigma * sqrt(-2 * log(1 - (k + 0.5) / N * 0.985));
        float t = k * 2.39996323;
        sum += behind.SampleLevel(lin, (px + r * float2(cos(t), sin(t))) / push.target, lod).rgb;
    }
    return sum / N;
}

float4 ps(VO i) : SV_Target {
    Inst s = insts[i.i];
    float2 px = i.pos.xy;
    if (any(px < s.clip.xy) || any(px > s.clip.zw)) discard;
    float2 hb = s.rect.zw * 0.5;
    float2 p = px - s.rect.xy - hb;
    float r = min(s.a.x, min(hb.x, hb.y));
    bool sm = s.a.y > 0.5;
    float d = box(p, hb, r, sm);
    float cover = saturate(0.5 - d);

    // The body: glass, then the fill, then the light and the line on its edge.
    float4 body = 0;
    if (s.c.x > 0.5 && cover > 0) {
        float3 c = blurred(px, s.c.y);
        c = max(lerp(dot(c, LUMA).xxx, c, s.c.z), 0);
        float l = dot(pow(c, 2.2), LUMA);
        if (l > push.most) c *= pow(push.most / l, 1 / 2.2);
        body = float4(lerp(saturate(c), s.tint.rgb, s.tint.a), 1);
    }
    float2 uv = (p + hb) / s.rect.zw;
    float t = saturate(s.a.w > 0.5 ? (uv.x + uv.y) * 0.5 : uv.y);
    float4 fill = lerp(s.fill0, s.fill1, t);
    body = float4(fill.rgb * fill.a + body.rgb * (1 - fill.a), fill.a + body.a * (1 - fill.a));
    float lw = s.a.z;
    if (lw > 0 || s.light.a > 0) {
        float w = max(lw, s.c.w);
        float ring = saturate(0.5 + d + w) * step(0.0001, cover);
        float top = saturate(1 - (p.y + hb.y) / max(r, 10 * s.c.w));
        float4 e = s.stroke * float4(1, 1, 1, lw > 0 ? 1 : 0);
        float la = s.light.a * top * top;
        float ea = (e.a + la * (1 - e.a)) * ring;
        float3 ec = (e.rgb * e.a + s.light.rgb * la * (1 - e.a)) / max(e.a + la * (1 - e.a), 1e-4);
        body = float4(ec * ea + body.rgb * (1 - ea), ea + body.a * (1 - ea));
    }
    float4 o = body * cover;
    if (s.b.z > 0) {
        float sd = box(p - float2(0, s.b.y), hb, r, sm);
        float blur = max(s.b.x, 1);
        float k = saturate(0.5 - sd / (1.6 * blur));
        k = k * k * (3 - 2 * k);
        o.a += s.b.z * k * (1 - cover);
    }
    if (s.c.x > 0.5) o.rgb += (noise(px) - 0.5) / 255 * cover;
    return o * s.b.w;
}
