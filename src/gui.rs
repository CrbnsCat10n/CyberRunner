use std::{
    fs,
    path::PathBuf,
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc, Arc,
    },
    thread,
    time::Duration,
};

use anyhow::Result;
use chrono::{Local, Timelike};
use cyber_runner::{
    build_packets, build_run_count_packet, default_run_start,
    http_client::{
        fetch_venues, send_packet, send_packet_result, FetchVenuesOptions, DEFAULT_VENUE_PATH,
    },
    load_venues,
    models::{
        current_semester, date_seed, semester_id_for, semester_name_for, DEFAULT_BASE_URL,
        DEFAULT_INSET_M, DEFAULT_REFERER, DEFAULT_USER_AGENT,
    },
    packets::{build_http_text, calculate_sign, rewrite_headers},
    serialize_body, GeneratedPacket, ReplayConfig, Venue,
};
use eframe::egui;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use walkers::{
    lon_lat,
    sources::{Attribution, TileSource},
    HttpTiles, Map, MapMemory, Plugin, Position, Projector, TileId,
};

pub fn run_gui() -> Result<()> {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default().with_inner_size([1280.0, 860.0]),
        run_and_return: false,
        ..Default::default()
    };
    eframe::run_native(
        "TJ CyberRunner",
        options,
        Box::new(|cc| {
            install_cjk_fonts(&cc.egui_ctx);
            Ok(Box::new(CyberRunnerApp::new(cc)))
        }),
    )?;
    Ok(())
}

fn install_cjk_fonts(ctx: &egui::Context) {
    let mut fonts = egui::FontDefinitions::default();
    fonts.font_data.insert(
        "cjk".to_owned(),
        Arc::new(egui::FontData::from_static(include_bytes!(
            "../assets/fonts/CyberRunnerFallbackCJK.otf"
        ))),
    );
    for family in [egui::FontFamily::Proportional, egui::FontFamily::Monospace] {
        fonts
            .families
            .entry(family)
            .or_default()
            .insert(0, "cjk".to_owned());
    }
    ctx.set_fonts(fonts);
}

/// AutoNavi (Amap) tiles use GCJ-02 coordinates, the same system as the
/// route data, so no coordinate conversion is needed.
#[derive(Clone, Copy, Debug)]
struct AmapSource;

impl TileSource for AmapSource {
    fn tile_url(&self, tile_id: TileId) -> String {
        format!(
            "https://webrd0{}.is.autonavi.com/appmaptile?lang=zh_cn&size=1&scale=1&style=8&x={}&y={}&z={}",
            tile_id.x % 4 + 1,
            tile_id.x,
            tile_id.y,
            tile_id.zoom
        )
    }

    fn attribution(&self) -> Attribution {
        Attribution {
            text: "© 高德地图",
            url: "https://www.amap.com/",
            logo_light: None,
            logo_dark: None,
        }
    }
}

const SETTINGS_PATH: &str = "CyberRunner/settings.json";

/// Form values persisted between launches. The Authorization token and the
/// "send requests" switch are intentionally excluded.
#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
struct Settings {
    base_url: String,
    user_agent: String,
    referer: String,
    token_query: bool,
    login_name: String,
    sex: String,
    run_status: String,
    standard_pace: String,
    result_km: String,
    track_km: String,
    duration_minutes: String,
    inset_m: String,
    shift_east_m: String,
    shift_north_m: String,
    rotation_deg: String,
    selected_venue: usize,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            base_url: DEFAULT_BASE_URL.to_owned(),
            user_agent: DEFAULT_USER_AGENT.to_owned(),
            referer: DEFAULT_REFERER.to_owned(),
            token_query: false,
            login_name: String::new(),
            sex: "0".to_owned(),
            run_status: "0".to_owned(),
            standard_pace: "8.00".to_owned(),
            result_km: "2.00".to_owned(),
            track_km: "2.00".to_owned(),
            duration_minutes: "10".to_owned(),
            inset_m: DEFAULT_INSET_M.to_string(),
            shift_east_m: "0".to_owned(),
            shift_north_m: "0".to_owned(),
            rotation_deg: "0".to_owned(),
            selected_venue: 0,
        }
    }
}

impl Settings {
    fn load() -> Self {
        fs::read_to_string(SETTINGS_PATH)
            .ok()
            .and_then(|text| serde_json::from_str(&text).ok())
            .unwrap_or_default()
    }

    fn save(&self) -> Result<()> {
        let path = PathBuf::from(SETTINGS_PATH);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        fs::write(&path, serde_json::to_string_pretty(self)?)?;
        Ok(())
    }
}

