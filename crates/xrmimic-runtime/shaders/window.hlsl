// The headset window's passes, compiled at build time (DXIL for D3D12, SPIR-V
// for Vulkan): the runtime runs inside browser sandboxes, where no compiler
// loads.
//
// Every draw's constants are float4s in one buffer (K), from push.base on;
// each pass says below which ones it reads. Textures: t1 the picture read
// (eyes, a layer, a focus view, a mip level above), t2 and t3 depth buffers
// (an eye's, or both eyes'), t4 the depth a layer is tested against, t5 the
// camera's picture.

struct Push { uint base; uint p0; uint p1; uint p2; };
[[vk::push_constant]] ConstantBuffer<Push> push : register(b0);
StructuredBuffer<float4> K : register(t0);
float4 k(uint i) { return K[push.base + i]; }

Texture2D tex : register(t1);
Texture2D<float> dep0 : register(t2);
Texture2D<float> dep1 : register(t3);
Texture2D<float> ldep : register(t4);
Texture2D camtex : register(t5);
SamplerState smp : register(s0);

struct V { float4 pos : SV_Position; float2 uv : TEXCOORD0; };
V vs(uint id : SV_VertexID) {
    V o;
    float2 uv = float2((id << 1) & 2, id & 2);
    o.pos = float4(uv * float2(2, -2) + float2(-1, 1), 0, 1);
    o.uv = uv;
    return o;
}

// The projection layer. K: pb (x: how its alpha is read, 0 ignored, 1
// premultiplied, 2 straight; y = 1: inverted alpha), psc, pbi (its colour
// scale and bias).
float4 ps(V i) : SV_Target { return float4((tex.Sample(smp, i.uv) * k(1) + k(2)).rgb, 1); }

// A level of a mip chain from the one above (t1).
float4 ps_down(V i) : SV_Target { return tex.SampleLevel(smp, i.uv, 0); }

// A plain colour (K: the colour): the haptics bars.
float4 ps_fill(V i) : SV_Target { return k(0); }

