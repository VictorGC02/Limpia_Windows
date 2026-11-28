use std::collections::HashMap;

use crate::i18n::{tr, Language};
use crate::metrics::TaskEtaStats;

/// Piso técnico mínimo sub-segundo (elimina el inflado artificial de 1.0–2.0 s de v1.0.x).
pub const MIN_STAGE_SEC: f64 = 0.05;

/// Motor de Progreso Fluido y Estimación Dinámica:
/// **ChronoFlow v4 (Sub-second Adaptive SampleCount EMA + Holt Velocity + Live Subtraction)**
///
/// Características v1.1.0:
/// 1. **Precisión sub-segundo (`>= 0.05 s`):** permite que tareas rápidas (`OPT01..04`, `T02..T05`,
///    `T08`, `RPT`) converjan a su duración real (`< 1 s`) sin pisos inflados.
/// 2. **Aprendizaje adaptativo según `sampleCount`:** convergencia rápida en las primeras 1–3
///    ejecuciones reales (`alpha = 0.85 -> 0.65 -> 0.48`), estabilización posterior (`alpha = 0.30`)
///    resistente a *outliers*, excluyendo siempre simulación, cancelación y modo segundo plano.
/// 3. **Descuento real en vivo + sub-progreso:** integra progreso interno real (`DISM`/`SFC` `%`,
///    volúmenes `TRIM`, lotes `rayon`) y descuenta el tiempo transcurrido real de la tarea en curso.
/// 4. **Formato honesto:** `ETA <1s`, `ETA ~3s`, `ETA ~1m 20s` (sin congelar cuentas atrás).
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
pub struct StageCompletionUpdate {
    pub key: String,
    pub new_ema_sec: f64,
    pub stats: TaskEtaStats,
}

