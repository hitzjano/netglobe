//! The window: map with arcs, list, details and dialogs.

use std::collections::{BTreeMap, BTreeSet};
use std::ops::RangeInclusive;
use std::sync::Arc;
use std::sync::atomic::Ordering::Relaxed;
use std::time::{Duration, Instant};

use eframe::egui::text::{LayoutJob, TextWrapping};
use eframe::egui::{
    self, Align, Align2, Color32, ComboBox, Context, CornerRadius, CursorIcon, FontId, Grid, Id, Layout, Modal, Panel,
    Pos2, ProgressBar, Rect, RichText, ScrollArea, Sense, Shape, Stroke, StrokeKind, TextEdit, Ui, pos2, vec2,
};

use crate::capture::{State, Transport};
use crate::geo::{self, GeoDb};
use crate::ipfilter::Scope;
use crate::laser;
use crate::learn::{self, Page};
use crate::logo::{self, Logo};
use crate::map::{self, City, Map};
use crate::model::{self, Category, ColorBy, Connection, Group, GroupKey, ProgramColors, Side};
use crate::projection::{self, Camera, Globe, View};
use crate::services::{self, Kind};
use crate::settings::{Home, Settings, Theme};
use crate::timing::{self, bytes, clock, milliseconds};
use crate::worker::{self, Download, Shared, lock};

/// Frames per second of the arc animation. More would look only slightly smoother but cost more CPU.
const FRAME: Duration = Duration::from_millis(50);
/// From this zoom on all ends of arcs have a name.
const ROW: f32 = 60.0;
const DB_IP: &str = "https://db-ip.com";

#[derive(Clone, PartialEq)]
enum Selection {
    Connection(u64),
    Group(GroupKey),
}

#[derive(Clone, Copy, PartialEq)]
enum Sort {
    Newest,
    Program,
}

/// Which kinds of traffic are shown.
#[derive(Clone, Default, PartialEq)]
struct TrafficFilter {
    /// Each `None` for both.
    side: Option<Side>,
    transport: Option<Transport>,
    /// Empty for all.
    kinds: BTreeSet<Kind>,
}

impl TrafficFilter {
    fn allows(&self, c: &Connection) -> bool {
        self.transport.is_none_or(|t| t == c.key.transport) && self.allows_side(c) && self.allows_kind(c.kind)
    }

    fn allows_side(&self, c: &Connection) -> bool {
        self.side.is_none_or(|s| s == Side::of(c.scope))
    }

    fn allows_kind(&self, kind: Kind) -> bool {
        self.kinds.is_empty() || self.kinds.contains(&kind)
    }

    fn toggle(&mut self, kind: Kind) {
        if !self.kinds.remove(&kind) {
            self.kinds.insert(kind);
        }
    }

    fn label(&self) -> String {
        let kinds: Vec<&str> = self.kinds.iter().map(|k| k.label()).collect();
        let side = self.side.map(Side::label);
        let rough: Vec<&str> = side.into_iter().chain(self.transport.map(Transport::label)).collect();
        match (rough.join(" "), kinds.join(", ")) {
            (rough, kinds) if rough.is_empty() && kinds.is_empty() => "All traffic".into(),
            (rough, kinds) if kinds.is_empty() => format!("Only {rough}"),
            (rough, kinds) if rough.is_empty() => kinds,
            (rough, kinds) => format!("{rough}: {kinds}"),
        }
    }
}

/// Reads "22", "80, 443" or "8000-8100". `None` if it is something else.
fn parse_ports(text: &str) -> Option<Vec<RangeInclusive<u16>>> {
    text.split([',', ' '])
        .filter(|part| !part.is_empty())
        .map(|part| match part.split_once('-') {
            Some((from, to)) => Some(from.parse().ok()?..=to.parse().ok()?).filter(|r| !r.is_empty()),
            None => part.parse().ok().map(|port| port..=port),
        })
        .collect()
}

/// Either end counts: 22 finds the SSH server you use as well as somebody connected to yours. No ports means all.
fn matches_ports(c: &Connection, ports: &[RangeInclusive<u16>]) -> bool {
    let has = |port: u16| ports.iter().any(|r| r.contains(&port));
    ports.is_empty() || has(c.key.local.1) || c.key.remote.is_some_and(|(_, port)| has(port))
}

/// One line in the list.
enum Row {
    /// Index of the connection.
    Connection(usize),
    /// UDP sockets of one program without a visible destination.
    Hidden { program: Option<String>, pid: Option<u32>, ports: Vec<u16> },
}

struct Picker {
    search: String,
    cities: Vec<City>,
}

impl Picker {
    fn new() -> Self {
        Self { search: String::new(), cities: map::cities() }
    }
}

pub struct App {
    demo: bool,
    /// There is no graphics card, the processor draws everything.
    software_rendering: bool,
    shared: Arc<Shared>,
    settings: Settings,
    home: Option<Home>,
    map: Map,
    logo: Logo,
    cities: Vec<City>,
    view: View,
    globe: Globe,
    /// The globe turns towards this place.
    turn_to: Option<(f64, f64)>,
    connections: Arc<Vec<Connection>>,
    program_colors: ProgramColors,
    error: Option<String>,
    paused_at: Option<Instant>,
    search: String,
    /// What is typed into the port field, and its meaning. Empty if it is not valid.
    port_text: String,
    ports: Vec<RangeInclusive<u16>>,
    program: Option<String>,
    traffic: TrafficFilter,
    sort: Sort,
    selected: Option<Selection>,
    scroll_to_selected: bool,
    picker: Option<Picker>,
    ask_database: bool,
    learn: bool,
    page: Page,
    about: bool,
}

impl App {
    pub fn new(cc: &eframe::CreationContext<'_>, demo: bool) -> Self {
        let ctx = cc.egui_ctx.clone();
        let shared = worker::start(demo, move || ctx.request_repaint());
        let settings = if demo { Settings::default() } else { Settings::load() };
        shared.ping.store(settings.ping == Some(true), Relaxed);
        let home = if demo { Some(crate::demo::home()) } else { settings.home.clone() };
        let no_database = || crate::settings::data_dir().and_then(|d| GeoDb::open(&d)).is_none();
        let app = Self {
            demo,
            software_rendering: software_rendering(cc),
            shared,
            picker: home.is_none().then(Picker::new),
            ask_database: !demo && !settings.database_declined && no_database(),
            globe: globe_over(home.as_ref()),
            turn_to: None,
            home,
            settings,
            map: Map::new(),
            logo: Logo::default(),
            cities: map::cities().into_iter().filter(|c| c.rank <= 6).collect(),
            view: View::default(),
            connections: Arc::default(),
            program_colors: ProgramColors::default(),
            error: None,
            paused_at: None,
            search: String::new(),
            port_text: String::new(),
            ports: Vec::new(),
            program: None,
            traffic: TrafficFilter::default(),
            sort: Sort::Newest,
            selected: None,
            scroll_to_selected: false,
            learn: false,
            page: Page::Start,
            about: false,
        };
        app.use_theme(&cc.egui_ctx);
        app
    }

    fn use_theme(&self, ctx: &Context) {
        style(ctx, self.settings.theme);
        ctx.send_viewport_cmd(egui::ViewportCommand::Icon(Some(Arc::new(logo::window_icon(self.settings.theme)))));
    }

    fn save(&mut self) {
        if !self.demo
            && let Err(e) = self.settings.save()
        {
            self.error = Some(e);
        }
    }

    fn download(&mut self, ctx: &Context) {
        let ctx = ctx.clone();
        worker::start_download(&self.shared, move || ctx.request_repaint());
    }

    fn color(&self, c: &Connection) -> Color32 {
        rgb(Category::of(c, self.settings.colors).color(&self.program_colors))
    }

    fn in_scope(&self, c: &Connection) -> bool {
        match c.scope {
            Scope::Public => true,
            Scope::Local | Scope::Multicast | Scope::Loopback => {
                self.settings.list_local || self.traffic.side == Some(Side::Local)
            }
            Scope::Reserved => false,
        }
    }

    /// Search, port and program filter.
    fn matches(&self, c: &Connection) -> bool {
        self.program.as_ref().is_none_or(|p| c.program() == p) && self.matches_text(c)
    }

    fn matches_text(&self, c: &Connection) -> bool {
        matches_search(c, &self.search) && matches_ports(c, &self.ports)
    }

    fn visible(&self, c: &Connection) -> bool {
        c.key.remote.is_some() && self.in_scope(c) && self.matches(c) && self.traffic.allows(c)
    }

    fn rows(&self) -> Vec<Row> {
        let mut shown: Vec<usize> =
            (0..self.connections.len()).filter(|i| self.visible(&self.connections[*i])).collect();
        match self.sort {
            Sort::Newest => shown.reverse(),
            Sort::Program => shown.sort_by_key(|i| {
                let c = &self.connections[*i];
                (c.program.is_none(), c.program().to_lowercase(), c.id)
            }),
        }
        let mut rows: Vec<Row> = shown.into_iter().map(Row::Connection).collect();
        if self.settings.show_unknown_peers {
            let mut sockets: BTreeMap<(Option<String>, Option<u32>), Vec<u16>> = BTreeMap::new();
            for c in self.connections.iter() {
                // Nobody knows whether these are local or external.
                if self.traffic.side.is_none()
                    && c.key.remote.is_none()
                    && c.ended.is_none()
                    && c.scope != Scope::Loopback
                    && self.matches(c)
                    && self.traffic.allows(c)
                {
                    sockets.entry((c.program.clone(), c.pid)).or_default().push(c.key.local.1);
                }
            }
            rows.extend(sockets.into_iter().map(|((program, pid), mut ports)| {
                ports.sort_unstable();
                ports.dedup();
                Row::Hidden { program, pid, ports }
            }));
        }
        rows
    }