// Quad and cylinder layers, placed by mvp, the texture's top row at the top.
// K: mvp (4, column by column), shape, shape2, uvt, csc, cbi; then the depth
// test's lt, lrect, linfo, lvp.
// shape.x: 0 = quad (the unit square, sized by mvp), 1 = cylinder (shape.y =
// radius, shape.z = central angle, shape.w = height; math::cylinder_point).
// 2 = equirect (shape.y = radius, shape.z = horizontal angle, shape.w = upper
// angle, shape2.x = lower angle; math::equirect_point).
// 3 = cube (shape.y = half the cube's size): 36 vertices of a cube around
// the eye; the pixel shader looks the cube map up by direction.
// Drawn as a grid of cells of 6 vertices: 1 x 1 for a quad, 64 x 1 for a
// cylinder, 64 x 32 for an equirect, row by row.
// uvt: where the layer's (u, v) reads the texture, uv * uvt.xy + uvt.zw (an
// XR_KHR_composition_layer_equirect band; else (1, 1, 0, 0)). csc / cbi:
// XR_KHR_composition_layer_color_scale_bias, colour * csc + cbi.
float4 clip_of(float3 p) { return mul(float4(p, 1), float4x4(k(0), k(1), k(2), k(3))); }
// dir.w = 1 for a cube: dir.xyz is then the direction in the layer's space.
// vz: the point's distance along the eye's view axis (clip w).
struct VQ { float4 pos : SV_Position; float2 uv : TEXCOORD0; float4 dir : TEXCOORD1; float vz : TEXCOORD2; };
VQ qvs(uint id : SV_VertexID) {
    VQ o;
    float4 shape = k(4), shape2 = k(5);
    if (shape.x > 2.5) {
        // Faces -X +X -Y +Y -Z +Z as quads of corners (bit 0: +x, 1: +y, 2: +z).
        static const uint quad[24] = { 0, 2, 6, 4,  1, 3, 7, 5,  0, 1, 5, 4,  2, 3, 7, 6,  0, 1, 3, 2,  4, 5, 7, 6 };
        static const uint tri[6] = { 0, 1, 2, 0, 2, 3 };
        uint c = quad[(id / 6) * 4 + tri[id % 6]];
        float3 d = float3((c & 1) ? 1 : -1, (c & 2) ? 1 : -1, (c & 4) ? 1 : -1);
        o.pos = clip_of(d * shape.y);
        o.uv = float2(0, 0);
        o.dir = float4(d, 1);
        o.vz = o.pos.w;
        return o;
    }
    o.dir = float4(0, 0, 0, 0);
    static const float2 corner[6] = { float2(0, 1), float2(0, 0), float2(1, 0),
                                      float2(0, 1), float2(1, 0), float2(1, 1) };
    bool cyl = shape.x > 0.5 && shape.x < 1.5;
    bool eq = shape.x > 1.5;
    uint segs_x = (cyl || eq) ? 64 : 1;
    float segs_y = eq ? 32.0 : 1.0;
    uint cell = id / 6;
    float u = (float(cell % segs_x) + corner[id % 6].x) / float(segs_x);
    float v = (float(cell / segs_x) + corner[id % 6].y) / segs_y;
    float3 p;
    if (eq) {
        float th = (u - 0.5) * shape.z;
        float ph = shape.w - v * (shape.w - shape2.x);
        p = shape.y * float3(cos(ph) * sin(th), sin(ph), -cos(ph) * cos(th));
    } else if (cyl) {
        float a = (u - 0.5) * shape.z;
        p = float3(shape.y * sin(a), (0.5 - v) * shape.w, -shape.y * cos(a));
    } else {
        p = float3(u - 0.5, 0.5 - v, 0);
    }
    o.pos = clip_of(p);
    o.uv = float2(u, v);
    o.vz = o.pos.w;
    return o;
}
// A depth buffer's value as a distance (math::depth_distance): info = (min,
// max, near, far).
float distance_of(float d, float4 info) {
    float z = saturate((d - info.x) / (info.y - info.x));
    float n = info.z, f = info.w;
    if (isinf(n)) return f / max(z, 1e-6);
    if (isinf(f)) return n / max(1 - z, 1e-6);
    return n * f / (f - z * (f - n));
}
// XR_FB_composition_layer_depth_test: lt.x = 1 to test, lt.y = the
// XrCompareOpFB (0 never, 1 less, 2 equal, 3 less or equal, 4 greater, 5 not
// equal, 6 greater or equal, 7 always), comparing the layer's distance with
// the projection layer's at that pixel (nearer = less). lvp = the eye's
// viewport (x, y, w, h), lrect / linfo = its depth image as in the depth view.
bool depth_pass(float4 pos, float vz) {
    float4 lt = k(9), lrect = k(10), linfo = k(11), lvp = k(12);
    if (lt.x < 0.5) return true;
    float2 uv = saturate((pos.xy - lvp.xy) / lvp.zw);
    float d = ldep.Load(int3(lrect.xy + uv * (lrect.zw - 1), 0));
    float scene = distance_of(d, linfo);
    bool eq = abs(vz - scene) <= 1e-3 * scene;
    uint op = (uint)(lt.y + 0.5);
    if (op == 0) return false;
    if (op == 1) return vz < scene && !eq;
    if (op == 2) return eq;
    if (op == 3) return vz < scene || eq;
    if (op == 4) return vz > scene && !eq;
    if (op == 5) return !eq;
    if (op == 6) return vz > scene || eq;
    return true;
}
// shape2.w = 1: XR_EXT_composition_layer_inverted_alpha (alpha is 1 - a).
float4 inv_alpha(float4 c) { return (k(5).w > 0.5 ? float4(c.rgb, 1 - c.a) : c) * k(7) + k(8); }
// A cube's six faces sit side by side in the texture, +X -X +Y -Y +Z -Z;
// the standard cube lookup (math::cube_lookup) picks face and texel.
float4 qps(VQ i) : SV_Target {
    if (!depth_pass(i.pos, i.vz)) discard;
    float4 uvt = k(6);
    if (i.dir.w < 0.5) return inv_alpha(tex.Sample(smp, i.uv * uvt.xy + uvt.zw));
    float3 d = i.dir.xyz;
    float3 a = abs(d);
    float face, sc, tc, ma;
    if (a.x >= a.y && a.x >= a.z) {
        ma = a.x;
        if (d.x > 0) { face = 0; sc = -d.z; tc = -d.y; } else { face = 1; sc = d.z; tc = -d.y; }
    } else if (a.y >= a.z) {
        ma = a.y;
        if (d.y > 0) { face = 2; sc = d.x; tc = d.z; } else { face = 3; sc = d.x; tc = -d.z; }
    } else {
        ma = a.z;
        if (d.z > 0) { face = 4; sc = d.x; tc = -d.y; } else { face = 5; sc = -d.x; tc = -d.y; }
    }
    float2 uv = (float2(sc, tc) / ma + 1) * 0.5;
    uint w, h;
    tex.GetDimensions(w, h);
    float fw = w / 6.0;
    // Stay half a texel inside the face so filtering does not bleed into the next one.
    uv = clamp(uv, float2(0.5 / fw, 0.5 / h), float2(1 - 0.5 / fw, 1 - 0.5 / h));
    return inv_alpha(tex.SampleLevel(smp, float2((face + uv.x) / 6, uv.y), 0));
}

