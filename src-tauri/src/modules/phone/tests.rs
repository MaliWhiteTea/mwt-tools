use std::fs;
use std::path::Path;
use std::sync::atomic::Ordering::SeqCst;
use std::time::Instant;

use mwt_link::files::{check_name, mtime_of, slashed};
use mwt_link::{Halves, OnConflict, Outcome};

use super::copy::{CANCELLED, Control, Direction, Op, Progress};
use super::plan::{Item, make_plan};
use super::storage::*;
use crate::adb::{self, quote};

fn item(rel: &str, is_dir: bool) -> Item {
    Item { src: format!("/x/{rel}"), rel: rel.into(), is_dir, size: 1, mtime: 0 }
}

#[test]
fn only_shared_storage_is_reachable() {
    for ok in ["/sdcard/a", "/sdcard/DCIM/it's.jpg", "/storage/1A2B-3C4D/x"] {
        assert!(check_item(ok).is_ok(), "{ok}");
    }
    for bad in [
        "/", "/sdcard", "/sdcard/", "/sdcard/..", "/sdcard/a/../..", "/sdcard//a", "/sdcardx/a", "/data/a",
        "/storage", "/storage/", "/storage/1A2B-3C4D", "/storage/emulated/0/a", "/storage/../data/a", "relative",
    ] {
        assert!(check_item(bad).is_err(), "{bad}");
    }
    for bad in ["", " ", ".", "..", "a/b", "a\nb"] {
        assert!(check_name(bad).is_err(), "{bad:?}");
    }
}

#[test]
fn stat_output_is_parsed_strictly() {
    let got = parse_stats("81b0 5000000000 1798037662 ./şöyle  böyle.txt/\n45f8 1 2 ./d/\n".as_bytes()).unwrap();
    assert_eq!(got[0].path, "./şöyle  böyle.txt");
    assert_eq!(got[0].size, 5_000_000_000);
    assert_eq!(got[1].mode & S_IFMT, S_IFDIR);
    assert!(parse_stats(b"").unwrap().is_empty());
    assert!(parse_stats(b"broken/\n").is_err());
}

#[test]
fn plan_follows_the_conflict_policy() {
    let kinds = |paths: &[String]| {
        Ok(paths
            .iter()
            .map(|p| match p.as_str() {
                "/d/a.jpg" | "/d/a (2).jpg" => Kind::File,
                "/d/dir" => Kind::Dir,
                _ => Kind::Missing,
            })
            .collect())
    };
    let items = || vec![item("a.jpg", false), item("dir", true), item("dir/b", false), item("new", true)];
    let plan = |p| make_plan(items(), "/d", p, &kinds).unwrap();

    assert_eq!(plan(OnConflict::Ask).conflicts, ["a.jpg"]);
    assert_eq!(plan(OnConflict::Ask).dirs, ["/d/new"]);
    let skip = plan(OnConflict::Skip);
    assert_eq!((skip.skipped, skip.jobs.len()), (1, 1));
    assert!(plan(OnConflict::Overwrite).jobs[0].replaces);
    let both = plan(OnConflict::KeepBoth);
    assert!(both.jobs.iter().any(|j| j.target == "/d/a (3).jpg" && !j.replaces));

    // Names that differ only in case must not overwrite each other.
    let twins = make_plan(vec![item("x.txt", false), item("X.txt", false)], "/", OnConflict::Overwrite, &kinds).unwrap();
    assert_eq!(twins.jobs[0].target, "/x.txt");
    assert_eq!(twins.jobs[1].target, "/X (2).txt");
}

#[test]
fn long_argument_lists_are_split() {
    let paths: Vec<String> = (0..2000).map(|i| format!("/sdcard/DCIM/Camera/IMG_{i}.jpg")).collect();
    let groups = quoted(&paths);
    assert!(groups.len() > 1);
    assert!(groups.iter().all(|g| g.len() <= MAX_SCRIPT));
    assert_eq!(groups.iter().map(|g| g.split(' ').count()).sum::<usize>(), 2000);
}