struct CyberRunnerApp {
    saved_settings: Settings,
    venues_path: String,
    base_url: String,
    authorization: String,
    user_agent: String,
    login_name: String,
    semester_start_year: i32,
    semester_term: u8,
    semester_id: String,
    semester_name: String,
    sex: String,
    run_status: String,
    standard_pace: String,
    result_km: String,
    track_km: String,
    duration_minutes: String,
    inset_m: String,
    shift_east_m: String,
    shift_north_m: String,
    rotation_deg: String,
    seed: String,
    referer: String,
    token_query: bool,
    send_enabled: bool,
    venues: Vec<Venue>,
    selected_venue: usize,
    packets: Vec<GeneratedPacket>,
    request_log: String,
    status_log: String,
    replay_rx: Option<mpsc::Receiver<ReplayEvent>>,
    replay_cancel: Option<Arc<AtomicBool>>,
    replay_running: bool,
    route: Vec<(f64, f64)>,
    route_key: String,
    map_error: Option<String>,
    map_memory: MapMemory,
    tiles: HttpTiles,
}

enum ReplayEvent {
    Request(String),
    Status(String),
    Finished,
}

impl CyberRunnerApp {
    fn new(_cc: &eframe::CreationContext<'_>) -> Self {
        let tiles = HttpTiles::new(AmapSource, _cc.egui_ctx.clone());
        let settings = Settings::load();
        let (semester_start_year, semester_term) = current_semester();
        let mut app = Self {
            saved_settings: settings.clone(),
            venues_path: "CyberRunner/output/health_run_venues.json".to_owned(),
            base_url: settings.base_url,
            authorization: String::new(),
            user_agent: settings.user_agent,
            login_name: settings.login_name,
            semester_start_year,
            semester_term,
            semester_id: semester_id_for(semester_start_year, semester_term).to_string(),
            semester_name: semester_name_for(semester_start_year, semester_term),
            sex: settings.sex,
            run_status: settings.run_status,
            standard_pace: settings.standard_pace,
            result_km: settings.result_km,
            track_km: settings.track_km,
            duration_minutes: settings.duration_minutes,
            inset_m: settings.inset_m,
            shift_east_m: settings.shift_east_m,
            shift_north_m: settings.shift_north_m,
            rotation_deg: settings.rotation_deg,
            seed: date_seed().to_string(),
            referer: settings.referer,
            token_query: settings.token_query,
            send_enabled: false,
            venues: Vec::new(),
            selected_venue: settings.selected_venue,
            packets: Vec::new(),
            request_log: String::new(),
            status_log: String::new(),
            replay_rx: None,
            replay_cancel: None,
            replay_running: false,
            route: Vec::new(),
            route_key: String::new(),
            map_error: None,
            map_memory: MapMemory::default(),
            tiles,
        };
        let _ = app.load_venues();
        app
    }

    fn current_settings(&self) -> Settings {
        Settings {
            base_url: self.base_url.clone(),
            user_agent: self.user_agent.clone(),
            referer: self.referer.clone(),
            token_query: self.token_query,
            login_name: self.login_name.clone(),
            sex: self.sex.clone(),
            run_status: self.run_status.clone(),
            standard_pace: self.standard_pace.clone(),
            result_km: self.result_km.clone(),
            track_km: self.track_km.clone(),
            duration_minutes: self.duration_minutes.clone(),
            inset_m: self.inset_m.clone(),
            shift_east_m: self.shift_east_m.clone(),
            shift_north_m: self.shift_north_m.clone(),
            rotation_deg: self.rotation_deg.clone(),
            selected_venue: self.selected_venue,
        }
    }

    fn save_settings_if_changed(&mut self) {
        let current = self.current_settings();
        if current == self.saved_settings {
            return;
        }
        // Record the attempt even on failure so an unwritable path is reported once, not every frame.
        let result = current.save();
        self.saved_settings = current;
        if let Err(error) = result {
            self.append_status(format!("ERROR: failed to save {SETTINGS_PATH}: {error:#}"));
        }
    }

    fn append_status(&mut self, text: impl AsRef<str>) {
        self.status_log.push_str(text.as_ref());
        if !self.status_log.ends_with('\n') {
            self.status_log.push('\n');
        }
    }

    fn append_request(&mut self, text: impl AsRef<str>) {
        self.request_log.push_str(text.as_ref());
        if !self.request_log.ends_with('\n') {
            self.request_log.push('\n');
        }
    }

    fn load_venues(&mut self) -> Result<()> {
        self.venues = load_venues(PathBuf::from(self.venues_path.trim()))?;
        self.selected_venue = self.selected_venue.min(self.venues.len().saturating_sub(1));
        self.route_key.clear();
        self.append_status(format!("Loaded {} venues.", self.venues.len()));
        Ok(())
    }