    fn is_selected(&self, c: &Connection) -> bool {
        match &self.selected {
            Some(Selection::Connection(id)) => c.id == *id,
            Some(Selection::Group(key)) => {
                c.geo.place.as_ref().is_some_and(|p| model::spot(p) == key.spot)
                    && Category::of(c, self.settings.colors) == key.category
            }
            None => false,
        }
    }

    fn set_ping(&mut self, on: bool) {
        self.settings.ping = Some(on);
        self.shared.ping.store(on, Relaxed);
        self.save();
    }

    fn animate(&self) -> bool {
        self.settings.animate.unwrap_or(!self.software_rendering)
    }

    fn toggle_pause(&mut self) {
        self.paused_at = if self.paused_at.is_some() { None } else { Some(Instant::now()) };
        self.shared.paused.store(self.paused_at.is_some(), Relaxed);
    }
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut Ui, _frame: &mut eframe::Frame) {
        if self.paused_at.is_none() {
            match &*lock(&self.shared.connections) {
                Ok(connections) => self.connections = connections.clone(),
                Err(e) => self.error = Some(format!("Cannot read the connections: {e}")),
            }
        }
        for c in self.connections.iter() {
            if let Some(program) = &c.program {
                self.program_colors.assign(program);
            }
        }
        // The selected connection may be gone or filtered out.
        if self.selected.is_some() && !self.connections.iter().any(|c| self.is_selected(c) && self.visible(c)) {
            self.selected = None;
        }
        let now = self.paused_at.unwrap_or_else(Instant::now);
        Panel::top("top").show(ui, |ui| self.top_bar(ui));
        Panel::bottom("status").show(ui, |ui| self.status_bar(ui));
        Panel::right("list").default_size(410.0).size_range(330.0..=640.0).show(ui, |ui| self.side(ui, now));
        egui::CentralPanel::default().frame(egui::Frame::NONE.fill(self.back())).show(ui, |ui| self.map(ui, now));
        self.dialogs(&ui.ctx().clone());
    }
}

// Bars -----------------------------------------------------------------------------------------------------------------

impl App {
    fn top_bar(&mut self, ui: &mut Ui) {
        ui.add_space(4.0);
        ui.horizontal_wrapped(|ui| {
            self.logo.show(ui, self.settings.theme, 32.0);
            if self.demo {
                ui.label(RichText::new("DEMO, invented data").small().color(Color32::BLACK).background_color(AMBER));
            }
            ui.separator();
            ui.add(
                TextEdit::singleline(&mut self.search).hint_text("Search program, address, place").desired_width(180.0),
            );
            self.port_field(ui);
            let mut programs: Vec<&str> =
                self.connections.iter().filter(|c| self.in_scope(c)).map(Connection::program).collect();
            programs.sort_by_key(|p| p.to_lowercase());
            programs.dedup();
            let mut chosen = self.program.clone();
            ComboBox::from_id_salt("program")
                .width(150.0)
                .selected_text(chosen.as_deref().unwrap_or("All programs"))
                .show_ui(ui, |ui| {
                    ui.selectable_value(&mut chosen, None, "All programs");
                    for p in programs {
                        ui.selectable_value(&mut chosen, Some(p.to_owned()), p);
                    }
                });
            self.program = chosen;
            self.traffic_menu(ui);
            ui.separator();
            ui.label("Color:");
            let before = self.settings.colors;
            ui.selectable_value(&mut self.settings.colors, ColorBy::Side, "Local/external")
                .on_hover_text("Blue: this PC and your home network. Red: the internet.");
            ui.selectable_value(&mut self.settings.colors, ColorBy::Protocol, "Protocol");
            ui.selectable_value(&mut self.settings.colors, ColorBy::Program, "Program");
            if before != self.settings.colors {
                if matches!(self.selected, Some(Selection::Group(_))) {
                    self.selected = None;
                }
                self.save();
            }
            ui.separator();
            let paused = self.paused_at.is_some();
            let pause = ui.selectable_label(paused, if paused { "Resume" } else { "Pause" });
            if pause.on_hover_text("Freeze the picture to look at it calmly").clicked() {
                self.toggle_pause();
            }
            if ui.selectable_label(self.learn, "How traffic works").clicked() {
                self.learn = !self.learn;
            }
            ui.menu_button("Menu", |ui| self.menu(ui));
        });
        ui.add_space(4.0);
    }

    fn port_field(&mut self, ui: &mut Ui) {
        let parsed = parse_ports(&self.port_text);
        let mut edit = TextEdit::singleline(&mut self.port_text).hint_text("Port").desired_width(62.0);
        if parsed.is_none() {
            edit = edit.text_color(Color32::LIGHT_RED);
        }
        let mut hint = "Show only these ports, for example 22, or 80,443, or 8000-8100.".to_owned();
        match &parsed {
            None => hint += "\nThis is not a port number between 0 and 65535, so it is ignored.",
            Some(ports) => {
                for port in ports.iter().filter(|r| r.start() == r.end()).map(|r| *r.start()) {
                    for transport in [Transport::Tcp, Transport::Udp] {
                        if let Some((name, _)) = services::port_name(transport, port) {
                            hint += &format!("\n{port} {}: {name}", transport.label());
                        }
                    }
                }
            }
        }
        ui.add(edit).on_hover_text(hint);
        // Parse again, the text may just have changed.
        self.ports = parse_ports(&self.port_text).unwrap_or_default();
    }

    fn traffic_menu(&mut self, ui: &mut Ui) {
        let filter = &mut self.traffic;
        ComboBox::from_id_salt("traffic")
            .width(130.0)
            .height(520.0)
            .truncate()
            .selected_text(filter.label())
            // Stay open, so that several kinds can be chosen.
            .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
            .show_ui(ui, |ui| {
                ui.radio_value(&mut filter.side, None, "Local and external");
                for side in [Side::External, Side::Local] {
                    let text = RichText::new(format!("Only {}", side.label().to_lowercase())).color(rgb(side.color()));
                    ui.radio_value(&mut filter.side, Some(side), text);
                }
                ui.separator();
                ui.radio_value(&mut filter.transport, None, "TCP and UDP");
                ui.radio_value(&mut filter.transport, Some(Transport::Tcp), "Only TCP");
                ui.radio_value(&mut filter.transport, Some(Transport::Udp), "Only UDP");
                ui.separator();
                let mut all = filter.kinds.is_empty();
                if ui.checkbox(&mut all, "All kinds").clicked() {
                    filter.kinds.clear();
                }
                for kind in Kind::ALL {
                    let mut on = filter.kinds.contains(&kind);
                    let text = RichText::new(kind.label()).color(rgb(kind.color()));
                    if ui.checkbox(&mut on, text).on_hover_text(kind.explanation()).clicked() {
                        filter.toggle(kind);
                    }
                }
            });
    }

    fn menu(&mut self, ui: &mut Ui) {
        let before = self.settings.clone();
        ui.checkbox(&mut self.settings.list_local, "Show local connections in the list");
        ui.checkbox(&mut self.settings.show_unknown_peers, "Show UDP with hidden destination");
        let mut animate = self.animate();
        let checkbox = ui.checkbox(&mut animate, "Animate arcs");
        if self.software_rendering {
            checkbox.clone().on_hover_text(
                "This computer draws without a graphics card, so the animation needs a lot of processor time.",
            );
        }
        if checkbox.changed() {
            self.settings.animate = Some(animate);
        }
        if before != self.settings {
            self.save();
        }
        if timing::PINGS && !self.demo {
            let mut ping = self.settings.ping == Some(true);
            if ui.checkbox(&mut ping, "Measure travel times (ping)").changed() {
                self.set_ping(ping);
            }
        }
        ui.separator();
        if !self.demo {
            if ui.button("Change my location…").clicked() {
                self.picker = Some(Picker::new());
                ui.close();
            }
            let month = lock(&self.shared.database).as_ref().map(|d| d.month.clone());
            let label = match &month {
                None => "Download location database…",
                Some(m) if *m < geo::current_month() => "Update location database…",
                Some(_) => "Location database is up to date",
            };
            let outdated = month.as_ref().is_none_or(|m| *m < geo::current_month());
            if ui.add_enabled(outdated, egui::Button::new(label)).clicked() {
                self.ask_database = true;
                ui.close();
            }
        }
        if ui.button("About").clicked() {
            self.about = true;
            ui.close();
        }
    }

    fn status_bar(&mut self, ui: &mut Ui) {
        ui.add_space(2.0);
        ui.horizontal(|ui| {
            let alive = || self.connections.iter().filter(|c| c.ended.is_none() && c.key.remote.is_some());
            let count = |t: Transport| alive().filter(|c| c.scope == Scope::Public && c.key.transport == t).count();
            ui.weak("This computer:").on_hover_text(
                "netglobe only sees the connections of the computer it runs on, not those of other devices in your home.",
            );
            let external = format!("{} TCP and {} UDP external", count(Transport::Tcp), count(Transport::Udp));
            ui.colored_label(rgb(Side::External.color()), external);
            let local = alive().filter(|c| Side::of(c.scope) == Side::Local).count();
            ui.colored_label(rgb(Side::Local.color()), format!("{local} local"));
            let failed = match &*lock(&self.shared.download) {
                Download::Running(p) => {
                    let (received, total) = (p.received.load(Relaxed) as f32, p.total.load(Relaxed) as f32);
                    let text = format!("Location database: {:.0} of {:.0} MB", received / 1e6, total / 1e6);
                    ui.add(ProgressBar::new(received / total.max(1.0)).desired_width(230.0).text(text));
                    if ui.small_button("Cancel").clicked() {
                        p.cancel.store(true, Relaxed);
                    }
                    ui.ctx().request_repaint_after(Duration::from_millis(250));
                    None
                }
                Download::Failed(e) => Some(e.clone()),
                Download::Idle => None,
            };
            if let Some(e) = failed.or(self.error.clone()) {
                ui.colored_label(Color32::LIGHT_RED, e);
                if ui.small_button("OK").clicked() {
                    self.error = None;
                    *lock(&self.shared.download) = Download::Idle;
                }
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.hyperlink_to("IP Geolocation by DB-IP", DB_IP);
                if !self.demo && lock(&self.shared.database).is_none() {
                    ui.colored_label(AMBER, "No location database: list only");
                }
            });
        });
        ui.add_space(2.0);
    }
}