// Depth view: one eye's depth buffer (t2) as greys, nearer brighter
// (math::depth_distance, math::depth_shade). K: drect = the eye's rectangle
// in the texture (x, y, w, h texels), dinfo = (min, max, near, far).
float4 dps(V i) : SV_Target {
    float4 drect = k(0);
    float2 pix = drect.xy + saturate(i.uv) * (drect.zw - 1);
    float dist = distance_of(dep0.Load(int3(pix, 0)), k(1));
    float g = 1 / (1 + 0.5 * max(dist, 0));
    return float4(g, g, g, 1);
}

// Centre view: a camera between the eyes (ctan = its tangents left, right,
// up, down; cq / cpos = its orientation and position, cpos.w = 1 when both
// eyes sent depth) reads the composed eyes in `tex` (left half, right half).
// Without depth each direction is read as if far away, from the left eye on
// the left and the right eye on the right (a soft seam between). With depth
// the centre ray is marched through each eye's depth buffer (t2, t3) to the
// surface it hits, so near things land where the centre camera would see them.
// The same pass reprojects: the camera is then one eye where it is now
// (cpick.x = 0 left, 1 right: read that eye wherever it sees the point; -1
// for the centre view's blend), reading the frame drawn from older poses.
// K: ctan, cq, cpos, eq0, eq1, ep0, ep1, et0, et1, dr0, dr1, di0, di1, cpick.
float3 qrot(float4 q, float3 v) { float3 t = 2 * cross(q.xyz, v); return v + q.w * t + cross(q.xyz, t); }
float3 qinv(float4 q, float3 v) { return qrot(float4(-q.xyz, q.w), v); }
// Where a vector in eye e's own space lands in that eye (0..1), if it does.
bool eye_uv(int e, float3 local, out float2 uv) {
    float4 t = e == 0 ? k(7) : k(8);
    float z = -local.z;
    float2 tn = local.xy / max(z, 1e-6);
    uv = float2((tn.x - t.x) / (t.y - t.x), (t.z - tn.y) / (t.z - t.w));
    return z > 1e-6 && all(uv >= 0) && all(uv <= 1);
}
float3 to_eye(int e, float3 world) {
    return e == 0 ? qinv(k(3), world - k(5).xyz) : qinv(k(4), world - k(6).xyz);
}
float4 eye_colour(int e, float2 uv) {
    uint w, h;
    tex.GetDimensions(w, h);
    float ew = w * 0.5;
    uv.x = clamp(uv.x, 0.5 / ew, 1 - 0.5 / ew);
    return tex.SampleLevel(smp, float2((e + uv.x) * 0.5, uv.y), 0);
}
// Eye e's depth (planar, metres) at uv (math::depth_distance).
float scene_z(int e, float2 uv) {
    float4 r = e == 0 ? k(9) : k(10);
    int3 pix = int3(r.xy + saturate(uv) * (r.zw - 1), 0);
    float d = e == 0 ? dep0.Load(pix) : dep1.Load(pix);
    return distance_of(d, e == 0 ? k(11) : k(12));
}
// March the centre ray o + dir * t (t = depth in the centre camera) through
// eye e, near to far, evenly in 1 / t. 1: it hits a surface (uv, t);
// 0: it passes behind something this eye sees in front (this eye cannot see
// that point); 2: nothing closer than 6.7 m: read it as far away.
int march(int e, float3 o, float3 dir, out float2 uv, out float t) {
    const int N = 64;
    const float s0 = 1 / 0.15;
    const float ds = s0 / N;
    float prev = s0 + ds;
    uv = float2(0, 0);
    t = 0;
    [loop] for (int j0 = 0; j0 < N; j0++) {
        float s = s0 - j0 * ds;
        float3 l = to_eye(e, o + dir / s);
        float2 u;
        if (!eye_uv(e, l, u)) { prev = s; continue; }
        float zs = scene_z(e, u);
        if (1 / -l.z <= 1 / zs) {
            if (1 / zs - 1 / -l.z > 2.5 * ds) return 0;
            // Refine between the last point in front and this one.
            float a = prev, b = s;
            [loop] for (int j = 0; j < 6; j++) {
                float m = 0.5 * (a + b);
                float3 lm = to_eye(e, o + dir / m);
                float2 um;
                if (eye_uv(e, lm, um) && 1 / -lm.z <= 1 / scene_z(e, um)) b = m; else a = m;
            }
            eye_uv(e, to_eye(e, o + dir / b), uv);
            t = 1 / b;
            return 1;
        }
        prev = s;
    }
    // Nothing nearer than 6.7 m along the ray: read it as far away, unless
    // this eye sees something near in that direction (it is in the way).
    if (eye_uv(e, to_eye(e, o + dir * 1e4), uv) && scene_z(e, uv) < 0.9 / ds) return 0;
    return 2;
}
float4 cps(V i) : SV_Target {
    float4 ctan = k(0), cq = k(1), cpos = k(2), cpick = k(13);
    float2 p = saturate(i.uv);
    float3 dc = float3(lerp(ctan.x, ctan.y, p.x), lerp(ctan.z, ctan.w, p.y), -1);
    float3 dir = qrot(cq, dc);
    float wr = smoothstep(-0.05, 0.05, dc.x);
    float2 ul, ur;
    bool vl = eye_uv(0, qinv(k(3), dir), ul);
    bool vr = eye_uv(1, qinv(k(4), dir), ur);
    if (cpos.w > 0.5) {
        float2 hl, hr;
        float tl, tr;
        int ml = march(0, cpos.xyz, dir, hl, tl);
        int mr = march(1, cpos.xyz, dir, hr, tr);
        if (ml == 1 && mr == 1) {
            ul = hl; ur = hr; vl = true; vr = true;
            // The eyes disagree: one sees past an edge the other does not; the nearer hit wins.
            if (abs(tl - tr) > 0.1 * min(tl, tr)) wr = tr < tl ? 1 : 0;
        } else if (ml == 1) {
            ul = hl; vl = true; vr = false;
        } else if (mr == 1) {
            ur = hr; vr = true; vl = false;
        } else {
            vl = vl && ml != 0;
            vr = vr && mr != 0;
        }
    }
    if (cpick.x >= 0) {
        if (cpick.x < 0.5 && vl) wr = 0;
        else if (cpick.x > 0.5 && vr) wr = 1;
    }
    if (!vl && !vr) return float4(0, 0, 0, 1);
    if (!vl) wr = 1;
    if (!vr) wr = 0;
    float3 c = float3(0, 0, 0);
    if (wr < 1) c += (1 - wr) * eye_colour(0, ul).rgb;
    if (wr > 0) c += wr * eye_colour(1, ur).rgb;
    return float4(c, 1);
}