    fn fetch_venues(&mut self) -> Result<()> {
        let out = PathBuf::from("CyberRunner/output/health_run_venues.json");
        let count = fetch_venues(FetchVenuesOptions {
            base_url: self.base_url.trim(),
            authorization: non_empty(&self.authorization),
            out: &out,
            path: DEFAULT_VENUE_PATH,
            timeout_seconds: 30.0,
            longitude: None,
            latitude: None,
            open_type: None,
            token_query: self.token_query,
        })?;
        self.venues_path = out.display().to_string();
        self.load_venues()?;
        self.append_status(format!("Fetched {count} venues: {}", out.display()));
        Ok(())
    }

    fn build_config(&self) -> Result<ReplayConfig> {
        let duration_minutes = parse_f64(&self.duration_minutes, "Duration min")?;
        let track_km = parse_f64(&self.track_km, "Track km")?;
        let inset_m = parse_f64(&self.inset_m, "Inset m")?;
        let shift_east_m = parse_f64(&self.shift_east_m, "Shift E m")?;
        let shift_north_m = parse_f64(&self.shift_north_m, "Shift N m")?;
        let rotation_deg = parse_f64(&self.rotation_deg, "Rotation deg")?;
        let seed = self.seed.trim().parse::<u64>()?;
        if duration_minutes <= 0.0 {
            anyhow::bail!("Duration min must be greater than 0");
        }
        if track_km <= 0.0 {
            anyhow::bail!("Track km must be greater than 0");
        }
        if self.result_km.trim().is_empty() {
            anyhow::bail!("resultKm is required");
        }
        let now = Local::now()
            .naive_local()
            .with_nanosecond(0)
            .unwrap_or_else(|| Local::now().naive_local());
        Ok(ReplayConfig {
            login_name: self.login_name.trim().to_owned(),
            semester_id: self.semester_id.trim().to_owned(),
            semester_name: self.semester_name.trim().to_owned(),
            sex: self.sex.trim().to_owned(),
            run_status: self.run_status.trim().to_owned(),
            standard_pace: self.standard_pace.trim().to_owned(),
            result_km: self.result_km.trim().to_owned(),
            track_km,
            duration_minutes,
            start_time: default_run_start(now, duration_minutes, 60),
            inset_m,
            shift_east_m,
            shift_north_m,
            rotation_deg,
            seed,
            user_agent: non_empty(&self.user_agent).map(str::to_owned),
            authorization: non_empty(&self.authorization).map(str::to_owned),
            referer: non_empty(&self.referer)
                .unwrap_or(DEFAULT_REFERER)
                .to_owned(),
            packet_seconds: 60,
        })
    }

    fn selected_venue(&mut self) -> Result<Venue> {
        if self.venues.is_empty() {
            self.load_venues()?;
        }
        self.venues
            .get(self.selected_venue)
            .cloned()
            .ok_or_else(|| anyhow::anyhow!("no venue selected"))
    }

    fn run_count(&mut self) -> Result<()> {
        let packet = build_run_count_packet(&self.build_config()?)?;
        let body = serialize_body(&packet.body, true)?;
        let headers = rewrite_headers(
            &packet.headers,
            &body,
            false,
            non_empty(&self.authorization),
            non_empty(&self.user_agent),
        );
        self.append_request(format!(
            "\n### run/count\n{}",
            build_http_text(&packet, &headers, &body)
        ));
        if self.send_enabled {
            let response = send_packet(self.base_url.trim(), &packet)?;
            self.append_status(response);
        }
        Ok(())
    }

    fn replay(&mut self) -> Result<()> {
        if self.replay_running {
            self.append_status("Replay is already running.");
            return Ok(());
        }
        let venue = self.selected_venue()?;
        let config = self.build_config()?;
        self.packets = build_packets(&venue, &config, "")?;
        self.route = route_from_packets(&self.packets);
        self.route_key = self.current_route_key();
        self.request_log.clear();
        self.append_status(format!(
            "Replay scheduled: {} packets for {}.",
            self.packets.len(),
            venue.venue_name
        ));

        let packets = self.packets.clone();
        let send_enabled = self.send_enabled;
        let base_url = self.base_url.trim().to_owned();
        let authorization = non_empty(&self.authorization).map(str::to_owned);
        let user_agent = non_empty(&self.user_agent).map(str::to_owned);
        let (tx, rx) = mpsc::channel();
        let cancel = Arc::new(AtomicBool::new(false));
        self.replay_rx = Some(rx);
        self.replay_cancel = Some(cancel.clone());
        self.replay_running = true;
        thread::spawn(move || {
            run_replay_schedule(
                packets,
                send_enabled,
                base_url,
                authorization,
                user_agent,
                cancel,
                tx,
            )
        });
        Ok(())
    }

