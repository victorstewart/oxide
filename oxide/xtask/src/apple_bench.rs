//! `cargo xtask bench apple`: builds the Oxide and UIKit/AppKit bench apps, runs
//! the whole battery in each (one launch per repeat, alternating order), checks
//! visual equivalence from a separate capture launch and writes one report.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use anyhow::{bail, ensure, Context, Result};
use serde_json::{json, Map, Value};

const PROJECT: &str = "host/apple-bench/AppleBench.xcodeproj";
const DERIVED: &str = "target/apple-bench-xcode";

/// Metrics reported per run, with the direction that counts as better.
const METRICS: &[(&str, &str, bool)] = &[
   ("setup_ms", "setup ms", true), ("work_p50_ms", "frame CPU p50 ms", true), ("work_p95_ms", "frame CPU p95 ms", true),
   ("wall_p95_ms", "frame wall p95 ms", true), ("missed", "missed frames", true), ("cpu_ms_s", "CPU ms/s", true), ("server_cpu_ms_s", "WindowServer CPU ms/s", true),
   ("energy_mw", "CPU energy mW", true), ("peak_mb", "peak footprint MB", true), ("teardown_ms", "teardown ms", true),
];

#[derive(Clone, Copy, PartialEq, Eq)]
enum Platform {Ios, Macos}

enum Target
{
   Device(String),
   Simulator(String),
   Mac,
}

struct Cli
{
   platform: Platform,
   device: Option<String>,
   simulator: Option<String>,
   team: Option<String>,
   cases: Option<String>,
   repeats: usize,
   quick: bool,
   threads: bool,
   args: Vec<String>,
   build: bool,
   capture: bool,
   output: Option<PathBuf>,
}

struct Side
{
   name: &'static str,
   app: &'static str,
   bundle: &'static str,
}

fn sides(platform: Platform) -> [Side; 2]
{
   match platform
   {
      Platform::Ios => [Side {name: "oxide", app: "OxideBenchIOS", bundle: "com.oxide.bench.oxide"}, Side {name: "uikit", app: "UIKitBenchIOS", bundle: "com.oxide.bench.uikit"}],
      Platform::Macos => [Side {name: "oxide", app: "OxideBenchMac", bundle: "com.oxide.bench.oxide.mac"}, Side {name: "appkit", app: "AppKitBenchMac", bundle: "com.oxide.bench.appkit"}],
   }
}

pub(super) fn run(args: &[String]) -> Result<()>
{
   let cli = parse(args)?;
   let root = super::locate_workspace_root()?;
   let stamp = SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs();
   let platform_name = if cli.platform == Platform::Ios {"ios"} else {"macos"};
   let out = cli.output.clone().unwrap_or_else(|| root.join(format!("target/apple-bench-results/{stamp}-{platform_name}")));
   let out = if out.is_absolute() {out} else {std::env::current_dir()?.join(out)};
   ensure!(!out.starts_with(&root) || out.starts_with(root.join("target")), "results stay outside Git: choose an --output outside the repository or under target/");
   ensure!(!out.exists() || fs::read_dir(&out)?.next().is_none(), "--output {} must be new or empty", out.display());
   fs::create_dir_all(out.join("logs"))?;

   let target = match cli.platform
   {
      Platform::Macos => Target::Mac,
      Platform::Ios if cli.simulator.is_some() => Target::Simulator(cli.simulator.clone().unwrap()),
      Platform::Ios => Target::Device(super::resolve_uikit_physical_device(&root, cli.device.as_deref())?.udid),
   };
   let products = build(&root, &cli, &target, &out)?;
   let sides = sides(cli.platform);
   for side in &sides {install(&root, &target, &products, side, &out)?;}

   let mut common = Vec::new();
   if let Some(cases) = &cli.cases {common.extend(["-oxb-cases".to_string(), cases.clone()]);}
   if cli.quick {common.push("-oxb-quick".into());}
   if cli.threads {common.push("-oxb-threads".into());}
   common.extend(cli.args.iter().cloned());
   if cli.capture
   {
      println!("capture launch (outside timing)");
      for side in &sides
      {
         let id = format!("capture-{}", side.name);
         let mut args = common.clone();
         args.extend(["-oxb-capture".into(), "-oxb-quick".into()]);
         launch(&root, &target, &products, side, &id, &args, &out)?;
         fetch_captures(&root, &target, side, &id, &out.join("captures").join(side.name), &out)?;
      }
   }

   let mut launches = Vec::new();
   for repeat in 0..cli.repeats
   {
      let order: Vec<&Side> = if repeat % 2 == 0 {sides.iter().collect()} else {sides.iter().rev().collect()};
      for side in order
      {
         let id = format!("r{repeat}-{}", side.name);
         println!("repeat {} / {}: {}", repeat + 1, cli.repeats, side.name);
         let text = launch(&root, &target, &products, side, &id, &common, &out)?;
         launches.push((side.name, parse_launch(&text).with_context(|| format!("launch {id}"))?));
      }
   }

   let report = summarize(&sides, &launches, &out.join("captures"))?;
   fs::write(out.join("report.json"), serde_json::to_vec_pretty(&report)?)?;
   let markdown = markdown(&report, &sides);
   fs::write(out.join("report.md"), &markdown)?;
   println!("{markdown}");
   println!("report: {}", out.join("report.md").display());
   Ok(())
}

