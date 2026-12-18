struct VertexOutput {
  @builtin(position) position: vec4<f32>,
  @location(0) uv: vec2<f32>,
};

@group(0) @binding(0) var source_tex: texture_2d<f32>;
@group(0) @binding(1) var source_sampler: sampler;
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

fn sample_fitted_video(screen_uv: vec2<f32>, source_size: vec2<f32>) -> vec3<f32> {
  let clamped_screen = clamp(screen_uv, vec2<f32>(0.0), vec2<f32>(1.0));
  let source_aspect = source_size.x / max(source_size.y, 1.0);
  let viewport_aspect = viewport.x / max(viewport.y, 1.0);
  var uv = clamped_screen;
  if (viewport_aspect > source_aspect) {
    let fitted_width = source_aspect / viewport_aspect;
    uv.x = (uv.x - (1.0 - fitted_width) * 0.5) / fitted_width;
    if (uv.x < 0.0 || uv.x > 1.0) {
      return vec3<f32>(0.006, 0.009, 0.015);
    }
  } else {
    let fitted_height = viewport_aspect / source_aspect;
    uv.y = (uv.y - (1.0 - fitted_height) * 0.5) / fitted_height;
    if (uv.y < 0.0 || uv.y > 1.0) {
      return vec3<f32>(0.006, 0.009, 0.015);
    }
  }
  return textureSampleLevel(source_tex, source_sampler, uv, 0.0).rgb;
}

@fragment
fn fs_blur_h(input: VertexOutput) -> @location(0) vec4<f32> {
  let source_size = vec2<f32>(textureDimensions(source_tex, 0));
  // 13-tap Gaussian horizontal pass in screen UV space (~3.2% viewport radius).
  let step_x = 0.0046;
  let weights = array<f32, 7>(
    0.156, 0.145, 0.118, 0.084, 0.052, 0.028, 0.013
  );
  var accum = sample_fitted_video(input.uv, source_size) * weights[0];
  var weight_sum = weights[0];
  for (var i = 1; i < 7; i = i + 1) {
    let offset = vec2<f32>(f32(i) * step_x, 0.0);
    let w = weights[i];
    accum += sample_fitted_video(input.uv + offset, source_size) * w;
    accum += sample_fitted_video(input.uv - offset, source_size) * w;
    weight_sum += 2.0 * w;
  }
  return vec4<f32>(accum / weight_sum, 1.0);
}

@fragment
fn fs_blur_v(input: VertexOutput) -> @location(0) vec4<f32> {
  let aspect = viewport.x / max(viewport.y, 1.0);
  // Scale vertical step by aspect so the blur kernel is circular in screen pixels.
  let step_y = 0.0046 * aspect;
  let weights = array<f32, 7>(
    0.156, 0.145, 0.118, 0.084, 0.052, 0.028, 0.013
  );
  var accum = textureSampleLevel(source_tex, source_sampler, input.uv, 0.0).rgb * weights[0];
  var weight_sum = weights[0];
  for (var i = 1; i < 7; i = i + 1) {
    let offset = vec2<f32>(0.0, f32(i) * step_y);
    let w = weights[i];
    let uv_a = clamp(input.uv + offset, vec2<f32>(0.0), vec2<f32>(1.0));
    let uv_b = clamp(input.uv - offset, vec2<f32>(0.0), vec2<f32>(1.0));
    accum += textureSampleLevel(source_tex, source_sampler, uv_a, 0.0).rgb * w;
    accum += textureSampleLevel(source_tex, source_sampler, uv_b, 0.0).rgb * w;
    weight_sum += 2.0 * w;
  }
  return vec4<f32>(accum / weight_sum, 1.0);
}
