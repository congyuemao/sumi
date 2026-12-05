//! The performance guard: compare two sets of `--json` results (the previous
//! release and the current code, measured on the same machine one after the
//! other) and fail when a case became much slower. Also the machine-load
//! check every measurement starts with.

use std::collections::BTreeMap;

/// `--compare <old.json[,old2.json...]> <new.json[,new2.json...]>
/// [--limit 2] [--floor-ms 2]`: for every case measured on both sides,
/// the smallest sample of each side; a case fails when the new time is more
/// than `limit` times the old one and also at least `floor-ms` slower (very
/// short cases jitter by more than their own length on shared machines).
/// Returns the process exit code: 0 passed, 1 a case failed, 2 bad input.
pub(super) fn compare(args: &[String]) -> i32 {
    let mut limit = 2.0;
    let mut floor_ms = 2.0;
    let mut files = Vec::new();
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            flag @ ("--limit" | "--floor-ms") => {
                i += 1;
                let Some(value) = args.get(i).and_then(|v| v.parse::<f64>().ok()) else {
                    eprintln!("{flag} needs a number");
                    return 2;
                };
                if flag == "--limit" {
                    limit = value
                } else {
                    floor_ms = value
                }
            }
            path => files.push(path.to_owned()),
        }
        i += 1;
    }
    let [old, new] = files.as_slice() else {
        eprintln!(
            "sumi-bench --compare <old.json[,...]> <new.json[,...]> [--limit 2] [--floor-ms 2]"
        );
        return 2;
    };
    let (old, new) = match (load_all(old), load_all(new)) {
        (Ok(o), Ok(n)) => (o, n),
        (Err(e), _) | (_, Err(e)) => {
            eprintln!("{e}");
            return 2;
        }
    };
    let report = Report::new(&old, &new, limit, floor_ms);
    print!("{}", report.markdown());
    if report.compared == 0 {
        eprintln!("no case was measured on both sides");
        return 2;
    }
    i32::from(!report.failed.is_empty())
}

/// Case name and parameters: the same work on both sides.
type Key = (String, String);

/// The smallest sample of every case over the comma-separated files.
fn load_all(list: &str) -> Result<BTreeMap<Key, f64>, String> {
    let mut best = BTreeMap::new();
    for path in list.split(',').filter(|p| !p.is_empty()) {
        let text = std::fs::read_to_string(path).map_err(|e| format!("{path}: {e}"))?;
        for (key, ms) in parse(&text).map_err(|e| format!("{path}: {e}"))? {
            best.entry(key)
                .and_modify(|b: &mut f64| *b = b.min(ms))
                .or_insert(ms);
        }
    }
    Ok(best)
}

fn parse(text: &str) -> Result<Vec<(Key, f64)>, String> {
    let json: serde_json::Value = serde_json::from_str(text).map_err(|e| e.to_string())?;
    if let Some(busy) = json["cpu_busy_percent"].as_f64()
        && busy > BUSY_PERCENT
    {
        eprintln!("warning: the machine was {busy:.0}% busy during one of the runs");
    }
    let results = json["results"]
        .as_array()
        .ok_or("no \"results\" list (not a sumi-bench --json file)")?;
    Ok(results
        .iter()
        .filter_map(|r| {
            let case = r["case"].as_str()?;
            let params = r["parameters"].as_str()?;
            let min = r["samples_ms"]
                .as_array()
                .and_then(|s| s.iter().filter_map(|v| v.as_f64()).reduce(f64::min))
                .or_else(|| r["min_ms"].as_f64())?;
            Some(((case.to_owned(), params.to_owned()), min))
        })
        .collect())
}

struct Report {
    rows: Vec<(Key, f64, f64)>,
    failed: Vec<Key>,
    compared: usize,
    only_old: usize,
    only_new: usize,
    limit: f64,
    floor_ms: f64,
}

impl Report {
    fn new(old: &BTreeMap<Key, f64>, new: &BTreeMap<Key, f64>, limit: f64, floor_ms: f64) -> Self {
        let mut rows: Vec<_> = old
            .iter()
            .filter_map(|(k, &o)| new.get(k).map(|&n| (k.clone(), o, n)))
            .collect();
        rows.sort_by(|a, b| ratio(b.1, b.2).total_cmp(&ratio(a.1, a.2)));
        let failed = rows
            .iter()
            .filter(|(_, o, n)| *n > o * limit && n - o >= floor_ms)
            .map(|(k, _, _)| k.clone())
            .collect();
        Report {
            compared: rows.len(),
            only_old: old.keys().filter(|k| !new.contains_key(*k)).count(),
            only_new: new.keys().filter(|k| !old.contains_key(*k)).count(),
            rows,
            failed,
            limit,
            floor_ms,
        }
    }