/// Also starts the adb server when none is running, which must not hang.
#[test]
#[ignore = "needs adb"]
fn adb_answers() {
    adb::devices().unwrap();
}

/// Full round trip on a real phone, or on `tests/fake_phone.py`. Only touches a folder it creates itself.
/// Run with: MWT_TEST_PHONE=<serial> cargo test real_phone -- --ignored --nocapture
#[test]
#[ignore = "needs a connected phone"]
fn real_phone_round_trip() {
    let serial = std::env::var("MWT_TEST_PHONE").expect("set MWT_TEST_PHONE to the phone's serial");
    let device = adb::devices().unwrap().into_iter().find(|d| d.serial == serial).expect("phone is connected");
    assert_eq!(device.state, adb::DeviceState::Ready);
    let name = format!("mwt-tools-deneme-{}", std::process::id());
    make_dir(&serial, "/sdcard", &name).unwrap();
    let remote = format!("/sdcard/{name}");
    let local = std::env::temp_dir().join(&name);
    let result = std::panic::catch_unwind(|| round_trip(&serial, &remote, &local));
    adb::shell(&serial, &format!("rm -rf -- {}", quote(&remote))).unwrap();
    let _ = fs::remove_dir_all(&local);
    result.unwrap();
}

fn round_trip(serial: &str, remote: &str, local: &Path) {
    let src = local.join("kaynak");
    fs::create_dir_all(src.join("boş klasör")).unwrap();
    fs::create_dir_all(src.join("it's $(x)")).unwrap();
    fs::write(src.join("it's $(x)/şöyle, böyle.txt"), "merhaba").unwrap();
    fs::write(src.join("bos.txt"), "").unwrap();
    let big: Vec<u8> = (0..60_000_000u32).map(|i| (i.wrapping_mul(2_654_435_761) >> 24) as u8).collect();
    fs::write(src.join("büyük.bin"), &big).unwrap();
    let s = |p: &Path| slashed(p).unwrap();
    let halves = Halves::open(local.join("half-files"));

    let control = Control::default();
    let emit = |_: Progress| {};
    let op = Op { serial, control: &control, halves: &halves, emit: &emit };
    let done = |r: Result<Outcome, String>| match r.unwrap() {
        Outcome::Done { copied, skipped, errors } => {
            assert!(errors.is_empty(), "{errors:?}");
            (copied, skipped)
        }
        other => panic!("{other:?}"),
    };

    // Computer -> phone
    let t = Instant::now();
    assert_eq!(done(op.transfer(Direction::ToPhone, &[s(&src)], remote, OnConflict::Ask)), (3, 0));
    println!("60 MB to the phone: {:?}", t.elapsed());
    let on_phone = format!("{remote}/kaynak");
    let list = list_phone(serial, &on_phone).unwrap();
    assert_eq!(list.len(), 4);
    let sent = list.iter().find(|e| e.name == "büyük.bin").unwrap();
    assert_eq!(sent.size, 60_000_000);
    assert_eq!(sent.mtime, mtime_of(&fs::metadata(src.join("büyük.bin")).unwrap()));

    // Same again: must ask, then honour the answer
    let again = |p| op.transfer(Direction::ToPhone, &[s(&src)], remote, p);
    assert!(matches!(again(OnConflict::Ask).unwrap(), Outcome::Conflicts { count: 3, .. }));
    assert_eq!(done(again(OnConflict::Skip)), (0, 3));
    assert_eq!(done(again(OnConflict::Overwrite)), (3, 0));
    assert_eq!(done(again(OnConflict::KeepBoth)), (3, 0));
    assert_eq!(list_phone(serial, &on_phone).unwrap().len(), 6);

    // Phone -> computer
    let back = local.join("geri");
    fs::create_dir_all(&back).unwrap();
    let t = Instant::now();
    assert_eq!(done(op.transfer(Direction::ToPc, &[on_phone.clone()], &s(&back), OnConflict::Ask)), (6, 0));
    println!("120 MB to the computer: {:?}", t.elapsed());
    let got = back.join("kaynak");
    assert!(got.join("boş klasör").is_dir());
    assert_eq!(fs::read(got.join("it's $(x)/şöyle, böyle.txt")).unwrap(), b"merhaba");
    assert!(fs::read(got.join("büyük.bin")).unwrap() == big);
    assert!(fs::read(got.join("büyük (2).bin")).unwrap() == big);

    // A file that shows up during the copy is not replaced.
    let race = local.join("yarış");
    fs::create_dir_all(&race).unwrap();
    let appear = |p: Progress| {
        if p.phase == "copy" && !race.join("büyük.bin").exists() {
            fs::write(race.join("büyük.bin"), "başkasının").unwrap();
        }
    };
    let op_race = Op { serial, control: &control, halves: &halves, emit: &appear };
    assert_eq!(done(op_race.transfer(Direction::ToPc, &[format!("{on_phone}/büyük.bin")], &s(&race), OnConflict::Ask)), (1, 0));
    assert_eq!(fs::read(race.join("büyük.bin")).unwrap(), "başkasının".as_bytes());
    assert!(fs::read(race.join("büyük (2).bin")).unwrap() == big);

    // Cancelling leaves neither a half file nor a temporary one
    let cancel_after = |dir, sources: &[String], dest: &str| {
        let stop = |p: Progress| {
            if p.phase == "copy" && p.done_bytes > 5_000_000 {
                control.cancel();
            }
        };
        let r = Op { serial, control: &control, halves: &halves, emit: &stop }.transfer(dir, sources, dest, OnConflict::Ask);
        control.cancel.store(false, SeqCst);
        assert_eq!(r.unwrap_err(), CANCELLED);
    };
    let (empty, remote_empty) = (local.join("iptal"), format!("{remote}/iptal"));
    fs::create_dir_all(&empty).unwrap();
    make_dir(serial, remote, "iptal").unwrap();
    cancel_after(Direction::ToPc, &[format!("{on_phone}/büyük.bin")], &s(&empty));
    assert_eq!(fs::read_dir(&empty).unwrap().count(), 0);
    cancel_after(Direction::ToPhone, &[s(&src.join("büyük.bin"))], &remote_empty);
    assert_eq!(list_phone(serial, &remote_empty).unwrap().len(), 0);

    // Names
    assert!(make_dir(serial, remote, "IPTAL").is_err());
    rename(serial, &remote_empty, "İptal 2").unwrap();
    make_dir(serial, remote, "abc").unwrap();
    rename(serial, &format!("{remote}/abc"), "ABC").unwrap();
    assert!(rename(serial, &format!("{remote}/ABC"), "kaynak").is_err());
    let mut names: Vec<_> = list_phone(serial, remote).unwrap().into_iter().map(|e| e.name).collect();
    names.sort();
    assert_eq!(names, ["ABC", "kaynak", "İptal 2"]);

    // Delete: nothing goes away unless the backup is complete
    let targets = [on_phone.clone(), format!("{remote}/ABC")];
    let backup = Path::new(&s(local)).join("yedekler/yedek-1");
    fs::create_dir_all(&backup).unwrap();
    assert!(op.delete(&targets, Some(&backup)).unwrap_err().contains("hiçbir şey silinmedi"));
    let stop = |p: Progress| if p.phase == "copy" { control.cancel() };
    let r = Op { serial, control: &control, halves: &halves, emit: &stop }.delete(&targets, Some(&local.join("yedekler/yedek-2")));
    control.cancel.store(false, SeqCst);
    assert!(r.unwrap_err().contains("hiçbir şey silinmedi"));
    assert!(!local.join("yedekler/yedek-2").exists());
    assert_eq!(list_phone(serial, &on_phone).unwrap().len(), 6);

    let backup = local.join("yedekler/yedek-3");
    op.delete(&targets, Some(&backup)).unwrap();
    assert_eq!(list_phone(serial, remote).unwrap().len(), 1);
    assert!(fs::read(backup.join("kaynak/büyük.bin")).unwrap() == big);
    assert!(backup.join("ABC").is_dir());

    op.delete(&[format!("{remote}/İptal 2")], None).unwrap();
    assert!(list_phone(serial, remote).unwrap().is_empty());
}