// List and details -----------------------------------------------------------------------------------------------------

impl App {
    fn side(&mut self, ui: &mut Ui, now: Instant) {
        if self.selected.is_some() {
            Panel::bottom("details").resizable(true).default_size(330.0).min_size(260.0).show(ui, |ui| {
                ScrollArea::vertical().auto_shrink([false, true]).show(ui, |ui| self.details(ui, now));
            });
        }
        egui::CentralPanel::default().frame(egui::Frame::NONE).show(ui, |ui| self.list(ui, now));
    }

    fn list(&mut self, ui: &mut Ui, now: Instant) {
        let rows = self.rows();
        let connections = rows.iter().filter(|r| matches!(r, Row::Connection(_))).count();
        ui.add_space(4.0);
        let filtered = !self.search.is_empty()
            || !self.ports.is_empty()
            || self.program.is_some()
            || self.traffic != TrafficFilter::default();
        ui.horizontal(|ui| {
            ui.strong(format!("{connections} connection{}", if connections == 1 { "" } else { "s" }));
            if filtered && ui.small_button("Clear filters").clicked() {
                self.search.clear();
                self.port_text.clear();
                self.ports.clear();
                self.program = None;
                self.traffic = TrafficFilter::default();
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.selectable_value(&mut self.sort, Sort::Program, "By program");
                ui.selectable_value(&mut self.sort, Sort::Newest, "Newest");
            });
        });
        if timing::PINGS && !self.demo && self.settings.ping.is_none() {
            ui.horizontal_wrapped(|ui| {
                ui.colored_label(
                    AMBER,
                    "Show travel times? netglobe then pings each server you are connected to, twice a minute.",
                );
                for (label, answer) in [("Yes", true), ("No", false)] {
                    if ui.small_button(label).clicked() {
                        self.set_ping(answer);
                    }
                }
            });
        }
        // Somebody who filters for SSH is probably looking for the computer next door.
        let local = |c: &&Connection| {
            Side::of(c.scope) == Side::Local
                && c.key.remote.is_some()
                && c.ended.is_none()
                && self.matches(c)
                && self.traffic.allows(c)
        };
        let shown = self.settings.list_local || self.traffic.side.is_some();
        let hidden = if shown { 0 } else { self.connections.iter().filter(local).count() };
        if filtered && hidden > 0 {
            ui.horizontal(|ui| {
                ui.colored_label(AMBER, format!("{hidden} more local"));
                if ui.small_button("Show").clicked() {
                    self.settings.list_local = true;
                    self.save();
                }
            });
        }
        ui.separator();
        if rows.is_empty() {
            ui.add_space(20.0);
            let text = if filtered { "Nothing matches the filters." } else { "No connections right now." };
            ui.vertical_centered(|ui| ui.weak(text));
            return;
        }
        let mut area = ScrollArea::vertical().auto_shrink([false, false]);
        if std::mem::take(&mut self.scroll_to_selected) {
            let selected = |r: &Row| matches!(r, Row::Connection(i) if self.is_selected(&self.connections[*i]));
            if let Some(index) = rows.iter().position(selected) {
                area = area.vertical_scroll_offset(index as f32 * (ROW + ui.spacing().item_spacing.y));
            }
        }
        area.show_rows(ui, ROW, rows.len(), |ui, range| {
            for row in &rows[range] {
                match row {
                    Row::Connection(i) => self.connection_row(ui, *i, now),
                    Row::Hidden { program, pid, ports } => hidden_row(ui, program.as_deref(), *pid, ports),
                }
            }
        });
    }

    fn connection_row(&mut self, ui: &mut Ui, index: usize, now: Instant) {
        let c = &self.connections[index];
        let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), ROW), Sense::click());
        let selected = self.is_selected(c);
        let opacity = c.opacity(now) * 0.75 + 0.25;
        let color = self.color(c);
        let painter = ui.painter_at(rect);
        let background = if selected {
            color.gamma_multiply(0.22)
        } else if response.hovered() {
            Color32::from_white_alpha(10)
        } else {
            color.gamma_multiply(0.30 * c.glow(now))
        };
        painter.rect_filled(rect, 4.0, background);
        painter.rect_filled(Rect::from_min_size(rect.min, vec2(3.0, ROW)), 1.0, color.gamma_multiply(opacity));

        let bright = Color32::from_gray(228).gamma_multiply(opacity);
        let faint = Color32::from_gray(150).gamma_multiply(opacity);
        let small = FontId::proportional(12.0);
        let (left, right) = (rect.left() + 11.0, rect.right() - 6.0);
        let (first, second, third) = (rect.top() + 14.0, rect.top() + 32.0, rect.top() + 48.0);

        let age = match c.ended {
            Some(_) => "ended".to_owned(),
            None => format!("{}{}", if c.preexisting { ">" } else { "" }, duration(c.age(now))),
        };
        let age = painter.text(pos2(right, first), Align2::RIGHT_CENTER, age, small.clone(), faint);
        let badge = badge(&painter, pos2(age.left() - 8.0, first), c, opacity);
        let pid = c.pid.map_or(String::new(), |p| format!("  PID {p}"));
        let mut title = one_line(c.program(), FontId::proportional(14.0), bright, badge.left() - left - 8.0);
        title.append(&pid, 0.0, egui::TextFormat::simple(FontId::proportional(11.0), faint));
        paint_left(&painter, pos2(left, first), title);

        let place = match (&c.geo.place, c.scope) {
            (Some(place), _) => place.name(),
            (None, Scope::Public) => "unknown place".into(),
            (None, Scope::Loopback) => "this PC".into(),
            (None, _) => "local network".into(),
        };
        let place = painter.layout_job(one_line(&place, small.clone(), faint, rect.width() * 0.48));
        let start = right - place.size().x;
        painter.galley(pos2(start, second - place.size().y / 2.0), place, faint);
        let arrow = if c.incoming { "from" } else { "to" };
        let remote = format!("{arrow} {}", c.key.remote.map(address).unwrap_or_default());
        paint_left(&painter, pos2(left, second), one_line(&remote, small.clone(), faint, start - left - 8.0));

        let mut times = format!("{} {}", if c.preexisting { "before" } else { "started" }, clock(c.noticed));
        if let Some(sent) = c.traffic.and_then(|t| t.last_sent) {
            times += &format!("  ·  last sent {}", clock(sent));
        }
        let travel = c.round_trip().map_or(String::new(), milliseconds);
        let travel = painter.text(pos2(right, third), Align2::RIGHT_CENTER, travel, small.clone(), bright);
        paint_left(&painter, pos2(left, third), one_line(&times, small, faint, travel.left() - left - 8.0));

        let id = c.id;
        if response.on_hover_cursor(CursorIcon::PointingHand).clicked() {
            self.selected = if selected && matches!(self.selected, Some(Selection::Connection(_))) {
                None
            } else {
                self.bring_to_front(index);
                Some(Selection::Connection(id))
            };
        }
    }

    fn details(&mut self, ui: &mut Ui, now: Instant) {
        let connections = self.connections.clone();
        let members: Vec<&Connection> = connections.iter().filter(|c| self.is_selected(c)).collect();
        ui.add_space(4.0);
        match (&self.selected, members.as_slice()) {
            (Some(Selection::Group(_)), [first, _, ..]) => {
                let place = first.geo.place.as_ref().map(|p| p.name()).unwrap_or_default();
                self.details_title(ui, &format!("{} connections to {place}", members.len()));
                ui.weak("They share one arc because they go to the same place. Choose one for its story.");
                ui.add_space(4.0);
                for c in members {
                    let text = format!(
                        "{}  ·  {}  ·  {}  ·  {}{}",
                        c.program(),
                        c.kind.label(),
                        c.geo.network.as_deref().unwrap_or("unknown network"),
                        c.key.remote.map(address).unwrap_or_default(),
                        c.round_trip().map_or(String::new(), |t| format!("  ·  {}", milliseconds(t)))
                    );
                    if ui.link(text).clicked() {
                        self.selected = Some(Selection::Connection(c.id));
                    }
                }
            }
            (_, [c, ..]) => self.connection_details(ui, c, now),
            _ => {}
        }
        ui.add_space(6.0);
    }

    fn details_title(&mut self, ui: &mut Ui, text: &str) {
        ui.horizontal(|ui| {
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui.small_button("×").clicked() {
                    self.selected = None;
                }
                ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                    ui.add(egui::Label::new(RichText::new(text).size(15.0).strong()).truncate());
                });
            });
        });
    }

    fn connection_details(&mut self, ui: &mut Ui, c: &Connection, now: Instant) {
        self.details_title(ui, c.program());
        ui.label(story(c));
        let network = c.geo.network.as_deref().unwrap_or("Server");
        if c.scope == Scope::Public {
            learn::journey(ui, ["Your PC", "Router", "Provider", network]);
        }
        ui.label(RichText::new(c.kind.label()).strong().color(rgb(c.kind.color())));
        ui.label(c.kind.explanation());
        ui.add_space(6.0);
        Grid::new("details").num_columns(2).spacing([12.0, 5.0]).show(ui, |ui| {
            let mut line = |name: &str, value: String, hint: &str| {
                ui.weak(name).on_hover_text(hint);
                let value = match name {
                    "This PC" => RichText::new(value).color(rgb(Side::Local.color())),
                    "Other side" => RichText::new(value).color(rgb(Side::of(c.scope).color())),
                    _ => RichText::new(value),
                };
                ui.add(egui::Label::new(value).wrap()).on_hover_text(hint);
                ui.end_row();
            };
            if let Some(remote) = c.key.remote {
                let port = services::port_name(c.key.transport, remote.1).map_or(String::new(), |(n, _)| format!("  ({n})"));
                line("Other side", format!("{}{port}", address(remote)), "Address and port of the other computer. The address finds the computer, the port the program on it.");
            }
            if let Some(time) = c.round_trip() {
                let how = if c.traffic.is_some_and(|t| t.round_trip.is_some()) { "measured by the system on this connection" } else { "measured with a ping" };
                line("Travel time", format!("{} there and back", milliseconds(time)), &format!("How long a packet needs to the other side plus the answer back, {how}. One way is about half of it."));
            }
            let (word, hint) = if c.preexisting { ("before ", "It was already there when netglobe started.") } else { ("", "Time of day when netglobe noticed the connection.") };
            line("Started", format!("{word}{}", clock(c.noticed)), hint);
            if let Some(t) = &c.traffic {
                let at = |time: Option<std::time::SystemTime>, n| time.map_or("nothing yet".into(), |at| format!("{}  ({} in total)", clock(at), bytes(n)));
                line("Last sent", at(t.last_sent, t.sent), "Time of day when this PC last sent data on this connection.");
                line("Last received", at(t.last_received, t.received), "Time of day when data last arrived on this connection.");
            } else if cfg!(windows) && c.key.transport == Transport::Tcp {
                line("Last sent", "only shown to administrators".into(), "Windows gives these times only to programs that run as administrator. Everything else works without.");
            }
            line("This PC", address(c.key.local), "Your own end. For outgoing connections the system picks a random free port.");
            line("Program", format!("{}, PID {}", c.program(), c.pid.map_or("unknown".into(), |p| p.to_string())), if c.program.is_none() { "Without administrator rights the system does not tell who owns this one. That is common for system services and no sign of danger." } else { "The PID is the number the system gave the running program." });
            let (state, hint) = state(c);
            line("Transport", format!("{}, {}", c.key.transport.label(), if c.key.local.0.is_ipv4() { "IPv4" } else { "IPv6" }), "TCP checks that everything arrives, UDP just sends. See \"How traffic works\".");
            line("State", state.into(), hint);
            line("Seen for", format!("{}{}", duration(c.age(now)), if c.preexisting { " (older than netglobe's start)" } else { "" }), "Counted from the moment netglobe noticed it.");
            if let Some(network) = &c.geo.network {
                line("Network", network.clone(), "The company that runs the network of this address. Often a hosting company, not the maker of the program.");
            }
            if let Some(place) = &c.geo.place {
                line("Place", format!("{} (approximate)", place.name()), "From the DB-IP database. The country is often right, the city often is not.");
                if let Some(home) = &self.home {
                    let km = projection::distance_km((home.lat, home.lon), (place.lat, place.lon));
                    line("Distance", format!("{km:.0} km, light needs {:.1} ms there and back{}", km / 100.0, if c.round_trip().is_some_and(|t| t.as_secs_f64() * 1000.0 + 1.0 < km / 100.0) { ". The packets are faster than that, so the server must be closer than the map says." } else { "" }), "Light in a glass fiber travels about 200,000 km per second. A real ping is always longer: cables take detours and routers need time. If your ping is shorter than this, the server is somewhere else.");
                }
            }
        });
    }
}

