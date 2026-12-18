struct Glass {
  center: vec2<f32>, half_size: vec2<f32>, radius: f32, edge_width: f32,
  refraction: f32, specular: f32, saturation: f32, tint: vec4<f32>,
  light_dir: vec2<f32>, cursor: vec2<f32>, px_to_uv: vec2<f32>,
};
@group(0) @binding(0) var<uniform> glass: Glass;
@group(0) @binding(1) var backdrop_sharp: texture_2d<f32>;
@group(0) @binding(2) var backdrop_blur: texture_2d<f32>;
@group(0) @binding(3) var samp: sampler;

fn sd_round_rect(p: vec2<f32>, b: vec2<f32>, r: f32) -> f32 {
  let q = abs(p) - b + vec2<f32>(r);
  return length(max(q, vec2<f32>(0.0))) + min(max(q.x, q.y), 0.0) - r;
}

@fragment
fn fs(@builtin(position) position: vec4<f32>) -> @location(0) vec4<f32> {
  let p = position.xy - glass.center;
  let distance = sd_round_rect(p, glass.half_size, glass.radius);
  let coverage = 1.0 - smoothstep(-0.5, 0.5, distance);
  if (coverage <= 0.0) { discard; }
  let edge = clamp(-distance / max(glass.edge_width, 0.001), 0.0, 1.0);
  let offset = normalize(p) * glass.refraction * pow(1.0 - edge, 2.0) * glass.px_to_uv;
  var color = mix(textureSample(backdrop_sharp, samp, position.xy * glass.px_to_uv - offset).rgb,
                  textureSample(backdrop_blur, samp, position.xy * glass.px_to_uv - offset).rgb, 0.85);
  let luminance = dot(color, vec3<f32>(0.2126, 0.7152, 0.0722));
  color = mix(vec3<f32>(luminance), color, glass.saturation);
  color = mix(color, glass.tint.rgb, glass.tint.a);
  return vec4<f32>(color, 1.0) * coverage;
}
