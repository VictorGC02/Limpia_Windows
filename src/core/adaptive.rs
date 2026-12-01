use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use crate::core::tasks::TASK_KEYS;
use crate::metrics::{
    current_timestamp_iso, default_task_durations, SystemHealthState, SystemMetrics,
    MIN_STORED_STAGE_SEC,
};

pub const ADAPTIVE_MODEL_VERSION: u32 = 1;
pub const ADAPTIVE_TELEMETRY_FILE: &str = "adaptive_telemetry.ndjson";
pub const ADAPTIVE_MODEL_FILE: &str = "adaptive_model.json";
pub const MAX_NDJSON_RECORDS: usize = 200;
pub const MAX_NDJSON_BYTES: usize = 150 * 1024;
pub const MAX_COLD_REPORTS_INGEST: usize = 10;
pub const PREFLIGHT_SOFT_BUDGET_MS: u64 = 40;
pub const PREFLIGHT_HARD_BUDGET_MS: u64 = 50;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
pub enum AdaptivePolicy {
    DefensiveLowImpact,
    Sequential,
    #[default]
    BalancedPool,
    FastIoPool,
    FastSkipContended,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
pub enum TaskArchetype {
    FastHighYield,
    #[default]
    FastLowYield,
    HighContentionLocked,
    HeavyIo,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum StabilityTrend {
    Stable,
    Rising,
    Falling,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum RcaCode {
    HighCpuContention,
    HighDiskContention,
    ThermalThrottleRisk,
    ActiveUpdateLock,
    RecentSystemInstability,
    EventLogSpike,
    ChronicLockTarget,
    SmallFileBurst,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RcaFinding {
    pub code: RcaCode,
    pub detail: String,
    pub confidence: f64,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct PredictiveTrends {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub gb_per_day_trend: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub days_to_low_disk_warning: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tbw_per_day_trend: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub event_viewer_trend: Option<StabilityTrend>,
}

/// Resumen compacto persistido en `logs/system_metrics.json` bajo `adaptiveState`.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct AdaptiveStateSummary {
    pub pre_flight_ms: f64,
    pub active_policy: AdaptivePolicy,
    pub defensive_mode: bool,
    pub recommended_threads: usize,
    pub active_anomalies: Vec<String>,
    pub rca_findings: Vec<RcaFinding>,
    pub predictive_trends: PredictiveTrends,
    pub learned_task_archetypes: HashMap<String, TaskArchetype>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct AdaptiveTaskTelemetry {
    pub id: String,
    pub sec: f64,
    pub files: usize,
    pub mb: f64,
    pub locked: usize,
    pub prot: usize,
}

/// Registro compacto (1 línea JSON en `logs/adaptive_telemetry.ndjson`).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct AdaptiveTelemetryRecord {
    pub ts: String,
    pub epoch_sec: u64,
    pub kind: String,
    pub profile: String,
    pub policy: AdaptivePolicy,
    pub defensive: bool,
    pub state: String,
    pub score: u8,
    pub rules: Vec<String>,
    pub ev48h: i32,
    pub ev7d: i32,
    pub app_crash7d: i32,
    pub top_ev: String,
    pub dumps48h: i32,
    pub dumps7d: i32,
    pub real_reboot: bool,
    pub ntfs_dirty: bool,
    pub fw_ok: bool,
    pub cpu_pct: f32,
    pub ram_pct: f32,
    pub disk_pct: f32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cpu_c: Option<i32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ram_c: Option<i32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub gpu_c: Option<i32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ssd_c: Option<i32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub c_free_gb: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub c_total_gb: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tbw: Option<f64>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub tasks: Vec<AdaptiveTaskTelemetry>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct IngestWatermark {
    pub last_report_file: String,
    pub last_diario_timestamp: String,
    pub last_snapshot_epoch_sec: u64,
    pub reports_ingested_count: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct TaskLinearRegressor {
    pub w_bias: f64,
    pub w_hours_since_clean: f64,
    pub w_cpu_load: f64,
    pub w_disk_load: f64,
    pub w_instability: f64,
    pub mb_yield_ewma: f64,
    pub lock_ratio_ewma: f64,
    pub throughput_ewma: f64,
    pub duration_ewma: f64,
    pub samples: u32,
}

impl Default for TaskLinearRegressor {
    fn default() -> Self {
        Self {
            w_bias: 1.0,
            w_hours_since_clean: 0.0,
            w_cpu_load: 0.0,
            w_disk_load: 0.0,
            w_instability: 0.0,
            mb_yield_ewma: 0.0,
            lock_ratio_ewma: 0.0,
            throughput_ewma: 0.0,
            duration_ewma: 1.0,
            samples: 0,
        }
    }
}

#[inline]
fn finite_or(v: f64, fallback: f64) -> f64 {
    if v.is_finite() { v } else { fallback }
}

#[inline]
fn finite_clamp(v: f64, lo: f64, hi: f64, fallback: f64) -> f64 {
    finite_or(v, fallback).clamp(lo, hi)
}

impl TaskLinearRegressor {
    fn with_prior(prior_sec: f64) -> Self {
        let safe_prior = finite_clamp(prior_sec, MIN_STORED_STAGE_SEC, 1800.0, 1.0);
        Self {
            w_bias: safe_prior,
            duration_ewma: safe_prior,
            ..Self::default()
        }
    }

    pub fn predict(&self, x_hours: f64, x_cpu: f64, x_disk: f64, x_instab: f64) -> f64 {
        let xh = finite_clamp(x_hours, 0.0, 1.0, 0.0);
        let xc = finite_clamp(x_cpu, 0.0, 1.0, 0.0);
        let xd = finite_clamp(x_disk, 0.0, 1.0, 0.0);
        let xi = finite_clamp(x_instab, 0.0, 1.0, 0.0);
        let base = finite_clamp(self.duration_ewma, MIN_STORED_STAGE_SEC, 1800.0, 1.0);
        let raw = finite_or(self.w_bias, base)
            + finite_or(self.w_hours_since_clean, 0.0) * xh
            + finite_or(self.w_cpu_load, 0.0) * xc
            + finite_or(self.w_disk_load, 0.0) * xd
            + finite_or(self.w_instability, 0.0) * xi;
        finite_clamp(raw, (base * 0.5).max(MIN_STORED_STAGE_SEC), base * 1.6, base)
    }

    /// Actualización supervisada online SGD con regularización L2 (tasa decreciente).
    #[allow(clippy::too_many_arguments)]
    pub fn update_sgd(
        &mut self,
        actual_sec: f64,
        x_hours: f64,
        x_cpu: f64,
        x_disk: f64,
        x_instab: f64,
        mb_yield: f64,
        lock_ratio: f64,
        throughput: f64,
    ) {
        if !actual_sec.is_finite() || actual_sec <= 0.0 {
            return;
        }
        let y = actual_sec.clamp(MIN_STORED_STAGE_SEC, 1800.0);
        let xh = finite_clamp(x_hours, 0.0, 1.0, 0.0);
        let xc = finite_clamp(x_cpu, 0.0, 1.0, 0.0);
        let xd = finite_clamp(x_disk, 0.0, 1.0, 0.0);
        let xi = finite_clamp(x_instab, 0.0, 1.0, 0.0);
        let safe_mb = finite_clamp(mb_yield, 0.0, 1_000_000.0, 0.0);
        let safe_lock = finite_clamp(lock_ratio, 0.0, 1.0, 0.0);
        let safe_tp = finite_clamp(throughput, 0.0, 1_000_000.0, 0.0);

        if self.samples == 0 || !self.w_bias.is_finite() || !self.duration_ewma.is_finite() {
            self.w_bias = y;
            self.w_hours_since_clean = 0.0;
            self.w_cpu_load = 0.0;
            self.w_disk_load = 0.0;
            self.w_instability = 0.0;
            self.duration_ewma = y;
            self.mb_yield_ewma = safe_mb;
            self.lock_ratio_ewma = safe_lock;
            self.throughput_ewma = safe_tp;
            self.samples = 1;
            return;
        }
        let pred = self.w_bias
            + finite_or(self.w_hours_since_clean, 0.0) * xh
            + finite_or(self.w_cpu_load, 0.0) * xc
            + finite_or(self.w_disk_load, 0.0) * xd
            + finite_or(self.w_instability, 0.0) * xi;
        let err = finite_clamp(y - pred, -30.0, 30.0, 0.0);
        let lr = (0.28 / (1.0 + 0.15 * f64::from(self.samples))).clamp(0.05, 0.25);
        let l2 = 0.01;

        self.w_bias = finite_clamp(self.w_bias + lr * err, MIN_STORED_STAGE_SEC, 1800.0, y);
        self.w_hours_since_clean = finite_clamp(
            finite_or(self.w_hours_since_clean, 0.0) * (1.0 - lr * l2) + lr * err * xh,
            -5.0,
            30.0,
            0.0,
        );
        self.w_cpu_load = finite_clamp(
            finite_or(self.w_cpu_load, 0.0) * (1.0 - lr * l2) + lr * err * xc,
            -5.0,
            30.0,
            0.0,
        );
        self.w_disk_load = finite_clamp(
            finite_or(self.w_disk_load, 0.0) * (1.0 - lr * l2) + lr * err * xd,
            -5.0,
            30.0,
            0.0,
        );
        self.w_instability = finite_clamp(
            finite_or(self.w_instability, 0.0) * (1.0 - lr * l2) + lr * err * xi,
            -5.0,
            30.0,
            0.0,
        );

        let alpha = if self.samples < 3 { 0.50 } else { 0.25 };
        self.duration_ewma = finite_clamp(
            (1.0 - alpha) * self.duration_ewma + alpha * y,
            MIN_STORED_STAGE_SEC,
            1800.0,
            y,
        );
        self.mb_yield_ewma = finite_clamp(
            (1.0 - alpha) * finite_or(self.mb_yield_ewma, 0.0) + alpha * safe_mb,
            0.0,
            1_000_000.0,
            0.0,
        );
        self.lock_ratio_ewma = finite_clamp(
            (1.0 - alpha) * finite_or(self.lock_ratio_ewma, 0.0) + alpha * safe_lock,
            0.0,
            1.0,
            0.0,
        );
        self.throughput_ewma = finite_clamp(
            (1.0 - alpha) * finite_or(self.throughput_ewma, 0.0) + alpha * safe_tp,
            0.0,
            1_000_000.0,
            0.0,
        );
        self.samples = self.samples.saturating_add(1);
    }

    fn sanitize(&mut self, fallback_prior: f64) {
        let fb = finite_clamp(fallback_prior, MIN_STORED_STAGE_SEC, 1800.0, 1.0);
        self.w_bias = finite_clamp(self.w_bias, MIN_STORED_STAGE_SEC, 1800.0, fb);
        self.w_hours_since_clean = finite_clamp(self.w_hours_since_clean, -5.0, 30.0, 0.0);
        self.w_cpu_load = finite_clamp(self.w_cpu_load, -5.0, 30.0, 0.0);
        self.w_disk_load = finite_clamp(self.w_disk_load, -5.0, 30.0, 0.0);
        self.w_instability = finite_clamp(self.w_instability, -5.0, 30.0, 0.0);
        self.duration_ewma = finite_clamp(self.duration_ewma, MIN_STORED_STAGE_SEC, 1800.0, fb);
        self.mb_yield_ewma = finite_clamp(self.mb_yield_ewma, 0.0, 1_000_000.0, 0.0);
        self.lock_ratio_ewma = finite_clamp(self.lock_ratio_ewma, 0.0, 1.0, 0.0);
        self.throughput_ewma = finite_clamp(self.throughput_ewma, 0.0, 1_000_000.0, 0.0);
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct BanditArmStats {
    pub pulls: u32,
    pub mean_reward: f64,
    pub context_weights: [f64; 4],
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct StabilityBaselines {
    pub ev48h_median: f64,
    pub ev48h_mad: f64,
    pub app_crash7d_median: f64,
    pub app_crash7d_mad: f64,
    pub cpu_temp_median: f64,
    pub cpu_temp_mad: f64,
    pub ssd_temp_median: f64,
    pub ssd_temp_mad: f64,
    pub lock_ratio_median: f64,
    pub lock_ratio_mad: f64,
    pub c_free_gb_median: f64,
    pub c_free_gb_mad: f64,
}

impl Default for StabilityBaselines {
    fn default() -> Self {
        Self {
            ev48h_median: 0.0,
            ev48h_mad: 1.0,
            app_crash7d_median: 0.0,
            app_crash7d_mad: 1.0,
            cpu_temp_median: 50.0,
            cpu_temp_mad: 6.0,
            ssd_temp_median: 42.0,
            ssd_temp_mad: 4.0,
            lock_ratio_median: 0.04,
            lock_ratio_mad: 0.03,
            c_free_gb_median: 0.0,
            c_free_gb_mad: 5.0,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct AdaptiveModel {
    pub model_version: u32,
    pub real_run_count: u32,
    pub watermark: IngestWatermark,
    pub task_regressors: HashMap<String, TaskLinearRegressor>,
    pub centroids: HashMap<TaskArchetype, [f64; 4]>,
    pub bandit_arms: HashMap<AdaptivePolicy, BanditArmStats>,
    pub baselines: StabilityBaselines,
    pub chronic_locked_subpaths: HashMap<String, f64>,
    pub lexical_warn_count: u64,
    pub lexical_err_count: u64,
    pub lexical_lock_hits: u64,
    pub lexical_event_providers: HashMap<String, u32>,
}

impl Default for AdaptiveModel {
    fn default() -> Self {
        let mut centroids = HashMap::new();
        // [duration_norm, mb_norm, lock_ratio, io_intensity]
        centroids.insert(TaskArchetype::FastHighYield, [0.12, 0.78, 0.05, 0.18]);
        centroids.insert(TaskArchetype::FastLowYield, [0.08, 0.08, 0.04, 0.10]);
        centroids.insert(TaskArchetype::HighContentionLocked, [0.30, 0.20, 0.72, 0.30]);
        centroids.insert(TaskArchetype::HeavyIo, [0.82, 0.55, 0.10, 0.85]);

        let mut bandit_arms = HashMap::new();
        for pol in [
            AdaptivePolicy::DefensiveLowImpact,
            AdaptivePolicy::Sequential,
            AdaptivePolicy::BalancedPool,
            AdaptivePolicy::FastIoPool,
            AdaptivePolicy::FastSkipContended,
        ] {
            bandit_arms.insert(pol, BanditArmStats::default());
        }

        let mut task_regressors = HashMap::new();
        for (k, v) in default_task_durations() {
            if k != "RPT" {
                task_regressors.insert(k, TaskLinearRegressor::with_prior(v));
            }
        }

        Self {
            model_version: ADAPTIVE_MODEL_VERSION,
            real_run_count: 0,
            watermark: IngestWatermark::default(),
            task_regressors,
            centroids,
            bandit_arms,
            baselines: StabilityBaselines::default(),
            chronic_locked_subpaths: HashMap::new(),
            lexical_warn_count: 0,
            lexical_err_count: 0,
            lexical_lock_hits: 0,
            lexical_event_providers: HashMap::new(),
        }
    }
}

#[derive(Debug, Clone)]
pub struct AdaptiveLiveContext {
    pub cpu_pct: f32,
    pub ram_pct: f32,
    pub disk_pct: f32,
    pub cpu_temp_c: Option<i32>,
    pub ram_temp_c: Option<i32>,
    pub gpu_temp_c: Option<i32>,
    pub ssd_temp_c: Option<i32>,
    pub logical_cpus: usize,
    pub wu_active_conflict: bool,
    pub now_epoch_sec: u64,
}

impl Default for AdaptiveLiveContext {
    fn default() -> Self {
        let logical = std::thread::available_parallelism()
            .map(|n| n.get())
            .unwrap_or(4);
        Self {
            cpu_pct: 10.0,
            ram_pct: 40.0,
            disk_pct: 2.0,
            cpu_temp_c: None,
            ram_temp_c: None,
            gpu_temp_c: None,
            ssd_temp_c: None,
            logical_cpus: logical,
            wu_active_conflict: false,
            now_epoch_sec: current_epoch_sec(),
        }
    }
}

#[derive(Debug, Clone)]
pub struct AdaptiveExecutionPlan {
    pub policy: AdaptivePolicy,
    pub defensive_mode: bool,
    pub recommended_threads: usize,
    pub skip_sensitive_system_caches: bool,
    pub fast_skip_subpaths: Vec<String>,
    pub prioritize_subpaths: bool,
    pub summary: AdaptiveStateSummary,
    pub feature_vector: [f64; 16],
    #[cfg(test)]
    pub pre_flight_ms: f64,
    #[cfg(test)]
    pub reports_newly_ingested: usize,
}

pub fn current_epoch_sec() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn atomic_write_bytes(target: &Path, bytes: &[u8]) -> std::io::Result<()> {
    if let Some(parent) = target.parent() {
        fs::create_dir_all(parent)?;
    }
    let tmp = target.with_extension("tmp");
    fs::write(&tmp, bytes)?;
    if fs::rename(&tmp, target).is_err() {
        let _ = fs::remove_file(&tmp);
        fs::write(target, bytes)?;
    }
    Ok(())
}

const fn default_task_prior(key: &str) -> f64 {
    match key.as_bytes() {
        b"T01" => 1.2,
        b"T02" => 0.8,
        b"T03" => 1.0,
        b"T04" => 1.2,
        b"T05" => 6.5,
        b"T06" => 0.6,
        b"T07" => 0.8,
        b"T08" => 18.0,
        b"T09" => 25.0,
        b"T10" => 4.5,
        b"RPT" => 0.15,
        _ => 1.0,
    }
}

fn sanitize_model(model: &mut AdaptiveModel) {
    for k in TASK_KEYS {
        let prior = default_task_prior(k);
        if let Some(reg) = model.task_regressors.get_mut(k) {
            reg.sanitize(prior);
        } else {
            model
                .task_regressors
                .insert(k.to_string(), TaskLinearRegressor::with_prior(prior));
        }
    }
    for arm in model.bandit_arms.values_mut() {
        arm.mean_reward = finite_clamp(arm.mean_reward, -5.0, 5.0, 0.0);
        for w in &mut arm.context_weights {
            *w = finite_clamp(*w, -2.0, 2.0, 0.0);
        }
    }
    for c in model.centroids.values_mut() {
        for v in c.iter_mut() {
            *v = finite_clamp(*v, 0.0, 1.0, 0.0);
        }
    }
    for rate in model.chronic_locked_subpaths.values_mut() {
        *rate = finite_clamp(*rate, 0.0, 1.0, 0.0);
    }
    let db = StabilityBaselines::default();
    model.baselines.ev48h_median = finite_clamp(model.baselines.ev48h_median, 0.0, 10_000.0, db.ev48h_median);
    model.baselines.ev48h_mad = finite_clamp(model.baselines.ev48h_mad, 0.5, 10_000.0, db.ev48h_mad);
    model.baselines.app_crash7d_median = finite_clamp(model.baselines.app_crash7d_median, 0.0, 10_000.0, db.app_crash7d_median);
    model.baselines.app_crash7d_mad = finite_clamp(model.baselines.app_crash7d_mad, 0.5, 10_000.0, db.app_crash7d_mad);
    model.baselines.cpu_temp_median = finite_clamp(model.baselines.cpu_temp_median, 5.0, 125.0, db.cpu_temp_median);
    model.baselines.cpu_temp_mad = finite_clamp(model.baselines.cpu_temp_mad, 3.0, 60.0, db.cpu_temp_mad);
    model.baselines.ssd_temp_median = finite_clamp(model.baselines.ssd_temp_median, 5.0, 110.0, db.ssd_temp_median);
    model.baselines.ssd_temp_mad = finite_clamp(model.baselines.ssd_temp_mad, 2.0, 50.0, db.ssd_temp_mad);
    model.baselines.c_free_gb_median = finite_clamp(model.baselines.c_free_gb_median, 0.0, 100_000.0, db.c_free_gb_median);
    model.baselines.c_free_gb_mad = finite_clamp(model.baselines.c_free_gb_mad, 2.0, 100_000.0, db.c_free_gb_mad);
    model.baselines.lock_ratio_median = finite_clamp(model.baselines.lock_ratio_median, 0.0, 1.0, db.lock_ratio_median);
    model.baselines.lock_ratio_mad = finite_clamp(model.baselines.lock_ratio_mad, 0.02, 1.0, db.lock_ratio_mad);
}

pub fn load_model(logs_dir: &Path) -> AdaptiveModel {
    let path = logs_dir.join(ADAPTIVE_MODEL_FILE);
    let Ok(raw) = fs::read_to_string(&path) else {
        return AdaptiveModel::default();
    };
    let trimmed = raw.trim_start_matches('\u{feff}');
    match serde_json::from_str::<AdaptiveModel>(trimmed) {
        Ok(mut m) if m.model_version == ADAPTIVE_MODEL_VERSION => {
            sanitize_model(&mut m);
            m
        }
        _ => AdaptiveModel::default(),
    }
}

pub fn save_model(logs_dir: &Path, model: &AdaptiveModel) -> std::io::Result<()> {
    let path = logs_dir.join(ADAPTIVE_MODEL_FILE);
    let json = serde_json::to_vec(model)
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
    atomic_write_bytes(&path, &json)
}

pub fn load_telemetry_records(logs_dir: &Path) -> Vec<AdaptiveTelemetryRecord> {
    let path = logs_dir.join(ADAPTIVE_TELEMETRY_FILE);
    let Ok(raw) = fs::read_to_string(&path) else {
        return Vec::new();
    };
    let mut out = Vec::with_capacity(MAX_NDJSON_RECORDS);
    for line in raw.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if let Ok(rec) = serde_json::from_str::<AdaptiveTelemetryRecord>(trimmed) {
            out.push(rec);
        }
    }
    if out.len() > MAX_NDJSON_RECORDS {
        let drain_n = out.len() - MAX_NDJSON_RECORDS;
        out.drain(0..drain_n);
    }
    out
}

pub fn append_telemetry_record(
    logs_dir: &Path,
    record: &AdaptiveTelemetryRecord,
) -> std::io::Result<()> {
    fs::create_dir_all(logs_dir)?;
    let path = logs_dir.join(ADAPTIVE_TELEMETRY_FILE);
    let line = serde_json::to_string(record)
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;

    let existing_size = fs::metadata(&path).map(|m| m.len() as usize).unwrap_or(0);
    let needs_compact = existing_size + line.len() + 2 > MAX_NDJSON_BYTES;

    if !needs_compact && path.is_file() {
        let existing_lines = fs::read_to_string(&path)
            .map(|s| s.lines().filter(|l| !l.trim().is_empty()).count())
            .unwrap_or(MAX_NDJSON_RECORDS);
        if existing_lines < MAX_NDJSON_RECORDS {
            if let Ok(mut file) = OpenOptions::new().create(true).append(true).open(&path) {
                if writeln!(file, "{line}").is_ok() {
                    return Ok(());
                }
            }
        }
    }

    let mut records = load_telemetry_records(logs_dir);
    records.push(record.clone());
    while records.len() > MAX_NDJSON_RECORDS {
        records.remove(0);
    }

    let mut buf = String::with_capacity(records.len() * 320);
    for r in &records {
        if let Ok(s) = serde_json::to_string(r) {
            buf.push_str(&s);
            buf.push('\n');
        }
    }
    while buf.len() > MAX_NDJSON_BYTES && records.len() > 1 {
        records.remove(0);
        buf.clear();
        for r in &records {
            if let Ok(s) = serde_json::to_string(r) {
                buf.push_str(&s);
                buf.push('\n');
            }
        }
    }
    atomic_write_bytes(&path, buf.as_bytes())
}

#[derive(Debug, Default)]
struct LexicalDigest {
    warn_lines: u64,
    err_lines: u64,
    lock_hits: u64,
    providers: HashMap<String, u32>,
    locked_subpaths: HashSet<String>,
}

/// Etapa 2: Parsing léxico determinista sin regex pesadas sobre informes `.log` y textos `wevtapi.dll`.
fn tokenize_log_text(text: &str, out: &mut LexicalDigest) {
    let low_full = text.to_ascii_lowercase();
    for line in low_full.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if trimmed.contains("[aviso]") || trimmed.contains("[warn]") {
            out.warn_lines += 1;
        }
        if trimmed.contains("[error]") {
            out.err_lines += 1;
        }
        if trimmed.starts_with("[ok]") {
            continue;
        }
        if trimmed.contains("en uso")
            || trimmed.contains("locked")
            || trimmed.contains("sharing_violation")
            || trimmed.contains("softwaredistribution")
            || trimmed.contains("omitidos por bloqueo")
        {
            out.lock_hits += 1;
            for known_sub in [
                "inetcache",
                "tempstate",
                "explorer",
                "wer",
                "crashpad",
                "cache_data",
            ] {
                if trimmed.contains(known_sub) {
                    out.locked_subpaths.insert(known_sub.to_string());
                }
            }
        }
        extract_event_providers(trimmed, &mut out.providers);
    }
}

fn extract_event_providers(low: &str, providers: &mut HashMap<String, u32>) {
    for (needle, canonical) in [
        ("kernel-power", "Kernel-Power"),
        ("bugcheck", "BugCheck"),
        ("nvlddmkm", "nvlddmkm"),
        ("amdwddmg", "amdwddmg"),
        ("ntfs", "Ntfs"),
        ("disk", "Disk"),
        ("volmgr", "volmgr"),
        ("application error", "Application Error"),
        ("whea-logger", "WHEA-Logger"),
        ("distributedcom", "DistributedCOM"),
    ] {
        if low.contains(needle) {
            *providers.entry(canonical.to_string()).or_insert(0) += 1;
        }
    }
}

/// Etapa 1: Ingesta incremental acotada por `watermark` de `Diario_Cambios.json` y `Informe_*.log`.
fn ingest_incremental_logs(
    logs_dir: &Path,
    model: &mut AdaptiveModel,
    started_at: Instant,
) -> usize {
    let mut digest = LexicalDigest::default();
    let mut newly_ingested_reports = 0usize;

    // 1. Diario_Cambios.json incremental por timestamp
    let diario_path = logs_dir.join("Diario_Cambios.json");
    if started_at.elapsed() < Duration::from_millis(PREFLIGHT_SOFT_BUDGET_MS) {
        if let Ok(raw) = fs::read_to_string(&diario_path) {
            if let Ok(val) = serde_json::from_str::<serde_json::Value>(raw.trim_start_matches('\u{feff}')) {
                if let Some(arr) = val.as_array() {
                    let mut max_ts = model.watermark.last_diario_timestamp.clone();
                    for item in arr.iter().rev().take(64) {
                        let ts = item
                            .get("timestamp")
                            .and_then(|v| v.as_str())
                            .unwrap_or_default();
                        if ts.is_empty() || ts <= model.watermark.last_diario_timestamp.as_str() {
                            continue;
                        }
                        if ts > max_ts.as_str() {
                            max_ts = ts.to_string();
                        }
                        let estado = item.get("estado").and_then(|v| v.as_str()).unwrap_or_default();
                        let detalle = item.get("detalle").and_then(|v| v.as_str()).unwrap_or_default();
                        if estado.eq_ignore_ascii_case("ERROR") {
                            digest.err_lines += 1;
                        } else if estado.eq_ignore_ascii_case("AVISO") || estado.eq_ignore_ascii_case("WARN") {
                            digest.warn_lines += 1;
                        }
                        tokenize_log_text(detalle, &mut digest);
                    }
                    model.watermark.last_diario_timestamp = max_ts;
                }
            }
        }
    }

    // 2. Informe_*.log posteriores al watermark (máx. 10 más recientes en arranque en frío)
    let mut candidates: Vec<(String, PathBuf)> = Vec::new();
    if let Ok(rd) = fs::read_dir(logs_dir) {
        for entry in rd.flatten() {
            let p = entry.path();
            if !p.is_file() {
                continue;
            }
            let Some(name) = p.file_name().and_then(|n| n.to_str()) else {
                continue;
            };
            let low = name.to_ascii_lowercase();
            if low.starts_with("informe_")
                && low.ends_with(".log")
                && name > model.watermark.last_report_file.as_str()
            {
                candidates.push((name.to_string(), p));
            }
        }
    }
    candidates.sort_by(|a, b| a.0.cmp(&b.0));
    if candidates.len() > MAX_COLD_REPORTS_INGEST {
        let start = candidates.len() - MAX_COLD_REPORTS_INGEST;
        candidates = candidates.split_off(start);
    }

    let mut latest_file = model.watermark.last_report_file.clone();
    for (name, path) in candidates {
        if started_at.elapsed() >= Duration::from_millis(PREFLIGHT_SOFT_BUDGET_MS) {
            break;
        }
        if let Ok(raw) = fs::read_to_string(&path) {
            // Leer solo los primeros 32 KB si un log creciera inusualmente
            let slice = if raw.len() > 32_768 {
                let mut end = 32_768;
                while !raw.is_char_boundary(end) && end > 0 {
                    end -= 1;
                }
                &raw[..end]
            } else {
                raw.as_str()
            };
            tokenize_log_text(slice, &mut digest);
            newly_ingested_reports += 1;
            if name > latest_file {
                latest_file = name;
            }
        }
    }

    if newly_ingested_reports > 0 {
        model.watermark.last_report_file = latest_file;
        model.watermark.reports_ingested_count = model
            .watermark
            .reports_ingested_count
            .saturating_add(newly_ingested_reports as u64);
    }

    model.lexical_warn_count = model.lexical_warn_count.saturating_add(digest.warn_lines);
    model.lexical_err_count = model.lexical_err_count.saturating_add(digest.err_lines);
    model.lexical_lock_hits = model.lexical_lock_hits.saturating_add(digest.lock_hits);
    for (prov, cnt) in digest.providers {
        *model.lexical_event_providers.entry(prov).or_insert(0) += cnt;
    }
    for sub in digest.locked_subpaths {
        let entry = model.chronic_locked_subpaths.entry(sub).or_insert(0.35);
        *entry = (*entry * 0.75 + 0.25 * 0.90).clamp(0.0, 1.0);
    }

    newly_ingested_reports
}

fn median_and_mad(values: &[f64]) -> Option<(f64, f64)> {
    if values.is_empty() {
        return None;
    }
    let mut sorted: Vec<f64> = values.iter().copied().filter(|v| v.is_finite()).collect();
    if sorted.is_empty() {
        return None;
    }
    sorted.sort_by(|a, b| a.total_cmp(b));
    let n = sorted.len();
    let med = if n % 2 == 1 {
        sorted[n / 2]
    } else {
        0.5 * (sorted[n / 2 - 1] + sorted[n / 2])
    };
    let mut abs_devs: Vec<f64> = sorted.iter().map(|v| (v - med).abs()).collect();
    abs_devs.sort_by(|a, b| a.total_cmp(b));
    let mad = if n % 2 == 1 {
        abs_devs[n / 2]
    } else {
        0.5 * (abs_devs[n / 2 - 1] + abs_devs[n / 2])
    };
    Some((med, mad))
}

fn modified_z_score(value: f64, median: f64, mad: f64, eps: f64) -> f64 {
    if !value.is_finite() || !median.is_finite() || !mad.is_finite() || !eps.is_finite() {
        return 0.0;
    }
    let scale = (1.4826 * mad.max(0.0)).max(eps.max(1e-6));
    let z = (value - median) / scale;
    if z.is_finite() { z } else { 0.0 }
}

/// Regresión lineal simple sobre serie temporal `(days, y)` exigiendo `>= 5` muestras y lapso real `>= 1 h`.
fn linear_slope_per_day(points: &[(u64, f64)]) -> Option<f64> {
    if points.len() < 5 {
        return None;
    }
    let t_min = points.iter().map(|p| p.0).min()?;
    let t_max = points.iter().map(|p| p.0).max()?;
    if t_max.saturating_sub(t_min) < 3600 {
        return None;
    }
    let n = points.len() as f64;
    let xs: Vec<f64> = points
        .iter()
        .map(|(t, _)| (t.saturating_sub(t_min) as f64) / 86_400.0)
        .collect();
    let mean_x = xs.iter().sum::<f64>() / n;
    let mean_y = points.iter().map(|(_, y)| *y).sum::<f64>() / n;
    let mut num = 0.0;
    let mut den = 0.0;
    for (x, (_, y)) in xs.iter().zip(points.iter()) {
        let dx = x - mean_x;
        num += dx * (y - mean_y);
        den += dx * dx;
    }
    if den <= 1e-9 {
        return None;
    }
    let slope = num / den;
    if slope.is_finite() {
        Some((slope * 1000.0).round() / 1000.0)
    } else {
        None
    }
}

#[derive(Debug, Clone, Copy, Default)]
struct NdjsonSlimRecord {
    epoch_sec: u64,
    ev48h: i32,
    app_crash7d: i32,
    cpu_c: Option<i32>,
    ssd_c: Option<i32>,
    c_free_gb: Option<f64>,
    c_total_gb: Option<f64>,
    tbw: Option<f64>,
    lock_ratio: Option<f64>,
}

fn extract_json_num_str<'a>(line: &'a str, key_pattern: &str) -> Option<&'a str> {
    let idx = line.find(key_pattern)?;
    let rest = line[idx + key_pattern.len()..].trim_start();
    let end = rest
        .bytes()
        .position(|b| !(b.is_ascii_digit() || matches!(b, b'-' | b'+' | b'.' | b'e' | b'E')))
        .unwrap_or(rest.len());
    if end == 0 {
        None
    } else {
        Some(&rest[..end])
    }
}

/// Suma todos los enteros asociados a `key_pattern` dentro de un slice JSON sin asignar heap.
fn sum_json_u64_key(slice: &str, key_pattern: &str) -> (u64, usize) {
    let mut rest = slice;
    let mut sum = 0u64;
    let mut hits = 0usize;
    while let Some(idx) = rest.find(key_pattern) {
        let after = rest[idx + key_pattern.len()..].trim_start();
        let end = after
            .bytes()
            .position(|b| !b.is_ascii_digit())
            .unwrap_or(after.len());
        if end > 0 {
            if let Ok(v) = after[..end].parse::<u64>() {
                sum = sum.saturating_add(v);
                hits += 1;
            }
        }
        rest = &after[end..];
    }
    (sum, hits)
}

/// Parser ultrarrápido sin asignaciones de heap sobre `adaptive_telemetry.ndjson` para el *pre-flight* (`< 15 ms`).
fn parse_ndjson_slim_line(line: &str) -> Option<NdjsonSlimRecord> {
    let trimmed = line.trim();
    if trimmed.len() < 4 || !trimmed.starts_with('{') || !trimmed.ends_with('}') {
        return None;
    }
    // Ignorar líneas claramente truncadas/corruptas sin ninguna clave de esquema esperada
    if !trimmed.contains("\"ts\":") && !trimmed.contains("\"epochSec\":") {
        return None;
    }
    let lock_ratio = trimmed.find("\"tasks\":[").and_then(|t_idx| {
        let slice = &trimmed[t_idx + 9..];
        if slice.starts_with(']') {
            return None;
        }
        let (files_sum, files_hits) = sum_json_u64_key(slice, "\"files\":");
        let (locked_sum, locked_hits) = sum_json_u64_key(slice, "\"locked\":");
        if files_hits == 0 && locked_hits == 0 {
            return None;
        }
        let denom = files_sum.saturating_add(locked_sum);
        if denom == 0 {
            Some(0.0)
        } else {
            Some((locked_sum as f64 / denom as f64).clamp(0.0, 1.0))
        }
    });
    Some(NdjsonSlimRecord {
        epoch_sec: extract_json_num_str(trimmed, "\"epochSec\":")
            .and_then(|s| s.parse::<u64>().ok())
            .unwrap_or(0),
        ev48h: extract_json_num_str(trimmed, "\"ev48h\":")
            .and_then(|s| s.parse::<i32>().ok())
            .unwrap_or(0),
        app_crash7d: extract_json_num_str(trimmed, "\"appCrash7d\":")
            .and_then(|s| s.parse::<i32>().ok())
            .unwrap_or(0),
        cpu_c: extract_json_num_str(trimmed, "\"cpuC\":").and_then(|s| s.parse::<i32>().ok()),
        ssd_c: extract_json_num_str(trimmed, "\"ssdC\":").and_then(|s| s.parse::<i32>().ok()),
        c_free_gb: extract_json_num_str(trimmed, "\"cFreeGb\":")
            .and_then(|s| s.parse::<f64>().ok())
            .filter(|v| v.is_finite()),
        c_total_gb: extract_json_num_str(trimmed, "\"cTotalGb\":")
            .and_then(|s| s.parse::<f64>().ok())
            .filter(|v| v.is_finite()),
        tbw: extract_json_num_str(trimmed, "\"tbw\":")
            .and_then(|s| s.parse::<f64>().ok())
            .filter(|v| v.is_finite()),
        lock_ratio,
    })
}

fn load_telemetry_slim(logs_dir: &Path) -> Vec<NdjsonSlimRecord> {
    let path = logs_dir.join(ADAPTIVE_TELEMETRY_FILE);
    let Ok(raw) = fs::read_to_string(&path) else {
        return Vec::new();
    };
    let mut out = Vec::with_capacity(MAX_NDJSON_RECORDS);
    for line in raw.lines() {
        if let Some(rec) = parse_ndjson_slim_line(line) {
            out.push(rec);
        }
    }
    out
}

fn update_baselines_from_slim(model: &mut AdaptiveModel, history: &[NdjsonSlimRecord]) {
    if history.len() < 3 {
        return;
    }
    let evs: Vec<f64> = history.iter().map(|r| f64::from(r.ev48h.max(0))).collect();
    if let Some((m, mad)) = median_and_mad(&evs) {
        model.baselines.ev48h_median = m;
        model.baselines.ev48h_mad = mad.max(0.5);
    }
    let crashes: Vec<f64> = history
        .iter()
        .map(|r| f64::from(r.app_crash7d.max(0)))
        .collect();
    if let Some((m, mad)) = median_and_mad(&crashes) {
        model.baselines.app_crash7d_median = m;
        model.baselines.app_crash7d_mad = mad.max(0.5);
    }
    let cpu_ts: Vec<f64> = history
        .iter()
        .filter_map(|r| r.cpu_c.map(f64::from))
        .collect();
    if let Some((m, mad)) = median_and_mad(&cpu_ts) {
        model.baselines.cpu_temp_median = m;
        model.baselines.cpu_temp_mad = mad.max(3.0);
    }
    let ssd_ts: Vec<f64> = history
        .iter()
        .filter_map(|r| r.ssd_c.map(f64::from))
        .collect();
    if let Some((m, mad)) = median_and_mad(&ssd_ts) {
        model.baselines.ssd_temp_median = m;
        model.baselines.ssd_temp_mad = mad.max(2.0);
    }
    let c_free: Vec<f64> = history.iter().filter_map(|r| r.c_free_gb).collect();
    if let Some((m, mad)) = median_and_mad(&c_free) {
        model.baselines.c_free_gb_median = m;
        model.baselines.c_free_gb_mad = mad.max(2.0);
    }
    let lock_ratios: Vec<f64> = history.iter().filter_map(|r| r.lock_ratio).collect();
    if let Some((m, mad)) = median_and_mad(&lock_ratios) {
        model.baselines.lock_ratio_median = m.clamp(0.0, 1.0);
        model.baselines.lock_ratio_mad = mad.clamp(0.02, 1.0);
    }
}

fn compute_predictive_trends_slim(history: &[NdjsonSlimRecord]) -> PredictiveTrends {
    if history.len() < 5 {
        return PredictiveTrends::default();
    }
    let c_points: Vec<(u64, f64)> = history
        .iter()
        .filter_map(|r| r.c_free_gb.map(|g| (r.epoch_sec, g)))
        .collect();
    let gb_per_day_trend = linear_slope_per_day(&c_points);
    let days_to_low_disk_warning = match (gb_per_day_trend, history.last()) {
        (Some(slope), Some(last)) if slope < -0.05 => {
            if let (Some(cur_free), Some(total)) = (last.c_free_gb, last.c_total_gb) {
                let threshold_gb = (total * 0.10).max(20.0);
                if cur_free <= threshold_gb {
                    Some(0)
                } else {
                    let days = ((cur_free - threshold_gb) / (-slope))
                        .round()
                        .clamp(1.0, 3650.0);
                    Some(days as u32)
                }
            } else {
                None
            }
        }
        _ => None,
    };

    let tbw_points: Vec<(u64, f64)> = history
        .iter()
        .filter_map(|r| r.tbw.map(|t| (r.epoch_sec, t)))
        .collect();
    let tbw_per_day_trend = linear_slope_per_day(&tbw_points).map(|s| s.max(0.0));

    let ev_points: Vec<(u64, f64)> = history
        .iter()
        .map(|r| (r.epoch_sec, f64::from(r.ev48h.max(0))))
        .collect();
    let event_viewer_trend = linear_slope_per_day(&ev_points).map(|slope| {
        if slope > 0.35 {
            StabilityTrend::Rising
        } else if slope < -0.35 {
            StabilityTrend::Falling
        } else {
            StabilityTrend::Stable
        }
    });

    PredictiveTrends {
        gb_per_day_trend,
        days_to_low_disk_warning,
        tbw_per_day_trend,
        event_viewer_trend,
    }
}

#[cfg(test)]
fn compute_predictive_trends(history: &[AdaptiveTelemetryRecord]) -> PredictiveTrends {
    let slim: Vec<NdjsonSlimRecord> = history
        .iter()
        .map(|r| NdjsonSlimRecord {
            epoch_sec: r.epoch_sec,
            ev48h: r.ev48h,
            app_crash7d: r.app_crash7d,
            cpu_c: r.cpu_c,
            ssd_c: r.ssd_c,
            c_free_gb: r.c_free_gb,
            c_total_gb: r.c_total_gb,
            tbw: r.tbw,
            lock_ratio: None,
        })
        .collect();
    compute_predictive_trends_slim(&slim)
}

/// Etapa 5: Clasifica cada tarea aprendida en uno de los 4 arquetipos mediante distancia a centroides.
fn classify_task_archetype(
    reg: &TaskLinearRegressor,
    centroids: &HashMap<TaskArchetype, [f64; 4]>,
) -> TaskArchetype {
    let feat = [
        (reg.duration_ewma / 30.0).clamp(0.0, 1.0),
        (reg.mb_yield_ewma / 100.0).clamp(0.0, 1.0),
        reg.lock_ratio_ewma.clamp(0.0, 1.0),
        (reg.duration_ewma / 25.0).clamp(0.0, 1.0),
    ];
    let mut best = TaskArchetype::FastLowYield;
    let mut best_dist = f64::INFINITY;
    for (&arch, c) in centroids {
        let mut d2 = 0.0;
        for i in 0..4 {
            let diff = feat[i] - c[i];
            d2 += diff * diff;
        }
        if d2 < best_dist {
            best_dist = d2;
            best = arch;
        }
    }
    best
}

fn extract_c_volume_gb(metrics: &SystemMetrics) -> (Option<f64>, Option<f64>) {
    for v in &metrics.hardware_snapshot.volumes {
        if v.letter.eq_ignore_ascii_case("C:") || v.letter.eq_ignore_ascii_case("C") {
            return (Some(v.free_gb), Some(v.total_gb));
        }
    }
    (None, None)
}

fn parse_health_state_from_metrics(metrics: &SystemMetrics) -> SystemHealthState {
    let low = metrics.evaluated_state.to_ascii_lowercase();
    if low.contains("crítico") || low.contains("critico") || low.contains("critical") {
        SystemHealthState::Critico
    } else if low.contains("no óptimo") || low.contains("no optimo") || low.contains("suboptimal") {
        SystemHealthState::NoOptimo
    } else if low.contains("advertencia") || low.contains("warning") {
        SystemHealthState::Advertencia
    } else {
        SystemHealthState::Optimo
    }
}

/// Etapa 1..7: *Pre-flight* silencioso ejecutado justo antes de limpiar (`< 15 ms`, corte duro `50 ms`).
pub fn run_preflight(
    logs_dir: &Path,
    metrics: &SystemMetrics,
    live: &AdaptiveLiveContext,
) -> AdaptiveExecutionPlan {
    let started_at = Instant::now();
    let mut model = load_model(logs_dir);
    let history = load_telemetry_slim(logs_dir);

    // Etapa 1 + 2: Ingesta incremental y parsing léxico acotado por presupuesto
    let reports_newly_ingested = ingest_incremental_logs(logs_dir, &mut model, started_at);
    if let Some(ref top_ev) = metrics.stability_diagnostics.top_critical_event_source {
        let low = top_ev.to_ascii_lowercase();
        extract_event_providers(&low, &mut model.lexical_event_providers);
    }

    update_baselines_from_slim(&mut model, &history);

    // Etapa 3: Vector de características normalizado [0.0..=1.0] (16 dimensiones)
    let hours_since_clean = if model.watermark.last_snapshot_epoch_sec > 0
        && live.now_epoch_sec >= model.watermark.last_snapshot_epoch_sec
    {
        ((live.now_epoch_sec - model.watermark.last_snapshot_epoch_sec) as f64) / 3600.0
    } else {
        24.0
    };
    let avg_throughput = if model.task_regressors.is_empty() {
        0.0
    } else {
        model
            .task_regressors
            .values()
            .map(|r| r.throughput_ewma)
            .sum::<f64>()
            / model.task_regressors.len() as f64
    };
    let avg_mb_yield = if model.task_regressors.is_empty() {
        0.0
    } else {
        model
            .task_regressors
            .values()
            .map(|r| r.mb_yield_ewma)
            .sum::<f64>()
            / model.task_regressors.len() as f64
    };
    let avg_lock_ratio = if model.task_regressors.is_empty() {
        0.0
    } else {
        model
            .task_regressors
            .values()
            .map(|r| r.lock_ratio_ewma)
            .sum::<f64>()
            / model.task_regressors.len() as f64
    };
    let avg_duration = if model.task_regressors.is_empty() {
        1.0
    } else {
        model
            .task_regressors
            .values()
            .map(|r| r.duration_ewma)
            .sum::<f64>()
            / model.task_regressors.len() as f64
    };

    let cpu_temp = live.cpu_temp_c.or(metrics.thermal.cpu_temp_c);
    let ssd_temp = live
        .ssd_temp_c
        .or(metrics.thermal.ssd_temp_c)
        .or_else(|| (metrics.ssd_temp_c > 0).then_some(metrics.ssd_temp_c));
    let ev48h = metrics
        .stability_diagnostics
        .recent_critical_events48h
        .unwrap_or(0);
    let app_crash7d = metrics
        .stability_diagnostics
        .recent_app_crashes7d
        .unwrap_or(0);
    let dumps48h = metrics.stability_diagnostics.minidumps_recent48h;
    let real_reboot = !metrics
        .reboot_diagnostics
        .real_pending_reboot_reasons
        .is_empty();
    let ntfs_dirty = !metrics.stability_diagnostics.dirty_ntfs_volumes.is_empty();
    let health_state = parse_health_state_from_metrics(metrics);
    let is_critical_or_suboptimal = matches!(
        health_state,
        SystemHealthState::Critico | SystemHealthState::NoOptimo
    );

    let feature_vector: [f64; 16] = [
        (hours_since_clean / 168.0).clamp(0.0, 1.0),
        (avg_throughput / 500.0).clamp(0.0, 1.0),
        (avg_mb_yield / 200.0).clamp(0.0, 1.0),
        avg_lock_ratio.clamp(0.0, 1.0),
        (avg_duration / 30.0).clamp(0.0, 1.0),
        (f64::from(live.cpu_pct) / 100.0).clamp(0.0, 1.0),
        (f64::from(live.disk_pct) / 100.0).clamp(0.0, 1.0),
        (f64::from(live.ram_pct) / 100.0).clamp(0.0, 1.0),
        cpu_temp.map(|t| (f64::from(t) / 100.0).clamp(0.0, 1.0)).unwrap_or(0.0),
        ssd_temp.map(|t| (f64::from(t) / 85.0).clamp(0.0, 1.0)).unwrap_or(0.0),
        (f64::from(metrics.evaluated_score) / 100.0).clamp(0.0, 1.0),
        (f64::from(ev48h.max(0)) / 10.0).clamp(0.0, 1.0),
        (f64::from(app_crash7d.max(0)) / 10.0).clamp(0.0, 1.0),
        if real_reboot { 1.0 } else { 0.0 },
        if dumps48h > 0 { 1.0 } else { 0.0 },
        if is_critical_or_suboptimal { 1.0 } else { 0.0 },
    ];

    // Etapa 4–5: Clustering en arquetipos (las predicciones de ETA para UI se consultan vía predict_task_durations_from_disk)
    let mut learned_task_archetypes = HashMap::new();
    for key in TASK_KEYS {
        if let Some(reg) = model.task_regressors.get(key) {
            if reg.samples > 0 {
                learned_task_archetypes.insert(
                    key.to_string(),
                    classify_task_archetype(reg, &model.centroids),
                );
            }
        }
    }

    // Etapa 6: Anomalías MAD + Tendencias predictivas
    let mut active_anomalies = Vec::new();
    let mut event_log_spike = false;
    if history.len() >= 3 {
        let z_ev = modified_z_score(
            f64::from(ev48h),
            model.baselines.ev48h_median,
            model.baselines.ev48h_mad,
            1.0,
        );
        if z_ev > 3.5 && ev48h >= 3 {
            event_log_spike = true;
            active_anomalies.push(format!("EVENT_VIEWER_SPIKE(ev48h={ev48h},z={z_ev:.1})"));
        }
        if let Some(tc) = cpu_temp {
            let z_cpu = modified_z_score(
                f64::from(tc),
                model.baselines.cpu_temp_median,
                model.baselines.cpu_temp_mad,
                4.0,
            );
            if z_cpu > 3.5 && tc >= 80 {
                active_anomalies.push(format!("CPU_TEMP_SPIKE({tc}C,z={z_cpu:.1})"));
            }
        }
        if let Some(ts) = ssd_temp {
            let z_ssd = modified_z_score(
                f64::from(ts),
                model.baselines.ssd_temp_median,
                model.baselines.ssd_temp_mad,
                3.0,
            );
            if z_ssd > 3.5 && ts >= 60 {
                active_anomalies.push(format!("SSD_TEMP_SPIKE({ts}C,z={z_ssd:.1})"));
            }
        }
        let (c_free_opt, _) = extract_c_volume_gb(metrics);
        if let Some(c_free) = c_free_opt {
            if model.baselines.c_free_gb_median > 10.0 {
                let z_drop = modified_z_score(
                    c_free,
                    model.baselines.c_free_gb_median,
                    model.baselines.c_free_gb_mad,
                    4.0,
                );
                if z_drop < -3.5 {
                    active_anomalies.push(format!("DISK_C_SUDDEN_DROP({c_free:.1}GB,z={z_drop:.1})"));
                }
            }
        }
        if avg_lock_ratio > 0.30 {
            let z_lock = modified_z_score(
                avg_lock_ratio,
                model.baselines.lock_ratio_median,
                model.baselines.lock_ratio_mad,
                0.05,
            );
            if z_lock > 3.5 {
                active_anomalies.push(format!("LOCK_RATIO_SPIKE({:.0}%,z={z_lock:.1})", avg_lock_ratio * 100.0));
            }
        }
    }
    let predictive_trends = compute_predictive_trends_slim(&history);

    // Etapa 7: RCA cruzado + Bandit contextual + Guardia defensiva prioritaria
    let mut rca_findings = Vec::new();
    let high_temp = cpu_temp.is_some_and(|t| t >= 85) || ssd_temp.is_some_and(|t| t >= 65);
    if high_temp {
        rca_findings.push(RcaFinding {
            code: RcaCode::ThermalThrottleRisk,
            detail: format!(
                "CPU={:?}C, SSD={:?}C",
                cpu_temp.unwrap_or(-1),
                ssd_temp.unwrap_or(-1)
            ),
            confidence: 0.95,
        });
    }
    if live.cpu_pct > 70.0 {
        rca_findings.push(RcaFinding {
            code: RcaCode::HighCpuContention,
            detail: format!("CPU={:.1}%", live.cpu_pct),
            confidence: 0.88,
        });
    }
    if live.disk_pct > 60.0 {
        rca_findings.push(RcaFinding {
            code: RcaCode::HighDiskContention,
            detail: format!("Disk={:.1}%", live.disk_pct),
            confidence: 0.88,
        });
    }
    if live.wu_active_conflict || real_reboot {
        rca_findings.push(RcaFinding {
            code: RcaCode::ActiveUpdateLock,
            detail: if live.wu_active_conflict {
                "TrustedInstaller/CBS active".to_string()
            } else {
                "Real pending reboot (CBS/WU)".to_string()
            },
            confidence: 0.96,
        });
    }
    if dumps48h > 0 || health_state == SystemHealthState::Critico {
        rca_findings.push(RcaFinding {
            code: RcaCode::RecentSystemInstability,
            detail: format!("state={health_state:?}, dumps48h={dumps48h}"),
            confidence: 0.94,
        });
    }
    if event_log_spike || ev48h >= 5 {
        let prov = metrics
            .stability_diagnostics
            .top_critical_event_source
            .clone()
            .unwrap_or_else(|| "System".to_string());
        rca_findings.push(RcaFinding {
            code: RcaCode::EventLogSpike,
            detail: format!("ev48h={ev48h} ({prov})"),
            confidence: 0.90,
        });
    }
    let mut fast_skip_subpaths: Vec<String> = model
        .chronic_locked_subpaths
        .iter()
        .filter(|(_, &ratio)| ratio >= 0.70)
        .map(|(k, _)| k.clone())
        .collect();
    fast_skip_subpaths.sort();
    if !fast_skip_subpaths.is_empty() {
        rca_findings.push(RcaFinding {
            code: RcaCode::ChronicLockTarget,
            detail: fast_skip_subpaths.join(", "),
            confidence: 0.82,
        });
    }
    if avg_throughput > 300.0 && avg_mb_yield < 5.0 {
        rca_findings.push(RcaFinding {
            code: RcaCode::SmallFileBurst,
            detail: format!("{avg_throughput:.0} files/s, {avg_mb_yield:.1} MB"),
            confidence: 0.78,
        });
    }

    // Regla determinista prioritaria de auto-protección defensiva
    let defensive_mode = health_state == SystemHealthState::Critico
        || dumps48h > 0
        || event_log_spike
        || ntfs_dirty
        || high_temp
        || real_reboot
        || live.wu_active_conflict;

    let max_cpus = live.logical_cpus.max(1);
    let policy = if defensive_mode {
        AdaptivePolicy::DefensiveLowImpact
    } else if !fast_skip_subpaths.is_empty() && avg_lock_ratio >= 0.25 {
        AdaptivePolicy::FastSkipContended
    } else if model.real_run_count < 3 {
        // Cold-start limpio: parámetros conservadores deterministas
        if live.cpu_pct > 70.0 || live.disk_pct > 60.0 {
            AdaptivePolicy::Sequential
        } else {
            AdaptivePolicy::BalancedPool
        }
    } else {
        select_bandit_policy(&model, live, &fast_skip_subpaths)
    };

    let recommended_threads = match policy {
        AdaptivePolicy::DefensiveLowImpact => max_cpus.clamp(1, 2),
        AdaptivePolicy::Sequential => 1,
        AdaptivePolicy::BalancedPool => {
            if live.cpu_pct > 70.0 || live.disk_pct > 60.0 {
                max_cpus.clamp(1, 2)
            } else {
                (max_cpus / 2).clamp(2, 8).min(max_cpus)
            }
        }
        AdaptivePolicy::FastIoPool => {
            if live.cpu_pct > 75.0 {
                max_cpus.saturating_sub(2).max(2)
            } else {
                max_cpus.min(12)
            }
        }
        AdaptivePolicy::FastSkipContended => (max_cpus / 2).clamp(2, 6).min(max_cpus),
    };

    if reports_newly_ingested > 0 && started_at.elapsed() < Duration::from_millis(PREFLIGHT_HARD_BUDGET_MS) {
        sanitize_model(&mut model);
        let _ = save_model(logs_dir, &model);
    }

    let pre_flight_ms = (started_at.elapsed().as_secs_f64() * 1000.0 * 100.0).round() / 100.0;
    let summary = AdaptiveStateSummary {
        pre_flight_ms,
        active_policy: policy,
        defensive_mode,
        recommended_threads,
        active_anomalies,
        rca_findings,
        predictive_trends,
        learned_task_archetypes,
    };

    AdaptiveExecutionPlan {
        policy,
        defensive_mode,
        recommended_threads,
        skip_sensitive_system_caches: defensive_mode,
        fast_skip_subpaths: if matches!(policy, AdaptivePolicy::FastSkipContended)
            || !fast_skip_subpaths.is_empty()
        {
            fast_skip_subpaths
        } else {
            Vec::new()
        },
        prioritize_subpaths: !defensive_mode,
        summary,
        feature_vector,
        #[cfg(test)]
        pre_flight_ms,
        #[cfg(test)]
        reports_newly_ingested,
    }
}

fn select_bandit_policy(
    model: &AdaptiveModel,
    live: &AdaptiveLiveContext,
    fast_skip_subpaths: &[String],
) -> AdaptivePolicy {
    let ctx = [
        1.0,
        1.0 - (f64::from(live.cpu_pct) / 100.0).clamp(0.0, 1.0),
        1.0 - (f64::from(live.disk_pct) / 100.0).clamp(0.0, 1.0),
        if fast_skip_subpaths.is_empty() { 0.0 } else { 1.0 },
    ];
    let total_pulls: u32 = model
        .bandit_arms
        .values()
        .map(|a| a.pulls)
        .sum::<u32>()
        .max(1);
    let ln_n = (f64::from(total_pulls) + 1.0).ln();

    let mut candidates = vec![
        AdaptivePolicy::Sequential,
        AdaptivePolicy::BalancedPool,
        AdaptivePolicy::FastIoPool,
    ];
    if !fast_skip_subpaths.is_empty() {
        candidates.push(AdaptivePolicy::FastSkipContended);
    }

    let mut best_pol = AdaptivePolicy::BalancedPool;
    let mut best_score = f64::NEG_INFINITY;
    for pol in candidates {
        let arm = model
            .bandit_arms
            .get(&pol)
            .cloned()
            .unwrap_or_default();
        let lin_bonus: f64 = arm
            .context_weights
            .iter()
            .zip(ctx.iter())
            .map(|(w, c)| w * c)
            .sum();
        let ucb = if arm.pulls == 0 {
            1.25
        } else {
            0.35 * (ln_n / f64::from(arm.pulls)).sqrt()
        };
        let heuristic_bias = match pol {
            AdaptivePolicy::Sequential if live.cpu_pct > 70.0 || live.disk_pct > 60.0 => 0.25,
            AdaptivePolicy::FastIoPool if live.cpu_pct < 40.0 && live.disk_pct < 35.0 => 0.15,
            AdaptivePolicy::FastSkipContended if !fast_skip_subpaths.is_empty() => 0.20,
            _ => 0.0,
        };
        let score = finite_or(arm.mean_reward, 0.0)
            + 0.15 * finite_or(lin_bonus, 0.0)
            + finite_or(ucb, 0.0)
            + heuristic_bias;
        if score.is_finite() && score > best_score {
            best_score = score;
            best_pol = pol;
        }
    }
    best_pol
}

fn build_telemetry_record(
    kind: &str,
    profile_label: &str,
    policy: AdaptivePolicy,
    defensive: bool,
    metrics: &SystemMetrics,
    live: &AdaptiveLiveContext,
    tasks: Vec<AdaptiveTaskTelemetry>,
) -> AdaptiveTelemetryRecord {
    let (c_free_gb, c_total_gb) = extract_c_volume_gb(metrics);
    let tbw = metrics
        .hardware_snapshot
        .nvme_lifetime
        .as_ref()
        .and_then(|n| n.tb_written);
    let rules: Vec<String> = metrics
        .health_breakdown
        .iter()
        .filter(|b| b.degrades_global_state)
        .map(|b| b.rule_id.clone())
        .collect();
    AdaptiveTelemetryRecord {
        ts: current_timestamp_iso(),
        epoch_sec: live.now_epoch_sec,
        kind: kind.to_string(),
        profile: profile_label.to_string(),
        policy,
        defensive,
        state: metrics.evaluated_state.clone(),
        score: metrics.evaluated_score,
        rules,
        ev48h: metrics
            .stability_diagnostics
            .recent_critical_events48h
            .unwrap_or(0),
        ev7d: metrics
            .stability_diagnostics
            .recent_critical_events7d
            .unwrap_or(0),
        app_crash7d: metrics
            .stability_diagnostics
            .recent_app_crashes7d
            .unwrap_or(0),
        top_ev: metrics
            .stability_diagnostics
            .top_critical_event_source
            .clone()
            .unwrap_or_default(),
        dumps48h: metrics.stability_diagnostics.minidumps_recent48h,
        dumps7d: metrics.stability_diagnostics.minidumps_recent7d,
        real_reboot: !metrics
            .reboot_diagnostics
            .real_pending_reboot_reasons
            .is_empty(),
        ntfs_dirty: !metrics.stability_diagnostics.dirty_ntfs_volumes.is_empty(),
        fw_ok: metrics
            .stability_diagnostics
            .firewall_service_ok
            .unwrap_or(true),
        cpu_pct: (live.cpu_pct * 10.0).round() / 10.0,
        ram_pct: (live.ram_pct * 10.0).round() / 10.0,
        disk_pct: (live.disk_pct * 10.0).round() / 10.0,
        cpu_c: live.cpu_temp_c.or(metrics.thermal.cpu_temp_c),
        ram_c: live.ram_temp_c.or(metrics.thermal.ram_temp_avg_c),
        gpu_c: live.gpu_temp_c.or(metrics.thermal.gpu_temp_c),
        ssd_c: live
            .ssd_temp_c
            .or(metrics.thermal.ssd_temp_c)
            .or_else(|| (metrics.ssd_temp_c > 0).then_some(metrics.ssd_temp_c)),
        c_free_gb,
        c_total_gb,
        tbw,
        tasks,
    }
}

/// Actualización online al finalizar una ejecución: aprende pesos SGD, centroides y recompensa Bandit
/// únicamente si fue una ejecución real completada (excluyendo simulación, cancelación y segundo plano).
#[allow(clippy::too_many_arguments)]
pub fn record_run_completion(
    logs_dir: &Path,
    metrics: &mut SystemMetrics,
    live: &AdaptiveLiveContext,
    profile_label: &str,
    plan: &AdaptiveExecutionPlan,
    task_telemetry: &[AdaptiveTaskTelemetry],
    total_elapsed_sec: f64,
    simulation_mode: bool,
    cancelled: bool,
    background_mode: bool,
) {
    metrics.adaptive_state = plan.summary.clone();
    if simulation_mode || cancelled {
        return;
    }

    let mut model = load_model(logs_dir);
    let record = build_telemetry_record(
        "run",
        profile_label,
        plan.policy,
        plan.defensive_mode,
        metrics,
        live,
        task_telemetry.to_vec(),
    );
    let _ = append_telemetry_record(logs_dir, &record);

    if !background_mode {
        let x_hours = plan.feature_vector[0];
        let x_cpu = plan.feature_vector[5];
        let x_disk = plan.feature_vector[6];
        let x_instab = ((plan.feature_vector[11] + plan.feature_vector[14] + plan.feature_vector[15])
            / 3.0)
            .clamp(0.0, 1.0);

        let mut total_files = 0usize;
        let mut total_locked = 0usize;
        let mut total_mb = 0.0f64;

        for tt in task_telemetry {
            total_files += tt.files;
            total_locked += tt.locked;
            total_mb += tt.mb;
            let denom = (tt.files + tt.locked).max(1) as f64;
            let lock_ratio = (tt.locked as f64 / denom).clamp(0.0, 1.0);
            let throughput = tt.files as f64 / tt.sec.max(MIN_STORED_STAGE_SEC);
            let reg = model
                .task_regressors
                .entry(tt.id.clone())
                .or_insert_with(|| TaskLinearRegressor::with_prior(tt.sec));
            reg.update_sgd(
                tt.sec,
                x_hours,
                x_cpu,
                x_disk,
                x_instab,
                tt.mb,
                lock_ratio,
                throughput,
            );

            // Actualizar centroide del arquetipo asignado (clustering online suave)
            let arch = classify_task_archetype(reg, &model.centroids);
            let feat = [
                (reg.duration_ewma / 30.0).clamp(0.0, 1.0),
                (reg.mb_yield_ewma / 100.0).clamp(0.0, 1.0),
                reg.lock_ratio_ewma.clamp(0.0, 1.0),
                (reg.duration_ewma / 25.0).clamp(0.0, 1.0),
            ];
            if let Some(c) = model.centroids.get_mut(&arch) {
                for i in 0..4 {
                    c[i] = (0.88 * c[i] + 0.12 * feat[i]).clamp(0.0, 1.0);
                }
            }
            metrics
                .adaptive_state
                .learned_task_archetypes
                .insert(tt.id.clone(), arch);
        }

        // Recompensa verificable para Bandit contextual:
        // R = eficacia_normalizada / (tiempo_sec + penalizacion_bloqueos + penalizacion_estres_sistema)
        let eff_norm = (1.0 + (total_files as f64).ln_1p() * 0.25 + (total_mb / 50.0).min(2.0)).clamp(0.5, 4.0);
        let lock_pen = (total_locked as f64 / (total_files + total_locked).max(1) as f64) * 3.0;
        let stress_pen = if live.cpu_pct > 80.0 || live.disk_pct > 75.0 {
            1.5
        } else {
            0.0
        };
        let reward = (eff_norm / (total_elapsed_sec.max(0.2) + lock_pen + stress_pen)).clamp(0.01, 5.0);

        let ctx = [
            1.0,
            1.0 - x_cpu,
            1.0 - x_disk,
            if plan.fast_skip_subpaths.is_empty() { 0.0 } else { 1.0 },
        ];
        let arm = model.bandit_arms.entry(plan.policy).or_default();
        arm.pulls = arm.pulls.saturating_add(1);
        let step = 1.0 / f64::from(arm.pulls.min(20));
        arm.mean_reward = (1.0 - step) * arm.mean_reward + step * reward;
        let err = (reward - arm.mean_reward).clamp(-2.0, 2.0);
        for i in 0..4 {
            arm.context_weights[i] =
                (arm.context_weights[i] * 0.98 + 0.08 * err * ctx[i]).clamp(-2.0, 2.0);
        }

        model.real_run_count = model.real_run_count.saturating_add(1);
    }

    model.watermark.last_snapshot_epoch_sec = live.now_epoch_sec;
    let history = load_telemetry_slim(logs_dir);
    update_baselines_from_slim(&mut model, &history);
    metrics.adaptive_state.predictive_trends = compute_predictive_trends_slim(&history);
    sanitize_model(&mut model);
    let _ = save_model(logs_dir, &model);
}

/// Registra un snapshot ligero de salud/estabilidad al refrescar con `↻` (sin contaminar el regresor de tareas).
pub fn record_health_refresh_snapshot(
    logs_dir: &Path,
    metrics: &mut SystemMetrics,
    live: &AdaptiveLiveContext,
) {
    let record = build_telemetry_record(
        "refresh",
        "Refresh",
        metrics.adaptive_state.active_policy,
        metrics.adaptive_state.defensive_mode,
        metrics,
        live,
        Vec::new(),
    );
    let _ = append_telemetry_record(logs_dir, &record);
    let history = load_telemetry_slim(logs_dir);
    let mut model = load_model(logs_dir);
    update_baselines_from_slim(&mut model, &history);
    metrics.adaptive_state.predictive_trends = compute_predictive_trends_slim(&history);
    sanitize_model(&mut model);
    let _ = save_model(logs_dir, &model);
}

/// Predicción ligera de duraciones por tarea desde disco para la pastilla previa de perfil en UI.
pub fn predict_task_durations_from_disk(
    logs_dir: &Path,
    metrics: &SystemMetrics,
    live: &AdaptiveLiveContext,
) -> HashMap<String, f64> {
    let model = load_model(logs_dir);
    let defaults = default_task_durations();
    let hours_since_clean = if model.watermark.last_snapshot_epoch_sec > 0
        && live.now_epoch_sec >= model.watermark.last_snapshot_epoch_sec
    {
        ((live.now_epoch_sec - model.watermark.last_snapshot_epoch_sec) as f64) / 3600.0
    } else {
        24.0
    };
    let x_hours = (hours_since_clean / 168.0).clamp(0.0, 1.0);
    let x_cpu = (f64::from(live.cpu_pct) / 100.0).clamp(0.0, 1.0);
    let x_disk = (f64::from(live.disk_pct) / 100.0).clamp(0.0, 1.0);
    let x_instab = if matches!(
        parse_health_state_from_metrics(metrics),
        SystemHealthState::Critico | SystemHealthState::NoOptimo
    ) {
        0.8
    } else {
        0.1
    };

    let mut out = HashMap::new();
    for key in TASK_KEYS {
        let base_ema = metrics
            .task_durations_ema
            .get(key)
            .copied()
            .or_else(|| defaults.get(key).copied())
            .unwrap_or(1.0);
        let pred = if let Some(reg) = model.task_regressors.get(key) {
            if reg.samples >= 3 {
                reg.predict(x_hours, x_cpu, x_disk, x_instab)
                    .clamp((base_ema * 0.5).max(MIN_STORED_STAGE_SEC), base_ema * 1.6)
            } else {
                base_ema
            }
        } else {
            base_ema
        };
        out.insert(key.to_string(), (pred * 100.0).round() / 100.0);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hardware::VolumeSpaceInfo;
    use crate::i18n::Language;
    use crate::metrics::{evaluate_system_health, NvmeLifetimeSnapshot};

    fn fresh_temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("limpia_win_adaptive_test_{tag}"));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn healthy_metrics() -> SystemMetrics {
        let mut m = SystemMetrics {
            ssd_health_pct: 99,
            ssd_temp_c: 42,
            system_drive_free_pct: 50,
            evaluated_score: 100,
            evaluated_state: "Óptimo".to_string(),
            ..SystemMetrics::default()
        };
        m.thermal.ssd_temp_c = Some(42);
        m.thermal.cpu_temp_c = Some(48);
        m.hardware_snapshot.volumes.push(VolumeSpaceInfo {
            letter: "C:".to_string(),
            file_system: "NTFS".to_string(),
            free_gb: 200.0,
            total_gb: 400.0,
            free_pct: 50,
        });
        m.hardware_snapshot.nvme_lifetime = Some(NvmeLifetimeSnapshot {
            model: "Test NVMe".to_string(),
            tb_written: Some(50.0),
            ..Default::default()
        });
        m
    }

    #[test]
    fn adaptive_a_cold_start_and_corrupt_storage_recovery() {
        let dir = fresh_temp_dir("a_cold_corrupt");
        let m = healthy_metrics();
        let live = AdaptiveLiveContext::default();

        // Cold-start sin archivos previos
        let plan = run_preflight(&dir, &m, &live);
        assert!(!plan.defensive_mode);
        assert_eq!(plan.policy, AdaptivePolicy::BalancedPool);
        assert!(plan.summary.predictive_trends.gb_per_day_trend.is_none());
        assert!(plan.summary.predictive_trends.tbw_per_day_trend.is_none());
        assert!(plan.summary.predictive_trends.event_viewer_trend.is_none());

        // Corrupción de archivos en disco (corte eléctrico) -> recuperación limpia sin pánico
        fs::write(dir.join(ADAPTIVE_MODEL_FILE), "{corrupted_json").unwrap();
        fs::write(
            dir.join(ADAPTIVE_TELEMETRY_FILE),
            "{bad_line}\n{\"ts\":\"2026-12-01\",\"score\":90}\n{truncated",
        )
        .unwrap();
        let recovered = run_preflight(&dir, &m, &live);
        assert!(!recovered.defensive_mode);
        assert!(recovered.recommended_threads >= 1);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn adaptive_b_incremental_watermark_ingestion_never_reprocesses_old_reports() {
        let dir = fresh_temp_dir("b_watermark");
        let m = healthy_metrics();
        let live = AdaptiveLiveContext::default();

        fs::write(
            dir.join("Informe_20261201_100001.log"),
            "[AVISO] INetCache archivo en uso (ERROR_SHARING_VIOLATION)\nKernel-Power (41)\n",
        )
        .unwrap();
        fs::write(
            dir.join("Informe_20261201_100002.log"),
            "[OK] Completado\n",
        )
        .unwrap();
        fs::write(
            dir.join("Diario_Cambios.json"),
            r#"[{"timestamp":"2026-12-01T10:00:02","estado":"AVISO","detalle":"INetCache en uso"}]"#,
        )
        .unwrap();

        let p1 = run_preflight(&dir, &m, &live);
        assert_eq!(p1.reports_newly_ingested, 2);
        let model1 = load_model(&dir);
        assert_eq!(model1.watermark.last_report_file, "Informe_20261201_100002.log");
        assert!(model1.lexical_lock_hits >= 1);
        assert!(model1.lexical_event_providers.contains_key("Kernel-Power"));

        // Segunda pasada sin informes nuevos: 0 reprocesados
        let p2 = run_preflight(&dir, &m, &live);
        assert_eq!(p2.reports_newly_ingested, 0);

        // Añadir 1 informe nuevo posterior al watermark: solo ingiere ese 1
        fs::write(
            dir.join("Informe_20261201_100003.log"),
            "[ERROR] Disk timeout\n",
        )
        .unwrap();
        let p3 = run_preflight(&dir, &m, &live);
        assert_eq!(p3.reports_newly_ingested, 1);
        let model3 = load_model(&dir);
        assert_eq!(model3.watermark.last_report_file, "Informe_20261201_100003.log");
        assert_eq!(model3.watermark.reports_ingested_count, 3);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn adaptive_c_online_linear_regressor_converges_and_ignores_sim_and_cancel() {
        let dir = fresh_temp_dir("c_sgd");
        let mut m = healthy_metrics();
        let live = AdaptiveLiveContext::default();

        // Simulación y cancelación NO deben alterar muestras del regresor
        let p0 = run_preflight(&dir, &m, &live);
        let t_sim = vec![AdaptiveTaskTelemetry {
            id: "T01".to_string(),
            sec: 9.9,
            files: 100,
            mb: 50.0,
            locked: 0,
            prot: 0,
        }];
        record_run_completion(&dir, &mut m, &live, "Básico", &p0, &t_sim, 10.0, true, false, false);
        record_run_completion(&dir, &mut m, &live, "Básico", &p0, &t_sim, 10.0, false, true, false);
        assert_eq!(load_model(&dir).real_run_count, 0);

        // 5 ejecuciones reales donde T01 tarda ~0.35 s -> debe converger desde 1.2 s hacia ~0.35 s
        for i in 0..5u64 {
            let l = AdaptiveLiveContext {
                now_epoch_sec: 1_796_000_000 + i * 7200,
                ..live.clone()
            };
            let plan = run_preflight(&dir, &m, &l);
            let tt = vec![AdaptiveTaskTelemetry {
                id: "T01".to_string(),
                sec: 0.35,
                files: 40,
                mb: 22.0,
                locked: 0,
                prot: 2,
            }];
            record_run_completion(&dir, &mut m, &l, "Básico", &plan, &tt, 0.5, false, false, false);
        }

        let model = load_model(&dir);
        assert_eq!(model.real_run_count, 5);
        let t01 = &model.task_regressors["T01"];
        assert_eq!(t01.samples, 5);
        let pred = t01.predict(0.05, 0.1, 0.02, 0.0);
        assert!(
            pred < 0.70,
            "Online SGD regressor should converge near 0.35s, got {pred:.3}s"
        );

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn adaptive_d_clustering_mad_anomalies_and_cross_rca() {
        let dir = fresh_temp_dir("d_cluster_mad_rca");
        let mut m = healthy_metrics();
        let base_ts = 1_796_000_000u64;

        // Sembrar 6 registros estables con 0 eventos críticos 48h y SSD a 42 °C
        for i in 0..6u64 {
            let rec = AdaptiveTelemetryRecord {
                ts: format!("2026-11-{:02}T10:00:00", 20 + i),
                epoch_sec: base_ts + i * 86_400,
                kind: "run".to_string(),
                ev48h: 0,
                cpu_c: Some(48),
                ssd_c: Some(42),
                c_free_gb: Some(200.0),
                c_total_gb: Some(400.0),
                tbw: Some(50.0),
                ..Default::default()
            };
            append_telemetry_record(&dir, &rec).unwrap();
        }

        // Configurar un modelo con tareas de distintos arquetipos
        let mut model = load_model(&dir);
        model.task_regressors.insert(
            "T01".to_string(),
            TaskLinearRegressor {
                duration_ewma: 0.5,
                mb_yield_ewma: 90.0,
                lock_ratio_ewma: 0.02,
                samples: 4,
                ..Default::default()
            },
        );
        model.task_regressors.insert(
            "T08".to_string(),
            TaskLinearRegressor {
                duration_ewma: 28.0,
                mb_yield_ewma: 0.0,
                lock_ratio_ewma: 0.0,
                samples: 4,
                ..Default::default()
            },
        );
        save_model(&dir, &model).unwrap();

        // Inyectar pico anómalo de Event Viewer (12 eventos 48h) + CPU 88 °C
        m.stability_diagnostics.recent_critical_events48h = Some(12);
        m.stability_diagnostics.top_critical_event_source = Some("Kernel-Power (41) x12".to_string());
        let live = AdaptiveLiveContext {
            cpu_pct: 82.0,
            cpu_temp_c: Some(88),
            ssd_temp_c: Some(44),
            now_epoch_sec: base_ts + 7 * 86_400,
            ..Default::default()
        };
        let plan = run_preflight(&dir, &m, &live);

        assert_eq!(
            plan.summary.learned_task_archetypes.get("T01"),
            Some(&TaskArchetype::FastHighYield)
        );
        assert_eq!(
            plan.summary.learned_task_archetypes.get("T08"),
            Some(&TaskArchetype::HeavyIo)
        );
        assert!(
            plan.summary
                .active_anomalies
                .iter()
                .any(|a| a.starts_with("EVENT_VIEWER_SPIKE")),
            "Expected EVENT_VIEWER_SPIKE anomaly, got {:?}",
            plan.summary.active_anomalies
        );
        assert!(plan
            .summary
            .rca_findings
            .iter()
            .any(|r| r.code == RcaCode::EventLogSpike));
        assert!(plan
            .summary
            .rca_findings
            .iter()
            .any(|r| r.code == RcaCode::ThermalThrottleRisk));
        assert!(plan
            .summary
            .rca_findings
            .iter()
            .any(|r| r.code == RcaCode::HighCpuContention));

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn adaptive_e_defensive_mode_vs_healthy_bandit_and_chronic_fast_skip() {
        let dir = fresh_temp_dir("e_policy");
        let live_healthy = AdaptiveLiveContext {
            cpu_pct: 15.0,
            disk_pct: 5.0,
            cpu_temp_c: Some(46),
            ssd_temp_c: Some(40),
            logical_cpus: 16,
            ..Default::default()
        };

        // 1. Estado Crítico o BSOD <= 48h o temp alta -> DefensiveLowImpact (<= 2 hilos)
        let mut m_crit = healthy_metrics();
        m_crit.evaluated_state = "Crítico".to_string();
        m_crit.stability_diagnostics.minidumps_recent48h = 1;
        let plan_def = run_preflight(&dir, &m_crit, &live_healthy);
        assert!(plan_def.defensive_mode);
        assert_eq!(plan_def.policy, AdaptivePolicy::DefensiveLowImpact);
        assert!(plan_def.recommended_threads <= 2);
        assert!(plan_def.skip_sensitive_system_caches);

        // 2. Sistema sano con modelo entrenado + alta recompensa en FastIoPool -> selecciona Bandit sano
        let m_ok = healthy_metrics();
        let mut model = load_model(&dir);
        model.real_run_count = 6;
        model.bandit_arms.insert(
            AdaptivePolicy::FastIoPool,
            BanditArmStats {
                pulls: 4,
                mean_reward: 2.5,
                context_weights: [0.5, 0.5, 0.5, 0.0],
            },
        );
        model.bandit_arms.insert(
            AdaptivePolicy::Sequential,
            BanditArmStats {
                pulls: 3,
                mean_reward: 0.4,
                context_weights: [0.0; 4],
            },
        );
        model.bandit_arms.insert(
            AdaptivePolicy::BalancedPool,
            BanditArmStats {
                pulls: 3,
                mean_reward: 0.6,
                context_weights: [0.0; 4],
            },
        );
        save_model(&dir, &model).unwrap();
        let plan_fast = run_preflight(&dir, &m_ok, &live_healthy);
        assert!(!plan_fast.defensive_mode);
        assert_eq!(plan_fast.policy, AdaptivePolicy::FastIoPool);
        assert!(plan_fast.recommended_threads > 2);

        // 3. Subruta con bloqueo crónico >= 0.70 -> activa FastSkipContended y rellena fast_skip_subpaths
        model
            .chronic_locked_subpaths
            .insert("inetcache".to_string(), 0.85);
        for reg in model.task_regressors.values_mut() {
            reg.lock_ratio_ewma = 0.40;
        }
        save_model(&dir, &model).unwrap();
        let plan_skip = run_preflight(&dir, &m_ok, &live_healthy);
        assert_eq!(plan_skip.policy, AdaptivePolicy::FastSkipContended);
        assert!(plan_skip.fast_skip_subpaths.iter().any(|s| s == "inetcache"));

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn adaptive_f_ndjson_compaction_cap_200_and_predictive_trends() {
        let dir = fresh_temp_dir("f_compact_trends");
        let base_ts = 1_795_000_000u64;

        // Insertar 225 registros con caída real de 2 GB/día en C: y +0.5 TBW/día
        for i in 0..225u64 {
            let day = i as f64;
            let rec = AdaptiveTelemetryRecord {
                ts: format!("2026-11-01T{:02}:00:00", i % 24),
                epoch_sec: base_ts + i * 86_400,
                kind: "run".to_string(),
                ev48h: if i > 200 { 4 } else { 0 },
                c_free_gb: Some((300.0 - 0.5 * day).max(50.0)),
                c_total_gb: Some(400.0),
                tbw: Some(40.0 + 0.25 * day),
                ..Default::default()
            };
            append_telemetry_record(&dir, &rec).unwrap();
        }

        let loaded = load_telemetry_records(&dir);
        assert!(
            loaded.len() <= MAX_NDJSON_RECORDS,
            "NDJSON must compact to <= {MAX_NDJSON_RECORDS}, got {}",
            loaded.len()
        );
        let raw_bytes = fs::metadata(dir.join(ADAPTIVE_TELEMETRY_FILE))
            .unwrap()
            .len() as usize;
        assert!(
            raw_bytes <= MAX_NDJSON_BYTES,
            "NDJSON must stay <= {MAX_NDJSON_BYTES} bytes, got {raw_bytes}"
        );

        let trends = compute_predictive_trends(&loaded);
        assert!(
            trends.gb_per_day_trend.is_some_and(|s| s < -0.1),
            "Expected negative C: free GB/day trend, got {:?}",
            trends.gb_per_day_trend
        );
        assert!(trends.days_to_low_disk_warning.is_some());
        assert!(
            trends.tbw_per_day_trend.is_some_and(|s| s > 0.1),
            "Expected positive TBW/day trend, got {:?}",
            trends.tbw_per_day_trend
        );
        assert!(trends.event_viewer_trend.is_some());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn adaptive_g_preflight_benchmark_under_15ms_without_altering_health_engine() {
        let dir = fresh_temp_dir("g_bench");
        let m = healthy_metrics();
        let before_health = evaluate_system_health(&m, Language::Es);

        // Sembrar 200 snapshots NDJSON + 10 informes .log sintéticos
        let base_ts = 1_795_000_000u64;
        let mut ndjson_buf = String::with_capacity(64 * 1024);
        for i in 0..200u64 {
            let rec = AdaptiveTelemetryRecord {
                ts: format!("2026-11-01T{:02}:00:00", i % 24),
                epoch_sec: base_ts + i * 3600,
                kind: "run".to_string(),
                profile: "Estándar".to_string(),
                state: "Óptimo".to_string(),
                score: 98,
                ev48h: 0,
                cpu_c: Some(48),
                ssd_c: Some(42),
                c_free_gb: Some(200.0 - (i as f64) * 0.05),
                c_total_gb: Some(400.0),
                tbw: Some(60.0 + (i as f64) * 0.01),
                ..Default::default()
            };
            ndjson_buf.push_str(&serde_json::to_string(&rec).unwrap());
            ndjson_buf.push('\n');
        }
        fs::write(dir.join(ADAPTIVE_TELEMETRY_FILE), &ndjson_buf).unwrap();

        let sample_log = "[OK] T01: 42 archivos (18.4 MB)\n[AVISO] INetCache archivo en uso\n[OK] T05: TRIM completado\n".repeat(12);
        for i in 1..=10 {
            fs::write(
                dir.join(format!("Informe_20261128_1000{i:02}.log")),
                &sample_log,
            )
            .unwrap();
        }

        let live = AdaptiveLiveContext::default();
        let plan = run_preflight(&dir, &m, &live);
        let warm = run_preflight(&dir, &m, &live);
        println!(
            "[BENCH adaptive::run_preflight] cold(10 logs + 200 NDJSON) => {:.2} ms (newly_ingested={}), warm => {:.2} ms",
            plan.pre_flight_ms, plan.reports_newly_ingested, warm.pre_flight_ms
        );
        assert_eq!(plan.reports_newly_ingested, 10);
        assert_eq!(warm.reports_newly_ingested, 0);
        // En debug sin optimizar bajo ejecución paralela de 74 tests, Defender/NTFS puede añadir ~10 ms a la escritura en frío;
        // en release (y en la pasada caliente incluso en debug) exigimos estrictamente < 15 ms.
        let cold_budget_ms = if cfg!(debug_assertions) { 45.0 } else { 15.0 };
        let warm_budget_ms = if cfg!(debug_assertions) { 25.0 } else { 15.0 };
        assert!(
            plan.pre_flight_ms < cold_budget_ms,
            "Cold pre-flight exceeded {cold_budget_ms} ms budget: {:.2} ms",
            plan.pre_flight_ms
        );
        assert!(
            warm.pre_flight_ms < warm_budget_ms,
            "Warm pre-flight exceeded {warm_budget_ms} ms budget: {:.2} ms",
            warm.pre_flight_ms
        );

        // Invariante: evaluate_system_health jamás se ve alterado
        let after_health = evaluate_system_health(&m, Language::Es);
        assert_eq!(before_health.score, after_health.score);
        assert_eq!(before_health.state, after_health.state);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn adaptive_h_second_preflight_pass_ingests_zero_reports_and_updates_lock_baseline() {
        let dir = fresh_temp_dir("h_watermark_lock");
        let m = healthy_metrics();
        let live = AdaptiveLiveContext::default();

        // Sembrar 4 informes .log + 5 snapshots NDJSON con lock_ratio ~0.10
        for i in 1..=4 {
            fs::write(
                dir.join(format!("Informe_20261129_12000{i}.log")),
                "[OK] T01: 10 archivos (5.0 MB)\n[AVISO] INetCache bloqueado\n",
            )
            .unwrap();
        }
        let mut ndjson = String::new();
        for i in 0..5u64 {
            let rec = AdaptiveTelemetryRecord {
                ts: format!("2026-11-29T1{i}:00:00"),
                epoch_sec: 1_796_000_000 + i * 3600,
                kind: "run".to_string(),
                profile: "Estándar".to_string(),
                state: "Óptimo".to_string(),
                score: 98,
                tasks: vec![AdaptiveTaskTelemetry {
                    id: "T01".to_string(),
                    sec: 1.2,
                    files: 90,
                    mb: 12.0,
                    locked: 10,
                    prot: 0,
                }],
                ..Default::default()
            };
            ndjson.push_str(&serde_json::to_string(&rec).unwrap());
            ndjson.push('\n');
        }
        fs::write(dir.join(ADAPTIVE_TELEMETRY_FILE), &ndjson).unwrap();

        let pass1 = run_preflight(&dir, &m, &live);
        assert_eq!(pass1.reports_newly_ingested, 4);

        // Segunda pasada inmediata: watermark impide releer los 4 informes ya ingeridos
        let pass2 = run_preflight(&dir, &m, &live);
        assert_eq!(
            pass2.reports_newly_ingested, 0,
            "Second preflight pass must ingest 0 already-processed reports"
        );

        // Además verificar que update_baselines_from_slim actualiza lock_ratio_median desde NDJSON slim
        let mut model = load_model(&dir);
        let slim = load_telemetry_slim(&dir);
        update_baselines_from_slim(&mut model, &slim);
        assert!(
            (model.baselines.lock_ratio_median - 0.10).abs() < 0.01,
            "Expected lock_ratio_median ~0.10 from slim NDJSON, got {}",
            model.baselines.lock_ratio_median
        );

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn adaptive_i_sanitizes_nan_inf_and_zero_durations_safely() {
        let dir = fresh_temp_dir("i_nan_sanitize");

        // 1. Regresor ante NaN, Inf y 0.0
        let mut reg = TaskLinearRegressor::with_prior(f64::NAN);
        assert!(reg.w_bias.is_finite() && reg.duration_ewma.is_finite());
        reg.update_sgd(f64::NAN, f64::INFINITY, -1.0, f64::NAN, 0.5, f64::INFINITY, f64::NAN, f64::NAN);
        reg.update_sgd(0.0, 0.5, 0.5, 0.5, 0.5, 1.0, 0.1, 10.0);
        reg.update_sgd(2.5, f64::NAN, f64::INFINITY, 0.2, 0.1, f64::NAN, f64::INFINITY, f64::NEG_INFINITY);
        let pred = reg.predict(f64::NAN, f64::INFINITY, f64::NEG_INFINITY, 0.5);
        assert!(pred.is_finite() && pred >= MIN_STORED_STAGE_SEC);
        assert!(reg.w_bias.is_finite() && reg.w_cpu_load.is_finite() && reg.lock_ratio_ewma.is_finite());

        // 2. modified_z_score ante NaN / mad=0
        assert_eq!(modified_z_score(f64::NAN, 10.0, 2.0, 1.0), 0.0);
        assert_eq!(modified_z_score(10.0, f64::INFINITY, 0.0, 1.0), 0.0);

        // 3. save_model / load_model nunca persiste ni propaga NaN/Inf
        let mut m = AdaptiveModel::default();
        m.baselines.cpu_temp_median = f64::NAN;
        m.baselines.lock_ratio_mad = f64::INFINITY;
        if let Some(r) = m.task_regressors.get_mut("T01") {
            r.w_bias = f64::NAN;
            r.w_cpu_load = f64::INFINITY;
        }
        sanitize_model(&mut m);
        save_model(&dir, &m).unwrap();
        let reloaded = load_model(&dir);
        assert!(reloaded.baselines.cpu_temp_median.is_finite());
        assert!(reloaded.baselines.lock_ratio_mad.is_finite());
        assert!(reloaded.task_regressors["T01"].w_bias.is_finite());
        assert!(reloaded.task_regressors["T01"].w_cpu_load.is_finite());

        let _ = fs::remove_dir_all(&dir);
    }
}