fn story(c: &Connection) -> String {
    let name = c.program.as_deref().unwrap_or("A program the system does not name");
    let other = match c.scope {
        Scope::Loopback => Some("another program on this PC"),
        Scope::Multicast => Some("a group of devices in your local network"),
        Scope::Local => Some("a device in your local network"),
        _ => None,
    };
    match (other, c.incoming, c.key.transport) {
        (Some(other), true, _) => {
            return format!("{}{} connected to {name} on this PC.", other[..1].to_uppercase(), &other[1..]);
        }
        (Some(other), _, Transport::Tcp) => return format!("{name} opened a connection to {other}."),
        (Some(other), _, Transport::Udp) => return format!("{name} exchanges UDP packets with {other}."),
        _ => {}
    }
    let who = c.geo.network.as_deref().map_or("a server".to_owned(), |n| format!("a server of {n}"));
    let place = match &c.geo.place {
        Some(p) => format!(" near {}", p.name()),
        None => String::new(),
    };
    let program = c.program.as_deref().unwrap_or("A program the system does not name");
    match (c.incoming, c.key.transport) {
        (true, _) => format!(
            "Someone on {}{place} connected to {program} on this PC.",
            who.replace("a server of", "the network of")
        ),
        (false, Transport::Tcp) => format!("{program} opened a connection to {who}{place}."),
        (false, Transport::Udp) => format!("{program} exchanges UDP packets with {who}{place}."),
    }
}

fn state(c: &Connection) -> (&'static str, &'static str) {
    if c.ended.is_some() {
        return ("Ended", "The connection no longer exists.");
    }
    match c.state {
        State::Opening => ("Opening", "The first packet is out, the other side has not agreed yet."),
        State::Open => ("Open", "Both sides agreed to talk. That does not mean that data flows right now."),
        State::Closing => ("Closing", "One side said goodbye, the other is not done yet."),
        State::Stateless => ("None", "UDP knows no connections: packets are just sent."),
    }
}

fn hidden_row(ui: &mut Ui, program: Option<&str>, pid: Option<u32>, ports: &[u16]) {
    let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), ROW), Sense::hover());
    let painter = ui.painter_at(rect);
    let faint = Color32::from_gray(130);
    painter.rect_filled(Rect::from_min_size(rect.min, vec2(3.0, ROW)), 1.0, Color32::from_gray(80));
    let left = rect.left() + 11.0;
    let mut title = one_line(
        program.unwrap_or(model::UNKNOWN),
        FontId::proportional(14.0),
        Color32::from_gray(185),
        rect.width() - 80.0,
    );
    let pid = pid.map_or(String::new(), |p| format!("  PID {p}"));
    title.append(&pid, 0.0, egui::TextFormat::simple(FontId::proportional(11.0), faint));
    paint_left(&painter, pos2(left, rect.top() + 14.0), title);
    painter.text(
        pos2(rect.right() - 6.0, rect.top() + 14.0),
        Align2::RIGHT_CENTER,
        "UDP",
        FontId::proportional(11.0),
        faint,
    );
    let list: Vec<String> = ports.iter().map(u16::to_string).collect();
    let text = format!(
        "{} open port{}, destination hidden: {}",
        ports.len(),
        if ports.len() == 1 { "" } else { "s" },
        list.join(", ")
    );
    paint_left(
        &painter,
        pos2(left, rect.top() + 33.0),
        one_line(&text, FontId::proportional(12.0), faint, rect.width() - 20.0),
    );
    response.on_hover_text(
        "This program can send and receive UDP here, but the system does not say with whom. Many programs only wait for \
         answers this way; Firefox also uses it for HTTP/3.",
    );
}

fn matches_search(c: &Connection, search: &str) -> bool {
    let field = |text: &str, word: &str| text.to_lowercase().contains(word);
    let remote = c.key.remote.map(address).unwrap_or_default();
    let place = c.geo.place.as_ref().map(|p| p.name()).unwrap_or_default();
    let pid = c.pid.map_or(String::new(), |p| p.to_string());
    search.to_lowercase().split_whitespace().all(|word| {
        field(c.program(), word)
            || field(&remote, word)
            || field(&place, word)
            || field(c.geo.network.as_deref().unwrap_or(""), word)
            || field(c.kind.label(), word)
            || field(c.key.transport.label(), word)
            || pid == word
    })
}

// Map ------------------------------------------------------------------------------------------------------------------

struct DrawnArc {
    group: Group,
    points: Vec<Pos2>,
    /// Which points are not behind the globe.
    seen: Vec<bool>,
    /// The destination, unless it is behind the globe.
    end: Option<Pos2>,
    /// Number of connections to this place in all arcs.
    at_place: usize,
}

impl DrawnArc {
    fn distance(&self, p: Pos2) -> f32 {
        // The end point is a better target than the line, because all lines meet at home.
        let end = self.end.map_or(f32::INFINITY, |e| e.distance(p) - 4.0);
        visible_parts(&self.points, &self.seen).map(|part| projection::distance_to(part, p)).fold(end, f32::min)
    }
}

