//! Application state and UI.

use std::path::PathBuf;
use std::sync::atomic::Ordering::Relaxed;
use std::sync::{Arc, mpsc};
use std::time::{Duration, Instant};

use eframe::egui::{
    self, Align, Align2, Color32, FontId, Key, Layout as ELayout, PointerButton, Rect, RichText, Sense, Theme,
    pos2, text::LayoutJob, text::TextWrapping, vec2,
};

use crate::drives::{self, Drive};
use crate::scan::{self, Progress, ScanResult};
use crate::theme::{self, Category};
use crate::tree::{Kind, NodeId, Tree};
use crate::treemap::{ColorMode, HEADER_H, Layout, Paint, Xform};
use crate::util;

const ANIM_SECS: f64 = 0.28;
const ROW_H: f32 = 24.0;
const TOP_FILES: usize = 100;

enum Action {
    Zoom(NodeId),
    Up,
    /// Previous / next view in the navigation history (mouse back/forward).
    Back,
    Forward,
    Select(Option<NodeId>),
    ShowInExplorer(NodeId),
    CopyPath(NodeId),
    AskDelete(NodeId),
    StartScan(PathBuf),
    Rescan,
}

enum Phase {
    Start,
    Scanning(Scanning),
    Ready(Box<Explorer>),
}

struct Scanning {
    root: PathBuf,
    progress: Arc<Progress>,
    rx: mpsc::Receiver<Option<ScanResult>>,
    started: Instant,
}

#[derive(PartialEq, Eq, Clone, Copy)]
enum Tab {
    Contents,
    Largest,
}

struct Anim {
    /// Where the full map area appears at t=0.
    from: Rect,
    start: f64,
}

struct Explorer {
    tree: Tree,
    view: NodeId,
    elapsed: Duration,
    generation: u64,
    layout: Layout,
    layout_key: Option<(NodeId, [i32; 4], bool, u64)>,
    map_rect: Rect,
    anim: Option<Anim>,
    selected: Option<NodeId>,
    /// Row hovered in the side panel (highlights the block on the map).
    list_hover: Option<NodeId>,
    tab: Tab,
    largest: Option<(NodeId, u64, Vec<NodeId>)>,
    ctx_node: Option<NodeId>,
    confirm_delete: Option<NodeId>,
    deleting: Option<(NodeId, mpsc::Receiver<Result<(), String>>)>,
    scroll_acc: f32,
    back: Vec<NodeId>,
    forward: Vec<NodeId>,
}

pub struct App {
    phase: Phase,
    drives: Vec<Drive>,
    color_mode: ColorMode,
    show_free: bool,
    status: Option<(String, Instant)>,
    actions: Vec<Action>,
}

impl App {
    pub fn new(cc: &eframe::CreationContext<'_>, initial: Option<PathBuf>) -> Self {
        cc.egui_ctx.all_styles_mut(|s| {
            s.spacing.item_spacing = vec2(8.0, 6.0);
            s.spacing.button_padding = vec2(10.0, 4.0);
            s.visuals.selection.bg_fill = theme::ACCENT;
            s.visuals.hyperlink_color = theme::ACCENT;
        });
        let mut app = App {
            phase: Phase::Start,
            drives: drives::list(),
            color_mode: ColorMode::Depth,
            show_free: true,
            status: None,
            actions: Vec::new(),
        };
        if let Some(p) = initial {
            app.start_scan(p);
        }
        app
    }

    fn start_scan(&mut self, path: PathBuf) {
        let root = scan::normalize(path);
        let progress = Arc::new(Progress::default());
        let rx = scan::spawn(root.clone(), progress.clone());
        self.phase = Phase::Scanning(Scanning { root, progress, rx, started: Instant::now() });
    }

    fn set_status(&mut self, msg: impl Into<String>) {
        self.status = Some((msg.into(), Instant::now()));
    }
}

impl eframe::App for App {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.poll(ctx);

        self.top_bar(ctx);
        self.status_bar(ctx);

        let mut actions = std::mem::take(&mut self.actions);
        match &mut self.phase {
            Phase::Start => start_screen(ctx, &self.drives, &mut actions),
            Phase::Scanning(s) => scanning_screen(ctx, s),
            Phase::Ready(ex) => {
                ex.list_hover = None;
                side_panel(ctx, ex, self.color_mode, &mut actions);
                map_panel(ctx, ex, self.color_mode, self.show_free, &mut actions);
                delete_dialog(ctx, ex);
            }
        }
        for a in actions.drain(..) {
            self.apply(ctx, a);
        }
        self.actions = actions;
    }
}

// ---------------------------------------------------------------------------
// State changes