#[derive(Debug, Clone)]
pub struct ChronoFlowEtaEngine {
    keys: Vec<String>,
    expected_sec: Vec<f64>,
    sample_counts: Vec<u32>,
    rel_err_ewma: Vec<f64>,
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
    simulation_mode: bool,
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
            sample_counts: Vec::new(),
            rel_err_ewma: Vec::new(),
            start_pct: Vec::new(),
            end_pct: Vec::new(),
            index_by_key: HashMap::new(),
            active_idx: None,
            total_planned_sec: MIN_STAGE_SEC,
            completed_planned_sec: 0.0,
            completed_actual_sec: 0.0,
            pace_ema: 1.0,
            stage_sub_pct: 0.0,
            stage_has_real_sub: false,
            stage_effective_sec: 1.0,
            last_sub_pct: 0.0,
            last_sub_elapsed: 0.0,
            holt_velocity_ema: 0.0,
            smoothed_eta_sec: -1.0,
            max_progress_pct: 0.0,
            state: ChronoFlowState::Idle,
            had_cancellation: false,
            simulation_mode: false,
            background_throttled: false,
            used_background_mode: false,
        }
    }

    pub fn reset(&mut self) {
        *self = Self::new();
    }

    /// Configura el plan de etapas con pesos sub-segundo y estadísticas previas (`sampleCount`).
    pub fn configure_plan_with_stats(
        &mut self,
        stages: &[(String, f64)],
        prev_stats: &HashMap<String, TaskEtaStats>,
        simulation_mode: bool,
    ) {
        self.reset();
        self.simulation_mode = simulation_mode;
        if stages.is_empty() {
            return;
        }
        let mut total = 0.0;
        for (idx, (key, sec)) in stages.iter().enumerate() {
            let clamped = sec.max(MIN_STAGE_SEC);
            let upper = key.to_ascii_uppercase();
            let prev = prev_stats.get(key).or_else(|| prev_stats.get(&upper));
            self.keys.push(key.clone());
            self.expected_sec.push(clamped);
            self.sample_counts
                .push(prev.map(|p| p.sample_count).unwrap_or(0));
            self.rel_err_ewma
                .push(prev.map(|p| p.rel_error_ewma).unwrap_or(0.0));
            self.index_by_key.insert(upper, idx);
            total += clamped;
        }
        self.total_planned_sec = total.max(MIN_STAGE_SEC);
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

    pub fn initial_planned_sec(&self) -> f64 {
        self.total_planned_sec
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
            self.stage_effective_sec = (self.expected_sec[idx] * self.pace_ema).max(MIN_STAGE_SEC);
            if self.start_pct[idx] > self.max_progress_pct {
                self.max_progress_pct = self.start_pct[idx];
            }
            self.state = ChronoFlowState::Running;
        }
    }

    /// Actualiza el progreso real interno observado (`DISM`/`SFC` `%`, volúmenes `TRIM`, lotes `rayon`).
    pub fn update_stage_sub_progress(&mut self, real_fraction_01: f64, stage_elapsed_sec: f64) {
        if self.had_cancellation {
            return;
        }
        let f = real_fraction_01.clamp(0.0, 0.99);
        let df = f - self.last_sub_pct;
        let dt = stage_elapsed_sec - self.last_sub_elapsed;

        if df > 0.005 && dt >= 0.25 {
            let inst_vel = (df / dt).clamp(0.0001, 2.0);
            if self.holt_velocity_ema <= 0.0 {
                self.holt_velocity_ema = inst_vel;
            } else {
                self.holt_velocity_ema = (0.65 * self.holt_velocity_ema) + (0.35 * inst_vel);
            }
            self.last_sub_pct = f;
            self.last_sub_elapsed = stage_elapsed_sec;
        }

        self.stage_has_real_sub = true;
        self.stage_sub_pct = f;

        if let Some(idx) = self.active_idx {
            if f >= 0.03 && stage_elapsed_sec >= 0.4 {
                let prior = (self.expected_sec[idx] * self.pace_ema).max(MIN_STAGE_SEC);
                let cumulative_obs = stage_elapsed_sec / f;
                let holt_obs = if self.holt_velocity_ema > 0.0001 {
                    stage_elapsed_sec + ((1.0 - f) / self.holt_velocity_ema)
                } else {
                    cumulative_obs
                };
                let blended_obs = ((0.55 * cumulative_obs) + (0.45 * holt_obs))
                    .clamp((prior * 0.15).max(MIN_STAGE_SEC), prior * 4.0);
                let conf = (f * 1.35).min(0.90);
                let target_eff = ((1.0 - conf) * prior) + (conf * blended_obs);
                self.stage_effective_sec =
                    ((0.68 * self.stage_effective_sec) + (0.32 * target_eff)).max(MIN_STAGE_SEC);
            }
        }
    }

    /// Completa una etapa y devuelve la nueva estimación calibrada según `sampleCount`.
    /// Devuelve `None` si hubo cancelación, Modo Simulación o limitación en segundo plano.
    pub fn complete_stage(
        &mut self,
        key: &str,
        actual_stage_sec: f64,
    ) -> Option<StageCompletionUpdate> {
        if self.had_cancellation {
            return None;
        }
        let safe_actual = actual_stage_sec.max(MIN_STAGE_SEC);
        let idx = *self.index_by_key.get(&key.to_ascii_uppercase())?;
        let planned = self.expected_sec[idx];
        self.completed_planned_sec += planned;
        self.completed_actual_sec += safe_actual;
        if self.completed_planned_sec >= 1.5 {
            let raw_pace = (self.completed_actual_sec / self.completed_planned_sec).clamp(0.30, 2.50);
            self.pace_ema = (0.60 * self.pace_ema) + (0.40 * raw_pace);
        }
        if self.end_pct[idx] > self.max_progress_pct {
            self.max_progress_pct = self.end_pct[idx];
        }
        self.stage_sub_pct = 1.0;
        self.stage_has_real_sub = true;

        if self.simulation_mode || self.used_background_mode {
            return None;
        }

        let prev_n = self.sample_counts[idx];
        let (alpha, lo_mult, hi_mult) = match prev_n {
            0 => (0.85, 0.0, 4.0),
            1 => (0.65, 0.20, 3.0),
            2 => (0.48, 0.25, 2.5),
            _ => (0.30, 0.40, 2.0),
        };
        let lo = if lo_mult <= 0.0 {
            MIN_STAGE_SEC
        } else {
            (planned * lo_mult).max(MIN_STAGE_SEC)
        };
        let hi = (planned * hi_mult).max(lo);
        let winsorized = safe_actual.clamp(lo, hi);
        let raw_updated = ((alpha * winsorized) + ((1.0 - alpha) * planned)).max(MIN_STAGE_SEC);
        let new_ema_sec = (raw_updated * 100.0).round() / 100.0;

        let rel_err = ((safe_actual - planned).abs() / planned.max(MIN_STAGE_SEC)).min(5.0);
        let prev_rel = self.rel_err_ewma[idx];
        let next_rel = if prev_n == 0 {
            rel_err
        } else {
            (0.70 * prev_rel) + (0.30 * rel_err)
        };
        let next_n = prev_n.saturating_add(1);
        self.sample_counts[idx] = next_n;
        self.rel_err_ewma[idx] = next_rel;

        Some(StageCompletionUpdate {
            key: self.keys[idx].clone(),
            new_ema_sec,
            stats: TaskEtaStats {
                ema_sec: new_ema_sec,
                sample_count: next_n,
                last_actual_sec: (safe_actual * 100.0).round() / 100.0,
                rel_error_ewma: (next_rel * 1000.0).round() / 1000.0,
            },
        })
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
            && !self.simulation_mode
            && !self.used_background_mode
            && self.state != ChronoFlowState::Cancelled
    }

    pub fn format_eta(rem_seconds: f64, total_elapsed_sec: f64, lang: Language) -> String {
        if total_elapsed_sec < 0.8 && rem_seconds > 25.0 {
            return tr(lang).status_eta_calc.to_string();
        }
        if rem_seconds < 1.0 {
            return "ETA <1s".to_string();
        }
        let secs = rem_seconds.round().max(1.0) as u64;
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
            let rem = (self.total_planned_sec - total_elapsed_sec).max(0.0);
            return ChronoFlowSnapshot {
                progress_pct: self.max_progress_pct,
                remaining_sec: rem,
                eta_display: Self::format_eta(rem, total_elapsed_sec, lang),
                pace_factor: self.pace_ema,
                state: self.state,
            };
        };

        let bg_mult = if self.background_throttled { 1.35 } else { 1.0 };
        let s_start = self.start_pct[idx];
        let s_end = self.end_pct[idx];
        let s_span = (s_end - s_start).max(0.0);
        let eff_sec = (self.stage_effective_sec * bg_mult).max(MIN_STAGE_SEC);

        let (sub_frac, rem_current) = if self.stage_has_real_sub {
            let f = self.stage_sub_pct.clamp(0.0, 0.99);
            (f, (eff_sec * (1.0 - f)).max(0.0))
        } else {
            let elapsed = stage_elapsed_sec.max(0.0);
            let ratio = elapsed / eff_sec;
            let f = ((ratio / (ratio + 0.82)) * 1.08).min(0.95);
            let rem = if elapsed <= eff_sec {
                (eff_sec - elapsed).max(0.0)
            } else {
                (eff_sec * 0.12) + ((elapsed - eff_sec) * 0.10)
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

        let raw_eta = (rem_current + rem_future).max(0.0);
        if self.smoothed_eta_sec < 0.0 {
            self.smoothed_eta_sec = raw_eta;
        } else {
            // Suavizado ágil que no frena las cuentas atrás rápidas
            let alpha = 1.0 - (-dt_sec.max(0.004) * 3.5).exp();
            self.smoothed_eta_sec += (raw_eta - self.smoothed_eta_sec) * alpha;
        }

        let rem_out = self.smoothed_eta_sec.max(0.0);
        ChronoFlowSnapshot {
            progress_pct: self.max_progress_pct,
            remaining_sec: rem_out,
            eta_display: Self::format_eta(rem_out, total_elapsed_sec, lang),
            pace_factor: self.pace_ema,
            state: self.state,
        }
    }
}

