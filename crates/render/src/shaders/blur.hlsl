cbuffer ViewportCB : register(b0) {
  float2 viewport;
  float2 _pad;
};

Texture2D source_tex : register(t0);
SamplerState source_sampler : register(s0);

struct VertexOutput {
  float4 position : SV_Position;
  float2 uv : TEXCOORD0;
};

VertexOutput vs_main(uint index : SV_VertexID) {
  float2 positions[3] = {
    float2(-1.0, -1.0),
    float2(3.0, -1.0),
    float2(-1.0, 3.0)
  };
  float2 position = positions[index];
  VertexOutput output;
  output.position = float4(position, 0.0, 1.0);
  output.uv = float2((position.x + 1.0) * 0.5, (1.0 - position.y) * 0.5);
  return output;
}

float3 sample_fitted_video(float2 screen_uv, float2 source_size) {
  float2 clamped_screen = clamp(screen_uv, float2(0.0, 0.0), float2(1.0, 1.0));
  float source_aspect = source_size.x / max(source_size.y, 1.0);
  float viewport_aspect = viewport.x / max(viewport.y, 1.0);
  float2 uv = clamped_screen;
  if (viewport_aspect > source_aspect) {
    float fitted_width = source_aspect / viewport_aspect;
    uv.x = (uv.x - (1.0 - fitted_width) * 0.5) / fitted_width;
    if (uv.x < 0.0 || uv.x > 1.0) {
      return float3(0.006, 0.009, 0.015);
    }
  } else {
    float fitted_height = viewport_aspect / source_aspect;
    uv.y = (uv.y - (1.0 - fitted_height) * 0.5) / fitted_height;
    if (uv.y < 0.0 || uv.y > 1.0) {
      return float3(0.006, 0.009, 0.015);
    }
  }
  return source_tex.SampleLevel(source_sampler, uv, 0.0).rgb;
}

float4 fs_blur_h(VertexOutput input) : SV_Target0 {
  uint tw, th;
  source_tex.GetDimensions(tw, th);
  float2 source_size = float2(tw, th);
  float step_x = 0.0046;
  static const float weights[7] = {
    0.156, 0.145, 0.118, 0.084, 0.052, 0.028, 0.013
  };
  float3 accum = sample_fitted_video(input.uv, source_size) * weights[0];
  float weight_sum = weights[0];
  [unroll]
  for (int i = 1; i < 7; i = i + 1) {
    float2 offset = float2((float)i * step_x, 0.0);
    float w = weights[i];
    accum += sample_fitted_video(input.uv + offset, source_size) * w;
    accum += sample_fitted_video(input.uv - offset, source_size) * w;
    weight_sum += 2.0 * w;
  }
  return float4(accum / weight_sum, 1.0);
}

float4 fs_blur_v(VertexOutput input) : SV_Target0 {
  float aspect = viewport.x / max(viewport.y, 1.0);
  float step_y = 0.0046 * aspect;
  static const float weights[7] = {
    0.156, 0.145, 0.118, 0.084, 0.052, 0.028, 0.013
  };
  float3 accum = source_tex.SampleLevel(source_sampler, input.uv, 0.0).rgb * weights[0];
  float weight_sum = weights[0];
  [unroll]
  for (int i = 1; i < 7; i = i + 1) {
    float2 offset = float2(0.0, (float)i * step_y);
    float w = weights[i];
    float2 uv_a = clamp(input.uv + offset, float2(0.0, 0.0), float2(1.0, 1.0));
    float2 uv_b = clamp(input.uv - offset, float2(0.0, 0.0), float2(1.0, 1.0));
    accum += source_tex.SampleLevel(source_sampler, uv_a, 0.0).rgb * w;
    accum += source_tex.SampleLevel(source_sampler, uv_b, 0.0).rgb * w;
    weight_sum += 2.0 * w;
  }
  return float4(accum / weight_sum, 1.0);
}