impl App {
    fn poll(&mut self, ctx: &egui::Context) {
        if let Phase::Scanning(s) = &self.phase {
            match s.rx.try_recv() {
                Ok(Some(res)) => {
                    let view = res.tree.root;
                    self.phase = Phase::Ready(Box::new(Explorer {
                        tree: res.tree,
                        view,
                        elapsed: res.elapsed,
                        generation: 0,
                        layout: Layout::default(),
                        layout_key: None,
                        map_rect: Rect::NOTHING,
                        anim: None,
                        selected: None,
                        list_hover: None,
                        tab: Tab::Contents,
                        largest: None,
                        ctx_node: None,
                        confirm_delete: None,
                        deleting: None,
                        scroll_acc: 0.0,
                        back: Vec::new(),
                        forward: Vec::new(),
                    }));
                }
                Ok(None) | Err(mpsc::TryRecvError::Disconnected) => self.phase = Phase::Start,
                Err(mpsc::TryRecvError::Empty) => ctx.request_repaint_after(Duration::from_millis(60)),
            }
        }

        let mut msg = None;
        if let Phase::Ready(ex) = &mut self.phase {
            if let Some((id, rx)) = &ex.deleting {
                let id = *id;
                match rx.try_recv() {
                    Ok(Ok(())) => {
                        let name = ex.tree.node(id).name.to_string();
                        let size = ex.tree.node(id).size;
                        if ex.tree.is_within(ex.view, id) {
                            ex.view = ex.tree.node(id).parent.unwrap_or(ex.tree.root);
                        }
                        if ex.selected.is_some_and(|s| ex.tree.is_within(s, id)) {
                            ex.selected = None;
                        }
                        ex.tree.remove(id);
                        ex.generation += 1;
                        ex.deleting = None;
                        msg = Some(format!("Moved \u{201c}{name}\u{201d} ({}) to the Recycle Bin", util::bytes(size)));
                    }
                    Ok(Err(e)) => {
                        ex.deleting = None;
                        msg = Some(format!("Could not recycle: {e}"));
                    }
                    Err(mpsc::TryRecvError::Disconnected) => ex.deleting = None,
                    Err(mpsc::TryRecvError::Empty) => ctx.request_repaint_after(Duration::from_millis(100)),
                }
            }
        }
        if let Some(m) = msg {
            self.set_status(m);
        }
    }

    fn apply(&mut self, ctx: &egui::Context, action: Action) {
        match action {
            Action::StartScan(p) => {
                self.start_scan(p);
                return;
            }
            Action::Rescan => {
                if let Phase::Ready(ex) = &self.phase {
                    let p = ex.tree.root_path.clone();
                    self.start_scan(p);
                }
                return;
            }
            _ => {}
        }
        let show_free = self.show_free;
        let Phase::Ready(ex) = &mut self.phase else { return };
        match action {
            Action::Zoom(id) => navigate(ctx, ex, id, show_free),
            Action::Up => {
                if let Some(p) = ex.tree.node(ex.view).parent {
                    navigate(ctx, ex, p, show_free);
                }
            }
            Action::Back | Action::Forward => {
                let forward = matches!(action, Action::Forward);
                // Skip entries that were deleted (detached from the tree) meanwhile.
                loop {
                    let stack = if forward { &mut ex.forward } else { &mut ex.back };
                    let Some(id) = stack.pop() else { break };
                    if id == ex.view || !ex.tree.is_within(id, ex.tree.root) {
                        continue;
                    }
                    let from = ex.view;
                    if forward { ex.back.push(from) } else { ex.forward.push(from) }
                    zoom_to(ctx, ex, id, show_free);
                    break;
                }
            }
            Action::Select(id) => ex.selected = id,
            Action::ShowInExplorer(id) => {
                use std::os::windows::process::CommandExt;
                let path = ex.tree.path(id);
                let _ = std::process::Command::new("explorer.exe")
                    .raw_arg(format!("/select,\"{}\"", path.display()))
                    .spawn();
            }
            Action::CopyPath(id) => {
                let p = ex.tree.path(id).display().to_string();
                ctx.copy_text(p.clone());
                self.set_status(format!("Copied {p}"));
            }
            Action::AskDelete(id) => ex.confirm_delete = Some(id),
            Action::StartScan(_) | Action::Rescan => unreachable!(),
        }
    }
}

/// Zoom to `target` as a new navigation step (recorded in the history).
fn navigate(ctx: &egui::Context, ex: &mut Explorer, target: NodeId, show_free: bool) {
    let from = ex.view;
    zoom_to(ctx, ex, target, show_free);
    if ex.view != from {
        ex.back.push(from);
        ex.forward.clear();
    }
}

