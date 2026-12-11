//! Storyboard (sprite-sheet) parsing for the animated canvas background.

/// Parsed storyboard spec (`<template>|<w>#<h>#<count>#<cols>#<rows>#…`
/// per level): sprite-sheet geometry for the canvas animation.
pub(super) struct StoryboardSpec {
    pub(super) template: String,
    pub(super) level: usize,
    pub(super) width: u32,
    pub(super) height: u32,
    pub(super) count: u32,
    pub(super) cols: u32,
    pub(super) rows: u32,
}

pub(super) fn parse_storyboard_spec(spec: &str) -> Option<StoryboardSpec> {
    let mut parts = spec.split('|');
    let template = parts.next()?.to_string();
    let mut best: Option<StoryboardSpec> = None;
    for (level, seg) in parts.enumerate() {
        let nums: Vec<u32> = seg
            .split('#')
            .map(|s| s.trim().parse::<u32>().unwrap_or(0))
            .collect();
        if nums.len() < 5 {
            continue;
        }
        let (width, height, count, cols, rows) = (nums[0], nums[1], nums[2], nums[3], nums[4]);
        if width == 0 || height == 0 || cols == 0 || rows == 0 {
            continue;
        }
        let bigger = best
            .as_ref()
            .map(|b| width * height > b.width * b.height)
            .unwrap_or(true);
        if bigger {
            best = Some(StoryboardSpec {
                template: template.clone(),
                level,
                width,
                height,
                count,
                cols,
                rows,
            });
        }
    }
    best
}

pub(super) fn storyboard_sheet_url(sb: &StoryboardSpec, sheet: u32, padded: bool) -> String {
    let n = if padded {
        format!("{sheet:02}")
    } else {
        sheet.to_string()
    };
    sb.template
        .replace("$L", &sb.level.to_string())
        .replace("$N", &n)
}

/// Download storyboard sprite sheets and crop them into frames
/// (fallback canvas source when no video canvas resolved).
pub(super) fn storyboard_frames(
    client: &reqwest::blocking::Client,
    spec: &str,
) -> Vec<std::sync::Arc<image::DynamicImage>> {
    let Some(sb) = parse_storyboard_spec(spec) else {
        return Vec::new();
    };
    let mut frames: Vec<std::sync::Arc<image::DynamicImage>> = Vec::new();
    let mut sheet = 0u32;
    'sheets: while frames.len() < 48 {
        let mut got = false;
        for padded in [false, true] {
            let url = storyboard_sheet_url(&sb, sheet, padded);
            let Ok(resp) = client.get(&url).send() else {
                continue;
            };
            if !resp.status().is_success() {
                continue;
            }
            let Ok(bytes) = resp.bytes() else {
                continue;
            };
            let Ok(img) = image::load_from_memory(&bytes) else {
                continue;
            };
            for r in 0..sb.rows {
                for c in 0..sb.cols {
                    let x = c * sb.width;
                    let y = r * sb.height;
                    if x + sb.width > img.width() || y + sb.height > img.height() {
                        continue;
                    }
                    let cell = img.crop_imm(x, y, sb.width, sb.height).thumbnail(480, 480);
                    frames.push(std::sync::Arc::new(cell));
                    if frames.len() >= 48 {
                        break 'sheets;
                    }
                }
            }
            got = true;
            break;
        }
        if !got {
            break;
        }
        sheet += 1;
        if (frames.len() as u32) >= sb.count {
            break;
        }
    }
    frames
}