impl App {
    fn map(&mut self, ui: &mut Ui, now: Instant) {
        let rect = ui.max_rect();
        let response = ui.interact(rect, Id::unique("map"), Sense::click_and_drag());
        self.navigate(ui, rect, &response);
        let painter = ui.painter_at(rect);
        let camera = self.camera();
        painter.add(self.map.shape(ui.ctx(), camera, self.settings.theme, rect));

        let connections = self.connections.clone();
        let shown = connections.iter().enumerate().filter(|(_, c)| self.visible(c));
        let groups = model::group(shown, self.settings.colors);
        let home = self.home.as_ref().map(|h| (h.lon, h.lat));
        let mut arcs: Vec<DrawnArc> = groups
            .into_iter()
            .map(|group| {
                let to = (group.place.lon, group.place.lat);
                let (end, facing) = camera.place(rect, to.0, to.1);
                let end = (end, facing > 0.0);
                let points = home.map_or_else(|| vec![end, end], |h| camera.arc(rect, h, to, group.lane));
                let (points, seen) = points.into_iter().unzip();
                DrawnArc { group, points, seen, end: end.1.then_some(end.0), at_place: 0 }
            })
            .collect();

        for same_place in arcs.chunk_by_mut(|a, b| a.group.key.spot == b.group.key.spot) {
            let count = same_place.iter().map(|a| a.group.members.len()).sum();
            same_place.iter_mut().for_each(|a| a.at_place = count);
        }

        self.map_labels(&painter, rect, &arcs);

        let pointer = response.hover_pos();
        let hovered = pointer.and_then(|p| {
            let nearest =
                arcs.iter().enumerate().map(|(i, a)| (i, a.distance(p))).min_by(|a, b| a.1.total_cmp(&b.1))?;
            (nearest.1 < 7.0).then_some(nearest.0)
        });
        if response.clicked() {
            self.selected = hovered.map(|i| match arcs[i].group.members.as_slice() {
                [only] => Selection::Connection(connections[*only].id),
                _ => Selection::Group(arcs[i].group.key.clone()),
            });
            self.scroll_to_selected = hovered.is_some();
        }

        // Without focus the picture stands still, which saves most of the CPU time.
        let focused = ui.input(|i| i.focused);
        let moving = self.animate() && focused && self.paused_at.is_none();
        let time = if self.animate() { ui.input(|i| i.time) } else { 0.0 };
        let mut changing = false;
        for (i, arc) in arcs.iter().enumerate() {
            changing |= self.draw_arc(&painter, arc, &connections, now, time, Some(i) == hovered);
        }
        self.draw_ends(&painter, rect, &arcs, &connections, hovered);
        if let Some((h, facing)) = home.map(|h| camera.place(rect, h.0, h.1))
            && facing > 0.0
        {
            let blue = rgb(Side::Local.color());
            painter.circle_filled(h, 9.0, blue.gamma_multiply(0.35));
            painter.circle(h, 4.0, Color32::WHITE, Stroke::new(2.5, blue));
        }
        if let Some(arc) = hovered.map(|i| &arcs[i]) {
            self.tooltip(&response, arc, &connections);
        }
        self.legend(ui, rect);
        self.zoom_buttons(ui, rect);
        self.look_buttons(ui, rect);
        if focused && ((moving && !arcs.is_empty()) || (changing && self.paused_at.is_none())) {
            ui.ctx().request_repaint_after(FRAME);
        }
    }

    fn camera(&self) -> Camera {
        if self.settings.globe { Camera::Globe(self.globe) } else { Camera::Flat(self.view) }
    }

    fn night(&self) -> bool {
        self.settings.theme == Theme::NightVision
    }

    /// The color behind everything on the map.
    fn back(&self) -> Color32 {
        if self.night() { Color32::from_rgb(2, 12, 5) } else { map::OCEAN }
    }

    fn zoom(&mut self, rect: Rect, at: Pos2, factor: f32) {
        if self.settings.globe { self.globe.zoom_at(rect, at, factor) } else { self.view.zoom_at(rect, at, factor) }
    }

    /// Turns the globe so that the destination of a connection comes to the front.
    fn bring_to_front(&mut self, index: usize) {
        if let Some(place) = self.connections[index].geo.place.as_ref() {
            let (_, facing) = self.camera().place(Rect::ZERO, place.lon, place.lat);
            if facing < 0.35 {
                self.turn_to = Some((place.lon, place.lat));
            }
        }
    }

    fn navigate(&mut self, ui: &Ui, rect: Rect, response: &egui::Response) {
        self.view.clamp(rect);
        if response.dragged() {
            self.turn_to = None;
            if self.settings.globe {
                self.globe.drag(rect, response.drag_delta());
            } else {
                self.view.pan(rect, response.drag_delta());
            }
        }
        if let Some(target) = self.turn_to {
            let part = if self.animate() { 1.0 - (-8.0 * ui.input(|i| i.stable_dt.min(0.1))).exp() } else { 1.0 };
            if self.globe.approach(target, part.into()) {
                self.turn_to = None;
            }
            ui.ctx().request_repaint();
        }
        if let Some(pointer) = response.hover_pos() {
            let (scroll, pinch) = ui.input(|i| (i.smooth_scroll_delta.y, i.zoom_delta()));
            // Ctrl + wheel arrives as pinch.
            let factor = (scroll * 0.005).exp() * pinch;
            if factor != 1.0 {
                self.zoom(rect, pointer, factor);
            }
        }
        if response.double_clicked()
            && let Some(pointer) = response.interact_pointer_pos()
        {
            self.zoom(rect, pointer, 2.0);
        }
    }