fn zoom_to(ctx: &egui::Context, ex: &mut Explorer, target: NodeId, show_free: bool) {
    if target == ex.view || ex.tree.node(target).kind != Kind::Dir {
        return;
    }
    let area = ex.map_rect;
    let tree = &ex.tree;
    let from = if !area.is_positive() {
        None
    } else if tree.is_within(target, ex.view) {
        // Zoom in: the new view starts where the folder currently sits.
        ex.layout.find(tree, target).map(|i| ex.layout.items[i].inner_rect())
    } else if tree.is_within(ex.view, target) {
        // Zoom out: start scaled up so the old view fills the screen.
        let parent = Layout::build(tree, target, area, show_free);
        parent.find(tree, ex.view).map(|i| {
            let c = parent.items[i].inner_rect();
            let s = area.size() / c.size();
            Rect::from_min_max(area.min + (area.min - c.min) * s, area.min + (area.max - c.min) * s)
        })
    } else {
        None
    };
    ex.view = target;
    ex.scroll_acc = 0.0;
    ex.anim = from.filter(|r| r.is_positive()).map(|from| Anim { from, start: ctx.input(|i| i.time) });
}

// ---------------------------------------------------------------------------
// Panels

impl App {
    fn top_bar(&mut self, ctx: &egui::Context) {
        egui::TopBottomPanel::top("top").frame(egui::Frame::side_top_panel(&ctx.style()).inner_margin(egui::Margin::symmetric(10, 8))).show(ctx, |ui| {
            ui.horizontal(|ui| {
                ui.label(RichText::new("Space Hogger").strong().size(16.0));
                ui.add_space(8.0);
                let scanning = matches!(self.phase, Phase::Scanning(_));
                ui.add_enabled_ui(!scanning, |ui| {
                    ui.menu_button("💾 Scan drive", |ui| {
                        if ui.button("⟳ Refresh list").clicked() {
                            self.drives = drives::list();
                        }
                        ui.separator();
                        for d in &self.drives {
                            let used = d.total.saturating_sub(d.free);
                            let text = format!(
                                "{}  {}   {} used of {}",
                                d.root,
                                if d.label.is_empty() { d.kind } else { &d.label },
                                util::bytes(used),
                                util::bytes(d.total)
                            );
                            if ui.button(text).clicked() {
                                self.actions.push(Action::StartScan(PathBuf::from(&d.root)));
                                ui.close_menu();
                            }
                        }
                    });
                    if ui.button("🗁 Folder…").clicked() {
                        if let Some(p) = rfd::FileDialog::new().pick_folder() {
                            self.actions.push(Action::StartScan(p));
                        }
                    }
                    if let Phase::Ready(ex) = &self.phase {
                        if ui.button("⟳ Rescan").clicked() {
                            self.actions.push(Action::Rescan);
                        }
                        ui.separator();
                        if ui.add_enabled(!ex.back.is_empty(), egui::Button::new("⬅")).on_hover_text("Back (mouse back, Alt+←)").clicked() {
                            self.actions.push(Action::Back);
                        }
                        if ui.add_enabled(!ex.forward.is_empty(), egui::Button::new("➡")).on_hover_text("Forward (mouse forward, Alt+→)").clicked() {
                            self.actions.push(Action::Forward);
                        }
                        let can_up = ex.tree.node(ex.view).parent.is_some();
                        if ui.add_enabled(can_up, egui::Button::new("⬆ Up")).on_hover_text("Backspace").clicked() {
                            self.actions.push(Action::Up);
                        }
                    }
                });

                ui.with_layout(ELayout::right_to_left(Align::Center), |ui| {
                    let dark = ui.visuals().dark_mode;
                    if ui.button(if dark { "☀" } else { "🌙" }).on_hover_text("Toggle theme").clicked() {
                        ctx.set_theme(if dark { Theme::Light } else { Theme::Dark });
                    }
                    ui.checkbox(&mut self.show_free, "Free space");
                    ui.separator();
                    ui.selectable_value(&mut self.color_mode, ColorMode::Type, "File type");
                    ui.selectable_value(&mut self.color_mode, ColorMode::Depth, "Depth");
                    ui.label(RichText::new("Colour").weak());
                });
            });
        });
    }

    fn status_bar(&mut self, ctx: &egui::Context) {
        if self.status.as_ref().is_some_and(|(_, t)| t.elapsed() > Duration::from_secs(6)) {
            self.status = None;
        }
        egui::TopBottomPanel::bottom("status").frame(egui::Frame::side_top_panel(&ctx.style()).inner_margin(egui::Margin::symmetric(10, 4))).show(ctx, |ui| {
            ui.horizontal(|ui| {
                if let Phase::Ready(ex) = &self.phase {
                    let root = ex.tree.node(ex.tree.root);
                    ui.label(format!(
                        "{}  •  {} in {} files, {} folders  •  scanned in {:.1}s",
                        ex.tree.root_path.display(),
                        util::bytes(root.size),
                        util::count(root.files),
                        util::count(root.dirs),
                        ex.elapsed.as_secs_f32()
                    ));
                    if let Some(f) = ex.tree.free {
                        ui.label(format!("•  {} free", util::bytes(ex.tree.node(f).size)));
                    }
                    if ex.tree.errors > 0 {
                        ui.label(RichText::new(format!("•  {} folders not readable", util::count(ex.tree.errors))).weak())
                            .on_hover_text("Run as administrator to include protected folders.");
                    }
                    if ex.deleting.is_some() {
                        ui.spinner();
                        ui.label("Moving to Recycle Bin…");
                    }
                }
                if let Some((msg, _)) = &self.status {
                    ui.with_layout(ELayout::right_to_left(Align::Center), |ui| {
                        ui.label(RichText::new(msg).color(theme::ACCENT));
                    });
                    ctx.request_repaint_after(Duration::from_secs(1));
                }
            });
        });
    }
}

