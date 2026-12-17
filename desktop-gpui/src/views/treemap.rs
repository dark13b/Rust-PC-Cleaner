/// Real 2D Squarified Treemap rectangle matching `dashboard/src/components/Charts.tsx`.
#[derive(Clone, Debug, PartialEq)]
pub struct TreemapRect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
    pub name: String,
    pub path: String,
    pub gb: f64,
    pub color_idx: usize,
}

fn worst_aspect(areas: &[f64], short_side: f64) -> f64 {
    let sum: f64 = areas.iter().sum();
    if sum <= 0.0 || short_side <= 0.0 {
        return f64::INFINITY;
    }
    let s2 = short_side * short_side;
    let mut max_a = 0.0_f64;
    let mut min_a = f64::INFINITY;
    for &a in areas {
        if a > max_a {
            max_a = a;
        }
        if a < min_a {
            min_a = a;
        }
    }
    ((s2 * max_a) / (sum * sum)).max((sum * sum) / (s2 * min_a))
}

/// Bruls-Huizing-van Wijk Squarified Treemap layout (1-to-1 with `layoutTreemap` in `Charts.tsx`).
pub fn layout_squarified_treemap(
    items: &[(String, String, u64, f64)],
    width: f32,
    height: f32,
) -> Vec<TreemapRect> {
    if width <= 0.0 || height <= 0.0 {
        return Vec::new();
    }
    let mut positive: Vec<(usize, &str, &str, u64, f64)> = items
        .iter()
        .enumerate()
        .filter(|(_, (_, _, bytes, _))| *bytes > 0)
        .map(|(idx, (name, path, bytes, gb))| (idx, name.as_str(), path.as_str(), *bytes, *gb))
        .collect();
    positive.sort_by_key(|a| std::cmp::Reverse(a.3));

    let total: f64 = positive.iter().map(|d| d.3 as f64).sum();
    if positive.is_empty() || total <= 0.0 {
        return Vec::new();
    }

    let area_scale = (width as f64 * height as f64) / total;
    let scaled: Vec<(usize, &str, &str, f64, f64)> = positive
        .into_iter()
        .map(|(idx, name, path, bytes, gb)| (idx, name, path, bytes as f64 * area_scale, gb))
        .collect();

    let mut out = Vec::with_capacity(scaled.len());
    let mut rx = 0.0_f64;
    let mut ry = 0.0_f64;
    let mut rw = width as f64;
    let mut rh = height as f64;
    let mut i = 0;

    while i < scaled.len() {
        let horizontal = rw >= rh;
        let short_side = (if horizontal { rh } else { rw }).max(1.0);
        let mut row = vec![scaled[i]];
        let mut row_areas = vec![scaled[i].3];
        i += 1;

        while i < scaled.len() {
            let mut next_areas = row_areas.clone();
            next_areas.push(scaled[i].3);
            if worst_aspect(&next_areas, short_side) <= worst_aspect(&row_areas, short_side) {
                row.push(scaled[i]);
                row_areas.push(scaled[i].3);
                i += 1;
            } else {
                break;
            }
        }

        let row_area: f64 = row_areas.iter().sum();
        if horizontal {
            let strip_w = (row_area / short_side).min(rw).max(0.0);
            let mut cy = ry;
            for r in &row {
                let h = (r.3 / strip_w.max(1e-6)).min((ry + rh) - cy).max(0.0);
                out.push(TreemapRect {
                    x: rx as f32,
                    y: cy as f32,
                    w: strip_w as f32,
                    h: h as f32,
                    name: r.1.to_string(),
                    path: r.2.to_string(),
                    gb: r.4,
                    color_idx: r.0,
                });
                cy += h;
            }
            rx += strip_w;
            rw = (rw - strip_w).max(0.0);
        } else {
            let strip_h = (row_area / short_side).min(rh).max(0.0);
            let mut cx = rx;
            for r in &row {
                let w = (r.3 / strip_h.max(1e-6)).min((rx + rw) - cx).max(0.0);
                out.push(TreemapRect {
                    x: cx as f32,
                    y: ry as f32,
                    w: w as f32,
                    h: strip_h as f32,
                    name: r.1.to_string(),
                    path: r.2.to_string(),
                    gb: r.4,
                    color_idx: r.0,
                });
                cx += w;
            }
            ry += strip_h;
            rh = (rh - strip_h).max(0.0);
        }
    }

    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn squarified_treemap_preserves_area_and_bounds() {
        let items = vec![
            ("Users".into(), r"C:\Users".into(), 600, 60.0),
            ("Windows".into(), r"C:\Windows".into(), 250, 25.0),
            ("Games".into(), r"C:\Games".into(), 100, 10.0),
            ("Tools".into(), r"C:\Tools".into(), 50, 5.0),
        ];
        let rects = layout_squarified_treemap(&items, 800.0, 300.0);
        assert_eq!(rects.len(), 4);

        let total_area: f32 = rects.iter().map(|r| r.w * r.h).sum();
        let expected_area = 800.0 * 300.0;
        assert!(
            (total_area - expected_area).abs() < 1.0,
            "expected area ~{}, got {}",
            expected_area,
            total_area
        );

        for r in &rects {
            assert!(r.x >= -0.01 && r.y >= -0.01);
            assert!(r.x + r.w <= 800.5 && r.y + r.h <= 300.5);
            assert!(r.w > 0.0 && r.h > 0.0);
        }
    }

    #[test]
    fn squarified_treemap_handles_empty_or_zero_inputs() {
        assert!(layout_squarified_treemap(&[], 800.0, 300.0).is_empty());
        let zeros = vec![("Empty".into(), r"C:\Empty".into(), 0, 0.0)];
        assert!(layout_squarified_treemap(&zeros, 800.0, 300.0).is_empty());
    }
}