    /// Map or globe, and the look of it.
    fn look_buttons(&mut self, ui: &mut Ui, rect: Rect) {
        let before = self.settings.clone();
        let area = Rect::from_min_size(rect.min + vec2(10.0, 10.0), vec2(300.0, 32.0));
        ui.scope_builder(egui::UiBuilder::new().max_rect(area), |ui| {
            let fill = ui.visuals().panel_fill.gamma_multiply(0.9);
            egui::Frame::new().fill(fill).corner_radius(6.0).inner_margin(4.0).show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.selectable_value(&mut self.settings.globe, false, "Map");
                    ui.selectable_value(&mut self.settings.globe, true, "Globe").on_hover_text("Drag to turn it");
                    ui.separator();
                    ui.selectable_value(&mut self.settings.theme, Theme::Classic, "Classic");
                    ui.selectable_value(&mut self.settings.theme, Theme::NightVision, "Night vision");
                });
            });
        });
        if before != self.settings {
            self.use_theme(ui.ctx());
            self.save();
        }
    }

    fn map_labels(&self, painter: &egui::Painter, rect: Rect, arcs: &[DrawnArc]) {
        let (camera, night) = (self.camera(), self.night());
        let level = camera.level(rect);
        // Keep the ends of the arcs and their names readable.
        let name = if camera.is_close() { vec2(150.0, 34.0) } else { vec2(16.0, 16.0) };
        let ends = arcs.iter().filter_map(|a| a.end);
        let mut taken: Vec<Rect> =
            ends.map(|e| Rect::from_center_size(e + vec2(0.0, name.y / 2.0 - 8.0), name)).collect();
        // Names of places near the edge of the globe would be squeezed together.
        let mut place = |(at, facing): (Pos2, f32), text: &str, size: f32, color: Color32, dot: bool| {
            if !rect.contains(at) || facing < 0.3 {
                return;
            }
            let galley = painter.layout_no_wrap(
                text.to_owned(),
                if night { mono(size - 1.0) } else { FontId::proportional(size) },
                color,
            );
            let corner = if dot { at + vec2(5.0, -galley.size().y / 2.0) } else { at - galley.size() / 2.0 };
            let area = Rect::from_min_size(corner, galley.size()).expand(3.0);
            if taken.iter().any(|t| t.intersects(area)) {
                return;
            }
            taken.push(area);
            if night {
                painter.rect_filled(area, 2.0, Color32::from_black_alpha(90));
            }
            if dot {
                painter.circle_filled(at, 1.5, color);
            }
            painter.galley(corner, galley, color);
        };
        for c in self.map.countries.iter().filter(|c| c.min_level <= level) {
            if self.settings.globe || c.lat > -60.0 {
                let color = if night { Color32::from_rgb(200, 240, 205) } else { Color32::from_rgb(98, 122, 150) };
                place(camera.place(rect, c.lon, c.lat), &c.name, 11.5, color, false);
            }
        }
        if level >= 3.6 {
            let rank = ((level - 3.0) * 1.6) as u8;
            for c in self.cities.iter().filter(|c| c.rank <= rank) {
                let color = if night { Color32::from_rgb(225, 250, 228) } else { Color32::from_rgb(128, 143, 163) };
                place(camera.place(rect, c.lon, c.lat), c.name, 11.0, color, true);
            }
        }
    }

    /// Returns whether it is still glowing or fading.
    fn draw_arc(
        &self,
        painter: &egui::Painter,
        arc: &DrawnArc,
        connections: &[Connection],
        now: Instant,
        time: f64,
        hovered: bool,
    ) -> bool {
        let members = || arc.group.members.iter().map(|i| &connections[*i]);
        let opacity = members().map(|c| c.opacity(now)).fold(0.0, f32::max);
        let glow = members().map(|c| c.glow(now)).fold(0.0, f32::max);
        let highlighted = hovered || members().any(|c| self.is_selected(c));
        let dimmed = self.selected.is_some() && !highlighted;
        let strength = opacity
            * if !dimmed {
                1.0
            } else if self.night() {
                0.6
            } else {
                0.25
            };
        let night = self.night();
        let color = rgb(arc.group.key.category.color(&self.program_colors));
        let size = 1.0 + (arc.group.members.len() as f32).ln() * 0.12 + if highlighted { 0.5 } else { 0.0 };
        let look = laser::Look { size, opacity: strength, glow: 1.0 + glow, on_bright: night };
        let mut mesh = egui::Mesh::default();
        let (points, seen, head) = line_and_head(arc, size);
        for part in visible_parts(&points, &seen) {
            let line: Vec<laser::Point> = part.iter().map(|p| (*p, color)).collect();
            if arc.group.only_udp {
                // UDP: separate packets that hurry along.
                let shift = if arc.group.only_incoming { -time * 22.0 } else { time * 22.0 };
                for dash in laser::dashes(&line, 9.0, 7.0, shift.rem_euclid(16.0) as f32) {
                    laser::beam(&dash, &look, &mut mesh);
                }
            } else {
                laser::beam(&line, &look, &mut mesh);
            }
        }
        painter.add(Shape::mesh(mesh));
        if let Some(head) = head {
            arrow_head(painter, head, size, color, strength);
        }
        if self.animate() {
            // Different start times, so that the lights do not move in step.
            let shift = f64::from((arc.group.key.spot.0 * 37 + arc.group.key.spot.1 * 17).rem_euclid(100)) / 100.0;
            let lights = arc.group.members.len().min(3);
            for n in 0..lights {
                let mut t = (time * 0.32 + shift + n as f64 / lights as f64).fract() as f32;
                if arc.group.only_incoming {
                    t = 1.0 - t;
                }
                if !arc.seen[(t * (arc.seen.len() - 1) as f32) as usize] {
                    continue;
                }
                let at = point_at(&arc.points, t);
                painter.circle_filled(at, 4.5 * size, color.gamma_multiply(0.35 * strength));
                painter.circle_filled(at, 1.9 * size, Color32::WHITE.gamma_multiply(0.9 * strength));
            }
        }
        if glow > 0.0
            && let Some(end) = arc.end
        {
            painter.circle_stroke(end, 5.0 + 22.0 * (1.0 - glow), Stroke::new(2.0, color.gamma_multiply(glow)));
        }
        glow > 0.0 || opacity < 1.0
    }

    /// One dot per place, with the number of connections.
    fn draw_ends(
        &self,
        painter: &egui::Painter,
        rect: Rect,
        arcs: &[DrawnArc],
        connections: &[Connection],
        hovered: Option<usize>,
    ) {
        for same_place in arcs.chunk_by(|a, b| a.group.key.spot == b.group.key.spot) {
            let Some(end) = same_place[0].end.filter(|e| rect.contains(*e)) else { continue };
            let count = same_place[0].at_place;
            let color = rgb(same_place[0].group.key.category.color(&self.program_colors));
            let radius = dot_radius(count);
            painter.circle(end, radius, color, Stroke::new(1.5, self.back()));
            if self.night() {
                brackets(painter, end, radius + 6.0);
            }
            let travel =
                same_place.iter().flat_map(|a| &a.group.members).filter_map(|i| connections[*i].round_trip()).min();
            let mut label = if count > 1 { count.to_string() } else { String::new() };
            if let Some(time) = travel {
                label += if label.is_empty() { "" } else { " · " };
                label += &milliseconds(time);
            }
            if !label.is_empty() {
                // On the side where no line arrives, otherwise it would cover the arrow head.
                let points = &same_place[0].points;
                let from_right = points[points.len() - 2].x > end.x;
                let (side, align) = if from_right { (-1.0, Align2::RIGHT_CENTER) } else { (1.0, Align2::LEFT_CENTER) };
                let gap = if self.night() { 10.0 } else { 4.0 };
                let at = end + vec2(side * (radius + gap), 0.0);
                shadowed(painter, self.night(), at, align, &label, 11.5, Color32::from_gray(225));
            }
            let is_hovered = hovered.is_some_and(|h| arcs[h].group.key.spot == same_place[0].group.key.spot);
            if is_hovered || self.camera().is_close() {
                let name = same_place[0].group.place.name();
                shadowed(
                    painter,
                    self.night(),
                    end + vec2(0.0, radius + 9.0),
                    Align2::CENTER_CENTER,
                    &name,
                    12.0,
                    Color32::WHITE,
                );
            }
        }
    }

    fn tooltip(&self, response: &egui::Response, arc: &DrawnArc, connections: &[Connection]) {
        let members = || arc.group.members.iter().map(|i| &connections[*i]);
        let travel = members().filter_map(Connection::round_trip).min();
        let sent = members().filter_map(|c| c.traffic?.last_sent).max();
        let mut lines: BTreeMap<(&str, &str), usize> = BTreeMap::new();
        for c in arc.group.members.iter().map(|i| &connections[*i]) {
            *lines.entry((c.program(), c.kind.label())).or_default() += 1;
        }
        response.clone().on_hover_cursor(CursorIcon::PointingHand).on_hover_ui_at_pointer(|ui| {
            ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Extend);
            ui.strong(arc.group.place.name());
            if let Some(time) = travel {
                ui.label(format!("{} there and back", milliseconds(time)));
            }
            if let Some(at) = sent {
                ui.label(format!("last sent {}", clock(at)));
            }
            for ((program, kind), count) in lines.iter().take(8) {
                ui.label(format!("{program}, {kind}{}", if *count > 1 { format!(" ×{count}") } else { String::new() }));
            }
        });
    }

    fn legend(&mut self, ui: &mut Ui, rect: Rect) {
        let mut counts: BTreeMap<Category, (usize, bool)> = BTreeMap::new();
        for c in self.connections.iter() {
            // What the legend itself switches stays listed, otherwise it could not be switched back.
            let allowed = match self.settings.colors {
                // Local connections are only in the list, on the map they would all be the one point of this PC.
                ColorBy::Side => {
                    Side::of(c.scope) == Side::External && self.matches(c) && self.traffic.allows_kind(c.kind)
                }
                ColorBy::Protocol => {
                    self.matches(c)
                        && self.traffic.allows_side(c)
                        && self.traffic.transport.is_none_or(|t| t == c.key.transport)
                }
                ColorBy::Program => self.matches_text(c) && self.traffic.allows(c),
            };
            if c.ended.is_none() && c.key.remote.is_some() && self.in_scope(c) && allowed {
                let entry = counts.entry(Category::of(c, self.settings.colors)).or_insert((0, true));
                entry.0 += 1;
                entry.1 &= c.key.transport == Transport::Udp;
            }
        }
        if counts.is_empty() {
            return;
        }
        // Solid lines first, then dashed ones, the most used on top.
        let mut entries: Vec<_> = counts.into_iter().collect();
        entries.sort_by_key(|(_, (count, udp))| (*udp, std::cmp::Reverse(*count)));
        let height = entries.len().min(12) as f32 * 20.0 + 60.0;
        let area = Rect::from_min_size(pos2(rect.left() + 10.0, rect.bottom() - height - 10.0), vec2(190.0, height));
        ui.scope_builder(egui::UiBuilder::new().max_rect(area), |ui| {
            egui::Frame::new()
                .fill(ui.visuals().panel_fill.gamma_multiply(0.9))
                .corner_radius(6.0)
                .inner_margin(8.0)
                .show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = 2.0;
                    ui.label(RichText::new("solid = TCP, dashed = UDP").small().weak());
                    ui.label(RichText::new("click a line to filter").small().weak());
                    for (category, (count, udp)) in entries.into_iter().take(12) {
                        self.legend_entry(ui, category, count, udp);
                    }
                });
        });
    }

    fn legend_entry(&mut self, ui: &mut Ui, category: Category, count: usize, udp: bool) {
        let off = match &category {
            Category::Side(side, transport) => {
                self.traffic.side.is_some_and(|s| s != *side) || self.traffic.transport.is_some_and(|t| t != *transport)
            }
            Category::Kind(kind) => !self.traffic.allows_kind(*kind),
            Category::Program(name) => {
                self.program.as_ref().is_some_and(|p| p != name.as_deref().unwrap_or(model::UNKNOWN))
            }
        };
        let (rect, response) = ui.allocate_exact_size(vec2(174.0, 18.0), Sense::click());
        let painter = ui.painter_at(rect);
        if response.hovered() {
            painter.rect_filled(rect, 3.0, Color32::from_white_alpha(14));
        }
        let color = rgb(category.color(&self.program_colors)).gamma_multiply(if off { 0.25 } else { 1.0 });
        let text = Color32::from_gray(if off { 95 } else { 210 });
        let y = rect.center().y;
        let line = [pos2(rect.left() + 2.0, y), pos2(rect.left() + 26.0, y)];
        if udp {
            painter.extend(Shape::dashed_line(&line, Stroke::new(3.0, color), 6.0, 3.0));
        } else {
            painter.line_segment(line, Stroke::new(3.0, color));
        }
        let both;
        let (name, hint) = match &category {
            Category::Side(side, transport) => {
                both = format!("{} {}", side.label(), transport.label());
                (both.as_str(), "To the internet. Click to show only these, and again to show all.")
            }
            Category::Kind(kind) => (kind.label(), kind.explanation()),
            Category::Program(Some(name)) => (name.as_str(), "Click to show only this program, and again to show all."),
            Category::Program(None) => (
                model::UNKNOWN,
                "The system does not tell who owns these. Common for system services, no sign of danger.",
            ),
        };
        paint_left(&painter, pos2(rect.left() + 33.0, y), one_line(name, FontId::proportional(12.5), text, 105.0));
        painter.text(pos2(rect.right() - 4.0, y), Align2::RIGHT_CENTER, count, FontId::proportional(12.5), text);
        let clicked = response.on_hover_cursor(CursorIcon::PointingHand).on_hover_text(hint).clicked();
        if clicked {
            match category {
                Category::Side(side, transport) => {
                    let wanted = (Some(side), Some(transport));
                    let off = (self.traffic.side, self.traffic.transport) == wanted;
                    (self.traffic.side, self.traffic.transport) = if off { (None, None) } else { wanted };
                }
                Category::Kind(kind) => self.traffic.toggle(kind),
                Category::Program(name) => {
                    let name = name.unwrap_or_else(|| model::UNKNOWN.into());
                    self.program = if self.program.as_ref() == Some(&name) { None } else { Some(name) };
                }
            }
        }
    }

    fn zoom_buttons(&mut self, ui: &mut Ui, rect: Rect) {
        let mut zoom = None;
        for (i, (label, factor)) in [("+", 1.6), ("−", 1.0 / 1.6), ("Fit", 0.0)].into_iter().enumerate() {
            let at = Rect::from_min_size(rect.right_top() + vec2(-40.0, 10.0 + i as f32 * 33.0), vec2(30.0, 30.0));
            if ui
                .put(
                    at,
                    egui::Button::new(RichText::new(label).size(if factor == 0.0 { 12.0 } else { 16.0 }))
                        .fill(ui.visuals().panel_fill),
                )
                .clicked()
            {
                zoom = Some(factor);
            }
        }
        match zoom {
            Some(0.0) if self.settings.globe => self.globe = globe_over(self.home.as_ref()),
            Some(0.0) => self.view = View::default(),
            Some(factor) => self.zoom(rect, rect.center(), factor),
            None => {}
        }
    }
}

// Dialogs --------------------------------------------------------------------------------------------------------------

impl App {
    fn dialogs(&mut self, ctx: &Context) {
        learn::show(ctx, &mut self.learn, &mut self.page);
        if self.picker.is_some() {
            self.pick_location(ctx);
        } else if self.ask_database {
            self.ask_for_database(ctx);
        } else if self.about {
            self.show_about(ctx);
        }
    }

