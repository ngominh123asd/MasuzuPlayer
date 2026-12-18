#[derive(Debug, Clone, Copy, PartialEq)]
pub struct VideoViewport {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VideoSizing {
    Actual,
    Fit,
    Fill,
}

pub fn viewport(
    video_width: f32,
    video_height: f32,
    window_width: f32,
    window_height: f32,
    mode: VideoSizing,
) -> VideoViewport {
    if video_width <= 0.0 || video_height <= 0.0 || window_width <= 0.0 || window_height <= 0.0 {
        return VideoViewport {
            x: 0.0,
            y: 0.0,
            width: window_width.max(0.0),
            height: window_height.max(0.0),
        };
    }
    match mode {
        VideoSizing::Actual => VideoViewport {
            x: (window_width - video_width).max(0.0) / 2.0,
            y: (window_height - video_height).max(0.0) / 2.0,
            width: video_width.min(window_width),
            height: video_height.min(window_height),
        },
        VideoSizing::Fit => fit(
            video_width,
            video_height,
            window_width,
            window_height,
            false,
        ),
        VideoSizing::Fill => fit(video_width, video_height, window_width, window_height, true),
    }
}

fn fit(
    video_width: f32,
    video_height: f32,
    window_width: f32,
    window_height: f32,
    fill: bool,
) -> VideoViewport {
    let scale_x = window_width / video_width;
    let scale_y = window_height / video_height;
    let scale = if fill {
        scale_x.max(scale_y)
    } else {
        scale_x.min(scale_y)
    };
    let width = video_width * scale;
    let height = video_height * scale;
    VideoViewport {
        x: (window_width - width) / 2.0,
        y: (window_height - height) / 2.0,
        width,
        height,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn fit_preserves_aspect_ratio() {
        assert_eq!(
            viewport(1920.0, 1080.0, 640.0, 400.0, VideoSizing::Fit),
            VideoViewport {
                x: 0.0,
                y: 20.0,
                width: 640.0,
                height: 360.0
            }
        );
        let fill = viewport(1920.0, 1080.0, 640.0, 400.0, VideoSizing::Fill);
        assert!((fill.x + 35.55556).abs() < 0.001);
        assert_eq!(fill.y, 0.0);
        assert!((fill.width - 711.1111).abs() < 0.001);
        assert_eq!(fill.height, 400.0);
    }
}