fn parse(args: &[String]) -> Result<Cli>
{
   let mut cli = Cli {platform: Platform::Ios, device: None, simulator: None, team: None, cases: None, repeats: 2, quick: false, threads: false, args: Vec::new(), build: true, capture: true, output: None};
   let mut iter = args.iter();
   while let Some(arg) = iter.next()
   {
      let mut value = || iter.next().cloned().with_context(|| format!("{arg} needs a value"));
      match arg.as_str()
      {
         "--platform" => cli.platform = match value()?.as_str() {"ios" => Platform::Ios, "macos" => Platform::Macos, other => bail!("unknown platform {other}")},
         "--device" => cli.device = Some(value()?),
         "--simulator" => cli.simulator = Some(value()?),
         "--team" => cli.team = Some(value()?),
         "--cases" => cli.cases = Some(value()?),
         "--repeats" => cli.repeats = value()?.parse().context("--repeats takes a count")?,
         "--output" => cli.output = Some(PathBuf::from(value()?)),
         "--quick" => cli.quick = true,
         "--threads" => cli.threads = true,
         "--arg" => cli.args.push(value()?),
         "--no-build" => cli.build = false,
         "--no-capture" => cli.capture = false,
         "--help" | "-h" =>
         {
            println!("cargo xtask bench apple [--platform ios|macos] [--device UDID | --simulator UDID] [--team ID] [--cases rects,text-s] [--repeats N] [--quick] [--threads] [--arg APP_ARG]... [--no-build] [--no-capture] [--output DIR]");
            std::process::exit(0);
         }
         other => bail!("unknown bench apple argument {other}"),
      }
   }
   ensure!((1..=20).contains(&cli.repeats), "--repeats must be between 1 and 20");
   ensure!(cli.platform == Platform::Ios || (cli.device.is_none() && cli.simulator.is_none()), "--device and --simulator apply to iOS");
   ensure!(cli.device.is_none() || cli.simulator.is_none(), "choose --device or --simulator");
   Ok(cli)
}