    fn stop_replay(&mut self) {
        if let Some(cancel) = &self.replay_cancel {
            cancel.store(true, Ordering::Relaxed);
            self.append_status("Stop requested. The current send step will finish first.");
        } else {
            self.append_status("No replay is running.");
        }
    }

    fn drain_replay_events(&mut self) {
        let Some(rx) = self.replay_rx.take() else {
            return;
        };
        let mut keep_receiver = true;
        while let Ok(event) = rx.try_recv() {
            match event {
                ReplayEvent::Request(text) => self.append_request(text),
                ReplayEvent::Status(text) => self.append_status(text),
                ReplayEvent::Finished => {
                    self.replay_running = false;
                    self.replay_cancel = None;
                    keep_receiver = false;
                }
            }
        }
        if keep_receiver {
            self.replay_rx = Some(rx);
        }
    }

    fn refresh_route_if_needed(&mut self) {
        let key = self.current_route_key();
        if key == self.route_key {
            return;
        }
        self.route_key = key;
        self.map_error = None;
        let Some(venue) = self.venues.get(self.selected_venue).cloned() else {
            self.route.clear();
            return;
        };
        match self
            .build_config()
            .and_then(|config| build_packets(&venue, &config, ""))
        {
            Ok(packets) => {
                self.route = route_from_packets(&packets);
                self.map_memory = MapMemory::default();
                if let Some(center) = route_center(&self.route) {
                    self.map_memory.center_at(center);
                }
                let _ = self.map_memory.set_zoom(route_zoom(&self.route));
            }
            Err(error) => {
                self.route.clear();
                self.map_error = Some(format!("{error:#}"));
            }
        }
    }

    fn current_route_key(&self) -> String {
        format!(
            "{}|{}|{}|{}|{}|{}|{}|{}|{}|{}",
            self.venues_path.trim(),
            self.selected_venue,
            self.track_km.trim(),
            self.duration_minutes.trim(),
            self.inset_m.trim(),
            self.shift_east_m.trim(),
            self.shift_north_m.trim(),
            self.rotation_deg.trim(),
            self.seed.trim(),
            self.result_km.trim(),
        )
    }
}

impl eframe::App for CyberRunnerApp {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        self.render(ui);
    }

    fn on_exit(&mut self) {
        self.save_settings_if_changed();
        self.shutdown();
    }
}

impl Drop for CyberRunnerApp {
    fn drop(&mut self) {
        self.shutdown();
    }
}

impl CyberRunnerApp {
    fn shutdown(&mut self) {
        if let Some(cancel) = &self.replay_cancel {
            cancel.store(true, Ordering::Relaxed);
        }
    }

    fn render(&mut self, root: &mut egui::Ui) {
        self.drain_replay_events();
        self.refresh_route_if_needed();
        let outer_margin = 12;
        egui::Frame::default()
            .fill(root.visuals().window_fill())
            .inner_margin(egui::Margin::same(outer_margin))
            .show(root, |ui| {
                let spacing = 10.0;
                let available = ui.available_size();
                let top_height = ((available.y - spacing) * 0.48)
                    .clamp(280.0, 460.0)
                    .min((available.y - spacing) * 0.62);
                let bottom_height = (available.y - top_height - spacing).max(0.0);
                let left_width = ((available.x - spacing) * 0.44).clamp(390.0, 620.0);
                let right_width = (available.x - left_width - spacing).max(360.0);

                ui.spacing_mut().item_spacing = egui::vec2(spacing, spacing);
                ui.vertical(|ui| {
                    ui.horizontal(|ui| {
                        ui.allocate_ui_with_layout(
                            egui::vec2(left_width, top_height),
                            egui::Layout::top_down(egui::Align::Min),
                            |ui| panel_frame(ui, |ui| self.render_controls(ui)),
                        );
                        ui.allocate_ui_with_layout(
                            egui::vec2(right_width, top_height),
                            egui::Layout::top_down(egui::Align::Min),
                            |ui| panel_frame(ui, |ui| self.render_map(ui)),
                        );
                    });
                    ui.horizontal(|ui| {
                        ui.allocate_ui_with_layout(
                            egui::vec2(left_width, bottom_height),
                            egui::Layout::top_down(egui::Align::Min),
                            |ui| panel_frame(ui, |ui| self.render_text_panel(ui, "Requests", true)),
                        );
                        ui.allocate_ui_with_layout(
                            egui::vec2(right_width, bottom_height),
                            egui::Layout::top_down(egui::Align::Min),
                            |ui| panel_frame(ui, |ui| self.render_text_panel(ui, "Status", false)),
                        );
                    });
                });
            });
    }

