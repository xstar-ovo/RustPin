/// 全局物理像素坐标（跨多屏统一坐标系，原点位于主屏左上角）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct PhysicalPoint {
    pub x: i32,
    pub y: i32,
}

impl PhysicalPoint {
    pub const fn new(x: i32, y: i32) -> Self {
        Self { x, y }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct PhysicalRect {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
}

impl PhysicalRect {
    pub const fn new(x: i32, y: i32, width: u32, height: u32) -> Self {
        Self {
            x,
            y,
            width,
            height,
        }
    }

    pub fn from_points(a: PhysicalPoint, b: PhysicalPoint) -> Self {
        let min_x = a.x.min(b.x);
        let min_y = a.y.min(b.y);
        let max_x = a.x.max(b.x);
        let max_y = a.y.max(b.y);
        Self {
            x: min_x,
            y: min_y,
            width: max_x.abs_diff(min_x),
            height: max_y.abs_diff(min_y),
        }
    }

    pub fn from_ltrb(left: i32, top: i32, right: i32, bottom: i32) -> Self {
        let width = (right - left).max(0) as u32;
        let height = (bottom - top).max(0) as u32;
        Self::new(left, top, width, height)
    }

    pub const fn right(&self) -> i32 {
        self.x + self.width as i32
    }

    pub const fn bottom(&self) -> i32 {
        self.y + self.height as i32
    }

    pub const fn is_empty(&self) -> bool {
        self.width == 0 || self.height == 0
    }

    pub const fn contains(&self, pt: PhysicalPoint) -> bool {
        pt.x >= self.x && pt.x < self.right() && pt.y >= self.y && pt.y < self.bottom()
    }

    pub fn intersect(&self, other: &Self) -> Option<Self> {
        let left = self.x.max(other.x);
        let top = self.y.max(other.y);
        let right = self.right().min(other.right());
        let bottom = self.bottom().min(other.bottom());
        if right <= left || bottom <= top {
            return None;
        }
        Some(Self::from_ltrb(left, top, right, bottom))
    }

    pub fn union(&self, other: &Self) -> Self {
        if self.is_empty() {
            return *other;
        }
        if other.is_empty() {
            return *self;
        }
        let left = self.x.min(other.x);
        let top = self.y.min(other.y);
        let right = self.right().max(other.right());
        let bottom = self.bottom().max(other.bottom());
        Self::from_ltrb(left, top, right, bottom)
    }

    pub fn clamp_within(&self, bounds: &Self) -> Self {
        let width = self.width.min(bounds.width);
        let height = self.height.min(bounds.height);
        let max_x = bounds.right() - width as i32;
        let max_y = bounds.bottom() - height as i32;
        Self {
            x: self.x.clamp(bounds.x, max_x),
            y: self.y.clamp(bounds.y, max_y),
            width,
            height,
        }
    }

    pub const fn translated(&self, dx: i32, dy: i32) -> Self {
        Self {
            x: self.x + dx,
            y: self.y + dy,
            width: self.width,
            height: self.height,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct MonitorInfo {
    pub id: usize,
    pub name: String,
    pub bounds: PhysicalRect,
    /// 逻辑点到物理像素的精确缩放比（保留小数，避免 DPI 取整误差）。
    pub scale: f32,
    pub is_primary: bool,
}

impl MonitorInfo {
    pub fn scale_factor(&self) -> f32 {
        self.scale.max(1.0)
    }
}

pub fn virtual_bounds(monitors: &[MonitorInfo]) -> Option<PhysicalRect> {
    monitors
        .iter()
        .map(|m| m.bounds)
        .reduce(|acc, r| acc.union(&r))
}

/// 显示器在系统逻辑坐标（pt）中的几何信息，用于生成跨屏物理像素布局。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DisplayGeometry {
    pub point_x: f64,
    pub point_y: f64,
    pub point_width: f64,
    pub point_height: f64,
    pub pixel_width: u32,
    pub pixel_height: u32,
    pub is_primary: bool,
}

impl DisplayGeometry {
    fn point_rect(&self) -> (f64, f64, f64, f64) {
        (
            self.point_x,
            self.point_y,
            self.point_width,
            self.point_height,
        )
    }

    fn point_right(&self) -> f64 {
        self.point_x + self.point_width
    }

    fn point_bottom(&self) -> f64 {
        self.point_y + self.point_height
    }

    fn scale_x(&self) -> f64 {
        self.pixel_width as f64 / self.point_width.max(1.0)
    }

    fn scale_y(&self) -> f64 {
        self.pixel_height as f64 / self.point_height.max(1.0)
    }
}

const EDGE_EPSILON: f64 = 0.5;

/// 将各显示器在系统逻辑坐标中的相邻关系转换为不重叠的物理像素矩形。
///
/// 相邻显示器通过逻辑边界方向连接（水平/垂直取最近邻），从主屏出发按像素尺寸
/// 累加偏移，避免不同缩放倍率的显示器在物理坐标系中重叠；孤立显示器回落到
/// 自身缩放下的逻辑坐标。
pub fn layout_displays(displays: &[DisplayGeometry]) -> Vec<PhysicalRect> {
    let n = displays.len();
    if n == 0 {
        return Vec::new();
    }
    let mut x_edges: Vec<Vec<(usize, f64)>> = vec![Vec::new(); n];
    let mut y_edges: Vec<Vec<(usize, f64)>> = vec![Vec::new(); n];

    for (b, bd) in displays.iter().enumerate() {
        let mut left: Option<(usize, f64)> = None;
        let mut above: Option<(usize, f64)> = None;
        for (a, ad) in displays.iter().enumerate() {
            if a == b {
                continue;
            }
            let v_overlap = ad.point_bottom().min(bd.point_bottom()) - ad.point_y.max(bd.point_y);
            if v_overlap > EDGE_EPSILON
                && ad.point_right() <= bd.point_x + EDGE_EPSILON
                && left.is_none_or(|(_, right)| ad.point_right() > right)
            {
                left = Some((a, ad.point_right()));
            }
            let h_overlap = (ad.point_x + ad.point_width).min(bd.point_x + bd.point_width)
                - ad.point_x.max(bd.point_x);
            if h_overlap > EDGE_EPSILON
                && ad.point_bottom() <= bd.point_y + EDGE_EPSILON
                && above.is_none_or(|(_, bottom)| ad.point_bottom() > bottom)
            {
                above = Some((a, ad.point_bottom()));
            }
        }
        if let Some((a, a_right)) = left {
            let ad = &displays[a];
            let gap = (bd.point_x - a_right).max(0.0);
            let gap_physical = gap * (ad.scale_x() + bd.scale_x()) * 0.5;
            let offset = ad.pixel_width as f64 + gap_physical;
            x_edges[a].push((b, offset));
            x_edges[b].push((a, -offset));
        }
        if let Some((a, a_bottom)) = above {
            let ad = &displays[a];
            let gap = (bd.point_y - a_bottom).max(0.0);
            let gap_physical = gap * (ad.scale_y() + bd.scale_y()) * 0.5;
            let offset = ad.pixel_height as f64 + gap_physical;
            y_edges[a].push((b, offset));
            y_edges[b].push((a, -offset));
        }
    }

    let primary = displays.iter().position(|d| d.is_primary).unwrap_or(0);
    let xs = solve_axis(displays, &x_edges, primary, |d| d.point_x * d.scale_x());
    let ys = solve_axis(displays, &y_edges, primary, |d| d.point_y * d.scale_y());

    displays
        .iter()
        .enumerate()
        .map(|(i, d)| {
            PhysicalRect::new(
                xs[i].round() as i32,
                ys[i].round() as i32,
                d.pixel_width.max(1),
                d.pixel_height.max(1),
            )
        })
        .collect()
}

fn solve_axis(
    displays: &[DisplayGeometry],
    edges: &[Vec<(usize, f64)>],
    primary: usize,
    raw_origin: impl Fn(&DisplayGeometry) -> f64,
) -> Vec<f64> {
    let mut pos = vec![f64::NAN; displays.len()];
    let seed_primary = if displays[primary].is_primary {
        0.0
    } else {
        raw_origin(&displays[primary])
    };
    let mut order = vec![primary];
    order.extend((0..displays.len()).filter(|&i| i != primary));
    for root in order {
        if !pos[root].is_nan() {
            continue;
        }
        let seed = if root == primary {
            seed_primary
        } else {
            raw_origin(&displays[root])
        };
        pos[root] = seed;
        let mut queue = std::collections::VecDeque::from([root]);
        while let Some(cur) = queue.pop_front() {
            for &(next, offset) in &edges[cur] {
                if pos[next].is_nan() {
                    pos[next] = pos[cur] + offset;
                    queue.push_back(next);
                }
            }
        }
    }
    pos
}

/// 查找包含给定逻辑坐标点的显示器索引。
pub fn display_index_at(displays: &[DisplayGeometry], x: f64, y: f64) -> Option<usize> {
    displays.iter().position(|d| {
        x >= d.point_x && x < d.point_right() && y >= d.point_y && y < d.point_bottom()
    })
}

/// 将某显示器内的逻辑坐标点映射到物理像素坐标。
pub fn map_display_point(
    display: &DisplayGeometry,
    physical: PhysicalRect,
    x: f64,
    y: f64,
) -> (f64, f64) {
    let (px, py, _, _) = display.point_rect();
    (
        physical.x as f64 + (x - px) * display.scale_x(),
        physical.y as f64 + (y - py) * display.scale_y(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn display(x: f64, y: f64, w: f64, h: f64, px: u32, py: u32, primary: bool) -> DisplayGeometry {
        DisplayGeometry {
            point_x: x,
            point_y: y,
            point_width: w,
            point_height: h,
            pixel_width: px,
            pixel_height: py,
            is_primary: primary,
        }
    }

    #[test]
    fn retina_primary_with_external_displays_does_not_overlap() {
        // 主屏 1512pt@2x 居中，左侧 1920pt@1x，右侧 1920pt@1x，上方 1920x1080@1x。
        let displays = [
            display(-1920.0, 0.0, 1920.0, 1080.0, 1920, 1080, false),
            display(0.0, -1080.0, 1920.0, 1080.0, 1920, 1080, false),
            display(0.0, 0.0, 1512.0, 982.0, 3024, 1964, true),
            display(1512.0, 0.0, 1920.0, 1080.0, 1920, 1080, false),
        ];
        let rects = layout_displays(&displays);
        assert_eq!(rects[2], PhysicalRect::new(0, 0, 3024, 1964));
        assert_eq!(rects[0], PhysicalRect::new(-1920, 0, 1920, 1080));
        assert_eq!(rects[3], PhysicalRect::new(3024, 0, 1920, 1080));
        assert_eq!(rects[1], PhysicalRect::new(0, -1080, 1920, 1080));
        for i in 0..rects.len() {
            for j in (i + 1)..rects.len() {
                assert!(
                    rects[i].intersect(&rects[j]).is_none(),
                    "{:?} overlaps {:?}",
                    rects[i],
                    rects[j]
                );
            }
        }
        let idx = display_index_at(&displays, 1600.0, 100.0).unwrap();
        assert_eq!(idx, 3);
        assert_eq!(
            map_display_point(&displays[idx], rects[idx], 1600.0, 100.0),
            (3112.0, 100.0)
        );
    }

    #[test]
    fn scaled_display_left_of_retina_primary() {
        let displays = [
            display(-1920.0, 0.0, 1920.0, 1080.0, 3840, 2160, false),
            display(0.0, 0.0, 1512.0, 982.0, 3024, 1964, true),
        ];
        let rects = layout_displays(&displays);
        assert_eq!(rects[1], PhysicalRect::new(0, 0, 3024, 1964));
        assert_eq!(rects[0], PhysicalRect::new(-3840, 0, 3840, 2160));
        assert!(rects[0].intersect(&rects[1]).is_none());
    }
}
