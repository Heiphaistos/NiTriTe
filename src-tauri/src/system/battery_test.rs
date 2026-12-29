//! Test de décharge de la batterie : on mesure ce qu'elle fournit réellement,
//! au lieu de se fier à ce qu'elle déclare.
//!
//! Pendant que le portable tourne sur batterie, la charge restante (en mWh),
//! la puissance consommée et la tension sont relevées à intervalle régulier.
//! On en tire l'autonomie réelle, la capacité réellement fournie par point de
//! charge, et l'écart avec la capacité annoncée. Rien n'est écrit ni modifié :
//! le test ne fait qu'observer (et empêche la mise en veille tant qu'il dure).

use serde::Serialize;
use std::sync::Mutex;

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Sample {
    /// Secondes depuis le début du test.
    pub t_secs: u64,
    pub percent: Option<u32>,
    pub remaining_mwh: Option<u32>,
    pub rate_mw: Option<u32>,
    pub voltage_mv: Option<u32>,
    pub on_ac: bool,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct TestResult {
    pub duration_secs: u64,
    pub start_percent: Option<u32>,
    pub end_percent: Option<u32>,
    /// Énergie réellement fournie pendant le test.
    pub energy_used_mwh: Option<u32>,
    pub average_power_mw: Option<u32>,
    pub percent_per_hour: Option<f64>,
    /// Capacité pleine déduite de la mesure (énergie fournie ramenée à 100 %).
    pub measured_full_capacity_mwh: Option<u32>,
    pub declared_full_capacity_mwh: Option<u32>,
    pub design_capacity_mwh: Option<u32>,
    /// Santé mesurée : capacité mesurée / capacité d'origine.
    pub measured_health_percent: Option<u32>,
    /// Autonomie de 100 % à 0 % au rythme mesuré.
    pub projected_runtime_min: Option<u32>,
    pub min_voltage_mv: Option<u32>,
    pub max_voltage_mv: Option<u32>,
    /// "ok", "warn", "bad" ou "unknown".
    pub verdict_level: String,
    pub verdict: String,
    pub notes: Vec<String>,
    pub stop_reason: String,
}

/// Durée et chute de charge minimales pour conclure quoi que ce soit.
const MIN_SECS: u64 = 5 * 60;
const MIN_DROP_PERCENT: u32 = 5;
/// Chute minimale pour extrapoler une capacité pleine.
const MIN_DROP_FOR_CAPACITY: u32 = 10;

/// Analyse les relevés pris sur batterie.
pub fn analyse(samples: &[Sample], declared_full: Option<u32>, design: Option<u32>, stop_reason: &str) -> TestResult {
    let on_batt: Vec<&Sample> = samples.iter().filter(|s| !s.on_ac).collect();
    let mut r = TestResult {
        declared_full_capacity_mwh: declared_full,
        design_capacity_mwh: design,
        stop_reason: stop_reason.to_string(),
        verdict_level: "unknown".into(),
        ..Default::default()
    };
    let (Some(first), Some(last)) = (on_batt.first(), on_batt.last()) else {
        r.verdict = "Aucun relevé sur batterie : le test n'a rien mesuré.".into();
        return r;
    };
    r.duration_secs = last.t_secs.saturating_sub(first.t_secs);
    r.start_percent = first.percent;
    r.end_percent = last.percent;
    let volts: Vec<u32> = on_batt.iter().filter_map(|s| s.voltage_mv).filter(|v| *v > 0).collect();
    r.min_voltage_mv = volts.iter().min().copied();
    r.max_voltage_mv = volts.iter().max().copied();

    let hours = r.duration_secs as f64 / 3600.0;
    let drop = match (first.percent, last.percent) {
        (Some(a), Some(b)) if a > b => Some(a - b),
        _ => None,
    };
    if let (Some(a), Some(b)) = (first.remaining_mwh, last.remaining_mwh) {
        if a > b {
            r.energy_used_mwh = Some(a - b);
        }
    }
    if hours > 0.0 {
        r.average_power_mw = r.energy_used_mwh.map(|e| (e as f64 / hours).round() as u32);
        r.percent_per_hour = drop.map(|d| d as f64 / hours);
    }
    if let (Some(e), Some(d)) = (r.energy_used_mwh, drop) {
        if d >= MIN_DROP_FOR_CAPACITY {
            r.measured_full_capacity_mwh = Some((e as f64 * 100.0 / d as f64).round() as u32);
        }
    }
    if let (Some(m), Some(des)) = (r.measured_full_capacity_mwh, design.filter(|d| *d > 0)) {
        r.measured_health_percent = Some(((m as f64 / des as f64) * 100.0).round().min(100.0) as u32);
    }
    r.projected_runtime_min = r.percent_per_hour.filter(|p| *p > 0.0).map(|p| (100.0 / p * 60.0).round() as u32);

    if r.duration_secs < MIN_SECS || drop.unwrap_or(0) < MIN_DROP_PERCENT {
        r.verdict = format!(
            "Test trop court pour conclure ({} min, {} point(s) de charge perdus) : il faut au moins {} min et {} points.",
            r.duration_secs / 60,
            drop.unwrap_or(0),
            MIN_SECS / 60,
            MIN_DROP_PERCENT
        );
        return r;
    }

    // Une batterie qui annonce plus qu'elle ne fournit : usure non reconnue par
    // son électronique, ou batterie de remplacement de mauvaise qualité.
    if let (Some(m), Some(dec)) = (r.measured_full_capacity_mwh, declared_full.filter(|d| *d > 0)) {
        let ratio = m as f64 / dec as f64;
        if ratio < 0.8 {
            r.notes.push(format!(
                "La batterie annonce {dec} mWh de capacité pleine mais n'en fournit qu'environ {m} mWh ({:.0} %) : sa jauge surestime sa capacité.",
                ratio * 100.0
            ));
        }
    }
    // Chute brutale : un point de charge perdu bien plus vite que la moyenne.
    let mut cliff = false;
    for w in on_batt.windows(2) {
        if let (Some(a), Some(b)) = (w[0].percent, w[1].percent) {
            let dt = w[1].t_secs.saturating_sub(w[0].t_secs).max(1) as f64 / 3600.0;
            if a > b && r.percent_per_hour.is_some_and(|avg| (a - b) >= 5 && ((a - b) as f64 / dt) > avg * 6.0) {
                cliff = true;
            }
        }
    }
    if cliff {
        r.notes.push("Chute brutale de la charge pendant le test : cellules fatiguées, risque d'extinction soudaine.".into());
    }
    r.notes.push("Mesure faite avec l'usage en cours pendant le test : une charge plus forte raccourcit l'autonomie.".into());

    let runtime = r.projected_runtime_min.unwrap_or(0);
    let (level, verdict) = match r.measured_health_percent {
        Some(h) if h < 50 => ("bad", format!("Batterie à remplacer : {h} % de sa capacité d'origine réellement fournie.")),
        Some(h) if h < 70 => ("warn", format!("Batterie usée : {h} % de sa capacité d'origine réellement fournie.")),
        Some(h) => ("ok", format!("Batterie en bon état : {h} % de sa capacité d'origine réellement fournie.")),
        None if cliff => ("warn", "Décharge irrégulière : batterie à surveiller.".to_string()),
        None => ("unknown", "Autonomie mesurée, mais la capacité n'a pas pu être évaluée (chute de charge insuffisante ou énergie non fournie par la batterie).".to_string()),
    };
    let level = if cliff && level == "ok" { "warn" } else { level };
    r.verdict_level = level.to_string();
    r.verdict = if runtime > 0 {
        format!("{verdict} Autonomie mesurée : environ {} h {:02} de 100 % à 0 %.", runtime / 60, runtime % 60)
    } else {
        verdict
    };
    r
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct TestState {
    pub running: bool,
    pub battery_name: String,
    pub stop_at_percent: u32,
    pub interval_secs: u64,
    pub samples: Vec<Sample>,
    pub result: Option<TestResult>,
    /// Pourquoi le test n'a pas pu démarrer (vide sinon).
    pub error: String,
}

static STATE: Mutex<Option<TestState>> = Mutex::new(None);

fn with_state<T>(f: impl FnOnce(&mut Option<TestState>) -> T) -> T {
    f(&mut STATE.lock().unwrap_or_else(|p| p.into_inner()))
}

/// Raison d'arrêt du test, ou `None` s'il doit continuer.
pub fn stop_reason(sample: &Sample, stop_at_percent: u32, elapsed_secs: u64, max_secs: u64) -> Option<&'static str> {
    if sample.on_ac {
        return Some("Chargeur rebranché : test arrêté.");
    }
    if sample.percent.is_some_and(|p| p <= stop_at_percent) {
        return Some("Niveau d'arrêt atteint.");
    }
    if elapsed_secs >= max_secs {
        return Some("Durée maximale atteinte.");
    }
    None
}

#[cfg(target_os = "windows")]
mod sys {
    use super::Sample;
    use std::collections::HashMap;
    use wmi::{Variant, WMIConnection};

    fn num(v: Option<&Variant>) -> Option<u32> {
        match v? {
            Variant::UI4(x) => Some(*x),
            Variant::I4(x) => Some((*x).max(0) as u32),
            Variant::UI2(x) => Some(*x as u32),
            Variant::I2(x) => Some((*x).max(0) as u32),
            Variant::UI8(x) => Some((*x).min(u32::MAX as u64) as u32),
            Variant::I8(x) => Some((*x).clamp(0, u32::MAX as i64) as u32),
            Variant::UI1(x) => Some(*x as u32),
            _ => None,
        }
    }

    pub struct Reader {
        wmi_ns: WMIConnection,
        cimv2: WMIConnection,
    }

    impl Reader {
        pub fn new() -> Result<Reader, String> {
            Ok(Reader {
                wmi_ns: WMIConnection::with_namespace_path("root\\WMI").map_err(|e| format!("WMI : {e}"))?,
                cimv2: WMIConnection::new().map_err(|e| format!("WMI : {e}"))?,
            })
        }

        /// Un relevé de la première batterie. Lecture seule, sans lancer de processus.
        pub fn sample(&self, t_secs: u64) -> Result<Sample, String> {
            let status: Vec<HashMap<String, Variant>> = self
                .wmi_ns
                .raw_query("SELECT RemainingCapacity, DischargeRate, Voltage, PowerOnline FROM BatteryStatus")
                .unwrap_or_default();
            let win32: Vec<HashMap<String, Variant>> = self
                .cimv2
                .raw_query("SELECT EstimatedChargeRemaining, BatteryStatus FROM Win32_Battery")
                .map_err(|e| format!("lecture de la batterie : {e}"))?;
            let w = win32.first().ok_or("aucune batterie détectée")?;
            let s = status.first();
            let on_ac = match s.and_then(|m| m.get("PowerOnline")) {
                Some(Variant::Bool(b)) => *b,
                // Sans BatteryStatus : code Win32_Battery (1 = en décharge).
                _ => num(w.get("BatteryStatus")) != Some(1),
            };
            Ok(Sample {
                t_secs,
                percent: num(w.get("EstimatedChargeRemaining")).filter(|p| *p <= 100),
                remaining_mwh: s.and_then(|m| num(m.get("RemainingCapacity"))).filter(|v| *v > 0),
                rate_mw: s.and_then(|m| num(m.get("DischargeRate"))).filter(|v| *v > 0),
                voltage_mv: s.and_then(|m| num(m.get("Voltage"))).filter(|v| *v > 0),
                on_ac,
            })
        }
    }

    /// Empêche la veille et l'extinction de l'écran pendant le test (rétabli à la fin).
    pub fn keep_awake(on: bool) {
        use windows::Win32::System::Power::{SetThreadExecutionState, ES_CONTINUOUS, ES_DISPLAY_REQUIRED, ES_SYSTEM_REQUIRED};
        // SAFETY : simple appel système sans pointeur.
        unsafe {
            SetThreadExecutionState(if on { ES_CONTINUOUS | ES_SYSTEM_REQUIRED | ES_DISPLAY_REQUIRED } else { ES_CONTINUOUS });
        }
    }
}

#[cfg(target_os = "windows")]
fn run_test(app: tauri::AppHandle, stop_at_percent: u32, interval_secs: u64, max_secs: u64) {
    use crate::system::jobs;
    let fail = |msg: String| with_state(|s| *s = Some(TestState { error: msg, ..Default::default() }));

    let reader = match sys::Reader::new() {
        Ok(r) => r,
        Err(e) => return fail(e),
    };
    let first = match reader.sample(0) {
        Ok(s) => s,
        Err(e) => return fail(e),
    };
    if first.on_ac {
        return fail("Le chargeur est branché : débranchez-le, puis relancez le test.".into());
    }
    if first.percent.is_some_and(|p| p <= stop_at_percent + 5) {
        return fail(format!(
            "Charge trop basse pour un test ({} %) : rechargez la batterie au-dessus de {} %.",
            first.percent.unwrap_or(0),
            stop_at_percent + 5
        ));
    }
    // Capacités déclarées, lues une fois (rapport de batterie de Windows).
    let declared = crate::system::battery::collect().ok().and_then(|v| v.into_iter().next());
    let (full, design, name) = match &declared {
        Some(b) => (Some(b.full_charge_capacity).filter(|v| *v > 0), Some(b.design_capacity).filter(|v| *v > 0), b.name.clone()),
        None => (None, None, String::new()),
    };

    let job = jobs::start(&app, "battery-test", "Test de décharge de la batterie", false);
    let start_percent = first.percent.unwrap_or(100);
    with_state(|s| {
        *s = Some(TestState {
            running: true,
            battery_name: name,
            stop_at_percent,
            interval_secs,
            samples: vec![first.clone()],
            result: None,
            error: String::new(),
        })
    });
    sys::keep_awake(true);
    let started = std::time::Instant::now();
    let reason: String;
    loop {
        // Attente découpée : l'arrêt demandé est pris en compte en une seconde.
        let mut cancelled = false;
        for _ in 0..interval_secs {
            if job.checkpoint().is_err() {
                cancelled = true;
                break;
            }
            std::thread::sleep(std::time::Duration::from_secs(1));
        }
        if cancelled {
            reason = "Arrêté à la demande.".into();
            break;
        }
        let elapsed = started.elapsed().as_secs();
        let sample = match reader.sample(elapsed) {
            Ok(s) => s,
            Err(e) => {
                job.add_warning();
                job.set_message(format!("Relevé impossible : {e}"));
                continue;
            }
        };
        let stop = stop_reason(&sample, stop_at_percent, elapsed, max_secs);
        if let Some(p) = sample.percent {
            let span = start_percent.saturating_sub(stop_at_percent).max(1) as f64;
            job.set_percent_reported((start_percent.saturating_sub(p) as f64 / span * 100.0).min(100.0));
            let power = sample.rate_mw.map(|r| format!(" · {:.1} W", r as f64 / 1000.0)).unwrap_or_default();
            job.set_message(format!("{p} % restants{power} · arrêt prévu à {stop_at_percent} %"));
        }
        with_state(|s| {
            if let Some(st) = s.as_mut() {
                st.samples.push(sample);
            }
        });
        if let Some(r) = stop {
            reason = r.to_string();
            break;
        }
    }
    sys::keep_awake(false);
    let samples = with_state(|s| s.as_ref().map(|st| st.samples.clone()).unwrap_or_default());
    let result = analyse(&samples, full, design, &reason);
    let summary = result.verdict.clone();
    let ok = result.verdict_level != "unknown";
    with_state(|s| {
        if let Some(st) = s.as_mut() {
            st.running = false;
            st.result = Some(result);
        }
    });
    if job.is_cancelled() {
        job.cancelled(summary);
    } else {
        job.finish_with(ok, summary);
    }
}

/// Lance le test. `stop_at_percent` : niveau de charge où s'arrêter (5 à 90).
#[tauri::command]
pub async fn battery_test_start(app: tauri::AppHandle, stop_at_percent: u32, interval_secs: Option<u64>) -> Result<(), crate::error::NiTriTeError> {
    if with_state(|s| s.as_ref().is_some_and(|st| st.running)) {
        return Err(crate::error::NiTriTeError::System("Un test de batterie est déjà en cours.".into()));
    }
    // Jamais sous 5 % : on ne provoque pas d'extinction brutale du portable.
    let stop = stop_at_percent.clamp(5, 90);
    let interval = interval_secs.unwrap_or(30).clamp(10, 300);
    with_state(|s| *s = Some(TestState { running: true, stop_at_percent: stop, interval_secs: interval, ..Default::default() }));
    #[cfg(target_os = "windows")]
    std::thread::spawn(move || run_test(app, stop, interval, 12 * 3600));
    #[cfg(not(target_os = "windows"))]
    {
        let _ = app;
        with_state(|s| *s = Some(TestState { error: "Disponible sous Windows uniquement.".into(), ..Default::default() }));
    }
    Ok(())
}

#[tauri::command]
pub fn battery_test_state() -> Option<TestState> {
    with_state(|s| s.clone())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(t_min: u64, percent: u32, mwh: u32) -> Sample {
        Sample { t_secs: t_min * 60, percent: Some(percent), remaining_mwh: Some(mwh), rate_mw: Some(12_000), voltage_mv: Some(11_400), on_ac: false }
    }

    #[test]
    fn healthy_battery_is_measured_not_trusted() {
        // 60 min, de 90 % à 60 % : 30 points pour 13 500 mWh → 45 000 mWh pleine.
        let samples = vec![s(0, 90, 40_500), s(30, 75, 33_750), s(60, 60, 27_000)];
        let r = analyse(&samples, Some(45_000), Some(50_000), "Niveau d'arrêt atteint.");
        assert_eq!(r.energy_used_mwh, Some(13_500));
        assert_eq!(r.average_power_mw, Some(13_500));
        assert_eq!(r.measured_full_capacity_mwh, Some(45_000));
        assert_eq!(r.measured_health_percent, Some(90));
        assert_eq!(r.projected_runtime_min, Some(200));
        assert_eq!(r.verdict_level, "ok");
        assert!(r.verdict.contains("3 h 20"), "{}", r.verdict);
    }

    #[test]
    fn battery_that_overstates_its_capacity_is_flagged() {
        // Annonce 45 000 mWh, n'en fournit que 20 000 ramenés à 100 %.
        let samples = vec![s(0, 80, 36_000), s(30, 60, 32_000), s(60, 40, 28_000)];
        let r = analyse(&samples, Some(45_000), Some(50_000), "x");
        assert_eq!(r.measured_full_capacity_mwh, Some(20_000));
        assert_eq!(r.measured_health_percent, Some(40));
        assert_eq!(r.verdict_level, "bad");
        assert!(r.notes.iter().any(|n| n.contains("surestime")));
    }

    #[test]
    fn too_short_a_test_concludes_nothing() {
        let r = analyse(&[s(0, 90, 40_000), s(3, 89, 39_500)], Some(45_000), Some(50_000), "Arrêté à la demande.");
        assert_eq!(r.verdict_level, "unknown");
        assert!(r.verdict.contains("trop court"));
        assert_eq!(r.measured_full_capacity_mwh, None, "pas de capacité extrapolée sur 1 point");
        let r = analyse(&[], None, None, "x");
        assert_eq!(r.verdict_level, "unknown");
    }

    #[test]
    fn sudden_drop_is_a_warning_even_with_good_capacity() {
        let samples = vec![s(0, 90, 40_500), s(20, 85, 38_250), s(40, 80, 36_000), s(41, 60, 27_000), s(60, 58, 26_100)];
        let r = analyse(&samples, Some(45_000), Some(45_000), "x");
        assert!(r.notes.iter().any(|n| n.contains("Chute brutale")));
        assert_eq!(r.verdict_level, "warn");
    }

    #[test]
    fn without_energy_readings_only_runtime_is_given() {
        let mk = |t: u64, p: u32| Sample { t_secs: t * 60, percent: Some(p), remaining_mwh: None, rate_mw: None, voltage_mv: None, on_ac: false };
        let r = analyse(&[mk(0, 100), mk(60, 70)], None, None, "x");
        assert_eq!(r.energy_used_mwh, None);
        assert_eq!(r.measured_health_percent, None);
        assert_eq!(r.projected_runtime_min, Some(200));
        assert_eq!(r.verdict_level, "unknown");
        assert!(r.verdict.contains("Autonomie mesurée"));
    }

    #[test]
    fn samples_on_charger_are_ignored_and_stop_the_test() {
        let mut plugged = s(61, 60, 27_000);
        plugged.on_ac = true;
        let r = analyse(&[s(0, 90, 40_500), s(60, 60, 27_000), plugged.clone()], Some(45_000), Some(50_000), "x");
        assert_eq!(r.duration_secs, 3600);
        assert_eq!(stop_reason(&plugged, 20, 100, 1000), Some("Chargeur rebranché : test arrêté."));
        assert_eq!(stop_reason(&s(1, 20, 1), 20, 100, 1000), Some("Niveau d'arrêt atteint."));
        assert_eq!(stop_reason(&s(1, 50, 1), 20, 1000, 1000), Some("Durée maximale atteinte."));
        assert_eq!(stop_reason(&s(1, 50, 1), 20, 100, 1000), None);
    }
}