fn start_screen(ctx: &egui::Context, drives: &[Drive], actions: &mut Vec<Action>) {
    egui::CentralPanel::default().show(ctx, |ui| {
        ui.add_space(40.0);
        ui.vertical_centered(|ui| {
            ui.label(RichText::new("Where did all the space go?").size(26.0).strong());
            ui.label(RichText::new("Pick a drive to scan, then click blocks to zoom in.").weak());
        });
        ui.add_space(24.0);
        let card_w = 250.0;
        let cols = ((ui.available_width() + 12.0) / (card_w + 12.0)).floor().max(1.0) as usize;
        let n = drives.len().min(cols).max(1);
        let row_w = n as f32 * card_w + (n as f32 - 1.0) * 12.0;
        ui.horizontal_wrapped(|ui| {
            ui.add_space(((ui.available_width() - row_w) / 2.0).max(0.0));
            ui.spacing_mut().item_spacing = vec2(12.0, 12.0);
            for d in drives {
                if drive_card(ui, d, card_w).clicked() {
                    actions.push(Action::StartScan(PathBuf::from(&d.root)));
                }
            }
        });
        ui.add_space(24.0);
        ui.vertical_centered(|ui| {
            if ui.button("🗁  Or scan a folder…").clicked() {
                if let Some(p) = rfd::FileDialog::new().pick_folder() {
                    actions.push(Action::StartScan(p));
                }
            }
        });
    });
}

fn drive_card(ui: &mut egui::Ui, d: &Drive, w: f32) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(vec2(w, 92.0), Sense::click());
    if ui.is_rect_visible(rect) {
        let v = ui.visuals();
        let p = ui.painter();
        let bg = if resp.hovered() { v.widgets.hovered.weak_bg_fill } else { v.faint_bg_color };
        p.rect_filled(rect, 10.0, bg);
        p.rect_stroke(
            rect,
            10.0,
            if resp.hovered() { egui::Stroke::new(1.5_f32, theme::ACCENT) } else { v.widgets.noninteractive.bg_stroke },
            egui::StrokeKind::Inside,
        );
        let x = rect.min.x + 14.0;
        let text = v.text_color();
        let title = if d.label.is_empty() { d.kind.to_string() } else { d.label.clone() };
        p.text(pos2(x, rect.min.y + 12.0), Align2::LEFT_TOP, &d.root, FontId::proportional(20.0), text);
        p.text(pos2(x + 44.0, rect.min.y + 17.0), Align2::LEFT_TOP, title, FontId::proportional(14.0), v.weak_text_color());
        let used = d.total.saturating_sub(d.free);
        let frac = if d.total > 0 { used as f32 / d.total as f32 } else { 0.0 };
        let bar = Rect::from_min_size(pos2(x, rect.min.y + 48.0), vec2(w - 28.0, 8.0));
        p.rect_filled(bar, 4.0, v.extreme_bg_color);
        let fill = if frac > 0.9 { Color32::from_rgb(244, 63, 94) } else { theme::ACCENT };
        p.rect_filled(Rect::from_min_size(bar.min, vec2(bar.width() * frac, 8.0)), 4.0, fill);
        p.text(
            pos2(x, rect.min.y + 64.0),
            Align2::LEFT_TOP,
            format!("{} free of {}", util::bytes(d.free), util::bytes(d.total)),
            FontId::proportional(13.0),
            v.weak_text_color(),
        );
    }
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
}

fn scanning_screen(ctx: &egui::Context, s: &Scanning) {
    egui::CentralPanel::default().show(ctx, |ui| {
        ui.add_space((ui.available_height() / 2.0 - 90.0).max(20.0));
        ui.vertical_centered(|ui| {
            ui.add(egui::Spinner::new().size(36.0));
            ui.add_space(10.0);
            ui.label(RichText::new(format!("Scanning {}", s.root.display())).size(20.0).strong());
            let p = &s.progress;
            let secs = s.started.elapsed().as_secs_f32();
            let files = p.files.load(Relaxed);
            ui.label(format!(
                "{} files  •  {} folders  •  {}  •  {:.1}s",
                util::count(files),
                util::count(p.dirs.load(Relaxed)),
                util::bytes(p.bytes.load(Relaxed)),
                secs
            ));
            if let Ok(cur) = p.current.try_lock() {
                ui.label(RichText::new(cur.as_str()).weak().small());
            }
            ui.add_space(12.0);
            if p.cancel.load(Relaxed) {
                ui.label("Cancelling…");
            } else if ui.button("Cancel").clicked() {
                p.cancel.store(true, Relaxed);
            }
        });
    });
}

