use crate::models::WindowRect;
use crate::win32_apps::TaskbarAppButton;
use std::time::{Duration, Instant};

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
                let fresh = crate::win32_apps::enumerate_taskbar_app_buttons();
                let mut inner = shared.lock().unwrap_or_else(|e| e.into_inner());
                inner.buttons = fresh;
                inner.last_scan = Some(Instant::now());
                inner.refreshing = false;
            });
        }

        buttons
    }
}

/// Holds the frozen audience framebuffer (native BGRA with locked screen + locked cursor) so that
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

    let fw = width as i32;
    let fh = height as i32;
    let stride = width as usize;

    // Partition sorted buttons into contiguous horizontal clusters (gap <= 24px)
    let mut clusters: Vec<Vec<(WindowRect, bool)>> = Vec::new();
    for &(rect, hidden) in buttons {
        if !rect.is_valid() {
            continue;
        }
        let join_prev = clusters
            .last()
            .and_then(|c| c.last())
            .is_some_and(|(p, _)| {
                let gap = rect.x - (p.x + p.width);
                gap <= 24
            });
        if join_prev {
            if let Some(last) = clusters.last_mut() {
                last.push((rect, hidden));
            }
        } else {
            clusters.push(vec![(rect, hidden)]);
        }
    }

    let tb_valid = taskbar_rect.filter(WindowRect::is_valid);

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

        let (tb_y0, tb_y1) = match tb_valid {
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
        };
        let fill_y0 = (tb_y0 + 1).min(tb_y1);
        let band_h = tb_y1.saturating_sub(fill_y0);
        let cluster_w = cx1 - cx0;
        if band_h == 0 || cluster_w == 0 {
            continue;
        }

        // Snapshot original cluster pixels so we can cleanly re-blit kept buttons without overlap corruption
        let mut scratch = vec![0u8; cluster_w * band_h * 4];
        for row in 0..band_h {
            let src_start = ((fill_y0 + row) * stride + cx0) * 4;
            let dst_start = row * cluster_w * 4;
            scratch[dst_start..dst_start + cluster_w * 4]
                .copy_from_slice(&rgba[src_start..src_start + cluster_w * 4]);
        }

        // Sample 6 clean taskbar background pixels strictly OUTSIDE `[cx0..cx1)`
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
        let mut rs = [0u8; 6];
        let mut gs = [0u8; 6];
        let mut bs = [0u8; 6];
        for (i, &(sx, sy)) in sample_pts.iter().enumerate() {
            let idx = (sy * stride + sx) * 4;
            rs[i] = rgba[idx];
            gs[i] = rgba[idx + 1];
            bs[i] = rgba[idx + 2];
        }
        rs.sort_unstable();
        gs.sort_unstable();
        bs.sort_unstable();
        let bg = [rs[3], gs[3], bs[3], 255];

        // Clear the entire cluster band to the clean taskbar background color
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

        // Preserve native inter-button pixel spacing (median adjacent gap inside this cluster)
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