    fn pick_location(&mut self, ctx: &Context) {
        let Some(picker) = &mut self.picker else { return };
        let mut chosen = None;
        let mut cancelled = false;
        let first_time = self.home.is_none();
        Modal::new(Id::unique("location")).show(ctx, |ui| {
            ui.set_width(400.0);
            ui.heading("Where are you?");
            ui.label("The arcs start at this place. It is only stored on this computer, netglobe does not ask any online service for it.");
            ui.add_space(6.0);
            let edit = TextEdit::singleline(&mut picker.search).hint_text("City or country").desired_width(f32::INFINITY);
            let response = ui.add(edit);
            if picker.search.is_empty() && !response.has_focus() {
                response.request_focus();
            }
            let found = find_cities(&picker.cities, &picker.search);
            ScrollArea::vertical().max_height(260.0).min_scrolled_height(260.0).auto_shrink([false, false]).show(ui, |ui| {
                for city in &found {
                    if ui.selectable_label(false, format!("{}, {}", city.name, city.country)).clicked() {
                        chosen = Some(Home { city: city.name.into(), country: city.country.into(), lat: city.lat, lon: city.lon });
                    }
                }
                if found.is_empty() {
                    ui.weak("Not in the list. Choose a bigger town nearby.");
                }
            });
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                ui.weak("Your town is missing? A bigger one nearby is fine.");
                if !first_time {
                    cancelled = ui.button("Cancel").clicked();
                }
            });
            if response.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) && let [city, ..] = found.as_slice() {
                chosen = Some(Home { city: city.name.into(), country: city.country.into(), lat: city.lat, lon: city.lon });
            }
        });
        if chosen.is_some() {
            self.home = chosen.clone();
            self.globe = globe_over(self.home.as_ref());
            self.settings.home = chosen;
            self.picker = None;
            self.save();
        } else if cancelled {
            self.picker = None;
        }
    }

    fn ask_for_database(&mut self, ctx: &Context) {
        let mut answer = None;
        Modal::new(Id::unique("database")).show(ctx, |ui| {
            ui.set_width(430.0);
            ui.heading("Download the location database?");
            ui.label(
                "To draw servers on the map, netglobe needs a table that says which address is used where. It comes from \
                 DB-IP and is looked up on this computer, so nobody learns which servers you use.",
            );
            ui.add_space(6.0);
            ui.label("• About 65 MB from download.db-ip.com (cities and network owners)");
            ui.label("• The only time netglobe itself uses the internet");
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 3.0;
                ui.label("• License:");
                ui.hyperlink_to("CC BY 4.0", "https://creativecommons.org/licenses/by/4.0/");
                ui.label("·");
                ui.hyperlink_to("IP Geolocation by DB-IP", DB_IP);
            });
            ui.add_space(6.0);
            ui.weak("Without it the list works, but there are no places and no arcs. You can load it later in the menu.");
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                if ui.button(RichText::new("Download").strong()).clicked() {
                    answer = Some(true);
                }
                if ui.button("Not now").clicked() {
                    answer = Some(false);
                }
            });
        });
        if let Some(yes) = answer {
            self.ask_database = false;
            self.settings.database_declined = !yes;
            self.save();
            if yes {
                self.download(ctx);
            }
        }
    }

    fn show_about(&mut self, ctx: &Context) {
        let database = match &*lock(&self.shared.database) {
            Some(d) if d.has_networks() => format!("DB-IP City Lite and ASN Lite, {}", d.month),
            Some(d) => format!("DB-IP City Lite, {}", d.month),
            None => "not installed".into(),
        };
        let mut close = false;
        let modal = Modal::new(Id::unique("about")).show(ctx, |ui| {
            ui.set_width(400.0);
            self.logo.show(ui, self.settings.theme, 64.0);
            ui.strong(format!("Version {}", env!("CARGO_PKG_VERSION")));
            ui.label("Shows which program talks to which server. It only watches: it blocks nothing, reads no contents and reports nothing to anybody.");
            ui.add_space(6.0);
            ui.hyperlink_to("Source code, MIT license", env!("CARGO_PKG_REPOSITORY"));
            ui.hyperlink_to("IP Geolocation by DB-IP (CC BY 4.0)", DB_IP);
            ui.hyperlink_to("Map: Natural Earth (public domain)", "https://www.naturalearthdata.com");
            ui.weak(format!("Location database: {database}"));
            ui.add_space(8.0);
            close = ui.button("Close").clicked();
        });
        if close || modal.should_close() {
            self.about = false;
        }
    }
}

/// Exact beginnings first, then bigger cities.
fn find_cities<'a>(cities: &'a [City], search: &str) -> Vec<&'a City> {
    let search = plain(search.trim());
    let mut found: Vec<(u8, &City)> = cities
        .iter()
        .filter_map(|c| {
            let (name, country) = (plain(c.name), plain(c.country));
            let full = format!("{name}, {country}");
            let quality = if name == search {
                0
            } else if name.starts_with(&search) || country.starts_with(&search) {
                1
            } else if full.contains(&search) {
                2
            } else {
                return None;
            };
            Some((quality, c))
        })
        .collect();
    found.sort_by_key(|(quality, c)| (*quality, std::cmp::Reverse(c.population)));
    found.into_iter().take(60).map(|(_, c)| c).collect()
}

/// Lower case without the most common accents, so that "zurich" and "Zürich" find the same city.
fn plain(text: &str) -> String {
    text.to_lowercase()
        .chars()
        .map(|c| match c {
            'à'..='å' | 'ā' | 'ă' | 'ą' => 'a',
            'ç' | 'ć' | 'č' => 'c',
            'è'..='ë' | 'ē' | 'ę' | 'ě' => 'e',
            'ì'..='ï' | 'ī' | 'ı' => 'i',
            'ñ' | 'ń' | 'ň' => 'n',
            'ò'..='ö' | 'ø' | 'ō' | 'ő' => 'o',
            'ś' | 'š' | 'ş' | 'ș' => 's',
            'ù'..='ü' | 'ū' | 'ů' | 'ű' => 'u',
            'ý' | 'ÿ' => 'y',
            'ź' | 'ż' | 'ž' => 'z',
            'ł' => 'l',
            'ř' => 'r',
            c => c,
        })
        .collect()
}

// Helpers --------------------------------------------------------------------------------------------------------------

const AMBER: Color32 = Color32::from_rgb(240, 190, 90);

fn globe_over(home: Option<&Home>) -> Globe {
    home.map_or(Globe::over(10.0, 30.0), |h| Globe::over(h.lon, h.lat))
}

fn style(ctx: &Context, theme: Theme) {
    let [panel, window, field, selection, accent, text] = match theme {
        Theme::Classic => [[16, 23, 34], [20, 28, 41], [9, 14, 22], [34, 80, 122], [110, 190, 255], [212, 212, 212]],
        Theme::NightVision => [[5, 14, 9], [8, 22, 14], [2, 8, 4], [18, 88, 44], [120, 235, 130], [196, 226, 202]],
    }
    .map(rgb);
    ctx.set_theme(egui::Theme::Dark);
    ctx.all_styles_mut(|s| {
        s.visuals.panel_fill = panel;
        s.visuals.window_fill = window;
        s.visuals.extreme_bg_color = field;
        s.visuals.selection.bg_fill = selection;
        s.visuals.hyperlink_color = accent;
        s.visuals.override_text_color = Some(text);
        s.spacing.item_spacing = vec2(8.0, 4.0);
    });
}

#[cfg(windows)]
fn software_rendering(cc: &eframe::CreationContext<'_>) -> bool {
    let adapter = cc.wgpu_render_state.as_ref().map(|s| s.adapter.get_info().device_type);
    adapter == Some(eframe::wgpu::DeviceType::Cpu)
}

#[cfg(not(windows))]
fn software_rendering(cc: &eframe::CreationContext<'_>) -> bool {
    use eframe::glow::{HasContext, RENDERER};
    // SAFETY: the context is current while the app is created, and reading a parameter changes nothing.
    let name = cc.gl.as_ref().map(|gl| unsafe { gl.get_parameter_string(RENDERER) }).unwrap_or_default().to_lowercase();
    ["llvmpipe", "softpipe", "swrast", "software"].iter().any(|s| name.contains(s))
}

fn rgb([r, g, b]: [u8; 3]) -> Color32 {
    Color32::from_rgb(r, g, b)
}

fn address((ip, port): (std::net::IpAddr, u16)) -> String {
    std::net::SocketAddr::new(ip, port).to_string()
}

fn duration(d: Duration) -> String {
    let s = d.as_secs();
    match s {
        0..60 => format!("{s}s"),
        60..3600 => format!("{}m {:02}s", s / 60, s % 60),
        _ => format!("{}h {:02}m", s / 3600, s % 3600 / 60),
    }
}

/// Text on a single line, cut with "…" at `width`.
pub fn one_line(text: &str, font: FontId, color: Color32, width: f32) -> LayoutJob {
    let mut job = LayoutJob::simple_singleline(text.to_owned(), font, color);
    job.wrap = TextWrapping::truncate_at_width(width.max(10.0));
    job
}

fn paint_left(painter: &egui::Painter, at: Pos2, job: LayoutJob) {
    let galley = painter.layout_job(job);
    painter.galley(at - vec2(0.0, galley.size().y / 2.0), galley, Color32::WHITE);
}

/// Size of the dot at a place with so many connections.
fn dot_radius(count: usize) -> f32 {
    3.0 + (count as f32).ln() * 1.3
}

/// The parts of a line in front of the globe.
fn visible_parts<'a>(points: &'a [Pos2], seen: &'a [bool]) -> impl Iterator<Item = &'a [Pos2]> {
    let mut start = 0;
    seen.chunk_by(|a, b| a == b).filter_map(move |run| {
        let from = start;
        start += run.len();
        let part = &points[from..start];
        (run[0] && part.len() > 1).then_some(part)
    })
}

