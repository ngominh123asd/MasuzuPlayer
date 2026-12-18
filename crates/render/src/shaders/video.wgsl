struct VertexOutput {
  @builtin(position) position: vec4<f32>,
  @location(0) uv: vec2<f32>,
};

@group(0) @binding(0) var video_frame: texture_2d<f32>;
@group(0) @binding(1) var video_sampler: sampler;
@group(0) @binding(2) var<uniform> viewport: vec2<f32>;

@vertex
fn vs_main(@builtin(vertex_index) index: u32) -> VertexOutput {
  let positions = array<vec2<f32>, 3>(
    vec2<f32>(-1.0, -1.0),
    vec2<f32>(3.0, -1.0),
    vec2<f32>(-1.0, 3.0),
  );
  let position = positions[index];
  var output: VertexOutput;
  output.position = vec4<f32>(position, 0.0, 1.0);
  output.uv = vec2<f32>((position.x + 1.0) * 0.5, (1.0 - position.y) * 0.5);
  return output;
}

@fragment
fn fs_main(input: VertexOutput) -> @location(0) vec4<f32> {
  let source_size = vec2<f32>(textureDimensions(video_frame, 0));
  let source_aspect = source_size.x / source_size.y;
  let viewport_aspect = viewport.x / viewport.y;
  var uv = input.uv;
  if (viewport_aspect > source_aspect) {
    let fitted_width = source_aspect / viewport_aspect;
    uv.x = (uv.x - (1.0 - fitted_width) * 0.5) / fitted_width;
    if (uv.x < 0.0 || uv.x > 1.0) {
      return vec4<f32>(0.006, 0.009, 0.015, 1.0);
    }
  } else {
    let fitted_height = viewport_aspect / source_aspect;
    uv.y = (uv.y - (1.0 - fitted_height) * 0.5) / fitted_height;
    if (uv.y < 0.0 || uv.y > 1.0) {
      return vec4<f32>(0.006, 0.009, 0.015, 1.0);
    }
  }
  return vec4<f32>(textureSample(video_frame, video_sampler, uv).rgb, 1.0);
}