/// Formateadores puros de las 3 superficies durante ejecución (garantizando ETA ÚNICO sin duplicar).
pub fn format_progress_bar_label(
    pct_int: i32,
    eta_text: &str,
    cancelled: bool,
    cancelled_label: &str,
) -> String {
    if cancelled {
        format!("{cancelled_label} ({pct_int}%)")
    } else if !eta_text.is_empty() {
        format!("{pct_int}% · {eta_text}")
    } else {
        format!("{pct_int}%")
    }
}

/// Pastilla `Paso X/Y`: SOLO índice de paso + nombre de tarea + sub-progreso de herramienta (SIN ETA).
pub fn format_activity_running_label(stage_lbl: &str, tool_name: &str, tool_sub: &str) -> String {
    if tool_name.is_empty() {
        stage_lbl.to_string()
    } else if tool_sub.is_empty() {
        format!("{stage_lbl} [{tool_name}]")
    } else {
        format!("{stage_lbl} [{tool_name} {tool_sub}]")
    }
}

/// Barra de estado inferior derecha durante ejecución: SOLO tiempo transcurrido (SIN ETA).
pub fn format_status_right_running(elapsed: &str) -> String {
    elapsed.to_string()
}

/// Formatea duración compacta para el resumen `ETA estimado vs real` en la cabecera de informes `.log`.
pub fn format_eta_vs_actual_line(lang: Language, initial_eta_sec: f64, actual_sec: f64) -> String {
    let raw_delta = actual_sec - initial_eta_sec;
    let delta = if raw_delta.abs() < 0.05 { 0.0 } else { raw_delta };
    let sign = if delta >= 0.0 { "+" } else { "" };
    match lang {
        Language::Es => format!(
            "ETA inicial: {initial_eta_sec:.1}s | Duración real: {actual_sec:.1}s (desviación: {sign}{delta:.1}s)"
        ),
        Language::En => format!(
            "Initial ETA: {initial_eta_sec:.1}s | Actual duration: {actual_sec:.1}s (delta: {sign}{delta:.1}s)"
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::{Profile, TASK_KEYS};
    use crate::metrics::default_task_durations;

    #[test]
    fn chronoflow_v4_converges_subsecond_fast_tasks_and_mixed_long_tasks() {
        // 1. Tareas sub-segundo: partiendo de un prior inflado (2.0s y 8.0s), en 2 ejecuciones reales
        //    debe converger por debajo de 1.0 s (sin quedarse atascado en 1.6s–6.3s)
        let mut stats: HashMap<String, TaskEtaStats> = HashMap::new();
        let mut ema_opt01 = 2.0;
        let mut ema_t05 = 8.0;
        for _ in 0..2 {
            let mut eng = ChronoFlowEtaEngine::new();
            eng.configure_plan_with_stats(
                &[
                    ("OPT01".to_string(), ema_opt01),
                    ("T05".to_string(), ema_t05),
                ],
                &stats,
                false,
            );
            eng.begin_stage("OPT01");
            let u1 = eng.complete_stage("OPT01", 0.22).unwrap();
            ema_opt01 = u1.new_ema_sec;
            stats.insert("OPT01".to_string(), u1.stats);

            eng.begin_stage("T05");
            let u2 = eng.complete_stage("T05", 0.45).unwrap();
            ema_t05 = u2.new_ema_sec;
            stats.insert("T05".to_string(), u2.stats);
        }
        assert!(
            ema_opt01 < 0.6,
            "OPT01 must converge below 0.6s, got {ema_opt01}s"
        );
        assert!(
            ema_t05 < 1.5,
            "T05 must rapidly drop from 8.0s toward 0.45s, got {ema_t05}s"
        );
        assert_eq!(stats["OPT01"].sample_count, 2);

        // 2. Mixto con tarea larga + sub-progreso real (DISM) y descuento en vivo
        let mut eng = ChronoFlowEtaEngine::new();
        eng.configure_plan_with_stats(
            &[
                ("T01".to_string(), 0.5),
                ("T09".to_string(), 100.0),
                ("RPT".to_string(), 0.4),
            ],
            &HashMap::new(),
            false,
        );
        eng.begin_stage("T01");
        let _ = eng.complete_stage("T01", 0.35).unwrap();
        eng.begin_stage("T09");
        eng.update_stage_sub_progress(0.25, 20.0);
        let s1 = eng.evaluate(20.35, 20.0, 0.5, false, Language::Es);
        eng.update_stage_sub_progress(0.60, 48.0);
        let s2 = eng.evaluate(48.35, 48.0, 0.5, false, Language::Es);
        assert!(s2.progress_pct > s1.progress_pct);
        assert!(s2.remaining_sec < s1.remaining_sec);
        assert!(s2.eta_display.starts_with("ETA "));

        let done = eng.evaluate(80.0, 0.3, 0.1, true, Language::Es);
        assert!((done.progress_pct - 100.0).abs() < f64::EPSILON);
        assert_eq!(done.eta_display, "Completado");
    }

    #[test]
    fn chronoflow_v4_excludes_simulation_background_and_cancelled_runs_from_learning() {
        // Modo simulación: nunca persiste EMA
        let mut sim_eng = ChronoFlowEtaEngine::new();
        sim_eng.configure_plan_with_stats(&[("T01".to_string(), 0.8)], &HashMap::new(), true);
        sim_eng.begin_stage("T01");
        assert!(sim_eng.complete_stage("T01", 0.1).is_none());
        assert!(!sim_eng.should_persist_ema());

        // Modo segundo plano: nunca persiste EMA
        let mut bg_eng = ChronoFlowEtaEngine::new();
        bg_eng.configure_plan_with_stats(&[("T09".to_string(), 120.0)], &HashMap::new(), false);
        bg_eng.begin_stage("T09");
        bg_eng.set_background_mode(true);
        assert!(bg_eng.complete_stage("T09", 210.0).is_none());
        assert!(!bg_eng.should_persist_ema());

        // Cancelación: nunca persiste EMA y devuelve etiqueta localizada
        let mut can_eng = ChronoFlowEtaEngine::new();
        can_eng.configure_plan_with_stats(&[("T01".to_string(), 2.0)], &HashMap::new(), false);
        can_eng.begin_stage("T01");
        let snap_es = can_eng.mark_cancelled(Language::Es);
        assert_eq!(snap_es.eta_display, "Cancelado");
        let snap_en = can_eng.mark_cancelled(Language::En);
        assert_eq!(snap_en.eta_display, "Cancelled");
        assert!(can_eng.complete_stage("T01", 1.0).is_none());
        assert!(!can_eng.should_persist_ema());
    }

    #[test]
    fn eta_text_is_never_duplicated_between_step_pill_status_bar_and_progress_bar() {
        let eta = ChronoFlowEtaEngine::format_eta(12.0, 2.0, Language::Es);
        assert_eq!(eta, "ETA ~12s");

        let progress_lbl = format_progress_bar_label(35, &eta, false, "Cancelado");
        let step_pill_lbl = format_activity_running_label(
            "Paso 3/7 · Temporales y cachés de Windows",
            "DISM",
            "45%",
        );
        let status_right_lbl = format_status_right_running("00:05");

        assert!(progress_lbl.contains("ETA ~12s"));
        assert!(!step_pill_lbl.contains("ETA"));
        assert!(!step_pill_lbl.contains("00:05"));
        assert!(!status_right_lbl.contains("ETA"));
        assert_eq!(status_right_lbl, "00:05");

        // Formato honesto sub-segundo
        assert_eq!(ChronoFlowEtaEngine::format_eta(0.4, 0.2, Language::Es), "ETA <1s");
        assert_eq!(ChronoFlowEtaEngine::format_eta(3.2, 0.2, Language::En), "ETA ~3s");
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

        assert!(basic_s <= 5.0, "Basic ETA should be ultra-fast, got {basic_s}s");
        assert!(
            std_s > basic_s * 3.0 && std_s <= 35.0,
            "Standard ETA should be balanced, got {std_s}s"
        );
        assert!(
            deep_s > std_s * 8.0,
            "Deep ETA should reflect DISM/WinSxS/SFC, got {deep_s}s"
        );
    }

    #[test]
    fn eta_vs_actual_normalizes_negative_zero_delta() {
        let es = format_eta_vs_actual_line(Language::Es, 0.55, 0.52);
        assert!(es.contains("+0.0s"), "Expected +0.0s in ES line, got: {es}");
        assert!(!es.contains("-0.0s"), "Must never emit -0.0s in ES line, got: {es}");

        let en = format_eta_vs_actual_line(Language::En, 0.55, 0.52);
        assert!(en.contains("+0.0s"), "Expected +0.0s in EN line, got: {en}");
        assert!(!en.contains("-0.0s"), "Must never emit -0.0s in EN line, got: {en}");

        // Desviación realmente negativa (> 0.05s) conserva signo negativo
        let neg = format_eta_vs_actual_line(Language::Es, 2.0, 1.4);
        assert!(neg.contains("-0.6s"), "Expected -0.6s, got: {neg}");
    }
}