// Quad views (XR_VARJO_quad_views): one eye's focus view over its context
// view, at the field of view it was rendered for. K: fct / fft = the context
// and focus views' tangents (left, right, up, down), fq = the turn from the
// context eye's space to the focus eye's, fe.x = which half of `tex` holds
// this eye's focus view, fe.y = the soft edge's width (a fraction of the
// inset); then the projection layer's colour scale and bias.
float4 fps(V i) : SV_Target {
    float4 fct = k(0), fft = k(1), fq = k(2), fe = k(3);
    float2 p = saturate(i.uv);
    float3 d = qrot(fq, float3(lerp(fct.x, fct.y, p.x), lerp(fct.z, fct.w, p.y), -1));
    if (d.z > -1e-6) discard;
    float2 tn = d.xy / -d.z;
    float2 uv = float2((tn.x - fft.x) / (fft.y - fft.x), (fft.z - tn.y) / (fft.z - fft.w));
    if (any(uv < 0) || any(uv > 1)) discard;
    float2 m = min(uv, 1 - uv);
    float a = smoothstep(0, fe.y, min(m.x, m.y));
    uint w, h;
    tex.GetDimensions(w, h);
    float hw = w * 0.5;
    float2 t = clamp(uv, float2(0.5 / hw, 0.5 / h), float2(1 - 0.5 / hw, 1 - 0.5 / h));
    float4 c = tex.SampleLevel(smp, float2((fe.x + t.x) * 0.5, t.y), 0) * k(4) + k(5);
    return float4(c.rgb, a);
}

