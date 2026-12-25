use super::*;
use AxisSource::*;

struct Mock {
    current: [u8; 64],
    read_count: usize,
    sent: Vec<Vec<u8>>,
    fail_at: Option<usize>,
    fail_read: Option<usize>,
    disconnected: bool,
}

fn report(plan: &CurvePlan) -> [u8; 64] {
    let Some(Transfer::ControlFeature(metadata)) = plan.transfers().last() else {
        panic!()
    };
    let mut data = [0; 64];
    data[..5].copy_from_slice(&[255, 11, 2, 0, metadata[3]]);
    data[5..20].copy_from_slice(&metadata[4..19]);
    data
}

impl Transport for Mock {
    fn wait(&self, _ms: u64) {}
    fn read(&mut self, _: Axis) -> Result<[u8; 64], String> {
        self.read_count += 1;
        if self.fail_read == Some(self.read_count) {
            return Err("read timeout".into());
        }
        Ok(self.current)
    }
    fn send(&mut self, item: Transfer<'_>) -> Result<(), String> {
        if self.disconnected || self.fail_at == Some(self.sent.len()) {
            self.fail_at = None;
            return Err("USB interrupted".into());
        }
        match item {
            Transfer::ControlFeature(f) => {
                assert_eq!(f[0], 11);
                assert!(matches!(f[1], 1 | 3 | 4));
                if f[1] == 1 {
                    self.current[5..20].copy_from_slice(&f[4..19]);
                }
                self.sent.push(f.to_vec())
            }
            Transfer::BulkOut(b) => self.sent.push(b.to_vec()),
        }
        Ok(())
    }
}

fn fixture(source: AxisSource) -> (Mock, Settings, Settings) {
    let old = Settings {
        deadband: 0.,
        curvature: 0.,
        x_saturation: 100.,
        y_saturation: 100.,
        curve: if Axis::new(source).unwrap().stick {
            "SCurve"
        } else {
            "JCurve"
        }
        .into(),
        center: if source == StickX { 34125 } else { 0 },
    };
    let draft = Settings {
        deadband: 6.,
        curvature: -12.4,
        x_saturation: 94.5,
        y_saturation: 87.8,
        ..old.clone()
    };
    let current = report(&CurvePlan::new(source, &old).unwrap());
    (
        Mock {
            current,
            read_count: 0,
            sent: vec![],
            fail_at: None,
            fail_read: None,
            disconnected: false,
        },
        old,
        draft,
    )
}

fn folder() -> PathBuf {
    let id = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    std::env::temp_dir().join(format!("rhino-test-{}-{id}", std::process::id()))
}

#[test]
fn sends_exact_plans_and_recovers_saved_drafts_for_nine_axes() {
    for source in AxisSource::ALL {
        if Axis::new(source).is_err() {
            continue;
        }
        let (mut link, old, draft) = fixture(source);
        let root = folder();
        let initial = link.current;
        let (after, path) = update(&mut link, source, &initial, &draft, &root).unwrap();
        assert_eq!(link.read_count, 4);
        let plan = CurvePlan::new(source, &draft).unwrap();
        assert_eq!(after, report(&plan));
        assert_eq!(link.sent.len(), plan.table().len() / 64 + 3);
        assert_eq!(link.sent[0][1], 3);
        assert_eq!(link.sent[1..link.sent.len() - 2].concat(), plan.table());
        assert_eq!(link.sent[link.sent.len() - 2][1], 4);
        assert_eq!(link.sent.last().unwrap()[1], 1);
        assert_eq!(previous(&root, source).unwrap(), old);
        assert_eq!(fs::read(path.join("report.bin")).unwrap(), initial);
        fs::write(path.join("table.bin"), [0; 64]).unwrap();
        assert!(previous(&root, source).is_err());
        fs::remove_dir_all(root).unwrap();
    }
}

#[test]
fn refuses_stale_invalid_unchanged_and_unbacked_writes() {
    let (mut link, old, draft) = fixture(AuxZ);
    let root = folder();
    let initial = link.current;
    let mut stale = initial;
    stale[14] = 10;
    assert!(update(&mut link, AuxZ, &stale, &draft, &root).is_err());
    assert!(update(&mut link, AuxZ, &initial, &old, &root).is_err());
    let invalid = Settings {
        deadband: 95.,
        ..draft.clone()
    };
    assert!(update(&mut link, AuxZ, &initial, &invalid, &root).is_err());
    let reversed = Settings {
        curve: "SCurve".into(),
        y_saturation: 30.,
        ..draft.clone()
    };
    assert!(update(&mut link, AuxZ, &initial, &reversed, &root).is_err());
    assert!(!root.exists());
    fs::File::create_new(&root).unwrap();
    assert!(update(&mut link, AuxZ, &initial, &draft, &root)
        .unwrap_err()
        .contains("Backup failed"));
    assert!(link.sent.is_empty());
    fs::remove_file(root).unwrap();
}

#[test]
fn restores_on_short_transfer_or_either_failed_verification() {
    for (fail_at, fail_read) in [
        (Some(2), None),
        (Some(6), None),
        (None, Some(3)),
        (None, Some(4)),
    ] {
        let (mut link, old, draft) = fixture(AuxZ);
        let root = folder();
        let initial = link.current;
        link.fail_at = fail_at;
        link.fail_read = fail_read;
        let error = update(&mut link, AuxZ, &initial, &draft, &root).unwrap_err();
        assert!(error.contains("restored and verified"));
        assert_eq!(link.current, initial);
        let end = link.sent.len();
        assert_eq!(
            link.sent[end - 6..end - 2].concat(),
            CurvePlan::new(AuxZ, &old).unwrap().table()
        );
        fs::remove_dir_all(root).unwrap();
    }
}

#[test]
fn disconnect_reports_uncertain_state_and_keeps_backup() {
    let (mut link, old, draft) = fixture(AuxZ);
    let root = folder();
    let initial = link.current;
    link.disconnected = true;
    let error = update(&mut link, AuxZ, &initial, &draft, &root).unwrap_err();
    assert!(error.contains("Restore unverified"));
    assert_eq!(previous(&root, AuxZ).unwrap(), old);
    fs::remove_dir_all(root).unwrap();
}