fn side_panel(ctx: &egui::Context, ex: &mut Explorer, mode: ColorMode, actions: &mut Vec<Action>) {
    egui::SidePanel::right("side").resizable(true).default_width(340.0).min_width(260.0).show(ctx, |ui| {
        ui.add_space(8.0);
        details(ui, ex, actions);
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            ui.selectable_value(&mut ex.tab, Tab::Contents, "Contents");
            ui.selectable_value(&mut ex.tab, Tab::Largest, "Largest files");
        });
        ui.separator();

        let legend = (mode == ColorMode::Type).then(|| Legend::new(ui, ui.available_width()));
        let list_h = ui.available_height() - legend.as_ref().map_or(0.0, |l| l.height + 16.0);

        let tree = &ex.tree;
        let view = ex.view;
        let view_size = tree.node(view).size.max(1);
        match ex.tab {
            Tab::Contents => {
                let kids = &tree.node(view).children;
                egui::ScrollArea::vertical().auto_shrink(false).max_height(list_h).show_rows(ui, ROW_H, kids.len(), |ui, range| {
                    ui.spacing_mut().item_spacing.y = 0.0;
                    for &id in &kids[range] {
                        let n = tree.node(id);
                        let icon = if n.kind == Kind::Dir { "🗀 " } else { "🗋 " };
                        let frac = n.size as f32 / view_size as f32;
                        let color = row_color(tree, id, mode, 1);
                        let resp = row(ui, &format!("{icon}{}", n.name), None, n.size, frac, color, ex.selected == Some(id));
                        handle_row(ui, tree, id, resp, &mut ex.list_hover, &mut ex.ctx_node, actions);
                    }
                });
            }
            Tab::Largest => {
                if ex.largest.as_ref().is_none_or(|(v, g, _)| *v != view || *g != ex.generation) {
                    ex.largest = Some((view, ex.generation, tree.largest_files(view, TOP_FILES)));
                }
                let files = &ex.largest.as_ref().unwrap().2;
                let max = files.first().map_or(1, |&f| tree.node(f).size.max(1));
                egui::ScrollArea::vertical().auto_shrink(false).max_height(list_h).show_rows(ui, ROW_H + 14.0, files.len(), |ui, range| {
                    ui.spacing_mut().item_spacing.y = 0.0;
                    for &id in &files[range] {
                        let n = tree.node(id);
                        let parent = n.parent.map(|p| tree.relative(p, view)).unwrap_or_default();
                        let sub = if parent.is_empty() { ".".to_string() } else { parent };
                        let frac = n.size as f32 / max as f32;
                        let color = row_color(tree, id, mode, 2);
                        let resp = row(ui, &n.name, Some(&sub), n.size, frac, color, ex.selected == Some(id));
                        handle_row(ui, tree, id, resp, &mut ex.list_hover, &mut ex.ctx_node, actions);
                    }
                });
            }
        }
        if let Some(legend) = legend {
            ui.add_space(4.0);
            ui.separator();
            legend.show(ui);
        }
    });
}

fn handle_row(
    _ui: &egui::Ui,
    tree: &Tree,
    id: NodeId,
    resp: egui::Response,
    list_hover: &mut Option<NodeId>,
    ctx_node: &mut Option<NodeId>,
    actions: &mut Vec<Action>,
) {
    if resp.hovered() {
        *list_hover = Some(id);
    }
    if resp.clicked() {
        if tree.node(id).kind == Kind::Dir {
            actions.push(Action::Zoom(id));
        } else {
            actions.push(Action::Select(Some(id)));
        }
    }
    if resp.secondary_clicked() {
        *ctx_node = Some(id);
    }
    resp.context_menu(|ui| node_menu(ui, tree, id, actions));
}

fn row_color(tree: &Tree, id: NodeId, mode: ColorMode, depth: usize) -> Color32 {
    let n = tree.node(id);
    match (mode, n.kind) {
        (ColorMode::Type, Kind::File) => n.category.color(),
        (ColorMode::Type, _) => Color32::from_gray(140),
        (ColorMode::Depth, _) => theme::hue(depth.saturating_sub(1)),
    }
}

