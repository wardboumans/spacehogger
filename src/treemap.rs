//! Squarified, nested treemap: layout, painting and hit-testing.

use std::collections::HashMap;

use eframe::egui::{
    self, Color32, FontId, Mesh, Painter, Pos2, Rect, Shape, Stroke, StrokeKind, pos2, vec2,
    epaint::{Vertex, WHITE_UV},
    text::{LayoutJob, TextWrapping},
};

use crate::theme::{self, Palette};
use crate::tree::{Kind, NodeId, Tree};
use crate::util;

pub const HEADER_H: f32 = 18.0;
const PAD: f32 = 2.0;
/// Children smaller than this (px²) are merged into one "N small items" block.
const MIN_AREA: f64 = 24.0;
/// Hard cap on items per folder, for very large folders.
const MAX_ITEMS: usize = 3000;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum ColorMode {
    Depth,
    Type,
}

#[derive(Clone, Copy)]
pub struct Item {
    /// The node, or for a "rest" block the folder it belongs to.
    pub id: NodeId,
    pub rect: Rect,
    pub depth: u16,
    /// >0: this is a merged block of that many small items.
    pub rest: u32,
    pub header: bool,
}

impl Item {
    pub fn header_rect(&self) -> Rect {
        Rect::from_min_max(self.rect.min, pos2(self.rect.max.x, self.rect.min.y + HEADER_H))
    }
    /// Area the children are laid out in.
    pub fn inner_rect(&self) -> Rect {
        let mut r = self.rect.shrink(PAD);
        if self.header {
            r.min.y = self.rect.min.y + HEADER_H;
        }
        r
    }
}

#[derive(Default)]
pub struct Layout {
    /// Pre-order: a parent always comes before its children.
    pub items: Vec<Item>,
    index: HashMap<NodeId, usize>,
}

impl Layout {
    pub fn build(tree: &Tree, view: NodeId, area: Rect, show_free: bool) -> Layout {
        let mut items = Vec::new();
        let mut entries: Vec<(NodeId, u64)> =
            tree.node(view).children.iter().map(|&c| (c, tree.node(c).size)).collect();
        if show_free && view == tree.root {
            if let Some(f) = tree.free {
                entries.push((f, tree.node(f).size));
                entries.sort_by(|a, b| b.1.cmp(&a.1));
            }
        }
        layout_children(tree, view, &entries, area, 0, &mut items);
        let index = items.iter().enumerate().filter(|(_, it)| it.rest == 0).map(|(i, it)| (it.id, i)).collect();
        Layout { items, index }
    }

    /// Deepest item under `pos` (positions in layout space).
    pub fn hit(&self, pos: Pos2) -> Option<usize> {
        self.items.iter().rposition(|it| it.rect.contains(pos))
    }

    /// Item index for `id`, or for its nearest ancestor that was laid out.
    pub fn find(&self, tree: &Tree, id: NodeId) -> Option<usize> {
        let mut cur = Some(id);
        while let Some(c) = cur {
            if let Some(&i) = self.index.get(&c) {
                return Some(i);
            }
            cur = tree.node(c).parent;
        }
        None
    }
}