fn build(root: &Path, cli: &Cli, target: &Target, out: &Path) -> Result<PathBuf>
{
   let (scheme, sdk, products) = match target
   {
      Target::Device(_) => ("AppleBenchIOS", "iphoneos", "Release-iphoneos"),
      Target::Simulator(_) => ("AppleBenchIOS", "iphonesimulator", "Release-iphonesimulator"),
      Target::Mac => ("AppleBenchMac", "macosx", "Release"),
   };
   let products = root.join(DERIVED).join("Build/Products").join(products);
   if !cli.build {return Ok(products);}
   println!("building {scheme} ({sdk})");
   let mut args = vec!["-project".to_string(), PROJECT.into(), "-scheme".into(), scheme.into(), "-configuration".into(), "Release".into(), "-sdk".into(), sdk.into(),
      "-derivedDataPath".into(), DERIVED.into()];
   match target
   {
      Target::Device(udid) =>
      {
         args.extend(["-destination".into(), "generic/platform=iOS".into(), "-allowProvisioningUpdates".into()]);
         args.push(format!("DEVELOPMENT_TEAM={}", super::resolve_uikit_development_team(root, cli.team.as_deref(), Some(udid))?));
      }
      Target::Simulator(_) => args.extend(["-destination".into(), "generic/platform=iOS Simulator".into()]),
      Target::Mac => {}
   }
   args.push("build".into());
   run_logged(root, "xcodebuild", &args, &out.join("logs/build.log"), 1_800)?;
   Ok(products)
}

fn install(root: &Path, target: &Target, products: &Path, side: &Side, out: &Path) -> Result<()>
{
   let app = products.join(format!("{}.app", side.app)).to_string_lossy().into_owned();
   let log = out.join(format!("logs/install-{}.log", side.name));
   match target
   {
      Target::Device(udid) => run_logged(root, "xcrun", &strings(&["devicectl", "device", "install", "app", "--device", udid, &app]), &log, 180),
      Target::Simulator(udid) => run_logged(root, "xcrun", &strings(&["simctl", "install", udid, &app]), &log, 180),
      Target::Mac => Ok(()),
   }
}

/// Runs one launch to completion and returns its stdout. The app exits itself.
fn launch(root: &Path, target: &Target, products: &Path, side: &Side, id: &str, extra: &[String], out: &Path) -> Result<String>
{
   let mut app_args = vec!["-oxb-exit".to_string(), "-oxb-run-id".into(), id.into()];
   app_args.extend_from_slice(extra);
   let (program, mut args) = match target
   {
      Target::Device(udid) => ("xcrun".to_string(), strings(&["devicectl", "device", "process", "launch", "--device", udid, "--terminate-existing", "--console", "--", side.bundle])),
      Target::Simulator(udid) => ("xcrun".to_string(), strings(&["simctl", "launch", "--console-pty", "--terminate-running-process", udid, side.bundle])),
      Target::Mac =>
      {
         app_args.extend(["-oxb-output".into(), out.join("mac-data").to_string_lossy().into_owned()]);
         (products.join(format!("{0}.app/Contents/MacOS/{0}", side.app)).to_string_lossy().into_owned(), Vec::new())
      }
   };
   args.extend(app_args);
   let log = out.join(format!("logs/{id}.log"));
   run_logged(root, &program, &args, &log, 900)?;
   let text = fs::read_to_string(&log)?;
   ensure!(text.contains("OXB_DONE"), "{id} ended without OXB_DONE; see {}", log.display());
   Ok(text)
}

fn fetch_captures(root: &Path, target: &Target, side: &Side, id: &str, destination: &Path, out: &Path) -> Result<()>
{
   fs::create_dir_all(destination)?;
   let relative = format!("Documents/oxb/{id}/captures");
   let source = match target
   {
      Target::Device(udid) =>
      {
         let log = out.join(format!("logs/copy-{id}.log"));
         return run_logged(root, "xcrun", &strings(&["devicectl", "device", "copy", "from", "--device", udid, "--domain-type", "appDataContainer",
            "--domain-identifier", side.bundle, "--source", &relative, "--destination", &destination.to_string_lossy()]), &log, 300);
      }
      Target::Simulator(udid) =>
      {
         let output = Command::new("xcrun").args(["simctl", "get_app_container", udid, side.bundle, "data"]).current_dir(root).output()?;
         ensure!(output.status.success(), "simctl get_app_container failed for {}", side.bundle);
         PathBuf::from(String::from_utf8(output.stdout)?.trim()).join(&relative)
      }
      Target::Mac => out.join(format!("mac-data/oxb/{id}/captures")),
   };
   for entry in fs::read_dir(&source).with_context(|| format!("reading {}", source.display()))?
   {
      let entry = entry?;
      fs::copy(entry.path(), destination.join(entry.file_name()))?;
   }
   Ok(())
}

