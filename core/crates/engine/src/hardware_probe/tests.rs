use super::*;

#[test]
fn mounted_devices_keep_local_volumes_and_mark_usb() {
    // Windows stores a device path with "_??_" in place of "\??\", which is what the reference checks for.
    let usb_path = "_??_USBSTOR#Disk&Ven_SanDisk#0001#{53f56307}";
    let fixed = "\\??\\Volume{6f2b}";
    let encode = |text: &str| {
        text.encode_utf16()
            .flat_map(u16::to_le_bytes)
            .map(|b| format!("{b:02x}"))
            .collect::<String>()
    };
    let text = format!(
        "HKEY\n    \\DosDevices\\C:    REG_BINARY    {}\n    \\DosDevices\\E:    REG_BINARY    {}\n    \\DosDevices\\D:    REG_BINARY    {}\n    \\DosDevices\\F:    REG_BINARY    {}\n",
        encode(fixed),
        encode(usb_path),
        "0102030405060708090a",
        encode("_??_CDROM0_Floppy"),
    );
    assert_eq!(
        parse_mounted_devices(&text),
        vec![('C', false), ('E', true), ('D', false)]
    );
    assert!(parse_mounted_devices("ERROR: Access is denied.").is_empty());
}

#[test]
fn disk_enum_reads_bus_and_model() {
    let text = "    0    REG_SZ    SCSI\\Disk&Ven_NVMe&Prod_SAMSUNG_MZVL21T0\\4&abc\n    2    REG_SZ    USBSTOR\\Disk&Ven_SanDisk&Prod_USB_Flash_Drive\\0001\n    3    REG_SZ    IDE\\DiskX\\1\n";
    let disks = parse_disk_enum(text);
    let got: Vec<(u64, &str, &str)> = disks
        .iter()
        .map(|d| (d.index, d.bus, d.name.as_str()))
        .collect();
    assert_eq!(
        got,
        vec![
            (0, "nvme", "SAMSUNG MZVL21T0"),
            (2, "usb", "USB Flash Drive"),
            (3, "sata", "")
        ]
    );
}

#[test]
fn a_volume_is_tied_to_its_disk_only_with_one_internal_disk() {
    let disks = vec![DiskEntry {
        index: 0,
        bus: "nvme",
        name: "Micron".to_owned(),
        instance: "a".to_owned(),
    }];
    let space = |_: &str| {
        Some(Space {
            size_bytes: 10,
            free_bytes: 5,
        })
    };
    let drives = build_drives(&[('C', false), ('D', false), ('E', true)], &disks, &space);
    assert_eq!(drives[0].disk_id.as_deref(), Some("0"));
    assert_eq!(drives[0].name, "Micron");
    assert_eq!(drives[2].disk_id, None);
    assert!(same_disk(&drives[0], &drives[1]));
    assert_eq!(drives[2].role, "refuse");
}

#[test]
fn smart_app_control_reads_off_on_and_evaluation() {
    let out = |n: &str| format!("\nVerifiedAndReputablePolicyState    REG_DWORD    0x{n}\n");
    let states: Vec<&str> = ["0", "1", "2", "7"]
        .iter()
        .map(|n| parse_smart_app_control(&out(n)))
        .collect();
    assert_eq!(states, vec!["off", "on", "evaluation", "unknown"]);
    assert_eq!(parse_smart_app_control("ERROR"), "unknown");
}

#[test]
fn summary_turns_bytes_and_time_into_rates() {
    let result = summarize(Timings {
        seq_bytes: 4e9,
        seq_ms: 1000.0,
        rand_bytes: 1e9,
        rand_ms: 500.0,
        small_reads: 2000.0,
        small_ms: 400.0,
        unbuffered: true,
    });
    assert_eq!(
        result,
        BenchSummary {
            seq_mbps: 4000.0,
            expert_mbps: 2000.0,
            rand_4k_mbps: 20.5,
            rand_4k_iops: 5000.0,
            unbuffered: true
        }
    );
    let zero = summarize(Timings {
        seq_bytes: 1.0,
        seq_ms: 0.0,
        rand_bytes: 1.0,
        rand_ms: 0.0,
        small_reads: 1.0,
        small_ms: 0.0,
        unbuffered: false,
    });
    assert_eq!(zero.seq_mbps, 0.0);
}

#[test]
fn a_benchmark_expires_after_thirty_days() {
    assert!(is_fresh(Some(1000.0), 1000.0 + CACHE_MAX_AGE_MS - 1.0));
    assert!(!is_fresh(Some(1000.0), 1000.0 + CACHE_MAX_AGE_MS));
    assert!(!is_fresh(None, 5.0));
    assert!(!is_fresh(Some(f64::NAN), 5.0));
}

#[test]
fn a_missing_cache_reads_empty() {
    let dir = tempfile::tempdir().expect("temp dir");
    assert!(read_cache(&dir.path().join(CACHE_FILE)).is_empty());
}

#[test]
fn the_real_measurement_reads_a_temp_file() {
    let dir = tempfile::tempdir().expect("temp dir");
    let file = dir.path().join("bench.tmp");
    let size = 64 * 1024 * 1024;
    let cancel = CancelToken::new();
    FileBench.write_temp(&file, size, &cancel).expect("write");
    let state = std::cell::Cell::new(0.0_f64);
    let clock = std::cell::Cell::new(0.0_f64);
    let now = || {
        clock.set(clock.get() + 1.0);
        clock.get()
    };
    let random = || {
        let next = (state.get() + 0.618_033_988).fract();
        state.set(next);
        next
    };
    let progress = |_: Progress| {};
    let ctx = BenchContext {
        now: &now,
        random: &random,
        progress: &progress,
    };
    let summary = FileBench
        .measure(&file, size, &cancel, &ctx)
        .expect("measure");
    assert!(summary.seq_mbps > 0.0);
    assert!(summary.rand_4k_iops > 0.0);
    assert!(!summary.unbuffered);
}

#[test]
fn a_cancelled_write_stops_and_leaves_no_cache() {
    let dir = tempfile::tempdir().expect("temp dir");
    let file = dir.path().join("cancel.tmp");
    let cancel = CancelToken::new();
    cancel.cancel();
    let result = FileBench.write_temp(&file, BLOCK * 2, &cancel);
    assert!(matches!(result, Err(BenchError::Cancelled)));
}

#[test]
fn the_root_of_a_home_folder() {
    assert_eq!(root_of("/home/user"), "/");
    assert_eq!(root_of("C:\\Users\\me"), "C:\\");
    assert_eq!(root_of("relative"), "");
}