/// The line up to its arrow head, and the tip and the back of that. The head is where the line arrives: at the other
/// side, or at this PC if the other side has called.
fn line_and_head(arc: &DrawnArc, size: f32) -> (Vec<Pos2>, Vec<bool>, Option<(Pos2, Pos2)>) {
    let (mut points, mut seen) = (arc.points.clone(), arc.seen.clone());
    let mut gap = dot_radius(arc.at_place) + 1.0;
    if arc.group.only_incoming {
        points.reverse();
        seen.reverse();
        gap = 6.5;
    }
    let long = 10.0 * size;
    let mut head = None;
    if seen[seen.len() - 1]
        && let (Some((_, tip)), Some((index, back))) = (before_end(&points, gap), before_end(&points, gap + long))
    {
        head = Some((tip, back));
        points.truncate(index + 1);
        points.push(back);
        seen.truncate(points.len());
    }
    if arc.group.only_incoming {
        points.reverse();
        seen.reverse();
    }
    (points, seen, head)
}

fn arrow_head(painter: &egui::Painter, (tip, back): (Pos2, Pos2), size: f32, color: Color32, strength: f32) {
    let ahead = (tip - back).normalized();
    let head = |grow: f32| {
        let (tip, back) = (tip + ahead * grow * 1.4, back - ahead * grow);
        let side = ahead.rot90() * (4.4 * size + grow);
        vec![tip, back + side, back - side]
    };
    painter.add(Shape::convex_polygon(head(1.6), Color32::BLACK.gamma_multiply(0.85 * strength), Stroke::NONE));
    let fill = color.lerp_to_gamma(Color32::WHITE, 0.12).gamma_multiply(strength);
    painter.add(Shape::convex_polygon(head(0.0), fill, Stroke::NONE));
}

/// The point of the line that is `distance` away from its end, and the index of the corner before it. `None` if the
/// line is too short.
fn before_end(points: &[Pos2], mut distance: f32) -> Option<(usize, Pos2)> {
    for (index, pair) in points.windows(2).enumerate().rev() {
        let length = pair[0].distance(pair[1]);
        if length >= distance && length > 0.0 {
            return Some((index, pair[1].lerp(pair[0], distance / length)));
        }
        distance -= length;
    }
    None
}

fn mono(size: f32) -> FontId {
    FontId::monospace(size)
}

/// Corners around a target.
fn brackets(painter: &egui::Painter, at: Pos2, half: f32) {
    let stroke = Stroke::new(1.0, Color32::from_rgb(200, 236, 250));
    for (x, y) in [(-1.0, -1.0), (1.0, -1.0), (1.0, 1.0), (-1.0, 1.0)] {
        let corner = at + vec2(x, y) * half;
        painter.line_segment([corner, corner - vec2(x * half * 0.5, 0.0)], stroke);
        painter.line_segment([corner, corner - vec2(0.0, y * half * 0.5)], stroke);
    }
}

fn shadowed(painter: &egui::Painter, night: bool, at: Pos2, align: Align2, text: &str, size: f32, color: Color32) {
    if night {
        let galley = painter.layout_no_wrap(text.to_owned(), mono(size - 1.0), color);
        let area = align.anchor_size(at, galley.size());
        painter.rect_filled(area.expand2(vec2(3.0, 1.0)), 2.0, Color32::from_black_alpha(170));
        painter.galley(area.min, galley, color);
        return;
    }
    for offset in [vec2(1.0, 1.0), vec2(-1.0, 1.0), vec2(1.0, -1.0), vec2(-1.0, -1.0)] {
        painter.text(at + offset, align, text, FontId::proportional(size), map::OCEAN);
    }
    painter.text(at, align, text, FontId::proportional(size), color);
}

/// Name of the protocol in its color. Returns the covered area.
fn badge(painter: &egui::Painter, right_center: Pos2, c: &Connection, opacity: f32) -> Rect {
    let color = rgb(c.kind.color()).gamma_multiply(opacity);
    let text = match c.kind {
        services::Kind::OtherTcp | services::Kind::OtherUdp => c.key.transport.label().to_owned(),
        kind => format!("{} · {}", c.key.transport.label(), kind.label()),
    };
    let galley = painter.layout_no_wrap(text, FontId::proportional(11.0), color);
    let size = galley.size() + vec2(10.0, 4.0);
    let rect = Rect::from_min_size(right_center - vec2(size.x, size.y / 2.0), size);
    painter.rect(
        rect,
        CornerRadius::same(4),
        color.gamma_multiply(0.12),
        Stroke::new(1.0, color.gamma_multiply(0.5)),
        StrokeKind::Inside,
    );
    painter.galley(rect.min + vec2(5.0, 2.0), galley, color);
    rect
}

/// Point at the fraction `t` of the number of segments, which is close enough to the length here.
fn point_at(points: &[Pos2], t: f32) -> Pos2 {
    let position = t.clamp(0.0, 1.0) * (points.len() - 1) as f32;
    let index = (position as usize).min(points.len() - 2);
    points[index].lerp(points[index + 1], position - index as f32)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn city_search() {
        let cities = map::cities();
        let first = |s: &str| find_cities(&cities, s).first().map(|c| (c.name, c.country));
        assert_eq!(first("berlin"), Some(("Berlin", "Germany")));
        assert_eq!(first("ZÜRICH"), first("zurich"));
        assert_eq!(first("zurich").unwrap().1, "Switzerland");
        assert!(find_cities(&cities, "austria").iter().any(|c| c.name == "Vienna"));
        assert!(find_cities(&cities, "qqqq").is_empty());
    }

    #[test]
    fn search_and_formatting() {
        let mut tracker = model::Tracker::default();
        let all = tracker.update(crate::demo::sockets(1), Instant::now(), crate::demo::locate);
        let count = |s: &str| all.iter().filter(|c| matches_search(c, s)).count();
        assert_eq!(count(""), all.len());
        assert_eq!(count("SPOTIFY"), 1);
        assert!(count("firefox frankfurt") >= 6);
        assert_eq!(count("spotify frankfurt"), 0);
        assert_eq!(count("9150"), 1);
        assert_eq!(duration(Duration::from_secs(59)), "59s");
        assert_eq!(duration(Duration::from_secs(61)), "1m 01s");
        assert_eq!(duration(Duration::from_secs(7260)), "2h 01m");
    }

    #[test]
    fn port_filter() {
        assert_eq!(parse_ports(""), Some(vec![]));
        assert_eq!(parse_ports(" 22 "), Some(vec![22..=22; 1]));
        assert_eq!(parse_ports("80, 443,8000-8100,"), Some(vec![80..=80, 443..=443, 8000..=8100]));
        for wrong in ["ssh", "70000", "-1", "90-80", "1-2-3"] {
            assert_eq!(parse_ports(wrong), None, "{wrong}");
        }
        let all = model::Tracker::default().update(crate::demo::sockets(1), Instant::now(), crate::demo::locate);
        let programs = |text: &str| {
            let ports = parse_ports(text).unwrap();
            let mut found: Vec<_> = all.iter().filter(|c| matches_ports(c, &ports)).map(Connection::program).collect();
            found.sort_unstable();
            found
        };
        // One address is 192.0.2.20 and one port 27015, neither is port 22 or 27. sshd is an incoming connection.
        assert_eq!(programs("22"), ["ssh", "sshd"]);
        assert!(programs("27").is_empty());
        assert_eq!(programs("22 993"), ["ssh", "sshd", "thunderbird", "thunderbird"]);
        assert_eq!(programs("").len(), all.len());
    }

    #[test]
    fn traffic_filter() {
        let all = model::Tracker::default().update(crate::demo::sockets(1), Instant::now(), crate::demo::locate);
        let count = |f: &TrafficFilter| all.iter().filter(|c| f.allows(c)).count();
        let mut filter = TrafficFilter::default();
        assert_eq!((count(&filter), filter.label().as_str()), (all.len(), "All traffic"));

        filter.side = Some(Side::Local);
        let local = count(&filter);
        assert!(local > 0 && filter.label() == "Only Local");
        filter.side = Some(Side::External);
        assert_eq!(local + count(&filter), all.len());
        filter.side = None;

        filter.toggle(Kind::Https);
        assert!(count(&filter) > 0 && all.iter().filter(|c| filter.allows(c)).all(|c| c.kind == Kind::Https));
        let https = count(&filter);
        filter.toggle(Kind::Quic);
        assert!(count(&filter) > https);
        assert_eq!(filter.label(), "HTTPS, QUIC");
        filter.transport = Some(Transport::Tcp);
        assert_eq!(count(&filter), https, "QUIC is never TCP");

        filter.toggle(Kind::Https);
        filter.toggle(Kind::Quic);
        assert_eq!(filter.label(), "Only TCP");
        let tcp = count(&filter);
        filter.transport = Some(Transport::Udp);
        assert_eq!(tcp + count(&filter), all.len());
    }

    #[test]
    fn arrow_position() {
        let points = [pos2(0.0, 0.0), pos2(10.0, 0.0), pos2(10.0, 4.0)];
        assert_eq!(before_end(&points, 3.0), Some((1, pos2(10.0, 1.0))));
        assert_eq!(before_end(&points, 9.0), Some((0, pos2(5.0, 0.0))));
        assert_eq!(before_end(&points, 15.0), None);
        assert_eq!(before_end(&[pos2(1.0, 1.0); 2], 1.0), None);
    }

    #[test]
    fn light_moves_from_start_to_end() {
        let points = [pos2(0.0, 0.0), pos2(1.0, 0.0), pos2(3.0, 0.0)];
        assert_eq!(point_at(&points, 0.0), points[0]);
        assert_eq!(point_at(&points, 0.75), pos2(2.0, 0.0));
        assert_eq!(point_at(&points, 1.0), points[2]);
    }
}
