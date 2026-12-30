use super::*;
use std::cell::RefCell;
use std::collections::HashMap;

/// Faux système : registre et tâches en mémoire, commandes journalisées.
#[derive(Default)]
struct Fake {
    reg: RefCell<HashMap<String, RawValue>>,
    tasks: RefCell<HashMap<String, String>>,
    ran: RefCell<Vec<String>>,
    /// Emplacements dont l'écriture échoue.
    deny: RefCell<Vec<String>>,
    /// Emplacements dont l'écriture « réussit » sans rien changer.
    ignore: RefCell<Vec<String>>,
    /// Scripts qui échouent.
    fail_ps: RefCell<Vec<String>>,
}

fn k(hive: &str, key: &str, name: &str) -> String {
    format!("{hive}|{key}|{name}").to_lowercase()
}

impl Sys for &Fake {
    fn reg_get(&self, hive: &str, key: &str, name: &str) -> Result<Option<RawValue>, String> {
        Ok(self.reg.borrow().get(&k(hive, key, name)).cloned())
    }
    fn reg_set(&self, hive: &str, key: &str, name: &str, value: &RawValue) -> Result<(), String> {
        let id = k(hive, key, name);
        if self.deny.borrow().contains(&id) {
            return Err("Accès refusé".into());
        }
        if !self.ignore.borrow().contains(&id) {
            self.reg.borrow_mut().insert(id, value.clone());
        }
        Ok(())
    }
    fn reg_delete(&self, hive: &str, key: &str, name: &str) -> Result<(), String> {
        self.reg.borrow_mut().remove(&k(hive, key, name));
        Ok(())
    }
    fn task_state(&self, path: &str) -> Result<Option<String>, String> {
        Ok(self.tasks.borrow().get(path).cloned())
    }
    fn task_set_enabled(&self, path: &str, enabled: bool) -> Result<(), String> {
        self.tasks.borrow_mut().insert(path.to_string(), if enabled { "Ready" } else { "Disabled" }.to_string());
        Ok(())
    }
    fn ps(&self, script: &str) -> Result<String, String> {
        self.ran.borrow_mut().push(script.to_string());
        if self.fail_ps.borrow().iter().any(|s| s == script) {
            return Err("PowerShell 1".into());
        }
        Ok(String::new())
    }
}

fn dword(n: u32) -> RawValue {
    RawValue { vtype: REG_DWORD, bytes: n.to_le_bytes().to_vec() }
}

fn reg(key: &str, name: &str, v: i64) -> Op {
    Op::Reg { hive: "HKLM".into(), key: key.into(), name: name.into(), kind: "DWord".into(), value: serde_json::json!(v) }
}

fn tweak(id: &str, ops: Vec<Op>) -> Tweak {
    Tweak {
        id: id.into(), category: "Test".into(), name: id.into(), description: String::new(),
        risk: Risk::Sur, reboot: false, gaming: false, one_click: false, ops, min_build: 0, max_build: 0,
    }
}

