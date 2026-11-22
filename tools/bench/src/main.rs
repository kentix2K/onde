//! `onde-bench` : mesure l'appli de bureau (`onde.exe`) selon le protocole `READY` / `FRAMES`
//! écrit par `crates/app-desktop/src/bench.rs` (variables `ONDE_BENCH=1`, `--bench-scroll S`).
//!
//! Pour chaque binaire :
//! 1. **Démarrage** : `--runs` lancements ; temps entre `spawn()` et la ligne `READY`
//!    (écrite par l'appli après sa première frame). Médiane / min / max.
//! 2. **Repos** : après `READY` + 2 s de stabilisation, working set privé (= colonne
//!    « Mémoire » du Gestionnaire des tâches), commit, puis CPU moyen sur `--idle-secs`.
//! 3. **Défilement** : relance avec `--bench-scroll`, lecture de la ligne `FRAMES {json}`,
//!    puis RAM après défilement et CPU au repos après défilement.
//!
//! Résultat : une ligne JSON ajoutée à `bench-results/results.jsonl` et un résumé lisible.

use std::io::{BufRead, BufReader, Write};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

#[cfg(windows)]
mod win;

struct Args {
    exe: PathBuf,
    label: String,
    rows: usize,
    runs: usize,
    idle_secs: f64,
    scroll_secs: f64,
    envs: Vec<(String, String)>,
    out: PathBuf,
}

fn parse_args() -> Result<Args, String> {
    let mut a = Args {
        exe: PathBuf::new(),
        label: String::new(),
        rows: 10_000,
        runs: 5,
        idle_secs: 10.0,
        scroll_secs: 5.0,
        envs: Vec::new(),
        out: PathBuf::from("bench-results/results.jsonl"),
    };
    let argv: Vec<String> = std::env::args().skip(1).collect();
    let mut it = argv.iter();
    while let Some(k) = it.next() {
        let mut val = || {
            it.next()
                .cloned()
                .ok_or(format!("valeur manquante pour {k}"))
        };
        match k.as_str() {
            "--exe" => a.exe = PathBuf::from(val()?),
            "--label" => a.label = val()?,
            "--rows" => a.rows = val()?.parse().map_err(|e| format!("--rows : {e}"))?,
            "--runs" => a.runs = val()?.parse().map_err(|e| format!("--runs : {e}"))?,
            "--idle-secs" => {
                a.idle_secs = val()?.parse().map_err(|e| format!("--idle-secs : {e}"))?
            }
            "--scroll-secs" => {
                a.scroll_secs = val()?.parse().map_err(|e| format!("--scroll-secs : {e}"))?
            }
            "--env" => {
                let kv = val()?;
                let (k, v) = kv.split_once('=').ok_or("--env attend CLE=VALEUR")?;
                a.envs.push((k.to_string(), v.to_string()));
            }
            "--out" => a.out = PathBuf::from(val()?),
            other => return Err(format!("argument inconnu : {other}")),
        }
    }
    if a.exe.as_os_str().is_empty() {
        return Err(
            "usage : onde-bench --exe <binaire> --label <nom> [--rows N] [--runs K] \
                    [--idle-secs S] [--scroll-secs S] [--env CLE=VAL]... [--out fichier]"
                .into(),
        );
    }
    if a.label.is_empty() {
        a.label = a
            .exe
            .file_stem()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_default();
    }
    Ok(a)
}

/// Processus mesuré + lignes de sa sortie standard, horodatées à la réception.
struct Proc {
    child: Child,
    lines: mpsc::Receiver<(Instant, String)>,
    spawned_at: Instant,
}

impl Proc {
    fn spawn(a: &Args, extra: &[String]) -> Result<Proc, String> {
        let mut cmd = Command::new(&a.exe);
        cmd.arg("--rows").arg(a.rows.to_string()).args(extra);
        cmd.stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        for (k, v) in &a.envs {
            cmd.env(k, v);
        }
        let spawned_at = Instant::now();
        let mut child = cmd
            .spawn()
            .map_err(|e| format!("lancement de {:?} : {e}", a.exe))?;
        let stdout = child.stdout.take().ok_or("stdout non capturé")?;
        let (tx, rx) = mpsc::channel();
        // Thread lecteur : lecture bloquante ligne par ligne (aucun polling).
        std::thread::spawn(move || {
            for line in BufReader::new(stdout).lines().map_while(Result::ok) {
                if tx.send((Instant::now(), line)).is_err() {
                    break;
                }
            }
        });
        Ok(Proc {
            child,
            lines: rx,
            spawned_at,
        })
    }

