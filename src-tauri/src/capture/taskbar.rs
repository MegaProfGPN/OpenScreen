use crate::models::WindowRect;
use crate::win32_apps::TaskbarAppButton;
use std::time::{Duration, Instant};

#[derive(Debug)]
pub struct TaskbarButtonCache {
    shared: std::sync::Arc<std::sync::Mutex<TaskbarCacheInner>>,
}

#[derive(Debug, Default)]
struct TaskbarCacheInner {
    last_scan: Option<Instant>,
    refreshing: bool,
    buttons: Vec<TaskbarAppButton>,
}

impl Default for TaskbarButtonCache {
    fn default() -> Self {
        Self {
            shared: std::sync::Arc::new(std::sync::Mutex::new(TaskbarCacheInner::default())),
        }
    }
}

impl TaskbarButtonCache {
    /// Immediately returns the latest cached taskbar buttons in <0.01ms (never blocks!).
    /// If the cache is stale (>= 2000ms) and no refresh is already in flight, spawns a
    /// background thread to refresh UIA asynchronously.
    pub fn get_or_refresh(&mut self, any_active: bool) -> Vec<TaskbarAppButton> {
        if !any_active {
            return Vec::new();
        }
        let (buttons, should_spawn) = {
            let mut inner = self.shared.lock().unwrap_or_else(|e| e.into_inner());
            let stale = inner
                .last_scan
                .is_none_or(|t| t.elapsed() >= Duration::from_millis(2000));
            let spawn = stale && !inner.refreshing;
            if spawn {
                inner.refreshing = true;
            }
            (inner.buttons.clone(), spawn)
        };

        if should_spawn {
            let shared = std::sync::Arc::clone(&self.shared);
            std::thread::spawn(move || {
                struct ResetRefreshing(std::sync::Arc<std::sync::Mutex<TaskbarCacheInner>>);
                impl Drop for ResetRefreshing {
                    fn drop(&mut self) {
                        let mut inner = self.0.lock().unwrap_or_else(|e| e.into_inner());
                        inner.refreshing = false;
                        if std::thread::panicking() {
                            // Apply normal 2s backoff so a persistently panicking UIA call cannot
                            // spawn a new OS thread on every capture frame.
                            inner.last_scan = Some(Instant::now());
                        }
                    }
                }
                let _reset = ResetRefreshing(std::sync::Arc::clone(&shared));
                let fresh = crate::win32_apps::enumerate_taskbar_app_buttons();
                let mut inner = shared.lock().unwrap_or_else(|e| e.into_inner());
                inner.buttons = fresh;
                inner.last_scan = Some(Instant::now());
            });
        }

        buttons
    }
}

/// Hides protected taskbar icons and smoothly compacts the remaining visible icons along the
/// taskbar's actual axis (supports single-row horizontal, multi-row horizontal, and vertical).
pub fn compact_taskbar_icons(
    rgba: &mut [u8],
    width: u32,
    height: u32,
    buttons: &[(WindowRect, bool)],
    taskbar_rect: Option<WindowRect>,
) {
    if !buttons.iter().any(|&(_, hidden)| hidden) {
        return;
    }
    let expected_len = (width as usize)
        .saturating_mul(height as usize)
        .saturating_mul(4);
    if width == 0 || height == 0 || rgba.len() < expected_len {
        return;
    }

    let tb_valid = taskbar_rect.filter(WindowRect::is_valid);
    let is_vertical = tb_valid.is_some_and(|tb| tb.height > tb.width);
    if is_vertical {
        compact_taskbar_icons_vertical(rgba, width, height, buttons, tb_valid);
    } else {
        compact_taskbar_icons_horizontal(rgba, width, height, buttons, tb_valid);
    }
}