fn run_logged(root: &Path, program: &str, args: &[String], log: &Path, seconds: u64) -> Result<()>
{
   let file = fs::File::create(log)?;
   let mut child = Command::new(program).args(args).current_dir(root).stdin(Stdio::null()).stdout(file.try_clone()?).stderr(file).spawn()
      .with_context(|| format!("starting {program}"))?;
   let deadline = Instant::now() + Duration::from_secs(seconds);
   loop
   {
      if let Some(status) = child.try_wait()?
      {
         ensure!(status.success(), "{program} {} failed ({status}); see {}", args.first().map_or("", String::as_str), log.display());
         return Ok(());
      }
      if Instant::now() >= deadline
      {
         let _ = child.kill();
         bail!("{program} timed out after {seconds}s; see {}", log.display());
      }
      thread::sleep(Duration::from_millis(100));
   }
}

fn strings(values: &[&str]) -> Vec<String> {values.iter().map(|value| value.to_string()).collect()}

struct Launch
{
   meta: Value,
   rows: Vec<Value>,
}

fn parse_launch(text: &str) -> Result<Launch>
{
   let mut meta = None;
   let mut rows = Vec::new();
   for line in text.lines()
   {
      let Some(start) = line.find("OXB") else {continue;};
      let line = &line[start..];
      if let Some(json) = line.strip_prefix("OXB_META ") {meta = Some(serde_json::from_str(json)?);}
      else if let Some(json) = line.strip_prefix("OXB ") {rows.push(serde_json::from_str(json)?);}
   }
   Ok(Launch {meta: meta.context("missing OXB_META")?, rows})
}

fn run_name(row: &Value) -> String {format!("{}-{}", row["case"].as_str().unwrap_or("?"), row["tier"].as_str().unwrap_or("?"))}

fn median(mut values: Vec<f64>) -> Option<f64>
{
   values.retain(|value| value.is_finite());
   if values.is_empty() {return None;}
   values.sort_by(f64::total_cmp);
   let middle = values.len() / 2;
   Some(if values.len() % 2 == 0 {(values[middle - 1] + values[middle]) / 2.0} else {values[middle]})
}