    /// Attend une ligne commençant par `prefix` ; renvoie (instant de réception, reste de la ligne).
    fn wait_line(&self, prefix: &str, timeout: Duration) -> Result<(Instant, String), String> {
        let deadline = Instant::now() + timeout;
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            match self.lines.recv_timeout(left) {
                Ok((t, l)) if l.starts_with(prefix) => {
                    return Ok((t, l[prefix.len()..].trim().to_string()));
                }
                Ok(_) => continue,
                Err(_) => return Err(format!("pas de ligne « {prefix} » avant {timeout:?}")),
            }
        }
    }

    fn kill(mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

#[derive(Default, Clone, Copy)]
struct Mem {
    private_ws: u64,
    commit: u64,
    ws: u64,
    peak_ws: u64,
}

#[cfg(windows)]
fn mem(p: &Proc) -> Mem {
    win::memory(&p.child)
}
#[cfg(windows)]
fn cpu_time(p: &Proc) -> Duration {
    win::cpu_time(&p.child)
}

#[cfg(not(windows))]
fn mem(_p: &Proc) -> Mem {
    Mem::default()
}
#[cfg(not(windows))]
fn cpu_time(_p: &Proc) -> Duration {
    Duration::ZERO
}

/// CPU moyen (en % d'un cœur) sur `secs` secondes. Le thread de mesure dort : aucun impact.
fn cpu_percent(p: &Proc, secs: f64) -> f64 {
    let c0 = cpu_time(p);
    let t0 = Instant::now();
    std::thread::sleep(Duration::from_secs_f64(secs));
    let c1 = cpu_time(p);
    let wall = t0.elapsed().as_secs_f64();
    (c1.saturating_sub(c0)).as_secs_f64() / wall * 100.0
}

fn mb(b: u64) -> f64 {
    b as f64 / (1024.0 * 1024.0)
}

fn mem_json(m: Mem) -> String {
    format!(
        "{{\"private_ws_mb\":{:.2},\"commit_mb\":{:.2},\"ws_mb\":{:.2},\"peak_ws_mb\":{:.2}}}",
        mb(m.private_ws),
        mb(m.commit),
        mb(m.ws),
        mb(m.peak_ws)
    )
}

fn run(a: &Args) -> Result<(), String> {
    let settle = Duration::from_secs(2);
    let startup_timeout = Duration::from_secs(30);

    // 1. Démarrage (plusieurs lancements) + repos sur le premier.
    let mut startups = Vec::new();
    let mut idle_mem = Mem::default();
    let mut idle_cpu = 0.0;
    for i in 0..a.runs.max(1) {
        let p = Proc::spawn(a, &[])?;
        let (t_ready, _) = p.wait_line("READY", startup_timeout)?;
        startups.push((t_ready - p.spawned_at).as_secs_f64() * 1000.0);
        if i == 0 {
            std::thread::sleep(settle);
            idle_mem = mem(&p);
            idle_cpu = cpu_percent(&p, a.idle_secs);
        }
        p.kill();
        std::thread::sleep(Duration::from_millis(300));
    }
    let mut sorted = startups.clone();
    sorted.sort_by(f64::total_cmp);
    let median = sorted[sorted.len() / 2];

    // 2. Défilement automatique.
    let p = Proc::spawn(a, &["--bench-scroll".into(), a.scroll_secs.to_string()])?;
    p.wait_line("READY", startup_timeout)?;
    let (_, frames) = p.wait_line("FRAMES", Duration::from_secs_f64(a.scroll_secs + 30.0))?;
    std::thread::sleep(settle);
    let after_mem = mem(&p);
    let after_cpu = cpu_percent(&p, a.idle_secs.min(5.0));
    p.kill();

    let exe_size = std::fs::metadata(&a.exe).map(|m| m.len()).unwrap_or(0);
    let envs: Vec<String> = a.envs.iter().map(|(k, v)| format!("\"{k}={v}\"")).collect();
    let json = format!(
        "{{\"label\":\"{}\",\"exe\":\"{}\",\"env\":[{}],\"rows\":{},\"exe_mb\":{:.2},\
         \"startup_ms\":{{\"median\":{:.1},\"min\":{:.1},\"max\":{:.1},\"runs\":{}}},\
         \"idle\":{{\"mem\":{},\"cpu_pct\":{:.4}}},\
         \"after_scroll\":{{\"mem\":{},\"cpu_pct\":{:.4}}},\"scroll\":{}}}",
        a.label,
        a.exe.display().to_string().replace('\\', "/"),
        envs.join(","),
        a.rows,
        mb(exe_size),
        median,
        sorted[0],
        sorted[sorted.len() - 1],
        startups.len(),
        mem_json(idle_mem),
        idle_cpu,
        mem_json(after_mem),
        after_cpu,
        frames,
    );

    if let Some(dir) = a.out.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let mut f = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&a.out)
        .map_err(|e| format!("ouverture de {:?} : {e}", a.out))?;
    writeln!(f, "{json}").map_err(|e| format!("écriture : {e}"))?;

    println!(
        "{:<22} rows={:<6} exe={:>6.2} Mo | démarrage médian {:>6.1} ms (min {:.1}, max {:.1}) | \
         repos : WS privé {:>6.2} Mo, CPU {:.3} % | après défilement : WS privé {:>6.2} Mo, CPU {:.3} %",
        a.label,
        a.rows,
        mb(exe_size),
        median,
        sorted[0],
        sorted[sorted.len() - 1],
        mb(idle_mem.private_ws),
        idle_cpu,
        mb(after_mem.private_ws),
        after_cpu
    );
    println!("    frames : {frames}");
    Ok(())
}

fn main() {
    let code = match parse_args().and_then(|a| run(&a)) {
        Ok(()) => 0,
        Err(e) => {
            eprintln!("onde-bench : {e}");
            1
        }
    };
    std::process::exit(code);
}