    fn render_controls(&mut self, ui: &mut egui::Ui) {
        ui.horizontal_wrapped(|ui| {
            ui.heading("TJ CyberRunner");
            ui.add_space(8.0);
            if ui.button("Get Run Count").clicked() {
                if let Err(error) = self.run_count() {
                    self.append_status(format!("ERROR: {error:#}"));
                }
            }
            if ui.button("Start Replay").clicked() {
                if let Err(error) = self.replay() {
                    self.append_status(format!("ERROR: {error:#}"));
                }
            }
            if ui.button("Stop").clicked() {
                self.stop_replay();
            }
            ui.checkbox(&mut self.send_enabled, "Send requests to server");
        });
        egui::ScrollArea::vertical()
            .auto_shrink([false, false])
            .show(ui, |ui| {
                section_header(ui, "Run");
                ui.horizontal_wrapped(|ui| {
                    param_box(ui, "trackKm", &mut self.track_km, 92.0);
                    param_box(ui, "duration", &mut self.duration_minutes, 92.0);
                });
                egui::CollapsingHeader::new("Track tuning")
                    .default_open(false)
                    .show(ui, |ui| {
                        ui.horizontal_wrapped(|ui| {
                            param_box(ui, "seed", &mut self.seed, 116.0);
                            param_box(ui, "inset m", &mut self.inset_m, 92.0);
                            param_box(ui, "shift E m", &mut self.shift_east_m, 92.0);
                            param_box(ui, "shift N m", &mut self.shift_north_m, 92.0);
                            param_box(ui, "rotation deg", &mut self.rotation_deg, 92.0);
                        });
                    });

                section_header(ui, "Runner");
                ui.horizontal(|ui| {
                    compact_text_row(ui, "loginName", &mut self.login_name);
                    compact_password_row(ui, "Authorization", &mut self.authorization);
                });
                ui.horizontal(|ui| {
                    self.render_sex_selector(ui);
                });
                self.render_semester_selector(ui);
                egui::CollapsingHeader::new("Runner details")
                    .default_open(false)
                    .show(ui, |ui| {
                        ui.horizontal_wrapped(|ui| {
                            param_box(ui, "resultKm", &mut self.result_km, 92.0);
                            param_box(ui, "runStatus", &mut self.run_status, 92.0);
                            param_box(ui, "standardPace", &mut self.standard_pace, 104.0);
                        });
                        text_row(ui, "semesterName", &mut self.semester_name);
                    });

                section_header(ui, "Request");
                egui::CollapsingHeader::new("Request settings")
                    .default_open(false)
                    .show(ui, |ui| {
                        text_row(ui, "Base URL", &mut self.base_url);
                        text_row(ui, "User-Agent", &mut self.user_agent);
                        text_row(ui, "Referer", &mut self.referer);
                        ui.checkbox(&mut self.token_query, "Token query");
                    });
            });
        self.save_settings_if_changed();
    }

    fn render_sex_selector(&mut self, ui: &mut egui::Ui) {
        ui.label("sex");
        if ui.selectable_label(self.sex == "0", "Male").clicked() {
            self.sex = "0".to_owned();
            self.result_km = "2.00".to_owned();
        }
        if ui.selectable_label(self.sex == "1", "Female").clicked() {
            self.sex = "1".to_owned();
            self.result_km = "1.60".to_owned();
        }
    }

    fn render_semester_selector(&mut self, ui: &mut egui::Ui) {
        let mut changed = false;
        ui.horizontal_wrapped(|ui| {
            ui.label("semester");
            egui::ComboBox::from_id_salt("semester-year")
                .selected_text(format!(
                    "{}-{}",
                    self.semester_start_year,
                    self.semester_start_year + 1
                ))
                .show_ui(ui, |ui| {
                    for year in 2020..=2032 {
                        changed |= ui
                            .selectable_value(
                                &mut self.semester_start_year,
                                year,
                                format!("{year}-{}", year + 1),
                            )
                            .changed();
                    }
                });
            egui::ComboBox::from_id_salt("semester-term")
                .selected_text(format!("第{}学期", self.semester_term))
                .show_ui(ui, |ui| {
                    changed |= ui
                        .selectable_value(&mut self.semester_term, 1, "第1学期")
                        .changed();
                    changed |= ui
                        .selectable_value(&mut self.semester_term, 2, "第2学期")
                        .changed();
                });
            if changed {
                self.semester_id =
                    semester_id_for(self.semester_start_year, self.semester_term).to_string();
                self.semester_name =
                    semester_name_for(self.semester_start_year, self.semester_term);
            }
            ui.label("semesterId");
            ui.add_sized(
                [96.0, 24.0],
                egui::TextEdit::singleline(&mut self.semester_id),
            );
        });
    }

