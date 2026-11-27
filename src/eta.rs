use std::collections::HashMap;

use crate::i18n::{tr, Language};

/// Motor de Progreso Fluido y Estimación Dinámica:
/// **ChronoFlow EMA v3 (Holt Damped Velocity + Winsorized Outlier-Resistant EMA)**
///
/// Características v1.0.0:
/// 1. **Winsorized EMA:** acota picos atípicos puntuales (`[0.4*prior, 1.8*prior]`) antes de actualizar
///    el histórico en `./logs/system_metrics.json`.
/// 2. **Tendencia de velocidad Holt amortiguada:** seguimiento en vivo del `%` de DISM y SFC.
/// 3. **Curva hiperbólica suave $C^1$ (`r / (r + 0.82)`):** elimina frenazos artificiales.
/// 4. **Compensación de modo segundo plano y localización completa (`es`/`en`).**
/// 5. **Cancelación limpia:** congela en `Cancelled` sin contaminar métricas EMA.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChronoFlowState {
    Idle,
    Running,
    Completed,
    Cancelled,
    Error,
}

#[derive(Debug, Clone)]
#[allow(dead_code)]
pub struct ChronoFlowSnapshot {
    pub progress_pct: f64,
    pub remaining_sec: f64,
    pub eta_display: String,
    pub pace_factor: f64,
    pub state: ChronoFlowState,
}

#[derive(Debug, Clone)]
pub struct ChronoFlowEtaEngine {
    keys: Vec<String>,
    expected_sec: Vec<f64>,
    start_pct: Vec<f64>,
    end_pct: Vec<f64>,
    index_by_key: HashMap<String, usize>,
    active_idx: Option<usize>,
    total_planned_sec: f64,
    completed_planned_sec: f64,
    completed_actual_sec: f64,
    pace_ema: f64,
    stage_sub_pct: f64,
    stage_has_real_sub: bool,
    stage_effective_sec: f64,
    last_sub_pct: f64,
    last_sub_elapsed: f64,
    holt_velocity_ema: f64,
    smoothed_eta_sec: f64,
    max_progress_pct: f64,
    state: ChronoFlowState,
    had_cancellation: bool,
    background_throttled: bool,
    used_background_mode: bool,
}

impl Default for ChronoFlowEtaEngine {
    fn default() -> Self {
        Self::new()
    }
}

impl ChronoFlowEtaEngine {
    pub fn new() -> Self {
        Self {
            keys: Vec::new(),
            expected_sec: Vec::new(),
            start_pct: Vec::new(),
            end_pct: Vec::new(),
            index_by_key: HashMap::new(),
            active_idx: None,
            total_planned_sec: 1.0,
            completed_planned_sec: 0.0,
            completed_actual_sec: 0.0,
            pace_ema: 1.0,
            stage_sub_pct: 0.0,
            stage_has_real_sub: false,
            stage_effective_sec: 10.0,
            last_sub_pct: 0.0,
            last_sub_elapsed: 0.0,
            holt_velocity_ema: 0.0,
            smoothed_eta_sec: -1.0,
            max_progress_pct: 0.0,
            state: ChronoFlowState::Idle,
            had_cancellation: false,
            background_throttled: false,
            used_background_mode: false,
        }
    }

    pub fn reset(&mut self) {
        *self = Self::new();
    }

    pub fn configure_plan(&mut self, stages: &[(String, f64)]) {
        self.reset();
        if stages.is_empty() {
            return;
        }
        let mut total = 0.0;
        for (idx, (key, sec)) in stages.iter().enumerate() {
            let clamped = sec.max(1.0);
            self.keys.push(key.clone());
            self.expected_sec.push(clamped);
            self.index_by_key.insert(key.to_ascii_uppercase(), idx);
            total += clamped;
        }
        self.total_planned_sec = total.max(1.0);
        let mut cursor = 0.0;
        for &sec in &self.expected_sec {
            let span = (sec / self.total_planned_sec) * 100.0;
            self.start_pct.push(cursor);
            cursor = (cursor + span).min(100.0);
            self.end_pct.push(cursor);
        }
        if let Some(last) = self.end_pct.last_mut() {
            *last = 100.0;
        }
        self.smoothed_eta_sec = self.total_planned_sec;
        self.state = ChronoFlowState::Running;
    }

    pub fn set_background_mode(&mut self, enabled: bool) {
        self.background_throttled = enabled;
        if enabled {
            self.used_background_mode = true;
        }
    }

