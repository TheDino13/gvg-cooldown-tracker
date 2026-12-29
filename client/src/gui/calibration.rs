//! Интерактивная вкладка «Калибровка» (этапы M1 + M3).
//!
//! Возможности:
//! 1. Стоп-кадр экрана (из живого захвата или мгновенного WGC-снимка) либо загрузка PNG-файла.
//! 2. Обводка мышкой зоны поиска (ROI) или вырезка эталона в `templates/<id>.png` прямо на стоп-кадре.
//! 3. Живое значение ZNCC-совпадения из потока захвата (или мгновенная проверка по стоп-кадру) + превью эталона.
//! 4. Подбор масштаба 0,5–1,5 одной кнопкой (`detect::ncc::best_scale`).
//! 5. Создание нового триггера в паке и безопасный экспорт/импорт `.gvgpack` бандла (M3).

use crate::capture::Frame;
use crate::config::bundle::{export_profile, import_profile};
use crate::config::{
    Action, Profile, Roi, TriggerCategory, TriggerDef, TriggerKind, TriggerSide, Zone,
};
use crate::detect::{load_gray, ncc};
use crate::gui::theme;
use crate::runtime::Handle;
use eframe::egui;
use image::RgbaImage;
use std::path::{Path, PathBuf};
use std::sync::Arc;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CalibrationAction {
    None,
    ProfileChanged,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DragMode {
    ZoneRoi,
    TemplateCrop,
}

struct NewTriggerForm {
    open: bool,
    id: String,
    label: String,
    kind: TriggerKind,
    side: TriggerSide,
    category: TriggerCategory,
    cooldown_s: String,
    effect_s: String,
    hotkey: String,
}

impl Default for NewTriggerForm {
    fn default() -> Self {
        Self {
            open: false,
            id: String::new(),
            label: String::new(),
            kind: TriggerKind::Alert,
            side: TriggerSide::Enemy,
            category: TriggerCategory::Other,
            cooldown_s: "120".into(),
            effect_s: "15".into(),
            hotkey: String::new(),
        }
    }
}

pub struct CalibrationState {
    selected: Option<String>,
    pack_dirty: bool,
    message: Option<(String, bool)>,
    drag_mode: DragMode,
    freeze_frame: Option<Arc<Frame>>,
    freeze_texture: Option<egui::TextureHandle>,
    drag_start: Option<egui::Pos2>,
    drag_current: Option<egui::Pos2>,
    tpl_preview_id: Option<String>,
    tpl_preview_tex: Option<egui::TextureHandle>,
    png_path_input: String,
    bundle_path_input: String,
    bundle_include_layout: bool,
    bundle_panel_open: bool,
    new_trigger: NewTriggerForm,
    offline_score: Option<f32>,
}

impl CalibrationState {
    pub fn new(profile: &Profile) -> Self {
        let default_bundle = profile
            .root
            .join("guild_pack.gvgpack")
            .to_string_lossy()
            .into_owned();
        Self {
            selected: profile.pack.triggers.first().map(|t| t.id.clone()),
            pack_dirty: false,
            message: None,
            drag_mode: DragMode::ZoneRoi,
            freeze_frame: None,
            freeze_texture: None,
            drag_start: None,
            drag_current: None,
            tpl_preview_id: None,
            tpl_preview_tex: None,
            png_path_input: String::new(),
            bundle_path_input: default_bundle,
            bundle_include_layout: false,
            bundle_panel_open: false,
            new_trigger: NewTriggerForm::default(),
            offline_score: None,
        }
    }

    pub fn ui(
        &mut self,
        ctx: &egui::Context,
        ui: &mut egui::Ui,
        profile: &mut Profile,
        handle: &Handle,
    ) -> CalibrationAction {
        let mut action = CalibrationAction::None;

        // Top calibration toolbar.
        ui.horizontal_wrapped(|ui| {
            if ui
                .button("Capture Frame")
                .on_hover_text("Grab a live game (or monitor) frame to draw a ROI or crop a template")
                .clicked()
            {
                self.capture_freeze_frame(ctx, handle);
                self.recompute_offline_score(profile);
            }
            if ui
                .selectable_label(self.new_trigger.open, "+ Trigger")
                .on_hover_text("Add a new trigger to pack.toml")
                .clicked()
            {
                self.new_trigger.open = !self.new_trigger.open;
            }
            if ui
                .selectable_label(self.bundle_panel_open, "Import / Export")
                .on_hover_text("Export or import a portable .gvgpack bundle")
                .clicked()
            {
                self.bundle_panel_open = !self.bundle_panel_open;
            }
        });

        // Open a saved PNG screenshot from disk (handy for offline calibration).
        ui.horizontal(|ui| {
            ui.label(egui::RichText::new("PNG:").size(11.5).color(theme::MUTED));
            ui.add(
                egui::TextEdit::singleline(&mut self.png_path_input)
                    .hint_text("path to a .png screenshot")
                    .desired_width(ui.available_width() - 90.0),
            );
            if ui.button("Open").clicked() {
                let p = PathBuf::from(self.png_path_input.trim().trim_matches('"'));
                self.load_freeze_png(ctx, &p);
                self.recompute_offline_score(profile);
            }
        });

        if self.bundle_panel_open && self.draw_bundle_panel(ui, profile) {
            action = CalibrationAction::ProfileChanged;
        }
        if self.new_trigger.open && self.draw_new_trigger_form(ui, profile) {
            action = CalibrationAction::ProfileChanged;
        }
        ui.separator();

        egui::SidePanel::left("cal_list")
            .resizable(true)
            .default_width(150.0)
            .width_range(115.0..=210.0)
            .show_inside(ui, |ui| {
                egui::ScrollArea::vertical()
                    .id_salt("cal_list_scroll")
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        for t in &profile.pack.triggers {
                            let has_zone = profile.layout.zones.iter().any(|z| z.trigger == t.id);
                            let mark = if has_zone { "•" } else { "-" };
                            let selected = self.selected.as_deref() == Some(t.id.as_str());
                            let response = ui.add(egui::SelectableLabel::new(
                                selected,
                                format!("{mark} {}", t.label()),
                            ));
                            if response.clicked() {
                                self.selected = Some(t.id.clone());
                                self.tpl_preview_id = None;
                                self.recompute_offline_score(profile);
                            }
                        }
                    });
            });

        egui::CentralPanel::default()
            .frame(egui::Frame::none().inner_margin(egui::Margin::symmetric(8.0, 2.0)))
            .show_inside(ui, |ui| {
                egui::ScrollArea::vertical()
                    .id_salt("cal_detail_scroll")
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        let Some(id) = self.selected.clone() else {
                            ui.colored_label(theme::MUTED, "Select a trigger on the left");
                            return;
                        };

                        self.ensure_template_preview(ctx, profile, &id);

                        let zone_snapshot = profile
                            .layout
                            .zones
                            .iter()
                            .find(|z| z.trigger == id)
                            .cloned();
                        let live_score = handle
                            .live_scores
                            .lock()
                            .ok()
                            .and_then(|map| map.get(&id).copied())
                            .or(self.offline_score)
                            .unwrap_or(0.0);

                        let Some(def_idx) = profile.pack.triggers.iter().position(|t| t.id == id)
                        else {
                            return;
                        };

                        let (label, cd_str, eff_str, side, category, threshold_before) = {
                            let def = &profile.pack.triggers[def_idx];
                            (
                                def.label().to_string(),
                                def.cooldown_s
                                    .map(|v| format!("{v:.0}s"))
                                    .unwrap_or_else(|| "—".into()),
                                def.timer_s
                                    .map(|v| format!("{v:.0}s"))
                                    .unwrap_or_else(|| "—".into()),
                                def.side,
                                def.category,
                                def.threshold,
                            )
                        };

                        ui.horizontal_wrapped(|ui| {
                            ui.strong(egui::RichText::new(&label).size(15.0));
                            let (badge_text, badge_color) = if zone_snapshot.is_some() {
                                ("Zone set", theme::READY)
                            } else {
                                ("No zone", theme::WARNING)
                            };
                            ui.label(egui::RichText::new(badge_text).size(11.5).color(badge_color));
                            if side != TriggerSide::Neutral {
                                let side_lbl = match side {
                                    TriggerSide::Ally => "ALLY",
                                    TriggerSide::Enemy => "ENEMY",
                                    TriggerSide::Neutral => "",
                                };
                                ui.label(
                                    egui::RichText::new(side_lbl)
                                        .size(11.0)
                                        .color(theme::side_color(side, category)),
                                );
                            }
                        });

                        let scale_str = zone_snapshot
                            .as_ref()
                            .map(|z| format!("{:.2}×", z.scale))
                            .unwrap_or_else(|| "—".into());
                        ui.label(
                            egui::RichText::new(format!(
                                "CD: {cd_str} · Effect: {eff_str} · Scale: {scale_str}"
                            ))
                            .size(11.5)
                            .color(theme::MUTED),
                        );
                        ui.add_space(4.0);

                        // Template preview above the ZNCC meter.
                        if let Some(tex) = &self.tpl_preview_tex {
                            let sz = tex.size_vec2();
                            let max_w = ui.available_width().min(220.0);
                            let ratio = (max_w / sz.x.max(1.0)).min(44.0 / sz.y.max(1.0)).min(1.5);
                            let draw_sz = egui::vec2((sz.x * ratio).max(12.0), (sz.y * ratio).max(12.0));
                            egui::Frame::none()
                                .fill(theme::SURFACE)
                                .stroke(egui::Stroke::new(1.0_f32, theme::SUBTLE_BORDER))
                                .inner_margin(egui::Margin::same(4.0))
                                .show(ui, |ui| {
                                    ui.horizontal(|ui| {
                                        ui.label(
                                            egui::RichText::new("Template:")
                                                .size(11.0)
                                                .color(theme::MUTED),
                                        );
                                        ui.image((tex.id(), draw_sz));
                                    });
                                });
                            ui.add_space(4.0);
                        }

                        draw_score_meter(ui, live_score, threshold_before);
                        ui.add_space(4.0);

                        let slider = ui.add(
                            egui::Slider::new(
                                &mut profile.pack.triggers[def_idx].threshold,
                                0.50..=1.00,
                            )
                            .step_by(0.01)
                            .text("Threshold (pack.toml)"),
                        );
                        if slider.changed() {
                            self.pack_dirty = true;
                            self.message = None;
                        }

                        if self.pack_dirty {
                            ui.colored_label(
                                theme::WARNING,
                                egui::RichText::new(
                                    "Threshold modified — save to apply and write to disk",
                                )
                                .size(11.5),
                            );
                        }

                        ui.add_space(4.0);
                        let mut save_pack = false;
                        let mut save_layout = false;
                        let mut run_fit_scale = false;
                        ui.horizontal_wrapped(|ui| {
                            if ui.button("Save Threshold").clicked() {
                                save_pack = true;
                            }
                            if ui.button("Save Layout").clicked() {
                                save_layout = true;
                            }
                            if ui
                                .add_enabled(
                                    self.freeze_frame.is_some() && zone_snapshot.is_some(),
                                    egui::Button::new("Auto-Fit Scale"),
                                )
                                .on_hover_text(
                                    "Search template scale 0.50–1.50 against the current captured frame",
                                )
                                .clicked()
                            {
                                run_fit_scale = true;
                            }
                        });

                        if save_pack {
                            match profile.save_pack() {
                                Ok(()) => {
                                    self.pack_dirty = false;
                                    self.message =
                                        Some(("Threshold saved to pack.toml".into(), false));
                                    action = CalibrationAction::ProfileChanged;
                                }
                                Err(e) => {
                                    self.message =
                                        Some((format!("Failed to save pack.toml: {e:#}"), true));
                                }
                            }
                        }
                        if save_layout {
                            match profile.save_layout() {
                                Ok(()) => {
                                    self.message =
                                        Some(("Layout saved to layout.toml".into(), false));
                                    action = CalibrationAction::ProfileChanged;
                                }
                                Err(e) => {
                                    self.message =
                                        Some((format!("Failed to save layout.toml: {e:#}"), true));
                                }
                            }
                        }
                        if run_fit_scale && self.fit_selected_scale(profile, &id) {
                            action = CalibrationAction::ProfileChanged;
                        }

                        if let Some((text, is_error)) = &self.message {
                            ui.add_space(4.0);
                            ui.colored_label(
                                if *is_error {
                                    theme::DANGER
                                } else {
                                    theme::READY
                                },
                                text,
                            );
                        }

                        // Интерактивный холст стоп-кадра для выбора зоны мышкой и снятия эталона.
                        ui.add_space(6.0);
                        if self.draw_freeze_canvas(ctx, ui, profile, &id) {
                            action = CalibrationAction::ProfileChanged;
                        }
                    });
            });

        action
    }

    fn draw_bundle_panel(&mut self, ui: &mut egui::Ui, profile: &mut Profile) -> bool {
        let mut changed = false;
        egui::Frame::none()
            .fill(theme::SURFACE)
            .stroke(egui::Stroke::new(1.0_f32, theme::SUBTLE_BORDER))
            .inner_margin(egui::Margin::same(6.0))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.label(egui::RichText::new(".gvgpack file:").size(11.5).color(theme::MUTED));
                    ui.add(
                        egui::TextEdit::singleline(&mut self.bundle_path_input)
                            .desired_width(ui.available_width() - 10.0),
                    );
                });
                ui.horizontal_wrapped(|ui| {
                    ui.checkbox(&mut self.bundle_include_layout, "Include personal zones (layout)");
                    if ui.button("Export").clicked() {
                        let p = PathBuf::from(self.bundle_path_input.trim().trim_matches('"'));
                        self.message = Some(match export_profile(profile, &p, self.bundle_include_layout) {
                            Ok(n) => (format!("Exported to {} ({n} templates)", p.display()), false),
                            Err(e) => (format!("Export failed: {e:#}"), true),
                        });
                    }
                    if ui.button("Import").clicked() {
                        let p = PathBuf::from(self.bundle_path_input.trim().trim_matches('"'));
                        match import_profile(&p, &profile.root, self.bundle_include_layout) {
                            Ok(imported) => {
                                *profile = imported;
                                self.selected = profile.pack.triggers.first().map(|t| t.id.clone());
                                self.tpl_preview_id = None;
                                self.pack_dirty = false;
                                self.message = Some(("Profile imported and reloaded".into(), false));
                                changed = true;
                            }
                            Err(e) => {
                                self.message = Some((format!("Import failed: {e:#}"), true));
                            }
                        }
                    }
                });
            });
        changed
    }

    fn draw_new_trigger_form(&mut self, ui: &mut egui::Ui, profile: &mut Profile) -> bool {
        let mut changed = false;
        egui::Frame::none()
            .fill(theme::SURFACE)
            .stroke(egui::Stroke::new(1.0_f32, theme::SUBTLE_BORDER))
            .inner_margin(egui::Margin::same(6.0))
            .show(ui, |ui| {
                ui.strong("New Trigger");
                ui.horizontal(|ui| {
                    ui.label("ID:");
                    ui.add(
                        egui::TextEdit::singleline(&mut self.new_trigger.id)
                            .hint_text("e.g. enemy_shield")
                            .desired_width(120.0),
                    );
                    ui.label("Label:");
                    ui.add(
                        egui::TextEdit::singleline(&mut self.new_trigger.label)
                            .hint_text("Display name")
                            .desired_width(130.0),
                    );
                });
                ui.horizontal_wrapped(|ui| {
                    egui::ComboBox::from_id_salt("new_trig_kind")
                        .selected_text(format!("{:?}", self.new_trigger.kind))
                        .width(72.0)
                        .show_ui(ui, |ui| {
                            ui.selectable_value(&mut self.new_trigger.kind, TriggerKind::Alert, "Alert");
                            ui.selectable_value(&mut self.new_trigger.kind, TriggerKind::Buff, "Buff");
                            ui.selectable_value(&mut self.new_trigger.kind, TriggerKind::Skill, "Skill");
                            ui.selectable_value(&mut self.new_trigger.kind, TriggerKind::Manual, "Manual");
                        });
                    egui::ComboBox::from_id_salt("new_trig_side")
                        .selected_text(format!("{:?}", self.new_trigger.side))
                        .width(72.0)
                        .show_ui(ui, |ui| {
                            ui.selectable_value(&mut self.new_trigger.side, TriggerSide::Ally, "Ally");
                            ui.selectable_value(&mut self.new_trigger.side, TriggerSide::Enemy, "Enemy");
                            ui.selectable_value(&mut self.new_trigger.side, TriggerSide::Neutral, "Neutral");
                        });
                    ui.label("CD (s):");
                    ui.add(egui::TextEdit::singleline(&mut self.new_trigger.cooldown_s).desired_width(42.0));
                    ui.label("Eff (s):");
                    ui.add(egui::TextEdit::singleline(&mut self.new_trigger.effect_s).desired_width(42.0));
                });
                ui.horizontal(|ui| {
                    ui.label("Hotkey:");
                    ui.add(
                        egui::TextEdit::singleline(&mut self.new_trigger.hotkey)
                            .hint_text("ctrl+alt+6")
                            .desired_width(96.0),
                    );
                    if ui.button("Add").clicked() {
                        let id = self.new_trigger.id.trim().to_string();
                        let valid_id = !id.is_empty()
                            && id.len() <= 64
                            && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-');
                        if !valid_id {
                            self.message = Some((
                                "ID must contain only ASCII letters, digits, '_' or '-'".into(),
                                true,
                            ));
                        } else if profile.trigger(&id).is_some() {
                            self.message = Some((format!("Trigger '{id}' already exists"), true));
                        } else {
                            let label = self.new_trigger.label.trim();
                            let label = if label.is_empty() { None } else { Some(label.to_string()) };
                            let cooldown_s = self.new_trigger.cooldown_s.trim().parse::<f32>().ok().filter(|v| *v > 0.0);
                            let timer_s = self.new_trigger.effect_s.trim().parse::<f32>().ok().filter(|v| *v > 0.0);
                            let hotkey = self.new_trigger.hotkey.trim();
                            let hotkey = if hotkey.is_empty() { None } else { Some(hotkey.to_string()) };
                            let template = (self.new_trigger.kind != TriggerKind::Manual)
                                .then(|| PathBuf::from(format!("templates/{id}.png")));
                            profile.pack.triggers.push(TriggerDef {
                                id: id.clone(),
                                kind: self.new_trigger.kind,
                                label,
                                description: None,
                                template,
                                threshold: 0.85,
                                min_frames: 2,
                                lockout_s: 20.0,
                                timer_s,
                                cooldown_s,
                                actions: vec![Action::Gui],
                                voice_line: None,
                                hotkey,
                                short_label: None,
                                icon: None,
                                category: self.new_trigger.category,
                                side: self.new_trigger.side,
                                long_cooldown: cooldown_s.is_some_and(|c| c >= 120.0),
                                show_last_s: None,
                                ocr_patterns: Vec::new(),
                                ocr_exclude: Vec::new(),
                                banner_tint: None,
                                toast: Some(true),
                            });
                            if let Err(e) = profile.save_pack() {
                                self.message = Some((format!("Failed to write pack.toml: {e:#}"), true));
                            } else {
                                self.selected = Some(id.clone());
                                self.new_trigger = NewTriggerForm::default();
                                self.message = Some((
                                    format!("Added trigger '{id}'. Draw a ROI and crop a template on a captured frame."),
                                    false,
                                ));
                                changed = true;
                            }
                        }
                    }
                });
            });
        changed
    }

    fn draw_freeze_canvas(
        &mut self,
        ctx: &egui::Context,
        ui: &mut egui::Ui,
        profile: &mut Profile,
        selected_id: &str,
    ) -> bool {
        let Some(frame) = self.freeze_frame.clone() else {
            egui::Frame::none()
                .fill(theme::SURFACE)
                .stroke(egui::Stroke::new(1.0_f32, theme::SUBTLE_BORDER))
                .inner_margin(egui::Margin::same(8.0))
                .show(ui, |ui| {
                    ui.colored_label(
                        theme::MUTED,
                        "Click \"Capture Frame\" or open a PNG above to draw a search zone (ROI) or crop a template.",
                    );
                });
            return false;
        };

        let Some(tex) = &self.freeze_texture else {
            return false;
        };

        ui.horizontal_wrapped(|ui| {
            ui.label(egui::RichText::new("Drag mode:").size(11.5).color(theme::MUTED));
            ui.selectable_value(&mut self.drag_mode, DragMode::ZoneRoi, "Zone (ROI)");
            ui.selectable_value(&mut self.drag_mode, DragMode::TemplateCrop, "Template (PNG)");
            ui.label(
                egui::RichText::new(format!("{}×{}", frame.width(), frame.height()))
                    .size(11.0)
                    .monospace()
                    .color(theme::MUTED),
            );
        });

        let avail_w = ui.available_width().max(160.0);
        let aspect = frame.height() as f32 / frame.width().max(1) as f32;
        let canvas_h = (avail_w * aspect).clamp(110.0, 260.0);
        let canvas_w = (canvas_h / aspect).min(avail_w);
        let (rect, response) =
            ui.allocate_exact_size(egui::vec2(canvas_w, canvas_h), egui::Sense::drag());

        ui.painter().image(
            tex.id(),
            rect,
            egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
            egui::Color32::WHITE,
        );
        ui.painter()
            .rect_stroke(rect, 0.0, egui::Stroke::new(1.0_f32, theme::BORDER));

        // Рисуем текущую зону выбранного триггера.
        if let Some(zone) = profile.layout.zones.iter().find(|z| z.trigger == selected_id) {
            let [x1, y1, x2, y2] = zone.roi.0;
            let zrect = egui::Rect::from_min_max(
                egui::pos2(rect.left() + x1 * rect.width(), rect.top() + y1 * rect.height()),
                egui::pos2(rect.left() + x2 * rect.width(), rect.top() + y2 * rect.height()),
            );
            ui.painter()
                .rect_stroke(zrect, 0.0, egui::Stroke::new(2.0_f32, theme::FOCUS));
        }

        if response.drag_started() {
            self.drag_start = response.interact_pointer_pos();
            self.drag_current = self.drag_start;
        }
        if response.dragged() {
            if let Some(pos) = response.interact_pointer_pos() {
                self.drag_current = Some(pos.clamp(rect.min, rect.max));
            }
        }

        let mut changed = false;
        if let (Some(a), Some(b)) = (self.drag_start, self.drag_current) {
            let sel = egui::Rect::from_two_pos(a, b).intersect(rect);
            let sel_color = match self.drag_mode {
                DragMode::ZoneRoi => theme::FOCUS,
                DragMode::TemplateCrop => theme::WARNING,
            };
            ui.painter()
                .rect_filled(sel, 0.0, sel_color.gamma_multiply(0.18));
            ui.painter()
                .rect_stroke(sel, 0.0, egui::Stroke::new(1.5_f32, sel_color));

            if response.drag_stopped() {
                self.drag_start = None;
                self.drag_current = None;
                if sel.width() >= 4.0 && sel.height() >= 4.0 {
                    let roi = Roi([
                        ((sel.left() - rect.left()) / rect.width()).clamp(0.0, 1.0),
                        ((sel.top() - rect.top()) / rect.height()).clamp(0.0, 1.0),
                        ((sel.right() - rect.left()) / rect.width()).clamp(0.0, 1.0),
                        ((sel.bottom() - rect.top()) / rect.height()).clamp(0.0, 1.0),
                    ]);
                    match self.drag_mode {
                        DragMode::ZoneRoi => {
                            if let Some(z) =
                                profile.layout.zones.iter_mut().find(|z| z.trigger == selected_id)
                            {
                                z.roi = roi;
                            } else {
                                profile.layout.zones.push(Zone {
                                    trigger: selected_id.to_string(),
                                    roi,
                                    scale: 1.0,
                                    fresh_template: None,
                                });
                            }
                            profile.layout.layout.resolution = [frame.width(), frame.height()];
                            match profile.save_layout() {
                                Ok(()) => {
                                    self.message = Some((
                                        format!("Updated ROI zone for '{selected_id}'"),
                                        false,
                                    ));
                                    self.recompute_offline_score(profile);
                                    changed = true;
                                }
                                Err(e) => {
                                    self.message =
                                        Some((format!("Failed to save zone: {e:#}"), true));
                                }
                            }
                        }
                        DragMode::TemplateCrop => {
                            let crop = frame.crop_rgba(&roi);
                            let safe_name: String = selected_id
                                .chars()
                                .map(|c| {
                                    if c.is_ascii_alphanumeric() || c == '_' || c == '-' {
                                        c
                                    } else {
                                        '_'
                                    }
                                })
                                .collect();
                            let rel = PathBuf::from(format!("templates/{safe_name}.png"));
                            match (|| -> anyhow::Result<()> {
                                let dest = profile.safe_resolve_path(&rel)?;
                                if let Some(parent) = dest.parent() {
                                    std::fs::create_dir_all(parent)?;
                                }
                                crop.save(&dest)?;
                                if let Some(def) = profile
                                    .pack
                                    .triggers
                                    .iter_mut()
                                    .find(|t| t.id == selected_id)
                                {
                                    def.template = Some(rel.clone());
                                }
                                profile.save_pack()?;
                                Ok(())
                            })() {
                                Ok(()) => {
                                    self.tpl_preview_id = None;
                                    self.ensure_template_preview(ctx, profile, selected_id);
                                    self.recompute_offline_score(profile);
                                    self.message = Some((
                                        format!(
                                            "Saved {}×{} template to {}",
                                            crop.width(),
                                            crop.height(),
                                            rel.display()
                                        ),
                                        false,
                                    ));
                                    changed = true;
                                }
                                Err(e) => {
                                    self.message =
                                        Some((format!("Failed to save template: {e:#}"), true));
                                }
                            }
                        }
                    }
                }
            }
        }
        changed
    }

    fn capture_freeze_frame(&mut self, ctx: &egui::Context, handle: &Handle) {
        if let Ok(slot) = handle.latest_frame.lock() {
            if let Some(frame) = slot.as_ref() {
                self.set_freeze_frame(ctx, Arc::clone(frame));
                self.message = Some(("Captured frame from active screen capture".into(), false));
                return;
            }
        }
        #[cfg(windows)]
        {
            match crate::capture::wgc::WgcSource::grab_once(
                handle.config.capture_target.as_deref(),
                std::time::Duration::from_secs(2),
            ) {
                Ok(frame) => {
                    self.set_freeze_frame(ctx, Arc::new(frame));
                    self.message = Some(("Captured screen frame (WGC)".into(), false));
                }
                Err(e) => {
                    self.message = Some((format!("Failed to capture frame: {e:#}"), true));
                }
            }
        }
        #[cfg(not(windows))]
        {
            self.message = Some((
                "Screen capture is only available on Windows; open a PNG screenshot below".into(),
                true,
            ));
        }
    }

    fn load_freeze_png(&mut self, ctx: &egui::Context, path: &Path) {
        match image::open(path) {
            Ok(img) => {
                let frame = Frame {
                    image: img.into_rgba8(),
                    captured_at: crate::now_s(),
                };
                self.set_freeze_frame(ctx, Arc::new(frame));
                self.message = Some((format!("Loaded frame {}", path.display()), false));
            }
            Err(e) => {
                self.message = Some((format!("Failed to read PNG: {e}"), true));
            }
        }
    }

    fn set_freeze_frame(&mut self, ctx: &egui::Context, frame: Arc<Frame>) {
        let color = rgba_to_color_image(&frame.image, 1280);
        let tex = ctx.load_texture("cal_freeze_frame", color, egui::TextureOptions::LINEAR);
        self.freeze_texture = Some(tex);
        self.freeze_frame = Some(frame);
        self.drag_start = None;
        self.drag_current = None;
    }

    fn ensure_template_preview(
        &mut self,
        ctx: &egui::Context,
        profile: &Profile,
        trigger_id: &str,
    ) {
        if self.tpl_preview_id.as_deref() == Some(trigger_id) {
            return;
        }
        self.tpl_preview_id = Some(trigger_id.to_string());
        self.tpl_preview_tex = profile
            .trigger(trigger_id)
            .and_then(|d| d.template.as_ref())
            .and_then(|rel| profile.safe_resolve_path(rel).ok())
            .and_then(|p| image::open(p).ok())
            .map(|img| {
                let rgba = img.into_rgba8();
                let color = rgba_to_color_image(&rgba, 512);
                ctx.load_texture(
                    format!("cal_tpl_{trigger_id}"),
                    color,
                    egui::TextureOptions::LINEAR,
                )
            });
    }

    fn recompute_offline_score(&mut self, profile: &Profile) {
        self.offline_score = None;
        let (Some(frame), Some(id)) = (&self.freeze_frame, &self.selected) else {
            return;
        };
        let Some(def) = profile.trigger(id) else { return };
        let Some(zone) = profile.layout.zones.iter().find(|z| z.trigger == *id) else {
            return;
        };
        let Some(tpl_rel) = &def.template else { return };
        let Ok(tpl_path) = profile.safe_resolve_path(tpl_rel) else {
            return;
        };
        let Ok(tpl_rgba) = crate::detect::load_rgba(&tpl_path) else {
            return;
        };
        let scaled_rgba = ncc::rescale_rgba(&tpl_rgba, zone.scale);
        let scaled_gray = image::DynamicImage::ImageRgba8(scaled_rgba.clone()).into_luma8();
        let mut det = ncc::NccDetector::new(id, scaled_gray).with_color_template(scaled_rgba);
        let crop = frame.crop_rgba(&zone.roi);
        use crate::detect::Detector;
        self.offline_score = Some(det.detect_rgba(&crop).confidence);
    }

    fn fit_selected_scale(&mut self, profile: &mut Profile, id: &str) -> bool {
        let Some(frame) = &self.freeze_frame else {
            return false;
        };
        let Some(def) = profile.trigger(id) else { return false };
        let Some(tpl_rel) = &def.template else {
            self.message = Some(("Trigger has no template file configured".into(), true));
            return false;
        };
        let Some(zone_idx) = profile.layout.zones.iter().position(|z| z.trigger == id) else {
            self.message = Some(("Draw a search zone (ROI) first".into(), true));
            return false;
        };
        let Ok(tpl_path) = profile.safe_resolve_path(tpl_rel) else {
            return false;
        };
        let Ok(tpl) = load_gray(&tpl_path) else {
            self.message = Some(("Failed to open template image for scale fitting".into(), true));
            return false;
        };
        let zone_gray = frame.crop_gray(&profile.layout.zones[zone_idx].roi);
        let (scale, score) = ncc::best_scale(&zone_gray, &tpl);
        if score < 0.70 {
            self.message = Some((
                format!("Match score too low ({score:.2} at {scale:.2}×); scale unchanged"),
                true,
            ));
            return false;
        }
        profile.layout.zones[zone_idx].scale = scale;
        match profile.save_layout() {
            Ok(()) => {
                self.recompute_offline_score(profile);
                self.message = Some((
                    format!("Fitted scale {scale:.2}× (match {score:.2}) and saved"),
                    false,
                ));
                true
            }
            Err(e) => {
                self.message = Some((format!("Failed to save scale: {e:#}"), true));
                false
            }
        }
    }
}