    fn render_map(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.heading("Map");
            if let Some(error) = &self.map_error {
                ui.colored_label(egui::Color32::from_rgb(235, 95, 95), error);
            }
        });
        let center = route_center(&self.route).unwrap_or_else(|| lon_lat(121.215, 31.285));
        let map_size = ui.available_size();
        let map_rect = ui.available_rect_before_wrap();
        ui.add_sized(
            map_size,
            Map::new(Some(&mut self.tiles), &mut self.map_memory, center).with_plugin(RouteLayer {
                route: self.route.clone(),
            }),
        );

        let overlay_gap = 12.0;
        let overlay_width = (map_rect.width() - overlay_gap * 2.0).max(260.0);
        let overlay_pos = egui::pos2(map_rect.center().x, map_rect.bottom() - overlay_gap);
        egui::Area::new(egui::Id::new("venue-map-overlay"))
            .order(egui::Order::Foreground)
            .fixed_pos(overlay_pos)
            .pivot(egui::Align2::CENTER_BOTTOM)
            .show(ui.ctx(), |ui| {
                ui.set_width(overlay_width);
                overlay_frame(ui, |ui| self.render_venue_overlay(ui));
            });
    }

    fn render_venue_overlay(&mut self, ui: &mut egui::Ui) {
        ui.label(egui::RichText::new("Venue").strong());
        ui.horizontal(|ui| {
            ui.add_sized([72.0, 22.0], egui::Label::new("Venue JSON"));
            let input_width = (ui.available_width() - 190.0).max(120.0);
            ui.add_sized(
                [input_width, 24.0],
                egui::TextEdit::singleline(&mut self.venues_path),
            );
            if ui.button("Load Venues").clicked() {
                if let Err(error) = self.load_venues() {
                    self.append_status(format!("ERROR loading venues: {error:#}"));
                }
            }
            if ui.button("Fetch Venues").clicked() {
                if let Err(error) = self.fetch_venues() {
                    self.append_status(format!("ERROR fetching venues: {error:#}"));
                }
            }
        });
        let selected_label = self
            .venues
            .get(self.selected_venue)
            .map(venue_label)
            .unwrap_or_else(|| "No venues loaded".to_owned());
        egui::ComboBox::from_label("")
            .selected_text(selected_label)
            .width(ui.available_width())
            .show_ui(ui, |ui| {
                for (index, venue) in self.venues.iter().enumerate() {
                    if ui
                        .selectable_value(&mut self.selected_venue, index, venue_label(venue))
                        .changed()
                    {
                        self.route_key.clear();
                    }
                }
            });
    }

    fn render_text_panel(&mut self, ui: &mut egui::Ui, title: &str, requests: bool) {
        ui.horizontal(|ui| {
            ui.heading(title);
            if !requests {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.button("Clear Logs").clicked() {
                        self.request_log.clear();
                        self.status_log.clear();
                    }
                });
            }
        });
        let text = if requests {
            self.request_log.as_str()
        } else {
            self.status_log.as_str()
        };
        let size = ui.available_size();
        ui.allocate_ui_with_layout(size, egui::Layout::top_down(egui::Align::Min), |ui| {
            egui::ScrollArea::both()
                .id_salt(title)
                .auto_shrink([false, false])
                .stick_to_bottom(true)
                .show(ui, |ui| {
                    ui.add(
                        egui::Label::new(egui::RichText::new(text).monospace()).selectable(true),
                    );
                });
        });
    }
}

struct RouteLayer {
    route: Vec<(f64, f64)>,
}

impl Plugin for RouteLayer {
    fn run(
        self: Box<Self>,
        ui: &mut egui::Ui,
        response: &egui::Response,
        projector: &Projector,
        _map_memory: &MapMemory,
    ) {
        if self.route.len() < 2 {
            return;
        }
        let points: Vec<egui::Pos2> = self
            .route
            .iter()
            .map(|(lat, lon)| {
                let point = projector.project(lon_lat(*lon, *lat));
                egui::pos2(point.x, point.y)
            })
            .collect();
        ui.painter()
            .with_clip_rect(response.rect)
            .add(egui::Shape::line(
                points,
                egui::Stroke::new(3.0_f32, egui::Color32::from_rgb(40, 220, 105)),
            ));
        response.ctx.request_repaint();
    }
}

fn route_from_packets(packets: &[GeneratedPacket]) -> Vec<(f64, f64)> {
    packets
        .iter()
        .flat_map(|packet| {
            packet
                .body
                .get("details")
                .and_then(|value| value.as_array())
                .into_iter()
                .flatten()
        })
        .filter_map(|detail| {
            Some((
                detail.get("latitude")?.as_f64()?,
                detail.get("longitude")?.as_f64()?,
            ))
        })
        .collect()
}