fn layout_children(tree: &Tree, parent: NodeId, entries: &[(NodeId, u64)], rect: Rect, depth: u16, out: &mut Vec<Item>) {
    let total: u64 = entries.iter().map(|e| e.1).sum();
    if total == 0 || rect.width() < 2.0 || rect.height() < 2.0 {
        return;
    }
    let scale = rect.area() as f64 / total as f64;

    let mut list: Vec<(Option<NodeId>, f64)> = Vec::new();
    let (mut rest_size, mut rest_count) = (0u64, 0u32);
    for &(id, size) in entries {
        if size == 0 {
            continue;
        }
        let area = size as f64 * scale;
        if list.len() < MAX_ITEMS && area >= MIN_AREA {
            list.push((Some(id), area));
        } else {
            rest_size += size;
            rest_count += 1;
        }
    }
    if rest_count > 0 {
        list.push((None, rest_size as f64 * scale));
        list.sort_by(|a, b| b.1.total_cmp(&a.1));
    }

    let mut placed = Vec::with_capacity(list.len());
    squarify(&list, rect, &mut placed);

    for (entry, r) in placed {
        let r = r.shrink(0.5); // 1px gap between neighbours
        if r.width() < 1.0 || r.height() < 1.0 {
            continue;
        }
        let Some(id) = entry else {
            out.push(Item { id: parent, rect: r, depth, rest: rest_count, header: false });
            continue;
        };
        let node = tree.node(id);
        let idx = out.len();
        out.push(Item { id, rect: r, depth, rest: 0, header: false });
        if node.kind == Kind::Dir && !node.children.is_empty() && r.width() >= 16.0 && r.height() >= 16.0 {
            out[idx].header = r.width() >= 36.0 && r.height() >= 36.0;
            let inner = out[idx].inner_rect();
            let kids: Vec<(NodeId, u64)> = node.children.iter().map(|&c| (c, tree.node(c).size)).collect();
            layout_children(tree, id, &kids, inner, depth + 1, out);
        }
    }
}

/// Squarified treemap (Bruls, Huizing, van Wijk). `items` must be sorted by
/// area (px²), largest first, and sum to `rect.area()`.
pub fn squarify<T: Copy>(items: &[(T, f64)], rect: Rect, out: &mut Vec<(T, Rect)>) {
    let (mut x, mut y) = (rect.min.x as f64, rect.min.y as f64);
    let (mut w, mut h) = (rect.width() as f64, rect.height() as f64);
    let mut i = 0;
    while i < items.len() {
        if w <= 0.0 || h <= 0.0 {
            break;
        }
        let side = w.min(h);
        let worst = |sum: f64, max: f64, min: f64| {
            let s2 = sum * sum;
            let side2 = side * side;
            (side2 * max / s2).max(s2 / (side2 * min))
        };
        let mut end = i + 1;
        let mut sum = items[i].1;
        let mut cur = worst(sum, items[i].1, items[i].1);
        while end < items.len() {
            let a = items[end].1;
            let next = worst(sum + a, items[i].1, a);
            if next > cur {
                break;
            }
            cur = next;
            sum += a;
            end += 1;
        }
        // The last row takes whatever space remains (avoids float drift).
        let last = end == items.len();
        if w >= h {
            // column on the left
            let cw = if last { w } else { (sum / h).min(w) };
            let mut yy = y;
            for (k, &(t, a)) in items[i..end].iter().enumerate() {
                let ch = if last && k == end - i - 1 { y + h - yy } else { a / cw };
                out.push((t, Rect::from_min_size(pos2(x as f32, yy as f32), vec2(cw as f32, ch as f32))));
                yy += ch;
            }
            x += cw;
            w -= cw;
        } else {
            // row on top
            let rh = if last { h } else { (sum / w).min(h) };
            let mut xx = x;
            for (k, &(t, a)) in items[i..end].iter().enumerate() {
                let cw = if last && k == end - i - 1 { x + w - xx } else { a / rh };
                out.push((t, Rect::from_min_size(pos2(xx as f32, y as f32), vec2(cw as f32, rh as f32))));
                xx += cw;
            }
            y += rh;
            h -= rh;
        }
        i = end;
    }
}

/// Maps layout space (`from`, the full map area) onto screen space (`to`).
/// Used for the zoom animation; identity when not animating.
#[derive(Clone, Copy)]
pub struct Xform {
    pub from: Rect,
    pub to: Rect,
}

impl Xform {
    pub fn identity(r: Rect) -> Self {
        Xform { from: r, to: r }
    }
    fn scale(&self) -> egui::Vec2 {
        self.to.size() / self.from.size()
    }
    pub fn rect(&self, r: Rect) -> Rect {
        Rect::from_min_max(self.pos(r.min), self.pos(r.max))
    }
    pub fn pos(&self, p: Pos2) -> Pos2 {
        self.to.min + (p - self.from.min) * self.scale()
    }
    pub fn inv(&self, p: Pos2) -> Pos2 {
        self.from.min + (p - self.to.min) / self.scale()
    }
}