fn rgba_to_color_image(img: &RgbaImage, max_width: u32) -> egui::ColorImage {
    let resized = if img.width() > max_width {
        let h = ((img.height() as f32) * (max_width as f32 / img.width() as f32)).round() as u32;
        image::imageops::resize(img, max_width, h.max(1), image::imageops::FilterType::Triangle)
    } else {
        img.clone()
    };
    let size = [resized.width() as usize, resized.height() as usize];
    egui::ColorImage::from_rgba_unmultiplied(size, resized.as_raw())
}

fn draw_score_meter(ui: &mut egui::Ui, score: f32, threshold: f32) {
    let margin = score - threshold;
    let score_color = if margin >= 0.0 {
        theme::READY
    } else {
        theme::MUTED
    };
    egui::Frame::none()
        .fill(theme::SURFACE)
        .stroke(egui::Stroke::new(1.0_f32, theme::SUBTLE_BORDER))
        .inner_margin(egui::Margin::same(6.0))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label(
                    egui::RichText::new("Live ZNCC Match")
                        .size(11.5)
                        .color(theme::MUTED),
                );
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.label(
                        egui::RichText::new(format!("{score:.2}"))
                            .size(12.0)
                            .monospace()
                            .strong()
                            .color(score_color),
                    );
                });
            });
            let width = ui.available_width().max(80.0);
            let (rect, _) =
                ui.allocate_exact_size(egui::vec2(width, 10.0), egui::Sense::hover());
            ui.painter().rect_filled(rect, 0.0, theme::BACKGROUND);
            ui.painter()
                .rect_stroke(rect, 0.0, egui::Stroke::new(1.0_f32, theme::BORDER));

            let norm = |v: f32| ((v - 0.50) / 0.50).clamp(0.0, 1.0);
            let fill_w = rect.width() * norm(score);
            if fill_w > 0.5 {
                ui.painter().rect_filled(
                    egui::Rect::from_min_size(rect.min, egui::vec2(fill_w, rect.height())),
                    0.0,
                    score_color,
                );
            }
            let marker_x = rect.left() + rect.width() * norm(threshold);
            ui.painter().line_segment(
                [
                    egui::pos2(marker_x, rect.top()),
                    egui::pos2(marker_x, rect.bottom()),
                ],
                egui::Stroke::new(2.0_f32, theme::WARNING),
            );
        });
}