    fn markdown(&self) -> String {
        let mut out = String::from(
            "| case | parameters | old ms | new ms | new/old |\n|---|---|---:|---:|---:|\n",
        );
        for ((case, params), o, n) in &self.rows {
            let mark = if self.failed.contains(&(case.clone(), params.clone())) {
                " **SLOWER**"
            } else {
                ""
            };
            out += &format!(
                "| {case} | {params} | {o:.3} | {n:.3} | {:.2}{mark} |\n",
                ratio(*o, *n)
            );
        }
        out += &format!(
            "\n{} cases compared, {} only in the old results, {} only in the new ones.\n",
            self.compared, self.only_old, self.only_new
        );
        out += &if self.failed.is_empty() {
            format!(
                "Passed: no case is more than {}x slower (and {} ms slower).\n",
                self.limit, self.floor_ms
            )
        } else {
            format!(
                "FAILED: {} cases are more than {}x slower.\n",
                self.failed.len(),
                self.limit
            )
        };
        out
    }
}

fn ratio(old: f64, new: f64) -> f64 {
    if old > 0.0 { new / old } else { f64::INFINITY }
}

/// Above this share of the CPU in use by other programs, timings are
/// unreliable.
pub(super) const BUSY_PERCENT: f64 = 20.0;

/// How busy the whole machine is over half a second, in percent; `None`
/// where this is not measured.
pub(super) fn cpu_busy_percent() -> Option<f64> {
    imp::busy()
}

#[cfg(windows)]
mod imp {
    #[repr(C)]
    #[derive(Default)]
    struct FileTime {
        low: u32,
        high: u32,
    }
    impl FileTime {
        fn ticks(&self) -> u64 {
            (u64::from(self.high) << 32) | u64::from(self.low)
        }
    }
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetSystemTimes(idle: *mut FileTime, kernel: *mut FileTime, user: *mut FileTime) -> i32;
    }

    fn times() -> Option<(u64, u64)> {
        let (mut idle, mut kernel, mut user) = Default::default();
        // SAFETY: three valid out-pointers to FILETIME-shaped structs.
        let ok = unsafe { GetSystemTimes(&mut idle, &mut kernel, &mut user) } != 0;
        // kernel time includes idle time
        ok.then(|| (idle.ticks(), kernel.ticks() + user.ticks()))
    }

    pub(super) fn busy() -> Option<f64> {
        let (idle0, total0) = times()?;
        std::thread::sleep(std::time::Duration::from_millis(500));
        let (idle1, total1) = times()?;
        let total = total1.checked_sub(total0)?;
        let idle = idle1.checked_sub(idle0)?;
        (total > 0).then(|| 100.0 * (1.0 - idle as f64 / total as f64))
    }
}

#[cfg(not(windows))]
mod imp {
    pub(super) fn busy() -> Option<f64> {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn results(rows: &[(&str, &[f64])]) -> String {
        let rows: Vec<String> = rows
            .iter()
            .map(|(case, samples)| {
                format!(
                    "{{\"case\":\"{case}\",\"parameters\":\"p\",\"min_ms\":0,\"samples_ms\":{samples:?}}}"
                )
            })
            .collect();
        format!("{{\"quick\":true,\"results\":[{}]}}", rows.join(","))
    }

    fn map(text: &str) -> BTreeMap<Key, f64> {
        parse(text).unwrap().into_iter().collect()
    }

    #[test]
    fn a_case_twice_as_slow_fails() {
        let old = map(&results(&[
            ("a", &[10.0, 11.0]),
            ("b", &[10.0]),
            ("tiny", &[0.1]),
        ]));
        let new = map(&results(&[
            ("a", &[21.0, 25.0]),
            ("b", &[19.0]),
            ("tiny", &[0.5]),
            ("c", &[1.0]),
        ]));
        let r = Report::new(&old, &new, 2.0, 2.0);
        // `tiny` is 5x slower but only 0.4 ms: within the jitter floor
        assert_eq!(r.failed, vec![("a".to_owned(), "p".to_owned())]);
        assert_eq!((r.compared, r.only_old, r.only_new), (3, 0, 1));
        assert!(r.markdown().contains("FAILED: 1 cases"));
        let same = Report::new(&old, &old, 2.0, 2.0);
        assert!(same.failed.is_empty() && same.markdown().contains("Passed"));
    }

    #[test]
    fn several_runs_keep_the_fastest_sample() {
        let dir = std::env::temp_dir().join(format!("sumi-guard-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let one = dir.join("one.json");
        let two = dir.join("two.json");
        std::fs::write(&one, results(&[("a", &[30.0])])).unwrap();
        std::fs::write(&two, results(&[("a", &[12.0, 40.0])])).unwrap();
        let list = format!("{},{}", one.display(), two.display());
        let best = load_all(&list).unwrap();
        assert_eq!(best[&("a".to_owned(), "p".to_owned())], 12.0);
        assert!(load_all(&dir.join("missing.json").display().to_string()).is_err());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn other_json_is_refused() {
        assert!(parse("{\"x\":1}").is_err());
        assert!(parse("not json").is_err());
    }

    #[test]
    fn machine_load_is_a_percentage() {
        if let Some(busy) = cpu_busy_percent() {
            assert!((0.0..=100.0).contains(&busy), "{busy}");
        }
    }
}