// Play-area boundary (bounded floor): four grid walls 2.5 m tall around the
// STAGE origin. K as a layer's: mvp, shape.xy = half width and half depth,
// shape2.xyz = the head. Each wall shows only near the head, fading out by
// 1.2 m away.
struct VG { float4 pos : SV_Position; float3 world : TEXCOORD0; };
VG gvs(uint id : SV_VertexID) {
    static const float2 c[4] = { float2(-1, -1), float2(1, -1), float2(1, 1), float2(-1, 1) };
    static const float2 tri[6] = { float2(0, 0), float2(1, 0), float2(1, 1), float2(0, 0), float2(1, 1), float2(0, 1) };
    float4 shape = k(4);
    uint wall = id / 6;
    float2 t = tri[id % 6];
    float2 xz = lerp(c[wall] * shape.xy, c[(wall + 1) % 4] * shape.xy, t.x);
    float3 p = float3(xz.x, t.y * 2.5, xz.y);
    VG o;
    o.pos = clip_of(p);
    o.world = p;
    return o;
}
float4 gps(VG i) : SV_Target {
    float fade = saturate((1.2 - distance(i.world, k(5).xyz)) / 0.8);
    float2 q = float2(i.world.x + i.world.z, i.world.y) / 0.25;
    float2 g = abs(frac(q - 0.5) - 0.5) / max(fwidth(q), 1e-4);
    float grid = 1 - saturate(min(g.x, g.y));
    return float4(0.35, 0.7, 1.0, fade * (0.12 + 0.88 * grid));
}

// Passthrough: the projection layer over the real world. K as the projection
// layer's (pb, psc, pbi): its colour scale and bias apply on the colour as
// read, its alpha inverted first. Out comes premultiplied colour and alpha,
// for an alpha-blend state (ONE, INV_SRC_ALPHA) or an additive one (ONE, ONE).
float4 pps(V i) : SV_Target {
    float4 pb = k(0);
    float4 c = tex.Sample(smp, i.uv);
    if (pb.y > 0.5) c.a = 1 - c.a;
    c = c * k(1) + k(2);
    float a = pb.x < 0.5 ? 1 : c.a;
    return float4(pb.x > 1.5 ? c.rgb * a : c.rgb, a);
}