pub struct Paint<'a> {
    pub tree: &'a Tree,
    pub layout: &'a Layout,
    pub xf: Xform,
    pub mode: ColorMode,
    pub dark: bool,
}

struct Colors {
    fill: Color32,
    /// Header/frame colour for folders.
    frame: Option<Color32>,
}

impl Paint<'_> {
    fn colors(&self, pal: &Palette, it: &Item) -> Colors {
        if it.rest > 0 {
            return Colors { fill: pal.rest(), frame: None };
        }
        let node = self.tree.node(it.id);
        match (node.kind, self.mode) {
            (Kind::Free, _) => Colors { fill: pal.free(), frame: None },
            (Kind::Dir, ColorMode::Depth) => {
                let hue = theme::hue(it.depth as usize);
                Colors { fill: pal.folder_body(hue), frame: Some(pal.folder_header(hue)) }
            }
            (Kind::Dir, ColorMode::Type) => {
                Colors { fill: pal.neutral_folder_body(), frame: Some(pal.neutral_folder_header()) }
            }
            (Kind::File, ColorMode::Depth) => Colors { fill: pal.file(theme::hue(it.depth as usize)), frame: None },
            (Kind::File, ColorMode::Type) => Colors { fill: pal.file(node.category.color()), frame: None },
        }
    }

    pub fn paint(&self, painter: &Painter, highlight: Option<Rect>, selected: Option<Rect>) {
        let pal = Palette::new(self.dark);
        let clip = painter.clip_rect();
        painter.rect_filled(self.xf.to, 0.0, pal.map_bg);

        // 1) All blocks in a single mesh.
        let mut mesh = Mesh::default();
        for it in &self.layout.items {
            let r = self.xf.rect(it.rect);
            if !r.intersects(clip) {
                continue;
            }
            let c = self.colors(&pal, it);
            match c.frame {
                Some(frame) => {
                    flat(&mut mesh, r, frame);
                    let inner = self.xf.rect(it.inner_rect());
                    if inner.is_positive() {
                        flat(&mut mesh, inner, c.fill);
                    }
                }
                None => gradient(&mut mesh, r, theme::lighten(c.fill, 0.07), theme::darken(c.fill, 0.10)),
            }
        }
        painter.add(Shape::mesh(mesh));

        // 2) Labels.
        let small = FontId::proportional(11.0);
        let normal = FontId::proportional(12.0);
        for it in &self.layout.items {
            let r = self.xf.rect(it.rect);
            if r.width() < 34.0 || r.height() < 14.0 || !r.intersects(clip) {
                continue;
            }
            let c = self.colors(&pal, it);
            let node = self.tree.node(it.id);
            if it.rest > 0 {
                if r.height() >= 16.0 && r.width() >= 60.0 {
                    let t = format!("{} small items", util::count(it.rest as u64));
                    label(painter, r, &t, None, &small, theme::text_on(c.fill));
                }
                continue;
            }
            match node.kind {
                Kind::Dir if it.header => {
                    let h = self.xf.rect(it.header_rect());
                    let color = theme::text_on(c.frame.unwrap_or(c.fill));
                    header(painter, h, &node.name, &util::bytes(node.size), &normal, color);
                }
                Kind::Dir => {}
                Kind::File | Kind::Free => {
                    if r.width() >= 44.0 && r.height() >= 18.0 {
                        let sub = (r.height() >= 34.0).then(|| util::bytes(node.size));
                        label(painter, r, &node.name, sub.as_deref(), &normal, theme::text_on(c.fill));
                    }
                }
            }
        }

        // 3) Hover / selection outlines.
        if let Some(r) = selected {
            painter.rect_stroke(self.xf.rect(r), 0.0, Stroke::new(2.0_f32, theme::ACCENT), StrokeKind::Inside);
        }
        if let Some(r) = highlight {
            let c = if self.dark { Color32::WHITE } else { Color32::from_rgb(24, 24, 27) };
            painter.rect_stroke(self.xf.rect(r), 0.0, Stroke::new(2.0_f32, c), StrokeKind::Inside);
        }
    }
}

fn flat(mesh: &mut Mesh, r: Rect, c: Color32) {
    gradient(mesh, r, c, c);
}