fn compact_taskbar_icons_horizontal(
    rgba: &mut [u8],
    width: u32,
    height: u32,
    buttons: &[(WindowRect, bool)],
    tb_valid: Option<WindowRect>,
) {
    let fw = width as i32;
    let fh = height as i32;
    let stride = width as usize;

    // Group buttons into horizontal row bands first so multi-row taskbars compact each row independently.
    let mut valid_buttons: Vec<(WindowRect, bool)> = buttons
        .iter()
        .copied()
        .filter(|(r, _)| r.is_valid())
        .collect();
    valid_buttons.sort_by_key(|(r, _)| (r.y, r.x));

    let mut row_bands: Vec<Vec<(WindowRect, bool)>> = Vec::new();
    for item in valid_buttons {
        let (rect, _) = item;
        let cy = rect.y + rect.height / 2;
        if let Some(band) = row_bands.iter_mut().find(|band| {
            let y0 = band.iter().map(|(r, _)| r.y).min().unwrap_or(0);
            let y1 = band.iter().map(|(r, _)| r.y + r.height).max().unwrap_or(0);
            cy >= y0 && cy <= y1
        }) {
            band.push(item);
        } else {
            row_bands.push(vec![item]);
        }
    }
    let is_multi_row = row_bands.len() > 1;

    for mut band in row_bands {
        if !band.iter().any(|&(_, hidden)| hidden) {
            continue;
        }
        band.sort_by_key(|(r, _)| r.x);

        // Partition sorted row buttons into contiguous horizontal clusters (gap <= 24px)
        let mut clusters: Vec<Vec<(WindowRect, bool)>> = Vec::new();
        for (rect, hidden) in band {
            let join_prev = clusters
                .last()
                .and_then(|c| c.last())
                .is_some_and(|(p, _)| rect.x - (p.x + p.width) <= 24);
            if join_prev {
                if let Some(last) = clusters.last_mut() {
                    last.push((rect, hidden));
                }
            } else {
                clusters.push(vec![(rect, hidden)]);
            }
        }

        for cluster in clusters {
            if !cluster.iter().any(|&(_, hidden)| hidden) {
                continue;
            }

            let cx0 = cluster
                .iter()
                .map(|(r, _)| r.x)
                .min()
                .unwrap_or(0)
                .clamp(0, fw) as usize;
            let cx1 = cluster
                .iter()
                .map(|(r, _)| r.x + r.width)
                .max()
                .unwrap_or(0)
                .clamp(0, fw) as usize;
            if cx1 <= cx0 {
                continue;
            }

            let (tb_y0, tb_y1) = if !is_multi_row {
                match tb_valid {
                    Some(tb) => (
                        tb.y.clamp(0, fh) as usize,
                        (tb.y + tb.height).clamp(0, fh) as usize,
                    ),
                    None => (
                        cluster
                            .iter()
                            .map(|(r, _)| r.y)
                            .min()
                            .unwrap_or(0)
                            .clamp(0, fh) as usize,
                        cluster
                            .iter()
                            .map(|(r, _)| r.y + r.height)
                            .max()
                            .unwrap_or(0)
                            .clamp(0, fh) as usize,
                    ),
                }
            } else {
                (
                    cluster
                        .iter()
                        .map(|(r, _)| r.y)
                        .min()
                        .unwrap_or(0)
                        .clamp(0, fh) as usize,
                    cluster
                        .iter()
                        .map(|(r, _)| r.y + r.height)
                        .max()
                        .unwrap_or(0)
                        .clamp(0, fh) as usize,
                )
            };
            let fill_y0 = if is_multi_row {
                tb_y0
            } else {
                (tb_y0 + 1).min(tb_y1)
            };
            let band_h = tb_y1.saturating_sub(fill_y0);
            let cluster_w = cx1 - cx0;
            if band_h == 0 || cluster_w == 0 {
                continue;
            }

            let mut scratch = vec![0u8; cluster_w * band_h * 4];
            for row in 0..band_h {
                let src_start = ((fill_y0 + row) * stride + cx0) * 4;
                let dst_start = row * cluster_w * 4;
                scratch[dst_start..dst_start + cluster_w * 4]
                    .copy_from_slice(&rgba[src_start..src_start + cluster_w * 4]);
            }

            let max_x = width.saturating_sub(1) as usize;
            let mid_y = (fill_y0 + band_h / 2).min(height.saturating_sub(1) as usize);
            let top_y = fill_y0.min(height.saturating_sub(1) as usize);
            let sample_pts = [
                (cx0.saturating_sub(3), mid_y),
                (cx0.saturating_sub(8), top_y),
                (cx0.saturating_sub(14), mid_y),
                ((cx1 + 2).min(max_x), mid_y),
                ((cx1 + 7).min(max_x), top_y),
                ((cx1 + 13).min(max_x), mid_y),
            ];
            let bg = sample_median_bg(rgba, stride, &sample_pts);

            for y in fill_y0..tb_y1 {
                for x in cx0..cx1 {
                    let idx = (y * stride + x) * 4;
                    rgba[idx..idx + 4].copy_from_slice(&bg);
                }
            }

            let kept: Vec<WindowRect> = cluster
                .iter()
                .filter_map(|&(r, hidden)| (!hidden).then_some(r))
                .collect();
            if kept.is_empty() {
                continue;
            }

            let mut gaps: Vec<usize> = cluster
                .windows(2)
                .filter_map(|w| {
                    let g = w[1].0.x - (w[0].0.x + w[0].0.width);
                    (g >= 0).then_some((g as usize).min(12))
                })
                .collect();
            let std_gap = if gaps.is_empty() {
                0
            } else {
                gaps.sort_unstable();
                gaps[gaps.len() / 2]
            };

            let kept_widths: Vec<usize> = kept
                .iter()
                .map(|r| {
                    let bx0 = r.x.clamp(0, fw) as usize;
                    let bx1 = (r.x + r.width).clamp(0, fw) as usize;
                    bx1.saturating_sub(bx0)
                })
                .collect();
            let compacted_w: usize =
                kept_widths.iter().sum::<usize>() + std_gap * kept.len().saturating_sub(1);

            let is_left_aligned = tb_valid.is_some_and(|tb| {
                let tb_x = tb.x.max(0) as usize;
                let tb_w = tb.width.max(1) as usize;
                cx0 < tb_x + tb_w / 8
            });

            let mut dst_x = if is_left_aligned {
                cx0
            } else {
                cx0 + cluster_w.saturating_sub(compacted_w) / 2
            };

            for (btn, bw) in kept.iter().zip(kept_widths.iter().copied()) {
                if bw == 0 {
                    continue;
                }
                let src_rel_x = (btn.x.clamp(0, fw) as usize).saturating_sub(cx0);
                let copy_w = bw
                    .min(cluster_w.saturating_sub(src_rel_x))
                    .min((width as usize).saturating_sub(dst_x));
                if copy_w == 0 {
                    break;
                }
                for row in 0..band_h {
                    let s_off = (row * cluster_w + src_rel_x) * 4;
                    let d_off = ((fill_y0 + row) * stride + dst_x) * 4;
                    rgba[d_off..d_off + copy_w * 4]
                        .copy_from_slice(&scratch[s_off..s_off + copy_w * 4]);
                }
                dst_x = dst_x.saturating_add(bw + std_gap);
            }
        }
    }
}

