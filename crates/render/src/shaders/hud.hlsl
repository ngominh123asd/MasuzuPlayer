cbuffer ViewportCB : register(b0) {
  float2 viewport;
  float2 _pad;
};

Texture2D backdrop : register(t0);
SamplerState backdrop_sampler : register(s0);

struct VertexInput {
  float2 position : TEXCOORD0;
  float2 p0       : TEXCOORD1;
  float2 p1       : TEXCOORD2;
  float4 color    : TEXCOORD3;
  float4 params   : TEXCOORD4;
};

struct VertexOutput {
  float4 position : SV_Position;
  float2 p0       : TEXCOORD0;
  float2 p1       : TEXCOORD1;
  float4 color    : TEXCOORD2;
  float4 params   : TEXCOORD3;
};

VertexOutput vs_main(VertexInput input) {
  VertexOutput output;
  output.position = float4(input.position, 0.0, 1.0);
  output.p0 = input.p0;
  output.p1 = input.p1;
  output.color = input.color;
  output.params = input.params;
  return output;
}

float sd_round_rect(float2 p, float2 b, float r) {
  float cr = min(r, min(b.x, b.y));
  float2 q = abs(p) - b + float2(cr, cr);
  return length(max(q, float2(0.0, 0.0))) + min(max(q.x, q.y), 0.0) - cr;
}

float sd_segment(float2 p, float2 a, float2 b) {
  float2 pa = p - a;
  float2 ba = b - a;
  float h = clamp(dot(pa, ba) / max(dot(ba, ba), 0.0001), 0.0, 1.0);
  return length(pa - ba * h);
}

float sd_triangle(float2 p, float2 p0, float2 p1, float2 p2) {
  float2 e0 = p1 - p0;
  float2 e1 = p2 - p1;
  float2 e2 = p0 - p2;
  float2 v0 = p - p0;
  float2 v1 = p - p1;
  float2 v2 = p - p2;
  float2 pq0 = v0 - e0 * clamp(dot(v0, e0) / max(dot(e0, e0), 0.0001), 0.0, 1.0);
  float2 pq1 = v1 - e1 * clamp(dot(v1, e1) / max(dot(e1, e1), 0.0001), 0.0, 1.0);
  float2 pq2 = v2 - e2 * clamp(dot(v2, e2) / max(dot(e2, e2), 0.0001), 0.0, 1.0);
  float s = sign(e0.x * e2.y - e0.y * e2.x);
  float2 d0 = float2(dot(pq0, pq0), s * (v0.x * e0.y - v0.y * e0.x));
  float2 d1 = float2(dot(pq1, pq1), s * (v1.x * e1.y - v1.y * e1.x));
  float2 d2 = float2(dot(pq2, pq2), s * (v2.x * e2.y - v2.y * e2.x));
  float2 d = min(min(d0, d1), d2);
  return -sqrt(d.x) * sign(d.y);
}

float sd_arc_right(float2 p, float radius, float half_angle) {
  float2 q = float2(p.x, abs(p.y));
  float2 sc = float2(cos(half_angle), sin(half_angle));
  if (sc.x * q.y > sc.y * q.x) {
    return length(q - sc * radius);
  }
  return abs(length(q) - radius);
}

float3 linear_to_srgb(float3 c) {
  return pow(max(c, float3(0.0, 0.0, 0.0)), float3(1.0 / 2.2, 1.0 / 2.2, 1.0 / 2.2));
}

float3 srgb_to_linear(float3 c) {
  return pow(max(c, float3(0.0, 0.0, 0.0)), float3(2.2, 2.2, 2.2));
}

float3 sample_frosted_backdrop(float2 screen_uv) {
  float2 d = float2(1.8 / max(viewport.x, 1.0), 1.8 / max(viewport.y, 1.0));
  float2 z = float2(0.0, 0.0);
  float2 o = float2(1.0, 1.0);
  float3 c0 = backdrop.SampleLevel(backdrop_sampler, clamp(screen_uv, z, o), 0.0).rgb;
  float3 c1 = backdrop.SampleLevel(backdrop_sampler, clamp(screen_uv + float2(d.x, d.y), z, o), 0.0).rgb;
  float3 c2 = backdrop.SampleLevel(backdrop_sampler, clamp(screen_uv + float2(-d.x, d.y), z, o), 0.0).rgb;
  float3 c3 = backdrop.SampleLevel(backdrop_sampler, clamp(screen_uv + float2(d.x, -d.y), z, o), 0.0).rgb;
  float3 c4 = backdrop.SampleLevel(backdrop_sampler, clamp(screen_uv + float2(-d.x, -d.y), z, o), 0.0).rgb;
  return c0 * 0.40 + (c1 + c2 + c3 + c4) * 0.15;
}