fn summarize(sides: &[Side; 2], launches: &[(&str, Launch)], captures: &Path) -> Result<Value>
{
   let mut order = Vec::new();
   let mut samples: BTreeMap<(String, &str), Vec<&Value>> = BTreeMap::new();
   for (side, launch) in launches
   {
      for row in &launch.rows
      {
         let name = run_name(row);
         if !order.contains(&name) {order.push(name.clone());}
         samples.entry((name, *side)).or_default().push(row);
      }
   }
   let mut runs = Vec::new();
   for name in &order
   {
      let mut entry = Map::new();
      entry.insert("run".into(), json!(name));
      for side in sides
      {
         let rows = samples.get(&(name.clone(), side.name)).cloned().unwrap_or_default();
         let mut values = Map::new();
         if let Some(first) = rows.first() {values.insert("count".into(), first["count"].clone());}
         let errors: Vec<&Value> = rows.iter().filter_map(|row| row.get("error")).collect();
         if !errors.is_empty() {values.insert("errors".into(), json!(errors));}
         let keys: Vec<String> = rows.iter().flat_map(|row| row.as_object().into_iter().flat_map(|map| map.keys().cloned())).collect();
         for key in keys
         {
            if values.contains_key(&key) || matches!(key.as_str(), "case" | "tier" | "count" | "error") {continue;}
            if let Some(value) = median(rows.iter().filter_map(|row| row[key.as_str()].as_f64()).collect()) {values.insert(key, json!(value));}
         }
         values.insert("samples".into(), json!(rows.len()));
         entry.insert(side.name.into(), Value::Object(values));
      }
      if let Some(diff) = visual_diff(&captures.join(sides[0].name).join(format!("{name}.png")), &captures.join(sides[1].name).join(format!("{name}.png")))
      {
         entry.insert("visual_diff_pct".into(), json!(diff));
      }
      runs.push(Value::Object(entry));
   }
   let mut meta = Map::new();
   for side in sides
   {
      let metas: Vec<&Value> = launches.iter().filter(|(name, _)| *name == side.name).map(|(_, launch)| &launch.meta).collect();
      let mut value = metas.first().map(|meta| (*meta).clone()).unwrap_or(Value::Null);
      if let Some(object) = value.as_object_mut()
      {
         object.remove("run_id");
         for key in ["baseline_mb", "executable_mb"]
         {
            if let Some(median) = median(metas.iter().filter_map(|meta| meta[key].as_f64()).collect()) {object.insert(key.into(), json!(median));}
         }
         let launch_ms: Vec<f64> = launches.iter().filter(|(name, _)| *name == side.name).filter_map(|(_, launch)| launch.rows.first()?.get("launch_ms")?.as_f64()).collect();
         if let Some(median) = median(launch_ms) {object.insert("launch_to_first_frame_ms".into(), json!(median));}
      }
      meta.insert(side.name.into(), value);
   }
   Ok(json!({"sides": [sides[0].name, sides[1].name], "meta": meta, "runs": runs, "headline": headline(sides, &runs)}))
}

/// Geometric-mean Oxide/native ratio per metric over runs where both sides
/// report a positive value, and how many runs Oxide wins.
fn headline(sides: &[Side; 2], runs: &[Value]) -> Value
{
   let mut out = Map::new();
   for (key, label, lower_is_better) in METRICS
   {
      let mut logs = Vec::new();
      let mut wins = 0;
      for run in runs
      {
         let (Some(oxide), Some(native)) = (run[sides[0].name][*key].as_f64(), run[sides[1].name][*key].as_f64()) else {continue;};
         if oxide <= 0.0 || native <= 0.0
         {
            if (oxide <= 0.0) != (native <= 0.0) && ((oxide <= 0.0) == *lower_is_better) {wins += 1;}
            continue;
         }
         logs.push((oxide / native).ln());
         if (oxide < native) == *lower_is_better {wins += 1;}
      }
      let compared = runs.iter().filter(|run| run[sides[0].name][*key].is_number() && run[sides[1].name][*key].is_number()).count();
      if compared == 0 {continue;}
      let ratio = if logs.is_empty() {Value::Null} else {json!((logs.iter().sum::<f64>() / logs.len() as f64).exp())};
      out.insert((*key).into(), json!({"label": label, "geomean_ratio": ratio, "oxide_wins": wins, "runs": compared}));
   }
   Value::Object(out)
}

/// Mean absolute channel difference, in percent, between two captures sampled
/// on a common 128-column grid, so differing pixel densities still compare.
fn visual_diff(left: &Path, right: &Path) -> Option<f64>
{
   let (a, b) = (decode(left)?, decode(right)?);
   let columns = 128usize;
   let rows = ((columns as f64) * a.1 as f64 / a.0 as f64).round().max(1.0) as usize;
   let (sa, sb) = (sample(&a, columns, rows), sample(&b, columns, rows));
   let total: f64 = sa.iter().zip(&sb).map(|(x, y)| (x - y).abs()).sum();
   Some(total / sa.len() as f64 / 255.0 * 100.0)
}

