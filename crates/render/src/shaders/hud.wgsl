@group(0) @binding(0) var backdrop: texture_2d<f32>;
@group(0) @binding(1) var backdrop_sampler: sampler;
@group(0) @binding(2) var<uniform> viewport: vec2<f32>;

struct VertexInput {
  @location(0) position: vec2<f32>,
  @location(1) p0: vec2<f32>,
  @location(2) p1: vec2<f32>,
  @location(3) color: vec4<f32>,
  @location(4) params: vec4<f32>,
};

struct VertexOutput {
  @builtin(position) position: vec4<f32>,
  @location(0) p0: vec2<f32>,
  @location(1) p1: vec2<f32>,
  @location(2) color: vec4<f32>,
  @location(3) params: vec4<f32>,
};

@vertex
fn vs_main(input: VertexInput) -> VertexOutput {
  var output: VertexOutput;
  output.position = vec4<f32>(input.position, 0.0, 1.0);
  output.p0 = input.p0;
  output.p1 = input.p1;
  output.color = input.color;
  output.params = input.params;
  return output;
}

fn sd_round_rect(p: vec2<f32>, b: vec2<f32>, r: f32) -> f32 {
  let cr = min(r, min(b.x, b.y));
  let q = abs(p) - b + vec2<f32>(cr);
  return length(max(q, vec2<f32>(0.0))) + min(max(q.x, q.y), 0.0) - cr;
}

fn sd_segment(p: vec2<f32>, a: vec2<f32>, b: vec2<f32>) -> f32 {
  let pa = p - a;
  let ba = b - a;
  let h = clamp(dot(pa, ba) / max(dot(ba, ba), 0.0001), 0.0, 1.0);
  return length(pa - ba * h);
}

fn sd_triangle(p: vec2<f32>, p0: vec2<f32>, p1: vec2<f32>, p2: vec2<f32>) -> f32 {
  let e0 = p1 - p0;
  let e1 = p2 - p1;
  let e2 = p0 - p2;
  let v0 = p - p0;
  let v1 = p - p1;
  let v2 = p - p2;
  let pq0 = v0 - e0 * clamp(dot(v0, e0) / max(dot(e0, e0), 0.0001), 0.0, 1.0);
  let pq1 = v1 - e1 * clamp(dot(v1, e1) / max(dot(e1, e1), 0.0001), 0.0, 1.0);
  let pq2 = v2 - e2 * clamp(dot(v2, e2) / max(dot(e2, e2), 0.0001), 0.0, 1.0);
  let s = sign(e0.x * e2.y - e0.y * e2.x);
  let d0 = vec2<f32>(dot(pq0, pq0), s * (v0.x * e0.y - v0.y * e0.x));
  let d1 = vec2<f32>(dot(pq1, pq1), s * (v1.x * e1.y - v1.y * e1.x));
  let d2 = vec2<f32>(dot(pq2, pq2), s * (v2.x * e2.y - v2.y * e2.x));
  let d = min(min(d0, d1), d2);
  return -sqrt(d.x) * sign(d.y);
}

fn sd_arc_right(p: vec2<f32>, radius: f32, half_angle: f32) -> f32 {
  let q = vec2<f32>(p.x, abs(p.y));
  let sc = vec2<f32>(cos(half_angle), sin(half_angle));
  if (sc.x * q.y > sc.y * q.x) {
    return length(q - sc * radius);
  }
  return abs(length(q) - radius);
}

fn linear_to_srgb(c: vec3<f32>) -> vec3<f32> {
  return pow(max(c, vec3<f32>(0.0)), vec3<f32>(1.0 / 2.2));
}

fn srgb_to_linear(c: vec3<f32>) -> vec3<f32> {
  return pow(max(c, vec3<f32>(0.0)), vec3<f32>(2.2));
}

fn sample_frosted_backdrop(screen_uv: vec2<f32>) -> vec3<f32> {
  // Subtle 5-tap softening on top of the pre-blurred backdrop texture removes
  // any residual texel stepping on high-DPI displays.
  let d = vec2<f32>(1.8 / max(viewport.x, 1.0), 1.8 / max(viewport.y, 1.0));
  let c0 = textureSampleLevel(backdrop, backdrop_sampler, clamp(screen_uv, vec2<f32>(0.0), vec2<f32>(1.0)), 0.0).rgb;
  let c1 = textureSampleLevel(backdrop, backdrop_sampler, clamp(screen_uv + vec2<f32>(d.x, d.y), vec2<f32>(0.0), vec2<f32>(1.0)), 0.0).rgb;
  let c2 = textureSampleLevel(backdrop, backdrop_sampler, clamp(screen_uv + vec2<f32>(-d.x, d.y), vec2<f32>(0.0), vec2<f32>(1.0)), 0.0).rgb;
  let c3 = textureSampleLevel(backdrop, backdrop_sampler, clamp(screen_uv + vec2<f32>(d.x, -d.y), vec2<f32>(0.0), vec2<f32>(1.0)), 0.0).rgb;
  let c4 = textureSampleLevel(backdrop, backdrop_sampler, clamp(screen_uv + vec2<f32>(-d.x, -d.y), vec2<f32>(0.0), vec2<f32>(1.0)), 0.0).rgb;
  return c0 * 0.40 + (c1 + c2 + c3 + c4) * 0.15;
}

