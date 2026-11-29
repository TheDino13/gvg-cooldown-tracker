//! Вкладка «Калибровка» (этап M1).
//!
//! 1. «Добавить триггер»: стоп-кадр экрана, игрок обводит мышкой прямоугольник зоны.
//! 2. «Снять эталон» (кнопкой или хоткеем), когда событие на экране: обводит саму иконку
//!    или фразу, вырезка сохраняется как PNG в `templates/`.
//! 3. Ползунок порога с живым значением совпадения.
//! 4. Подбор масштаба 0,8–1,25 один раз ([`crate::detect::ncc::best_scale`]), пишется в раскладку.
//! 5. «Импорт/экспорт профиля» (этап M3).

use crate::config::Profile;
use eframe::egui;

pub struct CalibrationState {
    selected: Option<String>,
    /// Живое значение совпадения выбранного триггера (обновляет поток захвата).
    live_score: f32,
    message: Option<String>,
}

impl CalibrationState {
    pub fn new(_profile: &Profile) -> Self {
        Self { selected: None, live_score: 0.0, message: None }
    }

    pub fn ui(&mut self, ui: &mut egui::Ui, profile: &mut Profile) {
        ui.horizontal(|ui| {
            if ui.button("Добавить триггер").clicked() {
                // TODO(M1): взять стоп-кадр из захвата и открыть окно выбора прямоугольника.
                self.message = Some("Выбор зоны мышкой появится в M1".into());
            }
            if ui.button("Импорт профиля").clicked() || ui.button("Экспорт профиля").clicked() {
                // TODO(M3): zip с pack.toml, layout.toml и templates/.
                self.message = Some("Импорт/экспорт появится в M3".into());
            }
        });
        if let Some(m) = &self.message {
            ui.label(m);
        }
        ui.separator();

        egui::SidePanel::left("cal_list").show_inside(ui, |ui| {
            for t in &profile.pack.triggers {
                let has_zone = profile.layout.zones.iter().any(|z| z.trigger == t.id);
                let mark = if has_zone { "✔" } else { "○" };
                ui.selectable_value(&mut self.selected, Some(t.id.clone()), format!("{mark} {}", t.label()));
            }
        });

        let Some(id) = self.selected.clone() else {
            ui.label("Выберите триггер слева");
            return;
        };
        let Some(def) = profile.pack.triggers.iter_mut().find(|t| t.id == id) else { return };
        ui.heading(def.label().to_string());
        // TODO(M1): превью зоны (текущий кадр) и эталона (PNG) рядом.
        ui.label(format!("Совпадение сейчас: {:.2}", self.live_score));
        ui.add(egui::Slider::new(&mut def.threshold, 0.5..=1.0).text("порог"));
        if ui.button("Снять эталон").clicked() {
            // TODO(M1): стоп-кадр → прямоугольник иконки → templates/<id>.png → обновить детектор.
        }
        if ui.button("Сохранить раскладку").clicked() {
            self.message = Some(match profile.save_layout() {
                Ok(()) => "Раскладка сохранена".into(),
                Err(e) => format!("Ошибка: {e:#}"),
            });
        }
    }
}