    pub fn begin_stage(&mut self, key: &str) {
        if self.had_cancellation {
            return;
        }
        if let Some(&idx) = self.index_by_key.get(&key.to_ascii_uppercase()) {
            self.active_idx = Some(idx);
            self.stage_sub_pct = 0.0;
            self.stage_has_real_sub = false;
            self.last_sub_pct = 0.0;
            self.last_sub_elapsed = 0.0;
            self.holt_velocity_ema = 0.0;
            self.stage_effective_sec = self.expected_sec[idx] * self.pace_ema;
            if self.start_pct[idx] > self.max_progress_pct {
                self.max_progress_pct = self.start_pct[idx];
            }
            self.state = ChronoFlowState::Running;
        }
    }

    /// Actualiza progreso real observado (ej. DISM/SFC) usando estimador de velocidad Holt amortiguado.
    pub fn update_stage_sub_progress(&mut self, real_fraction_01: f64, stage_elapsed_sec: f64) {
        if self.had_cancellation {
            return;
        }
        let f = real_fraction_01.clamp(0.0, 0.99);
        let df = f - self.last_sub_pct;
        let dt = stage_elapsed_sec - self.last_sub_elapsed;

        if df > 0.005 && dt >= 0.35 {
            let inst_vel = (df / dt).clamp(0.0001, 0.5);
            if self.holt_velocity_ema <= 0.0 {
                self.holt_velocity_ema = inst_vel;
            } else {
                self.holt_velocity_ema = (0.68 * self.holt_velocity_ema) + (0.32 * inst_vel);
            }
            self.last_sub_pct = f;
            self.last_sub_elapsed = stage_elapsed_sec;
        }

        self.stage_has_real_sub = true;
        self.stage_sub_pct = f;

        if let Some(idx) = self.active_idx {
            if f >= 0.03 && stage_elapsed_sec >= 1.2 {
                let prior = self.expected_sec[idx] * self.pace_ema;
                let cumulative_obs = stage_elapsed_sec / f;
                let holt_obs = if self.holt_velocity_ema > 0.0001 {
                    stage_elapsed_sec + ((1.0 - f) / self.holt_velocity_ema)
                } else {
                    cumulative_obs
                };
                let blended_obs = ((0.55 * cumulative_obs) + (0.45 * holt_obs))
                    .clamp(prior * 0.25, prior * 3.5);
                let conf = (f * 1.25).min(0.88);
                let target_eff = ((1.0 - conf) * prior) + (conf * blended_obs);
                self.stage_effective_sec = (0.72 * self.stage_effective_sec) + (0.28 * target_eff);
            }
        }
    }

    /// Completa una etapa y devuelve la nueva estimación Winsorized EMA resistente a *outliers*.
    /// Devuelve `None` si la ejecución fue cancelada o limitada en modo segundo plano.
    pub fn complete_stage(&mut self, key: &str, actual_stage_sec: f64) -> Option<f64> {
        if self.had_cancellation {
            return None;
        }
        let safe_actual = actual_stage_sec.max(0.5);
        if let Some(&idx) = self.index_by_key.get(&key.to_ascii_uppercase()) {
            let planned = self.expected_sec[idx];
            self.completed_planned_sec += planned;
            self.completed_actual_sec += safe_actual;
            if self.completed_planned_sec >= 5.0 {
                let raw_pace = (self.completed_actual_sec / self.completed_planned_sec)
                    .clamp(0.45, 2.25);
                self.pace_ema = (0.65 * self.pace_ema) + (0.35 * raw_pace);
            }
            if self.end_pct[idx] > self.max_progress_pct {
                self.max_progress_pct = self.end_pct[idx];
            }
            self.stage_sub_pct = 1.0;
            self.stage_has_real_sub = true;

            if self.used_background_mode {
                return None;
            }
            let winsorized = safe_actual.clamp(planned * 0.40, planned * 1.80);
            let updated = (((0.35 * winsorized) + (0.65 * planned)) * 10.0).round() / 10.0;
            return Some(updated);
        }
        None
    }

    pub fn mark_cancelled(&mut self, lang: Language) -> ChronoFlowSnapshot {
        self.had_cancellation = true;
        self.state = ChronoFlowState::Cancelled;
        self.smoothed_eta_sec = 0.0;
        ChronoFlowSnapshot {
            progress_pct: self.max_progress_pct,
            remaining_sec: 0.0,
            eta_display: tr(lang).status_cancelled_label.to_string(),
            pace_factor: self.pace_ema,
            state: ChronoFlowState::Cancelled,
        }
    }