// The real world behind a passthrough frame, for one eye. K: bq / bp = the
// eye's orientation and position (STAGE), bp.w = 1 for an sRGB target, bt =
// its tangents (left, right, up, down), room (room.x / room.y = half its
// width / depth, room.z = its height), cam. A room around the STAGE origin
// with a table and a door; or, where it covers, a head-locked camera picture
// (t5; cam.x = 1, cam.yz = tangents of half its fields of view, cam.w = 1:
// mirrored).
// Ray o + d t against a box: the entry (or exit, from inside) distance and normal.
bool box_hit(float3 o, float3 d, float3 lo, float3 hi, bool inside, out float t, out float3 n) {
    float3 inv = 1 / d;
    float3 t0 = (lo - o) * inv, t1 = (hi - o) * inv;
    float3 tn3 = min(t0, t1), tf3 = max(t0, t1);
    float tn = max(max(tn3.x, tn3.y), tn3.z), tf = min(min(tf3.x, tf3.y), tf3.z);
    n = float3(0, 0, 0);
    t = 0;
    if (tf < max(tn, 0)) return false;
    if (inside) {
        t = tf;
        if (tf == tf3.x) n = float3(-sign(d.x), 0, 0); else if (tf == tf3.y) n = float3(0, -sign(d.y), 0); else n = float3(0, 0, -sign(d.z));
    } else {
        if (tn <= 0) return false;
        t = tn;
        if (tn == tn3.x) n = float3(-sign(d.x), 0, 0); else if (tn == tn3.y) n = float3(0, -sign(d.y), 0); else n = float3(0, 0, -sign(d.z));
    }
    return true;
}
float grid_line(float2 q) {
    float2 g = abs(frac(q - 0.5) - 0.5) / max(fwidth(q), 1e-4);
    return 1 - saturate(min(g.x, g.y));
}
float3 room_colour(float3 o, float3 d) {
    float4 room = k(3);
    float hw = room.x, hd = room.y, ht = room.z;
    float t;
    float3 n;
    if (!box_hit(o, d, float3(-hw, 0, -hd), float3(hw, ht, hd), true, t, n)) return float3(0.18, 0.18, 0.18);
    float3 p = o + d * t;
    float3 c;
    if (n.y > 0.5) {
        // Floor: light wood, a 0.5 m grid of seams.
        c = float3(0.52, 0.47, 0.41) * (1 - 0.35 * grid_line(p.xz / 0.5));
    } else if (n.y < -0.5) {
        c = float3(0.84, 0.84, 0.82);
    } else {
        c = float3(0.73, 0.72, 0.69);
        if (p.y < 0.1) c = float3(0.55, 0.54, 0.52); // skirting
        // A door on the front wall (-Z), left of centre.
        float dx = p.x + hw * 0.5;
        if (n.z > 0.5 && abs(dx) < 0.5 && p.y < 2.1) {
            c = (abs(dx) > 0.45 || p.y > 2.05) ? float3(0.85, 0.84, 0.8) : float3(0.47, 0.36, 0.27);
            if (length(float2(dx - 0.36, p.y - 1.0)) < 0.03) c = float3(0.75, 0.72, 0.6);
        }
        // A picture on the left wall.
        if (n.x > 0.5 && abs(p.z + 0.2) < 0.45 && abs(p.y - 1.55) < 0.3) c = float3(0.38, 0.5, 0.55);
    }
    // A table at the front right.
    float tt;
    float3 tn;
    float3 tlo = float3(min(hw * 0.3, hw - 0.9), 0, -hd + 0.15);
    float3 thi = float3(min(tlo.x + 1.0, hw - 0.1), 0.74, -hd + 0.85);
    if (box_hit(o, d, tlo, thi, false, tt, tn) && tt < t) {
        t = tt;
        n = tn;
        p = o + d * t;
        c = n.y > 0.5 ? float3(0.55, 0.42, 0.3) : float3(0.4, 0.3, 0.22);
    }
    // Light from the ceiling's middle, a little shadow in the corners.
    float3 l = float3(0, ht - 0.05, 0) - p;
    float lit = n.y < -0.5 ? 0.9 : 0.6 + 0.4 * saturate(dot(n, normalize(l))) / (1 + 0.08 * dot(l, l));
    float edge = min(min(hw - abs(p.x), hd - abs(p.z)), min(p.y, ht - p.y));
    lit *= 0.82 + 0.18 * saturate(edge / 0.4);
    return c * lit;
}
float4 bps(V i) : SV_Target {
    float4 bq = k(0), bp = k(1), bt = k(2), cam = k(4);
    float2 uv = saturate(i.uv);
    float3 dl = float3(lerp(bt.x, bt.y, uv.x), lerp(bt.z, bt.w, uv.y), -1);
    float3 c;
    float2 cu = float2(0.5 + dl.x / (2 * cam.y), 0.5 - dl.y / (2 * cam.z));
    if (cam.w > 0.5) cu.x = 1 - cu.x;
    bool seen = cam.x > 0.5 && all(cu >= 0) && all(cu <= 1);
    if (seen) {
        c = camtex.SampleLevel(smp, cu, 0).rgb;
    } else {
        c = room_colour(bp.xyz, qrot(bq, dl));
        // Seen through cameras: a little grey, a little grain.
        float g = dot(c, float3(0.299, 0.587, 0.114));
        c = lerp(float3(g, g, g), c, 0.7);
        float2 px = floor(i.pos.xy);
        c += (frac(sin(dot(px, float2(12.9898, 78.233))) * 43758.5453) - 0.5) * 0.025;
        c = saturate(c);
        if (bp.w > 0.5) c = pow(c, 2.2);
    }
    return float4(c, 1);
}