fn row(ui: &mut egui::Ui, name: &str, sub: Option<&str>, size: u64, frac: f32, color: Color32, selected: bool) -> egui::Response {
    let h = if sub.is_some() { ROW_H + 14.0 } else { ROW_H };
    let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), h), Sense::click());
    if ui.is_rect_visible(rect) {
        let v = ui.visuals();
        let p = ui.painter();
        if selected {
            p.rect_filled(rect, 4.0, theme::ACCENT.gamma_multiply(0.25));
        } else if resp.hovered() {
            p.rect_filled(rect, 4.0, v.widgets.hovered.weak_bg_fill);
        }
        // proportion bar along the bottom
        let bar = Rect::from_min_size(pos2(rect.min.x + 4.0, rect.max.y - 4.0), vec2((rect.width() - 8.0) * frac.clamp(0.0, 1.0), 2.0));
        p.rect_filled(bar, 1.0, color.gamma_multiply(0.8));
        // swatch
        let top = rect.min.y + ROW_H / 2.0 - 1.0;
        p.rect_filled(Rect::from_center_size(pos2(rect.min.x + 9.0, top), vec2(8.0, 8.0)), 2.0, color);

        let size_txt = util::bytes(size);
        let font = FontId::proportional(13.0);
        let size_g = p.layout_no_wrap(size_txt, font.clone(), v.text_color());
        let name_w = rect.width() - size_g.size().x - 34.0;
        let mut job = LayoutJob::simple_singleline(name.to_owned(), font, v.text_color());
        job.wrap = TextWrapping::truncate_at_width(name_w.max(10.0));
        let name_g = p.layout_job(job);
        p.galley(pos2(rect.min.x + 20.0, top - name_g.size().y / 2.0), name_g, v.text_color());
        p.galley(pos2(rect.max.x - 6.0 - size_g.size().x, top - size_g.size().y / 2.0), size_g, v.text_color());
        if let Some(sub) = sub {
            let mut job = LayoutJob::simple_singleline(sub.to_owned(), FontId::proportional(11.0), v.weak_text_color());
            job.wrap = TextWrapping::truncate_at_width((rect.width() - 26.0).max(10.0));
            let g = p.layout_job(job);
            p.galley(pos2(rect.min.x + 20.0, top + 9.0), g, v.weak_text_color());
        }
    }
    resp
}

fn details(ui: &mut egui::Ui, ex: &Explorer, actions: &mut Vec<Action>) {
    let tree = &ex.tree;
    let id = ex.selected.unwrap_or(ex.view);
    let n = tree.node(id);
    let view_size = tree.node(ex.view).size;
    egui::Frame::group(ui.style()).corner_radius(8.0).inner_margin(10.0).show(ui, |ui| {
        ui.set_width(ui.available_width());
        let icon = match n.kind {
            Kind::Dir => "🗀",
            Kind::File => "🗋",
            Kind::Free => "◻",
        };
        ui.add(egui::Label::new(RichText::new(format!("{icon} {}", n.name)).size(16.0).strong()).truncate());
        ui.add(egui::Label::new(RichText::new(tree.path(id).display().to_string()).weak().small()).wrap());
        ui.add_space(4.0);
        egui::Grid::new("details").num_columns(2).spacing(vec2(16.0, 4.0)).show(ui, |ui| {
            ui.label(RichText::new("Size").weak());
            ui.label(RichText::new(util::bytes(n.size)).strong());
            ui.end_row();
            if id != ex.view {
                ui.label(RichText::new("Of this view").weak());
                ui.label(util::percent(n.size, view_size));
                ui.end_row();
            }
            if n.kind == Kind::Dir {
                ui.label(RichText::new("Contains").weak());
                ui.label(format!("{} files, {} folders", util::count(n.files), util::count(n.dirs)));
                ui.end_row();
            }
            if n.kind == Kind::File {
                ui.label(RichText::new("Type").weak());
                ui.label(n.category.label());
                ui.end_row();
            }
            if n.modified > 0 {
                ui.label(RichText::new("Modified").weak());
                ui.label(util::date(n.modified));
                ui.end_row();
            }
        });
        if n.kind != Kind::Free {
            ui.add_space(4.0);
            ui.horizontal_wrapped(|ui| {
                if ui.button("Show in Explorer").clicked() {
                    actions.push(Action::ShowInExplorer(id));
                }
                if ui.button("Copy path").clicked() {
                    actions.push(Action::CopyPath(id));
                }
                if n.parent.is_some() && ex.deleting.is_none() && ui.button("🗑 Recycle").clicked() {
                    actions.push(Action::AskDelete(id));
                }
            });
        }
    });
}

/// Colour legend, laid out by hand so it always wraps to the current width
/// (a nested panel would remember its widest size and block shrinking the sidebar).
struct Legend {
    items: Vec<(Category, std::sync::Arc<egui::Galley>, egui::Pos2)>,
    height: f32,
}

impl Legend {
    fn new(ui: &egui::Ui, width: f32) -> Self {
        let (swatch, gap_x, row_h) = (14.0, 12.0, 18.0);
        let (mut x, mut y) = (0.0, 0.0);
        let mut items = Vec::new();
        for c in Category::ALL {
            let g = ui.painter().layout_no_wrap(c.label().to_owned(), FontId::proportional(11.0), ui.visuals().text_color());
            let w = swatch + g.size().x;
            if x > 0.0 && x + w > width {
                x = 0.0;
                y += row_h;
            }
            items.push((c, g, pos2(x, y)));
            x += w + gap_x;
        }
        Legend { items, height: y + row_h }
    }