fn compact_taskbar_icons_vertical(
    rgba: &mut [u8],
    width: u32,
    height: u32,
    buttons: &[(WindowRect, bool)],
    tb_valid: Option<WindowRect>,
) {
    let fw = width as i32;
    let fh = height as i32;
    let stride = width as usize;

    // Group buttons into vertical column bands first so multi-column vertical taskbars compact
    // each column independently without overwriting adjacent columns.
    let mut valid_buttons: Vec<(WindowRect, bool)> = buttons
        .iter()
        .copied()
        .filter(|(r, _)| r.is_valid())
        .collect();
    valid_buttons.sort_by_key(|(r, _)| (r.x, r.y));

    let mut col_bands: Vec<Vec<(WindowRect, bool)>> = Vec::new();
    for item in valid_buttons {
        let (rect, _) = item;
        let cx = rect.x + rect.width / 2;
        if let Some(band) = col_bands.iter_mut().find(|band| {
            let x0 = band.iter().map(|(r, _)| r.x).min().unwrap_or(0);
            let x1 = band.iter().map(|(r, _)| r.x + r.width).max().unwrap_or(0);
            cx >= x0 && cx <= x1
        }) {
            band.push(item);
        } else {
            col_bands.push(vec![item]);
        }
    }
    let is_multi_col = col_bands.len() > 1;

    for mut band in col_bands {
        if !band.iter().any(|&(_, hidden)| hidden) {
            continue;
        }
        band.sort_by_key(|(r, _)| r.y);

        // Partition sorted column buttons into contiguous vertical clusters (gap <= 24px)
        let mut clusters: Vec<Vec<(WindowRect, bool)>> = Vec::new();
        for (rect, hidden) in band {
            let join_prev = clusters
                .last()
                .and_then(|c| c.last())
                .is_some_and(|(p, _)| rect.y - (p.y + p.height) <= 24);
            if join_prev {
                if let Some(last) = clusters.last_mut() {
                    last.push((rect, hidden));
                }
            } else {
                clusters.push(vec![(rect, hidden)]);
            }
        }

        for cluster in clusters {
            if !cluster.iter().any(|&(_, hidden)| hidden) {
                continue;
            }
            let cy0 = cluster
                .iter()
                .map(|(r, _)| r.y)
                .min()
                .unwrap_or(0)
                .clamp(0, fh) as usize;
            let cy1 = cluster
                .iter()
                .map(|(r, _)| r.y + r.height)
                .max()
                .unwrap_or(0)
                .clamp(0, fh) as usize;
            if cy1 <= cy0 {
                continue;
            }

            let (tb_x0, tb_x1) = if !is_multi_col {
                match tb_valid {
                    Some(tb) => (
                        tb.x.clamp(0, fw) as usize,
                        (tb.x + tb.width).clamp(0, fw) as usize,
                    ),
                    None => (
                        cluster
                            .iter()
                            .map(|(r, _)| r.x)
                            .min()
                            .unwrap_or(0)
                            .clamp(0, fw) as usize,
                        cluster
                            .iter()
                            .map(|(r, _)| r.x + r.width)
                            .max()
                            .unwrap_or(0)
                            .clamp(0, fw) as usize,
                    ),
                }
            } else {
                (
                    cluster
                        .iter()
                        .map(|(r, _)| r.x)
                        .min()
                        .unwrap_or(0)
                        .clamp(0, fw) as usize,
                    cluster
                        .iter()
                        .map(|(r, _)| r.x + r.width)
                        .max()
                        .unwrap_or(0)
                        .clamp(0, fw) as usize,
                )
            };
            let band_w = tb_x1.saturating_sub(tb_x0);
            let cluster_h = cy1 - cy0;
            if band_w == 0 || cluster_h == 0 {
                continue;
            }

            let mut scratch = vec![0u8; band_w * cluster_h * 4];
            for row in 0..cluster_h {
                let src_start = ((cy0 + row) * stride + tb_x0) * 4;
                let dst_start = row * band_w * 4;
                scratch[dst_start..dst_start + band_w * 4]
                    .copy_from_slice(&rgba[src_start..src_start + band_w * 4]);
            }

            let max_y = height.saturating_sub(1) as usize;
            let mid_x = (tb_x0 + band_w / 2).min(width.saturating_sub(1) as usize);
            let left_x = tb_x0.min(width.saturating_sub(1) as usize);
            let sample_pts = [
                (mid_x, cy0.saturating_sub(3)),
                (left_x, cy0.saturating_sub(8)),
                (mid_x, cy0.saturating_sub(14)),
                (mid_x, (cy1 + 2).min(max_y)),
                (left_x, (cy1 + 7).min(max_y)),
                (mid_x, (cy1 + 13).min(max_y)),
            ];
            let bg = sample_median_bg(rgba, stride, &sample_pts);

            for y in cy0..cy1 {
                for x in tb_x0..tb_x1 {
                    let idx = (y * stride + x) * 4;
                    rgba[idx..idx + 4].copy_from_slice(&bg);
                }
            }

            let kept: Vec<WindowRect> = cluster
                .iter()
                .filter_map(|&(r, hidden)| (!hidden).then_some(r))
                .collect();
            if kept.is_empty() {
                continue;
            }

            let mut gaps: Vec<usize> = cluster
                .windows(2)
                .filter_map(|w| {
                    let g = w[1].0.y - (w[0].0.y + w[0].0.height);
                    (g >= 0).then_some((g as usize).min(12))
                })
                .collect();
            let std_gap = if gaps.is_empty() {
                0
            } else {
                gaps.sort_unstable();
                gaps[gaps.len() / 2]
            };

            let kept_heights: Vec<usize> = kept
                .iter()
                .map(|r| {
                    let by0 = r.y.clamp(0, fh) as usize;
                    let by1 = (r.y + r.height).clamp(0, fh) as usize;
                    by1.saturating_sub(by0)
                })
                .collect();

            let mut dst_y = cy0;
            for (btn, bh) in kept.iter().zip(kept_heights.iter().copied()) {
                if bh == 0 {
                    continue;
                }
                let src_rel_y = (btn.y.clamp(0, fh) as usize).saturating_sub(cy0);
                let copy_h = bh
                    .min(cluster_h.saturating_sub(src_rel_y))
                    .min((height as usize).saturating_sub(dst_y));
                if copy_h == 0 {
                    break;
                }
                for row in 0..copy_h {
                    let s_off = (src_rel_y + row) * band_w * 4;
                    let d_off = ((dst_y + row) * stride + tb_x0) * 4;
                    rgba[d_off..d_off + band_w * 4]
                        .copy_from_slice(&scratch[s_off..s_off + band_w * 4]);
                }
                dst_y = dst_y.saturating_add(bh + std_gap);
            }
        }
    }
}

fn sample_median_bg(rgba: &[u8], stride: usize, sample_pts: &[(usize, usize); 6]) -> [u8; 4] {
    let mut rs = [0u8; 6];
    let mut gs = [0u8; 6];
    let mut bs = [0u8; 6];
    for (i, &(sx, sy)) in sample_pts.iter().enumerate() {
        let idx = (sy * stride + sx) * 4;
        if idx + 3 < rgba.len() {
            rs[i] = rgba[idx];
            gs[i] = rgba[idx + 1];
            bs[i] = rgba[idx + 2];
        }
    }
    rs.sort_unstable();
    gs.sort_unstable();
    bs.sort_unstable();
    [rs[3], gs[3], bs[3], 255]
}