fn run_replay_schedule(
    packets: Vec<GeneratedPacket>,
    send_enabled: bool,
    base_url: String,
    authorization: Option<String>,
    user_agent: Option<String>,
    cancel: Arc<AtomicBool>,
    tx: mpsc::Sender<ReplayEvent>,
) {
    let _ = tx.send(ReplayEvent::Status(format!(
        "Replay worker started. send_enabled={send_enabled}."
    )));
    let mut uid = String::new();
    let mut completed = true;
    for mut packet in packets {
        if cancel.load(Ordering::Relaxed) {
            let _ = tx.send(ReplayEvent::Status("Replay stopped by user.".to_owned()));
            let _ = tx.send(ReplayEvent::Finished);
            return;
        }
        let wait = packet
            .scheduled_at
            .signed_duration_since(Local::now().naive_local());
        if let Ok(wait) = wait.to_std() {
            if !wait.is_zero() {
                let _ = tx.send(ReplayEvent::Status(format!(
                    "Waiting {:.1}s for packet {}/{}...",
                    wait.as_secs_f64(),
                    packet.index,
                    packet.total
                )));
                if wait_with_cancel(wait, &cancel) {
                    let _ = tx.send(ReplayEvent::Status("Replay stopped by user.".to_owned()));
                    let _ = tx.send(ReplayEvent::Finished);
                    return;
                }
            }
        }

        if !uid.is_empty() {
            if let Err(error) = apply_uid_to_packet(
                &mut packet,
                &uid,
                authorization.as_deref(),
                user_agent.as_deref(),
            ) {
                let _ = tx.send(ReplayEvent::Status(format!(
                    "ERROR rewriting packet {}/{} uid/sign: {error:#}",
                    packet.index, packet.total
                )));
                completed = false;
                break;
            }
        }

        match render_packet_text(&packet, authorization.as_deref(), user_agent.as_deref()) {
            Ok(text) => {
                let _ = tx.send(ReplayEvent::Request(format!(
                    "\n### packet {}/{}\n{text}",
                    packet.index, packet.total
                )));
            }
            Err(error) => {
                let _ = tx.send(ReplayEvent::Status(format!(
                    "ERROR rendering packet {}/{}: {error:#}",
                    packet.index, packet.total
                )));
                completed = false;
                break;
            }
        }

        if send_enabled {
            match send_packet_result(&base_url, &packet) {
                Ok(response) => {
                    let _ = tx.send(ReplayEvent::Status(format!(
                        "packet {}/{}\n{}",
                        packet.index, packet.total, response.log_text
                    )));
                    if let Some(found_uid) = extract_uid_from_response(&response.body_text) {
                        uid = found_uid;
                        let _ = tx.send(ReplayEvent::Status(format!(
                            "Captured uid for following packets: {uid}"
                        )));
                    }
                }
                Err(error) => {
                    let _ = tx.send(ReplayEvent::Status(format!(
                        "ERROR sending packet {}/{}: {error:#}",
                        packet.index, packet.total
                    )));
                    completed = false;
                    break;
                }
            }
        } else {
            let _ = tx.send(ReplayEvent::Status(format!(
                "packet {}/{} emitted locally.",
                packet.index, packet.total
            )));
        }
    }
    if completed {
        let _ = tx.send(ReplayEvent::Status("Replay finished.".to_owned()));
    }
    let _ = tx.send(ReplayEvent::Finished);
}

fn wait_with_cancel(wait: Duration, cancel: &AtomicBool) -> bool {
    let started = std::time::Instant::now();
    while started.elapsed() < wait {
        if cancel.load(Ordering::Relaxed) {
            return true;
        }
        let remaining = wait.saturating_sub(started.elapsed());
        thread::sleep(remaining.min(Duration::from_millis(200)));
    }
    cancel.load(Ordering::Relaxed)
}

fn apply_uid_to_packet(
    packet: &mut GeneratedPacket,
    uid: &str,
    authorization: Option<&str>,
    user_agent: Option<&str>,
) -> Result<()> {
    packet.body["uid"] = Value::String(uid.to_owned());
    let login_name = packet
        .body
        .get("loginName")
        .and_then(Value::as_str)
        .unwrap_or("");
    let timestamp = packet
        .body
        .get("timestamp")
        .and_then(Value::as_i64)
        .ok_or_else(|| anyhow::anyhow!("packet body timestamp is missing or not an integer"))?;
    packet.body["sign"] = Value::String(calculate_sign(uid, login_name, timestamp));
    let body = serialize_body(&packet.body, false)?;
    packet.headers = rewrite_headers(&packet.headers, &body, false, authorization, user_agent);
    Ok(())
}

fn extract_uid_from_response(response_body: &str) -> Option<String> {
    let payload: Value = serde_json::from_str(response_body).ok()?;
    find_uid(&payload)
}

