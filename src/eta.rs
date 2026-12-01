use std::collections::HashMap;

use crate::i18n::{tr, Language};
use crate::metrics::TaskEtaStats;

/// Piso técnico mínimo sub-segundo (elimina el inflado artificial de 1.0–2.0 s de v1.0.x).
pub const MIN_STAGE_SEC: f64 = 0.05;

/// Umbral de ejecución corta (`<= 30 s`, p. ej. `Básico` y `Estándar`) con cuenta atrás
/// estrictamente monótona (jamás creciente).
pub const SHORT_RUN_MAX_SEC: f64 = 30.0;

/// Motor de Progreso Fluido y Estimación Dinámica:
/// **ChronoFlow v5 (Strict Monotonic Short-Run Countdown + Gated Holt Velocity + Adaptive EMA)**
///
/// Características v1.3.0:
/// 1. **Monotonía estricta en ejecuciones cortas (`<= 30 s`):** el ETA mostrado jamás aumenta;
///    elimina colas de *overrun* crecientes y converge limpiamente a `ETA <1s` / `"Finalizando..."`.
/// 2. **Extrapolación acotada:** bloquea ajustes por sub-progreso si `< 1.5 s` transcurridos o
///    `< 10 %` de progreso para evitar picos por latencia inicial de I/O.
/// 3. **Ejecuciones largas estables (`> 30 s`):** solo permite revisiones al alza ante desviaciones
///    sostenidas (`> 5 s` y `> 20 %`) con amortiguación fuerte y *cooldown* de `10 s`.
/// 4. **Aprendizaje sub-segundo (`>= 0.05 s`)** excluyendo simulación, cancelación y segundo plano.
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
    short_run_mode: bool,
    monotonic_ceiling_sec: f64,
    last_shown_whole_sec: Option<u64>,
    last_upward_adjust_sec: f64,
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
            short_run_mode: true,
            monotonic_ceiling_sec: MIN_STAGE_SEC,
            last_shown_whole_sec: None,
            last_upward_adjust_sec: 0.0,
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
            let safe_sec = if sec.is_finite() { *sec } else { MIN_STAGE_SEC };
            let clamped = safe_sec.clamp(MIN_STAGE_SEC, 7200.0);
            let upper = key.to_ascii_uppercase();
            let prev = prev_stats.get(key).or_else(|| prev_stats.get(&upper));
            let safe_rel = prev
                .map(|p| if p.rel_error_ewma.is_finite() { p.rel_error_ewma.clamp(0.0, 5.0) } else { 0.0 })
                .unwrap_or(0.0);
            self.keys.push(key.clone());
            self.expected_sec.push(clamped);
            self.sample_counts
                .push(prev.map(|p| p.sample_count).unwrap_or(0));
            self.rel_err_ewma.push(safe_rel);
            self.index_by_key.insert(upper, idx);
            total += clamped;
        }
        self.total_planned_sec = total.max(MIN_STAGE_SEC);
        self.short_run_mode = self.total_planned_sec <= SHORT_RUN_MAX_SEC;
        self.monotonic_ceiling_sec = self.total_planned_sec;
        self.last_shown_whole_sec = None;
        self.last_upward_adjust_sec = 0.0;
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
            let pace_eff = if self.short_run_mode {
                self.pace_ema.min(1.0)
            } else {
                self.pace_ema
            };
            self.stage_effective_sec = (self.expected_sec[idx] * pace_eff).max(MIN_STAGE_SEC);
            if self.start_pct[idx] > self.max_progress_pct {
                self.max_progress_pct = self.start_pct[idx];
            }
            self.state = ChronoFlowState::Running;
        }
    }

    /// Actualiza el progreso real interno observado (`DISM`/`SFC` `%`, volúmenes `TRIM`, lotes `rayon`).
    /// Bloquea extrapolaciones prematuras si `< 1.5 s` transcurridos o `< 10 %` de avance.
    pub fn update_stage_sub_progress(&mut self, real_fraction_01: f64, stage_elapsed_sec: f64) {
        if self.had_cancellation || !real_fraction_01.is_finite() || !stage_elapsed_sec.is_finite() {
            return;
        }
        let stage_elapsed_sec = stage_elapsed_sec.max(0.0);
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
            if f >= 0.10 && stage_elapsed_sec >= 1.5 {
                let pace_eff = if self.short_run_mode {
                    self.pace_ema.min(1.0)
                } else {
                    self.pace_ema
                };
                let prior = (self.expected_sec[idx] * pace_eff).max(MIN_STAGE_SEC);
                let cumulative_obs = stage_elapsed_sec / f;
                let holt_obs = if self.holt_velocity_ema > 0.0001 {
                    stage_elapsed_sec + ((1.0 - f) / self.holt_velocity_ema)
                } else {
                    cumulative_obs
                };
                let max_obs = if self.short_run_mode {
                    prior
                } else {
                    prior * 3.0
                };
                let blended_obs = ((0.55 * cumulative_obs) + (0.45 * holt_obs))
                    .clamp((prior * 0.15).max(MIN_STAGE_SEC), max_obs);
                let conf = (f * 1.25).min(0.85);
                let mut target_eff = ((1.0 - conf) * prior) + (conf * blended_obs);
                if self.short_run_mode {
                    target_eff = target_eff.min(self.expected_sec[idx]);
                }
                self.stage_effective_sec =
                    ((0.72 * self.stage_effective_sec) + (0.28 * target_eff)).max(MIN_STAGE_SEC);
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
        if self.had_cancellation || !actual_stage_sec.is_finite() {
            return None;
        }
        let safe_actual = actual_stage_sec.clamp(MIN_STAGE_SEC, 7200.0);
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
        let rem_seconds = if rem_seconds.is_finite() { rem_seconds.max(0.0) } else { 0.0 };
        let total_elapsed_sec = if total_elapsed_sec.is_finite() { total_elapsed_sec.max(0.0) } else { 0.0 };
        if total_elapsed_sec < 0.8 && rem_seconds > SHORT_RUN_MAX_SEC {
            return tr(lang).status_eta_calc.to_string();
        }
        if rem_seconds <= 0.15 {
            return tr(lang).eta_finishing.to_string();
        }
        if rem_seconds < 1.0 {
            return "ETA <1s".to_string();
        }
        let secs = rem_seconds.round().max(1.0) as u64;
        Self::format_eta_whole_secs(secs)
    }

    fn format_eta_whole_secs(secs: u64) -> String {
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
        let total_elapsed_sec = if total_elapsed_sec.is_finite() { total_elapsed_sec.max(0.0) } else { 0.0 };
        let stage_elapsed_sec = if stage_elapsed_sec.is_finite() { stage_elapsed_sec.max(0.0) } else { 0.0 };
        let dt_sec = if dt_sec.is_finite() { dt_sec.clamp(0.004, 10.0) } else { 0.05 };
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
            self.monotonic_ceiling_sec = 0.0;
            self.last_shown_whole_sec = Some(0);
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
            let rem = (self.total_planned_sec - total_elapsed_sec)
                .min(self.monotonic_ceiling_sec)
                .max(0.0);
            self.monotonic_ceiling_sec = rem;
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
        let elapsed = stage_elapsed_sec.max(0.0);

        let (sub_frac, rem_current) = if self.stage_has_real_sub {
            let f = self.stage_sub_pct.clamp(0.0, 0.99);
            (f, (eff_sec * (1.0 - f)).max(0.0))
        } else {
            let ratio = elapsed / eff_sec;
            let f = ((ratio / (ratio + 0.82)) * 1.08).min(0.95);
            // Sin colas de overrun crecientes: al agotar el tiempo estimado se queda en 0.0
            let rem = (eff_sec - elapsed).max(0.0);
            (f, rem)
        };

        let raw_progress = (s_start + (s_span * sub_frac)).min(99.5);
        if raw_progress > self.max_progress_pct {
            self.max_progress_pct = raw_progress;
        }

        let future_pace = if self.short_run_mode {
            self.pace_ema.min(1.0)
        } else {
            self.pace_ema
        };
        let rem_future: f64 = self.expected_sec[(idx + 1)..]
            .iter()
            .map(|&sec| sec * future_pace * bg_mult)
            .sum();

        let raw_eta = (rem_current + rem_future).max(0.0);
        let alpha = 1.0 - (-dt_sec.max(0.004) * 3.5).exp();

        if self.smoothed_eta_sec < 0.0 {
            self.smoothed_eta_sec = raw_eta.min(self.monotonic_ceiling_sec);
            self.monotonic_ceiling_sec = self.smoothed_eta_sec;
        } else if self.short_run_mode {
            // Cuenta atrás estrictamente no creciente en ejecuciones cortas (<= 30 s)
            let candidate = self.smoothed_eta_sec + (raw_eta - self.smoothed_eta_sec) * alpha;
            let clamped = candidate.min(self.monotonic_ceiling_sec).max(0.0);
            self.smoothed_eta_sec = clamped;
            self.monotonic_ceiling_sec = clamped;
        } else if raw_eta <= self.monotonic_ceiling_sec {
            let candidate = self.smoothed_eta_sec + (raw_eta - self.smoothed_eta_sec) * alpha;
            let clamped = candidate.min(self.monotonic_ceiling_sec).max(0.0);
            self.smoothed_eta_sec = clamped;
            self.monotonic_ceiling_sec = clamped;
        } else {
            // Ejecuciones largas (> 30 s): solo revisiones al alza sostenidas con cooldown 10 s y amortiguación fuerte
            let sustained_overrun = (raw_eta - self.monotonic_ceiling_sec) > 5.0
                && elapsed > (eff_sec * 1.20)
                && (total_elapsed_sec - self.last_upward_adjust_sec) >= 10.0;
            if sustained_overrun {
                let raised =
                    self.monotonic_ceiling_sec + 0.08 * (raw_eta - self.monotonic_ceiling_sec);
                self.smoothed_eta_sec = raised;
                self.monotonic_ceiling_sec = raised;
                self.last_upward_adjust_sec = total_elapsed_sec;
            } else {
                self.smoothed_eta_sec = self.monotonic_ceiling_sec;
            }
        }

        let rem_out = self.smoothed_eta_sec.max(0.0);
        let eta_display = if total_elapsed_sec < 0.8 && rem_out > SHORT_RUN_MAX_SEC {
            s.status_eta_calc.to_string()
        } else if rem_out <= 0.15 {
            self.last_shown_whole_sec = Some(0);
            s.eta_finishing.to_string()
        } else if rem_out < 1.0 {
            self.last_shown_whole_sec = Some(0);
            "ETA <1s".to_string()
        } else {
            let mut whole = rem_out.round().max(1.0) as u64;
            if self.short_run_mode {
                if let Some(prev) = self.last_shown_whole_sec {
                    whole = whole.min(prev);
                }
            }
            self.last_shown_whole_sec = Some(whole);
            if whole == 0 {
                s.eta_finishing.to_string()
            } else {
                Self::format_eta_whole_secs(whole)
            }
        };

        ChronoFlowSnapshot {
            progress_pct: self.max_progress_pct,
            remaining_sec: rem_out,
            eta_display,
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
    let initial_eta_sec = if initial_eta_sec.is_finite() { initial_eta_sec.max(0.0) } else { 0.0 };
    let actual_sec = if actual_sec.is_finite() { actual_sec.max(0.0) } else { 0.0 };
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
    fn chronoflow_v5_converges_subsecond_fast_tasks_and_mixed_long_tasks() {
        // 1. Tareas sub-segundo: partiendo de un prior inflado (2.0s y 8.0s), en 2 ejecuciones reales
        //    debe converger por debajo de 1.0 s (sin quedarse atascado en 1.6s–6.3s)
        let mut stats: HashMap<String, TaskEtaStats> = HashMap::new();
        let mut ema_t01 = 2.0;
        let mut ema_t02 = 8.0;
        for _ in 0..2 {
            let mut eng = ChronoFlowEtaEngine::new();
            eng.configure_plan_with_stats(
                &[("T01".to_string(), ema_t01), ("T02".to_string(), ema_t02)],
                &stats,
                false,
            );
            eng.begin_stage("T01");
            let u1 = eng.complete_stage("T01", 0.22).unwrap();
            ema_t01 = u1.new_ema_sec;
            stats.insert("T01".to_string(), u1.stats);

            eng.begin_stage("T02");
            let u2 = eng.complete_stage("T02", 0.45).unwrap();
            ema_t02 = u2.new_ema_sec;
            stats.insert("T02".to_string(), u2.stats);
        }
        assert!(ema_t01 < 0.6, "T01 must converge below 0.6s, got {ema_t01}s");
        assert!(
            ema_t02 < 1.5,
            "T02 must rapidly drop from 8.0s toward 0.45s, got {ema_t02}s"
        );
        assert_eq!(stats["T01"].sample_count, 2);

        // 2. Mixto con tarea larga + sub-progreso real (DISM /ScanHealth) y descuento en vivo
        let mut eng = ChronoFlowEtaEngine::new();
        eng.configure_plan_with_stats(
            &[
                ("T01".to_string(), 0.5),
                ("T08".to_string(), 45.0),
                ("RPT".to_string(), 0.2),
            ],
            &HashMap::new(),
            false,
        );
        eng.begin_stage("T01");
        let _ = eng.complete_stage("T01", 0.35).unwrap();
        eng.begin_stage("T08");
        eng.update_stage_sub_progress(0.25, 10.0);
        let s1 = eng.evaluate(10.35, 10.0, 0.5, false, Language::Es);
        eng.update_stage_sub_progress(0.60, 24.0);
        let s2 = eng.evaluate(24.35, 24.0, 0.5, false, Language::Es);
        assert!(s2.progress_pct > s1.progress_pct);
        assert!(s2.remaining_sec < s1.remaining_sec);
        assert!(s2.eta_display.starts_with("ETA "));

        let done = eng.evaluate(40.0, 0.2, 0.1, true, Language::Es);
        assert!((done.progress_pct - 100.0).abs() < f64::EPSILON);
        assert_eq!(done.eta_display, "Completado");
    }

    #[test]
    fn chronoflow_v5_strict_monotonic_countdown_on_short_runs_even_under_200pct_overrun() {
        // Simula ejecuciones Básico (~2.15 s) y Estándar (~11.65 s) donde cada etapa tarda
        // entre un 50 % y un 200 % más que su estimación previa: los segundos mostrados JAMÁS suben.
        let weights = default_task_durations();
        for profile in [Profile::Basico, Profile::Estandar] {
            let tasks = profile.default_tasks();
            let mut plan = Vec::new();
            for (i, &en) in tasks.iter().enumerate() {
                if en {
                    let k = TASK_KEYS[i];
                    plan.push((k.to_string(), weights[k]));
                }
            }
            plan.push(("RPT".to_string(), weights["RPT"]));

            let mut eng = ChronoFlowEtaEngine::new();
            eng.configure_plan_with_stats(&plan, &HashMap::new(), false);
            assert!(eng.initial_planned_sec() <= SHORT_RUN_MAX_SEC);

            let mut prev_rem = eng.initial_planned_sec() + 0.001;
            let mut prev_shown_sec: Option<u64> = None;
            let mut total_t = 0.0;

            for (key, planned_s) in &plan {
                eng.begin_stage(key);
                // Simular un overrun severo del 180 % (2.8x de lo previsto) con ticks cada 0.25 s
                let actual_s = (planned_s * 2.5).max(0.5);
                let mut st = 0.0;
                while st < actual_s {
                    st += 0.25;
                    total_t += 0.25;
                    // Inyectar además sub-progreso temprano (0.04 a 0.5 s) que antes causaba picos
                    if st < 1.0 {
                        eng.update_stage_sub_progress(0.04, st);
                    }
                    let snap = eng.evaluate(total_t, st, 0.25, false, Language::Es);
                    assert!(
                        snap.remaining_sec <= prev_rem + 1e-6,
                        "Short-run remaining_sec increased on {profile:?} ({key}): {prev_rem:.3} -> {:.3}",
                        snap.remaining_sec
                    );
                    prev_rem = snap.remaining_sec;

                    if let Some(secs) = snap
                        .eta_display
                        .strip_prefix("ETA ~")
                        .and_then(|rest| rest.strip_suffix('s'))
                        .and_then(|n| n.parse::<u64>().ok())
                    {
                        if let Some(prev_s) = prev_shown_sec {
                            assert!(
                                secs <= prev_s,
                                "Displayed ETA seconds increased on {profile:?} ({key}): {prev_s}s -> {secs}s"
                            );
                        }
                        prev_shown_sec = Some(secs);
                    } else if snap.eta_display == "ETA <1s" || snap.eta_display == "Finalizando..."
                    {
                        prev_shown_sec = Some(0);
                    }
                }
                let _ = eng.complete_stage(key, actual_s);
            }

            let done = eng.evaluate(total_t + 0.1, 0.1, 0.1, true, Language::Es);
            assert_eq!(done.state, ChronoFlowState::Completed);
            assert!((done.progress_pct - 100.0).abs() < f64::EPSILON);
            assert_eq!(done.remaining_sec, 0.0);
        }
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
            std_s > basic_s * 3.0 && std_s <= SHORT_RUN_MAX_SEC,
            "Standard ETA should be balanced & within short-run mode, got {std_s}s"
        );
        assert!(
            deep_s > std_s * 3.0,
            "Deep ETA should reflect read-only DISM/SFC/WMI/Integrity, got {deep_s}s"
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

    #[test]
    fn eta_sanitizes_nan_infinity_and_zero_inputs() {
        let mut eta = ChronoFlowEtaEngine::new();
        let stages = vec![
            ("T01".to_string(), f64::NAN),
            ("T02".to_string(), f64::INFINITY),
            ("RPT".to_string(), 0.0),
        ];
        eta.configure_plan_with_stats(&stages, &HashMap::new(), false);
        assert!(eta.initial_planned_sec().is_finite() && eta.initial_planned_sec() > 0.0);

        eta.begin_stage("T01");
        eta.update_stage_sub_progress(f64::NAN, f64::INFINITY);
        let snap = eta.evaluate(f64::NAN, f64::INFINITY, f64::NAN, false, Language::Es);
        assert!(snap.progress_pct.is_finite());
        assert!(snap.remaining_sec.is_finite());
        assert!(!snap.eta_display.contains("NaN") && !snap.eta_display.contains("inf"));

        assert!(eta.complete_stage("T01", f64::NAN).is_none());
        let ok_upd = eta.complete_stage("T01", 0.0).expect("0.0 clamps to MIN_STAGE_SEC");
        assert!(ok_upd.new_ema_sec.is_finite() && ok_upd.new_ema_sec >= MIN_STAGE_SEC);

        let line = format_eta_vs_actual_line(Language::Es, f64::NAN, f64::INFINITY);
        assert!(!line.contains("NaN") && !line.contains("inf"));
    }
}