fn tmp_state(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("nitrite-tweaks-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    dir.join("etat.json")
}

#[test]
fn embedded_catalog_loads_and_is_valid() {
    let all = catalog().as_ref().expect("catalogue valide");
    assert!(all.len() > 500, "{} réglages", all.len());
    assert!(all.iter().any(|t| t.id == "tele.niveau-diagnostic"));
    // minBuild écrit « MinBuild » dans certains fichiers : doit être lu quand même.
    assert!(all.iter().any(|t| t.min_build > 0));
    assert!(all.iter().any(|t| t.one_click));
}

#[test]
fn no_catalog_command_writes_markers_on_the_client_pc() {
    assert_eq!(
        relocate_markers("$mk=\"$env:ProgramData\\ForgeOpti\\appx\\x.was\"; Test-Path \"$env:PROGRAMDATA\\forgeopti\\feat\""),
        "$mk=\"$env:NITRITE_DATA\\marqueurs\\appx\\x.was\"; Test-Path \"$env:NITRITE_DATA\\marqueurs\\feat\""
    );
    for t in catalog().as_ref().unwrap() {
        for op in &t.ops {
            if let Op::Cmd { apply, revert } = op {
                for s in [apply, revert] {
                    let l = s.to_lowercase();
                    assert!(!l.contains("programdata\\forgeopti") && !l.contains("programdata\\nitrite"), "{} écrit encore sous ProgramData", t.id);
                }
            }
        }
    }
}

#[test]
fn presets_never_contain_protected_or_advanced() {
    let all = catalog().as_ref().unwrap();
    for name in ["oneclick", "gaming", "bureautique", "hybride", "confidentialite"] {
        let sel = preset(name, all);
        assert!(!sel.is_empty(), "{name} vide");
        for t in sel {
            assert!(!is_protected(t), "{name} contient le réglage protégé {}", t.id);
            assert!(t.risk != Risk::Avance, "{name} contient le réglage avancé {}", t.id);
        }
    }
    assert!(preset("inconnu", all).is_empty());
    assert!(all.iter().any(is_protected));
}

#[test]
fn vital_service_is_matched_as_whole_word() {
    let t = tweak("x", vec![reg("SYSTEM\\CurrentControlSet\\Services\\Spooler", "Start", 4)]);
    assert!(is_protected(&t));
    let t = tweak("x", vec![reg("SYSTEM\\CurrentControlSet\\Services\\SpoolerX", "Start", 4)]);
    assert!(!is_protected(&t));
    let t = tweak("x", vec![Op::Cmd { apply: "Stop-Service wuauserv".into(), revert: "x".into() }]);
    assert!(is_protected(&t));
}

#[test]
fn apply_then_revert_restores_exact_original() {
    let fake = Fake::default();
    // Une valeur existante d'un autre type, une absente.
    let orig = RawValue { vtype: REG_BINARY, bytes: vec![1, 2, 3] };
    fake.reg.borrow_mut().insert(k("HKLM", "A", "x"), orig.clone());
    let t = tweak("t1", vec![reg("A", "x", 0), reg("A", "y", 1)]);
    let mut e = Engine::open(&fake, &tmp_state("exact"));
    e.apply(&t).unwrap();
    assert!(e.is_applied("t1"));
    assert_eq!(fake.reg.borrow()[&k("HKLM", "A", "x")], dword(0));
    assert_eq!(fake.reg.borrow()[&k("HKLM", "A", "y")], dword(1));
    assert_eq!(e.reg_in_place(&t), Some(true));
    e.revert(&t).unwrap();
    assert!(!e.is_applied("t1"));
    assert_eq!(fake.reg.borrow()[&k("HKLM", "A", "x")], orig);
    assert!(!fake.reg.borrow().contains_key(&k("HKLM", "A", "y")), "valeur absente à l'origine : supprimée");
    assert!(e.state().origins.is_empty() && e.state().claims.is_empty());
}

#[test]
fn shared_location_restored_only_when_last_claim_released() {
    let fake = Fake::default();
    fake.reg.borrow_mut().insert(k("HKLM", "A", "x"), dword(7));
    let t1 = tweak("t1", vec![reg("A", "x", 0)]);
    let t2 = tweak("t2", vec![reg("A", "x", 0)]);
    let mut e = Engine::open(&fake, &tmp_state("shared"));
    e.apply(&t1).unwrap();
    e.apply(&t2).unwrap();
    e.revert(&t1).unwrap();
    assert_eq!(fake.reg.borrow()[&k("HKLM", "A", "x")], dword(0), "t2 réclame encore la valeur");
    e.revert(&t2).unwrap();
    assert_eq!(fake.reg.borrow()[&k("HKLM", "A", "x")], dword(7), "origine d'avant t1, pas la valeur de t1");
}

#[test]
fn failure_midway_rolls_back_everything() {
    let fake = Fake::default();
    fake.reg.borrow_mut().insert(k("HKLM", "A", "x"), dword(5));
    fake.deny.borrow_mut().push(k("HKLM", "A", "z"));
    let t = tweak("t1", vec![reg("A", "x", 0), reg("A", "z", 1), reg("A", "w", 1)]);
    let mut e = Engine::open(&fake, &tmp_state("rollback"));
    let err = e.apply(&t).unwrap_err();
    assert!(err.contains("Accès refusé"), "{err}");
    assert!(!e.is_applied("t1"));
    assert_eq!(fake.reg.borrow()[&k("HKLM", "A", "x")], dword(5));
    assert!(!fake.reg.borrow().contains_key(&k("HKLM", "A", "w")));
    assert!(e.state().origins.is_empty() && e.state().claims.is_empty());
}

#[test]
fn write_without_effect_is_a_failure() {
    let fake = Fake::default();
    fake.reg.borrow_mut().insert(k("HKLM", "A", "x"), dword(5));
    fake.ignore.borrow_mut().push(k("HKLM", "A", "x"));
    let t = tweak("t1", vec![reg("A", "x", 0)]);
    let mut e = Engine::open(&fake, &tmp_state("noeffect"));
    let err = e.apply(&t).unwrap_err();
    assert!(err.contains("relue"), "{err}");
    assert!(!e.is_applied("t1"));
}

#[test]
fn boot_and_system_drivers_are_refused_before_any_write() {
    let fake = Fake::default();
    let svc = "SYSTEM\\CurrentControlSet\\Services\\rdyboost";
    fake.reg.borrow_mut().insert(k("HKLM", svc, "Start"), dword(0));
    let t = tweak("t1", vec![reg("A", "x", 1), reg(svc, "Start", 4)]);
    let mut e = Engine::open(&fake, &tmp_state("boot"));
    let err = e.apply(&t).unwrap_err();
    assert!(err.contains("pilote de démarrage"), "{err}");
    assert!(!fake.reg.borrow().contains_key(&k("HKLM", "A", "x")), "rien n'a été écrit");
    assert_eq!(fake.reg.borrow()[&k("HKLM", svc, "Start")], dword(0));
    // Un service ordinaire (Start = 2) reste modifiable.
    let svc2 = "SYSTEM\\CurrentControlSet\\Services\\DiagTrack";
    fake.reg.borrow_mut().insert(k("HKLM", svc2, "Start"), dword(2));
    e.apply(&tweak("t2", vec![reg(svc2, "Start", 4)])).unwrap();
}

#[test]
fn tasks_are_restored_to_their_original_state() {
    let fake = Fake::default();
    fake.tasks.borrow_mut().insert("\\M\\actif".into(), "Ready".into());
    fake.tasks.borrow_mut().insert("\\M\\deja".into(), "Disabled".into());
    let t = tweak("t1", vec![
        Op::Task { path: "\\M\\actif".into() },
        Op::Task { path: "\\M\\deja".into() },
        Op::Task { path: "\\M\\absente".into() },
    ]);
    let mut e = Engine::open(&fake, &tmp_state("tasks"));
    e.apply(&t).unwrap();
    assert_eq!(fake.tasks.borrow()["\\M\\actif"], "Disabled");
    assert!(!fake.tasks.borrow().contains_key("\\M\\absente"));
    e.revert(&t).unwrap();
    assert_eq!(fake.tasks.borrow()["\\M\\actif"], "Ready");
    assert_eq!(fake.tasks.borrow()["\\M\\deja"], "Disabled", "déjà désactivée avant : laissée ainsi");
}

#[test]
fn failed_revert_command_keeps_tweak_applied() {
    let fake = Fake::default();
    fake.fail_ps.borrow_mut().push("defaire".into());
    let t = tweak("t1", vec![reg("A", "x", 1), Op::Cmd { apply: "faire".into(), revert: "defaire".into() }]);
    let mut e = Engine::open(&fake, &tmp_state("cmd"));
    e.apply(&t).unwrap();
    assert!(e.revert(&t).is_err());
    assert!(e.is_applied("t1"), "reste appliqué pour pouvoir réessayer");
    fake.fail_ps.borrow_mut().clear();
    e.revert(&t).unwrap();
    assert!(!e.is_applied("t1"));
    assert_eq!(*fake.ran.borrow(), vec!["faire", "defaire", "defaire"]);
}

#[test]
fn state_survives_reopen_and_corrupt_file_is_set_aside() {
    let fake = Fake::default();
    fake.reg.borrow_mut().insert(k("HKLM", "A", "x"), dword(9));
    let file = tmp_state("reopen");
    let t = tweak("t1", vec![reg("A", "x", 0)]);
    {
        let mut e = Engine::open(&fake, &file);
        e.apply(&t).unwrap();
    }
    // Nouvelle session (autre lancement de NiTriTe) : l'annulation marche encore.
    let mut e = Engine::open(&fake, &file);
    assert!(e.is_applied("t1"));
    e.revert(&t).unwrap();
    assert_eq!(fake.reg.borrow()[&k("HKLM", "A", "x")], dword(9));

    std::fs::write(&file, "{pas du json").unwrap();
    let _ = std::fs::remove_file(format!("{}.bak", file.display()));
    let e = Engine::open(&fake, &file);
    assert!(e.applied_ids().is_empty());
    let kept = std::fs::read_dir(file.parent().unwrap()).unwrap()
        .filter_map(|d| d.ok()).any(|d| d.file_name().to_string_lossy().contains("corrompu"));
    assert!(kept, "le fichier illisible est mis de côté, pas écrasé");
}

#[test]
fn catalog_values_convert_to_raw() {
    assert_eq!(RawValue::from_catalog("DWord", &serde_json::json!(4294967295u64)).unwrap().bytes, vec![255; 4]);
    assert_eq!(RawValue::from_catalog("DWord", &serde_json::json!(-1)).unwrap().bytes, vec![255; 4]);
    let s = RawValue::from_catalog("String", &serde_json::json!("ab")).unwrap();
    assert_eq!(s.bytes, vec![b'a', 0, b'b', 0, 0, 0]);
    // Une chaîne sans zéro final (écrite par un autre outil) est la même valeur.
    assert!(s.same_as(&RawValue { vtype: REG_SZ, bytes: vec![b'a', 0, b'b', 0] }));
    assert!(RawValue::from_catalog("Binary", &serde_json::json!("00")).is_err());
    assert_eq!(dword(38).display(), "38");
}