fn decode(path: &Path) -> Option<(usize, usize, Vec<u8>)>
{
   let mut decoder = png::Decoder::new(fs::File::open(path).ok()?);
   decoder.set_transformations(png::Transformations::EXPAND | png::Transformations::STRIP_16);
   let mut reader = decoder.read_info().ok()?;
   let mut data = vec![0; reader.output_buffer_size()];
   let info = reader.next_frame(&mut data).ok()?;
   let channels = info.color_type.samples();
   let (width, height) = (info.width as usize, info.height as usize);
   let mut rgb = Vec::with_capacity(width * height * 3);
   for pixel in data[..info.buffer_size()].chunks_exact(channels)
   {
      match channels
      {
         1 | 2 => rgb.extend([pixel[0]; 3]),
         _ =>
         {
            // Composite over white so transparent capture regions match the white scene.
            let alpha = if channels == 4 {pixel[3] as u32} else {255};
            for channel in &pixel[..3] {rgb.push(((*channel as u32 * alpha + 255 * (255 - alpha)) / 255) as u8);}
         }
      }
   }
   Some((width, height, rgb))
}

fn sample(image: &(usize, usize, Vec<u8>), columns: usize, rows: usize) -> Vec<f64>
{
   let (width, height, pixels) = image;
   let mut out = Vec::with_capacity(columns * rows * 3);
   for row in 0..rows
   {
      let (y0, y1) = (row * height / rows, ((row + 1) * height / rows).max(row * height / rows + 1));
      for column in 0..columns
      {
         let (x0, x1) = (column * width / columns, ((column + 1) * width / columns).max(column * width / columns + 1));
         let mut sum = [0.0f64; 3];
         for y in y0..y1.min(*height)
         {
            for x in x0..x1.min(*width)
            {
               let index = (y * width + x) * 3;
               for channel in 0..3 {sum[channel] += pixels[index + channel] as f64;}
            }
         }
         let count = ((y1.min(*height) - y0) * (x1.min(*width) - x0)).max(1) as f64;
         out.extend(sum.iter().map(|value| value / count));
      }
   }
   out
}

fn markdown(report: &Value, sides: &[Side; 2]) -> String
{
   let (oxide, native) = (sides[0].name, sides[1].name);
   let cell = |value: &Value, digits: usize| value.as_f64().map_or("-".to_string(), |value| format!("{value:.digits$}"));
   let pair = |run: &Value, key: &str, digits: usize| format!("{} / {}", cell(&run[oxide][key], digits), cell(&run[native][key], digits));
   let mut text = String::new();
   let meta = &report["meta"];
   text.push_str(&format!("# Oxide vs {native}\n\n{} {} · {}x{} pt @{}x · {} Hz max\n\n", meta[oxide]["model"].as_str().unwrap_or("?"), meta[oxide]["os"].as_str().unwrap_or(""),
      cell(&meta[oxide]["width"], 0), cell(&meta[oxide]["height"], 0), cell(&meta[oxide]["scale"], 0), meta[oxide]["max_hz"]));
   text.push_str(&format!("| | {oxide} | {native} |\n|---|---|---|\n"));
   for (key, label) in [("executable_mb", "executable MB"), ("baseline_mb", "footprint at launch MB"), ("launch_to_first_frame_ms", "process start to first frame ms")]
   {
      text.push_str(&format!("| {label} | {} | {} |\n", cell(&meta[oxide][key], 1), cell(&meta[native][key], 1)));
   }
   text.push_str(&format!("\n## Headline (geometric mean {oxide}/{native}; below 1 favors {oxide})\n\n| metric | ratio | {oxide} wins |\n|---|---|---|\n"));
   for (key, label, _) in METRICS
   {
      let entry = &report["headline"][*key];
      if entry.is_null() {continue;}
      text.push_str(&format!("| {label} | {} | {} / {} |\n", cell(&entry["geomean_ratio"], 2), entry["oxide_wins"], entry["runs"]));
   }
   let server = report["runs"].as_array().is_some_and(|runs| runs.iter().any(|run| run[native]["server_cpu_ms_s"].is_number()));
   text.push_str(&format!("\n## Runs ({oxide} / {native}, medians)\n\n| run | n | setup ms | frame CPU p50 ms | frame CPU p95 ms | frame wall p95 ms | missed | CPU ms/s |{} energy mW | peak MB | {oxide} GPU p50 ms | visual diff % |\n|---|---|---|---|---|---|---|---|{}---|---|---|---|\n",
      if server {" WindowServer ms/s |"} else {""}, if server {"---|"} else {""}));
   for run in report["runs"].as_array().into_iter().flatten()
   {
      let errors = [oxide, native].iter().filter(|side| run[**side]["errors"].is_array()).map(|side| format!("{side} error: {}", run[*side]["errors"][0])).collect::<Vec<_>>();
      text.push_str(&format!("| {} | {} | {} | {} | {} | {} | {} | {} |{} {} | {} | {} | {} |{}\n", run["run"].as_str().unwrap_or("?"), cell(&run[oxide]["count"], 0),
         pair(run, "setup_ms", 1), pair(run, "work_p50_ms", 2), pair(run, "work_p95_ms", 2), pair(run, "wall_p95_ms", 2), pair(run, "missed", 0), pair(run, "cpu_ms_s", 0),
         if server {format!(" {} |", pair(run, "server_cpu_ms_s", 0))} else {String::new()}, pair(run, "energy_mw", 0), pair(run, "peak_mb", 0),
         cell(&run[oxide]["render_gpu_p50_ms"], 2), cell(&run["visual_diff_pct"], 1), if errors.is_empty() {String::new()} else {format!(" {}", errors.join("; "))}));
   }
   text.push_str("\nCPU is process CPU per wall second across all threads. Energy is kernel-billed process energy; UIKit/AppKit compositing runs in the \
render server and is not in either app's CPU or energy. On macOS the WindowServer column brackets each run with `ps` and includes other apps. \
Frame CPU is main-thread CPU time from the display-link callback through \
commit or submit; frame wall also counts blocking, such as waiting for a drawable. `missed` counts display-link callbacks skipped because the main thread overran. Visual diff compares a separate capture launch.\n");
   text
}