float4 fs_main(VertexOutput input) : SV_Target0 {
  int mode = (int)round(input.params.x);
  float2 pos = input.position.xy;

  if (mode == 7) {
    return input.color;
  }

  if (mode == 1) {
    float2 local = pos - input.p0;
    float radius = input.params.y;
    float rim_alpha = input.params.z;
    bool blur_enabled = input.params.w > 0.0;
    float panel_opacity = clamp(abs(input.params.w), 0.0, 1.0);
    float distance = sd_round_rect(local, input.p1, radius);
    float aa = max(fwidth(distance), 0.75);
    if (panel_opacity <= 0.001) {
      discard;
    }
    float coverage = 1.0 - smoothstep(-aa * 0.5, aa * 0.5, distance);
    if (coverage <= 0.001) {
      discard;
    }

    float2 screen_uv = pos / max(viewport, float2(1.0, 1.0));
    float3 tint_srgb = input.color.rgb;
    float tint_alpha = clamp(input.color.a, 0.0, 1.0);
    float3 panel_srgb = tint_srgb;
    if (blur_enabled) {
      float3 bg_linear = sample_frosted_backdrop(screen_uv);
      float3 bg_srgb = linear_to_srgb(bg_linear);
      float lum = dot(bg_srgb, float3(0.2126, 0.7152, 0.0722));
      bg_srgb = clamp(lerp(float3(lum, lum, lum), bg_srgb, 1.24), float3(0.0, 0.0, 0.0), float3(1.0, 1.0, 1.0));
      panel_srgb = lerp(bg_srgb, tint_srgb, tint_alpha);
    }

    if (rim_alpha > 0.001) {
      float inner_rim = 1.0 - smoothstep(0.0, 1.35, -distance);
      float top_weight = smoothstep(0.3, -1.0, local.y / max(input.p1.y, 1.0));
      float rim_strength = rim_alpha * (0.72 + 0.55 * top_weight);
      panel_srgb = min(panel_srgb + float3(rim_strength, rim_strength, rim_strength) * inner_rim, float3(1.0, 1.0, 1.0));
    }

    float3 final_linear = srgb_to_linear(panel_srgb);
    float out_alpha = blur_enabled ? (coverage * panel_opacity) : (coverage * panel_opacity * tint_alpha);
    return float4(final_linear, out_alpha);
  }

  if (mode == 6) {
    float2 local = pos - input.p0;
    float radius = input.params.y;
    float sigma = max(input.params.z, 1.0);
    float distance = sd_round_rect(local, input.p1, radius);
    float outside = max(distance, 0.0);
    float falloff = exp(-(outside * outside) / (2.0 * sigma * sigma));
    return float4(input.color.rgb, input.color.a * falloff);
  }

  float distance = 0.0;
  if (mode == 0) {
    distance = sd_round_rect(pos - input.p0, input.p1, input.params.y);
  } else if (mode == 2) {
    float2 local = pos - input.p0;
    float half_stroke = input.params.z * 0.5;
    float base_d = abs(sd_round_rect(local, input.p1, input.params.y)) - half_stroke;
    float top_gap = input.params.w;
    if (top_gap > 0.0 && local.y < 0.0) {
      distance = max(base_d, top_gap - abs(local.x));
    } else {
      distance = base_d;
    }
  } else if (mode == 3) {
    float dir = (input.params.z >= 0.0) ? 1.0 : -1.0;
    float2 local = float2((pos.x - input.p0.x) * dir, pos.y - input.p0.y);
    float r = input.params.y;
    float hw = max(input.p1.x - r, 0.5);
    float hh = max(input.p1.y - r, 0.5);
    float2 v0 = float2(-hw, -hh);
    float2 v1 = float2(-hw, hh);
    float2 v2 = float2(hw, 0.0);
    distance = sd_triangle(local, v0, v1, v2) - r;
  } else if (mode == 4) {
    distance = sd_segment(pos, input.p0, input.p1) - input.params.y;
  } else if (mode == 5) {
    distance = sd_arc_right(pos - input.p0, input.p1.x, input.p1.y) - input.params.y;
  }

  float grad = max(length(float2(ddx(distance), ddy(distance))), 0.65);
  float px_dist = distance / grad;
  float raw_cov = 1.0 - smoothstep(-0.68, 0.68, px_dist);
  if (raw_cov <= 0.001) {
    discard;
  }
  float coverage = (mode >= 2 && mode <= 5) ? pow(max(raw_cov, 0.0), 1.55) : raw_cov;
  return float4(input.color.rgb, input.color.a * coverage);
}