    fn show(self, ui: &mut egui::Ui) {
        let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), self.height), Sense::hover());
        let p = ui.painter();
        for (c, g, off) in self.items {
            let at = rect.min + off.to_vec2();
            p.rect_filled(Rect::from_min_size(at + vec2(0.0, 4.0), vec2(10.0, 10.0)), 2.0, c.color());
            p.galley(at + vec2(14.0, 9.0 - g.size().y / 2.0), g, ui.visuals().text_color());
        }
    }
}

fn node_menu(ui: &mut egui::Ui, tree: &Tree, id: NodeId, actions: &mut Vec<Action>) {
    let n = tree.node(id);
    ui.label(RichText::new(&*n.name).strong());
    ui.separator();
    if n.kind == Kind::Free {
        ui.label(RichText::new("Unused space on this drive").weak());
        return;
    }
    if n.kind == Kind::Dir && ui.button("🔍 Zoom in").clicked() {
        actions.push(Action::Zoom(id));
        ui.close_menu();
    }
    if ui.button("Show in Explorer").clicked() {
        actions.push(Action::ShowInExplorer(id));
        ui.close_menu();
    }
    if ui.button("Copy path").clicked() {
        actions.push(Action::CopyPath(id));
        ui.close_menu();
    }
    if n.parent.is_some() {
        ui.separator();
        if ui.button("🗑 Move to Recycle Bin…").clicked() {
            actions.push(Action::AskDelete(id));
            ui.close_menu();
        }
    }
}

fn delete_dialog(ctx: &egui::Context, ex: &mut Explorer) {
    let Some(id) = ex.confirm_delete else { return };
    let n = ex.tree.node(id);
    let path = ex.tree.path(id);
    let mut close = false;
    let mut confirm = false;
    egui::Window::new("Move to Recycle Bin?")
        .collapsible(false)
        .resizable(false)
        .anchor(Align2::CENTER_CENTER, [0.0, 0.0])
        .show(ctx, |ui| {
            ui.set_max_width(420.0);
            ui.label(RichText::new(format!("{}  ({})", n.name, util::bytes(n.size))).strong());
            ui.add(egui::Label::new(RichText::new(path.display().to_string()).weak().small()).wrap());
            if n.kind == Kind::Dir {
                ui.label(format!("Contains {} files in {} folders.", util::count(n.files), util::count(n.dirs)));
            }
            ui.add_space(4.0);
            ui.label(RichText::new("You can restore it from the Recycle Bin. Space is only freed once the bin is emptied.").small());
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                let btn = egui::Button::new(RichText::new("Move to Recycle Bin").color(Color32::WHITE))
                    .fill(Color32::from_rgb(225, 29, 72));
                if ui.add(btn).clicked() {
                    confirm = true;
                }
                if ui.button("Cancel").clicked() {
                    close = true;
                }
            });
        });
    if ctx.input(|i| i.key_pressed(Key::Escape)) {
        close = true;
    }
    if confirm {
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let _ = tx.send(trash::delete(&path).map_err(|e| e.to_string()));
        });
        ex.deleting = Some((id, rx));
        close = true;
    }
    if close {
        ex.confirm_delete = None;
    }
}

fn breadcrumbs(ui: &mut egui::Ui, ex: &Explorer, actions: &mut Vec<Action>) {
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing.x = 2.0;
        let chain = ex.tree.chain(ex.view);
        for (i, &id) in chain.iter().enumerate() {
            if i > 0 {
                ui.label(RichText::new("›").weak());
            }
            let name = &*ex.tree.node(id).name;
            let current = id == ex.view;
            let text = if current { RichText::new(name).strong() } else { RichText::new(name) };
            if ui.add(egui::Button::new(text).frame(current)).clicked() && !current {
                actions.push(Action::Zoom(id));
            }
        }
        ui.label(RichText::new(format!("  {}", util::bytes(ex.tree.node(ex.view).size))).weak());
    });
}

