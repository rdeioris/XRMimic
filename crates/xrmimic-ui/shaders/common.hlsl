// What every pass of the interface is given: push constants.
struct Push {
    float2 target;  // the target's size, in pixels
    float amount;   // how much of the new picture goes in the ambient light
    float seed;     // the ground's grain moves with it
    float4 region;  // the scene in the source: x, y, w, h (0..1)
    uint base;      // the first instance of the draw in the instance buffer
    float most;     // glass: the brightest backdrop, linear (GLASS_MAX_GREY ^ 2.2)
    float lod;      // the source's level to read
    float pad;
};
[[vk::push_constant]] ConstantBuffer<Push> push : register(b0);

// What glass sees through starts at an eighth of the target's size (its
// level 0 is the target's level SEEN): what reads it subtracts SEEN.
static const float SEEN = 3;

static const float3 LUMA = float3(0.2126, 0.7152, 0.0722);

float noise(float2 px) { return frac(52.9829189 * frac(dot(px, float2(0.06711056, 0.00583715)))); }

struct FO { float4 pos : SV_Position; float2 uv : TEXCOORD0; };

// A triangle over the whole target.
FO vs_full(uint id : SV_VertexID) {
    FO o;
    o.uv = float2((id << 1) & 2, id & 2);
    o.pos = float4(o.uv * float2(2, -2) + float2(-1, 1), 0, 1);
    return o;
}