// XR_KHR_visibility_mask: the hidden triangle mesh over one eye, dimmed.
// K: mtan = the eye's tangents (left, right, up, down) its viewport spans,
// then the triangles' corners (tangent x, y), three a triangle.
float4 mvs(uint id : SV_VertexID) : SV_Position {
    float4 mtan = k(0);
    float2 t = k(1 + id).xy;
    return float4(2 * (t.x - mtan.x) / (mtan.y - mtan.x) - 1, 2 * (t.y - mtan.w) / (mtan.z - mtan.w) - 1, 0, 1);
}
float4 mps(float4 pos : SV_Position) : SV_Target { return float4(0, 0, 0, 0.6); } // MASK_DIM

// Which way up the app's depth is (crate::depthwatch): one texel per cell of
// a G x G grid over each eye: x = luminance of the colour (t1), y = log of
// the distance (t2, t3). K: per eye its depth rectangle (x, y, w, h
// texels), then per eye its range (min, max, near, far), then grid.x = G.
float2 ps_watch(float4 p : SV_Position) : SV_Target {
    uint g = (uint)k(4).x;
    uint x = (uint)p.x, y = (uint)p.y;
    uint e = x / g;
    float2 uv = float2(((x % g) + 0.5) / g, (y + 0.5) / g);
    float3 c = tex.SampleLevel(smp, float2((e + uv.x) * 0.5, uv.y), 0).rgb;
    float4 r = e == 0 ? k(0) : k(1);
    int3 pix = int3(r.xy + uv * (r.zw - 1), 0);
    float d = e == 0 ? dep0.Load(pix) : dep1.Load(pix);
    return float2(dot(c, float3(0.299, 0.587, 0.114)), log(max(distance_of(d, e == 0 ? k(2) : k(3)), 1e-3)));
}
float4 vs_point(uint id : SV_VertexID) : SV_Position {
    float2 uv = float2((id << 1) & 2, id & 2);
    return float4(uv * float2(2, -2) + float2(-1, 1), 0, 1);
}