#[cfg(test)]
mod tests
{
   use super::*;

   #[test]
   fn launch_parsing_strips_console_prefixes()
   {
      let text = "noise\nOXB_META {\"framework\":\"oxide\"}\n\u{1b}[0mOXB {\"case\":\"rects\",\"tier\":\"s\",\"cpu_ms_s\":3.0}\nOXB_DONE {}\n";
      let launch = parse_launch(text).unwrap();
      assert_eq!(launch.meta["framework"], "oxide");
      assert_eq!(launch.rows.len(), 1);
      assert_eq!(run_name(&launch.rows[0]), "rects-s");
   }

   #[test]
   fn medians_ignore_non_finite_values()
   {
      assert_eq!(median(vec![3.0, f64::NAN, 1.0, 2.0]), Some(2.0));
      assert_eq!(median(vec![4.0, 2.0]), Some(3.0));
      assert_eq!(median(Vec::new()), None);
   }

   #[test]
   fn headline_counts_wins_in_the_better_direction()
   {
      let sides = sides(Platform::Ios);
      let runs = vec![json!({"oxide": {"cpu_ms_s": 1.0}, "uikit": {"cpu_ms_s": 4.0}}), json!({"oxide": {"cpu_ms_s": 4.0}, "uikit": {"cpu_ms_s": 1.0}})];
      let headline = headline(&sides, &runs);
      assert_eq!(headline["cpu_ms_s"]["oxide_wins"], 1);
      assert!((headline["cpu_ms_s"]["geomean_ratio"].as_f64().unwrap() - 1.0).abs() < 1e-9);
   }

   #[test]
   fn options_reject_conflicting_targets()
   {
      assert!(parse(&strings(&["--device", "a", "--simulator", "b"])).is_err());
      assert!(parse(&strings(&["--platform", "macos", "--device", "a"])).is_err());
      assert!(parse(&strings(&["--repeats", "0"])).is_err());
      assert_eq!(parse(&strings(&["--platform", "macos", "--quick"])).unwrap().repeats, 2);
   }
}
