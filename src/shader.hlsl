// Direct3D 11 version of the original saver's Metal shader:
// one full-screen pass that looks every pixel up in a glyph atlas and adds a
// soft glow, then optionally turns it all into one phosphor color.

cbuffer Uniforms : register(b0) {
    float ox, oy;      // top-left corner of the grid, pixels
    float cw, ch;      // cell size, pixels
    float gw, gh;      // grid size, cells
    float rw, rh;      // canvas size, pixels
    float time;
    float glowAmount;
    float sx, sy;      // target's origin in the shared canvas, pixels
    float4 tint;       // rgb and 1 for one phosphor color, all 0 for the reef's own
};

Texture2D<float4> cells : register(t0);
Texture2D<float4> atlas : register(t1);
Texture2D<float4> glow : register(t2);
SamplerState lin : register(s0);

float4 vs_main(uint vid : SV_VertexID) : SV_Position {
    float2 p = float2(float((vid << 1) & 2), float(vid & 2));
    return float4(p * 2.0 - 1.0, 0.0, 1.0);
}

float4 ps_main(float4 pos : SV_Position) : SV_Target {
    float2 frag = pos.xy + float2(sx, sy);
    if (any(frag < 0.0) || any(frag >= float2(rw, rh))) {
        return float4(0.008, 0.012, 0.024, 1.0);
    }
    float2 uv = frag / float2(rw, rh);

    // deep water: a little lighter where the light comes in
    float3 col = lerp(float3(0.016, 0.026, 0.050), float3(0.004, 0.006, 0.012), smoothstep(0.0, 0.9, uv.y));
    float2 v = uv - float2(0.5, 0.42);
    col *= 1.0 - 0.55 * dot(v, v);

    float2 px = frag - float2(ox, oy);
    float2 cf = px / float2(cw, ch);
    float3 halo = glow.SampleLevel(lin, cf / float2(gw, gh), 0).rgb;
    col += halo * glowAmount;

    int2 ci = int2(floor(cf));
    if (ci.x >= 0 && ci.y >= 0 && ci.x < int(gw) && ci.y < int(gh)) {
        float4 c = cells.Load(int3(ci, 0));
        int gi = int(c.a * 255.0 + 0.5);
        if (gi > 0) {
            int2 lp = int2(floor(px)) - ci * int2(int(cw), int(ch));
            float a = atlas.Load(int3(gi * int(cw) + lp.x, lp.y, 0)).r;
            col = lerp(col, c.rgb, a);
        }
    }
    if (tint.a > 0.5) {
        // brightness from the reef's colors, lifted a little so the orange
        // reads well while the white stripes stay brighter; hue from the tint
        float l = dot(col, float3(0.2126, 0.7152, 0.0722));
        col = tint.rgb * pow(max(l, 0.0), 0.75);
    }
    return float4(col, 1.0);
}