fn map_panel(ctx: &egui::Context, ex: &mut Explorer, mode: ColorMode, show_free: bool, actions: &mut Vec<Action>) {
    egui::CentralPanel::default().show(ctx, |ui| {
        breadcrumbs(ui, ex, actions);
        ui.add_space(2.0);

        let (area, resp) = ui.allocate_exact_size(ui.available_size(), Sense::click());
        ex.map_rect = area;
        let key = (
            ex.view,
            [area.min.x as i32, area.min.y as i32, area.max.x as i32, area.max.y as i32],
            show_free,
            ex.generation,
        );
        if ex.layout_key != Some(key) {
            ex.layout = Layout::build(&ex.tree, ex.view, area, show_free);
            ex.layout_key = Some(key);
        }

        // Animation transform
        let now = ui.input(|i| i.time);
        let mut xf = Xform::identity(area);
        if let Some(a) = &ex.anim {
            let t = ((now - a.start) / ANIM_SECS).clamp(0.0, 1.0) as f32;
            if t >= 1.0 {
                ex.anim = None;
            } else {
                let e = 1.0 - (1.0 - t).powi(3); // ease-out cubic
                xf.to = Rect::from_min_max(a.from.min.lerp(area.min, e), a.from.max.lerp(area.max, e));
                ctx.request_repaint();
            }
        }
        let animating = ex.anim.is_some();

        // Hit testing
        let tree = &ex.tree;
        let layout = &ex.layout;
        let hovered = resp.hover_pos().filter(|_| !animating).and_then(|p| layout.hit(xf.inv(p)).map(|i| (i, p)));
        let target = hovered.and_then(|(i, p)| zoom_target(tree, layout, ex.view, i, xf.inv(p)));

        let highlight = ex
            .list_hover
            .and_then(|id| layout.find(tree, id))
            .or_else(|| target.and_then(|t| layout.find(tree, t)))
            .or(hovered.map(|(i, _)| i))
            .map(|i| layout.items[i].rect);
        let selected = ex.selected.and_then(|id| layout.find(tree, id)).map(|i| layout.items[i].rect);

        let painter = ui.painter_at(area);
        Paint { tree, layout, xf, mode, dark: ui.visuals().dark_mode }.paint(&painter, highlight, selected);

        // Clicks
        if resp.clicked() {
            match (target, hovered) {
                (Some(t), _) => actions.push(Action::Zoom(t)),
                (None, Some((i, _))) => {
                    let it = &layout.items[i];
                    let sel = (it.rest == 0 && tree.node(it.id).kind == Kind::File).then_some(it.id);
                    actions.push(Action::Select(sel));
                }
                _ => actions.push(Action::Select(None)),
            }
        }
        if resp.secondary_clicked() {
            ex.ctx_node = hovered.map(|(i, _)| layout.items[i]).filter(|it| it.rest == 0).map(|it| it.id);
        }
        if let Some(id) = ex.ctx_node {
            resp.context_menu(|ui| node_menu(ui, tree, id, actions));
        }

        // Keyboard / mouse navigation
        let (back, forward, up, scroll) = ui.input(|i| {
            (
                i.pointer.button_pressed(PointerButton::Extra1) || (i.modifiers.alt && i.key_pressed(Key::ArrowLeft)),
                i.pointer.button_pressed(PointerButton::Extra2) || (i.modifiers.alt && i.key_pressed(Key::ArrowRight)),
                i.key_pressed(Key::Backspace),
                i.raw_scroll_delta.y,
            )
        });
        if ex.confirm_delete.is_none() {
            if back {
                actions.push(Action::Back);
            } else if forward {
                actions.push(Action::Forward);
            } else if up {
                actions.push(Action::Up);
            }
        }
        if resp.hovered() && !animating {
            ex.scroll_acc += scroll;
            if ex.scroll_acc > 60.0 {
                if let Some(t) = target {
                    actions.push(Action::Zoom(t));
                }
                ex.scroll_acc = 0.0;
            } else if ex.scroll_acc < -60.0 {
                actions.push(Action::Up);
                ex.scroll_acc = 0.0;
            }
        }

        // Hover card
        if let Some((i, _)) = hovered {
            let it = layout.items[i];
            let view_size = tree.node(ex.view).size;
            resp.on_hover_ui_at_pointer(|ui| {
                ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Extend);
                if it.rest > 0 {
                    ui.label(format!("{} small items in {}", util::count(it.rest as u64), tree.node(it.id).name));
                    return;
                }
                let n = tree.node(it.id);
                ui.label(RichText::new(&*n.name).strong());
                ui.label(format!("{}  •  {} of view", util::bytes(n.size), util::percent(n.size, view_size)));
                if n.kind == Kind::Dir {
                    ui.label(RichText::new(format!("{} files", util::count(n.files))).weak());
                }
                if let Some(t) = target {
                    ui.label(RichText::new(format!("Click to open {}", tree.node(t).name)).weak().small());
                }
            });
        }
    });
}

/// Which folder a click at `pos` (layout space) zooms into: a folder's header
/// opens that folder, anywhere else opens the top-level folder under the cursor.
fn zoom_target(tree: &Tree, layout: &Layout, view: NodeId, idx: usize, pos: egui::Pos2) -> Option<NodeId> {
    let it = &layout.items[idx];
    if it.rest == 0 && it.header && pos.y < it.rect.min.y + HEADER_H {
        return Some(it.id);
    }
    let mut node = it.id;
    if node == view {
        return None;
    }
    while let Some(p) = tree.node(node).parent {
        if p == view {
            break;
        }
        node = p;
    }
    let n = tree.node(node);
    (n.kind == Kind::Dir && !n.children.is_empty()).then_some(node)
}