fn gradient(mesh: &mut Mesh, r: Rect, top: Color32, bottom: Color32) {
    let i = mesh.vertices.len() as u32;
    let v = |pos, color| Vertex { pos, uv: WHITE_UV, color };
    mesh.vertices.push(v(r.left_top(), top));
    mesh.vertices.push(v(r.right_top(), top));
    mesh.vertices.push(v(r.right_bottom(), bottom));
    mesh.vertices.push(v(r.left_bottom(), bottom));
    mesh.add_triangle(i, i + 1, i + 2);
    mesh.add_triangle(i, i + 2, i + 3);
}

fn truncated(painter: &Painter, text: &str, font: &FontId, color: Color32, width: f32) -> std::sync::Arc<egui::Galley> {
    let mut job = LayoutJob::simple_singleline(text.to_owned(), font.clone(), color);
    job.wrap = TextWrapping::truncate_at_width(width.max(1.0));
    painter.layout_job(job)
}

fn header(painter: &Painter, r: Rect, name: &str, size: &str, font: &FontId, color: Color32) {
    let p = painter.with_clip_rect(r.intersect(painter.clip_rect()));
    let size_g = truncated(&p, size, font, color.gamma_multiply(0.8), r.width());
    let show_size = r.width() > size_g.size().x + 60.0;
    let name_w = if show_size { r.width() - size_g.size().x - 14.0 } else { r.width() - 8.0 };
    let name_g = truncated(&p, name, font, color, name_w);
    let y = r.center().y;
    p.galley(pos2(r.min.x + 4.0, y - name_g.size().y / 2.0), name_g, color);
    if show_size {
        p.galley(pos2(r.max.x - 4.0 - size_g.size().x, y - size_g.size().y / 2.0), size_g, color);
    }
}

fn label(painter: &Painter, r: Rect, name: &str, sub: Option<&str>, font: &FontId, color: Color32) {
    let p = painter.with_clip_rect(r.intersect(painter.clip_rect()));
    let w = r.width() - 8.0;
    let g = truncated(&p, name, font, color, w);
    match sub {
        Some(sub) => {
            let s = truncated(&p, sub, font, color.gamma_multiply(0.8), w);
            let total = g.size().y + s.size().y;
            let top = r.center().y - total / 2.0;
            p.galley(pos2(r.center().x - g.size().x / 2.0, top), g.clone(), color);
            p.galley(pos2(r.center().x - s.size().x / 2.0, top + g.size().y), s, color);
        }
        None => {
            p.galley(r.center() - g.size() / 2.0, g, color);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn squarify_fills_rect_exactly() {
        let rect = Rect::from_min_size(pos2(10.0, 20.0), vec2(600.0, 400.0));
        let sizes = [6.0, 6.0, 4.0, 3.0, 2.0, 2.0, 1.0];
        let total: f64 = sizes.iter().sum();
        let items: Vec<(usize, f64)> =
            sizes.iter().enumerate().map(|(i, &s)| (i, s / total * rect.area() as f64)).collect();
        let mut out = Vec::new();
        squarify(&items, rect, &mut out);
        assert_eq!(out.len(), sizes.len());
        let area: f32 = out.iter().map(|(_, r)| r.area()).sum();
        assert!((area - rect.area()).abs() < 1.0, "area {area}");
        for (i, r) in &out {
            assert!(rect.expand(0.01).contains_rect(*r), "{i} {r:?}");
            let want = items[*i].1 as f32;
            assert!((r.area() - want).abs() / want < 0.01, "{i}: {} vs {want}", r.area());
        }
    }

    #[test]
    fn layout_and_hit() {
        let t = crate::tree::tests::sample();
        let area = Rect::from_min_size(Pos2::ZERO, vec2(600.0, 400.0));
        let l = Layout::build(&t, 0, area, false);
        // a, x, y, z all laid out
        assert_eq!(l.items.len(), 4);
        let a = l.find(&t, 1).unwrap();
        assert!(l.items[a].header);
        let x = l.find(&t, 2).unwrap();
        assert_eq!(l.hit(l.items[x].rect.center()), Some(x));
    }
}
