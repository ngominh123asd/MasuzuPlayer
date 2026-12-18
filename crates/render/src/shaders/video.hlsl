cbuffer ViewportCB : register(b0) {
  float2 viewport;
  float2 _pad;
};

Texture2D video_frame : register(t0);
SamplerState video_sampler : register(s0);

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

float4 fs_main(VertexOutput input) : SV_Target0 {
  uint tw, th;
  video_frame.GetDimensions(tw, th);
  float2 source_size = float2(tw, th);
  float source_aspect = source_size.x / max(source_size.y, 1.0);
  float viewport_aspect = viewport.x / max(viewport.y, 1.0);
  float2 uv = input.uv;
  if (viewport_aspect > source_aspect) {
    float fitted_width = source_aspect / viewport_aspect;
    uv.x = (uv.x - (1.0 - fitted_width) * 0.5) / fitted_width;
    if (uv.x < 0.0 || uv.x > 1.0) {
      return float4(0.006, 0.009, 0.015, 1.0);
    }
  } else {
    float fitted_height = viewport_aspect / source_aspect;
    uv.y = (uv.y - (1.0 - fitted_height) * 0.5) / fitted_height;
    if (uv.y < 0.0 || uv.y > 1.0) {
      return float4(0.006, 0.009, 0.015, 1.0);
    }
  }
  return float4(video_frame.SampleLevel(video_sampler, uv, 0.0).rgb, 1.0);
}