fn find_uid(value: &Value) -> Option<String> {
    match value {
        Value::Object(object) => {
            if let Some(uid) = object.get("uid").and_then(Value::as_str) {
                if !uid.is_empty() {
                    return Some(uid.to_owned());
                }
            }
            object.values().find_map(find_uid)
        }
        Value::Array(items) => items.iter().find_map(find_uid),
        _ => None,
    }
}

fn render_packet_text(
    packet: &GeneratedPacket,
    authorization: Option<&str>,
    user_agent: Option<&str>,
) -> Result<String> {
    let body = serialize_body(&packet.body, true)?;
    let headers = rewrite_headers(&packet.headers, &body, false, authorization, user_agent);
    Ok(build_http_text(packet, &headers, &body))
}

fn route_center(route: &[(f64, f64)]) -> Option<Position> {
    if route.is_empty() {
        return None;
    }
    let lat = route.iter().map(|point| point.0).sum::<f64>() / route.len() as f64;
    let lon = route.iter().map(|point| point.1).sum::<f64>() / route.len() as f64;
    Some(lon_lat(lon, lat))
}

fn route_zoom(route: &[(f64, f64)]) -> f64 {
    if route.len() < 2 {
        return 16.0;
    }
    let min_lat = route
        .iter()
        .map(|point| point.0)
        .fold(f64::INFINITY, f64::min);
    let max_lat = route
        .iter()
        .map(|point| point.0)
        .fold(f64::NEG_INFINITY, f64::max);
    let min_lon = route
        .iter()
        .map(|point| point.1)
        .fold(f64::INFINITY, f64::min);
    let max_lon = route
        .iter()
        .map(|point| point.1)
        .fold(f64::NEG_INFINITY, f64::max);
    let span = (max_lat - min_lat).abs().max((max_lon - min_lon).abs());
    if span < 0.0015 {
        18.0
    } else if span < 0.004 {
        17.0
    } else if span < 0.01 {
        16.0
    } else {
        15.0
    }
}

fn venue_label(venue: &Venue) -> String {
    format!(
        "{}: {} / {} ({} pts)",
        venue.index,
        &venue.campus_name,
        &venue.venue_name,
        venue.polygon_lonlat.len()
    )
}

fn panel_frame<R>(ui: &mut egui::Ui, add_contents: impl FnOnce(&mut egui::Ui) -> R) -> R {
    let fill = ui.visuals().extreme_bg_color;
    let stroke = egui::Stroke::new(1.0_f32, ui.visuals().widgets.noninteractive.bg_stroke.color);
    egui::Frame::default()
        .fill(fill)
        .stroke(stroke)
        .corner_radius(egui::CornerRadius::same(6))
        .inner_margin(egui::Margin::same(10))
        .show(ui, add_contents)
        .inner
}

fn overlay_frame<R>(ui: &mut egui::Ui, add_contents: impl FnOnce(&mut egui::Ui) -> R) -> R {
    let fill = ui.visuals().panel_fill.linear_multiply(0.92);
    egui::Frame::default()
        .fill(fill)
        .stroke(egui::Stroke::new(
            1.0_f32,
            ui.visuals().widgets.noninteractive.bg_stroke.color,
        ))
        .corner_radius(egui::CornerRadius::same(6))
        .inner_margin(egui::Margin::same(8))
        .show(ui, add_contents)
        .inner
}

fn section_header(ui: &mut egui::Ui, text: &str) {
    ui.add_space(6.0);
    ui.label(egui::RichText::new(text).strong());
    ui.separator();
}

fn param_box(ui: &mut egui::Ui, label: &str, value: &mut String, width: f32) {
    ui.vertical(|ui| {
        ui.label(label);
        ui.add_sized([width, 24.0], egui::TextEdit::singleline(value));
    });
}

fn text_row(ui: &mut egui::Ui, label: &str, value: &mut String) {
    ui.horizontal(|ui| {
        ui.add_sized([92.0, 22.0], egui::Label::new(label));
        ui.add(egui::TextEdit::singleline(value).desired_width(f32::INFINITY));
    });
}

fn compact_text_row(ui: &mut egui::Ui, label: &str, value: &mut String) {
    ui.vertical(|ui| {
        ui.label(label);
        ui.add_sized([160.0, 24.0], egui::TextEdit::singleline(value));
    });
}

fn compact_password_row(ui: &mut egui::Ui, label: &str, value: &mut String) {
    ui.vertical(|ui| {
        ui.label(label);
        ui.add_sized(
            [220.0, 24.0],
            egui::TextEdit::singleline(value).password(true),
        );
    });
}

fn parse_f64(value: &str, label: &str) -> Result<f64> {
    value
        .trim()
        .parse::<f64>()
        .map_err(|error| anyhow::anyhow!("{label} must be a number: {error}"))
}

fn non_empty(value: &str) -> Option<&str> {
    let value = value.trim();
    (!value.is_empty()).then_some(value)
}