@fragment
fn fs_main(input: VertexOutput) -> @location(0) vec4<f32> {
  let mode = i32(round(input.params.x));
  let pos = input.position.xy;

  // Mode 7: Solid flat primitive.
  if (mode == 7) {
    return input.color;
  }

  // Mode 1: macOS Dark Vibrant Frosted Glass Panel (HUD capsule & Title Bar).
  // params.w encodes both blur mode (sign: >0 frosted blur, <0 solid L3) and
  // smooth Apple fade opacity (magnitude in [0, 1]).
  if (mode == 1) {
    let local = pos - input.p0;
    let radius = input.params.y;
    let rim_alpha = input.params.z;
    let blur_enabled = input.params.w > 0.0;
    let panel_opacity = clamp(abs(input.params.w), 0.0, 1.0);
    if (panel_opacity <= 0.001) {
      discard;
    }
    let distance = sd_round_rect(local, input.p1, radius);
    let aa = max(fwidth(distance), 0.75);
    let coverage = 1.0 - smoothstep(-aa * 0.5, aa * 0.5, distance);
    if (coverage <= 0.001) {
      discard;
    }

    let screen_uv = pos / max(viewport, vec2<f32>(1.0));
    let tint_srgb = input.color.rgb;
    let tint_alpha = clamp(input.color.a, 0.0, 1.0);
    var panel_srgb = tint_srgb;
    if (blur_enabled) {
      let bg_linear = sample_frosted_backdrop(screen_uv);
      var bg_srgb = linear_to_srgb(bg_linear);
      // macOS dark vibrancy gently enriches underlying hues before tinting.
      let lum = dot(bg_srgb, vec3<f32>(0.2126, 0.7152, 0.0722));
      bg_srgb = clamp(mix(vec3<f32>(lum), bg_srgb, 1.24), vec3<f32>(0.0), vec3<f32>(1.0));
      panel_srgb = mix(bg_srgb, tint_srgb, tint_alpha);
    }

    if (rim_alpha > 0.001) {
      // Crisp 1px macOS glass inner rim, subtly brighter along the top bevel.
      let inner_rim = 1.0 - smoothstep(0.0, 1.35, -distance);
      let top_weight = smoothstep(0.3, -1.0, local.y / max(input.p1.y, 1.0));
      let rim_strength = rim_alpha * (0.72 + 0.55 * top_weight);
      panel_srgb = min(panel_srgb + vec3<f32>(rim_strength) * inner_rim, vec3<f32>(1.0));
    }

    let final_linear = srgb_to_linear(panel_srgb);
    let out_alpha = select(coverage * panel_opacity * tint_alpha, coverage * panel_opacity, blur_enabled);
    return vec4<f32>(final_linear, out_alpha);
  }

  // Mode 6: Soft Rounded-Rect Drop Shadow.
  if (mode == 6) {
    let local = pos - input.p0;
    let radius = input.params.y;
    let sigma = max(input.params.z, 1.0);
    let distance = sd_round_rect(local, input.p1, radius);
    let outside = max(distance, 0.0);
    let falloff = exp(-(outside * outside) / (2.0 * sigma * sigma));
    return vec4<f32>(input.color.rgb, input.color.a * falloff);
  }

  var distance = 0.0;
  if (mode == 0) {
    // Filled Rounded Rect / Circle.
    distance = sd_round_rect(pos - input.p0, input.p1, input.params.y);
  } else if (mode == 2) {
    // Stroked Rounded Rect, with optional top-center gap cutout (params.w).
    let local = pos - input.p0;
    let half_stroke = input.params.z * 0.5;
    let base_d = abs(sd_round_rect(local, input.p1, input.params.y)) - half_stroke;
    let top_gap = input.params.w;
    if (top_gap > 0.0 && local.y < 0.0) {
      distance = max(base_d, top_gap - abs(local.x));
    } else {
      distance = base_d;
    }
  } else if (mode == 3) {
    // Antialiased Rounded Isosceles Triangle (pointing right if dir > 0, left if dir < 0).
    let dir = select(-1.0, 1.0, input.params.z >= 0.0);
    let local = vec2<f32>((pos.x - input.p0.x) * dir, pos.y - input.p0.y);
    let r = input.params.y;
    let hw = max(input.p1.x - r, 0.5);
    let hh = max(input.p1.y - r, 0.5);
    let v0 = vec2<f32>(-hw, -hh);
    let v1 = vec2<f32>(-hw, hh);
    let v2 = vec2<f32>(hw, 0.0);
    distance = sd_triangle(local, v0, v1, v2) - r;
  } else if (mode == 4) {
    // Antialiased Round-Capped Segment.
    distance = sd_segment(pos, input.p0, input.p1) - input.params.y;
  } else if (mode == 5) {
    // Antialiased Round-Capped Circular Arc centered on +X axis.
    distance = sd_arc_right(pos - input.p0, input.p1.x, input.p1.y) - input.params.y;
  }

  // Proper Nyquist-filtered Euclidean antialiasing + sRGB perceptual coverage
  // curve prevents bright-on-dark stairsteps on thin curves & speaker waves.
  let grad = max(length(vec2<f32>(dpdx(distance), dpdy(distance))), 0.65);
  let px_dist = distance / grad;
  let raw_cov = 1.0 - smoothstep(-0.68, 0.68, px_dist);
  if (raw_cov <= 0.001) {
    discard;
  }
  let coverage = select(raw_cov, pow(raw_cov, 1.55), mode >= 2 && mode <= 5);
  return vec4<f32>(input.color.rgb, input.color.a * coverage);
}