    pub fn mark_error(&mut self) {
        self.state = ChronoFlowState::Error;
    }

    pub fn should_persist_ema(&self) -> bool {
        !self.had_cancellation
            && !self.used_background_mode
            && self.state != ChronoFlowState::Cancelled
    }

    pub fn format_eta(rem_seconds: f64, total_elapsed_sec: f64, lang: Language) -> String {
        if total_elapsed_sec < 1.2 && rem_seconds > 15.0 {
            return tr(lang).status_eta_calc.to_string();
        }
        if rem_seconds <= 4.5 {
            return "ETA <5s".to_string();
        }
        let secs = rem_seconds.round() as u64;
        let mins = secs / 60;
        let rem_s = secs % 60;
        if mins >= 60 {
            let hrs = mins / 60;
            let rem_m = mins % 60;
            format!("ETA ~{hrs}h {rem_m}m")
        } else if mins > 0 {
            format!("ETA ~{mins}m {rem_s:02}s")
        } else {
            format!("ETA ~{rem_s}s")
        }
    }

    pub fn evaluate(
        &mut self,
        total_elapsed_sec: f64,
        stage_elapsed_sec: f64,
        dt_sec: f64,
        finished: bool,
        lang: Language,
    ) -> ChronoFlowSnapshot {
        let s = tr(lang);
        if self.had_cancellation || self.state == ChronoFlowState::Cancelled {
            return ChronoFlowSnapshot {
                progress_pct: self.max_progress_pct,
                remaining_sec: 0.0,
                eta_display: s.status_cancelled_label.to_string(),
                pace_factor: self.pace_ema,
                state: ChronoFlowState::Cancelled,
            };
        }

        if finished {
            self.max_progress_pct = 100.0;
            self.smoothed_eta_sec = 0.0;
            if self.state != ChronoFlowState::Error {
                self.state = ChronoFlowState::Completed;
            }
            return ChronoFlowSnapshot {
                progress_pct: 100.0,
                remaining_sec: 0.0,
                eta_display: if self.state == ChronoFlowState::Error {
                    s.status_completed_errors.to_string()
                } else {
                    s.status_completed.to_string()
                },
                pace_factor: self.pace_ema,
                state: self.state,
            };
        }

        let Some(idx) = self.active_idx else {
            return ChronoFlowSnapshot {
                progress_pct: self.max_progress_pct,
                remaining_sec: self.total_planned_sec.max(1.0),
                eta_display: Self::format_eta(
                    self.total_planned_sec.max(1.0),
                    total_elapsed_sec,
                    lang,
                ),
                pace_factor: self.pace_ema,
                state: self.state,
            };
        };

        let bg_mult = if self.background_throttled { 1.35 } else { 1.0 };
        let s_start = self.start_pct[idx];
        let s_end = self.end_pct[idx];
        let s_span = (s_end - s_start).max(0.0);
        let eff_sec = (self.stage_effective_sec * bg_mult).max(2.0);

        let (sub_frac, rem_current) = if self.stage_has_real_sub {
            let f = self.stage_sub_pct.clamp(0.0, 0.99);
            (f, (eff_sec * (1.0 - f)).max(1.0))
        } else {
            let ratio = stage_elapsed_sec.max(0.0) / eff_sec;
            let f = ((ratio / (ratio + 0.82)) * 1.08).min(0.94);
            let rem = if stage_elapsed_sec <= eff_sec {
                (eff_sec - stage_elapsed_sec).max(1.5)
            } else {
                ((eff_sec * 0.18) + ((stage_elapsed_sec - eff_sec) * 0.10)).max(2.0)
            };
            (f, rem)
        };

        let raw_progress = (s_start + (s_span * sub_frac)).min(99.5);
        if raw_progress > self.max_progress_pct {
            self.max_progress_pct = raw_progress;
        }

        let rem_future: f64 = self.expected_sec[(idx + 1)..]
            .iter()
            .map(|&sec| sec * self.pace_ema * bg_mult)
            .sum();

        let raw_eta = (rem_current + rem_future).max(1.0);
        if self.smoothed_eta_sec < 0.0 {
            self.smoothed_eta_sec = raw_eta;
        } else {
            let alpha = 1.0 - (-dt_sec.max(0.005) * 2.0).exp();
            self.smoothed_eta_sec += (raw_eta - self.smoothed_eta_sec) * alpha;
        }

        ChronoFlowSnapshot {
            progress_pct: self.max_progress_pct,
            remaining_sec: self.smoothed_eta_sec.max(0.0),
            eta_display: Self::format_eta(self.smoothed_eta_sec.max(0.0), total_elapsed_sec, lang),
            pace_factor: self.pace_ema,
            state: self.state,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::{Profile, TASK_KEYS};
    use crate::metrics::default_task_durations;

    #[test]
    fn chronoflow_v3_winsorized_ema_and_holt_velocity() {
        let mut engine = ChronoFlowEtaEngine::new();
        engine.configure_plan(&[
            ("T07".to_string(), 10.0),
            ("T09".to_string(), 100.0),
            ("T11".to_string(), 30.0),
        ]);
        engine.begin_stage("T07");
        let s0 = engine.evaluate(0.5, 0.5, 0.2, false, Language::Es);
        let s1 = engine.evaluate(5.0, 5.0, 0.2, false, Language::Es);
        assert!(s1.progress_pct > s0.progress_pct);
        assert!(s1.progress_pct < 10.0);

        let updated = engine.complete_stage("T07", 120.0).unwrap();
        assert!((updated - 12.8).abs() < 0.05);

        engine.begin_stage("T09");
        engine.update_stage_sub_progress(0.25, 20.0);
        let s2 = engine.evaluate(40.0, 20.0, 0.5, false, Language::En);
        engine.update_stage_sub_progress(0.60, 48.0);
        let s3 = engine.evaluate(68.0, 48.0, 0.5, false, Language::En);
        assert!(s3.progress_pct > s2.progress_pct);
        assert!(s3.eta_display.starts_with("ETA "));

        let done_es = engine.evaluate(120.0, 25.0, 0.2, true, Language::Es);
        assert!((done_es.progress_pct - 100.0).abs() < f64::EPSILON);
        assert_eq!(done_es.state, ChronoFlowState::Completed);
        assert_eq!(done_es.eta_display, "Completado");
        let done_en = engine.evaluate(120.0, 25.0, 0.2, true, Language::En);
        assert_eq!(done_en.eta_display, "Completed");
        assert!(engine.should_persist_ema());
    }

    #[test]
    fn chronoflow_v3_background_cancellation_and_localized_labels() {
        let mut engine = ChronoFlowEtaEngine::new();
        engine.configure_plan(&[("T01".to_string(), 10.0), ("T09".to_string(), 100.0)]);
        assert_eq!(
            ChronoFlowEtaEngine::format_eta(60.0, 0.5, Language::Es),
            "ETA calculando..."
        );
        assert_eq!(
            ChronoFlowEtaEngine::format_eta(60.0, 0.5, Language::En),
            "Calculating ETA..."
        );

        engine.begin_stage("T09");
        engine.set_background_mode(true);
        assert!(!engine.should_persist_ema());
        assert!(engine.complete_stage("T09", 180.0).is_none());

        let snap_es = engine.mark_cancelled(Language::Es);
        assert_eq!(snap_es.state, ChronoFlowState::Cancelled);
        assert_eq!(snap_es.eta_display, "Cancelado");
        let snap_en = engine.mark_cancelled(Language::En);
        assert_eq!(snap_en.eta_display, "Cancelled");
        assert!(!engine.should_persist_ema());
    }

    #[test]
    fn recalibrated_profile_eta_weights_scale_progressively() {
        let weights = default_task_durations();
        let sum_for = |profile: Profile| -> f64 {
            let tasks = profile.default_tasks();
            let mut total = weights["RPT"];
            for (i, &en) in tasks.iter().enumerate() {
                if en {
                    total += weights[TASK_KEYS[i]];
                }
            }
            total
        };
        let basic_s = sum_for(Profile::Basico);
        let std_s = sum_for(Profile::Estandar);
        let deep_s = sum_for(Profile::Profundo);

        // Básico estrictamente ligero (< 12 s), Estándar moderado (25–60 s), Profundo integral (> 400 s)
        assert!(basic_s <= 12.0, "Basic ETA should be ultra-fast, got {basic_s}s");
        assert!(
            std_s > basic_s * 3.0 && std_s <= 60.0,
            "Standard ETA should be balanced, got {std_s}s"
        );
        assert!(
            deep_s > std_s * 5.0,
            "Deep ETA should reflect DISM/WinSxS/SFC, got {deep_s}s"
        );
    }
}
